//! The user's name, picture and way of signing in, from AccountsService.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk_pixbuf, gio, glib, Align};

use super::children;
use crate::dbus::{self, get, Properties};
use crate::glyphs::{CLOCK, KEY, PICTURE};
use crate::ui::{Ui, View};
use crate::widgets::{self, button, column, details, label, Avatar, Expander, Row};
use snowy_ui::glyph::{LOCK, PERSON};

const SERVICE: &str = "org.freedesktop.Accounts";
const USER: &str = "org.freedesktop.Accounts.User";

async fn path() -> Result<String, String> {
    let name = glib::user_name().to_string_lossy().into_owned();
    let found = dbus::call(SERVICE, "/org/freedesktop/Accounts", SERVICE, "FindUserByName", Some((name,).to_variant())).await?;
    found.child_value(0).str().map(str::to_owned).ok_or("The account was not found.".into())
}

async fn user() -> Result<Properties, String> {
    dbus::properties(SERVICE, &path().await?, USER).await
}

fn full_name(user: &Properties) -> String {
    get(user, "RealName").filter(|name: &String| !name.is_empty()).or_else(|| get(user, "UserName")).unwrap_or_default()
}

fn role(user: &Properties) -> &'static str {
    if get(user, "AccountType") == Some(1) { "Administrator" } else { "Standard user" }
}

/// Fills in the picture and name above the navigation.
pub fn show_user(ui: &Rc<Ui>) {
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        // Without the service the name the system knows stays there; the pages say what is wrong.
        if let Ok(user) = user().await {
            ui.name.set_label(&full_name(&user));
            ui.avatar.show(&get::<String>(&user, "IconFile").unwrap_or_default()).await;
        }
    });
}

fn hero(view: &Rc<View>) -> gtk::Box {
    let avatar = Avatar::new(100);
    let (name, role_text) = (label("", "big"), label("", ""));
    let texts = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(Align::Center).build();
    texts.append(&name);
    texts.append(&label("Local account", ""));
    texts.append(&role_text);
    let hero = gtk::Box::builder().spacing(12).css_classes(["hero"]).build();
    hero.append(&avatar.area);
    hero.append(&texts);
    let weak = Rc::downgrade(view);
    view.spawn(async move {
        match user().await {
            Ok(user) => {
                name.set_label(&full_name(&user));
                role_text.set_label(role(&user));
                avatar.show(&get::<String>(&user, "IconFile").unwrap_or_default()).await;
            }
            Err(err) => {
                if let Some(view) = weak.upgrade() {
                    view.show_error(&err);
                }
            }
        }
    });
    hero
}

pub fn build(view: &Rc<View>) {
    view.add(&hero(view));
    view.heading("Account settings");
    children(view);
}

pub fn info(view: &Rc<View>) {
    view.add(&hero(view));
    view.heading("Adjust your info");
    let ui = Rc::downgrade(&view.ui);
    let browse = button("Browse files", "normal", move |_| {
        if let Some(ui) = ui.upgrade() {
            choose_picture(&ui);
        }
    });
    Row::new(Some(PICTURE), "Profile photo", "Shown here and on the sign-in screen").with(&browse).card().add_to(view);
    let ui = Rc::downgrade(&view.ui);
    let rename = button("Change", "normal", move |_| {
        if let Some(ui) = ui.upgrade() {
            change_name(&ui);
        }
    });
    Row::new(Some(PERSON), "Your name", "The name shown on this PC; your user name stays the same").with(&rename).card().add_to(view);
}

fn choose_picture(ui: &Rc<Ui>) {
    let ui = ui.clone();
    ui.clone().act(async move {
        let filter = widgets::pictures_only();
        let Some(path) = widgets::choose_file(&ui, "Choose a profile photo", &filter).await? else { return Ok(()) };
        let small = gio::spawn_blocking(move || shrink(path.as_ref())).await.unwrap_or_else(|_| Err("The picture could not be read.".into()))?;
        set("SetIconFile", &small).await?;
        refresh(&ui);
        Ok(())
    });
}

