# MindGate Test Plan

Status for every test: **untested**.

## Scope and cross-cutting promises

| ID | Feature | Steps | Expected result | Automatable (shell/unit/integration/manual) | Status (untested) |
|---|---|---|---|---|---|
| SC-001 | Linux desktop blocker and private operation | Install in a supported Debian-family system; observe the running processes and network traffic while starting a lock. | The tool runs as one local Rust CLI/service solution on Linux; no account is needed and no data leaves the machine. | shell/integration/manual | PASS |
| SC-002 | Domain and browser rule enforcement scope | Start a lock with one domain, one path/subreddit, and one keyword; use a normal app plus Chrome/Chromium/Brave. | Domains block in every app; paths/subreddits and keywords are enforced in Chromium-based browsers; no root certificate or TLS interception is used. | integration/manual | PASS |
| PV-001 | Repair speed for tamper attempts | Tamper with a firewall rule, policy file, lock file, or DNS setting, then wait and observe the 3-second enforcement loop. | The tampered state is restored and logged within seconds. | shell/integration/manual | PASS |
| PV-002 | No panic-state or endless lock | Start a short lock and verify the timer and enforcement state through expiry. | Every lock ends automatically at timer expiry; enforcement stops completely; `forever` and `unlock` do not exist. | unit/integration/shell/manual | PASS |

## 1. Domain and subdomain blocking

| ID | Feature | Steps | Expected result | Automatable (shell/unit/integration/manual) | Status (untested) |
|---|---|---|---|---|---|
| F1-001 | Add domain rule | Run `mg add example.com` and confirm the prompt. | The CLI identifies and confirms a domain rule that covers `example.com`, `www.example.com`, and other subdomains. | unit/integration/shell/manual | PASS |
| F1-002 | Whole-domain matching | During a lock, resolve `example.com`, `a.example.com`, and `notexample.com`; open them from an app. | The exact domain and subdomains are blocked and display `site can't be reached`; lookalike domains are not blocked merely by the substring. | unit/integration/manual | untested |
| F1-003 | System-wide app coverage | Resolve/open a blocked domain in a non-browser app and in a browser. | The domain is blocked outside the browser as well as in Chromium, for example by NXDOMAIN. | integration/manual | untested |

## 2. Subpath and subreddit blocking

| ID | Feature | Steps | Expected result | Automatable (shell/unit/integration/manual) | Status (untested) |
|---|---|---|---|---|---|
| F2-001 | Path rule and subpaths | Add `site.com/videos`; open `site.com/videos` and `site.com/videos/child`. | The path and everything beneath it are blocked in Chrome/Chromium/Brave by the managed path blocker and browser blocked page. | unit/integration/manual | untested |
| F2-002 | Path matching normalization | Add `Reddit.com/R/Foo/`; test lowercase/uppercase and `www.reddit.com`, `old.reddit.com`, and `m.reddit.com` variants. | Matching ignores case and trailing slashes and applies to the named variants. | unit/integration/manual | untested |
| F2-003 | Subreddit shortcut | Run `mg add r/foo` and inspect the saved rule and browser behavior. | `r/foo` is accepted and normalized to the `reddit.com/r/foo` path rule. | unit/shell/integration | untested |
| F2-004 | Request-only path inspection | Open a blocked-host page containing a matching path in page text but not the request URL. | Matching is based on the request URL only; page contents are not scanned. | integration/manual | untested |
| F2-005 | Path rule limit warning | Add or import up to and beyond the browser limits, starting near 1,000 path rules. | At most 1,000 path rules are represented; `mg blocklist` warns when approaching browser-rule limits. | unit/shell/integration/manual | untested |

## 3. Basic URL keyword blocking

| ID | Feature | Steps | Expected result | Automatable (shell/unit/integration/manual) | Status (untested) |
|---|---|---|---|---|---|
| F3-001 | Keyword minimum length | Try keywords of 1-2 characters and then `sex`. | A keyword shorter than 3 characters is rejected; `sex` is valid and does not block `essex.ac.uk`. | unit/integration/shell | untested |
| F3-002 | Whole-word host matching | Add `porn`; resolve/search host names including `porn.example`, `exampleporn.com`, and `essex.ac.uk`. | Matching is whole-word/whole-label and case-insensitive; separated or encoded forms are recognized consistently. | unit/integration | untested |
| F3-003 | Encoded and separated keyword forms | Add `porn`; test `porn%20hub`, `p-o-r-n`, and mixed-case variants in host/search text. | Encoded and separated forms match the keyword instead of evading it. | unit/integration | untested |
| F3-004 | Address-bar amber block page | Enter a blocked keyword or typed URL in a Chromium address bar. | The request shows the amber MindGate block page for a blocked search/address. | integration/manual | untested |
| F3-005 | Allowed address-bar search | Enter a search that does not match a keyword/domain rule in Chromium. | The address-bar request is forwarded to the configured real search engine rather than blocked. | integration/manual | untested |
| F3-006 | Keyword scan boundary | Test page text, typed-address path text, and Chromium in-site search for a keyword after the optional extension is absent. | Keyword matching is limited to the promised DNS/address-bar behavior; page text, typed-address paths, and in-site search are not claimed to be scanned unless an optional extension prototype passes. | unit/integration/manual | untested |

