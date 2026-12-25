//! Display: how the screens stand together, and brightness, resolution and refresh rate. The compositor tells of the
//! screens and carries out the changes; what could leave no picture is taken back unless the user confirms to see it.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{cairo, gdk, glib, Align};
use serde_json::{json, Value};

use super::night::Night;
use super::system::{built_in, monitor_list, Backlight};
use crate::glyphs::{DISPLAY, GAUGE, PALETTE, ROTATE, SCALE, WINDOWS};
use crate::link::{self, Link};
use crate::ui::{Ui, View};
use crate::widgets::{self, button, column, combo, details, icon_button, label, slider, Expander, Row, Toggle};
use snowy_ui::glyph::{CHEVRON_RIGHT, MOON, SUN};

/// Seconds the compositor waits for a yes.
const TRIAL: u32 = 15;
/// Space around the screens in the picture of them.
const MARGIN: f64 = 42.0;
const PICTURE: i32 = 250;

/// In degrees against the clock.
const TURNS: [(u64, &str); 4] = [(0, "Landscape"), (90, "Portrait"), (180, "Landscape (flipped)"), (270, "Portrait (flipped)")];

type Picture = (i64, i64, i64);

#[derive(Clone, Debug, PartialEq)]
struct Screen {
    name: String,
    title: String,
    on: bool,
    place: (f64, f64),
    picture: Picture,
    pictures: Vec<Picture>,
    /// What programs count in, after scaling and turning.
    size: (f64, f64),
    scale: f64,
    scales: Vec<f64>,
    turn: u64,
    hdr: bool,
}

enum News {
    Screens(State),
    Night(Night),
}

impl News {
    fn read(line: &str) -> Option<Self> {
        read(line).map(Self::Screens).or_else(|| Night::read(line).map(Self::Night))
    }
}

#[derive(Clone, Debug, PartialEq)]
struct State {
    screens: Vec<Screen>,
    main: Option<String>,
    layout: Value,
    trial: bool,
}

fn read(line: &str) -> Option<State> {
    let event: Value = serde_json::from_str(line).ok()?;
    let event = event.get("screens")?;
    let picture = |v: &Value| Some((v[0].as_i64()?, v[1].as_i64()?, v[2].as_i64()?));
    let screen = |v: &Value| {
        Some(Screen {
            name: v["name"].as_str()?.to_owned(),
            title: v["title"].as_str()?.to_owned(),
            on: v["on"].as_bool()?,
            place: (v["place"][0].as_f64()?, v["place"][1].as_f64()?),
            picture: picture(&v["picture"])?,
            size: v["size"][0].as_f64().zip(v["size"][1].as_f64()).unwrap_or((v["picture"][0].as_f64()?, v["picture"][1].as_f64()?)),
            scale: v["scale"].as_f64().unwrap_or(1.0),
            scales: v["scales"].as_array().map(|all| all.iter().filter_map(Value::as_f64).collect()).unwrap_or_default(),
            turn: v["turn"].as_u64().unwrap_or(0),
            hdr: v["hdr"].as_bool().unwrap_or(false),
            pictures: v["pictures"].as_array()?.iter().filter_map(picture).collect(),
        })
    };
    Some(State {
        screens: event["screens"].as_array()?.iter().filter_map(screen).collect(),
        main: event["main"].as_str().map(str::to_owned),
        layout: event["layout"].clone(),
        trial: event["trial"].as_bool()?,
    })
}

struct Page {
    ui: std::rc::Weak<Ui>,
    link: Rc<Link>,
    area: gtk::Box,
    state: RefCell<Option<State>>,
    night: RefCell<Option<Night>>,
    chosen: RefCell<Option<String>>,
    question: RefCell<Option<gtk::Window>>,
}

