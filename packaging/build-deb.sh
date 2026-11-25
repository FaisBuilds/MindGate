#!/bin/bash
# Build mindgate_<version>_<arch>.deb into ./dist
# Usage: packaging/build-deb.sh          (needs cargo, dpkg-deb)
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

VERSION="$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')"
ARCH="$(dpkg --print-architecture)"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

cargo build --release --locked -p mindgate -p mindgate-daemon

install -D -m 0755 target/release/mg        "$STAGE/usr/bin/mg"
install -D -m 0755 target/release/mindgated "$STAGE/usr/sbin/mindgated"
install -D -m 0755 packaging/mindgate-watchdog.sh "$STAGE/usr/share/mindgate/mindgate-watchdog.sh"
for unit in mindgated.service mindgate-watchdog.service mindgate-repair.service mindgate-repair.path; do
    install -D -m 0644 "packaging/systemd/$unit" "$STAGE/usr/lib/systemd/system/$unit"
done
install -D -m 0644 packaging/debian/apt-hook "$STAGE/etc/apt/apt.conf.d/99mindgate"
install -D -m 0644 README.md   "$STAGE/usr/share/doc/mindgate/README.md"
install -D -m 0644 LICENSE     "$STAGE/usr/share/doc/mindgate/copyright"
install -D -m 0644 CHANGELOG.md "$STAGE/usr/share/doc/mindgate/changelog"

install -d "$STAGE/DEBIAN"
for script in preinst postinst prerm postrm; do
    install -m 0755 "packaging/debian/$script" "$STAGE/DEBIAN/$script"
done
echo "/etc/apt/apt.conf.d/99mindgate" > "$STAGE/DEBIAN/conffiles"
SIZE="$(du -sk "$STAGE" | cut -f1)"
cat > "$STAGE/DEBIAN/control" <<CONTROL
Package: mindgate
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${SIZE}
Depends: libc6, systemd, nftables, e2fsprogs
Recommends: chromium | google-chrome-stable | brave-browser
Maintainer: MindGate <noreply@users.noreply.github.com>
Homepage: https://github.com/FrenzyDev-git/MindGate
Description: Simple, stubborn, local website blocker with timed locks
 MindGate blocks websites, paths, subreddits and keywords for a fixed time.
 A root-owned service enforces the lock, a watchdog restarts it, and the lock
 survives reboots. No account, no telemetry, no TLS interception.
CONTROL

mkdir -p dist
dpkg-deb --root-owner-group --build "$STAGE" "dist/mindgate_${VERSION}_${ARCH}.deb"
echo "Built dist/mindgate_${VERSION}_${ARCH}.deb"
