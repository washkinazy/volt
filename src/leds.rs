use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use crate::Indicator;

#[derive(Clone, Copy)]
enum Lock {
    Caps,
    Num,
    Scroll,
}

impl Lock {
    fn from_name(name: &str) -> Option<Self> {
        let (device, indicator) = name.split_once("::")?;
        let id = device.strip_prefix("input")?;
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        match indicator {
            "capslock" => Some(Self::Caps),
            "numlock" => Some(Self::Num),
            "scrolllock" => Some(Self::Scroll),
            _ => None,
        }
    }

    fn indicator(self, on: bool) -> Indicator {
        match self {
            Self::Caps => Indicator::CapsLock(on),
            Self::Num => Indicator::NumLock(on),
            Self::Scroll => Indicator::ScrollLock(on),
        }
    }
}

struct Led {
    lock: Lock,
    previous: Option<bool>,
}

#[derive(Default)]
pub struct Watcher {
    paths: BTreeMap<PathBuf, Led>,
}

impl Watcher {
    pub fn discover(&mut self, root: &Path) {
        let Ok(entries) = fs::read_dir(root) else {
            self.paths.clear();
            return;
        };
        let devices = entries.flatten().filter_map(|entry| {
            let lock = Lock::from_name(entry.file_name().to_str()?)?;
            Some((entry.path().join("brightness"), lock))
        });
        self.paths = devices
            .map(|(path, lock)| {
                let previous = self.paths.get(&path).and_then(|led| led.previous);
                (path, Led { lock, previous })
            })
            .collect();
    }

    pub fn sample(&mut self) -> Option<Indicator> {
        let mut latest = None;
        for (path, led) in &mut self.paths {
            let state = fs::read_to_string(path)
                .ok()
                .and_then(|value| value.trim().parse::<u32>().ok())
                .map(|brightness| brightness != 0);
            if let (Some(previous), Some(current)) = (led.previous, state)
                && previous != current
            {
                latest = Some(led.lock.indicator(current));
            }
            led.previous = state;
        }
        latest
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn reports_transitions_without_spurious_hotplug_notices() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut watcher = Watcher::default();
        for (name, indicator) in [
            ("capslock", Indicator::CapsLock(true)),
            ("numlock", Indicator::NumLock(true)),
            ("scrolllock", Indicator::ScrollLock(true)),
        ] {
            let device = root.path().join(format!("input12::{name}"));
            fs::create_dir(&device)?;
            let brightness = device.join("brightness");
            fs::write(&brightness, "0\n")?;
            watcher.discover(root.path());
            assert_eq!(watcher.sample(), None);
            fs::write(&brightness, "1\n")?;
            watcher.discover(root.path());
            assert_eq!(watcher.sample(), Some(indicator));
            assert_eq!(watcher.sample(), None);
            fs::remove_dir_all(&device)?;
            watcher.discover(root.path());
            assert_eq!(watcher.sample(), None);
        }
        Ok(())
    }
}
