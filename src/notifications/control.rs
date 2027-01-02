use std::{
    cell::RefCell,
    env, fs, io,
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    rc::Rc,
};

use anyhow::{Context, Result, ensure};
use gtk::{gio, glib, prelude::*};
use rustix::process::getuid;

pub(super) const INTERFACE: &str = "io.github.washkinazy.Waynotice";
pub(super) const OBJECT: &str = "/io/github/washkinazy/Waynotice";

const XML: &str = r#"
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

pub(super) fn path(connection: &gio::DBusConnection) -> Result<PathBuf> {
    let runtime =
        env::var_os("XDG_RUNTIME_DIR").context("set XDG_RUNTIME_DIR to your session directory")?;
    path_in(Path::new(&runtime), connection)
}

pub(super) fn path_in(runtime: &Path, connection: &gio::DBusConnection) -> Result<PathBuf> {
    let metadata = runtime.metadata().context("inspect XDG_RUNTIME_DIR")?;
    ensure!(
        runtime.is_absolute()
            && metadata.is_dir()
            && metadata.uid() == getuid().as_raw()
            && metadata.mode() & 0o077 == 0,
        "Waynotice needs a private XDG_RUNTIME_DIR owned by the current user"
    );
    // Notification ownership is scoped to the session bus, even if separate
    // sessions share a runtime directory or a client has no Wayland display.
    let guid = connection.guid();
    ensure!(gio::dbus_is_guid(&guid), "invalid session D-Bus identifier");
    Ok(runtime.join(format!("waynotice-{guid}.control")))
}

struct Socket {
    path: PathBuf,
    identity: (u64, u64),
}

impl Drop for Socket {
    fn drop(&mut self) {
        if let Ok(metadata) = fs::symlink_metadata(&self.path)
            && metadata.file_type().is_socket()
            && (metadata.dev(), metadata.ino()) == self.identity
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(super) struct Server {
    server: gio::DBusServer,
    peers: Rc<RefCell<Vec<gio::DBusConnection>>>,
    _socket: Socket,
}

impl Server {
    // Call only after acquiring the notification name for this session bus.
    pub(super) fn start(
        path: PathBuf,
        handler: impl Fn(&str, &glib::Variant) -> Result<Option<glib::Variant>> + 'static,
    ) -> Result<Self> {
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                ensure!(
                    metadata.file_type().is_socket() && metadata.uid() == getuid().as_raw(),
                    "the Waynotice control path is already in use"
                );
                fs::remove_file(&path).context("remove the old Waynotice control socket")?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("inspect the Waynotice control socket"),
        }

        // D-Bus addresses are text, but a Unix path can contain arbitrary bytes.
        let escaped_path: String = path
            .as_os_str()
            .as_bytes()
            .iter()
            .map(|byte| format!("%{byte:02X}"))
            .collect();
        let address = format!("unix:path={escaped_path}");
        let observer = gio::DBusAuthObserver::new();
        observer.connect_allow_mechanism(|_, mechanism| mechanism == "EXTERNAL");
        let server = gio::DBusServer::new_sync(
            &address,
            gio::DBusServerFlags::AUTHENTICATION_REQUIRE_SAME_USER,
            &gio::dbus_generate_guid(),
            Some(&observer),
            gio::Cancellable::NONE,
        )
        .context("listen on the Waynotice control socket")?;
        let metadata = fs::symlink_metadata(&path).context("inspect the new control socket")?;
        let socket = Socket {
            path,
            identity: (metadata.dev(), metadata.ino()),
        };
        fs::set_permissions(&socket.path, fs::Permissions::from_mode(0o600))
            .context("restrict the Waynotice control socket")?;

        let interface = gio::DBusNodeInfo::for_xml(XML)?
            .lookup_interface(INTERFACE)
            .context("find the Waynotice control interface")?;
        let peers = Rc::new(RefCell::new(Vec::<gio::DBusConnection>::new()));
        let handler = Rc::new(handler);
        server.connect_new_connection({
            let peers = peers.clone();
            move |_, peer| {
                let mut peers = peers.borrow_mut();
                peers.retain(|peer| !peer.is_closed());
                if peers.len() >= 16 {
                    return false;
                }
                let handler = handler.clone();
                let registration = peer
                    .register_object(OBJECT, &interface)
                    .method_call(move |_, _, _, _, method, parameters, invocation| {
                        match handler(method, &parameters) {
                            Ok(result) => invocation.return_value(result.as_ref()),
                            Err(error) => invocation.return_dbus_error(
                                "org.freedesktop.DBus.Error.Failed",
                                &format!("{error:#}"),
                            ),
                        }
                    })
                    .build();
                if let Err(error) = registration {
                    eprintln!("waynotice: register control interface: {error}");
                    return false;
                }
                peers.push(peer.clone());
                true
            }
        });
        server.start();
        Ok(Self {
            server,
            peers,
            _socket: socket,
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.server.stop();
        for peer in self.peers.borrow_mut().drain(..) {
            let _ = peer.close_sync(gio::Cancellable::NONE);
        }
    }
}

pub(super) fn call(
    path: &Path,
    method: &str,
    parameters: Option<&glib::Variant>,
) -> Result<glib::Variant> {
    let metadata = fs::symlink_metadata(path).context("find the Waynotice control socket")?;
    ensure!(
        metadata.file_type().is_socket()
            && metadata.uid() == getuid().as_raw()
            && metadata.mode() & 0o077 == 0,
        "the Waynotice control socket must be private and user-owned"
    );
    let client = gio::SocketClient::new();
    client.set_timeout(2);
    let socket = SocketClientExt::connect(
        &client,
        &gio::UnixSocketAddress::new(path),
        gio::Cancellable::NONE,
    )
    .context("connect to the Waynotice control socket")?;
    let peer = gio::DBusConnection::new_sync(
        &socket,
        None,
        gio::DBusConnectionFlags::AUTHENTICATION_CLIENT,
        None,
        gio::Cancellable::NONE,
    )
    .context("authenticate with the Waynotice control socket")?;
    peer.call_sync(
        None,
        OBJECT,
        INTERFACE,
        method,
        parameters,
        None,
        gio::DBusCallFlags::NONE,
        2000,
        gio::Cancellable::NONE,
    )
    .with_context(|| format!("call Waynotice {method}"))
}
