//! Feature modules for stool CLI operations.
//!
//! This crate contains all major functionality modules:
//! - SSH connection management
//! - System update operations (Homebrew, Rust, Claude Code)
//! - Filesystem operations (find, count)
//! - File transfer via SCP
//! - Docker operations (build, tag, push to ECR)
//! - AWS CLI wrapper
//! - System monitor in the terminal or the menu bar (macOS)

pub mod aws;
pub mod docker;
pub mod filesystem;
#[cfg(target_os = "macos")]
pub mod monitor;
pub mod ssh;
pub mod transfer;
pub mod update;
