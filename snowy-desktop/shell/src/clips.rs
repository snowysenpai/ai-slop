//! The panel of Super + V and Super + period: what was copied lately, to paste it again, emoji, kaomoji and symbols.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gdk_pixbuf, gio, glib, pango};

use crate::flyout::Flyout;
use crate::link::{self, Caret, Clip, Request};
use crate::{emoji, Shell};
use snowy_ui::glyph::{Glyph, CLOSE, FOLDER, PIN};

const PICTURE_HEIGHT: i32 = 96;
const TASKBAR: i32 = 48;

pub struct Panel {
    pub flyout: Flyout,
    list: gtk::ListBox,
    scroll: gtk::ScrolledWindow,
    empty: gtk::Label,
    clear: gtk::Button,
    shown: RefCell<Vec<Clip>>,
    panel: gtk::Box,
    pages: gtk::Stack,
    emoji: Rc<emoji::Page>,
}

const PAGES: [(&str, &str, &str); 4] =
    [("emoji", "😀", "Emoji"), ("kaomoji", ";-)", "Kaomoji"), ("symbols", "Ω", "Symbols"), ("clipboard", "📋", "Clipboard history")];
const WIDTH: i32 = 360;

impl Panel {
    pub fn new(app: &gtk::Application) -> Rc<Self> {
        let title = gtk::Label::builder().label("Clipboard").xalign(0.0).hexpand(true).css_classes(["heading"]).build();
        let clear = gtk::Button::builder().label("Clear all").css_classes(["note-tool", "wide"]).build();
        clear.connect_clicked(|_| link::send(&Request::ClearClips));
        let header = gtk::Box::builder().css_classes(["clips-header"]).build();
        header.append(&title);
        header.append(&clear);
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["clips"]).build();
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(460)
            .child(&list)
            .build();
        let empty = gtk::Label::builder()
            .label("Nothing here yet. What you copy shows up here.")
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes(["no-clips"])
            .build();
        let panel = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["panel"])
            .width_request(WIDTH)
            .build();
        let history = gtk::Box::new(gtk::Orientation::Vertical, 0);
        history.append(&header);
        history.append(&empty);
        history.append(&scroll);
        let pages = gtk::Stack::builder().vhomogeneous(false).build();
        let tabs = gtk::Box::builder().homogeneous(true).css_classes(["pages"]).build();
        panel.append(&tabs);
        panel.append(&pages);
        let flyout = Flyout::new(app, "clipboard", &panel, None);
        let this = Rc::new_cyclic(|weak: &std::rc::Weak<Self>| {
            let weak = weak.clone();
            // Closes first, since the text goes to the window behind.
            let pick: Rc<dyn Fn(&str)> = Rc::new(move |text| {
                if let Some(this) = weak.upgrade() {
                    this.flyout.close();
                }
                link::send(&Request::Type(text.to_owned()));
            });
            let emoji = emoji::Page::new(pick.clone());
            emoji.area.set_height_request(400);
            pages.add_named(&emoji.area, Some("emoji"));
            for (name, columns, texts) in [("kaomoji", 3, emoji::KAOMOJI), ("symbols", 8, emoji::SYMBOLS)] {
                let (area, list) = emoji::grid(columns, name, pick.clone());
                emoji::fill(&list, texts);
                area.set_height_request(400);
                pages.add_named(&area, Some(name));
            }
            pages.add_named(&history, Some("clipboard"));
            Self { flyout, list, scroll, empty, clear, shown: RefCell::default(), panel, pages: pages.clone(), emoji }
        });
        for (name, sign, tip) in PAGES {
            let tab = gtk::Button::builder().label(sign).tooltip_text(tip).css_classes(["page-tab"]).focusable(false).build();
            let weak = Rc::downgrade(&this);
            tab.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.show_page(name);
                }
            });
            tabs.append(&tab);
            pages.connect_visible_child_name_notify(glib::clone!(#[weak] tab, move |pages| {
                if pages.visible_child_name().as_deref() == Some(name) {
                    tab.add_css_class("on");
                } else {
                    tab.remove_css_class("on");
                }
            }));
        }

        let weak = Rc::downgrade(&this);
        this.list.connect_row_activated(move |_, row| {
            let Some(this) = weak.upgrade() else { return };
            let id = this.shown.borrow().get(row.index() as usize).map(|clip| clip.id);
            if let Some(id) = id {
                this.flyout.close();
                link::send(&Request::UseClip(id));
            }
        });
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(&this);
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(this) = weak.upgrade().filter(|_| key == gdk::Key::Delete) else { return glib::Propagation::Proceed };
            let row = this.list.focus_child().and_downcast::<gtk::ListBoxRow>();
            if let Some(clip) = row.and_then(|row| this.shown.borrow().get(row.index() as usize).cloned()) {
                link::send(&Request::RemoveClip(clip.id));
            }
            glib::Propagation::Stop
        });
        this.list.add_controller(keys);
        this
    }

    /// Shows these, the latest first.
    pub fn fill(&self, clips: Vec<Clip>) {
        let place = self.list.focus_child().and_downcast::<gtk::ListBoxRow>().map(|row| row.index());
        self.empty.set_visible(clips.is_empty());
        self.scroll.set_visible(!clips.is_empty());
        self.clear.set_sensitive(!clips.is_empty());
        // Pictures that stay are not read again.
        if *self.shown.borrow() != clips {
            let old = self.shown.replace(clips);
            let new = self.shown.borrow();
            for (index, clip) in old.iter().enumerate().rev() {
                if !new.contains(clip) {
                    if let Some(row) = self.list.row_at_index(index as i32) {
                        self.list.remove(&row);
                    }
                }
            }
            let left: Vec<&Clip> = old.iter().filter(|clip| new.contains(clip)).collect();
            let kept = new.iter().filter(|clip| old.contains(clip));
            if !kept.eq(left.iter().copied()) {
                // In another order.
                self.list.remove_all();
                new.iter().for_each(|clip| self.list.append(&row(clip)));
            } else {
                for (index, clip) in new.iter().enumerate().filter(|(_, clip)| !old.contains(clip)) {
                    self.list.insert(&row(clip), index as i32);
                }
            }
        }
        if let Some(place) = place.filter(|_| self.flyout.is_open()) {
            self.focus_row(place.min(self.shown.borrow().len() as i32 - 1));
        }
    }

    fn show_page(&self, page: &str) {
        self.pages.set_visible_child_name(page);
        match page {
            "emoji" => self.emoji.open(),
            "clipboard" => {
                self.scroll.vadjustment().set_value(0.0);
                self.focus_row(0);
            }
            _ => drop(self.pages.visible_child().map(|child| child.child_focus(gtk::DirectionType::TabForward))),
        }
    }

    /// Opens a page, turns to it, or closes it if it is the one that is open.
    pub fn shortcut(&self, shell: &Shell, page: &str, caret: Option<Caret>) {
        if self.flyout.is_open() {
            if self.pages.visible_child_name().as_deref() == Some(page) {
                self.flyout.close();
            } else {
                self.show_page(page);
            }
            return;
        }
        shell.close_flyouts();
        // Before it is shown, for its size.
        self.pages.set_visible_child_name(page);
        let screen = caret.as_ref().and_then(|caret| crate::snip::monitor(&caret.output));
        self.place(caret.as_ref().zip(screen.as_ref()));
        self.flyout.open(screen.as_ref());
        self.show_page(page);
    }

    /// Next to the text cursor, or without one at the bottom of the screen.
    fn place(&self, caret: Option<(&Caret, &gdk::Monitor)>) {
        let place = caret.map(|(caret, screen)| {
            let (_, height, _, _) = self.panel.measure(gtk::Orientation::Vertical, -1);
            let (_, width, _, _) = self.panel.measure(gtk::Orientation::Horizontal, -1);
            let area = screen.geometry();
            beside((caret.x, caret.y, caret.height), (width, height), (area.width(), area.height() - TASKBAR))
        });
        let (x, y) = place.unwrap_or_default();
        self.panel.set_halign(if place.is_some() { gtk::Align::Start } else { gtk::Align::Center });
        self.panel.set_valign(if place.is_some() { gtk::Align::Start } else { gtk::Align::End });
        // Not its margins, which the style has.
        self.panel.set_margin_start(x);
        self.panel.set_margin_top(y);
    }

    fn focus_row(&self, index: i32) {
        if let Some(row) = self.list.row_at_index(index) {
            row.grab_focus();
        }
    }
}

