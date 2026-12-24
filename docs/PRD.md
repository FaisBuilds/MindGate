# Gauntlet

> Revision 2: Ubuntu-first. Same product and the same build order as revision 1. This revision adds a platform section, a threat model, security requirements, and tighter "Done when" lines. A change log is at the bottom.

## Purpose
Gauntlet is a schedule-based self-control blocker for Ubuntu desktops. It blocks distracting domains and all their subdomains at the DNS layer, and during scheduled windows it takes away your sudo so you cannot disable it, uninstall it, flush the firewall, change DNS, or move the clock. The pain it solves: every other Linux blocker (hosts-file scripts, browser extensions, PluckEye, Chomper) can be turned off by the same person who installed it, usually in the exact weak moment it was meant to protect against. Today people work around this with a hosts file plus a guest account whose password someone else holds, which means telling another person about the habit.

**Platform (v1):** Ubuntu Desktop, current LTS and the newest release, with systemd. Other Debian-family distros (Mint, Debian) are unsupported in v1 until tested. See "Platform notes".

## Target user
One person: an Ubuntu desktop user who knows they need a lock they cannot talk themselves out of in a weak moment, and who wants it private: no account, no telemetry, nobody else involved. The first user is the maker, on Ubuntu.

## Why they'd use it
The sudo window. It is the only anti-tamper mechanism that removes the *ability* to disable the blocker rather than adding friction on top of it. One mechanism replaces watchdogs, `chattr +i`, apt hooks, and second daemons. The DNS layer also blocks every subdomain for free (`address=/example.com/#`), which a hosts file cannot do. Free and open source. No pricing.

## User stories
- As an Ubuntu desktop user, I want to block distracting domains and all their subdomains during scheduled work hours, so that I don't reach for them in a weak moment.
- As someone who has failed at self-blockers before, I want my sudo access replaced by a tiny whitelist during a window, so that I cannot uninstall, edit config, flush the firewall, change DNS, or move the clock.
- As a privacy-conscious user, I want no accounts, no telemetry, and no network calls, so that nothing about my browsing leaves my machine.
- As a user, I want to add rules during a window but not remove them, so that I can make the block stricter mid-work.
- As a user, I want the lock to end by itself when the window ends, so that I am never trapped.
- As a user, I want a documented way back in if something breaks, so that a bug never costs me my machine.

## User flow
Lands on landing page → runs one-command install (downloads a checksum-verified `.deb`, asks for sudo, installs it) → `gauntlet init` runs pre-flight checks, sets up the DNS layer, firewall table and browser policies, and starts a 5-minute trial window → sees `sudo apt remove gauntlet` denied during the trial → trial ends and sudo returns by itself → adds rules (`gauntlet add reddit.com`) → sets a schedule (`gauntlet schedule set mon-fri 09:00-17:00`) → during the window, `gauntlet status` says locked, sudo is whitelisted, DNS blocks subdomains → window ends, everything unlocks automatically.

## Platform notes (Ubuntu)
Facts the build depends on. Anything marked **(verify)** must be confirmed in the VM before it is relied on.

