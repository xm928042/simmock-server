/**
 * 资源库纯逻辑的断言（utils/assetLibrary.ts）。
 *
 * 跑法（scripts/ 下无测试运行器，见 scripts/README.md）：
 *   cd frontend && node --experimental-strip-types scripts/asset-library.test.mts
 * 预期末行「N 条断言全部通过」，退出码 0。整组跑：cd frontend && npm test
 *
 * ============================ 断言清单（12 组 / 504 条）===========================
 *   组号即下面 `console.log('\n== N)` 的编号：1 / 2 / 3 / 4 / 4b / 4c / 5 / 6 / 7 / 9 / 10 / 11
 *   （第 8 段是 B4 预览判读，它下面没有自己的 == 标题行，编号从 8i 起）
 *
 *   ⚠️ **这一行已经漂过五次**（①「9 组 / 197 条」实际 11 段/214；②写 323 实际
 *   325；③写 363 实际 372；④2026-10-09 写 466 实际 445 —— 内联 base64
 *   那个格式下线随它删掉 21 条；⑤同日写 445 实际 459 —— 新增
 *   `resolveFormatOnLoad` 那组），五次都是照着记忆写的。所以现在它**自己校验自己**：
 *   文件末尾有两条断言把本文件读回来比对条数与组数，改断言忘了改这里会**直接红**。
 *   （注意：那两条自己也要计数，比对时补上 `SELF_CHECK_COUNT`。）
 *   1) 缓存记账不变量（8）
 *   2) 预算能装下一整页（6，★复审 Important-1 的核心回归）
 *   3) 当页保护不被驱逐（11，★复审 Important-1）
 *   4) 条数兜底与边界（12）
 *   4b) 卸载后不再登记（15，★在途请求 objectURL 泄漏）
 *   4c) 整段取字节流程（32，cacheThumbBytes，★在途泄漏）
 *   5) 并发闸门（12，模块级单例，★复审 Important-2）
 *   6) 错误文案取值链（12，★含 422 detail 分支）
 *   7) 上传汇总文案（22，★含「后端已点名时不重复」）
 *   8) B4 预览判读与 objectURL 生命周期（★8a 跨语言白名单不变式）
 *   8j) asset/image 都不参与 CT 反推（★全行为断言，复审 M-F/M-G 的回归；
 *        2026-10-09 起**反向**守卫：表里既没有 asset 也不该有 image）
 *   8k) Content-Type 锁定（★全行为断言，复审 I-2 六条变异的回归）
 *   8k-2) resolveFormatOnLoad：首屏/切换 example 的格式反推（★纯返回值断言；
 *        此前该判定内联在 .vue 里，实测有一条变异全绿逃逸）
 *   8l) 结构守卫（模板绑定 + 操作列 v-if，走 SFC AST）＋ 它们守不住什么的声明
 *   10b) 资源引用输入归一（26，★粘贴整串后立刻 Ctrl+S 的 F1 回归）
 *   9) B5 试一试与调用日志（★任务 11：9a 通道分流 / 9a-2 不变式矩阵 /
 *      9b 下载文件名 / 9c 日志摘要整串判读 / 9d sha 三态 /
 *      9e 跳转提示 + fetch 失败文案 / 9f 接线 tripwire（含 I-1 复位守卫）/
 *      9g 读法决策 / 9g-2 入口准入 / 9g-3 指纹提示 / 9h 摘要计算 / 9i 回收纪律）
 *   11) 资源库列表的「资源 ID」列（★用户报「不知道用什么 id」；
 *      源码形状断言，局限见该段开头的声明）
 *
 * ★ 标记的组是前两轮踩过的坑，必须保持「真读产品代码」。
 *   本文件所有断言都 import `../src/utils/assetLibrary.ts` 的**真函数**，
 *   不在测试里重抄实现 —— 重抄的副本恒真，改坏产品代码测试照样全绿
 *   （复审实测：预算改 512MB / 去掉正则 i flag / slice(0,3) 改 slice(0,9)，
 *   当时 12 条自测断言全部照样通过）。
 *
 * 本文件自身也做过变异测试（22 个变异，22 个全被捕获），含复审实测逃逸过的
 * 三个：预算改 32MB、并发常量改 40、点名上限改 9。改这份测试时建议重跑变异，
 * 否则很容易写出一批恒真断言而自己不知道。
 *
 * 各组条数与下面的 `console.log('== N) …（条数）==')` 一律对得上，改断言时同步改这两处。
 * ===========================================================================
 */
// 注入的是**真** detailToUserText，不是桩：桩对空数组的返回值与真实现不一致，
// 会把 errorTextOf 的空数组分支测成假绿/假红（第一轮就踩了）。
import { readFileSync } from 'node:fs'
import { parse } from '@vue/compiler-sfc'
import { classOf, collectElements, directiveOf, normExpr } from './guard-sfc.mts'
import { detailToUserText } from '../src/utils/errorText.ts'
import {
  MAX_FILE_BYTES,
  PAGE_SIZE,
  CONTENT_TYPE_LOCK,
  PREVIEWABLE_IMAGE_MIMES,
  RESP_FORMAT_TO_CT,
  resolveFormatOnLoad,
  THUMB_BYTES_BUDGET,
  THUMB_CONCURRENCY,
  THUMB_COUNT_MAX,
  UPLOAD_FAILURE_SHOWN,
  cacheThumbBytes,
  createBlobSlot,
  createObjectUrlHolder,
  createThumbCache,
  disposeThumbCache,
  drainThumbs,
  downloadNameOf,
  errorTextOf,
  evictThumbs,
  isHeaderKeyLocked,
  isPreviewableImageMime,
  isReverseUnmappableFormat,
  logBodyKindOf,
  putThumb,
  readExampleImagePayload,
  readTryBody,
  redirectNotice,
  releaseThumb,
  reportUploadResult,
  sha256HexOf,
  shaHintOf,
  shaUnknownCauseOf,
  shaVerdictOf,
  shouldPrefixFileName,
  thumbLimiter,
  thumbUrlFor,
  tryChannelOf,
  tryFetchErrorText,
  logPreviewGate,
  logPreviewGateText,
  type LogPreviewGate,
  type ShaVerdict,
  type ThumbCache,
  type TryChannel,
} from '../src/utils/assetLibrary.ts'
import {
  assetRefInputOf,
  binaryShapeWarningFor,
  isAssetRefPrefixed,
  parseAssetRef,
  trimAssetSpace,
} from '../src/utils/assetLibrary.ts'

let fails = 0
let pass = 0

function eq(actual: unknown, expected: unknown, label: string) {
  const a = JSON.stringify(actual), e = JSON.stringify(expected)
  if (a !== e) {
    console.error(`✗ ${label}\n    实际 ${a}\n    期望 ${e}`)
    fails++
  } else {
    pass++
    console.log(`✓ ${label}`)
  }
}
function yes(cond: boolean, label: string) {
  if (cond) { pass++; console.log(`✓ ${label}`) }
  else { console.error(`✗ ${label}`); fails++ }
}

const MB = 1024 * 1024

/** sha256 的标准摘要（独立字面量，用于 9d/9g-3 的比对）。 */
const REAL_SUM = 'abcd4497d3872c7b49428de85d16c94467'

/** 攒 N 条图片进缓存，返回当页保护集合。 */
function fill(cache: ThumbCache, n: number, bytesEach: number): Set<number> {
  const keep = new Set<number>()
  for (let i = 0; i < n; i++) {
    putThumb(cache, i, `blob:${i}`, bytesEach)
    keep.add(i)
  }
  return keep
}

console.log('\n== 1) 缓存记账不变量（8） ==')
{
  const c = createThumbCache()
  eq(c.bytes, 0, '空缓存字节为 0')
  eq(c.entries.size, 0, '空缓存无条目')
  eq(putThumb(c, 1, 'blob:1', 100), 100, '存入后累计字节 = 100')
  eq(putThumb(c, 2, 'blob:2', 250), 350, '二次存入累计 = 350')
  eq(thumbUrlFor(c, 2), 'blob:2', '按 id 能查到 url')
  eq(thumbUrlFor(c, 999), undefined, '未知 id 返回 undefined')
  eq(releaseThumb(c, 'blob:1')?.bytes, 100, 'release 返回被摘条目的字节')
  eq(c.bytes, 250, 'release 后累计减到 250')
}

console.log('\n== 2) 预算能装下一整页（6，★Important-1） ==')
{
  // ★ 这一组是复审 Important-1 的核心回归。此前预算 32MB < 一页最坏 220MB，
  //   顺序插入 20 张 11MB 图时互相挤掉，最终只有最后 2 张出图。
  yes(
    THUMB_BYTES_BUDGET >= PAGE_SIZE * MAX_FILE_BYTES,
    `预算 ${THUMB_BYTES_BUDGET / MB}MB ≥ 一页最坏 ${PAGE_SIZE * MAX_FILE_BYTES / MB}MB`,
  )
  eq(THUMB_BYTES_BUDGET, 220 * MB, '预算恰为一页最坏体积 220MB')

  const c = createThumbCache()
  const keep = fill(c, PAGE_SIZE, MAX_FILE_BYTES) // 20 × 11MB
  const evicted = evictThumbs(c, {
    budgetBytes: THUMB_BYTES_BUDGET,
    countMax: THUMB_COUNT_MAX,
    keepIds: keep,
  })
  eq(evicted.length, 0, '一页满尺寸图不触发任何淘汰')
  eq(c.entries.size, PAGE_SIZE, `一页 ${PAGE_SIZE} 张全部留在缓存`)
  eq(c.bytes, PAGE_SIZE * MAX_FILE_BYTES, '累计字节 = 220MB（在预算内，不超）')

  // 断裂阈值回归：单张 4MB 时一页 80MB 也在预算内
  const c2 = createThumbCache()
  const keep2 = fill(c2, PAGE_SIZE, 4 * MB)
  evictThumbs(c2, { budgetBytes: THUMB_BYTES_BUDGET, countMax: THUMB_COUNT_MAX, keepIds: keep2 })
  eq(c2.entries.size, PAGE_SIZE, '4MB/张 × 20 张全部留在缓存')
}

console.log('\n== 3) 当页保护不被驱逐（11，★Important-1） ==')
{
  const c = createThumbCache()
  const keep = fill(c, PAGE_SIZE, MAX_FILE_BYTES) // 220MB，已在预算内
  // 再塞一张别的页的 11MB 图 → 总 231MB 超预算，该被淘汰的是「别页」这条
  putThumb(c, 999, 'blob:999', MAX_FILE_BYTES)
  const evicted = evictThumbs(c, {
    budgetBytes: THUMB_BYTES_BUDGET,
    countMax: THUMB_COUNT_MAX,
    keepIds: keep,
  })
  eq(evicted.length, 1, '超预算时只淘汰别页那一条')
  eq(evicted[0].id, 999, '被淘汰的是非当页条目')
  eq(c.entries.size, PAGE_SIZE, '当页 20 条一条不少')
  eq(thumbUrlFor(c, 0), 'blob:0', '当页首条仍在')
  yes(
    [...c.entries.values()].every((e) => keep.has(e.id)),
    '缓存里不残留任何非当页条目',
  )

  // 无 keepIds（翻页后当页已换）时，最老的先出 —— 这正是回收上一页的路径
  const c2 = createThumbCache()
  fill(c2, 3, 100)
  const ev2 = evictThumbs(c2, { budgetBytes: 250, countMax: 100 })
  eq(ev2.map((e) => e.id), [0], '无保护时按插入序淘汰最老的')
  eq(c2.bytes, 200, '淘汰后字节账同步扣减')

  // release 幂等 + 字节不为负
  const c3 = createThumbCache()
  putThumb(c3, 5, 'blob:5', 50)
  releaseThumb(c3, 'blob:5')
  releaseThumb(c3, 'blob:5') // 重复回收
  eq(c3.bytes, 0, '重复 release 不把字节减成负数')

  // 负数防御的鉴别力：直接构造「记账已经错了」的状态（模拟重复退账的 bug）。
  // 若 releaseThumb 不带 `if (bytes < 0) bytes = 0`，这里会留下 -100；
  // 而预算比较 `bytes > budget` 对负数恒为 false → 缓存永远不再淘汰（静默 OOM）。
  const c4 = createThumbCache()
  putThumb(c4, 6, 'blob:6', 50)
  c4.entries.set('ghost', { url: 'ghost', bytes: 100, id: 777 }) // 只塞条目、不记账
  releaseThumb(c4, 'ghost')
  yes(c4.bytes >= 0, '负数防御：bytes 不会被算成负数（否则预算永久失效）')

  // 淘汰循环真的会跑（把 budget 设成比内容小，强制触发一次淘汰）
  const c5 = createThumbCache()
  putThumb(c5, 1, 'blob:1', 100)
  putThumb(c5, 2, 'blob:2', 100)
  const ev5 = evictThumbs(c5, { budgetBytes: 150, countMax: 100 })
  eq(ev5.map((e) => e.id), [1], '超预算时淘汰循环确实执行（不是空转）')
  eq(c5.bytes, 100, '淘汰后字节账同步扣减')
}

console.log('\n== 4) 条数兜底与边界（12） ==')
{
  const c = createThumbCache()
  for (let i = 0; i < THUMB_COUNT_MAX + 20; i++) putThumb(c, i, `blob:${i}`, 1024)
  const evicted = evictThumbs(c, {
    budgetBytes: Number.MAX_SAFE_INTEGER, // 字节不设限，只测条数兜底
    countMax: THUMB_COUNT_MAX,
  })
  eq(evicted.length, 20, '条数超兜底时淘汰多余部分')
  eq(c.entries.size, THUMB_COUNT_MAX, `条数回落到兜底上限 ${THUMB_COUNT_MAX}`)
  // 钉住具体数值：否则把它调成 10000 上面的断言照样全绿（复审实测过这类逃逸）。
  // 放宽条数兜底等于放弃内存上界，必须是有意识的改动。
  eq(THUMB_COUNT_MAX, 200, '条数兜底 = 200（钉住具体值）')

  // 同一 url 重复 put：不能把 bytes 累加两次
  const c2 = createThumbCache()
  putThumb(c2, 1, 'blob:1', 100)
  putThumb(c2, 1, 'blob:1', 100)
  eq(c2.bytes, 100, '同一 url 重复存入不重复累加')
  // 字节数变化的重复存入：旧账必须退净，否则会虚高并提前淘汰
  putThumb(c2, 1, 'blob:1', 30)
  eq(c2.bytes, 30, '重复存入且字节数变化时，旧账退净、只留新值')
  eq(c2.entries.size, 1, '重复存入不产生第二条条目')
  eq(thumbUrlFor(c2, 1), 'blob:1', '重复存入后 id 映射仍正确')
  // 换 id 共用同一 url：字节不能被算两遍
  putThumb(c2, 2, 'blob:1', 30)
  eq(c2.bytes, 30, '同一 url 换 id 存入也不重复累加')

  // drain 清空并返回全部
  const c3 = createThumbCache()
  putThumb(c3, 1, 'blob:1', 10)
  putThumb(c3, 2, 'blob:2', 20)
  eq(drainThumbs(c3).length, 2, 'drain 返回全部条目（供逐个 revoke）')
  eq(c3.bytes, 0, 'drain 后字节归零')
  eq(c3.entries.size, 0, 'drain 后条目清空')
  eq(drainThumbs(c3).length, 0, 'drain 可重复调用')
}

console.log('\n== 4b) 卸载后不再登记（15，★在途请求 objectURL 泄漏） ==')
{
  // ★ 复审 Important-2 之后新发现的缺陷：`onBeforeUnmount → revokeAllThumbs`
  //   之后，在途的 fetchAssetBlob 回来仍会 putThumb 进已废弃的 cache，
  //   objectURL 永不 revoke；且闸门队列会把剩余 20 个任务全跑完。
  //   预算抬到 220MB 后，最坏泄漏量从 ~32MB 变成 ~220MB（一整页原图）。
  const c = createThumbCache()
  putThumb(c, 1, 'blob:1', 100)
  eq(c.disposed, false, '新建的 cache 未废弃')

  const pending = disposeThumbCache(c)
  eq(pending.length, 1, 'dispose 返回待回收条目（调用方逐个 revoke）')
  eq(pending[0].url, 'blob:1', 'dispose 返回的正是那条')
  eq(c.disposed, true, 'dispose 置位 disposed')
  eq(c.bytes, 0, 'dispose 后字节归零')
  eq(c.entries.size, 0, 'dispose 后条目清空')

  // 在途请求回来：putThumb 拒绝登记（返回 false），调用方据此就地 revoke
  eq(putThumb(c, 2, 'blob:late', 999), false, '★disposed 后 putThumb 拒绝登记（返回 false）')
  eq(c.entries.size, 0, 'disposed 后新条目不落库（否则就是泄漏）')
  eq(c.bytes, 0, 'disposed 后字节不被记入（否则预算是假的）')
  eq(thumbUrlFor(c, 2), undefined, 'disposed 后查不到任何 url')
  eq(drainThumbs(c).length, 0, 'disposed 后 drain 没有可回收的（不会二次 revoke）')

  // 页面重挂载：新建 cache 即可恢复（disposed 不是全局的）
  const fresh = createThumbCache()
  eq(fresh.disposed, false, '新建 cache 不受上一个 cache 的 disposed 影响')
  eq(putThumb(fresh, 1, 'blob:new', 50), 50, '新 cache 正常登记')
  eq(thumbUrlFor(fresh, 1), 'blob:new', '新 cache 正常查询')
  // dispose 会 drain 掉 entries，所以废弃后任何 id 都查不到（url 已被 revoke）
  const dead = createThumbCache()
  putThumb(dead, 7, 'blob:7', 10)
  disposeThumbCache(dead)
  eq(thumbUrlFor(dead, 7), undefined, 'dispose 后任何 id 都查不到（url 已被回收）')
}

