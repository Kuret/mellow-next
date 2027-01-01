//! A private xdg-shell compositor with an optional render node.
//! Each seat, output and selection lives inside one disposable process group.
mod graphics;
mod windows;
use crate::{Frame, Input, Size};
use anyhow::Result;
use smithay::wayland::dmabuf::DmabufState;
use smithay::{
    backend::{
        allocator::Fourcc,
        input::{Axis, AxisSource, ButtonState, KeyState},
        renderer::{
            Bind, Color32F, ExportMem, Frame as _, Offscreen, Renderer,
            element::{
                Kind,
                surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
            },
            pixman::PixmanRenderer,
            utils::{draw_render_elements, on_commit_buffer_handler, with_renderer_surface_state},
        },
    },
    delegate_compositor, delegate_data_device, delegate_output, delegate_seat, delegate_shm,
    delegate_viewporter, delegate_xdg_shell,
    desktop::{WindowSurfaceType, utils::under_from_surface_tree},
    input::{
        Seat, SeatHandler, SeatState,
        keyboard::FilterResult,
        pointer::{AxisFrame, ButtonEvent, CursorImageStatus, MotionEvent},
    },
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::{
        pixman::Image,
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            Client, DisplayHandle,
            backend::ClientData,
            protocol::{
                wl_buffer::WlBuffer, wl_output::WlOutput, wl_seat::WlSeat, wl_surface::WlSurface,
            },
        },
    },
    utils::{Point, Rectangle, SERIAL_COUNTER, Serial, Transform},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes,
            TraversalAction, with_states, with_surface_tree_downward,
        },
        output::{OutputHandler, OutputManagerState},
        selection::{
            SelectionHandler,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
            },
        },
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
        },
        shm::{ShmHandler, ShmState},
        viewporter::ViewporterState,
    },
};
use std::time::{Duration, Instant};

const HOLD: Duration = Duration::from_millis(20);

#[derive(Default)]
pub struct Connection(CompositorClientState);
impl ClientData for Connection {}

pub struct Scene {
    compositor: CompositorState,
    shell: XdgShellState,
    shm: ShmState,
    dmabuf: DmabufState,
    graphics: Option<Box<graphics::Graphics>>,
    seats: SeatState<Self>,
    data: DataDeviceState,
    seat: Seat<Self>,
    output: Output,
    surface: Option<ToplevelSurface>,
    windows: Option<windows::Windows>,
    size: Size,
    /// A client has new pixels.
    pub dirty: bool,
    /// A client asked when it may draw again.
    pub waiting: bool,
    /// Until then, a client can still be catching up with a new size.
    settling: Option<Instant>,
    /// No image before this moment, so the page can follow the new size.
    pub hold: Option<Instant>,
}

impl Scene {
    pub fn new(display: &DisplayHandle, size: Size) -> Result<Self> {
        let mut seats = SeatState::new();
        let mut seat = seats.new_wl_seat(display, "pane");
        seat.add_keyboard(Default::default(), 450, 25)?;
        seat.add_pointer();
        OutputManagerState::new_with_xdg_output::<Self>(display);
        ViewporterState::new::<Self>(display);
        let output = Output::new(
            "Mellow-1".into(),
            PhysicalProperties {
                size: (200, 150).into(),
                subpixel: Subpixel::Unknown,
                make: "Mellow".into(),
                model: "Pane".into(),
            },
        );
        output.create_global::<Self>(display);
        let mut scene = Self {
            compositor: CompositorState::new::<Self>(display),
            shell: XdgShellState::new::<Self>(display),
            shm: ShmState::new::<Self>(display, []),
            dmabuf: DmabufState::new(),
            graphics: None,
            seats,
            seat,
            output,
            size,
            dirty: false,
            waiting: false,
            settling: None,
            hold: None,
            data: DataDeviceState::new::<Self>(display),
            surface: None,
            windows: None,
        };
        scene.resize(size);
        Ok(scene)
    }

    /// GTK can show its new size around the page's previous layout. Hold on
    /// to the pace for a moment after a resize, and show the image again on
    /// any sign of life. A resize can also end where it began, and a static
    /// page then has no new pixels to offer.
    pub fn settle(&mut self) {
        self.dirty = true;
        self.waiting = true;
        let now = Instant::now();
        self.settling = Some(now + Duration::from_millis(1500));
        // A stream of resizes never pushes this back.
        self.hold.get_or_insert(now + HOLD);
    }

    pub fn settling(&self) -> bool {
        self.settling.is_some_and(|until| Instant::now() < until)
    }

