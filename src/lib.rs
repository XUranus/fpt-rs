pub mod agent;
pub mod audit;
pub mod auth;
pub mod cli;
pub mod config_file;
pub mod core;
pub use fpt_transfer::{backup, job, local};
pub use fpt_core::logging;
pub use fpt_core::{cancel, failure, retry, utility};
pub use fpt_core::path_util;
/// Backward-compatible alias for the old `frame` module.
pub mod frame {
    pub use crate::job::*;
}
#[cfg(feature = "sqlite")]
pub mod protect_manager;
#[cfg(feature = "sqlite")]
/// Backward-compatible alias for the old `pm` module.
pub mod pm {
    pub use crate::protect_manager::*;
}
pub mod scanner;
pub mod storage;
/// Backward-compatible alias for the old `fsm` module.
pub mod fsm {
    pub use crate::storage::*;
}
pub mod server;
pub mod tls;



/// Backward-compatible alias for the old `native` module.
pub mod native {
    pub use crate::local::*;
}

#[cfg(feature = "nfs")]
pub use fpt_transfer::nfs;
#[cfg(feature = "smb")]
pub use fpt_transfer::smb;
