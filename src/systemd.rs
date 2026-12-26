use crate::fsutil;
use crate::paths::Paths;
use anyhow::{bail, Context, Result};
use std::process::{Command, Stdio};

pub const ENFORCE_TIMER_NAME: &str = "gauntlet-enforce.timer";
pub const DNSMASQ_SERVICE_NAME: &str = "gauntlet-dnsmasq.service";

pub const ENFORCE_SERVICE_UNIT: &str =
    include_str!("../packaging/systemd/gauntlet-enforce.service");

pub const ENFORCE_TIMER_UNIT: &str =
    include_str!("../packaging/systemd/gauntlet-enforce.timer");

pub const DNSMASQ_SERVICE_UNIT: &str =
    include_str!("../packaging/systemd/gauntlet-dnsmasq.service");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerStatus {
    Active,
    Inactive,
    Failed,
    NotInstalled,
    Unknown,
}

pub fn is_systemd_running(paths: &Paths) -> bool {
    paths.systemd_run_dir.is_dir()
}

pub fn install_unit_files(paths: &Paths) -> Result<()> {
    fsutil::atomic_write(
        &paths.enforce_service_file(),
        ENFORCE_SERVICE_UNIT.as_bytes(),
        0o644,
        0o755,
    )?;
    fsutil::atomic_write(
        &paths.enforce_timer_file(),
        ENFORCE_TIMER_UNIT.as_bytes(),
        0o644,
        0o755,
    )?;
    fsutil::atomic_write(
        &paths.dnsmasq_service_file(),
        DNSMASQ_SERVICE_UNIT.as_bytes(),
        0o644,
        0o755,
    )?;

    if !paths.skip_systemctl {
        run_systemctl(&["daemon-reload"])?;
    }
    Ok(())
}

pub fn enable_timer(paths: &Paths) -> Result<()> {
    if paths.skip_systemctl {
        return Ok(());
    }
    run_systemctl(&["enable", "--now", ENFORCE_TIMER_NAME])?;
    Ok(())
}

pub fn timer_status(paths: &Paths) -> TimerStatus {
    if !paths.enforce_timer_file().exists()
        && !std::path::Path::new("/usr/lib/systemd/system")
            .join(ENFORCE_TIMER_NAME)
            .exists()
    {
        return TimerStatus::NotInstalled;
    }

    if paths.skip_systemctl {
        return TimerStatus::Active;
    }

    let output = Command::new("systemctl")
        .args(["is-active", ENFORCE_TIMER_NAME])
        .stdin(Stdio::null())
        .output();

    let Ok(output) = output else {
        return TimerStatus::Unknown;
    };
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    match text.as_str() {
        "active" | "activating" => TimerStatus::Active,
        "inactive" | "deactivating" => TimerStatus::Inactive,
        "failed" => TimerStatus::Failed,
        _ if output.status.success() => TimerStatus::Active,
        _ => TimerStatus::Inactive,
    }
}

fn run_systemctl(args: &[&str]) -> Result<()> {
    let output = Command::new("systemctl")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("failed to run systemctl {}", args.join(" ")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "systemctl {} exited with {}: {}",
            args.join(" "),
            output.status,
            stderr.trim()
        );
    }
    Ok(())
}
