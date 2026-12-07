pub mod audit;
pub mod auth;
pub mod config;
pub mod crypto;
pub mod db;
pub mod error;
pub mod http_app;

pub use audit::{record_audit_log, AuditActorType, AuditLogEntry};
pub use auth::{
    authenticate_request, authorize_project_access, extract_bearer_token, resolve_project,
    validate_project_code, AuthPrincipal, AuthenticatedProjectToken, AuthenticatedUser,
    ProjectAccess, ProjectRecord, ProjectRole, TokenScope, RESERVED_PROJECT_CODES,
};
