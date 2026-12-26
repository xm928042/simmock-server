use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Value};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::auth::{
    authorize_project_access, resolve_project, AuthPrincipal, ProjectRecord, ProjectRole,
};
use crate::error::ServerError;
use crate::routers::apis::ApiRecord;
use crate::routers::examples::ExampleRecord;

/// Deterministic fast-path intent classification aligned with the frontend `assistantIntents.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastPathIntent {
    Navigate {
        route_name: &'static str,
        label_zh: &'static str,
        label_en: &'static str,
    },
    CapabilityOverview,
    CallLogHint,
    None,
}

const NAV_ROUTES: &[(&str, &str, &str, &str)] = &[
    ("项目列表", "projects", "项目列表", "Projects"),
    ("审计", "audit", "审计日志", "Audit Logs"),
    ("用户管理", "users", "用户管理", "User Management"),
    ("设置", "settings", "系统设置", "Settings"),
];

const NAV_VERBS: &[&str] = &["打开", "跳到", "跳转", "去", "看看", "进入"];

fn capability_overview_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:你|您)(?:都|还|到底)?(?:能|能够|可以|会)(?:帮我|给我|为我)?(?:做|干)(?:些|点|什么|哪些|啥|嘛)|(?:你|您)(?:都|还)?(?:有|具备)(?:些|哪些|什么)?(?:能力|功能|本领)|(?:你|您)(?:都|还)?会(?:些|点|什么|哪些|啥|嘛)|(?:你|您)擅长(?:什么|哪些|啥)|(?:你|您)的(?:能力|功能)(?:是)?(?:什么|哪些)|what\s+(?:can|could)\s+you\s+(?:do(?:\s+for\s+me)?|help(?:\s+me)?(?:\s+with)?)|how\s+can\s+you\s+help|what\s+you\s+can\s+do|what\s+are\s+your\s+(?:capabilities|functions)")
            .expect("capability overview regex must compile")
    })
}

fn call_log_hint_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:调用记录|调用日志|请求日志|访问日志|错误日志|异常日志|调用情况|调用量|接口调用|调用[^，。；\n]{0,8}(?:接口|请求|记录|次数|数量)|慢请求|最慢|响应慢|偏慢|延迟|未命中|没命中|超时|日志\s*(?:id|编号|#)|log\s*(?:id|#|no\.?)|5xx|4xx|(?:^|[^0-9])[45][0-9][0-9](?:[^0-9]|$)|(?:接口|请求)[^，。；\n]{0,6}(?:报错|异常|失败|超时|错误)|(?:排查|诊断)[^，。；\s]{0,8}(?:接口|请求|调用|日志|异常|错误|失败)|call\s*logs?|request\s*logs?|api\s*calls?|slow\s+requests?|failed\s+requests?|api\s+(?:failure|error)|request\s+failure|troubleshoot[^.\n]{0,32}(?:api|request|call|failure|error))")
            .expect("call log hint regex must compile")
    })
}

fn manual_qa_question_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:怎么(?:配|配置|写|用|设置|使用|理解|工作|生效)|如何(?:配|配置|写|用|设置|使用|理解|排查|区分)|怎样(?:配|配置|写|用|设置)|(?:是什么|什么是|什么(?:意思|区别|关系))|为什么|有何区别|有哪些区别|原理|语法|规则|写法|配置方法|使用方式|用法|手册|文档|教程|解释一下|说明一下|how\s+(?:do\s+i|to|does)|what\s+(?:is|are|does)|explain\s+)")
            .expect("manual QA regex must compile")
    })
}

fn explicit_workflow_action_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:帮我|请|替我|给我)?(?:创建|新建|生成|添加|新增|修改|编辑|更新|删除|移除|销毁|试运行|试发|执行|构建|搭建|补全|配置一个|配一个)|create\s+|add\s+|generate\s+|update\s+|delete\s+|remove\s+|try_send|run\s+api")
            .expect("explicit workflow action regex must compile")
    })
}

/// Returns `true` when the prompt asks a conceptual / how-to question that belongs to manual RAG Q&A
/// rather than generating or mutating workflow resources.
#[must_use]
pub fn is_manual_qa_question(message: &str) -> bool {
    let text = message.trim();
    if text.is_empty() {
        return false;
    }
    manual_qa_question_regex().is_match(text) && !explicit_workflow_action_regex().is_match(text)
}

