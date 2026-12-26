//! The pages that are not folders: Home and This PC.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use snowy_ui::glyph::{Glyph, DOWN};

use crate::dialogs::{self, column};
use crate::files;
use crate::glyphs::{CLOCK, PIN};
use crate::places::{self, Drive, Location};
use crate::window::Window;

/// A title that folds away what is below it.
fn section(title: &impl IsA<gtk::Widget>, content: &impl IsA<gtk::Widget>) -> gtk::Box {
    let all = column(0);
    let head = gtk::Box::builder().css_classes(["section"]).build();
    let arrow = Glyph::new(DOWN, 14);
    let fold = gtk::Button::builder().child(&arrow.area).css_classes(["fold"]).valign(gtk::Align::Center).build();
    let weak = content.as_ref().downgrade();
    fold.connect_clicked(move |_| {
        if let Some(content) = weak.upgrade() {
            content.set_visible(!content.is_visible());
            arrow.set(if content.is_visible() { DOWN } else { snowy_ui::glyph::CHEVRON_RIGHT });
        }
    });
    head.append(&fold);
    head.append(title);
    all.append(&head);
    all.append(content);
    all
}

fn heading(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text).css_classes(["heading"]).build()
}

/// Cards beside each other, as many as fit. Each opens with a double click or Enter.
fn cards(cards: Vec<gtk::Box>, open: impl Fn(usize) + 'static, menu: impl Fn(usize, &gtk::Widget, (f64, f64)) + 'static) -> gtk::FlowBox {
    let all = gtk::FlowBox::builder().homogeneous(true).max_children_per_line(20).activate_on_single_click(false).css_classes(["cards"]).build();
    let menu = Rc::new(menu);
    for (index, card) in cards.into_iter().enumerate() {
        card.set_width_request(260);
        on_right_click(&card, glib::clone!(#[strong] menu, move |card, at| menu(index, card, at)));
        all.append(&card);
    }
    all.connect_child_activated(move |_, child| open(child.index() as usize));
    all
}

fn on_right_click(widget: &impl IsA<gtk::Widget>, action: impl Fn(&gtk::Widget, (f64, f64)) + 'static) {
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
    click.connect_pressed(move |gesture, _, x, y| {
        gesture.set_state(gtk::EventSequenceState::Claimed);
        if let Some(widget) = gesture.widget() {
            action(&widget, (x, y));
        }
    });
    widget.add_controller(click);
}

fn line(text: &str, class: &str) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).ellipsize(pango::EllipsizeMode::End).css_classes([class]).build()
}

fn card(icon: &gio::Icon, lines: &[&gtk::Widget]) -> gtk::Box {
    let card = gtk::Box::builder().spacing(12).css_classes(["card"]).build();
    card.append(&gtk::Image::builder().gicon(icon).pixel_size(48).valign(gtk::Align::Start).build());
    let text = column(0);
    text.set_hexpand(true);
    for line in lines {
        text.append(*line);
    }
    card.append(&text);
    card
}

/// Returns the page and how many items it shows.
pub fn home(window: &Rc<Window>) -> (gtk::Widget, u32) {
    let pinned = places::quick();
    let quick = pinned.iter().map(|file| {
        let place = Location::Folder(file.clone());
        let below = match file.parent() {
            Some(folder) if !places::known().iter().any(|k| k.file.equal(file)) => shorten(&folder),
            _ => "Stored locally".into(),
        };
        let pin = Glyph::new(PIN, 12).area;
        pin.set_halign(gtk::Align::Start);
        pin.add_css_class("pin");
        card(&place.icon(), &[line(&place.title(), "name").upcast_ref(), line(&below, "below").upcast_ref(), pin.upcast_ref()])
    });
    let files: Rc<Vec<_>> = Rc::new(pinned.clone());
    let (weak, opened) = (Rc::downgrade(window), files.clone());
    let open = move |index: usize| {
        if let Some(window) = weak.upgrade() {
            window.go(Location::Folder(opened[index].clone()));
        }
    };
    let weak = Rc::downgrade(window);
    let menu = move |index: usize, card: &gtk::Widget, at| {
        if let Some(window) = weak.upgrade() {
            window.place_menu(card, at, &Location::Folder(files[index].clone()), None);
        }
    };
    let quick = section(&heading("Quick access"), &cards(quick.collect(), open, menu));

    let chip = gtk::Box::builder().spacing(9).css_classes(["chip"]).build();
    chip.append(&Glyph::new(CLOCK, 16).area);
    chip.append(&gtk::Label::new(Some("Recent")));
    let (recent, count) = recent(window);
    let all = column(0);
    all.add_css_class("page");
    all.append(&quick);
    all.append(&section(&chip, &recent));
    (all.upcast(), pinned.len() as u32 + count)
}

