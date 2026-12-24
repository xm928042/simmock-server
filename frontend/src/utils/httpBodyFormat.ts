/**
 * 接口请求正文格式（0047）与 Params 页签的纯函数。
 *
 * 为什么单拆一个文件：这些逻辑全是「字符串 ↔ 结构」的换算，没有一行需要 DOM 或
 * 组件状态。抽成纯函数才能被 `scripts/http-body-format.test.mts` 直接单测 ——
 * 仓库没有 jsdom / SFC 编译链，混在 .vue 里的逻辑等于没有测试。
 *
 * 三条容易错的边界，函数注释里各自钉住：
 *   ① URL 查询串与键值表的**双向**同步（改表改 URL、改 URL 改表，且不能互相覆盖）
 *   ② Content-Type 的自动读写（用户手写的 JSON 可能不合法，此时不许动他的文本）
 *   ③ 存量行的格式推导（新列为 NULL 时必须按改造前的形态呈现）
 */

/** 正文格式。与后端 schemas/bank.py 的取值域逐字一致。 */
export type BodyFormat = 'none' | 'urlencoded' | 'raw' | 'form_data'

/** raw 的子类型。NULL（存量行）按 json 呈现。 */
export type RawType = 'json' | 'text' | 'xml'

/** 一行键值对。urlencoded / form-data 共用；form-data 才看 type 与 assetId。 */
export interface BodyFormRow {
  key: string
  value: string
  /** 停用的行不进请求，但留在表里（行级启用勾选语义） */
  enabled: boolean
  type?: 'text' | 'file'
  assetId?: string | null
  /** 选中资产的名字，只用于回显；不必回库（后端只要 id） */
  assetName?: string | null
}

/**
 * 后端行的**线格式**：snake_case，与 ``schemas/bank.py`` 的 ``HttpFormRow`` 逐字段对齐。
 *
 * 为什么UI 态用 camelCase 而线格式用 snake_case：表单里读写的是 ``assetId``（TS 惯例），
 * 而 API 收发的是 ``asset_id``（后端 pydantic 字段名）。两份形状之间必须有**显式**的
 * 转换函数 —— 悄悄共用一份是「读回来取不到值」那类静默 bug 的成因。
 */
export interface BodyFormRowWire {
  key: string
  value: string
  enabled: boolean
  type?: 'text' | 'file'
  asset_id?: string | null
}

/** 线格式 → 表单行（读回时用）。缺省值兜住脏数据：enabled 缺失算启用，type 缺失算文本。 */
export function wireToRow(r: BodyFormRowWire): BodyFormRow {
  return {
    key: r.key ?? '',
    value: r.value ?? '',
    enabled: r.enabled !== false,
    type: r.type === 'file' ? 'file' : 'text',
    assetId: r.asset_id ?? null,
    assetName: null,
  }
}

/** 表单行 → 线格式（保存/试运行前用）。 */
export function rowToWire(r: BodyFormRow): BodyFormRowWire {
  return {
    key: r.key,
    value: r.value,
    enabled: r.enabled,
    type: r.type === 'file' ? 'file' : 'text',
    asset_id: r.assetId ?? null,
  }
}

/**
 * Headers 页签徽标用的**条目数**：解析 JSON 后数键的个数。
 *
 * 为什么不能数行数：Headers 是手写 JSON，美化之后**一个**头也占 4 行
 * （`{` / `"K": "V"` / `}`）。实测徽标显示 3 而用户只配了 1 个头 —— 徽标要么
 * 让人以为漏配了，要么以为多配了，两种都不如不给。`Headers (8)` 徽标
 * 数的也是条目，不是行。
 *
 * 解析不了（半截 JSON、用户正在输入）返回 null：调用方据此**不显示徽标**，
 * 而不是显示一个错的数。
 */
export function countHeaderKeys(headersText: string): number | null {
  const src = (headersText || '').trim()
  if (!src) return 0
  try {
    const obj = JSON.parse(src)
    if (!obj || typeof obj !== 'object' || Array.isArray(obj)) return null
    return Object.keys(obj).length
  } catch {
    return null
  }
}