    fn configure(&self, surface: &ToplevelSurface) {
        let size = self
            .windows
            .as_ref()
            .and_then(|windows| windows.extent(surface))
            .unwrap_or(self.size);
        Self::configure_size(surface, size);
    }

    fn configure_size(surface: &ToplevelSurface, size: Size) {
        surface.with_pending_state(|state| {
            state.size = Some(size.pair().into());
            state.states.set(xdg_toplevel::State::Activated);
            state.states.set(xdg_toplevel::State::Fullscreen);
        });
        surface.send_configure();
    }

    fn resize(&mut self, size: Size) {
        self.size = size;
        let mode = Mode {
            size: size.pair().into(),
            refresh: 60_000,
        };
        self.output.change_current_state(
            Some(mode),
            Some(Transform::Normal),
            None,
            Some((0, 0).into()),
        );
        self.output.set_preferred(mode);
        if let Some(surface) = self.surface.as_ref() {
            // Keep any pending frame callbacks alive. The client can wait
            // for one before rendering the new size. draw() discards stale
            // buffer sizes.
            self.configure(surface);
        }
    }

    pub fn input(&mut self, input: Input, time: u32) {
        if let Input::Resize(size) = input {
            if self.size != size {
                self.resize(size);
                self.settle();
            }
            return;
        }
        let Some(top) = self.surface.clone() else {
            return;
        };
        self.send_to(Some(top.wl_surface()), input, time);
    }

    fn send_to(&mut self, root: Option<&WlSurface>, input: Input, time: u32) {
        let serial = SERIAL_COUNTER.next_serial();
        let pointer = self.seat.get_pointer().unwrap();
        match input.without_wheel() {
            Input::Motion(x, y) => {
                let location = Point::from((x, y));
                let hit = root
                    .and_then(|surface| {
                        under_from_surface_tree(surface, location, (0, 0), WindowSurfaceType::ALL)
                    })
                    .map(|(surface, origin)| (surface, origin.to_f64()));
                pointer.motion(
                    self,
                    hit,
                    &MotionEvent {
                        location,
                        serial,
                        time,
                    },
                );
            }
            Input::Button(button, down) => {
                let state = if down {
                    ButtonState::Pressed
                } else {
                    ButtonState::Released
                };
                pointer.button(
                    self,
                    &ButtonEvent {
                        button,
                        state,
                        serial,
                        time,
                    },
                );
            }
            Input::Scroll(x, y) => {
                let scroll = AxisFrame::new(time)
                    .source(AxisSource::Continuous)
                    .value(Axis::Horizontal, x)
                    .value(Axis::Vertical, y);
                pointer.axis(self, scroll);
            }
            Input::Key(code, down) => {
                let state = if down {
                    KeyState::Pressed
                } else {
                    KeyState::Released
                };
                let keyboard = self.seat.get_keyboard().unwrap();
                keyboard.input::<(), _>(self, (code + 8).into(), state, serial, time, |_, _, _| {
                    FilterResult::Forward
                });
                return;
            }
            Input::Resize(_) | Input::Wheel(..) => unreachable!(),
        }
        pointer.frame(self);
    }

    pub fn draw(&mut self, renderer: &mut PixmanRenderer) -> Result<Option<Frame>> {
        self.dirty = false;
        let Some(top) = self.surface.as_ref() else {
            return Ok(None);
        };
        Self::compose(top, self.size, renderer)
    }

    /// Tell waiting clients to draw. This keeps the pace. Their pixels pass
    /// through as soon as they arrive.
    pub fn tick(&mut self, time: u32) {
        self.waiting = false;
        if let Some(windows) = &mut self.windows {
            windows.tick(time);
        } else if let Some(top) = &self.surface {
            Self::presented(top.wl_surface(), time);
        }
    }

    fn presented(surface: &WlSurface, time: u32) {
        with_surface_tree_downward(
            surface,
            (),
            |_, _, _| TraversalAction::DoChildren(()),
            |_, data, _| {
                for callback in data
                    .cached_state
                    .get::<SurfaceAttributes>()
                    .current()
                    .frame_callbacks
                    .drain(..)
                {
                    callback.done(time);
                }
            },
            |_, _, _| true,
        );
    }

