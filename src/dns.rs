use crate::domain;
use crate::fsutil;
use crate::paths::Paths;
use crate::systemd::DNSMASQ_SERVICE_NAME;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::net::UdpSocket;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

/// Firefox DoH canary domain: dnsmasq answers NXDOMAIN (`address=/domain/`).
pub const FIREFOX_DOH_CANARY: &str = "use-application-dns.net";

/// Well-known public DNS-over-HTTPS hostnames blocked during active windows (T10).
pub const PUBLIC_DOH_HOSTNAMES: &[&str] = &[
    "dns.google",
    "dns.google.com",
    "cloudflare-dns.com",
    "mozilla.cloudflare-dns.com",
    "one.one.one.one",
    "dns.quad9.net",
    "dns9.quad9.net",
    "dns10.quad9.net",
    "dns11.quad9.net",
    "doh.opendns.com",
    "dns.opendns.com",
    "dns.nextdns.io",
    "doh.cleanbrowsing.org",
    "dns.adguard.com",
    "dns.adguard-dns.com",
    "doh.mullvad.net",
    "dns.mullvad.net",
    "dns.controld.com",
    "doh.dns.sb",
    "dns.alidns.com",
    "doh.pub",
    "dns.switch.ch",
    "wikimedia-dns.org",
];

const RESOLVED_DROPIN_CONTENT: &str = "\
# Managed by Gauntlet during an active window.
[Resolve]
DNSStubListener=no
";

const GAUNTLET_RESOLV_CONF: &str = "\
# Managed by Gauntlet during an active window. Do not edit by hand.
nameserver 127.0.0.1
";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ResolvBackup {
    Symlink { target: String },
    RegularFile { content: String },
}

pub fn is_dnsmasq_installed(paths: &Paths) -> bool {
    paths.skip_dns_cmds || paths.dnsmasq_bin.is_file()
}

/// Render `/etc/gauntlet/dnsmasq.conf` strictly from validated domains (SEC-3).
/// Every domain rule is emitted as `address=/<domain>/#`, blocking the apex
/// domain and every subdomain at the DNS layer for all apps on the machine.
pub fn render_dnsmasq_conf(upstream_resolv: &Path, domains: &[String]) -> Result<String> {
    let mut validated = Vec::with_capacity(domains.len());
    for raw in domains {
        let dom = domain::validate_domain(raw)
            .map_err(|e| anyhow::anyhow!("invalid domain `{raw}` in config: {}", e.what))?;
        validated.push(dom);
    }
    validated.sort();
    validated.dedup();

    let mut out = String::new();
    out.push_str("# Managed by Gauntlet. Do not edit by hand.\n");
    out.push_str("port=53\n");
    out.push_str("listen-address=127.0.0.1\n");
    out.push_str("listen-address=::1\n");
    out.push_str("bind-interfaces\n");
    out.push_str("no-hosts\n");
    out.push_str("no-dhcp-interface=lo\n");
    out.push_str(&format!("resolv-file={}\n", upstream_resolv.display()));
    out.push_str("strict-order\n");
    out.push_str("cache-size=1000\n");

    // Firefox DoH canary: trailing slash with no `#` returns NXDOMAIN.
    out.push_str(&format!("address=/{FIREFOX_DOH_CANARY}/\n"));

    // Block well-known public DoH endpoints during active windows (T10).
    for doh_host in PUBLIC_DOH_HOSTNAMES {
        out.push_str(&format!("address=/{doh_host}/#\n"));
    }

    for dom in validated {
        out.push_str(&format!("address=/{dom}/#\n"));
    }

    Ok(out)
}

