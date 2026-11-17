use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use mindgate_common::{
    load_blocklist, now_ms, parse_lock_duration, read_v2_lock_state, socket_path, wire, Request,
    Response, Rule, RuleKind,
};
use std::io::{IsTerminal, Write};
use std::process::Command;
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

#[derive(Clone, Copy, Debug, ValueEnum)]
enum AddRuleKind {
    Domain,
    Path,
    Keyword,
}

impl AddRuleKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Domain => "domain",
            Self::Path => "path",
            Self::Keyword => "keyword",
        }
    }

    fn into_rule_kind(self) -> RuleKind {
        match self {
            Self::Domain => RuleKind::Domain,
            Self::Path => RuleKind::Path,
            Self::Keyword => RuleKind::Keyword,
        }
    }
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Install MindGate (helper for the install script)
    Install,
    /// Uninstall MindGate completely
    Uninstall,
    /// Start the MindGate daemon
    Start,
    /// Stop the MindGate daemon
    Stop,
    /// Restart the MindGate daemon
    Restart,
    /// Check the status of the daemon and extension
    Status,
    /// Start a v2 lock for a fixed duration
    Lock { duration: String },
    /// Add a rule to the local blocklist
    Add {
        thing: String,
        #[arg(long = "as", value_enum)]
        kind: Option<AddRuleKind>,
    },
    /// Remove a rule from the local blocklist
    Remove { thing: String },
    /// Show the current block list
    Blocklist,
    /// View the daemon logs
    Logs,
    /// Show the minimal v2 system-level setup steps
    Setup,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Install => {
            enforce_lock_check().await?;
            run_install().await?;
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
        Commands::Status => {
            if let Err(_) = run_status().await {
                print_v2_status()?;
            }
        }
        Commands::Lock { duration } => run_v2_lock(&duration).await?,
        Commands::Add { thing, kind } => run_v2_add(&thing, kind).await?,
        Commands::Remove { thing } => run_v2_remove(&thing).await?,
        Commands::Blocklist => run_v2_blocklist().await?,
        Commands::Logs => run_logs().await?,
        Commands::Setup => run_setup()?,
    }

    Ok(())
}

async fn run_v2_lock(duration: &str) -> Result<()> {
    let minutes = parse_lock_duration(duration)?;
    let max_minutes = 7 * 24 * 60;
    if minutes == 0 || minutes > max_minutes as u64 {
        anyhow::bail!("v2 locks must be between 1 minute and 7 days");
    }

    let unlock_at_ms = now_ms() + (minutes * 60 * 1000) as u64;
    if unsafe { libc::geteuid() } != 0 {
        return run_as_root(&["lock", duration]).await;
    }
    expect_ok(request_daemon(Request::V2StartLock { unlock_at_ms }).await?)?;
    println!(
        "{}",
        theme::bold_amber(&format!(
            "Lock started for {} minutes; it ends at {}.",
            minutes, unlock_at_ms
        ))
    );
    Ok(())
}

async fn run_v2_add(thing: &str, kind: Option<AddRuleKind>) -> Result<()> {
    let rule = match kind {
        Some(kind) => Rule::detect_as(thing, kind.into_rule_kind()),
        None => Rule::detect(thing),
    };
    validate_add_rule(&rule)?;

    if unsafe { libc::geteuid() } != 0 {
        let mut arguments = vec!["add", thing];
        if let Some(kind) = kind {
            arguments.extend(["--as", kind.as_str()]);
        }
        return run_as_root(&arguments).await;
    }
    let rules = request_blocklist().await?;
    if rules.contains(&rule) {
        println!(
            "{}",
            theme::warn(&format!(
                "Rule already present: {} {:?}",
                rule.value, rule.kind
            ))
        );
        return Ok(());
    }

    confirm_add_rule(&rule)?;
    expect_ok(request_daemon(Request::V2AddRule { rule: rule.clone() }).await?)?;
    println!(
        "{}",
        theme::ok(&format!("Added {:?} rule: {}", rule.kind, rule.value))
    );
    Ok(())
}

