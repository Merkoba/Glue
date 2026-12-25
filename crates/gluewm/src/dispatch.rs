//! Wayland event handlers. They translate events into changes of the model
//! in `wm.rs`; requests that the protocol restricts to manage/render
//! sequences are never sent from here.

use crate::deco::ShmBuffer;
use crate::geom::Rect;
use crate::protocol::input::river_input_device_v1::{self, RiverInputDeviceV1};
use crate::protocol::input::river_input_manager_v1::{self, RiverInputManagerV1};
use crate::protocol::layer_shell::river_layer_shell_output_v1::{self, RiverLayerShellOutputV1};
use crate::protocol::layer_shell::river_layer_shell_seat_v1::{self, RiverLayerShellSeatV1};
use crate::protocol::layer_shell::river_layer_shell_v1::RiverLayerShellV1;
use crate::protocol::libinput::river_libinput_accel_config_v1::RiverLibinputAccelConfigV1;
use crate::protocol::libinput::river_libinput_config_v1::{self, RiverLibinputConfigV1};
use crate::protocol::libinput::river_libinput_device_v1::{self, RiverLibinputDeviceV1};
use crate::protocol::libinput::river_libinput_result_v1::RiverLibinputResultV1;
use crate::protocol::wm::river_decoration_v1::RiverDecorationV1;
use crate::protocol::wm::river_node_v1::RiverNodeV1;
use crate::protocol::wm::river_output_v1::{self, RiverOutputV1};
use crate::protocol::wm::river_pointer_binding_v1::{self, RiverPointerBindingV1};
use crate::protocol::wm::river_seat_v1::{self, RiverSeatV1};
use crate::protocol::wm::river_shell_surface_v1::RiverShellSurfaceV1;
use crate::protocol::wm::river_window_manager_v1::{self, RiverWindowManagerV1};
use crate::protocol::wm::river_window_v1::{self, RiverWindowV1};
use crate::protocol::xkb_bindings::river_xkb_binding_v1::{self, RiverXkbBindingV1};
use crate::protocol::xkb_bindings::river_xkb_bindings_seat_v1::{self, RiverXkbBindingsSeatV1};
use crate::protocol::xkb_bindings::river_xkb_bindings_v1::RiverXkbBindingsV1;
use crate::protocol::xkb_config::river_xkb_config_v1::{self, RiverXkbConfigV1};
use crate::protocol::xkb_config::river_xkb_keyboard_v1::{self, RiverXkbKeyboardV1};
use crate::protocol::xkb_config::river_xkb_keymap_v1::{self, RiverXkbKeymapV1};
use crate::wm::{
    Held, Id, LayerFocus, LibinputCaps, LibinputDevice, Mode, PointerAction, WlOutputEntry,
    WlSeatEntry, Wm, XkbKeyboard, EDGE_ALL,
};
use glue_common::ipc::Reply;
use glue_common::Action;
use wayland_client::protocol::wl_buffer::{self, WlBuffer};
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_region::WlRegion;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{delegate_noop, Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::WpCursorShapeDeviceV1;
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_manager_v1::WpCursorShapeManagerV1;
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

impl Dispatch<WlRegistry, ()> for Wm {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => match interface.as_str() {
                "river_window_manager_v1" => {
                    state.wm = Some(registry.bind(name, version.min(6), qh, ()));
                }
                "river_xkb_bindings_v1" => {
                    state.xkb_bindings = Some(registry.bind(name, version.min(3), qh, ()));
                }
                "river_layer_shell_v1" => {
                    state.layer_shell = Some(registry.bind(name, 1, qh, ()));
                }
                "river_xkb_config_v1" => {
                    state.xkb_config = Some(registry.bind(name, version.min(3), qh, ()));
                    state.rebuild_keymap();
                }
                "river_input_manager_v1" => {
                    state.input_manager = Some(registry.bind(name, version.min(2), qh, ()));
                }
                "river_libinput_config_v1" => {
                    state.libinput_config = Some(registry.bind(name, version.min(2), qh, ()));
                }
                "zwlr_output_manager_v1" => {
                    state.monitors.manager = Some(registry.bind(name, version.min(4), qh, ()));
                }
                "wl_compositor" => {
                    state.compositor = Some(registry.bind(name, version.min(4), qh, ()));
                }
                "wl_shm" => {
                    state.shm = Some(registry.bind(name, 1, qh, ()));
                }
                "wp_single_pixel_buffer_manager_v1" => {
                    state.single_pixel = Some(registry.bind(name, 1, qh, ()));
                }
                "wp_viewporter" => {
                    state.viewporter = Some(registry.bind(name, 1, qh, ()));
                }
                "wp_cursor_shape_manager_v1" => {
                    state.cursor_shapes = Some(registry.bind(name, 1, qh, ()));
                }
                "wl_seat" => {
                    let seat: WlSeat = registry.bind(name, version.min(5), qh, name);

                    state.wl_seats.push(WlSeatEntry {
                        name,
                        seat,
                        pointer: None,
                        shape_device: None,
                        deco_pointer: Default::default(),
                    });
                }
                "wl_output" => {
                    let output: WlOutput = registry.bind(name, version.min(4), qh, name);

                    state.wl_outputs.push(WlOutputEntry {
                        name,
                        output,
                        connector: None,
                        scale: 1,
                    });
                }
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                if let Some(pos) = state.wl_seats.iter().position(|e| e.name == name) {
                    let entry = state.wl_seats.remove(pos);

                    if let Some(dev) = entry.shape_device {
                        dev.destroy();
                    }

                    if let Some(p) = entry.pointer {
                        p.release();
                    }

                    entry.seat.release();
                }

                if let Some(pos) = state.wl_outputs.iter().position(|e| e.name == name) {
                    let entry = state.wl_outputs.remove(pos);

                    if entry.output.version() >= 3 {
                        entry.output.release();
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<RiverWindowManagerV1, ()> for Wm {
    fn event(
        state: &mut Self,
        _: &RiverWindowManagerV1,
        event: river_window_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use river_window_manager_v1::Event;

        match event {
            Event::Unavailable => {
                log::error!("river refused us: is another window manager already running?");
                state.running = false;
            }
            Event::Finished => state.running = false,
            Event::ManageStart => state.manage(),
            Event::RenderStart => state.render(),
            Event::Window { id } => state.add_window(id),
            Event::Output { id } => state.add_output(id),
            Event::Seat { id } => state.add_seat(id),
            _ => {}
        }
    }

    wayland_client::event_created_child!(Wm, RiverWindowManagerV1, [
        river_window_manager_v1::EVT_WINDOW_OPCODE => (RiverWindowV1, ()),
        river_window_manager_v1::EVT_OUTPUT_OPCODE => (RiverOutputV1, ()),
        river_window_manager_v1::EVT_SEAT_OPCODE => (RiverSeatV1, ()),
    ]);
}

/// Finding the model's ids for the proxies events arrive with.
impl Wm {
    fn window_id(&self, proxy: &RiverWindowV1) -> Option<Id> {
        self.windows
            .iter()
            .find(|w| w.proxy == *proxy)
            .map(|w| w.id)
    }

    fn seat_id(&self, proxy: &RiverSeatV1) -> Option<Id> {
        self.seats.iter().find(|s| s.proxy == *proxy).map(|s| s.id)
    }
}

impl Dispatch<RiverWindowV1, ()> for Wm {
    fn event(
        state: &mut Self,
        proxy: &RiverWindowV1,
        event: river_window_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use river_window_v1::Event;

        let Some(id) = state.window_id(proxy) else {
            return;
        };

        match event {
            Event::Closed => state.remove_window(id),
            Event::DimensionsHint {
                min_width,
                min_height,
                max_width,
                max_height,
            } => {
                if let Some(w) = state.window_mut(id) {
                    w.hints = (min_width, min_height, max_width, max_height);
                }
            }
            Event::Dimensions { width, height } => {
                if let Some(w) = state.window_mut(id) {
                    w.actual = Some((width, height));

                    // A floating window that resized itself keeps that size.
                    if w.placed
                        && w.mode == Mode::Floating
                        && !w.fullscreen
                        && w.resize_edges.is_none()
                    {
                        w.float.w = width;
                        w.float.h = height;
                    }
                }
            }
            Event::AppId { app_id } => {
                if let Some(w) = state.window_mut(id) {
                    w.app_id = app_id.unwrap_or_default();
                }
            }
            Event::Title { title } => {
                if let Some(w) = state.window_mut(id) {
                    w.title = title.unwrap_or_default();
                }
            }
            Event::Parent { parent } => {
                let parent = parent
                    .and_then(|p| state.window_id(&p))
                    .filter(|p| *p != id);

                // Dialogs live wherever their parent lives.
                let home = parent
                    .and_then(|p| state.window(p))
                    .map(|p| (p.output, p.workspace, p.sticky));

                if let Some(w) = state.window_mut(id) {
                    w.parent = parent;

                    if let (Some((output, workspace, sticky)), false) = (home, w.placed) {
                        w.output = output;
                        w.workspace = workspace;
                        w.sticky = sticky;
                    }
                }

                state.stack_dirty = true;

                if parent.is_some() {
                    state.raise(id);
                }
            }
            Event::PointerMoveRequested { seat } => {
                if let Some(seat) = state.seat_id(&seat) {
                    state.start_move(seat, id);
                }
            }
            Event::PointerResizeRequested { seat, edges } => {
                if let Some(seat) = state.seat_id(&seat) {
                    let bits = match edges {
                        WEnum::Value(e) => e.bits(),
                        WEnum::Unknown(b) => b,
                    };

                    state.start_resize(seat, id, Some(bits & EDGE_ALL));
                }
            }
            Event::DecorationHint { hint } => {
                use river_window_v1::DecorationHint;

                // Clients that draw their own title bar keep it: those that
                // cannot do otherwise, and those that ask for it (a browser
                // with its tabs in the title bar would end up with ours
                // stacked on top of its own). The rest get ours. The hint
                // can change while the window lives; manage_windows passes
                // the new choice on.
                if let Some(w) = state.window_mut(id) {
                    w.wants_titlebar = !matches!(
                        hint,
                        WEnum::Value(DecorationHint::OnlySupportsCsd | DecorationHint::PrefersCsd)
                    );
                }
            }
            Event::MaximizeRequested => {
                if let Some(w) = state.window_mut(id) {
                    w.mode = Mode::Maximized;
                }
            }
            Event::UnmaximizeRequested => {
                if let Some(w) = state.window_mut(id) {
                    if w.mode == Mode::Maximized {
                        w.mode = Mode::Floating;
                    }
                }
            }
            Event::FullscreenRequested { output } => {
                let wanted = output
                    .and_then(|o| state.outputs.iter().find(|x| x.proxy == o))
                    .map(|o| o.id);

                // With its floating geometry, or the window would come back
                // from fullscreen on the output it left while counting as
                // one of this output.
                if let Some(out) = wanted {
                    state.move_window_to_output(id, out);
                }

                if let Some(w) = state.window_mut(id) {
                    w.fullscreen = true;
                }
            }
            Event::ExitFullscreenRequested => {
                if let Some(w) = state.window_mut(id) {
                    w.fullscreen = false;
                }
            }
            Event::MinimizeRequested => state.queue_action(Action::Minimize, Some(id)),
            Event::UnreliablePid { unreliable_pid } => {
                if let Some(w) = state.window_mut(id) {
                    w.pid = unreliable_pid;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<RiverOutputV1, ()> for Wm {
    fn event(
        state: &mut Self,
        proxy: &RiverOutputV1,
        event: river_output_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use river_output_v1::Event;

        let Some(out) = state.outputs.iter_mut().find(|o| o.proxy == *proxy) else {
            return;
        };

        match event {
            Event::Removed => {
                let id = out.id;
                state.remove_output(id);
            }
            Event::WlOutput { name } => out.wl_name = Some(name),
            Event::Position { x, y } => {
                out.rect.x = x;
                out.rect.y = y;
            }
            Event::Dimensions { width, height } => {
                out.rect.w = width;
                out.rect.h = height;
            }
            _ => {}
        }
    }
}

impl Dispatch<RiverSeatV1, ()> for Wm {
    fn event(
        state: &mut Self,
        proxy: &RiverSeatV1,
        event: river_seat_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use river_seat_v1::Event;

        let Some(id) = state.seat_id(proxy) else {
            return;
        };

        match event {
            Event::Removed => state.remove_seat(id),
            Event::WlSeat { name } => {
                if let Some(s) = state.seat_mut(id) {
                    s.wl_name = Some(name);
                }
            }
            Event::PointerEnter { window } => {
                let win = state.window_id(&window);

                if let Some(s) = state.seat_mut(id) {
                    s.hovered = win;
                }
            }
            Event::PointerLeave => {
                if let Some(s) = state.seat_mut(id) {
                    s.hovered = None;
                }
            }
            Event::WindowInteraction { window } => {
                if let Some(win) = state.window_id(&window) {
                    state.focus_and_raise(win);
                }
            }
            Event::OpDelta { dx, dy } => state.op_delta(id, dx, dy),
            Event::OpRelease => state.op_release(id),
            Event::PointerPosition { x, y } => state.pointer_moved(id, x, y),
            _ => {}
        }
    }
}

impl Dispatch<RiverPointerBindingV1, (Id, PointerAction)> for Wm {
    fn event(
        state: &mut Self,
        _: &RiverPointerBindingV1,
        event: river_pointer_binding_v1::Event,
        data: &(Id, PointerAction),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let river_pointer_binding_v1::Event::Pressed = event {
            let (seat, action) = *data;

            let Some(window) = state.seat(seat).and_then(|s| s.hovered) else {
                return;
            };

            match action {
                PointerAction::Move => state.start_move(seat, window),
                PointerAction::Resize => state.start_resize(seat, window, None),
            }
        }
    }
}

impl Dispatch<RiverXkbBindingV1, (Held, Action)> for Wm {
    fn event(
        state: &mut Self,
        _: &RiverXkbBindingV1,
        event: river_xkb_binding_v1::Event,
        (held, action): &(Held, Action),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let river_xkb_binding_v1::Event::Pressed = event {
            state.queue_key_action(action.clone(), *held);
        }
    }
}

impl Dispatch<RiverXkbBindingsSeatV1, Id> for Wm {
    fn event(
        state: &mut Self,
        _: &RiverXkbBindingsSeatV1,
        event: river_xkb_bindings_seat_v1::Event,
        seat: &Id,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let river_xkb_bindings_seat_v1::Event::ModifiersUpdate { new, .. } = event {
            state.modifiers_changed(*seat, u32::from(new));
        }
    }
}

impl Dispatch<RiverLayerShellOutputV1, Id> for Wm {
    fn event(
        state: &mut Self,
        _: &RiverLayerShellOutputV1,
        event: river_layer_shell_output_v1::Event,
        output: &Id,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let river_layer_shell_output_v1::Event::NonExclusiveArea {
            x,
            y,
            width,
            height,
        } = event;

        if let Some(o) = state.output_mut(*output) {
            o.work = Some(Rect::new(x, y, width, height));
        }
    }
}

impl Dispatch<RiverLayerShellSeatV1, Id> for Wm {
    fn event(
        state: &mut Self,
        _: &RiverLayerShellSeatV1,
        event: river_layer_shell_seat_v1::Event,
        seat: &Id,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use river_layer_shell_seat_v1::Event;
        let focus = state.focus;

        // A popup of the panel that is open now holds a grab on the input,
        // which keeps the keyboard and the first click from the surface that
        // is about to be given them.
        if matches!(event, Event::FocusExclusive) && state.seat_mut(*seat).is_some() {
            state.ipc.broadcast(&Reply::Dismiss);

            // The keys go to that surface from here on, and the window
            // switcher would be in its way.
            state.end_focus_cycle();
        }

        let Some(s) = state.seat_mut(*seat) else {
            return;
        };

        match event {
            Event::FocusExclusive => s.layer_focus = LayerFocus::Exclusive,
            Event::FocusNonExclusive => {
                s.layer_focus = LayerFocus::NonExclusive;

                // Sending focus in this sequence would take it right back
                // from the layer surface, so pretend it is already sent.
                s.sent_focus = Some(focus);
            }
            Event::FocusNone => {
                s.layer_focus = LayerFocus::None;
                s.sent_focus = None;
            }
        }
    }
}

impl Dispatch<RiverXkbConfigV1, ()> for Wm {
    fn event(
        state: &mut Self,
        _: &RiverXkbConfigV1,
        event: river_xkb_config_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let river_xkb_config_v1::Event::XkbKeyboard { id } = event {
            state.keyboards.push(XkbKeyboard {
                proxy: id,
                configured: false,
            });

            state.configure_keyboards();
        }
    }

    wayland_client::event_created_child!(Wm, RiverXkbConfigV1, [
        river_xkb_config_v1::EVT_XKB_KEYBOARD_OPCODE => (RiverXkbKeyboardV1, ()),
    ]);
}

impl Dispatch<RiverXkbKeymapV1, ()> for Wm {
    fn event(
        state: &mut Self,
        proxy: &RiverXkbKeymapV1,
        event: river_xkb_keymap_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Results for a keymap that was already replaced do not matter.
        if state.keymap_pending.as_ref().map(|k| &k.proxy) != Some(proxy) {
            return;
        }

        match event {
            river_xkb_keymap_v1::Event::Success => state.keymap_result(true, None),
            river_xkb_keymap_v1::Event::Failure { error_msg } => {
                state.keymap_result(false, Some(error_msg))
            }
        }
    }
}

impl Dispatch<RiverXkbKeyboardV1, ()> for Wm {
    fn event(
        state: &mut Self,
        proxy: &RiverXkbKeyboardV1,
        event: river_xkb_keyboard_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use river_xkb_keyboard_v1::Event;

        match event {
            Event::Removed => {
                state.keyboards.retain(|k| k.proxy != *proxy);
                proxy.destroy();
            }
            Event::Layout { index, .. } => {
                // Only trust layout indexes of keyboards running our keymap.
                let ours = state
                    .keyboards
                    .iter()
                    .any(|k| k.proxy == *proxy && k.configured);

                if ours && (index as usize) < state.cfg.keyboard.layouts.len() {
                    state.layout = index;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<RiverInputManagerV1, ()> for Wm {
    fn event(
        state: &mut Self,
        _: &RiverInputManagerV1,
        event: river_input_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let river_input_manager_v1::Event::InputDevice { id } = event {
            id.set_repeat_info(
                state.cfg.keyboard.repeat_rate,
                state.cfg.keyboard.repeat_delay,
            );

            state.input_devices.push(id);
        }
    }

    wayland_client::event_created_child!(Wm, RiverInputManagerV1, [
        river_input_manager_v1::EVT_INPUT_DEVICE_OPCODE => (RiverInputDeviceV1, ()),
    ]);
}

impl Dispatch<RiverInputDeviceV1, ()> for Wm {
    fn event(
        state: &mut Self,
        proxy: &RiverInputDeviceV1,
        event: river_input_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let river_input_device_v1::Event::Removed = event {
            state.input_devices.retain(|d| d != proxy);
            proxy.destroy();
        }
    }
}

impl Dispatch<RiverLibinputConfigV1, ()> for Wm {
    fn event(
        state: &mut Self,
        _: &RiverLibinputConfigV1,
        event: river_libinput_config_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let river_libinput_config_v1::Event::LibinputDevice { id } = event {
            // A river that does not send `done` yet (version 1) never says
            // when a device has told everything: such a device is configured
            // as its abilities come in (see below).
            let ready = id.version() < 2;

            state.libinput_devices.push(LibinputDevice {
                proxy: id,
                caps: LibinputCaps::default(),
                ready,
            });
        }
    }

    wayland_client::event_created_child!(Wm, RiverLibinputConfigV1, [
        river_libinput_config_v1::EVT_LIBINPUT_DEVICE_OPCODE => (RiverLibinputDeviceV1, ()),
    ]);
}

impl Dispatch<RiverLibinputDeviceV1, ()> for Wm {
    fn event(
        state: &mut Self,
        proxy: &RiverLibinputDeviceV1,
        event: river_libinput_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use river_libinput_device_v1::Event;

        let Some(index) = state
            .libinput_devices
            .iter()
            .position(|d| d.proxy == *proxy)
        else {
            return;
        };

        let dev = &mut state.libinput_devices[index];

        // Whether an ability the settings go by was just told.
        let mut told = true;

        match event {
            Event::Removed => {
                state.libinput_devices.remove(index);
                proxy.destroy();
                return;
            }
            Event::TapSupport { finger_count } => dev.caps.tap = finger_count > 0,
            Event::NaturalScrollSupport { supported } => dev.caps.natural_scroll = supported != 0,
            Event::DwtSupport { supported } => dev.caps.dwt = supported != 0,
            // `done` is repeated after every change, including our own:
            // only the first one triggers configuration.
            Event::Done if !dev.ready => {
                dev.ready = true;
                state.apply_libinput(index);
                return;
            }
            _ => told = false,
        }

        // Without `done` to wait for, the settings follow each ability.
        if told && proxy.version() < 2 {
            state.apply_libinput(index);
        }
    }
}

impl Dispatch<WlSeat, u32> for Wm {
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        name: &u32,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            let Some(entry) = state.wl_seats.iter_mut().find(|e| e.name == *name) else {
                return;
            };

            if caps.contains(wl_seat::Capability::Pointer) {
                if entry.pointer.is_none() {
                    entry.pointer = Some(seat.get_pointer(qh, *name));
                }
            } else if let Some(pointer) = entry.pointer.take() {
                // The last pointing device went away, which leaves this
                // object dead for good: a mouse plugged in later needs a
                // new one, or title bars and resize grips stop reacting.
                if let Some(dev) = entry.shape_device.take() {
                    dev.destroy();
                }

                if pointer.version() >= 3 {
                    pointer.release();
                }

                entry.deco_pointer = Default::default();
            }
        }
    }
}

impl Dispatch<WlOutput, u32> for Wm {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        name: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(entry) = state.wl_outputs.iter_mut().find(|e| e.name == *name) else {
            return;
        };

        match event {
            wl_output::Event::Name { name: connector } => entry.connector = Some(connector),
            wl_output::Event::Scale { factor } => entry.scale = factor.max(1),
            _ => {}
        }
    }
}

/// The window manager's own pointer only ever enters its title bars.
impl Dispatch<WlPointer, u32> for Wm {
    fn event(
        state: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        seat: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_pointer::Event;

        match event {
            Event::Enter {
                surface,
                surface_x,
                surface_y,
                ..
            } => state.deco_pointer_enter(*seat, &surface, surface_x, surface_y),
            Event::Leave { .. } => state.deco_pointer_leave(*seat),
            Event::Motion {
                surface_x,
                surface_y,
                ..
            } => state.deco_pointer_motion(*seat, surface_x, surface_y),
            Event::Button {
                button,
                state: button_state,
                ..
            } => {
                let pressed = button_state == WEnum::Value(wl_pointer::ButtonState::Pressed);
                state.deco_pointer_button(*seat, button, pressed);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlBuffer, ShmBuffer> for Wm {
    fn event(
        _: &mut Self,
        buffer: &WlBuffer,
        event: wl_buffer::Event,
        _: &ShmBuffer,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // River has copied the pixels; a title bar never reuses a buffer.
        if let wl_buffer::Event::Release = event {
            buffer.destroy();
        }
    }
}

delegate_noop!(Wm: RiverXkbBindingsV1);
delegate_noop!(Wm: RiverLayerShellV1);
delegate_noop!(Wm: RiverNodeV1);
delegate_noop!(Wm: RiverShellSurfaceV1);
delegate_noop!(Wm: RiverDecorationV1);
delegate_noop!(Wm: RiverLibinputAccelConfigV1);
delegate_noop!(Wm: ignore RiverLibinputResultV1);
delegate_noop!(Wm: WlCompositor);
delegate_noop!(Wm: WlRegion);
delegate_noop!(Wm: WpViewporter);
delegate_noop!(Wm: WpViewport);
delegate_noop!(Wm: WpSinglePixelBufferManagerV1);
delegate_noop!(Wm: WpCursorShapeManagerV1);
delegate_noop!(Wm: WpCursorShapeDeviceV1);
delegate_noop!(Wm: ignore WlSurface);
delegate_noop!(Wm: ignore WlBuffer);
delegate_noop!(Wm: ignore WlShm);
delegate_noop!(Wm: WlShmPool);
