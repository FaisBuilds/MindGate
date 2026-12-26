use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;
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

fn gauntlet_cmd(root: &Path, now: &str, skip_dns: bool) -> Command {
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
        .env("GAUNTLET_DNSMASQ_BIN", root.join("usr/sbin/missing-dnsmasq"))
        .env("GAUNTLET_POLICY_ROOT", root)
        .env("GAUNTLET_NO_SYSTEMCTL", "1")
        .env("GAUNTLET_NO_SUDO_CMDS", "1")
        .env("GAUNTLET_NO_NFT_CMDS", "1")
        .env("GAUNTLET_NOW", now)
        .env("NO_COLOR", "1")
        .env("USER", "testuser")
        .env_remove("SUDO_USER");
    if skip_dns {
        cmd.env("GAUNTLET_NO_DNS_CMDS", "1");
    }
    cmd
}

fn run_ok(root: &Path, now: &str, args: &[&str]) -> String {
    let out = gauntlet_cmd(root, now, true).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "expected success for {:?}\nstdout: {}\nstderr: {}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn browser_policies_persist_outside_window_while_firewall_and_dns_teardown() {
    let dir = tempdir().unwrap();
    init_sandbox(dir.path());

    // Simulate installed browsers: Snap Firefox, Snap Chromium, Chrome, and uncovered LibreWolf
    fs::create_dir_all(dir.path().join("snap/firefox")).unwrap();
    fs::create_dir_all(dir.path().join("var/snap/chromium/current")).unwrap();
    fs::create_dir_all(dir.path().join("opt/google/chrome")).unwrap();
    fs::create_dir_all(dir.path().join("usr/bin")).unwrap();
    fs::write(dir.path().join("usr/bin/librewolf"), "").unwrap();

    run_ok(dir.path(), "2026-06-01 08:30:00", &["init", "--no-trial"]);
    run_ok(dir.path(), "2026-06-01 08:30:00", &["add", "reddit.com"]);
    run_ok(
        dir.path(),
        "2026-06-01 08:30:00",
        &["schedule", "set", "mon-fri", "09:00-17:00"],
    );

    // Browser policies must exist RIGHT AFTER `init` (outside window)
    let ff_pol = dir.path().join("etc/firefox/policies/policies.json");
    let snap_ch_pol = dir
        .path()
        .join("var/snap/chromium/current/policies/managed/gauntlet-doh.json");
    let chrome_pol = dir
        .path()
        .join("etc/opt/chrome/policies/managed/gauntlet-doh.json");
    assert!(ff_pol.exists());
    assert!(snap_ch_pol.exists());
    assert!(chrome_pol.exists());

    let status_out = run_ok(dir.path(), "2026-06-01 08:30:05", &["status"]);
    assert!(status_out.contains("Firefox (snap)"), "{status_out}");
    assert!(status_out.contains("Chromium (snap)"), "{status_out}");
    assert!(status_out.contains("Google Chrome"), "{status_out}");
    assert!(status_out.contains("LibreWolf"), "{status_out}");
    assert!(status_out.contains("Firewall:    standby"), "{status_out}");
    assert!(!dir.path().join("etc/gauntlet/gauntlet.nft").exists());

    // Enter window -> nftables + DoH dnsmasq rules installed
    run_ok(dir.path(), "2026-06-01 09:00:00", &["enforce"]);
    let nft = fs::read_to_string(dir.path().join("etc/gauntlet/gauntlet.nft")).unwrap();
    assert!(nft.contains("table inet gauntlet"), "{nft}");
    assert!(nft.contains("th dport 53 redirect to :53"), "{nft}");
    assert!(nft.contains("th dport 853 drop"), "{nft}");
    assert!(nft.contains("meta skuid 65534 return"), "{nft}");

    let dnsmasq = fs::read_to_string(dir.path().join("etc/gauntlet/dnsmasq.conf")).unwrap();
    assert!(dnsmasq.contains("address=/use-application-dns.net/\n"));
    assert!(dnsmasq.contains("address=/dns.google/#\n"));
    assert!(dnsmasq.contains("address=/cloudflare-dns.com/#\n"));

    // Exit window -> firewall & DNS torn down, browser policies PERSIST
    run_ok(dir.path(), "2026-06-01 17:00:00", &["enforce"]);
    assert!(!dir.path().join("etc/gauntlet/gauntlet.nft").exists());
    assert!(fs::symlink_metadata(dir.path().join("etc/resolv.conf"))
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(ff_pol.exists(), "Firefox policy must persist outside window");
    assert!(
        chrome_pol.exists(),
        "Chrome policy must persist outside window"
    );
}

#[test]
fn local_resolver_down_over_60_seconds_triggers_loud_fail_open() {
    let dir = tempdir().unwrap();
    init_sandbox(dir.path());

    // Init & enter window normally first (skip_dns=true)
    run_ok(dir.path(), "2026-06-01 08:30:00", &["init", "--no-trial"]);
    run_ok(dir.path(), "2026-06-01 08:30:00", &["add", "reddit.com"]);
    run_ok(
        dir.path(),
        "2026-06-01 08:30:00",
        &["schedule", "set", "mon-fri", "09:00-17:00"],
    );
    run_ok(dir.path(), "2026-06-01 09:00:00", &["enforce"]);
    assert!(dir.path().join("etc/gauntlet/gauntlet.nft").exists());
    assert!(fs::read_to_string(dir.path().join("etc/resolv.conf"))
        .unwrap()
        .contains("127.0.0.1"));

    // Tick 1 with broken/missing dnsmasq (skip_dns=false, missing-dnsmasq binary) at 09:01:00
    let t1 = gauntlet_cmd(dir.path(), "2026-06-01 09:01:00", false)
        .arg("enforce")
        .output()
        .unwrap();
    assert!(t1.status.success());
    let t1_err = String::from_utf8_lossy(&t1.stderr);
    assert!(t1_err.contains("WARN [GAUNTLET DNS]"), "{t1_err}");
    // Firewall must NOT remain trapping traffic when resolver is down
    assert!(!dir.path().join("etc/gauntlet/gauntlet.nft").exists());

    // Tick 2 at 09:02:00 (60s later, still down!) -> MUST fail open loudly & restore resolv.conf!
    let t2 = gauntlet_cmd(dir.path(), "2026-06-01 09:02:00", false)
        .arg("enforce")
        .output()
        .unwrap();
    assert!(t2.status.success());
    let t2_err = String::from_utf8_lossy(&t2.stderr);
    assert!(t2_err.contains("ERROR [GAUNTLET FAIL-OPEN]"), "{t2_err}");

    // Normal resolv.conf symlink restored so internet is never left broken
    assert!(fs::symlink_metadata(dir.path().join("etc/resolv.conf"))
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(!dir.path().join("etc/gauntlet/gauntlet.nft").exists());

    let st = run_ok(dir.path(), "2026-06-01 09:02:05", &["status"]);
    assert!(st.contains("FAIL-OPEN"), "{st}");
}
