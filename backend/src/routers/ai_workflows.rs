use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Instant;

use bytes::Bytes;
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::ai::compiler::CompiledStepMeta;
use crate::ai::forms;
use crate::ai::planner::{self, ChatFallback, PlanOutcome, PlanRequest};
use crate::ai::probe;
use crate::ai::stream::{collect_box_body_to_full, spawn_sse_stream, SseFrameSender};
use crate::ai::try_send;
use crate::ai::workflow::{
    check_step_permissions_resolved, compute_allowed_actions, compute_step_four_digests,
    contains_unresolved_ref, effective_project_id, execute_workflow_tool_tx, is_delete_tool,
    random_token_hex, resolve_step_project_id, resolve_step_refs, undo_workflow_effect_tx,
    validate_step_dag, verify_approval_digest_match, workflow_scope_key, ClarificationItem,
    EffectScopeRow, FourDigests, PlannedStepInput, WorkflowEffectRow, WorkflowStepRow,
    WorkflowTaskRow,
};
use crate::ai::{require_user_principal, sha256_hex};
use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, AuthPrincipal, ProjectRole};
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{parse_uuid_param, validate_max_chars, RequestContext};

#[derive(Debug, Clone, Deserialize)]
struct PlanWorkflowRequest {
    message: String,
    #[serde(default)]
    project_ref: Option<String>,
    #[serde(default)]
    project_id: Option<Uuid>,
    #[serde(default)]
    conversation_id: Option<Uuid>,
    #[serde(default)]
    two_stage: Option<bool>,
    #[serde(default)]
    steps: Option<Vec<PlannedStepInput>>,
    #[serde(default)]
    clarifications: Option<Vec<ClarificationItem>>,
    #[serde(default)]
    context: Option<Value>,
    #[serde(default)]
    selected_config_id: Option<Uuid>,
    #[serde(default)]
    locale: Option<String>,
    #[serde(default)]
    image_ids: Option<Vec<Uuid>>,
    #[serde(default)]
    page_state: Option<Value>,
    #[serde(default)]
    orchestrate: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
struct OutlineActionRequest {
    revision: i32,
    #[serde(default)]
    feedback: Option<String>,
    #[serde(default)]
    selected_config_id: Option<Uuid>,
    #[serde(default)]
    locale: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ReplacePlanRequest {
    revision: i32,
    steps: Vec<PlannedStepInput>,
    #[serde(default)]
    goal: Option<String>,
    #[serde(default)]
    summary: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AnswerClarificationsRequest {
    answers: Map<String, Value>,
    #[serde(default)]
    revision: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct PatchStepInputRequest {
    input: Map<String, Value>,
    revision: i32,
}

#[derive(Debug, Deserialize)]
struct ApproveStepRequest {
    #[serde(default)]
    digest: Option<String>,
    #[serde(default)]
    input: Option<Map<String, Value>>,
    #[serde(default)]
    revision: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct RejectStepRequest {
    feedback: String,
}

#[derive(Debug, Deserialize)]
struct ReconcileRequest {
    #[serde(default)]
    effect_id: Option<Uuid>,
    resolution: String, // "mark_succeeded" | "mark_failed" | "advance_generation"
}

#[derive(Debug, Deserialize)]
struct RevisionRequest {
    revision: i32,
}

fn stream_error_event(err: &ServerError) -> Value {
    json!({
        "code": err.code,
        "message": err.message_zh,
        "message_en": err.message_en,
        "status_code": err.status.as_u16()
    })
}

fn fallback_step_title(tool_name: &str, input: &Value) -> String {
    let base = match tool_name {
        "create_project" => "创建项目",
        "update_project" => "更新项目",
        "delete_project" => "删除项目",
        "create_directory" => "创建目录",
        "update_directory" => "更新目录",
        "delete_directory" => "删除目录",
        "create_api" => "创建接口",
        "update_api" => "更新接口",
        "delete_api" => "删除接口",
        "create_example" => "创建响应示例",
        "update_example" => "更新响应示例",
        "delete_example" => "删除响应示例",
        "create_bank_operation" => "创建数据银行操作",
        "update_bank_operation" => "更新数据银行操作",
        "delete_bank_operation" => "删除数据银行操作",
        "upsert_project_variable" => "保存项目变量",
        "delete_project_variable" => "删除项目变量",
        "register_asset_url" => "登记外部资源链接",
        "try_send" => "试一试请求",
        "workflow.manual_checkpoint" => "人工检查点",
        _ => "执行步骤",
    };
    let target = input
        .get("name")
        .or_else(|| input.get("title"))
        .or_else(|| input.get("path"))
        .or_else(|| input.get("code"))
        .or_else(|| input.get("url"))
        .or_else(|| input.get("sql_text"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match target {
        Some(target) => {
            let clipped: String = target.chars().take(48).collect();
            format!("{base}「{clipped}」")
        }
        None => base.to_string(),
    }
}

fn fallback_step_preview(tool_name: &str, input: &Value) -> String {
    match tool_name {
        "create_api" => {
            let protocol = input
                .get("protocol")
                .and_then(Value::as_str)
                .unwrap_or("http");
            let method = input
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or("GET");
            let path = input.get("path").and_then(Value::as_str).unwrap_or("/");
            format!("将创建 {protocol} 接口：{method} {path}")
        }
        "create_example" => {
            let name = input
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("默认响应");
            let status = input
                .get("status_code")
                .and_then(Value::as_i64)
                .unwrap_or(200);
            format!("将创建响应示例「{name}」（状态码 {status}）")
        }
        "create_project" => {
            let name = input.get("name").and_then(Value::as_str).unwrap_or("");
            let code = input.get("code").and_then(Value::as_str).unwrap_or("");
            format!("将创建项目「{name}」（编码 {code}）")
        }
        "update_project" => "将更新项目基础信息".to_string(),
        "delete_project" => "将删除项目及其下属资源（需逐项确认）".to_string(),
        "delete_api" => "将删除接口及其全部响应示例".to_string(),
        "delete_example" => "将删除一个响应示例".to_string(),
        "delete_directory" => "将删除目录及其子目录".to_string(),
        "create_bank_operation" => {
            if input.get("prefill_mode").and_then(Value::as_bool) == Some(true) {
                "将生成数据银行操作预填载荷（不落库）".to_string()
            } else {
                let sql = input
                    .get("sql_text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let clipped: String = sql.chars().take(80).collect();
                format!("将创建只读数据银行操作：{clipped}")
            }
        }
        "update_bank_operation" => {
            if input.get("prefill_mode").and_then(Value::as_bool) == Some(true) {
                "将生成数据银行操作预填载荷（不落库）".to_string()
            } else {
                "将更新数据银行操作的 SQL 与执行参数".to_string()
            }
        }
        "delete_bank_operation" => "将删除一个数据银行操作（需逐项确认）".to_string(),
        "upsert_project_variable" => "将保存项目变量".to_string(),
        "delete_project_variable" => "将删除一个项目变量（需逐项确认）".to_string(),
        "register_asset_url" => "将登记一个外部资源 URL".to_string(),
        "try_send" => "将发起一次进程内试一试请求并写入调用日志".to_string(),
        "workflow.manual_checkpoint" => "将等待人工完成配置后继续".to_string(),
        _ => "将按配置执行该步骤的写操作".to_string(),
    }
}

fn fallback_step_rationale(tool_name: &str) -> String {
    if tool_name.starts_with("delete_") {
        "删除类操作需要逐项审批，确认后才会执行并保留可撤回快照。".to_string()
    } else if tool_name.starts_with("update_") {
        "为使现有配置满足你的要求，需要更新对应资源。".to_string()
    } else {
        "为实现你的目标，需要创建对应资源并在审批后写入。".to_string()
    }
}

fn fallback_step_meta(step_key: &str, tool_name: &str, input: &Value) -> CompiledStepMeta {
    CompiledStepMeta {
        step_key: step_key.to_string(),
        title: fallback_step_title(tool_name, input),
        preview: fallback_step_preview(tool_name, input),
        rationale: fallback_step_rationale(tool_name),
    }
}

fn plan_step_meta(
    plan_json: &Value,
    step_key: &str,
    tool_name: &str,
    input: &Value,
) -> CompiledStepMeta {
    let from_plan = plan_json
        .get("steps")
        .and_then(Value::as_array)
        .and_then(|items| {
            items.iter().find(|item| {
                item.get("step_key").and_then(Value::as_str) == Some(step_key)
                    || item.get("step_id").and_then(Value::as_str) == Some(step_key)
            })
        });
    let fallback = fallback_step_meta(step_key, tool_name, input);
    let pick = |field: &str, default: String| {
        from_plan
            .and_then(|item| item.get(field))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or(default)
    };
    CompiledStepMeta {
        step_key: step_key.to_string(),
        title: pick("title", fallback.title),
        preview: pick("preview", fallback.preview),
        rationale: pick("rationale", fallback.rationale),
    }
}

fn enriched_steps_json(steps: &[PlannedStepInput], meta: &[CompiledStepMeta]) -> Vec<Value> {
    let meta_by_key: HashMap<&str, &CompiledStepMeta> = meta
        .iter()
        .map(|item| (item.step_key.as_str(), item))
        .collect();
    steps
        .iter()
        .map(|step| {
            let item_meta = meta_by_key
                .get(step.step_key.as_str())
                .map(|m| (*m).clone())
                .unwrap_or_else(|| {
                    fallback_step_meta(&step.step_key, &step.tool_name, &step.input)
                });
            json!({
                "step_key": step.step_key,
                "step_id": step.step_key,
                "tool_name": step.tool_name,
                "tool": step.tool_name,
                "input": step.input,
                "depends_on": step.depends_on,
                "title": item_meta.title,
                "preview": item_meta.preview,
                "rationale": item_meta.rationale
            })
        })
        .collect()
}

fn build_plan_payload_steps(plan_json: &Value, steps: &[WorkflowStepRow]) -> Vec<Value> {
    let existing_steps = plan_json.get("steps").and_then(Value::as_array);
    steps
        .iter()
        .map(|step| {
            let meta = plan_step_meta(plan_json, &step.step_key, &step.tool_name, &step.input_json);
            let mut obj = existing_steps
                .and_then(|items| {
                    items.iter().find(|item| {
                        item.get("step_key").and_then(Value::as_str)
                            == Some(step.step_key.as_str())
                            || item.get("step_id").and_then(Value::as_str)
                                == Some(step.step_key.as_str())
                    })
                })
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            obj.insert("step_key".into(), json!(step.step_key));
            obj.insert("step_id".into(), json!(step.step_key));
            obj.insert("tool_name".into(), json!(step.tool_name));
            obj.insert("tool".into(), json!(step.tool_name));
            obj.insert("title".into(), json!(meta.title));
            obj.insert("preview".into(), json!(meta.preview));
            obj.insert("rationale".into(), json!(meta.rationale));
            obj.insert("input".into(), step.input_json.clone());
            obj.insert("depends_on".into(), step.dependency_keys.clone());
            Value::Object(obj)
        })
        .collect()
}

fn task_plan_payload(full: &Value) -> Value {
    json!({
        "task": full.clone(),
        "conversation_id": full.get("conversation_id").cloned().unwrap_or(Value::Null),
        "plan": full.get("plan").cloned().unwrap_or_else(|| json!({})),
        "issues": [],
        "boundary": Value::Null,
        "permission_denied": full.get("permission_denied").cloned().unwrap_or_else(|| json!([])),
        "permission_message": full.get("permission_message").cloned().unwrap_or(Value::Null),
        "generation": Value::Null,
        "context_missing": full.get("context_missing").cloned().unwrap_or_else(|| json!([])),
        "navigate": Value::Null,
        "kind": full.get("kind").cloned().unwrap_or(Value::Null),
        "intent_reason": full.get("intent_reason").cloned().unwrap_or(Value::Null)
    })
}

fn is_explicit_plan_task(task: &WorkflowTaskRow) -> bool {
    task.plan_json.get("plan_source").and_then(Value::as_str) == Some("explicit")
        || task
            .plan_json
            .get("explicit_steps")
            .and_then(Value::as_bool)
            == Some(true)
}

fn truncate_chars(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        trimmed.chars().take(max_chars).collect()
    }
}
async fn fetch_task_steps(
    pool: &sqlx::PgPool,
    task_id: Uuid,
) -> Result<Vec<WorkflowStepRow>, ServerError> {
    let steps = sqlx::query_as::<_, WorkflowStepRow>(
        "SELECT id, task_id, step_key, tool_name, input_json, dependency_keys, status,
                TRIM(approval_digest) AS approval_digest, approved_at, output_json,
                error_code, error_detail, attempts, idempotency_key,
                TRIM(impact_digest) AS impact_digest, body_text, started_at, finished_at,
                created_at, updated_at
         FROM simmock_ai_workflow_steps
         WHERE task_id = $1
         ORDER BY created_at ASC, step_key ASC",
    )
    .bind(task_id)
    .fetch_all(pool)
    .await?;
    Ok(steps)
}

async fn lock_task_for_update(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    task_id: Uuid,
) -> Result<WorkflowTaskRow, ServerError> {
    let task = sqlx::query_as::<_, WorkflowTaskRow>(
        "SELECT id, user_id, conversation_id, project_id, request_text, context_json,
                goal, summary, plan_json, plan_version, status, cancel_requested,
                pause_requested, revision, proposed_plan_json, proposed_revision,
                replan_feedback, replan_error_json, replan_target_key, completed_at,
                created_at, updated_at
         FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(task)
}

async fn insert_plan_steps(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    task_id: Uuid,
    steps: &[PlannedStepInput],
) -> Result<(), ServerError> {
    for (idx, step) in steps.iter().enumerate() {
        let idem = format!("wf:{task_id}:{}", step.step_key);
        let body_text = step
            .input
            .get("response_body")
            .and_then(Value::as_str)
            .map(str::to_string);
        let offset_ms = i32::try_from(idx).unwrap_or(0) + 1;
        let status = if step.tool_name == "workflow.manual_checkpoint" {
            "pending"
        } else {
            "awaiting_approval"
        };
        sqlx::query(
            r#"
            INSERT INTO simmock_ai_workflow_steps (
                task_id, step_key, tool_name, input_json, dependency_keys,
                status, idempotency_key, body_text, created_at, updated_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8,
                    NOW() + ($9::int * INTERVAL '1 millisecond'),
                    NOW() + ($9::int * INTERVAL '1 millisecond'))
            "#,
        )
        .bind(task_id)
        .bind(&step.step_key)
        .bind(&step.tool_name)
        .bind(&step.input)
        .bind(json!(step.depends_on))
        .bind(status)
        .bind(&idem)
        .bind(body_text)
        .bind(offset_ms)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn persist_workflow_task(
    pool: &sqlx::PgPool,
    user_id: Uuid,
    conversation_id: Option<Uuid>,
    project_id: Option<Uuid>,
    request_text: &str,
    context: &Option<Value>,
    goal: &str,
    summary: &str,
    plan_json: &Value,
    initial_status: &str,
    steps: &[PlannedStepInput],
) -> Result<WorkflowTaskRow, ServerError> {
    let mut tx = pool.begin().await?;
    let task = sqlx::query_as::<_, WorkflowTaskRow>(
        r#"
        INSERT INTO simmock_ai_workflow_tasks (
            user_id, conversation_id, project_id, request_text, context_json,
            goal, summary, plan_json, plan_version, status, revision
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 1, $9, 1)
        RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                  goal, summary, plan_json, plan_version, status, cancel_requested,
                  pause_requested, revision, proposed_plan_json, proposed_revision,
                  replan_feedback, replan_error_json, replan_target_key, completed_at,
                  created_at, updated_at
        "#,
    )
    .bind(user_id)
    .bind(conversation_id)
    .bind(project_id)
    .bind(request_text)
    .bind(context)
    .bind(goal)
    .bind(summary)
    .bind(plan_json)
    .bind(initial_status)
    .fetch_one(&mut *tx)
    .await?;

    insert_plan_steps(&mut tx, task.id, steps).await?;

    sqlx::query(
        r#"
        INSERT INTO simmock_ai_workflow_plan_history (task_id, plan_version, revision, plan_json, reason)
        VALUES ($1, 1, 1, $2, 'initial_plan')
        "#,
    )
    .bind(task.id)
    .bind(plan_json)
    .execute(&mut *tx)
    .await?;

    if let Some(conv_id) = conversation_id {
        let msg_content = if summary.trim().is_empty() {
            goal
        } else {
            summary
        };
        let meta = json!({
            "kind": "workflow_task",
            "workflow_task_id": task.id.to_string(),
            "plan_targets": plan_json.get("targets").cloned().unwrap_or_else(|| json!([])),
            "permission_denied": plan_json.get("permission_denied").cloned().unwrap_or_else(|| json!([])),
            "permission_message": plan_json.get("permission_message").cloned().unwrap_or(Value::Null),
        });
        sqlx::query(
            "INSERT INTO simmock_ai_messages (conversation_id, role, content, context)
             VALUES ($1, 'user', $2, $3)",
        )
        .bind(conv_id)
        .bind(request_text)
        .bind(context)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO simmock_ai_messages (conversation_id, role, content, meta)
             VALUES ($1, 'assistant', $2, $3)",
        )
        .bind(conv_id)
        .bind(msg_content)
        .bind(&meta)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE simmock_ai_conversations SET updated_at = NOW() WHERE id = $1")
            .bind(conv_id)
            .execute(&mut *tx)
            .await?;
    }

    tx.commit().await?;
    Ok(task)
}

async fn resolve_opt_project(
    pool: &sqlx::PgPool,
    principal: &AuthPrincipal,
    project_ref: Option<&str>,
    project_id: Option<Uuid>,
) -> Result<Option<Uuid>, ServerError> {
    let raw = if let Some(r) = project_ref.map(str::trim).filter(|s| !s.is_empty()) {
        Some(r.to_string())
    } else {
        project_id.map(|id| id.to_string())
    };
    let Some(ref_str) = raw else {
        return Ok(None);
    };
    let proj = resolve_project(pool, &ref_str).await?;
    authorize_project_access(pool, principal, &proj, ProjectRole::Member).await?;
    Ok(Some(proj.id))
}

async fn load_owned_task_with_role(
    pool: &sqlx::PgPool,
    task_id: Uuid,
    principal: &AuthPrincipal,
    required_role: ProjectRole,
) -> Result<WorkflowTaskRow, ServerError> {
    let user = require_user_principal(principal)?;
    let row = sqlx::query_as::<_, WorkflowTaskRow>(
        "SELECT id, user_id, conversation_id, project_id, request_text, context_json,
                goal, summary, plan_json, plan_version, status, cancel_requested,
                pause_requested, revision, proposed_plan_json, proposed_revision,
                replan_feedback, replan_error_json, replan_target_key, completed_at,
                created_at, updated_at
         FROM simmock_ai_workflow_tasks
         WHERE id = $1",
    )
    .bind(task_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| ServerError::not_found("工作流任务不存在", "Workflow task not found"))?;

    if row.user_id != user.user_id {
        return Err(ServerError::forbidden(
            "无权操作他人的 AI 工作流任务",
            "Forbidden to access another user's workflow task",
        ));
    }
    if let Some(pid) = row.project_id {
        let proj = resolve_project(pool, &pid.to_string()).await?;
        authorize_project_access(pool, principal, &proj, required_role).await?;
    }
    Ok(row)
}

async fn load_owned_task(
    pool: &sqlx::PgPool,
    task_id: Uuid,
    principal: &AuthPrincipal,
) -> Result<WorkflowTaskRow, ServerError> {
    load_owned_task_with_role(pool, task_id, principal, ProjectRole::Viewer).await
}

async fn load_owned_writable_task(
    pool: &sqlx::PgPool,
    task_id: Uuid,
    principal: &AuthPrincipal,
) -> Result<WorkflowTaskRow, ServerError> {
    load_owned_task_with_role(pool, task_id, principal, ProjectRole::Member).await
}

fn is_non_mutating_step(step: &WorkflowStepRow) -> bool {
    matches!(
        step.tool_name.as_str(),
        "try_send" | "workflow.manual_checkpoint"
    ) || step
        .output_json
        .as_ref()
        .and_then(|out| out.get("prefill"))
        .is_some_and(|val| !val.is_null())
}

fn step_action_id(step: &WorkflowStepRow) -> Option<Uuid> {
    step.output_json
        .as_ref()
        .and_then(|out| out.get("action_id"))
        .and_then(Value::as_str)
        .and_then(|raw| Uuid::parse_str(raw.trim()).ok())
}

fn non_mutating_skip_reason(kind: &str) -> (&'static str, &'static str) {
    match kind {
        "try_send" => (
            "试一试调用记录不参与自动回滚",
            "Try It call logs are not rolled back automatically",
        ),
        "bank_operation_prefill" => (
            "仅预填表单未写入数据，无需回滚",
            "Prefill only did not write data; no rollback needed",
        ),
        "workflow.manual_checkpoint" => (
            "人工检查点未产生自动写入，已跳过回滚",
            "Manual checkpoint had no automatic write to roll back",
        ),
        _ => (
            "非写库步骤已跳过回滚",
            "Non-mutating step skipped rollback",
        ),
    }
}

fn task_status_blocks_undo(status: &str) -> bool {
    matches!(
        status,
        "cancelled"
            | "cancelled_with_effect"
            | "awaiting_reconciliation"
            | "awaiting_reconcile"
            | "running"
            | "queued"
            | "cancelling"
    )
}

fn order_succeeded_effects_lifo<'a>(
    effects: &'a [WorkflowEffectRow],
    steps: &[WorkflowStepRow],
) -> Vec<&'a WorkflowEffectRow> {
    let succeeded: Vec<&WorkflowEffectRow> =
        effects.iter().filter(|e| e.state == "succeeded").collect();
    if succeeded.len() <= 1 {
        return succeeded;
    }

    let step_order: HashMap<&str, usize> = steps
        .iter()
        .enumerate()
        .map(|(idx, s)| (s.step_key.as_str(), idx))
        .collect();
    let step_deps: HashMap<&str, Vec<&str>> = steps
        .iter()
        .map(|s| {
            let deps = s
                .dependency_keys
                .as_array()
                .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            (s.step_key.as_str(), deps)
        })
        .collect();

    // Reverse topological + per-scope LIFO ordering using Kahn's algorithm with priority tie-break.
    let n = succeeded.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut indegree: Vec<usize> = vec![0; n];
    let mut added: HashSet<(usize, usize)> = HashSet::new();
    let mut add_edge = |before: usize, after: usize| {
        if before != after && added.insert((before, after)) {
            adj[before].push(after);
            indegree[after] += 1;
        }
    };

    // Constraint A: within the same scope, higher scope_epoch must undo before lower scope_epoch.
    let mut by_scope: HashMap<&str, Vec<usize>> = HashMap::new();
    for (idx, eff) in succeeded.iter().enumerate() {
        by_scope.entry(eff.effect_scope_key.as_str()).or_default().push(idx);
    }
    for mut idxs in by_scope.into_values() {
        idxs.sort_by(|&a, &b| {
            succeeded[b]
                .scope_epoch
                .cmp(&succeeded[a].scope_epoch)
                .then_with(|| succeeded[b].effect_ordinal.cmp(&succeeded[a].effect_ordinal))
        });
        for pair in idxs.windows(2) {
            add_edge(pair[0], pair[1]);
        }
    }

    // Constraint B: if step_b depends (directly or transitively) on step_a, undo step_b's effects before step_a's.
    let mut by_step: HashMap<&str, Vec<usize>> = HashMap::new();
    for (idx, eff) in succeeded.iter().enumerate() {
        by_step.entry(eff.step_key.as_str()).or_default().push(idx);
    }
    let depends_on = |later: &str, earlier: &str| -> bool {
        let mut stack: Vec<&str> = step_deps
            .get(later)
            .cloned()
            .unwrap_or_default();
        let mut visited: HashSet<&str> = HashSet::new();
        while let Some(cur) = stack.pop() {
            if cur == earlier {
                return true;
            }
            if !visited.insert(cur) {
                continue;
            }
            if let Some(next_deps) = step_deps.get(cur) {
                stack.extend(next_deps.iter().copied());
            }
        }
        false
    };
    for (later_key, later_idxs) in &by_step {
        for (earlier_key, earlier_idxs) in &by_step {
            if later_key != earlier_key && depends_on(later_key, earlier_key) {
                for &b in later_idxs {
                    for &a in earlier_idxs {
                        add_edge(b, a);
                    }
                }
            }
        }
    }

    let priority_cmp = |&a: &usize, &b: &usize| {
        let ea = succeeded[a];
        let eb = succeeded[b];
        let a_ts = ea.finished_at.unwrap_or(ea.created_at);
        let b_ts = eb.finished_at.unwrap_or(eb.created_at);
        b_ts.cmp(&a_ts)
            .then_with(|| eb.created_at.cmp(&ea.created_at))
            .then_with(|| eb.scope_epoch.cmp(&ea.scope_epoch))
            .then_with(|| {
                let a_pos = step_order.get(ea.step_key.as_str()).copied().unwrap_or(0);
                let b_pos = step_order.get(eb.step_key.as_str()).copied().unwrap_or(0);
                b_pos.cmp(&a_pos)
            })
            .then_with(|| eb.effect_ordinal.cmp(&ea.effect_ordinal))
    };

    let mut ready: Vec<usize> = (0..n).filter(|&i| indegree[i] == 0).collect();
    let mut ordered: Vec<&WorkflowEffectRow> = Vec::with_capacity(n);
    let mut emitted = vec![false; n];
    while !ready.is_empty() {
        ready.sort_by(priority_cmp);
        let pick = ready.remove(0);
        emitted[pick] = true;
        ordered.push(succeeded[pick]);
        for &next in &adj[pick] {
            indegree[next] -= 1;
            if indegree[next] == 0 {
                ready.push(next);
            }
        }
    }

    // Fallback for any unexpected cycle (DAG validation prevents this in normal tasks).
    if ordered.len() < n {
        let mut rest: Vec<usize> = (0..n).filter(|&i| !emitted[i]).collect();
        rest.sort_by(priority_cmp);
        for idx in rest {
            ordered.push(succeeded[idx]);
        }
    }
    ordered
}

fn has_completed_dependent_step(steps: &[WorkflowStepRow], target_step_key: &str) -> bool {
    let step_deps: HashMap<&str, Vec<&str>> = steps
        .iter()
        .map(|s| {
            let deps = s
                .dependency_keys
                .as_array()
                .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            (s.step_key.as_str(), deps)
        })
        .collect();
    for step in steps {
        if step.status != "completed" || step.step_key == target_step_key {
            continue;
        }
        let mut stack: Vec<&str> = step_deps
            .get(step.step_key.as_str())
            .cloned()
            .unwrap_or_default();
        let mut visited: HashSet<&str> = HashSet::new();
        while let Some(cur) = stack.pop() {
            if cur == target_step_key {
                return true;
            }
            if !visited.insert(cur) {
                continue;
            }
            if let Some(next_deps) = step_deps.get(cur) {
                stack.extend(next_deps.iter().copied());
            }
        }
    }
    false
}

async fn assemble_task_payload(
    pool: &sqlx::PgPool,
    principal: &AuthPrincipal,
    task: &WorkflowTaskRow,
) -> Result<Value, ServerError> {
    let steps = fetch_task_steps(pool, task.id).await?;

    let effects = sqlx::query_as::<_, WorkflowEffectRow>(
        "SELECT id, effect_identity, task_id, step_key, effect_ordinal, generation, tool_name,
                TRIM(input_digest) AS input_digest, state, attempt_no, scope_epoch,
                reconcile_kind, approval_record_id, effect_scope_key, user_id, conversation_id,
                dispatched_at, finished_at, created_at, updated_at
         FROM simmock_ai_workflow_effects
         WHERE task_id = $1
         ORDER BY created_at ASC, generation ASC",
    )
    .bind(task.id)
    .fetch_all(pool)
    .await?;

    let scopes = sqlx::query_as::<_, EffectScopeRow>(
        "SELECT id, user_id, effect_scope_key, active_effect_id, epoch, state_version, updated_at
         FROM simmock_ai_workflow_effect_scopes
         WHERE user_id = $1",
    )
    .bind(task.user_id)
    .fetch_all(pool)
    .await?;

    let allowed_actions = compute_allowed_actions(task, &steps, &effects, &scopes);

    let scope_map: HashMap<&str, (i32, Option<Uuid>)> = scopes
        .iter()
        .map(|s| (s.effect_scope_key.as_str(), (s.epoch, s.active_effect_id)))
        .collect();
    let step_by_key: HashMap<&str, &WorkflowStepRow> = steps
        .iter()
        .map(|s| (s.step_key.as_str(), s))
        .collect();
    let mut latest_succeeded_by_step: HashMap<&str, &WorkflowEffectRow> = HashMap::new();
    for eff in &effects {
        if eff.state == "succeeded" {
            latest_succeeded_by_step.insert(eff.step_key.as_str(), eff);
        }
    }
    let blocks_undo = task_status_blocks_undo(&task.status);

    let mut outputs_by_key: HashMap<String, Value> = HashMap::new();
    for step in &steps {
        if step.status == "completed" {
            if let Some(ref output) = step.output_json {
                outputs_by_key.insert(step.step_key.clone(), output.clone());
            }
        }
    }

    let mut step_json: Vec<Value> = Vec::with_capacity(steps.len());
    for step in &steps {
        let meta =
            plan_step_meta(&task.plan_json, &step.step_key, &step.tool_name, &step.input_json);
        let resolved_input = match resolve_step_refs(&step.input_json, &outputs_by_key) {
            Ok(value) if !contains_unresolved_ref(&value) => value,
            _ => step.input_json.clone(),
        };
        let step_pid = resolve_step_project_id(pool, task.project_id, &resolved_input).await?;
        let step_authorized = if let Some(pid) = step_pid {
            match resolve_project(pool, &pid.to_string()).await {
                Ok(proj) => authorize_project_access(pool, principal, &proj, ProjectRole::Viewer)
                    .await
                    .is_ok(),
                Err(_) => false,
            }
        } else {
            true
        };
        let mut resolved_step = step.clone();
        resolved_step.input_json = resolved_input.clone();
        let form = if step_authorized {
            forms::build_step_form(pool, step_pid, &resolved_step, Some(&meta)).await
        } else {
            Value::Null
        };
        let impact = if step_authorized {
            forms::compute_step_impact(pool, step_pid, &resolved_step).await
        } else {
            None
        };
        let stored_digest = step.approval_digest.clone().filter(|v| !v.is_empty());
        let approval_digest = if step.status == "awaiting_approval" {
            match compute_step_four_digests(
                pool,
                principal,
                step_pid,
                &step.tool_name,
                &resolved_input,
                task.revision,
            )
            .await
            {
                Ok(digests) => Some(digests.approval_digest),
                Err(_) => stored_digest.clone(),
            }
        } else {
            stored_digest.clone()
        };
        let grant_mode = if is_delete_tool(&step.tool_name) {
            "per_action"
        } else {
            "session_grantable"
        };
        let latest_eff = latest_succeeded_by_step.get(step.step_key.as_str()).copied();
        let latest_effect_id = latest_eff.map(|e| e.id);
        let can_undo = !blocks_undo
            && step.status == "completed"
            && !is_non_mutating_step(step)
            && step_action_id(step).is_some()
            && !has_completed_dependent_step(&steps, &step.step_key)
            && latest_eff.is_some_and(|e| {
                scope_map
                    .get(e.effect_scope_key.as_str())
                    .is_some_and(|(ep, active)| {
                        active.is_none() && *ep > 0 && *ep == e.scope_epoch
                    })
            });
        step_json.push(json!({
            "id": step.id,
            "step_key": step.step_key,
            "step_id": step.step_key,
            "tool_name": step.tool_name,
            "tool": step.tool_name,
            "title": meta.title,
            "preview": meta.preview,
            "rationale": meta.rationale,
            "input": step.input_json,
            "depends_on": step.dependency_keys,
            "status": step.status,
            "approval_digest": approval_digest,
            "approved_at": step.approved_at,
            "output": step.output_json,
            "error_code": step.error_code,
            "error_detail": step.error_detail,
            "attempts": step.attempts,
            "impact_digest": step.impact_digest.clone().filter(|v| !v.is_empty()),
            "grant_mode": grant_mode,
            "has_body": step.body_text.is_some(),
            "latest_effect_id": latest_effect_id,
            "can_undo": can_undo,
            "form": form,
            "impact": impact
        }));
    }

    let rollback_preview = if matches!(
        task.status.as_str(),
        "completed"
            | "cancelled"
            | "cancelled_with_effect"
            | "awaiting_reconciliation"
            | "awaiting_reconcile"
    ) {
        json!({
            "can_rollback": false,
            "undoable_step_keys": [],
            "non_undoable_step_keys": [],
            "blocked_reason": Value::Null
        })
    } else if effects
        .iter()
        .any(|e| matches!(e.state.as_str(), "prepared" | "dispatched" | "ambiguous"))
    {
        json!({
            "can_rollback": false,
            "undoable_step_keys": [],
            "non_undoable_step_keys": [],
            "blocked_reason": "active_effect"
        })
    } else {
        let succeeded_effects = order_succeeded_effects_lifo(&effects, &steps);
        let mut sim_epochs = scope_map.clone();
        let mut undoable_step_keys: Vec<String> = Vec::new();
        let mut non_undoable_step_keys: Vec<String> = Vec::new();
        let mut blocked_reason: Option<&'static str> = None;

        for eff in succeeded_effects {
            let Some((ep, active)) = sim_epochs.get_mut(eff.effect_scope_key.as_str()) else {
                blocked_reason = Some("scope_conflict");
                break;
            };
            if active.is_some() || *ep <= 0 || *ep != eff.scope_epoch {
                blocked_reason = Some("scope_conflict");
                break;
            }
            let Some(step) = step_by_key.get(eff.step_key.as_str()).copied() else {
                blocked_reason = Some("missing_snapshot");
                break;
            };
            if step_action_id(step).is_none() {
                blocked_reason = Some("missing_snapshot");
                break;
            }
            *ep -= 1;
            if is_non_mutating_step(step) {
                non_undoable_step_keys.push(eff.step_key.clone());
            } else {
                undoable_step_keys.push(eff.step_key.clone());
            }
        }
        let can_rollback = blocked_reason.is_none() && !undoable_step_keys.is_empty();
        json!({
            "can_rollback": can_rollback,
            "undoable_step_keys": undoable_step_keys,
            "non_undoable_step_keys": non_undoable_step_keys,
            "blocked_reason": blocked_reason
        })
    };

    let mut plan_value = task.plan_json.clone();
    let payload_steps = build_plan_payload_steps(&task.plan_json, &steps);
    if let Some(obj) = plan_value.as_object_mut() {
        obj.insert("goal".into(), json!(task.goal));
        obj.insert("summary".into(), json!(task.summary));
        obj.insert("steps".into(), Value::Array(payload_steps));
        if !obj.contains_key("outline") {
            obj.insert("outline".into(), Value::Null);
        }
    }
    let outline = plan_value.get("outline").cloned();
    let clarifications = plan_value
        .get("clarifications")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let permission_denied = plan_value
        .get("permission_denied")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let permission_message = plan_value
        .get("permission_message")
        .cloned()
        .unwrap_or(Value::Null);
    let kind = plan_value.get("kind").cloned().unwrap_or(Value::Null);
    let intent_reason = plan_value
        .get("intent_reason")
        .cloned()
        .unwrap_or(Value::Null);
    let context_missing = plan_value
        .get("context_missing")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let targets = plan_value
        .get("targets")
        .cloned()
        .unwrap_or_else(|| json!([]));

    Ok(json!({
        "id": task.id,
        "conversation_id": task.conversation_id,
        "project_id": task.project_id,
        "request_text": task.request_text,
        "goal": task.goal,
        "summary": task.summary,
        "plan": plan_value,
        "outline": outline,
        "clarifications": clarifications,
        "plan_version": task.plan_version,
        "revision": task.revision,
        "status": task.status,
        "cancel_requested": task.cancel_requested,
        "pause_requested": task.pause_requested,
        "proposed_plan": task.proposed_plan_json,
        "proposed_revision": task.proposed_revision,
        "replan_feedback": task.replan_feedback,
        "replan_error": task.replan_error_json,
        "replan_target_key": task.replan_target_key,
        "allowed_actions": allowed_actions,
        "rollback_preview": rollback_preview,
        "steps": step_json,
        "effects": effects,
        "effect_scopes": scopes,
        "permission_denied": permission_denied,
        "permission_message": permission_message,
        "kind": kind,
        "intent_reason": intent_reason,
        "context_missing": context_missing,
        "targets": targets,
        "completed_at": task.completed_at,
        "created_at": task.created_at,
        "updated_at": task.updated_at
    }))
}
struct PreparedPlanRequest {
    principal: AuthPrincipal,
    body: PlanWorkflowRequest,
    request_text: String,
    project_id: Option<Uuid>,
}

async fn prepare_plan_request(ctx: &RequestContext) -> Result<PreparedPlanRequest, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let body: PlanWorkflowRequest = ctx.parse_json()?;
    let request_text = body.message.trim().to_string();
    if request_text.is_empty() {
        return Err(ServerError::validation_failed(
            "工作流规划指令不能为空",
            "Workflow planning `message` must not be empty",
        ));
    }
    validate_max_chars(&request_text, 16_000, "指令内容", "message")?;

    let project_id = resolve_opt_project(
        &ctx.state.pool,
        &principal,
        body.project_ref.as_deref(),
        body.project_id,
    )
    .await?;

    if let Some(cid) = body.conversation_id {
        let conv_owner: Option<Uuid> =
            sqlx::query_scalar("SELECT user_id FROM simmock_ai_conversations WHERE id = $1")
                .bind(cid)
                .fetch_optional(&ctx.state.pool)
                .await?
                .flatten();
        if conv_owner != Some(user.user_id) {
            return Err(ServerError::forbidden(
                "AI 会话不存在或无权绑定",
                "AI conversation not found or forbidden",
            ));
        }
    }
    Ok(PreparedPlanRequest {
        principal,
        body,
        request_text,
        project_id,
    })
}

async fn persist_fallback_messages(
    pool: &sqlx::PgPool,
    conversation_id: Option<Uuid>,
    request_text: &str,
    context: &Option<Value>,
    fallback: &ChatFallback,
) -> Result<(), ServerError> {
    let Some(conv_id) = conversation_id else {
        return Ok(());
    };
    if fallback.boundary.is_none() && fallback.permission_denied.is_empty() {
        return Ok(());
    }
    let assistant_content = fallback
        .permission_message
        .clone()
        .or_else(|| fallback.boundary.clone())
        .unwrap_or_else(|| "已收到请求。".to_string());
    let meta = json!({
        "boundary": fallback.boundary,
        "permission_denied": fallback.permission_denied,
        "permission_message": fallback.permission_message,
        "generation": fallback.generation,
        "context_missing": fallback.context_missing,
        "navigate": fallback.navigate,
        "kind": fallback.kind,
        "intent_reason": fallback.intent_reason
    });
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO simmock_ai_messages (conversation_id, role, content, context)
         VALUES ($1, 'user', $2, $3)",
    )
    .bind(conv_id)
    .bind(request_text)
    .bind(context)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO simmock_ai_messages (conversation_id, role, content, meta)
         VALUES ($1, 'assistant', $2, $3)",
    )
    .bind(conv_id)
    .bind(&assistant_content)
    .bind(&meta)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE simmock_ai_conversations SET updated_at = NOW() WHERE id = $1")
        .bind(conv_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

async fn authorize_steps_project_access(
    pool: &sqlx::PgPool,
    principal: &AuthPrincipal,
    task_project_id: Option<Uuid>,
    steps: &[PlannedStepInput],
    required_role: ProjectRole,
) -> Result<(), ServerError> {
    let mut checked: HashSet<Uuid> = HashSet::new();
    for step in steps {
        if let Some(pid) = resolve_step_project_id(pool, task_project_id, &step.input).await? {
            if checked.insert(pid) {
                let proj = resolve_project(pool, &pid.to_string()).await?;
                authorize_project_access(pool, principal, &proj, required_role).await?;
            }
        }
    }
    Ok(())
}

async fn execute_plan_request(
    ctx: &RequestContext,
    prepared: PreparedPlanRequest,
    sse: Option<&SseFrameSender>,
) -> Result<(StatusCode, Value), ServerError> {
    let PreparedPlanRequest {
        principal,
        body,
        request_text,
        project_id,
    } = prepared;
    let user = require_user_principal(&principal)?;
    let user_id = user.user_id;
    let conversation_id = body.conversation_id;
    let two_stage = body.two_stage;

    if let Some(mut explicit_steps) = body.steps.clone() {
        planner::apply_page_state_prefill_mode(&mut explicit_steps, body.page_state.as_ref());
        if let Some(sender) = sse {
            let _ = sender
                .send_event(
                    "progress",
                    &json!({
                        "stage": "compile_dag",
                        "message": "已校验并编译确定性执行步骤",
                        "attempt": 1
                    }),
                )
                .await;
        }
        validate_step_dag(&explicit_steps)?;
        authorize_steps_project_access(
            &ctx.state.pool,
            &principal,
            project_id,
            &explicit_steps,
            ProjectRole::Member,
        )
        .await?;
        let goal: String = request_text.chars().take(200).collect();
        let summary = format!("已编译 {} 个确定性工作流步骤", explicit_steps.len());
        let clarifications = body.clarifications.clone().unwrap_or_default();
        let meta: Vec<CompiledStepMeta> = explicit_steps
            .iter()
            .map(|step| fallback_step_meta(&step.step_key, &step.tool_name, &step.input))
            .collect();
        let has_unresolved = clarifications.iter().any(|c| c.required && !c.answered);
        let initial_status = if two_stage.unwrap_or(true) {
            "awaiting_outline"
        } else if has_unresolved {
            "needs_clarification"
        } else {
            "awaiting_approval"
        };
        let outline = json!({
            "goal": goal,
            "summary": summary,
            "can_auto_steps": meta.iter().map(|m| json!({
                "title": m.title,
                "description": m.preview,
                "tool_hint": Value::Null
            })).collect::<Vec<_>>(),
            "manual_checkpoints": [],
            "assumptions": [],
            "questions": [],
            "domains": [],
            "needs_confirmation": true,
            "user_feedback_history": []
        });
        let enriched = enriched_steps_json(&explicit_steps, &meta);
        let plan_json = json!({
            "goal": goal,
            "summary": summary,
            "kind": "write",
            "intent_reason": "workflow_plan",
            "outline": outline,
            "clarifications": clarifications,
            "steps": enriched,
            "permission_denied": [],
            "permission_message": Value::Null,
            "context_missing": [],
            "targets": [],
            "plan_source": "explicit",
            "explicit_steps": true,
            "locale": body.locale,
            "selected_config_id": body.selected_config_id,
            "orchestrate": body.orchestrate
        });
        let task = persist_workflow_task(
            &ctx.state.pool,
            user_id,
            conversation_id,
            project_id,
            &request_text,
            &body.context,
            &goal,
            &summary,
            &plan_json,
            initial_status,
            &explicit_steps,
        )
        .await?;
        let full = assemble_task_payload(&ctx.state.pool, &principal, &task).await?;
        return Ok((StatusCode::CREATED, task_plan_payload(&full)));
    }

    let plan_req = PlanRequest {
        message: request_text.clone(),
        project_id,
        conversation_id,
        context: body.context.clone(),
        page_state: body.page_state.clone(),
        locale: body.locale.clone(),
        selected_config_id: body.selected_config_id,
        image_ids: body.image_ids.clone().unwrap_or_default(),
    };
    let outcome =
        planner::orchestrate_workflow_plan(&ctx.state, &principal, &plan_req, sse).await?;
    match outcome {
        PlanOutcome::FallbackToChat(fallback) => {
            persist_fallback_messages(
                &ctx.state.pool,
                conversation_id,
                &request_text,
                &body.context,
                &fallback,
            )
            .await?;
            let payload = json!({
                "task": Value::Null,
                "conversation_id": conversation_id,
                "plan": {},
                "issues": [],
                "boundary": fallback.boundary,
                "permission_denied": fallback.permission_denied,
                "permission_message": fallback.permission_message,
                "generation": fallback.generation,
                "context_missing": fallback.context_missing,
                "navigate": fallback.navigate,
                "kind": fallback.kind,
                "intent_reason": fallback.intent_reason
            });
            Ok((StatusCode::OK, payload))
        }
        PlanOutcome::Task(draft) => {
            let draft = *draft;
            if !draft.steps.is_empty() {
                validate_step_dag(&draft.steps)?;
            }
            let has_unresolved = draft
                .clarifications
                .iter()
                .any(|c| c.required && !c.answered);
            let initial_status = if draft.needs_outline_confirmation && two_stage != Some(false) {
                "awaiting_outline"
            } else if has_unresolved {
                "needs_clarification"
            } else {
                "awaiting_approval"
            };
            let enriched = draft.enriched_steps();
            let plan_json = json!({
                "goal": draft.goal.clone(),
                "summary": draft.summary.clone(),
                "kind": draft.kind.clone(),
                "intent_reason": draft.intent_reason.clone(),
                "outline": draft.outline.clone().unwrap_or(Value::Null),
                "clarifications": draft.clarifications.clone(),
                "steps": enriched,
                "permission_denied": draft.permission_denied.clone(),
                "permission_message": draft.permission_message.clone(),
                "context_missing": draft.context_missing.clone(),
                "targets": draft.targets.clone(),
                "plan_source": "planner",
                "locale": body.locale,
                "selected_config_id": body.selected_config_id,
                "orchestrate": body.orchestrate
            });
            let task = persist_workflow_task(
                &ctx.state.pool,
                user_id,
                conversation_id,
                project_id,
                &request_text,
                &body.context,
                &draft.goal,
                &draft.summary,
                &plan_json,
                initial_status,
                &draft.steps,
            )
            .await?;
            let full = assemble_task_payload(&ctx.state.pool, &principal, &task).await?;
            Ok((StatusCode::CREATED, task_plan_payload(&full)))
        }
    }
}

/// `POST /api/ai/workflows/plan`
pub async fn plan_workflow(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let prepared = prepare_plan_request(ctx).await?;
    let owned_ctx = ctx.clone();
    let (status, payload) = tokio::time::timeout(
        std::time::Duration::from_secs(600),
        execute_plan_request(&owned_ctx, prepared, None),
    )
    .await
    .map_err(|_| {
        ServerError::new(
            StatusCode::GATEWAY_TIMEOUT,
            "server.request_timeout",
            "工作流规划超时（超过 600 秒）",
            "Workflow planning timed out after 600s",
        )
    })??;
    Ok(json_response(status, &payload))
}

pub async fn plan_workflow_stream_box(
    ctx: &RequestContext,
) -> Result<Response<crate::gateway::BoxBody>, ServerError> {
    let prepared = prepare_plan_request(ctx).await?;
    let owned_ctx = ctx.clone();
    Ok(spawn_sse_stream(move |tx| async move {
        let started_at = Instant::now();
        match execute_plan_request(&owned_ctx, prepared, Some(&tx)).await {
            Ok((_status, payload)) => {
                let elapsed_ms = u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
                tracing::info!(
                    request_id = %owned_ctx.request_id,
                    elapsed_ms,
                    "AI workflow SSE stream completed"
                );
                let _ = tx.send_event("done", &payload).await;
            }
            Err(err) => {
                let elapsed_ms = u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
                tracing::warn!(
                    request_id = %owned_ctx.request_id,
                    code = %err.code,
                    status = err.status.as_u16(),
                    elapsed_ms,
                    message_zh = %err.message_zh,
                    "AI workflow SSE stream failed"
                );
                let _ = tx.send_event("error", &stream_error_event(&err)).await;
            }
        }
    }))
}

/// `POST /api/ai/workflows/plan/stream`
pub async fn plan_workflow_stream(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let resp = plan_workflow_stream_box(ctx).await?;
    Ok(collect_box_body_to_full(resp).await)
}
/// `GET /api/ai/workflows/tasks`
pub async fn list_workflow_tasks(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;

    let filter_project_id: Option<Uuid> = match ctx
        .query_param("project_ref")
        .or_else(|| ctx.query_param("project_id"))
    {
        Some(ref raw) if !raw.trim().is_empty() => {
            let proj = resolve_project(&ctx.state.pool, raw.trim()).await?;
            authorize_project_access(&ctx.state.pool, &principal, &proj, ProjectRole::Viewer)
                .await?;
            Some(proj.id)
        }
        _ => None,
    };
    let filter_conversation_id: Option<Uuid> = match ctx.query_param("conversation_id") {
        Some(raw) if !raw.trim().is_empty() => {
            Some(parse_uuid_param(&raw, "会话 ID", "conversation_id")?)
        }
        _ => None,
    };

    let rows = match (filter_project_id, filter_conversation_id) {
        (Some(pid), Some(cid)) => {
            sqlx::query_as::<_, WorkflowTaskRow>(
                "SELECT id, user_id, conversation_id, project_id, request_text, context_json,
                        goal, summary, plan_json, plan_version, status, cancel_requested,
                        pause_requested, revision, proposed_plan_json, proposed_revision,
                        replan_feedback, replan_error_json, replan_target_key, completed_at,
                        created_at, updated_at
                 FROM simmock_ai_workflow_tasks
                 WHERE user_id = $1 AND project_id = $2 AND conversation_id = $3
                 ORDER BY updated_at DESC
                 LIMIT 50",
            )
            .bind(user.user_id)
            .bind(pid)
            .bind(cid)
            .fetch_all(&ctx.state.pool)
            .await?
        }
        (Some(pid), None) => {
            sqlx::query_as::<_, WorkflowTaskRow>(
                "SELECT id, user_id, conversation_id, project_id, request_text, context_json,
                        goal, summary, plan_json, plan_version, status, cancel_requested,
                        pause_requested, revision, proposed_plan_json, proposed_revision,
                        replan_feedback, replan_error_json, replan_target_key, completed_at,
                        created_at, updated_at
                 FROM simmock_ai_workflow_tasks
                 WHERE user_id = $1 AND project_id = $2
                 ORDER BY updated_at DESC
                 LIMIT 50",
            )
            .bind(user.user_id)
            .bind(pid)
            .fetch_all(&ctx.state.pool)
            .await?
        }
        (None, Some(cid)) => {
            sqlx::query_as::<_, WorkflowTaskRow>(
                "SELECT id, user_id, conversation_id, project_id, request_text, context_json,
                        goal, summary, plan_json, plan_version, status, cancel_requested,
                        pause_requested, revision, proposed_plan_json, proposed_revision,
                        replan_feedback, replan_error_json, replan_target_key, completed_at,
                        created_at, updated_at
                 FROM simmock_ai_workflow_tasks
                 WHERE user_id = $1 AND conversation_id = $2
                 ORDER BY updated_at DESC
                 LIMIT 50",
            )
            .bind(user.user_id)
            .bind(cid)
            .fetch_all(&ctx.state.pool)
            .await?
        }
        (None, None) => {
            sqlx::query_as::<_, WorkflowTaskRow>(
                "SELECT id, user_id, conversation_id, project_id, request_text, context_json,
                        goal, summary, plan_json, plan_version, status, cancel_requested,
                        pause_requested, revision, proposed_plan_json, proposed_revision,
                        replan_feedback, replan_error_json, replan_target_key, completed_at,
                        created_at, updated_at
                 FROM simmock_ai_workflow_tasks
                 WHERE user_id = $1
                 ORDER BY updated_at DESC
                 LIMIT 50",
            )
            .bind(user.user_id)
            .fetch_all(&ctx.state.pool)
            .await?
        }
    };

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(assemble_task_payload(&ctx.state.pool, &principal, &row).await?);
    }
    Ok(json_response(StatusCode::OK, &json!(out)))
}

/// `GET /api/ai/workflows/tasks/{task_id}`
pub async fn get_workflow_task(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let task = load_owned_task(&ctx.state.pool, task_id, &principal).await?;
    let full = assemble_task_payload(&ctx.state.pool, &principal, &task).await?;
    Ok(json_response(StatusCode::OK, &full))
}

async fn prepare_outline_action(
    ctx: &RequestContext,
    task_id: Uuid,
    require_feedback: bool,
) -> Result<(AuthPrincipal, OutlineActionRequest, WorkflowTaskRow), ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let body: OutlineActionRequest = ctx.parse_json()?;
    if require_feedback
        && body
            .feedback
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
    {
        return Err(ServerError::validation_failed(
            "调整方案大纲必须填写反馈意见 (feedback)",
            "Revising outline requires non-empty `feedback`",
        ));
    }
    let task = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;
    if task.revision != body.revision {
        return Err(ServerError::conflict(
            "工作流任务版本已变更 (revision mismatch)，请刷新后重试",
            "Workflow task revision mismatch; refresh and try again",
        ));
    }
    if task.status != "awaiting_outline" {
        return Err(ServerError::conflict(
            if require_feedback {
                "仅 awaiting_outline 状态可修订大纲"
            } else {
                "当前状态不允许确认方案大纲"
            },
            if require_feedback {
                "Only `awaiting_outline` tasks can revise outline"
            } else {
                "Task is not awaiting outline confirmation"
            },
        ));
    }
    Ok((principal, body, task))
}

fn task_selected_config_id(task: &WorkflowTaskRow) -> Option<Uuid> {
    task.plan_json
        .get("selected_config_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
}

fn task_locale(task: &WorkflowTaskRow) -> Option<String> {
    task.plan_json
        .get("locale")
        .and_then(Value::as_str)
        .map(str::to_string)
}

async fn resolve_task_planner_config(
    ctx: &RequestContext,
    principal: &AuthPrincipal,
    task: &WorkflowTaskRow,
    override_config_id: Option<Uuid>,
) -> Result<crate::ai::provider::AiConfigRow, ServerError> {
    let selected = override_config_id.or_else(|| task_selected_config_id(task));
    planner::resolve_planner_config(&ctx.state, principal, selected, task.conversation_id).await
}

fn build_task_outline(task: &WorkflowTaskRow) -> Value {
    if let Some(outline) = task
        .plan_json
        .get("outline")
        .filter(|value| value.is_object())
    {
        return outline.clone();
    }
    let steps = task
        .plan_json
        .get("steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    json!({
        "goal": task.goal,
        "summary": task.summary,
        "can_auto_steps": steps.iter().map(|step| json!({
            "title": step.get("title").and_then(Value::as_str).unwrap_or("执行步骤"),
            "description": step.get("preview").and_then(Value::as_str).unwrap_or(""),
            "tool_hint": step.get("tool_name").cloned().unwrap_or(Value::Null)
        })).collect::<Vec<_>>(),
        "manual_checkpoints": [],
        "assumptions": [],
        "questions": []
    })
}

async fn execute_confirm_outline(
    ctx: &RequestContext,
    task_id: Uuid,
    principal: &AuthPrincipal,
    body: &OutlineActionRequest,
    task_snapshot: &WorkflowTaskRow,
    sse: Option<&SseFrameSender>,
) -> Result<Value, ServerError> {
    if is_explicit_plan_task(task_snapshot) {
        let mut tx = ctx.state.pool.begin().await?;
        let task = lock_task_for_update(&mut tx, task_id).await?;
        if task.revision != body.revision {
            return Err(ServerError::conflict(
                "工作流任务版本已变更 (revision mismatch)，请刷新后重试",
                "Workflow task revision mismatch; refresh and try again",
            ));
        }
        if task.status != "awaiting_outline" {
            return Err(ServerError::conflict(
                "当前状态不允许确认方案大纲",
                "Task is not awaiting outline confirmation",
            ));
        }
        let clarifications: Vec<ClarificationItem> = task
            .plan_json
            .get("clarifications")
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default();
        let has_unresolved = clarifications.iter().any(|c| c.required && !c.answered);
        let next_status = if has_unresolved {
            "needs_clarification"
        } else {
            "awaiting_approval"
        };
        let mut plan_json = task.plan_json.clone();
        if let Some(feedback) = body
            .feedback
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some(history) = plan_json
                .pointer_mut("/outline/user_feedback_history")
                .and_then(Value::as_array_mut)
            {
                history.push(Value::String(feedback.to_string()));
            }
        }
        let updated = sqlx::query_as::<_, WorkflowTaskRow>(
            "UPDATE simmock_ai_workflow_tasks
             SET status = $2, plan_json = $3, revision = revision + 1, updated_at = NOW()
             WHERE id = $1
             RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                       goal, summary, plan_json, plan_version, status, cancel_requested,
                       pause_requested, revision, proposed_plan_json, proposed_revision,
                       replan_feedback, replan_error_json, replan_target_key, completed_at,
                       created_at, updated_at",
        )
        .bind(task_id)
        .bind(next_status)
        .bind(&plan_json)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        if let Some(sender) = sse {
            let _ = sender
                .send_event(
                    "progress",
                    &json!({
                        "stage": "outline_confirmed",
                        "message": "大纲已编译为可执行步骤",
                        "attempt": 1
                    }),
                )
                .await;
        }
        return assemble_task_payload(&ctx.state.pool, principal, &updated).await;
    }

    let cfg =
        resolve_task_planner_config(ctx, principal, task_snapshot, body.selected_config_id).await?;
    let outline = build_task_outline(task_snapshot);
    let locale = body.locale.clone().or_else(|| task_locale(task_snapshot));
    let result = planner::compile_outline_with_llm(
        &ctx.state,
        principal,
        &cfg,
        task_snapshot.project_id,
        task_snapshot.conversation_id,
        &outline,
        body.feedback.as_deref(),
        locale.as_deref(),
        sse,
    )
    .await?;
    if !result.steps.is_empty() {
        validate_step_dag(&result.steps)?;
    }
    let enriched = enriched_steps_json(&result.steps, &result.step_meta);
    let has_unresolved = result
        .clarifications
        .iter()
        .any(|c| c.required && !c.answered);
    let next_status = if has_unresolved {
        "needs_clarification"
    } else {
        "awaiting_approval"
    };
    let mut tx = ctx.state.pool.begin().await?;
    let task = lock_task_for_update(&mut tx, task_id).await?;
    if task.revision != body.revision {
        return Err(ServerError::conflict(
            "工作流任务版本已变更 (revision mismatch)，请刷新后重试",
            "Workflow task revision mismatch; refresh and try again",
        ));
    }
    if task.status != "awaiting_outline" {
        return Err(ServerError::conflict(
            "当前状态不允许确认方案大纲",
            "Task is not awaiting outline confirmation",
        ));
    }
    let mut plan_json = task.plan_json.clone();
    if let Some(obj) = plan_json.as_object_mut() {
        obj.insert("goal".into(), json!(result.goal));
        obj.insert("summary".into(), json!(result.summary));
        obj.insert("outline".into(), result.outline.clone());
        obj.insert("clarifications".into(), json!(result.clarifications));
        obj.insert("steps".into(), Value::Array(enriched));
        obj.insert("permission_denied".into(), json!(result.permission_denied));
        obj.insert("permission_message".into(), json!(result.permission_message));
        if let Some(locale) = &locale {
            obj.insert("locale".into(), json!(locale));
        }
        if let Some(cid) = body.selected_config_id {
            obj.insert("selected_config_id".into(), json!(cid));
        }
    }
    sqlx::query("DELETE FROM simmock_ai_workflow_steps WHERE task_id = $1")
        .bind(task_id)
        .execute(&mut *tx)
        .await?;
    insert_plan_steps(&mut tx, task_id, &result.steps).await?;
    let summary = truncate_chars(&result.summary, 2000);
    let goal = truncate_chars(&result.goal, 1000);
    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET goal = $2, summary = $3, plan_json = $4, status = $5,
             revision = revision + 1, updated_at = NOW()
         WHERE id = $1
         RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                   goal, summary, plan_json, plan_version, status, cancel_requested,
                   pause_requested, revision, proposed_plan_json, proposed_revision,
                   replan_feedback, replan_error_json, replan_target_key, completed_at,
                   created_at, updated_at",
    )
    .bind(task_id)
    .bind(&goal)
    .bind(&summary)
    .bind(&plan_json)
    .bind(next_status)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    if let Some(sender) = sse {
        let _ = sender
            .send_event(
                "progress",
                &json!({
                    "stage": "outline_confirmed",
                    "message": "大纲已编译为可执行步骤",
                    "attempt": 1
                }),
            )
            .await;
    }
    assemble_task_payload(&ctx.state.pool, principal, &updated).await
}

/// `POST /api/ai/workflows/tasks/{task_id}/outline/confirm`
pub async fn confirm_outline(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let (principal, body, task) = prepare_outline_action(ctx, task_id, false).await?;
    let owned_ctx = ctx.clone();
    let full = tokio::spawn(async move {
        execute_confirm_outline(&owned_ctx, task_id, &principal, &body, &task, None).await
    })
    .await
    .map_err(|_| ServerError::internal_error())??;
    Ok(json_response(StatusCode::OK, &full))
}

pub async fn confirm_outline_stream_box(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<crate::gateway::BoxBody>, ServerError> {
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let (principal, body, task) = prepare_outline_action(ctx, task_id, false).await?;
    let owned_ctx = ctx.clone();
    Ok(spawn_sse_stream(move |tx| async move {
        let started_at = Instant::now();
        match execute_confirm_outline(&owned_ctx, task_id, &principal, &body, &task, Some(&tx))
            .await
        {
            Ok(full) => {
                let elapsed_ms = u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
                tracing::info!(
                    request_id = %owned_ctx.request_id,
                    elapsed_ms,
                    "AI workflow SSE stream completed"
                );
                let _ = tx.send_event("done", &full).await;
            }
            Err(err) => {
                let elapsed_ms = u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
                tracing::warn!(
                    request_id = %owned_ctx.request_id,
                    code = %err.code,
                    status = err.status.as_u16(),
                    elapsed_ms,
                    message_zh = %err.message_zh,
                    "AI workflow SSE stream failed"
                );
                let _ = tx.send_event("error", &stream_error_event(&err)).await;
            }
        }
    }))
}

/// `POST /api/ai/workflows/tasks/{task_id}/outline/confirm/stream`
pub async fn confirm_outline_stream(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let resp = confirm_outline_stream_box(ctx, task_id_raw).await?;
    Ok(collect_box_body_to_full(resp).await)
}
async fn execute_revise_outline(
    ctx: &RequestContext,
    task_id: Uuid,
    principal: &AuthPrincipal,
    body: &OutlineActionRequest,
    task_snapshot: &WorkflowTaskRow,
    sse: Option<&SseFrameSender>,
) -> Result<Value, ServerError> {
    let feedback = body.feedback.as_deref().unwrap_or("").trim().to_string();
    if feedback.is_empty() {
        return Err(ServerError::validation_failed(
            "调整方案大纲必须填写反馈意见 (feedback)",
            "Revising outline requires non-empty `feedback`",
        ));
    }
    if is_explicit_plan_task(task_snapshot) {
        let mut tx = ctx.state.pool.begin().await?;
        let task = lock_task_for_update(&mut tx, task_id).await?;
        if task.revision != body.revision {
            return Err(ServerError::conflict(
                "工作流任务版本已变更 (revision mismatch)",
                "Workflow task revision mismatch",
            ));
        }
        if task.status != "awaiting_outline" {
            return Err(ServerError::conflict(
                "仅 awaiting_outline 状态可修订大纲",
                "Only `awaiting_outline` tasks can revise outline",
            ));
        }
        let mut plan_val = task.plan_json.clone();
        if let Some(history) = plan_val
            .pointer_mut("/outline/user_feedback_history")
            .and_then(Value::as_array_mut)
        {
            history.push(Value::String(feedback.clone()));
        }
        let new_summary = truncate_chars(&format!("{} (Revised: {feedback})", task.summary), 2000);
        if let Some(obj) = plan_val.as_object_mut() {
            obj.insert("summary".into(), Value::String(new_summary.clone()));
        }
        let updated = sqlx::query_as::<_, WorkflowTaskRow>(
            "UPDATE simmock_ai_workflow_tasks
             SET summary = $2, plan_json = $3, revision = revision + 1, updated_at = NOW()
             WHERE id = $1
             RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                       goal, summary, plan_json, plan_version, status, cancel_requested,
                       pause_requested, revision, proposed_plan_json, proposed_revision,
                       replan_feedback, replan_error_json, replan_target_key, completed_at,
                       created_at, updated_at",
        )
        .bind(task_id)
        .bind(&new_summary)
        .bind(&plan_val)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        if let Some(sender) = sse {
            let _ = sender
                .send_event(
                    "progress",
                    &json!({
                        "stage": "outline_revised",
                        "message": "已根据意见修订方案大纲",
                        "attempt": 1
                    }),
                )
                .await;
        }
        return assemble_task_payload(&ctx.state.pool, principal, &updated).await;
    }

    let cfg =
        resolve_task_planner_config(ctx, principal, task_snapshot, body.selected_config_id).await?;
    let current_outline = build_task_outline(task_snapshot);
    let history: Vec<String> = current_outline
        .get("user_feedback_history")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let locale = body.locale.clone().or_else(|| task_locale(task_snapshot));
    let revised = planner::revise_outline_with_llm(
        &ctx.state,
        principal,
        &cfg,
        task_snapshot.project_id,
        task_snapshot.conversation_id,
        &current_outline,
        &feedback,
        &history,
        locale.as_deref(),
        sse,
    )
    .await?;
    let revised_summary = revised
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_chars(s, 2000));
    let revised_goal = revised
        .get("goal")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_chars(s, 1000));

