use bytes::Bytes;
use http::header::CONTENT_TYPE;
use http::{HeaderValue, Method, Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::Incoming;
use serde_json::{json, Value};
use sqlx::PgPool;

use crate::db::check_readiness;
use crate::error::ServerError;

/// Serializes any JSON value into a standard UTF-8 HTTP response.
pub fn json_response(status: StatusCode, payload: &Value) -> Response<Full<Bytes>> {
    let bytes = serde_json::to_vec(payload).unwrap_or_else(|_| b"{}".to_vec());
    let mut resp = Response::new(Full::new(Bytes::from(bytes)));
    *resp.status_mut() = status;
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    resp
}

/// Minimal Task 1 HTTP handler exposing liveness and PostgreSQL readiness probes.
pub async fn handle_health_routes(
    pool: &PgPool,
    req: Request<Incoming>,
) -> Result<Response<Full<Bytes>>, std::convert::Infallible> {
    let resp = match (req.method(), req.uri().path()) {
        (&Method::GET, "/api/health") => json_response(StatusCode::OK, &json!({ "status": "ok" })),
        (&Method::GET, "/api/health/ready") => match check_readiness(pool).await {
            Ok(()) => json_response(
                StatusCode::OK,
                &json!({ "status": "ready", "dialect": "postgresql" }),
            ),
            Err(err) => err.into_http_response(),
        },
        _ => ServerError::not_found("路由不存在", "Route not found").into_http_response(),
    };
    Ok(resp)
}
