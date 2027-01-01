use std::{collections::HashMap, io::Read, os::unix::fs::OpenOptionsExt, path::Path};

use anyhow::{Context, Result, anyhow, ensure};
use gtk::{gdk_pixbuf, gio, glib, prelude::*};

use super::model::{Action, Event, Image, Request, Urgency};

pub(super) const NAME: &str = "org.freedesktop.Notifications";
pub(super) const PATH: &str = "/org/freedesktop/Notifications";
pub(super) const CONTROL: &str = "io.github.washkinazy.Waynotice";
pub(super) const CONTROL_PATH: &str = "/io/github/washkinazy/Waynotice";

pub(super) const NOTIFICATIONS_XML: &str = r#"
<node><interface name="org.freedesktop.Notifications">
  <method name="GetCapabilities"><arg type="as" direction="out"/></method>
  <method name="Notify">
    <arg name="app_name" type="s" direction="in"/>
    <arg name="replaces_id" type="u" direction="in"/>
    <arg name="app_icon" type="s" direction="in"/>
    <arg name="summary" type="s" direction="in"/>
    <arg name="body" type="s" direction="in"/>
    <arg name="actions" type="as" direction="in"/>
    <arg name="hints" type="a{sv}" direction="in"/>
    <arg name="expire_timeout" type="i" direction="in"/>
    <arg name="id" type="u" direction="out"/>
  </method>
  <method name="CloseNotification"><arg name="id" type="u" direction="in"/></method>
  <method name="GetServerInformation">
    <arg type="s" direction="out"/><arg type="s" direction="out"/>
    <arg type="s" direction="out"/><arg type="s" direction="out"/>
  </method>
  <signal name="NotificationClosed"><arg type="u"/><arg type="u"/></signal>
  <signal name="ActionInvoked"><arg type="u"/><arg type="s"/></signal>
</interface></node>
"#;

pub(super) const CONTROL_XML: &str = r#"
<node><interface name="io.github.washkinazy.Waynotice">
  <method name="GetStatus">
    <arg name="dnd" type="b" direction="out"/>
    <arg name="visible" type="u" direction="out"/>
    <arg name="history" type="u" direction="out"/>
  </method>
  <method name="SetDnd"><arg type="b" direction="in"/></method>
  <method name="ToggleDnd"><arg type="b" direction="out"/></method>
  <method name="ShowHistory"/>
  <method name="Dismiss"/>
  <method name="Restore"/>
  <method name="Reload"/>
</interface></node>
"#;

pub(super) fn connect() -> Result<gio::DBusConnection> {
    gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .context("connect to the session D-Bus")
}

pub(super) fn call(
    connection: &gio::DBusConnection,
    name: &str,
    path: &str,
    interface: &str,
    method: &str,
    parameters: Option<&glib::Variant>,
) -> Result<glib::Variant> {
    connection
        .call_sync(
            Some(name),
            path,
            interface,
            method,
            parameters,
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            2000,
            gio::Cancellable::NONE,
        )
        .with_context(|| format!("call {interface}.{method}"))
}

pub(super) fn request_name(connection: &gio::DBusConnection) -> Result<()> {
    // RequestName's DO_NOT_QUEUE flag. A failed start must never displace Mako
    // or get queued as the surprise owner later.
    let reply = call(
        connection,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "RequestName",
        Some(&(NAME, 4_u32).to_variant()),
    )?;
    ensure!(
        reply.get::<(u32,)>() == Some((1,)),
        "another daemon owns {NAME}; stop that daemon before starting Waynotice notifications"
    );
    Ok(())
}

pub(super) fn release_name(connection: &gio::DBusConnection) {
    let _ = call(
        connection,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "ReleaseName",
        Some(&(NAME,).to_variant()),
    );
}

pub(super) fn emit(connection: &gio::DBusConnection, event: Event) {
    let (sender, name, body) = match event {
        Event::Closed { sender, id, reason } => (
            sender,
            "NotificationClosed",
            (id, reason as u32).to_variant(),
        ),
        Event::ActionInvoked { sender, id, key } => {
            (sender, "ActionInvoked", (id, key).to_variant())
        }
    };
    if let Err(error) = connection.emit_signal(Some(&sender), PATH, NAME, name, Some(&body)) {
        eprintln!("waynotice: emit {name}: {error}");
    }
}

