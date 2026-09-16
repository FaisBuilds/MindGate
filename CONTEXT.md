# MindGate — Implementation Context (v2)

As `SCOPE.md` / `SCOPE-V2.md` promise: this is where implementation details
live, and it is expected to change often. It records what is actually built on
the `v2-proxy-arch` branch at the time of writing. It is *not* the product
promise — that stays in `SCOPE.md` (MVP1, shipped) and `SCOPE-V2.md` (v2
direction). This file describes the code, not the intent.

## Repo layout

| Path | What it is |
|---|---|
| `common/` | `mindgate_common` crate — IPC protocol (`Request` / `Response` / `StatusInfo` / `LockState`), 4-byte length-prefixed JSON framing, `socket_path()`. |
| `daemon/` | `mindgated` — root-owned daemon: durable lock lease, local MITM proxy, root CA generation/install, UDS control-plane server, guardian + watchdog self-watch tasks. |
| `cli/` | `mindgate` — CLI control surface (`lock`/`unlock`/`status`/`doctor`/`logs`/service controls). |
| `extension/` | MVP1 Chromium MV3 extension — **scheduled for removal** (no longer in the v2 enforcement path; all repo references removed). Deletion requires a shell; see "Pending". |
| `installer/` | `install.sh`, `uninstall.sh`, `Bootstrap.sh` (root `Bootstrap.sh` is now a thin delegating wrapper). v2-trimmed: no native-messaging, no extension steps; `uninstall.sh` removes the MITM root CA from the trust store. Systemd units + watchdog script also live here. |
| `docs/` | README assets (screenshots / demo GIF). |
| Top-level docs | `README.md`, `SCOPE.md`, `SCOPE-V2.md`, `CHANGELOG.md`, `PRIVACY.md`, `LICENSE`. |

## v2 as-built decisions (verified against code)

### Proxy — `daemon/src/proxy.rs`
- Binds `127.0.0.1:8080` by default; overridable via `MINDGATE_PROXY_ADDRESS`.
- Block rule types: domain (with subdomains), path prefix, URL keyword, subreddit.
- Block rules come from a root-owned config file — `/etc/mindgate/config.toml`
  (env `MINDGATE_CONFIG` to relocate) — loaded into `AppState.rules` at startup
  and replaced on every successful `RulesSet` (`mindgate block ...`). See
  "Block list" below.
- Enforcement is gated on the daemon's lock lease: unlocked → everything passes.
  Blocked requests (while locked) get a raw `HTTP/1.1 403 Forbidden`; a styled
  block page is follow-up work.
- HTTPS: `CONNECT` tunnels are terminated with a per-host leaf certificate
  signed by the local root CA, re-encrypted to the real upstream with
  `webpki-roots`-anchored TLS, then relayed via `copy_bidirectional`.
- Known WIP: the block check runs on the plaintext request line only, so HTTPS
  filtering is effectively **host-level**. Decrypted path/keyword/subreddit
  inspection is not implemented.
- Privacy posture: no browsing history is logged or persisted; only the
  blocked-request host (`info`) and connection diagnostics (`debug`/`warn`)
  are traced.

### Block list — `daemon/src/config.rs` + `daemon/src/policy.rs`
- `config::Blocklist` is the durable model (TOML: `domains` / `paths` /
  `keywords` / `subreddits`), persisted atomically (temp file + rename),
  root-owned at `/etc/mindgate/config.toml`.
- `policy` owns all matching (host / path / keyword / subreddit / request URL)
  as pure, unit-tested functions; the proxy only transports.
- Wire type `common::BlockRules` mirrors the model so the CLI never imports
  daemon internals.
- The SCOPE-V2 "block list can't be edited during a lock" guarantee is enforced
  server-side: `RulesSet` is refused while a lease is active.

### Root CA — `daemon/src/ca.rs`
- Root CA at `/etc/mindgate/root-ca.pem` (+ key at `/etc/mindgate/root-ca.key`);
  overridable via `MINDGATE_ROOT_CA` / `MINDGATE_ROOT_KEY`.
