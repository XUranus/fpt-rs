//! Backend plugin framework for ProtectAgent.
//!
//! A plugin owns the actual work for one task kind. The Agent provides the
//! common framework: task lifecycle, cancellation, event/progress reporting,
//! subprocess isolation, and status persistence. New backends (for example a
//! database or volume plugin) can implement [`Plugin`] without changing the
//! Agent control plane.

use std::error::Error;

use crate::agent::mount::{run_mount_task, run_unmount_task};
use crate::agent::runtime::{run_backup_task, run_index_task, run_restore_task, run_scan_task};
use crate::agent::spec::{TaskKind, TaskRequest, TaskStats};
use crate::cancel::CancelToken;
use crate::job::TaskEventHook;

/// Runtime services provided by the Agent to a plugin.
pub struct PluginContext<'a> {
    pub cancel: &'a CancelToken,
    pub events: Option<&'a TaskEventHook>,
}

impl PluginContext<'_> {
    pub fn emit(&self, label: &str, params: serde_json::Value) {
        if let Some(hook) = self.events {
            hook.emit(label, params);
        }
    }
}

/// One executable backend plugin.
pub trait Plugin: Send + Sync {
    /// Stable plugin identifier, e.g. `file-backup`.
    fn id(&self) -> &'static str;
    /// Task kind handled by this plugin.
    fn kind(&self) -> TaskKind;
    /// Execute the task.
    fn run(
        &self,
        request: &TaskRequest,
        context: &PluginContext<'_>,
    ) -> Result<TaskStats, Box<dyn Error>>;
}

/// Built-in file backup plugin.
pub struct FileBackupPlugin;

impl Plugin for FileBackupPlugin {
    fn id(&self) -> &'static str {
        "file-backup"
    }

    fn kind(&self) -> TaskKind {
        TaskKind::Backup
    }

    fn run(
        &self,
        request: &TaskRequest,
        context: &PluginContext<'_>,
    ) -> Result<TaskStats, Box<dyn Error>> {
        let TaskRequest::Backup(spec) = request else {
            return Err("file-backup received a non-backup task".into());
        };
        run_backup_task(spec, context.cancel, context.events)
    }
}

/// Built-in file restore plugin.
pub struct FileRestorePlugin;

impl Plugin for FileRestorePlugin {
    fn id(&self) -> &'static str {
        "file-restore"
    }

    fn kind(&self) -> TaskKind {
        TaskKind::Restore
    }

    fn run(
        &self,
        request: &TaskRequest,
        context: &PluginContext<'_>,
    ) -> Result<TaskStats, Box<dyn Error>> {
        let TaskRequest::Restore(spec) = request else {
            return Err("file-restore received a non-restore task".into());
        };
        run_restore_task(spec, context.cancel, context.events)
    }
}

/// Built-in filesystem scan plugin.
pub struct FileScanPlugin;

impl Plugin for FileScanPlugin {
    fn id(&self) -> &'static str {
        "file-scan"
    }

    fn kind(&self) -> TaskKind {
        TaskKind::Scan
    }

    fn run(
        &self,
        request: &TaskRequest,
        context: &PluginContext<'_>,
    ) -> Result<TaskStats, Box<dyn Error>> {
        let TaskRequest::Scan(spec) = request else {
            return Err("file-scan received a non-scan task".into());
        };
        run_scan_task(spec, context.cancel, context.events)
    }
}

/// Built-in file-set index plugin.
pub struct FileIndexPlugin;

impl Plugin for FileIndexPlugin {
    fn id(&self) -> &'static str {
        "file-index"
    }

    fn kind(&self) -> TaskKind {
        TaskKind::Index
    }

    fn run(
        &self,
        request: &TaskRequest,
        context: &PluginContext<'_>,
    ) -> Result<TaskStats, Box<dyn Error>> {
        let TaskRequest::Index(spec) = request else {
            return Err("file-index received a non-index task".into());
        };
        run_index_task(spec, context.cancel, context.events)
    }
}

/// Built-in live-mount plugin for file-set copies.
pub struct FileMountPlugin;

impl Plugin for FileMountPlugin {
    fn id(&self) -> &'static str {
        "file-mount"
    }

    fn kind(&self) -> TaskKind {
        TaskKind::Mount
    }

    fn run(
        &self,
        request: &TaskRequest,
        context: &PluginContext<'_>,
    ) -> Result<TaskStats, Box<dyn Error>> {
        let TaskRequest::Mount(spec) = request else {
            return Err("file-mount received a non-mount task".into());
        };
        run_mount_task(spec, context.cancel, context.events)
    }
}

/// Built-in live-unmount plugin for file-set copies.
pub struct FileUnmountPlugin;

impl Plugin for FileUnmountPlugin {
    fn id(&self) -> &'static str {
        "file-unmount"
    }

    fn kind(&self) -> TaskKind {
        TaskKind::Unmount
    }

    fn run(
        &self,
        request: &TaskRequest,
        context: &PluginContext<'_>,
    ) -> Result<TaskStats, Box<dyn Error>> {
        let TaskRequest::Unmount(spec) = request else {
            return Err("file-unmount received a non-unmount task".into());
        };
        run_unmount_task(spec, context.cancel, context.events)
    }
}

/// Plugin registry used by the Agent task runtime.
pub struct PluginRegistry {
    plugins: Vec<Box<dyn Plugin>>,
}

impl Default for PluginRegistry {
    fn default() -> Self {
        Self::with_builtins()
    }
}

impl PluginRegistry {
    pub fn with_builtins() -> Self {
        Self {
            plugins: vec![
                Box::new(FileBackupPlugin),
                Box::new(FileRestorePlugin),
                Box::new(FileScanPlugin),
                Box::new(FileMountPlugin),
                Box::new(FileUnmountPlugin),
                Box::new(FileIndexPlugin),
            ],
        }
    }

    pub fn register(&mut self, plugin: Box<dyn Plugin>) {
        self.plugins.push(plugin);
    }

    pub fn get(&self, kind: TaskKind) -> Option<&dyn Plugin> {
        self.plugins
            .iter()
            .find(|plugin| plugin.kind() == kind)
            .map(Box::as_ref)
    }

    pub fn run(
        &self,
        request: &TaskRequest,
        cancel: &CancelToken,
        events: Option<&TaskEventHook>,
    ) -> Result<TaskStats, Box<dyn Error>> {
        let plugin = self
            .get(request.kind())
            .ok_or_else(|| format!("no plugin registered for {:?}", request.kind()))?;
        plugin.run(request, &PluginContext { cancel, events })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_cover_all_task_kinds() {
        let registry = PluginRegistry::with_builtins();
        assert_eq!(registry.get(TaskKind::Backup).unwrap().id(), "file-backup");
        assert_eq!(
            registry.get(TaskKind::Restore).unwrap().id(),
            "file-restore"
        );
        assert_eq!(registry.get(TaskKind::Scan).unwrap().id(), "file-scan");
        assert_eq!(registry.get(TaskKind::Mount).unwrap().id(), "file-mount");
        assert_eq!(
            registry.get(TaskKind::Unmount).unwrap().id(),
            "file-unmount"
        );
        assert_eq!(registry.get(TaskKind::Index).unwrap().id(), "file-index");
    }
}