- **Admin model.** The desktop user is in the `sudo` group, and the root account is locked by default (no root password), so `su` is not a bypass unless the user set a root password. `init` warns if one is set.
- **sudo implementation.** Newer Ubuntu releases may ship `sudo-rs` instead of classic sudo **(verify with `sudo --version`)**. Sudoers syntax support and the wording of the denial message may differ. The test matrix runs on the current LTS and the newest release.
- **DNS.** `systemd-resolved` runs a stub on `127.0.0.53:53`. Plan **(verify)**: a drop-in `/etc/systemd/resolved.conf.d/gauntlet.conf` sets `DNSStubListener=no`. dnsmasq listens on `127.0.0.1` and `::1` only. Its upstream is `/run/systemd/resolve/resolv.conf`, so DHCP and VPN-provided DNS still work. `/etc/resolv.conf` points at `127.0.0.1`.
- **dnsmasq ownership.** Depend on `dnsmasq-base` (the binary only) and run it from Gauntlet's own unit (`gauntlet-dnsmasq.service`) with Gauntlet's own config. Never use or edit the system `dnsmasq` service or `/etc/dnsmasq.d/`. This avoids port-53 conflicts with `systemd-resolved` and with anything else the user runs.
- **Firewall.** Use a dedicated `table inet gauntlet` (covers IPv4 and IPv6). Never run `flush ruleset`, and never touch other tables, so it coexists with ufw and Docker.
- **Browsers.** On a default Ubuntu desktop, Firefox and Chromium are Snaps, and policy locations differ by packaging **(verify each in the VM)**:
  - Chromium (snap): `/var/snap/chromium/current/policies/managed/`
  - Chromium (deb): `/etc/chromium/policies/managed/`
  - Google Chrome: `/etc/opt/chrome/policies/managed/`
  - Brave: `/etc/brave/policies/managed/`
  - Firefox: `/etc/firefox/policies/policies.json` (snap handling needs verification) and `/usr/lib/firefox/distribution/policies.json` (Mozilla deb)
  - `gauntlet status` lists which browsers are covered and which are not. Uncovered ones are stated, never silently ignored.
- **polkit.** GUI admin prompts and `pkexec` follow admin-group membership **(verify the admin identities in the polkit rules)**. Removing the group should deny them. This is tested, not assumed.
- **Root jobs outside Gauntlet.** `unattended-upgrades` and apt timers run as root regardless of the window. Package maintainer scripts must be idempotent and must never alter an active window.
- **Break-glass.** GRUB recovery mode gives a root shell by default on Ubuntu. That is the documented way back in (see `gauntlet recover`).

## Threat model
Gauntlet stops the user's weak-moment self using a normal desktop session. It does not stop a determined person with physical access.

**Must hold during a window:**

| # | Attack | Expected |
|---|--------|----------|
| T1 | `sudo -s` / `sudo -i` (also inside tmux) opened *before* the window | Ended at window start, or `status` reports it as a limit |
| T2 | Cached sudo credentials | Invalidated at window start |
| T3 | Removing the group in an already-open session | Verified in VM; no sudo in old terminals |
| T4 | `su`, `pkexec`, polkit GUI prompts | Denied (root locked; warned if a root password exists) |
| T5 | Membership in `docker`, `lxd`, `disk` (root-equivalent) | Warned at `init` and shown in `status` |
| T6 | Root cron / `at` / systemd timers created before the window | Warned at `init` (best effort) |
| T7 | Abuse of the whitelisted `gauntlet add` (flags, injection, paths, pagers) | Rejected; see SEC-1 to SEC-4 |
| T8 | `nft flush ruleset`, stopping services, editing config, `timedatectl`, `date`, `apt remove` | Denied by the sudo wall |
| T9 | Changing DNS in NetworkManager or editing `resolv.conf` | No bypass (port 53 redirected) |
| T10 | DoH / DoT | DoT dropped; DoH disabled by policy; known DoH hostnames blocked |

**Documented limits (not defended):** live USB, GRUB edits, recovery mode, physical access, VPNs, proxies and Tor Browser, browsers with hard-coded DoH, raw IPs, portable browsers outside policy paths, bypasses prepared before `init`.

