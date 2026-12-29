mod clicks;
mod monitor;
mod reactions;
mod settings;
mod sprites;
mod tray;
mod windows;

use clicks::{Clicks, Reaction};
use pangocairo::{cairo, pango};
use reactions::{DIZZY_TIME, DogFrames, HARD_THROW, Impact, Music, Pose, bubble_motion, hop_shape};
use rustix::{
    event::{PollFd, PollFlags, poll},
    fs::{MemfdFlags, memfd_create},
};
use settings::Settings;
use sprites::{BOX, CLIMB, DANCE, DOG_X, HEIGHT, IDLE, PET, Pack, Pixel, SIT, SLEEP, WALK, WIDTH};
use std::{
    error::Error,
    fs::File,
    io::{self, Read, Write},
    os::fd::AsFd,
    path::Path,
    process::Child,
    sync::OnceLock,
    time::{Duration, Instant},
};
use tray::Action;
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer, wl_compositor, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool,
        wl_subcompositor, wl_subsurface, wl_surface,
    },
};
use wayland_protocols::{
    wp::cursor_shape::v1::client::{wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1},
    wp::fractional_scale::v1::client::{wp_fractional_scale_manager_v1, wp_fractional_scale_v1},
    wp::viewporter::client::{wp_viewport, wp_viewporter},
};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

const FRAME_TIME: Duration = Duration::from_millis(125);
const SLEEP_AFTER: Duration = Duration::from_secs(60);

const START_MARGIN: i32 = 12;
const WALK_STEP: i32 = 2;
const MOTION_TICK: Duration = Duration::from_millis(32);
const WALK_TICK: Duration = Duration::from_millis(62);
const DRAG_THRESHOLD: f64 = 4.0;
const FALL_TICK: Duration = Duration::from_millis(16);
const GRAVITY: f64 = 1_400.0; // Logical pixels per second squared.
const FLOOR_RESTITUTION: f64 = 0.44;
const WALL_RESTITUTION: f64 = 0.65;
const THROW_SPEED_LIMIT: f64 = 2_400.0;
const THROW_SAMPLE_MS: u32 = 100;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Position {
    x: i32,
    y: i32,
}

#[derive(Default)]
struct Movement {
    position: Position,
    limits: Position,
    pointer: (f64, f64),
    drag: Option<Drag>,
    walking_right: bool,
    facing_left: bool,
    gravity: bool,
    flight: Option<Flight>,
    ledge: Option<Ledge>,
    perch: Option<Perch>,
    impact: Impact,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Ledge {
    left: i32,
    right: i32,
    y: i32,
}

impl Ledge {
    fn climb_x(self, rightward: bool, y: i32, limit: i32) -> i32 {
        // Keep the paws on the edge, then move onto the sill.
        let overhang = (y - self.y).clamp(0, BOX as i32);
        if rightward {
            (self.left - overhang).max(0)
        } else {
            (self.right + overhang).min(limit)
        }
    }
}

enum Perch {
    Climbing,
    Sitting { offset: i32 },
}

struct Drag {
    pointer: (f64, f64),
    offset: (f64, f64),
    moved: bool,
    interrupted_flight: bool,
    sample: (u32, f64, f64),
    velocity: (f64, f64),
}

struct Flight {
    updated_at: Instant,
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    hard_throw: bool,
    bounces: usize,
}

impl Movement {
    fn resize(&mut self, width: u32, height: u32, first: bool) {
        let on_bottom = self.position.y == self.limits.y;
        self.limits = Position {
            x: (width as i32 - WIDTH as i32).max(0),
            y: (height as i32 - HEIGHT as i32).max(0),
        };
        self.position.x = if first {
            (self.limits.x - START_MARGIN).max(0)
        } else {
            self.position.x.min(self.limits.x)
        };
        self.position.y = if on_bottom {
            self.limits.y
        } else {
            self.position.y.min(self.limits.y)
        };
        if let Some(flight) = &mut self.flight {
            flight.x = flight.x.min(f64::from(self.limits.x));
            flight.y = if on_bottom && flight.vy == 0.0 {
                f64::from(self.limits.y)
            } else {
                flight.y.min(f64::from(self.limits.y))
            };
        }
    }

    fn press(&mut self, time: u32) {
        self.impact = Impact::default();
        self.drag = Some(Drag {
            pointer: self.pointer,
            offset: (
                self.pointer.0 - f64::from(self.position.x),
                self.pointer.1 - f64::from(self.position.y),
            ),
            moved: false,
            interrupted_flight: self.flight.take().is_some(),
            sample: (time, self.pointer.0, self.pointer.1),
            velocity: (0.0, 0.0),
        });
    }

    fn motion(&mut self, time: u32, x: f64, y: f64) {
        self.pointer = (x, y);
        if let Some(drag) = &mut self.drag {
            let (last_time, last_x, last_y) = drag.sample;
            let elapsed = time.wrapping_sub(last_time);
            if elapsed > 0 {
                drag.velocity = if elapsed <= THROW_SAMPLE_MS {
                    let rate = 1_000.0 / f64::from(elapsed);
                    ((x - last_x) * rate, (y - last_y) * rate)
                } else {
                    (0.0, 0.0)
                };
                drag.sample = (time, x, y);
            }
            drag.moved |= (x - drag.pointer.0).hypot(y - drag.pointer.1) >= DRAG_THRESHOLD;
            if drag.moved {
                self.perch = None;
                let next_x = ((x - drag.offset.0).round() as i32).clamp(0, self.limits.x);
                if next_x != self.position.x {
                    self.facing_left = next_x < self.position.x;
                }
                self.position.x = next_x;
                self.position.y = ((y - drag.offset.1).round() as i32).clamp(0, self.limits.y);
            }
        }
    }

    fn release(&mut self, time: u32, now: Instant) -> bool {
        let Some(drag) = self.drag.take() else {
            return false;
        };
        if drag.moved || drag.interrupted_flight {
            let (vx, vy) = if drag.moved && time.wrapping_sub(drag.sample.0) <= THROW_SAMPLE_MS {
                let speed = drag.velocity.0.hypot(drag.velocity.1);
                let scale = THROW_SPEED_LIMIT / speed.max(THROW_SPEED_LIMIT);
                (drag.velocity.0 * scale, drag.velocity.1 * scale)
            } else {
                (0.0, 0.0)
            };
            if let Some(edge) = self.ledge
                && (edge.left..=edge.right).contains(&self.position.x)
                && self.position.y.abs_diff(edge.y) <= 16
            {
                self.sit(edge);
            } else {
                self.start_flight(now, vx, vy);
            }
        }
        !drag.moved
    }

    fn set_gravity(&mut self, enabled: bool, now: Instant) {
        if self.gravity == enabled {
            return;
        }
        self.gravity = enabled;
        if enabled {
            self.start_flight(now, 0.0, 0.0);
        } else {
            self.flight = None;
        }
    }

    fn start_flight(&mut self, now: Instant, vx: f64, vy: f64) {
        if self.gravity && self.perch.is_none() {
            self.launch(now, vx, vy);
        }
    }

