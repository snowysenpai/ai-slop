//! Background, colours, Start and taskbar, all kept in shell.json.

use std::path::PathBuf;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib, Align};

use super::{children, pins};
use crate::glyphs::{BRUSH, CHECK, CLOCK, KEY, LOCK_SCREEN, PALETTE, PICTURE, TASKBAR};
use crate::store;
use crate::ui::{Ui, View, ACCENT};
use crate::widgets::{self, button, combo, framed, label, preview, texture, Expander, Row, Toggle};
use snowy_ui::glyph::Glyph;
use snowy_ui::look::{self, Look, Material, MATERIALS};

pub fn build(view: &Rc<View>) {
    let top = hero(view);
    let right = widgets::column(10);
    right.add_css_class("themes");
    right.append(&label("Select a theme to apply", "strong"));
    right.append(&widgets::themes(view, "personalization"));
    top.append(&right);
    view.add(&top);
    children(view);
}

pub fn themes(view: &Rc<View>) {
    view.add(&hero(view));
    let now = Row::new(Some(BRUSH), "Current theme", "A theme sets the background and the accent color. Both can be changed on their own later.");
    let expander = Expander::new(now, true);
    let area = widgets::column(0);
    area.add_css_class("details");
    area.append(&widgets::themes(view, "themes"));
    expander.add(&area);
    expander.add_to(view);
    view.heading("Related settings");
    for id in ["background", "colors"] {
        view.add(&super::card(view, id));
    }
}

pub fn lock_screen(view: &Rc<View>) {
    let own = store::string("lock_wallpaper");
    let ui = Rc::downgrade(&view.ui);
    let kind = combo(&["Same as the desktop", "Picture"], Some(usize::from(own.is_some())), move |index| {
        let Some(ui) = ui.upgrade() else { return };
        if index == 0 {
            save(&ui, "lockscreen", "lock_wallpaper", None);
        } else {
            browse(&ui, "lockscreen", "lock_wallpaper");
        }
    });
    Row::new(Some(LOCK_SCREEN), "Personalize your lock screen", own.as_deref().unwrap_or("")).with(&kind).card().add_to(view);
    if own.is_some_and(|path| !std::path::Path::new(&path).is_file()) {
        view.show_error("The lock screen picture is no longer there. The lock screen shows the background of the desktop instead.");
    }
    let try_it = button("Lock now", "normal", |_| snowy_ui::run(&["loginctl", "lock-session"]));
    Row::new(Some(KEY), "Lock this PC", "Super+L does the same").with(&try_it).card().add_to(view);
}

fn hero(view: &View) -> gtk::Box {
    let hero = gtk::Box::builder().css_classes(["hero"]).build();
    hero.append(&preview(view, 248));
    hero
}

/// Saves a key and shows the page again, since its preview shows the change.
fn save(ui: &Rc<Ui>, page: &str, key: &str, value: Option<serde_json::Value>) {
    if ui.save(key, value) {
        ui.reload(page);
    }
}

pub fn background(view: &Rc<View>) {
    view.add(&hero(view));
    let picture = store::string("wallpaper");
    let ui = Rc::downgrade(&view.ui);
    let kind = combo(&["Picture", "Theme background"], Some(usize::from(picture.is_none())), move |index| {
        let Some(ui) = ui.upgrade() else { return };
        if index == 1 {
            save(&ui, "background", "wallpaper", None);
        } else {
            browse(&ui, "background", "wallpaper");
        }
    });
    let expander = Expander::new(
        Row::new(Some(PICTURE), "Personalize your background", "A picture of your own, or the background of your theme").with(&kind), true,
    );
    if let Some(path) = &picture {
        expander.add(&Row::new(None, "Current picture", path).area);
        if !std::path::Path::new(path).is_file() {
            view.show_error(&format!("The background picture {path} is no longer there. The desktop shows the theme instead."));
        }
    }
    let recent = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .max_children_per_line(8)
        .column_spacing(4)
        .row_spacing(4)
        .halign(Align::Start)
        .build();
    let area = widgets::column(8);
    area.add_css_class("details");
    area.append(&label("From your Pictures folder", ""));
    area.append(&recent);
    area.set_visible(false);
    expander.add(&area);
    let ui = Rc::downgrade(&view.ui);
    let browse_button = button("Browse photos", "normal", move |_| {
        if let Some(ui) = ui.upgrade() {
            browse(&ui, "background", "wallpaper");
        }
    });
    expander.add(&Row::new(None, "Choose a photo", "").with(&browse_button).area);
    expander.add_to(view);

    let weak = Rc::downgrade(&view.ui);
    view.spawn(async move {
        for path in gtk::gio::spawn_blocking(pictures).await.unwrap_or_default() {
            let path = path.to_string_lossy().into_owned();
            // A file that only looks like a picture is left out.
            let Ok(small) = texture(path.clone(), 240).await else { continue };
            let picture = gtk::Picture::builder().paintable(&small).css_classes(["thumbnail"]).build();
            picture.set_overflow(gtk::Overflow::Hidden);
            let choice = gtk::Button::builder().child(&framed(&picture, 90, 90)).css_classes(["thumbnail"]).tooltip_text(&path).build();
            let ui = weak.clone();
            choice.connect_clicked(move |_| {
                if let Some(ui) = ui.upgrade() {
                    save(&ui, "background", "wallpaper", Some(path.clone().into()));
                }
            });
            recent.append(&choice);
            area.set_visible(true);
        }
    });
}