    let mut tx = ctx.state.pool.begin().await?;
    let task = lock_task_for_update(&mut tx, task_id).await?;
    if task.revision != body.revision {
        return Err(ServerError::conflict(
            "工作流任务版本已变更 (revision mismatch)",
            "Workflow task revision mismatch",
        ));
    }
    if task.status != "awaiting_outline" {
        return Err(ServerError::conflict(
            "仅 awaiting_outline 状态可修订大纲",
            "Only `awaiting_outline` tasks can revise outline",
        ));
    }
    let mut plan_val = task.plan_json.clone();
    if let Some(obj) = plan_val.as_object_mut() {
        obj.insert("outline".into(), revised.clone());
        if let Some(summary) = &revised_summary {
            obj.insert("summary".into(), json!(summary));
        }
        if let Some(goal) = &revised_goal {
            obj.insert("goal".into(), json!(goal));
        }
        if let Some(locale) = &locale {
            obj.insert("locale".into(), json!(locale));
        }
        if let Some(cid) = body.selected_config_id {
            obj.insert("selected_config_id".into(), json!(cid));
        }
    }
    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET summary = COALESCE($2, summary), goal = COALESCE($3, goal),
             plan_json = $4, revision = revision + 1, updated_at = NOW()
         WHERE id = $1
         RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                   goal, summary, plan_json, plan_version, status, cancel_requested,
                   pause_requested, revision, proposed_plan_json, proposed_revision,
                   replan_feedback, replan_error_json, replan_target_key, completed_at,
                   created_at, updated_at",
    )
    .bind(task_id)
    .bind(&revised_summary)
    .bind(&revised_goal)
    .bind(&plan_val)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    if let Some(sender) = sse {
        let _ = sender
            .send_event(
                "progress",
                &json!({
                    "stage": "outline_revised",
                    "message": "已根据意见修订方案大纲",
                    "attempt": 1
                }),
            )
            .await;
    }
    assemble_task_payload(&ctx.state.pool, principal, &updated).await
}

