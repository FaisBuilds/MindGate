//! Small filesystem helpers: atomic writes and the `chattr +i` speed bump.

use anyhow::Result;
use std::path::Path;
use std::process::{Command, Stdio};

/// Set or clear the immutable flag. Best effort: on filesystems that do not
/// support it (tmpfs, overlayfs, tests) this silently does nothing.
pub fn set_immutable(path: &Path, immutable: bool) {
    if !path.exists() || std::env::var_os("MINDGATE_NO_CHATTR").is_some() {
        return;
    }
    let _ = Command::new("chattr")
        .arg(if immutable { "+i" } else { "-i" })
        .arg(path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Atomically write `bytes` to `path`, clearing the immutable flag first and
/// restoring it afterwards when `protect` is true.
pub fn write_protected(path: &Path, bytes: &[u8], protect: bool) -> Result<()> {
    set_immutable(path, false);
    mindgate_common::write_root_state(path.to_path_buf(), bytes)?;
    if protect {
        set_immutable(path, true);
    }
    Ok(())
}

/// Remove a file, clearing the immutable flag first.
pub fn remove_protected(path: &Path) -> Result<()> {
    if path.exists() {
        set_immutable(path, false);
        std::fs::remove_file(path)?;
    }
    Ok(())
}
