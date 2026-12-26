#!/usr/bin/env bash
# Live Ubuntu VM verification script for Feature 4 (DNS Lockdown + DoH Off + 60s Fail-Open + SEC-7).
# Run INSIDE the Ubuntu VM (never on the host!).
set -euo pipefail

if [[ "$(systemd-detect-virt || true)" == "none" ]]; then
    echo "REFUSING TO RUN ON BARE-METAL HOST. Run this script inside an Ubuntu VM." >&2
    exit 1
fi

SUDO() { echo tester | sudo -S "$@" 2>/dev/null; }
BIN="${1:-/tmp/gauntlet}"

echo "=== 1. Install dependencies (dnsmasq-base, nftables, dnsutils, curl, tcpdump) ==="
SUDO env DEBIAN_FRONTEND=noninteractive apt-get update -qq
SUDO env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq dnsmasq-base nftables dnsutils curl tcpdump >/dev/null

echo "=== 2. Record pre-install firewall & DNS + add coexistence table (ufw/docker analog) ==="
SUDO nft add table inet test_coexist
SUDO nft add chain inet test_coexist input '{ type filter hook input priority 0; policy accept; }'
PRE_RESOLV="$(readlink /etc/resolv.conf)"
echo "Pre-install /etc/resolv.conf -> $PRE_RESOLV"

# Simulate installed browser roots so we verify policy install + status reporting
SUDO mkdir -p /opt/google/chrome /snap/firefox /var/snap/chromium/current /var/lib/flatpak/app/io.gitlab.librewolf-community

echo "=== 3. Install binary, init, add reddit.com ==="
SUDO install -m 0755 "$BIN" /usr/bin/gauntlet
SUDO gauntlet init
SUDO gauntlet add reddit.com

echo "=== 4. Verify persistent browser DoH-off policies installed at init ==="
cat /etc/opt/chrome/policies/managed/gauntlet-doh.json
grep -q '"DnsOverHttpsMode": "off"' /etc/opt/chrome/policies/managed/gauntlet-doh.json
cat /etc/firefox/policies/policies.json
grep -q '"Enabled": false' /etc/firefox/policies/policies.json
grep -q '"Locked": true' /etc/firefox/policies/policies.json
gauntlet status | grep -q "Google Chrome"
gauntlet status | grep -q "Firefox (snap)"
echo "F4_BROWSER_POLICIES_PASS"

echo "=== 5. Enter a 2-minute real window ==="
while (( $(date +%S | sed "s/^0//") > 40 )); do sleep 1; done
START_HM="$(date -d "+1 minute" +%H:%M)"
END_HM="$(date -d "+3 minutes" +%H:%M)"
echo "Now: $(date +%H:%M:%S) | Window: ${START_HM}-${END_HM}"
SUDO gauntlet schedule set daily "${START_HM}-${END_HM}"

DEADLINE=$((SECONDS + 90))
while (( SECONDS < DEADLINE )); do
    if gauntlet status | grep -q "inside window"; then
        break
    fi
    sleep 2
done
echo "=== 6. Inside window ($(date +%H:%M:%S)) ==="
gauntlet status
gauntlet status | grep -q "Firewall:    on (table inet gauntlet"

echo "=== 7. Verify T9: direct DNS bypass to 8.8.8.8 / 1.1.1.1 (UDP & TCP) redirected to local resolver ==="
BYPASS_UDP="$(dig +short +time=3 @8.8.8.8 reddit.com A)"
BYPASS_TCP="$(dig +short +tcp +time=3 @1.1.1.1 www.reddit.com A)"
echo "  dig @8.8.8.8 reddit.com (UDP)     -> $BYPASS_UDP"
echo "  dig @1.1.1.1 www.reddit.com (TCP) -> $BYPASS_TCP"
[[ "$BYPASS_UDP" == "0.0.0.0" ]]
[[ "$BYPASS_TCP" == "0.0.0.0" ]]
# Unblocked site STILL works even when querying 8.8.8.8 (redirected cleanly to gauntlet-dnsmasq!)
ALLOW_UDP="$(dig +short +time=5 @8.8.8.8 example.com A | head -n 1)"
echo "  dig @8.8.8.8 example.com (UDP)    -> $ALLOW_UDP"
[[ "$ALLOW_UDP" =~ ^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$ && "$ALLOW_UDP" != "0.0.0.0" ]]
echo "F4_T9_DNS_LOCKDOWN_PASS"

echo "=== 8. Verify T10: DoT (port 853) dropped, Firefox canary NXDOMAIN, DoH hostnames blocked ==="
# TCP 853 must fail/timeout (dropped by table inet gauntlet)
if timeout 3 bash -c 'cat < /dev/null > /dev/tcp/1.1.1.1/853' 2>/dev/null; then
    echo "FAIL: TCP port 853 (DoT) connected during window!" >&2
    exit 1
fi
echo "  TCP 1.1.1.1:853 -> DROPPED OK"

