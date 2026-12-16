/**
 * 统一 AI 助手入口：页面桥。
 *
 * 两类页面（示例编辑器 / 数据银行操作弹窗）在可见时注册为 provider，dock 发送时
 * 通过 `currentState()` 取**实时** page_state；卡片写回时 `apply()` 扫描全部同 kind
 * provider：bank_op 按 operation_id（编辑）/ project_id（新建）匹配，page_token 优先
 * 用于消歧、未命中回落实体匹配；example_editor 仍走严格 id + token 匹配。不匹配或
 * 多实例无法消歧就失败关闭，绝不把 A 页面的结果写进 B 页面。
 *
 * 变量推荐是另一条通道（§3.5）：
 * `addCaptureSuggestions`：命中同操作 provider → 只追加**未保存草稿行**；
 * SQL 不一致先返回 `stale`，由调用方确认后带 `force` 重试；实体不匹配 →
 * `mismatch`；没有弹窗 → handoff + 跳转工作台。
 * `openBankOpSettings`：命中 provider 时**只聚焦变量区，不写草稿**；
 * 无 provider 时 handoff 只带目标 id / 空 SQL / 空建议。
 * 任何路径都不自动保存、不调用变量写入端点、不静默覆盖表单 SQL。
 * `getCaptureVars` / `focusCaptureArea` 是前端补充，只服务推荐预览与聚焦，
 * 不进入 `page_state`。
 *
 * fix 严格 apply 增加 project_id 判据（F1，assistantPageMatch.strictMatch）；
 * page_token 生成三段兜底（F2，makePageToken）；跳转 seam 收成单一注入对象（M3）。
 *
 * cd frontend && node --experimental-strip-types scripts/assistant-page-bridge.test.mts
 * cd frontend && node --experimental-strip-types scripts/page-state-contract.test.mts
 * cd frontend && npm test && npm run build
 * ===========================================================================
 */
import { computed, markRaw, ref } from 'vue'
import { defineStore } from 'pinia'

import type { CaptureSuggestion } from '../utils/bankOpFormApply.ts'
import {
  matchBankOp,
  matchBankOpForDraft,
  matchExampleEditor,
  type PageKind,
  type PageIdentity,
} from '../utils/assistantPageMatch.ts'
import {
  useAssistantHandoffStore,
  type BankOpHandoffPayload,
  type BankOpPrefillFields,
} from './assistantHandoff.ts'
export type { PageKind, PageIdentity }

export type ApplyMode = 'buffer' | 'save' | 'trial' | 'fill' | 'fill_run'

/** 请求级页面状态：键集合与后端 page_state.py 的两个 Pydantic 模型对齐。 */
export interface PageState extends PageIdentity {
  kind: PageKind
  page_token: string
  project_id: string
  current_body?: string
  current_sql?: string
  response_format?: 'json' | 'text'
  selection?: { text: string } | null
  sample_vars?: Record<string, Record<string, string>>
  name?: string
  readonly: boolean
  /**
   * 页面缓冲/表单是否有未保存修改（Ruling 12）。可选：example_editor 可不上报；
   * 随 page_state 一起上报后端时后端 Pydantic 会忽略该额外字段。
   */
  dirty?: boolean
}

export interface ApplyResult { ok: boolean; reason?: string }

/**
 * 页面匹配的单一出口：ActionCard 一次 computed 消费全部结论，
 * 不再另行读 `currentState()`（任意 kind 的栈顶会把只读/可写判据张冠李戴）。
 *
 * `matched`：唯一命中且该 provider 有 apply 函数（`matchesCard` 即它的薄封装）。
 * `state`：唯一命中者的同一份 readState 结果（含 bridge 注入的 page_token）；
 * 未命中 / 多命中 / provider 无 apply 时为 null。
 * `hasProvider`：该 kind 下 readState 非空候选数 > 0（覆盖 mismatch 与 ambiguous）。
 */
export interface PageMatch {
  matched: boolean
  state: PageState | null
  hasProvider: boolean
}

export interface CaptureDraftResult {
  added: number
  skipped: number
  conflictNames: string[]
  invalidNames: string[]
}

