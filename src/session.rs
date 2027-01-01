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
        fs::{FileExt, FileTypeExt, MetadataExt, OpenOptionsExt},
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

use crate::{Indicator, controls};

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

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DaemonMode {
    Standalone,
    Notifications,
}

impl DaemonMode {
    fn socket_path(self, base: &Path) -> PathBuf {
        base.with_extension(match self {
            Self::Standalone => "sock",
            Self::Notifications => "notify.sock",
        })
    }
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
            .read(true)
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
                base: self.base.clone(),
                display: self.display.clone(),
            })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error).context("lock the Waynotice daemon"),
        }
    }

    pub fn publish(
        &self,
        indicator: Indicator,
        mode: DaemonMode,
        control_lock: File,
    ) -> Result<()> {
        let notifier = UnixDatagram::unbound()?;
        notifier.set_write_timeout(Some(Duration::from_millis(500)))?;
        let path = mode.socket_path(&self.base);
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
        let generation = record_media_change(&control_lock)?;
        if send()? {
            return Ok(());
        }
        let mut child = match mode {
            DaemonMode::Standalone => Some(
                Command::new(env::current_exe()?)
                    .arg("daemon")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .process_group(0)
                    .spawn()
                    .context("start the Waynotice OSD daemon")?,
            ),
            DaemonMode::Notifications => {
                // The media change completed. Later key presses can apply their changes
                // while systemd starts the notification daemon.
                control_lock
                    .unlock()
                    .context("release the media control lock before starting Waynotice")?;
                controls::command(
                    "systemctl",
                    &["--user", "--no-block", "start", "waynotice.service"],
                )
                .context("start waynotice.service for the media indicator")?;
                None
            }
        };
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            match mode {
                DaemonMode::Standalone if send()? => return Ok(()),
                DaemonMode::Standalone => {}
                DaemonMode::Notifications => match control_lock.try_lock() {
                    Ok(()) => {
                        // Send while holding the lock so another key cannot change the
                        // backend between the generation check and the OSD update.
                        if media_generation(&control_lock)? != generation || send()? {
                            return Ok(());
                        }
                        control_lock.unlock().context(
                            "release the media control lock while waiting for Waynotice",
                        )?;
                    }
                    Err(TryLockError::WouldBlock) => {}
                    Err(TryLockError::Error(error)) => {
                        return Err(error).context("check for a newer Waynotice media change");
                    }
                },
            }

            if let Some(child) = &mut child
                && let Some(status) = child.try_wait()?
            {
                ensure!(
                    status.success(),
                    "Waynotice OSD daemon exited with {status}"
                );
            }
            thread::sleep(Duration::from_millis(25));
        }
        match mode {
            DaemonMode::Standalone => bail!("the Waynotice OSD daemon did not become ready"),
            DaemonMode::Notifications => {
                bail!(
                    "waynotice.service did not become ready for this Wayland session; see systemctl --user status waynotice.service"
                )
            }
        }
    }
}

fn record_media_change(lock: &File) -> Result<u64> {
    let generation = media_generation(lock)?.wrapping_add(1);
    lock.write_all_at(&generation.to_le_bytes(), 0)
        .context("record the latest Waynotice media change")?;
    Ok(generation)
}

