use crate::enforce::GAP_THRESHOLD_SECS;
use crate::paths::Paths;
use crate::schedule::format_relative_duration;
use crate::state::State;
use crate::systemd::{self, TimerStatus};
use crate::ui;
use anyhow::Result;

/// Reads world-readable `state.json` (no root required — SEC-6, SEC-8).
/// Prints a concise, single-screen block matching the PRD status shape.
pub fn run_status(paths: &Paths) -> Result<()> {
    let Some(state) = State::load(paths)? else {
        println!("Window:      not initialized");
        println!("Next:        none");
        println!("Rules:       0");
        println!("Sudo window: off — not initialized");
        println!("Browsers:    none covered yet");
        println!(
            "Health:      {} (run `sudo gauntlet init` to set up)",
            ui::yellow("not initialized")
        );
        return Ok(());
    };

    let now_unix = paths.now().timestamp();

    let window_line = if state.in_window {
        if state.active_windows.is_empty() {
            "inside window".to_string()
        } else {
            format!("inside window ({})", state.active_windows.join(", "))
        }
    } else {
        "outside window".to_string()
    };

    let next_line = match (
        state.next_transition_unix,
        &state.next_transition_label,
        state.next_transition_into_window,
    ) {
        (Some(ts), Some(label), Some(into)) => {
            let verb = if into { "starts" } else { "ends" };
            let delta = ts - now_unix;
            if delta >= 0 {
                format!("{verb} {label} (in {})", format_relative_duration(delta))
            } else {
                format!("{verb} {label} (reconciling on next tick)")
            }
        }
        _ => "none (no schedule set)".to_string(),
    };

    let browsers_line = if state.covered_browsers.is_empty() && state.uncovered_browsers.is_empty()
    {
        "none detected".to_string()
    } else {
        let covered = if state.covered_browsers.is_empty() {
            "none".to_string()
        } else {
            state.covered_browsers.join(", ")
        };
        let uncovered = if state.uncovered_browsers.is_empty() {
            "none".to_string()
        } else {
            state.uncovered_browsers.join(", ")
        };
        format!("covered: {covered}; not covered: {uncovered}")
    };

    let timer = systemd::timer_status(paths);
    let tick_age = (now_unix - state.last_tick_unix).max(0);
    let health_line = format_health(timer, tick_age, state.reconciled_gap_seconds);

    println!("Window:      {window_line}");
    println!("Next:        {next_line}");
    println!("Rules:       {}", state.rules_count);
    println!(
        "DNS:         {}",
        if state.dns_status.is_empty() {
            "standby"
        } else {
            &state.dns_status
        }
    );
    println!(
        "Firewall:    {}",
        if state.firewall_status.is_empty() {
            "standby"
        } else {
            &state.firewall_status
        }
    );
    println!("Sudo window: {}", state.sudo_window_status);
    if !state.root_equiv_groups.is_empty() {
        println!(
            "Warning:     {} (root-equivalent group(s): {})",
            ui::yellow("bypass risk"),
            state.root_equiv_groups.join(", ")
        );
    }
    for warn in &state.browser_restart_warnings {
        println!("Warning:     {} ({warn})", ui::yellow("browser restart needed"));
    }
    println!("Browsers:    {browsers_line}");
    println!("Health:      {health_line}");

    Ok(())
}

fn format_health(timer: TimerStatus, tick_age: i64, reconciled_gap: Option<i64>) -> String {
    let age_str = format_relative_duration(tick_age);
    match timer {
        TimerStatus::Active if tick_age <= GAP_THRESHOLD_SECS => {
            if let Some(gap) = reconciled_gap {
                format!(
                    "{} (timer active, last tick {age_str} ago; reconciled {} gap)",
                    ui::green("ok"),
                    format_relative_duration(gap)
                )
            } else {
                format!("{} (timer active, last tick {age_str} ago)", ui::green("ok"))
            }
        }
        TimerStatus::Active => {
            format!(
                "{} (timer active, last tick {age_str} ago — waiting for next tick)",
                ui::yellow("stale")
            )
        }
        TimerStatus::Inactive => {
            format!(
                "{} (timer stopped, last tick {age_str} ago — enforcement paused)",
                ui::yellow("warning")
            )
        }
        TimerStatus::Failed => {
            format!(
                "{} (timer failed, last tick {age_str} ago)",
                ui::red("error")
            )
        }
        TimerStatus::NotInstalled => {
            format!(
                "{} (timer not installed — run `sudo gauntlet init`)",
                ui::yellow("warning")
            )
        }
        TimerStatus::Unknown => {
            format!(
                "{} (timer status unknown, last tick {age_str} ago)",
                ui::yellow("warning")
            )
        }
    }
}
