//! Installed programs, default programs, and those that start with the session.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib, Align};

use super::pins::{icon, pick, programs};
use crate::glyphs::{DOCUMENT, GLOBE, MAIL, MORE, MUSIC, PICTURE, STARTUP, VIDEO};
use crate::store;
use crate::ui::{Ui, View};
use crate::widgets::{self, button, column, combo, label, note, Row, Toggle};
use snowy_ui::glyph::{Glyph, FOLDER};
use snowy_ui::plain;

/// What the package manager knows about a program.
#[derive(Clone, Debug, Default, PartialEq)]
struct Package {
    version: String,
    vendor: String,
    size: u64,
    installed: i64,
}

struct App {
    info: gio::AppInfo,
    package: Option<Package>,
    row: Row,
    size: gtk::Label,
}

pub fn installed(view: &Rc<View>) {
    let search = gtk::Entry::builder().placeholder_text("Search apps").width_request(364).halign(Align::Start).build();
    let count = label("", "");
    count.set_hexpand(true);
    let list = column(4);
    let apps: Rc<Vec<RefCell<App>>> = Rc::new(programs().into_iter().map(|info| RefCell::new(app(view, info))).collect());
    let sorting = Rc::new(Cell::new(0));
    let show = {
        let (apps, search, sorting, list, count) = (apps.clone(), search.downgrade(), sorting.clone(), list.downgrade(), count.downgrade());
        Rc::new(move || {
            let (Some(search), Some(list), Some(count)) = (search.upgrade(), list.upgrade(), count.upgrade()) else { return };
            let wanted = plain(search.text().trim());
            widgets::clear(&list);
            let mut shown: Vec<_> = apps.iter().map(RefCell::borrow).filter(|app| plain(&app.info.name()).contains(&wanted)).collect();
            // The list is in order of names to begin with, and sorting keeps equal ones in place.
            match sorting.get() {
                1 => shown.reverse(),
                2 => shown.sort_by_key(|app| std::cmp::Reverse(app.package.as_ref().map(|p| p.size))),
                3 => shown.sort_by_key(|app| std::cmp::Reverse(app.package.as_ref().map(|p| p.installed))),
                _ => {}
            }
            shown.iter().for_each(|app| list.append(&app.row.area));
            count.set_label(&format!("{} {} found", shown.len(), if shown.len() == 1 { "app" } else { "apps" }));
        })
    };
    let again = show.clone();
    search.connect_changed(move |_| again());
    let again = show.clone();
    let order = combo(&["Name (A to Z)", "Name (Z to A)", "Size", "Date installed"], Some(0), move |index| {
        sorting.set(index);
        again();
    });
    let bar = gtk::Box::builder().spacing(12).css_classes(["bar"]).build();
    bar.append(&count);
    bar.append(&note("Sort by:", "small"));
    bar.append(&order);
    view.add(&search);
    view.add(&bar);
    view.add(&list);
    show();

    view.spawn(async move {
        let paths: Vec<Option<String>> = apps.iter().map(|app| desktop_file(&app.borrow().info)).collect();
        let packages = packages(&paths).await;
        for (app, package) in apps.iter().zip(packages) {
            let Some(package) = package else { continue };
            let mut app = app.borrow_mut();
            app.row.set_about(&package.describe());
            app.size.set_label(&glib::format_size(package.size));
            app.package = Some(package);
        }
        show();
    });
}

fn app(view: &Rc<View>, info: gio::AppInfo) -> App {
    let size = note("", "small");
    let menu = gtk::MenuButton::builder().child(&Glyph::with_width(MORE, 16, 1.8).area).css_classes(["flat"]).tooltip_text("More options").build();
    let row = Row::with_icon(Some(icon(&info, 32)), &info.name(), "").with(&size).with(&menu).card();
    row.area.add_css_class("app");
    let (ui, chosen) = (Rc::downgrade(&view.ui), info.clone());
    // Built when it is opened: most of these menus never are.
    menu.set_create_popup_func(move |menu| {
        let Some(ui) = ui.upgrade() else { return };
        let actions = column(0);
        let popover = gtk::Popover::builder().child(&actions).has_arrow(false).css_classes(["menu"]).build();
        let choices: [(&str, fn(&Ui, &gio::AppInfo)); 2] = [("Open", launch), ("Uninstall", uninstall)];
        for (text, action) in choices {
            let (ui, info, popover) = (Rc::downgrade(&ui), chosen.clone(), popover.downgrade());
            let choice = button(text, "choice", move |_| {
                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }
                if let Some(ui) = ui.upgrade() {
                    action(&ui, &info);
                }
            });
            if let Some(text) = choice.child().and_downcast::<gtk::Label>() {
                text.set_xalign(0.0);
            }
            actions.append(&choice);
        }
        menu.set_popover(Some(&popover));
    });
    App { info, package: None, row, size }
}

