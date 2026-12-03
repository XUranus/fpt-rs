"""Resume an existing copy after a completed scan."""

from pathlib import Path

from framework import FptCli


def test_backup_resume_skips_completed_subtasks(tmp_workspace: FptCli):
    fpt = tmp_workspace
    (fpt.source_dir / "a.txt").write_text("a")
    (fpt.source_dir / "b.txt").write_text("b")
    target = str(fpt.backup_dir)

    bk = fpt.backup(str(fpt.source_dir), target, hardlink=True, mtime=True)
    fpt.assert_success(bk, "full backup failed")
    copy = sorted([p for p in Path(target).iterdir() if p.name.startswith("COPY_")])[-1]

    status = copy / "C_REPO" / "status"
    assert any(p.name.startswith("SCAN_") and p.name.endswith(".DONE") for p in status.iterdir())
    assert any("CTRL_copy_" in p.name and p.name.endswith(".DONE") for p in status.iterdir())

    resume = fpt.backup(
        str(fpt.source_dir),
        target,
        hardlink=True,
        mtime=True,
        extra_args=["--resume", str(copy)],
    )
    fpt.assert_success(resume, "resume backup failed")
    fpt.assert_fsdiff_clean(str(fpt.source_dir), str(copy / "D_REPO"))
