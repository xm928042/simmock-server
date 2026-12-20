/**
 * 全局 AI 助手面板的状态。
 *
 * 设计口径（spec D2/M8）：会话跟着人走，全局一条 —— 面板在任何页面打开都
 * 接着上次的对话，只有用户主动「新开会话」才断开。上下文（当前页面 / 项目 /
 * 接口）随每次发送带走，不随会话保存。
 *
 * 这里只存**原始**结果（内容、锚点、路由名、错误码），不存任何文案：
 * 展示层按当前界面语言取 i18n 键，切换语言时已渲染的消息也跟着换。
 */
import { defineStore } from 'pinia'
import { reactive, ref } from 'vue'
import { ElMessage } from 'element-plus'

import api from '@/api/client'

import {
  applyDeleteAction,
  applyProjectAction,
  applySqlAction,
  applyTemplateAction,
  createAssistantConversation,
  fetchAssistantMessages,
  getAIPermissions,
  getAssistantConfig,
  grantAssistantAction,
  issueConfirmToken,
  listAssistantConversations,
  previewDeleteTargets,
  previewProjectCreate,
  previewSqlOperation,
  previewTemplateApply,
  putAIPermissions,
  streamAssistant,
  undoAssistantAction,
  type ActionCardState,
  type AIPermissions,
  type AssistantCitation,
  type AssistantConfig,
  type AssistantContext,
  type AssistantConversation,
  type AssistantMessage,
  type AssistantMessageImage,
  type AssistantNavigate,
  type TemplatePayload,
} from '@/api/aiAssistant'
import { currentLocaleTag, i18n } from '@/locales'
import { buildSqlCardRequest, parsePreSteps, routeDiffCard } from '@/utils/assistantActionRoute'
import { emitAssistantApplied } from '@/utils/assistantApplied'
import {
  permissionActionsFrom,
  planBadgesFromMeta,
  toChatItem,
  type PermissionAction,
  type PlanBadgeItem,
} from '@/utils/assistantChatItem'
import { shouldSkipPageHydrate } from '@/utils/assistantPageMatch'
import { buildAssistantStreamContext } from '@/utils/assistantStreamContext'
import { useAssistantPageBridgeStore } from './assistantPageBridge'

export { planBadgesFromMeta, toChatItem }

/**
 * plain object/array 的递归深拷贝 + 深冻结（H1）。
 *
 * 只冻结根与 items 挡不住条目**内部**的嵌套字段：`item.meta.x = …`、
 * `item.meta.list.push(…)` 仍可改，请求体同样会被污染。这里按值复制
 * plain object / array 再逐层 Object.freeze；非 plain 对象（Date、类实例、
 * 浏览器对象）原样返回，不冻结也不复制——上下文约定只承载 JSON 形态数据。
 *
 * 循环引用用 Map<原对象, 副本> 防护：再次遇到同一对象直接返回已建副本，
 * 不会无限递归；冻结顺序是先子后父，最终所有副本都可冻结。
 */
function deepFreezeCopy(
  value: unknown,
  seen: Map<object, unknown> = new Map(),
): unknown {
  if (value === null || typeof value !== 'object') return value
  const source = value as object
  if (seen.has(source)) return seen.get(source)
  if (Array.isArray(value)) {
    const copy: unknown[] = []
    seen.set(source, copy)
    for (const item of value) copy.push(deepFreezeCopy(item, seen))
    return Object.freeze(copy)
  }
  const proto = Object.getPrototypeOf(source)
  if (proto !== Object.prototype && proto !== null) return value
  const copy: Record<string, unknown> = Object.create(proto)
  seen.set(source, copy)
  for (const key of Object.keys(source)) {
    copy[key] = deepFreezeCopy((source as Record<string, unknown>)[key], seen)
  }
  return Object.freeze(copy)
}

/**
 * 深拷贝并**递归深冻结**一份上下文快照（F1 + H1）。
 *
 * 只做深拷贝挡不住「对象引用不变、就地改写字段」：有人若在 submit 取到
 * turnContext 之后插入 `turnContext.project_id = store.context.project_id`，
 * 静态守卫（只钉住赋值出现过）照绿，请求体却已经换项目。递归冻结后，这类
 * 改写（含嵌套字段/数组）在本模块的严格模式下直接抛 TypeError；不支持抛错
 * 的宽松环境里写冻结对象也静默无效——两条路径都到不了请求体。
 *
 * dock 的 submit 与 store 的 send 入口都经这里取快照。
 */
export function freezeAssistantContext(
  source: AssistantContext | null | undefined,
): AssistantContext | null {
  if (!source) return null
  return deepFreezeCopy(source) as AssistantContext
}

/**
 * H7：旧授权卡（刷新/历史/升级前消息，没有 replayOpts）的兜底上下文。
 *
 * 卡片自带生成时的 project_id 时，用它构造**最小** turnContext：只含
 * 项目归属，route 留空（不知道用户当初在哪一页），api_id 为 null。
 * 刻意不接收、也不读取当前 store.context —— 用户可能早已切到别的项目，
 * 用当前上下文重放等于把旧轮次发错项目。
 *
 * project_id 非法（缺失/0/负数/非整数）返回 null，由调用方提示重新发送。
 */
export function buildReplayFallbackContext(
  card: { project_id?: string | null },
): AssistantContext | null {
  const projectId = typeof card?.project_id === 'string' ? card.project_id.trim() : ''
  if (!projectId) return null
  return freezeAssistantContext({
    route: '',
    items: [],
    project_id: projectId,
    api_id: null,
  })
}
export type { PermissionAction, PlanBadgeItem }

