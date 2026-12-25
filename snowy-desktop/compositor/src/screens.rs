//! How the screens are used together: where they stand, which one is the main one, whether they show the same, and with
//! how many pixels. Kept in ~/.config/snowy/screens.json; Settings changes it through the socket.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use smithay::output::{Output, Scale};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::RegistrationToken;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::desktop::utils::with_surfaces_surface_tree;
use smithay::desktop::PopupManager;
use smithay::utils::{Logical, Point, Rectangle, Size, Transform};
use smithay::wayland::compositor::send_surface_state;
use smithay::wayland::fractional_scale::with_fractional_scale;
use tracing::warn;

use crate::state::{Backend, Snowy};

/// A change that may leave the user without a picture is taken back after this long.
const TRIAL: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Show {
    #[default]
    Extend,
    /// The others show what the main one shows.
    Duplicate,
    /// All but one are off.
    Only,
}

/// Pixels in both directions and thousandths of a hertz.
pub type Picture = (i32, i32, i32);

/// Screens are named by their connectors.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Layout {
    pub show: Show,
    pub main: Option<String>,
    /// The one that is on when only one is; else the main one.
    pub only: Option<String>,
    pub places: BTreeMap<String, (i32, i32)>,
    pub pictures: BTreeMap<String, Picture>,
    /// How large everything is drawn; 1 if missing.
    pub scales: BTreeMap<String, f64>,
    /// How far a screen is turned, in degrees against the clock.
    pub turns: BTreeMap<String, u16>,
    /// Color profiles.
    pub profiles: BTreeMap<String, PathBuf>,
    /// "left" puts external screens there as long as they have no place of their own.
    pub external: Option<String>,
}

/// What Settings is told of a screen.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ScreenInfo {
    pub name: String,
    /// Maker and model.
    pub title: String,
    pub on: bool,
    pub place: (i32, i32),
    pub picture: Picture,
    pub pictures: Vec<Picture>,
    /// What programs count in, after scaling and turning.
    pub size: (i32, i32),
    pub scale: f64,
    pub scales: Vec<f64>,
    pub turn: u16,
    /// Whether the screen itself can show high dynamic range.
    pub hdr: bool,
}

/// The sizes that leave enough room for programs on a screen with this many pixels.
pub fn scales(picture: Picture) -> Vec<f64> {
    let (long, short) = (picture.0.max(picture.1), picture.0.min(picture.1));
    let all = [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0, 3.5];
    all.into_iter().filter(|s| *s == 1.0 || (f64::from(short) / s >= 600.0 && f64::from(long) / s >= 1000.0)).collect()
}

pub fn built_in(name: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|kind| name.starts_with(kind))
}

impl Layout {
    pub fn load() -> Self {
        let value = crate::state::config("screens.json");
        if value.is_null() {
            return Self::default();
        }
        serde_json::from_value(value).unwrap_or_else(|err| {
            warn!("screens.json is damaged, using the defaults: {err}");
            Self::default()
        })
    }

