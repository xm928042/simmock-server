/**
 * ApiExample（响应样本）接口。
 */
import type { AxiosRequestConfig, AxiosResponse } from 'axios'
import api from './client'
import { i18n } from '../locales/index.ts'

export interface SseEventSpec {
  event: string
  id?: string | null
  delay_ms: number
  data: string
}

export type WsFrameType = 'text' | 'binary'

export interface WsFrameSpec {
  frame_type: WsFrameType
  payload: string
}

export interface WsOnMessageRule {
  match_operator: string
  match_value: string
  reply_delay_ms: number
  replies: WsFrameSpec[]
}

export interface WsIntervalPushSpec {
  enabled: boolean
  interval_ms: number
  frame_type?: WsFrameType
  payload: string
}

export interface WsRulesSpec {
  on_connect: WsFrameSpec[]
  on_message: WsOnMessageRule[]
  interval_push?: WsIntervalPushSpec | null
}

export interface ApiExample {
  id: string
  api_id: string
  name: string
  match_headers?: Record<string, string | { operator: string; value: string; caseInsensitive?: boolean }> | null
  match_query?: Record<string, string | { operator: string; value: string; caseInsensitive?: boolean }> | null
  match_body?: Record<string, { operator: string; value: string; caseInsensitive?: boolean } | string> | null
  /** 路由模式：all=全部条件同时满足（默认），any=任一条件满足 */
  match_mode?: 'all' | 'any' | null
  /** 路径参数匹配条件 */
  match_path_params?: Record<string, string | { operator: string; value: string; caseInsensitive?: boolean }> | null
  pre_steps?: { op_id: string; required?: boolean; fallback?: Record<string, unknown> }[] | null
  status_code: number
  response_headers?: Record<string, string> | null
  response_body?: string | null
  response_format?: 'json' | 'xml' | 'html' | 'text' | 'asset' | null
  asset_delivery?: 'inline' | 'attachment' | null
  sse_events?: SseEventSpec[] | null
  ws_rules?: WsRulesSpec | null
  is_recorded?: boolean
  response_delay: number
  delay_strategy?: 'none' | 'fixed' | 'random_max' | 'random_range' | 'weak_network'
  delay_min?: number | null
  delay_max?: number | null
  is_default: boolean
  sort_order?: number
  version_no?: number
  created_at?: string
}

export async function listExamples(
  projectId: string,
  apiId: string,
  config?: AxiosRequestConfig,
): Promise<AxiosResponse<ApiExample[]>> {
  const res = await api.get<{ items: ApiExample[] }>(
    `/api/projects/${projectId}/apis/${apiId}/examples`,
    config,
  )
  return { ...res, data: res.data?.items ?? [] }
}

export async function getExample(
  projectId: string,
  apiId: string,
  exampleId: string,
  config?: AxiosRequestConfig,
): Promise<AxiosResponse<ApiExample>> {
  const res = await api.get<{ example: ApiExample }>(
    `/api/projects/${projectId}/apis/${apiId}/examples/${exampleId}`,
    config,
  )
  return { ...res, data: res.data.example }
}

export async function createExample(
  projectId: string,
  apiId: string,
  payload: Partial<ApiExample>,
): Promise<AxiosResponse<ApiExample>> {
  const body = {
    ...payload,
    name: payload.name?.trim() || 'Default Response',
  }
  const res = await api.post<{ example: ApiExample }>(
    `/api/projects/${projectId}/apis/${apiId}/examples`,
    body,
  )
  return { ...res, data: res.data.example }
}

export async function updateExample(
  projectId: string,
  apiId: string,
  exampleId: string,
  payload: Partial<ApiExample>,
  source?: 'manual' | 'ai_apply',
  ifMatch?: number | null,
): Promise<AxiosResponse<ApiExample>> {
  const config: AxiosRequestConfig = {}
  if (source) config.params = { source }
  if (ifMatch != null) config.headers = { 'If-Match': `"${ifMatch}"` }
  const body = ifMatch != null ? { ...payload, expected_version_no: ifMatch } : payload
  const res = await api.patch<{ example: ApiExample }>(
    `/api/projects/${projectId}/apis/${apiId}/examples/${exampleId}`,
    body,
    Object.keys(config).length ? config : undefined,
  )
  return { ...res, data: res.data.example }
}

export function deleteExample(projectId: string, apiId: string, exampleId: string) {
  return api.delete<{ deleted: boolean; id: string }>(
    `/api/projects/${projectId}/apis/${apiId}/examples/${exampleId}`,
  )
}

/** 克隆一个 example（is_default 强制 false）。 */
export async function cloneExample(
  projectId: string,
  apiId: string,
  exampleId: string,
): Promise<AxiosResponse<ApiExample>> {
  const srcRes = await getExample(projectId, apiId, exampleId)
  const src = srcRes.data
  return createExample(projectId, apiId, {
    name: i18n.global.t('common.copy.clonedName', { name: src.name }),
    match_headers: src.match_headers ?? {},
    match_query: src.match_query ?? {},
    match_body: src.match_body ?? {},
    match_mode: src.match_mode ?? 'all',
    match_path_params: src.match_path_params ?? {},
    pre_steps: src.pre_steps ?? [],
    status_code: src.status_code,
    response_headers: src.response_headers ?? {},
    response_body: src.response_body ?? '',
    response_format: src.response_format ?? 'json',
    asset_delivery: src.asset_delivery ?? null,
    sse_events: src.sse_events ?? null,
    ws_rules: src.ws_rules ?? null,
    response_delay: src.response_delay ?? 0,
    delay_strategy: src.delay_strategy ?? 'none',
    delay_min: src.delay_min ?? null,
    delay_max: src.delay_max ?? null,
    is_default: false,
    sort_order: (src.sort_order ?? 0) + 1,
  })
}

