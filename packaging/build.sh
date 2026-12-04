#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

VERSION="${FPT_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}"
ARCH="${FPT_ARCH:-$(uname -m)}"
case "$ARCH" in
    x86_64|amd64) DEB_ARCH=amd64; RPM_ARCH=x86_64; TAR_ARCH=amd64 ;;
    aarch64|arm64) DEB_ARCH=arm64; RPM_ARCH=aarch64; TAR_ARCH=arm64 ;;
    *) DEB_ARCH="$ARCH"; RPM_ARCH="$ARCH"; TAR_ARCH="$ARCH" ;;
esac
DIST="${FPT_DIST_DIR:-$ROOT/dist}"
if [ "${FPT_SKIP_BUILD:-0}" != "1" ]; then
    cargo +1.89.0 build --release --features nfs,smb --bins
fi

STAGE="$DIST/fpt-$VERSION-linux-$TAR_ARCH"
rm -rf "$STAGE"
mkdir -p "$STAGE/bin" "$STAGE/systemd" "$STAGE/config" "$STAGE/certs" "$STAGE/doc"

BINARIES="fptcli fptserver fpt-agent fpt-fsm fpt-manager fsscan fsbackup fsdiff metainspect vdbench"
for bin in $BINARIES; do
    if [ -x "target/release/$bin" ]; then
        install -m 0755 "target/release/$bin" "$STAGE/bin/$bin"
        if command -v strip >/dev/null 2>&1; then
            strip --strip-debug "$STAGE/bin/$bin" 2>/dev/null || true
        fi
    fi
done

install -m 0644 deploy/systemd/*.service "$STAGE/systemd/"
install -m 0640 deploy/systemd/config/*.json "$STAGE/config/"
install -m 0640 deploy/systemd/config/fsm.env.example "$STAGE/config/"
install -m 0755 deploy/certs/*.sh "$STAGE/certs/"
install -m 0755 deploy/install.sh "$STAGE/install.sh"
install -m 0644 deploy/README.md "$STAGE/README.md"

TARBALL="$DIST/fpt-$VERSION-linux-$TAR_ARCH.tar.gz"
tar -C "$DIST" -czf "$TARBALL" "fpt-$VERSION-linux-$TAR_ARCH"

cat > "$DIST/SHA256SUMS" <<SUMS
SUMS
sha256sum "$TARBALL" >> "$DIST/SHA256SUMS"

if command -v nfpm >/dev/null 2>&1; then
    sed -e "s/__VERSION__/$VERSION/g" -e "s/__ARCH__/$DEB_ARCH/g" \
        packaging/nfpm.yaml.in > "$DIST/nfpm-deb.yaml"
    sed -e "s/__VERSION__/$VERSION/g" -e "s/__ARCH__/$RPM_ARCH/g" \
        packaging/nfpm.yaml.in > "$DIST/nfpm-rpm.yaml"
    nfpm package -f "$DIST/nfpm-deb.yaml" -p deb -t "$DIST/" >/dev/null
    nfpm package -f "$DIST/nfpm-rpm.yaml" -p rpm -t "$DIST/" >/dev/null
    sha256sum "$DIST"/*.deb "$DIST"/*.rpm >> "$DIST/SHA256SUMS" 2>/dev/null || true
fi

if [ -n "${FPT_GPG_KEY:-}" ]; then
    for artifact in "$TARBALL" "$DIST"/*.deb "$DIST"/*.rpm "$DIST/SHA256SUMS"; do
        [ -e "$artifact" ] || continue
        gpg --batch --yes --local-user "$FPT_GPG_KEY" \
            --armor --detach-sign "$artifact"
    done
fi

echo "Release artifacts:"
ls -l "$DIST"
cat "$DIST/SHA256SUMS"
