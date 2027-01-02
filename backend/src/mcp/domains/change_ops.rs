//! Execution and LIFO undo handlers for all 20 shared `OperationSpec` variants on `simmock-server`.

use std::collections::{BTreeMap, HashMap};

use serde_json::{json, Value};
use simmock_matcher::{templatize, MatchMode, MatchType, TemplatizeOptions};
use simmock_protocol::importers::import_auto;
use simmock_protocol::mcp::{
    scan_forbidden_secrets, AssetTextKind, McpErrorPayload, OperationSpec, RedactOptions,
    VariableTargetScope,
};
use simmock_protocol::{canonical_sha256, BankOperationType, ImportOptions, ProtocolKind};
use sqlx::{FromRow, Postgres, Transaction};
use uuid::Uuid;

use crate::ai::{sha256_hex, validate_http_url};
use crate::auth::AuthPrincipal;
use crate::bank::{validate_bank_key, validate_http_config};
use crate::crypto;
use crate::mcp::domains::{map_server_err, redact_mcp_payload};
use crate::routers::apis::normalize_api_path;
use crate::state::AppState;

const MAX_IMPORT_APIS_MCP: usize = 100;

fn protocol_str(p: ProtocolKind) -> &'static str {
    match p {
        ProtocolKind::Http => "http",
        ProtocolKind::Graphql => "graphql",
        ProtocolKind::Sse => "sse",
        ProtocolKind::Websocket => "websocket",
        ProtocolKind::Grpc => "grpc",
    }
}

fn match_type_str(mt: MatchType) -> &'static str {
    match mt {
        MatchType::Exact => "exact",
        MatchType::Template => "template",
        MatchType::Contains => "contains",
        MatchType::Regex => "regex",
    }
}

fn match_mode_str(mm: MatchMode) -> &'static str {
    match mm {
        MatchMode::All => "all",
        MatchMode::Any => "any",
    }
}

fn normalize_match_mode(raw: &str) -> &'static str {
    if raw.trim().eq_ignore_ascii_case("any") {
        "any"
    } else {
        "all"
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

fn body_value_to_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    }
}

fn resolve_step_uuid(
    raw: &str,
    step_ids: &HashMap<String, Uuid>,
    field: &str,
) -> Result<Uuid, Box<McpErrorPayload>> {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed
        .strip_prefix("$step.")
        .and_then(|s| s.strip_suffix(".id"))
    {
        return step_ids.get(inner).copied().ok_or_else(|| {
            Box::new(McpErrorPayload::new(
                "mcp.invalid_operation_ref",
                format!("引用步骤 '{inner}' 未产生有效 ID"),
                format!("Referenced step '{inner}' did not produce a valid ID"),
                false,
            ))
        });
    }
    Uuid::parse_str(trimmed).map_err(|_| {
        Box::new(McpErrorPayload::invalid_request(format!(
            "Field '{field}' must be a valid UUID or $step.<key>.id reference"
        )))
    })
}

fn resolve_opt_step_uuid(
    opt: &Option<String>,
    step_ids: &HashMap<String, Uuid>,
    field: &str,
) -> Result<Option<Uuid>, Box<McpErrorPayload>> {
    match opt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => resolve_step_uuid(raw, step_ids, field).map(Some),
        None => Ok(None),
    }
}

fn db_err(err: sqlx::Error) -> Box<McpErrorPayload> {
    if let Some(db) = err.as_database_error() {
        if db.code().as_deref() == Some("23505") {
            return Box::new(McpErrorPayload::new(
                "mcp.conflict_digest",
                "目标资源已存在唯一键冲突",
                "Unique constraint conflict while applying change",
                false,
            ));
        }
    }
    Box::new(McpErrorPayload::internal_error())
}

fn not_found(zh: &str, en: &str) -> Box<McpErrorPayload> {
    Box::new(McpErrorPayload::new("mcp.not_found", zh, en, false))
}

fn hash_or_err(val: &Value) -> Result<String, Box<McpErrorPayload>> {
    canonical_sha256(val).map_err(|_| Box::new(McpErrorPayload::internal_error()))
}

fn project_id_for_ref(
    project_map: &HashMap<String, crate::auth::ProjectRecord>,
    project_ref: &str,
) -> Result<Uuid, Box<McpErrorPayload>> {
    project_map
        .get(project_ref)
        .map(|p| p.id)
        .ok_or_else(|| not_found("项目不存在", "Project not found"))
}

async fn load_example_snapshot_row(
    tx: &mut Transaction<'_, Postgres>,
    example_id: Uuid,
) -> Result<Value, Box<McpErrorPayload>> {
    let snap: Option<Value> =
        sqlx::query_scalar("SELECT row_to_json(e) FROM simmock_api_examples e WHERE e.id = $1")
            .bind(example_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_err)?;
    snap.ok_or_else(|| not_found("示例不存在", "Example not found"))
}

