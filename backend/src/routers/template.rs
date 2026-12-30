use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use bytes::Bytes;
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use simmock_faker::locales::{resolve_locale, DEFAULT_LOCALE_CODE, EMBEDDED_LOCALES};
use simmock_faker::method_catalog;
use simmock_template::{
    build_template_context, builtin_function_catalog, parse_request_body, parse_urlencoded_form,
    TemplateRequestContext,
};
use uuid::Uuid;

use crate::ai::guide;
use crate::auth::{authorize_project_access, resolve_project, AuthPrincipal, ProjectRole};
use crate::bank::{bank_variable_aad, decrypt_bank_secret, scrub_json_with_secret_values, scrub_text_with_secret_values};
use crate::error::ServerError;
use crate::gateway::build_template_engine;
use crate::http_app::json_response;
use crate::routers::{parse_uuid_param, validate_max_chars, RequestContext};

#[derive(Debug, Default, Deserialize)]
struct BodyRowInput {
    #[serde(default)]
    key: String,
    #[serde(default)]
    value: String,
    #[serde(default)]
    enabled: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
struct RequestCtxInput {
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    headers: Option<Value>,
    #[serde(default)]
    query: Option<Value>,
    #[serde(default)]
    path_params: Option<Value>,
    #[serde(default)]
    body: Option<Value>,
    #[serde(default)]
    client_ip: Option<String>,
    #[serde(default)]
    body_format: Option<String>,
    #[serde(default)]
    body_rows: Option<Vec<BodyRowInput>>,
    #[serde(default)]
    form: Option<Value>,
    #[serde(default)]
    protocol: Option<String>,
}

fn value_to_string_map(val: Option<&Value>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if let Some(Value::Object(obj)) = val {
        for (k, v) in obj {
            let s = match v {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            map.insert(k.clone(), s);
        }
    }
    map
}

#[derive(sqlx::FromRow)]
struct PreviewBankVarRow {
    id: Uuid,
    set_slug: String,
    name: String,
    value: Option<String>,
    secrets_ciphertext: Option<String>,
    is_secret: bool,
}

async fn load_vars_context(
    ctx: &RequestContext,
    principal: &AuthPrincipal,
    project_id_opt: Option<Uuid>,
) -> Result<(Map<String, Value>, BTreeMap<String, Value>, Vec<String>, Option<String>), ServerError> {
    let mut env_map = Map::new();
    let mut vars: BTreeMap<String, Value> = BTreeMap::new();
    let mut secrets: Vec<String> = Vec::new();
    let mut faker_locale: Option<String> = None;

    let Some(pid) = project_id_opt else {
        return Ok((env_map, vars, secrets, faker_locale));
    };

    let project = match resolve_project(&ctx.state.pool, &pid.to_string()).await {
        Ok(p) => p,
        Err(_) => return Ok((env_map, vars, secrets, faker_locale)),
    };
    if authorize_project_access(&ctx.state.pool, principal, &project, ProjectRole::Viewer)
        .await
        .is_err()
    {
        return Ok((env_map, vars, secrets, faker_locale));
    }
    faker_locale = Some(project.faker_locale.clone());

    let set_slugs: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT slug
        FROM simmock_bank_variable_sets
        WHERE project_id = $1 AND owner_user_id IS NULL
        ORDER BY is_builtin DESC, sort_order ASC, slug ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&ctx.state.pool)
    .await?;
    let set_slug_set: HashSet<String> = set_slugs.iter().cloned().collect();
    for slug in &set_slugs {
        vars.insert(slug.clone(), Value::Object(Map::new()));
    }
    vars.entry("global".to_string())
        .or_insert_with(|| Value::Object(Map::new()));

    let rows = sqlx::query_as::<_, PreviewBankVarRow>(
        r#"
        SELECT v.id, s.slug AS set_slug, v.name, v.value, v.secrets_ciphertext, v.is_secret
        FROM simmock_bank_variables v
        INNER JOIN simmock_bank_variable_sets s ON s.id = v.set_id
        WHERE v.project_id = $1 AND s.owner_user_id IS NULL
        ORDER BY s.is_builtin DESC, s.sort_order ASC, s.slug ASC, v.created_at ASC, v.name ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&ctx.state.pool)
    .await?;

    for row in rows {
        if row.is_secret {
            if let Some(ct) = row.secrets_ciphertext.as_deref().filter(|s| !s.is_empty()) {
                let pt = decrypt_bank_secret(
                    &ctx.state.config.master_key,
                    &bank_variable_aad(project.id, row.id),
                    ct,
                )?;
                secrets.push(pt);
            }
            continue;
        }
        let jval = Value::String(row.value.unwrap_or_default());
        if let Some(Value::Object(set_map)) = vars.get_mut(&row.set_slug) {
            set_map.insert(row.name.clone(), jval.clone());
        }
        if row.set_slug == "global" && !set_slug_set.contains(&row.name) {
            vars.insert(row.name, jval);
        }
    }

    let env_json_opt: Option<Value> = sqlx::query_scalar(
        r#"
        SELECT variables_json
        FROM simmock_environments
        WHERE project_id = $1
        ORDER BY is_default DESC, CASE WHEN scope = 'server' THEN 0 ELSE 1 END ASC, created_at ASC
        LIMIT 1
        "#,
    )
    .bind(project.id)
    .fetch_optional(&ctx.state.pool)
    .await?;
    if let Some(ref env_raw) = env_json_opt {
        let mut env_btree = BTreeMap::new();
        crate::gateway::extract_non_secret_env_vars(env_raw, &mut env_btree);
        env_map = env_btree.into_iter().collect();
    }

    Ok((env_map, vars, secrets, faker_locale))
}

async fn lookup_api_protocol(
    pool: &sqlx::PgPool,
    project_id: Option<Uuid>,
    api_id: Option<Uuid>,
) -> Option<String> {
    let (Some(pid), Some(aid)) = (project_id, api_id) else {
        return None;
    };
    sqlx::query_scalar::<_, String>(
        "SELECT protocol FROM simmock_apis WHERE id = $1 AND project_id = $2",
    )
    .bind(aid)
    .bind(pid)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
}

fn should_build_graphql_preview_context(
    protocol_hint: Option<&str>,
    path: &str,
    query: &BTreeMap<String, String>,
    body_json: Option<&Value>,
) -> bool {
    if let Some(proto) = protocol_hint.map(str::trim).filter(|s| !s.is_empty()) {
        return proto.eq_ignore_ascii_case("graphql");
    }
    if let Some(Value::Object(obj)) = body_json {
        if obj.contains_key("query")
            || obj.contains_key("operationName")
            || obj.contains_key("operation_name")
        {
            return true;
        }
    }
    let path_lower = path.to_ascii_lowercase();
    if path_lower.contains("graphql") {
        return true;
    }
    if query.get("operationName").is_some_and(|v| !v.trim().is_empty())
        || query
            .get("operation_name")
            .is_some_and(|v| !v.trim().is_empty())
    {
        return true;
    }
    query
        .get("query")
        .map(|q| q.trim_start())
        .is_some_and(|q| {
            q.starts_with('{')
                || q.starts_with("query ")
                || q.starts_with("query{")
                || q.starts_with("mutation ")
                || q.starts_with("mutation{")
                || q.starts_with("subscription ")
                || q.starts_with("subscription{")
        })
}

fn build_ctx_value_with_protocol(
    req_opt: Option<&RequestCtxInput>,
    env: &Map<String, Value>,
    vars: &BTreeMap<String, Value>,
    protocol_hint: Option<&str>,
) -> Value {
    let method = req_opt
        .and_then(|r| r.method.as_deref())
        .unwrap_or("GET")
        .to_owned();
    let path = req_opt
        .and_then(|r| r.path.as_deref())
        .unwrap_or("/")
        .to_owned();
    let headers = value_to_string_map(req_opt.and_then(|r| r.headers.as_ref()));
    let query = value_to_string_map(req_opt.and_then(|r| r.query.as_ref()));
    let path_params = value_to_string_map(req_opt.and_then(|r| r.path_params.as_ref()));
    let client_ip = req_opt
        .and_then(|r| r.client_ip.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let mut form = value_to_string_map(req_opt.and_then(|r| r.form.as_ref()));

    let body_format = req_opt
        .and_then(|r| r.body_format.as_deref())
        .map(str::trim)
        .unwrap_or("raw")
        .to_ascii_lowercase();

    let (body_json, raw_body) = if body_format == "none" {
        form.clear();
        (None, Some(String::new()))
    } else if body_format == "urlencoded" || body_format == "form_data" {
        let mut active_pairs: Vec<(String, String)> = Vec::new();
        if let Some(rows) = req_opt.and_then(|r| r.body_rows.as_ref()) {
            for row in rows {
                if row.enabled.unwrap_or(true) && !row.key.is_empty() {
                    active_pairs.push((row.key.clone(), row.value.clone()));
                }
            }
        }
        if !active_pairs.is_empty() && form.is_empty() {
            for (k, v) in &active_pairs {
                form.insert(k.clone(), v.clone());
            }
        }
        let body_str_opt = req_opt.and_then(|r| r.body.as_ref()).and_then(|b| match b {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            _ => None,
        });
        if form.is_empty() && body_format == "urlencoded" {
            if let Some(s) = body_str_opt.as_deref() {
                form = parse_urlencoded_form(s);
            }
        } else if form.is_empty() && body_format == "form_data" {
            if let Some(s) = body_str_opt.as_deref() {
                let parsed = parse_request_body(&headers, s.as_bytes());
                if !parsed.form.is_empty() {
                    form = parsed.form;
                }
            }
        }
        let raw_str = if let Some(s) = body_str_opt {
            Some(s)
        } else if body_format == "urlencoded" && !active_pairs.is_empty() {
            let encoded = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(active_pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                .finish();
            Some(encoded)
        } else if body_format == "urlencoded" && !form.is_empty() {
            let encoded = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(form.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                .finish();
            Some(encoded)
        } else {
            None
        };
        (None, raw_str)
    } else {
        match req_opt.and_then(|r| r.body.as_ref()) {
            Some(Value::String(s)) => {
                (serde_json::from_str::<Value>(s).ok(), Some(s.clone()))
            }
            Some(Value::Null) | None => (None, None),
            Some(other) => (
                Some(other.clone()),
                Some(serde_json::to_string(other).unwrap_or_default()),
            ),
        }
    };

    // GraphQL 预览上下文与真实网关保持同源：仅在 GraphQL 协议或明显为 GraphQL 请求时
    // 还原 query / operationName / variables，避免污染普通 HTTP `?query=`。
    let effective_protocol = req_opt
        .and_then(|r| r.protocol.as_deref())
        .or(protocol_hint);
    let (body_json, gql_ctx) = if should_build_graphql_preview_context(
        effective_protocol,
        &path,
        &query,
        body_json.as_ref(),
    ) {
        let gql_req = simmock_matcher::GraphQlRequest::from_http_parts(
            method.clone(),
            path.clone(),
            headers.clone(),
            &query,
            body_json.clone(),
        );
        let gql_operation_name = gql_req.effective_operation_name();
        let enriched = crate::gateway::http_gql::enrich_graphql_body_json(
            body_json,
            gql_operation_name.as_deref(),
            &gql_req,
        );
        let ctx = (gql_req.query.is_some()
            || gql_operation_name.is_some()
            || gql_req.variables.is_some())
        .then(|| {
            json!({
                "operationName": gql_operation_name,
                "operation_name": gql_operation_name,
                "query": gql_req.query,
                "variables": gql_req.variables.clone().unwrap_or_else(|| json!({})),
            })
        });
        (enriched, ctx)
    } else {
        (body_json, None)
    };

    let mut ctx_val = build_template_context(&TemplateRequestContext {
        method,
        path,
        headers: headers.clone(),
        query,
        path_params,
        metadata: headers,
        body_json,
        raw_body,
        form,
        client_ip,
        env: env.clone(),
        vars: vars.clone(),
    });
    if let Value::Object(ref mut obj) = ctx_val {
        for (k, v) in vars {
            if k != "global" && !matches!(v, Value::Object(_)) && !obj.contains_key(k) {
                obj.insert(k.clone(), v.clone());
            }
        }
        if let Some(gql) = gql_ctx {
            obj.insert("graphql".to_owned(), gql);
        }
    }
    ctx_val
}

fn build_ctx_value(
    req_opt: Option<&RequestCtxInput>,
    env: &Map<String, Value>,
    vars: &BTreeMap<String, Value>,
) -> Value {
    build_ctx_value_with_protocol(req_opt, env, vars, None)
}

#[derive(Debug, Deserialize)]
struct PreviewTemplateRequest {
    template: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    request: Option<RequestCtxInput>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    api_id: Option<String>,
    #[serde(default)]
    is_json: Option<bool>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    response_headers: Option<Value>,
    #[serde(default)]
    faker_locale: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TemplateEvalMode {
    Json,
    Text,
    Asset,
}

fn extract_enabled_content_type(headers: Option<&Value>) -> Option<String> {
    let Value::Object(map) = headers? else {
        return None;
    };
    for (k, v) in map {
        if !k.eq_ignore_ascii_case("content-type") {
            continue;
        }
        let enabled = match v {
            Value::Object(obj) => obj
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            _ => true,
        };
        if !enabled {
            continue;
        }
        let raw = match v {
            Value::String(s) => s.as_str(),
            Value::Object(obj) => obj.get("value").and_then(Value::as_str).unwrap_or(""),
            _ => "",
        };
        return Some(raw.trim().to_owned());
    }
    None
}

fn extract_preview_header_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_owned()),
        Value::Object(obj) => {
            let enabled = obj.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            if !enabled {
                return None;
            }
            obj.get("value")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_owned())
        }
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn build_preview_response_headers(
    eff_mode: &str,
    response_headers: Option<&Value>,
) -> (String, BTreeMap<String, String>) {
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    let mut explicit_ct: Option<String> = None;

    if let Some(Value::Object(map)) = response_headers {
        for (k, v) in map {
            let key = k.trim();
            if key.is_empty() {
                continue;
            }
            let Some(val) = extract_preview_header_string(v) else {
                continue;
            };
            if key.eq_ignore_ascii_case("content-type") {
                if !val.is_empty() && !val.contains("${") {
                    explicit_ct = Some(val.clone());
                    headers.insert(key.to_owned(), val);
                }
                continue;
            }
            headers.insert(key.to_owned(), val);
        }
    }

    let content_type = explicit_ct.unwrap_or_else(|| match eff_mode {
        "json" => "application/json; charset=utf-8".to_owned(),
        "text" => "text/plain; charset=utf-8".to_owned(),
        "asset" => "application/octet-stream".to_owned(),
        _ => "text/plain; charset=utf-8".to_owned(),
    });

    if !headers.keys().any(|k| k.eq_ignore_ascii_case("content-type")) {
        headers.insert("Content-Type".to_owned(), content_type.clone());
    }

    (content_type, headers)
}

fn resolve_template_eval_mode(
    format: Option<&str>,
    mode: Option<&str>,
    is_json: Option<bool>,
    response_headers: Option<&Value>,
    template: &str,
) -> TemplateEvalMode {
    let fmt = format
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    if let Some(ref f) = fmt {
        if f == "asset" {
            return TemplateEvalMode::Asset;
        }
        if f != "json" {
            return TemplateEvalMode::Text;
        }
    }

    let req_mode = mode
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    if let Some(ref m) = req_mode {
        if m == "json" {
            return TemplateEvalMode::Json;
        }
        if m == "text" {
            return TemplateEvalMode::Text;
        }
    }

    if let Some(ct) = extract_enabled_content_type(response_headers) {
        if !ct.is_empty() && !ct.contains("${") {
            let mime = ct
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            return if mime == "application/json" || mime.ends_with("+json") {
                TemplateEvalMode::Json
            } else {
                TemplateEvalMode::Text
            };
        }
    }

    if let Some(flag) = is_json {
        return if flag {
            TemplateEvalMode::Json
        } else {
            TemplateEvalMode::Text
        };
    }

    if fmt.as_deref() == Some("json") {
        return TemplateEvalMode::Json;
    }

    let trimmed = template.trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        TemplateEvalMode::Json
    } else {
        TemplateEvalMode::Text
    }
}

fn is_valid_asset_ref(body: &str) -> bool {
    let trimmed = body.trim();
    let Some(rest) = trimmed.strip_prefix("asset:") else {
        return false;
    };
    if rest.is_empty() || rest.len() > 128 {
        return false;
    }
    let mut chars = rest.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-'))
}

fn is_json_directive_key(key: &str) -> bool {
    matches!(
        key,
        "$set" | "$if" | "$then" | "$else" | "$switch" | "$default" | "$raw"
    )
}

fn is_repeat_directive_head(head: &str) -> bool {
    let t = head.trim();
    if !(t.starts_with("${") && t.ends_with('}')) {
        return false;
    }
    let inner = t[2..t.len() - 1].trim_start();
    let Some(rest) = inner.strip_prefix("repeat") else {
        return false;
    };
    rest.trim_start().starts_with('(')
}

fn json_value_has_directive(val: &Value) -> bool {
    match val {
        Value::Object(map) => map
            .iter()
            .any(|(k, v)| is_json_directive_key(k) || json_value_has_directive(v)),
        Value::Array(items) => {
            if let Some(Value::String(head)) = items.first() {
                if is_repeat_directive_head(head) {
                    return true;
                }
            }
            items.iter().any(json_value_has_directive)
        }
        _ => false,
    }
}

fn find_json_only_directive_pos(template: &str) -> Option<(usize, usize)> {
    let trimmed = template.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if !(trimmed.starts_with('{') || trimmed.starts_with('[')) {
        return None;
    }

    if let Ok(parsed) = serde_json::from_str::<Value>(template) {
        if !json_value_has_directive(&parsed) {
            return None;
        }
    }

    enum Container {
        Object,
        Array { at_first_elem: bool },
    }

    let chars: Vec<char> = template.chars().collect();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;
    let mut stack: Vec<Container> = Vec::new();

    let advance = |ch: char, line: &mut usize, col: &mut usize| {
        if ch == '\n' {
            *line += 1;
            *col = 1;
        } else {
            *col += ch.len_utf16();
        }
    };

    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            advance(ch, &mut line, &mut col);
            i += 1;
            continue;
        }

        match ch {
            '{' => {
                if let Some(Container::Array { at_first_elem }) = stack.last_mut() {
                    *at_first_elem = false;
                }
                stack.push(Container::Object);
                advance(ch, &mut line, &mut col);
                i += 1;
            }
            '}' => {
                stack.pop();
                advance(ch, &mut line, &mut col);
                i += 1;
            }
            '[' => {
                if let Some(Container::Array { at_first_elem }) = stack.last_mut() {
                    *at_first_elem = false;
                }
                stack.push(Container::Array {
                    at_first_elem: true,
                });
                advance(ch, &mut line, &mut col);
                i += 1;
            }
            ']' => {
                stack.pop();
                advance(ch, &mut line, &mut col);
                i += 1;
            }
            ',' => {
                if let Some(Container::Array { at_first_elem }) = stack.last_mut() {
                    *at_first_elem = false;
                }
                advance(ch, &mut line, &mut col);
                i += 1;
            }
            '"' => {
                let start_line = line;
                let start_col = col;
                let mut j = i + 1;
                let mut raw_str = String::new();
                let mut escaped = false;
                let mut closed = false;
                advance('"', &mut line, &mut col);
                while j < chars.len() {
                    let c = chars[j];
                    advance(c, &mut line, &mut col);
                    if escaped {
                        raw_str.push(c);
                        escaped = false;
                    } else if c == '\\' {
                        raw_str.push(c);
                        escaped = true;
                    } else if c == '"' {
                        closed = true;
                        break;
                    } else {
                        raw_str.push(c);
                    }
                    j += 1;
                }
                if !closed {
                    break;
                }
                let decoded =
                    serde_json::from_str::<String>(&format!("\"{raw_str}\"")).unwrap_or(raw_str);
                let mut k = j + 1;
                while k < chars.len() && chars[k].is_whitespace() {
                    k += 1;
                }
                let followed_by_colon = k < chars.len() && chars[k] == ':';
                if followed_by_colon && is_json_directive_key(&decoded) {
                    return Some((start_line, start_col));
                }
                if let Some(Container::Array { at_first_elem }) = stack.last_mut() {
                    if *at_first_elem && is_repeat_directive_head(&decoded) {
                        return Some((start_line, start_col));
                    }
                    *at_first_elem = false;
                }
                i = j + 1;
            }
            _ => {
                if let Some(Container::Array { at_first_elem }) = stack.last_mut() {
                    *at_first_elem = false;
                }
                advance(ch, &mut line, &mut col);
                i += 1;
            }
        }
    }

    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TextExprSpan {
    expr: String,
    line: usize,
    column: usize,
    end_line: usize,
    end_column: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TextScanError {
    code: &'static str,
    message: &'static str,
    message_en: &'static str,
    line: usize,
    column: usize,
    end_line: usize,
    end_column: usize,
}

fn scan_text_expressions_with_spans(input: &str) -> Result<Vec<TextExprSpan>, TextScanError> {
    let bytes = input.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;

    while i < bytes.len() {
        if bytes[i] == b'$' {
            let mut run_end = i + 1;
            while run_end < bytes.len() && bytes[run_end] == b'$' {
                run_end += 1;
            }
            let dollar_count = run_end - i;

            if bytes.get(run_end) == Some(&b'{') {
                if dollar_count % 2 == 1 {
                    let start_line = line;
                    let start_col = col + dollar_count - 1;
                    let open_brace_idx = run_end;
                    let mut pos = open_brace_idx + 1;
                    let mut cur_line = line;
                    let mut cur_col = col + dollar_count + 1;
                    let mut depth = 1usize;
                    let mut in_quote: Option<u8> = None;
                    let mut escaped = false;
                    let mut closed_at: Option<usize> = None;

                    while pos < bytes.len() {
                        let b = bytes[pos];
                        if b < 0x80 {
                            if let Some(quote) = in_quote {
                                if escaped {
                                    escaped = false;
                                } else if b == b'\\' {
                                    escaped = true;
                                } else if b == quote {
                                    in_quote = None;
                                }
                            } else if b == b'\'' || b == b'"' {
                                in_quote = Some(b);
                            } else if b == b'{' {
                                depth += 1;
                            } else if b == b'}' {
                                depth -= 1;
                                if depth == 0 {
                                    closed_at = Some(pos);
                                    break;
                                }
                            }
                            if b == b'\n' {
                                cur_line += 1;
                                cur_col = 1;
                            } else {
                                cur_col += 1;
                            }
                            pos += 1;
                        } else {
                            let ch = input[pos..]
                                .chars()
                                .next()
                                .expect("pos < bytes.len() guarantees valid char");
                            cur_col += ch.len_utf16();
                            pos += ch.len_utf8();
                        }
                    }

                    let Some(close_idx) = closed_at else {
                        return Err(TextScanError {
                            code: "template.syntax_error",
                            message: "模板表达式缺少闭合的 `}`",
                            message_en: "Unclosed `${...}` template expression: missing closing `}`",
                            line: start_line,
                            column: start_col,
                            end_line: cur_line,
                            end_column: cur_col,
                        });
                    };

                    let end_line = cur_line;
                    let end_column = cur_col + 1;
                    let expr = &input[open_brace_idx + 1..close_idx];
                    if expr.trim().is_empty() {
                        return Err(TextScanError {
                            code: "template.syntax_error",
                            message: "模板表达式 `${}` 不能为空",
                            message_en: "Empty `${}` template expression",
                            line: start_line,
                            column: start_col,
                            end_line,
                            end_column,
                        });
                    }

                    spans.push(TextExprSpan {
                        expr: expr.to_owned(),
                        line: start_line,
                        column: start_col,
                        end_line,
                        end_column,
                    });
                    i = close_idx + 1;
                    line = end_line;
                    col = end_column;
                    continue;
                }

                col += dollar_count;
                i = run_end;
                continue;
            }

            col += dollar_count;
            i = run_end;
            continue;
        }

        let ch = input[i..]
            .chars()
            .next()
            .expect("i < bytes.len() guarantees valid char");
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += ch.len_utf16();
        }
        i += ch.len_utf8();
    }

    Ok(spans)
}

fn is_undefined_runtime_var(err: &simmock_template::BilingualError) -> bool {
    err.code == "template.undefined_variable"
        || err.en.contains("undefined")
        || err.zh.contains("未定义")
}

fn directives_require_json_messages() -> (&'static str, &'static str) {
    (
        "当前响应格式不是 JSON：JSON 指令（$if / $switch / $set / $raw）不会被解析，会原样输出。请把响应格式改回 JSON，或改用 ${A if 条件 else B} 表达式。",
        "The response format is not JSON: JSON directives ($if / $switch / $set / $raw) are not interpreted and will be emitted as-is. Switch the response format back to JSON, or use an ${A if condition else B} expression instead.",
    )
}

fn render_preview_template(
    engine: &mut simmock_template::TemplateEngine,
    prefer_json: bool,
    template_str: &str,
    expanded_ctx: &Value,
) -> Result<(Value, String, &'static str), simmock_template::BilingualError> {
    if prefer_json {
        match serde_json::from_str::<Value>(template_str) {
            Ok(parsed) => {
                let val = engine.render_json(&parsed, expanded_ctx)?;
                let text = serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string());
                return Ok((val, text, "json"));
            }
            Err(parse_err) => {
                if find_json_only_directive_pos(template_str).is_some() {
                    return Err(simmock_template::BilingualError::new(
                        "template.json_directive_invalid_json",
                        format!(
                            "模板含 JSON 指令（$set / $if / $switch / $raw / ${{repeat(...)}}），但 JSON 语法不合法（第 {} 行第 {} 列：{}）；请先修复 JSON 语法（例如将裸写的 ${{...}} 占位符用双引号包裹）",
                            parse_err.line(),
                            parse_err.column(),
                            parse_err
                        ),
                        format!(
                            "Template contains JSON directives ($set / $if / $switch / $raw / ${{repeat(...)}}), but JSON syntax is invalid (line {}, column {}: {}); fix the JSON syntax first (e.g. wrap bare ${{...}} placeholders in double quotes)",
                            parse_err.line(),
                            parse_err.column(),
                            parse_err
                        ),
                    ));
                }
            }
        }
    }
    let text = engine.render_text(template_str, expanded_ctx)?;
    Ok((Value::String(text.clone()), text, "text"))
}