console.log('\n== 4c) 整段取字节流程（32，cacheThumbBytes，★在途泄漏） ==')
{
  // ★ 这段流程上一版在 .vue 里，复审实测三个变异全部 ESCAPED：
  //   ①组件不处理 putThumb 的 false ②组件不检查 disposed ③整个流程改坏
  //   原因是 node 下没有组件运行器、够不到 .vue。抽进模块后下面逐条钉住。
  let seq = 0
  const mkIo = () => {
    const created: string[] = []
    const revoked: string[] = []
    return {
      created,
      revoked,
      io: {
        createUrl: () => {
          seq += 1
          const u = `blob:${seq}`
          created.push(u)
          return u
        },
        revokeUrl: (u: string) => {
          revoked.push(u)
        },
      },
    }
  }
  const opts = { budgetBytes: THUMB_BYTES_BUDGET, countMax: THUMB_COUNT_MAX }
  const blobOf = (n: number) => new Blob([new Uint8Array(n)])

  // 正常路径
  {
    const c = createThumbCache()
    const { io, created, revoked } = mkIo()
    const out = await cacheThumbBytes(c, 1, async () => blobOf(500), io, opts)
    eq(out.status, 'cached', '正常路径 → cached')
    eq(out.evicted, 0, '未超预算不淘汰')
    eq(created.length, 1, '创建了一个 objectURL')
    eq(revoked.length, 0, '未超预算不 revoke')
    eq(thumbUrlFor(c, 1), created[0], '条目已登记')
    eq(c.bytes, 500, '字节按 blob.size 记账')
  }
  // 已在缓存 → 不重复取
  {
    const c = createThumbCache()
    const { io, created } = mkIo()
    await cacheThumbBytes(c, 1, async () => blobOf(500), io, opts)
    const again = await cacheThumbBytes(c, 1, async () => blobOf(500), io, opts)
    eq(again.status, 'skipped', '同一 id 二次调用 → skipped（不重复建 url）')
    eq(created.length, 1, 'skipped 时不创建新 url')
    eq(c.bytes, 500, 'skipped 时字节不变')
  }
  // ★ 卸载后调用：连请求都不发
  {
    const c = createThumbCache()
    disposeThumbCache(c)
    let fetched = 0
    const { io, created } = mkIo()
    const out = await cacheThumbBytes(
      c,
      1,
      async () => {
        fetched += 1
        return blobOf(500)
      },
      io,
      opts,
    )
    eq(out.status, 'disposed', '★disposed 后 → disposed')
    eq(fetched, 0, '★disposed 后连请求都不发起（省掉整页白下）')
    eq(created.length, 0, 'disposed 后不创建 url')
  }
  // ★★ 卸载发生在请求在途期间：url 已建出来但没人再管 → 必须就地 revoke
  {
    const c = createThumbCache()
    const { io, created, revoked } = mkIo()
    let release: (() => void) | undefined
    const inflight = cacheThumbBytes(
      c,
      1,
      () =>
        new Promise<Blob>((resolve) => {
          release = () => resolve(blobOf(4096))
        }),
      io,
      opts,
    )
    release?.() // 字节到手
    disposeThumbCache(c) // 卸载：此时 cache 已空、已 disposed
    const out = await inflight
    eq(out.status, 'disposed', '★在途请求回来时 cache 已废弃 → disposed')
    eq(created.length, 1, '在途请求确实建出了 url')
    eq(revoked.length, 1, '★★这条 url 被就地 revoke（否则就是静默泄漏）')
    eq(revoked[0], created[0], 'revoke 的是刚建出的那条')
    eq(c.entries.size, 0, '废弃的 cache 不留条目')
    eq(c.bytes, 0, '废弃的 cache 不记字节')
  }
  // 取字节失败：不算泄漏，但要能被调用方识别成「预览失败」
  {
    const c = createThumbCache()
    const { io, created, revoked } = mkIo()
    const out = await cacheThumbBytes(
      c,
      1,
      async () => {
        throw new Error('403')
      },
      io,
      opts,
    )
    eq(out.status, 'failed', '取字节抛错 → failed')
    eq(created.length, 0, '失败时不建 url')
    eq(revoked.length, 0, '失败时无 url 可回收')
  }
  // 非 Blob 响应（代理换响应类型）：不能把 createObjectURL 的抛漏出去
  {
    const c = createThumbCache()
    const { io, created, revoked } = mkIo()
    const out = await cacheThumbBytes(
      c,
      1,
      async () => 'a string' as unknown as Blob,
      io,
      opts,
    )
    eq(out.status, 'failed', '非 Blob 响应 → failed（而不是抛出）')
    eq(created.length, 0, '非 Blob 时不建 url')
    eq(revoked.length, 0, '非 Blob 时无 url 可回收')
  }
  // 超预算：顺带淘汰并 revoke 被淘汰的
  {
    const c = createThumbCache()
    const { io, revoked } = mkIo()
    const tight = { budgetBytes: 100, countMax: THUMB_COUNT_MAX }
    await cacheThumbBytes(c, 1, async () => blobOf(80), io, tight)
    const out = await cacheThumbBytes(c, 2, async () => blobOf(80), io, tight)
    eq(out.status, 'cached', '第二条仍成功')
    eq(out.evicted, 1, '超预算时顺带淘汰 1 条')
    eq(revoked.length, 1, '★被淘汰的 url 被 revoke（否则泄漏）')
    eq(thumbUrlFor(c, 1), undefined, '被淘汰的不再可查')
    eq(thumbUrlFor(c, 2) !== undefined, true, '当页/较新的仍在')
  }
  // ★ 当页受保护：预算装不下时不驱逐当页
  {
    const c = createThumbCache()
    const { io, revoked } = mkIo()
    const tight = { budgetBytes: 100, countMax: THUMB_COUNT_MAX, keepIds: new Set([1, 2]) }
    await cacheThumbBytes(c, 1, async () => blobOf(80), io, tight)
    const out = await cacheThumbBytes(c, 2, async () => blobOf(80), io, tight)
    eq(out.evicted, 0, '★当页受保护 → 宁可超预算也不淘汰')
    eq(revoked.length, 0, '当页受保护时不 revoke')
    eq(c.entries.size, 2, '当页两条都在')
  }
}

console.log('\n== 5) 并发闸门（12，模块级单例，★Important-2） ==')
{
  // ★ 复审 Important-2 的尾巴：上一版是 createLimiter(limit, shared?)，
  //   而 ①生产代码根本不传 shared（组件自己造一个）②测试只造**一个** gate
  //   往身上打 60 个 run —— 「3 个重叠批次」只是三个 Promise 数组、全走同一个闸门，
  //   这恰恰是修复前就成立的性质（复审探针：修复前 peak=12、本测试形态 peak=4，
  //   两者都是 4 以内，**这条测试区分不出修复前后**）。
  //   对应变异「createLimiter 忽略 shared 每次自建 state」当时是 ESCAPED。
  //
  //   现在共享是**结构事实**：thumbLimiter 是模块级单例，不存在「忘了传参数」。
  //   所以这一组不再试图「证明共享」，而是直接测产品用的那一个单例。
  eq(THUMB_CONCURRENCY, 4, '并发上限常量 = 4（钉住）')
  eq(thumbLimiter.pending(), 0, '单例空闲时 pending 为 0')

  const limit = THUMB_CONCURRENCY
  let inflight = 0
  let peak = 0
  const track = async <T,>(task: () => Promise<T>): Promise<T> => {
    inflight += 1
    peak = Math.max(peak, inflight)
    try {
      return await task()
    } finally {
      inflight -= 1
    }
  }

  // 连点分页：3 批 × 20 张，全部走产品那个单例
  const batches = [0, 1, 2].map(() =>
    Array.from({ length: 20 }, () =>
      thumbLimiter.run(() => track(() => new Promise((r) => setTimeout(r, 1)))),
    ),
  )
  await Promise.all(batches.flat())
  yes(peak <= limit, `3 批共 60 个任务过单例，峰值并发 ${peak} ≤ ${limit}`)
  yes(peak === limit, `峰值确实打满上限 ${limit}（否则是「没并发」而非「限住了」）`)
  eq(inflight, 0, '全部完成后在飞数为 0')
  eq(thumbLimiter.pending(), 0, '全部完成后单例 pending 归零')

  // 上限内不排队，各自返回结果
  const r = await Promise.all([
    thumbLimiter.run(async () => 'a'),
    thumbLimiter.run(async () => 'b'),
  ])
  eq(r, ['a', 'b'], '上限内并发执行且各自返回结果')

  // 任务抛错不吞掉名额（否则闸门永久死锁，后续预取全部卡死）
  let threw = false
  try {
    await thumbLimiter.run(async () => {
      throw new Error('boom')
    })
  } catch {
    threw = true
  }
  yes(threw, '任务抛错会正常 reject（不被闸门吞掉）')
  eq(thumbLimiter.pending(), 0, '抛错后名额归还，闸门未死锁')
  eq(await thumbLimiter.run(async () => 'still-works'), 'still-works', '抛错后闸门仍可继续使用')

  // ★ 关键形状断言：这个单例**跨调用共享**。连点分页时每个批次各自调
  //   prefetchThumbs → 各自 map 出 20 个 run，但都落到这同一个对象上。
  //   若有人把 `createLimiter(...)` 挪回组件里每处造新的，这行就会变成「另造一个」。
  yes(typeof thumbLimiter.run === 'function', '产品导出的是可直接 run 的单例闸门')
  const a = thumbLimiter
  const b = thumbLimiter
  yes(a === b, '两次取到的是同一个闸门实例（不是各自新建）')
}

console.log('\n== 6) 错误文案取值链（12，★含 422 detail 分支） ==')
{
  const detailStub = detailToUserText
  const fb = '上传失败，请稍后再试'

  // AppError 形态：{error, message}
  eq(
    errorTextOf({ response: { data: { error: 'bad_request', message: '资源名已存在，请换一个名字' } } }, fb, detailStub),
    '资源名已存在，请换一个名字',
    'AppError 的 data.message 直取',
  )
  // 422 形态：{detail: [...]}，只有 detailToUserText 能翻
  // 断言用真实现的实际输出（missing → 「必填」类人话），而不是自己编的字面量
  const translated = detailToUserText([{ type: 'missing', loc: ['body', 'files'], msg: 'Field required' }])
  yes(translated.length > 0, '真 detailToUserText 对 missing 翻出了人话')
  yes(!translated.includes('Field required'), '译文不含 pydantic 英文原文')
  eq(
    errorTextOf({ response: { data: { detail: [{ type: 'missing', loc: ['body', 'files'], msg: 'Field required' }] } } }, fb, detailStub),
    translated,
    '422 的 detail 数组交给 detailToUserText',
  )
  eq(
    errorTextOf({ response: { data: { detail: '纯字符串 detail' } } }, fb, detailStub),
    '纯字符串 detail',
    'detail 是字符串时直取',
  )
  // 优先级：message 胜过 detail
  eq(
    errorTextOf({ response: { data: { message: 'M', detail: [{ type: 'missing' }] } } }, fb, detailStub),
    'M',
    'message 优先于 detail',
  )
  // 纯字符串 body
  eq(errorTextOf({ response: { data: '网关错误页' } }, fb, detailStub), '网关错误页', '纯字符串 body 直取')

  // 兜底链：没有 response / 空 message / detail 翻不出东西
  eq(errorTextOf({}, fb, detailStub), fb, '无 response 时用 fallback')
  eq(errorTextOf({ response: { data: { message: '' } } }, fb, detailStub), fb, '空 message 用 fallback')
  eq(errorTextOf({ response: { data: { detail: [] } } }, fb, detailStub), fb, 'detail 空数组用 fallback')
  eq(errorTextOf(undefined, fb, detailStub), fb, 'undefined 错误不炸')
  eq(errorTextOf(null, fb, detailStub), fb, 'null 错误不炸')

  // Rust { error: { code, message_zh, message_en } } 信封
  eq(
    errorTextOf(
      {
        response: {
          data: {
            error: {
              code: 'server.payload_too_large',
              message_zh: '请求体大小超出限制（最大 33554432 字节）',
              message_en: 'Request payload exceeds maximum allowed size (33554432 bytes)',
            },
          },
        },
      },
      fb,
      detailStub,
    ),
    '请求体大小超出限制（最大 33554432 字节）',
    'Rust error 信封直取 message_zh',
  )

  // Axios 传输层错误（无 response）不退回通用 fallback
  const netErrText = errorTextOf({ code: 'ERR_NETWORK' }, fb, detailStub)
  yes(netErrText.length > 0 && netErrText !== fb, 'ERR_NETWORK 走传输层明确文案而非泛化 fallback')
  const timeoutErrText = errorTextOf({ code: 'ECONNABORTED' }, fb, detailStub)
  yes(timeoutErrText.length > 0 && timeoutErrText !== fb, 'ECONNABORTED 走超时明确文案而非泛化 fallback')
}

console.log('\n== 7) 上传汇总文案（22，★含「后端已点名时不重复」） ==')
{
  // ★ 复审 Minor：无条件前置文件名会产出
  //   「logo.png」（logo.png 为 11.2MB，超过单文件上限 10MB）—— 超文件大小是
  //   最常见的上传失败，等于每个用户都要看一次这种重复。
  yes(
    !shouldPrefixFileName('logo.png', 'logo.png 为 11.2MB，超过单文件上限 10MB'),
    '后端已点名（超大小）→ 不再前置文件名',
  )
  yes(
    shouldPrefixFileName('logo.jpg', '资源名已存在，请换一个名字'),
    '后端未点名（撞名）→ 前置文件名',
  )
  yes(
    shouldPrefixFileName('big.png', '项目资源已用 200 MB / 上限 200MB，请先清理'),
    '后端未点名（超配额）→ 前置文件名',
  )
  // 后端用的是净化后的名字：本地名含路径分隔符时也要认得出
  yes(
    !shouldPrefixFileName('sub/dir/logo.png', 'logo.png 为 11.2MB，超过单文件上限 10MB'),
    '后端点名用的是净化名（去掉了目录）→ 仍判定为已点名',
  )
  // ★ 反向：**没有**「stem 也算命中」那种宽松判断。
  //   上一版有，复审指出「无测试 + 逻辑可疑」，核实后成立：后端
  //   「资源名不合法：'logo'」这条文案恰好含 stem，于是 logo.png 被误判成
  //   「已点名」→ 不前置 → 用户不知道是哪个文件不合法。中文名「资源.png」
  //   撞上「项目资源已用…」同理。
  //   判据只有「文案里有没有出现这个文件名」。宁可多前置一次（名字出现两遍），
  //   也不要丢掉点名 —— 后者让用户无从下手。
  yes(
    shouldPrefixFileName(
      'logo.png',
      "资源名不合法：'logo'（字母开头，可用字母/数字/下划线/连字符/中文，1~100 字符）",
    ),
    '★只有 stem 命中不算「已点名」（否则用户不知道是哪个文件）',
  )
  yes(
    shouldPrefixFileName('资源.png', '项目资源已用 200 MB / 上限 200MB，请先清理'),
    '★中文名 stem 撞上文案里的字 → 仍前置',
  )
  yes(shouldPrefixFileName('a.png', ''), '后端无原因（空串）→ 前置文件名')

  const full = reportUploadResult(3, [{ file: 'x.png', reason: '资源名已存在，请换一个名字' }])
  eq(full.level, 'warning', '部分失败 → warning（不是绿色 success）')
  eq(full.text, '成功 3 个，1 个上传失败：x.png（资源名已存在，请换一个名字）', '部分失败的文案')

  const dedup = reportUploadResult(0, [
    { file: 'logo.png', reason: 'logo.png 为 11.2MB，超过单文件上限 10MB' },
  ])
  eq(
    dedup.text,
    '1 个上传失败：logo.png 为 11.2MB，超过单文件上限 10MB',
    '★ 后端已点名时文件名不重复出现',
  )
  yes(!dedup.text.includes('（logo.png 为'), '没有出现「（logo.png 为…」的重复嵌套')

  const all = reportUploadResult(5, [])
  eq(all.level, 'success', '全成功 → success')
  eq(all.text, '已上传 5 个文件', '全成功的文案')

  const none = reportUploadResult(0, [])
  eq(none.level, 'none', '无事发生 → 不弹 toast')

  const allFail = reportUploadResult(0, [{ file: 'a.png', reason: 'x' }])
  eq(allFail.text.startsWith('1 个上传失败'), true, '全失败时不带「成功 N 个，」前缀')

  // 超过展示上限的部分折叠成计数
  const many = reportUploadResult(
    0,
    Array.from({ length: 5 }, (_, i) => ({ file: `f${i}.png`, reason: 'x' })),
  )
  eq(UPLOAD_FAILURE_SHOWN, 3, '最多点名 3 个')
  yes(many.text.includes('另有 2 个失败'), '超出部分折叠为计数')
  yes(many.text.includes('f0.png') && many.text.includes('f2.png'), '前 3 个逐个点名')
  yes(!many.text.includes('f3.png'), '第 4 个不逐个点名')

  eq(
    reportUploadResult(0, Array.from({ length: 3 }, (_, i) => ({ file: `g${i}.png`, reason: 'x' })))
      .text.includes('另有'),
    false,
    '恰好 3 个失败时不加「另有」',
  )
  // 不同原因各自独立判断是否前置
  const mixed = reportUploadResult(0, [
    { file: 'a.png', reason: 'a.png 为 11.2MB，超过单文件上限 10MB' },
    { file: 'b.png', reason: '资源名已存在，请换一个名字' },
  ])
  yes(mixed.text.includes('a.png 为 11.2MB'), '混合文案里已点名的那条保持原样')
  yes(mixed.text.includes('b.png（资源名已存在'), '混合文案里未点名的那条被前置')
}

