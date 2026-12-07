use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use simmock_runner::validate_sql_access;
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::ai::{canonical_sha256_hex, constant_time_str_eq, sha256_hex};
use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, AuthPrincipal, ProjectRole};
use crate::bank::validate_bank_key;
use crate::error::ServerError;
use crate::routers::ai_assistant::load_user_ai_permissions;
use crate::routers::validate_max_chars;

pub const VALID_WORKFLOW_TOOLS: &[&str] = &[
    "create_directory",
    "create_api",
    "create_example",
    "update_example",
    "create_bank_operation",
    "delete_example",
    "delete_api",
];

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PlannedStepInput {
    pub step_key: String,
    pub tool_name: String,
    #[serde(default = "empty_json_obj")]
    pub input: Value,
    #[serde(default)]
    pub depends_on: Vec<String>,
}

fn empty_json_obj() -> Value {
    json!({})
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ClarificationItem {
    pub key: String,
    pub prompt: String,
    #[serde(default = "default_true")]
    pub required: bool,
    #[serde(default)]
    pub step_id: Option<String>,
    #[serde(default)]
    pub field_path: Option<String>,
    #[serde(default)]
    pub answered: bool,
    #[serde(default)]
    pub answer: Option<Value>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct WorkflowTaskRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub conversation_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
    pub request_text: String,
    pub context_json: Option<Value>,
    pub goal: String,
    pub summary: String,
    pub plan_json: Value,
    pub plan_version: i32,
    pub status: String,
    pub cancel_requested: bool,
    pub pause_requested: bool,
    pub revision: i32,
    pub proposed_plan_json: Option<Value>,
    pub proposed_revision: Option<i32>,
    pub replan_feedback: Option<String>,
    pub replan_error_json: Option<Value>,
    pub replan_target_key: Option<String>,
    pub completed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct WorkflowStepRow {
    pub id: Uuid,
    pub task_id: Uuid,
    pub step_key: String,
    pub tool_name: String,
    pub input_json: Value,
    pub dependency_keys: Value,
    pub status: String,
    pub approval_digest: Option<String>,
    pub approved_at: Option<DateTime<Utc>>,
    pub output_json: Option<Value>,
    pub error_code: Option<String>,
    pub error_detail: Option<Value>,
    pub attempts: i32,
    pub idempotency_key: String,
    pub impact_digest: Option<String>,
    pub body_text: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct WorkflowEffectRow {
    pub id: Uuid,
    pub effect_identity: String,
    pub task_id: Option<Uuid>,
    pub step_key: String,
    pub effect_ordinal: i32,
    pub generation: i32,
    pub tool_name: Option<String>,
    pub input_digest: String,
    pub state: String,
    pub attempt_no: i32,
    pub scope_epoch: i32,
    pub reconcile_kind: Option<String>,
    pub approval_record_id: Option<Uuid>,
    pub effect_scope_key: String,
    pub user_id: Option<Uuid>,
    pub conversation_id: Option<Uuid>,
    pub dispatched_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct EffectScopeRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub effect_scope_key: String,
    pub active_effect_id: Option<Uuid>,
    pub epoch: i32,
    pub state_version: i32,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FourDigests {
    pub input_digest: String,
    pub preview_digest: String,
    pub target_snapshot_digest: String,
    pub permission_snapshot_digest: String,
    pub approval_digest: String,
}

#[must_use]
pub fn tool_required_permission_action(tool_name: &str) -> &'static str {
    match tool_name {
        "create_directory" | "create_api" | "create_example" | "create_bank_operation" => "create",
        "update_example" => "update",
        "delete_example" | "delete_api" => "delete",
        _ => "unknown",
    }
}

#[must_use]
pub fn is_delete_tool(tool_name: &str) -> bool {
    matches!(tool_name, "delete_example" | "delete_api")
}

#[must_use]
pub fn workflow_scope_key(project_id: Option<Uuid>) -> String {
    match project_id {
        Some(pid) => format!("project:{pid}"),
        None => "global".to_string(),
    }
}

#[must_use]
pub fn random_token_hex(prefix: &str) -> String {
    let mut raw = [0u8; 20];
    OsRng.fill_bytes(&mut raw);
    format!("{prefix}{}", hex::encode(raw))
}

/// Validates step keys, tools, non-empty object inputs, and DAG acyclicity.
pub fn validate_step_dag(steps: &[PlannedStepInput]) -> Result<(), ServerError> {
    if steps.is_empty() || steps.len() > 30 {
        return Err(ServerError::validation_failed(
            "工作流计划步骤数必须在 1 ~ 30 之间",
            "Workflow plan must contain between 1 and 30 steps",
        ));
    }

    let mut seen = HashSet::new();
    for step in steps {
        let key = step.step_key.trim();
        if key != step.step_key
            || key.is_empty()
            || key.len() > 48
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(ServerError::validation_failed(
                format!("步骤标识 `{}` 格式无效（不能包含首尾空白）", step.step_key),
                format!("Invalid step_key `{}` (no leading/trailing whitespace)", step.step_key),
            ));
        }
        for dep in &step.depends_on {
            if dep != dep.trim() {
                return Err(ServerError::validation_failed(
                    format!("依赖步骤标识 `{dep}` 不能包含首尾空白"),
                    format!("Dependency `{dep}` must not have leading/trailing whitespace"),
                ));
            }
        }
        if !seen.insert(key.to_string()) {
            return Err(ServerError::validation_failed(
                format!("存在重复步骤标识 `{key}`"),
                format!("Duplicate step_key `{key}`"),
            ));
        }
        if !VALID_WORKFLOW_TOOLS.contains(&step.tool_name.as_str()) {
            return Err(ServerError::validation_failed(
                format!("不支持的工作流工具 `{}`", step.tool_name),
                format!("Unsupported workflow tool `{}`", step.tool_name),
            ));
        }
        if !step.input.is_object() {
            return Err(ServerError::validation_failed(
                format!("步骤 `{key}` 的 input 必须为 JSON 对象"),
                format!("Step `{key}` input must be a JSON object"),
            ));
        }
    }

    let mut adj: HashMap<&str, Vec<&str>> = HashMap::new();
    for step in steps {
        for dep in &step.depends_on {
            if dep == step.step_key.as_str() {
                return Err(ServerError::validation_failed(
                    format!("步骤 `{}` 不能依赖自身", step.step_key),
                    format!("Step `{}` cannot depend on itself", step.step_key),
                ));
            }
            if !seen.contains(dep.as_str()) {
                return Err(ServerError::validation_failed(
                    format!("步骤 `{}` 引用了未知前置依赖 `{dep}`", step.step_key),
                    format!("Step `{}` references unknown dependency `{dep}`", step.step_key),
                ));
            }
        }
        adj.insert(
            step.step_key.as_str(),
            step.depends_on.iter().map(String::as_str).collect(),
        );
    }

    // Kahn topological cycle check
    let mut state: HashMap<&str, u8> = HashMap::new(); // 0=unvisited, 1=visiting, 2=visited
    fn dfs<'a>(
        node: &'a str,
        adj: &HashMap<&'a str, Vec<&'a str>>,
        state: &mut HashMap<&'a str, u8>,
    ) -> Result<(), ServerError> {
        match state.get(node).copied().unwrap_or(0) {
            1 => {
                return Err(ServerError::validation_failed(
                    "工作流步骤依赖存在循环，请修正 DAG",
                    "Workflow step dependencies contain a cycle",
                ));
            }
            2 => return Ok(()),
            _ => {}
        }
        state.insert(node, 1);
        if let Some(deps) = adj.get(node) {
            for dep in deps {
                dfs(dep, adj, state)?;
            }
        }
        state.insert(node, 2);
        Ok(())
    }

    for step in steps {
        dfs(step.step_key.as_str(), &adj, &mut state)?;
    }

    Ok(())
}

/// Computes `allowed_actions` deterministically from task, step, and effect states.
#[must_use]
pub fn compute_allowed_actions(
    task: &WorkflowTaskRow,
    steps: &[WorkflowStepRow],
    effects: &[WorkflowEffectRow],
    scopes: &[EffectScopeRow],
) -> Vec<String> {
    let mut actions = Vec::new();
    match task.status.as_str() {
        "awaiting_outline" => {
            actions.push("outline_confirm".to_string());
            actions.push("outline_revise".to_string());
            actions.push("cancel".to_string());
        }
        "awaiting_clarification" => {
            actions.push("answer_clarifications".to_string());
            actions.push("cancel".to_string());
        }
        "replanning" => {
            if task.proposed_plan_json.is_some() {
                actions.push("replan_confirm".to_string());
                actions.push("replan_reject".to_string());
            } else {
                actions.push("replan_run".to_string());
                actions.push("replan_reject".to_string());
            }
            actions.push("cancel".to_string());
        }
        "awaiting_reconcile" => {
            actions.push("reconcile".to_string());
            actions.push("cancel".to_string());
        }
        "paused" => {
            actions.push("resume".to_string());
            actions.push("cancel".to_string());
        }
        "awaiting_approval" | "running" | "failed" => {
            let has_ambiguous = effects.iter().any(|e| e.state == "ambiguous");
            if has_ambiguous {
                actions.push("reconcile".to_string());
            } else if steps.iter().any(|s| s.status == "approved" || s.status == "pending") {
                actions.push("run".to_string());
            }
            if steps
                .iter()
                .any(|s| matches!(s.status.as_str(), "awaiting_approval" | "rejected" | "failed"))
            {
                actions.push("approve".to_string());
                actions.push("reject".to_string());
            }
            actions.push("pause".to_string());
            actions.push("cancel".to_string());
        }
        _ => {}
    }

    // Undo available if top-of-epoch succeeded effect exists with unlocked scope.
    let scope_epochs: HashMap<&str, (i32, Option<Uuid>)> = scopes
        .iter()
        .map(|s| (s.effect_scope_key.as_str(), (s.epoch, s.active_effect_id)))
        .collect();
    if effects.iter().any(|e| {
        e.state == "succeeded"
            && scope_epochs
                .get(e.effect_scope_key.as_str())
                .is_some_and(|(ep, active)| active.is_none() && *ep == e.scope_epoch)
    }) {
        actions.push("undo_effect".to_string());
    }
    actions
}

/// Computes the 4-digest approval bundle + composite `approval_digest`.
pub async fn compute_step_four_digests(
    pool: &PgPool,
    principal: &AuthPrincipal,
    project_id: Option<Uuid>,
    tool_name: &str,
    input_json: &Value,
    plan_revision: i32,
) -> Result<FourDigests, ServerError> {
    let user = principal.require_user()?;
    let input_digest = canonical_sha256_hex(input_json)?;
    let preview_digest = canonical_sha256_hex(&json!({
        "tool_name": tool_name,
        "input": input_json
    }))?;

    let target_snapshot_digest =
        compute_live_target_snapshot_digest(pool, project_id, tool_name, input_json).await?;

    let perms = load_user_ai_permissions(pool, user.user_id).await?;
    let project_role = if let Some(pid) = project_id {
        let proj = resolve_project(pool, &pid.to_string()).await?;
        let access = authorize_project_access(pool, principal, &proj, ProjectRole::Viewer).await?;
        Some(format!(
            "{:?}:public={}:super={}",
            access.effective_role, access.via_public_read, access.via_super_admin
        ))
    } else {
        None
    };

    let permission_snapshot_digest = canonical_sha256_hex(&json!({
        "user_id": user.user_id,
        "is_super_admin": user.is_super_admin,
        "project_role": project_role,
        "allow_create": perms.allow_create,
        "allow_update": perms.allow_update,
        "allow_delete": perms.allow_delete,
        "allow_datasource_query": perms.allow_datasource_query
    }))?;

    let approval_digest = canonical_sha256_hex(&json!({
        "input_digest": input_digest,
        "preview_digest": preview_digest,
        "target_snapshot_digest": target_snapshot_digest,
        "permission_snapshot_digest": permission_snapshot_digest,
        "plan_revision": plan_revision
    }))?;

    Ok(FourDigests {
        input_digest,
        preview_digest,
        target_snapshot_digest,
        permission_snapshot_digest,
        approval_digest,
    })
}

async fn compute_live_target_snapshot_digest(
    pool: &PgPool,
    project_id: Option<Uuid>,
    tool_name: &str,
    input_json: &Value,
) -> Result<String, ServerError> {
    let proj_ts: Option<DateTime<Utc>> = if let Some(pid) = project_id {
        sqlx::query_scalar("SELECT updated_at FROM simmock_projects WHERE id = $1")
            .bind(pid)
            .fetch_optional(pool)
            .await?
    } else {
        None
    };

    let snap = match tool_name {
        "update_example" | "delete_example" => {
            if let Some(ex_id_str) = input_json.get("example_id").and_then(Value::as_str) {
                if ex_id_str.starts_with("$ref:") {
                    json!({ "project_id": project_id, "ref": ex_id_str })
                } else {
                    let ex_id = Uuid::parse_str(ex_id_str).map_err(|_| {
                        ServerError::validation_failed(
                            "example_id 格式无效",
                            "Invalid `example_id` UUID",
                        )
                    })?;
                    let row: Option<(String, String, DateTime<Utc>)> = sqlx::query_as(
                        "SELECT ex.name, ex.response_body, ex.updated_at
                         FROM simmock_api_examples ex
                         JOIN simmock_apis a ON a.id = ex.api_id
                         WHERE ex.id = $1 AND ($2::uuid IS NULL OR a.project_id = $2)",
                    )
                    .bind(ex_id)
                    .bind(project_id)
                    .fetch_optional(pool)
                    .await?;
                    let Some((name, body, updated_at)) = row else {
                        return Err(ServerError::not_found(
                            "目标示例不存在",
                            "Target example not found",
                        ));
                    };
                    json!({
                        "example_id": ex_id,
                        "name": name,
                        "body_sha": sha256_hex(body.as_bytes()),
                        "updated_at": updated_at.to_rfc3339()
                    })
                }
            } else {
                json!({ "project_id": project_id, "proj_ts": proj_ts.map(|t| t.to_rfc3339()) })
            }
        }
        "delete_api" | "create_example" => {
            if let Some(api_id_str) = input_json.get("api_id").and_then(Value::as_str) {
                if api_id_str.starts_with("$ref:") {
                    json!({ "project_id": project_id, "ref": api_id_str })
                } else {
                    let api_id = Uuid::parse_str(api_id_str).map_err(|_| {
                        ServerError::validation_failed("api_id 格式无效", "Invalid `api_id` UUID")
                    })?;
                    let row: Option<(String, DateTime<Utc>, i64)> = sqlx::query_as(
                        "SELECT a.path, a.updated_at,
                                (SELECT COUNT(*) FROM simmock_api_examples ex WHERE ex.api_id = a.id)
                         FROM simmock_apis a
                         WHERE a.id = $1 AND ($2::uuid IS NULL OR a.project_id = $2)",
                    )
                    .bind(api_id)
                    .bind(project_id)
                    .fetch_optional(pool)
                    .await?;
                    let Some((path, updated_at, ex_count)) = row else {
                        return Err(ServerError::not_found("目标接口不存在", "Target API not found"));
                    };
                    json!({
                        "api_id": api_id,
                        "path": path,
                        "ex_count": ex_count,
                        "updated_at": updated_at.to_rfc3339()
                    })
                }
            } else {
                json!({ "project_id": project_id, "proj_ts": proj_ts.map(|t| t.to_rfc3339()) })
            }
        }
        _ => json!({
            "project_id": project_id,
            "tool": tool_name,
            "proj_exists": proj_ts.is_some()
        }),
    };

    canonical_sha256_hex(&snap)
}

/// Checks user permissions and project membership strictly for a workflow step tool.
pub async fn check_step_permissions(
    pool: &PgPool,
    principal: &AuthPrincipal,
    project_id: Option<Uuid>,
    tool_name: &str,
) -> Result<Uuid, ServerError> {
    let user = principal.require_user()?;
    let pid = project_id.ok_or_else(|| {
        ServerError::validation_failed(
            "工作流执行步骤需要关联项目 (project_id)",
            "Workflow execution step requires a project_id",
        )
    })?;
    let proj = resolve_project(pool, &pid.to_string()).await?;
    authorize_project_access(pool, principal, &proj, ProjectRole::Member).await?;

    let perms = load_user_ai_permissions(pool, user.user_id).await?;
    let action = tool_required_permission_action(tool_name);
    let ok = match action {
        "create" => perms.allow_create,
        "update" => perms.allow_update,
        "delete" => perms.allow_delete,
        _ => false,
    };
    if !ok {
        return Err(ServerError::forbidden(
            format!("当前用户未开启 `{tool_name}` 所需的 AI `{action}` 权限"),
            format!("User AI permission `allow_{action}` required for `{tool_name}` is disabled"),
        ));
    }
    if tool_name == "create_bank_operation" && !perms.allow_datasource_query {
        return Err(ServerError::forbidden(
            "当前用户未开启 AI 数据源 SQL 权限 (allow_datasource_query=false)",
            "User AI permission `allow_datasource_query` is disabled",
        ));
    }
    Ok(pid)
}

/// Resolves `$ref:<step_key>.output.<field>` placeholders recursively using prior step outputs.
pub fn resolve_step_refs(
    val: &Value,
    step_outputs: &HashMap<String, Value>,
) -> Result<Value, ServerError> {
    match val {
        Value::String(s) if s.starts_with("$ref:") => {
            let expr = s.trim_start_matches("$ref:");
            let parts: Vec<&str> = expr.split('.').collect();
            if parts.len() < 2 {
                return Err(ServerError::validation_failed(
                    format!("无效的步骤引用语法 `{s}`"),
                    format!("Invalid step reference syntax `{s}`"),
                ));
            }
            let dep_key = parts[0];
            let Some(out_val) = step_outputs.get(dep_key) else {
                return Err(ServerError::conflict(
                    format!("前置步骤 `{dep_key}` 尚无输出，无法解析 `{s}`"),
                    format!("Predecessor step `{dep_key}` has no output for `{s}`"),
                ));
            };
            let field_path = if parts.len() >= 3 && parts[1] == "output" {
                &parts[2..]
            } else {
                &parts[1..]
            };
            let mut cur = out_val;
            for seg in field_path {
                cur = cur.get(*seg).ok_or_else(|| {
                    ServerError::validation_failed(
                        format!("前置步骤 `{dep_key}` 输出缺少字段 `{seg}`"),
                        format!("Step `{dep_key}` output missing field `{seg}`"),
                    )
                })?;
            }
            Ok(cur.clone())
        }
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                out.insert(k.clone(), resolve_step_refs(v, step_outputs)?);
            }
            Ok(Value::Object(out))
        }
        Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for v in arr {
                out.push(resolve_step_refs(v, step_outputs)?);
            }
            Ok(Value::Array(out))
        }
        other => Ok(other.clone()),
    }
}