fn invalid_asset_body_messages() -> (&'static str, &'static str) {
    (
        "资源格式正文必须是合法的资源引用（如 asset:123 或 asset:demo-key）",
        "Asset response body must be a valid asset reference (e.g. asset:123 or asset:demo-key)",
    )
}

/// `POST /api/template/preview` — renders a template expression/AST using `simmock-template` (JWT User).
pub async fn preview(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user()?;
    ctx.state
        .check_template_rate_limit(&format!("user:{}", user.user_id))?;

    let body: PreviewTemplateRequest = ctx.parse_json()?;
    let project_id = match body.project_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(parse_uuid_param(raw, "项目 ID", "project_id")?),
        None => None,
    };
    let api_id = match body.api_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(parse_uuid_param(raw, "接口 ID", "api_id")?),
        None => None,
    };

    let explicit_faker_locale = body
        .faker_locale
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if let Some(ref loc) = explicit_faker_locale {
        validate_max_chars(loc, 16, "Faker 语言区域", "faker_locale")?;
    }

    let eval_mode = resolve_template_eval_mode(
        body.format.as_deref(),
        body.mode.as_deref(),
        body.is_json,
        body.response_headers.as_ref(),
        &body.template,
    );

    if eval_mode == TemplateEvalMode::Asset {
        let resolved_locale = resolve_locale(explicit_faker_locale.as_deref()).locale.code.as_ref();
        let (content_type, preview_headers) =
            build_preview_response_headers("asset", body.response_headers.as_ref());
        let trimmed = body.template.trim();
        if trimmed.is_empty() {
            return Ok(json_response(
                StatusCode::OK,
                &json!({
                    "ok": true,
                    "valid": true,
                    "mode": "asset",
                    "rendered": "",
                    "rendered_text": "",
                    "output": "",
                    "faker_locale": resolved_locale,
                    "content_type": content_type,
                    "response_headers": preview_headers,
                    "errors": [],
                    "diagnostics": [],
                    "error": null
                }),
            ));
        }
        if is_valid_asset_ref(trimmed) {
            return Ok(json_response(
                StatusCode::OK,
                &json!({
                    "ok": true,
                    "valid": true,
                    "mode": "asset",
                    "rendered": trimmed,
                    "rendered_text": trimmed,
                    "output": trimmed,
                    "faker_locale": resolved_locale,
                    "content_type": content_type,
                    "response_headers": preview_headers,
                    "errors": [],
                    "diagnostics": [],
                    "error": null
                }),
            ));
        }
        let (msg_zh, msg_en) = invalid_asset_body_messages();
        let err_obj = json!({
            "code": "invalid_asset_body",
            "message": msg_zh,
            "message_en": msg_en,
            "path": "$"
        });
        return Ok(json_response(
            StatusCode::OK,
            &json!({
                "ok": false,
                "valid": false,
                "mode": "asset",
                "rendered": null,
                "rendered_text": "",
                "output": null,
                "faker_locale": resolved_locale,
                "errors": [err_obj],
                "diagnostics": [err_obj],
                "error": err_obj
            }),
        ));
    }

    if eval_mode == TemplateEvalMode::Text && find_json_only_directive_pos(&body.template).is_some()
    {
        let resolved_locale = resolve_locale(explicit_faker_locale.as_deref()).locale.code.as_ref();
        let (msg_zh, msg_en) = directives_require_json_messages();
        let err_obj = json!({
            "code": "directives_require_json_format",
            "message": msg_zh,
            "message_en": msg_en,
            "path": "$"
        });
        return Ok(json_response(
            StatusCode::OK,
            &json!({
                "ok": false,
                "valid": false,
                "mode": "text",
                "rendered": null,
                "rendered_text": "",
                "output": null,
                "faker_locale": resolved_locale,
                "errors": [err_obj],
                "diagnostics": [err_obj],
                "error": err_obj
            }),
        ));
    }

    let (env_vars, vars, secrets, project_faker_locale) =
        load_vars_context(ctx, &principal, project_id).await?;
    let requested_locale = explicit_faker_locale.or(project_faker_locale);
    let resolved_locale = resolve_locale(requested_locale.as_deref()).locale.code.as_ref();
    let api_protocol = lookup_api_protocol(&ctx.state.pool, project_id, api_id).await;
    let eval_ctx = build_ctx_value_with_protocol(
        body.request.as_ref(),
        &env_vars,
        &vars,
        api_protocol.as_deref(),
    );

    let prefer_json = eval_mode == TemplateEvalMode::Json;
    let outbound = Arc::clone(&ctx.state.outbound_policy);
    let template_str = body.template.clone();
    let engine_locale = resolved_locale.to_owned();
    let _permit = ctx.state.acquire_template_render_permit().await?;
    let render_res = tokio::task::spawn_blocking(move || {
        let mut engine = build_template_engine(Some(engine_locale.as_str()), outbound);
        let expanded_ctx =
            engine.expand_context_vars(&eval_ctx, simmock_template::VarExpandOptions::default())?;
        render_preview_template(&mut engine, prefer_json, &template_str, &expanded_ctx)
    })
    .await
    .map_err(|_| ServerError::internal_error())?;

    match render_res {
        Ok((mut rendered_val, mut rendered_text, eff_mode)) => {
            scrub_json_with_secret_values(&mut rendered_val, &secrets);
            rendered_text = scrub_text_with_secret_values(&rendered_text, &secrets);
            let (content_type, preview_headers) =
                build_preview_response_headers(eff_mode, body.response_headers.as_ref());
            Ok(json_response(
                StatusCode::OK,
                &json!({
                    "ok": true,
                    "valid": true,
                    "mode": eff_mode,
                    "rendered": rendered_val,
                    "rendered_text": rendered_text,
                    "output": rendered_text,
                    "faker_locale": resolved_locale,
                    "content_type": content_type,
                    "response_headers": preview_headers,
                    "errors": [],
                    "diagnostics": [],
                    "error": null
                }),
            ))
        }
        Err(err) => {
            let err_obj = json!({
                "code": err.code,
                "message": scrub_text_with_secret_values(&err.zh, &secrets),
                "message_en": scrub_text_with_secret_values(&err.en, &secrets),
                "path": null
            });
            Ok(json_response(
                StatusCode::OK,
                &json!({
                    "ok": false,
                    "valid": false,
                    "mode": if prefer_json { "json" } else { "text" },
                    "rendered": null,
                    "rendered_text": "",
                    "output": null,
                    "faker_locale": resolved_locale,
                    "errors": [err_obj],
                    "diagnostics": [err_obj],
                    "error": err_obj
                }),
            ))
        }
    }
}

