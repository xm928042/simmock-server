// AI 配置 & 数据源预设 API（Rust 契约 + UUID 字符串 ID）
import type { AxiosResponse } from 'axios'
import api from './client'
import type { AIProbeMode, AIProtocol } from './bank'

export type { AIProbeMode, AIProtocol }

export interface AIProvider {
  id: string
  name: string
  api_format: AIProtocol
  base_url: string
  model: string
  default_timeout_s: number
  /** token 预算；null = 不限制 */
  default_max_tokens?: number | null
  /** 模型上下文窗口（tokens）；null = 默认 128,000 */
  default_context_window?: number | null
  default_proxy_url?: string | null
  is_enabled: boolean
  is_default: boolean
  default_all: boolean
  /* 该模型是否支持图片输入 */
  supports_vision?: boolean
  user_grant_count: number
  remark?: string | null
  has_hosted_key?: boolean
  input_price_per_1m?: number | null
  output_price_per_1m?: number | null
}

export interface AIProviderPayload {
  name: string
  api_format?: AIProtocol
  base_url: string
  model: string
  api_key?: string
  default_timeout_s?: number
  default_max_tokens?: number | null
  default_context_window?: number | null
  default_proxy_url?: string | null
  is_enabled?: boolean
  default_all?: boolean
  supports_vision?: boolean
  remark?: string | null
  input_price_per_1m?: number | null
  output_price_per_1m?: number | null
}

export function listAIProviders() {
  return api.get<AIProvider[]>('/api/ai/providers')
}

export function createAIProvider(payload: AIProviderPayload) {
  return api.post<AIProvider>('/api/ai/providers', payload)
}

export function updateAIProvider(
  id: string,
  payload: Partial<AIProviderPayload>,
) {
  return api.put<AIProvider>(`/api/ai/providers/${id}`, payload)
}

export function deleteAIProvider(id: string) {
  return api.delete<{
    deleted: boolean
    revoked_users: number
    was_default: boolean
  }>(`/api/ai/providers/${id}`)
}

export function setDefaultAIProvider(id: string) {
  return api.put<AIProvider>(`/api/ai/providers/${id}/default`)
}

export function testAIProvider(id: string, api_key?: string, model?: string) {
  return api.post<{
    ok: boolean
    detail: string
    url: string
    models: string[]
    tried: string[]
  }>(`/api/ai/providers/${id}/test`, {
    ...(api_key ? { api_key } : {}),
    ...(model ? { model } : {}),
  })
}

export interface AIUserGrant {
  id: string
  provider_id: string
  user_id: string
  username: string
  display_name?: string | null
  granted_by?: string | null
  granted_by_name?: string | null
  granted_at?: string | null
}

export interface AIGrantCandidate {
  user_id: string
  username: string
  display_name?: string | null
  granted: boolean
  grant_id?: string | null
  granted_at?: string | null
  granted_by?: string | null
  granted_by_name?: string | null
  project_names: string[]
}

export interface AIGrantCandidatePage {
  items: AIGrantCandidate[]
  total: number
  page: number
  page_size: number
}

export function listAIGrantCandidates(
  providerId: string,
  params: {
    q?: string
    project_id?: string | null
    granted?: boolean | null
    page?: number
    page_size?: number
  },
) {
  return api.get<AIGrantCandidatePage>(
    `/api/ai/providers/${providerId}/grant-candidates`,
    {
      params: {
        ...(params.q ? { q: params.q } : {}),
        ...(params.project_id ? { project_id: params.project_id } : {}),
        ...(params.granted == null ? {} : { granted: params.granted }),
        page: params.page ?? 1,
        page_size: params.page_size ?? 20,
      },
    },
  )
}

export function grantAIUsers(providerId: string, userIds: string[]) {
  return api.post<AIUserGrant[]>(
    `/api/ai/providers/${providerId}/user-grants`,
    {
      user_ids: userIds,
    },
  )
}

export function revokeAIUsers(providerId: string, userIds: string[]) {
  return api.delete<{ revoked: number }>(
    `/api/ai/providers/${providerId}/user-grants`,
    {
      data: { user_ids: userIds },
    },
  )
}

// ---- 个人配置（本人可见；Key 永不回显） ----
export interface PersonalAIConfig {
  id: string
  name: string
  base_url: string
  model: string
  timeout_s: number
  max_tokens?: number | null
  context_window?: number | null
  api_format: AIProtocol
  probe_mode: AIProbeMode
  proxy_url?: string | null
  is_enabled: boolean
  is_default: boolean
  has_key: boolean
  supports_vision?: boolean
  remark?: string | null
  input_price_per_1m?: number | null
  output_price_per_1m?: number | null
}

