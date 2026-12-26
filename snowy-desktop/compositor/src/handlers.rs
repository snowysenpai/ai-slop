//! Answers to what programs ask over the Wayland protocol.

use std::os::fd::OwnedFd;

use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::backend::renderer::utils::{on_commit_buffer_handler, with_renderer_surface_state};
use smithay::backend::renderer::ImportDma;
use smithay::desktop::{
    find_popup_root_surface, get_popup_toplevel_coords, layer_map_for_output, LayerSurface, PopupKeyboardGrab, PopupKind,
    PopupPointerGrab, PopupUngrabStrategy, Window, WindowSurfaceType,
};
use smithay::input::keyboard::LedState;
use smithay::input::pointer::{CursorImageStatus, Focus, GrabStartData, PointerHandle};
use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::output::Output;
use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as Decoration;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge;
use smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer;
use smithay::reexports::wayland_server::protocol::wl_data_source::WlDataSource;
use smithay::reexports::wayland_server::protocol::wl_output::WlOutput;
use smithay::reexports::wayland_server::protocol::wl_seat::WlSeat;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Client, Resource};
use smithay::utils::{Logical, Point, Rectangle, Serial};
use smithay::wayland::buffer::BufferHandler;
use smithay::wayland::compositor::{add_pre_commit_hook, get_parent, get_role, is_sync_subsurface, with_states, CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes};
use smithay::wayland::dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier};
use smithay::wayland::fractional_scale::{with_fractional_scale, FractionalScaleHandler};
use smithay::wayland::output::OutputHandler;
use smithay::wayland::pointer_constraints::{with_pointer_constraint, PointerConstraintsHandler};
use smithay::wayland::selection::data_device::{
    set_data_device_focus, ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
};
use smithay::wayland::selection::primary_selection::{set_primary_focus, PrimarySelectionHandler, PrimarySelectionState};
use smithay::wayland::selection::wlr_data_control::{DataControlHandler, DataControlState};
use smithay::wayland::selection::{SelectionHandler, SelectionSource, SelectionTarget};
use smithay::wayland::shell::wlr_layer::{
    Layer, LayerSurface as WlrLayerSurface, LayerSurfaceCachedState, LayerSurfaceData, WlrLayerShellHandler, WlrLayerShellState, LAYER_SURFACE_ROLE,
};
use smithay::wayland::shell::xdg::decoration::XdgDecorationHandler;
use smithay::wayland::shell::xdg::{PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState};
use smithay::wayland::shm::{ShmHandler, ShmState};
use smithay::wayland::tablet_manager::TabletSeatHandler;
use smithay::wayland::xdg_foreign::{XdgForeignHandler, XdgForeignState};
use smithay::wayland::xdg_activation::{
    XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
};
use smithay::{
    delegate_compositor, delegate_cursor_shape, delegate_data_control, delegate_data_device, delegate_dmabuf,
    delegate_fractional_scale, delegate_layer_shell, delegate_output, delegate_pointer_constraints, delegate_pointer_gestures,
    delegate_primary_selection, delegate_relative_pointer, delegate_seat, delegate_shm, delegate_single_pixel_buffer,
    delegate_viewporter, delegate_xdg_activation, delegate_xdg_decoration, delegate_xdg_foreign, delegate_xdg_shell,
};
use tracing::warn;

use crate::clips::Forms;
use crate::grabs::{follow_resize, MoveGrab, ResizeGrab};
use crate::state::{Backend, ClientState, Snowy};
use crate::windows::Mode;

pub fn has_picture(surface: &WlSurface) -> bool {
    with_renderer_surface_state(surface, |state| state.buffer().is_some()).unwrap_or(false)
}

