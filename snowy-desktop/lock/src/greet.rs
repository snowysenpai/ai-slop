//! What the lock screen needs to be the login screen: who can sign in, to which desktops, and greetd, which checks the
//! password and starts the desktop.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use gtk::glib;
use serde_json::{json, Value};

/// Where `snowy-theme` leaves pictures and settings of the user for this screen, which cannot look into home folders.
fn shared() -> PathBuf {
    std::env::var_os("SNOWY_GREETER_FOLDER").map(PathBuf::from).unwrap_or_else(|| "/var/lib/snowy-greeter".into())
}

const STARTER: &str = "/usr/local/libexec/snowy/snowy-start";

#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    pub user: String,
    pub real: String,
    pub picture: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Desktop {
    /// The file it comes from, without the ending.
    pub id: String,
    pub name: String,
    command: String,
    /// For XDG_CURRENT_DESKTOP.
    names: String,
}

/// greetd runs this program.
pub fn active() -> bool {
    std::env::var_os("GREETD_SOCK").is_some()
}

pub fn people() -> Vec<Person> {
    let mut people = parse_people(&std::fs::read_to_string("/etc/passwd").unwrap_or_default());
    for person in &mut people {
        let places = [shared().join("faces").join(&person.user), Path::new("/var/lib/AccountsService/icons").join(&person.user)];
        person.picture = places.into_iter().find(|p| p.is_file());
    }
    people
}

fn parse_people(passwd: &str) -> Vec<Person> {
    let person = |line: &str| {
        let parts: Vec<&str> = line.split(':').collect();
        let [user, _, id, _, about, _, shell] = parts[..] else { return None };
        let id: u32 = id.parse().ok()?;
        let real = about.split(',').next().filter(|name| !name.is_empty()).unwrap_or(user);
        // Accounts of the system are outside this range or cannot sign in.
        let human = (1000..60000).contains(&id) && !shell.ends_with("nologin") && !shell.ends_with("false");
        human.then(|| Person { user: user.into(), real: real.into(), picture: None })
    };
    passwd.lines().filter_map(person).collect()
}

pub fn desktops() -> Vec<Desktop> {
    let mut found: Vec<Desktop> = Vec::new();
    for folder in ["/usr/local/share/wayland-sessions", "/usr/share/wayland-sessions"] {
        for file in std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()) {
            let Some(id) = file.file_stem().map(|id| id.to_string_lossy().into_owned()) else { continue };
            if file.extension().is_none_or(|e| e != "desktop") || found.iter().any(|d| d.id == id) {
                continue;
            }
            found.extend(std::fs::read_to_string(&file).ok().and_then(|text| parse_desktop(&id, &text)));
        }
    }
    // Ours first.
    found.sort_by_key(|d| (d.id != "snowy", d.name.to_lowercase()));
    found
}

fn parse_desktop(id: &str, text: &str) -> Option<Desktop> {
    let main = text.split("\n[").next().unwrap_or(text);
    let value = |key: &str| main.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix('=')).map(|v| v.trim().to_owned());
    if ["Hidden", "NoDisplay"].iter().any(|key| value(key).as_deref() == Some("true")) {
        return None;
    }
    // Nobody but the user can look into a home folder, so a program there counts as installed.
    let missing = |path: &String| path.starts_with('/') && !path.starts_with("/home/") && !Path::new(path).exists();
    if value("TryExec").as_ref().is_some_and(missing) {
        return None;
    }
    let names = value("DesktopNames").unwrap_or_default().split(';').filter(|n| !n.is_empty()).collect::<Vec<_>>().join(":");
    Some(Desktop { id: id.into(), name: value("Name")?, command: value("Exec")?, names })
}

fn memory() -> PathBuf {
    std::env::var_os("SNOWY_GREETER_STATE").map(PathBuf::from).unwrap_or_else(|| glib::home_dir().join("snowy-last.json"))
}

/// Who signed in last, and to which desktop.
pub fn last() -> (Option<String>, Option<String>) {
    let all: Value = std::fs::read(memory()).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    let text = |key: &str| all[key].as_str().map(str::to_owned);
    (text("user"), text("desktop"))
}

fn remember(user: &str, desktop: &str) {
    let text = json!({"user": user, "desktop": desktop}).to_string();
    if let Err(err) = std::fs::write(memory(), text) {
        eprintln!("could not remember who signed in: {err}");
    }
}

fn ask(socket: &mut (impl Read + Write), request: &Value) -> std::io::Result<Value> {
    let text = request.to_string();
    socket.write_all(&(text.len() as u32).to_ne_bytes())?;
    socket.write_all(text.as_bytes())?;
    let mut length = [0; 4];
    socket.read_exact(&mut length)?;
    let mut answer = vec![0; (u32::from_ne_bytes(length) as usize).min(1 << 20)];
    socket.read_exact(&mut answer)?;
    Ok(serde_json::from_slice(&answer)?)
}

/// Checks the password and has the desktop started. It appears once this program and the compositor have ended.
pub fn sign_in(user: &str, password: &str, desktop: &Desktop) -> Result<(), String> {
    let path = std::env::var_os("GREETD_SOCK").ok_or("The login service is not running.")?;
    let mut socket = UnixStream::connect(path).map_err(|err| format!("The login service does not answer: {err}"))?;
    talk(&mut socket, user, password, desktop)?;
    remember(user, &desktop.id);
    Ok(())
}

