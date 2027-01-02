use std::fmt;
use std::str::FromStr;
use std::sync::OnceLock;

use chrono::{DateTime, Utc};
use http::header::AUTHORIZATION;
use http::HeaderMap;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::crypto::{self, PROJECT_TOKEN_PREFIX, USER_TOKEN_PREFIX};
use crate::error::ServerError;

/// System-reserved project codes that conflict with platform API or gateway namespaces.
pub const RESERVED_PROJECT_CODES: &[&str] = &[
    "api",
    "auth",
    "health",
    "mock",
    "assets",
    "admin",
    "system",
    "users",
    "projects",
    "settings",
    "audit-logs",
    "metrics",
    "mcp",
];

/// Hierarchical project RBAC role (`viewer < member < admin < owner`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum ProjectRole {
    Viewer = 1,
    Member = 2,
    Admin = 3,
    Owner = 4,
}

impl ProjectRole {
    /// Returns the canonical lowercase database representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Member => "member",
            Self::Admin => "admin",
            Self::Owner => "owner",
        }
    }

    /// Returns `true` if `self` satisfies or exceeds `required`.
    #[must_use]
    pub fn has_at_least(self, required: Self) -> bool {
        self >= required
    }
}

impl fmt::Display for ProjectRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ProjectRole {
    type Err = ServerError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "viewer" => Ok(Self::Viewer),
            "member" => Ok(Self::Member),
            "admin" => Ok(Self::Admin),
            "owner" => Ok(Self::Owner),
            _ => Err(ServerError::validation_failed(
                "无效的项目成员角色（仅支持 viewer、member、admin、owner）",
                "Invalid project role (must be one of viewer, member, admin, owner)",
            )),
        }
    }
}

/// Scopes permitted for `smp_` project service tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TokenScope {
    Read,
    Write,
}

impl TokenScope {
    /// Returns the canonical lowercase database representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
        }
    }

    /// Maximum project role ceiling granted by this token scope (never reaches `Admin` or `Owner`).
    #[must_use]
    pub const fn max_project_role(self) -> ProjectRole {
        match self {
            Self::Read => ProjectRole::Viewer,
            Self::Write => ProjectRole::Member,
        }
    }
}

impl fmt::Display for TokenScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TokenScope {
    type Err = ServerError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "read" => Ok(Self::Read),
            "write" => Ok(Self::Write),
            _ => Err(ServerError::validation_failed(
                "无效的项目令牌作用域（仅支持 read 或 write）",
                "Invalid token scope (must be read or write)",
            )),
        }
    }
}

/// Authenticated interactive platform user resolved from a verified JWT and DB state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuthenticatedUser {
    pub user_id: Uuid,
    pub username: String,
    pub display_name: Option<String>,
    pub is_super_admin: bool,
    pub must_change_password: bool,
    pub token_version: i32,
}

/// Authenticated project service token resolved from `smp_` SHA-256 lookup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuthenticatedProjectToken {
    pub token_id: Uuid,
    pub project_id: Uuid,
    pub name: String,
    pub token_prefix: String,
    pub scope: TokenScope,
}

/// Authenticated revocable user token (`smu_`) resolved via SHA-256 lookup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuthenticatedUserToken {
    pub token_id: Uuid,
    pub name: String,
    pub token_prefix: String,
    pub expires_at: Option<DateTime<Utc>>,
}

/// Three-track authenticated caller principal (JWT user session, revocable `smu_` user token, or `smp_` project token).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthPrincipal {
    UserJwt(AuthenticatedUser),
    UserToken {
        user: AuthenticatedUser,
        token: AuthenticatedUserToken,
    },
    ProjectToken(AuthenticatedProjectToken),
}

impl AuthPrincipal {
    #[must_use]
    pub const fn is_super_admin(&self) -> bool {
        match self {
            Self::UserJwt(u) | Self::UserToken { user: u, .. } => u.is_super_admin,
            Self::ProjectToken(_) => false,
        }
    }

