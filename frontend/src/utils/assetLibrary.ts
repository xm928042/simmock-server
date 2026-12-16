/**
 * 资源库的纯逻辑：缩略图缓存记账 + 上传失败文案组装。
 *
 * cd frontend && node --experimental-strip-types scripts/asset-library.test.mts
 * # 或整组一起跑（CI 的 `npm test` 跑的就是这一串）：
 * cd frontend && npm test
 * ===========================================================================
 *
 * ### 为什么这些函数住在 utils 而不是 SFC 的 `<script setup>` 里
 *
 * 纯函数写在 `.vue` 里 = **结构性地放弃可测性**。仓库没有 vitest/jsdom，
 * 现有测试全是 `node --experimental-strip-types` 直接 import 纯函数（见
 * `scripts/README.md`），这套完全够用 —— 前提是被测的东西得是能 import 的模块。
 *
 * 之前这几段逻辑关在 `AssetLibraryView.vue` 里，于是只能靠「在测试文件里重抄一遍」
 * 来验证，而重抄的副本**恒真**：改坏产品代码，测试照样全绿。已踩过一次
 *
 * 所以规矩是：**能脱离组件独立验证的逻辑，一律放这里，并且测试必须 import 本文件**，
 * 不许在测试里重抄实现。
 *
 * ### 类型写法约束
 * `node --experimental-strip-types` 只做**类型擦除**，不做代码变换，所以：
 * 可以：interface / type / 泛型 / `as` 断言 / `!` 非空断言
 * 不可以：enum、namespace、构造器参数属性、`declare` 的运行时含义
 * 详见 `scripts/README.md`。
 *
 * 本文件**唯一的 import 是 i18n 单例**（`src/locales/index.ts`），文案必须跟着
 * 当前语言走。它会顺带拉进 vue 与 element-plus 的语言包，但 `node
 * experimental-strip-types` 照样能直接加载（errorText.ts 早就是这么做的，
 * `scripts/error-text.test.mts` 一直全绿）。除此之外不引任何东西。
 *
 * ### 关于「共享」为什么是结构事实而不是测试断言
 *
 * 上一版把跨调用共享做成 `createLimiter(limit, shared?)` 的可选参数，结果：
 * 生产代码**根本不传** `shared`，而测试只造了一个 gate 往身上打 60 个 run
 * 「多个批次共享同一个闸门」这件事**测试区分不出修复前后**。一个只为测试存在、且被空用的参数，比没有这个参数更危险：
 * 它让人以为共享已被验证。
 *
 * 所以现在是**模块级单例 `thumbLimiter`**：`.vue` 直接用它、不再自己造。
 * 「共享」变成了结构事实（一个模块只加载一份，只有一个 state），
 * 不需要测试来证明，也不存在「忘了传参数」这种退化路径。
 */

import { i18n } from '../locales/index.ts'
import { appErrorText, transportErrorText } from './errorText.ts'

/** 目录取值：调用时取，切语言后立即生效。 */
const tr = (key: string, named?: Record<string, unknown>): string =>
  i18n.global.t(key, named ?? {}) as string

/* ===========================================================================
 * 一、缩略图缓存
 * ========================================================================= */

/** 缓存里的一条：objectURL + 它占的字节 + 归属的资源 id。 */
export interface ThumbEntry {
  url: string
  bytes: number
  id: string
}

/**
 * 缓存本体。`entries` 用 Map 兼作 LRU 序（Map 保持插入序，淘汰从头取）。
 * `bytes` 是累计字节数，与 entries 里的和恒等 —— 任何一条记账路径漏了它，
 * 预算就会失准（表现为「淘汰停不下来」或「永远不淘汰」）。
 */
export interface ThumbCache {
  entries: Map<string, ThumbEntry>
  bytes: number
  /**
   * 已废弃（页面卸载）。置位后 `putThumb` 拒绝登记、`thumbUrlFor` 一律返回
   * undefined —— 在途请求回来不再往一个没人再 revoke 的 cache 里塞 objectURL。
   *
   * 不置这个标志的泄漏量：预算现在是 220MB，所以最坏就是**一整页原图**
   * （审查指出：这正是把预算从 32MB 抬到 220MB 放大的既有缺陷）。
   */
  disposed: boolean
}

/** 单文件字节硬顶。与后端 `system_settings.py` 的 asset_max_file_mb 一致（含 11 不含 12）。 */
export const MAX_FILE_BYTES = 11 * 1024 * 1024

/** 一页条数。与后端 `_PAGE_SIZE` 一致（见 `@/api/assets` 的 PAGE_SIZE）。 */
export const PAGE_SIZE = 20

/**
 * 缓存字节预算。
 *
 * 取「一页最坏体积」= 20 × 11MB = 220MB，是**故意的**：预算必须能装下整整一页，
 * 否则会出现「一页 20 张里只有最后 2 张出图」—— 插入序淘汰会把同页先到的挤掉，
 * 而这个页面的核心功能就是预览。
 *
 * 这不是「内存随便花」：220MB 是**单页最坏**而非稳态占用。真实项目里一张图
 * 远小于 11MB（默认单文件上限 10MB 是硬顶，多数图片几百 KB ~ 几 MB），
 * 220MB 预算能留住好几页，翻页基本不重下。
 */
export const THUMB_BYTES_BUDGET = PAGE_SIZE * MAX_FILE_BYTES

/** 条数兜底：应对「海量小图」——字节没满但条数疯涨。 */
export const THUMB_COUNT_MAX = 200

export function createThumbCache(): ThumbCache {
  return { entries: new Map(), bytes: 0, disposed: false }
}

/**
 * 标记 cache 已废弃并返回全部待回收条目（调用方逐个 revoke）。
 *
 * 必须在页面卸载时调用：在途 `fetchAssetBlob` 回来后还会调 `putThumb`，
 * 而那时已经没人会再 revoke 一次 —— objectURL 就此泄漏。
 */
export function disposeThumbCache(cache: ThumbCache): ThumbEntry[] {
  cache.disposed = true
  return drainThumbs(cache)
}

/**
 * 存入一条并返回当前累计字节。**调用方负责随后调 `evictThumbs`。**
 *
 * 已废弃时返回 `false`（`boolean`）而不是数字 —— 调用方据此知道「没登记」，
 * 可以直接 revoke 手里的 url 走人，不必再查一遍 cache。
 */
export function putThumb(cache: ThumbCache, id: string, url: string, bytes: number): number | false {
  if (cache.disposed) return false
  const prev = cache.entries.get(url)
  if (prev !== undefined) {
    // 同一 url 重复存入：先退旧账，别把 bytes 累加两次
    cache.bytes -= prev.bytes
  }
  cache.entries.set(url, { url, bytes, id })
  cache.bytes += bytes
  return cache.bytes
}

/**
 * 按资源 id 查 objectURL。线性扫 —— 上限 200 条，且只在渲染时调。
 *
 * 刻意**没有** `if (disposed) return undefined` 守卫：dispose 会先 drain 掉
 * entries，而 putThumb 又拒绝往 disposed 的 cache 登记，所以「disposed 且
 * entries 非空」这个状态根本不存在，该守卫是不可达的防御代码。
 * 不可达且写不出测试的防御分支正是本项目这几轮在清理的东西 —— 与其补一条
 * 靠手工戳内部 Map 才能成立的假断言，不如删掉。真正需要的短路在
 * `cacheThumbBytes()` 开头（那里 disposed 检查会顺带阻止发起请求）。
 */
export function thumbUrlFor(cache: ThumbCache, id: string): string | undefined {
  for (const entry of cache.entries.values()) {
    if (entry.id === id) return entry.url
  }
  return undefined
}

/**
 * 摘掉一条并返回它（**调用方负责 `URL.revokeObjectURL`**）。
 * 幂等：url 不在缓存里时返回 undefined，重复调用安全。
 */
export function releaseThumb(cache: ThumbCache, url: string): ThumbEntry | undefined {
  const entry = cache.entries.get(url)
  if (entry === undefined) return undefined
  cache.entries.delete(url)
  cache.bytes -= entry.bytes
  if (cache.bytes < 0) cache.bytes = 0 // 记账防御：负数会让预算永久失效
  return entry
}

/** 清空并返回全部条目（调用方逐个 revoke）。 */
export function drainThumbs(cache: ThumbCache): ThumbEntry[] {
  const all = [...cache.entries.values()]
  cache.entries.clear()
  cache.bytes = 0
  return all
}

/** 淘汰参数。`keepIds` 里的资源不可被驱逐 —— 通常传当前页的 id 集合。 */
export interface EvictOptions {
  budgetBytes: number
  countMax: number
  keepIds?: Set<string>
}

/** objectURL 的创建/回收。注入是为了让这段流程在 node 下可测（node 无 createObjectURL）。 */
export interface UrlIo {
  createUrl: (blob: Blob) => string
  revokeUrl: (url: string) => void
}

export type CacheThumbStatus = 'cached' | 'skipped' | 'disposed' | 'failed'

export interface CacheThumbOutcome {
  status: CacheThumbStatus
  /** 本次顺带淘汰掉的条目数（调用方据此同步渲染映射） */
  evicted: number
}

