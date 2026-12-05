//! Post-backup content verification for local source/target copies.
//!
//! This walks the copy control files, re-reads source bytes and the target copy
//! bytes (including aggregated blobs) and compares SHA-256 digests.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::backup::aggregate::AggregateConfig;
use crate::backup::aio::entry::EntryMapping;
use crate::backup::aio::source::BackupSource;
use crate::backup::aio::transport::SourceReader;
use crate::backup::copy_block::CopyBlock;
use crate::backup::copy_plan::{produce_copy_plan, CopyPlanEntry, FileCopyPlan};
use crate::backup::restore_pipeline::LocalRepoRestoreSource;
use crate::core::control_files::classify_control_file_name;
use crate::core::io_mode::IoMode;
use crate::core::location::DataLocation;
use crate::core::repo::RepoLayout;
use crate::scanner::metadata::{is_regular_mode, is_special_mode};

#[derive(Debug, Default, Clone)]
pub struct VerifyStats {
    pub checked: u64,
    pub failed: u64,
    pub mismatches: Vec<String>,
}

/// Verify every file described by the copy control files against the source.
#[allow(clippy::too_many_arguments)]
pub fn verify_backup(
    source_location: &DataLocation,
    source_dir: &Path,
    repo: &RepoLayout,
    aggregate_config: AggregateConfig,
    copy_buffer_size: usize,
    smb_connection_count: usize,
    strict_local_metadata: bool,
) -> Result<VerifyStats, String> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("verify runtime: {e}"))?;

    let _ = smb_connection_count;
    let source_endpoint = rt.block_on(async {
        BackupSource::connect(
            source_location,
            #[cfg(feature = "smb")]
            smb_connection_count,
            copy_buffer_size,
            IoMode::Auto,
        )
        .await
    })?;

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
                stats.checked += 1;
                if strict_local_metadata {
                    let local = repo.d_repo.join(&rel);
                    let ok = std::fs::read_link(&local)
                        .map(|p| p.to_string_lossy() == *target)
                        .unwrap_or(false);
                    if !ok {
                        stats.failed += 1;
                        stats
                            .mismatches
                            .push(format!("{}: symlink mismatch", rel.display()));
                    }
                }
                continue;
            }

            if is_special_mode(meta.common.mode) {
                stats.checked += 1;
                if strict_local_metadata && !repo.d_repo.join(&rel).exists() {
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

            let source_path = if source_location.is_local() {
                source_dir.join(&rel)
            } else {
                rel.clone()
            };
            let source_hash =
                match rt.block_on(hash_copy_file(&source_endpoint, &meta, &source_path)) {
                    Ok(hash) => hash,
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

    let _ = rt.block_on(source_endpoint.finish());
    Ok(stats)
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
        block = source.read_block(block).await.map_err(|(_, e)| e)?;
        hasher.update(&block.data);
        if block.read_complete() {
            break;
        }
        block.clear_data();
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Verify a restored tree (local or remote) against a copy chain.
#[allow(clippy::too_many_arguments)]
pub fn verify_restore(
    chain: &[RepoLayout],
    restore_target: &DataLocation,
    restored_dir: &Path,
    aggregate_config: AggregateConfig,
    source_spec: &str,
    copy_buffer_size: usize,
    smb_connection_count: usize,
) -> Result<VerifyStats, String> {
    let newest = chain.last().ok_or_else(|| "empty copy chain".to_string())?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("verify runtime: {e}"))?;

    let target_endpoint = rt.block_on(async {
        BackupSource::connect(
            restore_target,
            #[cfg(feature = "smb")]
            smb_connection_count,
            copy_buffer_size,
            IoMode::Auto,
        )
        .await
    })?;
    let strict_local_metadata = restore_target.is_local();
    let _ = smb_connection_count;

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
                stats.checked += 1;
                if strict_local_metadata {
                    let local = restored_dir.join(&rel);
                    let ok = std::fs::read_link(&local)
                        .map(|p| p.to_string_lossy() == *target)
                        .unwrap_or(false);
                    if !ok {
                        stats.failed += 1;
                        stats
                            .mismatches
                            .push(format!("{}: symlink mismatch", rel.display()));
                    }
                }
                continue;
            }

            if is_special_mode(meta.common.mode) {
                stats.checked += 1;
                if strict_local_metadata && !restored_dir.join(&rel).exists() {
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
            let actual_path = if restore_target.is_local() {
                restored_dir.join(&rel)
            } else {
                rel.clone()
            };
            let actual = rt.block_on(hash_copy_file(&target_endpoint, &meta, &actual_path));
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

    let _ = rt.block_on(target_endpoint.finish());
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
