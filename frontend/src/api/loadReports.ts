/**
 * 压测报告归档与无损趋势聚合接口封装（无版本路径）。
 */
import type { AxiosRequestConfig } from 'axios'
import api from './client'
import type { SlaOperator } from './scenarios'

export type LoadReportSource = 'desktop' | 'cli' | 'server' | 'worker'

export interface LatencySummaryMs {
  min: number
  avg: number
  p50: number
  p90: number
  p95: number
  p99: number
  p999: number
  max: number
}

export interface LoadReportSummary {
  total_requests: number
  success_requests: number
  failed_requests: number
  avg_rps: number
  peak_rps: number
  latency_ms: LatencySummaryMs
  error_breakdown?: Record<string, number>
}

export interface SlaResultEntry {
  metric: string
  operator: SlaOperator
  threshold: number
  actual: number
  passed: boolean
}

export interface LoadTimeseriesPoint {
  second: number
  rps: number
  active_vus: number
  errors: number
  p99_ms: number
}

export interface LoadReportEnvelope {
  format: string
  report_id: string
  project_code: string
  plan_id: string
  scenario_id: string
  source: LoadReportSource
  started_at: string
  ended_at: string
  summary: LoadReportSummary
  sla_passed: boolean
  sla_results?: SlaResultEntry[]
  timeseries_1s?: LoadTimeseriesPoint[]
  hdr_histogram_b64?: string | null
}

export interface LoadReportSummaryDto {
  id: string
  project_id: string
  plan_id: string | null
  plan_key: string | null
  scenario_id: string | null
  scenario_key: string | null
  report_key: string
  source: LoadReportSource
  started_at: string
  ended_at: string
  summary: LoadReportSummary
  sla_passed: boolean
  sla_results: SlaResultEntry[]
  has_hdr_histogram: boolean
  created_by: string | null
  created_at: string
}

export interface LoadReportDetailDto extends LoadReportSummaryDto {
  timeseries_1s: LoadTimeseriesPoint[]
  hdr_histogram_b64: string | null
}

export interface LoadReportListResponse {
  items: LoadReportSummaryDto[]
  total: number
  page: number
  page_size: number
}

export interface LoadReportTrendPoint {
  id: string
  report_key: string
  plan_id: string | null
  plan_key: string | null
  scenario_id: string | null
  scenario_key: string | null
  source: LoadReportSource
  started_at: string
  ended_at: string
  total_requests: number
  success_requests: number
  failed_requests: number
  error_rate: number
  avg_rps: number
  peak_rps: number
  latency_ms: LatencySummaryMs
  sla_passed: boolean
}

export interface LoadReportTrendsSummary {
  total_reports: number
  passed_reports: number
  pass_rate: number
  merged_latency_ms: LatencySummaryMs | null
}

export interface LoadReportTrendsResponse {
  points: LoadReportTrendPoint[]
  summary: LoadReportTrendsSummary
}

function projectBase(projectRef: string | number): string {
  return `/api/projects/${encodeURIComponent(String(projectRef))}`
}

export function listLoadReports(
  projectRef: string | number,
  params?: {
    page?: number
    page_size?: number
    plan_id?: string
    scenario_id?: string
    source?: LoadReportSource
    sla_passed?: boolean
  },
  config?: AxiosRequestConfig,
) {
  return api.get<LoadReportListResponse>(`${projectBase(projectRef)}/load-reports`, {
    ...config,
    params: params ? { ...params, ...(config?.params ?? {}) } : config?.params,
  })
}

export function getLoadReportTrends(
  projectRef: string | number,
  params?: {
    plan_id?: string
    scenario_id?: string
    source?: LoadReportSource
    limit?: number
  },
  config?: AxiosRequestConfig,
) {
  return api.get<LoadReportTrendsResponse>(
    `${projectBase(projectRef)}/load-reports/trends`,
    {
      ...config,
      params: params ? { ...params, ...(config?.params ?? {}) } : config?.params,
    },
  )
}

export function getLoadReport(
  projectRef: string | number,
  reportId: string,
  config?: AxiosRequestConfig,
) {
  return api.get<{ load_report: LoadReportDetailDto }>(
    `${projectBase(projectRef)}/load-reports/${encodeURIComponent(reportId)}`,
    config,
  )
}

export function deleteLoadReport(
  projectRef: string | number,
  reportId: string,
  config?: AxiosRequestConfig,
) {
  return api.delete<{ ok: boolean; deleted_load_report_id: string }>(
    `${projectBase(projectRef)}/load-reports/${encodeURIComponent(reportId)}`,
    config,
  )
}

export function pushLoadReport(
  projectRef: string | number,
  envelope: LoadReportEnvelope,
  config?: AxiosRequestConfig,
) {
  return api.post<{ load_report: LoadReportDetailDto }>(
    `${projectBase(projectRef)}/load-reports`,
    envelope,
    config,
  )
}
