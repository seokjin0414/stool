//! Command execution utilities.
//!
//! Provides helpers for executing external commands:
//! - SSH connection with multiple authentication methods
//! - SCP file transfer with authentication
//! - Generic command execution with status checking

use std::process::{Command, ExitStatus};
use stool_core::error::{Result, StoolError, StoolErrorType};

// The scripts read their values from the environment. In the script text, characters such as
// `$`, `[` and `"` would be evaluated, and `ps` would show the password.

/// Logs in to `STOOL_TARGET` with `STOOL_PASSWORD`, then hands the session to the user.
const SSH_SCRIPT: &str = r#"
set password $env(STOOL_PASSWORD)
unset env(STOOL_PASSWORD)
spawn ssh $env(STOOL_TARGET)
expect {
    "yes/no" {
        send "yes\r"
        exp_continue
    }
    "assword:" {
        send -- "$password\r"
    }
}
interact
"#;

/// Copies `STOOL_SOURCE` to `STOOL_DESTINATION` and exits with the status of scp.
///
/// There is no timeout, because expect stops scp when the script ends.
const SCP_SCRIPT: &str = r#"
set timeout -1
set password $env(STOOL_PASSWORD)
unset env(STOOL_PASSWORD)
spawn scp $env(STOOL_SOURCE) $env(STOOL_DESTINATION)
expect {
    "yes/no" {
        send "yes\r"
        exp_continue
    }
    "assword:" {
        send -- "$password\r"
        # A second prompt at the end of the output means that the password was rejected.
        expect {
            -re {assword: ?$} { exit 1 }
            eof
        }
    }
    eof
}
set result [wait]
# wait reports status 0 for a program killed by a signal, with extra elements.
if {[llength $result] > 4} { exit 1 }
exit [lindex $result 3]
"#;

/// Checks command exit status and returns error if failed.
///
/// # Arguments
/// * `status` - Exit status from command execution
/// * `error_type` - Error type to return on failure
///
/// # Errors
/// Returns specified error type if status indicates failure
pub fn check_status(status: ExitStatus, error_type: StoolErrorType) -> Result<()> {
    if !status.success() {
        return Err(StoolError::new(error_type));
    }
    Ok(())
}

/// Executes a command with arguments and verifies success.
///
/// Runs command with inherited stdio for real-time output.
///
/// # Arguments
/// * `program` - Command name or path to execute
/// * `args` - Command-line arguments
/// * `error_type` - Error type to return on failure
///
/// # Errors
/// Returns specified error type if command fails to execute or exits with error
pub fn execute_command(program: &str, args: &[&str], error_type: StoolErrorType) -> Result<()> {
    let status = Command::new(program)
        .args(args)
        .status()
        .map_err(|e| StoolError::new(error_type).with_source(e))?;

    check_status(status, error_type)
}

/// Executes SSH connection with appropriate authentication.
///
/// Authentication priority:
/// 1. PEM key (`key_path`) - Uses `ssh -i`
/// 2. Password (`password`) - Uses expect script
/// 3. Default - Standard SSH connection
///
/// # Arguments
/// * `user` - Remote username
/// * `ip` - Remote server IP address
/// * `key_path` - Optional path to PEM key file
/// * `password` - Optional password for authentication
///
/// # Errors
/// Returns error if SSH connection fails or authentication is rejected
pub fn execute_ssh(
    user: &str,
    ip: &str,
    key_path: Option<&str>,
    password: Option<&str>,
) -> Result<()> {
    if let Some(key) = key_path {
        println!("Connecting with PEM key authentication");
        let status = Command::new("ssh")
            .arg("-i")
            .arg(key)
            .arg(format!("{}@{}", user, ip))
            .status()
            .map_err(|e| {
                StoolError::new(StoolErrorType::SshConnectionFailed)
                    .with_message(format!("Failed to execute ssh command to {}@{}", user, ip))
                    .with_source(e)
            })?;

        check_status(status, StoolErrorType::SshConnectionFailed)?;
    } else if let Some(pass) = password {
        println!("Connecting with password authentication");
        execute_expect_ssh(user, ip, pass)?;
    } else {
        println!("Connecting with default SSH authentication");
        let status = Command::new("ssh")
            .arg(format!("{}@{}", user, ip))
            .status()
            .map_err(|e| {
                StoolError::new(StoolErrorType::SshConnectionFailed)
                    .with_message(format!("Failed to execute ssh command to {}@{}", user, ip))
                    .with_source(e)
            })?;

        check_status(status, StoolErrorType::SshConnectionFailed)?;
    }

    Ok(())
}