/// `POST /api/ai/workflows/tasks/{task_id}/outline/revise`
pub async fn revise_outline(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let (principal, body, task) = prepare_outline_action(ctx, task_id, true).await?;
    let owned_ctx = ctx.clone();
    let full = tokio::spawn(async move {
        execute_revise_outline(&owned_ctx, task_id, &principal, &body, &task, None).await
    })
    .await
    .map_err(|_| ServerError::internal_error())??;
    Ok(json_response(StatusCode::OK, &full))
}

pub async fn revise_outline_stream_box(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<crate::gateway::BoxBody>, ServerError> {
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let (principal, body, task) = prepare_outline_action(ctx, task_id, true).await?;
    let owned_ctx = ctx.clone();
    Ok(spawn_sse_stream(move |tx| async move {
        let started_at = Instant::now();
        match execute_revise_outline(&owned_ctx, task_id, &principal, &body, &task, Some(&tx))
            .await
        {
            Ok(full) => {
                let elapsed_ms = u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
                tracing::info!(
                    request_id = %owned_ctx.request_id,
                    elapsed_ms,
                    "AI workflow SSE stream completed"
                );
                let _ = tx.send_event("done", &full).await;
            }
            Err(err) => {
                let elapsed_ms = u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
                tracing::warn!(
                    request_id = %owned_ctx.request_id,
                    code = %err.code,
                    status = err.status.as_u16(),
                    elapsed_ms,
                    message_zh = %err.message_zh,
                    "AI workflow SSE stream failed"
                );
                let _ = tx.send_event("error", &stream_error_event(&err)).await;
            }
        }
    }))
}

/// `POST /api/ai/workflows/tasks/{task_id}/outline/revise/stream`
pub async fn revise_outline_stream(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let resp = revise_outline_stream_box(ctx, task_id_raw).await?;
    Ok(collect_box_body_to_full(resp).await)
}

/// `PUT /api/ai/workflows/tasks/{task_id}/plan` — full plan replacement with optimistic `revision`.
pub async fn replace_task_plan(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let owned_task = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;
    let body: ReplacePlanRequest = ctx.parse_json()?;
    if let Some(ref g) = body.goal {
        validate_max_chars(g.trim(), 1000, "计划目标 (goal)", "Plan goal")?;
    }
    if let Some(ref s) = body.summary {
        validate_max_chars(s.trim(), 2000, "计划摘要 (summary)", "Plan summary")?;
    }
    validate_step_dag(&body.steps)?;
    authorize_steps_project_access(
        &ctx.state.pool,
        &principal,
        owned_task.project_id,
        &body.steps,
        ProjectRole::Member,
    )
    .await?;

    let mut tx = ctx.state.pool.begin().await?;
    let task = sqlx::query_as::<_, WorkflowTaskRow>(
        "SELECT id, user_id, conversation_id, project_id, request_text, context_json,
                goal, summary, plan_json, plan_version, status, cancel_requested,
                pause_requested, revision, proposed_plan_json, proposed_revision,
                replan_feedback, replan_error_json, replan_target_key, completed_at,
                created_at, updated_at
         FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;

    if task.revision != body.revision {
        return Err(ServerError::conflict(
            "计划版本号已过期 (revision mismatch)，拒绝覆写",
            "Plan revision mismatch; optimistic concurrency rejected",
        ));
    }

    if !matches!(
        task.status.as_str(),
        "awaiting_outline"
            | "needs_clarification"
            | "awaiting_approval"
            | "queued"
            | "paused"
            | "failed"
    ) {
        return Err(ServerError::conflict(
            "当前任务状态不允许全量替换计划（运行中、已完成、已取消、待核对或重规划中请改用对应流程）",
            "Task status does not allow full plan replacement",
        ));
    }

    let protected_steps: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_ai_workflow_steps
         WHERE task_id = $1 AND status IN ('completed', 'ambiguous', 'running')",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    if protected_steps > 0 {
        return Err(ServerError::conflict(
            "当前计划中存在已成功、运行中或待核对步骤，拒绝直接替换计划；请先核对/撤回或使用 Replan",
            "Cannot replace plan while completed, running, or ambiguous steps exist; use replan or reconcile/undo first",
        ));
    }

    let mut new_plan = task.plan_json.clone();
    if let Some(obj) = new_plan.as_object_mut() {
        if let Some(ref g) = body.goal {
            obj.insert("goal".into(), Value::String(g.trim().to_string()));
        }
        if let Some(ref s) = body.summary {
            obj.insert("summary".into(), Value::String(s.trim().to_string()));
        }
        obj.insert("steps".into(), json!(body.steps));
    }

    let next_version = task.plan_version + 1;
    let next_rev = task.revision + 1;

    sqlx::query("DELETE FROM simmock_ai_workflow_steps WHERE task_id = $1")
        .bind(task_id)
        .execute(&mut *tx)
        .await?;

    for step in &body.steps {
        let idem = format!("wf:{}:v{}:{}", task_id, next_version, step.step_key);
        let body_text = step
            .input
            .get("response_body")
            .and_then(Value::as_str)
            .map(str::to_string);
        let status = if step.tool_name == "workflow.manual_checkpoint" {
            "pending"
        } else {
            "awaiting_approval"
        };
        sqlx::query(
            r#"
            INSERT INTO simmock_ai_workflow_steps (
                task_id, step_key, tool_name, input_json, dependency_keys,
                status, idempotency_key, body_text
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            "#,
        )
        .bind(task_id)
        .bind(&step.step_key)
        .bind(&step.tool_name)
        .bind(&step.input)
        .bind(json!(step.depends_on))
        .bind(status)
        .bind(&idem)
        .bind(body_text)
        .execute(&mut *tx)
        .await?;
    }

    sqlx::query(
        "INSERT INTO simmock_ai_workflow_plan_history (task_id, plan_version, revision, plan_json, reason)
         VALUES ($1, $2, $3, $4, 'manual_plan_replace')",
    )
    .bind(task_id)
    .bind(next_version)
    .bind(next_rev)
    .bind(&new_plan)
    .execute(&mut *tx)
    .await?;

    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET goal = COALESCE($2, goal), summary = COALESCE($3, summary),
             plan_json = $4, plan_version = $5, revision = $6,
             status = 'awaiting_approval', updated_at = NOW()
         WHERE id = $1
         RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                   goal, summary, plan_json, plan_version, status, cancel_requested,
                   pause_requested, revision, proposed_plan_json, proposed_revision,
                   replan_feedback, replan_error_json, replan_target_key, completed_at,
                   created_at, updated_at",
    )
    .bind(task_id)
    .bind(body.goal.as_deref().map(str::trim))
    .bind(body.summary.as_deref().map(str::trim))
    .bind(&new_plan)
    .bind(next_version)
    .bind(next_rev)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
}

/// `POST /api/ai/workflows/tasks/{task_id}/clarifications`
pub async fn answer_clarifications(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let _ = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;
    let body: AnswerClarificationsRequest = ctx.parse_json()?;

    let mut tx = ctx.state.pool.begin().await?;
    let task = sqlx::query_as::<_, WorkflowTaskRow>(
        "SELECT id, user_id, conversation_id, project_id, request_text, context_json,
                goal, summary, plan_json, plan_version, status, cancel_requested,
                pause_requested, revision, proposed_plan_json, proposed_revision,
                replan_feedback, replan_error_json, replan_target_key, completed_at,
                created_at, updated_at
         FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;

    if let Some(expected_rev) = body.revision {
        if task.revision != expected_rev {
            return Err(ServerError::conflict(
                "工作流任务版本已变更 (revision mismatch)",
                "Workflow task revision mismatch",
            ));
        }
    }

    let mut plan_val = task.plan_json.clone();
    let mut clars: Vec<ClarificationItem> = plan_val
        .get("clarifications")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();

    for c in &mut clars {
        if let Some(ans) = body.answers.get(&c.key) {
            c.answered = true;
            c.answer = Some(ans.clone());
            if let (Some(step_key), Some(field_path)) = (&c.step_id, &c.field_path) {
                let cur_in: Option<(Value,)> = sqlx::query_as(
                    "SELECT input_json FROM simmock_ai_workflow_steps WHERE task_id = $1 AND step_key = $2 FOR UPDATE",
                )
                .bind(task_id)
                .bind(step_key)
                .fetch_optional(&mut *tx)
                .await?;
                if let Some((mut in_json,)) = cur_in {
                    if let Some(obj) = in_json.as_object_mut() {
                        obj.insert(field_path.clone(), ans.clone());
                    }
                    sqlx::query(
                        "UPDATE simmock_ai_workflow_steps
                         SET input_json = $3, approval_digest = NULL, approved_at = NULL,
                             status = 'awaiting_approval', updated_at = NOW()
                         WHERE task_id = $1 AND step_key = $2",
                    )
                    .bind(task_id)
                    .bind(step_key)
                    .bind(in_json)
                    .execute(&mut *tx)
                    .await?;
                }
            }
        }
    }

    let still_missing = clars.iter().any(|c| c.required && !c.answered);
    let next_status = if still_missing {
        "needs_clarification"
    } else if task.status == "needs_clarification" {
        "awaiting_approval"
    } else {
        task.status.as_str()
    };

    if let Some(obj) = plan_val.as_object_mut() {
        obj.insert("clarifications".into(), json!(clars));
    }

    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET plan_json = $2, status = $3, revision = revision + 1, updated_at = NOW()
         WHERE id = $1
         RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                   goal, summary, plan_json, plan_version, status, cancel_requested,
                   pause_requested, revision, proposed_plan_json, proposed_revision,
                   replan_feedback, replan_error_json, replan_target_key, completed_at,
                   created_at, updated_at",
    )
    .bind(task_id)
    .bind(&plan_val)
    .bind(next_status)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
}

/// `PATCH /api/ai/workflows/tasks/{task_id}/steps/{step_key}/input`
pub async fn patch_step_input(
    ctx: &RequestContext,
    task_id_raw: &str,
    step_key_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let _ = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;
    let body: PatchStepInputRequest = ctx.parse_json()?;

    let mut tx = ctx.state.pool.begin().await?;
    let task = sqlx::query_as::<_, WorkflowTaskRow>(
        "SELECT id, user_id, conversation_id, project_id, request_text, context_json,
                goal, summary, plan_json, plan_version, status, cancel_requested,
                pause_requested, revision, proposed_plan_json, proposed_revision,
                replan_feedback, replan_error_json, replan_target_key, completed_at,
                created_at, updated_at
         FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;

    if task.revision != body.revision {
        return Err(ServerError::conflict(
            "工作流版本不匹配 (revision mismatch)",
            "Workflow task revision mismatch",
        ));
    }

    let step = sqlx::query_as::<_, WorkflowStepRow>(
        "SELECT id, task_id, step_key, tool_name, input_json, dependency_keys, status,
                TRIM(approval_digest) AS approval_digest, approved_at, output_json,
                error_code, error_detail, attempts, idempotency_key,
                TRIM(impact_digest) AS impact_digest, body_text, started_at, finished_at,
                created_at, updated_at
         FROM simmock_ai_workflow_steps
         WHERE task_id = $1 AND step_key = $2 FOR UPDATE",
    )
    .bind(task_id)
    .bind(step_key_raw.trim())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("工作流步骤不存在", "Workflow step not found"))?;

    if step.status == "completed" || step.status == "running" {
        return Err(ServerError::conflict(
            "已完成或执行中的步骤不允许直接修改输入",
            "Cannot patch input of a running or completed step",
        ));
    }

    let mut merged = step.input_json.as_object().cloned().unwrap_or_default();
    for (k, v) in body.input {
        merged.insert(k, v);
    }
    let merged_val = Value::Object(merged);
    if let Some(pid) =
        resolve_step_project_id(&ctx.state.pool, task.project_id, &merged_val).await?
    {
        let proj = resolve_project(&ctx.state.pool, &pid.to_string()).await?;
        authorize_project_access(&ctx.state.pool, &principal, &proj, ProjectRole::Member).await?;
    }
    let body_text = merged_val
        .get("response_body")
        .and_then(Value::as_str)
        .map(str::to_string);

    // Modifying step input ALWAYS clears prior approval_digest and resets status to awaiting_approval.
    sqlx::query(
        "UPDATE simmock_ai_workflow_steps
         SET input_json = $2, body_text = $3, approval_digest = NULL, approved_at = NULL,
             status = 'awaiting_approval', updated_at = NOW()
         WHERE id = $1",
    )
    .bind(step.id)
    .bind(&merged_val)
    .bind(body_text)
    .execute(&mut *tx)
    .await?;

    let steps_after = sqlx::query_as::<_, WorkflowStepRow>(
        "SELECT id, task_id, step_key, tool_name, input_json, dependency_keys, status,
                TRIM(approval_digest) AS approval_digest, approved_at, output_json,
                error_code, error_detail, attempts, idempotency_key,
                TRIM(impact_digest) AS impact_digest, body_text, started_at, finished_at,
                created_at, updated_at
         FROM simmock_ai_workflow_steps
         WHERE task_id = $1
         ORDER BY created_at ASC, step_key ASC
         FOR UPDATE",
    )
    .bind(task_id)
    .fetch_all(&mut *tx)
    .await?;
    let next_task_status = if task.status == "queued" && !has_ready_runnable_step(&steps_after) {
        "awaiting_approval"
    } else {
        task.status.as_str()
    };

    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET revision = revision + 1, status = $2, updated_at = NOW()
         WHERE id = $1
         RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                   goal, summary, plan_json, plan_version, status, cancel_requested,
                   pause_requested, revision, proposed_plan_json, proposed_revision,
                   replan_feedback, replan_error_json, replan_target_key, completed_at,
                   created_at, updated_at",
    )
    .bind(task_id)
    .bind(next_task_status)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
}

