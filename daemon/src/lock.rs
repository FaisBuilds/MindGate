//! The lock: persistent, timed, and immune to system clock changes.
//!
//! Inside one boot the remaining time is counted on CLOCK_BOOTTIME (a
//! monotonic clock that keeps running through suspend), so moving the wall
//! clock forward or backward changes nothing. The remaining time is
//! checkpointed to disk every few seconds. After a reboot the kernel clock
//! restarts, so the elapsed time is taken from the wall clock, but only
//! forward and never past what was really left; a clock set backward
//! counts as zero elapsed (the lock gets longer, never shorter).

use anyhow::Result;
use mindgate_common::{
    now_ms, read_lock_record, v2_lock_path, LockRecord, V2LockState, MAX_LOCK_MS, TRIAL_LOCK_MS,
};
use std::sync::{Mutex, OnceLock};

use crate::{fsutil, logbook};

struct Active {
    remaining_at_anchor: u64,
    anchor_boottime: u64,
}

struct Inner {
    active: Option<Active>,
    trial_used: bool,
}

pub struct LockManager {
    inner: Mutex<Inner>,
}

static GLOBAL: OnceLock<LockManager> = OnceLock::new();

/// The process-wide lock manager (initialised by `init`).
pub fn global() -> &'static LockManager {
    GLOBAL.get_or_init(|| LockManager::empty())
}

pub fn init() -> &'static LockManager {
    let manager = global();
    manager.load();
    manager
}

pub fn boottime_ms() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) };
    (ts.tv_sec as u64) * 1000 + (ts.tv_nsec as u64) / 1_000_000
}

pub fn boot_id() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// Remaining time after loading `record`, given the current clocks.
pub fn restore_remaining(
    record: &LockRecord,
    now_boottime: u64,
    current_boot_id: &str,
    now_wall: u64,
) -> u64 {
    if !record.locked {
        return 0;
    }
    let elapsed = if !record.boot_id.is_empty() && record.boot_id == current_boot_id {
        now_boottime.saturating_sub(record.checkpoint_boottime_ms)
    } else {
        now_wall.saturating_sub(record.checkpoint_wall_ms)
    };
    record.remaining_ms.saturating_sub(elapsed)
}

impl LockManager {
    fn empty() -> Self {
        Self {
            inner: Mutex::new(Inner {
                active: None,
                trial_used: false,
            }),
        }
    }

    fn load(&self) {
        let record = match read_lock_record() {
            Ok(Some(record)) => record,
            Ok(None) => return,
            Err(error) => {
                tracing::error!(error = %error, "lock file unreadable; starting without a lock");
                logbook::record("daemon", "lock-file-unreadable", &error.to_string());
                return;
            }
        };
        let remaining = restore_remaining(&record, boottime_ms(), &boot_id(), now_ms());
        let mut inner = self.inner.lock().unwrap();
        inner.trial_used = record.trial_used;
        if remaining > 0 {
            inner.active = Some(Active {
                remaining_at_anchor: remaining,
                anchor_boottime: boottime_ms(),
            });
            tracing::info!(remaining_ms = remaining, "restored lock");
            logbook::record("daemon", "lock-restored", &format!("remaining_ms={remaining}"));
        } else if record.locked {
            logbook::record("daemon", "lock-ended", "timer ended while the daemon was down");
        }
        drop(inner);
        if record.locked && remaining == 0 {
            let _ = self.persist();
        }
    }

    pub fn remaining_ms(&self) -> u64 {
        let inner = self.inner.lock().unwrap();
        match &inner.active {
            Some(a) => a
                .remaining_at_anchor
                .saturating_sub(boottime_ms().saturating_sub(a.anchor_boottime)),
            None => 0,
        }
    }

    pub fn is_active(&self) -> bool {
        self.remaining_ms() > 0
    }

    pub fn trial_used(&self) -> bool {
        self.inner.lock().unwrap().trial_used
    }

    pub fn state(&self) -> V2LockState {
        let remaining = self.remaining_ms();
        V2LockState {
            locked: remaining > 0,
            unlock_at_ms: (remaining > 0).then(|| now_ms() + remaining),
            remaining_ms: remaining,
            trial_used: self.trial_used(),
        }
    }

