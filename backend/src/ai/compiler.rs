use std::collections::{BTreeMap, HashMap, HashSet};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use simmock_matcher::{compile_linear_regex, eval_jsonpath, MatchOperator};
use simmock_protocol::{ScenarioStepKind, ScenarioStepSpec};
use simmock_runner::validate_sql_access;
use simmock_template::{
    build_template_context, BilingualError, TemplateEngine, TemplateRequestContext,
};
use uuid::Uuid;

use crate::ai::workflow::{PlannedStepInput, VALID_WORKFLOW_TOOLS};
use crate::routers::apis::{normalize_api_path, validate_api_path};

const VALID_PROTOCOLS: &[&str] = &["http", "graphql", "sse", "websocket", "grpc"];
const VALID_MATCH_TYPES: &[&str] = &["exact", "template", "contains", "regex"];
const VALID_GRPC_CALL_TYPES: &[&str] = &[
    "unary",
    "server_streaming",
    "client_streaming",
    "bidi_streaming",
];
const MAX_DELAY_MS: i64 = 30_000;
const MIN_INTERVAL_MS: i64 = 10;

/// Authoritative SimMock template syntax and empty-preview fallback contract shared across prompts.
pub use crate::ai::guide::TEMPLATE_SYNTAX_GUIDE as SIMMOCK_TEMPLATE_SYNTAX_GUIDE;

/// Builds the same default empty-request preview context used by `POST /api/template/preview`.
#[must_use]
pub fn build_ai_preview_context(
    mut vars: BTreeMap<String, Value>,
    protocol: Option<&str>,
    include_ws_message: bool,
) -> Value {
    vars.entry("global".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let mut ctx = build_template_context(&TemplateRequestContext {
        method: "GET".to_string(),
        path: "/".to_string(),
        vars,
        ..Default::default()
    });
    if let Value::Object(ref mut map) = ctx {
        if protocol.is_some_and(|p| p.trim().eq_ignore_ascii_case("graphql")) {
            map.insert(
                "graphql".to_string(),
                json!({
                    "operationName": "",
                    "operation_name": "",
                    "query": "",
                    "variables": {}
                }),
            );
        }
        if include_ws_message {
            map.insert(
                "message".to_string(),
                json!({ "payload": "", "text": "", "json": {} }),
            );
        }
    }
    ctx
}

/// Formats a `BilingualError` from `simmock-template` with concrete LLM self-repair instructions.
#[must_use]
pub fn format_template_repair_hint(err: &BilingualError) -> (String, String) {
    if err.code == "template.var_cycle_detected" {
        return (
            format!(
                "{}（修复指引：检测到变量自引用或互引用环，请拆解变量依赖，确保 env.* / vars.<set_slug>.* 引用为无环且不超过 3 层）",
                err.zh
            ),
            format!(
                "{} (Repair hint: a variable self- or mutual-reference cycle was detected; break the cycle so references form a DAG within 3 hops.)",
                err.en
            ),
        );
    }
    if err.code == "template.unknown_directive" {
        return (
            format!(
                "{}（修复指引：JSON 对象键位仅允许 7 个指令 $set/$if/$then/$else/$switch/$default/$raw；$switch 须配合 cases 对象与可选 $default；若需动态键请写 \"${{...}}\"，字面量键请写 \"$${{...}}\"）",
                err.zh
            ),
            format!(
                "{} (Repair hint: only 7 JSON directives are valid: $set/$if/$then/$else/$switch/$default/$raw; $switch requires a `cases` object and optional `$default`; write dynamic keys as \"${{...}}\" and literal keys as \"$${{...}}\".)",
                err.en
            ),
        );
    }
    if err.code == "template.undefined_variable"
        || err.zh.contains("未定义")
        || err.en.to_ascii_lowercase().contains("undefined")
    {
        return (
            format!(
                "{}（修复指引：空请求预览时 request.body 为 null，取 body 字段须写 ${{default(request.body, {{}}).get('k', '默认值')}}，不要写 req.body.k 或 default(request.body.k, ...)；query/path_params/headers/vars 须用 default(val, fallback) 严格传 2 个参数兜底；时间用 now()/now_iso()/date_format(now(), '%Y-%m-%d %H:%M:%S')，禁止 datetime.now；random_int(min, max)/random_float(min, max) 为顶层内置函数（严禁写 faker.random_int）；中文/默认语种直接写 faker.method() 或 faker_zh.method()，严禁写不存在的 faker_cn.*/faker_zh_CN.*/faker_jp.*/faker_us.*/faker_kr.*/faker_tw.*/faker_uk.*/faker_br.*，请改用官方前缀如 faker_zh.*/faker_ja.*/faker_en_us.* 并带 ()，禁止 faker.numerify）",
                err.zh
            ),
            format!(
                "{} (Repair hint: in empty preview `request.body` is null, use `${{default(request.body, {{}}).get('k', 'fallback')}}` instead of `req.body.k` or `default(request.body.k, ...)`; wrap query/path_params/headers/vars in `default(val, fallback)` with strictly 2 arguments; use `now()`/`now_iso()`/`date_format(now(), ...)` instead of `datetime.now`; `random_int(min, max)` and `random_float(min, max)` are top-level builtins (never `faker.random_int`); use `faker.method()` or canonical locale prefixes (`faker_zh.*`/`faker_ja.*`/`faker_en_us.*`), never `faker_cn.*`/`faker_zh_CN.*`/`faker_jp.*`/`faker_us.*`/`faker_kr.*`/`faker_tw.*`/`faker_uk.*`/`faker_br.*`, and never `faker.numerify`.)",
                err.en
            ),
        );
    }
    let en_lower = err.en.to_ascii_lowercase();
    if err.zh.contains("参数")
        || en_lower.contains("argument")
        || en_lower.contains("missing")
    {
        return (
            format!(
                "{}（修复指引：必填参数不可省略，例如 default(val, fallback) 须传 2 参、random_int(1, 100) 与 random_float(0, 1) 须传 min/max 两个参数）",
                err.zh
            ),
            format!(
                "{} (Repair hint: required arguments cannot be omitted, e.g. `default(val, fallback)` needs 2 args and `random_int(1, 100)` / `random_float(0, 1)` need `min, max`.)",
                err.en
            ),
        );
    }
    (err.zh.clone(), err.en.clone())
}

/// Structured compiler error fed back to the LLM for bounded self-repair.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompileIssue {
    pub step_key: Option<String>,
    pub field: String,
    pub message_zh: String,
    pub message_en: String,
}

/// Human-readable metadata projected onto plan steps and step cards.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct CompiledStepMeta {
    pub step_key: String,
    pub title: String,
    pub preview: String,
    pub rationale: String,
}

fn push_issue(
    issues: &mut Vec<CompileIssue>,
    step_key: Option<&str>,
    field: impl Into<String>,
    message_zh: impl Into<String>,
    message_en: impl Into<String>,
) {
    issues.push(CompileIssue {
        step_key: step_key.map(str::to_string),
        field: field.into(),
        message_zh: message_zh.into(),
        message_en: message_en.into(),
    });
}

fn push_bilingual(
    issues: &mut Vec<CompileIssue>,
    step_key: Option<&str>,
    field: impl Into<String>,
    err: &BilingualError,
) {
    let (zh, en) = format_template_repair_hint(err);
    push_issue(issues, step_key, field, zh, en);
}

fn is_ignorable_template_error(err: &BilingualError) -> bool {
    err.code == "template.http_disabled" || err.code == "template.http_failed"
}

fn validate_template_text(
    engine: &mut TemplateEngine,
    key: &str,
    field: &str,
    text: &str,
    response_format: Option<&str>,
    preview_ctx: &Value,
    issues: &mut Vec<CompileIssue>,
) {
    if text.trim().is_empty() {
        return;
    }
    let trimmed = text.trim_start();
    let json_format = response_format.is_some_and(|fmt| fmt.trim().eq_ignore_ascii_case("json"));
    let looks_json = json_format || trimmed.starts_with('{') || trimmed.starts_with('[');
    if looks_json {
        if let Ok(parsed) = serde_json::from_str::<Value>(text) {
            if let Err(err) = engine.render_json(&parsed, preview_ctx) {
                if !is_ignorable_template_error(&err) {
                    push_bilingual(issues, Some(key), field, &err);
                }
            }
            return;
        }
    }
    if let Err(err) = engine.render_text(text, preview_ctx) {
        if !is_ignorable_template_error(&err) {
            push_bilingual(issues, Some(key), field, &err);
        }
    }
}

fn validate_grpc_spec(
    key: &str,
    spec: &Value,
    require_spec: bool,
    issues: &mut Vec<CompileIssue>,
) {
    if spec.is_null() {
        if require_spec {
            push_issue(
                issues,
                Some(key),
                "input.grpc_spec",
                "gRPC 接口必须提供 grpc_spec（service、method_name、call_type）",
                "gRPC APIs require `grpc_spec` with service, method_name, and call_type",
            );
        }
        return;
    }
    let Some(obj) = spec.as_object() else {
        push_issue(
            issues,
            Some(key),
            "input.grpc_spec",
            "grpc_spec 必须为 JSON 对象",
            "`grpc_spec` must be a JSON object",
        );
        return;
    };
    for field in ["service", "method_name"] {
        let ok = obj
            .get(field)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        if !ok {
            push_issue(
                issues,
                Some(key),
                format!("input.grpc_spec.{field}"),
                format!("grpc_spec.{field} 必须为非空字符串"),
                format!("`grpc_spec.{field}` must be a non-empty string"),
            );
        }
    }
    let call_type_ok = obj
        .get("call_type")
        .and_then(Value::as_str)
        .is_some_and(|ct| VALID_GRPC_CALL_TYPES.contains(&ct.trim().to_ascii_lowercase().as_str()));
    if !call_type_ok {
        push_issue(
            issues,
            Some(key),
            "input.grpc_spec.call_type",
            "grpc_spec.call_type 仅支持 unary、server_streaming、client_streaming 或 bidi_streaming",
            "`grpc_spec.call_type` must be unary, server_streaming, client_streaming, or bidi_streaming",
        );
    }
    if let Some(raw) = obj.get("proto_asset_key") {
        if !raw.is_null() && !raw.is_string() {
            push_issue(
                issues,
                Some(key),
                "input.grpc_spec.proto_asset_key",
                "grpc_spec.proto_asset_key 必须为字符串",
                "`grpc_spec.proto_asset_key` must be a string",
            );
        }
    }
    if let Some(raw) = obj.get("use_reflection") {
        if !raw.is_null() && !raw.is_boolean() {
            push_issue(
                issues,
                Some(key),
                "input.grpc_spec.use_reflection",
                "grpc_spec.use_reflection 必须为布尔值",
                "`grpc_spec.use_reflection` must be a boolean",
            );
        }
    }
}

