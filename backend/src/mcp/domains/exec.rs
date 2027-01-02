//! `exec` domain handlers (`debug_send`, `bank_execute`).
//!
//! All outbound calls run strictly through `state.outbound_policy` (`ServerStrictPolicy`),
//! scrub credentials before returning, and fence responses via `wrap_untrusted_content`.

use std::sync::Arc;

use serde_json::{json, Map, Value};
use simmock_protocol::mcp::{wrap_untrusted_content, McpErrorPayload, RedactOptions};
use simmock_protocol::{BankOperationSpec, BankOperationType};
use simmock_template::{OutboundCaller, OutboundContext, TemplateEngine, VarExpandOptions};
use sqlx::FromRow;
use url::Url;
use uuid::Uuid;

use crate::ai::try_send::execute_try_send_step;
use crate::auth::{AuthPrincipal, TokenScope};
use crate::bank::{
    authorize_datasource_execution, execute_http_bank_call, map_core_error, parse_capture_rules,
    resolve_context_secrets_for_principal, scrub_json_with_secret_values,
    scrub_text_with_secret_values, DataSourceRow,
};
use crate::error::ServerError;
use crate::mcp::domains::{
    map_server_err, redact_mcp_payload, req_uuid, resolve_writable_project_no_superadmin,
};
use crate::state::AppState;

fn outbound_blocked_err(url: &str, reason: &str, zh: &str, en: &str) -> Box<McpErrorPayload> {
    Box::new(
        McpErrorPayload::new("mcp.outbound_blocked", zh, en, false)
            .with_hint(format!("Blocked target '{url}' (reason: {reason})")),
    )
}

fn scrub_secret_list_from_error(err: ServerError, secrets: &[String]) -> ServerError {
    if secrets.is_empty() {
        return err;
    }
    ServerError {
        message_zh: scrub_text_with_secret_values(&err.message_zh, secrets),
        message_en: scrub_text_with_secret_values(&err.message_en, secrets),
        ..err
    }
}

/// Handles `debug_send`:
/// - When `api_id` is supplied, invokes in-process mock gateway via `execute_try_send_step`.
/// - When `url` is supplied, executes an outbound HTTP request strictly under `state.outbound_policy`
///   (`ServerStrictPolicy`), blocking loopback/private/link-local/metadata SSRF targets.
pub async fn handle_debug_send(
    state: &AppState,
    principal: &AuthPrincipal,
    args: &Value,
) -> Result<Value, Box<McpErrorPayload>> {
    // Require writable scope (`smu_` Member+ with no super-admin override, or `smp_` Write).
    let project = resolve_writable_project_no_superadmin(state, principal, args).await?;

    if let Some(raw_url) = args
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let parsed = Url::parse(raw_url).map_err(|_| {
            Box::new(McpErrorPayload::invalid_request(
                "Argument 'url' must be a valid http/https URL",
            ))
        })?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(outbound_blocked_err(
                raw_url,
                "invalid_scheme",
                "仅允许 http 或 https 协议的目标 URL",
                "Only http or https target URLs are permitted",
            ));
        }

        let out_ctx = OutboundContext {
            caller: Some(OutboundCaller::RunnerStep),
            local_mock_port: None,
            hop_count: 0,
        };
        if let Err(blocked) = state.outbound_policy.check_url(&parsed, &out_ctx).await {
            return Err(outbound_blocked_err(
                raw_url,
                &blocked.reason,
                &blocked.error.zh,
                &blocked.error.en,
            ));
        }

        let method = args
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("GET")
            .trim()
            .to_ascii_uppercase();
        let headers = args
            .get("headers")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let query = args.get("query").cloned().unwrap_or_else(|| json!({}));
        let mut http_config = Map::new();
        http_config.insert("method".to_owned(), Value::String(method));
        http_config.insert("url".to_owned(), Value::String(raw_url.to_owned()));
        http_config.insert("headers".to_owned(), headers);
        http_config.insert("query".to_owned(), query);
        if let Some(body) = args.get("body").filter(|v| !v.is_null()) {
            http_config.insert("body".to_owned(), body.clone());
        }
        let timeout_ms = args
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(5_000)
            .clamp(200, 15_000);

        let result = execute_http_bank_call(
            Arc::clone(&state.outbound_policy),
            "mcp_debug_send",
            &Value::Object(http_config),
            &[],
            timeout_ms,
            &json!({ "env": {}, "vars": {} }),
        )
        .await
        .map_err(|err| {
            if err.code.contains("outbound")
                || err.code.contains("ssrf")
                || err.code.contains("blocked")
                || err.message_en.to_ascii_lowercase().contains("blocked")
            {
                outbound_blocked_err(raw_url, err.code, &err.message_zh, &err.message_en)
            } else {
                map_server_err(err)
            }
        })?;

        let scrubbed = redact_mcp_payload(
            &result,
            &RedactOptions {
                max_text_bytes: 16_384,
                include_bodies: true,
            },
        );
        return Ok(wrap_untrusted_content("debug_response", scrubbed));
    }

    // Otherwise delegate to in-process mock gateway `try_send` step.
    let api_id = req_uuid(args, "api_id")?;
    let mut step_input = Map::new();
    step_input.insert("api_id".to_owned(), Value::String(api_id.to_string()));
    step_input.insert("project_id".to_owned(), Value::String(project.id.to_string()));
    for key in ["headers", "query", "body", "ws_messages"] {
        if let Some(val) = args.get(key) {
            step_input.insert(key.to_owned(), val.clone());
        }
    }

    let step_id = Uuid::new_v4();
    let result = execute_try_send_step(
        state,
        principal,
        Some(project.id),
        step_id,
        &Value::Object(step_input),
    )
    .await
    .map_err(map_server_err)?;

    let scrubbed = redact_mcp_payload(
        &result,
        &RedactOptions {
            max_text_bytes: 16_384,
            include_bodies: true,
        },
    );
    Ok(wrap_untrusted_content("debug_response", scrubbed))
}

