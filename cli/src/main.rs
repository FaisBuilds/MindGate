use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use mindgate_common::{socket_path, wire, BlockRules, Request, Response};
use std::path::PathBuf;
use std::process::Command;

mod installer;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

/// MindGate's visual identity: a small set of raw-ANSI helpers.
/// Respects https://no-color.org
mod theme {
    use std::io::IsTerminal;

    const BOLD_AMBER: &str = "\x1b[1;38;5;208m";
    const WARN_AMBER: &str = "\x1b[38;5;214m";
    const ALERT_RED: &str = "\x1b[38;5;202m";
    const DIM: &str = "\x1b[2m";
    const GREEN: &str = "\x1b[32m";
    const RESET: &str = "\x1b[0m";

    fn color_enabled() -> bool {
        std::env::var_os("NO_COLOR").is_none() && std::io::stdout().is_terminal()
    }

    pub fn bold_amber(s: &str) -> String {
        if color_enabled() {
            format!("{BOLD_AMBER}{s}{RESET}")
        } else {
            s.to_string()
        }
    }
    pub fn dim(s: &str) -> String {
        if color_enabled() {
            format!("{DIM}{s}{RESET}")
        } else {
            s.to_string()
        }
    }
    pub fn ok(s: &str) -> String {
        if color_enabled() {
            format!("{GREEN}✓ {s}{RESET}")
        } else {
            format!("✓ {s}")
        }
    }
    pub fn warn(s: &str) -> String {
        if color_enabled() {
            format!("{WARN_AMBER}⚠ {s}{RESET}")
        } else {
            format!("⚠ {s}")
        }
    }
    pub fn err(s: &str) -> String {
        if color_enabled() {
            format!("{ALERT_RED}✗ {s}{RESET}")
        } else {
            format!("✗ {s}")
        }
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "mindgate",
    about = "Stubborn browser protector for Linux",
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Install MindGate (run via sudo; pass --repo with a built source checkout)
    Install { repo: Option<String> },
    /// Uninstall MindGate completely
    Uninstall,
    /// Start the MindGate daemon
    Start,
    /// Stop the MindGate daemon
    Stop,
    /// Restart the MindGate daemon
    Restart,
    /// Lock the machine for a duration, or forever
    Lock { duration: Option<String> },
    /// Unlock the active lock
    Unlock,
    /// Check the status of the daemon and proxy
    Status,
    /// Manage the block list: mindgate block <ls|add|rm>
    Block {
        #[command(subcommand)]
        command: BlockCommand,
    },
    /// Run a comprehensive health check of the MindGate setup
    Doctor,
    /// View the daemon logs
    Logs,
}

#[derive(Subcommand, Debug)]
enum BlockCommand {
    /// List the current block list
    List,
    /// Add a rule: mindgate block add <domain|path|keyword|subreddit> <value>
    Add { kind: String, value: String },
    /// Remove a rule: mindgate block rm <domain|path|keyword|subreddit> <value>
    Remove { kind: String, value: String },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Install { repo } => {
            enforce_lock_check().await?;
            run_install(repo).await?;
        }
        Commands::Uninstall => {
            enforce_lock_check().await?;
            run_uninstall().await?;
        }
        Commands::Start => {
            run_systemctl_command("start", "mindgated.service").await?;
        }
        Commands::Stop => {
            enforce_lock_check().await?;
            let _ = send_shutdown_request().await;
            run_systemctl_command("stop", "mindgated.service").await?;
        }
        Commands::Restart => {
            enforce_lock_check().await?;
            run_systemctl_command("restart", "mindgated.service").await?;
        }
        Commands::Lock { duration } => run_lock(duration).await?,
        Commands::Unlock => run_unlock().await?,
        Commands::Status => run_status().await?,
        Commands::Block { command } => run_block(command).await?,
        Commands::Doctor => run_doctor().await?,
        Commands::Logs => run_logs().await?,
    }

    Ok(())
}