/// Executes a concrete workflow step mutation and returns `(target_type, target_id, output_json, snapshot_before, snapshot_after)`.
pub async fn execute_workflow_tool_tx(
    tx: &mut Transaction<'_, Postgres>,
    project_id: Uuid,
    tool_name: &str,
    input: &Value,
) -> Result<(String, Option<Uuid>, Value, Value, Value), ServerError> {
    match tool_name {
        "create_directory" => {
            let raw_path = input.get("path").and_then(Value::as_str).unwrap_or("").trim();
            if raw_path.is_empty() {
                return Err(ServerError::validation_failed(
                    "目录路径 path 不能为空",
                    "Directory `path` must not be empty",
                ));
            }
            let clean_path = format!("/{}", raw_path.trim_matches('/'));
            let name = input
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| clean_path.rsplit('/').next().unwrap_or("dir"))
                .to_string();
            validate_max_chars(&name, 120, "目录名称", "name")?;
            let dir_id: Uuid = sqlx::query_scalar(
                "INSERT INTO simmock_directories (project_id, path, name)
                 VALUES ($1, $2, $3)
                 RETURNING id",
            )
            .bind(project_id)
            .bind(&clean_path)
            .bind(&name)
            .fetch_one(&mut **tx)
            .await?;
            Ok((
                "directory".to_string(),
                Some(dir_id),
                json!({ "directory_id": dir_id, "path": clean_path, "name": name }),
                Value::Null,
                json!({ "kind": "create_directory", "directory_id": dir_id, "project_id": project_id }),
            ))
        }
        "create_api" => {
            let protocol = input
                .get("protocol")
                .and_then(Value::as_str)
                .unwrap_or("http")
                .trim()
                .to_ascii_lowercase();
            let method = input
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or("GET")
                .trim()
                .to_ascii_uppercase();
            let raw_path = input.get("path").and_then(Value::as_str).unwrap_or("/").trim();
            let path = if raw_path.starts_with('/') {
                raw_path.to_string()
            } else {
                format!("/{raw_path}")
            };
            let name = input
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&path)
                .to_string();
            validate_max_chars(&name, 120, "接口名称", "name")?;
            let dir_id = input
                .get("directory_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok());
            let api_id: Uuid = sqlx::query_scalar(
                "INSERT INTO simmock_apis (project_id, directory_id, protocol, method, path, name)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 RETURNING id",
            )
            .bind(project_id)
            .bind(dir_id)
            .bind(&protocol)
            .bind(&method)
            .bind(&path)
            .bind(&name)
            .fetch_one(&mut **tx)
            .await?;
            Ok((
                "api".to_string(),
                Some(api_id),
                json!({ "api_id": api_id, "protocol": protocol, "method": method, "path": path }),
                Value::Null,
                json!({ "kind": "create_api", "api_id": api_id, "project_id": project_id }),
            ))
        }
        "create_example" => {
            let api_id_str = input.get("api_id").and_then(Value::as_str).ok_or_else(|| {
                ServerError::validation_failed(
                    "create_example 必须提供 api_id",
                    "`create_example` requires `api_id`",
                )
            })?;
            let api_id = Uuid::parse_str(api_id_str).map_err(|_| {
                ServerError::validation_failed("api_id 必须为 UUID", "`api_id` must be a UUID")
            })?;
            let owns: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM simmock_apis WHERE id = $1 AND project_id = $2",
            )
            .bind(api_id)
            .bind(project_id)
            .fetch_optional(&mut **tx)
            .await?;
            if owns.is_none() {
                return Err(ServerError::not_found(
                    "目标接口不存在或不属于当前项目",
                    "Target API not found in project",
                ));
            }
            let name = input
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Default Stub")
                .to_string();
            let status_code = i32::try_from(
                input
                    .get("status_code")
                    .and_then(Value::as_i64)
                    .unwrap_or(200)
                    .clamp(100, 599),
            )
            .unwrap_or(200);
            let response_body = match input.get("response_body") {
                Some(Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
                None => "{}".to_string(),
            };
            let is_default = input
                .get("is_default")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let ex_id: Uuid = sqlx::query_scalar(
                "INSERT INTO simmock_api_examples (api_id, name, status_code, response_body, is_default)
                 VALUES ($1, $2, $3, $4, $5)
                 RETURNING id",
            )
            .bind(api_id)
            .bind(&name)
            .bind(status_code)
            .bind(&response_body)
            .bind(is_default)
            .fetch_one(&mut **tx)
            .await?;
            Ok((
                "example".to_string(),
                Some(ex_id),
                json!({ "example_id": ex_id, "api_id": api_id, "name": name }),
                Value::Null,
                json!({ "kind": "create_example", "example_id": ex_id, "api_id": api_id }),
            ))
        }
        "update_example" => {
            let ex_id_str = input.get("example_id").and_then(Value::as_str).ok_or_else(|| {
                ServerError::validation_failed(
                    "update_example 必须提供 example_id",
                    "`update_example` requires `example_id`",
                )
            })?;
            let ex_id = Uuid::parse_str(ex_id_str).map_err(|_| {
                ServerError::validation_failed(
                    "example_id 必须为 UUID",
                    "`example_id` must be a UUID",
                )
            })?;
            let prev: Option<(String, i32)> = sqlx::query_as(
                "SELECT ex.response_body, ex.status_code
                 FROM simmock_api_examples ex
                 JOIN simmock_apis a ON a.id = ex.api_id
                 WHERE ex.id = $1 AND a.project_id = $2
                 FOR UPDATE",
            )
            .bind(ex_id)
            .bind(project_id)
            .fetch_optional(&mut **tx)
            .await?;
            let Some((prev_body, prev_status)) = prev else {
                return Err(ServerError::not_found(
                    "目标示例不存在或不属于当前项目",
                    "Target example not found in project",
                ));
            };
            let new_body = match input.get("response_body") {
                Some(Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
                None => prev_body.clone(),
            };
            let new_status = i32::try_from(
                input
                    .get("status_code")
                    .and_then(Value::as_i64)
                    .unwrap_or(i64::from(prev_status))
                    .clamp(100, 599),
            )
            .unwrap_or(prev_status);

            let updated_at: DateTime<Utc> = sqlx::query_scalar(
                "UPDATE simmock_api_examples
                 SET response_body = $2, status_code = $3, latest_version_no = latest_version_no + 1, updated_at = NOW()
                 WHERE id = $1
                 RETURNING updated_at",
            )
            .bind(ex_id)
            .bind(&new_body)
            .bind(new_status)
            .fetch_one(&mut **tx)
            .await?;

            Ok((
                "example".to_string(),
                Some(ex_id),
                json!({ "example_id": ex_id, "status_code": new_status }),
                json!({
                    "kind": "update_example",
                    "example_id": ex_id,
                    "response_body": prev_body,
                    "status_code": prev_status
                }),
                json!({
                    "kind": "update_example",
                    "example_id": ex_id,
                    "response_body": new_body,
                    "status_code": new_status,
                    "updated_at": updated_at.to_rfc3339()
                }),
            ))
        }
        "create_bank_operation" => {
            let name = input
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Workflow Query")
                .to_string();
            let sql_text = input
                .get("sql_text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if sql_text.is_empty() {
                return Err(ServerError::validation_failed(
                    "sql_text 不能为空",
                    "`sql_text` must not be empty",
                ));
            }
            validate_sql_access(&sql_text, false).map_err(|err| {
                ServerError::validation_failed(err.zh, err.en)
            })?;
            let ds_id = input
                .get("datasource_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok());
            if let Some(ds) = ds_id {
                let valid: Option<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM simmock_data_sources WHERE id = $1 AND project_id = $2",
                )
                .bind(ds)
                .bind(project_id)
                .fetch_optional(&mut **tx)
                .await?;
                if valid.is_none() {
                    return Err(ServerError::not_found(
                        "数据源不属于当前项目",
                        "Datasource not found in project",
                    ));
                }
            }
            let key = validate_bank_key(
                &format!("wf_sql_{}", &Uuid::new_v4().simple().to_string()[..12]),
                "操作 key",
                "key",
            )?;
            let op_id: Uuid = sqlx::query_scalar(
                "INSERT INTO simmock_bank_operations (project_id, key, name, op_type, datasource_id, sql_text, is_write)
                 VALUES ($1, $2, $3, 'db_query', $4, $5, FALSE)
                 RETURNING id",
            )
            .bind(project_id)
            .bind(&key)
            .bind(&name)
            .bind(ds_id)
            .bind(&sql_text)
            .fetch_one(&mut **tx)
            .await?;
            Ok((
                "bank_operation".to_string(),
                Some(op_id),
                json!({ "operation_id": op_id, "key": key, "name": name }),
                Value::Null,
                json!({ "kind": "create_bank_operation", "operation_id": op_id, "project_id": project_id }),
            ))
        }
        "delete_example" => {
            let ex_id_str = input.get("example_id").and_then(Value::as_str).ok_or_else(|| {
                ServerError::validation_failed(
                    "delete_example 必须提供 example_id",
                    "`delete_example` requires `example_id`",
                )
            })?;
            let ex_id = Uuid::parse_str(ex_id_str).map_err(|_| {
                ServerError::validation_failed("example_id 格式无效", "Invalid `example_id`")
            })?;
            let snap: Option<(Uuid, String, i32, String, bool)> = sqlx::query_as(
                "SELECT ex.api_id, ex.name, ex.status_code, ex.response_body, ex.is_default
                 FROM simmock_api_examples ex
                 JOIN simmock_apis a ON a.id = ex.api_id
                 WHERE ex.id = $1 AND a.project_id = $2
                 FOR UPDATE",
            )
            .bind(ex_id)
            .bind(project_id)
            .fetch_optional(&mut **tx)
            .await?;
            let Some((api_id, name, status_code, response_body, is_default)) = snap else {
                return Err(ServerError::not_found(
                    "待删除示例不存在",
                    "Example to delete not found",
                ));
            };
            sqlx::query("DELETE FROM simmock_api_examples WHERE id = $1")
                .bind(ex_id)
                .execute(&mut **tx)
                .await?;
            Ok((
                "example".to_string(),
                Some(ex_id),
                json!({ "deleted_example_id": ex_id }),
                json!({
                    "kind": "delete_example",
                    "example_id": ex_id,
                    "api_id": api_id,
                    "name": name,
                    "status_code": status_code,
                    "response_body": response_body,
                    "is_default": is_default
                }),
                json!({ "kind": "delete_example", "deleted_example_id": ex_id }),
            ))
        }
        "delete_api" => {
            let api_id_str = input.get("api_id").and_then(Value::as_str).ok_or_else(|| {
                ServerError::validation_failed(
                    "delete_api 必须提供 api_id",
                    "`delete_api` requires `api_id`",
                )
            })?;
            let api_id = Uuid::parse_str(api_id_str).map_err(|_| {
                ServerError::validation_failed("api_id 格式无效", "Invalid `api_id`")
            })?;
            let snap: Option<(String, String, String, String)> = sqlx::query_as(
                "SELECT protocol, method, path, name FROM simmock_apis WHERE id = $1 AND project_id = $2 FOR UPDATE",
            )
            .bind(api_id)
            .bind(project_id)
            .fetch_optional(&mut **tx)
            .await?;
            let Some((protocol, method, path, name)) = snap else {
                return Err(ServerError::not_found(
                    "待删除接口不存在",
                    "API to delete not found",
                ));
            };
            sqlx::query("DELETE FROM simmock_apis WHERE id = $1")
                .bind(api_id)
                .execute(&mut **tx)
                .await?;
            Ok((
                "api".to_string(),
                Some(api_id),
                json!({ "deleted_api_id": api_id }),
                json!({
                    "kind": "delete_api",
                    "api_id": api_id,
                    "project_id": project_id,
                    "protocol": protocol,
                    "method": method,
                    "path": path,
                    "name": name
                }),
                json!({ "kind": "delete_api", "deleted_api_id": api_id }),
            ))
        }
        other => Err(ServerError::validation_failed(
            format!("未知工具 `{other}`"),
            format!("Unknown tool `{other}`"),
        )),
    }
}

