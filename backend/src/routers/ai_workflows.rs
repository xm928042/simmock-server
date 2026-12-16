use std::collections::HashMap;

use bytes::Bytes;
use http::header::{CACHE_CONTROL, CONTENT_TYPE};
use http::{HeaderValue, Response, StatusCode};
use http_body_util::Full;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::ai::workflow::{
    check_step_permissions, compute_allowed_actions, compute_step_four_digests,
    contains_unresolved_ref, execute_workflow_tool_tx, is_delete_tool, random_token_hex,
    resolve_step_refs, synthesize_default_plan_from_message, undo_workflow_effect_tx,
    validate_step_dag, verify_approval_digest_match, workflow_scope_key, ClarificationItem,
    EffectScopeRow, PlannedStepInput, WorkflowEffectRow, WorkflowStepRow, WorkflowTaskRow,
};
use crate::ai::{require_user_principal, sha256_hex};
use crate::auth::{authorize_project_access, resolve_project, AuthPrincipal, ProjectRole};
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{parse_uuid_param, validate_max_chars, RequestContext};

#[derive(Debug, Deserialize)]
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
}

#[derive(Debug, Deserialize)]
struct OutlineActionRequest {
    revision: i32,
    #[serde(default)]
    feedback: Option<String>,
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

fn sse_response(frames: String) -> Response<Full<Bytes>> {
    let mut resp = Response::new(Full::new(Bytes::from(frames)));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    resp
}

fn format_sse_event(event: &str, data: &Value) -> String {
    let s = serde_json::to_string(data).unwrap_or_else(|_| "{}".to_string());
    format!("event: {event}\ndata: {s}\n\n")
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

async fn assemble_task_payload(
    pool: &sqlx::PgPool,
    task: &WorkflowTaskRow,
) -> Result<Value, ServerError> {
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
    .bind(task.id)
    .fetch_all(pool)
    .await?;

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
    let outline = task.plan_json.get("outline").cloned();
    let clarifications = task
        .plan_json
        .get("clarifications")
        .cloned()
        .unwrap_or_else(|| json!([]));

    let step_json: Vec<Value> = steps
        .into_iter()
        .map(|s| {
            let grant_mode = if is_delete_tool(&s.tool_name) {
                "per_action"
            } else {
                "session_grantable"
            };
            json!({
                "id": s.id,
                "step_key": s.step_key,
                "tool_name": s.tool_name,
                "input": s.input_json,
                "depends_on": s.dependency_keys,
                "status": s.status,
                "approval_digest": s.approval_digest.filter(|v| !v.is_empty()),
                "approved_at": s.approved_at,
                "output": s.output_json,
                "error_code": s.error_code,
                "error_detail": s.error_detail,
                "attempts": s.attempts,
                "impact_digest": s.impact_digest.filter(|v| !v.is_empty()),
                "grant_mode": grant_mode,
                "has_body": s.body_text.is_some()
            })
        })
        .collect();

    Ok(json!({
        "id": task.id,
        "conversation_id": task.conversation_id,
        "project_id": task.project_id,
        "request_text": task.request_text,
        "goal": task.goal,
        "summary": task.summary,
        "plan": task.plan_json,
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
        "steps": step_json,
        "effects": effects,
        "effect_scopes": scopes,
        "completed_at": task.completed_at,
        "created_at": task.created_at,
        "updated_at": task.updated_at
    }))
}

async fn create_workflow_task_internal(
    ctx: &RequestContext,
) -> Result<(WorkflowTaskRow, Value), ServerError> {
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
        let conv_owner: Option<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM simmock_ai_conversations WHERE id = $1",
        )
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

    let (goal, summary, steps, clarifications) = if let Some(explicit_steps) = body.steps {
        let g: String = request_text.chars().take(200).collect();
        let sum = format!("Planned {} explicit workflow steps", explicit_steps.len());
        (g, sum, explicit_steps, body.clarifications.unwrap_or_default())
    } else {
        let (g, sum, st, mut cl) = synthesize_default_plan_from_message(&request_text);
        if let Some(extra_cl) = body.clarifications {
            cl = extra_cl;
        }
        (g, sum, st, cl)
    };

    validate_step_dag(&steps)?;

    let two_stage = body.two_stage.unwrap_or(true);
    let has_unresolved_clarification = clarifications.iter().any(|c| c.required && !c.answered);
    let initial_status = if two_stage {
        "awaiting_outline"
    } else if has_unresolved_clarification {
        "awaiting_clarification"
    } else {
        "awaiting_approval"
    };

    let outline = json!({
        "goal": goal,
        "summary": summary,
        "can_auto_steps": steps.iter().map(|s| json!({
            "title": s.step_key,
            "tool_hint": s.tool_name
        })).collect::<Vec<_>>(),
        "manual_checkpoints": [],
        "user_feedback_history": []
    });

    let plan_json = json!({
        "goal": goal,
        "summary": summary,
        "outline": outline,
        "clarifications": clarifications,
        "steps": steps
    });

    let mut tx = ctx.state.pool.begin().await?;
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
    .bind(user.user_id)
    .bind(body.conversation_id)
    .bind(project_id)
    .bind(&request_text)
    .bind(&body.context)
    .bind(&goal)
    .bind(&summary)
    .bind(&plan_json)
    .bind(initial_status)
    .fetch_one(&mut *tx)
    .await?;

    for step in &steps {
        let idem = format!("wf:{}:{}", task.id, step.step_key);
        let body_text = step
            .input
            .get("response_body")
            .and_then(Value::as_str)
            .map(str::to_string);
        sqlx::query(
            r#"
            INSERT INTO simmock_ai_workflow_steps (
                task_id, step_key, tool_name, input_json, dependency_keys,
                status, idempotency_key, body_text
            )
            VALUES ($1, $2, $3, $4, $5, 'awaiting_approval', $6, $7)
            "#,
        )
        .bind(task.id)
        .bind(&step.step_key)
        .bind(&step.tool_name)
        .bind(&step.input)
        .bind(json!(step.depends_on))
        .bind(&idem)
        .bind(body_text)
        .execute(&mut *tx)
        .await?;
    }

    sqlx::query(
        r#"
        INSERT INTO simmock_ai_workflow_plan_history (task_id, plan_version, revision, plan_json, reason)
        VALUES ($1, 1, 1, $2, 'initial_plan')
        "#,
    )
    .bind(task.id)
    .bind(&plan_json)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    let full = assemble_task_payload(&ctx.state.pool, &task).await?;
    Ok((task, full))
}

/// `POST /api/ai/workflows/plan`
pub async fn plan_workflow(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let (_task, full) = create_workflow_task_internal(ctx).await?;
    Ok(json_response(
        StatusCode::CREATED,
        &json!({
            "task": full.clone(),
            "conversation_id": full["conversation_id"],
            "plan": full["plan"],
            "issues": []
        }),
    ))
}

/// `POST /api/ai/workflows/plan/stream`
pub async fn plan_workflow_stream(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let (_task, full) = create_workflow_task_internal(ctx).await?;
    let mut frames = format_sse_event(
        "progress",
        &json!({ "stage": "compile_dag", "message": "Validated DAG workflow plan", "attempt": 1 }),
    );
    frames.push_str(&format_sse_event(
        "done",
        &json!({
            "task": full.clone(),
            "conversation_id": full["conversation_id"],
            "plan": full["plan"],
            "issues": []
        }),
    ));
    Ok(sse_response(frames))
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

    let rows = if let Some(pid) = filter_project_id {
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
    } else {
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
    };

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(assemble_task_payload(&ctx.state.pool, &row).await?);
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
    let full = assemble_task_payload(&ctx.state.pool, &task).await?;
    Ok(json_response(StatusCode::OK, &full))
}

async fn confirm_outline_internal(
    ctx: &RequestContext,
    task_id: Uuid,
) -> Result<Value, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let _ = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;
    let body: OutlineActionRequest = ctx.parse_json()?;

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
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let has_unresolved = clarifications.iter().any(|c| c.required && !c.answered);
    let next_status = if has_unresolved {
        "awaiting_clarification"
    } else {
        "awaiting_approval"
    };

    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET status = $2, revision = revision + 1, updated_at = NOW()
         WHERE id = $1
         RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                   goal, summary, plan_json, plan_version, status, cancel_requested,
                   pause_requested, revision, proposed_plan_json, proposed_revision,
                   replan_feedback, replan_error_json, replan_target_key, completed_at,
                   created_at, updated_at",
    )
    .bind(task_id)
    .bind(next_status)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    assemble_task_payload(&ctx.state.pool, &updated).await
}

