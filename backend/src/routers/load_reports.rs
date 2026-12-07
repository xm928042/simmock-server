use std::collections::BTreeMap;
use std::io::Read;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use flate2::read::ZlibDecoder;
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::Serialize;
use serde_json::{json, Value};
use simmock_protocol::{
    LatencySummaryMs, LoadReportEnvelope, LoadReportSource, LoadReportSummary, LOAD_REPORT_FORMAT,
};
use simmock_runner::{
    decode_hdr_histogram_b64, histogram_to_latency_summary, merge_hdr_histograms_b64,
    new_latency_histogram,
};
use sqlx::{FromRow, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, ProjectRole};
use crate::crypto;
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{
    is_foreign_key_violation, parse_uuid_param, validate_max_chars, RequestContext,
};

/// Hard ceiling (512 KiB) on Base64-encoded HdrHistogram snapshots to prevent zip-bomb / DoS payloads.
const MAX_HDR_HISTOGRAM_B64_LEN: usize = 524_288;
/// Hard ceiling (2 MiB) on zlib-decompressed HdrHistogram V2 payloads.
const MAX_HDR_DECOMPRESSED_BYTES: usize = 2 * 1024 * 1024;
/// Hard ceiling (1 MiB) on HdrHistogram V2 internal `payload_len` allocation.
const MAX_HDR_V2_PAYLOAD_LEN: usize = 1_048_576;
const HDR_V2_COOKIE: u32 = 0x1c84_9313;
const HDR_V2_COMPRESSED_COOKIE: u32 = 0x1c84_9314;

fn invalid_hdr_error() -> ServerError {
    ServerError::new(
        StatusCode::BAD_REQUEST,
        "server.invalid_hdr_histogram",
        "HdrHistogram Base64 快照无效或数据已损坏",
        "Invalid or corrupted HdrHistogram Base64 snapshot",
    )
}

fn prevalidate_v2_hdr_payload(rest: &[u8]) -> Result<(), ServerError> {
    if rest.len() < 36 {
        return Err(invalid_hdr_error());
    }
    let payload_len = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
    let normalizing_offset = u32::from_be_bytes([rest[4], rest[5], rest[6], rest[7]]);
    if normalizing_offset != 0 {
        return Err(invalid_hdr_error());
    }
    let num_digits = u32::from_be_bytes([rest[8], rest[9], rest[10], rest[11]]);
    if !(1..=3).contains(&num_digits) {
        return Err(invalid_hdr_error());
    }
    let _low = u64::from_be_bytes([
        rest[12], rest[13], rest[14], rest[15], rest[16], rest[17], rest[18], rest[19],
    ]);
    let _high = u64::from_be_bytes([
        rest[20], rest[21], rest[22], rest[23], rest[24], rest[25], rest[26], rest[27],
    ]);
    let int_double_ratio = f64::from_be_bytes([
        rest[28], rest[29], rest[30], rest[31], rest[32], rest[33], rest[34], rest[35],
    ]);
    if !int_double_ratio.is_finite() || (int_double_ratio - 1.0).abs() != 0.0 {
        return Err(invalid_hdr_error());
    }
    if payload_len > MAX_HDR_V2_PAYLOAD_LEN {
        return Err(invalid_hdr_error());
    }
    let Some(expected_len) = 36usize.checked_add(payload_len) else {
        return Err(invalid_hdr_error());
    };
    if rest.len() < expected_len || rest.len() - 36 != payload_len {
        return Err(invalid_hdr_error());
    }
    Ok(())
}