    /// Returns `true` only for interactive JWT sessions owned by a platform super administrator.
    /// `smu_` user tokens and `smp_` project tokens never inherit platform super-admin privileges.
    #[must_use]
    pub const fn is_platform_super_admin(&self) -> bool {
        match self {
            Self::UserJwt(u) => u.is_super_admin,
            Self::UserToken { .. } | Self::ProjectToken(_) => false,
        }
    }

    #[must_use]
    pub const fn as_user(&self) -> Option<&AuthenticatedUser> {
        match self {
            Self::UserJwt(u) | Self::UserToken { user: u, .. } => Some(u),
            Self::ProjectToken(_) => None,
        }
    }

    #[must_use]
    pub const fn as_user_jwt(&self) -> Option<&AuthenticatedUser> {
        match self {
            Self::UserJwt(u) => Some(u),
            Self::UserToken { .. } | Self::ProjectToken(_) => None,
        }
    }

    #[must_use]
    pub const fn as_project_token(&self) -> Option<&AuthenticatedProjectToken> {
        match self {
            Self::UserJwt(_) | Self::UserToken { .. } => None,
            Self::ProjectToken(t) => Some(t),
        }
    }

    /// Ensures the caller authenticated as a human user (JWT or `smu_`; rejects `smp_` service tokens with 403).
    pub fn require_user_auth(&self) -> Result<&AuthenticatedUser, ServerError> {
        self.as_user().ok_or_else(|| {
            ServerError::forbidden(
                "此接口仅允许用户登录会话或用户令牌 (smu_) 访问，不支持项目令牌 (smp_)",
                "This endpoint requires a user session or user token (smu_) and does not accept project tokens (smp_)",
            )
        })
    }

    /// Ensures the caller authenticated as a human user (alias for [`Self::require_user_auth`]).
    pub fn require_user(&self) -> Result<&AuthenticatedUser, ServerError> {
        self.require_user_auth()
    }

    /// Ensures the caller authenticated via an interactive browser JWT session (rejects `smu_` and `smp_` with 403).
    pub fn require_user_jwt(&self) -> Result<&AuthenticatedUser, ServerError> {
        self.as_user_jwt().ok_or_else(|| {
            ServerError::forbidden(
                "此接口仅允许浏览器登录会话 (JWT) 访问，不支持令牌访问",
                "This endpoint requires an interactive JWT session and does not accept bearer tokens",
            )
        })
    }

    /// Ensures the caller is a platform `super_admin` authenticated via interactive JWT session.
    pub fn require_super_admin(&self) -> Result<&AuthenticatedUser, ServerError> {
        let user = self.require_user_jwt()?;
        if !self.is_platform_super_admin() {
            return Err(ServerError::forbidden(
                "需要超级管理员权限",
                "Super administrator privileges required",
            ));
        }
        Ok(user)
    }

    #[must_use]
    pub const fn actor_id(&self) -> Uuid {
        match self {
            Self::UserJwt(u) | Self::UserToken { user: u, .. } => u.user_id,
            Self::ProjectToken(t) => t.token_id,
        }
    }

    #[must_use]
    pub fn actor_label(&self) -> String {
        match self {
            Self::UserJwt(u) => u.username.clone(),
            Self::UserToken { user, token } => format!("{} ({})", user.username, token.token_prefix),
            Self::ProjectToken(t) => format!("token:{}", t.token_prefix),
        }
    }
}

