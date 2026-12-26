use crate::fsutil;
use crate::paths::Paths;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;

pub const STATE_SCHEMA_VERSION: u32 = 1;

/// World-readable enforcement snapshot written every `gauntlet enforce` run.
/// `gauntlet status` and `gauntlet schedule show` read this file without root (SEC-6, SEC-8).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct State {
    pub schema_version: u32,
    pub initialized: bool,
    pub target_user: String,
    pub in_window: bool,
    #[serde(default)]
    pub active_windows: Vec<String>,
    #[serde(default)]
    pub schedule: Vec<String>,
    pub next_transition_unix: Option<i64>,
    pub next_transition_label: Option<String>,
    pub next_transition_into_window: Option<bool>,
    pub rules_count: usize,
    #[serde(default)]
    pub domains: Vec<String>,
    #[serde(default)]
    pub dns_active: bool,
    #[serde(default)]
    pub dns_status: String,
    #[serde(default)]
    pub dns_down_since_unix: Option<i64>,
    #[serde(default)]
    pub dns_fail_open: bool,
    #[serde(default)]
    pub firewall_active: bool,
    #[serde(default)]
    pub firewall_status: String,
    pub sudo_window_enabled: bool,
    #[serde(default)]
    pub sudo_window_active: bool,
    pub sudo_window_status: String,
    #[serde(default)]
    pub root_equiv_groups: Vec<String>,
    #[serde(default)]
    pub ended_root_shells: usize,
    #[serde(default)]
    pub covered_browsers: Vec<String>,
    #[serde(default)]
    pub uncovered_browsers: Vec<String>,
    #[serde(default)]
    pub browser_restart_warnings: Vec<String>,
    pub last_tick_unix: i64,
    pub last_transition_unix: Option<i64>,
    pub last_transition_kind: Option<String>,
    pub tick_count: u64,
    pub reconciled_gap_seconds: Option<i64>,
}

impl State {
    pub fn load(paths: &Paths) -> Result<Option<Self>> {
        let file = paths.state_file();
        if !file.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&file)
            .with_context(|| format!("failed to read {}", file.display()))?;
        let state: State = serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse {}", file.display()))?;
        Ok(Some(state))
    }

    /// Atomic world-readable write (0644 in 0755 dir) so non-root commands
    /// (`status`, `schedule show`) can read state cleanly (SEC-6, SEC-8).
    pub fn save(&self, paths: &Paths) -> Result<()> {
        let mut rendered =
            serde_json::to_string_pretty(self).context("failed to serialize state")?;
        rendered.push('\n');
        fsutil::atomic_write(&paths.state_file(), rendered.as_bytes(), 0o644, 0o755)
    }
}
