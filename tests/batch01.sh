#!/usr/bin/bash
set -euo pipefail

OUT="tests/batch01.log"
: > "$OUT"

pass() { printf 'PASS %s\n' "$1" | tee -a "$OUT"; }
fail() { printf 'FAIL %s\n' "$1" | tee -a "$OUT"; }

record() {
    printf '\n$ %s\n' "$*" | tee -a "$OUT"
    "$@" 2>&1 | tee -a "$OUT"
}

echo "Batch 01 test output" | tee -a "$OUT"
echo "START $(date --iso-8601=seconds)" | tee -a "$OUT"

# SC-001: local daemon identity and privacy/build boundaries.
echo "" | tee -a "$OUT"
echo "SC-001" | tee -a "$OUT"
if ps -eo user,cmd | awk '$1=="root" && $2=="/usr/sbin/mindgated" {found=1} END{exit !found}' &&
   systemctl is-active mindgated.service >>"$OUT" 2>&1 &&
   rg -n "telemetry|root certificate|TLS interception|account" docs/SCOPE-V2.md README.md >>"$OUT" 2>&1; then
    pass "SC-001"
else
    fail "SC-001"
fi

# SC-002: active lock establishes domain/DNS and Chromium policy surfaces.
echo "" | tee -a "$OUT"
echo "SC-002" | tee -a "$OUT"
sudo -A mg lock 5m >>"$OUT" 2>&1 || true
sleep 4
sudo -A mg status > /tmp/mindgate-batch01-status.txt 2>&1 || true
cat /tmp/mindgate-batch01-status.txt >>"$OUT"
if grep -Fq "LOCKED" /tmp/mindgate-batch01-status.txt &&
   sudo -A nft list table inet mindgate >>"$OUT" 2>&1 &&
   test -f /etc/opt/chrome/policies/managed/mindgate-v2.json; then
    pass "SC-002"
else
    fail "SC-002"
fi

# PV-001: remove enforcement surfaces and prove the live loop restores them.
echo "" | tee -a "$OUT"
echo "PV-001" | tee -a "$OUT"
sudo -A nft delete table inet mindgate >>"$OUT" 2>&1 || true
sudo -A chattr -i /etc/opt/chrome/policies/managed/mindgate-v2.json >>"$OUT" 2>&1 || true
sudo -A rm -f /etc/opt/chrome/policies/managed/mindgate-v2.json >>"$OUT" 2>&1 || true
sleep 7
sudo -A mg status >>"$OUT" 2>&1
RESTORED=1
sudo -A nft list table inet mindgate >>"$OUT" 2>&1 || RESTORED=0
test -f /etc/opt/chrome/policies/managed/mindgate-v2.json || RESTORED=0
if test "$RESTORED" -eq 1; then
    pass "PV-001"
else
    fail "PV-001"
fi

# PV-002: existing lock unit tests prove no negative remaining time,
# clock changes cannot shorten, and locks cannot be replaced.
echo "" | tee -a "$OUT"
echo "PV-002" | tee -a "$OUT"
if cargo test -p mindgate-daemon lock::tests --locked 2>&1 | tee -a "$OUT" &&
   cargo test -p mindgate-common forever_and_overflow_are_rejected --locked 2>&1 | tee -a "$OUT"; then
    pass "PV-002"
else
    fail "PV-002"
fi

# F1-001: existing domain detection unit test proves exact rule shape.
echo "" | tee -a "$OUT"
echo "F1-001" | tee -a "$OUT"
if cargo test -p mindgate-common detect_rules_by_shape --locked 2>&1 | tee -a "$OUT"; then
    pass "F1-001"
else
    fail "F1-001"
fi

echo "END $(date --iso-8601=seconds)" | tee -a "$OUT"
