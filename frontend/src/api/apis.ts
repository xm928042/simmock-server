/**
 * API（接口）相关请求。
 *
 * 一个 Project 下挂 N 个 Api，按 directory_id (UUID | null) 归到目录；
 * directory_id=null 表示挂在根目录下。
 */
import type { AxiosRequestConfig, AxiosResponse } from 'axios'
import api from './client'
import type { ApiExample } from './examples'
import { i18n } from '../locales/index.ts'

export type ApiProtocol = 'http' | 'graphql' | 'sse' | 'websocket' | 'grpc'
export type GrpcCallType = 'unary' | 'server_streaming' | 'client_streaming' | 'bidi_streaming'

export interface GrpcMethodSpec {
  proto_asset_key: string
  service: string
  method_name: string
  call_type: GrpcCallType
  use_reflection?: boolean
}

export type MatchType = 'exact' | 'template' | 'contains' | 'regex'
export type HttpMethod =
  | 'GET'
  | 'POST'
  | 'PUT'
  | 'DELETE'
  | 'PATCH'
  | 'HEAD'
  | 'OPTIONS'

export type ScenarioStepKind = 'api_call' | 'bank_op' | 'set_var' | 'delay'

/**
 * Canonical `ScenarioStepSpec` shape aligned with `simmock-core` and Rust backend.
 * Legacy `op_id` is retained optional solely for read-side compatibility when resolving
 * older step payloads; editors emit `operation_key` + `operation_set_slug`.
 */
export interface ApiStep {
  id: string
  kind: ScenarioStepKind
  operation_key?: string
  operation_set_slug?: string
  var_name?: string
  value?: unknown
  target_set_slug?: string
  delay_ms?: number
  override_body?: unknown
  api_key?: string
  extract?: unknown[]
  assertions?: unknown[]
  /** Optional legacy reference field */
  op_id?: string
  required?: boolean
  fallback?: Record<string, unknown> | null
  /** 本步超时（毫秒）：缺省 10000，后端区间 100~30000 */
  timeout_ms?: number
}

export interface ApiItem {
  id: string
  project_id: string
  directory_id: string | null
  protocol?: ApiProtocol | string
  method: HttpMethod
  path: string
  match_type: MatchType
  priority: number
  sort_order?: number
  name?: string | null
  description?: string | null
  pre_steps?: ApiStep[] | null
  post_steps?: ApiStep[] | null
  grpc_spec?: GrpcMethodSpec | null
  assertions?: unknown[] | null
  created_at?: string
  updated_at?: string
}

export interface ApiListResponse {
  items: ApiItem[]
  total: number
  page: number
  page_size: number
}

/**
 * 列出某项目下的接口。`pageSize` 默认走后端默认（20/页）。
 * 需要全量时显式传 `pageSize = 200`。
 */
export function listApis(projectId: string, pageSize?: number) {
  return api.get<ApiListResponse>(`/api/projects/${projectId}/apis`, {
    params: { page_size: pageSize },
  })
}

function pathsPotentiallyShadow(
  aPath: string,
  aType: string,
  bPath: string,
  bType: string,
): boolean {
  if (!aPath || !bPath) return false
  if (aType === 'exact' && bType === 'exact') return aPath === bPath
  if (aType === 'contains') return bPath.includes(aPath) || aPath.includes(bPath)
  if (aType === 'regex') {
    try {
      return new RegExp(aPath).test(bPath)
    } catch {
      return false
    }
  }
  return aPath === bPath || bPath.includes(aPath)
}

/**
 * 切到 contains/regex 前的覆盖预览（客户端扫描项目接口清单）。
 */
export async function shadowPreview(
  projectId: string,
  method: string,
  excludeApiId?: string,
  path?: string,
  matchType?: string,
): Promise<{ data: ApiItem[]; truncated: boolean }> {
  const res = await listApis(projectId, 200)
  const items = res.data?.items ?? []
  const targetMethod = (method || 'GET').toUpperCase()
  const targetPath = path ?? ''
  const targetType = matchType ?? 'exact'
  const matches = items.filter((item) => {
    if (excludeApiId && item.id === excludeApiId) return false
    if ((item.method || '').toUpperCase() !== targetMethod) return false
    return pathsPotentiallyShadow(targetPath, targetType, item.path, item.match_type)
  })
  return {
    data: matches,
    truncated: (res.data?.total ?? items.length) > items.length,
  }
}

/* 接口下各模板近 7 天命中数。 */
export async function getExampleHits(
  projectId: string,
  apiId: string,
  days = 7,
  config?: AxiosRequestConfig,
): Promise<AxiosResponse<Record<string, number>>> {
  const res = await api.get<{ hits: Record<string, number> }>(
    `/api/projects/${projectId}/apis/${apiId}/example-hits`,
    {
      ...config,
      params: { days },
    },
  )
  return { ...res, data: res.data?.hits ?? {} }
}

/**
 * 单个接口详情。
 * options.silent=true 时不让 axios 拦截器弹默认错误提示。
 */