/// Canonical project record loaded from `simmock_projects`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, FromRow)]
pub struct ProjectRecord {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub description: String,
    pub faker_locale: String,
    pub base_path: String,
    pub default_port: i32,
    pub global_headers: Value,
    pub cors_origins: Option<Value>,
    pub upstream_proxy: Option<Value>,
    pub default_datasource_id: Option<Uuid>,
    pub owner_id: Uuid,
    pub is_public: bool,
    pub is_disabled: bool,
    pub record_misses: bool,
    pub log_retention_days: Option<i32>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Verified authorization context returned by [`authorize_project_access`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectAccess {
    pub project: ProjectRecord,
    pub principal: AuthPrincipal,
    pub effective_role: ProjectRole,
    pub via_public_read: bool,
    pub via_super_admin: bool,
}

#[derive(Debug, FromRow)]
struct UserAuthRow {
    id: Uuid,
    username: String,
    display_name: Option<String>,
    is_super_admin: bool,
    is_disabled: bool,
    must_change_password: bool,
    token_version: i32,
}

#[derive(Debug, FromRow)]
struct TokenAuthRow {
    token_id: Uuid,
    project_id: Uuid,
    name: String,
    token_prefix: String,
    scopes: String,
    expires_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
    project_is_disabled: bool,
}

#[derive(Debug, FromRow)]
struct UserTokenAuthRow {
    token_id: Uuid,
    token_name: String,
    token_prefix: String,
    expires_at: Option<DateTime<Utc>>,
    last_used_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
    user_id: Uuid,
    username: String,
    display_name: Option<String>,
    is_super_admin: bool,
    is_disabled: bool,
    must_change_password: bool,
    token_version: i32,
}

/// Extracts a Bearer credential from `Authorization` header (case-insensitive `Bearer ` scheme).
pub fn extract_bearer_token(headers: &HeaderMap) -> Result<&str, ServerError> {
    let mut values = headers.get_all(AUTHORIZATION).iter();
    let first = values.next().ok_or_else(ServerError::auth_required)?;
    if values.next().is_some() {
        return Err(ServerError::auth_required());
    }

    let raw = first
        .to_str()
        .map_err(|_| ServerError::auth_required())?
        .trim();

    let scheme = raw.get(..6).ok_or_else(ServerError::auth_required)?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return Err(ServerError::auth_required());
    }

    let rest = raw.get(6..).ok_or_else(ServerError::auth_required)?;
    if !rest.starts_with(char::is_whitespace) {
        return Err(ServerError::auth_required());
    }

    let token = rest.trim();
    if token.is_empty() {
        return Err(ServerError::auth_required());
    }

    Ok(token)
}

/// Authenticates an incoming HTTP request using either an `smp_` project token or an HS256 JWT.
pub async fn authenticate_request(
    pool: &PgPool,
    jwt_secret: &str,
    headers: &HeaderMap,
) -> Result<AuthPrincipal, ServerError> {
    let credential = extract_bearer_token(headers)?;

    if credential.starts_with(PROJECT_TOKEN_PREFIX) {
        let token_hash = crypto::hash_token_sha256(credential);
        let row = sqlx::query_as::<_, TokenAuthRow>(
            r#"
            SELECT
                t.id AS token_id,
                t.project_id,
                t.name,
                t.token_prefix,
                t.scopes,
                t.expires_at,
                t.revoked_at,
                p.is_disabled AS project_is_disabled
            FROM simmock_project_tokens t
            JOIN simmock_projects p ON p.id = t.project_id
            WHERE t.token_hash = $1
            "#,
        )
        .bind(&token_hash)
        .fetch_optional(pool)
        .await?
        .ok_or_else(ServerError::token_invalid)?;

        if row.revoked_at.is_some() {
            return Err(ServerError::token_invalid());
        }
        if row.expires_at.is_some_and(|exp| exp <= Utc::now()) {
            return Err(ServerError::token_invalid());
        }
        if row.project_is_disabled {
            return Err(ServerError::forbidden(
                "所属项目已被禁用",
                "Project associated with this token is disabled",
            ));
        }

        let scope = TokenScope::from_str(&row.scopes).map_err(|_| ServerError::token_invalid())?;
        return Ok(AuthPrincipal::ProjectToken(AuthenticatedProjectToken {
            token_id: row.token_id,
            project_id: row.project_id,
            name: row.name,
            token_prefix: row.token_prefix,
            scope,
        }));
    }

    if credential.starts_with(USER_TOKEN_PREFIX) {
        let token_hash = crypto::hash_token_sha256(credential);
        let row = sqlx::query_as::<_, UserTokenAuthRow>(
            r#"
            SELECT
                t.id AS token_id,
                t.name AS token_name,
                t.token_prefix,
                t.expires_at,
                t.last_used_at,
                t.revoked_at,
                u.id AS user_id,
                u.username,
                u.display_name,
                u.is_super_admin,
                u.is_disabled,
                u.must_change_password,
                u.token_version
            FROM simmock_user_tokens t
            JOIN simmock_users u ON u.id = t.user_id
            WHERE t.token_hash = $1
            "#,
        )
        .bind(&token_hash)
        .fetch_optional(pool)
        .await?
        .ok_or_else(ServerError::user_token_invalid)?;

        let now = Utc::now();
        if row.revoked_at.is_some()
            || row.expires_at.is_some_and(|exp| exp <= now)
            || row.is_disabled
            || row.must_change_password
        {
            return Err(ServerError::user_token_invalid());
        }

        // Throttled best-effort `last_used_at` update so minor writes never fail valid reads.
        let should_touch = row
            .last_used_at
            .is_none_or(|ts| now - ts >= chrono::Duration::seconds(60));
        if should_touch {
            if let Err(err) = sqlx::query(
                r#"
                UPDATE simmock_user_tokens
                SET last_used_at = NOW()
                WHERE id = $1
                  AND (last_used_at IS NULL OR last_used_at < NOW() - INTERVAL '60 seconds')
                "#,
            )
            .bind(row.token_id)
            .execute(pool)
            .await
            {
                tracing::warn!(
                    token_id = %row.token_id,
                    "Failed to update smu_ token last_used_at: {}",
                    err
                );
            }
        }

        return Ok(AuthPrincipal::UserToken {
            user: AuthenticatedUser {
                user_id: row.user_id,
                username: row.username,
                display_name: row.display_name,
                is_super_admin: row.is_super_admin,
                must_change_password: row.must_change_password,
                token_version: row.token_version,
            },
            token: AuthenticatedUserToken {
                token_id: row.token_id,
                name: row.token_name,
                token_prefix: row.token_prefix,
                expires_at: row.expires_at,
            },
        });
    }

    let claims = crypto::verify_jwt(jwt_secret, credential)?;
    let user = sqlx::query_as::<_, UserAuthRow>(
        r#"
        SELECT
            id,
            username,
            display_name,
            is_super_admin,
            is_disabled,
            must_change_password,
            token_version
        FROM simmock_users
        WHERE id = $1
        "#,
    )
    .bind(claims.sub)
    .fetch_optional(pool)
    .await?
    .ok_or_else(ServerError::jwt_invalid)?;

    if user.is_disabled {
        return Err(ServerError::user_disabled());
    }
    if user.token_version != claims.token_version {
        return Err(ServerError::session_revoked());
    }

    Ok(AuthPrincipal::UserJwt(AuthenticatedUser {
        user_id: user.id,
        username: user.username,
        display_name: user.display_name,
        is_super_admin: user.is_super_admin,
        must_change_password: user.must_change_password,
        token_version: user.token_version,
    }))
}

fn project_code_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z0-9][a-z0-9_-]{1,62}$").ok())
        .as_ref()
}