    fn save(&self) -> std::io::Result<()> {
        let dir = crate::state::config_dir().ok_or(std::io::ErrorKind::NotFound)?;
        std::fs::create_dir_all(&dir)?;
        let new = dir.join("screens.json.new");
        std::fs::write(&new, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(new, dir.join("screens.json"))
    }

    /// The main one of these screens: the chosen one, else the built-in one, else the first.
    pub fn main_of<'a>(&self, names: &[&'a str]) -> Option<&'a str> {
        let chosen = names.iter().find(|n| self.main.as_deref() == Some(**n));
        chosen.or_else(|| names.iter().find(|n| built_in(n))).or(names.first()).copied()
    }

    /// The one of these screens that is on when only one is.
    pub fn alone<'a>(&self, names: &[&'a str]) -> Option<&'a str> {
        names.iter().find(|n| self.only.as_deref() == Some(**n)).copied().or_else(|| self.main_of(names))
    }

    /// How large everything is on a screen. A copy of the main one follows that.
    pub fn scale(&self, name: &str, picture: Picture) -> f64 {
        let wish = self.scales.get(name).copied().unwrap_or(1.0);
        // A smaller resolution may not leave room for it.
        scales(picture).into_iter().filter(|s| *s <= wish).last().unwrap_or(1.0)
    }

    pub fn turn(&self, name: &str) -> Transform {
        match self.turns.get(name) {
            Some(90) => Transform::_90,
            Some(180) => Transform::_180,
            Some(270) => Transform::_270,
            _ => Transform::Normal,
        }
    }

    /// Where the screens go. Places from the user only count if they leave no gap that the pointer cannot cross.
    fn arrange(&self, screens: &[(String, Size<i32, Logical>)]) -> Vec<Point<i32, Logical>> {
        let chosen: Option<Vec<_>> = screens
            .iter()
            .map(|(name, size)| self.places.get(name).map(|place| Rectangle::new(Point::from(*place), *size)))
            .collect();
        if let Some(chosen) = chosen.filter(|places| fit(places)) {
            // xwayland-satellite and old programs are happiest without places below zero.
            let left = chosen.iter().map(|r| r.loc.x).min().unwrap_or(0);
            let top = chosen.iter().map(|r| r.loc.y).min().unwrap_or(0);
            return chosen.into_iter().map(|r| r.loc - Point::from((left, top))).collect();
        }
        // In a row; the order of the places still counts.
        let left = self.external.as_deref() == Some("left");
        let known = screens.iter().all(|(name, _)| self.places.contains_key(name));
        let mut order: Vec<usize> = (0..screens.len()).collect();
        order.sort_by_key(|i| {
            let name = &screens[*i].0;
            let place = if known { self.places[name].0 } else { 0 };
            (place, built_in(name) == left, name)
        });
        let mut places = vec![Point::default(); screens.len()];
        let mut x = 0;
        for index in order {
            places[index] = (x, 0).into();
            x += screens[index].1.w;
        }
        places
    }
}

/// Whether no two screens overlap and all are connected by shared edges.
fn fit(places: &[Rectangle<i32, Logical>]) -> bool {
    let touch = |a: &Rectangle<i32, Logical>, b: &Rectangle<i32, Logical>| {
        let (ax, ay) = (a.loc.x + a.size.w, a.loc.y + a.size.h);
        let (bx, by) = (b.loc.x + b.size.w, b.loc.y + b.size.h);
        let beside = (ax == b.loc.x || bx == a.loc.x) && a.loc.y < by && b.loc.y < ay;
        let above = (ay == b.loc.y || by == a.loc.y) && a.loc.x < bx && b.loc.x < ax;
        beside || above
    };
    let apart = places.iter().enumerate().all(|(i, a)| places[..i].iter().all(|b| !a.overlaps(*b)));
    let mut reached = vec![0];
    let mut next = 0;
    while let Some(at) = reached.get(next).copied().filter(|_| !places.is_empty()) {
        for other in 0..places.len() {
            if !reached.contains(&other) && touch(&places[at], &places[other]) {
                reached.push(other);
            }
        }
        next += 1;
    }
    apart && reached.len() >= places.len()
}

impl Snowy {
    /// Puts the screens where they belong and keeps windows where they are on theirs.
    pub fn arrange_screens(&mut self) {
        self.dress_screens();
        let before: Vec<Rectangle<i32, Logical>> =
            self.windows.iter().map(|e| self.screen_of(self.output_of(e).as_ref())).collect();
        let homes: Vec<Option<Output>> = self.windows.iter().map(|e| self.output_of(e)).collect();
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        let at = self.seat.get_pointer().map(|p| p.current_location()).unwrap_or_default();
        let under = self.output_at(at).map(|o| (self.screen_of(Some(&o)).loc, o));
        let screens: Vec<_> = outputs.iter().map(|o| (o.name(), self.screen_of(Some(o)).size)).collect();
        for (output, place) in outputs.iter().zip(self.layout.arrange(&screens)) {
            output.change_current_state(None, None, None, Some(place));
            self.space.map_output(output, place);
            smithay::desktop::layer_map_for_output(output).arrange();
        }
        let order = self.stack();
        for ((index, old), home) in before.into_iter().enumerate().zip(homes) {
            let shift = self.screen_of(home.as_ref()).loc - old.loc;
            let entry = &mut self.windows[index];
            entry.at += shift;
            entry.normal.loc += shift;
            if let Some(loc) = self.space.element_location(&entry.window).filter(|_| shift != Point::default()) {
                self.space.map_element(entry.window.clone(), loc + shift, false);
            }
        }
        // The pointer stays where it was on its screen.
        if let (Some((old, output)), Some(pointer)) = (under, self.seat.get_pointer()) {
            pointer.set_location(at + (self.screen_of(Some(&output)).loc - old).to_f64());
        }
        self.restack(&order);
        self.rescue_windows();
        self.redraw();
        self.tell_screens();
    }

