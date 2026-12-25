//! The settings tab. Changes are collected and only count once the user saves them.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{gio, glib, Align, Orientation};
use snowy_ui::glyph::{Glyph, CHEVRON_RIGHT, GEAR, PLUS};

use crate::config::{path, Config, Cursor, Profile, SCHEMES};
use crate::tab::confirm;
use crate::{glyphs, window};

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Startup,
    Interaction,
    Appearance,
    Schemes,
    Rendering,
    Compatibility,
    Actions,
    Defaults,
    Profile(usize),
}

const PAGES: [(Page, &str, &str); 7] = [
    (Page::Startup, "Startup", glyphs::STARTUP),
    (Page::Interaction, "Interaction", glyphs::INTERACTION),
    (Page::Appearance, "Appearance", glyphs::BRUSH),
    (Page::Schemes, "Color schemes", glyphs::PALETTE),
    (Page::Rendering, "Rendering", glyphs::SCREEN),
    (Page::Compatibility, "Compatibility", glyphs::TOOLS),
    (Page::Actions, "Actions", glyphs::KEYBOARD),
];

/// Words that lead to a page, for the search box.
const WORDS: [(Page, &str); 8] = [
    (Page::Startup, "startup default profile launch size columns rows"),
    (Page::Interaction, "interaction copy selection warn paste close"),
    (Page::Appearance, "appearance tabs position width compact"),
    (Page::Schemes, "color schemes colours theme campbell"),
    (Page::Rendering, "rendering software graphics"),
    (Page::Compatibility, "compatibility ambiguous width reset"),
    (Page::Actions, "actions keyboard shortcuts keys"),
    (Page::Defaults, "defaults font size cursor blink history scrollback"),
];

struct Settings {
    window: gtk::Window,
    draft: RefCell<Config>,
    page: Cell<Page>,
    navigation: gtk::Box,
    content: gtk::Box,
    search: gtk::Entry,
    save: gtk::Button,
    discard: gtk::Button,
    problem: gtk::Label,
}

pub fn build(window: &gtk::Window) -> gtk::Widget {
    let vertical = |class: &str| gtk::Box::builder().orientation(Orientation::Vertical).css_classes([class]).build();
    let scroll = |child: &gtk::Widget| gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(child).build();
    let search = gtk::Entry::builder().placeholder_text("Search for settings").css_classes(["search"]).build();
    let navigation = vertical("navigation");
    let file = nav_row(&Glyph::new(GEAR, 18).area, "Open JSON file");
    let side = vertical("side");
    side.append(&search);
    side.append(&scroll(navigation.upcast_ref()));
    side.append(&file);

    let content = vertical("page");
    let problem = gtk::Label::builder().css_classes(["problem"]).xalign(0.0).hexpand(true).wrap(true).build();
    let save = gtk::Button::builder().label("Save").css_classes(["push", "blue"]).build();
    let discard = gtk::Button::builder().label("Discard changes").css_classes(["push"]).build();
    let bottom = gtk::Box::builder().spacing(8).css_classes(["save-bar"]).build();
    bottom.append(&problem);
    bottom.append(&save);
    bottom.append(&discard);
    let main = vertical("main-side");
    main.set_hexpand(true);
    main.append(&scroll(content.upcast_ref()));
    main.append(&bottom);
    let all = gtk::Box::builder().css_classes(["settings"]).build();
    all.append(&side);
    all.append(&main);

    let this = Rc::new(Settings {
        window: window.clone(),
        draft: RefCell::new(window::config()),
        page: Cell::new(Page::Startup),
        navigation,
        content,
        search,
        save,
        discard,
        problem,
    });
    file.connect_clicked(this.with(|s| s.open_file()));
    this.save.connect_clicked(this.with(|s| {
        let saved = window::set_config(s.draft.borrow().clone());
        s.problem.set_label(saved.as_ref().err().map_or("", String::as_str));
        s.draft.replace(if saved.is_ok() { window::config() } else { s.draft.borrow().clone() });
        s.fill();
    }));
    this.discard.connect_clicked(this.with(|s| {
        s.draft.replace(window::config());
        s.problem.set_label("");
        s.fill();
    }));
    let weak = Rc::downgrade(&this);
    this.search.connect_changed(move |_| {
        if let Some(this) = weak.upgrade() {
            this.fill_navigation();
        }
    });
    this.fill();
    // The page lives as long as its widgets.
    let keep = RefCell::new(Some(this));
    all.connect_destroy(move |_| drop(keep.take()));
    all.upcast()
}

