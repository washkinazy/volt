use std::{
    cell::RefCell,
    io,
    os::{fd::AsRawFd, unix::net::UnixDatagram},
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use gtk::{cairo, gdk, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::{
    Indicator,
    config::Appearance,
    leds::Watcher,
    notifications, panel,
    session::{self, Claim, DaemonMode},
};

const BOTTOM_MARGIN: i32 = 64;
const SHOW_FOR: Duration = Duration::from_millis(1300);
const SAMPLE_EVERY: Duration = Duration::from_millis(100);
const DISCOVER_EVERY: Duration = Duration::from_secs(2);

struct Overlay {
    appearance: Appearance,
    window: Option<(gtk::Window, i32)>,
    dismissal: Option<glib::SourceId>,
}

pub fn run(claim: Claim, mode: DaemonMode) -> Result<()> {
    gdk::set_allowed_backends("wayland");
    gtk::init().map_err(|error| anyhow::anyhow!("open the Wayland display. {error}"))?;
    let display = gdk::Display::default().context("open the Wayland display")?;
    ensure!(
        gtk4_layer_shell::is_supported(),
        "the Wayland display does not support layer shell"
    );
    ensure!(
        display.supports_input_shapes(),
        "the Wayland display does not support click-through surfaces"
    );

    // Advertise the managed OSD socket only after acquiring the notification bus name.
    // Keep the display claim until the bus name has been released on shutdown.
    let (server, _notifications) = {
        let notifications = (mode == DaemonMode::Notifications)
            .then(notifications::Service::start)
            .transpose()?;
        (claim.listen(mode)?, notifications)
    };
    let appearance = Appearance::load();
    panel::install_style(&display, &appearance);
    let overlay = Rc::new(RefCell::new(Overlay {
        appearance,
        window: None,
        dismissal: None,
    }));
    let event_loop = glib::MainLoop::new(None, false);
    let error = Rc::new(RefCell::new(None));

    let sockets = server
        .sockets()
        .map(UnixDatagram::try_clone)
        .collect::<io::Result<Vec<_>>>()
        .context("duplicate the Waynotice listeners")?;
    let ipc = sockets
        .into_iter()
        .map(|socket| {
            glib::unix_fd_add_local(socket.as_raw_fd(), glib::IOCondition::IN, {
                let overlay = overlay.clone();
                let event_loop = event_loop.clone();
                let error = error.clone();
                move |_, _| {
                    let mut bytes = [0; 3];
                    let mut latest = None;
                    for _ in 0..64 {
                        match socket.recv(&mut bytes) {
                            Ok(length) => latest = Indicator::decode(&bytes[..length]).or(latest),
                            Err(cause) if cause.kind() == io::ErrorKind::WouldBlock => break,
                            Err(cause) if cause.kind() == io::ErrorKind::Interrupted => continue,
                            Err(cause) => {
                                *error.borrow_mut() = Some(cause);
                                event_loop.quit();
                                break;
                            }
                        }
                    }
                    if let Some(indicator) = latest {
                        show(&overlay, indicator);
                    }
                    glib::ControlFlow::Continue
                }
            })
        })
        .collect::<Vec<_>>();

    let mut watcher = Watcher::default();
    let leds = Path::new("/sys/class/leds");
    watcher.discover(leds);
    let mut next_discovery = Instant::now() + DISCOVER_EVERY;
    let led_timer = glib::timeout_add_local(SAMPLE_EVERY, {
        let overlay = overlay.clone();
        move || {
            let now = Instant::now();
            if now >= next_discovery {
                watcher.discover(leds);
                next_discovery = now + DISCOVER_EVERY;
            }
            if let Some(indicator) = watcher.sample() {
                show(&overlay, indicator);
            }
            glib::ControlFlow::Continue
        }
    });
    let display_closed = display.connect_closed({
        let event_loop = event_loop.clone();
        move |_, _| event_loop.quit()
    });
    let terminate = [
        glib::unix_signal_add_local(libc::SIGTERM, quit(&event_loop)),
        glib::unix_signal_add_local(libc::SIGINT, quit(&event_loop)),
    ];
    let ready = if mode == DaemonMode::Notifications {
        session::notify_ready()
    } else {
        Ok(())
    };
    if ready.is_ok() {
        event_loop.run();
    }
    for source in ipc.into_iter().chain([led_timer]).chain(terminate) {
        source.remove();
    }
    display.disconnect(display_closed);
    let mut state = overlay.borrow_mut();
    if let Some(dismissal) = state.dismissal.take() {
        dismissal.remove();
    }
    state.hide();
    if let Some(error) = error.take() {
        return Err(error).context("receive a Waynotice update");
    }
    ready
}

fn quit(event_loop: &glib::MainLoop) -> impl FnMut() -> glib::ControlFlow + use<> {
    let event_loop = event_loop.clone();
    move || {
        event_loop.quit();
        glib::ControlFlow::Continue
    }
}

fn show(overlay: &Rc<RefCell<Overlay>>, indicator: Indicator) {
    let mut state = overlay.borrow_mut();
    state.show(indicator);
    if let Some(dismissal) = state.dismissal.take() {
        dismissal.remove();
    }
    let overlay = Rc::downgrade(overlay);
    state.dismissal = Some(glib::timeout_add_local_once(SHOW_FOR, move || {
        if let Some(overlay) = overlay.upgrade() {
            let mut state = overlay.borrow_mut();
            state.dismissal = None;
            state.hide();
        }
    }));
}

impl Overlay {
    fn show(&mut self, indicator: Indicator) {
        let height = panel::height(indicator);
        if !self
            .window
            .as_ref()
            .is_some_and(|(window, current_height)| {
                *current_height == height && window.is_visible()
            })
        {
            self.hide();
            let window = gtk::Window::builder()
                .default_width(panel::WIDTH)
                .default_height(height)
                .decorated(false)
                .resizable(false)
                .focusable(false)
                .build();
            window.add_css_class("waynotice-osd");
            window.init_layer_shell();
            window.set_namespace(Some("waynotice"));
            window.set_layer(Layer::Overlay);
            window.set_anchor(Edge::Bottom, true);
            window.set_margin(Edge::Bottom, BOTTOM_MARGIN);
            window.set_exclusive_zone(-1);
            window.set_keyboard_mode(KeyboardMode::None);
            window.set_respect_close(true);
            window.connect_realize(|window| {
                if let Some(surface) = window.surface() {
                    surface.set_input_region(&cairo::Region::create());
                }
            });
            self.window = Some((window, height));
        }
        if let Some((window, _)) = &self.window {
            window.set_child(Some(&panel::build(
                indicator,
                self.appearance.font.as_deref(),
            )));
            window.set_visible(true);
        }
    }

    fn hide(&mut self) {
        if let Some((window, _)) = self.window.take() {
            window.destroy();
        }
    }
}
