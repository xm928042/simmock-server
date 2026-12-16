/**
 * 个人资料 API（对齐 Rust 后端 `/api/auth/me` 与 `/api/users/{id}/avatar`）。
 */
import api from './client'
import { normalizeUser, type UserBrief } from './auth'
import type { Locale } from '@/locales'

export interface MyProfile {
  id: string
  username: string
  display_name: string | null
  email: string | null
  avatar_object_id?: string | null
  avatar_url: string | null
  locale?: Locale | null
  is_super_admin: boolean
  is_admin?: boolean
  updated_at?: string
}

export interface ProfilePatch {
  display_name?: string
  /** `null` = 清空邮箱；不传 = 不修改 */
  email?: string | null
  /** `null` = 清除（回落跟随浏览器）；`'zh-CN' | 'en'` = 显式设置 */
  locale?: Locale | null
}

export async function updateMyProfile(payload: ProfilePatch) {
  const res = await api.patch<{ user: UserBrief }>('/api/auth/me', payload)
  const u = normalizeUser(res.data?.user ?? res.data)
  return { ...res, data: u as MyProfile }
}

export async function uploadMyAvatar(file: File | Blob) {
  const bytes = await file.arrayBuffer()
  return api.post<{ user: UserBrief; avatar_url: string }>(
    '/api/auth/me/avatar',
    bytes,
    {
      headers: {
        'Content-Type': file.type || 'application/octet-stream',
      },
    },
  )
}

/** 取头像字节（需 Bearer 头，axios 取 Blob 转 objectURL）。 */
export function fetchAvatarBlob(url: string, silent = true) {
  return api.get<Blob>(url, { responseType: 'blob', silent })
}
