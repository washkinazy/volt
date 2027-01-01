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
use session::Session;

const HELP: &str = "Usage: waynotice daemon [--notifications]
       waynotice notifications status|history|dismiss|restore|reload
       waynotice dnd status|on|off|toggle
       waynotice --output-volume raise|lower|mute-toggle
       waynotice --input-volume mute-toggle
       waynotice --brightness raise|lower
       waynotice --keyboard-brightness raise|lower

Start 'waynotice daemon' at session login to watch Caps Lock, Num Lock, and Scroll Lock.
The media commands also start the OSD daemon on demand. The --notifications
option starts the desktop notification service and tray icon.";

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
                overlay::run(claim, false)?;
            }
        }
        [arg, flag] if arg == "daemon" && flag == "--notifications" => {
            let claim = Session::current()?.claim()?.ok_or_else(|| {
                anyhow::anyhow!("Waynotice is already running for this display; stop the existing daemon before starting notifications")
            })?;
            overlay::run(claim, true)?;
        }
        [group, operation] if matches!(group.as_str(), "notifications" | "dnd") => {
            notifications::command(group, operation)?;
        }
        [option, value] => {
            let action = Action::parse(option, value)?;
            let session = Session::current()?;
            let _guard = session.lock_controls(action.backend())?;
            let indicator = action.apply()?;
            if let Err(error) = session.publish(indicator) {
                eprintln!("waynotice: setting changed but the OSD is unavailable. {error:#}");
            }
        }
        _ => bail!("{HELP}"),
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
