/**
 * 项目成员相关接口封装（对齐 Rust 后端 UUID + `/api/projects/{ref}/members`）
 */
import api from './client'
import { searchUsers, type UserBrief } from './auth'
import { i18n } from '../locales/index.ts'

export interface ProjectMember {
  id?: string
  project_id?: string
  user_id: string
  role: 'owner' | 'member' | 'viewer' | 'admin'
  joined_at?: string
  username?: string
  display_name?: string | null
  email?: string | null
  avatar_object_id?: string | null
  is_disabled?: boolean
}

/** 切换成员角色 */
export async function setMemberRole(
  projectId: string,
  userId: string,
  role: 'owner' | 'member' | 'viewer' | 'admin',
) {
  const res = await api.patch<{ member: ProjectMember } | ProjectMember>(
    `/api/projects/${encodeURIComponent(projectId)}/members/${encodeURIComponent(userId)}`,
    { role },
  )
  const raw = res.data as { member?: ProjectMember }
  return { ...res, data: (raw?.member ?? res.data) as ProjectMember }
}

/** 列出项目成员 */
export async function listMembers(projectId: string) {
  const res = await api.get<{ items: ProjectMember[] } | ProjectMember[]>(
    `/api/projects/${encodeURIComponent(projectId)}/members`,
  )
  const raw = res.data as { items?: ProjectMember[] } | ProjectMember[]
  const items = Array.isArray(raw) ? raw : (raw?.items ?? [])
  return { ...res, data: items }
}

/** 批量添加成员（逐条 POST `/members`，聚合 added 与 failed） */
export async function batchAddMembers(projectId: string, usernames: string[]) {
  const added: string[] = []
  const failed: { username: string; message: string; reason?: string | null }[] = []
  for (const uname of usernames) {
    try {
      await api.post(
        `/api/projects/${encodeURIComponent(projectId)}/members`,
        { username: uname, role: 'member' },
        { silent: true },
      )
      added.push(uname)
    } catch (err: any) {
      const code = String(err?.response?.data?.error?.code ?? '')
      const messageZh = typeof err?.response?.data?.error?.message_zh === 'string'
        ? err.response.data.error.message_zh
        : ''
      const messageEn = typeof err?.response?.data?.error?.message_en === 'string'
        ? err.response.data.error.message_en
        : ''
      const msg = String(
        messageZh || messageEn || i18n.global.t('projects.members.addFailUnknown'),
      )
      const haystack = `${messageZh} ${messageEn}`.toLowerCase()
      let reason: string | null = null
      if (code.includes('not_found')) reason = 'not_found'
      else if (code.includes('conflict') || code.includes('exists') || haystack.includes('already')) {
        reason = 'already_member'
      } else if (haystack.includes('owner')) {
        reason = 'owner'
      }
      failed.push({ username: uname, message: msg, reason })
    }
  }
  return { data: { added, failed } }
}

/** 批量移除成员（逐条 DELETE `/members/{user_id}`） */
export async function batchRemoveMembers(projectId: string, userIds: string[]) {
  const removed: string[] = []
  const failed: { user_id: string; message: string }[] = []
  for (const uid of userIds) {
    try {
      await api.delete(
        `/api/projects/${encodeURIComponent(projectId)}/members/${encodeURIComponent(uid)}`,
        { silent: true },
      )
      removed.push(uid)
    } catch (err: any) {
      const msg = String(
        err?.response?.data?.error?.message_zh
          ?? err?.response?.data?.error?.message_en
          ?? i18n.global.t('errors.request.failed'),
      )
      failed.push({ user_id: uid, message: msg })
    }
  }
  return { data: { removed, failed } }
}

/** 添加成员弹窗的候选名单：调用 `/api/users/search` 并排除现有成员。 */
export async function listMemberCandidates(projectId: string, q = '', limit = 50) {
  const [usersRes, membersRes] = await Promise.all([
    searchUsers(q, Math.min(limit, 50)),
    listMembers(projectId),
  ])
  const existingIds = new Set(membersRes.data.map((m) => m.user_id))
  const items = usersRes.data.filter((u) => !existingIds.has(u.id))
  return {
    data: {
      items,
      total: items.length,
      page: 1,
      page_size: limit,
    } satisfies { items: UserBrief[]; total: number; page: number; page_size: number },
  }
}

/** 移除成员 */
export function removeMember(projectId: string, userId: string) {
  return api.delete(
    `/api/projects/${encodeURIComponent(projectId)}/members/${encodeURIComponent(userId)}`,
  )
}

/** 转让负责人（将目标成员角色设为 owner） */
export async function transferOwner(projectId: string, userId: string) {
  return setMemberRole(projectId, userId, 'owner')
}
