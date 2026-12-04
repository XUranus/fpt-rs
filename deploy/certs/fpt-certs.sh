#!/bin/bash
set -euo pipefail

OUT="${FPT_TLS_DIR:-/etc/fpt/tls}"
DAYS="${FPT_CERT_DAYS:-825}"
HOSTS="${FPT_CERT_HOSTS:-127.0.0.1,localhost}"
CA_CN="${FPT_CA_CN:-Fpt Internal CA}"

while [ $# -gt 0 ]; do
    case "$1" in
        --out) OUT="$2"; shift 2 ;;
        --days) DAYS="$2"; shift 2 ;;
        --hosts) HOSTS="$2"; shift 2 ;;
        --ca-cn) CA_CN="$2"; shift 2 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done

mkdir -p "$OUT"
umask 077

CA_KEY="$OUT/ca.key"
CA_CRT="$OUT/ca.crt"

if [ ! -f "$CA_KEY" ] || [ ! -f "$CA_CRT" ]; then
    openssl req -x509 -newkey rsa:3072 -nodes -batch -days "$DAYS" \
        -keyout "$CA_KEY" -out "$CA_CRT" \
        -subj "/CN=$CA_CN" \
        -addext "basicConstraints=critical,CA:TRUE" \
        -addext "keyUsage=critical,keyCertSign,cRLSign" \
        -addext "subjectKeyIdentifier=hash" \
        -addext "authorityKeyIdentifier=keyid:always" >/dev/null 2>&1
fi

SAN=""
IFS=',' read -ra HOST_LIST <<< "$HOSTS"
for host in "${HOST_LIST[@]}"; do
    host="${host//[[:space:]]/}"
    [ -z "$host" ] && continue
    if [[ "$host" =~ ^[0-9.]+$ ]] || [[ "$host" == *:* ]]; then
        SAN="${SAN:+$SAN,}IP:$host"
    else
        SAN="${SAN:+$SAN,}DNS:$host"
    fi
done

leaf() {
    name="$1"
    cn="$2"
    eku="$3"
    extra="$4"
    key="$OUT/$name.key"
    csr="$OUT/$name.csr"
    crt="$OUT/$name.crt"
    ext="$OUT/$name.ext"
    {
        echo "subjectKeyIdentifier=hash"
        echo "authorityKeyIdentifier=keyid,issuer"
        echo "extendedKeyUsage=$eku"
        [ -n "$extra" ] && echo "$extra"
    } > "$ext"
    openssl req -new -newkey rsa:3072 -nodes -batch -keyout "$key" -out "$csr" \
        -subj "/CN=$cn" >/dev/null 2>&1
    openssl x509 -req -in "$csr" -CA "$CA_CRT" -CAkey "$CA_KEY" \
        -CAcreateserial -out "$crt" -days "$DAYS" -sha256 -extfile "$ext" >/dev/null 2>&1
    rm -f "$csr" "$ext"
    chmod 600 "$key"
    chmod 644 "$crt"
}

SAN_EXT="subjectAltName=$SAN"
leaf fsm "fpt-fsm" "serverAuth" "$SAN_EXT"
leaf server "fptserver" "serverAuth" "$SAN_EXT"
leaf agent "fpt-agent" "serverAuth" "$SAN_EXT"
leaf server-client "fptserver-client" "clientAuth" ""
leaf manager-client "fpt-manager-client" "clientAuth" ""

echo "certificates written to $OUT"
echo "  CA:            ca.crt"
echo "  fsm server:    fsm.crt fsm.key"
echo "  server:        server.crt server.key"
echo "  agent server:  agent.crt agent.key"
echo "  server client: server-client.crt server-client.key"
echo "  manager client: manager-client.crt manager-client.key"
echo
echo "Use server-client.crt/key for ProtectServer -> FSM and ProtectServer -> Agent."
echo "Use manager-client.crt/key for ProtectManager -> ProtectServer."
echo "Reload running TLS services with: kill -HUP <pid>"
