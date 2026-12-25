//! What happens to a picture of the screen: choose a part, copy it, save it.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use snowy_ui::glyph::{Glyph, CLOSE, SNIP_PART, SNIP_SCREEN, SNIP_WINDOW};

use crate::link::Taken;
use crate::notify::{Note, Notifications};

type Rect = (i32, i32, i32, i32);

/// Pixels as the compositor wrote them: four bytes each, the last one unused.
struct Shot {
    pixels: glib::Bytes,
    width: i32,
    height: i32,
}

impl Shot {
    /// Takes over the file the compositor left next to its socket.
    fn load(number: usize, taken: &Taken) -> Option<Self> {
        let path = PathBuf::from(std::env::var_os("SNOWY_SOCKET")?);
        let path = path.with_extension(if number == 0 { "rgba".into() } else { format!("{number}.rgba") });
        let pixels = std::fs::read(&path);
        std::fs::remove_file(&path).ok();
        let (width, height) = (taken.width, taken.height);
        match pixels {
            Ok(pixels) if width > 0 && height > 0 && pixels.len() == width as usize * height as usize * 4 => {
                return Some(Self { pixels: glib::Bytes::from_owned(pixels), width, height });
            }
            Ok(_) => eprintln!("the picture of the screen is incomplete"),
            Err(err) => eprintln!("could not read the picture of the screen: {err}"),
        }
        None
    }

    fn whole(&self) -> Rect {
        (0, 0, self.width, self.height)
    }

    fn part(&self, (x, y, w, h): Rect) -> gdk::Texture {
        let stride = self.width as usize * 4;
        let start = y as usize * stride + x as usize * 4;
        let end = start + (h as usize - 1) * stride + w as usize * 4;
        let bytes = glib::Bytes::from_bytes(&self.pixels, start..end);
        gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::R8g8b8x8, &bytes, stride).upcast()
    }
}

/// Shows what the compositor took to choose a part of it, or keeps all of it.
pub fn captured(app: &gtk::Application, notes: &Rc<Notifications>, front: Taken, cut: bool, others: Vec<Taken>) {
    let mut taken = std::iter::once(front).chain(others).enumerate().map(|(number, taken)| (Shot::load(number, &taken), taken));
    let Some((Some(shot), front)) = taken.next() else { return };
    if !cut {
        return keep(notes, &shot.part(shot.whole()), false);
    }
    let open = OPEN.with_borrow(Weak::upgrade).is_some_and(|open| open.sheets.borrow().iter().any(|sheet| sheet.window.is_mapped()));
    if open {
        // The files of the others too.
        return taken.for_each(drop);
    }
    let choice = Rc::new(Choice { notes: notes.clone(), sheets: RefCell::default(), at: Cell::new(0) });
    let others = taken.filter_map(|(shot, taken)| Some((shot?, taken))).filter(|(_, taken)| monitor(&taken.output).is_some());
    let all: Vec<_> = std::iter::once((shot, front)).chain(others).collect();
    for (index, (shot, taken)) in all.into_iter().enumerate() {
        let sheet = sheet(app, &choice, index, shot, taken);
        choice.sheets.borrow_mut().push(sheet);
    }
    choice.refresh();
    OPEN.set(Rc::downgrade(&choice));
    let windows: Vec<_> = choice.sheets.borrow().iter().map(|sheet| sheet.window.clone()).collect();
    windows.iter().for_each(gtk::Window::present);
}

/// The rectangle between two corners, within the picture; `None` if it is too small to be meant.
fn between(a: (f64, f64), b: (f64, f64), (_, _, w, h): Rect) -> Option<Rect> {
    let (left, right) = (a.0.min(b.0).max(0.0) as i32, (a.0.max(b.0).ceil() as i32).min(w));
    let (top, bottom) = (a.1.min(b.1).max(0.0) as i32, (a.1.max(b.1).ceil() as i32).min(h));
    (right - left >= 4 && bottom - top >= 4).then_some((left, top, right - left, bottom - top))
}

fn inside((x, y, w, h): Rect, (_, _, width, height): Rect) -> bool {
    x >= 0 && y >= 0 && w > 0 && h > 0 && x + w <= width && y + h <= height
}

