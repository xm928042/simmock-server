/**
 * 日志详情「问 AI」的一次性槽位（`sessionStorage['simmock:ai-ask']`）。
 *
 * 历史：旧 AI 抽屉在 `watch(visible)` 里消费这个槽位；面板壳重构后消费链
 * 丢失（写入方还在、读方没有），表现为「提示已带入诊断上下文，打开助手
 * 输入框却是空的」。这里把「读 → 校验 → 拼草稿 → 删除」收敛成纯函数，
 * 组件只负责在打开时调用一次，守卫可脱离浏览器直接测行为。
 *
 * 槽位**只承载 question**：旧版 `LogDetailDrawer` 会把请求头/请求体/query/
 * 响应体拼进 `context`，新 bundle 若继续拼接，刷新后会把敏感原文重新送进
 * prompt。读到旧槽位的 `context` 一律忽略。
 *
 * 预算必须低于后端 `MESSAGE_LIMIT`（4000）：程序化赋值绕过输入框的
 * `maxlength`，追加后超限会先撞 422，日志问题根本发不出去。
 */
export const ASK_AI_STORAGE_KEY = 'simmock:ai-ask'
export const ASK_AI_DRAFT_LIMIT = 3900
const ASK_AI_PLACEHOLDER_LIMIT = 300
const ASK_AI_LOG_LABEL_LIMIT = 120
const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i

export type AskAiLogStatusKind =
  | 'success_hit'
  | 'stub_miss'
  | 'route_miss'
  | 'server_error'
  | 'client_error_hit'
  | 'client_error_miss'
  | 'unknown'

const VALID_STATUS_KINDS: ReadonlySet<string> = new Set<AskAiLogStatusKind>([
  'success_hit',
  'stub_miss',
  'route_miss',
  'server_error',
  'client_error_hit',
  'client_error_miss',
  'unknown',
])

export interface AskAiLogContext {
  id: string
  label: string
  statusKind: AskAiLogStatusKind
  status?: number | null
}

export interface AskAiSlot {
  question: string
  placeholder?: string
  log?: AskAiLogContext
}

export interface AskAiLogSummaryInput {
  response_status?: number | null
  api_id?: string | null
  example_id?: string | null
  example_name?: string | null
  matched_rule?: string | null
}

/** 按日志真实状态与命中结果分类，决定默认预填提问与底部占位提示。 */
export function classifyLogStatusForAi(detail: AskAiLogSummaryInput): AskAiLogStatusKind {
  const status = typeof detail.response_status === 'number' && Number.isFinite(detail.response_status)
    ? detail.response_status
    : null
  const hasApi = Boolean(detail.api_id && String(detail.api_id).trim())
  const hasExampleId = Boolean(detail.example_id && String(detail.example_id).trim())
  const hasExample = hasExampleId || Boolean(detail.example_name && String(detail.example_name).trim())
  const rule = typeof detail.matched_rule === 'string' ? detail.matched_rule.trim().toLowerCase() : ''

  if (rule === 'stub_miss' || (hasApi && !hasExampleId && status === 406)) {
    return 'stub_miss'
  }
  if (!hasApi && (status === 404 || rule === 'miss')) {
    return 'route_miss'
  }
  if (status != null && status >= 500) {
    return 'server_error'
  }
  if (status != null && status >= 400) {
    return hasExample ? 'client_error_hit' : 'client_error_miss'
  }
  if (status != null && status >= 200 && status < 400 && (hasExample || hasApi)) {
    return 'success_hit'
  }
  return 'unknown'
}

/** 构造安全的日志上下文短标签：只使用白名单方法/协议与数字状态码，避免拼入用户可控路径或模板名。 */
export function buildSafeLogMethodSummary(
  method?: string | null,
  protocol?: string | null,
  status?: number | null,
): string {
  const rawMethod = (method || '').trim().toUpperCase()
  const rawProto = (protocol || '').trim().toUpperCase()
  const verb = /^[A-Z]{2,12}$/.test(rawMethod)
    ? rawMethod
    : /^[A-Z0-9]{2,10}$/.test(rawProto)
      ? rawProto
      : ''
  const code = typeof status === 'number' && Number.isInteger(status) && status >= 100 && status <= 599
    ? String(status)
    : ''
  return [verb, code].filter(Boolean).join(' ')
}