    /// Start a lock. Rules: 1 ms..7 days, no lock already running, and a
    /// fresh install's first lock is a 5 minute trial.
    pub fn start(&self, duration_ms: u64) -> Result<(), String> {
        if duration_ms == 0 {
            return Err("A lock needs a duration, for example `mg lock 25m`.".into());
        }
        if duration_ms > MAX_LOCK_MS {
            return Err("MindGate locks last at most 7 days. Try `mg lock 7d`.".into());
        }
        if self.is_active() {
            return Err(format!(
                "A lock is already running ({} left). It cannot be shortened or replaced.",
                mindgate_common::format_duration_ms(self.remaining_ms())
            ));
        }
        {
            let mut inner = self.inner.lock().unwrap();
            if !inner.trial_used && duration_ms > TRIAL_LOCK_MS {
                return Err("Your first lock is a 5-minute trial so you can see how MindGate behaves. Run `mg lock 5m` first.".into());
            }
            inner.trial_used = true;
            inner.active = Some(Active {
                remaining_at_anchor: duration_ms,
                anchor_boottime: boottime_ms(),
            });
        }
        self.persist().map_err(|error| {
            tracing::error!(error = %error, "could not persist lock");
            self.inner.lock().unwrap().active = None;
            "MindGate could not save the lock, so none was started. Check /var/lib/mindgate and try again.".to_string()
        })?;
        logbook::record("daemon", "lock-started", &format!("duration_ms={duration_ms}"));
        Ok(())
    }

    /// Write the current state to disk (also repairs a deleted or edited
    /// lock file).
    pub fn persist(&self) -> Result<()> {
        let remaining = self.remaining_ms();
        let record = LockRecord {
            locked: remaining > 0,
            unlock_at_ms: (remaining > 0).then(|| now_ms() + remaining),
            remaining_ms: remaining,
            boot_id: boot_id(),
            checkpoint_boottime_ms: boottime_ms(),
            checkpoint_wall_ms: now_ms(),
            trial_used: self.trial_used(),
        };
        fsutil::write_protected(
            &v2_lock_path(),
            &serde_json::to_vec_pretty(&record)?,
            record.locked,
        )
    }

    /// Called every few seconds: checkpoint, repair tampering, notice the end.
    pub fn tick(&self, was_active: &mut bool) {
        let active = self.is_active();
        if active {
            let on_disk_ok = match read_lock_record() {
                Ok(Some(r)) => r.locked,
                _ => false,
            };
            if !on_disk_ok {
                logbook::record("tamper", "repaired", "lock file was missing or edited; restored");
            }
        }
        if let Err(error) = self.persist() {
            tracing::error!(error = %error, "lock checkpoint failed");
        }
        if *was_active && !active {
            logbook::record("daemon", "lock-ended", "timer ended; enforcement stopped");
        }
        *was_active = active;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(remaining: u64) -> LockRecord {
        LockRecord {
            locked: true,
            unlock_at_ms: None,
            remaining_ms: remaining,
            boot_id: "boot-a".into(),
            checkpoint_boottime_ms: 1_000_000,
            checkpoint_wall_ms: 5_000_000,
            trial_used: true,
        }
    }

    #[test]
    fn same_boot_ignores_wall_clock_entirely() {
        // Wall clock jumped a year forward; boot clock moved 10 s.
        let r = restore_remaining(&record(60_000), 1_010_000, "boot-a", 5_000_000 + 31_536_000_000);
        assert_eq!(r, 50_000);
        // Wall clock jumped backward.
        let r = restore_remaining(&record(60_000), 1_010_000, "boot-a", 1);
        assert_eq!(r, 50_000);
    }

    #[test]
    fn new_boot_uses_forward_wall_time_only() {
        assert_eq!(restore_remaining(&record(60_000), 5, "boot-b", 5_030_000), 30_000);
        // Clock set backward counts as zero elapsed.
        assert_eq!(restore_remaining(&record(60_000), 5, "boot-b", 100), 60_000);
        // Never negative.
        assert_eq!(restore_remaining(&record(60_000), 5, "boot-b", 9_999_999_999), 0);
    }

    #[test]
    fn unlocked_record_restores_nothing() {
        let mut r = record(60_000);
        r.locked = false;
        assert_eq!(restore_remaining(&r, 1, "boot-a", 1), 0);
    }

    #[test]
    fn start_rules() {
        let _guard = crate::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let m = LockManager::empty();
        std::env::set_var("MINDGATE_STATE_DIR", std::env::temp_dir().join("mg-lock-test"));
        std::env::set_var("MINDGATE_V2_LOCK", std::env::temp_dir().join("mg-lock-test/lock.json"));
        std::env::set_var("MINDGATE_LOG", std::env::temp_dir().join("mg-lock-test/events.log"));
        std::env::set_var("MINDGATE_NO_CHATTR", "1");
        assert!(m.start(0).is_err());
        assert!(m.start(MAX_LOCK_MS + 1).is_err());
        // First lock must be the trial.
        assert!(m.start(TRIAL_LOCK_MS + 1).unwrap_err().contains("trial"));
        assert!(m.start(TRIAL_LOCK_MS).is_ok());
        assert!(m.is_active());
        // Cannot replace a running lock.
        assert!(m.start(1000).unwrap_err().contains("already running"));
        assert!(m.state().trial_used);
    }
}
