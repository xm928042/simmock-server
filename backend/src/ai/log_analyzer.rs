use std::collections::BTreeSet;
use std::sync::OnceLock;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::auth::{authorize_project_access, resolve_project, AuthPrincipal, ProjectRole};
use crate::error::ServerError;

/// Default analysis window in hours.
pub const DEFAULT_WINDOW_HOURS: i64 = 24;

/// Maximum number of UTC calendar days rendered in the daily breakdown.
pub const MAX_DAILY_DAYS: i64 = 14;

/// Upper bound for distinct client IP counting.
pub const DISTINCT_IP_CAP: i64 = 1_000;

/// Latency threshold (milliseconds) for `slow_request`.
pub const SLOW_REQUEST_THRESHOLD_MS: i32 = 1_000;

const MAX_REPORT_CHARS: usize = 14_000;

/// Scope parsed from the user query and optional page context.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectScope {
    pub project_id: Option<Uuid>,
    pub api_id: Option<Uuid>,
}

/// Deterministic query parameters parsed from the natural-language request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LogQuerySpec {
    pub window_hours: i64,
    pub daily_truncated: bool,
    pub protocol_filter: Option<String>,
    pub status_codes: Vec<i32>,
    pub status_class: Option<String>,
    pub project_scope: ProjectScope,
}

/// Summary of the aggregation scope applied to the query.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogScopeSummary {
    pub mode: String,
    pub project_id: Option<Uuid>,
    pub api_id: Option<Uuid>,
    pub accessible_project_count: i64,
}

/// Top-level call metrics for the selected window.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LogOverview {
    pub total_calls: i64,
    pub success_count: i64,
    pub success_rate_pct: f64,
    pub error_5xx_count: i64,
    pub error_5xx_rate_pct: f64,
    pub unmatched_count: i64,
    pub avg_latency_ms: Option<f64>,
    pub max_latency_ms: Option<i32>,
    pub p95_latency_ms: Option<i32>,
    pub p99_latency_ms: Option<i32>,
    pub latency_sample_count: i64,
}

/// Daily bucket aggregated by UTC calendar day.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyBucket {
    pub day: String,
    pub total_calls: i64,
    pub success_count: i64,
    pub error_5xx_count: i64,
    pub unmatched_count: i64,
    pub avg_latency_ms: Option<f64>,
}

/// Hourly bucket aggregated by UTC hour (0..23).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HourlyBucket {
    pub hour: i32,
    pub count: i64,
}

/// Ranked entity (API or project).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RankedItem {
    pub id: Uuid,
    pub name: String,
    pub count: i64,
    pub detail: Option<String>,
}

/// Client IP call count.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpCount {
    pub ip: String,
    pub count: i64,
}

/// Evidence-based anomaly category report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnomalyCategoryReport {
    pub category: String,
    pub count: i64,
    pub pct: f64,
    pub statuses: Vec<i32>,
    pub rules: Vec<String>,
    pub first_at: Option<DateTime<Utc>>,
    pub last_at: Option<DateTime<Utc>>,
    pub top_apis: Vec<RankedItem>,
}

/// Comparison against the adjacent equal-length previous window.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowComparison {
    pub previous_window_start: DateTime<Utc>,
    pub previous_window_end: DateTime<Utc>,
    pub previous_total_calls: i64,
    pub current_total_calls: i64,
    pub call_count_delta: i64,
    pub call_count_multiplier: Option<f64>,
    pub has_baseline: bool,
    pub newly_emerged_status_codes: Vec<i32>,
    pub newly_emerged_failure_rules: Vec<String>,
    pub newly_emerged_anomaly_categories: Vec<String>,
}

/// Full deterministic call-log diagnostic report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogDiagnosticReport {
    pub generated_at: DateTime<Utc>,
    pub query: LogQuerySpec,
    pub scope: LogScopeSummary,
    pub window_start: DateTime<Utc>,
    pub window_end: DateTime<Utc>,
    pub overview: LogOverview,
    pub daily: Vec<DailyBucket>,
    pub hourly: Vec<HourlyBucket>,
    pub multi_day_hourly_cumulative: bool,
    pub top_apis: Vec<RankedItem>,
    pub top_projects: Vec<RankedItem>,
    pub top_ips: Vec<IpCount>,
    pub distinct_ip_count: i64,
    pub distinct_ip_at_cap: bool,
    pub anomalies: Vec<AnomalyCategoryReport>,
    pub comparison: Option<WindowComparison>,
}

fn nearest_rank_index(sample_count: i64, percentile: u8) -> i64 {
    if sample_count <= 0 {
        return 0;
    }
    let n = i128::from(sample_count);
    let p = i128::from(percentile);
    let rank = (p * n + 99) / 100;
    let index = (rank - 1).max(0);
    i64::try_from(index).unwrap_or(i64::MAX)
}

fn is_ascii_word_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn find_ascii_token(haystack: &str, token: &str) -> Option<usize> {
    let mut start = 0usize;
    while start <= haystack.len() {
        let rel = haystack.get(start..)?.find(token)?;
        let idx = start + rel;
        let before_ok = haystack
            .get(..idx)
            .and_then(|s| s.chars().next_back())
            .is_none_or(|ch| !is_ascii_word_char(ch));
        let after = idx + token.len();
        let after_ok = haystack
            .get(after..)
            .and_then(|s| s.chars().next())
            .is_none_or(|ch| !is_ascii_word_char(ch));
        if before_ok && after_ok {
            return Some(idx);
        }
        start = idx + token.len().max(1);
    }
    None
}

fn window_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:最近|过去|近|前|last|past|recent)?\s*(\d+(?:\.\d+)?)\s*(小时|钟头|hours?|hrs?|h|天|日|days?|d|周|星期|weeks?|w)",
        )
        .expect("window regex must compile")
    })
}

fn parse_window_hours(query: &str) -> Option<i64> {
    for caps in window_regex().captures_iter(query) {
        let Some(value_match) = caps.get(1) else {
            continue;
        };
        let Some(unit_match) = caps.get(2) else {
            continue;
        };
        let unit = unit_match.as_str().to_ascii_lowercase();
        let full_end = unit_match.end();
        if unit.is_ascii()
            && query
                .get(full_end..)
                .and_then(|s| s.chars().next())
                .is_some_and(|ch| ch.is_ascii_alphabetic())
        {
            continue;
        }
        let Ok(value) = value_match.as_str().parse::<f64>() else {
            continue;
        };
        if !value.is_finite() || value <= 0.0 {
            continue;
        }
        let multiplier = if unit.contains("小时")
            || unit.contains("钟头")
            || unit.starts_with("hour")
            || unit.starts_with("hr")
            || unit == "h"
        {
            1.0
        } else if unit.contains('天')
            || unit.contains('日')
            || unit.starts_with("day")
            || unit == "d"
        {
            24.0
        } else if unit.contains('周')
            || unit.contains("星期")
            || unit.starts_with("week")
            || unit == "w"
        {
            168.0
        } else {
            continue;
        };
        let hours_f = (value * multiplier).ceil();
        if !hours_f.is_finite() {
            continue;
        }
        const MAX_WINDOW_HOURS: f64 = 24.0 * 365.0 * 100.0;
        let hours = hours_f.clamp(1.0, MAX_WINDOW_HOURS) as i64;
        return Some(hours);
    }
    None
}

fn detect_protocol(query: &str) -> Option<String> {
    let lower = query.to_lowercase();
    let candidates: &[(&'static str, &'static str, bool)] = &[
        ("https", "http", true),
        ("http", "http", true),
        ("graphql", "graphql", true),
        ("gql", "graphql", true),
        ("websocket", "websocket", true),
        ("web socket", "websocket", false),
        ("ws", "websocket", true),
        ("grpc", "grpc", true),
        ("sse", "sse", true),
        ("server-sent events", "sse", false),
        ("server sent events", "sse", false),
        ("事件流", "sse", false),
    ];
    let mut best: Option<(usize, &'static str)> = None;
    for &(needle, protocol, ascii_token) in candidates {
        let pos = if ascii_token {
            find_ascii_token(&lower, needle)
        } else {
            lower.find(needle)
        };
        let Some(pos) = pos else {
            continue;
        };
        if best.is_none_or(|(best_pos, _)| pos < best_pos) {
            best = Some((pos, protocol));
        }
    }
    best.map(|(_, proto)| proto.to_string())
}

fn extract_status_codes(query: &str) -> Vec<i32> {
    let mut codes = BTreeSet::new();
    let mut run = String::new();
    let flush = |run: &mut String, codes: &mut BTreeSet<i32>| {
        if run.len() == 3 {
            let first = run.as_bytes()[0];
            if (b'1'..=b'5').contains(&first) {
                if let Ok(code) = run.parse::<i32>() {
                    codes.insert(code);
                }
            }
        }
        run.clear();
    };
    for ch in query.chars() {
        if ch.is_ascii_digit() {
            run.push(ch);
        } else {
            flush(&mut run, &mut codes);
        }
    }
    flush(&mut run, &mut codes);
    codes.into_iter().collect()
}

fn detect_status_class(query: &str) -> Option<String> {
    let lower = query.to_lowercase();
    let p4 = find_ascii_token(&lower, "4xx");
    let p5 = find_ascii_token(&lower, "5xx");
    match (p4, p5) {
        (Some(a), Some(b)) => Some((if a <= b { "4xx" } else { "5xx" }).to_string()),
        (Some(_), None) => Some("4xx".to_string()),
        (None, Some(_)) => Some("5xx".to_string()),
        (None, None) => None,
    }
}

fn context_uuid(context: Option<&Value>, key: &str) -> Option<Uuid> {
    context?
        .get(key)?
        .as_str()
        .and_then(|raw| Uuid::parse_str(raw.trim()).ok())
}

fn parse_project_scope(query: &str, context: Option<&Value>) -> ProjectScope {
    let lower = query.to_lowercase();
    let broad_phrases = [
        "所有项目",
        "全部项目",
        "跨项目",
        "全局",
        "all projects",
        "across projects",
    ];
    if broad_phrases.iter().any(|phrase| lower.contains(phrase)) {
        return ProjectScope::default();
    }
    let project_phrases = [
        "这个项目",
        "当前项目",
        "本项目",
        "该项目",
        "此项目",
        "this project",
        "current project",
    ];
    let api_phrases = [
        "这个接口",
        "当前接口",
        "本接口",
        "该接口",
        "此接口",
        "这个 api",
        "这个api",
        "this api",
        "this endpoint",
        "this interface",
        "current api",
        "current endpoint",
        "current interface",
    ];
    let project_requested = project_phrases.iter().any(|phrase| lower.contains(phrase));
    let api_requested = api_phrases.iter().any(|phrase| lower.contains(phrase));
    let project_id = if project_requested {
        context_uuid(context, "project_id")
    } else {
        None
    };
    let api_id = if api_requested {
        context_uuid(context, "api_id")
    } else {
        None
    };
    ProjectScope { project_id, api_id }
}

/// Parses a natural-language call-log query and optional page context into a deterministic query spec.
#[must_use]
pub fn parse_log_query_spec(query: &str, context: Option<&Value>) -> LogQuerySpec {
    let window_hours = parse_window_hours(query).unwrap_or(DEFAULT_WINDOW_HOURS);
    let daily_truncated = window_hours > MAX_DAILY_DAYS * 24;
    LogQuerySpec {
        window_hours,
        daily_truncated,
        protocol_filter: detect_protocol(query),
        status_codes: extract_status_codes(query),
        status_class: detect_status_class(query),
        project_scope: parse_project_scope(query, context),
    }
}

fn header_value_pred(prefix: &str, value_condition: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM jsonb_each_text(CASE WHEN jsonb_typeof({prefix}response_headers) = 'object' THEN {prefix}response_headers ELSE jsonb_build_object() END) AS hdr(k, v) WHERE lower(hdr.k) = 'x-mock-fallback' AND {value_condition})"
    )
}

fn execution_failed_pred(prefix: &str) -> String {
    let rule = format!("lower(COALESCE({prefix}matched_rule, ''))");
    let source = format!("lower(COALESCE({prefix}match_diagnostics->>'source', ''))");
    let detail = format!("lower(COALESCE({prefix}match_diagnostics->>'detail', ''))");
    format!(
        "({rule} IN ('stub_error','template_error','pre_step_error','post_step_error','post_steps_failed','pre_steps_failed','render_error','execution_failed') OR {source} IN ('template_error','pre_step_error','post_step_error','post_steps_failed','pre_steps_failed','render_error','execution_failed') OR {rule} LIKE '%step%fail%' OR {source} LIKE '%step%fail%' OR {detail} LIKE '%pre_step%' OR {detail} LIKE '%post_step%' OR {detail} LIKE '%template_error%' OR {detail} LIKE '%template_failed%')"
    )
}

fn upstream_timeout_pred(prefix: &str) -> String {
    let rule = format!("lower(COALESCE({prefix}matched_rule, ''))");
    let source = format!("lower(COALESCE({prefix}match_diagnostics->>'source', ''))");
    let detail = format!("lower(COALESCE({prefix}match_diagnostics->>'detail', ''))");
    let header = header_value_pred(prefix, "lower(btrim(hdr.v)) = 'timeout'");
    format!(
        "(({prefix}response_status = 504 AND {prefix}example_id IS NULL) OR {header} OR {rule} IN ('upstream_timeout','timeout','proxy_timeout','fallback_timeout','proxy_error_timeout') OR {rule} LIKE '%fallback%timeout%' OR {rule} LIKE '%upstream%timeout%' OR {source} IN ('upstream_timeout','timeout','proxy_timeout','fallback_timeout') OR {detail} IN ('upstream.timeout','timeout','server.proxy_timeout','gateway.upstream_timeout') OR {detail} LIKE '%upstream%timeout%' OR {detail} LIKE '%fallback%timeout%')"
    )
}

fn upstream_connect_failed_pred(prefix: &str, timeout_pred: &str) -> String {
    let rule = format!("lower(COALESCE({prefix}matched_rule, ''))");
    let source = format!("lower(COALESCE({prefix}match_diagnostics->>'source', ''))");
    let detail = format!("lower(COALESCE({prefix}match_diagnostics->>'detail', ''))");
    let header = header_value_pred(prefix, "lower(btrim(hdr.v)) LIKE '%connect%'");
    format!(
        "(NOT ({timeout_pred}) AND (({prefix}response_status = 502 AND {prefix}example_id IS NULL) OR {header} OR {rule} IN ('upstream_connect_failed','connect_failed','fallback_connect_failed','proxy_connect_failed','proxy_error','connection_failed') OR {rule} LIKE '%connect%fail%' OR {source} IN ('upstream_connect_failed','connect_failed','proxy_error','connection_failed') OR {detail} LIKE '%connect%fail%' OR {detail} LIKE '%connection%refused%' OR {detail} LIKE '%upstream_unavailable%' OR {detail} LIKE '%proxy_failed%' OR {detail} LIKE '%unreachable%'))"
    )
}

struct AnomalyPredicates {
    success: String,
    unmatched: String,
    stub_miss: String,
    execution_failed: String,
    upstream_timeout: String,
    upstream_connect_failed: String,
    example_configured_status: String,
    unrecorded_rule_status: String,
    slow_request: String,
}

impl AnomalyPredicates {
    fn new(prefix: &str) -> Self {
        let unmatched = format!("({prefix}api_id IS NULL)");
        let stub_miss = format!(
            "({prefix}api_id IS NOT NULL AND {prefix}example_id IS NULL AND ({prefix}matched_rule = 'stub_miss' OR {prefix}response_status = 406))"
        );
        let execution_failed = execution_failed_pred(prefix);
        let upstream_timeout = upstream_timeout_pred(prefix);
        let upstream_connect_failed = upstream_connect_failed_pred(prefix, &upstream_timeout);
        let example_configured_status = format!(
            "({prefix}example_id IS NOT NULL AND {prefix}response_status IS NOT NULL AND {prefix}response_status >= 400 AND NOT ({execution_failed}) AND NOT ({upstream_timeout}) AND NOT ({upstream_connect_failed}) AND NOT ({unmatched}))"
        );
        let unrecorded_rule_status = format!(
            "({prefix}response_status IS NOT NULL AND {prefix}response_status >= 400 AND {prefix}example_id IS NULL AND NOT ({execution_failed}) AND NOT ({upstream_timeout}) AND NOT ({upstream_connect_failed}) AND NOT ({unmatched}) AND NOT ({stub_miss}))"
        );
        let slow_request = format!(
            "(COALESCE({prefix}total_ms, {prefix}latency_ms) IS NOT NULL AND COALESCE({prefix}total_ms, {prefix}latency_ms) >= {SLOW_REQUEST_THRESHOLD_MS})"
        );
        let success = format!(
            "({prefix}response_status IS NOT NULL AND {prefix}response_status < 400 AND {prefix}api_id IS NOT NULL AND NOT ({execution_failed}) AND NOT ({upstream_timeout}) AND NOT ({upstream_connect_failed}))"
        );
        Self {
            success,
            unmatched,
            stub_miss,
            execution_failed,
            upstream_timeout,
            upstream_connect_failed,
            example_configured_status,
            unrecorded_rule_status,
            slow_request,
        }
    }
}

#[derive(Clone, Copy)]
struct TimeWindow {
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    end_inclusive: bool,
}

struct LogFilter<'a> {
    user_id: Uuid,
    is_super_admin: bool,
    project_id: Option<Uuid>,
    api_id: Option<Uuid>,
    protocol: Option<&'a str>,
    status_codes: &'a [i32],
    status_class: Option<&'a str>,
}