/// Handles `bank_execute`, strictly gated behind `SIMMOCK_MCP_ENABLE_BANK_EXECUTE=true`.
pub async fn handle_bank_execute(
    state: &AppState,
    principal: &AuthPrincipal,
    args: &Value,
) -> Result<Value, Box<McpErrorPayload>> {
    if !state.config.mcp_enable_bank_execute {
        return Err(Box::new(
            McpErrorPayload::forbidden_scope(
                "服务端默认禁用 MCP bank_execute 执行能力（可通过 SIMMOCK_MCP_ENABLE_BANK_EXECUTE=true 显式开启）",
                "MCP bank_execute is disabled by default on server (set SIMMOCK_MCP_ENABLE_BANK_EXECUTE=true to enable)",
            )
            .with_hint("Use bank_inspect for read-only metadata, or enable SIMMOCK_MCP_ENABLE_BANK_EXECUTE=true."),
        ));
    }

    let project = resolve_writable_project_no_superadmin(state, principal, args).await?;
    if let AuthPrincipal::ProjectToken(tok) = principal {
        if tok.scope != TokenScope::Write {
            return Err(Box::new(McpErrorPayload::forbidden_scope(
                "只读项目令牌 (smp_ read) 无权执行数据银行操作",
                "Read-only project token cannot execute bank operations",
            )));
        }
    }

    let op_id = req_uuid(args, "operation_id")?;

    #[derive(FromRow)]
    struct BankOpRow {
        id: Uuid,
        key: String,
        name: String,
        op_type: String,
        datasource_id: Option<Uuid>,
        sql_text: Option<String>,
        redis_command: Option<String>,
        redis_args: Option<Value>,
        http_config: Option<Value>,
        capture_rules: Value,
        timeout_ms: i32,
        max_rows: i32,
        is_write: bool,
    }

    let op = sqlx::query_as::<_, BankOpRow>(
        "SELECT o.id, o.key, o.name, o.op_type, o.datasource_id,
                o.sql_text, o.redis_command, o.redis_args, o.http_config,
                o.capture_rules, o.timeout_ms, o.max_rows, o.is_write
         FROM simmock_bank_operations o
         INNER JOIN simmock_bank_variable_sets s ON s.id = o.set_id
         WHERE o.id = $1 AND o.project_id = $2 AND s.owner_user_id IS NULL",
    )
    .bind(op_id)
    .bind(project.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?
    .ok_or_else(|| {
        Box::new(McpErrorPayload::new(
            "mcp.not_found",
            "数据银行操作不存在或不属于当前项目",
            "Bank operation not found in this project",
            false,
        ))
    })?;

    let is_non_idempotent_http = op.op_type == "http_call"
        && op
            .http_config
            .as_ref()
            .and_then(|c| c.get("method"))
            .and_then(Value::as_str)
            .is_some_and(|m| {
                !matches!(
                    m.trim().to_ascii_uppercase().as_str(),
                    "GET" | "HEAD" | "OPTIONS"
                )
            });
    if (op.is_write || is_non_idempotent_http) && !state.config.mcp_allow_destructive_writes {
        return Err(Box::new(McpErrorPayload::forbidden_scope(
            "写入型或非幂等数据银行操作受 mcp.allow_destructive_writes=false 限制",
            "Write or non-idempotent bank operations are blocked when SIMMOCK_MCP_ALLOW_DESTRUCTIVE_WRITES=false",
        )));
    }

    let capture_rules = parse_capture_rules(&op.capture_rules).map_err(map_server_err)?;
    let resolved_ctx = resolve_context_secrets_for_principal(
        &state.pool,
        &state.config.master_key,
        principal,
        &project,
        true,
        None,
    )
    .await
    .map_err(map_server_err)?;

    let mut vars_map = resolved_ctx.vars_map;
    let env_map = resolved_ctx.env_map;
    let secret_plaintexts = resolved_ctx.secret_values;
    if let Some(overrides) = args.get("variables").and_then(Value::as_object) {
        for (k, v) in overrides {
            vars_map.insert(k.clone(), v.clone());
        }
    }

    let mut root = Map::new();
    for (k, v) in &vars_map {
        if k != "vars" && k != "env" {
            root.insert(k.clone(), v.clone());
        }
    }
    root.insert("env".to_owned(), Value::Object(env_map));
    root.insert("vars".to_owned(), Value::Object(vars_map));
    let mut expand_engine = TemplateEngine::new();
    let template_ctx = expand_engine
        .expand_context_vars(&Value::Object(root), VarExpandOptions::default())
        .map_err(|err| {
            let mapped = scrub_secret_list_from_error(map_core_error(err, None), &secret_plaintexts);
            map_server_err(mapped)
        })?;

    let explicit_params: Vec<Value> = args
        .get("params")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut response_payload = match op.op_type.as_str() {
        "db_query" | "redis_cmd" => {
            let ds_id = op.datasource_id.ok_or_else(|| {
                Box::new(McpErrorPayload::invalid_request(
                    "Bank operation is missing a bound datasource_id",
                ))
            })?;
            let ds_row = sqlx::query_as::<_, DataSourceRow>(
                "SELECT id, project_id, key, name, scope, managed_by_server,
                        db_type, host, port, database_name, username,
                        secrets_ciphertext, description, preset_id, is_enabled
                 FROM simmock_data_sources
                 WHERE id = $1 AND project_id = $2",
            )
            .bind(ds_id)
            .bind(project.id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|_| Box::new(McpErrorPayload::internal_error()))?
            .ok_or_else(|| {
                Box::new(McpErrorPayload::new(
                    "mcp.not_found",
                    "绑定的数据源不存在",
                    "Bound datasource not found",
                    false,
                ))
            })?;

            if op.is_write && (ds_row.managed_by_server || ds_row.preset_id.is_some()) {
                return Err(Box::new(McpErrorPayload::forbidden_scope(
                    "系统预设数据源仅支持只读操作",
                    "Server-managed preset datasources are strictly read-only",
                )));
            }

            let auth_ds = authorize_datasource_execution(&state.pool, principal, &project, &ds_row)
                .await
                .map_err(map_server_err)?;
            let op_type = if op.op_type == "db_query" {
                BankOperationType::DbQuery
            } else {
                BankOperationType::RedisCmd
            };
            let redis_args = op.redis_args.as_ref().and_then(|v| {
                v.as_array().map(|arr| {
                    arr.iter()
                        .filter_map(|item| item.as_str().map(str::to_owned))
                        .collect::<Vec<_>>()
                })
            });
            let op_spec = BankOperationSpec {
                key: op.key.clone(),
                name: op.name.clone(),
                op_type,
                datasource_key: auth_ds.spec.key.clone(),
                sql_text: op.sql_text.clone(),
                redis_command: op.redis_command.clone(),
                redis_args,
                http_config: None,
                timeout_ms: u64::try_from(op.timeout_ms).unwrap_or(5_000).clamp(200, 15_000),
                max_rows: u32::try_from(op.max_rows).ok(),
                is_write: op.is_write,
                capture_rules,
            };

            let result = state
                .bank_manager
                .execute_operation(&auth_ds.spec, &op_spec, &template_ctx, &explicit_params)
                .await
                .map_err(|err| {
                    let mapped = scrub_secret_list_from_error(
                        map_core_error(err, auth_ds.preset_redactions.as_ref()),
                        &secret_plaintexts,
                    );
                    map_server_err(mapped)
                })?;
            serde_json::to_value(&result).map_err(|_| Box::new(McpErrorPayload::internal_error()))?
        }
        "http_call" => {
            let http_cfg = op.http_config.as_ref().ok_or_else(|| {
                Box::new(McpErrorPayload::invalid_request(
                    "http_call operation is missing http_config",
                ))
            })?;
            let timeout_ms = u64::try_from(op.timeout_ms).unwrap_or(5_000).clamp(200, 15_000);
            execute_http_bank_call(
                Arc::clone(&state.outbound_policy),
                &op.key,
                http_cfg,
                &capture_rules,
                timeout_ms,
                &template_ctx,
            )
            .await
            .map_err(|err| {
                let scrubbed = scrub_secret_list_from_error(err, &secret_plaintexts);
                if scrubbed.code.contains("outbound") || scrubbed.code.contains("ssrf") {
                    outbound_blocked_err(&op.key, scrubbed.code, &scrubbed.message_zh, &scrubbed.message_en)
                } else {
                    map_server_err(scrubbed)
                }
            })?
        }
        _ => return Err(Box::new(McpErrorPayload::internal_error())),
    };

    scrub_json_with_secret_values(&mut response_payload, &secret_plaintexts);
    let redacted = redact_mcp_payload(
        &json!({
            "operation_id": op.id,
            "operation_key": op.key,
            "op_type": op.op_type,
            "output": response_payload,
        }),
        &RedactOptions {
            max_text_bytes: 16_384,
            include_bodies: true,
        },
    );
    Ok(wrap_untrusted_content("bank_result", redacted))
}