    fn launch(&mut self, now: Instant, vx: f64, vy: f64) {
        if self.drag.is_none() && (self.position.y < self.limits.y || vx != 0.0 || vy != 0.0) {
            if vx != 0.0 {
                self.facing_left = vx < 0.0;
            }
            self.flight = Some(Flight {
                updated_at: now,
                x: f64::from(self.position.x),
                y: f64::from(self.position.y),
                vx,
                vy,
                hard_throw: vx.hypot(vy) >= HARD_THROW,
                bounces: 0,
            });
        }
    }

    fn update_flight(&mut self, now: Instant) {
        let Some(flight) = &mut self.flight else {
            return;
        };
        let mut elapsed = now.duration_since(flight.updated_at).as_secs_f64().min(0.1);
        flight.updated_at = now;
        let right = f64::from(self.limits.x);
        let bottom = f64::from(self.limits.y);

        // Small steps keep collisions stable even when rendering stalls.
        while elapsed > 0.0 {
            let dt = elapsed.min(1.0 / 240.0);
            elapsed -= dt;
            flight.x += flight.vx * dt;
            if right == 0.0 {
                flight.x = 0.0;
                flight.vx = 0.0;
            } else if flight.x < 0.0 || flight.x > right {
                let edge = flight.x.clamp(0.0, right);
                flight.x = (edge - (flight.x - edge) * WALL_RESTITUTION).clamp(0.0, right);
                flight.vx *= -WALL_RESTITUTION;
                flight.bounces += 1;
            }

            let previous_y = flight.y;
            flight.y += (flight.vy + 0.5 * GRAVITY * dt) * dt;
            flight.vy += GRAVITY * dt;
            if let Some(edge) = self.ledge
                && previous_y < f64::from(edge.y)
                && flight.y >= f64::from(edge.y)
                && (edge.left..=edge.right).contains(&(flight.x.round() as i32))
            {
                self.position.x = flight.x.round() as i32;
                self.sit(edge);
                return;
            }
            if bottom == 0.0 {
                flight.y = 0.0;
                flight.vy = 0.0;
            } else if flight.y < 0.0 {
                flight.y = 0.0;
                flight.vy = flight.vy.max(0.0);
            } else if flight.y >= bottom {
                flight.y = bottom;
                self.impact.hit_floor(now, flight.vy);
                flight.vy = if flight.vy * FLOOR_RESTITUTION > 45.0 {
                    flight.bounces += 1;
                    -flight.vy * FLOOR_RESTITUTION
                } else {
                    0.0
                };
            }

            let grounded = flight.y == bottom && flight.vy == 0.0;
            let drag = if grounded { 5.0 } else { 0.35 };
            flight.vx *= (-drag * dt).exp();
            if grounded && flight.vx.abs() < 12.0 {
                flight.vx = 0.0;
                break;
            }
        }

        if flight.vx.abs() >= 12.0 {
            self.facing_left = flight.vx < 0.0;
        }
        self.position.x = flight.x.round() as i32;
        self.position.y = flight.y.round() as i32;
        if flight.y == bottom && flight.vy == 0.0 && flight.vx == 0.0 {
            if flight.hard_throw || flight.bounces >= 3 {
                self.impact.land(now);
            }
            self.flight = None;
        }
    }

    fn sit(&mut self, edge: Ledge) {
        self.flight = None;
        self.position.y = edge.y;
        self.perch = Some(Perch::Sitting {
            offset: self.position.x - edge.left,
        });
    }

    fn update_perch(&mut self, edge: Option<Ledge>, changed_window: bool, now: Instant) {
        self.ledge = edge;
        let Some(perch) = &self.perch else { return };
        let Some(edge) = edge.filter(|_| !changed_window) else {
            self.perch = None;
            self.launch(now, 0.0, 0.0);
            return;
        };
        match *perch {
            Perch::Climbing => {
                self.position.x = edge.climb_x(self.walking_right, self.position.y, self.limits.x);
            }
            Perch::Sitting { offset } => {
                self.position.x = (edge.left + offset).min(edge.right);
                self.position.y = edge.y;
            }
        }
    }

    fn can_walk(&self) -> bool {
        self.drag.is_none()
            && self.flight.is_none()
            && self.perch.is_none()
            && self.position.y == self.limits.y
            && self.limits.x > 0
    }

    fn walk(&mut self) {
        if matches!(self.perch, Some(Perch::Climbing))
            && let Some(edge) = self.ledge
        {
            self.position.y = (self.position.y - 5).max(edge.y);
            self.position.x = edge.climb_x(self.walking_right, self.position.y, self.limits.x);
            if self.position.y == edge.y {
                self.sit(edge);
            }
            return;
        }
        if !self.can_walk() {
            return;
        }
        if self.position.x == 0 {
            self.walking_right = true;
        } else if self.position.x == self.limits.x {
            self.walking_right = false;
        }
        let step = if self.walking_right {
            WALK_STEP
        } else {
            -WALK_STEP
        };
        self.facing_left = step < 0;
        let next = (self.position.x + step).clamp(0, self.limits.x);
        if let Some(edge) = self.ledge {
            let side = edge.climb_x(self.walking_right, self.position.y, self.limits.x);
            if self.position.x != side
                && (next.min(self.position.x)..=next.max(self.position.x)).contains(&side)
            {
                self.position.x = side;
                self.perch = Some(Perch::Climbing);
                return;
            }
        }
        self.position.x = next;
    }
}

#[derive(Default)]
struct State {
    size: Option<(u32, u32)>,
    output: Option<wl_output::WlOutput>,
    window: Option<windows::Window>,
    movement: Movement,
    closed: bool,
    pointer: Option<wl_pointer::WlPointer>,
    cursor_manager: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,
    cursor: Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,
    clicks: Clicks,
    sleeping: bool,
    pressed_while_sleeping: bool,
    last_interaction: Option<Instant>,
    music_reaction: Option<Music>,
    buffers_in_flight: usize,
    integer_scale: u32,
    fractional_scale: Option<u32>,
}

impl State {
    fn animation(&mut self, now: Instant, playing: bool) -> usize {
        let moving = self.movement.drag.is_some() || self.movement.flight.is_some();
        if moving || playing {
            self.last_interaction = Some(now);
        }
        if moving {
            IDLE
        } else if self.clicks.active(now).is_some() {
            PET
        } else if self.paused_reaction(now) || self.movement.impact.dizzy(now).is_some() {
            IDLE
        } else if matches!(self.movement.perch, Some(Perch::Climbing)) {
            CLIMB
        } else if playing {
            DANCE
        } else if self
            .last_interaction
            .is_some_and(|last| now.duration_since(last) >= SLEEP_AFTER)
        {
            SLEEP
        } else if self.movement.perch.is_some() {
            SIT
        } else if self.movement.can_walk() {
            WALK
        } else {
            IDLE
        }
    }

