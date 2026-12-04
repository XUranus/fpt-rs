#!/bin/bash
set -euo pipefail

# NBD is provided by the host kernel. Load it if possible and create the first
# device node when the container has no udev.
modprobe nbd max_part=8 2>/dev/null || true
if [ ! -e /dev/nbd0 ]; then
    mknod /dev/nbd0 b 43 0 2>/dev/null || true
fi

mkdir -p /run/samba /var/lib/samba/private /var/lib/samba/usershares /srv/fpt

if [ ! -f /etc/samba/smb.conf ]; then
    cat >/etc/samba/smb.conf <<'SMB'
[global]
   workgroup = WORKGROUP
   server role = standalone server
   map to guest = Bad User
   include = registry
   log file = /var/log/samba/log.%m
   max log size = 1000
SMB
fi

if [ -z "${FPT_SMB_PASSWORD:-}" ]; then
    FPT_SMB_PASSWORD="$(head -c 24 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 16)"
    export FPT_SMB_PASSWORD
fi

if [ -n "${FPT_SMB_USER:-}" ]; then
    if ! id "$FPT_SMB_USER" >/dev/null 2>&1; then
        useradd -M -s /usr/bin/nologin "$FPT_SMB_USER"
    fi
    printf '%s\n%s\n' "$FPT_SMB_PASSWORD" "$FPT_SMB_PASSWORD" \
        | smbpasswd -s -a "$FPT_SMB_USER" >/dev/null
fi

smbd -D
trap 'smbcontrol all shutdown 2>/dev/null || true' EXIT
exec "$@"
