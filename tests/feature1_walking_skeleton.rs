use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::tempdir;

fn gauntlet_cmd(root: &Path, now: &str) -> Command {
    let etc = root.join("etc");
    let _ = fs::create_dir_all(etc.join("sudoers.d"));
    let sudoers = etc.join("sudoers");
    if !sudoers.exists() {
        let _ = fs::write(
            &sudoers,
            "root ALL=(ALL:ALL) ALL\n%admin ALL=(ALL) ALL\n%sudo ALL=(ALL:ALL) ALL\n",
        );
    }
    let group = etc.join("group");
    if !group.exists() {
        let _ = fs::write(&group, "root:x:0:\nsudo:x:27:testuser\n");
    }
    let passwd = etc.join("passwd");
    if !passwd.exists() {
        let _ = fs::write(
            &passwd,
            "root:x:0:0:root:/root:/bin/bash\ntestuser:x:1000:1000::/home/testuser:/bin/bash\n",
        );
    }

    let resolv = etc.join("resolv.conf");
    if !resolv.exists() {
        let _ = fs::write(&resolv, "nameserver 127.0.0.53\n");
    }

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_gauntlet"));
    cmd.env("GAUNTLET_CONFIG_DIR", root.join("etc/gauntlet"))
        .env("GAUNTLET_STATE_DIR", root.join("var/lib/gauntlet"))
        .env("GAUNTLET_SYSTEMD_DIR", root.join("etc/systemd/system"))
        .env("GAUNTLET_SYSTEMD_RUN_DIR", root.join("run/systemd/system"))
        .env("GAUNTLET_SUDOERS_FILE", sudoers)
        .env("GAUNTLET_SUDOERS_D_DIR", etc.join("sudoers.d"))
        .env("GAUNTLET_GROUP_FILE", group)
        .env("GAUNTLET_PASSWD_FILE", passwd)
        .env("GAUNTLET_RESOLV_CONF", resolv)
        .env("GAUNTLET_RESOLVED_CONF_D", etc.join("systemd/resolved.conf.d"))
        .env(
            "GAUNTLET_UPSTREAM_RESOLV",
            root.join("run/systemd/resolve/resolv.conf"),
        )
        .env("GAUNTLET_NO_SYSTEMCTL", "1")
        .env("GAUNTLET_NO_SUDO_CMDS", "1")
        .env("GAUNTLET_NO_DNS_CMDS", "1")
        .env("GAUNTLET_NO_NFT_CMDS", "1")
        .env("GAUNTLET_POLICY_ROOT", root)
        .env("GAUNTLET_NOW", now)
        .env("NO_COLOR", "1")
        .env("USER", "testuser")
        .env_remove("SUDO_USER");
    cmd
}

fn run_ok(root: &Path, now: &str, args: &[&str]) -> String {
    let out = gauntlet_cmd(root, now).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "expected success for {:?}\nstdout: {}\nstderr: {}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn run_err(root: &Path, now: &str, args: &[&str]) -> Output {
    let out = gauntlet_cmd(root, now).args(args).output().unwrap();
    assert!(
        !out.status.success(),
        "expected failure for {:?}\nstdout: {}",
        args,
        String::from_utf8_lossy(&out.stdout)
    );
    out
}