/** 面板里的一条消息；本地乐观插入的用户消息还没有服务端 id。 */
export interface ChatItem {
  id: string | null
  role: 'user' | 'assistant'
  content: string
  citations: AssistantCitation[]
  navigate: AssistantNavigate | null
  /**
   * `null` = 无错误；
   * `''`   = 失败但后端没给文案（网络中断 / 帧损坏），展示层回落通用文案；
   * 其它   = 错误码（ai_not_configured / llm_failed）或后端已本地化的文案。
   */
  error: string | null
  /** 生成降级说明（后端已本地化）：与 error 分开，不触发草稿回填。 */
  notice: string | null
  pending: boolean
  /**
   * 非空 = 正在等待首包/规划结果的加载态文案；`pending && !content` 时
   * AssistantMessage 渲染 spinner 胶囊。正文到达后必须置 null。
   */
  loadingText?: string | null
  /** 非空 = 这条消息上挂着确认卡（授权/diff/删除影响），渲染层按 kind 出卡。 */
  action: ActionCardState | null
  /**
   * 消息生命周期：正文 / 动作卡 / 墓碑。
   * 历史恢复按服务端返回的 kind 投影；发送路径在 done.action 到达时置
   * action_card。缺省 undefined 按 text 处理，兼容既有本地乐观气泡。
   */
  kind?: 'text' | 'action_card' | 'tombstone'
  /** 墓碑终态：cancelled 可被 resume 恢复，completed 是终态。 */
  tombstoneStatus?: 'cancelled' | 'completed' | null
  /**
   * 非空 = 这条助手消息由 V2 工作流产生（meta.workflow_task_id）。
   * 本地发送路径恒为 null（dock 在发送后另行挂卡）；历史恢复路径从
   * meta 读回，TaskStepCard 按 id 拉服务端真实状态。
   */
  taskId: string | null
  /* 计划目标申报（targets + context_usage，徽标渲染）。 */
  planTargets: PlanBadgeItem[]
  /* 用户消息附图（本地乐观消息由发送方填，历史消息由服务端返回）。 */
  images?: AssistantMessageImage[]
  /**
   * 本消息被服务端权限开关拒绝的动作。非空时 AssistantMessage 渲染
   * 「去开启」提示卡；历史恢复由纯模块 toChatItem 做白名单过滤。
   */
  permissionDenied: PermissionAction[]
  /** 混合计划任务卡上方展示的权限正文（步骤 + 授权提示）。 */
  permissionMessage?: string
}


/**
 * 服务端消息 → 生命周期的本地投影。
 *
 * 后端是唯一真源：墓碑标记与终态都从 meta 读；旧行没有 kind/action 时
 * 回落 text，行为与改造前一致。`meta.action` 仍然不还原成可点的卡
 * （安全口径不变：确认卡只能由发送路径挂载），但 kind 必须保留
 * 否则历史里的动作卡消息会被当成正文气泡。
 */
function messageLifecycleOf(
  raw: AssistantMessage,
): Pick<ChatItem, 'kind' | 'tombstoneStatus'> {
  const meta = (raw.meta ?? {}) as Record<string, unknown>
  if (meta.tombstone === true) {
    return {
      kind: 'tombstone',
      tombstoneStatus: meta.tombstone_status === 'completed' ? 'completed' : 'cancelled',
    }
  }
  if (meta.kind === 'action_card'
      || (typeof meta.action === 'object' && meta.action !== null)) {
    return { kind: 'action_card', tombstoneStatus: null }
  }
  return { kind: 'text', tombstoneStatus: null }
}


