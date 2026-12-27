/**
 * 鉴权与平台用户管理接口封装（对齐 Rust 后端 `/api/auth/*` 与 `/api/users/*`）。
 */
import api from './client'
import { i18n } from '../locales/index.ts'

export interface LoginPayload {
  username: string
  password: string
}

export interface UserBrief {
  id: string
  username: string
  display_name?: string | null
  email?: string | null
  avatar_object_id?: string | null
  avatar_url?: string | null
  locale?: string | null
  is_super_admin: boolean
  /** 兼容别名（由 normalizeUser 自动镜像 is_super_admin） */
  is_admin?: boolean
  is_disabled?: boolean
  must_change_password?: boolean
  token_version?: number
  created_at: string
  updated_at?: string
}

export function normalizeUser(raw: any): UserBrief {
  const isSuperAdmin = Boolean(raw?.is_super_admin ?? raw?.is_admin)
  const id = String(raw?.id ?? '')
  const avatarUrl = raw?.avatar_url
    ?? (raw?.avatar_object_id && id ? `/api/users/${encodeURIComponent(id)}/avatar` : null)
  return {
    ...raw,
    id,
    is_super_admin: isSuperAdmin,
    is_admin: isSuperAdmin,
    avatar_url: avatarUrl,
  }
}

export interface LoginResponse {
  user?: UserBrief
  access_token: string
  token_type: string
  expires_in?: number
  must_change_password?: boolean
  locale?: string | null
}

/** 用户登录（直传 password JSON，经 HTTPS 传输）。 */
export async function login(payload: LoginPayload) {
  const res = await api.post<LoginResponse>(
    '/api/auth/login',
    { username: payload.username, password: payload.password },
    { silent: true },
  )
  if (res.data?.user) {
    res.data.user = normalizeUser(res.data.user)
  }
  return res
}

export interface UserTokenMetadata {
  id: string
  name: string
  token_prefix: string
  expires_at: string | null
  last_used_at: string | null
  revoked_at: string | null
  created_at: string
  status: 'active' | 'expired' | 'revoked'
}

export interface CreateUserTokenPayload {
  name: string
  expires_in_days?: number
}

export interface CreateUserTokenResponse {
  token: string
  token_id: string
  token_prefix: string
  expires_at: string | null
  item: UserTokenMetadata
}

export interface DesktopAuthorizePayload {
  redirect_uri: string
  code_challenge: string
  code_challenge_method: 'S256'
  state: string
  token_name?: string
  expires_in_days?: number
}

export interface DesktopAuthorizeResponse {
  code: string
  redirect_url: string
  expires_at: string
}

export function listUserTokens() {
  return api.get<{ items: UserTokenMetadata[] }>('/api/auth/tokens')
}

export function createUserToken(payload: CreateUserTokenPayload) {
  return api.post<CreateUserTokenResponse>('/api/auth/tokens', payload)
}

export function revokeUserToken(tokenId: string) {
  return api.delete<{ ok: boolean; item: UserTokenMetadata }>(
    `/api/auth/tokens/${encodeURIComponent(tokenId)}`,
  )
}

export function desktopAuthorize(payload: DesktopAuthorizePayload) {
  return api.post<DesktopAuthorizeResponse>('/api/auth/desktop/authorize', payload)
}

/** 主动登出（吊销当前会话 token_version）。 */
export function logoutApi() {
  return api.post('/api/auth/logout', undefined, { silent: true, skipAuthRedirect: true })
}

export interface PasswordChangeResponse {
  ok: boolean
  access_token: string
  token_type: string
}

/** 修改当前用户密码 */
export async function changePassword(old_password: string, new_password: string) {
  return api.post<PasswordChangeResponse>(
    '/api/auth/change-password',
    { old_password, new_password },
    { skipAuthRedirect: true },
  )
}

/** 创建新用户（仅 super_admin）。 */
export async function createUser(
  username: string,
  password: string,
  display_name?: string | null,
  is_super_admin = false,
) {
  const res = await api.post<{ user: UserBrief }>('/api/users', {
    username,
    password,
    display_name: display_name ?? null,
    is_super_admin,
  })
  return { ...res, data: normalizeUser(res.data?.user ?? res.data) }
}

export interface UserListResponse {
  items: UserBrief[]
  total: number
  page: number
  page_size: number
}