    fn paused_reaction(&self, now: Instant) -> bool {
        matches!(self.music_reaction, Some(Music::Paused(_)))
            && self
                .music_reaction
                .and_then(|reaction| reaction.visual(now))
                .is_some()
    }
}

delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_subcompositor::WlSubcompositor);
delegate_noop!(State: ignore wl_subsurface::WlSubsurface);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore zwlr_layer_shell_v1::ZwlrLayerShellV1);
delegate_noop!(State: ignore wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1);
delegate_noop!(State: ignore wp_viewporter::WpViewporter);
delegate_noop!(State: ignore wp_viewport::WpViewport);
delegate_noop!(State: ignore wp_cursor_shape_manager_v1::WpCursorShapeManagerV1);
delegate_noop!(State: ignore wp_cursor_shape_device_v1::WpCursorShapeDeviceV1);
delegate_noop!(State: ignore wayland_client::protocol::wl_region::WlRegion);

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
            && interface == "wl_output"
            && version >= 4
        {
            registry.bind::<wl_output::WlOutput, _, _>(name, 4, queue, OnceLock::<String>::new());
        }
    }
}

impl Dispatch<wl_output::WlOutput, OnceLock<String>> for State {
    fn event(
        _: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        name: &OnceLock<String>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name: output } = event {
            let _ = name.set(output);
        }
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_surface::WlSurface,
        event: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_surface::Event::PreferredBufferScale { factor } => {
                state.integer_scale = factor.max(1) as u32
            }
            wl_surface::Event::Enter { output } => state.output = Some(output),
            wl_surface::Event::Leave { output } if state.output.as_ref() == Some(&output) => {
                state.output = None
            }
            _ => {}
        }
    }
}

impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &wp_fractional_scale_v1::WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            state.fractional_scale = Some(scale.max(1));
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, ()> for State {
    fn event(
        state: &mut Self,
        layer: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                layer.ack_configure(serial);
                if width != 0 && height != 0 {
                    state.movement.resize(width, height, state.size.is_none());
                    state.size = Some((width, height));
                }
            }
            zwlr_layer_surface_v1::Event::Closed => state.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(capabilities),
        } = event
        {
            if capabilities.contains(wl_seat::Capability::Pointer) {
                if state.pointer.is_none() {
                    let pointer = seat.get_pointer(queue, ());
                    state.cursor = state
                        .cursor_manager
                        .as_ref()
                        .map(|manager| manager.get_pointer(&pointer, queue, ()));
                    state.pointer = Some(pointer);
                }
            } else if let Some(pointer) = state.pointer.take() {
                state.movement.drag = None;
                if let Some(cursor) = state.cursor.take() {
                    cursor.destroy();
                }
                if pointer.version() >= 3 {
                    pointer.release();
                }
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface_x,
                surface_y,
                ..
            } => {
                state.movement.pointer = (surface_x, surface_y);
                if let Some(cursor) = &state.cursor {
                    cursor.set_shape(serial, wp_cursor_shape_device_v1::Shape::Pointer);
                }
            }
            wl_pointer::Event::Button {
                button,
                time,
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                ..
            } => {
                state.last_interaction = Some(Instant::now());
                if button == 0x110 {
                    state.pressed_while_sleeping = state.sleeping;
                    state.movement.press(time);
                }
            }
            wl_pointer::Event::Button {
                button: 0x110,
                time,
                state: WEnum::Value(wl_pointer::ButtonState::Released),
                ..
            } => {
                let now = Instant::now();
                state.last_interaction = Some(now);
                if state.movement.release(time, now) {
                    state.clicks.click(now, state.pressed_while_sleeping);
                } else {
                    state.clicks = Clicks::default();
                }
            }
            wl_pointer::Event::Motion {
                time,
                surface_x,
                surface_y,
                ..
            } => {
                state.movement.motion(time, surface_x, surface_y);
            }
            wl_pointer::Event::Leave { .. } => state.movement.drag = None,
            _ => {}
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, bool> for State {
    fn event(
        state: &mut Self,
        buffer: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        animated: &bool,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            buffer.destroy();
            state.buffers_in_flight -= usize::from(*animated);
        }
    }
}

struct Surface {
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    surface: wl_surface::WlSurface,
    viewport: Option<wp_viewport::WpViewport>,
    parent: wl_surface::WlSurface,
    parent_viewport: Option<wp_viewport::WpViewport>,
    subsurface: wl_subsurface::WlSubsurface,
}

impl Surface {
    fn resize_parent(&self, width: u32, height: u32, queue: &QueueHandle<State>) -> io::Result<()> {
        let (width, height) = if let Some(viewport) = &self.parent_viewport {
            viewport.set_destination(width as i32, height as i32);
            (1, 1)
        } else {
            (width as i32, height as i32)
        };
        let stride = width * 4;
        let size = stride * height;
        let file = File::from(memfd_create("dog-companion-parent", MemfdFlags::CLOEXEC)?);
        file.set_len(size as u64)?;
        let pool = self.shm.create_pool(file.as_fd(), size, queue, ());
        let buffer = pool.create_buffer(
            0,
            width,
            height,
            stride,
            wl_shm::Format::Argb8888,
            queue,
            false,
        );
        pool.destroy();
        self.parent.attach(Some(&buffer), 0, 0);
        self.parent.damage(0, 0, width, height);
        Ok(())
    }

    fn draw(
        &self,
        dog: &[Pixel],
        message: Option<(&str, Duration, bool)>,
        pose: &Pose,
        flip: bool,
        state: &State,
        queue: &QueueHandle<State>,
    ) -> io::Result<()> {
        let mut pixels = vec![[0; 4]; WIDTH * HEIGHT];
        if let Some((message, elapsed, floating)) = message {
            draw_bubble(&mut pixels, message, elapsed, floating)?;
        }
        let region = self.compositor.create_region(queue, ());
        let position = &state.movement.position;
        let mut top = None;
        for (y, row) in dog.as_chunks::<BOX>().0.iter().enumerate() {
            if row.iter().all(|pixel| pixel[3] == 0) {
                continue;
            }
            top.get_or_insert(y);
            let start = y * WIDTH + DOG_X;
            for (pixel, &dog_pixel) in pixels[start..start + BOX].iter_mut().zip(row) {
                if dog_pixel[3] != 0 {
                    *pixel = dog_pixel;
                }
            }
            let mut x = 0;
            while x < BOX {
                if row[x][3] < 64 {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < BOX && row[x][3] >= 64 {
                    x += 1;
                }
                region.add(
                    position.x + (DOG_X + start) as i32,
                    position.y + y as i32,
                    (x - start) as i32,
                    1,
                );
            }
        }
        if let Some(top) = top {
            pose.draw_cues(&mut pixels, top, flip);
        }
        let fractional = state.fractional_scale.filter(|_| self.viewport.is_some());
        let scale = fractional.unwrap_or(state.integer_scale * 120) as usize;
        let width = (WIDTH * scale + 60) / 120;
        let height = (HEIGHT * scale + 60) / 120;
        let size = width * height * 4;
        let mut bytes = Vec::with_capacity(size);
        for y in 0..height {
            for x in 0..width {
                let [r, g, b, a] = pixels[y * HEIGHT / height * WIDTH + x * WIDTH / width];
                let premultiply = |component| (u32::from(component) * u32::from(a) + 127) / 255;
                let argb = u32::from(a) << 24
                    | premultiply(r) << 16
                    | premultiply(g) << 8
                    | premultiply(b);
                bytes.extend(argb.to_ne_bytes());
            }
        }
        let mut file = File::from(memfd_create("dog-companion", MemfdFlags::CLOEXEC)?);
        file.write_all(&bytes)?;
        let pool = self.shm.create_pool(file.as_fd(), size as i32, queue, ());
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            (width * 4) as i32,
            wl_shm::Format::Argb8888,
            queue,
            true,
        );
        pool.destroy();
        if let Some(viewport) = &self.viewport {
            viewport.set_destination(WIDTH as i32, HEIGHT as i32);
        }
        if self.surface.version() >= 3 {
            self.surface.set_buffer_scale(if fractional.is_some() {
                1
            } else {
                state.integer_scale as i32
            });
        }
        self.parent.set_input_region(Some(&region));
        region.destroy();
        self.surface.attach(Some(&buffer), 0, 0);
        self.surface.damage(0, 0, WIDTH as i32, HEIGHT as i32);
        self.subsurface.set_position(position.x, position.y);
        self.surface.commit();
        self.parent.commit();
        Ok(())
    }
}