fn recent(window: &Rc<Window>) -> (gtk::Box, u32) {
    let mut found: Vec<gtk::RecentInfo> =
        gtk::RecentManager::default().items().into_iter().filter(|i| i.is_local() && i.exists()).collect();
    found.sort_by_key(|i| std::cmp::Reverse(i.visited().to_unix().max(i.modified().to_unix())));
    found.truncate(20);
    let all = column(0);
    if found.is_empty() {
        all.append(&line("After you've opened some files, we'll show the most recent ones here.", "nothing"));
        return (all, 0);
    }
    let row = |name: &gtk::Widget, date: &gtk::Widget| {
        let row = gtk::Grid::builder().column_homogeneous(true).build();
        row.attach(name, 0, 0, 9, 1);
        row.attach(date, 9, 0, 8, 1);
        row
    };
    let head = row(line("Name", "big").upcast_ref(), line("Date accessed", "big").upcast_ref());
    head.add_css_class("recent-head");
    all.append(&head);
    let list = gtk::ListBox::builder().activate_on_single_click(false).css_classes(["recent"]).build();
    for item in &found {
        let file = gio::File::for_uri(&item.uri());
        let folder = file.parent().map(|p| shorten(&p)).unwrap_or_default();
        let icon = item.gicon().unwrap_or_else(|| places::themed(&["text-x-generic"]));
        let name = gtk::Box::builder().spacing(12).build();
        name.append(&gtk::Image::builder().gicon(&icon).pixel_size(32).build());
        let text = column(0);
        text.set_valign(gtk::Align::Center);
        text.append(&line(&item.display_name(), "name"));
        text.append(&line(&folder, "below"));
        name.append(&text);
        let date = files::date(item.visited().to_unix().max(item.modified().to_unix()));
        let row = row(name.upcast_ref(), line(&date, "date").upcast_ref());
        row.set_tooltip_text(Some(&format!("Path: {folder}")));
        let weak = Rc::downgrade(window);
        on_right_click(&row, move |row, at| {
            if let Some(window) = weak.upgrade() {
                window.recent_menu(row, at, &file);
            }
        });
        list.append(&row);
    }
    let (weak, count) = (Rc::downgrade(window), found.len() as u32);
    list.connect_row_activated(move |_, row| {
        if let (Some(window), Some(item)) = (weak.upgrade(), found.get(row.index() as usize)) {
            window.open_unknown(gio::File::for_uri(&item.uri()));
        }
    });
    all.append(&list);
    (all, count)
}

/// A folder as seen from the nearest well known one: "Pictures/Screenshots".
fn shorten(folder: &gio::File) -> String {
    let (_, steps) = Location::Folder(folder.clone()).crumbs();
    let names: Vec<_> = steps.into_iter().map(|(name, _)| name).collect();
    names.join("/").replacen("Local Disk (/)", "", 1)
}

pub fn this_pc(window: &Rc<Window>) -> (gtk::Widget, u32) {
    let drives = Rc::new(places::drives(&window.volumes));
    let shown = drives.iter().map(|drive| {
        let used = gtk::ProgressBar::builder().css_classes(["used"]).build();
        let below = line("", "below");
        match drive.root() {
            None => {
                used.set_visible(false);
                below.set_label("Not mounted. Open it to connect.");
            }
            Some(root) => {
                let (used, below) = (used.clone(), below.clone());
                glib::spawn_future_local(async move {
                    let wanted = "filesystem::size,filesystem::free";
                    let info = root.query_filesystem_info_future(wanted, glib::Priority::DEFAULT).await;
                    let numbers = info.map(|i| (i.attribute_uint64("filesystem::size"), i.attribute_uint64("filesystem::free")));
                    let Ok((size, free)) = numbers.as_ref().copied() else { return used.set_visible(false) };
                    if size == 0 {
                        return used.set_visible(false);
                    }
                    let share = 1.0 - free as f64 / size as f64;
                    used.set_fraction(share);
                    if share > 0.9 {
                        used.add_css_class("full");
                    }
                    below.set_label(&format!("{} free of {}", files::size(free), files::size(size)));
                });
            }
        }
        card(&drive.icon, &[line(&drive.name, "name").upcast_ref(), used.upcast_ref(), below.upcast_ref()])
    });
    let shown: Vec<_> = shown.collect();
    let count = shown.len() as u32;
    let (weak, all) = (Rc::downgrade(window), drives.clone());
    let open = move |index: usize| {
        if let Some(window) = weak.upgrade() {
            open_drive(&window, &all[index]);
        }
    };
    let weak = Rc::downgrade(window);
    let menu = move |index: usize, card: &gtk::Widget, at| {
        if let Some(window) = weak.upgrade() {
            window.drive_menu(card, at, &drives[index]);
        }
    };
    let page = column(0);
    page.add_css_class("page");
    page.append(&section(&heading("Devices and drives"), &cards(shown, open, menu)));
    (page.upcast(), count)
}

