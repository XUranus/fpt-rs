"""Smoke test: 3x3 transport matrix (local / NFS / SMB).

Tests fptcli backup/restore across all configured transport combinations.
Each pair (source x target) is tested with a small but representative dataset.

Requirements:
    All transports share the same underlying storage (e.g. /opt/dataset).
    NFS mount:  sudo mount -t nfs 127.0.0.1:/opt/dataset /mnt/nfs
    SMB mount:  sudo mount -t cifs //127.0.0.1/dataset /mnt/smb -o ...

Environment variables:
    FPT_DATA_ROOT   Local data root (default: /opt/fpt_test_data)
    FPT_NFS_MOUNT   NFS mount point (e.g. /mnt/nfs) — enables NFS tests
    FPT_SMB_MOUNT   SMB mount point (e.g. /mnt/smb) — enables SMB tests
    FPT_NFS_HOST    NFS server (default: 127.0.0.1)
    FPT_NFS_EXPORT  NFS export path (default: /opt/dataset)
    FPT_NFS_UID     NFS uid
    FPT_NFS_GID     NFS gid
    FPT_SMB_HOST    SMB server (default: 127.0.0.1)
    FPT_SMB_SHARE   SMB share name (default: dataset)
    FPT_SMB_USER    SMB username
    FPT_SMB_PASSWORD SMB password
"""

import os
import shutil
import stat
import uuid
import pytest
from pathlib import Path

from framework import (
    FptCli, Transport,
    transport_available, transport_mount, transport_location,
    create_fileset, create_empty_dirs, create_symlinks, create_hardlinks,
    create_special_filenames, find_copy_dir, file_hash, count_files,
)


def _transport_pair_id(pair: tuple[Transport, Transport]) -> str:
    s, t = pair
    return f"{s.value}_to_{t.value}"


def _all_transport_pairs() -> list[tuple[Transport, Transport]]:
    """Return all (source, target) pairs for configured transports."""
    avail = [t for t in Transport if transport_available(t)]
    return [(s, t) for s in avail for t in avail]


def _create_test_dataset(root: Path):
    """Create a representative dataset covering multiple file types.

    Layout:
        normal/       — 10 regular files x 4KB, depth=2
        empty_dirs/   — 3 empty directories
        special/      — files with unusual names
        (if supported) symlinks and hardlinks
    """
    # normal files
    normal = root / "normal"
    create_fileset(normal, depth=2, files_per_dir=5, dirs_per_dir=2, file_size=4096)

    # empty directories
    create_empty_dirs(root / "empty_dirs", [
        "sub_a", "sub_b/deep", "sub_c/deep/deeper",
    ])

    # special filenames
    create_special_filenames(root / "special")

    # symlinks (if supported)
    try:
        link_target = root / "link_data.txt"
        link_target.write_text("link target")
        link = root / "my_link"
        link.symlink_to("link_data.txt")
    except (OSError, NotImplementedError):
        pass


def _verify_test_dataset(original: Path, restored: Path) -> list[str]:
    """Verify restored data matches original. Returns list of error messages."""
    errors = []

    # check all original files exist in restored with matching content
    for src in sorted(original.rglob("*")):
        if not src.is_file():
            continue
        if src.is_symlink():
            continue  # symlinks may or may not be preserved
        rel = src.relative_to(original)
        dst = restored / rel
        if not dst.exists():
            errors.append(f"missing: {rel}")
        elif src.stat().st_size != dst.stat().st_size:
            errors.append(f"size mismatch: {rel}")
        elif src.stat().st_size > 0 and file_hash(src) != file_hash(dst):
            errors.append(f"content mismatch: {rel}")

    # symlink (created by _create_test_dataset when supported)
    src_link = original / "my_link"
    if src_link.is_symlink():
        dst_link = restored / "my_link"
        if not dst_link.is_symlink():
            errors.append("missing symlink: my_link")
        else:
            try:
                if os.readlink(dst_link) != os.readlink(src_link):
                    errors.append("symlink target mismatch: my_link")
            except OSError as e:
                errors.append(f"symlink read failed: my_link: {e}")

    # check empty dirs
    for src in sorted(original.rglob("*")):
        if src.is_dir() and not any(src.iterdir()):
            rel = src.relative_to(original)
            dst = restored / rel
            if not dst.is_dir():
                errors.append(f"missing empty dir: {rel}")
            elif any(dst.iterdir()):
                errors.append(f"empty dir not empty: {rel}")

    return errors