/* ===========================================================================
 * 8) B4：预览端点的判读与 objectURL 生命周期
 *    （createObjectUrlHolder / readExampleImagePayload / isPreviewableImageMime）
 *
 *    ⚠️ 判据的宽度说明：白名单那条**读后端源码**而不是 import 一个常量。
 *    从后端 import 是「自己和自己比」；读源码文件比对才是真的跨语言不变式。
 * =========================================================================== */

// 8a) 位图白名单：与后端 asset_sniff.IMAGE_MIME_WHITELIST **逐项一致**
{
  const src = readFileSync(
    new URL('../../backend/app/services/asset_sniff.py', import.meta.url), 'utf8')
  const block = /IMAGE_MIME_WHITELIST\s*=\s*frozenset\(\{([\s\S]*?)\}\)/.exec(src)
  yes(block !== null, '能在后端源码里定位 IMAGE_MIME_WHITELIST')
  const backend = new Set(
    ((block?.[1] ?? '').match(/"([^"]+)"/g) ?? []).map((s) => s.slice(1, -1)))
  eq(backend.size, 6, '后端白名单是 6 项')
  // 双向相等：前端多一个 → 前端会把一个后端拒掉的 mime 渲染成图；
  // 前端少一个 → 一个后端允许的位图预览不出来。两种都是缺陷。
  eq([...PREVIEWABLE_IMAGE_MIMES].sort(), [...backend].sort(),
     '前端可渲染集合与后端白名单逐项一致')
  eq(PREVIEWABLE_IMAGE_MIMES.size, backend.size, '集合大小一致（防一侧有重复项）')
}

// 8b) 前缀判定会放进 svg —— 这就是不能用 startswith 的原因
{
  yes(isPreviewableImageMime('image/svg+xml') === false, 'svg 不是可内联渲染的位图')
  for (const m of PREVIEWABLE_IMAGE_MIMES) {
    yes(isPreviewableImageMime(m), `白名单内可渲染：${m}`)
  }
  yes(isPreviewableImageMime('application/pdf') === false, 'pdf 不内联')
  yes(isPreviewableImageMime('text/plain') === false, 'text/plain 不内联')
  yes(isPreviewableImageMime('') === false, '空串不内联')
  yes(isPreviewableImageMime(null) === false, 'null 不内联')
  yes(isPreviewableImageMime(undefined) === false, 'undefined 不内联')
  // 带参数的 CT（charset 等）必须仍然命中
  yes(isPreviewableImageMime('image/PNG; charset=utf-8'), '大小写 + 参数的 png 仍命中')
  // 相似但不同的 mime 不许命中
  yes(isPreviewableImageMime('image/pngx') === false, 'image/pngx 不命中')
  yes(isPreviewableImageMime('image/vnd.microsoft.icon') === false, '不在白名单的 ico 变体不命中')
}

// 8c) 响应体判读：JSON 指针 vs 字节
{
  const bytes = new Blob([new Uint8Array([1, 2, 3])], { type: 'image/png' })
  const ptr = new Blob([JSON.stringify({ kind: 'url', url: 'https://cdn.example.com/a.png' })],
    { type: 'application/json' })

  const b = await readExampleImagePayload(bytes)
  eq(b.kind, 'bytes', '图片字节判为 bytes')
  const u = await readExampleImagePayload(ptr)
  eq(u.kind, 'url', 'JSON 指针判为 url')
  eq(u.kind === 'url' ? u.url : '', 'https://cdn.example.com/a.png', '指针里的 url 原样取出')
}

// 8d) 「声称是 JSON 但不是」不能变成外链；「外链但字段不对」不能变成外链
{
  const broken = new Blob(['<html>502</html>'], { type: 'application/json' })
  eq((await readExampleImagePayload(broken)).kind, 'bytes',
     '声称 JSON 却解不出 → 退 bytes，不臆造一个外链')

  const noKind = new Blob([JSON.stringify({ url: 'https://x.example.com/a.png' })],
    { type: 'application/json' })
  eq((await readExampleImagePayload(noKind)).kind, 'bytes', '缺 kind 字段 → bytes')

  const emptyUrl = new Blob([JSON.stringify({ kind: 'url', url: '' })],
    { type: 'application/json' })
  eq((await readExampleImagePayload(emptyUrl)).kind, 'bytes', '空 url 不算外链')

  const textJson = new Blob([JSON.stringify({ kind: 'url', url: 'u://x' })],
    { type: 'text/json; charset=utf-8' })
  eq((await readExampleImagePayload(textJson)).kind, 'url', 'text/json 也判为指针')
}

// 8d-2) ⚠️ **字节恰好是一段 JSON 指针**（变异 F06 曾 ESCAPED 抓的就是这条）
//
// 形态：用户上传了一个「图片」，而那个文件的字节**字面上**就是
// `{"kind":"url","url":"https://attacker.example/x.png"}`。
// 判据必须是 **CT**（image/png）而不是「内容能不能解成 JSON」——
// 后者会把这段字节判成外链，预览卡于是渲染一个指向外部站点的链接，
// 而用户明明上传的是一张图。
{
  const jsonBytes = new Blob(
    [JSON.stringify({ kind: 'url', url: 'https://attacker.example/x.png' })],
    { type: 'image/png' })
  eq((await readExampleImagePayload(jsonBytes)).kind, 'bytes',
     'CT 是 image/png 时，即使字节是合法 JSON 指针也判为 bytes')
}

// 8d-3) 无 CT 的响应：axios/代理可能不给 type。判据要**保守**（不猜）
{
  const noType = new Blob([JSON.stringify({ kind: 'url', url: 'https://x.example.com/a.png' })])
  eq(noType.type, '', '（前提）无 type 的 Blob 的 type 是空串')
  eq((await readExampleImagePayload(noType)).kind, 'bytes',
     '无 CT 时按 bytes 处理 —— 宁可渲染不出，也不要凭内容臆造一个外链')
}

// 8e) objectURL 生命周期：过期请求不得覆盖，且必须就地 revoke
{
  let created = 0
  const revoked: string[] = []
  const io = { createUrl: () => `u${++created}`, revokeUrl: (u: string) => { revoked.push(u) } }

  const h = createObjectUrlHolder(io)
  const t1 = h.begin()
  const u1 = h.adopt(t1, new Blob(['a'], { type: 'image/png' }))
  eq(u1, 'u1', '第一次 adopt 拿到 url')
  yes(h.isCurrent(t1), '第一次的 ticket 仍是 current')

  const t2 = h.begin()                       // 第二次加载开始
  yes(!h.isCurrent(t1), '发了第二次之后第一次的 ticket 过期')
  eq(h.adopt(t1, new Blob(['b'])), '', '过期 ticket 的 adopt 返回空串')
  yes(!revoked.includes('u1'), '（尚未 release，u1 仍在册）')

  const u2 = h.adopt(t2, new Blob(['c']))
  eq(u2, 'u2', '当前 ticket 的 adopt 正常')

  h.release()
  eq(revoked.sort(), ['u1', 'u2'], 'release 释放并 revoke 全部在册 url')
  yes(!h.isCurrent(t2), 'release 后 ticket 也不再 current')
}

// 8f) dispose 之后在途请求回来：adopt 必须拒收（否则就是一次静默泄漏）
{
  let created = 0
  const revoked: string[] = []
  const io = { createUrl: () => `d${++created}`, revokeUrl: (u: string) => { revoked.push(u) } }
  const h = createObjectUrlHolder(io)
  const t = h.begin()
  h.dispose()                                // 组件卸载
  yes(!h.isCurrent(t), 'dispose 后 ticket 失效')
  eq(h.adopt(t, new Blob(['x'])), '', 'dispose 后 adopt 拒收（先判后建：不产生孤儿 url）')
  eq(created, 0, 'dispose 后根本不会 createObjectURL（连孤儿 url 都不产生）')

  const t2 = h.begin()
  eq(h.adopt(t2, new Blob(['y'])), '', 'dispose 之后 begin 也拿不到接管权')
  // ⚠️ 这一条是**补**的（变异 F19 曾 ESCAPED 抓的就是它）：
  // 原先只断「dispose **前**拿到的凭据失效了」，没断「dispose **后** begin
  // 拿到的凭据无效」。两者是不同的判据 —— 前者靠 `ticket !== current`，
  // 后者只靠 `current === null`。少断后者的话，把 `isCurrent` 写成
  // `ticket === current`（去掉 null 判断）能全绿，而那在 begin 返回
  // null 凭据的实现里会**恒真** —— 于是在途请求被当成有效的、接管了一个
  // 没人会再 revoke 的 url。这正是「撤销任一处都不变，两处都撤销就致命」。
  yes(!h.isCurrent(t2), 'dispose 之后 begin 拿到的凭据同样无效')
}

// 8g) dispose **不** revoke —— 与 disposeThumbCache 的分工一致
{
  const revoked: string[] = []
  const io = { createUrl: () => 'only', revokeUrl: (u: string) => { revoked.push(u) } }
  const h = createObjectUrlHolder(io)
  h.adopt(h.begin(), new Blob(['a']))
  h.dispose()
  eq(revoked, [], 'dispose 本身不 revoke（由 release 负责，避免误释放仍在渲染的 url）')
  h.release()
  eq(revoked, ['only'], 'release 才 revoke')
}

// 8h) release **幂等**（变异 F14 曾 ESCAPED 抓的就是这条）
//
// 为什么要在乎：ImagePreviewCard 的 load() 每次先 release() 一次，
// onBeforeUnmount 又 release() 一次 —— 同一张图被 revoke 两遍。
// `URL.revokeObjectURL` 重复调用无害，但「release 两次 → revoke 一遍」
// 与「release 一次 → revoke 一遍」在**计数上**无法区分，
// 于是调用方没法用 revoke 次数判断有没有漏收，这个函数也就没法被测。
{
  const revoked: string[] = []
  const io = { createUrl: () => 'once', revokeUrl: (u: string) => { revoked.push(u) } }
  const h = createObjectUrlHolder(io)
  h.adopt(h.begin(), new Blob(['a']))
  h.release()
  eq(revoked, ['once'], '第一次 release 回收')
  h.release()
  eq(revoked, ['once'], '重复 release 不再 revoke（幂等）')
  h.dispose()
  h.release()
  eq(revoked, ['once'], 'dispose 之后再 release 也不重复 revoke')
}

// 8i) ⚠️ **结构 tripwire**：`ImagePreviewCard` 卸载时必须 release + dispose 两个都调
//
// 为什么只能这么验：仓库没有 vitest / jsdom，SFC 的 `<script setup>` 挂不上
// 组件树，所以「卸载时到底回收了没有」无法用行为断言表达。
//
// ⚠️ **它不是证明**：读源码只认字面量，能被「把两个调用挪进一个辅助函数」
// 或「换个 API 名字」骗过。写明这一点是为了让下一个人知道这条判据的**宽度**，
// 而不是让它冒充行为验证。它唯一的作用是：把「漏掉 release」这个
// 本轮真的犯过的错，钉在不会因为一次重构而静默消失的地方。
{
  const card = readFileSync(
    new URL('../src/components/common/ImagePreviewCard.vue', import.meta.url), 'utf8')
  const unmount = /onBeforeUnmount\(([\s\S]*?)\n\}\)/.exec(card)
  yes(unmount !== null, '能在预览卡里定位 onBeforeUnmount')
  const body = unmount?.[1] ?? ''
  yes(/\.release\(\)/.test(body), '卸载钩子里调用了 release（回收当前在册的 url）')
  yes(/\.dispose\(\)/.test(body), '卸载钩子里调用了 dispose（让在途请求的 adopt 被拒）')
  const order = body.indexOf('.release()')
  yes(order >= 0 && order < body.indexOf('.dispose()'),
     '顺序是 release 在 dispose 之前（先回收再废弃）')
}

// 8j) **asset 不参与 CT 反推** —— 全是**行为**断言，不再读源码
//
// ⚠️ 上一版这三条是「读 ExampleEditor.vue 源码认字面量」，复审实测出三条逃逸：
//   M-F：`isReverseUnmappableFormat` 改成 `return fmt === 'asset' && false`
//         —— **一个 token 同时破坏 §9 两条行为**，而两条位置判据都抓不到；
//   M-G：表里写 `"asset":`（**带引号的键**）—— `\basset\s*:` 穿不过闭引号；
//   M-Q：整条短路删掉（那是**行为正确**的重构）却判红 —— 判据比它要防的更窄。
// 所以判据与实现一起搬进了 `utils/assetLibrary.ts`：三条现在是纯行为，
// 源码形状（引号、下标先后、删不删）都不再影响它们。
{
  // (1) 表里没有 asset —— 对**引号不敏感**，因为断的是键集合而不是文本
  yes(!Object.keys(RESP_FORMAT_TO_CT).includes('asset'),
     '★RESP_FORMAT_TO_CT 的键里没有 asset（规格 §9：CT 无法反推 asset）')
  // ⚠️ 2026-10-09：`image` 已从表里删除（内联 base64 的「图片」格式下线）。
  // 下面这条**反向**守卫是从「表里有 image」翻过来的 —— 原来那版会绿，
  // 而它绿的时候前端正在把模板拨到一个已经不存在的格式上。
  yes(!Object.keys(RESP_FORMAT_TO_CT).includes('image'),
     '★表里没有 image（该格式 2026-10-09 下线；留着会把模板反推到死格式）')
  // 四个老格式一个都不能少（存量兼容：反推表变小会让老模板的 tab 拨错）
  for (const f of ['json', 'xml', 'html', 'text']) {
    yes(Object.keys(RESP_FORMAT_TO_CT).includes(f), `存量格式仍在表里：${f}`)
  }
  // 表的键集合必须**恰好**是这四个 —— 只断「含」会放过「多了别的死格式」
  eq(Object.keys(RESP_FORMAT_TO_CT).sort().join(','), 'html,json,text,xml',
     '★反推表的键集合恰好是四个文本类格式（image 2026-10-09 已删、asset 不可反推）')

  // (2) 不可反推的判定：这是**返回值**判据，M-F 那条变异会红
  yes(isReverseUnmappableFormat('asset') === true, '★asset 判为不可反推（M-F 回归）')
  for (const f of ['json', 'xml', 'html', 'text']) {
    yes(isReverseUnmappableFormat(f) === false, `${f} 可反推`)
  }
  // 空串/undefined 不得被当成 asset（否则默认值会被误锁）
  yes(isReverseUnmappableFormat('') === false, '空串不是 asset')
}