/**
 * 取字节 → 建 objectURL → 登记 → 淘汰超预算的，返回结果。**不抛异常。**
 *
 * ### 为什么整段流程要放在这里，而不是留在 `.vue` 里
 *
 * 因为这段流程里有本项目最阴的一条缺陷路径：**在途请求 + 页面卸载**。
 * 卸载把 cache 标成 disposed 之后，在途的 `fetchBytes()` 回来仍然拿着一个
 * 已经没人再回收的 objectURL —— 漏掉那一句 `revokeUrl` 就是一次静默泄漏，
 * 而预算 220MB 意味着最坏泄漏一整页原图。
 *
 * 测试全绿）。抽进模块后这三条都能被断言住 —— 这也是本轮抽它的唯一理由，
 * 不是为了「代码好看」。
 */
export async function cacheThumbBytes(
  cache: ThumbCache,
  id: string,
  fetchBytes: () => Promise<Blob>,
  io: UrlIo,
  opts: EvictOptions,
): Promise<CacheThumbOutcome> {
  if (cache.disposed) return { status: 'disposed', evicted: 0 }
  if (thumbUrlFor(cache, id) !== undefined) return { status: 'skipped', evicted: 0 }
  let url: string
  let bytes: number
  try {
    const blob = await fetchBytes()
    // createObjectURL 只吃 Blob：拿到别的东西（代理换了响应类型、mock 返回字符串）
    // 会直接抛，而那个抛点若在调用方 try 之外就是 unhandledrejection，缩略图永远不出来。
    if (!(blob instanceof Blob)) throw new TypeError('preview response is not a Blob')
    url = io.createUrl(blob)
    bytes = blob.size
  } catch {
    return { status: 'failed', evicted: 0 }
  }
  // 卸载发生在请求在途期间：putThumb 拒绝登记 → 这条 url 必须就地回收
  if (putThumb(cache, id, url, bytes) === false) {
    io.revokeUrl(url)
    return { status: 'disposed', evicted: 0 }
  }
  const evicted = evictThumbs(cache, opts)
  for (const gone of evicted) io.revokeUrl(gone.url)
  return { status: 'cached', evicted: evicted.length }
}

/**
 * 淘汰直到回到预算内，返回**被淘汰的条目**（调用方逐个 revoke）。
 *
 * `keepIds`（当前页）是关键的一条：预取是按行顺序插入的，若允许淘汰当页条目，
 * 一页 20 张满尺寸图会互相挤掉 —— 先到的被踢掉，最后只剩预算能装下的 2 张，
 *
 * 当超限条目**全部**受 keepIds 保护时返回空数组：此时宁可短暂超预算，
 * 也不驱逐正在显示的内容（驱逐只会造成「刚出图又消失」的抖动，且必然重下）。
 * 预算的真值仍然是字节记账，超出部分会在翻页后（当页不再受保护）被回收。
 */
export function evictThumbs(cache: ThumbCache, opts: EvictOptions): ThumbEntry[] {
  if (cache.disposed) return []
  const evicted: ThumbEntry[] = []
  const keep = opts.keepIds
  const over = () => cache.entries.size > opts.countMax || cache.bytes > opts.budgetBytes
  while (over()) {
    let victim: ThumbEntry | undefined
    for (const entry of cache.entries.values()) {
      if (keep === undefined || !keep.has(entry.id)) {
        victim = entry
        break
      }
    }
    if (victim === undefined) break // 能驱逐的都驱逐完了，剩下的是当页内容
    const gone = releaseThumb(cache, victim.url)
    if (gone !== undefined) evicted.push(gone)
  }
  return evicted
}

/**
 * 缩略图预取的并发上限。
 *
 * 放在这里而不是 `.vue` 里，是因为上一版把它写在组件里 → 测试够不着 →
 * 的常量，都得能被 import 到测试里。
 *
 * 原字节一张可到 11MB，所以这个数字约束的是**同时在飞的字节数**，不是请求数。
 */
export const THUMB_CONCURRENCY = 4

/**
 * 缩略图预取的并发闸门：**模块级单例，跨所有调用方共享**。
 *
 * 为什么不能是「每次调用开一个池」：那等于没有闸门 —— 连点分页 N 次就有
 * N × THUMB_CONCURRENCY 个 worker 同时在飞，每路都可能是 11MB 原图。
 * 而被约束的恰恰是「大字节并发预取」这件事本身。
 *
 * 「共享」这里是**结构事实**：ES 模块只求值一次，全进程只有一个 state。
 * 调用方直接 `thumbLimiter.run(...)`，没有「忘了传 shared」这种退化路径
 * 上一版正因为把共享做成可选参数，生产代码不传、测试也测不到，等于没约束。
 *
 * 调用方必须自己检查 `isDisposed()`：队列里排着的任务在页面卸载后仍会被执行。
 */
export const thumbLimiter: Limiter = (() => {
  let active = 0
  const queue: Array<() => void> = []
  return {
    async run<T>(task: () => Promise<T>): Promise<T> {
      if (active >= THUMB_CONCURRENCY) {
        await new Promise<void>((resolve) => queue.push(resolve))
      } else {
        active += 1
      }
      try {
        return await task()
      } finally {
        const next = queue.shift()
        if (next !== undefined) {
          next() // 交接名额：active 不动，槽位直接转给队首
        } else {
          active -= 1
        }
      }
    },
    pending() {
      return active + queue.length
    },
  }
})()

/* ===========================================================================
 * 一之二、预览端点的判读（B4）
 *
 * 一之二之二 = B5：试一试的通道分流与调用日志的摘要判读（同文件，同样零 import）
 * ========================================================================= */

/**
 * **可内联渲染成 `<img>`** 的 mime 白名单。
 *
 * ⚠️ 刻意**不是** `mime.startsWith('image/')`。前缀判定会把
 * `image/svg+xml` 划进「可渲染」那一侧，而 `X-Content-Type-Options: nosniff`
 * 只禁止浏览器「纠正 CT」、**不禁止**它按 CT 去执行 SVG 里的 `<script>`。
 * 预览卡渲染在**平台自己的域名**下，那一步就是存储型 XSS。
 *
 * 与后端 `asset_store.is_bitmap_mime` 判的是**同一个集合**
 * （`asset_sniff.IMAGE_MIME_WHITELIST` 六个值）。
 *
 * 为什么不 import 后端的常量：那是 Python，跨不过来。
 * **代价是这个集合有两份** —— 所以下面钉了一条不变式式用例
 * （`asset-library.test.mts::test_previewable_mime_matches_backend_whitelist`）
 * 把这份字面量与后端 `asset_sniff.py` 的集合**逐项比对**，
 * 后端加一个 mime 而前端没跟，那条会红。这是两份能共存的前提。
 */
export const PREVIEWABLE_IMAGE_MIMES: ReadonlySet<string> = new Set([
  'image/png',
  'image/jpeg',
  'image/gif',
  'image/webp',
  'image/bmp',
  'image/x-icon',
])

/** 同上，返回布尔。参数容忍 `null`/`''`/带参数（`image/png; charset=x`）。 */
export function isPreviewableImageMime(mime: string | null | undefined): boolean {
  if (!mime) return false
  // 取 `;` 前的媒体类型并去空白：响应头里的 CT 常带 charset 等参数
  const base = mime.split(';')[0].trim().toLowerCase()
  return PREVIEWABLE_IMAGE_MIMES.has(base)
}

/**
 * 预览端点的响应体有**两种形态**，必须在建 objectURL 之前判出来。
 *
 * - `{kind:'url'}`：引用的是 URL 型资源。后端**只回指针、绝不代抓**
 *   （服务端永不请求那个地址，有 fetch 就是 SSRF 原语）。
 * - `{kind:'bytes'}`：真正的字节，可以 createObjectURL。
 *
 * ⚠️ 直接 `createObjectURL(blob)` 会把一段 JSON 当图片渲染 —— 拿到
 * 一张「坏图」且没有任何信号说明发生了什么。判读必须是**先于**建 URL 的一步。
 */
export type ExampleImagePayload =
  | { kind: 'url'; url: string }
  | { kind: 'bytes'; blob: Blob }

/**
 * 判读预览响应体。**永不抛**：形态不认识时给 `bytes`（原样交给调用方），
 * 错误由调用方自己的错误通道显示 —— 这里抛的话，抛点会落在
 * `try` 之外变成 unhandledrejection，预览卡永远空着。
 *
 * 判 JSON 的依据是**媒体的 mime**，不是「内容看起来像不像 JSON」：
 * 后端对指针形态发的 CT 是 `application/json`，对字节形态发的是图片 mime。
 * 两者在响应里互斥，所以 mime 是可靠判据；嗅探内容则会在
 * 「字节恰好是一段 JSON」时误判。
 */
export async function readExampleImagePayload(data: Blob): Promise<ExampleImagePayload> {
  const mime = (data?.type || '').split(';')[0].trim().toLowerCase()
  if (mime !== 'application/json' && mime !== 'text/json') {
    return { kind: 'bytes', blob: data }
  }
  let parsed: unknown
  try {
    parsed = JSON.parse(await data.text())
  } catch {
    // 声称是 JSON 却不是 JSON：当成字节，交给下游（多半渲染不出来，
    // 但那是后端的形态问题，不该在这里被改写成「外链」）
    return { kind: 'bytes', blob: data }
  }
  const obj = parsed as { kind?: unknown; url?: unknown } | null
  if (obj !== null && typeof obj === 'object' && obj.kind === 'url'
      && typeof obj.url === 'string' && obj.url) {
    return { kind: 'url', url: obj.url }
  }
  return { kind: 'bytes', blob: data }
}

