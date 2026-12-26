//! The connection to the compositor: one JSON object per line.

use std::cell::RefCell;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;

use gtk::glib;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct WindowInfo {
    pub id: u32,
    pub title: String,
    pub app_id: String,
    pub active: bool,
    pub minimized: bool,
    /// The screen that shows most of it. After an update, the compositor may still be one that does not tell.
    #[serde(default)]
    pub output: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct WindowSize {
    pub id: u32,
    pub width: i32,
    pub height: i32,
}

/// The windows by last use while Alt is held after Alt+Tab, and the place of the one that comes next.
#[derive(Debug, Deserialize)]
pub struct Switching {
    pub windows: Vec<WindowSize>,
    pub selected: usize,
}

/// The picture of one screen, and where the windows are in it.
#[derive(Deserialize, Debug)]
pub struct Taken {
    pub output: String,
    pub width: i32,
    pub height: i32,
    #[serde(default)]
    pub windows: Vec<[i32; 4]>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Windows(Vec<WindowInfo>),
    Start,
    /// A click beside an open panel, on another screen.
    Elsewhere,
    /// The screens with a maximized window.
    Maximized(Vec<String>),
    Switching(Option<Switching>),
    /// The answer to the request by this name.
    Sizes(Vec<WindowSize>),
    Brightness(i32),
    /// The screens in the order of their numbers, and which is the main one.
    Screens { screens: Vec<Screen>, main: Option<String> },
    /// Show the number of each screen on it.
    Identify,
    /// A key for the touchpad: on, off, or the other of the two.
    Touchpad(Option<bool>),
    /// With the places of the windows in the picture, from front to back.
    Captured { #[serde(flatten)] front: Taken, cut: bool, #[serde(default)] others: Vec<Taken> },
    /// What was copied lately, the latest first. With a shortcut, which page to open and where the text cursor is.
    Clips { open: Option<String>, clips: Vec<Clip>, caret: Option<Caret> },
    /// Night light: its settings as the compositor keeps them.
    Night { night: serde_json::Value },
    /// The languages of the keyboard, and which one is in use.
    Layouts(Layouts),
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Clip {
    pub id: u32,
    pub text: String,
    /// A file with the picture that was copied.
    pub picture: Option<std::path::PathBuf>,
    /// The addresses of the first few files, and how many there are.
    pub files: Vec<String>,
    pub count: usize,
    pub pinned: bool,
}

/// Where the user writes, on a screen.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Caret {
    pub output: String,
    pub x: i32,
    pub y: i32,
    pub height: i32,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Layouts {
    pub names: Vec<String>,
    pub active: usize,
}

/// Named by its connector.
#[derive(Debug, Deserialize)]
pub struct Screen {
    pub name: String,
}

/// A part of a surface with something blurred behind it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pane {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub radius: f32,
    pub acrylic: bool,
}

/// Where the small picture of a window goes on the switcher.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Preview {
    pub id: u32,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    Toggle(u32),
    Activate(u32),
    Close(u32),
    ShowDesktop,
    Lock,
    /// Read the settings of mouse, touchpad and keyboard again.
    ReloadInput,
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
    /// Paste one of what was copied lately.
    UseClip(u32),
    RemoveClip(u32),
    /// Keep one after signing out, or no longer.
    PinClip { id: u32, on: bool },
    ClearClips,
    /// Write this into the active window.
    Type(String),
    UseLayout(usize),
    SetNight(serde_json::Value),
    /// The desktop is drawn.
    Ready,
    Quit,
}

type Handler = Box<dyn Fn(Event)>;

thread_local! {
    static HANDLER: RefCell<Option<Handler>> = const { RefCell::new(None) };
    static WRITER: RefCell<Option<UnixStream>> = const { RefCell::new(None) };
}

pub fn listen(handler: impl Fn(Event) + 'static) {
    HANDLER.set(Some(Box::new(handler)));
    let Some(path) = std::env::var_os("SNOWY_SOCKET") else {
        eprintln!("SNOWY_SOCKET is not set, so windows are not listed");
        return;
    };
    let (reader, writer) = match UnixStream::connect(&path).and_then(|s| Ok((s.try_clone()?, s))) {
        Ok(pair) => pair,
        Err(err) => return eprintln!("could not reach the compositor: {err}"),
    };
    WRITER.set(Some(writer));
    std::thread::spawn(move || {
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            match serde_json::from_str::<Event>(&line) {
                Ok(event) => glib::MainContext::default().invoke(move || {
                    HANDLER.with_borrow(|handler| {
                        if let Some(handler) = handler {
                            handler(event);
                        }
                    });
                }),
                Err(err) => eprintln!("unknown message from the compositor: {err}"),
            }
        }
    });
}