export interface MatchTestRequest {
  method?: string
  headers: Record<string, string>
  query: Record<string, string>
  body?: string | null
  path?: string | null
  body_format?: 'none' | 'raw' | 'urlencoded' | 'form_data' | null
  body_rows?: { key: string; value: string; enabled?: boolean; type?: string }[] | null
}

export interface MatchCandidate {
  example_id: string
  example_name: string
  is_default: boolean
  score: number[] | null
  selected: boolean
}

export interface MatchConditionResult {
  group: string
  key: string
  operator: string
  raw: string
  rendered: string | null
  actual: string | null
  ok: boolean
  error: string | null
  missing: string[]
}

export interface MatchTestResult {
  matches: boolean
  would_be_selected: boolean
  selected_example_id: string | null
  selected_example_name: string | null
  reason: string
  candidates: MatchCandidate[]
  candidates_truncated: boolean
  conditions: MatchConditionResult[]
}

export function matchTestExample(
  projectId: string,
  apiId: string,
  exampleId: string,
  body: MatchTestRequest,
) {
  return api.post<MatchTestResult>(
    `/api/projects/${projectId}/apis/${apiId}/examples/${exampleId}/match-test`,
    body,
  )
}

export async function reorderExamples(
  projectId: string,
  apiId: string,
  items: { id: string; sort_order: number }[],
) {
  await Promise.all(
    items.map((item) =>
      api.patch(`/api/projects/${projectId}/apis/${apiId}/examples/${item.id}`, {
        sort_order: item.sort_order,
      }),
    ),
  )
  return { data: { ok: true } }
}

export async function batchDeleteExamples(
  projectId: string,
  apiId: string,
  ids: string[],
) {
  await Promise.all(ids.map((id) => deleteExample(projectId, apiId, id)))
  return { data: { ok: true } }
}

// ---------------------------------------------------------------------------
// 历史版本：查看 / Diff / 回滚
// ---------------------------------------------------------------------------

export interface ExampleVersionMeta {
  id: string
  example_id: string
  version_no: number
  source: string
  created_by: string | null
  created_by_name?: string | null
  display_name?: string | null
  created_at: string
  body_chars: number
  status_code: number | null
  name: string | null
  snapshot?: Record<string, unknown>
}

export interface ExampleVersionDetail extends ExampleVersionMeta {
  snapshot: Record<string, unknown>
}

interface BackendVersionRecord {
  id: string
  example_id: string
  version_no: number
  snapshot: Record<string, unknown>
  source: string
  created_by: string | null
  created_at: string
}

function normalizeVersionRecord(raw: BackendVersionRecord): ExampleVersionDetail {
  const snap = raw.snapshot || {}
  const body = typeof snap.response_body === 'string' ? snap.response_body : ''
  return {
    id: raw.id,
    example_id: raw.example_id,
    version_no: raw.version_no,
    source: raw.source,
    created_by: raw.created_by,
    created_by_name: null,
    display_name: null,
    created_at: raw.created_at,
    body_chars: body.length,
    status_code: typeof snap.status_code === 'number' ? snap.status_code : null,
    name: typeof snap.name === 'string' ? snap.name : null,
    snapshot: snap,
  }
}

export async function listExampleVersions(
  projectId: string,
  apiId: string,
  exampleId: string,
): Promise<AxiosResponse<ExampleVersionDetail[]>> {
  const res = await api.get<{ items: BackendVersionRecord[] }>(
    `/api/projects/${projectId}/apis/${apiId}/examples/${exampleId}/versions`,
  )
  return {
    ...res,
    data: (res.data?.items ?? []).map(normalizeVersionRecord),
  }
}

export async function getExampleVersion(
  projectId: string,
  apiId: string,
  exampleId: string,
  versionNo: number,
): Promise<{ data: ExampleVersionDetail }> {
  const listRes = await listExampleVersions(projectId, apiId, exampleId)
  const found = listRes.data.find((v) => v.version_no === versionNo)
  if (!found) {
    throw new Error(`Version ${versionNo} not found`)
  }
  return { data: found }
}

export interface ExampleVersionDiff {
  example_id: string
  base_no: number
  target_no: number
  changes: Array<{ field: string; base: unknown; target: unknown }>
}

export async function diffExampleVersions(
  projectId: string,
  apiId: string,
  exampleId: string,
  baseNo: number,
  targetNo: number,
): Promise<{ data: ExampleVersionDiff }> {
  const listRes = await listExampleVersions(projectId, apiId, exampleId)
  const base = listRes.data.find((v) => v.version_no === baseNo)?.snapshot ?? {}
  const target = listRes.data.find((v) => v.version_no === targetNo)?.snapshot ?? {}
  const keys = new Set([...Object.keys(base), ...Object.keys(target)])
  const changes: Array<{ field: string; base: unknown; target: unknown }> = []
  for (const field of keys) {
    const bVal = base[field]
    const tVal = target[field]
    if (JSON.stringify(bVal) !== JSON.stringify(tVal)) {
      changes.push({ field, base: bVal, target: tVal })
    }
  }
  return {
    data: {
      example_id: exampleId,
      base_no: baseNo,
      target_no: targetNo,
      changes,
    },
  }
}

export async function rollbackExample(
  projectId: string,
  apiId: string,
  exampleId: string,
  versionNo: number,
): Promise<AxiosResponse<ApiExample>> {
  const res = await api.post<{ example: ApiExample }>(
    `/api/projects/${projectId}/apis/${apiId}/examples/${exampleId}/versions/${versionNo}/rollback`,
  )
  return { ...res, data: res.data.example }
}