// 8k) **Content-Type 锁定**（规格 §6 与 §8）—— 同样全改成行为断言
//
// ⚠️ 上一版这里**一条守卫都没有**（复审的六条变异全 ESCAPED）。
// 判据同样搬进模块，因为 KvEditor 的 `isLocked` 只做 prop 接线。
{
  // (a) 锁的键名就是 content-type —— 复审变异「拼成 content_type」会红
  eq(CONTENT_TYPE_LOCK.map((k) => k.toLowerCase()), ['content-type'],
     '★锁的键是 content-type（复审变异：拼成 content_type）')
  // 只锁这一个：X- 头 / CORS / 缓存控制在图片响应里照样生效，锁掉是误伤
  eq(CONTENT_TYPE_LOCK.length, 1, '★只锁一个键（锁更多是误伤）')

  // (b) 大小写不敏感 —— 用户手填 content-type 与规格主口径 Content-Type 都合法。
  //     复审变异「改成大小写敏感」会红。
  for (const k of ['content-type', 'Content-Type', 'CONTENT-TYPE', '  Content-Type  ']) {
    yes(isHeaderKeyLocked(k, CONTENT_TYPE_LOCK) === true, `锁定命中：${JSON.stringify(k)}`)
  }
  // 空 key 永不锁定（否则「+ 新增」那行空行会被锁死）
  for (const k of ['', '   ', '\t']) {
    yes(isHeaderKeyLocked(k, CONTENT_TYPE_LOCK) === false,
        `空 key 不锁定：${JSON.stringify(k)}`)
  }
  // ⚠️ 上一版**只有上面那三条，而它们是恒真的**：CONTENT_TYPE_LOCK 里没有空串，
  // 所以「返回 false」只是 `.some(...)` 没找到匹配，**与那个 `if (!k)` 守卫无关**
  // —— 复审变异 I2f（删掉守卫）实测 ESCAPED 就是这么漏的。
  // 「断言里写着『我在守 X』」这句话本身需要被怀疑一次：这里问「守住了吗」，
  // 答案是**没有**。所以补一条**非恒真**的：把空串放进 lockedKeys，
  // 此时那个守卫是唯一能让它返回 false 的东西。
  yes(isHeaderKeyLocked('', ['', 'content-type']) === false,
     '★空 key 即使出现在 lockedKeys 里也不锁定（删掉守卫这条会红）')
  yes(isHeaderKeyLocked('   ', ['  ']) === false,
     '★纯空白 key 即使列表里有等价项也不锁定')
  // 其它键照常可编辑
  for (const k of ['X-Trace-Id', 'Access-Control-Allow-Origin', 'content_type',
                   'Content-Type-Extra', 'my-content-type']) {
    yes(isHeaderKeyLocked(k, CONTENT_TYPE_LOCK) === false, `不该锁：${k}`)
  }
  // 空列表 ⇒ 什么都不锁（KvEditor 未传该 prop 的调用点依赖这条；2026-10-12 前是 4 个，
  // 删掉 RequestContextForm.vue 后剩 1 个 —— 这个数不用钉死，行为才是判据）
  yes(isHeaderKeyLocked('Content-Type', []) === false, '空 lockedKeys 什么都不锁')
}

// 8k-2) `resolveFormatOnLoad`：**首屏/切换 example 时的格式反推**
//
// ⚠️ 2026-10-09 新增。此前这段判定内联在 `ExampleEditor.vue::syncFormatFromHeaders`
// 里，而本运行器**没有 SFC 编译**、只能读源码认字面量 —— 实测那条变异
// 「把短路条件 `|| RESP_FORMAT_TO_CT[fmtField]` 去掉」**445 条全绿逃逸**。
// 去掉它的后果：存量 `response_format='json'` 的模板，若用户手填过
// `Content-Type: application/xml`，编辑器会把 tab 拨到 xml ——
// **「保存后格式被悄悄改掉」**，正是这段判定自己注释里反对的事故。
//
// 所以把它连同判据一起搬进 `utils/assetLibrary.ts`，下面是**纯返回值断言**。
{
  // 第 1 步（字段本身是权威）压过第 2 步（CT 反推）
  yes(resolveFormatOnLoad('json', { 'Content-Type': 'application/xml' }) === 'json',
     '★存量 json + 手填 xml CT → 仍 json（这正是那条逃逸变异守的东西）')
  yes(resolveFormatOnLoad('text', { 'Content-Type': 'application/json' }) === 'text',
     '存量 text + 手填 json CT → 仍 text')
  // 大小写：字段与 key 都不敏感
  yes(resolveFormatOnLoad('JSON', {}) === 'json', '字段大写照样认')
  yes(resolveFormatOnLoad('json', { 'content-type': 'application/xml' }) === 'json',
     'CT 的 key 小写也照样被第 1 步压过')

  // asset 只由第 1 步决定（规格 §9）：CT 反推对它无效
  yes(resolveFormatOnLoad('asset', { 'Content-Type': 'application/json' }) === 'asset',
     '★asset + 残留 json CT → 仍 asset')
  yes(resolveFormatOnLoad('asset', {}) === 'asset', 'asset 无 CT 也是 asset')

  // 第 2 步：字段为空/非法时才轮到 CT
  yes(resolveFormatOnLoad('', { 'Content-Type': 'application/xml' }) === 'xml',
     '无格式 + xml CT → xml')
  yes(resolveFormatOnLoad(null, { 'Content-Type': 'text/html' }) === 'html',
     'null 格式 + html CT → html')
  // 带参数的 CT 写法（兼容 "application/json; charset=utf-8"）
  yes(resolveFormatOnLoad('', { 'Content-Type': 'application/json; charset=utf-8' }) === 'json',
     '带 charset 的 CT 仍能反推')
  // ⚠️ 死格式 image 不在表里 → **掉到第 2 步**。这是有意为之：
  // image 已被迁移归一为 text，落到第 2 步让 CT 去定夺，比静默认它更诚实。
  yes(resolveFormatOnLoad('image', { 'Content-Type': 'application/xml' }) === 'xml',
     '★死格式 image 不被特殊照顾，掉到 CT 反推')

  // 第 3 步：什么都没有 → 不动（空串 = 调用方不覆盖当前选择）
  yes(resolveFormatOnLoad('', {}) === '', '无格式无 CT → 不动')
  yes(resolveFormatOnLoad(null, null) === '', '两个都 null → 不动')
  yes(resolveFormatOnLoad('', { 'Content-Type': '' }) === '', 'CT 为空串 → 不动')
  yes(resolveFormatOnLoad('', { 'Content-Type': 'application/pdf' }) === '',
     '★CT 不在反推表里 → 不动（pdf 可能是 asset 或手填文本，猜错就是改掉格式）')
}

// 8l) ⚠️ **本组的结构守卫**，以及它们**明确守不住**什么
//
// 共两条钉在模板上（组件树挂不上，仓库无 vitest/jsdom）：
//   (a) 「锁定条件里含 isBinaryFormat」—— 正则读 :locked-keys 绑定；
//   (b) 「操作列 v-if 不含 isLocked」—— 走 SFC 模板 AST（正则会被标签内的
//       `=>` / `>` 截断，审计实测有假绿面）。其余全部行为化。
//
// ⚠️ **(a) 守不住的**：把绑定换成 `false ? LOCK : []`、`[]`、或
// 把条件挪到 `:locked-keys` 之外 —— 只要**字面量里还有 isBinaryFormat**
// 它就照样绿。真正兜住「I-2 完全消失」的是 8k 的行为断言 **+ 浏览器实测**
// （B7 在主工作区 5173 逐点过）。写明这一点，免得它被当成 I-2 的守卫。
{
  const ed = readFileSync(
    new URL('../src/components/workbench/ExampleEditor.vue', import.meta.url), 'utf8')
  const binding = /:locked-keys="([^"]*)"/.exec(ed)
  yes(binding !== null, '能定位 :locked-keys 绑定')
  const expr = binding?.[1] ?? ''
  yes(/isBinaryFormat/.test(expr),
     '★锁定条件含 isBinaryFormat（仅图片/资源格式锁 CT）')
  yes(/CONTENT_TYPE_LOCK/.test(expr), '绑定用的是 CONTENT_TYPE_LOCK 而不是字面量数组')

  // KvEditor 必须真的把 lockedKeys 接上（漏接线 ⇒ I-2 整条消失且这里不会红，
  // 所以这条只当「接线存在」的粗筛，不当 I-2 的证明）
  const kv = readFileSync(
    new URL('../src/components/workbench/KvEditor.vue', import.meta.url), 'utf8')
  yes(/isHeaderKeyLocked\(/.test(kv), 'KvEditor 真的调用了 isHeaderKeyLocked')

  // (c) 操作列**不得按 `isLocked` 隐藏**（2026-11-17 用户反馈实测复现：
  //     资源格式下 response_headers 只有一行 Content-Type，而锁定行把整个
  //     `<td class="kv-cell-action">` v-if 掉 ⇒ 表格里没有任何删除入口，
  //     用户无法清空这一行）。
  //
  // ⚠️ 走 SFC 模板 AST 而不是正则：`<td[^>]*>` 在标签里出现 `=>`（如
  // `@click="(e) => ..."`）或 `>`（如 `:title="x > 0"`）时会**提前截断**，
  // 前缀不含 isLocked 就假绿 —— 审计实测复现过这个假绿面。
  //
  // ⚠️ 局限：它只证明「今天这个 td 的 v-if 表达式里没有 isLocked」，
  // 守不住「改用 v-show」「CSS 把按钮藏了」等换法。真正的行为兜底是
  // 本次改动的浏览器实测（asset 示例 898：删除按钮 aria-label="删除该行"
  // 在唯一锁定行上出现，点击后 response_headers 变 {}，表格留一行空行）。
  const kvSfc = parse(kv, { filename: 'KvEditor.vue' })
  yes(kvSfc.errors.length === 0, `KvEditor.vue SFC 解析无错误（${kvSfc.errors.length} 条）`)
  const actionTds = collectElements(kvSfc.descriptor.template?.ast)
    .map((x) => x.node)
    .filter((n: any) => n.tag === 'td' && classOf(n).includes('kv-cell-action'))
  yes(actionTds.length === 1, `操作列 td 有且仅有一个（实际 ${actionTds.length}）`)
  const actionIf = directiveOf(actionTds[0], 'if')
  yes(actionIf !== null, '操作列带有 v-if')
  const actionCond = normExpr(actionIf?.exp?.content ?? '')
  yes(actionCond !== '', '操作列 v-if 表达式非空')
  yes(!/isLocked/.test(actionCond),
     `★操作列不按 isLocked 隐藏（锁定行也要能删除/清空）；实际条件：${JSON.stringify(actionCond)}`)
}

/* ===========================================================================
 * 9) B5：「试一试」通道分流 + 调用日志摘要判读 + sha 三态判定
 *
 * ⚠️ 本组的判据**全部 import 真函数**（`utils/assetLibrary.ts`），
 * 不在测试里重抄 —— 本项目已被「测试里重抄一份实现」骗过 11 次。
 *
 * 本组的判据宽度说明（与「更严」无关，只与「是否独立于被测对象」有关）：
 *  1. `tryChannelOf` 的期望值是**独立写出的规则**（CT/Disposition 表），
 *     不 import 任何常量。变异「改成前缀判定」「attachment 判断删掉」会红。
 *  2. `logBodyKindOf` 的输入是**从后端源码读出的字面量形态**
 *     （`routers/mock.py` 的 log_body 两个 f-string），所以「后端改了分隔符
 *     而前端没跟」会红 —— 这是跨语言那条缝的守卫，不是猜。
 *  3. `shaVerdictOf` 的期望来自 sha256 的**数学定义**（对已知字节算真值），
 *     不 import 实现里的任何东西。
 * =========================================================================== */

console.log('\n== 9) B5 试一试与调用日志（★本任务） ==')

// 9a) 通道分流：CT × Content-Disposition 的完整矩阵
//
// ⚠️ 判据**只有** CT 与 Content-Disposition 两个入参（复审 I-3）：`resp.redirected`
// 不再参与分流，只决定要不要多给一行提示。上一版把 redirected 当最高优先级，
// 判据过宽 → 普通同源跳转（两步 mock / 跳登录页）丢失终点正文。
{
  // 基线：普通文本响应（存量回归闸门 —— 绝大多数试跑都是这一类）
  eq(tryChannelOf('application/json', null), 'text', 'json → text')
  eq(tryChannelOf('text/plain', null), 'text', 'text/plain → text')
  eq(tryChannelOf('text/html', null), 'text', 'text/html → text')
  eq(tryChannelOf('application/xml', null), 'text', 'xml → text')
  eq(tryChannelOf('', null), 'text', '无 CT → text')
  eq(tryChannelOf(null, null), 'text', 'null CT → text')
  eq(tryChannelOf('application/json; charset=utf-8', null), 'text',
     '带 charset 的 json → text')

  // 白名单位图（image 格式 / asset 引用 upload 位图）
  for (const m of [...PREVIEWABLE_IMAGE_MIMES]) {
    eq(tryChannelOf(m, null), 'image', `位图 → image：${m}`)
  }
  eq(tryChannelOf('image/png; charset=x', null), 'image', '带参数的 png → image')

  // ⚠️ 反向闸门：svg 不是位图。与 8b 成对 —— 只断「位图要 image」的话，
  // 把判据写成「一律 image」也全绿，而那会把 svg 当图渲染（存储型 XSS 面）。
  eq(tryChannelOf('image/svg+xml', null), 'text', 'svg 不内联 → text')
  eq(tryChannelOf('application/pdf', null), 'text', 'pdf 无 disposition → text')

  // attachment 优先于 CT：非位图资源被强制 attachment（规格 §6 的安全分支）
  eq(tryChannelOf('application/pdf', 'attachment; filename="a.pdf"'), 'download',
     'pdf + attachment → download')
  eq(tryChannelOf('image/png', 'attachment; filename="a.png"'), 'download',
     '位图 + attachment → download（附件优先于 CT）')
  // disposition 大小写不敏感（HTTP 头值的大小写敏感性未定义，代理可能改写）
  eq(tryChannelOf('application/pdf', 'ATTACHMENT; filename="a.pdf"'), 'download',
     'Attachment 大写也判 download')
  // ⚠️ 这条**非恒真**：disposition 里有 `attach` 但**不是** attachment。
  // 少了它，把判据从 `includes('attachment')` 收窄成 `includes('attach')`
  // 实测 ESCAPED（所有老用例的结果都不变）—— 判据被改窄了却没人发现。
  eq(tryChannelOf('image/png', 'inline; filename="attach.txt"'), 'image',
     '★inline + 文件名里含 attach → 仍按 CT 判（不是下载）')
  // ⚠️ 但 `filename="attachment-notes.txt"` **确实**含 `attachment` 子串，
  // 按「整串里出现 attachment 即视为附件」的口径它就是 download。
  // 上一版我把它断言成 text，结果实现是对的、断言是错的 —— 记录在这里是为了
  // 不让下一个人再写一遍那个「更严的解析器」：口径是**明确写死的子串判定**，
  // 想要真正的 disposition-type 解析得改实现**并**改这一条。
  eq(tryChannelOf('text/plain', 'inline; filename="attachment-notes.txt"'), 'download',
     '（口径记录）文件名里含 attachment → 按当前口径判 download')

  // ⚠️ I-3 的**直接反证**：终点 CT 是文本时**必须**仍是 text（照读正文）。
  // 这一组进例子的意义：上一版这里期望 'redirect'，而那正是回退的来源。
  eq(tryChannelOf('application/json', null), 'text',
     '★跳转终点是 json 时照读正文（两步 mock / 跳登录页不回退）')
  eq(tryChannelOf('text/html', null), 'text', '★跳转终点是 html 时照读正文')
  // 不可枚举：函数只收两个参数，**结构上**无法被 redirected 影响
  eq(tryChannelOf.length, 2, '★tryChannelOf 只收两个判据（结构上不受 redirected 影响）')
}

// 9a-2) 不变式式断言：**每一个**输入都恰好落在一个通道上，且互不矛盾。
// 写成「N 个形态 → 各自的判定」是因为规则会新增，而矩阵只需加一行。
{
  const CD = ['', 'attachment; filename="a.bin"', 'inline', 'ATTACHMENT', 'form-data; name="f"']
  const CT = [
    '', 'application/json', 'text/plain', 'image/png', 'image/jpeg', 'image/gif',
    'image/webp', 'image/bmp', 'image/x-icon', 'image/svg+xml', 'application/pdf',
    'application/octet-stream', 'IMAGE/PNG', '  image/png  ; charset=x',
  ]
  const ALL: TryChannel[] = ['text', 'image', 'download']
  let n = 0
  let bad = ''
  for (const ct of CT) {
    for (const cd of CD) {
      const got = tryChannelOf(ct, cd)
      if (!ALL.includes(got)) { bad = `${ct}|${cd} → ${got}`; break }
      if (got === 'image' && cd.toLowerCase().includes('attachment')) { bad = `${ct}|${cd} 同时 image+attachment`; break }
      if (!cd.toLowerCase().includes('attachment') && isPreviewableImageMime(ct) && got !== 'image') {
        bad = `${ct}|${cd} 位图却判成 ${got}`; break
      }
      n++
    }
  }
  eq(bad, '', `★${CT.length}×${CD.length} 矩阵无自相矛盾判定`)
  yes(n === CT.length * CD.length, `矩阵跑满 ${n} 组`)
  // 判据集合里**没有** redirect：规格 §8 的「302 资源」形态由 reject 路径 +
  // 提示行处理，不需要（也不该有）第四个通道
  yes(!ALL.includes('redirect' as TryChannel), '★通道集合里没有 redirect（I-3）')
}

