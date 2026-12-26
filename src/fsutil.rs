use anyhow::{Context, Result};
use std::fs::{self, File, Permissions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// Atomically write `bytes` to `path` via temp file + fsync + chmod + rename.
/// Creates the parent directory with `dir_mode` if it does not exist.
pub fn atomic_write(path: &Path, bytes: &[u8], file_mode: u32, dir_mode: u32) -> Result<()> {
    let parent = path
        .parent()
        .context("target path has no parent directory")?;
    if !parent.exists() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
        fs::set_permissions(parent, Permissions::from_mode(dir_mode))
            .with_context(|| format!("failed to set permissions on {}", parent.display()))?;
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("target path has invalid filename")?;
    let tmp_name = format!(".{file_name}.tmp.{}", std::process::id());
    let tmp_path = parent.join(tmp_name);

    {
        let mut file = File::create(&tmp_path)
            .with_context(|| format!("failed to create temp file {}", tmp_path.display()))?;
        file.set_permissions(Permissions::from_mode(file_mode))
            .with_context(|| format!("failed to set permissions on {}", tmp_path.display()))?;
        file.write_all(bytes)
            .with_context(|| format!("failed to write {}", tmp_path.display()))?;
        file.sync_all()
            .with_context(|| format!("failed to sync {}", tmp_path.display()))?;
    }

    fs::rename(&tmp_path, path).with_context(|| {
        let _ = fs::remove_file(&tmp_path);
        format!(
            "failed to rename {} to {}",
            tmp_path.display(),
            path.display()
        )
    })?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    use tempfile::tempdir;

    #[test]
    fn atomic_write_creates_dirs_and_sets_modes() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("restricted/config.toml");
        atomic_write(&target, b"hello = 1\n", 0o600, 0o700).unwrap();

        assert_eq!(fs::read_to_string(&target).unwrap(), "hello = 1\n");
        let file_mode = fs::metadata(&target).unwrap().mode() & 0o777;
        let dir_mode = fs::metadata(target.parent().unwrap()).unwrap().mode() & 0o777;
        assert_eq!(file_mode, 0o600);
        assert_eq!(dir_mode, 0o700);
    }
}
