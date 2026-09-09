# MindGate v2 — Scope

This document describes what changes in v2 and why. MVP1's `scope.md`
stays as-is and describes what's already shipped and working — do not
edit it for this. This file is the v2 direction, written down now,
built later (target start: Saturday). Same rule as MVP1's scope.md
applies here too: this describes the promise, not the code structure.

---

## Why v2 exists

MVP1's honest gap, stated plainly in its own "Known limitations"
section: incognito windows aren't protected unless manually enabled,
other browser profiles aren't protected unless the extension is loaded
into each one separately, and removing the extension is the actual
attack surface the daemon is racing against. These aren't bugs — they
were correct, honest MVP1 scope boundaries. But they are real cracks a
determined-in-the-moment user can find in seconds, and closing them is
what v2 is for.

**The v2 promise, upgraded from MVP1's:** MVP1 promises "survives you
trying to get out of it, within the profile you set it up in." V2
promises "survives you trying to get out of it, period" — no
per-profile gap, no incognito gap, no delete-the-extension gap.

## What changes: architecture

**Out:** the browser extension as the enforcement mechanism. No more
native-messaging heartbeat between daemon and extension. No more
per-profile "load unpacked" step. No more "allow in incognito" toggle.

**In:** a local transparent proxy that intercepts outbound HTTP/HTTPS
traffic system-wide — every browser, every profile, incognito
included, since enforcement now sits below the browser entirely, not
inside Chrome's extension permission model.

**Stays exactly the same, reused as-is:** the daemon's core
stubbornness — root-owned, systemd-managed, watchdog-restarted on
crash, refuses clean shutdown while a lock is active, systemd-logind
D-Bus session-lock/resume handling. This is MindGate's actual proven
differentiator and none of it needs to be rebuilt. The daemon stops
watching an extension's heartbeat and starts gating the proxy process
instead — same authority, different thing it's guarding.

**New requirement:** a locally-generated root CA certificate, installed
once into the system trust store, so the proxy can inspect HTTPS
traffic (needed to keep keyword/path blocking working on encrypted
sites, which is nearly everything now). One-time setup step, not
per-browser, not per-profile — this is what actually collapses MVP1's
"load into every profile" friction into a single system-level step.

**Backup enforcement layer:** nftables/network-level rules as a second,
lower layer underneath the proxy — even in the unlikely case the proxy
process is killed, a network rule can still block at the OS level
until the watchdog restarts the proxy. Belt and suspenders, matching
the existing "stubborn at multiple layers" philosophy already proven
in MVP1's daemon design.

## What MindGate blocks (v2)

Same categories as MVP1, re-implemented at the proxy layer instead of
the extension layer:

- **Websites** — by domain, matched against the proxy's intercepted
  requests, not a DNS/hosts-file approach (keeps URL-level granularity,
  not just domain-level).
- **Paths** — path prefix under a domain, matched against decrypted
  HTTPS request URLs.
- **Keywords in URLs** — matched against the request path/query string.
- **Subreddits** — matched against Reddit URLs, same as MVP1.

**Honest trade-off, stated plainly (same honesty standard as MVP1's
scope.md):** MVP1's DOM-content keyword scan (matching against
*rendered page text*, not just the URL) does not carry over cleanly. A
proxy sees raw HTTP request/response bodies, not JavaScript-rendered
DOM content after the page executes. V2 ships without full DOM-text
scanning at launch — URL/path/domain/subreddit blocking is fully
covered, rendered-page-text keyword matching is deferred. This is a
real capability gap versus MVP1, not glossed over, and gets its own
line in "Known limitations" below.

## What a "lock" guarantees (v2)

Same guarantees as MVP1's scope.md, extended:

- Once locked, the block list cannot be edited or cleared before the
  lock's end time.
- The daemon refuses shutdown while a lock is active (unchanged).
- **New:** closing any browser, closing all browsers, opening a new
  browser profile, or opening an incognito/private window does **not**
  end or bypass a lock — enforcement is system-wide, not
  browser-instance-specific.
- **New:** there is no "remove the extension" bypass, because there is
  no extension. The only remaining attack surface is killing the
  daemon/proxy process directly — which is exactly what the existing
  watchdog and root-ownership model already defends against.
- When a lock's timer ends, the block clears automatically, same as
  MVP1.