#[test]
fn init_refuses_when_systemd_is_absent() {
    let dir = tempdir().unwrap();
    // Do NOT create run/systemd/system
    let out = run_err(dir.path(), "2026-06-01 08:30:00", &["init"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("systemd is not running"), "stderr: {stderr}");
    // Three-part error message (at least 3 lines)
    assert!(stderr.lines().count() >= 3, "stderr: {stderr}");
}

#[test]
fn init_writes_config_state_systemd_units_banner_and_recovery() {
    let dir = tempdir().unwrap();
    fs::create_dir_all(dir.path().join("run/systemd/system")).unwrap();

    let stdout = run_ok(dir.path(), "2026-06-01 08:30:00", &["init", "--no-trial"]);
    assert!(stdout.contains("██████╗"), "banner missing:\n{stdout}");
    assert!(
        stdout.contains("Recovery (break-glass):"),
        "recovery instructions missing:\n{stdout}"
    );
    assert!(stdout.contains("outside window"), "stdout:\n{stdout}");

    let cfg = dir.path().join("etc/gauntlet/config.toml");
    let state = dir.path().join("var/lib/gauntlet/state.json");
    let svc = dir.path().join("etc/systemd/system/gauntlet-enforce.service");
    let timer = dir.path().join("etc/systemd/system/gauntlet-enforce.timer");

    assert!(cfg.exists());
    assert!(state.exists());
    assert!(svc.exists());
    assert!(timer.exists());

    // SEC-6 permission checks
    assert_eq!(fs::metadata(&cfg).unwrap().mode() & 0o777, 0o600);
    assert_eq!(fs::metadata(&state).unwrap().mode() & 0o777, 0o644);
}

#[test]
fn schedule_boundary_transitions_and_reboot_survival() {
    let dir = tempdir().unwrap();
    fs::create_dir_all(dir.path().join("run/systemd/system")).unwrap();

    // 2026-06-01 is Monday
    run_ok(dir.path(), "2026-06-01 08:30:00", &["init", "--no-trial"]);
    run_ok(
        dir.path(),
        "2026-06-01 08:30:00",
        &["schedule", "set", "mon-fri", "09:00-17:00"],
    );

    // 1. Before window
    let show = run_ok(dir.path(), "2026-06-01 08:30:00", &["schedule", "show"]);
    assert!(show.contains("mon-fri 09:00-17:00"), "show:\n{show}");

    let status_before = run_ok(dir.path(), "2026-06-01 08:30:00", &["status"]);
    assert!(
        status_before.contains("Window:      outside window"),
        "{status_before}"
    );
    assert!(status_before.contains("starts Mon 09:00"), "{status_before}");

    // 2. Cross start boundary -> enforce tick runs at 09:00
    run_ok(dir.path(), "2026-06-01 09:00:00", &["enforce"]);
    let status_inside = run_ok(dir.path(), "2026-06-01 09:00:05", &["status"]);
    assert!(
        status_inside.contains("Window:      inside window"),
        "{status_inside}"
    );
    assert!(status_inside.contains("ends Mon 17:00"), "{status_inside}");

    // Cannot replace schedule with `set` during active window, but can `add`
    let set_err = run_err(
        dir.path(),
        "2026-06-01 09:05:00",
        &["schedule", "set", "sat", "10:00-11:00"],
    );
    let stderr = String::from_utf8_lossy(&set_err.stderr);
    assert!(stderr.contains("Cannot replace schedule"), "stderr: {stderr}");

    run_ok(
        dir.path(),
        "2026-06-01 09:05:00",
        &["schedule", "add", "sat,sun", "10:00-14:00"],
    );
    let show2 = run_ok(dir.path(), "2026-06-01 09:05:00", &["schedule", "show"]);
    assert!(show2.contains("mon-fri 09:00-17:00"));
    assert!(show2.contains("sat,sun 10:00-14:00"));

    // 3. Simulated reboot mid-window (11:30): enforce runs on boot from persisted config
    run_ok(dir.path(), "2026-06-01 11:30:00", &["enforce"]);
    let status_reboot = run_ok(dir.path(), "2026-06-01 11:30:05", &["status"]);
    assert!(
        status_reboot.contains("Window:      inside window"),
        "{status_reboot}"
    );

    // 4. Cross end boundary -> enforce tick runs at 17:00
    run_ok(dir.path(), "2026-06-01 17:00:00", &["enforce"]);
    let status_after = run_ok(dir.path(), "2026-06-01 17:00:05", &["status"]);
    assert!(
        status_after.contains("Window:      outside window"),
        "{status_after}"
    );
    assert!(status_after.contains("starts Tue 09:00"), "{status_after}");
}

#[test]
fn suspend_resume_across_window_boundaries_reconciles_on_next_tick() {
    let dir = tempdir().unwrap();
    fs::create_dir_all(dir.path().join("run/systemd/system")).unwrap();

    run_ok(dir.path(), "2026-06-01 08:00:00", &["init", "--no-trial"]);
    run_ok(
        dir.path(),
        "2026-06-01 08:00:00",
        &["schedule", "set", "mon-fri", "09:00-17:00"],
    );

    // Case A: Suspend at 08:00 (outside), resume at 10:15 (inside) -> reconciled within 60s tick
    run_ok(dir.path(), "2026-06-01 10:15:30", &["enforce"]);
    let state_raw = fs::read_to_string(dir.path().join("var/lib/gauntlet/state.json")).unwrap();
    let state_json: serde_json::Value = serde_json::from_str(&state_raw).unwrap();
    assert_eq!(state_json["in_window"], true);
    assert_eq!(
        state_json["last_transition_kind"],
        "entered_window_after_gap"
    );
    assert!(state_json["reconciled_gap_seconds"].as_i64().unwrap() > 90);

    let status_in = run_ok(dir.path(), "2026-06-01 10:15:35", &["status"]);
    assert!(status_in.contains("Window:      inside window"), "{status_in}");
    assert!(status_in.contains("reconciled"), "{status_in}");

    // Case B: Suspend at 10:15 (inside), resume at 18:40 (outside) -> reconciled on next tick
    run_ok(dir.path(), "2026-06-01 18:40:00", &["enforce"]);
    let state_raw = fs::read_to_string(dir.path().join("var/lib/gauntlet/state.json")).unwrap();
    let state_json: serde_json::Value = serde_json::from_str(&state_raw).unwrap();
    assert_eq!(state_json["in_window"], false);
    assert_eq!(
        state_json["last_transition_kind"],
        "exited_window_after_gap"
    );
    assert!(state_json["reconciled_gap_seconds"].as_i64().unwrap() > 90);

    let status_out = run_ok(dir.path(), "2026-06-01 18:40:05", &["status"]);
    assert!(
        status_out.contains("Window:      outside window"),
        "{status_out}"
    );
}

#[test]
fn stopped_or_missing_timer_breaks_nothing_and_reports_health() {
    let dir = tempdir().unwrap();
    fs::create_dir_all(dir.path().join("run/systemd/system")).unwrap();

    run_ok(dir.path(), "2026-06-01 08:00:00", &["init", "--no-trial"]);
    run_ok(
        dir.path(),
        "2026-06-01 08:00:00",
        &["schedule", "set", "mon-fri", "09:00-17:00"],
    );

    // Simulate timer stopped for 10 minutes (no enforce runs occurred)
    let stale_status = run_ok(dir.path(), "2026-06-01 08:10:00", &["status"]);
    assert!(stale_status.contains("Health:      stale"), "{stale_status}");

    // Remove timer file to simulate uninstalled/stopped timer — status still works cleanly
    fs::remove_file(dir.path().join("etc/systemd/system/gauntlet-enforce.timer")).unwrap();
    let warn_status = run_ok(dir.path(), "2026-06-01 08:10:00", &["status"]);
    assert!(
        warn_status.contains("Health:      warning (timer not installed"),
        "{warn_status}"
    );
}

#[cfg(not(feature = "dev-escape"))]
#[test]
fn default_build_does_not_expose_dev_escape() {
    let out = Command::new(env!("CARGO_BIN_EXE_gauntlet"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!stdout.contains("dev-escape"), "unexpected dev-escape:\n{stdout}");
}

#[cfg(feature = "dev-escape")]
#[test]
fn dev_escape_ends_active_window_until_schedule_naturally_exits() {
    let dir = tempdir().unwrap();
    fs::create_dir_all(dir.path().join("run/systemd/system")).unwrap();

    run_ok(dir.path(), "2026-06-01 09:10:00", &["init", "--no-trial"]);
    run_ok(
        dir.path(),
        "2026-06-01 09:10:00",
        &["schedule", "set", "mon-fri", "09:00-17:00"],
    );

    let before = run_ok(dir.path(), "2026-06-01 09:10:05", &["status"]);
    assert!(before.contains("inside window"), "{before}");

    run_ok(dir.path(), "2026-06-01 09:11:00", &["dev-escape"]);
    let escaped = run_ok(dir.path(), "2026-06-01 09:11:05", &["status"]);
    assert!(escaped.contains("outside window"), "{escaped}");

    // Stays outside during the same window on subsequent enforce ticks
    run_ok(dir.path(), "2026-06-01 10:00:00", &["enforce"]);
    let still_out = run_ok(dir.path(), "2026-06-01 10:00:05", &["status"]);
    assert!(still_out.contains("outside window"), "{still_out}");

    // Once schedule naturally exits (17:00), marker clears so next day's window engages normally
    run_ok(dir.path(), "2026-06-01 17:00:00", &["enforce"]);
    run_ok(dir.path(), "2026-06-02 09:00:00", &["enforce"]);
    let next_day = run_ok(dir.path(), "2026-06-02 09:00:05", &["status"]);
    assert!(next_day.contains("inside window"), "{next_day}");
}
