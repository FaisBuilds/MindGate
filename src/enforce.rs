use crate::browsers;
use crate::config::Config;
use crate::dns::{self, DnsApplyOutcome};
use crate::firewall::{self, FirewallApplyOutcome};
use crate::paths::Paths;
use crate::schedule::{evaluate_schedule, Weekday};
use crate::state::{State, STATE_SCHEMA_VERSION};
use crate::sudo_window::{self, WindowStartOutcome};
use crate::ui::UserError;
use anyhow::Result;
use chrono::{Datelike, Local, TimeZone, Timelike};

/// Gap between enforcement ticks (in seconds) that indicates a suspend/resume,
/// reboot, or stopped timer rather than a normal 60-second timer tick.
pub const GAP_THRESHOLD_SECS: i64 = 90;

/// Resolver downtime threshold (seconds) before failing open to normal DNS.
pub const RESOLVER_FAIL_OPEN_SECS: i64 = 60;

/// Single entry point for `gauntlet enforce` (invoked by `gauntlet-enforce.service`).
pub fn run(paths: &Paths) -> Result<State> {
    if !paths.can_write_privileged() {
        return Err(UserError::new(
            "Cannot run enforcement without root privileges.",
            "Writing enforcement state requires root access.",
            "Run `sudo gauntlet enforce` or let `gauntlet-enforce.timer` run it.",
        )
        .into());
    }

    let Some(mut cfg) = Config::load(paths)? else {
        return Err(UserError::new(
            "Cannot run enforcement: Gauntlet is not initialized.",
            format!(
                "Configuration file {} was not found.",
                paths.config_file().display()
            ),
            "Run `sudo gauntlet init` first.",
        )
        .into());
    };

    let now = paths.now();
    let now_unix = now.timestamp();
    let prev = State::load(paths).ok().flatten();

    // Evaluate 5-minute trial window; auto-clear when it expires so trial never repeats.
    let mut trial_active = false;
    let mut trial_end_unix: Option<i64> = None;
    if let Some(until) = cfg.trial_until_unix {
        if now_unix < until {
            trial_active = true;
            trial_end_unix = Some(until);
        } else {
            cfg.trial_until_unix = None;
            cfg.trial_domain = None;
            cfg.trial_completed = true;
            cfg.save(paths)?;
        }
    }

    let eval = evaluate_schedule(&cfg.schedule, now);
    let schedule_or_trial_in_window = eval.in_window || trial_active;

    #[cfg(feature = "dev-escape")]
    let (in_window, dev_escaped) = apply_dev_escape(paths, schedule_or_trial_in_window)?;
    #[cfg(not(feature = "dev-escape"))]
    let (in_window, dev_escaped) = (schedule_or_trial_in_window, false);

    let mut active_windows = if in_window {
        eval.active_windows.clone()
    } else {
        Vec::new()
    };
    if in_window && trial_active {
        active_windows.push("5-minute trial".to_string());
    }

    // Effective blocked domains include the dummy trial domain only during the trial.
    let mut effective_domains = cfg.domains.clone();
    if in_window && trial_active {
        if let Some(ref td) = cfg.trial_domain {
            if !effective_domains.contains(td) {
                effective_domains.push(td.clone());
            }
        }
    }

    // Reconcile DNS blocking + nftables lockdown idempotently (active only during windows),
    // with 60-second fail-open safety net so a dead local resolver never breaks the internet.
    let (
        dns_active,
        dns_status,
        dns_down_since_unix,
        dns_fail_open,
        firewall_active,
        firewall_status,
    ) = if in_window {
        let apply_result = dns::apply_window_start(paths, &effective_domains)?;
        let resolver_ok = matches!(apply_result, DnsApplyOutcome::Active { .. })
            && dns::probe_local_resolver(paths);

        if resolver_ok {
            let blocked_domains = match apply_result {
                DnsApplyOutcome::Active { blocked_domains } => blocked_domains,
                DnsApplyOutcome::Unavailable(_) => cfg.domains.len(),
            };
            let (fw_active, fw_status) = match firewall::apply_window_start(paths)? {
                FirewallApplyOutcome::Active => (
                    true,
                    "on (table inet gauntlet: port 53 redirect, port 853 drop)".to_string(),
                ),
                FirewallApplyOutcome::Unavailable(reason) => {
                    eprintln!("WARN: firewall lockdown {reason}");
                    (false, reason)
                }
            };
            (
                true,
                format!("on (gauntlet-dnsmasq active, {blocked_domains} domain(s) + DoH blocked)"),
                None,
                false,
                fw_active,
                fw_status,
            )
        } else {
            let reason = match apply_result {
                DnsApplyOutcome::Unavailable(r) => r,
                DnsApplyOutcome::Active { .. } => {
                    "local resolver on 127.0.0.1:53 did not answer health probe".to_string()
                }
            };
            let down_since = prev
                .as_ref()
                .and_then(|p| p.dns_down_since_unix)
                .unwrap_or(now_unix);
            let down_secs = (now_unix - down_since).max(0);

            if down_secs >= RESOLVER_FAIL_OPEN_SECS {
                let _ = firewall::apply_window_end(paths);
                let _ = dns::apply_window_end(paths);
                eprintln!(
                    "ERROR [GAUNTLET FAIL-OPEN]: local DNS resolver down for {down_secs}s ({reason}). Restored normal DNS and removed firewall lockdown so internet remains usable."
                );
                (
                    false,
                    format!("FAIL-OPEN — resolver down {down_secs}s; normal DNS restored"),
                    Some(down_since),
                    true,
                    false,
                    "off — fail-open (resolver down)".to_string(),
                )
            } else {
                eprintln!(
                    "WARN [GAUNTLET DNS]: local DNS resolver unavailable ({reason}); will fail open if still down after {RESOLVER_FAIL_OPEN_SECS}s."
                );
                let _ = firewall::apply_window_end(paths);
                (
                    false,
                    format!("degraded — {reason}"),
                    Some(down_since),
                    false,
                    false,
                    "off — waiting for local resolver".to_string(),
                )
            }
        }
    } else {
        // Outside window: remove firewall table first, then restore normal DNS.
        let _ = firewall::apply_window_end(paths)?;
        let _ = dns::apply_window_end(paths)?;
        let d_status = if dns::is_dnsmasq_installed(paths) {
            "standby (outside window)".to_string()
        } else {
            format!(
                "off — {} not found (install `dnsmasq-base`)",
                paths.dnsmasq_bin.display()
            )
        };
        let fw_status = if firewall::is_nft_installed(paths) {
            "standby (outside window)".to_string()
        } else {
            format!(
                "off — {} not found (install `nftables`)",
                paths.nft_bin.display()
            )
        };
        (false, d_status, None, false, false, fw_status)
    };

    // Reconcile the sudo window idempotently on every tick (handles normal transitions,
    // mid-transition crashes, reboots mid-window, and suspend/resume).
    let (sudo_window_active, sudo_window_status, ended_root_shells) = if in_window {
        if !cfg.sudo_window_supported {
            let reason = cfg
                .sudo_window_disabled_reason
                .as_deref()
                .unwrap_or("unsupported sudo configuration");
            (false, format!("off — {reason}"), 0)
        } else {
            match sudo_window::apply_window_start(paths, &cfg.target_user)? {
                WindowStartOutcome::Locked { ended_root_shells } => (
                    true,
                    "on (active — whitelist: gauntlet add)".to_string(),
                    ended_root_shells,
                ),
                WindowStartOutcome::SkippedFailOpen(reason) => {
                    eprintln!("WARN: {reason}");
                    (false, reason, 0)
                }
            }
        }
    } else {
        // Outside window: always ensure sudo is restored if any lock artifacts remain.
        let _ = sudo_window::apply_window_end(paths, &cfg.target_user)?;
        let status = if cfg.sudo_window_supported {
            "on (standby — outside window)".to_string()
        } else {
            let reason = cfg
                .sudo_window_disabled_reason
                .as_deref()
                .unwrap_or("unsupported sudo configuration");
            format!("off — {reason}")
        };
        (false, status, 0)
    };

    let reconciled_gap_seconds = prev.as_ref().and_then(|p| {
        let gap = now_unix - p.last_tick_unix;
        if gap > GAP_THRESHOLD_SECS {
            Some(gap)
        } else {
            None
        }
    });

    let (last_transition_unix, last_transition_kind) = if dev_escaped {
        (Some(now_unix), Some("dev_escape".to_string()))
    } else {
        match &prev {
            Some(p) if p.in_window != in_window => {
                let kind = if reconciled_gap_seconds.is_some() {
                    if in_window {
                        "entered_window_after_gap"
                    } else {
                        "exited_window_after_gap"
                    }
                } else if in_window {
                    "entered_window"
                } else {
                    "exited_window"
                };
                (Some(now_unix), Some(kind.to_string()))
            }
            Some(p) => (p.last_transition_unix, p.last_transition_kind.clone()),
            None => (
                Some(now_unix),
                Some(if in_window {
                    "initialized_inside_window".to_string()
                } else {
                    "initialized_outside_window".to_string()
                }),
            ),
        }
    };

    let (next_transition_unix, next_transition_label, next_transition_into_window) =
        if in_window && trial_active && !eval.in_window {
            if let Some(until) = trial_end_unix {
                let label = Local
                    .timestamp_opt(until, 0)
                    .single()
                    .map(|dt| {
                        let wd = Weekday::from_chrono(dt.weekday()).title();
                        format!("{wd} {:02}:{:02}", dt.hour(), dt.minute())
                    })
                    .unwrap_or_else(|| "trial end".to_string());
                (Some(until), Some(label), Some(false))
            } else {
                (None, None, None)
            }
        } else {
            match eval.next_transition {
                Some(nt) => (Some(nt.at.timestamp()), Some(nt.label()), Some(nt.into_window)),
                None => (None, None, None),
            }
        };

    let tick_count = prev.as_ref().map_or(1, |p| p.tick_count.saturating_add(1));
    let root_equiv_groups = sudo_window::current_root_equiv_groups(paths, &cfg.target_user);
    let browser_cov = browsers::inspect_coverage(paths);

    let state = State {
        schema_version: STATE_SCHEMA_VERSION,
        initialized: true,
        target_user: cfg.target_user.clone(),
        in_window,
        active_windows,
        schedule: cfg.schedule.iter().map(|w| w.canonical_string()).collect(),
        next_transition_unix,
        next_transition_label,
        next_transition_into_window,
        rules_count: cfg.domains.len(),
        domains: cfg.domains.clone(),
        dns_active,
        dns_status,
        dns_down_since_unix,
        dns_fail_open,
        firewall_active,
        firewall_status,
        sudo_window_enabled: cfg.sudo_window_supported,
        sudo_window_active,
        sudo_window_status,
        root_equiv_groups,
        ended_root_shells,
        covered_browsers: browser_cov.covered,
        uncovered_browsers: browser_cov.uncovered,
        browser_restart_warnings: browser_cov.restart_warnings,
        last_tick_unix: now_unix,
        last_transition_unix,
        last_transition_kind,
        tick_count,
        reconciled_gap_seconds,
    };

    state.save(paths)?;
    Ok(state)
}

#[cfg(feature = "dev-escape")]
pub fn trigger_dev_escape(paths: &Paths) -> Result<()> {
    if !paths.can_write_privileged() {
        return Err(UserError::new(
            "Cannot run dev-escape without root privileges.",
            "Ending a window modifies enforcement state.",
            "Run `sudo gauntlet dev-escape` inside the test VM.",
        )
        .into());
    }
    let marker = paths.dev_escape_file();
    let payload = format!("{{\"escaped_at\":{}}}\n", paths.now().timestamp());
    crate::fsutil::atomic_write(&marker, payload.as_bytes(), 0o600, 0o755)?;
    let _ = run(paths)?;
    println!("Dev escape active: current window ended and sudo restored until schedule exits.");
    Ok(())
}

#[cfg(feature = "dev-escape")]
fn apply_dev_escape(paths: &Paths, schedule_in_window: bool) -> Result<(bool, bool)> {
    let marker = paths.dev_escape_file();
    if !marker.exists() {
        return Ok((schedule_in_window, false));
    }
    if !schedule_in_window {
        let _ = std::fs::remove_file(&marker);
        return Ok((false, false));
    }
    Ok((false, true))
}
