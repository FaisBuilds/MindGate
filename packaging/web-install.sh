mg add example.com
mg lock 5m#!/bin/bash
# MindGate one-command installer for Debian-family systems (Linux Mint, Ubuntu, Debian).
#
#   curl -fsSL https://faisbuilds.github.io/MindGate/apt/install.sh | sudo bash
#
# It adds MindGate's signed apt repository and installs the package. After
# that, `sudo apt install mindgate` and `apt upgrade` work as usual.
# Read it first if you like: it is short and does only what is listed here.
set -euo pipefail

REPO_URL="${MINDGATE_REPO_URL:-https://faisbuilds.github.io/MindGate/apt}"

if [[ ${EUID} -ne 0 ]]; then
    echo "Please run this as root: curl -fsSL ${REPO_URL}/install.sh | sudo bash" >&2
    exit 1
fi
if ! command -v apt-get >/dev/null 2>&1; then
    echo "MindGate v2.0 supports Debian-family systems (apt). Download the .deb from the releases page instead." >&2
    exit 1
fi

apt-get update -qq
apt-get install -y -qq ca-certificates curl gnupg nftables >/dev/null

install -d -m 0755 /usr/share/keyrings
curl -fsSL "${REPO_URL}/mindgate.gpg" -o /usr/share/keyrings/mindgate.gpg
chmod 0644 /usr/share/keyrings/mindgate.gpg

echo "deb [signed-by=/usr/share/keyrings/mindgate.gpg] ${REPO_URL} stable main" \
    > /etc/apt/sources.list.d/mindgate.list

apt-get update -qq
apt-get install -y mindgate

echo
echo "MindGate is installed. Next:"
echo "  mg add example.com     # choose what to block"
echo "  mg lock 5m             # your first lock is a 5-minute trial"
