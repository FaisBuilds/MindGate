use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::tempdir;

fn init_sandbox(root: &Path, group_contents: &str) {
    fs::create_dir_all(root.join("run/systemd/system")).unwrap();
    fs::create_dir_all(root.join("etc/sudoers.d")).unwrap();
    fs::write(
        root.join("etc/sudoers"),
        "root ALL=(ALL:ALL) ALL\n%admin ALL=(ALL) ALL\n%sudo ALL=(ALL:ALL) ALL\n",
    )
    .unwrap();
    fs::write(root.join("etc/group"), group_contents).unwrap();
    fs::write(
        root.join("etc/passwd"),
        "root:x:0:0:root:/root:/bin/bash\ntestuser:x:1000:1000::/home/testuser:/bin/bash\n",
    )
    .unwrap();
    fs::write(root.join("etc/resolv.conf"), "nameserver 127.0.0.53\n").unwrap();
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
fn add_gatekeeper_rejects_every_flag_and_abuse_vector_and_accepts_valid_domains() {
    let dir = tempdir().unwrap();
    init_sandbox(dir.path(), "root:x:0:\nsudo:x:27:testuser\n");
    run_ok(dir.path(), "2026-06-01 08:00:00", &["init", "--no-trial"]);

    // Abuse vectors: MUST all fail with a 3-part error and leave config untouched
    let overlong = format!("{}.com", "a".repeat(64));
    let abuse_cases: Vec<Vec<&str>> = vec![
        vec!["add"],
        vec!["add", "--help"],
        vec!["add", "-h"],
        vec!["add", "--version"],
        vec!["add", "--", "reddit.com"],
        vec!["add", "-reddit.com"],
        vec!["add", "reddit.com\nevil.com"],
        vec!["add", "../etc/passwd"],
        vec!["add", "*"],
        vec!["add", overlong.as_str()],
        vec!["add", "https://reddit.com"],
        vec!["add", "reddit.com/r/all"],
        vec!["add", "reddit.com:443"],
        vec!["add", "reddit.com", "--extra"],
    ];

    for args in &abuse_cases {
        let out = run_err(dir.path(), "2026-06-01 08:00:00", args);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.lines().count() >= 3,
            "expected 3-part error for {:?}, got:\n{}",
            args,
            stderr
        );
    }

    // Confirm nothing was added from any rejected command
    let cfg = fs::read_to_string(dir.path().join("etc/gauntlet/config.toml")).unwrap();
    assert!(!cfg.contains("reddit.com"), "config modified on error:\n{cfg}");

    // Valid domains: uppercase + punycode normalized cleanly
    let ok_out = run_ok(
        dir.path(),
        "2026-06-01 08:00:00",
        &["add", "REDDIT.COM", "xn--bcher-kva.example"],
    );
    assert!(ok_out.contains("Added `reddit.com`"), "{ok_out}");
    assert!(ok_out.contains("Added `xn--bcher-kva.example`"), "{ok_out}");

    let status = run_ok(dir.path(), "2026-06-01 08:00:00", &["status"]);
    assert!(status.contains("Rules:       2"), "{status}");
}

