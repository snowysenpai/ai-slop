//! Leaves the look of the desktop where the login screen can read it: home folders are closed to it. Only if
//! install-login.sh made that folder, and only what the login screen shows.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::Failed;

pub const FOLDER: &str = "/var/lib/snowy-greeter";
const KEYS: [&str; 18] = [
    "theme", "accent", "animations", "clock_24h", "keyboard_layouts", "cursor_size", "repeat_delay", "repeat_rate", "mouse_speed",
    "mouse_acceleration", "mouse_left_handed", "mouse_natural_scroll", "touchpad", "touchpad_with_mouse", "touchpad_speed",
    "touchpad_tap", "touchpad_natural_scroll", "touchpad_while_typing",
];
const PICTURES: [&str; 2] = ["wallpaper", "lock_wallpaper"];

pub fn share() -> Result<(), Failed> {
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?);
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    let user = std::env::var("USER").or_else(|_| std::env::var("LOGNAME"))?;
    let folder = std::env::var_os("SNOWY_GREETER_FOLDER").map(PathBuf::from).unwrap_or_else(|| FOLDER.into());
    if folder.is_dir() { write(&folder, &config.join("snowy"), &home, &user) } else { Ok(()) }
}

fn write(folder: &Path, config: &Path, home: &Path, user: &str) -> Result<(), Failed> {
    let there = folder.join("config/snowy");
    fs::create_dir_all(&there)?;
    fs::create_dir_all(folder.join("faces"))?;
    let all: Map<String, Value> = fs::read(config.join("shell.json")).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default();
    let mut look: Map<String, Value> = all.iter().filter(|(key, _)| KEYS.contains(&key.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    for key in PICTURES {
        let copy = folder.join(key);
        match all.get(key).and_then(Value::as_str).filter(|path| Path::new(path).is_file()) {
            Some(path) => {
                replace(Path::new(path), &copy)?;
                look.insert(key.into(), copy.to_string_lossy().into());
            }
            None => drop(fs::remove_file(copy)),
        }
    }
    let face = folder.join("faces").join(user);
    match [".face.icon", ".face"].iter().map(|name| home.join(name)).find(|p| p.is_file()) {
        Some(path) => replace(&path, &face)?,
        None => drop(fs::remove_file(face)),
    }
    for name in ["screens.json", "locks.json"] {
        let file = config.join(name);
        if file.is_file() {
            replace(&file, &there.join(name))?;
        }
    }
    let new = there.join("shell.json.new");
    fs::write(&new, serde_json::to_vec_pretty(&look)?)?;
    readable(&new)?;
    Ok(fs::rename(new, there.join("shell.json"))?)
}

/// Copies a file unless the copy is up to date.
fn replace(from: &Path, to: &Path) -> Result<(), Failed> {
    let source = fs::metadata(from)?;
    let same = fs::metadata(to).is_ok_and(|copy| copy.len() == source.len() && copy.modified().ok() >= source.modified().ok());
    if same && fs::read(from)? == fs::read(to)? {
        return Ok(());
    }
    let new = to.with_extension("new");
    fs::write(&new, fs::read(from)?)?;
    readable(&new)?;
    Ok(fs::rename(new, to)?)
}

fn readable(path: &Path) -> std::io::Result<()> {
    fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o644))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_look_is_shared() {
        let base = std::env::temp_dir().join(format!("snowy-share-{}", std::process::id()));
        let (folder, config) = (base.join("shared"), base.join("config"));
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(&config).unwrap();
        let picture = base.join("a.jpg");
        fs::write(&picture, "one").unwrap();
        let settings = |wallpaper: &str| {
            let all = serde_json::json!({"theme": "x", "start": ["secret.desktop"], "wallpaper": wallpaper});
            fs::write(config.join("shell.json"), all.to_string()).unwrap();
            write(&folder, &config, &base, "ada").unwrap();
            serde_json::from_slice::<Value>(&fs::read(folder.join("config/snowy/shell.json")).unwrap()).unwrap()
        };
        let look = settings(picture.to_str().unwrap());
        assert_eq!((&look["theme"], look.get("start")), (&Value::from("x"), None));
        assert_eq!(fs::read_to_string(look["wallpaper"].as_str().unwrap()).unwrap(), "one");
        // The same size, but another picture.
        fs::write(&picture, "two").unwrap();
        let look = settings(picture.to_str().unwrap());
        assert_eq!(fs::read_to_string(look["wallpaper"].as_str().unwrap()).unwrap(), "two");
        assert_eq!(settings("/not/there").get("wallpaper"), None);
        assert!(!folder.join("wallpaper").exists());
        fs::remove_dir_all(base).unwrap();
    }
}