fn validate_pre_steps(
    engine: &mut TemplateEngine,
    key: &str,
    field: &str,
    value: &Value,
    preview_ctx: &Value,
    issues: &mut Vec<CompileIssue>,
) {
    if value.is_null() {
        return;
    }
    let Some(items) = value.as_array() else {
        push_issue(
            issues,
            Some(key),
            format!("input.{field}"),
            format!("{field} 必须为 JSON 数组"),
            format!("`{field}` must be a JSON array"),
        );
        return;
    };
    for (idx, item) in items.iter().enumerate() {
        let item_field = format!("input.{field}[{idx}]");
        let Some(obj) = item.as_object() else {
            push_issue(
                issues,
                Some(key),
                item_field,
                format!("{field}[{idx}] 必须为 JSON 对象"),
                format!("`{field}[{idx}]` must be a JSON object"),
            );
            continue;
        };
        if obj.get("type").and_then(Value::as_str).is_some_and(|t| t.eq_ignore_ascii_case("script"))
            || obj.contains_key("script")
        {
            push_issue(
                issues,
                Some(key),
                item_field,
                "pre_steps 不支持 type=script 伪脚本，请使用 kind=set_var/bank_op/delay 的 ScenarioStepSpec，或在响应正文首键用 \"$set\" 计算局部变量",
                "`pre_steps` does not support `type=script`; use `ScenarioStepSpec` with `kind=set_var|bank_op|delay` or compute local variables with top-level `\"$set\"` in `response_body`",
            );
            continue;
        }
        let spec: ScenarioStepSpec = match serde_json::from_value(item.clone()) {
            Ok(spec) => spec,
            Err(err) => {
                push_issue(
                    issues,
                    Some(key),
                    item_field,
                    format!("{field}[{idx}] 不符合 ScenarioStepSpec（须包含非空 id 与 kind=set_var|bank_op|delay）：{err}"),
                    format!("`{field}[{idx}]` is not a valid `ScenarioStepSpec` (requires `id` and `kind=set_var|bank_op|delay`): {err}"),
                );
                continue;
            }
        };
        if spec.id.trim().is_empty() {
            push_issue(
                issues,
                Some(key),
                format!("{item_field}.id"),
                "pre_steps 步骤 id 不能为空",
                "`pre_steps` step `id` must not be empty",
            );
        }
        match spec.kind {
            ScenarioStepKind::SetVar => {
                let var_name = spec.var_name.as_deref().map(str::trim).unwrap_or("");
                if var_name.is_empty() {
                    push_issue(
                        issues,
                        Some(key),
                        format!("{item_field}.var_name"),
                        "kind=set_var 必须提供非空 var_name",
                        "`set_var` step requires non-empty `var_name`",
                    );
                }
                if let Some(val) = spec.value.as_ref() {
                    let rendered_text = match val {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    validate_template_text(
                        engine,
                        key,
                        &format!("{item_field}.value"),
                        &rendered_text,
                        None,
                        preview_ctx,
                        issues,
                    );
                }
            }
            ScenarioStepKind::BankOp => {
                let op_key = spec.operation_key.as_deref().map(str::trim).unwrap_or("");
                let has_op_id = obj
                    .get("operation_id")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty());
                if op_key.is_empty() && !has_op_id {
                    push_issue(
                        issues,
                        Some(key),
                        format!("{item_field}.operation_key"),
                        "kind=bank_op 必须提供非空 operation_key",
                        "`bank_op` step requires non-empty `operation_key`",
                    );
                }
            }
            ScenarioStepKind::Delay => {}
            ScenarioStepKind::ApiCall => {
                push_issue(
                    issues,
                    Some(key),
                    format!("{item_field}.kind"),
                    "接口 pre_steps 仅支持 set_var、bank_op 或 delay",
                    "API `pre_steps` only supports `set_var`, `bank_op`, or `delay`",
                );
            }
        }
    }
}

fn validate_api_step(
    key: &str,
    input: &Value,
    creating: bool,
    engine: &mut TemplateEngine,
    preview_ctx: &Value,
    issues: &mut Vec<CompileIssue>,
) {
    let Some(obj) = input.as_object() else {
        return;
    };
    let protocol = match obj.get("protocol") {
        None | Some(Value::Null) => "http".to_string(),
        Some(Value::String(raw)) => {
            let norm = raw.trim().to_ascii_lowercase();
            if !VALID_PROTOCOLS.contains(&norm.as_str()) {
                push_issue(
                    issues,
                    Some(key),
                    "input.protocol",
                    "不支持的协议类型（仅支持 http、graphql、sse、websocket、grpc）",
                    "Unsupported protocol (must be one of http, graphql, sse, websocket, grpc)",
                );
            }
            norm
        }
        Some(_) => {
            push_issue(
                issues,
                Some(key),
                "input.protocol",
                "protocol 必须为字符串",
                "`protocol` must be a string",
            );
            "http".to_string()
        }
    };
    let match_type = match obj.get("match_type") {
        None | Some(Value::Null) => "exact".to_string(),
        Some(Value::String(raw)) => {
            let norm = raw.trim().to_ascii_lowercase();
            if !VALID_MATCH_TYPES.contains(&norm.as_str()) {
                push_issue(
                    issues,
                    Some(key),
                    "input.match_type",
                    "不支持的路径匹配模式（仅支持 exact、template、contains、regex）",
                    "Unsupported match_type (must be one of exact, template, contains, regex)",
                );
            }
            norm
        }
        Some(_) => {
            push_issue(
                issues,
                Some(key),
                "input.match_type",
                "match_type 必须为字符串",
                "`match_type` must be a string",
            );
            "exact".to_string()
        }
    };
    match obj.get("path") {
        Some(Value::String(raw)) => {
            if let Err(err) = validate_api_path(raw, &protocol, &match_type) {
                push_issue(
                    issues,
                    Some(key),
                    "input.path",
                    err.message_zh,
                    err.message_en,
                );
            }
        }
        Some(Value::Null) => {
            if creating {
                push_issue(
                    issues,
                    Some(key),
                    "input.path",
                    "接口路径 path 不能为空",
                    "API `path` must not be empty",
                );
            }
        }
        Some(_) => {
            push_issue(
                issues,
                Some(key),
                "input.path",
                "接口路径 path 必须为字符串",
                "API `path` must be a string",
            );
        }
        None => {}
    }
    if let Some(method) = obj.get("method") {
        let ok = method.as_str().is_some_and(|s| {
            let t = s.trim();
            !t.is_empty()
                && t.len() <= 16
                && !t.chars().any(|c| c.is_whitespace() || c.is_control())
        });
        if !ok {
            push_issue(
                issues,
                Some(key),
                "input.method",
                "接口方法 method 必须为合法非空字符串",
                "API `method` must be a valid non-empty string",
            );
        }
    }
    if let Some(name) = obj.get("name") {
        let ok = name
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && s.trim().chars().count() <= 120);
        if !ok && !name.is_null() {
            push_issue(
                issues,
                Some(key),
                "input.name",
                "接口名称必须为非空字符串且长度不超过 120 字符",
                "API `name` must be a non-empty string of at most 120 characters",
            );
        }
    }
    if let Some(priority) = obj.get("priority") {
        if !priority.is_null() && priority.as_i64().is_none() {
            push_issue(
                issues,
                Some(key),
                "input.priority",
                "priority 必须为整数",
                "`priority` must be an integer",
            );
        }
    }
    if let Some(sort_order) = obj.get("sort_order") {
        if !sort_order.is_null() && sort_order.as_i64().is_none() {
            push_issue(
                issues,
                Some(key),
                "input.sort_order",
                "sort_order 必须为整数",
                "`sort_order` must be an integer",
            );
        }
    }
    if let Some(dir_id) = obj.get("directory_id") {
        if !dir_id.is_null() {
            let ok = dir_id
                .as_str()
                .is_some_and(|s| s.trim().is_empty() || s.starts_with("$ref:") || Uuid::parse_str(s.trim()).is_ok());
            if !ok {
                push_issue(
                    issues,
                    Some(key),
                    "input.directory_id",
                    "directory_id 必须为有效 UUID 或步骤引用",
                    "`directory_id` must be a valid UUID or step reference",
                );
            }
        }
    }
    if let Some(value) = obj.get("pre_steps") {
        validate_pre_steps(engine, key, "pre_steps", value, preview_ctx, issues);
    }
    for field in ["post_steps", "assertions"] {
        if let Some(value) = obj.get(field) {
            if !value.is_null() && !value.is_array() {
                push_issue(
                    issues,
                    Some(key),
                    format!("input.{field}"),
                    format!("{field} 必须为 JSON 数组"),
                    format!("`{field}` must be a JSON array"),
                );
            }
        }
    }
    let protocol_is_grpc = protocol == "grpc";
    let grpc_required = creating && protocol_is_grpc;
    if let Some(spec) = obj.get("grpc_spec") {
        validate_grpc_spec(key, spec, grpc_required, issues);
    } else if grpc_required {
        push_issue(
            issues,
            Some(key),
            "input.grpc_spec",
            "gRPC 接口必须提供 grpc_spec（service、method_name、call_type）",
            "gRPC APIs require `grpc_spec` with service, method_name, and call_type",
        );
    }
    // Keep normalized path referenced for consistency with workflow execution behavior.
    if let Some(Value::String(raw)) = obj.get("path") {
        let _normalized = normalize_api_path(raw, &protocol, &match_type);
    }
    if let Some(raw_hash) = obj.get("canonical_hash") {
        let ok = raw_hash.is_null() || raw_hash.as_str().is_some_and(|s| s.chars().count() <= 64);
        if !ok {
            push_issue(
                issues,
                Some(key),
                "input.canonical_hash",
                "canonical_hash 必须为长度不超过 64 的字符串",
                "`canonical_hash` must be a string of at most 64 characters",
            );
        }
    }
}

fn validate_match_operator_value(
    key: &str,
    field: &str,
    operator: MatchOperator,
    expected: Option<&Value>,
    issues: &mut Vec<CompileIssue>,
) {
    if matches!(operator, MatchOperator::Matches) {
        let Some(Value::String(pattern)) = expected else {
            push_issue(
                issues,
                Some(key),
                field.to_string(),
                "matches 运算符需要字符串类型的正则表达式",
                "`matches` operator requires a string regex pattern",
            );
            return;
        };
        if let Err(err) = compile_linear_regex(pattern) {
            push_bilingual(issues, Some(key), field.to_string(), &err);
        }
    }
}

