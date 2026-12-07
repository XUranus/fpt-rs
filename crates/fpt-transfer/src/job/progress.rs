//! Structured task progress events.

use serde_json::Value;
use std::fmt;
use std::sync::Arc;

/// A callback used by the backup/scan pipeline to publish user-facing events.
///
/// The Agent converts these events into PM job events. Event labels are stable
/// identifiers; parameters are JSON values that the UI can format/i18n.
#[derive(Clone)]
pub struct TaskEventHook {
    inner: Arc<dyn Fn(&str, i32, Value) + Send + Sync>,
}

impl fmt::Debug for TaskEventHook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TaskEventHook")
    }
}

impl TaskEventHook {
    pub fn new<F>(callback: F) -> Self
    where
        F: Fn(&str, i32, Value) + Send + Sync + 'static,
    {
        Self {
            inner: Arc::new(callback),
        }
    }

    pub fn emit(&self, label: &str, params: Value) {
        self.emit_level(label, 0, params);
    }

    /// Emit an event with an explicit severity level.
    /// 0 = success/info, -1 = failure, 1 = warning.
    pub fn emit_level(&self, label: &str, level: i32, params: Value) {
        (self.inner)(label, level, params);
    }
}