fn push_log_filters<'q>(
    qb: &mut QueryBuilder<'q, Postgres>,
    filter: &LogFilter<'_>,
    window: TimeWindow,
) {
    qb.push(" AND l.project_id IN (SELECT p.id FROM simmock_projects p LEFT JOIN simmock_project_members m ON m.project_id = p.id AND m.user_id = ");
    qb.push_bind(filter.user_id);
    qb.push(" WHERE p.is_disabled = FALSE AND (");
    qb.push_bind(filter.is_super_admin);
    qb.push(" OR m.user_id IS NOT NULL OR p.is_public = TRUE))");
    qb.push(" AND l.created_at >= ");
    qb.push_bind(window.start);
    if window.end_inclusive {
        qb.push(" AND l.created_at <= ");
    } else {
        qb.push(" AND l.created_at < ");
    }
    qb.push_bind(window.end);
    if let Some(project_id) = filter.project_id {
        qb.push(" AND l.project_id = ");
        qb.push_bind(project_id);
    }
    if let Some(api_id) = filter.api_id {
        qb.push(" AND l.api_id = ");
        qb.push_bind(api_id);
    }
    if let Some(protocol) = filter.protocol {
        qb.push(" AND l.protocol = ");
        qb.push_bind(protocol.to_string());
    }
    let class_range = match filter.status_class {
        Some("4xx") => Some((400, 499)),
        Some("5xx") => Some((500, 599)),
        _ => None,
    };
    if !filter.status_codes.is_empty() || class_range.is_some() {
        qb.push(" AND (");
        let mut first = true;
        if !filter.status_codes.is_empty() {
            qb.push("l.response_status IN (");
            for (idx, code) in filter.status_codes.iter().enumerate() {
                if idx > 0 {
                    qb.push(", ");
                }
                qb.push_bind(*code);
            }
            qb.push(")");
            first = false;
        }
        if let Some((lo, hi)) = class_range {
            if !first {
                qb.push(" OR ");
            }
            qb.push("l.response_status BETWEEN ");
            qb.push_bind(lo);
            qb.push(" AND ");
            qb.push_bind(hi);
        }
        qb.push(")");
    }
}

fn pct(part: i64, total: i64) -> f64 {
    if total > 0 {
        (part as f64) * 100.0 / (total as f64)
    } else {
        0.0
    }
}

async fn fetch_accessible_project_count(
    pool: &PgPool,
    user_id: Uuid,
    is_super_admin: bool,
) -> Result<i64, ServerError> {
    let count: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*)::bigint
        FROM simmock_projects p
        LEFT JOIN simmock_project_members m ON m.project_id = p.id AND m.user_id = $1
        WHERE p.is_disabled = FALSE AND ($2 OR m.user_id IS NOT NULL OR p.is_public = TRUE)
        "#,
    )
    .bind(user_id)
    .bind(is_super_admin)
    .fetch_one(pool)
    .await?;
    Ok(count)
}

async fn validate_scope_access(
    pool: &PgPool,
    principal: &AuthPrincipal,
    scope: &ProjectScope,
) -> Result<(), ServerError> {
    if let Some(project_id) = scope.project_id {
        let project = resolve_project(pool, &project_id.to_string()).await?;
        authorize_project_access(pool, principal, &project, ProjectRole::Viewer).await?;
    }
    if let Some(api_id) = scope.api_id {
        let project_id: Option<Uuid> =
            sqlx::query_scalar("SELECT project_id FROM simmock_apis WHERE id = $1")
                .bind(api_id)
                .fetch_optional(pool)
                .await?;
        let project_id = project_id.ok_or_else(|| {
            ServerError::not_found("接口不存在", "API not found")
        })?;
        if scope
            .project_id
            .is_some_and(|scoped_pid| scoped_pid != project_id)
        {
            return Err(ServerError::not_found(
                "接口不存在或不属于指定项目",
                "API not found in the specified project",
            ));
        }
        let project = resolve_project(pool, &project_id.to_string()).await?;
        authorize_project_access(pool, principal, &project, ProjectRole::Viewer).await?;
    }
    Ok(())
}

#[derive(FromRow)]
struct OverviewRow {
    total_calls: i64,
    success_count: i64,
    error_5xx_count: i64,
    unmatched_count: i64,
    avg_latency_ms: Option<f64>,
    max_latency_ms: Option<i32>,
    latency_sample_count: i64,
}

async fn fetch_overview_row(
    pool: &PgPool,
    filter: &LogFilter<'_>,
    window: TimeWindow,
    preds: &AnomalyPredicates,
) -> Result<OverviewRow, ServerError> {
    let mut qb = QueryBuilder::new(format!(
        "SELECT COUNT(*)::bigint AS total_calls, \
         COUNT(*) FILTER (WHERE {})::bigint AS success_count, \
         COUNT(*) FILTER (WHERE l.response_status BETWEEN 500 AND 599)::bigint AS error_5xx_count, \
         COUNT(*) FILTER (WHERE l.api_id IS NULL)::bigint AS unmatched_count, \
         AVG(COALESCE(l.total_ms, l.latency_ms))::float8 AS avg_latency_ms, \
         MAX(COALESCE(l.total_ms, l.latency_ms)) AS max_latency_ms, \
         COUNT(COALESCE(l.total_ms, l.latency_ms))::bigint AS latency_sample_count \
         FROM simmock_request_logs l WHERE 1=1",
        preds.success.as_str()
    ));
    push_log_filters(&mut qb, filter, window);
    let row = qb.build_query_as::<OverviewRow>().fetch_one(pool).await?;
    Ok(row)
}

#[derive(FromRow)]
struct PercentileRow {
    p95: Option<i32>,
    p99: Option<i32>,
}

async fn fetch_percentiles(
    pool: &PgPool,
    filter: &LogFilter<'_>,
    window: TimeWindow,
    p95_index: i64,
    p99_index: i64,
) -> Result<PercentileRow, ServerError> {
    let mut qb = QueryBuilder::new(
        "WITH samples AS (SELECT COALESCE(l.total_ms, l.latency_ms) AS lat FROM simmock_request_logs l WHERE 1=1",
    );
    push_log_filters(&mut qb, filter, window);
    qb.push(" AND COALESCE(l.total_ms, l.latency_ms) IS NOT NULL) SELECT (SELECT lat FROM samples ORDER BY lat ASC OFFSET ");
    qb.push_bind(p95_index);
    qb.push(" LIMIT 1) AS p95, (SELECT lat FROM samples ORDER BY lat ASC OFFSET ");
    qb.push_bind(p99_index);
    qb.push(" LIMIT 1) AS p99");
    let row = qb.build_query_as::<PercentileRow>().fetch_one(pool).await?;
    Ok(row)
}

#[derive(FromRow)]
struct DailyRow {
    day: String,
    total_calls: i64,
    success_count: i64,
    error_5xx_count: i64,
    unmatched_count: i64,
    avg_latency_ms: Option<f64>,
}

async fn fetch_daily(
    pool: &PgPool,
    filter: &LogFilter<'_>,
    window: TimeWindow,
    daily_start: DateTime<Utc>,
    preds: &AnomalyPredicates,
) -> Result<Vec<DailyBucket>, ServerError> {
    let mut qb = QueryBuilder::new(format!(
        "SELECT to_char(l.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD') AS day, \
         COUNT(*)::bigint AS total_calls, \
         COUNT(*) FILTER (WHERE {})::bigint AS success_count, \
         COUNT(*) FILTER (WHERE l.response_status BETWEEN 500 AND 599)::bigint AS error_5xx_count, \
         COUNT(*) FILTER (WHERE l.api_id IS NULL)::bigint AS unmatched_count, \
         AVG(COALESCE(l.total_ms, l.latency_ms))::float8 AS avg_latency_ms \
         FROM simmock_request_logs l WHERE 1=1",
        preds.success.as_str()
    ));
    push_log_filters(&mut qb, filter, window);
    qb.push(" AND l.created_at >= ");
    qb.push_bind(daily_start);
    qb.push(" GROUP BY 1 ORDER BY 1 ASC");
    let rows = qb.build_query_as::<DailyRow>().fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|row| DailyBucket {
            day: row.day,
            total_calls: row.total_calls,
            success_count: row.success_count,
            error_5xx_count: row.error_5xx_count,
            unmatched_count: row.unmatched_count,
            avg_latency_ms: row.avg_latency_ms,
        })
        .collect())
}

#[derive(FromRow)]
struct HourlyRow {
    hour: i32,
    count: i64,
}

async fn fetch_hourly(
    pool: &PgPool,
    filter: &LogFilter<'_>,
    window: TimeWindow,
) -> Result<Vec<HourlyBucket>, ServerError> {
    let mut qb = QueryBuilder::new(
        "SELECT EXTRACT(HOUR FROM l.created_at AT TIME ZONE 'UTC')::int AS hour, COUNT(*)::bigint AS count \
         FROM simmock_request_logs l WHERE 1=1",
    );
    push_log_filters(&mut qb, filter, window);
    qb.push(" GROUP BY 1 ORDER BY 1 ASC");
    let rows = qb.build_query_as::<HourlyRow>().fetch_all(pool).await?;
    let mut buckets: Vec<HourlyBucket> = (0..24)
        .map(|hour| HourlyBucket { hour, count: 0 })
        .collect();
    for row in rows {
        if let Ok(idx) = usize::try_from(row.hour) {
            if let Some(bucket) = buckets.get_mut(idx) {
                bucket.count = row.count;
            }
        }
    }
    Ok(buckets)
}

#[derive(FromRow)]
struct TopApiRow {
    api_id: Uuid,
    name: String,
    count: i64,
    protocol: String,
    method: Option<String>,
    path: Option<String>,
}

async fn fetch_top_apis(
    pool: &PgPool,
    filter: &LogFilter<'_>,
    window: TimeWindow,
    extra_pred: Option<&str>,
    limit: i64,
) -> Result<Vec<RankedItem>, ServerError> {
    let mut qb = QueryBuilder::new(
        "SELECT l.api_id AS api_id, \
         COALESCE(MAX(l.api_name)::text, MAX(l.request_path)::text, l.api_id::text) AS name, \
         COUNT(*)::bigint AS count, \
         MAX(l.protocol) AS protocol, \
         MAX(l.request_method) AS method, \
         MAX(l.request_path) AS path \
         FROM simmock_request_logs l WHERE 1=1",
    );
    push_log_filters(&mut qb, filter, window);
    qb.push(" AND l.api_id IS NOT NULL");
    if let Some(pred) = extra_pred {
        qb.push(" AND ");
        qb.push(pred);
    }
    qb.push(" GROUP BY l.api_id ORDER BY COUNT(*) DESC, l.api_id ASC LIMIT ");
    qb.push_bind(limit);
    let rows = qb.build_query_as::<TopApiRow>().fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut parts = vec![row.protocol.trim().to_string()];
            if let Some(method) = row.method.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                parts.push(method.to_string());
            }
            if let Some(path) = row.path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                parts.push(path.to_string());
            }
            RankedItem {
                id: row.api_id,
                name: row.name,
                count: row.count,
                detail: Some(parts.join(" ")),
            }
        })
        .collect())
}

#[derive(FromRow)]
struct TopProjectRow {
    id: Uuid,
    name: String,
    code: String,
    count: i64,
}

async fn fetch_top_projects(
    pool: &PgPool,
    filter: &LogFilter<'_>,
    window: TimeWindow,
    limit: i64,
) -> Result<Vec<RankedItem>, ServerError> {
    let mut qb = QueryBuilder::new(
        "SELECT l.project_id AS id, p.name AS name, p.code AS code, COUNT(*)::bigint AS count \
         FROM simmock_request_logs l JOIN simmock_projects p ON p.id = l.project_id WHERE 1=1",
    );
    push_log_filters(&mut qb, filter, window);
    qb.push(" AND l.project_id IS NOT NULL GROUP BY l.project_id, p.name, p.code ORDER BY COUNT(*) DESC, l.project_id ASC LIMIT ");
    qb.push_bind(limit);
    let rows = qb.build_query_as::<TopProjectRow>().fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|row| RankedItem {
            id: row.id,
            name: row.name,
            count: row.count,
            detail: Some(row.code),
        })
        .collect())
}

#[derive(FromRow)]
struct IpRow {
    ip: String,
    count: i64,
}

async fn fetch_top_ips(
    pool: &PgPool,
    filter: &LogFilter<'_>,
    window: TimeWindow,
) -> Result<Vec<IpCount>, ServerError> {
    let mut qb = QueryBuilder::new(
        "SELECT l.client_ip AS ip, COUNT(*)::bigint AS count FROM simmock_request_logs l WHERE 1=1",
    );
    push_log_filters(&mut qb, filter, window);
    qb.push(" AND l.client_ip IS NOT NULL AND btrim(l.client_ip) <> '' GROUP BY l.client_ip ORDER BY COUNT(*) DESC, l.client_ip ASC LIMIT 10");
    let rows = qb.build_query_as::<IpRow>().fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|row| IpCount {
            ip: row.ip,
            count: row.count,
        })
        .collect())
}

async fn fetch_distinct_ip_count(
    pool: &PgPool,
    filter: &LogFilter<'_>,
    window: TimeWindow,
) -> Result<i64, ServerError> {
    let mut qb = QueryBuilder::new(
        "SELECT COUNT(*)::bigint FROM (SELECT DISTINCT l.client_ip FROM simmock_request_logs l WHERE 1=1",
    );
    push_log_filters(&mut qb, filter, window);
    qb.push(" AND l.client_ip IS NOT NULL AND btrim(l.client_ip) <> '' LIMIT 1001) d");
    let count: i64 = qb.build_query_scalar().fetch_one(pool).await?;
    Ok(count)
}

#[derive(FromRow)]
struct AnomalyAggRow {
    unmatched_count: i64,
    unmatched_first: Option<DateTime<Utc>>,
    unmatched_last: Option<DateTime<Utc>>,
    stub_miss_count: i64,
    stub_miss_first: Option<DateTime<Utc>>,
    stub_miss_last: Option<DateTime<Utc>>,
    execution_failed_count: i64,
    execution_failed_first: Option<DateTime<Utc>>,
    execution_failed_last: Option<DateTime<Utc>>,
    upstream_timeout_count: i64,
    upstream_timeout_first: Option<DateTime<Utc>>,
    upstream_timeout_last: Option<DateTime<Utc>>,
    upstream_connect_failed_count: i64,
    upstream_connect_failed_first: Option<DateTime<Utc>>,
    upstream_connect_failed_last: Option<DateTime<Utc>>,
    example_configured_status_count: i64,
    example_configured_status_first: Option<DateTime<Utc>>,
    example_configured_status_last: Option<DateTime<Utc>>,
    unrecorded_rule_status_count: i64,
    unrecorded_rule_status_first: Option<DateTime<Utc>>,
    unrecorded_rule_status_last: Option<DateTime<Utc>>,
    slow_request_count: i64,
    slow_request_first: Option<DateTime<Utc>>,
    slow_request_last: Option<DateTime<Utc>>,
}

async fn fetch_anomaly_agg(
    pool: &PgPool,
    filter: &LogFilter<'_>,
    window: TimeWindow,
    preds: &AnomalyPredicates,
) -> Result<AnomalyAggRow, ServerError> {
    let mut qb = QueryBuilder::new(format!(
        "SELECT \
         COUNT(*) FILTER (WHERE {u})::bigint AS unmatched_count, MIN(l.created_at) FILTER (WHERE {u}) AS unmatched_first, MAX(l.created_at) FILTER (WHERE {u}) AS unmatched_last, \
         COUNT(*) FILTER (WHERE {sm})::bigint AS stub_miss_count, MIN(l.created_at) FILTER (WHERE {sm}) AS stub_miss_first, MAX(l.created_at) FILTER (WHERE {sm}) AS stub_miss_last, \
         COUNT(*) FILTER (WHERE {e})::bigint AS execution_failed_count, MIN(l.created_at) FILTER (WHERE {e}) AS execution_failed_first, MAX(l.created_at) FILTER (WHERE {e}) AS execution_failed_last, \
         COUNT(*) FILTER (WHERE {t})::bigint AS upstream_timeout_count, MIN(l.created_at) FILTER (WHERE {t}) AS upstream_timeout_first, MAX(l.created_at) FILTER (WHERE {t}) AS upstream_timeout_last, \
         COUNT(*) FILTER (WHERE {c})::bigint AS upstream_connect_failed_count, MIN(l.created_at) FILTER (WHERE {c}) AS upstream_connect_failed_first, MAX(l.created_at) FILTER (WHERE {c}) AS upstream_connect_failed_last, \
         COUNT(*) FILTER (WHERE {ex})::bigint AS example_configured_status_count, MIN(l.created_at) FILTER (WHERE {ex}) AS example_configured_status_first, MAX(l.created_at) FILTER (WHERE {ex}) AS example_configured_status_last, \
         COUNT(*) FILTER (WHERE {un})::bigint AS unrecorded_rule_status_count, MIN(l.created_at) FILTER (WHERE {un}) AS unrecorded_rule_status_first, MAX(l.created_at) FILTER (WHERE {un}) AS unrecorded_rule_status_last, \
         COUNT(*) FILTER (WHERE {s})::bigint AS slow_request_count, MIN(l.created_at) FILTER (WHERE {s}) AS slow_request_first, MAX(l.created_at) FILTER (WHERE {s}) AS slow_request_last \
         FROM simmock_request_logs l WHERE 1=1",
        u = preds.unmatched.as_str(),
        sm = preds.stub_miss.as_str(),
        e = preds.execution_failed.as_str(),
        t = preds.upstream_timeout.as_str(),
        c = preds.upstream_connect_failed.as_str(),
        ex = preds.example_configured_status.as_str(),
        un = preds.unrecorded_rule_status.as_str(),
        s = preds.slow_request.as_str()
    ));
    push_log_filters(&mut qb, filter, window);
    let row = qb.build_query_as::<AnomalyAggRow>().fetch_one(pool).await?;
    Ok(row)
}

#[derive(FromRow)]
struct AnomalyDetailRow {
    response_status: Option<i32>,
    matched_rule: Option<String>,
    diag_source: Option<String>,
    diag_detail: Option<String>,
    cnt: i64,
}

fn clip_rule(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().count() <= 120 {
        Some(trimmed.to_string())
    } else {
        Some(trimmed.chars().take(120).collect())
    }
}

async fn fetch_anomaly_detail(
    pool: &PgPool,
    filter: &LogFilter<'_>,
    window: TimeWindow,
    pred: &str,
) -> Result<(Vec<i32>, Vec<String>), ServerError> {
    let mut qb = QueryBuilder::new(
        "SELECT l.response_status AS response_status, l.matched_rule AS matched_rule, \
         l.match_diagnostics->>'source' AS diag_source, l.match_diagnostics->>'detail' AS diag_detail, \
         COUNT(*)::bigint AS cnt \
         FROM simmock_request_logs l WHERE 1=1",
    );
    push_log_filters(&mut qb, filter, window);
    qb.push(" AND ");
    qb.push(pred);
    qb.push(" GROUP BY 1, 2, 3, 4 ORDER BY COUNT(*) DESC LIMIT 200");
    let mut rows = qb.build_query_as::<AnomalyDetailRow>().fetch_all(pool).await?;
    rows.sort_by_key(|a| std::cmp::Reverse(a.cnt));
    let mut statuses = BTreeSet::new();
    let mut rules = BTreeSet::new();
    for row in rows {
        if let Some(status) = row.response_status {
            statuses.insert(status);
        }
        for raw in [row.matched_rule, row.diag_source, row.diag_detail]
            .into_iter()
            .flatten()
        {
            if rules.len() >= 40 {
                break;
            }
            if let Some(rule) = clip_rule(&raw) {
                rules.insert(rule);
            }
        }
    }
    Ok((statuses.into_iter().collect(), rules.into_iter().collect()))
}