/**
 * 响应头条目是否生效：KvEditor 存两种形态——字符串值，或 { value, enabled }。
 * enabled === false = 「未勾选：该响应头不下发（仍会保存）」，与后端一致。
 */
export function headerEntryEnabled(v: unknown): boolean {
  return !(v !== null && typeof v === 'object' && (v as Record<string, unknown>).enabled === false)
}

/** 响应头徽标数：只数会随响应下发的条目（与 Params 的「启用行数」同口径）。 */
export function countEnabledHeaders(headers: Record<string, unknown> | null | undefined): number {
  return Object.entries(headers || {}).filter(([, v]) => headerEntryEnabled(v)).length
}

/** Params 页签的一行（就是没有 type/assetId 的 BodyFormRow）。 */
export type ParamRow = BodyFormRow

export const BODY_FORMATS: { value: BodyFormat; label: string }[] = [
  { value: 'none', label: 'none' },
  { value: 'form_data', label: 'form-data' },
  { value: 'urlencoded', label: 'x-www-form-urlencoded' },
  { value: 'raw', label: 'raw' },
]

export const RAW_TYPES: { value: RawType; label: string }[] = [
  { value: 'json', label: 'JSON' },
  { value: 'text', label: 'Text' },
  { value: 'xml', label: 'XML' },
]

/** raw 子类型 → Content-Type。执行端也会补（权威在服务端），这里为了界面一致。 */
export const CONTENT_TYPE_BY_RAW: Record<RawType, string> = {
  json: 'application/json',
  text: 'text/plain',
  xml: 'application/xml',
}

/** 格式 → 它发出的 Content-Type。form-data 的 boundary 由执行端生成，这里不出具体值。 */
export function contentTypeOfFormat(
  format: BodyFormat | null | undefined,
  rawType: RawType | null | undefined,
): string | null {
  switch (format) {
    case 'raw':
      return CONTENT_TYPE_BY_RAW[rawType ?? 'json']
    case 'urlencoded':
      return 'application/x-www-form-urlencoded'
    case 'form_data':
      return null // multipart + boundary，执行端生成
    default:
      return null
  }
}

/* ------------------------------------------------------------------ *
 * Params ↔ URL 双向同步
 * ------------------------------------------------------------------ */

/** 把 URL 拆成 base / query / fragment。query 不含 '?'，fragment 不含 '#'。 */
export function splitUrl(url: string): { base: string; query: string; fragment: string } {
  const u = url ?? ''
  const hashAt = u.indexOf('#')
  const fragment = hashAt >= 0 ? u.slice(hashAt + 1) : ''
  const beforeHash = hashAt >= 0 ? u.slice(0, hashAt) : u
  const qAt = beforeHash.indexOf('?')
  if (qAt < 0) return { base: beforeHash, query: '', fragment }
  return { base: beforeHash.slice(0, qAt), query: beforeHash.slice(qAt + 1), fragment }
}

/** 从 URL 解析出查询串键值对。**保留同键多值**（`?tag=a&tag=b` 是两行）。 */
export function queryPairsFromUrl(url: string): { key: string; value: string }[] {
  const { query } = splitUrl(url)
  if (!query) return []
  const out: { key: string; value: string }[] = []
  for (const seg of query.split('&')) {
    if (!seg) continue
    const eq = seg.indexOf('=')
    const rawKey = eq >= 0 ? seg.slice(0, eq) : seg
    const rawVal = eq >= 0 ? seg.slice(eq + 1) : ''
    out.push({ key: safeDecode(rawKey), value: safeDecode(rawVal) })
  }
  return out
}

function safeDecode(s: string): string {
  try { return decodeURIComponent(s.replace(/\+/g, ' ')) }
  catch { return s } // 非法百分号编码：原样留着，别把用户输入吞了
}

function safeEncode(s: string): string {
  try { return encodeURIComponent(s) }
  catch { return s }
}

