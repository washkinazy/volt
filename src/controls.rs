use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail, ensure};

const SINK: &str = "@DEFAULT_AUDIO_SINK@";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Indicator {
    Volume(u8),
    Muted,
    Microphone(bool),
    Brightness(u8),
    KeyboardBrightness(u8),
    CapsLock(bool),
    NumLock(bool),
    ScrollLock(bool),
}

impl Indicator {
    pub fn encode(self) -> [u8; 2] {
        match self {
            Self::Volume(level) => [0, level],
            Self::Muted => [1, 0],
            Self::Microphone(on) => [2, u8::from(on)],
            Self::Brightness(level) => [3, level],
            Self::KeyboardBrightness(level) => [4, level],
            Self::CapsLock(on) => [5, u8::from(on)],
            Self::NumLock(on) => [6, u8::from(on)],
            Self::ScrollLock(on) => [7, u8::from(on)],
        }
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        match bytes {
            [0, level @ 0..=100] => Some(Self::Volume(*level)),
            [1, 0] => Some(Self::Muted),
            [2, on @ 0..=1] => Some(Self::Microphone(*on != 0)),
            [3, level @ 0..=100] => Some(Self::Brightness(*level)),
            [4, level @ 0..=100] => Some(Self::KeyboardBrightness(*level)),
            [5, on @ 0..=1] => Some(Self::CapsLock(*on != 0)),
            [6, on @ 0..=1] => Some(Self::NumLock(*on != 0)),
            [7, on @ 0..=1] => Some(Self::ScrollLock(*on != 0)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
pub enum Direction {
    Up,
    Down,
}

impl Direction {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "raise" => Ok(Self::Up),
            "lower" => Ok(Self::Down),
            _ => bail!("expected raise or lower, got {value:?}"),
        }
    }

    fn delta(self) -> &'static str {
        match self {
            Self::Up => "5%+",
            Self::Down => "5%-",
        }
    }
}

pub enum Action {
    Volume(Direction),
    ToggleMute,
    ToggleMicrophone,
    Brightness(Direction),
    KeyboardBrightness(Direction),
}

impl Action {
    pub fn parse(option: &str, value: &str) -> Result<Self> {
        match (option, value) {
            ("--output-volume", "mute-toggle") => Ok(Self::ToggleMute),
            ("--input-volume", "mute-toggle") => Ok(Self::ToggleMicrophone),
            ("--output-volume", value) => Ok(Self::Volume(Direction::parse(value)?)),
            ("--brightness", value) => Ok(Self::Brightness(Direction::parse(value)?)),
            ("--keyboard-brightness", value) => {
                Ok(Self::KeyboardBrightness(Direction::parse(value)?))
            }
            _ => bail!("unknown command {option:?} {value:?}. See waynotice --help"),
        }
    }

    pub fn backend(&self) -> &'static str {
        match self {
            Self::Volume(_) | Self::ToggleMute | Self::ToggleMicrophone => "audio",
            Self::Brightness(_) => "display-brightness",
            Self::KeyboardBrightness(_) => "keyboard-brightness",
        }
    }

    pub fn apply(self) -> Result<Indicator> {
        const SOURCE: &str = "@DEFAULT_AUDIO_SOURCE@";
        match self {
            Self::Volume(direction) => {
                let (_, muted) = volume_state(SINK)?;
                if muted {
                    command("wpctl", &["set-mute", SINK, "0"])?;
                }
                let adjustment = command(
                    "wpctl",
                    &["set-volume", "--limit", "1.0", SINK, direction.delta()],
                );
                if muted
                    && adjustment.is_err()
                    && let Err(error) = command("wpctl", &["set-mute", SINK, "1"])
                {
                    eprintln!(
                        "waynotice: could not restore speaker mute after the volume change failed. {error:#}"
                    );
                }
                adjustment?;
                sink_indicator()
            }
            Self::ToggleMute => {
                command("wpctl", &["set-mute", SINK, "toggle"])?;
                sink_indicator()
            }
            Self::ToggleMicrophone => {
                command("wpctl", &["set-mute", SOURCE, "toggle"])?;
                let (_, muted) = volume_state(SOURCE)?;
                Ok(Indicator::Microphone(!muted))
            }
            Self::Brightness(direction) => {
                if has_backlight()? {
                    brightnessctl("backlight", "1", direction).map(Indicator::Brightness)
                } else {
                    monitor_brightness(direction).map(Indicator::Brightness)
                }
            }
            Self::KeyboardBrightness(direction) => {
                brightnessctl("leds", "0", direction).map(Indicator::KeyboardBrightness)
            }
        }
    }
}

