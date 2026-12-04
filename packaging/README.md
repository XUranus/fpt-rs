# Packaging and Upgrade

## Build artifacts

```bash
packaging/build.sh
```

Produces under `dist/`:

- `fpt-<version>-linux-<arch>.tar.gz`
- `SHA256SUMS`
- `.deb` and `.rpm` when `nfpm` is installed
- optional `.asc` signatures when `FPT_GPG_KEY` is set

The tarball contains:

```text
bin/           fptcli, fptserver, fpt-agent, fpt-fsm, fpt-manager, tools
systemd/       service units
config/        sample JSON configs and token template
certs/         certificate generation/check scripts
install.sh     tarball installer
README.md      deployment guide
```

Environment overrides:

```text
FPT_VERSION       release version (default: Cargo.toml)
FPT_ARCH          target architecture (default: uname -m)
FPT_DIST_DIR      output directory (default: dist)
FPT_SKIP_BUILD=1  use existing target/release binaries
FPT_GPG_KEY       GPG key id for signatures
```

## Debian/RPM

Install `nfpm`:

```bash
go install github.com/goreleaser/nfpm/v2/cmd/nfpm@latest
```

Then `packaging/build.sh` automatically creates `.deb` and `.rpm`:

```text
fpt_<version>_<arch>.deb
fpt-<version>-1.<arch>.rpm
```

Configuration files under `/etc/fpt` are packaged as `config` files, so upgrades
preserve local edits. The tarball installer also keeps existing `/etc/fpt`
files.

## Upgrade

Debian:

```bash
sudo dpkg -i fpt_<new-version>_amd64.deb
sudo apt-get install -f
```

RPM:

```bash
sudo rpm -Uvh fpt-<new-version>-1.x86_64.rpm
```

Tarball:

```bash
sudo install -m 0755 bin/* /usr/local/bin/
sudo install -m 0644 systemd/*.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl try-restart fpt-fsm fptserver fpt-manager fpt-agent
```

`postinstall.sh` runs `systemctl daemon-reload` and `try-restart` only for
services that are already active. `preremove.sh` stops services; data under
`/srv/fpt` and `/var/lib/fpt` is not deleted by package scripts.

## Repository Publishing

Build packages, then:

```bash
FPT_REPO_DIR=/srv/fpt-repo packaging/publish-repo.sh
```

Requirements:

- APT: `apt-ftparchive` (dpkg-dev), optional GPG signing key
- RPM: `createrepo_c`, optional GPG signing key

With signing:

```bash
FPT_GPG_KEY=packages@example.invalid \
FPT_REPO_DIR=/srv/fpt-repo \
packaging/publish-repo.sh
```

APT clients:

```bash
curl -fsSL https://example.invalid/fpt/apt/key.asc \
  | sudo gpg --dearmor -o /usr/share/keyrings/fpt.gpg
echo "deb [signed-by=/usr/share/keyrings/fpt.gpg] https://example.invalid/fpt/apt stable main" \
  | sudo tee /etc/apt/sources.list.d/fpt.list
```

RPM clients:

```ini
[fpt]
name=Fpt packages
baseurl=https://example.invalid/fpt/rpm
enabled=1
gpgcheck=1
gpgkey=https://example.invalid/fpt/rpm/key.asc
```

## Versioning

Tag releases as `v<version>`; the release workflow strips the leading `v` for
package metadata. `Cargo.toml` remains the source of truth when building
locally without `FPT_VERSION`.
