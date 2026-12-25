//! What was copied lately, for Super + V. It is kept in memory only and forgotten when the session ends,
//! except for what the user pins.

use std::io::{ErrorKind, Read, Write};
use std::os::fd::OwnedFd;
use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use smithay::backend::input::KeyState;
use smithay::input::keyboard::{FilterResult, Keycode, Keysym};
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::{Interest, Mode, PostAction, RegistrationToken};
use smithay::reexports::rustix::fs::{fcntl_getfl, fcntl_setfl, OFlags};
use smithay::utils::{Clock, Monotonic, SERIAL_COUNTER};
use smithay::wayland::selection::data_device::{request_data_device_client_selection, set_data_device_selection};
use tracing::warn;

use crate::state::Snowy;
use crate::windows::names;

const LIMIT: usize = 20;
/// One larger than this is not remembered.
const LARGEST: usize = 32 << 20;
/// The oldest go when all of them together are larger.
const LARGEST_TOTAL: usize = 64 << 20;
/// Letters that the shell gets to show.
const PREVIEW: usize = 400;

const TEXT: [&str; 5] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "TEXT", "STRING"];
const PICTURES: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/bmp"];
const FILES: &str = "text/uri-list";
const GNOME_FILES: &str = "x-special/gnome-copied-files";
const KDE_CUT: &str = "application/x-kde-cutselection";
/// Password managers add it to what nobody should keep.
const SECRET: &str = "x-kde-passwordManagerHint";

/// The same thing in one form, and the names under which programs ask for that form.
#[derive(Debug, PartialEq)]
pub struct Form {
    names: Vec<String>,
    data: Vec<u8>,
}

pub type Forms = Arc<Vec<Form>>;

struct Clip {
    id: u32,
    forms: Forms,
    /// For the shell to show.
    picture: Option<PathBuf>,
    /// Where it is kept for the next session, if it is pinned.
    pin: Option<PathBuf>,
}

/// What the shell is told of one.
#[derive(Debug, PartialEq, Serialize)]
pub struct ClipInfo {
    id: u32,
    text: String,
    picture: Option<PathBuf>,
    /// The first few, and how many there are.
    files: Vec<String>,
    count: usize,
    pinned: bool,
}

struct Reading {
    turn: u32,
    left: usize,
    forms: Vec<Option<Form>>,
    tokens: Vec<RegistrationToken>,
}

pub struct Clips {
    /// The latest first.
    list: Vec<Clip>,
    next_id: u32,
    turn: u32,
    reading: Option<Reading>,
    /// What is on the clipboard now, if it is known.
    current: Option<Forms>,
    /// Beside the socket, where only the user can read it.
    folder: PathBuf,
    pins: PathBuf,
}

/// ~/.local/share/snowy/pinned
pub fn pins() -> PathBuf {
    let home = || PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share");
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(home).join("snowy/pinned")
}

fn read_pin(folder: &Path) -> Result<Vec<Form>, Box<dyn std::error::Error>> {
    let names: Vec<Vec<String>> = serde_json::from_slice(&std::fs::read(folder.join("names.json"))?)?;
    let named = names.into_iter().enumerate().filter(|(_, names)| !names.is_empty());
    named.map(|(index, names)| Ok(Form { names, data: std::fs::read(folder.join(index.to_string()))? })).collect()
}

/// The forms worth keeping of those on offer: the name to ask for and all names to offer it under later. The first
/// tells whether two are the same.
fn wanted(offered: &[String]) -> Vec<(String, Vec<String>)> {
    let has = |name: &str| offered.iter().any(|o| o == name);
    if has(SECRET) {
        return Vec::new();
    }
    let single = |name: &str| (name.to_owned(), vec![name.to_owned()]);
    let mut forms = Vec::new();
    if let Some(name) = TEXT.into_iter().find(|name| has(name)) {
        forms.push((name.to_owned(), TEXT.map(str::to_owned).to_vec()));
    }
    forms.extend(PICTURES.into_iter().find(|name| has(name)).map(single));
    forms.extend([FILES, GNOME_FILES, KDE_CUT].into_iter().filter(|name| has(name)).map(single));
    if !forms.is_empty() && has("text/html") {
        forms.push(single("text/html"));
    }
    forms
}

