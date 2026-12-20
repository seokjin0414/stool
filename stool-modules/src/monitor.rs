//! System monitor module (macOS).
//!
//! Runs `stool-monitor` in the terminal, or registers it as a launchd agent,
//! so it shows the values in the menu bar now and at every login.

use std::{
    env, fs,
    io::ErrorKind,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::Duration,
};
use stool_core::error::{Result, StoolError, StoolErrorType};

const LABEL: &str = "com.seokjin0414.stool.monitor";
const MONITOR_BINARY: &str = "stool-monitor";
const TERMINAL_ARG: &str = "term";
const LAUNCHCTL: &str = "/bin/launchctl";
const BOOTSTRAP_ATTEMPTS: u32 = 10;
const BOOTSTRAP_RETRY_DELAY: Duration = Duration::from_millis(200);

fn failed(message: impl Into<String>) -> StoolError {
    StoolError::new(StoolErrorType::MonitorFailed).with_message(message)
}

fn plist_path() -> Result<PathBuf> {
    let home = env::var_os("HOME").ok_or_else(|| failed("HOME is not set"))?;
    Ok(PathBuf::from(home).join(format!("Library/LaunchAgents/{LABEL}.plist")))
}

fn domain() -> String {
    format!("gui/{}", unsafe { libc::getuid() })
}

fn service() -> String {
    format!("{}/{LABEL}", domain())
}

/// Runs launchctl and returns its error output on failure.
fn launchctl(args: &[&str]) -> Result<std::result::Result<(), String>> {
    let out = Command::new(LAUNCHCTL).args(args).output()?;
    Ok(if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    })
}

/// Returns `stool-monitor` from the directory of the running `stool`.
fn monitor_binary() -> Result<PathBuf> {
    let stool = env::current_exe()?.canonicalize()?;
    let monitor = stool.with_file_name(MONITOR_BINARY);
    if !monitor.is_file() {
        return Err(failed(format!(
            "{} not found. Run install.sh to install it",
            monitor.display()
        )));
    }
    Ok(monitor)
}

/// Shows the values in the terminal until Ctrl-C.
///
/// Replaces this process with `stool-monitor`, so Ctrl-C goes straight to it.
///
/// # Errors
/// Returns error if `stool-monitor` is not installed or cannot be started
pub fn terminal() -> Result<()> {
    let error = Command::new(monitor_binary()?).arg(TERMINAL_ARG).exec();
    Err(failed("Failed to start stool-monitor").with_source(error))
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn plist(program: &Path) -> String {
    let program = escape_xml(&program.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{program}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
</dict>
</plist>
"#
    )
}

/// Shows the values in the menu bar now and at every login.
///
/// Running it again restarts the monitor with the installed binary.
///
/// # Errors
/// Returns error if `stool-monitor` is not installed, the agent file cannot be
/// written, or launchd rejects the agent
pub fn enable() -> Result<()> {
    let plist_file = plist_path()?;
    if let Some(dir) = plist_file.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(&plist_file, plist(&monitor_binary()?))?;
    let plist_file = plist_file
        .to_str()
        .ok_or_else(|| failed("Agent path is not valid UTF-8"))?;

    // Fails when the agent is not loaded, which is fine here.
    let _ = launchctl(&["bootout", &service()])?;

    // launchd needs a moment to release the label after bootout.
    let mut error = String::new();
    for _ in 0..BOOTSTRAP_ATTEMPTS {
        match launchctl(&["bootstrap", &domain(), plist_file])? {
            Ok(()) => {
                println!("Menu bar monitor started (also starts at login)");
                return Ok(());
            }
            Err(message) => error = message,
        }
        thread::sleep(BOOTSTRAP_RETRY_DELAY);
    }
    Err(failed(error))
}

/// Removes the values from the menu bar, now and at login.
///
/// # Errors
/// Returns error if the agent file cannot be removed
pub fn disable() -> Result<()> {
    // Fails when the agent is not loaded, which is fine here.
    let _ = launchctl(&["bootout", &service()])?;
    match fs::remove_file(plist_path()?) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
        _ => println!("Menu bar monitor stopped"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_escapes_the_program_path() {
        assert!(
            plist(Path::new("/a & b/stool-monitor"))
                .contains("<string>/a &amp; b/stool-monitor</string>")
        );
    }
}
