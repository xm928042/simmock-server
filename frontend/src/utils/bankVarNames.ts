/**
 * 变量名册的数据通道：拉取 + 缓存 + 失效。
 *
 * 为什么单独一个文件而不是塞进 TemplateEditor：补全 provider 的闭包是**模块级**
 * 的（TemplateEditor.vue:282），拿不到 projectId 这类实例信息。数据必须有一条
 * 独立通道，provider 才能读到「当前项目」的变量名。
 *
 * 起同时承载**接口级**名册（`${vars.interface.` 的联想）：
 * 后端 names 端点接受 `api_id`，响应分两个键
 * `items`：项目级（`${vars.global.`，与 apiId 无关）
 * `interface_items`：该接口的持久变量 + 该接口有效 pre_steps 的捕获名
 * 两个命名空间刻意分开：把接口名混进 global 联想会让用户写出运行时取不到的引用。
 *
 * 缓存语义刻意与 ensureFunctions（TemplateEditor.vue:206-220）不同，因为那个实现
 * 有两个实证缺陷，照抄会把问题放大——函数列表是静态的，变量名是用户实时维护的：
 * 1) 失败即毒化：.catch(() => []) 只兜住 Promise，_functionsPromise 一直是那个
 * 已 resolve 为 [] 的 Promise，此后所有调用返回同一个空数组，一次网络失败
 * = 整个会话补全为空且无自愈。
 * 2) 无失效入口：后端变更直到整页刷新才可见。
 *
 * 缓存是「单项目 + 该项目下按 apiId 分条」：切项目仍整体失效（沿用既有行为，
 * 两个项目的变量 id 会撞车），同项目不同 apiId 各自一条、互不串。
 */
import type { BankVarMeta } from './tplCompletion'

export interface BankVarNameSet {
  /** 项目级名册（`${vars.global.`），与 apiId 无关。 */
  global: BankVarMeta[]
  /** 接口级名册（`${vars.interface.`）；apiId 缺省时为空。 */
  interface: BankVarMeta[]
}

/**
 * 测试注入点：默认走真网络；测试里 setBankVarFetcher(fn) 换掉，用完传 null 还原。
 * `apiId` 用 `null` 表示「不带」（与缓存键同一口径）。
 */
type Fetcher = (
  projectId: string,
  apiId?: string | null,
) => Promise<BankVarNameSet>

let fetcher: Fetcher | null = null

export function setBankVarFetcher(fn: Fetcher | null): void {
  fetcher = fn
}

function toMeta(i: {
  name: string
  description?: string | null
  source?: string | null
  is_secret?: boolean
}): BankVarMeta {
  return {
    name: i.name,
    description: i.description,
    source: i.source,
    isSecret: Boolean(i.is_secret),
  }
}

async function defaultFetcher(
  projectId: string,
  apiId?: string | null,
): Promise<BankVarNameSet> {
  // ⚠️ 动态 import 而不是顶部静态 import：api/bank.ts 顶部会拉 client.ts，
  //    而 client.ts 拉着 axios + element-plus（还有一堆 vite 才认的扩展名省略
  //    路径）。静态导入会让本文件在 node 里直接无法加载——scripts/bank-var-names
  //    .test.mts 正是靠 node 直接 import 本文件来守缓存语义的。放函数体内，
  //    只有真要发请求时才付这份代价（浏览器里由 vite 拆成懒加载 chunk）。
  const { listBankVarNames } = await import('../api/bank')
  // ⚠️ `.data`：api/get 系列返回的是 AxiosResponse，业务信封在 `.data` 里
  //    （对照 DataBankDrawer.vue 的 `vars.data.items`）。
  const { data } = await listBankVarNames(projectId, apiId)
  return {
    global: (data.items ?? []).map(toMeta),
    // 兼容旧后端（没有这个键）：按空数组处理，不影响 global 联想。
    interface: (data.interface_items ?? []).map(toMeta),
  }
}

interface CacheEntry {
  projectId: string
  apiId: string | null
  global: BankVarMeta[]
  interface: BankVarMeta[]
}

interface ProjectCache {
  projectId: string
  /** apiId（null = 不带）→ 该次拉取的两份名册。 */
  entries: Map<string | null, CacheEntry>
}

let cache: ProjectCache | null = null
let cacheEpoch = 0
const invalidationListeners = new Set<(projectId?: string) => void>()

/** 订阅变量缓存失效（VarInput / VarTextArea / 补全 provider 同步失效旧名册）。 */
export function onBankVarsInvalidated(fn: (projectId?: string) => void): () => void {
  invalidationListeners.add(fn)
  return () => {
    invalidationListeners.delete(fn)
  }
}

/** 同步读缓存（精确匹配 projectId + apiId）。`apiId` 缺省 = 不带的那次拉取。
 *  项目不匹配即视同没有（两个项目的变量 id 会撞车，切项目整体失效）。 */
export function getCachedBankVarNames(
  projectId: string,
  apiId?: string | null,
): BankVarNameSet | null {
  if (!projectId) return null
  if (!cache || cache.projectId !== projectId) return null
  const hit = cache.entries.get(apiId ?? null)
  return hit ? { global: hit.global, interface: hit.interface } : null
}

/** 既有语义不变：只返回**项目级** global 名单。 */
export function getCachedBankVars(projectId: string): BankVarMeta[] | null {
  return getCachedBankVarNames(projectId)?.global ?? null
}

export async function loadBankVarNames(
  projectId: string,
  apiId?: string | null,
  opts: { force?: boolean } = {},
): Promise<BankVarNameSet> {
  if (!projectId) return { global: [], interface: [] }
  const key = apiId ?? null
  if (!opts.force) {
    const hit = getCachedBankVarNames(projectId, key)
    if (hit) return hit
  }
  const epochAtCall = cacheEpoch
  try {
    const sets = await (fetcher ?? defaultFetcher)(projectId, key)
    if (epochAtCall === cacheEpoch) {
      if (!cache || cache.projectId !== projectId) {
        cache = { projectId, entries: new Map() }
      }
      cache.entries.set(key, {
        projectId,
        apiId: key,
        global: sets.global,
        interface: sets.interface,
      })
    }
    return sets
  } catch {
    // 刻意不写缓存：失败要可重试，不能毒化成永久空列表
    return { global: [], interface: [] }
  }
}

/** 既有语义不变：只取项目级 global 名单的薄包装。 */
export async function loadBankVars(
  projectId: string,
  opts: { force?: boolean } = {},
): Promise<BankVarMeta[]> {
  return (await loadBankVarNames(projectId, null, opts)).global
}

/** 显式失效。传 pid 只清该项目（global + 该项目下所有 apiId 条目）；
 *  不传清全部。调用时机：数据银行变量增删改成功后、项目切换时。 */
export function invalidateBankVars(projectId?: string): void {
  if (projectId === undefined || !cache || cache.projectId === projectId) {
    cacheEpoch += 1
  }
  if (projectId === undefined || (cache && cache.projectId === projectId)) {
    cache = null
  }
  for (const listener of [...invalidationListeners]) {
    try {
      listener(projectId)
    } catch {
      /* 单个消费者异常不阻断其它组件失效名册 */
    }
  }
}