fn parse_lock_duration(raw: &str) -> Result<Option<u64>> {
    let value = raw.trim();
    if value.is_empty() {
        anyhow::bail!("A lock duration is required. Try: mindgate lock 25min or mindgate lock forever");
    }
    if value.eq_ignore_ascii_case("forever") || value.eq_ignore_ascii_case("infinite") {
        return Ok(None);
    }

    let mut digits = String::new();
    let mut unit = String::new();
    for ch in value.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else {
            unit.push(ch);
        }
    }
    let amount: u64 = digits
        .parse()
        .with_context(|| format!("invalid lock duration: '{raw}'"))?;
    let multiplier = match unit.to_ascii_lowercase().as_str() {
        "s" | "sec" | "secs" | "second" | "seconds" => 1_000,
        "m" | "min" | "mins" | "minute" | "minutes" => 60_000,
        "h" | "hr" | "hrs" | "hour" | "hours" => 3_600_000,
        "d" | "day" | "days" => 86_400_000,
        "" => 60_000,
        _ => anyhow::bail!("unsupported duration unit in '{raw}'. Try s, m, h, d, or forever"),
    };
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    Ok(Some(now_ms.saturating_add(amount.saturating_mul(multiplier))))
}

#[cfg(test)]
mod tests {
    use super::parse_lock_duration;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn parses_human_friendly_lock_durations() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;

        let unlock_at = parse_lock_duration("25min").unwrap();
        assert!(unlock_at.is_some());
        let delta = unlock_at.unwrap().saturating_sub(now);
        assert!(delta >= 24 * 60 * 1000 && delta <= 26 * 60 * 1000);

        let forever = parse_lock_duration("forever").unwrap();
        assert!(forever.is_none());
    }
}

async fn enforce_lock_check() -> Result<()> {
    let path = socket_path();
    let mut stream = match UnixStream::connect(&path).await {
        Ok(s) => s,
        Err(_) => return Ok(()),
    };

    let payload = wire::encode(&Request::Status)?;
    let _ = stream.write_all(&payload).await;

    let mut len_buf = [0u8; 4];
    if stream.read_exact(&mut len_buf).await.is_err() {
        return Ok(());
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    let mut body = vec![0u8; len];
    if stream.read_exact(&mut body).await.is_err() {
        return Ok(());
    }

    if let Ok(Response::Status(status)) = wire::decode(&body) {
        if let Some(lock) = status.lock_state {
            if lock.locked {
                let now_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_millis() as u64;

                let is_expired = if let Some(unlock_at) = lock.unlock_at {
                    unlock_at <= now_ms
                } else {
                    false
                };

                if !is_expired {
                    anyhow::bail!(
                        "{} MindGate is currently locked. Destructive operations are disabled.",
                        theme::err("ERROR:")
                    );
                }
            }
        }
    }
    Ok(())
}

async fn run_systemctl_command(action: &str, unit: &str) -> Result<()> {
    let status = Command::new("systemctl")
        .args([action, unit])
        .status()
        .context("failed to execute systemctl")?;

    if !status.success() {
        anyhow::bail!(
            "systemctl {} {} failed. You may need to run with sudo or check with: mindgate doctor",
            action,
            unit
        );
    }
    println!(
        "{}",
        theme::ok(&format!("MindGate {} successfully.", action))
    );
    Ok(())
}

async fn send_shutdown_request() -> Result<()> {
    let path = socket_path();
    let mut stream = match UnixStream::connect(&path).await {
        Ok(s) => s,
        Err(_) => return Ok(()),
    };
    let payload = wire::encode(&Request::Shutdown)?;
    let _ = stream.write_all(&payload).await;
    Ok(())
}

async fn send_daemon_request(request: Request) -> Result<Response> {
    let path = socket_path();
    let mut stream = UnixStream::connect(&path).await.with_context(|| {
        format!(
            "Could not connect to daemon at {}. Is it running?",
            path.display()
        )
    })?;

    let payload = wire::encode(&request)?;
    stream.write_all(&payload).await?;
    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).await?;
    wire::decode(&body).with_context(|| "daemon returned an invalid response")
}

async fn run_lock(duration: Option<String>) -> Result<()> {
    let unlock_at = match duration.as_deref().unwrap_or("25min") {
        value if value.eq_ignore_ascii_case("forever") || value.eq_ignore_ascii_case("infinite") => None,
        value => parse_lock_duration(value)?,
    };

    let response = send_daemon_request(Request::Lock { unlock_at }).await?;
    match response {
        Response::Ok => {
            if unlock_at.is_none() {
                println!("{}", theme::ok("MindGate lock set: FOREVER"));
            } else {
                println!("{}", theme::ok("MindGate lock set."));
            }
        }
        Response::Error { message } => anyhow::bail!("{message}"),
        _ => anyhow::bail!("Unexpected response from daemon"),
    }
    Ok(())
}

