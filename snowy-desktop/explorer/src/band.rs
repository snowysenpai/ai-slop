//! The box that selects the files it touches. That of GTK selects only when it is let go of, and cannot begin beside
//! the columns of a table.

use std::collections::BTreeMap;

use gtk::glib;
use gtk::graphene::Rect;

/// A box that is being drawn.
pub struct Band {
    /// Where it began, in the contents, which may scroll meanwhile.
    pub from: (f64, f64),
    /// Where the pointer is, in the view.
    pub to: (f64, f64),
    /// How far the contents were scrolled when it was drawn last.
    pub scrolled: f64,
    /// What was selected before, with Ctrl or Shift held.
    pub kept: gtk::Bitset,
    pub timer: Option<glib::SourceId>,
}

impl Drop for Band {
    fn drop(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
    }
}

/// The box between two corners.
pub fn between(a: (f64, f64), b: (f64, f64)) -> Rect {
    let (x, y) = (a.0.min(b.0), a.1.min(b.1));
    Rect::new(x as f32, y as f32, ((a.0 - b.0).abs() as f32).max(1.0), ((a.1 - b.1).abs() as f32).max(1.0))
}

/// The files that a box touches. Only the rows on the screen exist as widgets, so the places of the others are worked
/// out from these: all rows are equally high.
pub fn touched(seen: &BTreeMap<u32, Rect>, count: u32, area: &Rect) -> Vec<u32> {
    let mut found = Vec::new();
    let Some((&first, origin)) = seen.first_key_value() else { return found };
    let same_line = |a: &Rect, b: &Rect| (a.y() - b.y()).abs() < 1.0;
    let across = seen.values().map(|a| seen.values().filter(|b| same_line(a, b)).count()).max().unwrap_or(1) as u32;
    let line = first / across;
    let next = seen.iter().map(|(position, place)| (position / across, place)).filter(|(l, _)| *l > line).last();
    let pitch = next.map_or(origin.height(), |(l, place)| (place.y() - origin.y()) / (l - line) as f32).max(1.0);
    let top = origin.y() - line as f32 * pitch;
    let lines = count.div_ceil(across);
    let begin = ((area.y() - top) / pitch).floor().max(0.0) as u32;
    let end = (((area.y() + area.height() - top) / pitch).floor() + 1.0).max(0.0) as u32;
    for column in 0..across {
        let Some(place) = seen.iter().find(|(position, _)| *position % across == column).map(|(_, place)| place) else { continue };
        for line in begin..end.min(lines) {
            let position = line * across + column;
            let here = Rect::new(place.x(), top + line as f32 * pitch, place.width(), place.height());
            if position < count && here.intersection(area).is_some() {
                found.push(position);
            }
        }
    }
    found
}

/// How far to scroll at once while the pointer is at the upper or lower edge or beyond it.
pub fn push(at: f64, top: f64, bottom: f64) -> f64 {
    const NEAR: f64 = 16.0;
    let over = (at - (bottom - NEAR)).max(0.0) - (top + NEAR - at).max(0.0);
    (over * 0.25).clamp(-40.0, 40.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(mut found: Vec<u32>) -> Vec<u32> {
        found.sort_unstable();
        found
    }

    #[test]
    fn rows_that_are_scrolled_away_count_too() {
        // Rows 10 to 14 of 100 can be seen, each 28 high.
        let seen = (10..15).map(|p| (p, Rect::new(0.0, p as f32 * 28.0, 600.0, 28.0))).collect();
        let area = between((900.0, 2.0 * 28.0 + 5.0), (300.0, 13.0 * 28.0 + 5.0));
        assert_eq!(all(touched(&seen, 100, &area)), (2..14).collect::<Vec<_>>());
        // Beside the columns there is nothing to touch.
        assert!(touched(&seen, 100, &between((900.0, 0.0), (700.0, 900.0))).is_empty());
        // Below the last row, and without any.
        assert_eq!(all(touched(&seen, 15, &between((10.0, 400.0), (20.0, 9000.0)))), [14]);
        assert!(touched(&BTreeMap::new(), 0, &area).is_empty());
    }

    #[test]
    fn tiles_are_found_by_line_and_column() {
        // Three in a line, 100 apart; 8 in all.
        let seen = (0..8).map(|p| (p, Rect::new((p % 3) as f32 * 100.0, (p / 3) as f32 * 120.0 + 8.0, 90.0, 110.0))).collect();
        assert_eq!(all(touched(&seen, 8, &between((150.0, 60.0), (250.0, 200.0)))), [1, 2, 4, 5]);
        assert_eq!(all(touched(&seen, 8, &between((92.0, 0.0), (98.0, 400.0)))), [0; 0]);
        assert_eq!(all(touched(&seen, 8, &between((0.0, 300.0), (400.0, 301.0)))), [6, 7]);
    }

    #[test]
    fn the_edges_scroll() {
        assert_eq!(push(300.0, 26.0, 600.0), 0.0);
        assert!(push(620.0, 26.0, 600.0) > 0.0 && push(10.0, 26.0, 600.0) < 0.0);
        assert_eq!(push(9000.0, 26.0, 600.0), 40.0);
    }
}
