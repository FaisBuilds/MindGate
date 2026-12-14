#!/bin/bash
# Build mindgate_<version>_<arch>.deb into ./dist
# Usage: packaging/build-deb.sh          (needs cargo, dpkg-deb)
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

VERSION="$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')"
ARCH="$(dpkg --print-architecture)"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

if [[ -z "${MINDGATE_EXTENSION_KEY:-}" ]]; then
    MINDGATE_EXTENSION_KEY="${XDG_CONFIG_HOME:-$HOME/.config}/mindgate/path-blocker.pem"
    if [[ ! -s "$MINDGATE_EXTENSION_KEY" ]]; then
        command -v openssl >/dev/null 2>&1 || {
            echo "Building MindGate needs openssl to create the path-blocker signing key." >&2
            exit 1
        }
        install -d -m 0700 "$(dirname "$MINDGATE_EXTENSION_KEY")"
        openssl genrsa -out "$MINDGATE_EXTENSION_KEY" 2048
        chmod 0600 "$MINDGATE_EXTENSION_KEY"
    fi
fi
[[ -r "$MINDGATE_EXTENSION_KEY" ]] || {
    echo "Cannot read the path-blocker signing key: $MINDGATE_EXTENSION_KEY" >&2
    exit 1
}
command -v python3 >/dev/null 2>&1 || {
    echo "Building MindGate needs python3 to package the path-blocker extension." >&2
    exit 1
}

cargo build --release --locked -p mindgate -p mindgate-daemon

install -D -m 0755 target/release/mg        "$STAGE/usr/bin/mg"
install -D -m 0755 target/release/mindgated "$STAGE/usr/sbin/mindgated"
install -D -m 0755 packaging/mindgate-watchdog.sh "$STAGE/usr/share/mindgate/mindgate-watchdog.sh"
install -d "$STAGE/usr/share/mindgate"
EXTENSION_INFO="$(python3 packaging/build-path-blocker.py \
    --source extension/path-blocker \
    --key "$MINDGATE_EXTENSION_KEY" \
    --output "$STAGE/usr/share/mindgate/path-blocker.crx")"
read -r EXTENSION_ID EXTENSION_VERSION <<< "$EXTENSION_INFO"
printf '%s\n' "$EXTENSION_ID" > "$STAGE/usr/share/mindgate/path-blocker.id"
chmod 0644 "$STAGE/usr/share/mindgate/path-blocker.id"
for dir in \
    opt/google/chrome/extensions \
    usr/share/google-chrome/extensions \
    etc/chromium/extensions \
    usr/share/chromium/extensions \
    opt/brave.com/brave/extensions \
    usr/share/brave/extensions \
    opt/microsoft/msedge/extensions \
    usr/share/microsoft-edge/extensions; do
    install -d -m 0755 "$STAGE/$dir"
    printf '{\n  "external_crx": "/usr/share/mindgate/path-blocker.crx",\n  "external_version": "%s"\n}\n' \
        "$EXTENSION_VERSION" > "$STAGE/$dir/$EXTENSION_ID.json"
    chmod 0644 "$STAGE/$dir/$EXTENSION_ID.json"
done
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
find "$STAGE" -type d -exec chmod 0755 {} +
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
Homepage: https://github.com/FaisBuilds/MindGate
Description: Simple, stubborn, local website blocker with timed locks
 MindGate blocks websites, paths, subreddits and keywords for a fixed time.
 A root-owned service enforces the lock, a watchdog restarts it, and the lock
 survives reboots. No account, no telemetry, no TLS interception.
CONTROL

mkdir -p dist
dpkg-deb --root-owner-group --build "$STAGE" "dist/mindgate_${VERSION}_${ARCH}.deb"
echo "Built dist/mindgate_${VERSION}_${ARCH}.deb"
