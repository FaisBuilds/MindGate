use crate::browsers;
use crate::config::Config;
use crate::dns;
use crate::enforce;
use crate::firewall;
use crate::paths::Paths;
use crate::sudo_window;
use crate::systemd;
use crate::ui::{self, UserError};
use anyhow::Result;
use std::env;

pub const TRIAL_DURATION_SECS: i64 = 5 * 60;
pub const TRIAL_DUMMY_DOMAIN: &str = "gauntlet-trial.example.com";

pub fn run_init(paths: &Paths, user_override: Option<&str>, no_trial: bool) -> Result<()> {
    if !systemd::is_systemd_running(paths) {
        return Err(UserError::new(
            "Cannot initialize Gauntlet: systemd is not running.",
            "Gauntlet relies on a systemd timer and oneshot service to reconcile schedule windows.",
            "Run Gauntlet on an Ubuntu desktop booted with systemd.",
        )
        .into());
    }

    if !paths.can_write_privileged() {
        return Err(UserError::new(
            "Cannot initialize Gauntlet without root privileges.",
            "Initialization writes root-owned configuration and enables the systemd timer.",
            "Run `sudo gauntlet init`.",
        )
        .into());
    }

    let target_user = resolve_target_user(user_override)?;

    println!("{}\n", ui::BANNER);

    let mut preflight = sudo_window::run_preflight(paths, &target_user)?;
    if !dns::is_dnsmasq_installed(paths) {
        preflight.warnings.push(format!(
            "DNS blocker binary {} not found. Install `dnsmasq-base` (`sudo apt install dnsmasq-base`).",
            paths.dnsmasq_bin.display()
        ));
    }
    if !firewall::is_nft_installed(paths) {
        preflight.warnings.push(format!(
            "Firewall binary {} not found. Install `nftables` (`sudo apt install nftables`).",
            paths.nft_bin.display()
        ));
    }

    // Install persistent browser DoH-off policies at init (PRD Feature 4).
    let browser_cov = browsers::install_policies(paths)?;
    for warn in &browser_cov.restart_warnings {
        preflight.warnings.push(warn.clone());
    }

    let mut config = match Config::load(paths)? {
        Some(mut existing) => {
            if user_override.is_some() {
                existing.target_user = target_user.clone();
            }
            existing
        }
        None => Config::new(target_user.clone()),
    };

    if preflight.sudo_window_supported {
        if !preflight.admin_groups.is_empty() {
            sudo_window::write_verified_backup(
                paths,
                &config.target_user,
                preflight.admin_groups.clone(),
                paths.now().timestamp(),
            )?;
        }
        config.sudo_window_supported = true;
        config.sudo_window_disabled_reason = None;
    } else {
        config.sudo_window_supported = false;
        config.sudo_window_disabled_reason = preflight.unsupported_reason.clone();
    }

    // Start a 5-minute trial window on first init (unless --no-trial) using the
    // real mechanism and a dummy domain so the user observes both DNS blocking
    // and the sudo denial, then watches everything unlock automatically.
    let started_trial = if !no_trial && !config.trial_completed && config.trial_until_unix.is_none()
    {
        let trial_end = paths.now().timestamp() + TRIAL_DURATION_SECS;
        config.trial_until_unix = Some(trial_end);
        config.trial_domain = Some(TRIAL_DUMMY_DOMAIN.to_string());
        true
    } else {
        if no_trial {
            config.trial_completed = true;
        }
        false
    };

    config.save(paths)?;
    // Install systemd units first (so `gauntlet-dnsmasq.service` exists when
    // `enforce::run` starts the trial), run initial enforcement synchronously,
    // and then enable the one-minute timer.
    systemd::install_unit_files(paths)?;
    let state = enforce::run(paths)?;
    systemd::enable_timer(paths)?;

    println!(
        "{} Gauntlet initialized for user `{}`.",
        ui::green("OK"),
        config.target_user
    );
    println!("Config:      {}", paths.config_file().display());
    println!("State:       {}", paths.state_file().display());
    println!("Timer:       {} (1m interval)", systemd::ENFORCE_TIMER_NAME);
    println!("DNS:         {}", state.dns_status);
    println!("Firewall:    {}", state.firewall_status);
    println!("Sudo window: {}", state.sudo_window_status);
    println!(
        "Window:      {}",
        if state.in_window {
            "inside window"
        } else {
            "outside window"
        }
    );

    if !preflight.warnings.is_empty() {
        println!();
        for warning in &preflight.warnings {
            println!("{} {warning}", ui::yellow("WARN"));
        }
    }

    if started_trial {
        println!();
        println!("5-minute trial window started (blocks `{TRIAL_DUMMY_DOMAIN}`):");
        println!("  - Observe DNS block:   curl https://{TRIAL_DUMMY_DOMAIN}");
        println!("  - Observe sudo denial: sudo apt remove gauntlet");
        println!("  - Check status:        gauntlet status");
        println!("The trial ends automatically in 5 minutes and restores normal sudo & DNS.");
    } else {
        println!();
        println!("Next: add domains with `sudo gauntlet add reddit.com` and set a schedule with `sudo gauntlet schedule set mon-fri 09:00-17:00`.");
        println!("Check status anytime (no sudo) with `gauntlet status`.");
    }
    println!();
    println!("{}", ui::RECOVERY_NOTICE);

    Ok(())
}

fn resolve_target_user(user_override: Option<&str>) -> Result<String> {
    let candidate = if let Some(u) = user_override {
        u.trim().to_string()
    } else if let Ok(sudo_user) = env::var("SUDO_USER") {
        sudo_user.trim().to_string()
    } else if let Ok(user) = env::var("USER") {
        user.trim().to_string()
    } else {
        String::new()
    };

    if candidate.is_empty() || !sudo_window::is_valid_unix_username(&candidate) {
        return Err(UserError::new(
            format!("Invalid target username `{candidate}`."),
            "Gauntlet needs a valid Linux desktop username to associate with the schedule.",
            "Run `sudo gauntlet init` from your desktop account or pass `--user <username>`.",
        )
        .into());
    }

    Ok(candidate)
}
