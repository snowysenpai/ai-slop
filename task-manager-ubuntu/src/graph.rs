//! Rolling graphs: up to two series over the last 60 samples, with a grid that moves along with them.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use gtk::prelude::*;

/// Number of steps between the left and the right edge.
pub const SPAN: usize = 60;

type Rgb = (u8, u8, u8);

/// How the second series is drawn: always dashed, for CPU kernel time also filled.
#[derive(Clone, Copy)]
pub struct Palette {
    line: Rgb,
    fill: Rgb,
    second_fill: Option<Rgb>,
}

pub const CPU: Palette = Palette { line: (0x39, 0xb8, 0xe3), fill: (0x0f, 0x31, 0x3b), second_fill: Some((0x09, 0x3f, 0x4f)) };
pub const MEMORY: Palette = Palette { line: (0x5c, 0x9e, 0xfa), fill: (0x0f, 0x1d, 0x34), second_fill: None };
pub const DISK: Palette = Palette { line: (0x78, 0xb3, 0x18), fill: (0x2d, 0x3e, 0x0f), second_fill: None };
pub const NETWORK: Palette = Palette { line: (0xf5, 0x62, 0x8e), fill: (0x43, 0x0f, 0x22), second_fill: None };
pub const GPU: Palette = Palette { line: (0xd3, 0x63, 0xe6), fill: (0x41, 0x0f, 0x46), second_fill: None };

struct Inner {
    samples: RefCell<VecDeque<(f64, f64)>>,
    /// Samples ever pushed; fixes the grid to the samples instead of the frame.
    count: Cell<usize>,
    show_second: Cell<bool>,
    /// Top of the graph; without one it follows the largest sample, but never drops below the floor.
    max: Option<f64>,
    floor: f64,
    palette: Palette,
    areas: RefCell<Vec<gtk::DrawingArea>>,
}

/// The data behind one or more graphs that always show the same thing (page and sidebar thumbnail).
#[derive(Clone)]
pub struct History(Rc<Inner>);

/// The next 1, 2 or 5 times a power of ten.
fn nice(v: f64) -> f64 {
    let base = 10f64.powf(v.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * base).find(|m| *m >= v * 0.999).unwrap_or(v)
}

impl History {
    fn build(max: Option<f64>, floor: f64, palette: Palette) -> Self {
        Self(Rc::new(Inner {
            samples: Default::default(),
            count: Cell::new(0),
            show_second: Cell::new(true),
            max,
            floor,
            palette,
            areas: Default::default(),
        }))
    }

    pub fn fixed(max: f64, palette: Palette) -> Self {
        Self::build(Some(max), max, palette)
    }

    pub fn scaled(floor: f64, palette: Palette) -> Self {
        Self::build(None, floor, palette)
    }

    pub fn push(&self, first: f64, second: f64) {
        let mut samples = self.0.samples.borrow_mut();
        if samples.len() > SPAN {
            samples.pop_front();
        }
        samples.push_back((first, second));
        self.0.count.set(self.0.count.get() + 1);
        drop(samples);
        self.redraw();
    }

    pub fn show_second(&self, show: bool) {
        self.0.show_second.set(show);
        self.redraw();
    }

    pub fn max(&self) -> f64 {
        self.0.max.unwrap_or_else(|| {
            let peak = self.0.samples.borrow().iter().map(|(a, b)| a.max(*b)).fold(0.0, f64::max);
            nice(peak.max(self.0.floor))
        })
    }

    fn redraw(&self) {
        self.0.areas.borrow().iter().for_each(|a| a.queue_draw());
    }

    fn area(&self, columns: usize, rows: usize) -> gtk::DrawingArea {
        let area = gtk::DrawingArea::new();
        let history = self.clone();
        area.set_draw_func(move |_, cr, w, h| history.draw(cr, w as f64, h as f64, columns, rows));
        self.0.areas.borrow_mut().push(area.clone());
        area
    }

    /// A page-size graph; `rows` is the number of horizontal divisions.
    pub fn graph(&self, rows: usize) -> gtk::DrawingArea {
        let area = self.area(20, rows);
        area.set_hexpand(true);
        area
    }

    pub fn thumbnail(&self) -> gtk::DrawingArea {
        let area = self.area(0, 0);
        area.set_content_width(60);
        area.set_content_height(40);
        area.set_valign(gtk::Align::Center);
        area
    }

    fn draw(&self, cr: &gtk::cairo::Context, w: f64, h: f64, columns: usize, rows: usize) {
        let inner = &self.0;
        let paint = |(r, g, b): Rgb| cr.set_source_rgb(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
        paint(if columns == 0 { (0x29, 0x29, 0x29) } else { (0x19, 0x19, 0x19) });
        let _ = cr.paint();
        cr.set_line_width(1.0);

        let samples = inner.samples.borrow();
        let (step, max) = (w / SPAN as f64, self.max());
        let start = w - step * samples.len().saturating_sub(1) as f64;
        let series = |pick: fn(&(f64, f64)) -> f64| {
            for (i, s) in samples.iter().enumerate() {
                cr.line_to(start + step * i as f64, h - 0.5 - (pick(s) / max).clamp(0.0, 1.0) * (h - 1.0));
            }
        };
        let fill = |pick: fn(&(f64, f64)) -> f64, color: Rgb| {
            cr.new_path();
            series(pick);
            cr.line_to(w, h);
            cr.line_to(start, h);
            cr.close_path();
            paint(color);
            let _ = cr.fill();
        };
        let second = inner.show_second.get();
        if samples.len() > 1 {
            fill(|s| s.0, inner.palette.fill);
            if let Some(color) = inner.palette.second_fill.filter(|_| second) {
                fill(|s| s.1, color);
            }
        }

        if columns > 0 {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.07);
            let every = SPAN / columns;
            let mut back = inner.count.get() % every;
            while back <= SPAN {
                let x = (w - step * back as f64).floor() + 0.5;
                cr.move_to(x, 0.0);
                cr.line_to(x, h);
                back += every;
            }
            for i in 1..rows {
                let y = (h * i as f64 / rows as f64).floor() + 0.5;
                cr.move_to(0.0, y);
                cr.line_to(w, y);
            }
            let _ = cr.stroke();
        }

        if samples.len() > 1 {
            paint(inner.palette.line);
            series(|s| s.0);
            let _ = cr.stroke();
            if second {
                cr.set_dash(&[3.0, 2.0], 0.0);
                series(|s| s.1);
                let _ = cr.stroke();
                cr.set_dash(&[], 0.0);
            }
        }
        paint((0x75, 0x75, 0x75));
        cr.rectangle(0.5, 0.5, w - 1.0, h - 1.0);
        let _ = cr.stroke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_rounds_up_to_friendly_numbers() {
        for (v, want) in [(1.0, 1.0), (1.1, 2.0), (450.0, 500.0), (900.0, 1000.0), (1000.0, 1000.0)] {
            assert_eq!(nice(v), want);
        }
        let h = History::scaled(100.0, DISK);
        assert_eq!(h.max(), 100.0);
        h.push(130.0, 340.0);
        assert_eq!(h.max(), 500.0);
    }

    #[test]
    fn keeps_exactly_one_span() {
        let h = History::fixed(100.0, CPU);
        (0..200).for_each(|i| h.push(i as f64, 0.0));
        assert_eq!(h.0.samples.borrow().len(), SPAN + 1);
    }
}