/// Cut files can be moved only once, so from the list they are copied.
fn uncut(form: &mut Form) {
    if form.names[0] == KDE_CUT {
        form.data = b"0".to_vec();
    } else if form.names[0] == GNOME_FILES && form.data.starts_with(b"cut\n") {
        form.data.splice(..3, *b"copy");
    }
}

fn find<'a>(forms: &'a [Form], names: &[&str]) -> Option<&'a Form> {
    forms.iter().find(|form| names.contains(&form.names[0].as_str()))
}

impl Clip {
    fn info(&self) -> ClipInfo {
        let files = find(&self.forms, &[FILES]).map(|form| String::from_utf8_lossy(&form.data).into_owned()).unwrap_or_default();
        let files: Vec<&str> = files.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')).collect();
        let text = find(&self.forms, &TEXT[..1]).map(|form| {
            // Enough bytes for that many letters of any kind, without looking through a whole book.
            let start = String::from_utf8_lossy(&form.data[..form.data.len().min(PREVIEW * 8)]).into_owned();
            start.trim().chars().filter(|c| *c != '\0').take(PREVIEW).collect()
        });
        ClipInfo {
            id: self.id,
            text: text.unwrap_or_default(),
            picture: self.picture.clone(),
            count: files.len(),
            pinned: self.pin.is_some(),
            files: files.into_iter().take(3).map(|uri| uri.chars().take(1000).collect()).collect(),
        }
    }

    fn size(&self) -> usize {
        self.forms.iter().map(|form| form.data.len()).sum()
    }

    fn forget(self) {
        if let Some(picture) = self.picture {
            std::fs::remove_file(picture).ok();
        }
        if let Some(pin) = self.pin {
            std::fs::remove_dir_all(pin).ok();
        }
    }

    /// Writes it down for the next session.
    fn keep(&mut self, pins: &Path) -> std::io::Result<()> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros();
        let (new, folder) = (pins.join("new"), pins.join(format!("{stamp:020}")));
        std::fs::remove_dir_all(&new).ok();
        DirBuilder::new().recursive(true).mode(0o700).create(&new)?;
        let names: Vec<&Vec<String>> = self.forms.iter().map(|form| &form.names).collect();
        std::fs::write(new.join("names.json"), serde_json::to_vec(&names)?)?;
        for (index, form) in self.forms.iter().enumerate() {
            std::fs::write(new.join(index.to_string()), &form.data)?;
        }
        // Complete or not there at all.
        std::fs::rename(new, &folder)?;
        self.pin = Some(folder);
        Ok(())
    }
}

impl Clips {
    pub fn new(folder: PathBuf, pins: PathBuf) -> Self {
        // Left from a crash.
        std::fs::remove_dir_all(&folder).ok();
        let mut clips = Self { list: Vec::new(), next_id: 1, turn: 0, reading: None, current: None, folder, pins };
        let mut kept: Vec<PathBuf> = std::fs::read_dir(&clips.pins).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
        // By name, which is the time.
        kept.sort();
        for folder in kept.into_iter().filter(|f| f.file_name().is_some_and(|name| name != "new")) {
            match read_pin(&folder) {
                Ok(forms) if !forms.is_empty() => clips.insert(forms, Some(folder)),
                Ok(_) => {}
                Err(err) => warn!("could not read the pinned {}: {err}", folder.display()),
            }
        }
        clips
    }

    pub fn infos(&self) -> Vec<ClipInfo> {
        self.list.iter().map(Clip::info).collect()
    }

