"""Permanent incremental backup for common (snapshot) copies."""

import os
from pathlib import Path

from framework import FptCli, create_fileset, find_copy_dir


def _copies(root: Path):
    return sorted([p for p in root.iterdir() if p.is_dir() and p.name.startswith("COPY_")])


def test_permanent_incremental_common(tmp_workspace: FptCli):
    fpt = tmp_workspace
    create_fileset(fpt.source_dir, depth=2, files_per_dir=4, dirs_per_dir=3, file_size=2048)
    hidden_dir = fpt.source_dir / ".hidden"
    hidden_dir.mkdir()
    (hidden_dir / "secret.txt").write_text("hidden content")

    source = str(fpt.source_dir)
    target = str(fpt.backup_dir)

    first = fpt.source_dir / "level0"
    if first.exists():
        pass
    files = sorted(
        [p for p in fpt.source_dir.rglob("*") if p.is_file() and ".hidden" not in p.parts]
    )
    assert files
    (files[0].parent / "hard_a.txt").write_text("hardlink data")
    os.link(files[0].parent / "hard_a.txt", files[0].parent / "hard_b.txt")

    bk1 = fpt.backup(source, target, hardlink=True, mtime=True, extra_args=["--scan-hidden"])
    fpt.assert_success(bk1, "full backup failed")
    copies = _copies(Path(target))
    assert copies
    full = copies[-1]

    # mutate source
    files[0].write_text("changed content")
    (fpt.source_dir / "new_file.txt").write_text("new file")
    deleted = files[1]
    deleted_rel = deleted.relative_to(fpt.source_dir)
    deleted.unlink()
    (files[0].parent / "hard_c.txt").write_text("hardlink data 2")
    os.link(files[0].parent / "hard_c.txt", files[0].parent / "hard_d.txt")

    bk2 = fpt.backup(
        source,
        target,
        hardlink=True,
        mtime=True,
        extra_args=["--scan-hidden", "--incremental-base", str(full)],
    )
    fpt.assert_success(bk2, "permanent incremental failed")
    copies = _copies(Path(target))
    inc = copies[-1]

    restore_target = fpt.restore_dir / "restored"
    restore_target.mkdir()
    rs = fpt.restore(str(inc), str(restore_target), hardlinks=True, mtime=True)
    fpt.assert_success(rs, "restore failed")

    fpt.assert_fsdiff_clean(source, str(restore_target))
    assert not (restore_target / deleted_rel).exists(), "deleted file still exists"
    assert (restore_target / ".hidden" / "secret.txt").read_text() == "hidden content"

    hard_dir = files[0].parent.relative_to(fpt.source_dir)
    restored_a = restore_target / hard_dir / "hard_a.txt"
    restored_b = restore_target / hard_dir / "hard_b.txt"
    assert os.stat(restored_a).st_ino == os.stat(restored_b).st_ino
    restored_c = restore_target / hard_dir / "hard_c.txt"
    restored_d = restore_target / hard_dir / "hard_d.txt"
    assert os.stat(restored_c).st_ino == os.stat(restored_d).st_ino
