# Fpt Production Deployment

Recommended Linux deployment uses four systemd services and mTLS between them.

## 1. Install binaries and directories

Build the ProtectManager UI and release binaries:

```bash
(cd web/manager && npm ci && npm run build)
cargo +1.89.0 build --release --features nfs,smb --bins
```

Install:

```bash
sudo useradd --system --home-dir /var/lib/fpt --shell /usr/sbin/nologin fpt
sudo install -d -o fpt -g fpt -m 0750 /var/lib/fpt /var/log/fpt
sudo install -d -m 0750 /srv/fpt /etc/fpt /etc/fpt/tls
sudo install -m 0755 target/release/fpt{server,agent,fsm,manager} /usr/local/bin/
sudo install -m 0644 deploy/systemd/*.service /etc/systemd/system/
sudo install -m 0640 deploy/systemd/config/*.json /etc/fpt/
sudo install -d /usr/local/share/fpt/manager
sudo cp -a web/manager/dist/. /usr/local/share/fpt/manager/
sudo systemctl daemon-reload
```

Or run:

```bash
sudo deploy/install.sh
```

## 2. Certificates

```bash
sudo deploy/certs/fpt-certs.sh \
  --out /etc/fpt/tls \
  --hosts 10.0.0.10,10.0.0.20,127.0.0.1 \
  --days 825
sudo chown -R root:fpt /etc/fpt/tls
sudo chmod 0640 /etc/fpt/tls/*.key
```

Verify expiry:

```bash
sudo deploy/certs/check-expiry.sh /etc/fpt/tls
```

Certificate rotation:

1. regenerate with the same CA;
2. replace cert/key files;
3. `sudo systemctl reload fpt-fsm fptserver fpt-agent`.

The services reload TLS material on `SIGHUP`; existing connections continue.

## 3. Configure tokens

Edit `/etc/fpt/tokens.json`:

```json
{
  "tokens": [
    { "token": "<admin>", "role": "admin" },
    { "token": "<operator>", "role": "operator" },
    { "token": "<viewer>", "role": "viewer" }
  ]
}
```

Then:

```bash
sudo chown root:fpt /etc/fpt/tokens.json
sudo chmod 0640 /etc/fpt/tokens.json
```

Service secrets such as `FPT_SMB_PASSWORD` go in `/etc/fpt/*.env`
(`/etc/fpt/fsm.env.example` is the template). Do not put secrets in JSON configs.

## 4. Configure services

Edit:

- `/etc/fpt/fsm.json`
- `/etc/fpt/server.json`
- `/etc/fpt/manager.json`
- `/etc/fpt/agent.json`

All services also accept the same flat JSON config via `--config`.

Enable:

```bash
sudo systemctl enable --now fpt-fsm fptserver fpt-manager fpt-agent
```

## 5. systemd Hardening

The provided units use:

- `ProtectSystem=full`
- `ProtectHome` (except agent)
- `PrivateTmp=true`
- `NoNewPrivileges=true`
- `CapabilityBoundingSet` limited to required capabilities
- `ReadWritePaths` restricted to Fpt state/log/storage
- `StateDirectory`/`RuntimeDirectory`
- `ExecReload` for TLS certificate reload

FSM and Agent need elevated capabilities for mounting, NBD, NFS/SMB export
management, and protected filesystem access. ProtectServer/Manager run as the
non-root `fpt` user.

## 6. Docker

A hardened runtime image is available:

```bash
docker build -f deploy/docker/Dockerfile.prod -t fpt-prod:latest .
```

Docker Compose example:

```bash
cd deploy/docker
docker compose up -d
```

FSM still requires host capabilities and `/dev/nbd*`; the compose file supplies
them explicitly. For kernel NFS export, running FSM directly on the host with
systemd is recommended over containers.

## Windows Agent

See [windows/README.md](windows/README.md) for ProtectAgent installation with
NSSM/Task Scheduler, Windows cancellation via the `CANCEL` marker, logs, and
restart recovery.

## 7. Packaging and upgrades

Build release artifacts:

```bash
packaging/build.sh
```

This creates a tarball, `SHA256SUMS`, and Debian/RPM packages when `nfpm` is
installed. See [packaging/README.md](../packaging/README.md) for package
contents, upgrade commands, and APT/RPM repository publishing.

Upgrade behavior:

- `/etc/fpt` files are packaged as configuration files and preserved;
- package `postinstall` reloads systemd and restarts only active services;
- data under `/srv/fpt` and `/var/lib/fpt` is not removed by package scripts.

## 8. CI

`.github/workflows/ci.yml` runs:

- unit tests
- Server binary tests
- all-target check with `nfs,smb`
- service smoke tests
- release build
- production Docker image build

## Checklist

- [ ] `/srv/fpt` is on XFS with project quota enabled if using hard quotas
- [ ] `/srv/fpt` capacity and auto-grow limits configured
- [ ] mTLS certificates installed and expiry checked
- [ ] token file permissions restricted
- [ ] SMTP/SMB/NFS secrets only in environment files
- [ ] firewall exposes only required service ports
- [ ] audit log directory writable by `fpt`
- [ ] log rotation configured for `/var/log/fpt/*.jsonl`
