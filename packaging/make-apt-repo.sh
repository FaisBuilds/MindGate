#!/bin/bash
# Build a signed apt repository from dist/*.deb into ./apt-repo (for GitHub Pages).
#
#   GPG_KEY_ID=<key id>  packaging/make-apt-repo.sh    # signed (CI)
#   packaging/make-apt-repo.sh                         # unsigned (local test)
#
# Layout:  apt-repo/pool/main/*.deb
#          apt-repo/dists/stable/{Release,InRelease,Release.gpg}
#          apt-repo/dists/stable/main/binary-<arch>/Packages(.gz)
#          apt-repo/mindgate.gpg   (public key, binary format)
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

REPO=apt-repo
rm -rf "$REPO"
mkdir -p "$REPO/pool/main"
cp dist/*.deb "$REPO/pool/main/"

for arch in amd64 arm64; do
    dir="$REPO/dists/stable/main/binary-$arch"
    mkdir -p "$dir"
    (cd "$REPO" && dpkg-scanpackages --arch "$arch" pool/main /dev/null > "dists/stable/main/binary-$arch/Packages")
    gzip -9kf "$dir/Packages"
done

apt-ftparchive \
    -o APT::FTPArchive::Release::Origin=MindGate \
    -o APT::FTPArchive::Release::Label=MindGate \
    -o APT::FTPArchive::Release::Suite=stable \
    -o APT::FTPArchive::Release::Codename=stable \
    -o APT::FTPArchive::Release::Architectures="amd64 arm64" \
    -o APT::FTPArchive::Release::Components=main \
    release "$REPO/dists/stable" > "$REPO/Release.tmp"
mv "$REPO/Release.tmp" "$REPO/dists/stable/Release"

if [[ -n "${GPG_KEY_ID:-}" ]]; then
    gpg --batch --yes --default-key "$GPG_KEY_ID" -abs -o "$REPO/dists/stable/Release.gpg" "$REPO/dists/stable/Release"
    gpg --batch --yes --default-key "$GPG_KEY_ID" --clearsign -o "$REPO/dists/stable/InRelease" "$REPO/dists/stable/Release"
    gpg --batch --yes --export "$GPG_KEY_ID" > "$REPO/mindgate.gpg"
    echo "Signed repository written to $REPO"
else
    echo "WARNING: GPG_KEY_ID not set; repository is UNSIGNED (fine for local testing only)." >&2
fi
cp packaging/web-install.sh "$REPO/install.sh"
