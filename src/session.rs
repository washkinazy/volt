use std::{
    collections::hash_map::DefaultHasher,
    env,
    fs::{self, File, OpenOptions, TryLockError},
    hash::{Hash, Hasher},
    io,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
        net::{UnixDatagram, UnixStream},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use rustix::process::{geteuid, getuid};
use wayland_client::Connection;

use crate::Indicator;

pub struct Session {
    base: PathBuf,
    display: DisplaySocket,
}

impl Session {
    pub fn current() -> Result<Self> {
        let uid = getuid();
        ensure!(
            uid == geteuid() && !uid.is_root(),
            "run Volt as the logged-in user"
        );
        ensure!(
            env::var_os("WAYLAND_SOCKET").is_none(),
            "Volt requires a named Wayland socket (WAYLAND_DISPLAY)"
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
            "Volt needs a private XDG_RUNTIME_DIR owned by the current user"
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
            base: runtime.join(format!("volt-{:016x}", hash.finish())),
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
            .with_context(|| format!("open the Volt {name} file"))?;
        let metadata = lock.metadata()?;
        ensure!(
            metadata.is_file() && metadata.uid() == getuid().as_raw(),
            "the Volt {name} lock must be a user-owned regular file"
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
                Err(TryLockError::WouldBlock) => bail!("the Volt {backend} control is still busy"),
                Err(TryLockError::Error(error)) => {
                    return Err(error).context("serialize Volt media commands");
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
            Err(TryLockError::Error(error)) => Err(error).context("lock the Volt daemon"),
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
            .context("start the Volt daemon")?;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if send()? {
                return Ok(());
            }
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "Volt daemon exited with {status}");
            }
            thread::sleep(Duration::from_millis(25));
        }
        bail!("the Volt daemon did not become ready")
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
            "the Wayland display socket changed while Volt was starting"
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
    pub fn connect(&self) -> Result<Connection> {
        let stream = UnixStream::connect(&self.display.path)
            .context("connect to the Wayland display socket")?;
        self.display.verify()?;
        Connection::from_socket(stream).context("connect to Wayland")
    }

    pub fn listen(self) -> Result<Server> {
        self.display.verify()?;
        remove_socket(&self.path)?;
        let socket = UnixDatagram::bind(&self.path).context("bind the Volt daemon socket")?;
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
                "the Volt socket path is already in use"
            );
            fs::remove_file(path).context("remove the old Volt socket")
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).context("inspect the old Volt socket"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{fs::symlink, net::UnixListener};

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
