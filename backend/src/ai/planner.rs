use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;
use std::time::Instant;

use http::StatusCode;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::ai::compiler::{compile_and_validate_steps, CompileIssue, CompiledStepMeta};
use crate::ai::guide::{self, GuideIntent};
use crate::ai::probe::{self, FastPathIntent};
use crate::ai::provider::{
    self, extract_json_value, invoke_provider_messages, AiConfigRow, ProviderJsonOrToolOutput,
};
use crate::ai::stream::SseFrameSender;
use crate::ai::workflow::{
    tool_required_permission_action, tool_requires_datasource_query, ClarificationItem,
    PlannedStepInput, WorkflowStepRow, WorkflowTaskRow, VALID_WORKFLOW_TOOLS,
};
use crate::auth::AuthPrincipal;
use crate::error::ServerError;
use crate::routers::ai_assistant::{load_user_ai_permissions, AiPermissionsDto};
use crate::state::AppState;

const MAX_PROBE_ROUNDS: usize = 5;
const MAX_REPAIR_ROUNDS: usize = 2;
const MAX_CONTEXT_CHARS: usize = 4_000;

/// Request bundle for conversational workflow planning.
#[derive(Debug, Clone, Default)]
pub struct PlanRequest {
    pub message: String,
    pub project_id: Option<Uuid>,
    pub conversation_id: Option<Uuid>,
    pub context: Option<Value>,
    pub page_state: Option<Value>,
    pub locale: Option<String>,
    pub selected_config_id: Option<Uuid>,
    pub image_ids: Vec<Uuid>,
}

/// Successful workflow plan draft returned to the router for persistence.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkflowPlanDraft {
    pub goal: String,
    pub summary: String,
    pub kind: String,
    pub intent_reason: Option<String>,
    pub steps: Vec<PlannedStepInput>,
    pub step_meta: Vec<CompiledStepMeta>,
    pub outline: Option<Value>,
    pub clarifications: Vec<ClarificationItem>,
    pub permission_denied: Vec<String>,
    pub permission_message: Option<String>,
    pub context_missing: Vec<Value>,
    pub targets: Vec<Value>,
    pub needs_outline_confirmation: bool,
}

impl WorkflowPlanDraft {
    /// Projects plan steps with the frontend-facing rich metadata fields.
    #[must_use]
    pub fn enriched_steps(&self) -> Vec<Value> {
        let meta_by_key: HashMap<&str, &CompiledStepMeta> = self
            .step_meta
            .iter()
            .map(|meta| (meta.step_key.as_str(), meta))
            .collect();
        self.steps
            .iter()
            .map(|step| {
                let meta = meta_by_key.get(step.step_key.as_str());
                let title = meta
                    .map(|m| m.title.clone())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| default_step_title(&step.tool_name, &step.input));
                let preview = meta.map(|m| m.preview.clone()).unwrap_or_default();
                let rationale = meta.map(|m| m.rationale.clone()).unwrap_or_default();
                json!({
                    "step_key": step.step_key,
                    "step_id": step.step_key,
                    "tool_name": step.tool_name,
                    "tool": step.tool_name,
                    "input": step.input,
                    "depends_on": step.depends_on,
                    "title": title,
                    "preview": preview,
                    "rationale": rationale
                })
            })
            .collect()
    }
}

/// Non-task outcome routed back to the streaming chat / assistant path.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChatFallback {
    pub boundary: Option<String>,
    pub kind: Option<String>,
    pub intent_reason: Option<String>,
    pub permission_denied: Vec<String>,
    pub permission_message: Option<String>,
    pub generation: Option<Value>,
    pub context_missing: Vec<Value>,
    pub navigate: Option<Value>,
}

/// Planner outcome: a structured workflow task draft or a chat/fallback signal.
#[derive(Debug, Clone)]
pub enum PlanOutcome {
    Task(Box<WorkflowPlanDraft>),
    FallbackToChat(ChatFallback),
}

/// Result of compiling a confirmed outline into executable steps.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompiledOutlineResult {
    pub goal: String,
    pub summary: String,
    pub steps: Vec<PlannedStepInput>,
    pub step_meta: Vec<CompiledStepMeta>,
    pub outline: Value,
    pub clarifications: Vec<ClarificationItem>,
    pub permission_denied: Vec<String>,
    pub permission_message: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct NormalizedPlan {
    goal: String,
    summary: String,
    steps: Vec<PlannedStepInput>,
    step_meta: Vec<CompiledStepMeta>,
    clarifications: Vec<ClarificationItem>,
    raw_outline: Option<Value>,
    manual_checkpoints: Vec<Value>,
    assumptions: Vec<String>,
    questions: Vec<String>,
    explicit_project_creation: bool,
    target_project_id: Option<String>,
}

async fn emit_progress(
    sse: Option<&SseFrameSender>,
    stage: &str,
    message: &str,
    attempt: Option<u32>,
) {
    if let Some(sender) = sse {
        let payload = json!({
            "stage": stage,
            "message": message,
            "attempt": attempt
        });
        let _ = sender.send_event("progress", &payload).await;
    }
}

fn clip_text(text: &str, max_chars: usize) -> String {
    let cleaned = text.trim();
    if cleaned.chars().count() <= max_chars {
        cleaned.to_string()
    } else {
        let mut out: String = cleaned.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

fn invalid_plan_error(message_zh: &str, message_en: &str) -> ServerError {
    ServerError::new(
        StatusCode::BAD_GATEWAY,
        "server.ai_plan_invalid",
        message_zh,
        message_en,
    )
}

fn plan_compile_error(issues: &[CompileIssue]) -> ServerError {
    let first = issues
        .first()
        .map(|issue| format!("{}（{}）", issue.message_zh, issue.field))
        .unwrap_or_else(|| "计划校验失败".to_string());
    let detail = serde_json::to_string(issues).unwrap_or_default();
    ServerError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "server.ai_plan_compile_failed",
        format!("工作流计划未能通过编译校验：{first}"),
        format!("Workflow plan failed compiler validation: {detail}"),
    )
}

fn capability_overview_text() -> &'static str {
    "SimMock 助手可以帮你：\n1. 用自然语言创建/更新项目、目录、HTTP/GraphQL/SSE/WebSocket/gRPC 接口及响应示例；\n2. 创建只读 SQL 数据银行操作，并在审批后安全执行；\n3. 查看你可见的项目、接口、数据源（不返回密码或连接串）与资源库文件；\n4. 解释响应模板、Faker 表达式、匹配条件与数据银行用法；\n5. 跳转页面、排查调用日志与延迟异常。\n所有写操作都会先展示步骤卡片与影响范围，经你批准后再执行，并支持按步骤撤回。"
}

/// Returns the trimmed `page_state.kind` string when present.
#[must_use]
pub fn page_state_kind(page_state: Option<&Value>) -> Option<&str> {
    page_state
        .and_then(|state| state.get("kind"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|kind| !kind.is_empty())
}

fn asks_to_create_project_or_api(message: &str) -> bool {
    let zh_verbs = ["创建", "新建", "新增", "建立", "搭建"];
    let zh_nouns = ["项目", "接口", "目录", "端点"];
    for verb in zh_verbs {
        for (pos, _) in message.match_indices(verb) {
            let tail: String = message[pos + verb.len()..].chars().take(30).collect();
            if zh_nouns.iter().any(|noun| tail.contains(noun)) {
                return true;
            }
        }
    }
    let lower = message.to_lowercase();
    let en_verbs = ["create", "add", "new", "build"];
    let en_nouns = ["project", "api", "endpoint", "directory"];
    for verb in en_verbs {
        for (pos, _) in lower.match_indices(verb) {
            let tail: String = lower[pos + verb.len()..].chars().take(36).collect();
            let boundary_ok = lower[..pos]
                .chars()
                .next_back()
                .is_none_or(|ch| !ch.is_ascii_alphanumeric());
            let tail_boundary = tail
                .chars()
                .next()
                .is_none_or(|ch| !ch.is_ascii_alphanumeric());
            if boundary_ok
                && tail_boundary
                && en_nouns.iter().any(|noun| {
                    tail.match_indices(noun).any(|(idx, _)| {
                        let after = tail[idx + noun.len()..].chars().next();
                        let before = tail[..idx].chars().next_back();
                        before.is_none_or(|ch| !ch.is_ascii_alphanumeric())
                            && after.is_none_or(|ch| !ch.is_ascii_alphanumeric())
                    })
                })
            {
                return true;
            }
        }
    }
    false
}

fn has_action_keyword(message: &str, zh_verbs: &[&str], en_verbs: &[&str]) -> bool {
    let lower = message.to_lowercase();
    zh_verbs.iter().any(|verb| message.contains(verb))
        || en_verbs.iter().any(|verb| lower.contains(verb))
}

/// True when the current page is a template editor and the user is asking to generate/edit a template.
#[must_use]
pub fn is_template_generation_request(message: &str, page_state: Option<&Value>) -> bool {
    let Some(kind) = page_state_kind(page_state) else {
        return false;
    };
    if !matches!(kind, "example_editor" | "template") {
        return false;
    }
    if asks_to_create_project_or_api(message) {
        return false;
    }
    has_action_keyword(
        message,
        &[
            "生成",
            "改写",
            "修改",
            "编辑",
            "优化",
            "重写",
            "补全",
            "改成",
            "改为",
            "换成",
            "替换",
            "转换",
            "构造",
            "调整",
            "更新",
            "帮我写",
            "写一个",
            "写一段",
            "写个",
            "做一个",
            "起草",
            "格式化",
        ],
        &[
            "generate",
            "rewrite",
            "edit",
            "modify",
            "optimize",
            "complete",
            "replace",
            "convert",
            "format",
            "revise",
            "draft",
            "regenerate",
            "update",
            "write a",
            "write an",
            "create a template",
            "create template",
        ],
    )
}

/// True when the current page is a bank-operation dialog and the user is asking to generate/edit SQL.
#[must_use]
pub fn is_sql_generation_request(message: &str, page_state: Option<&Value>) -> bool {
    if page_state_kind(page_state) != Some("bank_op") {
        return false;
    }
    if asks_to_create_project_or_api(message) {
        return false;
    }
    has_action_keyword(
        message,
        &[
            "生成",
            "改写",
            "修改",
            "编辑",
            "优化",
            "重写",
            "补全",
            "改成",
            "改为",
            "换成",
            "替换",
            "构造",
            "调整",
            "更新",
            "帮我写",
            "写 SQL",
            "写SQL",
            "写 sql",
            "写sql",
            "写一段",
            "写一条",
            "写条",
            "写个",
            "查询",
            "统计",
            "筛选",
            "过滤",
        ],
        &[
            "generate",
            "rewrite",
            "edit",
            "modify",
            "optimize",
            "complete",
            "replace",
            "revise",
            "draft",
            "update",
            "write a query",
            "write query",
            "write a sql",
            "write sql",
            "select",
            "query",
            "filter",
            "aggregate",
        ],
    )
}

fn is_binary_asset_extension(ext: &str) -> bool {
    matches!(
        ext,
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
            | "ico"
            | "pdf"
            | "proto"
            | "bin"
            | "zip"
            | "tar"
            | "gz"
            | "tgz"
            | "7z"
            | "rar"
            | "mp3"
            | "mp4"
            | "wav"
            | "mov"
            | "avi"
            | "doc"
            | "docx"
            | "xls"
            | "xlsx"
            | "ppt"
            | "pptx"
    )
}

fn url_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)https?://[^\s，。；、）】]+")
            .expect("url regex must compile")
    })
}

fn local_filename_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)([A-Za-z0-9_][A-Za-z0-9_./-]*\.(?:png|jpe?g|gif|webp|bmp|ico|pdf|proto|bin|zip|tar|gz|tgz|7z|rar|mp3|mp4|wav|mov|avi|docx?|xlsx?|pptx?))",
        )
        .expect("local filename regex must compile")
    })
}

fn extract_referenced_local_filenames(message: &str) -> Vec<String> {
    let without_urls = url_regex().replace_all(message, " ");
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for captures in local_filename_regex().captures_iter(without_urls.as_ref()) {
        let Some(matched) = captures.get(1) else {
            continue;
        };
        let token = matched
            .as_str()
            .trim_matches(|ch: char| {
                !(ch.is_alphanumeric() || matches!(ch, '.' | '/' | '\\' | '-' | '_'))
            })
            .trim_start_matches("./");
        if token.is_empty() {
            continue;
        }
        let base = token
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(token);
        let Some((stem, ext)) = base.rsplit_once('.') else {
            continue;
        };
        if stem.is_empty() || !is_binary_asset_extension(&ext.to_ascii_lowercase()) {
            continue;
        }
        if seen.insert(token.to_ascii_lowercase()) {
            out.push(base.to_string());
        }
    }
    out
}