/** 写回载荷保持 flat：整单 fields 与展示元数据只是 pass-through，不引入 identity 嵌套。 */
export interface ApplyPayload extends PageIdentity {
  body?: string
  sql?: string
  fields?: BankOpPrefillFields
  page_token_hint?: string | null
  display?: { name?: string; datasource?: string } | null
}

export interface BankOpDraftPayload extends PageIdentity {
  project_id: string
  sql: string
  suggestions: CaptureSuggestion[]
  fields?: BankOpPrefillFields
  page_token_hint?: string | null
  display?: { name?: string; datasource?: string } | null
}

export interface PageProvider {
  kind: PageKind
  label: string
  getState: () => PageState | null
  apply: (mode: ApplyMode, payload: ApplyPayload) => Promise<ApplyResult>
  addCaptureDrafts?: (payload: BankOpDraftPayload, opts?: { force?: boolean }) => Promise<CaptureDraftResult>
  getCaptureVars?: () => string[]
  focusCaptureArea?: () => void
}

interface RegisteredPage {
  id: string
  token: string
  provider: PageProvider
}

/**
 * M3：跳转副作用收成**单一注入对象** —— 之前是两个模块级
 * 可变函数（set/reset），默认路径只有源码断言、没有行为断言。现在只有这一个
 * seam：守卫替换 `push`，生产代码与守卫都经由同一对象跳转。
 * 生产路径仍走 router.push —— 动态 import 懒加载，是因为 node 下静态导入
 * `@/router` 会在 createWebHistory 阶段直接读 window 而炸掉；浏览器里
 * main.ts 已静态加载过同一模块，无额外请求。
 */
/**
 * R50：一次导航的最终结果（卡片消费后决定是否提示/清 handoff）。
 *
 * R19-b：`outcome` 只表达「要不要按失败处理」。
 * vue-router 的 NavigationFailure 不能一律 blocked：
 * duplicated(16)：已经在目标路由，等价成功；
 * cancelled(8)：被更新的一次导航接替，旧调用不得写失败结果；
 * aborted(4)/false/throw 才是真正的失败信号。
 */
export interface WorkbenchNavigationResult {
  project_id: string
  path: string
  outcome: 'ok' | 'blocked' | 'failed'
  reason?: string
}

/** vue-router NavigationFailureType 的公开稳定值（避免 store 静态依赖 router）。 */
const NAV_CANCELLED = 8
const NAV_DUPLICATED = 16

function navigationFailureType(value: unknown): number | null {
  if (!value || typeof value !== 'object') return null
  const type = (value as { type?: unknown }).type
  return typeof type === 'number' ? type : null
}

/**
 * 卡片是否应把导航结果当成失败（提示 + 清 handoff）。
 *
 * 抽成纯函数供守卫真跑：ok（含 duplicated）且项目一致 → false；
 * 无结果（type=8 被更新导航接替、未写结果）→ false；blocked/failed → true。
 * `project_id` 目前恒等于请求项目，项目比较是防御性分支（P3-1 已知）。
 */
export function navigationNeedsRecovery(
  result: WorkbenchNavigationResult | null,
  cardProjectId: string | null | undefined,
): boolean {
  if (!result) return false
  if (result.outcome !== 'ok') return true
  return Boolean(cardProjectId) && result.project_id !== cardProjectId
}

/** 单一跳转 seam：push + 最终落点项目读取（后者只在 push resolve 之后调用）。 */
const workbenchNavigation: { push: (path: string) => Promise<unknown>; currentProjectId: () => Promise<string | null> } = {
  push: async (path) => {
    const { default: router } = await import('@/router')
    return router.push(path)
  },
  currentProjectId: async () => {
    const { default: router } = await import('@/router')
    const raw = router.currentRoute.value.params.id
    const value = Array.isArray(raw) ? raw[0] : raw
    const id = typeof value === 'string' ? value.trim() : ''
    return id || null
  },
}
const defaultWorkbenchPush = workbenchNavigation.push
const defaultCurrentProjectId = workbenchNavigation.currentProjectId

let pendingNavigationResult: WorkbenchNavigationResult | null = null
let navigationSeq = 0