export interface PersonalAIConfigPayload {
  name: string
  base_url: string
  model: string
  /** 新建必填；编辑不传=不改，空串=清除 */
  api_key?: string
  timeout_s?: number
  max_tokens?: number | null
  context_window?: number | null
  proxy_url?: string | null
  api_format?: AIProtocol
  probe_mode?: AIProbeMode
  remark?: string | null
  input_price_per_1m?: number | null
  output_price_per_1m?: number | null
  is_enabled?: boolean
  supports_vision?: boolean
}

export interface AvailableAIConfig {
  id: string
  name: string
  model: string
  scope: 'personal' | 'system'
  is_effective_default: boolean
}

export interface GrantedAIConfig {
  id: string
  name: string
  model: string
  scope: 'system'
  /** 管理员层面的开关（本列表只返回启用行，恒为 true） */
  is_enabled: boolean
  /** 本人的启停偏好：false = 我在个人中心把它关了 */
  user_enabled: boolean
  has_key: boolean
  is_default: boolean
}

export function listMyAIConfigs() {
  return api.get<PersonalAIConfig[]>('/api/users/me/ai-configs')
}

export function listMyGrantedAIConfigs() {
  return api.get<GrantedAIConfig[]>('/api/users/me/granted-ai-configs')
}

/** 本人启用/停用一条系统授权配置（只影响自己，管理员开关不变）。 */
export function setMyGrantedAIConfigEnabled(configId: string, enabled: boolean) {
  return api.put<{ user_enabled: boolean }>(
    `/api/users/me/granted-ai-configs/${configId}`,
    { user_enabled: enabled },
  )
}

export function createMyAIConfig(payload: PersonalAIConfigPayload) {
  return api.post<PersonalAIConfig>('/api/users/me/ai-configs', payload)
}

export function updateMyAIConfig(
  id: string,
  payload: Partial<PersonalAIConfigPayload>,
) {
  return api.put<PersonalAIConfig>(
    `/api/users/me/ai-configs/${id}`,
    payload,
  )
}

export function deleteMyAIConfig(id: string) {
  return api.delete(`/api/users/me/ai-configs/${id}`)
}

export function setMyAIConfig(configId: string) {
  return api.put('/api/users/me/ai-config', { config_id: configId })
}

export function testMyAIConfig(id: string, apiKey?: string) {
  return api.post<{
    ok: boolean
    detail: string
    url: string
    models: string[]
    tried: string[]
  }>(
    `/api/users/me/ai-configs/${id}/test`,
    apiKey ? { api_key: apiKey } : {},
  )
}

export function listMyAvailableAIConfigs() {
  return api.get<AvailableAIConfig[]>('/api/users/me/available-ai-configs')
}

// ---- 数据源预设（系统级模板 + 项目跟随授权） ----
export interface DSPreset {
  id: string
  name: string
  db_type: 'mysql' | 'postgres' | 'sqlite' | 'redis'
  host: string
  port?: number | null
  database_name: string
  username: string
  is_enabled: boolean
  sort_order: number
  remark?: string | null
  /** 密码由系统预设托管：接口只回状态，永不回显明文/密文 */
  has_password: boolean
  has_secret?: boolean
  last_test_ok: boolean
  last_test_at?: string | null
}

export interface DSPresetPayload {
  name: string
  db_type?: DSPreset['db_type']
  host?: string
  port?: number | null
  database_name?: string
  username?: string
  is_enabled?: boolean
  sort_order?: number
  remark?: string | null
  password?: string
  /** true=清除已存密码 */
  clear_password?: boolean
  clear_secret?: boolean
}

export interface DSPresetTestPayload {
  password?: string
}

export interface DSGrantRevokeResult {
  revoked: boolean
  removed_rows?: number
  cleared_operations?: number
  cleared_project_default?: boolean
  removed_user_grants?: number
}

export interface DSPresetDeleteResult {
  removed_rows?: number
  cleared_operations?: number
  cleared_project_defaults?: number
  removed_grants?: number
  removed_user_grants?: number
}

export interface DSGrant {
  id: string
  preset_id: string
  project_id: string
  project_name?: string
  is_enabled: boolean
}

