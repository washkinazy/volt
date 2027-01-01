use std::{cell::Cell, collections::BTreeMap, rc::Rc};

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
const MENU_INTERFACE: &str = "com.canonical.dbusmenu";
const MENU_PATH: &str = "/Menu";
const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";
const ROOT: i32 = 0;
const HISTORY: i32 = 1;
const DND: i32 = 2;
const ITEM_IDS: [i32; 3] = [ROOT, HISTORY, DND];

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
  <interface name="com.canonical.dbusmenu">
    <property name="Version" type="u" access="read"/>
    <property name="TextDirection" type="s" access="read"/>
    <property name="Status" type="s" access="read"/>
    <property name="IconThemePath" type="as" access="read"/>
    <method name="GetLayout">
      <arg type="i" direction="in"/><arg type="i" direction="in"/><arg type="as" direction="in"/>
      <arg type="u" direction="out"/><arg type="(ia{sv}av)" direction="out"/>
    </method>
    <method name="GetGroupProperties">
      <arg type="ai" direction="in"/><arg type="as" direction="in"/><arg type="a(ia{sv})" direction="out"/>
    </method>
    <method name="GetProperty">
      <arg type="i" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/>
    </method>
    <method name="Event">
      <arg type="i" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="in"/><arg type="u" direction="in"/>
    </method>
    <method name="AboutToShow"><arg type="i" direction="in"/><arg type="b" direction="out"/></method>
    <signal name="ItemsPropertiesUpdated"><arg type="a(ia{sv})"/><arg type="a(ias)"/></signal>
  </interface>
</node>
"#;

type MenuProperties = BTreeMap<&'static str, Variant>;

pub(super) struct Tray {
    connection: gio::DBusConnection,
    registrations: Option<[gio::RegistrationId; 2]>,
    _watcher: gio::SignalSubscription,
    pending: gio::Cancellable,
    dnd: Rc<Cell<bool>>,
}

