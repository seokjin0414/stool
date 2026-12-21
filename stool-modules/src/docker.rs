//! Docker operations module.
//!
//! Handles Docker image building, tagging, and pushing to ECR:
//! - Build Docker images with standardized options
//! - Tag images for ECR with version management
//! - Push images to AWS ECR registries
//! - Version increment (major, middle, minor)

use std::process::Command;
use stool_core::config::EcrRegistry;
use stool_core::error::{Result, StoolError, StoolErrorType};
use stool_utils::interactive;

use crate::aws;

/// Default Docker build options for multi-platform support.
const DEFAULT_BUILD_OPTIONS: &[&str] = &[
    "--platform",
    "linux/arm64",
    "--provenance=false",
    "--sbom=false",
];

/// Default Docker image tag.
const DEFAULT_TAG: &str = "latest";

/// Version increment type.
#[derive(Debug)]
pub enum VersionIncrement {
    Latest,
    Major,
    Middle,
    Minor,
}

/// Semantic version representation.
#[derive(Debug, Clone)]
struct Version {
    major: u32,
    middle: u32,
    minor: u32,
}

impl Version {
    /// Parses version string in format "x.y.z".
    fn parse(s: &str) -> Option<Self> {
        let parts: Vec<&str> = s.split('.').collect();
        if parts.len() != 3 {
            return None;
        }

        Some(Version {
            major: parts[0].parse().ok()?,
            middle: parts[1].parse().ok()?,
            minor: parts[2].parse().ok()?,
        })
    }

    /// Increments version based on type.
    fn increment(&self, inc_type: VersionIncrement) -> String {
        match inc_type {
            VersionIncrement::Latest => DEFAULT_TAG.to_string(),
            VersionIncrement::Major => format!("{}.0.0", self.major + 1),
            VersionIncrement::Middle => format!("{}.{}.0", self.major, self.middle + 1),
            VersionIncrement::Minor => {
                format!("{}.{}.{}", self.major, self.middle, self.minor + 1)
            }
        }
    }
}

/// Selects or inputs image name from ECR registry configuration.
fn select_image_name(registry: &EcrRegistry) -> Result<String> {
    if registry.images.is_empty() {
        interactive::input_text("Image name:")
    } else {
        let mut image_items: Vec<String> = registry
            .images
            .iter()
            .enumerate()
            .map(|(i, img)| format!("{}. {}", i + 1, img))
            .collect();
        image_items.push(format!("{}. Manual input", image_items.len() + 1));

        let image_idx = interactive::select_from_list("Select image:", &image_items)?;

        if image_idx < registry.images.len() {
            Ok(registry.images[image_idx].clone())
        } else {
            interactive::input_text("Image name:")
        }
    }
}

/// Builds Docker image with default options.
fn build_image(image_name: &str) -> Result<()> {
    println!("Building Docker image: {}:latest", image_name);
    let image_tag = format!("{}:latest", image_name);
    let mut build_args = vec!["build"];
    build_args.extend(DEFAULT_BUILD_OPTIONS);
    build_args.push("-t");
    build_args.push(&image_tag);
    build_args.push(".");

    execute_docker(&build_args)?;
    println!("Build completed successfully");
    Ok(())
}

/// Builds Docker image only.
///
/// # Arguments
/// * `registries` - List of available ECR registries from configuration
///
/// # Errors
/// Returns error if Docker build fails or user input is invalid
pub fn build_only(registries: &[EcrRegistry]) -> Result<()> {
    if registries.is_empty() {
        return Err(StoolError::new(StoolErrorType::ConfigLoadFailed)
            .with_message("No ECR registries configured"));
    }

    // Select ECR registry
    let registry_items: Vec<String> = registries
        .iter()
        .enumerate()
        .map(|(i, r)| {
            format!(
                "{}. {} ({}.dkr.ecr.{}.amazonaws.com)",
                i + 1,
                r.name,
                r.account_id,
                r.region
            )
        })
        .collect();

    let registry_idx = interactive::select_from_list("Select ECR registry:", &registry_items)?;
    let registry = &registries[registry_idx];

    // Select or input image name
    let image_name = select_image_name(registry)?;

    // Build Docker image
    build_image(&image_name)
}