/// Validates Base64, V2/V2-compressed framing, bounded zlib inflation, `sigfig` in `1..=3`, and
/// exact `payload_len` before invoking `hdrhistogram::Deserializer` so forged headers cannot OOM.
pub(crate) fn prevalidate_hdr_histogram_b64(encoded: &str) -> Result<(), ServerError> {
    if encoded.len() > MAX_HDR_HISTOGRAM_B64_LEN {
        return Err(ServerError::new(
            StatusCode::BAD_REQUEST,
            "server.invalid_hdr_histogram",
            format!(
                "HdrHistogram 快照大小超出限制（最大 {MAX_HDR_HISTOGRAM_B64_LEN} 字节）"
            ),
            format!(
                "HdrHistogram snapshot exceeds maximum allowed length ({MAX_HDR_HISTOGRAM_B64_LEN} bytes)"
            ),
        ));
    }
    let trimmed = encoded.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let decoded = BASE64_STANDARD
        .decode(trimmed)
        .map_err(|_| invalid_hdr_error())?;
    if decoded.len() < 4 {
        return Err(invalid_hdr_error());
    }
    let cookie = u32::from_be_bytes([decoded[0], decoded[1], decoded[2], decoded[3]]);
    let rest = &decoded[4..];
    match cookie {
        HDR_V2_COOKIE => prevalidate_v2_hdr_payload(rest),
        HDR_V2_COMPRESSED_COOKIE => {
            if rest.len() < 4 {
                return Err(invalid_hdr_error());
            }
            let compressed_len = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
            let compressed_slice = &rest[4..];
            if compressed_len > compressed_slice.len() {
                return Err(invalid_hdr_error());
            }
            let mut decoder = ZlibDecoder::new(&compressed_slice[..compressed_len])
                .take(MAX_HDR_DECOMPRESSED_BYTES as u64 + 1);
            let mut decomp = Vec::new();
            decoder
                .read_to_end(&mut decomp)
                .map_err(|_| invalid_hdr_error())?;
            if decomp.len() > MAX_HDR_DECOMPRESSED_BYTES || decomp.len() < 4 {
                return Err(invalid_hdr_error());
            }
            let inner_cookie = u32::from_be_bytes([decomp[0], decomp[1], decomp[2], decomp[3]]);
            if inner_cookie != HDR_V2_COOKIE {
                return Err(invalid_hdr_error());
            }
            prevalidate_v2_hdr_payload(&decomp[4..])
        }
        _ => Err(invalid_hdr_error()),
    }
}

/// Lightweight load report item returned by `GET /load-reports` (omits heavy timeseries and HdrHistogram blobs).
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct LoadReportSummaryDto {
    pub id: Uuid,
    pub project_id: Uuid,
    pub plan_id: Option<Uuid>,
    pub plan_key: Option<String>,
    pub scenario_id: Option<Uuid>,
    pub scenario_key: Option<String>,
    pub report_key: String,
    pub source: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub summary: Value,
    pub sla_passed: bool,
    pub sla_results: Value,
    pub has_hdr_histogram: bool,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

/// Full load report detail returned by `POST /load-reports` and `GET /load-reports/{report_id}`.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct LoadReportDetailDto {
    pub id: Uuid,
    pub project_id: Uuid,
    pub plan_id: Option<Uuid>,
    pub plan_key: Option<String>,
    pub scenario_id: Option<Uuid>,
    pub scenario_key: Option<String>,
    pub report_key: String,
    pub source: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub summary: Value,
    pub sla_passed: bool,
    pub sla_results: Value,
    pub timeseries_1s: Value,
    pub hdr_histogram_b64: Option<String>,
    pub has_hdr_histogram: bool,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct TrendSourceRow {
    id: Uuid,
    report_key: String,
    plan_id: Option<Uuid>,
    plan_key: Option<String>,
    scenario_id: Option<Uuid>,
    scenario_key: Option<String>,
    source: String,
    started_at: DateTime<Utc>,
    ended_at: DateTime<Utc>,
    summary: Value,
    sla_passed: bool,
    hdr_histogram_b64: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoadReportTrendPoint {
    pub id: Uuid,
    pub report_key: String,
    pub plan_id: Option<Uuid>,
    pub plan_key: Option<String>,
    pub scenario_id: Option<Uuid>,
    pub scenario_key: Option<String>,
    pub source: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub total_requests: u64,
    pub success_requests: u64,
    pub failed_requests: u64,
    pub error_rate: f64,
    pub avg_rps: f64,
    pub peak_rps: f64,
    pub latency_ms: LatencySummaryMs,
    pub sla_passed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoadReportTrendsSummary {
    pub total_reports: usize,
    pub passed_reports: usize,
    pub pass_rate: f64,
    pub merged_latency_ms: Option<LatencySummaryMs>,
}

const fn load_report_source_str(source: LoadReportSource) -> &'static str {
    match source {
        LoadReportSource::Desktop => "desktop",
        LoadReportSource::Cli => "cli",
        LoadReportSource::Server => "server",
        LoadReportSource::Worker => "worker",
    }
}

fn parse_source_filter(raw: &str) -> Result<String, ServerError> {
    let norm = raw.trim().to_ascii_lowercase();
    match norm.as_str() {
        "desktop" | "cli" | "server" | "worker" => Ok(norm),
        _ => Err(ServerError::validation_failed(
            "压测来源过滤参数 source 无效（仅支持 desktop、cli、server、worker）",
            "Invalid `source` filter (must be one of desktop, cli, server, worker)",
        )),
    }
}

fn parse_bool_filter(raw: &str, field: &str) -> Result<bool, ServerError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(ServerError::validation_failed(
            format!("过滤参数 `{field}` 必须为 true 或 false"),
            format!("Query parameter `{field}` must be `true` or `false`"),
        )),
    }
}

