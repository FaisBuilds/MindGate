//! nftables enforcement for the v2 daemon — the "belt and suspenders" layer
//! from SCOPE-V2.
//!
//! While a lock is active this module manages a dedicated `ip mindgate`
//! nftables table with two independent layers:
//!
//! 1. **REDIRECT** (nat): outbound TCP to ports 80/443 is redirected to the
//!    local proxy, so every browser, every profile, and incognito windows are
//!    covered — enforcement sits below the browser entirely. SCOPE-V2 open
//!    question #1 is decided here as *system-wide 80/443 while a lock is
//!    active* (stated plainly in the proxy/daemon docs).
//! 2. **FALLBACK** (filter): every blocked domain is resolved to its IPs and
//!    each gets a `drop` rule, so even if the proxy process dies mid-lock the
//!    blocked targets stay unreachable until the watchdog restores the daemon.
//!
//! The daemon's own UID is excluded from REDIRECT (`meta skuid != <uid>`) so
//! the proxy's own upstream connections are never re-captured into a loop.
//! Other root-run processes bypass redirection too — a documented, deliberate
//! trade-off (root processes are not the audience, and PRIVACY.md says so).
//!
//! Everything shells out to the plain `nft` binary — no new dependencies.

use std::net::ToSocketAddrs;

/// Default proxy listen port, shared with proxy.rs / MINDGATE_PROXY_ADDRESS.
pub const DEFAULT_PROXY_PORT: u16 = 8080;

fn nft(args: &[&str]) -> std::io::Result<(bool, String)> {
    let out = std::process::Command::new("nft").args(args).output()?;
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    Ok((out.status.success(), stderr))
}

fn run_ok(args: &[&str]) -> bool {
    nft(args).map(|(ok, _)| ok).unwrap_or(false)
}

/// Is `nft` installed at all?
pub fn nft_available() -> bool {
    run_ok(&["list", "tables"])
}

/// `add` commands on already-existing objects fail with "File exists"; that
/// is the idempotent path, not an error.
fn is_exists_err(stderr: &str) -> bool {
    stderr.contains("File exists")
}

fn add_table() -> bool {
    if run_ok(&["add", "table", "ip", "mindgate"]) {
        return true;
    }
    let table_present = run_ok(&["list", "table", "ip", "mindgate"]);
    table_present
}

fn add_chain(name: &str, definition: &str) -> bool {
    if run_ok(&["add", "chain", "ip", "mindgate", name, definition]) {
        return true;
    }
    // Chain already exists → acceptable.
    run_ok(&["list", "chain", "ip", "mindgate", name])
}

fn add_rule(args: &[&str]) -> bool {
    if run_ok(args) {
        return true;
    }
    // Duplicate rule → already installed (idempotent).
    let (ok, err) = nft(args).unwrap_or((false, String::new()));
    ok || is_exists_err(&err)
}

/// Extracts the port from a `host:port` address string (the daemon reads the
/// same env var the proxy binds to).
pub fn proxy_port_from_address(address: &str) -> u16 {
    address
        .rsplit_once(':')
        .and_then(|(_, port)| port.parse().ok())
        .unwrap_or(DEFAULT_PROXY_PORT)
}

/// Creates the table and all four chains (idempotent).
fn ensure_table() -> bool {
    if !add_table() {
        return false;
    }
    add_chain(
        "redirect",
        "'{ type nat hook prerouting priority 0; policy accept; }'",
    ) && add_chain(
        "redirect_out",
        "'{ type nat hook output priority 0; policy accept; }'",
    ) && add_chain(
        "fallback",
        "'{ type filter hook forward priority 0; policy accept; }'",
    ) && add_chain(
        "fallback_out",
        "'{ type filter hook output priority 0; policy accept; }'",
    )
}

/// Installs the REDIRECT rules in both nat chains (prerouting for routed
/// traffic, output for locally-originated browser traffic). The daemon's own
/// UID is excluded from the output hook so the proxy's upstream connections
/// are never re-captured into a feedback loop.
pub fn install_redirect(proxy_address: &str) -> bool {
    let port = proxy_port_from_address(proxy_address);
    let skuid = unsafe { libc::geteuid() };
    if !ensure_table() {
        return false;
    }
    let dest = format!("127.0.0.1:{port}");
    let skuid_s = skuid.to_string();

    let prerouting = add_rule(&[
        "add", "rule", "ip", "mindgate", "redirect",
        "tcp", "dport", "{ 80, 443 }",
        "redirect", "to", dest.as_str(),
    ]);
    let output = add_rule(&[
        "add", "rule", "ip", "mindgate", "redirect_out",
        "meta", "skuid", "!=", skuid_s.as_str(),
        "tcp", "dport", "{ 80, 443 }",
        "redirect", "to", dest.as_str(),
    ]);
    prerouting && output
}

/// Resolves every blocked domain to its IPv4 addresses and installs `drop`
/// rules in both filter chains — the layer that keeps targets unreachable
/// even if the proxy process itself is killed mid-lock.
///
/// Returns the domains that could not be resolved (so callers can log or
/// retry; unresolvable domains remain proxy-enforced only).
pub fn install_fallback(domains: &[String]) -> Vec<String> {
    if domains.is_empty() {
        return Vec::new();
    }
    if !ensure_table() {
        return domains.to_vec();
    }

    let mut unresolved = Vec::new();
    for domain in domains {
        let d = domain.trim_matches('/').to_ascii_lowercase();
        if d.is_empty() {
            continue;
        }
        let ips: Vec<std::net::IpAddr> = match (d.as_str(), 443).to_socket_addrs() {
            Ok(addrs) => addrs
                .filter_map(|addr| match addr.ip() {
                    std::net::IpAddr::V4(_) => Some(addr.ip()),
                    std::net::IpAddr::V6(_) => None,
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        if ips.is_empty() {
            unresolved.push(domain.clone());
            continue;
        }
        for ip in &ips {
            let ip_s = ip.to_string();
            add_rule(&[
                "add", "rule", "ip", "mindgate", "fallback",
                "ip", "daddr", ip_s.as_str(), "drop",
            ]);
            add_rule(&[
                "add", "rule", "ip", "mindgate", "fallback_out",
                "ip", "daddr", ip_s.as_str(), "drop",
            ]);
        }
    }
    unresolved
}

/// Removes the entire `mindgate` table — every redirect and fallback rule —
/// atomically. Success when the table was deleted *or* was already absent.
pub fn clear() -> bool {
    if run_ok(&["delete", "table", "ip", "mindgate"]) {
        return true;
    }
    // Table absent == already cleared.
    !run_ok(&["list", "table", "ip", "mindgate"])
}

/// Is the `mindgate` table currently installed? Used by `doctor`/`status`.
pub fn table_active() -> bool {
    run_ok(&["list", "table", "ip", "mindgate"])
}

#[cfg(test)]
mod tests {
    use super::proxy_port_from_address;

    #[test]
    fn parses_proxy_port() {
        assert_eq!(proxy_port_from_address("127.0.0.1:8080"), 8080);
        assert_eq!(proxy_port_from_address("127.0.0.1:3128"), 3128);
        assert_eq!(proxy_port_from_address("garbage"), 8080); // default
    }
}