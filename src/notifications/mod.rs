mod bus;
mod control;
#[cfg(test)]
mod control_test;
mod launch;
mod model;
mod tray;
mod ui;

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use gtk::{gio, glib, prelude::*};

use model::{Center, Event, Settings};

struct Controller {
    center: Center,
    connection: gio::DBusConnection,
    ui: ui::Ui,
    tray: Option<tray::Tray>,
    render: Option<glib::SourceId>,
    expiration: Option<glib::SourceId>,
    image_jobs: usize,
    identity_jobs: usize,
}

type State = Rc<RefCell<Controller>>;

pub(crate) struct Service {
    connection: gio::DBusConnection,
    state: State,
    registrations: Vec<gio::RegistrationId>,
    control: Option<control::Server>,
    owns_name: bool,
}

impl Service {
    pub(crate) fn start() -> Result<Self> {
        let settings = settings()?;
        let connection = bus::connect()?;
        let path = control::path(&connection)?;
        let mut service = Self::start_on(connection, path, settings)?;
        service.start_tray(bus::connect_tray());
        Ok(service)
    }

    fn start_on(
        connection: gio::DBusConnection,
        control_path: PathBuf,
        settings: Settings,
    ) -> Result<Self> {
        let state_connection = connection.clone();
        let state = Rc::new_cyclic(|weak: &std::rc::Weak<RefCell<Controller>>| {
            let weak = weak.clone();
            RefCell::new(Controller {
                center: Center::new(settings),
                connection: state_connection,
                ui: ui::Ui::new(move |event| {
                    let weak = weak.clone();
                    // GTK can emit a signal while updating the widget tree.
                    // Handle actions after that emission returns.
                    glib::idle_add_local_once(move || {
                        if let Some(state) = weak.upgrade() {
                            handle_ui(&state, event);
                        }
                    });
                }),
                tray: None,
                render: None,
                expiration: None,
                image_jobs: 0,
                identity_jobs: 0,
            })
        });
        let mut service = Self {
            connection,
            state,
            registrations: Vec::new(),
            control: None,
            owns_name: false,
        };
        service.register(
            bus::PATH,
            bus::NAME,
            bus::NOTIFICATIONS_XML,
            handle_standard,
        )?;
        bus::request_name(&service.connection)?;
        service.owns_name = true;
        let state = Rc::downgrade(&service.state);
        service.control = Some(control::Server::start(
            control_path,
            move |method, parameters| {
                let state = state.upgrade().context("Waynotice is stopping")?;
                handle_control(&state, method, parameters)
            },
        )?);
        Ok(service)
    }

    fn start_tray(&mut self, connection: Result<gio::DBusConnection>) {
        // The tray can toggle DND and show history. Keep it off the connection
        // addressed by applications that only have notification permission.
        let state = Rc::downgrade(&self.state);
        let history_state = state.clone();
        let tray = connection.and_then(|connection| {
            tray::start(
                &connection,
                move || {
                    if let Some(state) = history_state.upgrade() {
                        if state.borrow().ui.history_visible() {
                            handle_ui(&state, ui::Event::CloseHistory);
                        } else {
                            show_history(&mut state.borrow_mut());
                        }
                    }
                },
                move || {
                    if let Some(state) = state.upgrade() {
                        toggle_dnd(&state);
                    }
                },
            )
        });
        match tray {
            Ok(tray) => self.state.borrow_mut().tray = Some(tray),
            Err(error) => eprintln!("waynotice: notification tray unavailable: {error:#}"),
        }
    }

    fn register(
        &mut self,
        path: &str,
        name: &str,
        xml: &str,
        handler: fn(&State, &str, &str, &glib::Variant) -> Result<Option<glib::Variant>>,
    ) -> Result<()> {
        let info = gio::DBusNodeInfo::for_xml(xml)?
            .lookup_interface(name)
            .context("find the exported D-Bus interface")?;
        let weak = Rc::downgrade(&self.state);
        let registration = self
            .connection
            .register_object(path, &info)
            .method_call(move |_, sender, _, _, method, parameters, invocation| {
                let Some(state) = weak.upgrade() else {
                    invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.Failed",
                        "Waynotice is stopping",
                    );
                    return;
                };
                match handler(&state, sender.unwrap_or(""), method, &parameters) {
                    Ok(result) => invocation.return_value(result.as_ref()),
                    Err(error) => invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.Failed",
                        &format!("{error:#}"),
                    ),
                }
            })
            .build()
            .with_context(|| format!("register the {name} D-Bus interface"))?;
        self.registrations.push(registration);
        Ok(())
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.control.take();
        let mut state = self.state.borrow_mut();
        for source in [state.render.take(), state.expiration.take()]
            .into_iter()
            .flatten()
        {
            source.remove();
        }
        state.tray.take();
        state.ui.hide_history();
        state.ui.show_popups(std::iter::empty(), 0);
        for registration in self.registrations.drain(..) {
            let _ = self.connection.unregister_object(registration);
        }
        if self.owns_name {
            bus::release_name(&self.connection);
        }
    }
}

