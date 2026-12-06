//! Configuration management for the req tool.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Main project configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Project name
    #[serde(default)]
    pub project: String,
    /// Source directories to scan
    #[serde(default = "default_source_dirs")]
    pub source_dirs: Vec<String>,
    /// Requirements directory
    #[serde(default = "default_requirements_dir")]
    pub requirements_dir: String,
    /// Adapter profiles for named import/export configurations
    #[serde(default)]
    pub profiles: std::collections::HashMap<String, Profile>,
    /// Default adapter
    #[serde(default = "default_adapter")]
    pub default_adapter: String,
    /// Project-defined requirement kinds (`[[kinds]]`); empty means the
    /// built-in HLR → LLR → TST kinds (LLR-0039).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<req_lib::KindSpec>,
    /// Namespace of this project's requirement IDs (`<project_id>:<ID>`,
    /// LLR-0043); `None` keeps IDs unqualified everywhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Upstream nodes whose requirements `req pull` copies (LLR-0044,
    /// experimental).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub upstream: Vec<UpstreamSpec>,
    /// Downstream nodes whose trace bundles `req publish` references
    /// (LLR-0045, experimental).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub downstream: Vec<DownstreamSpec>,
}

/// One `[[upstream]]` entry of `.req/config.toml` (LLR-0044).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpstreamSpec {
    /// Namespace of the upstream; must equal the upstream's `project_id`.
    pub id: String,
    /// Local path of the upstream project (relative to the project root).
    pub source: String,
}

/// One `[[downstream]]` entry of `.req/config.toml` (LLR-0045).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DownstreamSpec {
    /// Namespace of the downstream; must equal its bundle's `project_id`.
    pub id: String,
    /// Local path of the downstream's trace bundle (relative to the project
    /// root).
    pub bundle: String,
}

fn default_source_dirs() -> Vec<String> {
    vec!["src".to_string(), "tests".to_string()]
}

fn default_requirements_dir() -> String {
    "requirements".to_string()
}

fn default_adapter() -> String {
    "markdown".to_string()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            project: String::new(),
            source_dirs: default_source_dirs(),
            requirements_dir: default_requirements_dir(),
            profiles: std::collections::HashMap::new(),
            default_adapter: "markdown".to_string(),
            kinds: Vec::new(),
            project_id: None,
            upstream: Vec::new(),
            downstream: Vec::new(),
        }
    }
}

impl Config {
    // REQ: LLR-0008
    /// Load configuration from file, returning defaults if absent
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }

        let content = fs::read_to_string(path).map_err(Error::Io)?;
        let config: Config = toml::from_str(&content).map_err(Error::Toml)?;
        Ok(config)
    }

    /// Save configuration to file
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let content = toml::to_string_pretty(self)
            .map_err(|e| Error::Config(format!("Failed to serialize config: {}", e)))?;

        fs::write(path, content).map_err(Error::Io)?;
        Ok(())
    }

    /// The validated kind set of this configuration.
    // REQ: LLR-0039
    pub fn kind_set(&self) -> Result<req_lib::KindSet> {
        req_lib::KindSet::from_specs(&self.kinds)
            .map_err(|msg| Error::Config(format!("invalid [[kinds]] in .req/config.toml: {msg}")))
    }

    /// The validated local namespace (`project_id`), if configured.
    // REQ: LLR-0043
    pub fn namespace(&self) -> Result<Option<&str>> {
        match self.project_id.as_deref() {
            Some(ns) if !req_lib::namespace::is_valid_namespace(ns) => Err(Error::Config(format!(
                "invalid project_id '{ns}' in .req/config.toml: expected an uppercase letter \
                 followed by uppercase letters, digits or '_'"
            ))),
            ns => Ok(ns),
        }
    }

    /// The validated `[[upstream]]` entries.
    // REQ: LLR-0044
    pub fn upstreams(&self) -> Result<&[UpstreamSpec]> {
        let local = self.namespace()?;
        let mut seen = std::collections::BTreeSet::new();
        for up in &self.upstream {
            let problem = if !req_lib::namespace::is_valid_namespace(&up.id) {
                Some("is not a valid namespace")
            } else if Some(up.id.as_str()) == local {
                Some("equals the local project_id")
            } else if !seen.insert(up.id.as_str()) {
                Some("is declared twice")
            } else if up.source.trim().is_empty() {
                Some("has an empty source")
            } else {
                None
            };
            if let Some(problem) = problem {
                return Err(Error::Config(format!(
                    "invalid [[upstream]] '{}' in .req/config.toml: {problem}",
                    up.id
                )));
            }
        }
        Ok(&self.upstream)
    }

    /// The validated `[[downstream]]` entries.
    // REQ: LLR-0045
    pub fn downstreams(&self) -> Result<&[DownstreamSpec]> {
        let local = self.namespace()?;
        let mut seen = std::collections::BTreeSet::new();
        for down in &self.downstream {
            let problem = if !req_lib::namespace::is_valid_namespace(&down.id) {
                Some("is not a valid namespace")
            } else if Some(down.id.as_str()) == local {
                Some("equals the local project_id")
            } else if self.upstream.iter().any(|u| u.id == down.id) {
                Some("is also declared as [[upstream]]")
            } else if !seen.insert(down.id.as_str()) {
                Some("is declared twice")
            } else if down.bundle.trim().is_empty() {
                Some("has an empty bundle path")
            } else {
                None
            };
            if let Some(problem) = problem {
                return Err(Error::Config(format!(
                    "invalid [[downstream]] '{}' in .req/config.toml: {problem}",
                    down.id
                )));
            }
        }
        Ok(&self.downstream)
    }

    /// Get the requirements directory path
    pub fn requirements_path(&self, base: &Path) -> PathBuf {
        base.join(&self.requirements_dir)
    }

    /// Get the SQLite cache path
    pub fn cache_path(&self, base: &Path) -> PathBuf {
        base.join(".req").join("cache.db")
    }

    /// Get the config file path for a project root
    pub fn config_path(base: &Path) -> PathBuf {
        base.join(".req").join("config.toml")
    }
}

/// Named import/export profile
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    /// Format adapter to use
    pub format: String,
    /// Optional mapping configuration file
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mapping: Option<String>,
    /// Optional source path (for import profiles)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// Resolve the requirements directory of the project at `base`, honouring a
/// custom `requirements_dir` in `.req/config.toml`. Falls back to the default
/// `requirements/` when the config is missing or unreadable.
// REQ: LLR-0008
pub fn resolve_requirements_dir(base: &Path) -> PathBuf {
    Config::load(&Config::config_path(base))
        .unwrap_or_default()
        .requirements_path(base)
}

/// Check if a project has been initialized in a directory: `.req/` exists and
/// so does the configured requirements directory.
// REQ: LLR-0008
pub fn is_initialized(base: &Path) -> bool {
    base.join(".req").exists() && resolve_requirements_dir(base).exists()
}

/// Initialize a new project in a directory
pub fn init_project(base: &Path, project_name: Option<&str>) -> Result<()> {
    fs::create_dir_all(base.join(".req"))?;
    fs::create_dir_all(base.join("requirements/hlr"))?;
    fs::create_dir_all(base.join("requirements/llr"))?;
    fs::create_dir_all(base.join("requirements/tst"))?;

    let mut config = Config::default();
    if let Some(name) = project_name {
        config.project = name.to_string();
    }

    let config_path = Config::config_path(base);
    config.save(&config_path)?;

    fs::write(
        base.join(".req/.gitignore"),
        "# Cache database — can be regenerated\n*.db\n",
    )?;

    Ok(())
}