impl CompositorHandler for Snowy {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().expect("every client is inserted with this data").compositor_state
    }

    fn new_surface(&mut self, surface: &WlSurface) {
        // Smithay forgets the size and anchors of a closed panel, then takes the program's last, empty commit for an
        // invalid size and disconnects it. Any size keeps it quiet; a panel that opens again sets its own.
        add_pre_commit_hook::<Self, _>(surface, |state, _, surface| {
            if get_role(surface) == Some(LAYER_SURFACE_ROLE)
                && !state.layer_state.layer_surfaces().any(|l| l.wl_surface() == surface)
            {
                with_states(surface, |states| {
                    states.cached_state.get::<LayerSurfaceCachedState>().pending().size = (1, 1).into();
                });
            }
        });
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            self.window_commit(&root);
            self.layer_commit(&root);
        }
        if self.dragged.as_ref().is_some_and(|(icon, _)| icon == surface) {
            self.move_dragged();
        }
        self.popups.commit(surface);
        if let Some(PopupKind::Xdg(popup)) = self.popups.find_popup(surface) {
            if !popup.is_initial_configure_sent() {
                if let Err(err) = popup.send_configure() {
                    warn!("could not place a menu: {err}");
                }
            }
        }
        self.redraw();
    }
}

impl Snowy {
    fn window_commit(&mut self, surface: &WlSurface) {
        if let Some(index) = self.waiting.iter().position(|w| w.toplevel().is_some_and(|t| t.wl_surface() == surface)) {
            let window = self.waiting[index].clone();
            window.on_commit();
            let Some(toplevel) = window.toplevel() else { return };
            if !toplevel.is_initial_configure_sent() {
                let area = self.area_of(self.output_at_pointer().as_ref());
                toplevel.with_pending_state(|state| state.bounds = Some(area.size));
                toplevel.send_configure();
            } else if has_picture(surface) {
                self.waiting.remove(index);
                self.show_new(window);
            }
            return;
        }
        let Some(window) = self.id_of(surface).and_then(|id| self.entry(id)).map(|e| e.window.clone()) else { return };
        if has_picture(surface) {
            window.on_commit();
            follow_resize(&mut self.space, &window);
        } else {
            // The program hid its window and may show it again, starting over.
            self.forget(surface);
            if let Some(toplevel) = window.toplevel() {
                toplevel.reset_initial_configure_sent();
            }
            self.waiting.push(window);
        }
    }

    fn layer_commit(&mut self, surface: &WlSurface) {
        let Some(output) = self.output_of_layer(surface) else { return };
        let area_before = self.area_of(Some(&output));
        let moved = {
            let mut map = layer_map_for_output(&output);
            let Some(layer) = map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL).cloned() else { return };
            // Arranging first means the first size a panel hears is the right one.
            let before = map.layer_geometry(&layer).map(|g| g.loc);
            map.arrange();
            let configured = with_states(surface, |states| {
                states.data_map.get::<LayerSurfaceData>().and_then(|d| Some(d.lock().ok()?.initial_configure_sent))
            });
            if configured == Some(false) {
                layer.layer_surface().send_configure();
            }
            map.layer_geometry(&layer).map(|g| g.loc) != before
        };
        if self.area_of(Some(&output)) != area_before {
            self.refit();
        }
        self.refresh_focus();
        // Else a click would still go to what was under the pointer before.
        if moved && self.seat.get_pointer().is_some_and(|p| !p.is_grabbed()) {
            self.refresh_pointer();
        }
    }

    /// The button press a program refers to when it asks to be moved or resized.
    fn grab_start(&self, surface: &WlSurface, serial: Serial) -> Option<GrabStartData<Self>> {
        let pointer = self.seat.get_pointer()?;
        let start = pointer.has_grab(serial).then(|| pointer.grab_start_data()).flatten()?;
        let (focus, _) = start.focus.as_ref()?;
        focus.id().same_client_as(&surface.id()).then_some(start)
    }

    /// Changes a window's mode whether or not it is on screen yet.
    fn request_mode(&mut self, surface: &ToplevelSurface, mode: Mode) {
        if let Some(id) = self.id_of(surface.wl_surface()) {
            self.set_mode(id, mode);
        } else if let Some(window) = self.waiting.iter().find(|w| w.toplevel() == Some(surface)) {
            self.configure_new(window, mode);
        }
        // The protocol wants an answer even if nothing changed.
        if surface.is_initial_configure_sent() {
            surface.send_configure();
        }
    }

    /// Keeps a menu on the screen.
    fn fit_popup(&self, popup: &PopupSurface) {
        let kind = PopupKind::Xdg(popup.clone());
        let Ok(root) = find_popup_root_surface(&kind) else { return };
        let place = if let Some(entry) = self.id_of(&root).and_then(|id| self.entry(id)) {
            self.space.element_geometry(&entry.window).map(|g| (g.loc, self.output_of(entry)))
        } else {
            self.output_of_layer(&root).and_then(|output| {
                let map = layer_map_for_output(&output);
                let layer = map.layer_for_surface(&root, WindowSurfaceType::TOPLEVEL)?;
                let origin = map.layer_geometry(layer)?.loc + self.screen_of(Some(&output)).loc;
                Some((origin, Some(output.clone())))
            })
        };
        let Some((origin, output)) = place else { return };
        let mut target: Rectangle<i32, _> = self.screen_of(output.as_ref());
        target.loc -= origin + get_popup_toplevel_coords(&kind);
        popup.with_pending_state(|state| state.geometry = state.positioner.get_unconstrained_geometry(target));
    }
}

