//! Post-backup content verification for local source/target copies.
//!
//! This walks the copy control files, re-reads source bytes and the target copy
//! bytes (including aggregated blobs) and compares SHA-256 digests.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::backup::aggregate::AggregateConfig;
use crate::backup::aio::entry::EntryMapping;
use crate::backup::aio::transport::SourceReader;
use crate::backup::copy_block::CopyBlock;
use crate::backup::copy_plan::{produce_copy_plan, CopyPlanEntry, FileCopyPlan};
use crate::backup::restore_pipeline::LocalRepoRestoreSource;
use crate::frame::control_files::classify_control_file_name;
use crate::frame::repo::RepoLayout;
use crate::scanner::metadata::{is_regular_mode, is_special_mode};

#[derive(Debug, Default, Clone)]
pub struct VerifyStats {
    pub checked: u64,
    pub failed: u64,
    pub mismatches: Vec<String>,
}

/// Verify every file described by the copy control files against the source.
pub fn verify_backup(
    source_dir: &Path,
    repo: &RepoLayout,
    aggregate_config: AggregateConfig,
) -> Result<VerifyStats, String> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("verify runtime: {e}"))?;

    let source = LocalRepoRestoreSource::new(
        repo.d_repo.clone(),
        source_dir.to_path_buf(),
        aggregate_config.layout,
    )?;

    let mut stats = VerifyStats::default();
    let mut controls: Vec<PathBuf> = std::fs::read_dir(&repo.ctrl_dir)
        .map_err(|e| format!("read ctrl dir: {e}"))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .and_then(classify_control_file_name)
                == Some("copy")
        })
        .collect();
    controls.sort();

    for control in controls {
        let mut entries = Vec::new();
        produce_copy_plan(
            control,
            repo.meta_dir.clone(),
            EntryMapping::remote_to_local(),
            "verify",
            |_| false,
            |entry| {
                entries.push(entry);
                true
            },
        );

        for entry in entries {
            let CopyPlanEntry::File(plan) = entry else {
                continue;
            };
            let (meta, rel) = match plan {
                FileCopyPlan::Direct { meta, src_path, .. } => (meta, src_path),
                FileCopyPlan::Aggregate { meta, src_path } => (meta, src_path),
            };

            if let Some(target) = &meta.common.symlink_target_path {
                let local = repo.d_repo.join(&rel);
                let ok = std::fs::read_link(&local)
                    .map(|p| p.to_string_lossy() == *target)
                    .unwrap_or(false);
                stats.checked += 1;
                if !ok {
                    stats.failed += 1;
                    stats
                        .mismatches
                        .push(format!("{}: symlink mismatch", rel.display()));
                }
                continue;
            }

            if is_special_mode(meta.common.mode) {
                // Existence is enough; device numbers are checked by the copy path.
                stats.checked += 1;
                if !repo.d_repo.join(&rel).exists() {
                    stats.failed += 1;
                    stats
                        .mismatches
                        .push(format!("{}: special file missing", rel.display()));
                }
                continue;
            }

            if !is_regular_mode(meta.common.mode) {
                continue;
            }

            let source_path = source_dir.join(&rel);
            let source_hash = match hash_local_file(&source_path) {
                Ok(h) => h,
                Err(e) => {
                    stats.checked += 1;
                    stats.failed += 1;
                    stats
                        .mismatches
                        .push(format!("{}: source read failed: {e}", rel.display()));
                    continue;
                }
            };
            let target_hash = rt.block_on(hash_copy_file(&source, &meta, &rel));
            stats.checked += 1;
            match target_hash {
                Ok(target_hash) if target_hash == source_hash => {}
                Ok(_) => {
                    stats.failed += 1;
                    stats
                        .mismatches
                        .push(format!("{}: checksum mismatch", rel.display()));
                }
                Err(e) => {
                    stats.failed += 1;
                    stats
                        .mismatches
                        .push(format!("{}: target read failed: {e}", rel.display()));
                }
            }
        }
    }

    Ok(stats)
}

