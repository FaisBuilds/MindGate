use crate::config::Config;
use crate::domain;
use crate::paths::Paths;
use crate::state::State;
use crate::ui::{self, UserError};
use anyhow::Result;

/// Remove one or more domains from the blocklist (outside a window ONLY).
pub fn run_remove(paths: &Paths, domains: &[String]) -> Result<()> {
    if domains.is_empty() {
        return Err(UserError::new(
            "Cannot remove domain: no domain was provided.",
            "`gauntlet remove` requires one or more domain names.",
            "Run `sudo gauntlet remove reddit.com` outside an active window.",
        )
        .into());
    }

    // Check active window first so even non-root calls get the exact PRD message.
    if let Some(state) = State::load(paths).ok().flatten() {
        if state.in_window {
            let label = domains.join(", ");
            let until = match &state.next_transition_label {
                Some(t) => format!(" (until {t})"),
                None => String::new(),
            };
            return Err(UserError::new(
                format!("Cannot remove {label}: a window is active{until}."),
                "Rules can be added but not removed during a window.",
                "Add more with `gauntlet add <domain>` or wait until the window ends.",
            )
            .into());
        }
    }

    let mut validated = Vec::with_capacity(domains.len());
    for raw in domains {
        validated.push(domain::validate_domain(raw)?);
    }

    if !paths.can_write_privileged() {
        return Err(UserError::new(
            "Cannot remove domains without root privileges.",
            "The blocklist configuration is root-only.",
            "Run `sudo gauntlet remove <domain>`.",
        )
        .into());
    }

    let Some(mut cfg) = Config::load(paths)? else {
        return Err(UserError::new(
            "Cannot remove domains: Gauntlet is not initialized.",
            format!(
                "Configuration file {} does not exist.",
                paths.config_file().display()
            ),
            "Run `sudo gauntlet init` first.",
        )
        .into());
    };

    let mut removed = Vec::new();
    let mut not_found = Vec::new();

    for dom in validated {
        if let Some(pos) = cfg.domains.iter().position(|d| d == &dom) {
            cfg.domains.remove(pos);
            removed.push(dom);
        } else {
            not_found.push(dom);
        }
    }

    if !removed.is_empty() {
        cfg.save(paths)?;
        if let Some(mut state) = State::load(paths).ok().flatten() {
            state.domains = cfg.domains.clone();
            state.rules_count = cfg.domains.len();
            let _ = state.save(paths);
        }
    }

    for dom in &removed {
        println!("{} Removed `{dom}`.", ui::green("OK"));
    }
    for dom in &not_found {
        println!("Not in blocklist: `{dom}`.");
    }

    Ok(())
}
