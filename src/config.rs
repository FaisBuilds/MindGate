use crate::fsutil;
use crate::paths::Paths;
use crate::schedule::ScheduleWindow;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;

pub const CONFIG_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Config {
    pub schema_version: u32,
    pub target_user: String,
    #[serde(default)]
    pub sudo_window_supported: bool,
    #[serde(default)]
    pub sudo_window_disabled_reason: Option<String>,
    #[serde(default)]
    pub schedule: Vec<ScheduleWindow>,
    #[serde(default)]
    pub domains: Vec<String>,
    #[serde(default)]
    pub trial_until_unix: Option<i64>,
    #[serde(default)]
    pub trial_domain: Option<String>,
    #[serde(default)]
    pub trial_completed: bool,
}

impl Config {
    pub fn new(target_user: String) -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            target_user,
            sudo_window_supported: false,
            sudo_window_disabled_reason: None,
            schedule: Vec::new(),
            domains: Vec::new(),
            trial_until_unix: None,
            trial_domain: None,
            trial_completed: false,
        }
    }

    pub fn load(paths: &Paths) -> Result<Option<Self>> {
        let file = paths.config_file();
        if !file.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&file)
            .with_context(|| format!("failed to read {}", file.display()))?;
        let cfg: Config =
            toml::from_str(&raw).with_context(|| format!("failed to parse {}", file.display()))?;
        Ok(Some(cfg))
    }

    /// Render config from validated structured state (SEC-3) and write
    /// atomically as root-only 0600 inside a 0700 directory (SEC-6).
    pub fn save(&self, paths: &Paths) -> Result<()> {
        let rendered = toml::to_string_pretty(self).context("failed to serialize config")?;
        fsutil::atomic_write(&paths.config_file(), rendered.as_bytes(), 0o600, 0o700)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::ScheduleWindow;
    use tempfile::tempdir;

    #[test]
    fn config_roundtrip_preserves_schedule() {
        let dir = tempdir().unwrap();
        let paths = Paths::for_test(dir.path());
        let mut cfg = Config::new("alice".into());
        cfg.sudo_window_supported = true;
        cfg.schedule
            .push(ScheduleWindow::parse("mon-fri", "09:00-17:00").unwrap());
        cfg.save(&paths).unwrap();

        let loaded = Config::load(&paths).unwrap().unwrap();
        assert_eq!(loaded, cfg);
    }
}
