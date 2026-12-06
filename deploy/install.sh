#!/bin/bash
set -euo pipefail

PREFIX="${PREFIX:-/usr/local}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$ROOT/target/release"

for exe in fptserver fpt-agent fpt-fsm fpt-manager; do
    if [ ! -x "$BIN/$exe" ]; then
        echo "missing $BIN/$exe; run cargo +1.89.0 build --release --features nfs,smb --bins" >&2
        exit 1
    fi
done

if ! id fpt >/dev/null 2>&1; then
    useradd --system --home-dir /var/lib/fpt --shell /usr/sbin/nologin fpt
fi

install -d -o fpt -g fpt -m 0750 /var/lib/fpt /var/log/fpt
install -d -m 0750 /srv/fpt /etc/fpt /etc/fpt/tls

for exe in fptserver fpt-agent fpt-fsm fpt-manager; do
    install -m 0755 "$BIN/$exe" "$PREFIX/bin/$exe"
done

install -m 0644 "$ROOT/deploy/systemd/"*.service /etc/systemd/system/
if [ -d "$ROOT/web/manager/dist" ]; then
    install -d -o root -g fpt -m 0755 "$PREFIX/share/fpt/manager"
    cp -a "$ROOT/web/manager/dist/." "$PREFIX/share/fpt/manager/"
    chown -R root:fpt "$PREFIX/share/fpt/manager"
else
    echo "warning: web/manager/dist not found; ProtectManager UI will not be installed" >&2
fi
for cfg in "$ROOT/deploy/systemd/config/"*.json; do
    target="/etc/fpt/$(basename "$cfg")"
    if [ -e "$target" ]; then
        echo "keeping existing $target"
    else
        install -m 0640 "$cfg" "$target"
    fi
done
if [ ! -e /etc/fpt/fsm.env.example ]; then
    install -m 0640 "$ROOT/deploy/systemd/config/fsm.env.example" /etc/fpt/fsm.env.example
fi
if [ ! -e /etc/fpt/manager.env.example ]; then
    install -m 0640 "$ROOT/deploy/systemd/config/manager.env.example" /etc/fpt/manager.env.example
fi
chown -R root:fpt /etc/fpt

systemctl daemon-reload
echo "installed. edit /etc/fpt/*.json, generate certs, then:"
echo "  systemctl enable --now fpt-fsm fptserver fpt-manager fpt-agent"