/// `GET /api/ai/workflows/tasks/{task_id}/steps/{step_key}/body`
pub async fn get_step_body(
    ctx: &RequestContext,
    task_id_raw: &str,
    step_key_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let _ = load_owned_task(&ctx.state.pool, task_id, &principal).await?;

    let row: Option<(Option<String>, Value)> = sqlx::query_as(
        "SELECT body_text, input_json FROM simmock_ai_workflow_steps WHERE task_id = $1 AND step_key = $2",
    )
    .bind(task_id)
    .bind(step_key_raw.trim())
    .fetch_optional(&ctx.state.pool)
    .await?;
    let Some((body_text, input_json)) = row else {
        return Err(ServerError::not_found("工作流步骤不存在", "Workflow step not found"));
    };

    let text = body_text.unwrap_or_else(|| {
        input_json
            .get("response_body")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| input_json.to_string())
    });

    Ok(json_response(
        StatusCode::OK,
        &json!({ "body": text, "truncated": false }),
    ))
}

fn resolve_step_input_for_approval(
    input: &Value,
    outputs_by_key: &HashMap<String, Value>,
) -> Result<Value, ServerError> {
    match resolve_step_refs(input, outputs_by_key) {
        Ok(val) if !contains_unresolved_ref(&val) => Ok(val),
        Err(err) if err.code == "server.validation_failed" => Err(ServerError::validation_failed(
            format!(
                "{}（前置步骤已完成但未产出该字段，常见原因是前置步骤仅代填了表单未落库；请点击「说明问题」重排，或手动保存后修改此步骤参数）",
                err.message_zh
            ),
            format!(
                "{} (Predecessor step completed without emitting this field, e.g. form prefill only; report a problem to replan or edit this step's parameter manually.)",
                err.message_en
            ),
        )),
        _ => Err(ServerError::conflict(
            "步骤参数包含未解析的 $ref 引用，请先执行前置依赖步骤后再审批",
            "Step input contains unresolved $ref placeholder; execute prerequisite steps before approving",
        )),
    }
}

/// `POST /api/ai/workflows/tasks/{task_id}/steps/{step_key}/grant`
pub async fn grant_workflow_step(
    ctx: &RequestContext,
    task_id_raw: &str,
    step_key_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let task = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;

    let all_steps = sqlx::query_as::<_, WorkflowStepRow>(
        "SELECT id, task_id, step_key, tool_name, input_json, dependency_keys, status,
                TRIM(approval_digest) AS approval_digest, approved_at, output_json,
                error_code, error_detail, attempts, idempotency_key,
                TRIM(impact_digest) AS impact_digest, body_text, started_at, finished_at,
                created_at, updated_at
         FROM simmock_ai_workflow_steps
         WHERE task_id = $1
         ORDER BY created_at ASC, step_key ASC",
    )
    .bind(task_id)
    .fetch_all(&ctx.state.pool)
    .await?;

    let mut outputs_by_key: HashMap<String, Value> = HashMap::new();
    for s in &all_steps {
        if s.status == "completed" {
            if let Some(ref out) = s.output_json {
                outputs_by_key.insert(s.step_key.clone(), out.clone());
            }
        }
    }

    let step = all_steps
        .into_iter()
        .find(|s| s.step_key == step_key_raw.trim())
        .ok_or_else(|| ServerError::not_found("工作流步骤不存在", "Workflow step not found"))?;

    if is_delete_tool(&step.tool_name) {
        return Err(ServerError::validation_failed(
            "删除类步骤属于 per_action 严格审批，不允许预授权",
            "Delete steps require per_action approval and cannot be session-granted",
        ));
    }

    let resolved_input = resolve_step_input_for_approval(&step.input_json, &outputs_by_key)?;

    let effective_pid = check_step_permissions_resolved(
        &ctx.state.pool,
        &principal,
        task.project_id,
        &step.tool_name,
        Some(&resolved_input),
    )
    .await?;
    if let Some(cid) = task.conversation_id {
        let action = crate::ai::workflow::tool_required_permission_action(&step.tool_name);
        if matches!(action, "create" | "update") {
            let grant_project_id = effective_pid.or(task.project_id);
            let scope_key = crate::ai::actions::compute_grant_scope_key(
                user.user_id,
                cid,
                grant_project_id,
                &step.tool_name,
                action,
            );
            sqlx::query(
                "INSERT INTO simmock_ai_capability_grants (
                    user_id, conversation_id, project_id, capability, action, scope_key
                )
                VALUES ($1, $2, $3, $4, $5, $6)
                ON CONFLICT (scope_key) DO NOTHING",
            )
            .bind(user.user_id)
            .bind(cid)
            .bind(grant_project_id)
            .bind(&step.tool_name)
            .bind(action)
            .bind(&scope_key)
            .execute(&ctx.state.pool)
            .await?;
        }
    }

    let full = assemble_task_payload(&ctx.state.pool, &principal, &task).await?;
    Ok(json_response(StatusCode::OK, &full))
}

/// `POST /api/ai/workflows/tasks/{task_id}/steps/{step_key}/approve` — 4-digest approval binding.
pub async fn approve_workflow_step(
    ctx: &RequestContext,
    task_id_raw: &str,
    step_key_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let _ = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;
    let body: ApproveStepRequest = if ctx.body.is_empty() {
        ApproveStepRequest {
            digest: None,
            input: None,
            revision: None,
        }
    } else {
        ctx.parse_json()?
    };

    let mut tx = ctx.state.pool.begin().await?;
    let task = sqlx::query_as::<_, WorkflowTaskRow>(
        "SELECT id, user_id, conversation_id, project_id, request_text, context_json,
                goal, summary, plan_json, plan_version, status, cancel_requested,
                pause_requested, revision, proposed_plan_json, proposed_revision,
                replan_feedback, replan_error_json, replan_target_key, completed_at,
                created_at, updated_at
         FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;

    if let Some(expected_rev) = body.revision {
        if task.revision != expected_rev {
            return Err(ServerError::conflict(
                "任务版本不匹配 (revision mismatch)",
                "Workflow task revision mismatch",
            ));
        }
    }
    if !matches!(
        task.status.as_str(),
        "awaiting_approval" | "queued" | "running" | "failed" | "paused"
    ) {
        return Err(ServerError::conflict(
            "当前任务状态不允许直接审批步骤（需先完成大纲确认、必填澄清或故障核对）",
            "Task status does not allow step approval",
        ));
    }

    let all_steps = sqlx::query_as::<_, WorkflowStepRow>(
        "SELECT id, task_id, step_key, tool_name, input_json, dependency_keys, status,
                TRIM(approval_digest) AS approval_digest, approved_at, output_json,
                error_code, error_detail, attempts, idempotency_key,
                TRIM(impact_digest) AS impact_digest, body_text, started_at, finished_at,
                created_at, updated_at
         FROM simmock_ai_workflow_steps
         WHERE task_id = $1
         ORDER BY created_at ASC, step_key ASC
         FOR UPDATE",
    )
    .bind(task_id)
    .fetch_all(&mut *tx)
    .await?;

    let mut outputs_by_key = HashMap::new();
    for s in &all_steps {
        if s.status == "completed" {
            if let Some(ref out) = s.output_json {
                outputs_by_key.insert(s.step_key.clone(), out.clone());
            }
        }
    }

    let mut steps_snapshot = all_steps.clone();
    let mut step = all_steps
        .into_iter()
        .find(|s| s.step_key == step_key_raw.trim())
        .ok_or_else(|| ServerError::not_found("工作流步骤不存在", "Workflow step not found"))?;

    if matches!(step.status.as_str(), "completed" | "running" | "ambiguous") {
        return Err(ServerError::conflict(
            "已成功、运行中或待核对的步骤不可重新审批",
            "Step status (completed/running/ambiguous) cannot be approved",
        ));
    }

    if let Some(extra_input) = body.input {
        let mut merged = step.input_json.as_object().cloned().unwrap_or_default();
        for (k, v) in extra_input {
            merged.insert(k, v);
        }
        step.input_json = Value::Object(merged);
        let next_body_text = step
            .input_json
            .get("response_body")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or(step.body_text.clone());
        step.body_text = next_body_text.clone();
        sqlx::query(
            "UPDATE simmock_ai_workflow_steps SET input_json = $2, body_text = $3, updated_at = NOW() WHERE id = $1",
        )
        .bind(step.id)
        .bind(&step.input_json)
        .bind(next_body_text)
        .execute(&mut *tx)
        .await?;
    }

    let resolved_input = resolve_step_input_for_approval(&step.input_json, &outputs_by_key)?;

    let step_pid = check_step_permissions_resolved(
        &ctx.state.pool,
        &principal,
        task.project_id,
        &step.tool_name,
        Some(&resolved_input),
    )
    .await?;

    let digests = compute_step_four_digests(
        &ctx.state.pool,
        &principal,
        step_pid,
        &step.tool_name,
        &resolved_input,
        task.revision,
    )
    .await?;

    if let Some(ref client_digest) = body.digest {
        let trimmed = client_digest.trim();
        if !trimmed.is_empty() && trimmed != digests.approval_digest {
            return Err(ServerError::conflict(
                "客户端提交的审批摘要与服务端最新状态不一致",
                "Submitted approval digest does not match current server state",
            ));
        }
    }

    sqlx::query(
        r#"
        INSERT INTO simmock_ai_workflow_approval_records (
            task_id, step_key, effect_ordinal, approval_digest,
            input_digest, preview_digest, target_snapshot_digest,
            permission_snapshot_digest, plan_revision, approved_by
        )
        VALUES ($1, $2, 0, $3, $4, $5, $6, $7, $8, $9)
        "#,
    )
    .bind(task.id)
    .bind(&step.step_key)
    .bind(&digests.approval_digest)
    .bind(&digests.input_digest)
    .bind(&digests.preview_digest)
    .bind(&digests.target_snapshot_digest)
    .bind(&digests.permission_snapshot_digest)
    .bind(task.revision)
    .bind(user.user_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE simmock_ai_workflow_steps
         SET status = 'approved', approval_digest = $2, approved_at = NOW(),
             impact_digest = $3, updated_at = NOW()
         WHERE id = $1",
    )
    .bind(step.id)
    .bind(&digests.approval_digest)
    .bind(&digests.target_snapshot_digest)
    .execute(&mut *tx)
    .await?;

    for item in &mut steps_snapshot {
        if item.id == step.id {
            item.status = "approved".to_string();
            item.approval_digest = Some(digests.approval_digest.clone());
        }
    }
    let updated_task = if matches!(task.status.as_str(), "awaiting_approval" | "failed")
        && has_ready_runnable_step(&steps_snapshot)
    {
        sqlx::query_as::<_, WorkflowTaskRow>(
            "UPDATE simmock_ai_workflow_tasks
             SET status = 'queued', updated_at = NOW()
             WHERE id = $1
             RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                       goal, summary, plan_json, plan_version, status, cancel_requested,
                       pause_requested, revision, proposed_plan_json, proposed_revision,
                       replan_feedback, replan_error_json, replan_target_key, completed_at,
                       created_at, updated_at",
        )
        .bind(task.id)
        .fetch_one(&mut *tx)
        .await?
    } else {
        task
    };

    tx.commit().await?;

    let mut full = assemble_task_payload(&ctx.state.pool, &principal, &updated_task).await?;
    if let Some(obj) = full.as_object_mut() {
        obj.insert("digests".into(), json!(digests));
    }
    Ok(json_response(StatusCode::OK, &full))
}

fn checkpoint_dependency_keys(step: &WorkflowStepRow) -> Vec<String> {
    serde_json::from_value::<Vec<String>>(step.dependency_keys.clone()).unwrap_or_default()
}

fn checkpoint_deps_satisfied(step: &WorkflowStepRow, satisfied: &HashSet<String>) -> bool {
    checkpoint_dependency_keys(step)
        .iter()
        .all(|dep| satisfied.contains(dep))
}

fn has_ready_runnable_step(steps: &[WorkflowStepRow]) -> bool {
    let satisfied: HashSet<String> = steps
        .iter()
        .filter(|s| matches!(s.status.as_str(), "completed" | "skipped"))
        .map(|s| s.step_key.clone())
        .collect();
    steps.iter().any(|s| {
        if !checkpoint_deps_satisfied(s, &satisfied) {
            return false;
        }
        if s.tool_name == "workflow.manual_checkpoint" {
            matches!(s.status.as_str(), "pending" | "approved" | "awaiting_approval")
        } else {
            matches!(s.status.as_str(), "approved" | "pending")
        }
    })
}

async fn activate_manual_checkpoint_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    task: &WorkflowTaskRow,
    step_id: Uuid,
    resolved_input: &Value,
) -> Result<WorkflowTaskRow, ServerError> {
    let project_id = effective_project_id(task.project_id, resolved_input);
    let title = resolved_input
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("人工确认")
        .to_string();
    let instruction = resolved_input
        .get("instruction")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| title.clone());
    let action_kind = resolved_input
        .get("action_kind")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "other".to_string());
    let resume_goal = resolved_input
        .get("resume_goal")
        .filter(|value| !value.is_null())
        .cloned()
        .unwrap_or(Value::Null);
    let skippable = resolved_input
        .get("skippable")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let output = json!({
        "project_id": project_id,
        "title": title,
        "instruction": instruction,
        "action_kind": action_kind,
        "resume_goal": resume_goal,
        "skippable": skippable
    });
    sqlx::query(
        "UPDATE simmock_ai_workflow_steps
         SET status = 'waiting_manual', output_json = $2, updated_at = NOW()
         WHERE id = $1",
    )
    .bind(step_id)
    .bind(&output)
    .execute(&mut **tx)
    .await?;
    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET status = 'awaiting_checkpoint', revision = revision + 1, updated_at = NOW()
         WHERE id = $1
         RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                   goal, summary, plan_json, plan_version, status, cancel_requested,
                   pause_requested, revision, proposed_plan_json, proposed_revision,
                   replan_feedback, replan_error_json, replan_target_key, completed_at,
                   created_at, updated_at",
    )
    .bind(task.id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(updated)
}