## Security requirements
- **SEC-1 The binary is the gatekeeper.** The sudoers rule cannot constrain arguments (it ends in `*`), so `gauntlet add` itself rejects every flag and every extra argument, and accepts only validated domains.
- **SEC-2 Domain validation.** Normalize to lowercase. Accept only ASCII labels `[a-z0-9-]` (IDNs as punycode, `xn--`), 1–63 characters each, no leading or trailing hyphen, total ≤ 253, at least one dot. Reject schemes, paths, ports, whitespace, newlines, leading `-`, and anything else, with the three-part error message.
- **SEC-3 No string-built config.** Config is rendered from validated, structured state. User input is never concatenated into dnsmasq, nftables or sudoers text.
- **SEC-4 No pager, no editor, no shell-out** in any whitelisted command. Child processes use argument arrays, never a shell.
- **SEC-5 Fail toward access.** Sudo is never removed unless a verified backup exists. A transition that fails halfway must leave the user with *more* access, not less.
- **SEC-6 Permissions.** Binary and install paths are root-owned with no user-writable parents. `config.toml` and the sudo backup are root-only. `state.json` is world-readable so `status` and `list` need no sudo.
- **SEC-7 No network.** No network calls and no telemetry. Test: capture traffic during a full window and confirm none is Gauntlet's.
- **SEC-8 Smallest whitelist.** v1 whitelists only `gauntlet add`. `status`, `list` and `schedule show` read world-readable state and need no root.

## Features

**Must have (in build order, riskiest first)**

1. **Walking skeleton**: `gauntlet init`, `gauntlet status`, `gauntlet schedule set/add/show`, schedule parser, the `gauntlet-enforce` oneshot service plus one-minute systemd timer, and `state.json` written every run. No blocking and no sudo window yet. The thinnest end-to-end slice: install → config written → timer ticks → status reflects the current window state.
   - Done when: after `gauntlet init`, `gauntlet status` reports "outside window" or "inside window" correctly for a test schedule across a boundary, survives a reboot, and breaks nothing when the timer is stopped.
   - Done when: a suspend/resume across a window boundary is reconciled by the next tick (worst case 60 seconds late), and this is tested.

2. **The sudo window**: during a window, back up the user's sudo access, remove it, and write `/etc/sudoers.d/99-gauntlet` with the whitelist (`gauntlet add`). On window end, restore everything from the backup. `gauntlet recover` reverts all changes from a root shell.
   - **Transition order (start):** write backup → verify backup → validate new sudoers with `visudo -cf` → install whitelist → remove group membership → invalidate cached sudo credentials → end the user's pre-window root shells. **(end):** restore group membership → remove whitelist → verify. Each step is idempotent.
   - **Backup:** stored root-only, written atomically (temp file, fsync, rename), with a checksum and the last known-good copy kept. If no valid backup exists, the window starts *without* removing sudo and `status` says so (SEC-5).
   - **Pre-flight (at `init`):** find every way the user gets sudo (group `sudo` or `admin`, user lines in `/etc/sudoers` and `/etc/sudoers.d/*`). If any path is not handled, the sudo window is off and `status` says so. Warn about a root password, other sudo-capable users, root-equivalent groups, and user-created root cron or `at` jobs.
   - Done when: during a window, `sudo apt remove gauntlet`, `sudo systemctl stop gauntlet-enforce`, `sudo nft flush ruleset`, `sudo timedatectl set-time`, and `sudo nano /etc/gauntlet/config.toml` are all denied, while `sudo gauntlet add` works.
   - Done when: a root shell opened before the window (including inside tmux) cannot run root commands after window start, and cached sudo credentials no longer work.
   - Done when: `pkexec` and GUI admin prompts are denied during a window.
   - Done when: `sudo -l` lists only the whitelist, and the whitelist abuse tests pass (flags, newline, leading `-`, `../`, `*`, over-length, uppercase, punycode, `https://…` pasted in).
   - Done when: corrupting the backup before a window start results in sudo *not* being removed, plus a clear message.
   - Done when: a crash mid-transition is reconciled by the next one-minute run, and a reboot mid-window re-applies the lock at boot.
   - Done when: `gauntlet recover` restores normal sudo cleanly and prints exactly what it reverted.
   - Done when: the full matrix passes on the current Ubuntu LTS and the newest Ubuntu release.

