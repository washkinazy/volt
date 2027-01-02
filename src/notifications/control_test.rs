use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use gtk::{gio, glib};

use super::{Service, Settings, bus, control};

struct PrivateBus(Child);

impl PrivateBus {
    fn start() -> Result<(Self, String)> {
        let mut bus = Self(
            Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .stdout(Stdio::piped())
                .spawn()
                .context("start the isolated test session bus")?,
        );
        let stdout = bus.0.stdout.take().context("get the test bus address")?;
        let mut address = String::new();
        BufReader::new(stdout).read_line(&mut address)?;
        ensure!(
            !address.trim().is_empty(),
            "test bus did not provide an address"
        );
        Ok((bus, address.trim().to_owned()))
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn introspect(connection: &gio::DBusConnection, destination: &str, path: &str) -> Result<String> {
    let reply = bus::call(
        connection,
        destination,
        path,
        "org.freedesktop.DBus.Introspectable",
        "Introspect",
        None,
    )?;
    Ok(reply.get::<(String,)>().context("parse introspection")?.0)
}

fn has_interface(
    connection: &gio::DBusConnection,
    destination: &str,
    path: &str,
    interface: &str,
) -> Result<bool> {
    match introspect(connection, destination, path) {
        Ok(xml) => Ok(gio::DBusNodeInfo::for_xml(&xml)?
            .lookup_interface(interface)
            .is_some()),
        Err(error)
            if error.downcast_ref::<glib::Error>().is_some_and(|error| {
                error.matches(gio::DBusError::UnknownObject)
                    || error.matches(gio::DBusError::UnknownMethod)
            }) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

fn check_client(address: &str, path: &Path, tray_name: &str) -> Result<()> {
    let client = bus::connect_at(address)?;
    ensure!(has_interface(&client, bus::NAME, bus::PATH, bus::NAME)?);
    ensure!(!has_interface(
        &client,
        bus::NAME,
        control::OBJECT,
        control::INTERFACE,
    )?);
    ensure!(!has_interface(
        &client,
        bus::NAME,
        "/StatusNotifierItem",
        "org.kde.StatusNotifierItem",
    )?);
    ensure!(has_interface(
        &client,
        tray_name,
        "/StatusNotifierItem",
        "org.kde.StatusNotifierItem",
    )?);

    ensure!(control::call(path, "GetStatus", None)?.get() == Some((false, 0_u32, 0_u32)));
    ensure!(control::call(path, "ToggleDnd", None)?.get() == Some((true,)));
    ensure!(control::call(path, "GetStatus", None)?.get() == Some((true, 0_u32, 0_u32)));
    Ok(())
}

#[test]
#[ignore = "requires dbus-daemon and permission to create private Unix sockets"]
fn user_control_and_tray_are_separate_from_public_notifications() -> Result<()> {
    let (_bus, address) = PrivateBus::start()?;
    let directory = tempfile::tempdir()?;
    let runtime = directory
        .path()
        .join(std::ffi::OsStr::from_bytes(b"runtime space,\xff"));
    fs::create_dir(&runtime)?;
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700))?;
    let context = glib::MainContext::new();
    context.with_thread_default(|| -> Result<()> {
        let connection = bus::connect_at(&address)?;
        let path = control::path_in(&runtime, &connection)?;
        let mut service = Service::start_on(connection, path.clone(), Settings::default())?;
        let tray = bus::connect_at(&address)?;
        let tray_name = tray
            .unique_name()
            .context("find the test tray name")?
            .to_string();
        service.start_tray(Ok(tray));
        let client_path = path.clone();
        let (send, receive) = mpsc::channel();
        let client = thread::spawn(move || {
            let _ = send.send(check_client(&address, &client_path, &tray_name));
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(result) = receive.try_recv() {
                result?;
                break;
            }
            ensure!(
                !client.is_finished() && Instant::now() < deadline,
                "isolated control client did not finish"
            );
            context.iteration(false);
            thread::sleep(Duration::from_millis(1));
        }
        client.join().expect("test control client panicked");
        drop(service);
        ensure!(!path.exists(), "the control socket was left behind");
        Ok(())
    })?
}
