#!/bin/bash
set -euo pipefail
DIR="${1:-/etc/fpt/tls}"
WARN_DAYS="${FPT_CERT_WARN_DAYS:-30}"
status=0
for cert in "$DIR"/*.crt; do
    [ -e "$cert" ] || continue
    if openssl x509 -checkend $((WARN_DAYS * 86400)) -noout -in "$cert" >/dev/null; then
        echo "OK   $cert"
    else
        echo "WARN $cert expires within $WARN_DAYS days" >&2
        status=1
    fi
done
exit "$status"