/// Validates a project `code` against format (`^[a-z0-9][a-z0-9_-]{1,62}$`) and reserved keywords.
pub fn validate_project_code(code: &str) -> Result<(), ServerError> {
    let lower = code.to_ascii_lowercase();
    if RESERVED_PROJECT_CODES.contains(&lower.as_str()) {
        return Err(ServerError::reserved_project_code(code));
    }

    let re = project_code_regex().ok_or_else(ServerError::internal_error)?;
    if !re.is_match(code) {
        return Err(ServerError::validation_failed(
            "项目编码格式无效（需以小写字母或数字开头，长度 2~63，仅含小写字母、数字、下划线或连字符）",
            "Invalid project code (must match ^[a-z0-9][a-z0-9_-]{1,62}$)",
        ));
    }

    Ok(())
}

/// Resolves a project by either its UUID or its unique `code`.
pub async fn resolve_project(pool: &PgPool, project_ref: &str) -> Result<ProjectRecord, ServerError> {
    let trimmed = project_ref.trim();
    if trimmed.is_empty() {
        return Err(ServerError::not_found("项目不存在", "Project not found"));
    }

    let project = if let Ok(project_id) = Uuid::parse_str(trimmed) {
        sqlx::query_as::<_, ProjectRecord>(
            r#"
            SELECT
                id, code, name, description, faker_locale, base_path, default_port,
                global_headers, cors_origins, upstream_proxy, default_datasource_id,
                owner_id, is_public, is_disabled, record_misses, log_retention_days,
                created_at, updated_at
            FROM simmock_projects
            WHERE id = $1
            "#,
        )
        .bind(project_id)
        .fetch_optional(pool)
        .await?
    } else {
        sqlx::query_as::<_, ProjectRecord>(
            r#"
            SELECT
                id, code, name, description, faker_locale, base_path, default_port,
                global_headers, cors_origins, upstream_proxy, default_datasource_id,
                owner_id, is_public, is_disabled, record_misses, log_retention_days,
                created_at, updated_at
            FROM simmock_projects
            WHERE code = $1
            "#,
        )
        .bind(trimmed)
        .fetch_optional(pool)
        .await?
    };

    project.ok_or_else(|| ServerError::not_found("项目不存在", "Project not found"))
}