- Generated via the `openssl` binary (override with `OPENSSL_BIN`): 2048-bit
  RSA self-signed, 10-year lifetime, CN `MindGate Local Root CA`. Both cert and
  key are written to the configured paths; temp working copies are removed.
- `ensure_ca()` additionally installs into the system trust store **only when
  running as root**: Debian-family via `update-ca-certificates`
  (`/usr/local/share/ca-certificates/mindgate-root-ca.crt`), RedHat-family via
  `update-ca-trust extract`
  (`/etc/pki/ca-trust/source/anchors/mindgate-root-ca.pem`). Otherwise the CA
  bytes stay on disk for a manual/installer step. `ensure_ca()` failure is
  non-fatal — the daemon warns that HTTPS interception will be unavailable.
- Leaf certificates: per-host, signed on demand with `subjectAltName=DNS:<host>`,
  `serverAuth` EKU, `digitalSignature,keyEncipherment`, 365-day lifetime.

### Daemon — `daemon/src/main.rs`
- `AppState` holds `proxy_running` (atomic), `started_at`, `shutting_down`,
  `lock_state` (mutex), `lease_path`.
- Startup order: tracing (default `info`, `RUST_LOG`-aware, stderr) → load
  durable lease → `ca::ensure_ca()` → spawn `proxy`, `guardian`, `self_watch`
  → run the UDS server.
