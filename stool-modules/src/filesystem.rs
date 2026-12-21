//! Filesystem operations module.
//!
//! Provides file search and directory counting functionality:
//! - Find files by exact name, glob pattern, or partial match
//! - Count files and directories in a path

use std::fs;
use std::path::Path;
use stool_core::error::{Result, StoolError, StoolErrorType};

/// Default search path when no path is specified.
const DEFAULT_SEARCH_PATH: &str = ".";
/// Finds files matching the given pattern.
///
/// Supports three pattern types:
/// - Exact match: `"file.txt"` (files with extension)
/// - Glob pattern: `"*.rs"` (contains `*` or `?`)
/// - Partial match: `"partial"` (wrapped as `*partial*`)
///
/// Searches recursively, skipping hidden directories and symbolic links to directories.
/// Directories that cannot be read are reported and skipped.
///
/// # Arguments
/// * `pattern` - Search pattern (exact name, glob, or partial match)
/// * `path` - Optional search directory (defaults to current directory)
///
/// # Errors
/// Returns error if path doesn't exist or pattern is invalid
pub fn find(pattern: &str, path: Option<&str>) -> Result<()> {
    let search_path = path.unwrap_or(DEFAULT_SEARCH_PATH);
    let search_dir = Path::new(search_path);

    if !search_dir.exists() {
        return Err(StoolError::new(StoolErrorType::FileNotFound)
            .with_message(format!("Path not found: {}", search_path)));
    }

    // Determine pattern type
    let (is_exact, search_pattern) = if pattern.contains('*') || pattern.contains('?') {
        // Glob pattern
        (false, pattern.to_string())
    } else if pattern.contains('.') && !pattern.starts_with('.') {
        // Exact filename (has extension)
        (true, pattern.to_string())
    } else {
        // Partial match
        (false, format!("*{}*", pattern))
    };

    println!("Searching for '{}' in {}...", pattern, search_path);

    // Compile regex once if using glob pattern
    let compiled_regex = if !is_exact {
        Some(compile_glob_pattern(&search_pattern)?)
    } else {
        None
    };

    let mut results = Vec::new();
    search_recursive(
        search_dir,
        &search_pattern,
        compiled_regex.as_ref(),
        &mut results,
    )?;

    if results.is_empty() {
        println!("No files found matching '{}'", pattern);
    } else {
        println!("\nFound {} file(s):", results.len());
        for result in results {
            println!("  {}", result);
        }
    }

    Ok(())
}

/// Counts files and directories in the given path.
///
/// Performs a non-recursive count of immediate children in the directory.
///
/// # Arguments
/// * `path` - Optional target directory (defaults to current directory)
///
/// # Errors
/// Returns error if path doesn't exist or is not a directory
pub fn count(path: Option<&str>) -> Result<()> {
    let target_path = path.unwrap_or(DEFAULT_SEARCH_PATH);
    let dir = Path::new(target_path);

    if !dir.exists() {
        return Err(StoolError::new(StoolErrorType::FileNotFound)
            .with_message(format!("Path not found: {}", target_path)));
    }

    if !dir.is_dir() {
        return Err(StoolError::new(StoolErrorType::InvalidInput)
            .with_message(format!("Not a directory: {}", target_path)));
    }

    let entries = fs::read_dir(dir).map_err(|e| {
        StoolError::new(StoolErrorType::IoError)
            .with_message(format!("Failed to read directory: {}", target_path))
            .with_source(e)
    })?;

    let count = entries.count();
    println!("{} items in {}", count, target_path);

    Ok(())
}

// Recursive directory search
fn search_recursive(
    dir: &Path,
    pattern: &str,
    compiled_regex: Option<&regex::Regex>,
    results: &mut Vec<String>,
) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }

    let entries = fs::read_dir(dir).map_err(|e| {
        StoolError::new(StoolErrorType::IoError)
            .with_message(format!("Failed to read directory: {}", dir.display()))
            .with_source(e)
    })?;

    for entry_result in entries {
        let entry = match entry_result {
            Ok(e) => e,
            Err(e) => {
                eprintln!("Warning: Failed to read entry in {}: {}", dir.display(), e);
                continue;
            }
        };
        let path = entry.path();
        // Does not follow symbolic links, so a link to a parent cannot cause a loop.
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());

        // Skip hidden directories (except current search root)
        if is_dir
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.starts_with('.'))
                .unwrap_or(false)
        {
            continue;
        }

        // Check file name against pattern
        if let Some(filename) = path.file_name().and_then(|n| n.to_str()) {
            let matches = if let Some(regex) = compiled_regex {
                regex.is_match(filename)
            } else {
                filename == pattern
            };

            if matches {
                results.push(path.display().to_string());
            }
        }

        // Recurse into subdirectories
        if is_dir && let Err(e) = search_recursive(&path, pattern, compiled_regex, results) {
            eprintln!("Warning: {}", e);
        }
    }

    Ok(())
}

// Compile glob pattern to regex once
fn compile_glob_pattern(pattern: &str) -> Result<regex::Regex> {
    let re_pattern: String = pattern
        .chars()
        .map(|c| match c {
            '*' => ".*".to_string(),
            '?' => ".".to_string(),
            c => regex::escape(c.encode_utf8(&mut [0; 4])),
        })
        .collect();

    regex::Regex::new(&format!("^{}$", re_pattern)).map_err(|e| {
        StoolError::new(StoolErrorType::SearchPatternInvalid)
            .with_message(format!("Invalid pattern: {}", pattern))
            .with_source(e)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_only_expands_stars_and_question_marks() -> Result<()> {
        assert!(compile_glob_pattern("a+b*")?.is_match("a+b.txt"));
        assert!(compile_glob_pattern("a(b*")?.is_match("a(b).txt"));
        assert!(compile_glob_pattern("*[1].tx?")?.is_match("note [1].txt"));
        assert!(!compile_glob_pattern("*.rs")?.is_match("mainXrs"));
        assert!(!compile_glob_pattern("a?c")?.is_match("ac"));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn search_survives_locked_directories_and_link_loops() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let root = std::env::temp_dir().join(format!("stool-find-{}", std::process::id()));
        let locked = root.join("a-locked");
        fs::create_dir_all(&locked)?;
        fs::create_dir_all(root.join("b"))?;
        fs::write(root.join("b/note.txt"), "")?;
        symlink(&root, root.join("b/loop"))?;
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;

        let mut results = Vec::new();
        let searched = search_recursive(&root, "note.txt", None, &mut results);

        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))?;
        fs::remove_dir_all(&root)?;
        searched?;
        assert_eq!(results, [root.join("b/note.txt").display().to_string()]);
        Ok(())
    }
}
