//! System monitor for stool (macOS).
//!
//! Shows CPU, memory, disk, CPU temperature and network speed.
//! With no argument it runs in the menu bar, where the menu also lists the
//! busiest apps and the available disk space. With `term` it shows the same
//! values and more details in the terminal. `stool -m` runs it in the terminal and
//! `stool -m on` starts the menu bar at every login through launchd.

#[cfg(target_os = "macos")]
mod app;
#[cfg(target_os = "macos")]
mod procs;
#[cfg(target_os = "macos")]
mod reading;
#[cfg(target_os = "macos")]
mod smc;
#[cfg(target_os = "macos")]
mod sys;
#[cfg(target_os = "macos")]
mod terminal;
#[cfg(target_os = "macos")]
mod title;

use stool_core::error::{Result, StoolError, StoolErrorType};

#[cfg(target_os = "macos")]
const TERMINAL_ARG: &str = "term";

#[cfg(target_os = "macos")]
fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
        None => app::run(),
        Some(TERMINAL_ARG) => terminal::run(),
        Some(other) => Err(StoolError::new(StoolErrorType::InvalidInput).with_message(format!(
            "Unknown argument: {other}. Run with no argument for the menu bar, or with `{TERMINAL_ARG}` for the terminal"
        ))),
    }
}

#[cfg(not(target_os = "macos"))]
fn main() -> Result<()> {
    Err(StoolError::new(StoolErrorType::MonitorFailed)
        .with_message("stool-monitor runs only on macOS"))
}