fn media_generation(lock: &File) -> Result<u64> {
    let mut bytes = [0; 8];
    match lock.read_exact_at(&mut bytes, 0) {
        Ok(()) => Ok(u64::from_le_bytes(bytes)),
        // Older builds left the lock file empty.
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(0),
        Err(error) => Err(error).context("read the Waynotice media generation"),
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
    base: PathBuf,
    display: DisplaySocket,
}

impl Claim {
    pub fn listen(self, mode: DaemonMode) -> Result<Server> {
        self.display.verify()?;
        let mut listener = Listener::bind(DaemonMode::Standalone.socket_path(&self.base))?;
        if mode == DaemonMode::Notifications {
            let path = mode.socket_path(&self.base);
            remove_socket(&path)?;
            // Both names deliver to one queue and preserve the order of mixed media commands.
            fs::hard_link(&listener.path, &path).context("publish the notification-mode socket")?;
            listener.managed_path = Some(path);
        }
        Ok(Server {
            listener,
            _lock: self.lock,
        })
    }
}

pub struct Server {
    // Drop both filesystem names before releasing the display lock.
    listener: Listener,
    _lock: File,
}

impl Server {
    pub fn socket(&self) -> &UnixDatagram {
        &self.listener.socket
    }
}

struct Listener {
    socket: UnixDatagram,
    path: PathBuf,
    managed_path: Option<PathBuf>,
}

impl Listener {
    fn bind(path: PathBuf) -> Result<Self> {
        remove_socket(&path)?;
        let socket = UnixDatagram::bind(&path).context("bind the Waynotice daemon socket")?;
        let listener = Self {
            socket,
            path,
            managed_path: None,
        };
        listener.socket.set_nonblocking(true)?;
        Ok(listener)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(path) = &self.managed_path {
            let _ = remove_socket(path);
        }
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
    fn media_generation_changes_across_lock_holders() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("speaker-lock");
        let open = || {
            OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(&path)
        };
        let first = open()?;
        first.lock()?;
        assert_eq!(media_generation(&first)?, 0);
        let earlier = record_media_change(&first)?;
        first.unlock()?;

        let second = open()?;
        second.lock()?;
        let latest = record_media_change(&second)?;
        assert_ne!(earlier, latest);
        second.unlock()?;

        first.lock()?;
        assert_eq!(media_generation(&first)?, latest);
        Ok(())
    }

    #[test]
    fn only_the_full_daemon_owns_the_notification_mode_socket() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("wayland-test");
        let _compositor = UnixListener::bind(&path)?;
        let session = Session {
            base: directory.path().join("waynotice"),
            display: DisplaySocket {
                identity: socket_identity(&path)?,
                path,
            },
        };
        let managed_path = DaemonMode::Notifications.socket_path(&session.base);
        let shared_path = DaemonMode::Standalone.socket_path(&session.base);
        let notifier = UnixDatagram::unbound()?;

        let standalone = session
            .claim()?
            .context("claim standalone session")?
            .listen(DaemonMode::Standalone)?;
        assert_eq!(
            notifier.send_to(b"test", &managed_path).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert!(session.claim()?.is_none());
        drop(standalone);

        fs::write(&managed_path, b"user file")?;
        assert!(
            session
                .claim()?
                .context("claim full session")?
                .listen(DaemonMode::Notifications)
                .is_err()
        );
        assert!(!shared_path.exists());
        assert_eq!(fs::read(&managed_path)?, b"user file");
        fs::remove_file(&managed_path)?;

        let combined = session
            .claim()?
            .context("claim full session")?
            .listen(DaemonMode::Notifications)?;
        notifier.send_to(b"old", &shared_path)?;
        notifier.send_to(b"new", &managed_path)?;
        notifier.send_to(b"end", &shared_path)?;
        let mut buffer = [0; 3];
        for expected in [b"old", b"new", b"end"] {
            assert_eq!(combined.socket().recv(&mut buffer)?, 3);
            assert_eq!(&buffer, expected);
        }

        let stale_path = directory.path().join("stale.sock");
        fs::hard_link(&managed_path, &stale_path)?;
        drop(combined);
        assert!(!shared_path.exists());
        assert!(!managed_path.exists());
        fs::rename(&stale_path, &managed_path)?;
        let _standalone = session
            .claim()?
            .context("claim standalone session")?
            .listen(DaemonMode::Standalone)?;
        assert_eq!(
            notifier
                .send_to(b"stale", &managed_path)
                .unwrap_err()
                .kind(),
            io::ErrorKind::ConnectionRefused
        );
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
