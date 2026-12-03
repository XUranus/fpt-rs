"""Restore overwrite policies."""

from framework import FptCli


def test_restore_policy_skip_and_keep_newer(tmp_workspace: FptCli):
    fpt = tmp_workspace
    (fpt.source_dir / "x.txt").write_text("NEW")

    bk = fpt.backup(str(fpt.source_dir), str(fpt.backup_dir))
    fpt.assert_success(bk, "backup failed")

    from pathlib import Path
    copies = sorted([p for p in Path(fpt.backup_dir).iterdir() if p.name.startswith("COPY_")])
    copy = copies[-1]

    restore_target = fpt.restore_dir / "skip"
    restore_target.mkdir()
    (restore_target / "x.txt").write_text("OLD")
    rs = fpt.restore(str(copy), str(restore_target), policy="skip")
    fpt.assert_success(rs, "skip restore failed")
    assert (restore_target / "x.txt").read_text() == "OLD"

    keep = fpt.restore_dir / "keep"
    keep.mkdir()
    (keep / "x.txt").write_text("OLD")
    rs = fpt.restore(str(copy), str(keep), policy="keep-newer")
    fpt.assert_success(rs, "keep-newer restore failed")
    assert (keep / "x.txt").read_text() == "OLD"
