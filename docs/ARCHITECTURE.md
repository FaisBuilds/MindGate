# MindGate v2 architecture

Rust workspace, three crates:

| Crate | Binary | Role |
|---|---|---|
| `common` | | IPC protocol, rule detection and normalisation, matchers (domain, path, keyword), duration parsing, lock-file format |
| `daemon` | `mindgated` | root service: lock, resolver, firewall, browser policy, block page, repair |
| `cli` | `mg` | thin client; re-runs itself through `sudo` and talks to the daemon over a socket |

## Daemon modules

- `lock.rs`: the lock. Remaining time is counted on `CLOCK_BOOTTIME` inside one boot (immune to wall-clock changes, keeps running through suspend) and checkpointed to `/var/lib/mindgate/v2-lock.json` every 3 s together with the boot id. After a reboot the elapsed time comes from the wall clock, forward only; a clock set backward counts as zero elapsed. A deleted or edited lock file is rewritten and logged. Rules: at most 7 days, no second lock while one runs, first lock is a 5-minute trial.
- `rules.rs`: the blocklist. In memory it is authoritative during a lock; the file is restored if edited. Also keeps `static-blocklist.txt` (domains only) for the fallback resolver.
- `dns.rs`: the resolver (hickory-server, pinned `=0.24.4`) on `127.0.0.1:15353` / `[::1]`. Domain rules match whole labels; keyword rules match whole words in the name. Blocked names get NXDOMAIN and a log line. Allowed names are forwarded to the real upstream servers, read from `/etc/resolv.conf`, skipping loopback stubs (otherwise systemd-resolved's own upstream queries would be redirected back to us). The nftables ruleset redirects all non-root DNS to the resolver and rejects port 853.
- `mindgated static-dns`: the fallback, a second mode of the same binary, run as a supervised child process on `:5354`. It reads only `static-blocklist.txt`. If the main resolver fails its health probe, the redirect is pointed here within one loop tick (3 s). If that fails too, our nft table is removed and `dns-fail-open` is logged: a bug never takes the internet down.
- `enforcement.rs`: the 3-second loop. While locked: writes the Chromium policy (`URLBlocklist`, `DnsOverHttpsMode=off`, the default search provider pointing at the block page when it is up), verifies the live nft ruleset against what it would install, repairs and logs drift, sets `chattr +i` on policy, nft, state and its own files. When the lock ends it removes everything. After each pass it pings the systemd watchdog, so a frozen loop gets the daemon restarted.
- `extension/path-blocker`: a locally packaged Chromium extension. It reads case-insensitive page rules from managed policy and installs them as session-scoped Declarative Net Request rules, which are cleared when the lock ends or the managed list is removed. The extension inspects request URLs only, never page content.
- `blockpage.rs`: HTTP on `127.0.0.1:5380`, GET only, no control endpoints. `/search?q=` shows the amber page for keyword (or blocked-host) searches, otherwise 302s to the real engine (`MINDGATE_SEARCH_URL`, default Google).
- `server.rs`: the control socket, mode 0600, `SO_PEERCRED` check, root only.
- `logbook.rs`: root-only `/var/log/mindgate/events.log`, tab-separated, pruned to 14 days / 5,000 lines, repeats within a minute collapsed.
- `self_watch.rs`: restarts `mindgate-watchdog.service` if it is down; the watchdog restarts `mindgated` during a lock.

## Why several repair mechanisms

Each fails differently, so one command cannot end them all: the daemon loop (3 s), the systemd path unit `mindgate-repair.path` (instant, runs `mindgated repair`), the watchdog unit (restarts a killed daemon), systemd `WatchdogSec=30` (restarts a frozen one), the apt `DPkg::Pre/Post-Invoke` hook, `Restart=always`, and `chattr +i`. `prerm` and `preinst` refuse removal and upgrade while `mg is-locked` is true.

## What this cannot do

Keywords are not matched inside page text, typed-address paths or in-site search; Firefox gets domain blocking only; root can boot a rescue disk. Browser enforcement supports up to 1,000 domain rules and 1,000 path rules.

## Tests

`cargo test --workspace` covers the matchers (including the shared `matching.json` vectors), lock-clock behaviour, policy generation and tamper repair, the block page, the control-socket rules and the CLI helpers. `node --test extension/path-blocker/service_worker.test.cjs` covers managed path-rule synchronization, and `python3 packaging/test_build_path_blocker.py` verifies the signed extension package.