fn hash_local_file(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

async fn hash_copy_file<S: SourceReader>(
    source: &S,
    meta: &crate::scanner::metadata::FileMeta,
    rel: &Path,
) -> Result<String, String> {
    let mut block = CopyBlock {
        meta: Arc::new(meta.clone()),
        src_path: rel.to_path_buf(),
        dst_path: rel.to_path_buf(),
        src_offset: 0,
        dst_offset: 0,
        file_size: meta.size,
        data: Vec::new(),
        is_last: false,
    };
    let mut hasher = Sha256::new();
    loop {
        block = source
            .read_block(block)
            .await
            .map_err(|(_, e)| e)?;
        hasher.update(&block.data);
        if block.read_complete() {
            break;
        }
        block.clear_data();
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Verify a restored local tree against a copy (or copy chain).
pub fn verify_restore(
    chain: &[RepoLayout],
    restored_dir: &Path,
    aggregate_config: AggregateConfig,
    source_spec: &str,
) -> Result<VerifyStats, String> {
    let newest = chain.last().ok_or_else(|| "empty copy chain".to_string())?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("verify runtime: {e}"))?;

    // Build a full file plan from the newest copy's full Meta.
    let plan_root = std::env::temp_dir().join(format!("fpt_verify_plan_{}", uuid::Uuid::new_v4()));
    let ctrl_dir = plan_root.join("ctrl");
    crate::scanner::metadata::generate_control_plan(
        &newest.meta_dir,
        &ctrl_dir,
        source_spec,
        crate::scanner::metadata::ControlPlanMode::Full,
        1,
    )
    .map_err(|e| format!("generate verify plan: {e}"))?;

    // Resolve expected data from newest to oldest copy.
    let mut sources = Vec::with_capacity(chain.len());
    for repo in chain.iter().rev() {
        sources.push(LocalRepoRestoreSource::new(
            repo.d_repo.clone(),
            restored_dir.to_path_buf(),
            aggregate_config.layout,
        )?);
    }
    let source = ChainSource { sources };

    let mut stats = VerifyStats::default();
    let mut controls: Vec<PathBuf> = std::fs::read_dir(&ctrl_dir)
        .map_err(|e| format!("read verify ctrl dir: {e}"))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .and_then(classify_control_file_name)
                == Some("copy")
        })
        .collect();
    controls.sort();

    for control in controls {
        let mut entries = Vec::new();
        produce_copy_plan(
            control,
            newest.meta_dir.clone(),
            EntryMapping::remote_to_local(),
            "verify-restore",
            |_| false,
            |entry| {
                entries.push(entry);
                true
            },
        );

        for entry in entries {
            let CopyPlanEntry::File(plan) = entry else {
                continue;
            };
            let (meta, rel) = match plan {
                FileCopyPlan::Direct { meta, src_path, .. } => (meta, src_path),
                FileCopyPlan::Aggregate { meta, src_path } => (meta, src_path),
            };

            if let Some(target) = &meta.common.symlink_target_path {
                let local = restored_dir.join(&rel);
                let ok = std::fs::read_link(&local)
                    .map(|p| p.to_string_lossy() == *target)
                    .unwrap_or(false);
                stats.checked += 1;
                if !ok {
                    stats.failed += 1;
                    stats
                        .mismatches
                        .push(format!("{}: symlink mismatch", rel.display()));
                }
                continue;
            }

            if is_special_mode(meta.common.mode) {
                stats.checked += 1;
                if !restored_dir.join(&rel).exists() {
                    stats.failed += 1;
                    stats
                        .mismatches
                        .push(format!("{}: special file missing", rel.display()));
                }
                continue;
            }
            if !is_regular_mode(meta.common.mode) {
                continue;
            }

            let expected = rt.block_on(hash_copy_file(&source, &meta, &rel));
            let actual = hash_local_file(&restored_dir.join(&rel));
            stats.checked += 1;
            match (expected, actual) {
                (Ok(expected), Ok(actual)) if expected == actual => {}
                (Ok(_), Ok(_)) => {
                    stats.failed += 1;
                    stats
                        .mismatches
                        .push(format!("{}: checksum mismatch", rel.display()));
                }
                (Err(e), _) => {
                    stats.failed += 1;
                    stats
                        .mismatches
                        .push(format!("{}: copy read failed: {e}", rel.display()));
                }
                (_, Err(e)) => {
                    stats.failed += 1;
                    stats
                        .mismatches
                        .push(format!("{}: restored read failed: {e}", rel.display()));
                }
            }
        }
    }

    let _ = std::fs::remove_dir_all(&plan_root);
    Ok(stats)
}

#[derive(Clone)]
struct ChainSource {
    sources: Vec<LocalRepoRestoreSource>,
}

impl SourceReader for ChainSource {
    fn read_block(
        &self,
        block: CopyBlock,
    ) -> futures_util::future::BoxFuture<'static, Result<CopyBlock, (CopyBlock, String)>> {
        let sources = self.sources.clone();
        Box::pin(async move {
            let mut block = block;
            let mut last_error = String::new();
            for source in &sources {
                match source.read_block(block.clone()).await {
                    Ok(done) => return Ok(done),
                    Err((next, error)) => {
                        block = next;
                        last_error = error;
                    }
                }
            }
            Err((
                block,
                format!("file not found in any copy of the chain: {last_error}"),
            ))
        })
    }
}
