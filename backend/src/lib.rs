pub mod ai;
pub mod audit;
pub mod auth;
pub mod bank;
pub mod config;
pub mod crypto;
pub mod db;
pub mod error;
pub mod gateway;
pub mod http_app;
pub mod logging;
pub mod mcp;
pub mod routers;
pub mod settings_registry;
pub mod state;
pub mod storage;

pub use audit::{record_audit_log, AuditActorType, AuditLogEntry};
pub use auth::{
    authenticate_request, authorize_project_access, extract_bearer_token, resolve_project,
    validate_project_code, AuthPrincipal, AuthenticatedProjectToken, AuthenticatedUser,
    AuthenticatedUserToken, ProjectAccess, ProjectRecord, ProjectRole, TokenScope,
    RESERVED_PROJECT_CODES,
};
pub use http_app::{handle_incoming_request, SimMockHttpService, MAX_JSON_BODY_BYTES};
pub use logging::init_tracing;
pub use state::AppState;