fn validate_match_map(
    key: &str,
    field: &str,
    value: &Value,
    issues: &mut Vec<CompileIssue>,
) {
    let Some(obj) = value.as_object() else {
        push_issue(
            issues,
            Some(key),
            field.to_string(),
            format!("{field} 必须为 JSON 对象"),
            format!("`{field}` must be a JSON object"),
        );
        return;
    };
    for (entry_key, spec) in obj {
        let entry_field = format!("{field}.{entry_key}");
        if field.ends_with("match_body") {
            let jsonpath_expr = entry_key
                .strip_prefix("jsonpath:")
                .or_else(|| entry_key.starts_with('$').then_some(entry_key.as_str()));
            if let Some(expr) = jsonpath_expr {
                if let Err(err) = eval_jsonpath(&Value::Null, expr) {
                    push_bilingual(issues, Some(key), entry_field.clone(), &err);
                }
            }
        }
        let Some(spec_obj) = spec.as_object() else {
            continue;
        };
        if let Some(op_val) = spec_obj.get("operator") {
            match serde_json::from_value::<MatchOperator>(op_val.clone()) {
                Ok(operator) => {
                    let expected = spec_obj.get("expected").or_else(|| spec_obj.get("value"));
                    validate_match_operator_value(key, &entry_field, operator, expected, issues);
                }
                Err(_) => push_issue(
                    issues,
                    Some(key),
                    entry_field,
                    "匹配条件 operator 非法（仅支持 equalTo、notEqual、contains、notContains、matches、exists、absent）",
                    "Invalid match operator (must be equalTo, notEqual, contains, notContains, matches, exists, or absent)",
                ),
            }
            continue;
        }
        if spec_obj.len() == 1 {
            if let Some((op_key, expected)) = spec_obj.iter().next() {
                if let Ok(operator) =
                    serde_json::from_value::<MatchOperator>(Value::String(op_key.clone()))
                {
                    validate_match_operator_value(
                        key,
                        &entry_field,
                        operator,
                        Some(expected),
                        issues,
                    );
                }
            }
        }
    }
}

fn validate_ws_frame(
    engine: &mut TemplateEngine,
    key: &str,
    field: &str,
    frame: &Value,
    preview_ctx: &Value,
    issues: &mut Vec<CompileIssue>,
) {
    let Some(obj) = frame.as_object() else {
        push_issue(
            issues,
            Some(key),
            field.to_string(),
            "WS 帧必须为 JSON 对象",
            "WebSocket frame must be a JSON object",
        );
        return;
    };
    let frame_type = match obj.get("frame_type") {
        None | Some(Value::Null) => "text".to_string(),
        Some(Value::String(raw)) => {
            let norm = raw.trim().to_ascii_lowercase();
            if !matches!(norm.as_str(), "text" | "binary") {
                push_issue(
                    issues,
                    Some(key),
                    format!("{field}.frame_type"),
                    "WS 帧类型仅支持 text 或 binary",
                    "WebSocket frame_type must be `text` or `binary`",
                );
            }
            norm
        }
        Some(_) => {
            push_issue(
                issues,
                Some(key),
                format!("{field}.frame_type"),
                "WS 帧类型必须为字符串",
                "WebSocket `frame_type` must be a string",
            );
            "text".to_string()
        }
    };
    let Some(payload) = obj.get("payload") else {
        push_issue(
            issues,
            Some(key),
            format!("{field}.payload"),
            "WS 帧缺少 payload",
            "WebSocket frame is missing `payload`",
        );
        return;
    };
    let Some(payload_str) = payload.as_str() else {
        push_issue(
            issues,
            Some(key),
            format!("{field}.payload"),
            "WS 帧 payload 必须为字符串",
            "WebSocket frame `payload` must be a string",
        );
        return;
    };
    if frame_type == "binary" {
        if let Some(b64) = payload_str.trim().strip_prefix("base64:") {
            let trimmed_b64 = b64.trim();
            if !trimmed_b64.contains("${")
                && base64::engine::general_purpose::STANDARD
                    .decode(trimmed_b64)
                    .is_err()
            {
                push_issue(
                    issues,
                    Some(key),
                    format!("{field}.payload"),
                    "二进制 WS 帧的 base64: 载荷不是合法 Base64",
                    "Binary WebSocket frame payload after `base64:` is not valid Base64",
                );
            }
        }
    }
    validate_template_text(
        engine,
        key,
        &format!("{field}.payload"),
        payload_str,
        None,
        preview_ctx,
        issues,
    );
}

fn validate_ws_rules(
    engine: &mut TemplateEngine,
    key: &str,
    field: &str,
    rules: &Value,
    preview_ctx: &Value,
    ws_msg_ctx: &Value,
    issues: &mut Vec<CompileIssue>,
) {
    if rules.is_null() {
        return;
    }
    let Some(obj) = rules.as_object() else {
        push_issue(
            issues,
            Some(key),
            field.to_string(),
            "ws_rules 必须为 JSON 对象或 null",
            "`ws_rules` must be a JSON object or null",
        );
        return;
    };
    if let Some(on_connect) = obj.get("on_connect") {
        if !on_connect.is_null() {
            if let Some(items) = on_connect.as_array() {
                for (idx, frame) in items.iter().enumerate() {
                    validate_ws_frame(
                        engine,
                        key,
                        &format!("{field}.on_connect[{idx}]"),
                        frame,
                        preview_ctx,
                        issues,
                    );
                }
            } else {
                push_issue(
                    issues,
                    Some(key),
                    format!("{field}.on_connect"),
                    "ws_rules.on_connect 必须为数组",
                    "`ws_rules.on_connect` must be an array",
                );
            }
        }
    }
    if let Some(on_message) = obj.get("on_message") {
        if !on_message.is_null() {
            if let Some(items) = on_message.as_array() {
                for (idx, rule) in items.iter().enumerate() {
                    let base = format!("{field}.on_message[{idx}]");
                    let Some(rule_obj) = rule.as_object() else {
                        push_issue(
                            issues,
                            Some(key),
                            base,
                            "WS 消息规则必须为 JSON 对象",
                            "WebSocket message rule must be a JSON object",
                        );
                        continue;
                    };
                    if let Some(op_val) = rule_obj.get("match_operator") {
                        if serde_json::from_value::<MatchOperator>(op_val.clone()).is_err() {
                            push_issue(
                                issues,
                                Some(key),
                                format!("{base}.match_operator"),
                                "WS 消息匹配运算符非法",
                                "Invalid WebSocket message match_operator",
                            );
                        }
                    }
                    if let Some(mv) = rule_obj.get("match_value") {
                        if !mv.is_string() {
                            push_issue(
                                issues,
                                Some(key),
                                format!("{base}.match_value"),
                                "match_value 必须为字符串",
                                "`match_value` must be a string",
                            );
                        }
                    }
                    if let Some(delay) = rule_obj.get("reply_delay_ms") {
                        let ok = delay
                            .as_i64()
                            .is_some_and(|v| (0..=MAX_DELAY_MS).contains(&v));
                        if !ok {
                            push_issue(
                                issues,
                                Some(key),
                                format!("{base}.reply_delay_ms"),
                                "reply_delay_ms 必须在 0 到 30000 毫秒之间",
                                "`reply_delay_ms` must be between 0 and 30000 ms",
                            );
                        }
                    }
                    if let Some(replies) = rule_obj.get("replies") {
                        if let Some(reply_items) = replies.as_array() {
                            for (ridx, reply) in reply_items.iter().enumerate() {
                                validate_ws_frame(
                                    engine,
                                    key,
                                    &format!("{base}.replies[{ridx}]"),
                                    reply,
                                    ws_msg_ctx,
                                    issues,
                                );
                            }
                        } else if !replies.is_null() {
                            push_issue(
                                issues,
                                Some(key),
                                format!("{base}.replies"),
                                "replies 必须为数组",
                                "`replies` must be an array",
                            );
                        }
                    }
                }
            } else {
                push_issue(
                    issues,
                    Some(key),
                    format!("{field}.on_message"),
                    "ws_rules.on_message 必须为数组",
                    "`ws_rules.on_message` must be an array",
                );
            }
        }
    }
    if let Some(interval) = obj.get("interval_push") {
        if !interval.is_null() {
            let Some(interval_obj) = interval.as_object() else {
                push_issue(
                    issues,
                    Some(key),
                    format!("{field}.interval_push"),
                    "ws_rules.interval_push 必须为 JSON 对象或 null",
                    "`ws_rules.interval_push` must be a JSON object or null",
                );
                return;
            };
            let is_enabled = interval_obj
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            if let Some(enabled) = interval_obj.get("enabled") {
                if !enabled.is_null() && !enabled.is_boolean() {
                    push_issue(
                        issues,
                        Some(key),
                        format!("{field}.interval_push.enabled"),
                        "interval_push.enabled 必须为布尔值",
                        "`interval_push.enabled` must be a boolean",
                    );
                }
            }
            if is_enabled {
                if let Some(ms) = interval_obj.get("interval_ms") {
                    let ok = ms
                        .as_i64()
                        .is_some_and(|v| (MIN_INTERVAL_MS..=MAX_DELAY_MS).contains(&v));
                    if !ok {
                        push_issue(
                            issues,
                            Some(key),
                            format!("{field}.interval_push.interval_ms"),
                            "interval_ms 必须在 10 到 30000 毫秒之间",
                            "`interval_ms` must be between 10 and 30000 ms",
                        );
                    }
                }
                let frame = Value::Object({
                    let mut map = Map::new();
                    if let Some(ft) = interval_obj.get("frame_type") {
                        map.insert("frame_type".to_string(), ft.clone());
                    } else {
                        map.insert("frame_type".to_string(), Value::String("text".to_string()));
                    }
                    if let Some(payload) = interval_obj.get("payload") {
                        map.insert("payload".to_string(), payload.clone());
                    }
                    map
                });
                validate_ws_frame(
                    engine,
                    key,
                    &format!("{field}.interval_push"),
                    &frame,
                    preview_ctx,
                    issues,
                );
            }
        }
    }
}