fn describe_add_rule(rule: &Rule) -> String {
    match &rule.kind {
        RuleKind::Domain => format!(
            "Domain: {} (matches this domain and its subdomains)",
            rule.value
        ),
        RuleKind::Path => format!(
            "Path: {} (matches this path and paths beneath it in Chromium)",
            rule.value
        ),
        RuleKind::Keyword => format!(
            "Keyword: {} (matches a whole word or label in a domain name)",
            rule.value
        ),
    }
}

fn confirm_add_rule(rule: &Rule) -> Result<()> {
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        anyhow::bail!(
            "Adding a rule requires interactive confirmation; run `mg add` in a terminal."
        );
    }

    print!("Add this rule? {} [y/N] ", describe_add_rule(rule));
    std::io::stdout()
        .flush()
        .context("failed to display confirmation")?;
    let mut input = String::new();
    stdin
        .read_line(&mut input)
        .context("failed to read confirmation")?;
    if !confirmation_accepted(&input) {
        anyhow::bail!("Rule was not added.");
    }
    Ok(())
}

fn confirmation_accepted(input: &str) -> bool {
    input.trim().eq_ignore_ascii_case("y") || input.trim().eq_ignore_ascii_case("yes")
}

fn validate_add_rule(rule: &Rule) -> Result<()> {
    match &rule.kind {
        RuleKind::Domain if rule.value.is_empty() => {
            anyhow::bail!("domain rule cannot be empty");
        }
        RuleKind::Keyword if rule.value.chars().filter(|ch| !ch.is_whitespace()).count() < 3 => {
            anyhow::bail!("keywords must contain at least 3 characters");
        }
        RuleKind::Path
            if !rule
                .value
                .split_once('/')
                .is_some_and(|(host, path)| !host.is_empty() && !path.is_empty()) =>
        {
            anyhow::bail!("path rules must include a domain and path, such as reddit.com/r/foo");
        }
        _ => {}
    }
    Ok(())
}

async fn run_v2_remove(thing: &str) -> Result<()> {
    let target = Rule::detect(thing);
    if unsafe { libc::geteuid() } != 0 {
        return run_as_root(&["remove", thing]).await;
    }
    let rules = request_blocklist().await?;
    if !rules.contains(&target) {
        println!(
            "{}",
            theme::warn(&format!(
                "Rule not found: {} {:?}",
                target.value, target.kind
            ))
        );
        return Ok(());
    }
    expect_ok(
        request_daemon(Request::V2RemoveRule {
            rule: target.clone(),
        })
        .await?,
    )?;
    println!(
        "{}",
        theme::ok(&format!("Removed {:?} rule: {}", target.kind, target.value))
    );
    Ok(())
}

async fn run_v2_blocklist() -> Result<()> {
    let rules = request_blocklist().await?;
    if rules.is_empty() {
        println!("{}", theme::warn("No rules in the current blocklist."));
    } else {
        println!("{}", theme::bold_amber("--- blocklist ---"));
        for rule in rules {
            println!("{:?}: {}", rule.kind, rule.value);
        }
    }
    Ok(())
}

async fn request_blocklist() -> Result<Vec<Rule>> {
    match request_daemon(Request::V2Blocklist).await? {
        Response::V2Blocklist { rules } => Ok(rules),
        Response::Error { message } => anyhow::bail!("{message}"),
        _ => anyhow::bail!("Unexpected response from daemon"),
    }
}

async fn request_daemon(request: Request) -> Result<Response> {
    let path = socket_path();
    let mut stream = UnixStream::connect(&path).await.with_context(|| {
        format!(
            "Could not connect to MindGate at {}. The daemon service is missing or stopped. From the source checkout, install and start it with `sudo ./installer/install.sh`.",
            path.display()
        )
    })?;
    stream.write_all(&wire::encode(&request)?).await?;

    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > 1024 * 1024 {
        anyhow::bail!("MindGate returned an oversized response.");
    }
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).await?;
    wire::decode(&body).context("MindGate returned an invalid response")
}

fn expect_ok(response: Response) -> Result<()> {
    match response {
        Response::Ok => Ok(()),
        Response::Error { message } => anyhow::bail!("{message}"),
        _ => anyhow::bail!("Unexpected response from MindGate"),
    }
}

