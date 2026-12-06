"""Smoke test: mTLS FSM + ProtectServer, manager client certificates."""

from __future__ import annotations

import json
import os
import shutil
import signal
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


def _openssl(*args: str) -> None:
    subprocess.run(["openssl", *args], check=True, capture_output=True)


def _certs(dir: Path):
    ca_key, ca = dir / "ca.key", dir / "ca.crt"
    _openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", str(ca_key),
             "-out", str(ca), "-days", "1", "-subj", "/CN=fpt-service-ca",
             "-addext", "basicConstraints=critical,CA:TRUE",
             "-addext", "keyUsage=critical,keyCertSign,cRLSign")

    def leaf(name: str, eku: str, ext: str):
        key, csr, crt, extfile = (dir / f"{name}.key", dir / f"{name}.csr",
                                  dir / f"{name}.crt", dir / f"{name}.ext")
        extfile.write_text(
            f"subjectKeyIdentifier=hash\n"
            f"authorityKeyIdentifier=keyid,issuer\n"
            f"extendedKeyUsage={eku}\n{ext}\n"
        )
        _openssl("req", "-newkey", "rsa:2048", "-nodes", "-keyout", str(key),
                 "-out", str(csr), "-subj", "/CN=fpt-service")
        _openssl("x509", "-req", "-in", str(csr), "-CA", str(ca),
                 "-CAkey", str(ca_key), "-CAcreateserial", "-out", str(crt),
                 "-days", "1", "-extfile", str(extfile))
        return crt, key

    san = "subjectAltName=IP:127.0.0.1,DNS:localhost"
    fsm_crt, fsm_key = leaf("fsm", "serverAuth", san)
    ps_crt, ps_key = leaf("ps", "serverAuth", san)
    client_crt, client_key = leaf("client", "clientAuth", "")
    return ca, fsm_crt, fsm_key, ps_crt, ps_key, client_crt, client_key


def _health_https(port: int, ca: Path, cert: Path, key: Path) -> None:
    ctx = ssl.create_default_context(cafile=str(ca))
    ctx.load_cert_chain(certfile=str(cert), keyfile=str(key))
    with urllib.request.urlopen(f"https://127.0.0.1:{port}/health", context=ctx, timeout=2):
        pass


def _request(port: int, method: str, path: str, body=None, token=None):
    data = None if body is None else json.dumps(body).encode()
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(f"http://127.0.0.1:{port}{path}", data=data,
                                 headers=headers, method=method)
    with urllib.request.urlopen(req, timeout=10) as resp:
        return json.load(resp)


