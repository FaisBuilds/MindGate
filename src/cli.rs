use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "gauntlet",
    version,
    about = "Schedule-based self-control website blocker for Ubuntu desktops"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Initialize Gauntlet configuration, pre-flight checks, sudo backup, timer, and 5-minute trial
    Init {
        /// Target desktop username (defaults to SUDO_USER or current user)
        #[arg(long)]
        user: Option<String>,
        /// Skip the initial 5-minute trial window
        #[arg(long)]
        no_trial: bool,
    },
    /// Add one or more domains to the blocklist (whitelisted during windows; rejects all flags)
    Add {
        /// Plain ASCII domains (e.g. `reddit.com`, `xn--bcher-kva.example`)
        domains: Vec<String>,
    },
    /// Remove one or more domains from the blocklist (outside a window only)
    Remove {
        /// Plain ASCII domains to remove
        domains: Vec<String>,
    },
    /// List blocked domains (no root required)
    List,
    /// Show current window state, schedule transition, rules, sudo-window status, and health
    Status,
    /// View or modify the blocking schedule
    Schedule {
        #[command(subcommand)]
        action: ScheduleAction,
    },
    /// Break-glass recovery from a root shell: restores sudo from backup and removes whitelist
    Recover {
        /// Optional username override if config.toml is missing
        #[arg(long)]
        user: Option<String>,
    },
    /// Cleanly uninstall Gauntlet and purge all config, units, and policies (outside a window only)
    Uninstall,
    /// Run one enforcement tick (invoked every minute by gauntlet-enforce.service)
    #[command(hide = true)]
    Enforce,
    /// VM-only dev escape: immediately end the active window and restore sudo
    #[cfg(feature = "dev-escape")]
    DevEscape,
}

#[derive(Debug, Subcommand)]
pub enum ScheduleAction {
    /// Show the configured schedule (no root required)
    Show,
    /// Replace the schedule with a single window (e.g. `mon-fri 09:00-17:00`)
    Set {
        /// Day specification (e.g. `mon-fri`, `sat,sun`, `daily`)
        days: String,
        /// Time range in 24-hour HH:MM-HH:MM format (e.g. `09:00-17:00`)
        time: String,
    },
    /// Add another window to the schedule (e.g. `sat,sun 10:00-14:00`)
    Add {
        /// Day specification (e.g. `mon-fri`, `sat,sun`, `daily`)
        days: String,
        /// Time range in 24-hour HH:MM-HH:MM format (e.g. `09:00-17:00`)
        time: String,
    },
}