fn launch(ui: &Ui, info: &gio::AppInfo) {
    let context = WidgetExt::display(&ui.window).app_launch_context();
    if let Err(err) = info.launch(&[], Some(&context)) {
        ui.show_error(&format!("Could not start {}: {}", info.name(), err.message()));
    }
}

/// Hands over to the software manager; nothing is removed here.
fn uninstall(ui: &Ui, info: &gio::AppInfo) {
    let there = |name: &str| glib::find_program_in_path(name).is_some();
    let (id, name) = (info.id().unwrap_or_default(), info.name());
    let Some(command) = uninstall_command(there, &id, &name) else {
        return ui.show_error("No software manager was found. Remove the app with the tool of your distribution.");
    };
    snowy_ui::run(&command.iter().map(String::as_str).collect::<Vec<_>>());
}

fn uninstall_command(there: impl Fn(&str) -> bool, id: &str, name: &str) -> Option<Vec<String>> {
    let own = |all: &[&str]| Some(all.iter().map(|part| part.to_string()).collect());
    if there("plasma-discover") {
        // By name, since many programs are missing from the catalogue that knows IDs.
        own(&["plasma-discover", "--mode", "installed", "--search", name])
    } else if there("gnome-software") {
        own(&["gnome-software", &format!("--details={id}")])
    } else {
        None
    }
}

fn desktop_file(info: &gio::AppInfo) -> Option<String> {
    let path = info.downcast_ref::<gio::DesktopAppInfo>()?.filename()?;
    Some(path.to_str()?.to_owned())
}

/// Asks RPM which packages the programs come from. Without RPM, or for a Flatpak, there is no answer.
async fn packages(paths: &[Option<String>]) -> Vec<Option<Package>> {
    let mut all = vec!["rpm", "-qf", "--qf", "|%{VERSION}|%{VENDOR}|%{SIZE}|%{INSTALLTIME}\\n"];
    all.extend(paths.iter().flatten().map(String::as_str));
    // RPM fails when one file is unknown, but still prints a line for each.
    let mut answers = ask_rpm(&all).await.into_iter();
    paths.iter().map(|path| path.as_ref().and_then(|_| answers.next()).flatten()).collect()
}

async fn ask_rpm(command: &[&str]) -> Vec<Option<Package>> {
    let args: Vec<&std::ffi::OsStr> = command.iter().map(std::ffi::OsStr::new).collect();
    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_MERGE);
    launcher.setenv("LC_ALL", "C.UTF-8", true);
    let Ok(process) = launcher.spawn(&args) else { return Vec::new() };
    let text = process.communicate_utf8_future(None).await.ok().and_then(|(out, _)| out).unwrap_or_default();
    parse_packages(&text)
}

fn parse_packages(text: &str) -> Vec<Option<Package>> {
    let one = |line: &str| {
        let mut fields = line.strip_prefix('|')?.split('|');
        let (version, vendor) = (fields.next()?.to_owned(), fields.next()?.replace("(none)", ""));
        Some(Package { version, vendor, size: fields.next()?.parse().ok()?, installed: fields.next()?.parse().ok()? })
    };
    text.lines().map(one).collect()
}

impl Package {
    fn describe(&self) -> String {
        let date = glib::DateTime::from_unix_local(self.installed).and_then(|date| date.format("%x")).map(String::from);
        let parts = [self.version.clone(), self.vendor.clone(), date.unwrap_or_default()];
        parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("  |  ")
    }
}

struct Default {
    title: &'static str,
    glyph: &'static str,
    /// The first type decides which programs are offered.
    types: &'static [&'static str],
}