pub(super) fn start(
    connection: &gio::DBusConnection,
    open_history: impl Fn() + 'static,
    toggle_dnd: impl Fn() + 'static,
) -> Result<Tray> {
    let node = gio::DBusNodeInfo::for_xml(XML).context("parse tray interfaces")?;
    let item_interface = node
        .lookup_interface(ITEM_INTERFACE)
        .context("look up tray item interface")?;
    let menu_interface = node
        .lookup_interface(MENU_INTERFACE)
        .context("look up tray menu interface")?;
    let dnd = Rc::new(Cell::new(false));
    let open_history = Rc::new(open_history);
    let menu_path = ObjectPath::try_from(MENU_PATH).context("parse tray menu object path")?;
    let item = connection
        .register_object(ITEM_PATH, &item_interface)
        .property({
            let dnd = dnd.clone();
            move |_, _, _, _, property| item_property(property, dnd.get(), &menu_path)
        })
        .method_call({
            let open_history = open_history.clone();
            move |_, _, _, _, method, _, invocation| {
                match method {
                    "Activate" | "ContextMenu" => open_history(),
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
            }
        })
        .build()
        .context("export tray item")?;
    let menu = connection
        .register_object(MENU_PATH, &menu_interface)
        .property(|_, _, _, _, property| menu_property(property))
        .method_call({
            let dnd = dnd.clone();
            move |_, _, _, _, method, params, invocation| match menu_call(
                method,
                &params,
                dnd.get(),
                &*open_history,
                &toggle_dnd,
            ) {
                Some(reply) => invocation.return_value(reply.as_ref()),
                None => invocation.return_dbus_error(
                    "org.freedesktop.DBus.Error.InvalidArgs",
                    "Invalid tray menu request",
                ),
            }
        })
        .build();
    let menu = match menu {
        Ok(menu) => menu,
        Err(error) => {
            let _ = connection.unregister_object(item);
            return Err(error).context("export tray menu");
        }
    };
    let pending = gio::Cancellable::new();
    let watcher = watch(connection, &pending);
    Ok(Tray {
        connection: connection.clone(),
        registrations: Some([item, menu]),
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

        let properties = MenuProperties::from([("toggle-state", i32::from(enabled).to_variant())]);
        let changed = vec![(DND, properties)];
        let removed: Vec<(i32, Vec<&str>)> = Vec::new();
        if let Err(error) = self.connection.emit_signal(
            None,
            MENU_PATH,
            MENU_INTERFACE,
            "ItemsPropertiesUpdated",
            Some(&(changed, removed).to_variant()),
        ) {
            eprintln!("waynotice: update tray menu: {error}");
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        use gtk::gio::prelude::CancellableExt;

        self.pending.cancel();
        if let Some(registrations) = self.registrations.take() {
            for id in registrations {
                let _ = self.connection.unregister_object(id);
            }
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

fn menu_property(property: &str) -> Variant {
    match property {
        "Version" => 3_u32.to_variant(),
        "TextDirection" => "ltr".to_variant(),
        "Status" => "normal".to_variant(),
        "IconThemePath" => Vec::<&str>::new().to_variant(),
        _ => unreachable!("GDBus only dispatches declared properties"),
    }
}

fn menu_properties(id: i32, dnd: bool, names: &[String]) -> MenuProperties {
    let mut properties = match id {
        ROOT => MenuProperties::from([("children-display", "submenu".to_variant())]),
        HISTORY => MenuProperties::from([("label", "Notification History".to_variant())]),
        DND => MenuProperties::from([
            ("label", "Do Not Disturb".to_variant()),
            ("toggle-type", "checkmark".to_variant()),
            ("toggle-state", i32::from(dnd).to_variant()),
        ]),
        _ => MenuProperties::new(),
    };
    properties.insert("enabled", true.to_variant());
    properties.insert("visible", true.to_variant());
    if !names.is_empty() {
        properties.retain(|key, _| names.iter().any(|name| name.as_str() == *key));
    }
    properties
}

fn menu_call(
    method: &str,
    params: &Variant,
    dnd: bool,
    open_history: &dyn Fn(),
    toggle_dnd: &dyn Fn(),
) -> Option<Option<Variant>> {
    let result = match method {
        "GetLayout" => {
            let (id, depth, names) = params.get::<(i32, i32, Vec<String>)>()?;
            if !ITEM_IDS.contains(&id) || depth < -1 {
                return None;
            }
            let children = if id == ROOT && depth != 0 {
                [HISTORY, DND]
                    .into_iter()
                    .map(|id| {
                        (id, menu_properties(id, dnd, &names), Vec::<Variant>::new()).to_variant()
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let layout = (id, menu_properties(id, dnd, &names), children);
            Some((1_u32, layout).to_variant())
        }
        "GetGroupProperties" => {
            let (ids, names) = params.get::<(Vec<i32>, Vec<String>)>()?;
            let ids = if ids.is_empty() {
                &ITEM_IDS
            } else {
                ids.as_slice()
            };
            let properties: Vec<_> = ids
                .iter()
                .filter(|id| ITEM_IDS.contains(id))
                .map(|&id| (id, menu_properties(id, dnd, &names)))
                .collect();
            Some((properties,).to_variant())
        }
        "GetProperty" => {
            let (id, property) = params.get::<(i32, String)>()?;
            if !ITEM_IDS.contains(&id) {
                return None;
            }
            let value = menu_properties(id, dnd, &[]).remove(property.as_str())?;
            Some((value,).to_variant())
        }
        "Event" => {
            let (id, event, _, _) = params.get::<(i32, String, Variant, u32)>()?;
            if event == "clicked" {
                match id {
                    HISTORY => open_history(),
                    DND => toggle_dnd(),
                    _ => return None,
                }
            }
            None
        }
        "AboutToShow" => {
            let (id,) = params.get::<(i32,)>()?;
            if !ITEM_IDS.contains(&id) {
                return None;
            }
            Some((false,).to_variant())
        }
        _ => return None,
    };
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_tray_states_export_distinct_white_glyphs_without_theme_lookup() {
        let menu = ObjectPath::try_from(MENU_PATH).unwrap();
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
    fn menu_layout_exports_the_checked_dnd_action() {
        type Layout = (i32, BTreeMap<String, Variant>, Vec<Variant>);

        let params = (0_i32, 1_i32, vec!["label", "toggle-state"]).to_variant();
        let reply = menu_call("GetLayout", &params, true, &|| {}, &|| {})
            .flatten()
            .expect("menu layout reply");
        let (_, (_, _, children)) = reply.get::<(u32, Layout)>().expect("menu layout type");
        let (id, properties, _) = children[1].get::<Layout>().expect("DND action");
        assert_eq!(id, DND);
        assert_eq!(properties["toggle-state"].get::<i32>(), Some(1));

        let toggled = Cell::new(false);
        let params = (DND, "clicked", 0_i32.to_variant(), 0_u32).to_variant();
        assert!(matches!(
            menu_call("Event", &params, true, &|| {}, &|| toggled.set(true)),
            Some(None)
        ));
        assert!(toggled.get());
    }
}
