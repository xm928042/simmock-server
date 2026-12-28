use std::collections::HashSet;

use chrono::{DateTime, Duration, Utc};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use simmock_runner::validate_sql_access;
use sqlx::{FromRow, Postgres, Transaction};
use uuid::Uuid;

use crate::ai::{canonical_sha256_hex, constant_time_str_eq, sha256_hex};
use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{
    authorize_project_access, resolve_project, validate_project_code, AuthPrincipal, ProjectRole,
};
use crate::bank::validate_bank_key;
use crate::error::ServerError;
use crate::routers::ai_assistant::{load_user_ai_permissions, AiPermissionsDto};
use crate::routers::validate_max_chars;

pub const CONFIRM_TOKEN_PREFIX: &str = "smct_";
pub const CONFIRM_TOKEN_TTL_SECS: i64 = 300;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectActionKind {
    Template,
    Project,
    Delete,
    Sql,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PreStepInput {
    pub op_id: Uuid,
    #[serde(default = "default_true")]
    pub required: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct ActionPreviewRequest {
    pub conversation_id: Uuid,
    pub kind: DirectActionKind,
    #[serde(default)]
    pub project_id: Option<Uuid>,
    #[serde(default)]
    pub example_id: Option<Uuid>,
    #[serde(default)]
    pub response_body: Option<String>,
    #[serde(default)]
    pub pre_steps: Option<Vec<PreStepInput>>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub target_type: Option<String>,
    #[serde(default)]
    pub target_ids: Option<Vec<Uuid>>,
    #[serde(default)]
    pub sql_text: Option<String>,
    #[serde(default)]
    pub datasource_id: Option<Uuid>,
    #[serde(default)]
    pub bind_example_id: Option<Uuid>,
    #[serde(default)]
    pub operation_id: Option<Uuid>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConfirmTokenRequest {
    #[serde(flatten)]
    pub preview: ActionPreviewRequest,
    pub payload_digest: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ActionApplyRequest {
    #[serde(flatten)]
    pub preview: ActionPreviewRequest,
    pub confirm_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltActionPlan {
    pub capability: String,
    pub action: String, // "create" | "update" | "delete"
    pub project_id: Option<Uuid>,
    pub target_type: String,
    pub target_id: Option<Uuid>,
    pub canonical_payload: Value,
    pub payload_digest: String,
    pub versions_json: Value,
    pub preview_response: Value,
    pub requires_grant: bool,
    pub recoverable: bool,
}

/// Computes the deterministic 64-hex capability grant scope key matching `CHAR(64)`.
#[must_use]
pub fn compute_grant_scope_key(
    user_id: Uuid,
    conversation_id: Uuid,
    project_id: Option<Uuid>,
    capability: &str,
    action: &str,
) -> String {
    let proj_str = project_id
        .map(|id| id.to_string())
        .unwrap_or_else(|| "global".to_string());
    sha256_hex(format!("grant:{user_id}:{conversation_id}:{proj_str}:{capability}:{action}").as_bytes())
}

/// Checks whether `(user_id, conversation_id, capability, action)` already has a grant row.
pub async fn has_capability_grant(
    pool: &sqlx::PgPool,
    user_id: Uuid,
    conversation_id: Uuid,
    project_id: Option<Uuid>,
    capability: &str,
    action: &str,
) -> Result<bool, ServerError> {
    if !matches!(action, "create" | "update") {
        return Ok(false);
    }
    let scope_key = compute_grant_scope_key(user_id, conversation_id, project_id, capability, action);
    let found: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_ai_capability_grants WHERE scope_key = $1",
    )
    .bind(&scope_key)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

fn require_ai_flag(perms: &AiPermissionsDto, action: &str, capability: &str) -> Result<(), ServerError> {
    let allowed = match action {
        "create" => perms.allow_create,
        "update" => perms.allow_update,
        "delete" => perms.allow_delete,
        _ => false,
    };
    if !allowed {
        return Err(ServerError::forbidden(
            format!("当前用户未开启 AI `{action}` 操作权限"),
            format!("User AI permission `allow_{action}` is disabled"),
        ));
    }
    if capability == "sql_operation" && !perms.allow_datasource_query {
        return Err(ServerError::forbidden(
            "当前用户未开启 AI 数据源查询/SQL 编写权限 (allow_datasource_query=false)",
            "User AI permission `allow_datasource_query` is disabled",
        ));
    }
    Ok(())
}

async fn ensure_owned_conversation(
    pool: &sqlx::PgPool,
    conv_id: Uuid,
    principal: &AuthPrincipal,
) -> Result<Option<Uuid>, ServerError> {
    let user = principal.require_user()?;
    let row: Option<(Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "SELECT user_id, project_id FROM simmock_ai_conversations WHERE id = $1",
    )
    .bind(conv_id)
    .fetch_optional(pool)
    .await?;
    let Some((owner_uid, proj_id)) = row else {
        return Err(ServerError::not_found("AI 会话不存在", "AI conversation not found"));
    };
    if owner_uid != Some(user.user_id) {
        return Err(ServerError::forbidden(
            "无权操作他人的 AI 会话",
            "Forbidden to access another user's AI conversation",
        ));
    }
    Ok(proj_id)
}

#[derive(Debug, FromRow)]
struct ExamplePreviewRow {
    id: Uuid,
    api_id: Uuid,
    project_id: Uuid,
    project_name: String,
    api_path: String,
    name: String,
    response_body: String,
    pre_steps: Value,
    updated_at: DateTime<Utc>,
}

/// Rebuilds the authoritative server-side action plan, payload digest, versions snapshot, and preview.
pub async fn build_action_plan(
    pool: &sqlx::PgPool,
    principal: &AuthPrincipal,
    req: &ActionPreviewRequest,
) -> Result<BuiltActionPlan, ServerError> {
    let user = principal.require_user()?;
    let _conv_proj = ensure_owned_conversation(pool, req.conversation_id, principal).await?;
    let perms = load_user_ai_permissions(pool, user.user_id).await?;

    match req.kind {
        DirectActionKind::Template => {
            require_ai_flag(&perms, "update", "template_edit")?;
            let example_id = req.example_id.ok_or_else(|| {
                ServerError::validation_failed(
                    "模板修改动作必须提供 example_id",
                    "Template action requires `example_id`",
                )
            })?;
            let row = sqlx::query_as::<_, ExamplePreviewRow>(
                "SELECT ex.id, ex.api_id, a.project_id, p.name AS project_name,
                        a.path AS api_path, ex.name, ex.response_body, ex.pre_steps, ex.updated_at
                 FROM simmock_api_examples ex
                 JOIN simmock_apis a ON a.id = ex.api_id
                 JOIN simmock_projects p ON p.id = a.project_id
                 WHERE ex.id = $1",
            )
            .bind(example_id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| ServerError::not_found("示例模板不存在", "Example stub not found"))?;

            let proj = resolve_project(pool, &row.project_id.to_string()).await?;
            authorize_project_access(pool, principal, &proj, ProjectRole::Member).await?;

            let (payload_kind, before_val, after_val, normalized_body, normalized_steps) =
                match (&req.response_body, &req.pre_steps) {
                    (Some(rb), None) => {
                        validate_max_chars(rb, 512_000, "响应正文", "response_body")?;
                        (
                            "response_body",
                            Value::String(row.response_body.clone()),
                            Value::String(rb.clone()),
                            Some(rb.clone()),
                            None,
                        )
                    }
                    (None, Some(steps)) => {
                        if steps.len() > 20 {
                            return Err(ServerError::validation_failed(
                                "前置步骤不能超过 20 个",
                                "At most 20 pre_steps allowed",
                            ));
                        }
                        let mut step_vals = Vec::with_capacity(steps.len());
                        for (idx, st) in steps.iter().enumerate() {
                            let op_exists: Option<(String, String)> = sqlx::query_as(
                                "SELECT o.key, s.slug
                                 FROM simmock_bank_operations o
                                 INNER JOIN simmock_bank_variable_sets s ON s.id = o.set_id
                                 WHERE o.id = $1 AND o.project_id = $2 AND s.owner_user_id IS NULL",
                            )
                            .bind(st.op_id)
                            .bind(proj.id)
                            .fetch_optional(pool)
                            .await?;
                            let Some((op_key, set_slug)) = op_exists else {
                                return Err(ServerError::not_found(
                                    format!("前置步骤引用的数据银行操作 `{}` 不属于当前项目", st.op_id),
                                    format!("Bank operation `{}` not found in target project", st.op_id),
                                ));
                            };
                            step_vals.push(json!({
                                "id": format!("step_{}", idx + 1),
                                "kind": "bank_op",
                                "operation_key": op_key,
                                "operation_set_slug": set_slug,
                                "extract": [],
                                "assertions": []
                            }));
                        }
                        let after_json = Value::Array(step_vals);
                        (
                            "pre_steps",
                            row.pre_steps.clone(),
                            after_json.clone(),
                            None,
                            Some(after_json),
                        )
                    }
                    _ => {
                        return Err(ServerError::validation_failed(
                            "模板载荷必须在 response_body 与 pre_steps 中严格二选一",
                            "Template payload must specify exactly one of `response_body` or `pre_steps`",
                        ));
                    }
                };

            let canonical_payload = json!({
                "kind": "template",
                "payload_kind": payload_kind,
                "project_id": proj.id,
                "api_id": row.api_id,
                "example_id": row.id,
                "response_body": normalized_body,
                "pre_steps": normalized_steps
            });
            let payload_digest = canonical_sha256_hex(&canonical_payload)?;
            let granted = has_capability_grant(
                pool,
                user.user_id,
                req.conversation_id,
                Some(proj.id),
                "template_edit",
                "update",
            )
            .await?;

            let versions_json = json!({
                "payload_digest": payload_digest,
                "kind": "template",
                "example_id": row.id,
                "updated_at": row.updated_at.to_rfc3339()
            });

            Ok(BuiltActionPlan {
                capability: "template_edit".to_string(),
                action: "update".to_string(),
                project_id: Some(proj.id),
                target_type: "example".to_string(),
                target_id: Some(row.id),
                canonical_payload,
                payload_digest: payload_digest.clone(),
                versions_json,
                preview_response: json!({
                    "requires_grant": !granted,
                    "payload_digest": payload_digest,
                    "target": {
                        "example_id": row.id,
                        "name": row.name,
                        "project_id": proj.id,
                        "project_name": row.project_name,
                        "api_path": row.api_path
                    },
                    "before": before_val,
                    "after": after_val
                }),
                requires_grant: !granted,
                recoverable: true,
            })
        }
        DirectActionKind::Project => {
            require_ai_flag(&perms, "create", "project_create")?;
            let raw_code = req.code.as_deref().unwrap_or_default().trim().to_string();
            validate_project_code(&raw_code)?;
            let raw_name = req.name.as_deref().unwrap_or_default().trim().to_string();
            if raw_name.is_empty() {
                return Err(ServerError::validation_failed(
                    "项目名称不能为空",
                    "Project name must not be empty",
                ));
            }
            validate_max_chars(&raw_name, 120, "项目名称", "name")?;
            let description = req.description.as_deref().unwrap_or("").trim().to_string();
            validate_max_chars(&description, 2_000, "项目描述", "description")?;

            let dup: Option<Uuid> =
                sqlx::query_scalar("SELECT id FROM simmock_projects WHERE code = $1")
                    .bind(&raw_code)
                    .fetch_optional(pool)
                    .await?;
            if dup.is_some() {
                return Err(ServerError::project_code_exists());
            }

            let canonical_payload = json!({
                "kind": "project",
                "code": raw_code,
                "name": raw_name,
                "description": description
            });
            let payload_digest = canonical_sha256_hex(&canonical_payload)?;
            let granted = has_capability_grant(
                pool,
                user.user_id,
                req.conversation_id,
                None,
                "project_create",
                "create",
            )
            .await?;

            let versions_json = json!({
                "payload_digest": payload_digest,
                "kind": "project",
                "code": raw_code
            });

            Ok(BuiltActionPlan {
                capability: "project_create".to_string(),
                action: "create".to_string(),
                project_id: None,
                target_type: "project".to_string(),
                target_id: None,
                canonical_payload,
                payload_digest: payload_digest.clone(),
                versions_json,
                preview_response: json!({
                    "requires_grant": !granted,
                    "payload_digest": payload_digest,
                    "form": {
                        "code": raw_code,
                        "name": raw_name,
                        "description": description
                    }
                }),
                requires_grant: !granted,
                recoverable: true,
            })
        }
        DirectActionKind::Delete => {
            require_ai_flag(&perms, "delete", "entity_delete")?;
            let project_id = req.project_id.ok_or_else(|| {
                ServerError::validation_failed(
                    "删除操作必须提供 project_id",
                    "Delete action requires `project_id`",
                )
            })?;
            let proj = resolve_project(pool, &project_id.to_string()).await?;
            authorize_project_access(pool, principal, &proj, ProjectRole::Member).await?;

            let target_type = req
                .target_type
                .as_deref()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if !matches!(
                target_type.as_str(),
                "api" | "example" | "bank_operation" | "directory"
            ) {
                return Err(ServerError::validation_failed(
                    "target_type 仅支持 api、example、bank_operation 或 directory",
                    "`target_type` must be api, example, bank_operation, or directory",
                ));
            }
            let raw_ids = req.target_ids.as_deref().unwrap_or(&[]);
            if raw_ids.is_empty() || raw_ids.len() > 50 {
                return Err(ServerError::validation_failed(
                    "target_ids 必须包含 1 ~ 50 个目标 UUID",
                    "`target_ids` must contain between 1 and 50 target UUIDs",
                ));
            }
            let mut dedup_set = HashSet::new();
            let mut sorted_ids = Vec::new();
            for tid in raw_ids {
                if dedup_set.insert(*tid) {
                    sorted_ids.push(*tid);
                }
            }
            sorted_ids.sort();

            let mut target_summaries = Vec::new();
            let mut versions_list = Vec::new();
            let recoverable = false;

            for tid in &sorted_ids {
                match target_type.as_str() {
                    "example" => {
                        let row: Option<(String, i64, DateTime<Utc>)> = sqlx::query_as(
                            "SELECT ex.name,
                                    (SELECT COUNT(*) FROM simmock_example_versions v WHERE v.example_id = ex.id),
                                    ex.updated_at
                             FROM simmock_api_examples ex
                             JOIN simmock_apis a ON a.id = ex.api_id
                             WHERE ex.id = $1 AND a.project_id = $2",
                        )
                        .bind(tid)
                        .bind(proj.id)
                        .fetch_optional(pool)
                        .await?;
                        let Some((name, ver_cnt, updated_at)) = row else {
                            return Err(ServerError::not_found(
                                format!("示例 `{tid}` 不存在或不属于当前项目"),
                                format!("Example `{tid}` not found in target project"),
                            ));
                        };
                        target_summaries.push(json!({
                            "id": tid,
                            "type": "example",
                            "name": name,
                            "version_count": ver_cnt
                        }));
                        versions_list.push(json!({ "id": tid, "updated_at": updated_at.to_rfc3339() }));
                    }
                    "api" => {
                        let row: Option<(String, i64, i64, DateTime<Utc>)> = sqlx::query_as(
                            "SELECT a.name,
                                    (SELECT COUNT(*) FROM simmock_api_examples ex WHERE ex.api_id = a.id),
                                    (SELECT COUNT(*) FROM simmock_example_versions v
                                     JOIN simmock_api_examples ex ON ex.id = v.example_id
                                     WHERE ex.api_id = a.id),
                                    a.updated_at
                             FROM simmock_apis a
                             WHERE a.id = $1 AND a.project_id = $2",
                        )
                        .bind(tid)
                        .bind(proj.id)
                        .fetch_optional(pool)
                        .await?;
                        let Some((name, ex_cnt, ver_cnt, updated_at)) = row else {
                            return Err(ServerError::not_found(
                                format!("接口 `{tid}` 不存在或不属于当前项目"),
                                format!("API `{tid}` not found in target project"),
                            ));
                        };
                        target_summaries.push(json!({
                            "id": tid,
                            "type": "api",
                            "name": name,
                            "example_count": ex_cnt,
                            "version_count": ver_cnt
                        }));
                        versions_list.push(json!({ "id": tid, "updated_at": updated_at.to_rfc3339() }));
                    }
                    "bank_operation" => {
                        let row: Option<(String, DateTime<Utc>)> = sqlx::query_as(
                            "SELECT name, updated_at FROM simmock_bank_operations WHERE id = $1 AND project_id = $2",
                        )
                        .bind(tid)
                        .bind(proj.id)
                        .fetch_optional(pool)
                        .await?;
                        let Some((name, updated_at)) = row else {
                            return Err(ServerError::not_found(
                                format!("数据银行操作 `{tid}` 不存在或不属于当前项目"),
                                format!("Bank operation `{tid}` not found in target project"),
                            ));
                        };
                        target_summaries.push(json!({
                            "id": tid,
                            "type": "bank_operation",
                            "name": name,
                            "bank_operation_count": 1
                        }));
                        versions_list.push(json!({ "id": tid, "updated_at": updated_at.to_rfc3339() }));
                    }
                    _ => {
                        let row: Option<(String, DateTime<Utc>)> = sqlx::query_as(
                            "SELECT name, updated_at FROM simmock_directories WHERE id = $1 AND project_id = $2",
                        )
                        .bind(tid)
                        .bind(proj.id)
                        .fetch_optional(pool)
                        .await?;
                        let Some((name, updated_at)) = row else {
                            return Err(ServerError::not_found(
                                format!("目录 `{tid}` 不存在或不属于当前项目"),
                                format!("Directory `{tid}` not found in target project"),
                            ));
                        };
                        target_summaries.push(json!({
                            "id": tid,
                            "type": "directory",
                            "name": name,
                            "directory_count": 1
                        }));
                        versions_list.push(json!({ "id": tid, "updated_at": updated_at.to_rfc3339() }));
                    }
                }
            }

            let canonical_payload = json!({
                "kind": "delete",
                "project_id": proj.id,
                "target_type": target_type,
                "target_ids": sorted_ids
            });
            let payload_digest = canonical_sha256_hex(&canonical_payload)?;
            let versions_json = json!({
                "payload_digest": payload_digest,
                "kind": "delete",
                "project_id": proj.id,
                "target_type": target_type,
                "targets": versions_list
            });

            Ok(BuiltActionPlan {
                capability: "entity_delete".to_string(),
                action: "delete".to_string(),
                project_id: Some(proj.id),
                target_type: target_type.clone(),
                target_id: sorted_ids.first().copied(),
                canonical_payload,
                payload_digest: payload_digest.clone(),
                versions_json,
                preview_response: json!({
                    "requires_grant": true,
                    "payload_digest": payload_digest,
                    "targets": target_summaries,
                    "recoverable": recoverable
                }),
                requires_grant: true,
                recoverable,
            })
        }
        DirectActionKind::Sql => {
            let project_id = req.project_id.ok_or_else(|| {
                ServerError::validation_failed(
                    "SQL 操作必须提供 project_id",
                    "SQL action requires `project_id`",
                )
            })?;
            let proj = resolve_project(pool, &project_id.to_string()).await?;
            authorize_project_access(pool, principal, &proj, ProjectRole::Member).await?;

            let creating = req.operation_id.is_none();
            let action_verb = if creating { "create" } else { "update" };
            require_ai_flag(&perms, action_verb, "sql_operation")?;

            let sql_text = req.sql_text.as_deref().unwrap_or("").trim().to_string();
            if sql_text.is_empty() {
                return Err(ServerError::validation_failed(
                    "SQL 查询文本不能为空",
                    "`sql_text` must not be empty",
                ));
            }
            validate_max_chars(&sql_text, 64_000, "SQL 文本", "sql_text")?;
            validate_sql_access(&sql_text, false).map_err(|err| {
                ServerError::validation_failed(err.zh, err.en)
            })?;

            if let Some(ds_id) = req.datasource_id {
                let ds_exists: Option<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM simmock_data_sources WHERE id = $1 AND project_id = $2",
                )
                .bind(ds_id)
                .bind(proj.id)
                .fetch_optional(pool)
                .await?;
                if ds_exists.is_none() {
                    return Err(ServerError::not_found(
                        "数据源不存在或不属于当前项目",
                        "Data source not found in target project",
                    ));
                }
            }

            let mut before_sql: Option<String> = None;
            let mut op_updated_at: Option<String> = None;
            let mut existing_ds_id: Option<Uuid> = req.datasource_id;
            let mut existing_name: Option<String> = req.name.as_deref().map(|s| s.trim().to_string());

            if let Some(op_id) = req.operation_id {
                type ExistingBankOpSnap = (String, Option<String>, Option<Uuid>, DateTime<Utc>);
                let op_row: Option<ExistingBankOpSnap> =
                    sqlx::query_as(
                        "SELECT name, sql_text, datasource_id, updated_at
                         FROM simmock_bank_operations
                         WHERE id = $1 AND project_id = $2",
                    )
                    .bind(op_id)
                    .bind(proj.id)
                    .fetch_optional(pool)
                    .await?;
                let Some((cur_name, cur_sql, cur_ds_id, updated_at)) = op_row else {
                    return Err(ServerError::not_found(
                        "要修改的数据银行操作不存在",
                        "Target bank operation not found in project",
                    ));
                };
                if let Some(ref declared_name) = existing_name {
                    if !declared_name.is_empty() && declared_name != &cur_name {
                        return Err(ServerError::conflict(
                            "操作名称与服务端最新值不一致，请刷新预览",
                            "Operation name differs from current server value; refresh preview",
                        ));
                    }
                }
                if existing_ds_id.is_none() {
                    existing_ds_id = cur_ds_id;
                } else if existing_ds_id != cur_ds_id {
                    return Err(ServerError::conflict(
                        "数据源绑定与服务端最新值不一致，请刷新预览",
                        "Datasource ID differs from current server value; refresh preview",
                    ));
                }
                existing_name = Some(cur_name);
                before_sql = cur_sql;
                op_updated_at = Some(updated_at.to_rfc3339());
            } else {
                let op_name = existing_name.clone().unwrap_or_default();
                if op_name.is_empty() {
                    return Err(ServerError::validation_failed(
                        "新建 SQL 操作必须提供名称",
                        "Creating a new SQL operation requires `name`",
                    ));
                }
                validate_max_chars(&op_name, 120, "操作名称", "name")?;
            }

            let canonical_payload = json!({
                "kind": "sql",
                "project_id": proj.id,
                "operation_id": req.operation_id,
                "datasource_id": existing_ds_id,
                "bind_example_id": req.bind_example_id,
                "name": existing_name,
                "sql_text": sql_text
            });
            let payload_digest = canonical_sha256_hex(&canonical_payload)?;
            let granted = has_capability_grant(
                pool,
                user.user_id,
                req.conversation_id,
                Some(proj.id),
                "sql_operation",
                action_verb,
            )
            .await?;

            let versions_json = json!({
                "payload_digest": payload_digest,
                "kind": "sql",
                "project_id": proj.id,
                "operation_id": req.operation_id,
                "updated_at": op_updated_at
            });

            Ok(BuiltActionPlan {
                capability: "sql_operation".to_string(),
                action: action_verb.to_string(),
                project_id: Some(proj.id),
                target_type: "bank_operation".to_string(),
                target_id: req.operation_id,
                canonical_payload,
                payload_digest: payload_digest.clone(),
                versions_json,
                preview_response: json!({
                    "requires_grant": !granted,
                    "payload_digest": payload_digest,
                    "creating": creating,
                    "target": {
                        "project_id": proj.id,
                        "operation_id": req.operation_id,
                        "bind_example_id": req.bind_example_id,
                        "name": existing_name,
                        "datasource_id": existing_ds_id
                    },
                    "before": before_sql,
                    "after": sql_text
                }),
                requires_grant: !granted,
                recoverable: true,
            })
        }
    }
}

/// Generates a high-entropy single-use confirmation token prefixed with `smct_`.
#[must_use]
pub fn generate_confirm_token() -> String {
    let mut raw = [0u8; 32];
    OsRng.fill_bytes(&mut raw);
    format!("{CONFIRM_TOKEN_PREFIX}{}", hex::encode(raw))
}

/// Issues and persists a confirm token binding (`simmock_confirm_token_bindings`).
pub async fn issue_confirm_token_tx(
    pool: &sqlx::PgPool,
    principal: &AuthPrincipal,
    req: &ConfirmTokenRequest,
) -> Result<(String, i64), ServerError> {
    let user = principal.require_user()?;
    let plan = build_action_plan(pool, principal, &req.preview).await?;
    if !constant_time_str_eq(&plan.payload_digest, req.payload_digest.trim()) {
        return Err(ServerError::conflict(
            "提交的载荷摘要与服务端实时重建结果不一致，请刷新预览后重新确认",
            "Submitted payload_digest does not match server preview; refresh and try again",
        ));
    }

    let token = generate_confirm_token();
    let token_digest = sha256_hex(token.as_bytes());
    let expires_at = Utc::now() + Duration::seconds(CONFIRM_TOKEN_TTL_SECS);

    let mut bound_versions = plan.versions_json.clone();
    if let Some(obj) = bound_versions.as_object_mut() {
        obj.insert("user_id".into(), Value::String(user.user_id.to_string()));
        obj.insert(
            "conversation_id".into(),
            Value::String(req.preview.conversation_id.to_string()),
        );
    }

    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM simmock_confirm_token_bindings WHERE expires_at <= NOW()")
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "DELETE FROM simmock_confirm_token_uses WHERE consumed_at < NOW() - INTERVAL '1 day'",
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        r#"
        INSERT INTO simmock_confirm_token_bindings (token_digest, versions_json, expires_at)
        VALUES ($1, $2, $3)
        "#,
    )
    .bind(&token_digest)
    .bind(&bound_versions)
    .bind(expires_at)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO simmock_ai_actions (
            user_id, conversation_id, project_id, capability,
            action_type, status, target_type, target_id,
            payload_digest, payload
        )
        VALUES ($1, $2, $3, $4, 'confirm_request', 'pending', $5, $6, $7, $8)
        "#,
    )
    .bind(user.user_id)
    .bind(req.preview.conversation_id)
    .bind(plan.project_id)
    .bind(&plan.capability)
    .bind(&plan.target_type)
    .bind(plan.target_id)
    .bind(&plan.payload_digest)
    .bind(&plan.canonical_payload)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok((token, CONFIRM_TOKEN_TTL_SECS))
}

async fn verify_versions_snapshot_for_update(
    tx: &mut Transaction<'_, Postgres>,
    plan: &BuiltActionPlan,
    versions_json: &Value,
) -> Result<(), ServerError> {
    match plan.target_type.as_str() {
        "example" if plan.action == "update" => {
            let ex_id = plan.target_id.ok_or_else(ServerError::internal_error)?;
            let expected_ts = versions_json
                .get("updated_at")
                .and_then(Value::as_str)
                .unwrap_or("");
            let cur_ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT updated_at FROM simmock_api_examples WHERE id = $1 FOR UPDATE",
            )
            .bind(ex_id)
            .fetch_optional(&mut **tx)
            .await?;
            let Some(ts) = cur_ts else {
                return Err(ServerError::conflict(
                    "目标示例模板已被删除，确认票据失效",
                    "Target example stub no longer exists; confirmation token is stale",
                ));
            };
            if ts.to_rfc3339() != expected_ts {
                return Err(ServerError::conflict(
                    "目标示例模板在确认期间已被他人修改，请重新预览",
                    "Target example stub changed after preview; refresh and re-confirm",
                ));
            }
        }
        "bank_operation" if plan.action == "update" => {
            let op_id = plan.target_id.ok_or_else(ServerError::internal_error)?;
            let expected_ts = versions_json
                .get("updated_at")
                .and_then(Value::as_str)
                .unwrap_or("");
            let cur_ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT updated_at FROM simmock_bank_operations WHERE id = $1 FOR UPDATE",
            )
            .bind(op_id)
            .fetch_optional(&mut **tx)
            .await?;
            let Some(ts) = cur_ts else {
                return Err(ServerError::conflict(
                    "目标 SQL 操作已被删除，确认票据失效",
                    "Target SQL operation no longer exists; confirmation token is stale",
                ));
            };
            if ts.to_rfc3339() != expected_ts {
                return Err(ServerError::conflict(
                    "目标 SQL 操作在确认期间已被修改，请重新预览",
                    "Target SQL operation changed after preview; refresh and re-confirm",
                ));
            }
        }
        _ if plan.action == "delete" => {
            let Some(targets) = versions_json.get("targets").and_then(Value::as_array) else {
                return Err(ServerError::conflict(
                    "删除确认快照损坏，请重新预览",
                    "Delete confirmation snapshot is invalid",
                ));
            };
            for item in targets {
                let tid = item
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .ok_or_else(ServerError::internal_error)?;
                let expected_ts = item.get("updated_at").and_then(Value::as_str).unwrap_or("");
                let sql = match plan.target_type.as_str() {
                    "example" => "SELECT updated_at FROM simmock_api_examples WHERE id = $1 FOR UPDATE",
                    "api" => "SELECT updated_at FROM simmock_apis WHERE id = $1 FOR UPDATE",
                    "bank_operation" => {
                        "SELECT updated_at FROM simmock_bank_operations WHERE id = $1 FOR UPDATE"
                    }
                    _ => "SELECT updated_at FROM simmock_directories WHERE id = $1 FOR UPDATE",
                };
                let cur_ts: Option<DateTime<Utc>> =
                    sqlx::query_scalar(sql).bind(tid).fetch_optional(&mut **tx).await?;
                let Some(ts) = cur_ts else {
                    return Err(ServerError::conflict(
                        "待删除目标之一已不存在，确认票据失效",
                        "One of the delete targets no longer exists; confirmation token is stale",
                    ));
                };
                if ts.to_rfc3339() != expected_ts {
                    return Err(ServerError::conflict(
                        "待删除目标在确认期间已被修改，请重新预览",
                        "A delete target was modified after preview; refresh and re-confirm",
                    ));
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Applies a confirmed direct AI action atomically under single-use Confirm Token + TOCTOU guards.
pub async fn apply_confirmed_action(
    pool: &sqlx::PgPool,
    principal: &AuthPrincipal,
    req: &ActionApplyRequest,
    request_id: &str,
    client_ip: Option<&str>,
) -> Result<(Uuid, Option<Uuid>, Option<Uuid>), ServerError> {
    let user = principal.require_user()?;
    let token = req.confirm_token.trim();
    if !token.starts_with(CONFIRM_TOKEN_PREFIX) || token.len() < 16 {
        return Err(ServerError::validation_failed(
            "确认票据 (confirm_token) 格式无效",
            "Invalid confirm_token format",
        ));
    }

    let plan = build_action_plan(pool, principal, &req.preview).await?;
    if matches!(plan.action.as_str(), "create" | "update") && plan.requires_grant {
        return Err(ServerError::forbidden(
            "请先授权该会话执行此类 AI 写入动作后再提交应用",
            "Session capability grant required before applying this AI action",
        ));
    }

    let token_digest = sha256_hex(token.as_bytes());
    let mut tx = pool.begin().await?;
    if let Some(pid) = plan.project_id {
        crate::routers::lock_project_for_update(&mut *tx, pid).await?;
    }

    // 1. Verify binding exists and not expired.
    let binding: Option<(Value, DateTime<Utc>)> = sqlx::query_as(
        "SELECT versions_json, expires_at FROM simmock_confirm_token_bindings WHERE token_digest = $1 FOR UPDATE",
    )
    .bind(&token_digest)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((versions_json, expires_at)) = binding else {
        return Err(ServerError::new(
            http::StatusCode::CONFLICT,
            "server.confirm_token_invalid",
            "确认票据不存在或已失效",
            "Confirm token not found or invalid",
        ));
    };

    if expires_at <= Utc::now() {
        return Err(ServerError::new(
            http::StatusCode::CONFLICT,
            "server.confirm_token_expired",
            "确认票据已过期，请重新预览确认",
            "Confirm token has expired; refresh preview and re-confirm",
        ));
    }

    let bound_digest = versions_json
        .get("payload_digest")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !constant_time_str_eq(bound_digest, &plan.payload_digest) {
        return Err(ServerError::new(
            http::StatusCode::CONFLICT,
            "server.confirm_token_mismatch",
            "确认票据绑定的载荷与当前请求不一致",
            "Confirm token does not match the submitted action payload",
        ));
    }
    let bound_user = versions_json.get("user_id").and_then(Value::as_str).unwrap_or("");
    let bound_conv = versions_json
        .get("conversation_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    if bound_user != user.user_id.to_string() || bound_conv != req.preview.conversation_id.to_string() {
        return Err(ServerError::forbidden(
            "确认票据与当前用户或会话不匹配，禁止跨会话或跨用户使用",
            "Confirm token does not belong to this user and conversation",
        ));
    }

    // 2. Single-use atomic claim (hashed token digest stored; unique index blocks double-apply replay).
    let claim_res = sqlx::query(
        "INSERT INTO simmock_confirm_token_uses (token) VALUES ($1) ON CONFLICT (token) DO NOTHING",
    )
    .bind(&token_digest)
    .execute(&mut *tx)
    .await?;
    if claim_res.rows_affected() == 0 {
        return Err(ServerError::new(
            http::StatusCode::CONFLICT,
            "server.confirm_token_already_used",
            "确认票据已被消费，禁止重放执行",
            "Confirm token has already been used; replay rejected",
        ));
    }

    // 3. Verify live DB target timestamps under FOR UPDATE (blocks TOCTOU mutations).
    verify_versions_snapshot_for_update(&mut tx, &plan, &versions_json).await?;

    // 4. Execute mutation and capture snapshots for one-shot undo.
    let mut created_project_id: Option<Uuid> = None;
    let mut created_op_id: Option<Uuid> = None;
    let mut resolved_target_id: Option<Uuid> = plan.target_id;
    let snapshot_before: Value;
    let snapshot_after: Value;

    match req.preview.kind {
        DirectActionKind::Template => {
            let ex_id = plan.target_id.ok_or_else(ServerError::internal_error)?;
            let cur: (String, Value, i32) = sqlx::query_as(
                "SELECT response_body, pre_steps, latest_version_no FROM simmock_api_examples WHERE id = $1",
            )
            .bind(ex_id)
            .fetch_one(&mut *tx)
            .await?;

            snapshot_before = json!({
                "kind": "template",
                "example_id": ex_id,
                "response_body": cur.0,
                "pre_steps": cur.1
            });

            if let Some(rb) = plan.canonical_payload.get("response_body").and_then(Value::as_str) {
                let updated: (String, Value, DateTime<Utc>) = sqlx::query_as(
                    "UPDATE simmock_api_examples
                     SET response_body = $2, latest_version_no = latest_version_no + 1, updated_at = NOW()
                     WHERE id = $1
                     RETURNING response_body, pre_steps, updated_at",
                )
                .bind(ex_id)
                .bind(rb)
                .fetch_one(&mut *tx)
                .await?;
                snapshot_after = json!({
                    "kind": "template",
                    "example_id": ex_id,
                    "response_body": updated.0,
                    "pre_steps": updated.1,
                    "updated_at": updated.2.to_rfc3339()
                });
            } else {
                let steps = plan
                    .canonical_payload
                    .get("pre_steps")
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                let updated: (String, Value, DateTime<Utc>) = sqlx::query_as(
                    "UPDATE simmock_api_examples
                     SET pre_steps = $2, latest_version_no = latest_version_no + 1, updated_at = NOW()
                     WHERE id = $1
                     RETURNING response_body, pre_steps, updated_at",
                )
                .bind(ex_id)
                .bind(steps)
                .fetch_one(&mut *tx)
                .await?;
                snapshot_after = json!({
                    "kind": "template",
                    "example_id": ex_id,
                    "response_body": updated.0,
                    "pre_steps": updated.1,
                    "updated_at": updated.2.to_rfc3339()
                });
            }
        }
        DirectActionKind::Project => {
            let code = plan.canonical_payload["code"].as_str().unwrap_or("");
            let name = plan.canonical_payload["name"].as_str().unwrap_or("");
            let desc = plan.canonical_payload["description"].as_str().unwrap_or("");
            let pid: Uuid = sqlx::query_scalar(
                "INSERT INTO simmock_projects (code, name, description, owner_id)
                 VALUES ($1, $2, $3, $4)
                 RETURNING id",
            )
            .bind(code)
            .bind(name)
            .bind(desc)
            .bind(user.user_id)
            .fetch_one(&mut *tx)
            .await?;

            sqlx::query(
                "INSERT INTO simmock_project_members (project_id, user_id, role)
                 VALUES ($1, $2, 'owner')
                 ON CONFLICT (project_id, user_id) DO NOTHING",
            )
            .bind(pid)
            .bind(user.user_id)
            .execute(&mut *tx)
            .await?;

            created_project_id = Some(pid);
            resolved_target_id = Some(pid);
            snapshot_before = Value::Null;
            snapshot_after = json!({ "kind": "project", "project_id": pid, "code": code });
        }
        DirectActionKind::Delete => {
            let proj_id = plan.project_id.ok_or_else(ServerError::internal_error)?;
            let ids_arr: Vec<Uuid> = plan.canonical_payload["target_ids"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
                        .collect()
                })
                .unwrap_or_default();

            let mut captured_rows = Vec::new();
            match plan.target_type.as_str() {
                "example" => {
                    for id in &ids_arr {
                        let ex_snap: Option<Value> = sqlx::query_scalar(
                            "SELECT row_to_json(ex) FROM simmock_api_examples ex WHERE ex.id = $1",
                        )
                        .bind(id)
                        .fetch_optional(&mut *tx)
                        .await?;
                        if let Some(s) = ex_snap {
                            captured_rows.push(s);
                        }
                        sqlx::query("DELETE FROM simmock_api_examples WHERE id = $1")
                            .bind(id)
                            .execute(&mut *tx)
                            .await?;
                    }
                }
                "api" => {
                    for id in &ids_arr {
                        sqlx::query("DELETE FROM simmock_apis WHERE id = $1 AND project_id = $2")
                            .bind(id)
                            .bind(proj_id)
                            .execute(&mut *tx)
                            .await?;
                    }
                }
                "bank_operation" => {
                    for id in &ids_arr {
                        let op_snap: Option<Value> = sqlx::query_scalar(
                            "SELECT row_to_json(op) FROM simmock_bank_operations op WHERE op.id = $1",
                        )
                        .bind(id)
                        .fetch_optional(&mut *tx)
                        .await?;
                        if let Some(s) = op_snap {
                            captured_rows.push(s);
                        }
                        sqlx::query(
                            "DELETE FROM simmock_bank_operations WHERE id = $1 AND project_id = $2",
                        )
                        .bind(id)
                        .bind(proj_id)
                        .execute(&mut *tx)
                        .await?;
                    }
                }
                _ => {
                    for id in &ids_arr {
                        sqlx::query(
                            "DELETE FROM simmock_directories WHERE id = $1 AND project_id = $2",
                        )
                        .bind(id)
                        .bind(proj_id)
                        .execute(&mut *tx)
                        .await?;
                    }
                }
            }
            snapshot_before = json!({
                "kind": "delete",
                "target_type": plan.target_type,
                "project_id": proj_id,
                "recoverable": plan.recoverable,
                "rows": captured_rows
            });
            snapshot_after = json!({ "deleted_ids": ids_arr });
        }
        DirectActionKind::Sql => {
            let proj_id = plan.project_id.ok_or_else(ServerError::internal_error)?;
            let sql_text = plan.canonical_payload["sql_text"].as_str().unwrap_or("");
            if let Some(op_id) = plan.target_id {
                let prev: (Option<String>, String) = sqlx::query_as(
                    "SELECT sql_text, name FROM simmock_bank_operations WHERE id = $1",
                )
                .bind(op_id)
                .fetch_one(&mut *tx)
                .await?;
                let updated_at: DateTime<Utc> = sqlx::query_scalar(
                    "UPDATE simmock_bank_operations
                     SET sql_text = $2, updated_at = NOW()
                     WHERE id = $1
                     RETURNING updated_at",
                )
                .bind(op_id)
                .bind(sql_text)
                .fetch_one(&mut *tx)
                .await?;
                created_op_id = Some(op_id);
                snapshot_before = json!({
                    "kind": "sql_update",
                    "operation_id": op_id,
                    "sql_text": prev.0
                });
                snapshot_after = json!({
                    "kind": "sql_update",
                    "operation_id": op_id,
                    "sql_text": sql_text,
                    "updated_at": updated_at.to_rfc3339()
                });
            } else {
                let name = plan.canonical_payload["name"].as_str().unwrap_or("ai_query");
                let ds_id = plan.canonical_payload["datasource_id"]
                    .as_str()
                    .and_then(|s| Uuid::parse_str(s).ok());
                let raw_key = format!("ai_sql_{}", &Uuid::new_v4().simple().to_string()[..12]);
                let clean_key = validate_bank_key(&raw_key, "操作 key", "key")?;
                let global_set_id = crate::bank::ensure_project_global_set(&mut tx, proj_id).await?;
                let (op_id, op_updated_at): (Uuid, DateTime<Utc>) = sqlx::query_as(
                    "INSERT INTO simmock_bank_operations (
                        project_id, set_id, key, name, op_type, datasource_id, sql_text, is_write
                    )
                    VALUES ($1, $2, $3, $4, 'db_query', $5, $6, FALSE)
                    RETURNING id, updated_at",
                )
                .bind(proj_id)
                .bind(global_set_id)
                .bind(&clean_key)
                .bind(name)
                .bind(ds_id)
                .bind(sql_text)
                .fetch_one(&mut *tx)
                .await?;
                created_op_id = Some(op_id);
                resolved_target_id = Some(op_id);
                snapshot_before = Value::Null;
                snapshot_after = json!({
                    "kind": "sql_create",
                    "operation_id": op_id,
                    "project_id": proj_id,
                    "updated_at": op_updated_at.to_rfc3339()
                });
            }
        }
    }

    let action_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO simmock_ai_actions (
            user_id, conversation_id, project_id, capability,
            action_type, status, target_type, target_id,
            payload_digest, payload, snapshot_before, snapshot_after, applied_at
        )
        VALUES ($1, $2, $3, $4, 'applied', 'applied', $5, $6, $7, $8, $9, $10, NOW())
        RETURNING id
        "#,
    )
    .bind(user.user_id)
    .bind(req.preview.conversation_id)
    .bind(plan.project_id)
    .bind(&plan.capability)
    .bind(&plan.target_type)
    .bind(resolved_target_id)
    .bind(&plan.payload_digest)
    .bind(&plan.canonical_payload)
    .bind(&snapshot_before)
    .bind(&snapshot_after)
    .fetch_one(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(principal, "ai_action.apply", &plan.target_type)
            .with_project_id(plan.project_id)
            .with_target_id(
                resolved_target_id
                    .map(|u| u.to_string())
                    .unwrap_or_else(|| action_id.to_string()),
            )
            .with_detail(json!({
                "capability": plan.capability,
                "action": plan.action,
                "payload_digest": plan.payload_digest
            }))
            .with_request_id(Some(request_id.to_string()))
            .with_client_ip(client_ip.map(str::to_string)),
    )
    .await?;

    tx.commit().await?;
    Ok((action_id, created_project_id, created_op_id))
}

#[derive(Debug, FromRow)]
struct AiActionUndoRow {
    id: Uuid,
    user_id: Uuid,
    conversation_id: Option<Uuid>,
    project_id: Option<Uuid>,
    capability: String,
    action_type: String,
    status: String,
    target_type: String,
    target_id: Option<Uuid>,
    snapshot_before: Option<Value>,
    snapshot_after: Option<Value>,
}

/// Performs transactional one-shot undo on an `applied` direct AI action (`simmock_ai_actions`).
pub async fn undo_applied_action(
    pool: &sqlx::PgPool,
    principal: &AuthPrincipal,
    action_id: Uuid,
    conversation_id: Uuid,
    request_id: &str,
    client_ip: Option<&str>,
) -> Result<Option<Uuid>, ServerError> {
    let user = principal.require_user()?;
    // Pre-read project_id before starting the transaction so we can acquire
    // `simmock_projects FOR UPDATE` prior to `simmock_ai_actions FOR UPDATE`,
    // matching `ai_workflows::undo_workflow_effect` canonical lock order (P1-A).
    let pre_project_id: Option<Option<Uuid>> = sqlx::query_scalar(
        "SELECT project_id FROM simmock_ai_actions WHERE id = $1",
    )
    .bind(action_id)
    .fetch_optional(pool)
    .await?;
    let pre_pid = pre_project_id
        .ok_or_else(|| ServerError::not_found("AI 动作记录不存在", "AI action record not found"))?;
    if let Some(pid) = pre_pid {
        let proj = resolve_project(pool, &pid.to_string()).await?;
        authorize_project_access(pool, principal, &proj, ProjectRole::Member).await?;
    }

    let mut tx = pool.begin().await?;
    if let Some(pid) = pre_pid {
        crate::routers::lock_project_for_update(&mut *tx, pid).await?;
    }

    let row = sqlx::query_as::<_, AiActionUndoRow>(
        "SELECT id, user_id, conversation_id, project_id, capability,
                action_type, status, target_type, target_id,
                snapshot_before, snapshot_after
         FROM simmock_ai_actions
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(action_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("AI 动作记录不存在", "AI action record not found"))?;

    if row.project_id != pre_pid {
        return Err(ServerError::conflict(
            "AI 动作关联项目在并发期间发生变化，请重试撤回",
            "AI action project binding changed concurrently; retry undo",
        ));
    }

    if row.user_id != user.user_id {
        return Err(ServerError::forbidden(
            "无权撤回他人的 AI 动作",
            "Forbidden to undo another user's AI action",
        ));
    }
    if row.conversation_id != Some(conversation_id) {
        return Err(ServerError::bad_request(
            "conversation_id 与该 AI 动作所属会话不匹配",
            "`conversation_id` does not match the AI action's conversation",
        ));
    }
    if row.action_type != "applied" || row.status != "applied" {
        return Err(ServerError::conflict(
            "该动作已撤回或尚未处于已应用状态，禁止重复撤回",
            "Action is already undone or not in applied state",
        ));
    }

    match row.capability.as_str() {
        "template_edit" => {
            let ex_id = row.target_id.ok_or_else(ServerError::internal_error)?;
            let before = row
                .snapshot_before
                .as_ref()
                .ok_or_else(ServerError::internal_error)?;
            let expected_ts = row
                .snapshot_after
                .as_ref()
                .and_then(|v| v.get("updated_at"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let cur_ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT updated_at FROM simmock_api_examples WHERE id = $1 FOR UPDATE",
            )
            .bind(ex_id)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(ts) = cur_ts else {
                return Err(ServerError::conflict(
                    "目标示例已被删除，无法撤回",
                    "Target example no longer exists; cannot undo",
                ));
            };
            if ts.to_rfc3339() != expected_ts {
                return Err(ServerError::conflict(
                    "目标示例在应用后已被再次修改，禁止静默覆盖撤回",
                    "Target example was modified after apply; undo conflict detected",
                ));
            }
            let prev_body = before["response_body"].as_str().unwrap_or("");
            let prev_steps = before["pre_steps"].clone();
            sqlx::query(
                "UPDATE simmock_api_examples
                 SET response_body = $2, pre_steps = $3, latest_version_no = latest_version_no + 1, updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(ex_id)
            .bind(prev_body)
            .bind(prev_steps)
            .execute(&mut *tx)
            .await?;
        }
        "project_create" => {
            let pid = row.target_id.ok_or_else(ServerError::internal_error)?;
            sqlx::query("DELETE FROM simmock_projects WHERE id = $1 AND owner_id = $2")
                .bind(pid)
                .bind(user.user_id)
                .execute(&mut *tx)
                .await?;
        }
        "sql_operation" => {
            let op_id = row.target_id.ok_or_else(ServerError::internal_error)?;
            let before = row.snapshot_before.as_ref().unwrap_or(&Value::Null);
            if before.is_null() {
                let expected_ts = row
                    .snapshot_after
                    .as_ref()
                    .and_then(|v| v.get("updated_at"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let cur_ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                    "SELECT updated_at FROM simmock_bank_operations WHERE id = $1 FOR UPDATE",
                )
                .bind(op_id)
                .fetch_optional(&mut *tx)
                .await?;
                let Some(ts) = cur_ts else {
                    return Err(ServerError::conflict(
                        "目标 SQL 操作已不存在，无法撤回创建",
                        "Target SQL operation no longer exists; cannot undo creation",
                    ));
                };
                if !expected_ts.is_empty() && ts.to_rfc3339() != expected_ts {
                    return Err(ServerError::conflict(
                        "目标 SQL 操作在创建后已被修改，禁止覆盖撤回",
                        "Target SQL operation was modified after creation; undo conflict",
                    ));
                }
                sqlx::query("DELETE FROM simmock_bank_operations WHERE id = $1")
                    .bind(op_id)
                    .execute(&mut *tx)
                    .await?;
            } else {
                let expected_ts = row
                    .snapshot_after
                    .as_ref()
                    .and_then(|v| v.get("updated_at"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let cur_ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                    "SELECT updated_at FROM simmock_bank_operations WHERE id = $1 FOR UPDATE",
                )
                .bind(op_id)
                .fetch_optional(&mut *tx)
                .await?;
                let Some(ts) = cur_ts else {
                    return Err(ServerError::conflict(
                        "目标 SQL 操作已不存在，无法撤回",
                        "Target SQL operation no longer exists; cannot undo",
                    ));
                };
                if ts.to_rfc3339() != expected_ts {
                    return Err(ServerError::conflict(
                        "目标 SQL 操作在应用后已被修改，撤回冲突",
                        "Target SQL operation was modified after apply; undo conflict",
                    ));
                }
                let prev_sql = before.get("sql_text").and_then(Value::as_str);
                sqlx::query(
                    "UPDATE simmock_bank_operations SET sql_text = $2, updated_at = NOW() WHERE id = $1",
                )
                .bind(op_id)
                .bind(prev_sql)
                .execute(&mut *tx)
                .await?;
            }
        }
        _ => {
            return Err(ServerError::conflict(
                "该类型动作（如级联删除）不支持一键撤回",
                "This action type (such as cascading delete) does not support automatic undo",
            ));
        }
    }

    sqlx::query(
        "UPDATE simmock_ai_actions
         SET action_type = 'undone', status = 'undone', undone_at = NOW()
         WHERE id = $1",
    )
    .bind(row.id)
    .execute(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(principal, "ai_action.undo", &row.target_type)
            .with_project_id(row.project_id)
            .with_target_id(row.id.to_string())
            .with_detail(json!({ "capability": row.capability }))
            .with_request_id(Some(request_id.to_string()))
            .with_client_ip(client_ip.map(str::to_string)),
    )
    .await?;

    tx.commit().await?;
    Ok(row.project_id)
}
