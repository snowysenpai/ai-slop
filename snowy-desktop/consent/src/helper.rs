//! The small program of polkit that checks a password as root and tells polkit about the result.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender};

const SOCKET: &str = "/run/polkit/agent-helper.socket";
const PROGRAM: &str = "/usr/lib/polkit-1/polkit-agent-helper-1";

#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// It waits for an answer, which may be shown while typing if the flag is set.
    Prompt(String, bool),
    Info(String),
    Error(String),
    Ended(bool),
}

/// One attempt. It ends when this is dropped.
pub struct Helper {
    pub answer: Sender<String>,
    child: Option<Child>,
    stream: Option<UnixStream>,
}

impl Drop for Helper {
    fn drop(&mut self) {
        if let Some(stream) = &self.stream {
            stream.shutdown(std::net::Shutdown::Both).ok();
        }
        // It runs as root, so it cannot be killed; it ends by itself when nobody listens, as its input is closed.
        if let Some(mut child) = self.child.take() {
            std::thread::spawn(move || child.wait());
        }
    }
}

/// Starts an attempt for a user. What the program says arrives in `heard`, on another thread.
pub fn start(user: &str, cookie: &str, heard: impl Fn(Said) + Send + 'static) -> Result<Helper, String> {
    if user.contains('\n') || cookie.contains('\n') {
        return Err("Unexpected characters in the request.".into());
    }
    // Lets a test go through without a real password. Never part of what is installed.
    #[cfg(debug_assertions)]
    let program = std::env::var("SNOWY_CONSENT_HELPER").unwrap_or_else(|_| PROGRAM.into());
    #[cfg(not(debug_assertions))]
    let program = PROGRAM;

    let (answer, answers) = std::sync::mpsc::channel();
    // A stand-in takes the place of both ways.
    let socket = if program == PROGRAM { UnixStream::connect(SOCKET).ok() } else { None };
    if let Some(mut stream) = socket {
        let reader = stream.try_clone().map_err(|err| err.to_string())?;
        let writer = stream.try_clone().map_err(|err| err.to_string())?;
        stream.write_all(format!("{user}\n{cookie}\n").as_bytes()).map_err(|err| err.to_string())?;
        talk(reader, writer, answers, heard);
        return Ok(Helper { answer, child: None, stream: Some(stream) });
    }
    let mut child = Command::new(program)
        .arg(user)
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|err| format!("The password cannot be checked: {err}"))?;
    let (Some(mut input), Some(output)) = (child.stdin.take(), child.stdout.take()) else { return Err("No connection.".into()) };
    input.write_all(format!("{cookie}\n").as_bytes()).map_err(|err| err.to_string())?;
    talk(output, input, answers, heard);
    Ok(Helper { answer, child: Some(child), stream: None })
}

fn talk(from: impl Read + Send + 'static, mut to: impl Write + Send + 'static, answers: Receiver<String>, heard: impl Fn(Said) + Send + 'static) {
    // Ends, and closes the program's input, once the `Helper` is dropped.
    std::thread::spawn(move || {
        for answer in answers {
            if to.write_all(format!("{answer}\n").as_bytes()).and_then(|()| to.flush()).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        for line in BufReader::new(from).lines().map_while(Result::ok) {
            let Some(said) = read(&line) else { continue };
            let ended = matches!(said, Said::Ended(_));
            heard(said);
            if ended {
                return;
            }
        }
        heard(Said::Ended(false));
    });
}

fn read(line: &str) -> Option<Said> {
    let text = |start: &str| line.strip_prefix(start).map(plain);
    if let Some(prompt) = text("PAM_PROMPT_ECHO_OFF ") {
        return Some(Said::Prompt(prompt, false));
    }
    if let Some(prompt) = text("PAM_PROMPT_ECHO_ON ") {
        return Some(Said::Prompt(prompt, true));
    }
    match line.trim_end() {
        "SUCCESS" => return Some(Said::Ended(true)),
        "FAILURE" => return Some(Said::Ended(false)),
        _ => {}
    }
    text("PAM_ERROR_MSG ").map(Said::Error).or_else(|| text("PAM_TEXT_INFO ").map(Said::Info))
}

/// The program writes line ends and letters outside of ASCII as `\n` and `\303`.
fn plain(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        rest = after;
        if first != b'\\' {
            bytes.push(first);
            continue;
        }
        let digits = rest.iter().take(3).take_while(|b| (b'0'..=b'7').contains(b)).count();
        if digits > 0 {
            let value = rest[..digits].iter().fold(0_u32, |sum, digit| sum * 8 + u32::from(digit - b'0'));
            bytes.push(value as u8);
            rest = &rest[digits..];
        } else if let Some((&letter, after)) = rest.split_first() {
            bytes.push(if matches!(letter, b'n' | b't' | b'r' | b'b' | b'f' | b'v') { b' ' } else { letter });
            rest = after;
        }
    }
    String::from_utf8_lossy(&bytes).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_the_helper() {
        assert_eq!(read("PAM_PROMPT_ECHO_OFF Password: "), Some(Said::Prompt("Password:".into(), false)));
        assert_eq!(read("PAM_ERROR_MSG \\303\\226zel \\\"x\\\"\\n"), Some(Said::Error("Özel \"x\"".into())));
        assert_eq!(read("SUCCESS"), Some(Said::Ended(true)));
        assert_eq!(read("FAILURE"), Some(Said::Ended(false)));
        assert_eq!(read("something else"), None);
    }
}