/// Builds, tags, and pushes Docker image to ECR.
///
/// # Arguments
/// * `registries` - List of available ECR registries from configuration
///
/// # Errors
/// Returns error if Docker commands fail or user input is invalid
pub fn push_to_ecr(registries: &[EcrRegistry]) -> Result<()> {
    if registries.is_empty() {
        return Err(StoolError::new(StoolErrorType::ConfigLoadFailed)
            .with_message("No ECR registries configured"));
    }

    // Select ECR registry
    let registry_items: Vec<String> = registries
        .iter()
        .enumerate()
        .map(|(i, r)| {
            format!(
                "{}. {} ({}.dkr.ecr.{}.amazonaws.com)",
                i + 1,
                r.name,
                r.account_id,
                r.region
            )
        })
        .collect();

    let registry_idx = interactive::select_from_list("Select ECR registry:", &registry_items)?;
    let registry = &registries[registry_idx];

    // Ensure SSO and ECR login before build
    if let Some(ref profile) = registry.sso_profile {
        aws::ensure_sso_login(profile)?;
    }
    aws::execute_ecr_login(
        &registry.account_id,
        &registry.region,
        registry.sso_profile.as_deref(),
    )?;

    // Select or input image name
    let image_name = select_image_name(registry)?;

    // Build Docker image
    build_image(&image_name)?;

    // Get current version from ECR
    let current_version = get_latest_ecr_version(registry, &image_name)?;

    // Select version increment type
    let version_items = if let Some(ref ver) = current_version {
        let v = Version::parse(ver).unwrap_or(Version {
            major: 0,
            middle: 1,
            minor: 0,
        });
        vec![
            format!("1. major ({})", v.increment(VersionIncrement::Major)),
            format!("2. middle ({})", v.increment(VersionIncrement::Middle)),
            format!(
                "3. minor ({}) [default]",
                v.increment(VersionIncrement::Minor)
            ),
        ]
    } else {
        vec![
            "1. major (1.0.0)".to_string(),
            "2. middle (0.1.0)".to_string(),
            "3. minor (0.1.0) [default]".to_string(),
        ]
    };

    let version_idx = interactive::select_from_list("Select version type:", &version_items)?;

    let new_version = if let Some(ref ver) = current_version {
        let v = Version::parse(ver).unwrap_or(Version {
            major: 0,
            middle: 1,
            minor: 0,
        });
        match version_idx {
            0 => v.increment(VersionIncrement::Major),
            1 => v.increment(VersionIncrement::Middle),
            2 => v.increment(VersionIncrement::Minor),
            _ => return Err(StoolError::new(StoolErrorType::InvalidInput)),
        }
    } else {
        match version_idx {
            0 => "1.0.0".to_string(),
            1 | 2 => "0.1.0".to_string(),
            _ => return Err(StoolError::new(StoolErrorType::InvalidInput)),
        }
    };

    let ecr_url = format!(
        "{}.dkr.ecr.{}.amazonaws.com",
        registry.account_id, registry.region
    );

    // Tag for latest
    println!("Tagging image: {}:{}", image_name, DEFAULT_TAG);
    let local_tag = format!("{}:latest", image_name);
    let ecr_tag_latest = format!("{}/{}:latest", ecr_url, image_name);
    execute_docker(&["tag", &local_tag, &ecr_tag_latest])?;

    // Tag for version
    println!("Tagging image: {}:{}", image_name, new_version);
    let ecr_tag_version = format!("{}/{}:{}", ecr_url, image_name, new_version);
    execute_docker(&["tag", &local_tag, &ecr_tag_version])?;

    // Push latest
    println!("Pushing {}/{}:latest", ecr_url, image_name);
    execute_docker(&["push", &ecr_tag_latest])?;

    // Push version
    println!("Pushing {}/{}:{}", ecr_url, image_name, new_version);
    execute_docker(&["push", &ecr_tag_version])?;

    println!("Push completed successfully");
    Ok(())
}

