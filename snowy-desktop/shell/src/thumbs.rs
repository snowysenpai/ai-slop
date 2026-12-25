//! The small live pictures of a program's windows above its button on the taskbar. As with Alt+Tab, the compositor
//! draws the pictures into the places left free for them here.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib, graphene};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::apps::Apps;
use crate::glass::Glass;
use crate::link::{send, Preview, Request, WindowInfo, WindowSize};
use crate::switcher::{fill, places, Tile};

/// The compositor draws the pictures into the window by this name.
const NAME: &str = "thumbnails";
/// Passing over the taskbar opens nothing.
const OPEN: Duration = Duration::from_millis(350);
/// Time to get from the button to the pictures.
const CLOSE: Duration = Duration::from_millis(300);
/// The pointer rests this long on a picture before the whole window shows.
const PEEK: Duration = Duration::from_millis(500);
/// From one picture to the next the windows do not come back.
const UNPEEK: Duration = Duration::from_millis(120);
const HEIGHT: i32 = 130;
/// Kept free at the sides of the screen, and above the taskbar.
const MARGIN: i32 = 8;

/// The windows of one button, kept up to date by the taskbar.
pub type Windows = Rc<RefCell<Vec<WindowInfo>>>;

#[derive(Clone)]
struct Target {
    button: gtk::Button,
    screen: gdk::Monitor,
    windows: Windows,
}

pub struct Thumbs {
    window: gtk::Window,
    rows: gtk::Box,
    glass: Rc<Glass>,
    tiles: RefCell<Vec<Tile>>,
    sent: RefCell<Vec<Preview>>,
    /// Whose windows are shown, or about to be.
    target: RefCell<Option<Target>>,
    /// Counts the changes of mind, so that a timer from before does nothing.
    turn: Cell<u32>,
    /// The window that is shown in full.
    peeked: Cell<Option<u32>>,
    /// Like `turn`, for that.
    peeks: Cell<u32>,
}

impl Thumbs {
    pub fn new(app: &gtk::Application) -> Rc<Self> {
        let window = gtk::Window::builder().application(app).css_classes(["flyout"]).resizable(false).build();
        window.init_layer_shell();
        window.set_namespace(Some(NAME));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_anchor(Edge::Bottom, true);
        window.set_anchor(Edge::Left, true);
        window.set_margin(Edge::Bottom, MARGIN);
        let rows = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["switcher", "thumbs"]).build();
        window.set_child(Some(&rows));
        let glass = Glass::new(NAME, &window, vec![(rows.clone().upcast(), 8.0)]);
        let thumbs = Rc::new(Self {
            window: window.clone(),
            rows: rows.clone(),
            glass,
            tiles: RefCell::default(),
            sent: RefCell::default(),
            target: RefCell::default(),
            turn: Cell::new(0),
            peeked: Cell::default(),
            peeks: Cell::new(0),
        });

        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(&thumbs);
        motion.connect_enter(move |_, _, _| {
            if let Some(thumbs) = weak.upgrade() {
                thumbs.stay();
            }
        });
        let weak = Rc::downgrade(&thumbs);
        motion.connect_leave(move |_| {
            if let Some(thumbs) = weak.upgrade() {
                thumbs.leave();
            }
        });
        rows.add_controller(motion);

