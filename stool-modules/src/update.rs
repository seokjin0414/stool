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
fn update_brew() -> Result<()> {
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
fn update_rustup() -> Result<()> {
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
fn update_claude() -> Result<()> {
    println!("Updating Claude Code");

    command::execute_command("claude", &["update"], StoolErrorType::ClaudeUpdateFailed)?;

    println!("Claude Code updated successfully");
    Ok(())
}

/// Name of an update and the function that runs it.
type Update = (&'static str, fn() -> Result<()>);

/// Updates the selected tools, or all of them if none is selected.
///
/// Continues execution even if one update fails, reporting all failures
/// at the end.
///
/// # Arguments
/// * `brew` - Update Homebrew packages
/// * `rustup` - Update Rust toolchain
/// * `claude` - Update Claude Code
///
/// # Errors
/// Returns error if any update fails, with details of which updates failed
pub fn update(brew: bool, rustup: bool, claude: bool) -> Result<()> {
    let updates = select_updates(brew, rustup, claude);
    if let [(_, run)] = updates[..] {
        return run();
    }

    let mut errors = Vec::new();
    for (name, run) in updates {
        if let Err(e) = run() {
            eprintln!("{} update failed: {}", name, e);
            errors.push(name);
        }
    }

    if errors.is_empty() {
        println!("\nAll updates completed successfully");
        Ok(())
    } else {
        Err(StoolError::new(StoolErrorType::CommandExecutionFailed)
            .with_message(format!("Failed updates: {}", errors.join(", "))))
    }
}

fn select_updates(brew: bool, rustup: bool, claude: bool) -> Vec<Update> {
    let all = !(brew || rustup || claude);
    let updates: [(bool, Update); 3] = [
        (brew, ("brew", update_brew)),
        (rustup, ("rustup", update_rustup)),
        (claude, ("claude", update_claude)),
    ];
    updates
        .into_iter()
        .filter(|(selected, _)| all || *selected)
        .map(|(_, update)| update)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_selected_tools_are_updated() {
        let names = |brew, rustup, claude| -> Vec<&str> {
            select_updates(brew, rustup, claude)
                .into_iter()
                .map(|(name, _)| name)
                .collect()
        };
        assert_eq!(names(false, false, false), ["brew", "rustup", "claude"]);
        assert_eq!(names(true, true, true), ["brew", "rustup", "claude"]);
        assert_eq!(names(true, true, false), ["brew", "rustup"]);
        assert_eq!(names(false, false, true), ["claude"]);
    }
}