## 4. System-wide DNS enforcement

| ID | Feature | Steps | Expected result | Automatable (shell/unit/integration/manual) | Status (untested) |
|---|---|---|---|---|---|
| F4-001 | Local resolver and IPv4/IPv6 redirection | Start a lock and issue UDP/TCP DNS queries to IPv4 and IPv6 destinations/handlers. | A local resolver answers DNS; nftables redirects DNS requests on port 53 for IPv4 and IPv6 to it. | unit/integration/shell/manual | untested |
| F4-002 | DNS-over-TLS blocked | Attempt TCP 853/DoT while locked. | MindGate rejects DNS-over-TLS traffic. | shell/integration/manual | untested |
| F4-003 | Browser DNS-over-HTTPS disabled | Inspect Chromium managed policy while locked and attempt a built-in DoH request. | Browser policy disables built-in DNS-over-HTTPS and DoH cannot bypass DNS enforcement. | shell/integration/manual | untested |
| F4-004 | Changing DNS settings | Change resolv.conf/system resolver settings while a lock is active, then query blocked and allowed names. | Changing DNS settings does not bypass enforcement. | shell/integration/manual | untested |
| F4-005 | Primary resolver failure fallback within seconds | Stop or make the primary resolver unavailable while locked. | The minimal static domain blocklist takes over within seconds through the fallback resolver. | unit/integration/shell/manual | untested |
| F4-006 | Dual resolver failure fail-open | Make both primary and static fallback resolvers unavailable. | Normal DNS is restored loudly; MindGate fails open and never leaves the network unusable because of a resolver bug. | integration/manual | untested |

## 5. Root-owned daemon and watchdog

| ID | Feature | Steps | Expected result | Automatable (shell/unit/integration/manual) | Status (untested) |
|---|---|---|---|---|---|
| F5-001 | Daemon runs as root under systemd | Inspect service identity and unit state. | `mindgated` runs as root under systemd and has a root-owned 0600 control socket. | shell/integration/manual | untested |
| F5-002 | Stop, kill, and freeze daemon | Stop, SIGKILL, and freeze the daemon during separate active locks. | systemd and the watchdog restart the stopped/killed/frozen daemon; lock enforcement returns. | integration/manual/shell | untested |
| F5-003 | Independent watchdog protection | Stop or kill `mindgated` while locked and also verify the watchdog's separate monitoring relationship. | The second watchdog restarts the daemon; the watchdog is itself monitored/restarted by `mindgated` during a lock. | integration/manual/shell | untested |
| F5-004 | Package-manager path protection | Invoke a package-manager operation and alter policy/firewall/state files. | The path-watcher, apt hook, and repair mechanisms cause enforcement to be restored rather than allowing one command to end the lock. | integration/manual/shell | untested |
| F5-005 | Tamper repair is within seconds and logged, never punitive | Delete/edit firewall rules, DNS settings, browser policy files, blocklist, lock file, or MindGate own files while locked. | Deleted or edited state is restored within seconds and logged; no punishment or unrelated lock action is taken. | shell/integration/manual | untested |
| F5-006 | Removal refused during lock | Run `sudo apt remove mindgate` while a lock is active. | Removal is refused and the CLI explains that it cannot be removed until the lock ends. | shell/integration/manual | untested |
| F5-007 | Root-only control socket | Connect to the socket as an unprivileged UID and also send a framed request as root. | Non-root control commands are refused with a clear sudo/re-run message; root commands are accepted only through the 0600 root-owned local socket. | unit/integration/shell | untested |
| F5-008 | Block page network boundary | From outside the machine or by an untrusted local connection, probe `127.0.0.1:5380` for control endpoints. | The block page server is reachable only on loopback and exposes no control endpoints. | integration/manual/shell | untested |

## 6. Persistent timed locks

