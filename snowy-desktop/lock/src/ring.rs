//! The ring of dots that runs while somebody has to wait.

use std::f64::consts::TAU;

use gtk::glib;
use gtk::prelude::*;

const DOTS: usize = 6;
/// Seconds for one round.
const ROUND: f64 = 1.9;

/// Where each dot is after so many seconds, as a part of the whole circle: they bunch up at the bottom and spread out
/// at the top.
fn places(seconds: f64) -> [f64; DOTS] {
    std::array::from_fn(|index| {
        let along = (seconds / ROUND - index as f64 * 0.055).rem_euclid(1.0);
        // Slower near the start and the end of a round, which is the bottom.
        along - 0.55 * (along * TAU).sin() / TAU
    })
}

pub fn ring(size: i32) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder().content_width(size).content_height(size).halign(gtk::Align::Center).build();
    area.set_draw_func(|area, context, width, height| {
        let seconds = area.frame_clock().map_or(0.0, |clock| clock.frame_time() as f64 / 1e6);
        let (x, y) = (f64::from(width) / 2.0, f64::from(height) / 2.0);
        let dot = f64::from(width) / 17.0;
        context.set_source_rgb(1.0, 1.0, 1.0);
        for place in places(seconds) {
            let (sin, cos) = (place * TAU).sin_cos();
            context.arc(x - sin * (x - dot), y + cos * (y - dot), dot, 0.0, TAU);
            context.fill().ok();
        }
    });
    area.add_tick_callback(|area, _| {
        area.queue_draw();
        glib::ControlFlow::Continue
    });
    area
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dots_only_run_forward() {
        for step in 0..200 {
            let at = f64::from(step) * 0.01;
            for (now, next) in places(at).into_iter().zip(places(at + 0.01)) {
                let moved = (next - now).rem_euclid(1.0);
                assert!(moved > 0.0 && moved < 0.05, "{moved}");
            }
        }
    }
}