/// `POST /api/ai/workflows/tasks/{task_id}/outline/confirm`
pub async fn confirm_outline(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let full = confirm_outline_internal(ctx, task_id).await?;
    Ok(json_response(StatusCode::OK, &full))
}

/// `POST /api/ai/workflows/tasks/{task_id}/outline/confirm/stream`
pub async fn confirm_outline_stream(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let full = confirm_outline_internal(ctx, task_id).await?;
    let mut frames = format_sse_event(
        "progress",
        &json!({ "stage": "outline_confirmed", "message": "Outline compiled into executable steps", "attempt": 1 }),
    );
    frames.push_str(&format_sse_event("done", &full));
    Ok(sse_response(frames))
}

async fn revise_outline_internal(
    ctx: &RequestContext,
    task_id: Uuid,
) -> Result<Value, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let _ = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;
    let body: OutlineActionRequest = ctx.parse_json()?;
    let feedback = body.feedback.as_deref().unwrap_or("").trim().to_string();
    if feedback.is_empty() {
        return Err(ServerError::validation_failed(
            "调整方案大纲必须填写反馈意见 (feedback)",
            "Revising outline requires non-empty `feedback`",
        ));
    }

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
    let new_summary = format!("{} (Revised: {feedback})", task.summary);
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
    assemble_task_payload(&ctx.state.pool, &updated).await
}

