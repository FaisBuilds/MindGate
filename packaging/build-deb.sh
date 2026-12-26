#!/usr/bin/env bash
# Build dist/gauntlet_<version>_<arch>.deb and dist/SHA256SUMS.
# Usage: packaging/build-deb.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

VERSION="$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')"
ARCH="$(dpkg --print-architecture)"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

cargo build --release --locked

# Guard: release packages must never include the VM-only dev-escape feature.
if ./target/release/gauntlet --help | grep -q 'dev-escape'; then
    echo "ERROR: refusing to package binary with dev-escape enabled." >&2
    exit 1
fi

install -D -m 0755 target/release/gauntlet "$STAGE/usr/bin/gauntlet"
for unit in gauntlet-enforce.service gauntlet-enforce.timer gauntlet-dnsmasq.service; do
    install -D -m 0644 "packaging/systemd/$unit" "$STAGE/usr/lib/systemd/system/$unit"
done
install -D -m 0644 README.md "$STAGE/usr/share/doc/gauntlet/README.md"
install -D -m 0644 LICENSE "$STAGE/usr/share/doc/gauntlet/copyright"
install -D -m 0644 CHANGELOG.md "$STAGE/usr/share/doc/gauntlet/changelog"

install -d "$STAGE/DEBIAN"
for script in preinst postinst prerm postrm; do
    install -m 0755 "packaging/debian/$script" "$STAGE/DEBIAN/$script"
done

find "$STAGE" -type d -exec chmod 0755 {} +
SIZE="$(du -sk "$STAGE" | cut -f1)"
cat > "$STAGE/DEBIAN/control" <<CONTROL
Package: gauntlet
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${SIZE}
Depends: libc6, systemd, nftables, dnsmasq-base
Maintainer: Gauntlet <noreply@users.noreply.github.com>
Homepage: https://github.com/FaisBuilds/Gauntlet
Description: Schedule-based self-control website blocker for Ubuntu desktops
 Gauntlet blocks distracting domains and all their subdomains at the DNS layer,
 disables DNS-over-HTTPS and DNS-over-TLS, and replaces sudo with a minimal
 whitelist during scheduled windows. Everything unlocks automatically when the
 window ends. No account, no telemetry, no network calls.
CONTROL

mkdir -p dist
DEB_NAME="gauntlet_${VERSION}_${ARCH}.deb"
dpkg-deb --root-owner-group --build "$STAGE" "dist/${DEB_NAME}"
(
    cd dist
    sha256sum "${DEB_NAME}" > SHA256SUMS
)
echo "Built dist/${DEB_NAME} and dist/SHA256SUMS"