@pytest.mark.parametrize(
    "src_transport,tgt_transport",
    _all_transport_pairs(),
    ids=[_transport_pair_id(p) for p in _all_transport_pairs()],
)
def test_transport_matrix(
    fptbin: Path,
    src_transport: Transport,
    tgt_transport: Transport,
    request,
):
    """Backup from src_transport, restore to tgt_transport, verify."""
    test_id = uuid.uuid4().hex[:10]
    test_name = f"matrix_{src_transport.value}_to_{tgt_transport.value}_{test_id}"

    # workspace for local metadata/logs
    ws = Path(os.environ.get("FPT_DATA_ROOT", "/opt/fpt_test_data")) / "_workspace" / test_name
    ws.mkdir(parents=True, exist_ok=True)

    fpt = FptCli(bin_dir=fptbin, work_dir=ws, verbose=1)

    # write test data to source transport mount
    src_mount = transport_mount(src_transport)
    data_dir = src_mount / f"_test_data_{test_id}"
    data_dir.mkdir(parents=True, exist_ok=True)

    _create_test_dataset(data_dir)
    n_files = count_files(data_dir)
    assert n_files > 0, "No test files created"

    try:
        # build fptcli locations
        src_loc = transport_location(src_transport, f"_test_data_{test_id}")
        tgt_loc = transport_location(tgt_transport, f"_test_backup_{test_id}")

        # pre-create target backup dir on the target transport mount
        # (NFS/SMB require sub_path to exist before fptcli connects)
        tgt_mount = transport_mount(tgt_transport)
        backup_root = tgt_mount / f"_test_backup_{test_id}"
        backup_root.mkdir(parents=True, exist_ok=True)

        # backup
        bk = fpt.backup(src_loc, tgt_loc, timeout=120, log_name="backup")
        fpt.assert_success(bk, f"Backup {src_transport.value}→{tgt_transport.value} failed: ")

        # find copy dir on target mount
        copy_dir = find_copy_dir(backup_root)
        assert copy_dir is not None, f"No COPY_* dir found on {tgt_transport.value}"

        # restore to the target transport using URLs for remote endpoints.
        restore_root = tgt_mount / f"_test_restore_{test_id}"
        restore_root.mkdir(parents=True, exist_ok=True)
        if tgt_transport == Transport.LOCAL:
            copy_loc = str(copy_dir)
            restore_loc = str(restore_root)
        else:
            copy_loc = transport_location(
                tgt_transport, f"_test_backup_{test_id}/{copy_dir.name}"
            )
            restore_loc = transport_location(tgt_transport, f"_test_restore_{test_id}")
        rs = fpt.restore(copy_loc, restore_loc, timeout=180, log_name="restore")
        fpt.assert_success(rs, f"Restore {src_transport.value}→{tgt_transport.value} failed: ")

        # verify restored data matches original
        errors = _verify_test_dataset(data_dir, restore_root)
        assert not errors, (
            f"Verification failed for {src_transport.value}→{tgt_transport.value}:\n"
            + "\n".join(errors[:20])
        )

        if os.environ.get("FPT_KEEP_ON_FAILURE", "").lower() in ("1", "true"):
            print(f"\n[{src_transport.value}→{tgt_transport.value}] Kept on success:")
            print(f"  source:  {data_dir}")
            print(f"  backup:  {backup_root}")
            print(f"  restore: {restore_root}")

    finally:
        # cleanup unless FPT_KEEP_ON_FAILURE=1
        keep = os.environ.get("FPT_KEEP_ON_FAILURE", "").lower() in ("1", "true")
        if not keep:
            shutil.rmtree(data_dir, ignore_errors=True)
            for t in [tgt_transport]:
                mount = transport_mount(t)
                for subdir in [f"_test_backup_{test_id}", f"_test_restore_{test_id}"]:
                    shutil.rmtree(mount / subdir, ignore_errors=True)


def _create_aggregate_dataset(root: Path):
    """Small aggregate candidates plus a multi-block direct file."""
    create_fileset(root / "small", depth=2, files_per_dir=8, dirs_per_dir=2, file_size=2048)
    (root / "empty").mkdir()
    (root / "large_multi_block.bin").write_bytes(os.urandom(3 * 1024 * 1024))