/** 行 → URL。只保留 enabled 的行；空 key 的行跳过（`?=v` 没有意义）。 */
export function applyQueryRows(url: string, rows: ParamRow[]): string {
  const { base, fragment } = splitUrl(url)
  const qs = rows
    .filter((r) => r.enabled && r.key !== '')
    .map((r) => `${safeEncode(r.key)}=${safeEncode(r.value)}`)
    .join('&')
  return base + (qs ? `?${qs}` : '') + (fragment ? `#${fragment}` : '')
}

/**
 * 改完 URL 之后，把新解析出的行与旧行合并。
 *
 * 为什么需要合并而不是直接替换：URL 里**没有**停用的行（它们不出现在 URL 里），
 * 直接替换会把用户刚取消勾选的那一行连同它的 Key/Value 一起丢掉 —— 他想改个值
 * 再勾回来的时候得重新打一遍。
 *
 * 合并规则：按 key 保留旧行的停用态；旧行里 key 已不在 URL 中的，丢弃（用户从
 * URL 删掉它就该消失）；URL 里新出现的 key，补一行启用的。
 */
export function mergeQueryRows(prev: ParamRow[], next: { key: string; value: string }[]): ParamRow[] {
  // 按**顺序消费**旧行，不是「每个新行都去找第一个同键旧行」：后者在
  // `?a=1&a=2` 这种同键多值下会让两行都继承第一行的停用态，而它们在表里本是
  // 各自独立的行。
  const pool = prev.slice()
  const out: ParamRow[] = next.map((p) => {
    const idx = pool.findIndex((r) => r.key === p.key)
    if (idx < 0) return { key: p.key, value: p.value, enabled: true }
    const [match] = pool.splice(idx, 1)
    return { key: p.key, value: p.value, enabled: match.enabled }
  })
  // 改个值再勾回来时得重新打一遍）；启用的丢弃 —— 它的 key 已不在 URL 里，
  // 用户从 URL 删掉它就该消失。
  for (const r of pool) {
    if (!r.enabled) out.push({ ...r })
  }
  return out
}

/**
 * 「试一试」的 RequestCtx → 查询参数行。
 *
 * 字典是真相（后端 preview / match-test 消费的都是它），路径里手写的查询串只作
 * 兜底：正常路径下粘贴导入已经把查询摘进 query（utils/importRequest.ts:118），
 * 两者不会同时有值；真同时有时以字典为准，不重复出行。
 */
export function queryRowsFromCtx(ctx: {
  query?: Record<string, any> | null
  path?: string | null
}): BodyFormRow[] {
  const rows: BodyFormRow[] = []
  const seen = new Set<string>()
  for (const [k, v] of Object.entries(ctx.query || {})) {
    if (!k) continue
    seen.add(k)
    rows.push({ key: k, value: v == null ? '' : String(v), enabled: true })
  }
  for (const p of queryPairsFromUrl(ctx.path || '')) {
    // 只按**字典里已有的键**去重，路径对之间不去重：`?a=1&a=2` 在 URL 里就是两个
    // 值，表里也必须是两行（字典不可能有重复键，所以只有字典需要这个 seen）。
    if (!p.key || seen.has(p.key)) continue
    rows.push({ key: p.key, value: p.value, enabled: true })
  }
  return rows
}

/** 行 → 字典。停用的行与空 key 都不进（「关掉的参数不发，但留在表里」）。 */
export function queryDictFromRows(rows: BodyFormRow[]): Record<string, string> {
  const out: Record<string, string> = {}
  for (const r of rows) {
    if (!r.enabled || r.key === '') continue
    out[r.key] = r.value
  }
  return out
}

/* ------------------------------------------------------------------ *
 * urlencoded 预览
 * ------------------------------------------------------------------ */

/** 序列化成将存入 http_body 的那串（停用行不计）。 */
export function serializeUrlencoded(rows: BodyFormRow[]): string {
  return rows
    .filter((r) => r.enabled && r.key !== '')
    .map((r) => `${safeEncode(r.key)}=${safeEncode(r.value)}`)
    .join('&')
}

/* ------------------------------------------------------------------ *
 * Content-Type 自动同步
 * ------------------------------------------------------------------ */