#[derive(Debug, Deserialize)]
struct ValidateTemplateRequest {
    template: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    is_json: Option<bool>,
    #[serde(default)]
    response_headers: Option<Value>,
}

/// `POST /api/template/validate` — statically/syntactically validates a template (JWT User).
pub async fn validate(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user()?;
    ctx.state
        .check_template_rate_limit(&format!("user:{}", user.user_id))?;

    let body: ValidateTemplateRequest = ctx.parse_json()?;
    let eval_mode = resolve_template_eval_mode(
        body.format.as_deref(),
        body.mode.as_deref(),
        body.is_json,
        body.response_headers.as_ref(),
        &body.template,
    );

    let mut issues: Vec<Value> = Vec::new();
    let template_str = body.template.clone();
    let outbound = Arc::clone(&ctx.state.outbound_policy);

    match eval_mode {
        TemplateEvalMode::Asset => {
            if !template_str.trim().is_empty() && !is_valid_asset_ref(&template_str) {
                let (msg_zh, msg_en) = invalid_asset_body_messages();
                issues.push(json!({
                    "level": "error",
                    "code": "invalid_asset_body",
                    "message": msg_zh,
                    "message_en": msg_en,
                    "path": "$",
                    "line": 1,
                    "column": 1,
                }));
            }
            let ok = issues.is_empty();
            Ok(json_response(
                StatusCode::OK,
                &json!({
                    "ok": ok,
                    "valid": ok,
                    "mode": "asset",
                    "issues": issues
                }),
            ))
        }
        TemplateEvalMode::Text => {
            if let Some((line, column)) = find_json_only_directive_pos(&template_str) {
                let (msg_zh, msg_en) = directives_require_json_messages();
                issues.push(json!({
                    "level": "error",
                    "code": "directives_require_json_format",
                    "message": msg_zh,
                    "message_en": msg_en,
                    "path": "$",
                    "line": line,
                    "column": column,
                }));
            }

            match scan_text_expressions_with_spans(&template_str) {
                Err(scan_err) => {
                    issues.push(json!({
                        "level": "error",
                        "code": scan_err.code,
                        "message": scan_err.message,
                        "message_en": scan_err.message_en,
                        "path": null,
                        "line": scan_err.line,
                        "column": scan_err.column,
                        "end_line": scan_err.end_line,
                        "end_column": scan_err.end_column,
                    }));
                }
                Ok(spans) => {
                    if !spans.is_empty() {
                        let dry_ctx = build_ctx_value(None, &Map::new(), &BTreeMap::new());
                        let _permit = ctx.state.acquire_template_render_permit().await?;
                        let expr_issues = tokio::task::spawn_blocking(move || {
                            let mut engine = build_template_engine(None, outbound);
                            let mut out = Vec::new();
                            for span in spans {
                                let wrapped = format!("${{{}}}", span.expr);
                                if let Err(err) = engine.render_text(&wrapped, &dry_ctx) {
                                    if !is_undefined_runtime_var(&err) {
                                        out.push(json!({
                                            "level": "error",
                                            "code": err.code,
                                            "message": err.zh,
                                            "message_en": err.en,
                                            "path": null,
                                            "line": span.line,
                                            "column": span.column,
                                            "end_line": span.end_line,
                                            "end_column": span.end_column,
                                        }));
                                    }
                                }
                            }
                            out
                        })
                        .await
                        .map_err(|_| ServerError::internal_error())?;
                        issues.extend(expr_issues);
                    }
                }
            }

            let ok = issues.is_empty();
            Ok(json_response(
                StatusCode::OK,
                &json!({
                    "ok": ok,
                    "valid": ok,
                    "mode": "text",
                    "issues": issues
                }),
            ))
        }
        TemplateEvalMode::Json => {
            if !template_str.trim().is_empty() {
                if let Err(err) = serde_json::from_str::<Value>(&template_str) {
                    issues.push(json!({
                        "level": "error",
                        "code": "template.invalid_json",
                        "message": format!("JSON 语法错误：{err}"),
                        "message_en": format!("Invalid JSON syntax: {err}"),
                        "path": "$",
                        "line": err.line(),
                        "column": err.column(),
                    }));
                    return Ok(json_response(
                        StatusCode::OK,
                        &json!({
                            "ok": false,
                            "valid": false,
                            "mode": "json",
                            "issues": issues
                        }),
                    ));
                }
            }

            let dry_ctx = build_ctx_value(None, &Map::new(), &BTreeMap::new());
            let _permit = ctx.state.acquire_template_render_permit().await?;
            let eval_res = tokio::task::spawn_blocking(move || {
                let mut engine = build_template_engine(None, outbound);
                if let Ok(parsed) = serde_json::from_str::<Value>(&template_str) {
                    engine.render_json(&parsed, &dry_ctx).map(|_| ())
                } else {
                    engine.render_text(&template_str, &dry_ctx).map(|_| ())
                }
            })
            .await
            .map_err(|_| ServerError::internal_error())?;

            if let Err(err) = eval_res {
                if !is_undefined_runtime_var(&err) {
                    issues.push(json!({
                        "level": "error",
                        "code": err.code,
                        "message": err.zh,
                        "message_en": err.en,
                        "path": null,
                    }));
                }
            }

            let ok = issues.is_empty();
            Ok(json_response(
                StatusCode::OK,
                &json!({
                    "ok": ok,
                    "valid": ok,
                    "mode": "json",
                    "issues": issues
                }),
            ))
        }
    }
}