/// Classifies deterministic navigation, capability overview, and call-log intents without invoking any model.
#[must_use]
pub fn classify_fast_path(message: &str) -> FastPathIntent {
    let text = message.trim();
    if text.is_empty() {
        return FastPathIntent::None;
    }
    if NAV_VERBS.iter().any(|verb| text.contains(verb)) {
        for (alias, route_name, label_zh, label_en) in NAV_ROUTES {
            if text.contains(alias) {
                return FastPathIntent::Navigate {
                    route_name,
                    label_zh,
                    label_en,
                };
            }
        }
    }
    if capability_overview_regex().is_match(text) {
        return FastPathIntent::CapabilityOverview;
    }
    if call_log_hint_regex().is_match(text) {
        return FastPathIntent::CallLogHint;
    }
    FastPathIntent::None
}

async fn authorize_viewer_project(
    pool: &PgPool,
    principal: &AuthPrincipal,
    project_id: Uuid,
) -> Result<ProjectRecord, ServerError> {
    let project = resolve_project(pool, &project_id.to_string()).await?;
    authorize_project_access(pool, principal, &project, ProjectRole::Viewer).await?;
    Ok(project)
}

fn probe_error(err: ServerError) -> String {
    format!("{} / {}", err.message_zh, err.message_en)
}

/// Lists projects accessible to the authenticated user (`Viewer+`), with zero secret material.
pub async fn list_accessible_projects(
    pool: &PgPool,
    principal: &AuthPrincipal,
) -> Result<Value, ServerError> {
    let user = principal.require_user()?;
    #[derive(FromRow)]
    struct ProjectProbeRow {
        id: Uuid,
        code: String,
        name: String,
        description: String,
        faker_locale: String,
        base_path: String,
        default_port: i32,
        is_public: bool,
        is_disabled: bool,
        my_role: String,
    }
    let rows = sqlx::query_as::<_, ProjectProbeRow>(
        r#"
        SELECT p.id, p.code, p.name, p.description, p.faker_locale, p.base_path,
               p.default_port, p.is_public, p.is_disabled,
               CASE WHEN $2 THEN COALESCE(m.role, 'owner') ELSE COALESCE(m.role, 'viewer') END AS my_role
        FROM simmock_projects p
        LEFT JOIN simmock_project_members m ON m.project_id = p.id AND m.user_id = $1
        WHERE $2 OR m.user_id IS NOT NULL OR (p.is_public = TRUE AND p.is_disabled = FALSE)
        ORDER BY p.updated_at DESC, p.id ASC
        LIMIT 100
        "#,
    )
    .bind(user.user_id)
    .bind(user.is_super_admin)
    .fetch_all(pool)
    .await?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            json!({
                "id": row.id,
                "code": row.code,
                "name": row.name,
                "description": row.description,
                "faker_locale": row.faker_locale,
                "base_path": row.base_path,
                "default_port": row.default_port,
                "is_public": row.is_public,
                "is_disabled": row.is_disabled,
                "my_role": row.my_role
            })
        })
        .collect();
    Ok(json!({ "items": items }))
}

#[derive(FromRow)]
struct OverviewDirectoryRow {
    id: Uuid,
    parent_id: Option<Uuid>,
    path: String,
    name: String,
}

#[derive(FromRow)]
struct OverviewApiRow {
    id: Uuid,
    directory_id: Option<Uuid>,
    protocol: String,
    method: String,
    path: String,
    match_type: String,
    priority: i32,
    name: String,
    description: String,
    grpc_spec: Option<Value>,
    example_count: i64,
}

#[derive(FromRow)]
struct OverviewVariableRow {
    id: Uuid,
    set_id: Uuid,
    set_slug: String,
    name: String,
    is_secret: bool,
    description: String,
    plain_value: Option<String>,
}

#[derive(FromRow)]
struct OverviewDatasourceRow {
    id: Uuid,
    name: String,
    db_type: String,
}