const DEFAULTS: [Default; 8] = [
    Default { title: "Web browser", glyph: GLOBE, types: &["x-scheme-handler/https", "x-scheme-handler/http", "text/html"] },
    Default { title: "Mail", glyph: MAIL, types: &["x-scheme-handler/mailto"] },
    Default {
        title: "Images", glyph: PICTURE,
        types: &["image/png", "image/jpeg", "image/webp", "image/gif", "image/bmp", "image/tiff", "image/avif"],
    },
    Default {
        title: "Videos", glyph: VIDEO,
        types: &["video/mp4", "video/x-matroska", "video/webm", "video/quicktime", "video/x-msvideo", "video/mpeg"],
    },
    Default {
        title: "Music", glyph: MUSIC,
        types: &["audio/mpeg", "audio/flac", "audio/ogg", "audio/mp4", "audio/x-wav", "audio/x-opus+ogg"],
    },
    Default { title: "Text files", glyph: DOCUMENT, types: &["text/plain"] },
    Default { title: "PDF documents", glyph: DOCUMENT, types: &["application/pdf"] },
    Default { title: "Folders", glyph: FOLDER, types: &["inode/directory"] },
];

pub fn defaults(view: &Rc<View>) {
    view.heading("Set defaults for file and link types");
    for kind in &DEFAULTS {
        let first = kind.types[0];
        let current = gio::AppInfo::default_for_type(first, false);
        let mut apps = gio::AppInfo::all_for_type(first);
        apps.retain(|info| info.should_show() || current.as_ref().is_some_and(|c| c.equal(info)));
        apps.sort_by_key(|info| info.name().to_lowercase());
        apps.dedup_by(|a, b| a.equal(b));
        if apps.is_empty() {
            Row::new(Some(kind.glyph), kind.title, "No installed app can open these").card().add_to(view);
            continue;
        }
        let chosen = apps.iter().position(|info| current.as_ref().is_some_and(|c| c.equal(info)));
        let names: Vec<_> = apps.iter().map(|info| info.name()).collect();
        let ui = Rc::downgrade(&view.ui);
        let choice = combo(&names, chosen, move |index| {
            let Some(ui) = ui.upgrade() else { return };
            let done = set_default(&apps[index], kind.types);
            // Shows what is in use now, with its icon.
            ui.reload("defaults");
            if let Err(err) = done {
                ui.show_error(&err);
            }
        });
        let image = current.as_ref().map(|info| icon(info, 24)).unwrap_or_else(|| Glyph::new(kind.glyph, 20).area.upcast());
        Row::with_icon(Some(image), kind.title, "").with(&choice).card().add_to(view);
    }
}

fn set_default(info: &gio::AppInfo, types: &[&str]) -> Result<(), String> {
    for (index, kind) in types.iter().enumerate() {
        // The other types only follow if the program knows them.
        if index > 0 && !gio::AppInfo::all_for_type(kind).iter().any(|other| other.equal(info)) {
            continue;
        }
        info.set_as_default_for_type(kind).map_err(|err| format!("Could not set the default app: {}", err.message()))?;
        // A list of the desktop, such as kde-mimeapps.list, goes before the user's own.
        let now = gio::AppInfo::default_for_type(kind, false);
        if !now.as_ref().is_some_and(|now| now.equal(info)) {
            let now = now.map_or("nothing".into(), |now| now.name());
            return Err(format!("Another list of default apps goes first for {kind}, so {now} is still used."));
        }
    }
    Ok(())
}

fn autostart() -> PathBuf {
    glib::user_config_dir().join("autostart")
}

pub fn startup(view: &Rc<View>) {
    let ui = Rc::downgrade(&view.ui);
    let add = button("Add app", "accent", move |_| {
        let Some(ui) = ui.upgrade() else { return };
        let weak = Rc::downgrade(&ui);
        pick(&ui, "Start an app when you sign in", move |info| {
            let Some(ui) = weak.upgrade() else { return };
            match add_startup(info) {
                Ok(()) => ui.reload("startup"),
                Err(err) => ui.show_error(&err),
            }
        });
    });
    Row::new(Some(STARTUP), "Startup apps", "Apps can be set to start when you sign in").with(&add).card().add_to(view);
    view.add(&gtk::Box::builder().height_request(8).build());

    let mut files: Vec<PathBuf> = match std::fs::read_dir(autostart()) {
        Ok(entries) => entries.flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|end| end == "desktop")).collect(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => return view.show_error(&format!("Could not read {}: {err}", autostart().display())),
    };
    files.sort();
    if files.is_empty() {
        view.add(&label("No apps start by themselves", "nothing"));
    }
    for path in files {
        match entry(&path) {
            Ok(entry) => startup_row(view, path, &entry).add_to(view),
            Err(err) => Row::new(Some(STARTUP), &path.file_name().unwrap_or_default().to_string_lossy(), &err).card().add_to(view),
        }
    }
}

struct Entry {
    name: String,
    command: String,
    icon: Option<String>,
    on: bool,
}

