//! Block-list configuration for the v2 daemon.
//!
//! The daemon owns the rule store: one root-owned TOML file. This replaces
//! the `MINDGATE_BLOCK_*` environment-placeholder lists from the early
//! proxy WIP. Rules are durable, edited only through `mindgate block ...`,
//! and cannot change while a lock is active (enforced in `server.rs`,
//! matching the SCOPE-V2 "block list cannot be edited during a lock"
//! guarantee).

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const DEFAULT_CONFIG_PATH: &str = "/etc/mindgate/config.toml";

/// The complete block list. Field names double as TOML keys, so the file
/// looks like:
///
/// ```toml
/// domains = ["example.com"]
/// paths = ["/r/gaming"]
/// keywords = ["facebook"]
/// subreddits = ["askscience"]
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Blocklist {
    pub domains: Vec<String>,
    pub paths: Vec<String>,
    pub keywords: Vec<String>,
    pub subreddits: Vec<String>,
}

pub fn config_path() -> PathBuf {
    std::env::var_os("MINDGATE_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_CONFIG_PATH))
}

/// Loads the block list from disk. A missing file is an empty list, not an
/// error — a fresh install has nothing blocked until the user says otherwise.
pub fn load(path: &Path) -> Result<Blocklist> {
    if !path.exists() {
        return Ok(Blocklist::default());
    }
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let list = toml::from_str(&raw)
        .with_context(|| format!("failed to parse {}", path.display()))?;
    Ok(list)
}

/// Persists a block list atomically (temp file + rename) so a crash mid-write
/// can never leave a truncated rule file behind.
pub fn save(path: &Path, list: &Blocklist) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .with_context(|| format!("failed to create {}", parent.display()))?;

    let raw = toml::to_string_pretty(list).context("failed to encode block list")?;
    let temp = path.with_extension("toml.tmp");
    std::fs::write(&temp, raw)
        .with_context(|| format!("failed to write {}", temp.display()))?;
    std::fs::rename(&temp, path)
        .with_context(|| format!("failed to replace {}", path.display()))?;
    Ok(())
}

// Conversions to/from the wire type (`common::BlockRules`) so the CLI and the
// daemon can exchange the rule set over the control socket.
impl From<mindgate_common::BlockRules> for Blocklist {
    fn from(rules: mindgate_common::BlockRules) -> Self {
        Self {
            domains: rules.domains,
            paths: rules.paths,
            keywords: rules.keywords,
            subreddits: rules.subreddits,
        }
    }
}

impl Blocklist {
    /// Wire representation for the control socket (kept as an inherent method
    /// rather than `From<&Blocklist>` — that direction would violate the
    /// orphan rule, since both `From` and `BlockRules` are foreign).
    pub fn to_wire(&self) -> mindgate_common::BlockRules {
        mindgate_common::BlockRules {
            domains: self.domains.clone(),
            paths: self.paths.clone(),
            keywords: self.keywords.clone(),
            subreddits: self.subreddits.clone(),
        }
    }
}