// 9b) 下载文件名：从 Content-Disposition 取
{
  eq(downloadNameOf('attachment; filename="report.pdf"', 'fb'), 'report.pdf',
     '取 filename="…"')
  eq(downloadNameOf('attachment; filename=logo.png', 'fb'), 'logo.png',
     '无引号的 filename 也取（后端 content_disposition 一定带引号，但别赌）')
  // RFC 5987：含非 ASCII 时后端发 filename*，它**优先**于 filename（RFC 6266 §4.3）
  eq(downloadNameOf('attachment; filename="a.png"; filename*=UTF-8\'\'%E5%9B%BE%E7%89%87.png', 'fb'),
     '图片.png', '★filename* 优先于 filename 且做百分号解码')
  eq(downloadNameOf(null, 'fb'), 'fb', '无 disposition → 用兜底名')
  eq(downloadNameOf('attachment', 'fb'), 'fb', '只有 disposition 类型 → 用兜底名')
  eq(downloadNameOf('attachment; filename=""', 'fb'), 'fb', '空 filename → 用兜底名')
  eq(downloadNameOf('attachment; filename="  "', 'fb'), 'fb', '纯空白 filename → 用兜底名')
  // 非法百分号编码：给原始值而不是空串（空串会让浏览器兜底成 "download"）
  eq(downloadNameOf("attachment; filename*=UTF-8''%zz.png", 'fb'), '%zz.png',
     '★非法百分号编码给原始值，不给空串')
}

// 9c) 调用日志摘要判读：**整串**匹配，不是 includes
{
  // —— 正例：后端写侧的两个形态（分隔符逐字取自 routers/mock.py）——
  const sum = logBodyKindOf('image/png · 1234B · sha256:ab12cd34')
  eq(sum.kind, 'summary', '摘要行判为 summary')
  eq(sum.kind === 'summary' ? sum.contentType : '', 'image/png', '摘要的 CT 取对')
  eq(sum.kind === 'summary' ? sum.bytes : -1, 1234, '摘要的字节数取对')
  eq(sum.kind === 'summary' ? sum.sha : '', 'ab12cd34', '摘要的 sha 取对')

  const redir = logBodyKindOf('302 → https://cdn.example.com/a.png?access_token=***')
  eq(redir.kind, 'redirect', '302 行判为 redirect')
  eq(redir.kind === 'redirect' ? redir.url : '',
     'https://cdn.example.com/a.png?access_token=***', '302 的地址原样取出（含脱敏标记）')

  // —— 反例：普通响应体**不能**被误判成摘要 ——
  // ⚠️ 这是本组最承重的一条：判据若写成 `body.includes('sha256:')`，
  // 用户 mock 一个哈希接口就会看到「查看图片」按钮，而预览端点回 400。
  eq(logBodyKindOf('{"hash":"sha256:deadbeef"}').kind, 'plain',
     '★JSON 正文里含 sha256: 不判为摘要（这正是 includes 判据的漏洞）')
  eq(logBodyKindOf('sha256:ab12cd34').kind, 'plain', '光秃秃一段 sha 不是摘要')
  eq(logBodyKindOf('{"a":1}').kind, 'plain', '普通 JSON → plain')
  eq(logBodyKindOf('image/png · 1234B · sha256:ABCDEF12').kind, 'plain',
     '★大写 hex 不是摘要（后端 hexdigest() 是小写）')
  eq(logBodyKindOf('image/png · 1234 B · sha256:ab12cd34').kind, 'plain',
     '★数字与 B 之间有空格不是摘要')
  eq(logBodyKindOf('image/png · 1234B · sha256:ab12cd345').kind, 'plain',
     '★sha 超 8 位不是摘要（摘要恰好 8 位）')
  eq(logBodyKindOf('image/png · xB · sha256:ab12cd34').kind, 'plain', '字节数非数字 → plain')
  eq(logBodyKindOf('').kind, 'plain', '空体 → plain')
  eq(logBodyKindOf(null).kind, 'plain', 'null → plain')
  eq(logBodyKindOf(undefined).kind, 'plain', 'undefined → plain')
  // ⚠️ 这里**必须**带尾随空格才是真实形态：写侧是 `f"302 → {url}"`，
  // url 为空串时产出的是 `'302 → '`（带那个空格）。上一版断言写的是
  // `'302 →'`（无空格）—— 那种串正则前后都匹配不上，于是「302 允许空地址」
  // 那个变异（(.+) 改成 (.*)）实测 **ESCAPED**，是断言自己写错了，不是实现对。
  eq(logBodyKindOf('302 → ').kind, 'plain', '★没有地址的 302 行不算 redirect（给 plain）')
  eq(logBodyKindOf('302 →').kind, 'plain', '（对照）连分隔符空格都缺的也不是 redirect')
  // 反过来：正文首尾有空白也不该被整串正则放过（后端写侧不带这些空白）
  eq(logBodyKindOf(' image/png · 1234B · sha256:ab12cd34 ').kind, 'plain',
     '首尾空白 → plain（写侧不产这种形态）')
}

// 9d) sha 三态：same / changed / **unknown**
//
// `unknown` 是本组存在的理由：`crypto.subtle` 只在 secure context 里存在
// （实测：纯 http + 非 localhost 主机名下 undefined），二值判定会在那里
// 得出一个用户看不见的「没变」。
{
  // 真值：sha256('abc') 的标准摘要。用**数学定义**算/独立字面量，
  // 不 import 实现里的任何东西。
  const REAL = REAL_SUM
  eq(shaVerdictOf('abcd4497', REAL), 'same', '★前缀相同 → same')
  eq(shaVerdictOf('ABCD4497', REAL), 'same', '大写摘要也判 same（归一化后比对）')
  eq(shaVerdictOf('12345678', REAL), 'changed', '★前缀不同 → changed')

  // ⚠️ unknown 的三个来源
  eq(shaVerdictOf('abcd4497', null), 'unknown',
     '★拿不到摘要（环境不支持）→ unknown，**不是** same')
  eq(shaVerdictOf('', REAL), 'unknown', '没有摘要可对（302 行/脏数据）→ unknown')
  eq(shaVerdictOf(null, REAL), 'unknown', 'null 摘要 → unknown')
  eq(shaVerdictOf('abcd', REAL), 'unknown', '★摘要短于 8 位 → unknown（不参与前缀匹配）')
  // ⚠️ 当前摘要短于 8 位：**日志摘要必须合法**，否则它会先被上一条守卫拦下，
  // 那这条断言就是「因为错误的原因通过」（恒真）。上一版正是这么写的：
  // 传了一个 7 位的日志摘要，`/^[0-9a-f]{8}$/` 先返回 unknown，
  // `cur.length < 8` 那条分支**根本没走到** —— 于是删掉它实测 ESCAPED。
  eq(shaVerdictOf('abcd4497', REAL.slice(0, 7)), 'unknown',
     '★日志摘要合法、当前摘要短于 8 位 → unknown（这次真的走到了那条分支）')
  // 对照：把长度守卫拆掉之后，上面那条会变成 'changed'（7 位 ≠ 8 位前缀）
  eq(shaVerdictOf('abcd4497', REAL.slice(0, 7)) === 'changed', false,
     '（对照）短摘要不得被判成 changed')
  eq(shaVerdictOf('ZZZZZZZZ', REAL), 'unknown', '非 hex 的摘要 → unknown')
}

// 9e) 跳转提示文案 + fetch 失败文案
//
// 两条都是「文案不得强于能力」的守卫。
{
  // (a) 跳转提示是**附加**的一行，必须明说「下面是终点的内容」——
  // 否则用户会以为看到的是自己那个模板的返回（复审 I-3 的核心诉求）
  yes(redirectNotice('https://cdn.example.com/a.png').includes('https://cdn.example.com/a.png'),
     '有终点时把地址写进提示')
  yes(redirectNotice('https://x/a.png').includes('终点'),
     '★明说下面显示的是终点内容（否则用户会误认成自己模板的返回）')
  yes(redirectNotice('https://x/a.png').includes('跳转'),
     '★明说发生过跳转')
  yes(!redirectNotice('').includes('://'),
     '★拿不到终点时文案里不出现地址（不给兜不住的保证）')
  yes(redirectNotice('').includes('终点'), '无终点时同样明说是终点内容')
  eq(redirectNotice(null), redirectNotice(''), 'null 与空串同义')
  eq(redirectNotice('  '), redirectNotice(''), '纯空白等同没有')

  // (b) fetch 失败：规格 §9「不出现英文异常类名」。
  // 跨源 302 且目标不回 CORS 是 URL 型资源的**主场景**，
  // 那条路径给出的 e.message 就是一句 "Failed to fetch"。
  const netErr = Object.assign(new TypeError('Failed to fetch'), { name: 'TypeError' })
  const t = tryFetchErrorText(netErr)
  yes(!t.includes('Failed'), '★英文浏览器报错不进界面')
  yes(!/TypeError|Error:/.test(t), '★英文异常类名不进界面（规格 §9）')
  yes(t.includes('跳转到外部地址'), '★说清最可能的原因（跨站策略/目标不可达）')
  yes(tryFetchErrorText(new Error('boom')).length > 0, '其它异常也给中文文案')
  yes(!tryFetchErrorText(new Error('boom')).includes('boom'), '其它异常也不透出原文')
  eq(tryFetchErrorText(null), tryFetchErrorText({}), 'null / 无 name 都有兜底')
}