#[derive(Debug, Clone, Deserialize)]
struct CheckpointContinueRequest {
    revision: i32,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    selected_config_id: Option<Uuid>,
    #[serde(default)]
    locale: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct CheckpointSkipRequest {
    revision: i32,
    #[serde(default)]
    selected_config_id: Option<Uuid>,
    #[serde(default)]
    locale: Option<String>,
}

/// `POST /api/ai/workflows/tasks/{task_id}/run` — runs next ready approved step with scope lock & 4-digest recheck.
pub async fn run_workflow_step(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let task_meta = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;

    let mut tx = ctx.state.pool.begin().await?;
    if let Some(pid) = task_meta.project_id {
        crate::routers::lock_project_for_update(&mut *tx, pid).await?;
    }
    let task = sqlx::query_as::<_, WorkflowTaskRow>(
        "SELECT id, user_id, conversation_id, project_id, request_text, context_json,
                goal, summary, plan_json, plan_version, status, cancel_requested,
                pause_requested, revision, proposed_plan_json, proposed_revision,
                replan_feedback, replan_error_json, replan_target_key, completed_at,
                created_at, updated_at
         FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;

    if matches!(
        task.status.as_str(),
        "paused"
            | "cancelled"
            | "awaiting_reconciliation"
            | "replanning"
            | "completed"
            | "awaiting_checkpoint"
    ) || task.pause_requested
        || task.cancel_requested
    {
        return Err(ServerError::conflict(
            format!("当前任务状态 `{}` 不允许执行下一步", task.status),
            format!("Task status `{}` cannot run next step", task.status),
        ));
    }

    let steps = sqlx::query_as::<_, WorkflowStepRow>(
        "SELECT id, task_id, step_key, tool_name, input_json, dependency_keys, status,
                TRIM(approval_digest) AS approval_digest, approved_at, output_json,
                error_code, error_detail, attempts, idempotency_key,
                TRIM(impact_digest) AS impact_digest, body_text, started_at, finished_at,
                created_at, updated_at
         FROM simmock_ai_workflow_steps
         WHERE task_id = $1
         ORDER BY created_at ASC, step_key ASC
         FOR UPDATE",
    )
    .bind(task_id)
    .fetch_all(&mut *tx)
    .await?;

    let mut outputs_by_key = HashMap::new();
    let mut succeeded_keys = HashSet::new();
    for s in &steps {
        if matches!(s.status.as_str(), "completed" | "skipped") {
            succeeded_keys.insert(s.step_key.clone());
        }
        if s.status == "completed" {
            if let Some(ref out) = s.output_json {
                outputs_by_key.insert(s.step_key.clone(), out.clone());
            }
        }
    }

    if let Some(first_unfinished) = steps
        .iter()
        .find(|s| !matches!(s.status.as_str(), "completed" | "skipped"))
    {
        if first_unfinished.tool_name == "workflow.manual_checkpoint"
            && matches!(
                first_unfinished.status.as_str(),
                "pending" | "approved" | "awaiting_approval"
            )
            && checkpoint_deps_satisfied(first_unfinished, &succeeded_keys)
        {
            let resolved_input =
                resolve_step_refs(&first_unfinished.input_json, &outputs_by_key)?;
            let updated = activate_manual_checkpoint_tx(
                &mut tx,
                &task,
                first_unfinished.id,
                &resolved_input,
            )
            .await?;
            tx.commit().await?;
            let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
            return Ok(json_response(StatusCode::OK, &full));
        }
    }

    let next_step = steps
        .iter()
        .find(|s| {
            matches!(s.status.as_str(), "approved" | "pending")
                && checkpoint_deps_satisfied(s, &succeeded_keys)
        })
        .cloned()
        .ok_or_else(|| {
            ServerError::conflict(
                "当前没有可执行且已获批的就绪步骤",
                "No approved ready workflow step to execute",
            )
        })?;

    if next_step.tool_name == "workflow.manual_checkpoint" {
        let resolved_input = resolve_step_refs(&next_step.input_json, &outputs_by_key)?;
        let updated =
            activate_manual_checkpoint_tx(&mut tx, &task, next_step.id, &resolved_input).await?;
        tx.commit().await?;
        let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
        return Ok(json_response(StatusCode::OK, &full));
    }

    // Check explicit approval_digest presence & re-verify LIVE 4-digest binding BEFORE running!
    let stored_digest = next_step
        .approval_digest
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ServerError::forbidden(
                format!("步骤 `{}` 尚未通过审批，禁止执行", next_step.step_key),
                format!("Step `{}` has not been approved yet", next_step.step_key),
            )
        })?;

    let resolved_input = resolve_step_refs(&next_step.input_json, &outputs_by_key)?;
    let proj_id = check_step_permissions_resolved(
        &ctx.state.pool,
        &principal,
        task.project_id,
        &next_step.tool_name,
        Some(&resolved_input),
    )
    .await?;
    let live_digests = compute_step_four_digests(
        &ctx.state.pool,
        &principal,
        proj_id.or(task.project_id),
        &next_step.tool_name,
        &resolved_input,
        task.revision,
    )
    .await?;
    if let Err(err) = verify_approval_digest_match(stored_digest, &live_digests.approval_digest) {
        sqlx::query(
            "UPDATE simmock_ai_workflow_steps
             SET status = 'awaiting_approval', approval_digest = NULL, approved_at = NULL, updated_at = NOW()
             WHERE id = $1",
        )
        .bind(next_step.id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return Err(err);
    }

    // Acquire Effect Scope row lock cleanly.
    let scope_key = workflow_scope_key(proj_id.or(task.project_id));
    sqlx::query(
        "INSERT INTO simmock_ai_workflow_effect_scopes (user_id, effect_scope_key)
         VALUES ($1, $2)
         ON CONFLICT (user_id, effect_scope_key) DO NOTHING",
    )
    .bind(user.user_id)
    .bind(&scope_key)
    .execute(&mut *tx)
    .await?;

    let scope_row = sqlx::query_as::<_, EffectScopeRow>(
        "SELECT id, user_id, effect_scope_key, active_effect_id, epoch, state_version, updated_at
         FROM simmock_ai_workflow_effect_scopes
         WHERE user_id = $1 AND effect_scope_key = $2
         FOR UPDATE",
    )
    .bind(user.user_id)
    .bind(&scope_key)
    .fetch_one(&mut *tx)
    .await?;

    if scope_row.active_effect_id.is_some() {
        return Err(ServerError::conflict(
            "该作用域已有进行中或待核对的副作用，请先等待完成或执行 Reconcile",
            "Effect scope is busy with an active or ambiguous effect; reconcile before continuing",
        ));
    }

    // Check ambiguous/generation watermark.
    let prev_ambiguous: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_ai_workflow_effects
         WHERE task_id = $1 AND step_key = $2 AND state = 'ambiguous'
         LIMIT 1",
    )
    .bind(task.id)
    .bind(&next_step.step_key)
    .fetch_optional(&mut *tx)
    .await?;
    if prev_ambiguous.is_some() {
        return Err(ServerError::conflict(
            "该步骤存在未核对的 ambiguous 副作用，请先执行 reconcile",
            "Step has an unresolved ambiguous effect; reconcile first",
        ));
    }

    let next_generation: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(from_generation + 1), COALESCE(MAX(e.generation), 0))
         FROM (SELECT 1) AS dummy
         LEFT JOIN simmock_ai_workflow_effect_generations g
           ON g.task_id = $1 AND g.step_key = $2 AND g.effect_ordinal = 0
         LEFT JOIN simmock_ai_workflow_effects e
           ON e.task_id = $1 AND e.step_key = $2 AND e.effect_ordinal = 0",
    )
    .bind(task.id)
    .bind(&next_step.step_key)
    .fetch_one(&mut *tx)
    .await?;

    let approval_record_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_ai_workflow_approval_records
         WHERE task_id = $1 AND step_key = $2 AND approval_digest = $3
         ORDER BY approved_at DESC
         LIMIT 1",
    )
    .bind(task.id)
    .bind(&next_step.step_key)
    .bind(stored_digest)
    .fetch_optional(&mut *tx)
    .await?;

    if next_step.tool_name == "try_send" {
        let effect_identity = random_token_hex("eff_");
        let dispatch_owner = random_token_hex("own_");
        let effect_id: Uuid = sqlx::query_scalar(
            r#"
            INSERT INTO simmock_ai_workflow_effects (
                effect_identity, task_id, step_key, effect_ordinal, generation,
                tool_name, input_digest, state, attempt_no, scope_epoch,
                dispatch_owner_token, approval_record_id, effect_scope_key,
                user_id, conversation_id, dispatched_at
            )
            VALUES ($1, $2, $3, 0, $4, $5, $6, 'dispatched', $7, $8, $9, $10, $11, $12, $13, NOW())
            RETURNING id
            "#,
        )
        .bind(&effect_identity)
        .bind(task.id)
        .bind(&next_step.step_key)
        .bind(next_generation)
        .bind(&next_step.tool_name)
        .bind(&live_digests.input_digest)
        .bind(next_step.attempts + 1)
        .bind(scope_row.epoch)
        .bind(&dispatch_owner)
        .bind(approval_record_id)
        .bind(&scope_key)
        .bind(user.user_id)
        .bind(task.conversation_id)
        .fetch_one(&mut *tx)
        .await?;

        sqlx::query(
            "UPDATE simmock_ai_workflow_effect_scopes
             SET active_effect_id = $2, state_version = state_version + 1, updated_at = NOW()
             WHERE id = $1",
        )
        .bind(scope_row.id)
        .bind(effect_id)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "UPDATE simmock_ai_workflow_steps
             SET status = 'running', attempts = attempts + 1,
                 started_at = COALESCE(started_at, NOW()), updated_at = NOW()
             WHERE id = $1",
        )
        .bind(next_step.id)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        return Box::pin(complete_try_send_workflow_step(
            ctx,
            &principal,
            &task,
            &next_step,
            &resolved_input,
            proj_id,
            &live_digests,
            effect_id,
            &scope_row,
        ))
        .await;
    }

    let effect_identity = random_token_hex("eff_");
    let dispatch_owner = random_token_hex("own_");
    let effect_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO simmock_ai_workflow_effects (
            effect_identity, task_id, step_key, effect_ordinal, generation,
            tool_name, input_digest, state, attempt_no, scope_epoch,
            dispatch_owner_token, approval_record_id, effect_scope_key,
            user_id, conversation_id, dispatched_at
        )
        VALUES ($1, $2, $3, 0, $4, $5, $6, 'dispatched', $7, $8, $9, $10, $11, $12, $13, NOW())
        RETURNING id
        "#,
    )
    .bind(&effect_identity)
    .bind(task.id)
    .bind(&next_step.step_key)
    .bind(next_generation)
    .bind(&next_step.tool_name)
    .bind(&live_digests.input_digest)
    .bind(next_step.attempts + 1)
    .bind(scope_row.epoch)
    .bind(&dispatch_owner)
    .bind(approval_record_id)
    .bind(&scope_key)
    .bind(user.user_id)
    .bind(task.conversation_id)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE simmock_ai_workflow_effect_scopes
         SET active_effect_id = $2, state_version = state_version + 1, updated_at = NOW()
         WHERE id = $1",
    )
    .bind(scope_row.id)
    .bind(effect_id)
    .execute(&mut *tx)
    .await?;

    // Deterministic simulated ambiguous outcome hook for ambiguous -> reconcile -> advance_generation flow.
    if resolved_input
        .get("_simulate_ambiguous")
        .and_then(Value::as_bool)
        == Some(true)
    {
        sqlx::query(
            "UPDATE simmock_ai_workflow_effects
             SET state = 'ambiguous', reconcile_kind = 'manual', updated_at = NOW()
             WHERE id = $1",
        )
        .bind(effect_id)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "UPDATE simmock_ai_workflow_steps
             SET status = 'ambiguous', attempts = attempts + 1, started_at = NOW(), updated_at = NOW()
             WHERE id = $1",
        )
        .bind(next_step.id)
        .execute(&mut *tx)
        .await?;

        let updated = sqlx::query_as::<_, WorkflowTaskRow>(
            "UPDATE simmock_ai_workflow_tasks
             SET status = 'awaiting_reconciliation', updated_at = NOW()
             WHERE id = $1
             RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                       goal, summary, plan_json, plan_version, status, cancel_requested,
                       pause_requested, revision, proposed_plan_json, proposed_revision,
                       replan_feedback, replan_error_json, replan_target_key, completed_at,
                       created_at, updated_at",
        )
        .bind(task.id)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
        return Ok(json_response(StatusCode::OK, &full));
    }

    let (target_type, target_id, output_json, snap_before, snap_after) =
        execute_workflow_tool_tx(&mut tx, &principal, proj_id, &next_step.tool_name, &resolved_input).await?;
    let created_project_id = output_json
        .get("project_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok());
    let action_project_id = proj_id.or(created_project_id).or(task.project_id);

    let new_epoch = scope_row.epoch + 1;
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
    .bind(task.conversation_id)
    .bind(action_project_id)
    .bind(&next_step.tool_name)
    .bind(&target_type)
    .bind(target_id)
    .bind(&live_digests.input_digest)
    .bind(&resolved_input)
    .bind(&snap_before)
    .bind(&snap_after)
    .fetch_one(&mut *tx)
    .await?;

    record_workflow_tool_audit_tx(
        &mut tx,
        &principal,
        action_project_id,
        &next_step,
        &target_type,
        target_id,
        Some(action_id),
        Some(effect_id),
        json!({}),
        &ctx.request_id,
        ctx.client_ip.as_deref(),
    )
    .await?;

    let mut full_output = output_json.clone();
    if let Some(obj) = full_output.as_object_mut() {
        obj.insert("action_id".into(), json!(action_id));
        obj.insert("effect_id".into(), json!(effect_id));
    }

    sqlx::query(
        "UPDATE simmock_ai_workflow_effects
         SET state = 'succeeded', scope_epoch = $2, finished_at = NOW(), updated_at = NOW()
         WHERE id = $1",
    )
    .bind(effect_id)
    .bind(new_epoch)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE simmock_ai_workflow_effect_scopes
         SET active_effect_id = NULL, epoch = $2, state_version = state_version + 1, updated_at = NOW()
         WHERE id = $1",
    )
    .bind(scope_row.id)
    .bind(new_epoch)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE simmock_ai_workflow_steps
         SET status = 'completed', output_json = $2, attempts = attempts + 1,
             started_at = COALESCE(started_at, NOW()), finished_at = NOW(), updated_at = NOW()
         WHERE id = $1",
    )
    .bind(next_step.id)
    .bind(&full_output)
    .execute(&mut *tx)
    .await?;

    let remaining_incomplete: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_ai_workflow_steps
         WHERE task_id = $1 AND status NOT IN ('completed', 'skipped')",
    )
    .bind(task.id)
    .fetch_one(&mut *tx)
    .await?;

    // If the next newly-unblocked ready step is a manual checkpoint, activate it immediately.
    let refreshed_steps = sqlx::query_as::<_, WorkflowStepRow>(
        "SELECT id, task_id, step_key, tool_name, input_json, dependency_keys, status,
                TRIM(approval_digest) AS approval_digest, approved_at, output_json,
                error_code, error_detail, attempts, idempotency_key,
                TRIM(impact_digest) AS impact_digest, body_text, started_at, finished_at,
                created_at, updated_at
         FROM simmock_ai_workflow_steps
         WHERE task_id = $1
         ORDER BY created_at ASC, step_key ASC
         FOR UPDATE",
    )
    .bind(task.id)
    .fetch_all(&mut *tx)
    .await?;
    let mut satisfied_after = HashSet::new();
    for step in &refreshed_steps {
        if matches!(step.status.as_str(), "completed" | "skipped") {
            satisfied_after.insert(step.step_key.clone());
        }
    }
    let mut latest_outputs = outputs_by_key.clone();
    latest_outputs.insert(next_step.step_key.clone(), full_output.clone());
    if let Some(candidate) = refreshed_steps
        .iter()
        .find(|step| !matches!(step.status.as_str(), "completed" | "skipped"))
    {
        if candidate.tool_name == "workflow.manual_checkpoint"
            && matches!(
                candidate.status.as_str(),
                "pending" | "approved" | "awaiting_approval"
            )
            && checkpoint_deps_satisfied(candidate, &satisfied_after)
        {
            let resolved_cp = resolve_step_refs(&candidate.input_json, &latest_outputs)?;
            let activated =
                activate_manual_checkpoint_tx(&mut tx, &task, candidate.id, &resolved_cp).await?;
            tx.commit().await?;
            if let Some(pid) = proj_id.or(created_project_id) {
                ctx.state.invalidate_gateway_cache(pid).await;
            }
            let full = assemble_task_payload(&ctx.state.pool, &principal, &activated).await?;
            return Ok(json_response(StatusCode::OK, &full));
        }
    }

    let updated = if remaining_incomplete == 0 {
        sqlx::query_as::<_, WorkflowTaskRow>(
            "UPDATE simmock_ai_workflow_tasks
             SET status = 'completed', completed_at = NOW(), updated_at = NOW()
             WHERE id = $1
             RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                       goal, summary, plan_json, plan_version, status, cancel_requested,
                       pause_requested, revision, proposed_plan_json, proposed_revision,
                       replan_feedback, replan_error_json, replan_target_key, completed_at,
                       created_at, updated_at",
        )
        .bind(task.id)
        .fetch_one(&mut *tx)
        .await?
    } else {
        let next_status = if has_ready_runnable_step(&refreshed_steps) {
            "running"
        } else {
            "awaiting_approval"
        };
        sqlx::query_as::<_, WorkflowTaskRow>(
            "UPDATE simmock_ai_workflow_tasks
             SET status = $2, updated_at = NOW()
             WHERE id = $1
             RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                       goal, summary, plan_json, plan_version, status, cancel_requested,
                       pause_requested, revision, proposed_plan_json, proposed_revision,
                       replan_feedback, replan_error_json, replan_target_key, completed_at,
                       created_at, updated_at",
        )
        .bind(task.id)
        .bind(next_status)
        .fetch_one(&mut *tx)
        .await?
    };

    tx.commit().await?;
    if let Some(pid) = proj_id.or(created_project_id) {
        ctx.state.invalidate_gateway_cache(pid).await;
    }
    let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
}

#[allow(clippy::too_many_arguments)]
async fn record_workflow_tool_audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    principal: &AuthPrincipal,
    project_id: Option<Uuid>,
    step: &WorkflowStepRow,
    target_type: &str,
    target_id: Option<Uuid>,
    action_id: Option<Uuid>,
    effect_id: Option<Uuid>,
    extra_detail: Value,
    request_id: &str,
    client_ip: Option<&str>,
) -> Result<(), ServerError> {
    let mut detail = match extra_detail {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    detail.insert("ai_step_id".to_string(), json!(step.id));
    detail.insert("ai_actor".to_string(), json!(principal.actor_label()));
    detail.insert("step_key".to_string(), json!(step.step_key));
    detail.insert("tool_name".to_string(), json!(step.tool_name));
    if let Some(aid) = action_id {
        detail.insert("action_id".to_string(), json!(aid));
    }
    if let Some(eid) = effect_id {
        detail.insert("effect_id".to_string(), json!(eid));
    }
    let mut entry =
        AuditLogEntry::from_principal(principal, "ai_workflow.tool_execute", target_type)
            .with_project_id(project_id)
            .with_detail(Value::Object(detail))
            .with_request_id(Some(request_id.to_string()))
            .with_client_ip(client_ip.map(str::to_string));
    if let Some(tid) = target_id {
        entry = entry.with_target_id(tid.to_string());
    }
    record_audit_log(&mut **tx, entry).await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn complete_try_send_workflow_step(
    ctx: &RequestContext,
    principal: &AuthPrincipal,
    task: &WorkflowTaskRow,
    next_step: &WorkflowStepRow,
    resolved_input: &Value,
    proj_id: Option<Uuid>,
    digests: &FourDigests,
    effect_id: Uuid,
    scope_row: &EffectScopeRow,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let control_project = proj_id.or(task.project_id);
    let outcome = Box::pin(try_send::execute_try_send_step(
        &ctx.state,
        principal,
        control_project,
        next_step.id,
        resolved_input,
    ))
    .await;
    match outcome {
        Ok(output_json) => {
            let mut tx = ctx.state.pool.begin().await?;
            if let Some(pid) = control_project {
                crate::routers::lock_project_for_update(&mut *tx, pid).await?;
            }
            let _: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
            )
            .bind(task.id)
            .fetch_optional(&mut *tx)
            .await?;
            let _: Vec<Uuid> = sqlx::query_scalar(
                "SELECT id FROM simmock_ai_workflow_steps
                 WHERE task_id = $1 ORDER BY created_at ASC, step_key ASC FOR UPDATE",
            )
            .bind(task.id)
            .fetch_all(&mut *tx)
            .await?;
            let _: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM simmock_ai_workflow_effects WHERE id = $1 FOR UPDATE",
            )
            .bind(effect_id)
            .fetch_optional(&mut *tx)
            .await?;
            let _: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM simmock_ai_workflow_effect_scopes WHERE id = $1 FOR UPDATE",
            )
            .bind(scope_row.id)
            .fetch_optional(&mut *tx)
            .await?;

            let api_id_uuid = output_json
                .get("api_id")
                .and_then(Value::as_str)
                .and_then(|raw| Uuid::parse_str(raw.trim()).ok());
            let action_project_id = control_project;
            let action_id: Uuid = sqlx::query_scalar(
                r#"
                INSERT INTO simmock_ai_actions (
                    user_id, conversation_id, project_id, capability,
                    action_type, status, target_type, target_id,
                    payload_digest, payload, snapshot_before, snapshot_after, applied_at
                )
                VALUES ($1, $2, $3, $4, 'applied', 'applied', 'api', $5, $6, $7, $8, $9, NOW())
                RETURNING id
                "#,
            )
            .bind(task.user_id)
            .bind(task.conversation_id)
            .bind(action_project_id)
            .bind("try_send")
            .bind(api_id_uuid)
            .bind(&digests.input_digest)
            .bind(resolved_input)
            .bind(Value::Null)
            .bind(json!({
                "kind": "try_send",
                "step_id": next_step.id,
                "project_id": action_project_id
            }))
            .fetch_one(&mut *tx)
            .await?;

            let mut full_output = output_json.clone();
            if let Some(obj) = full_output.as_object_mut() {
                obj.insert("action_id".into(), json!(action_id));
                obj.insert("effect_id".into(), json!(effect_id));
            }
            let new_epoch = scope_row.epoch + 1;
            sqlx::query(
                "UPDATE simmock_ai_workflow_effects
                 SET state = 'succeeded', scope_epoch = $2, finished_at = NOW(), updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(effect_id)
            .bind(new_epoch)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE simmock_ai_workflow_effect_scopes
                 SET active_effect_id = NULL, epoch = $2, state_version = state_version + 1, updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(scope_row.id)
            .bind(new_epoch)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE simmock_ai_workflow_steps
                 SET status = 'completed', output_json = $2, finished_at = NOW(), updated_at = NOW(),
                     error_code = NULL, error_detail = NULL
                 WHERE id = $1",
            )
            .bind(next_step.id)
            .bind(&full_output)
            .execute(&mut *tx)
            .await?;

            let remaining_incomplete: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM simmock_ai_workflow_steps
                 WHERE task_id = $1 AND status NOT IN ('completed', 'skipped')",
            )
            .bind(task.id)
            .fetch_one(&mut *tx)
            .await?;
            let refreshed_steps = sqlx::query_as::<_, WorkflowStepRow>(
                "SELECT id, task_id, step_key, tool_name, input_json, dependency_keys, status,
                        TRIM(approval_digest) AS approval_digest, approved_at, output_json,
                        error_code, error_detail, attempts, idempotency_key,
                        TRIM(impact_digest) AS impact_digest, body_text, started_at, finished_at,
                        created_at, updated_at
                 FROM simmock_ai_workflow_steps
                 WHERE task_id = $1
                 ORDER BY created_at ASC, step_key ASC
                 FOR UPDATE",
            )
            .bind(task.id)
            .fetch_all(&mut *tx)
            .await?;
            let updated = if remaining_incomplete == 0 {
                sqlx::query_as::<_, WorkflowTaskRow>(
                    "UPDATE simmock_ai_workflow_tasks
                     SET status = 'completed', completed_at = NOW(), updated_at = NOW()
                     WHERE id = $1
                     RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                               goal, summary, plan_json, plan_version, status, cancel_requested,
                               pause_requested, revision, proposed_plan_json, proposed_revision,
                               replan_feedback, replan_error_json, replan_target_key, completed_at,
                               created_at, updated_at",
                )
                .bind(task.id)
                .fetch_one(&mut *tx)
                .await?
            } else {
                let next_status = if has_ready_runnable_step(&refreshed_steps) {
                    "running"
                } else {
                    "awaiting_approval"
                };
                sqlx::query_as::<_, WorkflowTaskRow>(
                    "UPDATE simmock_ai_workflow_tasks
                     SET status = $2, updated_at = NOW()
                     WHERE id = $1
                     RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                               goal, summary, plan_json, plan_version, status, cancel_requested,
                               pause_requested, revision, proposed_plan_json, proposed_revision,
                               replan_feedback, replan_error_json, replan_target_key, completed_at,
                               created_at, updated_at",
                )
                .bind(task.id)
                .bind(next_status)
                .fetch_one(&mut *tx)
                .await?
            };

            record_workflow_tool_audit_tx(
                &mut tx,
                principal,
                action_project_id,
                next_step,
                "api",
                api_id_uuid,
                Some(action_id),
                Some(effect_id),
                json!({
                    "protocol": output_json.get("protocol").cloned().unwrap_or(Value::Null),
                    "latency_ms": output_json.get("latency_ms").cloned().unwrap_or(Value::Null)
                }),
                &ctx.request_id,
                ctx.client_ip.as_deref(),
            )
            .await?;
            tx.commit().await?;
            let full = assemble_task_payload(&ctx.state.pool, principal, &updated).await?;
            Ok(json_response(StatusCode::OK, &full))
        }
        Err(err) => {
            let mut tx = ctx.state.pool.begin().await?;
            sqlx::query(
                "UPDATE simmock_ai_workflow_effects
                 SET state = 'failed', finished_at = NOW(), updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(effect_id)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE simmock_ai_workflow_effect_scopes
                 SET active_effect_id = NULL, state_version = state_version + 1, updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(scope_row.id)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE simmock_ai_workflow_steps
                 SET status = 'failed', error_code = $2, error_detail = $3,
                     finished_at = NOW(), updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(next_step.id)
            .bind(err.code)
            .bind(json!({
                "message": &err.message_zh,
                "message_en": &err.message_en
            }))
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE simmock_ai_workflow_tasks
                 SET status = 'awaiting_approval', updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(task.id)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            Err(err)
        }
    }
}