3. **DNS blocking with wildcard subdomains**: Gauntlet's own dnsmasq unit as the resolver, with a rendered config; `address=/domain/#` for every rule. Commands: `gauntlet add`, `remove` (outside a window only), `list`, and `log` (v1.1). Blocks in every app, not just browsers.
   - Done when: `gauntlet add reddit.com` blocks `reddit.com`, `www.reddit.com`, `old.reddit.com`, and `m.reddit.com` in `curl`, Firefox, and Chromium (snap and deb where installed).
   - Done when: `gauntlet remove reddit.com` during a window fails with a plain-English message saying rules can be added but not removed, and `gauntlet add` still succeeds.
   - Done when: DNS resolution still works for unblocked sites, including on a VPN or a different Wi-Fi network (upstream comes from `systemd-resolved`).

4. **DNS lockdown + DoH off**: a dedicated `nftables` table redirects all UDP/TCP port 53 (IPv4 and IPv6) to the local resolver and drops TCP/UDP 853. `/etc/resolv.conf` points at the local resolver (stub listener disabled by drop-in). Browser policies: Chromium family `DnsOverHttpsMode: "off"`, Firefox `DNSOverHTTPS` disabled and locked. Browser policies are installed at `init` and stay. The DNS and firewall layers apply only during windows. dnsmasq also answers NXDOMAIN for `use-application-dns.net` (Firefox's DoH canary) and blocks well-known public DoH hostnames during windows.
   - Done when: changing the DNS server in NetworkManager or editing `resolv.conf` does not bypass the block, and enabling DoH in Chromium or Firefox fails.
   - Done when: a Firefox that was already running before the window cannot use DoH to reach a blocked site. If it can, `status` warns that a restart is needed.
   - Done when: if the local resolver is down for more than 60 seconds, `gauntlet-enforce` restores normal DNS and logs loudly. The internet is never left broken.
   - Done when: outside a window, DNS and the firewall are exactly as before install.

5. **One-command install, 5-minute trial, clean uninstall**: `curl -fsSL … | sh` downloads the `.deb`, verifies its SHA-256 checksum, asks for sudo, and runs `apt install ./gauntlet_*.deb`. The script is short and readable, and the README says how to read it first. `init` runs a 5-minute trial window using the real mechanism and blocks a dummy domain so the user sees both the DNS block and the sudo denial. `gauntlet uninstall` (outside a window only) runs `apt purge` and leaves nothing behind.
   - Done when: on a fresh Ubuntu VM, install → trial window → sudo denial observed → trial ends by itself → schedule set → uninstall leaves no config, no dnsmasq unit or config, no nftables table, no resolved drop-in, no policy files, no timer or service, no sudo backup, no binary.
   - Done when: `gauntlet init` warns if a root password is set, if other sudo-capable users exist, if the user is in root-equivalent groups, or if no sudo-window plan fits this system (feature off, `status` says so).

**Should have (v1.1)**
- **Program blocking**: `gauntlet block-app firefox` kills listed processes during their windows.
- **`gauntlet log`**: timestamped entries (which rule fired, which window, when), auto-pruned, root-only file, no pager. Whitelisting it requires re-running the SEC tests.
- **`gauntlet enable / disable`**: outside a window only.
- **Optional root-account lock during windows**: when a root password is set, lock the root account for the window and restore on exit.

**Could have (later)**
- Other distros (Mint, Debian, Fedora, Arch), one at a time, each with its own sudo-window plan and test run.
- **Keyword extension** (Chromium/Firefox) for keywords in URLs and page content, the only thing DNS cannot see. Prototype first; ship only if it works on current browsers.
- **Local-only usage tracking**: focused window titles, off by default, no hosted dashboard.
- **Tiny local block page** on `127.0.0.1` (optional, off by default).
- **Per-window rule scoping**: different blocklists for different windows.
- **Signed apt repository** (the `.deb` on GitHub Releases is enough for v1).

**Won't build (yet)**
These are tempting and out of scope. Do not add them.
- One-shot timed locks (`gauntlet lock 2h`): schedule is the model; the sudo window already blocks clock changes.
- Subpath / subreddit path rules: browser-only, partial, high complexity.
- Custom Rust DNS server (Tokio, hickory): dnsmasq is battle-tested and supports wildcard `address=`.
- Second watchdog, independent watchdog, heartbeat liveness, `Restart=always` for a Gauntlet daemon. No long-running Gauntlet daemon exists. (The dnsmasq unit is a plain service checked by the one-minute enforce run.)
- systemd `.path` unit, apt `DPkg::Pre-Invoke` hook, `chattr +i`: speed bumps on a door the sudo window already locks.
- Slow uninstall, typing challenge, stated-reason prompt.
- Screen lock after violations.
- Accountability partner, hosted dashboard, any network call, any telemetry.
- Path-rule limit warnings, blocklist import/export.
- TLS interception, root certificate.
- GRUB password management or any boot-level protection.
- Other distros in v1.

## Tech stack
Rust (single binary, `clap` for CLI, `serde` + `toml` for config), `dnsmasq-base` run by Gauntlet's own systemd unit, `nftables` (own `inet` table) for the port-53 redirect and DoT drop, a `systemd` timer + oneshot for the every-minute check, browser managed-policy JSON for DoH off, `cargo-deb` for packaging.

*The default web stack (Next.js, TypeScript, Supabase, Polar, Vercel, shadcn) does not apply. Gauntlet is a Linux CLI with no accounts and no web app. The landing page is already done and out of scope, except that its support line must change from "Debian-family, Linux Mint first" to Ubuntu. Do not introduce a web stack.*

## Build and test rules
- **VM only.** All development and testing happens in an Ubuntu VM with a snapshot before every window test. Never on the host. A bug here can remove your own sudo.
- **Dev escape.** A `dev-escape` cargo feature lets you end a window instantly in the VM. CI fails any release build that has it enabled.
- **Tests come from this file.** Every "Done when" line and every threat-model row becomes a row in `TEST_PLAN.md` with a script, a status, and real command output. Three key tests also get a mutation check (break the feature, the test must go red).
- **Order.** Features 1 → 2 → 3 → 4 → 5. Do not start a feature until the previous one's "Done when" lines pass.
- **Kill switch.** If features 1 and 2 are not green in the VM by the end of the second week, stop, write a one-page post-mortem, and park the project.

## UI / Feel

**The brand in one line:** a gauntlet is armor you put on before a fight. Calm, heavy, quiet. No mascots, no jokes, no gamification, no streaks. The tool does not cheer you on; it stands between you and the thing.

**Logo**
- Wordmark only: `GAUNTLET` in a heavy, wide-tracked sans, written `Gauntlet`, cut tight. No icon in v1. If an icon is ever made, it is a single closed fist or a single armored plate, not a glove illustration.
- Monochrome. Works on dark and light. Renders as a plain ASCII banner in the terminal (fixed-width, no color) and as an SVG on the landing page.
- Terminal banner (printed once on `gauntlet init`, never on every command):
  ```
  ██████╗  █████╗ ██╗   ██╗███╗   ██╗████████╗██╗     ███████╗████████╗
  ██╔════╝ ██╔══██╗██║   ██║████╗  ██║╚══██╔══╝██║     ██╔════╝╚══██╔══╝
  ██║  ███╗███████║██║   ██║██╔██╗ ██║   ██║   ██║     █████╗     ██║
  ██║   ██║██╔══██║██║   ██║██║╚██╗██║   ██║   ██║     ██╔══╝     ██║
  ╚██████╔╝██║  ██║╚██████╔╝██║ ╚████║   ██║   ███████╗███████╗   ██║
   ╚═════╝ ╚═╝  ╚═╝ ╚═════╝ ╚═╝  ╚═══╝   ╚═╝   ╚══════╝╚══════╝   ╚═╝
  ```

**Landing page (already built, keep it consistent)**
- **Colors:**
  - Background: `#0B0D0F` (near-black, cold, not pure black)
  - Surface / cards: `#14181C`
  - Hairline borders: `#242A30`
  - Primary text: `#E6E9EC`
  - Muted text: `#8A929B`
  - Accent (locked state, links, primary button): `#C8452D`, a brick red, not a neon. It is the color of a "denied" message.
  - Success (unlocked, restored): `#3E7C59`, a muted forest green, used sparingly.
  - No gradients. No glassmorphism. No purple. No "AI startup" look.
- **Fonts:**
  - Headings + UI: **Inter** (fallback `-apple-system, "Segoe UI", Roboto, Helvetica, Arial`). Weight 600 for headings, 400 for body.
  - Code, install command, terminal snippets: **JetBrains Mono** (fallback `ui-monospace, SFMono-Regular, Menlo, Consolas`).
  - No display fonts. No serif. No handwritten anything.
- **Sections (top to bottom):**
  1. **Hero**: wordmark, one-line pitch ("Block the site. Take away sudo. When the window ends, it unlocks itself."), the one-command install snippet in a monospace block with a copy button.
  2. **The problem**: 2–3 sentences, no bullet list. Names hosts files, extensions, and "I can just disable it" honestly.
  3. **How it works**: three columns, one per mechanism: *Schedule*, *DNS*, *Sudo window*. Each column is one paragraph plus a 3–5 line terminal snippet showing what the user sees.
  4. **What it does not do**: the honest limit list from the threat model. VPNs and proxies, DoH in a browser outside policy paths, recovery mode as the break-glass, no telemetry, no accounts, no cloud. Putting this on the landing page is the brand.
  5. **Threat model in one line**: "Stops your weak-moment self. Does not stop a live USB."
  6. **Install**: the one-command install, the trial window mention, the uninstall command, the `recover` command, and "Ubuntu first".
  7. **Footer**: source link, license (AGPL-3.0), "no pricing, no account, no telemetry" in muted text.
- **The one thing that makes it feel good:** the hero install command is the loudest thing on the page. No signup, no email field, no "get started". One copy-paste and you are done. The page is a tool cover, not a SaaS funnel.
- **Rules:** one section = one component file, named after the project: `GauntletHero.tsx`, `GauntletProblem.tsx`, `GauntletHowItWorks.tsx`, `GauntletDoesNot.tsx`, `GauntletInstall.tsx`, `GauntletFooter.tsx`. Export name matches the file. No generic `Hero.tsx`.

**Terminal UI (what the user actually lives in)**
- **Colors:** default terminal palette. Red (`\x1b[31m`) only for denied. Green (`\x1b[32m`) only for restored/OK. Yellow (`\x1b[33m`) for warnings. Everything else is plain. No Gauntlet-specific theme.
- **Output shape:** every command prints at most one screen. `gauntlet status` is a short block: window state, next transition, active rules count, sudo-window status (`on` / `off — <reason>`), browser coverage (covered and not covered), and a health line. Nothing scrolls.
- **Errors:** plain English, three parts, in this order: what happened, why, what to do next. Example:
  ```
  Cannot remove reddit.com: a window is active (until Mon 17:00).
  Rules can be added but not removed during a window.
  Add more with `gauntlet add <domain>` or wait until the window ends.
  ```
- **The sudo denial is the brand moment.** No Gauntlet banner, no lecture, no "nice try". The OS message is enough. The exact wording comes from whichever sudo the system uses, for example:
  ```
  Sorry, user you is not allowed to execute '/usr/bin/apt remove gauntlet' as root on this host.
  ```
  Gauntlet never wraps it and never adds its own text. The wall speaks for itself.
- **Rules:** one Rust module per command, named after the command (`src/cmd_add.rs` → `run_add`; `src/cmd_status.rs` → `run_status`). `enforce` lives in `src/enforce.rs` with a single `run()`. No god-modules.
- **CLI surface:**
  - `gauntlet init`
  - `gauntlet add <domain>…` (whitelisted during windows)
  - `gauntlet remove <domain>…` (outside a window only)
  - `gauntlet list`
  - `gauntlet schedule show | set | add`
  - `gauntlet status`
  - `gauntlet block-app <name>…` (v1.1)
  - `gauntlet log` (v1.1)
  - `gauntlet enable | disable` (outside a window only, v1.1)
  - `gauntlet recover` (root shell)
  - `gauntlet uninstall` (outside a window only)

## Recovery (break-glass)
Printed once at the end of `gauntlet init`, and on the landing page:
1. Reboot, hold Shift (or Esc) for the GRUB menu → Advanced options for Ubuntu → recovery mode → root shell.
2. If the filesystem is read-only: `mount -o remount,rw /`
3. Run `gauntlet recover`. It restores sudo from the verified backup and prints exactly what it reverted.

This is the break-glass, not a bypass to advertise. It is on the "does not stop" list because it is a documented, deliberate friction.

## Decisions (resolved)
- **Unsupported system (no matching sudo-window plan):** run `init`, sudo window off, `status` says so.
- **Root password set:** warn only in v1 (the optional root-lock is v1.1).
- **No systemd:** refuse `init`.
- **Suspend/resume:** trust the next one-minute tick in v1, and test the resume case.
- **Trial window:** blocks a dummy domain so both the DNS block and the sudo denial are visible.
- **Uninstall during a window:** the sudo wall denies `apt`, and `gauntlet uninstall` also prints a plain message.
- **dnsmasq ownership:** `dnsmasq-base` plus Gauntlet's own unit and config. Never touch the system dnsmasq service or its config.
- **Whitelist:** `gauntlet add` only in v1.
- **Outside windows:** DNS redirect, blocklist and sudo wall are all off. Only the browser DoH-off policies persist.

## Open questions
Answer these in the VM before building the feature they affect:
- **Which Ubuntu releases for v1?** Current LTS only, or LTS plus the newest release? (Depends on the sudo versus `sudo-rs` check.)
- **Ending pre-window root shells (T1):** what is reliable on Ubuntu (kill processes by session/TTY, or document as a limit)? Prototype first.
- **Group removal in open sessions (T3):** does it take effect immediately for already-open terminals?
- **Snap Firefox/Chromium policy paths:** which locations work on a stock install?
- **Log rotation (v1.1):** `/var/log/gauntlet.log`, root-only, rotate at N MB or N days?
- **Project name:** check for collisions (GitHub, apt, crates.io) before the first public release.

## Success check
- **Maker:** uses Gauntlet on his own Ubuntu desktop for 30 consecutive days across at least 20 windows, and the sudo denial holds every time he tests it impulsively (no bypass, no accidental breakage of ordinary admin work outside windows).
- **Security:** every in-scope threat-model row (T1–T10) has a passing script in the VM, with at least three mutation-checked.
- **Others:** 5 real Ubuntu users install it from the one-command installer, set a schedule, and are still using it after 7 days.
- **Recovery:** `gauntlet recover` works on a machine the maker deliberately tried to lock himself out of, without breaking sudo.
- **Clean exit:** `gauntlet uninstall` on a fresh VM leaves the system indistinguishable from before install (checked with a diff of `/etc`, the nftables ruleset, systemd units, and browser policy directories).

## Change log (revision 1 → 2)
- Platform changed from "Debian-family, Mint first" to Ubuntu first. Added "Platform notes" covering resolved, snap browsers, polkit, and sudo versus sudo-rs.
- Added a threat model and security requirements (SEC-1 to SEC-8), with matching "Done when" lines.
- Sudo window: defined transition order, backup integrity, and "fail toward access". Added handling for pre-window root shells and cached credentials. The whitelist shrank to `gauntlet add`.
- DNS: dnsmasq runs from Gauntlet's own unit (`dnsmasq-base`) instead of a drop-in, because of the `systemd-resolved` port conflict. Added upstream from resolved, the DoH canary domain, known-DoH hostname blocking, and a dedicated nftables table.
- Browser DoH-off policies are installed at `init` and persist, because a running browser only picks up policy changes later.
- `.deb` moved into the install path. Signed apt repo stays "later".
- Added build/test rules (VM only, dev escape, kill switch), a recovery section, and a resolved-decisions section.
- Distros other than Ubuntu moved to "later".
