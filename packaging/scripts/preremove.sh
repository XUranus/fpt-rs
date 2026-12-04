#!/bin/sh
set -e
for unit in fpt-agent fpt-manager fptserver fpt-fsm; do
    if systemctl is-active --quiet "$unit" 2>/dev/null; then
        systemctl stop "$unit" >/dev/null 2>&1 || true
    fi
done
systemctl daemon-reload >/dev/null 2>&1 || true
exit 0
