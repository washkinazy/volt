#![forbid(unsafe_code)]

mod config;
mod controls;
mod leds;
mod overlay;
mod panel;
mod session;

use std::{env, process::ExitCode};

use anyhow::{Result, bail};
use controls::{Action, Indicator};
use session::Session;

const HELP: &str = "Usage: volt daemon
       volt --output-volume raise|lower|mute-toggle
       volt --input-volume mute-toggle
       volt --brightness raise|lower
       volt --keyboard-brightness raise|lower

Start 'volt daemon' at session login to watch Caps Lock, Num Lock, and Scroll Lock.
The media commands also start the daemon on demand.";

fn run() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [] => println!("{HELP}"),
        [arg] if matches!(arg.as_str(), "--help" | "-h") => println!("{HELP}"),
        [arg] if matches!(arg.as_str(), "--version" | "-V") => {
            println!("volt {}", env!("CARGO_PKG_VERSION"));
        }
        [arg] if arg == "daemon" => {
            if let Some(claim) = Session::current()?.claim()? {
                overlay::run(claim)?;
            }
        }
        [option, value] => {
            let action = Action::parse(option, value)?;
            let session = Session::current()?;
            let _guard = session.lock_controls(action.backend())?;
            let indicator = action.apply()?;
            if let Err(error) = session.publish(indicator) {
                eprintln!("volt: setting changed but the OSD is unavailable. {error:#}");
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
            eprintln!("volt: {error:#}");
            ExitCode::FAILURE
        }
    }
}