fn draw_bubble(
    pixels: &mut [Pixel],
    message: &str,
    elapsed: Duration,
    floating: bool,
) -> io::Result<()> {
    const INK: Pixel = [51, 34, 41, 255];
    const PAPER: Pixel = [255, 246, 222, 255];
    const PADDING: usize = 6;
    const TEXT_WIDTH: usize = WIDTH - 2 * PADDING;
    const TEXT_HEIGHT: usize = 19;
    let text =
        cairo::ImageSurface::create(cairo::Format::Rgb24, TEXT_WIDTH as i32, TEXT_HEIGHT as i32)
            .map_err(io::Error::other)?;
    let context = cairo::Context::new(&text).map_err(io::Error::other)?;
    let layout = pangocairo::functions::create_layout(&context);
    let mut font = pango::FontDescription::from_string("Monospace Bold");
    font.set_absolute_size(13.0 * f64::from(pango::SCALE));
    layout.set_font_description(Some(&font));
    layout.set_single_paragraph_mode(true);
    layout.set_text(message);
    let (ink, logical) = layout.pixel_extents();
    let text_left = ink.x().min(logical.x());
    let text_right = (ink.x() + ink.width()).max(logical.x() + logical.width());
    let text_width = (text_right - text_left) as usize;
    let visible_width = text_width.min(TEXT_WIDTH);
    let offset = scroll_offset(text_width - visible_width, elapsed);
    let set_color = |[r, g, b, _]: Pixel| {
        context.set_source_rgb(
            f64::from(r) / 255.0,
            f64::from(g) / 255.0,
            f64::from(b) / 255.0,
        );
    };
    set_color(PAPER);
    context.paint().map_err(io::Error::other)?;
    set_color(INK);
    let text_y = (TEXT_HEIGHT as f64 - f64::from(ink.height())) / 2.0 - f64::from(ink.y());
    context.move_to(-f64::from(text_left) - offset as f64, text_y.round());
    pangocairo::functions::show_layout(&context, &layout);
    context.status().map_err(io::Error::other)?;

    let (shift, drop, opacity) = if floating {
        bubble_motion(message, elapsed)
    } else {
        (0, 0, 1.0)
    };
    let mut put = |x: usize, y: usize, mut color: Pixel| {
        if let Some(x) = x.checked_sub(shift) {
            color[3] = (f64::from(color[3]) * opacity).round() as u8;
            pixels[(y + drop) * WIDTH + x] = color;
        }
    };
    let length = visible_width + 2 * PADDING;
    let left = WIDTH - length;
    let tail = (left + 3).clamp(WIDTH - 40, WIDTH - 11);
    for y in 0..23 {
        for x in 0..length {
            if (y == 0 || y == 22) && (x == 0 || x == length - 1) {
                continue;
            }
            let color = if y <= 1 || y >= 21 || x <= 1 || x >= length - 2 {
                INK
            } else {
                PAPER
            };
            put(left + x, y, color);
        }
    }
    for y in 0..8 {
        for x in 0..11 - y {
            let color = if x == 0 || x == 10 - y || y == 7 {
                INK
            } else {
                PAPER
            };
            put(tail + x, 21 + y, color);
        }
    }
    let stride = text.stride() as usize;
    text.with_data(|data| {
        for (y, row) in data.chunks_exact(stride).enumerate() {
            for (x, &rgb) in row
                .as_chunks::<4>()
                .0
                .iter()
                .take(visible_width)
                .enumerate()
            {
                let [_, r, g, b] = u32::from_ne_bytes(rgb).to_be_bytes();
                put(left + PADDING + x, y + 2, [r, g, b, 255]);
            }
        }
    })
    .map_err(io::Error::other)
}

