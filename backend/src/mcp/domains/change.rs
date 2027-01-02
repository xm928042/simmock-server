//! Transactional two-phase MCP change engine (`change_plan`, `change_apply`, `change_undo`).
//!
//! Security & correctness invariants:
//! - Server `confirm_token` is a **TOCTOU/optimistic-lock ticket** (NOT human prompt-injection approval).
//! - Zero super-admin override on MCP writes: `smu_` callers must hold an explicit
//!   `simmock_project_members` row with role `member`, `admin`, or `owner`.
//! - `smp_` callers require `TokenScope::Write`, are locked to their single bound project,
//!   and are forbidden from `CreateProject` / `DeleteProject`.
//! - `change_apply` and `change_undo` write encrypted before/after snapshots into
//!   `simmock_audit_logs` inside the **exact same PostgreSQL transaction**, then invalidate
//!   `state.gateway_cache` strictly after commit.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use simmock_protocol::mcp::{
    scan_forbidden_secrets, scan_operation_secrets, validate_operation_graph, ChangeApplyRequest,
    ChangeApplyResult, ChangePlanRequest, ChangePlanResult, ChangeUndoRequest, ChangeUndoResult,
    McpCallMeta, McpErrorPayload, OperationDiffSummary, OperationSpec, PlannedOperation,
    VariableTargetScope,
};
use simmock_protocol::canonical_sha256;
use simmock_template::{OutboundCaller, OutboundContext};
use sqlx::{FromRow, Postgres, Transaction};
use subtle::ConstantTimeEq;
use url::Url;
use uuid::Uuid;

use crate::ai::actions::{generate_confirm_token, CONFIRM_TOKEN_TTL_SECS};
use crate::ai::{sha256_hex, validate_http_url, PrincipalActor};
use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{AuthPrincipal, ProjectRecord, TokenScope};
use crate::mcp::domains::change_ops::{execute_operation_tx, undo_operation_tx};
use crate::mcp::domains::{map_server_err, resolve_writable_project_no_superadmin};
use crate::routers::lock_project_for_update;
use crate::state::AppState;

type HmacSha256 = Hmac<Sha256>;

/// Canonical list of shared `OperationSpec` variants supported on `simmock-server`.
pub const SERVER_SUPPORTED_OPERATIONS: &[&str] = &[
    "create_project",
    "update_project",
    "create_directory",
    "update_directory",
    "delete_directory",
    "create_api",
    "update_api",
    "delete_api",
    "create_example",
    "update_example",
    "delete_example",
    "rollback_example_version",
    "create_bank_operation",
    "update_bank_operation",
    "delete_bank_operation",
    "upsert_variable",
    "delete_variable",
    "register_asset_text_or_url",
    "import_spec",
    "log_to_example",
];

fn op_name(op: &OperationSpec) -> &'static str {
    match op {
        OperationSpec::CreateProject { .. } => "create_project",
        OperationSpec::UpdateProject { .. } => "update_project",
        OperationSpec::CreateDirectory { .. } => "create_directory",
        OperationSpec::UpdateDirectory { .. } => "update_directory",
        OperationSpec::DeleteDirectory { .. } => "delete_directory",
        OperationSpec::CreateApi { .. } => "create_api",
        OperationSpec::UpdateApi { .. } => "update_api",
        OperationSpec::DeleteApi { .. } => "delete_api",
        OperationSpec::CreateExample { .. } => "create_example",
        OperationSpec::UpdateExample { .. } => "update_example",
        OperationSpec::DeleteExample { .. } => "delete_example",
        OperationSpec::RollbackExampleVersion { .. } => "rollback_example_version",
        OperationSpec::CreateBankOperation { .. } => "create_bank_operation",
        OperationSpec::UpdateBankOperation { .. } => "update_bank_operation",
        OperationSpec::DeleteBankOperation { .. } => "delete_bank_operation",
        OperationSpec::UpsertVariable { .. } => "upsert_variable",
        OperationSpec::DeleteVariable { .. } => "delete_variable",
        OperationSpec::RegisterAssetTextOrUrl { .. } => "register_asset_text_or_url",
        OperationSpec::ImportSpec { .. } => "import_spec",
        OperationSpec::LogToExample { .. } => "log_to_example",
        OperationSpec::SaveRewriteRule { .. } => "save_rewrite_rule",
        OperationSpec::DeleteRewriteRule { .. } => "delete_rewrite_rule",
        OperationSpec::CaptureToMock { .. } => "capture_to_mock",
        OperationSpec::SaveScenario { .. } => "save_scenario",
        OperationSpec::SaveLoadPlan { .. } => "save_load_plan",
    }
}

fn op_project_ref(op: &OperationSpec) -> Option<&str> {
    match op {
        OperationSpec::CreateProject { .. } => None,
        OperationSpec::UpdateProject { project_ref, .. }
        | OperationSpec::CreateDirectory { project_ref, .. }
        | OperationSpec::UpdateDirectory { project_ref, .. }
        | OperationSpec::DeleteDirectory { project_ref, .. }
        | OperationSpec::CreateApi { project_ref, .. }
        | OperationSpec::UpdateApi { project_ref, .. }
        | OperationSpec::DeleteApi { project_ref, .. }
        | OperationSpec::CreateExample { project_ref, .. }
        | OperationSpec::UpdateExample { project_ref, .. }
        | OperationSpec::DeleteExample { project_ref, .. }
        | OperationSpec::RollbackExampleVersion { project_ref, .. }
        | OperationSpec::CreateBankOperation { project_ref, .. }
        | OperationSpec::UpdateBankOperation { project_ref, .. }
        | OperationSpec::DeleteBankOperation { project_ref, .. }
        | OperationSpec::UpsertVariable { project_ref, .. }
        | OperationSpec::DeleteVariable { project_ref, .. }
        | OperationSpec::RegisterAssetTextOrUrl { project_ref, .. }
        | OperationSpec::ImportSpec { project_ref, .. }
        | OperationSpec::LogToExample { project_ref, .. } => Some(project_ref.as_str()),
        OperationSpec::SaveRewriteRule { .. }
        | OperationSpec::DeleteRewriteRule { .. }
        | OperationSpec::CaptureToMock { .. }
        | OperationSpec::SaveScenario { .. }
        | OperationSpec::SaveLoadPlan { .. } => None,
    }
}

