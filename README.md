<div align="center">

# MindGate

**Simple. Stubborn. Local.**

A command-line website blocker for Linux that you cannot talk yourself out of.

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Platform: Linux](https://img.shields.io/badge/platform-Linux-3776AB)](#supported-platforms)
[![Made with Rust](https://img.shields.io/badge/made%20with-Rust-orange)](#how-it-works)

</div>

You add rules (websites, pages, subreddits, keywords), start a timed lock with `mg lock 2h`, and until the timer ends MindGate blocks them: websites in **every app** on the machine, and pages, subreddits and keywords in **Chromium-based browsers** (Chrome, Chromium, Brave, Edge). A root-owned service enforces the lock, a second watchdog restarts it if it dies, and the lock survives reboots.

No account. No telemetry. No root certificate. No TLS interception. Nothing leaves your machine.

## Install

Debian-family systems (Linux Mint first, also Ubuntu and Debian):

```bash
curl -fsSL https://faisbuilds.github.io/MindGate/apt/install.sh | sudo bash
```

That adds a signed apt repository and installs the package; afterwards `sudo apt install mindgate` and `apt upgrade` work normally. Prefer to read first? The script is [`packaging/web-install.sh`](packaging/web-install.sh). A plain `.deb` is attached to every [release](../../releases). To build it yourself: `packaging/build-deb.sh`.

## Use it

```bash
mg add example.com          # a website: also www. and every subdomain, in every app
mg add reddit.com/r/foo     # a page and everything under it (Chromium browsers)
mg add r/foo                # shortcut for a subreddit
mg add games                 # a keyword (at least 3 characters)
mg blocklist                # what is blocked; also: mg blocklist export / import <file>
mg lock 5m                  # your first lock is a 5-minute trial
mg lock 2h                  # then 25m, 2h, 3d, 1d12h, 2w ... up to 7 days
mg status                   # lock, time left, what is blocked, browsers covered, health
mg logs                     # blocks and repaired tamper attempts
```

`mg add` shows what a rule will match and asks before adding it (`--as domain|path|keyword` overrides detection). Locks of a day or more ask you to type the exact end date.

**The rules of a lock**

- It ends when its timer ends, and then enforcement stops completely. There is no `forever` and no `unlock`.
- You can add rules during a lock, never remove them before it ends.
- Moving the system clock forward or back does not shorten it.
- `sudo apt remove mindgate` (and upgrading the package) is refused while a lock runs.

## What blocks what

| Rule | Where it is enforced | You see |
|---|---|---|
| Website `example.com` | Local DNS resolver, all apps | "site can't be reached" |
| Page `site.com/videos`, subreddit `r/foo` | MindGate's managed Chromium path blocker | the browser's blocked page |
| Keyword `games` | DNS (domain names containing it as a whole word, so `sex` does not block `essex.ac.uk`) and address-bar searches | the MindGate amber page for searches |

Keyword matching ignores case and treats encoded or separated forms the same (`game%20port`, `g-a-m-e`).

### Honest limits

- **Pages, subreddits and keyword searches work in Chromium-based browsers only.** Firefox is covered by the DNS layer (whole websites) and nothing else. In Firefox, `mg add reddit.com` blocks all of Reddit; `mg add r/foo` does not block just that subreddit.
- **Path rules use a small managed Chromium extension** so matching is case-insensitive across URLs, including differently capitalized subreddit names. It evaluates request URLs only; it does not read page contents.
- **Keywords are not scanned in page text, in a typed address's path, or in in-site search boxes.** The optional offline extension that would catch keywords in any URL or in-site search was *not* built: its prototype gate (works on current Chromium browsers) has not been passed, so v2.0 ships without it, as the scope allows. A whole-word keyword also will not catch a run-together name like `steam.com`; add that as a website rule.
- **Browser rules are limited to 1,000 domains and 1,000 paths.** `mg blocklist` warns when the combined count approaches the limit. Extra website rules are still blocked by DNS.
- **Blocks made silently by Chromium policy or the path-blocker extension cannot be logged.** `mg logs` says so.
- A user who can run `sudo` can always boot a rescue disk. MindGate raises the cost of a weak moment; it is not a defence against a determined root user.

## How it works

One Rust workspace, two binaries: `mg` (the CLI) and `mindgated` (the daemon). See [ARCHITECTURE.md](docs/ARCHITECTURE.md).

- **DNS:** a local resolver on `127.0.0.1:15353`. nftables redirects all outgoing DNS (port 53, IPv4 and IPv6) to it and rejects DNS-over-TLS. Chromium policy turns off DNS-over-HTTPS.
- **Chromium paths:** a packaged, policy-installed extension applies case-insensitive path rules with Declarative Net Request. Its temporary rules are synchronized from root-managed policy and cleared when the lock ends.
- **Fallback:** if the resolver fails, a tiny separate process (`mindgated static-dns`) serves a domain-only blocklist. Only if that fails too is normal DNS restored, loudly, so a bug never takes your internet down.
- **Tamper repair:** deleted firewall rules, browser policy files, the blocklist and the lock file are restored within seconds and logged, never punished. Independent mechanisms with different failure modes: the daemon's 3-second loop, a systemd path unit, the watchdog service, systemd's own watchdog heartbeat, an apt hook, and `chattr +i` on MindGate's files during a lock.
- **Control:** a root-owned socket (mode 0600) checked by peer UID. No network API. The block-page server listens on `127.0.0.1` only and has no control endpoints.

## Supported platforms

Linux with systemd and nftables on x86-64, Debian family first (Linux Mint, Ubuntu, Debian). Chromium-based browsers for page and search rules. Firefox, other distributions' package formats, macOS and Windows are out of scope for v2.0.

## Development

```bash
cargo build --workspace
cargo test --workspace
node --test extension/path-blocker/service_worker.test.cjs
python3 packaging/test_build_path_blocker.py
packaging/build-deb.sh          # dist/mindgate_<version>_<arch>.deb
```

The daemon honours `MINDGATE_SOCKET`, `MINDGATE_STATE_DIR`, `MINDGATE_LOG`, `MINDGATE_POLICY_DIR`, `MINDGATE_NFTABLES_FILE` and `MINDGATE_NO_CHATTR` so it can be run unprivileged-in-spirit against a scratch directory. `matching.json` holds the shared test vectors for the matcher.

`packaging/build-deb.sh` creates a persistent local signing key for the path-blocker extension at `~/.config/mindgate/path-blocker.pem` (or `$XDG_CONFIG_HOME/mindgate/path-blocker.pem`). Keep it private and do not commit it. Release builds should use the stable `MINDGATE_EXTENSION_PRIVATE_KEY` GitHub secret configured in `.github/workflows/release.yml`.

Releases: push a `v*` tag; [`release.yml`](.github/workflows/release.yml) builds the `.deb`, attaches it and publishes the signed apt repository (setup steps are at the top of that file).

## License

MIT. See [LICENSE](LICENSE). Privacy: [PRIVACY.md](docs/PRIVACY.md).