fn validate_sse_events(
    engine: &mut TemplateEngine,
    key: &str,
    field: &str,
    events: &Value,
    preview_ctx: &Value,
    issues: &mut Vec<CompileIssue>,
) {
    if events.is_null() {
        return;
    }
    let Some(items) = events.as_array() else {
        push_issue(
            issues,
            Some(key),
            field.to_string(),
            "sse_events 必须为 JSON 数组或 null",
            "`sse_events` must be a JSON array or null",
        );
        return;
    };
    for (idx, event) in items.iter().enumerate() {
        let base = format!("{field}[{idx}]");
        let Some(obj) = event.as_object() else {
            push_issue(
                issues,
                Some(key),
                base,
                "SSE 事件帧必须为 JSON 对象",
                "SSE event frame must be a JSON object",
            );
            continue;
        };
        if let Some(delay) = obj.get("delay_ms") {
            let ok = delay
                .as_i64()
                .is_some_and(|v| (0..=MAX_DELAY_MS).contains(&v));
            if !ok {
                push_issue(
                    issues,
                    Some(key),
                    format!("{base}.delay_ms"),
                    "SSE 帧延迟 delay_ms 必须在 0 到 30000 毫秒之间",
                    "SSE frame `delay_ms` must be between 0 and 30000 ms",
                );
            }
        }
        if let Some(event_name) = obj.get("event") {
            if !event_name.is_null() && !event_name.is_string() {
                push_issue(
                    issues,
                    Some(key),
                    format!("{base}.event"),
                    "SSE 帧 event 必须为字符串",
                    "SSE frame `event` must be a string",
                );
            }
        }
        if let Some(id) = obj.get("id") {
            if !id.is_null() && !id.is_string() {
                push_issue(
                    issues,
                    Some(key),
                    format!("{base}.id"),
                    "SSE 帧 id 必须为字符串",
                    "SSE frame `id` must be a string",
                );
            }
        }
        match obj.get("data") {
            Some(Value::String(data)) => {
                validate_template_text(
                    engine,
                    key,
                    &format!("{base}.data"),
                    data,
                    None,
                    preview_ctx,
                    issues,
                );
            }
            Some(_) => push_issue(
                issues,
                Some(key),
                format!("{base}.data"),
                "SSE 帧 data 必须为字符串",
                "SSE frame `data` must be a string",
            ),
            None => push_issue(
                issues,
                Some(key),
                format!("{base}.data"),
                "SSE 帧缺少 data",
                "SSE frame is missing `data`",
            ),
        }
    }
}

fn validate_example_step(
    key: &str,
    input: &Value,
    creating: bool,
    engine: &mut TemplateEngine,
    preview_ctx: &Value,
    ws_msg_ctx: &Value,
    issues: &mut Vec<CompileIssue>,
) {
    let Some(obj) = input.as_object() else {
        return;
    };
    let required_id = if creating { "api_id" } else { "example_id" };
    let id_ok = obj
        .get(required_id)
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|s| s.starts_with("$ref:") || Uuid::parse_str(s).is_ok());
    if !id_ok {
        push_issue(
            issues,
            Some(key),
            format!("input.{required_id}"),
            format!("{required_id} 必须为有效 UUID 或步骤引用"),
            format!("`{required_id}` must be a valid UUID or step reference"),
        );
    }
    if let Some(name) = obj.get("name") {
        let ok = name
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && s.trim().chars().count() <= 120);
        if !ok {
            push_issue(
                issues,
                Some(key),
                "input.name",
                "示例名称不能为空且长度不能超过 120 字符",
                "Example `name` must be non-empty and at most 120 characters",
            );
        }
    }
    if let Some(status) = obj.get("status_code") {
        let ok = status
            .as_i64()
            .is_some_and(|code| (100..=599).contains(&code));
        if !ok {
            push_issue(
                issues,
                Some(key),
                "input.status_code",
                "HTTP 状态码 status_code 必须在 100 到 599 之间",
                "`status_code` must be between 100 and 599",
            );
        }
    }
    if let Some(mode) = obj.get("match_mode") {
        let ok = mode
            .as_str()
            .is_some_and(|m| matches!(m.trim().to_ascii_lowercase().as_str(), "all" | "any"));
        if !ok {
            push_issue(
                issues,
                Some(key),
                "input.match_mode",
                "match_mode 仅支持 all 或 any",
                "`match_mode` must be `all` or `any`",
            );
        }
    }
    for field in ["match_headers", "match_query", "match_body", "match_path_params"] {
        if let Some(value) = obj.get(field) {
            if !value.is_null() {
                validate_match_map(key, &format!("input.{field}"), value, issues);
            }
        }
    }
    if let Some(headers) = obj.get("response_headers") {
        if !headers.is_null() && !headers.is_object() {
            push_issue(
                issues,
                Some(key),
                "input.response_headers",
                "response_headers 必须为 JSON 对象",
                "`response_headers` must be a JSON object",
            );
        }
    }
    if let Some(pre_steps) = obj.get("pre_steps") {
        validate_pre_steps(engine, key, "pre_steps", pre_steps, preview_ctx, issues);
    }
    if let Some(asset_refs) = obj.get("asset_refs") {
        if !asset_refs.is_null() && !asset_refs.is_array() {
            push_issue(
                issues,
                Some(key),
                "input.asset_refs",
                "asset_refs 必须为 JSON 数组",
                "`asset_refs` must be a JSON array",
            );
        }
    }
    if let Some(fmt) = obj.get("response_format") {
        if !fmt.is_null() {
            let ok = fmt.as_str().is_some_and(|s| {
                let t = s.trim();
                !t.is_empty() && t.chars().count() <= 16
            });
            if !ok {
                push_issue(
                    issues,
                    Some(key),
                    "input.response_format",
                    "response_format 必须为非空字符串且长度不超过 16 字符",
                    "`response_format` must be non-empty and at most 16 characters",
                );
            }
        }
    }
    if let Some(strategy) = obj.get("delay_strategy") {
        if !strategy.is_null() {
            let ok = strategy.as_str().is_some_and(|s| {
                let t = s.trim();
                !t.is_empty() && t.chars().count() <= 20
            });
            if !ok {
                push_issue(
                    issues,
                    Some(key),
                    "input.delay_strategy",
                    "delay_strategy 必须为非空字符串且长度不超过 20 字符",
                    "`delay_strategy` must be non-empty and at most 20 characters",
                );
            }
        }
    }
    for field in ["response_delay", "delay_min", "delay_max"] {
        if let Some(value) = obj.get(field) {
            if value.is_null() {
                continue;
            }
            let ok = value
                .as_i64()
                .is_some_and(|v| (0..=MAX_DELAY_MS).contains(&v));
            if !ok {
                push_issue(
                    issues,
                    Some(key),
                    format!("input.{field}"),
                    format!("{field} 必须在 0 到 30000 毫秒之间"),
                    format!("`{field}` must be between 0 and 30000 ms"),
                );
            }
        }
    }
    if let (Some(min), Some(max)) = (
        obj.get("delay_min").and_then(Value::as_i64),
        obj.get("delay_max").and_then(Value::as_i64),
    ) {
        if min >= 0 && max >= 0 && min > max {
            push_issue(
                issues,
                Some(key),
                "input.delay_min",
                "delay_min 不能大于 delay_max",
                "`delay_min` must be less than or equal to `delay_max`",
            );
        }
    }
    for field in ["is_default", "is_recorded"] {
        if let Some(value) = obj.get(field) {
            if !value.is_null() && !value.is_boolean() {
                push_issue(
                    issues,
                    Some(key),
                    format!("input.{field}"),
                    format!("{field} 必须为布尔值"),
                    format!("`{field}` must be a boolean"),
                );
            }
        }
    }
    let response_format = obj
        .get("response_format")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(body) = obj.get("response_body") {
        match body {
            Value::String(text) => {
                validate_template_text(
                    engine,
                    key,
                    "input.response_body",
                    text,
                    response_format.or(Some("json")),
                    preview_ctx,
                    issues,
                );
            }
            Value::Null => {}
            other => {
                validate_template_text(
                    engine,
                    key,
                    "input.response_body",
                    &other.to_string(),
                    response_format.or(Some("json")),
                    preview_ctx,
                    issues,
                );
            }
        }
    }
    if let Some(sse_events) = obj.get("sse_events") {
        validate_sse_events(engine, key, "input.sse_events", sse_events, preview_ctx, issues);
    }
    if let Some(ws_rules) = obj.get("ws_rules") {
        validate_ws_rules(
            engine,
            key,
            "input.ws_rules",
            ws_rules,
            preview_ctx,
            ws_msg_ctx,
            issues,
        );
    }
}

fn is_ref_or_uuid(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.starts_with("$ref:") || Uuid::parse_str(trimmed).is_ok()
}

fn validate_bank_operation_step(
    key: &str,
    input: &Value,
    creating: bool,
    issues: &mut Vec<CompileIssue>,
) {
    let Some(obj) = input.as_object() else {
        return;
    };
    match (obj.get("sql_text"), creating) {
        (None, true) => push_issue(
            issues,
            Some(key),
            "input.sql_text",
            "数据银行操作必须提供 sql_text",
            "Data bank operation requires `sql_text`",
        ),
        (None, false) => {}
        (Some(Value::String(raw)), _) if !raw.trim().is_empty() => {
            if let Err(err) = validate_sql_access(raw, false) {
                push_bilingual(issues, Some(key), "input.sql_text", &err);
            }
        }
        (Some(Value::String(_)), _) | (Some(Value::Null), _) => push_issue(
            issues,
            Some(key),
            "input.sql_text",
            "sql_text 不能为空",
            "`sql_text` must not be empty",
        ),
        (Some(_), _) => push_issue(
            issues,
            Some(key),
            "input.sql_text",
            "sql_text 必须为字符串",
            "`sql_text` must be a string",
        ),
    }
    if let Some(name) = obj.get("name") {
        if !name.is_null() {
            let ok = name
                .as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.trim().chars().count() <= 120);
            if !ok {
                push_issue(
                    issues,
                    Some(key),
                    "input.name",
                    "操作名称必须为非空字符串且长度不超过 120 字符",
                    "Bank operation `name` must be a non-empty string of at most 120 characters",
                );
            }
        }
    }
    if let Some(timeout) = obj.get("timeout_ms") {
        if !timeout.is_null() {
            let ok = timeout
                .as_i64()
                .is_some_and(|v| (1..=120_000).contains(&v));
            if !ok {
                push_issue(
                    issues,
                    Some(key),
                    "input.timeout_ms",
                    "timeout_ms 必须在 1 到 120000 毫秒之间",
                    "`timeout_ms` must be between 1 and 120000 ms",
                );
            }
        }
    }
    if let Some(max_rows) = obj.get("max_rows") {
        if !max_rows.is_null() {
            let ok = max_rows.as_i64().is_some_and(|v| v > 0);
            if !ok {
                push_issue(
                    issues,
                    Some(key),
                    "input.max_rows",
                    "max_rows 必须大于 0",
                    "`max_rows` must be greater than 0",
                );
            }
        }
    }
    if let Some(desc) = obj.get("description") {
        if !desc.is_null() {
            let ok = desc
                .as_str()
                .is_some_and(|s| s.chars().count() <= 500);
            if !ok {
                push_issue(
                    issues,
                    Some(key),
                    "input.description",
                    "description 必须为长度不超过 500 的字符串",
                    "`description` must be a string of at most 500 characters",
                );
            }
        }
    }
    if let Some(rules) = obj.get("capture_rules") {
        if !rules.is_null() {
            if let Err(err) = crate::bank::parse_capture_rules(rules) {
                push_issue(
                    issues,
                    Some(key),
                    "input.capture_rules",
                    err.message_zh,
                    err.message_en,
                );
            }
        }
    }
    if let Some(ds) = obj.get("datasource_id") {
        if !ds.is_null() {
            let ok = ds
                .as_str()
                .is_some_and(|s| s.trim().is_empty() || is_ref_or_uuid(s));
            if !ok {
                push_issue(
                    issues,
                    Some(key),
                    "input.datasource_id",
                    "datasource_id 必须为有效 UUID",
                    "`datasource_id` must be a valid UUID",
                );
            }
        }
    }
    if let Some(prefill_mode) = obj.get("prefill_mode") {
        if !prefill_mode.is_null() && prefill_mode.as_bool().is_none() {
            push_issue(
                issues,
                Some(key),
                "input.prefill_mode",
                "prefill_mode 必须为布尔值",
                "`prefill_mode` must be a boolean",
            );
        }
    }
}

