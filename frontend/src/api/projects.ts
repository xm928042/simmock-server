/**
 * 项目相关接口封装（对齐 Rust 后端 UUID + `/api/projects` 契约）
 */
import api from './client'
import { currentLocaleTag } from '@/locales'
import { uiLangFor } from '@/utils/uiLang'
import { useAuthStore } from '@/stores/auth'

export interface FallbackUpstreamConfig {
  enabled: boolean
  base_url: string
  timeout_s: number
  headers: Record<string, string>
  allow_private: boolean
}

export interface Project {
  id: string
  code: string
  name: string
  description?: string | null
  base_path?: string
  default_port?: number
  is_public: boolean
  is_disabled?: boolean
  owner_id: string
  my_role?: 'owner' | 'admin' | 'member' | 'viewer'
  global_headers?: Record<string, string> | null
  cors_origins?: string[] | null
  upstream_proxy?: {
    enabled: boolean
    base_url?: string | null
    target_env_slug?: string | null
    record_misses?: boolean
    record_on_miss?: boolean
  } | null
  /** 兼容旧设置页表单绑定（自动与 upstream_proxy 双向映射） */
  fallback_upstream?: FallbackUpstreamConfig | null
  record_misses?: boolean
  log_retention_days?: number | null
  faker_locale?: string
  default_datasource_id?: string | null
  created_at?: string
  updated_at?: string
}

function normalizeProject(raw: any): Project {
  if (!raw || typeof raw !== 'object') return raw
  const up = raw.upstream_proxy
  const fallback = raw.fallback_upstream ?? (up ? {
    enabled: Boolean(up.enabled),
    base_url: String(up.base_url ?? ''),
    timeout_s: Number(up.timeout_s ?? 10),
    headers: (up.headers && typeof up.headers === 'object') ? up.headers : {},
    allow_private: Boolean(up.allow_private ?? false),
  } : null)
  return {
    ...raw,
    id: String(raw.id ?? ''),
    owner_id: String(raw.owner_id ?? ''),
    default_datasource_id: raw.default_datasource_id != null ? String(raw.default_datasource_id) : null,
    fallback_upstream: fallback,
  }
}

function toBackendProjectPayload(payload: Partial<Project>): Record<string, unknown> {
  const out: Record<string, unknown> = { ...payload }
  if ('fallback_upstream' in payload && !('upstream_proxy' in payload)) {
    const fb = payload.fallback_upstream
    out.upstream_proxy = fb ? {
      enabled: Boolean(fb.enabled),
      base_url: fb.base_url?.trim() || null,
      record_misses: payload.record_misses ?? undefined,
    } : null
    delete out.fallback_upstream
  }
  return out
}

export interface ProjectListResponse {
  items: Project[]
  total: number
  page: number
  page_size: number
}

export type ProjectListView = 'mine' | 'joined' | 'public' | 'all'

export async function listProjects(params?: {
  view?: ProjectListView
  search?: string
  q?: string
  page?: number
  page_size?: number
}) {
  const query: Record<string, unknown> = {
    view: params?.view,
    q: params?.q ?? params?.search,
    page: params?.page,
    page_size: params?.page_size,
  }
  const res = await api.get<ProjectListResponse>('/api/projects', { params: query })
  return {
    ...res,
    data: {
      ...res.data,
      items: (res.data?.items ?? []).map(normalizeProject),
    },
  }
}

/** 获取项目详情（自动解包 `{ project, effective_role }`） */
export async function getProject(id: string) {
  const res = await api.get<{ project: Project; effective_role?: string } | Project>(
    `/api/projects/${encodeURIComponent(id)}`,
  )
  const raw = res.data as { project?: Project; effective_role?: string }
  const proj = normalizeProject(raw?.project ?? res.data)
  if (raw?.effective_role) {
    proj.my_role = raw.effective_role as Project['my_role']
  }
  return { ...res, data: proj }
}

export interface MyRole {
  role: 'owner' | 'admin' | 'member' | 'viewer' | 'guest'
  is_super_admin: boolean
  is_admin: boolean
}

/** 当前用户在项目中的角色口径（复用 `GET /api/projects/{id}`） */
export async function getMyRole(id: string) {
  const res = await api.get<{ project: Project; effective_role: string }>(
    `/api/projects/${encodeURIComponent(id)}`,
    { silent: true },
  )
  const auth = useAuthStore()
  const isSuperAdmin = Boolean(auth.user?.is_super_admin ?? auth.user?.is_admin)
  const eff = (res.data?.effective_role ?? 'viewer') as MyRole['role']
  return {
    ...res,
    data: {
      role: eff,
      is_super_admin: isSuperAdmin,
      is_admin: isSuperAdmin,
    } satisfies MyRole,
  }
}

export function defaultFakerLocale(): string {
  return uiLangFor(currentLocaleTag()) === 'en' ? 'en' : 'zh_CN'
}

/** 创建项目 */
export async function createProject(payload: Partial<Project>) {
  const body = toBackendProjectPayload({
    ...payload,
    faker_locale: String(payload.faker_locale ?? '').trim() || defaultFakerLocale(),
  })
  const res = await api.post<{ project: Project; my_role?: string } | Project>('/api/projects', body)
  const raw = res.data as { project?: Project; my_role?: string }
  const proj = normalizeProject(raw?.project ?? res.data)
  if (raw?.my_role) proj.my_role = raw.my_role as Project['my_role']
  return { ...res, data: proj }
}

/** 更新项目（Rust 后端为 PATCH） */
export async function updateProject(id: string, payload: Partial<Project>) {
  const body = toBackendProjectPayload(payload)
  const res = await api.patch<{ project: Project } | Project>(
    `/api/projects/${encodeURIComponent(id)}`,
    body,
  )
  const raw = res.data as { project?: Project }
  return { ...res, data: normalizeProject(raw?.project ?? res.data) }
}

/** 删除项目 */
export function deleteProject(id: string) {
  return api.delete(`/api/projects/${encodeURIComponent(id)}`)
}