impl XdgShellHandler for Snowy {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        self.waiting.push(Window::new_wayland_window(surface));
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        self.forget(surface.wl_surface());
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.fit_popup(&surface);
        if let Err(err) = self.popups.track_popup(PopupKind::Xdg(surface)) {
            warn!("could not show a menu: {err}");
        }
    }

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|state| {
            state.geometry = positioner.get_geometry();
            state.positioner = positioner;
        });
        self.fit_popup(&surface);
        surface.send_repositioned(token);
    }

    fn move_request(&mut self, surface: ToplevelSurface, _seat: WlSeat, serial: Serial) {
        let Some(start) = self.grab_start(surface.wl_surface(), serial) else { return };
        let window = self.id_of(surface.wl_surface()).and_then(|id| self.entry(id)).map(|e| e.window.clone());
        let Some(grab) = window.and_then(|w| MoveGrab::new(self, start, w)) else { return };
        if let Some(pointer) = self.seat.get_pointer() {
            pointer.set_grab(self, grab, serial, Focus::Clear);
        }
    }

    fn resize_request(&mut self, surface: ToplevelSurface, _seat: WlSeat, serial: Serial, edges: ResizeEdge) {
        let Some(start) = self.grab_start(surface.wl_surface(), serial) else { return };
        let window = self.id_of(surface.wl_surface()).and_then(|id| self.entry(id)).map(|e| e.window.clone());
        let Some(grab) = window.and_then(|w| ResizeGrab::new(self, start, w, edges)) else { return };
        if let Some(pointer) = self.seat.get_pointer() {
            pointer.set_grab(self, grab, serial, Focus::Clear);
        }
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        self.request_mode(&surface, Mode::Maximized);
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        self.request_mode(&surface, Mode::Normal);
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, _output: Option<WlOutput>) {
        self.request_mode(&surface, Mode::Fullscreen);
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        match self.id_of(surface.wl_surface()) {
            Some(id) => self.leave_fullscreen(id),
            None => self.request_mode(&surface, Mode::Normal),
        }
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        if let Some(id) = self.id_of(surface.wl_surface()) {
            self.minimize(id);
        }
    }

    fn grab(&mut self, surface: PopupSurface, _seat: WlSeat, serial: Serial) {
        let kind = PopupKind::Xdg(surface);
        let Ok(root) = find_popup_root_surface(&kind) else { return };
        let seat = self.seat.clone();
        let Ok(mut grab) = self.popups.grab_popup::<Self>(root, kind, &seat, serial) else { return };
        let (Some(keyboard), Some(pointer)) = (seat.get_keyboard(), seat.get_pointer()) else { return };
        let before = grab.previous_serial().unwrap_or(serial);
        let taken = (keyboard.is_grabbed() && !(keyboard.has_grab(serial) || keyboard.has_grab(before)))
            || (pointer.is_grabbed() && !(pointer.has_grab(serial) || pointer.has_grab(before)));
        if taken {
            grab.ungrab(PopupUngrabStrategy::All);
            return;
        }
        keyboard.set_focus(self, grab.current_grab(), serial);
        keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        self.menu_grab = Some((grab, serial));
    }
}