/// Restores `snapshot_before` cleanly during LIFO Effect Undo inside an open transaction.
pub async fn undo_workflow_effect_tx(
    tx: &mut Transaction<'_, Postgres>,
    principal: &AuthPrincipal,
    snapshot_before: &Value,
    snapshot_after: &Value,
    request_id: &str,
    client_ip: Option<&str>,
) -> Result<(), ServerError> {
    let kind = snapshot_after
        .get("kind")
        .or_else(|| snapshot_before.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or("");

    match kind {
        "create_directory" => {
            let dir_id = Uuid::parse_str(snapshot_after["directory_id"].as_str().unwrap_or(""))
                .map_err(|_| ServerError::internal_error())?;
            sqlx::query("DELETE FROM simmock_directories WHERE id = $1")
                .bind(dir_id)
                .execute(&mut **tx)
                .await?;
        }
        "create_api" => {
            let api_id = Uuid::parse_str(snapshot_after["api_id"].as_str().unwrap_or(""))
                .map_err(|_| ServerError::internal_error())?;
            sqlx::query("DELETE FROM simmock_apis WHERE id = $1")
                .bind(api_id)
                .execute(&mut **tx)
                .await?;
        }
        "create_example" => {
            let ex_id = Uuid::parse_str(snapshot_after["example_id"].as_str().unwrap_or(""))
                .map_err(|_| ServerError::internal_error())?;
            sqlx::query("DELETE FROM simmock_api_examples WHERE id = $1")
                .bind(ex_id)
                .execute(&mut **tx)
                .await?;
        }
        "create_bank_operation" => {
            let op_id = Uuid::parse_str(snapshot_after["operation_id"].as_str().unwrap_or(""))
                .map_err(|_| ServerError::internal_error())?;
            sqlx::query("DELETE FROM simmock_bank_operations WHERE id = $1")
                .bind(op_id)
                .execute(&mut **tx)
                .await?;
        }
        "update_example" => {
            let ex_id = Uuid::parse_str(snapshot_before["example_id"].as_str().unwrap_or(""))
                .map_err(|_| ServerError::internal_error())?;
            let expected_ts = snapshot_after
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
                    "目标示例已不存在，无法撤回该步骤副作用",
                    "Target example no longer exists; cannot undo effect",
                ));
            };
            if ts.to_rfc3339() != expected_ts {
                return Err(ServerError::conflict(
                    "目标示例已被后续操作修改，无法撤回旧副作用",
                    "Target example was modified after this effect; cannot undo",
                ));
            }
            let prev_body = snapshot_before["response_body"].as_str().unwrap_or("");
            let prev_status = i32::try_from(
                snapshot_before["status_code"]
                    .as_i64()
                    .unwrap_or(200),
            )
            .unwrap_or(200);
            sqlx::query(
                "UPDATE simmock_api_examples
                 SET response_body = $2, status_code = $3, latest_version_no = latest_version_no + 1, updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(ex_id)
            .bind(prev_body)
            .bind(prev_status)
            .execute(&mut **tx)
            .await?;
        }
        "delete_example" => {
            let ex_id = Uuid::parse_str(snapshot_before["example_id"].as_str().unwrap_or(""))
                .map_err(|_| ServerError::internal_error())?;
            let api_id = Uuid::parse_str(snapshot_before["api_id"].as_str().unwrap_or(""))
                .map_err(|_| ServerError::internal_error())?;
            let name = snapshot_before["name"].as_str().unwrap_or("Restored Stub");
            let status_code = i32::try_from(
                snapshot_before["status_code"].as_i64().unwrap_or(200),
            )
            .unwrap_or(200);
            let response_body = snapshot_before["response_body"].as_str().unwrap_or("{}");
            let is_default = snapshot_before["is_default"].as_bool().unwrap_or(false);
            sqlx::query(
                "INSERT INTO simmock_api_examples (id, api_id, name, status_code, response_body, is_default)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT (id) DO NOTHING",
            )
            .bind(ex_id)
            .bind(api_id)
            .bind(name)
            .bind(status_code)
            .bind(response_body)
            .bind(is_default)
            .execute(&mut **tx)
            .await?;
        }
        "delete_api" => {
            let api_id = Uuid::parse_str(snapshot_before["api_id"].as_str().unwrap_or(""))
                .map_err(|_| ServerError::internal_error())?;
            let project_id = Uuid::parse_str(snapshot_before["project_id"].as_str().unwrap_or(""))
                .map_err(|_| ServerError::internal_error())?;
            let protocol = snapshot_before["protocol"].as_str().unwrap_or("http");
            let method = snapshot_before["method"].as_str().unwrap_or("GET");
            let path = snapshot_before["path"].as_str().unwrap_or("/");
            let name = snapshot_before["name"].as_str().unwrap_or("Restored API");
            sqlx::query(
                "INSERT INTO simmock_apis (id, project_id, protocol, method, path, name)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT (id) DO NOTHING",
            )
            .bind(api_id)
            .bind(project_id)
            .bind(protocol)
            .bind(method)
            .bind(path)
            .bind(name)
            .execute(&mut **tx)
            .await?;
        }
        _ => {
            return Err(ServerError::conflict(
                "该副作用类型不支持自动撤回",
                "Effect type does not support automatic undo",
            ));
        }
    }

    record_audit_log(
        &mut **tx,
        AuditLogEntry::from_principal(principal, "ai_workflow.undo_effect", "ai_workflow_effect")
            .with_detail(json!({ "kind": kind }))
            .with_request_id(Some(request_id.to_string()))
            .with_client_ip(client_ip.map(str::to_string)),
    )
    .await?;

    Ok(())
}