    fn add(&mut self, forms: Vec<Form>) {
        let blank = |form: &Form| form.data.iter().all(u8::is_ascii_whitespace);
        if forms.first().is_none_or(blank) {
            return;
        }
        if let Some(index) = self.list.iter().position(|clip| clip.forms[0] == forms[0]) {
            let old = self.list.remove(index);
            if old.pin.is_some() {
                self.current = Some(old.forms.clone());
                return self.list.insert(0, old);
            }
            old.forget();
        }
        self.insert(forms, None);
        self.current = self.list.first().map(|clip| clip.forms.clone());
        let loose = |list: &[Clip]| list.iter().filter(|clip| clip.pin.is_none()).map(Clip::size).collect::<Vec<_>>();
        loop {
            let sizes = loose(&self.list);
            if sizes.len() <= LIMIT && (sizes.len() < 2 || sizes.iter().sum::<usize>() <= LARGEST_TOTAL) {
                break;
            }
            let Some(last) = self.list.iter().rposition(|clip| clip.pin.is_none()) else { break };
            self.list.remove(last).forget();
        }
    }

    fn insert(&mut self, forms: Vec<Form>, pin: Option<PathBuf>) {
        let id = self.next_id;
        self.next_id += 1;
        // Of a cell in a spreadsheet the text says more than its picture.
        let picture = find(&forms, &PICTURES).filter(|_| find(&forms, &TEXT[..1]).is_none()).and_then(|form| {
            let path = self.folder.join(id.to_string());
            match std::fs::create_dir_all(&self.folder).and_then(|()| std::fs::write(&path, &form.data)) {
                Ok(()) => Some(path),
                Err(err) => {
                    warn!("a copied picture will not be shown: {err}");
                    None
                }
            }
        });
        self.list.insert(0, Clip { id, forms: Arc::new(forms), picture, pin });
    }

    pub fn pin(&mut self, id: u32, on: bool) {
        let Some(clip) = self.list.iter_mut().find(|clip| clip.id == id) else { return };
        if !on {
            if let Some(folder) = clip.pin.take() {
                std::fs::remove_dir_all(folder).ok();
            }
        } else if clip.pin.is_none() {
            if let Err(err) = clip.keep(&self.pins) {
                warn!("could not pin what was copied: {err}");
            }
        }
    }

    pub fn remove(&mut self, id: u32) {
        if let Some(index) = self.list.iter().position(|clip| clip.id == id) {
            self.list.remove(index).forget();
        }
    }

    /// Forgets everything that is not pinned.
    pub fn clear(&mut self) {
        let (pinned, loose) = self.list.drain(..).partition(|clip| clip.pin.is_some());
        self.list = pinned;
        loose.into_iter().for_each(Clip::forget);
    }

    /// Leaves nothing behind but the pinned ones.
    pub fn end(&mut self) {
        self.list.clear();
        std::fs::remove_dir_all(&self.folder).ok();
    }
}

impl Snowy {
    /// A program offers something new to paste.
    pub fn copied(&mut self, offered: Vec<String>) {
        self.clips.turn += 1;
        self.clips.current = None;
        if let Some(old) = self.clips.reading.take() {
            old.tokens.into_iter().for_each(|token| self.handle.remove(token));
        }
        let (turn, forms) = (self.clips.turn, wanted(&offered));
        if !forms.is_empty() {
            // It can be read only after the current event.
            self.handle.insert_idle(move |state| state.read_copied(turn, forms));
        }
    }

    fn read_copied(&mut self, turn: u32, forms: Vec<(String, Vec<String>)>) {
        if turn != self.clips.turn {
            return;
        }
        let mut reading = Reading { turn, left: 0, forms: Vec::new(), tokens: Vec::new() };
        for (name, names) in forms {
            match self.read_form(turn, reading.forms.len(), name, names) {
                Ok(token) => {
                    reading.tokens.push(token);
                    reading.forms.push(None);
                    reading.left += 1;
                }
                Err(err) => warn!("could not read what was copied: {err}"),
            }
        }
        self.clips.reading = Some(reading);
    }

