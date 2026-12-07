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
    inner: Arc<dyn Fn(&str, Value) + Send + Sync>,
}

impl fmt::Debug for TaskEventHook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TaskEventHook")
    }
}

impl TaskEventHook {
    pub fn new<F>(callback: F) -> Self
    where
        F: Fn(&str, Value) + Send + Sync + 'static,
    {
        Self {
            inner: Arc::new(callback),
        }
    }

    pub fn emit(&self, label: &str, params: Value) {
        (self.inner)(label, params);
    }
}