/// `POST /api/ai/workflows/tasks/{task_id}/checkpoints/{step_key}/continue`
pub async fn continue_workflow_checkpoint(
    ctx: &RequestContext,
    task_id_raw: &str,
    step_key_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let _ = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;
    let body: CheckpointContinueRequest = ctx.parse_json()?;
    let step_key = step_key_raw.trim();

    // Release read snapshot before calling the LLM so no DB row lock is held across network I/O.
    let (task_snapshot, steps_snapshot, checkpoint_snapshot, resolved_input, checkpoint_output, project_id) = {
        let mut tx = ctx.state.pool.begin().await?;
        let task = lock_task_for_update(&mut tx, task_id).await?;
        if task.revision != body.revision {
            return Err(ServerError::conflict(
                "工作流任务版本已变更 (revision mismatch)，请刷新后重试",
                "Workflow task revision mismatch; refresh and try again",
            ));
        }
        if task.status != "awaiting_checkpoint" {
            return Err(ServerError::conflict(
                "仅处于待人工检查点 (awaiting_checkpoint) 状态的任务可继续",
                "Only `awaiting_checkpoint` tasks can continue from a checkpoint",
            ));
        }
        let steps = sqlx::query_as::<_, WorkflowStepRow>(
            "SELECT id, task_id, step_key, tool_name, input_json, dependency_keys, status,
                    TRIM(approval_digest) AS approval_digest, approved_at, output_json,
                    error_code, error_detail, attempts, idempotency_key,
                    TRIM(impact_digest) AS impact_digest, body_text, started_at, finished_at,
                    created_at, updated_at
             FROM simmock_ai_workflow_steps
             WHERE task_id = $1
             ORDER BY created_at ASC, step_key ASC
             FOR UPDATE",
        )
        .bind(task_id)
        .fetch_all(&mut *tx)
        .await?;
        let checkpoint = steps
            .iter()
            .find(|step| step.step_key == step_key)
            .cloned()
            .ok_or_else(|| {
                ServerError::not_found("人工检查点步骤不存在", "Manual checkpoint step not found")
            })?;
        if checkpoint.tool_name != "workflow.manual_checkpoint" {
            return Err(ServerError::validation_failed(
                "指定步骤不是人工检查点",
                "Specified step is not a manual checkpoint",
            ));
        }
        if checkpoint.status != "waiting_manual" {
            return Err(ServerError::conflict(
                "人工检查点当前不处于等待人工处理状态",
                "Manual checkpoint is not waiting for manual action",
            ));
        }
        let mut outputs_by_key = HashMap::new();
        for step in &steps {
            if step.status == "completed" {
                if let Some(ref output) = step.output_json {
                    outputs_by_key.insert(step.step_key.clone(), output.clone());
                }
            }
        }
        let resolved_input = resolve_step_refs(&checkpoint.input_json, &outputs_by_key)?;
        let checkpoint_output = checkpoint
            .output_json
            .clone()
            .filter(|value| value.is_object())
            .unwrap_or_else(|| json!({}));
        let project_id = checkpoint_output
            .get("project_id")
            .and_then(Value::as_str)
            .and_then(|raw| Uuid::parse_str(raw.trim()).ok())
            .or_else(|| effective_project_id(task.project_id, &resolved_input))
            .or(task.project_id);
        tx.commit().await?;
        (task, steps, checkpoint, resolved_input, checkpoint_output, project_id)
    };
    let _ = &resolved_input;

    let (datasource_items, asset_items, proto_items) = if let Some(pid) = project_id {
        let datasources_json =
            probe::list_project_datasources(&ctx.state.pool, &principal, pid).await?;
        let assets_json = probe::list_project_assets(&ctx.state.pool, &principal, pid).await?;
        let datasources = datasources_json
            .get("items")
            .cloned()
            .unwrap_or_else(|| json!([]));
        let assets = assets_json.get("items").cloned().unwrap_or_else(|| json!([]));
        let protos: Vec<Value> = assets
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter(|item| {
                        item.get("is_proto").and_then(Value::as_bool) == Some(true)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        (datasources, assets, Value::Array(protos))
    } else {
        (json!([]), json!([]), json!([]))
    };
    let discovered = json!({
        "datasources": datasource_items,
        "assets": asset_items,
        "proto_assets": proto_items
    });

    let resume_goal_present = checkpoint_output
        .get("resume_goal")
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|value| !value.is_empty());
    let has_followup = steps_snapshot.iter().any(|step| {
        step.step_key != checkpoint_snapshot.step_key
            && !matches!(step.status.as_str(), "completed" | "skipped")
    });
    let mut resumed = None;
    if resume_goal_present || has_followup {
        if let Ok(cfg) = resolve_task_planner_config(
            ctx,
            &principal,
            &task_snapshot,
            body.selected_config_id,
        )
        .await
        {
            let locale = body.locale.clone().or_else(|| task_locale(&task_snapshot));
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(600),
                Box::pin(planner::resume_after_checkpoint_with_llm(
                    &ctx.state,
                    &principal,
                    &cfg,
                    &task_snapshot,
                    project_id,
                    &steps_snapshot,
                    step_key,
                    &checkpoint_output,
                    &discovered,
                    body.note.as_deref(),
                    locale.as_deref(),
                )),
            )
            .await
            .map_err(|_| {
                ServerError::new(
                    StatusCode::GATEWAY_TIMEOUT,
                    "server.request_timeout",
                    "人工检查点续编超时（超过 600 秒）",
                    "Checkpoint resume planning timed out after 600s",
                )
            })??;
            resumed = Some(result);
        }
    }

    // Re-open short write transaction and verify revision/status have not changed during LLM call.
    let mut tx = ctx.state.pool.begin().await?;
    let task = lock_task_for_update(&mut tx, task_id).await?;
    if task.revision != body.revision {
        return Err(ServerError::conflict(
            "工作流任务版本已变更 (revision mismatch)，请刷新后重试",
            "Workflow task revision mismatch; refresh and try again",
        ));
    }
    if task.status != "awaiting_checkpoint" {
        return Err(ServerError::conflict(
            "仅处于待人工检查点 (awaiting_checkpoint) 状态的任务可继续",
            "Only `awaiting_checkpoint` tasks can continue from a checkpoint",
        ));
    }
    let steps = sqlx::query_as::<_, WorkflowStepRow>(
        "SELECT id, task_id, step_key, tool_name, input_json, dependency_keys, status,
                TRIM(approval_digest) AS approval_digest, approved_at, output_json,
                error_code, error_detail, attempts, idempotency_key,
                TRIM(impact_digest) AS impact_digest, body_text, started_at, finished_at,
                created_at, updated_at
         FROM simmock_ai_workflow_steps
         WHERE task_id = $1
         ORDER BY created_at ASC, step_key ASC
         FOR UPDATE",
    )
    .bind(task_id)
    .fetch_all(&mut *tx)
    .await?;
    let checkpoint = steps
        .iter()
        .find(|step| step.step_key == step_key)
        .cloned()
        .ok_or_else(|| {
            ServerError::not_found("人工检查点步骤不存在", "Manual checkpoint step not found")
        })?;
    if checkpoint.status != "waiting_manual" {
        return Err(ServerError::conflict(
            "人工检查点当前不处于等待人工处理状态",
            "Manual checkpoint is not waiting for manual action",
        ));
    }

    let mut output_map = checkpoint_output.as_object().cloned().unwrap_or_default();
    let note_value = body
        .note
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| Value::String(value.to_string()))
        .unwrap_or(Value::Null);
    output_map.insert("note".to_string(), note_value);
    output_map.insert("discovered_resources".to_string(), discovered.clone());
    output_map.insert(
        "datasources".to_string(),
        discovered
            .get("datasources")
            .cloned()
            .unwrap_or_else(|| json!([])),
    );
    output_map.insert(
        "assets".to_string(),
        discovered
            .get("assets")
            .cloned()
            .unwrap_or_else(|| json!([])),
    );
    output_map.insert(
        "proto_assets".to_string(),
        discovered
            .get("proto_assets")
            .cloned()
            .unwrap_or_else(|| json!([])),
    );
    sqlx::query(
        "UPDATE simmock_ai_workflow_steps
         SET status = 'completed', output_json = $2, finished_at = NOW(), updated_at = NOW(),
             approval_digest = NULL, approved_at = NULL
         WHERE id = $1",
    )
    .bind(checkpoint.id)
    .bind(Value::Object(output_map))
    .execute(&mut *tx)
    .await?;

    let mut updated_plan_json = task.plan_json.clone();
    let mut all_remaining_denied = false;
    if let Some(resume) = resumed {
        let resume_keys: HashSet<&str> = resume
            .steps
            .iter()
            .map(|s| s.step_key.as_str())
            .collect();
        if !resume.permission_denied.is_empty() {
            if let Some(obj) = updated_plan_json.as_object_mut() {
                obj.insert(
                    "permission_denied".to_string(),
                    json!(resume.permission_denied),
                );
                obj.insert(
                    "permission_message".to_string(),
                    resume
                        .permission_message
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                );
            }
            if resume.steps.is_empty() {
                all_remaining_denied = true;
            }
        }
        // Validate merged DAG combining protected existing steps + resumed steps.
        let mut merged_dag: Vec<PlannedStepInput> = steps
            .iter()
            .filter(|s| {
                s.step_key == checkpoint.step_key
                    || matches!(
                        s.status.as_str(),
                        "completed" | "skipped" | "waiting_manual" | "running" | "ambiguous"
                    )
            })
            .map(|s| PlannedStepInput {
                step_key: s.step_key.clone(),
                tool_name: s.tool_name.clone(),
                input: s.input_json.clone(),
                depends_on: serde_json::from_value(s.dependency_keys.clone()).unwrap_or_default(),
            })
            .collect();
        let protected_keys: HashSet<String> =
            merged_dag.iter().map(|s| s.step_key.clone()).collect();
        for s in &resume.steps {
            if !protected_keys.contains(&s.step_key) {
                merged_dag.push(s.clone());
            }
        }
        validate_step_dag(&merged_dag)?;

        // Delete superseded unexecuted steps not present in resume.steps.
        for existing in &steps {
            if existing.step_key == checkpoint.step_key
                || matches!(
                    existing.status.as_str(),
                    "completed" | "skipped" | "waiting_manual" | "running" | "ambiguous"
                )
            {
                continue;
            }
            if !resume_keys.contains(existing.step_key.as_str()) {
                sqlx::query("DELETE FROM simmock_ai_workflow_steps WHERE id = $1")
                    .bind(existing.id)
                    .execute(&mut *tx)
                    .await?;
            }
        }

        for step in &resume.steps {
            if step.step_key == checkpoint.step_key {
                continue;
            }
            let target_status = if step.tool_name == "workflow.manual_checkpoint" {
                "pending"
            } else {
                "awaiting_approval"
            };
            let body_text = step
                .input
                .get("response_body")
                .and_then(Value::as_str)
                .map(str::to_string);
            if let Some(existing) = steps.iter().find(|item| item.step_key == step.step_key) {
                if matches!(
                    existing.status.as_str(),
                    "completed" | "skipped" | "waiting_manual" | "running" | "ambiguous"
                ) {
                    continue;
                }
                sqlx::query(
                    "UPDATE simmock_ai_workflow_steps
                     SET tool_name = $3, input_json = $4, dependency_keys = $5,
                         status = $6, body_text = $7, approval_digest = NULL,
                         approved_at = NULL, error_code = NULL, error_detail = NULL,
                         impact_digest = NULL, updated_at = NOW()
                     WHERE task_id = $1 AND step_key = $2",
                )
                .bind(task_id)
                .bind(&step.step_key)
                .bind(&step.tool_name)
                .bind(&step.input)
                .bind(json!(step.depends_on))
                .bind(target_status)
                .bind(body_text)
                .execute(&mut *tx)
                .await?;
            } else {
                let idem = format!("{}{}", random_token_hex("wfc_"), step.step_key);
                sqlx::query(
                    "INSERT INTO simmock_ai_workflow_steps (
                        task_id, step_key, tool_name, input_json, dependency_keys,
                        status, idempotency_key, body_text
                     )
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
                )
                .bind(task_id)
                .bind(&step.step_key)
                .bind(&step.tool_name)
                .bind(&step.input)
                .bind(json!(step.depends_on))
                .bind(target_status)
                .bind(&idem)
                .bind(body_text)
                .execute(&mut *tx)
                .await?;
            }
        }
        if let Some(obj) = updated_plan_json.as_object_mut() {
            let synced_meta: Vec<CompiledStepMeta> = merged_dag
                .iter()
                .map(|step| {
                    resume
                        .step_meta
                        .iter()
                        .find(|m| m.step_key == step.step_key)
                        .cloned()
                        .unwrap_or_else(|| {
                            fallback_step_meta(&step.step_key, &step.tool_name, &step.input)
                        })
                })
                .collect();
            obj.insert(
                "steps".to_string(),
                json!(enriched_steps_json(&merged_dag, &synced_meta)),
            );
        }
    }

    sqlx::query(
        "UPDATE simmock_ai_workflow_steps
         SET status = CASE
                 WHEN tool_name = 'workflow.manual_checkpoint' THEN 'pending'
                 ELSE 'awaiting_approval'
             END,
             approval_digest = NULL, approved_at = NULL,
             error_code = NULL, error_detail = NULL, updated_at = NOW()
         WHERE task_id = $1
           AND status NOT IN ('completed', 'skipped', 'waiting_manual', 'running', 'ambiguous')",
    )
    .bind(task_id)
    .execute(&mut *tx)
    .await?;

    let remaining_incomplete: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_ai_workflow_steps
         WHERE task_id = $1 AND status NOT IN ('completed', 'skipped')",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    let updated = if all_remaining_denied {
        sqlx::query_as::<_, WorkflowTaskRow>(
            "UPDATE simmock_ai_workflow_tasks
             SET status = 'failed', plan_json = $2, completed_at = NULL,
                 revision = revision + 1, updated_at = NOW()
             WHERE id = $1
             RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                       goal, summary, plan_json, plan_version, status, cancel_requested,
                       pause_requested, revision, proposed_plan_json, proposed_revision,
                       replan_feedback, replan_error_json, replan_target_key, completed_at,
                       created_at, updated_at",
        )
        .bind(task_id)
        .bind(&updated_plan_json)
        .fetch_one(&mut *tx)
        .await?
    } else if remaining_incomplete == 0 {
        sqlx::query_as::<_, WorkflowTaskRow>(
            "UPDATE simmock_ai_workflow_tasks
             SET status = 'completed', plan_json = $2, completed_at = NOW(), revision = revision + 1, updated_at = NOW()
             WHERE id = $1
             RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                       goal, summary, plan_json, plan_version, status, cancel_requested,
                       pause_requested, revision, proposed_plan_json, proposed_revision,
                       replan_feedback, replan_error_json, replan_target_key, completed_at,
                       created_at, updated_at",
        )
        .bind(task_id)
        .bind(&updated_plan_json)
        .fetch_one(&mut *tx)
        .await?
    } else {
        sqlx::query_as::<_, WorkflowTaskRow>(
            "UPDATE simmock_ai_workflow_tasks
             SET status = 'awaiting_approval', plan_json = $2, completed_at = NULL,
                 revision = revision + 1, updated_at = NOW()
             WHERE id = $1
             RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                       goal, summary, plan_json, plan_version, status, cancel_requested,
                       pause_requested, revision, proposed_plan_json, proposed_revision,
                       replan_feedback, replan_error_json, replan_target_key, completed_at,
                       created_at, updated_at",
        )
        .bind(task_id)
        .bind(&updated_plan_json)
        .fetch_one(&mut *tx)
        .await?
    };
    tx.commit().await?;
    let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
}

/// `POST /api/ai/workflows/tasks/{task_id}/checkpoints/{step_key}/skip`
pub async fn skip_workflow_checkpoint(
    ctx: &RequestContext,
    task_id_raw: &str,
    step_key_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let _ = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;
    let body: CheckpointSkipRequest = ctx.parse_json()?;
    let _ = (body.selected_config_id, body.locale);
    let step_key = step_key_raw.trim();

    let mut tx = ctx.state.pool.begin().await?;
    let task = lock_task_for_update(&mut tx, task_id).await?;
    if task.revision != body.revision {
        return Err(ServerError::conflict(
            "工作流任务版本已变更 (revision mismatch)，请刷新后重试",
            "Workflow task revision mismatch; refresh and try again",
        ));
    }
    if task.status != "awaiting_checkpoint" {
        return Err(ServerError::conflict(
            "仅处于待人工检查点 (awaiting_checkpoint) 状态的任务可跳过检查点",
            "Only `awaiting_checkpoint` tasks can skip a checkpoint",
        ));
    }
    let steps = sqlx::query_as::<_, WorkflowStepRow>(
        "SELECT id, task_id, step_key, tool_name, input_json, dependency_keys, status,
                TRIM(approval_digest) AS approval_digest, approved_at, output_json,
                error_code, error_detail, attempts, idempotency_key,
                TRIM(impact_digest) AS impact_digest, body_text, started_at, finished_at,
                created_at, updated_at
         FROM simmock_ai_workflow_steps
         WHERE task_id = $1
         ORDER BY created_at ASC, step_key ASC
         FOR UPDATE",
    )
    .bind(task_id)
    .fetch_all(&mut *tx)
    .await?;
    let checkpoint = steps
        .iter()
        .find(|step| step.step_key == step_key)
        .cloned()
        .ok_or_else(|| {
            ServerError::not_found("人工检查点步骤不存在", "Manual checkpoint step not found")
        })?;
    if checkpoint.tool_name != "workflow.manual_checkpoint" {
        return Err(ServerError::validation_failed(
            "指定步骤不是人工检查点",
            "Specified step is not a manual checkpoint",
        ));
    }
    if checkpoint.status != "waiting_manual" {
        return Err(ServerError::conflict(
            "人工检查点当前不处于等待人工处理状态",
            "Manual checkpoint is not waiting for manual action",
        ));
    }
    let checkpoint_output = checkpoint
        .output_json
        .clone()
        .filter(|value| value.is_object())
        .unwrap_or_else(|| json!({}));
    let skippable_output = checkpoint_output.get("skippable").and_then(Value::as_bool);
    let skippable_input = checkpoint.input_json.get("skippable").and_then(Value::as_bool);
    if skippable_output == Some(false)
        || (skippable_output.is_none() && skippable_input == Some(false))
    {
        return Err(ServerError::conflict(
            "该人工检查点不允许跳过",
            "This manual checkpoint is not skippable",
        ));
    }

    let mut output_map = checkpoint_output.as_object().cloned().unwrap_or_default();
    output_map.insert("skipped".to_string(), json!(true));
    sqlx::query(
        "UPDATE simmock_ai_workflow_steps
         SET status = 'skipped', output_json = $2, approval_digest = NULL,
             approved_at = NULL, finished_at = NOW(), updated_at = NOW()
         WHERE id = $1",
    )
    .bind(checkpoint.id)
    .bind(Value::Object(output_map))
    .execute(&mut *tx)
    .await?;

    let mut skipped_keys: HashSet<String> = HashSet::new();
    skipped_keys.insert(checkpoint.step_key.clone());
    loop {
        let mut changed = false;
        for step in &steps {
            if step.step_key == checkpoint.step_key || skipped_keys.contains(&step.step_key) {
                continue;
            }
            if matches!(step.status.as_str(), "completed" | "skipped") {
                continue;
            }
            let depends_on_skipped = checkpoint_dependency_keys(step)
                .iter()
                .any(|dep| skipped_keys.contains(dep));
            if depends_on_skipped {
                skipped_keys.insert(step.step_key.clone());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for step in &steps {
        if step.step_key == checkpoint.step_key || !skipped_keys.contains(&step.step_key) {
            continue;
        }
        if matches!(step.status.as_str(), "completed" | "skipped") {
            continue;
        }
        sqlx::query(
            "UPDATE simmock_ai_workflow_steps
             SET status = 'skipped', approval_digest = NULL, approved_at = NULL,
                 finished_at = NOW(), updated_at = NOW()
             WHERE id = $1",
        )
        .bind(step.id)
        .execute(&mut *tx)
        .await?;
    }

    let remaining_incomplete: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_ai_workflow_steps
         WHERE task_id = $1 AND status NOT IN ('completed', 'skipped')",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    let updated = if remaining_incomplete == 0 {
        sqlx::query_as::<_, WorkflowTaskRow>(
            "UPDATE simmock_ai_workflow_tasks
             SET status = 'completed', completed_at = NOW(), revision = revision + 1, updated_at = NOW()
             WHERE id = $1
             RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                       goal, summary, plan_json, plan_version, status, cancel_requested,
                       pause_requested, revision, proposed_plan_json, proposed_revision,
                       replan_feedback, replan_error_json, replan_target_key, completed_at,
                       created_at, updated_at",
        )
        .bind(task_id)
        .fetch_one(&mut *tx)
        .await?
    } else {
        sqlx::query_as::<_, WorkflowTaskRow>(
            "UPDATE simmock_ai_workflow_tasks
             SET status = 'awaiting_approval', completed_at = NULL,
                 revision = revision + 1, updated_at = NOW()
             WHERE id = $1
             RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                       goal, summary, plan_json, plan_version, status, cancel_requested,
                       pause_requested, revision, proposed_plan_json, proposed_revision,
                       replan_feedback, replan_error_json, replan_target_key, completed_at,
                       created_at, updated_at",
        )
        .bind(task_id)
        .fetch_one(&mut *tx)
        .await?
    };
    tx.commit().await?;
    let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
}

/// `POST /api/ai/workflows/tasks/{task_id}/reconcile`
pub async fn reconcile_workflow_task(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let _ = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;
    let body: ReconcileRequest = ctx.parse_json()?;
    let resolution = body.resolution.trim().to_ascii_lowercase();
    if !matches!(
        resolution.as_str(),
        "mark_succeeded" | "mark_failed" | "advance_generation"
    ) {
        return Err(ServerError::validation_failed(
            "resolution 仅支持 mark_succeeded、mark_failed 或 advance_generation",
            "`resolution` must be mark_succeeded, mark_failed, or advance_generation",
        ));
    }

    // Canonical lock order: tasks -> steps -> effects -> scopes (P1-7).
    let mut tx = ctx.state.pool.begin().await?;
    let locked_task_status: String = sqlx::query_scalar(
        "SELECT status FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    if locked_task_status != "awaiting_reconciliation" {
        return Err(ServerError::conflict(
            "仅处于待核对 (awaiting_reconciliation) 状态的任务可以执行 Reconcile",
            "Task can only be reconciled when status is `awaiting_reconciliation`",
        ));
    }

    let _steps_locked: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_ai_workflow_steps WHERE task_id = $1 ORDER BY created_at ASC, step_key ASC FOR UPDATE",
    )
    .bind(task_id)
    .fetch_all(&mut *tx)
    .await?;
    let effect = if let Some(eid) = body.effect_id {
        sqlx::query_as::<_, WorkflowEffectRow>(
            "SELECT id, effect_identity, task_id, step_key, effect_ordinal, generation, tool_name,
                    TRIM(input_digest) AS input_digest, state, attempt_no, scope_epoch,
                    reconcile_kind, approval_record_id, effect_scope_key, user_id, conversation_id,
                    dispatched_at, finished_at, created_at, updated_at
             FROM simmock_ai_workflow_effects
             WHERE id = $1 AND task_id = $2 AND state = 'ambiguous'
             FOR UPDATE",
        )
        .bind(eid)
        .bind(task_id)
        .fetch_optional(&mut *tx)
        .await?
    } else {
        sqlx::query_as::<_, WorkflowEffectRow>(
            "SELECT id, effect_identity, task_id, step_key, effect_ordinal, generation, tool_name,
                    TRIM(input_digest) AS input_digest, state, attempt_no, scope_epoch,
                    reconcile_kind, approval_record_id, effect_scope_key, user_id, conversation_id,
                    dispatched_at, finished_at, created_at, updated_at
             FROM simmock_ai_workflow_effects
             WHERE task_id = $1 AND state = 'ambiguous'
             ORDER BY created_at DESC
             LIMIT 1
             FOR UPDATE",
        )
        .bind(task_id)
        .fetch_optional(&mut *tx)
        .await?
    }
    .ok_or_else(|| {
        ServerError::conflict(
            "未找到待核对的 ambiguous 副作用记录",
            "No ambiguous effect found to reconcile",
        )
    })?;

    let scope = sqlx::query_as::<_, EffectScopeRow>(
        "SELECT id, user_id, effect_scope_key, active_effect_id, epoch, state_version, updated_at
         FROM simmock_ai_workflow_effect_scopes
         WHERE user_id = $1 AND effect_scope_key = $2
         FOR UPDATE",
    )
    .bind(user.user_id)
    .bind(&effect.effect_scope_key)
    .fetch_one(&mut *tx)
    .await?;

    match resolution.as_str() {
        "advance_generation" => {
            let gen_tok = random_token_hex("gen_");
            let conf_digest = sha256_hex(
                format!("{}:{}:{}", effect.id, effect.generation, gen_tok).as_bytes(),
            );
            sqlx::query(
                r#"
                INSERT INTO simmock_ai_workflow_effect_generations (
                    task_id, step_key, effect_ordinal, from_generation,
                    token, approval_record_id, confirmation_digest, reason
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, 'ambiguous_reconcile')
                "#,
            )
            .bind(task_id)
            .bind(&effect.step_key)
            .bind(effect.effect_ordinal)
            .bind(effect.generation)
            .bind(&gen_tok)
            .bind(effect.approval_record_id)
            .bind(&conf_digest)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                "UPDATE simmock_ai_workflow_effects
                 SET state = 'failed', finished_at = NOW(), updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(effect.id)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                "UPDATE simmock_ai_workflow_steps
                 SET status = 'awaiting_approval', approval_digest = NULL, approved_at = NULL, updated_at = NOW()
                 WHERE task_id = $1 AND step_key = $2",
            )
            .bind(task_id)
            .bind(&effect.step_key)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                "UPDATE simmock_ai_workflow_tasks
                 SET status = 'awaiting_approval', updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(task_id)
            .execute(&mut *tx)
            .await?;
        }
        "mark_failed" => {
            sqlx::query(
                "UPDATE simmock_ai_workflow_effects
                 SET state = 'failed', finished_at = NOW(), updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(effect.id)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE simmock_ai_workflow_steps
                 SET status = 'failed', error_code = 'server.effect_reconciled_failed', updated_at = NOW()
                 WHERE task_id = $1 AND step_key = $2",
            )
            .bind(task_id)
            .bind(&effect.step_key)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE simmock_ai_workflow_tasks SET status = 'failed', updated_at = NOW() WHERE id = $1",
            )
            .bind(task_id)
            .execute(&mut *tx)
            .await?;
        }
        _ => {
            let next_epoch = scope.epoch + 1;
            sqlx::query(
                "UPDATE simmock_ai_workflow_effects
                 SET state = 'succeeded', scope_epoch = $2, finished_at = NOW(), updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(effect.id)
            .bind(next_epoch)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE simmock_ai_workflow_effect_scopes
                 SET epoch = $2, updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(scope.id)
            .bind(next_epoch)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE simmock_ai_workflow_steps
                 SET status = 'completed', finished_at = NOW(), updated_at = NOW()
                 WHERE task_id = $1 AND step_key = $2",
            )
            .bind(task_id)
            .bind(&effect.step_key)
            .execute(&mut *tx)
            .await?;
            let remaining_incomplete: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM simmock_ai_workflow_steps
                 WHERE task_id = $1 AND status NOT IN ('completed', 'skipped')",
            )
            .bind(task_id)
            .fetch_one(&mut *tx)
            .await?;
            if remaining_incomplete == 0 {
                sqlx::query(
                    "UPDATE simmock_ai_workflow_tasks
                     SET status = 'completed', completed_at = NOW(), updated_at = NOW()
                     WHERE id = $1",
                )
                .bind(task_id)
                .execute(&mut *tx)
                .await?;
            } else {
                sqlx::query(
                    "UPDATE simmock_ai_workflow_tasks SET status = 'running', updated_at = NOW() WHERE id = $1",
                )
                .bind(task_id)
                .execute(&mut *tx)
                .await?;
            }
        }
    }

    sqlx::query(
        "UPDATE simmock_ai_workflow_effect_scopes
         SET active_effect_id = NULL, state_version = state_version + 1, updated_at = NOW()
         WHERE id = $1",
    )
    .bind(scope.id)
    .execute(&mut *tx)
    .await?;

    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "SELECT id, user_id, conversation_id, project_id, request_text, context_json,
                goal, summary, plan_json, plan_version, status, cancel_requested,
                pause_requested, revision, proposed_plan_json, proposed_revision,
                replan_feedback, replan_error_json, replan_target_key, completed_at,
                created_at, updated_at
         FROM simmock_ai_workflow_tasks WHERE id = $1",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
}