| ID | Feature | Steps | Expected result | Automatable (shell/unit/integration/manual) | Status (untested) |
|---|---|---|---|---|---|
| F6-001 | Accepted duration formats | Run `mg lock` with `25m`, `2h`, `3d`, `1d12h`, `2w`, and zero/invalid/over-7-day values after satisfying the first-lock rule. | Valid formats work; durations are at most 7 days and invalid, zero, or excessive durations are rejected. | unit/shell/integration | untested |
| F6-002 | First lock trial | On a fresh install, attempt a lock longer than 5 minutes, then start `mg lock 5m`. | The first lock longer than 5 minutes is rejected; the first usable trial lasts 5 minutes. | unit/integration/shell/manual | untested |
| F6-003 | Lock survives reboot | Start a lock, reboot the system, and inspect lock/status/enforcement before network startup. | The lock remains active and enforcement is back in force at boot before network startup. | integration/manual | untested |
| F6-004 | Wall-clock forward/backward immunity | Move the system clock forward and backward during an active lock. | The clock changes do not end the lock early and do not shorten remaining time. | unit/integration/shell/manual | untested |
| F6-005 | No replacement or shortening | Start a lock, then attempt to start another or a shorter lock. | A second lock is refused; the existing lock cannot be shortened or replaced. | unit/integration/shell | untested |
| F6-006 | Rules add/remove during lock | Add a rule during an active lock, then attempt to remove an existing rule. | Rules can be added during the lock; removal is refused until the lock ends. | unit/integration/shell/manual | untested |
| F6-007 | Automatic timer expiry | Let a short lock expire without intervention. | Enforcement stops completely and automatically; no unlock command is needed. | integration/unit/shell/manual | untested |
| F6-008 | Long-lock typed confirmation | Start a lock of at least one day and inspect the exact confirmation text. | The CLI requires typed confirmation showing the exact end date before the lock starts. | unit/integration/manual | untested |

## 7. Simple CLI

| ID | Feature | Steps | Expected result | Automatable (shell/unit/integration/manual) | Status (untested) |
|---|---|---|---|---|---|
| F7-001 | `mg add` detection and override | Run `mg add` for a domain, path/subreddit, and keyword, both normally and with `--as`. | Detection identifies the rule, shows what it matches, and asks for confirmation; `--as` overrides detection. | unit/integration/shell/manual | untested |
| F7-002 | Plain-English add/remove errors | Exercise invalid add input and removal during a lock. | Errors state what happened and what to do next. | unit/shell/manual | untested |
| F7-003 | `mg remove` unlocked | Add and remove a rule while unlocked. | Removal succeeds only while unlocked. | unit/integration/shell | untested |
| F7-004 | `mg blocklist` show, export, import | Run list/show, export to a file, and import from that file. | The current rules are shown/importable/exportable and imports preserve comments/formatting behavior. | unit/integration/shell | untested |
| F7-005 | `mg lock` | Run `mg lock <valid-time>`. | The lock starts and reports the expected result. | integration/shell/manual | untested |
| F7-006 | `mg status` | Run status while unlocked and locked. | Status reports lock state, time left, blocked rules, covered browsers, health summary, and relevant enforcement mode. | unit/integration/shell/manual | untested |
| F7-007 | `mg logs` timestamped blocks and repairs | Generate a DNS or address-bar block and a repaired tamper event, then run `mg logs`. | Entries are timestamped and identify the rule and layer (`DNS`, `address bar`, or browser rule as applicable) plus repaired tamper attempts. | unit/integration/shell/manual | untested |
| F7-008 | Root-only log and silent browser blocks | Check log permissions and generate a Chromium policy/path-blocker block. | The log is root-only and auto-pruned; silent Chromium/path-blocker blocks are disclosed by `mg logs` as not individually loggable. | shell/integration/manual | untested |

## 8. One-command installer and downloadable package

| ID | Feature | Steps | Expected result | Automatable (shell/unit/integration/manual) | Status (untested) |
|---|---|---|---|---|---|
| F8-001 | Signed repository one-command install | On a clean supported Debian-family VM, run the landing-page install command. | The installer adds the signed apt repository and installs MindGate successfully. | integration/manual/shell | untested |
| F8-002 | Plain downloadable `.deb` | Download/build `mindgate_<version>_<arch>.deb` and inspect/install it. | A plain `.deb` is available and installs on a supported x86-64 Debian-family system. | integration/manual/shell | untested |
| F8-003 | Normal apt install and upgrade unlocked | After installation, run `sudo apt install mindgate` and `apt upgrade` with no active lock. | Install and upgrade work normally. | integration/shell/manual | untested |
| F8-004 | Removal after lock cleanup | Let a lock expire, remove/purge the package, and inspect firewall/policy/service/extension/state/log locations. | Removal removes everything: no leftover rules, policy files, services, extension, or enforcement state. | integration/manual/shell | untested |

