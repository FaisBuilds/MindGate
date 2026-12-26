#!/usr/bin/env bash
# Fresh Ubuntu VM end-to-end verification for Feature 5:
#   one-command install (checksum verified) -> 5-minute trial (DNS block + sudo denial)
#   -> trial auto-unlocks -> schedule set -> gauntlet uninstall -> zero remnants diff!
# Run INSIDE the Ubuntu VM (never on the host!).
set -euo pipefail

if [[ "$(systemd-detect-virt || true)" == "none" ]]; then
    echo "REFUSING TO RUN ON BARE-METAL HOST. Run this script inside an Ubuntu VM." >&2
    exit 1
fi

SUDO() { echo tester | sudo -S "$@" 2>/dev/null; }
DIST_DIR="${1:-/tmp/dist}"
INSTALL_SH="${2:-/tmp/web-install.sh}"

echo "=== 1. Pre-install baseline snapshot ==="
# Pre-install curl/dnsutils/nftables/dnsmasq-base BEFORE snapshot? No: let apt install
# dnsmasq-base & nftables via .deb Depends, and install dnsutils for dig checks.
SUDO env DEBIAN_FRONTEND=noninteractive apt-get update -qq
SUDO env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq dnsutils curl >/dev/null
# Simulate browser roots to also prove browser policy cleanup leaves zero remnants
SUDO mkdir -p /opt/google/chrome /snap/firefox

PRE_RESOLV="$(readlink /etc/resolv.conf)"
SUDO find /etc/systemd/system /etc/sudoers.d /etc/opt /etc/firefox /etc/chromium /etc/brave /etc/systemd/resolved.conf.d 2>/dev/null | sort > /tmp/pre_etc_dirs.txt || true
echo "Baseline /etc/resolv.conf -> $PRE_RESOLV"

echo "=== 2. Serve local dist/ over HTTP and test web-install.sh checksum failure + success ==="
python3 -m http.server 18080 --bind 127.0.0.1 --directory "$DIST_DIR" >/tmp/http.log 2>&1 &
HTTP_PID=$!
trap 'kill "$HTTP_PID" 2>/dev/null || true' EXIT
sleep 1