/// Probe `127.0.0.1:53` with a minimal standard DNS query for the Firefox DoH
/// canary (`use-application-dns.net`) and verify we receive a valid DNS reply.
/// Used by `gauntlet-enforce` to detect a dead/hung local resolver for the
/// 60-second fail-open safety net (PRD Feature 4).
pub fn probe_local_resolver(paths: &Paths) -> bool {
    if paths.skip_dns_cmds {
        return true;
    }
    let Ok(sock) = UdpSocket::bind("127.0.0.1:0") else {
        return false;
    };
    let _ = sock.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = sock.set_write_timeout(Some(Duration::from_millis(500)));

    // Minimal DNS query packet: TXID=0x4741 ("GA"), RD=1, QDCOUNT=1,
    // QNAME=use-application-dns.net, QTYPE=A (1), QCLASS=IN (1).
    let mut query: Vec<u8> = vec![
        0x47, 0x41, // ID
        0x01, 0x00, // Flags: standard query, RD=1
        0x00, 0x01, // QDCOUNT=1
        0x00, 0x00, // ANCOUNT=0
        0x00, 0x00, // NSCOUNT=0
        0x00, 0x00, // ARCOUNT=0
    ];
    for label in FIREFOX_DOH_CANARY.split('.') {
        query.push(label.len() as u8);
        query.extend_from_slice(label.as_bytes());
    }
    query.push(0x00); // root terminator
    query.extend_from_slice(&[0x00, 0x01, 0x00, 0x01]); // QTYPE=A, QCLASS=IN

    // Retry briefly to tolerate Type=simple service startup right after restart.
    let mut resp = [0u8; 512];
    for attempt in 0..5 {
        if sock.send_to(&query, "127.0.0.1:53").is_ok() {
            if let Ok((n, _)) = sock.recv_from(&mut resp) {
                if n >= 12 && resp[0] == 0x47 && resp[1] == 0x41 && (resp[2] & 0x80) != 0 {
                    return true;
                }
            }
        }
        if attempt < 4 {
            std::thread::sleep(Duration::from_millis(150));
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DnsApplyOutcome {
    Active { blocked_domains: usize },
    Unavailable(String),
}

/// Apply DNS blocking during an active window (idempotent):
/// 1. Render `/etc/gauntlet/dnsmasq.conf` from validated `domains`.
/// 2. Validate with `dnsmasq --test` and start/restart `gauntlet-dnsmasq.service`.
/// 3. Back up `/etc/resolv.conf` (once, preserving pre-window symlink/file) and point it at `127.0.0.1`.
/// 4. Install `/etc/systemd/resolved.conf.d/gauntlet.conf` (`DNSStubListener=no`) and restart `systemd-resolved`.
///
/// Starting `gauntlet-dnsmasq` (bound only to `127.0.0.1` and `::1`) BEFORE switching
/// `/etc/resolv.conf` and disabling `systemd-resolved`'s stub avoids DNS downtime and
/// ensures we never break resolution if `dnsmasq` fails to start.
pub fn apply_window_start(paths: &Paths, domains: &[String]) -> Result<DnsApplyOutcome> {
    if !is_dnsmasq_installed(paths) {
        return Ok(DnsApplyOutcome::Unavailable(format!(
            "off — {} not found (install `dnsmasq-base`)",
            paths.dnsmasq_bin.display()
        )));
    }

    let conf = render_dnsmasq_conf(&paths.upstream_resolv, domains)?;
    let conf_path = paths.dnsmasq_conf_file();
    let conf_changed = fs::read_to_string(&conf_path).ok().as_deref() != Some(conf.as_str());

    if conf_changed {
        fsutil::atomic_write(&conf_path, conf.as_bytes(), 0o644, 0o700)?;
    }

    if !paths.skip_dns_cmds {
        // Verify dnsmasq syntax before restarting the unit (-C takes a mandatory path argument).
        let test_out = Command::new(&paths.dnsmasq_bin)
            .args(["--test", "-C"])
            .arg(&conf_path)
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("failed to execute {}", paths.dnsmasq_bin.display()))?;
        if !test_out.status.success() {
            let stderr = String::from_utf8_lossy(&test_out.stderr);
            return Ok(DnsApplyOutcome::Unavailable(format!(
                "off — dnsmasq config test failed ({})",
                stderr.trim()
            )));
        }

        if !paths.skip_systemctl {
            let need_restart = conf_changed || !is_unit_active(DNSMASQ_SERVICE_NAME);
            if need_restart {
                if let Err(err) = run_systemctl(&["restart", DNSMASQ_SERVICE_NAME]) {
                    return Ok(DnsApplyOutcome::Unavailable(format!(
                        "off — failed to start {DNSMASQ_SERVICE_NAME} ({err})"
                    )));
                }
            }
            if !is_unit_active(DNSMASQ_SERVICE_NAME) {
                return Ok(DnsApplyOutcome::Unavailable(
                    "off — gauntlet-dnsmasq.service failed to stay active".to_string(),
                ));
            }
        }
    }

    // Disable systemd-resolved's stub listener BEFORE replacing /etc/resolv.conf,
    // so systemd-resolved never sees `nameserver 127.0.0.1` as a foreign upstream.
    let dropin = paths.resolved_dropin_file();
    let dropin_changed = fs::read_to_string(&dropin).ok().as_deref() != Some(RESOLVED_DROPIN_CONTENT);
    if dropin_changed {
        fsutil::atomic_write(&dropin, RESOLVED_DROPIN_CONTENT.as_bytes(), 0o644, 0o755)?;
        if !paths.skip_dns_cmds && !paths.skip_systemctl && is_unit_active("systemd-resolved.service")
        {
            let _ = run_systemctl(&["restart", "systemd-resolved.service"]);
        }
    }

    // Back up original /etc/resolv.conf once and point it at 127.0.0.1.
    backup_resolv_conf_if_needed(paths)?;
    install_gauntlet_resolv_conf(paths)?;

    Ok(DnsApplyOutcome::Active {
        blocked_domains: domains.len(),
    })
}

/// Reload `gauntlet-dnsmasq.service` immediately when a domain is added mid-window.
/// Never invokes a shell (SEC-4).
pub fn reload_if_active(paths: &Paths, domains: &[String]) -> Result<()> {
    if !is_dnsmasq_installed(paths) {
        return Ok(());
    }
    let conf = render_dnsmasq_conf(&paths.upstream_resolv, domains)?;
    fsutil::atomic_write(&paths.dnsmasq_conf_file(), conf.as_bytes(), 0o644, 0o700)?;
    if !paths.skip_dns_cmds && !paths.skip_systemctl && is_unit_active(DNSMASQ_SERVICE_NAME) {
        run_systemctl(&["restart", DNSMASQ_SERVICE_NAME])?;
    }
    Ok(())
}

#[derive(Debug, Clone, Default)]
pub struct DnsRestoreReport {
    pub restored_resolv_conf: bool,
    pub removed_resolved_dropin: bool,
    pub stopped_dnsmasq: bool,
}

/// Tear down DNS blocking cleanly outside a window (and on `gauntlet recover`).
/// Restores `/etc/resolv.conf` and `systemd-resolved` stub listener to their
/// exact pre-window state. Idempotent.
pub fn apply_window_end(paths: &Paths) -> Result<DnsRestoreReport> {
    let mut report = DnsRestoreReport::default();

    // 1. Restore original /etc/resolv.conf symlink FIRST so systemd-resolved
    //    never reads `nameserver 127.0.0.1` as a foreign upstream on restart.
    if restore_resolv_conf(paths)? {
        report.restored_resolv_conf = true;
    }

    // 2. Stop gauntlet-dnsmasq.service.
    if !paths.skip_dns_cmds && !paths.skip_systemctl && is_unit_active(DNSMASQ_SERVICE_NAME) {
        let _ = run_systemctl(&["stop", DNSMASQ_SERVICE_NAME]);
        report.stopped_dnsmasq = true;
    }

    // 3. Remove systemd-resolved drop-in and restart systemd-resolved so the
    //    127.0.0.53 stub listener comes back with its real DHCP/VPN upstreams.
    let dropin = paths.resolved_dropin_file();
    if dropin.exists() {
        fs::remove_file(&dropin)
            .with_context(|| format!("failed to remove {}", dropin.display()))?;
        report.removed_resolved_dropin = true;
        if !paths.skip_dns_cmds && !paths.skip_systemctl {
            let _ = run_systemctl(&["restart", "systemd-resolved.service"]);
        }
    }

    Ok(report)
}

fn backup_resolv_conf_if_needed(paths: &Paths) -> Result<()> {
    let backup_path = paths.resolv_backup_file();
    if backup_path.exists() {
        return Ok(());
    }

    let resolv = &paths.resolv_conf;
    let backup = match fs::symlink_metadata(resolv) {
        Ok(meta) if meta.file_type().is_symlink() => {
            let target = fs::read_link(resolv)
                .with_context(|| format!("failed to read symlink {}", resolv.display()))?;
            ResolvBackup::Symlink {
                target: target.to_string_lossy().into_owned(),
            }
        }
        Ok(_) => {
            let content = fs::read_to_string(resolv)
                .with_context(|| format!("failed to read {}", resolv.display()))?;
            // Do not overwrite backup with our own resolv.conf if somehow already replaced.
            if content == GAUNTLET_RESOLV_CONF {
                ResolvBackup::Symlink {
                    target: "../run/systemd/resolve/stub-resolv.conf".to_string(),
                }
            } else {
                ResolvBackup::RegularFile { content }
            }
        }
        Err(_) => ResolvBackup::Symlink {
            target: "../run/systemd/resolve/stub-resolv.conf".to_string(),
        },
    };

    let mut bytes = serde_json::to_vec_pretty(&backup)?;
    bytes.push(b'\n');
    fsutil::atomic_write(&backup_path, &bytes, 0o600, 0o700)?;
    Ok(())
}

fn install_gauntlet_resolv_conf(paths: &Paths) -> Result<()> {
    let resolv = &paths.resolv_conf;
    // If resolv.conf is currently a symlink, writing via rename replaces the
    // symlink atomically without modifying the symlink target!
    let already_ours = fs::symlink_metadata(resolv)
        .map(|m| !m.file_type().is_symlink())
        .unwrap_or(false)
        && fs::read_to_string(resolv).ok().as_deref() == Some(GAUNTLET_RESOLV_CONF);
    if !already_ours {
        fsutil::atomic_write(resolv, GAUNTLET_RESOLV_CONF.as_bytes(), 0o644, 0o755)?;
    }
    Ok(())
}

fn restore_resolv_conf(paths: &Paths) -> Result<bool> {
    let backup_path = paths.resolv_backup_file();
    if !backup_path.exists() {
        return Ok(false);
    }

    let raw = fs::read_to_string(&backup_path)
        .with_context(|| format!("failed to read {}", backup_path.display()))?;
    let backup: ResolvBackup = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse {}", backup_path.display()))?;

    let resolv = &paths.resolv_conf;
    match backup {
        ResolvBackup::Symlink { target } => {
            let parent = resolv.parent().context("resolv.conf has no parent")?;
            let tmp = parent.join(format!(".resolv.conf.tmp.{}", std::process::id()));
            let _ = fs::remove_file(&tmp);
            symlink(&target, &tmp)
                .with_context(|| format!("failed to create symlink {} -> {target}", tmp.display()))?;
            fs::rename(&tmp, resolv).with_context(|| {
                let _ = fs::remove_file(&tmp);
                format!("failed to restore symlink {}", resolv.display())
            })?;
        }
        ResolvBackup::RegularFile { content } => {
            fsutil::atomic_write(resolv, content.as_bytes(), 0o644, 0o755)?;
        }
    }

    fs::remove_file(&backup_path)
        .with_context(|| format!("failed to remove {}", backup_path.display()))?;
    Ok(true)
}

fn is_unit_active(unit: &str) -> bool {
    Command::new("systemctl")
        .args(["is-active", "--quiet", unit])
        .stdin(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn run_systemctl(args: &[&str]) -> Result<()> {
    let output = Command::new("systemctl")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("failed to run systemctl {}", args.join(" ")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "systemctl {} exited with {}: {}",
            args.join(" "),
            output.status,
            stderr.trim()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn renders_wildcard_address_rules_and_rejects_invalid_domains() {
        let conf = render_dnsmasq_conf(
            Path::new("/run/systemd/resolve/resolv.conf"),
            &["REDDIT.COM".into(), "example.com".into(), "reddit.com".into()],
        )
        .unwrap();

        assert!(conf.contains("listen-address=127.0.0.1\n"));
        assert!(conf.contains("listen-address=::1\n"));
        assert!(conf.contains("bind-interfaces\n"));
        assert!(conf.contains("resolv-file=/run/systemd/resolve/resolv.conf\n"));
        assert!(conf.contains("address=/use-application-dns.net/\n"));
        assert!(conf.contains("address=/dns.google/#\n"));
        assert!(conf.contains("address=/cloudflare-dns.com/#\n"));
        assert!(conf.contains("address=/example.com/#\n"));
        assert!(conf.contains("address=/reddit.com/#\n"));
        assert_eq!(conf.matches("address=/reddit.com/#").count(), 1);

        assert!(render_dnsmasq_conf(
            Path::new("/run/systemd/resolve/resolv.conf"),
            &["reddit.com\nserver=8.8.8.8".into()],
        )
        .is_err());
    }

    #[test]
    fn resolv_conf_symlink_backed_up_and_restored_cleanly() {
        let dir = tempdir().unwrap();
        let paths = Paths::for_test(dir.path());
        fs::remove_file(&paths.resolv_conf).unwrap();
        symlink("../run/systemd/resolve/stub-resolv.conf", &paths.resolv_conf).unwrap();

        let outcome = apply_window_start(&paths, &["reddit.com".into()]).unwrap();
        assert_eq!(outcome, DnsApplyOutcome::Active { blocked_domains: 1 });

        assert!(!fs::symlink_metadata(&paths.resolv_conf)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            fs::read_to_string(&paths.resolv_conf).unwrap(),
            GAUNTLET_RESOLV_CONF
        );
        assert!(paths.resolved_dropin_file().exists());
        assert!(paths.dnsmasq_conf_file().exists());

        let report = apply_window_end(&paths).unwrap();
        assert!(report.restored_resolv_conf);
        assert!(report.removed_resolved_dropin);
        assert!(!paths.resolved_dropin_file().exists());
        assert!(fs::symlink_metadata(&paths.resolv_conf)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            fs::read_link(&paths.resolv_conf)
                .unwrap()
                .to_string_lossy(),
            "../run/systemd/resolve/stub-resolv.conf"
        );
    }
}
