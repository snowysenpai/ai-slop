//! Night light: warmer colors in the evening, by way of the color tables of the graphics cards. Kept in
//! ~/.config/snowy/night.json. The same tables carry the calibration from a color profile.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use tracing::warn;

use crate::state::{Backend, Snowy};

/// How often the clock is looked at, and how the colors change: slowly enough not to startle.
const CHECK: Duration = Duration::from_secs(20);
const STEP: Duration = Duration::from_millis(60);
const PART: f64 = 0.05;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Schedule {
    #[default]
    Off,
    /// From sunset to sunrise.
    Sun,
    Hours,
}

/// Minutes since midnight for the hours.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Night {
    pub on: bool,
    /// From 0 to 100.
    pub strength: u32,
    pub schedule: Schedule,
    pub from: u32,
    pub to: u32,
}

impl Default for Night {
    fn default() -> Self {
        Self { on: false, strength: 48, schedule: Schedule::Off, from: 21 * 60, to: 7 * 60 }
    }
}

/// Where the colors are now, on their way to the wish.
#[derive(Default)]
pub struct Light {
    /// From 0, plain, to 1.
    level: f64,
    fading: bool,
    /// What the clock wanted when it was last looked at.
    due: Option<bool>,
}

impl Night {
    pub fn load() -> Self {
        let value = crate::state::config("night.json");
        if value.is_null() {
            return Self::default();
        }
        serde_json::from_value(value).unwrap_or_else(|err| {
            warn!("night.json is damaged, using the defaults: {err}");
            Self::default()
        })
    }