/// The newest pictures in the user's Pictures folder.
fn pictures() -> Vec<PathBuf> {
    let folder = glib::user_special_dir(glib::UserDirectory::Pictures).unwrap_or_else(|| glib::home_dir().join("Pictures"));
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut found: Vec<_> = entries
        .flatten()
        .filter(|entry| is_picture(&entry.file_name().to_string_lossy()))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    found.sort_by(|a, b| b.cmp(a));
    found.into_iter().take(8).map(|(_, path)| path).collect()
}

fn is_picture(name: &str) -> bool {
    let end = name.rsplit_once('.').map(|(_, end)| end.to_lowercase());
    end.is_some_and(|end| ["jpg", "jpeg", "png", "webp", "avif", "jxl"].contains(&&*end))
}

fn browse(ui: &Rc<Ui>, page: &'static str, key: &'static str) {
    let ui = ui.clone();
    ui.clone().act(async move {
        let chosen = widgets::choose_file(&ui, "Choose a background picture", &widgets::pictures_only()).await;
        let Ok(Some(path)) = chosen else {
            // Puts the list back to what is in use.
            ui.reload(page);
            return chosen.map(drop);
        };
        texture(path.clone(), 100).await.map_err(|err| format!("This picture cannot be used: {err}"))?;
        save(&ui, page, key, Some(path.into()));
        Ok(())
    });
}

/// The first is the colour of the desktop without a choice.
const COLORS: [&str; 45] = [
    ACCENT, "#ffb900", "#ff8c00", "#f7630c", "#ca5010", "#da3b01", "#ef6950", "#d13438", "#ff4343",
    "#e74856", "#e81123", "#ea005e", "#c30052", "#e3008c", "#bf0077", "#c239b3", "#9a0089", "#0078d4",
    "#0063b1", "#8e8cd8", "#6b69d6", "#8764b8", "#744da9", "#b146c2", "#881798", "#0099bc", "#2d7d9a",
    "#00b7c3", "#038387", "#00b294", "#018574", "#00cc6a", "#10893e", "#7a7574", "#5d5a58", "#68768a",
    "#515c6b", "#567c73", "#486860", "#498205", "#107c10", "#767676", "#4c4a48", "#69797e", "#647c64",
];