    fn read_form(&mut self, turn: u32, index: usize, name: String, names: Vec<String>) -> Result<RegistrationToken, Box<dyn std::error::Error>> {
        let (reader, writer) = std::io::pipe()?;
        fcntl_setfl(&reader, OFlags::NONBLOCK)?;
        request_data_device_client_selection(&self.seat, name, OwnedFd::from(writer))?;
        let (mut names, mut data) = (Some(names), Vec::new());
        let token = self.handle.insert_source(Generic::new(reader, Interest::READ, Mode::Level), move |_, reader, state| {
            let mut buffer = [0; 65536];
            // Not all of a large picture at once, which would hold up everything else.
            for _ in 0..16 {
                match (&mut &**reader).read(&mut buffer) {
                    Ok(0) => {
                        let form = names.take().map(|names| Form { names, data: std::mem::take(&mut data) });
                        state.read_done(turn, index, form);
                        return Ok(PostAction::Remove);
                    }
                    Ok(count) => data.extend_from_slice(&buffer[..count]),
                    Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                    Err(err) if err.kind() == ErrorKind::Interrupted => {}
                    Err(_) => data = vec![0; LARGEST + 1],
                }
                if data.len() > LARGEST {
                    state.read_done(turn, index, None);
                    return Ok(PostAction::Remove);
                }
            }
            Ok(PostAction::Continue)
        })?;
        Ok(token)
    }

    fn read_done(&mut self, turn: u32, index: usize, form: Option<Form>) {
        let Some(reading) = self.clips.reading.as_mut().filter(|r| r.turn == turn) else { return };
        reading.forms[index] = form.filter(|form| !form.data.is_empty());
        reading.left -= 1;
        if reading.left > 0 {
            return;
        }
        let forms = self.clips.reading.take().map(|r| r.forms).unwrap_or_default();
        let mut forms: Vec<Form> = forms.into_iter().flatten().collect();
        forms.iter_mut().for_each(uncut);
        // Formatting alone cannot be shown.
        if forms.iter().any(|form| form.names[0] != "text/html") {
            self.clips.add(forms);
        }
    }

    /// Puts one from the list on the clipboard again and pastes it into the active window.
    pub fn use_clip(&mut self, id: u32) {
        let Some(index) = self.clips.list.iter().position(|clip| clip.id == id) else { return };
        let clip = self.clips.list.remove(index);
        let forms = clip.forms.clone();
        self.clips.list.insert(0, clip);
        self.clips.current = Some(forms.clone());
        self.offer(forms);
        self.when_back(|state, _| {
            state.press_paste();
            true
        });
    }

    fn offer(&mut self, forms: Forms) {
        let offered = forms.iter().flat_map(|form| form.names.clone()).collect();
        set_data_device_selection(&self.display, &self.seat, offered, forms);
    }

    /// Writes something into the active window: straight into its text field, or over the clipboard where a program
    /// does not take it that way.
    pub fn type_text(&mut self, text: String) {
        self.when_back(move |state, tries| {
            if state.carets.write(&text) {
                return true;
            }
            // The program needs a moment to say that it has a text field.
            if tries < 6 {
                return false;
            }
            let before = state.clips.current.clone();
            let turn = state.clips.turn;
            state.offer(Arc::new(vec![Form { names: TEXT.map(str::to_owned).to_vec(), data: text.clone().into_bytes() }]));
            state.press_paste();
            let back = Timer::from_duration(Duration::from_millis(700));
            let waiting = state.handle.insert_source(back, move |_, _, state| {
                // Unless something else was copied since.
                if let Some(forms) = before.clone().filter(|_| state.clips.turn == turn) {
                    state.offer(forms);
                }
                TimeoutAction::Drop
            });
            if let Err(err) = waiting {
                warn!("the clipboard keeps what was typed: {err}");
            }
            true
        });
    }

