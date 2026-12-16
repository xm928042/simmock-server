use std::collections::HashMap;

use bytes::Bytes;
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::Deserialize;
use serde_json::{json, Value};
use simmock_matcher::{MatchMode, MatchType};
use simmock_protocol::{
    import_openapi as core_import_openapi, validate_project_secrets, BankVariableScope,
    ImportOptions, ProtocolKind,
};
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, ProjectRole};
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::RequestContext;

const MAX_OPENAPI_SPEC_BYTES: usize = 2 * 1024 * 1024;
const MAX_IMPORT_DIRECTORIES: usize = 500;
const MAX_IMPORT_APIS: usize = 500;
const MAX_IMPORT_EXAMPLES_PER_API: usize = 50;
const MAX_IMPORT_TOTAL_EXAMPLES: usize = 2_000;

#[derive(Debug, Deserialize)]
struct ImportOpenApiRequest {
    spec: Value,
    #[serde(default)]
    conflict_strategy: Option<String>,
}

fn protocol_to_str(p: ProtocolKind) -> &'static str {
    match p {
        ProtocolKind::Http => "http",
        ProtocolKind::Graphql => "graphql",
        ProtocolKind::Sse => "sse",
        ProtocolKind::Websocket => "websocket",
        ProtocolKind::Grpc => "grpc",
    }
}

fn match_type_to_str(mt: MatchType) -> &'static str {
    match mt {
        MatchType::Exact => "exact",
        MatchType::Template => "template",
        MatchType::Contains => "contains",
        MatchType::Regex => "regex",
    }
}

fn match_mode_to_str(mm: MatchMode) -> &'static str {
    match mm {
        MatchMode::All => "all",
        MatchMode::Any => "any",
    }
}

fn normalize_dir_path(raw: &str) -> String {
    let trimmed = raw.trim().replace('\\', "/");
    let parts: Vec<&str> = trimmed
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!("/{}", parts.join("/"))
    }
}

