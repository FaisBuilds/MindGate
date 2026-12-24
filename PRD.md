# Gauntlet

## Purpose
Gauntlet is a schedule-based self-control blocker for Linux desktops (Debian-family, Linux Mint first). It blocks distracting domains and all their subdomains at the DNS layer, and during scheduled windows it takes away your sudo so you cannot disable it, uninstall it, flush the firewall, change DNS, or move the clock. The pain it solves: every other Linux blocker (hosts-file scripts, browser extensions, PluckEye, Chomper) can be turned off by the same person who installed it — usually in the exact weak moment it was meant to protect against. Today people work around this with a hosts file plus a guest account whose password someone else holds, which means telling another person about the habit.

## Target user
One person: a Linux Mint (Debian-family) desktop user who knows they need a lock they cannot talk themselves out of in a weak moment, and who wants it private — no account, no telemetry, nobody else involved. The first user is the maker.

## Why they'd use/pay
The sudo window. It is the only anti-tamper mechanism that removes the *ability* to disable the blocker rather than adding friction on top of it. One mechanism replaces watchdogs, `chattr +i`, apt hooks, and second daemons. And the DNS layer blocks every subdomain for free (`address=/example.com/#`), which a hosts file cannot do. Free and open source — no pricing.

## User stories
- As a Linux desktop user, I want to block distracting domains and all their subdomains during scheduled work hours, so that I don't reach for them in a weak moment.
- As someone who has failed at self-blockers before, I want my sudo access replaced by a tiny whitelist during a window, so that I cannot uninstall, edit config, flush the firewall, change DNS, or move the clock.
- As a privacy-conscious user, I want no accounts, no telemetry, and no network calls, so that nothing about my browsing leaves my machine.
- As a user, I want to add rules during a window but not remove them, so that I can make the block stricter mid-work.
- As a user, I want the lock to end by itself when the window ends, so that I am never trapped and never need a rescue command.

## User flow
Lands on landing page → runs one-command install → `gauntlet init` sets up dnsmasq, nftables, browser DoH policies, and a 5-minute trial window → sees `sudo apt remove gauntlet` denied during the trial → adds rules (`gauntlet add reddit.com`) → sets a schedule (`gauntlet schedule set mon-fri 09:00-17:00`) → during the window, `gauntlet status` says locked, sudo is whitelisted, DNS blocks subdomains → window ends, everything unlocks automatically.

## Features

**Must have (3–5, in build order)**

1. **Walking skeleton** — `gauntlet init`, `gauntlet status`, `gauntlet schedule set/add`, schedule parser, the `gauntlet-enforce` oneshot service + one-minute systemd timer, `state.json` written every run. No blocking yet, no sudo window yet. The thinnest end-to-end slice: install → config written → timer ticks → status reflects the current window state.
   - Done when: after `gauntlet init`, `gauntlet status` reports "outside window" / "inside window" correctly for a test schedule across a boundary, survives a reboot, and does not break anything when the timer is stopped.

2. **The sudo window** — during a window, back up the user's sudo access (group membership + sudoers file, per-distro plan), remove it, write `/etc/sudoers.d/99-gauntlet` with the whitelist (`gauntlet add`, `list`, `status`, `log`); on window end, restore everything from the backup. `gauntlet recover` reverts all changes from a root shell.
   - Done when: during a window, `sudo apt remove gauntlet`, `sudo systemctl stop gauntlet-enforce`, `sudo nft flush ruleset`, `sudo timedatectl set-time`, and `sudo nano /etc/gauntlet/config.toml` are all denied, while `gauntlet add` still works.
   - Done when: a crash mid-transition is reconciled by the next one-minute run (idempotent), and a reboot mid-window re-applies the lock at boot.
   - Done when: `gauntlet recover` restores normal sudo cleanly and prints exactly what it reverted.
   - Done when: tested on Mint, Ubuntu, Debian (group `sudo`), Fedora (group `wheel`), and a sudoers-file-only distro.

3. **DNS blocking with wildcard subdomains** — `dnsmasq` as the resolver with a rendered drop-in; `address=/domain/#` for every rule; `gauntlet add`, `remove` (outside a window only), `list`, `log`. Blocks in every app, not just browsers.
   - Done when: `gauntlet add reddit.com` blocks `reddit.com`, `www.reddit.com`, `old.reddit.com`, and `m.reddit.com` in `curl`, Firefox, and Chromium.
   - Done when: `gauntlet remove reddit.com` during a window fails with a plain-English message saying rules can be added but not removed, and `gauntlet add` still succeeds.

4. **DNS lockdown + DoH off** — nftables redirects all UDP/TCP port 53 to `127.0.0.1:53` and drops TCP/UDP 853; `/etc/resolv.conf` points at the local resolver (systemd-resolved stub listener handled); Chromium policy `DnsOverHttpsMode: "off"`; Firefox policy `network.trr.mode = 5`.
   - Done when: changing the DNS server in NetworkManager or editing `resolv.conf` does not bypass the block, and enabling DoH in Chromium or Firefox fails.
   - Done when: if dnsmasq is down for more than 60 seconds, `gauntlet-enforce` restores normal DNS and logs loudly — the internet is never left broken.

