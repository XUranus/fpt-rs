pub mod agent;
pub mod audit;
pub mod auth;
pub mod backup;
pub mod cancel;
pub mod cli;
pub mod config_file;
pub mod core;
pub mod failure;
pub mod frame;
pub mod fsm;
pub mod local;
pub mod logging;
#[cfg(feature = "sqlite")]
pub mod pm;
pub use utility::path_util;
pub mod scanner;
pub mod server;
pub mod tls;
pub mod utility;

#[cfg(feature = "nfs")]
pub mod nfs;

#[cfg(feature = "smb")]
pub mod smb;

/// Backward-compatible alias for the old `native` module.
pub mod native {
    pub use crate::local::*;
}
