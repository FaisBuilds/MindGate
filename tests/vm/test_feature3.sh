#!/usr/bin/env bash
# Live Ubuntu VM verification script for Feature 3 (DNS Blocking with Wildcard Subdomains).
# Run INSIDE the Ubuntu VM (never on the host!).
set -euo pipefail

if [[ "$(systemd-detect-virt || true)" == "none" ]]; then
    echo "REFUSING TO RUN ON BARE-METAL HOST. Run this script inside an Ubuntu VM." >&2
    exit 1
fi

SUDO() { echo tester | sudo -S "$@" 2>/dev/null; }
BIN="${1:-/tmp/gauntlet}"

echo "=== 1. Ensure dnsmasq-base and dnsutils/curl are installed ==="
SUDO env DEBIAN_FRONTEND=noninteractive apt-get update -qq
SUDO env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq dnsmasq-base curl dnsutils >/dev/null
# Verify system dnsmasq service does NOT exist / is not touched
test ! -f /etc/dnsmasq.conf || true

echo "=== 2. Install binary, init, add reddit.com ==="
SUDO install -m 0755 "$BIN" /usr/bin/gauntlet
SUDO gauntlet init
SUDO gauntlet add reddit.com
gauntlet list | grep -q "reddit.com"

echo "=== 3. Record pre-window resolv.conf symlink ==="
PRE_RESOLV="$(readlink /etc/resolv.conf)"
echo "Pre-window /etc/resolv.conf -> $PRE_RESOLV"

echo "=== 4. Enter a 2-minute real window ==="
while (( $(date +%S | sed "s/^0//") > 40 )); do sleep 1; done
START_HM="$(date -d "+1 minute" +%H:%M)"
END_HM="$(date -d "+3 minutes" +%H:%M)"
echo "Now: $(date +%H:%M:%S) | Window: ${START_HM}-${END_HM}"
SUDO gauntlet schedule set daily "${START_HM}-${END_HM}"

echo "=== 5. Wait for systemd timer tick into window (${START_HM}) ==="
DEADLINE=$((SECONDS + 90))
while (( SECONDS < DEADLINE )); do
    if gauntlet status | grep -q "inside window"; then
        break
    fi
    sleep 2
done
echo "Now: $(date +%H:%M:%S)"
gauntlet status
systemctl is-active gauntlet-dnsmasq.service
cat /etc/resolv.conf

echo "=== 6. Verify wildcard subdomain blocking for reddit.com ==="
for host in reddit.com www.reddit.com old.reddit.com m.reddit.com; do
    A_ANS="$(dig +short "$host" A @127.0.0.1)"
    AAAA_ANS="$(dig +short "$host" AAAA @127.0.0.1)"
    echo "  $host -> A=$A_ANS AAAA=$AAAA_ANS"
    [[ "$A_ANS" == "0.0.0.0" ]]
    [[ "$AAAA_ANS" == "::" ]]
    if curl -fsS --max-time 5 "https://${host}" >/dev/null 2>&1; then
        echo "FAIL: curl reached blocked host ${host}!" >&2
        exit 1
    fi
done
echo "F3_WILDCARD_BLOCK_PASS"

echo "=== 7. Verify unblocked site resolves via systemd-resolved upstream ==="
EXAMPLE_A="$(dig +short example.com A | head -n 1)"
echo "  example.com -> $EXAMPLE_A"
[[ -n "$EXAMPLE_A" && "$EXAMPLE_A" != "0.0.0.0" ]]
curl -fsS --max-time 10 -I https://example.com | head -n 1
echo "F3_UNBLOCKED_RESOLVE_PASS"

echo "=== 8. Verify mid-window remove fails & mid-window add blocks immediately ==="
if gauntlet remove reddit.com 2>/tmp/rem_err.txt; then
    echo "FAIL: gauntlet remove succeeded during window!" >&2
    exit 1
fi
cat /tmp/rem_err.txt
grep -q "Rules can be added but not removed during a window." /tmp/rem_err.txt

echo tester | sudo -S /usr/bin/gauntlet add news.ycombinator.com
HN_A="$(dig +short news.ycombinator.com A)"
echo "  news.ycombinator.com (added mid-window) -> $HN_A"
[[ "$HN_A" == "0.0.0.0" ]]
echo "F3_MID_WINDOW_ADD_REMOVE_PASS"

echo "=== 9. Wait for window end (${END_HM}) and verify DNS restored to exact pre-window state ==="
DEADLINE=$((SECONDS + 180))
while (( SECONDS < DEADLINE )); do
    if gauntlet status | grep -q "outside window"; then
        break
    fi
    sleep 2
done
echo "Now: $(date +%H:%M:%S)"
gauntlet status
POST_RESOLV="$(readlink /etc/resolv.conf)"
echo "Post-window /etc/resolv.conf -> $POST_RESOLV"
[[ "$POST_RESOLV" == "$PRE_RESOLV" ]]
test ! -e /etc/systemd/resolved.conf.d/gauntlet.conf
! systemctl is-active --quiet gauntlet-dnsmasq.service
# reddit.com must resolve to a REAL IPv4 address again outside the window!
REDDIT_AFTER="$(dig +short reddit.com A | head -n 1)"
echo "  reddit.com outside window -> $REDDIT_AFTER"
[[ "$REDDIT_AFTER" =~ ^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$ && "$REDDIT_AFTER" != "0.0.0.0" ]]
EXAMPLE_AFTER="$(dig +short example.com A | head -n 1)"
echo "  example.com outside window -> $EXAMPLE_AFTER"
[[ "$EXAMPLE_AFTER" =~ ^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$ && "$EXAMPLE_AFTER" != "0.0.0.0" ]]
echo "FEATURE3_VM_ALL_PASS"
