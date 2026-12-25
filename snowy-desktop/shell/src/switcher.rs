//! What Alt+Tab shows: the open windows, with a frame around the one that comes next. The compositor holds the keys and
//! draws the small live pictures into the places left free for them here.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib, graphene};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use snowy_ui::glyph::{Glyph, CLOSE};

use crate::apps::Apps;
use crate::glass::Glass;
use crate::link::{send, Preview, Request, Switching, WindowInfo, WindowSize};

/// The compositor draws the pictures into the window by this name.
const NAME: &str = "switcher";
/// Switching faster than this shows nothing, instead of a flicker.
const DELAY: Duration = Duration::from_millis(90);
/// What a tile needs around its picture, as in the style: at the sides, and above and below with the title.
const AROUND: (i32, i32) = (20, 54);
const GAP: i32 = 8;

pub struct Tile {
    pub id: u32,
    frame: gtk::Box,
    /// The free place for the picture.
    place: gtk::Box,
    title: gtk::Label,
}

impl Tile {
    /// Hears when the pointer comes and goes.
    pub fn on_hover(&self, hear: impl Fn(bool) + 'static) {
        let motion = gtk::EventControllerMotion::new();
        let hear = Rc::new(hear);
        let come = hear.clone();
        motion.connect_enter(move |_, _, _| come(true));
        motion.connect_leave(move |_| hear(false));
        self.frame.add_controller(motion);
    }

    pub fn rename(&self, window: &WindowInfo) {
        if !window.title.is_empty() && self.title.label() != window.title {
            self.title.set_label(&window.title);
        }
    }
}

pub struct Switcher {
    window: gtk::Window,
    rows: gtk::Box,
    glass: Rc<Glass>,
    tiles: RefCell<Vec<Tile>>,
    windows: RefCell<Vec<WindowSize>>,
    sent: RefCell<Vec<Preview>>,
    /// Alt is still down.
    held: Cell<bool>,
}

impl Switcher {
    pub fn new(app: &gtk::Application) -> Rc<Self> {
        let window = gtk::Window::builder().application(app).css_classes(["flyout"]).build();
        window.init_layer_shell();
        window.set_namespace(Some(NAME));
        window.set_layer(Layer::Overlay);
        // The program in use keeps the keyboard until another one is chosen.
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_exclusive_zone(-1);
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        let behind = gtk::Box::builder().hexpand(true).vexpand(true).build();
        let click = gtk::GestureClick::builder().button(0).build();
        click.connect_pressed(|_, _, _, _| send(&Request::StopSwitching));
        behind.add_controller(click);
        let rows = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(GAP)
            .css_classes(["switcher"])
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        let root = gtk::Overlay::builder().child(&behind).build();
        root.add_overlay(&rows);
        window.set_child(Some(&root));

        let glass = Glass::new(NAME, &window, vec![(rows.clone().upcast(), 8.0)]);
        let switcher = Rc::new(Self {
            window: window.clone(),
            rows,
            glass,
            tiles: RefCell::default(),
            windows: RefCell::default(),
            sent: RefCell::default(),
            held: Cell::new(false),
        });
        let weak = Rc::downgrade(&switcher);
        window.connect_realize(move |window| {
            let Some(clock) = window.frame_clock() else { return };
            let weak = weak.clone();
            clock.connect_layout(move |_| {
                if let Some(switcher) = weak.upgrade() {
                    switcher.place_pictures();
                }
            });
        });
        switcher
    }

    pub fn set_glass(&self, on: bool) {
        self.glass.set(on.then_some(true));
        if on {
            self.window.add_css_class("glass");
        } else {
            self.window.remove_css_class("glass");
        }
    }

