//! Enforcement loop: every few seconds, while a lock is running, make sure
//! the DNS firewall, the Chromium policy files and MindGate's own files are
//! in force and repair anything that was removed or edited (logged, never
//! punished). When the lock ends, remove everything.

use crate::dns::{self, ResolverHealth};
use crate::{blockpage, fsutil, lock, logbook, notify, rules};
use anyhow::{Context, Result};
use mindgate_common::{
    now_ms, DnsEnforcementMode, Rule, RuleKind, V2EnforcementStatus, CHROMIUM_URL_LIMIT,
};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;

const CHECK_INTERVAL: Duration = Duration::from_secs(3);
const POLICY_FILE: &str = "mindgate-v2.json";
const PATH_RULE_LIMIT: usize = 1000;

/// (browser, managed-policy directory, executables that show it is installed)
const BROWSERS: &[(&str, &str, &[&str])] = &[
    (
        "Google Chrome",
        "/etc/opt/chrome/policies/managed",
        &["google-chrome", "google-chrome-stable"],
    ),
    (
        "Chromium",
        "/etc/chromium/policies/managed",
        &["chromium", "chromium-browser"],
    ),
    (
        "Brave",
        "/etc/brave/policies/managed",
        &["brave-browser", "brave"],
    ),
    (
        "Microsoft Edge",
        "/etc/opt/edge/policies/managed",
        &["microsoft-edge", "microsoft-edge-stable"],
    ),
];

/// MindGate's own files, made immutable during a lock as a speed bump.
const OWN_FILES: &[&str] = &[
    "/usr/bin/mg",
    "/usr/sbin/mindgated",
    "/usr/lib/systemd/system/mindgated.service",
    "/usr/lib/systemd/system/mindgate-watchdog.service",
    "/usr/lib/systemd/system/mindgate-repair.service",
    "/usr/lib/systemd/system/mindgate-repair.path",
    "/usr/share/mindgate/mindgate-watchdog.sh",
    "/etc/apt/apt.conf.d/99mindgate",
];

fn protect_own_files(active: bool) {
    for path in OWN_FILES {
        fsutil::set_immutable(std::path::Path::new(path), active);
    }
}

#[derive(Default)]
struct Enforcer {
    /// We have installed enforcement at least once this lock, so a missing
    /// piece now means tampering rather than a first install.
    installed: bool,
    was_active: bool,
    /// Immutable flags have been cleared since the last lock ended (also
    /// covers a lock that ended while the daemon was down).
    files_released: bool,
}

