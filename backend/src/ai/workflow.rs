use std::collections::{HashMap, HashSet};

use base64::Engine as _;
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
use crate::auth::{
    authorize_project_access, resolve_project, validate_project_code, AuthPrincipal, ProjectRecord,
    ProjectRole,
};
use crate::bank::{parse_capture_rules, validate_bank_key};
use crate::error::ServerError;
use crate::routers::ai_assistant::load_user_ai_permissions;
use crate::routers::apis::{
    compute_api_hash, validate_api_path, validate_match_type, validate_method, validate_protocol,
    ApiRecord,
};
use crate::routers::directories::{
    compute_directory_hash, normalize_directory_path, validate_directory_name, DirectoryRecord,
};
use crate::routers::examples::ExampleRecord;
use crate::routers::{
    is_foreign_key_violation, unique_violation_constraint, validate_max_chars,
};

pub const VALID_WORKFLOW_TOOLS: &[&str] = &[
    "create_project",
    "update_project",
    "delete_project",
    "create_directory",
    "update_directory",
    "delete_directory",
    "create_api",
    "update_api",
    "delete_api",
    "create_example",
    "update_example",
    "delete_example",
    "create_bank_operation",
    "update_bank_operation",
    "delete_bank_operation",
    "upsert_project_variable",
    "delete_project_variable",
    "register_asset_url",
    "try_send",
    "workflow.manual_checkpoint",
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
        "create_project"
        | "create_directory"
        | "create_api"
        | "create_example"
        | "create_bank_operation"
        | "register_asset_url" => "create",
        "update_project"
        | "update_directory"
        | "update_api"
        | "update_example"
        | "update_bank_operation"
        | "upsert_project_variable" => "update",
        "delete_project"
        | "delete_directory"
        | "delete_api"
        | "delete_example"
        | "delete_bank_operation"
        | "delete_project_variable" => "delete",
        "try_send" => "try_send",
        "workflow.manual_checkpoint" => "none",
        _ => "unknown",
    }
}

#[must_use]
pub fn is_delete_tool(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "delete_project"
            | "delete_directory"
            | "delete_api"
            | "delete_example"
            | "delete_bank_operation"
            | "delete_project_variable"
    )
}

#[must_use]
pub fn tool_requires_datasource_query(tool_name: &str) -> bool {
    matches!(tool_name, "create_bank_operation" | "update_bank_operation")
}

