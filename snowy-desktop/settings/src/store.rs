//! ~/.config/snowy/shell.json, which the taskbar and the desktop follow.

use std::path::PathBuf;

use gtk::glib;
use serde_json::{Map, Value};

fn path() -> PathBuf {
    glib::user_config_dir().join("snowy/shell.json")
}

fn text() -> Result<String, String> {
    match std::fs::read_to_string(path()) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok("{}".into()),
        other => other.map_err(|err| format!("Could not read {}: {err}", path().display())),
    }
}

fn parse(text: &str) -> Result<Map<String, Value>, String> {
    serde_json::from_str(text).map_err(|err| format!("{} is damaged: {err}", path().display()))
}

pub fn read() -> Result<Map<String, Value>, String> {
    parse(&text()?)
}

/// Changes one key, or removes it with `None`. Everything else in the file stays as it is.
pub fn write(key: &str, value: Option<Value>) -> Result<(), String> {
    // Read again each time: the shell writes this file too.
    let new = changed(&text()?, key, value)?;
    replace(&path(), new.as_bytes())
}

fn changed(text: &str, key: &str, value: Option<Value>) -> Result<String, String> {
    let mut all = parse(text)?;
    match value {
        Some(value) => drop(all.insert(key.into(), value)),
        None => drop(all.remove(key)),
    }
    serde_json::to_string_pretty(&all).map_err(|err| err.to_string())
}

/// Renamed into place, so neither a crash nor a reader at the wrong moment sees half a file.
pub fn replace(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    let mut new = path.as_os_str().to_owned();
    new.push(".settings-new");
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&new, bytes))
        .and_then(|()| std::fs::rename(&new, path));
    written.map_err(|err| format!("Could not save {}: {err}", path.display()))
}

pub fn flag(key: &str, default: bool) -> bool {
    read().ok().and_then(|all| all.get(key)?.as_bool()).unwrap_or(default)
}

pub fn string(key: &str) -> Option<String> {
    Some(read().ok()?.get(key)?.as_str()?.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_keys_survive() {
        let old = r#"{"start": ["a.desktop"], "from_the_future": {"x": [1, 2.5]}, "wallpaper": null}"#;
        let new = parse(&changed(old, "accent", Some("#ff0000".into())).unwrap()).unwrap();
        assert_eq!(new["from_the_future"], serde_json::json!({"x": [1, 2.5]}));
        assert_eq!((&new["accent"], &new["start"][0]), (&"#ff0000".into(), &"a.desktop".into()));
        assert!(new["wallpaper"].is_null());
        assert!(!parse(&changed(old, "start", None).unwrap()).unwrap().contains_key("start"));
    }

    #[test]
    fn a_damaged_file_is_not_overwritten() {
        assert!(changed("{\"start\": [", "accent", None).is_err());
        assert!(changed("[]", "accent", None).is_err());
    }
}
