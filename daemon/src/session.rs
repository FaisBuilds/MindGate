//! session.rs — systemd-logind awareness for the v2 daemon.
//!
//! SCOPE-V2 lists MVP1's logind/session handling under "what to keep". The
//! v2 rewrite no longer kills browsers, so the *failure mode* that logind
//! guarded against (heartbeat misjudgment during a screen lock) no longer
//! exists — what remains is session awareness for honest state reporting and
//! a hook for future session-aware behavior.
//!
//! This is a polling implementation over the `loginctl` CLI: no new
//! dependencies, and it fails soft to "unlocked" whenever logind is absent
//! (same posture as `self_watch.rs`'s systemd detection). A full
//! signal-based integration (D-Bus `SessionLock`/`PrepareForSleep` via zbus)
//! is a documented follow-up in CONTEXT.md.

use std::process::Command;
use std::time::Duration;

const POLL_INTERVAL: Duration = Duration::from_secs(5);

/// Polls logind for session lock state and logs transitions. Best-effort:
/// silently degrades to "unlocked" whenever loginctl/logind is unavailable.
pub fn spawn() {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(POLL_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut was_locked = false;

        loop {
            interval.tick().await;

            let locked = session_locked();
            if locked != was_locked {
                if locked {
                    tracing::info!("logind: active graphical session locked");
                } else {
                    tracing::info!("logind: active graphical session unlocked");
                }
                was_locked = locked;
            }
        }
    });
}

/// True when any active graphical session reports `LockedHint=yes`.
fn session_locked() -> bool {
    let list = match Command::new("loginctl")
        .args(["list-sessions", "--no-legend"])
        .output()
    {
        Ok(out) if out.status.success() => out,
        _ => return false,
    };

    for line in String::from_utf8_lossy(&list.stdout).lines() {
        let session = match line.split_whitespace().next() {
            Some(session) => session.to_string(),
            None => continue,
        };
        let show = match Command::new("loginctl")
            .args([
                "show-session",
                &session,
                "-p",
                "LockedHint",
                "-p",
                "Active",
                "--no-pager",
            ])
            .output()
        {
            Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
            _ => continue,
        };
        let is_locked = show.lines().any(|line| line.trim() == "LockedHint=yes");
        let is_active = !show.lines().any(|line| line.trim() == "Active=no");
        if is_locked && is_active {
            return true;
        }
    }
    false
}