fn op_target_summary(op: &OperationSpec) -> String {
    match op {
        OperationSpec::CreateProject { code, name, .. } => format!("project:{code} ({name})"),
        OperationSpec::UpdateProject { project_ref, .. } => format!("project:{project_ref}"),
        OperationSpec::CreateDirectory { project_ref, name, .. } => {
            format!("{project_ref}/dir:{name}")
        }
        OperationSpec::UpdateDirectory {
            project_ref,
            directory_id,
            ..
        }
        | OperationSpec::DeleteDirectory {
            project_ref,
            directory_id,
        } => format!("{project_ref}/dir:{directory_id}"),
        OperationSpec::CreateApi { project_ref, spec } => {
            format!("{project_ref}/api:{} {}", spec.method, spec.path)
        }
        OperationSpec::UpdateApi {
            project_ref,
            api_id,
            ..
        }
        | OperationSpec::DeleteApi {
            project_ref,
            api_id,
        } => format!("{project_ref}/api:{api_id}"),
        OperationSpec::CreateExample {
            project_ref,
            api_id,
            spec,
        } => format!("{project_ref}/api:{api_id}/example:{}", spec.name),
        OperationSpec::UpdateExample {
            project_ref,
            example_id,
            ..
        }
        | OperationSpec::DeleteExample {
            project_ref,
            example_id,
        } => format!("{project_ref}/example:{example_id}"),
        OperationSpec::RollbackExampleVersion {
            project_ref,
            example_id,
            version_no,
        } => format!("{project_ref}/example:{example_id}@v{version_no}"),
        OperationSpec::CreateBankOperation { project_ref, spec } => {
            format!("{project_ref}/bank:{}/{}", spec.set_slug, spec.key)
        }
        OperationSpec::UpdateBankOperation {
            project_ref,
            operation_id,
            ..
        }
        | OperationSpec::DeleteBankOperation {
            project_ref,
            operation_id,
        } => format!("{project_ref}/bank_op:{operation_id}"),
        OperationSpec::UpsertVariable {
            project_ref, key, ..
        }
        | OperationSpec::DeleteVariable { project_ref, key, .. } => {
            format!("{project_ref}/var:{key}")
        }
        OperationSpec::RegisterAssetTextOrUrl {
            project_ref, name, ..
        } => format!("{project_ref}/asset:{name}"),
        OperationSpec::ImportSpec {
            project_ref,
            format,
            ..
        } => format!("{project_ref}/import:{format}"),
        OperationSpec::LogToExample {
            project_ref,
            log_id,
            name,
            ..
        } => format!("{project_ref}/log:{log_id}->{name}"),
        other => op_name(other).to_owned(),
    }
}