fn talk(socket: &mut (impl Read + Write), user: &str, password: &str, desktop: &Desktop) -> Result<(), String> {
    let lost = |err: std::io::Error| format!("The login service does not answer: {err}");
    let mut answer = ask(socket, &json!({"type": "create_session", "username": user})).map_err(lost)?;
    let mut given = false;
    let mut said = String::new();
    loop {
        match answer["type"].as_str() {
            Some("success") => break,
            Some("auth_message") => {
                let response = match answer["auth_message_type"].as_str() {
                    // A second question would need another answer than the password.
                    Some("secret") if !given => {
                        given = true;
                        json!(password)
                    }
                    Some("secret" | "visible") => {
                        ask(socket, &json!({"type": "cancel_session"})).ok();
                        return Err("This account asks for more than a password, which this screen cannot do.".into());
                    }
                    kind => {
                        if kind == Some("error") {
                            said = answer["auth_message"].as_str().unwrap_or_default().trim().to_owned();
                        }
                        Value::Null
                    }
                };
                answer = ask(socket, &json!({"type": "post_auth_message_response", "response": response})).map_err(lost)?;
            }
            _ => {
                ask(socket, &json!({"type": "cancel_session"})).ok();
                let wrong = answer["error_type"] == "auth_error";
                return Err(match (wrong, said.is_empty()) {
                    // Such as a locked account.
                    (true, false) => said,
                    (true, true) => "The password is incorrect. Try again.".into(),
                    _ => format!("Signing in failed: {}", answer["description"].as_str().unwrap_or("unknown answer")),
                });
            }
        }
    }
    let env = [
        "XDG_SESSION_TYPE=wayland".to_owned(),
        format!("XDG_SESSION_DESKTOP={}", desktop.id),
        format!("DESKTOP_SESSION={}", desktop.id),
        format!("XDG_CURRENT_DESKTOP={}", desktop.names),
        // The last picture stays on the screens until the session has one, see welcome.rs of the compositor.
        "SNOWY_KEPT_PICTURE=1".to_owned(),
    ];
    // greetd hands the command to a shell, as desktop files expect.
    let start = json!({"type": "start_session", "cmd": [STARTER, desktop.command], "env": env});
    let answer = ask(socket, &start).map_err(lost)?;
    if answer["type"] == "success" { Ok(()) } else { Err(format!("{} could not be started: {}", desktop.name, answer["description"].as_str().unwrap_or_default())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_people_can_sign_in() {
        let people = parse_people(
            "root:x:0:0:Super User:/root:/bin/bash\nada:x:1000:1000:Ada Lovelace,,,:/home/ada:/bin/bash\n\
             bob:x:1001:1001::/home/bob:/bin/zsh\nbox:x:1002:1002::/:/usr/sbin/nologin\nnobody:x:65534:65534::/:/bin/sh\nbroken\n",
        );
        let names: Vec<(&str, &str)> = people.iter().map(|p| (p.user.as_str(), p.real.as_str())).collect();
        assert_eq!(names, [("ada", "Ada Lovelace"), ("bob", "bob")]);
    }

    #[test]
    fn desktop_files() {
        let text = "[Desktop Entry]\nName=Snowy\nExec=/home/a/snowy-session\nTryExec=/home/a/snowy-session\nDesktopNames=Snowy;KDE;\n[X]\nExec=no\n";
        let desktop = parse_desktop("snowy", text).unwrap();
        assert_eq!((desktop.command.as_str(), desktop.names.as_str()), ("/home/a/snowy-session", "Snowy:KDE"));
        assert_eq!(parse_desktop("x", "[Desktop Entry]\nName=X\nExec=x\nTryExec=/not/there\n"), None);
        assert_eq!(parse_desktop("x", "[Desktop Entry]\nName=X\nExec=x\nHidden=true\n"), None);
    }

    /// Plays greetd: gives these answers and keeps what was asked.
    fn converse(answers: &[Value], password: &str) -> (Result<(), String>, Vec<Value>) {
        let (mut ours, mut theirs) = UnixStream::pair().unwrap();
        let answers = answers.to_vec();
        let other = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for answer in answers {
                let mut length = [0; 4];
                theirs.read_exact(&mut length).unwrap();
                let mut text = vec![0; u32::from_ne_bytes(length) as usize];
                theirs.read_exact(&mut text).unwrap();
                asked.push(serde_json::from_slice(&text).unwrap());
                let text = answer.to_string();
                theirs.write_all(&(text.len() as u32).to_ne_bytes()).unwrap();
                theirs.write_all(text.as_bytes()).unwrap();
            }
            asked
        });
        let desktop = Desktop { id: "snowy".into(), name: "Snowy".into(), command: "run it".into(), names: "Snowy:KDE".into() };
        let result = talk(&mut ours, "ada", password, &desktop);
        (result, other.join().unwrap())
    }

    #[test]
    fn signing_in_with_greetd() {
        let question = |kind: &str| json!({"type": "auth_message", "auth_message_type": kind, "auth_message": "x"});
        let (result, asked) = converse(&[question("info"), question("secret"), json!({"type": "success"}), json!({"type": "success"})], "pw");
        assert_eq!(result, Ok(()));
        assert_eq!((&asked[1]["response"], &asked[2]["response"]), (&Value::Null, &json!("pw")));
        assert_eq!(asked[3]["cmd"], json!([STARTER, "run it"]));
        assert!(asked[3]["env"].as_array().unwrap().contains(&json!("XDG_CURRENT_DESKTOP=Snowy:KDE")));

        let wrong = json!({"type": "error", "error_type": "auth_error", "description": "x"});
        let (result, asked) = converse(&[question("secret"), wrong, json!({"type": "success"})], "no");
        assert_eq!(result, Err("The password is incorrect. Try again.".into()));
        assert_eq!(asked[2]["type"], "cancel_session");
    }
}