fn clear(area: &gtk::Box) {
    while let Some(child) = area.first_child() {
        area.remove(&child);
    }
}

fn nav_row(icon: &impl IsA<gtk::Widget>, text: &str) -> gtk::Button {
    let line = gtk::Box::builder().spacing(15).build();
    line.append(icon);
    line.append(&gtk::Label::new(Some(text)));
    gtk::Button::builder().child(&line).css_classes(["place"]).build()
}

/// A card with a title and an explanation on the left and something to change on the right.
fn card(title: &str, about: &str, control: &impl IsA<gtk::Widget>) -> gtk::Box {
    let texts = gtk::Box::builder().orientation(Orientation::Vertical).hexpand(true).valign(Align::Center).build();
    texts.append(&gtk::Label::builder().label(title).xalign(0.0).css_classes(["name"]).build());
    if !about.is_empty() {
        texts.append(&gtk::Label::builder().label(about).xalign(0.0).wrap(true).css_classes(["below"]).build());
    }
    control.set_valign(Align::Center);
    let card = gtk::Box::builder().spacing(16).css_classes(["card"]).build();
    card.append(&texts);
    card.append(control);
    card
}

impl Settings {
    fn with(self: &Rc<Self>, action: impl Fn(&Rc<Self>) + 'static) -> impl Fn(&gtk::Button) + 'static {
        let weak: Weak<Self> = Rc::downgrade(self);
        move |_| {
            if let Some(this) = weak.upgrade() {
                action(&this);
            }
        }
    }

    fn change(self: &Rc<Self>, change: impl FnOnce(&mut Config)) {
        change(&mut self.draft.borrow_mut());
        self.show_changed();
    }

    fn show_changed(&self) {
        let changed = *self.draft.borrow() != window::config();
        self.save.set_sensitive(changed);
        self.discard.set_sensitive(changed);
    }

    fn go(self: &Rc<Self>, page: Page) {
        self.page.set(page);
        self.fill();
    }

    fn fill(self: &Rc<Self>) {
        if matches!(self.page.get(), Page::Profile(index) if index >= self.draft.borrow().profiles.len()) {
            self.page.set(Page::Defaults);
        }
        self.fill_navigation();
        self.fill_page();
        self.show_changed();
    }

    fn fill_navigation(self: &Rc<Self>) {
        clear(&self.navigation);
        let wanted = self.search.text().trim().to_lowercase();
        let found = |page: Page, name: &str| {
            wanted.is_empty() || name.to_lowercase().contains(&wanted) || WORDS.iter().any(|(p, words)| *p == page && words.contains(&wanted))
        };
        let add = |page: Page, name: &str, icon: &gtk::Widget| {
            if found(page, name) {
                let row = nav_row(icon, name);
                if self.page.get() == page {
                    row.add_css_class("on");
                }
                row.connect_clicked(self.with(move |s| s.go(page)));
                self.navigation.append(&row);
            }
        };
        for (page, name, glyph) in PAGES {
            add(page, name, Glyph::new(glyph, 18).area.upcast_ref());
        }
        self.navigation.append(&gtk::Label::builder().label("Profiles").xalign(0.0).css_classes(["group"]).build());
        add(Page::Defaults, "Defaults", Glyph::new(glyphs::LAYERS, 18).area.upcast_ref());
        for (index, profile) in self.draft.borrow().profiles.iter().enumerate() {
            add(Page::Profile(index), &profile.name, glyphs::profile(&profile.command, 18).upcast_ref());
        }
        if wanted.is_empty() {
            let new = nav_row(&Glyph::new(PLUS, 18).area, "Add a new profile");
            new.connect_clicked(self.with(|s| {
                s.change(|c| c.profiles.push(Profile { name: "New profile".into(), command: "pwsh -NoLogo".into(), ..Profile::default() }));
                let last = s.draft.borrow().profiles.len() - 1;
                s.go(Page::Profile(last));
            }));
            self.navigation.append(&new);
        }
    }

    fn toggle(self: &Rc<Self>, title: &str, about: &str, on: bool, change: fn(&mut Config, bool)) {
        let name = |on| if on { "On" } else { "Off" };
        let text = gtk::Label::new(Some(name(on)));
        let switch = gtk::Switch::builder().active(on).valign(Align::Center).build();
        let both = gtk::Box::builder().spacing(12).build();
        both.append(&text);
        both.append(&switch);
        let weak = Rc::downgrade(self);
        switch.connect_active_notify(move |switch| {
            text.set_label(name(switch.is_active()));
            if let Some(this) = weak.upgrade() {
                this.change(|c| change(c, switch.is_active()));
            }
        });
        self.content.append(&card(title, about, &both));
    }

    fn choice(self: &Rc<Self>, title: &str, about: &str, names: &[&str], chosen: usize, change: impl Fn(&mut Config, usize) + 'static) {
        let list = gtk::DropDown::from_strings(names);
        list.set_size_request(248, -1);
        list.set_selected(chosen as u32);
        let weak = Rc::downgrade(self);
        list.connect_selected_notify(move |list| {
            if let Some(this) = weak.upgrade() {
                this.change(|c| change(c, list.selected() as usize));
            }
        });
        self.content.append(&card(title, about, &list));
    }

    fn number(self: &Rc<Self>, min: f64, max: f64, value: f64, change: fn(&mut Config, f64)) -> gtk::SpinButton {
        let number = gtk::SpinButton::with_range(min, max, 1.0);
        number.set_value(value);
        let weak = Rc::downgrade(self);
        number.connect_value_changed(move |number| {
            if let Some(this) = weak.upgrade() {
                this.change(|c| change(c, number.value()));
            }
        });
        number
    }

    fn text(self: &Rc<Self>, title: &str, about: &str, value: &str, hint: &str, change: impl Fn(&mut Config, String) + 'static) {
        let entry = gtk::Entry::builder().text(value).placeholder_text(hint).width_request(320).build();
        let weak = Rc::downgrade(self);
        entry.connect_changed(move |entry| {
            if let Some(this) = weak.upgrade() {
                this.change(|c| change(c, entry.text().into()));
            }
        });
        self.content.append(&card(title, about, &entry));
    }

    fn fill_page(self: &Rc<Self>) {
        clear(&self.content);
        let config = self.draft.borrow().clone();
        let title = |text: &str| self.content.append(&gtk::Label::builder().label(text).xalign(0.0).css_classes(["title-text"]).build());
        match self.page.get() {
            Page::Startup => {
                title("Startup");
                let names: Vec<&str> = config.profiles.iter().map(|p| p.name.as_str()).collect();
                let about = "Profile that opens when clicking the '+' icon or by typing the new tab key binding.";
                self.choice("Default profile", about, &names, config.default_profile, |c, index| c.default_profile = index);
                let size = gtk::Box::builder().spacing(8).build();
                size.append(&self.number(20.0, 500.0, config.columns as f64, |c, value| c.columns = value as i64));
                size.append(&gtk::Label::new(Some("×")));
                size.append(&self.number(5.0, 200.0, config.rows as f64, |c, value| c.rows = value as i64));
                let about = "The number of columns and rows displayed in the window upon first load. Measured in characters.";
                self.content.append(&card("Launch size", about, &size));
            }
            Page::Interaction => {
                title("Interaction");
                self.toggle("Automatically copy selection to clipboard", "", config.copy_on_select, |c, on| c.copy_on_select = on);
                let about = "Ask before text with more than one line is pasted, since commands in it may run at once.";
                self.toggle("Warn when pasting several lines", about, config.warn_before_pasting_lines, |c, on| c.warn_before_pasting_lines = on);
                self.toggle("Warn when closing more than one tab", "", config.warn_before_closing, |c, on| c.warn_before_closing = on);
            }
            Page::Appearance => {
                title("Appearance");
                let names = ["After the last tab", "After the current tab"];
                let about = "Specifies where new tabs appear in the tab row.";
                self.choice("Position of newly created tabs", about, &names, config.new_tab_after_current.into(), |c, i| c.new_tab_after_current = i == 1);
                let about = "Compact will shrink inactive tabs to the size of the icon.";
                self.choice("Tab width mode", about, &["Equal", "Compact"], config.compact_tabs.into(), |c, i| c.compact_tabs = i == 1);
            }
            Page::Schemes => {
                title("Color schemes");
                for scheme in &SCHEMES {
                    let colors = gtk::DrawingArea::builder().content_width(236).content_height(40).build();
                    colors.set_draw_func(move |_, cr, w, h| {
                        let paint = |rgb: u32| {
                            let part = |shift: u32| f64::from((rgb >> shift) & 0xff) / 255.0;
                            cr.set_source_rgb(part(16), part(8), part(0));
                        };
                        paint(scheme.back);
                        cr.rectangle(0.0, 0.0, f64::from(w), f64::from(h));
                        cr.fill().ok();
                        for (index, rgb) in scheme.palette.iter().enumerate() {
                            paint(*rgb);
                            cr.rectangle(8.0 + 28.0 * (index % 8) as f64, 6.0 + 15.0 * (index / 8) as f64, 24.0, 12.0);
                            cr.fill().ok();
                        }
                    });
                    let on = config.scheme == scheme.name;
                    let set = gtk::Button::builder().label(if on { "Default" } else { "Set as default" }).css_classes(["push"]).sensitive(!on).build();
                    set.set_size_request(130, -1);
                    set.connect_clicked(self.with(|s| {
                        s.change(|c| c.scheme = scheme.name.into());
                        // Not while the button that is about to go is still being clicked.
                        let s = s.clone();
                        glib::idle_add_local_once(move || s.fill());
                    }));
                    let both = gtk::Box::builder().spacing(16).build();
                    both.append(&colors);
                    both.append(&set);
                    self.content.append(&card(scheme.name, "", &both));
                }
            }
            Page::Rendering => {
                title("Rendering");
                let about = "When enabled, the terminal draws without the graphics card. This setting should be left disabled under almost all \
                    circumstances. Requires all Terminal windows to be reopened.";
                self.toggle("Use software rendering", about, config.software_rendering, |c, on| c.software_rendering = on);
            }
            Page::Compatibility => {
                title("Compatibility");
                let about = "Sets the width used for East Asian Ambiguous characters. \"Narrow\" (default) prioritizes compatibility, while \"Wide\" \
                    prioritizes readability with many CJK fonts.";
                self.choice("Width of ambiguous characters", about, &["Narrow", "Wide"], config.wide_ambiguous.into(), |c, i| c.wide_ambiguous = i == 1);
                let reset = gtk::Button::builder().label("Reset").css_classes(["push", "red"]).build();
                reset.connect_clicked(self.with(|s| {
                    let weak = Rc::downgrade(s);
                    confirm(&s.window, "Reset to default settings?", "Your own profiles go away as well, once you save.", "Reset", move || {
                        if let Some(s) = weak.upgrade() {
                            s.draft.replace(Config::default());
                            s.fill();
                        }
                    });
                }));
                self.content.append(&card("Reset to default settings", "", &reset));
            }
            Page::Actions => {
                title("Actions");
                let profiles = [("New tab with a profile", "Ctrl+Shift+1 – 9"), ("Switch to a tab", "Ctrl+Alt+1 – 9"), ("Command palette", "Ctrl+Shift+P")];
                let all = window::ACTIONS.iter().map(|(name, keys, _)| (*name, *keys)).filter(|(_, keys)| !keys.is_empty());
                for (name, keys) in all.chain(profiles) {
                    self.content.append(&card(name, "", &gtk::Label::builder().label(keys).css_classes(["key"]).build()));
                }
            }
            Page::Defaults => {
                title("Defaults");
                self.fonts(&config);
                let number = self.number(5.0, 72.0, f64::from(config.font_size), |c, value| c.font_size = value as i32);
                self.content.append(&card("Font size", "", &number));
                let chosen = SCHEMES.iter().position(|s| s.name == config.scheme).unwrap_or(0);
                self.choice("Color scheme", "", &SCHEMES.each_ref().map(|s| s.name), chosen, |c, i| c.scheme = SCHEMES[i].name.into());
                const CURSORS: [Cursor; 3] = [Cursor::Bar, Cursor::Underscore, Cursor::Box];
                let chosen = CURSORS.iter().position(|c| *c == config.cursor).unwrap_or(0);
                self.choice("Cursor shape", "", &["Bar", "Underscore", "Filled box"], chosen, |c, i| c.cursor = CURSORS[i]);
                self.toggle("Cursor blinks", "", config.cursor_blinks, |c, on| c.cursor_blinks = on);
                let number = self.number(0.0, 1_000_000.0, config.scrollback as f64, |c, value| c.scrollback = value as i64);
                self.content.append(&card("History size", "The number of lines above the ones displayed in the window you can scroll back to.", &number));
            }
            Page::Profile(index) => {
                let Some(profile) = config.profiles.get(index) else { return };
                title(&profile.name);
                let edit = move |change: fn(&mut Profile, String)| {
                    move |config: &mut Config, value: String| {
                        if let Some(profile) = config.profiles.get_mut(index) {
                            change(profile, value);
                        }
                    }
                };
                self.text("Name", "The name of the profile that appears in the dropdown.", &profile.name, "", edit(|p, v| p.name = v));
                self.text("Command line", "Executable used in the profile.", &profile.command, "pwsh -NoLogo", edit(|p, v| p.command = v));
                let about = "The directory the profile starts in when it is loaded.";
                self.text("Starting directory", about, &profile.directory, "Home folder", edit(|p, v| p.directory = v));
                let names: Vec<&str> = std::iter::once("From Defaults").chain(SCHEMES.iter().map(|s| s.name)).collect();
                let chosen = SCHEMES.iter().position(|s| s.name == profile.scheme).map_or(0, |i| i + 1);
                self.choice("Color scheme", "", &names, chosen, move |c, i| {
                    if let Some(profile) = c.profiles.get_mut(index) {
                        profile.scheme = i.checked_sub(1).map_or(String::new(), |i| SCHEMES[i].name.into());
                    }
                });
                if config.profiles.len() > 1 {
                    let delete = gtk::Button::builder().label("Delete").css_classes(["push", "red"]).build();
                    delete.connect_clicked(self.with(move |s| {
                        s.change(|c| c.remove_profile(index));
                        let s = s.clone();
                        glib::idle_add_local_once(move || s.go(Page::Defaults));
                    }));
                    self.content.append(&card("Delete profile", "", &delete));
                }
            }
        }
        if self.page.get() == Page::Startup {
            let more = gtk::Button::builder().css_classes(["card", "link"]).build();
            let line = gtk::Box::builder().spacing(16).build();
            line.append(&gtk::Label::builder().label("Font, cursor and history").xalign(0.0).hexpand(true).build());
            line.append(&Glyph::new(CHEVRON_RIGHT, 14).area);
            more.set_child(Some(&line));
            more.connect_clicked(self.with(|s| {
                let s = s.clone();
                glib::idle_add_local_once(move || s.go(Page::Defaults));
            }));
            self.content.append(&more);
        }
    }

    /// Only fonts whose letters are all equally wide.
    fn fonts(self: &Rc<Self>, config: &Config) {
        let mut names: Vec<String> =
            self.content.pango_context().list_families().iter().filter(|f| f.is_monospace()).map(|f| f.name().into()).collect();
        if !names.contains(&config.font) {
            names.push(config.font.clone());
        }
        names.sort();
        let chosen = names.iter().position(|n| *n == config.font).unwrap_or(0);
        let shown: Vec<&str> = names.iter().map(String::as_str).collect();
        let list = names.clone();
        self.choice("Font face", "", &shown, chosen, move |c, i| c.font = list[i].clone());
    }

    fn open_file(self: &Rc<Self>) {
        // There may be nothing to open yet.
        if !path().exists() {
            if let Err(err) = window::config().save() {
                return self.problem.set_label(&err);
            }
        }
        let weak = Rc::downgrade(self);
        gtk::FileLauncher::new(Some(&gio::File::for_path(path()))).launch(Some(&self.window), gio::Cancellable::NONE, move |opened| {
            if let (Err(err), Some(this)) = (opened, weak.upgrade()) {
                this.problem.set_label(&format!("Could not open the file: {}", err.message()));
            }
        });
    }
}
