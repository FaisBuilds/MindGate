#!/bin/sh
# Gauntlet one-command installer for Ubuntu Desktop (v1).
#
# Read before running:
#   curl -fsSL https://raw.githubusercontent.com/FaisBuilds/Gauntlet/main/packaging/web-install.sh
# Install:
#   curl -fsSL https://raw.githubusercontent.com/FaisBuilds/Gauntlet/main/packaging/web-install.sh | sh
#
# What this script does:
#   1. Detects CPU architecture and downloads the .deb + SHA256SUMS from GitHub Releases.
#   2. Verifies the SHA-256 checksum of the downloaded .deb.
#   3. Asks for sudo and installs the package via `apt-get install`.
set -eu

REPO="${GAUNTLET_REPO:-FaisBuilds/Gauntlet}"
ARCH="$(dpkg --print-architecture)"
TMPDIR="$(mktemp -d)"
trap 'rm -rf "$TMPDIR"' EXIT

if [ "$(uname -s)" != "Linux" ] || ! command -v apt-get >/dev/null 2>&1; then
    echo "Gauntlet v1 supports Ubuntu Desktop with apt and systemd." >&2
    exit 1
fi

if [ -n "${GAUNTLET_RELEASE_URL:-}" ]; then
    BASE_URL="${GAUNTLET_RELEASE_URL%/}"
else
    BASE_URL="https://github.com/${REPO}/releases/latest/download"
fi

echo "Downloading SHA256SUMS..."
curl -fsSL "${BASE_URL}/SHA256SUMS" -o "${TMPDIR}/SHA256SUMS"

DEB_NAME="$(awk -v arch="_${ARCH}.deb" '$2 ~ arch"$" {print $2; exit}' "${TMPDIR}/SHA256SUMS")"
if [ -z "$DEB_NAME" ]; then
    echo "No .deb package found for architecture '${ARCH}' in SHA256SUMS." >&2
    exit 1
fi

echo "Downloading ${DEB_NAME}..."
curl -fsSL "${BASE_URL}/${DEB_NAME}" -o "${TMPDIR}/${DEB_NAME}"

echo "Verifying SHA-256 checksum..."
EXPECTED="$(awk -v f="$DEB_NAME" '$2 == f {print $1; exit}' "${TMPDIR}/SHA256SUMS")"
ACTUAL="$(sha256sum "${TMPDIR}/${DEB_NAME}" | awk '{print $1}')"
if [ -z "$EXPECTED" ] || [ "$EXPECTED" != "$ACTUAL" ]; then
    echo "Checksum verification FAILED for ${DEB_NAME}." >&2
    echo "  expected: ${EXPECTED}" >&2
    echo "  actual:   ${ACTUAL}" >&2
    exit 1
fi
echo "Checksum OK."

if [ "$(id -u)" -eq 0 ]; then
    echo "Installing ${DEB_NAME}..."
    apt-get update -qq
    apt-get install -y "${TMPDIR}/${DEB_NAME}"
else
    echo "Installing ${DEB_NAME} (requires sudo)..."
    sudo apt-get update -qq
    sudo apt-get install -y "${TMPDIR}/${DEB_NAME}"
fi

echo
echo "Gauntlet is installed. Next:"
echo "  sudo gauntlet init    # runs pre-flight checks and a 5-minute trial window"
