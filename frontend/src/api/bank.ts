/**
 * 数据银行 API（数据源 / 操作资产 / 变量）。
 *
 * 与 Rust 后端 `routers/bank.rs` 契约严格对齐：
 * - UUID 字符串主键
 * - `DataSource`: 明文密码直传（TLS 下），映射 `has_secret` -> `has_password`、
 *   `managed_by_server || preset_id` -> `source: 'system' | 'project'`
 * - `BankOperation`: 后端 `http_call` ↔ 前端 `http_request`，并展开/收拢 `http_config`
 * - `BankVariable`: 后端 `api` ↔ 前端 `interface`
 */
import type { AxiosResponse } from 'axios'
import type { BodyFormRowWire } from '@/utils/httpBodyFormat'
import api from './client'
import { listApis } from './apis'

export type DbType = 'mysql' | 'postgres' | 'sqlite' | 'redis'

function makeSlugKey(prefix: string, name?: string | null): string {
  const base = (name || '')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '_')
    .replace(/^_+|_+$/g, '')
    .slice(0, 32)
  const suffix = Math.random().toString(36).slice(2, 8)
  return base ? `${base}_${suffix}` : `${prefix}_${suffix}`
}

export interface DataSource {
  id: string
  project_id?: string
  key?: string
  name: string
  scope?: string
  managed_by_server?: boolean
  db_type: DbType
  host: string
  port: number | null
  database_name: string
  username: string
  description?: string | null
  has_password: boolean
  has_secret?: boolean
  /** 来源：system=系统预设授权物化（只读），project=项目自建 */
  source: 'system' | 'project'
  preset_id?: string | null
  /** 系统行：预设是否启用 */
  preset_enabled?: boolean | null
  /** 系统行：预设是否已配置密码 */
  preset_has_password?: boolean | null
  is_enabled?: boolean
}

export interface DataSourcePayload {
  key?: string
  name: string
  db_type?: DbType
  host: string
  port?: number | null
  database_name: string
  username: string
  password?: string
  clear_secret?: boolean
  description?: string | null
  is_enabled?: boolean
}

interface BackendDataSource {
  id: string
  project_id: string
  key: string
  name: string
  scope: string
  managed_by_server: boolean
  db_type: DbType
  host: string
  port: number | null
  database_name: string
  username: string
  has_secret: boolean
  description: string
  preset_id: string | null
  is_enabled: boolean
}

function normalizeDataSource(raw: BackendDataSource): DataSource {
  const isSystem = Boolean(raw.managed_by_server || raw.preset_id)
  return {
    id: raw.id,
    project_id: raw.project_id,
    key: raw.key,
    name: raw.name,
    scope: raw.scope,
    managed_by_server: raw.managed_by_server,
    db_type: raw.db_type,
    host: raw.host,
    port: raw.port,
    database_name: raw.database_name,
    username: raw.username,
    description: raw.description,
    has_password: raw.has_secret,
    has_secret: raw.has_secret,
    source: isSystem ? 'system' : 'project',
    preset_id: raw.preset_id,
    preset_enabled: isSystem ? raw.is_enabled : null,
    preset_has_password: isSystem ? raw.has_secret : null,
    is_enabled: raw.is_enabled,
  }
}

export interface CaptureRule {
  var: string
  path?: string | null
  scope?: 'interface' | 'global'
  regex?: string | null
}

export interface BankOperation {
  id: string
  project_id?: string
  key?: string
  name: string
  op_type: 'db_query' | 'http_request' | 'redis_cmd'
  datasource_id?: string | null
  sql_text?: string | null
  redis_command?: string | null
  redis_args?: string[] | null
  http_method?: string | null
  http_url?: string | null
  http_headers?: Record<string, string> | null
  http_body?: string | null
  http_body_format?: 'none' | 'urlencoded' | 'raw' | 'form_data' | 'binary' | null
  http_raw_type?: 'json' | 'text' | 'xml' | null
  http_urlencoded?: BodyFormRowWire[] | null
  http_form_data?: BodyFormRowWire[] | null
  http_body_asset_id?: string | null
  capture_rules?: CaptureRule[] | null
  timeout_ms: number
  max_rows: number
  is_write: boolean
  description?: string | null
}