fn validate_non_negative_finite(val: f64, field_zh: &str, field_en: &str) -> Result<(), ServerError> {
    if !val.is_finite() || val < 0.0 {
        return Err(ServerError::validation_failed(
            format!("{field_zh}必须为有限非负数值"),
            format!("{field_en} must be a finite non-negative number"),
        ));
    }
    Ok(())
}

fn validate_latency_summary(latency: &LatencySummaryMs, total_requests: u64) -> Result<(), ServerError> {
    for (val, zh, en) in [
        (latency.min, "latency_ms.min", "latency_ms.min"),
        (latency.avg, "latency_ms.avg", "latency_ms.avg"),
        (latency.p50, "latency_ms.p50", "latency_ms.p50"),
        (latency.p90, "latency_ms.p90", "latency_ms.p90"),
        (latency.p95, "latency_ms.p95", "latency_ms.p95"),
        (latency.p99, "latency_ms.p99", "latency_ms.p99"),
        (latency.p999, "latency_ms.p999", "latency_ms.p999"),
        (latency.max, "latency_ms.max", "latency_ms.max"),
    ] {
        validate_non_negative_finite(val, zh, en)?;
    }
    if total_requests > 0 && latency.min > latency.max {
        return Err(ServerError::validation_failed(
            "当 total_requests > 0 时，latency_ms.min 不能大于 latency_ms.max",
            "`latency_ms.min` must not exceed `latency_ms.max` when `total_requests > 0`",
        ));
    }
    Ok(())
}

struct ValidatedLoadReportMeta {
    report_key: String,
    started_at: DateTime<Utc>,
    ended_at: DateTime<Utc>,
    normalized_hdr: Option<String>,
}

fn validate_envelope_and_extract_timestamps(
    envelope: &LoadReportEnvelope,
    project_code: &str,
) -> Result<ValidatedLoadReportMeta, ServerError> {
    if envelope.format != LOAD_REPORT_FORMAT {
        return Err(ServerError::validation_failed(
            format!("不支持的压测报告格式 `{}`，必须为 `{LOAD_REPORT_FORMAT}`", envelope.format),
            format!(
                "Unsupported load report format `{}`; expected `{LOAD_REPORT_FORMAT}`",
                envelope.format
            ),
        ));
    }

    let report_key = envelope.report_id.trim();
    if report_key.is_empty() {
        return Err(ServerError::validation_failed(
            "压测报告标识 report_id 不能为空",
            "Load report `report_id` must not be empty",
        ));
    }
    validate_max_chars(report_key, 128, "压测报告标识 report_id", "report_id")?;
    if report_key.chars().any(char::is_control) {
        return Err(ServerError::validation_failed(
            "压测报告标识 report_id 不能包含控制字符",
            "`report_id` must not contain control characters",
        ));
    }

    let env_project_code = envelope.project_code.trim();
    if !env_project_code.is_empty() && !env_project_code.eq_ignore_ascii_case(project_code) {
        return Err(ServerError::validation_failed(
            format!(
                "报告所属项目编码 `{env_project_code}` 与当前目标项目 `{project_code}` 不匹配"
            ),
            format!(
                "Report `project_code` (`{env_project_code}`) does not match target project `{project_code}`"
            ),
        ));
    }

    let started_at = DateTime::parse_from_rfc3339(envelope.started_at.trim())
        .map_err(|_| {
            ServerError::validation_failed(
                "开始时间 started_at 必须为有效的 RFC-3339 时间戳",
                "`started_at` must be a valid RFC-3339 timestamp",
            )
        })?
        .with_timezone(&Utc);
    let ended_at = DateTime::parse_from_rfc3339(envelope.ended_at.trim())
        .map_err(|_| {
            ServerError::validation_failed(
                "结束时间 ended_at 必须为有效的 RFC-3339 时间戳",
                "`ended_at` must be a valid RFC-3339 timestamp",
            )
        })?
        .with_timezone(&Utc);

    if ended_at < started_at {
        return Err(ServerError::validation_failed(
            "结束时间 ended_at 不能早于开始时间 started_at",
            "`ended_at` must be greater than or equal to `started_at`",
        ));
    }

    let summary = &envelope.summary;
    if u128::from(summary.success_requests) + u128::from(summary.failed_requests)
        > u128::from(summary.total_requests)
    {
        return Err(ServerError::validation_failed(
            "success_requests + failed_requests 不能超过 total_requests",
            "`summary.success_requests + summary.failed_requests` must not exceed `summary.total_requests`",
        ));
    }
    validate_non_negative_finite(summary.avg_rps, "summary.avg_rps", "summary.avg_rps")?;
    validate_non_negative_finite(summary.peak_rps, "summary.peak_rps", "summary.peak_rps")?;
    validate_latency_summary(&summary.latency_ms, summary.total_requests)?;

    for entry in &envelope.sla_results {
        if !entry.threshold.is_finite() || !entry.actual.is_finite() {
            return Err(ServerError::validation_failed(
                "SLA 结果中的阈值与实际值必须为有限数值",
                "`sla_results` threshold and actual values must be finite numbers",
            ));
        }
    }

    for point in &envelope.timeseries_1s {
        validate_non_negative_finite(point.rps, "timeseries_1s.rps", "timeseries_1s.rps")?;
        validate_non_negative_finite(
            point.p99_ms,
            "timeseries_1s.p99_ms",
            "timeseries_1s.p99_ms",
        )?;
    }

    let normalized_hdr = match envelope.hdr_histogram_b64.as_deref() {
        Some(raw) => {
            prevalidate_hdr_histogram_b64(raw)?;
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                decode_hdr_histogram_b64(trimmed).map_err(|_| invalid_hdr_error())?;
                Some(trimmed.to_string())
            }
        }
        None => None,
    };

    Ok(ValidatedLoadReportMeta {
        report_key: report_key.to_string(),
        started_at,
        ended_at,
        normalized_hdr,
    })
}