async fn insert_example_version_row(
    tx: &mut Transaction<'_, Postgres>,
    example_id: Uuid,
    version_no: i32,
    snapshot: &Value,
    source: &str,
    created_by: Option<Uuid>,
) -> Result<(), Box<McpErrorPayload>> {
    sqlx::query(
        "INSERT INTO simmock_example_versions (example_id, version_no, snapshot, source, created_by)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(example_id)
    .bind(version_no)
    .bind(snapshot)
    .bind(source)
    .bind(created_by)
    .execute(&mut **tx)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// Executes one validated `OperationSpec` inside `tx`, returning `(affected_project_id, snap_before, snap_after)`.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(crate) async fn execute_operation_tx(
    tx: &mut Transaction<'_, Postgres>,
    _state: &AppState,
    principal: &AuthPrincipal,
    project_map: &HashMap<String, crate::auth::ProjectRecord>,
    step_key: &str,
    op: &OperationSpec,
    step_ids: &mut HashMap<String, Uuid>,
    created_ids: &mut BTreeMap<String, String>,
) -> Result<(Option<Uuid>, Value, Value), Box<McpErrorPayload>> {
    let actor_user_id = principal.as_user().map(|u| u.user_id);

    match op {
        OperationSpec::CreateProject {
            code,
            name,
            description,
        } => {
            let owner_id = actor_user_id.ok_or_else(|| {
                Box::new(McpErrorPayload::forbidden_scope(
                    "项目服务令牌禁止创建新项目",
                    "Project tokens cannot create projects",
                ))
            })?;
            let pid: Uuid = sqlx::query_scalar(
                "INSERT INTO simmock_projects (code, name, description, owner_id)
                 VALUES ($1, $2, $3, $4)
                 RETURNING id",
            )
            .bind(code.trim())
            .bind(name.trim())
            .bind(description.as_deref().unwrap_or(""))
            .bind(owner_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(db_err)?;
            sqlx::query(
                "INSERT INTO simmock_project_members (project_id, user_id, role)
                 VALUES ($1, $2, 'owner')",
            )
            .bind(pid)
            .bind(owner_id)
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
            step_ids.insert(step_key.to_owned(), pid);
            created_ids.insert(step_key.to_owned(), pid.to_string());
            Ok((
                Some(pid),
                json!({ "kind": "create_project" }),
                json!({ "kind": "create_project", "project_id": pid }),
            ))
        }
        OperationSpec::UpdateProject {
            project_ref,
            name,
            description,
        } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            #[derive(FromRow)]
            struct ProjSnap {
                name: String,
                description: String,
            }
            let prev = sqlx::query_as::<_, ProjSnap>(
                "SELECT name, description FROM simmock_projects WHERE id = $1 FOR UPDATE",
            )
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_err)?
            .ok_or_else(|| not_found("项目不存在", "Project not found"))?;
            let next_name = name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&prev.name);
            let next_desc = description.as_deref().unwrap_or(&prev.description);
            sqlx::query(
                "UPDATE simmock_projects SET name = $2, description = $3, updated_at = NOW() WHERE id = $1",
            )
            .bind(pid)
            .bind(next_name)
            .bind(next_desc)
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
            Ok((
                Some(pid),
                json!({ "kind": "update_project", "project_id": pid, "name": prev.name, "description": prev.description }),
                json!({ "kind": "update_project", "project_id": pid, "name": next_name, "description": next_desc }),
            ))
        }
        OperationSpec::CreateDirectory {
            project_ref,
            name,
            parent_id,
        } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            let parent_uuid = resolve_opt_step_uuid(parent_id, step_ids, "parent_id")?;
            let clean_name = name.trim();
            if clean_name.is_empty() {
                return Err(Box::new(McpErrorPayload::invalid_request(
                    "Directory name must not be empty",
                )));
            }
            let parent_path = if let Some(par) = parent_uuid {
                let p: Option<String> = sqlx::query_scalar(
                    "SELECT path FROM simmock_directories WHERE id = $1 AND project_id = $2",
                )
                .bind(par)
                .bind(pid)
                .fetch_optional(&mut **tx)
                .await
                .map_err(db_err)?;
                p.ok_or_else(|| not_found("父目录不存在", "Parent directory not found"))?
            } else {
                String::new()
            };
            let full_path = normalize_dir_path(&format!("{parent_path}/{clean_name}"));
            let dhash = hash_or_err(
                &json!({ "parent_id": parent_uuid, "path": &full_path, "name": clean_name, "sort_order": 0 }),
            )?;
            let did: Uuid = sqlx::query_scalar(
                "INSERT INTO simmock_directories (project_id, parent_id, path, name, sort_order, canonical_hash)
                 VALUES ($1, $2, $3, $4, 0, $5)
                 RETURNING id",
            )
            .bind(pid)
            .bind(parent_uuid)
            .bind(&full_path)
            .bind(clean_name)
            .bind(&dhash)
            .fetch_one(&mut **tx)
            .await
            .map_err(db_err)?;
            step_ids.insert(step_key.to_owned(), did);
            created_ids.insert(step_key.to_owned(), did.to_string());
            Ok((
                Some(pid),
                json!({ "kind": "create_directory" }),
                json!({ "kind": "create_directory", "project_id": pid, "id": did }),
            ))
        }
        OperationSpec::UpdateDirectory {
            project_ref,
            directory_id,
            name,
            parent_id,
        } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            let did = resolve_step_uuid(directory_id, step_ids, "directory_id")?;
            #[derive(FromRow)]
            struct DirRow {
                parent_id: Option<Uuid>,
                path: String,
                name: String,
                sort_order: i32,
            }
            let prev = sqlx::query_as::<_, DirRow>(
                "SELECT parent_id, path, name, sort_order FROM simmock_directories WHERE id = $1 AND project_id = $2 FOR UPDATE",
            )
            .bind(did)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_err)?
            .ok_or_else(|| not_found("目录不存在", "Directory not found"))?;
            let next_parent = if parent_id.is_some() {
                resolve_opt_step_uuid(parent_id, step_ids, "parent_id")?
            } else {
                prev.parent_id
            };
            if next_parent == Some(did) {
                return Err(Box::new(McpErrorPayload::invalid_request(
                    "Directory cannot be its own parent",
                )));
            }
            let next_name = name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&prev.name);
            let parent_path = if let Some(par) = next_parent {
                let p: Option<String> = sqlx::query_scalar(
                    "SELECT path FROM simmock_directories WHERE id = $1 AND project_id = $2",
                )
                .bind(par)
                .bind(pid)
                .fetch_optional(&mut **tx)
                .await
                .map_err(db_err)?;
                p.ok_or_else(|| not_found("父目录不存在", "Parent directory not found"))?
            } else {
                String::new()
            };
            if !parent_path.is_empty()
                && (parent_path == prev.path
                    || parent_path.starts_with(&format!("{}/", prev.path)))
            {
                return Err(Box::new(McpErrorPayload::invalid_request(
                    "Directory cannot be moved under itself or one of its descendants",
                )));
            }
            let next_path = normalize_dir_path(&format!("{parent_path}/{next_name}"));
            let mut descendants_before: Vec<Value> = Vec::new();
            if next_path != prev.path {
                let prefix_like = format!(
                    "{}/%",
                    crate::routers::escape_like_pattern(&prev.path)
                );
                let desc_rows: Vec<(Uuid, String)> = sqlx::query_as(
                    "SELECT id, path FROM simmock_directories
                     WHERE project_id = $1 AND path LIKE $2 ESCAPE '\\'
                     FOR UPDATE",
                )
                .bind(pid)
                .bind(&prefix_like)
                .fetch_all(&mut **tx)
                .await
                .map_err(db_err)?;
                for (desc_id, desc_path) in desc_rows {
                    descendants_before.push(json!({ "id": desc_id, "path": desc_path }));
                    if let Some(rest) = desc_path.strip_prefix(&prev.path) {
                        let new_desc_path = format!("{next_path}{rest}");
                        sqlx::query(
                            "UPDATE simmock_directories SET path = $2, updated_at = NOW() WHERE id = $1",
                        )
                        .bind(desc_id)
                        .bind(&new_desc_path)
                        .execute(&mut **tx)
                        .await
                        .map_err(db_err)?;
                    }
                }
            }
            let dhash = hash_or_err(
                &json!({ "parent_id": next_parent, "path": &next_path, "name": next_name, "sort_order": prev.sort_order }),
            )?;
            sqlx::query(
                "UPDATE simmock_directories
                 SET parent_id = $2, path = $3, name = $4, canonical_hash = $5, updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(did)
            .bind(next_parent)
            .bind(&next_path)
            .bind(next_name)
            .bind(&dhash)
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
            Ok((
                Some(pid),
                json!({ "kind": "update_directory", "project_id": pid, "id": did, "parent_id": prev.parent_id, "path": prev.path, "name": prev.name, "sort_order": prev.sort_order, "descendants": descendants_before }),
                json!({ "kind": "update_directory", "project_id": pid, "id": did }),
            ))
        }
        OperationSpec::DeleteDirectory {
            project_ref,
            directory_id,
        } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            let did = resolve_step_uuid(directory_id, step_ids, "directory_id")?;
            let snap: Option<Value> = sqlx::query_scalar(
                "SELECT row_to_json(d) FROM simmock_directories d WHERE d.id = $1 AND d.project_id = $2 FOR UPDATE",
            )
            .bind(did)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_err)?;
            let snap = snap.ok_or_else(|| not_found("目录不存在", "Directory not found"))?;
            let root_path = snap["path"].as_str().unwrap_or("");
            let prefix_like = format!("{}/%", crate::routers::escape_like_pattern(root_path));
            let descendants: Vec<Value> = sqlx::query_scalar(
                "SELECT row_to_json(d) FROM simmock_directories d
                 WHERE d.project_id = $1 AND d.path LIKE $2 ESCAPE '\\'
                 ORDER BY d.path ASC
                 FOR UPDATE",
            )
            .bind(pid)
            .bind(&prefix_like)
            .fetch_all(&mut **tx)
            .await
            .map_err(db_err)?;
            let mut all_dir_ids: Vec<Uuid> = vec![did];
            for d in &descendants {
                if let Some(sub_id) = d["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()) {
                    all_dir_ids.push(sub_id);
                }
            }
            let linked_apis: Vec<(Uuid, Option<Uuid>)> = sqlx::query_as(
                "SELECT id, directory_id FROM simmock_apis
                 WHERE project_id = $1 AND directory_id = ANY($2)
                 FOR UPDATE",
            )
            .bind(pid)
            .bind(&all_dir_ids)
            .fetch_all(&mut **tx)
            .await
            .map_err(db_err)?;
            let api_links: Vec<Value> = linked_apis
                .into_iter()
                .map(|(aid, d_id)| json!({ "api_id": aid, "directory_id": d_id }))
                .collect();
            sqlx::query("DELETE FROM simmock_directories WHERE id = $1 AND project_id = $2")
                .bind(did)
                .bind(pid)
                .execute(&mut **tx)
                .await
                .map_err(db_err)?;
            Ok((
                Some(pid),
                json!({ "kind": "delete_directory", "project_id": pid, "row": snap, "descendants": descendants, "api_links": api_links }),
                json!({ "kind": "delete_directory", "project_id": pid, "id": did }),
            ))
        }
        OperationSpec::CreateApi { project_ref, spec } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            let dir_id = resolve_opt_step_uuid(&spec.directory_id, step_ids, "directory_id")?;
            if let Some(did) = dir_id {
                ensure_directory_in_project(tx, did, pid).await?;
            }
            let proto = protocol_str(spec.protocol);
            let method = spec.method.trim().to_ascii_uppercase();
            let path = normalize_api_path(&spec.path, proto, "exact");
            let grpc_spec = if spec.grpc_service.is_some() || spec.grpc_method.is_some() {
                Some(json!({
                    "service": spec.grpc_service,
                    "method": spec.grpc_method,
                }))
            } else {
                None
            };
            let desc = spec.description.as_deref().unwrap_or("");
            let ahash = hash_or_err(&json!({
                "directory_id": dir_id,
                "protocol": proto,
                "method": &method,
                "path": &path,
                "match_type": "exact",
                "priority": 0,
                "sort_order": 0,
                "name": spec.name.trim(),
                "description": desc,
                "pre_steps": [],
                "post_steps": [],
                "grpc_spec": grpc_spec,
                "assertions": [],
            }))?;
            let aid: Uuid = sqlx::query_scalar(
                "INSERT INTO simmock_apis (
                    project_id, directory_id, protocol, method, path, match_type,
                    priority, sort_order, name, description, pre_steps, post_steps,
                    grpc_spec, assertions, canonical_hash
                 )
                 VALUES ($1, $2, $3, $4, $5, 'exact', 0, 0, $6, $7, '[]'::jsonb, '[]'::jsonb, $8, '[]'::jsonb, $9)
                 RETURNING id",
            )
            .bind(pid)
            .bind(dir_id)
            .bind(proto)
            .bind(&method)
            .bind(&path)
            .bind(spec.name.trim())
            .bind(desc)
            .bind(&grpc_spec)
            .bind(&ahash)
            .fetch_one(&mut **tx)
            .await
            .map_err(db_err)?;
            step_ids.insert(step_key.to_owned(), aid);
            created_ids.insert(step_key.to_owned(), aid.to_string());
            Ok((
                Some(pid),
                json!({ "kind": "create_api" }),
                json!({ "kind": "create_api", "project_id": pid, "id": aid }),
            ))
        }
        OperationSpec::UpdateApi {
            project_ref,
            api_id,
            patch,
        } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            let aid = resolve_step_uuid(api_id, step_ids, "api_id")?;
            let prev: Option<Value> = sqlx::query_scalar(
                "SELECT row_to_json(a) FROM simmock_apis a WHERE a.id = $1 AND a.project_id = $2 FOR UPDATE",
            )
            .bind(aid)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_err)?;
            let prev = prev.ok_or_else(|| not_found("接口不存在", "API not found"))?;
            let proto = prev["protocol"].as_str().unwrap_or("http");
            let next_name = patch
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| prev["name"].as_str().unwrap_or(""));
            let next_method = patch
                .method
                .as_deref()
                .map(|m| m.trim().to_ascii_uppercase())
                .unwrap_or_else(|| prev["method"].as_str().unwrap_or("GET").to_owned());
            let next_path = patch
                .path
                .as_deref()
                .map(|p| normalize_api_path(p, proto, prev["match_type"].as_str().unwrap_or("exact")))
                .unwrap_or_else(|| prev["path"].as_str().unwrap_or("/").to_owned());
            let next_dir = if patch.directory_id.is_some() {
                let d = resolve_opt_step_uuid(&patch.directory_id, step_ids, "directory_id")?;
                if let Some(did) = d {
                    ensure_directory_in_project(tx, did, pid).await?;
                }
                d
            } else {
                prev["directory_id"]
                    .as_str()
                    .and_then(|s| Uuid::parse_str(s).ok())
            };
            let next_desc = patch
                .description
                .as_deref()
                .unwrap_or_else(|| prev["description"].as_str().unwrap_or(""));
            sqlx::query(
                "UPDATE simmock_apis
                 SET name = $2, method = $3, path = $4, directory_id = $5, description = $6, updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(aid)
            .bind(next_name)
            .bind(&next_method)
            .bind(&next_path)
            .bind(next_dir)
            .bind(next_desc)
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
            Ok((
                Some(pid),
                json!({ "kind": "update_api", "project_id": pid, "id": aid, "row": prev }),
                json!({ "kind": "update_api", "project_id": pid, "id": aid }),
            ))
        }
        OperationSpec::DeleteApi {
            project_ref,
            api_id,
        } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            let aid = resolve_step_uuid(api_id, step_ids, "api_id")?;
            let prev: Option<Value> = sqlx::query_scalar(
                "SELECT row_to_json(a) FROM simmock_apis a WHERE a.id = $1 AND a.project_id = $2 FOR UPDATE",
            )
            .bind(aid)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_err)?;
            let prev = prev.ok_or_else(|| not_found("接口不存在", "API not found"))?;
            let examples: Vec<Value> = sqlx::query_scalar(
                "SELECT row_to_json(e) FROM simmock_api_examples e WHERE e.api_id = $1 ORDER BY sort_order ASC, id ASC",
            )
            .bind(aid)
            .fetch_all(&mut **tx)
            .await
            .map_err(db_err)?;
            let example_versions: Vec<Value> = sqlx::query_scalar(
                "SELECT row_to_json(v) FROM simmock_example_versions v
                 INNER JOIN simmock_api_examples e ON e.id = v.example_id
                 WHERE e.api_id = $1
                 ORDER BY v.example_id ASC, v.version_no ASC",
            )
            .bind(aid)
            .fetch_all(&mut **tx)
            .await
            .map_err(db_err)?;
            sqlx::query("DELETE FROM simmock_apis WHERE id = $1 AND project_id = $2")
                .bind(aid)
                .bind(pid)
                .execute(&mut **tx)
                .await
                .map_err(db_err)?;
            Ok((
                Some(pid),
                json!({ "kind": "delete_api", "project_id": pid, "row": prev, "examples": examples, "example_versions": example_versions }),
                json!({ "kind": "delete_api", "project_id": pid, "id": aid }),
            ))
        }
        OperationSpec::CreateExample {
            project_ref,
            api_id,
            spec,
        } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            let aid = resolve_step_uuid(api_id, step_ids, "api_id")?;
            let owns: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM simmock_apis WHERE id = $1 AND project_id = $2 LIMIT 1",
            )
            .bind(aid)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_err)?;
            if owns.is_none() {
                return Err(not_found("接口不存在", "API not found in project"));
            }
            let match_headers = serde_json::to_value(&spec.match_headers).unwrap_or_else(|_| json!({}));
            let match_query = serde_json::to_value(&spec.match_query).unwrap_or_else(|_| json!({}));
            let match_body = spec.match_body.clone().unwrap_or_else(|| json!({}));
            let match_path_params =
                serde_json::to_value(&spec.match_path_params).unwrap_or_else(|_| json!({}));
            let response_headers =
                serde_json::to_value(&spec.response_headers).unwrap_or_else(|_| json!({}));
            let response_body = body_value_to_text(&spec.response_body);
            let response_format = if serde_json::from_str::<Value>(&response_body).is_ok() {
                "json"
            } else {
                "text"
            };
            let status_code = i32::from(spec.status_code).clamp(100, 599);
            let delay = i32::try_from(spec.delay_ms.unwrap_or(0)).unwrap_or(0);
            let sort_order = spec.priority.unwrap_or(0);
            let match_mode = normalize_match_mode(&spec.match_mode);

            let ex_id: Uuid = sqlx::query_scalar(
                "INSERT INTO simmock_api_examples (
                    api_id, name, match_headers, match_query, match_body, match_mode,
                    match_path_params, pre_steps, status_code, response_headers, response_body,
                    response_format, asset_refs, response_delay, delay_strategy, is_recorded,
                    is_default, sort_order, latest_version_no
                 )
                 VALUES (
                    $1, $2, $3, $4, $5, $6,
                    $7, '[]'::jsonb, $8, $9, $10,
                    $11, '[]'::jsonb, $12, 'none', FALSE,
                    FALSE, $13, 1
                 )
                 RETURNING id",
            )
            .bind(aid)
            .bind(spec.name.trim())
            .bind(&match_headers)
            .bind(&match_query)
            .bind(&match_body)
            .bind(match_mode)
            .bind(&match_path_params)
            .bind(status_code)
            .bind(&response_headers)
            .bind(&response_body)
            .bind(response_format)
            .bind(delay)
            .bind(sort_order)
            .fetch_one(&mut **tx)
            .await
            .map_err(db_err)?;

            let snap = load_example_snapshot_row(tx, ex_id).await?;
            insert_example_version_row(tx, ex_id, 1, &snap, "manual", actor_user_id).await?;
            step_ids.insert(step_key.to_owned(), ex_id);
            created_ids.insert(step_key.to_owned(), ex_id.to_string());
            Ok((
                Some(pid),
                json!({ "kind": "create_example" }),
                json!({ "kind": "create_example", "project_id": pid, "id": ex_id }),
            ))
        }
        OperationSpec::UpdateExample {
            project_ref,
            example_id,
            patch,
        } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            let ex_id = resolve_step_uuid(example_id, step_ids, "example_id")?;
            let owns: Option<Uuid> = sqlx::query_scalar(
                "SELECT e.id FROM simmock_api_examples e
                 JOIN simmock_apis a ON a.id = e.api_id
                 WHERE e.id = $1 AND a.project_id = $2
                 FOR UPDATE OF e",
            )
            .bind(ex_id)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_err)?;
            if owns.is_none() {
                return Err(not_found("示例不存在", "Example not found in project"));
            }
            let prev = load_example_snapshot_row(tx, ex_id).await?;
            let next_name = patch
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| prev["name"].as_str().unwrap_or(""));
            let next_status = patch
                .status_code
                .map(|c| i32::from(c).clamp(100, 599))
                .unwrap_or_else(|| prev["status_code"].as_i64().unwrap_or(200) as i32);
            let next_mh = patch
                .match_headers
                .as_ref()
                .and_then(|m| serde_json::to_value(m).ok())
                .unwrap_or_else(|| prev["match_headers"].clone());
            let next_mq = patch
                .match_query
                .as_ref()
                .and_then(|m| serde_json::to_value(m).ok())
                .unwrap_or_else(|| prev["match_query"].clone());
            let next_mb = patch
                .match_body
                .clone()
                .unwrap_or_else(|| prev["match_body"].clone());
            let next_rh = patch
                .response_headers
                .as_ref()
                .and_then(|m| serde_json::to_value(m).ok())
                .unwrap_or_else(|| prev["response_headers"].clone());
            let next_rb = patch
                .response_body
                .as_ref()
                .map(body_value_to_text)
                .unwrap_or_else(|| prev["response_body"].as_str().unwrap_or("").to_owned());
            let next_delay = patch
                .delay_ms
                .map(|d| i32::try_from(d).unwrap_or(0))
                .unwrap_or_else(|| prev["response_delay"].as_i64().unwrap_or(0) as i32);
            let next_sort = patch
                .priority
                .unwrap_or_else(|| prev["sort_order"].as_i64().unwrap_or(0) as i32);
            let next_ver = prev["latest_version_no"].as_i64().unwrap_or(0) as i32 + 1;

            sqlx::query(
                "UPDATE simmock_api_examples
                 SET name = $2, status_code = $3, match_headers = $4, match_query = $5,
                     match_body = $6, response_headers = $7, response_body = $8,
                     response_delay = $9, sort_order = $10, latest_version_no = $11, updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(ex_id)
            .bind(next_name)
            .bind(next_status)
            .bind(&next_mh)
            .bind(&next_mq)
            .bind(&next_mb)
            .bind(&next_rh)
            .bind(&next_rb)
            .bind(next_delay)
            .bind(next_sort)
            .bind(next_ver)
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;

            let next_snap = load_example_snapshot_row(tx, ex_id).await?;
            insert_example_version_row(tx, ex_id, next_ver, &next_snap, "manual", actor_user_id)
                .await?;
            Ok((
                Some(pid),
                json!({ "kind": "update_example", "project_id": pid, "id": ex_id, "row": prev }),
                json!({ "kind": "update_example", "project_id": pid, "id": ex_id }),
            ))
        }
        OperationSpec::DeleteExample {
            project_ref,
            example_id,
        } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            let ex_id = resolve_step_uuid(example_id, step_ids, "example_id")?;
            let owns: Option<Uuid> = sqlx::query_scalar(
                "SELECT e.id FROM simmock_api_examples e
                 JOIN simmock_apis a ON a.id = e.api_id
                 WHERE e.id = $1 AND a.project_id = $2
                 FOR UPDATE OF e",
            )
            .bind(ex_id)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_err)?;
            if owns.is_none() {
                return Err(not_found("示例不存在", "Example not found in project"));
            }
            let prev = load_example_snapshot_row(tx, ex_id).await?;
            let versions: Vec<Value> = sqlx::query_scalar(
                "SELECT row_to_json(v) FROM simmock_example_versions v
                 WHERE v.example_id = $1 ORDER BY v.version_no ASC",
            )
            .bind(ex_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(db_err)?;
            sqlx::query("DELETE FROM simmock_api_examples WHERE id = $1")
                .bind(ex_id)
                .execute(&mut **tx)
                .await
                .map_err(db_err)?;
            Ok((
                Some(pid),
                json!({ "kind": "delete_example", "project_id": pid, "row": prev, "versions": versions }),
                json!({ "kind": "delete_example", "project_id": pid, "id": ex_id }),
            ))
        }
        OperationSpec::RollbackExampleVersion {
            project_ref,
            example_id,
            version_no,
        } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            let ex_id = resolve_step_uuid(example_id, step_ids, "example_id")?;
            let owns: Option<Uuid> = sqlx::query_scalar(
                "SELECT e.id FROM simmock_api_examples e
                 JOIN simmock_apis a ON a.id = e.api_id
                 WHERE e.id = $1 AND a.project_id = $2
                 FOR UPDATE OF e",
            )
            .bind(ex_id)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_err)?;
            if owns.is_none() {
                return Err(not_found("示例不存在", "Example not found in project"));
            }
            let prev = load_example_snapshot_row(tx, ex_id).await?;
            let target_snap: Option<Value> = sqlx::query_scalar(
                "SELECT snapshot FROM simmock_example_versions WHERE example_id = $1 AND version_no = $2",
            )
            .bind(ex_id)
            .bind(*version_no as i32)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_err)?;
            let target_snap = target_snap.ok_or_else(|| {
                not_found("目标示例历史版本不存在", "Target example version not found")
            })?;
            let next_ver = prev["latest_version_no"].as_i64().unwrap_or(0) as i32 + 1;
            apply_example_snapshot_row(tx, ex_id, &target_snap, next_ver).await?;
            insert_example_version_row(
                tx,
                ex_id,
                next_ver,
                &target_snap,
                "rollback",
                actor_user_id,
            )
            .await?;
            Ok((
                Some(pid),
                json!({ "kind": "update_example", "project_id": pid, "id": ex_id, "row": prev }),
                json!({ "kind": "update_example", "project_id": pid, "id": ex_id }),
            ))
        }
        OperationSpec::CreateBankOperation { project_ref, spec } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            let op_key = validate_bank_key(&spec.key, "操作 key", "key").map_err(map_server_err)?;
            let set_id: Uuid = sqlx::query_scalar(
                "SELECT id FROM simmock_bank_variable_sets WHERE project_id = $1 AND owner_user_id IS NULL AND slug = $2 LIMIT 1",
            )
            .bind(pid)
            .bind(spec.set_slug.trim())
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_err)?
            .ok_or_else(|| not_found("数据银行变量集不存在", "Bank variable set not found"))?;
            let capture_rules = serde_json::to_value(&spec.extract_rules).unwrap_or_else(|_| json!([]));
            let is_write = !spec.read_only;

            let (op_type_s, ds_id, sql_text, redis_cmd, redis_args, http_cfg) = match spec.op_type {
                BankOperationType::DbQuery => {
                    let (ds, managed, preset): (Uuid, bool, Option<Uuid>) = sqlx::query_as(
                        "SELECT id, managed_by_server, preset_id FROM simmock_data_sources WHERE project_id = $1 AND key = $2 LIMIT 1",
                    )
                    .bind(pid)
                    .bind(spec.datasource_key.trim())
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(db_err)?
                    .ok_or_else(|| not_found("数据源不存在", "Datasource not found"))?;
                    if is_write && (managed || preset.is_some()) {
                        return Err(Box::new(McpErrorPayload::forbidden_scope(
                            "系统预设数据源禁止创建写入操作",
                            "Server-managed preset datasources forbid write operations",
                        )));
                    }
                    ("db_query", Some(ds), Some(spec.statement.clone()), None, None, None)
                }
                BankOperationType::RedisCmd => {
                    let (ds, managed, preset): (Uuid, bool, Option<Uuid>) = sqlx::query_as(
                        "SELECT id, managed_by_server, preset_id FROM simmock_data_sources WHERE project_id = $1 AND key = $2 LIMIT 1",
                    )
                    .bind(pid)
                    .bind(spec.datasource_key.trim())
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(db_err)?
                    .ok_or_else(|| not_found("数据源不存在", "Datasource not found"))?;
                    if is_write && (managed || preset.is_some()) {
                        return Err(Box::new(McpErrorPayload::forbidden_scope(
                            "系统预设数据源禁止创建写入操作",
                            "Server-managed preset datasources forbid write operations",
                        )));
                    }
                    let mut parts = spec.statement.split_whitespace();
                    let cmd = parts.next().unwrap_or("GET").to_ascii_uppercase();
                    let args: Vec<String> = parts.map(str::to_owned).collect();
                    (
                        "redis_cmd",
                        Some(ds),
                        None,
                        Some(cmd),
                        Some(json!(args)),
                        None,
                    )
                }
                BankOperationType::HttpCall => {
                    let parsed: Value = serde_json::from_str(&spec.statement).map_err(|e| {
                        Box::new(McpErrorPayload::invalid_request(format!(
                            "http_call statement must be valid JSON http_config: {e}"
                        )))
                    })?;
                    if !scan_forbidden_secrets(&parsed).is_empty() {
                        return Err(Box::new(McpErrorPayload::new(
                            "mcp.secret_forbidden",
                            "http_config 包含禁止写入的明文密钥",
                            "http_config contains forbidden plaintext secrets",
                            false,
                        )));
                    }
                    validate_http_config(&parsed).map_err(map_server_err)?;
                    ("http_call", None, None, None, None, Some(parsed))
                }
            };

            let op_id: Uuid = sqlx::query_scalar(
                "INSERT INTO simmock_bank_operations (
                    project_id, set_id, key, name, op_type, datasource_id,
                    sql_text, redis_command, redis_args, http_config,
                    capture_rules, is_write
                 )
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
                 RETURNING id",
            )
            .bind(pid)
            .bind(set_id)
            .bind(&op_key)
            .bind(spec.name.trim())
            .bind(op_type_s)
            .bind(ds_id)
            .bind(&sql_text)
            .bind(&redis_cmd)
            .bind(&redis_args)
            .bind(&http_cfg)
            .bind(&capture_rules)
            .bind(is_write)
            .fetch_one(&mut **tx)
            .await
            .map_err(db_err)?;
            step_ids.insert(step_key.to_owned(), op_id);
            created_ids.insert(step_key.to_owned(), op_id.to_string());
            Ok((
                Some(pid),
                json!({ "kind": "create_bank_operation" }),
                json!({ "kind": "create_bank_operation", "project_id": pid, "id": op_id }),
            ))
        }
        OperationSpec::UpdateBankOperation {
            project_ref,
            operation_id,
            patch,
        } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            let op_id = resolve_step_uuid(operation_id, step_ids, "operation_id")?;
            let prev: Option<Value> = sqlx::query_scalar(
                "SELECT row_to_json(o) FROM simmock_bank_operations o WHERE o.id = $1 AND o.project_id = $2 FOR UPDATE",
            )
            .bind(op_id)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_err)?;
            let prev = prev.ok_or_else(|| not_found("数据银行操作不存在", "Bank operation not found"))?;
            let next_name = patch
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| prev["name"].as_str().unwrap_or(""));
            let next_is_write = patch
                .read_only
                .map(|ro| !ro)
                .unwrap_or_else(|| prev["is_write"].as_bool().unwrap_or(false));
            let next_capture = patch
                .extract_rules
                .as_ref()
                .and_then(|r| serde_json::to_value(r).ok())
                .unwrap_or_else(|| prev["capture_rules"].clone());
            let op_type = prev["op_type"].as_str().unwrap_or("db_query");
            let mut next_sql = prev["sql_text"].as_str().map(str::to_owned);
            let mut next_redis_cmd = prev["redis_command"].as_str().map(str::to_owned);
            let mut next_redis_args = prev.get("redis_args").cloned().filter(|v| !v.is_null());
            let mut next_http = prev.get("http_config").cloned().filter(|v| !v.is_null());
            if let Some(stmt) = patch.statement.as_deref() {
                if op_type == "http_call" {
                    let parsed: Value = serde_json::from_str(stmt).map_err(|e| {
                        Box::new(McpErrorPayload::invalid_request(format!(
                            "Invalid http_call JSON: {e}"
                        )))
                    })?;
                    if !scan_forbidden_secrets(&parsed).is_empty() {
                        return Err(Box::new(McpErrorPayload::new(
                            "mcp.secret_forbidden",
                            "http_config 包含禁止写入的明文密钥",
                            "http_config contains forbidden plaintext secrets",
                            false,
                        )));
                    }
                    validate_http_config(&parsed).map_err(map_server_err)?;
                    next_http = Some(parsed);
                } else if op_type == "redis_cmd" {
                    let mut parts = stmt.split_whitespace();
                    let cmd = parts.next().unwrap_or("GET").to_ascii_uppercase();
                    let args: Vec<String> = parts.map(str::to_owned).collect();
                    next_sql = None;
                    next_redis_cmd = Some(cmd);
                    next_redis_args = Some(json!(args));
                } else {
                    next_sql = Some(stmt.to_owned());
                }
            }
            if next_is_write {
                if let Some(ds_id) = prev["datasource_id"].as_str().and_then(|s| Uuid::parse_str(s).ok()) {
                    let preset_check: Option<(bool, Option<Uuid>)> = sqlx::query_as(
                        "SELECT managed_by_server, preset_id FROM simmock_data_sources WHERE id = $1",
                    )
                    .bind(ds_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(db_err)?;
                    if matches!(preset_check, Some((true, _)) | Some((_, Some(_)))) {
                        return Err(Box::new(McpErrorPayload::forbidden_scope(
                            "系统预设数据源禁止改为写入操作",
                            "Server-managed preset datasources cannot be switched to write mode",
                        )));
                    }
                }
            }
            sqlx::query(
                "UPDATE simmock_bank_operations
                 SET name = $2, sql_text = $3, redis_command = $4, redis_args = $5,
                     http_config = $6, capture_rules = $7, is_write = $8, updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(op_id)
            .bind(next_name)
            .bind(&next_sql)
            .bind(&next_redis_cmd)
            .bind(&next_redis_args)
            .bind(&next_http)
            .bind(&next_capture)
            .bind(next_is_write)
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
            Ok((
                Some(pid),
                json!({ "kind": "update_bank_operation", "project_id": pid, "id": op_id, "row": prev }),
                json!({ "kind": "update_bank_operation", "project_id": pid, "id": op_id }),
            ))
        }
        OperationSpec::DeleteBankOperation {
            project_ref,
            operation_id,
        } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            let op_id = resolve_step_uuid(operation_id, step_ids, "operation_id")?;
            let prev: Option<Value> = sqlx::query_scalar(
                "SELECT row_to_json(o) FROM simmock_bank_operations o WHERE o.id = $1 AND o.project_id = $2 FOR UPDATE",
            )
            .bind(op_id)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_err)?;
            let prev = prev.ok_or_else(|| not_found("数据银行操作不存在", "Bank operation not found"))?;
            sqlx::query("DELETE FROM simmock_bank_operations WHERE id = $1 AND project_id = $2")
                .bind(op_id)
                .bind(pid)
                .execute(&mut **tx)
                .await
                .map_err(db_err)?;
            Ok((
                Some(pid),
                json!({ "kind": "delete_bank_operation", "project_id": pid, "row": prev }),
                json!({ "kind": "delete_bank_operation", "project_id": pid, "id": op_id }),
            ))
        }
        OperationSpec::UpsertVariable {
            project_ref,
            scope,
            key,
            value,
            description,
        } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            match scope {
                VariableTargetScope::ProjectEnv { env_slug } => {
                    let row: Option<(Uuid, Value)> = sqlx::query_as(
                        "SELECT id, variables_json FROM simmock_environments WHERE project_id = $1 AND slug = $2 FOR UPDATE",
                    )
                    .bind(pid)
                    .bind(env_slug)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(db_err)?;
                    let (env_id, prev_vars) = row
                        .ok_or_else(|| not_found("环境不存在", "Environment not found"))?;
                    let mut list = prev_vars.as_array().cloned().unwrap_or_default();
                    let mut found = false;
                    for item in &mut list {
                        if item.get("key").and_then(Value::as_str) == Some(key) {
                            if item.get("is_secret").and_then(Value::as_bool) == Some(true) {
                                return Err(Box::new(McpErrorPayload::new(
                                    "mcp.secret_forbidden",
                                    "禁止修改密钥环境变量",
                                    "Cannot modify secret environment variable via MCP",
                                    false,
                                )));
                            }
                            if let Some(obj) = item.as_object_mut() {
                                obj.insert("value".to_owned(), Value::String(value.clone()));
                                obj.insert("is_secret".to_owned(), Value::Bool(false));
                                if let Some(d) = description {
                                    obj.insert("description".to_owned(), Value::String(d.clone()));
                                }
                            }
                            found = true;
                            break;
                        }
                    }
                    if !found {
                        list.push(json!({
                            "key": key,
                            "value": value,
                            "is_secret": false,
                            "description": description.as_deref().unwrap_or(""),
                        }));
                    }
                    let next_vars = Value::Array(list);
                    sqlx::query(
                        "UPDATE simmock_environments SET variables_json = $2, updated_at = NOW() WHERE id = $1",
                    )
                    .bind(env_id)
                    .bind(&next_vars)
                    .execute(&mut **tx)
                    .await
                    .map_err(db_err)?;
                    Ok((
                        Some(pid),
                        json!({ "kind": "env_vars", "project_id": pid, "env_id": env_id, "variables_json": prev_vars }),
                        json!({ "kind": "env_vars", "project_id": pid, "env_id": env_id }),
                    ))
                }
                VariableTargetScope::BankSet { set_slug } => {
                    let set_id: Uuid = sqlx::query_scalar(
                        "SELECT id FROM simmock_bank_variable_sets WHERE project_id = $1 AND owner_user_id IS NULL AND slug = $2 LIMIT 1",
                    )
                    .bind(pid)
                    .bind(set_slug)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(db_err)?
                    .ok_or_else(|| not_found("数据银行变量集不存在", "Bank variable set not found"))?;
                    let prev: Option<Value> = sqlx::query_scalar(
                        "SELECT row_to_json(v) FROM simmock_bank_variables v WHERE v.set_id = $1 AND v.key = $2 FOR UPDATE",
                    )
                    .bind(set_id)
                    .bind(key)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(db_err)?;
                    if prev.as_ref().and_then(|v| v["is_secret"].as_bool()) == Some(true) {
                        return Err(Box::new(McpErrorPayload::new(
                            "mcp.secret_forbidden",
                            "禁止修改密钥数据银行变量",
                            "Cannot modify secret bank variable via MCP",
                            false,
                        )));
                    }
                    let var_id: Uuid = if let Some(ref p) = prev {
                        let id = Uuid::parse_str(p["id"].as_str().unwrap_or("")).map_err(|_| {
                            Box::new(McpErrorPayload::internal_error())
                        })?;
                        sqlx::query(
                            "UPDATE simmock_bank_variables
                             SET value = $2, description = $3, is_secret = FALSE, secrets_ciphertext = NULL, updated_at = NOW()
                             WHERE id = $1",
                        )
                        .bind(id)
                        .bind(value)
                        .bind(description.as_deref().unwrap_or(""))
                        .execute(&mut **tx)
                        .await
                        .map_err(db_err)?;
                        id
                    } else {
                        sqlx::query_scalar(
                            "INSERT INTO simmock_bank_variables (project_id, set_id, key, name, value, is_secret, secrets_ciphertext, source, description)
                             VALUES ($1, $2, $3, $3, $4, FALSE, NULL, 'manual', $5)
                             RETURNING id",
                        )
                        .bind(pid)
                        .bind(set_id)
                        .bind(key)
                        .bind(value)
                        .bind(description.as_deref().unwrap_or(""))
                        .fetch_one(&mut **tx)
                        .await
                        .map_err(db_err)?
                    };
                    Ok((
                        Some(pid),
                        json!({ "kind": "bank_var", "project_id": pid, "id": var_id, "prev_row": prev }),
                        json!({ "kind": "bank_var", "project_id": pid, "id": var_id }),
                    ))
                }
                VariableTargetScope::PersonalEnv { .. } => Err(Box::new(McpErrorPayload::new(
                    "mcp.invalid_operation_ref",
                    "个人环境作用域仅在桌面端支持",
                    "personal_env variable scope is Desktop-only",
                    false,
                ))),
            }
        }
        OperationSpec::DeleteVariable {
            project_ref,
            scope,
            key,
        } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            match scope {
                VariableTargetScope::ProjectEnv { env_slug } => {
                    let row: Option<(Uuid, Value)> = sqlx::query_as(
                        "SELECT id, variables_json FROM simmock_environments WHERE project_id = $1 AND slug = $2 FOR UPDATE",
                    )
                    .bind(pid)
                    .bind(env_slug)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(db_err)?;
                    let (env_id, prev_vars) = row
                        .ok_or_else(|| not_found("环境不存在", "Environment not found"))?;
                    let mut list = prev_vars.as_array().cloned().unwrap_or_default();
                    if list.iter().any(|item| {
                        item.get("key").and_then(Value::as_str) == Some(key)
                            && item.get("is_secret").and_then(Value::as_bool) == Some(true)
                    }) {
                        return Err(Box::new(McpErrorPayload::new(
                            "mcp.secret_forbidden",
                            "禁止删除密钥环境变量",
                            "Cannot delete secret environment variable via MCP",
                            false,
                        )));
                    }
                    list.retain(|item| item.get("key").and_then(Value::as_str) != Some(key));
                    sqlx::query(
                        "UPDATE simmock_environments SET variables_json = $2, updated_at = NOW() WHERE id = $1",
                    )
                    .bind(env_id)
                    .bind(Value::Array(list))
                    .execute(&mut **tx)
                    .await
                    .map_err(db_err)?;
                    Ok((
                        Some(pid),
                        json!({ "kind": "env_vars", "project_id": pid, "env_id": env_id, "variables_json": prev_vars }),
                        json!({ "kind": "env_vars", "project_id": pid, "env_id": env_id }),
                    ))
                }
                VariableTargetScope::BankSet { set_slug } => {
                    let prev: Option<Value> = sqlx::query_scalar(
                        "SELECT row_to_json(v)
                         FROM simmock_bank_variables v
                         INNER JOIN simmock_bank_variable_sets s ON s.id = v.set_id
                         WHERE s.project_id = $1 AND s.owner_user_id IS NULL AND s.slug = $2 AND v.key = $3
                         FOR UPDATE OF v",
                    )
                    .bind(pid)
                    .bind(set_slug)
                    .bind(key)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(db_err)?;
                    let prev = prev.ok_or_else(|| not_found("变量不存在", "Bank variable not found"))?;
                    if prev["is_secret"].as_bool() == Some(true) {
                        return Err(Box::new(McpErrorPayload::new(
                            "mcp.secret_forbidden",
                            "禁止删除密钥数据银行变量",
                            "Cannot delete secret bank variable via MCP",
                            false,
                        )));
                    }
                    let var_id = Uuid::parse_str(prev["id"].as_str().unwrap_or("")).map_err(|_| {
                        Box::new(McpErrorPayload::internal_error())
                    })?;
                    sqlx::query("DELETE FROM simmock_bank_variables WHERE id = $1")
                        .bind(var_id)
                        .execute(&mut **tx)
                        .await
                        .map_err(db_err)?;
                    Ok((
                        Some(pid),
                        json!({ "kind": "bank_var", "project_id": pid, "id": var_id, "prev_row": prev }),
                        json!({ "kind": "bank_var", "project_id": pid, "id": var_id }),
                    ))
                }
                VariableTargetScope::PersonalEnv { .. } => Err(Box::new(McpErrorPayload::new(
                    "mcp.invalid_operation_ref",
                    "个人环境作用域仅在桌面端支持",
                    "personal_env variable scope is Desktop-only",
                    false,
                ))),
            }
        }
        OperationSpec::RegisterAssetTextOrUrl {
            project_ref,
            kind,
            name,
            content_or_url,
        } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            let clean_name = name.trim();
            let short = &Uuid::new_v4().simple().to_string()[..8];
            let asset_key = format!("mcp_{short}");
            let (kind_str, mime, obj_id, url_opt, sha, size_bytes) = match kind {
                AssetTextKind::ExternalUrl => {
                    let normalized =
                        validate_http_url(content_or_url, "外部资源 URL", "asset_url", 2_048)
                            .map_err(map_server_err)?;
                    let h = sha256_hex(normalized.as_bytes());
                    ("url", "text/uri-list", None, Some(normalized), h, 0i64)
                }
                AssetTextKind::Proto | AssetTextKind::Csv => {
                    let (k, m) = if matches!(kind, AssetTextKind::Proto) {
                        ("proto", "text/plain")
                    } else {
                        ("dataset_csv", "text/csv")
                    };
                    let bytes = content_or_url.as_bytes();
                    let h = sha256_hex(bytes);
                    let oid: Uuid = sqlx::query_scalar(
                        "INSERT INTO simmock_storage_objects (source, content_bytes, mime, size_bytes, sha256, created_by)
                         VALUES ('db', $1, $2, $3, $4, $5)
                         ON CONFLICT (source, sha256) DO UPDATE SET mime = EXCLUDED.mime
                         RETURNING id",
                    )
                    .bind(bytes)
                    .bind(m)
                    .bind(bytes.len() as i64)
                    .bind(&h)
                    .bind(actor_user_id)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(db_err)?;
                    (k, m, Some(oid), None, h, bytes.len() as i64)
                }
            };
            let asset_hash = hash_or_err(
                &json!({ "asset_key": &asset_key, "kind": kind_str, "name": clean_name, "sha256": &sha, "url": &url_opt }),
            )?;
            let asset_id: Uuid = sqlx::query_scalar(
                "INSERT INTO simmock_assets (
                    project_id, asset_key, kind, name, mime_type, filename,
                    sha256, size_bytes, object_id, url, delivery, canonical_hash, created_by
                 )
                 VALUES ($1, $2, $3, $4, $5, $4, $6, $7, $8, $9, 'attachment', $10, $11)
                 RETURNING id",
            )
            .bind(pid)
            .bind(&asset_key)
            .bind(kind_str)
            .bind(clean_name)
            .bind(mime)
            .bind(&sha)
            .bind(size_bytes)
            .bind(obj_id)
            .bind(&url_opt)
            .bind(&asset_hash)
            .bind(actor_user_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(db_err)?;
            step_ids.insert(step_key.to_owned(), asset_id);
            created_ids.insert(step_key.to_owned(), asset_id.to_string());
            Ok((
                Some(pid),
                json!({ "kind": "create_asset" }),
                json!({ "kind": "create_asset", "project_id": pid, "id": asset_id }),
            ))
        }
        OperationSpec::ImportSpec {
            project_ref,
            content,
            target_directory,
            ..
        } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            let report = import_auto(content, &ImportOptions::default()).map_err(|err| {
                Box::new(McpErrorPayload::new(err.code, err.zh, err.en, false))
            })?;
            if report.project.apis.len() > MAX_IMPORT_APIS_MCP {
                return Err(Box::new(McpErrorPayload::invalid_request(format!(
                    "ImportSpec exceeds MCP limit ({MAX_IMPORT_APIS_MCP} APIs)"
                ))));
            }
            for api in &report.project.apis {
                for ex in &api.examples {
                    let parsed_body = serde_json::from_str::<Value>(&ex.response_body).ok();
                    let probe = json!({
                        "match_headers": ex.match_headers,
                        "match_query": ex.match_query,
                        "match_body": ex.match_body,
                        "response_headers": ex.response_headers,
                        "response_body": ex.response_body,
                        "response_body_json": parsed_body,
                    });
                    if !scan_forbidden_secrets(&probe).is_empty() {
                        return Err(Box::new(McpErrorPayload::new(
                            "mcp.secret_forbidden",
                            "导入的规范包含明文密钥字面量，已拒绝导入",
                            "Imported spec contains plaintext secret literals",
                            false,
                        )));
                    }
                }
            }
            let base_dir_id =
                resolve_opt_step_uuid(target_directory, step_ids, "target_directory")?;
            if let Some(did) = base_dir_id {
                ensure_directory_in_project(tx, did, pid).await?;
            }
            let mut created_api_ids: Vec<Uuid> = Vec::new();
            let mut created_example_ids: Vec<Uuid> = Vec::new();
            for api in &report.project.apis {
                let proto = protocol_str(api.protocol);
                let method = api.method.trim().to_ascii_uppercase();
                let mt = match_type_str(api.match_type);
                let path = normalize_api_path(&api.path, proto, mt);
                let exists: Option<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM simmock_apis WHERE project_id = $1 AND protocol = $2 AND method = $3 AND path = $4 LIMIT 1",
                )
                .bind(pid)
                .bind(proto)
                .bind(&method)
                .bind(&path)
                .fetch_optional(&mut **tx)
                .await
                .map_err(db_err)?;
                if exists.is_some() {
                    continue;
                }
                let ahash = hash_or_err(
                    &json!({ "directory_id": base_dir_id, "protocol": proto, "method": &method, "path": &path, "name": api.name.trim() }),
                )?;
                let aid: Uuid = sqlx::query_scalar(
                    "INSERT INTO simmock_apis (
                        project_id, directory_id, protocol, method, path, match_type,
                        priority, sort_order, name, description, canonical_hash
                     )
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
                     RETURNING id",
                )
                .bind(pid)
                .bind(base_dir_id)
                .bind(proto)
                .bind(&method)
                .bind(&path)
                .bind(mt)
                .bind(api.priority)
                .bind(api.sort_order)
                .bind(api.name.trim())
                .bind(&api.description)
                .bind(&ahash)
                .fetch_one(&mut **tx)
                .await
                .map_err(db_err)?;
                created_api_ids.push(aid);

                for ex in &api.examples {
                    let ex_name = if ex.name.trim().is_empty() {
                        "默认响应"
                    } else {
                        ex.name.trim()
                    };
                    let mh = serde_json::to_value(&ex.match_headers).unwrap_or_else(|_| json!({}));
                    let mq = serde_json::to_value(&ex.match_query).unwrap_or_else(|_| json!({}));
                    let mb = serde_json::to_value(&ex.match_body).unwrap_or_else(|_| json!({}));
                    let mp =
                        serde_json::to_value(&ex.match_path_params).unwrap_or_else(|_| json!({}));
                    let rh =
                        serde_json::to_value(&ex.response_headers).unwrap_or_else(|_| json!({}));
                    let ex_id: Uuid = sqlx::query_scalar(
                        "INSERT INTO simmock_api_examples (
                            api_id, name, match_headers, match_query, match_body, match_mode,
                            match_path_params, status_code, response_headers, response_body,
                            response_format, response_delay, is_default, sort_order, latest_version_no
                         )
                         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 'json', $11, $12, $13, 1)
                         RETURNING id",
                    )
                    .bind(aid)
                    .bind(ex_name)
                    .bind(&mh)
                    .bind(&mq)
                    .bind(&mb)
                    .bind(match_mode_str(ex.match_mode))
                    .bind(&mp)
                    .bind(i32::from(ex.status_code).clamp(100, 599))
                    .bind(&rh)
                    .bind(&ex.response_body)
                    .bind(i32::try_from(ex.response_delay).unwrap_or(0))
                    .bind(ex.is_default)
                    .bind(ex.sort_order)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(db_err)?;
                    let snap = load_example_snapshot_row(tx, ex_id).await?;
                    insert_example_version_row(tx, ex_id, 1, &snap, "manual", actor_user_id)
                        .await?;
                    created_example_ids.push(ex_id);
                }
            }
            Ok((
                Some(pid),
                json!({ "kind": "import_spec" }),
                json!({
                    "kind": "import_spec",
                    "project_id": pid,
                    "api_ids": created_api_ids,
                    "example_ids": created_example_ids,
                }),
            ))
        }
        OperationSpec::LogToExample {
            project_ref,
            log_id,
            api_id,
            name,
            templatize: do_templatize,
        } => {
            let pid = project_id_for_ref(project_map, project_ref)?;
            let lid = Uuid::parse_str(log_id.trim()).map_err(|_| {
                Box::new(McpErrorPayload::invalid_request("log_id must be a valid UUID"))
            })?;
            #[derive(FromRow)]
            struct LogSnap {
                api_id: Option<Uuid>,
                protocol: String,
                request_method: Option<String>,
                request_path: Option<String>,
                response_status: Option<i32>,
                response_headers: Option<Value>,
                // Strictly redacted `response_body` only — NEVER read `response_body_raw`.
                response_body: Option<String>,
            }
            let log = sqlx::query_as::<_, LogSnap>(
                "SELECT api_id, protocol, request_method, request_path,
                        response_status, response_headers, response_body
                 FROM simmock_request_logs
                 WHERE id = $1 AND project_id = $2
                 LIMIT 1",
            )
            .bind(lid)
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_err)?
            .ok_or_else(|| not_found("请求日志不存在", "Request log not found in project"))?;

            let target_api_id = if api_id.is_some() {
                let aid = resolve_opt_step_uuid(api_id, step_ids, "api_id")?
                    .ok_or_else(|| not_found("目标接口不存在", "Target API not found"))?;
                let owns: Option<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM simmock_apis WHERE id = $1 AND project_id = $2 LIMIT 1",
                )
                .bind(aid)
                .bind(pid)
                .fetch_optional(&mut **tx)
                .await
                .map_err(db_err)?;
                if owns.is_none() {
                    return Err(not_found("目标接口不存在或不属于当前项目", "Target API not found in project"));
                }
                aid
            } else if let Some(aid) = log.api_id {
                let owns: Option<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM simmock_apis WHERE id = $1 AND project_id = $2 LIMIT 1",
                )
                .bind(aid)
                .bind(pid)
                .fetch_optional(&mut **tx)
                .await
                .map_err(db_err)?;
                owns.ok_or_else(|| {
                    not_found("日志关联接口不属于当前项目", "Logged api_id does not belong to this project")
                })?
            } else {
                let method = log.request_method.as_deref().unwrap_or("GET").to_ascii_uppercase();
                let path = log.request_path.as_deref().unwrap_or("/");
                sqlx::query_scalar(
                    "SELECT id FROM simmock_apis WHERE project_id = $1 AND protocol = $2 AND method = $3 AND path = $4 LIMIT 1",
                )
                .bind(pid)
                .bind(log.protocol.trim().to_ascii_lowercase())
                .bind(&method)
                .bind(path)
                .fetch_optional(&mut **tx)
                .await
                .map_err(db_err)?
                .ok_or_else(|| {
                    not_found(
                        "未找到与该日志匹配的接口，请显式指定 api_id",
                        "No matching API found for log; pass explicit api_id",
                    )
                })?
            };

            let raw_hdrs = log.response_headers.unwrap_or_else(|| json!({}));
            let clean_hdrs = redact_mcp_payload(
                &raw_hdrs,
                &RedactOptions {
                    max_text_bytes: 4_096,
                    include_bodies: true,
                },
            );
            let scrubbed_body = crypto::scrub_secrets(log.response_body.as_deref().unwrap_or(""));
            let final_body = if *do_templatize {
                if let Ok(parsed) = serde_json::from_str::<Value>(&scrubbed_body) {
                    let tpl = templatize(&parsed, &TemplatizeOptions::default());
                    serde_json::to_string_pretty(&tpl).unwrap_or(scrubbed_body)
                } else {
                    scrubbed_body
                }
            } else {
                scrubbed_body
            };
            // Mandatory secondary secret scan before persisting generated example.
            if !scan_forbidden_secrets(&json!({ "headers": &clean_hdrs, "body": &final_body }))
                .is_empty()
            {
                return Err(Box::new(McpErrorPayload::new(
                    "mcp.secret_forbidden",
                    "日志响应脱敏后仍疑似包含明文密钥，拒绝生成示例",
                    "Log payload still appears to contain plaintext secrets after redaction",
                    false,
                )));
            }
            let format = if serde_json::from_str::<Value>(&final_body).is_ok() {
                "json"
            } else {
                "text"
            };
            let status_code = log.response_status.unwrap_or(200).clamp(100, 599);
            let ex_id: Uuid = sqlx::query_scalar(
                "INSERT INTO simmock_api_examples (
                    api_id, name, match_headers, match_query, match_body, match_mode,
                    match_path_params, status_code, response_headers, response_body,
                    response_format, is_recorded, is_default, sort_order, latest_version_no
                 )
                 VALUES ($1, $2, '{}'::jsonb, '{}'::jsonb, '{}'::jsonb, 'all', '{}'::jsonb, $3, $4, $5, $6, TRUE, FALSE, 0, 1)
                 RETURNING id",
            )
            .bind(target_api_id)
            .bind(name.trim())
            .bind(status_code)
            .bind(&clean_hdrs)
            .bind(&final_body)
            .bind(format)
            .fetch_one(&mut **tx)
            .await
            .map_err(db_err)?;
            let snap = load_example_snapshot_row(tx, ex_id).await?;
            insert_example_version_row(tx, ex_id, 1, &snap, "recorded", actor_user_id).await?;
            step_ids.insert(step_key.to_owned(), ex_id);
            created_ids.insert(step_key.to_owned(), ex_id.to_string());
            Ok((
                Some(pid),
                json!({ "kind": "create_example" }),
                json!({ "kind": "create_example", "project_id": pid, "id": ex_id }),
            ))
        }
        _ => Err(Box::new(McpErrorPayload::tool_not_available("desktop_only_op"))),
    }
}

