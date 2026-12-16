/**
 * 调用日志接口（对接 Rust `routers/logs.rs`，UUID 字符串 ID）。
 */
import type { AxiosRequestConfig, AxiosResponse } from 'axios'
import api from './client'

export interface LogBrief {
  id: string
  project_id: string | null
  protocol?: string
  api_id?: string | null
  api_name?: string | null
  example_id?: string | null
  example_name?: string | null
  request_method: string
  request_path: string
  response_status: number
  latency_ms: number
  delay_ms?: number | null
  total_ms?: number | null
  matched_rule: string
  client_ip?: string | null
  ai_step_id?: string | null
  ai_actor?: string | null
  created_at: string
}

export interface LogStepDetail {
  op_name?: string
  ms?: number
  status?: string
  error?: string
  captured_vars?: string[]
  captured?: Record<string, string | null>
  timeout_ms?: number
  capture_skipped?: number
  sql_trunc?: string
  url?: string
}

export interface LogStepsDetail {
  pre?: LogStepDetail[]
  post?: LogStepDetail[]
}

export interface LogUpstreamRef {
  kind: 'api' | 'example'
  id: string
  snapshot_id?: string | null
  at?: string | null
}

export interface LogMatchCondition {
  group: 'headers' | 'query' | 'body' | 'path'
  key: string
  operator: string
  kind: 'missing' | 'unexpected' | 'mismatch' | 'variable_undefined' | 'bad_expr'
  missing_vars?: string[]
}

export interface LogMatchExample {
  example_id?: string | null
  name?: string | null
  is_default?: boolean
  mode?: 'all' | 'any'
  reason: 'conditions_failed' | 'no_enabled_conditions'
  failed: LogMatchCondition[]
  failed_truncated?: boolean
}

export interface LogMatchDiagnostics {
  reason:
    | 'no_response_templates'
    | 'conditions_failed'
    | 'project_not_found'
    | 'method_not_matched'
    | 'path_not_matched'
    | 'path_match_failed'
    | 'path_not_evaluated'
  examples: LogMatchExample[]
  truncated?: boolean
  allowed_methods?: string[]
}

export interface LogDetail extends LogBrief {
  request_headers?: Record<string, any> | null
  request_query?: Record<string, any> | null
  request_body?: string | null
  response_headers?: Record<string, any> | null
  response_body?: string | null
  steps_detail?: LogStepsDetail | null
  upstream_refs?: LogUpstreamRef[] | null
  match_diagnostics?: LogMatchDiagnostics | null
}

export interface LogFilter {
  method?: string
  status?: number
  path?: string
  matched_rule?: string
  api_id?: string
  api_name?: string
  example_id?: string
  unmatched_only?: boolean
  matched_only?: boolean
  since?: string
  until?: string
  page?: number
  page_size?: number
  q?: string
  protocol?: string
}

export interface PaginatedLogs {
  items: LogBrief[]
  total: number
  page: number
  page_size: number
}

export function listLogs(
  projectId: string,
  params?: LogFilter,
  config?: AxiosRequestConfig,
) {
  const query: Record<string, unknown> = { ...(params || {}) }
  return api.get<PaginatedLogs>(`/api/projects/${projectId}/logs`, {
    ...config,
    params: query,
  })
}

export async function getLogDetail(
  projectId: string,
  logId: string,
): Promise<AxiosResponse<LogDetail>> {
  const res = await api.get<{ log: LogDetail }>(`/api/projects/${projectId}/logs/${logId}`)
  return { ...res, data: res.data.log }
}

export async function cleanExpiredLogs(_projectId: string) {
  return { data: { deleted: 0 } }
}

export async function exportLogs(
  projectId: string,
  params?: LogFilter,
  format: 'csv' | 'json' = 'csv',
): Promise<{ data: Blob }> {
  const res = await listLogs(projectId, { ...(params || {}), page: 1, page_size: 200 })
  const items = res.data?.items ?? []
  if (format === 'json') {
    return {
      data: new Blob([JSON.stringify(items, null, 2)], { type: 'application/json' }),
    }
  }
  const header = 'id,created_at,request_method,request_path,response_status,latency_ms,matched_rule,client_ip'
  const lines = items.map((row) =>
    [
      row.id,
      row.created_at,
      row.request_method,
      JSON.stringify(row.request_path || ''),
      row.response_status,
      row.latency_ms,
      JSON.stringify(row.matched_rule || ''),
      JSON.stringify(row.client_ip || ''),
    ].join(','),
  )
  return {
    data: new Blob([[header, ...lines].join('\n')], { type: 'text/csv;charset=utf-8' }),
  }
}

