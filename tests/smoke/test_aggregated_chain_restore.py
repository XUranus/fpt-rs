"""Aggregated incremental chain restore."""

from pathlib import Path

from framework import FptCli, create_fileset, file_hash


def _copies(root: Path):
    return sorted([p for p in root.iterdir() if p.is_dir() and p.name.startswith("COPY_")])


def test_aggregated_incremental_chain(tmp_workspace: FptCli):
    fpt = tmp_workspace
    create_fileset(fpt.source_dir, depth=2, files_per_dir=5, dirs_per_dir=2, file_size=4096)

    source = str(fpt.source_dir)
    target = str(fpt.backup_dir)
    args = ["--threshold", "64", "--blob-size", "1", "--aggregate-layout", "shard"]

    bk = fpt.backup(source, target, aggregate=True, extra_args=args)
    fpt.assert_success(bk, "aggregated full failed")
    full = _copies(Path(target))[-1]

    files = sorted([p for p in fpt.source_dir.rglob("*") if p.is_file()])
    files[0].write_text("modified in increment")
    (fpt.source_dir / "added.txt").write_text("added in increment")
    deleted = files[1]
    deleted_rel = deleted.relative_to(fpt.source_dir)
    deleted.unlink()

    inc = fpt.backup(
        source,
        target,
        aggregate=True,
        extra_args=args + ["--incremental-base", str(full)],
    )
    fpt.assert_success(inc, "aggregated incremental failed")
    inc_copy = _copies(Path(target))[-1]

    restore_target = fpt.restore_dir / "restored"
    restore_target.mkdir()
    rs = fpt.restore(str(inc_copy), str(restore_target))
    fpt.assert_success(rs, "aggregated chain restore failed")

    fpt.assert_fsdiff_clean(source, str(restore_target))
    assert not (restore_target / deleted_rel).exists()
    assert file_hash(restore_target / "added.txt") == file_hash(fpt.source_dir / "added.txt")