async fn detect_missing_assets(
    state: &AppState,
    principal: &AuthPrincipal,
    req: &PlanRequest,
) -> Vec<Value> {
    let candidates = extract_referenced_local_filenames(&req.message);
    if candidates.is_empty() {
        return Vec::new();
    }
    let mut known: HashSet<String> = HashSet::new();
    let project_id = req
        .project_id
        .or_else(|| {
            req.context
                .as_ref()
                .and_then(|ctx| ctx.get("project_id"))
                .and_then(Value::as_str)
                .and_then(|text| Uuid::parse_str(text.trim()).ok())
        })
        .or_else(|| {
            req.page_state
                .as_ref()
                .and_then(|ctx| ctx.get("project_id"))
                .and_then(Value::as_str)
                .and_then(|text| Uuid::parse_str(text.trim()).ok())
        });
    if let Some(pid) = project_id {
        if let Ok(value) = probe::list_project_assets(&state.pool, principal, pid).await {
            if let Some(items) = value.get("items").and_then(Value::as_array) {
                for item in items {
                    for key in ["filename", "name", "asset_key"] {
                        if let Some(raw) = item.get(key).and_then(Value::as_str) {
                            let lower = raw.trim().to_ascii_lowercase();
                            if !lower.is_empty() {
                                known.insert(lower.clone());
                                let base = lower
                                    .rsplit(['/', '\\'])
                                    .next()
                                    .unwrap_or(&lower)
                                    .to_string();
                                known.insert(base);
                            }
                        }
                    }
                }
            }
        }
    }
    let mut missing = Vec::new();
    for name in candidates {
        let lower = name.to_ascii_lowercase();
        let base = lower
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&lower)
            .to_string();
        if !known.contains(&lower) && !known.contains(&base) {
            missing.push(json!({ "kind": "asset", "name": name }));
        }
    }
    missing
}

/// Resolves the effective AI provider config for planner routes (explicit -> conversation pinned -> defaults).
pub async fn resolve_planner_config(
    state: &AppState,
    principal: &AuthPrincipal,
    selected_config_id: Option<Uuid>,
    conversation_id: Option<Uuid>,
) -> Result<AiConfigRow, ServerError> {
    match resolve_config_opt(state, principal, selected_config_id, conversation_id).await? {
        Some(cfg) => Ok(cfg),
        None => Err(ServerError::service_unavailable(
            "当前账号尚未配置可用的 AI 模型，请先在「个人中心 → AI 配置」完成配置",
            "No available AI model config for the current account; configure one first",
        )),
    }
}

async fn resolve_config_opt(
    state: &AppState,
    principal: &AuthPrincipal,
    selected_config_id: Option<Uuid>,
    conversation_id: Option<Uuid>,
) -> Result<Option<AiConfigRow>, ServerError> {
    let user = principal.require_user()?;
    let mut pinned = None;
    if let Some(conv_id) = conversation_id {
        let row: Option<Option<Uuid>> = sqlx::query_scalar(
            "SELECT selected_config_id FROM simmock_ai_conversations
             WHERE id = $1 AND user_id = $2",
        )
        .bind(conv_id)
        .bind(user.user_id)
        .fetch_optional(&state.pool)
        .await?;
        pinned = row.flatten();
    }
    let resolution = provider::resolve_ai_config_for_request(
        &state.pool,
        user.user_id,
        selected_config_id,
        pinned,
    )
    .await?;
    Ok(resolution.config)
}

fn build_planner_guide_intent(text: &str, values: &[&Value]) -> GuideIntent {
    let mut protocols = guide::detect_protocols_from_text(text);
    let mut include_data_bank = guide::detect_data_bank_intent(text, None);
    for val in values {
        protocols.extend(guide::detect_protocols_from_value(val));
        if guide::detect_data_bank_intent("", Some(val)) {
            include_data_bank = true;
        }
    }
    GuideIntent {
        include_template_syntax: true,
        include_orchestration: true,
        include_log_diagnosis: false,
        include_data_bank,
        protocols,
    }
}

fn tool_contract_prompt(intent: &GuideIntent) -> String {
    format!(
        "可用写工具（必须严格使用这些 tool_name）：\n- create_project / update_project / delete_project（create_project 必填 code 与 name）\n- create_directory / update_directory / delete_directory（create_directory 必填非空 path 如 \"/wms\" 与中文 name）\n- create_api / update_api / delete_api（支持 protocol: http/graphql/sse/websocket/grpc，字段含 method/path/match_type/priority/name/description/pre_steps/post_steps/grpc_spec/assertions）\n- create_example / update_example / delete_example（create_example 必填唯一中文 name 与 api_id；字段含 name/api_id/match_headers/match_query/match_body/match_mode/match_path_params/pre_steps/status_code/response_headers/response_body/response_format/asset_refs/response_delay/delay_strategy/delay_min/delay_max/asset_delivery/is_recorded/is_default/sort_order/sse_events/ws_rules）\n- create_bank_operation / update_bank_operation / delete_bank_operation（字段含 operation_id/name/datasource_id/sql_text/timeout_ms/max_rows/description/capture_rules/prefill_mode）\n- upsert_project_variable / delete_project_variable（字段含 variable_id/scope=global|api/name/value/description/api_id）\n- register_asset_url（字段含 asset_key/name/url/filename/delivery/metadata_json；仅登记 http/https 链接）\n- try_send（字段含 api_id/headers/query/body/ws_messages；在进程内调用 Mock 网关试运行接口并写入日志）\n- workflow.manual_checkpoint（人工检查点，字段含 title/instruction/action_kind=configure_datasource|upload_asset|external_setup|manual_verify|other/resume_goal/skippable）\n\n可用只读探查工具：{}。最多进行 {} 轮只读探查，禁止编造探查结果。\n\n## 生效中的开发与协议规范（按需注入）\n{}",
        probe::probe_tool_schemas()
            .iter()
            .filter_map(|tool| tool.pointer("/function/name").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("、"),
        MAX_PROBE_ROUNDS,
        guide::assemble_ai_guides(intent)
    )
}

fn planner_system_prompt(intent: &GuideIntent) -> String {
    format!(
        "你是 SimMock AI 工作流规划器。请根据用户需求、页面上下文与只读探查结果，输出严格 JSON（不要输出 Markdown 解释）。\n{}\n输出 JSON 结构：{{\"goal\":\"中文目标\",\"summary\":\"中文摘要\",\"kind\":\"write|answer\",\"outline\":{{\"goal\":\"...\",\"summary\":\"...\",\"can_auto_steps\":[{{\"title\":\"...\",\"description\":\"...\",\"tool_hint\":\"...\"}}],\"manual_checkpoints\":[],\"assumptions\":[],\"questions\":[]}},\"clarifications\":[],\"steps\":[{{\"step_key\":\"...\",\"tool_name\":\"...\",\"input\":{{}},\"depends_on\":[],\"title\":\"中文标题\",\"preview\":\"中文影响预览\",\"rationale\":\"中文理由\"}}]}}。\n简单单域任务可不输出 outline；复杂任务（>=3 步、跨资源域或含人工配合）请输出中文 outline。",
        tool_contract_prompt(intent)
    )
}

fn permission_state(perms: &AiPermissionsDto) -> Value {
    json!({
        "allow_create": perms.allow_create,
        "allow_update": perms.allow_update,
        "allow_delete": perms.allow_delete,
        "allow_datasource_query": perms.allow_datasource_query
    })
}

fn build_planner_user_prompt(
    req: &PlanRequest,
    project_snapshot: &Value,
    perms: &AiPermissionsDto,
) -> String {
    let context = req
        .context
        .as_ref()
        .map(|value| clip_text(&value.to_string(), MAX_CONTEXT_CHARS))
        .unwrap_or_else(|| "{}".to_string());
    let page_state = req
        .page_state
        .as_ref()
        .map(|value| clip_text(&value.to_string(), MAX_CONTEXT_CHARS))
        .unwrap_or_else(|| "null".to_string());
    let locale = req.locale.as_deref().unwrap_or("zh-CN");
    let images = if req.image_ids.is_empty() {
        "无".to_string()
    } else {
        format!("{} 张参考图片（仅作参考，不可代传本地文件）", req.image_ids.len())
    };
    format!(
        "用户需求：{}\n语言：{}\n当前项目：{}\n页面上下文：{}\n页面状态：{}\n参考图片：{}\n当前权限状态：{}\n只读探查快照：{}\n\n请先判断是否需要调用只读探查工具补充项目/接口/数据源信息，再输出最终 JSON 计划。",
        req.message.trim(),
        locale,
        req.project_id
            .map(|id| id.to_string())
            .unwrap_or_else(|| "未指定（可能需新建项目）".to_string()),
        context,
        page_state,
        images,
        permission_state(perms),
        clip_text(&project_snapshot.to_string(), MAX_CONTEXT_CHARS * 2)
    )
}

fn normalize_tool_name(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    match trimmed.as_str() {
        "project.create" | "project_create" => "create_project".to_string(),
        "project.update" | "project_update" => "update_project".to_string(),
        "project.delete" | "project_delete" => "delete_project".to_string(),
        "directory.create" | "directory_create" => "create_directory".to_string(),
        "directory.update" | "directory_update" => "update_directory".to_string(),
        "directory.delete" | "directory_delete" => "delete_directory".to_string(),
        "api.create" | "api_create" => "create_api".to_string(),
        "api.update" | "api_update" => "update_api".to_string(),
        "api.delete" | "api_delete" => "delete_api".to_string(),
        "api_example.create" | "example.create" | "example_create" => "create_example".to_string(),
        "api_example.update" | "example.update" | "example_update" => "update_example".to_string(),
        "api_example.delete" | "example.delete" | "example_delete" => "delete_example".to_string(),
        "bank_operation.create" | "bank.create" | "bank_create" => {
            "create_bank_operation".to_string()
        }
        "bank_operation.update" | "bank.update" | "bank_update" => {
            "update_bank_operation".to_string()
        }
        "bank_operation.delete" | "bank.delete" | "bank_delete" => {
            "delete_bank_operation".to_string()
        }
        "project_variable.upsert"
        | "project_variable.create"
        | "project_variable.update"
        | "variable.upsert"
        | "variable_create"
        | "variable_update"
        | "bank_variable.upsert"
        | "bank_variable.create"
        | "bank_variable.update" => "upsert_project_variable".to_string(),
        "project_variable.delete"
        | "variable.delete"
        | "variable_delete"
        | "bank_variable.delete" => "delete_project_variable".to_string(),
        "asset.register_url"
        | "asset.register"
        | "asset.create"
        | "asset.url.create"
        | "asset_url.create"
        | "asset_create_url"
        | "register_asset" => "register_asset_url".to_string(),
        "api.try_send" | "api_try_send" | "try.send" | "try_send" => "try_send".to_string(),
        "manual_checkpoint" | "checkpoint" | "workflow.checkpoint" | "manual.checkpoint" => {
            "workflow.manual_checkpoint".to_string()
        }
        other => other.replace(' ', "_"),
    }
}

fn sanitize_step_key_fragment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('_');
    if trimmed.is_empty() {
        "action".to_string()
    } else {
        trimmed.chars().take(32).collect()
    }
}

fn default_step_title(tool_name: &str, input: &Value) -> String {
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
        Some(target) => format!("{base}「{}」", clip_text(target, 48)),
        None => base.to_string(),
    }
}

