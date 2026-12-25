//! Tells the compositor which parts of a surface should have what is behind them blurred.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::graphene;
use gtk::prelude::*;

use crate::link::{send, Pane, Request};

/// Blurs behind widgets of one window, wherever they are and however large they become.
pub struct Glass {
    name: String,
    window: gtk::Window,
    widgets: Vec<(gtk::Widget, f32)>,
    /// Blurred or not, and whether as acrylic.
    kind: Cell<Option<bool>>,
    sent: RefCell<Option<(Option<String>, Vec<Pane>)>>,
}

impl Glass {
    /// `widgets` come with the radius of their corners.
    pub fn new(name: &str, window: &gtk::Window, widgets: Vec<(gtk::Widget, f32)>) -> Rc<Self> {
        use gtk4_layer_shell::LayerShell;
        let glass =
            Rc::new(Self { name: name.into(), window: window.clone(), widgets, kind: Cell::new(None), sent: RefCell::default() });
        let weak = Rc::downgrade(&glass);
        window.connect_realize(move |window| {
            let Some(clock) = window.frame_clock() else { return };
            let weak = weak.clone();
            // Sizes are known by then; this runs only when something is drawn.
            clock.connect_layout(move |_| {
                if let Some(glass) = weak.upgrade() {
                    glass.update(glass.window.monitor().and_then(|m| m.connector()).map(Into::into));
                }
            });
        });
        glass
    }

    pub fn set(&self, kind: Option<bool>) {
        if self.kind.replace(kind) != kind {
            self.window.queue_draw();
            self.window.queue_resize();
        }
    }

    fn update(&self, output: Option<String>) {
        let mut panes = Vec::new();
        // An invisible window is only drawn to get it ready.
        if let Some(acrylic) = self.kind.get().filter(|_| self.window.opacity() > 0.0) {
            for (widget, radius) in self.widgets.iter().filter(|(w, _)| w.is_mapped()) {
                let Some(corner) = widget.compute_point(&self.window, &graphene::Point::new(0.0, 0.0)) else { continue };
                panes.push(Pane {
                    x: corner.x().round() as i32,
                    y: corner.y().round() as i32,
                    width: widget.width(),
                    height: widget.height(),
                    radius: *radius,
                    acrylic,
                });
            }
        }
        let now = Some((output, panes));
        if *self.sent.borrow() != now {
            self.sent.replace(now.clone());
            if let Some((output, panes)) = now {
                send(&Request::Glass { name: self.name.clone(), output, panes });
            }
        }
    }
}