async fn run_unlock() -> Result<()> {
    let response = send_daemon_request(Request::Unlock).await?;
    match response {
        Response::Ok => println!("{}", theme::ok("MindGate unlocked.")),
        Response::Error { message } => anyhow::bail!("{message}"),
        _ => anyhow::bail!("Unexpected response from daemon"),
    }
    Ok(())
}

async fn fetch_rules() -> Result<BlockRules> {
    let response = send_daemon_request(Request::RulesGet).await?;
    match response {
        Response::Rules(rules) => Ok(rules),
        Response::Error { message } => anyhow::bail!("{message}"),
        _ => anyhow::bail!("Unexpected response from daemon"),
    }
}

async fn send_rules(rules: BlockRules) -> Result<()> {
    let response = send_daemon_request(Request::RulesSet { rules }).await?;
    match response {
        Response::Ok => Ok(()),
        Response::Error { message } => anyhow::bail!("{message}"),
        _ => anyhow::bail!("Unexpected response from daemon"),
    }
}

async fn run_block(command: BlockCommand) -> Result<()> {
    match command {
        BlockCommand::List => {
            let rules = fetch_rules().await?;
            let sections: [(&str, &Vec<String>); 4] = [
                ("Domains:", &rules.domains),
                ("Paths:", &rules.paths),
                ("Keywords:", &rules.keywords),
                ("Subreddits:", &rules.subreddits),
            ];
            for (heading, values) in sections {
                println!("{}", theme::bold_amber(heading));
                if values.is_empty() {
                    println!("  (none)");
                    continue;
                }
                for value in values {
                    println!("  {value}");
                }
            }
            Ok(())
        }
        BlockCommand::Add { kind, value } => {
            let mut rules = fetch_rules().await?;
            let target = rules_field(&mut rules, &kind)?;
            if target.iter().any(|existing| existing == &value) {
                println!(
                    "{}",
                    theme::warn(&format!("Already blocked {kind}: {value} — nothing changed."))
                );
                return Ok(());
            }
            target.push(value.clone());
            send_rules(rules).await?;
            println!("{}", theme::ok(&format!("Blocked {kind}: {value}")));
            Ok(())
        }
        BlockCommand::Remove { kind, value } => {
            let mut rules = fetch_rules().await?;
            let target = rules_field(&mut rules, &kind)?;
            let before = target.len();
            target.retain(|existing| existing != &value);
            if target.len() == before {
                println!(
                    "{}",
                    theme::warn(&format!("{kind} '{value}' is not on the block list — nothing changed."))
                );
                return Ok(());
            }
            send_rules(rules).await?;
            println!("{}", theme::ok(&format!("Unblocked {kind}: {value}")));
            Ok(())
        }
    }
}

/// Returns the mutable rule list for a kind name (case-insensitive), or a
/// plain-English error for anything else — per the SCOPE-V2 CLI rule.
fn rules_field<'a>(rules: &'a mut BlockRules, kind: &str) -> Result<&'a mut Vec<String>> {
    match kind.to_ascii_lowercase().as_str() {
        "domain" => Ok(&mut rules.domains),
        "path" => Ok(&mut rules.paths),
        "keyword" => Ok(&mut rules.keywords),
        "subreddit" => Ok(&mut rules.subreddits),
        _ => anyhow::bail!(
            "Unknown rule kind '{kind}'. Use one of: domain, path, keyword, subreddit."
        ),
    }
}

