//! ProtectManager persistence and scheduling primitives.

mod model;
mod store;
mod validation;

pub use model::{
    CopyIndexRecord, CreateHost, CreateProtection, CreateSla, CreateUser, Host, JobEvent,
    JobRecord, Protection, Sla, UpdateHost, UpdateProtection, UpdateSla, UpdateUser, User,
};
pub use store::{PmError, PmStore};
pub use validation::{validate_backup_inputs, validate_backup_paths};
