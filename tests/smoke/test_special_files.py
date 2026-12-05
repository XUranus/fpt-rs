"""Special files (FIFO/socket) must not hang and should round-trip locally."""

import os
import socket
import stat

import pytest

from framework import FptCli, skip_unless_unix


@skip_unless_unix
def test_special_files_roundtrip(tmp_workspace: FptCli):
    fpt = tmp_workspace
    (fpt.source_dir / "regular.txt").write_text("data")
    fifo = fpt.source_dir / "pipe"
    os.mkfifo(fifo)
    sock_path = fpt.source_dir / "sock"
    try:
        sock = socket.socket(socket.AF_UNIX)
        sock.bind(str(sock_path))
        sock.close()
    except OSError:
        sock_path = None

    bk = fpt.backup(str(fpt.source_dir), str(fpt.backup_dir))
    fpt.assert_success(bk, "backup with special files failed")

    from pathlib import Path
    copies = sorted([p for p in Path(fpt.backup_dir).iterdir() if p.name.startswith("COPY_")])
    copy = copies[-1]
    d_repo = copy / "D_REPO"
    assert stat.S_ISFIFO(os.lstat(d_repo / "pipe").st_mode)
    if sock_path is not None:
        assert stat.S_ISSOCK(os.lstat(d_repo / "sock").st_mode)

    restore_target = fpt.restore_dir / "restored"
    restore_target.mkdir()
    rs = fpt.restore(str(copy), str(restore_target))
    fpt.assert_success(rs, "restore with special files failed")
    assert stat.S_ISFIFO(os.lstat(restore_target / "pipe").st_mode)
    if sock_path is not None:
        assert stat.S_ISSOCK(os.lstat(restore_target / "sock").st_mode)
    assert (restore_target / "regular.txt").read_text() == "data"


@pytest.mark.parametrize("io_mode", ["auto", "bio", "aio"])
@skip_unless_unix
def test_special_files_io_modes(tmp_workspace: FptCli, io_mode: str):
    fpt = tmp_workspace
    (fpt.source_dir / "regular.txt").write_text("data")
    os.mkfifo(fpt.source_dir / "pipe")
    bk = fpt.backup(
        str(fpt.source_dir),
        str(fpt.backup_dir),
        extra_args=["--io-mode", io_mode, "--special-files", "metadata-only"],
    )
    fpt.assert_success(bk, f"backup --io-mode {io_mode} failed")
    copies = sorted(p for p in fpt.backup_dir.iterdir() if p.name.startswith("COPY_"))
    rs = fpt.restore(
        str(copies[-1]),
        str(fpt.restore_dir / "restored"),
        extra_args=["--io-mode", io_mode, "--special-files", "metadata-only"],
    )
    fpt.assert_success(rs, f"restore --io-mode {io_mode} failed")
    assert stat.S_ISFIFO(os.lstat(fpt.restore_dir / "restored" / "pipe").st_mode)


@skip_unless_unix
def test_special_files_skip_policy(tmp_workspace: FptCli):
    fpt = tmp_workspace
    (fpt.source_dir / "regular.txt").write_text("data")
    os.mkfifo(fpt.source_dir / "pipe")
    bk = fpt.backup(
        str(fpt.source_dir),
        str(fpt.backup_dir),
        extra_args=["--special-files", "skip"],
    )
    fpt.assert_success(bk, "backup with special-file skip policy failed")
    copies = sorted(p for p in fpt.backup_dir.iterdir() if p.name.startswith("COPY_"))
    rs = fpt.restore(
        str(copies[-1]),
        str(fpt.restore_dir / "restored"),
        extra_args=["--special-files", "skip"],
    )
    fpt.assert_success(rs, "restore with special-file skip policy failed")
    assert not (fpt.restore_dir / "restored" / "pipe").exists()


@skip_unless_unix
def test_special_files_fail_policy(tmp_workspace: FptCli):
    fpt = tmp_workspace
    (fpt.source_dir / "regular.txt").write_text("data")
    os.mkfifo(fpt.source_dir / "pipe")
    bk = fpt.backup(
        str(fpt.source_dir),
        str(fpt.backup_dir),
        extra_args=["--special-files", "fail"],
    )
    assert not bk.success, "special-file fail policy should fail the backup"
