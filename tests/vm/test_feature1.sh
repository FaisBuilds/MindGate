#!/usr/bin/env bash
# VM-only verification script for Feature 1 (Walking Skeleton).
# Run INSIDE an Ubuntu VM (never on your host machine!).
set -euo pipefail

if [[ "$(systemd-detect-virt || true)" == "none" ]]; then
    echo "REFUSING TO RUN ON BARE-METAL HOST. Run this script inside an Ubuntu VM." >&2
    exit 1
fi

BIN="${1:-./target/release/gauntlet}"
if [[ ! -x "$BIN" ]]; then
    echo "Binary not found or not executable: $BIN" >&2
    echo "Build first with: cargo build --release" >&2
    exit 1
fi

echo "==> Installing binary to /usr/bin/gauntlet"
sudo install -m 0755 "$BIN" /usr/bin/gauntlet

echo "==> Running gauntlet init"
sudo gauntlet init

echo "==> Checking file permissions (SEC-6)"
stat -c '%a %U:%G %n' /etc/gauntlet/config.toml /var/lib/gauntlet/state.json

echo "==> Checking status without sudo (SEC-8)"
gauntlet status
gauntlet schedule show

# Create a 2-minute test window starting at the next minute boundary
START_HHMM="$(date -d '+1 minute' +%H:%M)"
END_HHMM="$(date -d '+3 minutes' +%H:%M)"
echo "==> Setting test schedule: daily ${START_HHMM}-${END_HHMM}"
sudo gauntlet schedule set daily "${START_HHMM}-${END_HHMM}"

echo "==> Status BEFORE boundary (expect: outside window)"
gauntlet status

echo "==> Waiting 70s to cross start boundary..."
sleep 70
echo "==> Status INSIDE window (expect: inside window)"
gauntlet status

echo "==> Stopping timer to verify nothing breaks when timer is stopped"
sudo systemctl stop gauntlet-enforce.timer
gauntlet status

echo "==> Re-enabling timer and waiting for end boundary..."
sudo systemctl start gauntlet-enforce.timer
sleep 130
echo "==> Status AFTER end boundary (expect: outside window)"
gauntlet status

echo "==> Feature 1 live VM checks complete."
echo "Next manual VM checks:"
echo "  1. Reboot during an active window and confirm 'gauntlet status' shows 'inside window' within 60s of boot."
echo "  2. Suspend/pause the VM across a window boundary, resume, and confirm 'gauntlet status' reconciles within 60s."