## CLI (v2 identity)

CLI-first, plain-English commands, no required flags for the common
case — this is deliberate positioning, not just a technical choice.
Chomper (the closest open-source comparable) never shipped a GUI in 8+
years despite its own maintainer publicly asking for help building
one, and its own users cite "not very user-friendly" as the top
complaint. MindGate v2 doesn't try to out-GUI anyone — it goes all-in
on making the CLI itself feel inviting:

```
mindgate lock 25min
mindgate lock forever
mindgate status
mindgate unlock          # refuses with a clear reason if still locked
mindgate doctor
```

Every error message states what happened and what to do next in plain
language — never a bare stack trace or errno. This is a cheap,
high-leverage design rule, not a nice-to-have.

## Platforms & browsers (v2)

- **OS:** same systemd dependency as MVP1 — the proxy/CA-trust setup is
  actually *less* browser-specific than MVP1's per-browser
  native-messaging registration, so Debian-family coverage (Mint,
  Ubuntu, Pop!_OS) is realistic to confirm quickly, and Arch/Fedora
  become realistic to test (not just "expected") sooner than they were
  in MVP1, since there's no per-browser extension-loading step to
  redo per distro.
- **Browsers:** all of them, including ones MVP1 never listed — proxy +
  system CA trust works the same regardless of which browser is
  running, since enforcement no longer depends on a browser-specific
  extension API. This is the actual architectural win: browser support
  becomes "does this browser respect the system CA trust store"
  (nearly universal) instead of "did we write and load an extension
  for it."
- **Firefox:** now realistically in scope for v2, where it was
  explicitly deferred in MVP1 — Firefox respects system CA certs same
  as Chromium browsers, so the extension-API incompatibility that
  blocked MVP1's Firefox support doesn't apply to a proxy-based
  approach.

## Known limitations (v2, by design — same honesty standard as MVP1)

- **DOM-rendered-text keyword scanning is not in v2's initial scope**
  (see trade-off above) — URL/path/domain/subreddit blocking is fully
  covered; matching against JavaScript-rendered page content is
  deferred to a later iteration.
- **A different OS user account, or booting different media entirely**
  — same limitation as MVP1, unchanged. V2 protects against
  impulsive/accidental bypass within the installed system, not a
  determined effort to route around the whole OS.
- **Uninstalling everything while unlocked** — same as MVP1, by design,
  not a gap.
- **Killing the daemon/proxy process itself** — the watchdog defends
  against this (auto-restart), but a sufficiently determined user with
  root access on their own machine can still fight the watchdog
  directly. No local software can fully defend against a user with
  root who is determined enough — MVP1 never claimed this either, and
  v2 doesn't claim it now. The bar is "survives impulsive bypass," not
  "survives a determined systems administrator attacking their own
  box."

## What to remove from the current codebase, going into v2

- Native-messaging host registration code (per-browser)
- Extension heartbeat-listening logic in the daemon
- The "load unpacked" / "allow in incognito" install steps and their
  landing-page copy
- Per-profile extension-loading instructions (`mindgate profiles`
  command, if built, becomes unnecessary — the whole problem it worked
  around goes away)

## What to keep and move forward unchanged

- The daemon's root-ownership, watchdog, and shutdown-refusal logic —
  this is the actual proven asset, reused wholesale
