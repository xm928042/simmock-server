use std::collections::BTreeMap;

use chrono::Utc;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::bank::{scrub_json_with_secret_values, scrub_text_with_secret_values};
use crate::state::AppState;

const MAX_LOG_BODY_BYTES: usize = 65_536;

/// Structured request log payload written to monthly partitioned `simmock_request_logs`.
#[derive(Debug, Clone)]
pub struct GatewayLogEntry {
    pub project_id: Option<Uuid>,
    pub api_id: Option<Uuid>,
    pub example_id: Option<Uuid>,
    pub protocol: String,
    pub api_name: Option<String>,
    pub example_name: Option<String>,
    pub request_method: Option<String>,
    pub request_path: Option<String>,
    pub request_headers: BTreeMap<String, String>,
    pub request_query: BTreeMap<String, String>,
    pub request_body: Option<String>,
    pub response_status: Option<i32>,
    pub response_headers: BTreeMap<String, String>,
    pub response_body: Option<String>,
    pub response_body_raw: Option<String>,
    pub match_diagnostics: Option<Value>,
    pub latency_ms: Option<i32>,
    pub delay_ms: Option<i32>,
    pub total_ms: Option<i32>,
    pub client_ip: Option<String>,
    pub matched_rule: Option<String>,
    pub steps_detail: Option<Value>,
    pub ai_step_id: Option<Uuid>,
    pub ai_actor: Option<String>,
}

impl GatewayLogEntry {
    /// Attaches workflow AI attribution (`ai_step_id` / `ai_actor`) when a log originates from AI execution.
    #[must_use]
    pub fn with_ai_attribution(mut self, attr: Option<&super::AiGatewayAttribution>) -> Self {
        if let Some(attr) = attr {
            self.ai_step_id = Some(attr.step_id);
            self.ai_actor = Some(attr.actor.clone());
        }
        self
    }
}

fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = input[..end].to_string();
    out.push_str("...[TRUNCATED]");
    out
}

fn headers_map_to_scrubbed_json(
    headers: &BTreeMap<String, String>,
    secret_values: &[String],
) -> Value {
    let mut map = Map::with_capacity(headers.len());
    for (k, v) in headers {
        map.insert(k.clone(), Value::String(v.clone()));
    }
    let mut val = Value::Object(map);
    scrub_json_with_secret_values(&mut val, secret_values);
    val
}

fn query_map_to_scrubbed_json(
    query: &BTreeMap<String, String>,
    secret_values: &[String],
) -> Value {
    let mut map = Map::with_capacity(query.len());
    for (k, v) in query {
        map.insert(k.clone(), Value::String(v.clone()));
    }
    let mut val = Value::Object(map);
    scrub_json_with_secret_values(&mut val, secret_values);
    val
}

fn scrub_optional_body(raw: Option<&str>, secret_values: &[String]) -> Option<String> {
    raw.map(|text| {
        if let Ok(mut parsed) = serde_json::from_str::<Value>(text) {
            scrub_json_with_secret_values(&mut parsed, secret_values);
            let serialized = serde_json::to_string(&parsed)
                .unwrap_or_else(|_| scrub_text_with_secret_values(text, secret_values));
            truncate_utf8_bytes(&serialized, MAX_LOG_BODY_BYTES)
        } else {
            let scrubbed_text = scrub_text_with_secret_values(text, secret_values);
            truncate_utf8_bytes(&scrubbed_text, MAX_LOG_BODY_BYTES)
        }
    })
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    text.chars().take(max_chars).collect()
}

fn truncate_opt_chars(opt: Option<&str>, max_chars: usize) -> Option<String> {
    opt.map(|s| truncate_chars(s, max_chars))
}

