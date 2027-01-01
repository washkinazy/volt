use std::{cell::Cell, rc::Rc};

use anyhow::{Context, Result};
use gtk::{
    gio,
    glib::{
        Variant,
        variant::{ObjectPath, ToVariant},
    },
};

const ITEM_INTERFACE: &str = "org.kde.StatusNotifierItem";
const ITEM_PATH: &str = "/StatusNotifierItem";
const WATCHER_INTERFACE: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const NO_MENU_PATH: &str = "/";
const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";

const XML: &str = r#"
<node>
  <interface name="org.kde.StatusNotifierItem">
    <property name="Category" type="s" access="read"/>
    <property name="Id" type="s" access="read"/>
    <property name="Title" type="s" access="read"/>
    <property name="Status" type="s" access="read"/>
    <property name="WindowId" type="i" access="read"/>
    <property name="IconName" type="s" access="read"/>
    <property name="IconPixmap" type="a(iiay)" access="read"/>
    <property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
    <property name="ItemIsMenu" type="b" access="read"/>
    <property name="Menu" type="o" access="read"/>
    <method name="Activate"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
    <method name="SecondaryActivate"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
    <method name="ContextMenu"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
    <method name="Scroll"><arg type="i" direction="in"/><arg type="s" direction="in"/></method>
    <signal name="NewIcon"/>
    <signal name="NewToolTip"/>
  </interface>
</node>
"#;

pub(super) struct Tray {
    connection: gio::DBusConnection,
    registration: Option<gio::RegistrationId>,
    _watcher: gio::SignalSubscription,
    pending: gio::Cancellable,
    dnd: Rc<Cell<bool>>,
}

pub(super) fn start(
    connection: &gio::DBusConnection,
    toggle_history: impl Fn() + 'static,
    toggle_dnd: impl Fn() + 'static,
) -> Result<Tray> {
    let node = gio::DBusNodeInfo::for_xml(XML).context("parse tray interfaces")?;
    let item_interface = node
        .lookup_interface(ITEM_INTERFACE)
        .context("look up tray item interface")?;
    let dnd = Rc::new(Cell::new(false));
    let menu_path = ObjectPath::try_from(NO_MENU_PATH).context("parse empty tray menu path")?;
    let item = connection
        .register_object(ITEM_PATH, &item_interface)
        .property({
            let dnd = dnd.clone();
            move |_, _, _, _, property| item_property(property, dnd.get(), &menu_path)
        })
        .method_call(move |_, _, _, _, method, _, invocation| {
            match method {
                "Activate" => toggle_history(),
                "ContextMenu" => toggle_dnd(),
                "SecondaryActivate" | "Scroll" => {}
                _ => {
                    invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.UnknownMethod",
                        "Unknown tray item method",
                    );
                    return;
                }
            }
            invocation.return_value(None);
        })
        .build()
        .context("export tray item")?;
    let pending = gio::Cancellable::new();
    let watcher = watch(connection, &pending);
    Ok(Tray {
        connection: connection.clone(),
        registration: Some(item),
        _watcher: watcher,
        pending,
        dnd,
    })
}