#[test]
fn sudo_window_lifecycle_whitelist_and_recover_from_last_good() {
    let dir = tempdir().unwrap();
    init_sandbox(dir.path(), "root:x:0:\nsudo:x:27:testuser\n");

    run_ok(dir.path(), "2026-06-01 08:30:00", &["init", "--no-trial"]);

    // Verify backup files exist and are root-only 0600 (SEC-6)
    let backup = dir.path().join("etc/gauntlet/sudo-backup.json");
    let last_good = dir.path().join("etc/gauntlet/sudo-backup.last-good.json");
    assert!(backup.exists());
    assert!(last_good.exists());
    assert_eq!(fs::metadata(&backup).unwrap().mode() & 0o777, 0o600);
    assert_eq!(fs::metadata(&last_good).unwrap().mode() & 0o777, 0o600);

    run_ok(
        dir.path(),
        "2026-06-01 08:30:00",
        &["schedule", "set", "mon-fri", "09:00-17:00"],
    );

    let sudoers_dropin = dir.path().join("etc/sudoers.d/99-gauntlet");
    assert!(!sudoers_dropin.exists(), "must not exist outside window");

    // Enter window -> 99-gauntlet installed with 0440 and exact rules
    run_ok(dir.path(), "2026-06-01 09:00:00", &["enforce"]);
    assert!(sudoers_dropin.exists(), "99-gauntlet must be installed");
    assert_eq!(fs::metadata(&sudoers_dropin).unwrap().mode() & 0o777, 0o440);
    let rendered = fs::read_to_string(&sudoers_dropin).unwrap();
    assert!(rendered.contains("testuser ALL=(ALL:ALL) !ALL"), "{rendered}");
    assert!(
        rendered.contains("testuser ALL=(root) /usr/bin/gauntlet add *"),
        "{rendered}"
    );

    let st_in = run_ok(dir.path(), "2026-06-01 09:00:05", &["status"]);
    assert!(st_in.contains("Sudo window: on (active"), "{st_in}");

    // `gauntlet add` works during active window
    run_ok(dir.path(), "2026-06-01 09:01:00", &["add", "news.ycombinator.com"]);

    // Corrupt primary backup mid-window, then run `gauntlet recover` -> must succeed via last-known-good!
    fs::write(&backup, "CORRUPTED").unwrap();
    let rec_out = run_ok(dir.path(), "2026-06-01 09:02:00", &["recover"]);
    assert!(rec_out.contains("Recovery complete"), "{rec_out}");
    assert!(rec_out.contains("last-known-good backup"), "{rec_out}");
    assert!(rec_out.contains("Removed sudoers whitelist"), "{rec_out}");
    assert!(!sudoers_dropin.exists());
}

#[test]
fn corrupt_backup_before_window_start_leaves_sudo_intact() {
    let dir = tempdir().unwrap();
    init_sandbox(dir.path(), "root:x:0:\nsudo:x:27:testuser\n");

    run_ok(dir.path(), "2026-06-01 08:30:00", &["init", "--no-trial"]);
    run_ok(
        dir.path(),
        "2026-06-01 08:30:00",
        &["schedule", "set", "mon-fri", "09:00-17:00"],
    );

    // Corrupt primary backup BEFORE window start (SEC-5 test)
    let backup = dir.path().join("etc/gauntlet/sudo-backup.json");
    fs::write(&backup, "{\"tampered\": true}").unwrap();

    // Window starts -> MUST fail toward access (do NOT install 99-gauntlet!)
    let enforce_out = gauntlet_cmd(dir.path(), "2026-06-01 09:00:00")
        .arg("enforce")
        .output()
        .unwrap();
    assert!(enforce_out.status.success());
    let stderr = String::from_utf8_lossy(&enforce_out.stderr);
    assert!(stderr.contains("sudo left intact"), "stderr: {stderr}");

    assert!(
        !dir.path().join("etc/sudoers.d/99-gauntlet").exists(),
        "99-gauntlet must NOT be installed when backup is corrupt"
    );

    let status = run_ok(dir.path(), "2026-06-01 09:00:05", &["status"]);
    assert!(status.contains("Window:      inside window"), "{status}");
    assert!(status.contains("sudo left intact"), "{status}");
}

#[test]
fn preflight_warns_on_root_equiv_groups_and_disables_on_unhandled_sudoers() {
    let dir = tempdir().unwrap();
    init_sandbox(
        dir.path(),
        "root:x:0:\nsudo:x:27:testuser,otheradmin\ndocker:x:999:testuser\nlxd:x:998:testuser\n",
    );
    fs::write(
        dir.path().join("etc/sudoers.d/90-cloud-init-users"),
        "testuser ALL=(ALL) NOPASSWD:ALL\n",
    )
    .unwrap();

    let init_out = run_ok(dir.path(), "2026-06-01 08:30:00", &["init", "--no-trial"]);
    assert!(init_out.contains("90-cloud-init-users"), "{init_out}");
    assert!(init_out.contains("otheradmin"), "{init_out}");
    assert!(init_out.contains("docker, lxd"), "{init_out}");

    let status = run_ok(dir.path(), "2026-06-01 08:30:05", &["status"]);
    assert!(status.contains("Sudo window: off"), "{status}");
    assert!(status.contains("90-cloud-init-users"), "{status}");
    assert!(status.contains("docker, lxd"), "{status}");
}
