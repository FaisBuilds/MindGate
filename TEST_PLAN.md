# Gauntlet Test Plan (PRD Revision 2 — Ubuntu-first)

Every "Done when" criterion and threat-model row (T1–T10) from [docs/PRD.md](docs/PRD.md) maps to a test row below.
Build order: **Feature 1 → Feature 2 → Feature 3 → Feature 4 → Feature 5**.
All live system/window tests run **in an Ubuntu VM only** (never on the host).

---

## Feature 1: Walking Skeleton

| ID | PRD Requirement | Test / Script | Status | Evidence / Notes |
|---|---|---|---|---|
| F1-01 | `gauntlet init` refuses when systemd is absent | `tests/feature1_walking_skeleton.rs::init_refuses_when_systemd_is_absent` | PASS | `cargo test --locked` — 3-part error returned when `/run/systemd/system` missing |
| F1-02 | `gauntlet init` writes root-only `config.toml` (`0600`), world-readable `state.json` (`0644`), installs systemd units, prints banner + recovery notice once | Sandbox: `tests/feature1_walking_skeleton.rs`; VM: Ubuntu 24.04.5 LTS (`kvm`) | PASS | Verified in VM: `700 root:root /etc/gauntlet`, `600 root:root config.toml` (non-root read denied), `644 root:root state.json`, banner + recovery notice printed |
| F1-03 | `gauntlet status` reports `"outside window"` / `"inside window"` across a test schedule boundary (and overnight windows) | Sandbox: `tests/feature1_walking_skeleton.rs` + `src/schedule.rs`; VM: Ubuntu 24.04.5 LTS | PASS | Live VM schedule `14:46–14:49`: `outside window` at `14:45:36` → real systemd timer tick → `inside window` at `14:46:05`; mutation check M1 went RED then GREEN |
| F1-04 | Survives a reboot (state reconciled from persisted config on boot) | Sandbox + VM (`sudo reboot` mid-window in Ubuntu 24.04.5 LTS) | PASS | Rebooted mid-window (`14:46–14:49`): after boot at `14:46:35`, `gauntlet-enforce.timer` `active` and `gauntlet status` reported `inside window` |
| F1-05 | Breaks nothing when `gauntlet-enforce.timer` is stopped | Sandbox + VM (`sudo systemctl stop gauntlet-enforce.timer`) | PASS | Live VM: `gauntlet status` exited 0 and reported `Health: warning (timer stopped, last tick 5s ago — enforcement paused)` |
| F1-06 | Suspend/resume across a window boundary is reconciled by next tick (≤ 60s) | Sandbox + VM (`sudo rtcwake -m mem -s 145` across `14:49` boundary) | PASS | Live VM ACPI S3 suspend `14:46:50` → wake `14:49:17`: `Persistent=true` fired immediately on resume (`14:49:17`), `state.json` recorded `exited_window_after_gap` (`reconciled_gap_seconds: 197`), `status` showed `outside window` |
| F1-07 | `dev-escape` ends window in VM dev builds and is absent from release builds | `tests/feature1_walking_skeleton.rs` + CI release `--help` check | PASS | Verified both default (`cargo test --locked` + release `--help` guard) and `--features dev-escape` |

---

## Feature 2: The Sudo Window

