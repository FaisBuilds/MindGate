use crate::dns::{self, ResolverHealth};
use anyhow::{Context, Result};
use mindgate_common::{
    load_blocklist, now_ms, read_v2_lock_state, DnsEnforcementMode, Rule, RuleKind,
    V2EnforcementStatus,
};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;

const CHECK_INTERVAL: Duration = Duration::from_secs(3);

pub fn spawn(status: Arc<RwLock<V2EnforcementStatus>>) {
    let resolvers = dns::spawn();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(CHECK_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            if let Err(error) = sync_once(&resolvers, &status).await {
                tracing::warn!(error = %error, "v2 enforcement sync failed");
            }
        }
    });
}

async fn sync_once(
    resolvers: &ResolverHealth,
    status: &Arc<RwLock<V2EnforcementStatus>>,
) -> Result<()> {
    let lock = read_v2_lock_state().with_context(|| "failed to read v2 lock state")?;
    let active = lock
        .as_ref()
        .is_some_and(|state| state.locked && state.unlock_at_ms.is_none_or(|at| at > now_ms()));

    if !active {
        let policy_error = remove_browser_policy().err();
        let firewall_result = remove_nftables_rules();
        if let Err(error) = firewall_result {
            *status.write().await = V2EnforcementStatus {
                active_lock: false,
                dns_mode: DnsEnforcementMode::Unavailable,
                firewall_active: firewall_table_active(),
            };
            if let Some(policy_error) = policy_error {
                return Err(error).context(format!(
                    "failed to remove DNS firewall rules; also failed to remove Chromium policy: {policy_error:#}"
                ));
            }
            return Err(error).context("failed to remove v2 DNS firewall rules");
        }
        if let Some(error) = policy_error {
            *status.write().await = V2EnforcementStatus {
                active_lock: false,
                dns_mode: DnsEnforcementMode::Unavailable,
                firewall_active: Some(false),
            };
            return Err(error).context("failed to remove v2 Chromium policy");
        }
        *status.write().await = V2EnforcementStatus {
            active_lock: false,
            dns_mode: DnsEnforcementMode::Inactive,
            firewall_active: Some(false),
        };
        return Ok(());
    }

    let rules = match load_blocklist() {
        Ok(rules) => rules,
        Err(error) => {
            *status.write().await = V2EnforcementStatus {
                active_lock: true,
                dns_mode: DnsEnforcementMode::Unavailable,
                firewall_active: firewall_table_active(),
            };
            return Err(error).context("failed to load v2 blocklist");
        }
    };
    if let Err(error) = write_browser_policy(&rules) {
        *status.write().await = V2EnforcementStatus {
            active_lock: true,
            dns_mode: DnsEnforcementMode::Unavailable,
            firewall_active: firewall_table_active(),
        };
        return Err(error).context("failed to write v2 Chromium policy");
    }

    let primary_healthy = resolvers.primary_healthy().await;
    let fallback_healthy = resolvers.fallback_healthy().await;
    let selected = if primary_healthy {
        Some((dns::PRIMARY_PORT, DnsEnforcementMode::Primary))
    } else if fallback_healthy {
        tracing::error!("primary DNS resolver failed; switching to static domain-only fallback");
        Some((dns::FALLBACK_PORT, DnsEnforcementMode::StaticFallback))
    } else {
        tracing::error!(
            "both DNS resolvers failed; restoring normal DNS to avoid taking the network offline"
        );
        match remove_nftables_rules() {
            Ok(()) => {
                *status.write().await = V2EnforcementStatus {
                    active_lock: true,
                    dns_mode: DnsEnforcementMode::FailOpen,
                    firewall_active: Some(false),
                };
                return Ok(());
            }
            Err(error) => {
                *status.write().await = V2EnforcementStatus {
                    active_lock: true,
                    dns_mode: DnsEnforcementMode::Unavailable,
                    firewall_active: firewall_table_active(),
                };
                return Err(error).context("failed to restore normal DNS after resolver failure");
            }
        }
    };

    let (port, mode) = selected.expect("resolver selection is present");
    if let Err(error) = write_nftables_rules(port) {
        *status.write().await = V2EnforcementStatus {
            active_lock: true,
            dns_mode: DnsEnforcementMode::Unavailable,
            firewall_active: firewall_table_active(),
        };
        return Err(error).context("failed to apply DNS redirection and DoT firewall rules");
    }
    *status.write().await = V2EnforcementStatus {
        active_lock: true,
        dns_mode: mode,
        firewall_active: Some(true),
    };
    Ok(())
}