    /// Scales and turns the screens as the user likes.
    pub fn dress_screens(&mut self) {
        for output in self.space.outputs().cloned().collect::<Vec<_>>() {
            let name = output.name();
            let scale = self.layout.scale(&name, picture_of(&output));
            let mut turn = self.layout.turn(&name);
            if name == "nested" {
                // The window of the test is upside down to begin with.
                turn = turn + Transform::Flipped180;
            }
            if output.current_scale().fractional_scale() != scale || output.current_transform() != turn {
                output.change_current_state(None, Some(turn), Some(Scale::Fractional(scale)), None);
            }
        }
        let main = self.output();
        if let Backend::Hardware(hardware) = &mut self.backend {
            hardware.dress(main.as_ref());
        }
        self.apply_colors();
    }

    /// Tells every program how large to draw, by the screen that it is on.
    pub fn tell_scales(&self) {
        let tell = |surface: &WlSurface, output: &Output| {
            let (scale, turn) = (output.current_scale(), output.current_transform());
            with_surfaces_surface_tree(surface, |surface, states| {
                with_fractional_scale(states, |s| s.set_preferred_scale(scale.fractional_scale()));
                send_surface_state(surface, states, scale.integer_scale(), turn);
            });
        };
        let tell_all = |surface: &WlSurface, output: &Output| {
            tell(surface, output);
            for (popup, _) in PopupManager::popups_for_surface(surface) {
                tell(popup.wl_surface(), output);
            }
        };
        for entry in &self.windows {
            if let (Some(toplevel), Some(output)) = (entry.window.toplevel(), self.output_of(entry)) {
                tell_all(toplevel.wl_surface(), &output);
            }
        }
        for output in self.space.outputs() {
            for layer in smithay::desktop::layer_map_for_output(output).layers() {
                tell_all(layer.wl_surface(), output);
            }
            if let Some(surface) = self.lock.as_ref().and_then(|l| l.surface_on(output)) {
                tell(surface.wl_surface(), output);
            }
        }
    }

    /// Settings has a new wish. On trial it is only kept if the user confirms to see it.
    pub fn set_screens(&mut self, layout: Layout, trial: bool) {
        let old = match self.trial.take() {
            Some((old, timer)) => {
                self.handle.remove(timer);
                old
            }
            None => self.layout.clone(),
        };
        self.layout = layout;
        if trial {
            let timer = self.handle.insert_source(Timer::from_duration(TRIAL), |_, _, state| {
                state.trial.take().into_iter().for_each(|(old, _)| state.apply_screens(old));
                TimeoutAction::Drop
            });
            match timer {
                Ok(timer) => self.trial = Some((old.clone(), timer)),
                Err(err) => {
                    warn!("could not try the new screen settings: {err}");
                    self.layout = old;
                    return;
                }
            }
        }
        self.apply_screens(self.layout.clone());
        if self.output().is_none() {
            warn!("the new screen settings leave no picture");
            self.undo_screens();
            if self.output().is_none() {
                self.apply_screens(old);
            }
        } else if !trial {
            self.keep_screens();
        }
    }

    pub fn keep_screens(&mut self) {
        if let Some((_, timer)) = self.trial.take() {
            self.handle.remove(timer);
        }
        if let Err(err) = self.layout.save() {
            warn!("could not save the screen settings: {err}");
        }
        self.tell_screens();
    }

    pub fn undo_screens(&mut self) {
        if let Some((old, timer)) = self.trial.take() {
            self.handle.remove(timer);
            self.apply_screens(old);
        }
    }

    fn apply_screens(&mut self, layout: Layout) {
        self.layout = layout;
        if let Backend::Hardware(_) = self.backend {
            crate::udev::scan(self, None);
        }
        self.arrange_screens();
        self.pull_in();
        self.refit();
    }

