use crate::browsers;
use crate::config::Config;
use crate::dns;
use crate::firewall;
use crate::paths::Paths;
use crate::state::State;
use crate::sudo_window;
use crate::systemd::{DNSMASQ_SERVICE_NAME, ENFORCE_TIMER_NAME};
use crate::ui::{self, UserError};
use anyhow::{Context, Result};
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

/// Clean uninstall (outside a window ONLY — PRD Feature 5).
/// Removes all Gauntlet config, state, dnsmasq unit/config, nftables table,
/// systemd-resolved drop-in, browser policies, timer/service, sudo backup,
/// and runs `apt-get purge -y gauntlet` when installed via `.deb`.
pub fn run_uninstall(paths: &Paths) -> Result<()> {
    // Refuse cleanly during an active window (even when invoked without sudo).
    if let Some(state) = State::load(paths).ok().flatten() {
        if state.in_window {
            let until = match &state.next_transition_label {
                Some(t) => format!(" (until {t})"),
                None => String::new(),
            };
            return Err(UserError::new(
                format!("Cannot uninstall Gauntlet: a window is active{until}."),
                "Gauntlet cannot be uninstalled while a blocking window is active.",
                "Wait until the window ends, then run `sudo gauntlet uninstall`.",
            )
            .into());
        }
    }

    if !paths.can_write_privileged() {
        return Err(UserError::new(
            "Cannot uninstall Gauntlet without root privileges.",
            "Uninstalling removes root-owned units, configuration, and browser policies.",
            "Run `sudo gauntlet uninstall`.",
        )
        .into());
    }

    // 1. Ensure firewall, DNS, and sudo state are fully restored.
    let _ = firewall::apply_window_end(paths)?;
    let _ = dns::apply_window_end(paths)?;
    if let Ok(Some(cfg)) = Config::load(paths) {
        let _ = sudo_window::apply_window_end(paths, &cfg.target_user);
    } else if let Ok(Some(state)) = State::load(paths) {
        let _ = sudo_window::apply_window_end(paths, &state.target_user);
    }

    // 2. Remove browser DoH-off policies (and empty Gauntlet-created policy dirs).
    let removed_policies = browsers::remove_policies(paths)?;

    // 3. Stop, disable, and remove systemd units.
    if !paths.skip_systemctl {
        for args in [
            &["disable", "--now", ENFORCE_TIMER_NAME][..],
            &["stop", "gauntlet-enforce.service"][..],
            &["stop", DNSMASQ_SERVICE_NAME][..],
        ] {
            let _ = Command::new("systemctl")
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }

    for unit in [
        paths.enforce_timer_file(),
        paths.enforce_service_file(),
        paths.dnsmasq_service_file(),
    ] {
        if unit.exists() {
            fs::remove_file(&unit)
                .with_context(|| format!("failed to remove {}", unit.display()))?;
        }
    }

    // Remove empty /etc/systemd/resolved.conf.d if we left it empty.
    let _ = fs::remove_dir(&paths.resolved_conf_d);

    if !paths.skip_systemctl {
        let _ = Command::new("systemctl")
            .args(["daemon-reload"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    // 4. Remove /etc/gauntlet and /var/lib/gauntlet completely.
    remove_dir_if_exists(&paths.config_dir)?;
    remove_dir_if_exists(&paths.state_dir)?;

    println!("{} Removed Gauntlet configuration, state, units, and policies.", ui::green("OK"));
    if !removed_policies.is_empty() {
        println!("  - Removed {} browser policy file(s)", removed_policies.len());
    }

    // 5. If installed as a Debian package on a live system, run `apt-get purge -y gauntlet`.
    if !paths.sandboxed && is_deb_installed() {
        println!("Running `apt-get purge -y gauntlet`...");
        let status = Command::new("apt-get")
            .args(["purge", "-y", "gauntlet"])
            .env("DEBIAN_FRONTEND", "noninteractive")
            .stdin(Stdio::null())
            .status()
            .context("failed to run `apt-get purge -y gauntlet`")?;
        if !status.success() {
            return Err(UserError::new(
                "Package purge failed.",
                format!("`apt-get purge -y gauntlet` exited with {status}."),
                "Run `sudo apt-get purge -y gauntlet` manually to finish removing the package.",
            )
            .into());
        }
        println!("{} Gauntlet package purged cleanly.", ui::green("OK"));
    }

    Ok(())
}

fn remove_dir_if_exists(dir: &Path) -> Result<()> {
    if dir.exists() {
        fs::remove_dir_all(dir).with_context(|| format!("failed to remove {}", dir.display()))?;
    }
    Ok(())
}

fn is_deb_installed() -> bool {
    Command::new("dpkg-query")
        .args(["-W", "-f=${Status}", "gauntlet"])
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|o| {
            o.status.success()
                && String::from_utf8_lossy(&o.stdout).contains("install ok installed")
        })
}
