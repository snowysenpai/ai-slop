//! Keyboard shortcuts and mouse events.

use smithay::backend::input::{
    AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent, KeyState, KeyboardKeyEvent,
    PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
};
use smithay::input::keyboard::{FilterResult, Keysym, ModifiersState};
use smithay::input::pointer::{
    AxisFrame, ButtonEvent, CursorIcon, CursorImageStatus, Focus, GrabStartData, MotionEvent, RelativeMotionEvent,
};
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge;
use smithay::utils::{Logical, Point, SERIAL_COUNTER};
use smithay::wayland::pointer_constraints::{with_pointer_constraint, PointerConstraint};

use crate::frame::Part;
use crate::grabs::{MoveGrab, ResizeGrab};
use crate::state::{Backend, Hit, Snowy};
use crate::windows::Direction;

const LEFT_BUTTON: u32 = 0x110;

#[derive(Clone, Debug, PartialEq)]
enum Action {
    None,
    Quit,
    Terminal(i32),
    Start,
    Run(&'static str),
    /// Percent to add.
    Brightness(i32),
    Arrow(Direction),
    /// To another screen.
    Send(Direction),
    Capture { cut: bool },
    Lock,
    /// On, off, or the other of the two.
    Touchpad(Option<bool>),
    ShowDesktop,
    /// What was copied lately.
    Clips,
    Emoji,
    NextLayout { backwards: bool },
    Close,
    Switch { backwards: bool },
    /// Leaves Alt+Tab, with the selected window or without.
    EndSwitching { show: bool },
}

/// `sym` is the key with modifiers applied, `raw` without them.
fn shortcut(mods: &ModifiersState, sym: Keysym, raw: Keysym) -> Option<Action> {
    if (Keysym::XF86_Switch_VT_1.raw()..=Keysym::XF86_Switch_VT_12.raw()).contains(&sym.raw()) {
        return Some(Action::Terminal((sym.raw() - Keysym::XF86_Switch_VT_1.raw() + 1) as i32));
    }
    match sym {
        Keysym::XF86_TouchpadToggle => return Some(Action::Touchpad(None)),
        Keysym::XF86_TouchpadOn => return Some(Action::Touchpad(Some(true))),
        Keysym::XF86_TouchpadOff => return Some(Action::Touchpad(Some(false))),
        // What the key of some laptops sends.
        Keysym::Zenkaku_Hankaku if mods.logo && mods.ctrl => return Some(Action::Touchpad(None)),
        _ => {}
    }
    let only_super = mods.logo && !mods.ctrl && !mods.alt;
    Some(match raw {
        Keysym::BackSpace if mods.ctrl && mods.alt => Action::Quit,
        Keysym::t if mods.ctrl && mods.alt => Action::Run("$(command -v snowy-terminal || echo konsole)"),
        Keysym::Escape if mods.ctrl && mods.shift => Action::Run("$(command -v task-manager-ubuntu || command -v plasma-systemmonitor || echo gnome-system-monitor)"),
        Keysym::Escape if mods.ctrl => Action::Start,
        Keysym::F4 if mods.alt => Action::Close,
        Keysym::Tab | Keysym::ISO_Left_Tab if mods.alt => Action::Switch { backwards: mods.shift },
        Keysym::Left if only_super && mods.shift => Action::Send(Direction::Left),
        Keysym::Right if only_super && mods.shift => Action::Send(Direction::Right),
        Keysym::Up if only_super && mods.shift => Action::Send(Direction::Up),
        Keysym::Down if only_super && mods.shift => Action::Send(Direction::Down),
        Keysym::s if only_super && mods.shift => Action::Capture { cut: true },
        Keysym::Print => Action::Capture { cut: !mods.logo },
        Keysym::l if only_super => Action::Lock,
        Keysym::Left if only_super => Action::Arrow(Direction::Left),
        Keysym::Right if only_super => Action::Arrow(Direction::Right),
        Keysym::Up if only_super => Action::Arrow(Direction::Up),
        Keysym::Down if only_super => Action::Arrow(Direction::Down),
        Keysym::d if only_super => Action::ShowDesktop,
        Keysym::v if only_super => Action::Clips,
        Keysym::period if only_super => Action::Emoji,
        Keysym::space if only_super => Action::NextLayout { backwards: mods.shift },
        Keysym::e if only_super => Action::Run("snowy-explorer"),
        Keysym::XF86_AudioRaiseVolume => Action::Run("wpctl set-volume -l 1 @DEFAULT_AUDIO_SINK@ 5%+"),
        Keysym::XF86_AudioLowerVolume => Action::Run("wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-"),
        Keysym::XF86_AudioMute => Action::Run("wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle"),
        Keysym::XF86_MonBrightnessUp => Action::Brightness(5),
        Keysym::XF86_MonBrightnessDown => Action::Brightness(-5),
        _ => return None,
    })
}

/// What a key does while Alt+Tab shows the windows. Nothing gets through to the program behind them.
fn while_switching(usual: Option<Action>, raw: Keysym) -> Option<Action> {
    match (usual, raw) {
        (Some(action), _) if action.harmless() || matches!(action, Action::Switch { .. }) => Some(action),
        (_, Keysym::Left | Keysym::Up) => Some(Action::Switch { backwards: true }),
        (_, Keysym::Right | Keysym::Down) => Some(Action::Switch { backwards: false }),
        (_, Keysym::Escape) => Some(Action::EndSwitching { show: false }),
        (_, Keysym::Return | Keysym::KP_Enter | Keysym::space) => Some(Action::EndSwitching { show: true }),
        (None, raw) if raw.is_modifier_key() => None,
        _ => Some(Action::None),
    }
}

impl Action {
    /// A locked screen can still be left, dimmed and muted, but not reached around.
    fn harmless(&self) -> bool {
        match self {
            Action::Quit | Action::Terminal(_) | Action::Brightness(_) | Action::Touchpad(_) | Action::None => true,
            // The password may need another language.
            Action::NextLayout { .. } => true,
            Action::Run(command) => command.starts_with("wpctl"),
            _ => false,
        }
    }
}

impl Snowy {
    pub fn input<B: InputBackend>(&mut self, event: InputEvent<B>) {
        if matches!(event, InputEvent::Keyboard { .. } | InputEvent::PointerButton { .. }) {
            self.end_dead_menu();
        }
        match event {
            InputEvent::Keyboard { event } => self.key::<B>(event),
            InputEvent::PointerMotion { event } => self.motion::<B>(event),
            InputEvent::PointerMotionAbsolute { event } => {
                let screen = self.absolute_screen();
                self.move_pointer(event.position_transformed(screen.size) + screen.loc.to_f64(), event.time_msec());
            }
            InputEvent::PointerButton { event } => self.button::<B>(event),
            InputEvent::PointerAxis { event } => self.scroll::<B>(event),
            _ => {}
        }
    }