/// Goes to a drive, after mounting it if that is still to be done.
pub fn open_drive(window: &Rc<Window>, drive: &Drive) {
    if let Some(root) = drive.root() {
        return window.go(Location::Folder(root));
    }
    let Some(volume) = drive.volume.clone() else { return };
    let window = window.clone();
    glib::spawn_future_local(async move {
        let asking = gtk::MountOperation::new(Some(&window.window));
        let result = volume.mount_future(gio::MountMountFlags::NONE, Some(&asking)).await;
        match (result, volume.get_mount()) {
            (Ok(()), Some(mount)) => window.go(Location::Folder(mount.root())),
            (Ok(()), None) => {}
            // The user closed the question for the password.
            (Err(err), _) if err.matches(gio::IOErrorEnum::FailedHandled) => {}
            (Err(err), _) => dialogs::error(Some(window.window.upcast_ref()), "Location is not available", err.message()),
        }
    });
}

/// Turns a USB disk off, as nothing on it is in use anymore. Returns whether it was one that can be turned off.
async fn power_off(volume: &gio::Volume) -> Result<bool, glib::Error> {
    const NAME: &str = "org.freedesktop.UDisks2";
    const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
    // Another partition of the same disk may still be in use. This one is not, even if the list does not say so yet.
    if volume.drive().is_some_and(|d| d.volumes().iter().any(|v| v != volume && v.get_mount().is_some())) {
        return Ok(false);
    }
    let device = volume.identifier("unix-device");
    let Some(device) = device.as_deref().and_then(|d| d.strip_prefix("/dev/")).filter(|d| d.bytes().all(|b| b.is_ascii_alphanumeric())) else {
        return Ok(false);
    };
    let bus = gio::bus_get_future(gio::BusType::System).await?;
    let call = |path: &str, interface: &str, method: &str, values: glib::Variant| {
        // Turning a disk off waits for it.
        bus.call_future(Some(NAME), path, interface, method, Some(&values), None, gio::DBusCallFlags::NONE, 30_000)
    };
    let block = format!("/org/freedesktop/UDisks2/block_devices/{device}");
    let found = call(&block, PROPERTIES, "Get", ("org.freedesktop.UDisks2.Block", "Drive").to_variant()).await?;
    let Some(drive) = found.child_value(0).as_variant().and_then(|v| v.get::<glib::variant::ObjectPath>()) else { return Ok(false) };
    let about = call(drive.as_str(), PROPERTIES, "GetAll", ("org.freedesktop.UDisks2.Drive",).to_variant()).await?;
    let about = glib::VariantDict::new(Some(&about.child_value(0)));
    let is = |key: &str| about.lookup::<bool>(key).ok().flatten().unwrap_or(false);
    let bus_name = about.lookup::<String>("ConnectionBus").ok().flatten();
    // A card reader stays on for the next card.
    if bus_name.as_deref() != Some("usb") || !is("CanPowerOff") || is("MediaRemovable") {
        return Ok(false);
    }
    let options = glib::VariantDict::new(None).end();
    call(drive.as_str(), "org.freedesktop.UDisks2.Drive", "PowerOff", glib::Variant::tuple_from_iter([options])).await?;
    Ok(true)
}

/// Takes a drive off so that it can be unplugged.
pub fn eject(window: &Rc<Window>, drive: &Drive) {
    let (drive, window) = (drive.clone(), window.clone());
    glib::spawn_future_local(async move {
        let asking = gtk::MountOperation::new(Some(&window.window));
        let ejectable = drive.volume.as_ref().filter(|v| v.can_eject());
        let result = match (ejectable, &drive.mount) {
            (Some(volume), _) => volume.eject_with_operation_future(gio::MountUnmountFlags::NONE, Some(&asking)).await,
            (None, Some(mount)) => mount.unmount_with_operation_future(gio::MountUnmountFlags::NONE, Some(&asking)).await,
            _ => return,
        };
        match result {
            Err(err) if !err.matches(gio::IOErrorEnum::FailedHandled) => {
                dialogs::error(Some(window.window.upcast_ref()), "The drive could not be ejected", err.message());
            }
            Err(_) => {}
            Ok(()) => {
                let Some(volume) = &drive.volume else { return };
                match power_off(volume).await {
                    Ok(true) => {
                        let text = format!("{} can now be unplugged from the computer.", drive.name);
                        snowy_ui::run(&["notify-send", "--app-name=File Explorer", "--icon=drive-harddisk-usb", "Safe to remove hardware", &text]);
                    }
                    Ok(false) => {}
                    // Its files are safe all the same.
                    Err(err) => eprintln!("the disk stays on: {err}"),
                }
            }
        }
    });
}
