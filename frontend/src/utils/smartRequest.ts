/**
 * 「试一试」智能预填。
 *
 * 打开试一试时自动带上命中该模板所必需的请求信息，减少用户手填：
 * 请求方式 / 请求地址：来自所属 API（apiMethod / apiPath）
 * headers / query：从 match_headers / match_query 的可还原条件回填
 * （equalTo/contains 直接取值；matches 仅还原 ^\d+$ 这类简单形态）
 * body：两层合成
 * 1. match_body 条件（命中必要条件，最准）：按 dot-path 生成嵌套结构，
 * 值做类型还原（"true"→true、"3"→3，字符串化比较语义下都能命中）
 * 2. 模板扫描 request.body.* 引用补缺：default(request.body.num, 3)
 * 优先取默认值字面量；其余按字段名启发式（num/count→3、page→1、
 * size/limit→10、id→"1"、name/user→"demo"，repeat 上下文→[1,2,3]）
 *
 * 合并策略：只补缺不覆盖——用户已填的 header/query/body 键保持不动。
 */
import type { RequestCtx } from '@/api/template'

export interface SmartFillInput {
  apiMethod?: string
  apiPath?: string
  matchHeaders?: Record<string, unknown> | null
  matchQuery?: Record<string, unknown> | null
  matchBody?: Record<string, unknown> | null
  matchPathParams?: Record<string, unknown> | null
  template?: string | null
}

export interface SmartRequest {
  method: string
  path: string
  path_params: Record<string, string>
  headers: Record<string, string>
  query: Record<string, string>
  body: string
  /**
   * 正文格式三字段 + client_ip **必须原样带过**：父级整对象替换（onOpenTry /
   * refillTryCtx）若丢掉它们，form-data 的行与 urlencoded 的 body_rows 会消失，
   * 用户在试一试里手填的模拟 IP 也会被清空。
   */
  body_format?: RequestCtx['body_format']
  body_raw_type?: RequestCtx['body_raw_type']
  body_rows?: RequestCtx['body_rows']
  client_ip?: RequestCtx['client_ip']
}

interface MinimalCtx {
  method?: string
  path?: string
  path_params?: Record<string, string>
  headers?: Record<string, string>
  query?: Record<string, string>
  body?: string | null
  body_format?: RequestCtx['body_format']
  body_raw_type?: RequestCtx['body_raw_type']
  body_rows?: RequestCtx['body_rows']
  client_ip?: RequestCtx['client_ip']
}

/** 条件对象/字符串简写 → (operator, value)；不可还原返回 null */
function restoreCondition(cond: unknown): { op: string; value: string } | null {
  if (cond == null) return null
  if (typeof cond === 'string' || typeof cond === 'number' || typeof cond === 'boolean') {
    return { op: 'equalTo', value: String(cond) }
  }
  if (typeof cond === 'object') {
    const c = cond as Record<string, unknown>
    const op = typeof c.operator === 'string' ? c.operator : 'equalTo'
    const value = typeof c.value === 'string' ? c.value : ''
    return { op, value }
  }
  return null
}

/** 从匹配条件还原出一个可命中的请求值；无法还原返回 null */
function conditionToValue(cond: unknown): string | null {
  const r = restoreCondition(cond)
  if (!r) return null
  if (r.op === 'equalTo' || r.op === 'contains') return r.value
  // exists 只要求字段存在：给占位值即可命中
  if (r.op === 'exists') return 'value'
  // matches：仅还原最常见的 ^\d+$ 形态
  if (r.op === 'matches' && /^\^\\d\+\$$/.test(r.value)) return '123'
  return null
}

/** 匹配条件里的值是字符串，但 body 里还原成原生类型更容易命中且更符合直觉 */
export function typedValue(s: string): unknown {
  if (s === 'true') return true
  if (s === 'false') return false
  if (/^-?\d+(\.\d+)?$/.test(s)) return Number(s)
  return s
}