export async function getApi(
  projectId: string,
  apiId: string,
  options?: { silent?: boolean; signal?: AbortSignal },
): Promise<AxiosResponse<ApiItem> & { examples?: ApiExample[] }> {
  const res = await api.get<{ api: ApiItem; examples?: ApiExample[] }>(
    `/api/projects/${projectId}/apis/${apiId}`,
    {
      silent: options?.silent,
      signal: options?.signal,
    },
  )
  return {
    ...res,
    data: res.data.api,
    examples: res.data.examples,
  }
}

/** 新建接口。directory_id 为 null 或省略表示根目录。 */
export async function createApi(
  projectId: string,
  payload: Partial<ApiItem> & Pick<ApiItem, 'method' | 'path'>,
): Promise<AxiosResponse<ApiItem>> {
  const body = {
    ...payload,
    directory_id: payload.directory_id || null,
    name: payload.name?.trim() || `${payload.method} ${payload.path}`,
  }
  const res = await api.post<{ api: ApiItem }>(`/api/projects/${projectId}/apis`, body)
  return { ...res, data: res.data.api }
}

/** 修改接口。 */
export async function updateApi(
  projectId: string,
  apiId: string,
  payload: Partial<ApiItem>,
): Promise<AxiosResponse<ApiItem>> {
  const body = {
    ...payload,
    ...(payload.directory_id === '' ? { directory_id: null } : {}),
  }
  const res = await api.patch<{ api: ApiItem }>(
    `/api/projects/${projectId}/apis/${apiId}`,
    body,
  )
  return { ...res, data: res.data.api }
}

/** 删除接口（连带 example）。 */
export function deleteApi(projectId: string, apiId: string) {
  return api.delete<{ deleted: boolean; id: string }>(
    `/api/projects/${projectId}/apis/${apiId}`,
  )
}

/**
 * 克隆一个接口，连带其下所有 example（基于项目接口与示例 CRUD 组合实现）。
 */
export async function cloneApi(
  projectId: string,
  apiId: string,
): Promise<AxiosResponse<ApiItem>> {
  const srcRes = await api.get<{ api: ApiItem; examples?: ApiExample[] }>(
    `/api/projects/${projectId}/apis/${apiId}`,
  )
  const src = srcRes.data.api
  const createdRes = await createApi(projectId, {
    directory_id: src.directory_id ?? null,
    protocol: src.protocol,
    method: src.method,
    path: src.path,
    match_type: src.match_type,
    priority: src.priority,
    sort_order: (src.sort_order ?? 0) + 1,
    name: i18n.global.t('common.copy.clonedName', { name: src.name || src.path }),
    description: src.description ?? undefined,
    pre_steps: src.pre_steps ?? undefined,
    post_steps: src.post_steps ?? undefined,
    grpc_spec: src.grpc_spec ?? undefined,
    assertions: src.assertions ?? undefined,
  })
  const clonedApi = createdRes.data
  for (const ex of srcRes.data.examples ?? []) {
    await api.post(`/api/projects/${projectId}/apis/${clonedApi.id}/examples`, {
      name: ex.name,
      match_headers: ex.match_headers ?? {},
      match_query: ex.match_query ?? {},
      match_body: ex.match_body ?? {},
      match_mode: ex.match_mode ?? 'all',
      match_path_params: ex.match_path_params ?? {},
      pre_steps: ex.pre_steps ?? [],
      status_code: ex.status_code,
      response_headers: ex.response_headers ?? {},
      response_body: ex.response_body ?? '',
      response_format: ex.response_format ?? 'json',
      asset_delivery: ex.asset_delivery ?? null,
      sse_events: ex.sse_events ?? null,
      ws_rules: ex.ws_rules ?? null,
      response_delay: ex.response_delay ?? 0,
      delay_strategy: ex.delay_strategy ?? 'none',
      delay_min: ex.delay_min ?? null,
      delay_max: ex.delay_max ?? null,
      is_default: ex.is_default,
      sort_order: ex.sort_order ?? 0,
    })
  }
  return createdRes
}

export async function batchDelete(
  projectId: string,
  payload: { api_ids: string[]; directory_ids: string[] },
) {
  await Promise.all([
    ...payload.api_ids.map((id) => deleteApi(projectId, id)),
    ...payload.directory_ids.map((id) =>
      api.delete(`/api/projects/${projectId}/directories/${id}`),
    ),
  ])
  return { data: { ok: true } }
}

export async function reorderTree(
  projectId: string,
  payload: { items: { type: string; id: string; sort_order: number; parent_id: string | null }[] },
) {
  await Promise.all(
    payload.items.map((item) => {
      if (item.type === 'directory' || item.type === 'dir') {
        return api.patch(`/api/projects/${projectId}/directories/${item.id}`, {
          sort_order: item.sort_order,
          parent_id: item.parent_id || null,
        })
      }
      return api.patch(`/api/projects/${projectId}/apis/${item.id}`, {
        sort_order: item.sort_order,
        directory_id: item.parent_id || null,
      })
    }),
  )
  return { data: { ok: true } }
}

export async function batchMoveApis(
  projectId: string,
  payload: { api_ids: string[]; target_directory_id: string | null },
  options?: { silent?: boolean },
) {
  await Promise.all(
    payload.api_ids.map((id) =>
      api.patch(
        `/api/projects/${projectId}/apis/${id}`,
        { directory_id: payload.target_directory_id || null },
        { silent: options?.silent },
      ),
    ),
  )
  return { data: { ok: true } }
}