/// Executes SCP file transfer with appropriate authentication.
///
/// Authentication priority:
/// 1. PEM key (`key_path`) - Uses `scp -i`
/// 2. Password (`password`) - Uses expect script
/// 3. Default - Standard SCP connection
///
/// # Arguments
/// * `source` - Source file path (local or remote format: `user@ip:path`)
/// * `destination` - Destination path (local or remote format: `user@ip:path`)
/// * `key_path` - Optional path to PEM key file
/// * `password` - Optional password for authentication
///
/// # Errors
/// Returns error if file transfer fails or authentication is rejected
pub fn execute_scp(
    source: &str,
    destination: &str,
    key_path: Option<&str>,
    password: Option<&str>,
) -> Result<()> {
    if let Some(key) = key_path {
        println!("Transferring with PEM key authentication");
        let status = Command::new("scp")
            .arg("-i")
            .arg(key)
            .arg(source)
            .arg(destination)
            .status()
            .map_err(|e| {
                StoolError::new(StoolErrorType::FileTransferFailed)
                    .with_message(format!(
                        "Failed to execute scp from {} to {}",
                        source, destination
                    ))
                    .with_source(e)
            })?;

        check_status(status, StoolErrorType::FileTransferFailed)?;
    } else if let Some(pass) = password {
        println!("Transferring with password authentication");
        execute_expect_scp(source, destination, pass)?;
    } else {
        println!("Transferring with default SSH authentication");
        let status = Command::new("scp")
            .arg(source)
            .arg(destination)
            .status()
            .map_err(|e| {
                StoolError::new(StoolErrorType::FileTransferFailed)
                    .with_message(format!(
                        "Failed to execute scp from {} to {}",
                        source, destination
                    ))
                    .with_source(e)
            })?;

        check_status(status, StoolErrorType::FileTransferFailed)?;
    }

    println!("Transfer completed successfully");
    Ok(())
}

fn execute_expect_ssh(user: &str, ip: &str, password: &str) -> Result<()> {
    let status = expect_ssh(user, ip, password).status().map_err(|e| {
        StoolError::new(StoolErrorType::ExpectCommandFailed)
            .with_message(format!(
                "Failed to execute expect for ssh to {}@{}",
                user, ip
            ))
            .with_source(e)
    })?;

    check_status(status, StoolErrorType::SshConnectionFailed)
}

fn execute_expect_scp(source: &str, destination: &str, password: &str) -> Result<()> {
    let status = expect_scp(source, destination, password)
        .status()
        .map_err(|e| {
            StoolError::new(StoolErrorType::FileTransferFailed)
                .with_message(format!(
                    "Failed to execute expect for scp from {} to {}",
                    source, destination
                ))
                .with_source(e)
        })?;

    if !status.success() {
        return Err(StoolError::new(StoolErrorType::FileTransferFailed)
            .with_message(format!("scp from {} to {} failed", source, destination)));
    }
    Ok(())
}

fn expect_ssh(user: &str, ip: &str, password: &str) -> Command {
    let mut command = Command::new("expect");
    command
        .args(["-c", SSH_SCRIPT])
        .env("STOOL_TARGET", format!("{}@{}", user, ip))
        .env("STOOL_PASSWORD", password);
    command
}