    fn save(&self) -> std::io::Result<()> {
        let dir = crate::state::config_dir().ok_or(std::io::ErrorKind::NotFound)?;
        std::fs::create_dir_all(&dir)?;
        let new = dir.join("night.json.new");
        std::fs::write(&new, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(new, dir.join("night.json"))
    }

    /// Whether the clock wants it now; nothing without a schedule.
    fn due(&self, minute: u32, sun: Option<(u32, u32)>) -> Option<bool> {
        let (from, to) = match self.schedule {
            Schedule::Off => return None,
            Schedule::Hours => (self.from, self.to),
            // Without a place, or far north in summer.
            Schedule::Sun => sun.unwrap_or((20 * 60, 7 * 60)),
        };
        Some(if from <= to { (from..to).contains(&minute) } else { minute >= from || minute < to })
    }

    /// How much is left of red, green and blue.
    fn white(&self, level: f64) -> [f64; 3] {
        let warm = 6500.0 - f64::from(self.strength.min(100)) * 46.0;
        // Even steps to the eye are even in the inverse of the temperature.
        let kelvin = 1.0 / (1.0 / 6500.0 + (1.0 / warm - 1.0 / 6500.0) * level.clamp(0.0, 1.0));
        let (plain, warm) = (black_body(6500.0), black_body(kelvin));
        [0, 1, 2].map(|i| (warm[i] / plain[i]).min(1.0))
    }
}

/// The color of something this hot, after Tanner Helland's fit to the measured values.
fn black_body(kelvin: f64) -> [f64; 3] {
    let t = kelvin / 100.0;
    let green = if t <= 66.0 { 99.470_802_586_1 * t.ln() - 161.119_568_166_1 } else { 288.122_169_528_3 * (t - 60.0).powf(-0.075_514_849_2) };
    let blue = if t >= 66.0 { 255.0 } else if t <= 19.0 { 0.0 } else { 138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7 };
    let red = if t <= 66.0 { 255.0 } else { 329.698_727_446 * (t - 60.0).powf(-0.133_204_759_2) };
    [red, green, blue].map(|v| (v / 255.0).clamp(0.0, 1.0))
}

/// For each color, what the graphics card sends for values from 0 to 1.
pub type Curves = [Vec<f64>; 3];

/// The calibration in a color profile, if it has one.
pub fn calibration(path: &Path) -> Option<Curves> {
    read_calibration(&std::fs::read(path).ok()?)
}

fn read_calibration(icc: &[u8]) -> Option<Curves> {
    let long = |at: usize| Some(u32::from_be_bytes(icc.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize);
    let short = |at: usize| Some(usize::from(u16::from_be_bytes(icc.get(at..at.checked_add(2)?)?.try_into().ok()?)));
    if icc.get(36..40)? != b"acsp" {
        return None;
    }
    let entry = (0..long(128)?.min(200)).map(|i| 132 + i * 12).find(|at| icc.get(*at..*at + 4) == Some(b"vcgt"))?;
    let at = long(entry + 4)?;
    if long(at.checked_add(8)?)? == 1 {
        // Gamma, darkest and brightest value for each color.
        let fixed = |index: usize| Some(long(at + 12 + index * 4)? as u32 as i32 as f64 / 65536.0);
        let curve = |c: usize| {
            let (gamma, min, max) = (fixed(c * 3)?, fixed(c * 3 + 1)?, fixed(c * 3 + 2)?);
            Some((0..256).map(|i| (min + (max - min) * (f64::from(i) / 255.0).powf(gamma)).clamp(0.0, 1.0)).collect())
        };
        return Some([curve(0)?, curve(1)?, curve(2)?]);
    }
    let (channels, count, bytes) = (short(at + 12)?, short(at + 14)?, short(at + 16)?);
    if !matches!(channels, 1 | 3) || count < 2 || !matches!(bytes, 1 | 2) {
        return None;
    }
    let curve = |c: usize| {
        let start = at + 18 + c.min(channels - 1) * count * bytes;
        (0..count).map(|i| if bytes == 2 { Some(short(start + i * 2)? as f64 / 65535.0) } else { Some(f64::from(*icc.get(start + i)?) / 255.0) }).collect::<Option<Vec<f64>>>()
    };
    Some([curve(0)?, curve(1)?, curve(2)?])
}

/// The tables for a card that wants this many values.
pub fn tables(length: usize, white: [f64; 3], curves: Option<&Curves>) -> [Vec<u16>; 3] {
    let last = length.max(2) - 1;
    [0, 1, 2].map(|c| {
        let value = |i: usize| {
            let at = i as f64 / last as f64 * white[c];
            let shown = curves.map_or(at, |curves| {
                let curve = &curves[c];
                let place = at * (curve.len() - 1) as f64;
                let low = place.floor() as usize;
                let high = (low + 1).min(curve.len() - 1);
                curve[low] + (curve[high] - curve[low]) * place.fract()
            });
            (shown.clamp(0.0, 1.0) * 65535.0).round() as u16
        };
        (0..length).map(value).collect()
    })
}

/// Minutes since midnight, the day of the year, and how many minutes the clock is ahead of the world's.
fn clock() -> (u32, u32, i32) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as libc::time_t;
    // SAFETY: localtime_r fills the structure it is given, which is plain data.
    let time = unsafe {
        let mut time: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut time).is_null() {
            return (12 * 60, 0, 0);
        }
        time
    };
    ((time.tm_hour * 60 + time.tm_min) as u32, time.tm_yday as u32, (time.tm_gmtoff / 60) as i32)
}

/// Sunset and sunrise in minutes since midnight, for the city of the time zone. Nothing leaves the computer for it.
pub fn sun() -> Option<(u32, u32)> {
    let link = std::fs::read_link("/etc/localtime").ok()?;
    let zone = link.to_str()?.split_once("zoneinfo/")?.1.to_owned();
    let (lat, lon) = ["zone.tab", "zone1970.tab"].iter().find_map(|name| {
        place_of(&std::fs::read_to_string(Path::new("/usr/share/zoneinfo").join(name)).ok()?, &zone)
    })?;
    let (_, day, ahead) = clock();
    sun_at(lat, lon, day, ahead)
}

