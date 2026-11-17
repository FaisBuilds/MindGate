#!/bin/bash
#
# MindGate MVP1 Installer
#
# Steps:
#   1. Makes sure a Rust toolchain and a C linker exist (installs them if not).
#   2. Builds release binaries (`mindgated` daemon & `mindgate` CLI).
#   3. Installs binaries to /usr/local/bin (root-owned).
#   4. Creates /etc/mindgate and owner.env for non-root IPC authorization.
#   5. Installs Native Messaging Hosts globally across all Chromium browsers.
#   6. Configures systemd services for both Daemon and Watchdog.
#
# Distro posture: best-effort across any systemd-based Linux distro, not
# Debian/Mint-specific. Anything distro-specific (package manager calls)
# is wrapped so an unrecognized distro degrades to "skip and warn" rather
# than aborting the whole install — same "fail gracefully, not
# catastrophically" posture as the daemon itself (see self_watch.rs).
#
# Opera note: deliberately NOT given its own native-messaging directory
# here. Opera has a documented history of resolving native-messaging
# manifests via Chrome's own path rather than a directory of its own on
# Linux, so it's likely already covered by the chrome/chromium entries
# below. Untested on real Opera though — see SCOPE.md, which already
# marks Opera as "expected to work, not yet hands-on verified." Revisit
# only if a real Opera user reports it not connecting.

set -euo pipefail

if [[ ${EUID} -ne 0 ]]; then
  echo "Error: Must be run with sudo: sudo ./install.sh" >&2
  exit 1
fi

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL_BIN_DIR="/usr/local/bin"
CONFIG_DIR="/etc/mindgate"
STATE_DIR="/var/lib/mindgate"

REAL_USER="${SUDO_USER:-$(logname 2>/dev/null || echo root)}"
REAL_HOME="$(getent passwd "${REAL_USER}" | cut -d: -f6)"

# PERMANENT Extension ID (locked via manifest.json "key")
EXTENSION_ID="gpdnmbmmmlgopipgnddldnihapebjkfn"

# ------------------------------------------------------------------
# [1/6] Build prerequisites: Rust toolchain + C linker
# ------------------------------------------------------------------
#
# Checked/installed for REAL_USER, not root — see [2/6] below for why
# the build itself also runs as REAL_USER rather than root. This
# project's Cargo.lock also needs a genuinely current stable Rust
# (confirmed: an older distro-packaged rustc fails with "feature
# edition2024 is required"), so an apt/dnf/pacman Rust package is not
# a safe fallback here — rustup is the one that actually works.

echo "[1/6] Checking build prerequisites..."

if ! sudo -u "${REAL_USER}" bash -lc 'command -v cargo' >/dev/null 2>&1; then
  echo "  -> Rust toolchain not found for ${REAL_USER}. Installing via rustup..."
  sudo -u "${REAL_USER}" bash -c \
    "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain stable"
  echo "  ✓ Rust installed for ${REAL_USER}."
else
  echo "  ✓ Rust toolchain already present for ${REAL_USER} ($(sudo -u "${REAL_USER}" bash -lc 'cargo --version'))."
fi

if ! command -v cc >/dev/null 2>&1 && ! command -v gcc >/dev/null 2>&1 && ! command -v clang >/dev/null 2>&1; then
  echo "  -> No C linker found. Attempting to install one for your distro..."
  if command -v apt-get >/dev/null 2>&1; then
    apt-get update -qq && apt-get install -y -qq build-essential
  elif command -v dnf >/dev/null 2>&1; then
    dnf install -y -q gcc make
  elif command -v pacman >/dev/null 2>&1; then
    pacman -Sy --noconfirm --needed base-devel
  elif command -v zypper >/dev/null 2>&1; then
    zypper --non-interactive install -t pattern devel_basis
  else
    echo "  ! Could not detect a supported package manager (apt/dnf/pacman/zypper)." >&2
    echo "    Please install a C compiler (gcc or clang) manually, then re-run this script." >&2
    exit 1
  fi
  echo "  ✓ C toolchain installed."
else
  echo "  ✓ C linker already present."
fi
# C linker is a system-wide package, so this part is fine to install as
# root regardless of who ends up running cargo.

if ! command -v nft >/dev/null 2>&1; then
  echo "  -> nftables is required for system-wide DNS enforcement."
  if command -v apt-get >/dev/null 2>&1; then
    apt-get update -qq && apt-get install -y -qq nftables
  elif command -v dnf >/dev/null 2>&1; then
    dnf install -y -q nftables
  elif command -v pacman >/dev/null 2>&1; then
    pacman -Sy --noconfirm --needed nftables
  elif command -v zypper >/dev/null 2>&1; then
    zypper --non-interactive install nftables
  else
    echo "  ✗ nftables is required. Install it, then re-run this installer." >&2
    exit 1
  fi
  echo "  ✓ nftables installed."