pub fn spawn(status: Arc<RwLock<V2EnforcementStatus>>, block_page: Arc<AtomicBool>) {
    let resolvers = dns::spawn();
    blockpage::spawn(block_page.clone());
    tokio::spawn(async move {
        let mut enforcer = Enforcer::default();
        let mut interval = tokio::time::interval(CHECK_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut ticks = 0u64;
        loop {
            interval.tick().await;
            ticks += 1;
            lock::global().tick(&mut enforcer.was_active);
            rules::tick();
            if ticks % 1200 == 0 {
                logbook::prune();
            }
            let result = sync_once(&mut enforcer, &resolvers, &status, &block_page).await;
            if let Err(error) = result {
                tracing::warn!(error = %error, "enforcement sync failed");
            }
            // Only a healthy loop pings systemd's watchdog.
            notify::watchdog();
        }
    });
}

/// One-shot repair used by the systemd path unit and the apt hook: make sure
/// the daemon is running and, during a lock, that enforcement files exist.
pub async fn repair_once() -> Result<()> {
    lock::init();
    rules::init();
    if !lock::global().is_active() {
        return Ok(());
    }
    if !Command::new("systemctl")
        .args(["is-active", "--quiet", "mindgated.service"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        logbook::record("tamper", "repaired", "mindgated was not running; started it");
        let _ = Command::new("systemctl").args(["start", "mindgated.service"]).status();
    }
    let resolvers = ResolverHealth::external();
    let status = Arc::new(RwLock::new(V2EnforcementStatus::default()));
    let running = Arc::new(AtomicBool::new(true));
    let mut enforcer = Enforcer {
        installed: true,
        was_active: true,
        files_released: false,
    };
    sync_once(&mut enforcer, &resolvers, &status, &running).await
}

async fn set_status(status: &Arc<RwLock<V2EnforcementStatus>>, value: V2EnforcementStatus) {
    *status.write().await = value;
}

async fn sync_once(
    enforcer: &mut Enforcer,
    resolvers: &ResolverHealth,
    status: &Arc<RwLock<V2EnforcementStatus>>,
    block_page: &Arc<AtomicBool>,
) -> Result<()> {
    let block_page_running = block_page.load(Ordering::Acquire);

    if !lock::global().is_active() {
        if !enforcer.files_released {
            protect_own_files(false);
            enforcer.files_released = true;
        }
        enforcer.installed = false;
        let policy_error = remove_browser_policy().err();
        let firewall_error = remove_nftables_rules().err();
        let failed = policy_error.is_some() || firewall_error.is_some();
        set_status(
            status,
            V2EnforcementStatus {
                active_lock: false,
                dns_mode: if failed {
                    DnsEnforcementMode::Unavailable
                } else {
                    DnsEnforcementMode::Inactive
                },
                firewall_active: firewall_table_active(),
                browser_policy_active: Some(false),
                block_page_running,
                covered_browsers: Vec::new(),
                url_entries: 0,
            },
        )
        .await;
        if let Some(error) = firewall_error.or(policy_error) {
            return Err(error).context("could not remove enforcement after the lock ended");
        }
        return Ok(());
    }

    let rules = rules::snapshot();
    let (policy_ok, covered, url_entries) =
        match write_browser_policy(&rules, block_page_running, enforcer.installed) {
            Ok(result) => result,
            Err(error) => {
                set_status(
                    status,
                    V2EnforcementStatus {
                        active_lock: true,
                        dns_mode: DnsEnforcementMode::Unavailable,
                        firewall_active: firewall_table_active(),
                        browser_policy_active: Some(false),
                        block_page_running,
                        covered_browsers: Vec::new(),
                        url_entries: 0,
                    },
                )
                .await;
                return Err(error).context("failed to write Chromium policy");
            }
        };

    let (port, mode) = if resolvers.primary_healthy().await {
        (dns::PRIMARY_PORT, DnsEnforcementMode::Primary)
    } else if resolvers.fallback_healthy().await {
        tracing::error!("primary DNS resolver failed; using the static domain-only fallback");
        logbook::record("daemon", "dns-fallback", "primary resolver failed; static fallback in use");
        (dns::FALLBACK_PORT, DnsEnforcementMode::StaticFallback)
    } else {
        tracing::error!("both DNS resolvers failed; restoring normal DNS so the network stays up");
        logbook::record("daemon", "dns-fail-open", "BOTH resolvers failed; normal DNS restored");
        let result = remove_nftables_rules();
        set_status(
            status,
            V2EnforcementStatus {
                active_lock: true,
                dns_mode: if result.is_ok() {
                    DnsEnforcementMode::FailOpen
                } else {
                    DnsEnforcementMode::Unavailable
                },
                firewall_active: firewall_table_active(),
                browser_policy_active: Some(policy_ok),
                block_page_running,
                covered_browsers: covered,
                url_entries,
            },
        )
        .await;
        return result.context("failed to restore normal DNS after resolver failure");
    };

    let firewall_ok = firewall_matches(port);
    if !firewall_ok {
        if enforcer.installed {
            logbook::record("tamper", "repaired", "DNS firewall rules were removed or changed; restored");
        }
        if let Err(error) = write_nftables_rules(port) {
            set_status(
                status,
                V2EnforcementStatus {
                    active_lock: true,
                    dns_mode: DnsEnforcementMode::Unavailable,
                    firewall_active: firewall_table_active(),
                    browser_policy_active: Some(policy_ok),
                    block_page_running,
                    covered_browsers: covered,
                    url_entries,
                },
            )
            .await;
            return Err(error).context("failed to apply DNS redirection and DoT firewall rules");
        }
    } else {
        ensure_nft_file(port);
    }
    if !enforcer.installed {
        protect_own_files(true);
    }
    enforcer.files_released = false;
    enforcer.installed = true;
    set_status(
        status,
        V2EnforcementStatus {
            active_lock: true,
            dns_mode: mode,
            firewall_active: Some(true),
            browser_policy_active: Some(policy_ok),
            block_page_running,
            covered_browsers: covered,
            url_entries,
        },
    )
    .await;
    Ok(())
}

fn nftables_file() -> PathBuf {
    std::env::var("MINDGATE_NFTABLES_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/etc/nftables.d/mindgate-v2.nft"))
}

fn firewall_table_active() -> Option<bool> {
    Command::new("nft")
        .args(["list", "table", "inet", "mindgate"])
        .output()
        .ok()
        .map(|output| output.status.success())
}

/// Is the live ruleset exactly what we would install for `port`?
fn firewall_matches(port: u16) -> bool {
    let Ok(output) = Command::new("nft")
        .args(["list", "table", "inet", "mindgate"])
        .output()
    else {
        return false;
    };
    output.status.success() && dns::ruleset_is_current(&String::from_utf8_lossy(&output.stdout), port)
}

fn ensure_nft_file(port: u16) {
    let path = nftables_file();
    let wanted = dns::nft_rules(port);
    if fs::read_to_string(&path).map(|c| c != wanted).unwrap_or(true) {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fsutil::write_protected(&path, wanted.as_bytes(), true);
        logbook::record("tamper", "repaired", "nftables rules file was missing or edited; restored");
    }
}

/// Managed-policy directories to write to. `MINDGATE_POLICY_DIR` (tests)
/// overrides the whole list.
fn policy_targets() -> Vec<(String, PathBuf)> {
    if let Ok(dir) = std::env::var("MINDGATE_POLICY_DIR") {
        return vec![("Test browser".to_string(), PathBuf::from(dir))];
    }
    BROWSERS
        .iter()
        .filter(|(_, dir, bins)| {
            std::path::Path::new(dir).exists() || bins.iter().any(|b| which(b))
        })
        .map(|(name, dir, _)| (name.to_string(), PathBuf::from(dir)))
        .collect()
}

fn which(bin: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths)
                .chain(["/usr/bin", "/usr/local/bin", "/opt/google/chrome", "/snap/bin"].map(PathBuf::from))
                .any(|dir| dir.join(bin).is_file())
        })
        .unwrap_or(false)
}