@pytest.mark.parametrize("layout", ["shard", "dir-level"])
@pytest.mark.parametrize(
    "src_transport,tgt_transport",
    _all_transport_pairs(),
    ids=[_transport_pair_id(p) for p in _all_transport_pairs()],
)
def test_aggregate_transport_matrix(
    fptbin: Path,
    src_transport: Transport,
    tgt_transport: Transport,
    layout: str,
):
    """Aggregated backup/restore across every configured transport pair."""
    test_id = uuid.uuid4().hex[:10]
    test_name = (
        f"aggr_matrix_{layout}_{src_transport.value}_to_{tgt_transport.value}_{test_id}"
    )
    ws = Path(os.environ.get("FPT_DATA_ROOT", "/opt/fpt_test_data")) / "_workspace" / test_name
    ws.mkdir(parents=True, exist_ok=True)
    fpt = FptCli(bin_dir=fptbin, work_dir=ws, verbose=1)

    src_mount = transport_mount(src_transport)
    tgt_mount = transport_mount(tgt_transport)
    data_dir = src_mount / f"_aggr_data_{test_id}"
    backup_root = tgt_mount / f"_aggr_backup_{test_id}"
    restore_root = tgt_mount / f"_aggr_restore_{test_id}"
    data_dir.mkdir(parents=True, exist_ok=True)
    backup_root.mkdir(parents=True, exist_ok=True)
    restore_root.mkdir(parents=True, exist_ok=True)

    _create_aggregate_dataset(data_dir)

    try:
        src_loc = transport_location(src_transport, f"_aggr_data_{test_id}")
        tgt_loc = transport_location(tgt_transport, f"_aggr_backup_{test_id}")
        bk = fpt.backup(
            src_loc,
            tgt_loc,
            aggregate=True,
            timeout=180,
            log_name="aggregate_backup",
            extra_args=[
                "--threshold", "64",
                "--blob-size", "1",
                "--aggregate-layout", layout,
                "--buffer-size", "256",
            ],
        )
        fpt.assert_success(
            bk,
            f"Aggregate backup {src_transport.value}→{tgt_transport.value} ({layout}) failed: ",
        )

        copy_dir = find_copy_dir(backup_root)
        assert copy_dir is not None, f"No COPY_* dir found on {tgt_transport.value}"
        assert list(copy_dir.rglob("*.blob")), "aggregated backup produced no blobs"
        assert list(copy_dir.rglob("AGGREGATE_INDEX.bidx")), (
            "aggregated backup produced no binary index"
        )
        assert not list(copy_dir.rglob("*.sqlite")), (
            "aggregate copies must not contain SQLite"
        )

        if tgt_transport == Transport.LOCAL:
            copy_loc = str(copy_dir)
            restore_loc = str(restore_root)
        else:
            copy_loc = transport_location(
                tgt_transport, f"_aggr_backup_{test_id}/{copy_dir.name}"
            )
            restore_loc = transport_location(tgt_transport, f"_aggr_restore_{test_id}")
        rs = fpt.restore(copy_loc, restore_loc, timeout=180, log_name="aggregate_restore")
        fpt.assert_success(
            rs,
            f"Aggregate restore {tgt_transport.value}→{tgt_transport.value} ({layout}) failed: ",
        )

        errors = _verify_test_dataset(data_dir, restore_root)
        assert not errors, (
            f"Aggregate verification failed for {src_transport.value}→"
            f"{tgt_transport.value} ({layout}):\n" + "\n".join(errors[:20])
        )
    finally:
        keep = os.environ.get("FPT_KEEP_ON_FAILURE", "").lower() in ("1", "true")
        if not keep:
            shutil.rmtree(data_dir, ignore_errors=True)
            shutil.rmtree(backup_root, ignore_errors=True)
            shutil.rmtree(restore_root, ignore_errors=True)


