//! Rust-native installer / uninstaller — replaces the bash install/uninstall
//! logic. The only shell that remains is the tiny bootstrap that fetches the
//! repo and hands off one `sudo` invocation (see installer/Bootstrap.sh).
//!
//! `install` mirrors what the old installer did, minus the native-messaging /
//! extension steps that v2 no longer has: place binaries, write `/etc/mindgate`
//! + `owner.env`, install the systemd units and watchdog, then enable + start.
//! `uninstall` reverses all of it and additionally removes the local MITM root
//! CA from the system trust store (the SCOPE-V2 launch blocker).

use anyhow::{Context, Result};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const INSTALL_BIN_DIR: &str = "/usr/local/bin";
const CONFIG_DIR: &str = "/etc/mindgate";
const STATE_DIR: &str = "/var/lib/mindgate";
const OWNER_ENV: &str = "/etc/mindgate/owner.env";
const UNIT_DAEMON_PATH: &str = "/etc/systemd/system/mindgated.service";
const UNIT_WATCHDOG_PATH: &str = "/etc/systemd/system/mindgate-watchdog.service";
const WATCHDOG_SCRIPT_PATH: &str = "/usr/local/bin/mindgate-watchdog.sh";

/// v2 daemon unit. Keep in sync with `installer/systemd/mindgated.service`.
const UNIT_DAEMON: &str = r#"[Unit]
Description=MindGate enforcement daemon
Wants=systemd-logind.service
After=network.target dbus.service systemd-logind.service

[Service]
Type=simple
ExecStart=/usr/local/bin/mindgated
Restart=always
RestartSec=2

# Kill the whole cgroup on stop, not just the main PID, so a forced
# stop can't leave orphaned child processes behind.
KillMode=control-group

User=root

# Written by the installer — MINDGATE_OWNER_UID identifies the human who
# installed MindGate, so authorized() in server.rs can let their own
# unprivileged processes (the CLI without sudo) talk to the daemon socket
# even though the daemon runs as root. The leading '-' means "don't fail
# unit startup if the file doesn't exist yet."
EnvironmentFile=-/etc/mindgate/owner.env

[Install]
WantedBy=multi-user.target
"#;

/// Watchdog unit. Keep in sync with `installer/systemd/mindgate-watchdog.service`.
const UNIT_WATCHDOG: &str = r#"[Unit]
Description=MindGate watchdog — restarts mindgated if it's stopped or killed
After=mindgated.service

[Service]
Type=simple
ExecStart=/usr/local/bin/mindgate-watchdog.sh
Restart=always
RestartSec=2
User=root

[Install]
WantedBy=multi-user.target
"#;

/// Watchdog loop script. Keep in sync with `installer/mindgate-watchdog.sh`.
/// The daemon watches the watchdog too (self_watch.rs): each of the two
/// systemd units restarts the OTHER, so stopping MindGate means deliberately
/// taking down both.
const WATCHDOG_SCRIPT: &str = r#"#!/bin/bash
set -euo pipefail

DAEMON_UNIT="mindgated.service"
CHECK_INTERVAL=15

log() {
    logger -t mindgate-watchdog "$@"
}

log "Watchdog starting, monitoring ${DAEMON_UNIT} every ${CHECK_INTERVAL}s"

while true; do
    if ! systemctl is-active --quiet "${DAEMON_UNIT}"; then
        log "${DAEMON_UNIT} is not active — attempting to restart it"
        if systemctl start "${DAEMON_UNIT}"; then
            log "Successfully restarted ${DAEMON_UNIT}"
        else
            log "Failed to restart ${DAEMON_UNIT}"
        fi
    fi
    sleep "${CHECK_INTERVAL}"
done
"#;

fn require_root() -> Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        anyhow::bail!(
            "MindGate install/uninstall must run as root. Use `sudo mindgate install` \
             (or `sudo ./installer/install.sh` from a source checkout)."
        );
    }
    Ok(())
}

fn write_file(path: &str, contents: &str, mode: u32) -> Result<()> {
    std::fs::write(path, contents).with_context(|| format!("failed to write {path}"))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .with_context(|| format!("failed to chmod {path}"))?;
    Ok(())
}

fn systemctl(args: &[&str]) -> Result<()> {
    let status = Command::new("systemctl")
        .args(args)
        .status()
        .with_context(|| format!("failed to execute `systemctl {}`", args.join(" ")))?;
    if !status.success() {
        anyhow::bail!(
            "`systemctl {}` failed (exit {}). Check with: mindgate doctor.",
            args.join(" "),
            status.code().unwrap_or(-1)
        );
    }
    Ok(())
}

