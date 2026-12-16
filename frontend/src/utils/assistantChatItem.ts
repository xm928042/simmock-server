/**
 * 历史消息 → 面板 ChatItem 的纯投影。
 *
 * 为什么必须独立成纯模块：`scripts/ai-permission-history.test.mts` 要在 Node
 * 下**直接** import 它验白名单恢复。store 会经 `@/locales`、`@/api` 与 Pinia
 * 的别名/目录导入，Node 解析不了；而手写第二份投影实现必然与真实路径漂移。
 * 所以这里只允许零依赖的纯 TypeScript：不 import `@/locales`、`@/api`、
 * Pinia、Element Plus，也不依赖任何 Vite 别名。
 *
 * 白名单是唯一真源：`PERMISSION_ACTIONS` 与后端 permissions.py 的四项一致。
 * 历史 meta 可能来自旧版本/被篡改的库值，恢复时只接受这四个动作，未知值丢弃。
 */
export const PERMISSION_ACTIONS = [
  'create',
  'update',
  'delete',
  'datasource_query',
] as const

export type PermissionAction = (typeof PERMISSION_ACTIONS)[number]

const PERMISSION_ACTION_SET: ReadonlySet<string> = new Set(PERMISSION_ACTIONS)

/**
 * 从任意脏值恢复权限动作列表。
 *
 * - 非数组（含 undefined / 字符串 / 对象）→ `null`，调用点用 `?? []` 收敛；
 * - 数组内非白名单值丢弃；重复动作按首次出现去重、顺序保持。
 */
export function permissionActionsFrom(value: unknown): PermissionAction[] | null {
  if (!Array.isArray(value)) return null
  const out: PermissionAction[] = []
  for (const item of value) {
    if (typeof item !== 'string' || !PERMISSION_ACTION_SET.has(item)) continue
    const action = item as PermissionAction
    if (!out.includes(action)) out.push(action)
  }
  return out
}

/** 后端 meta 里前端会消费的最小结构（不依赖 @/api 的具体类型）。 */
export interface ChatCitationLike {
  anchor: string
  title: string
  locale?: string
}

export interface ChatNavigateLike {
  route: string
}

export interface ChatImageLike {
  id: string
  width: number | null
  height: number | null
  expired: boolean
}

/* 目标徽标的统一形状（申报归一后）。 */
export interface PlanBadgeItem {
  clientId: string
  role: 'target' | 'reference' | 'unused'
}

export interface ChatMetaLike {
  citations?: ChatCitationLike[]
  navigate?: ChatNavigateLike | null
  error?: string | null
  notice?: string | null
  workflow_task_id?: string | null
  plan_targets?: unknown
  plan_context_usage?: unknown
  permission_denied?: unknown
  permission_message?: unknown
}

export interface ChatMessageLike {
  id: string
  role: string
  content: string
  images?: ChatImageLike[]
  meta: ChatMetaLike | null
}

/** `toChatItem` 的返回形状；action 本地恒为 null（确认卡只由发送路径挂）。 */
export interface ProjectedChatItem {
  id: string
  role: 'user' | 'assistant'
  content: string
  citations: ChatCitationLike[]
  navigate: ChatNavigateLike | null
  error: string | null
  notice: string | null
  pending: false
  action: null
  taskId: string | null
  planTargets: PlanBadgeItem[]
  images: ChatImageLike[]
  permissionDenied: PermissionAction[]
  /** 混合计划任务卡上方展示的权限正文；旧行/脏值回落空串。 */
  permissionMessage: string
}

/* targets（目标/新增）∪ context_usage（target/reference/unused）→ 徽标列表。 */
export function planBadgesFromMeta(meta: ChatMetaLike | null): PlanBadgeItem[] {
  if (!meta) return []
  const badges = new Map<string, PlanBadgeItem>()
  const usage = Array.isArray(meta.plan_context_usage) ? meta.plan_context_usage : []
  for (const u of usage) {
    const row = u as { client_id?: unknown, role?: unknown }
    if (typeof row.client_id !== 'string' || !row.client_id) continue
    if (row.role !== 'target' && row.role !== 'reference' && row.role !== 'unused') continue
    badges.set(row.client_id, { clientId: row.client_id, role: row.role })
  }
  const targets = Array.isArray(meta.plan_targets) ? meta.plan_targets : []
  for (const tg of targets) {
    const row = tg as { client_id?: unknown }
    if (typeof row.client_id !== 'string' || !row.client_id) continue
    if (!badges.has(row.client_id)) {
      badges.set(row.client_id, { clientId: row.client_id, role: 'target' })
    }
  }
  return [...badges.values()]
}

/**
 * 服务端历史消息 → 面板消息。
 *
 * `permission_denied` 的恢复必须经过 `permissionActionsFrom`：库里的旧值/脏值
 * 不能直接透传给渲染层，否则提示卡会把未知动作当成可开启项。
 */
export function toChatItem(m: ChatMessageLike): ProjectedChatItem {
  const meta = m.meta ?? {}
  return {
    id: m.id,
    role: m.role === 'assistant' ? 'assistant' : 'user',
    content: m.content,
    citations: meta.citations ?? [],
    navigate: meta.navigate ?? null,
    error: meta.error ?? null,
    notice: typeof meta.notice === 'string' ? meta.notice : null,
    pending: false,
    action: null,
    taskId: typeof meta.workflow_task_id === 'string' && meta.workflow_task_id ? meta.workflow_task_id : null,
    planTargets: planBadgesFromMeta(meta),
    images: m.images ?? [],
    permissionDenied: permissionActionsFrom(meta.permission_denied) ?? [],
    permissionMessage: typeof meta.permission_message === 'string'
      ? meta.permission_message : '',
  }
}
