# Changelog

## [0.1.0] - 2026-12-26

Gauntlet v1 (PRD Revision 2 — Ubuntu-first): a single-binary, schedule-based self-control website blocker for Ubuntu desktops. Replaces the earlier daemon/browser-extension prototype (preserved in git history).

### Added

- **Walking skeleton & schedule engine (`Feature 1`)**: `gauntlet init`, `gauntlet status`, `gauntlet schedule show | set | add`, `gauntlet enforce`, `gauntlet-enforce.service` + 1-minute `gauntlet-enforce.timer` (`Persistent=true`), world-readable `/var/lib/gauntlet/state.json`, overnight windows, reboot survival, and suspend/resume reconciliation.
- **The sudo window (`Feature 2`)**: SHA-256 verified atomic sudo backups (`sudo-backup.json` + `sudo-backup.last-good.json`), fail-toward-access (SEC-5) on missing/corrupt backups, pre-flight auditing (unhandled sudoers rules, root password, root-equivalent groups, other sudo users, root cron/`at`/timers), `/etc/sudoers.d/99-gauntlet` (`!ALL` + `/usr/bin/gauntlet add *`) validated via `visudo -cf`, `sudo`/`admin` group removal, cached sudo timestamp invalidation (`/run/sudo/ts` and `/run/sudo-rs/ts`), pre-window root shell termination (including `tmux`), strict SEC-1/SEC-2 `gauntlet add` domain gatekeeper, and break-glass `gauntlet recover`.
- **Wildcard DNS blocking (`Feature 3`)**: Gauntlet-owned `gauntlet-dnsmasq.service` using `dnsmasq-base` (`address=/<domain>/#`) forwarding unblocked queries to `/run/systemd/resolve/resolv.conf`, `gauntlet remove` (outside windows only), `gauntlet list` (no root), and immediate mid-window reload on `gauntlet add`.
- **DNS lockdown, DoH/DoT off & 60s fail-open (`Feature 4`)**: Dedicated `table inet gauntlet` nftables table (IPv4/IPv6 port 53 redirect, port 853 drop, coexists with `ufw`/Docker), persistent DoH-off browser policies (Chromium snap/deb, Chrome, Brave, Firefox) with explicit covered/uncovered reporting in `gauntlet status`, `use-application-dns.net` (`NXDOMAIN`) canary, public DoH hostname blocking, and a 60-second resolver-down fail-open safety net.
- **Packaging, 5-minute trial & clean uninstall (`Feature 5`)**: `.deb` build script (`packaging/build-deb.sh`) with `SHA256SUMS` and `dev-escape` release guard, idempotent Debian maintainer scripts, checksum-verified one-command installer (`packaging/web-install.sh`), real 5-minute first-run trial window (`gauntlet-trial.example.com`), and `gauntlet uninstall`.
- **Verification & VM harness**: 31 automated unit/integration tests, 3 mutation checks (M1–M3), unprivileged QEMU/KVM Ubuntu VM manager (`tests/vm/vm.sh`), live VM verification scripts (`tests/vm/test_feature1.sh`–`test_feature5.sh`), and updated `TEST_PLAN.md`.

### Removed

- Legacy multi-crate daemon (`common/`, `daemon/`, `cli/`), custom hickory DNS server, block-page server, watchdog scripts, apt hook, `chattr +i`, and Chromium path-blocker extension.
