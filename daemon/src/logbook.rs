//! Root-only event log: one tab-separated line per event
//! (`time  layer  event  detail`). Auto-prunes by age and size.
//!
//! Blocks done silently by the browser's own URL list never reach MindGate
//! and so cannot be logged; `mg logs` says so.

use mindgate_common::{format_utc, log_path, now_ms};
use std::collections::HashMap;
use std::io::Write;
use std::sync::{Mutex, OnceLock};

const KEEP_LINES: usize = 5000;
const KEEP_DAYS: u64 = 14;
const DEDUPE_WINDOW_MS: u64 = 60_000;

static RECENT: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();

pub fn record(layer: &str, event: &str, detail: &str) {
    let line = format!(
        "{}\t{}\t{}\t{}\n",
        format_utc(now_ms()),
        layer,
        event,
        detail.replace(['\n', '\t'], " ")
    );
    let path = log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let result = (|| -> std::io::Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&path)?;
        file.write_all(line.as_bytes())
    })();
    if let Err(error) = result {
        tracing::warn!(error = %error, "could not write event log");
    }
}

/// Like `record`, but drops repeats of the same key inside one minute so a
/// browser retrying a blocked name does not flood the log.
pub fn record_deduped(key: &str, layer: &str, event: &str, detail: &str) {
    let now = now_ms();
    let map = RECENT.get_or_init(|| Mutex::new(HashMap::new()));
    {
        let mut map = map.lock().unwrap();
        if map.len() > 4096 {
            map.retain(|_, at| now.saturating_sub(*at) < DEDUPE_WINDOW_MS);
        }
        if let Some(at) = map.get(key) {
            if now.saturating_sub(*at) < DEDUPE_WINDOW_MS {
                return;
            }
        }
        map.insert(key.to_string(), now);
    }
    record(layer, event, detail);
}

pub fn tail(max: usize) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(log_path()) else {
        return Vec::new();
    };
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max.min(KEEP_LINES));
    lines[start..].iter().map(|l| l.to_string()).collect()
}

pub fn prune() {
    let path = log_path();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let cutoff = format_utc(now_ms().saturating_sub(KEEP_DAYS * 86_400_000));
    let kept: Vec<&str> = text
        .lines()
        .filter(|line| line.get(..19).is_some_and(|ts| ts >= cutoff.as_str()))
        .collect();
    let start = kept.len().saturating_sub(KEEP_LINES);
    if kept.len() != text.lines().count() || start > 0 {
        let mut out = kept[start..].join("\n");
        out.push('\n');
        let _ = std::fs::write(&path, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_and_tails() {
        let _guard = crate::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("mg-log-test-{}", std::process::id()));
        std::env::set_var("MINDGATE_LOG", dir.join("events.log"));
        record("dns", "block", "example.com\trule=domain:example.com");
        record_deduped("k", "dns", "block", "a");
        record_deduped("k", "dns", "block", "a");
        let lines = tail(10);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("\tdns\tblock\t"));
        prune();
        assert_eq!(tail(10).len(), 2);
    }
}
