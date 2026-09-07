use anyhow::{Context, Result};
use mindgate_common::{
    lock_duration_is_valid, LockState, MIN_LOCK_DURATION_MESSAGE, MIN_LOCK_DURATION_MS,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const DEFAULT_STATE_FILE: &str = "/var/lib/mindgate/lock.json";

pub(crate) fn state_path() -> PathBuf {
    std::env::var_os("MINDGATE_LOCK_STATE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_STATE_FILE))
}

pub(crate) fn load(path: &Path) -> Result<Option<LockState>> {
    if !path.exists() {
        return Ok(None);
    }

    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    let state: LockState = serde_json::from_slice(&bytes)
        .with_context(|| format!("failed to parse {}", path.display()))?;

    let current_time = now_ms();
    if !state.locked || state.unlock_at.is_some_and(|at| at <= current_time) {
        fs::remove_file(path).with_context(|| format!("failed to remove {}", path.display()))?;
        return Ok(None);
    }

    if !lock_duration_is_valid(state.unlock_at, current_time) {
        anyhow::bail!("{MIN_LOCK_DURATION_MESSAGE}");
    }

    Ok(Some(state))
}

pub(crate) fn save(path: &Path, state: Option<&LockState>) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).with_context(|| format!("failed to create {}", parent.display()))?;

    match state {
        Some(state) if state.locked => {
            if !lock_duration_is_valid(state.unlock_at, now_ms()) {
                anyhow::bail!("{MIN_LOCK_DURATION_MESSAGE}");
            }
            let bytes = serde_json::to_vec_pretty(state).context("failed to encode lock state")?;
            let temp = path.with_extension("json.tmp");
            fs::write(&temp, bytes)
                .with_context(|| format!("failed to write {}", temp.display()))?;
            fs::set_permissions(&temp, fs::Permissions::from_mode(0o600))
                .with_context(|| format!("failed to protect {}", temp.display()))?;
            fs::rename(&temp, path)
                .with_context(|| format!("failed to replace {}", path.display()))?;
        }
        _ => {
            if path.exists() {
                fs::remove_file(path)
                    .with_context(|| format!("failed to remove {}", path.display()))?;
            }
        }
    }

    Ok(())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock is before Unix epoch")
        .as_millis() as u64
}

use std::os::unix::fs::PermissionsExt;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path() -> PathBuf {
        std::env::temp_dir().join(format!(
            "mindgate-lease-test-{}-{}.json",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn save_and_load_round_trip() {
        let path = temp_path();
        let state = LockState {
            locked: true,
            unlock_at: Some(now_ms() + MIN_LOCK_DURATION_MS + 1_000),
        };

        save(&path, Some(&state)).unwrap();
        assert_eq!(load(&path).unwrap(), Some(state));
        save(&path, None).unwrap();
        assert_eq!(load(&path).unwrap(), None);
    }

    #[test]
    fn expired_lease_is_removed_on_load() {
        let path = temp_path();
        let state = LockState {
            locked: true,
            unlock_at: Some(1),
        };

        fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(load(&path).unwrap(), None);
        assert!(!path.exists());
    }

    #[test]
    fn short_new_lease_is_rejected() {
        let path = temp_path();
        let state = LockState {
            locked: true,
            unlock_at: Some(now_ms() + MIN_LOCK_DURATION_MS - 1),
        };

        let error = save(&path, Some(&state)).unwrap_err().to_string();
        assert_eq!(error, MIN_LOCK_DURATION_MESSAGE);
        assert!(!path.exists());
    }
}