/// Computes an HMAC-SHA256 authentication tag binding a `confirm_token` ticket to its caller context.
pub fn compute_ticket_mac(
    master_key: &str,
    token_digest: &str,
    plan_id: Uuid,
    actor_type: &str,
    actor_id: Uuid,
    session_id: Option<&str>,
) -> String {
    let mut mac = HmacSha256::new_from_slice(master_key.as_bytes())
        .expect("HMAC-SHA256 accepts keys of any length");
    let msg = format!(
        "mcp_ticket:{token_digest}:{plan_id}:{actor_type}:{actor_id}:{}",
        session_id.unwrap_or("")
    );
    mac.update(msg.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Constant-time verification of a ticket HMAC tag.
#[must_use]
pub fn verify_ticket_mac(expected: &str, actual: &str) -> bool {
    expected.as_bytes().ct_eq(actual.as_bytes()).into()
}

fn secret_forbidden_err(zh: impl Into<String>, en: impl Into<String>) -> Box<McpErrorPayload> {
    Box::new(McpErrorPayload::new("mcp.secret_forbidden", zh, en, false))
}

fn confirm_token_invalid_err(zh: impl Into<String>, en: impl Into<String>) -> Box<McpErrorPayload> {
    Box::new(McpErrorPayload::new(
        "mcp.confirm_token_invalid",
        zh,
        en,
        false,
    ))
}

fn conflict_digest_err() -> Box<McpErrorPayload> {
    Box::new(McpErrorPayload::new(
        "mcp.conflict_digest",
        "目标资源在预演后已被修改，请重新调用 change_plan 生成新摘要",
        "Target state changed after change_plan; re-plan before applying",
        true,
    ))
}

/// Validates plan-level authorization, secret rules, destructive flag, and server-supported ops.
pub async fn validate_plan_operations(
    state: &AppState,
    principal: &AuthPrincipal,
    ops: &[PlannedOperation],
) -> Result<HashMap<String, ProjectRecord>, Box<McpErrorPayload>> {
    validate_operation_graph(ops)?;

    let mut project_map: HashMap<String, ProjectRecord> = HashMap::new();

    for item in ops {
        let violations = scan_operation_secrets(&item.op);
        if !violations.is_empty() {
            let msg_en = violations
                .iter()
                .map(|v| format!("{}: {}", v.path, v.message_en))
                .collect::<Vec<_>>()
                .join("; ");
            return Err(secret_forbidden_err(
                format!("步骤 '{}' 检测到禁止写入的明文密钥或敏感字面量", item.step_key),
                format!("Step '{}' contains forbidden plaintext secret: {msg_en}", item.step_key),
            ));
        }

        // Reject desktop-only variants cleanly on server.
        if matches!(
            item.op,
            OperationSpec::SaveRewriteRule { .. }
                | OperationSpec::DeleteRewriteRule { .. }
                | OperationSpec::CaptureToMock { .. }
                | OperationSpec::SaveScenario { .. }
                | OperationSpec::SaveLoadPlan { .. }
        ) {
            return Err(Box::new(McpErrorPayload::tool_not_available(op_name(&item.op))));
        }

        // Gate destructive operations behind SIMMOCK_MCP_ALLOW_DESTRUCTIVE_WRITES.
        if item.op.is_destructive() && !state.config.mcp_allow_destructive_writes {
            return Err(Box::new(
                McpErrorPayload::forbidden_scope(
                    format!(
                        "操作 '{}' 属于破坏性或批量覆盖变更，服务端当前已禁用 (SIMMOCK_MCP_ALLOW_DESTRUCTIVE_WRITES=false)",
                        op_name(&item.op)
                    ),
                    format!(
                        "Destructive or bulk-overwrite operation '{}' is blocked (SIMMOCK_MCP_ALLOW_DESTRUCTIVE_WRITES=false)",
                        op_name(&item.op)
                    ),
                )
                .with_hint("Enable SIMMOCK_MCP_ALLOW_DESTRUCTIVE_WRITES=true on server to permit destructive MCP operations."),
            ));
        }

        match &item.op {
            OperationSpec::CreateProject { code, name, .. } => {
                if let AuthPrincipal::ProjectToken(_) = principal {
                    return Err(Box::new(McpErrorPayload::forbidden_scope(
                        "项目服务令牌 (smp_) 禁止创建新项目",
                        "Project service tokens (smp_) cannot execute create_project",
                    )));
                }
                crate::auth::validate_project_code(code).map_err(map_server_err)?;
                if name.trim().is_empty() {
                    return Err(Box::new(McpErrorPayload::invalid_request(
                        "create_project requires non-empty name",
                    )));
                }
            }
            OperationSpec::UpsertVariable {
                project_ref,
                scope,
                key,
                value,
                ..
            } => {
                let project = ensure_project_authorized(state, principal, project_ref, &mut project_map).await?;
                if !scan_forbidden_secrets(&json!({ "value": value })).is_empty() {
                    return Err(secret_forbidden_err(
                        "变量值包含明文密钥，禁止通过 MCP 写入",
                        "Variable value contains forbidden plaintext secret",
                    ));
                }
                ensure_variable_not_secret(&state.pool, project.id, scope, key).await?;
            }
            OperationSpec::DeleteVariable {
                project_ref,
                scope,
                key,
            } => {
                let project = ensure_project_authorized(state, principal, project_ref, &mut project_map).await?;
                ensure_variable_not_secret(&state.pool, project.id, scope, key).await?;
            }
            OperationSpec::RegisterAssetTextOrUrl {
                project_ref,
                kind,
                content_or_url,
                ..
            } => {
                ensure_project_authorized(state, principal, project_ref, &mut project_map).await?;
                if matches!(kind, simmock_protocol::mcp::AssetTextKind::ExternalUrl) {
                    let normalized =
                        validate_http_url(content_or_url, "外部资源 URL", "asset_url", 2_048)
                            .map_err(map_server_err)?;
                    let parsed = Url::parse(&normalized).map_err(|_| {
                        Box::new(McpErrorPayload::invalid_request("Invalid external asset URL"))
                    })?;
                    let out_ctx = OutboundContext {
                        caller: Some(OutboundCaller::RunnerStep),
                        local_mock_port: None,
                        hop_count: 0,
                    };
                    if let Err(blocked) = state.outbound_policy.check_url(&parsed, &out_ctx).await {
                        return Err(Box::new(McpErrorPayload::new(
                            "mcp.outbound_blocked",
                            blocked.error.zh,
                            blocked.error.en,
                            false,
                        )));
                    }
                } else if content_or_url.len() > 512 * 1024 {
                    return Err(Box::new(McpErrorPayload::invalid_request(
                        "Text asset exceeds 512 KiB MCP limit",
                    )));
                }
            }
            OperationSpec::ImportSpec {
                project_ref,
                content,
                ..
            } => {
                ensure_project_authorized(state, principal, project_ref, &mut project_map).await?;
                if content.len() > 512 * 1024 {
                    return Err(Box::new(McpErrorPayload::invalid_request(
                        "ImportSpec content exceeds 512 KiB MCP limit",
                    )));
                }
            }
            other => {
                if let Some(pref) = op_project_ref(other) {
                    ensure_project_authorized(state, principal, pref, &mut project_map).await?;
                }
            }
        }
    }

    Ok(project_map)
}

async fn ensure_project_authorized(
    state: &AppState,
    principal: &AuthPrincipal,
    project_ref: &str,
    cache: &mut HashMap<String, ProjectRecord>,
) -> Result<ProjectRecord, Box<McpErrorPayload>> {
    if let Some(existing) = cache.get(project_ref) {
        return Ok(existing.clone());
    }
    let project = resolve_writable_project_no_superadmin(
        state,
        principal,
        &json!({ "project_ref": project_ref }),
    )
    .await?;
    cache.insert(project_ref.to_owned(), project.clone());
    Ok(project)
}

async fn ensure_variable_not_secret(
    pool: &sqlx::PgPool,
    project_id: Uuid,
    scope: &VariableTargetScope,
    key: &str,
) -> Result<(), Box<McpErrorPayload>> {
    match scope {
        VariableTargetScope::PersonalEnv { .. } => Err(Box::new(
            McpErrorPayload::new(
                "mcp.invalid_operation_ref",
                "个人环境作用域仅在桌面端支持",
                "personal_env variable scope is only supported on Desktop",
                false,
            ),
        )),
        VariableTargetScope::ProjectEnv { env_slug } => {
            let vars: Option<Value> = sqlx::query_scalar(
                "SELECT variables_json FROM simmock_environments WHERE project_id = $1 AND slug = $2 LIMIT 1",
            )
            .bind(project_id)
            .bind(env_slug)
            .fetch_optional(pool)
            .await
            .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
            if let Some(Value::Array(arr)) = vars {
                for item in arr {
                    if item.get("key").and_then(Value::as_str) == Some(key)
                        && item.get("is_secret").and_then(Value::as_bool) == Some(true)
                    {
                        return Err(secret_forbidden_err(
                            format!("环境变量 '{key}' 为密钥字段，禁止通过 MCP 修改或删除"),
                            format!("Environment variable '{key}' is marked is_secret=true and cannot be modified or deleted via MCP"),
                        ));
                    }
                }
            }
            Ok(())
        }
        VariableTargetScope::BankSet { set_slug } => {
            let is_secret: Option<bool> = sqlx::query_scalar(
                "SELECT v.is_secret
                 FROM simmock_bank_variables v
                 INNER JOIN simmock_bank_variable_sets s ON s.id = v.set_id
                 WHERE s.project_id = $1 AND s.owner_user_id IS NULL AND s.slug = $2 AND v.key = $3
                 LIMIT 1",
            )
            .bind(project_id)
            .bind(set_slug)
            .bind(key)
            .fetch_optional(pool)
            .await
            .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
            if is_secret == Some(true) {
                return Err(secret_forbidden_err(
                    format!("数据银行变量 '{key}' 为密钥字段，禁止通过 MCP 修改或删除"),
                    format!("Bank variable '{key}' is marked is_secret=true and cannot be modified or deleted via MCP"),
                ));
            }
            Ok(())
        }
    }
}

/// Computes optimistic state digest covering all referenced projects and target entities.
async fn compute_state_versions<'e, E>(
    executor: &mut E,
    ops: &[PlannedOperation],
    project_map: &HashMap<String, ProjectRecord>,
) -> Result<Value, Box<McpErrorPayload>>
where
    for<'a> &'a mut E: sqlx::Executor<'a, Database = Postgres>,
{
    let mut entries: BTreeMap<String, Value> = BTreeMap::new();

    for (idx, item) in ops.iter().enumerate() {
        let project_id = op_project_ref(&item.op)
            .and_then(|r| project_map.get(r))
            .map(|p| p.id);

        if let Some(pid) = project_id {
            let key = format!("project:{pid}");
            if let std::collections::btree_map::Entry::Vacant(e) = entries.entry(key) {
                let ts: Option<DateTime<Utc>> =
                    sqlx::query_scalar("SELECT updated_at FROM simmock_projects WHERE id = $1")
                        .bind(pid)
                        .fetch_optional(&mut *executor)
                        .await
                        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
                e.insert(
                    ts.map(|t| Value::String(t.to_rfc3339()))
                        .unwrap_or(Value::String("missing".to_owned())),
                );
            }
        }

        match &item.op {
            OperationSpec::UpdateDirectory { directory_id, .. }
            | OperationSpec::DeleteDirectory { directory_id, .. } => {
                if let (Some(pid), Ok(id)) = (project_id, Uuid::parse_str(directory_id)) {
                    let ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                        "SELECT updated_at FROM simmock_directories WHERE id = $1 AND project_id = $2",
                    )
                    .bind(id)
                    .bind(pid)
                    .fetch_optional(&mut *executor)
                    .await
                    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
                    entries.insert(
                        format!("dir:{pid}:{id}"),
                        ts.map(|t| Value::String(t.to_rfc3339()))
                            .unwrap_or(Value::String("missing".to_owned())),
                    );
                }
            }
            OperationSpec::CreateExample { api_id, .. } => {
                if let (Some(pid), Ok(id)) = (project_id, Uuid::parse_str(api_id)) {
                    let ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                        "SELECT updated_at FROM simmock_apis WHERE id = $1 AND project_id = $2",
                    )
                    .bind(id)
                    .bind(pid)
                    .fetch_optional(&mut *executor)
                    .await
                    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
                    entries.insert(
                        format!("api:{pid}:{id}"),
                        ts.map(|t| Value::String(t.to_rfc3339()))
                            .unwrap_or(Value::String("missing".to_owned())),
                    );
                }
            }
            OperationSpec::UpdateApi { api_id, .. }
            | OperationSpec::DeleteApi { api_id, .. } => {
                if let (Some(pid), Ok(id)) = (project_id, Uuid::parse_str(api_id)) {
                    let ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                        "SELECT updated_at FROM simmock_apis WHERE id = $1 AND project_id = $2",
                    )
                    .bind(id)
                    .bind(pid)
                    .fetch_optional(&mut *executor)
                    .await
                    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
                    entries.insert(
                        format!("api:{pid}:{id}"),
                        ts.map(|t| Value::String(t.to_rfc3339()))
                            .unwrap_or(Value::String("missing".to_owned())),
                    );
                }
            }
            OperationSpec::UpdateExample { example_id, .. }
            | OperationSpec::DeleteExample { example_id, .. }
            | OperationSpec::RollbackExampleVersion { example_id, .. } => {
                if let (Some(pid), Ok(id)) = (project_id, Uuid::parse_str(example_id)) {
                    let row: Option<(DateTime<Utc>, i32)> = sqlx::query_as(
                        "SELECT e.updated_at, e.latest_version_no
                         FROM simmock_api_examples e
                         INNER JOIN simmock_apis a ON a.id = e.api_id
                         WHERE e.id = $1 AND a.project_id = $2",
                    )
                    .bind(id)
                    .bind(pid)
                    .fetch_optional(&mut *executor)
                    .await
                    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
                    entries.insert(
                        format!("example:{pid}:{id}"),
                        row.map(|(t, v)| json!({ "updated_at": t.to_rfc3339(), "v": v }))
                            .unwrap_or(Value::String("missing".to_owned())),
                    );
                }
            }
            OperationSpec::UpdateBankOperation { operation_id, .. }
            | OperationSpec::DeleteBankOperation { operation_id, .. } => {
                if let (Some(pid), Ok(id)) = (project_id, Uuid::parse_str(operation_id)) {
                    let ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                        "SELECT updated_at FROM simmock_bank_operations WHERE id = $1 AND project_id = $2",
                    )
                    .bind(id)
                    .bind(pid)
                    .fetch_optional(&mut *executor)
                    .await
                    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
                    entries.insert(
                        format!("bank_op:{pid}:{id}"),
                        ts.map(|t| Value::String(t.to_rfc3339()))
                            .unwrap_or(Value::String("missing".to_owned())),
                    );
                }
            }
            OperationSpec::UpsertVariable { scope, .. }
            | OperationSpec::DeleteVariable { scope, .. } => {
                if let Some(pid) = project_id {
                    match scope {
                        VariableTargetScope::ProjectEnv { env_slug } => {
                            let ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                                "SELECT updated_at FROM simmock_environments WHERE project_id = $1 AND slug = $2",
                            )
                            .bind(pid)
                            .bind(env_slug)
                            .fetch_optional(&mut *executor)
                            .await
                            .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
                            entries.insert(
                                format!("env:{pid}:{env_slug}"),
                                ts.map(|t| Value::String(t.to_rfc3339()))
                                    .unwrap_or(Value::String("missing".to_owned())),
                            );
                        }
                        VariableTargetScope::BankSet { set_slug } => {
                            let ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                                "SELECT updated_at FROM simmock_bank_variable_sets WHERE project_id = $1 AND owner_user_id IS NULL AND slug = $2",
                            )
                            .bind(pid)
                            .bind(set_slug)
                            .fetch_optional(&mut *executor)
                            .await
                            .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
                            entries.insert(
                                format!("bank_set:{pid}:{set_slug}"),
                                ts.map(|t| Value::String(t.to_rfc3339()))
                                    .unwrap_or(Value::String("missing".to_owned())),
                            );
                        }
                        VariableTargetScope::PersonalEnv { .. } => {}
                    }
                }
            }
            _ => {
                entries.entry(format!("step_idx:{idx}")).or_insert(Value::Bool(true));
            }
        }
    }

    Ok(Value::Object(entries.into_iter().collect()))
}