/// Executes Docker command with error handling.
fn execute_docker(args: &[&str]) -> Result<()> {
    let status = Command::new("docker").args(args).status().map_err(|e| {
        StoolError::new(StoolErrorType::CommandExecutionFailed)
            .with_message(format!("Failed to execute docker {}", args.join(" ")))
            .with_source(e)
    })?;

    if !status.success() {
        return Err(StoolError::new(StoolErrorType::CommandExecutionFailed)
            .with_message(format!("Docker command failed: docker {}", args.join(" "))));
    }

    Ok(())
}

/// Retrieves latest version tag from ECR repository.
///
/// Returns `None` if the repository does not exist or has no version tags.
///
/// # Errors
/// Returns error if ECR cannot be read, so that an existing version is not
/// taken for a missing one and overwritten.
fn get_latest_ecr_version(registry: &EcrRegistry, image_name: &str) -> Result<Option<String>> {
    let mut args = vec![
        "ecr",
        "describe-images",
        "--repository-name",
        image_name,
        "--region",
        &registry.region,
        "--query",
        "imageDetails[*].imageTags[]",
        "--output",
        "text",
    ];

    let profile_flag;
    if let Some(ref profile) = registry.sso_profile {
        profile_flag = profile.clone();
        args.push("--profile");
        args.push(&profile_flag);
    }

    let output = Command::new("aws").args(&args).output().map_err(|e| {
        StoolError::new(StoolErrorType::CommandExecutionFailed)
            .with_message("Failed to execute aws ecr describe-images")
            .with_source(e)
    })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if is_missing_repository(&stderr) {
            return Ok(None);
        }
        return Err(
            StoolError::new(StoolErrorType::AwsCommandFailed).with_message(format!(
                "Failed to read versions of {} from ECR: {}",
                image_name,
                stderr.trim()
            )),
        );
    }

    Ok(highest_version(&String::from_utf8_lossy(&output.stdout)))
}

/// Checks whether an AWS CLI error says that the ECR repository does not exist.
fn is_missing_repository(stderr: &str) -> bool {
    stderr.contains("(RepositoryNotFoundException)")
}

/// Finds the highest semantic version (x.y.z) among whitespace-separated tags.
fn highest_version(tags: &str) -> Option<String> {
    tags.split_whitespace()
        .filter_map(|tag| Version::parse(tag).map(|v| (tag.to_string(), v)))
        .max_by(|(_, a), (_, b)| {
            a.major
                .cmp(&b.major)
                .then(a.middle.cmp(&b.middle))
                .then(a.minor.cmp(&b.minor))
        })
        .map(|(tag, _)| tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_missing_repository_counts_as_no_version() {
        assert!(is_missing_repository(
            "An error occurred (RepositoryNotFoundException) when calling the DescribeImages operation: The repository with name 'app' does not exist"
        ));
        for error in [
            "An error occurred (AccessDeniedException) when calling the DescribeImages operation: not authorized",
            "An error occurred (ExpiredTokenException) when calling the DescribeImages operation: expired",
            "Could not connect to the endpoint URL",
            "",
        ] {
            assert!(!is_missing_repository(error), "{error}");
        }
    }

    #[test]
    fn highest_version_compares_numbers() {
        assert_eq!(
            highest_version("latest\t0.9.0 0.10.1\n0.10.0 v1.0.0 1.2"),
            Some("0.10.1".to_string())
        );
        assert_eq!(highest_version("latest None"), None);
        assert_eq!(highest_version(""), None);
    }
}
