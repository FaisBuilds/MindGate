# MindGate privacy

MindGate v2 runs entirely on your machine. There is no account, no telemetry, no analytics, no crash reporting, no update ping, and no network API. The package makes no network connection of its own, and the only network traffic MindGate causes is the DNS you already make, answered by your own resolver's upstream servers.

## What it touches

| What | Where | Why |
|---|---|---|
| DNS queries from this machine | handled in memory by the local resolver, then forwarded to the DNS servers your network already uses | to answer or block them |
| Address-bar searches in Chromium browsers | sent to a server on `127.0.0.1` only, then redirected to your search engine | to show the block page for keyword searches. Only the search text is seen, in memory; unblocked searches are not logged |
| Your blocklist and lock state | `/var/lib/mindgate/` (world-readable, root-writable) | so the lock survives reboots |
| Event log | `/var/log/mindgate/events.log` (root-only) | `mg logs`: what was blocked, by which rule and layer, and repaired tamper attempts. Auto-pruned to 14 days / 5,000 lines |
| Browser policy files | `/etc/opt/chrome`, `/etc/chromium`, `/etc/brave`, `/etc/opt/edge` `.../policies/managed/mindgate-v2.json` | page blocking, DNS-over-HTTPS off, the address-bar search hook |
| MindGate path-blocker extension | `/usr/share/mindgate/path-blocker.crx`, installed through the browser's system extension directory; receives path rules through managed policy | blocks matching URL paths case-insensitively; it reads request URLs only, not page contents |
| Firewall rules | one nftables table, `inet mindgate` | to send DNS to the local resolver |

The log records the blocked **name** and the **rule** that matched it (for example `www.example.com matched Domain rule example.com`). Repeats within a minute are collapsed. Allowed lookups are never logged.

## What it does not do

It does not read page content, install a root certificate, intercept TLS, or look inside encrypted traffic. It does not send your blocklist, your logs or anything else anywhere. The path-blocker extension evaluates URLs locally and has no network permissions.

## Removing it

`sudo apt remove mindgate` (after any lock has ended) removes the services, firewall table, browser policies and the path-blocker extension registration. Chrome removes the extension when it next starts. `sudo apt purge mindgate` also deletes the blocklist, lock state and logs.
