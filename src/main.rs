mod browsers;
mod cli;
mod cmd_add;
mod cmd_init;
mod cmd_list;
mod cmd_recover;
mod cmd_remove;
mod cmd_schedule;
mod cmd_status;
mod cmd_uninstall;
mod config;
mod dns;
mod domain;
mod enforce;
mod firewall;
mod fsutil;
mod paths;
mod schedule;
mod state;
mod sudo_window;
mod systemd;
mod ui;

use clap::Parser;
use cli::{Cli, Command};
use paths::Paths;
use std::ffi::OsString;
use std::process::ExitCode;
use ui::UserError;

fn main() -> ExitCode {
    // Restore default Unix SIGPIPE behavior so piping `gauntlet status | head`
    // or `grep -q` exits cleanly instead of panicking on BrokenPipe.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }

    let raw_args: Vec<OsString> = std::env::args_os().collect();
    let paths = Paths::from_env();

    // SEC-1 gatekeeper: `gauntlet add` is the ONLY whitelisted sudo command.
    // Intercept before `clap` so every flag (`-h`, `--help`, `--version`, `--`, etc.)
    // and every non-domain argument is strictly rejected by `cmd_add::run_add`.
    if raw_args.get(1).and_then(|s| s.to_str()) == Some("add") {
        return finish(cmd_add::run_add(&paths, &raw_args[2..]));
    }

    let cli = Cli::parse_from(raw_args);

    let result = match cli.command {
        Command::Init { user, no_trial } => cmd_init::run_init(&paths, user.as_deref(), no_trial),
        Command::Add { .. } => unreachable!("handled before clap parsing"),
        Command::Remove { domains } => cmd_remove::run_remove(&paths, &domains),
        Command::List => cmd_list::run_list(&paths),
        Command::Status => cmd_status::run_status(&paths),
        Command::Schedule { action } => cmd_schedule::run_schedule(&paths, action),
        Command::Recover { user } => cmd_recover::run_recover(&paths, user.as_deref()),
        Command::Uninstall => cmd_uninstall::run_uninstall(&paths),
        Command::Enforce => enforce::run(&paths).map(|_| ()),
        #[cfg(feature = "dev-escape")]
        Command::DevEscape => enforce::trigger_dev_escape(&paths),
    };

    finish(result)
}

fn finish(result: anyhow::Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            if let Some(user_err) = err.downcast_ref::<UserError>() {
                eprintln!("{}", user_err.render());
            } else {
                eprintln!(
                    "{}",
                    ui::format_error(
                        &format!("Command failed: {err}"),
                        "An unexpected system error occurred.",
                        "Check permissions and system logs (`journalctl -u gauntlet-enforce.service`)."
                    )
                );
            }
            ExitCode::FAILURE
        }
    }
}
