#![forbid(unsafe_code)]

mod config;
mod controls;
mod leds;
mod notifications;
mod overlay;
mod panel;
mod session;

use std::{env, process::ExitCode};

use anyhow::{Result, bail};
use controls::{Action, Indicator};
use session::{DaemonMode, Session};

const HELP: &str = "Usage: waynotice daemon [--notifications]
       waynotice notifications status|history|dismiss|restore|reload
       waynotice dnd status|on|off|toggle
       waynotice [--notifications] --output-volume raise|lower|mute-toggle
       waynotice [--notifications] --input-volume mute-toggle
       waynotice [--notifications] --brightness raise|lower
       waynotice [--notifications] --keyboard-brightness raise|lower

Start 'waynotice daemon' at session login to watch Caps Lock, Num Lock, and Scroll Lock.
Media commands start the standalone OSD on demand. Prefix them with
--notifications to use and start the full waynotice.service instead.";

fn run() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [] => println!("{HELP}"),
        [arg] if matches!(arg.as_str(), "--help" | "-h") => println!("{HELP}"),
        [arg] if matches!(arg.as_str(), "--version" | "-V") => {
            println!("waynotice {}", env!("CARGO_PKG_VERSION"));
        }
        [arg] if arg == "daemon" => {
            if let Some(claim) = Session::current()?.claim()? {
                overlay::run(claim, DaemonMode::Standalone)?;
            }
        }
        [arg, flag] if arg == "daemon" && flag == "--notifications" => {
            let claim = Session::current()?.claim()?.ok_or_else(|| {
                anyhow::anyhow!("Waynotice is already running for this display; stop the existing daemon before starting notifications")
            })?;
            overlay::run(claim, DaemonMode::Notifications)?;
        }
        [group, operation] if matches!(group.as_str(), "notifications" | "dnd") => {
            notifications::command(group, operation)?;
        }
        [flag, option, value] if flag == "--notifications" => {
            media_command(option, value, DaemonMode::Notifications)?;
        }
        [option, value] => media_command(option, value, DaemonMode::Standalone)?,
        _ => bail!("{HELP}"),
    }
    Ok(())
}

fn media_command(option: &str, value: &str, mode: DaemonMode) -> Result<()> {
    let action = Action::parse(option, value)?;
    let session = Session::current()?;
    let guard = session.lock_controls(action.backend())?;
    let indicator = action.apply()?;
    if let Err(error) = session.publish(indicator, mode, guard) {
        eprintln!("waynotice: setting changed but the OSD is unavailable. {error:#}");
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("waynotice: {error:#}");
            ExitCode::FAILURE
        }
    }
}
