#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST="${FPT_DIST_DIR:-$ROOT/dist}"
REPO="${FPT_REPO_DIR:-$ROOT/repo}"
GPG_KEY="${FPT_GPG_KEY:-}"

mkdir -p "$REPO/apt/pool/main" "$REPO/apt/dists/stable/main/binary-amd64"
mkdir -p "$REPO/rpm"

if compgen -G "$DIST/*.deb" >/dev/null; then
    cp "$DIST"/*.deb "$REPO/apt/pool/main/"
    (cd "$REPO/apt" && apt-ftparchive packages pool/main > dists/stable/main/binary-amd64/Packages)
    gzip -kf "$REPO/apt/dists/stable/main/binary-amd64/Packages"
    (cd "$REPO/apt" && apt-ftparchive release dists/stable > dists/stable/Release)
    if [ -n "$GPG_KEY" ]; then
        gpg --batch --yes --local-user "$GPG_KEY" --clearsign \
            -o "$REPO/apt/dists/stable/InRelease" "$REPO/apt/dists/stable/Release"
        gpg --batch --yes --local-user "$GPG_KEY" --armor --detach-sign \
            -o "$REPO/apt/dists/stable/Release.gpg" "$REPO/apt/dists/stable/Release"
    fi
fi

if compgen -G "$DIST/*.rpm" >/dev/null; then
    cp "$DIST"/*.rpm "$REPO/rpm/"
    createrepo_c "$REPO/rpm"
    if [ -n "$GPG_KEY" ]; then
        gpg --batch --yes --local-user "$GPG_KEY" --armor --detach-sign \
            "$REPO/rpm/repodata/repomd.xml"
    fi
fi

echo "Repository updated under $REPO"
echo "APT: deb [signed-by=/usr/share/keyrings/fpt.gpg] https://example.invalid/fpt/apt stable main"
echo "RPM: baseurl=https://example.invalid/fpt/rpm"
