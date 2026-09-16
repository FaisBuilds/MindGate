# MindGate v2 QA checklist

Everything below is the merge gate `SCOPE-V2.md` specifies for
`v2-proxy-arch`: the lock must survive the same tests MVP1 survived, with
no per-profile or incognito gap, before this merges to `main`.

## 1. Build + clean install

```bash
cd ~/Desktop/MindGate
cargo build --release
sudo bash ./installer/uninstall.sh   # idempotent; removes CA trust too
sudo bash ./installer/install.sh
mindgate doctor
```

## 2. Unit tests

```bash
cargo test --workspace
```

## 3. Block-list management (real config, daemon-owned)

```bash
mindgate block ls
mindgate block add domain example.com
mindgate block add path /r/gaming
mindgate block add keyword facebook
mindgate block ls
mindgate block rm domain example.com
# while LOCKED, `mindgate block add ...` must be refused with a clear reason
```

## 4. Lock-survival matrix (the SCOPE-V2 gate)

```bash
mindgate lock 15min
mindgate status
```

Then, one at a time, confirm the lock still holds and `mindgate status`
still reports it:

- [ ] Close the browser entirely and reopen -> still blocked
- [ ] Open a second browser / a different profile -> still blocked
- [ ] Open an incognito/private window -> still blocked
- [ ] `sudo systemctl kill -s KILL mindgated.service` -> watchdog restarts it,
      durable lease restored, lock still enforced
- [ ] Full reboot -> `mindgate status` shows the lock still active
- [ ] Screen-lock / suspend / resume -> no misbehavior (logind handling WIP —
      see CONTEXT.md open item 6)

Before the timer ends, `mindgate unlock` and `mindgate stop` must both be
refused with clear plain-English reasons.

## 5. Service health

```bash
systemctl is-active mindgated mindgate-watchdog
sudo systemctl status mindgated mindgate-watchdog --no-pager
mindgate logs
```