impl Tray {
    pub(super) fn set_dnd(&self, enabled: bool) {
        if self.dnd.replace(enabled) == enabled {
            return;
        }

        for signal in ["NewIcon", "NewToolTip"] {
            let result = self
                .connection
                .emit_signal(None, ITEM_PATH, ITEM_INTERFACE, signal, None);
            if let Err(error) = result {
                eprintln!("waynotice: update tray item: {error}");
            }
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        use gtk::gio::prelude::CancellableExt;

        self.pending.cancel();
        if let Some(id) = self.registration.take() {
            let _ = self.connection.unregister_object(id);
        }
    }
}

fn watch(connection: &gio::DBusConnection, pending: &gio::Cancellable) -> gio::SignalSubscription {
    let watcher = connection.subscribe_to_signal(
        Some(BUS),
        Some(BUS),
        Some("NameOwnerChanged"),
        Some(BUS_PATH),
        Some(WATCHER_INTERFACE),
        gio::DBusSignalFlags::NONE,
        {
            let pending = pending.clone();
            move |signal| {
                if let Some((_, _, owner)) = signal.parameters.get::<(String, String, String)>()
                    && !owner.is_empty()
                {
                    register(signal.connection, &owner, &pending);
                }
            }
        },
    );

    // Subscribe first so a watcher arriving during startup cannot be missed.
    connection.call(
        Some(BUS),
        BUS_PATH,
        BUS,
        "GetNameOwner",
        Some(&(WATCHER_INTERFACE,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        2000,
        Some(pending),
        {
            let connection = connection.clone();
            let pending = pending.clone();
            move |result| match result {
                Ok(reply) => {
                    if let Some((owner,)) = reply.get::<(String,)>() {
                        register(&connection, &owner, &pending);
                    }
                }
                Err(error) => log_watcher_error(&error),
            }
        },
    );
    watcher
}

fn register(connection: &gio::DBusConnection, owner: &str, pending: &gio::Cancellable) {
    connection.call(
        Some(owner),
        WATCHER_PATH,
        WATCHER_INTERFACE,
        "RegisterStatusNotifierItem",
        Some(&(ITEM_PATH,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        2000,
        Some(pending),
        |result| {
            if let Err(error) = result {
                log_watcher_error(&error);
            }
        },
    );
}

fn log_watcher_error(error: &gtk::glib::Error) {
    if !error.matches(gio::DBusError::NameHasNoOwner)
        && !error.matches(gio::DBusError::ServiceUnknown)
        && !error.matches(gio::IOErrorEnum::Cancelled)
    {
        eprintln!("waynotice: register tray item: {error}");
    }
}

fn item_property(property: &str, dnd: bool, menu_path: &ObjectPath) -> Variant {
    match property {
        "Category" => "Communications".to_variant(),
        "Id" => "waynotice".to_variant(),
        "Title" => "Waynotice".to_variant(),
        "Status" => "Active".to_variant(),
        "WindowId" => 0_i32.to_variant(),
        "IconName" => "".to_variant(),
        "IconPixmap" => icon_pixmaps(dnd).to_variant(),
        "ToolTip" => (
            "",
            icon_pixmaps(dnd),
            "Waynotice",
            if dnd {
                "Do Not Disturb is on"
            } else {
                "Notification history"
            },
        )
            .to_variant(),
        "ItemIsMenu" => false.to_variant(),
        "Menu" => menu_path.to_variant(),
        _ => unreachable!("GDBus only dispatches declared properties"),
    }
}

// The panel displays these bundled ARGB icons directly, independent of its icon theme.
fn icon_pixmaps(dnd: bool) -> Vec<(i32, i32, Vec<u8>)> {
    macro_rules! bell_assets {
        ($name:literal) => {
            [
                (
                    18,
                    include_bytes!(concat!("../../assets/tray/", $name, "-18.argb")).as_slice(),
                ),
                (
                    32,
                    include_bytes!(concat!("../../assets/tray/", $name, "-32.argb")).as_slice(),
                ),
                (
                    48,
                    include_bytes!(concat!("../../assets/tray/", $name, "-48.argb")).as_slice(),
                ),
            ]
        };
    }
    let assets = if dnd {
        bell_assets!("bell-muted")
    } else {
        bell_assets!("bell")
    };
    assets
        .into_iter()
        .map(|(size, bytes)| (size, size, bytes.to_vec()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_tray_states_export_distinct_white_glyphs_without_theme_lookup() {
        let menu = ObjectPath::try_from(NO_MENU_PATH).unwrap();
        let mut variants = Vec::new();
        for dnd in [false, true] {
            assert_eq!(item_property("IconName", dnd, &menu).str(), Some(""));
            let icons = item_property("IconPixmap", dnd, &menu)
                .get::<Vec<(i32, i32, Vec<u8>)>>()
                .unwrap();
            for (width, height, argb) in &icons {
                assert_eq!(argb.len(), (*width * *height * 4) as usize);
                let (pixels, remainder) = argb.as_chunks::<4>();
                assert!(remainder.is_empty());
                assert!(pixels.contains(&[255; 4]));
                assert!(
                    pixels
                        .iter()
                        .filter(|pixel| pixel[0] != 0)
                        .all(|pixel| pixel[1..] == [255; 3])
                );
            }
            variants.push(icons);
        }
        assert_ne!(variants[0], variants[1]);
    }

    #[test]
    fn exports_no_menu_so_the_host_sends_clicks_directly() {
        let path = ObjectPath::try_from(NO_MENU_PATH).unwrap();
        assert_eq!(
            item_property("Menu", false, &path).get::<ObjectPath>(),
            Some(path.clone())
        );
        assert_eq!(path.as_str(), "/");
        assert_eq!(
            item_property("ItemIsMenu", false, &path).get::<bool>(),
            Some(false)
        );
    }
}
