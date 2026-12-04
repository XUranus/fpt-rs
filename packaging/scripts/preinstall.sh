#!/bin/sh
set -e
if ! getent group fpt >/dev/null 2>&1; then
    groupadd --system fpt || true
fi
if ! getent passwd fpt >/dev/null 2>&1; then
    useradd --system --gid fpt --home-dir /var/lib/fpt \
        --shell /usr/sbin/nologin fpt || true
fi
install -d -o fpt -g fpt -m 0750 /var/lib/fpt /var/log/fpt
install -d -m 0750 /srv/fpt /etc/fpt /etc/fpt/tls