else
  echo "  ✓ nftables is available."
fi

# ------------------------------------------------------------------
# [1.5/6] Runtime dependency check: systemd-logind reachability
# ------------------------------------------------------------------
#
# The system-lock-resume adapter talks to systemd-logind over the
# system D-Bus at runtime to detect lock/suspend and protect against
# the false-kill-on-lock bug. It fails safe to "unlocked" if logind
# is unreachable — correct daemon behavior, but a silent surprise if
# discovered mid-lock days later instead of here, up front.

echo "[1.5/6] Checking systemd-logind reachability..."
if command -v loginctl >/dev/null 2>&1 && loginctl list-sessions >/dev/null 2>&1; then
  echo "  ✓ systemd-logind is reachable."
else
  echo "  ! Could not reach systemd-logind (loginctl unavailable or errored)." >&2
  echo "    MindGate will still install and run, but lock/suspend detection" >&2
  echo "    will not work — the daemon may close your browser if you lock" >&2
  echo "    the screen for longer than the heartbeat timeout." >&2
  echo "    This is expected on non-systemd or unusual minimal setups." >&2
fi

# ------------------------------------------------------------------
# [2/6] Build release binaries
# ------------------------------------------------------------------
#
# Built as REAL_USER, deliberately NOT as root — even though this whole
# script runs under sudo. If you'd already built manually as yourself
# before running this script, building again as root here would use a
# completely separate, cache-cold toolchain and could leave target/
# with mixed ownership. Building as REAL_USER reuses whatever you
# already have and keeps target/ consistently owned by you.

echo "[2/6] Building release binaries (as ${REAL_USER})..."
# Only fix target/'s ownership (in case an earlier attempt built it as
# root) — not the whole repo, so this can't touch .git or anything
# else you care about the ownership of.
if [[ -d "${REPO_ROOT}/target" ]]; then
  chown -R "${REAL_USER}" "${REPO_ROOT}/target" 2>/dev/null || true
fi
sudo -u "${REAL_USER}" bash -lc "cd '${REPO_ROOT}' && cargo build --release"
echo "  ✓ Build complete."

# ------------------------------------------------------------------
# [3/6] Install binaries
# ------------------------------------------------------------------

echo "[3/6] Installing binaries to ${INSTALL_BIN_DIR}..."
install -o root -g root -m 755 "${REPO_ROOT}/target/release/mindgated" "${INSTALL_BIN_DIR}/mindgated"
install -o root -g root -m 755 "${REPO_ROOT}/target/release/mindgate"  "${INSTALL_BIN_DIR}/mindgate"
install -d -o root -g root -m 755 /usr/local/share/mindgate/extension
cp -a "${REPO_ROOT}/extension/." /usr/local/share/mindgate/extension/
chown -R root:root /usr/local/share/mindgate/extension
echo "  ✓ Binaries installed."

# ------------------------------------------------------------------
# [4/6] Configuration directory
# ------------------------------------------------------------------

echo "[4/6] Setting up configuration directory (${CONFIG_DIR})..."
mkdir -p "${CONFIG_DIR}"
chown root:root "${CONFIG_DIR}"
chmod 700 "${CONFIG_DIR}"
install -d -o root -g root -m 755 "${STATE_DIR}"

LEGACY_V2_DIR="${REAL_HOME}/.local/share/mindgate"
for state_file in blocklist.json v2-lock.json; do
  if [[ -f "${LEGACY_V2_DIR}/${state_file}" && ! -L "${LEGACY_V2_DIR}/${state_file}" \
    && ! -e "${STATE_DIR}/${state_file}" ]]; then
    install -o root -g root -m 644 "${LEGACY_V2_DIR}/${state_file}" \
      "${STATE_DIR}/${state_file}"
    echo "  -> Preserved existing v2 ${state_file} in ${STATE_DIR}"
  fi
done

REAL_UID="$(id -u "${REAL_USER}")"
echo "MINDGATE_OWNER_UID=${REAL_UID}" > "${CONFIG_DIR}/owner.env"
chmod 644 "${CONFIG_DIR}/owner.env"
echo "  ✓ Configuration directory ready."

# ------------------------------------------------------------------
# [5/6] Native Messaging bridge & manifests
# ------------------------------------------------------------------

echo "[5/6] Generating Native Messaging Bridge & Manifests..."
BRIDGE_SCRIPT="${INSTALL_BIN_DIR}/mindgate-bridge.sh"
cat > "${BRIDGE_SCRIPT}" <<BRIDGE_EOF
#!/bin/bash
# Generated by MindGate install.sh — do not hand-edit.
exec 2>>/var/log/mindgate-bridge-error.log
exec "${INSTALL_BIN_DIR}/mindgate" nativebridge
BRIDGE_EOF
chmod 755 "${BRIDGE_SCRIPT}"
chown root:root "${BRIDGE_SCRIPT}"