/** 把匹配条件的 body 路径（`jsonpath:$.a.b` / `$.a.b` / `a.b` / `$['a']`）归一成 dot-path */
export function normalizeMatchBodyPath(path: string): string {
  let clean = path.trim()
  if (clean.startsWith('jsonpath:')) clean = clean.slice('jsonpath:'.length).trim()
  if (clean.startsWith('$')) clean = clean.slice(1)
  clean = clean.replace(/^\$\./, '').replace(/^\./, '')
  clean = clean.replace(/\[\s*['"]([^'"]+)['"]\s*\]/g, '.$1')
  return clean.replace(/^\.+/, '')
}

const UNSAFE_DEEP_KEYS = new Set(['__proto__', 'constructor', 'prototype'])
const MAX_DEEP_ARRAY_INDEX = 64

/** dot-path（a.b[0].c）写值；沿途对象/数组自动创建 */
function setDeepPath(obj: Record<string, unknown>, path: string, value: unknown): void {
  const clean = normalizeMatchBodyPath(path)
  if (!clean) return
  const segs = clean.split('.')
  let cur: Record<string, unknown> | unknown[] = obj
  for (let i = 0; i < segs.length; i++) {
    const seg = segs[i]
    const isLast = i === segs.length - 1
    const m = seg.match(/^(\w+)\[(\d+)\]$/)
    if (m) {
      const key = m[1]
      const idx = Number(m[2])
      if (UNSAFE_DEEP_KEYS.has(key) || !Number.isInteger(idx) || idx < 0 || idx > MAX_DEEP_ARRAY_INDEX) return
      const host = cur as Record<string, unknown>
      if (!Object.prototype.hasOwnProperty.call(host, key) || !Array.isArray(host[key])) host[key] = []
      const arr = host[key] as unknown[]
      while (arr.length <= idx) arr.push(null)
      if (isLast) { arr[idx] = value; return }
      if (arr[idx] == null || typeof arr[idx] !== 'object') arr[idx] = {}
      cur = arr[idx] as Record<string, unknown>
      continue
    }
    if (UNSAFE_DEEP_KEYS.has(seg)) return
    const host = cur as Record<string, unknown>
    if (isLast) { host[seg] = value; return }
    if (!Object.prototype.hasOwnProperty.call(host, seg) || host[seg] == null || typeof host[seg] !== 'object') {
      host[seg] = {}
    }
    cur = host[seg] as Record<string, unknown>
  }
}

/** 字段名启发式：猜一个"像那么回事"的值 */
function guessByName(field: string): unknown {
  const name = field.split('.').pop() || field
  if (/(^|_)(page)(\b|_)/i.test(name)) return 1
  if (/(num|count|total|qty|quantity|age)$/i.test(name)) return 3
  if (/(size|limit)$/i.test(name)) return 10
  if (/id$/i.test(name)) return '1'
  if (/^(name|user|account|username)$/i.test(name)) return 'demo'
  if (/^(vip|enabled|active|flag|is_\w+)$/i.test(name)) return true
  return 'value'
}

/** 从模板扫描 request.body.* / req.body.* 引用 → {path: 建议值}（default 默认值优先） */
export function scanTemplateBodyRefs(template: string): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  if (!template) return out
  // 1) default(request.body.PATH, LITERAL)：默认值是最准的建议
  const defRe =
    /default\(\s*(?:request|req)\.body\.([A-Za-z_]\w*(?:\.\w+|\[\d+\])*)\s*,\s*(?:"([^"]*)"|'([^']*)'|(-?\d+(?:\.\d+)?)|(true|false))\s*\)/g
  for (const m of template.matchAll(defRe)) {
    const path = m[1]
    out[path] = m[4] !== undefined ? Number(m[4]) : m[5] !== undefined ? m[5] === 'true' : (m[2] ?? m[3] ?? '')
  }
  // 2) 其余 request.body.PATH / req.body.PATH 引用：repeat 上下文优先判断，再按字段名猜
  const refRe = /(?:request|req)\.body\.([A-Za-z_]\w*(?:\.\w+|\[\d+\])*)/g
  for (const m of template.matchAll(refRe)) {
    const path = m[1]
    if (path in out) continue
    const esc = path.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
    // repeat(X, as='it') → X 是数组；repeat(X) → X 是重复次数（数字）
    if (new RegExp(`repeat\\s*\\(\\s*(?:request|req)\\.body\\.${esc}\\s*,`).test(template)) {
      out[path] = [1, 2, 3]
    } else if (new RegExp(`repeat\\s*\\(\\s*(?:request|req)\\.body\\.${esc}\\s*\\)`).test(template)) {
      out[path] = 3
    } else {
      out[path] = guessByName(path)
    }
  }
  return out
}

