//! What polkit sees: the object that it asks for permission, and the registration that tells it to.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib};

const POLKIT: &str = "org.freedesktop.PolicyKit1";
const PATH: &str = "/org/snowytr/Consent";
const INTERFACE: &str = r#"<node><interface name="org.freedesktop.PolicyKit1.AuthenticationAgent">
  <method name="BeginAuthentication">
    <arg type="s" name="action_id" direction="in"/><arg type="s" name="message" direction="in"/>
    <arg type="s" name="icon_name" direction="in"/><arg type="a{ss}" name="details" direction="in"/>
    <arg type="s" name="cookie" direction="in"/><arg type="a(sa{sv})" name="identities" direction="in"/>
  </method>
  <method name="CancelAuthentication"><arg type="s" name="cookie" direction="in"/></method>
</interface></node>"#;

/// Something a program wants to do, waiting for an answer.
pub struct Request {
    pub action: String,
    pub message: String,
    pub details: HashMap<String, String>,
    pub cookie: String,
    /// The users whose password polkit accepts.
    pub users: Vec<u32>,
    /// Nobody hears the answer to a made-up question.
    answer: Option<gio::DBusMethodInvocation>,
}

impl Request {
    /// Whether the permission was given is known to polkit already; this only says that the window is done.
    pub fn done(self) {
        match self.answer {
            Some(answer) => answer.return_value(None),
            None => eprintln!("demo: yes"),
        }
    }

    pub fn refuse(self) {
        match self.answer {
            Some(answer) => answer.return_dbus_error("org.freedesktop.PolicyKit1.Error.Cancelled", "The user said no"),
            None => eprintln!("demo: no"),
        }
    }

    /// A question that no program asked, to look at the window. Never part of what is installed.
    #[cfg(debug_assertions)]
    pub fn demo(uid: u32, program: &str, command: &str) -> Self {
        let details = [("program", program), ("command_line", command)].map(|(name, value)| (name.to_owned(), value.to_owned()));
        Self {
            action: "org.freedesktop.policykit.exec".into(),
            message: format!("Authentication is needed to run `{program}' as the super user"),
            details: details.into(),
            cookie: command.into(),
            users: vec![uid],
            answer: None,
        }
    }

    fn read(values: &glib::Variant, answer: gio::DBusMethodInvocation) -> Option<Self> {
        type Identity = (String, HashMap<String, glib::Variant>);
        let (action, message, _icon, details, cookie, identities) =
            values.get::<(String, String, String, HashMap<String, String>, String, Vec<Identity>)>()?;
        let users = identities.iter().filter(|(kind, _)| kind == "unix-user").filter_map(|(_, i)| i.get("uid")?.get()).collect();
        Some(Self { action, message, details, cookie, users, answer: Some(answer) })
    }
}

pub enum Event {
    Ask(Request),
    /// The program gave up; the cookie says which question it was.
    Withdrawn(String),
}

/// Whose questions come here: those of this session or, for tests, of one process.
fn subject(process: Option<u32>) -> Option<glib::Variant> {
    let mut about: HashMap<&str, glib::Variant> = HashMap::new();
    let kind = match process {
        Some(pid) => {
            about.insert("pid", pid.to_variant());
            about.insert("start-time", started(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)?.to_variant());
            "unix-process"
        }
        None => {
            about.insert("session-id", std::env::var("XDG_SESSION_ID").ok()?.to_variant());
            "unix-session"
        }
    };
    Some((kind, about).to_variant())
}

/// When a process began, in the kernel's unit. The name before may contain anything.
fn started(stat: &str) -> Option<u64> {
    stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()
}

/// Offers this program to polkit, again whenever polkit starts anew. `failed` runs if somebody else has the job.
pub fn offer(process: Option<u32>, event: impl Fn(Event) + 'static, failed: impl Fn(&str) + 'static) -> Result<(), String> {
    let subject = subject(process).ok_or("this program runs outside of a session")?;
    let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE).map_err(|err| err.to_string())?;
    let node = gio::DBusNodeInfo::for_xml(INTERFACE).map_err(|err| err.to_string())?;
    let interface = node.lookup_interface("org.freedesktop.PolicyKit1.AuthenticationAgent").ok_or("no interface")?;
    // Only polkit itself may make this window appear.
    let polkit: Rc<RefCell<Option<String>>> = Rc::default();
    let known = polkit.clone();
    bus.register_object(PATH, &interface)
        .method_call(move |_, sender, _, _, method, values, answer| {
            if sender != known.borrow().as_deref() {
                return answer.return_dbus_error("org.freedesktop.DBus.Error.AccessDenied", "Only polkit may ask");
            }
            match method {
                "BeginAuthentication" => {
                    let spare = answer.clone();
                    match Request::read(&values, answer) {
                        Some(request) => event(Event::Ask(request)),
                        None => spare.return_dbus_error("org.freedesktop.DBus.Error.InvalidArgs", "Unexpected values"),
                    }
                }
                _ => {
                    if let Some((cookie,)) = values.get::<(String,)>() {
                        event(Event::Withdrawn(cookie));
                    }
                    answer.return_value(None);
                }
            }
        })
        .build()
        .map_err(|err| err.to_string())?;
    let gone = polkit.clone();
    // Watches as long as the program runs.
    let _ = gio::bus_watch_name_on_connection(
        &bus,
        POLKIT,
        gio::BusNameWatcherFlags::AUTO_START,
        move |bus, _, owner| {
            polkit.replace(Some(owner.to_owned()));
            // In English like the rest of the desktop.
            let values = glib::Variant::tuple_from_iter([subject.clone(), "en_US.UTF-8".to_variant(), PATH.to_variant()]);
            let registered = bus.call_sync(
                Some(POLKIT),
                "/org/freedesktop/PolicyKit1/Authority",
                "org.freedesktop.PolicyKit1.Authority",
                "RegisterAuthenticationAgent",
                Some(&values),
                None,
                gio::DBusCallFlags::NONE,
                10_000,
                gio::Cancellable::NONE,
            );
            if let Err(err) = registered {
                failed(err.message());
            }
        },
        move |_, _| drop(gone.replace(None)),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_of_a_process() {
        let stat = "42 (a) b (c) S 1 42 42 0 -1 4194304 1 2 3 4 5 6 7 8 20 0 1 0 987654 1 2 3";
        assert_eq!(started(stat), Some(987654));
        assert_eq!(started("nothing"), None);
    }
}
