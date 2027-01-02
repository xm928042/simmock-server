//! `template` domain handlers (pure in-memory L1 compute).

use std::collections::BTreeMap;

use serde_json::{json, Value};
use simmock_matcher::{
    explain_http_match, schema_diff, templatize, MatchMode, MatchRequest,
    MatchType, PredicateRule, RouteCandidate, RouteRequest, SchemaDiffOptions, StubCandidate,
    TemplatizeOptions,
};
use simmock_protocol::mcp::{McpErrorPayload, MCP_MAX_JSON_DEPTH};
use simmock_template::{build_template_context, TemplateEngine, TemplateRequestContext};

use crate::ai::compiler::build_ai_preview_context;
use crate::mcp::domains::req_str;

/// Handles `template_validate`.
pub fn handle_template_validate(args: &Value) -> Result<Value, Box<McpErrorPayload>> {
    let raw = req_str(args, "template")?;
    let mut engine = TemplateEngine::new();
    let ctx = build_ai_preview_context(BTreeMap::new(), args.get("protocol").and_then(Value::as_str), false);

    let parsed_json: Option<Value> = serde_json::from_str(raw).ok();
    let result = if let Some(val) = parsed_json {
        engine.render_json(&val, &ctx).map(|_| ())
    } else {
        engine.render_string(raw, &ctx).map(|_| ())
    };

    match result {
        Ok(()) => Ok(json!({ "valid": true, "issues": [] })),
        Err(err) => Ok(json!({
            "valid": false,
            "issues": [{
                "code": err.code,
                "message_zh": err.zh,
                "message_en": err.en,
            }]
        })),
    }
}

/// Handles `template_preview`.
pub fn handle_template_preview(args: &Value) -> Result<Value, Box<McpErrorPayload>> {
    let mut engine = TemplateEngine::new();
    let req_ctx = TemplateRequestContext::default();
    let mut ctx = build_template_context(&req_ctx);
    if let Some(extra) = args.get("context").and_then(Value::as_object) {
        if let Some(map) = ctx.as_object_mut() {
            for (k, v) in extra {
                map.insert(k.clone(), v.clone());
            }
        }
    }

    let rendered = if let Some(tpl_val) = args.get("template") {
        if let Some(s) = tpl_val.as_str() {
            engine.render_string(s, &ctx)
        } else {
            engine.render_json(tpl_val, &ctx)
        }
    } else {
        return Err(Box::new(McpErrorPayload::invalid_request(
            "Missing required argument 'template'",
        )));
    };

    match rendered {
        Ok(output) => Ok(json!({ "rendered": output })),
        Err(err) => Err(Box::new(McpErrorPayload::new(
            err.code, err.zh, err.en, false,
        ))),
    }
}

/// Handles `template_explain_match` using shared `simmock_matcher::explain_http_match`.
pub fn handle_template_explain_match(args: &Value) -> Result<Value, Box<McpErrorPayload>> {
    let method = args
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("GET")
        .to_owned();
    let path = req_str(args, "path")?.to_owned();

    let routes: Vec<RouteCandidate> = match args.get("routes") {
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
            Box::new(McpErrorPayload::invalid_request(format!(
                "Invalid 'routes' array: {e}"
            )))
        })?,
        None => vec![RouteCandidate {
            api_key: format!("{method}:{path}"),
            method: Some(method.clone()),
            pattern: Some(path.clone()),
            match_type: MatchType::Exact,
            priority: 0,
            sort_order: 0,
        }],
    };

    let mut stubs_by_api_key: BTreeMap<String, Vec<StubCandidate>> = match args.get("stubs_by_api_key") {
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
            Box::new(McpErrorPayload::invalid_request(format!(
                "Invalid 'stubs_by_api_key' map: {e}"
            )))
        })?,
        None => BTreeMap::new(),
    };

    // Support shorthand `predicates` array when callers pass a single route inline
    if stubs_by_api_key.is_empty() {
        if let Some(preds) = args.get("predicates") {
            let parsed_preds: Vec<PredicateRule> = serde_json::from_value(preds.clone())
                .map_err(|e| {
                    Box::new(McpErrorPayload::invalid_request(format!(
                        "Invalid 'predicates' array: {e}"
                    )))
                })?;
            stubs_by_api_key.insert(
                format!("{method}:{path}"),
                vec![StubCandidate {
                    example_id: None,
                    name: "inline".to_owned(),
                    match_mode: MatchMode::All,
                    is_default: false,
                    sort_order: 0,
                    had_disabled_predicates: false,
                    predicates: parsed_preds,
                }],
            );
        }
    }

    let match_req: MatchRequest = match args.get("request") {
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
            Box::new(McpErrorPayload::invalid_request(format!(
                "Invalid 'request' object: {e}"
            )))
        })?,
        None => MatchRequest::default(),
    };

    let explained = explain_http_match(
        &routes,
        &stubs_by_api_key,
        &RouteRequest { method, path },
        &match_req,
    );
    serde_json::to_value(explained).map_err(|_| Box::new(McpErrorPayload::internal_error()))
}

/// Handles `template_templatize`.
pub fn handle_template_templatize(args: &Value) -> Result<Value, Box<McpErrorPayload>> {
    let sample = args.get("sample").ok_or_else(|| {
        Box::new(McpErrorPayload::invalid_request(
            "Missing required argument 'sample'",
        ))
    })?;
    let opts = TemplatizeOptions {
        max_depth: MCP_MAX_JSON_DEPTH,
        ..TemplatizeOptions::default()
    };
    let output = templatize(sample, &opts);
    Ok(json!({ "template": output }))
}

/// Handles `template_schema_diff`.
pub fn handle_template_schema_diff(args: &Value) -> Result<Value, Box<McpErrorPayload>> {
    let baseline = args.get("baseline").ok_or_else(|| {
        Box::new(McpErrorPayload::invalid_request(
            "Missing required argument 'baseline'",
        ))
    })?;
    let candidate = args.get("candidate").ok_or_else(|| {
        Box::new(McpErrorPayload::invalid_request(
            "Missing required argument 'candidate'",
        ))
    })?;
    let report = schema_diff(baseline, candidate, &SchemaDiffOptions::default());
    serde_json::to_value(report).map_err(|_| Box::new(McpErrorPayload::internal_error()))
}