5. **One-command install, 5-minute trial, clean uninstall** — `curl -fsSL … | sudo sh` installs the binary, dnsmasq drop-in, nftables ruleset, browser policies, systemd timer + oneshot; runs a 5-minute trial window before committing to a schedule; `gauntlet uninstall` (outside a window only) leaves nothing behind.
   - Done when: on a fresh Mint VM, install → trial window → sudo denial observed → schedule set → uninstall leaves no config, no drop-in, no nftables ruleset, no policy files, no timer/service, no sudo backup, no binary.
   - Done when: `gauntlet init` warns if a root password is set, if other sudo-capable users exist, or if the distro has no sudo-window plan (feature off, `status` says so).

**Should have (v1.1)**
- **Program blocking** — `gauntlet block-app firefox` kills listed processes during their windows.
- **`gauntlet log`** — timestamped entries: which rule fired, which window, when; auto-pruned; root-only file.
- **`gauntlet enable / disable`** — outside a window only.
- **Optional root-account lock during windows** — when a root password is set, lock the root account for the window and restore on exit.

**Could have (later)**
- **Keyword extension** (Chromium/Firefox) for keywords in URLs and page content — the only thing DNS cannot see. Prototype first; ship only if it works on current browsers.
- **Local-only usage tracking** — focused window titles, off by default, no hosted dashboard.
- **Tiny local block page** on `127.0.0.1` (optional, off by default).
- **Per-window rule scoping** — different blocklists for different windows.
- **`.deb` + signed apt repository** — one-command install is enough for v1.

**Won't build (yet)**
These are tempting and out of scope. Do not add them.
- One-shot timed locks (`gauntlet lock 2h`) — schedule is the model; the sudo window already blocks clock changes.
- Subpath / subreddit path rules (`reddit.com/r/foo`, `site.com/videos`) — browser-only, partial, high complexity.
- Custom Rust DNS server (Tokio, hickory) — dnsmasq is battle-tested and supports wildcard `address=`.
- Second watchdog, independent watchdog, heartbeat liveness, `Restart=always` for a Gauntlet daemon — no long-running Gauntlet daemon exists.
- systemd `.path` unit, apt `DPkg::Pre-Invoke` hook, `chattr +i` — speed bumps on a door the sudo window already locks.
- Slow uninstall, typing challenge, stated-reason prompt.
- Screen lock after violations.
- Accountability partner, hosted dashboard, any network call, any telemetry.
- Path-rule limit warnings, blocklist import/export.
- TLS interception, root certificate.

## Tech stack
Rust (single binary, `clap` for CLI), `dnsmasq` (system package) for DNS, `nftables` for the port-53 redirect and DoT drop, `systemd` timer + oneshot for the every-minute check, Chromium/Firefox managed-policy JSON for DoH off, `cargo-deb` for packaging.

*The default web stack (Next.js, TypeScript, Clerk, Convex, Polar, Vercel, shadcn) does not apply — Gauntlet is a Linux CLI with no accounts and no web app. The landing page is already done and out of scope. Do not introduce a web stack.*

## UI / Feel

**The brand in one line:** a gauntlet is armor you put on before a fight. Calm, heavy, quiet. No mascots, no jokes, no gamification, no streaks. The tool does not cheer you on; it stands between you and the thing.

**Logo**
- Wordmark only: `GAUNTLET` in a heavy, wide-tracked, lowercase-except-first-letter sans — `Gauntlet` — cut tight. No icon in v1. If an icon is ever made, it is a single closed fist or a single armored plate, not a glove illustration.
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
  - Accent (locked state, links, primary button): `#C8452D` — a brick red, not a neon. It is the color of a "denied" message.
  - Success (unlocked, restored): `#3E7C59` — muted forest green, used sparingly.
  - No gradients. No glassmorphism. No purple. No "AI startup" look.
- **Fonts:**
  - Headings + UI: **Inter** (or system sans stack — `-apple-system, "Segoe UI", Roboto, Helvetica, Arial` as fallback). Weight 600 for headings, 400 for body.
  - Code, install command, terminal snippets: **JetBrains Mono** (fallback `ui-monospace, SFMono-Regular, Menlo, Consolas`).
  - No display fonts. No serif. No handwritten anything.
