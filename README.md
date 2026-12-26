<div align="center">

# Gauntlet

**Block the site. Take away sudo. When the window ends, it unlocks itself.**

A schedule-based self-control website blocker for Ubuntu desktops.

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Platform: Ubuntu](https://img.shields.io/badge/platform-Ubuntu-E95420)](#supported-platforms)
[![Made with Rust](https://img.shields.io/badge/made%20with-Rust-orange)](#how-it-works)

</div>

Gauntlet blocks distracting domains and all their subdomains at the DNS layer across every app on the machine, disables DNS-over-HTTPS and DNS-over-TLS, and during scheduled windows replaces your `sudo` access with a single-command whitelist (`gauntlet add`). When the window ends, everything unlocks automatically.

No account. No telemetry. No network calls. No root certificate. Nothing leaves your machine.

## Install

Read the short installer script first if you prefer: [`packaging/web-install.sh`](packaging/web-install.sh) (`curl -fsSL https://raw.githubusercontent.com/FaisBuilds/Gauntlet/main/packaging/web-install.sh`).

```bash
curl -fsSL https://raw.githubusercontent.com/FaisBuilds/Gauntlet/main/packaging/web-install.sh | sh
```

The script downloads the `.deb` from GitHub Releases, verifies its SHA-256 checksum, asks for `sudo`, and installs it with `apt-get`. You can also build the `.deb` locally with `packaging/build-deb.sh`.

## Use it

```bash
sudo gauntlet init                               # pre-flight checks, DoH-off browser policies, 5-minute trial
sudo gauntlet add reddit.com                     # blocks reddit.com and all subdomains (whitelisted during windows)
sudo gauntlet remove reddit.com                  # outside a window only
gauntlet list                                    # list blocked domains (no sudo)
sudo gauntlet schedule set mon-fri 09:00-17:00   # set a blocking schedule
sudo gauntlet schedule add sat,sun 10:00-14:00   # add another window
gauntlet schedule show                           # view schedule (no sudo)
gauntlet status                                  # window, next transition, DNS, firewall, sudo wall, browsers, health
sudo gauntlet uninstall                          # outside a window only: purges package and leaves nothing behind
```

During the 5-minute trial started by `gauntlet init`, Gauntlet blocks `gauntlet-trial.example.com` and activates the real sudo window so you can observe both the DNS block and `sudo apt remove gauntlet` being denied before everything unlocks automatically.

## How it works

- **Schedule (`gauntlet-enforce.timer`)**: a one-minute systemd timer runs `gauntlet enforce` (a single Rust binary, no long-running Gauntlet daemon) and writes world-readable `/var/lib/gauntlet/state.json`. Survives reboots and reconciles suspend/resume within 60 seconds.
- **Sudo window**: during an active window, Gauntlet verifies its SHA-256-checksummed backup, validates and installs `/etc/sudoers.d/99-gauntlet` (`!ALL` + `/usr/bin/gauntlet add *`), removes `sudo`/`admin` group membership, invalidates cached sudo timestamps, and terminates pre-window root shells. If the backup is missing or corrupt, Gauntlet fails toward access and leaves `sudo` intact.
- **DNS + Lockdown**: Gauntlet runs its own `gauntlet-dnsmasq.service` (using `dnsmasq-base`, never touching system `dnsmasq`) with `address=/domain/#`, answers `NXDOMAIN` for `use-application-dns.net`, blocks public DoH hostnames, and installs a dedicated `table inet gauntlet` nftables table (redirecting IPv4/IPv6 port 53 and dropping port 853 without touching `ufw` or Docker). If the local resolver stays down for > 60 seconds, Gauntlet fails open and restores normal DNS loudly.
- **Browser DoH policies**: installed at `init` for Chromium (snap/deb), Google Chrome, Brave, and Firefox, and kept across windows. `gauntlet status` explicitly lists both covered and uncovered browsers.

## Recovery (break-glass)

If a bug ever locks you out:

1. Reboot, hold Shift (or Esc) for the GRUB menu → Advanced options for Ubuntu → recovery mode → root shell.
2. If the filesystem is read-only: `mount -o remount,rw /`
3. Run `gauntlet recover`. It restores `sudo` from the verified backup (or last-known-good copy), removes enforcement rules, and prints every action reverted.

## Threat model in one line

Stops your weak-moment self using a normal desktop session. Does not stop a live USB, GRUB recovery mode, physical access, VPNs/proxies, Tor Browser, raw IPs, or browsers outside managed policy paths.

## Supported platforms

Ubuntu Desktop (current LTS and newest release) with systemd, `nftables`, and `dnsmasq-base`.

## Development

```bash
cargo test --locked
cargo test --locked --features dev-escape
cargo clippy --locked --all-targets -- -D warnings
packaging/build-deb.sh
```

All live window testing runs inside an Ubuntu VM via [`tests/vm/vm.sh`](tests/vm/vm.sh) — never on the host. See [`docs/PRD.md`](docs/PRD.md) and [`TEST_PLAN.md`](TEST_PLAN.md).

## License & Privacy

MIT. See [LICENSE](LICENSE) and [docs/PRIVACY.md](docs/PRIVACY.md).