- On SIGINT/SIGTERM: set `shutting_down` (so the guardian won't act), brief
  grace delay, exit. Lock-active shutdown refusal is enforced at the command
  layer in `server.rs`, not by the signal handler.

### Durability — `daemon/src/lease.rs`
- Durable lock lease at `/var/lib/mindgate/lock.json`; overridable via
  `MINDGATE_LOCK_STATE`. Atomic write (temp file + rename), mode `0600`.
- On load, expired leases are removed; a lease is honored only if still locked
  and within the 15-minute minimum-duration rule.

### Control plane — `daemon/src/server.rs` + `common/src/lib.rs`
- UDS at `/run/mindgate/mindgate.sock`; overridable via `MINDGATE_SOCKET`.
- Auth: `SO_PEERCRED` — the daemon's own UID, root, `$SUDO_UID`, or
  `$MINDGATE_OWNER_UID` (written by the installer's systemd EnvironmentFile).
  Unresolvable peer → reject (fail closed).
- Requests: `Ping`, `Version`, `Status`, `Lock { unlock_at }`, `Unlock`,
  `Shutdown`. `Unlock` and `Shutdown` are refused while a lock is active.
- `Status` returns `daemon_running`, `proxy_running`, `proxy_address`,
  `lock_state`.
- 15-minute minimum lock duration is enforced server-side
  (`MIN_LOCK_DURATION_MS` = 15 * 60 * 1000).

### CLI — `cli/src/main.rs`
- Commands: `install`, `uninstall`, `start`, `stop`, `restart`,
  `lock [duration]` (default `25min`; `forever`/`infinite` = no expiry),
  `unlock`, `status`, `block ls|add|rm`, `doctor`, `logs`.
- Duration grammar: units `s`, `m`, `h`, `d` (and spelled-out variants); a bare
  number means minutes. Errors are plain-English with a next step, per the
  SCOPE-V2 "no bare stack traces" CLI rule.
- `block add|rm` accepts one of `domain|path|keyword|subreddit` (case-insensitive)
  and talks to the daemon, which persists the config and refuses edits while
  locked.
- `doctor` reports daemon health and proxy health.

### Tasks — `daemon/src/guardian.rs`, `daemon/src/self_watch.rs`
- Guardian: currently a 10-second health-logging placeholder (WIP — marked in
  the source). The v2-era enforcement behavior it will own (e.g. reacting to a
  dead proxy while a lock is active) is not implemented.
- Self-watch: every 15s, checks `mindgate-watchdog.service` is active and
  attempts `systemctl start` if not. No-op without systemd. Kept from MVP1
  ("the daemon and the watchdog watch each other").

## What v2 removed from the daemon (vs MVP1)
- Extension-heartbeat watching and the browser-kill path: gone — the daemon has
  no extension dependency.
- Native-messaging handling: gone from the daemon and from the installer
  (`install.sh` / `uninstall.sh` are v2-trimmed).
- Environment-variable block lists: gone, replaced by the persisted config.
- Scheduled for removal: `extension/` directory (needs a shell for `git rm`).

## Open items / known gaps (as of this CONTEXT.md)
1. **No traffic redirection** — nothing points browsers or system traffic at
   the proxy yet (no iptables/nftables `REDIRECT`, no nftables backup layer).
   SCOPE-V2 open question #1 (intercept everything vs. browsers only) is still
   unresolved.
2. **Guardian enforcement logic** — not implemented (placeholder loop only).
3. **HTTPS path/keyword/subreddit inspection** — not implemented; HTTPS is
   host-level today.
4. **nftables backup layer** — not implemented (SCOPE-V2's belt-and-suspenders).
5. **SCOPE-V2 open questions #2–#5** (Firefox cert-store step; the v2 fail-closed
   response; a code-level logging/privacy rule; uninstall/cert cleanup) remain
   open — they must be decided before the v2 branch merges.
6. **MVP1 known issue still open** — `CHANGELOG.md` 0.1.1: session-lock
   /suspend extension-state misjudgment ("fix in progress"). The v2 daemon also
   has not yet restored the logind/session-lock handling SCOPE-V2 lists under
   "keep unchanged" — it must be ported from MVP1.
7. **Rust-native installer** — install/uninstall currently run as
   `install.sh` / `uninstall.sh` (now v2-trimmed, incl. CA cleanup on
   uninstall). The plan is to fold them into `mindgate install` / `mindgate
   uninstall`, then publish `.deb`/`.rpm`/AUR.
8. **Version not bumped** — workspace `version = "0.1.0"`; SCOPE-V2 plans the
   v2 merge as a v0.x → v1.0 major bump.

## Done in the 2026-09-14 session (working tree, uncommitted)
- **Trim:** dead daemon deps removed (`clap`, `rand_core`, `thiserror`);
  workspace `thiserror` dropped; root `Bootstrap.sh` reduced to a thin wrapper
  delegating to `installer/Bootstrap.sh`.
- **Installers:** `install.sh` v2-trimmed (no native-messaging, no extension
  copy/load steps; renumbered 1/5–5/5). `uninstall.sh` v2-trimmed **and** now
  removes the local MITM root CA from the system trust store (SCOPE-V2 launch
  blocker) on both Debian and RedHat-family systems.
- **Real block list:** `config.rs` (TOML model + atomic persistence) and
  `policy.rs` (pure matching, unit tests) extracted from `proxy.rs`; proxy now
  gates on `AppState.rules`; `RulesGet`/`RulesSet` added to the wire protocol;
  `mindgate block ls|add|rm` added; the server refuses rule edits while locked.
- **Docs:** README + PRIVACY rewritten to the v2 story (proxy + root CA, no
  extension); README contributing now points to `SCOPE-V2.md`/`CONTEXT.md`.
- **Identity:** `FaisBuilds` canonical in README, PRIVACY, both bootstraps.

## Pending (needs a shell — terminal was unavailable during the session)
- `git add` + `git commit` of the working tree.
- `cargo test --workspace` (the standard gate per `CHANGELOG.md`) — the Rust
  changes in this session have NOT been compiled yet.
- `git rm -r extension/` (all repo references already removed).
- Remove stale docs assets if desired: `docs/screenshot-popup.png` (and
  `docs/mindgate-demo.gif`, which shows the MVP1 popup flow).

## Validation
Per `CHANGELOG.md`, the standard check is `cargo test --workspace`.
At the time of writing this document, the terminal/shell in the authoring
session was unavailable, so the above is an as-built record from source
reading — not a build or test result.