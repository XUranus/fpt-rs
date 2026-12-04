//! Fpt public library surface.
//!
//! The implementation lives in workspace crates (`fpt-core`, `fpt-scanner`,
//! `fpt-transfer`, `fpt-service`). This crate re-exports those modules for the
//! binaries and for backward compatibility with existing import paths.

pub mod cli;
pub use fpt_transfer::core;
pub use fpt_scanner::scanner;

pub use fpt_core::{cancel, failure, logging, path_util, retry, utility};
pub use fpt_service::{
    agent, audit, auth, config_file, protect_manager, server, storage, tls,
};
pub use fpt_transfer::{backup, job, local};

#[cfg(feature = "nfs")]
pub use fpt_transfer::nfs;
#[cfg(feature = "smb")]
pub use fpt_transfer::smb;

/// Backward-compatible alias for the old `frame` module.
pub mod frame {
    pub use crate::job::*;
}

/// Backward-compatible alias for the old `fsm` module.
pub mod fsm {
    pub use crate::storage::*;
}

/// Backward-compatible alias for the old `native` module.
pub mod native {
    pub use crate::local::*;
}

/// Backward-compatible alias for the old `pm` module.
#[cfg(feature = "sqlite")]
pub mod pm {
    pub use crate::protect_manager::*;
}
