use chrono::{DateTime, Local, TimeZone};
use std::env;
use std::path::PathBuf;

pub const DEFAULT_CONFIG_DIR: &str = "/etc/gauntlet";
pub const DEFAULT_STATE_DIR: &str = "/var/lib/gauntlet";
pub const DEFAULT_SYSTEMD_DIR: &str = "/etc/systemd/system";
pub const DEFAULT_SYSTEMD_RUN_DIR: &str = "/run/systemd/system";
pub const DEFAULT_SUDOERS_FILE: &str = "/etc/sudoers";
pub const DEFAULT_SUDOERS_D_DIR: &str = "/etc/sudoers.d";
pub const DEFAULT_GROUP_FILE: &str = "/etc/group";
pub const DEFAULT_PASSWD_FILE: &str = "/etc/passwd";
pub const DEFAULT_RESOLV_CONF: &str = "/etc/resolv.conf";
pub const DEFAULT_RESOLVED_CONF_D: &str = "/etc/systemd/resolved.conf.d";
pub const DEFAULT_UPSTREAM_RESOLV: &str = "/run/systemd/resolve/resolv.conf";
pub const DEFAULT_DNSMASQ_BIN: &str = "/usr/sbin/dnsmasq";
pub const DEFAULT_NFT_BIN: &str = "/usr/sbin/nft";

#[derive(Debug, Clone)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub state_dir: PathBuf,
    pub systemd_dir: PathBuf,
    pub systemd_run_dir: PathBuf,
    pub sudoers_file: PathBuf,
    pub sudoers_d_dir: PathBuf,
    pub group_file: PathBuf,
    pub passwd_file: PathBuf,
    pub resolv_conf: PathBuf,
    pub resolved_conf_d: PathBuf,
    pub upstream_resolv: PathBuf,
    pub dnsmasq_bin: PathBuf,
    pub nft_bin: PathBuf,
    pub policy_root: PathBuf,
    pub skip_systemctl: bool,
    pub skip_sudo_cmds: bool,
    pub skip_dns_cmds: bool,
    pub skip_nft_cmds: bool,
    pub now_override: Option<DateTime<Local>>,
    pub sandboxed: bool,
}