    /// All screens that are plugged in, also those that are off.
    pub fn screen_infos(&self) -> Vec<ScreenInfo> {
        let mut screens = match &self.backend {
            Backend::Hardware(hardware) => hardware.screen_infos(),
            _ => self.space.outputs().map(info).collect(),
        };
        for screen in &mut screens {
            screen.scale = self.layout.scale(&screen.name, screen.picture);
            screen.scales = scales(screen.picture);
            screen.turn = self.layout.turns.get(&screen.name).copied().unwrap_or(0);
            if let Some(place) = self.space.outputs().find(|o| o.name() == screen.name).and_then(|o| self.space.output_geometry(o)) {
                screen.place = (place.loc.x, place.loc.y);
                screen.size = (place.size.w, place.size.h);
            }
        }
        screens
    }
}

fn picture_of(output: &Output) -> Picture {
    output.current_mode().map(|m| (m.size.w, m.size.h, m.refresh)).unwrap_or_default()
}

fn info(output: &Output) -> ScreenInfo {
    let mode = picture_of(output);
    let about = output.physical_properties();
    ScreenInfo {
        name: output.name(),
        title: format!("{} {}", about.make, about.model).trim().to_owned(),
        on: true,
        place: (0, 0),
        picture: mode,
        pictures: vec![mode, (1024, 768, 60_000)],
        size: (mode.0, mode.1),
        scale: 1.0,
        scales: Vec::new(),
        turn: 0,
        hdr: false,
    }
}

/// The change under trial: what it replaced, and the timer that takes it back.
pub type Trial = Option<(Layout, RegistrationToken)>;

#[cfg(test)]
mod tests {
    use super::*;

    fn screens() -> [(String, Size<i32, Logical>); 2] {
        [("eDP-1".into(), (1920, 1080).into()), ("HDMI-A-1".into(), (1280, 1024).into())]
    }

    fn placed(edp: (i32, i32), hdmi: (i32, i32)) -> Layout {
        Layout { places: [("eDP-1".into(), edp), ("HDMI-A-1".into(), hdmi)].into(), ..Layout::default() }
    }

    #[test]
    fn screens_without_places_stand_in_a_row() {
        let old: Layout = serde_json::from_str(r#"{"external": "left"}"#).unwrap();
        assert_eq!(old.arrange(&screens()), [(1280, 0).into(), (0, 0).into()]);
        assert_eq!(Layout::default().arrange(&screens()), [(0, 0).into(), (1920, 0).into()]);
    }

    #[test]
    fn places_count_if_the_pointer_can_reach_all() {
        assert_eq!(placed((0, 0), (300, -1024)).arrange(&screens()), [(0, 1024).into(), (300, 0).into()]);
        // Apart, overlapping, and only touching at a corner.
        assert_eq!(placed((0, 0), (2500, 0)).arrange(&screens()), [(0, 0).into(), (1920, 0).into()]);
        assert_eq!(placed((0, 0), (-90, 0)).arrange(&screens()), [(1280, 0).into(), (0, 0).into()]);
        assert_eq!(placed((0, 0), (1920, 1080)).arrange(&screens()), [(0, 0).into(), (1920, 0).into()]);
    }

    #[test]
    fn scales_leave_room() {
        assert_eq!(scales((1920, 1080, 0)), [1.0, 1.25, 1.5, 1.75]);
        assert_eq!(scales((1024, 768, 0)), [1.0]);
        let layout = Layout { scales: [("eDP-1".into(), 1.75)].into(), ..Layout::default() };
        assert_eq!((layout.scale("eDP-1", (1920, 1080, 0)), layout.scale("eDP-1", (1280, 720, 0))), (1.75, 1.0));
        assert_eq!(layout.scale("DP-1", (3840, 2160, 0)), 1.0);
    }

    #[test]
    fn the_main_screen_is_one_that_is_there() {
        let layout = Layout { main: Some("DP-3".into()), ..Layout::default() };
        assert_eq!(layout.main_of(&["HDMI-A-1", "eDP-1"]), Some("eDP-1"));
        assert_eq!(layout.main_of(&["eDP-1", "DP-3"]), Some("DP-3"));
        assert_eq!(layout.main_of(&[]), None);
    }
}
