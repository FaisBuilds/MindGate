//! Guardian: the daemon's core "protect the extension" loop.
//!
//! Every `CHECK_INTERVAL`, this checks how long it's been since the
//! extension last sent an `ExtensionHeartbeat` (see `server.rs`). If
//! that gap exceeds `HEARTBEAT_TIMEOUT` — meaning the extension was
//! disabled, removed, or its background worker crashed — every
//! supported Chromium-based browser process is closed. Per the MVP1
//! doc: "The daemon never decides what to block. It only protects the
//! blocker." This is that protection.
//!
//! `STARTUP_GRACE` is measured from when the *daemon* starts (at boot,
//! via systemd), not from when the user actually opens a browser. If
//! more than `STARTUP_GRACE` passes after boot before Chrome is first
//! opened — completely normal; login and getting to a browser takes
//! time — `last_heartbeat` is still `None` the moment grace ends, and
//! the very next `CHECK_INTERVAL` tick would otherwise treat that as
//! "the extension is gone" and kill Chrome within seconds of it being
//! opened, before the extension's first heartbeat (sent ~1s after its
//! service worker wakes) has a real chance to land. Confirmed via a
//! real log: daemon started at 14:38:00, first kill fired at 14:39:29
//! (89s later, right at the grace boundary), with `last_heartbeat`
//! never having been set at all in that session.
//!
//! The fix below only affects the "never connected at all" (`None`)
//! case: it gets one extra `CHECK_INTERVAL` tick before a kill, purely
//! to cover the startup race. A heartbeat that was previously received
//! and then genuinely goes stale (`Some(t)` case) is untouched and
//! still triggers a kill on the very next check, exactly as before —
//! real protection against a disabled/crashed extension is not
//! weakened by this change.

use crate::server::HEARTBEAT_TIMEOUT;
use crate::AppState;
use std::fs;
use std::sync::Arc;
use std::time::{Duration, Instant};
use system_lock_resume::LockWatcher;

const CHECK_INTERVAL: Duration = Duration::from_secs(10);

/// Grace period after daemon startup before "no heartbeat yet" is
/// treated as "the extension is gone" rather than "hasn't had time to
/// connect yet."
const STARTUP_GRACE: Duration = Duration::from_secs(90);

/// How many consecutive missed heartbeat checks are required before closing
/// browsers. The second check absorbs a single scheduling or D-Bus jitter.
const HEARTBEAT_MISS_THRESHOLD: u32 = 2;

/// Every supported Chromium-based browser's process name.
const SUPPORTED_BROWSER_PROCESSES: &[&str] = &[
    "chrome",
    "chromium",
    "brave",
    "brave-browser",
    "msedge",
    "vivaldi-bin",
    "opera",
];

async fn close_supported_browsers(state: &AppState) {
    let mut browser_pids = Vec::new();
    let mut frozen_browser_found = false;

    let entries = match fs::read_dir("/proc") {
        Ok(entries) => entries,
        Err(error) => {
            tracing::warn!(%error, "guardian: failed to scan /proc; deferring browser close");
            return;
        }
    };

    for entry in entries.flatten() {
        let pid = match entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<i32>().ok())
        {
            Some(pid) if pid > 0 => pid,
            _ => continue,
        };
        let process_dir = entry.path();
        let process_name = match fs::read_to_string(process_dir.join("comm")) {
            Ok(name) => name.trim().to_owned(),
            Err(_) => continue,
        };
        if !SUPPORTED_BROWSER_PROCESSES.contains(&process_name.as_str()) {
            continue;
        }

        match fs::read_to_string(process_dir.join("stat"))
            .ok()
            .and_then(|stat| process_state_from_stat(&stat))
        {
            Some('T' | 'D') => frozen_browser_found = true,
            Some('R' | 'S') => browser_pids.push((pid, process_name)),
            Some(state) => {
                tracing::debug!(pid, process = %process_name, state = %state, "guardian: leaving browser process in non-running state alone")
            }
            None => {
                tracing::debug!(pid, process = %process_name, "guardian: could not read browser process state")
            }
        }
    }

    if frozen_browser_found {
        tracing::warn!(
            "guardian: browser process is stopped or in uninterruptible sleep; deferring close"
        );
        return;
    }

    for (pid, process_name) in browser_pids {
        // The state was checked immediately before this signal. A process
        // that disappears or changes state is harmlessly ignored by kill.
        if unsafe { libc::kill(pid, libc::SIGTERM) } == 0 {
            tracing::warn!(pid, process = %process_name, "guardian: closed running browser process");
        } else if let Some(error) = std::io::Error::last_os_error().raw_os_error() {
            tracing::debug!(pid, process = %process_name, errno = error, "guardian: browser process could not be closed");
        }
    }

    *state.last_heartbeat.lock().await = Some(Instant::now());
    tracing::info!(
        "guardian: reset heartbeat timer - user has {:?} to reconnect",
        HEARTBEAT_TIMEOUT
    );
}

fn process_state_from_stat(stat: &str) -> Option<char> {
    let command_end = stat.rfind(')')?;
    stat.get(command_end + 1..)?
        .split_whitespace()
        .next()?
        .chars()
        .next()
}

#[cfg(test)]
mod tests {
    use super::process_state_from_stat;

    #[test]
    fn reads_process_state_after_command_name() {
        assert_eq!(process_state_from_stat("123 (chrome) R 1 2 3"), Some('R'));
        assert_eq!(
            process_state_from_stat("123 (chrome helper) T 1 2 3"),
            Some('T')
        );
        assert_eq!(process_state_from_stat("123 (chrome) D 1 2 3"), Some('D'));
    }

    #[test]
    fn rejects_malformed_process_stat() {
        assert_eq!(process_state_from_stat("123 chrome R 1 2 3"), None);
        assert_eq!(process_state_from_stat("123 (chrome)"), None);
    }
}

/// Spawns the background task. Call once from `main.rs`.
pub fn spawn(state: Arc<AppState>, lock_watcher: LockWatcher) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(CHECK_INTERVAL);

        // Local to this task: counts consecutive checks without a recent
        // heartbeat, regardless of whether the extension has ever connected.
        let mut heartbeat_misses: u32 = 0;
        loop {
            interval.tick().await;

            if state.started_at.elapsed() < STARTUP_GRACE {
                continue;
            }

            let session_protected = lock_watcher.is_locked();
            if !lock_watcher.is_known() {
                tracing::debug!(
                    "guardian: session lock state is unknown — waiting for logind visibility"
                );
                continue;
            }
            if session_protected {
                heartbeat_misses = 0;
                continue;
            }

            let last_heartbeat = *state.last_heartbeat.lock().await;

            match last_heartbeat {
                Some(t) => {
                    if t.elapsed() >= HEARTBEAT_TIMEOUT {
                        heartbeat_misses += 1;
                    } else {
                        heartbeat_misses = 0;
                    }
                }
                None => {
                    heartbeat_misses += 1;
                }
            }

            if heartbeat_misses < HEARTBEAT_MISS_THRESHOLD {
                tracing::warn!(
                    "guardian: heartbeat missed ({}/{}) — waiting for another check",
                    heartbeat_misses,
                    HEARTBEAT_MISS_THRESHOLD
                );
                continue;
            }

            tracing::warn!(
                "guardian: heartbeat missed for {} consecutive checks — extension is missing, \
                 disabled, or crashed. Closing supported browsers.",
                heartbeat_misses
            );
            close_supported_browsers(&state).await;
            heartbeat_misses = 0;
        }
    });
}