impl WlrLayerShellHandler for Snowy {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_state
    }

    fn new_layer_surface(&mut self, surface: WlrLayerSurface, output: Option<WlOutput>, layer: Layer, namespace: String) {
        // Panels open where the user is; notifications stay in one place.
        let usual = if layer == Layer::Overlay && namespace != "notifications" { self.output_at_pointer() } else { self.output() };
        let Some(output) = output.as_ref().and_then(Output::from_resource).or(usual) else {
            surface.send_close();
            return;
        };
        let mapped = layer_map_for_output(&output).map_layer(&LayerSurface::new(surface, namespace));
        if let Err(err) = mapped {
            warn!("could not show a panel: {err}");
        }
    }

    fn new_popup(&mut self, _parent: WlrLayerSurface, popup: PopupSurface) {
        // Only now is it known which panel the menu belongs to.
        self.fit_popup(&popup);
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        for output in self.space.outputs() {
            let mut map = layer_map_for_output(output);
            let layer = map.layers().find(|l| *l.layer_surface() == surface).cloned();
            if let Some(layer) = layer {
                map.unmap_layer(&layer);
            }
        }
        self.refit();
        self.refresh_focus();
    }
}

impl XdgDecorationHandler for Snowy {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        toplevel.with_pending_state(|state| state.decoration_mode = Some(Decoration::ServerSide));
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, mode: Decoration) {
        // Programs that would rather draw their own title bar, such as browsers with tabs in it, may.
        toplevel.with_pending_state(|state| state.decoration_mode = Some(mode));
        if toplevel.is_initial_configure_sent() {
            toplevel.send_configure();
            // Maximized windows make room for a title bar, or take the room back.
            self.refit();
        }
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        XdgDecorationHandler::request_mode(self, toplevel, Decoration::ServerSide);
    }
}

impl SeatHandler for Snowy {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        self.cursor = image;
        self.redraw();
    }

    fn led_state_changed(&mut self, _seat: &Seat<Self>, locks: LedState) {
        crate::layouts::remember_num_lock(locks.num.unwrap_or(false));
        if let Backend::Hardware(hardware) = &mut self.backend {
            hardware.show_locks(locks);
        }
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|s| self.display.get_client(s.id()).ok());
        self.carets.set_focus(focused);
        set_data_device_focus(&self.display, seat, client.clone());
        set_primary_focus(&self.display, seat, client);
    }
}

impl DmabufHandler for Snowy {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    fn dmabuf_imported(&mut self, _global: &DmabufGlobal, dmabuf: Dmabuf, notifier: ImportNotifier) {
        let imported = match &mut self.backend {
            Backend::Nested(nested) => nested.renderer().import_dmabuf(&dmabuf, None).is_ok(),
            Backend::Hardware(hardware) => hardware.renderer.import_dmabuf(&dmabuf, None).is_ok(),
            Backend::Starting => false,
        };
        if imported {
            if let Err(err) = notifier.successful::<Self>() {
                warn!("a program left while sharing a picture: {err}");
            }
        } else {
            notifier.failed();
        }
    }
}

impl BufferHandler for Snowy {
    fn buffer_destroyed(&mut self, _buffer: &WlBuffer) {}
}

impl ShmHandler for Snowy {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl SelectionHandler for Snowy {
    type SelectionUserData = Forms;

    fn new_selection(&mut self, target: SelectionTarget, source: Option<SelectionSource>, _seat: Seat<Self>) {
        if let (SelectionTarget::Clipboard, Some(source)) = (target, source) {
            self.copied(source.mime_types());
        }
    }