function cleanLogContext(raw: unknown): AskAiLogContext | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const rec = raw as Record<string, unknown>
  const id = typeof rec.id === 'string' ? rec.id.trim() : ''
  if (!id || !UUID_RE.test(id)) return null
  const label = typeof rec.label === 'string' ? rec.label.trim().slice(0, ASK_AI_LOG_LABEL_LIMIT) : ''
  if (!label) return null
  const rawKind = typeof rec.statusKind === 'string' ? rec.statusKind.trim() : ''
  const statusKind: AskAiLogStatusKind = VALID_STATUS_KINDS.has(rawKind)
    ? (rawKind as AskAiLogStatusKind)
    : 'unknown'
  const status = typeof rec.status === 'number' && Number.isInteger(rec.status) && rec.status >= 100 && rec.status <= 599
    ? rec.status
    : null
  return { id, label, statusKind, status }
}

export interface AskAiStorage {
  getItem(key: string): string | null
  removeItem(key: string): void
}

function defaultStorage(): AskAiStorage | null {
  try {
    return typeof sessionStorage === 'undefined' ? null : sessionStorage
  } catch {
    return null
  }
}

function removeQuietly(storage: AskAiStorage | null): void {
  if (!storage) return
  try {
    storage.removeItem(ASK_AI_STORAGE_KEY)
  } catch {
    /* 隐私模式/被禁用：消费失败不影响本次草稿 */
  }
}

/** 只读解析；不删除。坏 JSON 或既无问题也无有效日志上下文时返回 null。 */
export function readAskAiSlot(
  storage: AskAiStorage | null = defaultStorage(),
): AskAiSlot | null {
  if (!storage) return null
  let raw: string | null = null
  try {
    raw = storage.getItem(ASK_AI_STORAGE_KEY)
  } catch {
    return null
  }
  if (!raw) return null
  try {
    const parsed: unknown = JSON.parse(raw)
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return null
    const record = parsed as Record<string, unknown>
    const question = typeof record.question === 'string'
      ? record.question.trim()
      : ''
    const placeholder = typeof record.placeholder === 'string'
      ? record.placeholder.trim().slice(0, ASK_AI_PLACEHOLDER_LIMIT)
      : ''
    const log = cleanLogContext(record.log)
    if (!question && !log) return null
    const slot: AskAiSlot = { question }
    if (placeholder) slot.placeholder = placeholder
    if (log) slot.log = log
    return slot
  } catch {
    return null
  }
}

/** 读取并删除（一次性）；坏数据也删除，避免每次打开都重试同一份脏值。 */
export function consumeAskAiSlot(
  storage: AskAiStorage | null = defaultStorage(),
): AskAiSlot | null {
  const slot = readAskAiSlot(storage)
  removeQuietly(storage)
  return slot
}

/** 问题超预算时截断，绝不把内容原样塞进输入框。 */
export function buildAskAiDraft(
  slot: AskAiSlot,
  limit: number = ASK_AI_DRAFT_LIMIT,
): string {
  const question = (slot.question || '').trim()
  if (!question) return ''
  const budgetLimit = Math.max(1, Math.floor(limit))
  return question.slice(0, budgetLimit)
}

/**
 * 把转交问题合并进已有草稿：已有内容在前、转交问题在后，整体不超过预算。
 * 无已有草稿时等价于 buildAskAiDraft。
 */
export function mergeAskAiDraft(
  current: string,
  handoff: string,
  limit: number = ASK_AI_DRAFT_LIMIT,
): string {
  const existing = (current || '').trim()
  const incoming = (handoff || '').trim()
  const budgetLimit = Math.max(1, Math.floor(limit))
  if (!existing) return incoming.slice(0, budgetLimit)
  if (!incoming) return existing.slice(0, budgetLimit)
  const separator = '\n\n'
  const budget = budgetLimit - existing.length - separator.length
  if (budget <= 0) return existing.slice(0, budgetLimit)
  return `${existing}${separator}${incoming.slice(0, budget)}`
}

/** 面板打开时调用：返回可直接赋给输入框的草稿（兼容旧调用方）。 */
export function consumeAskAiDraft(
  storage: AskAiStorage | null = defaultStorage(),
): string | null {
  const slot = consumeAskAiSlot(storage)
  if (!slot) return null
  const draft = buildAskAiDraft(slot)
  return draft || null
}

/** 面板打开时调用：返回完整的日志上下文、占位提示与截断后草稿。 */
export function consumeAskAiHandoff(
  storage: AskAiStorage | null = defaultStorage(),
): AskAiSlot | null {
  const slot = consumeAskAiSlot(storage)
  if (!slot) return null
  return {
    question: buildAskAiDraft(slot),
    placeholder: slot.placeholder,
    log: slot.log,
  }
}