fn expect_scp(source: &str, destination: &str, password: &str) -> Command {
    let mut command = Command::new("expect");
    command
        .args(["-c", SCP_SCRIPT])
        .env("STOOL_SOURCE", source)
        .env("STOOL_DESTINATION", destination)
        .env("STOOL_PASSWORD", password);
    command
}

// `expect` ships with macOS, but not with every Linux system.
#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::{env, fs, io, os::unix::fs::PermissionsExt, process, process::Stdio};

    static RUNS: AtomicUsize = AtomicUsize::new(0);

    /// Runs `command` with a fake `ssh` or `scp` first in PATH, and returns its status and output.
    fn run_with_fake(name: &str, body: &str, command: &mut Command) -> io::Result<(bool, String)> {
        let run = RUNS.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("stool-command-{}-{}", process::id(), run));
        fs::create_dir_all(&dir)?;
        let program = dir.join(name);
        fs::write(&program, format!("#!/bin/sh\n{}\n", body))?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        let mut child = command
            .env("PATH", format!("{}:/usr/bin:/bin", dir.display()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        // `interact` returns when stdin ends, so keep it open like a terminal.
        let stdin = child.stdin.take();
        let output = child.wait_with_output();
        drop(stdin);
        fs::remove_dir_all(&dir)?;
        let output = output?;
        Ok((
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
        ))
    }

    const ASK: &str = "printf \"u@h's password: \"; read -r p; echo; ";

    #[test]
    fn scp_reports_the_result_of_the_transfer() -> io::Result<()> {
        let run = |body: &str| run_with_fake("scp", body, &mut expect_scp("a", "u@h:b", "pw"));
        assert!(run(&format!("{ASK} echo done"))?.0);
        assert!(!run(&format!("{ASK} echo lost connection; exit 1"))?.0);
        assert!(!run(&format!("{ASK} kill -9 $$"))?.0);
        assert!(!run("echo Connection refused; exit 255")?.0);
        // No prompt: another authentication method succeeded.
        assert!(run("echo done without a password")?.0);
        Ok(())
    }

    #[test]
    fn scp_stops_when_the_password_is_rejected() -> io::Result<()> {
        let body =
            format!("{ASK} echo Permission denied, please try again.; {ASK} echo unreachable");
        let (ok, out) = run_with_fake("scp", &body, &mut expect_scp("a", "u@h:b", "pw"))?;
        assert!(!ok);
        assert!(!out.contains("unreachable"));
        Ok(())
    }

    #[test]
    fn values_reach_the_program_unchanged() -> io::Result<()> {
        let password = r#"-a$b[c"d\e{f} g"#;
        let body = format!("{ASK} echo \"<$p>\"; for a in \"$@\"; do echo \"<$a>\"; done");
        let mut scp = expect_scp("/tmp/my $file [1].txt", "u@h:~/", password);
        let (ok, out) = run_with_fake("scp", &body, &mut scp)?;
        assert!(ok);
        for value in [password, "/tmp/my $file [1].txt", "u@h:~/"] {
            assert!(out.contains(&format!("<{}>", value)), "{value}: {out}");
        }

        let (_, out) = run_with_fake("ssh", &body, &mut expect_ssh("u", "h", password))?;
        assert!(out.contains(&format!("<{}>", password)), "{out}");
        assert!(out.contains("<u@h>"), "{out}");
        Ok(())
    }

    #[test]
    fn password_is_not_passed_on() -> io::Result<()> {
        let mut scp = expect_scp("a", "b", "secret-pw");
        assert!(!format!("{:?}", scp.get_args()).contains("secret-pw"));
        let (_, out) = run_with_fake("scp", "echo \"<$STOOL_PASSWORD>\"", &mut scp)?;
        assert!(out.contains("<>"), "{out}");
        Ok(())
    }
}