CANARY_STATUS="$(dig use-application-dns.net A | grep -o 'status: [A-Z]*')"
echo "  use-application-dns.net -> $CANARY_STATUS"
[[ "$CANARY_STATUS" == "status: NXDOMAIN" ]]

for doh in dns.google cloudflare-dns.com mozilla.cloudflare-dns.com dns.quad9.net; do
    ANS="$(dig +short "$doh" A)"
    echo "  $doh -> $ANS"
    [[ "$ANS" == "0.0.0.0" ]]
done
echo "F4_T10_DOH_DOT_BLOCK_PASS"

echo "=== 9. Wait for window end (${END_HM}) and verify exact pre-install DNS & firewall restoration ==="
DEADLINE=$((SECONDS + 180))
while (( SECONDS < DEADLINE )); do
    if gauntlet status | grep -q "outside window"; then
        break
    fi
    sleep 2
done
echo "Now: $(date +%H:%M:%S)"
gauntlet status

# table inet gauntlet MUST be gone; table inet test_coexist MUST still exist!
if SUDO nft list table inet gauntlet >/dev/null 2>&1; then
    echo "FAIL: table inet gauntlet still exists outside window!" >&2
    exit 1
fi
SUDO nft list table inet test_coexist >/dev/null
echo "  Coexistence table inet test_coexist intact; table inet gauntlet removed OK"

# /etc/resolv.conf restored identically and reddit.com resolves again
POST_RESOLV="$(readlink /etc/resolv.conf)"
[[ "$POST_RESOLV" == "$PRE_RESOLV" ]]
REDDIT_AFTER="$(dig +short reddit.com A | head -n 1)"
echo "  reddit.com outside window -> $REDDIT_AFTER"
[[ "$REDDIT_AFTER" =~ ^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$ && "$REDDIT_AFTER" != "0.0.0.0" ]]

# Browser policies MUST still exist outside window
test -f /etc/opt/chrome/policies/managed/gauntlet-doh.json
test -f /etc/firefox/policies/policies.json
echo "F4_OUTSIDE_WINDOW_RESTORE_PASS"

echo "=== 10. Verify 60-second resolver fail-open (internet never left broken) ==="
# Run as a single root block so we can break gauntlet-dnsmasq, trigger 2 enforce runs 61s apart, and restore
echo tester | sudo -S bash -c '
set -euo pipefail
gauntlet schedule set daily 00:00-24:00
# Simulate a broken local resolver by stopping it and moving dnsmasq aside
systemctl stop gauntlet-dnsmasq.service
mv /usr/sbin/dnsmasq /usr/sbin/dnsmasq.bak
trap "if [[ -f /usr/sbin/dnsmasq.bak ]]; then mv /usr/sbin/dnsmasq.bak /usr/sbin/dnsmasq; fi" EXIT
# Tick 1: detects resolver down
gauntlet enforce 2>&1 | tee /tmp/fo_tick1.log
grep -q "WARN \[GAUNTLET DNS\]" /tmp/fo_tick1.log
echo "  Waiting 61s for second tick to cross 60s fail-open threshold..."
sleep 61
# Tick 2: crosses 60s threshold -> MUST fail open loudly and restore normal DNS!
gauntlet enforce 2>&1 | tee /tmp/fo_tick2.log
grep -q "ERROR \[GAUNTLET FAIL-OPEN\]" /tmp/fo_tick2.log
! nft list table inet gauntlet >/dev/null 2>&1
test "$(readlink /etc/resolv.conf)" = "../run/systemd/resolve/stub-resolv.conf"
EX_IP="$(dig +short example.com A | head -n 1)"
echo "  After fail-open, example.com -> $EX_IP"
[[ "$EX_IP" =~ ^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$ && "$EX_IP" != "0.0.0.0" ]]
# Restore binary & recover
mv /usr/sbin/dnsmasq.bak /usr/sbin/dnsmasq
gauntlet recover >/dev/null
'
echo "F4_60S_FAIL_OPEN_PASS"

echo "=== 11. Verify SEC-7 (zero Gauntlet network calls) ==="
# Capture all non-SSH, non-OS-background traffic on default interface during Gauntlet commands
IFACE="$(ip route show default | awk '/default/ {print $5; exit}')"
SUDO timeout 4 tcpdump -i "$IFACE" -n "not port 22 and not arp and not port 123 and not port 67 and not port 68 and not icmp6" -w /tmp/sec7.pcap >/dev/null 2>&1 &
TCPDUMP_PID=$!
sleep 1
gauntlet status >/dev/null
gauntlet list >/dev/null
gauntlet schedule show >/dev/null
SUDO gauntlet enforce >/dev/null
wait "$TCPDUMP_PID" 2>/dev/null || true
PKTS="$(SUDO tcpdump -nn -r /tmp/sec7.pcap 2>/dev/null | wc -l || echo 0)"
echo "  Filtered external packets during Gauntlet commands + enforce: $PKTS"
[[ "$PKTS" -eq 0 ]]
echo "F4_SEC7_NO_NETWORK_PASS"

echo "FEATURE4_VM_ALL_PASS"