/// The service refuses files over one megabyte, so it gets a small square copy.
fn shrink(path: &std::path::Path) -> Result<String, String> {
    let failed = |err: glib::Error| format!("This picture cannot be used: {}", err.message());
    let picture = gdk_pixbuf::Pixbuf::from_file(path).map_err(failed)?;
    let picture = picture.apply_embedded_orientation().unwrap_or(picture);
    let side = picture.width().min(picture.height());
    let square = picture.new_subpixbuf((picture.width() - side) / 2, (picture.height() - side) / 2, side, side);
    let small = square.scale_simple(side.min(512), side.min(512), gdk_pixbuf::InterpType::Bilinear).ok_or("Not enough memory.")?;
    let folder = glib::user_cache_dir().join("snowy");
    std::fs::create_dir_all(&folder).map_err(|err| format!("Could not create {}: {err}", folder.display()))?;
    let target = folder.join("profile.png");
    small.savev(&target, "png", &[]).map_err(failed)?;
    Ok(target.to_string_lossy().into_owned())
}

async fn set(method: &str, value: &str) -> Result<(), String> {
    dbus::call(SERVICE, &path().await?, USER, method, Some((value,).to_variant())).await.map(drop)
}

fn refresh(ui: &Rc<Ui>) {
    show_user(ui);
    ui.reload("info");
}

fn change_name(ui: &Rc<Ui>) {
    let content = column(8);
    let entry = gtk::Entry::builder().text(ui.name.label()).activates_default(true).build();
    content.append(&entry);
    let (weak, field) = (Rc::downgrade(ui), entry.clone());
    widgets::dialog(&ui.window, "Change your name", &content, "Save", move |_| {
        let name = field.text().trim().to_owned();
        let Some(ui) = weak.upgrade().filter(|_| valid_name(&name)) else { return false };
        ui.clone().act(async move {
            set("SetRealName", &name).await?;
            refresh(&ui);
            Ok(())
        });
        true
    });
    entry.grab_focus();
}

/// The name is kept in /etc/passwd, where colons separate fields.
fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.contains([':', ',', '=']) && !name.chars().any(char::is_control)
}

pub fn signin(view: &Rc<View>) {
    let weak = Rc::downgrade(view);
    view.spawn(async move {
        let answer = user().await;
        let Some(view) = weak.upgrade() else { return };
        let user = match answer {
            Ok(user) => user,
            Err(err) => return view.show_error(&err),
        };
        view.heading("Ways to sign in");
        Row::new(Some(KEY), "Password", password(&user)).card().add_to(&view);
        let automatic = if get(&user, "AutomaticLogin") == Some(true) { "On: this PC signs in without asking" } else { "Off" };
        Row::new(Some(LOCK), "Automatic sign-in", automatic).card().add_to(&view);
        let last = get::<i64>(&user, "LoginTime").filter(|time| *time > 0).and_then(|time| {
            Some(glib::DateTime::from_unix_local(time).ok()?.format("%x %H:%M").ok()?.to_string())
        });
        Row::new(Some(CLOCK), "Last sign-in", &last.unwrap_or_else(|| "Unknown".into())).card().add_to(&view);
        view.heading("Account");
        let expander = Expander::new(Row::new(Some(PERSON), "Account details", ""), true);
        expander.add(&details(&[
            ("User name", get(&user, "UserName").unwrap_or_default()),
            ("Account type", role(&user).into()),
            ("User ID", get::<u64>(&user, "Uid").map(|uid| uid.to_string()).unwrap_or_default()),
            ("Home folder", get(&user, "HomeDirectory").unwrap_or_default()),
            ("Shell", get(&user, "Shell").unwrap_or_default()),
        ]));
        expander.add_to(&view);
    });
}

fn password(user: &Properties) -> &'static str {
    match (get(user, "Locked"), get::<i32>(user, "PasswordMode")) {
        (Some(true), _) => "This account is locked",
        (_, Some(0)) => "You sign in with your account's password",
        (_, Some(1)) => "A new password must be set at the next sign-in",
        (_, Some(2)) => "This account has no password",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_break_the_account_file() {
        assert!(valid_name("Ayşe Yılmaz"));
        assert!(!valid_name("") && !valid_name("a:b") && !valid_name("a\nb"));
    }

    #[test]
    fn account_in_words() {
        let user = Properties::from([
            ("RealName".to_owned(), "".to_variant()), ("UserName".to_owned(), "ayse".to_variant()),
            ("AccountType".to_owned(), 1i32.to_variant()), ("PasswordMode".to_owned(), 2i32.to_variant()),
        ]);
        assert_eq!((&*full_name(&user), role(&user), password(&user)), ("ayse", "Administrator", "This account has no password"));
    }
}
