#!/usr/bin/env python3
"""End-to-end backup/restore benchmark across transports and storage backends.

Run from the repository root after building release binaries:

    cargo +1.89.0 build --release --features nfs,smb \
      --bin fptcli --bin fptserver --bin fpt-agent

Examples:
    python3 tests/perf/bench_matrix.py --run-id baseline
    python3 tests/perf/bench_matrix.py --run-id quick --transports local \
      --formats common --storage dir --quick
    python3 tests/perf/bench_matrix.py --run-id qcow2 --storage qcow2 \
      --transports local,nfs,smb --formats common,aggregated

The qcow2 arm uses the privileged ``fpt-server-test`` container image because
qemu-nbd/mount require root. Directory-storage runs use fptcli directly.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

REPO = Path(__file__).resolve().parents[2]
FPTCLI = REPO / "target" / "release" / "fptcli"
FPTSERVER = REPO / "target" / "release" / "fptserver"
FPTAGENT = REPO / "target" / "release" / "fpt-agent"

LOCAL_ROOT = Path(os.environ.get("FPT_BENCH_LOCAL_ROOT", "/opt/dataset"))
NFS_MOUNT = Path(os.environ.get("FPT_NFS_MOUNT", "/mnt/nfs"))
SMB_MOUNT = Path(os.environ.get("FPT_SMB_MOUNT", "/mnt/smb"))
DATASET_REL = os.environ.get("FPT_BENCH_DATASET_REL", "fpt_perf/dataset_5gb")
DATASET = LOCAL_ROOT / DATASET_REL
WORK_ROOT = Path(os.environ.get("FPT_BENCH_WORK", "/opt/dataset/fpt_perf/bench"))
CONTAINER_IMAGE = os.environ.get("FPT_BENCH_CONTAINER", "fpt-server-test")

NFS_HOST = os.environ.get("FPT_NFS_HOST", "127.0.0.1")
NFS_EXPORT = os.environ.get("FPT_NFS_EXPORT", "/opt/dataset")
NFS_UID = os.environ.get("FPT_NFS_UID") or str(os.getuid())
NFS_GID = os.environ.get("FPT_NFS_GID") or str(os.getgid())
SMB_HOST = os.environ.get("FPT_SMB_HOST", "127.0.0.1")
SMB_SHARE = os.environ.get("FPT_SMB_SHARE", "dataset")
SMB_USER = os.environ.get("FPT_SMB_USER", "xuranus")
SMB_PASSWORD = os.environ.get("FPT_SMB_PASSWORD", "123456789")

TRANSPORTS = ("local", "nfs", "smb")
FORMATS = ("common", "aggregated")
TERMINAL = {"completed", "failed", "killed", "stopped"}
JOBS = int(os.environ.get("FPT_BENCH_JOBS", "8"))
WORKERS = int(os.environ.get("FPT_BENCH_WORKERS", "8"))
BUFFER_KB = int(os.environ.get("FPT_BENCH_BUFFER_KB", "1024"))
NFS_CONNECTIONS = int(os.environ.get("FPT_BENCH_NFS_CONNECTIONS", "32"))
SMB_CONNECTIONS = int(os.environ.get("FPT_BENCH_SMB_CONNECTIONS", "4"))
AGG_THRESHOLD_KB = int(os.environ.get("FPT_BENCH_AGG_THRESHOLD_KB", "1024"))
AGG_BLOB_MB = int(os.environ.get("FPT_BENCH_AGG_BLOB_MB", "4"))
AGG_SHARDS = int(os.environ.get("FPT_BENCH_AGG_SHARDS", "16"))


def log(msg: str) -> None:
    print(f"[{time.strftime('%H:%M:%S')}] {msg}", flush=True)


def physical(transport: str, rel: str) -> Path:
    if transport == "local":
        return LOCAL_ROOT / rel
    if transport == "nfs":
        return NFS_MOUNT / rel
    if transport == "smb":
        return SMB_MOUNT / rel
    raise ValueError(transport)


def location(transport: str, rel: str) -> str:
    if transport == "local":
        return str((LOCAL_ROOT / rel).resolve())
    if transport == "nfs":
        return (
            f"nfs://{NFS_HOST}{NFS_EXPORT}?sub={rel}"
            f"&uid={NFS_UID}&gid={NFS_GID}"
        )
    if transport == "smb":
        return (
            f"smb://{SMB_HOST}/{SMB_SHARE}/{rel}"
            f"?username={SMB_USER}&password={SMB_PASSWORD}"
        )
    raise ValueError(transport)


def dataset_location(transport: str) -> str:
    return location(transport, DATASET_REL)


def free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def ensure_empty_dir(path: Path) -> None:
    if path.exists():
        shutil.rmtree(path)
    path.mkdir(parents=True)


def dir_size(path: Path) -> int:
    total = 0
    for root, _dirs, files in os.walk(path):
        for name in files:
            try:
                total += (Path(root) / name).stat().st_size
            except OSError:
                pass
    return total


def count_files(path: Path) -> int:
    total = 0
    for _root, _dirs, files in os.walk(path):
        total += len(files)
    return total


@dataclass
class Result:
    operation: str
    storage: str
    source: str
    target: str
    format: str
    elapsed_sec: float
    ok: bool
    returncode: int | None = None
    files: int = 0
    bytes: int = 0
    copy_root: str | None = None
    copy_bytes: int = 0
    log: str | None = None
    error: str | None = None
    extra: dict[str, Any] = field(default_factory=dict)

    @property
    def mib_s(self) -> float:
        if self.elapsed_sec <= 0:
            return 0.0
        return (self.bytes / (1024 * 1024)) / self.elapsed_sec

    @property
    def files_s(self) -> float:
        if self.elapsed_sec <= 0:
            return 0.0
        return self.files / self.elapsed_sec

    def as_dict(self) -> dict[str, Any]:
        data = self.__dict__.copy()
        data["mib_s"] = round(self.mib_s, 2)
        data["files_s"] = round(self.files_s, 2)
        return data


class Bench:
    def __init__(self, args: argparse.Namespace):
        self.args = args
        self.run_id = args.run_id
        self.run_root = WORK_ROOT / self.run_id
        self.results: list[Result] = []
        self.results_path = self.run_root / "results.jsonl"
        self.logs = self.run_root / "logs"
        self.kept_copies: dict[tuple[str, str, str, str], tuple[str, str]] = {}
        self.dataset_bytes = dir_size(DATASET)
        self.dataset_files = count_files(DATASET)

    def prepare(self) -> None:
        ensure_empty_dir(self.run_root)
        self.logs.mkdir(parents=True, exist_ok=True)
        if not FPTCLI.exists():
            raise SystemExit(f"missing {FPTCLI}")
        if not DATASET.exists():
            raise SystemExit(f"missing dataset {DATASET}")

    def record(self, result: Result) -> None:
        self.results.append(result)
        with self.results_path.open("a") as handle:
            handle.write(json.dumps(result.as_dict()) + "\n")
        status = "OK" if result.ok else "FAIL"
        log(
            f"{status:4} {result.operation:7} {result.storage:5} "
            f"{result.source:5}->{result.target:5} {result.format:10} "
            f"{result.elapsed_sec:8.2f}s {result.mib_s:8.1f} MiB/s "
            f"{result.files_s:8.1f} files/s"
            + (f"  {result.error}" if result.error else "")
        )

    def run_cli(
        self,
        cmd: list[str],
        log_path: Path,
        timeout: int,
    ) -> tuple[int, float, str]:
        log_path.parent.mkdir(parents=True, exist_ok=True)
        start = time.monotonic()
        try:
            with log_path.open("wb") as handle:
                proc = subprocess.run(
                    cmd, stdout=handle, stderr=subprocess.STDOUT, timeout=timeout
                )
            returncode = proc.returncode
        except subprocess.TimeoutExpired:
            returncode = -9
        elapsed = time.monotonic() - start
        text = log_path.read_text(errors="replace")
        if returncode == -9:
            text += f"\n[benchmark] command timed out after {timeout}s\n"
        return returncode, elapsed, text

    @staticmethod
    def parse_summary(text: str) -> dict[str, Any]:
        parsed: dict[str, Any] = {}
        patterns = {
            "copy_root": r"Copy root\s*:\s*(.+)",
            "files": r"Total files\s*:\s*(\d+)",
            "bytes": r"Total bytes\s*:\s*(\d+)",
            "elapsed": r"Elapsed\s*:\s*([0-9.]+)s",
        }
        for key, pattern in patterns.items():
            match = re.search(pattern, text)
            if match:
                parsed[key] = match.group(1).strip()
        for key in ("files", "bytes"):
            if key in parsed:
                parsed[key] = int(parsed[key])
        return parsed

    def backup_dir(self, source: str, target: str, fmt: str) -> tuple[Result, Path | None]:
        rel = f"{self.run_id}/dir/backup/{fmt}/{source}_to_{target}"
        target_phys = physical(target, rel)
        ensure_empty_dir(target_phys)
        cmd = [
            str(FPTCLI), "backup",
            "-d", dataset_location(source),
            "-t", location(target, rel),
            "-f", fmt,
            "-j", str(JOBS),
            "-w", str(WORKERS),
            "--buffer-size", str(BUFFER_KB),
            "--nfs-connections", str(NFS_CONNECTIONS),
            "--smb-connections", str(SMB_CONNECTIONS),
        ]
        if fmt == "aggregated":
            cmd += [
                "--blob-size", str(AGG_BLOB_MB),
                "--threshold", str(AGG_THRESHOLD_KB),
                "--aggregate-layout", "shard",
            ]
        log_path = self.logs / f"backup_dir_{fmt}_{source}_to_{target}.log"
        rc, elapsed, text = self.run_cli(cmd, log_path, timeout=self.args.timeout)
        summary = self.parse_summary(text)
        copy_root = Path(summary["copy_root"]) if summary.get("copy_root") else None
        # Remote targets stage the copy in /tmp and print the staging path.
        # The authoritative copy lives in the target directory.
        if copy_root is None or not copy_root.exists() or not str(copy_root).startswith(str(target_phys)):
            candidates = [
                path for path in target_phys.glob("COPY_*") if path.is_dir()
            ] if target_phys.exists() else []
            copy_root = candidates[0] if candidates else copy_root
        ok = rc == 0 and copy_root is not None and copy_root.exists()
        result = Result(
            operation="backup",
            storage="dir",
            source=source,
            target=target,
            format=fmt,
            elapsed_sec=elapsed,
            ok=ok,
            returncode=rc,
            files=int(summary.get("files", 0)),
            bytes=int(summary.get("bytes", 0)),
            copy_root=str(copy_root) if copy_root else None,
            copy_bytes=dir_size(copy_root) if copy_root and copy_root.exists() else 0,
            log=str(log_path),
            error=None if ok else (text.strip().splitlines()[-1] if text.strip() else "backup failed"),
        )
        self.record(result)
        keep = source == self.args.restore_source and ok
        if keep:
            return result, copy_root
        if not self.args.no_clean:
            shutil.rmtree(target_phys, ignore_errors=True)
        return result, None

    def restore_dir(
        self,
        copy_transport: str,
        copy_root: Path,
        restore_target: str,
        fmt: str,
    ) -> Result:
        try:
            rel_copy = copy_root.relative_to(LOCAL_ROOT)
        except ValueError:
            rel_copy = copy_root.relative_to(physical(copy_transport, ""))
        copy_loc = location(copy_transport, str(rel_copy))
        rel_dst = f"{self.run_id}/dir/restore/{fmt}/{copy_transport}_to_{restore_target}"
        dst_phys = physical(restore_target, rel_dst)
        ensure_empty_dir(dst_phys)
        cmd = [
            str(FPTCLI), "restore",
            "-c", copy_loc,
            "-t", location(restore_target, rel_dst),
            "-p", "replace",
            "--hardlinks", "--mtime",
            "-j", str(JOBS),
            "-w", str(WORKERS),
            "--nfs-connections", str(NFS_CONNECTIONS),
        ]
        log_path = self.logs / f"restore_dir_{fmt}_{copy_transport}_to_{restore_target}.log"
        rc, elapsed, text = self.run_cli(cmd, log_path, timeout=self.args.timeout)
        summary = self.parse_summary(text)
        ok = rc == 0
        result = Result(
            operation="restore",
            storage="dir",
            source=copy_transport,
            target=restore_target,
            format=fmt,
            elapsed_sec=elapsed,
            ok=ok,
            returncode=rc,
            files=int(summary.get("files", 0)),
            bytes=self.dataset_bytes,
            copy_root=str(copy_root),
            log=str(log_path),
            error=None if ok else (text.strip().splitlines()[-1] if text.strip() else "restore failed"),
        )
        self.record(result)
        if not self.args.keep:
            shutil.rmtree(dst_phys, ignore_errors=True)
        return result


class Qcow2Arm:
    def __init__(self, bench: Bench, port: int):
        self.bench = bench
        self.port = port
        base = bench.run_root / "qcow2"
        self.fsm_root = base / "fsm"
        self.runtime = base / "runtime"
        self.fsm_root.mkdir(parents=True, exist_ok=True)
        self.runtime.mkdir(parents=True, exist_ok=True)
        self.name = f"fpt-perf-{bench.run_id}-{port}"
        self.container: subprocess.Popen[bytes] | None = None
        self.docker_log = bench.logs / "qcow2_container.log"
        self.protection = "bench"

    def start(self) -> None:
        cmd = [
            "docker", "run", "--rm", "--name", self.name,
            "--privileged", "--network", "host",
            "--entrypoint", "/opt/fpt/fptserver",
            "-v", f"{LOCAL_ROOT}:{LOCAL_ROOT}",
            "-v", f"{self.fsm_root}:/srv/fpt",
            "-v", f"{self.runtime}:/run/fpt",
            "-v", f"{FPTSERVER}:/opt/fpt/fptserver:ro",
            "-v", f"{FPTAGENT}:/opt/fpt/fpt-agent:ro",
            CONTAINER_IMAGE,
            "--host", "127.0.0.1",
            "--port", str(self.port),
            "--runtime-dir", "/run/fpt",
            "--agent-bin", "/opt/fpt/fpt-agent",
            "--max-scanners-count", "2",
            "--max-subtasks-count", "16",
            "--fsm-root", "/srv/fpt",
            "--fsm-backend", "qcow2",
            "--fsm-image-access", "local",
            "--fsm-image-size-gb", str(self.bench.args.qcow2_size_gb),
            "--fsm-image-fs", "xfs",
            "--fsm-image-format", "qcow2",
            "--gc-interval-secs", "0",
        ]
        log(f"starting qcow2 server container on :{self.port}")
        self.docker_log.parent.mkdir(parents=True, exist_ok=True)
        self.docker_handle = self.docker_log.open("wb")
        self.container = subprocess.Popen(cmd, stdout=self.docker_handle, stderr=subprocess.STDOUT)
        deadline = time.monotonic() + 120
        while time.monotonic() < deadline:
            if self.container.poll() is not None:
                text = self.docker_log.read_text(errors="replace")
                raise RuntimeError(f"qcow2 server exited early:\n{text[-4000:]}")
            try:
                self.rpc("task.list", {})
                log("qcow2 server ready")
                return
            except Exception:
                time.sleep(0.2)
        raise RuntimeError("qcow2 server did not become ready")

    def rpc(self, method: str, params: dict[str, Any], timeout: int = 30) -> Any:
        body = json.dumps(
            {"jsonrpc": "2.0", "id": 1, "method": method, "params": params}
        ).encode()
        req = urllib.request.Request(
            f"http://127.0.0.1:{self.port}/rpc",
            data=body,
            headers={"Content-Type": "application/json"},
        )
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            payload = json.load(resp)
        if "error" in payload:
            raise RuntimeError(f"{method}: {payload['error']}")
        return payload.get("result")

    def get(self, path: str) -> Any:
        with urllib.request.urlopen(f"http://127.0.0.1:{self.port}{path}", timeout=30) as resp:
            return json.load(resp)

    def wait_task(self, uuid: str, timeout: int) -> tuple[dict[str, Any], float]:
        start = time.monotonic()
        while time.monotonic() - start < timeout:
            snap = self.rpc("task.get", {"uuid": uuid})
            if snap["state"] in TERMINAL:
                return snap, time.monotonic() - start
            time.sleep(0.25)
        raise RuntimeError(f"task timeout: {uuid}")

    def lease_for(self, task_id: str) -> dict[str, Any]:
        for _ in range(50):
            leases = self.get("/fsm/leases")
            for lease in leases:
                if lease.get("job_id") == task_id:
                    return lease
            time.sleep(0.1)
        raise RuntimeError(f"lease not found for task {task_id}")

    def exec_in_container(self, args: list[str], timeout: int = 60) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["docker", "exec", self.name, *args],
            capture_output=True,
            text=True,
            timeout=timeout,
        )

    def backup(self, source: str, fmt: str) -> tuple[Result, str]:
        params: dict[str, Any] = {
            "source": dataset_location(source),
            "target": "/unused",
            "protection_id": self.protection,
            "format": fmt,
            "jobs": JOBS,
            "workers": WORKERS,
            "scan_workers": JOBS,
            "scan_writers": 1,
            "buffer_size_kb": BUFFER_KB,
            "nfs_connections": NFS_CONNECTIONS,
            "smb_connections": SMB_CONNECTIONS,
        }
        if fmt == "aggregated":
            params["aggregate"] = {
                "enabled": True,
                "layout": "shard",
                "blob_size_mb": AGG_BLOB_MB,
                "threshold_kb": AGG_THRESHOLD_KB,
                "shard_count": AGG_SHARDS,
            }
        start = time.monotonic()
        created = self.rpc("task.create_backup", params)
        uuid = created["uuid"]
        snap, _ = self.wait_task(uuid, self.bench.args.timeout)
        elapsed = time.monotonic() - start
        lease = self.lease_for(uuid)
        copy_name = lease["copy_name"]
        copy_root = (
            f"/srv/fpt/mnt/{self.protection}/repos/{self.protection}/{copy_name}"
        )
        stats = snap.get("stats") or {}
        check = self.exec_in_container(["test", "-d", copy_root])
        ok = snap["state"] == "completed" and check.returncode == 0
        copy_bytes = 0
        size = self.exec_in_container(["du", "-sb", copy_root])
        if size.returncode == 0:
            try:
                copy_bytes = int(size.stdout.split()[0])
            except (IndexError, ValueError):
                copy_bytes = 0
        result = Result(
            operation="backup",
            storage="qcow2",
            source=source,
            target="qcow2",
            format=fmt,
            elapsed_sec=elapsed,
            ok=ok,
            files=int(stats.get("total_files", 0) or 0),
            bytes=int(stats.get("total_bytes", 0) or 0),
            copy_root=f"container:{copy_root}",
            copy_bytes=copy_bytes,
            log=str(self.docker_log),
            error=None if ok else (snap.get("message") or snap["state"]),
            extra={"task": uuid, "lease": lease.get("lease_id"), "copy_name": copy_name},
        )
        self.bench.record(result)
        if not ok:
            raise RuntimeError(f"qcow2 backup failed: {source} {fmt}: {snap}")
        return result, copy_name

    def restore(self, copy_name: str, target: str, fmt: str) -> Result:
        rel_dst = f"{self.bench.run_id}/qcow2/restore/{fmt}/qcow2_to_{target}"
        dst_phys = physical(target, rel_dst)
        ensure_empty_dir(dst_phys)
        params: dict[str, Any] = {
            "copy_source": "/unused",
            "target": location(target, rel_dst),
            "protection_id": self.protection,
            "copy_name": copy_name,
            "policy": "replace",
            "jobs": JOBS,
            "workers": WORKERS,
            "hardlinks": True,
            "mtime": True,
            "nfs_connections": NFS_CONNECTIONS,
        }
        start = time.monotonic()
        created = self.rpc("task.create_restore", params)
        uuid = created["uuid"]
        snap, _ = self.wait_task(uuid, self.bench.args.timeout)
        elapsed = time.monotonic() - start
        stats = snap.get("stats") or {}
        ok = snap["state"] == "completed"
        result = Result(
            operation="restore",
            storage="qcow2",
            source="qcow2",
            target=target,
            format=fmt,
            elapsed_sec=elapsed,
            ok=ok,
            files=int(stats.get("total_files", 0) or 0),
            bytes=self.bench.dataset_bytes,
            copy_root=f"container:/srv/fpt/mnt/{self.protection}/repos/{self.protection}/{copy_name}",
            log=str(self.docker_log),
            error=None if ok else (snap.get("message") or snap["state"]),
            extra={"task": uuid},
        )
        self.bench.record(result)
        if not self.bench.args.keep:
            shutil.rmtree(dst_phys, ignore_errors=True)
        return result

    def stop(self) -> None:
        if not self.container:
            return
        log("stopping qcow2 server")
        self.container.terminate()
        try:
            self.container.wait(timeout=90)
        except subprocess.TimeoutExpired:
            self.container.kill()
            self.container.wait()
        try:
            self.docker_handle.close()
        except Exception:
            pass


def markdown_report(bench: Bench, qcow2: Qcow2Arm | None = None) -> str:
    results = bench.results
    lines = [
        "# FPT backup/restore performance baseline",
        "",
        f"- Run ID: `{bench.run_id}`",
        f"- Date: {time.strftime('%Y-%m-%d %H:%M:%S %Z')}",
        f"- Host: `{os.uname().nodename}` / {os.uname().machine}",
        f"- Binaries: `target/release` (features: nfs,smb)",
        f"- Dataset: `{DATASET}` — {bench.dataset_files:,} files, "
        f"{bench.dataset_bytes:,} bytes ({bench.dataset_bytes / 1024**3:.2f} GiB)",
        f"- Concurrency: jobs={JOBS}, copy workers={WORKERS}, buffer={BUFFER_KB} KiB",
        f"- Aggregate: threshold={AGG_THRESHOLD_KB} KiB, blob={AGG_BLOB_MB} MiB, shards={AGG_SHARDS}",
        "",
        "## Backup",
        "",
        "| Storage | Source | Target | Format | Seconds | MiB/s | files/s | Copy GiB | Status |",
        "|---|---|---|---|---:|---:|---:|---:|---|",
    ]
    for r in results:
        if r.operation != "backup":
            continue
        lines.append(
            f"| {r.storage} | {r.source} | {r.target} | {r.format} | "
            f"{r.elapsed_sec:.2f} | {r.mib_s:.1f} | {r.files_s:.1f} | "
            f"{r.copy_bytes / 1024**3:.2f} | {'OK' if r.ok else 'FAIL'} |"
        )
    lines += [
        "",
        "## Restore",
        "",
        "| Storage | Copy source | Restore target | Format | Seconds | MiB/s | files/s | Status |",
        "|---|---|---|---|---:|---:|---:|---|",
    ]
    for r in results:
        if r.operation != "restore":
            continue
        lines.append(
            f"| {r.storage} | {r.source} | {r.target} | {r.format} | "
            f"{r.elapsed_sec:.2f} | {r.mib_s:.1f} | {r.files_s:.1f} | "
            f"{'OK' if r.ok else 'FAIL'} |"
        )
    failed = [r for r in results if not r.ok]
    lines += ["", f"Failures: {len(failed)} / {len(results)}", ""]
    for r in failed:
        lines.append(f"- {r.operation} {r.storage} {r.source}->{r.target} {r.format}: {r.error}")
    return "\n".join(lines) + "\n"


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--run-id", default=time.strftime("run-%Y%m%d-%H%M%S"))
    parser.add_argument("--transports", default="local,nfs,smb",
                        help="shorthand for --sources and --targets")
    parser.add_argument("--sources", default="")
    parser.add_argument("--targets", default="")
    parser.add_argument("--restore-targets", default="")
    parser.add_argument("--formats", default="common,aggregated")
    parser.add_argument("--storage", default="dir,qcow2")
    parser.add_argument("--restore-source", default="local",
                        choices=TRANSPORTS,
                        help="backup source whose copies are kept for restore tests")
    parser.add_argument("--timeout", type=int, default=1800)
    parser.add_argument("--qcow2-size-gb", type=int, default=80)
    parser.add_argument("--quick", action="store_true", help="one source/target/format subset")
    parser.add_argument("--keep", action="store_true", help="keep restore targets")
    parser.add_argument("--no-clean", action="store_true", help="keep directory backup targets")
    return parser.parse_args()


def main() -> int:
    args = parse_args()
    transports = [item for item in args.transports.split(",") if item]
    sources = [item for item in (args.sources or args.transports).split(",") if item]
    targets = [item for item in (args.targets or args.transports).split(",") if item]
    restore_targets = [
        item for item in (args.restore_targets or args.transports).split(",") if item
    ]
    formats = [item for item in args.formats.split(",") if item]
    storage = [item for item in args.storage.split(",") if item]
    for item in transports + sources + targets + restore_targets:
        if item not in TRANSPORTS:
            raise SystemExit(f"unknown transport: {item}")
    for item in formats:
        if item not in FORMATS:
            raise SystemExit(f"unknown format: {item}")
    for item in storage:
        if item not in ("dir", "qcow2"):
            raise SystemExit(f"unknown storage: {item}")

    bench = Bench(args)
    bench.prepare()
    log(
        f"run={bench.run_id} dataset={bench.dataset_files} files/"
        f"{bench.dataset_bytes / 1024**3:.2f} GiB sources={sources} targets={targets} "
        f"restore_targets={restore_targets} formats={formats} storage={storage}"
    )
    qcow2: Qcow2Arm | None = None
    try:
        if "dir" in storage:
            kept: dict[tuple[str, str], Path] = {}
            for fmt in formats:
                for source in sources:
                    for target in targets:
                        if args.quick and (source != "local" or target != "local"):
                            continue
                        result, copy_root = bench.backup_dir(source, target, fmt)
                        if copy_root is not None:
                            kept[(fmt, target)] = copy_root
            for fmt in formats:
                for copy_transport in targets:
                    copy_root = kept.get((fmt, copy_transport))
                    if copy_root is None:
                        continue
                    for restore_target in restore_targets:
                        if args.quick and (
                            copy_transport != "local" or restore_target != "local"
                        ):
                            continue
                        bench.restore_dir(
                            copy_transport, copy_root, restore_target, fmt
                        )

        if "qcow2" in storage:
            qcow2 = Qcow2Arm(bench, free_port())
            qcow2.start()
            kept_qcow2: dict[str, str] = {}
            for fmt in formats:
                for source in sources:
                    if args.quick and source != "local":
                        continue
                    _result, copy_name = qcow2.backup(source, fmt)
                    if source == args.restore_source:
                        kept_qcow2[fmt] = copy_name
            for fmt in formats:
                copy_name = kept_qcow2.get(fmt)
                if not copy_name:
                    continue
                for restore_target in restore_targets:
                    if args.quick and restore_target != "local":
                        continue
                    qcow2.restore(copy_name, restore_target, fmt)
    finally:
        if qcow2:
            qcow2.stop()
        report = markdown_report(bench, qcow2)
        report_path = bench.run_root / "report.md"
        report_path.write_text(report)
        log(f"wrote {report_path}")
        print("\n" + report)

    failed = [r for r in bench.results if not r.ok]
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