interface BackendBankOperation {
  id: string
  project_id: string
  key: string
  name: string
  op_type: string
  datasource_id?: string | null
  sql_text?: string | null
  redis_command?: string | null
  redis_args?: string[] | null
  http_config?: Record<string, unknown> | null
  capture_rules?: CaptureRule[] | null
  timeout_ms: number
  max_rows: number
  is_write: boolean
  description?: string | null
}

function normalizeBankOperation(raw: BackendBankOperation): BankOperation {
  const hc = (raw.http_config || {}) as Record<string, any>
  const opType = raw.op_type === 'http_call'
    ? 'http_request'
    : raw.op_type === 'redis_cmd'
      ? 'redis_cmd'
      : 'db_query'
  return {
    id: raw.id,
    project_id: raw.project_id,
    key: raw.key,
    name: raw.name,
    op_type: opType,
    datasource_id: raw.datasource_id ?? null,
    sql_text: raw.sql_text ?? null,
    redis_command: raw.redis_command ?? null,
    redis_args: raw.redis_args ?? null,
    http_method: hc.method ?? null,
    http_url: hc.url ?? null,
    http_headers: hc.headers ?? null,
    http_body: hc.body ?? null,
    http_body_format: hc.body_format ?? null,
    http_raw_type: hc.raw_type ?? null,
    http_urlencoded: hc.urlencoded ?? null,
    http_form_data: hc.form_data ?? null,
    http_body_asset_id: hc.body_asset_id ?? null,
    capture_rules: Array.isArray(raw.capture_rules) ? raw.capture_rules : [],
    timeout_ms: raw.timeout_ms,
    max_rows: raw.max_rows,
    is_write: raw.is_write,
    description: raw.description ?? null,
  }
}

function buildHttpConfig(payload: Partial<BankOperation>): Record<string, unknown> | undefined {
  const hasHttpFields = payload.http_method !== undefined
    || payload.http_url !== undefined
    || payload.http_headers !== undefined
    || payload.http_body !== undefined
    || payload.http_body_format !== undefined
    || payload.http_raw_type !== undefined
    || payload.http_urlencoded !== undefined
    || payload.http_form_data !== undefined
    || payload.http_body_asset_id !== undefined
  if (!hasHttpFields) return undefined
  return {
    method: payload.http_method || 'GET',
    url: payload.http_url || '',
    headers: payload.http_headers ?? {},
    body: payload.http_body ?? null,
    body_format: payload.http_body_format ?? null,
    raw_type: payload.http_raw_type ?? null,
    urlencoded: payload.http_urlencoded ?? null,
    form_data: payload.http_form_data ?? null,
    body_asset_id: payload.http_body_asset_id ?? null,
  }
}

function serializeOperationPayload(
  payload: Partial<BankOperation>,
  isCreate: boolean,
): Record<string, unknown> {
  const rawType = payload.op_type === 'http_request' ? 'http_call' : payload.op_type
  const httpConfig = buildHttpConfig(payload)
  const out: Record<string, unknown> = {}
  if (isCreate) {
    out.key = payload.key?.trim() || makeSlugKey('op', payload.name)
    out.name = payload.name || 'Untitled Operation'
    out.op_type = rawType || 'db_query'
  } else {
    if (payload.key !== undefined) out.key = payload.key
    if (payload.name !== undefined) out.name = payload.name
    if (rawType !== undefined) out.op_type = rawType
  }
  if (payload.datasource_id !== undefined) out.datasource_id = payload.datasource_id
  if (payload.sql_text !== undefined) out.sql_text = payload.sql_text
  if (payload.redis_command !== undefined) out.redis_command = payload.redis_command
  if (payload.redis_args !== undefined) out.redis_args = payload.redis_args
  if (httpConfig !== undefined) out.http_config = httpConfig
  if (payload.capture_rules !== undefined) out.capture_rules = payload.capture_rules ?? []
  if (payload.timeout_ms !== undefined) out.timeout_ms = payload.timeout_ms
  if (payload.max_rows !== undefined) out.max_rows = payload.max_rows
  if (payload.is_write !== undefined) out.is_write = payload.is_write
  if (payload.description !== undefined) out.description = payload.description ?? ''
  return out
}