export interface CtSyncResult {
  /** 改之后的 Headers JSON 文本 */
  text: string
  /** false = 用户那段不是合法 JSON，**没有动他的文本** */
  ok: boolean
}

/**
 * 在 Headers JSON 文本里设/删 Content-Type 键。
 *
 * 为什么不直接改对象：编辑器里那一栏是**文本**（用户手写 JSON），我们只有文本。
 * 解析失败时**原样返回、ok=false** —— 绝不把他半截的 JSON 覆盖掉，那比不同步糟得多。
 *
 * ct 为 null 表示删除该键（none 格式：没有正文就不该有 Content-Type）。
 * 大小写不敏感地找：用户可能写 `content-type`。
 */
export function setContentTypeHeader(headersText: string, ct: string | null): CtSyncResult {
  const src = headersText ?? ''
  if (!src.trim()) {
    // 空文本：直接造一个只含 Content-Type 的对象（null 时保持空）
    if (!ct) return { text: '', ok: true }
    return { text: JSON.stringify({ 'Content-Type': ct }, null, 2), ok: true }
  }
  let obj: unknown
  try { obj = JSON.parse(src) } catch { return { text: src, ok: false } }
  if (!obj || typeof obj !== 'object' || Array.isArray(obj)) return { text: src, ok: false }
  const rec = obj as Record<string, unknown>
  for (const k of Object.keys(rec)) {
    if (k.toLowerCase() === 'content-type') delete rec[k]
  }
  if (ct) rec['Content-Type'] = ct
  return { text: JSON.stringify(rec, null, 2), ok: true }
}

/** Common HTTP request header names for static autocomplete presets. */
export const COMMON_REQUEST_HEADER_NAMES: readonly string[] = [
  'Accept',
  'Accept-Encoding',
  'Accept-Language',
  'Authorization',
  'Cache-Control',
  'Connection',
  'Content-Type',
  'Cookie',
  'Host',
  'If-Match',
  'If-Modified-Since',
  'If-None-Match',
  'Origin',
  'Pragma',
  'Referer',
  'User-Agent',
  'X-API-Key',
  'X-Auth-Token',
  'X-Correlation-Id',
  'X-CSRF-Token',
  'X-Forwarded-For',
  'X-Request-Id',
  'X-Requested-With',
  'X-Trace-Id',
]

/** Common HTTP response header names for static autocomplete presets. */
export const COMMON_RESPONSE_HEADER_NAMES: readonly string[] = [
  'Content-Type',
  'Content-Length',
  'Content-Disposition',
  'Content-Encoding',
  'Accept-Ranges',
  'Content-Range',
  'Cache-Control',
  'ETag',
  'Last-Modified',
  'Expires',
  'Vary',
  'Set-Cookie',
  'Access-Control-Allow-Origin',
  'Access-Control-Allow-Methods',
  'Access-Control-Allow-Headers',
  'Access-Control-Allow-Credentials',
  'Access-Control-Expose-Headers',
  'Access-Control-Max-Age',
  'X-Accel-Buffering',
  'Sec-WebSocket-Protocol',
  'X-RateLimit-Limit',
  'X-RateLimit-Remaining',
  'X-RateLimit-Reset',
  'X-Content-Type-Options',
  'X-Request-Id',
  'X-Trace-Id',
  'Location',
  'Retry-After',
  'WWW-Authenticate',
]

const HEADER_VALUE_PRESETS: Record<string, string[]> = {
  'content-type': [
    'application/json',
    'application/json; charset=utf-8',
    'application/x-www-form-urlencoded',
    'multipart/form-data',
    'text/plain; charset=utf-8',
    'text/html; charset=utf-8',
    'application/xml',
    'text/event-stream',
    'application/octet-stream',
  ],
  accept: ['application/json', '*/*', 'text/event-stream', 'text/plain', 'application/xml'],
  authorization: ['Bearer ', 'Basic '],
  'cache-control': ['no-cache', 'no-store', 'max-age=0', 'max-age=3600', 'public, max-age=86400'],
  connection: ['keep-alive', 'close'],
  'x-content-type-options': ['nosniff'],
  'x-accel-buffering': ['no'],
  'access-control-allow-origin': ['*'],
}

