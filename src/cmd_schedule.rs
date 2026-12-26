use crate::cli::ScheduleAction;
use crate::config::Config;
use crate::enforce;
use crate::paths::Paths;
use crate::schedule::ScheduleWindow;
use crate::state::State;
use crate::ui::{self, UserError};
use anyhow::Result;

pub fn run_schedule(paths: &Paths, action: ScheduleAction) -> Result<()> {
    match action {
        ScheduleAction::Show => run_schedule_show(paths),
        ScheduleAction::Set { days, time } => run_schedule_set(paths, &days, &time),
        ScheduleAction::Add { days, time } => run_schedule_add(paths, &days, &time),
    }
}

/// Reads world-readable `state.json` so `gauntlet schedule show` needs no root (SEC-8).
fn run_schedule_show(paths: &Paths) -> Result<()> {
    let Some(state) = State::load(paths)? else {
        println!("Gauntlet is not initialized yet.");
        println!("Run `sudo gauntlet init` to get started.");
        return Ok(());
    };

    if state.schedule.is_empty() {
        println!("No schedule set.");
        println!("Set one with `sudo gauntlet schedule set mon-fri 09:00-17:00`.");
        return Ok(());
    }

    println!("Schedule ({} window(s)):", state.schedule.len());
    for entry in &state.schedule {
        println!("  {entry}");
    }
    Ok(())
}

fn run_schedule_set(paths: &Paths, days: &str, time: &str) -> Result<()> {
    require_privileged(paths, "set the schedule")?;

    let mut cfg = load_initialized_config(paths)?;
    let window = ScheduleWindow::parse(days, time)?;

    if let Some(state) = State::load(paths).ok().flatten() {
        if state.in_window {
            let until = state
                .next_transition_label
                .as_deref()
                .unwrap_or("the window ends");
            return Err(UserError::new(
                format!("Cannot replace schedule: a window is active (until {until})."),
                "Existing schedule windows cannot be removed or replaced during an active window.",
                "Add another window with `sudo gauntlet schedule add <days> <time>` or wait until the window ends.",
            )
            .into());
        }
    }

    cfg.schedule = vec![window.clone()];
    cfg.save(paths)?;
    let state = enforce::run(paths)?;

    println!("{} Schedule set to: {window}", ui::green("OK"));
    print_window_summary(&state);
    Ok(())
}

fn run_schedule_add(paths: &Paths, days: &str, time: &str) -> Result<()> {
    require_privileged(paths, "add a schedule window")?;

    let mut cfg = load_initialized_config(paths)?;
    let window = ScheduleWindow::parse(days, time)?;

    if cfg.schedule.contains(&window) {
        println!("Schedule already includes: {window}");
        return Ok(());
    }

    cfg.schedule.push(window.clone());
    cfg.save(paths)?;
    let state = enforce::run(paths)?;

    println!("{} Added schedule window: {window}", ui::green("OK"));
    print_window_summary(&state);
    Ok(())
}

fn require_privileged(paths: &Paths, action_desc: &str) -> Result<()> {
    if !paths.can_write_privileged() {
        return Err(UserError::new(
            format!("Cannot {action_desc} without root privileges."),
            "Schedule configuration is root-only so it cannot be tampered with.",
            "Re-run with `sudo gauntlet schedule ...`.",
        )
        .into());
    }
    Ok(())
}

fn load_initialized_config(paths: &Paths) -> Result<Config> {
    Config::load(paths)?.ok_or_else(|| {
        UserError::new(
            "Cannot modify schedule: Gauntlet is not initialized.",
            format!(
                "Configuration file {} does not exist.",
                paths.config_file().display()
            ),
            "Run `sudo gauntlet init` first.",
        )
        .into()
    })
}

fn print_window_summary(state: &State) {
    let status = if state.in_window {
        "inside window"
    } else {
        "outside window"
    };
    println!("State: {status}");
    if let (Some(label), Some(into)) = (
        &state.next_transition_label,
        state.next_transition_into_window,
    ) {
        let verb = if into { "starts" } else { "ends" };
        println!("Next:  window {verb} {label}");
    }
}
