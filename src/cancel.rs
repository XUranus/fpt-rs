//! Cooperative task cancellation.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

static GLOBAL: LazyLock<Mutex<Option<CancelToken>>> = LazyLock::new(|| Mutex::new(None));

/// Install a process-wide token used by async AIO pipelines.
pub fn install_global(token: CancelToken) {
    *GLOBAL.lock().unwrap_or_else(|p| p.into_inner()) = Some(token);
}

pub fn global() -> CancelToken {
    GLOBAL
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .unwrap_or_default()
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    pub fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.0)
    }
}

/// Sets an atomic flag when dropped, so a panicking job still marks itself done.
pub(crate) struct TerminateGuard(pub(crate) std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Drop for TerminateGuard {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}
