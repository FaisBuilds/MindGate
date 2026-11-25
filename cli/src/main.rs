//! `mg`: the MindGate command-line client. Every control command goes to the
//! root-owned daemon over its socket; the CLI never changes enforcement
//! itself. Run without root and it re-runs itself through sudo.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use mindgate_common::{
    format_duration_ms, parse_lock_duration, socket_path, wire, DnsEnforcementMode, Request,
    Response, Rule, RuleKind, StatusInfo, CHROMIUM_URL_WARN, CONFIRM_LOCK_MS, MAX_FRAME,
    MAX_LOCK_MS, TRIAL_LOCK_MS,
};
use std::io::{IsTerminal, Write};
use std::process::Command;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

mod theme {
    use std::io::IsTerminal;
    fn on() -> bool {
        std::env::var_os("NO_COLOR").is_none() && std::io::stdout().is_terminal()
    }
    fn paint(code: &str, s: &str) -> String {
        if on() {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }
    pub fn title(s: &str) -> String {
        paint("1;38;5;208", s)
    }
    pub fn dim(s: &str) -> String {
        paint("2", s)
    }
    pub fn ok(s: &str) -> String {
        paint("32", &format!("✓ {s}"))
    }
    pub fn warn(s: &str) -> String {
        paint("38;5;214", &format!("⚠ {s}"))
    }
    pub fn err(s: &str) -> String {
        paint("38;5;202", &format!("✗ {s}"))
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "mg",
    about = "MindGate: simple, stubborn, local website blocking for Linux",
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
enum AddRuleKind {
    Domain,
    Path,
    Keyword,
}

impl AddRuleKind {
    fn into_rule_kind(self) -> RuleKind {
        match self {
            Self::Domain => RuleKind::Domain,
            Self::Path => RuleKind::Path,
            Self::Keyword => RuleKind::Keyword,
        }
    }
}

#[derive(Subcommand, Debug)]
enum BlocklistAction {
    /// Print the blocklist as one rule per line (importable)
    Export {
        /// File to write; prints to the terminal if omitted
        file: Option<String>,
    },
    /// Add the rules in a file (one per line, `#` comments allowed)
    Import { file: String },
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Block a website, a path (reddit.com/r/foo), a subreddit (r/foo) or a keyword
    Add {
        thing: String,
        /// Override detection
        #[arg(long = "as", value_enum)]
        kind: Option<AddRuleKind>,
        /// Skip the confirmation question
        #[arg(short, long)]
        yes: bool,
    },
    /// Remove a rule (only works while unlocked)
    Remove { thing: String },
    /// Show the rules, or import/export them
    Blocklist {
        #[command(subcommand)]
        action: Option<BlocklistAction>,
    },
    /// Start a timed lock, for example 25m, 2h, 3d, 1d12h, 2w (7 days at most)
    Lock {
        duration: String,
        /// Skip the typed confirmation for locks of a day or more
        #[arg(long, hide = true)]
        i_understand: bool,
    },
    /// Lock state, time left, what is blocked and a health summary
    Status,
    /// Exit status 0 if a lock is running (used by the package scripts)
    #[command(hide = true)]
    IsLocked,
    /// Recent blocks and repaired tamper attempts
    Logs {
        /// How many lines to show
        #[arg(short = 'n', long, default_value_t = 50)]
        lines: usize,
    },
}

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("{}", theme::err(&format!("{error:#}")));
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let cli = Cli::parse();
    if unsafe { libc::geteuid() } != 0 {
        return reexec_with_sudo();
    }
    match cli.command {
        Commands::Add { thing, kind, yes } => run_add(&thing, kind, yes).await,
        Commands::Remove { thing } => run_remove(&thing).await,
        Commands::Blocklist { action } => match action {
            None => run_blocklist().await,
            Some(BlocklistAction::Export { file }) => run_export(file.as_deref()).await,
            Some(BlocklistAction::Import { file }) => run_import(&file).await,
        },
        Commands::Lock {
            duration,
            i_understand,
        } => run_lock(&duration, i_understand).await,
        Commands::Status => run_status().await,
        Commands::IsLocked => run_is_locked().await,
        Commands::Logs { lines } => run_logs(lines).await,
    }
}

/// The daemon only accepts root, so run the same command again via sudo.
fn reexec_with_sudo() -> Result<()> {
    let exe = std::env::current_exe().context("could not locate the mg executable")?;
    let status = Command::new("sudo")
        .arg(exe)
        .args(std::env::args().skip(1))
        .status()
        .context("MindGate needs root to talk to its service, and `sudo` could not be started. Run `sudo mg ...` instead.")?;
    std::process::exit(status.code().unwrap_or(1));
}

// ---------- talking to the daemon ----------

async fn request(req: Request) -> Result<Response> {
    let path = socket_path();
    let mut stream = UnixStream::connect(&path).await.with_context(|| {
        format!(
            "MindGate's service is not running (no socket at {}). Start it with `sudo systemctl start mindgated`, or reinstall the package.",
            path.display()
        )
    })?;
    stream.write_all(&wire::encode(&req)?).await?;
    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_FRAME {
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

async fn fetch_rules() -> Result<Vec<Rule>> {
    match request(Request::Blocklist).await? {
        Response::Blocklist { rules } => Ok(rules),
        Response::Error { message } => anyhow::bail!("{message}"),
        _ => anyhow::bail!("Unexpected response from MindGate"),
    }
}

async fn fetch_status() -> Result<StatusInfo> {
    match request(Request::Status).await? {
        Response::Status(status) => Ok(status),
        Response::Error { message } => anyhow::bail!("{message}"),
        _ => anyhow::bail!("Unexpected response from MindGate"),
    }
}

// ---------- add / remove ----------

fn build_rule(thing: &str, kind: Option<AddRuleKind>) -> Rule {
    match kind {
        Some(kind) => Rule::detect_as(thing, kind.into_rule_kind()),
        None => Rule::detect(thing),
    }
}

fn validate_rule(rule: &Rule) -> Result<()> {
    match &rule.kind {
        RuleKind::Domain if !rule.value.contains('.') || rule.value.contains(char::is_whitespace) => {
            anyhow::bail!("`{}` is not a website address. Use something like example.com, or add `--as keyword`.", rule.value)
        }
        RuleKind::Keyword if rule.value.chars().filter(|c| !c.is_whitespace()).count() < 3 => {
            anyhow::bail!("Keywords must be at least 3 characters, so they do not block half the web.")
        }
        RuleKind::Path
            if !rule
                .value
                .split_once('/')
                .is_some_and(|(host, path)| host.contains('.') && !path.is_empty()) =>
        {
            anyhow::bail!("Path rules need a website and a path, such as reddit.com/r/foo or site.com/videos.")
        }
        _ => Ok(()),
    }
}

fn describe_rule(rule: &Rule) -> String {
    match &rule.kind {
        RuleKind::Domain => format!(
            "Website `{0}`: blocks {0}, www.{0} and every other subdomain, in every app (DNS).",
            rule.value
        ),
        RuleKind::Path => format!(
            "Page `{}`: blocks that path and everything beneath it, in Chromium-based browsers (Chrome, Chromium, Brave, Edge).",
            rule.value
        ),
        RuleKind::Keyword => format!(
            "Keyword `{}`: blocks any site whose name contains it as a whole word, and any address-bar search or typed address containing it (it will not block e.g. `essex` for `sex`).",
            rule.value
        ),
    }
}

fn confirmation_accepted(input: &str) -> bool {
    matches!(input.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

fn ask(prompt: &str) -> Result<String> {
    print!("{prompt}");
    std::io::stdout().flush()?;
    let mut input = String::new();
    std::io::stdin().read_line(&mut input).context("could not read your answer")?;
    Ok(input)
}

async fn run_add(thing: &str, kind: Option<AddRuleKind>, yes: bool) -> Result<()> {
    let rule = build_rule(thing, kind);
    validate_rule(&rule)?;
    if fetch_rules().await?.contains(&rule) {
        println!("{}", theme::warn(&format!("Already blocked: {}", rule.value)));
        return Ok(());
    }
    println!("{}", describe_rule(&rule));
    if !yes {
        if !std::io::stdin().is_terminal() {
            anyhow::bail!("`mg add` asks for confirmation, so run it in a terminal (or pass --yes).");
        }
        if !confirmation_accepted(&ask("Add this rule? [y/N] ")?) {
            anyhow::bail!("Nothing was added.");
        }
    }
    expect_ok(request(Request::AddRule { rule: rule.clone() }).await?)?;
    println!("{}", theme::ok(&format!("Added {}", rule.value)));
    Ok(())
}

async fn run_remove(thing: &str) -> Result<()> {
    // Try the rule as detected; if that is not on the list, try each kind.
    let rules = fetch_rules().await?;
    let candidates = [
        Rule::detect(thing),
        Rule::detect_as(thing, RuleKind::Domain),
        Rule::detect_as(thing, RuleKind::Path),
        Rule::detect_as(thing, RuleKind::Keyword),
    ];
    let Some(target) = candidates.into_iter().find(|rule| rules.contains(rule)) else {
        anyhow::bail!("`{thing}` is not on the blocklist. See `mg blocklist`.");
    };
    expect_ok(request(Request::RemoveRule { rule: target.clone() }).await?)?;
    println!("{}", theme::ok(&format!("Removed {}", target.value)));
    Ok(())
}

// ---------- blocklist ----------

fn kind_label(kind: &RuleKind) -> &'static str {
    match kind {
        RuleKind::Domain => "website",
        RuleKind::Path => "page",
        RuleKind::Keyword => "keyword",
    }
}

/// How many entries these rules put in Chromium's 1,000-entry URL list.
fn url_entry_count(rules: &[Rule]) -> usize {
    rules
        .iter()
        .filter(|rule| !matches!(rule.kind, RuleKind::Keyword))
        .count()
}

async fn run_blocklist() -> Result<()> {
    let rules = fetch_rules().await?;
    if rules.is_empty() {
        println!("Nothing is blocked yet. Try `mg add example.com`.");
        return Ok(());
    }
    println!("{}", theme::title(&format!("Blocklist ({} rules)", rules.len())));
    for rule in &rules {
        println!("  {:<8} {}", kind_label(&rule.kind), rule.value);
    }
    let entries = url_entry_count(&rules);
    if entries >= CHROMIUM_URL_WARN {
        println!(
            "{}",
            theme::warn(&format!(
                "{entries} of the browser's 1,000 URL entries are used. Past 1,000 the extra rules are enforced by DNS only (not for paths)."
            ))
        );
    }
    Ok(())
}

fn export_text(rules: &[Rule]) -> String {
    let mut out = String::from("# MindGate blocklist: one rule per line (`mg blocklist import <file>`)\n");
    for rule in rules {
        match rule.kind {
            // `--as`-style prefix keeps kind unambiguous on re-import.
            RuleKind::Keyword => out.push_str(&format!("keyword: {}\n", rule.value)),
            RuleKind::Domain => out.push_str(&format!("{}\n", rule.value)),
            RuleKind::Path => out.push_str(&format!("{}\n", rule.value)),
        }
    }
    out
}

/// Parse an exported/hand-written list. Returns the rules and the lines
/// that were skipped (with the reason).
fn parse_import(text: &str) -> (Vec<Rule>, Vec<String>) {
    let mut rules = Vec::new();
    let mut skipped = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let rule = match line.strip_prefix("keyword:") {
            Some(word) => Rule::detect_as(word, RuleKind::Keyword),
            None => Rule::detect(line),
        };
        match validate_rule(&rule) {
            Ok(()) => {
                if !rules.contains(&rule) {
                    rules.push(rule)
                }
            }
            Err(error) => skipped.push(format!("{line}: {error}")),
        }
    }
    (rules, skipped)
}

async fn run_export(file: Option<&str>) -> Result<()> {
    let text = export_text(&fetch_rules().await?);
    match file {
        Some(path) => {
            std::fs::write(path, text).with_context(|| format!("could not write {path}"))?;
            println!("{}", theme::ok(&format!("Exported to {path}")));
        }
        None => print!("{text}"),
    }
    Ok(())
}

async fn run_import(file: &str) -> Result<()> {
    let text = std::fs::read_to_string(file).with_context(|| format!("could not read {file}"))?;
    let (rules, skipped) = parse_import(&text);
    for line in &skipped {
        println!("{}", theme::warn(&format!("Skipped {line}")));
    }
    if rules.is_empty() {
        anyhow::bail!("No usable rules found in {file}.");
    }
    let count = rules.len();
    expect_ok(request(Request::ImportRules { rules }).await?)?;
    println!("{}", theme::ok(&format!("Imported {count} rules from {file}")));
    Ok(())
}

// ---------- lock ----------

/// Local calendar date (YYYY-MM-DD) and a readable end time for `ms` from now.
fn local_end(duration_ms: u64) -> (String, String) {
    let end_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        + duration_ms / 1000;
    let fmt = |format: &str| {
        Command::new("date")
            .args(["-d", &format!("@{end_secs}"), format])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let utc = mindgate_common::format_utc(end_secs * 1000);
    (
        fmt("+%F").unwrap_or_else(|| utc[..10].to_string()),
        fmt("+%A %d %B %Y, %H:%M %Z").unwrap_or_else(|| format!("{utc} UTC")),
    )
}

fn lock_duration_ms(text: &str) -> Result<u64> {
    let minutes = parse_lock_duration(text)?;
    let ms = minutes.saturating_mul(60_000);
    if ms == 0 {
        anyhow::bail!("A lock needs a length, for example `mg lock 25m`.");
    }
    if ms > MAX_LOCK_MS {
        anyhow::bail!("MindGate locks last at most 7 days. Try `mg lock 7d`.");
    }
    Ok(ms)
}

async fn run_lock(duration: &str, skip_confirm: bool) -> Result<()> {
    let duration_ms = lock_duration_ms(duration)?;
    let status = fetch_status().await?;
    if status.lock.locked {
        anyhow::bail!(
            "A lock is already running ({} left). It cannot be shortened, replaced or cancelled.",
            format_duration_ms(status.lock.remaining_ms)
        );
    }
    if !status.lock.trial_used && duration_ms > TRIAL_LOCK_MS {
        anyhow::bail!("Your first lock is a 5-minute trial so you can see how MindGate behaves. Run `mg lock 5m` first.");
    }
    let (end_date, end_text) = local_end(duration_ms);
    if status.rule_count == 0 {
        println!("{}", theme::warn("Your blocklist is empty, so this lock would block nothing. Add rules first: `mg add example.com`."));
        if !confirmation_accepted(&ask("Lock anyway? [y/N] ")?) {
            anyhow::bail!("No lock was started.");
        }
    }
    println!("This lock ends {}. Until then you cannot end it early, remove rules or uninstall MindGate.", end_text);
    if duration_ms >= CONFIRM_LOCK_MS && !skip_confirm {
        if !std::io::stdin().is_terminal() {
            anyhow::bail!("Locks of a day or more need a typed confirmation, so run `mg lock` in a terminal.");
        }
        let answer = ask(&format!("To confirm, type the end date ({end_date}): "))?;
        if answer.trim() != end_date {
            anyhow::bail!("That is not the end date, so no lock was started.");
        }
    }
    expect_ok(request(Request::StartLock { duration_ms }).await?)?;
    println!("{}", theme::ok(&format!("Locked until {end_text}.")));
    Ok(())
}

// ---------- status ----------

/// One line summing up health: what is working and what is not.
fn health_summary(status: &StatusInfo) -> (bool, String) {
    let e = &status.enforcement;
    if !e.active_lock {
        return (true, "Healthy. No lock is running, so nothing is being enforced.".into());
    }
    let mut problems = Vec::new();
    match e.dns_mode {
        DnsEnforcementMode::Primary => {}
        DnsEnforcementMode::StaticFallback => problems.push("the main DNS resolver failed; the basic website-only fallback is in use"),
        DnsEnforcementMode::FailOpen => problems.push("DNS enforcement failed and normal DNS was restored so the internet keeps working"),
        _ => problems.push("DNS enforcement is not working"),
    }
    if e.firewall_active != Some(true) && e.dns_mode == DnsEnforcementMode::Primary {
        problems.push("the DNS firewall rules are not in place");
    }
    if e.browser_policy_active != Some(true) {
        problems.push("browser policy is not in place");
    }
    if e.covered_browsers.is_empty() {
        problems.push("no Chromium-based browser found, so only DNS blocking applies");
    }
    if !e.block_page_running {
        problems.push("the block-page server is down, so address-bar keyword blocking is off");
    }
    if problems.is_empty() {
        (true, "Healthy. Every layer is working.".into())
    } else {
        (false, format!("Degraded: {}.", problems.join("; ")))
    }
}

fn dns_mode_text(mode: &DnsEnforcementMode) -> &'static str {
    match mode {
        DnsEnforcementMode::Inactive => "off (no lock)",
        DnsEnforcementMode::Primary => "all DNS goes through MindGate's resolver",
        DnsEnforcementMode::StaticFallback => "basic fallback resolver (websites only)",
        DnsEnforcementMode::FailOpen => "FAILED OPEN: normal DNS restored",
        DnsEnforcementMode::Unavailable => "not working",
    }
}

async fn run_status() -> Result<()> {
    let status = match fetch_status().await {
        Ok(status) => status,
        Err(error) => {
            println!("{}", theme::err("MindGate's service is not running."));
            print_offline_status();
            return Err(error);
        }
    };
    println!("{}", theme::title("MindGate status"));
    if status.lock.locked {
        let (_, end_text) = local_end(status.lock.remaining_ms);
        println!(
            "Lock:      {}  {} left (ends {})",
            theme::err("LOCKED"),
            format_duration_ms(status.lock.remaining_ms),
            end_text
        );
    } else {
        println!("Lock:      {}", theme::ok("not locked"));
    }
    let rules = fetch_rules().await.unwrap_or_default();
    let count = |kind: RuleKind| rules.iter().filter(|r| r.kind == kind).count();
    println!(
        "Blocking:  {} websites, {} pages, {} keywords",
        count(RuleKind::Domain),
        count(RuleKind::Path),
        count(RuleKind::Keyword)
    );
    for rule in rules.iter().take(8) {
        println!("             {:<8} {}", kind_label(&rule.kind), rule.value);
    }
    if rules.len() > 8 {
        println!("             ... and {} more (see `mg blocklist`)", rules.len() - 8);
    }
    let e = &status.enforcement;
    if e.covered_browsers.is_empty() {
        println!("Browsers:  {}", if e.active_lock { theme::warn("none covered") } else { theme::dim("covered while a lock runs") });
    } else {
        println!("Browsers:  {}", e.covered_browsers.join(", "));
    }
    println!("DNS:       {}", dns_mode_text(&e.dns_mode));
    let (healthy, summary) = health_summary(&status);
    println!("Health:    {}", if healthy { theme::ok(&summary) } else { theme::warn(&summary) });
    println!("{}", theme::dim(&format!("mindgated {}", status.version)));
    Ok(())
}

/// Best-effort status from the world-readable state files when the daemon
/// cannot be reached.
fn print_offline_status() {
    if let Ok(Some(record)) = mindgate_common::read_lock_record() {
        if record.locked {
            println!(
                "{}",
                theme::warn(&format!(
                    "A lock was running with about {} left when MindGate last saved. It continues when the service is back.",
                    format_duration_ms(record.remaining_ms)
                ))
            );
        }
    }
}

/// Exit 0 if locked, 1 if not. If the daemon cannot be reached, fall back to
/// the saved lock file, counting the time since it was last saved, so a dead
/// daemon can neither hide a lock nor trap someone after it has ended.
async fn run_is_locked() -> Result<()> {
    let locked = match fetch_status().await {
        Ok(status) => status.lock.locked,
        Err(_) => match mindgate_common::read_lock_record() {
            Ok(Some(record)) if record.locked => {
                let elapsed = mindgate_common::now_ms().saturating_sub(record.checkpoint_wall_ms);
                record.remaining_ms.saturating_sub(elapsed) > 0
            }
            _ => false,
        },
    };
    if locked {
        eprintln!("MindGate has a lock running, so this is refused until the lock ends. See `mg status`.");
        std::process::exit(0);
    }
    std::process::exit(1);
}

// ---------- logs ----------

async fn run_logs(lines: usize) -> Result<()> {
    let lines = match request(Request::Logs { max: lines }).await? {
        Response::Logs { lines } => lines,
        Response::Error { message } => anyhow::bail!("{message}"),
        _ => anyhow::bail!("Unexpected response from MindGate"),
    };
    if lines.is_empty() {
        println!("Nothing logged yet.");
    }
    for line in &lines {
        let mut parts = line.splitn(4, '\t');
        let (time, layer, event, detail) = (
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
        );
        let layer_text = match layer {
            "dns" => "DNS",
            "dns-static" => "DNS (fallback)",
            "address-bar" => "address bar",
            "tamper" => "tamper",
            other => other,
        };
        println!("{time} UTC  [{layer_text}] {event}: {detail}");
    }
    println!(
        "{}",
        theme::dim("Times are UTC. Blocks made silently by the browser's own URL list (paths and pages) cannot be logged.")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mindgate_common::{V2EnforcementStatus, V2LockState};

    fn status(e: V2EnforcementStatus) -> StatusInfo {
        StatusInfo {
            daemon_running: true,
            version: "2.0.0".into(),
            lock: V2LockState { locked: e.active_lock, unlock_at_ms: None, remaining_ms: 1000, trial_used: true },
            enforcement: e,
            rule_count: 1,
        }
    }

    #[test]
    fn add_accepts_explicit_rule_kind() {
        let cli = Cli::try_parse_from(["mg", "add", "some words", "--as", "keyword"]).unwrap();
        assert!(matches!(cli.command, Commands::Add { kind: Some(AddRuleKind::Keyword), .. }));
    }

    #[test]
    fn confirmation_only_accepts_yes() {
        assert!(confirmation_accepted("y\n") && confirmation_accepted(" YES "));
        assert!(!confirmation_accepted("no\n") && !confirmation_accepted("\n"));
    }

    #[test]
    fn rule_validation() {
        assert!(validate_rule(&Rule::detect_as("ab", RuleKind::Keyword)).is_err());
        assert!(validate_rule(&Rule::detect("porn")).is_ok());
        assert!(validate_rule(&Rule::detect_as("example.com", RuleKind::Path)).is_err());
        assert!(validate_rule(&Rule::detect("r/foo")).is_ok());
        assert!(validate_rule(&Rule::detect("example.com")).is_ok());
        assert!(validate_rule(&Rule::detect_as("localhost", RuleKind::Domain)).is_err());
    }

    #[test]
    fn subreddit_shortcut_and_urls_are_detected() {
        assert_eq!(Rule::detect("r/foo").value, "reddit.com/r/foo");
        assert_eq!(Rule::detect("https://www.site.com/videos/").kind, RuleKind::Path);
        assert_eq!(Rule::detect("www.Example.com").value, "example.com");
    }

    #[test]
    fn lock_durations() {
        assert_eq!(lock_duration_ms("25m").unwrap(), 25 * 60_000);
        assert_eq!(lock_duration_ms("1d12h").unwrap(), 36 * 3_600_000);
        assert_eq!(lock_duration_ms("7d").unwrap(), MAX_LOCK_MS);
        assert!(lock_duration_ms("8d").is_err());
        assert!(lock_duration_ms("2w").is_err());
        assert!(lock_duration_ms("forever").is_err());
        assert!(lock_duration_ms("0m").is_err());
    }

    #[test]
    fn export_import_round_trip() {
        let rules = vec![
            Rule::detect("example.com"),
            Rule::detect("r/foo"),
            Rule::detect_as("porn hub", RuleKind::Keyword),
        ];
        let (back, skipped) = parse_import(&export_text(&rules));
        assert!(skipped.is_empty());
        assert_eq!(back, rules);
        let (rules, skipped) = parse_import("# c\n\nab\nfoo.com\nfoo.com\n");
        assert_eq!(rules.len(), 1);
        assert_eq!(skipped.len(), 1);
    }

    #[test]
    fn health_reports_each_failure() {
        let base = V2EnforcementStatus {
            active_lock: true,
            dns_mode: DnsEnforcementMode::Primary,
            firewall_active: Some(true),
            browser_policy_active: Some(true),
            block_page_running: true,
            covered_browsers: vec!["Chromium".into()],
            url_entries: 1,
        };
        assert!(health_summary(&status(base.clone())).0);
        let mut bad = base.clone();
        bad.dns_mode = DnsEnforcementMode::StaticFallback;
        bad.block_page_running = false;
        let (ok, text) = health_summary(&status(bad));
        assert!(!ok && text.contains("fallback") && text.contains("block-page"));
        assert!(health_summary(&status(V2EnforcementStatus::default())).0);
    }

    #[test]
    fn url_entry_count_ignores_keywords() {
        assert_eq!(url_entry_count(&[Rule::detect("a.com"), Rule::detect("porn")]), 1);
    }
}
