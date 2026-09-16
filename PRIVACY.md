# MindGate Privacy Policy

*Last updated: September 2026*

MindGate is built to run entirely on your own machine. This policy explains exactly what data the local daemon and its proxy touch — and, just as important, what they don't.

## The short version

- MindGate does not have a server. There is nothing to send your data *to*.
- Nothing MindGate reads ever leaves your computer.
- No analytics, no telemetry, no tracking, no accounts.
- Everything described below is also visible directly in the source code, since MindGate is open source: https://github.com/FaisBuilds/MindGate

## What the local proxy sees, and why

MindGate's enforcement is a local proxy that sits between your browser and the internet. It deliberately handles only the minimum needed to do its job:

- It reads request metadata (method, host, path, query string) for the requests it handles, and compares it against your block list. Blocked requests are rejected; everything else is forwarded.
- For HTTPS (`CONNECT`), it terminates the connection using a locally-generated root CA (installed into your system trust store on first start), applies the same block check, then re-encrypts the connection to the real site. The root CA and its per-site leaf certificates are generated and used entirely on your machine.
- **Bodies are not inspected.** The proxy checks request line and host — it does not read or store page content, request bodies, or response bodies.
- **No browsing history is kept.** Block *decisions* (and the host of a blocked request) appear in the daemon log for the `mindgate logs` debugging command; full URLs are not written to disk, and nothing about the sites you visit is recorded, indexed, or retained.

The honest trade-offs of running local TLS interception are stated in [`SCOPE-V2.md`](SCOPE-V2.md) and [`CONTEXT.md`](CONTEXT.md), not hidden in this document.

## What the local daemon (`mindgated`) owns, and why

The daemon runs on your machine and communicates with the CLI over a local Unix domain socket — never over the network. It owns the state a lock needs to be honest:

- The **durable lock lease** (`/var/lib/mindgate/lock.json`) and the **block list** (`/etc/mindgate/config.toml`) — both root-owned, both local, both editable only through MindGate's own commands. A locked rule set cannot be changed mid-lock.
- It uses `SO_PEERCRED` (a Linux kernel feature) to confirm that only your own user account, or root, can send it commands — a different local user on the same machine cannot query or control it.
- It never makes an outbound network connection. There is no server for it to talk to, and no telemetry it reports.

## What local system state MindGate reads, and why

The daemon reads only the minimum local system state needed to keep the lock honest:

- It checks whether the desktop session is currently locked or the system is suspended, using local system services (systemd-logind over D-Bus) — MVP1 had this; restoring it in the v2 rewrite is a tracked open item in [`CONTEXT.md`](CONTEXT.md).
- It does not inspect browser content, browsing history, or anything beyond the narrow lock-status signals needed to keep the enforcement gate sane.
- This information is used only in memory by the daemon to decide whether a lock remains active or whether the local gate should remain enforced.
- If that system check cannot be resolved, the daemon fails safe and does not gain any new bypass capability.

## Data storage and retention

- **Block list:** `/etc/mindgate/config.toml`, root-owned, managed via `mindgate block ...`. Removed by uninstalling.
- **Lock state:** `/var/lib/mindgate/lock.json`, root-owned, atomic writes, removed automatically when a lock expires. Removed by uninstalling.
- **Root CA:** `/etc/mindgate/root-ca.pem` and `.key`, root-owned, used only at runtime.
- Nothing else is written to disk. The proxy stores no URLs and no browsing history.
- **Uninstalling MindGate removes everything above, including the CA's system trust-store entries** — you are not left with an unused-but-trusted MindGate CA.

## What MindGate does not do

- It does not collect analytics or usage statistics.
- It does not create a user account or ask for one.
- It does not share, sell, or transmit any browsing data to anyone, including us — because there is no "us" on the other end of a connection. There is no backend server.
- It does not use cookies or any web-based tracking of its own.
- It does not read screen content, keystrokes, or DOM content. Keyword matching happens on URLs at the proxy layer; matching against rendered page text is explicitly out of v2 scope (see [`SCOPE-V2.md`](SCOPE-V2.md)).

## If this ever changes

Some planned future features (for example, an optional companion mobile app to remotely manage a lock, or cross-device sync) would require a server component. If and when that happens:

- Those features will be clearly optional and separate from the core daemon and proxy described here.
- This policy will be updated *before* any such feature ships, with a clear explanation of exactly what data that specific feature sends and why.
- The core local blocking and daemon functionality described above is not expected to change in this regard — it's a deliberate design choice, not a temporary one.

## Open source

Because MindGate is open source, you don't have to take this document's word for it. Every claim above can be checked directly against the code:

- Daemon + proxy + CA: `daemon/` in the repository
- CLI: `cli/` in the repository
- Shared lock/control protocol: `common/` in the repository
- Systemd units and installer scripts: `installer/` in the repository
- How it's all put together, including open gaps: `CONTEXT.md`

## Contact

Questions about this policy or MindGate's data practices: [faisal.eng41@gmail.com](mailto:faisal.eng41@gmail.com)