async fn run_as_root(arguments: &[&str]) -> Result<()> {
    let executable = std::env::current_exe().context("could not locate the MindGate executable")?;
    let status = Command::new("sudo")
        .arg(executable)
        .args(arguments)
        .status()
        .context("could not start sudo; run this control command with sudo")?;
    if !status.success() {
        anyhow::bail!("The elevated MindGate command did not complete successfully.");
    }
    Ok(())
}

fn print_v2_status() -> Result<()> {
    let blocklist = load_blocklist()?;
    let lock = read_v2_lock_state()?;

    println!("{}", theme::bold_amber("--- v2 status ---"));
    match lock {
        Some(state) if state.locked => {
            let now = now_ms();
            match state.unlock_at_ms {
                Some(unlock_at) if unlock_at > now => {
                    let remaining = unlock_at.saturating_sub(now);
                    let mins = remaining / 60_000;
                    let secs = (remaining % 60_000) / 1000;
                    println!("{} {}m {}s remaining", theme::err("LOCKED"), mins, secs);
                }
                _ => println!("{}", theme::warn("LOCKED (expired or missing end time)")),
            }
        }
        _ => println!("{}", theme::ok("UNLOCKED")),
    }
    println!("Rules: {}", blocklist.len());
    Ok(())
}

fn run_setup() -> Result<()> {
    println!("{}", theme::bold_amber("--- MindGate v2 setup ---"));
    println!("MindGate v2 does not require a per-profile extension install.");
    println!("The enforcement layer is system-level: DNS + browser policy + firewall rules.");
    println!("1. Ensure the daemon is installed and enabled: sudo systemctl enable --now mindgated.service");
    println!("2. Check health: mg status");
    println!("3. Start a lock: mg lock 2h");
    Ok(())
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

async fn run_status() -> Result<()> {
    let path = socket_path();
    let mut stream = UnixStream::connect(&path).await.with_context(|| {
        format!(
            "Could not connect to daemon at {}. Is it running?",
            path.display()
        )
    })?;

    let payload = wire::encode(&Request::Status)?;
    stream.write_all(&payload).await?;

    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).await?;

    let response: Response = wire::decode(&body)?;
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

            let browsers = [
                "google-chrome",
                "chromium",
                "chromium-browser",
                "brave-browser",
                "microsoft-edge",
            ];
            let browser_coverage = browsers.iter().any(|browser| {
                Command::new("which")
                    .arg(browser)
                    .output()
                    .map(|output| output.status.success())
                    .unwrap_or(false)
            });
            println!(
                "Browser Coverage:    {}",
                if browser_coverage {
                    theme::ok("Chromium-based browsers detected")
                } else {
                    theme::warn("No supported Chromium browser detected")
                }
            );

            let v2_health = if status.daemon_running {
                theme::ok("READY")
            } else {
                theme::warn("DEGRADED")
            };
            println!("Health:              {}", v2_health);
            if let Some(enforcement) = status.v2_enforcement_status {
                let dns_mode = match enforcement.dns_mode {
                    mindgate_common::DnsEnforcementMode::Inactive => "inactive",
                    mindgate_common::DnsEnforcementMode::Primary => "primary resolver",
                    mindgate_common::DnsEnforcementMode::StaticFallback => {
                        "static domain-only fallback"
                    }
                    mindgate_common::DnsEnforcementMode::FailOpen => {
                        "fail-open (normal DNS restored)"
                    }
                    mindgate_common::DnsEnforcementMode::Unavailable => "unavailable",
                };
                println!(
                    "DNS Enforcement:     {}",
                    match enforcement.firewall_active {
                        Some(true) => theme::ok(dns_mode),
                        Some(false) if enforcement.active_lock => theme::warn(dns_mode),
                        Some(false) => theme::dim(dns_mode),
                        None => theme::warn("firewall state unknown"),
                    }
                );
                println!(
                    "DNS Firewall:        {}",
                    match enforcement.firewall_active {
                        Some(true) => theme::ok("active"),
                        Some(false) if enforcement.active_lock =>
                            theme::warn("inactive during lock"),
                        Some(false) => theme::dim("inactive"),
                        None => theme::warn("state unknown"),
                    }
                );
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

            if let Some(v2_lock_state) = status.v2_lock_state {
                if v2_lock_state.locked {
                    let now_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_millis() as u64;
                    let remaining_ms = v2_lock_state
                        .unlock_at_ms
                        .map(|unlock_at| unlock_at.saturating_sub(now_ms))
                        .unwrap_or(0);
                    if remaining_ms > 0 {
                        println!(
                            "v2 Lock:            {} {}s remaining",
                            theme::err("LOCKED"),
                            remaining_ms / 1000
                        );
                    } else {
                        println!("v2 Lock:            {}", theme::warn("LOCKED (expired)"));
                    }
                } else {
                    println!("v2 Lock:            {}", theme::ok("UNLOCKED"));
                }
            }

            let rules = load_blocklist().unwrap_or_default();
            println!("Rules Loaded:        {}", rules.len());
            if rules.is_empty() {
                println!("Blocked Items:      {}", theme::dim("none"));
            } else {
                println!("Blocked Items:      {}", theme::bold_amber("loaded"));
                for rule in rules.iter().take(5) {
                    println!("  - {:?}: {}", rule.kind, rule.value);
                }
                if rules.len() > 5 {
                    println!("  - ... and {} more", rules.len() - 5);
                }
            }

            let enforcement_layers = [
                ("hosts", std::path::Path::new("/etc/hosts.mindgate")),
                (
                    "dns",
                    std::path::Path::new("/etc/systemd/resolved.conf.d/mindgate-v2.conf"),
                ),
                (
                    "nftables",
                    std::path::Path::new("/etc/nftables.d/mindgate-v2.nft"),
                ),
                (
                    "chrome policy",
                    std::path::Path::new("/etc/opt/chrome/policies/managed/mindgate-v2.json"),
                ),
            ];
            let active_layers = enforcement_layers
                .iter()
                .filter(|(_, path)| path.exists())
                .count();
            println!(
                "Enforcement Layers:  {} / {} active",
                active_layers,
                enforcement_layers.len()
            );
        }
        Response::Error { message } => anyhow::bail!("{message}"),
        _ => anyhow::bail!("Unexpected response from daemon"),
    }
    Ok(())
}

