use crate::fsutil;
use crate::paths::Paths;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

pub const BACKUP_SCHEMA_VERSION: u32 = 1;
pub const GAUNTLET_SUDOERS_FILENAME: &str = "99-gauntlet";
const MANAGED_ADMIN_GROUPS: [&str; 2] = ["sudo", "admin"];
const ROOT_EQUIV_GROUPS: [&str; 3] = ["docker", "lxd", "disk"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SudoBackup {
    pub schema_version: u32,
    pub target_user: String,
    pub groups: Vec<String>,
    pub created_at_unix: i64,
    pub sha256: String,
}

impl SudoBackup {
    pub fn new(target_user: String, mut groups: Vec<String>, created_at_unix: i64) -> Self {
        groups.sort();
        groups.dedup();
        let sha256 = compute_checksum(BACKUP_SCHEMA_VERSION, &target_user, &groups, created_at_unix);
        Self {
            schema_version: BACKUP_SCHEMA_VERSION,
            target_user,
            groups,
            created_at_unix,
            sha256,
        }
    }

    pub fn verify(&self, expected_user: &str) -> Result<()> {
        if self.schema_version != BACKUP_SCHEMA_VERSION {
            bail!(
                "unsupported sudo backup schema version {}",
                self.schema_version
            );
        }
        if self.target_user != expected_user {
            bail!(
                "sudo backup target user `{}` does not match configured user `{expected_user}`",
                self.target_user
            );
        }
        if self.groups.is_empty() {
            bail!("sudo backup has no admin groups recorded");
        }
        for grp in &self.groups {
            if !MANAGED_ADMIN_GROUPS.contains(&grp.as_str()) {
                bail!("sudo backup contains unexpected group `{grp}`");
            }
        }
        let expected = compute_checksum(
            self.schema_version,
            &self.target_user,
            &self.groups,
            self.created_at_unix,
        );
        if self.sha256 != expected {
            bail!("sudo backup checksum mismatch (backup may be corrupted)");
        }
        Ok(())
    }
}

fn compute_checksum(schema_version: u32, user: &str, groups: &[String], created_at: i64) -> String {
    let mut hasher = Sha256::new();
    let payload = format!(
        "v{schema_version}\n{user}\n{}\n{created_at}\n",
        groups.join(",")
    );
    hasher.update(payload.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

pub fn is_valid_unix_username(name: &str) -> bool {
    if name.is_empty() || name.len() > 32 {
        return false;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Write primary backup + last-known-good copy atomically and re-read both to verify (SEC-5).
pub fn write_verified_backup(
    paths: &Paths,
    target_user: &str,
    groups: Vec<String>,
    now_unix: i64,
) -> Result<SudoBackup> {
    if !is_valid_unix_username(target_user) {
        bail!("refusing to write backup for invalid username `{target_user}`");
    }
    if groups.is_empty() {
        bail!("cannot create sudo backup: user `{target_user}` has no admin groups");
    }

    let backup = SudoBackup::new(target_user.to_string(), groups, now_unix);
    backup.verify(target_user)?;

    let mut bytes = serde_json::to_vec_pretty(&backup).context("failed to serialize backup")?;
    bytes.push(b'\n');

    fsutil::atomic_write(&paths.sudo_backup_file(), &bytes, 0o600, 0o700)?;
    let reread_primary = load_and_verify_file(&paths.sudo_backup_file(), target_user)
        .context("post-write verification of primary sudo backup failed")?;

    fsutil::atomic_write(&paths.sudo_backup_last_good_file(), &bytes, 0o600, 0o700)?;
    let _ = load_and_verify_file(&paths.sudo_backup_last_good_file(), target_user)
        .context("post-write verification of last-known-good sudo backup failed")?;

    Ok(reread_primary)
}

/// Strictly verify the primary backup file (used before removing sudo — SEC-5).
pub fn load_and_verify_primary_backup(paths: &Paths, expected_user: &str) -> Result<SudoBackup> {
    load_and_verify_file(&paths.sudo_backup_file(), expected_user)
}

/// Load the best verified backup for restoration (primary first, fallback to last-known-good).
pub fn load_best_verified_backup(paths: &Paths, expected_user: &str) -> Result<(SudoBackup, bool)> {
    match load_and_verify_file(&paths.sudo_backup_file(), expected_user) {
        Ok(b) => Ok((b, false)),
        Err(primary_err) => {
            let fallback = load_and_verify_file(&paths.sudo_backup_last_good_file(), expected_user)
                .with_context(|| {
                    format!("primary backup invalid ({primary_err}); last-known-good backup also unavailable")
                })?;
            Ok((fallback, true))
        }
    }
}

fn load_and_verify_file(path: &Path, expected_user: &str) -> Result<SudoBackup> {
    if !path.exists() {
        bail!("backup file {} does not exist", path.display());
    }
    let raw =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    let backup: SudoBackup =
        serde_json::from_str(&raw).with_context(|| format!("failed to parse {}", path.display()))?;
    backup.verify(expected_user)?;
    Ok(backup)
}

#[derive(Debug, Clone, Default)]
pub struct PreflightReport {
    pub sudo_window_supported: bool,
    pub unsupported_reason: Option<String>,
    pub admin_groups: Vec<String>,
    pub root_equiv_groups: Vec<String>,
    pub other_sudo_users: Vec<String>,
    pub root_password_set: bool,
    pub root_scheduled_jobs: Vec<String>,
    pub warnings: Vec<String>,
}

/// Pre-flight check run at `gauntlet init` to discover every way `target_user`
/// gets sudo and gather security warnings (T4, T5, T6).
pub fn run_preflight(paths: &Paths, target_user: &str) -> Result<PreflightReport> {
    let mut report = PreflightReport::default();

    let groups_map = parse_group_file(&paths.group_file)?;
    let user_groups = groups_for_user(&groups_map, target_user);

    for &grp in &MANAGED_ADMIN_GROUPS {
        if user_groups.contains(grp) {
            report.admin_groups.push(grp.to_string());
        }
    }
    for &grp in &ROOT_EQUIV_GROUPS {
        if user_groups.contains(grp) {
            report.root_equiv_groups.push(grp.to_string());
        }
    }

    let mut others = BTreeSet::new();
    for &grp in &MANAGED_ADMIN_GROUPS {
        if let Some(members) = groups_map.get(grp) {
            for m in members {
                if m != target_user && !m.is_empty() {
                    others.insert(m.clone());
                }
            }
        }
    }
    report.other_sudo_users = others.into_iter().collect();

    // Scan /etc/sudoers and /etc/sudoers.d/* for unhandled sudo grants.
    let unhandled = find_unhandled_sudoers_rules(paths, target_user, &user_groups)?;

    // If the user is currently locked by an active Gauntlet window, their admin
    // group may temporarily be removed while a verified backup exists.
    let has_verified_backup = load_and_verify_primary_backup(paths, target_user).is_ok();

    if let Some(reason) = unhandled {
        report.sudo_window_supported = false;
        report.unsupported_reason = Some(reason.clone());
        report.warnings.push(format!(
            "Sudo window disabled: {reason}."
        ));
    } else if report.admin_groups.is_empty() && !has_verified_backup {
        let reason = format!("user `{target_user}` is not in the `sudo` or `admin` group");
        report.sudo_window_supported = false;
        report.unsupported_reason = Some(reason.clone());
        report.warnings.push(format!("Sudo window disabled: {reason}."));
    } else {
        report.sudo_window_supported = true;
    }

    if !paths.skip_sudo_cmds {
        if check_root_password_set() {
            report.root_password_set = true;
            report.warnings.push(
                "Root account has a password set (`su` can bypass the sudo window). Lock it with `sudo passwd -l root`."
                    .to_string(),
            );
        }
        let jobs = detect_root_scheduled_jobs(paths);
        if !jobs.is_empty() {
            report.warnings.push(format!(
                "Pre-existing root scheduled jobs detected: {}. Review these if they could alter Gauntlet during a window.",
                jobs.join(", ")
            ));
            report.root_scheduled_jobs = jobs;
        }
    }

    if !report.other_sudo_users.is_empty() {
        report.warnings.push(format!(
            "Other sudo-capable users exist: {}.",
            report.other_sudo_users.join(", ")
        ));
    }

    if !report.root_equiv_groups.is_empty() {
        report.warnings.push(format!(
            "User `{target_user}` is in root-equivalent group(s): {} (can bypass sudo window).",
            report.root_equiv_groups.join(", ")
        ));
    }

    Ok(report)
}

/// Inspect current root-equivalent group memberships for `gauntlet status` (T5).
pub fn current_root_equiv_groups(paths: &Paths, target_user: &str) -> Vec<String> {
    let Ok(groups_map) = parse_group_file(&paths.group_file) else {
        return Vec::new();
    };
    let user_groups = groups_for_user(&groups_map, target_user);
    ROOT_EQUIV_GROUPS
        .iter()
        .filter(|&&g| user_groups.contains(g))
        .map(|&g| g.to_string())
        .collect()
}

fn find_unhandled_sudoers_rules(
    paths: &Paths,
    target_user: &str,
    user_groups: &HashSet<String>,
) -> Result<Option<String>> {
    if paths.sudoers_file.exists() {
        let content = fs::read_to_string(&paths.sudoers_file)
            .with_context(|| format!("failed to read {}", paths.sudoers_file.display()))?;
        if let Some(reason) = scan_sudoers_content(
            &paths.sudoers_file.display().to_string(),
            &content,
            target_user,
            user_groups,
        ) {
            return Ok(Some(reason));
        }
    }

    if paths.sudoers_d_dir.is_dir() {
        let mut entries: Vec<_> = fs::read_dir(&paths.sudoers_d_dir)
            .with_context(|| format!("failed to read {}", paths.sudoers_d_dir.display()))?
            .filter_map(|e| e.ok())
            .collect();
        entries.sort_by_key(|e| e.file_name());

        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            // sudo skips filenames containing '.' or ending in '~', and README
            if name == GAUNTLET_SUDOERS_FILENAME
                || name == "README"
                || name.contains('.')
                || name.ends_with('~')
            {
                continue;
            }
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let content = fs::read_to_string(&path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            if let Some(reason) = scan_sudoers_content(
                &path.display().to_string(),
                &content,
                target_user,
                user_groups,
            ) {
                return Ok(Some(reason));
            }
            // Any sudoers.d file sorting AFTER `99-gauntlet` granting %sudo/%admin
            // would override our `!ALL` rule for already-open sessions.
            if name.as_str() > GAUNTLET_SUDOERS_FILENAME
                && grants_managed_admin_group(&content)
            {
                return Ok(Some(format!(
                    "sudoers file {} sorts after 99-gauntlet",
                    path.display()
                )));
            }
        }
    }

    Ok(None)
}

fn scan_sudoers_content(
    source_label: &str,
    content: &str,
    target_user: &str,
    user_groups: &HashSet<String>,
) -> Option<String> {
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with('@')
            || line.starts_with("Defaults")
            || line.starts_with("User_Alias")
            || line.starts_with("Runas_Alias")
            || line.starts_with("Host_Alias")
            || line.starts_with("Cmnd_Alias")
        {
            continue;
        }
        let Some(subject) = line.split_whitespace().next() else {
            continue;
        };
        if subject == target_user {
            return Some(format!(
                "direct sudo rule for `{target_user}` in {source_label}"
            ));
        }
        if let Some(group_name) = subject.strip_prefix('%') {
            let group_clean = group_name.trim_start_matches(':');
            if !MANAGED_ADMIN_GROUPS.contains(&group_clean) && user_groups.contains(group_clean) {
                return Some(format!(
                    "unhandled group sudo rule `%{group_clean}` in {source_label}"
                ));
            }
        }
    }
    None
}

fn grants_managed_admin_group(content: &str) -> bool {
    content.lines().any(|raw| {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('@') {
            return false;
        }
        line.split_whitespace()
            .next()
            .and_then(|s| s.strip_prefix('%'))
            .is_some_and(|g| MANAGED_ADMIN_GROUPS.contains(&g))
    })
}

fn check_root_password_set() -> bool {
    let Ok(out) = Command::new("passwd")
        .args(["-S", "root"])
        .stdin(Stdio::null())
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_whitespace().nth(1) == Some("P")
}

fn detect_root_scheduled_jobs(paths: &Paths) -> Vec<String> {
    let mut found = Vec::new();
    let root_crontab = Path::new("/var/spool/cron/crontabs/root");
    if let Ok(raw) = fs::read_to_string(root_crontab) {
        if raw.lines().any(|l| {
            let t = l.trim();
            !t.is_empty() && !t.starts_with('#')
        }) {
            found.push(root_crontab.display().to_string());
        }
    }

    let at_dir = Path::new("/var/spool/cron/atjobs");
    if let Ok(entries) = fs::read_dir(at_dir) {
        let count = entries
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy() != ".SEQ")
            .count();
        if count > 0 {
            found.push(format!("{} `at` job(s)", count));
        }
    }

    if let Ok(entries) = fs::read_dir(&paths.systemd_dir) {
        for entry in entries.filter_map(|e| e.ok()) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".timer") && name != "gauntlet-enforce.timer" {
                found.push(format!("timer {name}"));
            }
        }
    }

    found
}

/// Render `/etc/sudoers.d/99-gauntlet` from validated structured state (SEC-3).
/// The explicit `!ALL` rule denies all commands even in already-open terminals
/// that still hold the cached `sudo` group in kernel supplementary groups (T3),
/// and the subsequent line whitelists ONLY `/usr/bin/gauntlet add *` (SEC-8).
pub fn render_whitelist_sudoers(target_user: &str) -> Result<String> {
    if !is_valid_unix_username(target_user) {
        bail!("invalid username `{target_user}` for sudoers rendering");
    }
    Ok(format!(
        "# Managed by Gauntlet during an active window. Do not edit by hand.\n\
         # Removed automatically when the window ends (or via `gauntlet recover`).\n\
         {target_user} ALL=(ALL:ALL) !ALL\n\
         {target_user} ALL=(root) /usr/bin/gauntlet add *\n"
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowStartOutcome {
    Locked { ended_root_shells: usize },
    SkippedFailOpen(String),
}

/// Apply the sudo window following the exact PRD transition order:
/// verify backup -> validate new sudoers with `visudo -cf` -> install whitelist ->
/// remove group membership -> invalidate cached sudo credentials -> end pre-window root shells.
/// Each step is idempotent. Fails toward access (SEC-5) if backup or validation fails.
pub fn apply_window_start(paths: &Paths, target_user: &str) -> Result<WindowStartOutcome> {
    // 1. Verify backup exists and checksum matches (SEC-5: never remove sudo without valid backup).
    let backup = match load_and_verify_primary_backup(paths, target_user) {
        Ok(b) => b,
        Err(err) => {
            return Ok(WindowStartOutcome::SkippedFailOpen(format!(
                "off — sudo backup verification failed ({err}); sudo left intact"
            )));
        }
    };

    // 2. Render whitelist from structured state & validate with `visudo -cf`.
    let sudoers_text = render_whitelist_sudoers(&backup.target_user)?;
    let staged = paths.config_dir.join("99-gauntlet.staged");
    fsutil::atomic_write(&staged, sudoers_text.as_bytes(), 0o440, 0o700)?;

    if !paths.skip_sudo_cmds {
        let check = Command::new("visudo")
            .args(["-cf"])
            .arg(&staged)
            .stdin(Stdio::null())
            .output()
            .context("failed to run `visudo -cf`")?;
        if !check.status.success() {
            let _ = fs::remove_file(&staged);
            let stderr = String::from_utf8_lossy(&check.stderr);
            return Ok(WindowStartOutcome::SkippedFailOpen(format!(
                "off — visudo validation failed ({}); sudo left intact",
                stderr.trim()
            )));
        }
    }

    // 3. Install `/etc/sudoers.d/99-gauntlet` atomically (`0440`).
    fsutil::atomic_write(
        &paths.gauntlet_sudoers_file(),
        sudoers_text.as_bytes(),
        0o440,
        0o755,
    )?;
    let _ = fs::remove_file(&staged);

    // 4. Remove group membership (idempotent: only remove groups still present).
    if !paths.skip_sudo_cmds {
        let groups_map = parse_group_file(&paths.group_file)?;
        let current = groups_for_user(&groups_map, &backup.target_user);
        for grp in &backup.groups {
            if current.contains(grp.as_str()) {
                run_cmd("gpasswd", &["-d", &backup.target_user, grp])
                    .with_context(|| format!("failed to remove `{}` from `{grp}`", backup.target_user))?;
            }
        }
    }

    // 5. Invalidate cached sudo credentials (classic sudo + sudo-rs, by UID and username — T2).
    if !paths.skip_sudo_cmds {
        invalidate_sudo_timestamps(paths, &backup.target_user);
    }

    // 6. End pre-window root shells (`sudo -s`, `sudo -i`, including inside tmux — T1).
    let ended_root_shells = if !paths.skip_sudo_cmds {
        terminate_pre_window_root_shells(paths, &backup.target_user)
    } else {
        0
    };

    Ok(WindowStartOutcome::Locked { ended_root_shells })
}

#[derive(Debug, Clone, Default)]
pub struct WindowRestoreReport {
    pub used_last_good_backup: bool,
    pub restored_groups: Vec<String>,
    pub removed_sudoers_file: bool,
    pub verified: bool,
}

/// End the sudo window (or run `gauntlet recover`) in the exact PRD order:
/// restore group membership -> remove whitelist -> verify. Idempotent.
pub fn apply_window_end(paths: &Paths, target_user: &str) -> Result<WindowRestoreReport> {
    let mut report = WindowRestoreReport::default();

    let backup_opt = load_best_verified_backup(paths, target_user).ok();
    if let Some((backup, used_last_good)) = &backup_opt {
        report.used_last_good_backup = *used_last_good;

        // 1. Restore group membership.
        if !paths.skip_sudo_cmds {
            let groups_map = parse_group_file(&paths.group_file)?;
            let current = groups_for_user(&groups_map, &backup.target_user);
            for grp in &backup.groups {
                if !current.contains(grp.as_str()) {
                    run_cmd("usermod", &["-aG", grp, &backup.target_user]).with_context(|| {
                        format!("failed to restore `{}` to `{grp}`", backup.target_user)
                    })?;
                    report.restored_groups.push(grp.clone());
                }
            }
        }
    }

    // 2. Remove `/etc/sudoers.d/99-gauntlet`.
    let sudoers_dropin = paths.gauntlet_sudoers_file();
    if sudoers_dropin.exists() {
        fs::remove_file(&sudoers_dropin)
            .with_context(|| format!("failed to remove {}", sudoers_dropin.display()))?;
        report.removed_sudoers_file = true;
    }

    // 3. Verify all backed-up groups are present and drop-in is gone.
    if let Some((backup, _)) = backup_opt {
        if paths.skip_sudo_cmds {
            report.verified = !sudoers_dropin.exists();
        } else {
            let groups_map = parse_group_file(&paths.group_file)?;
            let current = groups_for_user(&groups_map, &backup.target_user);
            let all_groups_restored = backup.groups.iter().all(|g| current.contains(g.as_str()));
            report.verified = all_groups_restored && !sudoers_dropin.exists();
            if !all_groups_restored {
                bail!(
                    "verification failed: user `{}` is not back in all backed-up groups ({})",
                    backup.target_user,
                    backup.groups.join(", ")
                );
            }
        }
    } else {
        report.verified = !sudoers_dropin.exists();
    }

    Ok(report)
}

fn run_cmd(program: &str, args: &[&str]) -> Result<()> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("failed to execute `{program}`"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "`{program} {}` exited with {}: {}",
            args.join(" "),
            output.status,
            stderr.trim()
        );
    }
    Ok(())
}

fn invalidate_sudo_timestamps(paths: &Paths, target_user: &str) {
    let uid_str = lookup_uid(&paths.passwd_file, target_user).map(|u| u.to_string());
    let ts_dirs = [
        "/run/sudo/ts",
        "/var/run/sudo/ts",
        "/run/sudo-rs/ts",
        "/var/lib/sudo/ts",
    ];
    for dir in ts_dirs {
        let base = Path::new(dir);
        if !base.is_dir() {
            continue;
        }
        let _ = fs::remove_file(base.join(target_user));
        if let Some(ref uid) = uid_str {
            let _ = fs::remove_file(base.join(uid));
        }
    }
}

#[derive(Debug, Clone)]
struct ProcInfo {
    pid: i32,
    ppid: i32,
    comm: String,
    euid: u32,
    loginuid: Option<u32>,
}

/// Terminate pre-window root shells (`sudo -s`, `sudo -i`, `sudo bash`, etc.,
/// including inside `tmux`) belonging to `target_user`, without touching
/// `gauntlet`'s own ancestor chain or system daemons (`sshd`, `systemd`, `cron`).
fn terminate_pre_window_root_shells(paths: &Paths, target_user: &str) -> usize {
    let Some(target_uid) = lookup_uid(&paths.passwd_file, target_user) else {
        return 0;
    };

    let procs = read_proc_table();
    let self_pid = std::process::id() as i32;
    let mut protected_pids = collect_ancestors(&procs, self_pid);

    // Also protect any concurrent `gauntlet` invocation (e.g. `sudo gauntlet init`
    // or `sudo gauntlet add`) and its ancestor chain so the 1-minute timer never
    // terminates an active Gauntlet CLI command mid-run.
    for p in procs.values() {
        if p.comm == "gauntlet" {
            protected_pids.extend(collect_ancestors(&procs, p.pid));
        }
    }

    let targets: Vec<i32> = procs
        .values()
        .filter(|p| {
            if protected_pids.contains(&p.pid) || p.pid <= 1 {
                return false;
            }
            if p.euid != 0 {
                return false;
            }
            if p.loginuid != Some(target_uid) {
                return false;
            }
            is_elevated_user_session(&procs, p, target_uid)
        })
        .map(|p| p.pid)
        .collect();

    if targets.is_empty() {
        return 0;
    }

    for &pid in &targets {
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
    thread::sleep(Duration::from_millis(250));
    for &pid in &targets {
        if Path::new(&format!("/proc/{pid}")).exists() {
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }

    targets.len()
}

fn is_elevated_user_session(
    procs: &HashMap<i32, ProcInfo>,
    proc_info: &ProcInfo,
    target_uid: u32,
) -> bool {
    let mut cur = Some(proc_info);
    let mut depth = 0;
    while let Some(p) = cur {
        if depth > 64 {
            break;
        }
        depth += 1;
        if p.loginuid == Some(target_uid)
            && matches!(p.comm.as_str(), "sudo" | "sudo-rs" | "su" | "pkexec")
        {
            return true;
        }
        if p.ppid <= 1 {
            break;
        }
        cur = procs.get(&p.ppid);
    }
    false
}

fn collect_ancestors(procs: &HashMap<i32, ProcInfo>, start_pid: i32) -> HashSet<i32> {
    let mut set = HashSet::new();
    let mut cur = start_pid;
    for _ in 0..64 {
        if cur <= 1 || !set.insert(cur) {
            break;
        }
        match procs.get(&cur) {
            Some(p) => cur = p.ppid,
            None => break,
        }
    }
    set
}

fn read_proc_table() -> HashMap<i32, ProcInfo> {
    let mut map = HashMap::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return map;
    };
    for entry in entries.filter_map(|e| e.ok()) {
        let name = entry.file_name();
        let Ok(pid) = name.to_string_lossy().parse::<i32>() else {
            continue;
        };
        if let Some(info) = read_proc_info(pid) {
            map.insert(pid, info);
        }
    }
    map
}

fn read_proc_info(pid: i32) -> Option<ProcInfo> {
    let stat_raw = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let open_paren = stat_raw.find('(')?;
    let close_paren = stat_raw.rfind(')')?;
    let comm = stat_raw[open_paren + 1..close_paren].to_string();
    let rest = stat_raw.get(close_paren + 2..)?;
    let mut fields = rest.split_whitespace();
    let _state = fields.next()?;
    let ppid = fields.next()?.parse::<i32>().ok()?;

    let status_raw = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let mut euid = u32::MAX;
    for line in status_raw.lines() {
        if let Some(uid_vals) = line.strip_prefix("Uid:") {
            if let Some(eff) = uid_vals.split_whitespace().nth(1) {
                euid = eff.parse::<u32>().unwrap_or(u32::MAX);
            }
            break;
        }
    }

    let loginuid = fs::read_to_string(format!("/proc/{pid}/loginuid"))
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&uid| uid != u32::MAX);

    Some(ProcInfo {
        pid,
        ppid,
        comm,
        euid,
        loginuid,
    })
}

pub fn parse_group_file(path: &Path) -> Result<HashMap<String, Vec<String>>> {
    let raw =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    let mut map = HashMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = trimmed.split(':').collect();
        if parts.len() < 4 {
            continue;
        }
        let name = parts[0].to_string();
        let members: Vec<String> = parts[3]
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        map.insert(name, members);
    }
    Ok(map)
}

pub fn groups_for_user(groups_map: &HashMap<String, Vec<String>>, user: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    for (grp, members) in groups_map {
        if members.iter().any(|m| m == user) {
            out.insert(grp.clone());
        }
    }
    out
}

pub fn lookup_uid(passwd_path: &Path, user: &str) -> Option<u32> {
    let raw = fs::read_to_string(passwd_path).ok()?;
    for line in raw.lines() {
        let parts: Vec<&str> = line.split(':').collect();
        if parts.len() >= 3 && parts[0] == user {
            return parts[2].parse::<u32>().ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn backup_checksum_detects_corruption() {
        let dir = tempdir().unwrap();
        let paths = Paths::for_test(dir.path());
        write_verified_backup(&paths, "alice", vec!["sudo".into()], 1_700_000_000).unwrap();

        assert!(load_and_verify_primary_backup(&paths, "alice").is_ok());

        // Corrupt primary backup
        let mut raw = fs::read_to_string(paths.sudo_backup_file()).unwrap();
        raw = raw.replace("sudo", "admin");
        fs::write(paths.sudo_backup_file(), raw).unwrap();

        // Primary check MUST fail (SEC-5: prevents removing sudo)
        assert!(load_and_verify_primary_backup(&paths, "alice").is_err());

        // Recovery fallback to last-known-good MUST succeed
        let (fallback, used_last_good) = load_best_verified_backup(&paths, "alice").unwrap();
        assert!(used_last_good);
        assert_eq!(fallback.groups, vec!["sudo"]);
    }

    #[test]
    fn preflight_detects_unhandled_user_sudoers_rule() {
        let dir = tempdir().unwrap();
        let paths = Paths::for_test(dir.path());

        let ok_report = run_preflight(&paths, "alice").unwrap();
        assert!(ok_report.sudo_window_supported);
        assert_eq!(ok_report.admin_groups, vec!["sudo"]);

        // Add direct NOPASSWD user line in /etc/sudoers.d/90-cloud-init-users
        fs::write(
            paths.sudoers_d_dir.join("90-cloud-init-users"),
            "alice ALL=(ALL) NOPASSWD:ALL\n",
        )
        .unwrap();
        let blocked_report = run_preflight(&paths, "alice").unwrap();
        assert!(!blocked_report.sudo_window_supported);
        assert!(blocked_report
            .unsupported_reason
            .unwrap()
            .contains("90-cloud-init-users"));
    }

    #[test]
    fn corrupt_backup_fails_open_on_window_start() {
        let dir = tempdir().unwrap();
        let paths = Paths::for_test(dir.path());
        write_verified_backup(&paths, "alice", vec!["sudo".into()], 1_700_000_000).unwrap();

        // Corrupt the primary backup before window start
        fs::write(paths.sudo_backup_file(), "{ corrupt json").unwrap();

        let outcome = apply_window_start(&paths, "alice").unwrap();
        match outcome {
            WindowStartOutcome::SkippedFailOpen(msg) => {
                assert!(msg.contains("sudo left intact"), "msg: {msg}");
            }
            WindowStartOutcome::Locked { .. } => panic!("must NOT lock when backup is corrupt"),
        }
        assert!(!paths.gauntlet_sudoers_file().exists());
    }
}