pub fn build(view: &Rc<View>) {
    let area = column(4);
    view.add(&area);
    // Another desktop, or an older one until the next sign-in, does not tell of its screens.
    brightness(&area, &view.ui);
    let list = monitor_list(view);
    area.append(&list);
    let page: Rc<std::cell::OnceCell<Rc<Page>>> = Rc::default();
    let (shown, ui) = (page.clone(), Rc::downgrade(&view.ui));
    link::open(view, News::read, move |link, news| {
        let page = shown.get_or_init(|| {
            Rc::new(Page {
                ui: ui.clone(),
                link: link.clone(),
                area: area.clone(),
                state: RefCell::default(),
                night: RefCell::default(),
                chosen: RefCell::default(),
                question: RefCell::default(),
            })
        });
        match news {
            News::Screens(state) => page.update(state),
            News::Night(night) => {
                if page.night.borrow().as_ref() != Some(&night) {
                    page.night.replace(Some(night));
                    page.fill();
                }
            }
        }
    });
}

impl Page {
    /// Changes what is saved, on trial if it could leave no picture.
    fn change(&self, trial: bool, change: impl FnOnce(&mut Value)) {
        let Some(mut layout) = self.state.borrow().as_ref().map(|s| s.layout.clone()) else { return };
        change(&mut layout);
        self.link.send(&json!({"set_screens": {"layout": layout, "trial": trial}}));
    }

    fn update(self: &Rc<Self>, state: State) {
        if self.state.borrow().as_ref() == Some(&state) {
            return;
        }
        let trial = state.trial;
        self.state.replace(Some(state));
        self.fill();
        let open = self.question.borrow().is_some();
        if trial && !open {
            self.ask();
        } else if !trial {
            let question = self.question.take();
            question.inspect(gtk::Window::destroy);
        }
    }