export function consumeNavigationResult(): WorkbenchNavigationResult | null {
  const value = pendingNavigationResult
  pendingNavigationResult = null
  return value
}

export function setWorkbenchNavigatorForTest(
  fn: ((path: string) => Promise<unknown>) | null,
  currentProjectId?: (() => Promise<string | null>) | null,
): void {
  workbenchNavigation.push = fn ?? defaultWorkbenchPush
  workbenchNavigation.currentProjectId = currentProjectId ?? defaultCurrentProjectId
  pendingNavigationResult = null
  navigationSeq = 0
}
export function resetWorkbenchNavigatorForTest(): void {
  workbenchNavigation.push = defaultWorkbenchPush
  workbenchNavigation.currentProjectId = defaultCurrentProjectId
  pendingNavigationResult = null
  navigationSeq = 0
}

async function navigateToWorkbench(projectId: string): Promise<void> {
  const mySeq = ++navigationSeq
  const path = `/projects/${projectId}/workbench`
  let outcome: WorkbenchNavigationResult['outcome'] = 'ok'
  let reason: string | undefined
  let pushed: unknown
  try {
    pushed = await workbenchNavigation.push(path)
  } catch {
    // 路由被权限/导航守卫拦下：提示由卡片负责，handoff 保留在内存里，
    // 不能静默丢弃。ActionCard 消费结果后统一提示并清理。
    outcome = 'failed'
    reason = 'navigation_error'
  }
  // R19-b：await 期间已有更新的导航开始 → 让赢家写结果，旧调用一律不覆盖。
  if (mySeq !== navigationSeq) return
  if (reason !== 'navigation_error') {
    if (pushed === false) {
      outcome = 'blocked'
      reason = 'cancelled'
    } else {
      const failureType = navigationFailureType(pushed)
      if (failureType === NAV_DUPLICATED) {
        // 已在目标路由：导航目标已达成，按成功处理（不提示、不清 handoff）。
        outcome = 'ok'
      } else if (failureType === NAV_CANCELLED) {
        // 被更新的一次导航接替：本次不写结果；赢家（若有）会写。
        return
      } else if (pushed !== undefined && pushed !== true) {
        // aborted(4) 或其它 NavigationFailure：真正被守卫拦下。
        outcome = 'blocked'
        reason = 'navigation_failure'
      }
    }
  }
  if (outcome === 'ok') {
    try {
      const current = await workbenchNavigation.currentProjectId()
      // 读不到最终路由（守卫环境没有真实 router）时不误报；读到且与目标
      // 项目不一致 → 说明守卫把用户带到了别的项目，按 blocked 处理。
      if (current !== null && current !== projectId) {
        outcome = 'blocked'
        reason = 'project_mismatch'
      }
    } catch {
      // 读最终路由失败不能把已经成功的跳转判成失败（避免误报）。
    }
  }
  // 读最终项目期间又开始了新导航：仍然让赢家写。
  if (mySeq !== navigationSeq) return
  pendingNavigationResult = {
    project_id: projectId,
    path,
    outcome,
    ...(reason ? { reason } : {}),
  }
}

/**
 * F2：page_token 生成三段兜底，任何一段异常都不让注册抛错。
 * ① crypto.randomUUID()（secure context 优先）；
 * ② crypto.getRandomValues() 组 UUID 形态（默认 http://服务器IP 有它）；
 * ③ 单调递增 + 安全随机混合的纯字符串（crypto 整体缺失时）。
 * 任何路径长度 ≤64（Global Constraints 的 page_token 上限），同 id 仍复用。
 */