@pytest.mark.parametrize(
    "tgt_transport",
    [t for t in Transport if transport_available(t)],
    ids=[t.value for t in Transport if transport_available(t)],
)
def test_restore_overwrites_existing_shorter_file(fptbin: Path, tgt_transport: Transport):
    """Replacing a restored file must truncate it on every target transport."""
    test_id = uuid.uuid4().hex[:10]
    ws = Path(os.environ.get("FPT_DATA_ROOT", "/opt/fpt_test_data")) / "_workspace" / (
        f"overwrite_{tgt_transport.value}_{test_id}"
    )
    ws.mkdir(parents=True, exist_ok=True)
    fpt = FptCli(bin_dir=fptbin, work_dir=ws, verbose=1)

    long_copy = fpt.backup_dir / "long_copy"
    short_copy = fpt.backup_dir / "short_copy"
    long_copy.mkdir()
    short_copy.mkdir()
    source = fpt.source_dir / "f.txt"
    source.write_text("long-content-that-must-be-truncated\n")

    tgt_mount = transport_mount(tgt_transport)
    restore_root = tgt_mount / f"_overwrite_restore_{test_id}"
    restore_root.mkdir(parents=True, exist_ok=True)
    restore_loc = (
        str(restore_root)
        if tgt_transport == Transport.LOCAL
        else transport_location(tgt_transport, f"_overwrite_restore_{test_id}")
    )

    try:
        bk = fpt.backup(str(fpt.source_dir), str(long_copy))
        fpt.assert_success(bk, "initial backup failed")
        first = find_copy_dir(long_copy)
        assert first is not None
        rs = fpt.restore(str(first), restore_loc)
        fpt.assert_success(rs, "initial restore failed")

        source.write_text("short\n")
        bk = fpt.backup(str(fpt.source_dir), str(short_copy))
        fpt.assert_success(bk, "replacement backup failed")
        second = find_copy_dir(short_copy)
        assert second is not None
        rs = fpt.restore(str(second), restore_loc)
        fpt.assert_success(rs, "replacement restore failed")

        restored = restore_root / "f.txt"
        assert restored.read_text() == "short\n"
    finally:
        keep = os.environ.get("FPT_KEEP_ON_FAILURE", "").lower() in ("1", "true")
        if not keep:
            shutil.rmtree(long_copy, ignore_errors=True)
            shutil.rmtree(short_copy, ignore_errors=True)
            shutil.rmtree(restore_root, ignore_errors=True)


@pytest.mark.parametrize(
    "tgt_transport",
    [t for t in (Transport.NFS, Transport.SMB) if transport_available(t)],
    ids=[t.value for t in (Transport.NFS, Transport.SMB) if transport_available(t)],
)
def test_remote_incremental_base_url(fptbin: Path, tgt_transport: Transport):
    """Aggregated incremental backups accept a remote NFS/SMB copy as base."""
    test_id = uuid.uuid4().hex[:10]
    ws = Path(os.environ.get("FPT_DATA_ROOT", "/opt/fpt_test_data")) / "_workspace" / (
        f"remote_base_{tgt_transport.value}_{test_id}"
    )
    ws.mkdir(parents=True, exist_ok=True)
    fpt = FptCli(bin_dir=fptbin, work_dir=ws, verbose=1)

    source = fpt.source_dir / "data"
    source.mkdir()
    (source / "keep.txt").write_text("keep")
    (source / "change.txt").write_text("before")
    (source / "delete.txt").write_text("delete")

    tgt_mount = transport_mount(tgt_transport)
    backup_root = tgt_mount / f"_remote_base_bk_{test_id}"
    backup_root.mkdir(parents=True, exist_ok=True)
    backup_loc = transport_location(tgt_transport, f"_remote_base_bk_{test_id}")
    restore_root = fpt.restore_dir / "restored"
    restore_root.mkdir()
    args = ["--threshold", "64", "--blob-size", "1"]

    try:
        bk = fpt.backup(str(source), backup_loc, aggregate=True, extra_args=args)
        fpt.assert_success(bk, "remote-base full backup failed")
        copies = sorted(p for p in backup_root.iterdir() if p.name.startswith("COPY_"))
        full = copies[-1]

        (source / "change.txt").write_text("after")
        (source / "added.txt").write_text("added")
        (source / "delete.txt").unlink()
        base_url = transport_location(
            tgt_transport, f"_remote_base_bk_{test_id}/{full.name}"
        )
        inc = fpt.backup(
            str(source),
            backup_loc,
            aggregate=True,
            extra_args=args + ["--incremental-base", base_url],
        )
        fpt.assert_success(inc, "remote-base incremental backup failed")

        copies = sorted(p for p in backup_root.iterdir() if p.name.startswith("COPY_"))
        inc_copy = copies[-1]
        copy_url = transport_location(
            tgt_transport, f"_remote_base_bk_{test_id}/{inc_copy.name}"
        )
        rs = fpt.restore(copy_url, str(restore_root))
        fpt.assert_success(rs, "remote-base chain restore failed")

        assert (restore_root / "keep.txt").read_text() == "keep"
        assert (restore_root / "change.txt").read_text() == "after"
        assert (restore_root / "added.txt").read_text() == "added"
        assert not (restore_root / "delete.txt").exists()
    finally:
        keep = os.environ.get("FPT_KEEP_ON_FAILURE", "").lower() in ("1", "true")
        if not keep:
            shutil.rmtree(source, ignore_errors=True)
            shutil.rmtree(backup_root, ignore_errors=True)
            shutil.rmtree(restore_root, ignore_errors=True)