async fn fetch_window_count(
    pool: &PgPool,
    filter: &LogFilter<'_>,
    window: TimeWindow,
) -> Result<i64, ServerError> {
    let mut qb =
        QueryBuilder::new("SELECT COUNT(*)::bigint FROM simmock_request_logs l WHERE 1=1");
    push_log_filters(&mut qb, filter, window);
    let count: i64 = qb.build_query_scalar().fetch_one(pool).await?;
    Ok(count)
}

async fn fetch_distinct_statuses(
    pool: &PgPool,
    filter: &LogFilter<'_>,
    window: TimeWindow,
) -> Result<Vec<i32>, ServerError> {
    let mut qb = QueryBuilder::new(
        "SELECT DISTINCT l.response_status FROM simmock_request_logs l WHERE 1=1",
    );
    push_log_filters(&mut qb, filter, window);
    qb.push(" AND l.response_status IS NOT NULL ORDER BY l.response_status ASC LIMIT 100");
    let rows: Vec<i32> = qb.build_query_scalar().fetch_all(pool).await?;
    Ok(rows)
}

fn failure_rule_condition(preds: &AnomalyPredicates) -> String {
    format!(
        "(l.api_id IS NULL OR (l.response_status IS NOT NULL AND l.response_status >= 400) OR ({}) OR ({}) OR ({}))",
        preds.execution_failed.as_str(),
        preds.upstream_timeout.as_str(),
        preds.upstream_connect_failed.as_str()
    )
}

async fn fetch_failure_rules(
    pool: &PgPool,
    filter: &LogFilter<'_>,
    window: TimeWindow,
    preds: &AnomalyPredicates,
) -> Result<Vec<String>, ServerError> {
    let mut qb = QueryBuilder::new(
        "SELECT DISTINCT v.rule FROM simmock_request_logs l \
         CROSS JOIN LATERAL (VALUES (l.matched_rule::text), (l.match_diagnostics->>'source'), (l.match_diagnostics->>'detail')) AS v(rule) \
         WHERE 1=1",
    );
    push_log_filters(&mut qb, filter, window);
    qb.push(" AND ");
    qb.push(failure_rule_condition(preds));
    qb.push(" AND v.rule IS NOT NULL AND btrim(v.rule) <> '' ORDER BY v.rule LIMIT 100");
    let rows: Vec<String> = qb.build_query_scalar().fetch_all(pool).await?;
    Ok(rows)
}

fn daily_start_timestamp(window_start: DateTime<Utc>, window_end: DateTime<Utc>) -> DateTime<Utc> {
    let max_start_date = (window_end - Duration::days(MAX_DAILY_DAYS - 1)).date_naive();
    let window_start_date = window_start.date_naive();
    let cutoff: NaiveDate = if window_start_date < max_start_date {
        max_start_date
    } else {
        window_start_date
    };
    cutoff
        .and_hms_opt(0, 0, 0)
        .map_or(window_start, |naive| naive.and_utc())
}

/// Aggregates partitioned request logs under the caller's RBAC visibility.
pub async fn analyze_call_logs(
    pool: &PgPool,
    principal: &AuthPrincipal,
    query_text: &str,
    context: Option<&Value>,
) -> Result<LogDiagnosticReport, ServerError> {
    let user = principal.require_user()?;
    let query = parse_log_query_spec(query_text, context);
    validate_scope_access(pool, principal, &query.project_scope).await?;
    let accessible_project_count =
        fetch_accessible_project_count(pool, user.user_id, user.is_super_admin).await?;

    let generated_at = Utc::now();
    let window_end = generated_at;
    let window_hours = query.window_hours.max(1);
    let window_start = generated_at - Duration::hours(window_hours);
    let current_window = TimeWindow {
        start: window_start,
        end: window_end,
        end_inclusive: true,
    };
    let previous_end = window_start;
    let previous_start = window_start - Duration::hours(window_hours);
    let previous_window = TimeWindow {
        start: previous_start,
        end: previous_end,
        end_inclusive: false,
    };

    let filter = LogFilter {
        user_id: user.user_id,
        is_super_admin: user.is_super_admin,
        project_id: query.project_scope.project_id,
        api_id: query.project_scope.api_id,
        protocol: query.protocol_filter.as_deref(),
        status_codes: &query.status_codes,
        status_class: query.status_class.as_deref(),
    };
    let preds = AnomalyPredicates::new("l.");

    let overview_row = fetch_overview_row(pool, &filter, current_window, &preds).await?;
    let (p95_latency_ms, p99_latency_ms) = if overview_row.latency_sample_count > 0 {
        let p95_idx = nearest_rank_index(overview_row.latency_sample_count, 95);
        let p99_idx = nearest_rank_index(overview_row.latency_sample_count, 99);
        let row = fetch_percentiles(pool, &filter, current_window, p95_idx, p99_idx).await?;
        (row.p95, row.p99)
    } else {
        (None, None)
    };
    let overview = LogOverview {
        total_calls: overview_row.total_calls,
        success_count: overview_row.success_count,
        success_rate_pct: pct(overview_row.success_count, overview_row.total_calls),
        error_5xx_count: overview_row.error_5xx_count,
        error_5xx_rate_pct: pct(overview_row.error_5xx_count, overview_row.total_calls),
        unmatched_count: overview_row.unmatched_count,
        avg_latency_ms: overview_row.avg_latency_ms,
        max_latency_ms: overview_row.max_latency_ms,
        p95_latency_ms,
        p99_latency_ms,
        latency_sample_count: overview_row.latency_sample_count,
    };

    let daily_start = daily_start_timestamp(window_start, window_end);
    let daily = fetch_daily(pool, &filter, current_window, daily_start, &preds).await?;
    let hourly = fetch_hourly(pool, &filter, current_window).await?;
    let top_apis = fetch_top_apis(pool, &filter, current_window, None, 3).await?;
    let top_projects = fetch_top_projects(pool, &filter, current_window, 3).await?;
    let top_ips = fetch_top_ips(pool, &filter, current_window).await?;
    let distinct_ip_raw = fetch_distinct_ip_count(pool, &filter, current_window).await?;
    let distinct_ip_at_cap = distinct_ip_raw > DISTINCT_IP_CAP;
    let distinct_ip_count = distinct_ip_raw.min(DISTINCT_IP_CAP);

    let agg = fetch_anomaly_agg(pool, &filter, current_window, &preds).await?;
    type CategoryRow<'a> = (&'a str, i64, Option<DateTime<Utc>>, Option<DateTime<Utc>>, &'a str);
    let category_rows: [CategoryRow<'_>; 8] = [
        (
            "unmatched",
            agg.unmatched_count,
            agg.unmatched_first,
            agg.unmatched_last,
            preds.unmatched.as_str(),
        ),
        (
            "stub_miss",
            agg.stub_miss_count,
            agg.stub_miss_first,
            agg.stub_miss_last,
            preds.stub_miss.as_str(),
        ),
        (
            "execution_failed",
            agg.execution_failed_count,
            agg.execution_failed_first,
            agg.execution_failed_last,
            preds.execution_failed.as_str(),
        ),
        (
            "upstream_timeout",
            agg.upstream_timeout_count,
            agg.upstream_timeout_first,
            agg.upstream_timeout_last,
            preds.upstream_timeout.as_str(),
        ),
        (
            "upstream_connect_failed",
            agg.upstream_connect_failed_count,
            agg.upstream_connect_failed_first,
            agg.upstream_connect_failed_last,
            preds.upstream_connect_failed.as_str(),
        ),
        (
            "example_configured_status",
            agg.example_configured_status_count,
            agg.example_configured_status_first,
            agg.example_configured_status_last,
            preds.example_configured_status.as_str(),
        ),
        (
            "unrecorded_rule_status",
            agg.unrecorded_rule_status_count,
            agg.unrecorded_rule_status_first,
            agg.unrecorded_rule_status_last,
            preds.unrecorded_rule_status.as_str(),
        ),
        (
            "slow_request",
            agg.slow_request_count,
            agg.slow_request_first,
            agg.slow_request_last,
            preds.slow_request.as_str(),
        ),
    ];
    let mut anomalies = Vec::new();
    for (category, count, first_at, last_at, pred) in category_rows {
        if count <= 0 {
            continue;
        }
        let (statuses, rules) =
            fetch_anomaly_detail(pool, &filter, current_window, pred).await?;
        let category_top_apis = if category == "unmatched" {
            Vec::new()
        } else {
            fetch_top_apis(pool, &filter, current_window, Some(pred), 3).await?
        };
        anomalies.push(AnomalyCategoryReport {
            category: category.to_string(),
            count,
            pct: pct(count, overview.total_calls),
            statuses,
            rules,
            first_at,
            last_at,
            top_apis: category_top_apis,
        });
    }

    let previous_total_calls = fetch_window_count(pool, &filter, previous_window).await?;
    let comparison = if overview.total_calls == 0 && previous_total_calls == 0 {
        None
    } else {
        let current_statuses: BTreeSet<i32> =
            fetch_distinct_statuses(pool, &filter, current_window)
                .await?
                .into_iter()
                .collect();
        let previous_statuses: BTreeSet<i32> =
            fetch_distinct_statuses(pool, &filter, previous_window)
                .await?
                .into_iter()
                .collect();
        let current_rules: BTreeSet<String> =
            fetch_failure_rules(pool, &filter, current_window, &preds)
                .await?
                .into_iter()
                .collect();
        let previous_rules: BTreeSet<String> =
            fetch_failure_rules(pool, &filter, previous_window, &preds)
                .await?
                .into_iter()
                .collect();
        let previous_agg = fetch_anomaly_agg(pool, &filter, previous_window, &preds).await?;
        let previous_categories: BTreeSet<&'static str> = [
            ("unmatched", previous_agg.unmatched_count),
            ("stub_miss", previous_agg.stub_miss_count),
            ("execution_failed", previous_agg.execution_failed_count),
            ("upstream_timeout", previous_agg.upstream_timeout_count),
            ("upstream_connect_failed", previous_agg.upstream_connect_failed_count),
            ("example_configured_status", previous_agg.example_configured_status_count),
            ("unrecorded_rule_status", previous_agg.unrecorded_rule_status_count),
            ("slow_request", previous_agg.slow_request_count),
        ]
        .into_iter()
        .filter_map(|(name, count)| (count > 0).then_some(name))
        .collect();
        let newly_emerged_anomaly_categories = anomalies
            .iter()
            .map(|item| item.category.clone())
            .filter(|name| !previous_categories.contains(name.as_str()))
            .collect();
        let has_baseline = previous_total_calls > 0;
        let call_count_multiplier = if has_baseline {
            Some(overview.total_calls as f64 / previous_total_calls as f64)
        } else {
            None
        };
        Some(WindowComparison {
            previous_window_start: previous_start,
            previous_window_end: previous_end,
            previous_total_calls,
            current_total_calls: overview.total_calls,
            call_count_delta: overview.total_calls - previous_total_calls,
            call_count_multiplier,
            has_baseline,
            newly_emerged_status_codes: current_statuses
                .difference(&previous_statuses)
                .copied()
                .collect(),
            newly_emerged_failure_rules: current_rules
                .difference(&previous_rules)
                .cloned()
                .collect(),
            newly_emerged_anomaly_categories,
        })
    };

    let mode = if query.project_scope.api_id.is_some() {
        "api"
    } else if query.project_scope.project_id.is_some() {
        "project"
    } else {
        "all_accessible"
    };
    let mode = mode.to_string();
    let scope_project_id = query.project_scope.project_id;
    let scope_api_id = query.project_scope.api_id;

    Ok(LogDiagnosticReport {
        generated_at,
        query,
        scope: LogScopeSummary {
            mode,
            project_id: scope_project_id,
            api_id: scope_api_id,
            accessible_project_count,
        },
        window_start,
        window_end,
        overview,
        daily,
        hourly,
        multi_day_hourly_cumulative: window_hours > 24,
        top_apis,
        top_projects,
        top_ips,
        distinct_ip_count,
        distinct_ip_at_cap,
        anomalies,
        comparison,
    })
}

fn format_ts(ts: Option<DateTime<Utc>>, is_en: bool) -> String {
    match ts {
        Some(value) => value.format("%Y-%m-%d %H:%M:%S UTC").to_string(),
        None => {
            if is_en {
                "N/A".to_string()
            } else {
                "无".to_string()
            }
        }
    }
}

fn format_latency_opt(value: Option<f64>, is_en: bool) -> String {
    match value {
        Some(ms) => format!("{ms:.1} ms"),
        None => {
            if is_en {
                "unable to calculate (no latency samples in window)".to_string()
            } else {
                "无法计算（窗口内无延迟样本）".to_string()
            }
        }
    }
}

fn format_latency_ms(value: Option<i32>, is_en: bool) -> String {
    match value {
        Some(ms) => format!("{ms} ms"),
        None => {
            if is_en {
                "unable to calculate (no latency samples in window)".to_string()
            } else {
                "无法计算（窗口内无延迟样本）".to_string()
            }
        }
    }
}

fn category_label(category: &str, is_en: bool) -> (&'static str, &'static str) {
    match (category, is_en) {
        ("unmatched", false) => ("未匹配到接口", "请求未匹配到任何接口（api_id 为空）。"),
        ("unmatched", true) => (
            "Unmatched request",
            "The request did not match any API (api_id is null).",
        ),
        ("stub_miss", false) => (
            "接口已命中但未匹配示例（HTTP 406）",
            "路由已命中目标接口（api_id 非空），但无示例桩满足全部/任一匹配条件或接口尚无启用模板。",
        ),
        ("stub_miss", true) => (
            "API matched, no stub matched (HTTP 406)",
            "The route matched an API (api_id present), but no stub example satisfied the match conditions or no templates exist.",
        ),
        ("execution_failed", false) => (
            "执行失败",
            "模板渲染、前置步骤或后置步骤执行失败（match_diagnostics / matched_rule 证据）。",
        ),
        ("execution_failed", true) => (
            "Execution failed",
            "Template render, pre-step or post-step execution failed (match_diagnostics / matched_rule evidence).",
        ),
        ("upstream_timeout", false) => (
            "上游请求超时（HTTP 504）",
            "HTTP 504 或 X-Mock-Fallback: timeout，属于上游请求超时，不等同于 502 连接失败。",
        ),
        ("upstream_timeout", true) => (
            "Upstream request timeout (HTTP 504)",
            "HTTP 504 or X-Mock-Fallback: timeout; upstream timeout, distinct from a 502 connection failure.",
        ),
        ("upstream_connect_failed", false) => (
            "上游连接失败（HTTP 502）",
            "HTTP 502 或上游连接失败，不等同于 504 超时。",
        ),
        ("upstream_connect_failed", true) => (
            "Upstream connection failed (HTTP 502)",
            "HTTP 502 or upstream connection failure; distinct from a 504 timeout.",
        ),
        ("example_configured_status", false) => (
            "示例配置的状态码",
            "存在示例证据（example_id），可能是示例有意配置的状态码，不视为平台故障，也不臆测业务原因。",
        ),
        ("example_configured_status", true) => (
            "Status configured by an example",
            "Example evidence exists (example_id); this may be an intentional example status, not a platform failure, and no business reason is guessed.",
        ),
        ("unrecorded_rule_status", false) => (
            "未记录失败规则的状态码",
            "有错误状态码但既无失败规则也无示例证据，标记为待排查，不猜测业务原因。",
        ),
        ("unrecorded_rule_status", true) => (
            "Status without a recorded failure rule",
            "Error status without a failure rule or example evidence; left for investigation, with no guessed business cause.",
        ),
        ("slow_request", false) => (
            "慢请求（≥1000ms）",
            "COALESCE(total_ms, latency_ms) ≥ 1000ms。",
        ),
        ("slow_request", true) => (
            "Slow request (>= 1000ms)",
            "COALESCE(total_ms, latency_ms) >= 1000ms.",
        ),
        (_, false) => ("其他异常", "未知异常类型。"),
        (_, true) => ("Other anomaly", "Unknown anomaly category."),
    }
}

#[derive(Clone, Copy)]
struct RenderLimits {
    daily_rows: usize,
    hourly_rows: usize,
    top_apis: usize,
    top_projects: usize,
    top_ips: usize,
    rules: usize,
    anomaly_top_apis: usize,
    include_rankings: bool,
}

impl RenderLimits {
    fn generous() -> Self {
        Self {
            daily_rows: MAX_DAILY_DAYS as usize,
            hourly_rows: 24,
            top_apis: 3,
            top_projects: 3,
            top_ips: 10,
            rules: 8,
            anomaly_top_apis: 3,
            include_rankings: true,
        }
    }

    fn tight() -> Self {
        Self {
            daily_rows: 5,
            hourly_rows: 6,
            top_apis: 2,
            top_projects: 2,
            top_ips: 3,
            rules: 4,
            anomaly_top_apis: 2,
            include_rankings: true,
        }
    }

    fn minimal() -> Self {
        Self {
            daily_rows: 0,
            hourly_rows: 0,
            top_apis: 0,
            top_projects: 0,
            top_ips: 0,
            rules: 2,
            anomaly_top_apis: 1,
            include_rankings: false,
        }
    }
}