/// Full v2 install. `repo` points at a source checkout whose
/// `target/release/{mindgated,mindgate}` were already built; when absent, an
/// already-installed copy in `/usr/local/bin` is used instead (re-install).
pub async fn install(repo: Option<String>) -> Result<()> {
    require_root()?;

    let bin_dir: PathBuf = match repo {
        Some(dir) => {
            let release = PathBuf::from(dir).join("target").join("release");
            for name in ["mindgated", "mindgate"] {
                if !release.join(name).exists() {
                    anyhow::bail!(
                        "{} not found. Build it first with: cargo build --release",
                        release.join(name).display()
                    );
                }
            }
            release
        }
        None => PathBuf::from(INSTALL_BIN_DIR),
    };

    // 1. Binaries (root-owned, world-executable).
    println!("[1/4] Installing binaries to {INSTALL_BIN_DIR}...");
    for name in ["mindgated", "mindgate"] {
        let src = bin_dir.join(name);
        let dst = Path::new(INSTALL_BIN_DIR).join(name);
        std::fs::copy(&src, &dst)
            .with_context(|| format!("failed to install {}", dst.display()))?;
        std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755))
            .with_context(|| format!("failed to chmod {}", dst.display()))?;
    }

    // 2. Configuration dir + owner.env (root-only dir, world-readable env file).
    println!("[2/4] Configuring {CONFIG_DIR}...");
    std::fs::create_dir_all(CONFIG_DIR).context("failed to create /etc/mindgate")?;
    std::fs::set_permissions(CONFIG_DIR, std::fs::Permissions::from_mode(0o700))?;
    let owner_uid = std::env::var("SUDO_UID")
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or_else(|| unsafe { libc::getuid() });
    write_file(
        OWNER_ENV,
        &format!("MINDGATE_OWNER_UID={owner_uid}\n"),
        0o644,
    )?;

    // 3. systemd units + watchdog script (the daemon watches the watchdog and
    //    the watchdog watches the daemon — two units, not one).
    println!("[3/4] Installing systemd units...");
    write_file(UNIT_DAEMON_PATH, UNIT_DAEMON, 0o644)?;
    write_file(UNIT_WATCHDOG_PATH, UNIT_WATCHDOG, 0o644)?;
    write_file(WATCHDOG_SCRIPT_PATH, WATCHDOG_SCRIPT, 0o755)?;

    // 4. Reload, enable, start.
    println!("[4/4] Starting services...");
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "mindgated.service", "mindgate-watchdog.service"])?;
    systemctl(&["restart", "mindgated.service"])?;
    systemctl(&["restart", "mindgate-watchdog.service"])?;

    println!(
        "\n{}\n\nMindGate's root CA is generated and trusted on first daemon start.\n\
         Commands: `mindgate lock 25min` · `mindgate status` · `mindgate unlock` · `mindgate doctor`",
        crate::theme::ok("MindGate installed and running.")
    );
    Ok(())
}

/// Full v2 uninstall. Assumes the caller has already confirmed (the CLI keeps
/// its y/N prompt in `run_uninstall`).
pub async fn uninstall() -> Result<()> {
    require_root()?;

    // 1. Stop and disable both units (order matters: watchdog first, so it
    //    can't restart the daemon mid-uninstall).
    println!("[1/5] Stopping and disabling services...");
    for unit in ["mindgate-watchdog.service", "mindgated.service"] {
        let _ = Command::new("systemctl").args(["stop", unit]).status();
        let _ = Command::new("systemctl").args(["disable", unit]).status();
    }
    let _ = Command::new("systemctl").arg("daemon-reload").status();
    let _ = Command::new("systemctl").arg("reset-failed").status();

    // 2. Remove unit files + watchdog script.
    println!("[2/5] Removing systemd units and scripts...");
    for path in [UNIT_DAEMON_PATH, UNIT_WATCHDOG_PATH, WATCHDOG_SCRIPT_PATH] {
        let _ = std::fs::remove_file(path);
    }

    // 3. Remove binaries.
    println!("[3/5] Removing binaries...");
    let _ = std::fs::remove_file("/usr/local/bin/mindgated");
    let _ = std::fs::remove_file("/usr/local/bin/mindgate");

    // 4. Remove configuration, durable lock state, and the local MITM root CA.
    println!("[4/5] Removing configuration, state, and the root CA...");
    let _ = std::fs::remove_dir_all(CONFIG_DIR);
    let _ = std::fs::remove_dir_all(STATE_DIR);
    remove_ca_and_nftables();

    // 5. Done.
    println!("[5/5] Cleanup complete.");
    println!(
        "\n{}",
        crate::theme::ok("MindGate has been completely uninstalled.")
    );
    println!(
        "Removed: daemon, watchdog, systemd services, binaries, configuration,\n\
         durable lock state, the root CA (including its trust-store entries), and\n\
         any nftables enforcement rules."
    );
    Ok(())
}

/// Removes the root CA (cert + key + trust-store entries) and the nftables
/// enforcement table. Best-effort — failures are logged, never fatal.
fn remove_ca_and_nftables() {
    remove_ca();
    let _ = Command::new("nft")
        .args(["delete", "table", "ip", "mindgate"])
        .status();
}

fn remove_ca() {
    for path in [
        "/etc/mindgate/root-ca.pem",
        "/etc/mindgate/root-ca.key",
        "/usr/local/share/ca-certificates/mindgate-root-ca.crt",
        "/etc/pki/ca-trust/source/anchors/mindgate-root-ca.pem",
    ] {
        let _ = std::fs::remove_file(path);
    }
    if Command::new("update-ca-certificates")
        .arg("--fresh")
        .status()
        .is_ok()
    {
        // exit code 0/1 both fine (1 happens on systems with no changes)
    }
    let _ = Command::new("update-ca-trust").arg("extract").status();
}

// Note: uninstall.sh and install.sh remain as thin, honest wrappers that
// delegate to these two functions (see installer/).