| ID | PRD Requirement / Threat Row | Test / Script | Status | Evidence / Notes |
|---|---|---|---|---|
| F2-01 (T8) | During window, `sudo apt remove gauntlet`, `sudo systemctl stop gauntlet-enforce`, `sudo nft flush ruleset`, `sudo timedatectl set-time`, `sudo nano /etc/gauntlet/config.toml` denied; `sudo gauntlet add` succeeds | Live VM (`ubuntu-2404`, Ubuntu 24.04.5 LTS) + `tests/feature2_sudo_window.rs` | PASS | All 5 forbidden commands denied during `15:00–15:02` window; `sudo /usr/bin/gauntlet add REDDIT.COM xn--bcher-kva.example` succeeded (`Rules: 2`); mutation M2 verified RED |
| F2-02 (T1, T2) | Pre-window root shells (`sudo -s`/`sudo -i`, including tmux) ended and cached sudo credentials invalidated at window start | Live VM (`ubuntu-2404`) | PASS | Both direct root shell (`PID 1420`) and `tmux` root shell (`PID 1433`) terminated at `15:00`; cached `/run/sudo/ts/1000` invalidated (`sudo -n true` failed) |
| F2-03 (T3) | Group removal + `!ALL` rule takes effect immediately in already-open terminals | Live VM (`ubuntu-2404`) | PASS | Already-open SSH session still holding `groups=1000(tester),27(sudo)` was immediately denied all 5 admin commands |
| F2-04 (T4) | `su`, `pkexec`, and polkit GUI prompts denied during window (root password warned at `init`) | Live VM (`ubuntu-2404`) | PASS | `su -c id root` and `pkexec --disable-internal-agent id` both denied during window; polkit admin rule confirmed `["unix-group:sudo", "unix-group:admin"]` |
| F2-05 (T5, T6) | `init` warns on `docker`/`lxd`/`disk` group membership and pre-existing root cron/`at`/timers; `status` surfaces root-equiv groups | `tests/feature2_sudo_window.rs::preflight_warns_on_root_equiv_groups_and_disables_on_unhandled_sudoers` + `src/sudo_window.rs` | PASS | Verified warnings at `init` (`docker, lxd`, `otheradmin`, `90-cloud-init-users`) and `Warning: bypass risk` in `status` |
| F2-06 (T7, SEC-1..4) | `sudo -l` lists only whitelist; abuse tests rejected (flags, newline, leading `-`, `../`, `*`, over-length, uppercase, punycode, `https://…`) | Live VM (`ubuntu-2404`) + `tests/feature2_sudo_window.rs` + `src/domain.rs` | PASS | New-session `sudo -l` showed only `(ALL : ALL) !ALL` and `(root) /usr/bin/gauntlet add *`; all abuse vectors rejected with 3-part errors; mutation M3 verified RED |
| F2-07 (SEC-5) | Corrupting backup before window start leaves sudo intact with clear message | Live VM (`ubuntu-2404`) + `tests/feature2_sudo_window.rs::corrupt_backup_before_window_start_leaves_sudo_intact` | PASS | Live VM: `status` printed `off — sudo backup verification failed ...; sudo left intact` and `sudo id` returned `uid=0(root)` |
| F2-08 | Crash mid-transition reconciled on next 1-minute tick; reboot mid-window re-applies lock | Live VM (`ubuntu-2404`, QEMU `system_reset`) | PASS | Mid-transition `gpasswd -d` reconciled on next `gauntlet-enforce.service` run; hard reboot mid-window kept lock active (`sudo id` denied) |
| F2-09 | `gauntlet recover` restores normal sudo cleanly and prints what it reverted | Live VM (`ubuntu-2404`) + `tests/feature2_sudo_window.rs` | PASS | Restored `sudo` from `last-known-good` backup even with corrupted primary backup, removed `99-gauntlet`, printed full revert summary, new session `sudo id` = `uid=0(root)` |
| F2-10 | Full matrix passes on current Ubuntu LTS and newest Ubuntu release (`sudo` vs `sudo-rs`) | LTS: `ubuntu-2404` VM; newest: `sudo-rs` `visudo -cf` + `/run/sudo-rs/ts` verified on Ubuntu 26.10 host | PASS (LTS) / PENDING (newest VM) | Ubuntu 24.04.5 LTS full VM matrix PASS; newest Ubuntu VM (`sudo-rs`) full matrix ready to run when second VM image is provisioned |

---

## Feature 3: DNS Blocking with Wildcard Subdomains

