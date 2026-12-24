   # MindGate v2

   *Simple. Stubborn. Local.*

   ## What it is

   MindGate is a command-line blocker for Linux. You add rules (websites, paths, subreddits or keywords), start a timed lock with `mg lock 2h`, and until the timer ends MindGate blocks them: domains in every app on the machine, and paths, subreddits and keywords in Chromium-based browsers. A root-owned background service enforces the lock, a second watchdog restarts it if it dies, and the lock survives reboots. There is no account, no telemetry, no root certificate and no TLS interception. Nothing leaves your machine.

   ## Problem

   There is no good self-control blocker on Linux. PluckEye is too complex and once locked the maker out of the internet. Digital Zen did not work. Chomper is outdated. Cold Turkey is not available on Linux. The only workaround that held was a hosts-file block plus a guest account whose password someone else holds, which means telling another person about the habit.

   ## Who it's for

   Linux desktop users (Debian-family first, starting with Linux Mint) who know they need a lock they cannot talk themselves out of in a weak moment, and who want it private: no account, no telemetry, nobody else involved. The first user is the maker.

   ## Product Value

   - It exists on Linux and it is maintained.
   - One command to install, a handful of commands to use.
   - The lock holds against the impulsive moment: killing the service, flushing firewall rules, changing DNS settings or deleting policy files gets repaired within seconds.
   - Every lock ends when its timer ends. No one is trapped, because there are no endless locks.
   - Private by design, free and open source. There is no pricing.

   ## MVP and Feature List

   1. **Domain and subdomain blocking.** Blocking `example.com` also blocks `www.example.com` and every other subdomain, in every app on the machine, not only browsers. The user sees "site can't be reached".
   2. **Subpath and Reddit subreddit blocking.** A path prefix such as `reddit.com/r/foo` or `site.com/videos` is blocked, along with everything beneath it, in Chromium-based browsers (Chrome, Chromium, Brave) through a locally packaged managed extension and the browser's blocked page. A subreddit is just a path rule on `reddit.com/r/<name>`, and `mg add r/foo` is accepted as a shortcut. Path matching ignores case and trailing slashes and works on `www`, `old` and `m` subdomains. The path blocker checks request URLs only, not page contents. Limit: 1,000 path rules, and `mg blocklist` warns when approaching the browser-rule limits.
   3. **Basic URL keyword blocking.** A keyword (at least 3 characters) blocks any domain whose name contains it as a whole word or label (so `sex` does not block `essex.ac.uk`), and any address-bar search or typed URL containing it, which shows an amber MindGate block page. Matching ignores case and treats encoded or separated forms (`porn%20hub`, `p-o-r-n`) the same. A tiny policy-installed offline extension extends this to keywords in any URL or in-site search once its prototype passes on current Chromium browsers; if it does not, v2.0 ships without it and says so. Keywords in page text are not scanned.
   4. **System-wide DNS enforcement.** A local resolver answers all DNS on the machine. Firewall rules force every DNS request (port 53, IPv4 and IPv6) to it and block DNS-over-TLS, and browser policy turns off the browser's built-in DNS-over-HTTPS, so changing DNS settings does not help. If the resolver fails, a minimal static blocklist takes over within seconds, and only if that fails too does MindGate restore normal DNS, loudly, so a bug never takes the internet down.
   5. **Root-owned daemon and watchdog.** The daemon runs as root under systemd. If it is stopped, killed or frozen, it is restarted, and a second independent watchdog restarts the first. A systemd path-watcher on policy and firewall files and a package-manager hook make sure no single command ends the lock. Deleted or edited firewall rules, DNS settings, browser policy files and MindGate's own files are restored within seconds and logged, never punished. `sudo apt remove mindgate` is refused during a lock. Control commands are accepted only from root through a root-owned local socket.
   6. **Persistent timed locks.** `mg lock 25m`, `2h`, `3d`, `1d12h` or `2w`, up to 7 days in v2.0. The lock survives reboots and is back in force at boot before the network is fully up. Moving the system clock forward or backward does not end it early. There is no `forever` and no `unlock`. Rules can be added during a lock but never removed before it ends. When the timer ends, enforcement stops completely and automatically. Any lock of one day or longer asks for a typed confirmation showing the exact end date, and the first lock is a 5-minute trial.
   7. **Simple CLI.** Plain-English commands and error messages that say what happened and what to do next:
      - `mg add <thing>`: detects domain, path, subreddit or keyword, shows what it will match, and asks for confirmation. `--as` overrides detection.
      - `mg remove <thing>`: works only while unlocked.
      - `mg blocklist`: shows the current rules. and imports/exports the blocklist
      - `mg lock <time>`: starts the lock.
      - `mg status`: lock state, time left, what is blocked, which browsers are covered, and a one-line health summary.
      - `mg logs`: timestamped entries with the rule that fired, the layer that caught it (DNS, address bar or browser rule), and repaired tamper attempts. Logs live in a root-only file and auto-prune. Blocks done silently by Chromium policy or the path-blocker extension cannot be logged, and the logs say so.
   8. **One-command installer and downloadable `.deb`.** One command from the landing page adds a signed apt repository and installs, and a plain `.deb` is available to download. After that `sudo apt install mindgate` and `apt upgrade` work normally. Uninstalling after a lock removes everything: no leftover rules, policy files, services or extension.

   ## Tech (What we are using to make it happen)

   Assumed stack: the maker works in Rust and has built Rust Linux tools, so MindGate is a single Rust program. If you already have a daemon or boilerplate you want to reuse, tell me and I will start from it. There is no web stack except the landing page, which is already done and not part of this scope.

   **Auth:** none, by design. There are no accounts and no network API. The only authority boundary is local: the control socket is root-owned and the daemon checks the caller's user ID. The block page server listens on `127.0.0.1` only and has no control endpoints.

   - Rust, one binary (`mg`) with a background mode: one static file is easy to package and has no runtime to break.
   - `clap`: mature, standard way to build a subcommand CLI.
   - Tokio: async runtime for the DNS server and the local block-page server.
   - `hickory-server` (as a library, version pinned): DNS forwarder with custom logic for matching keywords inside host names.
   - Minimal static mode (a second mode of the same `mg` binary): serves only a generated blocklist, so the part that can crash is tiny.
   - nftables (IPv4 and IPv6): redirects all DNS to the local resolver and blocks DNS-over-TLS.
   - Chromium managed policies (root-owned JSON files): URL and path blocking, search-engine control, and turning off the browser's built-in DNS-over-HTTPS.
   - Tiny HTTP server on `127.0.0.1`: receives address-bar searches, matches keywords, and shows the amber block page or forwards to the real search engine.
   - Policy-installed extension (optional, gated by a prototype test): the only way to see keywords in in-site searches without TLS interception.
   - systemd service, systemd `.path` unit and an apt `DPkg::Pre-Invoke` hook: independent mechanisms with different failure modes, so one command cannot end them all.
   - `Restart=always` plus a liveness heartbeat: restarts crashed processes, and the heartbeat catches frozen ones.
   - Monotonic clock plus the OS time-sync status: makes the lock immune to clock changes without any network call.
   - `chattr +i` on MindGate's files: a cheap speed bump for anyone trying to delete them.
   - `cargo-deb` and a signed apt repository on GitHub Pages: gives one-command install, `.deb` download, and normal upgrades.
   - Package pre-removal script: refuses removal while a lock is active.
   - GitHub Actions: builds, tests and tags releases.