fn default_policy_dir() -> PathBuf {
    std::env::var("MINDGATE_POLICY_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/etc/opt/chrome/policies/managed"))
}

fn default_nftables_file() -> PathBuf {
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

fn write_browser_policy(rules: &[Rule]) -> Result<()> {
    let policy_dir = default_policy_dir();
    fs::create_dir_all(&policy_dir)?;

    let blocked_urls = rules
        .iter()
        .flat_map(chromium_url_patterns)
        .collect::<Vec<_>>();
    let policy = serde_json::json!({
        "URLBlocklist": blocked_urls,
        "DnsOverHttpsMode": "off",
    });

    fs::write(
        policy_dir.join("mindgate-v2.json"),
        serde_json::to_string_pretty(&policy)?,
    )?;
    Ok(())
}

fn chromium_url_patterns(rule: &Rule) -> Vec<String> {
    match rule.kind {
        RuleKind::Domain => {
            let domain = rule.value.trim().trim_start_matches("www.");
            if domain.is_empty() {
                Vec::new()
            } else {
                vec![format!("*://{domain}/*"), format!("*://*.{domain}/*")]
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
            let path = path.trim_start_matches('/');
            if domain.is_empty() || path.is_empty() {
                Vec::new()
            } else {
                vec![
                    format!("*://{domain}/{path}*"),
                    format!("*://*.{domain}/{path}*"),
                ]
            }
        }
        RuleKind::Keyword => Vec::new(),
    }
}

fn remove_browser_policy() -> Result<()> {
    let path = default_policy_dir().join("mindgate-v2.json");
    if path.exists() {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn write_nftables_rules(resolver_port: u16) -> Result<()> {
    let path = default_nftables_file();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let rules = dns::nft_rules(resolver_port);
    fs::write(&path, &rules)?;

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

fn remove_nftables_rules() -> Result<()> {
    let path = default_nftables_file();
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
    if path.exists() {
        fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_policy_covers_domains_and_paths_and_disables_doh() {
        let rules = vec![
            Rule {
                kind: RuleKind::Domain,
                value: "reddit.com".to_string(),
            },
            Rule {
                kind: RuleKind::Path,
                value: "reddit.com/r/foo".to_string(),
            },
            Rule {
                kind: RuleKind::Keyword,
                value: "porn".to_string(),
            },
        ];

        let dir = std::env::temp_dir().join("mindgate-policy-test");
        let old = std::env::var("MINDGATE_POLICY_DIR").ok();
        std::env::set_var("MINDGATE_POLICY_DIR", &dir);
        let result = write_browser_policy(&rules);
        std::env::remove_var("MINDGATE_POLICY_DIR");
        if let Some(value) = old {
            std::env::set_var("MINDGATE_POLICY_DIR", value);
        }

        assert!(result.is_ok());
        let file = fs::read_to_string(dir.join("mindgate-v2.json")).unwrap();
        assert!(file.contains("*://reddit.com/*"));
        assert!(file.contains("*://reddit.com/r/foo*"));
        assert!(file.contains("\"DnsOverHttpsMode\": \"off\""));
        assert!(!file.contains("porn"));
    }

    #[test]
    fn chromium_patterns_do_not_accept_keyword_rules() {
        assert!(chromium_url_patterns(&Rule {
            kind: RuleKind::Keyword,
            value: "adult".to_string()
        })
        .is_empty());
    }

    #[test]
    fn subreddit_shortcut_generates_reddit_path_policy() {
        let rule = Rule::detect("r/foo");
        assert_eq!(
            chromium_url_patterns(&rule),
            vec![
                "*://reddit.com/r/foo*".to_string(),
                "*://*.reddit.com/r/foo*".to_string()
            ]
        );
    }
}