/**
 * objectURL 生命周期：**加载期间切换 example / 组件卸载**时的正确处理。
 *
 * ## 为什么抽出来
 *
 * 这是本项目最阴的一条缺陷路径：「切一次 example 就泄漏一个 objectURL」。
 * 而泄漏量不是小数字 —— 资源可达 11MB，一页 20 张就是 220MB。
 * 留在 `.vue` 里时它够不着，于是「在途请求 + 卸载」这条路径无人守。
 *
 * ## 用法（`begin` 必须在发起请求**之前**；`release`/`dispose` 的顺序无关）
 *
 * ```
 * const holder = createObjectUrlHolder({ createUrl, revokeUrl })
 * const ticket = holder.begin() // 发起请求前
 * try { ...; if (!holder.isCurrent(ticket)) return // 回来先判是否过期
 * const url = holder.adopt(ticket, blob) // 登记（可能返回 ''）
 * } finally { if (holder.isCurrent(ticket)) loading = false }
 * ```
 *
 * `adopt` 在「本次已过期/已废弃」时返回 `''`。注意它**先判后建**：
 * 被拒时**根本不会调用 `createUrl`**，所以调用方**不需要**（也无法）
 * 去 revoke 一个自己没拿到的 url —— 没有孤儿 url 产生（用例断的是
 * `created === 0`，不是「revoke 被调用过」）。空串在这里就是全部的信号，
 * 比抛异常更容易在调用点被看见。
 *
 * `dispose()` 之后所有 `begin`/`adopt` 都不再接管，**但 dispose 不 revoke
 * 已登记的 url** —— 它无法判断那些 url 是否还在被渲染（可能有个 `<img>`
 * 正指着它）。所以卸载的完整写法是 **`release()` 与 `dispose()` 都调**：
 * 漏掉 release 就是漏掉回收（这条漏过一次：`ImagePreviewCard` 的
 * `onBeforeUnmount` 起初只调 dispose，那张图就永远留在内存里）。
 *
 * ⚠️ **顺序无关**。本段先前写的是「`release()` 再
 * `dispose()`」并暗示顺序不可换 —— 那是**过度声称**：实测 `dispose()` 不清
 * `live`，而 `release()` 遍历 `live` 后 `clear()`，两者对 `live` **正交**，
 * 先 dispose 也照样回收。两步都必须调，但先后无所谓；本文件
 * `createBlobSlot.dispose` 与 `LogDetailDrawer` 的卸载钩子都按此口径书写。
 */
export interface ObjectUrlHolderIo {
  createUrl: (blob: Blob) => string
  revokeUrl: (url: string) => void
}

export interface ObjectUrlHolder {
  /** 本次加载的接管凭据。并发多次 begin 时，只有最后一次是 current。 */
  begin(): symbol
  /** 该凭据是否仍是当前的那一次（未被更新的 begin / dispose 取代）。 */
  isCurrent(ticket: symbol): boolean
  /** 登记一个 url 并返回它。过期/已废弃时返回 ''，调用方必须 revoke 手里那个。 */
  adopt(ticket: symbol, blob: Blob): string
  /** 释放并 revoke 当前登记的全部 url。 */
  release(): void
  /** 废弃：此后 begin/adopt 不再接管。**不** revoke（要用 release）。 */
  dispose(): void
}

export function createObjectUrlHolder(io: ObjectUrlHolderIo): ObjectUrlHolder {
  let current: symbol | null = null
  let disposed = false
  // 用 Set 不用数组：同一 url 理论上可能被 adopt 两次（两个 blob 映射到同一串），
  // 数组会 revoke 两遍，而「一个 url 只回收一次」是这条不变式的全部内容。
  const live = new Set<string>()
  return {
    begin() {
      // 恒返回**真的** symbol。写成 `current as symbol` 是把 null 谎报成 symbol：
      // dispose 之后拿到的「凭据」是个 null，后续 `ticket !== current` 恰好为
      // false，把「已废弃」这层判据悄悄废掉了。
      const ticket = Symbol('load')
      current = disposed ? null : ticket
      return ticket
    },
    isCurrent(ticket) {
      // **单一机制**：`current === null` 就是「此刻没人接管」。dispose 与 release
      // 都只通过置空来表达它，所以这里与 adopt 都**不需要**再看 disposed ——
      // 两个标志就要有两处同步，漏掉一处的后果正是「卸载后仍在途的请求
      // 还是接管了」那条泄漏。
      return current !== null && ticket === current
    },
    adopt(ticket, blob) {
      if (current === null || ticket !== current) return ''
      const url = io.createUrl(blob)
      live.add(url)
      return url
    },
    release() {
      // 幂等：抽干后重复 release 不再 revoke（`URL.revokeObjectURL` 重复调用
      // 本身无害，但「release 两次 → revoke 两遍」会让调用方没法用 revoke
      // 次数判断有没有漏收，这条函数的语义也就依赖了调用次数）
      for (const u of live) io.revokeUrl(u)
      live.clear()
      current = null
    },
    dispose() {
      disposed = true
      current = null
    },
  }
}

/* ===========================================================================
 * 一之二之二、B5：「试一试」与调用日志的判读
 * ========================================================================= */

/**
 * 一次 fetch 拿到的响应该怎么展示：`text` / `image` / `download`。
 *
 * ## 为什么判据在这里而不是在 TryRunner.vue 里
 *
 * 上一轮这个决定写在 SFC 的 `<script setup>` 里，于是「二进制不许走 text()」
 * 这条不变量只能靠 grep 源码去守 —— 而 grep 只认字面量，改一种写法就绕过。
 * 搬进模块之后它变成**返回值**断言：任何形态喂进去都必须给出且只给出一个通道。
 *
 * ## ⚠️ 这里**刻意没有** `redirect` 通道
 *
 * 上一版把 `resp.redirected` 当成最高优先级、短路成一个独立的 `redirect` 通道。
 * 那是**过宽**的判据：`redirected` 为真只说明「**任何一个**跳转被跟随了」，
 * 而规格 §8 限定的是「**302 资源**」。于是主调试面上的普通同源跳转
 * （`/step1 → /step2` 两步 mock、跳登录页…）全部丢失终点正文：
 * 本轮之前它们显示终点 body，本轮变成只显示一句「响应已跳转到 …」。
 *
 * 正确的关系是**两条独立的轴**：
 * **通道**（本函数）由 `Content-Type` / `Content-Disposition` 决定
 * 它回答「手上这些字节怎么显示」，而 fetch 跟随完成后手上**确实有**字节。
 * **是否发生过跳转**（`resp.redirected`）只决定**要不要额外给一行提示**，
 * 不决定读不读正文。
 *
 * 为什么两者可以分开：规格 §8 那句「不试图渲染」的前提是「blob 读不回来」。
 * 前提不成立时（字节已在手上）就没有理由丢弃它。而「读不回来」的那种情形
 * **根本走不到这里** —— 跨源 302 且目标无 CORS 时 fetch 直接 **reject**，
 * 落进 `onSend` 的 catch（文案见 `tryFetchErrorText`）。
 *
 * XSS 面不变：内联渲染仍只认 `isPreviewableImageMime` 白名单，
 * SVG / PDF 等一律走 download。
 */
export type TryChannel = 'text' | 'image' | 'download'

/** 判「手上这些字节要展示成什么」。纯函数，永不抛。 */
export function tryChannelOf(
  contentType: string | null | undefined,
  contentDisposition: string | null | undefined,
): TryChannel {
  const cd = (contentDisposition || '').toLowerCase()
  // 附件优先于 CT：非位图资源被强制 attachment（规格 §6 的安全分支），
  // 那类 mime 走 image 分支会拿一张 PDF 当图渲染。
  if (cd.includes('attachment')) return 'download'
  // ⚠️ 用白名单而不是 `ct.startsWith('image/')`：前缀判定会把 svg 划进
  // 可渲染那一侧（与 `isPreviewableImageMime` 同一个理由，见其 docstring）。
  if (isPreviewableImageMime(contentType)) return 'image'
  return 'text'
}

/**
 * 一次响应体读取的结果。**判别式就是 channel 本身**。
 *
 * ⚠️ 做成以 channel 为判别键的联合（而不是 `{kind, blob}` 另配一个 channel）：
 * 上一版返回 `{kind:'blob'|…}` 而调用方另按 `channel` 分支，于是
 * 「kind 与 channel 不一致」成为可能 —— 调用点写了
 * `read.kind === 'blob' ? read.blob : new Blob()`，那个 `new Blob()` 是
 * **静默兜底**：契约上不可达，可一旦 `readTryBody` 变了，
 * 现在**单一判别键**让「不一致」在类型上不可表达。
 */
export type TryBodyRead =
  | { channel: 'text'; text: string }
  | { channel: 'image'; blob: Blob }
  | { channel: 'download'; blob: Blob }

/** 读正文所需的最小面（`Response` 满足它；测试给桩即可）。 */
export interface TryBodySource {
  text(): Promise<string>
  blob(): Promise<Blob>
}