## Edge cases

| ID | Feature | Steps | Expected result | Automatable (shell/unit/integration/manual) | Status (untested) |
|---|---|---|---|---|---|
| EC-001 | Empty input | Run `mg add ""`, `mg add "   "`, and import an empty blocklist file. | Empty input is rejected or produces no rule without corrupting the blocklist; an empty blocklist means no rules. | unit/integration/shell | untested |
| EC-002 | Unicode input | Test Unicode domains, keywords, paths, percent encodings, and mixed case. | Rules are normalized safely and matched without crashes or unintended broad matches. | unit/integration | untested |
| EC-003 | IPv6 | Test blocked/allowed domain DNS over IPv6 and IPv6 nft/redirection while locked. | IPv6 DNS is redirected and matching is enforced; IPv6 traffic cannot bypass the resolver policy. | unit/integration/shell/manual | untested |
| EC-004 | Concurrent CLI commands | Run simultaneous add/status/remove/log/blocklist/lock commands and overlapping socket requests. | Requests are serialized safely: no lost rules, lock state corruption, partial response, or unauthorized control. | unit/integration/shell | untested |
| EC-005 | Lock ends during a tamper attempt | Tamper with a policy/firewall/lock/blocklist file at the exact timer expiry boundary and run the next repair tick. | The lock ending disables enforcement completely and automatically; stale protected state is removed and cannot be repaired back into an active lock. | integration/manual/shell | untested |

## Undocumented behavior

Code behavior that is observed but not promised by the feature specification:

| ID | Feature | Steps | Expected result | Automatable (shell/unit/integration/manual) | Status (untested) |
|---|---|---|---|---|---|
| UD-001 | Hidden `mg is-locked` command | Run `mg is-locked`; verify exit code and output while locked/unlocked. | The exit status indicates lock state only; this behavior is not part of the public specification. | unit/integration/shell | untested |
| UD-002 | Microsoft Edge browser policy/extension coverage | Inspect policy and extension installation for Edge. | Edge may receive managed policy because the implementation includes Edge paths, although the numbered spec only guarantees Chromium broadly. | integration/manual | untested |
| UD-003 | Developer/scratch environment overrides | Run the daemon with `MINDGATE_*` state, socket, policy, NFT, and log overrides. | Overrides affect test/developer paths and do not document a production API promise. | unit/integration/shell | untested |
| UD-004 | Log retention thresholds | Generate more than 5,000 log lines or span more than 14 days. | Implementation may prune to 14 days/5,000 lines and collapse repeated entries; the spec only promises timestamped, root-only, auto-pruned logs. | unit/integration/shell/manual | untested |
| UD-005 | Static resolver port/health probe details | Probe `127.0.0.1:15353`, `[::1]`, `127.0.0.1:5354`, and the health name. | Internal ports and health probe names may exist for implementation health checks, but the spec does not promise a public interface. | unit/integration/shell | untested |

## Missing

Promised behavior for which the code review found no complete implementation surface:

| ID | Feature | Steps | Expected result | Automatable (shell/unit/integration/manual) | Status (untested) |
|---|---|---|---|---|---|
| MS-001 | DNS settings file restored after tampering | Edit `/etc/resolv.conf` or the system DNS configuration during an active lock, then wait for the repair loop. | The spec requires edited DNS settings to be restored within seconds; verify whether the implementation restores the original configuration rather than only redirecting DNS through nftables. | shell/integration/manual | untested |
| MS-002 | MindGate own executable/config files content restored | Edit or replace `/usr/bin/mg`, `/usr/sbin/mindgated`, systemd units, watchdog script, or apt hook during a lock, then wait. | The spec requires MindGate's own files to be restored within seconds; verify whether immutable flags alone are insufficient because content is not backed up/re-written by the repair loop. | shell/integration/manual | untested |
| MS-003 | Every DNS request including privileged/root traffic | Run a DNS lookup as UID 0 and verify whether nftables redirects and blocks it to the local resolver. | The spec promises all DNS on the machine (port 53, IPv4/IPv6), not an exception for root applications; confirm and add fallback behavior if root traffic bypasses the resolver. | shell/integration/manual | untested |
