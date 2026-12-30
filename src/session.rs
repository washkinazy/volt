use std::{
    collections::hash_map::DefaultHasher,
    env,
    fs::{self, File, OpenOptions, TryLockError},
    hash::{Hash, Hasher},
    io,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
        net::UnixDatagram,
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};

use crate::Indicator;

pub struct Session {
    base: PathBuf,
}

impl Session {
    pub fn current() -> Result<Self> {
        let runtime = PathBuf::from(
            env::var_os("XDG_RUNTIME_DIR")
                .context("set XDG_RUNTIME_DIR to your session directory")?,
        );
        let metadata = runtime.metadata().context("inspect XDG_RUNTIME_DIR")?;
        ensure!(
            runtime.is_absolute() && metadata.is_dir() && metadata.mode() & 0o077 == 0,
            "Volt needs a private XDG_RUNTIME_DIR"
        );
        let display = env::var_os("WAYLAND_DISPLAY").unwrap_or_else(|| "wayland-0".into());
        let mut hash = DefaultHasher::new();
        display.hash(&mut hash);
        Ok(Self {
            base: runtime.join(format!("volt-{:016x}", hash.finish())),
        })
    }

    fn open_lock(&self, name: &str) -> Result<File> {
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(self.base.with_extension(name))
            .with_context(|| format!("open the Volt {name} file"))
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

pub struct Claim {
    lock: File,
    path: PathBuf,
}

impl Claim {
    pub fn listen(self) -> Result<Server> {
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