    /// Runs something once the panel is closed and the active window has the keyboard again, until it returns true. It
    /// is told how often that was the case before.
    fn when_back(&mut self, mut action: impl FnMut(&mut Self, u32) -> bool + 'static) {
        let (mut tries, mut ready) = (0, 0);
        let step = Duration::from_millis(40);
        let waiting = self.handle.insert_source(Timer::from_duration(step), move |_, _, state| {
            tries += 1;
            if state.window_has_keyboard() {
                if action(state, ready) {
                    return TimeoutAction::Drop;
                }
                ready += 1;
            }
            if tries == 40 { TimeoutAction::Drop } else { TimeoutAction::ToDuration(step) }
        });
        if let Err(err) = waiting {
            warn!("could not paste: {err}");
        }
    }

    fn window_has_keyboard(&self) -> bool {
        let Some(keyboard) = self.seat.get_keyboard() else { return false };
        let surface = self.active.and_then(|id| self.entry(id)).and_then(|e| Some(e.window.toplevel()?.wl_surface().clone()));
        let mods = keyboard.modifier_state();
        surface.is_some() && keyboard.current_focus() == surface && !keyboard.is_grabbed() && !(mods.ctrl || mods.alt || mods.shift || mods.logo)
    }

    /// Presses Ctrl + V for the user.
    fn press_paste(&mut self) {
        let Some(keyboard) = self.seat.get_keyboard() else { return };
        let Some(entry) = self.active.and_then(|id| self.entry(id)) else { return };
        let app = names(&entry.window).1;
        let v = keyboard.with_xkb_state(self, |context| {
            let xkb = context.xkb().lock().unwrap();
            let layout = xkb.active_layout();
            (9..=255).map(Keycode::new).find(|code| xkb.raw_syms_for_key_in_layout(*code, layout).contains(&Keysym::v))
        });
        // Where the key is on most keyboards, for a layout without the letter.
        let v = v.unwrap_or(Keycode::new(55));
        let mut keys = vec![Keycode::new(37)];
        if pastes_with_shift(&app) {
            keys.push(Keycode::new(50));
        }
        keys.push(v);
        let time = Clock::<Monotonic>::new().now().as_millis();
        let down = keys.iter().map(|key| (*key, KeyState::Pressed));
        let up = keys.iter().rev().map(|key| (*key, KeyState::Released));
        for (key, pressed) in down.chain(up) {
            keyboard.input::<(), _>(self, key, pressed, SERIAL_COUNTER.next_serial(), time, |_, _, _| FilterResult::Forward);
        }
    }
}

/// In terminals Ctrl + V means something else.
fn pastes_with_shift(app: &str) -> bool {
    let app = app.to_ascii_lowercase();
    ["terminal", "konsole", "ptyxis", "kitty", "alacritty", "foot", "ghostty", "wezterm", "yakuake", "console", "tilix"]
        .iter()
        .any(|name| app.split(['.', '-', '_']).any(|part| part.ends_with(name)))
}