async fn apply_example_snapshot_row(
    tx: &mut Transaction<'_, Postgres>,
    example_id: Uuid,
    snap: &Value,
    version_no: i32,
) -> Result<(), Box<McpErrorPayload>> {
    let is_default = snap["is_default"].as_bool().unwrap_or(false);
    if is_default {
        sqlx::query(
            "UPDATE simmock_api_examples SET is_default = FALSE, updated_at = NOW()
             WHERE api_id = (SELECT api_id FROM simmock_api_examples WHERE id = $1)
               AND id <> $1 AND is_default = TRUE",
        )
        .bind(example_id)
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
    }
    sqlx::query(
        "UPDATE simmock_api_examples
         SET name = $2,
             match_headers = $3,
             match_query = $4,
             match_body = $5,
             match_mode = $6,
             match_path_params = $7,
             pre_steps = $8,
             status_code = $9,
             response_headers = $10,
             response_body = $11,
             response_format = $12,
             asset_refs = $13,
             response_delay = $14,
             delay_strategy = $15,
             delay_min = $16,
             delay_max = $17,
             asset_delivery = $18,
             is_recorded = $19,
             is_default = $20,
             sort_order = $21,
             sse_events = $22,
             ws_rules = $23,
             latest_version_no = $24,
             updated_at = NOW()
         WHERE id = $1",
    )
    .bind(example_id)
    .bind(snap["name"].as_str().unwrap_or("默认响应"))
    .bind(snap.get("match_headers").cloned().unwrap_or_else(|| json!({})))
    .bind(snap.get("match_query").cloned().unwrap_or_else(|| json!({})))
    .bind(snap.get("match_body").cloned().unwrap_or_else(|| json!({})))
    .bind(normalize_match_mode(snap["match_mode"].as_str().unwrap_or("all")))
    .bind(snap.get("match_path_params").cloned().unwrap_or_else(|| json!({})))
    .bind(snap.get("pre_steps").cloned().unwrap_or_else(|| json!([])))
    .bind(snap["status_code"].as_i64().unwrap_or(200) as i32)
    .bind(snap.get("response_headers").cloned().unwrap_or_else(|| json!({})))
    .bind(snap["response_body"].as_str().unwrap_or(""))
    .bind(snap["response_format"].as_str().unwrap_or("json"))
    .bind(snap.get("asset_refs").cloned().unwrap_or_else(|| json!([])))
    .bind(snap["response_delay"].as_i64().unwrap_or(0) as i32)
    .bind(snap["delay_strategy"].as_str().unwrap_or("none"))
    .bind(snap.get("delay_min").and_then(Value::as_i64).map(|v| v as i32))
    .bind(snap.get("delay_max").and_then(Value::as_i64).map(|v| v as i32))
    .bind(snap.get("asset_delivery").and_then(Value::as_str))
    .bind(snap["is_recorded"].as_bool().unwrap_or(false))
    .bind(is_default)
    .bind(snap["sort_order"].as_i64().unwrap_or(0) as i32)
    .bind(snap.get("sse_events").cloned().filter(|v| !v.is_null()))
    .bind(snap.get("ws_rules").cloned().filter(|v| !v.is_null()))
    .bind(version_no)
    .execute(&mut **tx)
    .await
    .map_err(db_err)?;
    Ok(())
}