pub fn colors(view: &Rc<View>) {
    view.add(&hero(view));
    let current = store::string("accent").unwrap_or_else(|| ACCENT.into()).to_lowercase();
    let swatch = gtk::DrawingArea::builder().content_width(22).content_height(22).build();
    paint(&swatch, &current);
    let expander = Expander::new(Row::new(Some(PALETTE), "Accent color", "Used by the taskbar, Start and these settings").with(&swatch), true);
    let grid = gtk::Grid::builder().column_spacing(5).row_spacing(5).halign(Align::Start).build();
    for (index, color) in COLORS.into_iter().enumerate() {
        let area = gtk::DrawingArea::builder().content_width(48).content_height(48).build();
        paint(&area, color);
        let inside = gtk::Overlay::builder().child(&area).build();
        if color == current {
            let mark = gtk::Box::builder().css_classes(["check"]).halign(Align::End).valign(Align::Start).build();
            mark.append(&Glyph::new(CHECK, 12).area);
            inside.add_overlay(&mark);
        }
        let choice = gtk::Button::builder().child(&inside).css_classes(["swatch"]).tooltip_text(color).build();
        if color == current {
            choice.add_css_class("on");
        }
        let ui = Rc::downgrade(&view.ui);
        choice.connect_clicked(move |_| {
            if let Some(ui) = ui.upgrade() {
                set_accent(&ui, color);
            }
        });
        grid.attach(&choice, index as i32 % 9, index as i32 / 9, 1, 1);
    }
    let effects = Row::new(Some(PICTURE), "Transparency effects", "The taskbar and panels let what is behind them shine through");
    effects.with(&flag(view, look::TRANSPARENCY, true).area).card().add_to(view);
    let area = widgets::column(10);
    area.add_css_class("details");
    area.append(&label("Colors", ""));
    area.append(&grid);
    expander.add(&area);
    let ui = Rc::downgrade(&view.ui);
    let custom = button("View colors", "normal", move |_| {
        let Some(ui) = ui.upgrade() else { return };
        let dialog = gtk::ColorDialog::builder().title("Custom accent color").with_alpha(false).build();
        let old = gdk::RGBA::parse(&*current).ok();
        glib::spawn_future_local(async move {
            // Closing the dialog is not an error.
            if let Ok(color) = dialog.choose_rgba_future(Some(&ui.window), old.as_ref()).await {
                set_accent(&ui, &hex(&color));
            }
        });
    });
    let name = if COLORS.iter().any(|color| store::string("accent").is_none_or(|own| own.eq_ignore_ascii_case(color))) { "" } else { "In use" };
    expander.add(&Row::new(None, "Custom color", name).with(&custom).area);
    expander.add_to(view);
}

fn set_accent(ui: &Rc<Ui>, color: &str) {
    if ui.save("accent", Some(color.into())) {
        ui.show_accent();
        ui.reload("colors");
    }
}

fn hex(color: &gdk::RGBA) -> String {
    let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(color.red()), byte(color.green()), byte(color.blue()))
}

fn paint(area: &gtk::DrawingArea, color: &str) {
    let Ok(color) = gdk::RGBA::parse(color) else { return };
    area.set_overflow(gtk::Overflow::Hidden);
    area.add_css_class("color");
    area.set_draw_func(move |_, cr, _, _| {
        cr.set_source_rgb(color.red().into(), color.green().into(), color.blue().into());
        // A failed drawing leaves the square empty.
        cr.paint().ok();
    });
}

/// A switch for one key.
pub fn flag(view: &Rc<View>, key: &'static str, default: bool) -> Toggle {
    let ui = Rc::downgrade(&view.ui);
    Toggle::new(store::flag(key, default), move |toggle, on| {
        if ui.upgrade().is_some_and(|ui| !ui.save(key, Some(on.into()))) {
            toggle.set(!on);
        }
    })
}

pub fn start(view: &Rc<View>) {
    report_damage(view);
    view.heading("Layout options");
    let recent = Row::new(Some(CLOCK), "Recent", "Show recently opened files in Start").with(&flag(view, "show_recent", true).area);
    recent.card().add_to(view);
    pins::editor(view, "start");
}

pub fn taskbar(view: &Rc<View>) {
    report_damage(view);
    let left = store::string("taskbar_align").as_deref() == Some("left");
    let ui = Rc::downgrade(&view.ui);
    let align = combo(&["Center", "Left"], Some(usize::from(left)), move |index| {
        if let Some(ui) = ui.upgrade() {
            ui.save("taskbar_align", Some(["center", "left"][index].into()));
        }
    });
    let expander = Expander::new(Row::new(Some(TASKBAR), "Taskbar behaviors", "Alignment and clock"), true);
    expander.add(&Row::new(None, "Taskbar icon alignment", "Choose how your icons are positioned on the taskbar").with(&align).area);
    expander.add(&Row::new(None, "Show the taskbar on all displays", "Otherwise only on the built-in one").with(&flag(view, "taskbar_everywhere", true).area).area);
    const APPS: [&str; 3] = ["all", "main", "own"];
    let chosen = store::string("taskbar_apps").and_then(|kind| APPS.iter().position(|k| *k == kind)).unwrap_or(0);
    let ui = Rc::downgrade(&view.ui);
    let apps = combo(&["All taskbars", "Main taskbar and taskbar where window is open", "Taskbar where window is open"], Some(chosen), move |index| {
        if let Some(ui) = ui.upgrade() {
            ui.save("taskbar_apps", Some(APPS[index].into()));
        }
    });
    expander.add(&Row::new(None, "Show my taskbar apps on", "When using multiple displays").with(&apps).area);
    expander.add(&Row::new(None, "Show seconds in the clock", "Uses a little more power").with(&flag(view, "clock_seconds", false).area).area);
    expander.add(&Row::new(None, "24-hour clock", "").with(&flag(view, "clock_24h", true).area).area);
    expander.add_to(view);
    looks(view);
    pins::editor(view, "taskbar");
}