type Hints = HashMap<String, glib::Variant>;
type Notify = (String, u32, String, String, String, Vec<String>, Hints, i32);
type ImageData = (i32, i32, i32, bool, i32, i32, Vec<u8>);

pub(super) fn request(sender: &str, parameters: &glib::Variant) -> Result<(Request, Vec<String>)> {
    ensure!(
        parameters.size() <= 2 * 1024 * 1024,
        "notification payload exceeds 2 MiB"
    );
    let (app_name, replaces_id, app_icon, summary, body, actions, hints, timeout_ms) = parameters
        .get::<Notify>()
        .context("invalid Notify arguments")?;
    ensure!(timeout_ms >= -1, "invalid notification timeout");
    let (actions, remainder) = actions.as_chunks::<2>();
    ensure!(remainder.is_empty(), "actions must be key/label pairs");

    let actions = actions
        .iter()
        .take(8)
        .filter(|pair| !pair[0].is_empty() && pair[0].len() <= 256)
        .map(|pair| Action {
            key: pair[0].clone(),
            label: limit(&pair[1], 100),
        })
        .collect();
    let image = ["image-data", "image_data", "icon_data"]
        .iter()
        .find_map(|key| hints.get(*key)?.get::<ImageData>().and_then(image_data))
        .and_then(compact_image);
    let mut paths = Vec::new();
    if image.is_none() {
        paths.extend(
            [string_hint(&hints, "image-path"), Some(app_icon.clone())]
                .into_iter()
                .flatten()
                .filter(|value| {
                    value.len() <= 512 && (value.starts_with('/') || value.starts_with("file://"))
                }),
        );
    }
    let app_icon = theme_icon(&app_icon)
        .or_else(|| string_hint(&hints, "image-path").and_then(|name| theme_icon(&name)));
    let request = Request {
        sender: sender.to_owned(),
        replaces_id,
        app_name: limit(&app_name, 120),
        desktop_entry: string_hint(&hints, "desktop-entry"),
        category: string_hint(&hints, "category"),
        urgency: match hints.get("urgency").and_then(glib::Variant::get::<u8>) {
            Some(0) => Urgency::Low,
            Some(2) => Urgency::Critical,
            _ => Urgency::Normal,
        },
        summary: limit(&summary, 300),
        body: limit(&body, 4000),
        actions,
        timeout_ms,
        transient: hints.get("transient").and_then(glib::Variant::get) == Some(true),
        resident: hints.get("resident").and_then(glib::Variant::get) == Some(true),
        app_icon,
        image,
        progress: hints
            .get("value")
            .and_then(glib::Variant::get::<i32>)
            .map(|value| value.clamp(0, 100) as u8),
    };
    Ok((request, paths))
}

fn limit(value: &str, chars: usize) -> String {
    value.chars().take(chars).collect()
}

fn string_hint(hints: &Hints, key: &str) -> Option<String> {
    let value = hints.get(key)?.str()?;
    (!value.is_empty() && value.len() <= 512).then(|| value.to_owned())
}

fn theme_icon(name: &str) -> Option<String> {
    (!name.is_empty() && name.len() <= 128 && !name.contains(['/', '\\', ':']))
        .then(|| name.to_owned())
}

pub(super) fn png_icon(name: &str) -> Option<Image> {
    let uri = name
        .starts_with("file://")
        .then(|| glib::filename_from_uri(name).ok())
        .flatten();
    let path = match uri.as_ref() {
        Some((path, host)) if host.as_ref().is_none_or(|host| host == "localhost") => path,
        Some(_) => return None,
        None => Path::new(name),
    };
    if !path.is_absolute() {
        return None;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_NOCTTY)
        .open(path)
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(1024 * 1024 + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 1024 * 1024 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        return None;
    }
    let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    if !(1..=512).contains(&width) || !(1..=512).contains(&height) {
        return None;
    }
    let loader = gdk_pixbuf::PixbufLoader::with_type("png").ok()?;
    let loaded = loader.write(&bytes);
    let closed = loader.close();
    loaded.ok()?;
    closed.ok()?;
    let pixbuf = loader.pixbuf()?;
    image_data((
        pixbuf.width(),
        pixbuf.height(),
        pixbuf.rowstride(),
        pixbuf.has_alpha(),
        pixbuf.bits_per_sample(),
        pixbuf.n_channels(),
        pixbuf.read_pixel_bytes().as_ref().to_vec(),
    ))
    .and_then(compact_image)
}