    fn send_selection(&mut self, _target: SelectionTarget, name: String, to: OwnedFd, _seat: Seat<Self>, forms: &Forms) {
        crate::clips::give(forms, &name, to);
    }
}

impl DataDeviceHandler for Snowy {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl PrimarySelectionHandler for Snowy {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_state
    }
}

impl DataControlHandler for Snowy {
    fn data_control_state(&self) -> &DataControlState {
        &self.data_control_state
    }
}

impl XdgActivationHandler for Snowy {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.activation_state
    }

    fn request_activation(&mut self, _token: XdgActivationToken, data: XdgActivationTokenData, surface: WlSurface) {
        // Only right after a click or a key press, so that no program jumps in front on its own.
        if data.serial.is_some() && data.timestamp.elapsed().as_secs() < 10 {
            if let Some(id) = self.id_of(&surface) {
                self.activate(id);
            }
        }
    }
}

impl PointerConstraintsHandler for Snowy {
    fn new_constraint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>) {
        if pointer.current_focus().as_ref() == Some(surface) {
            with_pointer_constraint(surface, pointer, |constraint| {
                if let Some(constraint) = constraint {
                    constraint.activate();
                }
            });
        }
    }

    fn cursor_position_hint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>, location: Point<f64, Logical>) {
        if !with_pointer_constraint(surface, pointer, |c| c.is_some_and(|c| c.is_active())) {
            return;
        }
        if let Some((under, origin)) = self.surface_under(pointer.current_location()) {
            if under == *surface {
                pointer.set_location(origin + location);
            }
        }
    }
}

impl FractionalScaleHandler for Snowy {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        // `tell_scales` corrects it once the surface is somewhere else.
        let scale = self.output_at_pointer().map_or(1.0, |o| o.current_scale().fractional_scale());
        with_states(&surface, |states| with_fractional_scale(states, |s| s.set_preferred_scale(scale)));
    }
}

impl ClientDndGrabHandler for Snowy {
    fn started(&mut self, _: Option<WlDataSource>, icon: Option<WlSurface>, _: Seat<Self>) {
        self.dragged = icon.map(|icon| (icon, Point::default()));
        self.move_dragged();
        self.redraw();
    }

    fn dropped(&mut self, _: Option<WlSurface>, _: bool, _: Seat<Self>) {
        self.dragged = None;
        self.redraw();
    }
}

impl Snowy {
    /// The program says with each picture how far it lies from the last one; the first from the pointer.
    fn move_dragged(&mut self) {
        if let Some((icon, at)) = &mut self.dragged {
            let moved = with_states(icon, |states| states.cached_state.get::<SurfaceAttributes>().current().buffer_delta.take());
            *at += moved.unwrap_or_default();
        }
    }
}
impl ServerDndGrabHandler for Snowy {}
impl OutputHandler for Snowy {}

impl XdgForeignHandler for Snowy {
    fn xdg_foreign_state(&mut self) -> &mut XdgForeignState {
        &mut self.foreign_state
    }
}

impl TabletSeatHandler for Snowy {}

delegate_compositor!(Snowy);
delegate_cursor_shape!(Snowy);
delegate_data_control!(Snowy);
delegate_data_device!(Snowy);
delegate_dmabuf!(Snowy);
delegate_fractional_scale!(Snowy);
delegate_layer_shell!(Snowy);
delegate_output!(Snowy);
delegate_pointer_constraints!(Snowy);
delegate_pointer_gestures!(Snowy);
delegate_primary_selection!(Snowy);
delegate_relative_pointer!(Snowy);
delegate_seat!(Snowy);
delegate_shm!(Snowy);
delegate_single_pixel_buffer!(Snowy);
delegate_viewporter!(Snowy);
delegate_xdg_activation!(Snowy);
delegate_xdg_decoration!(Snowy);
delegate_xdg_foreign!(Snowy);
delegate_xdg_shell!(Snowy);
