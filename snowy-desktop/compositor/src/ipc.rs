//! The connection to the taskbar: one JSON object per line over a socket only the user can open.

use std::ffi::OsStr;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{Interest, LoopHandle, Mode, PostAction};
use smithay::output::Output;
use smithay::utils::{Logical, Rectangle};
use tracing::warn;

use crate::clips::ClipInfo;
use crate::glass::Pane;
use crate::capture::Shot;
use crate::layouts::Layouts;
use crate::night::Night;
use crate::screens::{Layout, ScreenInfo};
use crate::state::Snowy;
use crate::windows::{names, Entry, Mode as WindowMode};

#[derive(Clone, PartialEq, Serialize)]
struct WindowInfo {
    id: u32,
    title: String,
    app_id: String,
    active: bool,
    minimized: bool,
    /// The screen that shows most of it.
    output: String,
}

/// Where the user writes, on a screen.
#[derive(Serialize)]
struct Caret {
    output: String,
    x: i32,
    y: i32,
    height: i32,
}

#[derive(Serialize)]
struct WindowSize {
    id: u32,
    width: i32,
    height: i32,
}

/// The windows to choose from while Alt is held after Alt+Tab.
#[derive(Serialize)]
struct Switching {
    windows: Vec<WindowSize>,
    selected: usize,
}

/// Where the shell wants the small picture of a window, on its switcher.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Preview {
    pub id: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl Preview {
    pub fn place(&self) -> Rectangle<i32, Logical> {
        Rectangle::new((self.x, self.y).into(), (self.width.max(1), self.height.max(1)).into())
    }
}

