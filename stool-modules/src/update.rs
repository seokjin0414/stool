//! System update module.
//!
//! Provides commands to update system components:
//! - Homebrew packages
//! - Rust toolchain via rustup
//! - Claude Code CLI

use stool_core::error::{Result, StoolError, StoolErrorType};
use stool_utils::command;

/// Updates Homebrew packages.
///
/// Executes `brew update` and `brew upgrade --yes` sequentially.
/// `--yes` skips the confirmation prompt that `brew upgrade` shows by default.
///
/// # Errors
/// Returns error if brew commands fail
pub fn update_brew() -> Result<()> {
    println!("Updating Homebrew");

    command::execute_command("brew", &["update"], StoolErrorType::BrewUpdateFailed)?;
    command::execute_command(
        "brew",
        &["upgrade", "--yes"],
        StoolErrorType::BrewUpdateFailed,
    )?;

    println!("Homebrew updated successfully");
    Ok(())
}

/// Updates Rust toolchain via rustup.
///
/// Executes `rustup update` to update all installed toolchains.
///
/// # Errors
/// Returns error if rustup command fails
pub fn update_rustup() -> Result<()> {
    println!("Updating Rust toolchain");

    command::execute_command("rustup", &["update"], StoolErrorType::RustupUpdateFailed)?;

    println!("Rust toolchain updated successfully");
    Ok(())
}

/// Updates Claude Code CLI.
///
/// Executes `claude update` to update the Claude Code CLI to the latest version.
///
/// # Errors
/// Returns error if claude command fails
pub fn update_claude() -> Result<()> {
    println!("Updating Claude Code");

    command::execute_command("claude", &["update"], StoolErrorType::ClaudeUpdateFailed)?;

    println!("Claude Code updated successfully");
    Ok(())
}

/// Updates Homebrew, Rust toolchain, and Claude Code.
///
/// Continues execution even if one update fails, reporting all failures
/// at the end.
///
/// # Errors
/// Returns error if any update fails, with details of which updates failed
pub fn update_all() -> Result<()> {
    let mut errors = Vec::new();

    if let Err(e) = update_brew() {
        eprintln!("Brew update failed: {}", e);
        errors.push("brew");
    }

    if let Err(e) = update_rustup() {
        eprintln!("Rustup update failed: {}", e);
        errors.push("rustup");
    }

    if let Err(e) = update_claude() {
        eprintln!("Claude update failed: {}", e);
        errors.push("claude");
    }

    if errors.is_empty() {
        println!("\nAll updates completed successfully");
        Ok(())
    } else {
        Err(StoolError::new(StoolErrorType::CommandExecutionFailed)
            .with_message(format!("Failed updates: {}", errors.join(", "))))
    }
}
