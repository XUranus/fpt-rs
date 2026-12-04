#!/bin/bash
set -euxo pipefail

# Validate that the container can manage a real kernel NFS export.
# Run with: docker run --rm --privileged ... fpt-server-test \
#             --entrypoint /opt/fpt/nfs_export_smoke.sh
mkdir -p /srv/fpt-export-smoke /etc/exports.d /var/lib/nfs
cat >/etc/exports.d/fpt-smoke.exports <<'EXPORT'
/srv/fpt-export-smoke 127.0.0.1/32(rw,sync,no_subtree_check,insecure,no_root_squash,fsid=4242)
EXPORT
exportfs -ra
exportfs -v | grep -F '/srv/fpt-export-smoke'
rm -f /etc/exports.d/fpt-smoke.exports
exportfs -ra
if exportfs -v | grep -F '/srv/fpt-export-smoke'; then
    echo "stale export survived cleanup" >&2
    exit 1
fi
echo NFS_EXPORT_SMOKE_OK