/// Extracts an explicit UUID `project_id` from a step input, ignoring unresolved `$ref` strings.
#[must_use]
pub fn extract_input_project_id(input: &Value) -> Option<Uuid> {
    input
        .get("project_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with("$ref:"))
        .and_then(|s| Uuid::parse_str(s).ok())
}

/// Resolves the effective project id for a step (explicit input `project_id` wins over task project).
#[must_use]
pub fn effective_project_id(task_project_id: Option<Uuid>, input: &Value) -> Option<Uuid> {
    extract_input_project_id(input).or(task_project_id)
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
    let mut push_unique = |action: &str| {
        if !actions.iter().any(|item| item == action) {
            actions.push(action.to_string());
        }
    };
    let has_ambiguous = effects.iter().any(|e| e.state == "ambiguous");
    let has_editable_step = steps.iter().any(|s| {
        matches!(
            s.status.as_str(),
            "awaiting_approval" | "failed" | "blocked" | "rejected"
        )
    });
    let has_failed_or_blocked = steps
        .iter()
        .any(|s| matches!(s.status.as_str(), "failed" | "blocked" | "rejected"));
    let has_ready_step = steps
        .iter()
        .any(|s| matches!(s.status.as_str(), "approved" | "pending"));

    match task.status.as_str() {
        "awaiting_outline" => {
            push_unique("outline_confirm");
            push_unique("outline_revise");
            push_unique("cancel");
        }
        "needs_clarification" | "awaiting_clarification" => {
            push_unique("answer_clarifications");
            push_unique("cancel");
        }
        "awaiting_plan_confirmation" => {
            push_unique("replan_confirm");
            push_unique("replan_reject");
            push_unique("cancel");
        }
        "replanning" => {
            if task.proposed_plan_json.is_some() {
                push_unique("replan_confirm");
                push_unique("replan_reject");
            } else {
                push_unique("replan_run");
                push_unique("replan_reject");
            }
            push_unique("cancel");
        }
        "awaiting_reconciliation" | "awaiting_reconcile" | "cancelled_with_effect" => {
            push_unique("reconcile");
        }
        "awaiting_checkpoint" => {
            push_unique("checkpoint_continue");
            let skippable = steps
                .iter()
                .find(|s| {
                    s.tool_name == "workflow.manual_checkpoint" && s.status == "waiting_manual"
                })
                .map(|s| {
                    s.output_json
                        .as_ref()
                        .and_then(|out| out.get("skippable"))
                        .and_then(Value::as_bool)
                        .or_else(|| {
                            s.input_json
                                .get("skippable")
                                .and_then(Value::as_bool)
                        })
                        .unwrap_or(true)
                })
                .unwrap_or(true);
            if skippable {
                push_unique("checkpoint_skip");
            }
            push_unique("cancel");
        }
        "paused" => {
            push_unique("resume");
            push_unique("cancel");
        }
        "cancelling" => {
            push_unique("cancel");
        }
        "awaiting_approval" => {
            if has_ambiguous {
                push_unique("reconcile");
            } else if has_ready_step {
                push_unique("run");
            }
            if steps
                .iter()
                .any(|s| matches!(s.status.as_str(), "awaiting_approval" | "rejected" | "failed"))
            {
                push_unique("approve");
                push_unique("reject");
            }
            push_unique("cancel");
        }
        "running" | "queued" => {
            if has_ambiguous {
                push_unique("reconcile");
            } else {
                push_unique("run");
            }
            push_unique("pause");
            push_unique("cancel");
        }
        "failed" | "blocked" => {
            if has_ambiguous {
                push_unique("reconcile");
            }
            if has_failed_or_blocked {
                push_unique("retry");
                push_unique("edit");
                push_unique("reject");
                push_unique("cancel");
            } else {
                push_unique("cancel");
            }
        }
        _ => {}
    }

    // `edit` is exposed whenever at least one editable non-completed step exists.
    if has_editable_step
        && !matches!(
            task.status.as_str(),
            "awaiting_outline"
                | "replanning"
                | "awaiting_plan_confirmation"
                | "cancelling"
                | "completed"
                | "cancelled"
                | "cancelled_with_effect"
        )
    {
        push_unique("edit");
    }
    if has_failed_or_blocked
        && !matches!(
            task.status.as_str(),
            "awaiting_outline"
                | "replanning"
                | "awaiting_plan_confirmation"
                | "cancelling"
                | "completed"
                | "cancelled"
                | "cancelled_with_effect"
        )
    {
        push_unique("retry");
    }

    // Undo available if task is in an undoable state and top-of-epoch succeeded effect exists with unlocked scope.
    let task_blocks_undo = matches!(
        task.status.as_str(),
        "cancelled"
            | "cancelled_with_effect"
            | "awaiting_reconciliation"
            | "awaiting_reconcile"
            | "running"
            | "queued"
            | "cancelling"
    );
    if !task_blocks_undo {
        let scope_epochs: HashMap<&str, (i32, Option<Uuid>)> = scopes
            .iter()
            .map(|s| (s.effect_scope_key.as_str(), (s.epoch, s.active_effect_id)))
            .collect();
        if effects.iter().any(|e| {
            e.state == "succeeded"
                && scope_epochs
                    .get(e.effect_scope_key.as_str())
                    .is_some_and(|(ep, active)| active.is_none() && *ep > 0 && *ep == e.scope_epoch)
        }) {
            push_unique("undo_effect");
        }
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

    let effective_pid = effective_project_id(project_id, input_json);
    let target_snapshot_digest =
        compute_live_target_snapshot_digest(pool, project_id, tool_name, input_json).await?;

    let perms = load_user_ai_permissions(pool, user.user_id).await?;
    let project_role = if let Some(pid) = effective_pid {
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

/// Computes a live target snapshot digest for a workflow step (expanded for projects, directories,
/// APIs, examples, and bank operations).
pub async fn compute_live_target_snapshot_digest(
    pool: &PgPool,
    project_id: Option<Uuid>,
    tool_name: &str,
    input_json: &Value,
) -> Result<String, ServerError> {
    let effective_pid = effective_project_id(project_id, input_json);
    let proj_ts: Option<DateTime<Utc>> = if let Some(pid) = effective_pid {
        sqlx::query_scalar("SELECT updated_at FROM simmock_projects WHERE id = $1")
            .bind(pid)
            .fetch_optional(pool)
            .await?
    } else {
        None
    };

    let snap = match tool_name {
        "update_project" | "delete_project" => {
            if let Some(pid) = effective_pid {
                let row: Option<(String, String, DateTime<Utc>)> = sqlx::query_as(
                    "SELECT code, name, updated_at FROM simmock_projects WHERE id = $1",
                )
                .bind(pid)
                .fetch_optional(pool)
                .await?;
                let Some((code, name, updated_at)) = row else {
                    return Err(ServerError::not_found("目标项目不存在", "Target project not found"));
                };
                json!({
                    "project_id": pid,
                    "code": code,
                    "name": name,
                    "updated_at": updated_at.to_rfc3339()
                })
            } else {
                json!({ "project_id": Value::Null, "tool": tool_name })
            }
        }
        "update_directory" | "delete_directory" => {
            if let Some(dir_id_str) = input_json.get("directory_id").and_then(Value::as_str) {
                if dir_id_str.starts_with("$ref:") {
                    json!({ "project_id": effective_pid, "ref": dir_id_str })
                } else {
                    let dir_id = Uuid::parse_str(dir_id_str).map_err(|_| {
                        ServerError::validation_failed(
                            "directory_id 格式无效",
                            "Invalid `directory_id` UUID",
                        )
                    })?;
                    let row: Option<(String, String, DateTime<Utc>)> = sqlx::query_as(
                        "SELECT path, name, updated_at FROM simmock_directories
                         WHERE id = $1 AND ($2::uuid IS NULL OR project_id = $2)",
                    )
                    .bind(dir_id)
                    .bind(effective_pid)
                    .fetch_optional(pool)
                    .await?;
                    let Some((path, name, updated_at)) = row else {
                        return Err(ServerError::not_found(
                            "目标目录不存在",
                            "Target directory not found",
                        ));
                    };
                    json!({
                        "directory_id": dir_id,
                        "path": path,
                        "name": name,
                        "updated_at": updated_at.to_rfc3339()
                    })
                }
            } else {
                json!({ "project_id": effective_pid, "proj_ts": proj_ts.map(|t| t.to_rfc3339()) })
            }
        }
        "update_example" | "delete_example" => {
            if let Some(ex_id_str) = input_json.get("example_id").and_then(Value::as_str) {
                if ex_id_str.starts_with("$ref:") {
                    json!({ "project_id": effective_pid, "ref": ex_id_str })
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
                    .bind(effective_pid)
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
                json!({ "project_id": effective_pid, "proj_ts": proj_ts.map(|t| t.to_rfc3339()) })
            }
        }
        "delete_api" | "update_api" | "create_example" | "try_send" => {
            if let Some(api_id_str) = input_json.get("api_id").and_then(Value::as_str) {
                if api_id_str.starts_with("$ref:") {
                    json!({ "project_id": effective_pid, "ref": api_id_str })
                } else {
                    let api_id = Uuid::parse_str(api_id_str).map_err(|_| {
                        ServerError::validation_failed("api_id 格式无效", "Invalid `api_id` UUID")
                    })?;
                    let row: Option<(String, String, DateTime<Utc>, i64)> = sqlx::query_as(
                        "SELECT a.protocol, a.path, a.updated_at,
                                (SELECT COUNT(*) FROM simmock_api_examples ex WHERE ex.api_id = a.id)
                         FROM simmock_apis a
                         WHERE a.id = $1 AND ($2::uuid IS NULL OR a.project_id = $2)",
                    )
                    .bind(api_id)
                    .bind(effective_pid)
                    .fetch_optional(pool)
                    .await?;
                    let Some((protocol, path, updated_at, ex_count)) = row else {
                        return Err(ServerError::not_found("目标接口不存在", "Target API not found"));
                    };
                    json!({
                        "api_id": api_id,
                        "protocol": protocol,
                        "path": path,
                        "ex_count": ex_count,
                        "updated_at": updated_at.to_rfc3339()
                    })
                }
            } else {
                json!({ "project_id": effective_pid, "proj_ts": proj_ts.map(|t| t.to_rfc3339()) })
            }
        }
        "update_bank_operation" | "delete_bank_operation" => {
            if let Some(op_id_str) = input_json.get("operation_id").and_then(Value::as_str) {
                if op_id_str.starts_with("$ref:") {
                    json!({ "project_id": effective_pid, "ref": op_id_str })
                } else {
                    let op_id = Uuid::parse_str(op_id_str.trim()).map_err(|_| {
                        ServerError::validation_failed(
                            "operation_id 格式无效",
                            "Invalid `operation_id` UUID",
                        )
                    })?;
                    let row: Option<(String, String, Option<Uuid>, DateTime<Utc>)> = sqlx::query_as(
                        "SELECT key, name, datasource_id, updated_at FROM simmock_bank_operations
                         WHERE id = $1 AND ($2::uuid IS NULL OR project_id = $2)",
                    )
                    .bind(op_id)
                    .bind(effective_pid)
                    .fetch_optional(pool)
                    .await?;
                    let Some((key, name, datasource_id, updated_at)) = row else {
                        return Err(ServerError::not_found(
                            "目标数据银行操作不存在",
                            "Target bank operation not found",
                        ));
                    };
                    json!({
                        "operation_id": op_id,
                        "key": key,
                        "name": name,
                        "datasource_id": datasource_id,
                        "updated_at": updated_at.to_rfc3339()
                    })
                }
            } else {
                json!({
                    "project_id": effective_pid,
                    "proj_ts": proj_ts.map(|t| t.to_rfc3339())
                })
            }
        }
        "upsert_project_variable" => {
            let scope = input_json
                .get("scope")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("global")
                .to_ascii_lowercase();
            let name = input_json
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if scope != "global" && scope != "api" {
                json!({
                    "project_id": effective_pid,
                    "scope": scope,
                    "name": name,
                    "proj_ts": proj_ts.map(|t| t.to_rfc3339())
                })
            } else if name.is_empty() || name.starts_with("$ref:") {
                json!({
                    "project_id": effective_pid,
                    "name": name,
                    "proj_ts": proj_ts.map(|t| t.to_rfc3339())
                })
            } else {
                let api_id: Option<Uuid> = match input_json.get("api_id") {
                    Some(Value::String(raw)) if raw.trim().starts_with("$ref:") => {
                        return canonical_sha256_hex(&json!({
                            "project_id": effective_pid,
                            "scope": scope,
                            "name": name,
                            "api_ref": raw.trim(),
                            "proj_ts": proj_ts.map(|t| t.to_rfc3339())
                        }));
                    }
                    Some(Value::String(raw)) if !raw.trim().is_empty() => Some(
                        Uuid::parse_str(raw.trim()).map_err(|_| {
                            ServerError::validation_failed(
                                "api_id 格式无效",
                                "Invalid `api_id` UUID",
                            )
                        })?,
                    ),
                    Some(Value::Null) | None => None,
                    Some(_) => {
                        return Err(ServerError::validation_failed(
                            "api_id 必须为有效 UUID",
                            "`api_id` must be a valid UUID",
                        ));
                    }
                };
                let row: Option<(Uuid, String, bool, DateTime<Utc>)> = if let Some(pid) = effective_pid
                {
                    sqlx::query_as(
                        "SELECT id, key, is_secret, updated_at FROM simmock_bank_variables
                         WHERE project_id = $1 AND name = $2 AND scope = $3
                           AND api_id IS NOT DISTINCT FROM $4",
                    )
                    .bind(pid)
                    .bind(name)
                    .bind(&scope)
                    .bind(api_id)
                    .fetch_optional(pool)
                    .await?
                } else {
                    None
                };
                match row {
                    Some((id, key, is_secret, updated_at)) => json!({
                        "project_id": effective_pid,
                        "scope": scope,
                        "name": name,
                        "api_id": api_id,
                        "existing": {
                            "id": id,
                            "key": key,
                            "is_secret": is_secret,
                            "updated_at": updated_at.to_rfc3339()
                        }
                    }),
                    None => json!({
                        "project_id": effective_pid,
                        "scope": scope,
                        "name": name,
                        "api_id": api_id,
                        "existing": Value::Null,
                        "proj_ts": proj_ts.map(|t| t.to_rfc3339())
                    }),
                }
            }
        }
        "delete_project_variable" => {
            if let Some(var_id_str) = input_json.get("variable_id").and_then(Value::as_str) {
                if var_id_str.starts_with("$ref:") {
                    json!({ "project_id": effective_pid, "ref": var_id_str })
                } else {
                    let var_id = Uuid::parse_str(var_id_str.trim()).map_err(|_| {
                        ServerError::validation_failed(
                            "variable_id 格式无效",
                            "Invalid `variable_id` UUID",
                        )
                    })?;
                    let row: Option<(String, String, bool, DateTime<Utc>)> = sqlx::query_as(
                        "SELECT key, name, is_secret, updated_at FROM simmock_bank_variables
                         WHERE id = $1 AND ($2::uuid IS NULL OR project_id = $2)",
                    )
                    .bind(var_id)
                    .bind(effective_pid)
                    .fetch_optional(pool)
                    .await?;
                    let Some((key, name, is_secret, updated_at)) = row else {
                        return Err(ServerError::not_found(
                            "目标数据银行变量不存在",
                            "Target bank variable not found",
                        ));
                    };
                    json!({
                        "variable_id": var_id,
                        "key": key,
                        "name": name,
                        "is_secret": is_secret,
                        "updated_at": updated_at.to_rfc3339()
                    })
                }
            } else {
                json!({
                    "project_id": effective_pid,
                    "proj_ts": proj_ts.map(|t| t.to_rfc3339())
                })
            }
        }
        "register_asset_url" => {
            let asset_key = input_json
                .get("asset_key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let name = input_json
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if asset_key.is_some_and(|raw| raw.starts_with("$ref:"))
                || name.is_some_and(|raw| raw.starts_with("$ref:"))
            {
                json!({
                    "project_id": effective_pid,
                    "asset_key": asset_key,
                    "name": name,
                    "ref": asset_key.or(name)
                })
            } else if asset_key.is_some() || name.is_some() {
                let row: Option<(Uuid, String, String, DateTime<Utc>)> = if let Some(pid) = effective_pid
                {
                    sqlx::query_as(
                        "SELECT id, asset_key, name, updated_at FROM simmock_assets
                         WHERE project_id = $1
                           AND (($2::text IS NOT NULL AND asset_key = $2)
                                OR ($3::text IS NOT NULL AND name = $3))
                         ORDER BY created_at ASC
                         LIMIT 1",
                    )
                    .bind(pid)
                    .bind(asset_key)
                    .bind(name)
                    .fetch_optional(pool)
                    .await?
                } else {
                    None
                };
                match row {
                    Some((id, existing_key, existing_name, updated_at)) => json!({
                        "project_id": effective_pid,
                        "existing": {
                            "id": id,
                            "asset_key": existing_key,
                            "name": existing_name,
                            "updated_at": updated_at.to_rfc3339()
                        }
                    }),
                    None => json!({
                        "project_id": effective_pid,
                        "asset_key": asset_key,
                        "name": name,
                        "existing": Value::Null,
                        "proj_ts": proj_ts.map(|t| t.to_rfc3339())
                    }),
                }
            } else {
                json!({
                    "project_id": effective_pid,
                    "proj_ts": proj_ts.map(|t| t.to_rfc3339()),
                    "url_sha": input_json
                        .get("url")
                        .and_then(Value::as_str)
                        .map(|u| sha256_hex(u.as_bytes()))
                })
            }
        }
        _ => json!({
            "project_id": effective_pid,
            "tool": tool_name,
            "proj_exists": proj_ts.is_some()
        }),
    };

    canonical_sha256_hex(&snap)
}

/// Resolves the effective project id for a step input, falling back to well-known
/// related entity ids (resolved or raw UUIDs) when the task itself has no project.
pub async fn resolve_step_project_id(
    pool: &PgPool,
    task_project_id: Option<Uuid>,
    input: &Value,
) -> Result<Option<Uuid>, ServerError> {
    if let Some(pid) = effective_project_id(task_project_id, input) {
        return Ok(Some(pid));
    }
    for field in [
        "api_id",
        "directory_id",
        "datasource_id",
        "example_id",
        "operation_id",
        "variable_id",
    ] {
        let Some(id) = input
            .get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with("$ref:"))
            .and_then(|s| Uuid::parse_str(s).ok())
        else {
            continue;
        };
        let pid: Option<Uuid> = match field {
            "api_id" => {
                sqlx::query_scalar("SELECT project_id FROM simmock_apis WHERE id = $1")
                    .bind(id)
                    .fetch_optional(pool)
                    .await?
            }
            "directory_id" => {
                sqlx::query_scalar("SELECT project_id FROM simmock_directories WHERE id = $1")
                    .bind(id)
                    .fetch_optional(pool)
                    .await?
            }
            "datasource_id" => {
                sqlx::query_scalar("SELECT project_id FROM simmock_data_sources WHERE id = $1")
                    .bind(id)
                    .fetch_optional(pool)
                    .await?
            }
            "example_id" => {
                sqlx::query_scalar(
                    "SELECT a.project_id FROM simmock_api_examples ex
                     JOIN simmock_apis a ON a.id = ex.api_id
                     WHERE ex.id = $1",
                )
                .bind(id)
                .fetch_optional(pool)
                .await?
            }
            "operation_id" => {
                sqlx::query_scalar("SELECT project_id FROM simmock_bank_operations WHERE id = $1")
                    .bind(id)
                    .fetch_optional(pool)
                    .await?
            }
            "variable_id" => {
                sqlx::query_scalar("SELECT project_id FROM simmock_bank_variables WHERE id = $1")
                    .bind(id)
                    .fetch_optional(pool)
                    .await?
            }
            _ => None,
        };
        if pid.is_some() {
            return Ok(pid);
        }
    }
    Ok(None)
}

/// Resolves the effective project for a step (including explicit `project_id` in input or
/// `create_project` with no task project) and enforces project RBAC plus user AI permissions.
pub async fn check_step_permissions_resolved(
    pool: &PgPool,
    principal: &AuthPrincipal,
    project_id: Option<Uuid>,
    tool_name: &str,
    input: Option<&Value>,
) -> Result<Option<Uuid>, ServerError> {
    let user = principal.require_user()?;
    let effective_pid =
        resolve_step_project_id(pool, project_id, input.unwrap_or(&Value::Null)).await?;
    if let Some(pid) = effective_pid {
        let proj = resolve_project(pool, &pid.to_string()).await?;
        let required_role = if tool_name == "try_send" {
            ProjectRole::Viewer
        } else {
            ProjectRole::Member
        };
        authorize_project_access(pool, principal, &proj, required_role).await?;
    } else if tool_name != "create_project" {
        return Err(ServerError::validation_failed(
            "工作流执行步骤需要关联项目 (project_id)",
            "Workflow execution step requires a project_id",
        ));
    }

    let perms = load_user_ai_permissions(pool, user.user_id).await?;
    let action = tool_required_permission_action(tool_name);
    let ok = match action {
        "create" => perms.allow_create,
        "update" => perms.allow_update,
        "delete" => perms.allow_delete,
        "try_send" | "none" => true,
        _ => false,
    };
    if !ok {
        return Err(ServerError::forbidden(
            format!("当前用户未开启 `{tool_name}` 所需的 AI `{action}` 权限"),
            format!("User AI permission `allow_{action}` required for `{tool_name}` is disabled"),
        ));
    }
    if tool_requires_datasource_query(tool_name) && !perms.allow_datasource_query {
        return Err(ServerError::forbidden(
            "当前用户未开启 AI 数据源 SQL 权限 (allow_datasource_query=false)",
            "User AI permission `allow_datasource_query` is disabled",
        ));
    }
    Ok(effective_pid)
}

/// Returns `true` if `value` recursively contains any unresolved `$ref:` placeholder string.
#[must_use]
pub fn contains_unresolved_ref(value: &Value) -> bool {
    match value {
        Value::String(s) => s.starts_with("$ref:"),
        Value::Array(items) => items.iter().any(contains_unresolved_ref),
        Value::Object(map) => map.values().any(contains_unresolved_ref),
        _ => false,
    }
}

/// Resolves `$ref:<step_key>.output.<field>` placeholders recursively using prior step outputs.
pub fn resolve_step_refs(
    val: &Value,
    step_outputs: &HashMap<String, Value>,
) -> Result<Value, ServerError> {
    match val {
        Value::String(s) if s.starts_with("$ref:") => {
            let expr = s.strip_prefix("$ref:").unwrap_or_default();
            let parts: Vec<&str> = expr.split('.').collect();
            if parts.len() < 2
                || parts.iter().any(|p| p.is_empty() || p.trim() != *p)
            {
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

fn require_effective_project_id(project_id: Option<Uuid>, input: &Value) -> Result<Uuid, ServerError> {
    effective_project_id(project_id, input).ok_or_else(|| {
        ServerError::validation_failed(
            "当前步骤缺少关联项目 (project_id)",
            "This workflow step requires a project_id",
        )
    })
}

fn parse_req_uuid(
    input: &Value,
    field: &str,
    zh: &str,
    en: &str,
) -> Result<Uuid, ServerError> {
    let raw = input
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ServerError::validation_failed(format!("必须提供 {field}"), format!("`{field}` is required"))
        })?;
    Uuid::parse_str(raw).map_err(|_| ServerError::validation_failed(zh, en))
}

fn parse_opt_uuid(
    input: &Value,
    field: &str,
    zh: &str,
    en: &str,
) -> Result<Option<Uuid>, ServerError> {
    match input.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Uuid::parse_str(trimmed)
                    .map(Some)
                    .map_err(|_| ServerError::validation_failed(zh, en))
            }
        }
        Some(_) => Err(ServerError::validation_failed(zh, en)),
    }
}

fn validate_delay_field(value: i64, field_zh: &str, field_en: &str) -> Result<i32, ServerError> {
    if !(0..=30_000).contains(&value) {
        return Err(ServerError::validation_failed(
            format!("{field_zh} 必须在 0 到 30000 毫秒之间"),
            format!("`{field_en}` must be between 0 and 30000 ms"),
        ));
    }
    i32::try_from(value).map_err(|_| ServerError::validation_failed("延迟数值超出范围", "Delay value overflow"))
}

fn validate_multi_protocol_example_fields(
    sse_events: Option<&Value>,
    ws_rules: Option<&Value>,
) -> Result<(), ServerError> {
    if let Some(events) = sse_events {
        let arr = events.as_array().ok_or_else(|| {
            ServerError::validation_failed(
                "sse_events 必须为 JSON 数组或 null",
                "`sse_events` must be a JSON array or null",
            )
        })?;
        for event in arr {
            let obj = event.as_object().ok_or_else(|| {
                ServerError::validation_failed(
                    "sse_events 中的每一帧必须为 JSON 对象",
                    "Each entry in `sse_events` must be a JSON object",
                )
            })?;
            if let Some(delay) = obj.get("delay_ms") {
                let delay_val = delay.as_i64().ok_or_else(|| {
                    ServerError::validation_failed(
                        "SSE 帧 delay_ms 必须为整数",
                        "SSE frame `delay_ms` must be an integer",
                    )
                })?;
                validate_delay_field(delay_val, "SSE 帧延迟 delay_ms", "sse_events.delay_ms")?;
            }
            match obj.get("data") {
                Some(Value::String(_)) => {}
                _ => {
                    return Err(ServerError::validation_failed(
                        "SSE 帧 data 必须为字符串",
                        "SSE frame `data` must be a string",
                    ));
                }
            }
        }
    }
    if let Some(rules) = ws_rules {
        let obj = rules.as_object().ok_or_else(|| {
            ServerError::validation_failed(
                "ws_rules 必须为 JSON 对象或 null",
                "`ws_rules` must be a JSON object or null",
            )
        })?;
        let validate_frame = |frame: &Value, field_zh: &str, field_en: &str| -> Result<(), ServerError> {
            let frame_obj = frame.as_object().ok_or_else(|| {
                ServerError::validation_failed(
                    format!("{field_zh} 必须为 JSON 对象"),
                    format!("`{field_en}` must be a JSON object"),
                )
            })?;
            let frame_type = frame_obj
                .get("frame_type")
                .and_then(Value::as_str)
                .unwrap_or("text");
            let payload = frame_obj
                .get("payload")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ServerError::validation_failed(
                        format!("{field_zh}.payload 必须为字符串"),
                        format!("`{field_en}.payload` must be a string"),
                    )
                })?;
            if frame_type.eq_ignore_ascii_case("binary") {
                if let Some(b64) = payload.trim().strip_prefix("base64:") {
                    if base64::engine::general_purpose::STANDARD
                        .decode(b64.trim())
                        .is_err()
                    {
                        return Err(ServerError::validation_failed(
                            format!("{field_zh} 的 base64 载荷无效"),
                            format!("`{field_en}` contains invalid base64 payload"),
                        ));
                    }
                }
            }
            Ok(())
        };
        if let Some(on_connect) = obj.get("on_connect").and_then(Value::as_array) {
            for (idx, frame) in on_connect.iter().enumerate() {
                validate_frame(
                    frame,
                    "ws_rules.on_connect 帧",
                    &format!("ws_rules.on_connect[{idx}]"),
                )?;
            }
        }
        if let Some(on_message) = obj.get("on_message").and_then(Value::as_array) {
            for (idx, rule) in on_message.iter().enumerate() {
                let rule_obj = rule.as_object().ok_or_else(|| {
                    ServerError::validation_failed(
                        "ws_rules.on_message 规则必须为 JSON 对象",
                        "`ws_rules.on_message` entries must be JSON objects",
                    )
                })?;
                if let Some(delay) = rule_obj.get("reply_delay_ms").and_then(Value::as_i64) {
                    validate_delay_field(
                        delay,
                        "WS 回复延迟 reply_delay_ms",
                        "ws_rules.on_message.reply_delay_ms",
                    )?;
                }
                if let Some(replies) = rule_obj.get("replies").and_then(Value::as_array) {
                    for (ridx, reply) in replies.iter().enumerate() {
                        validate_frame(
                            reply,
                            "ws_rules 回复帧",
                            &format!("ws_rules.on_message[{idx}].replies[{ridx}]"),
                        )?;
                    }
                }
            }
        }
        if let Some(interval) = obj.get("interval_push").filter(|v| !v.is_null()) {
            let interval_obj = interval.as_object().ok_or_else(|| {
                ServerError::validation_failed(
                    "ws_rules.interval_push 必须为 JSON 对象或 null",
                    "`ws_rules.interval_push` must be a JSON object or null",
                )
            })?;
            if let Some(ms) = interval_obj.get("interval_ms").and_then(Value::as_i64) {
                if !(10..=30_000).contains(&ms) {
                    return Err(ServerError::validation_failed(
                        "interval_push.interval_ms 必须在 10 到 30000 毫秒之间",
                        "`interval_push.interval_ms` must be between 10 and 30000 ms",
                    ));
                }
            }
            validate_frame(interval, "ws_rules.interval_push 帧", "ws_rules.interval_push")?;
        }
    }
    Ok(())
}

struct ResolvedExampleFields {
    name: String,
    match_headers: Value,
    match_query: Value,
    match_body: Value,
    match_mode: String,
    match_path_params: Value,
    pre_steps: Value,
    status_code: i32,
    response_headers: Value,
    response_body: String,
    response_format: String,
    asset_refs: Value,
    response_delay: i32,
    delay_strategy: String,
    delay_min: Option<i32>,
    delay_max: Option<i32>,
    asset_delivery: Option<String>,
    is_recorded: bool,
    is_default: bool,
    sort_order: i32,
    sse_events: Option<Value>,
    ws_rules: Option<Value>,
}

fn has_input_key(input: &Value, key: &str) -> bool {
    input.as_object().is_some_and(|obj| obj.contains_key(key))
}

fn parse_example_delay_value(
    input: &Value,
    key: &str,
    fallback: Option<i32>,
) -> Result<Option<i32>, ServerError> {
    if !has_input_key(input, key) {
        return Ok(fallback);
    }
    match input.get(key) {
        Some(Value::Null) => Ok(None),
        Some(value) => {
            let raw = value.as_i64().ok_or_else(|| {
                ServerError::validation_failed(
                    format!("{key} 必须为整数"),
                    format!("`{key}` must be an integer"),
                )
            })?;
            Ok(Some(validate_delay_field(raw, key, key)?))
        }
        None => Ok(fallback),
    }
}

fn resolve_example_fields(
    input: &Value,
    existing: Option<&ExampleRecord>,
    protocol: &str,
) -> Result<ResolvedExampleFields, ServerError> {
    let name = match input.get("name") {
        None | Some(Value::Null) => existing
            .map(|ex| ex.name.clone())
            .unwrap_or_else(|| "默认响应".to_string()),
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(ServerError::validation_failed(
                    "示例名称不能为空",
                    "Example name must not be empty",
                ));
            }
            validate_max_chars(trimmed, 120, "示例名称", "name")?;
            trimmed.to_string()
        }
        Some(_) => {
            return Err(ServerError::validation_failed(
                "示例名称必须为字符串",
                "Example `name` must be a string",
            ));
        }
    };
    let parse_object_field = |key: &str,
                              fallback: Value|
     -> Result<Value, ServerError> {
        let current_from_existing = existing.map(|ex| match key {
            "match_headers" => ex.match_headers.clone(),
            "match_query" => ex.match_query.clone(),
            "match_body" => ex.match_body.clone(),
            "match_path_params" => ex.match_path_params.clone(),
            "response_headers" => ex.response_headers.clone(),
            _ => fallback.clone(),
        });
        match input.get(key) {
            None => Ok(current_from_existing.unwrap_or(fallback)),
            Some(Value::Null) if key == "response_headers" => {
                Ok(current_from_existing.unwrap_or(fallback))
            }
            Some(value) if value.is_object() => Ok(value.clone()),
            Some(_) => Err(ServerError::validation_failed(
                format!("{key} 必须为 JSON 对象"),
                format!("`{key}` must be a JSON object"),
            )),
        }
    };
    let match_headers = parse_object_field("match_headers", json!({}))?;
    let match_query = parse_object_field("match_query", json!({}))?;
    let match_body = parse_object_field("match_body", json!({}))?;
    let match_path_params = parse_object_field("match_path_params", json!({}))?;
    let default_response_headers = if protocol == "grpc" {
        json!({ "grpc-status": "0" })
    } else {
        json!({})
    };
    let response_headers = parse_object_field("response_headers", default_response_headers)?;
    let match_mode = match input.get("match_mode") {
        None | Some(Value::Null) => existing
            .map(|ex| ex.match_mode.clone())
            .unwrap_or_else(|| "all".to_string()),
        Some(Value::String(raw)) => {
            let norm = raw.trim().to_ascii_lowercase();
            if !matches!(norm.as_str(), "all" | "any") {
                return Err(ServerError::validation_failed(
                    "match_mode 仅支持 all 或 any",
                    "`match_mode` must be `all` or `any`",
                ));
            }
            norm
        }
        Some(_) => {
            return Err(ServerError::validation_failed(
                "match_mode 必须为字符串",
                "`match_mode` must be a string",
            ));
        }
    };
    let pre_steps = match input.get("pre_steps") {
        None | Some(Value::Null) => existing
            .map(|ex| ex.pre_steps.clone())
            .unwrap_or_else(|| json!([])),
        Some(value) if value.is_array() => value.clone(),
        Some(_) => {
            return Err(ServerError::validation_failed(
                "pre_steps 必须为 JSON 数组",
                "`pre_steps` must be a JSON array",
            ));
        }
    };
    let status_code = match input.get("status_code") {
        None | Some(Value::Null) => existing.map(|ex| ex.status_code).unwrap_or(200),
        Some(value) => {
            let code = value.as_i64().ok_or_else(|| {
                ServerError::validation_failed(
                    "HTTP 状态码 status_code 必须为整数",
                    "`status_code` must be an integer",
                )
            })?;
            if !(100..=599).contains(&code) {
                return Err(ServerError::validation_failed(
                    "HTTP 状态码 status_code 必须在 100 到 599 之间",
                    "`status_code` must be between 100 and 599",
                ));
            }
            i32::try_from(code).map_err(|_| ServerError::validation_failed("status_code 超出范围", "`status_code` overflow"))?
        }
    };
    let default_body = if protocol == "graphql" {
        "{\"data\":{},\"errors\":[]}".to_string()
    } else {
        "{}".to_string()
    };
    let response_body = match input.get("response_body") {
        None => existing
            .map(|ex| ex.response_body.clone())
            .unwrap_or(default_body),
        Some(Value::Null) => String::new(),
        Some(Value::String(raw)) => raw.clone(),
        Some(other) => other.to_string(),
    };
    let response_format = match input.get("response_format") {
        None | Some(Value::Null) => existing
            .map(|ex| ex.response_format.clone())
            .unwrap_or_else(|| "json".to_string()),
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(ServerError::validation_failed(
                    "response_format 不能为空",
                    "`response_format` must not be empty",
                ));
            }
            validate_max_chars(trimmed, 16, "响应格式 response_format", "response_format")?;
            trimmed.to_string()
        }
        Some(_) => {
            return Err(ServerError::validation_failed(
                "response_format 必须为字符串",
                "`response_format` must be a string",
            ));
        }
    };
    let asset_refs = match input.get("asset_refs") {
        None | Some(Value::Null) => existing
            .map(|ex| ex.asset_refs.clone())
            .unwrap_or_else(|| json!([])),
        Some(value) if value.is_array() => value.clone(),
        Some(_) => {
            return Err(ServerError::validation_failed(
                "asset_refs 必须为 JSON 数组",
                "`asset_refs` must be a JSON array",
            ));
        }
    };
    let response_delay = match input.get("response_delay") {
        None | Some(Value::Null) => existing.map(|ex| ex.response_delay).unwrap_or(0),
        Some(value) => {
            let raw = value.as_i64().ok_or_else(|| {
                ServerError::validation_failed(
                    "response_delay 必须为整数",
                    "`response_delay` must be an integer",
                )
            })?;
            validate_delay_field(raw, "response_delay", "response_delay")?
        }
    };
    let delay_strategy = match input.get("delay_strategy") {
        None | Some(Value::Null) => existing
            .map(|ex| ex.delay_strategy.clone())
            .unwrap_or_else(|| "none".to_string()),
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(ServerError::validation_failed(
                    "delay_strategy 不能为空",
                    "`delay_strategy` must not be empty",
                ));
            }
            validate_max_chars(trimmed, 20, "延迟策略 delay_strategy", "delay_strategy")?;
            trimmed.to_string()
        }
        Some(_) => {
            return Err(ServerError::validation_failed(
                "delay_strategy 必须为字符串",
                "`delay_strategy` must be a string",
            ));
        }
    };
    let delay_min = parse_example_delay_value(input, "delay_min", existing.and_then(|ex| ex.delay_min))?;
    let delay_max = parse_example_delay_value(input, "delay_max", existing.and_then(|ex| ex.delay_max))?;
    if let (Some(min), Some(max)) = (delay_min, delay_max) {
        if min > max {
            return Err(ServerError::validation_failed(
                "delay_min 不能大于 delay_max",
                "`delay_min` must be less than or equal to `delay_max`",
            ));
        }
    }
    let asset_delivery = if has_input_key(input, "asset_delivery") {
        match input.get("asset_delivery") {
            Some(Value::Null) => None,
            Some(Value::String(raw)) => {
                let norm = raw.trim().to_ascii_lowercase();
                if matches!(norm.as_str(), "inline" | "attachment") {
                    Some(norm)
                } else {
                    return Err(ServerError::validation_failed(
                        "asset_delivery 仅支持 inline、attachment 或 null",
                        "`asset_delivery` must be `inline`, `attachment`, or null",
                    ));
                }
            }
            Some(_) => {
                return Err(ServerError::validation_failed(
                    "asset_delivery 必须为字符串或 null",
                    "`asset_delivery` must be a string or null",
                ));
            }
            None => None,
        }
    } else {
        existing.and_then(|ex| ex.asset_delivery.clone())
    };
    let is_recorded = match input.get("is_recorded") {
        None | Some(Value::Null) => existing.map(|ex| ex.is_recorded).unwrap_or(false),
        Some(value) => value.as_bool().ok_or_else(|| {
            ServerError::validation_failed("is_recorded 必须为布尔值", "`is_recorded` must be a boolean")
        })?,
    };
    let is_default = match input.get("is_default") {
        None | Some(Value::Null) => existing.map(|ex| ex.is_default).unwrap_or(true),
        Some(value) => value.as_bool().ok_or_else(|| {
            ServerError::validation_failed("is_default 必须为布尔值", "`is_default` must be a boolean")
        })?,
    };
    let sort_order = match input.get("sort_order") {
        None | Some(Value::Null) => existing.map(|ex| ex.sort_order).unwrap_or(0),
        Some(value) => i32::try_from(value.as_i64().ok_or_else(|| {
            ServerError::validation_failed("sort_order 必须为整数", "`sort_order` must be an integer")
        })?)
        .map_err(|_| ServerError::validation_failed("sort_order 超出范围", "`sort_order` overflow"))?,
    };
    let sse_events = if has_input_key(input, "sse_events") {
        match input.get("sse_events") {
            Some(Value::Null) => None,
            Some(value) if value.is_array() => Some(value.clone()),
            Some(_) => {
                return Err(ServerError::validation_failed(
                    "sse_events 必须为 JSON 数组或 null",
                    "`sse_events` must be a JSON array or null",
                ));
            }
            None => None,
        }
    } else if let Some(ex) = existing {
        ex.sse_events.clone().filter(|v| !v.is_null())
    } else if protocol == "sse" && !has_input_key(input, "response_body") {
        Some(json!([{
            "event": "message",
            "delay_ms": 0,
            "data": "{\"ok\":true}"
        }]))
    } else {
        None
    };
    let ws_rules = if has_input_key(input, "ws_rules") {
        match input.get("ws_rules") {
            Some(Value::Null) => None,
            Some(value) if value.is_object() => Some(value.clone()),
            Some(_) => {
                return Err(ServerError::validation_failed(
                    "ws_rules 必须为 JSON 对象或 null",
                    "`ws_rules` must be a JSON object or null",
                ));
            }
            None => None,
        }
    } else if let Some(ex) = existing {
        ex.ws_rules.clone().filter(|v| !v.is_null())
    } else if protocol == "websocket" && !has_input_key(input, "response_body") {
        Some(json!({
            "on_connect": [{ "frame_type": "text", "payload": "{\"ok\":true}" }],
            "on_message": [],
            "interval_push": null
        }))
    } else {
        None
    };
    validate_multi_protocol_example_fields(sse_events.as_ref(), ws_rules.as_ref())?;
    Ok(ResolvedExampleFields {
        name,
        match_headers,
        match_query,
        match_body,
        match_mode,
        match_path_params,
        pre_steps,
        status_code,
        response_headers,
        response_body,
        response_format,
        asset_refs,
        response_delay,
        delay_strategy,
        delay_min,
        delay_max,
        asset_delivery,
        is_recorded,
        is_default,
        sort_order,
        sse_events,
        ws_rules,
    })
}