/// Ensures the monthly partition exists and persists a scrubbed `simmock_request_logs` row.
pub async fn persist_gateway_log(
    state: &AppState,
    entry: GatewayLogEntry,
    secret_values: &[String],
) {
    let now = Utc::now();
    if let Err(err) = state.ensure_request_log_partition(now.date_naive()).await {
        tracing::warn!(error = %err, "Failed to ensure monthly simmock_request_logs partition");
        return;
    }

    let protocol_safe = truncate_chars(&entry.protocol, 16);
    let api_name_safe = truncate_opt_chars(entry.api_name.as_deref(), 200);
    let example_name_safe = truncate_opt_chars(entry.example_name.as_deref(), 120);
    let request_method_safe = truncate_opt_chars(entry.request_method.as_deref(), 16);
    let request_path_safe = entry
        .request_path
        .as_deref()
        .map(|p| truncate_chars(&scrub_text_with_secret_values(p, secret_values), 512));
    let client_ip_safe = truncate_opt_chars(entry.client_ip.as_deref(), 64);
    let matched_rule_safe = truncate_opt_chars(entry.matched_rule.as_deref(), 120);

    let req_headers_json = headers_map_to_scrubbed_json(&entry.request_headers, secret_values);
    let req_query_json = query_map_to_scrubbed_json(&entry.request_query, secret_values);
    let resp_headers_json = headers_map_to_scrubbed_json(&entry.response_headers, secret_values);

    let req_body_scrubbed = scrub_optional_body(entry.request_body.as_deref(), secret_values);
    let resp_body_scrubbed = scrub_optional_body(entry.response_body.as_deref(), secret_values);
    let resp_body_raw_scrubbed =
        scrub_optional_body(entry.response_body_raw.as_deref(), secret_values);

    let diag_scrubbed = entry.match_diagnostics.map(|mut v| {
        scrub_json_with_secret_values(&mut v, secret_values);
        v
    });
    let steps_scrubbed = entry.steps_detail.map(|mut v| {
        scrub_json_with_secret_values(&mut v, secret_values);
        v
    });
    let ai_actor_safe = truncate_opt_chars(entry.ai_actor.as_deref(), 64);

    let res = sqlx::query(
        r#"
        INSERT INTO simmock_request_logs (
            project_id, api_id, example_id, protocol, api_name, example_name,
            request_method, request_path, request_headers, request_query, request_body,
            response_status, response_headers, response_body, response_body_raw,
            match_diagnostics, ai_step_id, ai_actor, latency_ms, delay_ms, total_ms,
            client_ip, matched_rule, steps_detail, created_at
        )
        VALUES (
            $1, $2, $3, $4, $5, $6,
            $7, $8, $9, $10, $11,
            $12, $13, $14, $15,
            $16, $17, $18, $19, $20, $21,
            $22, $23, $24, $25
        )
        "#,
    )
    .bind(entry.project_id)
    .bind(entry.api_id)
    .bind(entry.example_id)
    .bind(&protocol_safe)
    .bind(&api_name_safe)
    .bind(&example_name_safe)
    .bind(&request_method_safe)
    .bind(&request_path_safe)
    .bind(&req_headers_json)
    .bind(&req_query_json)
    .bind(&req_body_scrubbed)
    .bind(entry.response_status)
    .bind(&resp_headers_json)
    .bind(&resp_body_scrubbed)
    .bind(&resp_body_raw_scrubbed)
    .bind(&diag_scrubbed)
    .bind(entry.ai_step_id)
    .bind(&ai_actor_safe)
    .bind(entry.latency_ms)
    .bind(entry.delay_ms)
    .bind(entry.total_ms)
    .bind(&client_ip_safe)
    .bind(&matched_rule_safe)
    .bind(&steps_scrubbed)
    .bind(now)
    .execute(&state.pool)
    .await;

    if let Err(err) = res {
        tracing::warn!(error = %err, "Failed to insert simmock_request_logs row");
    }
}

/// Helper building minimal `match_diagnostics` JSON payload for logs.
#[must_use]
pub fn diagnostics_json(source: &str, detail: Option<&str>) -> Value {
    match detail {
        Some(msg) => json!({ "source": source, "detail": msg }),
        None => json!({ "source": source }),
    }
}