/// `POST /api/projects/{project_ref}/import-openapi` — imports OpenAPI/Swagger spec into project (`Member+`).
pub async fn import_openapi(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: ImportOpenApiRequest = ctx.parse_json()?;
    let strategy = match body
        .conflict_strategy
        .as_deref()
        .map(str::trim)
        .unwrap_or("skip")
        .to_ascii_lowercase()
        .as_str()
    {
        "overwrite" => "overwrite",
        "rename" => "rename",
        "skip" | "" => "skip",
        _ => {
            return Err(ServerError::validation_failed(
                "冲突策略 conflict_strategy 仅支持 skip、overwrite 或 rename",
                "Invalid `conflict_strategy` (must be skip, overwrite, or rename)",
            ));
        }
    };

    let raw_spec = match body.spec {
        Value::String(s) => s,
        other => serde_json::to_string(&other).map_err(|_| ServerError::internal_error())?,
    };
    if raw_spec.len() > MAX_OPENAPI_SPEC_BYTES {
        return Err(ServerError::payload_too_large(MAX_OPENAPI_SPEC_BYTES));
    }

    let options = ImportOptions {
        project_code: Some(project.code.clone()),
        project_name: Some(project.name.clone()),
        ..ImportOptions::default()
    };

    let mut report = tokio::task::spawn_blocking(move || core_import_openapi(&raw_spec, &options))
        .await
        .map_err(|_| ServerError::internal_error())?
        .map_err(|err| ServerError::validation_failed(err.zh, err.en))?;

    // Normalize decommissioned scenario runtime fields before validating secrets (P2-9).
    report.project.scenarios.clear();
    report.project.load_plans.clear();
    report
        .project
        .bank
        .variables
        .retain(|v| !matches!(v.scope, BankVariableScope::Scenario));
    validate_project_secrets(&report.project)
        .map_err(|e| ServerError::validation_failed(e.zh, e.en))?;

    if report.project.directories.len() > MAX_IMPORT_DIRECTORIES {
        return Err(ServerError::validation_failed(
            format!("导入目录数量超出上限（最多 {MAX_IMPORT_DIRECTORIES} 个）"),
            format!("Imported directories exceed limit (max {MAX_IMPORT_DIRECTORIES})"),
        ));
    }
    if report.project.apis.len() > MAX_IMPORT_APIS {
        return Err(ServerError::validation_failed(
            format!("导入接口数量超出上限（最多 {MAX_IMPORT_APIS} 个）"),
            format!("Imported APIs exceed limit (max {MAX_IMPORT_APIS})"),
        ));
    }
    let mut total_examples_count = 0usize;
    for api in &report.project.apis {
        if api.examples.len() > MAX_IMPORT_EXAMPLES_PER_API {
            return Err(ServerError::validation_failed(
                format!("单接口示例数量超出上限（最多 {MAX_IMPORT_EXAMPLES_PER_API} 个）"),
                format!("Examples per API exceed limit (max {MAX_IMPORT_EXAMPLES_PER_API})"),
            ));
        }
        total_examples_count = total_examples_count.saturating_add(api.examples.len());
        if api.examples.iter().filter(|ex| ex.is_default).count() > 1 {
            return Err(ServerError::validation_failed(
                format!(
                    "接口 `{} {}` 下不允许存在多个默认示例 (is_default)",
                    api.method, api.path
                ),
                format!(
                    "Multiple default examples (`is_default=true`) declared on API `{} {}`",
                    api.method, api.path
                ),
            ));
        }
    }
    if total_examples_count > MAX_IMPORT_TOTAL_EXAMPLES {
        return Err(ServerError::validation_failed(
            format!("导入示例总数超出上限（最多 {MAX_IMPORT_TOTAL_EXAMPLES} 个）"),
            format!("Total imported examples exceed limit (max {MAX_IMPORT_TOTAL_EXAMPLES})"),
        ));
    }

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('simmock_dir_tree:' || $1::text))")
        .bind(project.id)
        .execute(&mut *tx)
        .await?;

    // Load existing directories
    let existing_dirs: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, path FROM simmock_directories WHERE project_id = $1 FOR UPDATE",
    )
    .bind(project.id)
    .fetch_all(&mut *tx)
    .await?;
    let mut dir_by_path: HashMap<String, Uuid> = existing_dirs
        .into_iter()
        .map(|(id, p)| (p, id))
        .collect();

    let mut directories_created: usize = 0;

    // Collect directories from both `report.project.directories` and `api.directory_path`
    let mut all_dir_paths: Vec<String> = report
        .project
        .directories
        .iter()
        .map(|d| normalize_dir_path(d))
        .filter(|d| !d.is_empty())
        .collect();
    for api in &report.project.apis {
        let p = normalize_dir_path(&api.directory_path);
        if !p.is_empty() {
            all_dir_paths.push(p);
        }
    }
    all_dir_paths.sort();
    all_dir_paths.dedup();

    for full_path in all_dir_paths {
        let parts: Vec<&str> = full_path.trim_start_matches('/').split('/').collect();
        let mut prefix = String::new();
        let mut parent_id: Option<Uuid> = None;
        for part in parts {
            if part.is_empty() {
                continue;
            }
            prefix.push('/');
            prefix.push_str(part);
            if let Some(&existing_id) = dir_by_path.get(&prefix) {
                parent_id = Some(existing_id);
                continue;
            }
            let dir_hash = simmock_protocol::canonical_sha256(&json!({
                "parent_id": parent_id,
                "path": &prefix,
                "name": part,
                "sort_order": 0
            }))
            .map_err(|_| ServerError::internal_error())?;

            let new_id: Uuid = sqlx::query_scalar(
                r#"
                INSERT INTO simmock_directories (project_id, parent_id, path, name, sort_order, canonical_hash)
                VALUES ($1, $2, $3, $4, 0, $5)
                RETURNING id
                "#,
            )
            .bind(project.id)
            .bind(parent_id)
            .bind(&prefix)
            .bind(part)
            .bind(&dir_hash)
            .fetch_one(&mut *tx)
            .await?;

            dir_by_path.insert(prefix.clone(), new_id);
            parent_id = Some(new_id);
            directories_created += 1;
        }
    }

    // Load existing APIs for conflict detection
    let existing_apis: Vec<(Uuid, String, String, String)> = sqlx::query_as(
        "SELECT id, protocol, method, path FROM simmock_apis WHERE project_id = $1 FOR UPDATE",
    )
    .bind(project.id)
    .fetch_all(&mut *tx)
    .await?;

    let mut api_by_key: HashMap<(String, String, String), Uuid> = existing_apis
        .into_iter()
        .map(|(id, proto, method, path)| ((proto, method, path), id))
        .collect();

    let mut created_apis: usize = 0;
    let mut updated_apis: usize = 0;
    let mut skipped_apis: usize = 0;
    let mut renamed_apis: usize = 0;
    let mut created_examples: usize = 0;
    let mut overwritten_api_ids: Vec<Uuid> = Vec::new();
    let mut comment_image_oids: Vec<Uuid> = Vec::new();

    let actor_user_id = principal.as_user().map(|u| u.user_id);

    for api in &report.project.apis {
        let protocol_s = protocol_to_str(api.protocol).to_string();
        let method = api.method.trim().to_ascii_uppercase();
        let match_type_s = match_type_to_str(api.match_type);
        let mut path = crate::routers::apis::normalize_api_path(&api.path, &protocol_s, match_type_s);
        let dir_norm = normalize_dir_path(&api.directory_path);
        let directory_id = if dir_norm.is_empty() {
            None
        } else {
            dir_by_path.get(&dir_norm).copied()
        };

        let pre_steps_json =
            serde_json::to_value(&api.pre_steps).map_err(|_| ServerError::internal_error())?;
        let post_steps_json =
            serde_json::to_value(&api.post_steps).map_err(|_| ServerError::internal_error())?;
        let grpc_spec_json = api
            .grpc
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| ServerError::internal_error())?;
        let assertions_json =
            serde_json::to_value(&api.assertions).map_err(|_| ServerError::internal_error())?;

        let key = (protocol_s.clone(), method.clone(), path.clone());
        let target_api_id: Option<(Uuid, bool)> = if let Some(&existing_id) = api_by_key.get(&key) {
            match strategy {
                "skip" => {
                    skipped_apis += 1;
                    None
                }
                "overwrite" => {
                    let api_hash = simmock_protocol::canonical_sha256(&json!({
                        "directory_id": directory_id,
                        "protocol": &protocol_s,
                        "method": &method,
                        "path": &path,
                        "match_type": match_type_s,
                        "priority": api.priority,
                        "sort_order": api.sort_order,
                        "name": api.name.trim(),
                        "description": &api.description,
                        "pre_steps": &pre_steps_json,
                        "post_steps": &post_steps_json,
                        "grpc_spec": &grpc_spec_json,
                        "assertions": &assertions_json
                    }))
                    .map_err(|_| ServerError::internal_error())?;

                    sqlx::query(
                        r#"
                        UPDATE simmock_apis
                        SET directory_id = $1,
                            match_type = $2,
                            priority = $3,
                            sort_order = $4,
                            name = $5,
                            description = $6,
                            pre_steps = $7,
                            post_steps = $8,
                            grpc_spec = $9,
                            assertions = $10,
                            canonical_hash = $11,
                            updated_at = NOW()
                        WHERE id = $12
                        "#,
                    )
                    .bind(directory_id)
                    .bind(match_type_s)
                    .bind(api.priority)
                    .bind(api.sort_order)
                    .bind(api.name.trim())
                    .bind(&api.description)
                    .bind(&pre_steps_json)
                    .bind(&post_steps_json)
                    .bind(&grpc_spec_json)
                    .bind(&assertions_json)
                    .bind(&api_hash)
                    .bind(existing_id)
                    .execute(&mut *tx)
                    .await?;

                    updated_apis += 1;
                    Some((existing_id, true))
                }
                "rename" => {
                    let mut suffix = 2usize;
                    let mut candidate_path = format!("{path}-{suffix}");
                    while api_by_key.contains_key(&(
                        protocol_s.clone(),
                        method.clone(),
                        candidate_path.clone(),
                    )) {
                        suffix += 1;
                        candidate_path = format!("{path}-{suffix}");
                    }
                    path = candidate_path;
                    renamed_apis += 1;
                    Some((Uuid::nil(), false))
                }
                _ => None,
            }
        } else {
            Some((Uuid::nil(), false))
        };

        let Some((maybe_existing_id, is_overwrite)) = target_api_id else {
            continue;
        };

        let api_id = if is_overwrite {
            maybe_existing_id
        } else {
            let api_hash = simmock_protocol::canonical_sha256(&json!({
                "directory_id": directory_id,
                "protocol": &protocol_s,
                "method": &method,
                "path": &path,
                "match_type": match_type_s,
                "priority": api.priority,
                "sort_order": api.sort_order,
                "name": api.name.trim(),
                "description": &api.description,
                "pre_steps": &pre_steps_json,
                "post_steps": &post_steps_json,
                "grpc_spec": &grpc_spec_json,
                "assertions": &assertions_json
            }))
            .map_err(|_| ServerError::internal_error())?;

            let new_api_id: Uuid = sqlx::query_scalar(
                r#"
                INSERT INTO simmock_apis (
                    project_id, directory_id, protocol, method, path, match_type,
                    priority, sort_order, name, description, pre_steps, post_steps,
                    grpc_spec, assertions, canonical_hash
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
                RETURNING id
                "#,
            )
            .bind(project.id)
            .bind(directory_id)
            .bind(&protocol_s)
            .bind(&method)
            .bind(&path)
            .bind(match_type_s)
            .bind(api.priority)
            .bind(api.sort_order)
            .bind(api.name.trim())
            .bind(&api.description)
            .bind(&pre_steps_json)
            .bind(&post_steps_json)
            .bind(&grpc_spec_json)
            .bind(&assertions_json)
            .bind(&api_hash)
            .fetch_one(&mut *tx)
            .await?;

            api_by_key.insert((protocol_s.clone(), method.clone(), path.clone()), new_api_id);
            created_apis += 1;
            new_api_id
        };

        if is_overwrite {
            overwritten_api_ids.push(api_id);
            let old_examples: Vec<(Uuid, Value, i64)> = sqlx::query_as(
                r#"
                SELECT e.id,
                       row_to_json(e),
                       (SELECT COUNT(*) FROM simmock_comments c WHERE c.example_id = e.id)::BIGINT
                FROM simmock_api_examples e
                WHERE e.api_id = $1
                ORDER BY e.sort_order ASC, e.id ASC
                FOR UPDATE OF e
                "#,
            )
            .bind(api_id)
            .fetch_all(&mut *tx)
            .await?;
            let old_ex_ids: Vec<Uuid> = old_examples.iter().map(|(id, _, _)| *id).collect();
            for (old_ex_id, old_ex_snap, deleted_comment_count) in old_examples {
                record_audit_log(
                    &mut *tx,
                    AuditLogEntry::from_principal(&principal, "example.delete", "example")
                        .with_project_id(Some(project.id))
                        .with_target_id(old_ex_id.to_string())
                        .with_snapshot_before(Some(old_ex_snap))
                        .with_snapshot_encryption(&ctx.state.config.master_key)
                        .with_detail(json!({
                            "reason": "import_overwrite",
                            "api_id": api_id,
                            "deleted_comment_count": deleted_comment_count
                        }))
                        .with_request_id(Some(ctx.request_id.clone()))
                        .with_client_ip(ctx.client_ip.clone()),
                )
                .await?;
            }
            let mut oids =
                crate::storage::collect_comment_image_objects_for_examples(&mut tx, &old_ex_ids)
                    .await?;
            comment_image_oids.append(&mut oids);
            sqlx::query("DELETE FROM simmock_api_examples WHERE api_id = $1")
                .bind(api_id)
                .execute(&mut *tx)
                .await?;
        }

        for ex in &api.examples {
            let ex_name = if ex.name.trim().is_empty() {
                "默认响应".to_string()
            } else {
                ex.name.trim().to_string()
            };
            let match_headers = serde_json::to_value(&ex.match_headers)
                .map_err(|_| ServerError::internal_error())?;
            let match_query = serde_json::to_value(&ex.match_query)
                .map_err(|_| ServerError::internal_error())?;
            let match_body = serde_json::to_value(&ex.match_body)
                .map_err(|_| ServerError::internal_error())?;
            let match_path_params = serde_json::to_value(&ex.match_path_params)
                .map_err(|_| ServerError::internal_error())?;
            let ex_pre_steps = serde_json::to_value(&ex.pre_steps)
                .map_err(|_| ServerError::internal_error())?;
            let response_headers = serde_json::to_value(&ex.response_headers)
                .map_err(|_| ServerError::internal_error())?;
            let sse_events = ex
                .sse_events
                .as_ref()
                .map(serde_json::to_value)
                .transpose()
                .map_err(|_| ServerError::internal_error())?;
            let ws_rules = ex
                .ws_rules
                .as_ref()
                .map(serde_json::to_value)
                .transpose()
                .map_err(|_| ServerError::internal_error())?;
            let status_code = i32::from(ex.status_code).clamp(100, 599);
            let response_format = if ex.response_format.trim().is_empty() {
                "json"
            } else {
                ex.response_format.trim()
            };
            let delay_strategy = if ex.delay_strategy.trim().is_empty() {
                "none"
            } else {
                ex.delay_strategy.trim()
            };
            let response_delay = i32::try_from(ex.response_delay).unwrap_or(0);
            let delay_min = (ex.delay_min > 0).then(|| i32::try_from(ex.delay_min).unwrap_or(0));
            let delay_max = (ex.delay_max > 0).then(|| i32::try_from(ex.delay_max).unwrap_or(0));
            let asset_delivery = {
                let d = ex.asset_delivery.trim().to_ascii_lowercase();
                (d == "inline" || d == "attachment").then_some(d)
            };

            let example_id: Uuid = sqlx::query_scalar(
                r#"
                INSERT INTO simmock_api_examples (
                    api_id, name, match_headers, match_query, match_body, match_mode,
                    match_path_params, pre_steps, status_code, response_headers, response_body,
                    response_format, asset_refs, response_delay, delay_strategy, delay_min,
                    delay_max, asset_delivery, is_recorded, is_default, sort_order,
                    sse_events, ws_rules, latest_version_no
                )
                VALUES (
                    $1, $2, $3, $4, $5, $6,
                    $7, $8, $9, $10, $11,
                    $12, '[]'::jsonb, $13, $14, $15,
                    $16, $17, $18, $19, $20,
                    $21, $22, 1
                )
                RETURNING id
                "#,
            )
            .bind(api_id)
            .bind(&ex_name)
            .bind(&match_headers)
            .bind(&match_query)
            .bind(&match_body)
            .bind(match_mode_to_str(ex.match_mode))
            .bind(&match_path_params)
            .bind(&ex_pre_steps)
            .bind(status_code)
            .bind(&response_headers)
            .bind(&ex.response_body)
            .bind(response_format)
            .bind(response_delay)
            .bind(delay_strategy)
            .bind(delay_min)
            .bind(delay_max)
            .bind(&asset_delivery)
            .bind(ex.is_recorded)
            .bind(ex.is_default)
            .bind(ex.sort_order)
            .bind(&sse_events)
            .bind(&ws_rules)
            .fetch_one(&mut *tx)
            .await?;

            let snapshot = json!({
                "name": ex_name,
                "match_headers": match_headers,
                "match_query": match_query,
                "match_body": match_body,
                "match_mode": match_mode_to_str(ex.match_mode),
                "match_path_params": match_path_params,
                "pre_steps": ex_pre_steps,
                "status_code": status_code,
                "response_headers": response_headers,
                "response_body": ex.response_body,
                "response_format": response_format,
                "asset_refs": [],
                "response_delay": response_delay,
                "delay_strategy": delay_strategy,
                "delay_min": delay_min,
                "delay_max": delay_max,
                "asset_delivery": asset_delivery,
                "is_recorded": ex.is_recorded,
                "is_default": ex.is_default,
                "sort_order": ex.sort_order,
                "sse_events": sse_events,
                "ws_rules": ws_rules,
            });

            sqlx::query(
                "INSERT INTO simmock_example_versions (example_id, version_no, snapshot, source, created_by) VALUES ($1, 1, $2, 'manual', $3)",
            )
            .bind(example_id)
            .bind(&snapshot)
            .bind(actor_user_id)
            .execute(&mut *tx)
            .await?;

            created_examples += 1;
        }
    }

    let pending_storage_cleanups =
        crate::storage::reclaim_storage_objects_in_tx(&mut tx, &comment_image_oids).await?;

    let warnings: Vec<String> = report
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message_zh))
        .collect();

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "project.import_openapi", "project")
            .with_project_id(Some(project.id))
            .with_target_id(project.id.to_string())
            .with_detail(json!({
                "strategy": strategy,
                "created_apis": created_apis,
                "updated_apis": updated_apis,
                "skipped_apis": skipped_apis,
                "renamed_apis": renamed_apis,
                "created_examples": created_examples,
                "overwritten_api_ids": overwritten_api_ids
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    for (source, storage_key) in pending_storage_cleanups {
        crate::storage::delete_physical_object_best_effort(
            &ctx.state,
            &source,
            storage_key.as_deref(),
        )
        .await;
    }

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "created_apis": created_apis,
            "updated_apis": updated_apis,
            "skipped_apis": skipped_apis,
            "renamed_apis": renamed_apis,
            "created_examples": created_examples,
            "directories_created": directories_created,
            "apis_created": created_apis,
            "apis_overwritten": updated_apis,
            "apis_skipped": skipped_apis,
            "apis_renamed": renamed_apis,
            "examples_created": created_examples,
            "warnings": warnings
        }),
    ))
}