fn render_with_limits(
    report: &LogDiagnosticReport,
    is_en: bool,
    limits: &RenderLimits,
) -> String {
    let mut out = String::new();
    let zh = !is_en;
    out.push_str(if is_en {
        "# Call Log Diagnostic Report\n\n"
    } else {
        "# 调用日志诊断报告\n\n"
    });
    let start = report.window_start.format("%Y-%m-%d %H:%M:%S UTC");
    let end = report.window_end.format("%Y-%m-%d %H:%M:%S UTC");
    if zh {
        out.push_str(&format!(
            "- 统计窗口：最近 {} 小时（{start} 至 {end}）\n",
            report.query.window_hours
        ));
        let scope = match report.scope.mode.as_str() {
            "api" => format!(
                "当前接口 {}（项目：{}）",
                report
                    .scope
                    .api_id
                    .map_or_else(|| "未知".to_string(), |id| id.to_string()),
                report
                    .scope
                    .project_id
                    .map_or_else(|| "未指定".to_string(), |id| id.to_string())
            ),
            "project" => format!(
                "当前项目 {}",
                report
                    .scope
                    .project_id
                    .map_or_else(|| "未知".to_string(), |id| id.to_string())
            ),
            _ => format!("所有可访问项目（共 {} 个）", report.scope.accessible_project_count),
        };
        out.push_str(&format!("- 统计范围：{scope}\n"));
        let mut filters = Vec::new();
        if let Some(protocol) = report.query.protocol_filter.as_deref() {
            filters.push(format!("协议 = {protocol}"));
        }
        if !report.query.status_codes.is_empty() {
            filters.push(format!(
                "状态码 = {}",
                report
                    .query
                    .status_codes
                    .iter()
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(" / ")
            ));
        }
        if let Some(class) = report.query.status_class.as_deref() {
            filters.push(format!("状态类 = {class}"));
        }
        out.push_str(&format!(
            "- 过滤条件：{}\n",
            if filters.is_empty() {
                "无".to_string()
            } else {
                filters.join("；")
            }
        ));
        if report.query.daily_truncated {
            out.push_str("- 按天明细：用户请求窗口超过 14 天，仅保留最近 14 个 UTC 自然日；总览与异常指标仍覆盖完整窗口。\n");
        } else {
            out.push_str("- 按天明细：UTC 自然日，最多 14 天。\n");
        }
        out.push_str("- 数据时区：UTC\n\n## 核心指标\n");
        out.push_str(&format!("- 总调用量：{}\n", report.overview.total_calls));
        out.push_str(&format!(
            "- 成功率：{:.2}%（{} / {}）\n",
            report.overview.success_rate_pct,
            report.overview.success_count,
            report.overview.total_calls
        ));
        out.push_str(&format!(
            "- 5xx 错误率：{:.2}%（{} / {}）\n",
            report.overview.error_5xx_rate_pct,
            report.overview.error_5xx_count,
            report.overview.total_calls
        ));
        out.push_str(&format!(
            "- 未匹配到接口：{}\n",
            report.overview.unmatched_count
        ));
        out.push_str(&format!(
            "- 平均延迟：{}\n",
            format_latency_opt(report.overview.avg_latency_ms, false)
        ));
        out.push_str(&format!(
            "- 最大延迟：{}\n",
            format_latency_ms(report.overview.max_latency_ms, false)
        ));
        out.push_str(&format!(
            "- P95 延迟：{}\n",
            format_latency_ms(report.overview.p95_latency_ms, false)
        ));
        out.push_str(&format!(
            "- P99 延迟：{}\n",
            format_latency_ms(report.overview.p99_latency_ms, false)
        ));
        out.push_str(&format!(
            "- 有效延迟样本数：{}\n\n",
            report.overview.latency_sample_count
        ));
    } else {
        out.push_str(&format!(
            "- Window: last {} hours ({start} to {end})\n",
            report.query.window_hours
        ));
        let scope = match report.scope.mode.as_str() {
            "api" => format!(
                "Current API {} (project: {})",
                report
                    .scope
                    .api_id
                    .map_or_else(|| "unknown".to_string(), |id| id.to_string()),
                report
                    .scope
                    .project_id
                    .map_or_else(|| "not specified".to_string(), |id| id.to_string())
            ),
            "project" => format!(
                "Current project {}",
                report
                    .scope
                    .project_id
                    .map_or_else(|| "unknown".to_string(), |id| id.to_string())
            ),
            _ => format!(
                "All accessible projects ({} total)",
                report.scope.accessible_project_count
            ),
        };
        out.push_str(&format!("- Scope: {scope}\n"));
        let mut filters = Vec::new();
        if let Some(protocol) = report.query.protocol_filter.as_deref() {
            filters.push(format!("protocol = {protocol}"));
        }
        if !report.query.status_codes.is_empty() {
            filters.push(format!(
                "status = {}",
                report
                    .query
                    .status_codes
                    .iter()
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(" / ")
            ));
        }
        if let Some(class) = report.query.status_class.as_deref() {
            filters.push(format!("status class = {class}"));
        }
        out.push_str(&format!(
            "- Filters: {}\n",
            if filters.is_empty() {
                "none".to_string()
            } else {
                filters.join("; ")
            }
        ));
        if report.query.daily_truncated {
            out.push_str("- Daily breakdown: the requested window exceeds 14 days, so only the latest 14 UTC calendar days are listed; overall and anomaly metrics still cover the full window.\n");
        } else {
            out.push_str("- Daily breakdown: UTC calendar days, at most 14 days.\n");
        }
        out.push_str("- Time zone: UTC\n\n## Key metrics\n");
        out.push_str(&format!("- Total calls: {}\n", report.overview.total_calls));
        out.push_str(&format!(
            "- Success rate: {:.2}% ({} / {})\n",
            report.overview.success_rate_pct,
            report.overview.success_count,
            report.overview.total_calls
        ));
        out.push_str(&format!(
            "- 5xx error rate: {:.2}% ({} / {})\n",
            report.overview.error_5xx_rate_pct,
            report.overview.error_5xx_count,
            report.overview.total_calls
        ));
        out.push_str(&format!(
            "- Unmatched requests: {}\n",
            report.overview.unmatched_count
        ));
        out.push_str(&format!(
            "- Average latency: {}\n",
            format_latency_opt(report.overview.avg_latency_ms, true)
        ));
        out.push_str(&format!(
            "- Max latency: {}\n",
            format_latency_ms(report.overview.max_latency_ms, true)
        ));
        out.push_str(&format!(
            "- P95 latency: {}\n",
            format_latency_ms(report.overview.p95_latency_ms, true)
        ));
        out.push_str(&format!(
            "- P99 latency: {}\n",
            format_latency_ms(report.overview.p99_latency_ms, true)
        ));
        out.push_str(&format!(
            "- Valid latency samples: {}\n\n",
            report.overview.latency_sample_count
        ));
    }

    if limits.include_rankings {
        if zh {
            out.push_str("## 按天统计（UTC 自然日）\n");
            if report.daily.is_empty() {
                out.push_str("窗口内无按天记录。\n\n");
            } else {
                out.push_str("| 日期 | 调用量 | 成功 | 5xx | 未匹配 | 平均延迟 |\n|---|---:|---:|---:|---:|---:|\n");
                let start_idx = report.daily.len().saturating_sub(limits.daily_rows);
                for bucket in report.daily.iter().skip(start_idx) {
                    out.push_str(&format!(
                        "| {} | {} | {} | {} | {} | {} |\n",
                        bucket.day,
                        bucket.total_calls,
                        bucket.success_count,
                        bucket.error_5xx_count,
                        bucket.unmatched_count,
                        format_latency_opt(bucket.avg_latency_ms, false)
                    ));
                }
                if start_idx > 0 {
                    out.push_str(&format!(
                        "（仅显示最近 {} 天，其余 {} 天已裁剪）\n",
                        limits.daily_rows, start_idx
                    ));
                }
                out.push('\n');
            }
            out.push_str("## 小时分布（UTC 0-23）\n");
            if report.multi_day_hourly_cumulative {
                out.push_str("查询窗口超过 24 小时，各小时桶为窗口内累计，不能当作某一天的分布。\n");
            }
            let mut nonzero: Vec<&HourlyBucket> =
                report.hourly.iter().filter(|b| b.count > 0).collect();
            nonzero.sort_by(|a, b| b.count.cmp(&a.count).then(a.hour.cmp(&b.hour)));
            nonzero.truncate(limits.hourly_rows);
            nonzero.sort_by_key(|b| b.hour);
            if nonzero.is_empty() {
                out.push_str("窗口内无调用记录。\n\n");
            } else {
                let line = nonzero
                    .iter()
                    .map(|b| format!("{}时={}", b.hour, b.count))
                    .collect::<Vec<_>>()
                    .join("，");
                out.push_str(&format!("有调用的小时：{line}\n\n"));
            }
            out.push_str("## 调用量 Top 3 接口\n");
            if report.top_apis.is_empty() {
                out.push_str("无。\n\n");
            } else {
                for (idx, item) in report.top_apis.iter().take(limits.top_apis).enumerate() {
                    let detail = item
                        .detail
                        .as_deref()
                        .filter(|d| !d.is_empty())
                        .map_or_else(String::new, |d| format!("（{d}）"));
                    out.push_str(&format!(
                        "{}. {} — {} 次{}\n",
                        idx + 1,
                        item.name,
                        item.count,
                        detail
                    ));
                }
                out.push('\n');
            }
            out.push_str("## 调用量 Top 3 项目\n");
            if report.top_projects.is_empty() {
                out.push_str("无。\n\n");
            } else {
                for (idx, item) in report.top_projects.iter().take(limits.top_projects).enumerate() {
                    let detail = item
                        .detail
                        .as_deref()
                        .filter(|d| !d.is_empty())
                        .map_or_else(String::new, |d| format!("（{d}）"));
                    out.push_str(&format!(
                        "{}. {} — {} 次{}\n",
                        idx + 1,
                        item.name,
                        item.count,
                        detail
                    ));
                }
                out.push('\n');
            }
            out.push_str("## 客户端 IP Top 10\n");
            if report.distinct_ip_at_cap {
                out.push_str(&format!(
                    "- 不同客户端 IP：{}（已达到去重统计上限 {}，实际至少 {} 个）\n",
                    report.distinct_ip_count, DISTINCT_IP_CAP, DISTINCT_IP_CAP
                ));
            } else {
                out.push_str(&format!(
                    "- 不同客户端 IP：{} 个（去重统计上限 {}）\n",
                    report.distinct_ip_count, DISTINCT_IP_CAP
                ));
            }
            out.push_str("- 说明：client_ip 优先取 X-Forwarded-For 首段，可能被请求方伪造，仅作排查线索，不代表可信身份。\n");
            if report.top_ips.is_empty() {
                out.push_str("无。\n\n");
            } else {
                for (idx, item) in report.top_ips.iter().take(limits.top_ips).enumerate() {
                    out.push_str(&format!("{}. {} — {} 次\n", idx + 1, item.ip, item.count));
                }
                out.push('\n');
            }
        } else {
            out.push_str("## Daily breakdown (UTC calendar days)\n");
            if report.daily.is_empty() {
                out.push_str("No daily records in the window.\n\n");
            } else {
                out.push_str("| Day | Calls | Success | 5xx | Unmatched | Avg latency |\n|---|---:|---:|---:|---:|---:|\n");
                let start_idx = report.daily.len().saturating_sub(limits.daily_rows);
                for bucket in report.daily.iter().skip(start_idx) {
                    out.push_str(&format!(
                        "| {} | {} | {} | {} | {} | {} |\n",
                        bucket.day,
                        bucket.total_calls,
                        bucket.success_count,
                        bucket.error_5xx_count,
                        bucket.unmatched_count,
                        format_latency_opt(bucket.avg_latency_ms, true)
                    ));
                }
                if start_idx > 0 {
                    out.push_str(&format!(
                        "(Only the latest {} days are shown; {} earlier days trimmed.)\n",
                        limits.daily_rows, start_idx
                    ));
                }
                out.push('\n');
            }
            out.push_str("## Hourly distribution (UTC 0-23)\n");
            if report.multi_day_hourly_cumulative {
                out.push_str("The window exceeds 24 hours, so hourly buckets accumulate across the window and are not a single-day distribution.\n");
            }
            let mut nonzero: Vec<&HourlyBucket> =
                report.hourly.iter().filter(|b| b.count > 0).collect();
            nonzero.sort_by(|a, b| b.count.cmp(&a.count).then(a.hour.cmp(&b.hour)));
            nonzero.truncate(limits.hourly_rows);
            nonzero.sort_by_key(|b| b.hour);
            if nonzero.is_empty() {
                out.push_str("No calls in the window.\n\n");
            } else {
                let line = nonzero
                    .iter()
                    .map(|b| format!("hour {}={}", b.hour, b.count))
                    .collect::<Vec<_>>()
                    .join(", ");
                out.push_str(&format!("Hours with calls: {line}\n\n"));
            }
            out.push_str("## Top 3 APIs by calls\n");
            if report.top_apis.is_empty() {
                out.push_str("None.\n\n");
            } else {
                for (idx, item) in report.top_apis.iter().take(limits.top_apis).enumerate() {
                    let detail = item
                        .detail
                        .as_deref()
                        .filter(|d| !d.is_empty())
                        .map_or_else(String::new, |d| format!(" ({d})"));
                    out.push_str(&format!(
                        "{}. {} — {} calls{}\n",
                        idx + 1,
                        item.name,
                        item.count,
                        detail
                    ));
                }
                out.push('\n');
            }
            out.push_str("## Top 3 projects by calls\n");
            if report.top_projects.is_empty() {
                out.push_str("None.\n\n");
            } else {
                for (idx, item) in report.top_projects.iter().take(limits.top_projects).enumerate() {
                    let detail = item
                        .detail
                        .as_deref()
                        .filter(|d| !d.is_empty())
                        .map_or_else(String::new, |d| format!(" ({d})"));
                    out.push_str(&format!(
                        "{}. {} — {} calls{}\n",
                        idx + 1,
                        item.name,
                        item.count,
                        detail
                    ));
                }
                out.push('\n');
            }
            out.push_str("## Top 10 client IPs\n");
            if report.distinct_ip_at_cap {
                out.push_str(&format!(
                    "- Distinct client IPs: {} (at the deduplication cap of {}, meaning at least {})\n",
                    report.distinct_ip_count, DISTINCT_IP_CAP, DISTINCT_IP_CAP
                ));
            } else {
                out.push_str(&format!(
                    "- Distinct client IPs: {} (deduplication cap {})\n",
                    report.distinct_ip_count, DISTINCT_IP_CAP
                ));
            }
            out.push_str("- Note: client_ip is taken from the first X-Forwarded-For hop and can be spoofed; treat it as a troubleshooting hint, not a trusted identity.\n");
            if report.top_ips.is_empty() {
                out.push_str("None.\n\n");
            } else {
                for (idx, item) in report.top_ips.iter().take(limits.top_ips).enumerate() {
                    out.push_str(&format!("{}. {} — {} calls\n", idx + 1, item.ip, item.count));
                }
                out.push('\n');
            }
        }
    }

    if zh {
        out.push_str("## 异常证据归类\n");
    } else {
        out.push_str("## Evidence-based anomaly classification\n");
    }
    if report.anomalies.is_empty() {
        out.push_str(if zh { "未发现异常。\n\n" } else { "No anomalies found.\n\n" });
    } else {
        for item in &report.anomalies {
            let (label, note) = category_label(&item.category, is_en);
            let statuses = if item.statuses.is_empty() {
                if zh { "无".to_string() } else { "none".to_string() }
            } else {
                item.statuses
                    .iter()
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let rules = if item.rules.is_empty() {
                if zh { "无".to_string() } else { "none".to_string() }
            } else {
                let shown = item
                    .rules
                    .iter()
                    .take(limits.rules)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ");
                if item.rules.len() > limits.rules {
                    format!("{shown}…")
                } else {
                    shown
                }
            };
            if zh {
                out.push_str(&format!(
                    "- **{}**（{}）：{} 次（{:.2}%）；状态码：[{}]；规则：[{}]；首次：{}；最近：{}\n",
                    label,
                    item.category,
                    item.count,
                    item.pct,
                    statuses,
                    rules,
                    format_ts(item.first_at, false),
                    format_ts(item.last_at, false)
                ));
                out.push_str(&format!("  - 说明：{note}\n"));
                if !item.top_apis.is_empty() {
                    let apis = item
                        .top_apis
                        .iter()
                        .take(limits.anomaly_top_apis)
                        .map(|api| format!("{}（{} 次）", api.name, api.count))
                        .collect::<Vec<_>>()
                        .join("、");
                    out.push_str(&format!("  - 集中接口 Top 3：{apis}\n"));
                }
            } else {
                out.push_str(&format!(
                    "- **{}** ({}): {} calls ({:.2}%); statuses: [{}]; rules: [{}]; first: {}; last: {}\n",
                    label,
                    item.category,
                    item.count,
                    item.pct,
                    statuses,
                    rules,
                    format_ts(item.first_at, true),
                    format_ts(item.last_at, true)
                ));
                out.push_str(&format!("  - Note: {note}\n"));
                if !item.top_apis.is_empty() {
                    let apis = item
                        .top_apis
                        .iter()
                        .take(limits.anomaly_top_apis)
                        .map(|api| format!("{} ({} calls)", api.name, api.count))
                        .collect::<Vec<_>>()
                        .join(", ");
                    out.push_str(&format!("  - Top 3 APIs: {apis}\n"));
                }
            }
        }
        out.push('\n');
    }

    if let Some(comparison) = &report.comparison {
        if zh {
            out.push_str("## 相邻窗口对比\n");
            out.push_str(&format!(
                "- 上一等长窗口：{} 至 {}\n",
                comparison
                    .previous_window_start
                    .format("%Y-%m-%d %H:%M:%S UTC"),
                comparison
                    .previous_window_end
                    .format("%Y-%m-%d %H:%M:%S UTC")
            ));
            out.push_str(&format!(
                "- 上一窗口调用量：{}；本窗口调用量：{}；变化：{:+}\n",
                comparison.previous_total_calls,
                comparison.current_total_calls,
                comparison.call_count_delta
            ));
            match comparison.call_count_multiplier {
                Some(multiplier) => out.push_str(&format!("- 调用量倍数：{multiplier:.2}x\n")),
                None => out.push_str("- 调用量倍数：上一窗口无调用记录（无基线），不计算倍数。\n"),
            }
            let statuses = if comparison.newly_emerged_status_codes.is_empty() {
                "无".to_string()
            } else {
                comparison
                    .newly_emerged_status_codes
                    .iter()
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let rules = if comparison.newly_emerged_failure_rules.is_empty() {
                "无".to_string()
            } else {
                comparison
                    .newly_emerged_failure_rules
                    .iter()
                    .take(limits.rules)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let categories = if comparison.newly_emerged_anomaly_categories.is_empty() {
                "无".to_string()
            } else {
                comparison
                    .newly_emerged_anomaly_categories
                    .join(", ")
            };
            out.push_str(&format!("- 本窗口新出现的状态码：{statuses}\n"));
            out.push_str(&format!("- 本窗口新出现的失败规则：{rules}\n"));
            out.push_str(&format!("- 本窗口新出现的异常类型：{categories}\n\n"));
        } else {
            out.push_str("## Adjacent window comparison\n");
            out.push_str(&format!(
                "- Previous equal-length window: {} to {}\n",
                comparison
                    .previous_window_start
                    .format("%Y-%m-%d %H:%M:%S UTC"),
                comparison
                    .previous_window_end
                    .format("%Y-%m-%d %H:%M:%S UTC")
            ));
            out.push_str(&format!(
                "- Previous calls: {}; current calls: {}; delta: {:+}\n",
                comparison.previous_total_calls,
                comparison.current_total_calls,
                comparison.call_count_delta
            ));
            match comparison.call_count_multiplier {
                Some(multiplier) => out.push_str(&format!("- Call-count ratio: {multiplier:.2}x\n")),
                None => out.push_str("- Call-count ratio: previous window had no calls (no baseline), ratio not computed.\n"),
            }
            let statuses = if comparison.newly_emerged_status_codes.is_empty() {
                "none".to_string()
            } else {
                comparison
                    .newly_emerged_status_codes
                    .iter()
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let rules = if comparison.newly_emerged_failure_rules.is_empty() {
                "none".to_string()
            } else {
                comparison
                    .newly_emerged_failure_rules
                    .iter()
                    .take(limits.rules)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let categories = if comparison.newly_emerged_anomaly_categories.is_empty() {
                "none".to_string()
            } else {
                comparison
                    .newly_emerged_anomaly_categories
                    .join(", ")
            };
            out.push_str(&format!("- Newly emerged status codes: {statuses}\n"));
            out.push_str(&format!("- Newly emerged failure rules: {rules}\n"));
            out.push_str(&format!("- Newly emerged anomaly categories: {categories}\n\n"));
        }
    }

    out.push_str("---\n");
    if zh {
        out.push_str(&format!(
            "生成时间：{}\n",
            report.generated_at.format("%Y-%m-%d %H:%M:%S UTC")
        ));
    } else {
        out.push_str(&format!(
            "Generated at: {}\n",
            report.generated_at.format("%Y-%m-%d %H:%M:%S UTC")
        ));
    }
    out
}

/// Renders a diagnostic report as crisp structured Markdown, trimming rankings/details before
/// dropping anomaly summaries when the output would be too long.
#[must_use]
pub fn render_log_report_markdown(report: &LogDiagnosticReport, is_en: bool) -> String {
    let generous = render_with_limits(report, is_en, &RenderLimits::generous());
    if generous.chars().count() <= MAX_REPORT_CHARS {
        return generous;
    }
    let tight = render_with_limits(report, is_en, &RenderLimits::tight());
    if tight.chars().count() <= MAX_REPORT_CHARS {
        return tight;
    }
    render_with_limits(report, is_en, &RenderLimits::minimal())
}

// ============================================================================
// Single Request Log Diagnosis (RBAC-checked, secret-free, offline replay)
// ============================================================================

/// Returns `true` when a header name may carry credentials or secrets.
#[must_use]
pub fn is_sensitive_header_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "set-cookie"
            | "x-api-key"
            | "x-auth-token"
            | "x-mock-token"
            | "x-csrf-token"
            | "x-xsrf-token"
    ) || lower.contains("token")
        || lower.contains("secret")
        || lower.contains("password")
        || lower.contains("api-key")
        || lower.contains("apikey")
}

fn log_id_uuid_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:日志\s*(?:id|编号|#)|log\s*(?:id|#|no\.?))\s*[:：]?\s*([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})",
        )
        .expect("log id regex must compile")
    })
}

