# Gauntlet privacy

Gauntlet runs entirely on your machine. There is no account, no telemetry, no analytics, no crash reporting, no update ping, and no network API. Gauntlet makes zero network connections of its own; the only DNS traffic is the queries your apps already make, forwarded by `gauntlet-dnsmasq` to `/run/systemd/resolve/resolv.conf`.

## What it touches

| What | Where | Why |
|---|---|---|
| Configuration & sudo backup | `/etc/gauntlet/` (root-only `0700` / `0600`) | Schedule, blocked domains, dnsmasq config, nftables ruleset, SHA-256 sudo backup |
| Public status snapshot | `/var/lib/gauntlet/state.json` (world-readable `0644`) | Lets `gauntlet status`, `list`, and `schedule show` work without `sudo` |
| Systemd units | `/etc/systemd/system/gauntlet-enforce.{service,timer}`, `gauntlet-dnsmasq.service` | One-minute schedule reconciliation and local DNS resolver during windows |
| Sudo whitelist (windows only) | `/etc/sudoers.d/99-gauntlet` | Replaces `sudo` with `gauntlet add` during active windows |
| Firewall table (windows only) | `table inet gauntlet` | Redirects port 53 to `gauntlet-dnsmasq` and drops port 853 |
| Resolver config (windows only) | `/etc/resolv.conf`, `/etc/systemd/resolved.conf.d/gauntlet.conf` | Routes lookups to `127.0.0.1` during windows; restored outside windows |
| Browser DoH-off policies | `/etc/opt/chrome`, `/etc/chromium`, `/var/snap/chromium/current`, `/etc/brave`, `/etc/firefox/policies/policies.json`, `/usr/lib/firefox/distribution/policies.json` | Disables built-in DNS-over-HTTPS |

## What it does not do

It does not read page content, install a root certificate, intercept TLS, or send anything over the network.

## Removing it

Outside an active window, run `sudo gauntlet uninstall`. It removes all configuration, state, units, firewall rules, resolver changes, browser policies, and purges the Debian package cleanly.