/// Handles `change_plan`: validates graph/secrets/RBAC, captures state digest, and issues HMAC-bound `confirm_token`.
pub async fn handle_change_plan(
    state: &AppState,
    principal: &AuthPrincipal,
    meta: &McpCallMeta,
    args: &Value,
) -> Result<Value, Box<McpErrorPayload>> {
    let req: ChangePlanRequest = serde_json::from_value(args.clone()).map_err(|e| {
        Box::new(McpErrorPayload::invalid_request(format!(
            "Invalid change_plan arguments: {e}"
        )))
    })?;
    let actor = PrincipalActor::from_principal(principal);
    let project_map = validate_plan_operations(state, principal, &req.operations).await?;

    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    let versions = compute_state_versions(&mut *tx, &req.operations, &project_map).await?;
    let expected_digest = canonical_sha256(&versions)
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
    let plan_id = Uuid::new_v4();
    let plan_digest = canonical_sha256(&json!({
        "summary": req.summary,
        "operations": req.operations,
        "actor_type": actor.actor_type,
        "actor_id": actor.actor_uuid(),
        "mcp_session_id": meta.session_id,
    }))
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    let confirm_token = generate_confirm_token();
    let token_digest = sha256_hex(confirm_token.as_bytes());
    let expires_at = Utc::now() + Duration::seconds(CONFIRM_TOKEN_TTL_SECS);
    let ticket_mac = compute_ticket_mac(
        &state.config.master_key,
        &token_digest,
        plan_id,
        actor.actor_type,
        actor.actor_uuid(),
        meta.session_id.as_deref(),
    );

    let binding = json!({
        "kind": "mcp_change_plan",
        "plan_id": plan_id.to_string(),
        "plan_digest": plan_digest,
        "expected_digest": expected_digest,
        "versions": versions,
        "actor_type": actor.actor_type,
        "actor_id": actor.actor_uuid().to_string(),
        "mcp_session_id": meta.session_id,
        "ticket_mac": ticket_mac,
    });

    sqlx::query("DELETE FROM simmock_confirm_token_bindings WHERE expires_at <= NOW()")
        .execute(&mut *tx)
        .await
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
    sqlx::query(
        "DELETE FROM simmock_confirm_token_uses WHERE consumed_at < NOW() - INTERVAL '1 day'",
    )
    .execute(&mut *tx)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
    sqlx::query(
        "INSERT INTO simmock_confirm_token_bindings (token_digest, versions_json, expires_at)
         VALUES ($1, $2, $3)",
    )
    .bind(&token_digest)
    .bind(&binding)
    .bind(expires_at)
    .execute(&mut *tx)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    let first_project_id = req
        .operations
        .iter()
        .find_map(|item| op_project_ref(&item.op).and_then(|r| project_map.get(r).map(|p| p.id)));

    let proposal_payload = json!({
        "summary": req.summary,
        "operations": req.operations,
        "expected_digest": expected_digest,
    });

    sqlx::query(
        "INSERT INTO simmock_ai_actions (
            id, user_id, conversation_id, project_id, capability,
            action_type, status, target_type, target_id,
            payload_digest, payload, actor_type, project_token_id, mcp_session_id
         )
         VALUES ($1, $2, NULL, $3, 'mcp_change_plan', 'proposal', 'pending', 'change_plan', $1, $4, $5, $6, $7, $8)",
    )
    .bind(plan_id)
    .bind(actor.user_id)
    .bind(first_project_id)
    .bind(&plan_digest)
    .bind(&proposal_payload)
    .bind(actor.actor_type)
    .bind(actor.project_token_id)
    .bind(meta.session_id.as_deref())
    .execute(&mut *tx)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    tx.commit()
        .await
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    let diffs: Vec<OperationDiffSummary> = req
        .operations
        .iter()
        .map(|item| OperationDiffSummary {
            step_key: item.step_key.clone(),
            op_name: op_name(&item.op).to_owned(),
            target_summary: op_target_summary(&item.op),
            destructive: item.op.is_destructive(),
            pure_additive: item.op.is_pure_additive_desktop_op(),
            diff_preview: None,
        })
        .collect();

    let result = ChangePlanResult {
        plan_id: plan_id.to_string(),
        confirm_token: Some(confirm_token),
        expires_in_secs: u64::try_from(CONFIRM_TOKEN_TTL_SECS).unwrap_or(300),
        expected_digest,
        diffs,
        requires_gui_approval: false,
    };
    serde_json::to_value(result).map_err(|_| Box::new(McpErrorPayload::internal_error()))
}