fn validate_update_bank_operation_step(
    key: &str,
    input: &Value,
    issues: &mut Vec<CompileIssue>,
) {
    let Some(obj) = input.as_object() else {
        return;
    };
    match obj.get("operation_id") {
        Some(Value::String(raw)) if is_ref_or_uuid(raw) => {}
        Some(Value::String(_)) => push_issue(
            issues,
            Some(key),
            "input.operation_id",
            "operation_id 必须为有效 UUID",
            "`operation_id` must be a valid UUID",
        ),
        _ => push_issue(
            issues,
            Some(key),
            "input.operation_id",
            "更新数据银行操作必须提供 operation_id",
            "Updating a bank operation requires `operation_id`",
        ),
    }
    validate_bank_operation_step(key, input, false, issues);
}

fn validate_project_variable_upsert_step(
    key: &str,
    input: &Value,
    issues: &mut Vec<CompileIssue>,
) {
    let Some(obj) = input.as_object() else {
        return;
    };
    if let Some(scope_val) = obj.get("scope") {
        if let Some(raw) = scope_val.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            if !raw.eq_ignore_ascii_case("global") {
                push_issue(
                    issues,
                    Some(key),
                    "input.scope",
                    "旧版 scope 已废弃，请改用变量集 set_slug",
                    "Legacy `scope` is no longer supported; use `set_slug`",
                );
            }
        }
    }
    if obj
        .get("api_id")
        .is_some_and(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty()))
    {
        push_issue(
            issues,
            Some(key),
            "input.api_id",
            "项目变量不再支持绑定 api_id，请改用变量集 set_slug",
            "Project variables no longer support `api_id`; use `set_slug`",
        );
    }
    if let Some(set_slug_val) = obj.get("set_slug") {
        match set_slug_val {
            Value::Null => {}
            Value::String(raw) => {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    if let Err(err) = simmock_protocol::validate_bank_set_slug(trimmed) {
                        push_issue(issues, Some(key), "input.set_slug", err.zh, err.en);
                    }
                }
            }
            _ => push_issue(
                issues,
                Some(key),
                "input.set_slug",
                "set_slug 必须为字符串",
                "`set_slug` must be a string",
            ),
        }
    }
    match obj.get("name") {
        Some(Value::String(raw)) if !raw.trim().is_empty() && raw.trim().chars().count() <= 120 => {}
        _ => push_issue(
            issues,
            Some(key),
            "input.name",
            "变量名称 name 必须为非空字符串且长度不超过 120 字符",
            "Bank variable `name` must be a non-empty string of at most 120 characters",
        ),
    }
    match obj.get("value") {
        None | Some(Value::Null) | Some(Value::String(_)) => {}
        Some(_) => push_issue(
            issues,
            Some(key),
            "input.value",
            "变量值 value 必须为字符串或 null",
            "Bank variable `value` must be a string or null",
        ),
    }
    if let Some(desc) = obj.get("description") {
        if !desc.is_null() {
            let ok = desc.as_str().is_some_and(|s| s.chars().count() <= 500);
            if !ok {
                push_issue(
                    issues,
                    Some(key),
                    "input.description",
                    "变量描述 description 必须为长度不超过 500 的字符串",
                    "`description` must be a string of at most 500 characters",
                );
            }
        }
    }
    if obj.get("is_secret").and_then(Value::as_bool) == Some(true)
        || obj
            .get("secrets_ciphertext")
            .is_some_and(|value| !value.is_null())
    {
        push_issue(
            issues,
            Some(key),
            "input.is_secret",
            "AI 步骤不允许设置 Secret 变量或写入密文字段",
            "AI steps must not set `is_secret=true` or write secret ciphertext",
        );
    }
}

fn validate_delete_project_variable_step(
    key: &str,
    input: &Value,
    issues: &mut Vec<CompileIssue>,
) {
    let Some(obj) = input.as_object() else {
        return;
    };
    match obj.get("variable_id") {
        Some(Value::String(raw)) if is_ref_or_uuid(raw) => {}
        Some(Value::String(_)) => push_issue(
            issues,
            Some(key),
            "input.variable_id",
            "variable_id 必须为有效 UUID",
            "`variable_id` must be a valid UUID",
        ),
        _ => push_issue(
            issues,
            Some(key),
            "input.variable_id",
            "删除变量必须提供 variable_id",
            "Deleting a bank variable requires `variable_id`",
        ),
    }
}

fn validate_register_asset_url_step(key: &str, input: &Value, issues: &mut Vec<CompileIssue>) {
    let Some(obj) = input.as_object() else {
        return;
    };
    if obj.get("content_text").is_some_and(|value| !value.is_null())
        || obj.get("content_b64").is_some_and(|value| !value.is_null())
    {
        push_issue(
            issues,
            Some(key),
            "input.content_text",
            "url 类型资源不允许提交 content_text 或 content_b64",
            "URL assets must not specify `content_text` or `content_b64`",
        );
    }
    match obj.get("url") {
        Some(Value::String(raw)) if !raw.trim().is_empty() => {
            let trimmed = raw.trim();
            if trimmed.chars().count() > 2048 {
                push_issue(
                    issues,
                    Some(key),
                    "input.url",
                    "资源 url 长度不能超过 2048 字符",
                    "Asset `url` must be at most 2048 characters",
                );
            } else {
                match url::Url::parse(trimmed) {
                    Ok(parsed)
                        if matches!(parsed.scheme(), "http" | "https")
                            && parsed.has_host() => {}
                    _ => push_issue(
                        issues,
                        Some(key),
                        "input.url",
                        "资源 url 仅支持包含主机名的 http 或 https 协议",
                        "Asset `url` must use http or https scheme with a valid host",
                    ),
                }
            }
        }
        _ => push_issue(
            issues,
            Some(key),
            "input.url",
            "url 类型资源必须提供非空 url",
            "URL assets require a non-empty `url`",
        ),
    }
    if let Some(asset_key) = obj.get("asset_key") {
        if !asset_key.is_null() {
            let ok = asset_key.as_str().is_some_and(|s| {
                let trimmed = s.trim();
                !trimmed.is_empty()
                    && trimmed.chars().count() <= 128
                    && !trimmed
                        .chars()
                        .any(|ch| ch.is_control() || ch.is_whitespace())
            });
            if !ok {
                push_issue(
                    issues,
                    Some(key),
                    "input.asset_key",
                    "asset_key 必须为非空且不含空白的字符串（不超过 128 字符）",
                    "`asset_key` must be non-empty without whitespace and at most 128 characters",
                );
            }
        }
    }
    if let Some(name) = obj.get("name") {
        if !name.is_null() {
            let ok = name
                .as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.trim().chars().count() <= 120);
            if !ok {
                push_issue(
                    issues,
                    Some(key),
                    "input.name",
                    "资源名称 name 必须为非空字符串且长度不超过 120 字符",
                    "Asset `name` must be a non-empty string of at most 120 characters",
                );
            }
        }
    }
    if let Some(delivery) = obj.get("delivery") {
        if !delivery.is_null() {
            let ok = delivery
                .as_str()
                .is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "inline" | "attachment"));
            if !ok {
                push_issue(
                    issues,
                    Some(key),
                    "input.delivery",
                    "delivery 仅支持 inline 或 attachment",
                    "`delivery` must be `inline` or `attachment`",
                );
            }
        }
    }
    if let Some(metadata) = obj.get("metadata_json") {
        if !metadata.is_null() && !metadata.is_object() {
            push_issue(
                issues,
                Some(key),
                "input.metadata_json",
                "metadata_json 必须为 JSON 对象",
                "`metadata_json` must be a JSON object",
            );
        }
    }
}

fn validate_delete_bank_operation_step(
    key: &str,
    input: &Value,
    issues: &mut Vec<CompileIssue>,
) {
    let Some(obj) = input.as_object() else {
        return;
    };
    match obj.get("operation_id") {
        Some(Value::String(raw)) if is_ref_or_uuid(raw) => {}
        Some(Value::String(_)) => push_issue(
            issues,
            Some(key),
            "input.operation_id",
            "operation_id 必须为有效 UUID",
            "`operation_id` must be a valid UUID",
        ),
        _ => push_issue(
            issues,
            Some(key),
            "input.operation_id",
            "删除数据银行操作必须提供 operation_id",
            "Deleting a bank operation requires `operation_id`",
        ),
    }
}

