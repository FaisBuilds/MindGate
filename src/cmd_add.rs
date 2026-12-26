use crate::config::Config;
use crate::dns;
use crate::domain;
use crate::paths::Paths;
use crate::state::State;
use crate::ui::{self, UserError};
use anyhow::Result;
use std::ffi::OsString;

/// Whitelisted command during an active sudo window (SEC-1, SEC-2, SEC-3, SEC-4, SEC-8).
///
/// Bypasses clap argument parsing completely so every flag (`-h`, `--help`,
/// `--version`, `--`, etc.) and any non-domain argument is rejected directly
/// by the binary gatekeeper. Never invokes a pager, editor, or shell.
pub fn run_add(paths: &Paths, raw_args: &[OsString]) -> Result<()> {
    if raw_args.is_empty() {
        return Err(UserError::new(
            "Cannot add domain: no domain was provided.",
            "`gauntlet add` requires one or more plain domain names.",
            "Run `sudo gauntlet add reddit.com`.",
        )
        .into());
    }

    // Validate EVERY argument before touching any file (all-or-nothing).
    let mut validated = Vec::with_capacity(raw_args.len());
    for raw_os in raw_args {
        let Some(raw_str) = raw_os.to_str() else {
            return Err(UserError::new(
                "Invalid domain: argument is not valid UTF-8.",
                "Domains must be plain ASCII hostnames (IDNs as punycode, `xn--...`).",
                "Pass a plain ASCII domain such as `sudo gauntlet add reddit.com`.",
            )
            .into());
        };
        let normalized = domain::validate_domain(raw_str)?;
        validated.push(normalized);
    }

    if !paths.can_write_privileged() {
        return Err(UserError::new(
            "Cannot add domains without root privileges.",
            "The blocklist configuration is root-only so rules cannot be bypassed.",
            "Run `sudo gauntlet add <domain>`.",
        )
        .into());
    }

    let Some(mut cfg) = Config::load(paths)? else {
        return Err(UserError::new(
            "Cannot add domains: Gauntlet is not initialized.",
            format!(
                "Configuration file {} does not exist.",
                paths.config_file().display()
            ),
            "Run `sudo gauntlet init` first.",
        )
        .into());
    };

    let mut added = Vec::new();
    let mut already_present = Vec::new();

    for dom in validated {
        if cfg.domains.contains(&dom) {
            already_present.push(dom);
        } else {
            cfg.domains.push(dom.clone());
            added.push(dom);
        }
    }

    if !added.is_empty() {
        cfg.domains.sort();
        cfg.save(paths)?;
        if let Some(mut state) = State::load(paths).ok().flatten() {
            state.domains = cfg.domains.clone();
            state.rules_count = cfg.domains.len();
            if state.in_window {
                let _ = dns::reload_if_active(paths, &cfg.domains);
            }
            let _ = state.save(paths);
        }
    }

    for dom in &added {
        println!("{} Added `{dom}` (blocks `{dom}` and all subdomains).", ui::green("OK"));
    }
    for dom in &already_present {
        println!("Already blocked: `{dom}`.");
    }

    Ok(())
}