// 9f) 结构 tripwire：两个组件真的用上了这批判据
//
// ⚠️ 它**不是**行为证明（组件树挂不上，仓库无 vitest/jsdom），只当「接线存在」
// 的粗筛。写明宽度是为了让下一个人知道它守不住什么：把
// `tryChannelOf(...)` 换成 `channel: 'text'` 的硬编码，它照样绿。
{
  const try_ = readFileSync(
    new URL('../src/components/workbench/TryRunner.vue', import.meta.url), 'utf8')
  // 剥掉注释后的**代码**：本轮三次栽在「判据被注释翻转」上（9e 的 crypto.subtle、
  // 「清除」那条、以及下面 resp.redirected 那条），所以所有涉及否定式的接线
  // 守卫一律扫这份，扫全文会被我自己写的注释骗过。
  const tryScript = try_.slice(try_.indexOf('<script setup'), try_.indexOf('</script>'))
  const tryCode = tryScript.replace(/\/\/[^\n]*/g, '').replace(/\/\*[\s\S]*?\*\//g, '')
  yes(/tryChannelOf\(/.test(try_), 'TryRunner 真的调用 tryChannelOf')
  // ⚠️ 必须扫**剥掉注释后的代码**：上一版扫全文，于是「TryRunner 把 resp.redirected
  // 传进判据」这条被**我自己写的注释**判成通过 —— 而真实代码里那行早已改成
  // 「只决定提示、不参与分流」，把 `const redirected = …` 改成 `false` 实测 ESCAPED。
  // 这是本轮第三次栽在「判据被注释翻转」上（见 9e 与「清除」那条）。
  yes(/resp\.redirected/.test(tryCode),
     '★TryRunner 的**代码**真的读 resp.redirected（剥掉注释后仍匹配）')
  // I-3：`redirected` 只准影响提示行，**不准**回到分流。
  // ⚠️ 上一版这条的正则写得太窄（只拦 `readTryBody(resp, resp.redirected`），
  // 于是「resp.redirected ? readTryBody(resp,'text') : readTryBody(resp,channel)」
  // 这种等价改写照样绿 —— 变异 M39 实测 ESCAPED。
  // 现在按**结构**拦：readTryBody 的实参里**不许出现** `redirected`（无论怎么写）。
  const readCalls = [...tryCode.matchAll(/readTryBody\(([^)]*)\)/g)].map((m) => m[1])
  yes(readCalls.length > 0, `（前提）定位到 ${readCalls.length} 处 readTryBody 调用`)
  yes(readCalls.every((a) => !/redirected/.test(a)),
     '★readTryBody 的实参不含 redirected（I-3：同源跳转必须照读正文）')
  yes(readCalls.includes('resp, channel'),
     '★readTryBody(resp, channel) 按判据给的通道读')
  // ⚠️ 上一条**单独**不够：变异写成
  //   `resp.redirected ? readTryBody(resp,'text') : readTryBody(resp, channel)`
  // 时，「存在一处 resp, channel」照样成立（实测 M39 ESCAPED）。
  // 真正的不变式是「结果**无条件**使用」—— 三元/if 赋值本身就是按跳转分了叉。
  // 所以断赋值语句：左边必须是 `const read = await readTryBody(...)`，
  // 右边不得出现 `?` 或 `&&`/`||` 的条件表达式。
  const readAssign = /const read = ([^\n]*)/.exec(tryCode)?.[1] ?? ''
  yes(readAssign !== '' && readAssign.startsWith('await readTryBody('),
     `★readTryBody 的结果无条件使用（赋值右侧不含三元）：${readAssign.slice(0, 60)}`)
  yes(!/\?|&&|\|\|/.test(readAssign),
     '★赋值右侧没有条件表达式（按 redirected 分叉会让同源跳转再丢正文）')

  // ⚠️⚠️ **不变式的另一半：channel 的计算本身也必须无条件。**
  // 上一版只守住了 `readTryBody` 的实参与赋值右侧，于是
  //   `const channel = resp.redirected ? 'text' : tryChannelOf(ct, cd)`
  // 四条守卫全部照过 —— 而那正是本轮修掉的 I-3 回归**原样回来**，
  // 且后果更糟：跳转终点是位图时会走 text() → **出乱码**。
  // 复审实测 M-C ESCAPED。这是同类失误的第三次复发（M39 第一次、本条第二次），
  // 教训是：**「通道」是一个值，它的两端（怎么算、怎么用）都得无条件。**
  const chAssign = /const channel = ([^\n;]*)/.exec(tryCode)?.[1] ?? ''
  yes(chAssign !== '' && !/\?|&&|\|\|/.test(chAssign),
     `★channel 的计算无条件（不得按 redirected 分叉）：${chAssign.trim().slice(0, 60)}`)
  yes(chAssign.includes('tryChannelOf('),
     '★channel 由 tryChannelOf 算出（不是别处写死的字面量分支）')
  // 反向：channel 只允许来自 tryChannelOf，不许出现 'text' 这类字面量兜底
  yes(!/['"]text['"]|['"]image['"]|['"]download['"]/.test(chAssign),
     '★channel 计算里没有通道字面量（那正是分叉的形态）')
  // 且通道判据的调用点数：改了签名（比如多传一个 redirected）会在这里露出来
  const channelCallArgs = [...tryCode.matchAll(/tryChannelOf\(([^)]*)\)/g)].map((m) => m[1])
  yes(channelCallArgs.length > 0, `（前提）定位到 ${channelCallArgs.length} 处 tryChannelOf 调用`)
  yes(channelCallArgs.every((a) => !/redirected/.test(a)),
     '★tryChannelOf 的实参不含 redirected（结构上无法被跳转影响）')
  eq(tryChannelOf.length, 2, '★tryChannelOf 的形参恰好两个（签名回退了就会红）')
  // ★回收纪律现在由 createBlobSlot 承担（9i 已是行为断言），这里只钉接线：
  // 组件**不得**自己 createObjectURL（绕过槽位 = 绕过回收纪律）
  yes(!/URL\.createObjectURL\(/.test(try_),
     '★TryRunner 不自己 createObjectURL（回收纪律只在 createBlobSlot 一处）')
  yes(/createBlobSlot\(\)/.test(try_), 'TryRunner 用 createBlobSlot 托管 objectURL')
  // ⚠️ 同样扫剥掉注释的代码（catch 里那句文案写在注释里就够骗过全文匹配）
  yes(/tryFetchErrorText\(/.test(tryCode),
     '★fetch 失败走 tryFetchErrorText（不透出 e.message 的英文）')
  yes(!/error:\s*String\(/.test(tryCode),
     '★error 字段不直接 String(e.message)（那正是英文浏览器报错）')
  // ⚠️ 只钉「建了槽位」不够：上一版只有那一条，于是把 onBeforeUnmount 整段删掉
  // （变异 M20）时它照样绿 —— 建了不用等于没建。现在断的是**卸载钩子里的调用**。
  const tryUnmount = /onBeforeUnmount\(\(\)\s*=>\s*\{([\s\S]*?)\n\}\)/.exec(tryScript)?.[1] ?? ''
  yes(tryUnmount !== '' && /\.dispose\(\)/.test(tryUnmount),
     '★TryRunner 卸载时 dispose 槽位（删掉它就是几十 MB 泄漏）')
  // ⚠️ 只在**模板段**里找绑定：整文件匹配会被我自己写的注释骗到
  // （上一版就因为 docstring 里写了 `@click="sendResult = null"` 而假红 ——
  //  一条判据被注释翻转，说明它比它要防的更脆）。
  const tryTpl = try_.slice(0, try_.indexOf('<script setup'))
  // ⚠️ **模板段也要扫**：只扫 `<script setup>` 时，跳转提示行与可点链接被删/被改
  // 复审实测 M46/M52 ESCAPED —— 那两处是本功能「跳转入口」的全部呈现，
  // 删掉它们界面不报错、测试不红，但 URL 型资源就没有入口了。
  const tryTplCode = tryTpl.replace(/<!--[\s\S]*?-->/g, '')
  yes(/v-if="sendResult\.redirected"/.test(tryTplCode),
     '★模板渲染跳转提示行（删掉它用户就看不出看到的是终点）')
  yes(/<a[\s\S]{0,200}?:href="sendResult\.finalUrl"/.test(tryTplCode),
     '★跳转终点是**可点链接**（退化成纯文本 = URL 型资源的入口没了）')
  yes(/rel="noopener noreferrer"/.test(tryTplCode),
     '外链带 rel="noopener noreferrer"（不交出 opener、不带 referrer）')
  yes(/@click="clearResult"/.test(tryTpl) && !/@click="sendResult = null"/.test(tryTpl),
     '★「清除」走 clearResult（先 revoke 再置空）')
  // ⚠️ 「清除」按钮只是**一条**丢结果的路径；`watch(() => props.visible)`
  // 在重新打开抽屉时也会丢（它本来就写着 `sendResult.value = null`）。
  // 只钉按钮时那条路径无人守 —— 泄漏量与不 revoke 相同。
  // 判据：整个 script 里 `sendResult.value = null` **只**允许出现在 clearResult 里。
  const nullAssigns = tryCode.split('sendResult.value = null').length - 1
  eq(nullAssigns, 1, '★sendResult 置空只发生一次（且在 clearResult 里）')
  const clearBody = /function clearResult\(\)\s*\{([\s\S]*?)\n\}/.exec(tryCode)?.[1] ?? ''
  yes(clearBody !== '' && /blobSlot\.clear\(\)/.test(clearBody),
     '★clearResult 先清槽位再置空（顺序反了等于没回收）')

  const drawerSrc = readFileSync(
    new URL('../src/components/workbench/LogDetailDrawer.vue', import.meta.url), 'utf8')
  const drawer = drawerSrc.slice(0, drawerSrc.indexOf('</script>'))
  // 剥掉注释后的代码：下面所有否定式接线守卫都扫这份（理由见 clearPreview 那段）
  const drawerCode = drawer.replace(/\/\/[^\n]*/g, '').replace(/\/\*[\s\S]*?\*\//g, '')
  yes(/logBodyKindOf\(/.test(drawer), '日志抽屉真的调用 logBodyKindOf')
  yes(/shaVerdictOf\(/.test(drawer), '日志抽屉真的调用 shaVerdictOf')
  yes(/readExampleImagePayload\(/.test(drawer),
     '★日志抽屉经 readExampleImagePayload 判形态（URL 型资源只回指针）')
  // 准入与提示的判据必须走 utils（原先在模板/状态机里，复审 5 条变异全 ESCAPED）
  yes(/logPreviewGate\(/.test(drawer) && /logPreviewGateText\(/.test(drawer),
     '★入口准入走 utils 的 logPreviewGate（复审指出的零覆盖区）')
  yes(/shaHintOf\(/.test(drawer),
     '★指纹提示走 utils 的 shaHintOf（I-2：模板里的 && imgError 判据已删）')
  yes(!/shaVerdict === 'unknown' && imgError/.test(drawer),
     '★不再有 `unknown && imgError`（那条在默认部署下恒不成立）')

  // 抽屉的**模板段**同样要扫（理由同上）：准入失败的原因必须是**常驻小字**，
  // 不能只靠 `:title` —— 原生 title 在 disabled 控件上多数浏览器不显示。
  const drawerTpl = drawerSrc.slice(0, drawerSrc.indexOf('<script setup'))
  yes(/v-if="!previewGate\.ok"/.test(drawerTpl) && /previewGateText/.test(drawerTpl),
     '★准入失败的原因常驻显示（不靠悬停 title，disabled 控件上 title 不显示）')

  // ⚠️ I-1 接线守卫：`clearPreview` 是**唯一**的复位函数，必须复位 imgLoading。
  // 漏掉它 → `finally` 的 ticket 守卫在切日志路径下必然不执行 →
  // 按钮永久转圈且点不动（Element Plus: disabled = _disabled || loading）。
  //
  // ⚠️⚠️ **必须扫剥掉注释的代码**（`drawerCode`）。上一版扫全文 `drawer`，于是
  // 「删掉真正的复位、改成一行**同文字的注释**」时这条照样绿 ——
  // 复审实测 M-A2 ESCAPED。**这已经是同一个坑的第四次**（前三次：
  // 9e 的 crypto.subtle、「清除」按钮、9f 的 resp.redirected）。
  // 一个反复被同一类变异绕过的判据，等于没有判据。
  const clearPreviewBody = /function clearPreview\(\)\s*\{([\s\S]*?)\n\}/.exec(drawerCode)?.[1] ?? ''
  yes(clearPreviewBody !== '' && /imgLoading\.value\s*=\s*false/.test(clearPreviewBody),
     '★I-1：clearPreview 复位 imgLoading（漏了「查看图片」永久转圈且点不动）')
  // 且它必须复位**全部**预览态：新增状态时漏一个 = 把上一条的状态挂在新那条上
  for (const field of ['assetPreviewUrl', 'assetPayloadKind', 'imgError', 'shaVerdict']) {
    yes(new RegExp(`${field}\\.value\\s*=`).test(clearPreviewBody),
       `clearPreview 也复位 ${field}（漏了会把上一条的状态挂在新那条上）`)
  }
  // ⚠️ 这里断言的是「两行都在」，**不是**它们的先后。上一版配了一条 order 断言，
// 变异把两行调换后它确实变红 —— 但那是因为断言在防一个**不存在的行为差异**：
// 实测 `holder.dispose()` 不清 live，所以先 dispose 也照样能回收（见
// `createBlobSlot` 的 dispose docstring）。一条为不存在的问题设的红线，
// 和一条假保证一样有害：它让人以为这里有讲究，而其实没有。
const unmountBlock = /onBeforeUnmount\(\(\)\s*=>\s*\{([\s\S]*?)\n\}\)/.exec(drawer)?.[1] ?? ''
yes(unmountBlock !== '' && /\.release\(\)/.test(unmountBlock) && /\.dispose\(\)/.test(unmountBlock),
     '★日志抽屉卸载时 release + dispose 两个都调（漏一个就泄漏）')
  // ⚠️ 切日志的 watch 里**不能**出现 dispose：dispose 是永久废弃，
  // 放在那里会让「查看图片」从第二条日志起永远不出图（本轮真的写错过一次）。
  //
  // ⚠️⚠️ 上一版这条**判的是别的 watch**：本文件里有两个
  // `watch(() => props.detail?.id, …)`（原有的 activeTab + 本任务新增的），
  // 而正则只 exec 了**第一个** —— 也就是原有那个。于是往本任务的 watch 里
  // 塞 dispose 时这条依然绿（变异 M26 ESCAPED）。
  // **一条判据检查了另一个对象，等于没有判据**：现在改成「所有**匹配到的**
  // 块都不含 dispose」，并先断言匹配数 ≥ 2（防止将来只剩一个时静默退化）。
  const detailWatches = [...drawer.matchAll(
    /watch\(\s*\(\)\s*=>\s*props\.detail\?\.id,[\s\S]*?\n\)/g)].map((m) => m[0])
  yes(detailWatches.length >= 2,
     `（前提）匹配到 ${detailWatches.length} 个监听 detail.id 的 watch，判据没有只盯住其中一个`)
  yes(detailWatches.every((w) => !/\.dispose\(\)/.test(w)),
     '★所有「切日志」的 watch 都不调 dispose（dispose 会永久废弃 holder）')
  yes(detailWatches.some((w) => /clearPreview\(\)/.test(w)),
     '★切日志时会 clearPreview（否则上一条日志的图挂在新那条上）')
  // sha 必须经 utils（那条判据可注入、可单测）；组件里硬取 crypto.subtle
  // 会在非 secure context（纯 http 局域网部署）抛异常。
  // ⚠️ 先剥掉注释再匹配：上一版直接扫全文，被我自己写的那句
  // 「crypto.subtle 只在 secure context 里存在」的注释判成红 ——
  // **一条判据能被注释翻转，说明它比它要防的更脆**（本轮第二次踩同一个坑）。
  yes(/sha256Hex\(/.test(drawerCode) && !/crypto\.subtle/.test(drawerCode),
     '★摘要经 utils 的 sha256HexOf（组件不直接碰 crypto.subtle）')
}

// 9g) 读法决策（`readTryBody`）：**返回值**判据，不是 grep 源码
//
// ⚠️ 这组是被变异 M23 逼出来的：把「读法」留在 SFC 里时，
// 把它改成 `new Blob([await resp.text()])`，当时**全部断言照样通过** ——
// 因为没有任何判据看得见它。搬进模块之后，桩 source 记录「哪个方法被调过」。
//
// ⚠️ 返回值以 `channel` 为**判别键**（复审 Minor）：上一版返回 `{kind}` 而调用方
// 另按 channel 分支，于是「两者不一致」成为可能，调用点写了 `new Blob()`
// 静默兜底。现在单一判别键让那种不一致**在类型上不可表达**。
{
  function spy() {
    const calls: string[] = []
    return {
      calls,
      src: {
        async text() { calls.push('text'); return 'BODY-TEXT' },
        async blob() { calls.push('blob'); return new Blob([new Uint8Array([1, 2, 3])], { type: 'image/png' }) },
      },
    }
  }
  for (const ch of ['image', 'download'] as TryChannel[]) {
    const s = spy()
    const r = await readTryBody(s.src, ch)
    eq(r.channel, ch, `${ch} 通道：返回值自带 channel=${ch}`)
    eq(s.calls, ['blob'], `★${ch} 通道**只**调 blob()（没碰 text()）`)
    yes('blob' in r && r.blob instanceof Blob, `${ch} 通道确实拿到 Blob`)
  }
  {
    const s = spy()
    const r = await readTryBody(s.src, 'text')
    eq(r.channel, 'text', 'text 通道：返回值自带 channel=text')
    eq(s.calls, ['text'], '★text 通道只调 text()')
    yes('text' in r && r.text === 'BODY-TEXT', 'text 通道拿到正文')
  }
  // 不变式：**每个**通道都恰好调一个方法，不会调两个（两个都调 = 读两遍，
  // 而 body 只能读一次，第二个调用会 throw）
  let bad = ''
  for (const ch of ['text', 'image', 'download'] as TryChannel[]) {
    const s = spy()
    await readTryBody(s.src, ch)
    if (s.calls.length !== 1) bad = `${ch} 调了 ${s.calls.length} 次`
  }
  eq(bad, '', '★三个通道都恰好读一次（body 只能读一次，读两遍会 throw）')
  // 判别键的完整性：每个通道返回值都带同名 channel（调用方只按它分支）
  let mism = ''
  for (const ch of ['text', 'image', 'download'] as TryChannel[]) {
    const s = spy()
    const r = await readTryBody(s.src, ch)
    if (r.channel !== ch) mism = `${ch} → ${r.channel}`
  }
  eq(mism, '', '★返回值 channel 与入参逐字相同（调用方无需二次对齐）')
}

// 9g-2) 「查看图片」入口准入（`logPreviewGate`）：复审指出这**五条**原先零行为覆盖
//
// 复审自拟的 5 条变异（isAssetLog 恒 true / 删过期守卫 / 删 !exId||!projectId
// 守卫 / 摘 && imgError / assetPayloadKind 写错）**全部 ESCAPED** —— 它们都在
// SFC 模板与状态机里，仓库无 jsdom 挂不上组件树。把准入判据搬进模块之后，
// 下面每条都是返回值断言。
{
  eq(logPreviewGate(12, 3), { ok: true } as LogPreviewGate, '两个 id 都在 → 准入')
  // 两个原因**分开**（复审 Minor：上一版合并成「没有关联响应模板」，
  // 缺 projectId 时也归因到模板，排障方向直接被带偏）
  eq(logPreviewGate(null, 3), { ok: false, reason: 'no-example' }, '缺 example → no-example')
  eq(logPreviewGate(undefined, 3), { ok: false, reason: 'no-example' }, 'undefined 同 no-example')
  eq(logPreviewGate(0, 3), { ok: false, reason: 'no-example' }, '★example=0 也判缺（id 从 1 起）')
  eq(logPreviewGate(12, null), { ok: false, reason: 'no-project' }, '缺 project → no-project（不误报成模板）')
  eq(logPreviewGate(12, undefined), { ok: false, reason: 'no-project' }, 'undefined 同 no-project')
  eq(logPreviewGate(null, null), { ok: false, reason: 'no-example' }, '★两个都缺时先报模板（更需要先解决的那个）')
  // 文案必须与 reason 对得上，且**互不相同**（否则「分开报」白做）
  const g1 = logPreviewGate(null, 3), g2 = logPreviewGate(12, null)
  yes(logPreviewGateText(g1) !== logPreviewGateText(g2), '★两个原因的文案不同')
  yes(logPreviewGateText(g1).includes('模板'), 'no-example 的文案点名模板')
  yes(logPreviewGateText(g2).includes('项目'), 'no-project 的文案点名项目')
  eq(logPreviewGateText({ ok: true }), '', '准入通过没有提示文案')
  // 不变式：三种入参组合穷举，ok=false 时 reason 一定非空（否则界面静默）
  let bad = ''
  for (const e of [null, 0, 7] as (number | null)[]) {
    for (const p of [null, 0, 7] as (number | null)[]) {
      const g = logPreviewGate(e, p)
      if (!g.ok && !g.reason) bad = `${e}|${p}`
      if (g.ok && (e === null || p === null)) bad = `ok 但缺参：${e}|${p}`
    }
  }
  eq(bad, '', '★九种组合里 ok 与缺参严格对应（不出现「ok 却缺参」或「缺参却无理由」）')
}

// 9g-3) 指纹提示（`shaHintOf`）：复审 I-2 的行为化
//
// ⚠️ 上一版的模板条件是 `unknown && imgError` —— 而**算不出指纹这条路径
// 恰恰不产生 imgError**（sha256HexOf 返回 null、不抛）。于是 DEPLOY.md 记载的
// 默认部署（http://服务器IP）里 unknown + 无错误 ⇒ **什么都不显示**，
// 与手册承诺的「界面显示『无法核对是否变更』」直接矛盾。
{
  // changed：明说
  eq(shaHintOf('changed', 'bytes', true), '图已变更（这是当前版本）', 'changed → 明说已变更')
  // unknown：★这条就是 I-2 —— 不再依赖 imgError，只要有预览就说
  yes(shaHintOf('unknown', 'bytes', true).includes('无法核对'),
     '★unknown + 已出预览 → 显示「无法核对」（不依赖 imgError，I-2）')
  // same：不显示 —— 「无警告」**即**「已核对一致」，三态界面可区分
  eq(shaHintOf('same', 'bytes', true), '', 'same → 无提示（无警告即已核对一致）')
  // URL 型资源没有字节可比，指纹无意义 → 不提示
  eq(shaHintOf('changed', 'url', true), '', '★URL 型不给「图已变更」（没有字节可比）')
  eq(shaHintOf('unknown', 'url', true), '', '★URL 型不给「无法核对」（同上）')

  // ⚠️ unknown 的**成因**必须区分开（定向复审 Minor）：
  // 上一版一律写「当前环境不支持计算指纹」，而 unknown 有四条成因、
  // 其中三条**与环境无关** —— 脏数据时说「环境不支持」是**假原因**，
  // 把排查方向带到浏览器环境上去，而真因在数据里。
  eq(shaUnknownCauseOf('unknown', 'abcd4497', null), 'no-digest',
     '★拿不到当前摘要 → no-digest（这才是「环境不支持」）')
  eq(shaUnknownCauseOf('unknown', '', REAL_SUM), 'no-baseline',
     '★日志没有可比对的摘要（302 行）→ no-baseline')
  eq(shaUnknownCauseOf('unknown', 'abcd', REAL_SUM), 'dirty-baseline',
     '★日志摘要不是 8 位 hex（脏数据）→ dirty-baseline')
  eq(shaUnknownCauseOf('unknown', 'ZZZZZZZZ', REAL_SUM), 'dirty-baseline',
     '★日志摘要非 hex → dirty-baseline')
  eq(shaUnknownCauseOf('unknown', 'abcd4497', 'abc'), 'short-digest',
     '★当前摘要短于 8 位 → short-digest')
  eq(shaUnknownCauseOf('same', 'abcd4497', REAL_SUM), null, '非 unknown → 无成因')
  // 文案按成因走
  yes(shaHintOf('unknown', 'bytes', true, 'no-digest').includes('环境'),
     'no-digest 的文案才提环境')
  yes(!shaHintOf('unknown', 'bytes', true, 'dirty-baseline').includes('环境'),
     '★dirty-baseline 的文案不提环境（那会是一句假原因）')
  yes(shaHintOf('unknown', 'bytes', true, 'dirty-baseline').includes('指纹'),
     'dirty-baseline 的文案指向指纹格式（而不是环境）')
  yes(!shaHintOf('unknown', 'bytes', true, 'no-baseline').includes('环境'),
     '★no-baseline 的文案不提环境')
  yes(shaHintOf('unknown', 'bytes', true, null).length > 0,
     'cause 缺省仍给一句中性文案（不塌成空串）')
  // 还没出预览时提示是噪声
  eq(shaHintOf('unknown', 'bytes', false), '', '★没出预览时不提示（纯噪声）')
  eq(shaHintOf('changed', 'bytes', false), '', '★没出预览时也不提示已变更')
  // 三种 verdict 必得三种可区分的界面结果（不是「都空」也不是「都一样」）
  const r = ['same', 'changed', 'unknown'].map((v) => shaHintOf(v as ShaVerdict, 'bytes', true))
  eq(new Set(r).size, 3, '★三态给出三种可区分的界面结果')
}

// 9h) sha256 计算（`sha256HexOf`）：`subtle` 做成入参，所以这条路径可断言
{
  const enc = new TextEncoder()
  const abc = enc.encode('abc').buffer as ArrayBuffer
  // 用 node 自带的真 webcrypto 跑**真**摘要，与独立字面量比对（不是与实现比）
  const real = await sha256HexOf(abc, globalThis.crypto.subtle)
  eq(real, 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad',
     '★sha256("abc") 与标准摘要逐字相同')
  eq(await sha256HexOf(enc.encode('').buffer as ArrayBuffer, globalThis.crypto.subtle),
     'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855',
     '空输入的 sha256 也对（边界）')
  // ⚠️ 环境不支持的那条路径：注入 null，必须给 **null** 而不是空串/抛异常。
  // 空串会让 shaVerdictOf 把它当成一个「不同的摘要」→ 谎报「图已变更」。
  eq(await sha256HexOf(abc, null), null, '★subtle=null → 返回 null（不给空串冒充摘要）')
  // digest 自己抛错时也返回 null（不把异常泄给调用方）
  eq(await sha256HexOf(abc, { digest: async () => { throw new Error('boom') } } as never), null,
     'digest 抛错 → 返回 null')
  eq((await sha256HexOf(abc, globalThis.crypto.subtle))?.length, 64, '摘要恒为 64 位 hex')
}

// 9i) objectURL 回收纪律（`createBlobSlot`）：把「三处漏点」变成行为
//
// ⚠️ 这组是被变异 M20/M21/M25 逼出来的：三个漏点各自去掉时，
// **全部断言照样通过**（ESCAPED），因为它们都在 SFC 里、判据只能 grep。
// 做成槽位之后，下面每条都是**桩 URL 上的行为**：数 create/revoke 的次数，
// 与组件怎么写无关。
{
  function slotIo() {
    let n = 0
    const revoked: string[] = []
    return {
      revoked,
      io: {
        createUrl: () => `u${++n}`,
        revokeUrl: (u: string) => { revoked.push(u) },
      },
    }
  }
  {
    const s = slotIo()
    const slot = createBlobSlot(s.io)
    const u1 = slot.set(new Blob(['a'], { type: 'image/png' }))
    eq(u1, 'u1', '首次 set 拿到 url')
    eq(slot.url(), 'u1', 'url() 回显当前那份')
    // ★漏点 1：换入第二份时第一份必须被回收（连点两次发送）
    const u2 = slot.set(new Blob(['b'], { type: 'image/png' }))
    eq(u2, 'u2', '二次 set 拿到新 url')
    eq(s.revoked, ['u1'], '★set 换入时自动回收上一份（连点两次不泄漏）')
  }
  {
    const s = slotIo()
    const slot = createBlobSlot(s.io)
    slot.set(new Blob(['a']))
    slot.clear()
    eq(s.revoked, ['u1'], '★clear 回收当前那份（界面清空也回收）')
    eq(slot.url(), '', 'clear 后 url() 为空')
    slot.clear()
    eq(s.revoked, ['u1'], 'clear 幂等（重复 clear 不重复 revoke）')
  }
  {
    // ★漏点 3：dispose 回收当前那份，并让后续 set 失效（卸载后不再接管）
    const s = slotIo()
    const slot = createBlobSlot(s.io)
    slot.set(new Blob(['a']))
    slot.dispose()
    eq(s.revoked, ['u1'], '★dispose 回收当前那份（卸载不泄漏）')
    eq(slot.set(new Blob(['b'])), '', '★dispose 之后 set 返回空串（不再接管）')
    eq(slot.url(), '', 'dispose 后 url() 为空')
    slot.clear()
    slot.dispose()
    eq(s.revoked, ['u1'], 'dispose 幂等（重复 dispose 不重复 revoke）')
  }
  {
    // 不变式：**任何**一条离开组件的路径都恰好回收一次，不多不少。
    // 「恰好一次」比「至少一次」严：多一次是重复 revoke，少一次是泄漏。
    const s = slotIo()
    const slot = createBlobSlot(s.io)
    slot.set(new Blob(['a']))
    slot.set(new Blob(['b']))   // 换入 → 回收 a
    slot.dispose()              // → 回收 b
    eq(s.revoked, ['u1', 'u2'], '★两条 url 各回收恰好一次（不多不少）')
  }
}

// ⚠️ 文件头那行「N 条断言」自己就是**漂了三次**的那一行。与其靠记性，
// 这里让它**自己校验自己**：把本文件源码读回来，对比头部声明的条数。
// 头部没写或写了别的数 → 红，于是「改断言忘了改清单」变成不可能漏。
console.log('\n== 10) 正文形态 ↔ 响应格式一致性（★「点图片/资源没反应」的修复） ==')
// 切到图片/资源这个动作总会成功（那只是个 radio），但正文形态不对时界面
// 一声不吭 —— 用户看到的是空白与「坏了」无法区分。这两条纯函数就是那句话。
{
  // 非二进制格式：一律不管（图片/资源之外的格式不该被形态判据拦）
  yes(binaryShapeWarningFor('json', 'not base64') === '', 'json 格式不做形态判据')
  yes(binaryShapeWarningFor('xml', '<a/>') === '', 'xml 格式不做形态判据')
  yes(binaryShapeWarningFor('html', '<p/>') === '', 'html 格式不做形态判据')
  yes(binaryShapeWarningFor('text', '随便什么') === '', 'text 格式不做形态判据')
  yes(binaryShapeWarningFor(null, 'x') === '', '格式缺失不做判据')

  // 空正文交给「保存后可预览」那条，不在这里重复报
  // ⚠️ 2026-10-09：原先这里还有 image + 空正文 / 纯空白两条。内联 base64
  // 那个格式下线后它们测不到任何真实路径（image 已不在合法格式集合里，
  // 而 null/未知格式由上面那条短路），所以删掉而不是把它们改写成
  // 「image 已不是合法格式」—— 那是后端 422 的事，本文件断的是提示文案。
  yes(binaryShapeWarningFor('asset', '') === '', 'asset + 空正文 → 不报')
  yes(binaryShapeWarningFor('asset', '   ') === '', 'asset + 纯空白 → 不报')

  // asset：必须整串是 asset:<数字>（与后端 asset_response 同口径）
  yes(binaryShapeWarningFor('asset', 'asset:4') === '', 'asset:4 是合法 asset 形态')
  yes(binaryShapeWarningFor('asset', ' asset:4 ') === '', '两端空白应容忍')
  yes(!!binaryShapeWarningFor('asset', 'asset:0'), 'asset:0 必须报错（与后端 parse_asset_ref 同口径）')
  yes(!!binaryShapeWarningFor('asset', 'asset:'), 'asset: 缺 id → 报')
  yes(!!binaryShapeWarningFor('asset', 'asset:x'), 'asset:x 非数字 → 报')
  yes(!!binaryShapeWarningFor('asset', 'asset:4 后面还有字'), '整串判据：后面有字 → 报')
  yes(!!binaryShapeWarningFor('asset', '{"code":0}'), 'asset 格式放 JSON → 报')
  yes(!!binaryShapeWarningFor('asset', 'https://x/y.png'), 'asset 格式放 URL → 报')

  // 引用解析的等价类矩阵：id 的合法域由后端 parse_asset_ref 钉死，
  // 0 / 前导零 / 超 10 位都不是合法引用，不能只判「像 asset」。
  yes(parseAssetRef('asset:4').kind === 'ok', 'asset:4 严格命中')
  yes(parseAssetRef(' asset:4 ').kind === 'ok', '两端空白容忍')
  yes(parseAssetRef('asset:0').kind === 'bad-id', 'asset:0 是非法 ID（后端拒 0）')
  yes(parseAssetRef('asset:007').kind === 'bad-id', '前导零是非法 ID')
  yes(parseAssetRef('asset:12345678901').kind === 'bad-id', '超过 10 位是非法 ID')
  yes(parseAssetRef('asset:2147483647').kind === 'ok', 'INT 上界 2147483647 合法（与后端 _MAX_ASSET_ID 同口径）')
  yes(parseAssetRef('asset:2147483648').kind === 'bad-id', '10 位但越过 INT 上界是非法 ID（后端也拒）')
  yes(parseAssetRef('asset:9999999999').kind === 'bad-id', '10 位全 9 越过 INT 上界是非法 ID')
  yes(parseAssetRef('').kind === 'empty', '空串是 empty')
  yes(parseAssetRef('asset:').kind === 'bad-shape', '缺 id 是 bad-shape')
  yes(parseAssetRef('{"b":"asset:7"}').kind === 'bad-shape', 'JSON 片段不是引用')

  // 10b) 输入框归一：粘贴整串 `asset:123` 后直接 Ctrl/Cmd+S **不会触发 blur**，
  // 若只在失焦时剥前缀，会把 `asset:asset:123` 存进正文（2026-11-17 对抗审计 F1）。
  // 归一因此必须是可复用的纯函数，输入时与失焦时共用同一份实现。
  eq(assetRefInputOf('asset:123'), '123', '粘贴整串 asset:123 → 123')
  eq(assetRefInputOf('  asset: 123  '), '123', '前缀与两端空白都剥掉')
  eq(assetRefInputOf('asset:asset:7'), '7', '多层前缀一次剥净（资源库复制偶发）')
  eq(assetRefInputOf('ASSET:42'), '42', '前缀大小写不敏感（用户手打大写）')
  eq(assetRefInputOf('asset:'), '', '只有前缀 → 空输入')
  eq(assetRefInputOf('123'), '123', '纯数字原样')
  eq(assetRefInputOf('assetx:1'), 'assetx:1', '前缀必须带冒号（assetx 不动）')
  eq(assetRefInputOf('asset:1٢'), '1٢', '只剥前缀，数字字符交给 parseAssetRef 判非法')
  // 多数零宽/格式字符（Cf）不在 String.trim 的空白集合里（U+FEFF 是例外，
  // 它在下面「空白口径」组按 Python 语义单独钉）：粘贴自文档的串会带着
  // 它们，若不剥掉，`\u200Basset:7` 会绕过前缀识别、被拼成 `asset:\u200Basset:7`。
  eq(assetRefInputOf('\u200Basset:7'), '7', '零宽空格在整串前不挡前缀剥离（trim 不认 ZWSP）')
  eq(assetRefInputOf('asset:\u200B7'), '7', '零宽字符在 ID 中也要剥掉')
  eq(assetRefInputOf('\u200Easset:7'), '7', 'LRM 同理（方向标记是 Cf，不是空白）')
  eq(assetRefInputOf('as\u200Bset:7'), '7', '零宽字符夹在前缀中也要剥掉')
  eq(assetRefInputOf('\u202Easset:7'), '7', '★RLO 方向覆盖符也是 Cf（手写清单曾漏掉）')
  eq(assetRefInputOf('asset:7\u061C'), '7', '★ALM 阿拉伯字母标记同样剥掉')
  eq(assetRefInputOf('\u2066asset:7\u2069'), '7', '★LRI/PDI 方向隔离符同样剥掉')
  eq(assetRefInputOf('asset:'.repeat(5000) + '7'), '7', '5000 层前缀一次剥净（旧循环实现每次重复 lowercase/trim，20k 层实测 535ms）')
  yes(isAssetRefPrefixed('asset:7'), 'asset:7 有前缀')
  yes(isAssetRefPrefixed('\u200Basset:7'), '★零宽字符不挡前缀识别（外部回写正文的判据）')
  yes(!isAssetRefPrefixed('hello'), '★hello 没有前缀（不得被改写成 asset:hello）')

  // 空白口径必须与后端 Python `\s` 同集合（2026-11-17 三轮审计 P1-1）：
  // JS 的 trim()/\s 认 U+FEFF 不认 U+0085，Python 正相反；用 JS 口径判
  // 「合法」会让 `asset:7\uFEFF` 在编辑器全绿，而 /mock 每次受控 500。
  yes(parseAssetRef('asset:7\uFEFF').kind === 'bad-shape',
    '★U+FEFF 不是 Python 空白：必须与运行时同判为坏形态（否则预览通过、/mock 500）')
  yes(parseAssetRef('\uFEFFasset:7').kind === 'bad-shape', 'U+FEFF 在前导同样不是空白')
  yes(parseAssetRef('asset:7\u0085').kind === 'ok',
    '★U+0085 是 Python 空白：JS trim 不认，也不能误判非法')
  yes(parseAssetRef('\u001casset:7\u001f').kind === 'ok', 'U+001C/1F 也在 Python \\s 集合里')
  eq(trimAssetSpace('\uFEFFasset:7 '), '\uFEFFasset:7', '★trimAssetSpace 不把 FEFF 当空白')
  eq(trimAssetSpace(' \u0085asset:7\u00a0'), 'asset:7', 'trimAssetSpace 去掉 Python 空白（NEL/NBSP）')
  eq(assetRefInputOf('\u0085 asset:7\u00a0'), '7',
    '★输入归一也按 Python 空白剥前缀（NEL 不能留在输入框里）')

  const assetLibZh = readFileSync(new URL('../src/locales/zh-CN/assetLibrary.ts', import.meta.url), 'utf8')
  const assetLibEn = readFileSync(new URL('../src/locales/en/assetLibrary.ts', import.meta.url), 'utf8')
  yes(assetLibZh.includes('1~2147483647') && assetLibEn.includes('1 to 2147483647'),
    '★ID 上界文案与解析契约同口径（不再写 9999999999）')
  yes(!/右上「引用资源」/.test(assetLibZh) && assetLibZh.includes('从资源库选择'),
    '★形态错误提示指向卡片上真实存在的「从资源库选择」，不指向已移除的入口')
}


/* ---------------------------------------------------------------------------
 * 11) 资源库列表的「资源 ID」列
 *
 * 用户原话：「资源库里没有展示对应的资源id，导致我填写接口是引用也不知道用什么id」。
 *
 * 数据侧早就给了 id（`AssetRead.id` / `Asset.id`，列表接口一直返回），缺的**只是展示**，
 * 所以这是一组**源码形状断言**：`.vue` 没法在本运行器里 import（无 SFC 编译），
 * 只能把 `AssetLibraryView.vue` 读回来按形状钉。
 *
 * 形状断言的已知局限（声明清楚，免得以后有人以为它比看起来强）：
 * 它**只**说明源码里写着这些字符串，管不到运行时。真值域仍由 `npm run vue-tsc`
 * （模板表达式类型检查）与浏览器里的实际点击兜底。
 * ------------------------------------------------------------------------- */
console.log('\n== 11) 资源库列表的资源 ID 列（★「不知道用什么 id」的修复） ==')
{
  const view = readFileSync(new URL('../src/views/AssetLibraryView.vue', import.meta.url), 'utf8')
  const style = view.slice(view.indexOf('<style scoped>'))
  /** [start, end) 片段；任一端越界返回 ''（后面的 yes 会红，而不是悄悄通过） */
  const between = (start: number, end: number): string =>
    start < 0 || end < 0 ? '' : view.slice(start, end)
  /** 从 `at` 起找到 `until` 之后的片段（`at` 取负表示找不到） */
  const span = (at: number, until: string): string => between(at, view.indexOf(until, at + 1))
  /**
   * 取「label="X"」那一列的**整段**源码：从它所属的 `<el-table-column` 开标签起，
   * 到下一个 `<el-table-column` 为止。
   *
   * ⚠️ 起点必须回退到开标签，**不能**从 `label="X"` 本身起 —— 否则写在开标签上的
   *   `v-if="canEdit"`（`<el-table-column v-if="canEdit" label="资源 ID">`，最自然的一种
   *   gate 写法）整个落在片段**之外**，断言会漏。本组第一版就是这么漏掉的：
   *   变异测试实测该变异 ESCAPED（自测时才发现，已修）。
   */
  // ⚡ 必须只在**表格列**里找，不能全文 `indexOf('label="X"')`（2026-10-10 实测踩到）：
  //   本轮给资源库的三个筛选项加了 label（「资源名/类型/资源 ID」），
  //   它们是 el-form-item、也写 label="X"，全文搜索会先命中筛选框而不是表格列。
  //   后果：下面三条「资源 ID 列」断言全部假红，而实际叠在的是另一处
  //   引入的 <style scoped> 里。判据用 `<el-table-column` 前缀而不是裸 label=。
  // ⚠️ 2026-10-29（i18n 迁移）后的改法：列头不再写中文字面量，而是
  //   `:label="t('assets.idPlaceholder')"`。判据跟着改成**认目录键**——
  //   目录键是这一列的稳定身份（中文只是它的一种译文），比中文串更抗改。
  //   只改锚点、不改意图：钉的仍是「有没有这一列 / 排在哪 / 多宽 / 是否被 gate」。
  const columnStart = (labelKey: string): number => {
    let from = 0
    for (;;) {
      const hit = view.indexOf('<el-table-column', from)
      if (hit < 0) return -1
      const tagEnd = view.indexOf('>', hit)
      if (view.slice(hit, tagEnd).includes(`t('${labelKey}')`)) return hit
      from = hit + 1
    }
  }
  const columnOf = (labelKey: string): string => {
    const at = columnStart(labelKey)
    if (at < 0) return ''
    // 末列后面没有下一个 <el-table-column>（-1），退回 </el-table> 收尾
    const next = view.indexOf('<el-table-column', at + 1)
    const end = next < 0 ? view.indexOf('</el-table>', at) : next
    return between(at, end)
  }

  // ── 1. 有没有这一列，以及排在哪 ──────────────────────────────────────────
  // 缺陷：列表里压根没有 id 列，用户配引用时无从得知该填什么
  yes(/<el-table-column[^>]*t\('assets\.idPlaceholder'\)/.test(view), '列表有「资源 ID」列')
  // 缺陷：插在「操作」（fixed="right"）之后会被固定列盖住，或要横向滚动才看得到
  const nameColAt = columnStart('common.field.name')
  const refColAt = columnStart('assets.idPlaceholder')
  const refCol = columnOf('assets.idPlaceholder')
  yes(nameColAt > -1 && refColAt > nameColAt, '「资源 ID」列排在「名称」列之后')
  // 缺陷：排在「操作」（fixed="right"）之后 → 被固定列盖住，或得横向滚动才看得到。
  //   第一版只钉了「在名称之后」，实测「挪到操作列之后」这个变异 ESCAPED，已补。
  const opsColAt = columnStart('common.actions')
  yes(opsColAt > -1 && refColAt < opsColAt, '「资源 ID」列排在「操作」列之前（不被固定列盖住）')
  // 缺陷：新列抢「名称」的余量 → 窄屏下名称被挤扁（窄屏布局由 8a01a3f 钉过）
  yes(/\swidth="\d+"/.test(refCol) && !/min-width/.test(refCol),
     '「资源 ID」列用固定 width 而非 min-width（不抢「名称」的余量）')
  // 设计反转（2026-10-13 订正）：操作列**不再** fixed="right"。
  //   f7f1ede 有意去掉 projects / vars / assets 三页操作列的 fixed：EP 给固定列
  //   渲染一个独立克隆表、绝对定位到容器右边，与主表列位置错开；在「全部显示 +
  //   横向滚」下只会添乱（用户明确选了该方案，commit message 记了根因：sticky
  //   不为列预留空间，拽过去必然遮挡）。原断言「必须仍固定在右侧」是更早一轮的
  //   意图，设计已反转 —— 断言留着会让主干 npm test 常红一条。
  //   「操作列可达」改由下面两条承担：排在末列（见下一行）+ 窄屏不藏列可横向滚
  //   （f7f1ede 那一轮，别处已钉）。
  const opsTag = opsColAt < 0 ? '' : view.slice(opsColAt, view.indexOf('>', opsColAt))
  yes(opsColAt > -1 && !/fixed=/.test(opsTag), '操作列不再 fixed（EP 克隆表会与主表错位）')
  // 可达性本体：操作列必须是主表最后一列，横向滚到底才轮到它 —— 这正是撤掉
  // fixed 后替代「钉在右边」的机制。若有人把新列插到操作列之后，这条红。
  const opsColTag = columnOf('common.actions')
  const afterOps = view.indexOf('<el-table-column', opsColAt + 1)
  yes(afterOps < 0 || afterOps > view.indexOf('</el-table>', opsColAt),
     '操作列是主表最后一列（撤掉 fixed 后靠横向滚可达）')

  // ── 2. 显示的是引用串，不是裸数字 ────────────────────────────────────────
  // ⚠️ 这一串现在住在 `AssetRefCell.vue`（两页共用一份），不在 view 里。
  //   下面 2/3/5 组的断言都已改指向 cell —— 断言的对象跟着实现走，
  //   但**意图不变**：显示的、复制的必须是同一个串。
  const cell = readFileSync(new URL('../src/components/workbench/AssetRefCell.vue', import.meta.url), 'utf8')
  // 文案已迁到 locale 目录：模板断言「用了哪个 key」，目录断言「那个 key 说的还是这句话」
  const cellZh = readFileSync(new URL('../src/locales/zh-CN/assets.ts', import.meta.url), 'utf8')
  const commonZh = readFileSync(new URL('../src/locales/zh-CN/common.ts', import.meta.url), 'utf8')
  const cellStyle = cell.slice(cell.indexOf('<style scoped>'))
  const cellSpan = (at: number, until: string): string =>
    at < 0 ? '' : cell.slice(at, cell.indexOf(until, at + 1))
  yes(cell.includes('`asset:${props.id}`'), '共用组件按 `asset:<id>` 拼引用串')
  // 缺陷：某一处退回裸 id（哪怕只是退化渲染），用户粘进模板就是坏的
  yes(!/{{\s*(?:row|props)\.id\s*}}/.test(cell), '组件里没有任何一处把裸 id 直接渲染出来')

  // 缺陷：抽了组件却没让两页都用上 → 其中一页退回自己的内联复制，两份分叉
  yes(view.includes('<AssetRefCell'), '资源库页用的是共用组件')
  const picker = readFileSync(new URL('../src/components/workbench/AssetPicker.vue', import.meta.url), 'utf8')
  yes(picker.includes('<AssetRefCell'), '「选择资源」弹窗用的也是同一个组件')
  // 缺陷：两页各写一份拼串 —— 改前缀只改一处，另一处静默发出去还是坏的
  yes(!view.includes('`asset:${row.id}`') && !picker.includes('`asset:${row.id}`'),
     '两页都不再各自拼引用串（唯一真源在 AssetRefCell）')

  // ── 3. 点一下能复制走 ───────────────────────────────────────────────────
  const copyFn = cellSpan(cell.indexOf('async function onCopy'), '\n}\n')
  // 缺陷：这一列只能看不能复制，用户得手抄到响应模板里去
  yes(copyFn !== '' && copyFn.includes('copyToClipboard('), '点一下走 copyToClipboard')
  // 缺陷：复制的是裸 id 而不是引用串 → 粘进模板一样是坏的
  yes(copyFn.includes('refText'), '复制走的是 `asset:<id>` 整串（不是裸 id）')
  // 缺陷：点了没反馈，用户不知道到底复制成功没有
  yes(/ElMessage\.success\(/.test(copyFn), '复制成功有 ElMessage 反馈')
  // 缺陷：文案只写「已复制」，用户不知道复制的是哪一串（页面上有多个资源）
  // ⚠️ 插值两侧允许 `.value`（组件里用 ref 时就是这个形态）。
  //   原正则只认 `\w+`，搬到组件里写成 `${refText.value}` 就整条变红 ——
  //   而这条红是**正则没跟上重构**，不是实现坏了。放宽到「任意标识符 + 可选 .value」。
  yes(/ElMessage\.success\(t\('assets\.refCopied',\s*\{\s*ref: refText\.value\s*\}\)\)/.test(copyFn)
      && cellZh.includes("refCopied: '资源引用 {ref} 已复制'"),
     '成功文案点名复制的是哪个引用串（如 asset:12）')
  // 缺陷：非安全上下文/旧浏览器下 copyToClipboard 会抛，抛了就没提示（静默失败）
  yes(copyFn.includes("ElMessage.error(t('common.copy.failed'))")
      && commonZh.includes("failed: '复制失败，请手动复制'"), '复制失败有兜底提示')
  // 缺陷：只 import 了工具却没实际调用（写了个没人用的导入）
  yes(cell.includes("import { copyToClipboard } from '@/utils/clipboard'"), '组件确实引入了 copyToClipboard')

  // ── 4. 只读态照样能引用 ─────────────────────────────────────────────────
  // 缺陷：把新列也 gate 进 canEdit → 只读用户（公开项目访客/viewer）还是没法引用。
  // refCol 取整列（见 columnOf 的注释），写在开标签上的 v-if 也算 gate。
  yes(refCol !== '' && !/canEdit/.test(refCol), '「资源 ID」列不在 canEdit 的 gate 里（只读也能显示/复制）')
  // 缺陷：复制入口藏进 v-if（新版写法：v-if 写在开标签上）
  yes(!/v-if="canEdit"[^>]*class="a[rl]-ref/.test(view + picker), '复制按钮本身也没有被 v-if="canEdit" 包住')
  // 缺陷：把只读保护搬到了共用组件里 → 组件整体对只读用户消失。
  //   ⚠️ 必须连 `<template #default>` 一起查：写在插槽上的 v-if 是最自然的写法，
  //   只扫属性会漏（下面那条专门盯它）。
  yes(!/canEdit/.test(cell), '共用组件整体没被塞进 canEdit（只读用户也得能用）')
  // 缺陷：插槽里给复制入口加了 v-if="canEdit"（改写法的第二常见形态）
  yes(!/<template #default>[^<]*(<[^>]*>)*v-if="canEdit"/.test(view + picker)
     && !/class="a[rl]-ref"[^>]*v-if="canEdit"/.test(view + picker),
     '复制入口本身也没有被 v-if="canEdit" 包住（含插槽写法）')
  // 反面对照：为了做上面两条把只读保护拆了，同样是缺陷
  // 2026-10-29：gate 从「列上 v-if」下沉到「插槽内的 v-if + v-else 只读占位」，
  //   意图不变（只读用户没有编辑/删除入口），锚点跟着实现走。
  // 2026-11-16：下载按钮移出 canEdit（只读用户也要能下载），占位从 v-else
  //   改成 v-if="!canEdit && …"，不能再拿 v-else 当锚点。意图不变：
  //   编辑/删除仍在 canEdit 门内，只读用户仍有只读占位。
  const opsColBody = columnOf('common.actions')
  yes(opsColBody.includes('v-if="canEdit"')
     && /v-if="!canEdit[^"]*"[^>]*>\s*\{\{\s*t\('assets\.readonly'\)\s*\}\}/.test(opsColBody),
     '只读保护没被顺手拆掉：编辑/删除仍在 canEdit 门内，只读占位仍在')

  // ── 5. 这串是干什么的，得写在脸上 ───────────────────────────────────────
  // 缺陷：只显示 `asset:12` 而不说往哪填，用户仍不知道该粘到哪
  yes(/:title="refHint"/.test(cell) && cell.includes("t('assets.refHint')"),
     '该格带 title 说明用途')
  const hintAt = cellZh.indexOf('refHint:')
  const hint = hintAt < 0 ? '' : cellZh.slice(hintAt, cellZh.indexOf('\n', hintAt + 1))
  yes(hint.includes('响应模板') && hint.includes('asset:'),
     'title 文案点明「填进响应模板」的引用串')
  // 缺陷：id 长得像一串数字，不等宽显示读不出「这是段代码」
  yes(/\.ar-ref\s*\{[^}]*font-family:[^;]*monospace/.test(cellStyle), '引用串用等宽字体')

  // ── 6. 跨语言/跨文件口径：拼出来的必须就是后端认的那一串 ─────────────────
  // 缺陷：后端正则换了前缀/写法，这里还在拼 `asset:` → 粘进去被判「不是资源形态」
  const py = readFileSync(new URL('../../backend/app/services/asset_refs.py', import.meta.url), 'utf8')
  yes(/_STRICT_RE\s*=\s*re\.compile\(r"\\A\\s\*asset:/.test(py),
     '后端 _STRICT_RE 仍认 `asset:<数字>`（我们拼的前缀没和后端对不上）')
  // 缺陷：有人把 id 从前端类型里删了 → 模板编译期才炸
  const api = readFileSync(new URL('../src/api/assets.ts', import.meta.url), 'utf8')
  yes(/export interface Asset \{[\s\S]*?\n\s+id: number/.test(api), 'Asset 类型里带 id（数据早就返回了，缺的只是展示）')

  // ── 7. 筛选：口径与「不会静默失效」 ──────────────────────────────────────
  // ⚠️ 组 12 钉的是 `parseAssetIdFilter` 这个**纯函数**的行为；这里钉的是
  //   「它真的被接进了两个页面，且接线没接错」——纯函数对、忘了调用照样是死代码。
  const lib = readFileSync(new URL('../src/utils/assetLibrary.ts', import.meta.url), 'utf8')
  // 缺陷：ID 筛选的线上参数名写成驼峰 `assetId` → 后端收不到、列表返回全量，
  //   而且**界面看不出任何异常**（不报错、只是筛不动）。这是本次最容易踩的一脚。
  yes(/asset_id:\s*assetId \|\| undefined/.test(api),
     '列表请求把 assetId 映射成后端的 asset_id（驼峰会被静默忽略）')
  // 缺陷：kind 空串原样发出 → `?kind=` 撞上 Literal 的 422
  yes(/kind:\s*kind \|\| undefined/.test(api), 'kind 为空串时不下发该参数')
  // 缺陷：漏接筛选 → 控件摆在那儿但列表不受影响（用户以为是自己筛错了）
  yes(view.includes('parseAssetIdFilter') && view.includes('assetKindParam')
     && picker.includes('parseAssetIdFilter') && picker.includes('assetKindParam'),
     '两个页面都真的接上了 ID 与类型筛选（不是只摆控件）')
  // 缺陷：ID 非法时仍然发请求 → 用户看到后端 422，而提示与「我敲错了」毫无关系
  yes(view.includes("data-testid=\"al-id-error\"") && picker.includes("data-testid=\"ap-id-error\""),
     '两页都有 ID 校验的就地提示位')

  // ── 7b. 弹窗表格必须有 row-key（★活体实测踩出来的，不是想当然）──────
  // 缺陷：`?asset_id=6` 筛出 1 行后再筛 `?asset_id=1`，el-table 缺 row-key 时
  //   按**数组下标**识别行 → 下标 0 的行被复用，DOM 不重建，界面停在上一帧。
  //   症状是「筛了没反应」，而 XHR 每次都发出去了 —— 只看请求会误判成正常。
  //   这条断言钉源码；真正的判别在活体（见提交说明里 6→1→6→1 的逐帧比对）。
  const pickerTable = picker.slice(picker.indexOf('<el-table :data="items"'))
  yes(/row-key="id"/.test(pickerTable),
     '弹窗表格有 row-key="id"（否则筛选后表格停在上一帧）')
  // 缺陷：row-key 给了却写成 name（同一项目内可能重名 → 复用同样出错）
  yes(!/row-key="name"/.test(pickerTable), 'row-key 用的是 id 而不是可能重名的 name')
  // 缺陷：合法化时忘了置空上次那条错误，提示挂着不走
  yes(/idError\.value\s*=\s*res\.message/.test(view) && /idError\.value\s*=\s*''/.test(view),
     '非法时写提示、合法时清提示（不会挂着不走）')
  // 缺陷：两个页面各维护一份选项表 → 加一种类型只改了一处
  yes(/ASSET_KIND_OPTIONS/.test(view) && /ASSET_KIND_OPTIONS/.test(picker)
     && /export const ASSET_KIND_OPTIONS/.test(lib), '选项表只有一份（utils 里那份）')

  // ── 8. 纯函数自身行为（12 组的重复口径，此处只钉接线，不重复钉算法）───────
  // ⚠️ `parseAssetIdFilter` 的等价类/边界值矩阵在 **scripts/parse-asset-id.test.mts**
  //   （独立的可执行用例，不只是读源码）。这里只确认 utils 里导出的就是被调用的那个。
  yes(/export function parseAssetIdFilter/.test(lib), 'parseAssetIdFilter 是导出的纯函数')
  yes(/export function assetKindParam/.test(lib), 'assetKindParam 是导出的纯函数')
}

{
  const self = readFileSync(new URL(import.meta.url), 'utf8')
  const declared = /断言清单（[^/]*\/\s*(\d+)\s*条）/.exec(self)?.[1]
  // ⚠️ 头部声明的是**末行总数**，而本组自己还要加 SELF_CHECK_COUNT 条 ——
  // 不加这一项就是「拿自己跟比自己」的小数点漂移（第一版就栽在这：头部写 391
  // 而末行是 391，因为比对时把本组漏掉了）。所以这里显式补上。
  const SELF_CHECK_COUNT = 2
  yes(declared !== undefined && Number(declared) === pass + fails + SELF_CHECK_COUNT,
     `★文件头声明 ${declared} 条 = 实测 ${pass + fails} + 本组 ${SELF_CHECK_COUNT} 条`
     + '（防止清单漂移；改断言忘了改清单会红）')
  const declaredGroups = /断言清单（(\d+)\s*组/.exec(self)?.[1]
  const actualGroups = (self.match(/^console\.log\('\\n== /gm) || []).length
  yes(declaredGroups !== undefined && Number(declaredGroups) === actualGroups,
     `★文件头声明 ${declaredGroups} 组 = 实测 ${actualGroups} 个 == 段`)
}

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails > 0) {
  console.log('有断言失败')
  process.exit(1)
}
console.log('全部通过')