/**
 * 按通道决定**怎么读**响应体。返回值自带 channel（判别式），调用方无需再对齐。
 *
 * ## 为什么这是本文件里的一条函数而不是组件里的一行 if
 *
 * 「二进制不许走 `text()`」这条规则留在 SFC 里时，唯一的守卫是 grep 源码
 * 而 grep 认不出语义：`await resp.text()` 少个 await、换个变量名、
 * 挪进 helper，都照样绿。第一轮实测：把组件里的 `resp.blob()` 改成
 * `new Blob([await resp.text()])`，**全部 290 条断言照样通过**。
 *
 * 搬进模块之后它变成**返回值**：测试用桩 source 记录「到底哪个方法被调过」，
 * 断言「text 通道只调 text()、image/download 通道只调 blob()」，
 * 与 SFC 里的写法无关。
 *
 * 返回的 `channel` 与入参**逐字相同**（不是重新判一次）
 * 上一版返回 `{kind}`、调用方另按 `channel` 分支，两者的「不一致」
 * 只能靠调用点自己兜（而那个兜底是静默的）。现在判别键只有一个。
 */
export async function readTryBody(
  source: TryBodySource,
  channel: TryChannel,
): Promise<TryBodyRead> {
  if (channel === 'text') return { channel, text: await source.text() }
  return { channel, blob: await source.blob() }
}

/**
 * 字节的 sha256（十六进制小写）。`subtle` 缺省时读全局。
 *
 * ⚠️ 返回 `null` 而不是空串：**空串冒充摘要**会让比对把「不知道」当成
 * 「不一样/一样」—— 本项目已登记的三类假保证之一。
 *
 * ⚠️ `crypto.subtle` 只在 **secure context** 里存在（实测：纯 http + 非
 * localhost 主机名下 `isSecureContext === false` / `crypto.subtle === undefined`，
 * Chromium 129）。内部局域网部署正是那个形态。所以这里把 `subtle` 做成
 * **入参**：既能在 node 里注入真实现跑真摘要，也能在测试里注入 `null`
 * 把「环境不支持」那条路径钉成行为，而不是钉成一句注释。
 */
export async function sha256HexOf(
  bytes: ArrayBuffer,
  subtle?: SubtleCrypto | null,
): Promise<string | null> {
  const api = subtle === undefined ? globalThis.crypto?.subtle : subtle
  if (!api) return null
  try {
    const digest = await api.digest('SHA-256', bytes)
    return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, '0')).join('')
  } catch {
    return null
  }
}

/**
 * 一个「当前只持有一份字节」的槽位：换入时自动回收上一份。
 *
 * ## 为什么需要它（而不是组件里各写各的 revoke）
 *
 * 手写 `if (x) URL.revokeObjectURL(x)` 有**三个**漏点，而每一个都不会报错、
 * 只是慢慢吃内存（资源可达 11MB，一次页面几十次就是几百 MB）：
 * 1. 换入第二份时忘了回收第一份（「连点两次发送」）
 * 2. 清空界面的按钮直接 `state = null`，字段都没了、**revoke 无从下手**
 * 3. 卸载时忘了回收（或者只在清空时回收、卸载时漏掉）
 *
 * 本轮实测：把这三处分别去掉，**全部 306 条断言照样通过** —— 因为它们在 SFC 里，
 * 判据只能 grep 源码。做成一个槽位之后：
 * 「换入自动回收上一份」「卸载自动 dispose」变成**行为**，可用桩 URL 断言；
 * 调用点只剩 `slot.set()` / `slot.clear()`，**忘记回收不再是可写的代码**。
 */
export interface BlobSlot {
  /** 换入新字节（先回收上一份），返回本次的 objectURL。 */
  set(blob: Blob): string
  /** 回收当前这份并清空。幂等。 */
  clear(): void
  /** 卸载用：`clear()` + `dispose()`（顺序无关，两者都必需）。 */
  dispose(): void
  /** 当前 url；没有则空串。 */
  url(): string
}

export function createBlobSlot(io?: ObjectUrlHolderIo): BlobSlot {
  // io 可注入：node 没有 URL.createObjectURL，测试要能数 revoke 次数
  const holder = createObjectUrlHolder(io ?? {
    createUrl: (b: Blob) => URL.createObjectURL(b),
    revokeUrl: (u: string) => URL.revokeObjectURL(u),
  })
  let current = ''
  const forget = () => { current = '' }
  return {
    set(blob) {
      // release 在最前：换入新字节前先把上一份回收掉（漏这一步就是一次泄漏）
      holder.release()
      forget()
      // ⚠️ 这里**刻意没有** `if (disposed) return ''`：holder.dispose() 已经让
      // `begin()` 拿到无效凭据、`adopt()` 恒返回空串（实测确认）。再加一个
      // 同义的标志就是「第二道同样的检查」—— 写不出独立测试的防御分支正是
      // 本项目这几轮在删的东西，删掉比补一条恒真断言好。
      current = holder.adopt(holder.begin(), blob)
      return current
    },
    clear() {
      holder.release()
      forget()
    },
    dispose() {
      // 两步都必需：**顺序无关**（实测：holder.dispose() 不清 live，
      // 所以先 dispose 也照样能回收）。先前注释写「顺序不能换」是**过度声称** ——
      // 那条 order 断言断言的是一个不存在的行为差异，已一并删掉。
      holder.release()
      forget()
      holder.dispose()
    },
    url() {
      return current
    },
  }
}

/**
 * ## 为什么它必须是模块里的函数而不是模板里的 `v-if`
 *
 * 自拟的 5 条变异（`isAssetLog` 恒 true / 删过期守卫 / 删
 * `!exId||!projectId` 守卫 / 摘 `&& imgError` / `assetPayloadKind` 写错）
 * 组件树，grep 只能认字面量。而这是本次**主交付**的入口条件
 * 覆盖为零却混在「325 条全绿」里，是最坏的一种绿。
 *
 * 搬进模块之后，「能不能预览 / 缺什么」变成**返回值**：改坏它必红。
 * 模板只剩 `:disabled` / 文案一行绑定。
 */
export type LogPreviewGate =
  | { ok: true }
  /** 拿不到响应模板 id（未命中、或模板已被删除） */
  | { ok: false; reason: 'no-example' }
  /** 拿不到项目 id（路由没带上 / 抽屉被别处复用） */
  | { ok: false; reason: 'no-project' }

export function logPreviewGate(
  exampleId: string | null | undefined,
  projectId: string | null | undefined,
): LogPreviewGate {
  // 两个原因**分开报**：上一版合并成「该条日志没有关联响应模板」，
  // 于是缺 projectId 时也归因到模板 —— 排障方向直接被带偏。
  if (!exampleId) return { ok: false, reason: 'no-example' }
  if (!projectId) return { ok: false, reason: 'no-project' }
  return { ok: true }
}

/** 准入失败的文案（与 `LogPreviewGate.reason` 一一对应）。 */
export function logPreviewGateText(gate: LogPreviewGate): string {
  if (gate.ok) return ''
  return gate.reason === 'no-example'
    ? tr('assetLibrary.logGateNoExample')
    : tr('assetLibrary.logGateNoProject')
}

/**
 * `unknown` 的**成因**。
 *
 * ⚠️ 文案必须按成因说，不能一律说成「环境不支持」—— `shaVerdictOf` 的
 * unknown 有**四条**成因，其中**三条与环境无关**：脏数据场景下说
 * 「环境不支持」是一句**假原因**，会把排查方向带偏。
 */
export type ShaUnknownCause =
  /** 拿不到当前字节摘要：`crypto.subtle` 不存在（非 secure context）或 digest 抛错 */
  | 'no-digest'
  /** 日志里没有可比的摘要（302 行 / 非 summary 行） */
  | 'no-baseline'
  /** 日志摘要不是恰好 8 位小写 hex（脏数据 / 被人改过） */
  | 'dirty-baseline'
  /** 当前摘要短于 8 位（理论不该发生：sha256 恒 64 位） */
  | 'short-digest'

/** 由 `shaVerdictOf` 的**同一组判据**推出成因。`verdict !== 'unknown'` 给 null。 */
export function shaUnknownCauseOf(
  verdict: ShaVerdict,
  logSha: string | null | undefined,
  currentHex: string | null,
): ShaUnknownCause | null {
  if (verdict !== 'unknown') return null
  if (!currentHex) return 'no-digest'
  const sha = (logSha || '').toLowerCase()
  if (!sha) return 'no-baseline'
  if (!/^[0-9a-f]{8}$/.test(sha)) return 'dirty-baseline'
  return 'short-digest'
}

/**
 * 预览出来后要不要给「指纹核对」提示，以及提示什么。
 *
 * `shaVerdict === 'unknown' && imgError` —— 而**算不出指纹这条路径恰恰
 * 不产生 `imgError`**（`sha256HexOf` 返回 null、不抛、没有 catch 分支）。
 * 于是 DEPLOY.md 记载的默认部署（`http://服务器IP`）里
 * `unknown` + 无错误 ⇒ **什么都不显示**，与用户手册承诺的
 * 「界面显示『无法核对是否变更』」直接矛盾。
 *
 * 判据三件事一起看，缺一不显示：
 * `hasPreview`：**确实**已经渲染出东西（没预览时说「无法核对」是噪声）
 * `kind !== 'url'`：URL 型资源没有字节可比，指纹无意义
 * `verdict`：`changed` / `unknown` 分别给句子；`same` 给空串
 * （无警告**即**「已核对一致」，三态在界面上可区分，不构成假保证）
 *
 * ⚠️ `unknown` 的文案**按成因走**（第四个入参）：只有 `no-digest` 才是
 * 「环境不支持计算指纹」；脏摘要说「摘要格式异常」，没有基线说「没有可比对的指纹」。
 * 一律写成「当前环境不支持」会在脏数据场景下给出**假原因**，
 * 把排查方向带到浏览器环境上，而真因在数据里。
 */