fn entry(path: &Path) -> Result<Entry, String> {
    let text = std::fs::read_to_string(path).map_err(|err| err.to_string())?;
    parse_entry(&text)
}

const GROUP: &str = "Desktop Entry";

fn load(text: &str) -> Result<glib::KeyFile, String> {
    let file = glib::KeyFile::new();
    let keep = glib::KeyFileFlags::KEEP_COMMENTS | glib::KeyFileFlags::KEEP_TRANSLATIONS;
    file.load_from_data(text, keep).map_err(|err| format!("Not a valid entry: {}", err.message()))?;
    Ok(file)
}

fn parse_entry(text: &str) -> Result<Entry, String> {
    let file = load(text)?;
    let name = file.locale_string(GROUP, "Name", None).map_err(|err| format!("Not a valid entry: {}", err.message()))?;
    Ok(Entry {
        name: name.into(),
        command: file.string(GROUP, "Exec").map(String::from).unwrap_or_default(),
        icon: file.string(GROUP, "Icon").ok().map(String::from),
        on: !file.boolean(GROUP, "Hidden").unwrap_or(false),
    })
}

/// The same file with only `Hidden` changed; the session leaves hidden entries out.
fn with_hidden(text: &str, hidden: bool) -> Result<String, String> {
    let file = load(text)?;
    file.set_boolean(GROUP, "Hidden", hidden);
    Ok(file.to_data().into())
}

fn startup_row(view: &Rc<View>, path: PathBuf, entry: &Entry) -> Row {
    let icon = match entry.icon.as_deref() {
        Some(name) if name.starts_with('/') => gtk::Image::from_file(name),
        name => gtk::Image::from_icon_name(name.unwrap_or("application-x-executable")),
    };
    icon.set_pixel_size(24);
    let ui = Rc::downgrade(&view.ui);
    let toggle = Toggle::new(entry.on, move |toggle, on| {
        let text = std::fs::read_to_string(&path).map_err(|err| format!("Could not read {}: {err}", path.display()));
        let done = text.and_then(|text| with_hidden(&text, !on)).and_then(|text| store::replace(&path, text.as_bytes()));
        if let (Err(err), Some(ui)) = (done, ui.upgrade()) {
            toggle.set(!on);
            ui.show_error(&err);
        }
    });
    Row::with_icon(Some(icon.upcast()), &entry.name, &entry.command).with(&toggle.area).card()
}

fn add_startup(info: &gio::AppInfo) -> Result<(), String> {
    let path = desktop_file(info).ok_or("This app has no file that can be copied.")?;
    let target = autostart().join(Path::new(&path).file_name().unwrap_or_default());
    if target.exists() {
        return Err(format!("{} is already in the list.", info.name()));
    }
    let bytes = std::fs::read(&path).map_err(|err| format!("Could not read {path}: {err}"))?;
    store::replace(&target, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_line_by_line() {
        let text = "|1.2|Fedora Project|2048|1795499099\nerror: file /x.desktop: No such file\n|3|(none)|10|5\n";
        let found = parse_packages(text);
        assert_eq!(found[0].as_ref().map(|p| (&*p.version, p.size)), Some(("1.2", 2048)));
        assert_eq!(found[1], None);
        assert_eq!(found[2].as_ref().map(|p| &*p.vendor), Some(""));
    }

    #[test]
    fn hidden_changes_nothing_else() {
        let text = "# mine\n[Desktop Entry]\nName=App\nName[tr]=Uygulama\nExec=app --tray\nX-Own=1\n\n[Desktop Action a]\nName=A\n";
        let off = with_hidden(text, true).unwrap();
        assert!(!parse_entry(&off).unwrap().on);
        for line in text.lines() {
            assert!(off.contains(line), "{line}");
        }
        assert!(parse_entry(&with_hidden(&off, false).unwrap()).unwrap().on);
        assert!(parse_entry(text).unwrap().on);
        assert!(parse_entry("nonsense").is_err());
    }

    #[test]
    fn uninstalling_is_left_to_the_software_manager() {
        let discover = uninstall_command(|name| name == "plasma-discover", "a.desktop", "An App").unwrap();
        assert_eq!(discover.last().map(String::as_str), Some("An App"));
        assert_eq!(uninstall_command(|name| name == "gnome-software", "a.desktop", "A").unwrap()[1], "--details=a.desktop");
        assert_eq!(uninstall_command(|_| false, "a", "A"), None);
    }
}