def _create_special_dataset(root: Path):
    """Create empty files, symlinks, hardlinks, and a FIFO where supported."""
    created = {"symlink": False, "hardlink": False, "fifo": False}
    (root / "regular.txt").write_text("regular")
    (root / "empty.bin").write_bytes(b"")
    (root / "symlink_target.txt").write_text("symlink target")
    try:
        os.symlink("symlink_target.txt", root / "link")
        created["symlink"] = True
    except OSError:
        pass

    (root / "hard_a.txt").write_text("hard data")
    try:
        os.link(root / "hard_a.txt", root / "hard_b.txt")
        created["hardlink"] = True
    except OSError:
        (root / "hard_b.txt").write_text("hard data")

    try:
        os.mkfifo(root / "pipe")
        created["fifo"] = True
    except (AttributeError, OSError):
        pass
    return created


@pytest.mark.parametrize(
    "src_transport,tgt_transport",
    _all_transport_pairs(),
    ids=[_transport_pair_id(p) for p in _all_transport_pairs()],
)
def test_special_files_transport_matrix(
    fptbin: Path,
    src_transport: Transport,
    tgt_transport: Transport,
):
    """Empty files, symlinks, hardlinks, and FIFOs across transports."""
    test_id = uuid.uuid4().hex[:10]
    ws = Path(os.environ.get("FPT_DATA_ROOT", "/opt/fpt_test_data")) / "_workspace" / (
        f"special_matrix_{src_transport.value}_to_{tgt_transport.value}_{test_id}"
    )
    ws.mkdir(parents=True, exist_ok=True)
    fpt = FptCli(bin_dir=fptbin, work_dir=ws, verbose=1)

    src_mount = transport_mount(src_transport)
    tgt_mount = transport_mount(tgt_transport)
    src_dir = src_mount / f"_special_src_{test_id}"
    backup_root = tgt_mount / f"_special_bk_{test_id}"
    restore_root = tgt_mount / f"_special_rs_{test_id}"
    src_dir.mkdir(parents=True, exist_ok=True)
    backup_root.mkdir(parents=True, exist_ok=True)
    restore_root.mkdir(parents=True, exist_ok=True)
    created = _create_special_dataset(src_dir)

    try:
        src_loc = transport_location(src_transport, f"_special_src_{test_id}")
        tgt_loc = transport_location(tgt_transport, f"_special_bk_{test_id}")
        bk = fpt.backup(
            src_loc,
            tgt_loc,
            hardlink=True,
            mtime=True,
            timeout=180,
            extra_args=["--special-files", "metadata-only"],
        )
        fpt.assert_success(
            bk,
            f"special-file backup {src_transport.value}→{tgt_transport.value} failed: ",
        )
        copy_dir = find_copy_dir(backup_root)
        assert copy_dir is not None

        if tgt_transport == Transport.LOCAL:
            copy_loc = str(copy_dir)
            restore_loc = str(restore_root)
        else:
            copy_loc = transport_location(
                tgt_transport, f"_special_bk_{test_id}/{copy_dir.name}"
            )
            restore_loc = transport_location(tgt_transport, f"_special_rs_{test_id}")
        rs = fpt.restore(
            copy_loc,
            restore_loc,
            hardlinks=True,
            mtime=True,
            timeout=240,
            extra_args=["--special-files", "metadata-only"],
        )
        fpt.assert_success(
            rs,
            f"special-file restore {tgt_transport.value} failed: ",
        )

        assert (restore_root / "regular.txt").read_text() == "regular"
        assert (restore_root / "empty.bin").is_file()
        assert (restore_root / "empty.bin").stat().st_size == 0
        if created["symlink"]:
            link = restore_root / "link"
            assert link.is_symlink(), "symlink was not restored"
            assert os.readlink(link) == "symlink_target.txt"
        assert (restore_root / "hard_a.txt").read_text() == "hard data"
        assert (restore_root / "hard_b.txt").read_text() == "hard data"
        if created["hardlink"] and tgt_transport == Transport.LOCAL:
            assert (
                os.stat(restore_root / "hard_a.txt").st_ino
                == os.stat(restore_root / "hard_b.txt").st_ino
            )
        if created["fifo"]:
            if tgt_transport == Transport.LOCAL:
                assert stat.S_ISFIFO(os.lstat(restore_root / "pipe").st_mode)
            else:
                assert not (restore_root / "pipe").exists()
    finally:
        keep = os.environ.get("FPT_KEEP_ON_FAILURE", "").lower() in ("1", "true")
        if not keep:
            shutil.rmtree(src_dir, ignore_errors=True)
            shutil.rmtree(backup_root, ignore_errors=True)
            shutil.rmtree(restore_root, ignore_errors=True)


