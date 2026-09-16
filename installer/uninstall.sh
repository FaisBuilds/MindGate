#!/bin/bash
#
# MindGate Uninstaller (v2)
#
# Removes everything install.sh set up:
#   - systemd services (daemon & watchdog)
#   - Binaries from /usr/local/bin
#   - Configuration directory (/etc/mindgate)
#   - Durable lock state (/var/lib/mindgate)
#   - The local MITM root CA (cert + key + system trust-store entries)
#
# There is no browser extension in v2, so there is nothing to remove per
# browser and no manual step at the end.

set -euo pipefail

if [[ ${EUID} -ne 0 ]]; then
  echo "✗ Error: Must be run with sudo: sudo ./uninstall.sh" >&2
  exit 1
fi

INSTALL_BIN_DIR="/usr/local/bin"
CONFIG_DIR="/etc/mindgate"
STATE_DIR="/var/lib/mindgate"

echo "=========================================================="
echo " MindGate Uninstaller"
echo "=========================================================="
echo

# 1. Stop and disable systemd services
echo "[1/4] Stopping and disabling systemd services..."
systemctl stop mindgated.service 2>/dev/null || true
systemctl stop mindgate-watchdog.service 2>/dev/null || true
systemctl disable mindgated.service 2>/dev/null || true
systemctl disable mindgate-watchdog.service 2>/dev/null || true
systemctl daemon-reload
systemctl reset-failed
echo "  ✓ Services stopped and disabled."

# 2. Remove systemd unit files
echo "[2/4] Removing systemd unit files..."
rm -f /etc/systemd/system/mindgated.service
rm -f /etc/systemd/system/mindgate-watchdog.service
systemctl daemon-reload
echo "  ✓ Unit files removed."

# 3. Remove binaries and scripts
echo "[3/4] Removing binaries and scripts..."
rm -f "${INSTALL_BIN_DIR}/mindgated"
rm -f "${INSTALL_BIN_DIR}/mindgate"
rm -f "${INSTALL_BIN_DIR}/mindgate-watchdog.sh"
echo "  ✓ Binaries and scripts removed."

# 4. Remove configuration and runtime state, plus the local MITM root CA
echo "[4/4] Removing configuration, state, and the local MITM root CA..."
rm -rf "${CONFIG_DIR}"
rm -rf "${STATE_DIR}"

# v2 launch blocker (SCOPE-V2 "Uninstall/cert cleanup"): the daemon installs
# its root CA into the system trust store, and uninstalling MUST revoke that
# trust — otherwise an unused-but-trusted MindGate CA is left on the machine.
rm -f /usr/local/share/ca-certificates/mindgate-root-ca.crt
rm -f /etc/pki/ca-trust/source/anchors/mindgate-root-ca.pem
if command -v update-ca-certificates >/dev/null 2>&1; then
  update-ca-certificates --fresh >/dev/null 2>&1 || true
fi
if command -v update-ca-trust >/dev/null 2>&1; then
  update-ca-trust extract >/dev/null 2>&1 || true
fi
echo "  ✓ Configuration, durable lock state, and root CA removed."
rm -f "${INSTALL_BIN_DIR}/mindgate-uninstall.sh"
echo "  ✓ Installed uninstaller removed."

# Final message
echo
echo "=========================================================="
echo " ✓ MindGate has been completely uninstalled."
echo "=========================================================="
echo
echo "Removed: daemon, watchdog, systemd services, binaries,"
echo "configuration, durable lock state, and the local root CA"
echo "(including its system trust-store entries)."
echo
echo "Nothing remains on your machine and no manual step is needed."