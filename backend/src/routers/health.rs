use bytes::Bytes;
use http::{Response, StatusCode};
use http_body_util::Full;
use serde_json::json;

use crate::db::check_readiness;
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::RequestContext;

/// `GET /api/health` — public liveness probe.
pub async fn get_health(ctx: &RequestContext) -> Response<Full<Bytes>> {
    json_response(
        StatusCode::OK,
        &json!({
            "status": "ok",
            "personal_sync_protocol": "incremental-1",
            "web_ai_assistant_mode": ctx.state.config.web_ai_assistant_mode.as_str()
        }),
    )
}

/// `GET /api/health/ready` — public PostgreSQL readiness probe.
pub async fn get_ready(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    check_readiness(&ctx.state.pool).await?;
    Ok(json_response(
        StatusCode::OK,
        &json!({ "status": "ready", "dialect": "postgresql" }),
    ))
}