interface BackendDSPreset {
  id: string
  name: string
  db_type: DSPreset['db_type']
  host: string
  port?: number | null
  database_name: string
  username: string
  is_enabled: boolean
  sort_order?: number
  remark?: string | null
  has_secret?: boolean
  has_password?: boolean
  last_test_ok?: boolean
  last_test_at?: string | null
}

function normalizeDSPreset(raw: BackendDSPreset): DSPreset {
  const hasSecret = Boolean(raw.has_secret ?? raw.has_password)
  return {
    id: raw.id,
    name: raw.name,
    db_type: raw.db_type,
    host: raw.host,
    port: raw.port ?? null,
    database_name: raw.database_name,
    username: raw.username,
    is_enabled: raw.is_enabled,
    sort_order: raw.sort_order ?? 0,
    remark: raw.remark ?? null,
    has_password: hasSecret,
    has_secret: hasSecret,
    last_test_ok: Boolean(raw.last_test_ok),
    last_test_at: raw.last_test_at ?? null,
  }
}

export async function listDSPresets(): Promise<AxiosResponse<DSPreset[]>> {
  const res = await api.get<{ items: BackendDSPreset[] }>('/api/datasource-presets')
  return {
    ...res,
    data: (res.data?.items ?? []).map(normalizeDSPreset),
  }
}

export async function createDSPreset(
  payload: DSPresetPayload,
): Promise<AxiosResponse<DSPreset>> {
  const body = {
    name: payload.name,
    db_type: payload.db_type || 'postgres',
    host: payload.host ?? '',
    port: payload.port ?? null,
    database_name: payload.database_name ?? '',
    username: payload.username ?? '',
    password: payload.password,
    is_enabled: payload.is_enabled ?? true,
    sort_order: payload.sort_order ?? 0,
    remark: payload.remark ?? null,
  }
  const res = await api.post<{ preset: BackendDSPreset }>('/api/datasource-presets', body)
  return { ...res, data: normalizeDSPreset(res.data.preset) }
}

export async function updateDSPreset(
  id: string,
  payload: Partial<DSPresetPayload>,
): Promise<AxiosResponse<DSPreset>> {
  const body: Record<string, unknown> = {}
  if (payload.name !== undefined) body.name = payload.name
  if (payload.db_type !== undefined) body.db_type = payload.db_type
  if (payload.host !== undefined) body.host = payload.host
  if (payload.port !== undefined) body.port = payload.port
  if (payload.database_name !== undefined) body.database_name = payload.database_name
  if (payload.username !== undefined) body.username = payload.username
  if (payload.password !== undefined) body.password = payload.password
  if (payload.clear_password !== undefined || payload.clear_secret !== undefined) {
    body.clear_secret = Boolean(payload.clear_secret ?? payload.clear_password)
  }
  if (payload.is_enabled !== undefined) body.is_enabled = payload.is_enabled
  if (payload.sort_order !== undefined) body.sort_order = payload.sort_order
  if (payload.remark !== undefined) body.remark = payload.remark
  const res = await api.patch<{ preset: BackendDSPreset }>(
    `/api/datasource-presets/${id}`,
    body,
  )
  return { ...res, data: normalizeDSPreset(res.data.preset) }
}

export function deleteDSPreset(id: string) {
  return api.delete<DSPresetDeleteResult>(`/api/datasource-presets/${id}`)
}

export async function listDSGrants(presetId: string): Promise<AxiosResponse<DSGrant[]>> {
  const res = await api.get<{ items: DSGrant[] }>(
    `/api/datasource-presets/${presetId}/grants`,
  )
  return { ...res, data: res.data?.items ?? [] }
}

export async function grantDSPreset(
  presetId: string,
  projectIds: string[],
): Promise<{ data: DSGrant[] }> {
  const grants = await Promise.all(
    projectIds.map(async (projectId) => {
      const res = await api.post<{ grant?: DSGrant } & Partial<DSGrant>>(
        `/api/datasource-presets/${presetId}/grants`,
        { project_id: projectId },
      )
      return res.data.grant ?? (res.data as DSGrant)
    }),
  )
  return { data: grants }
}

export function revokeDSGrant(presetId: string, projectId: string) {
  return api.delete<DSGrantRevokeResult>(
    `/api/datasource-presets/${presetId}/grants/${projectId}`,
  )
}

/** 联通测试：临时密码只用于本次探测，绝不写回预设 */
export function testDSPreset(id: string, payload: DSPresetTestPayload = {}) {
  return api.post<{ ok: boolean; detail: unknown }>(
    `/api/datasource-presets/${id}/test`,
    payload.password ? { password: payload.password } : {},
  )
}