    /// Follows the compositor: which windows there are to choose from, or that a choice was made.
    pub fn set(self: &Rc<Self>, now: Option<Switching>, windows: &[WindowInfo], apps: &Apps) {
        let Some(now) = now else {
            self.held.set(false);
            return self.window.set_visible(false);
        };
        if *self.windows.borrow() != now.windows || self.tiles.borrow().is_empty() {
            let screen = smallest_screen();
            let room = (screen.0 * 9 / 10, screen.1 * 17 / 20);
            let pick = Rc::new(|id| send(&Request::Pick(id)));
            self.tiles.replace(fill(&self.rows, &now.windows, windows, apps, (220, room), pick));
            self.windows.replace(now.windows);
        }
        for (index, tile) in self.tiles.borrow().iter().enumerate() {
            tile.frame.set_css_classes(if index == now.selected { &["switch", "selected"] } else { &["switch"] });
        }
        if !self.held.replace(true) {
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(DELAY, move || {
                if let Some(switcher) = weak.upgrade().filter(|s| s.held.get()) {
                    switcher.window.present();
                }
            });
        }
    }

    /// Tells the compositor where the pictures go.
    fn place_pictures(&self) {
        let now = places(&self.tiles.borrow(), &self.window);
        if *self.sent.borrow() != now {
            send(&Request::Previews(now.clone()));
            self.sent.replace(now);
        }
    }
}

/// Where the pictures go in their window.
pub fn places(tiles: &[Tile], window: &gtk::Window) -> Vec<Preview> {
    let place = |tile: &Tile| {
        let corner = tile.place.compute_point(window, &graphene::Point::new(0.0, 0.0))?;
        let (x, y) = (corner.x().round() as i32, corner.y().round() as i32);
        Some(Preview { id: tile.id, x, y, width: tile.place.width(), height: tile.place.height() })
    };
    tiles.iter().filter_map(place).collect()
}

/// Puts a tile for each window into `rows`, with pictures of at most this height that fit into the room.
pub fn fill(
    rows: &gtk::Box, sizes: &[WindowSize], windows: &[WindowInfo], apps: &Apps, (highest, room): (i32, (i32, i32)),
    choose: Rc<dyn Fn(u32)>,
) -> Vec<Tile> {
    while let Some(row) = rows.first_child() {
        rows.remove(&row);
    }
    let mut tiles = Vec::new();
    let (height, counts) = arrange(sizes, highest, room);
    let mut rest = sizes.iter();
    for count in counts {
        let row = gtk::Box::builder().spacing(GAP).halign(gtk::Align::Center).build();
        for size in rest.by_ref().take(count) {
            let info = windows.iter().find(|w| w.id == size.id);
            let tile = tile(size, info, apps, height, choose.clone());
            row.append(&tile.frame);
            tiles.push(tile);
        }
        rows.append(&row);
    }
    tiles
}

fn tile(size: &WindowSize, info: Option<&WindowInfo>, apps: &Apps, height: i32, choose: Rc<dyn Fn(u32)>) -> Tile {
    let app = info.and_then(|w| apps.of_window(&w.app_id));
    let icon = app.map_or_else(
        || gtk::Image::builder().icon_name("application-x-executable").pixel_size(16).build(),
        |app| app.icon(16),
    );
    let title = info.map(|w| w.title.clone()).filter(|t| !t.is_empty()).or_else(|| app.map(|a| a.name.clone()));
    let title = gtk::Label::builder()
        .label(title.unwrap_or_default())
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        // Else a long title would make the tile wider than its picture.
        .width_chars(1)
        .max_width_chars(1)
        .build();
    let close = gtk::Button::builder().child(&Glyph::new(CLOSE, 10).area).css_classes(["switch-close"]).build();
    let id = size.id;
    close.connect_clicked(move |_| send(&Request::Close(id)));
    let head = gtk::Box::builder().spacing(8).css_classes(["switch-head"]).build();
    head.append(&icon);
    head.append(&title);
    head.append(&close);

    let (width, picture) = measure(size, height);
    let place = gtk::Box::builder().halign(gtk::Align::Center).valign(gtk::Align::Center).hexpand(true).vexpand(true).build();
    place.set_size_request(picture.0, picture.1);
    let room = gtk::Box::builder().width_request(width).height_request(height).build();
    room.append(&place);
    let frame = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["switch"]).build();
    frame.append(&head);
    frame.append(&room);
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
    click.connect_released(move |gesture, _, x, y| {
        // Closing a window is not choosing it.
        let under = gesture.widget().and_then(|w| w.pick(x, y, gtk::PickFlags::DEFAULT));
        if !under.is_some_and(|w| w.is::<gtk::Button>() || w.ancestor(gtk::Button::static_type()).is_some()) {
            choose(id);
        }
    });
    frame.add_controller(click);
    let middle = gtk::GestureClick::builder().button(gdk::BUTTON_MIDDLE).build();
    middle.connect_released(move |_, _, _, _| send(&Request::Close(id)));
    frame.add_controller(middle);
    Tile { id, frame, place, title }
}