fn sanitize_summary_for_storage(summary: &LoadReportSummary) -> Result<Value, ServerError> {
    let mut cloned = summary.clone();
    if !cloned.error_breakdown.is_empty() {
        let mut scrubbed_map: BTreeMap<String, u64> = BTreeMap::new();
        for (k, v) in cloned.error_breakdown {
            let safe_key = crypto::scrub_secrets(&k);
            let entry = scrubbed_map.entry(safe_key).or_insert(0);
            *entry = entry.saturating_add(v);
        }
        cloned.error_breakdown = scrubbed_map;
    }
    serde_json::to_value(cloned).map_err(|_| ServerError::internal_error())
}

fn push_optional_ref_filters(
    qb: &mut QueryBuilder<'_, Postgres>,
    plan_filter: Option<&str>,
    scenario_filter: Option<&str>,
    source_filter: Option<&str>,
    sla_passed_filter: Option<bool>,
) {
    if let Some(plan_ref) = plan_filter {
        if let Ok(plan_uuid) = Uuid::parse_str(plan_ref) {
            qb.push(" AND (r.plan_id = ");
            qb.push_bind(plan_uuid);
            qb.push(" OR lp.plan_key = ");
            qb.push_bind(plan_ref.to_string());
            qb.push(")");
        } else {
            qb.push(" AND lp.plan_key = ");
            qb.push_bind(plan_ref.to_string());
        }
    }
    if let Some(scenario_ref) = scenario_filter {
        if let Ok(scenario_uuid) = Uuid::parse_str(scenario_ref) {
            qb.push(" AND (r.scenario_id = ");
            qb.push_bind(scenario_uuid);
            qb.push(" OR sc.scenario_key = ");
            qb.push_bind(scenario_ref.to_string());
            qb.push(")");
        } else {
            qb.push(" AND sc.scenario_key = ");
            qb.push_bind(scenario_ref.to_string());
        }
    }
    if let Some(source) = source_filter {
        qb.push(" AND r.source = ");
        qb.push_bind(source.to_string());
    }
    if let Some(sla_passed) = sla_passed_filter {
        qb.push(" AND r.sla_passed = ");
        qb.push_bind(sla_passed);
    }
}