/// Checks constant-time approval digest match for a step before execution.
pub fn verify_approval_digest_match(expected: &str, recomputed: &str) -> Result<(), ServerError> {
    if !constant_time_str_eq(expected.trim(), recomputed.trim()) {
        return Err(ServerError::conflict(
            "步骤审批摘要已因目标变更或权限调整而失效，请重新确认审批",
            "Step approval digest is stale due to target or permission change; re-approve required",
        ));
    }
    Ok(())
}

/// Generates a deterministic workflow plan cleanly (supports explicit steps or goal synthesis).
#[must_use]
pub fn synthesize_default_plan_from_message(
    message: &str,
) -> (String, String, Vec<PlannedStepInput>, Vec<ClarificationItem>) {
    let trimmed = message.trim();
    let goal = trimmed.chars().take(200).collect::<String>();
    let lower = trimmed.to_ascii_lowercase();

    let steps = if lower.contains("delete") || trimmed.contains("删除") {
        vec![PlannedStepInput {
            step_key: "step_1".to_string(),
            tool_name: "delete_example".to_string(),
            input: json!({ "example_id": "" }),
            depends_on: Vec::new(),
        }]
    } else if lower.contains("sql") || trimmed.contains("查询") {
        vec![PlannedStepInput {
            step_key: "step_1".to_string(),
            tool_name: "create_bank_operation".to_string(),
            input: json!({ "name": "AI Query", "sql_text": "SELECT 1 AS ok" }),
            depends_on: Vec::new(),
        }]
    } else {
        vec![
            PlannedStepInput {
                step_key: "step_1".to_string(),
                tool_name: "create_api".to_string(),
                input: json!({
                    "name": goal.chars().take(60).collect::<String>(),
                    "protocol": "http",
                    "method": "GET",
                    "path": "/ai-generated"
                }),
                depends_on: Vec::new(),
            },
            PlannedStepInput {
                step_key: "step_2".to_string(),
                tool_name: "create_example".to_string(),
                input: json!({
                    "api_id": "$ref:step_1.output.api_id",
                    "name": "200 OK",
                    "status_code": 200,
                    "response_body": "{\"ok\":true}",
                    "is_default": true
                }),
                depends_on: vec!["step_1".to_string()],
            },
        ]
    };

    let summary = format!("Generated {}-step workflow plan for: {goal}", steps.len());
    (goal, summary, steps, Vec::new())
}