    fn ask(self: &Rc<Self>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let content = column(0);
        let text = |left: u32| format!("Reverting to the previous display settings in {left} seconds.");
        let about = label(&text(TRIAL), "");
        content.append(&about);
        let this = self.clone();
        let window = widgets::question(&ui.window, "Keep these display settings?", &content, "Keep changes", "Revert", move |_| {
            this.link.send(&json!("keep_screens"));
            true
        });
        let left = Cell::new(TRIAL);
        glib::timeout_add_seconds_local(1, move || {
            left.set(left.get().saturating_sub(1));
            about.set_label(&text(left.get()));
            if left.get() > 0 && about.root().is_some() { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
        });
        let this = self.clone();
        window.connect_destroy(move |_| {
            // After a yes there is nothing left to take back.
            this.question.take();
            this.link.send(&json!("undo_screens"));
        });
        self.question.replace(Some(window));
    }

    fn fill(self: &Rc<Self>) {
        let (Some(state), Some(ui)) = (self.state.borrow().clone(), self.ui.upgrade()) else { return };
        let known = |name: &String| state.screens.iter().any(|s| s.name == *name);
        let chosen = self.chosen.borrow().clone().filter(known).or(state.main.clone().filter(known));
        let Some(screen) = state.screens.iter().find(|s| Some(&s.name) == chosen.as_ref()).or(state.screens.first()) else { return };
        self.chosen.replace(Some(screen.name.clone()));
        widgets::clear(&self.area);

        if state.screens.len() > 1 {
            self.area.append(&label("Select a display to change the settings for it. Drag displays to rearrange them.", "small"));
            self.area.append(&self.arrangement(&state));
            self.area.append(&self.several(&state, screen).area);
        }
        brightness(&self.area, &ui);
        self.colors(screen, &ui);

        self.area.append(&label("Scale & layout", "heading"));
        self.resolution(&state, screen);
    }

    fn colors(self: &Rc<Self>, screen: &Screen, ui: &Rc<Ui>) {
        let Some(night) = self.night.borrow().clone() else { return };
        if Backlight::find().is_none() {
            self.area.append(&label("Brightness & color", "heading"));
        }
        let this = self.clone();
        let switch = Toggle::new(night.on(), move |_, on| {
            // Not through `update`: the page need not be made anew for it.
            let Some(night) = this.night.borrow_mut().as_mut().map(|night| {
                night.values["on"] = on.into();
                night.values.clone()
            }) else { return };
            this.link.send(&json!({"set_night": night}));
        });
        let ui = Rc::downgrade(ui);
        let more = icon_button(CHEVRON_RIGHT, "Night light settings", move |_| {
            if let Some(ui) = ui.upgrade() {
                ui.open("nightlight");
            }
        });
        Row::new(Some(MOON), "Night light", &night.about()).with(&switch.area).with(&more).card().append_to(&self.area);

        let mut paths = profiles();
        let chosen = self.state.borrow().as_ref().and_then(|s| s.layout["profiles"][&screen.name].as_str().map(PathBuf::from));
        paths.extend(chosen.clone().filter(|path| !paths.contains(path)));
        let mut names = vec!["None".to_owned()];
        names.extend(paths.iter().map(|path| profile_name(path)));
        let place = chosen.and_then(|path| paths.iter().position(|p| *p == path)).map_or(0, |index| index + 1);
        let (this, own) = (self.clone(), screen.name.clone());
        let choice = combo(&names, Some(place), move |index| {
            this.change(false, |layout| match index {
                0 => drop(layout["profiles"].as_object_mut().and_then(|all| all.remove(&own))),
                _ => layout["profiles"][&own] = paths[index - 1].to_string_lossy().into(),
            });
        });
        let (this, own) = (self.clone(), screen.name.clone());
        let add = button("Add profile", "normal", move |_| this.add_profile(own.clone()));
        let about = "Corrects the brightness and tint of the display with the calibration in the profile";
        Row::new(Some(PALETTE), "Color profile", about).with(&choice).with(&add).card().append_to(&self.area);

        let about = if screen.hdr { "This display can show HDR, but Snowy cannot use it yet" } else { "This display does not support HDR" };
        let hdr = Row::new(Some(SUN), "HDR", about).with(&widgets::note("Not available", "value")).card();
        hdr.append_to(&self.area);
    }

    fn add_profile(self: &Rc<Self>, screen: String) {
        let Some(ui) = self.ui.upgrade() else { return };
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Color profiles"));
        ["icc", "icm"].iter().for_each(|suffix| filter.add_suffix(suffix));
        let dialog = gtk::FileDialog::builder().title("Add a color profile").default_filter(&filter).build();
        let this = self.clone();
        dialog.open(Some(&ui.window), gtk::gio::Cancellable::NONE, move |chosen| {
            let Some(from) = chosen.ok().and_then(|file| file.path()) else { return };
            let copied = keep_profile(&from);
            match (copied, this.ui.upgrade()) {
                (Ok(path), _) => this.change(false, |layout| layout["profiles"][&screen] = path.to_string_lossy().into()),
                (Err(err), Some(ui)) => ui.show_error(&format!("Could not add the profile: {err}")),
                _ => {}
            }
        });
    }

    fn arrangement(self: &Rc<Self>, state: &State) -> gtk::Box {
        let extended = shows(state) == "extend";
        let tiles = Rc::new(RefCell::new(tiles(state)));
        let area = gtk::DrawingArea::builder().hexpand(true).content_height(PICTURE).build();
        let (drawn, chosen) = (tiles.clone(), self.chosen.borrow().clone());
        area.set_draw_func(move |_, cr, width, height| {
            if let Err(err) = draw(cr, &drawn.borrow(), chosen.as_deref(), (width.into(), height.into())) {
                eprintln!("could not draw the displays: {err}");
            }
        });

        let apply = button("Apply", "accent", {
            let (this, tiles) = (self.clone(), tiles.clone());
            move |_| {
                let places: serde_json::Map<String, Value> =
                    tiles.borrow().iter().map(|t| (t.names[0].clone(), json!([t.at.0.round() as i64, t.at.1.round() as i64]))).collect();
                this.change(false, |layout| layout["places"] = places.into());
            }
        });
        apply.set_visible(false);

        let drag = gtk::GestureDrag::new();
        // What is dragged, where it was, and how the picture was scaled then.
        let held: Rc<RefCell<Option<(usize, (f64, f64), f64)>>> = Rc::default();
        let (start, moving) = (tiles.clone(), held.clone());
        drag.connect_drag_begin(move |drag, x, y| {
            let Some(area) = drag.widget() else { return };
            let tiles = start.borrow();
            let view = Fit::new(&tiles, (area.width().into(), area.height().into()));
            let hit = tiles.iter().position(|t| {
                let (left, top, w, h) = view.place(t);
                x >= left && x < left + w && y >= top && y < top + h
            });
            moving.replace(hit.map(|index| (index, tiles[index].at, view.scale)));
        });
        let (shift, moving) = (tiles.clone(), held.clone());
        drag.connect_drag_update(move |drag, x, y| {
            let (Some(area), Some((index, at, scale))) = (drag.widget(), *moving.borrow()) else { return };
            if extended && x.hypot(y) > 4.0 {
                shift.borrow_mut()[index].at = (at.0 + x / scale, at.1 + y / scale);
                area.queue_draw();
            }
        });
        let (this, shift, show_apply) = (self.clone(), tiles, apply.clone());
        drag.connect_drag_end(move |drag, x, y| {
            let (Some(area), Some((index, at, _))) = (drag.widget(), held.take()) else { return };
            if !extended || x.hypot(y) <= 4.0 {
                shift.borrow_mut()[index].at = at;
                this.chosen.replace(Some(shift.borrow()[index].names[0].clone()));
                // Not now: the page with this very picture is made anew.
                let this = this.clone();
                glib::idle_add_local_once(move || this.fill());
                return;
            }
            let mut tiles = shift.borrow_mut();
            tiles[index].at = snap(&tiles, index).unwrap_or(at);
            show_apply.set_visible(show_apply.is_visible() || tiles[index].at != at);
            area.queue_draw();
        });
        area.add_controller(drag);

        let this = self.clone();
        let identify = button("Identify", "normal", move |_| this.link.send(&json!("identify")));
        let names: Vec<String> = state.screens.iter().map(|s| s.name.clone()).collect();
        let mut kinds = vec!["Duplicate these displays".to_owned(), "Extend these displays".to_owned()];
        kinds.extend((1..=names.len()).map(|number| format!("Show only on {number}")));
        let now = match shows(state) {
            "duplicate" => 0,
            "only" => state.screens.iter().position(|s| s.on).map_or(2, |index| index + 2),
            _ => 1,
        };
        let this = self.clone();
        let kind = combo(&kinds, Some(now), move |index| {
            this.change(true, |layout| match index {
                0 => layout["show"] = "duplicate".into(),
                1 => layout["show"] = "extend".into(),
                _ => {
                    layout["show"] = "only".into();
                    layout["only"] = names[index - 2].clone().into();
                }
            });
        });
        let buttons = gtk::Box::builder().spacing(12).halign(Align::End).css_classes(["displays-buttons"]).build();
        buttons.append(&apply);
        buttons.append(&identify);
        buttons.append(&kind);
        let all = column(0);
        all.add_css_class("displays");
        all.append(&area);
        all.append(&buttons);
        all
    }

    fn several(self: &Rc<Self>, state: &State, screen: &Screen) -> Expander {
        let expander = Expander::new(Row::new(Some(WINDOWS), "Multiple displays", "Choose the presentation mode for your displays"), true);
        let is_main = state.main.as_ref() == Some(&screen.name);
        let (this, name) = (self.clone(), screen.name.clone());
        let main = Toggle::new(is_main, move |_, on| {
            if on {
                this.change(false, |layout| layout["main"] = name.clone().into());
            }
        });
        // Another one has to be chosen instead.
        main.area.set_sensitive(!is_main && screen.on && shows(state) == "extend");
        let about = "Notifications and the desktop icons are there";
        expander.add(&Row::new(None, "Make this my main display", about).with(&main.area).area);
        expander
    }

    fn resolution(self: &Rc<Self>, state: &State, screen: &Screen) {
        let number = state.screens.iter().position(|s| s.name == screen.name).unwrap_or(0) + 1;
        let title = title_of(screen);
        let (width, height, rate) = screen.picture;
        // A copy follows the main display.
        let free = screen.on && (shows(state) != "duplicate" || state.main.as_ref() == Some(&screen.name));

        if !screen.scales.is_empty() {
            // The one Windows recommends, by how close together the points usually are.
            let names: Vec<String> = screen.scales.iter().map(|s| format!("{:.0}%{}", s * 100.0, if *s == 1.0 { " (Recommended)" } else { "" })).collect();
            let (this, own, choices) = (self.clone(), screen.name.clone(), screen.scales.clone());
            let scale = combo(&names, screen.scales.iter().position(|s| *s == screen.scale), move |index| {
                this.change(false, |layout| layout["scales"][&own] = choices[index].into());
            });
            scale.set_sensitive(free);
            Row::new(Some(SCALE), "Scale", "Change the size of text, apps, and other items").with(&scale).card().append_to(&self.area);
        }

        let sizes = sizes(&screen.pictures);
        let names: Vec<String> = sizes.iter().map(|(w, h)| format!("{w} × {h}")).collect();
        let (this, all, own, choices) = (self.clone(), screen.pictures.clone(), screen.name.clone(), sizes.clone());
        let size = combo(&names, sizes.iter().position(|s| *s == (width, height)), move |index| {
            let (w, h) = choices[index];
            // The rate that is nearest to the present one.
            let best = all.iter().filter(|p| (p.0, p.1) == (w, h)).min_by_key(|p| (p.2 - rate).abs());
            if let Some(best) = best {
                this.change(true, |layout| layout["pictures"][&own] = json!([best.0, best.1, best.2]));
            }
        });
        size.set_sensitive(free);
        Row::new(Some(DISPLAY), "Display resolution", "Adjust the resolution to fit your connected display").with(&size).card().append_to(&self.area);
        if !screen.scales.is_empty() {
            let (this, own) = (self.clone(), screen.name.clone());
            let turn = combo(&TURNS.map(|(_, name)| name), TURNS.iter().position(|(turn, _)| *turn == screen.turn), move |index| {
                this.change(true, |layout| layout["turns"][&own] = TURNS[index].0.into());
            });
            turn.set_sensitive(free);
            Row::new(Some(ROTATE), "Display orientation", "").with(&turn).card().append_to(&self.area);
        }

        self.area.append(&label("Related settings", "heading"));
        let advanced = Expander::new(Row::new(Some(GAUGE), "Advanced display", "Display information, refresh rate"), true);
        let mut rates: Vec<i64> = screen.pictures.iter().filter(|p| (p.0, p.1) == (width, height)).map(|p| p.2).collect();
        rates.sort_by(|a, b| b.cmp(a));
        let names: Vec<String> = rates.iter().map(|r| hertz(*r)).collect();
        let (this, own, choices) = (self.clone(), screen.name.clone(), rates.clone());
        let choice = combo(&names, rates.iter().position(|r| *r == rate), move |index| {
            this.change(true, |layout| layout["pictures"][&own] = json!([width, height, choices[index]]));
        });
        choice.set_sensitive(free);
        advanced.add(&Row::new(None, "Refresh rate", "A higher rate gives smoother motion, but uses more power").with(&choice).area);
        advanced.add(&details(&[
            ("Display", format!("{number}: {title}")),
            ("Connection", screen.name.clone()),
            ("Active mode", if screen.on { format!("{width} × {height}, {}", hertz(rate)) } else { "Off".into() }),
        ]));
        self.area.append(&advanced.area);
    }
}

fn brightness(area: &gtk::Box, ui: &Rc<Ui>) {
    let Some(light) = Backlight::find() else { return };
    area.append(&label("Brightness & color", "heading"));
    let (value, light) = (light.get(), Rc::new(light));
    let ui = Rc::downgrade(ui);
    // Zero would switch the screen off.
    let (control, _) = slider(2.0, value, move |value| {
        let (Some(ui), light) = (ui.upgrade(), light.clone()) else { return };
        ui.act(async move { light.set(value).await });
    });
    Row::new(Some(SUN), "Brightness", "Adjust the brightness of the built-in display").with(&control).card().append_to(area);
}

/// Where the user's own profiles are.
fn own_profiles() -> PathBuf {
    glib::user_data_dir().join("icc")
}

/// Those that calibrate a display: others would change nothing.
fn profiles() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = [own_profiles(), "/usr/share/color/icc".into(), "/usr/share/color/icc/colord".into()]
        .iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flat_map(|dir| dir.flatten().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|e| e.eq_ignore_ascii_case("icc") || e.eq_ignore_ascii_case("icm")))
        .filter(|path| std::fs::read(path).is_ok_and(|icc| part(&icc, b"vcgt").is_some()))
        .collect();
    found.sort();
    found
}