@pytest.mark.parametrize(
    "src_transport,tgt_transport",
    _all_transport_pairs(),
    ids=[_transport_pair_id(p) for p in _all_transport_pairs()],
)
def test_io_mode_transport_matrix(
    fptbin: Path,
    src_transport: Transport,
    tgt_transport: Transport,
):
    """Mixed BIO/AIO endpoint selection across all transport pairs."""
    test_id = uuid.uuid4().hex[:10]
    ws = Path(os.environ.get("FPT_DATA_ROOT", "/opt/fpt_test_data")) / "_workspace" / (
        f"iomode_{src_transport.value}_to_{tgt_transport.value}_{test_id}"
    )
    ws.mkdir(parents=True, exist_ok=True)
    fpt = FptCli(bin_dir=fptbin, work_dir=ws, verbose=1)

    src_dir = transport_mount(src_transport) / f"_iomode_src_{test_id}"
    backup_root = transport_mount(tgt_transport) / f"_iomode_bk_{test_id}"
    restore_root = transport_mount(tgt_transport) / f"_iomode_rs_{test_id}"
    src_dir.mkdir(parents=True, exist_ok=True)
    backup_root.mkdir(parents=True, exist_ok=True)
    restore_root.mkdir(parents=True, exist_ok=True)
    (src_dir / "small.txt").write_text("io-mode")
    (src_dir / "large.bin").write_bytes(os.urandom(1536 * 1024))

    try:
        src_loc = transport_location(src_transport, f"_iomode_src_{test_id}")
        tgt_loc = transport_location(tgt_transport, f"_iomode_bk_{test_id}")
        bk = fpt.backup(
            src_loc,
            tgt_loc,
            timeout=180,
            extra_args=["--io-mode", "bio", "--buffer-size", "256"],
        )
        fpt.assert_success(bk, f"bio backup {src_transport.value}→{tgt_transport.value} failed")
        copy_dir = find_copy_dir(backup_root)
        assert copy_dir is not None

        if tgt_transport == Transport.LOCAL:
            copy_loc = str(copy_dir)
            restore_loc = str(restore_root)
        else:
            copy_loc = transport_location(tgt_transport, f"_iomode_bk_{test_id}/{copy_dir.name}")
            restore_loc = transport_location(tgt_transport, f"_iomode_rs_{test_id}")
        rs = fpt.restore(
            copy_loc,
            restore_loc,
            timeout=240,
            extra_args=["--io-mode", "aio"],
        )
        fpt.assert_success(rs, f"aio restore {tgt_transport.value} failed")
        assert (restore_root / "small.txt").read_text() == "io-mode"
        assert file_hash(src_dir / "large.bin") == file_hash(restore_root / "large.bin")
    finally:
        keep = os.environ.get("FPT_KEEP_ON_FAILURE", "").lower() in ("1", "true")
        if not keep:
            shutil.rmtree(src_dir, ignore_errors=True)
            shutil.rmtree(backup_root, ignore_errors=True)
            shutil.rmtree(restore_root, ignore_errors=True)