/// The front window at a point.
fn window_at(windows: &[Rect], (x, y): (f64, f64)) -> Option<Rect> {
    let holds = |start: i32, length: i32, at: f64| at >= f64::from(start) && at < f64::from(start + length);
    windows.iter().find(|w| holds(w.0, w.2, x) && holds(w.1, w.3, y)).copied()
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Mode {
    #[default]
    Part,
    Window,
}

thread_local! {
    /// As it was used last.
    static MODE: Cell<Mode> = const { Cell::new(Mode::Part) };
    /// The choice on the screens. Its own picture would be in the next one.
    static OPEN: RefCell<Weak<Choice>> = const { RefCell::new(Weak::new()) };
}

/// One frozen screen.
struct Sheet {
    window: gtk::Window,
    shade: gtk::DrawingArea,
    bar: gtk::Box,
    hint: gtk::Label,
    modes: [(Mode, gtk::Button); 2],
    shot: Rc<Shot>,
}

/// All screens, frozen until a part of one is chosen.
struct Choice {
    notes: Rc<Notifications>,
    sheets: RefCell<Vec<Sheet>>,
    /// The screen with the pointer, which shows the tools.
    at: Cell<usize>,
}

impl Choice {
    /// Shows the way of choosing on all screens.
    fn refresh(&self) {
        let mode = MODE.get();
        for (index, sheet) in self.sheets.borrow().iter().enumerate() {
            for (own, button) in &sheet.modes {
                button.set_css_classes(if *own == mode { &["on"] } else { &[] });
            }
            sheet.hint.set_label(if mode == Mode::Part { "Drag to choose a part" } else { "Click a window" });
            let cursor = if mode == Mode::Part { crosshair() } else { gdk::Cursor::from_name("default", None).expect("built in") };
            sheet.shade.set_cursor(Some(&cursor));
            sheet.bar.set_visible(index == self.at.get());
            sheet.shade.queue_draw();
        }
    }

    /// Keeps a part of one screen, or nothing, and ends it on all.
    fn finish(&self, part: Option<(&Shot, Rect)>) {
        if let Some((shot, part)) = part {
            // While a window still has the keyboard, which copying needs.
            keep(&self.notes, &shot.part(part), true);
        }
        let sheets = self.sheets.take();
        sheets.iter().for_each(|sheet| sheet.window.destroy());
    }

    /// Keeps the whole screen with the pointer.
    fn finish_whole(&self) {
        let shot = self.sheets.borrow().get(self.at.get()).map(|sheet| sheet.shot.clone());
        if let Some(shot) = shot {
            self.finish(Some((&shot, shot.whole())));
        }
    }
}

/// Lets the user drag a rectangle on a frozen screen or click a window. Enter takes everything, Escape nothing.
fn sheet(app: &gtk::Application, choice: &Rc<Choice>, index: usize, shot: Shot, taken: Taken) -> Sheet {
    let whole = shot.whole();
    let shot = Rc::new(shot);
    let windows: Vec<Rect> = taken.windows.into_iter().map(|[x, y, w, h]| (x, y, w, h)).filter(|w| inside(*w, whole)).collect();
    let window = gtk::Window::builder().application(app).css_classes(["flyout"]).build();
    window.init_layer_shell();
    window.set_namespace(Some("snip"));
    window.set_layer(Layer::Overlay);
    // One of them is enough for the keys.
    window.set_keyboard_mode(if index == 0 { KeyboardMode::Exclusive } else { KeyboardMode::None });
    window.set_exclusive_zone(-1);
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        window.set_anchor(edge, true);
    }
    window.set_monitor(monitor(&taken.output).as_ref());

    let drag: Rc<Cell<Option<((f64, f64), (f64, f64))>>> = Rc::default();
    let picture = gtk::Picture::builder().paintable(&shot.part(whole)).content_fit(gtk::ContentFit::Fill).build();
    let shade = gtk::DrawingArea::builder().build();
    // The window under the pointer.
    let under: Rc<Cell<Option<Rect>>> = Rc::default();
    let (shown, framed) = (drag.clone(), under.clone());
    shade.set_draw_func(move |_, cr, w, h| {
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.45);
        cr.rectangle(0.0, 0.0, f64::from(w), f64::from(h));
        let part = match MODE.get() {
            Mode::Part => shown.get().and_then(|(a, b)| between(a, b, (0, 0, w, h))),
            // In the picture's own pixels.
            Mode::Window => framed.get().map(|(x, y, part_w, part_h)| {
                let (sx, sy) = (f64::from(w) / f64::from(whole.2), f64::from(h) / f64::from(whole.3));
                let real = |length: i32, scale: f64| (f64::from(length) * scale).round() as i32;
                (real(x, sx), real(y, sy), real(part_w, sx), real(part_h, sy))
            }),
        };
        if let Some((x, y, w, h)) = part {
            // The second rectangle is left out of the first.
            cr.set_fill_rule(gtk::cairo::FillRule::EvenOdd);
            cr.rectangle(f64::from(x), f64::from(y), f64::from(w), f64::from(h));
        }
        cr.fill().ok();
        if let Some((x, y, w, h)) = part {
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.set_line_width(1.0);
            cr.rectangle(f64::from(x) - 0.5, f64::from(y) - 0.5, f64::from(w) + 1.0, f64::from(h) + 1.0);
            cr.stroke().ok();
        }
    });
    let bar = gtk::Box::builder().spacing(4).css_classes(["snip-bar"]).halign(gtk::Align::Center).valign(gtk::Align::Start).build();
    let tool = |glyph: &'static str, tip: &str| {
        let button = gtk::Button::builder().child(&Glyph::new(glyph, 18).area).tooltip_text(tip).focusable(false).build();
        bar.append(&button);
        button
    };
    let modes = [(Mode::Part, tool(SNIP_PART, "Rectangle")), (Mode::Window, tool(SNIP_WINDOW, "Window"))];
    let everything = tool(SNIP_SCREEN, "Full screen (Enter)");
    bar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    let cancel = tool(CLOSE, "Close (Esc)");
    let hint = gtk::Label::new(None);
    bar.append(&hint);
    for (mode, button) in &modes {
        let (mode, choice) = (*mode, choice.clone());
        button.connect_clicked(move |_| {
            MODE.set(mode);
            choice.refresh();
        });
    }
    let layers = gtk::Overlay::builder().child(&picture).build();
    layers.add_overlay(&shade);
    layers.add_overlay(&bar);
    window.set_child(Some(&layers));

    let all = choice.clone();
    everything.connect_clicked(move |_| all.finish_whole());
    let all = choice.clone();
    cancel.connect_clicked(move |_| all.finish(None));
    let motion = gtk::EventControllerMotion::new();
    let all = choice.clone();
    motion.connect_enter(move |_, _, _| {
        if all.at.replace(index) != index {
            all.refresh();
        }
    });
    let left = under.clone();
    motion.connect_leave(glib::clone!(#[weak] shade, move |_| {
        if left.take().is_some() {
            shade.queue_draw();
        }
    }));
    let found = under.clone();
    motion.connect_motion(glib::clone!(#[weak] shade, move |_, x, y| {
        let scale = f64::from(whole.2) / f64::from(shade.width().max(1));
        let now = window_at(&windows, (x * scale, y * scale));
        if found.replace(now) != now && MODE.get() == Mode::Window {
            shade.queue_draw();
        }
    }));
    shade.add_controller(motion);
    let gesture = gtk::GestureDrag::new();
    let begun = drag.clone();
    gesture.connect_drag_begin(glib::clone!(#[weak] shade, #[weak] bar, move |_, x, y| {
        bar.set_visible(MODE.get() == Mode::Window);
        begun.set(Some(((x, y), (x, y))));
        shade.queue_draw();
    }));
    let moved = drag.clone();
    gesture.connect_drag_update(glib::clone!(#[weak] shade, move |_, x, y| {
        moved.set(moved.get().map(|(start, _)| (start, (start.0 + x, start.1 + y))));
        shade.queue_draw();
    }));
    let (all, own) = (choice.clone(), shot.clone());
    gesture.connect_drag_end(glib::clone!(#[weak] shade, #[weak] bar, move |_, x, y| {
        let dragged = drag.take();
        if MODE.get() == Mode::Window {
            if let Some(window) = under.get() {
                all.finish(Some((&own, window)));
            }
            return;
        }
        let part = dragged.and_then(|(start, _)| {
            // The window may be smaller than the picture on a scaled screen.
            let (sx, sy) = (f64::from(whole.2) / f64::from(shade.width().max(1)), f64::from(whole.3) / f64::from(shade.height().max(1)));
            between((start.0 * sx, start.1 * sy), ((start.0 + x) * sx, (start.1 + y) * sy), whole)
        });
        match part {
            Some(part) => all.finish(Some((&own, part))),
            None => {
                bar.set_visible(true);
                shade.queue_draw();
            }
        }
    }));
    shade.add_controller(gesture);
    let keys = gtk::EventControllerKey::new();
    let all = choice.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        match key {
            gdk::Key::Escape => all.finish(None),
            gdk::Key::Return | gdk::Key::KP_Enter => all.finish_whole(),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    window.add_controller(keys);
    Sheet { window, shade, bar, hint, modes, shot }
}