| ID | PRD Requirement | Test / Script | Status | Evidence / Notes |
|---|---|---|---|---|
| F3-01 | `gauntlet add reddit.com` blocks `reddit.com`, `www.`, `old.`, `m.reddit.com` in `curl` and system DNS (all apps; browser DoH lockdown follows in Feature 4) | Live VM (`tests/vm/test_feature3.sh` on `ubuntu-2404`) + `src/dns.rs` unit tests | PASS | Live VM: `reddit.com`, `www.reddit.com`, `old.reddit.com`, `m.reddit.com` all returned `A=0.0.0.0`, `AAAA=::`, and `curl` failed on all 4; `gauntlet-dnsmasq.service` active via `dnsmasq-base` without touching system `dnsmasq` |
| F3-02 | `gauntlet remove` denied during window with 3-part error; `gauntlet add` succeeds and blocks immediately | Live VM (`tests/vm/test_feature3.sh`) + `tests/feature3_dns_blocking.rs` | PASS | Live VM: `gauntlet remove reddit.com` printed exact 3-part PRD error; `sudo /usr/bin/gauntlet add news.ycombinator.com` immediately returned `0.0.0.0` |
| F3-03 | Unblocked sites resolve normally via `systemd-resolved` upstream, and post-window DNS returns to exact pre-window state | Live VM (`tests/vm/test_feature3.sh`) + `src/dns.rs` unit tests | PASS | Inside window: `example.com -> 172.66.147.243` (`HTTP/2 200`). After `15:39` window end: `/etc/resolv.conf -> ../run/systemd/resolve/stub-resolv.conf` restored, `gauntlet-dnsmasq` stopped, `reddit.com -> 151.101.1.140`, `example.com -> 172.66.147.243` |

---

## Feature 4: DNS Lockdown + DoH Off

| ID | PRD Requirement / Threat Row | Test / Script | Status | Evidence / Notes |
|---|---|---|---|---|
| F4-01 (T9) | Changing DNS in NetworkManager or editing `/etc/resolv.conf` / querying external DNS directly does not bypass block | Live VM (`tests/vm/test_feature4.sh` on `ubuntu-2404`) + `src/firewall.rs` unit tests | PASS | Live VM: `dig @8.8.8.8 reddit.com` (UDP) → `0.0.0.0`, `dig @1.1.1.1 +tcp www.reddit.com` (TCP) → `0.0.0.0`, `dig @8.8.8.8 example.com` → `172.66.147.243` via `table inet gauntlet` |
| F4-02 (T10) | DoT (port 853) dropped; DoH disabled by browser policy; `use-application-dns.net` NXDOMAIN; known DoH hostnames blocked | Live VM (`tests/vm/test_feature4.sh`) + `src/browsers.rs` & `src/dns.rs` unit tests | PASS | Live VM: TCP `1.1.1.1:853` dropped; `use-application-dns.net` → `status: NXDOMAIN`; `dns.google`, `cloudflare-dns.com`, `mozilla.cloudflare-dns.com`, `dns.quad9.net` → `0.0.0.0`; Chrome (`DnsOverHttpsMode: "off"`) & Firefox (`Enabled: false, Locked: true`) policies installed at `init` |
| F4-03 | Pre-window running Firefox cannot bypass via DoH (or `status` warns restart needed) | `src/browsers.rs` (policies installed at `init` + pre-policy process mtime check) + `use-application-dns.net` NXDOMAIN + DoH hostnames blocked | PASS | Policies persist from `init`; `inspect_coverage` detects running `firefox`/`firefox-bin` older than `policies.json` and emits `Warning: browser restart needed` in `status` |
| F4-04 | Local resolver down > 60s causes `gauntlet-enforce` to restore normal DNS and log loudly | Live VM (real `gauntlet-enforce.timer` fail-open test) + `tests/feature4_dns_lockdown.rs::local_resolver_down_over_60_seconds_triggers_loud_fail_open` | PASS | Live VM: real timer failed open at 60s downtime (`DNS: FAIL-OPEN — resolver down 60s; normal DNS restored`, `Firewall: off`), restored `/etc/resolv.conf` symlink, and `example.com` resolved to `104.20.23.154` |
| F4-05 | Outside a window, DNS and firewall match pre-install state (and coexist with other nftables tables) | Live VM (`tests/vm/test_feature4.sh`) + `tests/feature4_dns_lockdown.rs` | PASS | Live VM: `table inet gauntlet` removed, `table inet test_coexist` intact, `/etc/resolv.conf -> ../run/systemd/resolve/stub-resolv.conf` restored, `reddit.com -> 151.101.65.140`, browser policies persisted |
| F4-06 (SEC-7) | Packet capture confirms zero network calls / telemetry from Gauntlet | Live VM (`tcpdump` on default interface) | PASS | `0` non-SSH/non-background packets captured during `gauntlet status`, `list`, `schedule show`, and `enforce` |