/// "TR	+4101+02858	Europe/Istanbul"
fn place_of(table: &str, zone: &str) -> Option<(f64, f64)> {
    let line = table.lines().filter(|l| !l.starts_with('#')).find(|l| l.split('\t').nth(2) == Some(zone))?;
    let place = line.split('\t').nth(1)?;
    let middle = place.get(1..)?.find(['+', '-'])? + 1;
    let degrees = |text: &str, whole: usize| {
        let (sign, digits) = (if text.starts_with('-') { -1.0 } else { 1.0 }, text.get(1..)?);
        let part = |from: usize| digits.get(from..from + 2).map_or(Some(0.0), |p| p.parse::<f64>().ok());
        Some(sign * (digits.get(..whole)?.parse::<f64>().ok()? + part(whole)? / 60.0 + part(whole + 2)? / 3600.0))
    };
    Some((degrees(&place[..middle], 2)?, degrees(&place[middle..], 3)?))
}

/// After the usual approximation of the American weather service; right within a few minutes.
fn sun_at(lat: f64, lon: f64, day: u32, ahead: i32) -> Option<(u32, u32)> {
    let year = std::f64::consts::TAU / 365.0 * (f64::from(day) + 0.5);
    let equation = 229.18 * (0.000_075 + 0.001_868 * year.cos() - 0.032_077 * year.sin() - 0.014_615 * (2.0 * year).cos() - 0.040_849 * (2.0 * year).sin());
    let declination = 0.006_918 - 0.399_912 * year.cos() + 0.070_257 * year.sin() - 0.006_758 * (2.0 * year).cos() + 0.000_907 * (2.0 * year).sin()
        - 0.002_697 * (3.0 * year).cos() + 0.001_48 * (3.0 * year).sin();
    let lat = lat.to_radians();
    let angle = 90.833_f64.to_radians().cos() / (lat.cos() * declination.cos()) - lat.tan() * declination.tan();
    if !(-1.0..=1.0).contains(&angle) {
        return None;
    }
    let half = angle.acos().to_degrees() * 4.0;
    let noon = 720.0 - 4.0 * lon - equation + f64::from(ahead);
    let minute = |m: f64| m.rem_euclid(1440.0) as u32;
    Some((minute(noon + half), minute(noon - half)))
}

impl Snowy {
    pub fn start_night(&mut self) {
        // After signing in the clock decides, not how it was left.
        let timer = self.handle.insert_source(Timer::immediate(), |_, _, state| {
            state.look_at_clock();
            TimeoutAction::ToDuration(CHECK)
        });
        if let Err(err) = timer {
            warn!("night light does not follow the clock: {err}");
        }
    }

    fn look_at_clock(&mut self) {
        let due = self.night.due(clock().0, if self.night.schedule == Schedule::Sun { sun() } else { None });
        // In between, what the user switched stays.
        if due != self.light.due {
            self.light.due = due;
            if let Some(on) = due.filter(|on| *on != self.night.on) {
                self.night.on = on;
                self.tell_night();
            }
        }
        self.fade_light();
    }

    pub fn set_night(&mut self, night: Night) {
        let follow = (night.schedule, night.from, night.to) != (self.night.schedule, self.night.from, self.night.to);
        let strength = night.strength != self.night.strength;
        self.night = Night { strength: night.strength.min(100), from: night.from % 1440, to: night.to % 1440, ..night };
        if follow {
            self.light.due = None;
            self.look_at_clock();
        }
        if let Err(err) = self.night.save() {
            warn!("could not save the night light settings: {err}");
        }
        if strength {
            self.apply_colors();
        }
        self.fade_light();
        self.tell_night();
    }

    fn fade_light(&mut self) {
        let goal = |state: &Self| if state.night.on { 1.0 } else { 0.0 };
        if self.light.fading || self.light.level == goal(self) {
            return;
        }
        let timer = self.handle.insert_source(Timer::immediate(), move |_, _, state| {
            let goal = goal(state);
            let level = state.light.level;
            state.light.level = if level < goal { (level + PART).min(goal) } else { (level - PART).max(goal) };
            state.apply_colors();
            state.light.fading = state.light.level != goal;
            if state.light.fading { TimeoutAction::ToDuration(STEP) } else { TimeoutAction::Drop }
        });
        match timer {
            Ok(_) => self.light.fading = true,
            Err(err) => warn!("could not change the colors: {err}"),
        }
    }