/// Returns a bounded, secret-free overview of one accessible project (directories, APIs, variables, datasource names).
pub async fn get_project_overview(
    pool: &PgPool,
    principal: &AuthPrincipal,
    project_id: Uuid,
) -> Result<Value, ServerError> {
    let project = authorize_viewer_project(pool, principal, project_id).await?;

    let directories = sqlx::query_as::<_, OverviewDirectoryRow>(
        "SELECT id, parent_id, path, name FROM simmock_directories
         WHERE project_id = $1 ORDER BY sort_order ASC, path ASC LIMIT 200",
    )
    .bind(project.id)
    .fetch_all(pool)
    .await?;

    let apis = sqlx::query_as::<_, OverviewApiRow>(
        r#"
        SELECT a.id, a.directory_id, a.protocol, a.method, a.path, a.match_type,
               a.priority, a.name, a.description, a.grpc_spec,
               (SELECT COUNT(*) FROM simmock_api_examples ex WHERE ex.api_id = a.id) AS example_count
        FROM simmock_apis a
        WHERE a.project_id = $1
        ORDER BY a.sort_order ASC, a.priority DESC, a.created_at DESC, a.id ASC
        LIMIT 100
        "#,
    )
    .bind(project.id)
    .fetch_all(pool)
    .await?;

    let variables = sqlx::query_as::<_, OverviewVariableRow>(
        r#"
        SELECT v.id, v.set_id, s.slug AS set_slug, v.name, v.is_secret, v.description,
               CASE WHEN v.is_secret THEN NULL ELSE v.value END AS plain_value
        FROM simmock_bank_variables v
        INNER JOIN simmock_bank_variable_sets s ON s.id = v.set_id
        WHERE v.project_id = $1 AND s.owner_user_id IS NULL
        ORDER BY s.is_builtin DESC, s.sort_order ASC, s.slug ASC, v.created_at ASC, v.name ASC
        LIMIT 200
        "#,
    )
    .bind(project.id)
    .fetch_all(pool)
    .await?;

    let datasources = sqlx::query_as::<_, OverviewDatasourceRow>(
        "SELECT id, name, db_type FROM simmock_data_sources
         WHERE project_id = $1 ORDER BY name ASC, id ASC LIMIT 100",
    )
    .bind(project.id)
    .fetch_all(pool)
    .await?;

    Ok(json!({
        "project": {
            "id": project.id,
            "code": project.code,
            "name": project.name,
            "description": project.description,
            "faker_locale": project.faker_locale,
            "base_path": project.base_path,
            "default_port": project.default_port,
            "is_public": project.is_public,
            "is_disabled": project.is_disabled
        },
        "directories": directories.into_iter().map(|d| json!({
            "id": d.id, "parent_id": d.parent_id, "path": d.path, "name": d.name
        })).collect::<Vec<_>>(),
        "apis": apis.into_iter().map(|a| json!({
            "id": a.id,
            "directory_id": a.directory_id,
            "protocol": a.protocol,
            "method": a.method,
            "path": a.path,
            "match_type": a.match_type,
            "priority": a.priority,
            "name": a.name,
            "description": a.description,
            "grpc_spec": a.grpc_spec,
            "example_count": a.example_count
        })).collect::<Vec<_>>(),
        "variables": variables.into_iter().map(|v| json!({
            "id": v.id,
            "set_id": v.set_id,
            "set_slug": v.set_slug,
            "name": v.name,
            "is_secret": v.is_secret,
            "description": v.description,
            "value": if v.is_secret { None } else { v.plain_value }
        })).collect::<Vec<_>>(),
        "datasources": datasources.into_iter().map(|d| json!({
            "id": d.id, "name": d.name, "db_type": d.db_type
        })).collect::<Vec<_>>()
    }))
}

