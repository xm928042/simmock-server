use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::{FromRow, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::auth::{authorize_project_access, resolve_project, ProjectRole};
use crate::crypto;
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{parse_uuid_param, RequestContext};

#[derive(Debug, Clone, Serialize, FromRow)]
struct AuditLogRow {
    id: Uuid,
    project_id: Option<Uuid>,
    actor_type: String,
    actor_id: Option<Uuid>,
    actor_label: String,
    action: String,
    target_type: String,
    target_id: Option<String>,
    detail: Value,
    request_id: Option<String>,
    client_ip: Option<String>,
    created_at: DateTime<Utc>,
}

impl AuditLogRow {
    fn sanitized(mut self) -> Self {
        self.actor_label = crypto::scrub_secrets(&self.actor_label);
        self.target_id = self.target_id.map(|s| crypto::scrub_secrets(&s));
        self.detail = crypto::scrub_json_secrets(&self.detail);
        self
    }
}

async fn query_audit_logs_page(
    ctx: &RequestContext,
    project_id_filter: Option<Uuid>,
    action_filter: Option<String>,
    actor_id_filter: Option<Uuid>,
    page: i64,
    page_size: i64,
    offset: i64,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let mut count_qb: QueryBuilder<'_, Postgres> =
        QueryBuilder::new("SELECT COUNT(*) FROM simmock_audit_logs WHERE 1=1");
    if let Some(pid) = project_id_filter {
        count_qb.push(" AND project_id = ");
        count_qb.push_bind(pid);
    }
    if let Some(ref act) = action_filter {
        count_qb.push(" AND action = ");
        count_qb.push_bind(act);
    }
    if let Some(aid) = actor_id_filter {
        count_qb.push(" AND actor_id = ");
        count_qb.push_bind(aid);
    }

    let total: i64 = count_qb
        .build_query_scalar()
        .fetch_one(&ctx.state.pool)
        .await?;

    let mut list_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT
            id, project_id, actor_type, actor_id, actor_label,
            action, target_type, target_id, detail, request_id, client_ip, created_at
        FROM simmock_audit_logs
        WHERE 1=1
        "#,
    );
    if let Some(pid) = project_id_filter {
        list_qb.push(" AND project_id = ");
        list_qb.push_bind(pid);
    }
    if let Some(ref act) = action_filter {
        list_qb.push(" AND action = ");
        list_qb.push_bind(act);
    }
    if let Some(aid) = actor_id_filter {
        list_qb.push(" AND actor_id = ");
        list_qb.push_bind(aid);
    }
    list_qb.push(" ORDER BY created_at DESC, id DESC LIMIT ");
    list_qb.push_bind(page_size);
    list_qb.push(" OFFSET ");
    list_qb.push_bind(offset);

    let items: Vec<AuditLogRow> = list_qb
        .build_query_as::<AuditLogRow>()
        .fetch_all(&ctx.state.pool)
        .await?
        .into_iter()
        .map(AuditLogRow::sanitized)
        .collect();

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "items": items,
            "total": total,
            "page": page,
            "page_size": page_size
        }),
    ))
}

/// `GET /api/audit-logs` — `super_admin` JWT only global audit log search.
pub async fn list_global_audit_logs(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;

    let (page, page_size, offset) = ctx.pagination()?;

    let project_id_filter = match ctx.query_param("project_id") {
        Some(raw) if !raw.trim().is_empty() => {
            Some(parse_uuid_param(&raw, "项目 ID", "project_id")?)
        }
        _ => None,
    };
    let action_filter = ctx
        .query_param("action")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let actor_id_filter = match ctx.query_param("actor_id") {
        Some(raw) if !raw.trim().is_empty() => {
            Some(parse_uuid_param(&raw, "操作者 ID", "actor_id")?)
        }
        _ => None,
    };

    query_audit_logs_page(
        ctx,
        project_id_filter,
        action_filter,
        actor_id_filter,
        page,
        page_size,
        offset,
    )
    .await
}

/// `GET /api/projects/{project_ref}/audit-logs` — `Admin+` JWT only project-scoped audit log search.
pub async fn list_project_audit_logs(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Admin).await?;

    let (page, page_size, offset) = ctx.pagination()?;

    let action_filter = ctx
        .query_param("action")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let actor_id_filter = match ctx.query_param("actor_id") {
        Some(raw) if !raw.trim().is_empty() => {
            Some(parse_uuid_param(&raw, "操作者 ID", "actor_id")?)
        }
        _ => None,
    };

    query_audit_logs_page(
        ctx,
        Some(project.id),
        action_filter,
        actor_id_filter,
        page,
        page_size,
        offset,
    )
    .await
}
