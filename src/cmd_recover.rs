use crate::config::Config;
use crate::dns;
use crate::firewall;
use crate::paths::Paths;
use crate::state::State;
use crate::sudo_window;
use crate::ui::{self, UserError};
use anyhow::Result;

/// Break-glass recovery command (invoked from a root shell / GRUB recovery mode).
/// Reverts sudo-window changes cleanly and prints every exact action taken.
pub fn run_recover(paths: &Paths, user_override: Option<&str>) -> Result<()> {
    if !paths.can_write_privileged() {
        return Err(UserError::new(
            "Cannot run `gauntlet recover` without root privileges.",
            "Recovery restores system group membership and removes root-owned sudoers rules.",
            "Boot into GRUB recovery mode (root shell) and run `gauntlet recover`.",
        )
        .into());
    }

    let target_user = resolve_recovery_user(paths, user_override)?;
    let report = sudo_window::apply_window_end(paths, &target_user)?;
    let fw_removed = firewall::apply_window_end(paths)?;
    let dns_report = dns::apply_window_end(paths)?;

    #[cfg(feature = "dev-escape")]
    {
        let marker = paths.dev_escape_file();
        if marker.exists() {
            let _ = std::fs::remove_file(&marker);
        }
    }

    // Also clear any active trial window in config.toml so recovery doesn't re-lock on next tick.
    if let Ok(Some(mut cfg)) = Config::load(paths) {
        if cfg.trial_until_unix.is_some() {
            cfg.trial_until_unix = None;
            cfg.trial_domain = None;
            cfg.trial_completed = true;
            let _ = cfg.save(paths);
        }
    }

    let mut state_updated = false;
    if let Some(mut state) = State::load(paths).ok().flatten() {
        state.in_window = false;
        state.dns_active = false;
        state.dns_status = "off — restored via `gauntlet recover`".to_string();
        state.dns_down_since_unix = None;
        state.dns_fail_open = false;
        state.firewall_active = false;
        state.firewall_status = "off — restored via `gauntlet recover`".to_string();
        state.sudo_window_active = false;
        state.sudo_window_status = "off — restored via `gauntlet recover`".to_string();
        state.last_transition_unix = Some(paths.now().timestamp());
        state.last_transition_kind = Some("recovered".to_string());
        state.save(paths)?;
        state_updated = true;
    }

    println!("{} Recovery complete for user `{target_user}`.", ui::green("OK"));
    if report.used_last_good_backup {
        println!("  - Backup source: last-known-good backup (primary backup was unreadable/corrupt)");
    } else {
        println!("  - Backup source: verified primary backup");
    }

    if !report.restored_groups.is_empty() {
        println!(
            "  - Restored group membership: {}",
            report.restored_groups.join(", ")
        );
    } else {
        println!("  - Group membership: already present (no change needed)");
    }

    if report.removed_sudoers_file {
        println!(
            "  - Removed sudoers whitelist: {}",
            paths.gauntlet_sudoers_file().display()
        );
    } else {
        println!(
            "  - Sudoers whitelist: already absent ({})",
            paths.gauntlet_sudoers_file().display()
        );
    }

    if fw_removed {
        println!("  - Removed firewall table: table inet gauntlet");
    }
    if dns_report.removed_resolved_dropin {
        println!(
            "  - Removed systemd-resolved drop-in: {}",
            paths.resolved_dropin_file().display()
        );
    }
    if dns_report.restored_resolv_conf {
        println!("  - Restored DNS config: {}", paths.resolv_conf.display());
    }
    if dns_report.stopped_dnsmasq {
        println!("  - Stopped service: gauntlet-dnsmasq.service");
    }

    if state_updated {
        println!("  - Updated state file: {}", paths.state_file().display());
    }

    if report.verified {
        println!("  - Verification: {}", ui::green("sudo access verified"));
    } else {
        println!(
            "  - Verification: {}",
            ui::yellow("could not fully verify (no valid backup found; run `usermod -aG sudo <user>` if needed)")
        );
    }

    Ok(())
}

fn resolve_recovery_user(paths: &Paths, user_override: Option<&str>) -> Result<String> {
    if let Some(u) = user_override {
        let trimmed = u.trim();
        if !sudo_window::is_valid_unix_username(trimmed) {
            return Err(UserError::new(
                format!("Invalid username `{trimmed}`."),
                "Recovery requires a valid Linux username.",
                "Run `gauntlet recover --user <username>`.",
            )
            .into());
        }
        return Ok(trimmed.to_string());
    }

    if let Ok(Some(cfg)) = Config::load(paths) {
        return Ok(cfg.target_user);
    }

    if let Ok(Some(state)) = State::load(paths) {
        if sudo_window::is_valid_unix_username(&state.target_user) {
            return Ok(state.target_user);
        }
    }

    Err(UserError::new(
        "Cannot determine target user for recovery.",
        "Neither config.toml nor state.json could be read.",
        "Pass the username explicitly: `gauntlet recover --user <username>`.",
    )
    .into())
}