function literalFromGroups(
  strD: string | undefined,
  strS: string | undefined,
  num: string | undefined,
  bool: string | undefined,
): unknown {
  if (num !== undefined) return Number(num)
  if (bool !== undefined) return bool === 'true'
  return strD ?? strS ?? ''
}

/** 从模板扫描 request.query.* 引用（default 默认值优先） */
export function scanTemplateQueryRefs(template: string): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  if (!template) return out
  const defRe =
    /default\(\s*(?:request|req)\.query(?:\.([A-Za-z_]\w*)|\[\s*['"]([^'"]+)['"]\s*\])\s*,\s*(?:"([^"]*)"|'([^']*)'|(-?\d+(?:\.\d+)?)|(true|false))\s*\)/g
  for (const m of template.matchAll(defRe)) {
    const key = m[1] ?? m[2]
    out[key] = literalFromGroups(m[3], m[4], m[5], m[6])
  }
  const refRe = /(?:request|req)\.query(?:\.([A-Za-z_]\w*)|\[\s*['"]([^'"]+)['"]\s*\])/g
  for (const m of template.matchAll(refRe)) {
    const key = m[1] ?? m[2]
    if (key in out) continue
    out[key] = guessByName(key)
  }
  return out
}

/** 从模板扫描 request.headers.* / request.metadata.* 引用（default 默认值优先） */
export function scanTemplateHeaderRefs(template: string): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  if (!template) return out
  const defRe =
    /default\(\s*(?:request|req)\.(?:headers|metadata)(?:\.([A-Za-z_][\w-]*)|\[\s*['"]([^'"]+)['"]\s*\])\s*,\s*(?:"([^"]*)"|'([^']*)'|(-?\d+(?:\.\d+)?)|(true|false))\s*\)/g
  for (const m of template.matchAll(defRe)) {
    const key = m[1] ?? m[2]
    out[key] = literalFromGroups(m[3], m[4], m[5], m[6])
  }
  const refRe = /(?:request|req)\.(?:headers|metadata)(?:\.([A-Za-z_][\w-]*)|\[\s*['"]([^'"]+)['"]\s*\])/g
  for (const m of template.matchAll(refRe)) {
    const key = m[1] ?? m[2]
    if (key in out) continue
    out[key] = guessByName(key)
  }
  return out
}

/** 根据 API 信息 + 匹配条件 + 模板引用构造"建议请求" */
export function buildSmartRequest(input: SmartFillInput): SmartRequest {
  const method = (input.apiMethod || 'GET').toUpperCase()
  const path = input.apiPath || '/'
  // path_params：/orders/{id} → {id: '1'} 占位，match_path_params 条件优先覆盖
  const path_params: Record<string, string> = {}
  for (const m of path.matchAll(/\{(\w+)\}/g)) path_params[m[1]] = '1'
  for (const [k, cond] of Object.entries(input.matchPathParams || {})) {
    const v = conditionToValue(cond)
    if (v !== null) path_params[k] = v
  }

  const headers: Record<string, string> = {}
  for (const [k, cond] of Object.entries(input.matchHeaders || {})) {
    const v = conditionToValue(cond)
    if (v !== null) headers[k] = v
  }
  const query: Record<string, string> = {}
  for (const [k, cond] of Object.entries(input.matchQuery || {})) {
    const v = conditionToValue(cond)
    if (v !== null) query[k] = v
  }
  // 模板引用补缺：如 gRPC `${request.metadata['x-caller']}`、WS/SSE `${request.query.user}`
  const headerKeys = new Set(Object.keys(headers).map((k) => k.toLowerCase()))
  for (const [k, v] of Object.entries(scanTemplateHeaderRefs(input.template || ''))) {
    if (!headerKeys.has(k.toLowerCase())) {
      headers[k] = String(v)
      headerKeys.add(k.toLowerCase())
    }
  }
  for (const [k, v] of Object.entries(scanTemplateQueryRefs(input.template || ''))) {
    if (!(k in query)) query[k] = String(v)
  }

  // body：match_body（命中必要条件）优先，模板引用补缺
  const bodyObj: Record<string, unknown> = {}
  for (const [k, cond] of Object.entries(input.matchBody || {})) {
    const r = restoreCondition(cond)
    if (!r) continue
    const normalized = normalizeMatchBodyPath(k)
    // GraphQL variables 条件按原字符串还原（如 id="42" 不能被 typedValue 变成数字 42，
    // 否则与 match_body 里的字符串条件严格比较不上）
    const matchedValue = /^variables\./.test(normalized) ? r.value : typedValue(r.value)
    if (r.op === 'equalTo' || r.op === 'contains') setDeepPath(bodyObj, k, matchedValue)
    else if (r.op === 'exists') setDeepPath(bodyObj, k, 'value')
  }
  const existing = new Set(flattenKeys(bodyObj))
  for (const [k, v] of Object.entries(scanTemplateBodyRefs(input.template || ''))) {
    if (!existing.has(k)) setDeepPath(bodyObj, k, v)
  }
  // 条件/引用都为空时不强行生成 body（GET 场景保持空）
  const bodyStr = Object.keys(bodyObj).length ? JSON.stringify(bodyObj, null, 2) : ''

  return { method, path, path_params, headers, query, body: bodyStr }
}

