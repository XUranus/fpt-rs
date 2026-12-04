"""Smoke test: fptserver <-> fpt-agent mutual TLS."""

from __future__ import annotations

import json
import shutil
import socket
import ssl
import subprocess
import time
import urllib.error
import urllib.request
from pathlib import Path

import pytest

from _platform import bin_name, skip_unless_linux
from framework import FptCli


def _free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def _post(url: str, body: dict):
    req = urllib.request.Request(
        url,
        data=json.dumps(body).encode(),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=10) as resp:
        return json.load(resp)


def _rpc(port: int, method: str, params: dict) -> dict:
    return _post(
        f"http://127.0.0.1:{port}/rpc",
        {"jsonrpc": "2.0", "id": 1, "method": method, "params": params},
    )


def _openssl(*args: str) -> None:
    subprocess.run(["openssl", *args], check=True, capture_output=True)


def _make_certs(dir: Path) -> tuple[Path, Path, Path, Path, Path]:
    ca_key, ca_crt = dir / "ca.key", dir / "ca.crt"
    _openssl(
        "req", "-x509", "-newkey", "rsa:2048", "-nodes",
        "-keyout", str(ca_key), "-out", str(ca_crt), "-days", "1",
        "-subj", "/CN=fpt-test-ca",
        "-addext", "basicConstraints=critical,CA:TRUE",
        "-addext", "keyUsage=critical,keyCertSign,cRLSign",
    )

    def leaf(name: str, cn: str, eku: str, ext: str) -> tuple[Path, Path]:
        key, csr, crt, extfile = (
            dir / f"{name}.key",
            dir / f"{name}.csr",
            dir / f"{name}.crt",
            dir / f"{name}.ext",
        )
        extfile.write_text(f"extendedKeyUsage={eku}\n{ext}\n")
        _openssl("req", "-newkey", "rsa:2048", "-nodes", "-keyout", str(key),
                 "-out", str(csr), "-subj", f"/CN={cn}")
        _openssl("x509", "-req", "-in", str(csr), "-CA", str(ca_crt),
                 "-CAkey", str(ca_key), "-CAcreateserial", "-out", str(crt),
                 "-days", "1", "-extfile", str(extfile))
        return crt, key

    server_crt, server_key = leaf(
        "server", "127.0.0.1", "serverAuth", "subjectAltName=IP:127.0.0.1,DNS:localhost"
    )
    client_crt, client_key = leaf("client", "fpt-agent-client", "clientAuth", "")
    return ca_crt, server_crt, server_key, client_crt, client_key


@skip_unless_linux
def test_agent_mtls_backup(tmp_workspace: FptCli, fptbin: Path):
    if shutil.which("openssl") is None:
        pytest.skip("openssl not available")
    server_bin = fptbin / bin_name("fptserver")
    agent_bin = fptbin / bin_name("fpt-agent")
    if not server_bin.exists() or not agent_bin.exists():
        pytest.skip("fptserver/fpt-agent binaries not built")

    fpt = tmp_workspace
    (fpt.source_dir / "a.txt").write_text("hello")
    certs = fpt.work_dir / "certs"
    certs.mkdir()
    ca, server_crt, server_key, client_crt, client_key = _make_certs(certs)

    agent_port = _free_port()
    server_port = _free_port()
    agent_proc = subprocess.Popen(
        [
            str(agent_bin), "serve",
            "--host", "127.0.0.1",
            "--port", str(agent_port),
            "--runtime-dir", str(fpt.work_dir / "agent_runtime"),
            "--max-scanners", "1",
            "--max-subtasks", "1",
            "--tls-cert", str(server_crt),
            "--tls-key", str(server_key),
            "--tls-client-ca", str(ca),
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    server_proc = subprocess.Popen(
        [
            str(server_bin),
            "--host", "127.0.0.1",
            "--port", str(server_port),
            "--runtime-dir", str(fpt.work_dir / "server_runtime"),
            "--fsm-root", str(fpt.work_dir / "fsm"),
            "--agent-url", f"https://127.0.0.1:{agent_port}",
            "--agent-ca", str(ca),
            "--agent-cert", str(client_crt),
            "--agent-key", str(client_key),
            "--gc-interval-secs", "0",
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    try:
        # A client with the CA but no client certificate must be rejected.
        ctx = ssl.create_default_context(cafile=str(ca))
        rejected = False
        for _ in range(100):
            try:
                with urllib.request.urlopen(
                    f"https://127.0.0.1:{agent_port}/health", context=ctx, timeout=2
                ):
                    pass
                time.sleep(0.05)
            except ssl.SSLError:
                rejected = True
                break
            except urllib.error.URLError as err:
                if isinstance(err.reason, ssl.SSLError):
                    rejected = True
                    break
                time.sleep(0.05)
            except Exception:
                time.sleep(0.05)
        assert rejected, "agent accepted a TLS client without a certificate"

        for _ in range(200):
            try:
                _post(f"http://127.0.0.1:{server_port}/rpc", {"jsonrpc": "2.0", "id": 1, "method": "task.list", "params": {}})
                break
            except Exception:
                if server_proc.poll() is not None:
                    print(server_proc.stdout.read())
                    raise
                time.sleep(0.05)
        else:
            raise AssertionError("server did not start")

        created = _rpc(
            server_port,
            "task.create_backup",
            {
                "source": str(fpt.source_dir),
                "target": "/unused",
                "format": "common",
                "protection_id": "prot-1",
                "jobs": 1,
            },
        )
        assert "result" in created, created
        task_id = created["result"]["uuid"]
        for _ in range(1200):
            snapshot = _rpc(server_port, "task.get", {"uuid": task_id})
            assert "result" in snapshot, snapshot
            state = snapshot["result"]["state"]
            if state in ("completed", "failed", "killed", "stopped"):
                assert state == "completed", snapshot
                break
            time.sleep(0.05)
        else:
            raise AssertionError("backup timed out")

        copies = list((fpt.work_dir / "fsm" / "repos" / "prot-1").glob("COPY_COMMON_FULL_*"))
        assert len(copies) == 1, copies
        assert (copies[0] / "D_REPO" / "a.txt").read_text() == "hello"
    finally:
        for proc in (server_proc, agent_proc):
            proc.terminate()
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