/// Chromium URLBlocklist patterns for the whole list, capped at the
/// browser's 1,000-entry limit.
pub fn url_blocklist(rules: &[Rule]) -> Vec<String> {
    let mut urls: Vec<String> = rules.iter().flat_map(chromium_url_patterns).collect();
    urls.dedup();
    if urls.len() > CHROMIUM_URL_LIMIT {
        tracing::error!(entries = urls.len(), "more URL rules than Chromium accepts; extra rules are enforced by DNS only");
        urls.truncate(CHROMIUM_URL_LIMIT);
    }
    urls
}

fn path_extension_id() -> Result<String> {
    let id = std::env::var("MINDGATE_PATH_EXTENSION_ID")
        .or_else(|_| fs::read_to_string("/usr/share/mindgate/path-blocker.id"))
        .context("MindGate's Chromium path-blocker extension is not installed")?;
    let id = id.trim();
    if id.len() != 32 || !id.bytes().all(|byte| (b'a'..=b'p').contains(&byte)) {
        anyhow::bail!("MindGate's Chromium path-blocker extension ID is invalid");
    }
    Ok(id.to_string())
}

pub fn browser_policy(
    rules: &[Rule],
    with_search_provider: bool,
    extension_id: Option<&str>,
) -> serde_json::Value {
    let url_rules: Vec<Rule> = if extension_id.is_some() {
        rules
            .iter()
            .filter(|rule| rule.kind != RuleKind::Path)
            .cloned()
            .collect()
    } else {
        rules.to_vec()
    };
    let mut policy = serde_json::json!({
        "URLBlocklist": url_blocklist(&url_rules),
        "DnsOverHttpsMode": "off",
        "BuiltInDnsClientEnabled": false,
    });
    let paths: Vec<&str> = rules
        .iter()
        .filter(|rule| rule.kind == RuleKind::Path)
        .take(PATH_RULE_LIMIT)
        .map(|rule| rule.value.as_str())
        .collect();
    if let Some(extension_id) = extension_id.filter(|_| !paths.is_empty()) {
        policy.as_object_mut().unwrap().insert(
            "3rdparty".into(),
            serde_json::json!({
                "extensions": {
                    extension_id: {
                        "blockedPaths": paths
                    }
                }
            }),
        );
    }
    if with_search_provider {
        let map = policy.as_object_mut().unwrap();
        map.insert("DefaultSearchProviderEnabled".into(), true.into());
        map.insert("DefaultSearchProviderName".into(), "MindGate Search".into());
        map.insert("DefaultSearchProviderKeyword".into(), "mindgate".into());
        map.insert("DefaultSearchProviderSearchURL".into(), blockpage::policy_search_url().into());
    }
    policy
}