/// Enforces project RBAC, disabled-project protection, public read-only access, and `smp_` token isolation.
pub async fn authorize_project_access(
    pool: &PgPool,
    principal: &AuthPrincipal,
    project: &ProjectRecord,
    required_role: ProjectRole,
) -> Result<ProjectAccess, ServerError> {
    match principal {
        AuthPrincipal::ProjectToken(token) => {
            if token.project_id != project.id {
                return Err(ServerError::not_found("项目不存在", "Project not found"));
            }

            if project.is_disabled {
                return Err(ServerError::forbidden(
                    "该项目已被禁用，仅超级管理员可访问",
                    "Project is disabled; only super administrators may access it",
                ));
            }

            let effective_role = token.scope.max_project_role();
            if !effective_role.has_at_least(required_role) {
                return Err(ServerError::forbidden(
                    "项目令牌作用域权限不足",
                    "Project token scope does not permit this operation",
                ));
            }

            Ok(ProjectAccess {
                project: project.clone(),
                principal: principal.clone(),
                effective_role,
                via_public_read: false,
                via_super_admin: false,
            })
        }
        AuthPrincipal::UserJwt(user) | AuthPrincipal::UserToken { user, .. } => {
            if principal.is_platform_super_admin() {
                return Ok(ProjectAccess {
                    project: project.clone(),
                    principal: principal.clone(),
                    effective_role: ProjectRole::Owner,
                    via_public_read: false,
                    via_super_admin: true,
                });
            }

            let role_str: Option<String> = sqlx::query_scalar(
                r#"
                SELECT role
                FROM simmock_project_members
                WHERE project_id = $1 AND user_id = $2
                "#,
            )
            .bind(project.id)
            .bind(user.user_id)
            .fetch_optional(pool)
            .await?;

            if let Some(raw_role) = role_str {
                if project.is_disabled {
                    return Err(ServerError::forbidden(
                        "该项目已被禁用，仅超级管理员可访问",
                        "Project is disabled; only super administrators may access it",
                    ));
                }
                let member_role = ProjectRole::from_str(&raw_role)?;
                if member_role.has_at_least(required_role) {
                    return Ok(ProjectAccess {
                        project: project.clone(),
                        principal: principal.clone(),
                        effective_role: member_role,
                        via_public_read: false,
                        via_super_admin: false,
                    });
                }
                return Err(ServerError::forbidden(
                    "当前项目成员角色权限不足",
                    "Project membership role is insufficient for this operation",
                ));
            }

            if !project.is_public {
                return Err(ServerError::not_found("项目不存在", "Project not found"));
            }

            if project.is_disabled {
                return Err(ServerError::forbidden(
                    "该项目已被禁用，仅超级管理员可访问",
                    "Project is disabled; only super administrators may access it",
                ));
            }

            if required_role == ProjectRole::Viewer {
                return Ok(ProjectAccess {
                    project: project.clone(),
                    principal: principal.clone(),
                    effective_role: ProjectRole::Viewer,
                    via_public_read: true,
                    via_super_admin: false,
                });
            }

            Err(ServerError::forbidden(
                "无权访问该项目",
                "You do not have permission to access this project",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderValue;

    #[test]
    fn project_role_hierarchy_ordering() {
        assert!(ProjectRole::Viewer < ProjectRole::Member);
        assert!(ProjectRole::Member < ProjectRole::Admin);
        assert!(ProjectRole::Admin < ProjectRole::Owner);

        assert!(ProjectRole::Admin.has_at_least(ProjectRole::Member));
        assert!(!ProjectRole::Member.has_at_least(ProjectRole::Admin));
        assert_eq!(ProjectRole::from_str("ADMIN").unwrap(), ProjectRole::Admin);
        assert!(ProjectRole::from_str("root").is_err());
    }

    #[test]
    fn token_scope_never_escalates_to_governance() {
        assert_eq!(TokenScope::Read.max_project_role(), ProjectRole::Viewer);
        assert_eq!(TokenScope::Write.max_project_role(), ProjectRole::Member);
        assert!(!TokenScope::Write.max_project_role().has_at_least(ProjectRole::Admin));
        assert!(!TokenScope::Write.max_project_role().has_at_least(ProjectRole::Owner));
    }

    #[test]
    fn extract_bearer_token_handles_case_and_rejects_malformed() {
        let mut h = HeaderMap::new();
        assert_eq!(
            extract_bearer_token(&h).unwrap_err().code,
            "server.auth_required"
        );

        h.insert(AUTHORIZATION, HeaderValue::from_static("bearer  abc.def.ghi "));
        assert_eq!(extract_bearer_token(&h).unwrap(), "abc.def.ghi");

        h.insert(AUTHORIZATION, HeaderValue::from_static("BEARER smp_12345"));
        assert_eq!(extract_bearer_token(&h).unwrap(), "smp_12345");

        h.insert(AUTHORIZATION, HeaderValue::from_static("Basic dXNlcjpwYXNz"));
        assert_eq!(
            extract_bearer_token(&h).unwrap_err().code,
            "server.auth_required"
        );

        h.insert(AUTHORIZATION, HeaderValue::from_static("Bearer   "));
        assert_eq!(
            extract_bearer_token(&h).unwrap_err().code,
            "server.auth_required"
        );

        h.insert(AUTHORIZATION, HeaderValue::from_static("Bearertoken"));
        assert_eq!(
            extract_bearer_token(&h).unwrap_err().code,
            "server.auth_required"
        );

        h.insert(AUTHORIZATION, HeaderValue::from_static("Bearer token1"));
        h.append(AUTHORIZATION, HeaderValue::from_static("Bearer token2"));
        assert_eq!(
            extract_bearer_token(&h).unwrap_err().code,
            "server.auth_required"
        );
    }

    #[test]
    fn validate_project_code_enforces_regex_and_reserved_words() {
        assert!(validate_project_code("my-demo_01").is_ok());
        assert!(validate_project_code("ab").is_ok());
        assert!(validate_project_code("api-gateway").is_ok());

        for reserved in RESERVED_PROJECT_CODES {
            let err = validate_project_code(reserved).unwrap_err();
            assert_eq!(err.code, "server.reserved_project_code", "failed on {reserved}");
        }

        for invalid in ["", "a", "-bad", "_bad", "Upper", "has space", "a/b"] {
            let err = validate_project_code(invalid).unwrap_err();
            assert_eq!(err.code, "server.validation_failed", "failed on {invalid}");
        }
    }
}