/// The compositor chooses the screen, so the tiles have to fit on any.
fn smallest_screen() -> (i32, i32) {
    let screens = gdk::Display::default().map(|d| d.monitors());
    let sizes = screens.iter().flat_map(|s| s.iter::<gdk::Monitor>().flatten()).map(|m| m.geometry());
    sizes.map(|g| (g.width(), g.height())).reduce(|a, b| (a.0.min(b.0), a.1.min(b.1))).unwrap_or((1280, 720))
}

/// How wide a tile's inside is, and how large its picture, when all are equally high.
fn measure(size: &WindowSize, height: i32) -> (i32, (i32, i32)) {
    let (w, h) = (f64::from(size.width.max(1)), f64::from(size.height.max(1)));
    let high = f64::from(height);
    let width = (w / h * high).clamp(high * 0.8, high * 2.0).round();
    // Small windows are not blown up.
    let scale = (width / w).min(high / h).min(1.0);
    let part = |length: f64| ((length * scale).round() as i32).max(1);
    (width as i32, (part(w), part(h)))
}

/// Finds the largest pictures with which everything fits: their height, and how many tiles go into each row.
fn arrange(sizes: &[WindowSize], highest: i32, room: (i32, i32)) -> (i32, Vec<usize>) {
    let mut result = (0, Vec::new());
    for height in (60..=highest).rev().step_by(10) {
        let mut rows = Vec::new();
        let (mut count, mut used) = (0, 0);
        for size in sizes {
            let width = measure(size, height).0 + AROUND.0 + GAP;
            if count > 0 && used + width > room.0 {
                rows.push(std::mem::take(&mut count));
                used = 0;
            }
            count += 1;
            used += width;
        }
        rows.push(count);
        let fits = rows.len() as i32 * (height + AROUND.1 + GAP) <= room.1;
        result = (height, rows);
        if fits {
            break;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn windows(count: u32) -> Vec<WindowSize> {
        (0..count).map(|id| WindowSize { id, width: 1920, height: 1032 }).collect()
    }

    #[test]
    fn pictures_shrink_until_all_fit() {
        let room = (1728, 918);
        assert_eq!(arrange(&windows(2), 220, room), (220, vec![2]));
        let (height, rows) = arrange(&windows(30), 220, room);
        assert!(height < 220 && rows.iter().sum::<usize>() == 30);
        assert!(rows.len() as i32 * (height + AROUND.1 + GAP) <= room.1);
    }

    #[test]
    fn pictures_keep_their_shape() {
        let size = |width, height| WindowSize { id: 1, width, height };
        assert_eq!(measure(&size(1000, 500), 200), (400, (400, 200)));
        assert_eq!(measure(&size(100, 50), 200), (400, (100, 50)));
        // Very wide and very narrow ones get a tile of a usual shape.
        assert_eq!(measure(&size(4000, 400), 200), (400, (400, 40)));
        assert_eq!(measure(&size(100, 1000), 200), (160, (20, 200)));
    }
}