fn scroll_offset(overflow: usize, elapsed: Duration) -> usize {
    if overflow == 0 {
        return 0;
    }
    // Move at 16 logical pixels per second and pause for a second at each end.
    let phase = (elapsed.as_millis() / FRAME_TIME.as_millis() * 2) as usize % (2 * overflow + 32);
    phase
        .saturating_sub(16)
        .min(overflow)
        .min(2 * overflow + 32 - phase)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grounded_dog_tracks_late_panel_changes() {
        let mut movement = Movement::default();
        movement.resize(1920, 1080, true);
        let floor = movement.position.y;
        movement.resize(1920, 1030, false);
        assert_eq!(movement.position.y, floor - 50);
        assert_eq!(movement.position.y + HEIGHT as i32, 1030);
        movement.resize(1920, 1080, false);
        assert_eq!(movement.position.y, floor);
    }

    #[test]
    fn animation_priority_and_sleep_timeout() {
        let start = Instant::now();
        let mut state = State {
            last_interaction: Some(start),
            ..State::default()
        };
        state.movement.limits.x = 100;
        assert_eq!(state.animation(start, false), WALK);

        let nap = start + SLEEP_AFTER;
        assert_eq!(state.animation(nap, false), SLEEP);
        assert_eq!(state.animation(nap, true), DANCE);
        assert_eq!(state.animation(nap + FRAME_TIME, false), WALK);

        let nap = nap + SLEEP_AFTER;
        assert_eq!(state.animation(nap, false), SLEEP);
        state.clicks.click(nap, true);
        assert_eq!(state.animation(nap, true), PET);
        state.movement.press(0);
        assert_eq!(state.animation(nap, true), IDLE);
        state.movement.drag = None;
        state.movement.gravity = true;
        state.movement.start_flight(nap, 100.0, 0.0);
        assert_eq!(state.animation(nap, true), IDLE);
    }

    #[test]
    fn dizzy_starts_only_after_qualifying_flights_settle() {
        let start = Instant::now();
        for (height, speed, dizzy) in [(20, 0.0, false), (400, 0.0, true), (20, 1400.0, true)] {
            let mut movement = Movement {
                limits: Position { x: 1000, y: height },
                gravity: true,
                ..Movement::default()
            };
            movement.start_flight(start, speed, 0.0);
            assert!(movement.impact.dizzy(start).is_none());
            let landed = (1..1000)
                .map(|step| start + Duration::from_millis(step * 16))
                .find(|&now| {
                    movement.update_flight(now);
                    movement.flight.is_none()
                })
                .unwrap();
            assert_eq!(movement.impact.dizzy(landed).is_some(), dizzy);
            assert!(
                movement
                    .impact
                    .dizzy(landed + Duration::from_millis(2500))
                    .is_none()
            );
        }
    }

    #[test]
    fn walking_turns_at_both_edges() {
        let mut movement = Movement::default();
        movement.resize(WIDTH as u32 + 20, HEIGHT as u32 + 50, true);
        assert_eq!(movement.position.x, 8);
        for _ in 0..8 / WALK_STEP {
            movement.walk();
        }
        assert_eq!(movement.position.x, 0);
        assert!(movement.facing_left);
        movement.walk();
        assert_eq!(movement.position.x, WALK_STEP);
        assert!(!movement.facing_left);
        movement.position.x = movement.limits.x;
        movement.walk();
        assert_eq!(movement.position.x, movement.limits.x - WALK_STEP);
        assert!(movement.facing_left);
        assert_eq!(movement.position.y, movement.limits.y);
    }

    #[test]
    fn dragging_preserves_grab_offset_and_distinguishes_clicks() {
        let mut movement = Movement::default();
        movement.resize(800, 600, true);
        movement.motion(0, 700.0, 550.0);
        movement.press(0);
        let initial = movement.position;
        movement.walk();
        movement.motion(0, 702.0, 551.0);
        assert!(movement.position == initial);
        assert!(movement.release(0, Instant::now()));

        movement.press(0);
        movement.motion(0, 682.0, 521.0);
        assert_eq!(movement.position.x, initial.x - 20);
        assert_eq!(movement.position.y, initial.y - 30);
        movement.motion(0, -100.0, -100.0);
        assert_eq!(movement.position.x, 0);
        assert_eq!(movement.position.y, 0);
        assert!(!movement.release(0, Instant::now()));
        assert!(movement.flight.is_none());
        movement.walk();
        assert_eq!(movement.position.x, 0);
    }

    #[test]
    fn paused_drag_drops_without_horizontal_momentum() {
        let mut movement = Movement {
            gravity: true,
            ..Movement::default()
        };
        movement.resize(800, 600, true);
        let now = Instant::now();
        movement.motion(0, 700.0, 550.0);
        movement.press(0);
        movement.motion(50, 650.0, 350.0);
        let dropped = movement.position;
        assert!(!movement.release(200, now));
        movement.update_flight(now + Duration::from_millis(100));
        assert!(movement.position.y > dropped.y);
        assert_eq!(movement.position.x, dropped.x);
        assert!(movement.facing_left);
    }

    #[test]
    fn fast_release_throws_and_bounces_off_both_walls() {
        for direction in [-1.0, 1.0] {
            let mut movement = Movement {
                gravity: true,
                ..Movement::default()
            };
            movement.resize(800, 600, true);
            movement.position.x = if direction < 0.0 {
                40
            } else {
                movement.limits.x - 40
            };
            let now = Instant::now();
            movement.motion(0, 400.0, 550.0);
            movement.press(10);
            movement.motion(30, 400.0 + direction * 30.0, 530.0);
            assert!(!movement.release(31, now));
            let released = movement.position;
            let flight = movement.flight.as_ref().unwrap();
            assert!(flight.vx * direction > 0.0);
            assert_eq!(movement.facing_left, direction < 0.0);
            assert!(flight.vy < 0.0);
            movement.update_flight(now + Duration::from_millis(40));
            let flight = movement.flight.as_ref().unwrap();
            assert!(flight.vx * direction < 0.0);
            assert_eq!(movement.facing_left, direction > 0.0);
            assert!(flight.vx.abs() < 1_000.0);
            assert!(movement.position.y < released.y);
        }
    }

    #[test]
    fn enabling_gravity_falls_immediately_and_higher_drops_bounce_higher() {
        let bounce_speed = |height| {
            let mut movement = Movement::default();
            movement.resize(800, 600, true);
            movement.position.y = movement.limits.y - height;
            let now = Instant::now();
            movement.set_gravity(true, now);
            assert!(movement.flight.is_some());
            let mut rebound = None;
            for step in 1..=240 {
                movement.update_flight(now + Duration::from_millis(8 * step));
                if let Some(flight) = &movement.flight
                    && flight.vy < 0.0
                {
                    rebound.get_or_insert(-flight.vy);
                }
            }
            assert!(movement.can_walk());
            rebound.unwrap()
        };
        assert!(bounce_speed(200) > bounce_speed(40));
    }

    #[test]
    fn climbs_sits_follows_and_leaves_the_window() {
        let now = Instant::now();
        let mut dog = Movement::default();
        dog.resize(800, 600, true);
        let edge = Ledge {
            left: 100,
            right: 350,
            y: 120,
        };
        dog.update_perch(Some(edge), false, now);
        for _ in 0..200 {
            dog.walk();
        }
        assert!(matches!(dog.perch, Some(Perch::Sitting { .. })));
        assert_eq!((dog.position.x, dog.position.y), (350, 120));
        let moved = Ledge {
            left: 130,
            right: 320,
            y: 90,
        };
        dog.update_perch(Some(moved), false, now);
        assert_eq!((dog.position.x, dog.position.y), (320, 90));
        let later = now + Duration::from_secs(120);
        dog.update_perch(Some(moved), false, later);
        assert!(matches!(dog.perch, Some(Perch::Sitting { .. })));
        assert!(dog.flight.is_none());
        dog.update_perch(None, true, later);
        assert!(dog.perch.is_none() && dog.flight.is_some());
        assert!(!dog.gravity);
        assert!(!sprites::bundled()[SIT].is_empty());
    }

    #[test]
    fn window_drop_and_drag_interrupt_climbing() {
        let now = Instant::now();
        let mut dog = Movement::default();
        dog.resize(800, 600, true);
        let edge = Ledge {
            left: 100,
            right: 350,
            y: 120,
        };
        dog.update_perch(Some(edge), false, now);
        dog.position.x = edge.right + BOX as i32 + WALK_STEP;
        dog.walk();
        dog.walk();
        assert!(matches!(dog.perch, Some(Perch::Climbing)));
        let mut state = State {
            movement: dog,
            ..State::default()
        };
        assert_eq!(state.animation(now, true), CLIMB);
        let mut dog = state.movement;
        dog.press(0);
        dog.motion(50, -150.0, -330.0);
        dog.release(200, now);
        assert!(matches!(dog.perch, Some(Perch::Sitting { .. })));
        dog.update_perch(None, true, now);
        assert!(dog.flight.is_some());
        dog.flight = None;
        dog.position.y = 90;
        dog.update_perch(Some(edge), false, now);
        dog.set_gravity(true, now);
        for tick in 1..=4 {
            dog.update_flight(now + Duration::from_millis(tick * 100));
        }
        assert_eq!(dog.position.y, edge.y);
        assert!(dog.perch.is_some() && dog.flight.is_none());
    }

    #[test]
    fn long_bubble_scrolls_and_clips_text() {
        let title = "Zażółć gęślą jaźń — długi tytuł do przewinięcia";
        let mut start = vec![[0; 4]; WIDTH * HEIGHT];
        let mut scrolled = start.clone();
        draw_bubble(&mut start, title, Duration::ZERO, false).unwrap();
        draw_bubble(&mut scrolled, title, Duration::from_secs(2), false).unwrap();
        assert_ne!(start, scrolled);
        for y in 2..21 {
            assert_eq!(start[y * WIDTH], scrolled[y * WIDTH]);
            assert_eq!(start[(y + 1) * WIDTH - 1], scrolled[(y + 1) * WIDTH - 1]);
        }
        let seconds = Duration::from_secs;
        assert_eq!(scroll_offset(16, seconds(1)), 0);
        assert_eq!(scroll_offset(16, seconds(2)), 16);
        assert_eq!(scroll_offset(16, seconds(3)), 16);
        assert_eq!(scroll_offset(16, seconds(4)), 0);
        assert_eq!(scroll_offset(0, seconds(10)), 0);
    }

    #[test]
    fn bubble_renders_polish_letters() {
        let render = |text| {
            let mut pixels = vec![[0; 4]; WIDTH * HEIGHT];
            draw_bubble(&mut pixels, text, Duration::ZERO, false).unwrap();
            pixels
        };
        let question_mark = render("?");
        for (letter, base) in [
            ("ą", "a"),
            ("ć", "c"),
            ("ę", "e"),
            ("ł", "l"),
            ("ń", "n"),
            ("ó", "o"),
            ("ś", "s"),
            ("ź", "z"),
            ("ż", "z"),
        ] {
            let rendered = render(letter);
            assert_ne!(rendered, question_mark, "{letter}");
            assert_ne!(rendered, render(base), "{letter}");
        }
        assert_eq!(render("ó"), render("o\u{301}"));
    }
}

