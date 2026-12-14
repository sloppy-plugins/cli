use serde::{Deserialize, Serialize};
use std::path::{Component, Path};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    pub runtime: Runtime,
    pub minimum_version: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Runtime {
    Python,
    Node,
    Git,
}
impl Runtime {
    pub fn name(self) -> &'static str {
        match self {
            Self::Python => "Python",
            Self::Node => "Node.js",
            Self::Git => "Git",
        }
    }
    pub fn download_url(self) -> &'static str {
        match self {
            Self::Python => "https://www.python.org/downloads/",
            Self::Node => "https://nodejs.org/en/download",
            Self::Git => "https://git-scm.com/downloads",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    PythonVenv {
        requirements: String,
        #[serde(default = "venv")]
        directory: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sdk: Option<GitDependency>,
    },
    NpmInstall {
        #[serde(default = "dot")]
        directory: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sdk: Option<GitDependency>,
    },
    Command {
        program: String,
        arguments: Vec<String>,
        #[serde(default = "dot")]
        directory: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        if_missing: Option<String>,
    },
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GitDependency {
    pub repository: String,
    pub commit: String,
    pub package_directory: String,
}
impl GitDependency {
    fn validate(&self) -> Result<(), String> {
        crate::catalogue::repository_url(&self.repository)?;
        relative_path(&self.package_directory)?;
        if ![40, 64].contains(&self.commit.len())
            || !self.commit.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("SDK Git sources require a full commit hash".into());
        }
        Ok(())
    }
}
fn venv() -> String {
    ".venv".into()
}
fn dot() -> String {
    ".".into()
}

pub fn relative_path(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 512
        || value.contains('\\')
        || value.contains(':')
        || value.chars().any(char::is_control)
        || Path::new(value)
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err("Package paths must be relative and cannot contain parent traversal".into());
    }
    Ok(())
}
pub fn version(value: &str) -> Result<semver::Version, String> {
    let pieces = value.split('.').count();
    semver::Version::parse(&match pieces {
        1 => format!("{value}.0.0"),
        2 => format!("{value}.0"),
        _ => value.into(),
    })
    .map_err(|_| "Use a numeric runtime minimum version such as 3.11 or 22.0.0".into())
}
pub fn validate(dependencies: &[Dependency], steps: &[Step]) -> Result<(), String> {
    if dependencies.len() > 8 || steps.len() > 32 {
        return Err("Too many dependencies or initialization steps".into());
    }
    let mut seen = Vec::new();
    for dependency in dependencies {
        if seen.contains(&dependency.runtime) {
            return Err("Duplicate runtime dependency".into());
        }
        seen.push(dependency.runtime);
        version(&dependency.minimum_version)?;
    }
    for step in steps {
        match step {
            Step::PythonVenv {
                requirements,
                directory,
                sdk,
            } => {
                relative_path(requirements)?;
                relative_path(directory)?;
                if let Some(sdk) = sdk {
                    sdk.validate()?;
                    if !seen.contains(&Runtime::Git) {
                        return Err("A Git SDK source requires a declared Git dependency".into());
                    }
                }
                if directory == "." || !seen.contains(&Runtime::Python) {
                    return Err("Python setup requires a declared Python dependency and a separate environment directory".into());
                }
            }
            Step::NpmInstall { directory, sdk } => {
                relative_path(directory)?;
                if let Some(sdk) = sdk {
                    sdk.validate()?;
                    if !seen.contains(&Runtime::Git) {
                        return Err("A Git SDK source requires a declared Git dependency".into());
                    }
                }
                if !seen.contains(&Runtime::Node) {
                    return Err("npm setup requires a declared Node.js dependency".into());
                }
            }
            Step::Command {
                program,
                arguments,
                directory,
                if_missing,
            } => {
                relative_path(directory)?;
                if let Some(path) = if_missing {
                    relative_path(path)?;
                }
                if program.is_empty()
                    || program.starts_with('-')
                    || program.contains(['/', '\\'])
                    || program.chars().any(char::is_control)
                    || arguments.len() > 64
                    || arguments.iter().any(|s| s.len() > 4096 || s.contains('\0'))
                {
                    return Err("Initialization commands require an executable name and bounded argument array".into());
                }
            }
        }
    }
    Ok(())
}
