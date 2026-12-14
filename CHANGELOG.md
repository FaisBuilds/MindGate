# Changelog

## [2.0.0]

MindGate v2: a system-level, command-line blocker. v1 (the browser extension and its heartbeat daemon) is discontinued and removed; it remains in the git history.

### Added

- **Domain and subdomain blocking in every app**, via a local DNS resolver. Firewall rules (nftables, IPv4 and IPv6) force all DNS to it and reject DNS-over-TLS; Chromium policy turns off DNS-over-HTTPS.
- **Path and subreddit rules** in Chromium-based browsers through a locally packaged managed extension, with case-insensitive URL matching. `mg add r/foo` is a shortcut for `reddit.com/r/foo`.
- **Keyword rules** (3+ characters, whole word) for domain names and address-bar searches, with an amber block page served from `127.0.0.1`.
- **Persistent timed locks** (`mg lock 25m`, `2h`, `3d`, `1d12h`, `2w`; up to 7 days). Monotonic clock inside a boot, forward-only wall clock across reboots; clock changes cannot shorten a lock. First lock is a 5-minute trial. Locks of a day or more need a typed end date. No `forever`, no `unlock`.
- **Tamper repair and logging:** firewall rules, policy files, the blocklist and the lock file are restored and logged. systemd `WatchdogSec` heartbeat, a path unit, a watchdog unit, an apt hook, and `chattr +i` on MindGate's files during a lock.
- **Fallback resolver** in a separate process (`mindgated static-dns`), then fail-open with a loud log entry.
- **`mg`** CLI: `add`, `remove`, `blocklist` (+ `export` / `import`), `lock`, `status`, `logs`.
- **Packaging:** `.deb` (`packaging/build-deb.sh`), signed apt repository script, one-command installer, GitHub Actions for CI and releases. `apt remove` and package upgrades are refused during a lock.

### Fixed (relative to the v2 work in progress)

- The resolver panicked on startup with current tokio (blocking sockets were registered); sockets are now non-blocking.
- A machine without IPv6 loopback could not start the resolver at all and would silently fail open; IPv6 is now best effort.
- Resolving through the systemd-resolved stub looped back through the firewall redirect; the resolver now asks the real upstream servers.
- `example.com` matched `example.com.evil.org` and `my-example.com`; domain rules now match whole labels only.
- Multi-word and separated keywords (`porn hub`, `p-o-r-n`) never matched; they do now.
- Percent-decoding corrupted non-ASCII text and could panic on odd input.
- The shared `matching.json` vectors were never executed; they are now a test.
- The control socket was world-writable and accepted an "owner" UID; it is now root-only, mode 0600.
- Lock timing used the wall clock and was readable and editable from user space.
- Chromium path patterns did not ignore trailing slashes.

### Removed

- The v1 browser extension, native messaging, the heartbeat protocol, the browser-killing guardian, the lock lease and the systemd-logind adapter, and `forever` locks.

### Known limits

See "Honest limits" in the README. The optional keyword extension was not built (its prototype gate has not passed).

## Earlier

0.1.x was the v1 extension-based release.