/// Write the policy into every browser directory. Returns whether every
/// write succeeded, the names of the covered browsers and the URL count.
fn write_browser_policy(
    rules: &[Rule],
    with_search_provider: bool,
    installed_before: bool,
) -> Result<(bool, Vec<String>, usize)> {
    let path_rule_count = rules
        .iter()
        .filter(|rule| rule.kind == RuleKind::Path)
        .count();
    if path_rule_count > PATH_RULE_LIMIT {
        tracing::error!(
            entries = path_rule_count,
            limit = PATH_RULE_LIMIT,
            "too many page rules for the MindGate browser component; extra rules are not enforced"
        );
    }
    let has_path_rules = rules.iter().any(|rule| rule.kind == RuleKind::Path);
    let extension_id = if has_path_rules {
        match path_extension_id() {
            Ok(id) => Some(id),
            Err(error) => {
                if installed_before {
                    logbook::record("browser", "path-blocker-unavailable", &format!("{error:#}"));
                } else {
                    tracing::error!(error = %error, "case-insensitive path blocker is unavailable");
                }
                None
            }
        }
    } else {
        None
    };
    let policy = browser_policy(rules, with_search_provider, extension_id.as_deref());
    let text = serde_json::to_string_pretty(&policy)?;
    let entries = policy["URLBlocklist"]
        .as_array()
        .map(|a| a.len())
        .unwrap_or(0);
    let mut covered = Vec::new();
    let mut all_ok = !(has_path_rules && extension_id.is_none());
    for (name, dir) in policy_targets() {
        let path = dir.join(POLICY_FILE);
        let current = fs::read_to_string(&path).ok();
        if current.as_deref() == Some(text.as_str()) {
            covered.push(name);
            continue;
        }
        if installed_before {
            logbook::record(
                "tamper",
                "repaired",
                &format!("{name} policy file was missing or edited; restored"),
            );
        }
        let write = fs::create_dir_all(&dir)
            .map_err(anyhow::Error::from)
            .and_then(|_| fsutil::write_protected(&path, text.as_bytes(), true));
        match write {
            Ok(()) => covered.push(name),
            Err(error) => {
                tracing::error!(error = %error, path = %path.display(), "could not write browser policy");
                all_ok = false;
            }
        }
    }
    Ok((all_ok, covered, entries))
}

fn chromium_url_patterns(rule: &Rule) -> Vec<String> {
    match rule.kind {
        RuleKind::Domain => {
            let domain = rule.value.trim().trim_start_matches("www.");
            if domain.is_empty() {
                Vec::new()
            } else {
                // `example.com` in Chromium's format already covers subdomains.
                vec![format!("{domain}")]
            }
        }
        RuleKind::Path => {
            let Some((domain, path)) = rule.value.trim().split_once('/') else {
                return Vec::new();
            };
            let domain = domain
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .trim_start_matches("www.");
            let path = path.trim_matches('/');
            if domain.is_empty() || path.is_empty() {
                Vec::new()
            } else {
                vec![format!("{domain}/{path}")]
            }
        }
        RuleKind::Keyword => Vec::new(),
    }
}