fn keep_profile(from: &Path) -> Result<PathBuf, String> {
    let icc = std::fs::read(from).map_err(|err| err.to_string())?;
    if part(&icc, b"vcgt").is_none() {
        return Err("it has no calibration for a display".into());
    }
    let to = own_profiles().join(from.file_name().unwrap_or_default());
    if to != from {
        std::fs::create_dir_all(own_profiles()).and_then(|()| std::fs::write(&to, icc)).map_err(|err| err.to_string())?;
    }
    Ok(to)
}

/// One part of a color profile.
fn part<'a>(icc: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    let number = |at: usize| Some(u32::from_be_bytes(icc.get(at..at + 4)?.try_into().ok()?) as usize);
    if icc.get(36..40)? != b"acsp" {
        return None;
    }
    let at = (0..number(128)?.min(200)).map(|i| 132 + i * 12).find(|at| icc.get(*at..*at + 4) == Some(name))?;
    let start = number(at + 4)?;
    icc.get(start..start.checked_add(number(at + 8)?)?)
}

/// The name written in the profile, or that of the file.
fn profile_name(path: &Path) -> String {
    let icc = std::fs::read(path).unwrap_or_default();
    let written = part(&icc, b"desc").and_then(|text| {
        let number = |at: usize| Some(u32::from_be_bytes(text.get(at..at + 4)?.try_into().ok()?) as usize);
        let name = match text.get(..4)? {
            b"desc" => String::from_utf8_lossy(text.get(12..12 + number(8)?)?).into_owned(),
            b"mluc" => {
                let letters = text.get(number(24)?..number(24)? + number(20)?)?;
                String::from_utf16_lossy(&letters.chunks_exact(2).map(|l| u16::from_be_bytes([l[0], l[1]])).collect::<Vec<_>>())
            }
            _ => return None,
        };
        Some(name.trim_matches(['\0', ' ']).to_owned()).filter(|name| !name.is_empty())
    });
    written.unwrap_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into_owned())
}