- systemd-logind D-Bus session-lock/resume handling, including the
  reliability fixes already landed (the heartbeat-timing race fix
  applies conceptually the same way — trust the lock/unlock signal as
  authoritative, don't guess off timing)
- CHANGELOG.md discipline, release process, brand, landing page core
  message and identity (dark/amber-red CRT aesthetic, IBM Plex fonts)
- The honest-limitations-box pattern on the landing page — v2 gets its
  own updated version of this box, same spirit

## Repo strategy

Do not build this on `main`. Current MindGate is shipped and has real
(if few) users — don't destabilize it mid-transition.

1. Create a new branch: `git checkout -b v2-proxy-arch`
2. Build and test the proxy+daemon rewrite there, fully isolated
3. `main` keeps receiving only the current 1hr/week maintenance-level
   fixes in the meantime — the two codebases don't fight each other
4. Once `v2-proxy-arch` has a genuinely working MVP (lock survives
   extension-removal-equivalent tests, survives profile/incognito
   switching, survives the same session-lock/resume tests MVP1 was
   validated against) — merge to `main` as a major version bump
   (v0.x → v1.0, since this is the "no more known gaps" milestone,
   not just another point release)
5. Tag and release normally per existing CHANGELOG.md discipline, but
   this release gets a full write-up (not just a changelog line) given
   it's a genuine architecture change users should understand

## Open questions — decide these before Copilot writes code, not during

These are real gaps in this scope as written. Answering them now avoids
Copilot making silent assumptions that are wrong or inconsistent.

1. **System-wide interception scope: browsers only, or every process?**
   A transparent proxy set up via iptables/nftables `REDIRECT` rules
   intercepts traffic from *every* process on the machine by default,
   not just browsers — a background app, a CLI tool making HTTP
   requests, anything. Decide explicitly: does v2 redirect all outbound
   traffic on ports 80/443 (simplest, matches "system-wide" framing,
   but blocks non-browser apps too), or does it scope to specific
   browser process UIDs/cgroups only (more surgical, more complex to
   set up correctly)? Recommendation: start with all traffic on 80/443
   — simplest to build, and "MindGate blocks the whole machine's web
   access to X" is arguably a *stronger* stubbornness story, not a
   weaker one, as long as it's stated clearly on the landing page.

2. **Firefox uses its own certificate store, not the system one, on
   most Linux distros.** The "any browser works because CA trust is
   system-wide" claim in this doc is true for Chromium-based browsers
   (they read the system trust store) but **not automatically true for
   Firefox**, which maintains a separate NSS certificate database.
   Firefox support needs an explicit additional step (importing the CA
   into Firefox's own cert store, either manually documented or
   automated via a script touching `~/.mozilla/firefox/*/cert9.db`).
   Update the "Firefox now realistically in scope" claim above to:
   realistically in scope, with one extra install step, not zero extra
   work.

3. **What exactly triggers a "kill the browser" response in v2?**
   MVP1's daemon kills the browser when the extension's heartbeat
   stops. V2 has no extension and no heartbeat. Decide the v2
   equivalent explicitly: is it "proxy process health" (daemon
   monitors its own proxy, restarts if it dies — no browser-killing
   needed at all, since traffic is already redirected at the network
   level and simply won't flow if the proxy's down, which itself blocks
   everything, arguably a *stronger* fail-state than MVP1's)? This is
   likely a simplification in v2's favor — worth stating outright
   rather than leaving unspecified.

4. **Logging/privacy scope.** A MITM proxy technically sees every URL
   (and, if not careful, request/response bodies) of every site the
   user visits, including sites having nothing to do with blocking.
   State explicitly in this doc, before coding: MindGate's proxy
   inspects requests only to check against the block list, does not
   log or persist browsing history/content, and processes everything
   locally with nothing sent anywhere. This needs to be true in the
   implementation, not just claimed — worth a code-level rule (no
   writing visited-URL content to disk/logs beyond what's needed for
   the `mindgate logs` debugging command, which should log
   block/allow decisions, not full browsing history).

5. **Uninstall/cert cleanup.** MVP1's uninstall story is simple (remove
   daemon + extension). V2 adds a root CA cert installed system-wide —
   uninstalling must also remove that cert from the trust store, or a
   user is left with an unused-but-trusted CA on their machine after
   uninstalling, which is a real security hygiene issue worth treating
   as a launch blocker, not a cleanup nice-to-have.

## Target timeline

Start: Monday (per existing weekend-project discipline — this is
scheduled deliberate time, same category as Khonsu, not squeezed into
weekday hours already committed to Angerona/uni).

Rough MVP shape, weeks not months, reusing proven daemon logic instead
of starting from zero:
- Proxy intercepts and blocks by domain/path/URL (Chomper parity)
- Existing daemon logic wired to gate the proxy instead of the
  extension heartbeat
- Local CA generation + one-time trust-store install script
- Basic keyword matching against decrypted request URLs/bodies
  (partial DOM-scan replacement, not full parity — accepted trade-off)

---

*This file describes the v2 promise and direction. Implementation
details (file structure, proxy library choice, CA generation specifics)
belong in `CONTEXT.md` once building starts, not here — same separation
of concerns as MVP1's scope.md already establishes.*