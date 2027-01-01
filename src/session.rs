use std::{
    collections::hash_map::DefaultHasher,
    env,
    ffi::OsStr,
    fs::{self, File, OpenOptions, TryLockError},
    hash::{Hash, Hasher},
    io,
    os::linux::net::SocketAddrExt,
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
        net::{SocketAddr, UnixDatagram},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use rustix::process::{geteuid, getuid};

use crate::Indicator;

pub(crate) fn notify_ready() -> Result<()> {
    if let Some(address) = env::var_os("NOTIFY_SOCKET") {
        send_readiness(&address).context("notify systemd that Waynotice is ready")?;
    }
    Ok(())
}

fn send_readiness(address: &OsStr) -> io::Result<()> {
    let address = if let Some(name) = address.as_bytes().strip_prefix(b"@") {
        SocketAddr::from_abstract_name(name)?
    } else if Path::new(address).is_absolute() {
        SocketAddr::from_pathname(address)?
    } else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a filesystem or abstract Unix notification socket",
        ));
    };
    let socket = UnixDatagram::unbound()?;
    socket.set_nonblocking(true)?;
    socket.send_to_addr(b"READY=1", &address)?;
    Ok(())
}

pub struct Session {
    base: PathBuf,
    display: DisplaySocket,
}

impl Session {
    pub fn current() -> Result<Self> {
        let uid = getuid();
        ensure!(
            uid == geteuid() && !uid.is_root(),
            "run Waynotice as the logged-in user"
        );
        ensure!(
            env::var_os("WAYLAND_SOCKET").is_none(),
            "Waynotice requires a named Wayland socket (WAYLAND_DISPLAY)"
        );
        let runtime = PathBuf::from(
            env::var_os("XDG_RUNTIME_DIR")
                .context("set XDG_RUNTIME_DIR to your session directory")?,
        );
        let metadata = runtime.metadata().context("inspect XDG_RUNTIME_DIR")?;
        ensure!(
            runtime.is_absolute()
                && metadata.is_dir()
                && metadata.uid() == uid.as_raw()
                && metadata.mode() & 0o077 == 0,
            "Waynotice needs a private XDG_RUNTIME_DIR owned by the current user"
        );
        let name = env::var_os("WAYLAND_DISPLAY").unwrap_or_else(|| "wayland-0".into());
        let path = runtime.join(name);
        let display = DisplaySocket {
            identity: socket_identity(&path)?,
            path,
        };
        let mut hash = DefaultHasher::new();
        display.identity.hash(&mut hash);
        Ok(Self {
            base: runtime.join(format!("waynotice-{:016x}", hash.finish())),
            display,
        })
    }

    fn open_lock(&self, name: &str) -> Result<File> {
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(self.base.with_extension(name))
            .with_context(|| format!("open the Waynotice {name} file"))?;
        let metadata = lock.metadata()?;
        ensure!(
            metadata.is_file() && metadata.uid() == getuid().as_raw(),
            "the Waynotice {name} lock must be a user-owned regular file"
        );
        Ok(lock)
    }

    pub fn lock_controls(&self, backend: &str) -> Result<File> {
        let lock = self.open_lock(backend)?;
        let deadline = Instant::now() + Duration::from_millis(700);
        loop {
            match lock.try_lock() {
                Ok(()) => return Ok(lock),
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(TryLockError::WouldBlock) => {
                    bail!("the Waynotice {backend} control is still busy")
                }
                Err(TryLockError::Error(error)) => {
                    return Err(error).context("serialize Waynotice media commands");
                }
            }
        }
    }

    pub fn claim(&self) -> Result<Option<Claim>> {
        let lock = self.open_lock("lock")?;
        match lock.try_lock() {
            Ok(()) => Ok(Some(Claim {
                lock,
                path: self.base.with_extension("sock"),
                display: self.display.clone(),
            })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error).context("lock the Waynotice daemon"),
        }
    }