/// `POST /api/ai/workflows/tasks/{task_id}/outline/revise`
pub async fn revise_outline(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let full = revise_outline_internal(ctx, task_id).await?;
    Ok(json_response(StatusCode::OK, &full))
}

/// `POST /api/ai/workflows/tasks/{task_id}/outline/revise/stream`
pub async fn revise_outline_stream(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let full = revise_outline_internal(ctx, task_id).await?;
    let mut frames = format_sse_event(
        "progress",
        &json!({ "stage": "outline_revised", "message": "Outline updated with user feedback", "attempt": 1 }),
    );
    frames.push_str(&format_sse_event("done", &full));
    Ok(sse_response(frames))
}

/// `PUT /api/ai/workflows/tasks/{task_id}/plan` — full plan replacement with optimistic `revision`.
pub async fn replace_task_plan(
    ctx: &RequestContext,
    task_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let task_id = parse_uuid_param(task_id_raw, "任务 ID", "task_id")?;
    let _ = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;
    let body: ReplacePlanRequest = ctx.parse_json()?;
    if let Some(ref g) = body.goal {
        validate_max_chars(g.trim(), 1000, "计划目标 (goal)", "Plan goal")?;
    }
    if let Some(ref s) = body.summary {
        validate_max_chars(s.trim(), 2000, "计划摘要 (summary)", "Plan summary")?;
    }
    validate_step_dag(&body.steps)?;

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
        "awaiting_outline" | "awaiting_clarification" | "awaiting_approval" | "paused" | "failed"
    ) {
        return Err(ServerError::conflict(
            "当前任务状态不允许全量替换计划（运行中、已完成、已取消、待核对或重规划中请改用对应流程）",
            "Task status does not allow full plan replacement",
        ));
    }

    let protected_steps: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_ai_workflow_steps
         WHERE task_id = $1 AND status IN ('succeeded', 'ambiguous', 'running')",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    if protected_steps > 0 {
        return Err(ServerError::conflict(
            "当前计划中存在已成功、运行中或待核对步骤，拒绝直接替换计划；请先核对/撤回或使用 Replan",
            "Cannot replace plan while succeeded, running, or ambiguous steps exist; use replan or reconcile/undo first",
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
        sqlx::query(
            r#"
            INSERT INTO simmock_ai_workflow_steps (
                task_id, step_key, tool_name, input_json, dependency_keys,
                status, idempotency_key, body_text
            )
            VALUES ($1, $2, $3, $4, $5, 'awaiting_approval', $6, $7)
            "#,
        )
        .bind(task_id)
        .bind(&step.step_key)
        .bind(&step.tool_name)
        .bind(&step.input)
        .bind(json!(step.depends_on))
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
    let full = assemble_task_payload(&ctx.state.pool, &updated).await?;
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
        "awaiting_clarification"
    } else if task.status == "awaiting_clarification" {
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
    let full = assemble_task_payload(&ctx.state.pool, &updated).await?;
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

    if step.status == "succeeded" || step.status == "running" {
        return Err(ServerError::conflict(
            "已完成或执行中的步骤不允许直接修改输入",
            "Cannot patch input of a running or succeeded step",
        ));
    }

    let mut merged = step.input_json.as_object().cloned().unwrap_or_default();
    for (k, v) in body.input {
        merged.insert(k, v);
    }
    let merged_val = Value::Object(merged);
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

    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET revision = revision + 1, updated_at = NOW()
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
    let full = assemble_task_payload(&ctx.state.pool, &updated).await?;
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

    let step = sqlx::query_as::<_, WorkflowStepRow>(
        "SELECT id, task_id, step_key, tool_name, input_json, dependency_keys, status,
                TRIM(approval_digest) AS approval_digest, approved_at, output_json,
                error_code, error_detail, attempts, idempotency_key,
                TRIM(impact_digest) AS impact_digest, body_text, started_at, finished_at,
                created_at, updated_at
         FROM simmock_ai_workflow_steps
         WHERE task_id = $1 AND step_key = $2",
    )
    .bind(task_id)
    .bind(step_key_raw.trim())
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| ServerError::not_found("工作流步骤不存在", "Workflow step not found"))?;

    if is_delete_tool(&step.tool_name) {
        return Err(ServerError::validation_failed(
            "删除类步骤属于 per_action 严格审批，不允许预授权",
            "Delete steps require per_action approval and cannot be session-granted",
        ));
    }

    let _pid = check_step_permissions(&ctx.state.pool, &principal, task.project_id, &step.tool_name).await?;
    if let Some(cid) = task.conversation_id {
        let action = crate::ai::workflow::tool_required_permission_action(&step.tool_name);
        let scope_key = crate::ai::actions::compute_grant_scope_key(
            user.user_id,
            cid,
            task.project_id,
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
        .bind(task.project_id)
        .bind(&step.tool_name)
        .bind(action)
        .bind(&scope_key)
        .execute(&ctx.state.pool)
        .await?;
    }

    let full = assemble_task_payload(&ctx.state.pool, &task).await?;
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
        "awaiting_approval" | "running" | "failed" | "paused"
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
        if s.status == "succeeded" {
            if let Some(ref out) = s.output_json {
                outputs_by_key.insert(s.step_key.clone(), out.clone());
            }
        }
    }

    let mut step = all_steps
        .into_iter()
        .find(|s| s.step_key == step_key_raw.trim())
        .ok_or_else(|| ServerError::not_found("工作流步骤不存在", "Workflow step not found"))?;

    if matches!(step.status.as_str(), "succeeded" | "running" | "ambiguous") {
        return Err(ServerError::conflict(
            "已成功、运行中或待核对的步骤不可重新审批",
            "Step status (succeeded/running/ambiguous) cannot be approved",
        ));
    }

    let _pid = check_step_permissions(&ctx.state.pool, &principal, task.project_id, &step.tool_name).await?;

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

    let resolved_input = match resolve_step_refs(&step.input_json, &outputs_by_key) {
        Ok(val) if !contains_unresolved_ref(&val) => val,
        _ => {
            return Err(ServerError::conflict(
                "步骤参数包含未解析的 $ref 引用，请先执行前置依赖步骤后再审批",
                "Step input contains unresolved $ref placeholder; execute prerequisite steps before approving",
            ));
        }
    };

    let digests = compute_step_four_digests(
        &ctx.state.pool,
        &principal,
        task.project_id,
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

    tx.commit().await?;

    let mut full = assemble_task_payload(&ctx.state.pool, &task).await?;
    if let Some(obj) = full.as_object_mut() {
        obj.insert("digests".into(), json!(digests));
    }
    Ok(json_response(StatusCode::OK, &full))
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
        "paused" | "cancelled" | "awaiting_reconcile" | "replanning" | "completed"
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
    let mut succeeded_keys = std::collections::HashSet::new();
    for s in &steps {
        if s.status == "succeeded" {
            succeeded_keys.insert(s.step_key.clone());
            if let Some(ref out) = s.output_json {
                outputs_by_key.insert(s.step_key.clone(), out.clone());
            }
        }
    }

    let next_step = steps
        .iter()
        .find(|s| {
            matches!(s.status.as_str(), "approved" | "pending") && {
                s.dependency_keys
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .all(|dep| succeeded_keys.contains(dep))
                    })
                    .unwrap_or(true)
            }
        })
        .cloned()
        .ok_or_else(|| {
            ServerError::conflict(
                "当前没有可执行且已获批的就绪步骤",
                "No approved ready workflow step to execute",
            )
        })?;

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

    let proj_id = check_step_permissions(&ctx.state.pool, &principal, task.project_id, &next_step.tool_name).await?;
    let resolved_input = resolve_step_refs(&next_step.input_json, &outputs_by_key)?;
    let live_digests = compute_step_four_digests(
        &ctx.state.pool,
        &principal,
        task.project_id,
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
    let scope_key = workflow_scope_key(task.project_id);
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
             SET status = 'awaiting_reconcile', updated_at = NOW()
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
        let full = assemble_task_payload(&ctx.state.pool, &updated).await?;
        return Ok(json_response(StatusCode::OK, &full));
    }

    let (target_type, target_id, output_json, snap_before, snap_after) =
        execute_workflow_tool_tx(&mut tx, proj_id, &next_step.tool_name, &resolved_input).await?;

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
    .bind(task.project_id)
    .bind(&next_step.tool_name)
    .bind(&target_type)
    .bind(target_id)
    .bind(&live_digests.input_digest)
    .bind(&resolved_input)
    .bind(&snap_before)
    .bind(&snap_after)
    .fetch_one(&mut *tx)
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
         SET status = 'succeeded', output_json = $2, attempts = attempts + 1,
             started_at = COALESCE(started_at, NOW()), finished_at = NOW(), updated_at = NOW()
         WHERE id = $1",
    )
    .bind(next_step.id)
    .bind(&full_output)
    .execute(&mut *tx)
    .await?;

    let remaining_incomplete: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_ai_workflow_steps
         WHERE task_id = $1 AND status NOT IN ('succeeded', 'skipped')",
    )
    .bind(task.id)
    .fetch_one(&mut *tx)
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
        sqlx::query_as::<_, WorkflowTaskRow>(
            "UPDATE simmock_ai_workflow_tasks
             SET status = 'running', updated_at = NOW()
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
    };

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(proj_id).await;
    let full = assemble_task_payload(&ctx.state.pool, &updated).await?;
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
    if locked_task_status != "awaiting_reconcile" {
        return Err(ServerError::conflict(
            "仅处于待核对 (awaiting_reconcile) 状态的任务可以执行 Reconcile",
            "Task can only be reconciled when status is `awaiting_reconcile`",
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
                 SET status = 'succeeded', finished_at = NOW(), updated_at = NOW()
                 WHERE task_id = $1 AND step_key = $2",
            )
            .bind(task_id)
            .bind(&effect.step_key)
            .execute(&mut *tx)
            .await?;
            let remaining_incomplete: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM simmock_ai_workflow_steps
                 WHERE task_id = $1 AND status NOT IN ('succeeded', 'skipped')",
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
    let full = assemble_task_payload(&ctx.state.pool, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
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

    // Canonical lock order: projects -> tasks -> steps -> effects -> scopes (P1-7, P1-18).
    let mut tx = ctx.state.pool.begin().await?;
    if let Some(pid) = task_meta.project_id {
        crate::routers::lock_project_for_update(&mut *tx, pid).await?;
    }
    let locked_task_status: String = sqlx::query_scalar(
        "SELECT status FROM simmock_ai_workflow_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    if matches!(
        locked_task_status.as_str(),
        "cancelled" | "awaiting_reconcile"
    ) {
        return Err(ServerError::conflict(
            "已取消或待核对的任务状态不允许直接撤回副作用",
            "Effect undo is blocked when task is `cancelled` or `awaiting_reconcile`",
        ));
    }

    let _all_steps_locked: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_ai_workflow_steps WHERE task_id = $1 ORDER BY created_at ASC, step_key ASC FOR UPDATE",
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

    let step_out: Option<(Option<Value>,)> = sqlx::query_as(
        "SELECT output_json FROM simmock_ai_workflow_steps WHERE task_id = $1 AND step_key = $2",
    )
    .bind(task_id)
    .bind(&effect.step_key)
    .fetch_optional(&mut *tx)
    .await?;
    let action_id = step_out
        .and_then(|(v,)| v)
        .and_then(|v| v.get("action_id").and_then(Value::as_str).map(str::to_string))
        .and_then(|s| Uuid::parse_str(&s).ok())
        .ok_or_else(|| {
            ServerError::conflict(
                "该副作用缺少本地快照动作记录（如通过人工核对 mark_succeeded 完成），不支持自动撤回",
                "Effect has no local undoable action snapshot",
            )
        })?;

    let action_row: (Option<Value>, Option<Value>) = sqlx::query_as(
        "SELECT snapshot_before, snapshot_after FROM simmock_ai_actions WHERE id = $1 FOR UPDATE",
    )
    .bind(action_id)
    .fetch_one(&mut *tx)
    .await?;

    let snap_before = action_row.0.unwrap_or(Value::Null);
    let snap_after = action_row.1.unwrap_or(Value::Null);
    undo_workflow_effect_tx(
        &mut tx,
        &principal,
        &snap_before,
        &snap_after,
        &ctx.request_id,
        ctx.client_ip.as_deref(),
    )
    .await?;

    sqlx::query(
        "UPDATE simmock_ai_actions SET action_type = 'undone', status = 'undone', undone_at = NOW() WHERE id = $1",
    )
    .bind(action_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE simmock_ai_workflow_effects SET state = 'undone', updated_at = NOW() WHERE id = $1",
    )
    .bind(effect.id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE simmock_ai_workflow_effect_scopes
         SET epoch = epoch - 1, state_version = state_version + 1, updated_at = NOW()
         WHERE id = $1",
    )
    .bind(scope.id)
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
    if let Some(pid) = task_meta.project_id {
        ctx.state.invalidate_gateway_cache(pid).await;
    }
    let full = assemble_task_payload(&ctx.state.pool, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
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
        "awaiting_approval" | "running" | "failed" | "paused"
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
    let full = assemble_task_payload(&ctx.state.pool, &updated).await?;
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
        "failed" | "awaiting_approval" | "running" | "paused"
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
    let full = assemble_task_payload(&ctx.state.pool, &updated).await?;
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
    let _ = load_owned_writable_task(&ctx.state.pool, task_id, &principal).await?;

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

    if task.status != "replanning" {
        return Err(ServerError::conflict(
            "仅 replanning 状态可生成重排提案",
            "Only `replanning` tasks can run replan",
        ));
    }

    let steps = sqlx::query_as::<_, WorkflowStepRow>(
        "SELECT id, task_id, step_key, tool_name, input_json, dependency_keys, status,
                TRIM(approval_digest) AS approval_digest, approved_at, output_json,
                error_code, error_detail, attempts, idempotency_key,
                TRIM(impact_digest) AS impact_digest, body_text, started_at, finished_at,
                created_at, updated_at
         FROM simmock_ai_workflow_steps WHERE task_id = $1 ORDER BY created_at ASC",
    )
    .bind(task_id)
    .fetch_all(&mut *tx)
    .await?;

    let target_key = task.replan_target_key.clone().unwrap_or_default();
    let feedback = task.replan_feedback.clone().unwrap_or_default();

    // Preserve all `succeeded` steps untouched; revise target step's name/body metadata cleanly.
    let proposed_steps: Vec<PlannedStepInput> = steps
        .iter()
        .map(|s| {
            let mut input_val = s.input_json.clone();
            if s.status != "succeeded" && s.step_key == target_key {
                if let Some(obj) = input_val.as_object_mut() {
                    if obj.contains_key("name") {
                        let base_name = obj["name"].as_str().unwrap_or("Revised");
                        obj.insert("name".into(), Value::String(format!("{base_name} [Replanned]")));
                    } else if obj.contains_key("response_body") {
                        obj.insert(
                            "response_body".into(),
                            Value::String(json!({ "replanned": true, "feedback": feedback }).to_string()),
                        );
                    }
                }
            }
            let deps: Vec<String> = serde_json::from_value(s.dependency_keys.clone()).unwrap_or_default();
            PlannedStepInput {
                step_key: s.step_key.clone(),
                tool_name: s.tool_name.clone(),
                input: input_val,
                depends_on: deps,
            }
        })
        .collect();

    let proposed_plan = json!({
        "goal": task.goal,
        "summary": format!("{} [Replan: {}]", task.summary, feedback),
        "outline": task.plan_json.get("outline").cloned(),
        "clarifications": task.plan_json.get("clarifications").cloned().unwrap_or_else(|| json!([])),
        "steps": proposed_steps
    });

    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET proposed_plan_json = $2, proposed_revision = revision, updated_at = NOW()
         WHERE id = $1
         RETURNING id, user_id, conversation_id, project_id, request_text, context_json,
                   goal, summary, plan_json, plan_version, status, cancel_requested,
                   pause_requested, revision, proposed_plan_json, proposed_revision,
                   replan_feedback, replan_error_json, replan_target_key, completed_at,
                   created_at, updated_at",
    )
    .bind(task_id)
    .bind(&proposed_plan)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    let full = assemble_task_payload(&ctx.state.pool, &updated).await?;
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
    let Some(proposed_plan) = task.proposed_plan_json.clone() else {
        return Err(ServerError::conflict(
            "当前没有待确认的重排提案",
            "No proposed replan to confirm",
        ));
    };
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

        if existing_status.as_deref() == Some("succeeded") {
            continue;
        }
        if existing_status.is_some() {
            sqlx::query(
                "UPDATE simmock_ai_workflow_steps
                 SET tool_name = $3, input_json = $4, dependency_keys = $5,
                     status = 'awaiting_approval', approval_digest = NULL, approved_at = NULL,
                     updated_at = NOW()
                 WHERE task_id = $1 AND step_key = $2",
            )
            .bind(task_id)
            .bind(&st.step_key)
            .bind(&st.tool_name)
            .bind(&st.input)
            .bind(json!(st.depends_on))
            .execute(&mut *tx)
            .await?;
        } else {
            let idem = format!("wf:{}:v{}:{}", task_id, next_ver, st.step_key);
            sqlx::query(
                "INSERT INTO simmock_ai_workflow_steps (
                    task_id, step_key, tool_name, input_json, dependency_keys,
                    status, idempotency_key
                 )
                 VALUES ($1, $2, $3, $4, $5, 'awaiting_approval', $6)",
            )
            .bind(task_id)
            .bind(&st.step_key)
            .bind(&st.tool_name)
            .bind(&st.input)
            .bind(json!(st.depends_on))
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

    let updated = sqlx::query_as::<_, WorkflowTaskRow>(
        "UPDATE simmock_ai_workflow_tasks
         SET summary = $2, plan_json = $3, plan_version = $4, revision = $5,
             status = 'awaiting_approval', proposed_plan_json = NULL, proposed_revision = NULL,
             updated_at = NOW()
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
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    let full = assemble_task_payload(&ctx.state.pool, &updated).await?;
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
    if task_status != "replanning" {
        return Err(ServerError::conflict(
            "仅处于 replanning 状态的任务可执行重规划驳回",
            "Only tasks in `replanning` status can reject replan",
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
             replan_feedback = NULL, replan_target_key = NULL, updated_at = NOW()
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
    let full = assemble_task_payload(&ctx.state.pool, &updated).await?;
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
        "awaiting_approval" | "running" | "failed"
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

    let full = assemble_task_payload(&ctx.state.pool, &updated).await?;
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

    let full = assemble_task_payload(&ctx.state.pool, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
}

/// `POST /api/ai/workflows/tasks/{task_id}/cancel`
pub async fn cancel_workflow_task(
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

    if current_status == "awaiting_reconcile" {
        return Err(ServerError::conflict(
            "任务处于待核对 (awaiting_reconcile) 状态，禁止直接取消，请先完成 Reconcile",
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

    let full = assemble_task_payload(&ctx.state.pool, &updated).await?;
    Ok(json_response(StatusCode::OK, &full))
}