export interface OperationRunResult {
  op_type: string
  result: unknown
  capture: Record<string, unknown>
  capture_skipped?: number
  written_vars?: Record<string, unknown>
  skipped_vars?: { name: string; reason: string }[]
  interface_written_vars?: Record<string, unknown>
  interface_skipped_vars?: { name: string; reason: string }[]
}

export interface BankVariable {
  id: string
  project_id?: string
  key?: string
  name: string
  value?: string | null
  scope: 'global' | 'interface'
  api_id?: string | null
  api_name?: string | null
  is_secret?: boolean
  has_secret?: boolean
  description?: string | null
  source?: string | null
  updated_at?: string | null
}

interface BackendBankVariable {
  id: string
  project_id: string
  key: string
  name: string
  scope: string
  api_id: string | null
  value: string | null
  is_secret: boolean
  has_secret: boolean
  source: string
  description: string
  updated_at: string
}

function normalizeVariable(raw: BackendBankVariable): BankVariable {
  return {
    id: raw.id,
    project_id: raw.project_id,
    key: raw.key,
    name: raw.name,
    value: raw.value,
    scope: raw.scope === 'api' || raw.scope === 'interface' ? 'interface' : 'global',
    api_id: raw.api_id ?? null,
    api_name: null,
    is_secret: raw.is_secret,
    has_secret: raw.has_secret,
    description: raw.description ?? null,
    source: raw.source ?? null,
    updated_at: raw.updated_at ?? null,
  }
}

// ---- 数据源 ----
export async function listDataSources(projectId: string): Promise<AxiosResponse<DataSource[]>> {
  const res = await api.get<{ items: BackendDataSource[] }>(
    `/api/projects/${projectId}/datasources`,
  )
  return {
    ...res,
    data: (res.data?.items ?? []).map(normalizeDataSource),
  }
}

export async function createDataSource(
  projectId: string,
  payload: DataSourcePayload,
): Promise<AxiosResponse<DataSource>> {
  const body = {
    key: payload.key?.trim() || makeSlugKey('ds', payload.name),
    name: payload.name,
    db_type: payload.db_type || 'postgres',
    host: payload.host,
    port: payload.port ?? null,
    database_name: payload.database_name,
    username: payload.username,
    password: payload.password,
    description: payload.description ?? '',
    is_enabled: payload.is_enabled ?? true,
  }
  const res = await api.post<{ datasource: BackendDataSource }>(
    `/api/projects/${projectId}/datasources`,
    body,
  )
  return { ...res, data: normalizeDataSource(res.data.datasource) }
}

export async function updateDataSource(
  projectId: string,
  id: string,
  payload: Partial<DataSourcePayload>,
): Promise<AxiosResponse<DataSource>> {
  const body = {
    key: payload.key,
    name: payload.name,
    db_type: payload.db_type,
    host: payload.host,
    port: payload.port,
    database_name: payload.database_name,
    username: payload.username,
    password: payload.password,
    clear_secret: payload.clear_secret,
    description: payload.description,
    is_enabled: payload.is_enabled,
  }
  const res = await api.patch<{ datasource: BackendDataSource }>(
    `/api/projects/${projectId}/datasources/${id}`,
    body,
  )
  return { ...res, data: normalizeDataSource(res.data.datasource) }
}

export function deleteDataSource(projectId: string, id: string) {
  return api.delete(`/api/projects/${projectId}/datasources/${id}`)
}

export function testDataSource(projectId: string, id: string) {
  return api.post<{ ok: boolean; detail: unknown }>(
    `/api/projects/${projectId}/datasources/${id}/test`,
  )
}

// ---- 操作资产 ----
export interface OperationList {
  items: BankOperation[]
  total: number
}

export interface OperationListQuery {
  page?: number
  pageSize?: number
  keyword?: string
  opType?: 'db_query' | 'http_request' | 'redis_cmd'
}