/// Extracts a target request log UUID from `context.log_id` first, then `context.items` (`kind = "log"`),
/// and finally from explicit log-ID hints in `query`.
#[must_use]
pub fn extract_log_id_from_query(query: &str, context: Option<&Value>) -> Option<Uuid> {
    if let Some(raw) = context
        .and_then(|c| c.get("log_id"))
        .and_then(Value::as_str)
    {
        if let Ok(id) = Uuid::parse_str(raw.trim()) {
            return Some(id);
        }
    }
    if let Some(items) = context
        .and_then(|c| c.get("items"))
        .and_then(Value::as_array)
    {
        for item in items.iter().rev() {
            let is_log = item
                .get("kind")
                .and_then(Value::as_str)
                .is_some_and(|k| k.eq_ignore_ascii_case("log"));
            if !is_log {
                continue;
            }
            if let Some(raw) = item.get("id").and_then(Value::as_str) {
                if let Ok(id) = Uuid::parse_str(raw.trim()) {
                    return Some(id);
                }
            }
        }
    }
    if let Some(caps) = log_id_uuid_regex().captures(query) {
        if let Some(m) = caps.get(1) {
            if let Ok(id) = Uuid::parse_str(m.as_str()) {
                return Some(id);
            }
        }
    }
    None
}

/// Zero-value-leak summary of one match rule configured on an example stub.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleKeySummary {
    pub group: String,
    pub key: String,
    pub operator: String,
    pub case_insensitive: bool,
    pub enabled: bool,
}

/// Summary of one example stub attached to the target/candidate API.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExampleRuleSummary {
    pub id: Uuid,
    pub name: String,
    pub is_default: bool,
    pub match_mode: String,
    pub rules: Vec<RuleKeySummary>,
}

/// Summary of one failed pre-step / post-step entry recorded in `steps_detail`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FailedStepSummary {
    pub step_id: Option<String>,
    pub name: Option<String>,
    pub kind: Option<String>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
}

/// Structured summary of a SimMock gateway error JSON response (`error.code` / bilingual message).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayErrorSummary {
    pub code: String,
    pub message_zh: Option<String>,
    pub message_en: Option<String>,
}

/// Expression-only inspection summary for the matched example template (zero literal values).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchedExampleInspection {
    pub id: Uuid,
    pub name: String,
    pub configured_status_code: i32,
    pub response_format: String,
    pub pre_steps_count: usize,
    pub body_expressions: Vec<String>,
    pub header_expressions: Vec<String>,
    pub uses_request_body_refs: Vec<String>,
    pub uses_request_form_refs: Vec<String>,
}

/// Deterministic root-cause finding derived directly from backend facts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RootCauseFinding {
    pub code: String,
    pub summary_zh: String,
    pub summary_en: String,
    pub fix_zh: String,
    pub fix_en: String,
}

/// Full secret-free diagnostic snapshot for a single `simmock_request_logs` row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SingleLogDiagnosis {
    pub log_id: Uuid,
    pub project_id: Uuid,
    pub project_code: String,
    pub api_id: Option<Uuid>,
    pub api_name: Option<String>,
    pub api_method: Option<String>,
    pub api_path: Option<String>,
    pub api_match_type: Option<String>,
    pub example_id: Option<Uuid>,
    pub example_name: Option<String>,
    pub protocol: String,
    pub request_method: Option<String>,
    pub request_path: Option<String>,
    pub response_status: Option<i32>,
    pub matched_rule: Option<String>,
    pub content_type: Option<String>,
    pub header_names: Vec<String>,
    pub redacted_headers: Vec<String>,
    pub query_keys: Vec<String>,
    pub detected_body_format: String,
    pub body_parse_note: Option<String>,
    pub body_field_keys: Vec<String>,
    pub stored_match_diagnostics: Option<Value>,
    pub gateway_error: Option<GatewayErrorSummary>,
    pub failed_steps: Vec<FailedStepSummary>,
    pub matched_example_inspection: Option<MatchedExampleInspection>,
    pub root_causes: Vec<RootCauseFinding>,
    pub route_resolved_by_path_fallback: bool,
    pub candidate_methods: Vec<String>,
    pub example_summaries: Vec<ExampleRuleSummary>,
    pub examples_truncated: bool,
    pub replay_result: Option<simmock_matcher::DetailedStubMatchResult>,
    pub created_at: DateTime<Utc>,
}

#[derive(FromRow)]
struct SingleLogRow {
    id: Uuid,
    project_id: Option<Uuid>,
    api_id: Option<Uuid>,
    example_id: Option<Uuid>,
    protocol: String,
    api_name: Option<String>,
    example_name: Option<String>,
    request_method: Option<String>,
    request_path: Option<String>,
    request_headers: Option<Value>,
    request_query: Option<Value>,
    request_body: Option<String>,
    response_status: Option<i32>,
    response_headers: Option<Value>,
    response_body: Option<String>,
    steps_detail: Option<Value>,
    match_diagnostics: Option<Value>,
    matched_rule: Option<String>,
    created_at: DateTime<Utc>,
}

fn json_value_to_string_map(val: Option<&Value>) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    if let Some(Value::Object(map)) = val {
        for (k, v) in map {
            let s = match v {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            out.insert(k.clone(), s);
        }
    }
    out
}

fn json_obj_to_val_btreemap(val: &Value) -> std::collections::BTreeMap<String, Value> {
    let mut out = std::collections::BTreeMap::new();
    if let Value::Object(map) = val {
        for (k, v) in map {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

fn collect_rule_key_summaries(group: &str, raw: &Value, out: &mut Vec<RuleKeySummary>) {
    let Some(map) = raw.as_object() else {
        return;
    };
    for (k, v) in map {
        let (operator, case_insensitive, enabled) = match v {
            Value::Object(obj) => {
                let op = obj
                    .get("operator")
                    .and_then(Value::as_str)
                    .unwrap_or("equalTo")
                    .to_owned();
                let ci = obj
                    .get("caseInsensitive")
                    .or_else(|| obj.get("case_insensitive"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let en = obj.get("enabled").and_then(Value::as_bool) != Some(false)
                    && obj.get("disabled").and_then(Value::as_bool) != Some(true);
                (op, ci, en)
            }
            _ => ("equalTo".to_owned(), false, true),
        };
        out.push(RuleKeySummary {
            group: group.to_owned(),
            key: k.clone(),
            operator,
            case_insensitive,
            enabled,
        });
    }
}

fn parse_match_type(raw: &str) -> simmock_matcher::MatchType {
    match raw.trim().to_ascii_lowercase().as_str() {
        "template" => simmock_matcher::MatchType::Template,
        "contains" => simmock_matcher::MatchType::Contains,
        "regex" => simmock_matcher::MatchType::Regex,
        _ => simmock_matcher::MatchType::Exact,
    }
}

fn strip_project_base_path(base_path: &str, sub_path: &str) -> Option<String> {
    let bp = base_path.trim().trim_end_matches('/');
    if bp.is_empty() || bp == "/" {
        return Some(sub_path.to_owned());
    }
    let normalized_bp = if bp.starts_with('/') {
        bp.to_owned()
    } else {
        format!("/{bp}")
    };
    if sub_path == normalized_bp {
        Some("/".to_owned())
    } else {
        sub_path
            .strip_prefix(&normalized_bp)
            .filter(|rest| rest.starts_with('/'))
            .map(str::to_owned)
    }
}

/// Inspects a single request log row under strict `ProjectRole::Viewer` RBAC without leaking secrets.
///
/// Returns `Ok(None)` when the log does not exist or the caller lacks access (prevents IDOR probing).
pub async fn inspect_single_request_log(
    pool: &PgPool,
    principal: &AuthPrincipal,
    log_id: Uuid,
    scoped_project_id: Option<Uuid>,
) -> Result<Option<SingleLogDiagnosis>, ServerError> {
    let row = sqlx::query_as::<_, SingleLogRow>(
        r#"
        SELECT id, project_id, api_id, example_id, protocol, api_name, example_name,
               request_method, request_path, request_headers, request_query, request_body,
               response_status, response_headers, response_body, steps_detail, match_diagnostics, matched_rule, created_at
        FROM simmock_request_logs
        WHERE id = $1
        LIMIT 1
        "#,
    )
    .bind(log_id)
    .fetch_optional(pool)
    .await?;

    let Some(log) = row else {
        return Ok(None);
    };
    let Some(project_id) = log.project_id else {
        return Ok(None);
    };
    if let Some(expected_pid) = scoped_project_id {
        if expected_pid != project_id {
            return Ok(None);
        }
    }

    let project = match resolve_project(pool, &project_id.to_string()).await {
        Ok(p) => p,
        Err(_) => return Ok(None),
    };
    if authorize_project_access(pool, principal, &project, ProjectRole::Viewer)
        .await
        .is_err()
    {
        return Ok(None);
    }

    let headers_map = json_value_to_string_map(log.request_headers.as_ref());
    let query_map = json_value_to_string_map(log.request_query.as_ref());
    let mut header_names = Vec::new();
    let mut redacted_headers = Vec::new();
    for k in headers_map.keys() {
        header_names.push(k.clone());
        if is_sensitive_header_name(k) {
            redacted_headers.push(k.clone());
        }
    }
    let query_keys: Vec<String> = query_map.keys().cloned().collect();

    let raw_body_bytes = log.request_body.as_deref().unwrap_or_default().as_bytes();
    let parsed_body = simmock_template::parse_request_body(&headers_map, raw_body_bytes);
    let body_field_keys: Vec<String> = match &parsed_body.structured {
        Some(Value::Object(map)) => map.keys().take(40).cloned().collect(),
        _ => Vec::new(),
    };

    // Resolve target API: direct `log.api_id`, or fallback path match against project APIs.
    let mut resolved_api: Option<crate::routers::apis::ApiRecord> = None;
    let mut route_resolved_by_path_fallback = false;
    let mut path_params = std::collections::BTreeMap::new();
    let mut candidate_methods = Vec::new();

    if let Some(aid) = log.api_id {
        resolved_api = sqlx::query_as::<_, crate::routers::apis::ApiRecord>(
            r#"
            SELECT id, project_id, directory_id, protocol, method, path, match_type,
                   priority, sort_order, name, description, pre_steps, post_steps,
                   grpc_spec, assertions, canonical_hash, created_at, updated_at
            FROM simmock_apis
            WHERE id = $1 AND project_id = $2
            "#,
        )
        .bind(aid)
        .bind(project.id)
        .fetch_optional(pool)
        .await?;
        if let (Some(api), Some(req_path)) = (resolved_api.as_ref(), log.request_path.as_deref()) {
            let effective_path = strip_project_base_path(&project.base_path, req_path)
                .unwrap_or_else(|| req_path.to_owned());
            let method = (!api.method.trim().is_empty()).then(|| api.method.trim().to_owned());
            let candidate = simmock_matcher::RouteCandidate {
                api_key: api.id.to_string(),
                match_type: parse_match_type(&api.match_type),
                priority: api.priority,
                sort_order: api.sort_order,
                method,
                pattern: Some(api.path.trim().to_owned()),
            };
            let compiled = simmock_matcher::CompiledRoutes::new(&[candidate]);
            let req_method = log.request_method.as_deref().unwrap_or("GET");
            let route_res = compiled.match_route(&simmock_matcher::RouteRequest {
                method: req_method.to_owned(),
                path: effective_path,
            });
            if route_res.api_key.is_some() {
                path_params = route_res.path_params;
            }
        }
    } else if let Some(req_path) = log.request_path.as_deref() {
        let effective_path = strip_project_base_path(&project.base_path, req_path)
            .unwrap_or_else(|| req_path.to_owned());
        let project_apis = sqlx::query_as::<_, crate::routers::apis::ApiRecord>(
            r#"
            SELECT id, project_id, directory_id, protocol, method, path, match_type,
                   priority, sort_order, name, description, pre_steps, post_steps,
                   grpc_spec, assertions, canonical_hash, created_at, updated_at
            FROM simmock_apis
            WHERE project_id = $1 AND protocol = $2
            ORDER BY sort_order ASC, priority DESC, created_at ASC
            LIMIT 200
            "#,
        )
        .bind(project.id)
        .bind(&log.protocol)
        .fetch_all(pool)
        .await?;

        let candidates: Vec<simmock_matcher::RouteCandidate> = project_apis
            .iter()
            .map(|api| {
                let method = (!api.method.trim().is_empty()).then(|| api.method.trim().to_owned());
                simmock_matcher::RouteCandidate {
                    api_key: api.id.to_string(),
                    match_type: parse_match_type(&api.match_type),
                    priority: api.priority,
                    sort_order: api.sort_order,
                    method,
                    pattern: Some(api.path.trim().to_owned()),
                }
            })
            .collect();
        let compiled = simmock_matcher::CompiledRoutes::new(&candidates);
        let req_method = log.request_method.as_deref().unwrap_or("GET");
        let route_req = simmock_matcher::RouteRequest {
            method: req_method.to_owned(),
            path: effective_path.clone(),
        };
        let route_res = compiled.match_route(&route_req);
        if let Some(matched_id) = route_res
            .api_key
            .as_deref()
            .and_then(|s| Uuid::parse_str(s).ok())
        {
            resolved_api = project_apis.into_iter().find(|a| a.id == matched_id);
            route_resolved_by_path_fallback = resolved_api.is_some();
            path_params = route_res.path_params;
        } else {
            let miss_diag = compiled.diagnose_miss(&route_req);
            if miss_diag.reason == "method_not_matched" {
                candidate_methods = miss_diag.allowed_methods;
            }
        }
    }

    let mut example_summaries = Vec::new();
    let mut examples_truncated = false;
    let mut replay_result = None;
    let mut matched_example_inspection = None;

    if let Some(ref api) = resolved_api {
        let examples = sqlx::query_as::<_, crate::routers::examples::ExampleRecord>(
            r#"
            SELECT id, api_id, name, match_headers, match_query, match_body, match_mode,
                   match_path_params, pre_steps, status_code, response_headers, response_body,
                   response_format, asset_refs, response_delay, delay_strategy, delay_min,
                   delay_max, asset_delivery, is_recorded, is_default, sort_order,
                   sse_events, ws_rules, latest_version_no, created_at, updated_at
            FROM simmock_api_examples
            WHERE api_id = $1
            ORDER BY sort_order ASC, created_at ASC
            LIMIT 21
            "#,
        )
        .bind(api.id)
        .fetch_all(pool)
        .await?;
        examples_truncated = examples.len() > 20;
        let bounded: Vec<_> = examples.into_iter().take(20).collect();

        let mut stub_candidates = Vec::with_capacity(bounded.len());
        for ex in &bounded {
            if log.example_id == Some(ex.id) {
                matched_example_inspection = Some(inspect_matched_example(ex));
            }
            let mut rules = Vec::new();
            collect_rule_key_summaries("headers", &ex.match_headers, &mut rules);
            collect_rule_key_summaries("query", &ex.match_query, &mut rules);
            collect_rule_key_summaries("path", &ex.match_path_params, &mut rules);
            collect_rule_key_summaries("body", &ex.match_body, &mut rules);
            example_summaries.push(ExampleRuleSummary {
                id: ex.id,
                name: ex.name.clone(),
                is_default: ex.is_default,
                match_mode: ex.match_mode.clone(),
                rules,
            });

            let mode = if ex.match_mode.eq_ignore_ascii_case("any") {
                simmock_matcher::MatchMode::Any
            } else {
                simmock_matcher::MatchMode::All
            };
            let mh = json_obj_to_val_btreemap(&ex.match_headers);
            let mq = json_obj_to_val_btreemap(&ex.match_query);
            let mpp = json_obj_to_val_btreemap(&ex.match_path_params);
            let mb = json_obj_to_val_btreemap(&ex.match_body);
            stub_candidates.push(
                simmock_matcher::StubCandidate::from_maps(
                    ex.name.clone(),
                    mode,
                    ex.is_default,
                    ex.sort_order,
                    (!mh.is_empty()).then_some(&mh),
                    (!mq.is_empty()).then_some(&mq),
                    (!mpp.is_empty()).then_some(&mpp),
                    (!mb.is_empty()).then_some(&mb),
                )
                .with_example_id(ex.id.to_string()),
            );
        }

        let match_req = simmock_matcher::MatchRequest {
            method: log.request_method.clone().unwrap_or_default(),
            path: log.request_path.clone().unwrap_or_default(),
            headers: headers_map,
            query: query_map,
            path_params,
            ..simmock_matcher::MatchRequest::default()
        }
        .with_parsed_body(&parsed_body);
        replay_result = Some(simmock_matcher::match_stub_detailed(
            &stub_candidates,
            &match_req,
        ));
    }

    let stored_match_diagnostics = sanitize_stored_match_diagnostics(log.match_diagnostics);
    let gateway_error = extract_gateway_error_summary_with_context(
        log.response_body.as_deref(),
        log.response_headers.as_ref(),
        log.matched_rule.as_deref(),
    );
    let failed_steps = extract_failed_steps(log.steps_detail.as_ref());
    let detected_body_format = parsed_body.format.as_str().to_owned();
    let body_parse_note = parsed_body.parse_note;
    let root_causes = compute_deterministic_root_causes(
        log.response_status,
        log.matched_rule.as_deref(),
        log.api_id.is_some() || resolved_api.is_some(),
        parsed_body.content_type.as_deref(),
        &detected_body_format,
        body_parse_note.as_deref(),
        &body_field_keys,
        stored_match_diagnostics.as_ref(),
        gateway_error.as_ref(),
        &failed_steps,
        matched_example_inspection.as_ref(),
        replay_result.as_ref(),
        &candidate_methods,
    );

    Ok(Some(SingleLogDiagnosis {
        log_id: log.id,
        project_id: project.id,
        project_code: project.code,
        api_id: resolved_api.as_ref().map(|a| a.id).or(log.api_id),
        api_name: resolved_api
            .as_ref()
            .map(|a| a.name.clone())
            .or(log.api_name),
        api_method: resolved_api.as_ref().map(|a| a.method.clone()),
        api_path: resolved_api.as_ref().map(|a| a.path.clone()),
        api_match_type: resolved_api.as_ref().map(|a| a.match_type.clone()),
        example_id: log.example_id,
        example_name: log.example_name,
        protocol: log.protocol,
        request_method: log.request_method,
        request_path: log.request_path,
        response_status: log.response_status,
        matched_rule: log.matched_rule,
        content_type: parsed_body.content_type,
        header_names,
        redacted_headers,
        query_keys,
        detected_body_format,
        body_parse_note,
        body_field_keys,
        stored_match_diagnostics,
        gateway_error,
        failed_steps,
        matched_example_inspection,
        root_causes,
        route_resolved_by_path_fallback,
        candidate_methods,
        example_summaries,
        examples_truncated,
        replay_result,
        created_at: log.created_at,
    }))
}

fn truncate_diag_chars(input: &str, max_chars: usize) -> String {
    let mut chars = input.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}...")
    } else {
        collected
    }
}

fn gateway_error_code_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[a-z0-9_]+\.[a-z0-9_.-]+$").expect("gateway error code regex must compile")
    })
}