export function getHeaderValueSuggestions(headerKey: string): string[] {
  const norm = (headerKey || '').trim().toLowerCase()
  return HEADER_VALUE_PRESETS[norm] ?? []
}

/** Parses a Headers JSON object string into ordered KV rows; returns `null` when invalid JSON. */
export function headerRowsFromText(headersText: string): BodyFormRow[] | null {
  const src = (headersText || '').trim()
  if (!src) return []
  try {
    const obj = JSON.parse(src)
    if (!obj || typeof obj !== 'object' || Array.isArray(obj)) return null
    return Object.entries(obj as Record<string, unknown>).map(([k, v]) => ({
      key: k,
      value: v === null || v === undefined ? '' : typeof v === 'string' ? v : JSON.stringify(v),
      enabled: true,
    }))
  } catch {
    return null
  }
}

/** Serializes enabled Header KV rows back into formatted JSON object text. */
export function headersTextFromRows(rows: BodyFormRow[]): string {
  const out: Record<string, string> = {}
  for (const r of rows) {
    if (!r.enabled) continue
    const k = r.key.trim()
    if (!k) continue
    out[k] = r.value
  }
  return Object.keys(out).length === 0 ? '' : JSON.stringify(out, null, 2)
}

/** 从 Headers JSON 文本里读出 Content-Type（读不出返回 null）。 */
export function readContentType(headersText: string): string | null {
  try {
    const obj = JSON.parse(headersText || '{}')
    if (!obj || typeof obj !== 'object' || Array.isArray(obj)) return null
    for (const [k, v] of Object.entries(obj as Record<string, unknown>)) {
      if (k.toLowerCase() === 'content-type' && typeof v === 'string') return v
    }
  } catch { /* 不是合法 JSON：调用方自己知道 */ }
  return null
}

/* ------------------------------------------------------------------ *
 * 存量行推导（新列为 NULL 时）
 * ------------------------------------------------------------------ */

export interface DerivedFormat {
  format: BodyFormat
  rawType: RawType
}

/**
 * 从一条操作推导它该用哪个格式呈现。
 *
 * 承重点：`http_body_format` 为 NULL 的存量行**必须**推导成 raw。0047 的安全红线
 * 就是「NULL = 改造前的唯一形态」，这里推导错就等于升级后每条存量接口请求操作
 * 的呈现（乃至今后保存下去的形态）都变。
 *
 * rawType 按 Content-Type 反推：application/json → json，text/* → text，
 * *xml → xml，认不出 → json（绝大多数存量正文是 JSON）。
 */
export function deriveBodyFormat(op: {
  http_body_format?: string | null
  http_raw_type?: string | null
  http_body?: string | null
  http_headers?: Record<string, string> | null
}): DerivedFormat {
  const fmt = (op.http_body_format ?? 'raw') as BodyFormat
  if (fmt !== 'raw') return { format: fmt, rawType: (op.http_raw_type ?? 'json') as RawType }
  const headers = op.http_headers ?? {}
  // 大小写不敏感地找 Content-Type：用户手写 JSON，键的大小写不保证
  let ct = ''
  for (const [k, v] of Object.entries(headers)) {
    if (k.toLowerCase() === 'content-type' && typeof v === 'string') { ct = v.toLowerCase(); break }
  }
  let rawType: RawType = 'json'
  if (ct.includes('json')) rawType = 'json'
  else if (ct.includes('xml')) rawType = 'xml'
  else if (ct.startsWith('text/')) rawType = 'text'
  return { format: 'raw', rawType: (op.http_raw_type ?? rawType) as RawType }
}

/** 这个格式下「有没有正文可发」——Body 页签上那个蓝点用它。 */
export function formatHasBody(
  format: BodyFormat,
  rows: BodyFormRow[],
  rawText: string,
): boolean {
  switch (format) {
    case 'none':
      return false
    case 'raw':
      return !!rawText && rawText.trim() !== ''
    case 'urlencoded':
    case 'form_data':
      return rows.some((r) => r.enabled && (r.key !== '' || r.type === 'file'))
  }
}
