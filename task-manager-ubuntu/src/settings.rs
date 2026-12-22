//! Settings kept between runs as `key=value` lines.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::str::FromStr;

use gtk::glib;

#[derive(Clone)]
pub struct Settings {
    values: Rc<RefCell<BTreeMap<String, String>>>,
    path: PathBuf,
}

fn parse(text: &str) -> BTreeMap<String, String> {
    text.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_owned(), v.to_owned())).collect()
}

impl Settings {
    pub fn load() -> Self {
        // Versions before 0.2 used a file called `state`, whose columns no longer exist.
        let path = glib::user_config_dir().join("task-manager-ubuntu").join("settings");
        let values = fs::read_to_string(&path).map(|t| parse(&t)).unwrap_or_default();
        Self { values: Rc::new(RefCell::new(values)), path }
    }

    pub fn get<T: FromStr>(&self, key: &str) -> Option<T> {
        self.values.borrow().get(key)?.parse().ok()
    }

    pub fn set(&self, key: &str, value: impl ToString) {
        let value = value.to_string();
        if self.values.borrow().get(key) == Some(&value) {
            return;
        }
        self.values.borrow_mut().insert(key.to_owned(), value);
        self.save();
    }

    fn save(&self) {
        if let Some(dir) = self.path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let text: String = self.values.borrow().iter().map(|(k, v)| format!("{k}={v}\n")).collect();
        if let Err(e) = fs::write(&self.path, text) {
            eprintln!("could not save settings: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn values_may_contain_equals_signs_and_be_empty() {
        let v = super::parse("a=1\nb=\nc=x=y\nbroken\n");
        assert_eq!((v["a"].as_str(), v["b"].as_str(), v["c"].as_str(), v.len()), ("1", "", "x=y", 3));
    }
}