fn crosshair() -> gdk::Cursor {
    gdk::Cursor::from_name("crosshair", None).unwrap_or_else(|| gdk::Cursor::from_name("default", None).expect("built in"))
}

pub fn monitor(name: &str) -> Option<gdk::Monitor> {
    let monitors = gdk::Display::default()?.monitors();
    let found = monitors.iter::<gdk::Monitor>().flatten().find(|m| m.connector().as_deref() == Some(name));
    found
}

/// Copies and saves a picture, and says so.
fn keep(notes: &Rc<Notifications>, picture: &gdk::Texture, focused: bool) {
    if focused {
        if let Some(display) = gdk::Display::default() {
            display.clipboard().set_texture(picture);
        }
    }
    let (notes, picture) = (notes.clone(), picture.clone());
    glib::spawn_future_local(async move {
        let saved = picture.clone();
        // Packing a large picture takes a while.
        let result = gio::spawn_blocking(move || save(&saved)).await;
        let (path, png) = match result {
            Ok(Ok(done)) => done,
            Ok(Err(err)) => return eprintln!("could not save the picture: {err}"),
            Err(_) => return eprintln!("could not save the picture"),
        };
        // Without the keyboard only a program made for it can fill the clipboard.
        let copied = focused || copy_unfocused(png).await;
        let note = Note {
            app: "Snipping Tool".into(),
            title: if copied { "Screenshot copied to clipboard".into() } else { "Screenshot saved".into() },
            body: "Automatically saved to screenshots folder.".into(),
            icon: crate::notify::icon("applets-screenshooter"),
            picture: Some(picture),
            opens: Some(gio::File::for_path(path)),
            ..Note::default()
        };
        notes.show(note);
    });
}

