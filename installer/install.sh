#!/bin/bash
#
# MindGate Installer (v2)
#
# Steps:
#   1. Makes sure a Rust toolchain and a C linker exist (installs them if not).
#   2. Builds release binaries (`mindgated` daemon & `mindgate` CLI).
#   3. Installs the `mindgate` CLI itself to /usr/local/bin.
#   4. Delegates everything else to the native Rust installer:
#      `mindgate install --repo <checkout>` — binaries, /etc/mindgate +
#      owner.env, systemd units, and service activation.
#
# The v2 daemon generates and installs the local MITM root CA at first run
# (`ca::ensure_ca()`). There is no browser extension, so no native-messaging
# registration and none of the per-browser setup MVP1 needed.
#
# Distro posture: best-effort across any systemd-based Linux distro, not
# Debian/Mint-specific. Anything distro-specific (package manager calls)
# is wrapped so an unrecognized distro degrades to "skip and warn" rather
# than aborting the whole install — same "fail gracefully, not
# catastrophically" posture as the daemon itself (see self_watch.rs).

set -euo pipefail

if [[ ${EUID} -ne 0 ]]; then
  echo "Error: Must be run with sudo: sudo ./install.sh" >&2
  exit 1
fi

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL_BIN_DIR="/usr/local/bin"
CONFIG_DIR="/etc/mindgate"

REAL_USER="$(logname 2>/dev/null || echo "${SUDO_USER:-root}")"
REAL_HOME="$(getent passwd "${REAL_USER}" | cut -d: -f6)"

# ------------------------------------------------------------------
# [1/5] Build prerequisites: Rust toolchain + C linker
# ------------------------------------------------------------------
#
# Checked/installed for REAL_USER, not root — see [2/5] below for why
# the build itself also runs as REAL_USER rather than root. This
# project's Cargo.lock also needs a genuinely current stable Rust
# (confirmed: an older distro-packaged rustc fails with "feature
# edition2024 is required"), so an apt/dnf/pacman Rust package is not
# a safe fallback here — rustup is the one that actually works.

echo "[1/5] Checking build prerequisites..."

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

# ------------------------------------------------------------------
# [1.5/5] Runtime dependency check: systemd-logind reachability
# ------------------------------------------------------------------
#
# The system-lock-resume adapter talks to systemd-logind over the
# system D-Bus at runtime to detect lock/suspend and protect against
# the false-kill-on-lock bug. It fails safe to "unlocked" if logind
# is unreachable — correct daemon behavior, but a silent surprise if
# discovered mid-lock days later instead of here, up front.

echo "[1.5/5] Checking systemd-logind reachability..."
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
# [2/5] Build release binaries
# ------------------------------------------------------------------
#
# Built as REAL_USER, deliberately NOT as root — even though this whole
# script runs under sudo. If you'd already built manually as yourself
# before running this script, building again as root here would use a
# completely separate, cache-cold toolchain and could leave target/
# with mixed ownership. Building as REAL_USER reuses whatever you
# already have and keeps target/ consistently owned by you.

echo "[2/5] Building release binaries (as ${REAL_USER})..."
# Only fix target/'s ownership (in case an earlier attempt built it as
# root) — not the whole repo, so this can't touch .git or anything
# else you care about the ownership of.
if [[ -d "${REPO_ROOT}/target" ]]; then
  chown -R "${REAL_USER}" "${REPO_ROOT}/target" 2>/dev/null || true
fi
sudo -u "${REAL_USER}" bash -lc "cd '${REPO_ROOT}' && cargo build --release"
echo "  ✓ Build complete."

# ------------------------------------------------------------------
# [3/5] Install the CLI, then delegate the rest to the native installer
# ------------------------------------------------------------------

echo "[3/5] Installing the mindgate CLI to ${INSTALL_BIN_DIR}..."
install -o root -g root -m 755 "${REPO_ROOT}/target/release/mindgate" "${INSTALL_BIN_DIR}/mindgate"
echo "  ✓ CLI installed."

# Everything below — the daemon binary, /etc/mindgate + owner.env, systemd
# units, enable/start — is now the Rust installer's job (cli/src/installer.rs).
# A single source of truth beats a bash/Rust copy of the same steps.
echo "[4/5] Running the native installer..."
"${INSTALL_BIN_DIR}/mindgate" install --repo "${REPO_ROOT}"

# ------------------------------------------------------------------
# Done — clear, ordered, no-fluff instructions
# ------------------------------------------------------------------

echo
echo "=========================================================="
echo " MindGate is installed and running."
echo "=========================================================="
echo
echo "On its first start, the daemon generates MindGate's local root CA"
echo "and installs it into the system trust store (see PRIVACY.md)."
echo
echo "Commands:"
echo "  mindgate lock 25min      # or: forever, 90m, 2h, 3d"
echo "  mindgate status"
echo "  mindgate unlock"
echo
echo "To check everything is healthy, run:"
echo "  mindgate doctor"
echo

