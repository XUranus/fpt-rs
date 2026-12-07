---
title: Plugins
description: Agent-side backend plugins for backup, restore, and future data sources
---

# Plugins

An Agent plugin is the backend that performs the real work for a task. The
Agent owns the common task framework:

1. receive and persist the task;
2. start/stop the worker process and handle cancellation;
3. run prerequisite tasks;
4. decompose work into subtasks;
5. execute subtasks through the plugin;
6. run post-processing and report final status;
7. forward structured events and progress to ProtectManager.

Current built-in plugins:

| Plugin | Task kind | Backend |
|---|---|---|
| `file-backup` | backup | File/directory backup engine |
| `file-restore` | restore | File/directory restore engine |
| `file-scan` | scan | Filesystem scanner |

The Rust boundary is `fpt_service::agent::Plugin`. A plugin receives a
`PluginContext` with the cancellation token and the event hook used to report
labels and parameters to ProtectManager.

```rust
pub trait Plugin: Send + Sync {
    fn id(&self) -> &'static str;
    fn kind(&self) -> TaskKind;
    fn run(
        &self,
        request: &TaskRequest,
        context: &PluginContext<'_>,
    ) -> Result<TaskStats, Box<dyn Error>>;
}
```

Future plugins such as `DatabaseBackupPlugin` and `VolumeBackupPlugin` can be
registered in `PluginRegistry` without changing the Agent control plane, task
scheduler, or ProtectManager API. The plugin reports progress through the same
`TaskEventHook` used by the built-in file plugin.
