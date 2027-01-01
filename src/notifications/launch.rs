use anyhow::{Context, Result};
use gtk::{gdk, gio, prelude::*};

use super::model::Request;

pub(super) fn application(request: &Request) -> Option<gio::DesktopAppInfo> {
    request
        .desktop_entry
        .as_deref()
        .and_then(desktop_id)
        .and_then(|id| gio::DesktopAppInfo::new(&id))
        .or_else(|| {
            // Fedora's setroubleshoot supplies its application name and a
            // default action, but no desktop-entry hint.
            if !request.actions.iter().any(|action| action.key == "default") {
                return None;
            }
            let id = desktop_id(&request.app_name)?;
            gio::DesktopAppInfo::new(&id)
        })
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
fn desktop_id(value: &str) -> Option<String> {
    let stem = value.strip_suffix(".desktop").unwrap_or(value);
    let bytes = stem.as_bytes();
    (bytes.len() <= 200
        && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')))
    .then(|| format!("{stem}.desktop"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_application_ids_and_rejects_paths_and_commands() {
        assert_eq!(
            desktop_id("setroubleshoot").as_deref(),
            Some("setroubleshoot.desktop")
        );
        assert_eq!(
            desktop_id("org.example.App.desktop").as_deref(),
            Some("org.example.App.desktop")
        );
        for invalid in [
            "",
            ".desktop",
            "../setroubleshoot",
            "/tmp/app.desktop",
            "sealert -b",
            "a;id",
            "app\nname",
        ] {
            assert!(desktop_id(invalid).is_none(), "{invalid:?}");
        }
    }
}
