//! Lease lifecycle manager.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use uuid::Uuid;

use crate::storage::backend::{StorageBackend, Usage};
use crate::storage::model::{
    now_unix, CapacityPolicy, FsmError, GcFailure, GcReport, LeaseState, Operation, PrepareRequest,
    ResourceLease, RestoreReference,
};
use crate::storage::quota::ProjectQuota;
use crate::storage::store::{JsonLeaseStore, LeaseRecord, LeaseStore, MemoryLeaseStore};

const DEFAULT_LEASE_TTL_SECS: u64 = 3600;

#[derive(Default)]
struct Inner {
    leases: HashMap<String, LeaseRecord>,
    jobs: HashMap<String, String>,
}

/// Storage lifecycle manager.
///
/// `FsManager` is protocol-agnostic and backend-agnostic. It owns the lease
/// state machine, idempotency, persistence, and startup reconciliation. The
/// backend owns actual storage allocation/export.
pub struct FsManager<B: StorageBackend> {
    backend: Arc<B>,
    store: Arc<dyn LeaseStore>,
    inner: Arc<Mutex<Inner>>,
    default_ttl_secs: u64,
    capacity: CapacityPolicy,
    project_quota: Option<ProjectQuota>,
}

impl<B: StorageBackend> Clone for FsManager<B> {
    fn clone(&self) -> Self {
        Self {
            backend: Arc::clone(&self.backend),
            store: Arc::clone(&self.store),
            inner: Arc::clone(&self.inner),
            default_ttl_secs: self.default_ttl_secs,
            capacity: self.capacity,
            project_quota: self.project_quota.clone(),
        }
    }
}

impl<B: StorageBackend> FsManager<B> {
    /// In-memory manager (tests, short-lived processes).
    pub fn new(backend: B) -> Self {
        Self {
            backend: Arc::new(backend),
            store: Arc::new(MemoryLeaseStore::default()),
            inner: Arc::new(Mutex::new(Inner::default())),
            default_ttl_secs: DEFAULT_LEASE_TTL_SECS,
            capacity: CapacityPolicy::default(),
            project_quota: None,
        }
    }

    /// Durable manager with one JSON file per lease.
    ///
    /// On construction, persisted leases are loaded and reconciled: leases that
    /// were active when the server stopped become `orphaned`, and missing copies
    /// become `failed`. Data is never deleted during reconciliation.
    pub fn persistent(
        backend: B,
        state_dir: impl Into<PathBuf>,
    ) -> Result<Self, FsmError> {
        let store = Arc::new(JsonLeaseStore::new(state_dir)?);
        Self::with_store(backend, store)
    }

    /// Durable manager using a custom [`LeaseStore`].
    pub fn with_store(backend: B, store: Arc<dyn LeaseStore>) -> Result<Self, FsmError> {
        let records = store.load_all()?;
        let manager = Self {
            backend: Arc::new(backend),
            store,
            inner: Arc::new(Mutex::new(Inner::default())),
            default_ttl_secs: DEFAULT_LEASE_TTL_SECS,
            capacity: CapacityPolicy::default(),
            project_quota: None,
        };
        manager.reconcile_loaded(records)?;
        manager.reconcile_runtime()?;
        Ok(manager)
    }

    pub fn with_ttl_secs(mut self, secs: u64) -> Self {
        self.default_ttl_secs = secs.max(1);
        self
    }

    pub fn with_capacity_policy(mut self, policy: CapacityPolicy) -> Self {
        self.capacity = policy;
        self
    }

    pub fn with_project_quota(mut self, project_quota: ProjectQuota) -> Self {
        self.project_quota = Some(project_quota);
        self
    }

