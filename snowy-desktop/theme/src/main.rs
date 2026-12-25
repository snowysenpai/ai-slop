//! Writes the look that programs take from their toolkit: mouse pointers for all of them, and the window buttons of
//! those that draw their own title bar, such as Chrome. Run by data/snowy-session at every sign-in, with the folder for
//! the data of the user. Nothing changes for other desktops: the settings that choose this look only count for programs
//! with the DCONF_PROFILE written here. With --share it only tells the login screen how the desktop looks.

mod buttons;
mod pointers;
mod share;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub type Failed = Box<dyn std::error::Error>;

const INTERFACE: &str = "org/gnome/desktop/interface";
const WINDOWS: &str = "org/gnome/desktop/wm/preferences";
const SETTINGS: [(&str, &str, &str); 5] = [
    (INTERFACE, "gtk-theme", "Snowy"),
    (INTERFACE, "icon-theme", "Snowy"),
    (INTERFACE, "cursor-theme", "Snowy"),
    (WINDOWS, "button-layout", "icon:minimize,maximize,close"),
    // Double clicks on title bars that programs draw themselves.
    (WINDOWS, "action-double-click-titlebar", "toggle-maximize"),
];

fn main() -> Result<(), Failed> {
    let data = PathBuf::from(std::env::args().nth(1).ok_or("usage: snowy-theme DATA_FOLDER | --share")?);
    if data.as_os_str() == "--share" {
        return share::share();
    }
    let icons = data.join("icons/Snowy");
    pointers::write(&icons)?;
    buttons::write(&icons, &data.join("themes/Snowy"))?;
    // For everything that is not drawn here.
    let others = Some(chosen("icon-theme")).filter(|name| !name.is_empty() && name != "Snowy");
    fs::write(icons.join("index.theme"), index(others.as_deref().unwrap_or("Adwaita")))?;
    settings(&data.join("snowy/dconf"))
}

/// What the user chose, below the settings written here.
fn chosen(key: &str) -> String {
    let answer = Command::new("gsettings").args(["get", "org.gnome.desktop.interface", key]).env_remove("DCONF_PROFILE").output();
    answer.map(|a| String::from_utf8_lossy(&a.stdout).trim().trim_matches('\'').to_owned()).unwrap_or_default()
}

fn index(inherits: &str) -> String {
    format!(
        "[Icon Theme]\nName=Snowy\nComment=Mouse pointers and window buttons of the Snowy desktop\nInherits={inherits},hicolor\n\
         Directories=symbolic/actions\n\n\
         [symbolic/actions]\nContext=Actions\nSize=16\nMinSize=8\nMaxSize=512\nType=Scalable\n"
    )
}

/// Settings that lie over those of the user, who can neither see nor lose anything by it.
fn settings(folder: &Path) -> Result<(), Failed> {
    let keys = folder.join("keys");
    fs::create_dir_all(keys.join("locks"))?;
    let (mut values, mut locks) = (String::new(), String::new());
    for (path, key, value) in SETTINGS {
        values += &format!("[{path}]\n{key}='{value}'\n\n");
        // Without a lock, the value of the user would count.
        locks += &format!("/{path}/{key}\n");
    }
    fs::write(keys.join("look"), values)?;
    fs::write(keys.join("locks/look"), locks)?;
    let look = folder.join("look");
    if !Command::new("dconf").arg("compile").arg(&look).arg(&keys).status()?.success() {
        return Err("dconf could not store the settings".into());
    }
    let usual = fs::read_to_string("/etc/dconf/profile/user").unwrap_or_else(|_| "user-db:user\n".into());
    // Last, as programs must not find a profile without its settings.
    fs::write(folder.join("profile"), format!("{}\nfile-db:{}\n", usual.trim_end(), look.display()))?;
    Ok(())
}