/// How see-through the taskbar is, and what is different with a maximized window or while Start is open.
fn looks(view: &Rc<View>) {
    let expander = Expander::new(Row::new(Some(PALETTE), "Taskbar appearance", "Transparency, blur and color"), true);
    let states = [
        (look::TASKBAR, "On the desktop", "The usual look"),
        (look::TASKBAR_MAXIMIZED, "With a maximized window", "On the display that shows the window"),
        (look::TASKBAR_START, "While Start is open", ""),
    ];
    for (key, title, about) in states {
        let saved = Look::saved(key);
        // Only the usual look has nothing to fall back on.
        let same = usize::from(key != look::TASKBAR);
        let names: Vec<&str> = ["Same as on the desktop"].into_iter().take(same).chain(MATERIALS.map(|(_, name)| name)).collect();
        let chosen = match &saved {
            Some(look) => MATERIALS.iter().position(|(m, _)| *m == look.material).map(|index| index + same),
            None => Some(0),
        };
        let ui = Rc::downgrade(&view.ui);
        let choice = combo(&names, chosen, move |index| {
            let Some(ui) = ui.upgrade() else { return };
            let look = index.checked_sub(same).and_then(|index| MATERIALS.get(index)).map(|(material, _)| Look::new(*material));
            if ui.save(key, look.map(|look| look.write())) {
                ui.reload("taskbar");
            }
        });
        expander.add(&Row::new(None, title, about).with(&choice).area);
        let Some(look) = saved.filter(|look| look.material != Material::Normal) else { continue };
        expander.add(&tint(view, key, &look).area);
    }
    expander.add_to(view);
}

/// Colour and strength of a look.
fn tint(view: &Rc<View>, key: &'static str, look: &Look) -> Row {
    let swatch = gtk::DrawingArea::builder().content_width(22).content_height(22).build();
    paint(&swatch, &look.color);
    let choose = gtk::Button::builder().child(&swatch).css_classes(["swatch"]).tooltip_text("Color").valign(Align::Center).build();
    let (ui, old) = (Rc::downgrade(&view.ui), look.clone());
    choose.connect_clicked(move |_| {
        let Some(ui) = ui.upgrade() else { return };
        let dialog = gtk::ColorDialog::builder().title("Taskbar color").with_alpha(false).build();
        let old = old.clone();
        glib::spawn_future_local(async move {
            // Closing the dialog is not an error.
            let Ok(color) = dialog.choose_rgba_future(Some(&ui.window), gdk::RGBA::parse(&*old.color).ok().as_ref()).await else { return };
            // The slider may have been moved since.
            let look = Look { color: hex(&color), ..Look::saved(key).unwrap_or(old) };
            if ui.save(key, Some(look.write())) {
                ui.reload("taskbar");
            }
        });
    });
    if look.material == Material::Opaque {
        return Row::new(None, "Color", "").with(&choose);
    }
    let (ui, old) = (Rc::downgrade(&view.ui), look.clone());
    let (slider, _) = widgets::slider(0.0, f64::from(look.opacity), move |value| {
        if let Some(ui) = ui.upgrade() {
            let look = Look { opacity: value.round() as u8, ..Look::saved(key).unwrap_or(old.clone()) };
            ui.save(key, Some(look.write()));
        }
    });
    Row::new(None, "Color and its strength", "At 0 only what is behind shows").with(&choose).with(&slider)
}

pub fn report_damage(view: &View) {
    if let Err(err) = store::read() {
        view.show_error(&err);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_can_be_read_and_written() {
        for color in COLORS {
            assert_eq!(hex(&gdk::RGBA::parse(color).unwrap()), color);
        }
    }

    #[test]
    fn pictures_by_name() {
        assert!(is_picture("a.JPG") && is_picture("b.c.webp"));
        assert!(!is_picture("png") && !is_picture("notes.txt"));
    }
}