/** 列出用户（super_admin）。 */
export async function listUsers(params?: {
  q?: string
  is_super_admin?: boolean
  is_admin?: boolean
  is_disabled?: boolean
  page?: number
  page_size?: number
}) {
  const isSuperAdmin = params?.is_super_admin ?? params?.is_admin
  const query: Record<string, unknown> = {
    q: params?.q,
    page: params?.page,
    page_size: params?.page_size,
  }
  if (isSuperAdmin !== undefined) query.is_super_admin = isSuperAdmin
  if (params?.is_disabled !== undefined) query.is_disabled = params.is_disabled
  const res = await api.get<UserListResponse>('/api/users', { params: query })
  return {
    ...res,
    data: {
      ...res.data,
      items: (res.data?.items ?? []).map(normalizeUser),
    },
  }
}

/** 搜索活跃用户（所有登录用户可用）。 */
export async function searchUsers(q: string, limit = 10) {
  const res = await api.get<{ items: UserBrief[] }>('/api/users/search', {
    params: { q, limit },
  })
  const raw = res.data as unknown as { items?: UserBrief[] } | UserBrief[]
  const list = Array.isArray(raw) ? raw : (raw?.items ?? [])
  return { ...res, data: list.map(normalizeUser) }
}

/** 管理员重置任意用户密码（不需要旧密码）。 */
export async function adminResetPassword(userId: string, new_password: string) {
  const res = await api.patch<{ user: UserBrief }>(
    `/api/users/${encodeURIComponent(userId)}`,
    { password: new_password },
  )
  return { ...res, data: normalizeUser(res.data?.user ?? res.data) }
}

/** 管理员编辑用户基础信息（昵称 / 角色 / 禁用状态）。 */
export async function adminUpdateUser(
  userId: string,
  patch: {
    display_name?: string | null
    is_super_admin?: boolean | null
    is_admin?: boolean | null
    is_disabled?: boolean | null
  },
  options?: { silent?: boolean },
) {
  const body: Record<string, unknown> = {}
  if ('display_name' in patch) body.display_name = patch.display_name
  if ('is_super_admin' in patch || 'is_admin' in patch) {
    body.is_super_admin = patch.is_super_admin ?? patch.is_admin
  }
  if ('is_disabled' in patch) body.is_disabled = patch.is_disabled
  const res = await api.patch<{ user: UserBrief }>(
    `/api/users/${encodeURIComponent(userId)}`,
    body,
    { silent: options?.silent },
  )
  return { ...res, data: normalizeUser(res.data?.user ?? res.data) }
}

/** 删除用户（仅 super_admin）。 */
export function deleteUser(userId: string, options?: { silent?: boolean }) {
  return api.delete(`/api/users/${encodeURIComponent(userId)}`, { silent: options?.silent })
}

export type UserBatchAction = 'reset_password' | 'disable' | 'delete'

export interface UserBatchFailure {
  user_id: string
  username?: string | null
  message: string
}

export interface UserBatchResult {
  total: number
  success: number
  failed: UserBatchFailure[]
}

/** 批量操作：组合调用 PATCH / DELETE `/api/users/{id}` 并聚合结果。 */
export async function batchUsers(
  action: UserBatchAction,
  userIds: string[],
  newPassword?: string,
) {
  let success = 0
  const failed: UserBatchFailure[] = []
  for (const uid of userIds) {
    try {
      if (action === 'reset_password') {
        await api.patch(
          `/api/users/${encodeURIComponent(uid)}`,
          { password: newPassword ?? '' },
          { silent: true },
        )
      } else if (action === 'disable') {
        await api.patch(
          `/api/users/${encodeURIComponent(uid)}`,
          { is_disabled: true },
          { silent: true },
        )
      } else if (action === 'delete') {
        await api.delete(`/api/users/${encodeURIComponent(uid)}`, { silent: true })
      }
      success += 1
    } catch (err: any) {
      const msg = err?.response?.data?.error?.message_zh
        || err?.response?.data?.error?.message_en
        || i18n.global.t('errors.request.failed')
      failed.push({ user_id: uid, message: msg })
    }
  }
  return {
    data: {
      total: userIds.length,
      success,
      failed,
    } satisfies UserBatchResult,
  }
}
