//! `docs` domain handler (`manual_search`).

use serde_json::{json, Value};
use simmock_protocol::mcp::McpErrorPayload;

use crate::ai::manual_rag::search_manual_sections;
use crate::mcp::domains::req_str;

/// Handles `manual_search`.
pub fn handle_manual_search(args: &Value) -> Result<Value, Box<McpErrorPayload>> {
    let query = req_str(args, "query")?;
    let locale = args
        .get("locale")
        .and_then(Value::as_str)
        .unwrap_or("zh");
    let top_k = args
        .get("top_k")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .clamp(1, 10) as usize;
    let hits = search_manual_sections(query, locale, top_k);
    let items = serde_json::to_value(hits).unwrap_or_else(|_| json!([]));
    Ok(json!({ "hits": items }))
}