fn validate_try_send_step(key: &str, input: &Value, issues: &mut Vec<CompileIssue>) {
    let Some(obj) = input.as_object() else {
        return;
    };
    match obj.get("api_id") {
        Some(Value::String(raw)) if is_ref_or_uuid(raw) => {}
        Some(Value::String(_)) => push_issue(
            issues,
            Some(key),
            "input.api_id",
            "api_id 必须为有效 UUID",
            "`api_id` must be a valid UUID",
        ),
        _ => push_issue(
            issues,
            Some(key),
            "input.api_id",
            "try_send 步骤必须提供 api_id",
            "try_send step requires `api_id`",
        ),
    }
    if let Some(protocol) = obj.get("protocol") {
        if !protocol.is_null() {
            let ok = protocol.as_str().is_some_and(|raw| {
                matches!(
                    raw.trim().to_ascii_lowercase().as_str(),
                    "http" | "graphql" | "sse" | "websocket" | "grpc"
                )
            });
            if !ok {
                push_issue(
                    issues,
                    Some(key),
                    "input.protocol",
                    "不支持的协议类型（仅支持 http、graphql、sse、websocket、grpc）",
                    "Unsupported protocol (must be one of http, graphql, sse, websocket, grpc)",
                );
            }
        }
    }
    for field in ["headers", "query"] {
        if let Some(value) = obj.get(field) {
            if !value.is_null() && !value.is_object() {
                push_issue(
                    issues,
                    Some(key),
                    format!("input.{field}"),
                    format!("{field} 必须为 JSON 对象"),
                    format!("`{field}` must be a JSON object"),
                );
            }
        }
    }
    if let Some(ws_messages) = obj.get("ws_messages") {
        if !ws_messages.is_null() {
            match ws_messages.as_array() {
                Some(items) => {
                    for (idx, item) in items.iter().enumerate() {
                        let field = format!("input.ws_messages[{idx}]");
                        match item {
                            Value::String(_) => {}
                            Value::Object(map) => {
                                let payload = map
                                    .get("payload")
                                    .or_else(|| map.get("text"))
                                    .or_else(|| map.get("message"));
                                if !payload.is_some_and(Value::is_string) {
                                    push_issue(
                                        issues,
                                        Some(key),
                                        field.clone(),
                                        "ws_messages 消息对象必须包含字符串 payload",
                                        "ws_messages message objects require a string payload",
                                    );
                                }
                                if let Some(frame_type) = map.get("frame_type") {
                                    let ok = frame_type.as_str().is_some_and(|raw| {
                                        matches!(
                                            raw.trim().to_ascii_lowercase().as_str(),
                                            "text" | "binary"
                                        )
                                    });
                                    if !ok && !frame_type.is_null() {
                                        push_issue(
                                            issues,
                                            Some(key),
                                            format!("{field}.frame_type"),
                                            "frame_type 仅支持 text 或 binary",
                                            "`frame_type` must be `text` or `binary`",
                                        );
                                    }
                                }
                            }
                            _ => push_issue(
                                issues,
                                Some(key),
                                field,
                                "ws_messages 每项必须为字符串或对象",
                                "Each ws_messages entry must be a string or object",
                            ),
                        }
                    }
                }
                None => push_issue(
                    issues,
                    Some(key),
                    "input.ws_messages",
                    "ws_messages 必须为数组",
                    "`ws_messages` must be an array",
                ),
            }
        }
    }
    for field in ["method", "path"] {
        if let Some(value) = obj.get(field) {
            if !value.is_null() && value.as_str().is_none() {
                push_issue(
                    issues,
                    Some(key),
                    format!("input.{field}"),
                    format!("{field} 必须为字符串"),
                    format!("`{field}` must be a string"),
                );
            }
        }
    }
}

fn validate_manual_checkpoint_step(key: &str, input: &Value, issues: &mut Vec<CompileIssue>) {
    let Some(obj) = input.as_object() else {
        return;
    };
    for field in ["title", "instruction", "resume_goal"] {
        if let Some(value) = obj.get(field) {
            if !value.is_null() && value.as_str().is_none() {
                push_issue(
                    issues,
                    Some(key),
                    format!("input.{field}"),
                    format!("{field} 必须为字符串"),
                    format!("`{field}` must be a string"),
                );
            }
        }
    }
    if let Some(action_kind) = obj.get("action_kind") {
        if !action_kind.is_null() {
            let ok = action_kind.as_str().is_some_and(|raw| {
                matches!(
                    raw.trim(),
                    "configure_datasource"
                        | "upload_asset"
                        | "external_setup"
                        | "manual_verify"
                        | "other"
                )
            });
            if !ok {
                push_issue(
                    issues,
                    Some(key),
                    "input.action_kind",
                    "action_kind 仅支持 configure_datasource、upload_asset、external_setup、manual_verify、other",
                    "`action_kind` must be one of configure_datasource, upload_asset, external_setup, manual_verify, other",
                );
            }
        }
    }
    if let Some(skippable) = obj.get("skippable") {
        if !skippable.is_null() && skippable.as_bool().is_none() {
            push_issue(
                issues,
                Some(key),
                "input.skippable",
                "skippable 必须为布尔值",
                "`skippable` must be a boolean",
            );
        }
    }
    if let Some(project_id) = obj.get("project_id") {
        if !project_id.is_null() {
            let ok = project_id
                .as_str()
                .is_some_and(|s| s.trim().is_empty() || is_ref_or_uuid(s));
            if !ok {
                push_issue(
                    issues,
                    Some(key),
                    "input.project_id",
                    "project_id 必须为有效 UUID",
                    "`project_id` must be a valid UUID",
                );
            }
        }
    }
}

fn collect_refs<'a>(value: &'a Value, prefix: String, out: &mut Vec<(String, &'a str)>) {
    match value {
        Value::String(s) if s.starts_with("$ref:") => out.push((prefix, s.as_str())),
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                collect_refs(item, format!("{prefix}[{idx}]"), out);
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                collect_refs(v, format!("{prefix}.{k}"), out);
            }
        }
        _ => {}
    }
}

fn validate_references(steps: &[PlannedStepInput], issues: &mut Vec<CompileIssue>) {
    let mut index_by_key: HashMap<&str, usize> = HashMap::new();
    for (idx, step) in steps.iter().enumerate() {
        index_by_key.insert(step.step_key.as_str(), idx);
    }
    for (idx, step) in steps.iter().enumerate() {
        let mut refs = Vec::new();
        collect_refs(&step.input, "input".to_string(), &mut refs);
        for (field_path, raw) in refs {
            let expr = raw.strip_prefix("$ref:").unwrap_or_default();
            let parts: Vec<&str> = expr.split('.').collect();
            let syntax_ok = parts.len() >= 3
                && parts
                    .iter()
                    .all(|part| !part.is_empty() && part.trim() == *part)
                && parts[1] == "output";
            if !syntax_ok {
                push_issue(
                    issues,
                    Some(&step.step_key),
                    field_path,
                    format!("无效的步骤引用语法 `{raw}`（应为 `$ref:<step_key>.output.<field>`）"),
                    format!("Invalid step reference `{raw}` (expected `$ref:<step_key>.output.<field>`)"),
                );
                continue;
            }
            let target_key = parts[0];
            let Some(&target_idx) = index_by_key.get(target_key) else {
                push_issue(
                    issues,
                    Some(&step.step_key),
                    field_path,
                    format!("步骤引用了不存在的步骤 `{target_key}`"),
                    format!("Step references unknown step `{target_key}`"),
                );
                continue;
            };
            if target_idx == idx || target_key == step.step_key {
                push_issue(
                    issues,
                    Some(&step.step_key),
                    field_path,
                    "步骤不能引用自身输出",
                    "A step cannot reference its own output",
                );
                continue;
            }
            let declared_dep = step.depends_on.iter().any(|dep| dep == target_key);
            if target_idx > idx && !declared_dep {
                push_issue(
                    issues,
                    Some(&step.step_key),
                    field_path.clone(),
                    format!("步骤引用了位于其后的步骤 `{target_key}`，请改为前向依赖或调整步骤顺序"),
                    format!("Step references later step `{target_key}` without declaring a dependency"),
                );
            }
            let target_step = &steps[target_idx];
            if matches!(
                target_step.tool_name.as_str(),
                "create_bank_operation" | "update_bank_operation"
            ) && target_step.input.get("prefill_mode").and_then(Value::as_bool) == Some(true)
                && !matches!(parts[2], "prefill" | "action_id" | "effect_id")
            {
                let field_name = parts[2];
                push_issue(
                    issues,
                    Some(&step.step_key),
                    field_path,
                    format!(
                        "前置步骤 `{target_key}` 启用了 prefill_mode=true（仅代填表单不落库），不会产出 `{field_name}`；若后续步骤需引用 `$ref:{target_key}.output.operation_id`，请将 `{target_key}` 的 `prefill_mode` 设为 false 或省略"
                    ),
                    format!(
                        "Predecessor step `{target_key}` has `prefill_mode: true` (form prefill only, not persisted) and does not emit `{field_name}`; omit `prefill_mode` or set it to false when downstream steps reference `operation_id`."
                    ),
                );
            }
        }
    }
}