/// Returns one API endpoint with its protocol details, pre/post steps, and at most 20 examples.
pub async fn get_api_detail(
    pool: &PgPool,
    principal: &AuthPrincipal,
    project_id: Uuid,
    api_id: Uuid,
) -> Result<Value, ServerError> {
    authorize_viewer_project(pool, principal, project_id).await?;
    let api = sqlx::query_as::<_, ApiRecord>(
        r#"
        SELECT id, project_id, directory_id, protocol, method, path, match_type,
               priority, sort_order, name, description, pre_steps, post_steps,
               grpc_spec, assertions, canonical_hash, created_at, updated_at
        FROM simmock_apis
        WHERE id = $1 AND project_id = $2
        "#,
    )
    .bind(api_id)
    .bind(project_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| ServerError::not_found("接口不存在", "API not found"))?;

    let examples = sqlx::query_as::<_, ExampleRecord>(
        r#"
        SELECT id, api_id, name, match_headers, match_query, match_body, match_mode,
               match_path_params, pre_steps, status_code, response_headers, response_body,
               response_format, asset_refs, response_delay, delay_strategy, delay_min,
               delay_max, asset_delivery, is_recorded, is_default, sort_order,
               sse_events, ws_rules, latest_version_no, created_at, updated_at
        FROM simmock_api_examples
        WHERE api_id = $1
        ORDER BY sort_order ASC, created_at ASC
        LIMIT 20
        "#,
    )
    .bind(api.id)
    .fetch_all(pool)
    .await?;

    let examples_truncated = examples.len() >= 20;
    Ok(json!({
        "api": api,
        "examples": examples,
        "examples_truncated": examples_truncated
    }))
}

/// Lists project datasources with only `id`, `name`, and `db_type` (never credentials or connection strings).
pub async fn list_project_datasources(
    pool: &PgPool,
    principal: &AuthPrincipal,
    project_id: Uuid,
) -> Result<Value, ServerError> {
    authorize_viewer_project(pool, principal, project_id).await?;
    let rows = sqlx::query_as::<_, OverviewDatasourceRow>(
        "SELECT id, name, db_type FROM simmock_data_sources
         WHERE project_id = $1 ORDER BY name ASC, id ASC LIMIT 200",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(|row| json!({ "id": row.id, "name": row.name, "db_type": row.db_type }))
        .collect();
    Ok(json!({ "items": items }))
}

#[derive(FromRow)]
struct AssetProbeRow {
    id: Uuid,
    name: String,
    mime: String,
    filename: String,
    is_proto: bool,
}

/// Lists project assets with only `id`, `name`, `mime`, `filename`, and `is_proto`.
pub async fn list_project_assets(
    pool: &PgPool,
    principal: &AuthPrincipal,
    project_id: Uuid,
) -> Result<Value, ServerError> {
    authorize_viewer_project(pool, principal, project_id).await?;
    let rows = sqlx::query_as::<_, AssetProbeRow>(
        r#"
        SELECT id, name, mime_type AS mime, filename, (kind = 'proto') AS is_proto
        FROM simmock_assets
        WHERE project_id = $1
        ORDER BY created_at ASC, id ASC
        LIMIT 200
        "#,
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            json!({
                "id": row.id,
                "name": row.name,
                "mime": row.mime,
                "filename": row.filename,
                "is_proto": row.is_proto
            })
        })
        .collect();
    Ok(json!({ "items": items }))
}

#[derive(FromRow)]
struct BankOperationProbeRow {
    id: Uuid,
    key: String,
    name: String,
    op_type: String,
    datasource_id: Option<Uuid>,
    sql_text: Option<String>,
    timeout_ms: i32,
    max_rows: i32,
    is_write: bool,
    description: String,
    capture_rules: Value,
}

/// Lists data bank operations visible in the project (bounded to 100 rows, no secret values).
pub async fn list_bank_operations(
    pool: &PgPool,
    principal: &AuthPrincipal,
    project_id: Uuid,
) -> Result<Value, ServerError> {
    authorize_viewer_project(pool, principal, project_id).await?;
    let rows = sqlx::query_as::<_, BankOperationProbeRow>(
        r#"
        SELECT id, key, name, op_type, datasource_id, sql_text, timeout_ms, max_rows,
               is_write, description, capture_rules
        FROM simmock_bank_operations
        WHERE project_id = $1
        ORDER BY created_at ASC, id ASC
        LIMIT 100
        "#,
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            json!({
                "id": row.id,
                "key": row.key,
                "name": row.name,
                "op_type": row.op_type,
                "datasource_id": row.datasource_id,
                "sql_text": row.sql_text,
                "timeout_ms": row.timeout_ms,
                "max_rows": row.max_rows,
                "is_write": row.is_write,
                "description": row.description,
                "capture_rules": row.capture_rules
            })
        })
        .collect();
    Ok(json!({ "items": items }))
}

