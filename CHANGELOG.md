# Changelog

## [Unreleased] — v2 (proxy-based enforcement, `v2-proxy-arch` working tree)

Not released. The v2 branch (SCOPE-V2) replaces the extension with a system-wide
local MITM proxy enforced by the root-owned daemon.

### Working-tree changes (2026-09-14, uncommitted)
- Real block list: `daemon/src/config.rs` (root-owned `/etc/mindgate/config.toml`,
  atomic writes) + `daemon/src/policy.rs` (pure matching logic), replacing the
  `MINDGATE_BLOCK_*` env placeholders.
- New control-plane operations `RulesGet` / `RulesSet`; the server refuses rule
  edits while a lock is active.
- New CLI: `mindgate block ls|add|rm <domain|path|keyword|subreddit> <value>`.
- Installer trim: `install.sh` native-messaging/extension steps removed;
  `uninstall.sh` now removes the local MITM root CA from the system trust store
  (SCOPE-V2 launch blocker) on Debian and RedHat-family systems.
- Dead-dependency cleanup (`clap`, `rand_core`, `thiserror` in the daemon);
  root `Bootstrap.sh` reduced to a wrapper over `installer/Bootstrap.sh`.
- README/PRIVACY rewritten for the v2 story; install identity canonicalized to
  `FaisBuilds`.

### Still required before merge (SCOPE-V2 gates)
- `cargo test --workspace` and the full lock-survival test matrix (browser
  close, new profile, incognito, daemon kill, reboot, session lock/resume).
- Traffic redirection (nftables), guardian enforcement, HTTPS body inspection,
  logind session handling restore, and the remaining SCOPE-V2 open questions.


## [0.1.0] - 2026-09-04

### MindGate MVP1

First public MVP release of MindGate, a stubborn browser protector for Linux.

### Added

- Chromium extension blocking for websites, keywords, paths, and subreddits.
- Timed and forever focus locks.
- Automatic rule expiry and restoration of the original blocked URL.
- Root-owned Rust daemon that protects the extension through heartbeats.
- Browser shutdown when the extension disappears during an active protection window.
- Shutdown refusal while a lock is active.
- Watchdog service that restarts the daemon after a crash.
- Native Messaging integration between the extension and daemon.
- `mindgate status`, `mindgate doctor`, `mindgate logs`, and service controls.
- Linux session lock and suspend detection through systemd-logind over D-Bus.
- Reconciliation and reconnect handling for dropped D-Bus signals and connections.
- Startup ordering that waits for D-Bus and systemd-logind.

### Reliability fixes

- Prevented false browser kills when XFCE/light-locker freezes Chromium during a session lock.
- Prevented a reboot-time D-Bus race from treating unknown lock state as confirmed unlocked.
- Added a resume grace period so Chromium can thaw and reconnect its extension heartbeat.
- Fixed heartbeat timeout drift between the daemon and CLI status reporting.
- Improved session resolution when the root daemon is outside the graphical session.

### Supported and verified

- Linux x86_64 with systemd.
- Linux Mint with XFCE.
- Google Chrome.
- Rust workspace tests pass with `cargo test --workspace`.

Brave, Edge, Vivaldi, and Opera are expected to work but are not hands-on verified
in this release. Firefox, incognito protection without manual permission,
additional browser profiles, and multi-user protection remain outside MVP1 scope.

### Upgrade note

After installing or upgrading, confirm the services with:

```bash
mindgate doctor
systemctl is-active mindgated mindgate-watchdog
```

A real lock, unlock, suspend/resume, and reboot cycle should be tested on the
target machine before treating the release as production-grade.


## [0.1.1] - 2026-09-08

### Added
- 15-minute minimum lock duration — shorter locks aren't reliably enforceable and are now rejected with a clear message.
- New lock lease mechanism (lease.rs) — a more robust handshake between extension and daemon for tracking active locks.

### Known issues
- Linux session-lock (screen lock/suspend) can still intermittently cause the daemon to misjudge extension state. Fix in progress — do not treat this release as fully resolving that issue.
