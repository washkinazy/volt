use anyhow::{Context, Result};
use gtk::{gdk, gio, prelude::*};

use super::model::Request;

pub(super) fn candidate(request: &Request) -> Option<String> {
    request
        .desktop_entry
        .as_deref()
        .and_then(application_name)
        .or_else(|| application_name(&request.app_name))
        .map(str::to_owned)
}

pub(super) async fn verify(
    connection: &gio::DBusConnection,
    name: &str,
    sender: &str,
) -> Option<String> {
    if !gio::dbus_is_unique_name(sender) {
        return None;
    }
    // The notification hint selects a candidate only. Ask the bus which
    // connection actually owns that application name.
    let owner = connection
        .call_future(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetNameOwner",
            Some(&(name,).to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            500,
        )
        .await
        .ok()?
        .get::<(String,)>()?
        .0;
    (owner == sender).then(|| format!("{name}.desktop"))
}

pub(super) fn open(application: &gio::DesktopAppInfo) -> Result<()> {
    let display = gdk::Display::default().context("open the Wayland display")?;
    let context = display.app_launch_context();
    application
        .launch(&[], Some(&context))
        .with_context(|| format!("open {}", application.display_name()))
}

// Resolve installed application IDs through GIO. Never interpret notification
// data as a desktop file path, command line, or arguments.
fn application_name(value: &str) -> Option<&str> {
    let stem = value.strip_suffix(".desktop").unwrap_or(value);
    let bytes = stem.as_bytes();
    (bytes.len() <= 200
        && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        && gio::dbus_is_name(stem))
    .then_some(stem)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::glib;

    #[test]
    fn keeps_application_ids_and_rejects_paths_and_commands() {
        assert_eq!(application_name("org.example.App"), Some("org.example.App"));
        assert_eq!(
            application_name("org.example.App.desktop"),
            Some("org.example.App")
        );
        for invalid in [
            "",
            ".desktop",
            "../setroubleshoot",
            "/tmp/app.desktop",
            "setroubleshoot",
            ":1.42",
            "sealert -b",
            "a;id",
            "app\nname",
        ] {
            assert!(application_name(invalid).is_none(), "{invalid:?}");
        }
    }

    #[test]
    #[ignore = "requires dbus-daemon and private socket creation"]
    fn verifies_only_the_notification_senders_bus_name() {
        use std::{
            io::{BufRead, BufReader},
            process::{Child, Command, Stdio},
        };

        struct PrivateBus(Child);
        impl Drop for PrivateBus {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let mut daemon = PrivateBus(
            Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut address = String::new();
        BufReader::new(daemon.0.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        let connect = || {
            gio::DBusConnection::for_address_sync(
                address.trim(),
                gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                    | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
                None,
                gio::Cancellable::NONE,
            )
            .unwrap()
        };
        let app = connect();
        let receiver = connect();
        let name = "org.example.WaynoticeHistory";
        app.call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            Some(&(name, 4_u32).to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            500,
            gio::Cancellable::NONE,
        )
        .unwrap();

        let context = glib::MainContext::new();
        context.block_on(async {
            assert_eq!(
                verify(&receiver, name, &app.unique_name().unwrap()).await,
                Some(format!("{name}.desktop"))
            );
            assert_eq!(
                verify(&receiver, name, &receiver.unique_name().unwrap()).await,
                None
            );
            assert_eq!(
                verify(
                    &receiver,
                    "org.example.NoOwner",
                    &app.unique_name().unwrap()
                )
                .await,
                None
            );
        });
    }
}
