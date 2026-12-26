use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::tempdir;

fn init_sandbox(root: &Path) {
    fs::create_dir_all(root.join("run/systemd/system")).unwrap();
    fs::create_dir_all(root.join("run/systemd/resolve")).unwrap();
    fs::create_dir_all(root.join("etc/sudoers.d")).unwrap();
    fs::create_dir_all(root.join("opt/google/chrome")).unwrap();
    fs::create_dir_all(root.join("snap/firefox")).unwrap();
    fs::write(
        root.join("etc/sudoers"),
        "root ALL=(ALL:ALL) ALL\n%admin ALL=(ALL) ALL\n%sudo ALL=(ALL:ALL) ALL\n",
    )
    .unwrap();
    fs::write(root.join("etc/group"), "root:x:0:\nsudo:x:27:testuser\n").unwrap();
    fs::write(
        root.join("etc/passwd"),
        "root:x:0:0:root:/root:/bin/bash\ntestuser:x:1000:1000::/home/testuser:/bin/bash\nnobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin\n",
    )
    .unwrap();
    fs::write(
        root.join("run/systemd/resolve/resolv.conf"),
        "nameserver 1.1.1.1\n",
    )
    .unwrap();
    symlink(
        "../run/systemd/resolve/stub-resolv.conf",
        root.join("etc/resolv.conf"),
    )
    .unwrap();
}

fn gauntlet_cmd(root: &Path, now: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_gauntlet"));
    cmd.env("GAUNTLET_CONFIG_DIR", root.join("etc/gauntlet"))
        .env("GAUNTLET_STATE_DIR", root.join("var/lib/gauntlet"))
        .env("GAUNTLET_SYSTEMD_DIR", root.join("etc/systemd/system"))
        .env("GAUNTLET_SYSTEMD_RUN_DIR", root.join("run/systemd/system"))
        .env("GAUNTLET_SUDOERS_FILE", root.join("etc/sudoers"))
        .env("GAUNTLET_SUDOERS_D_DIR", root.join("etc/sudoers.d"))
        .env("GAUNTLET_GROUP_FILE", root.join("etc/group"))
        .env("GAUNTLET_PASSWD_FILE", root.join("etc/passwd"))
        .env("GAUNTLET_RESOLV_CONF", root.join("etc/resolv.conf"))
        .env(
            "GAUNTLET_RESOLVED_CONF_D",
            root.join("etc/systemd/resolved.conf.d"),
        )
        .env(
            "GAUNTLET_UPSTREAM_RESOLV",
            root.join("run/systemd/resolve/resolv.conf"),
        )
        .env("GAUNTLET_POLICY_ROOT", root)
        .env("GAUNTLET_NO_SYSTEMCTL", "1")
        .env("GAUNTLET_NO_SUDO_CMDS", "1")
        .env("GAUNTLET_NO_DNS_CMDS", "1")
        .env("GAUNTLET_NO_NFT_CMDS", "1")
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
fn init_runs_5_minute_trial_then_auto_unlocks_and_uninstall_leaves_nothing() {
    let dir = tempdir().unwrap();
    init_sandbox(dir.path());

    // 1. Default `gauntlet init` starts the 5-minute trial using the real mechanism
    let init_out = run_ok(dir.path(), "2026-06-01 08:00:00", &["init"]);
    assert!(init_out.contains("5-minute trial window started"), "{init_out}");
    assert!(init_out.contains("gauntlet-trial.example.com"), "{init_out}");

    // During trial: sudoers whitelist, firewall ruleset, dummy domain in dnsmasq, and browser policies active
    let st_trial = run_ok(dir.path(), "2026-06-01 08:01:00", &["status"]);
    assert!(st_trial.contains("inside window (5-minute trial)"), "{st_trial}");
    assert!(st_trial.contains("Sudo window: on (active"), "{st_trial}");
    assert!(dir.path().join("etc/sudoers.d/99-gauntlet").exists());
    assert!(dir.path().join("etc/gauntlet/gauntlet.nft").exists());
    let dnsmasq = fs::read_to_string(dir.path().join("etc/gauntlet/dnsmasq.conf")).unwrap();
    assert!(dnsmasq.contains("address=/gauntlet-trial.example.com/#\n"));

    // Uninstall MUST be refused during the trial window with a 3-part error
    let uninst_err = run_err(dir.path(), "2026-06-01 08:02:00", &["uninstall"]);
    let stderr = String::from_utf8_lossy(&uninst_err.stderr);
    assert!(stderr.contains("Cannot uninstall Gauntlet: a window is active"), "{stderr}");
    assert!(stderr.lines().count() >= 3, "{stderr}");

    // 2. After 5 minutes (08:05:00), enforce automatically ends the trial!
    run_ok(dir.path(), "2026-06-01 08:05:00", &["enforce"]);
    let st_after = run_ok(dir.path(), "2026-06-01 08:05:05", &["status"]);
    assert!(st_after.contains("Window:      outside window"), "{st_after}");
    assert!(st_after.contains("Sudo window: on (standby"), "{st_after}");
    assert!(!dir.path().join("etc/sudoers.d/99-gauntlet").exists());
    assert!(!dir.path().join("etc/gauntlet/gauntlet.nft").exists());
    assert!(fs::symlink_metadata(dir.path().join("etc/resolv.conf"))
        .unwrap()
        .file_type()
        .is_symlink());

    // 3. Re-running `init` after trial does NOT start another trial
    let reinit = run_ok(dir.path(), "2026-06-01 08:06:00", &["init"]);
    assert!(!reinit.contains("5-minute trial window started"), "{reinit}");

    // 4. Set a schedule, then uninstall outside window -> NOTHING left behind!
    run_ok(
        dir.path(),
        "2026-06-01 08:06:00",
        &["schedule", "set", "mon-fri", "09:00-17:00"],
    );
    let uninst_ok = run_ok(dir.path(), "2026-06-01 08:06:30", &["uninstall"]);
    assert!(uninst_ok.contains("Removed Gauntlet"), "{uninst_ok}");

    // Verify ZERO remnants
    assert!(!dir.path().join("etc/gauntlet").exists());
    assert!(!dir.path().join("var/lib/gauntlet").exists());
    assert!(!dir.path().join("etc/sudoers.d/99-gauntlet").exists());
    assert!(!dir.path().join("etc/systemd/resolved.conf.d/gauntlet.conf").exists());
    assert!(!dir.path().join("etc/systemd/system/gauntlet-enforce.service").exists());
    assert!(!dir.path().join("etc/systemd/system/gauntlet-enforce.timer").exists());
    assert!(!dir.path().join("etc/systemd/system/gauntlet-dnsmasq.service").exists());
    assert!(!dir.path().join("etc/opt/chrome/policies/managed/gauntlet-doh.json").exists());
    assert!(!dir.path().join("etc/firefox/policies/policies.json").exists());
}