async fn copy_unfocused(png: glib::Bytes) -> bool {
    let args = ["wl-copy", "--type", "image/png"].map(std::ffi::OsStr::new);
    let Ok(process) = gio::Subprocess::newv(&args, gio::SubprocessFlags::STDIN_PIPE) else { return false };
    process.communicate_future(Some(&png)).await.is_ok() && process.is_successful()
}

fn save(picture: &gdk::Texture) -> Result<(PathBuf, glib::Bytes), Box<dyn std::error::Error + Send + Sync>> {
    let pictures = glib::user_special_dir(glib::UserDirectory::Pictures).unwrap_or_else(glib::home_dir);
    let dir = pictures.join("Screenshots");
    std::fs::create_dir_all(&dir)?;
    let name = glib::DateTime::now_local()?.format("Screenshot %Y-%m-%d %H%M%S")?;
    let png = picture.save_to_png_bytes();
    for number in 1.. {
        let name = if number == 1 { format!("{name}.png") } else { format!("{name} ({number}).png") };
        let path = dir.join(name);
        // Two in one second must not replace each other.
        match std::fs::File::options().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                std::io::Write::write_all(&mut file, &png)?;
                return Ok((path, png));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err.into()),
        }
    }
    unreachable!("some number is always free")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_front_window_is_chosen() {
        let windows = [(10, 10, 50, 50), (0, 0, 100, 100)];
        assert_eq!(window_at(&windows, (20.0, 20.0)), Some(windows[0]));
        assert_eq!(window_at(&windows, (60.0, 20.0)), Some(windows[1]));
        assert_eq!(window_at(&windows, (100.0, 20.0)), None);
        assert!(inside(windows[1], (0, 0, 100, 100)) && !inside((90, 0, 20, 10), (0, 0, 100, 100)) && !inside((-1, 0, 20, 10), (0, 0, 100, 100)));
    }

    #[test]
    fn a_drag_in_any_direction_stays_inside() {
        let whole = (0, 0, 100, 50);
        assert_eq!(between((10.0, 10.0), (30.0, 20.0), whole), Some((10, 10, 20, 10)));
        assert_eq!(between((30.0, 20.0), (10.0, 10.0), whole), Some((10, 10, 20, 10)));
        assert_eq!(between((90.0, 40.0), (500.0, 500.0), whole), Some((90, 40, 10, 10)));
        assert_eq!(between((10.0, 10.0), (11.0, 11.0), whole), None);
    }
}