/// `POST /api/projects/{project_ref}/load-reports` — ingests a `LoadReportEnvelope` (`Member+` or `smp_` `write` token).
pub async fn create_load_report(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let envelope: LoadReportEnvelope = ctx.parse_json()?;
    let ValidatedLoadReportMeta {
        report_key,
        started_at,
        ended_at,
        normalized_hdr,
    } = validate_envelope_and_extract_timestamps(&envelope, &project.code)?;

    let summary_json = sanitize_summary_for_storage(&envelope.summary)?;
    let raw_sla_results =
        serde_json::to_value(&envelope.sla_results).map_err(|_| ServerError::internal_error())?;
    let sla_results_json = crypto::scrub_json_secrets(&raw_sla_results);
    let timeseries_json =
        serde_json::to_value(&envelope.timeseries_1s).map_err(|_| ServerError::internal_error())?;
    let source_str = load_report_source_str(envelope.source);

    // Ensure the monthly partition exists before starting the write transaction so partition
    // maintenance uses its own connection without risking pool exhaustion.
    let now = Utc::now();
    ctx.state
        .ensure_monthly_partition("simmock_load_reports", now.date_naive())
        .await?;

    let mut tx = ctx.state.pool.begin().await?;

    let project_exists: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_projects WHERE id = $1 FOR SHARE",
    )
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?;
    if project_exists.is_none() {
        return Err(ServerError::not_found("项目不存在", "Project not found"));
    }

    // Unidirectional lock order: `simmock_scenarios` (FOR SHARE) -> `simmock_load_plans` (FOR SHARE)
    // to stay consistent with `patch_load_plan` and prevent AB-BA deadlocks.
    let scenario_ref = envelope.scenario_id.trim();
    let resolved_scenario: Option<(Uuid, String)> = if scenario_ref.is_empty() {
        None
    } else if let Ok(scenario_uuid) = Uuid::parse_str(scenario_ref) {
        let by_id: Option<(Uuid, String)> = sqlx::query_as(
            "SELECT id, scenario_key FROM simmock_scenarios WHERE project_id = $1 AND id = $2 FOR SHARE",
        )
        .bind(project.id)
        .bind(scenario_uuid)
        .fetch_optional(&mut *tx)
        .await?;
        if by_id.is_some() {
            by_id
        } else {
            sqlx::query_as(
                "SELECT id, scenario_key FROM simmock_scenarios WHERE project_id = $1 AND scenario_key = $2 FOR SHARE",
            )
            .bind(project.id)
            .bind(scenario_ref)
            .fetch_optional(&mut *tx)
            .await?
        }
    } else {
        sqlx::query_as(
            "SELECT id, scenario_key FROM simmock_scenarios WHERE project_id = $1 AND scenario_key = $2 FOR SHARE",
        )
        .bind(project.id)
        .bind(scenario_ref)
        .fetch_optional(&mut *tx)
        .await?
    };

    let plan_ref = envelope.plan_id.trim();
    let resolved_plan: Option<(Uuid, String)> = if plan_ref.is_empty() {
        None
    } else if let Ok(plan_uuid) = Uuid::parse_str(plan_ref) {
        let by_id: Option<(Uuid, String)> = sqlx::query_as(
            "SELECT id, plan_key FROM simmock_load_plans WHERE project_id = $1 AND id = $2 FOR SHARE",
        )
        .bind(project.id)
        .bind(plan_uuid)
        .fetch_optional(&mut *tx)
        .await?;
        if by_id.is_some() {
            by_id
        } else {
            sqlx::query_as(
                "SELECT id, plan_key FROM simmock_load_plans WHERE project_id = $1 AND plan_key = $2 FOR SHARE",
            )
            .bind(project.id)
            .bind(plan_ref)
            .fetch_optional(&mut *tx)
            .await?
        }
    } else {
        sqlx::query_as(
            "SELECT id, plan_key FROM simmock_load_plans WHERE project_id = $1 AND plan_key = $2 FOR SHARE",
        )
        .bind(project.id)
        .bind(plan_ref)
        .fetch_optional(&mut *tx)
        .await?
    };

    let plan_id = resolved_plan.as_ref().map(|(id, _)| *id);
    let plan_key = resolved_plan.map(|(_, key)| key);
    let scenario_id = resolved_scenario.as_ref().map(|(id, _)| *id);
    let scenario_key = resolved_scenario.map(|(_, key)| key);
    let created_by = principal.as_user().map(|u| u.user_id);

    #[derive(FromRow)]
    struct InsertedReportRow {
        id: Uuid,
        project_id: Uuid,
        plan_id: Option<Uuid>,
        scenario_id: Option<Uuid>,
        report_key: String,
        source: String,
        started_at: DateTime<Utc>,
        ended_at: DateTime<Utc>,
        summary: Value,
        sla_passed: bool,
        sla_results: Value,
        timeseries_1s: Value,
        hdr_histogram_b64: Option<String>,
        created_by: Option<Uuid>,
        created_at: DateTime<Utc>,
    }

    let insert_res = sqlx::query_as::<_, InsertedReportRow>(
        r#"
        INSERT INTO simmock_load_reports (
            project_id, plan_id, scenario_id, report_key, source,
            started_at, ended_at, summary, sla_passed, sla_results,
            timeseries_1s, hdr_histogram_b64, created_by, created_at
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
        RETURNING
            id, project_id, plan_id, scenario_id, report_key, source,
            started_at, ended_at, summary, sla_passed, sla_results,
            timeseries_1s, hdr_histogram_b64, created_by, created_at
        "#,
    )
    .bind(project.id)
    .bind(plan_id)
    .bind(scenario_id)
    .bind(&report_key)
    .bind(source_str)
    .bind(started_at)
    .bind(ended_at)
    .bind(&summary_json)
    .bind(envelope.sla_passed)
    .bind(&sla_results_json)
    .bind(&timeseries_json)
    .bind(&normalized_hdr)
    .bind(created_by)
    .bind(now)
    .fetch_one(&mut *tx)
    .await;

    let inserted = match insert_res {
        Ok(row) => row,
        Err(err) => {
            if is_foreign_key_violation(&err) {
                return Err(ServerError::not_found(
                    "关联的项目、压测计划或场景不存在或已被并发删除",
                    "Referenced project, load plan, or scenario not found or was concurrently deleted",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "load_report.create", "load_report")
            .with_project_id(Some(project.id))
            .with_target_id(inserted.id.to_string())
            .with_detail(json!({
                "report_key": inserted.report_key,
                "source": inserted.source,
                "plan_id": inserted.plan_id,
                "scenario_id": inserted.scenario_id,
                "sla_passed": inserted.sla_passed
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    let has_hdr_histogram = inserted
        .hdr_histogram_b64
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());

    let detail = LoadReportDetailDto {
        id: inserted.id,
        project_id: inserted.project_id,
        plan_id: inserted.plan_id,
        plan_key,
        scenario_id: inserted.scenario_id,
        scenario_key,
        report_key: inserted.report_key,
        source: inserted.source,
        started_at: inserted.started_at,
        ended_at: inserted.ended_at,
        summary: inserted.summary,
        sla_passed: inserted.sla_passed,
        sla_results: inserted.sla_results,
        timeseries_1s: inserted.timeseries_1s,
        hdr_histogram_b64: inserted.hdr_histogram_b64,
        has_hdr_histogram,
        created_by: inserted.created_by,
        created_at: inserted.created_at,
    };

    Ok(json_response(
        StatusCode::CREATED,
        &json!({ "load_report": detail }),
    ))
}

/// `GET /api/projects/{project_ref}/load-reports` — paginated list with optional filters (`Viewer+`).
pub async fn list_load_reports(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let (page, page_size, offset) = ctx.pagination()?;

    let plan_filter = ctx
        .query_param("plan_id")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let scenario_filter = ctx
        .query_param("scenario_id")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let source_filter = match ctx.query_param("source") {
        Some(raw) if !raw.trim().is_empty() => Some(parse_source_filter(&raw)?),
        _ => None,
    };
    let sla_passed_filter = match ctx.query_param("sla_passed") {
        Some(raw) if !raw.trim().is_empty() => Some(parse_bool_filter(&raw, "sla_passed")?),
        _ => None,
    };

    let mut count_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT COUNT(*)
        FROM simmock_load_reports r
        LEFT JOIN simmock_load_plans lp ON lp.id = r.plan_id
        LEFT JOIN simmock_scenarios sc ON sc.id = r.scenario_id
        WHERE r.project_id = 
        "#,
    );
    count_qb.push_bind(project.id);
    push_optional_ref_filters(
        &mut count_qb,
        plan_filter.as_deref(),
        scenario_filter.as_deref(),
        source_filter.as_deref(),
        sla_passed_filter,
    );

    let total: i64 = count_qb
        .build_query_scalar()
        .fetch_one(&ctx.state.pool)
        .await?;

    let mut list_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT
            r.id,
            r.project_id,
            r.plan_id,
            lp.plan_key,
            r.scenario_id,
            sc.scenario_key,
            r.report_key,
            r.source,
            r.started_at,
            r.ended_at,
            r.summary,
            r.sla_passed,
            r.sla_results,
            (r.hdr_histogram_b64 IS NOT NULL AND btrim(r.hdr_histogram_b64) <> '') AS has_hdr_histogram,
            r.created_by,
            r.created_at
        FROM simmock_load_reports r
        LEFT JOIN simmock_load_plans lp ON lp.id = r.plan_id
        LEFT JOIN simmock_scenarios sc ON sc.id = r.scenario_id
        WHERE r.project_id = 
        "#,
    );
    list_qb.push_bind(project.id);
    push_optional_ref_filters(
        &mut list_qb,
        plan_filter.as_deref(),
        scenario_filter.as_deref(),
        source_filter.as_deref(),
        sla_passed_filter,
    );
    list_qb.push(" ORDER BY r.created_at DESC, r.id DESC LIMIT ");
    list_qb.push_bind(page_size);
    list_qb.push(" OFFSET ");
    list_qb.push_bind(offset);

    let items = list_qb
        .build_query_as::<LoadReportSummaryDto>()
        .fetch_all(&ctx.state.pool)
        .await?;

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

/// `GET /api/projects/{project_ref}/load-reports/trends` — chronological trend points and lossless HdrHistogram merge (`Viewer+`).
pub async fn get_load_report_trends(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let plan_filter = ctx
        .query_param("plan_id")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let scenario_filter = ctx
        .query_param("scenario_id")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let source_filter = match ctx.query_param("source") {
        Some(raw) if !raw.trim().is_empty() => Some(parse_source_filter(&raw)?),
        _ => None,
    };
    let limit = match ctx.query_param("limit") {
        Some(raw) if !raw.trim().is_empty() => {
            let parsed = raw.trim().parse::<i64>().map_err(|_| {
                ServerError::validation_failed(
                    "趋势窗口参数 limit 必须为整数",
                    "Query parameter `limit` must be an integer",
                )
            })?;
            parsed.clamp(1, 100)
        }
        _ => 20,
    };

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT
            r.id,
            r.report_key,
            r.plan_id,
            lp.plan_key,
            r.scenario_id,
            sc.scenario_key,
            r.source,
            r.started_at,
            r.ended_at,
            r.summary,
            r.sla_passed,
            r.hdr_histogram_b64
        FROM simmock_load_reports r
        LEFT JOIN simmock_load_plans lp ON lp.id = r.plan_id
        LEFT JOIN simmock_scenarios sc ON sc.id = r.scenario_id
        WHERE r.project_id = 
        "#,
    );
    qb.push_bind(project.id);
    push_optional_ref_filters(
        &mut qb,
        plan_filter.as_deref(),
        scenario_filter.as_deref(),
        source_filter.as_deref(),
        None,
    );
    qb.push(" ORDER BY r.started_at DESC, r.created_at DESC, r.id DESC LIMIT ");
    qb.push_bind(limit);

    let mut rows = qb
        .build_query_as::<TrendSourceRow>()
        .fetch_all(&ctx.state.pool)
        .await?;

    // Reverse into chronological ascending order (`started_at ASC`).
    rows.reverse();

    let mut points = Vec::with_capacity(rows.len());
    let mut hdr_refs: Vec<&str> = Vec::new();
    let mut passed_reports: usize = 0;

    for row in &rows {
        if row.sla_passed {
            passed_reports += 1;
        }
        if let Some(hdr) = row
            .hdr_histogram_b64
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            hdr_refs.push(hdr);
        }

        let summary_parsed: LoadReportSummary = serde_json::from_value(row.summary.clone())
            .unwrap_or_else(|_| LoadReportSummary {
                total_requests: 0,
                success_requests: 0,
                failed_requests: 0,
                avg_rps: 0.0,
                peak_rps: 0.0,
                latency_ms: LatencySummaryMs {
                    min: 0.0,
                    avg: 0.0,
                    p50: 0.0,
                    p90: 0.0,
                    p95: 0.0,
                    p99: 0.0,
                    p999: 0.0,
                    max: 0.0,
                },
                error_breakdown: BTreeMap::new(),
            });

        let error_rate = if summary_parsed.total_requests > 0 {
            summary_parsed.failed_requests as f64 / summary_parsed.total_requests as f64
        } else {
            0.0
        };

        points.push(LoadReportTrendPoint {
            id: row.id,
            report_key: row.report_key.clone(),
            plan_id: row.plan_id,
            plan_key: row.plan_key.clone(),
            scenario_id: row.scenario_id,
            scenario_key: row.scenario_key.clone(),
            source: row.source.clone(),
            started_at: row.started_at,
            ended_at: row.ended_at,
            total_requests: summary_parsed.total_requests,
            success_requests: summary_parsed.success_requests,
            failed_requests: summary_parsed.failed_requests,
            error_rate,
            avg_rps: summary_parsed.avg_rps,
            peak_rps: summary_parsed.peak_rps,
            latency_ms: summary_parsed.latency_ms,
            sla_passed: row.sla_passed,
        });
    }

    let total_reports = points.len();
    let pass_rate = if total_reports > 0 {
        passed_reports as f64 / total_reports as f64
    } else {
        0.0
    };

    let merged_latency_ms = if hdr_refs.is_empty() {
        None
    } else {
        let safe_refs: Vec<&str> = hdr_refs
            .iter()
            .copied()
            .filter(|snap| {
                if prevalidate_hdr_histogram_b64(snap).is_err() {
                    tracing::warn!(
                        project_id = %project.id,
                        "Skipping invalid HdrHistogram snapshot during trend merge prevalidation"
                    );
                    false
                } else {
                    true
                }
            })
            .collect();

        if safe_refs.is_empty() {
            None
        } else {
            match merge_hdr_histograms_b64(&safe_refs) {
                Ok(merged) if !merged.is_empty() => Some(histogram_to_latency_summary(&merged)),
                Ok(_) => None,
                Err(err) => {
                    tracing::warn!(
                        project_id = %project.id,
                        error = %err,
                        "Batch HdrHistogram merge failed; falling back to per-report prevalidated merge"
                    );
                    let mut merged = new_latency_histogram();
                    merged.auto(true);
                    let mut any_added = false;
                    for snap in &safe_refs {
                        if prevalidate_hdr_histogram_b64(snap).is_err() {
                            continue;
                        }
                        match decode_hdr_histogram_b64(snap) {
                            Ok(hist) => {
                                if let Err(add_err) = merged.add(&hist) {
                                    tracing::warn!(
                                        project_id = %project.id,
                                        error = %add_err,
                                        "Skipping incompatible HdrHistogram snapshot during trend fallback merge"
                                    );
                                } else {
                                    any_added = true;
                                }
                            }
                            Err(dec_err) => {
                                tracing::warn!(
                                    project_id = %project.id,
                                    error = %dec_err,
                                    "Skipping corrupted HdrHistogram snapshot during trend fallback merge"
                                );
                            }
                        }
                    }
                    if any_added && !merged.is_empty() {
                        Some(histogram_to_latency_summary(&merged))
                    } else {
                        None
                    }
                }
            }
        }
    };

    let summary = LoadReportTrendsSummary {
        total_reports,
        passed_reports,
        pass_rate,
        merged_latency_ms,
    };

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "points": points,
            "summary": summary
        }),
    ))
}

