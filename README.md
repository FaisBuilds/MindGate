<div align="center">

<img src="extension/icons/icon128.png" alt="MindGate" width="96" />

# MindGate

**A stubborn browser protector for Linux.**

Most focus-blockers ask you to behave. MindGate doesn't ask — it enforces: a root-owned daemon that refuses to shut down while a lock is active, a local proxy that sits between your browser and the internet, and a system-wide lock that no extension, incognito window, or extra browser profile can escape.

*Protect your future self.*

<br>

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Platform: Linux](https://img.shields.io/badge/platform-Linux-3776AB)](#supported-platforms)
[![Made with Rust](https://img.shields.io/badge/daemon-Rust-orange)](#architecture-in-one-paragraph)
[![Chrome Extension](https://img.shields.io/badge/browser-Chromium-4285F4)](#supported-platforms)
[![Open Source](https://img.shields.io/badge/source-open-success)](#license)

<br>

<img src="docs/mindgate-demo.gif" alt="MindGate demo: locking a site, hitting the block page, and mindgate status proving the lock holds at the daemon level" width="800" />

<sub>Lock it in the popup → try to get past it → the CLI itself confirms the lock is real, not just a UI claim.</sub>

</div>

---

### Contents

[Why this exists](#why-mindgate-exists) · [Install](#install) · [Features](#features) · [How a lock holds](#how-a-focus-lock-actually-holds) · [Screenshots](#screenshots) · [CLI](#cli-reference) · [FAQ](#faq) · [Platforms](#supported-platforms) · [Architecture](#architecture-in-one-paragraph) · [Contributing](#contributing)

---

## Why MindGate exists

Every distraction-blocker has the same design flaw: it's a browser extension, and browser extensions can be disabled in three clicks by the exact same person they're supposed to be protecting. The moment your willpower runs out — which is the only moment that matters — you disable it, and it let you.

MindGate is built on the assumption that you, mid-lapse, are not a trustworthy source of instructions. So it operates *below* the browser entirely:

- **The daemon** (`mindgated`) owns the lock. It's root-owned, systemd-managed, and refuses to stop while a lock is active — killing it means deliberately fighting two independent systemd units (a companion watchdog watches it, and it watches the watchdog back).
- **The local proxy** enforces the block list for every browser, every profile, incognito included. There is no extension to disable, no "load unpacked" step, no per-profile setup — enforcement doesn't live inside Chrome's permission model at all.

No single piece can be talked out of doing its job. That's not a bug you'd file — it's the entire product.

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/FaisBuilds/MindGate/main/installer/Bootstrap.sh | bash
```

One command. Clones the repo, builds the daemon from source, wires up the systemd services, and the daemon installs into the system trust store on first start. First run takes a few minutes — it's compiling Rust dependencies, not hanging.

Don't run scripts you can't read first — reasonable instinct, so here's the manual path:

```bash
git clone https://github.com/FaisBuilds/MindGate.git
cd MindGate
sudo ./installer/install.sh
```

MindGate is open source specifically so a root-owned daemon on your machine doesn't have to be taken on faith. Read `daemon/` before you trust it.

## Features

| | |
|---|---|
| 🌐 **Website blocking** | Full domains, subdomains included — enforced by the local proxy for every browser and profile |
| 🔑 **Keyword blocking** | Matches URLs at the proxy layer (rendered page text is honestly out of v2 scope — see `SCOPE-V2.md`) |
| 📁 **Path blocking** | Block one path under a domain without blocking the whole site (`reddit.com/r/gaming`, not all of Reddit) |
| 🔒 **Focus Lock** | Timed (min 15 minutes) or forever — the daemon owns it, persists it across reboots, and refuses to stop while it's active |
| 🚫 **Stop-resistant** | `mindgate stop` is refused outright while a lock is active |
| 🛡️ **System-wide** | Incognito, new profiles, new browsers — nothing bypasses a lock by switching context |

## How a Focus Lock actually holds

1. `mindgate lock 25min` — pick a duration, or `forever`.
2. The daemon persists the lock to a root-owned lease file and refuses `stop`, `restart`, and `unlock` until it expires. The block list freezes too — no edits, no early exit, no exceptions.
3. While the lock is active, the local proxy gates your web traffic. Closing a browser, opening another browser, opening incognito, or using a different profile changes nothing — enforcement is below the browser.
4. Timer hits zero and the gate clears on its own. No new tab, no unlock click, nothing.

The full list of what a lock guarantees — and the honest limitations — live in [`SCOPE-V2.md`](SCOPE-V2.md).

## CLI reference

```bash
mindgate install        # run the installer
mindgate uninstall      # remove everything, cleanly, including the local root CA

mindgate lock 25min     # or: forever, 90m, 2h, 3d   (minimum 15 minutes)
mindgate unlock         # refused with a clear reason if still locked

mindgate status         mindgate doctor
mindgate logs           mindgate block ls

mindgate block add domain example.com
mindgate block add path /r/gaming
mindgate block rm keyword facebook
```

`mindgate stop` is the one command in that list that has a mind of its own — it does nothing while a lock is active. That's not a missing feature.

## FAQ

**How does it block HTTPS sites?**
The daemon generates a local root CA on first start and installs it into the system trust store. The proxy terminates HTTPS with per-site certificates signed by that CA, checks the request, and re-encrypts to the real site. Where your data goes — and what is and isn't inspected — is documented down to the source-code level in [`PRIVACY.md`](PRIVACY.md). Because this is a genuine MITM, the honest trade-offs and limitations are stated in [`SCOPE-V2.md`](SCOPE-V2.md) and [`CONTEXT.md`](CONTEXT.md).

**Does it work in Incognito?**
Yes — and that's the point. Enforcement sits below the browser in a local proxy, so incognito windows, extra profiles, and different browsers are all covered by the same lock. This is the core difference from MVP1.

**Can I just uninstall it to get around a lock?**
No — while a lock is active, the daemon refuses to stop, and there is nothing to uninstall that would end it. The honest limitation: a determined-enough user with root can always fight their own machine. Full boundary list lives in [`SCOPE-V2.md`](SCOPE-V2.md).

**Does it phone home?**
No. No server exists to phone home to. No accounts, no analytics, no telemetry — see [`PRIVACY.md`](PRIVACY.md) for the literal source-code-level breakdown.

## Supported platforms

- **OS:** Linux, systemd-based. Verified hands-on on Linux Mint + XFCE. Expected to work on Arch and other systemd distros — the daemon only depends on `systemctl`, and the CA install supports both Debian-family (`update-ca-certificates`) and RedHat-family (`update-ca-trust`) systems.
- **Browsers:** all of them. Since enforcement is a local proxy plus system CA trust, there's no per-browser extension to maintain. Firefox needs one extra manual step (importing the CA into its own cert store) — documented in [`SCOPE-V2.md`](SCOPE-V2.md).
- **Not yet supported:** non-systemd distros. Full honest scope: [`SCOPE-V2.md`](SCOPE-V2.md).

## Architecture, in one paragraph

The daemon owns the lock state and the block list; the local proxy is the enforcement surface, and a network-level fallback (the plan for v2) keeps blocked targets unreachable even if the proxy process is killed. The CLI is the control surface, and the daemon remains the single authority that refuses shutdown while a lock is active. A companion watchdog and the daemon watch each other, so stopping MindGate means deliberately killing two independent systemd units, not one. Implementation details — crate layout, config format, CA specifics, open gaps — live in [`CONTEXT.md`](CONTEXT.md).

## Contributing

Issues and PRs welcome. Read [`SCOPE-V2.md`](SCOPE-V2.md) before proposing a feature — it's the single source of truth for what MindGate currently promises — and [`CONTEXT.md`](CONTEXT.md) for how it's built so far. Do not edit `SCOPE.md`: it's the frozen record of the shipped MVP1.

## License

MIT — see [`LICENSE`](LICENSE). Built to be trusted, not just used.

---

<div align="center">
<sub>MindGate protects you from yourself — not from a determined attacker with full access to your machine. See <a href="SCOPE-V2.md">SCOPE-V2.md</a> for what's explicitly out of scope.</sub>
</div>