pub fn send(request: &Request) {
    let Ok(mut line) = serde_json::to_vec(request) else { return };
    line.push(b'\n');
    WRITER.with_borrow_mut(|writer| {
        if let Some(Err(err)) = writer.as_mut().map(|w| w.write_all(&line)) {
            eprintln!("could not reach the compositor: {err}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_match_the_compositor() {
        let line = r#"{"windows":[{"id":3,"title":"a","app_id":"b","active":true,"minimized":false,"output":"c"}]}"#;
        assert!(matches!(serde_json::from_str(line), Ok(Event::Windows(w)) if w[0].id == 3 && w[0].active));
        let old = r#"{"windows":[{"id":3,"title":"a","app_id":"b","active":true,"minimized":false}]}"#;
        assert!(serde_json::from_str::<Event>(old).is_ok());
        assert!(matches!(serde_json::from_str(r#""start""#), Ok(Event::Start)));
        assert_eq!(serde_json::to_string(&Request::Toggle(3)).unwrap(), r#"{"toggle":3}"#);
        let pane = Pane { x: 1, y: 2, width: 3, height: 4, radius: 8.0, acrylic: true };
        assert_eq!(
            serde_json::to_string(&Request::Glass { name: "start".into(), output: None, panes: vec![pane] }).unwrap(),
            r#"{"glass":{"name":"start","output":null,"panes":[{"x":1,"y":2,"width":3,"height":4,"radius":8.0,"acrylic":true}]}}"#
        );
        let line = r#"{"switching":{"windows":[{"id":3,"width":4,"height":5}],"selected":0}}"#;
        assert!(matches!(serde_json::from_str(line), Ok(Event::Switching(Some(s))) if s.windows[0].id == 3));
        assert!(matches!(serde_json::from_str(r#"{"switching":null}"#), Ok(Event::Switching(None))));
        assert_eq!(
            serde_json::to_string(&Request::Previews(vec![Preview { id: 3, x: 1, y: 2, width: 4, height: 5 }])).unwrap(),
            r#"{"previews":[{"id":3,"x":1,"y":2,"width":4,"height":5}]}"#
        );
        assert_eq!(serde_json::to_string(&Request::Sizes(vec![3])).unwrap(), r#"{"sizes":[3]}"#);
        assert!(matches!(serde_json::from_str(r#"{"sizes":[{"id":3,"width":4,"height":5}]}"#), Ok(Event::Sizes(s)) if s[0].id == 3));
        let line = r#"{"clips":{"open":"emoji","clips":[{"id":3,"text":"a","picture":null,"files":[],"count":0,"pinned":true}],"caret":{"output":"b","x":1,"y":2,"height":3}}}"#;
        assert!(matches!(serde_json::from_str(line), Ok(Event::Clips { open: Some(_), clips, caret: Some(_) }) if clips[0].pinned));
        assert!(matches!(serde_json::from_str(r#"{"night":{"night":{"on":true},"sun":[1,2]}}"#), Ok(Event::Night { night }) if night["on"] == true));
        assert!(matches!(serde_json::from_str(r#"{"layouts":{"names":["tr"],"active":0}}"#), Ok(Event::Layouts(l)) if l.names[0] == "tr"));
        assert_eq!(serde_json::to_string(&Request::PinClip { id: 3, on: true }).unwrap(), r#"{"pin_clip":{"id":3,"on":true}}"#);
        assert_eq!(serde_json::to_string(&Request::UseClip(3)).unwrap(), r#"{"use_clip":3}"#);
        assert_eq!(serde_json::to_string(&Request::StopSwitching).unwrap(), r#""stop_switching""#);
        assert_eq!(serde_json::to_string(&Request::ShowDesktop).unwrap(), r#""show_desktop""#);
    }
}