/** 收集对象里已存在的顶层→嵌套路径（用于补缺判断） */
function flattenKeys(obj: Record<string, unknown>, prefix = ''): string[] {
  const out: string[] = []
  for (const [k, v] of Object.entries(obj)) {
    const p = prefix ? `${prefix}.${k}` : k
    out.push(p)
    if (v && typeof v === 'object' && !Array.isArray(v)) out.push(...flattenKeys(v as Record<string, unknown>, p))
  }
  return out
}

/**
 * 把建议合并进当前模拟上下文：只补缺不覆盖。
 * - method/path：总是对齐 API 真实值
 * - headers/query/path_params：已有 key 不动
 * - body：空 → 直接用建议；合法 JSON → 深合并补缺；其它（用户手写的
 *   非 JSON 文本）→ 不动
 */
export function smartFillCtx(current: MinimalCtx, input: SmartFillInput): SmartRequest {
  const smart = buildSmartRequest(input)
  const headers = { ...smart.headers, ...(current.headers || {}) }
  const query = { ...smart.query, ...(current.query || {}) }
  const path_params = { ...smart.path_params, ...(current.path_params || {}) }

  let body = smart.body
  const curBody = (current.body || '').trim()
  if (curBody && smart.body) {
    try {
      const cur = JSON.parse(curBody) as Record<string, unknown>
      const sug = JSON.parse(smart.body) as Record<string, unknown>
      if (cur && typeof cur === 'object' && !Array.isArray(cur)
        && sug && typeof sug === 'object' && !Array.isArray(sug)) {
        body = JSON.stringify(deepFill(cur, sug), null, 2)
      } else {
        body = curBody // 数组/标量 body：尊重用户现状
      }
    } catch {
      body = curBody // 非 JSON：不动
    }
  } else if (curBody) {
    body = curBody
  }

  return {
    method: smart.method,
    path: smart.path || current.path || '/',
    path_params,
    headers,
    query,
    body,
    body_format: current.body_format,
    body_raw_type: current.body_raw_type,
    body_rows: (current.body_rows ?? []).map((r) => ({ ...r })),
    // 与 cloneRequestCtx 同口径：缺省空串，不用 null（后端契约两者都收，
    // 但 UI 的 v-model 是 string）。
    client_ip: current.client_ip ?? '',
  }
}

/** 深合并：sug 里的新 key 补进 cur，已有 key（含嵌套）保留 cur 值 */
function deepFill(cur: Record<string, unknown>, sug: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = { ...cur }
  for (const [k, v] of Object.entries(sug)) {
    if (!(k in out)) { out[k] = v; continue }
    const cv = out[k]
    if (cv && typeof cv === 'object' && !Array.isArray(cv) && v && typeof v === 'object' && !Array.isArray(v)) {
      out[k] = deepFill(cv as Record<string, unknown>, v as Record<string, unknown>)
    }
  }
  return out
}