        let weak = Rc::downgrade(&thumbs);
        window.connect_realize(move |window| {
            let Some(clock) = window.frame_clock() else { return };
            let weak = weak.clone();
            clock.connect_layout(move |_| {
                if let Some(thumbs) = weak.upgrade().filter(|t| t.window.is_visible()) {
                    thumbs.tell(places(&thumbs.tiles.borrow(), &thumbs.window));
                }
            });
        });
        thumbs
    }

    pub fn set_glass(&self, on: bool) {
        self.glass.set(on.then_some(true));
        if on {
            self.window.add_css_class("glass");
        } else {
            self.window.remove_css_class("glass");
        }
    }

    /// The pointer came to a button.
    pub fn enter(self: &Rc<Self>, button: &gtk::Button, screen: &gdk::Monitor, windows: &Windows) {
        if windows.borrow().is_empty() || has_menu(button) {
            return;
        }
        if self.window.is_visible() {
            return self.open(button, screen, windows);
        }
        let (button, screen, windows) = (button.clone(), screen.clone(), windows.clone());
        self.later(OPEN, move |thumbs| {
            if !has_menu(&button) {
                thumbs.open(&button, &screen, &windows);
            }
        });
    }

    /// The pointer left the button or the pictures.
    pub fn leave(self: &Rc<Self>) {
        self.later(CLOSE, |thumbs| thumbs.close());
    }

    pub fn shows(&self, button: &gtk::Button) -> bool {
        self.window.is_visible() && self.target.borrow().as_ref().is_some_and(|t| t.button == *button)
    }

    /// Asks for the sizes of the windows; the answer opens the pictures.
    pub fn open(&self, button: &gtk::Button, screen: &gdk::Monitor, windows: &Windows) {
        self.stay();
        if self.shows(button) {
            return;
        }
        self.target.replace(Some(Target { button: button.clone(), screen: screen.clone(), windows: windows.clone() }));
        self.ask(windows);
    }

    pub fn close(&self) {
        self.stay();
        self.target.take();
        self.window.set_visible(false);
        self.peek_now(None);
        self.tell(Vec::new());
    }

    /// The taskbar has new windows or titles.
    pub fn update(&self) {
        let Some(windows) = self.target.borrow().as_ref().map(|t| t.windows.clone()) else { return };
        if windows.borrow().is_empty() {
            return self.close();
        }
        let same = {
            let (tiles, windows) = (self.tiles.borrow(), windows.borrow());
            tiles.iter().zip(windows.iter()).for_each(|(tile, window)| tile.rename(window));
            tiles.iter().map(|t| t.id).eq(windows.iter().map(|w| w.id))
        };
        if !same {
            self.ask(&windows);
        }
    }

    pub fn set_sizes(self: &Rc<Self>, sizes: &[WindowSize], apps: &Apps) {
        let Some(target) = self.target.borrow().clone() else { return };
        let windows = target.windows.borrow();
        // An answer to an earlier question.
        if !sizes.iter().map(|s| s.id).eq(windows.iter().map(|w| w.id)) {
            return;
        }
        let area = target.screen.geometry();
        let weak = Rc::downgrade(self);
        let choose = move |id| {
            send(&Request::Activate(id));
            if let Some(thumbs) = weak.upgrade() {
                thumbs.close();
            }
        };
        let room = (area.width() - 4 * MARGIN, area.height() * 4 / 5);
        self.tiles.replace(fill(&self.rows, sizes, &windows, apps, (HEIGHT, room), Rc::new(choose)));

        for tile in self.tiles.borrow().iter() {
            let (weak, id) = (Rc::downgrade(self), tile.id);
            tile.on_hover(move |inside| {
                if let Some(thumbs) = weak.upgrade() {
                    thumbs.peek(inside.then_some(id));
                }
            });
        }
        // The one that was shown may be closed.
        self.peek_now(self.peeked.get().filter(|id| windows.iter().any(|w| w.id == *id)));

        let width = self.rows.measure(gtk::Orientation::Horizontal, -1).1;
        let middle = target.button.root().and_then(|root| {
            target.button.compute_point(&root, &graphene::Point::new(target.button.width() as f32 / 2.0, 0.0))
        });
        let middle = middle.map_or(area.width() / 2, |point| point.x().round() as i32);
        if self.window.monitor().as_ref() != Some(&target.screen) {
            self.window.set_monitor(Some(&target.screen));
        }
        self.window.set_margin(Edge::Left, left(middle, width, area.width()));
        self.window.present();
    }

    /// The pointer is on this picture, or on none.
    fn peek(self: &Rc<Self>, window: Option<u32>) {
        let turn = self.peeks.get().wrapping_add(1);
        self.peeks.set(turn);
        let wait = match (window, self.peeked.get()) {
            (Some(_), Some(_)) => return self.peek_now(window),
            (Some(_), None) => PEEK,
            (None, _) => UNPEEK,
        };
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(wait, move || {
            if let Some(thumbs) = weak.upgrade().filter(|t| t.peeks.get() == turn && (window.is_none() || t.window.is_visible())) {
                thumbs.peek_now(window);
            }
        });
    }

    fn peek_now(&self, window: Option<u32>) {
        self.peeks.set(self.peeks.get().wrapping_add(1));
        if self.peeked.replace(window) != window {
            send(&Request::Peek(window));
        }
    }

    fn ask(&self, windows: &Windows) {
        send(&Request::Sizes(windows.borrow().iter().map(|w| w.id).collect()));
    }

    fn tell(&self, now: Vec<Preview>) {
        if *self.sent.borrow() != now {
            send(&Request::Thumbnails(now.clone()));
            self.sent.replace(now);
        }
    }

    /// Whatever was about to happen does not.
    fn stay(&self) {
        self.turn.set(self.turn.get().wrapping_add(1));
    }

    fn later(self: &Rc<Self>, wait: Duration, action: impl FnOnce(&Rc<Self>) + 'static) {
        self.stay();
        let (weak, turn) = (Rc::downgrade(self), self.turn.get());
        glib::timeout_add_local_once(wait, move || {
            if let Some(thumbs) = weak.upgrade().filter(|t| t.turn.get() == turn) {
                action(&thumbs);
            }
        });
    }
}

/// Whether the menu of a right click is open, which the pictures would cover.
fn has_menu(button: &gtk::Button) -> bool {
    std::iter::successors(button.first_child(), |child| child.next_sibling()).any(|child| child.is::<gtk::Popover>() && child.is_visible())
}

/// Where the pictures begin so that they are centered over the button, but stay on the screen.
fn left(middle: i32, width: i32, screen: i32) -> i32 {
    (middle - width / 2).min(screen - width - MARGIN).max(MARGIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_stay_on_the_screen() {
        assert_eq!(left(960, 400, 1920), 760);
        assert_eq!(left(60, 400, 1920), MARGIN);
        assert_eq!(left(1900, 400, 1920), 1920 - 400 - MARGIN);
        assert_eq!(left(500, 3000, 1920), MARGIN);
    }
}