- **Sections (top to bottom):**
  1. **Hero** — wordmark, one-line pitch ("Block the site. Take away sudo. When the window ends, it unlocks itself."), the one-command install snippet in a monospace block with a copy button.
  2. **The problem** — 2–3 sentences, no bullet list. Names hosts files, extensions, and "I can just disable it" honestly.
  3. **How it works** — three columns, one per mechanism: *Schedule*, *DNS*, *Sudo window*. Each column is one paragraph + a 3–5 line terminal snippet showing what the user sees.
  4. **What it does not do** — the honest limit list. DoH in a pre-existing portable browser. Recovery mode is the break-glass. No telemetry, no accounts, no cloud. Putting this on the landing page is the brand.
  5. **Threat model in one line** — "Stops your weak-moment self. Does not stop a live USB."
  6. **Install** — the one-command install, the trial window mention, the uninstall command, the `recover` command.
  7. **Footer** — source link, license (AGPL-3.0), "no pricing, no account, no telemetry" in muted text.
- **The one thing that makes it feel good:** the hero install command is the loudest thing on the page. No signup, no email field, no "get started" — one copy-paste and you are done. The page is a tool cover, not a SaaS funnel.
- **Rules:** one section = one component file, named after the project: `GauntletHero.tsx`, `GauntletProblem.tsx`, `GauntletHowItWorks.tsx`, `GauntletDoesNot.tsx`, `GauntletInstall.tsx`, `GauntletFooter.tsx`. Export name matches the file. No generic `Hero.tsx`.

**Terminal UI (what the user actually lives in)**
- **Colors:** default terminal palette. Red (`\x1b[31m`) only for denied. Green (`\x1b[32m`) only for restored/OK. Yellow (`\x1b[33m`) for warnings. Everything else is plain. No Gauntlet-specific theme.
- **Output shape:** every command prints at most one screen. `gauntlet status` is a 6-line block: window state, next transition, active rules count, app-block count, sudo-window status (`on` / `off — no distro plan`), health line. Nothing scrolls.
- **Errors:** plain English, three parts, in this order — what happened, why, what to do next. Example:
  ```
  Cannot remove reddit.com: a window is active (until Mon 17:00).
  Rules can be added but not removed during a window.
  Add more with `gauntlet add <domain>` or wait until the window ends.
  ```
- **The sudo denial is the brand moment.** No Gauntlet banner, no lecture, no "nice try". The OS message is enough:
  ```
  Sorry, user you is not allowed to execute '/usr/bin/apt remove gauntlet' as root on this host.
  ```
  Gauntlet never wraps it, never adds its own text. The wall speaks for itself.
- **Rules:** one Rust module per command, named after the command (`src/cmd_add.rs` → `run_add`; `src/cmd_status.rs` → `run_status`). `enforce` lives in `src/enforce.rs` with a single `run()`. No god-modules.
- **CLI surface:**
  - `gauntlet init`
  - `gauntlet add <domain>…`
  - `gauntlet remove <domain>…` (outside a window only)
  - `gauntlet list`
  - `gauntlet schedule show | set | add`
  - `gauntlet block-app <name>…` (v1.1)
  - `gauntlet status`
  - `gauntlet log` (v1.1)
  - `gauntlet enable | disable` (outside a window only)
  - `gauntlet recover` (root shell)
  - `gauntlet uninstall` (outside a window only)

## Open questions
Answer these before building, not during:
- **Sudo-window plan for distros outside Mint/Ubuntu/Debian/Fedora/Arch** — ship with the feature off and `status` says so, or refuse `init` until a plan is added?
- **Root password set at install** — warn only, or offer to lock the root account during windows (optional feature above)? Default?
- **`gauntlet init` on a machine without systemd** (e.g. Void, Alpine) — refuse, or install without the timer and tell the user it's unsupported?
- **What counts as a "window boundary" on suspend/resume** — trust the next one-minute tick, or run `enforce` on resume via a systemd sleep hook?
- **Trial window content** — does the 5-minute trial block anything (e.g. a dummy domain) so the user can see the block, or only demonstrate the sudo denial?
- **Uninstall during a window** — hard deny (no sudo → apt can't remove it), or a soft message from `gauntlet uninstall` itself?
- **dnsmasq ownership** — install dnsmasq as a dependency and own its drop-in only, or ship a self-contained dnsmasq config? (Leaning: drop-in only, never touch the user's other dnsmasq config.)
- **`gauntlet add` whitelist granularity** — allow only `gauntlet add <domain>` from the whitelist, or also `gauntlet block-app <name>`?
- **Log file location and rotation** — `/var/log/gauntlet.log` root-only, rotate at N MB or N days?

## Success check
- **Maker:** uses Gauntlet on his own Mint desktop for 30 consecutive days across at least 20 windows, and the sudo denial holds every time he tests it impulsively (no bypass, no accidental breakage of ordinary admin work outside windows).
- **Others:** 5 real Linux users install it from the one-command installer, set a schedule, and are still using it after 7 days.
- **Recovery:** `gauntlet recover` works on a machine the maker deliberately tried to lock himself out of, without breaking sudo.
- **Clean exit:** `gauntlet uninstall` on a fresh VM leaves the system indistinguishable from before install (checked with a diff of `/etc`, nftables ruleset, systemd units, browser policy directories).