export async function listOperations(
  projectId: string,
  query: OperationListQuery = {},
): Promise<AxiosResponse<OperationList>> {
  const { page = 1, pageSize = PAGE_SIZE, keyword, opType } = query
  const res = await api.get<{ items: BackendBankOperation[] }>(
    `/api/projects/${projectId}/bank-operations`,
  )
  let items = (res.data?.items ?? []).map(normalizeBankOperation)
  if (opType) {
    items = items.filter((op) => op.op_type === opType)
  }
  const kw = (keyword || '').trim().toLowerCase()
  if (kw) {
    items = items.filter((op) =>
      [op.name, op.sql_text, op.http_url, op.description]
        .filter(Boolean)
        .some((s) => String(s).toLowerCase().includes(kw)),
    )
  }
  const total = items.length
  const start = Math.max(0, (page - 1) * pageSize)
  const paged = items.slice(start, start + pageSize)
  return {
    ...res,
    data: { items: paged, total },
  }
}

export async function createOperation(
  projectId: string,
  payload: Partial<BankOperation>,
): Promise<AxiosResponse<BankOperation>> {
  const res = await api.post<{ operation: BackendBankOperation }>(
    `/api/projects/${projectId}/bank-operations`,
    serializeOperationPayload(payload, true),
  )
  return { ...res, data: normalizeBankOperation(res.data.operation) }
}

export async function updateOperation(
  projectId: string,
  id: string,
  payload: Partial<BankOperation>,
): Promise<AxiosResponse<BankOperation>> {
  const res = await api.patch<{ operation: BackendBankOperation }>(
    `/api/projects/${projectId}/bank-operations/${id}`,
    serializeOperationPayload(payload, false),
  )
  return { ...res, data: normalizeBankOperation(res.data.operation) }
}

export async function getOperation(
  projectId: string,
  id: string,
): Promise<AxiosResponse<BankOperation>> {
  const res = await api.get<{ operation: BackendBankOperation }>(
    `/api/projects/${projectId}/bank-operations/${id}`,
  )
  return { ...res, data: normalizeBankOperation(res.data.operation) }
}

export function deleteOperation(projectId: string, id: string) {
  return api.delete(`/api/projects/${projectId}/bank-operations/${id}`)
}

export function runOperation(
  projectId: string,
  id: string,
  options?: {
    request_ctx?: Record<string, unknown> | null
    write_project_vars?: boolean
    api_id?: string | null
    /** 只写这一行的变量（行内「立即写入」）；不传 = 按勾选批量写。 */
    target_var?: string
    /** 目标变量的作用域；与 target_var 配套，避免同名跨作用域歧义。 */
    target_scope?: 'global' | 'interface'
    variables?: Record<string, unknown>
    params?: unknown[]
  },
) {
  const body: Record<string, unknown> = {}
  if (options?.variables) body.variables = options.variables
  if (options?.params) body.params = options.params
  if (options?.request_ctx) body.request_ctx = options.request_ctx
  if (options?.write_project_vars) body.write_project_vars = true
  if (options?.api_id) body.api_id = options.api_id
  if (options?.target_var) body.target_var = options.target_var
  if (options?.target_scope) body.target_scope = options.target_scope
  return api.post<OperationRunResult>(
    `/api/projects/${projectId}/bank-operations/${id}/execute`,
    Object.keys(body).length ? body : {},
  )
}

export async function countBankOperation(
  _projectId: string,
  _opId: string,
  _requestCtx?: Record<string, unknown> | null,
  _apiId?: string | null,
) {
  return { data: { count: 0 } }
}

export function testJsonPath(
  projectId: string,
  sample: string,
  path: string,
  regex?: string,
) {
  return api.post<{ values: unknown[] }>(
    `/api/projects/${projectId}/bank-jsonpath-test`,
    { sample, path, ...(regex ? { regex } : {}) },
  )
}

export interface OperationPreviewPayload {
  op_type: 'db_query' | 'http_request' | 'redis_cmd'
  datasource_id?: string | null
  sql_text?: string | null
  http_method?: string | null
  http_url?: string | null
  http_headers?: Record<string, string> | null
  http_body?: string | null
  http_body_format?: 'none' | 'urlencoded' | 'raw' | 'form_data' | 'binary' | null
  http_raw_type?: 'json' | 'text' | 'xml' | null
  http_urlencoded?: BodyFormRowWire[] | null
  http_form_data?: BodyFormRowWire[] | null
  http_body_asset_id?: string | null
  capture_rules?: CaptureRule[] | null
  timeout_ms: number
  max_rows: number
  is_write: boolean
  confirm_write?: boolean
  confirm_token?: string | null
  request_ctx?: Record<string, unknown> | null
  api_id?: string | null
  op_name?: string | null
}