fn template_expr_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\$\{([^{}]{1,120})\}|\{\{([^{}]{1,120})\}\}")
            .expect("template expr regex must compile")
    })
}

fn extract_error_code_header(response_headers: Option<&Value>) -> Option<String> {
    let map = response_headers?.as_object()?;
    for (k, v) in map {
        if k.eq_ignore_ascii_case(simmock_template::SIMMOCK_ERROR_CODE_HEADER) {
            let trimmed = v.as_str()?.trim();
            if !trimmed.is_empty()
                && trimmed.len() <= 80
                && gateway_error_code_regex().is_match(trimmed)
            {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn contains_cjk(text: &str) -> bool {
    text.chars().any(|c| {
        ('\u{4E00}'..='\u{9FFF}').contains(&c)
            || ('\u{3400}'..='\u{4DBF}').contains(&c)
            || ('\u{3000}'..='\u{303F}').contains(&c)
    })
}

/// Extracts structured SimMock gateway error JSON (new minimal envelope + legacy bilingual format);
/// ignores arbitrary business mock payloads.
#[must_use]
pub fn extract_gateway_error_summary(response_body: Option<&str>) -> Option<GatewayErrorSummary> {
    extract_gateway_error_summary_with_context(response_body, None, None)
}

/// Extracts structured SimMock gateway error summary using optional response headers and `matched_rule`.
#[must_use]
pub fn extract_gateway_error_summary_with_context(
    response_body: Option<&str>,
    response_headers: Option<&Value>,
    matched_rule: Option<&str>,
) -> Option<GatewayErrorSummary> {
    let raw = response_body?.trim();
    if raw.is_empty() || !raw.starts_with('{') {
        return None;
    }
    let val: Value = serde_json::from_str(raw).ok()?;
    let header_code = extract_error_code_header(response_headers);
    let is_gateway_rule = matches!(
        matched_rule,
        Some("stub_error" | "proxy_error" | "miss" | "stub_miss")
    );

    // New minimal envelope: { "error": { "code": <http_status>, "message": "<zh|en>" } }
    if let Some(err_obj) = val.get("error").and_then(Value::as_object) {
        if let (Some(status_num), Some(raw_msg)) = (
            err_obj.get("code").and_then(Value::as_u64),
            err_obj.get("message").and_then(Value::as_str),
        ) {
            if header_code.is_some() || is_gateway_rule {
                let msg = raw_msg.trim();
                if msg.is_empty() {
                    return None;
                }
                let truncated = truncate_diag_chars(msg, 300);
                let (message_zh, message_en) = if contains_cjk(&truncated) {
                    (Some(truncated), None)
                } else {
                    (None, Some(truncated))
                };
                return Some(GatewayErrorSummary {
                    code: header_code
                        .unwrap_or_else(|| format!("gateway.http_{status_num}")),
                    message_zh,
                    message_en,
                });
            }
            return None;
        }
    }

    // Legacy bilingual format compatibility (historical logs without header).
    let target = val
        .get("error")
        .and_then(Value::as_object)
        .or_else(|| val.as_object())?;
    let code = target.get("code").and_then(Value::as_str)?.trim();
    if code.is_empty() || code.len() > 80 || !gateway_error_code_regex().is_match(code) {
        return None;
    }
    let message_zh = target
        .get("message_zh")
        .or_else(|| target.get("zh"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_diag_chars(s, 300));
    let message_en = target
        .get("message_en")
        .or_else(|| target.get("en"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_diag_chars(s, 300));
    if message_zh.is_none() && message_en.is_none() {
        return None;
    }
    Some(GatewayErrorSummary {
        code: code.to_owned(),
        message_zh,
        message_en,
    })
}

/// Extracts failed step summaries from `steps_detail` (zero secret payload exposure).
#[must_use]
pub fn extract_failed_steps(steps_detail: Option<&Value>) -> Vec<FailedStepSummary> {
    let Some(Value::Array(items)) = steps_detail else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let failed = obj.get("ok").and_then(Value::as_bool) == Some(false)
            || obj.get("passed").and_then(Value::as_bool) == Some(false)
            || obj
                .get("status")
                .and_then(Value::as_str)
                .is_some_and(|s| s.eq_ignore_ascii_case("error") || s.eq_ignore_ascii_case("failed"))
            || obj.get("error").is_some_and(|v| !v.is_null());
        if !failed {
            continue;
        }
        let step_id = obj
            .get("step_id")
            .or_else(|| obj.get("id"))
            .and_then(Value::as_str)
            .map(|s| truncate_diag_chars(s.trim(), 80));
        let name = obj
            .get("name")
            .or_else(|| obj.get("target"))
            .and_then(Value::as_str)
            .map(|s| truncate_diag_chars(s.trim(), 120));
        let kind = obj
            .get("kind")
            .or_else(|| obj.get("type"))
            .and_then(Value::as_str)
            .map(|s| truncate_diag_chars(s.trim(), 60));
        let (error_code, error_message) = match obj.get("error") {
            Some(Value::Object(err)) => (
                err.get("code")
                    .and_then(Value::as_str)
                    .map(|s| truncate_diag_chars(s.trim(), 80)),
                err.get("message_zh")
                    .or_else(|| err.get("message"))
                    .or_else(|| err.get("zh"))
                    .or_else(|| err.get("message_en"))
                    .and_then(Value::as_str)
                    .map(|s| truncate_diag_chars(s.trim(), 240)),
            ),
            Some(Value::String(s)) => (None, Some(truncate_diag_chars(s.trim(), 240))),
            _ => (
                obj.get("error_code")
                    .and_then(Value::as_str)
                    .map(|s| truncate_diag_chars(s.trim(), 80)),
                obj.get("message")
                    .and_then(Value::as_str)
                    .map(|s| truncate_diag_chars(s.trim(), 240)),
            ),
        };
        out.push(FailedStepSummary {
            step_id,
            name,
            kind,
            error_code,
            error_message,
        });
        if out.len() >= 10 {
            break;
        }
    }
    out
}

/// Extracts unique `${...}` and `{{...}}` expression strings from template text (max 30, <=120 chars each).
#[must_use]
pub fn extract_template_expressions(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for caps in template_expr_regex().captures_iter(raw) {
        let Some(expr) = caps.get(1).or_else(|| caps.get(2)).map(|m| m.as_str().trim()) else {
            continue;
        };
        if expr.is_empty() {
            continue;
        }
        let bounded = truncate_diag_chars(expr, 120);
        if !out.contains(&bounded) {
            out.push(bounded);
        }
        if out.len() >= 30 {
            break;
        }
    }
    out
}

fn inspect_matched_example(ex: &crate::routers::examples::ExampleRecord) -> MatchedExampleInspection {
    let body_expressions = extract_template_expressions(&ex.response_body);
    let mut header_expressions = Vec::new();
    if let Some(map) = ex.response_headers.as_object() {
        for v in map.values() {
            if let Some(s) = v.as_str() {
                for expr in extract_template_expressions(s) {
                    if !header_expressions.contains(&expr) && header_expressions.len() < 30 {
                        header_expressions.push(expr);
                    }
                }
            }
        }
    }
    let mut uses_request_body_refs = Vec::new();
    let mut uses_request_form_refs = Vec::new();
    for expr in body_expressions.iter().chain(header_expressions.iter()) {
        if expr.contains("request.body") && !uses_request_body_refs.contains(expr) {
            uses_request_body_refs.push(expr.clone());
        }
        if expr.contains("request.form") && !uses_request_form_refs.contains(expr) {
            uses_request_form_refs.push(expr.clone());
        }
    }
    let pre_steps_count = ex.pre_steps.as_array().map_or(0, Vec::len);
    MatchedExampleInspection {
        id: ex.id,
        name: ex.name.clone(),
        configured_status_code: ex.status_code,
        response_format: ex.response_format.clone(),
        pre_steps_count,
        body_expressions,
        header_expressions,
        uses_request_body_refs,
        uses_request_form_refs,
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_deterministic_root_causes(
    response_status: Option<i32>,
    matched_rule: Option<&str>,
    has_api: bool,
    content_type: Option<&str>,
    detected_body_format: &str,
    body_parse_note: Option<&str>,
    body_field_keys: &[String],
    stored_match_diagnostics: Option<&Value>,
    gateway_error: Option<&GatewayErrorSummary>,
    failed_steps: &[FailedStepSummary],
    matched_example: Option<&MatchedExampleInspection>,
    replay_result: Option<&simmock_matcher::DetailedStubMatchResult>,
    candidate_methods: &[String],
) -> Vec<RootCauseFinding> {
    let mut findings = Vec::new();
    let is_stub_error = matched_rule == Some("stub_error");
    let is_server_error = response_status.is_some_and(|s| s >= 500);
    let is_non_json_body = matches!(
        detected_body_format,
        "form_urlencoded" | "multipart_form_data" | "xml" | "text"
    );

    // Rule A: Non-JSON request body + matched template references request.body.*
    if let Some(ex) = matched_example {
        if is_non_json_body
            && !ex.uses_request_body_refs.is_empty()
            && (is_server_error || is_stub_error || gateway_error.is_some())
        {
            let refs = ex.uses_request_body_refs.join("、");
            let refs_en = ex.uses_request_body_refs.join(", ");
            let replacement_zh = if matches!(
                detected_body_format,
                "form_urlencoded" | "multipart_form_data"
            ) {
                "改为 `${request.form.<字段名>}`"
            } else {
                "改为 `${request.raw_body}`"
            };
            let replacement_en = if matches!(
                detected_body_format,
                "form_urlencoded" | "multipart_form_data"
            ) {
                "replace with `${request.form.<field>}`"
            } else {
                "replace with `${request.raw_body}`"
            };
            findings.push(RootCauseFinding {
                code: "non_json_template_body_ref".to_owned(),
                summary_zh: format!(
                    "命中模板「{}」引用了 `{refs}`，但本次请求体格式为 `{detected_body_format}`（非 JSON），`request.body` 在非 JSON 请求下为空导致渲染异常。",
                    ex.name
                ),
                summary_en: format!(
                    "Matched template `{}` references `{refs_en}`, but the request body format is `{detected_body_format}` (non-JSON), so `request.body` is empty during rendering.",
                    ex.name
                ),
                fix_zh: format!(
                    "编辑模板「{}」，将 `{refs}` {replacement_zh}。",
                    ex.name
                ),
                fix_en: format!(
                    "Edit template `{}` and {replacement_en} instead of `{refs_en}`.",
                    ex.name
                ),
            });
        }
    }

    // Rule B: Explicit body parse failure
    if let Some(note) = body_parse_note {
        if matches!(
            note,
            "invalid_json"
                | "malformed_multipart_boundary"
                | "invalid_xml"
                | "xml_depth_limit"
                | "xml_node_limit"
        ) {
            let ct = content_type.unwrap_or("未声明");
            let ct_en = content_type.unwrap_or("unset");
            findings.push(RootCauseFinding {
                code: "body_parse_failed".to_owned(),
                summary_zh: format!(
                    "请求头 `Content-Type` 为 `{ct}`，但请求体解析失败（`{note}`），已降级为 `{detected_body_format}`，导致结构化 `match_body` 无法提取字段。"
                ),
                summary_en: format!(
                    "`Content-Type` is `{ct_en}` but structured body parsing failed (`{note}`), falling back to `{detected_body_format}` so `match_body` cannot extract fields."
                ),
                fix_zh: "修正请求头 `Content-Type` 与实际正文格式保持一致（或修复畸形 JSON/XML/multipart boundary），再重试请求。".to_owned(),
                fix_en: "Align `Content-Type` with the actual payload format (or fix malformed JSON/XML/multipart boundary) and retry.".to_owned(),
            });
        }
    }

    // Rule C: Concrete gateway error or failed pre-steps
    if let Some(err) = gateway_error {
        let msg_zh = err
            .message_zh
            .as_deref()
            .or(err.message_en.as_deref())
            .unwrap_or("");
        let msg_en = err
            .message_en
            .as_deref()
            .or(err.message_zh.as_deref())
            .unwrap_or("");
        findings.push(RootCauseFinding {
            code: "gateway_execution_error".to_owned(),
            summary_zh: format!("网关直接报错（`{}`）：{msg_zh}", err.code),
            summary_en: format!("Gateway returned explicit error (`{}`): {msg_en}", err.code),
            fix_zh: format!(
                "根据错误码 `{}` 直接修复对应的模板表达式、变量定义或前置步骤。",
                err.code
            ),
            fix_en: format!(
                "Fix the referenced template expression, variable, or pre-step indicated by `{}`.",
                err.code
            ),
        });
    }
    if !failed_steps.is_empty() {
        let desc_zh: Vec<String> = failed_steps
            .iter()
            .map(|s| {
                format!(
                    "{}{}",
                    s.name
                        .as_deref()
                        .or(s.step_id.as_deref())
                        .unwrap_or("未命名步骤"),
                    s.error_message
                        .as_deref()
                        .or(s.error_code.as_deref())
                        .map_or_else(String::new, |m| format!("（{m}）"))
                )
            })
            .collect();
        let desc_en: Vec<String> = failed_steps
            .iter()
            .map(|s| {
                format!(
                    "{}{}",
                    s.name
                        .as_deref()
                        .or(s.step_id.as_deref())
                        .unwrap_or("unnamed step"),
                    s.error_message
                        .as_deref()
                        .or(s.error_code.as_deref())
                        .map_or_else(String::new, |m| format!(" ({m})"))
                )
            })
            .collect();
        findings.push(RootCauseFinding {
            code: "pre_step_failed".to_owned(),
            summary_zh: format!("前置步骤执行失败：{}。", desc_zh.join("；")),
            summary_en: format!("Pre-step execution failed: {}.", desc_en.join("; ")),
            fix_zh: "检查上述失败前置步骤的参数、数据源连接或变量绑定。".to_owned(),
            fix_en: "Inspect parameters, datasource connectivity, or variable bindings for the failed pre-step(s).".to_owned(),
        });
    }

    // Rule D: Template itself configures >=400 status (not a platform execution error)
    if let (Some(ex), Some(status)) = (matched_example, response_status) {
        if !is_stub_error
            && gateway_error.is_none()
            && failed_steps.is_empty()
            && status >= 400
            && ex.configured_status_code == status
        {
            findings.push(RootCauseFinding {
                code: "configured_error_status".to_owned(),
                summary_zh: format!(
                    "并非平台报错：命中模板「{}」本身配置的状态码就是 `{status}`，已按模板正常返回。",
                    ex.name
                ),
                summary_en: format!(
                    "Not a platform error: matched template `{}` is explicitly configured to return status `{status}`.",
                    ex.name
                ),
                fix_zh: format!(
                    "若不预期返回 `{status}`，请编辑模板「{}」将响应状态码改为 `200`（或调整其匹配条件）。",
                    ex.name
                ),
                fix_en: format!(
                    "If `{status}` is unintended, change the status code of template `{}` to `200` or refine its match rules.",
                    ex.name
                ),
            });
        }
    }

    // Rule E: Fine-grained 406 stub_miss diagnostics
    let is_stub_miss = matched_rule == Some("stub_miss")
        || (has_api && matched_example.is_none() && response_status == Some(406));
    if is_stub_miss {
        let mut emitted_body_finding = false;
        if let Some(replay) = replay_result {
            if !replay.matched {
                for ex in &replay.failed_examples {
                    if ex.reason == "no_enabled_conditions" {
                        findings.push(RootCauseFinding {
                            code: "all_conditions_disabled".to_owned(),
                            summary_zh: format!("模板「{}」的所有匹配条件均已停用，无法参与匹配。", ex.name),
                            summary_en: format!("All match conditions on template `{}` are disabled.", ex.name),
                            fix_zh: format!("在模板「{}」中重新启用至少一条匹配条件，或将其设为默认兜底模板。", ex.name),
                            fix_en: format!("Re-enable at least one condition on template `{}` or mark it as default.", ex.name),
                        });
                        continue;
                    }
                    for cond in &ex.failed {
                        if cond.group != "body" {
                            continue;
                        }
                        if cond.kind == simmock_matcher::FailedConditionKind::Missing {
                            if !body_field_keys.is_empty() {
                                let actual_zh = body_field_keys.join("、");
                                let actual_en = body_field_keys.join(", ");
                                findings.push(RootCauseFinding {
                                    code: "body_key_missing".to_owned(),
                                    summary_zh: format!(
                                        "模板「{}」匹配 `body:{}`（`{}`）失败：按 `{detected_body_format}` 解析出的实际键名为 `{actual_zh}`，缺少 `{}`。",
                                        ex.name, cond.key, cond.operator, cond.key
                                    ),
                                    summary_en: format!(
                                        "Template `{}` failed `body:{}` (`{}`): parsed `{detected_body_format}` keys are `{actual_en}`, missing `{}`.",
                                        ex.name, cond.key, cond.operator, cond.key
                                    ),
                                    fix_zh: format!(
                                        "将模板「{}」的 `match_body` 键名对齐为实际键名，或修正请求体字段名。",
                                        ex.name
                                    ),
                                    fix_en: format!(
                                        "Align the `match_body` key in template `{}` with the actual parsed key(s), or fix the request payload field name.",
                                        ex.name
                                    ),
                                });
                            } else if body_parse_note.is_none() {
                                findings.push(RootCauseFinding {
                                    code: "body_unstructured_or_empty".to_owned(),
                                    summary_zh: format!(
                                        "模板「{}」需要 `body:{}`，但请求体被识别为无结构格式 `{detected_body_format}`，未提取到任何字段。",
                                        ex.name, cond.key
                                    ),
                                    summary_en: format!(
                                        "Template `{}` requires `body:{}`, but the body was detected as unstructured `{detected_body_format}` with zero extracted keys.",
                                        ex.name, cond.key
                                    ),
                                    fix_zh: "确认请求携带了正确的 `Content-Type`（如 `application/json` / `application/x-www-form-urlencoded` / `multipart/form-data`），或将匹配键改为 `$raw`。".to_owned(),
                                    fix_en: "Ensure the request sets a valid `Content-Type` (JSON / form-urlencoded / multipart) or switch the rule key to `$raw`.".to_owned(),
                                });
                            }
                            emitted_body_finding = true;
                        } else if cond.kind == simmock_matcher::FailedConditionKind::Mismatch {
                            findings.push(RootCauseFinding {
                                code: "body_value_mismatch".to_owned(),
                                summary_zh: format!(
                                    "模板「{}」已提取到 `body:{}`（格式 `{detected_body_format}`），但值不满足 `{}` 条件。",
                                    ex.name, cond.key, cond.operator
                                ),
                                summary_en: format!(
                                    "Template `{}` extracted `body:{}` (`{detected_body_format}`), but its value did not satisfy `{}`.",
                                    ex.name, cond.key, cond.operator
                                ),
                                fix_zh: format!(
                                    "核对模板「{}」中 `body:{}` 的期望值与算子（`{}`），必要时开启 `caseInsensitive` 或改为 `contains`/`matches`。",
                                    ex.name, cond.key, cond.operator
                                ),
                                fix_en: format!(
                                    "Check the expected value and operator (`{}`) for `body:{}` in template `{}`; consider `caseInsensitive`, `contains`, or `matches`.",
                                    cond.operator, cond.key, ex.name
                                ),
                            });
                            emitted_body_finding = true;
                        }
                    }
                }
            }
        }
        if !emitted_body_finding {
            if let Some(examples) = stored_match_diagnostics
                .and_then(|d| d.get("examples"))
                .and_then(Value::as_array)
            {
                for ex in examples {
                    let ex_name = ex.get("name").and_then(Value::as_str).unwrap_or("—");
                    if ex.get("reason").and_then(Value::as_str) == Some("no_enabled_conditions") {
                        findings.push(RootCauseFinding {
                            code: "all_conditions_disabled".to_owned(),
                            summary_zh: format!("模板「{ex_name}」的所有匹配条件均已停用，无法参与匹配。"),
                            summary_en: format!("All match conditions on template `{ex_name}` are disabled."),
                            fix_zh: format!("在模板「{ex_name}」中重新启用匹配条件或设为默认兜底模板。"),
                            fix_en: format!("Re-enable conditions on template `{ex_name}` or mark it as default."),
                        });
                        continue;
                    }
                    if let Some(failed) = ex.get("failed").and_then(Value::as_array) {
                        for cond in failed {
                            if cond.get("group").and_then(Value::as_str) != Some("body") {
                                continue;
                            }
                            let key = cond.get("key").and_then(Value::as_str).unwrap_or("—");
                            let op = cond.get("operator").and_then(Value::as_str).unwrap_or("equalTo");
                            let kind = cond.get("kind").and_then(Value::as_str).unwrap_or("mismatch");
                            if kind == "missing" && !body_field_keys.is_empty() {
                                findings.push(RootCauseFinding {
                                    code: "body_key_missing".to_owned(),
                                    summary_zh: format!(
                                        "模板「{ex_name}」匹配 `body:{key}`（`{op}`）失败：实际解析出键名 `{}`（格式 `{detected_body_format}`），缺少 `{key}`。",
                                        body_field_keys.join("、")
                                    ),
                                    summary_en: format!(
                                        "Template `{ex_name}` failed `body:{key}` (`{op}`): parsed `{detected_body_format}` keys are `{}`, missing `{key}`.",
                                        body_field_keys.join(", ")
                                    ),
                                    fix_zh: format!("将模板「{ex_name}」的 `match_body` 键名对齐为实际键名，或修正请求体字段名。"),
                                    fix_en: format!("Align `match_body` key in template `{ex_name}` with actual parsed key(s)."),
                                });
                            } else if kind == "mismatch" {
                                findings.push(RootCauseFinding {
                                    code: "body_value_mismatch".to_owned(),
                                    summary_zh: format!("模板「{ex_name}」已提取到 `body:{key}`，但值不满足 `{op}` 条件。"),
                                    summary_en: format!("Template `{ex_name}` extracted `body:{key}`, but value did not satisfy `{op}`."),
                                    fix_zh: format!("核对模板「{ex_name}」中 `body:{key}` 的期望值与算子 `{op}`。"),
                                    fix_en: format!("Check expected value and operator `{op}` for `body:{key}` in template `{ex_name}`."),
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    // Rule F: 404 route miss
    if !has_api && response_status == Some(404) {
        if !candidate_methods.is_empty() {
            findings.push(RootCauseFinding {
                code: "method_not_matched".to_owned(),
                summary_zh: format!(
                    "路径已存在但请求方法不匹配：当前项目该路径仅配置了 `{}`。",
                    candidate_methods.join(" / ")
                ),
                summary_en: format!(
                    "Path exists but HTTP method does not match; configured method(s): `{}`.",
                    candidate_methods.join(" / ")
                ),
                fix_zh: "修改调用方请求方法，或在接口中新增对应方法的路由。".to_owned(),
                fix_en: "Change the client HTTP method or add an API route for this method.".to_owned(),
            });
        } else {
            findings.push(RootCauseFinding {
                code: "route_not_found".to_owned(),
                summary_zh: "未匹配到项目中的任何接口路由（请核对路径与项目 `base_path` 前缀）。".to_owned(),
                summary_en: "No API route matched in this project (check path and project `base_path`).".to_owned(),
                fix_zh: "核对请求路径（含 `/mock/{project_code}` 与 `base_path`），或在项目中创建对应接口。".to_owned(),
                fix_en: "Verify the request path (including `/mock/{project_code}` and `base_path`) or create the missing API.".to_owned(),
            });
        }
    }

    findings
}

fn sanitize_stored_match_diagnostics(raw: Option<Value>) -> Option<Value> {
    let Value::Object(obj) = raw? else {
        return None;
    };
    let mut out = serde_json::Map::new();
    for key in [
        "source",
        "reason",
        "detail",
        "body_format",
        "content_type",
        "parse_note",
        "allowed_methods",
        "truncated",
    ] {
        if let Some(val) = obj.get(key) {
            if key == "detail" {
                if let Some(s) = val.as_str() {
                    out.insert(key.to_owned(), Value::String(truncate_diag_chars(s, 200)));
                }
            } else {
                out.insert(key.to_owned(), val.clone());
            }
        }
    }
    if let Some(Value::Array(examples)) = obj.get("examples") {
        let mut clean_examples = Vec::with_capacity(examples.len());
        for ex in examples {
            let Value::Object(ex_obj) = ex else {
                continue;
            };
            let mut clean_ex = serde_json::Map::new();
            for key in [
                "example_id",
                "name",
                "is_default",
                "mode",
                "reason",
                "failed_truncated",
            ] {
                if let Some(val) = ex_obj.get(key) {
                    clean_ex.insert(key.to_owned(), val.clone());
                }
            }
            if let Some(Value::Array(failed)) = ex_obj.get("failed") {
                let mut clean_failed = Vec::with_capacity(failed.len());
                for item in failed {
                    let Value::Object(f_obj) = item else {
                        continue;
                    };
                    let mut clean_f = serde_json::Map::new();
                    for key in ["group", "key", "operator", "kind", "missing_vars"] {
                        if let Some(val) = f_obj.get(key) {
                            clean_f.insert(key.to_owned(), val.clone());
                        }
                    }
                    clean_failed.push(Value::Object(clean_f));
                }
                clean_ex.insert("failed".to_owned(), Value::Array(clean_failed));
            }
            clean_examples.push(Value::Object(clean_ex));
        }
        out.insert("examples".to_owned(), Value::Array(clean_examples));
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// Renders a single-log diagnosis snapshot as concise, secret-free Markdown.
#[must_use]
pub fn render_single_log_diagnosis_markdown(diag: &SingleLogDiagnosis, is_en: bool) -> String {
    let mut out = String::new();
    let method = diag.request_method.as_deref().unwrap_or("—");
    let path = diag.request_path.as_deref().unwrap_or("—");
    let status = diag
        .response_status
        .map_or_else(|| "—".to_owned(), |s| s.to_string());
    let rule = diag.matched_rule.as_deref().unwrap_or("—");
    let ct = diag.content_type.as_deref().unwrap_or("—");

    if is_en {
        out.push_str(&format!("# Single Request Log Diagnosis (`{}`)\n\n", diag.log_id));
        out.push_str(&format!(
            "- Project: `{}` | Protocol: `{}` | Request: `{} {}` | Status: `{}` | Matched rule: `{}`\n",
            diag.project_code, diag.protocol, method, path, status, rule
        ));
        out.push_str(&format!(
            "- Content-Type: `{}` | Detected body format: `{}`{}\n",
            ct,
            diag.detected_body_format,
            diag.body_parse_note
                .as_deref()
                .map_or_else(String::new, |n| format!(" (parse_note: `{n}`)"))
        ));
        out.push_str(&format!(
            "- Body field keys: {}\n- Query keys: {}\n- Header names (values redacted for secrets): {}\n",
            if diag.body_field_keys.is_empty() {
                "none".to_owned()
            } else {
                diag.body_field_keys.join(", ")
            },
            if diag.query_keys.is_empty() {
                "none".to_owned()
            } else {
                diag.query_keys.join(", ")
            },
            if diag.header_names.is_empty() {
                "none".to_owned()
            } else {
                diag.header_names.join(", ")
            }
        ));
        if let Some(ref aid) = diag.api_id {
            out.push_str(&format!(
                "- Target API: `{}` (`{} {}`, id `{}`){}\n",
                diag.api_name.as_deref().unwrap_or("—"),
                diag.api_method.as_deref().unwrap_or("—"),
                diag.api_path.as_deref().unwrap_or("—"),
                aid,
                if diag.route_resolved_by_path_fallback {
                    " [resolved by path fallback from historical 404 log]"
                } else {
                    ""
                }
            ));
        } else if !diag.candidate_methods.is_empty() {
            out.push_str(&format!(
                "- Route lookup: path exists but method does not match (allowed: {})\n",
                diag.candidate_methods.join(", ")
            ));
        } else {
            out.push_str("- Route lookup: no matching API found in project.\n");
        }
        if !diag.root_causes.is_empty() {
            out.push_str("\n## Deterministic Root Causes & Direct Fixes\n");
            for finding in &diag.root_causes {
                out.push_str(&format!(
                    "- [`{}`] {}\n  - Fix: {}\n",
                    finding.code, finding.summary_en, finding.fix_en
                ));
            }
        }
        if diag.gateway_error.is_some() || !diag.failed_steps.is_empty() {
            out.push_str("\n## Gateway Error Details\n");
            if let Some(ref err) = diag.gateway_error {
                out.push_str(&format!(
                    "- Error code: `{}` | Message: {}\n",
                    err.code,
                    err.message_en
                        .as_deref()
                        .or(err.message_zh.as_deref())
                        .unwrap_or("—")
                ));
            }
            for step in &diag.failed_steps {
                out.push_str(&format!(
                    "- Failed step `{}` ({}): {} {}\n",
                    step.name.as_deref().or(step.step_id.as_deref()).unwrap_or("—"),
                    step.kind.as_deref().unwrap_or("step"),
                    step.error_code.as_deref().unwrap_or(""),
                    step.error_message.as_deref().unwrap_or("")
                ));
            }
        }
        if let Some(ref ex) = diag.matched_example_inspection {
            out.push_str("\n## Matched Template Summary\n");
            out.push_str(&format!(
                "- Template: `{}` (`{}`) | Configured status: `{}` | Format: `{}` | Pre-steps: `{}`\n",
                ex.name, ex.id, ex.configured_status_code, ex.response_format, ex.pre_steps_count
            ));
            if !ex.uses_request_body_refs.is_empty() {
                out.push_str(&format!(
                    "- **`request.body` references**: {}\n",
                    ex.uses_request_body_refs.join(", ")
                ));
            }
            if !ex.uses_request_form_refs.is_empty() {
                out.push_str(&format!(
                    "- `request.form` references: {}\n",
                    ex.uses_request_form_refs.join(", ")
                ));
            }
            if !ex.body_expressions.is_empty() {
                out.push_str(&format!(
                    "- Body expressions: {}\n",
                    ex.body_expressions.join(", ")
                ));
            }
            if !ex.header_expressions.is_empty() {
                out.push_str(&format!(
                    "- Header expressions: {}\n",
                    ex.header_expressions.join(", ")
                ));
            }
        }
        if let Some(ref stored) = diag.stored_match_diagnostics {
            out.push_str(&format!("\n## Stored `match_diagnostics`\n```json\n{}\n```\n", stored));
        }
        out.push_str(&format!(
            "\n## Current API Examples ({}{})\n",
            diag.example_summaries.len(),
            if diag.examples_truncated { "+" } else { "" }
        ));
        if diag.example_summaries.is_empty() {
            out.push_str("- No response templates configured.\n");
        } else {
            for ex in &diag.example_summaries {
                let rules_desc = if ex.rules.is_empty() {
                    "none".to_owned()
                } else {
                    ex.rules
                        .iter()
                        .map(|r| {
                            format!(
                                "{}:{} ({}{}{})",
                                r.group,
                                r.key,
                                r.operator,
                                if r.case_insensitive { ", ci" } else { "" },
                                if r.enabled { "" } else { ", disabled" }
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("; ")
                };
                out.push_str(&format!(
                    "- `{}`{} (mode=`{}`): {}\n",
                    ex.name,
                    if ex.is_default { " [default]" } else { "" },
                    ex.match_mode,
                    rules_desc
                ));
            }
        }
        if let Some(ref replay) = diag.replay_result {
            out.push_str("\n## Offline Replay Against Current Rules\n");
            if replay.matched {
                out.push_str(&format!(
                    "- Result: MATCHED example `{}` (is_default={})\n",
                    replay.stub_name.as_deref().unwrap_or("—"),
                    replay.is_default
                ));
            } else {
                out.push_str("- Result: NOT MATCHED\n");
                for ex in &replay.failed_examples {
                    out.push_str(&format!(
                        "  - Example `{}` (reason=`{}`): {}\n",
                        ex.name,
                        ex.reason,
                        ex.failed
                            .iter()
                            .map(|f| format!("{}:{} {} {:?}", f.group, f.key, f.operator, f.kind))
                            .collect::<Vec<_>>()
                            .join("; ")
                    ));
                }
            }
        }
    } else {
        out.push_str(&format!("# 单条调用日志诊断报告（`{}`）\n\n", diag.log_id));
        out.push_str(&format!(
            "- 项目：`{}` | 协议：`{}` | 请求：`{} {}` | 状态码：`{}` | 命中规则：`{}`\n",
            diag.project_code, diag.protocol, method, path, status, rule
        ));
        out.push_str(&format!(
            "- Content-Type：`{}` | 识别请求体格式：`{}`{}\n",
            ct,
            diag.detected_body_format,
            diag.body_parse_note
                .as_deref()
                .map_or_else(String::new, |n| format!("（parse_note：`{n}`）"))
        ));
        out.push_str(&format!(
            "- 请求体字段键名：{}\n- Query 键名：{}\n- 请求头键名（敏感头值已脱敏）：{}\n",
            if diag.body_field_keys.is_empty() {
                "无".to_owned()
            } else {
                diag.body_field_keys.join("、")
            },
            if diag.query_keys.is_empty() {
                "无".to_owned()
            } else {
                diag.query_keys.join("、")
            },
            if diag.header_names.is_empty() {
                "无".to_owned()
            } else {
                diag.header_names.join("、")
            }
        ));
        if let Some(ref aid) = diag.api_id {
            out.push_str(&format!(
                "- 关联接口：`{}`（`{} {}`，id `{}`）{}\n",
                diag.api_name.as_deref().unwrap_or("—"),
                diag.api_method.as_deref().unwrap_or("—"),
                diag.api_path.as_deref().unwrap_or("—"),
                aid,
                if diag.route_resolved_by_path_fallback {
                    "（历史 404 日志，已按路径反查关联）"
                } else {
                    ""
                }
            ));
        } else if !diag.candidate_methods.is_empty() {
            out.push_str(&format!(
                "- 路由反查：路径存在但请求方法不匹配（已配置方法：{}）\n",
                diag.candidate_methods.join("、")
            ));
        } else {
            out.push_str("- 路由反查：当前项目中未找到匹配该路径的接口。\n");
        }
        if !diag.root_causes.is_empty() {
            out.push_str("\n## 确定根因与直接修复方案\n");
            for finding in &diag.root_causes {
                out.push_str(&format!(
                    "- [`{}`] {}\n  - 修复：{}\n",
                    finding.code, finding.summary_zh, finding.fix_zh
                ));
            }
        }
        if diag.gateway_error.is_some() || !diag.failed_steps.is_empty() {
            out.push_str("\n## 网关实际报错详情\n");
            if let Some(ref err) = diag.gateway_error {
                out.push_str(&format!(
                    "- 错误码：`{}` | 原因：{}\n",
                    err.code,
                    err.message_zh
                        .as_deref()
                        .or(err.message_en.as_deref())
                        .unwrap_or("—")
                ));
            }
            for step in &diag.failed_steps {
                out.push_str(&format!(
                    "- 失败步骤 `{}`（{}）：{} {}\n",
                    step.name.as_deref().or(step.step_id.as_deref()).unwrap_or("—"),
                    step.kind.as_deref().unwrap_or("step"),
                    step.error_code.as_deref().unwrap_or(""),
                    step.error_message.as_deref().unwrap_or("")
                ));
            }
        }
        if let Some(ref ex) = diag.matched_example_inspection {
            out.push_str("\n## 命中模板配置摘要\n");
            out.push_str(&format!(
                "- 模板：`{}`（`{}`）| 配置状态码：`{}` | 格式：`{}` | 前置步骤数：`{}`\n",
                ex.name, ex.id, ex.configured_status_code, ex.response_format, ex.pre_steps_count
            ));
            if !ex.uses_request_body_refs.is_empty() {
                out.push_str(&format!(
                    "- **引用 `request.body` 表达式**：{}\n",
                    ex.uses_request_body_refs.join("、")
                ));
            }
            if !ex.uses_request_form_refs.is_empty() {
                out.push_str(&format!(
                    "- 引用 `request.form` 表达式：{}\n",
                    ex.uses_request_form_refs.join("、")
                ));
            }
            if !ex.body_expressions.is_empty() {
                out.push_str(&format!(
                    "- 响应体表达式：{}\n",
                    ex.body_expressions.join("、")
                ));
            }
            if !ex.header_expressions.is_empty() {
                out.push_str(&format!(
                    "- 响应头表达式：{}\n",
                    ex.header_expressions.join("、")
                ));
            }
        }
        if let Some(ref stored) = diag.stored_match_diagnostics {
            out.push_str(&format!("\n## 日志原始 `match_diagnostics`\n```json\n{}\n```\n", stored));
        }
        out.push_str(&format!(
            "\n## 当前接口响应模板规则（{} 条{}）\n",
            diag.example_summaries.len(),
            if diag.examples_truncated { "，已截断" } else { "" }
        ));
        if diag.example_summaries.is_empty() {
            out.push_str("- 该接口尚未配置任何响应模板。\n");
        } else {
            for ex in &diag.example_summaries {
                let rules_desc = if ex.rules.is_empty() {
                    "无条件".to_owned()
                } else {
                    ex.rules
                        .iter()
                        .map(|r| {
                            format!(
                                "{}:{}（{}{}{}）",
                                r.group,
                                r.key,
                                r.operator,
                                if r.case_insensitive { "，忽略大小写" } else { "" },
                                if r.enabled { "" } else { "，已停用" }
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("；")
                };
                out.push_str(&format!(
                    "- `{}`{}（mode=`{}`）：{}\n",
                    ex.name,
                    if ex.is_default { " [默认]" } else { "" },
                    ex.match_mode,
                    rules_desc
                ));
            }
        }
        if let Some(ref replay) = diag.replay_result {
            out.push_str("\n## 基于当前规则的离线复演结论\n");
            if replay.matched {
                out.push_str(&format!(
                    "- 复演结果：命中模板 `{}`（is_default={}）\n",
                    replay.stub_name.as_deref().unwrap_or("—"),
                    replay.is_default
                ));
            } else {
                out.push_str("- 复演结果：未命中\n");
                for ex in &replay.failed_examples {
                    out.push_str(&format!(
                        "  - 模板 `{}`（reason=`{}`）：{}\n",
                        ex.name,
                        ex.reason,
                        ex.failed
                            .iter()
                            .map(|f| format!("{}:{} {} {:?}", f.group, f.key, f.operator, f.kind))
                            .collect::<Vec<_>>()
                            .join("；")
                    ));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_chinese_and_english_windows_and_daily_truncation() {
        assert_eq!(
            parse_log_query_spec("帮我排查调用日志", None).window_hours,
            DEFAULT_WINDOW_HOURS
        );
        assert_eq!(
            parse_log_query_spec("最近1小时调用日志", None).window_hours,
            1
        );
        assert_eq!(
            parse_log_query_spec("最近24小时调用日志", None).window_hours,
            24
        );
        assert_eq!(
            parse_log_query_spec("最近3天调用日志", None).window_hours,
            72
        );
        assert_eq!(
            parse_log_query_spec("最近7天调用日志", None).window_hours,
            168
        );
        let thirty = parse_log_query_spec("最近30天调用日志", None);
        assert_eq!(thirty.window_hours, 720);
        assert!(thirty.daily_truncated);
        let fourteen = parse_log_query_spec("最近14天调用日志", None);
        assert_eq!(fourteen.window_hours, 336);
        assert!(!fourteen.daily_truncated);
        assert_eq!(
            parse_log_query_spec("past 3 days call logs", None).window_hours,
            72
        );
        assert_eq!(
            parse_log_query_spec("last 24 hours request logs", None).window_hours,
            24
        );
        assert_eq!(parse_log_query_spec("24h api calls", None).window_hours, 24);
        assert!(parse_log_query_spec("30 days call logs", None).daily_truncated);
    }

    #[test]
    fn parses_protocol_status_and_scope_filters() {
        let sse = parse_log_query_spec("最近24小时 sse 接口 504 错误", None);
        assert_eq!(sse.protocol_filter.as_deref(), Some("sse"));
        assert_eq!(sse.status_codes, vec![504]);
        assert!(sse.status_class.is_none());

        let grpc = parse_log_query_spec("grpc 最近1小时调用量", None);
        assert_eq!(grpc.protocol_filter.as_deref(), Some("grpc"));
        assert_eq!(grpc.window_hours, 1);

        let multi = parse_log_query_spec("最近24小时 401 / 500 / 504 错误", None);
        assert_eq!(multi.status_codes, vec![401, 500, 504]);

        let class = parse_log_query_spec("最近24小时 5xx 错误", None);
        assert!(class.status_codes.is_empty());
        assert_eq!(class.status_class.as_deref(), Some("5xx"));

        let project_id = Uuid::new_v4();
        let api_id = Uuid::new_v4();
        let context = json!({
            "project_id": project_id.to_string(),
            "api_id": api_id.to_string()
        });
        let general = parse_log_query_spec("最近24小时调用日志", Some(&context));
        assert_eq!(general.project_scope, ProjectScope::default());
        let all_projects = parse_log_query_spec("所有项目最近24小时调用日志", Some(&context));
        assert_eq!(all_projects.project_scope, ProjectScope::default());
        let which_project = parse_log_query_spec("最近24小时哪个项目 504 最多", Some(&context));
        assert_eq!(which_project.project_scope, ProjectScope::default());
        let this_project = parse_log_query_spec("这个项目最近24小时调用日志", Some(&context));
        assert_eq!(this_project.project_scope.project_id, Some(project_id));
        assert_eq!(this_project.project_scope.api_id, None);
        let this_api = parse_log_query_spec("这个接口最近24小时调用日志", Some(&context));
        assert_eq!(this_api.project_scope.api_id, Some(api_id));
        assert_eq!(this_api.project_scope.project_id, None);
    }

    #[test]
    fn extracts_log_id_from_context_or_message_and_flags_sensitive_headers() {
        let id = Uuid::new_v4();
        let ctx = json!({ "log_id": id.to_string() });
        assert_eq!(extract_log_id_from_query("请分析", Some(&ctx)), Some(id));
        assert_eq!(
            extract_log_id_from_query(&format!("日志 ID：{id}。"), None),
            Some(id)
        );
        assert_eq!(
            extract_log_id_from_query(&format!("Log ID: {id}."), None),
            Some(id)
        );
        assert_eq!(extract_log_id_from_query("没有日志 UUID", None), None);

        let item_id = Uuid::new_v4();
        let item_ctx = json!({
            "items": [
                { "client_id": "c1", "kind": "api", "id": Uuid::new_v4().to_string(), "label": "POST /demo" },
                { "client_id": "c2", "kind": "log", "id": item_id.to_string(), "label": "日志 #deadbeef · POST 200" }
            ]
        });
        assert_eq!(
            extract_log_id_from_query("解释为何命中该模板", Some(&item_ctx)),
            Some(item_id)
        );
        let item_override = json!({
            "log_id": id.to_string(),
            "items": [
                { "client_id": "c1", "kind": "log", "id": item_id.to_string(), "label": "日志" }
            ]
        });
        assert_eq!(
            extract_log_id_from_query("请分析", Some(&item_override)),
            Some(id)
        );

        assert!(is_sensitive_header_name("Authorization"));
        assert!(is_sensitive_header_name("X-Mock-Token"));
        assert!(is_sensitive_header_name("Cookie"));
        assert!(!is_sensitive_header_name("Content-Type"));
        assert!(!is_sensitive_header_name("User-Agent"));
    }

    #[test]
    fn sanitize_stored_match_diagnostics_strips_non_allowlisted_fields() {
        let dirty = json!({
            "source": "stub_miss",
            "reason": "conditions_failed",
            "body_format": "form_urlencoded",
            "content_type": "application/x-www-form-urlencoded",
            "parse_note": "ok",
            "allowed_methods": ["POST"],
            "truncated": false,
            "authorization": "Bearer secret-top",
            "expected": "secret-expected",
            "actual": "secret-actual",
            "examples": [
                {
                    "example_id": "11111111-1111-1111-1111-111111111111",
                    "name": "matched-form",
                    "is_default": false,
                    "mode": "all",
                    "reason": "conditions_failed",
                    "failed_truncated": false,
                    "request_body": "token=secret",
                    "failed": [
                        {
                            "group": "body",
                            "key": "requisitionNo",
                            "operator": "equalTo",
                            "kind": "mismatch",
                            "missing_vars": ["API_KEY"],
                            "expected": "RK123",
                            "actual": "RK999"
                        }
                    ]
                }
            ]
        });
        let clean = sanitize_stored_match_diagnostics(Some(dirty)).expect("clean diagnostics");
        let serialized = clean.to_string();
        assert!(!serialized.contains("secret-top"));
        assert!(!serialized.contains("secret-expected"));
        assert!(!serialized.contains("secret-actual"));
        assert!(!serialized.contains("token=secret"));
        assert!(!serialized.contains("RK123"));
        assert!(!serialized.contains("RK999"));
        assert_eq!(clean["source"], "stub_miss");
        assert_eq!(clean["reason"], "conditions_failed");
        assert_eq!(clean["body_format"], "form_urlencoded");
        assert_eq!(clean["examples"][0]["name"], "matched-form");
        assert_eq!(clean["examples"][0]["failed"][0]["key"], "requisitionNo");
        assert_eq!(
            clean["examples"][0]["failed"][0]["missing_vars"],
            json!(["API_KEY"])
        );
        assert!(sanitize_stored_match_diagnostics(Some(json!(["bad"]))).is_none());
        assert!(sanitize_stored_match_diagnostics(Some(json!({ "expected": "x" }))).is_none());
        assert!(sanitize_stored_match_diagnostics(None).is_none());

        let with_detail = sanitize_stored_match_diagnostics(Some(json!({
            "source": "template_error",
            "detail": "template.render_failed",
            "authorization": "Bearer nope"
        })))
        .expect("detail preserved");
        assert_eq!(with_detail["source"], "template_error");
        assert_eq!(with_detail["detail"], "template.render_failed");
        assert!(with_detail.get("authorization").is_none());
    }

    #[test]
    fn extracts_gateway_error_and_template_expressions_safely() {
        // Legacy format backward compatibility
        let gw_json = r#"{"error":{"code":"template.render_failed","message_zh":"字段不存在","message_en":"Field missing"}}"#;
        let err = extract_gateway_error_summary(Some(gw_json)).expect("legacy gateway error");
        assert_eq!(err.code, "template.render_failed");
        assert_eq!(err.message_zh.as_deref(), Some("字段不存在"));
        assert_eq!(err.message_en.as_deref(), Some("Field missing"));

        // New minimal format with semantic error code header
        let min_zh = r#"{"error":{"code":500,"message":"函数 `template` 参数无效"}}"#;
        let hdrs = json!({ "X-SimMock-Error-Code": "template.invalid_argument" });
        let parsed_zh = extract_gateway_error_summary_with_context(Some(min_zh), Some(&hdrs), Some("stub_error"))
            .expect("minimal zh gateway error");
        assert_eq!(parsed_zh.code, "template.invalid_argument");
        assert_eq!(parsed_zh.message_zh.as_deref(), Some("函数 `template` 参数无效"));
        assert!(parsed_zh.message_en.is_none());

        // New minimal format without header but with gateway matched_rule
        let min_en = r#"{"error":{"code":502,"message":"Upstream blocked"}}"#;
        let parsed_en = extract_gateway_error_summary_with_context(Some(min_en), None, Some("proxy_error"))
            .expect("minimal en gateway error via matched_rule");
        assert_eq!(parsed_en.code, "gateway.http_502");
        assert!(parsed_en.message_zh.is_none());
        assert_eq!(parsed_en.message_en.as_deref(), Some("Upstream blocked"));

        // Business mock returning identical shape under `stub` rule with no header MUST be ignored
        let biz_same_shape = r#"{"error":{"code":500,"message":"余额不足"}}"#;
        assert!(extract_gateway_error_summary_with_context(Some(biz_same_shape), None, Some("stub")).is_none());
        assert!(extract_gateway_error_summary(Some(biz_same_shape)).is_none());

        let biz_json = r#"{"code":"200","message_zh":"ok","data":{"secret":"abc"}}"#;
        assert!(extract_gateway_error_summary(Some(biz_json)).is_none());
        assert!(extract_gateway_error_summary(Some("plain text")).is_none());

        let exprs = extract_template_expressions(
            r#"{"no":"${request.body.requisitionNo}","dup":"${request.body.requisitionNo}","f":"{{ request.form.a }}"}"#,
        );
        assert_eq!(
            exprs,
            vec![
                "request.body.requisitionNo".to_owned(),
                "request.form.a".to_owned()
            ]
        );
    }

    #[test]
    fn computes_deterministic_root_causes_for_common_failures() {
        let matched = MatchedExampleInspection {
            id: Uuid::new_v4(),
            name: "领用成功".to_owned(),
            configured_status_code: 200,
            response_format: "json".to_owned(),
            pre_steps_count: 0,
            body_expressions: vec!["request.body.requisitionNo".to_owned()],
            header_expressions: Vec::new(),
            uses_request_body_refs: vec!["request.body.requisitionNo".to_owned()],
            uses_request_form_refs: Vec::new(),
        };
        let gw_err = GatewayErrorSummary {
            code: "template.render_failed".to_owned(),
            message_zh: Some("无法读取属性 requisitionNo".to_owned()),
            message_en: Some("Cannot read property requisitionNo".to_owned()),
        };
        let causes = compute_deterministic_root_causes(
            Some(500),
            Some("stub_error"),
            true,
            Some("multipart/form-data"),
            "multipart_form_data",
            None,
            &["requisitionNo".to_owned()],
            None,
            Some(&gw_err),
            &[],
            Some(&matched),
            None,
            &[],
        );
        assert!(causes.iter().any(|c| c.code == "non_json_template_body_ref"));
        assert!(causes.iter().any(|c| c.code == "gateway_execution_error"));

        let parse_causes = compute_deterministic_root_causes(
            Some(406),
            Some("stub_miss"),
            true,
            Some("application/json"),
            "text",
            Some("invalid_json"),
            &[],
            None,
            None,
            &[],
            None,
            None,
            &[],
        );
        assert!(parse_causes.iter().any(|c| c.code == "body_parse_failed"));

        let self_500 = MatchedExampleInspection {
            configured_status_code: 500,
            uses_request_body_refs: Vec::new(),
            ..matched.clone()
        };
        let self_causes = compute_deterministic_root_causes(
            Some(500),
            Some("stub"),
            true,
            Some("application/json"),
            "json",
            None,
            &[],
            None,
            None,
            &[],
            Some(&self_500),
            None,
            &[],
        );
        assert!(self_causes.iter().any(|c| c.code == "configured_error_status"));

        let miss_diag = json!({
            "source": "stub_miss",
            "reason": "conditions_failed",
            "examples": [
                {
                    "name": "表单模板",
                    "reason": "conditions_failed",
                    "failed": [
                        { "group": "body", "key": "reqNo", "operator": "equalTo", "kind": "missing" }
                    ]
                }
            ]
        });
        let miss_causes = compute_deterministic_root_causes(
            Some(406),
            Some("stub_miss"),
            true,
            Some("application/x-www-form-urlencoded"),
            "form_urlencoded",
            None,
            &["requisitionNo".to_owned()],
            Some(&miss_diag),
            None,
            &[],
            None,
            None,
            &[],
        );
        assert!(miss_causes.iter().any(|c| c.code == "body_key_missing"));
    }
}