    fn compose(
        top: &ToplevelSurface,
        extent: Size,
        renderer: &mut PixmanRenderer,
    ) -> Result<Option<Frame>> {
        let surface = top.wl_surface();
        let elements: Vec<WaylandSurfaceRenderElement<PixmanRenderer>> =
            render_elements_from_surface_tree(renderer, surface, (0, 0), 1., 1., Kind::Unspecified);
        let size = extent.pair().into();
        let damage = [Rectangle::from_size(size)];
        let format = Fourcc::Argb8888;
        let mut image: Image<'static, 'static> =
            renderer.create_buffer(format, extent.pair().into())?;
        let mut fb = renderer.bind(&mut image)?;
        let mut frame = renderer.render(&mut fb, size, Transform::Normal)?;
        frame.clear(Color32F::new(1., 1., 1., 1.), &damage)?;
        draw_render_elements(&mut frame, 1., &elements, &damage)?;
        let _ = frame.finish()?;
        // A native select menu can extend beyond the page by a few pixels.
        // Validate the root buffer for stale resizes and clip subsurfaces to
        // the page, including any overhanging menu shadows.
        let root = with_renderer_surface_state(surface, |state| state.surface_size()).flatten();
        if elements.is_empty() || root != Some(extent.pair().into()) {
            return Ok(None);
        }
        let mapping =
            renderer.copy_framebuffer(&fb, Rectangle::from_size(extent.pair().into()), format)?;
        let pixels = renderer.map_texture(&mapping)?.to_vec();
        Ok(Some(Frame {
            size: extent,
            pixels,
        }))
    }
}

impl XdgShellHandler for Scene {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.shell
    }
    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        if let Some(windows) = &mut self.windows {
            windows.add(&surface);
            self.configure(&surface);
            self.output.enter(surface.wl_surface());
            return;
        }
        if self.surface.is_some() {
            surface.send_close();
            return;
        }
        self.configure(&surface);
        self.output.enter(surface.wl_surface());
        let target = surface.wl_surface().clone();
        self.surface = Some(surface);
        self.seat.get_keyboard().unwrap().set_focus(
            self,
            Some(target),
            SERIAL_COUNTER.next_serial(),
        );
    }
    fn title_changed(&mut self, surface: ToplevelSurface) {
        if let Some(windows) = &mut self.windows {
            windows.bind(&surface);
        }
    }
    fn fullscreen_request(&mut self, surface: ToplevelSurface, _: Option<WlOutput>) {
        self.configure(&surface)
    }
    fn maximize_request(&mut self, surface: ToplevelSurface) {
        self.configure(&surface)
    }
    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        if let Some(windows) = &mut self.windows {
            windows.remove(&surface);
        }
        if self.surface.as_ref() == Some(&surface) {
            self.surface = None;
        }
    }
    fn new_popup(&mut self, surface: PopupSurface, _: PositionerState) {
        surface.send_popup_done();
    }
    fn reposition_request(&mut self, surface: PopupSurface, _: PositionerState, token: u32) {
        surface.send_repositioned(token);
    }
    fn grab(&mut self, _: PopupSurface, _: WlSeat, _: Serial) {}
}

impl CompositorHandler for Scene {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor
    }
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<Connection>().unwrap().0
    }
    fn commit(&mut self, surface: &WlSurface) {
        // A client that only asks for its next turn has no new pixels. Any
        // other commit can also move or remove a surface.
        let fresh = with_states(surface, |states| {
            let mut state = states.cached_state.get::<SurfaceAttributes>();
            let state = state.current();
            state.buffer.is_some() || state.frame_callbacks.is_empty()
        }) || self.settling();
        on_commit_buffer_handler::<Self>(surface);
        if let Some(windows) = &mut self.windows {
            windows.committed(surface, fresh);
        }
        self.dirty |= fresh;
        self.waiting = true;
    }
}
impl BufferHandler for Scene {
    fn buffer_destroyed(&mut self, _: &WlBuffer) {}
}
impl ShmHandler for Scene {
    fn shm_state(&self) -> &ShmState {
        &self.shm
    }
}
impl SeatHandler for Scene {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;
    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seats
    }
    fn cursor_image(&mut self, _: &Seat<Self>, _: CursorImageStatus) {}
}
impl OutputHandler for Scene {}
impl SelectionHandler for Scene {
    type SelectionUserData = ();
}
impl DataDeviceHandler for Scene {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data
    }
}
impl ClientDndGrabHandler for Scene {}
impl ServerDndGrabHandler for Scene {}

delegate_compositor!(Scene);
delegate_shm!(Scene);
delegate_seat!(Scene);
delegate_output!(Scene);
delegate_data_device!(Scene);
delegate_xdg_shell!(Scene);
delegate_viewporter!(Scene);