fn validate_dag(steps: &[PlannedStepInput], issues: &mut Vec<CompileIssue>) {
    if steps.is_empty() {
        push_issue(
            issues,
            None,
            "steps",
            "工作流计划至少需要一个步骤",
            "Workflow plan must contain at least one step",
        );
        return;
    }
    if steps.len() > 30 {
        push_issue(
            issues,
            None,
            "steps",
            "工作流计划步骤数不能超过 30 个",
            "Workflow plan must contain at most 30 steps",
        );
    }
    let mut seen: HashSet<&str> = HashSet::new();
    let mut keys: Vec<&str> = Vec::new();
    for step in steps {
        let key = step.step_key.as_str();
        if key != key.trim()
            || key.is_empty()
            || key.len() > 48
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            push_issue(
                issues,
                Some(key),
                "step_key",
                format!("步骤标识 `{key}` 格式无效"),
                format!("Invalid step_key `{key}`"),
            );
        }
        if !seen.insert(key) {
            push_issue(
                issues,
                Some(key),
                "step_key",
                format!("存在重复步骤标识 `{key}`"),
                format!("Duplicate step_key `{key}`"),
            );
        }
        keys.push(key);
        if !step.input.is_object() {
            push_issue(
                issues,
                Some(key),
                "input",
                format!("步骤 `{key}` 的 input 必须为 JSON 对象"),
                format!("Step `{key}` input must be a JSON object"),
            );
        }
        if !VALID_WORKFLOW_TOOLS.contains(&step.tool_name.as_str()) {
            push_issue(
                issues,
                Some(key),
                "tool_name",
                format!("不支持的工作流工具 `{}`", step.tool_name),
                format!("Unsupported workflow tool `{}`", step.tool_name),
            );
        }
        for dep in &step.depends_on {
            if dep == key {
                push_issue(
                    issues,
                    Some(key),
                    "depends_on",
                    format!("步骤 `{key}` 不能依赖自身"),
                    format!("Step `{key}` cannot depend on itself"),
                );
            } else if !seen.contains(dep.as_str()) && !steps.iter().any(|s| s.step_key == *dep) {
                push_issue(
                    issues,
                    Some(key),
                    "depends_on",
                    format!("步骤 `{key}` 引用了未知前置依赖 `{dep}`"),
                    format!("Step `{key}` references unknown dependency `{dep}`"),
                );
            }
            if dep != dep.trim() {
                push_issue(
                    issues,
                    Some(key),
                    "depends_on",
                    format!("依赖步骤标识 `{dep}` 不能包含首尾空白"),
                    format!("Dependency `{dep}` must not have leading/trailing whitespace"),
                );
            }
        }
    }
    let mut adjacency: HashMap<&str, Vec<&str>> = HashMap::new();
    for step in steps {
        adjacency.insert(
            step.step_key.as_str(),
            step.depends_on.iter().map(String::as_str).collect(),
        );
    }
    fn dfs<'a>(
        node: &'a str,
        adjacency: &HashMap<&'a str, Vec<&'a str>>,
        state: &mut HashMap<&'a str, u8>,
    ) -> bool {
        match state.get(node).copied().unwrap_or(0) {
            1 => return true,
            2 => return false,
            _ => {}
        }
        state.insert(node, 1);
        if let Some(deps) = adjacency.get(node) {
            for dep in deps {
                if adjacency.contains_key(dep) && dfs(dep, adjacency, state) {
                    return true;
                }
            }
        }
        state.insert(node, 2);
        false
    }
    let mut state: HashMap<&str, u8> = HashMap::new();
    for key in keys {
        if dfs(key, &adjacency, &mut state) {
            push_issue(
                issues,
                Some(key),
                "depends_on",
                "工作流步骤依赖存在循环，请修正 DAG",
                "Workflow step dependencies contain a cycle",
            );
            break;
        }
    }
}

fn validate_non_empty_str_or_ref(
    key: &str,
    obj: &serde_json::Map<String, Value>,
    field: &str,
    zh_msg: &str,
    en_msg: &str,
    issues: &mut Vec<CompileIssue>,
) {
    let ok = obj
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|raw| !raw.is_empty());
    if !ok {
        push_issue(issues, Some(key), format!("input.{field}"), zh_msg, en_msg);
    }
}

fn validate_project_create_step(key: &str, input: &Value, issues: &mut Vec<CompileIssue>) {
    let Some(obj) = input.as_object() else {
        push_issue(
            issues,
            Some(key),
            "input",
            "create_project 参数必须为 JSON 对象",
            "`create_project` input must be a JSON object",
        );
        return;
    };
    validate_non_empty_str_or_ref(
        key,
        obj,
        "code",
        "create_project 必填非空项目编码 code",
        "`create_project` requires a non-empty `code`",
        issues,
    );
    validate_non_empty_str_or_ref(
        key,
        obj,
        "name",
        "create_project 必填非空项目名称 name",
        "`create_project` requires a non-empty `name`",
        issues,
    );
}

fn validate_directory_create_step(key: &str, input: &Value, issues: &mut Vec<CompileIssue>) {
    let Some(obj) = input.as_object() else {
        push_issue(
            issues,
            Some(key),
            "input",
            "create_directory 参数必须为 JSON 对象",
            "`create_directory` input must be a JSON object",
        );
        return;
    };
    validate_non_empty_str_or_ref(
        key,
        obj,
        "path",
        "create_directory 必填非空目录路径 path（例如 \"/wms\"）",
        "`create_directory` requires a non-empty `path` (e.g. \"/wms\")",
        issues,
    );
}

fn collect_plan_vars_and_protocols(
    steps: &[PlannedStepInput],
) -> (BTreeMap<String, Value>, HashMap<String, String>) {
    let mut vars: BTreeMap<String, Value> = BTreeMap::new();
    vars.insert("global".to_string(), Value::Object(Map::new()));
    let mut api_protocols = HashMap::new();

    for step in steps {
        let Some(obj) = step.input.as_object() else {
            continue;
        };
        match step.tool_name.as_str() {
            "upsert_project_variable" => {
                let name = obj.get("name").and_then(Value::as_str).map(str::trim).unwrap_or("");
                if name.is_empty() {
                    continue;
                }
                let val = obj
                    .get("value")
                    .cloned()
                    .filter(|v| !v.is_null())
                    .unwrap_or_else(|| Value::String(String::new()));
                let set_slug = obj
                    .get("set_slug")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("global");
                let entry = vars
                    .entry(set_slug.to_string())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Value::Object(set_map) = entry {
                    set_map.insert(name.to_string(), val.clone());
                }
                if set_slug == "global" && name != "global" {
                    vars.insert(name.to_string(), val);
                }
            }
            "create_api" | "update_api" => {
                let protocol = obj
                    .get("protocol")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "http".to_string());
                api_protocols.insert(step.step_key.clone(), protocol);
            }
            _ => {}
        }
        if let Some(items) = obj.get("pre_steps").and_then(Value::as_array) {
            for item in items {
                if let Ok(spec) = serde_json::from_value::<ScenarioStepSpec>(item.clone()) {
                    if spec.kind == ScenarioStepKind::SetVar {
                        if let Some(var_name) = spec.var_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                            let placeholder = match spec.value {
                                Some(Value::String(s)) if !s.contains("${") => Value::String(s),
                                Some(other) if !other.is_null() && !other.is_string() => other,
                                _ => Value::String(String::new()),
                            };
                            if var_name != "global" && !matches!(vars.get(var_name), Some(Value::Object(_))) {
                                vars.insert(var_name.to_string(), placeholder);
                            }
                        }
                    }
                }
            }
        }
    }

    (vars, api_protocols)
}

fn infer_example_protocol<'a>(
    input: &Value,
    api_protocols: &'a HashMap<String, String>,
) -> Option<&'a str> {
    let api_id = input.get("api_id").and_then(Value::as_str).map(str::trim)?;
    let rest = api_id.strip_prefix("$ref:")?;
    let step_key = rest.split('.').next()?.trim();
    api_protocols.get(step_key).map(String::as_str)
}