#[derive(FromRow)]
struct SessionStepRow {
    tool_name: String,
    output_json: Option<Value>,
}

/// Tracks still-alive resources created by completed workflow steps in the same conversation.
pub async fn get_session_created_resources(
    pool: &PgPool,
    principal: &AuthPrincipal,
    conversation_id: Uuid,
) -> Result<Value, ServerError> {
    let user = principal.require_user()?;
    let task_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_ai_workflow_tasks
         WHERE conversation_id = $1 AND user_id = $2
         ORDER BY created_at ASC LIMIT 100",
    )
    .bind(conversation_id)
    .bind(user.user_id)
    .fetch_all(pool)
    .await?;

    let mut result = json!({
        "conversation_id": conversation_id,
        "projects": [],
        "directories": [],
        "apis": [],
        "examples": [],
        "bank_operations": []
    });
    if task_ids.is_empty() {
        return Ok(result);
    }

    let step_rows = sqlx::query_as::<_, SessionStepRow>(
        r#"
        SELECT tool_name, output_json
        FROM simmock_ai_workflow_steps
        WHERE task_id = ANY($1)
          AND status IN ('completed', 'succeeded')
          AND output_json IS NOT NULL
        ORDER BY created_at ASC
        "#,
    )
    .bind(&task_ids)
    .fetch_all(pool)
    .await?;

    let mut project_ids: Vec<Uuid> = Vec::new();
    let mut directory_ids: Vec<Uuid> = Vec::new();
    let mut api_ids: Vec<Uuid> = Vec::new();
    let mut example_ids: Vec<Uuid> = Vec::new();
    let mut operation_ids: Vec<Uuid> = Vec::new();
    let mut seen: HashSet<Uuid> = HashSet::new();
    let mut push_id = |raw: Option<&str>, target: &mut Vec<Uuid>| {
        if let Some(id) = raw.and_then(|s| Uuid::parse_str(s.trim()).ok()) {
            if seen.insert(id) {
                target.push(id);
            }
        }
    };
    for row in &step_rows {
        let Some(out) = row.output_json.as_ref() else {
            continue;
        };
        if let Some(project_raw) = out.get("project_id").and_then(Value::as_str) {
            push_id(Some(project_raw), &mut project_ids);
        }
        match row.tool_name.as_str() {
            "create_project" => {
                push_id(out.get("project_id").and_then(Value::as_str), &mut project_ids);
            }
            "create_directory" => {
                push_id(out.get("directory_id").and_then(Value::as_str), &mut directory_ids);
            }
            "create_api" => {
                push_id(out.get("api_id").and_then(Value::as_str), &mut api_ids);
            }
            "create_example" => {
                push_id(out.get("example_id").and_then(Value::as_str), &mut example_ids);
            }
            "create_bank_operation" => {
                push_id(
                    out.get("operation_id").and_then(Value::as_str),
                    &mut operation_ids,
                );
            }
            _ => {}
        }
    }

    let mut accessible_projects: BTreeMap<Uuid, ProjectRecord> = BTreeMap::new();
    if !project_ids.is_empty() {
        let projects = sqlx::query_as::<_, ProjectRecord>(
            r#"
            SELECT id, code, name, description, faker_locale, base_path, default_port,
                   global_headers, cors_origins, upstream_proxy, default_datasource_id,
                   owner_id, is_public, is_disabled, record_misses, log_retention_days,
                   created_at, updated_at
            FROM simmock_projects
            WHERE id = ANY($1)
            "#,
        )
        .bind(&project_ids)
        .fetch_all(pool)
        .await?;
        for project in projects {
            if authorize_project_access(pool, principal, &project, ProjectRole::Viewer)
                .await
                .is_ok()
            {
                accessible_projects.insert(project.id, project);
            }
        }
    }

    let mut directories = Vec::new();
    if !directory_ids.is_empty() {
        #[derive(FromRow)]
        struct DirectoryProbe {
            id: Uuid,
            project_id: Uuid,
            path: String,
            name: String,
        }
        let rows = sqlx::query_as::<_, DirectoryProbe>(
            "SELECT id, project_id, path, name FROM simmock_directories WHERE id = ANY($1)",
        )
        .bind(&directory_ids)
        .fetch_all(pool)
        .await?;
        for row in rows {
            if let Some(project) = accessible_projects.get(&row.project_id) {
                directories.push(json!({
                    "id": row.id,
                    "project_id": row.project_id,
                    "project_name": project.name,
                    "path": row.path,
                    "name": row.name
                }));
            }
        }
    }

    let mut apis = Vec::new();
    if !api_ids.is_empty() {
        #[derive(FromRow)]
        struct ApiProbe {
            id: Uuid,
            project_id: Uuid,
            protocol: String,
            method: String,
            path: String,
            name: String,
        }
        let rows = sqlx::query_as::<_, ApiProbe>(
            "SELECT id, project_id, protocol, method, path, name FROM simmock_apis WHERE id = ANY($1)",
        )
        .bind(&api_ids)
        .fetch_all(pool)
        .await?;
        for row in rows {
            if let Some(project) = accessible_projects.get(&row.project_id) {
                apis.push(json!({
                    "id": row.id,
                    "project_id": row.project_id,
                    "project_name": project.name,
                    "protocol": row.protocol,
                    "method": row.method,
                    "path": row.path,
                    "name": row.name
                }));
            }
        }
    }

    let mut examples = Vec::new();
    if !example_ids.is_empty() {
        #[derive(FromRow)]
        struct ExampleProbe {
            id: Uuid,
            api_id: Uuid,
            project_id: Uuid,
            name: String,
            status_code: i32,
        }
        let rows = sqlx::query_as::<_, ExampleProbe>(
            r#"
            SELECT e.id, e.api_id, a.project_id, e.name, e.status_code
            FROM simmock_api_examples e
            INNER JOIN simmock_apis a ON a.id = e.api_id
            WHERE e.id = ANY($1)
            "#,
        )
        .bind(&example_ids)
        .fetch_all(pool)
        .await?;
        for row in rows {
            if let Some(project) = accessible_projects.get(&row.project_id) {
                examples.push(json!({
                    "id": row.id,
                    "api_id": row.api_id,
                    "project_id": row.project_id,
                    "project_name": project.name,
                    "name": row.name,
                    "status_code": row.status_code
                }));
            }
        }
    }

    let mut bank_operations = Vec::new();
    if !operation_ids.is_empty() {
        #[derive(FromRow)]
        struct OperationProbe {
            id: Uuid,
            project_id: Uuid,
            key: String,
            name: String,
            op_type: String,
        }
        let rows = sqlx::query_as::<_, OperationProbe>(
            "SELECT id, project_id, key, name, op_type FROM simmock_bank_operations WHERE id = ANY($1)",
        )
        .bind(&operation_ids)
        .fetch_all(pool)
        .await?;
        for row in rows {
            if let Some(project) = accessible_projects.get(&row.project_id) {
                bank_operations.push(json!({
                    "id": row.id,
                    "project_id": row.project_id,
                    "project_name": project.name,
                    "key": row.key,
                    "name": row.name,
                    "op_type": row.op_type
                }));
            }
        }
    }

    let projects: Vec<Value> = accessible_projects
        .values()
        .map(|p| {
            json!({
                "id": p.id,
                "code": p.code,
                "name": p.name,
                "description": p.description,
                "is_public": p.is_public
            })
        })
        .collect();

    result["projects"] = Value::Array(projects);
    result["directories"] = Value::Array(directories);
    result["apis"] = Value::Array(apis);
    result["examples"] = Value::Array(examples);
    result["bank_operations"] = Value::Array(bank_operations);
    Ok(result)
}