export async function clearLogs(
  projectId: string,
  _params?: LogFilter,
  _ids?: string[],
): Promise<AxiosResponse<{ deleted: number; deleted_count?: number }>> {
  const res = await api.delete<{ deleted_count: number }>(`/api/projects/${projectId}/logs`)
  const count = res.data?.deleted_count ?? 0
  return { ...res, data: { deleted: count, deleted_count: count } }
}

export interface LogStatsSummary {
  total: number
  matched: number
  unmatched: number
  errors: number
  error_rate: number
  qps: number
  avg_ms?: number | null
  p50_ms?: number | null
  p95_ms?: number | null
  p99_ms?: number | null
}

export interface LogStatsPoint {
  bucket: string
  total: number
  errors: number
  unmatched: number
  avg_ms?: number | null
}

export interface LogStatusCount {
  status: number
  count: number
}

export interface LogUnmatchedPath {
  path: string
  count: number
}

export interface LogSlowApi {
  api_id: string
  api_name?: string | null
  method?: string | null
  path?: string | null
  count: number
  avg_ms?: number | null
  max_ms?: number | null
}

export interface LogNeverHitStub {
  id: string
  name: string
  api_id: string
  api_name?: string | null
  method?: string | null
  path?: string | null
}

export interface LogStatsResponse {
  since: string
  until: string
  bucket: 'hour' | 'day'
  summary: LogStatsSummary
  timeline: LogStatsPoint[]
  status_codes: LogStatusCount[]
  top_unmatched: LogUnmatchedPath[]
  top_slow: LogSlowApi[]
  never_hit_stubs: LogNeverHitStub[]
}

export function getLogStats(
  projectId: string,
  params: { since?: string; until?: string; bucket?: 'hour' | 'day' },
) {
  return api.get<LogStatsResponse>(`/api/projects/${projectId}/logs/stats`, {
    params,
  })
}

export function logToExample(
  projectId: string,
  logId: string,
  confirmRaw = false,
) {
  return api.post(
    `/api/projects/${projectId}/logs/${logId}/to-example`,
    { confirm_raw: confirmRaw },
    { silent: true },
  )
}

export interface LastRequestContext {
  log_id: string
  created_at: string
  request_method: string | null
  request_path: string | null
  request_headers: Record<string, unknown> | null
  request_query: Record<string, unknown> | null
  request_body: string | null
  client_ip: string | null
}

const LAST_REQ_PREFETCH_TTL_MS = 3000
const _lastReqPrefetch = new Map<
  string,
  { ts: number; promise: Promise<AxiosResponse<LastRequestContext | null>> }
>()

async function _fetchLastRequestContext(
  projectId: string,
  apiId: string,
): Promise<AxiosResponse<LastRequestContext | null>> {
  const listRes = await api.get<PaginatedLogs>(`/api/projects/${projectId}/logs`, {
    params: { api_id: apiId, page: 1, page_size: 1 },
    timeout: 5000,
    silent: true,
  })
  const latest = listRes.data?.items?.[0]
  if (!latest) {
    return { ...listRes, data: null }
  }
  try {
    const detailRes = await getLogDetail(projectId, latest.id)
    const d = detailRes.data
    return {
      ...detailRes,
      data: {
        log_id: d.id,
        created_at: d.created_at,
        request_method: d.request_method ?? null,
        request_path: d.request_path ?? null,
        request_headers: d.request_headers ?? null,
        request_query: d.request_query ?? null,
        request_body: d.request_body ?? null,
        client_ip: d.client_ip ?? null,
      },
    }
  } catch {
    return { ...listRes, data: null }
  }
}

export function prefetchLastRequestContext(projectId: string, apiId: string): void {
  if (!projectId || !apiId) return
  const key = `${projectId}:${apiId}`
  const now = Date.now()
  const existing = _lastReqPrefetch.get(key)
  if (existing && now - existing.ts <= LAST_REQ_PREFETCH_TTL_MS) return
  const p = _fetchLastRequestContext(projectId, apiId).catch((err) => {
    if (_lastReqPrefetch.get(key)?.promise === p) _lastReqPrefetch.delete(key)
    throw err
  })
  void p.catch(() => {})
  _lastReqPrefetch.set(key, { ts: now, promise: p })
}

export function clearLastRequestPrefetch(): void {
  _lastReqPrefetch.clear()
}

export function getLastRequestContext(projectId: string, apiId: string) {
  const key = `${projectId}:${apiId}`
  const existing = _lastReqPrefetch.get(key)
  if (existing) {
    _lastReqPrefetch.delete(key)
    if (Date.now() - existing.ts <= LAST_REQ_PREFETCH_TTL_MS) {
      return existing.promise
    }
  }
  return _fetchLastRequestContext(projectId, apiId)
}