export function shaHintOf(
  verdict: ShaVerdict,
  kind: 'bytes' | 'url',
  hasPreview: boolean,
  cause: ShaUnknownCause | null = null,
): string {
  if (!hasPreview || kind === 'url') return ''
  if (verdict === 'changed') return tr('assetLibrary.shaChanged')
  if (verdict === 'unknown') {
    switch (cause) {
      case 'no-digest': return tr('assetLibrary.shaUnknownNoDigest')
      case 'no-baseline': return tr('assetLibrary.shaUnknownNoBaseline')
      case 'dirty-baseline': return tr('assetLibrary.shaUnknownDirtyBaseline')
      case 'short-digest': return tr('assetLibrary.shaUnknownShortDigest')
      default: return tr('assetLibrary.shaUnknown')
    }
  }
  return ''
}

/** 从 Content-Disposition 取下载文件名；取不到给 `fallback`。永不抛。 */
export function downloadNameOf(
  contentDisposition: string | null | undefined,
  fallback: string,
): string {
  const cd = contentDisposition || ''
  // 优先 RFC 5987 的 `filename*=UTF-8''…`（含非 ASCII 时后端才发这一项），
  // 它优先于 `filename="…"`（RFC 6266 §4.3）。
  const star = /filename\*\s*=\s*(?:UTF-8|utf-8)?'[^']*'([^;]+)/i.exec(cd)
  // token 形态（`filename=x.png`，无引号）**必须**支持：资源响应走
  // `asset_store.content_disposition` 一定带引号，但用户可以在响应头编辑器里
  // 给一条 text/json 模板手写 `Content-Disposition: attachment; filename=x.png`
  // —— 那条路径同样会进「试一试」的 download 通道。只认引号形态的话，
  // 那种响应会以 blob 的默认名（"download"）存盘，用户认不出是什么文件。
  const plain = /filename\s*=\s*(?:"([^"]*)"|([^;]*))/i.exec(cd)
  const raw = star?.[1] ?? plain?.[1] ?? plain?.[2] ?? ''
  const name = raw.trim().replace(/^["']|["']$/g, '')
  if (!name) return fallback
  try {
    return decodeURIComponent(name) || fallback
  } catch {
    // 非法百分号编码：给**原始**值而不是空串 —— 空串会让浏览器用文件名兜底成
    return name || fallback
  }
}

/**
 * 日志响应体的三种形态（后端 B3 只写这三种，见 `routers/mock.py` 的 `log_body`）。
 *
 * `summary` 与 `redirect` 是**结构**判读，不是「正文里有没有 sha256:」——
 * 后者会被一条**普通**响应体里恰好出现 `sha256:` 字样骗到（用户 mock 一个
 * 哈希接口就会），那时界面会显示「查看图片」而预览端点回 400。
 */
export type LogBodyKind =
  | { kind: 'plain'; text: string }
  /** `{CT} · {字节数}B · sha256:{前 8 位}`；`sha` 恒为 8 位小写 hex 或空串 */
  | { kind: 'summary'; text: string; contentType: string; bytes: number; sha: string }
  /** `302 → {脱敏地址}` */
  | { kind: 'redirect'; text: string; url: string }

/**
 * 判读日志里的响应体。**整串**匹配，不是 `includes`。
 *
 * 分隔符与后端逐字一致（`routers/mock.py` 的 `log_body` 两个 f-string）：
 * ` · ` 是 U+00B7 MIDDLE DOT 两侧各一个空格，`→` 是 U+2192。
 * 写成 `.` 或用 `includes` 都会与写侧分叉 —— 那正是本轮要消灭的第二份判据。
 *
 * ⚠️ `sha` 刻意**不是**「正文里出现的第一段 hex」：`is_` 那种写法在
 * 「CT 里带参数」「字节数后面跟别的字」时都会取错，而取错的后果是
 * 「图已变更」这个提示**假阳**（用户被告知图变了，其实没变）。
 * 整串正则 + 恰好 8 位，才与写侧一一对应。
 */
export function logBodyKindOf(body: string | null | undefined): LogBodyKind {
  const text = typeof body === 'string' ? body : ''
  const redirect = /^302 → (.+)$/.exec(text)
  if (redirect) return { kind: 'redirect', text, url: redirect[1] }
  const summary = /^(\S+) · (\d+)B · sha256:([0-9a-f]{0,8})$/.exec(text)
  if (summary) {
    return {
      kind: 'summary',
      text,
      contentType: summary[1],
      bytes: Number(summary[2]),
      sha: summary[3],
    }
  }
  return { kind: 'plain', text }
}

/**
 * 「图已变更吗」的三态判定。
 *
 * ⚠️ 第三态 `unknown` 是**本函数存在的理由**：`crypto.subtle` 只在
 * **secure context** 里存在（实测：纯 http + 非 localhost 主机名下
 * `isSecureContext === false`、`crypto.subtle === undefined`，Chromium 129）。
 * 内部局域网部署正是这个形态，那里若按二值处理就会得出
 * 摘要本身也可能缺失/短于 8 位（脏数据、302 行），同样判 unknown。
 */
export type ShaVerdict = 'same' | 'changed' | 'unknown'

/**
 * 比对日志里的 sha256 前缀与当前字节的实际摘要。
 *
 * `currentHex` 传 `null` 表示「拿不到摘要」（环境不支持），不是「摘要为空」。
 * `logSha` 必须是**恰好 8 位小写 hex** 才参与比对 —— 少于 8 位（脏数据）
 * 判 unknown 而不是拿它去前缀匹配。
 */
export function shaVerdictOf(logSha: string | null | undefined, currentHex: string | null): ShaVerdict {
  if (!currentHex) return 'unknown'
  const sha = (logSha || '').toLowerCase()
  if (!/^[0-9a-f]{8}$/.test(sha)) return 'unknown'
  const cur = currentHex.toLowerCase()
  if (cur.length < 8) return 'unknown'
  return cur.slice(0, 8) === sha ? 'same' : 'changed'
}


/**
 * 「发生过跳转」时的提示行文案（**附加**提示，不取代正文）。
 *
 * ⚠️ 刻意**不承诺**拿到了跳转终点：跨源且目标无 CORS 时 fetch 会 reject，
 * 那种情形**根本走不到这里**（见 `tryFetchErrorText`）。文案因此只在有地址时
 * 附上地址，且**始终说明下面显示的是终点内容** —— 否则用户会以为看到的
 * 是自己那个模板的返回，而它其实来自跳转目标。
 *
 * ⚠️ 无地址那一支在**产品路径上不可达**：`redirected` 为真时 `resp.url` 恒为
 * 最终地址的字符串。保留它是给本函数做**纯函数契约**用（入参可以是空），
 * 不是给产品路径兜底 —— 所以别把它当「某条异常路径的保护」来依赖。
 */
export function redirectNotice(finalUrl: string | null | undefined): string {
  const u = (finalUrl || '').trim()
  return u
    ? tr('assetLibrary.redirectWithUrl', { url: u })
    : tr('assetLibrary.redirectPlain')
}

/**
 * ## 为什么不能直接显示 `e.message`
 *
 * 最常见的那条路径给出的就是一句英文浏览器报错：`TypeError: Failed to fetch`。
 * 它出现在跨源 302 且目标站点不回 CORS 头时 —— 而那正是 URL 型资源的**主场景**，
 * 不是边角（DEPLOY.md 记载的默认部署 `-p 80:80` + `http://服务器IP`）。
 * 把 `String(e.message)` 直接透出去，等于在手册主路径上给用户一句英文，
 * 且不告诉他**最可能的原因**。
 *
 * `no-cors` 模式能绕开 CORS，但响应变成 opaque：status/url/headers/body
 * **全部读不到**（实测），只剩一个空壳 —— 比报错更糟，故不采用。
 * 服务端代取则违反规格 §6「不代抓」，且出网即 SSRF 原语。后端
 * `routers/assets.py` 的 docstring 里写着同一条。
 */
export function tryFetchErrorText(e: unknown): string {
  // ⚠️ 只看 `e.name`，**不取也不显示 `e.message`** —— 那正是英文来源。
  // TypeError 是 fetch 层网络失败的形态（连响应头都没拿到）；
  // 其余异常类型信息未知，一律走同一句，不给兜不住的分类。
  const isNetwork = (e as { name?: unknown })?.name === 'TypeError'
  return tr(isNetwork ? 'assetLibrary.fetchFailedNetwork' : 'assetLibrary.fetchFailedOther')
}

/* ===========================================================================
 * 一之三、响应格式 ↔ Content-Type（供编辑器与测试共用）
 * ========================================================================= */

/**
 * 响应格式 → Content-Type（与「格式化 / 校验 / 预览」使用同一套语义）。
 *
 * ## 为什么从 SFC 搬出来
 *
 * 它原本是 `ExampleEditor.vue` 里的局部 const，两个消费者：
 * `onFormatChange` 按它写 CT、`syncFormatFromHeaders` 按它**反推**格式。
 * 留在组件里时，第二条只能靠**读源码**去守（上一版就是这么做的），而读源码
 * **表里写 `"asset":`（带引号的键）** 与
 * **`isReverseUnmappableFormat` 改成 `return fmt === 'asset' && false`**。
 * 搬出来之后两条都变成**行为断言**（`Object.keys()` 不含 asset /
 * `isReverseUnmappableFormat('asset') === true`），源码形状不再重要。
 *
 * ## ⚠️ `asset` **刻意缺席**，而且必须缺席这张表（而不是加一个错的 CT）
 *
 * 这张表有**两个**消费者，缺席对两者的意义不同：
 * 1) `onFormatChange`：加了就给 asset 写死一个 CT。而 asset 的 CT 由**具体那个
 * 资源**决定（png / pdf / text 都可能），写死的那个必然与实际不符，
 * 且运行时**会忽略显式 CT** —— 所以它是纯粹的错误信息。
 * 2) `syncFormatFromHeaders`：这张表是反推的**权威名单**，表里没有的格式
 * 不会被 CT 反推出来（规格 §9 已定：asset 的 CT 无法反推）。
 * 两处都靠「asset 不在这张表里」达成，不需要额外的标志位。
 *
 * 这几个值就是编辑器顶部那几个 tab 的格式名，与后端
 * `models/example.py` 的 `response_format` 列取值一一对应。
 */
export const RESP_FORMAT_TO_CT: Readonly<Record<string, string>> = {
  json: 'application/json',
  xml: 'application/xml',
  html: 'text/html',
  text: 'text/plain',
  // 删掉 `image: 'image/png'`：内联 base64 的「图片」格式下线了。
  //
  // ⚠️ 别把它加回来 —— 这个表是**反推**表（从响应头 Content-Type 拨回
  // 编辑器的格式 tab）。`image` 一旦留在这里，一个 `image/png` 的响应头
  // 就会把模板拨到一个**已经不存在**的格式上；而 `asset` 恰恰**不能**放在
  // 这里（它的 CT 由被引用的资源决定，同一个 CT 可以来自任何格式）。
  // 加回 image 等于让「资源格式」和「图片格式」在反推路径上重新纠缠。
}

/**
 * 这个格式**无法从 Content-Type 反推**吗？（`asset` 是唯一一个）
 *
 * 与「不在 `RESP_FORMAT_TO_CT` 里」是**两件事**，不要合并：
 * 表里没有它 ⇒ 反推的权威名单不含它（名单侧）
 * 本函数说它不可反推 ⇒ `onFormatChange` 跳过写 CT，**且**必须在反推**之前**
 * 短路，否则模板里残留的 CT 会把 asset 模板拨回 JSON（分支侧）
 *
 * `return fmt === 'asset' && false` 会**同时**破坏上面两条行为，
 * 而当时那两条「位置判据」（读源码比对下标先后）都抓不到
 * 它们只看代码在哪，没看它返回什么。有独立落点才谈得上被单测盯住。
 */
export function isReverseUnmappableFormat(fmt: string): boolean {
  return fmt === 'asset'
}

/**
 * 首次进入 / 切换 example 时，从已有数据反推该高亮哪个格式 tab。
 * 返回 `''` 表示**不动**（保留上一轮选择 / 默认 json）。
 *
 * ## 为什么要把它从组件里搬出来
 *
 * 判定原先内联在 `ExampleEditor.vue::syncFormatFromHeaders` 里，**没有任何
 * 测试**能碰到它 —— 那个运行器没有 SFC 编译，只能读源码认字面量，于是
 * 「把短路条件 `|| RESP_FORMAT_TO_CT[fmtField]` 去掉」这条变异**全绿逃逸**
 * （实测：445 条断言无一变红）。而去掉它的后果是：存量
 * `response_format='json'` 的模板不再被短路，若用户手填过
 * `Content-Type: application/xml`，编辑器会把 tab 拨到 xml
 * **「保存后格式被悄悄改掉」**，正是本函数自己注释里反对的那类事故。
 *
 * 与 `isReverseUnmappableFormat` 是同一条理由（那里也记着「把它改成
 * `&& false` 会同时破坏两条行为，而当时那两条位置判据都抓不到」）：
 * **判据必须是可被返回值断言盯住的纯函数**，位置判据只说明代码在哪，
 * 不说明它返回什么。
 *
 * 三级优先级（照搬组件原注释）：
 * 1) `response_format` 字段本身（权威）
 * 2) `Content-Type` 反推（兼容老数据 / 用户手填）
 * 3) 都没有 → 返回 `''`，不动
 *
 * ⚠️ 第 1 步对 `asset` 同样生效（规格 §9）：asset 的 CT 由**具体那个资源**
 * 决定（png / pdf / text 都可能），从 CT 反推回去不可逆 —— 一个
 * `application/pdf` 既可能是 asset 模板，也可能是手填的普通文本响应。
 */
export function resolveFormatOnLoad(
  responseFormat: string | null | undefined,
  headers: Record<string, unknown> | null | undefined,
): string {
  const fmtField = String(responseFormat || '').toLowerCase()
  if (fmtField && (isReverseUnmappableFormat(fmtField) || RESP_FORMAT_TO_CT[fmtField])) {
    return fmtField
  }
  // CT 的 key 大小写不敏感（'content-type' / 'Content-Type' 都认）
  const hdrs = headers || {}
  let ct = ''
  for (const k of Object.keys(hdrs)) {
    if (k.toLowerCase() === 'content-type') {
      ct = String(hdrs[k] || '').toLowerCase().trim()
      break
    }
  }
  if (!ct) return ''
  // 用 includes 兼容 "application/json; charset=utf-8" 这种带参数的写法
  for (const [fmt, mapped] of Object.entries(RESP_FORMAT_TO_CT)) {
    if (ct.includes(mapped)) return fmt
  }
  return ''
}

/** 资源格式下被锁住的响应头（规格 §6 与 §8 都要求「Content-Type 灰掉」）。 */
export const CONTENT_TYPE_LOCK: readonly string[] = ['content-type']

/**
 * 某个 key 是否被锁住（锁定 ⇒ 置灰 + tooltip 说明原因；**删除按钮保留** ——
 * 删除该行 = 清空它，运行时按格式/资源 mime 自行派发 CT）。
 *
 * ## 为什么锁而不是删掉那一行
 *
 * 让人白填一个**不生效**的值比不让人填更糟：资源格式下运行时一律
 * 按字节 / 资源 mime 派发 CT 并**忽略**显式 CT（规格 §6 的优先级反转）。
 * 但**只锁 CT 这一个键** —— 同一反转不针对 `X-` 开头那些、缓存控制、CORS，
 * 它们在资源响应里照样生效，锁掉是误伤。
 *
 * ## 三条边界，每条都有行为断言（上一版全是「读源码认字面量」，能被绕）
 *
 * 1. **空 key 永不锁定**：否则「+ 新增」那一行空行会被锁死，用户连键都打不进去。
 * 2. **大小写不敏感**：HTTP 头名不区分大小写，而用户手填的 `content-type`
 *    与规格、注释里的主口径 `Content-Type` **都合法** —— 最容易漏的就是这条。
 * 3. **只比已列出的键**：其它行（X- 头、CORS）照常可编辑。
 */
export function isHeaderKeyLocked(key: string, lockedKeys: readonly string[]): boolean {
  const k = (key || '').trim().toLowerCase()
  if (!k) return false
  return lockedKeys.some((x) => String(x || '').trim().toLowerCase() === k)
}

/* ===========================================================================
 * 二、并发闸门
 * ========================================================================= */

export interface Limiter {
  /** 跑一个任务：到达上限时排队。返回任务的返回值。 */
  run<T>(task: () => Promise<T>): Promise<T>
  /** 当前在飞 + 排队的总数。测试用它断言上限真的生效。 */
  pending(): number
}

/* ===========================================================================
 * 三、上传失败文案
 * ========================================================================= */

export interface UploadFailure {
  /** 出错的那个文件名（本地拿得到，后端重名文案里没有） */
  file: string
  /** 后端给的原因 */
  reason: string
}

export type UploadResultLevel = 'success' | 'warning' | 'none'

export interface UploadResult {
  level: UploadResultLevel
  text: string
}

/**
 * 从 axios 错误里取后端文案。
 *
 * 取值链与 `api/client.ts` 的响应拦截器**保持一致**：
 * `data.message` → 422 的 `data.detail`（数组，交给 `detailToUserText` 翻成人话）
 * → 纯字符串 body → fallback。
 *
 * `detailToText` 由调用方注入（生产传 `detailToUserText`，测试传桩）：本文件
 * 不直接依赖 errorText 的 `detail` 处理。
 *
 * 原来这里**只认 `message`**，`message_key` 与
 * `message_en` 都被跳过 —— `/api/assets` 的重名错误明明带
 * `message_key: errors.asset.nameTaken`，英文界面仍显示中文原文。
 * 现在第一跳交给 `errorText.ts::appErrorText`（与全局同一条判据），
 * 注入的 `detailToText` 只处理它剩下的那条路。
 */
export function errorTextOf(
  e: unknown,
  fallback: string,
  detailToText?: (detail: unknown) => string,
): string {
  const data = (e as { response?: { data?: unknown } })?.response?.data
  const obj = data as { message?: unknown; detail?: unknown } | undefined
  if (obj !== undefined && obj !== null && typeof obj === 'object') {
    // 目录键 → message_en（en）→ message，与 `appErrorText` 同一条判据
    const localized = appErrorText(obj as Record<string, unknown>)
    if (localized) return localized
    if (obj.detail !== undefined && obj.detail !== null && detailToText !== undefined) {
      const text = detailToText(obj.detail)
      if (text) return text
    }
    if (typeof obj.detail === 'string' && obj.detail) return obj.detail
  }
  if (typeof data === 'string' && data) return data
  const transport = transportErrorText(e)
  if (transport) return transport
  return fallback
}

/**
 * 同 `errorTextOf`，但**先把 Blob 响应体解出来**。
 *
 * `responseType: 'blob'` 的请求被 axios 拒收时，`error.response.data` 是 Blob
 * 而不是对象 —— 直接交给 `errorTextOf` 只会命中 fallback，后端那句可排障的
 * 文案（如「资源内容已损坏，无法预览，请重新上传」）被整条丢掉。本函数只做
 * 形态归一：JSON 就解析，非 JSON（反代 HTML 错误页）当纯文本，然后**原样交给
 * `errorTextOf`**（判据只有一份，以后它加分支这里自动跟上）。
 *
 * 调用方：`api/assetImage.ts::exampleImageErrorText`（历史入口）、
 * `AssetResponsePreview.vue`（预览失败；资源库弹窗复用同一组件）、
 * `AssetLibraryView.vue`（下载失败）。
 */
export async function blobErrorTextOf(
  e: unknown,
  fallback: string,
  detailToText?: (detail: unknown) => string,
): Promise<string> {
  const data = (e as { response?: { data?: unknown } })?.response?.data
  if (typeof Blob !== 'undefined' && data instanceof Blob) {
    const raw = await data.text()
    let parsed: unknown
    try {
      parsed = JSON.parse(raw)
    } catch {
      parsed = raw
    }
    return errorTextOf({ response: { data: parsed } }, fallback, detailToText)
  }
  return errorTextOf(e, fallback, detailToText)
}

/**
 * 原因前面该不该加文件名。
 *
 * 后端上传路径只有这几类文案（已逐一核对 `routers/assets.py` 与
 * `services/asset_store.py`，穷举而非抽样）：
 *
 * | 触发 | 文案 | 含文件名？ |
 * |---|---|---|
 * | 超单文件大小 | `{filename} 为 11.2MB，超过单文件上限 10MB` | **含**（且是净化后的全名） |
 * | 撞名（唯一索引） | `资源名已存在，请换一个名字` | 不含 |
 * | 超项目配额 | `项目资源已用 200 MB / 上限 200MB，请先清理` | 不含 |
 * | 资源名不合法 | `资源名不合法：'logo'（…）` | 不含**文件名**，只含归一化后的**资源名** |
 *
 * 所以判据只有一个：**文案里有没有出现这个文件名**。
 *
 * 有问题，成立，而且比「无测试」严重：后端那两条不含文件名的文案里，
 * `资源名不合法：'logo'` 恰好含 stem `logo` → 误判「已点名」→ **不前置** →
 * 一次拖 5 个文件时用户根本不知道是哪一个 `logo` 不合法。同理中文名
 * `资源.png` 撞上 `项目资源已用…` 也会误判。**宁可多前置一次，也不要丢掉点名**
 * 前置的最坏结果是文案里名字出现两遍，丢掉的最坏结果是用户无从下手。
 */
export function shouldPrefixFileName(file: string, reason: string): boolean {
  if (!reason) return true
  // File.name 只给末段，但调用方可能传完整路径，所以两种分隔符都要切。
  // ⚠️ 只切 '\\' 会漏掉 '/'：传 'sub/dir/logo.png' 时 name 仍是整串，
  //    `reason.includes(name)` 判否 → 误判「后端未点名」→ 产出冗长重复文案。
  const name = file.split('\\').pop()?.split('/').pop() ?? file
  if (name && reason.includes(name)) return false
  return true
}

/** 汇总最多点名几个失败文件，其余折叠成计数。 */
export const UPLOAD_FAILURE_SHOWN = 3

/**
 * 把一批上传结果汇总成**一条**消息。
 *
 * 两个坑（都踩过）：
 * - 有失败时不能走 success（绿色）报「成功 3 个，失败 2 个」—— 那是在报喜。
 *   有失败一律 warning。
 * - 逐文件 toast 会把屏幕糊满（20 个文件全失败 = 20 个弹窗）。所以只报一次，
 *   最多点名 `UPLOAD_FAILURE_SHOWN` 个文件。
 */
export function reportUploadResult(ok: number, failures: UploadFailure[]): UploadResult {
  if (failures.length === 0) {
    return ok > 0 ? { level: 'success', text: tr('assetLibrary.uploadDone', { n: ok }) } : { level: 'none', text: '' }
  }
  const shown = failures
    .slice(0, UPLOAD_FAILURE_SHOWN)
    .map((x) => (shouldPrefixFileName(x.file, x.reason)
      ? tr('assetLibrary.uploadFailureItem', { file: x.file, reason: x.reason })
      : x.reason))
    .join('；')
  const rest =
    failures.length > UPLOAD_FAILURE_SHOWN
      ? tr('assetLibrary.uploadMore', { n: failures.length - UPLOAD_FAILURE_SHOWN })
      : ''
  const prefix = ok > 0 ? tr('assetLibrary.uploadDonePrefix', { n: ok }) : ''
  return {
    level: 'warning',
    text: `${prefix}${tr('assetLibrary.uploadFailed', { fail: failures.length, list: shown })}${rest}`,
  }
}

/**
 * 正文形态 ↔ 响应格式的一致性。
 *
 * ## 为什么要有这个判定
 *
 * 「切到资源」这个动作**总会成功**（那只是个 radio），但正文不是
 * 预览卡只给「有未保存的改动」—— **空白与「坏了」无法区分**
 *
 * ## 判据照抄后端
 *
 * `asset_response.py`：`asset` 必须**整串**是 `asset:<数字>`。
 * 这里只做**提示**，权威校验在后端。
 */

/**
 * 资源格式下正文的形态警告；正常时返回 ''。
 *
 * 起**只服务 asset 一个格式**（内联 base64 的 image 格式下线，
 * 那条 base64 字母表判据随之删除）。
 *
 * 它**不是用法说明**（用法说明归手册），而是「你眼前这个值有问题」：原先
 * 切到资源后正文区一片空白、预览卡只给「有未保存的改动」，用户无法区分
 * 「我还没保存」和「这格式根本渲染不出来」。正文合法时返回空串，不占地方。
 *
 * 空正文返回 ''：那种情况交给「保存后可预览」那条提示，不在这里重复报。
 */
export function binaryShapeWarningFor(
  format: string | null | undefined,
  body: string | null | undefined,
): string {
  if (format !== 'asset') return ''
  const parsed = parseAssetRef(body)
  if (parsed.kind === 'empty' || parsed.kind === 'ok') return ''
  if (parsed.kind === 'bad-id') return tr('assetLibrary.assetBodyBadIdHint')
  return tr('assetLibrary.assetBodyHint')
}

/**
 * 解析资源引用正文。**前端唯一判据**，父组件取 id、卡片判态、引用文本
 * 校验都走这里，不各自写正则。
 *
 * 与后端 `services/asset_refs.parse_asset_ref` 同一形态：
 * `^\s*asset:([1-9][0-9]{0,9})\s*$`，且数值 ≤ `MAX_ASSET_ID`。
 * （0 / 前导零 / 超 10 位 / 越过 INT 上界），而不是笼统的
 * 「不是 asset:<id> 形态」。
 */
export type AssetRefParse =
  | { kind: 'empty' }
  | { kind: 'ok'; id: string }
  | { kind: 'bad-id' }
  | { kind: 'bad-shape' }

const ASSET_SPACE_CLASS =
  '\\t\\n\\v\\f\\r\\x1c-\\x1f \\x85\\xa0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000'
const STRICT_ASSET_REF_RE = /^asset:([A-Za-z0-9][A-Za-z0-9._:-]{0,127})$/
const ASSET_SPACE_TRIM_RE = new RegExp(`^[${ASSET_SPACE_CLASS}]+|[${ASSET_SPACE_CLASS}]+$`, 'g')

export function trimAssetSpace(raw: string | null | undefined): string {
  return (raw ?? '').replace(ASSET_SPACE_TRIM_RE, '')
}

export function parseAssetRef(body: string | null | undefined): AssetRefParse {
  const b = trimAssetSpace(body)
  if (!b) return { kind: 'empty' }
  const strict = STRICT_ASSET_REF_RE.exec(b)
  if (strict) {
    return { kind: 'ok', id: strict[1] }
  }
  return /^asset:/i.test(b) ? { kind: 'bad-id' } : { kind: 'bad-shape' }
}

/**
 * 输入框归一：把用户粘贴/手打的整串引用还原成 `asset:` 之后的部分。
 *
 * 资源卡输入框有视觉固定前缀 `asset:`，draft 只该存 ID 本身。**归一必须发生在
 * 输入时**：Ctrl/Cmd+S 保存不会触发 blur，只在失焦时剥前缀会把
 * `asset:asset:123` 直接写进正文并保存。
 * 输入与失焦因此共用这一份实现，不在两处各写一遍。
 *
 * 只剥前缀与外围空白，不改写其中的字符（`asset:1٢` 继续原样交给
 * {@link parseAssetRef} 判非法），前缀大小写不敏感（用户可能手打 `ASSET:`）。
 */
/**
 * 不可见格式字符：Unicode `Cf` 全类。用属性转义而不是手写清单 —— 手写版
 * （U+200B-200F / U+2060 / U+00AD / U+180E / U+FEFF）漏过 U+202E（RLO）、
 * U+061C（ALM）、U+2066-2069 等，粘贴进来时输入框只显示「7」、预览却报格式
 * 错误。
 * 也不要用 `String.trim()` 的口径代替：除 U+FEFF 外 Cf 都不是空白，而 U+FEFF
 * 虽被 JS `trim()` 当空白，Python 的 `\s` 却不认—— 统一在这里剥掉。
 * 不剥掉的话，`\u200Basset:7` 会绕过前缀识别，被拼成 `asset:\u200Basset:7`
 * 界面上看起来是 7，保存的却是脏串。
 */
const INVISIBLE_RE = /\p{Cf}/gu

/**
 * 资源引用输入框的开头前缀（可带空白、可多层、大小写不敏感）。
 * 空白用后端同口径集合（见 ASSET_SPACE_CLASS）：U+0085 等 Python 空白若漏掉，
 * `\u0085asset:7` 会原样留在输入框里，而运行时其实认它是合法引用。
 * 用一次正则替换而不是 `while + toLowerCase + trim` 循环：后者每轮都对
 * 剩余整串重做一次规范化，`'asset:'.repeat(20000) + '7'` 实测 535ms；
 * 粘贴超长串时输入会卡住。
 */
const LEADING_ASSET_PREFIX_RE =
  new RegExp(`^(?:[${ASSET_SPACE_CLASS}]*asset:)+[${ASSET_SPACE_CLASS}]*`, 'i')
const ASSET_PREFIX_RE = new RegExp(`^[${ASSET_SPACE_CLASS}]*asset:`, 'i')

/** 去掉不可见格式字符。只用于**输入框**语义，不参与安全判定。 */
function stripInvisible(raw: string | null | undefined): string {
  return (raw ?? '').replace(INVISIBLE_RE, '')
}

/**
 * 原文是否**以** `asset:` 前缀开头（允许前导空白与不可见格式字符）。
 *
 * 卡片用它判断「外部载入 / AI 回填的正文是不是一个带前缀的引用」：是且
 * 形态不规范时才把归一后的正文回写；像 `hello` 这种形态错误**不能**被
 * 改写成 `asset:hello`（那会把「不是引用」悄悄变成「引用 ID 非法」）。
 */
export function isAssetRefPrefixed(raw: string | null | undefined): boolean {
  return ASSET_PREFIX_RE.test(stripInvisible(raw))
}

export function assetRefInputOf(raw: string | null | undefined): string {
  // 前缀：先剥不可见字符，再一次剥掉所有前导 `asset:`（含中间空白）。
  return trimAssetSpace(stripInvisible(raw).replace(LEADING_ASSET_PREFIX_RE, ''))
}

/*
 * ===========================================================================
 * 资源列表筛选
 * =========================================================================
 *
 * 「资源 ID」筛选框的取值校验。
 *
 * ## 为什么要一个纯函数，而不是在 SFC 里随手 Number()
 *
 * 两条边界都很难靠肉眼在 SFC 里发现，而它们的后果都是「筛选悄悄失效」：
 *
 * 1. `Number('')` 是 **0**，不是 NaN。空输入会被当成「查 id=0」
 * 「参数不合法」的报错，却完全不知道是自己清空了搜索框。
 * 2. `Number('12abc')` 是 NaN，但 `Number(' 12 ')` 是 12（空格被吞）、
 * `Number('1e3')` 是 1000、`Number('+12')` 是 12、`Number('0x1f')` 是 31
 * 这些「看起来像数字」的写法直接发出去要么 422、要么**悄悄查了另一个 id**。
 *
 * 所以把判定收成一处、返回可执行的话，UI 只需照着显示。
 * 两道互不依赖的防线：前端拦体验（就地提示、不发请求），
 * 后端 `asset_id: int = Query(None, ge=1)` 拦契约。
 */

/** 校验结果。`value: null` 表示「空输入 = 不过滤」，不是错误。 */
export type AssetIdFilterResult =
  | { ok: true; value: string | null }
  | { ok: false; message: string }

/** 资源 ID 非法时的统一话术。有意只此一句，UI 与测试都引用它。
 *  是函数而不是常量：常量在 import 时求值一次，切语言后会停在旧语言。 */
export function assetIdInvalidMessage(): string {
  return tr('assetLibrary.idInvalid')
}

export function parseAssetIdFilter(raw: string | null | undefined): AssetIdFilterResult {
  let s = (raw ?? '').trim()
  if (/^asset:/i.test(s)) s = s.slice(6).trim()
  if (s.startsWith('#')) s = s.slice(1).trim()
  if (s === '') return { ok: true, value: null }
  if (!/^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/.test(s)) return { ok: false, message: assetIdInvalidMessage() }
  return { ok: true, value: s }
}

/** 类型筛选下拉的三个选项。空串 = 不过滤（不是「什么都不返回」）。 */
export const ASSET_KIND_OPTIONS: ReadonlyArray<{ value: '' | 'upload' | 'url'; labelKey: string }> = [
  { value: '', labelKey: 'assetLibrary.kindAll' },
  { value: 'upload', labelKey: 'assetLibrary.kindUpload' },
  { value: 'url', labelKey: 'assetLibrary.kindUrl' },
]

/**
 * 类型筛选值 → 传给后端的 kind。空串映射成 null（=不过滤）。
 *
 * 单独抽出来的理由：**后端只认 `upload` / `url` 两个字面量**。
 * 直接把下拉的 value 发过去时空串会变成 `?kind=`，而 `Literal` 会给 422。
 * 记在这里而不是散在两个 SFC 里，因为这是「下拉值 ↔ 后端枚举」的唯一映射表。
 */
export function assetKindParam(v: string | null | undefined): 'upload' | 'url' | null {
  return v === 'upload' || v === 'url' ? v : null
}

/*
 * ===========================================================================
 * 响应模板「格式草稿」
 * =========================================================================
 *
 * 用途：ExampleEditor 在 JSON / XML / HTML / Text / asset 之间切换时，
 * 把当前格式的正文存入草稿、把目标格式的草稿取出作为新正文。
 *
 * 设计约束：
 * 草稿仅会话内有效（组件内存），不写 localStorage、不入库。
 * 空白正文（含换行）不建草稿键：避免用户误敲空格触发「有草稿」的离开确认。
 * 同格式切换是 no-op：防止把当前脏值写回自己的草稿位造成「旧值复活」。
 *
 * 这两个函数是**唯一真源**：ExampleEditor 不允许自己手写草稿状态转移，
 * 否则行为断言无法 import，等于把缺陷放进盲区（见仓库既有教训：
 * 「手写第二份词法器是缺陷之源」）。
 */

/** 响应模板支持的 5 种正文格式 */
export type ResponseFormat = 'json' | 'xml' | 'html' | 'text' | 'asset'

/**
 * 当前格式之外，有多少个格式还留着非空草稿。
 * 「宽语义」未保存判定用：> 0 即视为有未保存内容。
 * 空白（含换行）不算草稿 —— 否则用户误敲空格就会触发离开确认。
 */
export function countOtherFormatDrafts(
  drafts: Partial<Record<ResponseFormat, string>> | null | undefined,
  currentFormat: ResponseFormat,
): number {
  if (!drafts) return 0
  let n = 0
  for (const [fmt, text] of Object.entries(drafts)) {
    if (fmt === currentFormat) continue
    if (typeof text === 'string' && text.trim() !== '') n++
  }
  return n
}

/**
 * 格式切换的纯状态转移：
 * 1. 当前正文（非空白）存入 drafts[currentFormat]
 * 2. 取回 drafts[nextFormat] 作为新正文（没有则空串）
 *
 * 同格式切换是 no-op：正文与草稿都不动（避免把脏值写回自己的草稿位）。
 *
 * ⚠️ 正文**空白时必须删除**该格式的草稿键，不能只跳过写入（评审实测）：
 * 用户在 JSON 写了 A → 切走（json 草稿 = A）→ 切回 → 手动清空正文 → 再切走。
 * 若只跳过写入，旧草稿 A 原样留着，再切回时 A 复活 —— 用户删掉的文本回来了，
 * 删除操作等于没生效。空白 = 用户明确表达了「这里没有内容」，草稿要跟着消失。
 */
export function switchFormatDraft(
  drafts: Partial<Record<ResponseFormat, string>> | null | undefined,
  currentFormat: ResponseFormat,
  currentBody: string | null | undefined,
  nextFormat: ResponseFormat,
): { drafts: Partial<Record<ResponseFormat, string>>; body: string } {
  const base: Partial<Record<ResponseFormat, string>> = { ...(drafts || {}) }
  if (currentFormat === nextFormat) {
    return { drafts: base, body: currentBody ?? '' }
  }
  const body = typeof currentBody === 'string' ? currentBody : ''
  if (body.trim() !== '') base[currentFormat] = body
  else delete base[currentFormat]
  const nextBody = base[nextFormat] ?? ''
  return { drafts: base, body: nextBody }
}