export interface OperationPreviewResult {
  op_type: string
  result: unknown
  capture: Record<string, unknown>
  capture_skipped?: number
  need_confirm?: boolean
  affected_rows?: number | null
  count_unavailable?: boolean
  confirm_token?: string | null
}

export function previewOperation(projectId: string, payload: OperationPreviewPayload) {
  const wirePayload = {
    ...payload,
    op_type: payload.op_type === 'http_request' ? 'http_call' : payload.op_type,
  }
  return api.post<OperationPreviewResult>(
    `/api/projects/${projectId}/bank-operations/preview`,
    wirePayload,
    { silent: true },
  )
}

export interface BankUsage {
  operations: { op_id: string; used_by: { api_id: string; example_id: string; name: string }[] }[]
  variables: { name: string; used_by_count: number }[]
}

export async function getBankUsage(projectId: string): Promise<{ data: BankUsage }> {
  try {
    const apisRes = await listApis(projectId, 200)
    const opUsageMap = new Map<string, { api_id: string; example_id: string; name: string }[]>()
    for (const item of apisRes.data?.items ?? []) {
      for (const step of [...(item.pre_steps ?? []), ...(item.post_steps ?? [])]) {
        if (!step?.op_id) continue
        const list = opUsageMap.get(step.op_id) ?? []
        list.push({
          api_id: item.id,
          example_id: '',
          name: item.name || item.path,
        })
        opUsageMap.set(step.op_id, list)
      }
    }
    return {
      data: {
        operations: Array.from(opUsageMap.entries()).map(([op_id, used_by]) => ({
          op_id,
          used_by,
        })),
        variables: [],
      },
    }
  } catch {
    return { data: { operations: [], variables: [] } }
  }
}

// ---- 变量 ----
export interface BankVariableList {
  items: BankVariable[]
  total: number
}

export const PAGE_SIZE = 20
export const MAX_PAGE = 1_000_000
export const MAX_PAGE_SIZE = 200

export interface VariableListQuery {
  page?: number
  pageSize?: number
  keyword?: string
  source?: string
  scope?: 'global' | 'interface'
  apiId?: string
  masked?: boolean
  silent?: boolean
}

export async function listVariables(
  projectId: string,
  query: VariableListQuery = {},
): Promise<AxiosResponse<BankVariableList>> {
  const {
    page = 1,
    pageSize = PAGE_SIZE,
    keyword,
    source,
    scope,
    apiId,
    silent = false,
  } = query
  const backendScope = scope === 'interface' ? 'api' : scope || undefined
  const res = await api.get<{ items: BackendBankVariable[] }>(
    `/api/projects/${projectId}/bank-variables`,
    {
      params: {
        scope: backendScope,
        api_id: scope === 'interface' ? (apiId || undefined) : undefined,
      },
      silent,
    },
  )
  let items = (res.data?.items ?? []).map(normalizeVariable)
  if (scope === 'interface' && apiId) {
    items = items.filter((v) => v.api_id === apiId)
  } else if (scope === 'global') {
    items = items.filter((v) => v.scope === 'global')
  }
  const kw = (keyword || '').trim().toLowerCase()
  if (kw) {
    items = items.filter((v) => v.name.toLowerCase().includes(kw))
  }
  if (source) {
    items = items.filter((v) => (v.source || '') === source)
  }
  const total = items.length
  const start = Math.max(0, (page - 1) * pageSize)
  const paged = items.slice(start, start + pageSize)
  return {
    ...res,
    data: { items: paged, total },
  }
}

export async function listBankVarNames(projectId: string, apiId?: string | null) {
  const res = await api.get<{ items: BackendBankVariable[] }>(
    `/api/projects/${projectId}/bank-variables`,
  )
  const all = (res.data?.items ?? []).map(normalizeVariable)
  const globalItems = all
    .filter((v) => v.scope === 'global')
    .map((v) => ({
      name: v.name,
      description: v.description ?? null,
      source: v.source ?? 'manual',
      is_secret: Boolean(v.is_secret),
      updated_at: v.updated_at ?? null,
    }))
  const interfaceItems = apiId
    ? all
        .filter((v) => v.scope === 'interface' && v.api_id === apiId)
        .map((v) => ({
          name: v.name,
          description: v.description ?? null,
          source: v.source ?? 'manual',
          is_secret: Boolean(v.is_secret),
          updated_at: v.updated_at ?? null,
        }))
    : undefined
  return {
    ...res,
    data: {
      items: globalItems,
      ...(interfaceItems ? { interface_items: interfaceItems } : {}),
    },
  }
}