    fn motion<B: InputBackend>(&mut self, event: B::PointerMotionEvent) {
        let Some(pointer) = self.seat.get_pointer() else { return };
        let from = pointer.current_location();
        let under = self.surface_under(from);
        // Games hold the pointer in place or inside their window.
        let mut locked = false;
        let mut confined = false;
        if let Some((surface, origin)) = &under {
            with_pointer_constraint(surface, &pointer, |constraint| {
                let Some(constraint) = constraint.filter(|c| c.is_active()) else { return };
                if constraint.region().is_none_or(|r| r.contains((from - *origin).to_i32_round())) {
                    match &*constraint {
                        PointerConstraint::Locked(_) => locked = true,
                        PointerConstraint::Confined(_) => confined = true,
                    }
                }
            });
        }
        let relative =
            RelativeMotionEvent { delta: event.delta(), delta_unaccel: event.delta_unaccel(), utime: event.time() };
        pointer.relative_motion(self, under.clone(), &relative);
        let to = self.keep_on_screen(from, from + event.delta());
        let leaves = |(surface, _): &(_, _)| self.surface_under(to).is_none_or(|(new, _)| new != *surface);
        if locked || (confined && under.as_ref().is_some_and(leaves)) {
            pointer.frame(self);
            return;
        }
        self.move_pointer(to, event.time_msec());
    }

    /// Looks again at what is under the pointer, after something other than the pointer moved.
    pub fn refresh_pointer(&mut self) {
        let Some(pointer) = self.seat.get_pointer() else { return };
        self.move_pointer(pointer.current_location(), self.started.elapsed().as_millis() as u32);
    }

    /// Highlights the title bar button under the pointer and shows which edges can be dragged.
    fn refresh_hover(&mut self, location: Point<f64, Logical>) {
        let hover = match self.hit(location) {
            Some(Hit::Frame(id, part)) => Some((id, part)),
            _ => None,
        };
        if hover == self.hover {
            return;
        }
        let edge = |hover: Option<(u32, Part)>| match hover {
            Some((_, Part::Edge(edge))) => Some(edge),
            _ => None,
        };
        let had_edge = edge(self.hover).is_some();
        self.hover = hover;
        if let Some(edge) = edge(hover) {
            self.cursor = CursorImageStatus::Named(match edge {
                ResizeEdge::Left | ResizeEdge::Right => CursorIcon::EwResize,
                ResizeEdge::Top | ResizeEdge::Bottom => CursorIcon::NsResize,
                ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorIcon::NwseResize,
                _ => CursorIcon::NeswResize,
            });
        } else if hover.is_some() || (had_edge && self.surface_under(location).is_none()) {
            self.cursor = CursorImageStatus::default_named();
        }
    }