fn remove_browser_policy() -> Result<()> {
    let mut first_error = None;
    let mut dirs: Vec<PathBuf> = policy_targets().into_iter().map(|(_, d)| d).collect();
    dirs.extend(BROWSERS.iter().map(|(_, d, _)| PathBuf::from(d)));
    dirs.dedup();
    for dir in dirs {
        if let Err(error) = fsutil::remove_protected(&dir.join(POLICY_FILE)) {
            first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}

fn write_nftables_rules(resolver_port: u16) -> Result<()> {
    let path = nftables_file();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let rules = dns::nft_rules(resolver_port);
    fsutil::write_protected(&path, rules.as_bytes(), true)?;

    let mut child = Command::new("nft")
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .context("could not start nft; install nftables and run the daemon as root")?;
    child
        .stdin
        .take()
        .context("nft stdin was unavailable")?
        .write_all(rules.as_bytes())
        .context("could not send DNS firewall rules to nft")?;
    let result = child.wait().context("could not wait for nft")?;
    if !result.success() {
        anyhow::bail!("nft rejected the DNS enforcement rules (exit status {result})");
    }
    Ok(())
}

/// Remove our table (if any) and rules file. Does nothing, quietly, when
/// nothing of ours is installed.
pub fn remove_nftables_rules() -> Result<()> {
    let path = nftables_file();
    if firewall_table_active() == Some(true) {
        let mut child = Command::new("nft")
            .args(["-f", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .context("could not start nft while restoring normal DNS")?;
        child
            .stdin
            .take()
            .context("nft stdin was unavailable")?
            .write_all(b"destroy table inet mindgate\n")
            .context("could not remove DNS firewall table")?;
        let output = child.wait_with_output().context("could not wait for nft")?;
        if !output.status.success() {
            anyhow::bail!(
                "nft could not remove the DNS firewall table: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
    }
    fsutil::remove_protected(&path)?;
    let _ = now_ms();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(kind: RuleKind, value: &str) -> Rule {
        Rule {
            kind,
            value: value.to_string(),
        }
    }

    #[test]
    fn policy_covers_domains_paths_search_and_disables_doh() {
        let rules = vec![
            rule(RuleKind::Domain, "reddit.com"),
            rule(RuleKind::Path, "reddit.com/r/foo"),
            rule(RuleKind::Keyword, "porn"),
        ];
        let extension_id = "a".repeat(32);
        let policy = browser_policy(&rules, true, Some(&extension_id));
        let urls: Vec<&str> = policy["URLBlocklist"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(urls, vec!["reddit.com"]);
        assert_eq!(
            policy["3rdparty"]["extensions"][&extension_id]["blockedPaths"],
            serde_json::json!(["reddit.com/r/foo"])
        );
        assert_eq!(policy["DnsOverHttpsMode"], "off");
        assert_eq!(policy["DefaultSearchProviderEnabled"], true);
        assert!(policy["DefaultSearchProviderSearchURL"]
            .as_str()
            .unwrap()
            .starts_with("http://127.0.0.1:"));
        assert!(!policy.to_string().contains("porn"));
    }

    #[test]
    fn search_provider_is_left_alone_if_block_page_is_down() {
        let policy = browser_policy(&[], false, None);
        assert!(policy.get("DefaultSearchProviderEnabled").is_none());
    }

    #[test]
    fn keywords_never_become_url_patterns() {
        assert!(chromium_url_patterns(&rule(RuleKind::Keyword, "adult")).is_empty());
    }

    #[test]
    fn subreddit_shortcut_becomes_reddit_path() {
        let extension_id = "a".repeat(32);
        let policy = browser_policy(&[Rule::detect("r/foo")], false, Some(&extension_id));
        assert_eq!(
            policy["3rdparty"]["extensions"][&extension_id]["blockedPaths"],
            serde_json::json!(["reddit.com/r/foo"])
        );
        assert_eq!(
            chromium_url_patterns(&Rule::detect("r/foo")),
            vec!["reddit.com/r/foo".to_string()]
        );
        assert_eq!(
            browser_policy(&[Rule::detect("r/foo")], false, None)["URLBlocklist"],
            serde_json::json!(["reddit.com/r/foo"])
        );
    }

    #[test]
    fn url_list_is_capped_at_the_browser_limit() {
        let rules: Vec<Rule> = (0..1200)
            .map(|i| rule(RuleKind::Domain, &format!("site{i}.example")))
            .collect();
        assert_eq!(url_blocklist(&rules).len(), CHROMIUM_URL_LIMIT);
    }

    #[test]
    fn policy_files_are_written_and_tampering_is_repaired() {
        let _guard = crate::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("mg-policy-test-{}", std::process::id()));
        std::env::set_var("MINDGATE_POLICY_DIR", &dir);
        std::env::set_var("MINDGATE_NO_CHATTR", "1");
        std::env::set_var("MINDGATE_LOG", dir.join("events.log"));
        let extension_id = "a".repeat(32);
        std::env::set_var("MINDGATE_PATH_EXTENSION_ID", &extension_id);
        let rules = vec![
            rule(RuleKind::Domain, "example.com"),
            rule(RuleKind::Path, "reddit.com/r/askreddit"),
        ];
        let (ok, covered, entries) = write_browser_policy(&rules, true, false).unwrap();
        assert!(ok && entries == 1 && covered.len() == 1);
        let path = dir.join(POLICY_FILE);
        fs::write(&path, "{}").unwrap(); // tamper
        write_browser_policy(&rules, true, true).unwrap();
        let policy = fs::read_to_string(&path).unwrap();
        assert!(policy.contains("example.com"));
        assert!(policy.contains(&extension_id));
        assert!(policy.contains("reddit.com/r/askreddit"));
        assert!(fs::read_to_string(dir.join("events.log"))
            .unwrap()
            .contains("repaired"));
        remove_browser_policy().unwrap();
        assert!(!path.exists());
        std::env::remove_var("MINDGATE_PATH_EXTENSION_ID");
    }
}