    /// Hands the colors to the graphics cards; also needed after another desktop was in front.
    pub fn apply_colors(&mut self) {
        let white = self.night.white(self.light.level);
        if let Backend::Hardware(hardware) = &mut self.backend {
            hardware.set_colors(white, &self.layout.profiles);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hours_may_go_past_midnight() {
        let night = Night { schedule: Schedule::Hours, ..Night::default() };
        assert_eq!([20 * 60, 21 * 60, 0, 6 * 60 + 59, 7 * 60].map(|m| night.due(m, None).unwrap()), [false, true, true, true, false]);
        let day = Night { from: 60, to: 120, ..night };
        assert_eq!([59, 60, 119, 120].map(|m| day.due(m, None).unwrap()), [false, true, true, false]);
        assert_eq!(Night::default().due(0, None), None);
    }

    #[test]
    fn warmer_means_less_blue() {
        let night = Night::default();
        assert!(night.white(0.0).iter().all(|v| (v - 1.0).abs() < 1e-9));
        let [red, green, blue] = night.white(1.0);
        assert!(red == 1.0 && green < 0.9 && blue < green && blue > 0.2, "{green} {blue}");
        let strongest = Night { strength: 100, ..night }.white(1.0);
        assert!(strongest[2] < blue && strongest.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn the_sun_over_istanbul() {
        let place = place_of("#c\nTR\t+4101+02858\tEurope/Istanbul\n", "Europe/Istanbul").unwrap();
        assert!((place.0 - 41.0167).abs() < 0.001 && (place.1 - 28.9667).abs() < 0.001);
        assert!((place_of("US\t+404251-0740023\tAmerica/New_York", "America/New_York").unwrap().1 + 74.0064).abs() < 0.001);
        // 24 December: 17:41 and 8:26. 21 June: 20:39 and 5:32.
        let near = |a: (u32, u32), b: (u32, u32)| a.0.abs_diff(b.0) < 6 && a.1.abs_diff(b.1) < 6;
        assert!(near(sun_at(place.0, place.1, 357, 180).unwrap(), (17 * 60 + 41, 8 * 60 + 26)), "{:?}", sun_at(place.0, place.1, 357, 180));
        assert!(near(sun_at(place.0, place.1, 171, 180).unwrap(), (20 * 60 + 39, 5 * 60 + 32)));
        assert_eq!(sun_at(78.0, 15.0, 171, 120), None);
    }

    #[test]
    fn tables_reach_from_dark_to_bright() {
        let [red, _, blue] = tables(256, [1.0, 0.8, 0.5], None);
        assert_eq!((red[0], red[255], blue[255]), (0, 65535, 32768));
        let halved: Curves = std::array::from_fn(|_| vec![0.0, 0.25, 0.5]);
        assert_eq!(tables(1024, [1.0; 3], Some(&halved))[1][1023], 32768);
    }

    #[test]
    fn calibration_of_a_profile() {
        let mut icc = vec![0_u8; 132];
        icc[36..40].copy_from_slice(b"acsp");
        icc[131] = 1;
        icc.extend(b"vcgt");
        icc.extend(144_u32.to_be_bytes());
        icc.extend(30_u32.to_be_bytes());
        icc.extend(b"vcgt\0\0\0\0\0\0\0\0");
        for value in [3_u16, 2, 2, 0, 65535, 0, 32768, 0, 65535] {
            icc.extend(value.to_be_bytes());
        }
        let curves = read_calibration(&icc).unwrap();
        assert_eq!(curves[0], [0.0, 1.0]);
        assert!((curves[1][1] - 0.5).abs() < 0.001);
        // Cut off in the middle, and none at all.
        assert!(read_calibration(&icc[..icc.len() - 3]).is_none());
        assert!(read_calibration(&icc[..100]).is_none());
        assert!(read_calibration(b"").is_none());
    }
}
