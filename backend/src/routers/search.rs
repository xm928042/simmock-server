use std::collections::{HashMap, HashSet};

use bytes::Bytes;
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::Serialize;
use serde_json::json;
use sqlx::{FromRow, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{
    escape_like_pattern, extract_uuid_prefix_filter, push_uuid_filter, RequestContext,
};

#[derive(Debug, Serialize, FromRow)]
struct SearchProjectHit {
    id: Uuid,
    code: String,
    name: String,
}

#[derive(Debug, Serialize, FromRow)]
struct SearchApiHit {
    id: Uuid,
    project_id: Uuid,
    method: String,
    path: String,
    name: String,
}

#[derive(Debug, Serialize, FromRow)]
struct SearchExampleHit {
    id: Uuid,
    api_id: Uuid,
    project_id: Uuid,
    name: String,
}

#[derive(Debug, Serialize, FromRow)]
struct SearchLogHit {
    id: Uuid,
    project_id: Option<Uuid>,
    path: String,
    status: i32,
}

/// `GET /api/search` — global search across accessible projects, APIs, and examples (JWT User).
pub async fn global_search(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user()?;

    let q_raw = ctx.query_param("q").unwrap_or_default();
    let q_trimmed = q_raw.trim();
    if q_trimmed.is_empty() {
        return Ok(json_response(
            StatusCode::OK,
            &json!({
                "projects": [],
                "apis": [],
                "examples": [],
                "logs": [],
                "project_names": {}
            }),
        ));
    }

    let limit: i64 = match ctx.query_param("limit") {
        Some(raw) if !raw.trim().is_empty() => raw
            .trim()
            .parse::<i64>()
            .map_err(|_| {
                ServerError::validation_failed(
                    "参数 limit 必须为整数",
                    "Query parameter `limit` must be an integer",
                )
            })?
            .clamp(1, 50),
        _ => 10,
    };

    let pattern = format!("%{}%", escape_like_pattern(q_trimmed));
    let id_filter = extract_uuid_prefix_filter(q_trimmed);

    let mut proj_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT DISTINCT p.id, p.code, p.name, p.created_at
        FROM simmock_projects p
        LEFT JOIN simmock_project_members m
            ON m.project_id = p.id AND m.user_id = 
        "#,
    );
    proj_qb.push_bind(user.user_id);
    proj_qb.push(" WHERE 1=1");
    if !user.is_super_admin {
        proj_qb.push(" AND (m.user_id IS NOT NULL OR (p.is_public = TRUE AND p.is_disabled = FALSE))");
    }
    proj_qb.push(" AND (p.code ILIKE ");
    proj_qb.push_bind(&pattern);
    proj_qb.push(" ESCAPE '\\' OR p.name ILIKE ");
    proj_qb.push_bind(&pattern);
    proj_qb.push(" ESCAPE '\\'");
    if let Some(ref uf) = id_filter {
        proj_qb.push(" OR");
        push_uuid_filter(&mut proj_qb, "p.id", uf);
    }
    proj_qb.push(") ORDER BY p.created_at DESC LIMIT ");
    proj_qb.push_bind(limit);

    #[derive(FromRow)]
    struct ProjectRow {
        id: Uuid,
        code: String,
        name: String,
    }

    let project_rows = proj_qb
        .build_query_as::<ProjectRow>()
        .fetch_all(&ctx.state.pool)
        .await?;
    let projects: Vec<SearchProjectHit> = project_rows
        .into_iter()
        .map(|r| SearchProjectHit {
            id: r.id,
            code: r.code,
            name: r.name,
        })
        .collect();

    let mut api_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT a.id, a.project_id, a.method, a.path, a.name
        FROM simmock_apis a
        INNER JOIN simmock_projects p ON p.id = a.project_id
        LEFT JOIN simmock_project_members m
            ON m.project_id = p.id AND m.user_id = 
        "#,
    );
    api_qb.push_bind(user.user_id);
    api_qb.push(" WHERE 1=1");
    if !user.is_super_admin {
        api_qb.push(" AND (m.user_id IS NOT NULL OR (p.is_public = TRUE AND p.is_disabled = FALSE))");
    }
    api_qb.push(" AND (a.name ILIKE ");
    api_qb.push_bind(&pattern);
    api_qb.push(" ESCAPE '\\' OR a.path ILIKE ");
    api_qb.push_bind(&pattern);
    api_qb.push(" ESCAPE '\\'");
    if let Some(ref uf) = id_filter {
        api_qb.push(" OR");
        push_uuid_filter(&mut api_qb, "a.id", uf);
    }
    api_qb.push(") ORDER BY a.updated_at DESC LIMIT ");
    api_qb.push_bind(limit);

    let apis = api_qb
        .build_query_as::<SearchApiHit>()
        .fetch_all(&ctx.state.pool)
        .await?;

    let mut ex_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT e.id, e.api_id, a.project_id, e.name
        FROM simmock_api_examples e
        INNER JOIN simmock_apis a ON a.id = e.api_id
        INNER JOIN simmock_projects p ON p.id = a.project_id
        LEFT JOIN simmock_project_members m
            ON m.project_id = p.id AND m.user_id = 
        "#,
    );
    ex_qb.push_bind(user.user_id);
    ex_qb.push(" WHERE 1=1");
    if !user.is_super_admin {
        ex_qb.push(" AND (m.user_id IS NOT NULL OR (p.is_public = TRUE AND p.is_disabled = FALSE))");
    }
    ex_qb.push(" AND (e.name ILIKE ");
    ex_qb.push_bind(&pattern);
    ex_qb.push(" ESCAPE '\\'");
    if let Some(ref uf) = id_filter {
        ex_qb.push(" OR");
        push_uuid_filter(&mut ex_qb, "e.id", uf);
    }
    ex_qb.push(") ORDER BY e.updated_at DESC LIMIT ");
    ex_qb.push_bind(limit);

    let examples = ex_qb
        .build_query_as::<SearchExampleHit>()
        .fetch_all(&ctx.state.pool)
        .await?;

    let logs: Vec<SearchLogHit> = if let Some(ref uf) = id_filter {
        let mut log_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
            r#"
            SELECT
                l.id,
                l.project_id,
                COALESCE(l.request_path, '') AS path,
                COALESCE(l.response_status, 0) AS status
            FROM simmock_request_logs l
            INNER JOIN simmock_projects p ON p.id = l.project_id
            LEFT JOIN simmock_project_members m
                ON m.project_id = p.id AND m.user_id = 
            "#,
        );
        log_qb.push_bind(user.user_id);
        log_qb.push(" WHERE 1=1");
        if !user.is_super_admin {
            log_qb.push(
                " AND (m.user_id IS NOT NULL OR (p.is_public = TRUE AND p.is_disabled = FALSE))",
            );
        }
        log_qb.push(" AND");
        push_uuid_filter(&mut log_qb, "l.id", uf);
        log_qb.push(" ORDER BY l.created_at DESC LIMIT ");
        log_qb.push_bind(limit);
        log_qb
            .build_query_as::<SearchLogHit>()
            .fetch_all(&ctx.state.pool)
            .await?
    } else {
        Vec::new()
    };

    let mut pids: HashSet<Uuid> = HashSet::new();
    for p in &projects {
        pids.insert(p.id);
    }
    for a in &apis {
        pids.insert(a.project_id);
    }
    for e in &examples {
        pids.insert(e.project_id);
    }
    for l in &logs {
        if let Some(pid) = l.project_id {
            pids.insert(pid);
        }
    }

    let pid_list: Vec<Uuid> = pids.into_iter().collect();
    let mut project_names: HashMap<String, String> = HashMap::new();
    if !pid_list.is_empty() {
        let name_rows: Vec<(Uuid, String)> =
            sqlx::query_as("SELECT id, name FROM simmock_projects WHERE id = ANY($1)")
                .bind(&pid_list)
                .fetch_all(&ctx.state.pool)
                .await?;
        for (id, name) in name_rows {
            project_names.insert(id.to_string(), name);
        }
    }

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "projects": projects,
            "apis": apis,
            "examples": examples,
            "logs": logs,
            "project_names": project_names
        }),
    ))
}
