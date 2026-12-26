use crate::fsutil;
use crate::paths::Paths;
use crate::sudo_window;
use anyhow::{bail, Context, Result};
use std::fs;
use std::process::{Command, Stdio};

pub const NFT_TABLE_NAME: &str = "gauntlet";
const DEFAULT_NOBODY_UID: u32 = 65534;

pub fn is_nft_installed(paths: &Paths) -> bool {
    paths.skip_nft_cmds || paths.nft_bin.is_file()
}

/// Render the dedicated `table inet gauntlet` nftables ruleset from structured
/// values (SEC-3). Never calls `flush ruleset` and never touches other tables
/// so it coexists cleanly with `ufw` and Docker.
///
/// - Redirects all outgoing IPv4 & IPv6 UDP/TCP port 53 traffic to the local
///   resolver (`:53`), exempting only loopback (`lo`) and `gauntlet-dnsmasq`'s
///   own UID (`nobody`) so upstream forwarding never loops.
/// - Drops all outgoing IPv4 & IPv6 TCP/UDP port 853 (DNS-over-TLS).
pub fn render_ruleset(dnsmasq_uid: u32) -> String {
    format!(
        "# Managed by Gauntlet during an active window. Do not edit by hand.\n\
         table inet {NFT_TABLE_NAME}\n\
         delete table inet {NFT_TABLE_NAME}\n\
         table inet {NFT_TABLE_NAME} {{\n\
         \tchain dns_redirect {{\n\
         \t\ttype nat hook output priority dstnat; policy accept;\n\
         \t\toifname \"lo\" return\n\
         \t\tmeta skuid {dnsmasq_uid} return\n\
         \t\tmeta l4proto {{ udp, tcp }} th dport 53 redirect to :53\n\
         \t}}\n\
         \n\
         \tchain dot_drop {{\n\
         \t\ttype filter hook output priority filter; policy accept;\n\
         \t\tmeta l4proto {{ udp, tcp }} th dport 853 drop\n\
         \t}}\n\
         }}\n"
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirewallApplyOutcome {
    Active,
    Unavailable(String),
}

/// Atomically install `table inet gauntlet` during an active window (idempotent).
pub fn apply_window_start(paths: &Paths) -> Result<FirewallApplyOutcome> {
    if !is_nft_installed(paths) {
        return Ok(FirewallApplyOutcome::Unavailable(format!(
            "off — {} not found (install `nftables`)",
            paths.nft_bin.display()
        )));
    }

    let dnsmasq_uid = sudo_window::lookup_uid(&paths.passwd_file, "nobody")
        .unwrap_or(DEFAULT_NOBODY_UID);
    let rendered = render_ruleset(dnsmasq_uid);
    let ruleset_path = paths.nft_ruleset_file();
    fsutil::atomic_write(&ruleset_path, rendered.as_bytes(), 0o600, 0o700)?;

    if !paths.skip_nft_cmds {
        // Validate syntax first before applying atomically.
        let check = Command::new(&paths.nft_bin)
            .args(["-c", "-f"])
            .arg(&ruleset_path)
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("failed to run {} -c", paths.nft_bin.display()))?;
        if !check.status.success() {
            let stderr = String::from_utf8_lossy(&check.stderr);
            return Ok(FirewallApplyOutcome::Unavailable(format!(
                "off — nftables syntax check failed ({})",
                stderr.trim()
            )));
        }

        let apply = Command::new(&paths.nft_bin)
            .args(["-f"])
            .arg(&ruleset_path)
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("failed to run {} -f", paths.nft_bin.display()))?;
        if !apply.status.success() {
            let stderr = String::from_utf8_lossy(&apply.stderr);
            bail!("nftables apply failed: {}", stderr.trim());
        }
    }

    Ok(FirewallApplyOutcome::Active)
}

/// Remove ONLY `table inet gauntlet` outside a window or on fail-open / recover.
/// Leaves every other nftables table (ufw, Docker, etc.) untouched. Idempotent.
pub fn apply_window_end(paths: &Paths) -> Result<bool> {
    let mut removed = false;

    if !paths.skip_nft_cmds && paths.nft_bin.is_file() && table_exists(paths) {
        let out = Command::new(&paths.nft_bin)
            .args(["delete", "table", "inet", NFT_TABLE_NAME])
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("failed to delete table inet {NFT_TABLE_NAME}"))?;
        if out.status.success() {
            removed = true;
        }
    }

    let ruleset_path = paths.nft_ruleset_file();
    if ruleset_path.exists() {
        fs::remove_file(&ruleset_path)
            .with_context(|| format!("failed to remove {}", ruleset_path.display()))?;
        removed = true;
    }

    Ok(removed)
}

pub fn table_exists(paths: &Paths) -> bool {
    if paths.skip_nft_cmds {
        return paths.nft_ruleset_file().exists();
    }
    Command::new(&paths.nft_bin)
        .args(["list", "table", "inet", NFT_TABLE_NAME])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn renders_dedicated_inet_table_without_flushing_ruleset() {
        let rules = render_ruleset(65534);
        assert!(rules.contains("table inet gauntlet"));
        assert!(!rules.contains("flush ruleset"));
        assert!(rules.contains("meta skuid 65534 return"));
        assert!(rules.contains("oifname \"lo\" return"));
        assert!(rules.contains("th dport 53 redirect to :53"));
        assert!(rules.contains("th dport 853 drop"));
    }

    #[test]
    fn firewall_start_and_end_writes_and_removes_ruleset_file() {
        let dir = tempdir().unwrap();
        let paths = Paths::for_test(dir.path());
        assert_eq!(apply_window_start(&paths).unwrap(), FirewallApplyOutcome::Active);
        assert!(paths.nft_ruleset_file().exists());
        assert!(apply_window_end(&paths).unwrap());
        assert!(!paths.nft_ruleset_file().exists());
    }
}