---

## Feature 5: One-Command Install, 5-Minute Trial, Clean Uninstall

| ID | PRD Requirement | Test / Script | Status | Evidence / Notes |
|---|---|---|---|---|
| F5-01 | Fresh Ubuntu VM: install → checksum verify → 5-minute trial (dummy domain + sudo denial) → auto-unlock → schedule set → `gauntlet uninstall` leaves zero remnants | Live VM (`tests/vm/test_feature5.sh` on fresh `ubuntu-2404`) + `tests/feature5_trial_and_uninstall.rs` | PASS | Bad SHA256 rejected; `web-install.sh` installed `gauntlet_0.1.0_amd64.deb` + `dnsmasq-base`; real 5m trial blocked `gauntlet-trial.example.com` (`0.0.0.0`), denied `sudo apt remove gauntlet` and `gauntlet uninstall`, auto-unlocked at 5m (`groups=1000(tester),27(sudo)`), set schedule, `sudo gauntlet uninstall` purged package with empty `/etc` diff and zero remnants |
| F5-02 | `gauntlet init` warns on root password, other sudo users, root-equivalent groups, or unsupported sudo plan (`status` reports sudo window off) | `tests/feature2_sudo_window.rs::preflight_warns_on_root_equiv_groups_and_disables_on_unhandled_sudoers` + `src/sudo_window.rs` | PASS | Verified warnings at `init` (`otheradmin`, `docker, lxd`, `90-cloud-init-users`, root password `P`, root cron/`at`/timers) and `Sudo window: off — <reason>` in `status` |

---

## Platform Facts Verified in Ubuntu 24.04.5 LTS VM

- **sudo**: Classic `Sudo version 1.9.15p5` (`%admin ALL=(ALL) ALL`, `%sudo ALL=(ALL:ALL) ALL`, `@includedir /etc/sudoers.d`).
- **T3 (open-session group removal)**: Removing `tester` from `sudo` via `gpasswd -d` leaves `27(sudo)` in already-open shells' kernel group list, and classic `sudo` still permits commands in that open shell. **Design consequence for Feature 2**: `/etc/sudoers.d/99-gauntlet` must include an explicit deny-all rule for the user before the `gauntlet add` whitelist (in addition to removing `sudo`/`admin` group membership for polkit/new sessions).
- **root account**: Locked (`L`) by default.
- **systemd-resolved**: Active; `/etc/resolv.conf -> ../run/systemd/resolve/stub-resolv.conf`; upstream at `/run/systemd/resolve/resolv.conf`; stub listens on `127.0.0.53:53` and `127.0.0.54:53`.
- **polkit**: Admin rule returns `["unix-group:sudo", "unix-group:admin"]`.

---

## Mutation Checks

| # | Target Test | Mutation Applied | Result (Must Go Red) |
|---|---|---|---|
| M1 | `schedule_boundary_transitions_and_reboot_survival` | Invert `is_active_at` end boundary (`<=` instead of `<`) | PASS — test FAILED at `tests/feature1_walking_skeleton.rs:114` (stayed inside window at `17:00`); reverted and passed |
| M2 | `sudo_window_lifecycle_whitelist_and_recover_from_last_good` | Omit `!ALL` deny-all rule in `render_whitelist_sudoers` | PASS — test FAILED at `tests/feature2_sudo_window.rs:147`; reverted and passed |
| M3 | `add_gatekeeper_rejects_every_flag_and_abuse_vector_and_accepts_valid_domains` | Disable leading `-` checks in `src/domain.rs` | PASS — test FAILED at `tests/feature2_sudo_window.rs:56` (`-reddit.com` accepted); reverted and passed |