fn settings() -> Result<Settings> {
    let Some(directory) = crate::config::waynotice_config_dir() else {
        return Ok(Settings::default());
    };
    let path = directory.join("notifications.toml");
    let text = match crate::config::read_config(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Settings::default());
        }
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    let settings: Settings =
        toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    settings
        .validate()
        .with_context(|| format!("validate {}", path.display()))?;
    Ok(settings)
}

fn handle_standard(
    state: &State,
    sender: &str,
    method: &str,
    parameters: &glib::Variant,
) -> Result<Option<glib::Variant>> {
    let result = match method {
        "GetCapabilities" => {
            Some((["actions", "body", "body-markup", "icon-static"].as_slice(),).to_variant())
        }
        "GetServerInformation" => {
            Some(("Waynotice", "Waynotice", env!("CARGO_PKG_VERSION"), "1.2").to_variant())
        }
        "Notify" => {
            let (request, paths) = bus::request(sender, parameters)?;
            let candidate = launch::candidate(&request);
            let (id, events) = state.borrow_mut().center.notify(request, Instant::now());
            load_icon(state, id, paths);
            if let Some(name) = candidate {
                verify_history_application(state, id, name, sender.to_owned());
            }
            update(state, events);
            Some((id,).to_variant())
        }
        "CloseNotification" => {
            let (id,) = parameters.get::<(u32,)>().ok_or_else(bus::invalid_args)?;
            let events = state.borrow_mut().center.close(sender, id);
            if events.is_empty() {
                bail!("notification {id} is no longer active for this sender");
            }
            update(state, events);
            None
        }
        _ => bail!("unknown notification method {method}"),
    };
    Ok(result)
}

fn handle_control(
    state: &State,
    method: &str,
    parameters: &glib::Variant,
) -> Result<Option<glib::Variant>> {
    let result = match method {
        "GetStatus" => {
            let state = state.borrow();
            Some(
                (
                    state.center.dnd(),
                    state.center.visible().count() as u32,
                    state.center.history().count() as u32,
                )
                    .to_variant(),
            )
        }
        "SetDnd" => {
            let (enabled,) = parameters.get::<(bool,)>().ok_or_else(bus::invalid_args)?;
            change_dnd(state, enabled);
            None
        }
        "ToggleDnd" => Some((toggle_dnd(state),).to_variant()),
        "ShowHistory" => {
            show_history(&mut state.borrow_mut());
            None
        }
        "Dismiss" => {
            let id = state.borrow().center.visible().next().map(|entry| entry.id);
            if let Some(id) = id {
                let events = state.borrow_mut().center.dismiss(id);
                update(state, events);
            }
            None
        }
        "Restore" => {
            let id = state.borrow().center.latest_history_id();
            if let Some(id) = id {
                let events = state.borrow_mut().center.restore(id, Instant::now());
                update(state, events);
            }
            None
        }
        "Reload" => {
            let replacement = settings()?;
            state.borrow_mut().center.reconfigure(replacement);
            update(state, Vec::new());
            None
        }
        _ => bail!("unknown Waynotice method {method}"),
    };
    Ok(result)
}

fn handle_ui(state: &State, event: ui::Event) {
    let events = match event {
        ui::Event::Invoke { id, action } => {
            state
                .borrow_mut()
                .center
                .invoke(id, &action, Instant::now())
        }
        ui::Event::Dismiss(id) => state.borrow_mut().center.dismiss(id),
        ui::Event::ClearHistory => {
            state.borrow_mut().center.clear_history();
            Vec::new()
        }
        ui::Event::OpenHistoryEntry(id) => return open_history_entry(state, id),
        ui::Event::SetDnd(enabled) => return change_dnd(state, enabled),
        ui::Event::CloseHistory => {
            state.borrow_mut().ui.hide_history();
            update(state, Vec::new());
            return;
        }
    };
    update(state, events);
}

fn toggle_dnd(state: &State) -> bool {
    let enabled = !state.borrow().center.dnd();
    change_dnd(state, enabled);
    enabled
}

fn change_dnd(state: &State, enabled: bool) {
    let events = {
        let mut controller = state.borrow_mut();
        if enabled {
            controller.ui.show_popups(std::iter::empty(), 0);
        }
        controller.center.set_dnd(enabled)
    };
    update(state, events);
}

fn show_history(state: &mut Controller) {
    let center = &state.center;
    state
        .ui
        .show_history(center.history(), center.dnd(), |entry| {
            center.has_history_default(entry.id)
                || entry
                    .verified_desktop_id
                    .get()
                    .and_then(|id| gio::DesktopAppInfo::new(id))
                    .is_some()
        });
}