fn run(
    mut pack: Pack,
    mut settings: Settings,
    mut saved_sprites: Option<std::path::PathBuf>,
) -> Result<(), Box<dyn Error>> {
    let connection = Connection::connect_to_env()
        .map_err(|error| format!("cannot connect to Wayland: {error}"))?;
    let (globals, mut events) = registry_queue_init::<State>(&connection)?;
    let queue = events.handle();
    for global in globals.contents().clone_list() {
        if global.interface == "wl_output" && global.version >= 4 {
            globals.registry().bind::<wl_output::WlOutput, _, _>(
                global.name,
                4,
                &queue,
                OnceLock::<String>::new(),
            );
        }
    }
    let shell: zwlr_layer_shell_v1::ZwlrLayerShellV1 = globals.bind(&queue, 1..=4, ())
        .map_err(|_| "Wayland layer shell unavailable. Run dog-companion in a Plasma Wayland session with layer-shell support.")?;
    let compositor: wl_compositor::WlCompositor = globals.bind(&queue, 3..=6, ())?;
    let surface = compositor.create_surface(&queue, ());
    let parent = compositor.create_surface(&queue, ());
    let subcompositor: wl_subcompositor::WlSubcompositor = globals.bind(&queue, 1..=1, ())?;
    let subsurface = subcompositor.get_subsurface(&surface, &parent, &queue, ());
    let empty_region = compositor.create_region(&queue, ());
    surface.set_input_region(Some(&empty_region));
    empty_region.destroy();

    // Keep pointer coordinates stable while the synchronized child moves.
    let layer = shell.get_layer_surface(
        &parent,
        None,
        zwlr_layer_shell_v1::Layer::Top,
        "dog-companion".into(),
        &queue,
        (),
    );
    use zwlr_layer_surface_v1::Anchor;
    layer.set_size(0, 0);
    layer.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
    // Respect panel reservations even when Plasma starts after the dog.
    layer.set_exclusive_zone(0);
    layer.set_keyboard_interactivity(zwlr_layer_surface_v1::KeyboardInteractivity::None);

    let viewporter = globals
        .bind::<wp_viewporter::WpViewporter, _, _>(&queue, 1..=1, ())
        .ok();
    let scale_manager = globals
        .bind::<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, _, _>(&queue, 1..=1, ())
        .ok();
    let viewport = viewporter
        .as_ref()
        .map(|manager| manager.get_viewport(&surface, &queue, ()));
    let parent_viewport = viewporter
        .as_ref()
        .map(|manager| manager.get_viewport(&parent, &queue, ()));
    let _fractional = viewport
        .as_ref()
        .and(scale_manager.as_ref())
        .map(|manager| manager.get_fractional_scale(&surface, &queue, ()));
    let mut state = State {
        movement: Movement {
            gravity: settings.gravity,
            ..Movement::default()
        },
        integer_scale: 1,
        cursor_manager: globals.bind(&queue, 1..=1, ()).ok(),
        ..State::default()
    };
    let _seat: wl_seat::WlSeat = globals.bind(&queue, 1..=9, ())?;
    let surface = Surface {
        compositor,
        shm: globals.bind(&queue, 1..=1, ())?,
        surface,
        viewport,
        parent,
        parent_viewport,
        subsurface,
    };
    surface.parent.commit();

    let checks = |settings: &Settings| {
        [
            settings.cpu.enabled,
            settings.ram.enabled,
            settings.music,
            settings.gravity,
        ]
    };
    let (tray_updates, tray_actions) = tray::start(checks(&settings));
    let mut dialog = SettingsDialog::default();
    let tracker = windows::Tracker::start()?;
    let playback_updates = monitor::start_player_poll();
    let mut playback = monitor::Playback::default();
    let mut last_track = None;
    let mut monitor = monitor::Monitor::default();
    monitor.configure(&settings);
    let mut sample_at = Instant::now();
    state.last_interaction = Some(sample_at);
    let mut draw_at = sample_at;
    let mut walk_at = sample_at;
    let mut animation_since = sample_at;
    let mut title_since = sample_at;
    let mut previous = IDLE;
    let mut last_pet = None;
    let mut parent_size = None;
    let mut drawn_position = None;
    let mut drawn_flight = false;
    let mut dog_frames = DogFrames::new();
    let mut lean = 0.0;
    let mut last_draw = sample_at;
    while !state.closed {
        events.dispatch_pending(&mut state)?;
        if state.closed {
            break;
        }
        let mut updated = settings.clone();
        for action in tray_actions.try_iter() {
            match action {
                Action::Cpu => updated.cpu.enabled = !updated.cpu.enabled,
                Action::Ram => updated.ram.enabled = !updated.ram.enabled,
                Action::Music => updated.music = !updated.music,
                Action::Gravity => updated.gravity = !updated.gravity,
                Action::Settings => dialog.open(&updated),
                Action::Exit => state.closed = true,
            }
        }
        if state.closed {
            break;
        }
        if let Some((initial, edited)) = dialog.take_result() {
            if initial.cpu.enabled != edited.cpu.enabled {
                updated.cpu.enabled = edited.cpu.enabled;
            }
            if initial.ram.enabled != edited.ram.enabled {
                updated.ram.enabled = edited.ram.enabled;
            }
            if initial.music != edited.music {
                updated.music = edited.music;
            }
            if initial.gravity != edited.gravity {
                updated.gravity = edited.gravity;
            }
            updated.cpu.high = edited.cpu.high;
            updated.cpu.low = edited.cpu.low;
            updated.ram.high = edited.ram.high;
            updated.ram.low = edited.ram.low;
            if initial.sprites != edited.sprites {
                match load_pack(edited.sprites.as_deref()) {
                    Ok(new_pack) => {
                        pack = new_pack;
                        saved_sprites = edited.sprites.clone();
                        updated.sprites = edited.sprites;
                    }
                    Err(error) => eprintln!("dog-companion: {error}"),
                }
            }
        }
        if updated != settings {
            let persisted = Settings {
                sprites: saved_sprites.clone(),
                ..updated.clone()
            };
            if let Err(error) = persisted.save() {
                eprintln!("dog-companion: cannot save settings: {error}");
            }
            monitor.configure(&updated);
            state.movement.set_gravity(updated.gravity, Instant::now());
            let _ = tray_updates.send(checks(&updated));
            settings = updated;
        }
        let now = Instant::now();
        let mut changed_window = false;
        if let Some(window) = tracker.latest() {
            changed_window = state.window.as_ref().map(|w| &w.id) != window.as_ref().map(|w| &w.id);
            state.window = window;
        }
        let edge = state.window.as_ref().and_then(|window| {
            let name = state.output.as_ref()?.data::<OnceLock<String>>()?.get()?;
            if name != &window.output {
                return None;
            }
            window.ledge(state.movement.limits)
        });
        state.movement.update_perch(edge, changed_window, now);
        state.movement.update_flight(now);
        for update in playback_updates.try_iter() {
            if update.playing || playback.playing {
                state.last_interaction = Some(now);
            }
            if update.playing {
                if !playback.playing || (update.title.is_some() && update.title != last_track) {
                    title_since = now;
                }
                if update.title.is_some() && update.title != last_track {
                    last_track.clone_from(&update.title);
                    state.music_reaction = Some(Music::Hop(now));
                } else if matches!(state.music_reaction, Some(Music::Paused(_))) {
                    state.music_reaction = None;
                }
            } else if playback.playing && update.paused {
                state.music_reaction = Some(Music::Paused(now));
            } else if !update.paused {
                last_track = None;
                state.music_reaction = None;
            }
            playback = update;
        }
        let animation = state.animation(now, playback.playing);
        let click = state.clicks.active(now).filter(|_| animation == PET);
        let animation_changed = animation != previous || click != last_pet;
        if now >= sample_at {
            monitor.poll(now);
            sample_at = now + Duration::from_secs(1);
        }
        let music = state
            .music_reaction
            .filter(|reaction| match reaction {
                Music::Hop(_) => animation == DANCE,
                Music::Paused(_) => {
                    animation == IDLE
                        && state.movement.flight.is_none()
                        && state.movement.drag.is_none()
                }
            })
            .and_then(|reaction| reaction.visual(now));
        let flying = state.movement.flight.is_some();
        let landed = drawn_flight
            && !flying
            && state.movement.drag.is_none()
            && state.movement.position.y == state.movement.limits.y;
        if let Some((width, height)) = state.size
            && state.buffers_in_flight < 3
            && (now >= draw_at
                || parent_size != state.size
                || animation_changed
                || landed
                || drawn_position != Some(state.movement.position))
        {
            if parent_size != state.size {
                surface.resize_parent(width, height, &queue)?;
                parent_size = state.size;
            } else if matches!(animation, WALK | CLIMB)
                && now >= walk_at
                && (animation == CLIMB || drawn_position == Some(state.movement.position))
            {
                state.movement.walk();
                walk_at = now
                    + if animation == CLIMB {
                        MOTION_TICK
                    } else {
                        WALK_TICK
                    };
            }
            let settle = drawn_position.is_some()
                && (landed
                    || (previous != animation
                        && (previous == SLEEP || previous == DANCE || animation == DANCE)));
            if animation_changed {
                animation_since = click.map_or(now, |(start, _)| start);
                previous = animation;
                last_pet = click;
            }
            let elapsed = now - animation_since;
            let (sprite, frame_time) = match click.map(|(_, reaction)| reaction) {
                Some(Reaction::Hearts | Reaction::Zoomies) => (PET, FRAME_TIME),
                Some(Reaction::Wake) if elapsed >= Duration::from_millis(320) => (PET, FRAME_TIME),
                Some(Reaction::Wag | Reaction::Wiggle | Reaction::Bark(_)) => (PET, FRAME_TIME / 2),
                Some(_) => (IDLE, FRAME_TIME),
                None if animation == CLIMB => (CLIMB, WALK_TICK),
                None => (animation, FRAME_TIME),
            };
            let frame = (elapsed.as_millis() / frame_time.as_millis()) as usize;
            let click_visual = click.map(|(start, reaction)| reaction.visual(now - start));
            let message = monitor
                .message(now)
                .map(|alert| (alert, Duration::ZERO, false))
                .or_else(|| Some((click_visual.as_ref()?.bubble?, elapsed, true)))
                .or_else(|| music.map(|(symbol, _, age)| (symbol, age, true)))
                .or_else(|| {
                    let title = playback.title.as_deref().filter(|_| settings.music)?;
                    let age = now.duration_since(title_since);
                    (playback.playing && age < Duration::from_secs(5))
                        .then_some((title, age, false))
                })
                .or_else(|| (animation == SLEEP).then_some(("Zzz", elapsed, true)));
            let flip = state.movement.facing_left
                ^ click_visual.as_ref().is_some_and(|visual| visual.flip);
            let shake = click_visual.as_ref().map_or_else(
                || {
                    state.movement.impact.dizzy(now).map_or(0, |age| {
                        let time = age.as_secs_f64();
                        (4.0 * (time * std::f64::consts::TAU / 0.56).sin()
                            * reactions::ease(time / 0.12)
                            * reactions::ease((DIZZY_TIME - age).as_secs_f64() / 0.5))
                        .round() as isize
                    })
                },
                |visual| visual.shake,
            );
            let flight = state.movement.flight.as_ref();
            let target_lean = if let Some(flight) = flight {
                0.10 * (flight.vx / 1300.0).clamp(-1.0, 1.0)
            } else if animation == WALK {
                if flip { -0.07 } else { 0.07 }
            } else {
                0.0
            };
            let travel = 1.0 - (-(now - last_draw).as_secs_f64() / 0.065).exp();
            lean += (target_lean - lean) * travel;
            if (lean - target_lean).abs() < 0.002 {
                lean = target_lean;
            }
            let (width_scale, height_scale) = state
                .movement
                .impact
                .deformation(now, flight.map_or(0.0, |flight| flight.vy));
            let breathing = if animation == IDLE && !flying && state.movement.drag.is_none() {
                0.022 * (1.0 - (elapsed.as_secs_f64() * std::f64::consts::TAU / 2.8).cos())
            } else {
                0.0
            };
            let stretch = click_visual.as_ref().map_or_else(
                || {
                    if matches!(music, Some(("♪", _, _))) {
                        state
                            .music_reaction
                            .and_then(|reaction| reaction.hop_phase(now))
                            .map_or(0.0, hop_shape)
                    } else {
                        0.0
                    }
                },
                |visual| visual.stretch,
            );
            let pose = Pose {
                scale: (
                    width_scale - 0.55 * stretch,
                    height_scale + stretch + breathing,
                ),
                lift: click_visual.as_ref().map_or_else(
                    || music.map_or(0, |(_, lift, _)| lift),
                    |visual| visual.lift,
                ),
                lean,
                dizzy: click
                    .filter(|(_, reaction)| *reaction == Reaction::Dizzy)
                    .map(|(start, reaction)| (now - start, reaction.duration()))
                    .or_else(|| {
                        state
                            .movement
                            .impact
                            .dizzy(now)
                            .map(|age| (age, DIZZY_TIME))
                    }),
                sweat: monitor.stressed().then_some(now - animation_since),
                dust: state.movement.impact.dust(now),
                shake: if state.movement.facing_left {
                    -shake
                } else {
                    shake
                },
                particles: click_visual.and_then(|visual| visual.particles),
            };
            let dog = dog_frames.render(
                &pack[sprite][frame % pack[sprite].len()],
                &pose,
                flip,
                now,
                settle,
            );
            surface.draw(dog, message, &pose, flip, &state, &queue)?;
            last_draw = now;
            drawn_flight = flying;
            state.sleeping = animation == SLEEP;
            state.buffers_in_flight += 1;
            drawn_position = Some(state.movement.position);
            draw_at = now
                + if animation == CLIMB
                    || click.is_some()
                    || music.is_some()
                    || flying
                    || pose.dizzy.is_some()
                    || pose.dust.is_some()
                    || dog_frames.settling(now)
                    || (width_scale, height_scale) != (1.0, 1.0)
                {
                    MOTION_TICK
                } else if animation == WALK {
                    WALK_TICK
                } else {
                    FRAME_TIME
                };
        }
        let flush_events = match events.flush() {
            Ok(()) => PollFlags::IN,
            Err(wayland_client::backend::WaylandError::Io(error))
                if error.kind() == io::ErrorKind::WouldBlock =>
            {
                PollFlags::IN | PollFlags::OUT
            }
            Err(error) => return Err(error.into()),
        };
        if let Some(guard) = events.prepare_read() {
            let mut fds = [
                PollFd::new(&connection, flush_events),
                PollFd::new(&*tracker.wake, PollFlags::IN),
            ];
            let wake = if state.size.is_some() && state.buffers_in_flight < 3 {
                sample_at.min(draw_at)
            } else {
                sample_at
            }
            .min(
                Instant::now()
                    + if state.movement.flight.is_some() {
                        FALL_TICK
                    } else {
                        FRAME_TIME
                    },
            );
            let remaining = wake.saturating_duration_since(Instant::now());
            let timeout = rustix::event::Timespec {
                tv_sec: remaining.as_secs() as i64,
                tv_nsec: i64::from(remaining.subsec_nanos()),
            };
            match poll(&mut fds, Some(&timeout)) {
                Ok(_)
                    if fds[0]
                        .revents()
                        .intersects(PollFlags::IN | PollFlags::ERR | PollFlags::HUP) =>
                {
                    guard.read()?;
                }
                Ok(_) | Err(rustix::io::Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct SettingsDialog(Option<(Child, Settings)>);

impl SettingsDialog {
    fn open(&mut self, settings: &Settings) {
        if self.0.is_none() {
            match settings.open() {
                Ok(child) => self.0 = Some((child, settings.clone())),
                Err(error) => eprintln!("dog-companion: cannot open settings: {error}"),
            }
        }
    }

    fn take_result(&mut self) -> Option<(Settings, Settings)> {
        let (child, _) = self.0.as_mut()?;
        match child.try_wait() {
            Ok(None) => return None,
            Ok(Some(status)) if status.success() => {}
            _ => {
                self.0.take();
                return None;
            }
        }
        let (mut child, initial) = self.0.take()?;
        let mut bytes = Vec::new();
        child.stdout.take()?.read_to_end(&mut bytes).ok()?;
        if bytes.is_empty() {
            return None;
        }
        match Settings::parse(&bytes) {
            Ok(settings) => Some((initial, settings)),
            Err(error) => {
                eprintln!("dog-companion: {error}");
                None
            }
        }
    }
}

impl Drop for SettingsDialog {
    fn drop(&mut self) {
        if let Some((mut child, _)) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn load_pack(path: Option<&Path>) -> Result<Pack, String> {
    path.map_or_else(|| Ok(sprites::bundled()), sprites::load)
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let path = match (args.next(), args.next(), args.next()) {
        (None, None, None) => None,
        (Some(flag), Some(path), None) if flag == "--sprites" => Some(path),
        (Some(flag), Some(path), None) if flag == "--validate-sprites" => {
            if let Err(error) = sprites::load(Path::new(&path)) {
                eprintln!("{error}");
                std::process::exit(1);
            }
            return;
        }
        (Some(flag), None, None) if flag == "--help" || flag == "-h" => {
            println!("Usage: dog-companion [--sprites DIRECTORY]");
            return;
        }
        _ => {
            eprintln!("Usage: dog-companion [--sprites DIRECTORY]");
            std::process::exit(2);
        }
    };
    let mut settings = Settings::load().unwrap_or_else(|error| {
        eprintln!("dog-companion: cannot load settings: {error}");
        Settings::default()
    });
    let saved_sprites = settings.sprites.clone();
    if let Some(path) = path {
        let path = std::path::PathBuf::from(path);
        settings.sprites = Some(std::path::absolute(&path).unwrap_or(path));
    }
    let pack = load_pack(settings.sprites.as_deref()).unwrap_or_else(|error| {
        eprintln!("Invalid sprite pack at {error}. Using bundled dog.");
        sprites::bundled()
    });
    if let Err(error) = run(pack, settings, saved_sprites) {
        eprintln!("dog-companion: {error}");
        std::process::exit(1);
    }
}
