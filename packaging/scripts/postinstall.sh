#!/bin/sh
set -e
systemctl daemon-reload >/dev/null 2>&1 || true
for unit in fpt-fsm fptserver fpt-manager fpt-agent; do
    if systemctl is-active --quiet "$unit" 2>/dev/null; then
        systemctl try-restart "$unit" >/dev/null 2>&1 || true
    fi
done