let tokenFallbackSeq = 0
function uuidFromRandomValues(bytes: Uint8Array): string {
  const hex = Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('')
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-4${hex.slice(13, 16)}-a${hex.slice(17, 20)}-${hex.slice(20, 32)}`
}
function makePageToken(): string {
  try {
    const c = globalThis.crypto
    if (c && typeof c.randomUUID === 'function') return c.randomUUID().slice(0, 64)
    if (c && typeof c.getRandomValues === 'function') {
      const bytes = new Uint8Array(16)
      c.getRandomValues(bytes)
      return uuidFromRandomValues(bytes)
    }
  } catch {
    // randomUUID/getRandomValues 在非安全上下文或被策略拦截时可能抛错：落兜底。
  }
  // 纯字符串兜底：单调递增保证同进程内不碰撞，随机后缀降低跨会话重合。
  tokenFallbackSeq += 1
  let rand = ''
  try {
    const c = globalThis.crypto
    if (c && typeof c.getRandomValues === 'function') {
      const bytes = new Uint8Array(8)
      c.getRandomValues(bytes)
      rand = Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('')
    }
  } catch { /* 没有加密源也能用单调序列，注册不抛错 */ }
  return `pt-${tokenFallbackSeq.toString(36)}-${rand || Date.now().toString(36)}`.slice(0, 64)
}

export const useAssistantPageBridgeStore = defineStore('assistantPageBridge', () => {
  /** 注册顺序即优先级：数组末尾是栈顶。 */
  const pages = ref<RegisteredPage[]>([])
  /** 同一 id 首次注册时生成的 token：名称变化重注册不打断卡片绑定。 */
  const tokensById = new Map<string, string>()

  /**
   * getState 可能在组件卸载/半初始化时抛错或返回 null；跳过而不是让整条发送链 500。
   * 每次都重新调用（不缓存状态），保证正文/选区/SQL 是当下这一刻的值。
   */
  function readState(entry: RegisteredPage): (PageState & { page_token: string }) | null {
    try {
      const state = entry.provider.getState()
      if (!state) return null
      // page_token 由 bridge 生成并注入，是匹配判据的唯一真源，不信任 provider 自报。
      return { ...state, page_token: entry.token }
    } catch {
      return null
    }
  }

  /** 响应式 chip：注册/注销、getState 变为 null 都会立刻反映到 dock 顶部。 */
  const active = computed(() => {
    for (let i = pages.value.length - 1; i >= 0; i--) {
      const entry = pages.value[i]
      if (readState(entry)) return { kind: entry.provider.kind, label: entry.provider.label }
    }
    return null
  })

  /** 设计 §5 的调用形态是 `activePage()`；值来自上面的 computed，不是每次手算。 */
  function activePage(): { kind: PageKind; label: string } | null {
    return active.value
  }

  function currentState(): PageState | null {
    for (let i = pages.value.length - 1; i >= 0; i--) {
      const state = readState(pages.value[i])
      if (state) return state
    }
    return null
  }

  /**
   * 统一候选收集（Ruling 12）：apply 与 matchesCard **共用这一份**，避免两套
   * 手写匹配漂移。
   *
   * 收集顺序倒序 = 栈顶优先；只有 readState 非空的 provider 才算候选。
   * payload 带非空 page_token 时先在候选里按 token 收敛（命中才收敛，未命中
   * 回落实体匹配）；随后用 match 纯函数做实体匹配。0/1/>1 个命中分别交给
   * 调用方映射为 mismatch / 唯一命中 / ambiguous（绝不猜）。
   */
  function matchProviders(
    kind: PageKind,
    payload: PageIdentity,
  ): {
    reason: 'no_provider' | 'mismatch' | 'ambiguous' | null
    matched: Array<{ entry: RegisteredPage; state: PageState & { page_token: string } }>
  } {
    const candidates: Array<{ entry: RegisteredPage; state: PageState & { page_token: string } }> = []
    for (let i = pages.value.length - 1; i >= 0; i--) {
      const entry = pages.value[i]
      if (entry.provider.kind !== kind) continue
      const state = readState(entry)
      if (state) candidates.push({ entry, state })
    }
    if (candidates.length === 0) return { reason: 'no_provider', matched: [] }

    let pool = candidates
    const token = payload.page_token
    if (typeof token === 'string' && token.length > 0) {
      const byToken = candidates.filter((c) => c.entry.token === token)
      if (byToken.length > 0) pool = byToken
    }
    const matched = pool.filter((c) => (kind === 'example_editor'
      ? matchExampleEditor(c.state, payload)
      : matchBankOp(c.state, payload)))
    if (matched.length === 0) return { reason: 'mismatch', matched }
    if (matched.length > 1) return { reason: 'ambiguous', matched }
    return { reason: null, matched }
  }

  /**
   * 同一实体的多个弹窗实例：按栈顶优先；调用方显式给 page_token 时用它消歧
   * （不要求与 provider 相等，交给 draft 匹配）。
   */
  function bankOpForDraft(
    want: PageIdentity,
  ): { entry: RegisteredPage; state: PageState } | null {
    const candidates: Array<{ entry: RegisteredPage; state: PageState }> = []
    for (let i = pages.value.length - 1; i >= 0; i--) {
      const entry = pages.value[i]
      if (entry.provider.kind !== 'bank_op') continue
      const state = readState(entry)
      if (state && matchBankOpForDraft(state, want)) candidates.push({ entry, state })
    }
    if (candidates.length === 0) return null
    const token = want.page_token
    if (token) {
      const hit = candidates.find((c) => c.entry.token === token)
      if (hit) return hit
    }
    return candidates[0]
  }

  function currentCaptureVars(): string[] {
    for (let i = pages.value.length - 1; i >= 0; i--) {
      const entry = pages.value[i]
      if (entry.provider.kind !== 'bank_op') continue
      if (!readState(entry)) continue
      try {
        return entry.provider.getCaptureVars?.() ?? []
      } catch {
        return []
      }
    }
    return []
  }

  function registerPage(id: string, provider: PageProvider): () => void {
    let token = tokensById.get(id)
    if (!token) {
      // F2：makePageToken 内部三段兜底，任何环境都不让注册抛错。
      token = makePageToken()
      tokensById.set(id, token)
    }
    // markRaw：ref 默认会深度代理数组元素，注销闭包里 `p === entry` 会因此
    // 永远为 false（实测：off() 后 activePage 仍是旧 provider）。registry 是
    // 纯元数据，不需要深层响应；只让数组本身的增删触发 computed 重算。
    const entry = markRaw<RegisteredPage>({ id, token, provider })
    // 同一 id 重复注册 = 覆盖（新 provider 置顶），旧句柄随即失效。
    const index = pages.value.findIndex((p) => p.id === id)
    if (index >= 0) pages.value.splice(index, 1)
    pages.value.push(entry)
    let active = true
    return () => {
      if (!active) return
      active = false
      const at = pages.value.findIndex((p) => p === entry)
      if (at >= 0) pages.value.splice(at, 1)
      // 只有最后一个同名注册被注销时才清 token；名称变化重注册不打断绑定。
      if (!pages.value.some((p) => p.id === id)) tokensById.delete(id)
    }
  }

  /**
   * 页面匹配单一出口：内部只扫一次 `matchProviders`，
   * ActionCard 用它一次拿到 matched / state / hasProvider，`matchesCard`
   * 只是 `.matched` 的薄封装（不得再自己扫一遍）。
   */
  function matchPage(kind: PageKind, identity: PageIdentity): PageMatch {
    const { reason, matched } = matchProviders(kind, identity)
    const hasProvider = reason !== 'no_provider'
    const hit = matched.length === 1 ? matched[0] : null
    if (hit === null || typeof hit.entry.provider.apply !== 'function') {
      return { matched: false, state: null, hasProvider }
    }
    return { matched: true, state: hit.state, hasProvider }
  }

  function matchesCard(kind: PageKind, card: PageIdentity): boolean {
    // 唯一命中且该 provider 可写回才算匹配；双开同实体时 false，ActionCard
    // 改走「打开并填入」handoff（Ruling 12）。
    return matchPage(kind, card).matched
  }

  /**
   * 是否有页面带未保存修改。
   *
   * 扫描所有 readState 非空的 provider；exceptToken 用来排除「即将写回/已由
   * 调用方处理」的那个实例，避免自己把自己判成冲突。
   */
  function hasDirtyOverlay(exceptToken?: string): boolean {
    for (let i = pages.value.length - 1; i >= 0; i--) {
      const entry = pages.value[i]
      if (exceptToken !== undefined && entry.token === exceptToken) continue
      const state = readState(entry)
      if (state && state.dirty === true) return true
    }
    return false
  }

  async function apply(kind: PageKind, mode: ApplyMode, payload: ApplyPayload): Promise<ApplyResult> {
    try {
      // 匹配与写回共用同一次 getState 结果：候选收集时每个 provider 各读一次，
      // 命中后直接用它，不再二次读取（防止匹配 A、写回时已切到 B）。
      const { reason, matched } = matchProviders(kind, payload)
      if (reason !== null) return { ok: false, reason }
      const hit = matched[0]
      if (typeof hit.entry.provider.apply !== 'function') return { ok: false, reason: 'no_handler' }
      return await hit.entry.provider.apply(mode, payload)
    } catch {
      return { ok: false, reason: 'apply_failed' }
    }
  }

  async function addCaptureSuggestions(
    payload: BankOpDraftPayload & { page_token?: string; force?: boolean },
  ): Promise<'added' | 'stale' | 'mismatch' | 'navigated'> {
    // R50：每次动作先作废上一轮的一次性结果，避免「命中 provider 未跳转」
    // 时把别的动作留下的 blocked/failed 结果误报给本卡片。
    pendingNavigationResult = null
    const hit = bankOpForDraft(payload)
    if (!hit) {
      // 只要存在 bank_op provider 却不匹配 → mismatch（卡片给「打开对应操作」）；
      // 完全没有弹窗 → handoff + 跳转，由工作台消费后打开目标操作。
      const hasBankOp = pages.value.some((p) => p.provider.kind === 'bank_op' && readState(p))
      if (hasBankOp) return 'mismatch'
      const handoff = useAssistantHandoffStore()
      handoff.setBankOpDraft(toHandoff(payload))
      await navigateToWorkbench(payload.project_id)
      return 'navigated'
    }
    const currentSql = (hit.state.current_sql ?? '').trim()
    if (currentSql && currentSql !== (payload.sql ?? '').trim() && !payload.force) {
      // SQL 已变：变量路径可能整批失效。不覆盖、不保存，只让调用方确认后带 force 重试。
      return 'stale'
    }
    try {
      if (typeof hit.entry.provider.addCaptureDrafts !== 'function') {
        return 'mismatch'
      }
      await hit.entry.provider.addCaptureDrafts(toHandoff(payload), { force: !!payload.force })
      return 'added'
    } catch {
      return 'mismatch'
    }
  }

  async function openBankOpSettings(payload: BankOpDraftPayload): Promise<'navigated'> {
    // R50：同 addCaptureSuggestions —— 命中 provider 不跳转时 consume 必须为空。
    pendingNavigationResult = null
    const hit = bankOpForDraft(payload)
    if (hit) {
      try {
        hit.entry.provider.focusCaptureArea?.()
      } catch {
        /* 聚焦失败不影响返回值：弹窗已经打开，用户可自行滚到变量区 */
      }
      return 'navigated'
    }
    // 设计 §5 / R25：只带目标 id，不带卡片 SQL / 建议，保证「打开」不写任何草稿。
    const handoff = useAssistantHandoffStore()
    handoff.setBankOpDraft({
      ...toHandoff(payload),
      sql: '',
      suggestions: [],
    })
    await navigateToWorkbench(payload.project_id)
    return 'navigated'
  }

  /** 去掉 bridge 内部字段（force / page_token），只留 handoff 契约字段。 */
  function toHandoff(p: BankOpDraftPayload): BankOpHandoffPayload {
    return {
      project_id: p.project_id,
      datasource_id: p.datasource_id ?? null,
      operation_id: p.operation_id ?? null,
      sql: p.sql,
      suggestions: p.suggestions,
      ...(p.fields ? { fields: p.fields } : {}),
      ...(p.page_token_hint !== undefined ? { page_token_hint: p.page_token_hint } : {}),
      ...(p.display !== undefined ? { display: p.display } : {}),
    }
  }

  return {
    pages,
    registerPage,
    activePage,
    currentState,
    currentCaptureVars,
    hasDirtyOverlay,
    matchPage,
    matchesCard,
    apply,
    addCaptureSuggestions,
    openBankOpSettings,
  }
})