/// Handles `change_apply`: verifies ticket/actor/session/digest, mutates atomically, writes encrypted audit in same tx.
pub async fn handle_change_apply(
    state: &AppState,
    principal: &AuthPrincipal,
    meta: &McpCallMeta,
    client_ip: Option<&str>,
    args: &Value,
) -> Result<Value, Box<McpErrorPayload>> {
    let req: ChangeApplyRequest = serde_json::from_value(args.clone()).map_err(|e| {
        Box::new(McpErrorPayload::invalid_request(format!(
            "Invalid change_apply arguments: {e}"
        )))
    })?;
    let plan_id = Uuid::parse_str(req.plan_id.trim()).map_err(|_| {
        Box::new(McpErrorPayload::invalid_request(
            "Argument 'plan_id' must be a valid UUID",
        ))
    })?;
    let raw_token = req
        .confirm_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            confirm_token_invalid_err(
                "缺少 confirm_token 确认票据",
                "Missing required confirm_token ticket",
            )
        })?;
    let actor = PrincipalActor::from_principal(principal);
    let token_digest = sha256_hex(raw_token.as_bytes());

    // Pre-read & authorize BEFORE opening the write transaction to guarantee:
    // 1. Canonical lock order `simmock_projects -> simmock_ai_actions` (prevents 40P01 deadlocks vs Web AI).
    // 2. Zero second pool checkout inside an open transaction (prevents pool-starvation self-deadlock).
    let pre_binding: Option<(Value, DateTime<Utc>)> = sqlx::query_as(
        "SELECT versions_json, expires_at FROM simmock_confirm_token_bindings WHERE token_digest = $1",
    )
    .bind(&token_digest)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
    let Some((pre_binding_json, pre_expires_at)) = pre_binding else {
        return Err(confirm_token_invalid_err(
            "确认票据不存在或已失效",
            "Confirm token not found or invalid",
        ));
    };
    if pre_expires_at <= Utc::now() {
        return Err(confirm_token_invalid_err(
            "确认票据已过期，请重新执行 change_plan",
            "Confirm token has expired; call change_plan again",
        ));
    }
    if pre_binding_json.get("kind").and_then(Value::as_str) != Some("mcp_change_plan")
        || pre_binding_json.get("plan_id").and_then(Value::as_str) != Some(&plan_id.to_string())
        || pre_binding_json.get("actor_type").and_then(Value::as_str) != Some(actor.actor_type)
        || pre_binding_json.get("actor_id").and_then(Value::as_str)
            != Some(&actor.actor_uuid().to_string())
        || pre_binding_json.get("mcp_session_id").and_then(Value::as_str)
            != meta.session_id.as_deref()
    {
        return Err(confirm_token_invalid_err(
            "确认票据与当前计划、身份或 MCP 会话不匹配",
            "Confirm token does not match this plan, actor, or Mcp-Session-Id",
        ));
    }
    let pre_expected_mac = compute_ticket_mac(
        &state.config.master_key,
        &token_digest,
        plan_id,
        actor.actor_type,
        actor.actor_uuid(),
        meta.session_id.as_deref(),
    );
    if !verify_ticket_mac(
        &pre_expected_mac,
        pre_binding_json
            .get("ticket_mac")
            .and_then(Value::as_str)
            .unwrap_or(""),
    ) {
        return Err(confirm_token_invalid_err(
            "确认票据签名校验失败",
            "Confirm token HMAC verification failed",
        ));
    }

    let pre_payload: Option<Value> = sqlx::query_scalar(
        "SELECT payload FROM simmock_ai_actions WHERE id = $1 AND capability = 'mcp_change_plan'",
    )
    .bind(plan_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
    let Some(pre_payload) = pre_payload else {
        return Err(confirm_token_invalid_err(
            "对应的变更计划不存在",
            "Referenced change plan not found",
        ));
    };
    let pre_ops: Vec<PlannedOperation> = pre_payload
        .get("operations")
        .cloned()
        .ok_or_else(|| Box::new(McpErrorPayload::internal_error()))
        .and_then(|v| {
            serde_json::from_value(v).map_err(|_| Box::new(McpErrorPayload::internal_error()))
        })?;
    let project_map = validate_plan_operations(state, principal, &pre_ops).await?;
    let mut lock_ids: BTreeSet<Uuid> = project_map.values().map(|p| p.id).collect();

    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    // 1. Canonical lock order: parent `simmock_projects` rows in sorted UUID order FIRST.
    for pid in &lock_ids {
        lock_project_for_update(&mut *tx, *pid)
            .await
            .map_err(map_server_err)?;
    }

    // 2. Lock ticket binding and action row, and claim single-use ticket atomically.
    let binding: Option<(Value, DateTime<Utc>)> = sqlx::query_as(
        "SELECT versions_json, expires_at FROM simmock_confirm_token_bindings WHERE token_digest = $1 FOR UPDATE",
    )
    .bind(&token_digest)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    let Some((binding_json, expires_at)) = binding else {
        return Err(confirm_token_invalid_err(
            "确认票据不存在或已失效",
            "Confirm token not found or invalid",
        ));
    };
    if expires_at <= Utc::now() {
        return Err(confirm_token_invalid_err(
            "确认票据已过期，请重新执行 change_plan",
            "Confirm token has expired; call change_plan again",
        ));
    }
    if binding_json.get("kind").and_then(Value::as_str) != Some("mcp_change_plan")
        || binding_json.get("plan_id").and_then(Value::as_str) != Some(&plan_id.to_string())
        || binding_json.get("actor_type").and_then(Value::as_str) != Some(actor.actor_type)
        || binding_json.get("actor_id").and_then(Value::as_str)
            != Some(&actor.actor_uuid().to_string())
    {
        return Err(confirm_token_invalid_err(
            "确认票据与当前计划或身份不匹配",
            "Confirm token does not match this plan or actor",
        ));
    }
    let bound_session = binding_json.get("mcp_session_id").and_then(Value::as_str);
    if bound_session != meta.session_id.as_deref() {
        return Err(confirm_token_invalid_err(
            "确认票据与当前 MCP 会话不匹配",
            "Confirm token does not belong to this Mcp-Session-Id",
        ));
    }
    let expected_mac = compute_ticket_mac(
        &state.config.master_key,
        &token_digest,
        plan_id,
        actor.actor_type,
        actor.actor_uuid(),
        meta.session_id.as_deref(),
    );
    let stored_mac = binding_json
        .get("ticket_mac")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !verify_ticket_mac(&expected_mac, stored_mac) {
        return Err(confirm_token_invalid_err(
            "确认票据签名校验失败",
            "Confirm token HMAC verification failed",
        ));
    }

    // Claim single-use ticket atomically inside the transaction.
    let claim = sqlx::query(
        "INSERT INTO simmock_confirm_token_uses (token) VALUES ($1) ON CONFLICT (token) DO NOTHING",
    )
    .bind(&token_digest)
    .execute(&mut *tx)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
    if claim.rows_affected() == 0 {
        return Err(confirm_token_invalid_err(
            "确认票据已被消费，禁止重放",
            "Confirm token has already been consumed; replay rejected",
        ));
    }

    #[derive(FromRow)]
    struct ActionRow {
        capability: String,
        status: String,
        action_type: String,
        payload: Option<Value>,
        payload_digest: String,
        project_id: Option<Uuid>,
    }
    let action_row = sqlx::query_as::<_, ActionRow>(
        "SELECT capability, status, action_type, payload, payload_digest, project_id
         FROM simmock_ai_actions
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(plan_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    let Some(action) = action_row else {
        return Err(confirm_token_invalid_err(
            "对应的变更计划不存在",
            "Referenced change plan not found",
        ));
    };
    if action.capability != "mcp_change_plan"
        || action.action_type != "proposal"
        || action.status != "pending"
    {
        return Err(confirm_token_invalid_err(
            "变更计划已执行或已失效",
            "Change plan is no longer pending",
        ));
    }
    let bound_plan_digest = binding_json
        .get("plan_digest")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !verify_ticket_mac(bound_plan_digest, action.payload_digest.trim()) {
        return Err(confirm_token_invalid_err(
            "变更计划摘要不一致",
            "Plan digest mismatch",
        ));
    }

    let ops: Vec<PlannedOperation> = action
        .payload
        .as_ref()
        .and_then(|p| p.get("operations"))
        .cloned()
        .ok_or_else(|| Box::new(McpErrorPayload::internal_error()))
        .and_then(|v| {
            serde_json::from_value(v).map_err(|_| Box::new(McpErrorPayload::internal_error()))
        })?;
    if ops.len() != pre_ops.len() {
        return Err(conflict_digest_err());
    }

    let live_versions = compute_state_versions(&mut *tx, &ops, &project_map).await?;
    let live_digest = canonical_sha256(&live_versions)
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
    let bound_expected = binding_json
        .get("expected_digest")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !verify_ticket_mac(bound_expected, &live_digest) {
        return Err(conflict_digest_err());
    }

    let mut step_ids: HashMap<String, Uuid> = HashMap::new();
    let mut created_ids: BTreeMap<String, String> = BTreeMap::new();
    let mut before_list: Vec<Value> = Vec::with_capacity(ops.len());
    let mut after_list: Vec<Value> = Vec::with_capacity(ops.len());

    for item in &ops {
        let (affected_pid, snap_before, snap_after) = execute_operation_tx(
            &mut tx,
            state,
            principal,
            &project_map,
            &item.step_key,
            &item.op,
            &mut step_ids,
            &mut created_ids,
        )
        .await?;
        if let Some(pid) = affected_pid {
            lock_ids.insert(pid);
        }
        before_list.push(snap_before);
        after_list.push(snap_after);
    }

    let snapshot_before = json!({ "steps": before_list });
    let snapshot_after = json!({ "steps": after_list });
    let primary_project = action.project_id.or_else(|| lock_ids.iter().next().copied());

    sqlx::query(
        "UPDATE simmock_ai_actions
         SET action_type = 'applied',
             status = 'applied',
             project_id = COALESCE(project_id, $2),
             snapshot_before = $3,
             snapshot_after = $4,
             applied_at = NOW()
         WHERE id = $1",
    )
    .bind(plan_id)
    .bind(primary_project)
    .bind(&snapshot_before)
    .bind(&snapshot_after)
    .execute(&mut *tx)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    // Atomic audit log with encrypted raw before/after snapshots in the EXACT SAME transaction.
    let audit_entry = AuditLogEntry::from_principal(principal, "mcp.change_apply", "change_plan")
        .with_project_id(primary_project)
        .with_target_id(plan_id.to_string())
        .with_detail(json!({
            "channel": "mcp_http",
            "mcp_session_id": meta.session_id,
            "applied_count": ops.len(),
            "created_ids": created_ids,
            "outcome": "ok",
        }))
        .with_request_id(Some(meta.request_id.clone()))
        .with_client_ip(client_ip.map(str::to_owned))
        .with_snapshots(Some(snapshot_before), Some(snapshot_after))
        .with_snapshot_encryption(&state.config.master_key);

    record_audit_log(&mut *tx, audit_entry)
        .await
        .map_err(map_server_err)?;

    tx.commit()
        .await
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    // Invalidate gateway snapshots strictly AFTER commit.
    for pid in lock_ids {
        state.invalidate_gateway_cache(pid).await;
    }

    let result = ChangeApplyResult {
        action_id: plan_id.to_string(),
        plan_id: plan_id.to_string(),
        applied_count: ops.len(),
        created_ids,
        undo_ref_id: Some(plan_id.to_string()),
    };
    serde_json::to_value(result).map_err(|_| Box::new(McpErrorPayload::internal_error()))
}

/// Handles `change_undo`: reverses an `applied` MCP action LIFO inside one transaction with encrypted audit.
pub async fn handle_change_undo(
    state: &AppState,
    principal: &AuthPrincipal,
    meta: &McpCallMeta,
    client_ip: Option<&str>,
    args: &Value,
) -> Result<Value, Box<McpErrorPayload>> {
    let req: ChangeUndoRequest = serde_json::from_value(args.clone()).map_err(|e| {
        Box::new(McpErrorPayload::invalid_request(format!(
            "Invalid change_undo arguments: {e}"
        )))
    })?;
    let action_id = Uuid::parse_str(req.action_id.trim()).map_err(|_| {
        Box::new(McpErrorPayload::invalid_request(
            "Argument 'action_id' must be a valid UUID",
        ))
    })?;

    #[derive(FromRow)]
    struct UndoRow {
        capability: String,
        actor_type: String,
        user_id: Option<Uuid>,
        project_token_id: Option<Uuid>,
        project_id: Option<Uuid>,
        action_type: String,
        status: String,
        snapshot_before: Option<Value>,
        snapshot_after: Option<Value>,
    }

    // Pre-read & authorize BEFORE opening `tx` to guarantee:
    // 1. Canonical lock order `simmock_projects -> simmock_ai_actions` (prevents deadlocks vs Web AI).
    // 2. Zero second pool checkout inside an open transaction.
    let pre_row = sqlx::query_as::<_, UndoRow>(
        "SELECT capability, actor_type, user_id, project_token_id, project_id,
                action_type, status, snapshot_before, snapshot_after
         FROM simmock_ai_actions
         WHERE id = $1",
    )
    .bind(action_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?
    .ok_or_else(|| {
        Box::new(McpErrorPayload::new(
            "mcp.not_found",
            "变更记录不存在",
            "Action record not found",
            false,
        ))
    })?;

    if pre_row.capability != "mcp_change_plan" {
        return Err(Box::new(McpErrorPayload::forbidden_scope(
            "仅支持撤销 MCP change_apply 生成的变更记录",
            "change_undo only applies to mcp_change_plan actions",
        )));
    }
    if pre_row.action_type != "applied" || pre_row.status != "applied" {
        return Err(Box::new(McpErrorPayload::new(
            "mcp.conflict_digest",
            "该变更记录不可撤销（非 applied 状态或已撤销）",
            "Action is not undoable (not in applied state or already undone)",
            false,
        )));
    }

    let (Some(pre_before_arr), Some(pre_after_arr)) = (
        pre_row
            .snapshot_before
            .as_ref()
            .and_then(|v| v.get("steps"))
            .and_then(Value::as_array),
        pre_row
            .snapshot_after
            .as_ref()
            .and_then(|v| v.get("steps"))
            .and_then(Value::as_array),
    ) else {
        return Err(Box::new(McpErrorPayload::new(
            "mcp.conflict_digest",
            "变更快照格式无效，拒绝撤销",
            "Action snapshot is missing steps array; cannot undo",
            false,
        )));
    };

    let mut pre_projects: BTreeSet<Uuid> = BTreeSet::new();
    if let Some(pid) = pre_row.project_id {
        pre_projects.insert(pid);
    }
    for step in pre_before_arr.iter().chain(pre_after_arr.iter()) {
        if let Some(pid) = step
            .get("project_id")
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
        {
            pre_projects.insert(pid);
        }
        if let Some(pid) = step
            .get("row")
            .and_then(|r| r.get("project_id"))
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
        {
            pre_projects.insert(pid);
        }
    }

    // Authorize EVERY distinct affected project BEFORE opening tx (no super-admin override).
    match principal {
        AuthPrincipal::ProjectToken(tok) => {
            if tok.scope != TokenScope::Write
                || pre_projects.is_empty()
                || pre_projects.iter().any(|pid| *pid != tok.project_id)
            {
                return Err(Box::new(McpErrorPayload::forbidden_scope(
                    "项目服务令牌无权撤销此变更",
                    "Project token cannot undo this action",
                )));
            }
            if pre_row.project_id != Some(tok.project_id)
                && pre_row.project_token_id != Some(tok.token_id)
            {
                return Err(Box::new(McpErrorPayload::forbidden_scope(
                    "项目服务令牌无权撤销此变更",
                    "Project token cannot undo this action",
                )));
            }
        }
        AuthPrincipal::UserJwt(u) | AuthPrincipal::UserToken { user: u, .. } => {
            if pre_projects.is_empty() {
                if pre_row.actor_type != "user" || pre_row.user_id != Some(u.user_id) {
                    return Err(Box::new(McpErrorPayload::forbidden_scope(
                        "仅原始操作者可撤销无项目归属的变更",
                        "Only the original actor can undo a project-less action",
                    )));
                }
            } else {
                for pid in &pre_projects {
                    let _ = resolve_writable_project_no_superadmin(
                        state,
                        principal,
                        &json!({ "project_ref": pid.to_string() }),
                    )
                    .await?;
                }
            }
        }
    }

    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    // 1. Canonical lock order: parent `simmock_projects` rows in sorted UUID order FIRST.
    for pid in &pre_projects {
        lock_project_for_update(&mut *tx, *pid)
            .await
            .map_err(map_server_err)?;
    }

    // 2. Lock and re-verify `simmock_ai_actions` row.
    let row = sqlx::query_as::<_, UndoRow>(
        "SELECT capability, actor_type, user_id, project_token_id, project_id,
                action_type, status, snapshot_before, snapshot_after
         FROM simmock_ai_actions
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(action_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?
    .ok_or_else(|| {
        Box::new(McpErrorPayload::new(
            "mcp.not_found",
            "变更记录不存在",
            "Action record not found",
            false,
        ))
    })?;

    if row.capability != "mcp_change_plan" || row.action_type != "applied" || row.status != "applied" {
        return Err(Box::new(McpErrorPayload::new(
            "mcp.conflict_digest",
            "该变更记录不可撤销（非 applied 状态或已撤销）",
            "Action is not undoable (not in applied state or already undone)",
            false,
        )));
    }

    let before_steps = row
        .snapshot_before
        .as_ref()
        .and_then(|v| v.get("steps"))
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| Box::new(McpErrorPayload::internal_error()))?;
    let after_steps = row
        .snapshot_after
        .as_ref()
        .and_then(|v| v.get("steps"))
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| Box::new(McpErrorPayload::internal_error()))?;
    let mut affected_projects = pre_projects;

    let count = before_steps.len().max(after_steps.len());
    let mut reverted_count = 0usize;
    for idx in (0..count).rev() {
        let b = before_steps.get(idx).unwrap_or(&Value::Null);
        let a = after_steps.get(idx).unwrap_or(&Value::Null);
        if let Some(pid) = undo_operation_tx(&mut tx, b, a).await? {
            affected_projects.insert(pid);
        }
        reverted_count += 1;
    }

    sqlx::query(
        "UPDATE simmock_ai_actions
         SET action_type = 'undone', status = 'undone', undone_at = NOW()
         WHERE id = $1",
    )
    .bind(action_id)
    .execute(&mut *tx)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    let audit_entry = AuditLogEntry::from_principal(principal, "mcp.change_undo", "change_plan")
        .with_project_id(row.project_id)
        .with_target_id(action_id.to_string())
        .with_detail(json!({
            "channel": "mcp_http",
            "mcp_session_id": meta.session_id,
            "reverted_count": reverted_count,
            "outcome": "ok",
        }))
        .with_request_id(Some(meta.request_id.clone()))
        .with_client_ip(client_ip.map(str::to_owned))
        .with_snapshots(row.snapshot_after, row.snapshot_before)
        .with_snapshot_encryption(&state.config.master_key);

    record_audit_log(&mut *tx, audit_entry)
        .await
        .map_err(map_server_err)?;

    tx.commit()
        .await
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    for pid in affected_projects {
        state.invalidate_gateway_cache(pid).await;
    }

    let result = ChangeUndoResult {
        action_id: action_id.to_string(),
        undone: true,
        reverted_count,
    };
    serde_json::to_value(result).map_err(|_| Box::new(McpErrorPayload::internal_error()))
}

#[allow(dead_code)]
fn _keep_tx_import(_: &mut Transaction<'_, Postgres>) {}