export async function createVariable(
  projectId: string,
  payload: Partial<BankVariable>,
): Promise<AxiosResponse<BankVariable>> {
  const body = {
    key: payload.key?.trim() || makeSlugKey('var', payload.name),
    name: payload.name || '',
    scope: payload.scope === 'interface' ? 'api' : payload.scope || 'global',
    api_id: payload.scope === 'interface' ? (payload.api_id || null) : null,
    value: payload.value ?? '',
    is_secret: payload.is_secret ?? false,
    source: payload.source || 'manual',
    description: payload.description ?? '',
  }
  const res = await api.post<{ variable: BackendBankVariable }>(
    `/api/projects/${projectId}/bank-variables`,
    body,
  )
  return { ...res, data: normalizeVariable(res.data.variable) }
}

export interface BatchBankVarIssue {
  index: number
  name: string
  field: string
  code: string
  message_zh: string
  message_en: string
}

export interface BatchCreateVariablesResp {
  variables: BankVariable[]
  count: number
}

export async function batchCreateVariables(
  projectId: string,
  items: Partial<BankVariable>[],
): Promise<AxiosResponse<BatchCreateVariablesResp>> {
  const body = {
    items: items.map((payload) => ({
      key: payload.key?.trim() || makeSlugKey('var', payload.name),
      name: (payload.name || '').trim(),
      scope: payload.scope === 'interface' ? 'api' : payload.scope || 'global',
      api_id: payload.scope === 'interface' ? (payload.api_id || null) : null,
      value: payload.value ?? '',
      is_secret: payload.is_secret ?? false,
      source: payload.source || 'manual',
      description: payload.description ?? '',
    })),
  }
  const res = await api.post<{ variables: BackendBankVariable[]; count: number }>(
    `/api/projects/${projectId}/bank-variables/batch`,
    body,
  )
  return {
    ...res,
    data: {
      variables: (res.data.variables || []).map(normalizeVariable),
      count: res.data.count ?? (res.data.variables || []).length,
    },
  }
}

export async function updateVariable(
  projectId: string,
  id: string,
  payload: Partial<BankVariable>,
): Promise<AxiosResponse<BankVariable>> {
  const body = {
    key: payload.key,
    name: payload.name,
    scope: payload.scope === 'interface' ? 'api' : payload.scope,
    api_id: payload.api_id,
    value: payload.value,
    is_secret: payload.is_secret,
    source: payload.source,
    description: payload.description,
  }
  const res = await api.patch<{ variable: BackendBankVariable }>(
    `/api/projects/${projectId}/bank-variables/${id}`,
    body,
  )
  return { ...res, data: normalizeVariable(res.data.variable) }
}

export function deleteVariable(projectId: string, id: string) {
  return api.delete(`/api/projects/${projectId}/bank-variables/${id}`)
}

export interface BankVariableBatchDeleteResult {
  deleted: string[]
  failed: { id: string; reason: string; reason_key?: string }[]
}

export async function batchDeleteVariables(
  projectId: string,
  ids: string[],
): Promise<{ data: BankVariableBatchDeleteResult }> {
  const deleted: string[] = []
  const failed: { id: string; reason: string; reason_key?: string }[] = []
  await Promise.all(
    ids.map(async (id) => {
      try {
        await deleteVariable(projectId, id)
        deleted.push(id)
      } catch (err: any) {
        failed.push({
          id,
          reason: err?.response?.data?.error?.message_zh || err?.message || 'Delete failed',
        })
      }
    }),
  )
  return { data: { deleted, failed } }
}

// ---- AI 配置 类型导出（兼容调用方） ----
export type AIProbeMode = 'auto' | 'models' | 'chat'
export type AIProtocol = 'openai_chat' | 'anthropic' | 'openai_responses'