/// What the shell is told.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Event<'a> {
    Windows(&'a [WindowInfo]),
    /// The Super key was tapped.
    Start,
    /// A click on another screen than that of the open panel.
    Elsewhere,
    /// The screens with a maximized window.
    Maximized(&'a [String]),
    /// Alt+Tab, until Alt is let go.
    Switching(Option<Switching>),
    /// The answer to the request by this name.
    Sizes(Vec<WindowSize>),
    /// A brightness key was pressed: percent to add.
    Brightness(i32),
    /// A key for the touchpad was pressed: on, off, or the other of the two.
    Touchpad(Option<bool>),
    /// Every screen that is plugged in, how they are used, and whether that waits to be confirmed.
    Screens { screens: &'a [ScreenInfo], main: Option<String>, layout: &'a Layout, trial: bool },
    /// Night light, and when the sun sets and rises where the clock is.
    Night { night: &'a Night, sun: Option<(u32, u32)> },
    /// Show the number of each screen on it.
    Identify,
    /// A picture of a screen is ready in a file next to the socket: four bytes per pixel, red first. With the places of
    /// the windows in it, from front to back.
    /// The screen in use, and the others if a part is to be cut.
    Captured { #[serde(flatten)] front: &'a Shot, cut: bool, others: &'a [Shot] },
    /// What was copied lately, the latest first. With a shortcut, which page to open and where the text cursor is.
    Clips { open: Option<&'a str>, clips: Vec<ClipInfo>, caret: Option<Caret> },
    /// The languages of the keyboard, and which one is in use.
    Layouts(&'a Layouts),
}

/// What the shell may ask for.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Request {
    /// Show a window, or minimize it if it is the active one.
    Toggle(u32),
    Activate(u32),
    Minimize(u32),
    Close(u32),
    ShowDesktop,
    /// Take a picture of the screen; true to let the user cut it.
    Capture(bool),
    Lock,
    ReloadInput,
    /// Which parts of one of the shell's surfaces have what is behind them blurred.
    Glass { name: String, output: Option<String>, panes: Vec<Pane> },
    Previews(Vec<Preview>),
    /// How large these windows are.
    Sizes(Vec<u32>),
    /// The same as `Previews`, above the taskbar.
    Thumbnails(Vec<Preview>),
    /// Show this window in full and hide the others, until told otherwise.
    Peek(Option<u32>),
    /// Ends Alt+Tab with this window.
    Pick(u32),
    StopSwitching,
    SetScreens { layout: Layout, trial: bool },
    KeepScreens,
    UndoScreens,
    SetNight(Night),
    Identify,
    /// Paste one of what was copied lately.
    UseClip(u32),
    RemoveClip(u32),
    /// Keep one after signing out, or no longer.
    PinClip { id: u32, on: bool },
    ClearClips,
    /// Write this into the active window.
    Type(String),
    UseLayout(usize),
    /// The desktop is drawn.
    Ready,
    /// From the login screen: somebody signed in.
    Leave,
    /// End the session.
    Quit,
}

pub struct Ipc {
    pub path: PathBuf,
    clients: Vec<UnixStream>,
    sent: Vec<WindowInfo>,
    maximized: Vec<String>,
}

impl Ipc {
    pub fn new(handle: &LoopHandle<'static, Snowy>, display: &OsStr) -> Result<Self, Box<dyn std::error::Error>> {
        let dir = std::env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is not set")?;
        let path = PathBuf::from(dir).join(format!("snowy-{}.sock", display.to_string_lossy()));
        // The Wayland display name is ours alone, so a socket by this name is left from a crash.
        std::fs::remove_file(&path).ok();
        let listener = UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;
        handle.insert_source(Generic::new(listener, Interest::READ, Mode::Level), |_, listener, state| {
            match listener.accept() {
                Ok((stream, _)) => {
                    if let Err(err) = state.accept(stream) {
                        warn!("could not talk to the shell: {err}");
                    }
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => {}
                Err(err) => warn!("could not accept the shell: {err}"),
            }
            Ok(PostAction::Continue)
        })?;
        Ok(Self { path, clients: Vec::new(), sent: Vec::new(), maximized: Vec::new() })
    }

    fn send(&mut self, event: &Event) {
        let Ok(mut line) = serde_json::to_vec(event) else { return };
        line.push(b'\n');
        // A shell that does not read, or is gone, is dropped rather than waited for.
        self.clients.retain_mut(|client| client.write_all(&line).is_ok());
    }
}

impl Snowy {
    fn accept(&mut self, stream: UnixStream) -> Result<(), Box<dyn std::error::Error>> {
        stream.set_nonblocking(true)?;
        // A shell that ended meanwhile cannot take it back.
        self.peek = None;
        let mut writer = stream.try_clone()?;
        let mut line = serde_json::to_vec(&Event::Windows(&self.ipc.sent))?;
        line.push(b'\n');
        line.extend(serde_json::to_vec(&Event::Maximized(&self.ipc.maximized))?);
        line.push(b'\n');
        line.extend(self.screens_event());
        line.extend(serde_json::to_vec(&Event::Night { night: &self.night, sun: crate::night::sun() })?);
        line.push(b'\n');
        line.extend(serde_json::to_vec(&Event::Layouts(&self.layouts))?);
        line.push(b'\n');
        writer.write_all(&line)?;
        self.ipc.clients.push(writer);

        let mut pending = Vec::new();
        self.handle.insert_source(Generic::new(stream, Interest::READ, Mode::Level), move |_, stream, state| {
            let mut buffer = [0; 4096];
            loop {
                match (&mut &**stream).read(&mut buffer) {
                    Ok(0) => return Ok(PostAction::Remove),
                    Ok(n) => pending.extend_from_slice(&buffer[..n]),
                    Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                    Err(err) if err.kind() == ErrorKind::Interrupted => {}
                    Err(_) => return Ok(PostAction::Remove),
                }
            }
            while let Some(end) = pending.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = pending.drain(..=end).collect();
                match serde_json::from_slice(&line) {
                    Ok(request) => state.answer(request),
                    Err(err) => warn!("unknown request from the shell: {err}"),
                }
            }
            Ok(PostAction::Continue)
        })?;
        Ok(())
    }

    fn screens_event(&self) -> Vec<u8> {
        let screens = self.screen_infos();
        let main = self.output().map(|o| o.name());
        let event = Event::Screens { screens: &screens, main, layout: &self.layout, trial: self.trial.is_some() };
        let mut line = serde_json::to_vec(&event).unwrap_or_default();
        line.push(b'\n');
        line
    }

    pub fn tell_screens(&mut self) {
        let line = self.screens_event();
        self.ipc.clients.retain_mut(|client| client.write_all(&line).is_ok());
    }

    pub fn tell_night(&mut self) {
        self.ipc.send(&Event::Night { night: &self.night, sun: crate::night::sun() });
    }

    fn answer(&mut self, request: Request) {
        match request {
            Request::Toggle(id) => self.toggle(id),
            Request::Activate(id) => self.activate(id),
            Request::Minimize(id) => self.minimize(id),
            Request::Close(id) => self.close(id),
            Request::ShowDesktop => self.show_desktop(),
            Request::Capture(cut) => self.capture(cut),
            Request::Lock => self.lock_screen(),
            Request::ReloadInput => self.reload_input(),
            Request::Glass { name, output, panes } => self.glass.set(name, output, panes),
            Request::Previews(previews) => {
                self.previews = previews;
                self.redraw();
            }
            Request::Sizes(ids) => {
                let sizes = ids.iter().filter_map(|id| self.size_of(*id)).collect();
                self.ipc.send(&Event::Sizes(sizes));
            }
            Request::Thumbnails(thumbnails) => {
                self.thumbnails_since = (!thumbnails.is_empty()).then(|| self.thumbnails_since.unwrap_or_else(Instant::now));
                self.thumbnails = thumbnails;
                self.redraw();
            }
            Request::Peek(id) => {
                // From one to the next at once, without fading again.
                let since = self.peek.map_or_else(Instant::now, |(_, since)| since);
                self.peek = id.map(|id| (id, since));
                self.redraw();
            }
            Request::Pick(id) => {
                self.end_switching(false);
                self.activate(id);
            }
            Request::StopSwitching => self.end_switching(false),
            Request::SetScreens { layout, trial } => self.set_screens(layout, trial),
            Request::KeepScreens => self.keep_screens(),
            Request::UndoScreens => self.undo_screens(),
            Request::SetNight(night) => self.set_night(night),
            Request::Identify => self.ipc.send(&Event::Identify),
            Request::UseClip(id) => self.use_clip(id),
            Request::RemoveClip(id) => {
                self.clips.remove(id);
                self.tell_clips(None);
            }
            Request::PinClip { id, on } => {
                self.clips.pin(id, on);
                self.tell_clips(None);
            }
            Request::ClearClips => {
                self.clips.clear();
                self.tell_clips(None);
            }
            Request::Type(text) => self.type_text(text),
            Request::UseLayout(index) => self.use_layout(index),
            Request::Ready => self.desktop_ready(),
            Request::Leave => self.leave(),
            Request::Quit => self.signal.stop(),
        }
    }

    pub fn open_start(&mut self) {
        self.ipc.send(&Event::Start);
    }

    fn size_of(&self, id: u32) -> Option<WindowSize> {
        let size = self.entry(id)?.window.geometry().size;
        Some(WindowSize { id, width: size.w, height: size.h })
    }

    pub fn tell_switching(&mut self) {
        let now = self.switching.as_ref().map(|(order, selected)| {
            Switching { windows: order.iter().filter_map(|id| self.size_of(*id)).collect(), selected: *selected }
        });
        // Its tiles need the titles.
        self.publish_windows();
        self.ipc.send(&Event::Switching(now));
    }

    pub fn tell_elsewhere(&mut self) {
        self.ipc.send(&Event::Elsewhere);
    }

    pub fn change_brightness(&mut self, step: i32) {
        self.ipc.send(&Event::Brightness(step));
    }

    pub fn switch_touchpad(&mut self, on: Option<bool>) {
        self.ipc.send(&Event::Touchpad(on));
    }

    pub fn tell_clips(&mut self, open: Option<&str>) {
        let caret = open.and_then(|_| self.caret_on_screen());
        self.ipc.send(&Event::Clips { open, clips: self.clips.infos(), caret });
    }

    fn caret_on_screen(&self) -> Option<Caret> {
        let (surface, caret) = self.carets.caret()?;
        let entry = self.entry(self.active?)?;
        // A menu of the window may have the keyboard, but not a panel.
        entry.window.toplevel().filter(|t| t.wl_surface() == surface)?;
        let at = self.space.element_location(&entry.window)? - entry.window.geometry().loc + caret.loc;
        let output = self.output_at(at.to_f64())?;
        let at = at - self.screen_of(Some(&output)).loc;
        Some(Caret { output: output.name(), x: at.x, y: at.y, height: caret.size.h })
    }

    pub fn tell_layouts(&mut self) {
        self.ipc.send(&Event::Layouts(&self.layouts));
    }

    pub fn tell_captured(&mut self, front: &Shot, cut: bool, others: &[Shot]) {
        self.ipc.send(&Event::Captured { front, cut, others });
    }

    /// Sends the window list if it changed.
    pub fn publish_windows(&mut self) {
        let now: Vec<WindowInfo> = self
            .windows
            .iter()
            .map(|e| {
                let (title, app_id) = names(&e.window);
                // A dialog belongs under its window's icon, whatever it calls itself.
                // The question of a dialog belongs there too. Programs could tie windows in a circle, hence the limit.
                let above = |e: &&Entry| self.entry(self.id_of(&e.window.toplevel()?.parent()?)?);
                let owner = std::iter::successors(Some(e), above).take(8).skip(1).last();
                let owner = owner.map(|o| names(&o.window).1).filter(|id| !id.is_empty());
                WindowInfo {
                    id: e.id,
                    title,
                    app_id: owner.unwrap_or(app_id),
                    active: self.active == Some(e.id),
                    minimized: e.minimized,
                    output: self.output_of(e).map(|o| o.name()).unwrap_or_default(),
                }
            })
            .collect();
        if now != self.ipc.sent {
            self.ipc.send(&Event::Windows(&now));
            self.ipc.sent = now;
        }
        let on = |output: &Output| {
            let mut open = self.windows.iter().filter(|e| !e.minimized && e.mode == WindowMode::Maximized);
            open.any(|e| self.output_of(e).as_ref() == Some(output))
        };
        let maximized: Vec<String> = self.space.outputs().filter(|o| on(o)).map(|o| o.name()).collect();
        if maximized != self.ipc.maximized {
            self.ipc.send(&Event::Maximized(&maximized));
            self.ipc.maximized = maximized;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_look_the_way_the_shell_expects() {
        let window = WindowInfo { id: 3, title: "a".into(), app_id: "b".into(), active: true, minimized: false, output: "c".into() };
        assert_eq!(
            serde_json::to_string(&Event::Windows(&[window])).unwrap(),
            r#"{"windows":[{"id":3,"title":"a","app_id":"b","active":true,"minimized":false,"output":"c"}]}"#
        );
        assert_eq!(serde_json::to_string(&Event::Start).unwrap(), r#""start""#);
        assert_eq!(serde_json::from_str::<Request>(r#"{"toggle":3}"#).unwrap(), Request::Toggle(3));
        let size = WindowSize { id: 3, width: 4, height: 5 };
        assert_eq!(
            serde_json::to_string(&Event::Switching(Some(Switching { windows: vec![size], selected: 0 }))).unwrap(),
            r#"{"switching":{"windows":[{"id":3,"width":4,"height":5}],"selected":0}}"#
        );
        assert_eq!(serde_json::to_string(&Event::Switching(None)).unwrap(), r#"{"switching":null}"#);
        let previews = r#"{"previews":[{"id":3,"x":1,"y":2,"width":4,"height":5}]}"#;
        assert!(matches!(serde_json::from_str(previews), Ok(Request::Previews(p)) if p[0].id == 3));
        assert_eq!(serde_json::from_str::<Request>(r#""stop_switching""#).unwrap(), Request::StopSwitching);
        let glass = r#"{"glass":{"name":"start","output":null,"panes":[{"x":1,"y":2,"width":3,"height":4,"radius":8.0,"acrylic":true}]}}"#;
        assert!(matches!(serde_json::from_str(glass), Ok(Request::Glass { panes, .. }) if panes.len() == 1));
        assert_eq!(serde_json::from_str::<Request>(r#""quit""#).unwrap(), Request::Quit);
        assert_eq!(serde_json::to_string(&Event::Clips { open: Some("emoji"), clips: vec![], caret: None }).unwrap(), r#"{"clips":{"open":"emoji","clips":[],"caret":null}}"#);
        let layouts = Layouts { names: vec!["tr".into()], active: 0 };
        assert_eq!(serde_json::to_string(&Event::Layouts(&layouts)).unwrap(), r#"{"layouts":{"names":["tr"],"active":0}}"#);
        assert_eq!(serde_json::from_str::<Request>(r#"{"pin_clip":{"id":3,"on":true}}"#).unwrap(), Request::PinClip { id: 3, on: true });
        assert_eq!(serde_json::from_str::<Request>(r#"{"type":"a"}"#).unwrap(), Request::Type("a".into()));
        assert_eq!(serde_json::from_str::<Request>(r#"{"use_layout":1}"#).unwrap(), Request::UseLayout(1));
        assert_eq!(serde_json::from_str::<Request>(r#"{"use_clip":3}"#).unwrap(), Request::UseClip(3));
        assert_eq!(serde_json::from_str::<Request>(r#""clear_clips""#).unwrap(), Request::ClearClips);
    }
}