#[derive(Debug, Deserialize)]
struct JsonDuplicatesRequest {
    text: String,
}

#[derive(Debug, Serialize)]
struct DuplicateKeyHit {
    key: String,
    path: String,
    line: usize,
    column: usize,
}

fn scan_json_duplicate_keys(text: &str) -> Result<Vec<DuplicateKeyHit>, ()> {
    if serde_json::from_str::<Value>(text).is_err() {
        return Err(());
    }

    enum Frame {
        Object {
            path: String,
            seen: HashSet<String>,
            expect_key: bool,
        },
        Array {
            path: String,
            index: usize,
        },
    }

    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;
    let mut stack: Vec<Frame> = Vec::new();
    let mut hits: Vec<DuplicateKeyHit> = Vec::new();

    let advance = |ch: char, line: &mut usize, col: &mut usize| {
        if ch == '\n' {
            *line += 1;
            *col = 1;
        } else {
            *col += 1;
        }
    };

    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            advance(ch, &mut line, &mut col);
            i += 1;
            continue;
        }

        match ch {
            '{' => {
                let child_path = match stack.last_mut() {
                    Some(Frame::Array { path, index }) => format!("{path}[{index}]"),
                    Some(Frame::Object { path, .. }) => path.clone(),
                    None => "$".to_string(),
                };
                stack.push(Frame::Object {
                    path: child_path,
                    seen: HashSet::new(),
                    expect_key: true,
                });
                advance(ch, &mut line, &mut col);
                i += 1;
            }
            '}' => {
                stack.pop();
                if let Some(Frame::Object { expect_key, .. }) = stack.last_mut() {
                    *expect_key = false;
                }
                advance(ch, &mut line, &mut col);
                i += 1;
            }
            '[' => {
                let child_path = match stack.last() {
                    Some(Frame::Array { path, index }) => format!("{path}[{index}]"),
                    Some(Frame::Object { path, .. }) => path.clone(),
                    None => "$".to_string(),
                };
                stack.push(Frame::Array {
                    path: child_path,
                    index: 0,
                });
                advance(ch, &mut line, &mut col);
                i += 1;
            }
            ']' => {
                stack.pop();
                if let Some(Frame::Object { expect_key, .. }) = stack.last_mut() {
                    *expect_key = false;
                }
                advance(ch, &mut line, &mut col);
                i += 1;
            }
            ',' => {
                match stack.last_mut() {
                    Some(Frame::Object { expect_key, .. }) => *expect_key = true,
                    Some(Frame::Array { index, .. }) => *index += 1,
                    None => {}
                }
                advance(ch, &mut line, &mut col);
                i += 1;
            }
            ':' => {
                if let Some(Frame::Object { expect_key, .. }) = stack.last_mut() {
                    *expect_key = false;
                }
                advance(ch, &mut line, &mut col);
                i += 1;
            }
            '"' => {
                let start_line = line;
                let start_col = col;
                let mut j = i + 1;
                let mut raw_str = String::new();
                let mut escaped = false;
                advance('"', &mut line, &mut col);
                while j < chars.len() {
                    let c = chars[j];
                    advance(c, &mut line, &mut col);
                    if escaped {
                        raw_str.push(c);
                        escaped = false;
                    } else if c == '\\' {
                        raw_str.push(c);
                        escaped = true;
                    } else if c == '"' {
                        break;
                    } else {
                        raw_str.push(c);
                    }
                    j += 1;
                }
                let decoded = serde_json::from_str::<String>(&format!("\"{raw_str}\""))
                    .unwrap_or(raw_str);
                if let Some(Frame::Object {
                    path,
                    seen,
                    expect_key,
                }) = stack.last_mut()
                {
                    if *expect_key {
                        let key_path = if decoded
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '_')
                            && !decoded.is_empty()
                        {
                            format!("{path}.{decoded}")
                        } else {
                            format!("{path}[\"{decoded}\"]")
                        };
                        if !seen.insert(decoded.clone()) {
                            hits.push(DuplicateKeyHit {
                                key: decoded,
                                path: key_path,
                                line: start_line,
                                column: start_col,
                            });
                        }
                    }
                }
                i = j + 1;
            }
            _ => {
                advance(ch, &mut line, &mut col);
                i += 1;
            }
        }
    }

    Ok(hits)
}

