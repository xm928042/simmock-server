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

export type SmartMatchType = 'exact' | 'template' | 'contains' | 'regex'

export interface SmartFillInput {
  apiMethod?: string
  apiPath?: string
  apiMatchType?: SmartMatchType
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

const TEMPLATE_PLACEHOLDER_RE = /\{([a-zA-Z_][a-zA-Z0-9_]*)\}/g
const QUANTIFIER_RE = /^\{(\d+)(?:,(\d*))?\}/
const LEADING_INLINE_FLAGS_RE = /^\(\?([imsx]+)\)/

function stripPathSuffix(path: string): string {
  const cuts = [path.indexOf('?'), path.indexOf('#')].filter((i) => i >= 0)
  return path.slice(0, cuts.length ? Math.min(...cuts) : path.length)
}

function ensureLeadingSlash(path: string): string {
  if (!path) return '/'
  return path.startsWith('/') ? path : '/' + path
}

/** 扫描到与 start 处 '(' 配对的 ')' 下标（尊重转义与字符类）；找不到返回 pattern.length */
function findMatchingParen(pattern: string, openIdx: number): number {
  let depth = 0
  let inClass = false
  for (let i = openIdx; i < pattern.length; i++) {
    const ch = pattern[i]
    if (ch === '\\') { i++; continue }
    if (inClass) {
      if (ch === ']') inClass = false
      continue
    }
    if (ch === '[') {
      inClass = true
      if (pattern[i + 1] === '^') i++
      if (pattern[i + 1] === ']') i++
      continue
    }
    if (ch === '(') depth++
    else if (ch === ')') {
      depth--
      if (depth === 0) return i
    }
  }
  return pattern.length
}

/** 扫描到字符类结束 ']' 下标；找不到返回 pattern.length */
function findClassEnd(pattern: string, openIdx: number): number {
  let i = openIdx + 1
  if (pattern[i] === '^') i++
  if (pattern[i] === ']') i++
  while (i < pattern.length) {
    if (pattern[i] === '\\') { i += 2; continue }
    if (pattern[i] === ']') return i
    i++
  }
  return pattern.length
}

export interface RegexSampleOptions {
  random?: boolean
  rng?: () => number
}

const RAND_DIGITS = '0123456789'
const RAND_LOWER = 'abcdefghijklmnopqrstuvwxyz'
const RAND_ALNUM = 'abcdefghijklmnopqrstuvwxyz0123456789'
const RAND_WORD = 'abcdefghijklmnopqrstuvwxyz0123456789_'
const RAND_NEG_POOL = 'abcdefghijklmnopqrstuvwxyz0123456789-_'

function randUnit(rng: () => number): number {
  const v = rng()
  if (!Number.isFinite(v)) return 0
  return Math.min(Math.max(v, 0), 0.999999999)
}

function randInt(rng: () => number, min: number, max: number): number {
  if (max <= min) return min
  return min + Math.floor(randUnit(rng) * (max - min + 1))
}

function pickFrom(pool: string, rng: () => number): string {
  return pool[Math.floor(randUnit(rng) * pool.length)] || 'a'
}

/** 按顶层 '|' 切分全部分支（尊重分组、字符类与转义） */
function splitRegexBranches(expr: string): string[] {
  const branches: string[] = []
  let start = 0
  let depth = 0
  let inClass = false
  for (let i = 0; i < expr.length; i++) {
    const ch = expr[i]
    if (ch === '\\') { i++; continue }
    if (inClass) {
      if (ch === ']') inClass = false
      continue
    }
    if (ch === '[') {
      inClass = true
      if (expr[i + 1] === '^') i++
      if (expr[i + 1] === ']') i++
      continue
    }
    if (ch === '(') depth++
    else if (ch === ')') depth = Math.max(0, depth - 1)
    else if (ch === '|' && depth === 0) {
      branches.push(expr.slice(start, i))
      start = i + 1
    }
  }
  branches.push(expr.slice(start))
  return branches
}

function shorthandSample(code: string, rng?: () => number): { sample: () => string; isDigit: boolean } {
  if (code === 'd') return { sample: () => (rng ? pickFrom(RAND_DIGITS, rng) : '1'), isDigit: true }
  if (code === 'w') return { sample: () => (rng ? pickFrom(RAND_WORD, rng) : 'a'), isDigit: false }
  if (code === 'D' || code === 'S') return { sample: () => (rng ? pickFrom(RAND_LOWER, rng) : 'a'), isDigit: false }
  if (code === 'W') return { sample: () => (rng ? pickFrom('-_', rng) : '-'), isDigit: false }
  if (code === 's') return { sample: () => ' ', isDigit: false }
  return { sample: () => code, isDigit: false }
}

/** 解析字符类 `[...]`，返回示例字符采样器及是否纯数字类 */
function sampleCharClass(body: string, rng?: () => number): { sample: () => string; isDigit: boolean } {
  let idx = 0
  const negated = body[idx] === '^'
  if (negated) idx++
  const ranges: Array<[number, number]> = []
  const chars = new Set<string>()
  const shorthands: string[] = []
  let sawDigit = false
  let sawNonDigit = false

  const readAtom = (): { ch: string; shorthand?: string } | null => {
    if (idx >= body.length) return null
    if (body[idx] === '\\' && idx + 1 < body.length) {
      const esc = body[idx + 1]
      idx += 2
      if ('dDwWsS'.includes(esc)) return { ch: '', shorthand: esc }
      return { ch: esc }
    }
    return { ch: body[idx++] }
  }

  while (idx < body.length) {
    const first = readAtom()
    if (!first) break
    if (first.shorthand) {
      shorthands.push(first.shorthand)
      if (first.shorthand === 'd') sawDigit = true
      else sawNonDigit = true
      continue
    }
    if (body[idx] === '-' && idx + 1 < body.length) {
      const save = idx
      idx++
      const second = readAtom()
      if (second && !second.shorthand) {
        const start = first.ch.charCodeAt(0)
        const end = second.ch.charCodeAt(0)
        ranges.push([Math.min(start, end), Math.max(start, end)])
        if (Math.min(start, end) >= 48 && Math.max(start, end) <= 57) sawDigit = true
        else sawNonDigit = true
        continue
      }
      idx = save
    }
    chars.add(first.ch)
    if (first.ch >= '0' && first.ch <= '9') sawDigit = true
    else sawNonDigit = true
  }

  if (negated) {
    const excludes = (c: string): boolean => {
      const code = c.charCodeAt(0)
      if (chars.has(c)) return true
      if (ranges.some(([s, e]) => code >= s && code <= e)) return true
      for (const sh of shorthands) {
        if (sh === 'd' && /\d/.test(c)) return true
        if (sh === 'w' && /\w/.test(c)) return true
        if (sh === 's' && /\s/.test(c)) return true
        if (sh === 'D' && !/\d/.test(c)) return true
        if (sh === 'W' && !/\w/.test(c)) return true
        if (sh === 'S' && !/\s/.test(c)) return true
      }
      return false
    }
    if (rng) {
      const allowed = Array.from(RAND_NEG_POOL).filter((c) => !excludes(c))
      const pool = allowed.length ? allowed.join('') : 'a'
      return { sample: () => pickFrom(pool, rng), isDigit: false }
    }
    for (const cand of ['a', '1', 'x', '_', '-']) {
      if (!excludes(cand)) return { sample: () => cand, isDigit: false }
    }
    return { sample: () => 'a', isDigit: false }
  }

  const isDigit = sawDigit && !sawNonDigit
  if (rng) {
    const poolChars = new Set<string>()
    for (const [s, e] of ranges) {
      const lo = Math.max(s, 33)
      const hi = Math.min(e, 126)
      const cap = Math.min(hi, lo + 63)
      for (let code = lo; code <= cap; code++) {
        poolChars.add(String.fromCharCode(code))
      }
    }
    for (const sh of shorthands) {
      const src = sh === 'd' ? RAND_DIGITS
        : sh === 'w' ? RAND_WORD
        : (sh === 'D' || sh === 'S') ? RAND_LOWER
        : sh === 'W' ? '-_'
        : sh === 's' ? ' '
        : sh
      for (const c of src) poolChars.add(c)
    }
    for (const c of chars) poolChars.add(c)
    const pool = Array.from(poolChars).join('') || 'a'
    return { sample: () => pickFrom(pool, rng), isDigit }
  }

  for (const [s, e] of ranges) {
    if (s <= 49 && e >= 49 && s >= 48 && e <= 57) return { sample: () => '1', isDigit }
    if (s <= 97 && e >= 97 && s >= 97 && e <= 122) return { sample: () => 'a', isDigit }
    if (s <= 65 && e >= 65 && s >= 65 && e <= 90) return { sample: () => 'A', isDigit }
    return { sample: () => String.fromCharCode(s), isDigit }
  }
  for (const sh of shorthands) return { ...shorthandSample(sh), isDigit }
  for (const c of chars) return { sample: () => c, isDigit }
  return { sample: () => 'a', isDigit: false }
}

/** 读取紧随原子后的量词（含惰性/占有修饰），返回应用后的文本 */
function applyQuantifier(
  pattern: string,
  pos: number,
  sampleAtom: () => string,
  meta: {
    isDigit?: boolean
    isDot?: boolean
    isSingleChar?: boolean
    isLiteralSlash?: boolean
    fromPathParam?: boolean
  },
  rng?: () => number,
): { text: string; nextPos: number } {
  if (pos >= pattern.length) return { text: sampleAtom(), nextPos: pos }
  const ch = pattern[pos]
  let kind: 'star' | 'plus' | 'opt' | 'brace' | null = null
  let minCount = 1
  let maxStr: string | undefined
  let end = pos

  if (ch === '*') { kind = 'star'; end = pos + 1 }
  else if (ch === '+') { kind = 'plus'; end = pos + 1 }
  else if (ch === '?') { kind = 'opt'; end = pos + 1 }
  else if (ch === '{') {
    const m = pattern.slice(pos).match(QUANTIFIER_RE)
    if (m) {
      kind = 'brace'
      minCount = Number(m[1])
      maxStr = m[2]
      end = pos + m[0].length
    }
  }

  if (!kind) return { text: sampleAtom(), nextPos: pos }
  if (end < pattern.length && (pattern[end] === '?' || pattern[end] === '+')) end++

  const repeatSample = (count: number): string => {
    let acc = ''
    for (let k = 0; k < count; k++) acc += sampleAtom()
    return acc
  }

  if (meta.fromPathParam) return { text: sampleAtom(), nextPos: end }
  if (!rng) {
    if (kind === 'opt') return { text: '', nextPos: end }
    if (kind === 'star') return { text: meta.isDot ? 'demo' : '', nextPos: end }
    if (kind === 'plus') return { text: meta.isDigit ? '123' : sampleAtom(), nextPos: end }
    return { text: repeatSample(Math.min(minCount, 32)), nextPos: end }
  }

  if (kind === 'opt') {
    if (meta.isLiteralSlash) return { text: '', nextPos: end }
    return { text: randUnit(rng) < 0.5 ? '' : sampleAtom(), nextPos: end }
  }
  if (kind === 'star') {
    if (meta.isDot) {
      const len = randInt(rng, 4, 6)
      let acc = ''
      for (let k = 0; k < len; k++) acc += pickFrom(RAND_ALNUM, rng)
      return { text: acc, nextPos: end }
    }
    return { text: repeatSample(randInt(rng, 0, 2)), nextPos: end }
  }
  if (kind === 'plus') {
    return { text: repeatSample(meta.isSingleChar ? randInt(rng, 3, 6) : 1), nextPos: end }
  }
  const safeMin = Math.min(minCount, 32)
  let count = safeMin
  if (maxStr === '') {
    count = randInt(rng, safeMin, Math.min(Math.max(safeMin + 3, 3), 32))
  } else if (maxStr !== undefined) {
    const maxVal = Math.max(minCount, Number(maxStr))
    count = randInt(rng, safeMin, Math.min(maxVal, safeMin + 4, 32))
  }
  return { text: repeatSample(count), nextPos: end }
}

function generateRegexBranch(
  expr: string,
  pathParams?: Record<string, string>,
  rng?: () => number,
): string {
  const branches = splitRegexBranches(expr)
  const branch = rng && branches.length > 1
    ? branches[Math.floor(randUnit(rng) * branches.length)]
    : (branches[0] ?? '')
  let out = ''
  let i = 0
  while (i < branch.length) {
    const ch = branch[i]
    if (ch === '^' || ch === '$') { i++; continue }

    let sampleAtom: () => string = () => ch
    let nextPos = i + 1
    let isDigit = false
    let isDot = false
    let isSingleChar = true
    let isLiteralSlash = false
    let fromPathParam = false
    let skipQuantifier = false

    if (ch === '\\' && i + 1 < branch.length) {
      const esc = branch[i + 1]
      nextPos = i + 2
      if (esc === 'A' || esc === 'Z' || esc === 'z' || esc === 'b' || esc === 'B') {
        i = nextPos
        continue
      }
      if ('dDwWsS'.includes(esc)) {
        const sh = shorthandSample(esc, rng)
        sampleAtom = sh.sample
        isDigit = sh.isDigit
      } else {
        sampleAtom = () => esc
        isLiteralSlash = esc === '/'
      }
    } else if (ch === '.') {
      sampleAtom = () => (rng ? pickFrom(RAND_ALNUM, rng) : 'a')
      isDot = true
    } else if (ch === '[') {
      const end = findClassEnd(branch, i)
      const cc = sampleCharClass(branch.slice(i + 1, end), rng)
      sampleAtom = cc.sample
      isDigit = cc.isDigit
      nextPos = end < branch.length ? end + 1 : end
    } else if (ch === '(') {
      const close = findMatchingParen(branch, i)
      const inner = branch.slice(i + 1, close)
      nextPos = close < branch.length ? close + 1 : close
      isSingleChar = false

      if (inner.startsWith('?=') || inner.startsWith('?!') || inner.startsWith('?<=') || inner.startsWith('?<!')) {
        i = nextPos
        continue
      }
      const flagOnly = inner.match(/^\?[imsx-]+$/)
      if (flagOnly) {
        i = nextPos
        continue
      }
      const scopedFlags = inner.match(/^\?[imsx-]+:(.*)$/s)
      if (scopedFlags) {
        const sub = scopedFlags[1]
        sampleAtom = () => generateRegexBranch(sub, pathParams, rng)
      } else {
        const pyNamed = inner.match(/^\?P<([A-Za-z_]\w*)>(.*)$/s)
        const jsNamed = !pyNamed ? inner.match(/^\?<([A-Za-z_]\w*)>(.*)$/s) : null
        const named = pyNamed || jsNamed
        if (named) {
          const override = pathParams?.[named[1]]
          if (override) {
            sampleAtom = () => override
            fromPathParam = true
          } else {
            const sub = named[2]
            sampleAtom = () => generateRegexBranch(sub, pathParams, rng)
          }
        } else if (inner.startsWith('?:') || inner.startsWith('?>')) {
          const sub = inner.slice(2)
          sampleAtom = () => generateRegexBranch(sub, pathParams, rng)
        } else if (inner.startsWith('?#')) {
          skipQuantifier = true
        } else {
          sampleAtom = () => generateRegexBranch(inner, pathParams, rng)
        }
      }
    } else {
      sampleAtom = () => ch
      isLiteralSlash = ch === '/'
    }

    if (skipQuantifier) {
      i = nextPos
      continue
    }
    const applied = applyQuantifier(
      branch,
      nextPos,
      sampleAtom,
      { isDigit, isDot, isSingleChar, isLiteralSlash, fromPathParam },
      rng,
    )
    out += applied.text
    i = applied.nextPos
  }
  return out
}

/** 从路由正则生成可命中的示例路径（永远以 `/` 开头）；传 `{ random: true }` 时按正则随机采样 */
export function samplePathFromRegex(
  pattern: string,
  pathParams?: Record<string, string>,
  options?: RegexSampleOptions,
): string {
  if (!pattern) return '/'
  const rng = options?.random ? (options.rng ?? Math.random) : undefined
  const generated = generateRegexBranch(pattern, pathParams, rng)
  return ensureLeadingSlash(generated)
}

/** 按 API 匹配方式生成可发送的示例路径 */
export function buildSamplePath(
  apiPath?: string,
  apiMatchType?: SmartMatchType,
  pathParams?: Record<string, string>,
): string {
  if (!apiPath) return '/'
  if (apiMatchType === 'regex') return samplePathFromRegex(apiPath, pathParams)
  if (apiMatchType === 'template') {
    const expanded = apiPath.replace(TEMPLATE_PLACEHOLDER_RE, (_, name: string) => pathParams?.[name] || '1')
    return ensureLeadingSlash(expanded)
  }
  if (apiMatchType === 'contains') return ensureLeadingSlash(apiPath)
  return apiPath
}

function compileRouteRegex(pattern: string): RegExp | null {
  let flags = ''
  let src = pattern
  const fm = src.match(LEADING_INLINE_FLAGS_RE)
  if (fm) {
    for (const f of fm[1]) {
      if (f === 'i' || f === 'm' || f === 's') {
        if (!flags.includes(f)) flags += f
      }
    }
    src = src.slice(fm[0].length)
  }
  src = src
    .replace(/\(\?P<([A-Za-z_]\w*)>/g, '(?<$1>')
    .replace(/\\A/g, '^')
    .replace(/\\[Zz]/g, '$')
  try {
    return new RegExp(src, flags)
  } catch {
    return null
  }
}

/** 判断当前路径是否已能命中所属 API 路由（决定 smartFillCtx 是否保留已有路径） */
export function pathMatchesApiRoute(
  path: string | undefined,
  apiPath: string | undefined,
  apiMatchType?: SmartMatchType,
): boolean {
  const clean = stripPathSuffix(path || '')
  if (!clean) return false
  if (!apiPath) return true

  if (apiMatchType === 'regex') {
    const re = compileRouteRegex(apiPath)
    if (re) return re.test(clean)
    return clean.startsWith('/') && clean !== apiPath && !/[\^$]/.test(clean)
  }
  if (apiMatchType === 'template') {
    if (clean === apiPath && TEMPLATE_PLACEHOLDER_RE.test(apiPath)) {
      TEMPLATE_PLACEHOLDER_RE.lastIndex = 0
      return false
    }
    TEMPLATE_PLACEHOLDER_RE.lastIndex = 0
    let src = ''
    let pos = 0
    for (const m of apiPath.matchAll(TEMPLATE_PLACEHOLDER_RE)) {
      const at = m.index ?? 0
      src += apiPath.slice(pos, at).replace(/[.*+?^${}()|[\]\\]/g, '\\$&') + '[^/]+'
      pos = at + m[0].length
    }
    src += apiPath.slice(pos).replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
    try {
      return new RegExp(`^${src}$`).test(clean)
    } catch {
      return false
    }
  }
  if (apiMatchType === 'contains') {
    return clean.startsWith('/') && clean.includes(apiPath)
  }
  return ensureLeadingSlash(clean) === ensureLeadingSlash(apiPath)
}

/** 根据 API 信息 + 匹配条件 + 模板引用构造"建议请求" */
export function buildSmartRequest(input: SmartFillInput): SmartRequest {
  const method = (input.apiMethod || 'GET').toUpperCase()
  const rawApiPath = input.apiPath || '/'
  // path_params：/orders/{id} → {id: '1'} 占位，match_path_params 条件优先覆盖
  const path_params: Record<string, string> = {}
  for (const m of rawApiPath.matchAll(/\{(\w+)\}/g)) path_params[m[1]] = '1'
  for (const [k, cond] of Object.entries(input.matchPathParams || {})) {
    const v = conditionToValue(cond)
    if (v !== null) path_params[k] = v
  }
  const path = buildSamplePath(input.apiPath, input.apiMatchType, path_params)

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

  const path = current.path && pathMatchesApiRoute(current.path, input.apiPath, input.apiMatchType)
    ? current.path
    : (smart.path || current.path || '/')

  return {
    method: smart.method,
    path,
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
