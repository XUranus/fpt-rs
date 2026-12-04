//! ProtectManager persistence and scheduling primitives.

mod model;
mod store;

pub use model::{
    CreateHost, CreateProtection, CreateSla, Host, JobRecord, Protection, Sla, UpdateHost, UpdateProtection,
    UpdateSla,
};
pub use store::{PmError, PmStore};