fn shows(state: &State) -> &str {
    state.layout["show"].as_str().unwrap_or("extend")
}

fn title_of(screen: &Screen) -> String {
    match (built_in(&screen.name), screen.title.is_empty()) {
        (true, _) => "Built-in display".into(),
        (_, false) => screen.title.clone(),
        _ => "External display".into(),
    }
}

fn hertz(thousandths: i64) -> String {
    let text = format!("{:.2}", thousandths as f64 / 1000.0);
    format!("{} Hz", text.trim_end_matches('0').trim_end_matches('.'))
}

/// Each size once, the largest first.
fn sizes(pictures: &[Picture]) -> Vec<(i64, i64)> {
    let mut sizes: Vec<(i64, i64)> = pictures.iter().map(|p| (p.0, p.1)).collect();
    sizes.sort_by(|a, b| b.cmp(a));
    sizes.dedup();
    sizes
}

/// A screen in the picture, or several that show the same.
#[derive(Clone, Debug, PartialEq)]
struct Tile {
    names: Vec<String>,
    numbers: String,
    on: bool,
    at: (f64, f64),
    size: (f64, f64),
}

fn tiles(state: &State) -> Vec<Tile> {
    let mut tiles: Vec<Tile> = Vec::new();
    let size = |s: &Screen| s.size;
    if shows(state) == "duplicate" {
        let main = state.screens.iter().find(|s| state.main.as_ref() == Some(&s.name)).or(state.screens.first());
        let Some(main) = main else { return tiles };
        let mut names = vec![main.name.clone()];
        names.extend(state.screens.iter().filter(|s| s.name != main.name).map(|s| s.name.clone()));
        let numbers = (1..=state.screens.len()).map(|n| n.to_string()).collect::<Vec<_>>().join(" | ");
        return vec![Tile { names, numbers, on: true, at: (0.0, 0.0), size: size(main) }];
    }
    for on in [true, false] {
        for (index, screen) in state.screens.iter().enumerate().filter(|(_, s)| s.on == on) {
            // Those that are off have no place, and are shown beside the others.
            let end = tiles.iter().map(|t| t.at.0 + t.size.0).fold(0.0, f64::max);
            let at = if on { screen.place } else { (end, 0.0) };
            tiles.push(Tile { names: vec![screen.name.clone()], numbers: (index + 1).to_string(), on, at, size: size(screen) });
        }
    }
    tiles
}