impl Paths {
    /// Production defaults, with environment overrides allowed ONLY when
    /// running unprivileged (non-root) or when compiled with `dev-escape`.
    /// Root invocations in release builds never trust environment path/clock
    /// overrides (SEC-1, SEC-6).
    pub fn from_env() -> Self {
        let allow_overrides = !is_root() || cfg!(feature = "dev-escape");
        if !allow_overrides {
            return Self::system_defaults();
        }

        let config_override = env::var_os("GAUNTLET_CONFIG_DIR").map(PathBuf::from);
        let state_override = env::var_os("GAUNTLET_STATE_DIR").map(PathBuf::from);
        let systemd_override = env::var_os("GAUNTLET_SYSTEMD_DIR").map(PathBuf::from);
        let systemd_run_override = env::var_os("GAUNTLET_SYSTEMD_RUN_DIR").map(PathBuf::from);
        let sudoers_override = env::var_os("GAUNTLET_SUDOERS_FILE").map(PathBuf::from);
        let sudoers_d_override = env::var_os("GAUNTLET_SUDOERS_D_DIR").map(PathBuf::from);
        let group_override = env::var_os("GAUNTLET_GROUP_FILE").map(PathBuf::from);
        let passwd_override = env::var_os("GAUNTLET_PASSWD_FILE").map(PathBuf::from);
        let resolv_override = env::var_os("GAUNTLET_RESOLV_CONF").map(PathBuf::from);
        let resolved_d_override = env::var_os("GAUNTLET_RESOLVED_CONF_D").map(PathBuf::from);
        let upstream_resolv_override = env::var_os("GAUNTLET_UPSTREAM_RESOLV").map(PathBuf::from);
        let dnsmasq_bin_override = env::var_os("GAUNTLET_DNSMASQ_BIN").map(PathBuf::from);
        let nft_bin_override = env::var_os("GAUNTLET_NFT_BIN").map(PathBuf::from);
        let policy_root_override = env::var_os("GAUNTLET_POLICY_ROOT").map(PathBuf::from);
        let skip_systemctl = env::var_os("GAUNTLET_NO_SYSTEMCTL").is_some();
        let skip_sudo_cmds = env::var_os("GAUNTLET_NO_SUDO_CMDS").is_some();
        let skip_dns_cmds = env::var_os("GAUNTLET_NO_DNS_CMDS").is_some();
        let skip_nft_cmds = env::var_os("GAUNTLET_NO_NFT_CMDS").is_some();
        let now_override = env::var("GAUNTLET_NOW").ok().and_then(|s| parse_now(&s));

        let sandboxed = config_override.is_some()
            || state_override.is_some()
            || systemd_override.is_some()
            || systemd_run_override.is_some()
            || sudoers_d_override.is_some()
            || resolv_override.is_some()
            || policy_root_override.is_some();

        Self {
            config_dir: config_override.unwrap_or_else(|| PathBuf::from(DEFAULT_CONFIG_DIR)),
            state_dir: state_override.unwrap_or_else(|| PathBuf::from(DEFAULT_STATE_DIR)),
            systemd_dir: systemd_override.unwrap_or_else(|| PathBuf::from(DEFAULT_SYSTEMD_DIR)),
            systemd_run_dir: systemd_run_override
                .unwrap_or_else(|| PathBuf::from(DEFAULT_SYSTEMD_RUN_DIR)),
            sudoers_file: sudoers_override.unwrap_or_else(|| PathBuf::from(DEFAULT_SUDOERS_FILE)),
            sudoers_d_dir: sudoers_d_override
                .unwrap_or_else(|| PathBuf::from(DEFAULT_SUDOERS_D_DIR)),
            group_file: group_override.unwrap_or_else(|| PathBuf::from(DEFAULT_GROUP_FILE)),
            passwd_file: passwd_override.unwrap_or_else(|| PathBuf::from(DEFAULT_PASSWD_FILE)),
            resolv_conf: resolv_override.unwrap_or_else(|| PathBuf::from(DEFAULT_RESOLV_CONF)),
            resolved_conf_d: resolved_d_override
                .unwrap_or_else(|| PathBuf::from(DEFAULT_RESOLVED_CONF_D)),
            upstream_resolv: upstream_resolv_override
                .unwrap_or_else(|| PathBuf::from(DEFAULT_UPSTREAM_RESOLV)),
            dnsmasq_bin: dnsmasq_bin_override
                .unwrap_or_else(|| PathBuf::from(DEFAULT_DNSMASQ_BIN)),
            nft_bin: nft_bin_override.unwrap_or_else(|| PathBuf::from(DEFAULT_NFT_BIN)),
            policy_root: policy_root_override.unwrap_or_else(|| PathBuf::from("/")),
            skip_systemctl,
            skip_sudo_cmds,
            skip_dns_cmds,
            skip_nft_cmds,
            now_override,
            sandboxed,
        }
    }

    pub fn system_defaults() -> Self {
        Self {
            config_dir: PathBuf::from(DEFAULT_CONFIG_DIR),
            state_dir: PathBuf::from(DEFAULT_STATE_DIR),
            systemd_dir: PathBuf::from(DEFAULT_SYSTEMD_DIR),
            systemd_run_dir: PathBuf::from(DEFAULT_SYSTEMD_RUN_DIR),
            sudoers_file: PathBuf::from(DEFAULT_SUDOERS_FILE),
            sudoers_d_dir: PathBuf::from(DEFAULT_SUDOERS_D_DIR),
            group_file: PathBuf::from(DEFAULT_GROUP_FILE),
            passwd_file: PathBuf::from(DEFAULT_PASSWD_FILE),
            resolv_conf: PathBuf::from(DEFAULT_RESOLV_CONF),
            resolved_conf_d: PathBuf::from(DEFAULT_RESOLVED_CONF_D),
            upstream_resolv: PathBuf::from(DEFAULT_UPSTREAM_RESOLV),
            dnsmasq_bin: PathBuf::from(DEFAULT_DNSMASQ_BIN),
            nft_bin: PathBuf::from(DEFAULT_NFT_BIN),
            policy_root: PathBuf::from("/"),
            skip_systemctl: false,
            skip_sudo_cmds: false,
            skip_dns_cmds: false,
            skip_nft_cmds: false,
            now_override: None,
            sandboxed: false,
        }
    }