    fn move_pointer(&mut self, location: Point<f64, Logical>, time: u32) {
        let Some(pointer) = self.seat.get_pointer() else { return };
        let under = self.surface_under(location);
        let event = MotionEvent { location, serial: SERIAL_COUNTER.next_serial(), time };
        pointer.motion(self, under.clone(), &event);
        // The first movement after a menu closed only ends the menu's grab.
        if pointer.current_location() != location {
            pointer.motion(self, under, &event);
        }
        pointer.frame(self);
        if !pointer.is_grabbed() {
            self.refresh_hover(location);
            if let Some((surface, origin)) = self.surface_under(location) {
                with_pointer_constraint(&surface, &pointer, |constraint| {
                    let Some(constraint) = constraint.filter(|c| !c.is_active()) else { return };
                    if constraint.region().is_none_or(|r| r.contains((location - origin).to_i32_round())) {
                        constraint.activate();
                    }
                });
            }
        }
        self.redraw();
    }

    fn key<B: InputBackend>(&mut self, event: B::KeyboardKeyEvent) {
        let Some(keyboard) = self.seat.get_keyboard() else { return };
        let (code, pressed) = (event.key_code(), event.state());
        let serial = SERIAL_COUNTER.next_serial();
        let time = event.time_msec();
        let mut chosen = false;
        let action = keyboard.input(self, code, pressed, serial, time, |state, mods, key| {
            let sym = key.modified_sym();
            let raw = key.raw_latin_sym_or_raw_current_sym().unwrap_or(sym);
            let is_super = matches!(raw, Keysym::Super_L | Keysym::Super_R);
            if pressed == KeyState::Pressed {
                state.super_alone = is_super;
                let mut action = shortcut(mods, sym, raw);
                if state.switching.is_some() {
                    action = while_switching(action, raw);
                }
                return match action {
                    Some(action) => {
                        state.suppressed.push(raw);
                        FilterResult::Intercept(action)
                    }
                    None => FilterResult::Forward,
                };
            }
            if let Some(index) = state.suppressed.iter().position(|k| *k == raw) {
                // The program never saw this key go down.
                state.suppressed.remove(index);
                return FilterResult::Intercept(Action::None);
            }
            if state.switching.is_some() && matches!(raw, Keysym::Alt_L | Keysym::Alt_R) {
                // The keyboard cannot go to another window before this is over.
                chosen = true;
            }
            if is_super && std::mem::take(&mut state.super_alone) && state.lock.is_none() && state.welcome.is_none() && !state.asking() {
                state.open_start();
            }
            FilterResult::Forward
        });
        if chosen {
            self.end_switching(true);
        }
        if let Some(action) = action {
            self.run(action);
        }
    }

    fn run(&mut self, action: Action) {
        if (self.lock.is_some() || self.welcome.is_some() || self.asking()) && !action.harmless() {
            return;
        }
        match action {
            Action::None => {}
            Action::Quit => self.signal.stop(),
            Action::Terminal(number) => {
                // Alt will be let go where nobody here notices.
                self.end_switching(false);
                if let Backend::Hardware(hardware) = &mut self.backend {
                    hardware.switch_terminal(number);
                }
            }
            Action::Start => self.open_start(),
            Action::Run(command) => crate::spawn(command),
            Action::Touchpad(on) => self.switch_touchpad(on),
            Action::Brightness(step) => self.change_brightness(step),
            Action::Send(direction) => self.to_other_screen(direction),
            Action::Capture { cut } => self.capture(cut),
            Action::Lock => self.lock_screen(),
            Action::Arrow(direction) => self.arrow(direction),
            Action::ShowDesktop => self.show_desktop(),
            Action::Clips => self.tell_clips(Some("clipboard")),
            Action::Emoji => self.tell_clips(Some("emoji")),
            Action::NextLayout { backwards } => self.next_layout(backwards),
            Action::Close => {
                if let Some(id) = self.active {
                    self.close(id);
                }
            }
            Action::Switch { backwards } => self.switch_window(backwards),
            Action::EndSwitching { show } => self.end_switching(show),
        }
    }