/// How the screens fit into the picture.
struct Fit {
    scale: f64,
    shift: (f64, f64),
}

impl Fit {
    fn new(tiles: &[Tile], (width, height): (f64, f64)) -> Self {
        let edge = |pick: fn(&Tile) -> f64, best: fn(f64, f64) -> f64| tiles.iter().map(pick).reduce(best).unwrap_or_default();
        let (left, right) = (edge(|t| t.at.0, f64::min), edge(|t| t.at.0 + t.size.0, f64::max));
        let (top, bottom) = (edge(|t| t.at.1, f64::min), edge(|t| t.at.1 + t.size.1, f64::max));
        let (w, h) = ((right - left).max(1.0), (bottom - top).max(1.0));
        // Not larger than two usual screens beside each other would be.
        let scale = ((width - 2.0 * MARGIN) / w).min((height - 2.0 * MARGIN) / h).clamp(0.01, 0.153);
        Self { scale, shift: ((width - w * scale) / 2.0 - left * scale, (height - h * scale) / 2.0 - top * scale) }
    }

    fn place(&self, tile: &Tile) -> (f64, f64, f64, f64) {
        let (x, y) = (tile.at.0 * self.scale + self.shift.0, tile.at.1 * self.scale + self.shift.1);
        (x + 1.0, y + 1.0, tile.size.0 * self.scale - 2.0, tile.size.1 * self.scale - 2.0)
    }
}