    #[cfg(test)]
    pub fn for_test(root: &std::path::Path) -> Self {
        let systemd_run = root.join("run/systemd/system");
        let sudoers_d = root.join("etc/sudoers.d");
        let _ = std::fs::create_dir_all(&systemd_run);
        let _ = std::fs::create_dir_all(&sudoers_d);
        let sudoers_file = root.join("etc/sudoers");
        let _ = std::fs::write(
            &sudoers_file,
            "root ALL=(ALL:ALL) ALL\n%admin ALL=(ALL) ALL\n%sudo ALL=(ALL:ALL) ALL\n",
        );
        let group_file = root.join("etc/group");
        let _ = std::fs::write(&group_file, "root:x:0:\nsudo:x:27:alice\n");
        let passwd_file = root.join("etc/passwd");
        let _ = std::fs::write(
            &passwd_file,
            "root:x:0:0:root:/root:/bin/bash\nalice:x:1000:1000::/home/alice:/bin/bash\n",
        );
        let resolv_conf = root.join("etc/resolv.conf");
        let _ = std::fs::write(&resolv_conf, "nameserver 127.0.0.53\n");
        let upstream_resolv = root.join("run/systemd/resolve/resolv.conf");
        if let Some(p) = upstream_resolv.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let _ = std::fs::write(&upstream_resolv, "nameserver 1.1.1.1\n");

        Self {
            config_dir: root.join("etc/gauntlet"),
            state_dir: root.join("var/lib/gauntlet"),
            systemd_dir: root.join("etc/systemd/system"),
            systemd_run_dir: systemd_run,
            sudoers_file,
            sudoers_d_dir: sudoers_d,
            group_file,
            passwd_file,
            resolv_conf,
            resolved_conf_d: root.join("etc/systemd/resolved.conf.d"),
            upstream_resolv,
            dnsmasq_bin: root.join("usr/sbin/dnsmasq"),
            nft_bin: root.join("usr/sbin/nft"),
            policy_root: root.to_path_buf(),
            skip_systemctl: true,
            skip_sudo_cmds: true,
            skip_dns_cmds: true,
            skip_nft_cmds: true,
            now_override: None,
            sandboxed: true,
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }

    pub fn state_file(&self) -> PathBuf {
        self.state_dir.join("state.json")
    }

    pub fn enforce_service_file(&self) -> PathBuf {
        self.systemd_dir.join("gauntlet-enforce.service")
    }

    pub fn enforce_timer_file(&self) -> PathBuf {
        self.systemd_dir.join("gauntlet-enforce.timer")
    }

    pub fn dnsmasq_service_file(&self) -> PathBuf {
        self.systemd_dir.join("gauntlet-dnsmasq.service")
    }

    pub fn dnsmasq_conf_file(&self) -> PathBuf {
        self.config_dir.join("dnsmasq.conf")
    }

    pub fn resolv_backup_file(&self) -> PathBuf {
        self.config_dir.join("resolv-backup.json")
    }

    pub fn resolved_dropin_file(&self) -> PathBuf {
        self.resolved_conf_d.join("gauntlet.conf")
    }

    pub fn nft_ruleset_file(&self) -> PathBuf {
        self.config_dir.join("gauntlet.nft")
    }

    pub fn gauntlet_sudoers_file(&self) -> PathBuf {
        self.sudoers_d_dir.join("99-gauntlet")
    }

    pub fn sudo_backup_file(&self) -> PathBuf {
        self.config_dir.join("sudo-backup.json")
    }

    pub fn sudo_backup_last_good_file(&self) -> PathBuf {
        self.config_dir.join("sudo-backup.last-good.json")
    }

    #[cfg(feature = "dev-escape")]
    pub fn dev_escape_file(&self) -> PathBuf {
        self.state_dir.join("dev-escape.json")
    }

    pub fn now(&self) -> DateTime<Local> {
        self.now_override.unwrap_or_else(Local::now)
    }

    /// True when running with effective UID 0, or in an explicitly sandboxed
    /// test directory (never against real system paths).
    pub fn can_write_privileged(&self) -> bool {
        is_root() || self.sandboxed
    }
}

pub fn is_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

fn parse_now(raw: &str) -> Option<DateTime<Local>> {
    let trimmed = raw.trim();
    if let Ok(ts) = trimmed.parse::<i64>() {
        return Local.timestamp_opt(ts, 0).single();
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Local));
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S") {
        return Local.from_local_datetime(&naive).earliest();
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M") {
        return Local.from_local_datetime(&naive).earliest();
    }
    None
}