# Verify corrupted checksum is rejected by web-install.sh
mkdir -p /tmp/bad_dist
cp "$DIST_DIR"/*.deb /tmp/bad_dist/
sed 's/^./0/' "$DIST_DIR/SHA256SUMS" > /tmp/bad_dist/SHA256SUMS
python3 -m http.server 18081 --bind 127.0.0.1 --directory /tmp/bad_dist >/dev/null 2>&1 &
BAD_PID=$!
sleep 1
if GAUNTLET_RELEASE_URL="http://127.0.0.1:18081" sh "$INSTALL_SH" >/tmp/bad_inst.log 2>&1; then
    kill "$BAD_PID" 2>/dev/null || true
    echo "FAIL: web-install.sh accepted corrupted SHA256SUMS!" >&2
    exit 1
fi
kill "$BAD_PID" 2>/dev/null || true
grep -q "Checksum verification FAILED" /tmp/bad_inst.log
echo "F5_BAD_CHECKSUM_REJECTED_PASS"

# Real one-command install as non-root user, feeding the real sudo prompt via a controlling PTY
python3 - "$INSTALL_SH" <<'PY'
import os, pty, select, sys
script = sys.argv[1]
pid, master = pty.fork()
if pid == 0:
    os.environ["GAUNTLET_RELEASE_URL"] = "http://127.0.0.1:18080"
    os.environ["DEBIAN_FRONTEND"] = "noninteractive"
    os.execvp("sh", ["sh", script])

sent_pw = False
buf = b""
while True:
    r, _, _ = select.select([master], [], [], 1.0)
    if r:
        try:
            data = os.read(master, 4096)
        except OSError:
            break
        if not data:
            break
        sys.stdout.buffer.write(data)
        sys.stdout.flush()
        buf += data
        if not sent_pw and b"password for tester" in buf.lower():
            os.write(master, b"tester\n")
            sent_pw = True
    else:
        wpid, status = os.waitpid(pid, os.WNOHANG)
        if wpid == pid:
            os.close(master)
            sys.exit(os.waitstatus_to_exitcode(status))
os.close(master)
_, status = os.waitpid(pid, 0)
sys.exit(os.waitstatus_to_exitcode(status))
PY
which gauntlet
gauntlet --version
echo "F5_ONE_COMMAND_INSTALL_PASS"

echo "=== 3. Run gauntlet init -> starts REAL 5-minute trial window ==="
SUDO gauntlet init
gauntlet status
gauntlet status | grep -q "inside window (5-minute trial)"

echo "=== 4. Observe BOTH DNS block (dummy domain) AND sudo denial during trial ==="
TRIAL_A="$(dig +short gauntlet-trial.example.com A)"
echo "  gauntlet-trial.example.com -> $TRIAL_A"
[[ "$TRIAL_A" == "0.0.0.0" ]]
if curl -fsS --max-time 4 https://gauntlet-trial.example.com >/dev/null 2>&1; then
    echo "FAIL: curl reached dummy trial domain!" >&2
    exit 1
fi

if echo tester | sudo -S apt remove -y gauntlet >/dev/null 2>&1; then
    echo "FAIL: sudo apt remove gauntlet succeeded during trial!" >&2
    exit 1
fi
echo "  sudo apt remove gauntlet -> DENIED OK"

if gauntlet uninstall 2>/tmp/uninst_trial.err; then
    echo "FAIL: gauntlet uninstall succeeded during trial!" >&2
    exit 1
fi
grep -q "Cannot uninstall Gauntlet: a window is active" /tmp/uninst_trial.err
echo "F5_TRIAL_BLOCK_AND_DENIAL_PASS"

echo "=== 5. Wait for 5-minute trial to end by itself (~310s) ==="
DEADLINE=$((SECONDS + 380))
while (( SECONDS < DEADLINE )); do
    if gauntlet status | grep -q "outside window"; then
        echo "Trial ended automatically after ${SECONDS}s!"
        break
    fi
    sleep 5
done
gauntlet status
gauntlet status | grep -q "outside window"

# Confirm sudo returned automatically and works!
SUDO id | grep -q "uid=0(root)"
echo "F5_TRIAL_AUTO_UNLOCK_PASS"

echo "=== 6. Set a schedule & add a rule outside window ==="
SUDO gauntlet add reddit.com
# Pick a schedule that is guaranteed outside the current hour so we stay unlocked for uninstall
CUR_HR="$(date +%H)"
if [[ "$CUR_HR" == "03" ]]; then
    SCHED="05:00-06:00"
else
    SCHED="03:00-04:00"
fi
SUDO gauntlet schedule set mon-fri "$SCHED"
gauntlet schedule show | grep -q "mon-fri $SCHED"
gauntlet list | grep -q "reddit.com"

echo "=== 7. Run sudo gauntlet uninstall and verify ZERO remnants ==="
SUDO gauntlet uninstall

# Verify nothing left behind
test ! -e /usr/bin/gauntlet
test ! -e /etc/gauntlet
test ! -e /var/lib/gauntlet
test ! -e /etc/sudoers.d/99-gauntlet
test ! -e /etc/systemd/resolved.conf.d/gauntlet.conf
test ! -e /etc/systemd/system/gauntlet-enforce.service
test ! -e /etc/systemd/system/gauntlet-enforce.timer
test ! -e /etc/systemd/system/gauntlet-dnsmasq.service
test ! -e /usr/lib/systemd/system/gauntlet-enforce.service
test ! -e /usr/lib/systemd/system/gauntlet-enforce.timer
test ! -e /usr/lib/systemd/system/gauntlet-dnsmasq.service
test ! -e /etc/opt/chrome/policies/managed/gauntlet-doh.json
test ! -e /etc/firefox/policies/policies.json
! SUDO nft list table inet gauntlet >/dev/null 2>&1
[[ "$(readlink /etc/resolv.conf)" == "$PRE_RESOLV" ]]

SUDO find /etc/systemd/system /etc/sudoers.d /etc/opt /etc/firefox /etc/chromium /etc/brave /etc/systemd/resolved.conf.d 2>/dev/null | sort > /tmp/post_etc_dirs.txt || true
echo "=== Diff of watched /etc directories (must be empty!) ==="
diff -u /tmp/pre_etc_dirs.txt /tmp/post_etc_dirs.txt
echo "FEATURE5_FRESH_VM_E2E_PASS"