fn open_history_entry(state: &State, id: u32) {
    let mut controller = state.borrow_mut();
    let now = Instant::now();
    let mut events = controller.center.expire(now);
    let invoked = controller.center.invoke_history_default(id, now);
    if invoked.is_empty() {
        let application = controller
            .center
            .history()
            .find(|entry| entry.id == id)
            .and_then(|entry| entry.verified_desktop_id.get())
            .and_then(|id| gio::DesktopAppInfo::new(id));
        if let Some(application) = application {
            match launch::open(&application) {
                Ok(()) => controller.ui.hide_history(),
                Err(error) => eprintln!("waynotice: {error:#}"),
            }
        }
    } else {
        events.extend(invoked);
        controller.ui.hide_history();
    }
    drop(controller);
    update(state, events);
}

fn verify_history_application(state: &State, id: u32, name: String, sender: String) {
    let (target, connection) = {
        let mut controller = state.borrow_mut();
        if controller.identity_jobs >= 16 {
            return;
        }
        let Some(entry) = controller.center.history().find(|entry| entry.id == id) else {
            return;
        };
        let target = Rc::downgrade(&entry.verified_desktop_id);
        controller.identity_jobs += 1;
        (target, controller.connection.clone())
    };
    let state = Rc::downgrade(state);
    glib::spawn_future_local(async move {
        let verified = launch::verify(&connection, &name, &sender).await;
        if let Some(state) = state.upgrade() {
            state.borrow_mut().identity_jobs -= 1;
            // A replacement gets a new slot even if it retains its notification ID.
            if let (Some(verified), Some(target)) = (verified, target.upgrade()) {
                let _ = target.set(verified);
                update(&state, Vec::new());
            }
        }
    });
}

fn load_icon(state: &State, id: u32, paths: Vec<String>) {
    if paths.is_empty() {
        return;
    }
    let original = {
        let mut controller = state.borrow_mut();
        if controller.image_jobs >= 4 {
            return;
        }
        let Some(original) = controller.center.icon_target(id) else {
            return;
        };
        controller.image_jobs += 1;
        Rc::downgrade(&original)
    };
    let state = Rc::downgrade(state);
    glib::spawn_future_local(async move {
        let result =
            gio::spawn_blocking(move || paths.iter().find_map(|path| bus::png_icon(path))).await;
        if let Some(state) = state.upgrade() {
            state.borrow_mut().image_jobs -= 1;
            if let (Ok(Some(image)), Some(original)) = (result, original.upgrade()) {
                state.borrow_mut().center.update_image(&original, image);
                update(&state, Vec::new());
            }
        }
    });
}

fn update(state: &State, events: Vec<Event>) {
    let mut controller = state.borrow_mut();
    for event in events {
        bus::emit(&controller.connection, event);
    }
    if controller.render.is_none() {
        let state = Rc::downgrade(state);
        controller.render = Some(glib::idle_add_local_once(move || {
            if let Some(state) = state.upgrade() {
                let mut controller = state.borrow_mut();
                controller.render = None;
                let Controller {
                    center, ui, tray, ..
                } = &mut *controller;
                let overflow = center
                    .visible_total_count()
                    .saturating_sub(center.visible().count());
                ui.show_popups(center.visible(), overflow);
                if let Some(tray) = tray {
                    tray.set_dnd(center.dnd());
                }
                if controller.ui.history_visible() {
                    show_history(&mut controller);
                }
            }
        }));
    }
    if let Some(expiration) = controller.expiration.take() {
        expiration.remove();
    }
    if let Some(deadline) = controller.center.next_deadline() {
        let delay = deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1));
        let state = Rc::downgrade(state);
        controller.expiration = Some(glib::timeout_add_local_once(delay, move || {
            if let Some(state) = state.upgrade() {
                let events = {
                    let mut controller = state.borrow_mut();
                    controller.expiration = None;
                    controller.center.expire(Instant::now())
                };
                update(&state, events);
            }
        }));
    }
}

pub(crate) fn command(group: &str, operation: &str) -> Result<()> {
    let (method, parameters) = match (group, operation) {
        ("notifications" | "dnd", "status") => ("GetStatus", None),
        ("notifications", "history") => ("ShowHistory", None),
        ("notifications", "dismiss") => ("Dismiss", None),
        ("notifications", "restore") => ("Restore", None),
        ("notifications", "reload") => ("Reload", None),
        ("dnd", "on" | "off") => ("SetDnd", Some((operation == "on",).to_variant())),
        ("dnd", "toggle") => ("ToggleDnd", None),
        _ => bail!("unknown {group} command {operation}; see waynotice --help"),
    };
    let path = control::path(&bus::connect()?)?;
    let response = control::call(&path, method, parameters.as_ref())
        .context("start the Waynotice notification service to use this command")?;
    if method == "GetStatus" {
        let (dnd, visible, history) = response
            .get::<(bool, u32, u32)>()
            .ok_or_else(|| anyhow!("invalid Waynotice status reply"))?;
        let label = if dnd { "on" } else { "off" };
        if group == "dnd" {
            println!("{label}");
        } else {
            println!("DND: {label}; visible: {visible}; history: {history}");
        }
    }
    Ok(())
}
