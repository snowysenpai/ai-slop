//! The first page: this computer at a glance, and ways to common settings.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::Align;

use super::{card, network, system};
use crate::glyphs;
use crate::ui::View;
use crate::widgets::{column, label, link, themes, Row};
use snowy_ui::glyph::Glyph;

pub fn build(view: &Rc<View>) {
    let hero = system::hero(view);
    let net = gtk::Box::builder().spacing(12).valign(Align::Center).build();
    let glyph = Glyph::new(snowy_ui::glyph::OFFLINE, 24);
    glyph.area.add_css_class("accent-icon");
    let texts = column(2);
    let (name, state) = (label("", "strong"), label("", "small"));
    texts.append(&name);
    texts.append(&state);
    net.append(&glyph.area);
    net.append(&texts);
    hero.append(&net);
    view.add(&hero);
    view.spawn(async move {
        let status = network::status().await;
        glyph.set(status.glyph());
        name.set_label(&status.name);
        state.set_label(status.state);
    });

    let grid = gtk::Grid::builder().column_spacing(10).row_spacing(10).column_homogeneous(true).css_classes(["tiles"]).build();
    let personal = tile("Personalize your device", "");
    let shown = themes(view, "home");
    shown.set_margin_start(20);
    shown.set_margin_top(6);
    shown.set_margin_bottom(28);
    personal.append(&shown);
    for id in ["background", "colors"] {
        personal.append(&plain(view, id));
    }
    grid.attach(&personal, 0, 0, 1, 1);

    let common = tile("Recommended settings", "Commonly used settings");
    for id in ["display", "sound", "power", "taskbar", "wifi"] {
        common.append(&plain(view, id));
    }
    grid.attach(&common, 1, 0, 1, 1);
    view.add(&grid);

    view.heading("This PC");
    for id in ["storage", "installed", "about"] {
        view.add(&card(view, id));
    }
}

fn tile(title: &str, about: &str) -> gtk::Box {
    let tile = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["card", "tile"]).valign(Align::Start).build();
    tile.append(&label(title, "tile-title"));
    if !about.is_empty() {
        tile.append(&label(about, "small"));
    }
    tile
}

/// A way to a page inside a tile: only its name.
fn plain(view: &Rc<View>, id: &'static str) -> gtk::Button {
    let ui = Rc::downgrade(&view.ui);
    let page = super::PAGES.iter().find(|page| page.id == id);
    let row = Row::new(Some(page.map_or(glyphs::INFO, |page| page.glyph)), page.map_or(id, |page| page.title), "");
    let button = link(row, move || {
        if let Some(ui) = ui.upgrade() {
            ui.open(id);
        }
    });
    button.set_css_classes(&["link", "sub", "plain"]);
    button
}