    /// Prepare a lease for a job. Repeated calls for the same active job return
    /// the existing lease and do not allocate another copy.
    pub fn prepare(&self, request: PrepareRequest) -> Result<ResourceLease, FsmError> {
        validate_id("job_id", &request.job_id)?;
        validate_id("protection_id", &request.protection_id)?;
        self.ensure_capacity(&request)?;

        let mut inner = self.lock();
        if let Some(lease_id) = inner.jobs.get(&request.job_id) {
            if let Some(record) = inner.leases.get(lease_id) {
                if record.lease.state.is_active() {
                    return Ok(record.lease.clone());
                }
            }
            inner.jobs.remove(&request.job_id);
        }

        let lease_id = Uuid::new_v4().to_string();
        let copy_id = Uuid::new_v4().to_string();
        let copy_name = format!(
            "COPY_{}_{}_{}",
            request.format_tag, request.type_tag, copy_id
        );
        let resource = match self.backend.prepare(&request, &copy_id, &copy_name) {
            Ok(resource) => resource,
            Err(err) => {
                return Err(err);
            }
        };

        if let (Some(quota), Some(limit)) = (&self.project_quota, self.capacity.quota_bytes) {
            match self.backend.quota_path(&request.protection_id) {
                Ok(Some(path)) => {
                    if let Err(err) = quota.set_limit(&path, limit) {
                        let _ = self.backend.destroy(&resource);
                        return Err(err);
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    let _ = self.backend.destroy(&resource);
                    return Err(err);
                }
            }
        }

        let ttl = request
            .lease_ttl_secs
            .filter(|secs| *secs > 0)
            .unwrap_or(self.default_ttl_secs);
        let now = now_unix();
        let lease = ResourceLease {
            lease_id: lease_id.clone(),
            operation: request.operation,
            read_only: request.read_only,
            job_id: request.job_id.clone(),
            protection_id: request.protection_id.clone(),
            repo_id: resource.repo_id.clone(),
            copy_id,
            copy_name,
            state: LeaseState::Ready,
            access: resource.access.clone(),
            limits: resource.limits.clone(),
            created_at_unix: now,
            expires_at_unix: now.saturating_add(ttl),
            retention_until_unix: request
                .retention_secs
                .map(|secs| now.saturating_add(secs)),
        };
        let record = LeaseRecord {
            lease: lease.clone(),
            resource,
        };
        if let Err(err) = self.store.save(&record) {
            let _ = self.backend.destroy(&record.resource);
            return Err(err);
        }
        inner.jobs.insert(request.job_id, lease_id.clone());
        inner.leases.insert(lease_id, record);
        Ok(lease)
    }

    fn ensure_capacity(&self, request: &PrepareRequest) -> Result<(), FsmError> {
        let reserved = {
            let inner = self.lock();
            inner
                .leases
                .values()
                .filter(|record| {
                    record.lease.repo_id == request.protection_id
                        && record.lease.state.is_active()
                })
                .map(|record| record.lease.limits.capacity_bytes.unwrap_or(0))
                .sum::<u64>()
        };
        let active = {
            let inner = self.lock();
            inner.leases.values().any(|record| {
                record.lease.repo_id == request.protection_id
                    && record.lease.state.is_active()
            })
        };

        let mut usage = self.backend.repo_usage(&request.protection_id)?;
        let requested = request.capacity_hint.unwrap_or(0);
        let max_size = self
            .capacity
            .max_repo_bytes
            .or(self.capacity.quota_bytes);
        if let Some(usage_value) = usage {
            if self.capacity.min_free_percent > 0
                && !active
                && self.capacity.grow_step_bytes > 0
            {
                let mut current = usage_value;
                for _ in 0..16 {
                    let used_percent = if current.total_bytes == 0 {
                        0
                    } else {
                        (current.used_bytes.saturating_mul(100) / current.total_bytes) as u8
                    };
                    if used_percent < self.capacity.min_free_percent {
                        break;
                    }
                    let mut step = self.capacity.grow_step_bytes;
                    if let Some(max) = max_size {
                        if current.total_bytes >= max {
                            break;
                        }
                        step = step.min(max - current.total_bytes);
                    }
                    if step == 0 {
                        break;
                    }
                    match self.backend.grow_repo(&request.protection_id, step) {
                        Ok(()) => {
                            current = self
                                .backend
                                .repo_usage(&request.protection_id)?
                                .unwrap_or(current);
                        }
                        Err(err) => {
                            log::warn!(
                                "auto-grow for repo {} failed: {err}",
                                request.protection_id
                            );
                            break;
                        }
                    }
                }
                usage = Some(current);
            }
        }

        if let Some(quota) = self.capacity.quota_bytes {
            let used = usage.map(|u| u.used_bytes).unwrap_or(0);
            if used.saturating_add(reserved).saturating_add(requested) > quota {
                return Err(FsmError::InsufficientCapacity {
                    requested: used
                        .saturating_add(reserved)
                        .saturating_add(requested),
                    available: quota,
                });
            }
        }

        if let Some(requested) = request.capacity_hint {
            let available = self.backend.usage(None)?.available_bytes;
            if requested > available {
                return Err(FsmError::InsufficientCapacity {
                    requested,
                    available,
                });
            }
        }
        Ok(())
    }

    /// Prepare a read-only lease for an existing retained copy.
    ///
    /// This does not allocate storage. It locates a completed backup lease by
    /// copy id/name/path, asks the backend to re-expose it (mount/export/share),
    /// and records a separate restore lease. Restore leases can be released but
    /// never destroyed through `destroy_copy`.
    pub fn prepare_restore(
        &self,
        reference: RestoreReference,
        request: PrepareRequest,
    ) -> Result<ResourceLease, FsmError> {
        validate_id("job_id", &request.job_id)?;
        if reference.copy_id.is_none()
            && reference.copy_name.is_none()
            && reference.path.is_none()
        {
            return Err(FsmError::InvalidArgument(
                "restore reference requires copy_id, copy_name, or path".to_string(),
            ));
        }

        let mut inner = self.lock();
        if let Some(lease_id) = inner.jobs.get(&request.job_id) {
            if let Some(record) = inner.leases.get(lease_id) {
                if record.lease.state.is_active() && record.lease.operation == Operation::Restore {
                    return Ok(record.lease.clone());
                }
            }
            inner.jobs.remove(&request.job_id);
        }

        let source = inner
            .leases
            .values()
            .filter(|record| record.lease.operation == Operation::Backup)
            .filter(|record| !record.lease.state.is_active())
            .filter(|record| match &reference.protection_id {
                Some(protection) => &record.lease.protection_id == protection,
                None => true,
            })
            .filter(|record| match &reference.copy_id {
                Some(copy_id) => &record.lease.copy_id == copy_id,
                None => true,
            })
            .filter(|record| match &reference.copy_name {
                Some(copy_name) => &record.lease.copy_name == copy_name,
                None => true,
            })
            .filter(|record| match &reference.path {
                Some(path) => &record.resource.copy_root == path,
                None => true,
            })
            .max_by_key(|record| record.lease.created_at_unix)
            .cloned()
            .ok_or_else(|| FsmError::NotFound("matching backup copy".to_string()))?;

        let attached = self.backend.attach(&source.resource)?;
        let lease_id = Uuid::new_v4().to_string();
        let ttl = request
            .lease_ttl_secs
            .filter(|secs| *secs > 0)
            .unwrap_or(self.default_ttl_secs);
        let now = now_unix();
        let lease = ResourceLease {
            lease_id: lease_id.clone(),
            operation: Operation::Restore,
            read_only: true,
            job_id: request.job_id.clone(),
            protection_id: source.lease.protection_id.clone(),
            repo_id: source.lease.repo_id.clone(),
            copy_id: source.lease.copy_id.clone(),
            copy_name: source.lease.copy_name.clone(),
            state: LeaseState::Ready,
            access: attached.access.clone(),
            limits: attached.limits.clone(),
            created_at_unix: now,
            expires_at_unix: now.saturating_add(ttl),
            retention_until_unix: None,
        };
        let record = LeaseRecord {
            lease: lease.clone(),
            resource: attached,
        };
        if let Err(err) = self.store.save(&record) {
            return Err(err);
        }
        inner.jobs.insert(request.job_id, lease_id.clone());
        inner.leases.insert(lease_id, record);
        Ok(lease)
    }

    /// Mark a lease as actively used by the agent.
    pub fn activate(&self, lease_id: &str) -> Result<ResourceLease, FsmError> {
        let mut inner = self.lock();
        let record = inner
            .leases
            .get_mut(lease_id)
            .ok_or_else(|| FsmError::NotFound(lease_id.to_string()))?;
        match record.lease.state {
            LeaseState::InUse => return Ok(record.lease.clone()),
            LeaseState::Ready => {}
            state => {
                return Err(FsmError::InvalidState {
                    lease_id: lease_id.to_string(),
                    state,
                    operation: "activate",
                })
            }
        }
        record.lease.state = LeaseState::InUse;
        let updated = record.clone();
        self.store.save(&updated)?;
        Ok(updated.lease)
    }

    /// Mark the agent-side work as finished, before runtime resources are
    /// released.
    pub fn finalize(&self, lease_id: &str) -> Result<ResourceLease, FsmError> {
        let mut inner = self.lock();
        let record = inner
            .leases
            .get_mut(lease_id)
            .ok_or_else(|| FsmError::NotFound(lease_id.to_string()))?;
        match record.lease.state {
            LeaseState::Finalizing => return Ok(record.lease.clone()),
            LeaseState::Ready | LeaseState::InUse => {}
            state => {
                return Err(FsmError::InvalidState {
                    lease_id: lease_id.to_string(),
                    state,
                    operation: "finalize",
                })
            }
        }
        record.lease.state = LeaseState::Finalizing;
        let updated = record.clone();
        self.store.save(&updated)?;
        Ok(updated.lease)
    }

    /// Renew the lease TTL.
    pub fn renew(&self, lease_id: &str, ttl_secs: Option<u64>) -> Result<ResourceLease, FsmError> {
        let ttl = ttl_secs
            .filter(|secs| *secs > 0)
            .unwrap_or(self.default_ttl_secs);
        let mut inner = self.lock();
        let record = inner
            .leases
            .get_mut(lease_id)
            .ok_or_else(|| FsmError::NotFound(lease_id.to_string()))?;
        if !record.lease.state.is_active() {
            return Err(FsmError::InvalidState {
                lease_id: lease_id.to_string(),
                state: record.lease.state,
                operation: "renew",
            });
        }
        record.lease.expires_at_unix = now_unix().saturating_add(ttl);
        let updated = record.clone();
        self.store.save(&updated)?;
        Ok(updated.lease)
    }

    /// Release runtime resources (mounts/exports) but keep the copy data.
    ///
    /// This is idempotent. Data deletion is a separate retention decision via
    /// [`Self::destroy_copy`].
    pub fn release(&self, lease_id: &str) -> Result<ResourceLease, FsmError> {
        let mut inner = self.lock();
        let record = inner
            .leases
            .get(lease_id)
            .ok_or_else(|| FsmError::NotFound(lease_id.to_string()))?;
        if record.lease.state == LeaseState::Released {
            return Ok(record.lease.clone());
        }
        if record.lease.state == LeaseState::Preparing {
            return Err(FsmError::InvalidState {
                lease_id: lease_id.to_string(),
                state: record.lease.state,
                operation: "release",
            });
        }
        self.backend.release(&record.resource)?;
        let updated = {
            let record = inner
                .leases
                .get_mut(lease_id)
                .ok_or_else(|| FsmError::NotFound(lease_id.to_string()))?;
            record.lease.state = LeaseState::Released;
            record.clone()
        };
        self.store.save(&updated)?;
        inner.jobs.remove(&updated.lease.job_id);
        Ok(updated.lease)
    }

    /// Delete a copy after retention has expired.
    ///
    /// The lease must already be released, failed, or orphaned. Active leases
    /// cannot be destroyed to avoid deleting data still in use.
    pub fn destroy_copy(&self, lease_id: &str) -> Result<(), FsmError> {
        let mut inner = self.lock();
        let record = inner
            .leases
            .get(lease_id)
            .ok_or_else(|| FsmError::NotFound(lease_id.to_string()))?;
        if record.lease.operation == Operation::Restore {
            return Err(FsmError::InvalidArgument(
                "restore leases cannot destroy the shared copy".to_string(),
            ));
        }
        if !matches!(
            record.lease.state,
            LeaseState::Released | LeaseState::Failed | LeaseState::Orphaned
        ) {
            return Err(FsmError::InvalidState {
                lease_id: lease_id.to_string(),
                state: record.lease.state,
                operation: "destroy",
            });
        }
        self.backend.destroy(&record.resource)?;
        self.store.remove(lease_id)?;
        let record = inner
            .leases
            .remove(lease_id)
            .ok_or_else(|| FsmError::NotFound(lease_id.to_string()))?;
        inner.jobs.remove(&record.lease.job_id);
        Ok(())
    }

    /// Abort a job. With `delete_copy`, the copy is released and removed.
    ///
    /// The returned lease reflects the terminal state (`failed`) even when the
    /// copy has already been destroyed.
    pub fn abort(&self, lease_id: &str, delete_copy: bool) -> Result<ResourceLease, FsmError> {
        self.release(lease_id)?;
        let mut inner = self.lock();
        let record = inner
            .leases
            .get_mut(lease_id)
            .ok_or_else(|| FsmError::NotFound(lease_id.to_string()))?;
        record.lease.state = LeaseState::Failed;
        let updated = record.clone();
        self.store.save(&updated)?;
        drop(inner);
        if delete_copy {
            self.destroy_copy(lease_id)?;
        }
        Ok(updated.lease)
    }

    /// Update the retention deadline. `None` means retain indefinitely.
    pub fn set_retention(
        &self,
        lease_id: &str,
        retention_until_unix: Option<u64>,
    ) -> Result<ResourceLease, FsmError> {
        let mut inner = self.lock();
        let record = inner
            .leases
            .get_mut(lease_id)
            .ok_or_else(|| FsmError::NotFound(lease_id.to_string()))?;
        record.lease.retention_until_unix = retention_until_unix;
        let updated = record.clone();
        self.store.save(&updated)?;
        Ok(updated.lease)
    }

    /// Destroy copies whose retention deadline has passed. Active copies and
    /// copies without a retention deadline are never touched.
    pub fn gc(&self, now_unix: u64) -> Result<GcReport, FsmError> {
        let leases = self.list();
        let mut report = GcReport {
            scanned: leases.len(),
            ..GcReport::default()
        };
        for lease in leases {
            if lease.operation == Operation::Restore {
                if matches!(
                    lease.state,
                    LeaseState::Released | LeaseState::Failed | LeaseState::Orphaned
                ) {
                    if let Err(err) = self.remove_lease_record(&lease.lease_id) {
                        report.failures.push(GcFailure {
                            lease_id: lease.lease_id,
                            error: err.to_string(),
                        });
                    }
                }
                continue;
            }
            if lease.state.is_active() {
                report.skipped_active += 1;
                continue;
            }
            match lease.retention_until_unix {
                Some(until) if now_unix >= until => {}
                _ => {
                    report.skipped_not_due += 1;
                    continue;
                }
            }
            match self.destroy_copy(&lease.lease_id) {
                Ok(()) => report.destroyed.push(lease.lease_id),
                Err(FsmError::NotFound(_)) => {}
                Err(err) => report.failures.push(GcFailure {
                    lease_id: lease.lease_id,
                    error: err.to_string(),
                }),
            }
        }
        Ok(report)
    }

    pub fn get(&self, lease_id: &str) -> Result<ResourceLease, FsmError> {
        let inner = self.lock();
        inner
            .leases
            .get(lease_id)
            .map(|record| record.lease.clone())
            .ok_or_else(|| FsmError::NotFound(lease_id.to_string()))
    }

    pub fn list(&self) -> Vec<ResourceLease> {
        let inner = self.lock();
        let mut leases: Vec<_> = inner
            .leases
            .values()
            .map(|record| record.lease.clone())
            .collect();
        leases.sort_by_key(|lease| (lease.created_at_unix, lease.lease_id.clone()));
        leases
    }

    /// Detach a repository's runtime resources without deleting data.
    pub fn detach_repo(&self, repo_id: &str) -> Result<(), FsmError> {
        let inner = self.lock();
        if inner
            .leases
            .values()
            .any(|record| record.lease.repo_id == repo_id && record.lease.state.is_active())
        {
            return Err(FsmError::InvalidArgument(format!(
                "repository {repo_id} has active leases"
            )));
        }
        drop(inner);
        self.backend.detach_repo(repo_id)
    }

    /// Grow an image-backed repository by `additional_bytes`.
    pub fn grow_repo(&self, repo_id: &str, additional_bytes: u64) -> Result<(), FsmError> {
        let inner = self.lock();
        if inner
            .leases
            .values()
            .any(|record| record.lease.repo_id == repo_id && record.lease.state.is_active())
        {
            return Err(FsmError::InvalidArgument(format!(
                "repository {repo_id} has active leases"
            )));
        }
        drop(inner);
        self.backend.grow_repo(repo_id, additional_bytes)
    }

    /// Destroy a repository and all retained copies/leases.
    pub fn destroy_repo(&self, repo_id: &str) -> Result<usize, FsmError> {
        let mut inner = self.lock();
        if inner
            .leases
            .values()
            .any(|record| record.lease.repo_id == repo_id && record.lease.state.is_active())
        {
            return Err(FsmError::InvalidArgument(format!(
                "repository {repo_id} has active leases"
            )));
        }
        self.backend.destroy_repo(repo_id)?;
        let lease_ids: Vec<String> = inner
            .leases
            .values()
            .filter(|record| record.lease.repo_id == repo_id)
            .map(|record| record.lease.lease_id.clone())
            .collect();
        for lease_id in &lease_ids {
            if let Some(record) = inner.leases.remove(lease_id) {
                inner.jobs.remove(&record.lease.job_id);
            }
            if let Err(err) = self.store.remove(lease_id) {
                log::warn!("failed to remove lease {lease_id} from store: {err}");
            }
        }
        Ok(lease_ids.len())
    }

    /// Release process-wide backend resources (mounts, NBD connections) without
    /// deleting lease data. Call during graceful server shutdown.
    pub fn shutdown(&self) -> Result<(), FsmError> {
        self.backend.shutdown()
    }

    pub fn usage(&self, lease_id: Option<&str>) -> Result<Usage, FsmError> {
        let inner = self.lock();
        let resource = match lease_id {
            Some(id) => Some(
                &inner
                    .leases
                    .get(id)
                    .ok_or_else(|| FsmError::NotFound(id.to_string()))?
                    .resource,
            ),
            None => None,
        };
        self.backend.usage(resource)
    }

    fn reconcile_runtime(&self) -> Result<(), FsmError> {
        let active_repos: std::collections::HashSet<String> = {
            let inner = self.lock();
            inner
                .leases
                .values()
                // On startup, previously active jobs have been reconciled to
                // `orphaned`. Runtime resources for them are stale and should
                // be detached; the copy data and lease remain.
                .filter(|record| record.lease.state.is_active())
                .map(|record| record.lease.repo_id.clone())
                .collect()
        };
        self.backend.reconcile_runtime(&active_repos)
    }

    fn remove_lease_record(&self, lease_id: &str) -> Result<(), FsmError> {
        let mut inner = self.lock();
        let record = inner
            .leases
            .remove(lease_id)
            .ok_or_else(|| FsmError::NotFound(lease_id.to_string()))?;
        inner.jobs.remove(&record.lease.job_id);
        self.store.remove(lease_id)
    }

    fn reconcile_loaded(&self, records: Vec<LeaseRecord>) -> Result<(), FsmError> {
        let mut inner = self.lock();
        for mut record in records {
            let state = record.lease.state;
            if state.is_active() || state == LeaseState::Orphaned {
                let exists = self.backend.reconcile(&record.resource).is_ok();
                if !exists {
                    log::warn!(
                        "FSM lease {} references a missing resource; marking failed",
                        record.lease.lease_id
                    );
                    record.lease.state = LeaseState::Failed;
                    self.store.save(&record)?;
                } else if state.is_active() {
                    log::warn!(
                        "FSM lease {} was {} at shutdown; marking orphaned",
                        record.lease.lease_id,
                        state
                    );
                    record.lease.state = LeaseState::Orphaned;
                    self.store.save(&record)?;
                }
            }
            inner
                .jobs
                .insert(record.lease.job_id.clone(), record.lease.lease_id.clone());
            inner
                .leases
                .insert(record.lease.lease_id.clone(), record);
        }
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn validate_id(name: &str, value: &str) -> Result<(), FsmError> {
    if value.is_empty() {
        return Err(FsmError::InvalidArgument(format!(
            "{name} must not be empty"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::dir::DirBackend;
    use crate::storage::model::Operation;

    fn request(job: &str) -> PrepareRequest {
        PrepareRequest {
            job_id: job.into(),
            protection_id: "prot-1".into(),
            operation: Operation::Backup,
            format_tag: "COMMON".into(),
            type_tag: "FULL".into(),
            access: vec![],
            capacity_hint: None,
            read_only: false,
            client: None,
            lease_ttl_secs: Some(60),
            retention_secs: None,
        }
    }

    fn manager() -> (tempfile::TempDir, FsManager<DirBackend>) {
        let tmp = tempfile::tempdir().unwrap();
        let backend = DirBackend::new(tmp.path().join("repos")).unwrap();
        (tmp, FsManager::new(backend))
    }

    fn copy_root(fsm: &FsManager<DirBackend>, lease: &ResourceLease) -> PathBuf {
        let inner = fsm.lock();
        inner.leases[&lease.lease_id].resource.copy_root.clone()
    }

    #[test]
    fn prepare_is_idempotent_per_job() {
        let (_tmp, fsm) = manager();
        let first = fsm.prepare(request("job-1")).unwrap();
        let second = fsm.prepare(request("job-1")).unwrap();
        assert_eq!(first.lease_id, second.lease_id);
        assert_eq!(first.copy_id, second.copy_id);
        assert_eq!(fsm.list().len(), 1);
        assert_eq!(first.state, LeaseState::Ready);
        assert!(first.copy_name.starts_with("COPY_COMMON_FULL_"));
    }

    #[test]
    fn lifecycle_release_keeps_data_and_destroy_removes_it() {
        let (_tmp, fsm) = manager();
        let lease = fsm.prepare(request("job-1")).unwrap();
        let copy = copy_root(&fsm, &lease);
        assert!(copy.join("D_REPO").is_dir());

        fsm.activate(&lease.lease_id).unwrap();
        fsm.finalize(&lease.lease_id).unwrap();
        let released = fsm.release(&lease.lease_id).unwrap();
        assert_eq!(released.state, LeaseState::Released);
        assert!(copy.exists());

        fsm.release(&lease.lease_id).unwrap();
        fsm.destroy_copy(&lease.lease_id).unwrap();
        assert!(!copy.exists());
        assert!(matches!(
            fsm.get(&lease.lease_id),
            Err(FsmError::NotFound(_))
        ));
    }

    #[test]
    fn active_lease_cannot_be_destroyed() {
        let (_tmp, fsm) = manager();
        let lease = fsm.prepare(request("job-1")).unwrap();
        let err = fsm.destroy_copy(&lease.lease_id).unwrap_err();
        assert!(matches!(err, FsmError::InvalidState { .. }));
    }

    #[test]
    fn abort_deletes_copy() {
        let (_tmp, fsm) = manager();
        let lease = fsm.prepare(request("job-1")).unwrap();
        let copy = copy_root(&fsm, &lease);
        fsm.activate(&lease.lease_id).unwrap();
        fsm.abort(&lease.lease_id, true).unwrap();
        assert!(!copy.exists());
        assert!(matches!(
            fsm.get(&lease.lease_id),
            Err(FsmError::NotFound(_))
        ));
    }

    #[test]
    fn renew_extends_expiry() {
        let (_tmp, fsm) = manager();
        let lease = fsm.prepare(request("job-1")).unwrap();
        let renewed = fsm.renew(&lease.lease_id, Some(120)).unwrap();
        assert!(renewed.expires_at_unix >= lease.expires_at_unix);
    }

    #[test]
    fn usage_reports_capacity() {
        let (_tmp, fsm) = manager();
        let usage = fsm.usage(None).unwrap();
        assert!(usage.total_bytes > 0);
    }

    #[test]
    fn gc_destroys_only_expired_released_copies() {
        let (_tmp, fsm) = manager();
        let mut immediate = request("job-immediate");
        immediate.retention_secs = Some(0);
        let immediate = fsm.prepare(immediate).unwrap();
        fsm.release(&immediate.lease_id).unwrap();

        let mut future = request("job-future");
        future.retention_secs = Some(3600);
        let future = fsm.prepare(future).unwrap();
        fsm.release(&future.lease_id).unwrap();

        let forever = fsm.prepare(request("job-forever")).unwrap();
        fsm.release(&forever.lease_id).unwrap();

        let active = {
            let mut req = request("job-active");
            req.retention_secs = Some(0);
            fsm.prepare(req).unwrap()
        };

        let now = crate::storage::model::now_unix();
        let report = fsm.gc(now).unwrap();
        assert_eq!(report.destroyed, vec![immediate.lease_id.clone()]);
        assert_eq!(report.skipped_active, 1);
        assert_eq!(report.skipped_not_due, 2);
        assert!(fsm.get(&future.lease_id).is_ok());
        assert!(fsm.get(&forever.lease_id).is_ok());
        assert!(fsm.get(&active.lease_id).is_ok());
        assert!(matches!(
            fsm.get(&immediate.lease_id),
            Err(FsmError::NotFound(_))
        ));
    }

    #[test]
    fn set_retention_updates_deadline() {
        let (_tmp, fsm) = manager();
        let lease = fsm.prepare(request("job-1")).unwrap();
        assert_eq!(lease.retention_until_unix, None);
        let updated = fsm.set_retention(&lease.lease_id, Some(123)).unwrap();
        assert_eq!(updated.retention_until_unix, Some(123));
    }

    #[test]
    fn restore_lease_attaches_existing_copy_read_only() {
        let (_tmp, fsm) = manager();
        let backup = fsm.prepare(request("job-backup")).unwrap();
        fsm.release(&backup.lease_id).unwrap();

        let mut restore_request = request("job-restore");
        restore_request.operation = Operation::Restore;
        restore_request.read_only = true;
        let restore = fsm
            .prepare_restore(
                RestoreReference {
                    protection_id: Some(backup.protection_id.clone()),
                    copy_name: Some(backup.copy_name.clone()),
                    ..RestoreReference::default()
                },
                restore_request,
            )
            .unwrap();
        assert_eq!(restore.operation, Operation::Restore);
        assert!(restore.read_only);
        assert_eq!(restore.copy_id, backup.copy_id);
        assert_ne!(restore.lease_id, backup.lease_id);
        assert!(matches!(
            restore.access.first(),
            Some(crate::storage::model::DataAccess::Local { path }) if path.ends_with(&backup.copy_name)
        ));

        assert!(matches!(
            fsm.destroy_copy(&restore.lease_id),
            Err(FsmError::InvalidArgument(_))
        ));
        fsm.release(&restore.lease_id).unwrap();
        assert!(fsm.get(&backup.lease_id).is_ok());
    }

    #[test]
    fn prepare_restore_requires_existing_copy() {
        let (_tmp, fsm) = manager();
        let mut restore_request = request("job-restore");
        restore_request.operation = Operation::Restore;
        let err = fsm
            .prepare_restore(RestoreReference::default(), restore_request)
            .unwrap_err();
        assert!(matches!(err, FsmError::InvalidArgument(_)));
    }

    #[test]
    fn detach_and_destroy_repository() {
        let (_tmp, fsm) = manager();
        let first = fsm.prepare(request("job-1")).unwrap();
        let second = fsm.prepare(request("job-2")).unwrap();
        fsm.release(&first.lease_id).unwrap();
        fsm.release(&second.lease_id).unwrap();
        let repo_root = {
            let inner = fsm.lock();
            inner.leases[&first.lease_id]
                .resource
                .copy_root
                .parent()
                .unwrap()
                .to_path_buf()
        };
        assert!(repo_root.exists());
        fsm.detach_repo(&first.repo_id).unwrap();
        assert!(repo_root.exists());
        assert_eq!(fsm.destroy_repo(&first.repo_id).unwrap(), 2);
        assert!(!repo_root.exists());
        assert!(fsm.list().is_empty());
    }

    #[test]
    fn active_repository_cannot_be_destroyed() {
        let (_tmp, fsm) = manager();
        let lease = fsm.prepare(request("job-1")).unwrap();
        assert!(fsm.detach_repo(&lease.repo_id).is_err());
        assert!(fsm.destroy_repo(&lease.repo_id).is_err());
    }

    #[test]
    fn capacity_hint_is_checked() {
        let (_tmp, fsm) = manager();
        let mut req = request("job-1");
        req.capacity_hint = Some(u64::MAX);
        let err = fsm.prepare(req).unwrap_err();
        assert!(matches!(err, FsmError::InsufficientCapacity { .. }));
    }

    #[test]
    fn project_quota_is_applied_to_directory_backend() {
        use crate::storage::command::CommandRunner;
        use crate::storage::quota::ProjectQuota;
        use std::sync::Mutex;

        #[derive(Default)]
        struct RecordingRunner {
            calls: Mutex<Vec<(String, Vec<String>)>>,
        }
        impl CommandRunner for RecordingRunner {
            fn run(&self, program: &str, args: &[String]) -> Result<(), FsmError> {
                self.calls
                    .lock()
                    .unwrap()
                    .push((program.to_string(), args.to_vec()));
                Ok(())
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let backend = DirBackend::new(tmp.path().join("repos")).unwrap();
        let runner = std::sync::Arc::new(RecordingRunner::default());
        let fsm = FsManager::new(backend)
            .with_capacity_policy(CapacityPolicy {
                quota_bytes: Some(1024),
                ..CapacityPolicy::default()
            })
            .with_project_quota(ProjectQuota::with_runner(tmp.path(), runner.clone()));
        let mut req = request("job-1");
        req.capacity_hint = Some(128);
        fsm.prepare(req).unwrap();
        let calls = runner.calls.lock().unwrap();
        assert!(calls.iter().any(|(program, args)| {
            program == "xfs_quota" && args.iter().any(|arg| arg.contains("bhard=1024"))
        }));
    }

    #[test]
    fn repository_quota_is_enforced() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = DirBackend::new(tmp.path().join("repos")).unwrap();
        let fsm = FsManager::new(backend).with_capacity_policy(CapacityPolicy {
            quota_bytes: Some(100),
            ..CapacityPolicy::default()
        });
        let mut req = request("job-1");
        req.capacity_hint = Some(64);
        fsm.prepare(req.clone()).unwrap();
        // The first lease is still active and reserves 64 bytes.
        let mut second = req;
        second.job_id = "job-2".into();
        let err = fsm.prepare(second).unwrap_err();
        assert!(matches!(err, FsmError::InsufficientCapacity { .. }));
    }

    #[test]
    fn persistent_lease_is_reloaded_as_orphaned() {
        let tmp = tempfile::tempdir().unwrap();
        let repos = tmp.path().join("repos");
        let state = tmp.path().join("state");
        let lease = {
            let backend = DirBackend::new(&repos).unwrap();
            let fsm = FsManager::persistent(backend, &state).unwrap();
            fsm.prepare(request("job-1")).unwrap()
        };

        let backend = DirBackend::new(&repos).unwrap();
        let fsm = FsManager::persistent(backend, &state).unwrap();
        let loaded = fsm.get(&lease.lease_id).unwrap();
        assert_eq!(loaded.state, LeaseState::Orphaned);

        fsm.release(&lease.lease_id).unwrap();
        assert_eq!(fsm.get(&lease.lease_id).unwrap().state, LeaseState::Released);
        fsm.destroy_copy(&lease.lease_id).unwrap();
        assert!(matches!(
            fsm.get(&lease.lease_id),
            Err(FsmError::NotFound(_))
        ));
    }

    #[test]
    fn missing_persisted_copy_becomes_failed() {
        let tmp = tempfile::tempdir().unwrap();
        let repos = tmp.path().join("repos");
        let state = tmp.path().join("state");
        let lease = {
            let backend = DirBackend::new(&repos).unwrap();
            let fsm = FsManager::persistent(backend, &state).unwrap();
            fsm.prepare(request("job-1")).unwrap()
        };
        let copy = repos.join("repos").join("prot-1").join(&lease.copy_name);
        std::fs::remove_dir_all(&copy).unwrap();

        let backend = DirBackend::new(&repos).unwrap();
        let fsm = FsManager::persistent(backend, &state).unwrap();
        assert_eq!(fsm.get(&lease.lease_id).unwrap().state, LeaseState::Failed);
    }
}
