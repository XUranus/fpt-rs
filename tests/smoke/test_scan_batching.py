"""Scanner batches large directories into independent control-file subtasks."""

import os
import struct

from framework import FptCli, file_hash, find_copy_dir


def _dir_record_flags(path):
    data = path.read_bytes()
    offset = 4096
    length = struct.unpack_from("<I", data, offset)[0]
    payload = data[offset + 4 : offset + 4 + length]
    assert payload[0] == 1, "first record must be a directory"
    return struct.unpack_from("<H", payload, 2)[0]


def test_scan_batch_splits_directory(tmp_workspace: FptCli):
    fpt = tmp_workspace
    big = fpt.source_dir / "big"
    big.mkdir()
    files = []
    for i in range(23):
        path = big / f"f{i:02d}.bin"
        path.write_bytes(os.urandom(32))
        files.append(path)

    old = os.environ.get("FPT_SCAN_BATCH_FILES")
    os.environ["FPT_SCAN_BATCH_FILES"] = "5"
    try:
        bk = fpt.backup(str(fpt.source_dir), str(fpt.backup_dir))
    finally:
        if old is None:
            os.environ.pop("FPT_SCAN_BATCH_FILES", None)
        else:
            os.environ["FPT_SCAN_BATCH_FILES"] = old
    fpt.assert_success(bk, "batched scan backup failed")

    copy = find_copy_dir(fpt.backup_dir)
    assert copy is not None
    controls = sorted((copy / "C_REPO" / "ctrl").glob("copy_*.control.bin"))
    assert len(controls) >= 5, f"expected multiple copy controls, got {len(controls)}"
    flags = [_dir_record_flags(path) for path in controls]
    batch_flags = [flag for flag in flags if flag & 0x04]
    assert len(batch_flags) >= 5, flags
    assert sum(1 for flag in batch_flags if not flag & 0x01) == 1, flags
    assert sum(1 for flag in batch_flags if flag & 0x02) == 1, flags

    restore = fpt.restore_dir / "restored"
    restore.mkdir()
    rs = fpt.restore(str(copy), str(restore))
    fpt.assert_success(rs, "batched scan restore failed")
    for source in files:
        target = restore / "big" / source.name
        assert target.is_file()
        assert file_hash(source) == file_hash(target)
