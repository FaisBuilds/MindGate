use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::tempdir;

fn init_sandbox(root: &Path) {
    fs::create_dir_all(root.join("run/systemd/system")).unwrap();
    fs::create_dir_all(root.join("run/systemd/resolve")).unwrap();
    fs::create_dir_all(root.join("etc/sudoers.d")).unwrap();
    fs::write(
        root.join("etc/sudoers"),
        "root ALL=(ALL:ALL) ALL\n%admin ALL=(ALL) ALL\n%sudo ALL=(ALL:ALL) ALL\n",
    )
    .unwrap();
    fs::write(root.join("etc/group"), "root:x:0:\nsudo:x:27:testuser\n").unwrap();
    fs::write(
        root.join("etc/passwd"),
        "root:x:0:0:root:/root:/bin/bash\ntestuser:x:1000:1000::/home/testuser:/bin/bash\n",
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
fn add_list_remove_and_mid_window_remove_denied_with_prd_message() {
    let dir = tempdir().unwrap();
    init_sandbox(dir.path());

    // 2026-06-01 is Monday
    run_ok(dir.path(), "2026-06-01 08:30:00", &["init", "--no-trial"]);
    assert!(dir
        .path()
        .join("etc/systemd/system/gauntlet-dnsmasq.service")
        .exists());

    // Outside window: add, list, remove all work
    run_ok(
        dir.path(),
        "2026-06-01 08:30:00",
        &["add", "reddit.com", "youtube.com"],
    );
    let list1 = run_ok(dir.path(), "2026-06-01 08:30:00", &["list"]);
    assert!(list1.contains("reddit.com"), "{list1}");
    assert!(list1.contains("youtube.com"), "{list1}");

    run_ok(dir.path(), "2026-06-01 08:30:00", &["remove", "youtube.com"]);
    let list2 = run_ok(dir.path(), "2026-06-01 08:30:00", &["list"]);
    assert!(list2.contains("reddit.com"), "{list2}");
    assert!(!list2.contains("youtube.com"), "{list2}");

    // Set schedule and enter window
    run_ok(
        dir.path(),
        "2026-06-01 08:30:00",
        &["schedule", "set", "mon-fri", "09:00-17:00"],
    );
    run_ok(dir.path(), "2026-06-01 09:00:00", &["enforce"]);

    // Verify dnsmasq.conf, resolv.conf, and resolved drop-in are installed
    let dnsmasq_conf =
        fs::read_to_string(dir.path().join("etc/gauntlet/dnsmasq.conf")).unwrap();
    assert!(dnsmasq_conf.contains("address=/reddit.com/#\n"), "{dnsmasq_conf}");
    assert!(
        fs::read_to_string(dir.path().join("etc/resolv.conf"))
            .unwrap()
            .contains("nameserver 127.0.0.1")
    );
    assert!(dir
        .path()
        .join("etc/systemd/resolved.conf.d/gauntlet.conf")
        .exists());

    // During window: `gauntlet remove reddit.com` MUST fail with exact 3-part PRD message
    let rem_err = run_err(dir.path(), "2026-06-01 09:05:00", &["remove", "reddit.com"]);
    let stderr = String::from_utf8_lossy(&rem_err.stderr);
    assert!(
        stderr.contains("Cannot remove reddit.com: a window is active (until Mon 17:00)."),
        "stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("Rules can be added but not removed during a window."),
        "stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("Add more with `gauntlet add <domain>` or wait until the window ends."),
        "stderr:\n{stderr}"
    );

    // During window: `gauntlet add` MUST still succeed and immediately update dnsmasq.conf!
    run_ok(dir.path(), "2026-06-01 09:06:00", &["add", "news.ycombinator.com"]);
    let dnsmasq_conf2 =
        fs::read_to_string(dir.path().join("etc/gauntlet/dnsmasq.conf")).unwrap();
    assert!(
        dnsmasq_conf2.contains("address=/news.ycombinator.com/#\n"),
        "{dnsmasq_conf2}"
    );

    // Exit window -> DNS restored to exact pre-window symlink & resolved drop-in removed
    run_ok(dir.path(), "2026-06-01 17:00:00", &["enforce"]);
    assert!(!dir
        .path()
        .join("etc/systemd/resolved.conf.d/gauntlet.conf")
        .exists());
    assert!(fs::symlink_metadata(dir.path().join("etc/resolv.conf"))
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(
        fs::read_link(dir.path().join("etc/resolv.conf"))
            .unwrap()
            .to_string_lossy(),
        "../run/systemd/resolve/stub-resolv.conf"
    );

    // Outside window: remove now succeeds
    run_ok(dir.path(), "2026-06-01 17:01:00", &["remove", "reddit.com"]);
    let list3 = run_ok(dir.path(), "2026-06-01 17:01:00", &["list"]);
    assert!(!list3.contains("reddit.com"), "{list3}");
    assert!(list3.contains("news.ycombinator.com"), "{list3}");
}
