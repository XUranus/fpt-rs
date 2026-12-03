"""Post-backup content verification (--verify)."""

from framework import FptCli, create_fileset


def test_verify_common_and_aggregated(tmp_workspace: FptCli):
    fpt = tmp_workspace
    create_fileset(fpt.source_dir, depth=2, files_per_dir=4, dirs_per_dir=2, file_size=2048)

    bk = fpt.backup(
        str(fpt.source_dir),
        str(fpt.backup_dir),
        hardlink=True,
        mtime=True,
        extra_args=["--verify"],
    )
    fpt.assert_success(bk, "common --verify failed")

    target2 = fpt.backup_dir.parent / "backup_aggr"
    bk = fpt.backup(
        str(fpt.source_dir),
        str(target2),
        aggregate=True,
        extra_args=["--threshold", "64", "--blob-size", "1", "--verify"],
    )
    fpt.assert_success(bk, "aggregated --verify failed")


def test_verify_rejects_aggregated_incremental(tmp_workspace: FptCli):
    fpt = tmp_workspace
    (fpt.source_dir / "a").write_text("a")
    target = str(fpt.backup_dir)
    args = ["--threshold", "64", "--blob-size", "1"]
    bk = fpt.backup(str(fpt.source_dir), target, aggregate=True, extra_args=args)
    fpt.assert_success(bk, "aggregated full failed")

    from pathlib import Path
    copies = sorted([p for p in Path(target).iterdir() if p.name.startswith("COPY_")])
    base = copies[-1]
    (fpt.source_dir / "b").write_text("b")
    inc = fpt.backup(
        str(fpt.source_dir),
        target,
        aggregate=True,
        extra_args=args + ["--incremental-base", str(base), "--verify"],
    )
    assert not inc.success, "verify should reject aggregated incremental copies"


def test_restore_verify(tmp_workspace: FptCli):
    fpt = tmp_workspace
    create_fileset(fpt.source_dir, depth=2, files_per_dir=3, dirs_per_dir=2, file_size=1024)
    bk = fpt.backup(str(fpt.source_dir), str(fpt.backup_dir), hardlink=True, mtime=True)
    fpt.assert_success(bk, "backup failed")

    from pathlib import Path
    copies = sorted([p for p in Path(fpt.backup_dir).iterdir() if p.name.startswith("COPY_")])
    copy = copies[-1]
    restore_target = fpt.restore_dir / "verified"
    restore_target.mkdir()
    rs = fpt.restore(str(copy), str(restore_target), extra_args=["--verify"])
    fpt.assert_success(rs, "restore --verify failed")


def test_restore_verify_incremental_chain(tmp_workspace: FptCli):
    fpt = tmp_workspace
    (fpt.source_dir / "a").write_text("a")
    (fpt.source_dir / "b").write_text("b")
    target = str(fpt.backup_dir)
    args = ["--threshold", "64", "--blob-size", "1"]
    bk = fpt.backup(str(fpt.source_dir), target, aggregate=True, extra_args=args)
    fpt.assert_success(bk, "aggregated full failed")

    from pathlib import Path
    base = sorted([p for p in Path(target).iterdir() if p.name.startswith("COPY_")])[-1]
    (fpt.source_dir / "a").write_text("changed")
    (fpt.source_dir / "c").write_text("c")
    (fpt.source_dir / "b").unlink()
    inc = fpt.backup(
        str(fpt.source_dir),
        target,
        aggregate=True,
        extra_args=args + ["--incremental-base", str(base)],
    )
    fpt.assert_success(inc, "aggregated incremental failed")
    inc_copy = sorted([p for p in Path(target).iterdir() if p.name.startswith("COPY_")])[-1]

    r = fpt.restore_dir / "chain_verified"
    r.mkdir()
    rs = fpt.restore(str(inc_copy), str(r), extra_args=["--verify"])
    fpt.assert_success(rs, "restore --verify for aggregated chain failed")


def test_restore_verify_permanent_incremental(tmp_workspace: FptCli):
    fpt = tmp_workspace
    (fpt.source_dir / "a").write_text("a")
    target = str(fpt.backup_dir)
    bk = fpt.backup(str(fpt.source_dir), target, hardlink=True, mtime=True)
    fpt.assert_success(bk, "full failed")

    from pathlib import Path
    base = sorted([p for p in Path(target).iterdir() if p.name.startswith("COPY_")])[-1]
    (fpt.source_dir / "a").write_text("changed")
    (fpt.source_dir / "b").write_text("b")
    inc = fpt.backup(
        str(fpt.source_dir),
        target,
        hardlink=True,
        mtime=True,
        extra_args=["--incremental-base", str(base)],
    )
    fpt.assert_success(inc, "permanent incremental failed")
    inc_copy = sorted([p for p in Path(target).iterdir() if p.name.startswith("COPY_")])[-1]

    r = fpt.restore_dir / "pinc_verified"
    r.mkdir()
    rs = fpt.restore(str(inc_copy), str(r), extra_args=["--verify"])
    fpt.assert_success(rs, "restore --verify for permanent incremental failed")