/// Under the text cursor, or above it if there is no room, and always whole on the screen.
fn beside((x, y, line): (i32, i32, i32), (width, height): (i32, i32), (right, bottom): (i32, i32)) -> (i32, i32) {
    // The panel has an empty edge of its own.
    let below = y + line - 6;
    let top = if below + height <= bottom { below } else { y - height + 6 };
    ((x - 12).min(right - width).max(0), top.min(bottom - height).max(0))
}

fn row(clip: &Clip) -> gtk::ListBoxRow {
    let line = gtk::Box::builder().spacing(8).build();
    if !clip.files.is_empty() {
        line.append(&Glyph::new(FOLDER, 16).area);
        line.append(&label(&names(&clip.files, clip.count)));
    } else if let Some(path) = &clip.picture {
        let picture = gtk::Picture::builder()
            .height_request(PICTURE_HEIGHT)
            .hexpand(true)
            .halign(gtk::Align::Start)
            .content_fit(gtk::ContentFit::ScaleDown)
            .build();
        load(&picture, path);
        line.append(&picture);
    } else {
        line.append(&label(&clip.text));
    }
    let remove = gtk::Button::builder()
        .child(&Glyph::new(CLOSE, 12).area)
        .css_classes(["note-close"])
        .tooltip_text("Delete")
        .valign(gtk::Align::Start)
        .focusable(false)
        .build();
    let id = clip.id;
    remove.connect_clicked(move |_| link::send(&Request::RemoveClip(id)));
    let pin = gtk::Button::builder()
        .child(&Glyph::new(PIN, 13).area)
        .css_classes(if clip.pinned { vec!["note-close", "kept"] } else { vec!["note-close"] })
        .tooltip_text(if clip.pinned { "Unpin" } else { "Pin: stays after signing out" })
        .focusable(false)
        .build();
    let on = !clip.pinned;
    pin.connect_clicked(move |_| link::send(&Request::PinClip { id, on }));
    let tools = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).valign(gtk::Align::Center).build();
    tools.append(&remove);
    tools.append(&pin);
    line.append(&tools);
    gtk::ListBoxRow::builder().child(&line).build()
}

