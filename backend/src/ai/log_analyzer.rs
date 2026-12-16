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

/// Exact nearest-rank percentile over latency samples.
///
/// Uses rank `ceil(p * N)` (1-based) which maps to zero-based index `ceil(p * N) - 1`.
/// Returns `None` when no samples exist or the percentile is out of range.
#[must_use]
pub fn nearest_rank_percentile(samples: &[i32], percentile: u8) -> Option<i32> {
    if samples.is_empty() || percentile == 0 || percentile > 100 {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    let rank = (usize::from(percentile) * n).div_ceil(100);
    let index = rank.saturating_sub(1);
    sorted.get(index).copied()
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
        let execution_failed = execution_failed_pred(prefix);
        let upstream_timeout = upstream_timeout_pred(prefix);
        let upstream_connect_failed = upstream_connect_failed_pred(prefix, &upstream_timeout);
        let example_configured_status = format!(
            "({prefix}example_id IS NOT NULL AND {prefix}response_status IS NOT NULL AND {prefix}response_status >= 400 AND NOT ({execution_failed}) AND NOT ({upstream_timeout}) AND NOT ({upstream_connect_failed}) AND NOT ({unmatched}))"
        );
        let unrecorded_rule_status = format!(
            "({prefix}response_status IS NOT NULL AND {prefix}response_status >= 400 AND {prefix}example_id IS NULL AND NOT ({execution_failed}) AND NOT ({upstream_timeout}) AND NOT ({upstream_connect_failed}) AND NOT ({unmatched}))"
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
         COUNT(*) FILTER (WHERE {e})::bigint AS execution_failed_count, MIN(l.created_at) FILTER (WHERE {e}) AS execution_failed_first, MAX(l.created_at) FILTER (WHERE {e}) AS execution_failed_last, \
         COUNT(*) FILTER (WHERE {t})::bigint AS upstream_timeout_count, MIN(l.created_at) FILTER (WHERE {t}) AS upstream_timeout_first, MAX(l.created_at) FILTER (WHERE {t}) AS upstream_timeout_last, \
         COUNT(*) FILTER (WHERE {c})::bigint AS upstream_connect_failed_count, MIN(l.created_at) FILTER (WHERE {c}) AS upstream_connect_failed_first, MAX(l.created_at) FILTER (WHERE {c}) AS upstream_connect_failed_last, \
         COUNT(*) FILTER (WHERE {ex})::bigint AS example_configured_status_count, MIN(l.created_at) FILTER (WHERE {ex}) AS example_configured_status_first, MAX(l.created_at) FILTER (WHERE {ex}) AS example_configured_status_last, \
         COUNT(*) FILTER (WHERE {un})::bigint AS unrecorded_rule_status_count, MIN(l.created_at) FILTER (WHERE {un}) AS unrecorded_rule_status_first, MAX(l.created_at) FILTER (WHERE {un}) AS unrecorded_rule_status_last, \
         COUNT(*) FILTER (WHERE {s})::bigint AS slow_request_count, MIN(l.created_at) FILTER (WHERE {s}) AS slow_request_first, MAX(l.created_at) FILTER (WHERE {s}) AS slow_request_last \
         FROM simmock_request_logs l WHERE 1=1",
        u = preds.unmatched.as_str(),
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
    let category_rows: [CategoryRow<'_>; 7] = [
        (
            "unmatched",
            agg.unmatched_count,
            agg.unmatched_first,
            agg.unmatched_last,
            preds.unmatched.as_str(),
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
    fn nearest_rank_percentile_matches_ceil_formula_and_handles_empty() {
        assert_eq!(nearest_rank_percentile(&[], 95), None);
        assert_eq!(nearest_rank_percentile(&[], 99), None);
        let samples: Vec<i32> = (1..=20).collect();
        assert_eq!(nearest_rank_percentile(&samples, 95), Some(19));
        assert_eq!(nearest_rank_percentile(&samples, 99), Some(20));
        let mixed = vec![
            10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160, 170, 180,
            1500, 2000,
        ];
        assert_eq!(nearest_rank_percentile(&mixed, 95), Some(1500));
        assert_eq!(nearest_rank_percentile(&mixed, 99), Some(2000));
        assert_eq!(nearest_rank_percentile(&[7, 1, 5, 3], 50), Some(3));
    }
}