fn default_step_preview(tool_name: &str, input: &Value) -> String {
    match tool_name {
        "create_api" => {
            let protocol = input.get("protocol").and_then(Value::as_str).unwrap_or("http");
            let method = input.get("method").and_then(Value::as_str).unwrap_or("GET");
            let path = input.get("path").and_then(Value::as_str).unwrap_or("/");
            format!("将创建 {protocol} 接口：{method} {path}")
        }
        "update_api" => {
            let path = input.get("path").and_then(Value::as_str).unwrap_or("");
            if path.is_empty() {
                "将更新接口配置".to_string()
            } else {
                format!("将更新接口：{path}")
            }
        }
        "create_example" => {
            let name = input.get("name").and_then(Value::as_str).unwrap_or("默认响应");
            let status = input.get("status_code").and_then(Value::as_i64).unwrap_or(200);
            format!("将创建响应示例「{name}」（状态码 {status}）")
        }
        "update_example" => "将更新响应示例的匹配条件与响应模板".to_string(),
        "create_bank_operation" => {
            if input.get("prefill_mode").and_then(Value::as_bool) == Some(true) {
                "将生成数据银行操作预填载荷（不落库）".to_string()
            } else {
                let sql = input.get("sql_text").and_then(Value::as_str).unwrap_or("");
                format!("将创建只读数据银行操作：{}", clip_text(sql, 80))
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
        "upsert_project_variable" => {
            let scope = input.get("scope").and_then(Value::as_str).unwrap_or("global");
            format!("将保存只读明文项目变量（作用域 {scope}）")
        }
        "delete_project_variable" => "将删除一个项目变量（需逐项确认）".to_string(),
        "register_asset_url" => {
            let url = input.get("url").and_then(Value::as_str).unwrap_or("");
            format!("将登记外部资源 URL：{}", clip_text(url, 80))
        }
        "try_send" => {
            let api_id = input.get("api_id").and_then(Value::as_str).unwrap_or("");
            format!("将向接口发起进程内试一试请求：{}", clip_text(api_id, 48))
        }
        "workflow.manual_checkpoint" => {
            let title = input.get("title").and_then(Value::as_str).unwrap_or("人工确认");
            format!("将在人工配合后继续：{title}")
        }
        "create_project" => {
            let code = input.get("code").and_then(Value::as_str).unwrap_or("");
            let name = input.get("name").and_then(Value::as_str).unwrap_or("");
            format!("将创建项目「{name}」（编码 {code}）")
        }
        "delete_project" => "将删除项目及其下属资源（需逐项确认）".to_string(),
        "delete_api" => "将删除接口及其全部响应示例".to_string(),
        "delete_example" => "将删除一个响应示例".to_string(),
        "delete_directory" => "将删除目录及其子目录".to_string(),
        _ => "将按配置执行该步骤的写操作".to_string(),
    }
}

fn default_step_rationale(tool_name: &str) -> String {
    match tool_name {
        "try_send" => {
            "该步骤会在进程内调用 Mock 网关执行试运行并写入调用日志，不修改项目配置。".to_string()
        }
        "workflow.manual_checkpoint" => {
            "该步骤需要你在界面中完成配置或上传后确认继续，不会自动写库。".to_string()
        }
        t if t.starts_with("delete_") => {
            "删除类操作需要逐项审批，确认后才会执行并保留可撤回快照。".to_string()
        }
        t if t.starts_with("update_") => {
            "为使现有配置满足你的要求，需要更新对应资源。".to_string()
        }
        _ => "为实现你的目标，需要创建对应资源并在审批后写入。".to_string(),
    }
}

fn collect_ref_keys(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) if text.starts_with("$ref:") => {
            let expr = text.strip_prefix("$ref:").unwrap_or_default();
            if let Some(key) = expr.split('.').next() {
                if !key.is_empty()
                    && key.trim() == key
                    && !out.iter().any(|item| item == key)
                {
                    out.push(key.to_string());
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_ref_keys(item, out);
            }
        }
        Value::Object(map) => {
            for item in map.values() {
                collect_ref_keys(item, out);
            }
        }
        _ => {}
    }
}

fn normalize_clarifications(source: &Value) -> Vec<ClarificationItem> {
    let Some(items) = source.get("clarifications").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        match item {
            Value::String(prompt) if !prompt.trim().is_empty() => {
                out.push(ClarificationItem {
                    key: format!("q_{}", idx + 1),
                    prompt: prompt.trim().to_string(),
                    required: true,
                    step_id: None,
                    field_path: None,
                    answered: false,
                    answer: None,
                });
            }
            Value::Object(obj) => {
                let prompt = obj
                    .get("prompt")
                    .or_else(|| obj.get("question"))
                    .or_else(|| obj.get("message"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let Some(prompt) = prompt else {
                    continue;
                };
                let key = obj
                    .get("key")
                    .or_else(|| obj.get("id"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("q_{}", idx + 1));
                out.push(ClarificationItem {
                    key,
                    prompt: prompt.to_string(),
                    required: obj.get("required").and_then(Value::as_bool).unwrap_or(true),
                    step_id: obj
                        .get("step_id")
                        .or_else(|| obj.get("step_key"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    field_path: obj
                        .get("field_path")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    answered: false,
                    answer: None,
                });
            }
            _ => {}
        }
    }
    out
}

fn normalize_manual_checkpoints(raw: Option<&Value>) -> Vec<Value> {
    let Some(items) = raw.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        if let Some(text) = item.as_str() {
            if !text.trim().is_empty() {
                out.push(json!({
                    "title": clip_text(text, 60),
                    "instruction": text.trim(),
                    "action_kind": "manual_verify",
                    "skippable": true
                }));
            }
            continue;
        }
        let Some(obj) = item.as_object() else {
            continue;
        };
        let title = obj
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("人工配合步骤");
        let instruction = obj
            .get("instruction")
            .or_else(|| obj.get("description"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(title);
        let mut normalized = Map::new();
        normalized.insert("title".to_string(), json!(title));
        normalized.insert("instruction".to_string(), json!(instruction));
        if let Some(idx) = obj.get("after_step_index").and_then(Value::as_i64) {
            normalized.insert("after_step_index".to_string(), json!(idx));
        }
        let action_kind = obj
            .get("action_kind")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|kind| {
                matches!(
                    *kind,
                    "configure_datasource"
                        | "upload_asset"
                        | "external_setup"
                        | "manual_verify"
                        | "other"
                )
            })
            .unwrap_or("other");
        normalized.insert("action_kind".to_string(), json!(action_kind));
        if let Some(goal) = obj.get("resume_goal").and_then(Value::as_str) {
            normalized.insert("resume_goal".to_string(), json!(goal));
        }
        normalized.insert(
            "skippable".to_string(),
            json!(obj.get("skippable").and_then(Value::as_bool).unwrap_or(true)),
        );
        out.push(Value::Object(normalized));
    }
    out
}

fn string_array(raw: Option<&Value>) -> Vec<String> {
    raw.and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn normalize_plan_value(
    root: &Value,
    default_goal: &str,
    default_summary: Option<&str>,
) -> Result<NormalizedPlan, ServerError> {
    let source = root.get("plan").filter(|v| v.is_object()).unwrap_or(root);
    if !source.is_object() && !root.is_array() {
        return Err(invalid_plan_error(
            "AI 模型返回的规划结果必须是 JSON 对象",
            "AI planner output must be a JSON object",
        ));
    }
    let goal = source
        .get("goal")
        .or_else(|| root.get("goal"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| clip_text(s, 200))
        .unwrap_or_else(|| clip_text(default_goal, 200));
    let summary = source
        .get("summary")
        .or_else(|| root.get("summary"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| clip_text(s, 500))
        .or_else(|| default_summary.map(|s| clip_text(s, 500)))
        .unwrap_or_else(|| format!("共规划 {} 个执行步骤", source
            .get("steps")
            .and_then(Value::as_array)
            .map_or(0, Vec::len)));

    let steps_items: Vec<&Value> = match source.get("steps") {
        Some(Value::Array(items)) => items.iter().collect(),
        None | Some(Value::Null) => Vec::new(),
        Some(_) => {
            return Err(invalid_plan_error(
                "计划字段 steps 必须为数组",
                "Plan field `steps` must be an array",
            ));
        }
    };
    let mut steps = Vec::with_capacity(steps_items.len());
    let mut meta = Vec::with_capacity(steps_items.len());
    let mut used_keys: HashSet<String> = HashSet::new();
    for (idx, item) in steps_items.into_iter().enumerate() {
        let Some(obj) = item.as_object() else {
            return Err(invalid_plan_error(
                "计划步骤必须为 JSON 对象",
                "Each plan step must be a JSON object",
            ));
        };
        let raw_tool = obj
            .get("tool_name")
            .or_else(|| obj.get("tool"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let tool_name = normalize_tool_name(raw_tool);
        let raw_key = obj
            .get("step_key")
            .or_else(|| obj.get("step_id"))
            .or_else(|| obj.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let mut step_key = if raw_key.is_empty() {
            format!("{}_{}", sanitize_step_key_fragment(&tool_name), idx + 1)
        } else {
            raw_key.chars().take(48).collect()
        };
        if used_keys.contains(&step_key) {
            let base = step_key.clone();
            let mut suffix = 2usize;
            loop {
                let candidate = format!("{base}_{suffix}");
                if !used_keys.contains(&candidate) {
                    step_key = candidate;
                    break;
                }
                suffix += 1;
            }
        }
        used_keys.insert(step_key.clone());
        let input = match obj.get("input").or_else(|| obj.get("arguments")) {
            None | Some(Value::Null) => json!({}),
            Some(Value::String(raw)) => serde_json::from_str::<Value>(raw).unwrap_or_else(|_| json!({})),
            Some(value) if value.is_object() => value.clone(),
            Some(_) => json!({}),
        };
        let mut depends_on: Vec<String> = obj
            .get("depends_on")
            .or_else(|| obj.get("dependency_keys"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let mut refs = Vec::new();
        collect_ref_keys(&input, &mut refs);
        for reference in refs {
            if reference != step_key && !depends_on.iter().any(|dep| dep == &reference) {
                depends_on.push(reference);
            }
        }
        let title_raw = obj
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let title = if title_raw.is_empty()
            || title_raw == tool_name
            || title_raw == step_key
        {
            default_step_title(&tool_name, &input)
        } else {
            clip_text(title_raw, 120)
        };
        let preview_raw = obj
            .get("preview")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let preview = preview_raw
            .map(|s| clip_text(s, 500))
            .unwrap_or_else(|| default_step_preview(&tool_name, &input));
        let rationale_raw = obj
            .get("rationale")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let rationale = rationale_raw
            .map(|s| clip_text(s, 500))
            .unwrap_or_else(|| default_step_rationale(&tool_name));
        meta.push(CompiledStepMeta {
            step_key: step_key.clone(),
            title,
            preview,
            rationale,
        });
        steps.push(PlannedStepInput {
            step_key,
            tool_name,
            input,
            depends_on,
        });
    }

    let raw_outline = source
        .get("outline")
        .cloned()
        .or_else(|| root.get("outline").cloned())
        .filter(|v| v.is_object());
    let manual_checkpoints = normalize_manual_checkpoints(
        raw_outline
            .as_ref()
            .and_then(|outline| outline.get("manual_checkpoints"))
            .or_else(|| source.get("manual_checkpoints"))
            .or_else(|| root.get("manual_checkpoints")),
    );
    let mut clarifications = normalize_clarifications(source);
    if !steps.is_empty() {
        let step_keys: HashSet<&str> = steps.iter().map(|step| step.step_key.as_str()).collect();
        for clarification in &mut clarifications {
            let missing_step = clarification
                .step_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none_or(|sid| !step_keys.contains(sid));
            let missing_field_path = clarification
                .field_path
                .as_deref()
                .map(str::trim)
                .is_none_or(str::is_empty);
            if missing_step || missing_field_path {
                clarification.required = false;
            }
        }
    }
    let assumptions = string_array(
        raw_outline
            .as_ref()
            .and_then(|outline| outline.get("assumptions"))
            .or_else(|| source.get("assumptions")),
    );
    let questions = string_array(
        raw_outline
            .as_ref()
            .and_then(|outline| outline.get("questions"))
            .or_else(|| source.get("questions")),
    );
    let explicit_project_creation = source
        .get("explicit_project_creation")
        .and_then(Value::as_bool)
        .or_else(|| {
            raw_outline
                .as_ref()
                .and_then(|outline| outline.get("explicit_project_creation"))
                .and_then(Value::as_bool)
        })
        .unwrap_or(false);
    let target_project_id = source
        .get("target_project_id")
        .or_else(|| {
            raw_outline
                .as_ref()
                .and_then(|outline| outline.get("target_project_id"))
        })
        .and_then(Value::as_str)
        .map(str::to_string);

    Ok(NormalizedPlan {
        goal,
        summary,
        steps,
        step_meta: meta,
        clarifications,
        raw_outline,
        manual_checkpoints,
        assumptions,
        questions,
        explicit_project_creation,
        target_project_id,
    })
}

fn tool_domain(tool_name: &str) -> &'static str {
    if tool_name == "workflow.manual_checkpoint" {
        "checkpoint"
    } else if tool_name == "try_send" {
        "api"
    } else if tool_name.contains("variable") {
        "variable"
    } else if tool_name.contains("asset") {
        "asset"
    } else if tool_name.contains("project") {
        "project"
    } else if tool_name.contains("directory") {
        "directory"
    } else if tool_name.contains("example") {
        "example"
    } else if tool_name.contains("bank") {
        "bank_operation"
    } else if tool_name.contains("api") {
        "api"
    } else {
        "other"
    }
}

fn plan_domains(steps: &[PlannedStepInput]) -> Vec<String> {
    let mut seen = Vec::new();
    for step in steps {
        let domain = tool_domain(&step.tool_name).to_string();
        if !seen.contains(&domain) {
            seen.push(domain);
        }
    }
    seen
}

fn should_confirm_outline(
    steps: &[PlannedStepInput],
    manual_checkpoints: &[Value],
) -> bool {
    if steps.len() >= 3 || !manual_checkpoints.is_empty() {
        return true;
    }
    plan_domains(steps).len() >= 2
}

#[allow(clippy::too_many_arguments)]
fn normalize_outline(
    raw_outline: &Value,
    goal: &str,
    summary: &str,
    meta: &[CompiledStepMeta],
    domains: &[String],
    manual_checkpoints: &[Value],
    assumptions_fallback: &[String],
    questions_fallback: &[String],
    explicit_project_creation: bool,
    target_project_id: Option<&str>,
    history: Vec<String>,
) -> Value {
    let obj = raw_outline.as_object();
    let outline_goal = obj
        .and_then(|o| o.get("goal"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(goal);
    let outline_summary = obj
        .and_then(|o| o.get("summary"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(summary);
    let mut auto_steps = Vec::new();
    if let Some(items) = obj
        .and_then(|o| o.get("can_auto_steps"))
        .and_then(Value::as_array)
    {
        for item in items {
            match item {
                Value::String(text) if !text.trim().is_empty() => {
                    auto_steps.push(json!({
                        "title": clip_text(text, 120),
                        "description": "",
                        "tool_hint": Value::Null
                    }));
                }
                Value::Object(step) => {
                    let title = step
                        .get("title")
                        .or_else(|| step.get("name"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("执行步骤");
                    auto_steps.push(json!({
                        "title": clip_text(title, 120),
                        "description": step.get("description").and_then(Value::as_str).unwrap_or(""),
                        "tool_hint": step.get("tool_hint").cloned().unwrap_or(Value::Null)
                    }));
                }
                _ => {}
            }
        }
    }
    if auto_steps.is_empty() {
        auto_steps = meta
            .iter()
            .map(|m| {
                json!({
                    "title": m.title,
                    "description": m.preview,
                    "tool_hint": Value::Null
                })
            })
            .collect();
    }
    let mut checkpoints = normalize_manual_checkpoints(Some(&Value::Array(manual_checkpoints.to_vec())));
    if checkpoints.is_empty() {
        if let Some(items) = obj
            .and_then(|o| o.get("manual_checkpoints"))
            .and_then(Value::as_array)
        {
            checkpoints = normalize_manual_checkpoints(Some(&Value::Array(items.clone())));
        }
    }
    let mut assumptions = string_array(obj.and_then(|o| o.get("assumptions")));
    if assumptions.is_empty() {
        assumptions = assumptions_fallback.to_vec();
    }
    let mut questions = string_array(obj.and_then(|o| o.get("questions")));
    if questions.is_empty() {
        questions = questions_fallback.to_vec();
    }
    let mut outline_domains = string_array(obj.and_then(|o| o.get("domains")));
    if outline_domains.is_empty() {
        outline_domains = domains.to_vec();
    }
    let mut history_final = string_array(obj.and_then(|o| o.get("user_feedback_history")));
    for item in history {
        if !history_final.contains(&item) {
            history_final.push(item);
        }
    }
    json!({
        "goal": outline_goal,
        "summary": outline_summary,
        "can_auto_steps": auto_steps,
        "manual_checkpoints": checkpoints,
        "assumptions": assumptions,
        "questions": questions,
        "explicit_project_creation": obj
            .and_then(|o| o.get("explicit_project_creation"))
            .and_then(Value::as_bool)
            .unwrap_or(explicit_project_creation),
        "target_project_id": obj
            .and_then(|o| o.get("target_project_id"))
            .cloned()
            .filter(|v| !v.is_null())
            .or_else(|| target_project_id.map(|id| json!(id)))
            .unwrap_or(Value::Null),
        "domains": outline_domains,
        "needs_confirmation": true,
        "user_feedback_history": history_final
    })
}

fn check_permission_for_step(
    perms: &AiPermissionsDto,
    step: &PlannedStepInput,
) -> Vec<String> {
    let mut denied = Vec::new();
    let action = tool_required_permission_action(&step.tool_name);
    let allowed = match action {
        "create" => perms.allow_create,
        "update" => perms.allow_update,
        "delete" => perms.allow_delete,
        "try_send" | "none" => true,
        _ => false,
    };
    if !allowed {
        denied.push(action.to_string());
    }
    if tool_requires_datasource_query(&step.tool_name) && !perms.allow_datasource_query {
        denied.push("datasource_query".to_string());
    }
    denied
}

fn push_unique_string(target: &mut Vec<String>, value: String) {
    if !target.contains(&value) {
        target.push(value);
    }
}

fn permission_denied_message(actions: &[String]) -> String {
    let labels: Vec<&str> = actions
        .iter()
        .map(|action| match action.as_str() {
            "create" => "创建 (create)",
            "update" => "更新 (update)",
            "delete" => "删除 (delete)",
            "datasource_query" => "数据源查询 (datasource_query)",
            "try_send" => "试一试 (try_send)",
            _ => "未知权限",
        })
        .collect();
    format!(
        "当前账号尚未开启以下 AI 操作权限：{}。请前往「个人中心 → AI 配置 → 操作权限」开启对应开关后重试，或直接在页面手动完成这些操作。",
        labels.join("、")
    )
}

fn prune_denied_steps(
    steps: &[PlannedStepInput],
    denied_step_keys: &HashSet<String>,
) -> Vec<PlannedStepInput> {
    let mut removed = denied_step_keys.clone();
    loop {
        let mut changed = false;
        for step in steps {
            if removed.contains(&step.step_key) {
                continue;
            }
            let depends_removed = step.depends_on.iter().any(|dep| removed.contains(dep));
            let mut refs = Vec::new();
            collect_ref_keys(&step.input, &mut refs);
            let refs_removed = refs.iter().any(|key| removed.contains(key));
            if depends_removed || refs_removed {
                removed.insert(step.step_key.clone());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    steps
        .iter()
        .filter(|step| !removed.contains(&step.step_key))
        .cloned()
        .collect()
}

fn evaluate_plan_permissions(
    perms: &AiPermissionsDto,
    steps: &[PlannedStepInput],
) -> (Vec<String>, HashSet<String>) {
    let mut actions = Vec::new();
    let mut denied_keys = HashSet::new();
    for step in steps {
        let denied = check_permission_for_step(perms, step);
        if !denied.is_empty() {
            denied_keys.insert(step.step_key.clone());
            for action in denied {
                push_unique_string(&mut actions, action);
            }
        }
    }
    (actions, denied_keys)
}

fn parse_provider_output(
    output: &ProviderJsonOrToolOutput,
    max_tokens: Option<i32>,
) -> Result<Value, ServerError> {
    if let Some(value) = output.json.as_ref() {
        if value.is_object() || value.is_array() {
            return Ok(value.clone());
        }
    }
    if let Ok(value) = extract_json_value(&output.text) {
        return Ok(value);
    }
    if let Some(reason) = output.finish_reason.as_deref() {
        let normalized = reason.trim().to_ascii_lowercase();
        if matches!(normalized.as_str(), "length" | "max_tokens" | "incomplete") {
            let budget_zh = max_tokens.map_or_else(
                || "未设置（使用模型默认上限）".to_string(),
                |v| format!("{v} tokens"),
            );
            let budget_en = max_tokens.map_or_else(
                || "unset (model default)".to_string(),
                |v| format!("{v} tokens"),
            );
            return Err(ServerError::new(
                StatusCode::BAD_GATEWAY,
                "server.ai_truncated_by_max_tokens",
                format!(
                    "AI 回复因 max_tokens 上限被截断（finish_reason={reason}），当前配置预算：{budget_zh}；请在 AI 配置中留空 Token 预算（不限制）或调大上限后重试"
                ),
                format!(
                    "AI response was truncated by the max_tokens limit (finish_reason={reason}); current configured budget: {budget_en}. Clear the Token budget in AI settings (unlimited) or increase the limit and retry."
                ),
            ));
        }
    }
    Err(invalid_plan_error(
        "AI 模型返回内容无法解析为有效的工作流 JSON",
        "AI provider output could not be parsed as workflow JSON",
    ))
}

async fn run_probe_loop(
    state: &AppState,
    cfg: &AiConfigRow,
    principal: &AuthPrincipal,
    conversation_id: Option<Uuid>,
    initial_messages: Vec<Value>,
    mut active_intent: GuideIntent,
    sse: Option<&SseFrameSender>,
) -> Result<(Value, Vec<Value>), ServerError> {
    let schemas = probe::probe_tool_schemas();
    let mut messages = initial_messages;
    for round in 0..=MAX_PROBE_ROUNDS {
        let allow_tools = round < MAX_PROBE_ROUNDS;
        if round == 0 {
            emit_progress(sse, "probe", "正在查看项目与数据源…", Some(0)).await;
        } else if allow_tools {
            emit_progress(
                sse,
                "probe",
                &format!("正在继续只读探查（第 {} 轮）…", round + 1),
                Some(round as u32 + 1),
            )
            .await;
        }
        let tools = if allow_tools {
            Some(schemas.as_slice())
        } else {
            None
        };
        let invoke_started = Instant::now();
        let output = invoke_provider_messages(state, cfg, &messages, tools, !allow_tools).await?;
        tracing::info!(
            stage = "probe",
            round,
            elapsed_ms = u64::try_from(invoke_started.elapsed().as_millis()).unwrap_or(u64::MAX),
            finish_reason = output.finish_reason.as_deref().unwrap_or(""),
            tool_calls = output.tool_calls.len(),
            text_len = output.text.len(),
            "AI planner provider call completed"
        );
        if allow_tools && !output.tool_calls.is_empty() {
            let tool_calls: Vec<Value> = output
                .tool_calls
                .iter()
                .map(|call| {
                    json!({
                        "id": call.id,
                        "type": "function",
                        "function": {
                            "name": call.name,
                            "arguments": call.arguments.to_string()
                        }
                    })
                })
                .collect();
            let assistant_content = if output.text.trim().is_empty() {
                Value::Null
            } else {
                json!(output.text)
            };
            messages.push(json!({
                "role": "assistant",
                "content": assistant_content,
                "tool_calls": tool_calls
            }));
            for call in &output.tool_calls {
                let tool_result = probe::execute_probe_tool(
                    &state.pool,
                    principal,
                    conversation_id,
                    &call.name,
                    &call.arguments,
                )
                .await;
                let content = match tool_result {
                    Ok(value) => {
                        if (active_intent.include_template_syntax || active_intent.include_orchestration)
                            && !matches!(call.name.as_str(), "get_project_overview" | "list_projects")
                        {
                            let mut delta_protocols = BTreeSet::new();
                            for proto in guide::detect_protocols_from_value(&value) {
                                if active_intent.protocols.insert(proto) {
                                    delta_protocols.insert(proto);
                                }
                            }
                            let delta_bank = !active_intent.include_data_bank
                                && guide::detect_data_bank_intent("", Some(&value));
                            if delta_bank {
                                active_intent.include_data_bank = true;
                            }
                            if (!delta_protocols.is_empty() || delta_bank) && !messages.is_empty() {
                                let extra = guide::assemble_ai_guides(&GuideIntent {
                                    include_template_syntax: false,
                                    include_orchestration: false,
                                    include_log_diagnosis: false,
                                    include_data_bank: delta_bank,
                                    protocols: delta_protocols,
                                });
                                if !extra.is_empty() {
                                    if let Some(sys) = messages[0]
                                        .get("content")
                                        .and_then(Value::as_str)
                                        .map(str::to_string)
                                    {
                                        messages[0]["content"] = json!(format!("{sys}\n\n{extra}"));
                                    }
                                }
                            }
                        }
                        value.to_string()
                    }
                    Err(error) => json!({ "error": error }).to_string(),
                };
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call.id,
                    "name": call.name,
                    "content": content
                }));
            }
            continue;
        }
        match parse_provider_output(&output, cfg.max_tokens) {
            Ok(value) => return Ok((value, messages)),
            Err(err) => {
                if err.code == "server.ai_truncated_by_max_tokens" {
                    return Err(err);
                }
                if allow_tools {
                    messages.push(json!({ "role": "assistant", "content": output.text }));
                    messages.push(json!({
                        "role": "user",
                        "content": "请直接输出符合约定的完整 JSON 计划，不要输出额外解释。"
                    }));
                    continue;
                }
                return Err(err);
            }
        }
    }
    Err(invalid_plan_error(
        "只读探查轮次已达上限但仍未得到最终 JSON 计划",
        "Probe rounds exhausted without a final JSON plan",
    ))
}

fn meta_by_key(meta: &[CompiledStepMeta]) -> HashMap<String, CompiledStepMeta> {
    meta.iter()
        .cloned()
        .map(|item| (item.step_key.clone(), item))
        .collect()
}

fn is_answer_plan(value: &Value) -> bool {
    value
        .get("kind")
        .and_then(Value::as_str)
        .is_some_and(|raw| raw.trim().eq_ignore_ascii_case("answer"))
}

#[allow(clippy::too_many_arguments)]
async fn compile_with_repair(
    state: &AppState,
    cfg: &AiConfigRow,
    sse: Option<&SseFrameSender>,
    mut messages: Vec<Value>,
    initial_value: Value,
    default_goal: &str,
    default_summary: Option<&str>,
    skip_empty_steps: bool,
) -> Result<NormalizedPlan, ServerError> {
    let mut current_value = initial_value;
    let mut normalized = normalize_plan_value(&current_value, default_goal, default_summary)?;
    if skip_empty_steps
        && normalized.steps.is_empty()
        && (!normalized.clarifications.is_empty() || is_answer_plan(&current_value))
    {
        return Ok(normalized);
    }
    for repair_round in 0..=MAX_REPAIR_ROUNDS {
        let compile_result = compile_and_validate_steps(&normalized.steps, &normalized.step_meta);
        if let Err(issues) = &compile_result {
            tracing::info!(
                stage = "compile",
                round = repair_round,
                issues_len = issues.len(),
                "AI planner compile validation failed"
            );
        }
        match compile_result {
            Ok(()) => return Ok(normalized),
            Err(issues) if repair_round == MAX_REPAIR_ROUNDS => {
                return Err(plan_compile_error(&issues));
            }
            Err(issues) => {
                emit_progress(
                    sse,
                    "compile",
                    &format!("正在校验响应模板与协议参数（第 {} 轮自修）…", repair_round + 1),
                    Some(repair_round as u32 + 1),
                )
                .await;
                messages.push(json!({
                    "role": "assistant",
                    "content": current_value.to_string()
                }));
                messages.push(json!({
                    "role": "user",
                    "content": format!(
                        "上一步计划未通过编译器校验。请修复下列问题并只输出完整的修订后 JSON 计划（保持原有结构）：\n{}",
                        serde_json::to_string_pretty(&issues).unwrap_or_default()
                    )
                }));
                let invoke_started = Instant::now();
                let output = invoke_provider_messages(state, cfg, &messages, None, true).await?;
                tracing::info!(
                    stage = "compile",
                    round = repair_round,
                    elapsed_ms = u64::try_from(invoke_started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    finish_reason = output.finish_reason.as_deref().unwrap_or(""),
                    tool_calls = output.tool_calls.len(),
                    text_len = output.text.len(),
                    "AI planner provider call completed"
                );
                let next_value = parse_provider_output(&output, cfg.max_tokens)?;
                normalized = normalize_plan_value(&next_value, default_goal, default_summary)?;
                if skip_empty_steps
                    && normalized.steps.is_empty()
                    && (!normalized.clarifications.is_empty() || is_answer_plan(&next_value))
                {
                    return Ok(normalized);
                }
                current_value = next_value;
            }
        }
    }
    Err(plan_compile_error(&[]))
}

fn collect_referenced_step_keys_from_val(val: &Value, out: &mut HashSet<String>) {
    match val {
        Value::String(s) if s.starts_with("$ref:") => {
            if let Some(target_key) = s.trim_start_matches("$ref:").split('.').next() {
                let key = target_key.trim();
                if !key.is_empty() {
                    out.insert(key.to_string());
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_referenced_step_keys_from_val(item, out);
            }
        }
        Value::Object(map) => {
            for item in map.values() {
                collect_referenced_step_keys_from_val(item, out);
            }
        }
        _ => {}
    }
}

fn collect_referenced_step_keys(steps: &[PlannedStepInput]) -> HashSet<String> {
    let mut keys = HashSet::new();
    for step in steps {
        collect_referenced_step_keys_from_val(&step.input, &mut keys);
    }
    keys
}

/// Marks bank-operation steps as prefill-only when the user is on a data bank operation dialog,
/// unless downstream steps reference this step's output via `$ref:`.
pub fn apply_page_state_prefill_mode(steps: &mut [PlannedStepInput], page_state: Option<&Value>) {
    let referenced = collect_referenced_step_keys(steps);
    for step in steps.iter_mut() {
        if matches!(
            step.tool_name.as_str(),
            "create_bank_operation" | "update_bank_operation"
        ) && referenced.contains(&step.step_key)
        {
            if let Some(obj) = step.input.as_object_mut() {
                if obj.get("prefill_mode").and_then(Value::as_bool) == Some(true) {
                    obj.remove("prefill_mode");
                }
            }
        }
    }

    let Some(state) = page_state else {
        return;
    };
    if state.get("kind").and_then(Value::as_str).map(str::trim) != Some("bank_op") {
        return;
    }
    let page_token = state
        .get("page_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let page_operation_id = state
        .get("operation_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    for step in steps {
        if !matches!(
            step.tool_name.as_str(),
            "create_bank_operation" | "update_bank_operation"
        ) {
            continue;
        }
        if referenced.contains(&step.step_key) {
            continue;
        }
        let Some(obj) = step.input.as_object_mut() else {
            continue;
        };
        obj.insert("prefill_mode".to_string(), json!(true));
        if let Some(token) = &page_token {
            if !obj.contains_key("page_token_hint") {
                obj.insert("page_token_hint".to_string(), json!(token));
            }
        }
        if step.tool_name == "update_bank_operation" && !obj.contains_key("operation_id") {
            if let Some(op_id) = &page_operation_id {
                obj.insert("operation_id".to_string(), json!(op_id));
            }
        }
    }
}

/// Orchestrates fast-path interception, permission-aware bounded probing, LLM planning,
/// two-stage outline decision, and compiler validation with bounded self-repair.
pub async fn orchestrate_workflow_plan(
    state: &AppState,
    principal: &AuthPrincipal,
    req: &PlanRequest,
    sse: Option<&SseFrameSender>,
) -> Result<PlanOutcome, ServerError> {
    match probe::classify_fast_path(&req.message) {
        FastPathIntent::Navigate {
            route_name,
            label_zh,
            label_en,
        } => {
            if !req.image_ids.is_empty() {
                return Ok(PlanOutcome::FallbackToChat(ChatFallback {
                    boundary: Some(
                        "页面跳转请求不支持附带参考图片，请移除图片后重试。".to_string(),
                    ),
                    kind: Some("execute".to_string()),
                    intent_reason: Some("navigation_with_images".to_string()),
                    ..ChatFallback::default()
                }));
            }
            return Ok(PlanOutcome::FallbackToChat(ChatFallback {
                boundary: Some(format!("已识别页面跳转意图：{label_zh}")),
                kind: Some("execute".to_string()),
                intent_reason: Some("navigate".to_string()),
                navigate: Some(json!({
                    "route_name": route_name,
                    "route": route_name,
                    "label": label_zh,
                    "label_zh": label_zh,
                    "label_en": label_en,
                    "params": {}
                })),
                ..ChatFallback::default()
            }));
        }
        FastPathIntent::CapabilityOverview => {
            return Ok(PlanOutcome::FallbackToChat(ChatFallback {
                boundary: Some(capability_overview_text().to_string()),
                kind: Some("answer".to_string()),
                intent_reason: Some("capability_overview".to_string()),
                ..ChatFallback::default()
            }));
        }
        FastPathIntent::CallLogHint => {
            return Ok(PlanOutcome::FallbackToChat(ChatFallback {
                boundary: None,
                kind: Some("answer".to_string()),
                intent_reason: Some("call_log_hint".to_string()),
                ..ChatFallback::default()
            }));
        }
        FastPathIntent::None => {}
    }

    emit_progress(sse, "intent", "正在分析需求与权限…", None).await;
    let missing_assets = detect_missing_assets(state, principal, req).await;
    if is_template_generation_request(&req.message, req.page_state.as_ref()) {
        return Ok(PlanOutcome::FallbackToChat(ChatFallback {
            boundary: None,
            kind: Some("generate".to_string()),
            intent_reason: Some("generate_template".to_string()),
            generation: Some(json!({
                "capability": "generate_template",
                "page_kind": "example_editor"
            })),
            context_missing: missing_assets.clone(),
            ..ChatFallback::default()
        }));
    }
    if is_sql_generation_request(&req.message, req.page_state.as_ref()) {
        return Ok(PlanOutcome::FallbackToChat(ChatFallback {
            boundary: None,
            kind: Some("generate".to_string()),
            intent_reason: Some("generate_sql".to_string()),
            generation: Some(json!({
                "capability": "generate_sql",
                "page_kind": "bank_op"
            })),
            context_missing: missing_assets.clone(),
            ..ChatFallback::default()
        }));
    }
    if probe::is_manual_qa_question(&req.message) {
        return Ok(PlanOutcome::FallbackToChat(ChatFallback {
            boundary: None,
            kind: Some("answer".to_string()),
            intent_reason: Some("manual_qa".to_string()),
            context_missing: missing_assets.clone(),
            ..ChatFallback::default()
        }));
    }
    let Some(cfg) = resolve_config_opt(
        state,
        principal,
        req.selected_config_id,
        req.conversation_id,
    )
    .await?
    else {
        return Ok(PlanOutcome::FallbackToChat(ChatFallback {
            boundary: Some(
                "当前尚未配置可用的 AI 模型，请在「个人中心 → AI 配置」完成配置后再试。"
                    .to_string(),
            ),
            kind: Some("answer".to_string()),
            intent_reason: Some("no_model".to_string()),
            context_missing: missing_assets.clone(),
            ..ChatFallback::default()
        }));
    };
    let user = principal.require_user()?;
    let perms = load_user_ai_permissions(&state.pool, user.user_id).await?;
    let snapshot = probe::seed_project_snapshot(&state.pool, principal, req.project_id).await;

    let ctx_val = req.context.clone().unwrap_or(Value::Null);
    let page_val = req.page_state.clone().unwrap_or(Value::Null);
    let active_intent = build_planner_guide_intent(&req.message, &[&ctx_val, &page_val]);
    let messages = vec![
        json!({ "role": "system", "content": planner_system_prompt(&active_intent) }),
        json!({
            "role": "user",
            "content": build_planner_user_prompt(req, &snapshot, &perms)
        }),
    ];
    emit_progress(sse, "plan", "正在拆解执行方案…", None).await;
    let (plan_value, conversation_messages) = run_probe_loop(
        state,
        &cfg,
        principal,
        req.conversation_id,
        messages,
        active_intent,
        sse,
    )
    .await?;
    let default_goal = clip_text(&req.message, 200);
    emit_progress(sse, "compile", "正在校验响应模板与协议参数…", None).await;
    let mut normalized = compile_with_repair(
        state,
        &cfg,
        sse,
        conversation_messages,
        plan_value,
        &default_goal,
        None,
        true,
    )
    .await?;
    apply_page_state_prefill_mode(&mut normalized.steps, req.page_state.as_ref());

    let mut steps = normalized.steps.clone();
    let mut meta = normalized.step_meta.clone();
    let (denied_actions, denied_keys) = evaluate_plan_permissions(&perms, &steps);
    let mut permission_denied = Vec::new();
    let mut permission_message = None;
    if !denied_actions.is_empty() {
        let message = permission_denied_message(&denied_actions);
        if denied_keys.len() >= steps.len() && !steps.is_empty() {
            return Ok(PlanOutcome::FallbackToChat(ChatFallback {
                boundary: None,
                kind: Some("write".to_string()),
                intent_reason: Some("permission_denied".to_string()),
                permission_denied: denied_actions,
                permission_message: Some(message),
                context_missing: missing_assets.clone(),
                ..ChatFallback::default()
            }));
        }
        steps = prune_denied_steps(&steps, &denied_keys);
        if steps.is_empty() {
            return Ok(PlanOutcome::FallbackToChat(ChatFallback {
                boundary: None,
                kind: Some("write".to_string()),
                intent_reason: Some("permission_denied".to_string()),
                permission_denied: denied_actions,
                permission_message: Some(message),
                context_missing: missing_assets.clone(),
                ..ChatFallback::default()
            }));
        }
        let kept_meta = meta_by_key(&meta);
        meta = steps
            .iter()
            .filter_map(|step| kept_meta.get(&step.step_key).cloned())
            .collect();
        permission_denied = denied_actions;
        permission_message = Some(message);
    }

    if steps.is_empty() && normalized.clarifications.is_empty() {
        return Ok(PlanOutcome::FallbackToChat(ChatFallback {
            boundary: None,
            kind: Some("answer".to_string()),
            intent_reason: Some("no_steps".to_string()),
            context_missing: missing_assets.clone(),
            ..ChatFallback::default()
        }));
    }

    let domains = plan_domains(&steps);
    let needs_outline =
        !steps.is_empty() && should_confirm_outline(&steps, &normalized.manual_checkpoints);
    let outline = if needs_outline {
        let base = normalized
            .raw_outline
            .clone()
            .unwrap_or_else(|| json!({}));
        Some(normalize_outline(
            &base,
            &normalized.goal,
            &normalized.summary,
            &meta,
            &domains,
            &normalized.manual_checkpoints,
            &normalized.assumptions,
            &normalized.questions,
            normalized.explicit_project_creation,
            normalized.target_project_id.as_deref(),
            Vec::new(),
        ))
    } else {
        None
    };

    Ok(PlanOutcome::Task(Box::new(WorkflowPlanDraft {
        goal: normalized.goal,
        summary: normalized.summary,
        kind: "write".to_string(),
        intent_reason: Some("workflow_plan".to_string()),
        steps,
        step_meta: meta,
        outline,
        clarifications: normalized.clarifications,
        permission_denied,
        permission_message,
        context_missing: missing_assets,
        targets: Vec::new(),
        needs_outline_confirmation: needs_outline,
    })))
}

fn outline_compiler_system_prompt(intent: &GuideIntent) -> String {
    format!(
        "你是 SimMock AI 工作流步骤编译器。请根据已确认的中文大纲与用户补充条件，将方案编译为可执行的严格 JSON 步骤。\n规则：已确认大纲并已生成完整可执行 steps 时，clarifications 必须为空数组 []，切勿将假设、建议或说明性备注填入 clarifications；仅当存在阻塞执行且同时明确绑定既有步骤 step_key（写入 step_id）与具体字段路径（field_path）的缺失必填参数时，才可填写 clarifications。\n{}\n输出 JSON 结构：{{\"goal\":\"...\",\"summary\":\"...\",\"clarifications\":[],\"steps\":[{{\"step_key\":\"...\",\"tool_name\":\"...\",\"input\":{{}},\"depends_on\":[],\"title\":\"中文标题\",\"preview\":\"中文预览\",\"rationale\":\"中文理由\"}}]}}。",
        tool_contract_prompt(intent)
    )
}

fn build_outline_compile_prompt(
    outline: &Value,
    feedback: Option<&str>,
    snapshot: &Value,
    perms: &AiPermissionsDto,
    locale: Option<&str>,
) -> String {
    format!(
        "已确认大纲：{}\n用户补充条件：{}\n语言：{}\n当前权限状态：{}\n只读探查快照：{}\n\n请先按需只读探查，再输出完整可执行步骤 JSON。",
        clip_text(&outline.to_string(), MAX_CONTEXT_CHARS * 2),
        feedback.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("无"),
        locale.unwrap_or("zh-CN"),
        permission_state(perms),
        clip_text(&snapshot.to_string(), MAX_CONTEXT_CHARS * 2)
    )
}

/// Compiles a locked outline (plus optional user feedback) into validated executable steps.
#[allow(clippy::too_many_arguments)]
pub async fn compile_outline_with_llm(
    state: &AppState,
    principal: &AuthPrincipal,
    cfg: &AiConfigRow,
    project_id: Option<Uuid>,
    conversation_id: Option<Uuid>,
    outline: &Value,
    feedback: Option<&str>,
    locale: Option<&str>,
    sse: Option<&SseFrameSender>,
) -> Result<CompiledOutlineResult, ServerError> {
    emit_progress(sse, "probe", "正在查看项目与数据源…", None).await;
    let user = principal.require_user()?;
    let perms = load_user_ai_permissions(&state.pool, user.user_id).await?;
    let snapshot = probe::seed_project_snapshot(&state.pool, principal, project_id).await;
    let fallback_goal = outline
        .get("goal")
        .and_then(Value::as_str)
        .unwrap_or("执行已确认方案");
    let feedback_text = feedback.unwrap_or("");
    let combined_text = format!("{fallback_goal}\n{feedback_text}");
    let active_intent = build_planner_guide_intent(&combined_text, &[outline]);
    let messages = vec![
        json!({ "role": "system", "content": outline_compiler_system_prompt(&active_intent) }),
        json!({
            "role": "user",
            "content": build_outline_compile_prompt(outline, feedback, &snapshot, &perms, locale)
        }),
    ];
    emit_progress(sse, "plan", "正在拆解执行方案…", None).await;
    let (value, conversation_messages) = run_probe_loop(
        state,
        cfg,
        principal,
        conversation_id,
        messages,
        active_intent,
        sse,
    )
    .await?;
    emit_progress(sse, "compile", "正在校验响应模板与协议参数…", None).await;
    let normalized = compile_with_repair(
        state,
        cfg,
        sse,
        conversation_messages,
        value,
        fallback_goal,
        None,
        false,
    )
    .await?;
    let (denied_actions, denied_keys) = evaluate_plan_permissions(&perms, &normalized.steps);
    let (steps_out, meta_out) = if denied_keys.is_empty() {
        (normalized.steps.clone(), normalized.step_meta.clone())
    } else {
        let pruned = prune_denied_steps(&normalized.steps, &denied_keys);
        let kept = meta_by_key(&normalized.step_meta);
        let meta_pruned = pruned
            .iter()
            .filter_map(|step| kept.get(&step.step_key).cloned())
            .collect();
        (pruned, meta_pruned)
    };
    let permission_message = if denied_actions.is_empty() {
        None
    } else {
        Some(permission_denied_message(&denied_actions))
    };
    let domains = plan_domains(&steps_out);
    let outline_value = normalize_outline(
        outline,
        &normalized.goal,
        &normalized.summary,
        &meta_out,
        &domains,
        &normalized.manual_checkpoints,
        &normalized.assumptions,
        &normalized.questions,
        normalized.explicit_project_creation,
        normalized.target_project_id.as_deref(),
        Vec::new(),
    );
    Ok(CompiledOutlineResult {
        goal: normalized.goal,
        summary: normalized.summary,
        steps: steps_out,
        step_meta: meta_out,
        outline: outline_value,
        clarifications: normalized.clarifications,
        permission_denied: denied_actions,
        permission_message,
    })
}

/// Result of resuming a workflow after a manual checkpoint has been completed.
#[derive(Debug, Clone, Default)]
pub struct CheckpointResumeResult {
    pub goal: String,
    pub summary: String,
    pub steps: Vec<PlannedStepInput>,
    pub step_meta: Vec<CompiledStepMeta>,
    pub permission_denied: Vec<String>,
    pub permission_message: Option<String>,
}

fn checkpoint_resume_system_prompt(intent: &GuideIntent) -> String {
    format!(
        "你是 SimMock AI 工作流人工检查点续编器。用户已完成人工配合步骤（例如新建数据库数据源或上传 .proto 契约资源）。请基于最新探查到的项目资源与用户补充说明，续编检查点之后仍需执行的步骤，绝不修改或重复已完成步骤，输出严格 JSON（不要输出 Markdown 解释）。\n{}\n输出 JSON 结构：{{\"goal\":\"中文目标\",\"summary\":\"中文摘要\",\"steps\":[{{\"step_key\":\"...\",\"tool_name\":\"...\",\"input\":{{}},\"depends_on\":[],\"title\":\"中文标题\",\"preview\":\"中文影响预览\",\"rationale\":\"中文理由\"}}]}}。只输出检查点之后仍需执行的完整剩余步骤；新发现的 datasource_id / proto_asset_key 请直接绑定到对应步骤 input。",
        tool_contract_prompt(intent)
    )
}

/// Re-probes the project with discovered resources and asks the LLM to compile remaining
/// follow-up steps after a manual checkpoint. Validates the result through the compiler.
#[allow(clippy::too_many_arguments)]
pub async fn resume_after_checkpoint_with_llm(
    state: &AppState,
    principal: &AuthPrincipal,
    cfg: &AiConfigRow,
    task: &WorkflowTaskRow,
    project_id: Option<Uuid>,
    steps: &[WorkflowStepRow],
    checkpoint_step_key: &str,
    checkpoint_output: &Value,
    discovered_resources: &Value,
    note: Option<&str>,
    locale: Option<&str>,
) -> Result<CheckpointResumeResult, ServerError> {
    let user = principal.require_user()?;
    let perms = load_user_ai_permissions(&state.pool, user.user_id).await?;
    let snapshot = probe::seed_project_snapshot(&state.pool, principal, project_id).await;
    let remaining_steps: Vec<Value> = steps
        .iter()
        .filter(|step| {
            step.step_key != checkpoint_step_key
                && !matches!(step.status.as_str(), "completed" | "skipped")
        })
        .map(|step| {
            let depends_on: Vec<String> =
                serde_json::from_value(step.dependency_keys.clone()).unwrap_or_default();
            json!({
                "step_key": step.step_key,
                "tool_name": step.tool_name,
                "input": step.input_json,
                "depends_on": depends_on,
                "status": step.status
            })
        })
        .collect();
    let resume_goal = checkpoint_output
        .get("resume_goal")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("无");
    let remaining_val = Value::Array(remaining_steps);
    let prompt = format!(
        "任务目标：{}\n用户原始需求：{}\n人工检查点（{}）：{}\n用户补充说明：{}\n续编目标 resume_goal：{}\n最新探查资源（数据源与资源库，含 .proto）：{}\n项目只读快照：{}\n当前剩余步骤：{}\n语言：{}\n当前权限状态：{}\n\n请先按需只读探查，再输出检查点之后完整可执行步骤 JSON。",
        clip_text(&task.goal, 1000),
        clip_text(&task.request_text, 2000),
        checkpoint_step_key,
        clip_text(&checkpoint_output.to_string(), MAX_CONTEXT_CHARS * 2),
        note.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("无"),
        resume_goal,
        clip_text(&discovered_resources.to_string(), MAX_CONTEXT_CHARS * 2),
        clip_text(&snapshot.to_string(), MAX_CONTEXT_CHARS * 2),
        clip_text(&remaining_val.to_string(), MAX_CONTEXT_CHARS * 2),
        locale.unwrap_or("zh-CN"),
        permission_state(&perms)
    );
    let resume_text = format!(
        "{}\n{}\n{}\n{}",
        task.goal,
        task.request_text,
        resume_goal,
        note.unwrap_or("")
    );
    let active_intent = build_planner_guide_intent(
        &resume_text,
        &[checkpoint_output, discovered_resources, &remaining_val],
    );
    let messages = vec![
        json!({ "role": "system", "content": checkpoint_resume_system_prompt(&active_intent) }),
        json!({ "role": "user", "content": prompt }),
    ];
    let (value, conversation_messages) = run_probe_loop(
        state,
        cfg,
        principal,
        task.conversation_id,
        messages,
        active_intent,
        None,
    )
    .await?;
    let normalized = compile_with_repair(
        state,
        cfg,
        None,
        conversation_messages,
        value,
        &task.goal,
        Some(&task.summary),
        false,
    )
    .await?;
    let (denied_actions, denied_keys) = evaluate_plan_permissions(&perms, &normalized.steps);
    let permission_message = if denied_actions.is_empty() {
        None
    } else {
        Some(permission_denied_message(&denied_actions))
    };
    let (steps_out, meta_out) = if denied_keys.is_empty() {
        (normalized.steps.clone(), normalized.step_meta.clone())
    } else {
        let pruned = prune_denied_steps(&normalized.steps, &denied_keys);
        let kept = meta_by_key(&normalized.step_meta);
        let meta_pruned = pruned
            .iter()
            .filter_map(|step| kept.get(&step.step_key).cloned())
            .collect();
        (pruned, meta_pruned)
    };
    Ok(CheckpointResumeResult {
        goal: normalized.goal,
        summary: normalized.summary,
        steps: steps_out,
        step_meta: meta_out,
        permission_denied: denied_actions,
        permission_message,
    })
}

fn outline_reviser_system_prompt() -> String {
    "你是 SimMock AI 工作流大纲修订器。请根据用户反馈修订已有中文大纲，保持结构化 JSON，并只输出大纲 JSON（含 goal、summary、can_auto_steps、manual_checkpoints、assumptions、questions、domains、needs_confirmation）。不要改动未涉及的内容，不要输出解释。".to_string()
}

/// Revises an existing Chinese outline based on user feedback and records feedback history.
#[allow(clippy::too_many_arguments)]
pub async fn revise_outline_with_llm(
    state: &AppState,
    principal: &AuthPrincipal,
    cfg: &AiConfigRow,
    project_id: Option<Uuid>,
    conversation_id: Option<Uuid>,
    current_outline: &Value,
    feedback: &str,
    history: &[String],
    locale: Option<&str>,
    sse: Option<&SseFrameSender>,
) -> Result<Value, ServerError> {
    emit_progress(sse, "revise", "正在根据你的意见调整大纲…", None).await;
    let snapshot = probe::seed_project_snapshot(&state.pool, principal, project_id).await;
    let messages = vec![
        json!({ "role": "system", "content": outline_reviser_system_prompt() }),
        json!({
            "role": "user",
            "content": format!(
                "当前大纲：{}\n历史反馈：{}\n本次修订意见：{}\n语言：{}\n只读探查快照：{}\n\n请输出修订后的中文大纲 JSON。",
                clip_text(&current_outline.to_string(), MAX_CONTEXT_CHARS * 2),
                json!(history),
                feedback.trim(),
                locale.unwrap_or("zh-CN"),
                clip_text(&snapshot.to_string(), MAX_CONTEXT_CHARS * 2)
            )
        }),
    ];
    let (value, _) = run_probe_loop(
        state,
        cfg,
        principal,
        conversation_id,
        messages,
        GuideIntent::default(),
        sse,
    )
    .await?;
    let raw_outline = value
        .get("outline")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or(value);
    let goal = current_outline
        .get("goal")
        .and_then(Value::as_str)
        .unwrap_or("执行已确认方案");
    let summary = current_outline
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut history_all = history.to_vec();
    if !feedback.trim().is_empty() {
        history_all.push(feedback.trim().to_string());
    }
    let empty_meta: Vec<CompiledStepMeta> = Vec::new();
    let domains = string_array(current_outline.get("domains"));
    let base_checkpoints = normalize_manual_checkpoints(current_outline.get("manual_checkpoints"));
    Ok(normalize_outline(
        &raw_outline,
        goal,
        summary,
        &empty_meta,
        &domains,
        &base_checkpoints,
        &string_array(current_outline.get("assumptions")),
        &string_array(current_outline.get("questions")),
        current_outline
            .get("explicit_project_creation")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        current_outline.get("target_project_id").and_then(Value::as_str),
        history_all,
    ))
}

fn replan_system_prompt(intent: &GuideIntent) -> String {
    format!(
        "你是 SimMock AI 工作流重排器。用户对当前计划提出了修改意见。请保留所有已完成步骤（其 key、tool_name、input、depends_on 必须原样保留，不要修改或删除），只调整未完成步骤并输出严格 JSON 提案。\n{}\n输出 JSON 结构：{{\"goal\":\"...\",\"summary\":\"中文修订说明\",\"outline\":{{...}},\"clarifications\":[],\"steps\":[{{\"step_key\":\"...\",\"tool_name\":\"...\",\"input\":{{}},\"depends_on\":[],\"title\":\"中文标题\",\"preview\":\"中文预览\",\"rationale\":\"中文理由\",\"change\":\"new|changed|kept\"}}]}}。",
        tool_contract_prompt(intent)
    )
}

fn step_depends_on(step: &WorkflowStepRow) -> Vec<String> {
    serde_json::from_value::<Vec<String>>(step.dependency_keys.clone()).unwrap_or_default()
}

fn to_planned_step(step: &WorkflowStepRow) -> PlannedStepInput {
    PlannedStepInput {
        step_key: step.step_key.clone(),
        tool_name: step.tool_name.clone(),
        input: step.input_json.clone(),
        depends_on: step_depends_on(step),
    }
}

fn existing_step_meta(task: &WorkflowTaskRow, step: &WorkflowStepRow) -> CompiledStepMeta {
    let from_plan = task
        .plan_json
        .get("steps")
        .and_then(Value::as_array)
        .and_then(|items| {
            items.iter().find(|item| {
                item.get("step_key").and_then(Value::as_str) == Some(step.step_key.as_str())
                    || item.get("step_id").and_then(Value::as_str) == Some(step.step_key.as_str())
            })
        });
    let title = from_plan
        .and_then(|item| item.get("title"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| default_step_title(&step.tool_name, &step.input_json));
    let preview = from_plan
        .and_then(|item| item.get("preview"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| default_step_preview(&step.tool_name, &step.input_json));
    let rationale = from_plan
        .and_then(|item| item.get("rationale"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| default_step_rationale(&step.tool_name));
    CompiledStepMeta {
        step_key: step.step_key.clone(),
        title,
        preview,
        rationale,
    }
}

fn is_completed_step(status: &str) -> bool {
    matches!(status, "completed" | "succeeded")
}

fn merge_replan_steps(
    existing_steps: &[WorkflowStepRow],
    task: &WorkflowTaskRow,
    llm_steps: Vec<PlannedStepInput>,
    llm_meta: &[CompiledStepMeta],
) -> (Vec<PlannedStepInput>, Vec<CompiledStepMeta>, Vec<Value>) {
    let llm_meta_map = meta_by_key(llm_meta);
    let llm_map: HashMap<String, PlannedStepInput> = llm_steps
        .iter()
        .cloned()
        .map(|step| (step.step_key.clone(), step))
        .collect();
    let existing_by_key: HashMap<&str, &WorkflowStepRow> = existing_steps
        .iter()
        .map(|step| (step.step_key.as_str(), step))
        .collect();
    let mut final_steps: Vec<PlannedStepInput> = Vec::new();
    let mut final_meta: Vec<CompiledStepMeta> = Vec::new();
    let mut changes: Vec<Value> = Vec::new();
    let mut used_llm_keys: HashSet<String> = HashSet::new();

    for existing in existing_steps {
        let original = to_planned_step(existing);
        if is_completed_step(&existing.status) {
            let meta = llm_meta_map
                .get(&existing.step_key)
                .cloned()
                .unwrap_or_else(|| existing_step_meta(task, existing));
            final_steps.push(original);
            final_meta.push(meta.clone());
            changes.push(json!({
                "step_id": existing.step_key,
                "step_key": existing.step_key,
                "change": "kept",
                "title": meta.title
            }));
            continue;
        }
        let Some((key, llm_step)) = llm_map.get_key_value(&existing.step_key) else {
            continue;
        };
        used_llm_keys.insert(key.clone());
        let changed = llm_step.tool_name != original.tool_name
            || llm_step.input != original.input
            || llm_step.depends_on != original.depends_on;
        let change = if changed { "changed" } else { "kept" };
        let meta = llm_meta_map
            .get(&existing.step_key)
            .cloned()
            .unwrap_or_else(|| existing_step_meta(task, existing));
        final_steps.push(llm_step.clone());
        final_meta.push(meta.clone());
        changes.push(json!({
            "step_id": existing.step_key,
            "step_key": existing.step_key,
            "change": change,
            "title": meta.title
        }));
    }

    for llm_step in llm_steps {
        let key = llm_step.step_key.clone();
        if used_llm_keys.contains(&key) || existing_by_key.contains_key(key.as_str()) {
            continue;
        }
        let meta = llm_meta_map.get(&key).cloned().unwrap_or_else(|| CompiledStepMeta {
            step_key: key.clone(),
            title: default_step_title(&llm_step.tool_name, &llm_step.input),
            preview: default_step_preview(&llm_step.tool_name, &llm_step.input),
            rationale: default_step_rationale(&llm_step.tool_name),
        });
        final_steps.push(llm_step);
        final_meta.push(meta.clone());
        changes.push(json!({
            "step_id": key,
            "step_key": key,
            "change": "new",
            "title": meta.title
        }));
    }
    (final_steps, final_meta, changes)
}

#[allow(clippy::too_many_arguments)]
fn proposed_plan_json(
    task: &WorkflowTaskRow,
    goal: &str,
    summary: &str,
    outline: &Value,
    clarifications: Vec<ClarificationItem>,
    steps: &[PlannedStepInput],
    meta: &[CompiledStepMeta],
    changes: &[Value],
    permission_denied: &[String],
    permission_message: Option<&str>,
    feedback: Option<&str>,
    target_key: Option<&str>,
) -> Value {
    let meta_map = meta_by_key(meta);
    let change_by_key: HashMap<&str, &Value> = changes
        .iter()
        .filter_map(|item| {
            item.get("step_key")
                .and_then(Value::as_str)
                .map(|key| (key, item))
        })
        .collect();
    let step_values: Vec<Value> = steps
        .iter()
        .map(|step| {
            let item_meta = meta_map.get(&step.step_key);
            let title = item_meta
                .map(|m| m.title.clone())
                .unwrap_or_else(|| default_step_title(&step.tool_name, &step.input));
            let preview = item_meta.map(|m| m.preview.clone()).unwrap_or_default();
            let rationale = item_meta.map(|m| m.rationale.clone()).unwrap_or_default();
            let change = change_by_key
                .get(step.step_key.as_str())
                .and_then(|item| item.get("change"))
                .cloned()
                .unwrap_or_else(|| json!("kept"));
            json!({
                "step_key": step.step_key,
                "step_id": step.step_key,
                "tool_name": step.tool_name,
                "tool": step.tool_name,
                "input": step.input,
                "depends_on": step.depends_on,
                "title": title,
                "preview": preview,
                "rationale": rationale,
                "change": change
            })
        })
        .collect();
    json!({
        "goal": goal,
        "summary": summary,
        "outline": outline,
        "clarifications": clarifications,
        "steps": step_values,
        "changes": changes,
        "permission_denied": permission_denied,
        "permission_message": permission_message,
        "replan_feedback": feedback,
        "replan_target_key": target_key,
        "source_plan_version": task.plan_version
    })
}

/// Generates a replan proposal while preserving all completed steps untouched and marking new/changed/kept steps.
#[allow(clippy::too_many_arguments)]
pub async fn replan_task_with_llm(
    state: &AppState,
    principal: &AuthPrincipal,
    cfg: &AiConfigRow,
    task: &WorkflowTaskRow,
    steps: &[WorkflowStepRow],
    feedback: Option<&str>,
    target_key: Option<&str>,
    locale: Option<&str>,
    sse: Option<&SseFrameSender>,
) -> Result<Value, ServerError> {
    emit_progress(sse, "replan", "正在结合已完成步骤重新编排方案…", None).await;
    let user = principal.require_user()?;
    let perms = load_user_ai_permissions(&state.pool, user.user_id).await?;
    let snapshot = probe::seed_project_snapshot(&state.pool, principal, task.project_id).await;
    let existing_json: Vec<Value> = steps
        .iter()
        .map(|step| {
            json!({
                "step_key": step.step_key,
                "tool_name": step.tool_name,
                "input": step.input_json,
                "depends_on": step_depends_on(step),
                "status": step.status,
                "output": step.output_json.as_ref().map(|v| clip_text(&v.to_string(), 1_000))
            })
        })
        .collect();
    let existing_val = json!(existing_json);
    let outline_val = task.plan_json.get("outline").cloned().unwrap_or(Value::Null);
    let replan_text = format!(
        "{}\n{}\n{}",
        task.request_text,
        task.goal,
        feedback.unwrap_or("").trim()
    );
    let active_intent = build_planner_guide_intent(&replan_text, &[&existing_val, &outline_val]);
    let messages = vec![
        json!({ "role": "system", "content": replan_system_prompt(&active_intent) }),
        json!({
            "role": "user",
            "content": format!(
                "原始需求：{}\n目标：{}\n当前摘要：{}\n当前大纲：{}\n用户修改意见：{}\n目标步骤：{}\n当前权限状态：{}\n现有步骤（含状态）：{}\n只读探查快照：{}\n语言：{}\n\n请输出完整的新提案 JSON，必须保留所有已完成步骤不变。",
                task.request_text,
                task.goal,
                task.summary,
                outline_val,
                feedback.unwrap_or("").trim(),
                target_key.unwrap_or(""),
                permission_state(&perms),
                clip_text(&existing_val.to_string(), MAX_CONTEXT_CHARS * 3),
                clip_text(&snapshot.to_string(), MAX_CONTEXT_CHARS * 2),
                locale.unwrap_or("zh-CN")
            )
        }),
    ];
    let (initial_value, mut conversation_messages) = run_probe_loop(
        state,
        cfg,
        principal,
        task.conversation_id,
        messages,
        active_intent,
        sse,
    )
    .await?;
    let mut current_value = initial_value;
    let default_goal = if task.goal.trim().is_empty() {
        clip_text(&task.request_text, 200)
    } else {
        task.goal.clone()
    };
    let mut normalized = normalize_plan_value(&current_value, &default_goal, None)?;
    let mut last_merged: Option<(
        Vec<PlannedStepInput>,
        Vec<CompiledStepMeta>,
        Vec<Value>,
    )> = None;
    for repair_round in 0..=MAX_REPAIR_ROUNDS {
        let (merged_steps, merged_meta, changes) = merge_replan_steps(
            steps,
            task,
            normalized.steps.clone(),
            &normalized.step_meta,
        );
        let compile_result = compile_and_validate_steps(&merged_steps, &merged_meta);
        if let Err(issues) = &compile_result {
            tracing::info!(
                stage = "replan",
                round = repair_round,
                issues_len = issues.len(),
                "AI planner compile validation failed"
            );
        }
        match compile_result {
            Ok(()) => {
                last_merged = Some((merged_steps, merged_meta, changes));
                break;
            }
            Err(issues) if repair_round == MAX_REPAIR_ROUNDS => {
                return Err(plan_compile_error(&issues));
            }
            Err(issues) => {
                emit_progress(
                    sse,
                    "compile",
                    &format!("正在校验重排计划（第 {} 轮自修）…", repair_round + 1),
                    Some(repair_round as u32 + 1),
                )
                .await;
                conversation_messages.push(json!({
                    "role": "assistant",
                    "content": current_value.to_string()
                }));
                conversation_messages.push(json!({
                    "role": "user",
                    "content": format!(
                        "重排提案未通过编译器校验，请修复问题并重新输出完整 JSON（已完成步骤必须保持不变）：\n{}",
                        serde_json::to_string_pretty(&issues).unwrap_or_default()
                    )
                }));
                let invoke_started = Instant::now();
                let output = invoke_provider_messages(
                    state,
                    cfg,
                    &conversation_messages,
                    None,
                    true,
                )
                .await?;
                tracing::info!(
                    stage = "replan",
                    round = repair_round,
                    elapsed_ms = u64::try_from(invoke_started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    finish_reason = output.finish_reason.as_deref().unwrap_or(""),
                    tool_calls = output.tool_calls.len(),
                    text_len = output.text.len(),
                    "AI planner provider call completed"
                );
                current_value = parse_provider_output(&output, cfg.max_tokens)?;
                normalized = normalize_plan_value(&current_value, &default_goal, None)?;
            }
        }
    }
    let Some((merged_steps, merged_meta, changes)) = last_merged else {
        return Err(plan_compile_error(&[]));
    };
    let (denied_actions, denied_keys) = evaluate_plan_permissions(&perms, &merged_steps);
    let (merged_steps, merged_meta) = if denied_keys.is_empty() {
        (merged_steps, merged_meta)
    } else {
        let pruned = prune_denied_steps(&merged_steps, &denied_keys);
        let kept = meta_by_key(&merged_meta);
        let meta_pruned = pruned
            .iter()
            .filter_map(|step| kept.get(&step.step_key).cloned())
            .collect();
        (pruned, meta_pruned)
    };
    let permission_message = if denied_actions.is_empty() {
        None
    } else {
        Some(permission_denied_message(&denied_actions))
    };
    let domains = plan_domains(&merged_steps);
    let outline = normalized
        .raw_outline
        .clone()
        .filter(|v| v.is_object())
        .or_else(|| task.plan_json.get("outline").cloned())
        .unwrap_or_else(|| json!({}));
    let outline_value = normalize_outline(
        &outline,
        &default_goal,
        &normalized.summary,
        &merged_meta,
        &domains,
        &normalized.manual_checkpoints,
        &normalized.assumptions,
        &normalized.questions,
        normalized.explicit_project_creation,
        normalized.target_project_id.as_deref(),
        Vec::new(),
    );
    let summary = if normalized.summary.trim().is_empty() {
        match feedback.map(str::trim).filter(|s| !s.is_empty()) {
            Some(text) => format!("已根据驳回说明重新编排：{}", clip_text(text, 120)),
            None => "已根据当前上下文重新编排执行方案".to_string(),
        }
    } else {
        normalized.summary.clone()
    };
    Ok(proposed_plan_json(
        task,
        &default_goal,
        &summary,
        &outline_value,
        normalized.clarifications.clone(),
        &merged_steps,
        &merged_meta,
        &changes,
        &denied_actions,
        permission_message.as_deref(),
        feedback,
        target_key,
    ))
}

/// Exposes the canonical tool list for tests and planner prompt assertions.
#[must_use]
pub fn supported_planner_tools() -> &'static [&'static str] {
    VALID_WORKFLOW_TOOLS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_plan_steps_and_derives_chinese_metadata() {
        let value = json!({
            "goal": "创建一个订单项目与接口",
            "summary": "先建项目再建接口",
            "steps": [
                {
                    "step_key": "create_order_project",
                    "tool_name": "create_project",
                    "input": { "code": "order-demo", "name": "订单演示" }
                },
                {
                    "step_key": "create_order_api",
                    "tool_name": "create_api",
                    "input": { "path": "/orders", "method": "GET", "name": "订单接口", "project_id": "$ref:create_order_project.output.project_id" }
                }
            ]
        });
        let normalized = normalize_plan_value(&value, "默认目标", None).unwrap();
        assert_eq!(normalized.steps.len(), 2);
        assert_eq!(normalized.step_meta[0].title, "创建项目「订单演示」");
        assert_eq!(
            normalized.steps[1].depends_on,
            vec!["create_order_project".to_string()]
        );
        assert!(should_confirm_outline(
            &normalized.steps,
            &normalized.manual_checkpoints
        ));
    }

    #[test]
    fn downgrades_unbound_clarifications_when_steps_are_present() {
        let value = json!({
            "goal": "创建项目并补充参数",
            "steps": [
                {
                    "step_key": "create_proj",
                    "tool_name": "create_project",
                    "input": { "code": "clarify-demo", "name": "澄清演示" }
                }
            ],
            "clarifications": [
                {
                    "key": "unbound",
                    "prompt": "没有绑定任何步骤",
                    "required": true
                },
                {
                    "key": "missing_step",
                    "prompt": "绑定了不存在的步骤",
                    "required": true,
                    "step_id": "ghost_step",
                    "field_path": "name"
                },
                {
                    "key": "missing_field",
                    "prompt": "缺少字段路径",
                    "required": true,
                    "step_id": "create_proj",
                    "field_path": "   "
                },
                {
                    "key": "bound",
                    "prompt": "补充项目名称",
                    "required": true,
                    "step_id": "create_proj",
                    "field_path": "name"
                }
            ]
        });
        let normalized = normalize_plan_value(&value, "默认目标", None).unwrap();
        let required_by_key: HashMap<&str, bool> = normalized
            .clarifications
            .iter()
            .map(|item| (item.key.as_str(), item.required))
            .collect();
        assert_eq!(required_by_key.get("unbound"), Some(&false));
        assert_eq!(required_by_key.get("missing_step"), Some(&false));
        assert_eq!(required_by_key.get("missing_field"), Some(&false));
        assert_eq!(required_by_key.get("bound"), Some(&true));

        // 0 步纯澄清场景保持原有 required 语义。
        let zero_steps = json!({
            "goal": "仅需澄清",
            "steps": [],
            "clarifications": [
                {
                    "key": "plain",
                    "prompt": "请补充项目用途",
                    "required": true
                }
            ]
        });
        let normalized_zero = normalize_plan_value(&zero_steps, "默认目标", None).unwrap();
        assert_eq!(normalized_zero.clarifications.len(), 1);
        assert!(normalized_zero.clarifications[0].required);
    }

    #[test]
    fn permission_precheck_collects_action_names() {
        let perms = AiPermissionsDto::default();
        let steps = vec![
            PlannedStepInput {
                step_key: "a".to_string(),
                tool_name: "create_project".to_string(),
                input: json!({}),
                depends_on: Vec::new(),
            },
            PlannedStepInput {
                step_key: "b".to_string(),
                tool_name: "create_bank_operation".to_string(),
                input: json!({}),
                depends_on: Vec::new(),
            },
        ];
        let (actions, denied) = evaluate_plan_permissions(&perms, &steps);
        assert_eq!(actions, vec!["create".to_string(), "datasource_query".to_string()]);
        assert_eq!(denied.len(), 2);
    }

    #[test]
    fn parse_provider_output_reports_truncation_with_budget() {
        let output = ProviderJsonOrToolOutput {
            text: "{\"goal\":\"demo\",\"steps\":[{\"step_key\":\"a\",\"tool_name\":\"create_project\"".to_string(),
            json: None,
            tool_calls: Vec::new(),
            message: Value::Null,
            finish_reason: Some("length".to_string()),
            prompt_tokens: 10,
            completion_tokens: 8192,
            total_tokens: 8202,
            cost_usd: None,
            budget: crate::ai::ContextBudgetReport {
                context_window: 128_000,
                reserved_output_tokens: 8192,
                available_input_tokens: 119_808,
                estimated_input_tokens: 10,
                trimmed_messages: 0,
            },
        };
        let err = parse_provider_output(&output, Some(8192)).expect_err("truncated output must fail");
        assert_eq!(err.code, "server.ai_truncated_by_max_tokens");
        assert_eq!(err.status, StatusCode::BAD_GATEWAY);
        assert!(err.message_zh.contains("finish_reason=length"), "{}", err.message_zh);
        assert!(err.message_zh.contains("8192"), "{}", err.message_zh);
        assert!(err.message_en.contains("8192"), "{}", err.message_en);
    }

    #[test]
    fn apply_page_state_prefill_mode_skips_and_strips_when_downstream_references_output() {
        let bank_page_state = json!({ "kind": "bank_op", "page_token": "tok-1" });

        // 1. Standalone bank operation with open bank_op page state gets prefill_mode=true.
        let mut standalone = vec![PlannedStepInput {
            step_key: "op1".to_string(),
            tool_name: "create_bank_operation".to_string(),
            input: json!({ "name": "Standalone SQL" }),
            depends_on: Vec::new(),
        }];
        apply_page_state_prefill_mode(&mut standalone, Some(&bank_page_state));
        assert_eq!(standalone[0].input.get("prefill_mode"), Some(&json!(true)));
        assert_eq!(standalone[0].input.get("page_token_hint"), Some(&json!("tok-1")));

        // 2. Referenced bank operation keeps persisted execution even with bank_op page state,
        //    and strips prefill_mode=true if already set.
        let mut linked = vec![
            PlannedStepInput {
                step_key: "op1".to_string(),
                tool_name: "create_bank_operation".to_string(),
                input: json!({ "name": "Linked SQL", "prefill_mode": true }),
                depends_on: Vec::new(),
            },
            PlannedStepInput {
                step_key: "api1".to_string(),
                tool_name: "update_api".to_string(),
                input: json!({
                    "api_id": "58890d66-f782-4a67-9c8f-30e07d86ada0",
                    "pre_steps": [{ "id": "s1", "kind": "bank_op", "operation_id": "$ref:op1.output.operation_id" }]
                }),
                depends_on: vec!["op1".to_string()],
            },
        ];
        apply_page_state_prefill_mode(&mut linked, Some(&bank_page_state));
        assert!(linked[0].input.get("prefill_mode").is_none());
    }

    #[test]
    fn normalize_plan_value_preserves_chinese_step_title() {
        let raw = json!({
            "goal": "创建订单接口",
            "summary": "新增一个订单查询接口",
            "steps": [{
                "step_key": "step_1",
                "tool_name": "create_api",
                "title": "创建分页查询订单列表接口",
                "input": {
                    "project_id": "11111111-1111-1111-1111-111111111111",
                    "name": "查询订单列表",
                    "protocol": "http",
                    "method": "POST",
                    "path": "/orders/list"
                }
            }]
        });
        let normalized = normalize_plan_value(&raw, "创建订单接口", None).expect("normalize");
        assert_eq!(normalized.step_meta[0].title, "创建分页查询订单列表接口");
    }
}