async fn run_status() -> Result<()> {
    let response = send_daemon_request(Request::Status).await?;
    match response {
        Response::Status(status) => {
            println!("{}", theme::bold_amber("--- MindGate Status ---"));
            println!(
                "Daemon Running:      {}",
                if status.daemon_running {
                    theme::ok("YES")
                } else {
                    theme::err("NO")
                }
            );
            println!(
                "Proxy Running:       {}",
                if status.proxy_running {
                    theme::ok("YES")
                } else {
                    theme::err("NO")
                }
            );
            if let Some(address) = status.proxy_address {
                println!("Proxy Address:       {address}");
            }
            if let Some(lock) = status.lock_state {
                if lock.locked {
                    let now_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_millis() as u64;
                    let is_expired = if let Some(unlock_at) = lock.unlock_at {
                        unlock_at <= now_ms
                    } else {
                        false
                    };

                    if !is_expired {
                        if let Some(unlock_at) = lock.unlock_at {
                            let remaining_ms = unlock_at.saturating_sub(now_ms);
                            let remaining_secs = remaining_ms / 1000;
                            let hours = remaining_secs / 3600;
                            let minutes = (remaining_secs % 3600) / 60;
                            let seconds = remaining_secs % 60;
                            println!(
                                "Lock Status:         {} {}h {}m {}s remaining",
                                theme::err("LOCKED"),
                                hours,
                                minutes,
                                seconds
                            );
                        } else {
                            println!("Lock Status:         {} FOREVER", theme::err("LOCKED"));
                        }
                    } else {
                        println!("Lock Status:         {}", theme::ok("UNLOCKED (Expired)"));
                    }
                } else {
                    println!("Lock Status:         {}", theme::ok("UNLOCKED"));
                }
            } else {
                println!("Lock Status:         {}", theme::ok("UNLOCKED"));
            }
        }
        Response::Error { message } => anyhow::bail!("{message}"),
        _ => anyhow::bail!("Unexpected response from daemon"),
    }
    Ok(())
}

async fn run_doctor() -> Result<()> {
    println!("{}", theme::bold_amber("--- MindGate Doctor ---"));

    let daemon_running = check_systemctl_active("mindgated.service").await;
    if daemon_running {
        println!("{}", theme::ok("Daemon running"));
    } else {
        println!("{}", theme::err("Daemon not running"));
    }

    let watchdog_running = check_systemctl_active("mindgate-watchdog.service").await;
    if watchdog_running {
        println!("{}", theme::ok("Watchdog running"));
    } else {
        println!("{}", theme::warn("Watchdog not running"));
    }

    let path = socket_path();
    if let Ok(mut stream) = UnixStream::connect(&path).await {
        let payload = wire::encode(&Request::Status).unwrap();
        let _ = stream.write_all(&payload).await;
        let mut len_buf = [0u8; 4];
        if stream.read_exact(&mut len_buf).await.is_ok() {
            let len = u32::from_be_bytes(len_buf) as usize;
            let mut body = vec![0u8; len];
            if stream.read_exact(&mut body).await.is_ok() {
                if let Ok(Response::Status(status)) = wire::decode(&body) {
                    if status.proxy_running {
                        println!("{}", theme::ok("Proxy healthy"));
                    } else {
                        println!("{}", theme::warn("Proxy status: not running"));
                    }
                } else {
                    println!("{}", theme::warn("Proxy status: invalid response"));
                }
            } else {
                println!("{}", theme::warn("Proxy status: read error"));
            }
        } else {
            println!("{}", theme::warn("Proxy status: read error"));
        }
    } else {
        println!("{}", theme::warn("Proxy status: daemon unreachable"));
    }

    println!(
        "\n{}",
        theme::dim("Run `mindgate status` for more details.")
    );
    Ok(())
}

async fn check_systemctl_active(unit: &str) -> bool {
    Command::new("systemctl")
        .args(["is-active", "--quiet", unit])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

async fn run_install(repo: Option<String>) -> Result<()> {
    installer::install(repo).await
}

async fn run_uninstall() -> Result<()> {
    println!(
        "{}",
        theme::warn("This will remove MindGate completely. Continue? [y/N]")
    );
    let mut input = String::new();
    std::io::stdin()
        .read_line(&mut input)
        .context("failed to read input")?;
    if !input.trim().eq_ignore_ascii_case("y") && !input.trim().eq_ignore_ascii_case("yes") {
        println!("Cancelled.");
        return Ok(());
    }

    installer::uninstall().await
}

async fn run_logs() -> Result<()> {
    let status = Command::new("journalctl")
        .args(["-u", "mindgated.service", "-f"])
        .status()
        .context("failed to execute journalctl")?;

    if !status.success() {
        anyhow::bail!("Failed to read logs. You may need to run this command with sudo.");
    }
    Ok(())
}