@skip_unless_linux
def test_split_services_mtls(tmp_workspace: FptCli, fptbin: Path):
    if shutil.which("openssl") is None:
        pytest.skip("openssl not available")
    fsm_bin, server_bin, manager_bin, agent_bin = (fptbin / bin_name(name) for name in
                                                   ("fpt-fsm", "fptserver", "fpt-manager", "fpt-agent"))
    if not all(p.exists() for p in (fsm_bin, server_bin, manager_bin, agent_bin)):
        pytest.skip("split service binaries not built")

    fpt = tmp_workspace
    (fpt.source_dir / "a.txt").write_text("hello")
    certs_dir = fpt.work_dir / "certs"
    certs_dir.mkdir()
    ca, fsm_crt, fsm_key, ps_crt, ps_key, client_crt, client_key = _certs(certs_dir)
    fsm_port, server_port, manager_port = _free_port(), _free_port(), _free_port()
    agent_port = _free_port()
    agent_proc = subprocess.Popen([
        str(agent_bin), "serve", "--host", "127.0.0.1", "--port", str(agent_port),
        "--runtime-dir", str(fpt.work_dir / "mtls_agent_runtime"),
    ], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    fsm_root = fpt.work_dir / "mtls_fsm"
    fsm_proc = subprocess.Popen([
        str(fsm_bin), "--host", "127.0.0.1", "--port", str(fsm_port),
        "--root", str(fsm_root), "--state-dir", str(fpt.work_dir / "mtls_fsm_state"),
        "--token", "fsm-token", "--tls-cert", str(fsm_crt), "--tls-key", str(fsm_key),
        "--tls-client-ca", str(ca), "--gc-interval-secs", "0",
    ], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    server_proc = subprocess.Popen([
        str(server_bin), "--host", "127.0.0.1", "--port", str(server_port),
        "--runtime-dir", str(fpt.work_dir / "mtls_server_runtime"),
        "--fsm-url", f"https://127.0.0.1:{fsm_port}", "--fsm-token", "fsm-token",
        "--fsm-ca", str(ca), "--fsm-cert", str(client_crt), "--fsm-key", str(client_key),
        "--rpc-token", "rpc-token", "--tls-cert", str(ps_crt), "--tls-key", str(ps_key),
        "--tls-client-ca", str(ca), "--gc-interval-secs", "0",
    ], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    manager_proc = subprocess.Popen([
        str(manager_bin), "--host", "127.0.0.1", "--port", str(manager_port),
        "--pm-db", str(fpt.work_dir / "mtls_pm.sqlite"), "--token", "pm-token",
        "--protect-server-url", f"https://127.0.0.1:{server_port}",
        "--protect-server-token", "rpc-token",
        "--protect-server-ca", str(ca), "--protect-server-cert", str(client_crt),
        "--protect-server-key", str(client_key), "--sla-tick-secs", "0",
    ], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    try:
        for name, port, proc in (("fsm", fsm_port, fsm_proc),
                                 ("server", server_port, server_proc),
                                 ("manager", manager_port, manager_proc),
                                 ("agent", agent_port, agent_proc)):
            last_error = None
            for _ in range(300):
                try:
                    if name in ("manager", "agent"):
                        _request(port, "GET", "/health")
                    else:
                        _health_https(port, ca, client_crt, client_key)
                    break
                except Exception as err:
                    last_error = err
                    if proc.poll() is not None:
                        print(proc.stdout.read())
                        raise
                    time.sleep(0.05)
            else:
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait()
                print(f"{name} output:", proc.stdout.read())
                raise AssertionError(f"{name} did not start: {last_error}")

        # SIGHUP must reload TLS without breaking the services.
        os.kill(fsm_proc.pid, signal.SIGHUP)
        os.kill(server_proc.pid, signal.SIGHUP)
        time.sleep(0.2)
        _health_https(fsm_port, ca, client_crt, client_key)
        _health_https(server_port, ca, client_crt, client_key)

        # A client with the CA but no client certificate is rejected by both services.
        ctx = ssl.create_default_context(cafile=str(ca))
        for port in (fsm_port, server_port):
            try:
                urllib.request.urlopen(
                    f"https://127.0.0.1:{port}/health", context=ctx, timeout=2
                )
            except Exception:
                pass
            else:
                raise AssertionError(
                    f"service {port} accepted a client without a certificate"
                )

        host = _request(manager_port, "POST", "/pm/hosts",
                        {"name": "agent", "address": "127.0.0.1",
                         "agent_url": f"http://127.0.0.1:{agent_port}"}, token="pm-token")
        protection = _request(manager_port, "POST", "/pm/protections", {
            "host_id": host["id"], "name": "data", "source": str(fpt.source_dir),
            "target": "/unused", "format": "common", "retention_secs": 0,
        }, token="pm-token")
        created = _request(manager_port, "POST",
                           f"/pm/protections/{protection['id']}/backup", token="pm-token")
        assert "uuid" in created, created
        for _ in range(1200):
            jobs = _request(manager_port, "GET", "/pm/jobs", token="pm-token")
            job = next((j for j in jobs if j["id"] == created["uuid"]), None)
            if job and job["state"] in ("completed", "failed", "stopped", "killed"):
                assert job["state"] == "completed", job
                break
            time.sleep(0.05)
        else:
            raise AssertionError("mTLS split backup timed out")
        copies = list((fsm_root / "repos" / protection["id"]).glob("COPY_COMMON_FULL_*"))
        assert len(copies) == 1, copies
        assert (copies[0] / "D_REPO" / "a.txt").read_text() == "hello"
    finally:
        for proc in (manager_proc, server_proc, fsm_proc):
            proc.terminate()
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