fn example_snapshot_value(
    fields: &ResolvedExampleFields,
    example_id: Uuid,
    api_id: Uuid,
    updated_at: DateTime<Utc>,
    kind: &str,
) -> Value {
    json!({
        "kind": kind,
        "id": example_id,
        "api_id": api_id,
        "name": fields.name,
        "match_headers": fields.match_headers,
        "match_query": fields.match_query,
        "match_body": fields.match_body,
        "match_mode": fields.match_mode,
        "match_path_params": fields.match_path_params,
        "pre_steps": fields.pre_steps,
        "status_code": fields.status_code,
        "response_headers": fields.response_headers,
        "response_body": fields.response_body,
        "response_format": fields.response_format,
        "asset_refs": fields.asset_refs,
        "response_delay": fields.response_delay,
        "delay_strategy": fields.delay_strategy,
        "delay_min": fields.delay_min,
        "delay_max": fields.delay_max,
        "asset_delivery": fields.asset_delivery,
        "is_recorded": fields.is_recorded,
        "is_default": fields.is_default,
        "sort_order": fields.sort_order,
        "sse_events": fields.sse_events,
        "ws_rules": fields.ws_rules,
        "updated_at": updated_at.to_rfc3339()
    })
}

struct BankOperationFieldValues {
    name: String,
    datasource_id: Option<Uuid>,
    datasource_name: String,
    sql_text: String,
    timeout_ms: i32,
    max_rows: i32,
    description: String,
    capture_rules: Value,
}

fn input_prefill_mode(input: &Value) -> bool {
    input.get("prefill_mode").and_then(Value::as_bool) == Some(true)
}

fn input_page_token_hint(input: &Value) -> Option<String> {
    input
        .get("page_token_hint")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

async fn lookup_owned_datasource_name_tx(
    tx: &mut Transaction<'_, Postgres>,
    project_id: Uuid,
    datasource_id: Uuid,
) -> Result<String, ServerError> {
    let name: Option<String> = sqlx::query_scalar(
        "SELECT name FROM simmock_data_sources WHERE id = $1 AND project_id = $2",
    )
    .bind(datasource_id)
    .bind(project_id)
    .fetch_optional(&mut **tx)
    .await?;
    name.ok_or_else(|| {
        ServerError::not_found(
            "指定的数据源不存在或不属于当前项目",
            "Referenced `datasource_id` does not exist in this project",
        )
    })
}

async fn load_bank_operation_row_for_update(
    tx: &mut Transaction<'_, Postgres>,
    project_id: Uuid,
    operation_id: Uuid,
) -> Result<Option<Value>, ServerError> {
    let row: Option<Value> = sqlx::query_scalar(
        "SELECT row_to_json(op) FROM simmock_bank_operations op
         WHERE op.id = $1 AND op.project_id = $2 FOR UPDATE",
    )
    .bind(operation_id)
    .bind(project_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row)
}

async fn resolve_bank_operation_field_values_tx(
    tx: &mut Transaction<'_, Postgres>,
    project_id: Uuid,
    input: &Value,
    existing: Option<&Value>,
) -> Result<BankOperationFieldValues, ServerError> {
    let obj = input.as_object();
    let name = match input.get("name") {
        None | Some(Value::Null) => existing
            .map(|row| snap_str(row, "name", "").to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "Workflow Query".to_string()),
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(ServerError::validation_failed(
                    "操作名称 name 不能为空",
                    "Bank operation `name` must not be empty",
                ));
            }
            validate_max_chars(trimmed, 120, "操作名称", "name")?;
            trimmed.to_string()
        }
        Some(_) => {
            return Err(ServerError::validation_failed(
                "操作名称 name 必须为字符串",
                "Bank operation `name` must be a string",
            ));
        }
    };

    let has_datasource = obj.is_some_and(|map| map.contains_key("datasource_id"));
    let datasource_id = if has_datasource {
        match input.get("datasource_id") {
            None | Some(Value::Null) => None,
            Some(Value::String(raw)) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(Uuid::parse_str(trimmed).map_err(|_| {
                        ServerError::validation_failed(
                            "datasource_id 必须为有效 UUID",
                            "`datasource_id` must be a valid UUID",
                        )
                    })?)
                }
            }
            Some(_) => {
                return Err(ServerError::validation_failed(
                    "datasource_id 必须为有效 UUID",
                    "`datasource_id` must be a valid UUID",
                ));
            }
        }
    } else {
        existing.and_then(|row| snap_opt_uuid(row, "datasource_id"))
    };
    let datasource_name = match datasource_id {
        Some(ds_id) => lookup_owned_datasource_name_tx(tx, project_id, ds_id).await?,
        None => String::new(),
    };

    let has_sql = obj.is_some_and(|map| map.contains_key("sql_text"));
    let sql_text = if has_sql {
        match input.get("sql_text") {
            Some(Value::String(raw)) => raw.trim().to_string(),
            _ => String::new(),
        }
    } else {
        existing
            .and_then(|row| row.get("sql_text"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string()
    };
    if sql_text.is_empty() {
        return Err(ServerError::validation_failed(
            "sql_text 不能为空",
            "`sql_text` must not be empty",
        ));
    }
    validate_sql_access(&sql_text, false)
        .map_err(|err| ServerError::validation_failed(err.zh, err.en))?;

    let timeout_ms = match input.get("timeout_ms") {
        None | Some(Value::Null) => existing
            .map(|row| snap_i32(row, "timeout_ms", 5_000))
            .unwrap_or(5_000),
        Some(value) => {
            let raw = value.as_i64().ok_or_else(|| {
                ServerError::validation_failed(
                    "timeout_ms 必须为整数",
                    "`timeout_ms` must be an integer",
                )
            })?;
            if !(1..=120_000).contains(&raw) {
                return Err(ServerError::validation_failed(
                    "超时时间 timeout_ms 必须在 1 到 120000 毫秒之间",
                    "`timeout_ms` must be between 1 and 120000 ms",
                ));
            }
            i32::try_from(raw).map_err(|_| {
                ServerError::validation_failed("timeout_ms 超出范围", "`timeout_ms` overflow")
            })?
        }
    };

    let max_rows = match input.get("max_rows") {
        None | Some(Value::Null) => existing
            .map(|row| snap_i32(row, "max_rows", 100))
            .unwrap_or(100),
        Some(value) => {
            let raw = value.as_i64().ok_or_else(|| {
                ServerError::validation_failed(
                    "max_rows 必须为整数",
                    "`max_rows` must be an integer",
                )
            })?;
            if raw <= 0 || raw > i64::from(i32::MAX) {
                return Err(ServerError::validation_failed(
                    "最大返回行数 max_rows 必须大于 0",
                    "`max_rows` must be greater than 0",
                ));
            }
            raw as i32
        }
    };

    let description = match input.get("description") {
        None => existing
            .map(|row| snap_str(row, "description", "").to_string())
            .unwrap_or_default(),
        Some(Value::Null) => String::new(),
        Some(Value::String(raw)) => {
            let trimmed = raw.trim().to_string();
            validate_max_chars(&trimmed, 500, "操作描述", "description")?;
            trimmed
        }
        Some(_) => {
            return Err(ServerError::validation_failed(
                "操作描述 description 必须为字符串",
                "Bank operation `description` must be a string",
            ));
        }
    };

    let capture_rules = match input.get("capture_rules") {
        None => existing
            .and_then(|row| row.get("capture_rules").cloned())
            .unwrap_or_else(|| json!([])),
        Some(Value::Null) => json!([]),
        Some(value) => {
            let _ = parse_capture_rules(value)?;
            value.clone()
        }
    };

    Ok(BankOperationFieldValues {
        name,
        datasource_id,
        datasource_name,
        sql_text,
        timeout_ms,
        max_rows,
        description,
        capture_rules,
    })
}

fn build_bank_operation_prefill(
    project_id: Uuid,
    operation_id: Option<Uuid>,
    page_token_hint: Option<&str>,
    fields: &BankOperationFieldValues,
) -> Value {
    let mut prefill = Map::new();
    prefill.insert("kind".to_string(), json!("bank_op"));
    let mut identity = Map::new();
    identity.insert("project_id".to_string(), json!(project_id));
    if let Some(op_id) = operation_id {
        identity.insert("operation_id".to_string(), json!(op_id));
    }
    prefill.insert("identity".to_string(), Value::Object(identity));
    if let Some(hint) = page_token_hint.map(str::trim).filter(|s| !s.is_empty()) {
        prefill.insert("page_token_hint".to_string(), json!(hint));
    }
    prefill.insert(
        "display".to_string(),
        json!({ "datasource_name": fields.datasource_name }),
    );
    prefill.insert(
        "fields".to_string(),
        json!({
            "name": &fields.name,
            "datasource_id": fields.datasource_id,
            "sql_text": &fields.sql_text,
            "timeout_ms": fields.timeout_ms,
            "max_rows": fields.max_rows,
            "description": &fields.description,
            "capture_rules": &fields.capture_rules
        }),
    );
    Value::Object(prefill)
}

fn derive_variable_key(name: &str) -> String {
    if let Ok(key) = validate_bank_key(name, "变量 key", "Bank variable `key`") {
        return key;
    }
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | ':' | '-') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let trimmed: String = cleaned.trim_matches('_').chars().take(100).collect();
    if !trimmed.is_empty()
        && validate_bank_key(&trimmed, "变量 key", "Bank variable `key`").is_ok()
    {
        return trimmed;
    }
    format!("ai_var_{}", &Uuid::new_v4().simple().to_string()[..12])
}

fn validate_asset_key_field(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "asset_key 不能为空",
            "`asset_key` must not be empty",
        ));
    }
    validate_max_chars(trimmed, 128, "asset_key", "asset_key")?;
    if trimmed
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(ServerError::validation_failed(
            "asset_key 不能包含空白或控制字符",
            "`asset_key` must not contain whitespace or control characters",
        ));
    }
    Ok(trimmed.to_string())
}

fn validate_asset_relative_path_field(raw: &str) -> Result<String, ServerError> {
    if raw.contains('\0') || raw.contains('\\') {
        return Err(ServerError::validation_failed(
            "relative_path 包含非法字符（不允许 \\ 或空字符）",
            "`relative_path` contains invalid characters",
        ));
    }
    let trimmed = raw.trim();
    if trimmed.starts_with('/') {
        return Err(ServerError::validation_failed(
            "relative_path 不能以 `/` 开头",
            "`relative_path` must not start with `/`",
        ));
    }
    validate_max_chars(trimmed, 512, "relative_path", "relative_path")?;
    if !trimmed.is_empty() {
        for segment in trimmed.split('/') {
            if segment.is_empty() || segment == "." || segment == ".." {
                return Err(ServerError::validation_failed(
                    "relative_path 包含非法路径片段（不允许 `.`、`..` 或空片段）",
                    "`relative_path` contains invalid path segments",
                ));
            }
        }
    }
    Ok(trimmed.to_string())
}

fn validate_asset_filename_field(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "filename 不能为空",
            "`filename` must not be empty",
        ));
    }
    if trimmed.chars().any(char::is_control)
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('"')
        || trimmed == "."
        || trimmed == ".."
    {
        return Err(ServerError::validation_failed(
            "filename 包含非法路径或控制字符",
            "`filename` contains invalid path, quote, or control characters",
        ));
    }
    validate_max_chars(trimmed, 255, "filename", "filename")?;
    Ok(trimmed.to_string())
}

fn validate_asset_delivery_field(raw: &str) -> Result<String, ServerError> {
    let normalized = raw.trim().to_ascii_lowercase();
    if matches!(normalized.as_str(), "inline" | "attachment") {
        Ok(normalized)
    } else {
        Err(ServerError::validation_failed(
            "delivery 仅支持 inline 或 attachment",
            "`delivery` must be `inline` or `attachment`",
        ))
    }
}

fn validate_asset_url_field(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "url 不能为空",
            "`url` must not be empty",
        ));
    }
    validate_max_chars(trimmed, 2048, "资源 URL", "url")?;
    let parsed = url::Url::parse(trimmed).map_err(|_| {
        ServerError::validation_failed("资源 url 格式无效", "Invalid asset `url` format")
    })?;
    if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
        return Err(ServerError::validation_failed(
            "资源 url 仅支持包含主机名的 http 或 https 协议",
            "Asset `url` must use http or https scheme with a valid host",
        ));
    }
    Ok(trimmed.to_string())
}

fn derive_asset_filename_from_url(url: &url::Url, fallback: &str) -> String {
    if let Some(segment) = url
        .path_segments()
        .and_then(|mut segments| segments.rfind(|s| !s.is_empty()))
    {
        let cleaned = segment
            .chars()
            .filter(|ch| !ch.is_control() && *ch != '/' && *ch != '\\' && *ch != '"')
            .collect::<String>();
        if !cleaned.is_empty() && cleaned != "." && cleaned != ".." {
            return cleaned.chars().take(255).collect();
        }
    }
    let fallback = fallback.trim();
    if fallback.is_empty() {
        "url_asset".to_string()
    } else {
        fallback.chars().take(255).collect()
    }
}

fn derive_asset_key_from_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.is_empty()
        && trimmed.chars().count() <= 128
        && !trimmed
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return trimmed.to_string();
    }
    let cleaned: String = trimmed
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-' | ':') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let key: String = cleaned.trim_matches('_').chars().take(100).collect();
    if key.is_empty() {
        format!("url_{}", &Uuid::new_v4().simple().to_string()[..12])
    } else {
        key
    }
}

#[derive(Serialize)]
struct AssetUrlCanonicalPayload<'a> {
    asset_key: &'a str,
    kind: &'a str,
    name: &'a str,
    relative_path: &'a str,
    mime_type: &'a str,
    filename: &'a str,
    sha256: &'a str,
    size_bytes: i64,
    url: Option<&'a str>,
    delivery: &'a str,
    metadata_json: &'a Value,
}

/// Maps a UI/session locale tag to the default project `faker_locale`.
pub fn default_faker_locale_for_ui(ui_locale: Option<&str>) -> &'static str {
    match ui_locale.map(str::trim) {
        Some(loc) if loc.to_ascii_lowercase().starts_with("en") => "en",
        _ => "zh_CN",
    }
}

/// Executes a concrete workflow step mutation and returns `(target_type, target_id, output_json, snapshot_before, snapshot_after)`.
pub async fn execute_workflow_tool_tx(
    tx: &mut Transaction<'_, Postgres>,
    principal: &AuthPrincipal,
    project_id: Option<Uuid>,
    tool_name: &str,
    input: &Value,
) -> Result<(String, Option<Uuid>, Value, Value, Value), ServerError> {
    execute_workflow_tool_tx_with_locale(tx, principal, project_id, tool_name, input, None).await
}