fn label(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .lines(4)
        .ellipsize(pango::EllipsizeMode::End)
        .build()
}

fn names(files: &[String], count: usize) -> String {
    let name = |uri: &String| gio::File::for_uri(uri).basename().map(|n| n.display().to_string()).unwrap_or_else(|| uri.clone());
    let mut lines: Vec<String> = files.iter().map(name).collect();
    if count > files.len() {
        lines.push(format!("and {} more", count - files.len()));
    }
    lines.join("\n")
}

/// Reads a picture without holding up the panel.
fn load(target: &gtk::Picture, path: &Path) {
    let (target, path) = (target.downgrade(), path.to_owned());
    let factor = 2;
    glib::spawn_future_local(async move {
        let read = gio::spawn_blocking(move || {
            let small = gdk_pixbuf::Pixbuf::from_file_at_scale(path, 300 * factor, PICTURE_HEIGHT * factor, true)?;
            Ok::<_, glib::Error>(gdk::Texture::for_pixbuf(&small))
        });
        match (read.await, target.upgrade()) {
            (Ok(Ok(texture)), Some(target)) => target.set_paintable(Some(&texture)),
            (Ok(Err(err)), _) => eprintln!("could not show a copied picture: {err}"),
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{beside, names};

    #[test]
    fn the_panel_stays_on_the_screen() {
        assert_eq!(beside((500, 100, 20), (384, 500), (1920, 1032)), (488, 114));
        assert_eq!(beside((1900, 900, 20), (384, 500), (1920, 1032)), (1536, 406));
        assert_eq!(beside((5, 300, 20), (384, 700), (1366, 720)), (0, 0));
    }

    #[test]
    fn files_go_by_their_names() {
        let files = ["file:///a/b%20c.txt".to_owned(), "file:///d".to_owned()];
        assert_eq!(names(&files, 2), "b c.txt\nd");
        assert_eq!(names(&files, 5), "b c.txt\nd\nand 3 more");
    }
}