fn draw(cr: &cairo::Context, tiles: &[Tile], chosen: Option<&str>, size: (f64, f64)) -> Result<(), cairo::Error> {
    let fit = Fit::new(tiles, size);
    for tile in tiles {
        let (x, y, w, h) = fit.place(tile);
        let selected = tile.names.iter().any(|n| Some(n.as_str()) == chosen);
        let color = match (selected, tile.on) {
            (true, _) => gdk::RGBA::new(0.03, 0.36, 0.61, 1.0),
            (_, true) => gdk::RGBA::new(0.18, 0.18, 0.18, 1.0),
            _ => gdk::RGBA::new(0.12, 0.12, 0.12, 1.0),
        };
        let (radius, quarter) = (4.0, std::f64::consts::FRAC_PI_2);
        cr.new_sub_path();
        cr.arc(x + w - radius, y + radius, radius, -quarter, 0.0);
        cr.arc(x + w - radius, y + h - radius, radius, 0.0, quarter);
        cr.arc(x + radius, y + h - radius, radius, quarter, 2.0 * quarter);
        cr.arc(x + radius, y + radius, radius, 2.0 * quarter, 3.0 * quarter);
        cr.close_path();
        cr.set_source_color(&color);
        cr.fill()?;
        cr.set_source_rgba(1.0, 1.0, 1.0, if tile.on { 1.0 } else { 0.5 });
        cr.select_font_face("sans-serif", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
        cr.set_font_size(26.0);
        let text = cr.text_extents(&tile.numbers)?;
        cr.move_to(x + (w - text.width()) / 2.0 - text.x_bearing(), y + (h - text.height()) / 2.0 - text.y_bearing());
        cr.show_text(&tile.numbers)?;
    }
    Ok(())
}

/// The nearest place at the side of another screen that overlaps none. `None` if there is no such place.
fn snap(tiles: &[Tile], index: usize) -> Option<(f64, f64)> {
    let (own, others) = (&tiles[index], || tiles.iter().enumerate().filter(move |(i, _)| *i != index).map(|(_, t)| t));
    let ((x, y), (w, h)) = (own.at, own.size);
    // Along the shared edge, corners that are nearly in line are put in line.
    let along = |at: f64, length: f64, start: f64, other: f64| {
        let line = [start, start + other - length, start + (other - length) / 2.0].into_iter().min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs()));
        let at = line.filter(|line| (line - at).abs() < other / 8.0).unwrap_or(at);
        // Enough stays shared for the pointer to find the way.
        at.clamp(start - length * 0.75, start + other - length * 0.25)
    };
    let mut places = Vec::new();
    for other in others() {
        let ((ox, oy), (ow, oh)) = (other.at, other.size);
        places.extend([(ox - w, along(y, h, oy, oh)), (ox + ow, along(y, h, oy, oh))]);
        places.extend([(along(x, w, ox, ow), oy - h), (along(x, w, ox, ow), oy + oh)]);
    }
    let free = |(px, py): &(f64, f64)| {
        others().all(|t| px + w <= t.at.0 + 0.5 || *px >= t.at.0 + t.size.0 - 0.5 || py + h <= t.at.1 + 0.5 || *py >= t.at.1 + t.size.1 - 0.5)
    };
    let far = |(px, py): &(f64, f64)| (px - x).hypot(py - y);
    places.into_iter().filter(free).min_by(|a, b| far(a).total_cmp(&far(b))).map(|(x, y)| (x.round(), y.round()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVENT: &str = r#"{"screens":{"screens":[
        {"name":"eDP-1","title":"","on":true,"place":[1920,0],"picture":[1920,1080,120000],"pictures":[[1920,1080,120000],[1920,1080,60000],[1280,720,60000]]},
        {"name":"HDMI-A-1","title":"Acer G236HL","on":true,"place":[0,0],"picture":[1920,1080,60000],"pictures":[[1920,1080,60000]]}
        ],"main":"eDP-1","layout":{"show":"extend"},"trial":false}}"#;

    fn state(show: &str) -> State {
        let mut state = read(&EVENT.replace('\n', "")).unwrap();
        state.layout["show"] = show.into();
        state
    }

    #[test]
    fn the_message_of_the_compositor_is_understood() {
        let state = state("extend");
        assert_eq!((state.screens.len(), state.main.as_deref(), state.trial), (2, Some("eDP-1"), false));
        assert_eq!(sizes(&state.screens[0].pictures), [(1920, 1080), (1280, 720)]);
        assert_eq!((title_of(&state.screens[1]).as_str(), hertz(59_940).as_str(), hertz(120_000).as_str()), ("Acer G236HL", "59.94 Hz", "120 Hz"));
        assert!(read(r#"{"windows":[]}"#).is_none());
    }

    #[test]
    fn copies_share_a_tile() {
        assert_eq!(tiles(&state("duplicate")).iter().map(|t| t.numbers.as_str()).collect::<Vec<_>>(), ["1 | 2"]);
        assert_eq!(tiles(&state("extend"))[1].at, (0.0, 0.0));
    }

    #[test]
    fn dragged_screens_snap_to_a_side() {
        let mut tiles = tiles(&state("extend"));
        // The second one, from the left of the first to its right, a little too low.
        tiles[1].at = (3700.0, 90.0);
        assert_eq!(snap(&tiles, 1), Some((3840.0, 0.0)));
        // Above, clearly shifted.
        tiles[1].at = (2500.0, -900.0);
        assert_eq!(snap(&tiles, 1), Some((2500.0, -1080.0)));
        // Dropped far away it comes back to where they touch.
        tiles[1].at = (9000.0, 9000.0);
        let (x, y) = snap(&tiles, 1).unwrap();
        assert!(x <= 3840.0 && y <= 1080.0);
    }
}