/// Compiles and validates a plan's steps against `simmock-core` primitives and workflow contracts.
///
/// Returns `Ok(())` when every step is structurally valid, or the full list of structured issues.
pub fn compile_and_validate_steps(
    steps: &[PlannedStepInput],
    meta: &[CompiledStepMeta],
) -> Result<(), Vec<CompileIssue>> {
    let _ = meta;
    let mut issues = Vec::new();
    validate_dag(steps, &mut issues);
    validate_references(steps, &mut issues);

    let (planned_vars, api_protocols) = collect_plan_vars_and_protocols(steps);
    let default_preview_ctx = build_ai_preview_context(planned_vars.clone(), None, false);
    let default_ws_msg_ctx = build_ai_preview_context(planned_vars.clone(), Some("websocket"), true);
    let graphql_preview_ctx = build_ai_preview_context(planned_vars, Some("graphql"), false);

    let mut engine = TemplateEngine::new();
    let mut seen_example_names: std::collections::HashSet<(String, String)> =
        std::collections::HashSet::new();
    for step in steps {
        let key = step.step_key.as_str();
        match step.tool_name.as_str() {
            "create_project" => validate_project_create_step(key, &step.input, &mut issues),
            "create_directory" => validate_directory_create_step(key, &step.input, &mut issues),
            "create_api" => validate_api_step(key, &step.input, true, &mut engine, &default_preview_ctx, &mut issues),
            "update_api" => validate_api_step(key, &step.input, false, &mut engine, &default_preview_ctx, &mut issues),
            "create_example" => {
                let preview_ctx = if infer_example_protocol(&step.input, &api_protocols) == Some("graphql") {
                    &graphql_preview_ctx
                } else {
                    &default_preview_ctx
                };
                validate_example_step(key, &step.input, true, &mut engine, preview_ctx, &default_ws_msg_ctx, &mut issues);
                if let Some(obj) = step.input.as_object() {
                    let api_ref = obj
                        .get("api_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("")
                        .to_string();
                    let effective_name = match obj.get("name") {
                        None | Some(Value::Null) => Some("默认响应".to_string()),
                        Some(Value::String(raw)) => {
                            let trimmed = raw.trim();
                            if trimmed.is_empty() {
                                None
                            } else {
                                Some(trimmed.to_string())
                            }
                        }
                        Some(_) => None,
                    };
                    if !api_ref.is_empty() {
                        if let Some(ex_name) = effective_name {
                            if !seen_example_names.insert((api_ref, ex_name.clone())) {
                                push_issue(
                                    &mut issues,
                                    Some(key),
                                    "input.name",
                                    format!(
                                        "同一接口下存在重复的响应示例名称「{ex_name}」，请为每个 create_example 显式指定唯一的中文 name"
                                    ),
                                    format!(
                                        "Duplicate response example name `{ex_name}` on the same API; specify a unique `name` for every `create_example` step"
                                    ),
                                );
                            }
                        }
                    }
                }
            }
            "update_example" => {
                let preview_ctx = if infer_example_protocol(&step.input, &api_protocols) == Some("graphql") {
                    &graphql_preview_ctx
                } else {
                    &default_preview_ctx
                };
                validate_example_step(key, &step.input, false, &mut engine, preview_ctx, &default_ws_msg_ctx, &mut issues);
            }
            "create_bank_operation" => {
                validate_bank_operation_step(key, &step.input, true, &mut issues)
            }
            "update_bank_operation" => {
                validate_update_bank_operation_step(key, &step.input, &mut issues)
            }
            "delete_bank_operation" => {
                validate_delete_bank_operation_step(key, &step.input, &mut issues)
            }
            "upsert_project_variable" => {
                validate_project_variable_upsert_step(key, &step.input, &mut issues)
            }
            "delete_project_variable" => {
                validate_delete_project_variable_step(key, &step.input, &mut issues)
            }
            "register_asset_url" => {
                validate_register_asset_url_step(key, &step.input, &mut issues)
            }
            "try_send" => validate_try_send_step(key, &step.input, &mut issues),
            "workflow.manual_checkpoint" => {
                validate_manual_checkpoint_step(key, &step.input, &mut issues)
            }
            _ => {}
        }
    }

    if issues.is_empty() {
        Ok(())
    } else {
        Err(issues)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn step(key: &str, tool: &str, input: Value) -> PlannedStepInput {
        PlannedStepInput {
            step_key: key.to_string(),
            tool_name: tool.to_string(),
            input,
            depends_on: Vec::new(),
        }
    }

    #[test]
    fn rejects_invalid_sse_delay_and_ws_base64_and_templates() {
        let steps = vec![step(
            "api_1",
            "create_example",
            json!({
                "api_id": "$ref:api_step.output.api_id",
                "response_format": "json",
                "response_body": "{\"ok\":${not_a_function(}}",
                "sse_events": [{ "delay_ms": 99999, "data": "hello ${faker.name()}" }],
                "ws_rules": {
                    "on_connect": [{ "frame_type": "binary", "payload": "base64:@@@" }]
                }
            }),
        )];
        // Add the referenced predecessor so reference validation does not dominate the test.
        let steps = {
            let mut all = vec![step(
                "api_step",
                "create_api",
                json!({ "protocol": "http", "method": "GET", "path": "/orders", "name": "Orders" }),
            )];
            all.extend(steps);
            all
        };
        let issues = compile_and_validate_steps(&steps, &[]).unwrap_err();
        assert!(issues.iter().any(|i| i.field.contains("delay_ms")));
        assert!(issues.iter().any(|i| i.field.contains("on_connect[0].payload")));
        assert!(issues.iter().any(|i| i.field.contains("response_body")));
    }

    #[test]
    fn validates_sql_and_references_and_grpc() {
        let steps = vec![
            step(
                "grpc_1",
                "create_api",
                json!({
                    "protocol": "grpc",
                    "method": "POST",
                    "path": "pkg.OrderService/Create",
                    "name": "CreateOrder",
                    "grpc_spec": {
                        "proto_asset_key": "order.proto",
                        "service": "pkg.OrderService",
                        "method_name": "Create",
                        "call_type": "unary"
                    }
                }),
            ),
            step(
                "sql_1",
                "create_bank_operation",
                json!({ "name": "read", "sql_text": "DELETE FROM orders" }),
            ),
            step(
                "ex_1",
                "create_example",
                json!({ "api_id": "$ref:missing.output.api_id" }),
            ),
        ];
        let issues = compile_and_validate_steps(&steps, &[]).unwrap_err();
        assert!(issues.iter().any(|i| i.step_key.as_deref() == Some("sql_1")));
        assert!(issues.iter().any(|i| i.step_key.as_deref() == Some("ex_1")));

        let prefill_ref_steps = vec![
            step(
                "op_prefill",
                "create_bank_operation",
                json!({
                    "name": "只读订单查询",
                    "datasource_id": "42ac2487-e126-4919-8afb-91ce74340c19",
                    "sql_text": "SELECT order_no FROM orders LIMIT 1",
                    "prefill_mode": true
                }),
            ),
            step(
                "api_bind",
                "update_api",
                json!({
                    "api_id": "58890d66-f782-4a67-9c8f-30e07d86ada0",
                    "pre_steps": [{
                        "id": "q1",
                        "kind": "bank_op",
                        "operation_id": "$ref:op_prefill.output.operation_id"
                    }]
                }),
            ),
        ];
        let prefill_issues = compile_and_validate_steps(&prefill_ref_steps, &[]).unwrap_err();
        assert!(
            prefill_issues.iter().any(|i| i.step_key.as_deref() == Some("api_bind") && i.message_zh.contains("prefill_mode=true")),
            "expected prefill_mode+$ref rejection, got: {prefill_issues:?}"
        );

        let persisted_ref_steps = vec![
            step(
                "op_saved",
                "create_bank_operation",
                json!({
                    "name": "只读订单查询",
                    "datasource_id": "42ac2487-e126-4919-8afb-91ce74340c19",
                    "sql_text": "SELECT order_no FROM orders LIMIT 1"
                }),
            ),
            step(
                "api_bind",
                "update_api",
                json!({
                    "api_id": "58890d66-f782-4a67-9c8f-30e07d86ada0",
                    "pre_steps": [{
                        "id": "q1",
                        "kind": "bank_op",
                        "operation_id": "$ref:op_saved.output.operation_id"
                    }]
                }),
            ),
        ];
        compile_and_validate_steps(&persisted_ref_steps, &[])
            .expect("persisted bank op referenced via $ref should compile cleanly");
    }

    #[test]
    fn validates_create_project_and_create_directory_required_fields() {
        let bad_steps = vec![
            step("proj_bad", "create_project", json!({ "name": "仓储" })),
            step("dir_bad", "create_directory", json!({ "name": "领料" })),
        ];
        let issues = compile_and_validate_steps(&bad_steps, &[]).unwrap_err();
        assert!(issues.iter().any(|i| i.step_key.as_deref() == Some("proj_bad") && i.field == "input.code"));
        assert!(issues.iter().any(|i| i.step_key.as_deref() == Some("dir_bad") && i.field == "input.path"));

        let good_steps = vec![
            step("proj_ok", "create_project", json!({ "code": "warehouse", "name": "仓储" })),
            step(
                "dir_ok",
                "create_directory",
                json!({
                    "project_id": "$ref:proj_ok.output.project_id",
                    "name": "领料",
                    "path": "/requisitions"
                }),
            ),
        ];
        compile_and_validate_steps(&good_steps, &[]).expect("valid project and directory steps must compile");
    }

    #[test]
    fn rejects_duplicate_or_multiple_default_example_names_per_api() {
        let dup_omitted = vec![
            step("api_1", "create_api", json!({ "protocol": "http", "method": "GET", "path": "/wms/req", "name": "领料单" })),
            step("ex_a", "create_example", json!({ "api_id": "$ref:api_1.output.api_id", "response_body": "{\"ok\":1}" })),
            step("ex_b", "create_example", json!({ "api_id": "$ref:api_1.output.api_id", "response_body": "{\"ok\":2}" })),
        ];
        let issues = compile_and_validate_steps(&dup_omitted, &[]).unwrap_err();
        assert!(issues.iter().any(|i| i.step_key.as_deref() == Some("ex_b") && i.field == "input.name"));

        let unique_named = vec![
            step("api_1", "create_api", json!({ "protocol": "http", "method": "GET", "path": "/wms/req", "name": "领料单" })),
            step("ex_a", "create_example", json!({ "api_id": "$ref:api_1.output.api_id", "name": "正常领料", "response_body": "{\"ok\":1}" })),
            step("ex_b", "create_example", json!({ "api_id": "$ref:api_1.output.api_id", "name": "加急领料", "response_body": "{\"ok\":2}" })),
        ];
        compile_and_validate_steps(&unique_named, &[]).expect("unique example names must compile");
    }

    #[test]
    fn enforces_empty_preview_fallback_and_rejects_invented_helpers_and_script_presteps() {
        let base_api = step(
            "api_req",
            "create_api",
            json!({
                "protocol": "http",
                "method": "POST",
                "path": "/wms/req",
                "name": "领料单"
            }),
        );

        let bad_cases = vec![
            ("raw_req_body", json!({ "picker": "${req.body.picker}" })),
            ("raw_request_body", json!({ "picker": "${request.body.picker}" })),
            ("default_missing_ns_deref", json!({ "picker": "${default(vars.missing_ns.picker, '张三')}" })),
            ("bare_query", json!({ "doc_no": "${query.doc_no}" })),
            ("invented_datetime", json!({ "at": "${datetime.now}" })),
            ("invented_faker", json!({ "emp": "${faker.numerify('EMP###')}" })),
            ("invalid_faker_cn_prefix", json!({ "company": "${faker_cn.company()}" })),
            ("single_arg_default", json!({ "q": "${default(request.query.keyword)}" })),
        ];
        for (case_name, body) in bad_cases {
            let steps = vec![
                base_api.clone(),
                step(
                    case_name,
                    "create_example",
                    json!({
                        "api_id": "$ref:api_req.output.api_id",
                        "name": case_name,
                        "response_body": body
                    }),
                ),
            ];
            let issues = match compile_and_validate_steps(&steps, &[]) {
                Ok(()) => panic!("expected error for {case_name}"),
                Err(issues) => issues,
            };
            let matched = issues
                .iter()
                .find(|i| i.step_key.as_deref() == Some(case_name) && i.field == "input.response_body")
                .unwrap_or_else(|| {
                    panic!("expected undefined/invalid template issue for {case_name}, got: {issues:?}")
                });
            if case_name == "invalid_faker_cn_prefix" {
                assert!(
                    matched.message_zh.contains("faker_cn") && matched.message_zh.contains("faker_zh"),
                    "expected faker_cn/faker_zh repair hint, got: {}",
                    matched.message_zh
                );
            }
            if case_name == "single_arg_default" {
                assert!(
                    matched.message_zh.contains("default(val, fallback)") && matched.message_zh.contains("2 个参数"),
                    "expected 2-arg default repair hint, got: {}",
                    matched.message_zh
                );
            }
        }

        let bad_prestep = vec![step(
            "api_bad_pre",
            "create_api",
            json!({
                "protocol": "http",
                "method": "GET",
                "path": "/wms/bad",
                "name": "BadPre",
                "pre_steps": [{ "type": "script", "script": "$set(a, 1)" }]
            }),
        )];
        let pre_issues = compile_and_validate_steps(&bad_prestep, &[]).unwrap_err();
        assert!(pre_issues.iter().any(|i| i.field.contains("pre_steps[0]")));

        let good_steps = vec![
            step(
                "var_prefix",
                "upsert_project_variable",
                json!({ "scope": "global", "name": "doc_prefix", "value": "MR-" }),
            ),
            step(
                "api_good",
                "create_api",
                json!({
                    "protocol": "http",
                    "method": "POST",
                    "path": "/wms/good",
                    "name": "领料单",
                    "pre_steps": [{
                        "id": "norm_picker",
                        "kind": "set_var",
                        "var_name": "eff_picker",
                        "value": "${default(request.body, {}).get('picker', '张三')}"
                    }]
                }),
            ),
            step(
                "ex_good",
                "create_example",
                json!({
                    "api_id": "$ref:api_good.output.api_id",
                    "name": "正常响应",
                    "response_body": {
                        "$set": { "req_body": "${default(request.body, {})}" },
                        "traceId": "${faker.uuid()}",
                        "picker": "${req_body.get('picker', '张三')}",
                        "flatPicker": "${vars.eff_picker}",
                        "docNo": "${default(vars.global.doc_prefix, 'MR-')}${default(request.query.doc_no, '001')}",
                        "pickTime": "${date_format(now(), '%Y-%m-%d %H:%M:%S')}",
                        "operator": "${faker.name()}"
                    }
                }),
            ),
        ];
        compile_and_validate_steps(&good_steps, &[]).expect("preview-safe template and set_var must pass");
    }
}