async fn run_install() -> Result<()> {
    println!(
        "{}",
        theme::dim("MindGate is typically installed via: curl -fsSL https://... | bash")
    );
    println!(
        "{}",
        theme::dim("If you are running from a source checkout, run: sudo ./installer/install.sh")
    );
    Ok(())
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

    let status = Command::new("sudo")
        .arg("/usr/local/bin/mindgate-uninstall.sh")
        .status()
        .context("failed to execute uninstall script")?;

    if !status.success() {
        anyhow::bail!(
            "Uninstall failed. You may need to run `sudo ./installer/uninstall.sh` manually."
        );
    }
    Ok(())
}

async fn run_logs() -> Result<()> {
    let status = Command::new("journalctl")
        .args(["-u", "mindgated.service", "-n", "50", "--no-pager"])
        .status()
        .context("failed to execute journalctl")?;

    if !status.success() {
        anyhow::bail!("Failed to read logs. You may need to run this command with sudo.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_accepts_explicit_rule_kind() {
        let cli = Cli::try_parse_from(["mg", "add", "some words", "--as", "keyword"]).unwrap();
        assert!(matches!(
            cli.command,
            Commands::Add {
                kind: Some(AddRuleKind::Keyword),
                ..
            }
        ));
    }

    #[test]
    fn add_confirmation_only_accepts_yes() {
        assert!(confirmation_accepted("y\n"));
        assert!(confirmation_accepted(" YES "));
        assert!(!confirmation_accepted("no\n"));
        assert!(!confirmation_accepted("\n"));
    }

    #[test]
    fn add_rejects_short_keywords_and_incomplete_paths() {
        assert!(validate_add_rule(&Rule::detect_as("ab", RuleKind::Keyword)).is_err());
        assert!(validate_add_rule(&Rule::detect_as("example.com", RuleKind::Path)).is_err());
        assert!(validate_add_rule(&Rule::detect("r/foo")).is_ok());
    }
}
