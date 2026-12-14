use crate::plugin::PluginManifest;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const PRODUCTION_URL: &str = "https://github.com/sloppy-plugins/catalogue.git";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Catalogue {
    pub catalogue_version: u32,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub plugins: Vec<Plugin>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub repository: String,
    pub versions: Vec<Release>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub commit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<PackageSource>,
    #[serde(default = "dot")]
    pub package_directory: String,
    pub manifest: PluginManifest,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PackageSource {
    Npm {
        package: String,
        url: String,
        sha256: String,
        format: ArchiveFormat,
    },
    Pypi {
        project: String,
        url: String,
        sha256: String,
        format: ArchiveFormat,
    },
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub enum ArchiveFormat {
    #[serde(rename = "tar.gz")]
    TarGz,
    #[serde(rename = "zip")]
    Zip,
}
impl PackageSource {
    pub fn archive(&self) -> (&str, &str, ArchiveFormat) {
        match self {
            Self::Npm {
                url,
                sha256,
                format,
                ..
            }
            | Self::Pypi {
                url,
                sha256,
                format,
                ..
            } => (url, sha256, *format),
        }
    }
    pub fn label(&self) -> String {
        match self {
            Self::Npm { package, .. } => format!("npm · {package}"),
            Self::Pypi { project, .. } => format!("PyPI · {project}"),
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        let (url, digest, format) = self.archive();
        repository_url(url)?;
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("Registry packages require a lowercase SHA-256 digest".into());
        }
        let valid = match self {
            Self::Npm { package, .. } => {
                let parts = package.split('/').collect::<Vec<_>>();
                format == ArchiveFormat::TarGz
                    && match parts.as_slice() {
                        [name] => registry_name(name, true),
                        [scope, name] => {
                            scope.starts_with('@')
                                && registry_name(&scope[1..], true)
                                && registry_name(name, true)
                        }
                        _ => false,
                    }
            }
            Self::Pypi { project, .. } => registry_name(project, false),
        };
        if !valid {
            return Err("Invalid registry package name or archive format".into());
        }
        Ok(())
    }
}
fn registry_name(name: &str, lowercase: bool) -> bool {
    !name.is_empty()
        && name.len() <= 214
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name.bytes().all(|b| {
            (if lowercase {
                b.is_ascii_lowercase()
            } else {
                b.is_ascii_alphabetic()
            }) || b.is_ascii_digit()
                || b"._-".contains(&b)
        })
}
fn dot() -> String {
    ".".into()
}

pub fn repository_url(value: &str) -> Result<String, String> {
    let parsed = url::Url::parse(value).map_err(|_| "Enter an HTTPS Git repository URL")?;
    if parsed.scheme() != "https"
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.path().trim_matches('/').is_empty()
        || value.chars().any(|c| c.is_control() || c == ' ')
    {
        return Err("Catalogue and plugin repositories must use HTTPS, without embedded credentials, query strings, or fragments".into());
    }
    Ok(format!(
        "{}.git",
        parsed
            .as_str()
            .trim_end_matches('/')
            .trim_end_matches(".git")
    ))
}
fn text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
}
impl Catalogue {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > 8 * 1024 * 1024 {
            return Err("Catalogue exceeds the 8 MB limit".into());
        }
        let result: Self = serde_json::from_slice(bytes).map_err(|e| {
            format!("This repository does not contain a valid Sloppy catalogue: {e}")
        })?;
        result.validate()?;
        Ok(result)
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.catalogue_version != 1
            || self.kind != "sloppy.plugin-catalogue"
            || !text(&self.name, 160)
            || self.description.len() > 4096
            || self.plugins.len() > 512
        {
            return Err("Unsupported or invalid Sloppy catalogue header".into());
        }
        let mut ids = BTreeSet::new();
        for plugin in &self.plugins {
            if !ids.insert(&plugin.id)
                || !text(&plugin.name, 160)
                || plugin.description.len() > 4096
                || plugin.versions.is_empty()
                || plugin.versions.len() > 256
            {
                return Err(
                    "Catalogue plugins require unique IDs, a name, and 1–256 versions".into(),
                );
            }
            repository_url(&plugin.repository)?;
            let mut versions = BTreeSet::new();
            for release in &plugin.versions {
                semver::Version::parse(&release.version)
                    .map_err(|_| "Catalogue releases must use semantic versions")?;
                if !versions.insert(&release.version) {
                    return Err("Catalogue versions must be unique".into());
                }
                if let Some(source) = &release.source {
                    source.validate()?;
                    if !release.commit.is_empty() {
                        return Err("A release cannot specify both Git and registry sources".into());
                    }
                } else if ![40, 64].contains(&release.commit.len())
                    || !release.commit.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Err(
                        "Catalogue versions must be unique and pinned to a full Git commit hash"
                            .into(),
                    );
                }
                crate::setup::relative_path(&release.package_directory)?;
                release.manifest.validate()?;
                if release.manifest.plugin.id != plugin.id
                    || release.manifest.plugin.version != release.version
                {
                    return Err(
                        "Catalogue plugin identity/version/name does not match its inline manifest"
                            .into(),
                    );
                }
            }
        }
        Ok(())
    }
}
impl Plugin {
    pub fn latest(&self) -> Option<&Release> {
        let stable = self
            .versions
            .iter()
            .any(|r| semver::Version::parse(&r.version).is_ok_and(|v| v.pre.is_empty()));
        self.versions
            .iter()
            .filter(|r| {
                !stable || semver::Version::parse(&r.version).is_ok_and(|v| v.pre.is_empty())
            })
            .max_by_key(|r| semver::Version::parse(&r.version).ok())
    }
}

#[cfg(test)]
mod registry_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn registry_sources_require_digest_and_cannot_disguise_git_sources() {
        for (kind, key, name, format) in [
            ("npm", "package", "@example/plugin", "tar.gz"),
            ("pypi", "project", "example-plugin", "zip"),
        ] {
            let mut value = json!({"catalogue_version":1,"type":"sloppy.plugin-catalogue","name":"Test","plugins":[{"id":"example","name":"Example","repository":"https://example.com/plugin","versions":[{"version":"1.0.0","package_directory":"package","source":{"kind":kind,key:name,"url":"https://example.com/archive","sha256":"b".repeat(64),"format":format},"manifest":{"manifest_version":1,"protocol_version":1,"plugin":{"id":"example","name":"Example","version":"1.0.0"},"runtime":{"kind":"process","executables":{"linux-x86_64":"adapter.py"}}}}]}]});
            assert!(Catalogue::parse(&serde_json::to_vec(&value).unwrap()).is_ok());
            value["plugins"][0]["versions"][0]["source"]["sha256"] = json!("short");
            assert!(Catalogue::parse(&serde_json::to_vec(&value).unwrap()).is_err());
            value["plugins"][0]["versions"][0]["source"]["sha256"] = json!("b".repeat(64));
            value["plugins"][0]["versions"][0]["commit"] = json!("a".repeat(40));
            assert!(Catalogue::parse(&serde_json::to_vec(&value).unwrap()).is_err());
        }
    }
}