/// `GET /api/projects/{project_ref}/load-reports/{report_id}` — fetches full report details (`Viewer+`).
pub async fn get_load_report(
    ctx: &RequestContext,
    project_ref: &str,
    report_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let report_id = parse_uuid_param(report_id_raw, "压测报告 ID", "load report ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let detail = sqlx::query_as::<_, LoadReportDetailDto>(
        r#"
        SELECT
            r.id,
            r.project_id,
            r.plan_id,
            lp.plan_key,
            r.scenario_id,
            sc.scenario_key,
            r.report_key,
            r.source,
            r.started_at,
            r.ended_at,
            r.summary,
            r.sla_passed,
            r.sla_results,
            r.timeseries_1s,
            r.hdr_histogram_b64,
            (r.hdr_histogram_b64 IS NOT NULL AND btrim(r.hdr_histogram_b64) <> '') AS has_hdr_histogram,
            r.created_by,
            r.created_at
        FROM simmock_load_reports r
        LEFT JOIN simmock_load_plans lp ON lp.id = r.plan_id
        LEFT JOIN simmock_scenarios sc ON sc.id = r.scenario_id
        WHERE r.project_id = $1 AND r.id = $2
        "#,
    )
    .bind(project.id)
    .bind(report_id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| ServerError::not_found("压测报告不存在", "Load report not found"))?;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "load_report": detail }),
    ))
}

/// `DELETE /api/projects/{project_ref}/load-reports/{report_id}` — deletes a load report (`Admin+` JWT only; `smp_` tokens rejected).
pub async fn delete_load_report(
    ctx: &RequestContext,
    project_ref: &str,
    report_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let report_id = parse_uuid_param(report_id_raw, "压测报告 ID", "load report ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Admin).await?;

    let mut tx = ctx.state.pool.begin().await?;
    let deleted_key: Option<String> = sqlx::query_scalar(
        "DELETE FROM simmock_load_reports WHERE project_id = $1 AND id = $2 RETURNING report_key",
    )
    .bind(project.id)
    .bind(report_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(report_key) = deleted_key else {
        return Err(ServerError::not_found("压测报告不存在", "Load report not found"));
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "load_report.delete", "load_report")
            .with_project_id(Some(project.id))
            .with_target_id(report_id.to_string())
            .with_detail(json!({
                "report_key": report_key
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "ok": true,
            "deleted_load_report_id": report_id
        }),
    ))
}