/// Hands one of the forms to a program that pastes.
pub fn give(forms: &Forms, name: &str, to: OwnedFd) {
    let (forms, name) = (forms.clone(), name.to_owned());
    // The program reads when it wants to.
    std::thread::spawn(move || {
        let Some(form) = forms.iter().find(|form| form.names.contains(&name)) else { return };
        if let Ok(flags) = fcntl_getfl(&to) {
            fcntl_setfl(&to, flags - OFlags::NONBLOCK).ok();
        }
        // An error means that it changed its mind.
        std::fs::File::from(to).write_all(&form.data).ok();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(names: &[&str]) -> Vec<String> {
        wanted(&names.iter().map(|n| n.to_string()).collect::<Vec<_>>()).into_iter().map(|(name, _)| name).collect()
    }

    fn form(name: &str, data: &[u8]) -> Form {
        let names = if TEXT.contains(&name) { TEXT.map(str::to_owned).to_vec() } else { vec![name.to_owned()] };
        Form { names, data: data.to_vec() }
    }

    fn clips(name: &str) -> Clips {
        let folder = std::env::temp_dir().join(format!("snowy-clips-{}-{name}", std::process::id()));
        Clips::new(folder.clone(), folder.with_extension("pins"))
    }

    #[test]
    fn passwords_are_not_kept() {
        assert_eq!(offer(&["text/plain", "text/html", "chromium/x"]), ["text/plain", "text/html"]);
        assert_eq!(offer(&["text/html", "image/bmp", "image/png"]), ["image/png", "text/html"]);
        assert!(offer(&["text/plain", SECRET]).is_empty());
        assert!(offer(&["text/html"]).is_empty());
    }

    #[test]
    fn the_last_twenty_stay_without_repeats() {
        let mut clips = clips("twenty");
        for number in 0..25 {
            clips.add(vec![form("text/plain", format!("n{number}").as_bytes())]);
        }
        clips.add(vec![form("text/plain", b"n10"), form("text/html", b"<b>n10</b>")]);
        clips.add(vec![form("text/plain", b" \n")]);
        let texts: Vec<String> = clips.infos().into_iter().map(|info| info.text).collect();
        assert_eq!(texts.len(), LIMIT);
        assert_eq!(texts[..2], ["n10", "n24"]);
        assert_eq!(texts.iter().filter(|text| *text == "n10").count(), 1);
    }

    #[test]
    fn pictures_leave_with_their_clip() {
        let mut clips = clips("pictures");
        clips.add(vec![form("image/png", b"png")]);
        let info = clips.infos().remove(0);
        let path = info.picture.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"png");
        clips.remove(info.id);
        assert!(!path.exists());
        clips.end();
        assert!(!clips.folder.exists());
    }

    #[test]
    fn pinned_ones_come_back() {
        let mut first = clips("pins");
        for number in 0..3 {
            first.add(vec![form("text/plain", format!("n{number}").as_bytes()), form("text/html", b"<b>")]);
        }
        first.pin(1, true);
        first.pin(2, true);
        first.pin(2, false);
        for number in 3..30 {
            first.add(vec![form("text/plain", format!("n{number}").as_bytes())]);
        }
        assert_eq!(first.infos().len(), LIMIT + 1);
        first.clear();
        // Copying it again does not undo the pin.
        first.add(vec![form("text/plain", b"n0")]);
        first.end();
        let mut second = clips("pins");
        let infos = second.infos();
        assert_eq!((infos.len(), infos[0].text.as_str(), infos[0].pinned), (1, "n0", true));
        assert_eq!(second.list[0].forms.len(), 2);
        second.remove(infos[0].id);
        assert!(clips("pins").infos().is_empty());
        std::fs::remove_dir_all(&second.pins).unwrap();
    }

    #[test]
    fn cut_files_are_copied_later() {
        let mut gnome = form(GNOME_FILES, b"cut\nfile:///a");
        uncut(&mut gnome);
        assert_eq!(gnome.data, b"copy\nfile:///a");
        let mut clips = clips("files");
        clips.add(vec![form(FILES, b"file:///a\r\nfile:///b\r\n"), gnome]);
        let info = clips.infos().remove(0);
        assert_eq!((info.count, info.files), (2, vec!["file:///a".to_owned(), "file:///b".to_owned()]));
    }

    #[test]
    fn terminals_need_shift() {
        for app in ["org.snowytr.SnowyTerminal", "org.kde.konsole", "Alacritty", "gnome-terminal-server"] {
            assert!(pastes_with_shift(app), "{app}");
        }
        assert!(!pastes_with_shift("google-chrome"));
        assert!(!pastes_with_shift("org.kde.kate"));
    }
}
