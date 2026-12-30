use std::{
    io,
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow};
use calloop::{EventLoop, Interest, Mode, PostAction, generic::Generic};
use calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData, Region},
    delegate_dispatch2, delegate_registry,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use wayland_client::{
    Connection, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_output, wl_shm, wl_surface},
};

use crate::{
    Indicator,
    config::Appearance,
    leds::Watcher,
    panel::{self, HEIGHT, Panel, WIDTH},
    session::Claim,
};

const BOTTOM_MARGIN: i32 = 64;
const SHOW_FOR: Duration = Duration::from_millis(1300);
const SAMPLE_EVERY: Duration = Duration::from_millis(100);
const DISCOVER_EVERY: Duration = Duration::from_secs(2);

struct Surface {
    layer: LayerSurface,
    requested_height: u32,
    size: Option<(u32, u32)>,
    scale: i32,
    frame_pending: bool,
}

struct Overlay {
    registry: RegistryState,
    outputs: OutputState,
    compositor: CompositorState,
    shell: LayerShell,
    shm: Shm,
    pool: SlotPool,
    panel: Panel,
    surface: Option<Surface>,
    indicator: Option<Indicator>,
    expires: Instant,
    dirty: bool,
}

pub fn run(claim: Claim) -> Result<()> {
    let conn = claim.connect()?;
    let (globals, queue) = registry_queue_init(&conn).context("read Wayland globals")?;
    let handle = queue.handle();
    let shm = Shm::bind(&globals, &handle).context("bind Wayland shared memory")?;
    let mut overlay = Overlay {
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &handle),
        compositor: CompositorState::bind(&globals, &handle)
            .context("bind the Wayland compositor")?,
        shell: LayerShell::bind(&globals, &handle).context("bind Wayland layer shell")?,
        pool: SlotPool::new((WIDTH * HEIGHT * 4) as usize, &shm)
            .context("allocate the Volt buffer pool")?,
        shm,
        panel: Panel::new(Appearance::load()),
        surface: None,
        indicator: None,
        expires: Instant::now(),
        dirty: false,
    };
    let mut event_loop: EventLoop<Overlay> =
        EventLoop::try_new().context("start the Volt event loop")?;
    WaylandSource::new(conn, queue)
        .insert(event_loop.handle())
        .map_err(|err| anyhow!("listen for Wayland events. {err}"))?;
    let server = claim.listen()?;
    let socket = server
        .socket
        .try_clone()
        .context("duplicate the Volt listener")?;
    let handle_for_ipc = handle.clone();
    event_loop
        .handle()
        .insert_source(
            Generic::new(socket, Interest::READ, Mode::Level),
            move |_, socket, state| {
                let mut bytes = [0; 3];
                let mut latest = None;
                for _ in 0..64 {
                    match socket.recv(&mut bytes) {
                        Ok(length) => latest = Indicator::decode(&bytes[..length]).or(latest),
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(error) => return Err(error),
                    }
                }
                if let Some(indicator) = latest {
                    state.show(&handle_for_ipc, indicator);
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|err| anyhow!("listen for Volt updates. {err}"))?;

    let mut watcher = Watcher::default();
    let mut next_discovery = Instant::now();
    let mut next_sample = next_discovery;
    loop {
        let now = Instant::now();
        if now >= next_discovery {
            watcher.discover(Path::new("/sys/class/leds"));
            next_discovery = now + DISCOVER_EVERY;
        }
        if now >= next_sample {
            if let Some(indicator) = watcher.sample() {
                overlay.show(&handle, indicator);
            }
            next_sample = now + SAMPLE_EVERY;
        }
        if overlay.indicator.is_some() && now >= overlay.expires {
            overlay.surface = None;
            overlay.indicator = None;
        }
        overlay.draw(&handle)?;
        let deadline = if overlay.indicator.is_some() {
            next_sample.min(overlay.expires)
        } else {
            next_sample
        };
        if let Err(error) = event_loop.dispatch(
            deadline.saturating_duration_since(Instant::now()),
            &mut overlay,
        ) {
            let error = anyhow::Error::new(error);
            let disconnected = error.chain().any(|cause| {
                cause.downcast_ref::<io::Error>().is_some_and(|error| {
                    matches!(
                        error.kind(),
                        io::ErrorKind::BrokenPipe
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::UnexpectedEof
                    )
                })
            });
            if disconnected {
                return Ok(());
            }
            return Err(error).context("dispatch Volt events");
        }
    }
}

impl Overlay {
    fn show(&mut self, handle: &QueueHandle<Self>, indicator: Indicator) {
        self.indicator = Some(indicator);
        self.expires = Instant::now() + SHOW_FOR;
        self.dirty = true;
        let requested_height = panel::height(indicator);
        if self
            .surface
            .as_ref()
            .is_some_and(|surface| surface.requested_height == requested_height)
        {
            return;
        }
        self.surface = None;
        let region = match Region::new(&self.compositor) {
            Ok(region) => region,
            Err(error) => {
                eprintln!("volt: create a click-through region. {error}");
                return;
            }
        };
        let surface = self.compositor.create_surface(handle);
        surface.set_input_region(Some(region.wl_region()));
        let layer =
            self.shell
                .create_layer_surface(handle, surface, Layer::Overlay, Some("volt"), None);
        layer.set_size(WIDTH, requested_height);
        layer.set_anchor(Anchor::BOTTOM);
        layer.set_margin(0, 0, BOTTOM_MARGIN, 0);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.commit();
        self.surface = Some(Surface {
            layer,
            requested_height,
            size: None,
            scale: 1,
            frame_pending: false,
        });
    }

    fn draw(&mut self, handle: &QueueHandle<Self>) -> Result<()> {
        let (Some(surface), Some(indicator)) = (&mut self.surface, self.indicator) else {
            return Ok(());
        };
        let Some((width, height)) = surface.size else {
            return Ok(());
        };
        if !self.dirty || surface.frame_pending {
            return Ok(());
        }
        let canvas = self
            .panel
            .draw(width, height, surface.scale as u32, indicator)?;
        let (buffer, pixels) = self
            .pool
            .create_buffer(
                canvas.width() as i32,
                canvas.height() as i32,
                canvas.width() as i32 * 4,
                wl_shm::Format::Argb8888,
            )
            .context("allocate a Volt buffer")?;
        for (target, source) in pixels
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(canvas.data().as_chunks::<4>().0)
        {
            target.copy_from_slice(
                &u32::from_be_bytes([source[3], source[0], source[1], source[2]]).to_ne_bytes(),
            );
        }

        let wl = surface.layer.wl_surface();
        wl.set_buffer_scale(surface.scale);
        buffer.attach_to(wl).context("attach the Volt panel")?;
        wl.damage_buffer(0, 0, i32::MAX, i32::MAX);
        wl.frame(handle, FrameCallbackData(wl.clone()));
        wl.commit();
        surface.frame_pending = true;
        self.dirty = false;
        Ok(())
    }
}

impl LayerShellHandler for Overlay {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        if self
            .surface
            .as_ref()
            .is_some_and(|surface| &surface.layer == layer)
        {
            self.surface = None;
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        if let Some(surface) = &mut self.surface
            && &surface.layer == layer
        {
            let (width, height) = configure.new_size;
            surface.size = Some((
                if width == 0 { WIDTH } else { width.min(WIDTH) },
                if height == 0 {
                    surface.requested_height
                } else {
                    height.min(surface.requested_height)
                },
            ));
            self.dirty = true;
        }
    }
}

impl CompositorHandler for Overlay {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        wl: &wl_surface::WlSurface,
        factor: i32,
    ) {
        if let Some(surface) = &mut self.surface
            && surface.layer.wl_surface() == wl
        {
            surface.scale = factor.clamp(1, 8);
            self.dirty = true;
        }
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, wl: &wl_surface::WlSurface, _: u32) {
        if let Some(surface) = &mut self.surface
            && surface.layer.wl_surface() == wl
        {
            surface.frame_pending = false;
        }
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl ShmHandler for Overlay {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Overlay {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }

    registry_handlers![OutputState];
}

impl OutputHandler for Overlay {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

delegate_dispatch2!(Overlay);
delegate_registry!(Overlay);