struct UndoneEffectOutcome {
    kind: String,
    tool_name: String,
    action_project_id: Option<Uuid>,
}

#[allow(clippy::too_many_arguments)]
async fn undo_single_effect_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    principal: &AuthPrincipal,
    task_id: Uuid,
    effect: &WorkflowEffectRow,
    scope: &mut EffectScopeRow,
    next_step_status: &str,
    request_id: &str,
    client_ip: Option<&str>,
) -> Result<UndoneEffectOutcome, ServerError> {
    if scope.active_effect_id.is_some() {
        return Err(ServerError::conflict(
            "作用域当前有活跃或未核对副作用，禁止撤回",
            "Effect scope has an active effect; undo blocked",
        ));
    }

    // Strict LIFO invariant: only the latest epoch effect can be undone!
    if effect.scope_epoch != scope.epoch || scope.epoch <= 0 {
        return Err(ServerError::conflict(
            "必须按 LIFO 后进先出顺序撤回该作用域的最近一次副作用 (epoch 不匹配)",
            "Out-of-order effect undo rejected: must undo latest scope epoch first (LIFO)",
        ));
    }

    let step_out: Option<(Uuid, String, Option<Value>)> = sqlx::query_as(
        "SELECT id, tool_name, output_json FROM simmock_ai_workflow_steps WHERE task_id = $1 AND step_key = $2",
    )
    .bind(task_id)
    .bind(&effect.step_key)
    .fetch_optional(&mut **tx)
    .await?;
    let (step_id, step_tool_name, step_output) = step_out.ok_or_else(|| {
        ServerError::conflict(
            "该副作用对应的步骤不存在，不支持自动撤回",
            "Workflow step for this effect no longer exists; cannot undo",
        )
    })?;
    let action_id = step_output
        .and_then(|v| v.get("action_id").and_then(Value::as_str).map(str::to_string))
        .and_then(|s| Uuid::parse_str(s.trim()).ok())
        .ok_or_else(|| {
            ServerError::conflict(
                "该副作用缺少本地快照动作记录（如通过人工核对 mark_succeeded 完成），不支持自动撤回",
                "Effect has no local undoable action snapshot",
            )
        })?;

    let action_row: (Option<Value>, Option<Value>, Option<Uuid>) = sqlx::query_as(
        "SELECT snapshot_before, snapshot_after, project_id FROM simmock_ai_actions WHERE id = $1 FOR UPDATE",
    )
    .bind(action_id)
    .fetch_one(&mut **tx)
    .await?;

    let snap_before = action_row.0.unwrap_or(Value::Null);
    let snap_after = action_row.1.unwrap_or(Value::Null);
    let action_project_id = action_row.2;
    let kind = snap_after
        .get("kind")
        .or_else(|| snap_before.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    undo_workflow_effect_tx(
        tx,
        principal,
        &snap_before,
        &snap_after,
        step_id,
        request_id,
        client_ip,
    )
    .await?;

    sqlx::query(
        "UPDATE simmock_ai_actions SET action_type = 'undone', status = 'undone', undone_at = NOW() WHERE id = $1",
    )
    .bind(action_id)
    .execute(&mut **tx)
    .await?;

    sqlx::query(
        "UPDATE simmock_ai_workflow_effects SET state = 'undone', updated_at = NOW() WHERE id = $1",
    )
    .bind(effect.id)
    .execute(&mut **tx)
    .await?;

    sqlx::query(
        "UPDATE simmock_ai_workflow_effect_scopes
         SET epoch = epoch - 1, state_version = state_version + 1, updated_at = NOW()
         WHERE id = $1",
    )
    .bind(scope.id)
    .execute(&mut **tx)
    .await?;
    scope.epoch -= 1;
    scope.state_version += 1;

    sqlx::query(
        "UPDATE simmock_ai_workflow_steps
         SET status = $3, approval_digest = NULL, approved_at = NULL, updated_at = NOW()
         WHERE task_id = $1 AND step_key = $2",
    )
    .bind(task_id)
    .bind(&effect.step_key)
    .bind(next_step_status)
    .execute(&mut **tx)
    .await?;

    Ok(UndoneEffectOutcome {
        kind,
        tool_name: effect.tool_name.clone().unwrap_or(step_tool_name),
        action_project_id,
    })
}

/// `POST /api/ai/workflows/tasks/{task_id}/effects/{effect_id}/undo` — strict LIFO epoch-guarded undo.
pub async fn undo_workflow_effect(
    ctx: &RequestContext,
    task_id_raw: &str,
    effect_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let effect_id = parse_uuid_param(effect_id_raw, "副作用 ID", "effect_id")?;
    let task_meta = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;

    // Collect candidate project IDs touched by this effect (handles cross-project steps like create_project).
    let mut candidate_pids: BTreeSet<Uuid> = BTreeSet::new();
    if let Some(pid) = task_meta.project_id {
        candidate_pids.insert(pid);
    }
    let eff_step_key: Option<String> = sqlx::query_scalar(
        "SELECT step_key FROM simmock_ai_workflow_effects WHERE id = $1 AND task_id = $2",
    )
    .bind(effect_id)
    .bind(task_id)
    .fetch_optional(&ctx.state.pool)
    .await?;
    if let Some(step_key) = eff_step_key {
        let step_out: Option<Value> = sqlx::query_scalar(
            "SELECT output_json FROM simmock_ai_workflow_steps WHERE task_id = $1 AND step_key = $2",
        )
        .bind(task_id)
        .bind(&step_key)
        .fetch_optional(&ctx.state.pool)
        .await?
        .flatten();
        if let Some(out) = step_out {
            if let Some(pid) = out
                .get("project_id")
                .and_then(Value::as_str)
                .and_then(|raw| Uuid::parse_str(raw.trim()).ok())
            {
                candidate_pids.insert(pid);
            }
            if let Some(aid) = out
                .get("action_id")
                .and_then(Value::as_str)
                .and_then(|raw| Uuid::parse_str(raw.trim()).ok())
            {
                let action_pid: Option<Uuid> = sqlx::query_scalar(
                    "SELECT project_id FROM simmock_ai_actions WHERE id = $1",
                )
                .bind(aid)
                .fetch_optional(&ctx.state.pool)
                .await?
                .flatten();
                if let Some(pid) = action_pid {
                    candidate_pids.insert(pid);
                }
            }
        }
    }
    for pid in &candidate_pids {
        let found: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM simmock_projects WHERE id = $1")
                .bind(*pid)
                .fetch_optional(&ctx.state.pool)
                .await?;
        if found.is_some() {
            let proj = resolve_project(&ctx.state.pool, &pid.to_string()).await?;
            authorize_project_access(&ctx.state.pool, &principal, &proj, ProjectRole::Member)
                .await?;
        }
    }

    // Canonical lock order: projects -> tasks -> steps -> effects -> scopes (P1-7, P1-18).
    let mut tx = ctx.state.pool.begin().await?;
    let pid_list: Vec<Uuid> = candidate_pids.iter().copied().collect();
    if !pid_list.is_empty() {
        let _locked_pids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM simmock_projects WHERE id = ANY($1) ORDER BY id ASC FOR UPDATE",
        )
        .bind(&pid_list)
        .fetch_all(&mut *tx)
        .await?;
    }
    let locked_task_status: String = sqlx::query_scalar(
        "SELECT status FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    if task_status_blocks_undo(&locked_task_status) {
        return Err(ServerError::conflict(
            "当前任务状态不允许直接撤回副作用（仅非运行且非取消/待核对态支持单步撤回）",
            "Effect undo is blocked for the current task status",
        ));
    }

    let locked_steps = sqlx::query_as::<_, WorkflowStepRow>(
        "SELECT id, task_id, step_key, tool_name, input_json, dependency_keys, status,
                TRIM(approval_digest) AS approval_digest, approved_at, output_json,
                error_code, error_detail, attempts, idempotency_key,
                TRIM(impact_digest) AS impact_digest, body_text, started_at, finished_at,
                created_at, updated_at
         FROM simmock_ai_workflow_steps
         WHERE task_id = $1
         ORDER BY created_at ASC, step_key ASC
         FOR UPDATE",
    )
    .bind(task_id)
    .fetch_all(&mut *tx)
    .await?;

    let effect = sqlx::query_as::<_, WorkflowEffectRow>(
        "SELECT id, effect_identity, task_id, step_key, effect_ordinal, generation, tool_name,
                TRIM(input_digest) AS input_digest, state, attempt_no, scope_epoch,
                reconcile_kind, approval_record_id, effect_scope_key, user_id, conversation_id,
                dispatched_at, finished_at, created_at, updated_at
         FROM simmock_ai_workflow_effects
         WHERE id = $1 AND task_id = $2
         FOR UPDATE",
    )
    .bind(effect_id)
    .bind(task_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("副作用记录不存在", "Workflow effect not found"))?;

    if effect.state != "succeeded" {
        return Err(ServerError::conflict(
            "仅已完成 (succeeded) 的副作用支持撤回",
            "Only succeeded effects can be undone",
        ));
    }

    if has_completed_dependent_step(&locked_steps, &effect.step_key) {
        return Err(ServerError::conflict(
            "请先按倒序撤回依赖本步骤的后续已完成步骤",
            "Undo completed dependent steps first before undoing this step",
        ));
    }

    let mut scope = sqlx::query_as::<_, EffectScopeRow>(
        "SELECT id, user_id, effect_scope_key, active_effect_id, epoch, state_version, updated_at
         FROM simmock_ai_workflow_effect_scopes
         WHERE user_id = $1 AND effect_scope_key = $2
         FOR UPDATE",
    )
    .bind(user.user_id)
    .bind(&effect.effect_scope_key)
    .fetch_one(&mut *tx)
    .await?;

    let outcome = undo_single_effect_in_tx(
        &mut tx,
        &principal,
        task_id,
        &effect,
        &mut scope,
        "awaiting_approval",
        &ctx.request_id,
        ctx.client_ip.as_deref(),
    )
    .await?;

    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET status = 'awaiting_approval', completed_at = NULL, updated_at = NOW()
         WHERE id = $1
         RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                   goal, summary, plan_json, plan_version, status, cancel_requested,
                   pause_requested, revision, proposed_plan_json, proposed_revision,
                   replan_feedback, replan_error_json, replan_target_key, completed_at,
                   created_at, updated_at",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    let mut invalidate_pids = candidate_pids;
    if let Some(pid) = outcome.action_project_id {
        invalidate_pids.insert(pid);
    }
    for pid in invalidate_pids {
        ctx.state.invalidate_gateway_cache(pid).await;
    }
    let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
}

async fn fetch_task_row(
    pool: &sqlx::PgPool,
    task_id: Uuid,
) -> Result<WorkflowTaskRow, ServerError> {
    let task = sqlx::query_as::<_, WorkflowTaskRow>(
        "SELECT id, user_id, conversation_id, project_id, request_text, context_json,
                goal, summary, plan_json, plan_version, status, cancel_requested,
                pause_requested, revision, proposed_plan_json, proposed_revision,
                replan_feedback, replan_error_json, replan_target_key, completed_at,
                created_at, updated_at
         FROM simmock_ai_workflow_tasks WHERE id = $1",
    )
    .bind(task_id)
    .fetch_one(pool)
    .await?;
    Ok(task)
}

fn deterministic_replan_proposal(
    task: &WorkflowTaskRow,
    steps: &[WorkflowStepRow],
    feedback: &str,
    target_key: &str,
) -> Value {
    let mut proposed_steps = Vec::new();
    let mut changes = Vec::new();
    for step in steps {
        let deps: Vec<String> =
            serde_json::from_value(step.dependency_keys.clone()).unwrap_or_default();
        let mut input_val = step.input_json.clone();
        let change = if step.status == "completed" {
            "kept"
        } else if step.step_key == target_key {
            if let Some(obj) = input_val.as_object_mut() {
                if obj.get("name").and_then(Value::as_str).is_some() {
                    let base_name = obj
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("Revised");
                    obj.insert(
                        "name".into(),
                        Value::String(format!("{base_name} [Replanned]")),
                    );
                } else if obj.contains_key("response_body") {
                    obj.insert(
                        "response_body".into(),
                        Value::String(
                            json!({ "replanned": true, "feedback": feedback }).to_string(),
                        ),
                    );
                }
            }
            "changed"
        } else {
            "kept"
        };
        let meta = plan_step_meta(
            &task.plan_json,
            &step.step_key,
            &step.tool_name,
            &step.input_json,
        );
        let title = meta.title.clone();
        proposed_steps.push(json!({
            "step_key": step.step_key,
            "step_id": step.step_key,
            "tool_name": step.tool_name,
            "tool": step.tool_name,
            "input": input_val,
            "depends_on": deps,
            "title": title.clone(),
            "preview": meta.preview,
            "rationale": meta.rationale,
            "change": change
        }));
        changes.push(json!({
            "step_id": step.step_key,
            "step_key": step.step_key,
            "change": change,
            "title": title
        }));
    }
    let feedback_text = truncate_chars(feedback, 120);
    let summary = if feedback_text.is_empty() {
        "已根据当前上下文重新编排执行方案".to_string()
    } else {
        format!("已根据驳回说明重新编排：{feedback_text}")
    };
    json!({
        "goal": task.goal,
        "summary": summary,
        "outline": task.plan_json.get("outline").cloned().unwrap_or(Value::Null),
        "clarifications": task.plan_json.get("clarifications").cloned().unwrap_or_else(|| json!([])),
        "steps": proposed_steps,
        "changes": changes,
        "permission_denied": task.plan_json.get("permission_denied").cloned().unwrap_or_else(|| json!([])),
        "permission_message": task.plan_json.get("permission_message").cloned().unwrap_or(Value::Null),
        "replan_feedback": feedback,
        "replan_target_key": target_key,
        "source_plan_version": task.plan_version
    })
}

async fn compute_replan_proposal(
    state: &crate::state::AppState,
    principal: &AuthPrincipal,
    task: &WorkflowTaskRow,
    steps: &[WorkflowStepRow],
    feedback: &str,
    target_key: &str,
) -> Result<Value, ServerError> {
    let locale = task_locale(task);
    let selected = task_selected_config_id(task);
    let feedback_opt = (!feedback.trim().is_empty()).then_some(feedback.trim());
    let target_opt = (!target_key.trim().is_empty()).then_some(target_key.trim());
    match planner::resolve_planner_config(state, principal, selected, task.conversation_id).await {
        Ok(cfg) => {
            planner::replan_task_with_llm(
                state,
                principal,
                &cfg,
                task,
                steps,
                feedback_opt,
                target_opt,
                locale.as_deref(),
                None,
            )
            .await
        }
        Err(err) if err.code == "server.service_unavailable" && is_explicit_plan_task(task) => {
            Ok(deterministic_replan_proposal(task, steps, feedback, target_key))
        }
        Err(err) => Err(err),
    }
}

async fn store_replan_proposal_if_pending(
    pool: &sqlx::PgPool,
    task_id: Uuid,
    proposed: &Value,
) -> Result<Option<WorkflowTaskRow>, ServerError> {
    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET proposed_plan_json = $2, proposed_revision = revision,
             status = 'awaiting_plan_confirmation', replan_error_json = NULL, updated_at = NOW()
         WHERE id = $1 AND status = 'replanning' AND proposed_plan_json IS NULL
         RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                   goal, summary, plan_json, plan_version, status, cancel_requested,
                   pause_requested, revision, proposed_plan_json, proposed_revision,
                   replan_feedback, replan_error_json, replan_target_key, completed_at,
                   created_at, updated_at",
    )
    .bind(task_id)
    .bind(proposed)
    .fetch_optional(pool)
    .await?;
    Ok(updated)
}

fn spawn_replan_background(
    state: crate::state::AppState,
    principal: AuthPrincipal,
    task: WorkflowTaskRow,
) {
    tokio::spawn(async move {
        let result: Result<Value, ServerError> = async {
            let steps = fetch_task_steps(&state.pool, task.id).await?;
            let feedback = task.replan_feedback.clone().unwrap_or_default();
            let target_key = task.replan_target_key.clone().unwrap_or_default();
            compute_replan_proposal(&state, &principal, &task, &steps, &feedback, &target_key).await
        }
        .await;
        match result {
            Ok(proposed) => {
                let _ = store_replan_proposal_if_pending(&state.pool, task.id, &proposed).await;
            }
            Err(err) => {
                let err_json = json!({
                    "code": err.code,
                    "message_zh": err.message_zh,
                    "message_en": err.message_en,
                    "status_code": err.status.as_u16()
                });
                let _ = sqlx::query(
                    "UPDATE simmock_ai_workflow_tasks
                     SET replan_error_json = $2, updated_at = NOW()
                     WHERE id = $1 AND status = 'replanning'",
                )
                .bind(task.id)
                .bind(err_json)
                .execute(&state.pool)
                .await;
            }
        }
    });
}