/// Executes a concrete workflow step mutation with an optional UI/session locale hint for defaults.
pub async fn execute_workflow_tool_tx_with_locale(
    tx: &mut Transaction<'_, Postgres>,
    principal: &AuthPrincipal,
    project_id: Option<Uuid>,
    tool_name: &str,
    input: &Value,
    ui_locale: Option<&str>,
) -> Result<(String, Option<Uuid>, Value, Value, Value), ServerError> {
    match tool_name {
        "create_project" => {
            let user = principal.require_user()?;
            let code = input
                .get("code")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            validate_project_code(&code)?;
            let name = input
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    ServerError::validation_failed("项目名称不能为空", "Project name must not be empty")
                })?
                .to_string();
            validate_max_chars(&name, 120, "项目名称", "name")?;
            let description = input
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let faker_locale = input
                .get("faker_locale")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| default_faker_locale_for_ui(ui_locale))
                .to_string();
            validate_max_chars(&faker_locale, 16, "Faker 语言区域", "faker_locale")?;
            let base_path = input
                .get("base_path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            validate_max_chars(&base_path, 255, "基础路径", "base_path")?;
            let default_port = match input.get("default_port") {
                None | Some(Value::Null) => 8080,
                Some(value) => {
                    let port = value.as_i64().ok_or_else(|| {
                        ServerError::validation_failed("default_port 必须为整数", "`default_port` must be an integer")
                    })?;
                    if !(1..=65535).contains(&port) {
                        return Err(ServerError::validation_failed(
                            "默认端口 default_port 必须在 1 到 65535 之间",
                            "Project `default_port` must be between 1 and 65535",
                        ));
                    }
                    i32::try_from(port).map_err(|_| ServerError::validation_failed("default_port 超出范围", "`default_port` overflow"))?
                }
            };
            let global_headers = input.get("global_headers").cloned().unwrap_or_else(|| json!({}));
            if !global_headers.is_object() {
                return Err(ServerError::validation_failed(
                    "global_headers 必须为 JSON 对象",
                    "Project `global_headers` must be a JSON object",
                ));
            }
            let is_public = input.get("is_public").and_then(Value::as_bool).unwrap_or(false);
            let record_misses = input
                .get("record_misses")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let log_retention_days = match input.get("log_retention_days") {
                None | Some(Value::Null) => None,
                Some(value) => {
                    let days = value.as_i64().ok_or_else(|| {
                        ServerError::validation_failed(
                            "日志保留天数 log_retention_days 必须为整数",
                            "`log_retention_days` must be an integer",
                        )
                    })?;
                    if days <= 0 || days > i64::from(i32::MAX) {
                        return Err(ServerError::validation_failed(
                            "日志保留天数 log_retention_days 必须大于 0",
                            "Project `log_retention_days` must be greater than 0",
                        ));
                    }
                    Some(days as i32)
                }
            };
            let cors_origins = input.get("cors_origins").filter(|v| !v.is_null()).cloned();
            if let Some(ref cors) = cors_origins {
                let arr = cors.as_array().ok_or_else(|| {
                    ServerError::validation_failed(
                        "cors_origins 必须为字符串数组",
                        "Project `cors_origins` must be an array of origin strings",
                    )
                })?;
                for item in arr {
                    let origin = item.as_str().ok_or_else(|| {
                        ServerError::validation_failed(
                            "cors_origins 中的每一项必须为字符串",
                            "Each entry in `cors_origins` must be a string",
                        )
                    })?;
                    if origin.trim().is_empty() || origin.trim() == "*" {
                        return Err(ServerError::validation_failed(
                            "cors_origins 不允许空字符串或通配符 `*`",
                            "Project `cors_origins` must not contain empty values or `*`",
                        ));
                    }
                }
            }
            let upstream_proxy = input.get("upstream_proxy").filter(|v| !v.is_null()).cloned();
            if let Some(ref proxy) = upstream_proxy {
                if !proxy.is_object() {
                    return Err(ServerError::validation_failed(
                        "upstream_proxy 必须为 JSON 对象",
                        "Project `upstream_proxy` must be a JSON object",
                    ));
                }
            }
            let inserted = sqlx::query_as::<_, ProjectRecord>(
                r#"
                INSERT INTO simmock_projects (
                    code, name, description, faker_locale, base_path, default_port,
                    global_headers, cors_origins, upstream_proxy, owner_id, is_public,
                    record_misses, log_retention_days
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
                RETURNING id, code, name, description, faker_locale, base_path, default_port,
                          global_headers, cors_origins, upstream_proxy, default_datasource_id,
                          owner_id, is_public, is_disabled, record_misses, log_retention_days,
                          created_at, updated_at
                "#,
            )
            .bind(&code)
            .bind(&name)
            .bind(&description)
            .bind(&faker_locale)
            .bind(&base_path)
            .bind(default_port)
            .bind(&global_headers)
            .bind(&cors_origins)
            .bind(&upstream_proxy)
            .bind(user.user_id)
            .bind(is_public)
            .bind(record_misses)
            .bind(log_retention_days)
            .fetch_one(&mut **tx)
            .await
            .map_err(|err| {
                if unique_violation_constraint(&err).is_some() {
                    ServerError::project_code_exists()
                } else {
                    ServerError::from(err)
                }
            })?;
            sqlx::query(
                "INSERT INTO simmock_project_members (project_id, user_id, role) VALUES ($1, $2, 'owner')",
            )
            .bind(inserted.id)
            .bind(user.user_id)
            .execute(&mut **tx)
            .await?;
            Ok((
                "project".to_string(),
                Some(inserted.id),
                json!({
                    "project_id": inserted.id,
                    "code": inserted.code,
                    "name": inserted.name,
                    "faker_locale": inserted.faker_locale,
                    "default_port": inserted.default_port
                }),
                Value::Null,
                json!({
                    "kind": "create_project",
                    "project_id": inserted.id,
                    "code": inserted.code,
                    "name": inserted.name,
                    "updated_at": inserted.updated_at.to_rfc3339()
                }),
            ))
        }
        "update_project" => {
            let pid = require_effective_project_id(project_id, input)?;
            let current = sqlx::query_as::<_, ProjectRecord>(
                r#"
                SELECT id, code, name, description, faker_locale, base_path, default_port,
                       global_headers, cors_origins, upstream_proxy, default_datasource_id,
                       owner_id, is_public, is_disabled, record_misses, log_retention_days,
                       created_at, updated_at
                FROM simmock_projects WHERE id = $1 FOR UPDATE
                "#,
            )
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| ServerError::not_found("项目不存在", "Project not found"))?;
            let next_name = match input.get("name") {
                None | Some(Value::Null) => current.name.clone(),
                Some(Value::String(raw)) => {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        return Err(ServerError::validation_failed(
                            "项目名称不能为空",
                            "Project name must not be empty",
                        ));
                    }
                    validate_max_chars(trimmed, 120, "项目名称", "name")?;
                    trimmed.to_string()
                }
                Some(_) => {
                    return Err(ServerError::validation_failed(
                        "项目名称必须为字符串",
                        "Project `name` must be a string",
                    ));
                }
            };
            let next_description = match input.get("description") {
                None => current.description.clone(),
                Some(Value::Null) => String::new(),
                Some(Value::String(raw)) => raw.clone(),
                Some(_) => {
                    return Err(ServerError::validation_failed(
                        "项目描述必须为字符串",
                        "Project `description` must be a string",
                    ));
                }
            };
            let next_faker_locale = match input.get("faker_locale") {
                None | Some(Value::Null) => current.faker_locale.clone(),
                Some(Value::String(raw)) => {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        return Err(ServerError::validation_failed(
                            "Faker 语言区域不能为空",
                            "Project `faker_locale` must not be empty",
                        ));
                    }
                    validate_max_chars(trimmed, 16, "Faker 语言区域", "faker_locale")?;
                    trimmed.to_string()
                }
                Some(_) => {
                    return Err(ServerError::validation_failed(
                        "faker_locale 必须为字符串",
                        "Project `faker_locale` must be a string",
                    ));
                }
            };
            let next_base_path = match input.get("base_path") {
                None | Some(Value::Null) => current.base_path.clone(),
                Some(Value::String(raw)) => {
                    let trimmed = raw.trim().to_string();
                    validate_max_chars(&trimmed, 255, "基础路径", "base_path")?;
                    trimmed
                }
                Some(_) => {
                    return Err(ServerError::validation_failed(
                        "base_path 必须为字符串",
                        "Project `base_path` must be a string",
                    ));
                }
            };
            let next_default_port = match input.get("default_port") {
                None | Some(Value::Null) => current.default_port,
                Some(value) => {
                    let port = value.as_i64().ok_or_else(|| {
                        ServerError::validation_failed("default_port 必须为整数", "`default_port` must be an integer")
                    })?;
                    if !(1..=65535).contains(&port) {
                        return Err(ServerError::validation_failed(
                            "默认端口 default_port 必须在 1 到 65535 之间",
                            "Project `default_port` must be between 1 and 65535",
                        ));
                    }
                    port as i32
                }
            };
            let next_global_headers = match input.get("global_headers") {
                None => current.global_headers.clone(),
                Some(value) if value.is_object() => value.clone(),
                Some(_) => {
                    return Err(ServerError::validation_failed(
                        "global_headers 必须为 JSON 对象",
                        "Project `global_headers` must be a JSON object",
                    ));
                }
            };
            let next_cors_origins = match input.get("cors_origins") {
                None => current.cors_origins.clone(),
                Some(Value::Null) => None,
                Some(value) => {
                    let arr = value.as_array().ok_or_else(|| {
                        ServerError::validation_failed(
                            "cors_origins 必须为字符串数组",
                            "Project `cors_origins` must be an array of origin strings",
                        )
                    })?;
                    for item in arr {
                        let origin = item.as_str().ok_or_else(|| {
                            ServerError::validation_failed(
                                "cors_origins 中的每一项必须为字符串",
                                "Each entry in `cors_origins` must be a string",
                            )
                        })?;
                        if origin.trim().is_empty() || origin.trim() == "*" {
                            return Err(ServerError::validation_failed(
                                "cors_origins 不允许空字符串或通配符 `*`",
                                "Project `cors_origins` must not contain empty values or `*`",
                            ));
                        }
                    }
                    Some(value.clone())
                }
            };
            let next_upstream_proxy = match input.get("upstream_proxy") {
                None => current.upstream_proxy.clone(),
                Some(Value::Null) => None,
                Some(value) => {
                    if !value.is_object() {
                        return Err(ServerError::validation_failed(
                            "upstream_proxy 必须为 JSON 对象",
                            "Project `upstream_proxy` must be a JSON object",
                        ));
                    }
                    Some(value.clone())
                }
            };
            let next_is_public = input
                .get("is_public")
                .map(|v| {
                    v.as_bool().ok_or_else(|| {
                        ServerError::validation_failed("is_public 必须为布尔值", "`is_public` must be a boolean")
                    })
                })
                .transpose()?
                .unwrap_or(current.is_public);
            let next_is_disabled = input
                .get("is_disabled")
                .map(|v| {
                    v.as_bool().ok_or_else(|| {
                        ServerError::validation_failed("is_disabled 必须为布尔值", "`is_disabled` must be a boolean")
                    })
                })
                .transpose()?
                .unwrap_or(current.is_disabled);
            let next_record_misses = input
                .get("record_misses")
                .map(|v| {
                    v.as_bool().ok_or_else(|| {
                        ServerError::validation_failed(
                            "record_misses 必须为布尔值",
                            "`record_misses` must be a boolean",
                        )
                    })
                })
                .transpose()?
                .unwrap_or(current.record_misses);
            let next_log_retention_days = match input.get("log_retention_days") {
                None => current.log_retention_days,
                Some(Value::Null) => None,
                Some(value) => {
                    let days = value.as_i64().ok_or_else(|| {
                        ServerError::validation_failed(
                            "日志保留天数 log_retention_days 必须为整数",
                            "`log_retention_days` must be an integer",
                        )
                    })?;
                    if days <= 0 || days > i64::from(i32::MAX) {
                        return Err(ServerError::validation_failed(
                            "日志保留天数 log_retention_days 必须大于 0",
                            "Project `log_retention_days` must be greater than 0",
                        ));
                    }
                    Some(days as i32)
                }
            };
            let updated = sqlx::query_as::<_, ProjectRecord>(
                r#"
                UPDATE simmock_projects
                SET name = $2, description = $3, faker_locale = $4, base_path = $5,
                    default_port = $6, global_headers = $7, cors_origins = $8,
                    upstream_proxy = $9, is_public = $10, is_disabled = $11,
                    record_misses = $12, log_retention_days = $13, updated_at = NOW()
                WHERE id = $1
                RETURNING id, code, name, description, faker_locale, base_path, default_port,
                          global_headers, cors_origins, upstream_proxy, default_datasource_id,
                          owner_id, is_public, is_disabled, record_misses, log_retention_days,
                          created_at, updated_at
                "#,
            )
            .bind(pid)
            .bind(&next_name)
            .bind(&next_description)
            .bind(&next_faker_locale)
            .bind(&next_base_path)
            .bind(next_default_port)
            .bind(&next_global_headers)
            .bind(&next_cors_origins)
            .bind(&next_upstream_proxy)
            .bind(next_is_public)
            .bind(next_is_disabled)
            .bind(next_record_misses)
            .bind(next_log_retention_days)
            .fetch_one(&mut **tx)
            .await?;
            let mut before = serde_json::to_value(&current).unwrap_or_else(|_| json!({}));
            if let Value::Object(map) = &mut before {
                map.insert("kind".to_string(), json!("update_project"));
                map.insert("updated_at".to_string(), json!(current.updated_at.to_rfc3339()));
            }
            let mut after = serde_json::to_value(&updated).unwrap_or_else(|_| json!({}));
            if let Value::Object(map) = &mut after {
                map.insert("kind".to_string(), json!("update_project"));
                map.insert("updated_at".to_string(), json!(updated.updated_at.to_rfc3339()));
            }
            Ok((
                "project".to_string(),
                Some(pid),
                json!({ "project_id": pid, "code": updated.code, "name": updated.name }),
                before,
                after,
            ))
        }
        "delete_project" => {
            let pid = require_effective_project_id(project_id, input)?;
            let current = sqlx::query_as::<_, ProjectRecord>(
                r#"
                SELECT id, code, name, description, faker_locale, base_path, default_port,
                       global_headers, cors_origins, upstream_proxy, default_datasource_id,
                       owner_id, is_public, is_disabled, record_misses, log_retention_days,
                       created_at, updated_at
                FROM simmock_projects WHERE id = $1 FOR UPDATE
                "#,
            )
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| ServerError::not_found("项目不存在", "Project not found"))?;
            let members: Vec<(Uuid, String)> = sqlx::query_as(
                "SELECT user_id, role FROM simmock_project_members WHERE project_id = $1",
            )
            .bind(pid)
            .fetch_all(&mut **tx)
            .await?;
            sqlx::query("DELETE FROM simmock_projects WHERE id = $1")
                .bind(pid)
                .execute(&mut **tx)
                .await?;
            let mut before = serde_json::to_value(&current).unwrap_or_else(|_| json!({}));
            if let Value::Object(map) = &mut before {
                map.insert("kind".to_string(), json!("delete_project"));
                map.insert("updated_at".to_string(), json!(current.updated_at.to_rfc3339()));
                map.insert(
                    "members".to_string(),
                    json!(members
                        .iter()
                        .map(|(user_id, role)| json!({ "user_id": user_id, "role": role }))
                        .collect::<Vec<_>>()),
                );
            }
            Ok((
                "project".to_string(),
                Some(pid),
                json!({ "deleted_project_id": pid }),
                before,
                json!({ "kind": "delete_project", "deleted_project_id": pid }),
            ))
        }
        "update_directory" => {
            let pid = require_effective_project_id(project_id, input)?;
            let dir_id = parse_req_uuid(
                input,
                "directory_id",
                "directory_id 格式无效",
                "Invalid `directory_id` UUID",
            )?;
            let current = sqlx::query_as::<_, DirectoryRecord>(
                "SELECT id, project_id, parent_id, path, name, sort_order, canonical_hash, created_at, updated_at
                 FROM simmock_directories WHERE id = $1 AND project_id = $2 FOR UPDATE",
            )
            .bind(dir_id)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| ServerError::not_found("目录不存在", "Directory not found"))?;
            let next_parent_id = if input.as_object().is_some_and(|obj| obj.contains_key("parent_id")) {
                let candidate = parse_opt_uuid(input, "parent_id", "parent_id 必须为 UUID", "`parent_id` must be a UUID")?;
                if let Some(parent_id) = candidate {
                    if parent_id == dir_id {
                        return Err(ServerError::validation_failed(
                            "目录不能将自身设为父目录",
                            "Directory cannot be set as its own parent",
                        ));
                    }
                    let parent_exists: Option<Uuid> = sqlx::query_scalar(
                        "SELECT id FROM simmock_directories WHERE id = $1 AND project_id = $2",
                    )
                    .bind(parent_id)
                    .bind(pid)
                    .fetch_optional(&mut **tx)
                    .await?;
                    if parent_exists.is_none() {
                        return Err(ServerError::not_found(
                            "目标父目录不存在或不属于当前项目",
                            "Target parent directory not found in this project",
                        ));
                    }
                    let forms_cycle: bool = sqlx::query_scalar(
                        r#"
                        WITH RECURSIVE ancestors AS (
                            SELECT id, parent_id, 0 AS depth
                            FROM simmock_directories
                            WHERE id = $1 AND project_id = $2
                            UNION ALL
                            SELECT d.id, d.parent_id, a.depth + 1
                            FROM simmock_directories d
                            JOIN ancestors a ON d.id = a.parent_id
                            WHERE d.project_id = $2 AND a.depth < 1024
                        )
                        SELECT EXISTS(SELECT 1 FROM ancestors WHERE id = $3)
                        "#,
                    )
                    .bind(parent_id)
                    .bind(pid)
                    .bind(dir_id)
                    .fetch_one(&mut **tx)
                    .await?;
                    if forms_cycle {
                        return Err(ServerError::validation_failed(
                            "不能将子孙目录设为父目录（存在循环引用）",
                            "Cannot assign a descendant directory as parent (cycle detected)",
                        ));
                    }
                }
                candidate
            } else {
                current.parent_id
            };
            let next_name = match input.get("name") {
                None | Some(Value::Null) => current.name.clone(),
                Some(Value::String(raw)) => validate_directory_name(raw)?,
                Some(_) => {
                    return Err(ServerError::validation_failed(
                        "目录名称必须为字符串",
                        "Directory `name` must be a string",
                    ));
                }
            };
            let next_path = match input.get("path") {
                None | Some(Value::Null) => current.path.clone(),
                Some(Value::String(raw)) => normalize_directory_path(raw)?,
                Some(_) => {
                    return Err(ServerError::validation_failed(
                        "目录路径必须为字符串",
                        "Directory `path` must be a string",
                    ));
                }
            };
            let next_sort_order = match input.get("sort_order") {
                None | Some(Value::Null) => current.sort_order,
                Some(value) => i32::try_from(value.as_i64().ok_or_else(|| {
                    ServerError::validation_failed("sort_order 必须为整数", "`sort_order` must be an integer")
                })?)
                .map_err(|_| ServerError::validation_failed("sort_order 超出范围", "`sort_order` overflow"))?,
            };
            let next_hash = compute_directory_hash(
                next_parent_id,
                &next_path,
                &next_name,
                next_sort_order,
            )?;
            let updated = sqlx::query_as::<_, DirectoryRecord>(
                r#"
                UPDATE simmock_directories
                SET parent_id = $2, path = $3, name = $4, sort_order = $5,
                    canonical_hash = $6, updated_at = NOW()
                WHERE id = $1
                RETURNING id, project_id, parent_id, path, name, sort_order, canonical_hash, created_at, updated_at
                "#,
            )
            .bind(dir_id)
            .bind(next_parent_id)
            .bind(&next_path)
            .bind(&next_name)
            .bind(next_sort_order)
            .bind(&next_hash)
            .fetch_one(&mut **tx)
            .await
            .map_err(|err| {
                if unique_violation_constraint(&err).is_some() {
                    ServerError::conflict(
                        "同项目下已存在相同路径的目录",
                        "A directory with this path already exists in the project",
                    )
                } else {
                    ServerError::from(err)
                }
            })?;
            let mut before = serde_json::to_value(&current).unwrap_or_else(|_| json!({}));
            if let Value::Object(map) = &mut before {
                map.insert("kind".to_string(), json!("update_directory"));
                map.insert("updated_at".to_string(), json!(current.updated_at.to_rfc3339()));
            }
            let mut after = serde_json::to_value(&updated).unwrap_or_else(|_| json!({}));
            if let Value::Object(map) = &mut after {
                map.insert("kind".to_string(), json!("update_directory"));
                map.insert("updated_at".to_string(), json!(updated.updated_at.to_rfc3339()));
            }
            Ok((
                "directory".to_string(),
                Some(dir_id),
                json!({ "directory_id": dir_id, "path": updated.path, "name": updated.name }),
                before,
                after,
            ))
        }
        "delete_directory" => {
            let pid = require_effective_project_id(project_id, input)?;
            let dir_id = parse_req_uuid(
                input,
                "directory_id",
                "directory_id 格式无效",
                "Invalid `directory_id` UUID",
            )?;
            let current = sqlx::query_as::<_, DirectoryRecord>(
                "SELECT id, project_id, parent_id, path, name, sort_order, canonical_hash, created_at, updated_at
                 FROM simmock_directories WHERE id = $1 AND project_id = $2 FOR UPDATE",
            )
            .bind(dir_id)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| ServerError::not_found("目录不存在", "Directory not found"))?;
            sqlx::query("DELETE FROM simmock_directories WHERE id = $1")
                .bind(dir_id)
                .execute(&mut **tx)
                .await?;
            let mut before = serde_json::to_value(&current).unwrap_or_else(|_| json!({}));
            if let Value::Object(map) = &mut before {
                map.insert("kind".to_string(), json!("delete_directory"));
                map.insert("updated_at".to_string(), json!(current.updated_at.to_rfc3339()));
            }
            Ok((
                "directory".to_string(),
                Some(dir_id),
                json!({ "deleted_directory_id": dir_id }),
                before,
                json!({ "kind": "delete_directory", "deleted_directory_id": dir_id }),
            ))
        }
        "create_directory" => {
            let pid = require_effective_project_id(project_id, input)?;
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
            let (dir_id, dir_updated_at): (Uuid, DateTime<Utc>) = sqlx::query_as(
                "INSERT INTO simmock_directories (project_id, path, name)
                 VALUES ($1, $2, $3)
                 RETURNING id, updated_at",
            )
            .bind(pid)
            .bind(&clean_path)
            .bind(&name)
            .fetch_one(&mut **tx)
            .await
            .map_err(|err| {
                if unique_violation_constraint(&err).is_some() {
                    ServerError::conflict(
                        "同项目下已存在相同路径的目录",
                        "A directory with this path already exists in the project",
                    )
                } else {
                    ServerError::from(err)
                }
            })?;
            Ok((
                "directory".to_string(),
                Some(dir_id),
                json!({ "directory_id": dir_id, "project_id": pid, "path": clean_path, "name": name }),
                Value::Null,
                json!({
                    "kind": "create_directory",
                    "directory_id": dir_id,
                    "project_id": pid,
                    "updated_at": dir_updated_at.to_rfc3339()
                }),
            ))
        }
        "create_api" => {
            let pid = require_effective_project_id(project_id, input)?;
            let protocol = match input.get("protocol").and_then(Value::as_str) {
                Some(raw) => validate_protocol(raw)?,
                None => "http".to_string(),
            };
            let match_type = match input.get("match_type").and_then(Value::as_str) {
                Some(raw) => validate_match_type(raw)?,
                None => "exact".to_string(),
            };
            let default_method = if matches!(protocol.as_str(), "grpc" | "graphql") {
                "POST"
            } else {
                "GET"
            };
            let method = match input.get("method").and_then(Value::as_str) {
                Some(raw) => validate_method(raw)?,
                None => default_method.to_string(),
            };
            let raw_path = input
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("/")
                .trim();
            let path = validate_api_path(raw_path, &protocol, &match_type)?;
            let name = match input.get("name").and_then(Value::as_str) {
                Some(raw) if !raw.trim().is_empty() => {
                    let trimmed = raw.trim();
                    validate_max_chars(trimmed, 120, "接口名称", "name")?;
                    trimmed.to_string()
                }
                _ => {
                    if path.trim().is_empty() {
                        return Err(ServerError::validation_failed(
                            "接口名称不能为空",
                            "API name must not be empty",
                        ));
                    }
                    validate_max_chars(&path, 120, "接口名称", "name")?;
                    path.clone()
                }
            };
            let description = input
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let priority = match input.get("priority") {
                None | Some(Value::Null) => 0,
                Some(value) => i32::try_from(value.as_i64().ok_or_else(|| {
                    ServerError::validation_failed("priority 必须为整数", "`priority` must be an integer")
                })?)
                .map_err(|_| ServerError::validation_failed("priority 超出范围", "`priority` overflow"))?,
            };
            let sort_order = match input.get("sort_order") {
                None | Some(Value::Null) => 0,
                Some(value) => i32::try_from(value.as_i64().ok_or_else(|| {
                    ServerError::validation_failed("sort_order 必须为整数", "`sort_order` must be an integer")
                })?)
                .map_err(|_| ServerError::validation_failed("sort_order 超出范围", "`sort_order` overflow"))?,
            };
            let dir_id = parse_opt_uuid(
                input,
                "directory_id",
                "directory_id 必须为有效 UUID",
                "`directory_id` must be a valid UUID",
            )?;
            if let Some(parsed) = dir_id {
                let owned: Option<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM simmock_directories WHERE id = $1 AND project_id = $2",
                )
                .bind(parsed)
                .bind(pid)
                .fetch_optional(&mut **tx)
                .await?;
                if owned.is_none() {
                    return Err(ServerError::not_found(
                        "指定目录不存在或不属于当前项目",
                        "Directory not found in project",
                    ));
                }
            }
            let pre_steps = input
                .get("pre_steps")
                .cloned()
                .filter(|v| !v.is_null())
                .unwrap_or_else(|| json!([]));
            if !pre_steps.is_array() {
                return Err(ServerError::validation_failed(
                    "前置步骤 pre_steps 必须为 JSON 数组",
                    "`pre_steps` must be a JSON array",
                ));
            }
            let post_steps = input
                .get("post_steps")
                .cloned()
                .filter(|v| !v.is_null())
                .unwrap_or_else(|| json!([]));
            if !post_steps.is_array() {
                return Err(ServerError::validation_failed(
                    "后置步骤 post_steps 必须为 JSON 数组",
                    "`post_steps` must be a JSON array",
                ));
            }
            let assertions = input
                .get("assertions")
                .cloned()
                .filter(|v| !v.is_null())
                .unwrap_or_else(|| json!([]));
            if !assertions.is_array() {
                return Err(ServerError::validation_failed(
                    "断言配置 assertions 必须为 JSON 数组",
                    "`assertions` must be a JSON array",
                ));
            }
            let grpc_spec = input.get("grpc_spec").filter(|v| !v.is_null()).cloned();
            if let Some(ref spec) = grpc_spec {
                if !spec.is_object() {
                    return Err(ServerError::validation_failed(
                        "grpc_spec 必须为 JSON 对象",
                        "`grpc_spec` must be a JSON object",
                    ));
                }
            }
            let canonical_hash = compute_api_hash(
                dir_id,
                &protocol,
                &method,
                &path,
                &match_type,
                priority,
                sort_order,
                &name,
                &description,
                &pre_steps,
                &post_steps,
                &grpc_spec,
                &assertions,
            )?;
            let (api_id, api_updated_at): (Uuid, DateTime<Utc>) = sqlx::query_as(
                r#"
                INSERT INTO simmock_apis (
                    project_id, directory_id, protocol, method, path, match_type,
                    priority, sort_order, name, description, pre_steps, post_steps,
                    grpc_spec, assertions, canonical_hash
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
                RETURNING id, updated_at
                "#,
            )
            .bind(pid)
            .bind(dir_id)
            .bind(&protocol)
            .bind(&method)
            .bind(&path)
            .bind(&match_type)
            .bind(priority)
            .bind(sort_order)
            .bind(&name)
            .bind(&description)
            .bind(&pre_steps)
            .bind(&post_steps)
            .bind(&grpc_spec)
            .bind(&assertions)
            .bind(&canonical_hash)
            .fetch_one(&mut **tx)
            .await
            .map_err(|err| {
                if unique_violation_constraint(&err).is_some() {
                    ServerError::conflict(
                        "同项目下相同协议、方法与路径的接口已存在",
                        "An API with the same protocol, method, and path already exists in this project",
                    )
                } else if is_foreign_key_violation(&err) {
                    ServerError::not_found(
                        "指定目录不存在或不属于当前项目",
                        "Directory not found in this project",
                    )
                } else {
                    ServerError::from(err)
                }
            })?;
            Ok((
                "api".to_string(),
                Some(api_id),
                json!({
                    "api_id": api_id,
                    "project_id": pid,
                    "protocol": protocol,
                    "method": method,
                    "path": path,
                    "name": name,
                    "canonical_hash": canonical_hash
                }),
                Value::Null,
                json!({
                    "kind": "create_api",
                    "api_id": api_id,
                    "project_id": pid,
                    "updated_at": api_updated_at.to_rfc3339()
                }),
            ))
        }
        "update_api" => {
            let pid = require_effective_project_id(project_id, input)?;
            let api_id = parse_req_uuid(
                input,
                "api_id",
                "api_id 必须为 UUID",
                "`api_id` must be a UUID",
            )?;
            let current = sqlx::query_as::<_, ApiRecord>(
                r#"
                SELECT id, project_id, directory_id, protocol, method, path, match_type,
                       priority, sort_order, name, description, pre_steps, post_steps,
                       grpc_spec, assertions, canonical_hash, created_at, updated_at
                FROM simmock_apis WHERE id = $1 AND project_id = $2 FOR UPDATE
                "#,
            )
            .bind(api_id)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| ServerError::not_found("接口不存在", "API not found"))?;
            let next_directory_id = if input.as_object().is_some_and(|obj| obj.contains_key("directory_id")) {
                let candidate = parse_opt_uuid(
                    input,
                    "directory_id",
                    "directory_id 必须为有效 UUID",
                    "`directory_id` must be a valid UUID",
                )?;
                if let Some(dir_id) = candidate {
                    let owned: Option<Uuid> = sqlx::query_scalar(
                        "SELECT id FROM simmock_directories WHERE id = $1 AND project_id = $2",
                    )
                    .bind(dir_id)
                    .bind(pid)
                    .fetch_optional(&mut **tx)
                    .await?;
                    if owned.is_none() {
                        return Err(ServerError::not_found(
                            "指定目录不存在或不属于当前项目",
                            "Directory not found in project",
                        ));
                    }
                }
                candidate
            } else {
                current.directory_id
            };
            let next_protocol = match input.get("protocol").and_then(Value::as_str) {
                Some(raw) => validate_protocol(raw)?,
                None => current.protocol.clone(),
            };
            let next_method = match input.get("method").and_then(Value::as_str) {
                Some(raw) => validate_method(raw)?,
                None => current.method.clone(),
            };
            let next_match_type = match input.get("match_type").and_then(Value::as_str) {
                Some(raw) => validate_match_type(raw)?,
                None => current.match_type.clone(),
            };
            let next_path = match input.get("path").and_then(Value::as_str) {
                Some(raw) => validate_api_path(raw, &next_protocol, &next_match_type)?,
                None => validate_api_path(&current.path, &next_protocol, &next_match_type)?,
            };
            let next_priority = match input.get("priority") {
                None | Some(Value::Null) => current.priority,
                Some(value) => i32::try_from(value.as_i64().ok_or_else(|| {
                    ServerError::validation_failed("priority 必须为整数", "`priority` must be an integer")
                })?)
                .map_err(|_| ServerError::validation_failed("priority 超出范围", "`priority` overflow"))?,
            };
            let next_sort_order = match input.get("sort_order") {
                None | Some(Value::Null) => current.sort_order,
                Some(value) => i32::try_from(value.as_i64().ok_or_else(|| {
                    ServerError::validation_failed("sort_order 必须为整数", "`sort_order` must be an integer")
                })?)
                .map_err(|_| ServerError::validation_failed("sort_order 超出范围", "`sort_order` overflow"))?,
            };
            let next_name = match input.get("name") {
                None | Some(Value::Null) => current.name.clone(),
                Some(Value::String(raw)) => {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        return Err(ServerError::validation_failed(
                            "接口名称不能为空",
                            "API name must not be empty",
                        ));
                    }
                    validate_max_chars(trimmed, 120, "接口名称", "name")?;
                    trimmed.to_string()
                }
                Some(_) => {
                    return Err(ServerError::validation_failed(
                        "接口名称必须为字符串",
                        "API `name` must be a string",
                    ));
                }
            };
            let next_description = match input.get("description") {
                None => current.description.clone(),
                Some(Value::Null) => String::new(),
                Some(Value::String(raw)) => raw.clone(),
                Some(_) => {
                    return Err(ServerError::validation_failed(
                        "接口描述必须为字符串",
                        "API `description` must be a string",
                    ));
                }
            };
            let next_pre_steps = match input.get("pre_steps") {
                None | Some(Value::Null) => current.pre_steps.clone(),
                Some(value) if value.is_array() => value.clone(),
                Some(_) => {
                    return Err(ServerError::validation_failed(
                        "前置步骤 pre_steps 必须为 JSON 数组",
                        "`pre_steps` must be a JSON array",
                    ));
                }
            };
            let next_post_steps = match input.get("post_steps") {
                None | Some(Value::Null) => current.post_steps.clone(),
                Some(value) if value.is_array() => value.clone(),
                Some(_) => {
                    return Err(ServerError::validation_failed(
                        "后置步骤 post_steps 必须为 JSON 数组",
                        "`post_steps` must be a JSON array",
                    ));
                }
            };
            let next_assertions = match input.get("assertions") {
                None | Some(Value::Null) => current.assertions.clone(),
                Some(value) if value.is_array() => value.clone(),
                Some(_) => {
                    return Err(ServerError::validation_failed(
                        "断言配置 assertions 必须为 JSON 数组",
                        "`assertions` must be a JSON array",
                    ));
                }
            };
            let next_grpc_spec = match input.get("grpc_spec") {
                None => current.grpc_spec.clone(),
                Some(Value::Null) => None,
                Some(value) if value.is_object() => Some(value.clone()),
                Some(_) => {
                    return Err(ServerError::validation_failed(
                        "grpc_spec 必须为 JSON 对象或 null",
                        "`grpc_spec` must be a JSON object or null",
                    ));
                }
            };
            let next_hash = compute_api_hash(
                next_directory_id,
                &next_protocol,
                &next_method,
                &next_path,
                &next_match_type,
                next_priority,
                next_sort_order,
                &next_name,
                &next_description,
                &next_pre_steps,
                &next_post_steps,
                &next_grpc_spec,
                &next_assertions,
            )?;
            let updated = sqlx::query_as::<_, ApiRecord>(
                r#"
                UPDATE simmock_apis
                SET directory_id = $2, protocol = $3, method = $4, path = $5,
                    match_type = $6, priority = $7, sort_order = $8, name = $9,
                    description = $10, pre_steps = $11, post_steps = $12,
                    grpc_spec = $13, assertions = $14, canonical_hash = $15,
                    updated_at = NOW()
                WHERE id = $1
                RETURNING id, project_id, directory_id, protocol, method, path, match_type,
                          priority, sort_order, name, description, pre_steps, post_steps,
                          grpc_spec, assertions, canonical_hash, created_at, updated_at
                "#,
            )
            .bind(api_id)
            .bind(next_directory_id)
            .bind(&next_protocol)
            .bind(&next_method)
            .bind(&next_path)
            .bind(&next_match_type)
            .bind(next_priority)
            .bind(next_sort_order)
            .bind(&next_name)
            .bind(&next_description)
            .bind(&next_pre_steps)
            .bind(&next_post_steps)
            .bind(&next_grpc_spec)
            .bind(&next_assertions)
            .bind(&next_hash)
            .fetch_one(&mut **tx)
            .await
            .map_err(|err| {
                if unique_violation_constraint(&err).is_some() {
                    ServerError::conflict(
                        "同项目下相同协议、方法与路径的接口已存在",
                        "An API with the same protocol, method, and path already exists in this project",
                    )
                } else {
                    ServerError::from(err)
                }
            })?;
            let mut before = serde_json::to_value(&current).unwrap_or_else(|_| json!({}));
            if let Value::Object(map) = &mut before {
                map.insert("kind".to_string(), json!("update_api"));
                map.insert("updated_at".to_string(), json!(current.updated_at.to_rfc3339()));
            }
            let mut after = serde_json::to_value(&updated).unwrap_or_else(|_| json!({}));
            if let Value::Object(map) = &mut after {
                map.insert("kind".to_string(), json!("update_api"));
                map.insert("updated_at".to_string(), json!(updated.updated_at.to_rfc3339()));
            }
            Ok((
                "api".to_string(),
                Some(api_id),
                json!({
                    "api_id": api_id,
                    "project_id": pid,
                    "protocol": updated.protocol,
                    "method": updated.method,
                    "path": updated.path,
                    "name": updated.name,
                    "canonical_hash": updated.canonical_hash
                }),
                before,
                after,
            ))
        }
        "create_example" => {
            let pid = require_effective_project_id(project_id, input)?;
            let api_id = parse_req_uuid(
                input,
                "api_id",
                "api_id 必须为 UUID",
                "`api_id` must be a UUID",
            )?;
            let api_protocol: Option<String> = sqlx::query_scalar(
                "SELECT protocol FROM simmock_apis WHERE id = $1 AND project_id = $2 FOR UPDATE",
            )
            .bind(api_id)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await?;
            let Some(api_protocol) = api_protocol else {
                return Err(ServerError::not_found(
                    "目标接口不存在或不属于当前项目",
                    "Target API not found in project",
                ));
            };
            let fields = resolve_example_fields(input, None, &api_protocol)?;
            if fields.is_default {
                sqlx::query(
                    "UPDATE simmock_api_examples SET is_default = FALSE, updated_at = NOW()
                     WHERE api_id = $1 AND is_default = TRUE",
                )
                .bind(api_id)
                .execute(&mut **tx)
                .await?;
            }
            let (ex_id, ex_updated_at): (Uuid, DateTime<Utc>) = sqlx::query_as(
                r#"
                INSERT INTO simmock_api_examples (
                    api_id, name, match_headers, match_query, match_body, match_mode,
                    match_path_params, pre_steps, status_code, response_headers,
                    response_body, response_format, asset_refs, response_delay,
                    delay_strategy, delay_min, delay_max, asset_delivery, is_recorded,
                    is_default, sort_order, sse_events, ws_rules
                )
                VALUES (
                    $1, $2, $3, $4, $5, $6,
                    $7, $8, $9, $10,
                    $11, $12, $13, $14,
                    $15, $16, $17, $18, $19,
                    $20, $21, $22, $23
                )
                RETURNING id, updated_at
                "#,
            )
            .bind(api_id)
            .bind(&fields.name)
            .bind(&fields.match_headers)
            .bind(&fields.match_query)
            .bind(&fields.match_body)
            .bind(&fields.match_mode)
            .bind(&fields.match_path_params)
            .bind(&fields.pre_steps)
            .bind(fields.status_code)
            .bind(&fields.response_headers)
            .bind(&fields.response_body)
            .bind(&fields.response_format)
            .bind(&fields.asset_refs)
            .bind(fields.response_delay)
            .bind(&fields.delay_strategy)
            .bind(fields.delay_min)
            .bind(fields.delay_max)
            .bind(&fields.asset_delivery)
            .bind(fields.is_recorded)
            .bind(fields.is_default)
            .bind(fields.sort_order)
            .bind(&fields.sse_events)
            .bind(&fields.ws_rules)
            .fetch_one(&mut **tx)
            .await
            .map_err(|err| {
                if unique_violation_constraint(&err).is_some() {
                    ServerError::conflict(
                        "同一接口下已存在相同名称或默认示例",
                        "An example with this name or default flag already exists on this API",
                    )
                } else if is_foreign_key_violation(&err) {
                    ServerError::not_found(
                        "目标接口不存在或已被并发删除",
                        "Target API not found or was concurrently deleted",
                    )
                } else {
                    ServerError::from(err)
                }
            })?;
            Ok((
                "example".to_string(),
                Some(ex_id),
                json!({
                    "example_id": ex_id,
                    "api_id": api_id,
                    "project_id": pid,
                    "name": fields.name,
                    "status_code": fields.status_code
                }),
                Value::Null,
                json!({
                    "kind": "create_example",
                    "example_id": ex_id,
                    "api_id": api_id,
                    "project_id": pid,
                    "updated_at": ex_updated_at.to_rfc3339()
                }),
            ))
        }
        "update_example" => {
            let pid = require_effective_project_id(project_id, input)?;
            let ex_id = parse_req_uuid(
                input,
                "example_id",
                "example_id 必须为 UUID",
                "`example_id` must be a UUID",
            )?;
            let current = sqlx::query_as::<_, ExampleRecord>(
                r#"
                SELECT ex.id, ex.api_id, ex.name, ex.match_headers, ex.match_query,
                       ex.match_body, ex.match_mode, ex.match_path_params, ex.pre_steps,
                       ex.status_code, ex.response_headers, ex.response_body,
                       ex.response_format, ex.asset_refs, ex.response_delay,
                       ex.delay_strategy, ex.delay_min, ex.delay_max, ex.asset_delivery,
                       ex.is_recorded, ex.is_default, ex.sort_order, ex.sse_events,
                       ex.ws_rules, ex.latest_version_no, ex.created_at, ex.updated_at
                FROM simmock_api_examples ex
                INNER JOIN simmock_apis a ON a.id = ex.api_id
                WHERE ex.id = $1 AND a.project_id = $2
                FOR UPDATE OF ex
                "#,
            )
            .bind(ex_id)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| {
                ServerError::not_found(
                    "目标示例不存在或不属于当前项目",
                    "Target example not found in project",
                )
            })?;
            let api_protocol: String =
                sqlx::query_scalar("SELECT protocol FROM simmock_apis WHERE id = $1")
                    .bind(current.api_id)
                    .fetch_one(&mut **tx)
                    .await?;
            let fields = resolve_example_fields(input, Some(&current), &api_protocol)?;
            if fields.is_default {
                sqlx::query(
                    "UPDATE simmock_api_examples SET is_default = FALSE, updated_at = NOW()
                     WHERE api_id = $1 AND id <> $2 AND is_default = TRUE",
                )
                .bind(current.api_id)
                .bind(ex_id)
                .execute(&mut **tx)
                .await?;
            }
            let updated_at: DateTime<Utc> = sqlx::query_scalar(
                r#"
                UPDATE simmock_api_examples
                SET name = $2, match_headers = $3, match_query = $4, match_body = $5,
                    match_mode = $6, match_path_params = $7, pre_steps = $8,
                    status_code = $9, response_headers = $10, response_body = $11,
                    response_format = $12, asset_refs = $13, response_delay = $14,
                    delay_strategy = $15, delay_min = $16, delay_max = $17,
                    asset_delivery = $18, is_recorded = $19, is_default = $20,
                    sort_order = $21, sse_events = $22, ws_rules = $23,
                    latest_version_no = latest_version_no + 1, updated_at = NOW()
                WHERE id = $1
                RETURNING updated_at
                "#,
            )
            .bind(ex_id)
            .bind(&fields.name)
            .bind(&fields.match_headers)
            .bind(&fields.match_query)
            .bind(&fields.match_body)
            .bind(&fields.match_mode)
            .bind(&fields.match_path_params)
            .bind(&fields.pre_steps)
            .bind(fields.status_code)
            .bind(&fields.response_headers)
            .bind(&fields.response_body)
            .bind(&fields.response_format)
            .bind(&fields.asset_refs)
            .bind(fields.response_delay)
            .bind(&fields.delay_strategy)
            .bind(fields.delay_min)
            .bind(fields.delay_max)
            .bind(&fields.asset_delivery)
            .bind(fields.is_recorded)
            .bind(fields.is_default)
            .bind(fields.sort_order)
            .bind(&fields.sse_events)
            .bind(&fields.ws_rules)
            .fetch_one(&mut **tx)
            .await
            .map_err(|err| {
                if unique_violation_constraint(&err).is_some() {
                    ServerError::conflict(
                        "同一接口下已存在相同名称或默认示例",
                        "An example with this name or default flag already exists on this API",
                    )
                } else {
                    ServerError::from(err)
                }
            })?;
            let mut before = serde_json::to_value(&current).unwrap_or_else(|_| json!({}));
            if let Value::Object(map) = &mut before {
                map.insert("kind".to_string(), json!("update_example"));
                map.insert("updated_at".to_string(), json!(current.updated_at.to_rfc3339()));
            }
            let after = example_snapshot_value(&fields, ex_id, current.api_id, updated_at, "update_example");
            Ok((
                "example".to_string(),
                Some(ex_id),
                json!({
                    "example_id": ex_id,
                    "api_id": current.api_id,
                    "project_id": pid,
                    "name": fields.name,
                    "status_code": fields.status_code
                }),
                before,
                after,
            ))
        }
        "create_bank_operation" | "update_bank_operation" => {
            let pid = require_effective_project_id(project_id, input)?;
            let is_update = tool_name == "update_bank_operation";
            let operation_id = if is_update {
                Some(parse_req_uuid(
                    input,
                    "operation_id",
                    "operation_id 格式无效",
                    "Invalid `operation_id`",
                )?)
            } else {
                None
            };
            let existing_row = if let Some(op_id) = operation_id {
                let row = load_bank_operation_row_for_update(tx, pid, op_id)
                    .await?
                    .ok_or_else(|| {
                        ServerError::not_found(
                            "数据银行操作不存在",
                            "Bank operation not found",
                        )
                    })?;
                if snap_str(&row, "op_type", "db_query") != "db_query" {
                    return Err(ServerError::validation_failed(
                        "仅支持更新 db_query 类型的数据银行操作",
                        "Only `db_query` bank operations can be updated",
                    ));
                }
                Some(row)
            } else {
                None
            };
            let fields =
                resolve_bank_operation_field_values_tx(tx, pid, input, existing_row.as_ref())
                    .await?;
            if input_prefill_mode(input) {
                let prefill = build_bank_operation_prefill(
                    pid,
                    operation_id,
                    input_page_token_hint(input).as_deref(),
                    &fields,
                );
                let snapshot_before = existing_row.unwrap_or(Value::Null);
                let snapshot_after = json!({
                    "kind": "bank_operation_prefill",
                    "project_id": pid,
                    "operation_id": operation_id
                });
                return Ok((
                    "bank_operation".to_string(),
                    operation_id,
                    json!({ "prefill": prefill }),
                    snapshot_before,
                    snapshot_after,
                ));
            }
            if let Some(op_id) = operation_id {
                let key = existing_row
                    .as_ref()
                    .map(|row| snap_str(row, "key", "").to_string())
                    .unwrap_or_default();
                let updated_at: DateTime<Utc> = sqlx::query_scalar(
                    r#"
                    UPDATE simmock_bank_operations
                    SET name = $2, datasource_id = $3, sql_text = $4,
                        timeout_ms = $5, max_rows = $6, description = $7,
                        capture_rules = $8, updated_at = NOW()
                    WHERE id = $1 AND project_id = $9
                    RETURNING updated_at
                    "#,
                )
                .bind(op_id)
                .bind(&fields.name)
                .bind(fields.datasource_id)
                .bind(&fields.sql_text)
                .bind(fields.timeout_ms)
                .bind(fields.max_rows)
                .bind(&fields.description)
                .bind(&fields.capture_rules)
                .bind(pid)
                .fetch_one(&mut **tx)
                .await?;
                let mut before = existing_row.unwrap_or_else(|| json!({}));
                if let Some(obj) = before.as_object_mut() {
                    obj.insert("kind".to_string(), json!("update_bank_operation"));
                }
                let after = json!({
                    "kind": "update_bank_operation",
                    "operation_id": op_id,
                    "project_id": pid,
                    "updated_at": updated_at.to_rfc3339()
                });
                return Ok((
                    "bank_operation".to_string(),
                    Some(op_id),
                    json!({
                        "operation_id": op_id,
                        "id": op_id,
                        "project_id": pid,
                        "key": key,
                        "name": fields.name,
                        "datasource_id": fields.datasource_id,
                        "timeout_ms": fields.timeout_ms,
                        "max_rows": fields.max_rows,
                        "description": fields.description
                    }),
                    before,
                    after,
                ));
            }
            let key = validate_bank_key(
                &format!("wf_sql_{}", &Uuid::new_v4().simple().to_string()[..12]),
                "操作 key",
                "key",
            )?;
            let (op_id, op_updated_at): (Uuid, DateTime<Utc>) = sqlx::query_as(
                r#"
                INSERT INTO simmock_bank_operations (
                    project_id, key, name, op_type, datasource_id, sql_text,
                    capture_rules, timeout_ms, max_rows, is_write, description
                )
                VALUES ($1, $2, $3, 'db_query', $4, $5, $6, $7, $8, FALSE, $9)
                RETURNING id, updated_at
                "#,
            )
            .bind(pid)
            .bind(&key)
            .bind(&fields.name)
            .bind(fields.datasource_id)
            .bind(&fields.sql_text)
            .bind(&fields.capture_rules)
            .bind(fields.timeout_ms)
            .bind(fields.max_rows)
            .bind(&fields.description)
            .fetch_one(&mut **tx)
            .await?;
            Ok((
                "bank_operation".to_string(),
                Some(op_id),
                json!({
                    "operation_id": op_id,
                    "id": op_id,
                    "project_id": pid,
                    "key": key,
                    "name": fields.name,
                    "datasource_id": fields.datasource_id,
                    "timeout_ms": fields.timeout_ms,
                    "max_rows": fields.max_rows
                }),
                Value::Null,
                json!({
                    "kind": "create_bank_operation",
                    "operation_id": op_id,
                    "project_id": pid,
                    "updated_at": op_updated_at.to_rfc3339()
                }),
            ))
        }
        "delete_bank_operation" => {
            let pid = require_effective_project_id(project_id, input)?;
            let op_id = parse_req_uuid(
                input,
                "operation_id",
                "operation_id 格式无效",
                "Invalid `operation_id`",
            )?;
            let row_json: Option<Value> = sqlx::query_scalar(
                "SELECT row_to_json(op) FROM simmock_bank_operations op
                 WHERE op.id = $1 AND op.project_id = $2 FOR UPDATE",
            )
            .bind(op_id)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await?;
            let Some(row_json) = row_json else {
                return Err(ServerError::not_found(
                    "待删除数据银行操作不存在",
                    "Bank operation to delete not found",
                ));
            };
            let key = snap_str(&row_json, "key", "").to_string();
            let name = snap_str(&row_json, "name", "").to_string();
            sqlx::query("DELETE FROM simmock_bank_operations WHERE id = $1 AND project_id = $2")
                .bind(op_id)
                .bind(pid)
                .execute(&mut **tx)
                .await?;
            Ok((
                "bank_operation".to_string(),
                Some(op_id),
                json!({
                    "deleted_operation_id": op_id,
                    "operation_id": op_id,
                    "project_id": pid,
                    "key": key,
                    "name": name
                }),
                json!({
                    "kind": "delete_bank_operation",
                    "operation_id": op_id,
                    "project_id": pid,
                    "row": row_json
                }),
                json!({
                    "kind": "delete_bank_operation",
                    "deleted_operation_id": op_id,
                    "project_id": pid
                }),
            ))
        }
        "upsert_project_variable" => {
            let pid = require_effective_project_id(project_id, input)?;
            if input.get("is_secret").and_then(Value::as_bool) == Some(true)
                || input
                    .get("secrets_ciphertext")
                    .is_some_and(|value| !value.is_null())
            {
                return Err(ServerError::validation_failed(
                    "AI 不允许设置 Secret 变量或写入密文字段",
                    "AI tools must not set `is_secret=true` or write secret ciphertext",
                ));
            }
            let scope = input
                .get("scope")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("global")
                .to_ascii_lowercase();
            if !matches!(scope.as_str(), "global" | "api") {
                return Err(ServerError::validation_failed(
                    "无效的变量作用域 scope（仅支持 global、api）",
                    "Invalid variable scope (must be one of global, api)",
                ));
            }
            let name = input
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    ServerError::validation_failed(
                        "变量名称 name 不能为空",
                        "Bank variable `name` must not be empty",
                    )
                })?
                .to_string();
            validate_max_chars(&name, 120, "变量名称", "name")?;
            let api_id = parse_opt_uuid(
                input,
                "api_id",
                "api_id 必须为有效 UUID",
                "`api_id` must be a valid UUID",
            )?;
            let api_id = match scope.as_str() {
                "global" => {
                    if api_id.is_some() {
                        return Err(ServerError::validation_failed(
                            "global 作用域变量不能绑定 api_id",
                            "`global` scope variables must not specify `api_id`",
                        ));
                    }
                    None
                }
                _ => {
                    let Some(aid) = api_id else {
                        return Err(ServerError::validation_failed(
                            "api 作用域变量必须指定 api_id",
                            "`api` scope variables require `api_id`",
                        ));
                    };
                    let exists: Option<Uuid> = sqlx::query_scalar(
                        "SELECT id FROM simmock_apis WHERE id = $1 AND project_id = $2 FOR SHARE",
                    )
                    .bind(aid)
                    .bind(pid)
                    .fetch_optional(&mut **tx)
                    .await?;
                    if exists.is_none() {
                        return Err(ServerError::not_found(
                            "绑定的接口 api_id 不存在或不属于当前项目",
                            "Referenced `api_id` does not exist in this project",
                        ));
                    }
                    Some(aid)
                }
            };
            let has_value = input
                .as_object()
                .is_some_and(|obj| obj.contains_key("value"));
            let input_value = match input.get("value") {
                None | Some(Value::Null) => None,
                Some(Value::String(raw)) => Some(raw.clone()),
                Some(_) => {
                    return Err(ServerError::validation_failed(
                        "变量值 value 必须为字符串或 null",
                        "Bank variable `value` must be a string or null",
                    ));
                }
            };
            let input_description = match input.get("description") {
                None => None,
                Some(Value::Null) => Some(String::new()),
                Some(Value::String(raw)) => {
                    let trimmed = raw.trim().to_string();
                    validate_max_chars(&trimmed, 500, "变量描述", "description")?;
                    Some(trimmed)
                }
                Some(_) => {
                    return Err(ServerError::validation_failed(
                        "变量描述 description 必须为字符串",
                        "Bank variable `description` must be a string",
                    ));
                }
            };
            let existing: Option<Value> = sqlx::query_scalar(
                "SELECT row_to_json(v) FROM simmock_bank_variables v
                 WHERE v.project_id = $1 AND v.name = $2 AND v.scope = $3
                   AND v.api_id IS NOT DISTINCT FROM $4
                 FOR UPDATE",
            )
            .bind(pid)
            .bind(&name)
            .bind(&scope)
            .bind(api_id)
            .fetch_optional(&mut **tx)
            .await?;
            if let Some(row) = existing {
                if snap_bool(&row, "is_secret", false) {
                    return Err(ServerError::conflict(
                        "目标变量为 Secret 类型，AI 禁止覆盖",
                        "Target bank variable is secret and cannot be overwritten by AI",
                    ));
                }
                let var_id = snap_uuid(&row, "id")?;
                let key = snap_str(&row, "key", "").to_string();
                let source = snap_str(&row, "source", "manual").to_string();
                let next_value = if has_value {
                    input_value.clone()
                } else {
                    row.get("value")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                };
                let next_description = input_description.unwrap_or_else(|| {
                    snap_str(&row, "description", "").to_string()
                });
                let updated_at: DateTime<Utc> = sqlx::query_scalar(
                    r#"
                    UPDATE simmock_bank_variables
                    SET key = $2, name = $3, scope = $4, api_id = $5,
                        value = $6, secrets_ciphertext = NULL, is_secret = FALSE,
                        source = $7, description = $8, updated_at = NOW()
                    WHERE id = $1 AND project_id = $9
                    RETURNING updated_at
                    "#,
                )
                .bind(var_id)
                .bind(&key)
                .bind(&name)
                .bind(&scope)
                .bind(api_id)
                .bind(&next_value)
                .bind(&source)
                .bind(&next_description)
                .bind(pid)
                .fetch_one(&mut **tx)
                .await?;
                let mut before = row;
                if let Some(obj) = before.as_object_mut() {
                    obj.insert("kind".to_string(), json!("upsert_project_variable"));
                    obj.insert("existed".to_string(), json!(true));
                }
                let after = json!({
                    "kind": "upsert_project_variable",
                    "variable_id": var_id,
                    "project_id": pid,
                    "existed": true,
                    "inserted": false,
                    "updated_at": updated_at.to_rfc3339()
                });
                return Ok((
                    "bank_variable".to_string(),
                    Some(var_id),
                    json!({
                        "variable_id": var_id,
                        "id": var_id,
                        "project_id": pid,
                        "key": key,
                        "name": name,
                        "scope": scope,
                        "api_id": api_id,
                        "is_secret": false,
                        "value": next_value,
                        "created": false,
                        "updated": true
                    }),
                    before,
                    after,
                ));
            }
            let key = match input
                .get("key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => validate_bank_key(raw, "变量 key", "Bank variable `key`")?,
                None => derive_variable_key(&name),
            };
            let var_id = Uuid::new_v4();
            let description = input_description.unwrap_or_default();
            let insert_res: Result<(DateTime<Utc>,), sqlx::Error> = sqlx::query_as(
                r#"
                INSERT INTO simmock_bank_variables (
                    id, project_id, key, name, scope, api_id,
                    value, secrets_ciphertext, is_secret, source, description
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, NULL, FALSE, 'ai', $8)
                RETURNING updated_at
                "#,
            )
            .bind(var_id)
            .bind(pid)
            .bind(&key)
            .bind(&name)
            .bind(&scope)
            .bind(api_id)
            .bind(&input_value)
            .bind(&description)
            .fetch_one(&mut **tx)
            .await;
            let (updated_at,) = match insert_res {
                Ok(row) => row,
                Err(err) => {
                    return Err(if unique_violation_constraint(&err).is_some() {
                        ServerError::conflict(
                            "同作用域下已存在相同名称的数据银行变量",
                            "Bank variable with the same name already exists in this scope",
                        )
                    } else if is_foreign_key_violation(&err) {
                        ServerError::not_found(
                            "关联的项目或接口不存在",
                            "Referenced project or API not found",
                        )
                    } else {
                        ServerError::from(err)
                    });
                }
            };
            Ok((
                "bank_variable".to_string(),
                Some(var_id),
                json!({
                    "variable_id": var_id,
                    "id": var_id,
                    "project_id": pid,
                    "key": key,
                    "name": name,
                    "scope": scope,
                    "api_id": api_id,
                    "is_secret": false,
                    "value": input_value,
                    "created": true,
                    "updated": false
                }),
                json!({
                    "kind": "upsert_project_variable",
                    "existed": false,
                    "project_id": pid
                }),
                json!({
                    "kind": "upsert_project_variable",
                    "variable_id": var_id,
                    "project_id": pid,
                    "existed": true,
                    "inserted": true,
                    "updated_at": updated_at.to_rfc3339()
                }),
            ))
        }
        "delete_project_variable" => {
            let pid = require_effective_project_id(project_id, input)?;
            let var_id = parse_req_uuid(
                input,
                "variable_id",
                "variable_id 格式无效",
                "Invalid `variable_id`",
            )?;
            let row_json: Option<Value> = sqlx::query_scalar(
                "SELECT row_to_json(v) FROM simmock_bank_variables v
                 WHERE v.id = $1 AND v.project_id = $2 FOR UPDATE",
            )
            .bind(var_id)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await?;
            let Some(row_json) = row_json else {
                return Err(ServerError::not_found(
                    "待删除数据银行变量不存在",
                    "Bank variable to delete not found",
                ));
            };
            let key = snap_str(&row_json, "key", "").to_string();
            let name = snap_str(&row_json, "name", "").to_string();
            sqlx::query("DELETE FROM simmock_bank_variables WHERE id = $1 AND project_id = $2")
                .bind(var_id)
                .bind(pid)
                .execute(&mut **tx)
                .await?;
            Ok((
                "bank_variable".to_string(),
                Some(var_id),
                json!({
                    "deleted_variable_id": var_id,
                    "variable_id": var_id,
                    "project_id": pid,
                    "key": key,
                    "name": name
                }),
                json!({
                    "kind": "delete_project_variable",
                    "variable_id": var_id,
                    "project_id": pid,
                    "row": row_json
                }),
                json!({
                    "kind": "delete_project_variable",
                    "deleted_variable_id": var_id,
                    "project_id": pid
                }),
            ))
        }
        "register_asset_url" => {
            let pid = require_effective_project_id(project_id, input)?;
            if input
                .get("content_text")
                .is_some_and(|value| !value.is_null())
                || input
                    .get("content_b64")
                    .is_some_and(|value| !value.is_null())
            {
                return Err(ServerError::validation_failed(
                    "url 类型资源不允许提交 content_text 或 content_b64",
                    "URL assets must not specify `content_text` or `content_b64`",
                ));
            }
            let raw_url = input
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ServerError::validation_failed(
                        "url 必须为字符串且不能为空",
                        "`url` must be a non-empty string",
                    )
                })?;
            let url = validate_asset_url_field(raw_url)?;
            let parsed = url::Url::parse(&url).map_err(|_| {
                ServerError::validation_failed(
                    "资源 url 格式无效",
                    "Invalid asset `url` format",
                )
            })?;
            let raw_name = input
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let raw_key = input
                .get("asset_key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let derived_filename = derive_asset_filename_from_url(
                &parsed,
                raw_name
                    .as_deref()
                    .or(raw_key.as_deref())
                    .unwrap_or(""),
            );
            let filename = match input
                .get("filename")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => validate_asset_filename_field(raw)?,
                None => validate_asset_filename_field(&derived_filename)?,
            };
            let asset_key = match raw_key {
                Some(raw) => validate_asset_key_field(&raw)?,
                None => validate_asset_key_field(&derive_asset_key_from_text(
                    raw_name
                        .as_deref()
                        .or(Some(filename.as_str()))
                        .unwrap_or(""),
                ))?,
            };
            let name = match raw_name {
                Some(raw) => {
                    validate_max_chars(&raw, 120, "资源名称", "name")?;
                    raw
                }
                None => {
                    let derived: String = asset_key.chars().take(120).collect();
                    if derived.is_empty() {
                        return Err(ServerError::validation_failed(
                            "资源名称不能为空",
                            "Asset name must not be empty",
                        ));
                    }
                    derived
                }
            };
            let relative_path = match input.get("relative_path").and_then(Value::as_str) {
                Some(raw) => validate_asset_relative_path_field(raw)?,
                None => String::new(),
            };
            let delivery = match input.get("delivery").and_then(Value::as_str) {
                Some(raw) => validate_asset_delivery_field(raw)?,
                None => "attachment".to_string(),
            };
            let mime_type = input
                .get("mime_type")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("text/uri-list")
                .to_string();
            validate_max_chars(&mime_type, 120, "MIME 类型", "mime_type")?;
            if mime_type.contains('\r') || mime_type.contains('\n') || mime_type.contains('\0') {
                return Err(ServerError::validation_failed(
                    "mime_type 包含非法控制字符",
                    "`mime_type` contains invalid control characters",
                ));
            }
            let metadata_json = input
                .get("metadata_json")
                .filter(|value| !value.is_null())
                .cloned()
                .unwrap_or_else(|| json!({}));
            if !metadata_json.is_object() {
                return Err(ServerError::validation_failed(
                    "metadata_json 必须为 JSON 对象",
                    "`metadata_json` must be a JSON object",
                ));
            }
            let sha256 = sha256_hex(url.as_bytes());
            let size_bytes: i64 = 0;
            let canonical_payload = AssetUrlCanonicalPayload {
                asset_key: &asset_key,
                kind: "url",
                name: &name,
                relative_path: &relative_path,
                mime_type: &mime_type,
                filename: &filename,
                sha256: &sha256,
                size_bytes,
                url: Some(url.as_str()),
                delivery: &delivery,
                metadata_json: &metadata_json,
            };
            let canonical_hash = simmock_protocol::canonical_sha256(&canonical_payload)
                .map_err(|_| ServerError::internal_error())?;
            let created_by = principal.as_user().map(|user| user.user_id);
            let insert_res: Result<(Uuid, DateTime<Utc>), sqlx::Error> = sqlx::query_as(
                r#"
                INSERT INTO simmock_assets (
                    project_id, asset_key, kind, name, relative_path, mime_type,
                    filename, sha256, size_bytes, object_id, url, delivery,
                    metadata_json, canonical_hash, created_by
                )
                VALUES ($1, $2, 'url', $3, $4, $5, $6, $7, $8, NULL, $9, $10, $11, $12, $13)
                RETURNING id, updated_at
                "#,
            )
            .bind(pid)
            .bind(&asset_key)
            .bind(&name)
            .bind(&relative_path)
            .bind(&mime_type)
            .bind(&filename)
            .bind(&sha256)
            .bind(size_bytes)
            .bind(&url)
            .bind(&delivery)
            .bind(&metadata_json)
            .bind(&canonical_hash)
            .bind(created_by)
            .fetch_one(&mut **tx)
            .await;
            let (asset_id, updated_at) = match insert_res {
                Ok(row) => row,
                Err(err) => {
                    return Err(if unique_violation_constraint(&err).is_some() {
                        ServerError::conflict(
                            "同项目下已存在相同 asset_key 或 name 的资源",
                            "An asset with this `asset_key` or `name` already exists in the project",
                        )
                    } else if is_foreign_key_violation(&err) {
                        ServerError::not_found(
                            "目标项目不存在或已被删除",
                            "Target project does not exist or was deleted",
                        )
                    } else {
                        ServerError::from(err)
                    });
                }
            };
            Ok((
                "asset".to_string(),
                Some(asset_id),
                json!({
                    "asset_id": asset_id,
                    "id": asset_id,
                    "project_id": pid,
                    "asset_key": asset_key,
                    "kind": "url",
                    "name": name,
                    "url": url,
                    "filename": filename,
                    "mime_type": mime_type,
                    "delivery": delivery
                }),
                Value::Null,
                json!({
                    "kind": "register_asset_url",
                    "asset_id": asset_id,
                    "project_id": pid,
                    "updated_at": updated_at.to_rfc3339()
                }),
            ))
        }
        "workflow.manual_checkpoint" => {
            let pid = require_effective_project_id(project_id, input)?;
            let title = input
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("人工确认")
                .to_string();
            let instruction = input
                .get("instruction")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| title.clone());
            let action_kind = input
                .get("action_kind")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("other")
                .to_string();
            let resume_goal = input
                .get("resume_goal")
                .filter(|value| !value.is_null())
                .cloned()
                .unwrap_or(Value::Null);
            let skippable = input
                .get("skippable")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            Ok((
                "checkpoint".to_string(),
                None,
                json!({
                    "project_id": pid,
                    "title": title,
                    "instruction": instruction,
                    "action_kind": action_kind,
                    "resume_goal": resume_goal,
                    "skippable": skippable
                }),
                Value::Null,
                json!({
                    "kind": "workflow.manual_checkpoint",
                    "project_id": pid
                }),
            ))
        }
        "delete_example" => {
            let pid = require_effective_project_id(project_id, input)?;
            let ex_id = parse_req_uuid(
                input,
                "example_id",
                "example_id 格式无效",
                "Invalid `example_id`",
            )?;
            let snap_row: Option<Value> = sqlx::query_scalar(
                "SELECT row_to_json(ex)
                 FROM simmock_api_examples ex
                 JOIN simmock_apis a ON a.id = ex.api_id
                 WHERE ex.id = $1 AND a.project_id = $2
                 FOR UPDATE OF ex",
            )
            .bind(ex_id)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await?;
            let Some(row_json) = snap_row else {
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
                json!({
                    "deleted_example_id": ex_id,
                    "api_id": row_json.get("api_id").and_then(Value::as_str),
                    "project_id": pid
                }),
                json!({
                    "kind": "delete_example",
                    "example_id": ex_id,
                    "api_id": row_json.get("api_id").and_then(Value::as_str).unwrap_or(""),
                    "name": row_json.get("name").and_then(Value::as_str).unwrap_or("Restored Stub"),
                    "status_code": row_json.get("status_code").and_then(Value::as_i64).unwrap_or(200),
                    "response_body": row_json.get("response_body").and_then(Value::as_str).unwrap_or("{}"),
                    "is_default": row_json.get("is_default").and_then(Value::as_bool).unwrap_or(false),
                    "row": row_json
                }),
                json!({ "kind": "delete_example", "deleted_example_id": ex_id }),
            ))
        }
        "delete_api" => {
            let pid = require_effective_project_id(project_id, input)?;
            let api_id = parse_req_uuid(
                input,
                "api_id",
                "api_id 格式无效",
                "Invalid `api_id`",
            )?;
            let snap_row: Option<Value> = sqlx::query_scalar(
                "SELECT row_to_json(a) FROM simmock_apis a WHERE a.id = $1 AND a.project_id = $2 FOR UPDATE",
            )
            .bind(api_id)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await?;
            let Some(mut row_json) = snap_row else {
                return Err(ServerError::not_found(
                    "待删除接口不存在",
                    "API to delete not found",
                ));
            };
            let example_rows: Vec<Value> = sqlx::query_scalar(
                "SELECT row_to_json(ex) FROM simmock_api_examples ex
                 WHERE ex.api_id = $1 ORDER BY ex.sort_order ASC, ex.created_at ASC FOR UPDATE OF ex",
            )
            .bind(api_id)
            .fetch_all(&mut **tx)
            .await?;
            if let Value::Object(map) = &mut row_json {
                map.insert("examples".to_string(), Value::Array(example_rows));
            }
            sqlx::query("DELETE FROM simmock_apis WHERE id = $1")
                .bind(api_id)
                .execute(&mut **tx)
                .await?;
            Ok((
                "api".to_string(),
                Some(api_id),
                json!({ "deleted_api_id": api_id, "project_id": pid }),
                json!({
                    "kind": "delete_api",
                    "api_id": api_id,
                    "project_id": pid,
                    "protocol": row_json.get("protocol").and_then(Value::as_str).unwrap_or("http"),
                    "method": row_json.get("method").and_then(Value::as_str).unwrap_or("GET"),
                    "path": row_json.get("path").and_then(Value::as_str).unwrap_or("/"),
                    "name": row_json.get("name").and_then(Value::as_str).unwrap_or("Restored API"),
                    "row": row_json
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

fn snap_uuid(val: &Value, key: &str) -> Result<Uuid, ServerError> {
    val.get(key)
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s.trim()).ok())
        .ok_or_else(ServerError::internal_error)
}

fn snap_opt_uuid(val: &Value, key: &str) -> Option<Uuid> {
    val.get(key)
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s.trim()).ok())
}

fn snap_str<'a>(val: &'a Value, key: &str, default: &'a str) -> &'a str {
    val.get(key).and_then(Value::as_str).unwrap_or(default)
}

fn snap_opt_string(val: &Value, key: &str) -> Option<String> {
    val.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn snap_i32(val: &Value, key: &str, default: i32) -> i32 {
    val.get(key)
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .unwrap_or(default)
}

fn snap_opt_i32(val: &Value, key: &str) -> Option<i32> {
    val.get(key)
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
}

fn snap_bool(val: &Value, key: &str, default: bool) -> bool {
    val.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn snap_datetime(val: &Value, key: &str) -> Option<DateTime<Utc>> {
    val.get(key)
        .and_then(Value::as_str)
        .and_then(|raw| DateTime::parse_from_rfc3339(raw.trim()).ok())
        .map(|dt| dt.with_timezone(&Utc))
}

fn snap_json_or(val: &Value, key: &str, default: Value) -> Value {
    val.get(key).cloned().unwrap_or(default)
}

async fn restore_example_from_json(
    tx: &mut Transaction<'_, Postgres>,
    row: &Value,
) -> Result<(), ServerError> {
    let ex_id = snap_uuid(row, "id")?;
    let api_id = snap_uuid(row, "api_id")?;
    let delay_min = snap_opt_i32(row, "delay_min");
    let delay_max = snap_opt_i32(row, "delay_max");
    let sse_events = row.get("sse_events").cloned().filter(|v| !v.is_null());
    let ws_rules = row.get("ws_rules").cloned().filter(|v| !v.is_null());
    sqlx::query(
        r#"
        INSERT INTO simmock_api_examples (
            id, api_id, name, match_headers, match_query, match_body, match_mode,
            match_path_params, pre_steps, status_code, response_headers, response_body,
            response_format, asset_refs, response_delay, delay_strategy, delay_min,
            delay_max, asset_delivery, is_recorded, is_default, sort_order,
            sse_events, ws_rules, latest_version_no
        )
        VALUES (
            $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15,
            $16, $17, $18, $19, $20, $21, $22, $23, $24, $25
        )
        "#,
    )
    .bind(ex_id)
    .bind(api_id)
    .bind(snap_str(row, "name", "Restored Stub"))
    .bind(snap_json_or(row, "match_headers", json!({})))
    .bind(snap_json_or(row, "match_query", json!({})))
    .bind(snap_json_or(row, "match_body", json!({})))
    .bind(snap_str(row, "match_mode", "all"))
    .bind(snap_json_or(row, "match_path_params", json!({})))
    .bind(snap_json_or(row, "pre_steps", json!([])))
    .bind(snap_i32(row, "status_code", 200))
    .bind(snap_json_or(row, "response_headers", json!({})))
    .bind(snap_str(row, "response_body", "{}"))
    .bind(snap_str(row, "response_format", "json"))
    .bind(snap_json_or(row, "asset_refs", json!([])))
    .bind(snap_i32(row, "response_delay", 0))
    .bind(snap_str(row, "delay_strategy", "none"))
    .bind(delay_min)
    .bind(delay_max)
    .bind(snap_opt_string(row, "asset_delivery"))
    .bind(snap_bool(row, "is_recorded", false))
    .bind(snap_bool(row, "is_default", false))
    .bind(snap_i32(row, "sort_order", 0))
    .bind(sse_events)
    .bind(ws_rules)
    .bind(snap_i32(row, "latest_version_no", 0))
    .execute(&mut **tx)
    .await
    .map_err(|err| {
        if unique_violation_constraint(&err).is_some() {
            ServerError::conflict(
                "目标接口下已存在同名、同 ID 或默认示例，无法撤回删除",
                "Conflicting example (duplicate id, name, or default flag) already exists; cannot undo deletion",
            )
        } else {
            ServerError::from(err)
        }
    })?;
    Ok(())
}

/// Restores `snapshot_before` cleanly during LIFO Effect Undo inside an open transaction.
pub async fn undo_workflow_effect_tx(
    tx: &mut Transaction<'_, Postgres>,
    principal: &AuthPrincipal,
    snapshot_before: &Value,
    snapshot_after: &Value,
    ai_step_id: Uuid,
    request_id: &str,
    client_ip: Option<&str>,
) -> Result<(), ServerError> {
    let kind = snapshot_after
        .get("kind")
        .or_else(|| snapshot_before.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or("");

    match kind {
        "create_project" => {
            let project_id = snap_uuid(snapshot_after, "project_id")?;
            let expected_ts = snap_str(snapshot_after, "updated_at", "");
            let cur_ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT updated_at FROM simmock_projects WHERE id = $1 FOR UPDATE",
            )
            .bind(project_id)
            .fetch_optional(&mut **tx)
            .await?;
            let Some(ts) = cur_ts else {
                return Err(ServerError::conflict(
                    "目标项目已不存在，无法撤回创建",
                    "Target project no longer exists; cannot undo creation",
                ));
            };
            if !expected_ts.is_empty() && ts.to_rfc3339() != expected_ts {
                return Err(ServerError::conflict(
                    "目标项目在创建后已被外部修改，禁止覆盖撤回",
                    "Target project was modified after creation; cannot undo",
                ));
            }
            sqlx::query("DELETE FROM simmock_projects WHERE id = $1")
                .bind(project_id)
                .execute(&mut **tx)
                .await?;
        }
        "update_project" => {
            let project_id = snap_opt_uuid(snapshot_before, "id")
                .or_else(|| snap_opt_uuid(snapshot_after, "project_id"))
                .ok_or_else(ServerError::internal_error)?;
            let expected_ts = snap_str(snapshot_after, "updated_at", "");
            let cur_ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT updated_at FROM simmock_projects WHERE id = $1 FOR UPDATE",
            )
            .bind(project_id)
            .fetch_optional(&mut **tx)
            .await?;
            let Some(ts) = cur_ts else {
                return Err(ServerError::conflict(
                    "目标项目已不存在，无法撤回修改",
                    "Target project no longer exists; cannot undo update",
                ));
            };
            if !expected_ts.is_empty() && ts.to_rfc3339() != expected_ts {
                return Err(ServerError::conflict(
                    "目标项目已被后续操作修改，无法撤回旧副作用",
                    "Target project was modified after this effect; cannot undo",
                ));
            }
            let owner_id = snap_uuid(snapshot_before, "owner_id")?;
            let restored_updated_at =
                snap_datetime(snapshot_before, "updated_at").unwrap_or_else(Utc::now);
            sqlx::query(
                r#"
                UPDATE simmock_projects
                SET name = $2, description = $3, faker_locale = $4, base_path = $5,
                    default_port = $6, global_headers = $7, cors_origins = $8,
                    upstream_proxy = $9, default_datasource_id = $10, owner_id = $11,
                    is_public = $12, is_disabled = $13, record_misses = $14,
                    log_retention_days = $15, updated_at = $16
                WHERE id = $1
                "#,
            )
            .bind(project_id)
            .bind(snap_str(snapshot_before, "name", ""))
            .bind(snap_str(snapshot_before, "description", ""))
            .bind(snap_str(snapshot_before, "faker_locale", "zh_CN"))
            .bind(snap_str(snapshot_before, "base_path", ""))
            .bind(snap_i32(snapshot_before, "default_port", 8080))
            .bind(snap_json_or(snapshot_before, "global_headers", json!({})))
            .bind(snapshot_before.get("cors_origins").filter(|v| !v.is_null()).cloned())
            .bind(snapshot_before.get("upstream_proxy").filter(|v| !v.is_null()).cloned())
            .bind(snap_opt_uuid(snapshot_before, "default_datasource_id"))
            .bind(owner_id)
            .bind(snap_bool(snapshot_before, "is_public", false))
            .bind(snap_bool(snapshot_before, "is_disabled", false))
            .bind(snap_bool(snapshot_before, "record_misses", false))
            .bind(snap_opt_i32(snapshot_before, "log_retention_days"))
            .bind(restored_updated_at)
            .execute(&mut **tx)
            .await?;
        }
        "delete_project" => {
            let row = snapshot_before.get("row").unwrap_or(snapshot_before);
            let project_id = snap_opt_uuid(row, "id")
                .or_else(|| snap_opt_uuid(snapshot_before, "deleted_project_id"))
                .ok_or_else(ServerError::internal_error)?;
            let owner_id = snap_uuid(row, "owner_id")?;
            sqlx::query(
                r#"
                INSERT INTO simmock_projects (
                    id, code, name, description, faker_locale, base_path, default_port,
                    global_headers, cors_origins, upstream_proxy, default_datasource_id,
                    owner_id, is_public, is_disabled, record_misses, log_retention_days
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
                "#,
            )
            .bind(project_id)
            .bind(snap_str(row, "code", "restored-project"))
            .bind(snap_str(row, "name", "Restored Project"))
            .bind(snap_str(row, "description", ""))
            .bind(snap_str(row, "faker_locale", "zh_CN"))
            .bind(snap_str(row, "base_path", ""))
            .bind(snap_i32(row, "default_port", 8080))
            .bind(snap_json_or(row, "global_headers", json!({})))
            .bind(row.get("cors_origins").filter(|v| !v.is_null()).cloned())
            .bind(row.get("upstream_proxy").filter(|v| !v.is_null()).cloned())
            .bind(snap_opt_uuid(row, "default_datasource_id"))
            .bind(owner_id)
            .bind(snap_bool(row, "is_public", false))
            .bind(snap_bool(row, "is_disabled", false))
            .bind(snap_bool(row, "record_misses", false))
            .bind(snap_opt_i32(row, "log_retention_days"))
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                if unique_violation_constraint(&err).is_some() {
                    ServerError::conflict(
                        "项目编码或 ID 已被占用，无法撤回删除",
                        "Project code or ID is already in use; cannot undo deletion",
                    )
                } else {
                    ServerError::from(err)
                }
            })?;
            if let Some(members) = snapshot_before.get("members").and_then(Value::as_array) {
                for member in members {
                    let user_id = snap_uuid(member, "user_id")?;
                    let role = snap_str(member, "role", "member");
                    sqlx::query(
                        "INSERT INTO simmock_project_members (project_id, user_id, role)
                         VALUES ($1, $2, $3)
                         ON CONFLICT (project_id, user_id) DO UPDATE SET role = EXCLUDED.role",
                    )
                    .bind(project_id)
                    .bind(user_id)
                    .bind(role)
                    .execute(&mut **tx)
                    .await?;
                }
            }
        }
        "create_directory" => {
            let dir_id = Uuid::parse_str(snapshot_after["directory_id"].as_str().unwrap_or(""))
                .map_err(|_| ServerError::internal_error())?;
            let expected_ts = snapshot_after
                .get("updated_at")
                .and_then(Value::as_str)
                .unwrap_or("");
            let cur_ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT updated_at FROM simmock_directories WHERE id = $1 FOR UPDATE",
            )
            .bind(dir_id)
            .fetch_optional(&mut **tx)
            .await?;
            let Some(ts) = cur_ts else {
                return Err(ServerError::conflict(
                    "目标目录已不存在，无法撤回创建",
                    "Target directory no longer exists; cannot undo creation",
                ));
            };
            if !expected_ts.is_empty() && ts.to_rfc3339() != expected_ts {
                return Err(ServerError::conflict(
                    "目标目录在创建后已被外部修改，禁止覆盖撤回",
                    "Target directory was modified after creation; cannot undo",
                ));
            }
            sqlx::query("DELETE FROM simmock_directories WHERE id = $1")
                .bind(dir_id)
                .execute(&mut **tx)
                .await?;
        }
        "update_directory" => {
            let dir_id = snap_opt_uuid(snapshot_before, "id")
                .or_else(|| snap_opt_uuid(snapshot_after, "directory_id"))
                .ok_or_else(ServerError::internal_error)?;
            let expected_ts = snap_str(snapshot_after, "updated_at", "");
            let cur_ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT updated_at FROM simmock_directories WHERE id = $1 FOR UPDATE",
            )
            .bind(dir_id)
            .fetch_optional(&mut **tx)
            .await?;
            let Some(ts) = cur_ts else {
                return Err(ServerError::conflict(
                    "目标目录已不存在，无法撤回修改",
                    "Target directory no longer exists; cannot undo update",
                ));
            };
            if !expected_ts.is_empty() && ts.to_rfc3339() != expected_ts {
                return Err(ServerError::conflict(
                    "目标目录已被后续操作修改，无法撤回旧副作用",
                    "Target directory was modified after this effect; cannot undo",
                ));
            }
            let restored_updated_at =
                snap_datetime(snapshot_before, "updated_at").unwrap_or_else(Utc::now);
            sqlx::query(
                r#"
                UPDATE simmock_directories
                SET parent_id = $2, path = $3, name = $4, sort_order = $5,
                    canonical_hash = $6, updated_at = $7
                WHERE id = $1
                "#,
            )
            .bind(dir_id)
            .bind(snap_opt_uuid(snapshot_before, "parent_id"))
            .bind(snap_str(snapshot_before, "path", "/"))
            .bind(snap_str(snapshot_before, "name", "Restored Directory"))
            .bind(snap_i32(snapshot_before, "sort_order", 0))
            .bind(snap_str(snapshot_before, "canonical_hash", ""))
            .bind(restored_updated_at)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                if unique_violation_constraint(&err).is_some() {
                    ServerError::conflict(
                        "同项目下已存在相同路径的目录，无法撤回修改",
                        "A directory with this path already exists; cannot undo update",
                    )
                } else {
                    ServerError::from(err)
                }
            })?;
        }
        "delete_directory" => {
            let row = snapshot_before.get("row").unwrap_or(snapshot_before);
            let dir_id = snap_opt_uuid(row, "id")
                .or_else(|| snap_opt_uuid(snapshot_before, "deleted_directory_id"))
                .ok_or_else(ServerError::internal_error)?;
            let project_id = snap_uuid(row, "project_id")?;
            sqlx::query(
                r#"
                INSERT INTO simmock_directories (
                    id, project_id, parent_id, path, name, sort_order, canonical_hash
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7)
                "#,
            )
            .bind(dir_id)
            .bind(project_id)
            .bind(snap_opt_uuid(row, "parent_id"))
            .bind(snap_str(row, "path", "/"))
            .bind(snap_str(row, "name", "Restored Directory"))
            .bind(snap_i32(row, "sort_order", 0))
            .bind(snap_str(row, "canonical_hash", ""))
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                if unique_violation_constraint(&err).is_some() {
                    ServerError::conflict(
                        "同项目下已存在相同路径或 ID 的目录，无法撤回删除",
                        "A directory with this path or ID already exists; cannot undo deletion",
                    )
                } else {
                    ServerError::from(err)
                }
            })?;
        }
        "update_api" => {
            let api_id = snap_opt_uuid(snapshot_before, "id")
                .or_else(|| snap_opt_uuid(snapshot_after, "api_id"))
                .ok_or_else(ServerError::internal_error)?;
            let expected_ts = snap_str(snapshot_after, "updated_at", "");
            let cur_ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT updated_at FROM simmock_apis WHERE id = $1 FOR UPDATE",
            )
            .bind(api_id)
            .fetch_optional(&mut **tx)
            .await?;
            let Some(ts) = cur_ts else {
                return Err(ServerError::conflict(
                    "目标接口已不存在，无法撤回修改",
                    "Target API no longer exists; cannot undo update",
                ));
            };
            if !expected_ts.is_empty() && ts.to_rfc3339() != expected_ts {
                return Err(ServerError::conflict(
                    "目标接口已被后续操作修改，无法撤回旧副作用",
                    "Target API was modified after this effect; cannot undo",
                ));
            }
            let grpc_spec = snapshot_before
                .get("grpc_spec")
                .cloned()
                .filter(|v| !v.is_null());
            let restored_updated_at =
                snap_datetime(snapshot_before, "updated_at").unwrap_or_else(Utc::now);
            sqlx::query(
                r#"
                UPDATE simmock_apis
                SET directory_id = $2, protocol = $3, method = $4, path = $5,
                    match_type = $6, priority = $7, sort_order = $8, name = $9,
                    description = $10, pre_steps = $11, post_steps = $12,
                    grpc_spec = $13, assertions = $14, canonical_hash = $15,
                    updated_at = $16
                WHERE id = $1
                "#,
            )
            .bind(api_id)
            .bind(snap_opt_uuid(snapshot_before, "directory_id"))
            .bind(snap_str(snapshot_before, "protocol", "http"))
            .bind(snap_str(snapshot_before, "method", "GET"))
            .bind(snap_str(snapshot_before, "path", "/"))
            .bind(snap_str(snapshot_before, "match_type", "exact"))
            .bind(snap_i32(snapshot_before, "priority", 0))
            .bind(snap_i32(snapshot_before, "sort_order", 0))
            .bind(snap_str(snapshot_before, "name", "Restored API"))
            .bind(snap_str(snapshot_before, "description", ""))
            .bind(snap_json_or(snapshot_before, "pre_steps", json!([])))
            .bind(snap_json_or(snapshot_before, "post_steps", json!([])))
            .bind(grpc_spec)
            .bind(snap_json_or(snapshot_before, "assertions", json!([])))
            .bind(snap_str(snapshot_before, "canonical_hash", ""))
            .bind(restored_updated_at)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                if unique_violation_constraint(&err).is_some() {
                    ServerError::conflict(
                        "同项目下已存在相同协议、方法与路径的接口，无法撤回修改",
                        "An API with this protocol, method, and path already exists; cannot undo update",
                    )
                } else {
                    ServerError::from(err)
                }
            })?;
        }
        "create_api" => {
            let api_id = Uuid::parse_str(snapshot_after["api_id"].as_str().unwrap_or(""))
                .map_err(|_| ServerError::internal_error())?;
            let expected_ts = snapshot_after
                .get("updated_at")
                .and_then(Value::as_str)
                .unwrap_or("");
            let cur_ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT updated_at FROM simmock_apis WHERE id = $1 FOR UPDATE",
            )
            .bind(api_id)
            .fetch_optional(&mut **tx)
            .await?;
            let Some(ts) = cur_ts else {
                return Err(ServerError::conflict(
                    "目标接口已不存在，无法撤回创建",
                    "Target API no longer exists; cannot undo creation",
                ));
            };
            if !expected_ts.is_empty() && ts.to_rfc3339() != expected_ts {
                return Err(ServerError::conflict(
                    "目标接口在创建后已被外部修改，禁止覆盖撤回",
                    "Target API was modified after creation; cannot undo",
                ));
            }
            sqlx::query("DELETE FROM simmock_apis WHERE id = $1")
                .bind(api_id)
                .execute(&mut **tx)
                .await?;
        }
        "create_example" => {
            let ex_id = Uuid::parse_str(snapshot_after["example_id"].as_str().unwrap_or(""))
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
                    "目标示例已不存在，无法撤回创建",
                    "Target example no longer exists; cannot undo creation",
                ));
            };
            if !expected_ts.is_empty() && ts.to_rfc3339() != expected_ts {
                return Err(ServerError::conflict(
                    "目标示例在创建后已被外部修改，禁止覆盖撤回",
                    "Target example was modified after creation; cannot undo",
                ));
            }
            sqlx::query("DELETE FROM simmock_api_examples WHERE id = $1")
                .bind(ex_id)
                .execute(&mut **tx)
                .await?;
        }
        "create_bank_operation" => {
            let op_id = Uuid::parse_str(snapshot_after["operation_id"].as_str().unwrap_or(""))
                .map_err(|_| ServerError::internal_error())?;
            let expected_ts = snapshot_after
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
                    "目标操作已不存在，无法撤回创建",
                    "Target bank operation no longer exists; cannot undo creation",
                ));
            };
            if !expected_ts.is_empty() && ts.to_rfc3339() != expected_ts {
                return Err(ServerError::conflict(
                    "目标操作在创建后已被外部修改，禁止覆盖撤回",
                    "Target bank operation was modified after creation; cannot undo",
                ));
            }
            sqlx::query("DELETE FROM simmock_bank_operations WHERE id = $1")
                .bind(op_id)
                .execute(&mut **tx)
                .await?;
        }
        "update_example" => {
            let ex_id = snap_opt_uuid(snapshot_before, "id")
                .or_else(|| snap_opt_uuid(snapshot_before, "example_id"))
                .or_else(|| snap_opt_uuid(snapshot_after, "example_id"))
                .ok_or_else(ServerError::internal_error)?;
            let expected_ts = snap_str(snapshot_after, "updated_at", "");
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
            if !expected_ts.is_empty() && ts.to_rfc3339() != expected_ts {
                return Err(ServerError::conflict(
                    "目标示例已被后续操作修改，无法撤回旧副作用",
                    "Target example was modified after this effect; cannot undo",
                ));
            }
            let prev_status = snap_i32(snapshot_before, "status_code", 200);
            let delay_min = snap_opt_i32(snapshot_before, "delay_min");
            let delay_max = snap_opt_i32(snapshot_before, "delay_max");
            let sse_events = snapshot_before
                .get("sse_events")
                .cloned()
                .filter(|v| !v.is_null());
            let ws_rules = snapshot_before
                .get("ws_rules")
                .cloned()
                .filter(|v| !v.is_null());
            let restored_updated_at =
                snap_datetime(snapshot_before, "updated_at").unwrap_or_else(Utc::now);
            sqlx::query(
                r#"
                UPDATE simmock_api_examples
                SET name = $2, match_headers = $3, match_query = $4, match_body = $5,
                    match_mode = $6, match_path_params = $7, pre_steps = $8,
                    status_code = $9, response_headers = $10, response_body = $11,
                    response_format = $12, asset_refs = $13, response_delay = $14,
                    delay_strategy = $15, delay_min = $16, delay_max = $17,
                    asset_delivery = $18, is_recorded = $19, is_default = $20,
                    sort_order = $21, sse_events = $22, ws_rules = $23,
                    latest_version_no = latest_version_no + 1, updated_at = $24
                WHERE id = $1
                "#,
            )
            .bind(ex_id)
            .bind(snap_str(snapshot_before, "name", "Restored Stub"))
            .bind(snap_json_or(snapshot_before, "match_headers", json!({})))
            .bind(snap_json_or(snapshot_before, "match_query", json!({})))
            .bind(snap_json_or(snapshot_before, "match_body", json!({})))
            .bind(snap_str(snapshot_before, "match_mode", "all"))
            .bind(snap_json_or(snapshot_before, "match_path_params", json!({})))
            .bind(snap_json_or(snapshot_before, "pre_steps", json!([])))
            .bind(prev_status)
            .bind(snap_json_or(snapshot_before, "response_headers", json!({})))
            .bind(snap_str(snapshot_before, "response_body", "{}"))
            .bind(snap_str(snapshot_before, "response_format", "json"))
            .bind(snap_json_or(snapshot_before, "asset_refs", json!([])))
            .bind(snap_i32(snapshot_before, "response_delay", 0))
            .bind(snap_str(snapshot_before, "delay_strategy", "none"))
            .bind(delay_min)
            .bind(delay_max)
            .bind(snap_opt_string(snapshot_before, "asset_delivery"))
            .bind(snap_bool(snapshot_before, "is_recorded", false))
            .bind(snap_bool(snapshot_before, "is_default", false))
            .bind(snap_i32(snapshot_before, "sort_order", 0))
            .bind(sse_events)
            .bind(ws_rules)
            .bind(restored_updated_at)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                if unique_violation_constraint(&err).is_some() {
                    ServerError::conflict(
                        "目标接口下已存在同名或默认示例，无法撤回修改",
                        "A conflicting example already exists; cannot undo update",
                    )
                } else {
                    ServerError::from(err)
                }
            })?;
        }
        "delete_example" => {
            let row = snapshot_before.get("row").unwrap_or(snapshot_before);
            let ex_id = Uuid::parse_str(
                row.get("id")
                    .or_else(|| snapshot_before.get("example_id"))
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            )
            .map_err(|_| ServerError::internal_error())?;
            let api_id = Uuid::parse_str(
                row.get("api_id")
                    .or_else(|| snapshot_before.get("api_id"))
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            )
            .map_err(|_| ServerError::internal_error())?;
            let name = row
                .get("name")
                .or_else(|| snapshot_before.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("Restored Stub");
            let match_headers = row.get("match_headers").cloned().unwrap_or_else(|| json!({}));
            let match_query = row.get("match_query").cloned().unwrap_or_else(|| json!({}));
            let match_body = row.get("match_body").cloned().unwrap_or_else(|| json!({}));
            let match_mode = row.get("match_mode").and_then(Value::as_str).unwrap_or("all");
            let match_path_params = row.get("match_path_params").cloned().unwrap_or_else(|| json!({}));
            let pre_steps = row.get("pre_steps").cloned().unwrap_or_else(|| json!([]));
            let status_code = i32::try_from(
                row.get("status_code")
                    .or_else(|| snapshot_before.get("status_code"))
                    .and_then(Value::as_i64)
                    .unwrap_or(200),
            )
            .unwrap_or(200);
            let response_headers = row.get("response_headers").cloned().unwrap_or_else(|| json!({}));
            let response_body = row
                .get("response_body")
                .or_else(|| snapshot_before.get("response_body"))
                .and_then(Value::as_str)
                .unwrap_or("{}");
            let response_format = row
                .get("response_format")
                .and_then(Value::as_str)
                .unwrap_or("json");
            let asset_refs = row.get("asset_refs").cloned().unwrap_or_else(|| json!([]));
            let response_delay = row
                .get("response_delay")
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok())
                .unwrap_or(0);
            let delay_strategy = row
                .get("delay_strategy")
                .and_then(Value::as_str)
                .unwrap_or("none");
            let delay_min = row
                .get("delay_min")
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok());
            let delay_max = row
                .get("delay_max")
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok());
            let asset_delivery = row.get("asset_delivery").and_then(Value::as_str);
            let is_recorded = row.get("is_recorded").and_then(Value::as_bool).unwrap_or(false);
            let is_default = row
                .get("is_default")
                .or_else(|| snapshot_before.get("is_default"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let sort_order = row
                .get("sort_order")
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok())
                .unwrap_or(0);
            let sse_events = row.get("sse_events").cloned().filter(|v| !v.is_null());
            let ws_rules = row.get("ws_rules").cloned().filter(|v| !v.is_null());
            let latest_version_no = row
                .get("latest_version_no")
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok())
                .unwrap_or(0);

            sqlx::query(
                r#"
                INSERT INTO simmock_api_examples (
                    id, api_id, name, match_headers, match_query, match_body, match_mode,
                    match_path_params, pre_steps, status_code, response_headers, response_body,
                    response_format, asset_refs, response_delay, delay_strategy, delay_min,
                    delay_max, asset_delivery, is_recorded, is_default, sort_order,
                    sse_events, ws_rules, latest_version_no
                )
                VALUES (
                    $1, $2, $3, $4, $5, $6, $7,
                    $8, $9, $10, $11, $12,
                    $13, $14, $15, $16, $17,
                    $18, $19, $20, $21, $22,
                    $23, $24, $25
                )
                "#,
            )
            .bind(ex_id)
            .bind(api_id)
            .bind(name)
            .bind(&match_headers)
            .bind(&match_query)
            .bind(&match_body)
            .bind(match_mode)
            .bind(&match_path_params)
            .bind(&pre_steps)
            .bind(status_code)
            .bind(&response_headers)
            .bind(response_body)
            .bind(response_format)
            .bind(&asset_refs)
            .bind(response_delay)
            .bind(delay_strategy)
            .bind(delay_min)
            .bind(delay_max)
            .bind(asset_delivery)
            .bind(is_recorded)
            .bind(is_default)
            .bind(sort_order)
            .bind(&sse_events)
            .bind(&ws_rules)
            .bind(latest_version_no)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                if unique_violation_constraint(&err).is_some() {
                    ServerError::conflict(
                        "目标接口下已存在同名、同 ID 或默认示例，无法撤回删除",
                        "Conflicting example (duplicate id, name, or default flag) already exists; cannot undo deletion",
                    )
                } else {
                    ServerError::from(err)
                }
            })?;
        }
        "delete_api" => {
            let row = snapshot_before.get("row").unwrap_or(snapshot_before);
            let api_id = Uuid::parse_str(
                row.get("id")
                    .or_else(|| snapshot_before.get("api_id"))
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            )
            .map_err(|_| ServerError::internal_error())?;
            let project_id = Uuid::parse_str(
                row.get("project_id")
                    .or_else(|| snapshot_before.get("project_id"))
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            )
            .map_err(|_| ServerError::internal_error())?;
            let directory_id = row
                .get("directory_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok());
            let protocol = row
                .get("protocol")
                .or_else(|| snapshot_before.get("protocol"))
                .and_then(Value::as_str)
                .unwrap_or("http");
            let method = row
                .get("method")
                .or_else(|| snapshot_before.get("method"))
                .and_then(Value::as_str)
                .unwrap_or("GET");
            let path = row
                .get("path")
                .or_else(|| snapshot_before.get("path"))
                .and_then(Value::as_str)
                .unwrap_or("/");
            let match_type = row
                .get("match_type")
                .and_then(Value::as_str)
                .unwrap_or("exact");
            let priority = row
                .get("priority")
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok())
                .unwrap_or(0);
            let sort_order = row
                .get("sort_order")
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok())
                .unwrap_or(0);
            let name = row
                .get("name")
                .or_else(|| snapshot_before.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("Restored API");
            let description = row
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            let pre_steps = row.get("pre_steps").cloned().unwrap_or_else(|| json!([]));
            let post_steps = row.get("post_steps").cloned().unwrap_or_else(|| json!([]));
            let grpc_spec = row.get("grpc_spec").cloned().filter(|v| !v.is_null());
            let assertions = row.get("assertions").cloned().unwrap_or_else(|| json!([]));
            let canonical_hash = row
                .get("canonical_hash")
                .and_then(Value::as_str)
                .unwrap_or("");

            sqlx::query(
                r#"
                INSERT INTO simmock_apis (
                    id, project_id, directory_id, protocol, method, path, match_type,
                    priority, sort_order, name, description, pre_steps, post_steps,
                    grpc_spec, assertions, canonical_hash
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
                "#,
            )
            .bind(api_id)
            .bind(project_id)
            .bind(directory_id)
            .bind(protocol)
            .bind(method)
            .bind(path)
            .bind(match_type)
            .bind(priority)
            .bind(sort_order)
            .bind(name)
            .bind(description)
            .bind(&pre_steps)
            .bind(&post_steps)
            .bind(&grpc_spec)
            .bind(&assertions)
            .bind(canonical_hash)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                if unique_violation_constraint(&err).is_some() {
                    ServerError::conflict(
                        "目标项目下已存在同路由或同 ID 接口，无法撤回删除",
                        "Conflicting API route or ID already exists; cannot undo deletion",
                    )
                } else {
                    ServerError::from(err)
                }
            })?;
            if let Some(examples) = row.get("examples").and_then(Value::as_array) {
                for ex_row in examples {
                    restore_example_from_json(tx, ex_row).await?;
                }
            }
        }
        "bank_operation_prefill" | "workflow.manual_checkpoint" | "try_send" => {}
        "update_bank_operation" => {
            let op_id = snap_opt_uuid(snapshot_before, "id")
                .or_else(|| snap_opt_uuid(snapshot_before, "operation_id"))
                .or_else(|| snap_opt_uuid(snapshot_after, "operation_id"))
                .ok_or_else(ServerError::internal_error)?;
            let expected_ts = snap_str(snapshot_after, "updated_at", "");
            let cur_ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT updated_at FROM simmock_bank_operations WHERE id = $1 FOR UPDATE",
            )
            .bind(op_id)
            .fetch_optional(&mut **tx)
            .await?;
            let Some(ts) = cur_ts else {
                return Err(ServerError::conflict(
                    "目标数据银行操作已不存在，无法撤回修改",
                    "Target bank operation no longer exists; cannot undo update",
                ));
            };
            if !expected_ts.is_empty() && ts.to_rfc3339() != expected_ts {
                return Err(ServerError::conflict(
                    "目标数据银行操作已被后续操作修改，无法撤回旧副作用",
                    "Target bank operation was modified after this effect; cannot undo",
                ));
            }
            let redis_args = snapshot_before
                .get("redis_args")
                .filter(|value| !value.is_null())
                .cloned();
            let http_config = snapshot_before
                .get("http_config")
                .filter(|value| !value.is_null())
                .cloned();
            let restored_updated_at =
                snap_datetime(snapshot_before, "updated_at").unwrap_or_else(Utc::now);
            sqlx::query(
                r#"
                UPDATE simmock_bank_operations
                SET key = $2, name = $3, op_type = $4, datasource_id = $5,
                    sql_text = $6, redis_command = $7, redis_args = $8,
                    http_config = $9, capture_rules = $10, timeout_ms = $11,
                    max_rows = $12, is_write = $13, description = $14,
                    updated_at = $15
                WHERE id = $1
                "#,
            )
            .bind(op_id)
            .bind(snap_str(snapshot_before, "key", "restored_op"))
            .bind(snap_str(snapshot_before, "name", "Restored Operation"))
            .bind(snap_str(snapshot_before, "op_type", "db_query"))
            .bind(snap_opt_uuid(snapshot_before, "datasource_id"))
            .bind(snapshot_before.get("sql_text").and_then(Value::as_str))
            .bind(snapshot_before.get("redis_command").and_then(Value::as_str))
            .bind(redis_args)
            .bind(http_config)
            .bind(snap_json_or(snapshot_before, "capture_rules", json!([])))
            .bind(snap_i32(snapshot_before, "timeout_ms", 5_000))
            .bind(snap_i32(snapshot_before, "max_rows", 100))
            .bind(snap_bool(snapshot_before, "is_write", false))
            .bind(snap_str(snapshot_before, "description", ""))
            .bind(restored_updated_at)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                if unique_violation_constraint(&err).is_some() {
                    ServerError::conflict(
                        "项目内已存在相同 key 的数据银行操作，无法撤回修改",
                        "A bank operation with this key already exists; cannot undo update",
                    )
                } else if is_foreign_key_violation(&err) {
                    ServerError::conflict(
                        "原数据源已不存在，无法恢复该数据银行操作",
                        "Original datasource no longer exists; cannot restore bank operation",
                    )
                } else {
                    ServerError::from(err)
                }
            })?;
        }
        "delete_bank_operation" => {
            let row = snapshot_before.get("row").unwrap_or(snapshot_before);
            let op_id = snap_uuid(row, "id")?;
            let project_id = snap_uuid(row, "project_id")?;
            let redis_args = row
                .get("redis_args")
                .filter(|value| !value.is_null())
                .cloned();
            let http_config = row
                .get("http_config")
                .filter(|value| !value.is_null())
                .cloned();
            let created_at = snap_datetime(row, "created_at").unwrap_or_else(Utc::now);
            let updated_at = snap_datetime(row, "updated_at").unwrap_or_else(Utc::now);
            sqlx::query(
                r#"
                INSERT INTO simmock_bank_operations (
                    id, project_id, key, name, op_type, datasource_id,
                    sql_text, redis_command, redis_args, http_config,
                    capture_rules, timeout_ms, max_rows, is_write, description,
                    created_at, updated_at
                )
                VALUES (
                    $1, $2, $3, $4, $5, $6,
                    $7, $8, $9, $10,
                    $11, $12, $13, $14, $15,
                    $16, $17
                )
                "#,
            )
            .bind(op_id)
            .bind(project_id)
            .bind(snap_str(row, "key", "restored_op"))
            .bind(snap_str(row, "name", "Restored Operation"))
            .bind(snap_str(row, "op_type", "db_query"))
            .bind(snap_opt_uuid(row, "datasource_id"))
            .bind(row.get("sql_text").and_then(Value::as_str))
            .bind(row.get("redis_command").and_then(Value::as_str))
            .bind(redis_args)
            .bind(http_config)
            .bind(snap_json_or(row, "capture_rules", json!([])))
            .bind(snap_i32(row, "timeout_ms", 5_000))
            .bind(snap_i32(row, "max_rows", 100))
            .bind(snap_bool(row, "is_write", false))
            .bind(snap_str(row, "description", ""))
            .bind(created_at)
            .bind(updated_at)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                if unique_violation_constraint(&err).is_some() {
                    ServerError::conflict(
                        "项目内已存在相同 key 或 ID 的数据银行操作，无法撤回删除",
                        "A conflicting bank operation already exists; cannot undo deletion",
                    )
                } else if is_foreign_key_violation(&err) {
                    ServerError::conflict(
                        "原数据源已不存在，无法恢复已删除的数据银行操作",
                        "Original datasource no longer exists; cannot restore deleted bank operation",
                    )
                } else {
                    ServerError::from(err)
                }
            })?;
        }
        "upsert_project_variable" => {
            let existed = snapshot_before
                .get("existed")
                .and_then(Value::as_bool)
                .unwrap_or_else(|| snapshot_before.get("id").is_some());
            if !existed {
                let var_id = snap_opt_uuid(snapshot_after, "variable_id")
                    .or_else(|| snap_opt_uuid(snapshot_before, "variable_id"))
                    .ok_or_else(ServerError::internal_error)?;
                let expected_ts = snap_str(snapshot_after, "updated_at", "");
                let cur_ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                    "SELECT updated_at FROM simmock_bank_variables WHERE id = $1 FOR UPDATE",
                )
                .bind(var_id)
                .fetch_optional(&mut **tx)
                .await?;
                let Some(ts) = cur_ts else {
                    return Err(ServerError::conflict(
                        "目标变量已不存在，无法撤回创建",
                        "Target bank variable no longer exists; cannot undo creation",
                    ));
                };
                if !expected_ts.is_empty() && ts.to_rfc3339() != expected_ts {
                    return Err(ServerError::conflict(
                        "目标变量在创建后已被外部修改，禁止覆盖撤回",
                        "Target bank variable was modified after creation; cannot undo",
                    ));
                }
                sqlx::query("DELETE FROM simmock_bank_variables WHERE id = $1")
                    .bind(var_id)
                    .execute(&mut **tx)
                    .await?;
            } else {
                let var_id = snap_opt_uuid(snapshot_before, "id")
                    .or_else(|| snap_opt_uuid(snapshot_before, "variable_id"))
                    .ok_or_else(ServerError::internal_error)?;
                let expected_ts = snap_str(snapshot_after, "updated_at", "");
                let cur_ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                    "SELECT updated_at FROM simmock_bank_variables WHERE id = $1 FOR UPDATE",
                )
                .bind(var_id)
                .fetch_optional(&mut **tx)
                .await?;
                let Some(ts) = cur_ts else {
                    return Err(ServerError::conflict(
                        "目标变量已不存在，无法撤回修改",
                        "Target bank variable no longer exists; cannot undo update",
                    ));
                };
                if !expected_ts.is_empty() && ts.to_rfc3339() != expected_ts {
                    return Err(ServerError::conflict(
                        "目标变量已被后续操作修改，无法撤回旧副作用",
                        "Target bank variable was modified after this effect; cannot undo",
                    ));
                }
                let value = snapshot_before
                    .get("value")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let secrets_ciphertext = snapshot_before
                    .get("secrets_ciphertext")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let is_secret = snap_bool(snapshot_before, "is_secret", false);
                let restored_updated_at =
                    snap_datetime(snapshot_before, "updated_at").unwrap_or_else(Utc::now);
                sqlx::query(
                    r#"
                    UPDATE simmock_bank_variables
                    SET key = $2, name = $3, scope = $4, api_id = $5,
                        value = $6, secrets_ciphertext = $7, is_secret = $8,
                        source = $9, description = $10, updated_at = $11
                    WHERE id = $1
                    "#,
                )
                .bind(var_id)
                .bind(snap_str(snapshot_before, "key", "restored_var"))
                .bind(snap_str(snapshot_before, "name", "Restored Variable"))
                .bind(snap_str(snapshot_before, "scope", "global"))
                .bind(snap_opt_uuid(snapshot_before, "api_id"))
                .bind(value)
                .bind(secrets_ciphertext)
                .bind(is_secret)
                .bind(snap_str(snapshot_before, "source", "manual"))
                .bind(snap_str(snapshot_before, "description", ""))
                .bind(restored_updated_at)
                .execute(&mut **tx)
                .await
                .map_err(|err| {
                    if unique_violation_constraint(&err).is_some() {
                        ServerError::conflict(
                            "同作用域下已存在相同名称的数据银行变量，无法撤回修改",
                            "A bank variable with this name already exists; cannot undo update",
                        )
                    } else if is_foreign_key_violation(&err) {
                        ServerError::conflict(
                            "原关联接口已不存在，无法恢复数据银行变量",
                            "Original API no longer exists; cannot restore bank variable",
                        )
                    } else {
                        ServerError::from(err)
                    }
                })?;
            }
        }
        "delete_project_variable" => {
            let row = snapshot_before.get("row").unwrap_or(snapshot_before);
            let var_id = snap_uuid(row, "id")?;
            let project_id = snap_uuid(row, "project_id")?;
            let value = row.get("value").and_then(Value::as_str);
            let secrets_ciphertext = row.get("secrets_ciphertext").and_then(Value::as_str);
            let created_at = snap_datetime(row, "created_at").unwrap_or_else(Utc::now);
            let updated_at = snap_datetime(row, "updated_at").unwrap_or_else(Utc::now);
            sqlx::query(
                r#"
                INSERT INTO simmock_bank_variables (
                    id, project_id, key, name, scope, api_id,
                    value, secrets_ciphertext, is_secret, source, description,
                    created_at, updated_at
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
                "#,
            )
            .bind(var_id)
            .bind(project_id)
            .bind(snap_str(row, "key", "restored_var"))
            .bind(snap_str(row, "name", "Restored Variable"))
            .bind(snap_str(row, "scope", "global"))
            .bind(snap_opt_uuid(row, "api_id"))
            .bind(value)
            .bind(secrets_ciphertext)
            .bind(snap_bool(row, "is_secret", false))
            .bind(snap_str(row, "source", "manual"))
            .bind(snap_str(row, "description", ""))
            .bind(created_at)
            .bind(updated_at)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                if unique_violation_constraint(&err).is_some() {
                    ServerError::conflict(
                        "同作用域下已存在相同名称或 ID 的数据银行变量，无法撤回删除",
                        "A conflicting bank variable already exists; cannot undo deletion",
                    )
                } else if is_foreign_key_violation(&err) {
                    ServerError::conflict(
                        "原关联接口或项目已不存在，无法恢复数据银行变量",
                        "Original API or project no longer exists; cannot restore bank variable",
                    )
                } else {
                    ServerError::from(err)
                }
            })?;
        }
        "register_asset_url" => {
            let asset_id = snap_uuid(snapshot_after, "asset_id")?;
            let expected_ts = snap_str(snapshot_after, "updated_at", "");
            let cur_ts: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT updated_at FROM simmock_assets WHERE id = $1 FOR UPDATE",
            )
            .bind(asset_id)
            .fetch_optional(&mut **tx)
            .await?;
            let Some(ts) = cur_ts else {
                return Err(ServerError::conflict(
                    "目标资源已不存在，无法撤回创建",
                    "Target asset no longer exists; cannot undo creation",
                ));
            };
            if !expected_ts.is_empty() && ts.to_rfc3339() != expected_ts {
                return Err(ServerError::conflict(
                    "目标资源在创建后已被外部修改，禁止覆盖撤回",
                    "Target asset was modified after creation; cannot undo",
                ));
            }
            sqlx::query("DELETE FROM simmock_assets WHERE id = $1")
                .bind(asset_id)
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
            .with_detail(json!({
                "kind": kind,
                "ai_step_id": ai_step_id,
                "ai_actor": principal.actor_label()
            }))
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

#[cfg(test)]
mod tests {
    use super::default_faker_locale_for_ui;

    #[test]
    fn default_faker_locale_follows_ui_locale() {
        assert_eq!(default_faker_locale_for_ui(Some("en")), "en");
        assert_eq!(default_faker_locale_for_ui(Some("en-US")), "en");
        assert_eq!(default_faker_locale_for_ui(Some(" EN_GB ")), "en");
        assert_eq!(default_faker_locale_for_ui(Some("zh-CN")), "zh_CN");
        assert_eq!(default_faker_locale_for_ui(Some("zh")), "zh_CN");
        assert_eq!(default_faker_locale_for_ui(Some("")), "zh_CN");
        assert_eq!(default_faker_locale_for_ui(None), "zh_CN");
    }
}