NMH_MANIFEST_NAME="com.mindgate.protector.json"

# GLOBAL directories (Most reliable, applies to all users/profiles of the
# browser). NOTE: uninstall.sh's cleanup step must always mirror this
# exact list — they drifted out of sync once already (uninstall.sh was
# looking in per-user ~/.config/ paths that install.sh never wrote to,
# silently leaving every manifest behind on every uninstall). Keep both
# lists identical if this ever changes.
declare -a GLOBAL_NMH_DIRS=(
  "/etc/opt/chrome/native-messaging-hosts"
  "/etc/chromium/native-messaging-hosts"
  "/etc/opt/brave/native-messaging-hosts"
  "/etc/vivaldi/native-messaging-hosts"
  "/etc/opt/microsoft-edge/native-messaging-hosts"
)

installed_any_nmh=false
for dir in "${GLOBAL_NMH_DIRS[@]}"; do
  parent="$(dirname "${dir}")"
  # Create directory if parent exists (e.g., /etc/opt or /etc)
  if [[ -d "${parent}" ]] || [[ "${parent}" == "/etc/opt" ]] || [[ "${parent}" == "/etc" ]]; then
    mkdir -p "${dir}"
    cat > "${dir}/${NMH_MANIFEST_NAME}" <<MANIFEST_EOF
{
  "name": "com.mindgate.protector",
  "description": "MindGate Native Messaging Bridge",
  "path": "${BRIDGE_SCRIPT}",
  "type": "stdio",
  "allowed_origins": [
    "chrome-extension://${EXTENSION_ID}/"
  ]
}
MANIFEST_EOF
    chmod 644 "${dir}/${NMH_MANIFEST_NAME}"
    echo "  -> Installed global manifest in ${dir}"
    installed_any_nmh=true
  fi
done

if [[ "${installed_any_nmh}" == false ]]; then
  echo "  ! No supported Chromium browser directories found yet." >&2
  echo "    This is fine if you haven't installed a browser yet — just" >&2
  echo "    re-run this script after installing one." >&2
fi

# ------------------------------------------------------------------
# [6/6] systemd services
# ------------------------------------------------------------------

echo "[6/6] Registering and starting systemd services..."
install -m 644 "${REPO_ROOT}/installer/systemd/mindgated.service" \
  /etc/systemd/system/mindgated.service
install -m 644 "${REPO_ROOT}/installer/systemd/mindgate-watchdog.service" \
  /etc/systemd/system/mindgate-watchdog.service
install -m 755 "${REPO_ROOT}/installer/mindgate-watchdog.sh" \
  "${INSTALL_BIN_DIR}/mindgate-watchdog.sh"
install -m 755 "${REPO_ROOT}/installer/uninstall.sh" \
  "${INSTALL_BIN_DIR}/mindgate-uninstall.sh"

systemctl daemon-reload
systemctl enable mindgated.service mindgate-watchdog.service
systemctl restart mindgated.service
systemctl restart mindgate-watchdog.service

# ------------------------------------------------------------------
# Done — clear, ordered, no-fluff instructions for what's left
# ------------------------------------------------------------------

echo
echo "=========================================================="
echo " MindGate is installed and running."
echo "=========================================================="
echo
echo "The daemon and watchdog are enabled and will start on every boot."
echo "One manual step remains — Chrome doesn't let an installer load"
echo "an extension for you, so you'll need to do this once yourself:"
echo
echo "  1. Open chrome://extensions in your browser."
echo "  2. Turn on 'Developer mode' (top-right toggle)."
echo "  3. Click 'Load unpacked' and select this folder:"
echo "       ${REPO_ROOT}/extension"
echo "  4. Find the MindGate card and turn on 'Allow in incognito' —"
echo "     without this, incognito windows won't be protected."
echo "  5. Repeat steps 1-4 in any other Chromium browser profile"
echo "     you also want MindGate to protect (each browser and each"
echo "     profile needs its own copy loaded)."
echo
echo "To check everything is connected correctly, run:"
echo "  mindgate doctor"
echo

# Best-effort: land the user directly on chrome://extensions instead of
# making them navigate there themselves. Can't be forced further than
# this — Chrome deliberately blocks any installer from flipping
# Developer Mode or clicking Load Unpacked on the user's behalf, for
# security reasons outside this script's control. If this fails, the
# instructions printed above are sufficient.
if command -v xdg-open >/dev/null 2>&1; then
  sudo -u "${REAL_USER}" xdg-open "chrome://extensions" >/dev/null 2>&1 || true
else
  echo "Note: xdg-open not found — please open chrome://extensions manually."
fi