async fn reinsert_directory_row(
    tx: &mut Transaction<'_, Postgres>,
    row: &Value,
) -> Result<(), Box<McpErrorPayload>> {
    if let (Some(id), Some(pid)) = (
        row["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
        row["project_id"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
    ) {
        let parent_id = row["parent_id"].as_str().and_then(|s| Uuid::parse_str(s).ok());
        sqlx::query(
            "INSERT INTO simmock_directories (id, project_id, parent_id, path, name, sort_order, canonical_hash)
             VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (id) DO NOTHING",
        )
        .bind(id)
        .bind(pid)
        .bind(parent_id)
        .bind(row["path"].as_str().unwrap_or("/"))
        .bind(row["name"].as_str().unwrap_or(""))
        .bind(row["sort_order"].as_i64().unwrap_or(0) as i32)
        .bind(row["canonical_hash"].as_str().unwrap_or(""))
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
    }
    Ok(())
}

async fn reinsert_example_version_row(
    tx: &mut Transaction<'_, Postgres>,
    row: &Value,
) -> Result<(), Box<McpErrorPayload>> {
    if let (Some(id), Some(ex_id)) = (
        row["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
        row["example_id"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
    ) {
        let created_by = row["created_by"].as_str().and_then(|s| Uuid::parse_str(s).ok());
        sqlx::query(
            "INSERT INTO simmock_example_versions (id, example_id, version_no, snapshot, source, created_by)
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (id) DO NOTHING",
        )
        .bind(id)
        .bind(ex_id)
        .bind(row["version_no"].as_i64().unwrap_or(0) as i32)
        .bind(row.get("snapshot").cloned().unwrap_or_else(|| json!({})))
        .bind(row["source"].as_str().unwrap_or("manual"))
        .bind(created_by)
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
    }
    Ok(())
}

async fn ensure_directory_in_project(
    tx: &mut Transaction<'_, Postgres>,
    directory_id: Uuid,
    project_id: Uuid,
) -> Result<(), Box<McpErrorPayload>> {
    let owns: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_directories WHERE id = $1 AND project_id = $2 LIMIT 1",
    )
    .bind(directory_id)
    .bind(project_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_err)?;
    if owns.is_none() {
        return Err(not_found(
            "目标目录不存在或不属于当前项目",
            "Target directory not found in project",
        ));
    }
    Ok(())
}

async fn reinsert_example_row(
    tx: &mut Transaction<'_, Postgres>,
    row: &Value,
) -> Result<(), Box<McpErrorPayload>> {
    let id = Uuid::parse_str(row["id"].as_str().unwrap_or(""))
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
    let api_id = Uuid::parse_str(row["api_id"].as_str().unwrap_or(""))
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
    let is_default = row["is_default"].as_bool().unwrap_or(false);
    if is_default {
        sqlx::query(
            "UPDATE simmock_api_examples SET is_default = FALSE, updated_at = NOW()
             WHERE api_id = $1 AND id <> $2 AND is_default = TRUE",
        )
        .bind(api_id)
        .bind(id)
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
    }
    sqlx::query(
        "INSERT INTO simmock_api_examples (
            id, api_id, name, match_headers, match_query, match_body, match_mode,
            match_path_params, pre_steps, status_code, response_headers, response_body,
            response_format, asset_refs, response_delay, delay_strategy, delay_min,
            delay_max, asset_delivery, is_recorded, is_default, sort_order,
            sse_events, ws_rules, latest_version_no
         )
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, $24, $25)
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(id)
    .bind(api_id)
    .bind(row["name"].as_str().unwrap_or("默认响应"))
    .bind(row.get("match_headers").cloned().unwrap_or_else(|| json!({})))
    .bind(row.get("match_query").cloned().unwrap_or_else(|| json!({})))
    .bind(row.get("match_body").cloned().unwrap_or_else(|| json!({})))
    .bind(normalize_match_mode(row["match_mode"].as_str().unwrap_or("all")))
    .bind(row.get("match_path_params").cloned().unwrap_or_else(|| json!({})))
    .bind(row.get("pre_steps").cloned().unwrap_or_else(|| json!([])))
    .bind(row["status_code"].as_i64().unwrap_or(200) as i32)
    .bind(row.get("response_headers").cloned().unwrap_or_else(|| json!({})))
    .bind(row["response_body"].as_str().unwrap_or(""))
    .bind(row["response_format"].as_str().unwrap_or("json"))
    .bind(row.get("asset_refs").cloned().unwrap_or_else(|| json!([])))
    .bind(row["response_delay"].as_i64().unwrap_or(0) as i32)
    .bind(row["delay_strategy"].as_str().unwrap_or("none"))
    .bind(row.get("delay_min").and_then(Value::as_i64).map(|v| v as i32))
    .bind(row.get("delay_max").and_then(Value::as_i64).map(|v| v as i32))
    .bind(row.get("asset_delivery").and_then(Value::as_str))
    .bind(row["is_recorded"].as_bool().unwrap_or(false))
    .bind(is_default)
    .bind(row["sort_order"].as_i64().unwrap_or(0) as i32)
    .bind(row.get("sse_events").cloned().filter(|v| !v.is_null()))
    .bind(row.get("ws_rules").cloned().filter(|v| !v.is_null()))
    .bind(row["latest_version_no"].as_i64().unwrap_or(0) as i32)
    .execute(&mut **tx)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// Reverses one applied operation LIFO using its `(snap_before, snap_after)` pair.
pub(crate) async fn undo_operation_tx(
    tx: &mut Transaction<'_, Postgres>,
    snap_before: &Value,
    snap_after: &Value,
) -> Result<Option<Uuid>, Box<McpErrorPayload>> {
    let kind = snap_after["kind"]
        .as_str()
        .or_else(|| snap_before["kind"].as_str())
        .unwrap_or("");
    let project_id = snap_after["project_id"]
        .as_str()
        .or_else(|| snap_before["project_id"].as_str())
        .and_then(|s| Uuid::parse_str(s).ok());

    match kind {
        "create_project" => {
            if let Some(pid) = project_id {
                let child_apis: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM simmock_apis WHERE project_id = $1",
                )
                .bind(pid)
                .fetch_one(&mut **tx)
                .await
                .map_err(db_err)?;
                let child_dirs: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM simmock_directories WHERE project_id = $1",
                )
                .bind(pid)
                .fetch_one(&mut **tx)
                .await
                .map_err(db_err)?;
                if child_apis > 0 || child_dirs > 0 {
                    return Err(Box::new(McpErrorPayload::new(
                        "mcp.conflict_digest",
                        "项目创建后已新增目录或接口，拒绝级联撤销删除",
                        "Project contains child directories or APIs created later; refusing cascading undo delete",
                        false,
                    )));
                }
                sqlx::query("DELETE FROM simmock_projects WHERE id = $1")
                    .bind(pid)
                    .execute(&mut **tx)
                    .await
                    .map_err(db_err)?;
            }
        }
        "update_project" => {
            if let Some(pid) = project_id {
                sqlx::query(
                    "UPDATE simmock_projects SET name = $2, description = $3, updated_at = NOW() WHERE id = $1",
                )
                .bind(pid)
                .bind(snap_before["name"].as_str().unwrap_or(""))
                .bind(snap_before["description"].as_str().unwrap_or(""))
                .execute(&mut **tx)
                .await
                .map_err(db_err)?;
            }
        }
        "create_directory" => {
            if let Some(id) = snap_after["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()) {
                let child_dirs: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM simmock_directories WHERE parent_id = $1",
                )
                .bind(id)
                .fetch_one(&mut **tx)
                .await
                .map_err(db_err)?;
                let child_apis: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM simmock_apis WHERE directory_id = $1",
                )
                .bind(id)
                .fetch_one(&mut **tx)
                .await
                .map_err(db_err)?;
                if child_dirs > 0 || child_apis > 0 {
                    return Err(Box::new(McpErrorPayload::new(
                        "mcp.conflict_digest",
                        "目录创建后已包含子目录或接口，拒绝级联撤销删除",
                        "Directory contains child items created later; refusing cascading undo delete",
                        false,
                    )));
                }
                sqlx::query("DELETE FROM simmock_directories WHERE id = $1")
                    .bind(id)
                    .execute(&mut **tx)
                    .await
                    .map_err(db_err)?;
            }
        }
        "update_directory" => {
            if let Some(id) = snap_before["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()) {
                let parent_id = snap_before["parent_id"]
                    .as_str()
                    .and_then(|s| Uuid::parse_str(s).ok());
                sqlx::query(
                    "UPDATE simmock_directories SET parent_id = $2, path = $3, name = $4, updated_at = NOW() WHERE id = $1",
                )
                .bind(id)
                .bind(parent_id)
                .bind(snap_before["path"].as_str().unwrap_or("/"))
                .bind(snap_before["name"].as_str().unwrap_or(""))
                .execute(&mut **tx)
                .await
                .map_err(db_err)?;
                if let Some(desc_arr) = snap_before.get("descendants").and_then(Value::as_array) {
                    for d in desc_arr {
                        if let (Some(did), Some(dpath)) = (
                            d["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
                            d["path"].as_str(),
                        ) {
                            sqlx::query(
                                "UPDATE simmock_directories SET path = $2, updated_at = NOW() WHERE id = $1",
                            )
                            .bind(did)
                            .bind(dpath)
                            .execute(&mut **tx)
                            .await
                            .map_err(db_err)?;
                        }
                    }
                }
            }
        }
        "delete_directory" => {
            let row = &snap_before["row"];
            reinsert_directory_row(tx, row).await?;
            if let Some(desc_arr) = snap_before.get("descendants").and_then(Value::as_array) {
                for d in desc_arr {
                    reinsert_directory_row(tx, d).await?;
                }
            }
            if let Some(links) = snap_before.get("api_links").and_then(Value::as_array) {
                for lnk in links {
                    if let (Some(aid), Some(did)) = (
                        lnk["api_id"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
                        lnk["directory_id"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
                    ) {
                        sqlx::query(
                            "UPDATE simmock_apis SET directory_id = $2, updated_at = NOW() WHERE id = $1",
                        )
                        .bind(aid)
                        .bind(did)
                        .execute(&mut **tx)
                        .await
                        .map_err(db_err)?;
                    }
                }
            }
        }
        "create_api" => {
            if let Some(id) = snap_after["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()) {
                let child_ex: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM simmock_api_examples WHERE api_id = $1",
                )
                .bind(id)
                .fetch_one(&mut **tx)
                .await
                .map_err(db_err)?;
                if child_ex > 0 {
                    return Err(Box::new(McpErrorPayload::new(
                        "mcp.conflict_digest",
                        "接口创建后已新增响应示例，拒绝级联撤销删除",
                        "API contains examples created later; refusing cascading undo delete",
                        false,
                    )));
                }
                sqlx::query("DELETE FROM simmock_apis WHERE id = $1")
                    .bind(id)
                    .execute(&mut **tx)
                    .await
                    .map_err(db_err)?;
            }
        }
        "update_api" => {
            let row = &snap_before["row"];
            if let Some(id) = row["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()) {
                let dir_id = row["directory_id"].as_str().and_then(|s| Uuid::parse_str(s).ok());
                sqlx::query(
                    "UPDATE simmock_apis SET name = $2, method = $3, path = $4, directory_id = $5, description = $6, updated_at = NOW() WHERE id = $1",
                )
                .bind(id)
                .bind(row["name"].as_str().unwrap_or(""))
                .bind(row["method"].as_str().unwrap_or("GET"))
                .bind(row["path"].as_str().unwrap_or("/"))
                .bind(dir_id)
                .bind(row["description"].as_str().unwrap_or(""))
                .execute(&mut **tx)
                .await
                .map_err(db_err)?;
            }
        }
        "delete_api" => {
            let row = &snap_before["row"];
            if let (Some(id), Some(pid)) = (
                row["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
                row["project_id"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
            ) {
                let dir_id = row["directory_id"].as_str().and_then(|s| Uuid::parse_str(s).ok());
                sqlx::query(
                    "INSERT INTO simmock_apis (
                        id, project_id, directory_id, protocol, method, path, match_type,
                        priority, sort_order, name, description, pre_steps, post_steps,
                        grpc_spec, assertions, canonical_hash
                     )
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
                     ON CONFLICT (id) DO NOTHING",
                )
                .bind(id)
                .bind(pid)
                .bind(dir_id)
                .bind(row["protocol"].as_str().unwrap_or("http"))
                .bind(row["method"].as_str().unwrap_or("GET"))
                .bind(row["path"].as_str().unwrap_or("/"))
                .bind(row["match_type"].as_str().unwrap_or("exact"))
                .bind(row["priority"].as_i64().unwrap_or(0) as i32)
                .bind(row["sort_order"].as_i64().unwrap_or(0) as i32)
                .bind(row["name"].as_str().unwrap_or(""))
                .bind(row["description"].as_str().unwrap_or(""))
                .bind(row.get("pre_steps").cloned().unwrap_or_else(|| json!([])))
                .bind(row.get("post_steps").cloned().unwrap_or_else(|| json!([])))
                .bind(row.get("grpc_spec").cloned().filter(|v| !v.is_null()))
                .bind(row.get("assertions").cloned().unwrap_or_else(|| json!([])))
                .bind(row["canonical_hash"].as_str().unwrap_or(""))
                .execute(&mut **tx)
                .await
                .map_err(db_err)?;
                if let Some(arr) = snap_before["examples"].as_array() {
                    for ex in arr {
                        reinsert_example_row(tx, ex).await?;
                    }
                }
                if let Some(vers) = snap_before["example_versions"].as_array() {
                    for v in vers {
                        reinsert_example_version_row(tx, v).await?;
                    }
                }
            }
        }
        "create_example" => {
            if let Some(id) = snap_after["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()) {
                sqlx::query("DELETE FROM simmock_api_examples WHERE id = $1")
                    .bind(id)
                    .execute(&mut **tx)
                    .await
                    .map_err(db_err)?;
            }
        }
        "update_example" => {
            let row = &snap_before["row"];
            if let Some(id) = row["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()) {
                let ver = row["latest_version_no"].as_i64().unwrap_or(0) as i32;
                apply_example_snapshot_row(tx, id, row, ver).await?;
            }
        }
        "delete_example" => {
            reinsert_example_row(tx, &snap_before["row"]).await?;
            if let Some(vers) = snap_before["versions"].as_array() {
                for v in vers {
                    reinsert_example_version_row(tx, v).await?;
                }
            }
        }
        "create_bank_operation" => {
            if let Some(id) = snap_after["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()) {
                sqlx::query("DELETE FROM simmock_bank_operations WHERE id = $1")
                    .bind(id)
                    .execute(&mut **tx)
                    .await
                    .map_err(db_err)?;
            }
        }
        "update_bank_operation" => {
            let row = &snap_before["row"];
            if let Some(id) = row["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()) {
                sqlx::query(
                    "UPDATE simmock_bank_operations
                     SET name = $2, sql_text = $3, redis_command = $4, redis_args = $5,
                         http_config = $6, capture_rules = $7, is_write = $8, updated_at = NOW()
                     WHERE id = $1",
                )
                .bind(id)
                .bind(row["name"].as_str().unwrap_or(""))
                .bind(row["sql_text"].as_str())
                .bind(row["redis_command"].as_str())
                .bind(row.get("redis_args").cloned().filter(|v| !v.is_null()))
                .bind(row.get("http_config").cloned().filter(|v| !v.is_null()))
                .bind(row.get("capture_rules").cloned().unwrap_or_else(|| json!([])))
                .bind(row["is_write"].as_bool().unwrap_or(false))
                .execute(&mut **tx)
                .await
                .map_err(db_err)?;
            }
        }
        "delete_bank_operation" => {
            let row = &snap_before["row"];
            if let (Some(id), Some(pid), Some(set_id)) = (
                row["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
                row["project_id"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
                row["set_id"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
            ) {
                let ds_id = row["datasource_id"].as_str().and_then(|s| Uuid::parse_str(s).ok());
                sqlx::query(
                    "INSERT INTO simmock_bank_operations (
                        id, project_id, set_id, key, name, op_type, datasource_id,
                        sql_text, redis_command, redis_args, http_config, capture_rules,
                        timeout_ms, max_rows, is_write, description
                     )
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
                     ON CONFLICT (id) DO NOTHING",
                )
                .bind(id)
                .bind(pid)
                .bind(set_id)
                .bind(row["key"].as_str().unwrap_or(""))
                .bind(row["name"].as_str().unwrap_or(""))
                .bind(row["op_type"].as_str().unwrap_or("db_query"))
                .bind(ds_id)
                .bind(row["sql_text"].as_str())
                .bind(row["redis_command"].as_str())
                .bind(row.get("redis_args").cloned().filter(|v| !v.is_null()))
                .bind(row.get("http_config").cloned().filter(|v| !v.is_null()))
                .bind(row.get("capture_rules").cloned().unwrap_or_else(|| json!([])))
                .bind(row["timeout_ms"].as_i64().unwrap_or(5000) as i32)
                .bind(row["max_rows"].as_i64().unwrap_or(100) as i32)
                .bind(row["is_write"].as_bool().unwrap_or(false))
                .bind(row["description"].as_str().unwrap_or(""))
                .execute(&mut **tx)
                .await
                .map_err(db_err)?;
            }
        }
        "env_vars" => {
            if let Some(env_id) = snap_before["env_id"].as_str().and_then(|s| Uuid::parse_str(s).ok()) {
                sqlx::query(
                    "UPDATE simmock_environments SET variables_json = $2, updated_at = NOW() WHERE id = $1",
                )
                .bind(env_id)
                .bind(snap_before.get("variables_json").cloned().unwrap_or_else(|| json!([])))
                .execute(&mut **tx)
                .await
                .map_err(db_err)?;
            }
        }
        "bank_var" => {
            let var_id = snap_before["id"].as_str().and_then(|s| Uuid::parse_str(s).ok());
            let prev_row = snap_before.get("prev_row");
            match (prev_row, var_id) {
                (Some(Value::Null) | None, Some(id)) => {
                    sqlx::query("DELETE FROM simmock_bank_variables WHERE id = $1")
                        .bind(id)
                        .execute(&mut **tx)
                        .await
                        .map_err(db_err)?;
                }
                (Some(row @ Value::Object(_)), _) => {
                    if let (Some(id), Some(pid), Some(set_id)) = (
                        row["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
                        row["project_id"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
                        row["set_id"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
                    ) {
                        sqlx::query(
                            "INSERT INTO simmock_bank_variables (id, project_id, set_id, key, name, value, is_secret, secrets_ciphertext, source, description)
                             VALUES ($1, $2, $3, $4, $5, $6, FALSE, NULL, $7, $8)
                             ON CONFLICT (id) DO UPDATE SET value = EXCLUDED.value, description = EXCLUDED.description, updated_at = NOW()",
                        )
                        .bind(id)
                        .bind(pid)
                        .bind(set_id)
                        .bind(row["key"].as_str().unwrap_or(""))
                        .bind(row["name"].as_str().unwrap_or(""))
                        .bind(row["value"].as_str())
                        .bind(row["source"].as_str().unwrap_or("manual"))
                        .bind(row["description"].as_str().unwrap_or(""))
                        .execute(&mut **tx)
                        .await
                        .map_err(db_err)?;
                    }
                }
                _ => {}
            }
        }
        "create_asset" => {
            if let Some(id) = snap_after["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()) {
                sqlx::query("DELETE FROM simmock_assets WHERE id = $1")
                    .bind(id)
                    .execute(&mut **tx)
                    .await
                    .map_err(db_err)?;
            }
        }
        "import_spec" => {
            if let Some(ex_arr) = snap_after["example_ids"].as_array() {
                for v in ex_arr {
                    if let Some(id) = v.as_str().and_then(|s| Uuid::parse_str(s).ok()) {
                        sqlx::query("DELETE FROM simmock_api_examples WHERE id = $1")
                            .bind(id)
                            .execute(&mut **tx)
                            .await
                            .map_err(db_err)?;
                    }
                }
            }
            if let Some(api_arr) = snap_after["api_ids"].as_array() {
                for v in api_arr {
                    if let Some(id) = v.as_str().and_then(|s| Uuid::parse_str(s).ok()) {
                        sqlx::query("DELETE FROM simmock_apis WHERE id = $1")
                            .bind(id)
                            .execute(&mut **tx)
                            .await
                            .map_err(db_err)?;
                    }
                }
            }
        }
        _ => {}
    }

    Ok(project_id)
}
