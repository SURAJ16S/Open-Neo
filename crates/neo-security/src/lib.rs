//! neo-security: the safety layer every tool call passes through (master plan §13, §22).

pub mod audit;
pub mod policy;
pub mod untrusted;

pub use audit::{AuditEntry, AuditError, AuditLog, NewAuditEntry};
pub use policy::{Decision, PermissionPolicy};
pub use untrusted::wrap_untrusted;