fn compact_image(image: Image) -> Option<Image> {
    // Keep enough pixels for 40px icons on high-DPI displays without retaining
    // the full client image in both the live and historical notification queues.
    const MAX_EDGE: i32 = 80;
    let longest = image.width.max(image.height);
    if longest <= MAX_EDGE {
        return Some(image);
    }
    let source = gdk_pixbuf::Pixbuf::from_bytes(
        &glib::Bytes::from_owned(image.bytes),
        gdk_pixbuf::Colorspace::Rgb,
        image.has_alpha,
        8,
        image.width,
        image.height,
        image.stride as i32,
    );
    let scale = |side: i32| (side * MAX_EDGE / longest).max(1);
    let reduced = source.scale_simple(
        scale(image.width),
        scale(image.height),
        gdk_pixbuf::InterpType::Bilinear,
    )?;
    image_data((
        reduced.width(),
        reduced.height(),
        reduced.rowstride(),
        reduced.has_alpha(),
        reduced.bits_per_sample(),
        reduced.n_channels(),
        reduced.read_pixel_bytes().as_ref().to_vec(),
    ))
}

fn image_data(
    (width, height, stride, alpha, bits, channels, mut bytes): ImageData,
) -> Option<Image> {
    if !(1..=512).contains(&width)
        || !(1..=512).contains(&height)
        || bits != 8
        || channels != if alpha { 4 } else { 3 }
        || stride < width * channels
        || stride > 2048
    {
        return None;
    }
    let stride = stride as usize;
    let last_row = (width * channels) as usize;
    let minimum = stride * (height as usize - 1) + last_row;
    if !(minimum..=stride * height as usize).contains(&bytes.len()) {
        return None;
    }
    bytes.truncate(minimum);
    Some(Image {
        width,
        height,
        stride,
        has_alpha: alpha,
        bytes,
    })
}

pub(super) fn invalid_args() -> anyhow::Error {
    anyhow!("invalid method arguments")
}

pub(super) fn body_markup(body: &str) -> Option<String> {
    let mut safe = String::with_capacity(body.len());
    let mut remainder = body;
    while let Some(index) = remainder.find(['<', '&']) {
        safe.push_str(&glib::markup_escape_text(&remainder[..index]));
        remainder = &remainder[index..];
        let token = [
            "<b>", "</b>", "<i>", "</i>", "<u>", "</u>", "&amp;", "&lt;", "&gt;", "&apos;",
            "&quot;",
        ]
        .iter()
        .find(|token| remainder.starts_with(**token));
        if let Some(token) = token {
            safe.push_str(token);
            remainder = &remainder[token.len()..];
        } else if remainder.starts_with("<br>") {
            safe.push('\n');
            remainder = &remainder[4..];
        } else {
            safe.push_str(if remainder.starts_with('<') {
                "&lt;"
            } else {
                "&amp;"
            });
            remainder = &remainder[1..];
        }
    }
    safe.push_str(&glib::markup_escape_text(remainder));
    gtk::pango::parse_markup(&safe, '\0').ok().map(|_| safe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_keeps_emphasis_and_escapes_foreign_attributes() {
        let safe = body_markup("<b>Hello</b> & <span foreground='red'>world</span>").unwrap();
        assert_eq!(
            safe,
            "<b>Hello</b> &amp; &lt;span foreground=&apos;red&apos;&gt;world&lt;/span&gt;"
        );
        assert!(body_markup("<b>unclosed").is_none());
    }

    #[test]
    fn image_padding_requires_every_pixel_and_bounds_each_dimension() {
        assert!(image_data((2, 2, 8, false, 8, 3, vec![0; 13])).is_none());
        assert!(image_data((2, 2, 8, false, 8, 3, vec![0; 14])).is_some());
        assert!(image_data((1, 513, 4, true, 8, 4, vec![0; 2052])).is_none());
        assert!(image_data((2, 2, 8, true, 8, 3, vec![0; 16])).is_none());
    }
}