/// `POST /api/template/json-duplicates` — detects duplicate object keys in raw JSON text (JWT User).
pub async fn json_duplicates(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = principal.require_user()?;

    let body: JsonDuplicatesRequest = ctx.parse_json()?;
    match scan_json_duplicate_keys(&body.text) {
        Ok(duplicates) => Ok(json_response(
            StatusCode::OK,
            &json!({
                "valid": true,
                "duplicates": duplicates
            }),
        )),
        Err(()) => Ok(json_response(
            StatusCode::OK,
            &json!({
                "valid": false,
                "duplicates": []
            }),
        )),
    }
}

#[derive(Debug, Deserialize)]
struct TryExpressionRequest {
    expression: String,
    #[serde(default)]
    request: Option<RequestCtxInput>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    api_id: Option<String>,
}

fn json_type_label(val: &Value) -> &'static str {
    match val {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// `POST /api/template/try` — evaluates a single `${...}` expression (JWT User).
pub async fn try_expression(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user()?;
    ctx.state
        .check_template_rate_limit(&format!("user:{}", user.user_id))?;

    let body: TryExpressionRequest = ctx.parse_json()?;
    let project_id = match body.project_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(parse_uuid_param(raw, "项目 ID", "project_id")?),
        None => None,
    };
    let api_id = match body.api_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(parse_uuid_param(raw, "接口 ID", "api_id")?),
        None => None,
    };

    let (env_vars, vars, secrets, faker_locale) =
        load_vars_context(ctx, &principal, project_id).await?;
    let api_protocol = lookup_api_protocol(&ctx.state.pool, project_id, api_id).await;
    let eval_ctx = build_ctx_value_with_protocol(
        body.request.as_ref(),
        &env_vars,
        &vars,
        api_protocol.as_deref(),
    );
    let expr = body.expression.clone();
    let outbound = Arc::clone(&ctx.state.outbound_policy);

    let _permit = ctx.state.acquire_template_render_permit().await?;
    let res = tokio::task::spawn_blocking(move || {
        let mut engine = build_template_engine(faker_locale.as_deref(), outbound);
        engine.render_string(&expr, &eval_ctx)
    })
    .await
    .map_err(|_| ServerError::internal_error())?;

    match res {
        Ok(mut val) => {
            scrub_json_with_secret_values(&mut val, &secrets);
            let rendered = match &val {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            Ok(json_response(
                StatusCode::OK,
                &json!({
                    "ok": true,
                    "value": val,
                    "rendered": rendered,
                    "type": json_type_label(&val),
                    "error": null
                }),
            ))
        }
        Err(err) => {
            let msg_zh = scrub_text_with_secret_values(&err.zh, &secrets);
            let msg_en = scrub_text_with_secret_values(&err.en, &secrets);
            Ok(json_response(
                StatusCode::OK,
                &json!({
                    "ok": false,
                    "value": null,
                    "rendered": "",
                    "type": null,
                    "error": {
                        "code": err.code,
                        "message": msg_zh,
                        "message_en": msg_en,
                        "path": null
                    }
                }),
            ))
        }
    }
}

#[derive(Debug, Deserialize)]
struct ResolveVarItemInput {
    key: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    kind: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ResolveVarsRequest {
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    api_id: Option<String>,
    #[serde(default)]
    items: Vec<ResolveVarItemInput>,
}

/// `POST /api/template/resolve-vars` — resolves batch form field variable placeholders (JWT User).
pub async fn resolve_vars(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    const MAX_RESOLVE_VARS_ITEMS: usize = 100;
    let principal = ctx.authenticate().await?;
    let user = principal.require_user()?;
    ctx.state
        .check_template_rate_limit(&format!("user:{}", user.user_id))?;

    let body: ResolveVarsRequest = ctx.parse_json()?;
    if body.items.len() > MAX_RESOLVE_VARS_ITEMS {
        return Err(ServerError::validation_failed(
            format!("单次解析变量数量超出上限（最多 {MAX_RESOLVE_VARS_ITEMS} 项）"),
            format!("`items` count exceeds maximum limit of {MAX_RESOLVE_VARS_ITEMS}"),
        ));
    }
    let project_id = match body.project_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(parse_uuid_param(raw, "项目 ID", "project_id")?),
        None => None,
    };
    let _api_id = match body.api_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(parse_uuid_param(raw, "接口 ID", "api_id")?),
        None => None,
    };

    let (env_vars, vars, secrets, faker_locale) =
        load_vars_context(ctx, &principal, project_id).await?;
    let eval_ctx = build_ctx_value(None, &env_vars, &vars);
    let outbound = Arc::clone(&ctx.state.outbound_policy);
    let items_input = body.items;

    let _permit = ctx.state.acquire_template_render_permit().await?;
    let results = tokio::task::spawn_blocking(move || {
        let mut engine = build_template_engine(faker_locale.as_deref(), outbound);
        let (expanded_ctx, expand_err) = match engine
            .expand_context_vars(&eval_ctx, simmock_template::VarExpandOptions::default())
        {
            Ok(c) => (c, None),
            Err(err) => (eval_ctx, Some(err)),
        };
        let mut out = Vec::with_capacity(items_input.len());
        for item in items_input {
            if let Some(ref err) = expand_err {
                let msg = scrub_text_with_secret_values(&err.en, &secrets);
                out.push(json!({
                    "key": item.key,
                    "text": null,
                    "value": null,
                    "missing": [],
                    "bad_expr": [msg],
                    "truncated": false
                }));
                continue;
            }
            let source_text = item.text.or(item.value).unwrap_or_default();
            let is_json_kind = item.kind.as_deref() == Some("json");
            let render_attempt = if is_json_kind {
                if let Ok(parsed) = serde_json::from_str::<Value>(&source_text) {
                    engine
                        .render_json(&parsed, &expanded_ctx)
                        .map(|v| serde_json::to_string(&v).unwrap_or_else(|_| v.to_string()))
                } else {
                    engine.render_text(&source_text, &expanded_ctx)
                }
            } else {
                engine.render_text(&source_text, &expanded_ctx)
            };

            match render_attempt {
                Ok(rendered) => {
                    let safe = scrub_text_with_secret_values(&rendered, &secrets);
                    out.push(json!({
                        "key": item.key,
                        "text": safe,
                        "value": safe,
                        "missing": [],
                        "bad_expr": [],
                        "truncated": false
                    }));
                }
                Err(err) => {
                    let is_undef = err.code == "template.undefined_variable"
                        || err.en.contains("undefined")
                        || err.zh.contains("未定义");
                    let msg = scrub_text_with_secret_values(&err.en, &secrets);
                    out.push(json!({
                        "key": item.key,
                        "text": null,
                        "value": null,
                        "missing": if is_undef { vec![msg.clone()] } else { vec![] },
                        "bad_expr": if is_undef { vec![] } else { vec![msg] },
                        "truncated": false
                    }));
                }
            }
        }
        out
    })
    .await
    .map_err(|_| ServerError::internal_error())?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "items": results,
            "results": results
        }),
    ))
}

/// `GET /api/template/faker/locales` — lists all 12 embedded `simmock-faker` locales (JWT User).
pub async fn faker_locales(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = principal.require_user()?;

    let locales: Vec<Value> = EMBEDDED_LOCALES
        .iter()
        .map(|loc| {
            json!({
                "code": loc.code,
                "short": loc.short_code,
                "short_code": loc.short_code,
                "label": loc.display_name_zh,
                "label_en": loc.display_name_en,
                "native": loc.display_name_zh,
                "deprecated": "",
                "deprecated_en": "",
                "is_default": loc.is_default
            })
        })
        .collect();

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "default": DEFAULT_LOCALE_CODE,
            "locales": locales
        }),
    ))
}

pub(crate) fn collect_template_function_catalog(category_filter: Option<&str>) -> Vec<Value> {
    let builtin = builtin_function_catalog();
    let faker = method_catalog();
    let mut functions = Vec::with_capacity(builtin.len() + faker.len());

    for doc in builtin {
        if category_filter.is_some_and(|c| !doc.category.eq_ignore_ascii_case(c)) {
            continue;
        }
        let example = match doc.default_args {
            Some(args) if !args.is_empty() => format!("${{{}({})}}", doc.name, args),
            _ if doc.signature.contains('(') => format!("${{{}()}}", doc.name),
            _ => format!("${{{}}}", doc.signature),
        };
        functions.push(json!({
            "name": doc.name,
            "signature": doc.signature,
            "default_args": doc.default_args,
            "category": doc.category,
            "description": doc.description_zh,
            "description_en": doc.description_en,
            "example": example,
            "returns": "any",
            "kind": "expr"
        }));
    }

    if category_filter.is_none_or(|c| c.eq_ignore_ascii_case("faker")) {
        for doc in faker {
            let (description, description_en) = if doc.cn_only {
                (
                    format!("{}（仅 zh_CN 语种）", doc.description_zh),
                    format!("{} (zh_CN only)", doc.description_en),
                )
            } else {
                (
                    doc.description_zh.to_string(),
                    doc.description_en.to_string(),
                )
            };
            functions.push(json!({
                "name": format!("faker.{}", doc.name),
                "signature": format!("faker.{}", doc.signature),
                "category": "faker",
                "cn_only": doc.cn_only,
                "description": description,
                "description_en": description_en,
                "example": format!("${{faker.{}}}", doc.signature),
                "returns": "str",
                "kind": "expr"
            }));
        }
    }

    functions
}