export const useAssistantStore = defineStore('assistant', () => {
  const open = ref(false)
  /**
   * 「打开助手」请求序号：每次 openAssistant 递增。
   *
   * 为什么需要它：日志详情「问 AI」在助手**已经打开**时也要把一次性草稿
   * 塞进输入框；只 watch `open` 的 false→true 不会触发。面板 watch 这个
   * 序号即可在同值 open 下也消费 `simmock:ai-ask`。
   */
  const askRequestSeq = ref(0)
  const pendingManualDraft = ref<string | null>(null)
  const context = ref<AssistantContext | null>(null)
  const conversationId = ref<string | null>(null)
  const messages = ref<ChatItem[]>([])
  const conversations = ref<AssistantConversation[]>([])
  const config = ref<AssistantConfig | null>(null)
  /**
   * 每次 refreshConfig 成功递增：模型下拉据此重拉。
   * 只差「生效配置身份」不够——停用一条非生效配置时 identity 不变，
   * 但可用列表已经变了。
   */
  const configRevision = ref(0)
  const sending = ref(false)
  /* 操作权限浮层与四项开关（默认全关，服务端返回后才写入）。 */
  const permissionsOpen = ref(false)
  const permissionFlags = ref<AIPermissions>({
    allow_create: false,
    allow_update: false,
    allow_delete: false,
    allow_datasource_query: false,
  })
  /** 打开浮层时要高亮的动作（来自提示卡 /「去开启」入口）。 */
  const highlightedPermissions = ref<PermissionAction[]>([])
  /** 保存进行中：浮层据此禁用四项开关，避免并发 PUT 丢切换。 */
  const permissionsSaving = ref(false)
  /** GET/PUT 共用序号：只允许最后发起的请求落地，慢响应不得覆盖新状态。 */
  let permissionSeq = 0
  /** 在途保存计数：过期响应也要等最后一个保存结束才解除 saving。 */
  let permissionSavesInFlight = 0

  /** 首次打开面板时拉配置 + 历史，只做一次；失败则下次打开重试。 */
  let bootstrapped = false
  /**
   * 首次 bootstrap 的 in-flight Promise。toggle 只 `void openAssistant()`，
   * 用户可能在 bootstrap 完成前就回车发送；send() 必须等同一个 Promise，
   * 否则会拿 conversationId=null 发请求，随后 bootstrap 载入最近会话、
   * onDone 又指向新建会话 —— 消息数组与 conversationId 错配。
   */
  let bootstrapPromise: Promise<void> | null = null
  /** 会话加载序号：只让最后一次 load 落地，防止慢响应覆盖新选择。 */
  let loadSeq = 0
  /** 在途的会话加载；send 要等它落地后才能取到用户刚选中的会话 id。 */
  let loadPromise: Promise<void> | null = null
  /**
   * 用户在 bootstrap 完成前已经主动选/新建了会话。否则 bootstrap 拉完历史
   * 仍会按「conversationId === null」自动载入最近一条，把用户刚点开的
   * 空会话/另一个会话顶掉。
   */
  let conversationTouched = false
  let controller: AbortController | null = null
  /** 用户新开/切走会话的代数：在途的 ensureConversation 不得把 id 抢回来。 */
  let ensureEpoch = 0
  let ensurePromise: Promise<string> | null = null
  /** 会话列表请求序号：只让最新一次请求落地，旧响应不得覆盖新选择。 */
  let conversationRefreshSeq = 0
  /**
   * 刚建、服务端列表快照尚未包含的会话。默认历史视图收到更早发出的
   * 列表响应时用它兜底，避免把新行冲掉；一旦服务端结果包含该行（或
   * 更晚发出的请求证明它已不存在）就移除。
   */
  const locallyCreated = new Map<string, { row: AssistantConversation; seq: number }>()

  async function refreshConversations(query = ''): Promise<void> {
    const seq = ++conversationRefreshSeq
    const rows = await listAssistantConversations(query)
    // 只让最新一次列表请求落地。否则旧响应晚到会覆盖用户刚做的搜索/选择。
    if (seq !== conversationRefreshSeq) return
    for (const row of rows) locallyCreated.delete(row.id)
    // 搜索结果是该查询的权威视图：命中与否由服务端决定，不混入本地新行。
    if (query.trim()) {
      conversations.value = rows
      return
    }
    // 默认历史视图：请求早于建会话时，它的快照可能还不认识新行——兜底
    // 一次。请求晚于建会话却仍缺行，说明服务端已删除，以服务端为准。
    const missing: AssistantConversation[] = []
    for (const [id, entry] of locallyCreated) {
      if (seq <= entry.seq) missing.push(entry.row)
      locallyCreated.delete(id)
    }
    conversations.value = missing.length ? [...missing, ...rows] : rows
  }

  /**
   * 会话必须在长请求开始前就建立并进历史列表。
   *
   * /v2/plan 与 /stream 都是后端先建会话、落用户消息，再调模型（数秒到
   * 数十秒）。列表若等请求结束才刷新，用户在这段时间点「新开会话」，
   * 服务端已有会话而前端列表仍是旧的——看起来就是刚发的内容丢了。
   * 先用 POST /conversations 建会话：标题立即出现在历史里，后续请求带 id
   * 复用它；即使请求被放弃，会话与用户消息也还能找回。
   */
  async function ensureConversation(
    title: string, selectedConfigId?: string | null,
  ): Promise<string> {
    // 没有在途加载才能直接复用当前会话；有加载时必须等它落地，
    // 否则用户刚点开的 B 会被旧 A 顶掉（loadConversation 在 fetch 后才改 id）。
    if (conversationId.value !== null && loadPromise === null) {
      return conversationId.value
    }
    if (ensurePromise) return ensurePromise
    const epoch = ensureEpoch
    const task = (async () => {
      // 先让首开的 bootstrap 落地。它带着一次列表 refresh；不等它就去建
      // 会话，refresh 的旧快照会把刚插入的新行整份覆盖（历史只剩一条）。
      await bootstrap()
      // 用户刚点了历史会话、消息还在加载：先等它落地再判「有没有会话」，
      // 否则会把这条消息发进一个新会话（与 send 的 pendingLoad 同口径）。
      const pendingLoad = loadPromise
      if (pendingLoad) {
        try {
          await pendingLoad
        } catch {
          // 加载失败按新会话继续；plan/stream 自己会报错。
        }
      }
      // 等待期间用户可能切到了历史会话 B。此时不能再返回 B：本次 plan/
      // stream 会把上一条消息写进 B，而前端又因 planSeq 变化丢弃结果——
      if (epoch === ensureEpoch && conversationId.value !== null) {
        return conversationId.value
      }
      const created = await createAssistantConversation(
        title.trim().slice(0, 50), selectedConfigId,
      )
      // 等 bootstrap 已保证旧列表先落地；仍登记一次本地兜底，覆盖用户在
      // POST 在途期间发起的列表刷新（其快照可能不含这条新会话）。
      locallyCreated.set(created.id, { row: created, seq: conversationRefreshSeq })
      // 历史入口先落地：等待期间用户可能已点「新开会话」，但服务端这条
      // 会话是真实存在的，必须能在历史里找到。
      if (!conversations.value.some((item) => item.id === created.id)) {
        conversations.value = [created, ...conversations.value]
      }
      // 只有用户仍停在欢迎态才接管当前会话；已切走/新开时不能把 id 抢回来。
      if (epoch === ensureEpoch && conversationId.value === null) {
        conversationId.value = created.id
      }
      return created.id
    })()
    ensurePromise = task
    try {
      return await task
    } finally {
      if (ensurePromise === task) ensurePromise = null
    }
  }

  async function ensureConfig(): Promise<void> {
    if (config.value !== null) return
    const convId = conversationId.value
    const next = await getAssistantConfig(
      context.value?.project_id ?? undefined,
      convId ?? undefined,
    )
    // 等待期间可能已载入会话并完成 refreshConfig：旧作用域的结果不能覆盖。
    if (config.value === null && conversationId.value === convId) {
      config.value = next
    }
  }

  /** 个人配置/会话选择改过之后强制重取（面板头部的模型名不能停在旧值）。 */
  async function refreshConfig(): Promise<void> {
    const convId = conversationId.value
    const projectId = context.value?.project_id ?? null
    const next = await getAssistantConfig(
      context.value?.project_id ?? undefined,
      convId ?? undefined,
    )
    // 快速切换会话/项目时，晚到的响应不能把新的配置覆盖回旧作用域。
    if (conversationId.value === convId
        && (context.value?.project_id ?? null) === projectId) {
      config.value = next
      configRevision.value += 1
    }
  }

  function loadConversation(id: string): Promise<void> {
    const seq = ++loadSeq
    const task = (async () => {
      const rows = await fetchAssistantMessages(id)
      // 既有守卫钉住「store 继续调用同一纯函数」：先按 toChatItem 投影，
      // 再按消息 id 叠加生命周期（kind/墓碑终态）。两步分开也让投影模块
      // 保持零依赖——它不能 import 本 store 的任何类型。
      const items: ChatItem[] = rows.map(toChatItem)
      const lifecycleById = new Map(rows.map((m) => [m.id, messageLifecycleOf(m)]))
      for (const item of items) {
        const lifecycle = item.id == null ? undefined : lifecycleById.get(item.id)
        if (lifecycle) Object.assign(item, lifecycle)
      }
      // id 与 messages 必须一起生效：先赋 id 再 await 的话，请求失败会留下
      // 「按钮显示 A、内容是旧会话」；两次快速切换还会被慢响应覆盖。
      if (seq !== loadSeq) return
      conversationId.value = id
      messages.value = items
      // 会话 pinned 的个人配置会影响解析结果（项目链为空时尤为关键）。
      void refreshConfig().catch(() => { /* 失败保持旧值，发送时自有报错 */ })
    })()
    loadPromise = task
    // 用 then 的两个回调清理而不是 finally：finally 会把 rejection 再抛一次，
    // 而这里的派生 Promise 已被丢弃（void），会变成 unhandled rejection。
    void task.then(
      () => { if (loadPromise === task) loadPromise = null },
      () => { if (loadPromise === task) loadPromise = null },
    )
    return task
  }

  async function bootstrap(): Promise<void> {
    // 先复用在途 Promise，再判已完成。bootstrapped 在加载一开始就置 true
    // 用于防重入；若把它放在前面，并发调用方（首开即发送）会拿到
    // `undefined` 而不是在途 Promise，等于没等列表/配置就继续——列表晚到
    // 后被 ensureConversation 的序号作废，历史只剩新建的一条（
    // Playwright 实测：bootstrap enter true true → ensure done null）。
    if (bootstrapPromise) return bootstrapPromise
    if (bootstrapped) return
    bootstrapped = true
    bootstrapPromise = (async () => {
      try {
        await Promise.all([ensureConfig(), refreshConversations()])
        // 首开 = 新会话欢迎态：不自动载最近会话。会话经历史
        // 浮层选择或首次发送建立；关面板重开保留当前会话（D2 口径不变）。
      } catch {
        // 面板照常打开；单条请求的错误已由 axios 拦截器提示过
        bootstrapped = false
      } finally {
        bootstrapPromise = null
      }
    })()
    return bootstrapPromise
  }

  /** 打开面板；传入上下文时覆盖上一次的（每个页面打开都带最新的）。 */
  async function openAssistant(next?: AssistantContext): Promise<void> {
    open.value = true
    askRequestSeq.value += 1
    if (next) context.value = next
    const hadConfig = config.value !== null
    await bootstrap()
    // 管理员可能在别处改过 AI 图片总开关：每次打开面板静默刷新一次，
    // 贴图入口按下发的最新配置显隐（首次打开由 bootstrap 内的 ensureConfig 负责）。
    if (hadConfig) void refreshConfig().catch(() => { /* 失败保持旧值，发送时自有报错 */ })
  }

  /** 带入来自用户手册的预填草稿并打开面板（只预填，不自动发送）。 */
  async function openAssistantWithDraft(draftText: string, next?: AssistantContext): Promise<void> {
    const trimmed = (draftText || '').trim()
    if (trimmed) pendingManualDraft.value = trimmed
    await openAssistant(next)
  }

  function consumePendingManualDraft(): string | null {
    const value = pendingManualDraft.value
    pendingManualDraft.value = null
    return value
  }

  function closeAssistant(): void {
    open.value = false
  }

  /**
   * 打开操作权限浮层。`actions` 非空时高亮对应行（提示卡的
   * 「去开启」），并即时从服务端拉一次真值（其它终端/标签页可能改过）。
   */
  function openAssistantPermissions(actions: PermissionAction[] = []): void {
    highlightedPermissions.value = permissionActionsFrom(actions) ?? []
    permissionsOpen.value = true
    void loadAIPermissions()
  }

  function closeAssistantPermissions(): void {
    permissionsOpen.value = false
    highlightedPermissions.value = []
  }

  /** 读取四项权限；失败保持旧值（首次打开时保持全关，fail closed）。 */
  async function loadAIPermissions(): Promise<void> {
    const seq = ++permissionSeq
    try {
      const next = await getAIPermissions()
      // 读取期间又发起了保存/读取：以更新的那次为准，本次慢回包作废。
      if (seq !== permissionSeq) return
      permissionFlags.value = next
    } catch {
      // 共享 axios 拦截器已提示；这里不把本地旧值改脏。
    }
  }

  /**
   * 保存四项权限：只在服务端返回后写状态；失败回滚旧值并提示。
   * 前端不根据本地开关决定写请求是否发送——服务端仍是唯一强制层。
   */
  async function saveAIPermissions(next: AIPermissions): Promise<boolean> {
    const seq = ++permissionSeq
    const previous = permissionFlags.value
    permissionSavesInFlight += 1
    permissionsSaving.value = true
    try {
      const saved = await putAIPermissions({
        allow_create: next.allow_create === true,
        allow_update: next.allow_update === true,
        allow_delete: next.allow_delete === true,
        allow_datasource_query: next.allow_datasource_query === true,
      })
      // 服务端把非法/缺省值收敛后返回完整快照；以它为准而不是请求体。
      // 已有更新的 GET/PUT 发起时，本次响应不代表用户最新意图，直接丢弃。
      if (seq !== permissionSeq) return false
      permissionFlags.value = saved
      return true
    } catch {
      if (seq === permissionSeq) {
        permissionFlags.value = previous
        ElMessage.error(i18n.global.t('aiAssistant.permissionsSaveFailed'))
      }
      return false
    } finally {
      permissionSavesInFlight -= 1
      if (permissionSavesInFlight === 0) permissionsSaving.value = false
    }
  }

  /**
   * 页面切换后更新上下文，但**不**清空会话（D2 会话跟着人走）。
   * 面板全局唯一，只在打开时取一次上下文会让后续提问还打在上一页的项目上。
   */
  function updateContext(next: AssistantContext): void {
    const prevProject = context.value?.project_id ?? null
    context.value = next
    // 项目变了 → 重新取一次生效配置。两级化后解析已不看项目，
    // 但可用性随个人默认/授权变化，切项目时重取一次成本低且能自愈。
    if ((next.project_id ?? null) !== prevProject && config.value !== null) {
      void refreshConfig().catch(() => { /* 配置拉取失败：保持旧值，发送时自有报错 */ })
    }
  }

  /** 用户主动断开：清空当前会话，下一次发送由后端新建（标题取首条消息）。 */
  function newChat(): void {
    if (sending.value) stop()
    // 作废在途的会话加载：loadSeq 让结果不落地；loadPromise 一并置空，
    // 否则新会话的第一条发送会去等一个已作废的加载（它失败就误拒本次发送）。
    loadSeq++
    ensureEpoch++
    ensurePromise = null
    loadPromise = null
    conversationTouched = true
    conversationId.value = null
    messages.value = []
    // 新会话没有 pinned 配置，配置可能从「未配置」恢复为默认个人配置。
    void refreshConfig().catch(() => { /* 失败保持旧值，发送时自有报错 */ })
  }

  async function selectConversation(id: string): Promise<void> {
    if (sending.value) stop()
    ensureEpoch++
    ensurePromise = null
    conversationTouched = true
    try {
      await loadConversation(id)
    } catch {
      // 保持旧会话；发送时 send 会因这次加载失败而不发（草稿回输入框）。
    }
  }

  /** 停止本次回答：P1 只中断前端渲染（后端整段算完才分帧）。 */
  function stop(): void {
    controller?.abort()
    sending.value = false
  }


  /**
   * 发送一条消息，返回**是否真的拿到了回答**。
   *
   * 返回值给面板用：没发出去时它要把正文还回输入框，否则用户刚粘进来的
   * 一大段就随着一次网络抖动没了。
   */
  async function send(
    text: string,
    selectedConfigId?: string | null,
    opts?: {
      targetClientId?: string
      targetExampleId?: string
      /* 随消息发送的图片 id（后端绑定到本条消息）。 */
      imageIds?: string[]
      /** 本地乐观气泡要展示的图片元数据。 */
      images?: AssistantMessageImage[]
      /**
       * （R45）：请求级页面状态。只发给本次配置的模型，不写
       * AIMessage.context / meta / 日志 / 会话历史，也不落浏览器存储。
       */
      pageState?: Record<string, unknown> | null
      /* 生成补充说明（构建侧已截断到 4000；空串由调用方转 undefined）。 */
      generationHint?: string
      /**
       * P1-2（T3b）：本轮上下文快照。dock 的 submit 应在入口取一次并贯穿
       * plan → send → 授权重放；不传时 send 自己在入口同步取 store.context。
       * 无论哪种来源都会深拷贝，调用方后续改原对象不影响本轮请求。
       */
      turnContext?: AssistantContext | null
    },
  ): Promise<boolean> {
    const content = text.trim()
    if (!content || sending.value) return false

    // P1-2（T3b）：快照必须在**任何 await 之前**。send 还会等 bootstrap /
    // 历史加载 / 建会话（各有网络窗口），期间用户切项目会改 store.context；
    // 请求体若在末尾重读，本轮消息就会被发到另一个项目（in-turn 漂移）。
    const turnContext = freezeAssistantContext(
      opts?.turnContext !== undefined ? opts.turnContext : context.value,
    )

    // controller 必须在 await bootstrap() **之前**建立并绑定：否则用户在这段
    // 等待里点「停止」/「新会话」/切会话时，stop() 没有可 abort 的对象，
    // bootstrap 返回后本次发送仍会继续（甚至发到随后选择的会话）。
    const requestController = new AbortController()
    controller = requestController
    sending.value = true

    const finishCancelled = (): boolean => {
      if (controller === requestController) {
        controller = null
        sending.value = false
      }
      return false
    }

    // 首次打开面板时 bootstrap 可能仍在进行（toggle 不 await 它）。等同一个
    // Promise 再取 conversationId：否则本次按 null 新建会话，bootstrap 随后
    // 载入最近会话并改 id，onDone 又改回新会话 id —— 消息列表与 id 错配。
    // 失败时 bootstrap 内部已吞掉异常并允许下次重试，这里不会抛。
    await bootstrap()
    if (requestController.signal.aborted) return finishCancelled()

    // 用户刚点了另一条会话、消息还在加载：等它落地再取 conversationId，
    // 否则消息会发到旧会话（点 B 后立刻回车）。
    const pendingLoad = loadPromise
    if (pendingLoad) {
      try {
        await pendingLoad
      } catch {
        return finishCancelled()
      }
    }
    if (requestController.signal.aborted) return finishCancelled()

    // 先建会话再发请求：历史列表必须立刻有这一行，不能等整轮回答结束。
    let ensuredId: string
    try {
      ensuredId = await ensureConversation(content, selectedConfigId)
    } catch {
      // 共享拦截器已提示；草稿由调用方按 false 回填。
      return finishCancelled()
    }
    // 用户可能在建会话窗口里新开/切走：不能把消息发进别的会话。
    if (requestController.signal.aborted
        || conversationId.value !== ensuredId) return finishCancelled()

    messages.value.push({
      id: null,
      role: 'user',
      content,
      citations: [],
      navigate: null,
      error: null,
      notice: null,
      pending: false,
      action: null,
      taskId: null,
      planTargets: [],
      images: opts?.images ?? [],
      permissionDenied: permissionActionsFrom(undefined) ?? [],
    })
    // 必须是 reactive 对象：直接 push 裸对象后改局部变量不会触发更新
    const reply = reactive<ChatItem>({
      id: null,
      role: 'assistant',
      content: '',
      citations: [],
      navigate: null,
      error: null,
      notice: null,
      pending: true,
      loadingText: i18n.global.t('aiAssistant.thinking'),
      action: null,
      taskId: null,
      planTargets: [],
      permissionDenied: permissionActionsFrom(undefined) ?? [],
    })
    messages.value.push(reply)

    let settled = false
    let pendingDelta = ''
    let deltaRafId: number | null = null
    const flushPendingDelta = () => {
      if (deltaRafId !== null && typeof cancelAnimationFrame === 'function') {
        cancelAnimationFrame(deltaRafId)
      }
      deltaRafId = null
      if (pendingDelta && !requestController.signal.aborted) {
        reply.content += pendingDelta
      }
      pendingDelta = ''
    }
    const cancelPendingDelta = () => {
      if (deltaRafId !== null && typeof cancelAnimationFrame === 'function') {
        cancelAnimationFrame(deltaRafId)
      }
      deltaRafId = null
      pendingDelta = ''
    }
    // 每轮发送持有自己的 controller（上方已绑定）。stop() 允许用户立刻开始
    // 下一轮，因此旧请求的回调/finally 绝不能读取或清理全局 controller
    // （它可能已指向新请求），也不能在 abort 后继续污染会话状态。
    try {
      await streamAssistant(
        {
          conversation_id: conversationId.value,
          message: content,
          locale: currentLocaleTag(),
          context: (() => {
            // fix F2：唯一组装入口。请求级字段只由下方 /stream 载荷
            // 顶层透传；这里把 opts 交给纯函数是为了让守卫能用哨兵真跑
            // 「page_state / generation_hint 不得进入 context」的负向边界。
            // 编辑器选区已由 page_state.selection 承载，一次性选区通道已随旧
            // 面板删除。
            return buildAssistantStreamContext(turnContext, null, opts)
          })(),
          ...(selectedConfigId !== undefined ? { selected_config_id: selectedConfigId } : {}),
          ...(opts?.imageIds?.length ? { image_ids: opts.imageIds } : {}),
          // plan.targets 恰一个条目时 dock 回带的显式目标（0 步→C4）
          ...(opts?.targetClientId ? { target_client_id: opts.targetClientId } : {}),
          ...(opts?.targetExampleId ? { target_example_id: opts.targetExampleId } : {}),
          // （R45）：page_state / generation_hint 是请求级数据，只在
          // /stream 载荷顶层透传；不写 context / meta / 日志 / 会话历史。
          ...(opts?.pageState !== undefined ? { page_state: opts.pageState } : {}),
          ...(opts?.generationHint !== undefined ? { generation_hint: opts.generationHint } : {}),
          signal: requestController.signal,
        },
        {
          onDelta: (chunk) => {
            if (requestController.signal.aborted) return
            // 空/空白帧不是“正文”：代理或旧后端会先发空帧，若在这里清掉
            if (chunk.trim()) reply.loadingText = null
            pendingDelta += chunk
            if (typeof requestAnimationFrame === 'function') {
              if (deltaRafId === null) {
                deltaRafId = requestAnimationFrame(() => {
                  deltaRafId = null
                  if (requestController.signal.aborted) {
                    pendingDelta = ''
                    return
                  }
                  if (pendingDelta) {
                    reply.content += pendingDelta
                    pendingDelta = ''
                  }
                })
              }
            } else if (pendingDelta) {
              reply.content += pendingDelta
              pendingDelta = ''
            }
          },
          onDone: (done) => {
            if (requestController.signal.aborted) return
            flushPendingDelta()
            settled = true
            reply.loadingText = null
            // final 帧的计划目标申报 → 徽标（空申报=无徽标）
            reply.planTargets = planBadgesFromMeta({
              plan_targets: done.plan_targets,
              plan_context_usage: done.plan_context_usage,
            })
            // 仅当 done.answer 显式提供时覆盖累积 delta，避免大响应重复传输整段文本（P2-27）
            if (typeof done.answer === 'string' && done.answer.length > 0) {
              reply.content = done.answer
            }
            reply.citations = done.citations ?? []
            reply.navigate = done.navigate
            reply.error = done.error
            reply.notice = done.notice ?? null
            reply.permissionDenied = permissionActionsFrom(done.permission_denied) ?? []
            // 写能力动作卡（后端确定性构造）挂到本条回复上——消息正文里的
            // JSON 不当指令，卡片是唯一动作来源。
            // C7 delete 卡：后端 targets（{id,type,name}[]）→ 前端 apply 流程
            // 需要 target_ids（preview/apply/签票都用它），这里同源派生。
            if (done.action) {
              const a = done.action as ActionCardState
              if (a.kind === 'delete' && a.targets?.length) {
                a.target_type = a.target_type ?? a.targets[0]?.type
                a.target_ids = a.targets.map((t) => t.id)
              }
              reply.action = a
              // 生命周期与动作卡同时落地：删除/取消后消息要能变墓碑，
              // 而不是退化成一条没有正文的气泡
              // （守卫：scripts/ai-assistant-message-lifecycle.test.mts）。
              reply.kind = 'action_card'
              reply.tombstoneStatus = null
            }
            const created = conversationId.value !== done.conversation_id
            conversationId.value = done.conversation_id
            // 摘要」绑在同一份服务端状态上（P0：点击时重算会让旧卡片
            // 按新基线静默执行）。异步进行，确认时会等它完成。
            if (reply.action) {
              void hydrateActionCard(reply.action, done.conversation_id)
            }
            if (created) void refreshConversations()
          },
          onError: (message) => {
            if (requestController.signal.aborted) return
            flushPendingDelta()
            settled = true
            reply.loadingText = null
            reply.error = message
          },
        },
      )
    } catch {
      // fetch/SSE 传输异常也必须收敛成失败结果：否则 submit() 的 await 会抛出，
      // 已清空的输入草稿无法按 boolean=false 路径恢复。
      if (!requestController.signal.aborted) {
        flushPendingDelta()
        settled = true
        reply.error = ''
      }
    } finally {
      const aborted = requestController.signal.aborted
      if (aborted) cancelPendingDelta()
      else flushPendingDelta()
      // 旧请求只收尾自己的气泡；只有仍是当前请求时才能释放全局发送状态。
      if (!settled && !aborted) reply.error = ''
      reply.loadingText = null
      reply.pending = false
      if (controller === requestController) {
        controller = null
        sending.value = false
      }
    }
    return !requestController.signal.aborted && reply.error === null
  }

  /**
   * 挂确认卡到某条消息（或最后一条助手消息）。卡片是渲染层的唯一动作
   * 来源——消息文本里即使出现 JSON，也不当指令执行。
   */
  function attachAction(action: ActionCardState | null, msgIndex?: number): void {
    const idx = msgIndex ?? messages.value.length - 1
    const item = messages.value[idx]
    if (item) item.action = action
  }

  /**
   * 删除动作卡 = 转墓碑。服务端保留行、action 载荷与 task_id；
   * 本地同步收敛渲染，避免卡片被摘掉后留下一条空气泡。
   */
  async function tombstoneMessage(
    item: ChatItem,
    status: 'cancelled' | 'completed' = 'cancelled',
  ): Promise<boolean> {
    const cid = conversationId.value
    if (item.id == null || cid === null) return false
    try {
      await api.delete(
        `/api/ai/assistant/conversations/${cid}/messages/${item.id}`,
        { params: { status }, silent: true },
      )
      item.action = null
      item.kind = 'tombstone'
      item.tombstoneStatus = status
      return true
    } catch {
      return false
    }
  }

  /**
   * 从墓碑恢复：只调 resume 端点并采纳 `{status, message_id}`。
   *
   * 这里**绝不能**调用 send/streamAssistant —— 明确禁止
   * 「删消息跨引擎重发」；resume 的成功判据是服务端回报的就是同一条消息。
   */
  async function resumeMessage(item: ChatItem): Promise<boolean> {
    const cid = conversationId.value
    if (item.id == null || cid === null) return false
    try {
      const { data } = await api.post<{ status: string; message_id: string }>(
        `/api/ai/assistant/conversations/${cid}/messages/${item.id}/resume`,
        undefined,
        { silent: true },
      )
      if (data.message_id !== item.id) return false
      if (item.kind === 'tombstone') {
        item.kind = 'action_card'
        item.tombstoneStatus = null
      }
      return true
    } catch {
      return false
    }
  }

  /** 授权卡「同意」：签发本会话授权；成功返回 true（上层据此继续流程）。 */
  async function grantAction(card: ActionCardState): Promise<boolean> {
    if (conversationId.value === null) return false
    try {
      await grantAssistantAction({
        conversation_id: conversationId.value,
        project_id: card.project_id ?? null,
        capability: card.capability ?? '',
        action: card.action ?? 'update',
      })
      return true
    } catch {
      return false
    }
  }

  /** preview 的 before 可能是字符串（模板/SQL）或数组（C5 前置步骤）。 */
  function beforeText(value: unknown): string | null | undefined {
    if (typeof value === 'string' || value == null) {
      return value as string | null | undefined
    }
    try {
      return JSON.stringify(value, null, 2)
    } catch {
      return undefined
    }
  }

  /** 卡片载荷（C4 响应正文 / C5 前置步骤）， hydrate 与 apply 共用一份。 */
  function templatePayloadOf(card: ActionCardState): TemplatePayload | null {
    if (card.payload_kind === 'pre_steps') {
      const steps = parsePreSteps(card.after)
      return steps === null ? null : { pre_steps: steps }
    }
    return { response_body: card.after ?? '' }
  }

  /**
   * 同一张卡的 preview 只跑一次：卡片出现时发起，用户点确认时 await。
   * WeakMap 不参与序列化，也不影响卡片渲染。
   */
  const hydrating = new WeakMap<ActionCardState, Promise<boolean>>()

  /**
   * 卡片 → 服务端 preview：把摘要与「执行清单」写回卡片本身。
   *
   * P0：此前 preview 是在点击确认时现调的，卡片展示后目标被
   * 别人改动时，点击会拿**新状态**的摘要签票——票据校验只管「本次点击内
   * 三端一致」，于是一张旧卡被静默按新基线执行（C4/C5/C8 覆盖未展示的新
   * 版本，C7 删掉卡片上没展示的新增子项）。现在浏览器只认卡片上的 digest；
   * 服务端发现状态已变 → 拒票，卡片重新 hydrate，用户必须再看一眼。
   *
   * C7 的 targets 计数也来自这里（runner 的删除卡只带 id/type/name，
   * 不带计数——不补这一步，影响范围永远是空的）。
   */
  async function runHydrate(card: ActionCardState, cid: string): Promise<boolean> {
    try {
      if (card.kind === 'delete') {
        if (!card.target_type || !card.target_ids?.length || !card.project_id) return false
        const prev = await previewDeleteTargets({
          conversation_id: cid,
          project_id: card.project_id,
          target_type: card.target_type,
          target_ids: card.target_ids,
        })
        if (conversationId.value !== cid) return false
        card.targets = prev.targets
        card.recoverable = prev.recoverable
        card.payload_digest = prev.payload_digest
        return Boolean(prev.payload_digest)
      }
      if (card.kind === 'project') {
        if (!card.code) return false
        const prev = await previewProjectCreate({
          conversation_id: cid,
          code: card.code,
          name: card.name ?? '',
          description: card.description ?? null,
        })
        if (conversationId.value !== cid || prev.requires_grant) return false
        card.payload_digest = prev.payload_digest
        return Boolean(prev.payload_digest)
      }
      if (card.kind !== 'diff') return false
      const channel = routeDiffCard(card)
      if (channel === 'sql') {
        const base = buildSqlCardRequest(card, cid)
        if (base === null) return false
        const prev = await previewSqlOperation(base)
        if (conversationId.value !== cid || prev.requires_grant) return false
        // 服务端真值的 before 回填；after 保持模型原文——它是用户确认的
        // 载荷，不能被展示层顺手改写（改了就与票据摘要不是同一份）。
        card.before = beforeText(prev.before) ?? card.before
        card.payload_digest = prev.payload_digest
        return Boolean(prev.payload_digest)
      }
      if (channel !== 'template' || !card.example_id) return false
      const payload = templatePayloadOf(card)
      if (payload === null) return false
      const prev = await previewTemplateApply({
        example_id: card.example_id,
        conversation_id: cid,
        ...payload,
      })
      if (conversationId.value !== cid || prev.requires_grant) return false
      card.before = beforeText(prev.before) ?? card.before
      card.example_name = prev.target?.name ?? card.example_name
      card.payload_digest = prev.payload_digest
      return Boolean(prev.payload_digest)
    } catch {
      return false
    }
  }

  /** 确保卡片已绑定 preview 摘要；已在跑就复用同一份。 */
  function hydrateActionCard(
    card: ActionCardState,
    cid: string | null = conversationId.value,
  ): Promise<boolean> {
    if (card.payload_digest) {
      card.hydrating = false
      card.preview_failed = false
      return Promise.resolve(true)
    }
    /**
     * / R19-a：apply_target 卡片（模板编辑器 / 数据银行表单）在匹配的
     * 页面 provider 仍打开时跳过 preview。这类卡片的写回通道是页面缓冲区 /
     * 表单，跑 C4/C8 preview 只会把 before 覆盖成库里的旧值；页面关闭后
     * bridge.matchesCard 变 false，ActionCard 的 retry 会回来补做 preview，
     * 保证退化到 C4 apply 时仍有 payload_digest。没有活动 Pinia 的纯 store
     * 单测按旧路径继续 preview，不因取不到 bridge 而失败。
     */
    try {
      if (shouldSkipPageHydrate(card, (target, identity) =>
        useAssistantPageBridgeStore().matchesCard(target, identity))) {
        card.hydrating = false
        card.preview_failed = false
        return Promise.resolve(true)
      }
    } catch {
      // 无活动 Pinia（或 bridge 尚未初始化）：退回正常 preview。
    }
    if (cid === null) return Promise.resolve(false)
    const running = hydrating.get(card)
    if (running) return running
    card.hydrating = true
    card.preview_failed = false
    const pending = runHydrate(card, cid)
      .then((ok) => {
        // 失败 ≠ 可以退化成「点击时再 preview」：没有可信基线就保持禁用，
        // 由用户取消后重来。
        card.preview_failed = !ok
        return ok
      })
      .finally(() => {
        card.hydrating = false
        hydrating.delete(card)
      })
    hydrating.set(card, pending)
    return pending
  }

  /**
   * 确认失败后清摘要并重新预览：卡片展示的是当前状态，下次点击按新基线签票。
   * 重新预览完成前 payload_digest 为空，确认按钮保持禁用——用户必须再看一眼。
   */
  function refreshAfterFailure(card: ActionCardState, cid: string): void {
    card.payload_digest = undefined
    void hydrateActionCard(card, cid)
  }

  /**
   * diff 卡「确认执行」（C4/C5）：卡片摘要 → 票据 → apply。
   * 任何一步失败都把卡片留在原地（票据/授权没消费掉之前用户可重试），
   * 错误文案写回卡片所在消息。
   */
  async function applyTemplateCard(card: ActionCardState): Promise<'applied' | 'expired' | 'failed'> {
    const cid = conversationId.value
    if (cid === null || !card.example_id) return 'failed'
    // 载荷通道跟着卡片走：C5 的 after 是 pre_steps 的 JSON 文本，按 C4 的
    // response_body 发出去等于把一份 JSON 数组写进响应模板（同源
    // 的错配，只是换了方向）。解析不出合法步骤就失败，不部分采纳。
    const payload = templatePayloadOf(card)
    if (payload === null) return 'failed'
    // 没有卡片出现时核对的摘要 = 用户没看过执行清单：拒绝执行，绝不在
    // 点击时补一次 preview（那正是旧 P0 的静默换基线）。
    if (!card.payload_digest) return 'failed'
    try {
      const tokenRes = await issueConfirmToken({
        conversation_id: cid,
        kind: 'template',
        example_id: card.example_id,
        ...payload,
        payload_digest: card.payload_digest,
      })
      const res = await applyTemplateAction({
        example_id: card.example_id,
        conversation_id: cid,
        ...payload,
        confirm_token: tokenRes.token,
      })
      card.kind = 'applied'
      card.action_id = res.action_id
      emitAssistantApplied({
        capability: String(card.capability ?? 'response_template'),
        project_id: card.project_id ?? null,
        example_id: card.example_id ?? null,
      })
      return 'applied'
    } catch {
      refreshAfterFailure(card, cid)
      return 'failed'
    }
  }

  /**
   * C8 diff 卡「确认执行」：卡片摘要 → 票据（kind='sql'）→ apply。
   *
   * 卡片上的 after 是模型生成的 SQL，但载荷三处（preview/签票/apply）用
   * **同一组入参**由服务端重建，摘要对不上就拒签——卡片只负责展示与
   * 发起，不承担「载荷真相」。前置条件不满足（缺项目/SQL/名称）直接失败。
   */
  async function applySqlCard(card: ActionCardState): Promise<'applied' | 'expired' | 'failed'> {
    const cid = conversationId.value
    const base = buildSqlCardRequest(card, cid)
    if (base === null) return 'failed'
    // 同上：摘要只能来自卡片出现时的 preview，点击时补算等于换基线。
    if (!card.payload_digest) return 'failed'
    try {
      const tokenRes = await issueConfirmToken({
        ...base,
        kind: 'sql',
        payload_digest: card.payload_digest,
      })
      const res = await applySqlAction({ ...base, confirm_token: tokenRes.token })
      card.kind = 'applied'
      card.action_id = res.action_id
      // C8 新建操作会把它挂成目标示例的 pre_steps：当前页持有的 example
      // 数据（试运行风险项、变量补全名单）需要刷新。注意编辑器「Pre-steps」
      // 页签编辑的是**接口级**步骤，不渲染示例级 pre_steps。
      // update（生成卡片时 operation_id 非空）不碰示例级 pre_steps：广播会让
      // 当前页误报「AI 已更新该模板」并做一次无意义重拉。
      // 判定必须发生在 operation_id 回写之前（回写后 == null 恒假）；
      // 标记 created_by_apply 供 undoAction 区分 create/update。
      if (card.operation_id == null) {
        card.created_by_apply = true
        emitAssistantApplied({
          capability: String(card.capability ?? 'sql'),
          project_id: card.project_id ?? null,
          example_id: card.example_id ?? null,
          resource_kind: 'bank_op',
          resource_id: res.operation_id ?? null,
          action: 'create',
          name: typeof card.name === 'string' ? card.name : null,
        })
      }
      // 新建卡的推荐区动作要先等创建完成再出现；服务端 apply 返回
      // 真实 operation_id 后写回卡片，推荐区据此切换为可用状态。
      // 留 NULL 不覆盖已有 update id；写在广播 gate 之后，保住「create 才广播」。
      if (res.operation_id != null) {
        card.operation_id = res.operation_id
      }
      return 'applied'
    } catch {
      refreshAfterFailure(card, cid!)
      return 'failed'
    }
  }

  /** C6 确认卡「确认」：卡片摘要 → 票据 → apply。 */
  async function applyProjectCard(card: ActionCardState): Promise<'applied' | 'expired' | 'failed'> {
    const cid = conversationId.value
    if (cid === null || !card.code) return 'failed'
    if (!card.payload_digest) return 'failed'
    try {
      const tokenRes = await issueConfirmToken({
        conversation_id: cid,
        kind: 'project',
        code: card.code,
        name: card.name ?? '',
        description: card.description ?? null,
        payload_digest: card.payload_digest,
      })
      const res = await applyProjectAction({
        conversation_id: cid,
        code: card.code, name: card.name ?? '',
        description: card.description ?? null,
        confirm_token: tokenRes.token,
      })
      card.kind = 'applied'
      card.action_id = res.action_id
      // C6 成功后必须能跳到新项目；project_id 由 apply 返回。
      card.project_id = res.project_id
      return 'applied'
    } catch {
      refreshAfterFailure(card, cid)
      return 'failed'
    }
  }

  /** C7 删除卡「确认」：卡片影响范围+摘要 → 票据 → apply。 */
  async function applyDeleteCard(card: ActionCardState): Promise<'applied' | 'expired' | 'failed'> {
    const cid = conversationId.value
    if (cid === null || !card.target_type || !card.target_ids || !card.project_id) return 'failed'
    // 删除的影响清单必须已经展示（targets 回填 + 摘要同时来自 preview）。
    if (!card.payload_digest) return 'failed'
    try {
      const tokenRes = await issueConfirmToken({
        conversation_id: cid,
        kind: 'delete',
        project_id: card.project_id,
        target_type: card.target_type,
        target_ids: card.target_ids,
        payload_digest: card.payload_digest,
      })
      const res = await applyDeleteAction({
        conversation_id: cid,
        project_id: card.project_id,
        target_type: card.target_type,
        target_ids: card.target_ids,
        // names 服务端重查（I-5：三端同源，客户端值不参与）——传 null 占位
        names: null,
        confirm_token: tokenRes.token,
      })
      card.kind = 'applied'
      card.action_id = res.action_id
      return 'applied'
    } catch {
      refreshAfterFailure(card, cid)
      return 'failed'
    }
  }

  /** 一次性撤销（applied 卡上的撤销按钮）。 */
  async function undoAction(card: ActionCardState): Promise<boolean> {
    if (conversationId.value === null || !card.action_id) return false
    try {
      await undoAssistantAction({
        action_id: card.action_id,
        conversation_id: conversationId.value,
      })
      // 撤销同样改了目标（模板正文 / 前置步骤 / 数据银行操作）：页面要跟着刷新。
      // 例外：C8 update 的撤销只回写操作本身，不动示例级 pre_steps。
      // operation_id 在 create 成功后被回写，不能单独拿它判 update；
      // created_by_apply 记录了「这张卡创建了操作」，其撤销必须广播刷新。
      const sqlUpdateUndo =
        String(card.capability ?? '') === 'sql'
        && card.operation_id != null
        && !card.created_by_apply
      if (!sqlUpdateUndo) {
        emitAssistantApplied({
          capability: String(card.capability ?? ''),
          project_id: card.project_id ?? null,
          example_id: card.example_id ?? null,
        })
      }
      return true
    } catch {
      return false
    }
  }

  return {
    open,
    askRequestSeq,
    pendingManualDraft,
    context,
    conversationId,
    messages,
    conversations,
    config,
    sending,
    permissionsOpen,
    permissionFlags,
    highlightedPermissions,
    permissionsSaving,
    openAssistant,
    openAssistantWithDraft,
    consumePendingManualDraft,
    closeAssistant,
    openAssistantPermissions,
    closeAssistantPermissions,
    loadAIPermissions,
    saveAIPermissions,
    updateContext,
    newChat,
    selectConversation,
    ensureConversation,
    refreshConversations,
    refreshConfig,
    configRevision,
    stop,
    send,
    attachAction,
    tombstoneMessage,
    resumeMessage,
    hydrateActionCard,
    grantAction,
    applyTemplateCard,
    applySqlCard,
    applyProjectCard,
    applyDeleteCard,
    undoAction,
  }
})
