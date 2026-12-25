//! Where the user writes: programs tell the place of the text cursor through the text-input protocol, and take text
//! from the emoji panel through it. Smithay has the protocol only for use with an input method.

use smithay::reexports::wayland_protocols::wp::text_input::zv3::server::zwp_text_input_manager_v3::{self, ZwpTextInputManagerV3};
use smithay::reexports::wayland_protocols::wp::text_input::zv3::server::zwp_text_input_v3::{self, ZwpTextInputV3};
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};
use smithay::utils::{Logical, Rectangle};

use crate::state::Snowy;

type Rect = Rectangle<i32, Logical>;

/// What a program says about its text field. It counts once the program commits it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Field {
    on: bool,
    caret: Option<Rect>,
}

struct Input {
    object: ZwpTextInputV3,
    pending: Field,
    now: Field,
    commits: u32,
}

#[derive(Default)]
pub struct Carets {
    inputs: Vec<Input>,
    focus: Option<WlSurface>,
}

impl Carets {
    pub fn new(display: &DisplayHandle) -> Self {
        display.create_global::<Snowy, ZwpTextInputManagerV3, _>(1, ());
        Self::default()
    }

    /// Another surface has the keyboard now.
    pub fn set_focus(&mut self, new: Option<&WlSurface>) {
        if self.focus.as_ref() == new {
            return;
        }
        if let Some(old) = self.focus.take().filter(|s| s.is_alive()) {
            for input in self.inputs.iter_mut().filter(|i| i.object.id().same_client_as(&old.id())) {
                input.object.leave(&old);
                (input.pending, input.now) = Default::default();
            }
        }
        if let Some(new) = new {
            for input in self.inputs.iter().filter(|i| i.object.id().same_client_as(&new.id())) {
                input.object.enter(new);
            }
        }
        self.focus = new.cloned();
    }

    fn active(&self) -> Option<&Input> {
        let focus = self.focus.as_ref()?;
        self.inputs.iter().find(|i| i.now.on && i.object.id().same_client_as(&focus.id()))
    }

    /// The text cursor, inside the surface that has the keyboard.
    pub fn caret(&self) -> Option<(&WlSurface, Rect)> {
        Some((self.focus.as_ref()?, self.active()?.now.caret?))
    }

    /// Writes into the text field, if the program with the keyboard has one that works this way.
    pub fn write(&self, text: &str) -> bool {
        let Some(input) = self.active() else { return false };
        input.object.commit_string(Some(text.to_owned()));
        input.object.done(input.commits);
        true
    }
}

impl GlobalDispatch<ZwpTextInputManagerV3, ()> for Snowy {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, new: New<ZwpTextInputManagerV3>, _: &(), init: &mut DataInit<'_, Self>) {
        init.init(new, ());
    }
}

impl Dispatch<ZwpTextInputManagerV3, ()> for Snowy {
    fn request(
        state: &mut Self, _: &Client, _: &ZwpTextInputManagerV3, request: zwp_text_input_manager_v3::Request, _: &(), _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let zwp_text_input_manager_v3::Request::GetTextInput { id, .. } = request {
            let object = init.init(id, ());
            if let Some(focus) = state.carets.focus.as_ref().filter(|f| f.is_alive() && f.id().same_client_as(&object.id())) {
                object.enter(focus);
            }
            state.carets.inputs.push(Input { object, pending: Field::default(), now: Field::default(), commits: 0 });
        }
    }
}

impl Dispatch<ZwpTextInputV3, ()> for Snowy {
    fn request(
        state: &mut Self, _: &Client, object: &ZwpTextInputV3, request: zwp_text_input_v3::Request, _: &(), _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use zwp_text_input_v3::Request;
        let Some(input) = state.carets.inputs.iter_mut().find(|i| i.object == *object) else { return };
        match request {
            Request::Enable => input.pending = Field { on: true, caret: None },
            Request::Disable => input.pending = Field::default(),
            Request::SetCursorRectangle { x, y, width, height } => {
                input.pending.caret = Some(Rectangle::new((x, y).into(), (width.max(0), height.max(0)).into()));
            }
            Request::Commit => {
                input.commits = input.commits.wrapping_add(1);
                input.now = input.pending.clone();
            }
            _ => {}
        }
    }

    fn destroyed(state: &mut Self, _: ClientId, object: &ZwpTextInputV3, _: &()) {
        state.carets.inputs.retain(|i| i.object != *object);
    }
}