/// `GET /api/template/functions` — returns built-in template function + Faker method catalog (JWT User).
pub async fn functions(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = principal.require_user()?;

    let category_filter = ctx
        .query_param("category")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let categories = json!([
        { "key": "random", "label": "随机生成", "label_en": "Random" },
        { "key": "id", "label": "唯一标识", "label_en": "Identifiers" },
        { "key": "time", "label": "日期时间", "label_en": "Time & Date" },
        { "key": "encode", "label": "编码摘要", "label_en": "Encode & Hash" },
        { "key": "utils", "label": "实用工具", "label_en": "Utilities" },
        { "key": "http", "label": "HTTP 调用", "label_en": "HTTP Calls" },
        { "key": "faker", "label": "Faker 假数据", "label_en": "Faker" }
    ]);

    let functions = collect_template_function_catalog(category_filter.as_deref());

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "categories": categories,
            "functions": functions
        }),
    ))
}

fn markdown_response(body: String) -> Result<Response<Full<Bytes>>, ServerError> {
    Response::builder()
        .status(StatusCode::OK)
        .header(http::header::CONTENT_TYPE, "text/markdown; charset=utf-8")
        .header(http::header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(http::header::CACHE_CONTROL, "public, max-age=300")
        .body(Full::new(Bytes::from(body)))
        .map_err(|_| ServerError::internal_error())
}

/// `GET /llms.txt` — serves compact external LLM index if enabled.
pub async fn llms_txt(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    if !ctx.state.config.public_llms_txt {
        return Err(ServerError::not_found(
            "外部 LLM 规范文档已关闭",
            "Public LLM documentation endpoint is disabled",
        ));
    }
    markdown_response(guide::render_llms_txt())
}

/// `GET /llms-full.txt` — serves full external LLM guide with live core catalog if enabled.
pub async fn llms_full_txt(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    if !ctx.state.config.public_llms_txt {
        return Err(ServerError::not_found(
            "外部 LLM 规范文档已关闭",
            "Public LLM documentation endpoint is disabled",
        ));
    }
    markdown_response(guide::render_llms_full_txt())
}

/// `GET /llms/guides/{filename}` — serves whitelisted universal AI guide cards if enabled.
pub async fn llms_guide_card(
    ctx: &RequestContext,
    filename: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    if !ctx.state.config.public_llms_txt {
        return Err(ServerError::not_found(
            "外部 LLM 规范文档已关闭",
            "Public LLM documentation endpoint is disabled",
        ));
    }
    let Some(content) = guide::public_llms_guide_by_filename(filename) else {
        return Err(ServerError::not_found(
            "请求外部 LLM 规范卡不存在",
            "Requested external LLM guide card not found",
        ));
    };
    markdown_response(content.to_string())
}

/// `GET /api/template/manual` — serves localized user manual markdown (JWT User).
pub async fn manual(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = principal.require_user()?;

    let lang = ctx
        .query_param("lang")
        .or_else(|| {
            ctx.headers
                .get("accept-language")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        })
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let is_en = lang.starts_with("en");

    let zh_candidates = [
        Path::new("/app/docs/user-manual.md").to_path_buf(),
        Path::new("docs/user-manual.md").to_path_buf(),
        Path::new("../docs/user-manual.md").to_path_buf(),
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/user-manual.md"),
    ];
    let en_candidates = [
        Path::new("/app/docs/user-manual.en.md").to_path_buf(),
        Path::new("docs/user-manual.en.md").to_path_buf(),
        Path::new("../docs/user-manual.en.md").to_path_buf(),
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/user-manual.en.md"),
    ];

    let content = if is_en {
        en_candidates
            .iter()
            .chain(zh_candidates.iter())
            .find_map(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_else(|| {
                "# SimMock User Manual\n\nSupports `${...}` template expressions, `${faker.*}` 12 locales, and `$set`/`$if`/`$switch`/`$raw` JSON AST directives.".to_string()
            })
    } else {
        zh_candidates
            .iter()
            .find_map(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_else(|| {
                "# SimMock 用户手册\n\n支持 `${...}` 模板表达式、`${faker.*}` 12 语种假数据与 `$set`/`$if`/`$switch`/`$raw` JSON AST 指令。".to_string()
            })
    };

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "format": "markdown",
            "lang": if is_en { "en" } else { "zh" },
            "content": content
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_ctx_value_includes_graphql_namespace_for_preview() {
        let vars = BTreeMap::new();
        let req = RequestCtxInput {
            method: Some("POST".to_owned()),
            path: Some("/graphql".to_owned()),
            body: Some(Value::String(
                r#"{"query":"query GetUser($id: ID!) { user(id: $id) { id } }","operationName":"GetUser","variables":{"id":"42"}}"#.to_owned(),
            )),
            ..RequestCtxInput::default()
        };
        let ctx = build_ctx_value(Some(&req), &Map::new(), &vars);
        assert_eq!(ctx["graphql"]["operationName"], json!("GetUser"));
        assert_eq!(ctx["graphql"]["operation_name"], json!("GetUser"));
        assert_eq!(ctx["graphql"]["variables"]["id"], json!("42"));
        assert!(ctx["graphql"]["query"].as_str().unwrap().contains("GetUser"));

        // GraphQL GET：query params 里的 query/operationName/variables 同样进入 graphql 上下文
        let req_get = RequestCtxInput {
            method: Some("GET".to_owned()),
            path: Some("/graphql".to_owned()),
            query: Some(json!({
                "query": "query ListOrders { orders { id } }",
                "operationName": "ListOrders",
            })),
            ..RequestCtxInput::default()
        };
        let ctx_get = build_ctx_value(Some(&req_get), &Map::new(), &vars);
        assert_eq!(ctx_get["graphql"]["operationName"], json!("ListOrders"));
        assert!(ctx_get["graphql"]["query"].as_str().unwrap().contains("ListOrders"));

        // 从 query 文本推断 operationName（与真实网关一致）
        let req_inferred = RequestCtxInput {
            method: Some("POST".to_owned()),
            path: Some("/graphql".to_owned()),
            body: Some(Value::String(
                r#"{"query":"query GetUser { hello }","variables":{"id":"42"}}"#.to_owned(),
            )),
            ..RequestCtxInput::default()
        };
        let ctx_inferred = build_ctx_value(Some(&req_inferred), &Map::new(), &vars);
        assert_eq!(ctx_inferred["graphql"]["operationName"], json!("GetUser"));
        assert_eq!(ctx_inferred["graphql"]["variables"]["id"], json!("42"));

        // 普通 HTTP `?query=shoes` 不应注入 graphql 命名空间
        let req_http = RequestCtxInput {
            method: Some("GET".to_owned()),
            path: Some("/search".to_owned()),
            protocol: Some("http".to_owned()),
            query: Some(json!({ "query": "shoes" })),
            ..RequestCtxInput::default()
        };
        let ctx_http = build_ctx_value(Some(&req_http), &Map::new(), &vars);
        assert!(ctx_http.get("graphql").is_none());
    }

    #[test]
    fn build_ctx_value_handles_json_raw_urlencoded_none_and_client_ip() {
        let vars = BTreeMap::new();

        // 1. JSON string body + client_ip + path_params
        let req_json = RequestCtxInput {
            method: Some("POST".to_owned()),
            path: Some("/orders/42".to_owned()),
            path_params: Some(json!({ "id": "42" })),
            body: Some(Value::String(r#"{"sku":"A1","qty":3}"#.to_owned())),
            client_ip: Some(" 203.0.113.5 ".to_owned()),
            ..RequestCtxInput::default()
        };
        let ctx_json = build_ctx_value(Some(&req_json), &Map::new(), &vars);
        assert_eq!(ctx_json["request"]["body"], json!({"sku": "A1", "qty": 3}));
        assert_eq!(ctx_json["request"]["raw_body"], json!(r#"{"sku":"A1","qty":3}"#));
        assert_eq!(ctx_json["request"]["client_ip"], json!("203.0.113.5"));
        assert_eq!(ctx_json["request"]["path_params"]["id"], json!("42"));

        // 2. Structured JSON object body
        let req_obj = RequestCtxInput {
            body: Some(json!({ "ok": true })),
            ..RequestCtxInput::default()
        };
        let ctx_obj = build_ctx_value(Some(&req_obj), &Map::new(), &vars);
        assert_eq!(ctx_obj["request"]["body"], json!({ "ok": true }));
        assert_eq!(ctx_obj["request"]["raw_body"], json!(r#"{"ok":true}"#));

        // 3. Non-JSON raw body
        let req_raw = RequestCtxInput {
            body: Some(Value::String("<ping/>".to_owned())),
            ..RequestCtxInput::default()
        };
        let ctx_raw = build_ctx_value(Some(&req_raw), &Map::new(), &vars);
        assert_eq!(ctx_raw["request"]["body"], json!("<ping/>"));
        assert_eq!(ctx_raw["request"]["raw_body"], json!("<ping/>"));
        assert_eq!(ctx_raw["request"]["client_ip"], json!(""));

        // 4. Urlencoded body_rows (disabled rows excluded)
        let req_form = RequestCtxInput {
            body_format: Some("urlencoded".to_owned()),
            body_rows: Some(vec![
                BodyRowInput {
                    key: "user".to_owned(),
                    value: "alice".to_owned(),
                    enabled: Some(true),
                },
                BodyRowInput {
                    key: "skip".to_owned(),
                    value: "ignored".to_owned(),
                    enabled: Some(false),
                },
            ]),
            ..RequestCtxInput::default()
        };
        let ctx_form = build_ctx_value(Some(&req_form), &Map::new(), &vars);
        assert_eq!(ctx_form["request"]["form"], json!({ "user": "alice" }));
        assert_eq!(ctx_form["request"]["raw_body"], json!("user=alice"));
        assert_eq!(ctx_form["request"]["body"], json!("user=alice"));

        // 5. body_format = "none" clears stale body
        let req_none = RequestCtxInput {
            body_format: Some("none".to_owned()),
            body: Some(Value::String(r#"{"stale":1}"#.to_owned())),
            ..RequestCtxInput::default()
        };
        let ctx_none = build_ctx_value(Some(&req_none), &Map::new(), &vars);
        assert_eq!(ctx_none["request"]["body"], Value::Null);
        assert_eq!(ctx_none["request"]["raw_body"], json!(""));
    }

    fn validate_template_static(
        template: &str,
        format: Option<&str>,
        mode: Option<&str>,
        is_json: Option<bool>,
        response_headers: Option<&Value>,
    ) -> (TemplateEvalMode, Vec<Value>) {
        let eval_mode = resolve_template_eval_mode(format, mode, is_json, response_headers, template);
        let outbound: Arc<dyn simmock_template::OutboundPolicy> =
            Arc::new(crate::settings_registry::DynamicServerOutboundPolicy::new());
        let mut issues = Vec::new();
        match eval_mode {
            TemplateEvalMode::Asset => {
                if !template.trim().is_empty() && !is_valid_asset_ref(template) {
                    let (msg_zh, msg_en) = invalid_asset_body_messages();
                    issues.push(json!({
                        "level": "error",
                        "code": "invalid_asset_body",
                        "message": msg_zh,
                        "message_en": msg_en,
                        "path": "$",
                        "line": 1,
                        "column": 1,
                    }));
                }
            }
            TemplateEvalMode::Text => {
                if let Some((line, column)) = find_json_only_directive_pos(template) {
                    let (msg_zh, msg_en) = directives_require_json_messages();
                    issues.push(json!({
                        "level": "error",
                        "code": "directives_require_json_format",
                        "message": msg_zh,
                        "message_en": msg_en,
                        "path": "$",
                        "line": line,
                        "column": column,
                    }));
                }
                match scan_text_expressions_with_spans(template) {
                    Err(scan_err) => {
                        issues.push(json!({
                            "level": "error",
                            "code": scan_err.code,
                            "message": scan_err.message,
                            "message_en": scan_err.message_en,
                            "path": null,
                            "line": scan_err.line,
                            "column": scan_err.column,
                            "end_line": scan_err.end_line,
                            "end_column": scan_err.end_column,
                        }));
                    }
                    Ok(spans) => {
                        if !spans.is_empty() {
                            let dry_ctx = build_ctx_value(None, &Map::new(), &BTreeMap::new());
                            let mut engine = build_template_engine(None, outbound);
                            for span in spans {
                                let wrapped = format!("${{{}}}", span.expr);
                                if let Err(err) = engine.render_text(&wrapped, &dry_ctx) {
                                    if !is_undefined_runtime_var(&err) {
                                        issues.push(json!({
                                            "level": "error",
                                            "code": err.code,
                                            "message": err.zh,
                                            "message_en": err.en,
                                            "path": null,
                                            "line": span.line,
                                            "column": span.column,
                                            "end_line": span.end_line,
                                            "end_column": span.end_column,
                                        }));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            TemplateEvalMode::Json => {
                if !template.trim().is_empty() {
                    if let Err(err) = serde_json::from_str::<Value>(template) {
                        issues.push(json!({
                            "level": "error",
                            "code": "template.invalid_json",
                            "message": format!("JSON 语法错误：{err}"),
                            "message_en": format!("Invalid JSON syntax: {err}"),
                            "path": "$",
                            "line": err.line(),
                            "column": err.column(),
                        }));
                        return (eval_mode, issues);
                    }
                }
                let dry_ctx = build_ctx_value(None, &Map::new(), &BTreeMap::new());
                let mut engine = build_template_engine(None, outbound);
                let res = if let Ok(parsed) = serde_json::from_str::<Value>(template) {
                    engine.render_json(&parsed, &dry_ctx).map(|_| ())
                } else {
                    engine.render_text(template, &dry_ctx).map(|_| ())
                };
                if let Err(err) = res {
                    if !is_undefined_runtime_var(&err) {
                        issues.push(json!({
                            "level": "error",
                            "code": err.code,
                            "message": err.zh,
                            "message_en": err.en,
                            "path": null,
                        }));
                    }
                }
            }
        }
        (eval_mode, issues)
    }

    #[test]
    fn resolve_template_eval_mode_respects_format_headers_and_sniffing() {
        // Explicit non-JSON format overrides stale is_json=true
        assert_eq!(
            resolve_template_eval_mode(Some("text"), Some("auto"), Some(true), None, "{not json}"),
            TemplateEvalMode::Text
        );
        assert_eq!(
            resolve_template_eval_mode(Some("xml"), None, Some(true), None, "<ok/>"),
            TemplateEvalMode::Text
        );
        assert_eq!(
            resolve_template_eval_mode(Some("html"), None, Some(true), None, "<p>hi</p>"),
            TemplateEvalMode::Text
        );
        assert_eq!(
            resolve_template_eval_mode(Some("asset"), None, Some(true), None, "asset:123"),
            TemplateEvalMode::Asset
        );

        // format=json respects enabled Content-Type header, ignores disabled or dynamic headers
        let ct_text = json!({ "Content-Type": "text/plain; charset=utf-8" });
        assert_eq!(
            resolve_template_eval_mode(Some("json"), Some("auto"), Some(true), Some(&ct_text), "{}"),
            TemplateEvalMode::Text
        );
        let ct_disabled = json!({ "Content-Type": { "value": "text/plain", "enabled": false } });
        assert_eq!(
            resolve_template_eval_mode(Some("json"), Some("auto"), None, Some(&ct_disabled), "{}"),
            TemplateEvalMode::Json
        );
        let ct_dyn = json!({ "Content-Type": "${vars.global.ct}" });
        assert_eq!(
            resolve_template_eval_mode(Some("json"), Some("auto"), None, Some(&ct_dyn), "{}"),
            TemplateEvalMode::Json
        );
        let ct_problem_json = json!({ "content-type": "application/problem+json" });
        assert_eq!(
            resolve_template_eval_mode(Some("json"), Some("auto"), None, Some(&ct_problem_json), "{}"),
            TemplateEvalMode::Json
        );

        // Pure auto sniffing without format/mode/headers
        assert_eq!(
            resolve_template_eval_mode(None, Some("auto"), None, None, "  {\"a\":1}"),
            TemplateEvalMode::Json
        );
        assert_eq!(
            resolve_template_eval_mode(None, Some("auto"), None, None, "payment ok ${now_iso()}"),
            TemplateEvalMode::Text
        );
    }

    #[test]
    fn non_json_validation_handles_text_xml_html_asset_and_directives() {
        // 1. Plain text with expression and even braces does not trigger JSON syntax errors
        let (mode, issues) = validate_template_static(
            "payment ok ${now_iso()}",
            Some("text"),
            Some("auto"),
            Some(true),
            None,
        );
        assert_eq!(mode, TemplateEvalMode::Text);
        assert!(issues.is_empty(), "expected no issues, got: {issues:?}");

        let (_, brace_issues) =
            validate_template_static("{not json}", Some("text"), None, None, None);
        assert!(brace_issues.is_empty(), "got: {brace_issues:?}");

        // 2. XML / HTML with CSS braces and expressions
        let (_, xml_issues) = validate_template_static(
            "<resp><at>${now_iso()}</at></resp>",
            Some("xml"),
            None,
            None,
            None,
        );
        assert!(xml_issues.is_empty(), "got: {xml_issues:?}");

        let (_, html_issues) = validate_template_static(
            "<style>body { color: red; }</style><p>${now_iso()}</p>",
            Some("html"),
            None,
            None,
            None,
        );
        assert!(html_issues.is_empty(), "got: {html_issues:?}");

        // 3. Escaped $${...} is literal text
        let (_, esc_issues) =
            validate_template_static("$${unclosed", Some("text"), None, None, None);
        assert!(esc_issues.is_empty(), "got: {esc_issues:?}");

        // 4. Unclosed ${...} returns template.syntax_error with 1-based line/column
        let (_, unclosed_issues) =
            validate_template_static("payment ok ${now_iso(", Some("text"), None, None, None);
        assert_eq!(unclosed_issues.len(), 1, "got: {unclosed_issues:?}");
        assert_eq!(unclosed_issues[0]["code"], "template.syntax_error");
        assert_eq!(unclosed_issues[0]["line"], 1);
        assert_eq!(unclosed_issues[0]["column"], 12);

        // 5. Runtime undefined variable does not short-circuit subsequent bad expression
        //    Also verifies CJK column count uses char/UTF-16 positions, not UTF-8 byte length.
        let (_, multi_issues) = validate_template_static(
            "u=${request.query.name}\n支付 ${1 + }",
            Some("text"),
            None,
            None,
            None,
        );
        assert_eq!(multi_issues.len(), 1, "got: {multi_issues:?}");
        assert_eq!(multi_issues[0]["line"], 2);
        assert_eq!(multi_issues[0]["column"], 4);
        assert_eq!(multi_issues[0]["end_line"], 2);
        assert_eq!(multi_issues[0]["end_column"], 11);

        // 6. JSON-only directives in text/xml/html trigger directives_require_json_format
        for fmt in ["text", "xml", "html"] {
            let (_, dir_issues) = validate_template_static(
                "{\n  \"$if\": \"true\",\n  \"$then\": \"ok\"\n}",
                Some(fmt),
                None,
                None,
                None,
            );
            assert_eq!(dir_issues.len(), 1, "fmt={fmt} got: {dir_issues:?}");
            assert_eq!(dir_issues[0]["code"], "directives_require_json_format");
            assert_eq!(dir_issues[0]["line"], 2);
            assert_eq!(dir_issues[0]["column"], 3);
        }

        // 7. JSON Schema $schema key in text mode does not false-positive
        let (_, schema_issues) = validate_template_static(
            "{\"$schema\":\"https://example.com\"}",
            Some("text"),
            None,
            None,
            None,
        );
        assert!(schema_issues.is_empty(), "got: {schema_issues:?}");

        // 8. Asset validation
        let (asset_mode_empty, asset_empty) =
            validate_template_static("", Some("asset"), None, None, None);
        assert_eq!(asset_mode_empty, TemplateEvalMode::Asset);
        assert!(asset_empty.is_empty());

        let (_, asset_ok) =
            validate_template_static("  asset:logo-1  ", Some("asset"), None, None, None);
        assert!(asset_ok.is_empty());

        let (_, asset_bad) =
            validate_template_static("not-an-asset", Some("asset"), None, None, None);
        assert_eq!(asset_bad.len(), 1);
        assert_eq!(asset_bad[0]["code"], "invalid_asset_body");

        // 9. JSON mode still catches invalid JSON
        let (json_mode, json_bad) =
            validate_template_static("{\"a\": }", Some("json"), None, None, None);
        assert_eq!(json_mode, TemplateEvalMode::Json);
        assert_eq!(json_bad.len(), 1);
        assert_eq!(json_bad[0]["code"], "template.invalid_json");
    }

    #[test]
    fn build_preview_response_headers_derives_content_type_and_skips_disabled() {
        let (ct_json, h_json) = build_preview_response_headers("json", None);
        assert_eq!(ct_json, "application/json; charset=utf-8");
        assert_eq!(h_json.get("Content-Type").map(String::as_str), Some("application/json; charset=utf-8"));

        let (ct_text, _) = build_preview_response_headers("text", None);
        assert_eq!(ct_text, "text/plain; charset=utf-8");

        let (ct_asset, _) = build_preview_response_headers("asset", None);
        assert_eq!(ct_asset, "application/octet-stream");

        let custom = json!({
            "content-type": "application/vnd.demo+json",
            "X-Trace": { "value": "abc-123", "enabled": true },
            "X-Disabled": { "value": "skip-me", "enabled": false },
            "X-Blank": ""
        });
        let (ct_custom, h_custom) = build_preview_response_headers("json", Some(&custom));
        assert_eq!(ct_custom, "application/vnd.demo+json");
        assert_eq!(h_custom.get("content-type").map(String::as_str), Some("application/vnd.demo+json"));
        assert!(!h_custom.contains_key("Content-Type"));
        assert_eq!(h_custom.get("X-Trace").map(String::as_str), Some("abc-123"));
        assert!(!h_custom.contains_key("X-Disabled"));
    }

    #[test]
    fn explicit_faker_locale_controls_preview_rendering_and_cn_only_guard() {
        let outbound: Arc<dyn simmock_template::OutboundPolicy> =
            Arc::new(crate::settings_registry::DynamicServerOutboundPolicy::new());
        let ctx = json!({});

        let en_locale = resolve_locale(Some("en")).locale.code.as_ref();
        let mut en_engine = build_template_engine(Some(en_locale), Arc::clone(&outbound));
        let en_city = en_engine
            .render_text("${faker.city()}", &ctx)
            .expect("en city renders");
        assert!(
            en_city.is_ascii() && !en_city.is_empty(),
            "expected ASCII English city, got: {en_city}"
        );
        assert!(
            en_engine.render_text("${faker.mobile()}", &ctx).is_err(),
            "faker.mobile() must reject non-zh_CN locale"
        );

        let ja_locale = resolve_locale(Some("ja_JP")).locale.code.as_ref();
        let mut ja_engine = build_template_engine(Some(ja_locale), Arc::clone(&outbound));
        let ja_city = ja_engine
            .render_text("${faker.city()}", &ctx)
            .expect("ja_JP city renders");
        assert!(!ja_city.is_empty());

        let ja_tpl = json!({
            "items": [
                "${repeat(2)}",
                {
                    "id": "${loop.index1}",
                    "name": "${faker.name()}",
                    "mobile": "${faker.phone()}",
                    "city": "${faker.city()}"
                }
            ]
        });
        let ja_rendered = ja_engine
            .render_json(&ja_tpl, &ctx)
            .expect("ja_JP JSON AST renders");
        let ja_items = ja_rendered["items"].as_array().expect("items array");
        assert_eq!(ja_items.len(), 2);
        for item in ja_items {
            let mobile = item["mobile"].as_str().expect("mobile string");
            assert!(
                mobile.starts_with("090-")
                    || mobile.starts_with("080-")
                    || mobile.starts_with("070-"),
                "expected ja_JP mobile prefix, got: {mobile}"
            );
            let city = item["city"].as_str().expect("city string");
            assert!(!city.is_empty());
        }

        let zh_locale = resolve_locale(Some("zh_CN")).locale.code.as_ref();
        let mut zh_engine = build_template_engine(Some(zh_locale), outbound);
        let zh_city = zh_engine
            .render_text("${faker.city()}", &ctx)
            .expect("zh_CN city renders");
        assert!(
            !zh_city.is_ascii() && !zh_city.is_empty(),
            "expected Chinese city for zh_CN, got: {zh_city}"
        );
    }

    #[test]
    fn template_function_catalog_includes_builtin_and_faker_methods() {
        let all = collect_template_function_catalog(None);
        let expected_total = builtin_function_catalog().len() + method_catalog().len();
        assert_eq!(all.len(), expected_total);

        let mut seen = HashSet::new();
        for item in &all {
            let name = item["name"].as_str().expect("function name string");
            assert!(seen.insert(name.to_string()), "duplicate function name: {name}");
        }
        assert!(seen.contains("uuid"));
        assert!(seen.contains("random_int"));
        assert!(seen.contains("faker.name"));
        assert!(seen.contains("faker.id_card_cn"));

        let id_card = all
            .iter()
            .find(|item| item["name"] == "faker.id_card_cn")
            .expect("faker.id_card_cn present");
        assert_eq!(id_card["category"], "faker");
        assert_eq!(id_card["returns"], "str");
        assert_eq!(id_card["cn_only"], true);
        let faker_name = all
            .iter()
            .find(|item| item["name"] == "faker.name")
            .expect("faker.name present");
        assert_eq!(faker_name["cn_only"], false);
        let rand_int = all
            .iter()
            .find(|item| item["name"] == "random_int")
            .expect("random_int present");
        assert_eq!(rand_int["default_args"], "1, 100");
        assert_eq!(rand_int["example"], "${random_int(1, 100)}");
        assert!(id_card["description"]
            .as_str()
            .expect("description")
            .contains("zh_CN"));
        assert!(id_card["description_en"]
            .as_str()
            .expect("description_en")
            .contains("zh_CN"));

        let faker_only = collect_template_function_catalog(Some("faker"));
        assert_eq!(faker_only.len(), method_catalog().len());
        for item in &faker_only {
            assert_eq!(item["category"], "faker");
            assert!(item["name"]
                .as_str()
                .expect("faker name")
                .starts_with("faker."));
        }
    }

    #[test]
    fn preview_blocks_invalid_json_with_directives_and_keeps_plain_fallback() {
        let outbound: Arc<dyn simmock_template::OutboundPolicy> =
            Arc::new(crate::settings_registry::DynamicServerOutboundPolicy::new());
        let mut engine = build_template_engine(Some("zh_CN"), outbound);
        let ctx = build_ctx_value(None, &Map::new(), &BTreeMap::new());

        // 1. $set + unquoted ${uuid()} must fail with template.json_directive_invalid_json
        let set_unquoted = "{\n  \"$set\": {\"req_body\": \"${default(request.body, {})}\"},\n  \"code\": ${uuid()},\n  \"no\": \"${req_body.get('no', 'RK1')}\"\n}";
        let err = render_preview_template(&mut engine, true, set_unquoted, &ctx)
            .expect_err("$set with unquoted placeholder must not silently fall back to text");
        assert_eq!(err.code, "template.json_directive_invalid_json");
        assert!(err.zh.contains("第 3 行") && err.zh.contains("双引号"), "unexpected zh: {}", err.zh);
        assert!(err.en.contains("line 3") && err.en.contains("double quotes"), "unexpected en: {}", err.en);

        // 2. repeat() + unquoted ${uuid()} must fail with template.json_directive_invalid_json
        let repeat_unquoted = "[\"${repeat(2)}\", {\"code\": ${uuid()}}]";
        let err2 = render_preview_template(&mut engine, true, repeat_unquoted, &ctx)
            .expect_err("repeat with unquoted placeholder must not silently fall back to text");
        assert_eq!(err2.code, "template.json_directive_invalid_json");

        // 2b. Leading UTF-8 BOM must not bypass directive detection
        let bom_set_unquoted = "\u{feff}{\n  \"$set\": {\"x\": 1},\n  \"code\": ${uuid()}\n}";
        let err_bom = render_preview_template(&mut engine, true, bom_set_unquoted, &ctx)
            .expect_err("leading BOM with $set and invalid JSON must be rejected");
        assert_eq!(err_bom.code, "template.json_directive_invalid_json");

        // 3. Plain template without JSON directives keeps text fallback
        let plain_unquoted = "{\"a\": ${random_int(1, 5)}}";
        let (_val, text, mode) = render_preview_template(&mut engine, true, plain_unquoted, &ctx)
            .expect("plain unquoted placeholder should still fall back to text");
        assert_eq!(mode, "text");
        let parsed: Value = serde_json::from_str(&text).expect("fallback renders valid JSON");
        let n = parsed["a"].as_i64().expect("integer value");
        assert!((1..=5).contains(&n));

        // 4. Valid JSON with $set + quoted "${uuid()}" renders via JSON AST
        let valid_set = "{\"$set\": {\"req_body\": \"${default(request.body, {})}\"}, \"code\": \"${uuid()}\", \"no\": \"${req_body.get('no', 'RK1')}\"}";
        let (val, _text, mode) = render_preview_template(&mut engine, true, valid_set, &ctx)
            .expect("valid JSON with $set should render");
        assert_eq!(mode, "json");
        assert_eq!(val["no"], "RK1");
        assert!(val["code"].as_str().is_some_and(|s| s.len() == 36));
    }

    #[test]
    fn directives_require_json_messages_use_minijinja_ternary() {
        let (zh, en) = directives_require_json_messages();
        assert!(zh.contains("${A if 条件 else B}"), "unexpected zh: {zh}");
        assert!(en.contains("${A if condition else B}"), "unexpected en: {en}");
        assert!(!zh.contains("? A : B"));
        assert!(!en.contains("? A : B"));
    }
}