pub(crate) fn command(program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new("timeout")
        .args(["--kill-after=1s", "5s", program])
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("run {program} through GNU timeout"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        bail!("{program} failed with {}. {}", output.status, detail.trim());
    }
    String::from_utf8(output.stdout).with_context(|| format!("read {program} output"))
}

fn volume_state(target: &str) -> Result<(u8, bool)> {
    audio_state(&command("wpctl", &["get-volume", target])?)
}

fn sink_indicator() -> Result<Indicator> {
    let (volume, muted) = volume_state(SINK)?;
    Ok(if muted {
        Indicator::Muted
    } else {
        Indicator::Volume(volume)
    })
}

fn audio_state(output: &str) -> Result<(u8, bool)> {
    let mut fields = output.split_ascii_whitespace();
    ensure!(
        fields.next() == Some("Volume:"),
        "unexpected wpctl volume output"
    );
    let scaled = fields
        .next()
        .context("wpctl omitted the volume")?
        .parse::<f64>()?;
    ensure!(scaled.is_finite() && scaled >= 0.0, "invalid wpctl volume");
    let muted = match fields.next() {
        Some("[MUTED]") => true,
        None => false,
        _ => bail!("unexpected wpctl mute state"),
    };
    Ok(((scaled * 100.0).round().min(100.0) as u8, muted))
}

fn has_backlight() -> Result<bool> {
    match std::fs::read_dir("/sys/class/backlight") {
        Ok(mut entries) => Ok(entries.next().transpose()?.is_some()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).context("check for a built-in backlight"),
    }
}

fn brightnessctl(class: &str, minimum: &str, direction: Direction) -> Result<u8> {
    let device = if class == "leds" {
        &["-d", "*:kbd_backlight"][..]
    } else {
        &[]
    };
    let mut args = vec!["-m", "-c", class, "-n", minimum];
    args.extend_from_slice(device);
    let step = match (class, direction) {
        ("leds", Direction::Up) => "1+",
        ("leds", Direction::Down) => "1-",
        (_, direction) => direction.delta(),
    };
    args.extend(["set", step]);
    let output = command("brightnessctl", &args)?;
    let level = output
        .lines()
        .find_map(|line| line.split(',').nth(3)?.trim().strip_suffix('%'))
        .context("brightnessctl omitted the brightness percentage")?
        .parse::<u8>()?;
    ensure!(level <= 100, "invalid brightnessctl percentage");
    Ok(level)
}

fn monitor_brightness(direction: Direction) -> Result<u8> {
    let (current, maximum) = ddc_state(
        &command("ddcutil", &["--display", "1", "--terse", "getvcp", "10"])
            .context("read brightness on the first DDC/CI monitor")?,
    )?;
    let step = maximum.div_ceil(20);
    let target = match direction {
        Direction::Up => current.saturating_add(step).min(maximum),
        Direction::Down => current.saturating_sub(step).max(current.min(1)),
    };
    if target != current {
        command(
            "ddcutil",
            &["--display", "1", "setvcp", "10", &target.to_string()],
        )?;
    }
    Ok((u32::from(target) * 100 + u32::from(maximum) / 2)
        .checked_div(u32::from(maximum))
        .context("zero brightness range")? as u8)
}

fn ddc_state(output: &str) -> Result<(u16, u16)> {
    for line in output.lines() {
        if let ["VCP", "10", "C", current, maximum] =
            line.split_ascii_whitespace().collect::<Vec<_>>().as_slice()
        {
            let current = current.parse()?;
            let maximum = maximum.parse()?;
            ensure!(
                maximum > 0 && current <= maximum,
                "invalid DDC/CI brightness range"
            );
            return Ok((current, maximum));
        }
    }
    bail!("ddcutil omitted a continuous brightness value")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_backend_state() {
        assert_eq!(audio_state("Volume: 0.58\n").unwrap(), (58, false));
        assert_eq!(audio_state("Volume: 0.39 [MUTED]").unwrap(), (39, true));
        assert!(audio_state("Volume: NaN").is_err());
        assert_eq!(ddc_state("VCP 10 C 65 100").unwrap(), (65, 100));
        assert!(ddc_state("VCP 10 C 1 0").is_err());
    }

    #[test]
    fn rejects_malformed_packets() {
        assert_eq!(
            Indicator::decode(&Indicator::Volume(43).encode()),
            Some(Indicator::Volume(43))
        );
        assert_eq!(Indicator::decode(&[0, 101]), None);
        assert_eq!(Indicator::decode(&[0, 20, 0]), None);
    }
}