    pub fn publish(&self, indicator: Indicator) -> Result<()> {
        let notifier = UnixDatagram::unbound()?;
        notifier.set_write_timeout(Some(Duration::from_millis(500)))?;
        let path = self.base.with_extension("sock");
        let payload = indicator.encode();
        let send = || -> Result<bool> {
            self.display.verify()?;
            match notifier.send_to(&payload, &path) {
                Ok(_) => Ok(true),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    Ok(false)
                }
                Err(error) => Err(error).context("send the OSD update"),
            }
        };
        if send()? {
            return Ok(());
        }
        let mut child = Command::new(env::current_exe()?)
            .arg("daemon")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .process_group(0)
            .spawn()
            .context("start the Waynotice daemon")?;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if send()? {
                return Ok(());
            }
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "Waynotice daemon exited with {status}");
            }
            thread::sleep(Duration::from_millis(25));
        }
        bail!("the Waynotice daemon did not become ready")
    }
}

#[derive(Clone)]
struct DisplaySocket {
    path: PathBuf,
    identity: (u64, u64),
}

impl DisplaySocket {
    fn verify(&self) -> Result<()> {
        ensure!(
            socket_identity(&self.path)? == self.identity,
            "the Wayland display socket changed while Waynotice was starting"
        );
        Ok(())
    }
}

fn socket_identity(path: &Path) -> Result<(u64, u64)> {
    let metadata = path
        .metadata()
        .context("inspect the Wayland display socket")?;
    ensure!(
        metadata.file_type().is_socket(),
        "the Wayland display path is not a socket"
    );
    Ok((metadata.dev(), metadata.ino()))
}

pub struct Claim {
    lock: File,
    path: PathBuf,
    display: DisplaySocket,
}

impl Claim {
    pub fn listen(self) -> Result<Server> {
        self.display.verify()?;
        remove_socket(&self.path)?;
        let socket = UnixDatagram::bind(&self.path).context("bind the Waynotice daemon socket")?;
        let server = Server {
            _lock: self.lock,
            socket,
            path: self.path,
        };
        server.socket.set_nonblocking(true)?;
        Ok(server)
    }
}

pub struct Server {
    _lock: File,
    pub socket: UnixDatagram,
    path: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = remove_socket(&self.path);
    }
}

fn remove_socket(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            ensure!(
                metadata.file_type().is_socket(),
                "the Waynotice socket path is already in use"
            );
            fs::remove_file(path).context("remove the old Waynotice socket")
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).context("inspect the old Waynotice socket"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{fs::symlink, net::UnixListener};

    #[test]
    fn sends_systemd_readiness_to_a_private_socket() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let path = temporary.path().join("notify");
        let listener = UnixDatagram::bind(&path)?;
        listener.set_read_timeout(Some(Duration::from_secs(1)))?;
        send_readiness(path.as_os_str())?;
        let mut payload = [0; 32];
        let count = listener.recv(&mut payload)?;
        assert_eq!(&payload[..count], b"READY=1");

        let name = path.as_os_str().as_bytes();
        let abstract_address = SocketAddr::from_abstract_name(name)?;
        let abstract_listener = UnixDatagram::bind_addr(&abstract_address)?;
        abstract_listener.set_read_timeout(Some(Duration::from_secs(1)))?;
        let address = std::ffi::OsString::from(format!("@{}", path.display()));
        send_readiness(&address)?;
        let count = abstract_listener.recv(&mut payload)?;
        assert_eq!(&payload[..count], b"READY=1");
        assert!(send_readiness(OsStr::new("relative/path")).is_err());
        Ok(())
    }

    #[test]
    fn socket_aliases_share_identity_and_replacements_do_not() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("wayland-test");
        let original = UnixListener::bind(&path)?;
        let alias = directory.path().join("alias");
        symlink(&path, &alias)?;
        let display = DisplaySocket {
            identity: socket_identity(&path)?,
            path: path.clone(),
        };
        assert_eq!(socket_identity(&alias)?, display.identity);
        display.verify()?;

        fs::rename(&path, directory.path().join("previous-wayland-test"))?;
        let replacement = UnixListener::bind(&path)?;
        assert!(display.verify().is_err());
        assert_ne!(socket_identity(&alias)?, display.identity);
        drop((original, replacement));
        Ok(())
    }
}