fn parse_uuid_arg(args: &Value, name: &str) -> Result<Uuid, String> {
    let raw = args
        .get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("缺少必填参数 `{name}` / Missing required argument `{name}`"))?;
    Uuid::parse_str(raw)
        .map_err(|_| format!("参数 `{name}` 不是有效 UUID / Invalid UUID for `{name}`"))
}

async fn resolve_project_arg(
    pool: &PgPool,
    principal: &AuthPrincipal,
    args: &Value,
) -> Result<Uuid, String> {
    let raw = args
        .get("project_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            "缺少必填参数 `project_id` / Missing required argument `project_id`".to_string()
        })?;
    let project = if let Ok(id) = Uuid::parse_str(raw) {
        authorize_viewer_project(pool, principal, id)
            .await
            .map_err(probe_error)?
    } else {
        let project = resolve_project(pool, raw).await.map_err(probe_error)?;
        authorize_project_access(pool, principal, &project, ProjectRole::Viewer)
            .await
            .map_err(probe_error)?;
        project
    };
    Ok(project.id)
}

/// OpenAI-compatible function tool schemas for the read-only probe phase.
#[must_use]
pub fn probe_tool_schemas() -> Vec<Value> {
    let project_id_schema = json!({
        "type": "string",
        "description": "Project UUID or code visible to the current user."
    });
    vec![
        json!({
            "type": "function",
            "function": {
                "name": "list_accessible_projects",
                "description": "列出当前用户有权访问的项目（只读，不含任何密钥）。",
                "parameters": { "type": "object", "properties": {}, "required": [] }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "get_project_overview",
                "description": "查看项目概览：目录、5 协议接口摘要、变量列表与数据源名称（只读，绝不返回密钥或连接串）。",
                "parameters": {
                    "type": "object",
                    "properties": { "project_id": project_id_schema },
                    "required": ["project_id"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "get_api_detail",
                "description": "查看单个接口的完整定义、grpc_spec、前后置步骤与示例列表（只读）。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "project_id": project_id_schema.clone(),
                        "api_id": { "type": "string", "description": "API UUID." }
                    },
                    "required": ["project_id", "api_id"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "list_project_datasources",
                "description": "列出项目数据源（仅返回 id、name、db_type，严禁返回密码或连接串）。",
                "parameters": {
                    "type": "object",
                    "properties": { "project_id": project_id_schema.clone() },
                    "required": ["project_id"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "list_project_assets",
                "description": "列出项目资源库文件（id、name、mime、filename、is_proto）。",
                "parameters": {
                    "type": "object",
                    "properties": { "project_id": project_id_schema.clone() },
                    "required": ["project_id"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "list_bank_operations",
                "description": "列出项目数据银行操作定义（只读）。",
                "parameters": {
                    "type": "object",
                    "properties": { "project_id": project_id_schema.clone() },
                    "required": ["project_id"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "get_session_created_resources",
                "description": "查看同一会话此前已完成步骤创建且仍然存活的项目、目录、接口、示例与数据银行操作。",
                "parameters": { "type": "object", "properties": {}, "required": [] }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "get_request_log_detail",
                "description": "按日志 UUID 读取单条脱敏调用日志摘要、识别请求体格式/键名、match_diagnostics 与关联接口规则复演（只读，RBAC 校验，绝不返回敏感头值或期望值）。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "log_id": { "type": "string", "description": "Request log UUID." },
                        "project_id": { "type": "string", "description": "Optional project UUID to scope lookup." }
                    },
                    "required": ["log_id"]
                }
            }
        }),
    ]
}

/// Executes one read-only probe tool by name under the caller's RBAC visibility.
pub async fn execute_probe_tool(
    pool: &PgPool,
    principal: &AuthPrincipal,
    conversation_id: Option<Uuid>,
    tool_name: &str,
    arguments: &Value,
) -> Result<Value, String> {
    let args = if arguments.is_object() {
        arguments
    } else {
        &Value::Null
    };
    match tool_name {
        "list_accessible_projects" => list_accessible_projects(pool, principal)
            .await
            .map_err(probe_error),
        "get_project_overview" => {
            let project_id = resolve_project_arg(pool, principal, args).await?;
            get_project_overview(pool, principal, project_id)
                .await
                .map_err(probe_error)
        }
        "get_api_detail" => {
            let project_id = resolve_project_arg(pool, principal, args).await?;
            let api_id = parse_uuid_arg(args, "api_id")?;
            get_api_detail(pool, principal, project_id, api_id)
                .await
                .map_err(probe_error)
        }
        "list_project_datasources" => {
            let project_id = resolve_project_arg(pool, principal, args).await?;
            list_project_datasources(pool, principal, project_id)
                .await
                .map_err(probe_error)
        }
        "list_project_assets" => {
            let project_id = resolve_project_arg(pool, principal, args).await?;
            list_project_assets(pool, principal, project_id)
                .await
                .map_err(probe_error)
        }
        "list_bank_operations" => {
            let project_id = resolve_project_arg(pool, principal, args).await?;
            list_bank_operations(pool, principal, project_id)
                .await
                .map_err(probe_error)
        }
        "get_session_created_resources" => {
            let Some(conv_id) = conversation_id else {
                return Ok(json!({
                    "conversation_id": Value::Null,
                    "projects": [],
                    "directories": [],
                    "apis": [],
                    "examples": [],
                    "bank_operations": []
                }));
            };
            get_session_created_resources(pool, principal, conv_id)
                .await
                .map_err(probe_error)
        }
        "get_request_log_detail" => {
            let log_id = parse_uuid_arg(args, "log_id")?;
            let scoped_pid = args
                .get("project_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s.trim()).ok());
            match crate::ai::log_analyzer::inspect_single_request_log(
                pool, principal, log_id, scoped_pid,
            )
            .await
            .map_err(probe_error)?
            {
                Some(diag) => serde_json::to_value(diag).map_err(|e| e.to_string()),
                None => Ok(json!({ "found": false })),
            }
        }
        other => Err(format!(
            "未知的只读探查工具 `{other}` / Unknown read-only probe tool `{other}`"
        )),
    }
}

/// Seeds a bounded project snapshot for planner prompts without invoking a model.
pub async fn seed_project_snapshot(
    pool: &PgPool,
    principal: &AuthPrincipal,
    project_id: Option<Uuid>,
) -> Value {
    if let Some(pid) = project_id {
        match get_project_overview(pool, principal, pid).await {
            Ok(overview) => return json!({ "project_overview": overview }),
            Err(err) => return json!({ "project_overview_error": err.message_zh }),
        }
    }
    match list_accessible_projects(pool, principal).await {
        Ok(projects) => json!({
            "accessible_projects": projects.get("items").cloned().unwrap_or_else(|| json!([]))
        }),
        Err(err) => json!({ "accessible_projects_error": err.message_zh }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_path_navigation_and_overview_rules_align_with_frontend() {
        assert_eq!(
            classify_fast_path("帮我打开审计"),
            FastPathIntent::Navigate {
                route_name: "audit",
                label_zh: "审计日志",
                label_en: "Audit Logs"
            }
        );
        assert_eq!(
            classify_fast_path("去设置页面"),
            FastPathIntent::Navigate {
                route_name: "settings",
                label_zh: "系统设置",
                label_en: "Settings"
            }
        );
        assert_eq!(
            classify_fast_path("你都能帮我做些什么"),
            FastPathIntent::CapabilityOverview
        );
        assert_eq!(
            classify_fast_path("What can you do?"),
            FastPathIntent::CapabilityOverview
        );
        assert_eq!(
            classify_fast_path("帮我排查最近接口调用异常"),
            FastPathIntent::CallLogHint
        );
        assert_eq!(classify_fast_path("创建一个订单项目"), FastPathIntent::None);
        assert_eq!(classify_fast_path("   "), FastPathIntent::None);
    }

    #[test]
    fn manual_qa_detector_separates_howto_questions_from_mutations() {
        assert!(is_manual_qa_question("前置步骤怎么配置"));
        assert!(is_manual_qa_question("pre_steps 怎么写"));
        assert!(is_manual_qa_question("How to configure pre_steps?"));
        assert!(is_manual_qa_question("匹配优先级是什么"));
        assert!(!is_manual_qa_question("创建一个带前置步骤的订单接口"));
        assert!(!is_manual_qa_question("帮我配置这个接口的前置步骤"));
        assert!(!is_manual_qa_question("帮我生成一个动态响应模板"));
    }

    #[test]
    fn probe_tool_schemas_expose_all_read_only_tools() {
        let names: Vec<String> = probe_tool_schemas()
            .iter()
            .filter_map(|item| {
                item.pointer("/function/name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect();
        for expected in [
            "list_accessible_projects",
            "get_project_overview",
            "get_api_detail",
            "list_project_datasources",
            "list_project_assets",
            "list_bank_operations",
            "get_session_created_resources",
            "get_request_log_detail",
        ] {
            assert!(
                names.iter().any(|name| name == expected),
                "missing tool {expected}"
            );
        }
    }
}