    fn button<B: InputBackend>(&mut self, event: B::PointerButtonEvent) {
        let (Some(pointer), Some(keyboard)) = (self.seat.get_pointer(), self.seat.get_keyboard()) else { return };
        let serial = SERIAL_COUNTER.next_serial();
        let (button, state) = (event.button_code(), event.state());
        self.super_alone = false;
        if state == ButtonState::Pressed && !pointer.is_grabbed() {
            let at = pointer.current_location();
            self.click(at);
            let hit = self.hit(at);
            let start = GrabStartData { focus: None, button, location: at };
            let window = |state: &Self, id| state.entry(id).map(|e| e.window.clone());
            match hit {
                // Super and the left button drag a window from anywhere in it.
                Some(Hit::Window(id, ..)) if button == LEFT_BUTTON && keyboard.modifier_state().logo => {
                    if let Some(grab) = window(self, id).and_then(|w| MoveGrab::new(self, start, w)) {
                        pointer.set_grab(self, grab, serial, Focus::Clear);
                    }
                }
                Some(Hit::Frame(id, Part::Title)) if button == LEFT_BUTTON => {
                    let now = event.time_msec();
                    let again = self.title_press.is_some_and(|(old, time)| old == id && now.wrapping_sub(time) < 400);
                    self.title_press = (!again).then_some((id, now));
                    if again {
                        self.toggle_maximized(id);
                    } else if let Some(grab) = window(self, id).and_then(|w| MoveGrab::new(self, start, w)) {
                        pointer.set_grab(self, grab, serial, Focus::Clear);
                    }
                }
                Some(Hit::Frame(id, Part::Edge(edges))) if button == LEFT_BUTTON => {
                    if let Some(grab) = window(self, id).and_then(|w| ResizeGrab::new(self, start, w, edges)) {
                        pointer.set_grab(self, grab, serial, Focus::Clear);
                    }
                }
                Some(Hit::Frame(id, part)) if button == LEFT_BUTTON => self.pressed = Some((id, part)),
                _ => {}
            }
        }
        if state == ButtonState::Released && button == LEFT_BUTTON {
            if let Some((id, part)) = self.pressed.take() {
                // Moving away before letting go takes the click back.
                if matches!(self.hit(pointer.current_location()), Some(Hit::Frame(i, p)) if (i, p) == (id, part)) {
                    self.press_part(id, part);
                }
            }
        }
        pointer.button(self, &ButtonEvent { button, state, serial, time: event.time_msec() });
        pointer.frame(self);
        if state == ButtonState::Released && !pointer.is_grabbed() {
            self.refresh_hover(pointer.current_location());
        }
        self.redraw();
    }

    fn scroll<B: InputBackend>(&mut self, event: B::PointerAxisEvent) {
        let Some(pointer) = self.seat.get_pointer() else { return };
        let source = event.source();
        let mut frame = AxisFrame::new(event.time_msec()).source(source);
        for axis in [Axis::Horizontal, Axis::Vertical] {
            let steps = event.amount_v120(axis);
            let amount = event.amount(axis).unwrap_or_else(|| steps.unwrap_or(0.0) * 15.0 / 120.0);
            if amount != 0.0 {
                frame = frame.relative_direction(axis, event.relative_direction(axis)).value(axis, amount);
                if let Some(steps) = steps {
                    frame = frame.v120(axis, steps as i32);
                }
            } else if source == AxisSource::Finger && event.amount(axis) == Some(0.0) {
                frame = frame.stop(axis);
            }
        }
        pointer.axis(self, frame);
        pointer.frame(self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ways_out_always_work() {
        let mods = ModifiersState { ctrl: true, alt: true, ..Default::default() };
        assert_eq!(shortcut(&mods, Keysym::BackSpace, Keysym::BackSpace), Some(Action::Quit));
        assert_eq!(shortcut(&mods, Keysym::XF86_Switch_VT_3, Keysym::F3), Some(Action::Terminal(3)));
    }

    #[test]
    fn the_switcher_has_the_keys_to_itself() {
        let back = Some(Action::Switch { backwards: true });
        assert_eq!(while_switching(None, Keysym::Left), back);
        assert_eq!(while_switching(back.clone(), Keysym::Tab), back);
        assert_eq!(while_switching(None, Keysym::Escape), Some(Action::EndSwitching { show: false }));
        assert_eq!(while_switching(Some(Action::Close), Keysym::F4), Some(Action::None));
        assert_eq!(while_switching(None, Keysym::a), Some(Action::None));
        assert_eq!(while_switching(None, Keysym::Shift_L), None);
        assert_eq!(while_switching(Some(Action::Quit), Keysym::BackSpace), Some(Action::Quit));
    }

    #[test]
    fn plain_keys_reach_programs() {
        let mods = ModifiersState::default();
        for key in [Keysym::d, Keysym::Left, Keysym::Tab, Keysym::F4, Keysym::Escape, Keysym::BackSpace] {
            assert_eq!(shortcut(&mods, key, key), None);
        }
        let ctrl = ModifiersState { ctrl: true, ..Default::default() };
        assert_eq!(shortcut(&ctrl, Keysym::d, Keysym::d), None);
    }
}