/// `POST /api/ai/workflows/tasks/{task_id}/steps/{step_key}/reject`
pub async fn reject_workflow_step(
    ctx: &RequestContext,
    task_id_raw: &str,
    step_key_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let _ = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;
    let body: RejectStepRequest = ctx.parse_json()?;
    let feedback = body.feedback.trim().to_string();
    if feedback.is_empty() {
        return Err(ServerError::validation_failed(
            "驳回步骤必须填写原因 (feedback)",
            "Rejecting a step requires non-empty `feedback`",
        ));
    }

    let mut tx = ctx.state.pool.begin().await?;
    let task_status: String = sqlx::query_scalar(
        "SELECT status FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    if !matches!(
        task_status.as_str(),
        "awaiting_approval" | "queued" | "running" | "failed" | "paused"
    ) {
        return Err(ServerError::conflict(
            "当前任务状态不允许驳回步骤（例如待核对或已终态）",
            "Task status does not allow rejecting steps",
        ));
    }

    let affected = sqlx::query(
        "UPDATE simmock_ai_workflow_steps
         SET status = 'rejected', approval_digest = NULL, approved_at = NULL, updated_at = NOW()
         WHERE task_id = $1 AND step_key = $2
           AND status IN ('awaiting_approval', 'approved', 'pending', 'failed', 'rejected')",
    )
    .bind(task_id)
    .bind(step_key_raw.trim())
    .execute(&mut *tx)
    .await?;
    if affected.rows_affected() == 0 {
        return Err(ServerError::conflict(
            "步骤不存在或当前状态（如已成功/待核对/运行中）不可驳回",
            "Workflow step not found or cannot be rejected in current state",
        ));
    }

    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET status = 'replanning', replan_feedback = $2, replan_target_key = $3,
             proposed_plan_json = NULL, proposed_revision = NULL, replan_error_json = NULL,
             revision = revision + 1, updated_at = NOW()
         WHERE id = $1
         RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                   goal, summary, plan_json, plan_version, status, cancel_requested,
                   pause_requested, revision, proposed_plan_json, proposed_revision,
                   replan_feedback, replan_error_json, replan_target_key, completed_at,
                   created_at, updated_at",
    )
    .bind(task_id)
    .bind(&feedback)
    .bind(step_key_raw.trim())
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
    spawn_replan_background(ctx.state.clone(), principal.clone(), updated.clone());
    Ok(json_response(StatusCode::OK, &full))
}

/// `POST /api/ai/workflows/tasks/{task_id}/steps/{step_key}/retry`
pub async fn retry_workflow_step(
    ctx: &RequestContext,
    task_id_raw: &str,
    step_key_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let _ = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;

    let mut tx = ctx.state.pool.begin().await?;
    let task_status: String = sqlx::query_scalar(
        "SELECT status FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    if !matches!(
        task_status.as_str(),
        "failed" | "awaiting_approval" | "queued" | "running" | "paused"
    ) {
        return Err(ServerError::conflict(
            "当前任务状态不允许重试步骤（如已完成、已取消、待核对或重规划中）",
            "Task status does not allow step retry",
        ));
    }

    let amb: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_ai_workflow_effects WHERE task_id = $1 AND step_key = $2 AND state = 'ambiguous' FOR UPDATE",
    )
    .bind(task_id)
    .bind(step_key_raw.trim())
    .fetch_optional(&mut *tx)
    .await?;
    if amb.is_some() {
        return Err(ServerError::conflict(
            "步骤存在未核对的 ambiguous 副作用，请先调用 reconcile",
            "Cannot retry step with unresolved ambiguous effect; call reconcile first",
        ));
    }

    let step_res = sqlx::query(
        "UPDATE simmock_ai_workflow_steps
         SET status = 'awaiting_approval', error_code = NULL, error_detail = NULL,
             approval_digest = NULL, approved_at = NULL, updated_at = NOW()
         WHERE task_id = $1 AND step_key = $2 AND status IN ('failed', 'rejected')",
    )
    .bind(task_id)
    .bind(step_key_raw.trim())
    .execute(&mut *tx)
    .await?;
    if step_res.rows_affected() == 0 {
        return Err(ServerError::conflict(
            "步骤不存在或当前不处于 failed / rejected 可重试状态",
            "Workflow step not found or not in failed/rejected state for retry",
        ));
    }

    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET status = 'awaiting_approval', updated_at = NOW()
         WHERE id = $1
         RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                   goal, summary, plan_json, plan_version, status, cancel_requested,
                   pause_requested, revision, proposed_plan_json, proposed_revision,
                   replan_feedback, replan_error_json, replan_target_key, completed_at,
                   created_at, updated_at",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
}

/// `POST /api/ai/workflows/tasks/{task_id}/replan/run`
pub async fn run_replan(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let task = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;

    if task.status == "awaiting_plan_confirmation" || task.proposed_plan_json.is_some() {
        let full = assemble_task_payload(&ctx.state.pool, &principal, &task).await?;
        return Ok(json_response(StatusCode::OK, &full));
    }
    if task.status != "replanning" {
        return Err(ServerError::conflict(
            "仅 replanning 状态可生成重排提案",
            "Only `replanning` tasks can run replan",
        ));
    }

    let steps = fetch_task_steps(&ctx.state.pool, task_id).await?;
    let feedback = task.replan_feedback.clone().unwrap_or_default();
    let target_key = task.replan_target_key.clone().unwrap_or_default();
    let state_clone = ctx.state.clone();
    let principal_clone = principal.clone();
    let task_clone = task.clone();
    let steps_clone = steps.clone();
    let feedback_clone = feedback.clone();
    let target_clone = target_key.clone();
    let proposed = match tokio::spawn(async move {
        compute_replan_proposal(
            &state_clone,
            &principal_clone,
            &task_clone,
            &steps_clone,
            &feedback_clone,
            &target_clone,
        )
        .await
    })
    .await
    .map_err(|_| ServerError::internal_error())?
    {
        Ok(proposed) => proposed,
        Err(err) => {
            let err_json = json!({
                "code": err.code,
                "message_zh": err.message_zh,
                "message_en": err.message_en,
                "status_code": err.status.as_u16()
            });
            let _ = sqlx::query(
                "UPDATE simmock_ai_workflow_tasks
                 SET replan_error_json = $2, updated_at = NOW()
                 WHERE id = $1 AND status = 'replanning'",
            )
            .bind(task_id)
            .bind(err_json)
            .execute(&ctx.state.pool)
            .await;
            return Err(err);
        }
    };
    let updated = match store_replan_proposal_if_pending(&ctx.state.pool, task_id, &proposed).await? {
        Some(row) => row,
        None => fetch_task_row(&ctx.state.pool, task_id).await?,
    };
    let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
}

/// `POST /api/ai/workflows/tasks/{task_id}/replan/confirm`
pub async fn confirm_replan(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let _ = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;
    let body: RevisionRequest = ctx.parse_json()?;

    let mut tx = ctx.state.pool.begin().await?;
    let task = sqlx::query_as::<_, WorkflowTaskRow>(
        "SELECT id, user_id, conversation_id, project_id, request_text, context_json,
                goal, summary, plan_json, plan_version, status, cancel_requested,
                pause_requested, revision, proposed_plan_json, proposed_revision,
                replan_feedback, replan_error_json, replan_target_key, completed_at,
                created_at, updated_at
         FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;

    if task.revision != body.revision {
        return Err(ServerError::conflict(
            "任务版本已变更 (revision mismatch)",
            "Workflow task revision mismatch",
        ));
    }
    if !matches!(
        task.status.as_str(),
        "replanning" | "awaiting_plan_confirmation"
    ) {
        return Err(ServerError::conflict(
            "当前任务状态不允许确认重排提案",
            "Task status does not allow confirming a replan proposal",
        ));
    }
    let Some(mut proposed_plan) = task.proposed_plan_json.clone() else {
        return Err(ServerError::conflict(
            "当前没有待确认的重排提案",
            "No proposed replan to confirm",
        ));
    };
    if let (Some(obj), Some(existing)) = (proposed_plan.as_object_mut(), task.plan_json.as_object()) {
        for key in [
            "plan_source",
            "explicit_steps",
            "selected_config_id",
            "locale",
            "kind",
            "intent_reason",
        ] {
            if !obj.contains_key(key) {
                if let Some(value) = existing.get(key) {
                    obj.insert(key.to_string(), value.clone());
                }
            }
        }
    }
    let proposed_steps: Vec<PlannedStepInput> =
        serde_json::from_value(proposed_plan["steps"].clone())
            .map_err(|_| ServerError::internal_error())?;
    validate_step_dag(&proposed_steps)?;

    let next_ver = task.plan_version + 1;
    let next_rev = task.revision + 1;

    // Preserve succeeded steps intact! Only update non-succeeded steps cleanly.
    for st in &proposed_steps {
        let existing_status: Option<String> = sqlx::query_scalar(
            "SELECT status FROM simmock_ai_workflow_steps WHERE task_id = $1 AND step_key = $2 FOR UPDATE",
        )
        .bind(task_id)
        .bind(&st.step_key)
        .fetch_optional(&mut *tx)
        .await?;

        if existing_status.as_deref() == Some("completed") {
            continue;
        }
        let target_status = if st.tool_name == "workflow.manual_checkpoint" {
            "pending"
        } else {
            "awaiting_approval"
        };
        if existing_status.is_some() {
            sqlx::query(
                "UPDATE simmock_ai_workflow_steps
                 SET tool_name = $3, input_json = $4, dependency_keys = $5,
                     status = $6, approval_digest = NULL, approved_at = NULL,
                     updated_at = NOW()
                 WHERE task_id = $1 AND step_key = $2",
            )
            .bind(task_id)
            .bind(&st.step_key)
            .bind(&st.tool_name)
            .bind(&st.input)
            .bind(json!(st.depends_on))
            .bind(target_status)
            .execute(&mut *tx)
            .await?;
        } else {
            let idem = format!("wf:{}:v{}:{}", task_id, next_ver, st.step_key);
            sqlx::query(
                "INSERT INTO simmock_ai_workflow_steps (
                    task_id, step_key, tool_name, input_json, dependency_keys,
                    status, idempotency_key
                 )
                 VALUES ($1, $2, $3, $4, $5, $6, $7)",
            )
            .bind(task_id)
            .bind(&st.step_key)
            .bind(&st.tool_name)
            .bind(&st.input)
            .bind(json!(st.depends_on))
            .bind(target_status)
            .bind(&idem)
            .execute(&mut *tx)
            .await?;
        }
    }

    sqlx::query(
        "INSERT INTO simmock_ai_workflow_plan_history (task_id, plan_version, revision, plan_json, reason)
         VALUES ($1, $2, $3, $4, 'replan_confirmed')",
    )
    .bind(task_id)
    .bind(next_ver)
    .bind(next_rev)
    .bind(&proposed_plan)
    .execute(&mut *tx)
    .await?;

    let new_summary = proposed_plan["summary"]
        .as_str()
        .unwrap_or(&task.summary)
        .to_string();
    let new_goal = proposed_plan["goal"]
        .as_str()
        .unwrap_or(&task.goal)
        .to_string();

    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET summary = $2, plan_json = $3, plan_version = $4, revision = $5,
             goal = $6, status = 'awaiting_approval',
             proposed_plan_json = NULL, proposed_revision = NULL,
             replan_error_json = NULL, updated_at = NOW()
         WHERE id = $1
         RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                   goal, summary, plan_json, plan_version, status, cancel_requested,
                   pause_requested, revision, proposed_plan_json, proposed_revision,
                   replan_feedback, replan_error_json, replan_target_key, completed_at,
                   created_at, updated_at",
    )
    .bind(task_id)
    .bind(&new_summary)
    .bind(&proposed_plan)
    .bind(next_ver)
    .bind(next_rev)
    .bind(&new_goal)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
}

/// `POST /api/ai/workflows/tasks/{task_id}/replan/reject`
pub async fn reject_replan(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let _ = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;

    let mut tx = ctx.state.pool.begin().await?;
    let task_status: String = sqlx::query_scalar(
        "SELECT status FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    if !matches!(
        task_status.as_str(),
        "replanning" | "awaiting_plan_confirmation"
    ) {
        return Err(ServerError::conflict(
            "仅处于 replanning 或 awaiting_plan_confirmation 状态的任务可执行重规划驳回",
            "Only tasks in `replanning` or `awaiting_plan_confirmation` status can reject replan",
        ));
    }

    sqlx::query(
        "UPDATE simmock_ai_workflow_steps
         SET status = 'awaiting_approval', updated_at = NOW()
         WHERE task_id = $1 AND status = 'rejected'",
    )
    .bind(task_id)
    .execute(&mut *tx)
    .await?;

    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET status = 'awaiting_approval', proposed_plan_json = NULL, proposed_revision = NULL,
             replan_feedback = NULL, replan_target_key = NULL, replan_error_json = NULL,
             updated_at = NOW()
         WHERE id = $1
         RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                   goal, summary, plan_json, plan_version, status, cancel_requested,
                   pause_requested, revision, proposed_plan_json, proposed_revision,
                   replan_feedback, replan_error_json, replan_target_key, completed_at,
                   created_at, updated_at",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
}

/// `POST /api/ai/workflows/tasks/{task_id}/pause`
pub async fn pause_workflow_task(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let _ = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;

    let mut tx = ctx.state.pool.begin().await?;
    let current_status: String = sqlx::query_scalar(
        "SELECT status FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    if !matches!(
        current_status.as_str(),
        "awaiting_approval" | "queued" | "running" | "failed"
    ) {
        return Err(ServerError::conflict(
            "当前任务状态不允许暂停（需处于待审批、执行中或失败态）",
            "Task cannot be paused in its current state",
        ));
    }

    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET pause_requested = TRUE, status = 'paused', updated_at = NOW()
         WHERE id = $1
         RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                   goal, summary, plan_json, plan_version, status, cancel_requested,
                   pause_requested, revision, proposed_plan_json, proposed_revision,
                   replan_feedback, replan_error_json, replan_target_key, completed_at,
                   created_at, updated_at",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
}

/// `POST /api/ai/workflows/tasks/{task_id}/resume`
pub async fn resume_workflow_task(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let _ = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;

    let mut tx = ctx.state.pool.begin().await?;
    let current_status: String = sqlx::query_scalar(
        "SELECT status FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    if current_status != "paused" {
        return Err(ServerError::conflict(
            "仅已暂停 (paused) 的任务可以恢复执行",
            "Only paused tasks can be resumed",
        ));
    }

    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET pause_requested = FALSE, status = 'awaiting_approval', updated_at = NOW()
         WHERE id = $1
         RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                   goal, summary, plan_json, plan_version, status, cancel_requested,
                   pause_requested, revision, proposed_plan_json, proposed_revision,
                   replan_feedback, replan_error_json, replan_target_key, completed_at,
                   created_at, updated_at",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
}

#[derive(Debug, Default, Deserialize)]
struct CancelWorkflowTaskRequest {
    #[serde(default)]
    rollback: bool,
}

/// `POST /api/ai/workflows/tasks/{task_id}/cancel`
pub async fn cancel_workflow_task(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let task_meta = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;

    let req: CancelWorkflowTaskRequest = if ctx.body.iter().all(|b| b.is_ascii_whitespace()) {
        CancelWorkflowTaskRequest::default()
    } else {
        serde_json::from_slice(&ctx.body).map_err(|_| {
            ServerError::bad_request(
                "请求体 JSON 格式或字段类型无效",
                "Invalid JSON request body or field type",
            )
        })?
    };

    if !req.rollback {
        let mut tx = ctx.state.pool.begin().await?;
        let current_status: String = sqlx::query_scalar(
            "SELECT status FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
        )
        .bind(task_id)
        .fetch_one(&mut *tx)
        .await?;

        if matches!(
            current_status.as_str(),
            "awaiting_reconciliation" | "awaiting_reconcile"
        ) {
            return Err(ServerError::conflict(
                "任务处于待核对 (awaiting_reconciliation) 状态，禁止直接取消，请先完成 Reconcile",
                "Task is awaiting reconcile and cannot be cancelled until reconciled",
            ));
        }

        let updated = sqlx::query_as::<_, WorkflowTaskRow>(
            "UPDATE simmock_ai_workflow_tasks
             SET cancel_requested = CASE WHEN status = 'completed' THEN cancel_requested ELSE TRUE END,
                 status = CASE WHEN status = 'completed' THEN status ELSE 'cancelled' END,
                 updated_at = NOW()
             WHERE id = $1
             RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                       goal, summary, plan_json, plan_version, status, cancel_requested,
                       pause_requested, revision, proposed_plan_json, proposed_revision,
                       replan_feedback, replan_error_json, replan_target_key, completed_at,
                       created_at, updated_at",
        )
        .bind(task_id)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;

        let full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
        return Ok(json_response(StatusCode::OK, &full));
    }

    // Collect candidate project IDs touched by this task so cross-project steps (e.g. create_project)
    // undergo Member authorization and canonical row locking before transaction work starts.
    let mut candidate_pids: BTreeSet<Uuid> = BTreeSet::new();
    if let Some(pid) = task_meta.project_id {
        candidate_pids.insert(pid);
    }
    let step_snapshots = fetch_task_steps(&ctx.state.pool, task_id).await?;
    let mut action_ids: Vec<Uuid> = Vec::new();
    for s in &step_snapshots {
        if let Some(pid) = s
            .output_json
            .as_ref()
            .and_then(|o| o.get("project_id"))
            .and_then(Value::as_str)
            .and_then(|raw| Uuid::parse_str(raw.trim()).ok())
        {
            candidate_pids.insert(pid);
        }
        if let Some(aid) = step_action_id(s) {
            action_ids.push(aid);
        }
    }
    if !action_ids.is_empty() {
        let action_pids: Vec<Option<Uuid>> = sqlx::query_scalar(
            "SELECT project_id FROM simmock_ai_actions WHERE id = ANY($1)",
        )
        .bind(&action_ids)
        .fetch_all(&ctx.state.pool)
        .await?;
        for pid in action_pids.into_iter().flatten() {
            candidate_pids.insert(pid);
        }
    }
    for pid in &candidate_pids {
        let found: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM simmock_projects WHERE id = $1")
                .bind(*pid)
                .fetch_optional(&ctx.state.pool)
                .await?;
        if found.is_some() {
            let proj = resolve_project(&ctx.state.pool, &pid.to_string()).await?;
            authorize_project_access(&ctx.state.pool, &principal, &proj, ProjectRole::Member)
                .await?;
        }
    }

    // Canonical lock order: projects -> tasks -> steps -> effects -> scopes.
    let mut tx = ctx.state.pool.begin().await?;
    let pid_list: Vec<Uuid> = candidate_pids.iter().copied().collect();
    if !pid_list.is_empty() {
        let _locked_pids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM simmock_projects WHERE id = ANY($1) ORDER BY id ASC FOR UPDATE",
        )
        .bind(&pid_list)
        .fetch_all(&mut *tx)
        .await?;
    }

    let current_status: String = sqlx::query_scalar(
        "SELECT status FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;

    if matches!(
        current_status.as_str(),
        "awaiting_reconciliation" | "awaiting_reconcile"
    ) {
        return Err(ServerError::conflict(
            "任务处于待核对 (awaiting_reconciliation) 状态，禁止直接取消，请先完成 Reconcile",
            "Task is awaiting reconcile and cannot be cancelled until reconciled",
        ));
    }
    if current_status == "completed" {
        return Err(ServerError::conflict(
            "已完成的任务不支持取消回滚，请直接在步骤卡按倒序单步撤回",
            "Completed tasks cannot be cancelled with rollback; undo individual steps in reverse order instead",
        ));
    }
    if matches!(
        current_status.as_str(),
        "cancelled" | "cancelled_with_effect"
    ) {
        return Err(ServerError::conflict(
            "任务已取消，无法再执行取消回滚",
            "Task is already cancelled and cannot be rolled back again",
        ));
    }

    let locked_steps = sqlx::query_as::<_, WorkflowStepRow>(
        "SELECT id, task_id, step_key, tool_name, input_json, dependency_keys, status,
                TRIM(approval_digest) AS approval_digest, approved_at, output_json,
                error_code, error_detail, attempts, idempotency_key,
                TRIM(impact_digest) AS impact_digest, body_text, started_at, finished_at,
                created_at, updated_at
         FROM simmock_ai_workflow_steps
         WHERE task_id = $1
         ORDER BY created_at ASC, step_key ASC
         FOR UPDATE",
    )
    .bind(task_id)
    .fetch_all(&mut *tx)
    .await?;

    let active_effect_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_ai_workflow_effects
         WHERE task_id = $1 AND state IN ('prepared', 'dispatched', 'ambiguous')",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    if active_effect_count > 0 {
        return Err(ServerError::conflict(
            "任务仍有正在执行或待核对的副作用，无法执行取消回滚",
            "Task still has active or ambiguous effects; cannot cancel with rollback",
        ));
    }

    let locked_effects = sqlx::query_as::<_, WorkflowEffectRow>(
        "SELECT id, effect_identity, task_id, step_key, effect_ordinal, generation, tool_name,
                TRIM(input_digest) AS input_digest, state, attempt_no, scope_epoch,
                reconcile_kind, approval_record_id, effect_scope_key, user_id, conversation_id,
                dispatched_at, finished_at, created_at, updated_at
         FROM simmock_ai_workflow_effects
         WHERE task_id = $1 AND state = 'succeeded'
         ORDER BY COALESCE(finished_at, created_at) DESC, created_at DESC, scope_epoch DESC, effect_ordinal DESC
         FOR UPDATE",
    )
    .bind(task_id)
    .fetch_all(&mut *tx)
    .await?;

    let scope_keys: Vec<String> = locked_effects
        .iter()
        .map(|e| e.effect_scope_key.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut scopes_by_key: HashMap<String, EffectScopeRow> = HashMap::new();
    if !scope_keys.is_empty() {
        let locked_scopes = sqlx::query_as::<_, EffectScopeRow>(
            "SELECT id, user_id, effect_scope_key, active_effect_id, epoch, state_version, updated_at
             FROM simmock_ai_workflow_effect_scopes
             WHERE user_id = $1 AND effect_scope_key = ANY($2)
             ORDER BY effect_scope_key ASC
             FOR UPDATE",
        )
        .bind(user.user_id)
        .bind(&scope_keys)
        .fetch_all(&mut *tx)
        .await?;
        for sc in locked_scopes {
            scopes_by_key.insert(sc.effect_scope_key.clone(), sc);
        }
    }

    let ordered_effects = order_succeeded_effects_lifo(&locked_effects, &locked_steps);

    let mut undone_step_keys: Vec<String> = Vec::new();
    let mut undone_count: usize = 0;
    let mut skipped: Vec<Value> = Vec::new();
    let mut invalidate_pids = candidate_pids;

    for eff in ordered_effects {
        let Some(scope) = scopes_by_key.get_mut(&eff.effect_scope_key) else {
            return Err(ServerError::conflict(
                format!("步骤 `{}` 所在作用域状态缺失，无法回滚，请选择仅取消任务", eff.step_key),
                format!("Scope missing for step `{}`; rollback blocked, cancel without rollback instead", eff.step_key),
            ));
        };
        let outcome = undo_single_effect_in_tx(
            &mut tx,
            &principal,
            task_id,
            eff,
            scope,
            "undone",
            &ctx.request_id,
            ctx.client_ip.as_deref(),
        )
        .await?;
        if let Some(pid) = outcome.action_project_id {
            invalidate_pids.insert(pid);
        }
        if matches!(
            outcome.kind.as_str(),
            "bank_operation_prefill" | "workflow.manual_checkpoint" | "try_send"
        ) {
            let (reason, reason_en) = non_mutating_skip_reason(&outcome.kind);
            skipped.push(json!({
                "step_key": eff.step_key,
                "tool_name": outcome.tool_name,
                "reason": reason,
                "reason_en": reason_en
            }));
        } else {
            undone_count += 1;
            undone_step_keys.push(eff.step_key.clone());
        }
    }

    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET cancel_requested = TRUE, status = 'cancelled', completed_at = NULL, updated_at = NOW()
         WHERE id = $1
         RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                   goal, summary, plan_json, plan_version, status, cancel_requested,
                   pause_requested, revision, proposed_plan_json, proposed_revision,
                   replan_feedback, replan_error_json, replan_target_key, completed_at,
                   created_at, updated_at",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "ai_workflow.cancel_rollback", "ai_workflow_task")
            .with_project_id(updated.project_id)
            .with_target_id(task_id.to_string())
            .with_detail(json!({
                "task_id": task_id,
                "undone_count": undone_count,
                "undone_step_keys": &undone_step_keys,
                "skipped_count": skipped.len(),
                "ai_actor": principal.actor_label()
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    for pid in invalidate_pids {
        ctx.state.invalidate_gateway_cache(pid).await;
    }

    let mut full = assemble_task_payload(&ctx.state.pool, &principal, &updated).await?;
    if let Some(obj) = full.as_object_mut() {
        obj.insert(
            "rollback".to_string(),
            json!({
                "requested": true,
                "undone_count": undone_count,
                "undone_step_keys": undone_step_keys,
                "skipped": skipped
            }),
        );
    }
    Ok(json_response(StatusCode::OK, &full))
}
