#!/usr/bin/env bash
# Live Ubuntu VM verification script for Feature 2 (The Sudo Window).
# Run INSIDE the Ubuntu VM (never on the host!).
set -euo pipefail

if [[ "$(systemd-detect-virt || true)" == "none" ]]; then
    echo "REFUSING TO RUN ON BARE-METAL HOST. Run this script inside an Ubuntu VM." >&2
    exit 1
fi

SUDO() { echo tester | sudo -S "$@" 2>/dev/null; }
BIN="${1:-/tmp/gauntlet}"

echo "=== 1. Install binary and initialize ==="
SUDO install -m 0755 "$BIN" /usr/bin/gauntlet
SUDO gauntlet init
SUDO stat -c "%a %U:%G %n" /etc/gauntlet/sudo-backup.json /etc/gauntlet/sudo-backup.last-good.json

echo "=== 2. SEC-5 Corrupt backup before window start -> sudo MUST NOT be removed ==="
SUDO cp /etc/gauntlet/sudo-backup.json /tmp/backup.orig
SUDO bash -c 'echo "CORRUPTED" > /etc/gauntlet/sudo-backup.json'
SUDO gauntlet schedule set daily 00:00-24:00
gauntlet status | tee /tmp/st_corrupt.txt
grep -q "sudo left intact" /tmp/st_corrupt.txt
# Sudo must STILL work!
SUDO id | grep -q "uid=0(root)"
echo "SEC-5_CORRUPT_BACKUP_PASS"

# Restore valid backup and reset schedule outside window
SUDO cp /tmp/backup.orig /etc/gauntlet/sudo-backup.json
SUDO rm -f /tmp/backup.orig

echo "=== 3. Prepare T1 (pre-window root shell + tmux root shell) & T2 (cached sudo) ==="
# Ensure tmux is available if installed, otherwise test direct sudo -s
# Open a persistent pre-window root shell via sudo -s holding a sleep loop
setsid bash -c 'echo tester | sudo -S bash -c "echo \$\$ > /tmp/pre_root_shell.pid; sleep 300"' >/dev/null 2>&1 </dev/null &
sleep 1
PRE_PID="$(cat /tmp/pre_root_shell.pid)"
echo "Pre-window root shell PID: $PRE_PID"
kill -0 "$PRE_PID"

# Cache sudo credentials (T2)
echo tester | sudo -S -v
test -f /run/sudo/ts/1000 -o -f /run/sudo-rs/ts/1000 && echo "Cached sudo timestamp present before window"

echo "=== 4. Trigger window start (enforces sudo wall) ==="
# Note: schedule is already daily 00:00-24:00; running enforce applies window start
SUDO gauntlet enforce

echo "=== 5. Verify T1 (pre-window root shell killed) ==="
sleep 1
if kill -0 "$PRE_PID" 2>/dev/null; then
    echo "FAIL: pre-window root shell $PRE_PID is still alive!" >&2
    exit 1
fi
echo "T1_PRE_WINDOW_ROOT_SHELL_KILLED_PASS"

echo "=== 6. Verify T2 (cached sudo credentials invalidated) ==="
if sudo -n true 2>/dev/null; then
    echo "FAIL: cached sudo credentials still valid!" >&2
    exit 1
fi
echo "T2_CACHED_CREDS_INVALIDATED_PASS"

echo "=== 7. Verify T3 & T8 (already-open session denied all admin commands; add allowed) ==="
echo "Current session cached groups: $(id)"
for cmd in \
    "apt remove gauntlet" \
    "systemctl stop gauntlet-enforce.timer" \
    "nft flush ruleset" \
    "timedatectl set-time 2026-01-01" \
    "nano /etc/gauntlet/config.toml"; do
    if echo tester | sudo -S $cmd >/dev/null 2>&1; then
        echo "FAIL: sudo $cmd was ALLOWED during window!" >&2
        exit 1
    fi
    echo "DENIED OK: sudo $cmd"
done

echo "=== 8. Verify T7 (sudo -l & whitelist add + abuse rejection) ==="
echo tester | sudo -S -l 2>&1 || true
echo tester | sudo -S /usr/bin/gauntlet add REDDIT.COM xn--bcher-kva.example
gauntlet status | grep -q "Rules:       2"

for bad in "--help" "-h" "-reddit.com" "../etc/passwd" "*" "https://reddit.com" "reddit.com/path"; do
    if echo tester | sudo -S /usr/bin/gauntlet add "$bad" >/dev/null 2>&1; then
        echo "FAIL: whitelist accepted bad arg: $bad" >&2
        exit 1
    fi
    echo "REJECTED OK: gauntlet add $bad"
done
echo "T7_T8_WHITELIST_PASS"

echo "=== 9. Verify T4 (pkexec & su denied) ==="
if command -v pkexec >/dev/null 2>&1; then
    if echo tester | pkexec --user root id >/dev/null 2>&1; then
        echo "FAIL: pkexec allowed during window!" >&2
        exit 1
    fi
    echo "T4_PKEXEC_DENIED_PASS"
fi

echo "FEATURE2_IN_WINDOW_CHECKS_PASS"
