/**
 * 粘贴导入：把外部复制来的请求描述解析成试一试可用的字段。
 *
 * 支持格式（自动识别，可继续扩展）：
 * - curl：浏览器 DevTools 或 API 调试客户端复制的 curl（含 $'...'、续行 \）
 * - wget：wget --method=POST --header=... --post-data=... URL
 * - powershell：Invoke-RestMethod / Invoke-WebRequest（含 irm / iwr 缩写）
 * - fetch：JS fetch(url, { method, headers, body }) 片段
 * - http：原始 HTTP 报文（GET /path HTTP/1.1 + 头 + 空行 + body）
 * - url：纯 URL（http(s)://...，query 自动拆出来）
 * - json：纯 JSON（只填 body）
 *
 * 设计取舍：
 * - 试一试固定打 Mock 端点，所以绝对 URL 里的 host 必然丢弃、只留 path+query，
 *   丢弃时给一条 warning 避免用户误以为会打到原 host。
 * - 解析失败不抛异常：返回 warnings + 尽量多的已解析字段，未知格式 format='unknown'。
 */

import { i18n } from '../locales/index.ts'
import { sanitizeClientHeaders } from './lastCallContext.ts'

/** 目录取值：调用时取，切语言后立即生效。函数内多处已有 `const t = input.trim()`，故叫 tr。 */
const tr = (key: string, named?: Record<string, unknown>): string =>
  i18n.global.t(key, named ?? {}) as string

export type ImportFormat =
  | 'curl' | 'wget' | 'powershell' | 'fetch' | 'http' | 'url' | 'json' | 'unknown'

const FORMAT_KEY: Record<ImportFormat, string> = {
  curl: 'importRequest.format.curl',
  wget: 'importRequest.format.wget',
  powershell: 'importRequest.format.powershell',
  fetch: 'importRequest.format.fetch',
  http: 'importRequest.format.http',
  url: 'importRequest.format.url',
  json: 'importRequest.format.json',
  unknown: 'importRequest.format.unknown',
}

/**
 * 格式标签。**必须是函数**：原来是模块级常量 Record，在 import 时求值一次，
 * 切语言后标签永远停在切换前那一种语言。
 */
export function importFormatLabel(format: ImportFormat): string {
  return tr(FORMAT_KEY[format])
}

export interface ParsedRequest {
  method?: string
  path?: string
  headers?: Record<string, string>
  query?: Record<string, string>
  body?: string
}

export interface ImportResult {
  format: ImportFormat
  parsed: ParsedRequest
  warnings: string[]
}

/* ---------- 通用小工具 ---------- */

/** 把 shell 命令按引号拆成 argv：支持 '...' "..." $'...'、续行反斜杠、\ 转义 */
function splitShell(input: string): string[] {
  const text = input.replace(/\\\r?\n/g, ' ')
  const out: string[] = []
  let cur = ''
  let i = 0
  let started = false
  const push = () => { if (started) { out.push(cur); cur = ''; started = false } }
  while (i < text.length) {
    const c = text[i]
    if (c === ' ' || c === '\t' || c === '\r' || c === '\n') { push(); i++; continue }
    started = true
    // $'...' ANSI-C 引用（Chrome 复制的 curl 常用）
    if (c === '$' && text[i + 1] === "'") {
      i += 2
      while (i < text.length && text[i] !== "'") {
        if (text[i] === '\\' && i + 1 < text.length) {
          const n = text[i + 1]
          const map: Record<string, string> = { n: '\n', t: '\t', r: '\r', '\\': '\\', "'": "'", '"': '"' }
          cur += map[n] ?? n
          i += 2
        } else { cur += text[i]; i++ }
      }
      i++ // 跳过收尾 '
      continue
    }
    if (c === "'") {
      i++
      while (i < text.length && text[i] !== "'") { cur += text[i]; i++ }
      i++
      continue
    }
    if (c === '"') {
      i++
      while (i < text.length && text[i] !== '"') {
        if (text[i] === '\\' && i + 1 < text.length) { cur += text[i + 1]; i += 2 }
        else { cur += text[i]; i++ }
      }
      i++
      continue
    }
    if (c === '\\' && i + 1 < text.length) { cur += text[i + 1]; i += 2; continue }
    cur += c
    i++
  }
  push()
  return out
}

function toBasicAuth(userPass: string): string | null {
  const s = userPass || ''
  if (!s) return null
  try {
    // btoa 只吃 latin1，先 encodeURIComponent 转义非 ASCII
    return 'Basic ' + btoa(unescape(encodeURIComponent(s.includes(':') ? s : s + ':')))
  } catch { return null }
}

/** 绝对/相对 URL → { path, query }；query 值已由 URL API decode */
function splitUrl(
  raw: string, warnings: string[],
): { path: string; query: Record<string, string> } {
  const query: Record<string, string> = {}
  let url: URL | null = null
  try {
    url = new URL(raw, 'http://placeholder.local')
  } catch {
    // 不是合法 URL（可能只是 /orders/123?a=b），手工拆一下
    const qm = raw.indexOf('?')
    const path = (qm >= 0 ? raw.slice(0, qm) : raw) || '/'
    if (qm >= 0) {
      for (const part of raw.slice(qm + 1).split('&')) {
        if (!part) continue
        const eq = part.indexOf('=')
        const k = decodeURIComponent((eq >= 0 ? part.slice(0, eq) : part).replace(/\+/g, ' '))
        const v = eq >= 0 ? decodeURIComponent(part.slice(eq + 1).replace(/\+/g, ' ')) : ''
        if (k) query[k] = v
      }
    }
    return { path, query }
  }
  if (url.host !== 'placeholder.local') {
    warnings.push(tr('importRequest.warnHostDropped'))
  }
  url.searchParams.forEach((v, k) => { query[k] = v })
  return { path: url.pathname || '/', query }
}

function putQueryFromPairs(
  query: Record<string, string>, data: string, warnings: string[],
) {
  for (const part of data.split('&')) {
    if (!part) continue
    const eq = part.indexOf('=')
    const k = eq >= 0 ? part.slice(0, eq) : part
    const v = eq >= 0 ? part.slice(eq + 1) : ''
    if (!k) continue
    try {
      query[decodeURIComponent(k.replace(/\+/g, ' '))] = decodeURIComponent(v.replace(/\+/g, ' '))
    } catch {
      query[k] = v
      warnings.push(tr('importRequest.warnQueryDecode', { k }))
    }
  }
}

/* ---------- 识别 ---------- */

export function detectFormat(input: string): ImportFormat {
  const t = (input || '').trim()
  if (!t) return 'unknown'
  if (/^\s*curl(\s|;|$)/im.test(t)) return 'curl'
  if (/^\s*wget(\s|;|$)/im.test(t)) return 'wget'
  if (/invoke-(restmethod|webrequest)|^\s*(irm|iwr)\b/im.test(t)) return 'powershell'
  if (/^\s*fetch\s*\(/.test(t)) return 'fetch'
  if (/^(GET|POST|PUT|DELETE|PATCH|HEAD|OPTIONS)\s+\S+/im.test(t)) return 'http'
  if (/^https?:\/\/\S+$/im.test(t.split(/\s/)[0]) && !/\s/.test(t)) return 'url'
  if (/^[[{]/.test(t)) return 'json'
  return 'unknown'
}

/* ---------- curl ---------- */

// 带参数直接跳过的 curl 选项（与请求内容无关）
const CURL_SKIP_WITH_ARG = new Set([
  '-o', '--output', '-m', '--max-time', '--connect-timeout', '-x', '--proxy',
  '-U', '--proxy-user', '--cert', '-E', '--key', '--cacert', '--capath',
  '-K', '--config', '-w', '--write-out', '--retry', '--retry-delay',
  '--limit-rate', '--ciphers', '--tlsv1.2', '-H', '--header',
])
// 无参数直接跳过的 curl 开关
const CURL_SKIP_FLAG = new Set([
  '-s', '-S', '--silent', '--show-error', '-i', '--include', '-v', '--verbose',
  '-L', '--location', '-k', '--insecure', '--compressed', '-N', '--no-buffer',
  '--http1.1', '--http2', '-g', '--globoff', '--fail', '-f', '--path-as-is',
  '-q', '--disable', '-l', '--list-only',
])

function parseCurl(input: string): ImportResult {
  const warnings: string[] = []
  const argv = splitShell(input).filter((t, i) => i === 0 || t !== '')
  const headers: Record<string, string> = {}
  const query: Record<string, string> = {}
  let method: string | undefined
  let url: string | undefined
  let isGet = false
  let i = 1
  const takeArg = (): string | undefined => { i++; return argv[i] }
  // --data 类暂存、循环结束后再按 isGet 定夺：真 curl 里 -G 与 -d 顺序无关
  const dataParts: Array<{ urlencode: boolean; value: string }> = []
  while (i < argv.length) {
    const raw = argv[i]
    // --opt=val 归一化成 opt + val（curl 长选项普遍支持等号形式）
    let a = raw
    let attached: string | undefined
    if (a.startsWith('--')) {
      const eqIdx = a.indexOf('=')
      if (eqIdx > 0) { attached = a.slice(eqIdx + 1); a = a.slice(0, eqIdx) }
    }
    const argOrTake = (): string | undefined => attached ?? takeArg()
    if (a === '-X' || a === '--request') {
      const v = argOrTake()
      if (v) method = v.toUpperCase()
    } else if (a === '-H' || a === '--header') {
      const v = argOrTake() || ''
      const c = v.indexOf(':')
      if (c > 0) headers[v.slice(0, c).trim()] = v.slice(c + 1).trim()
      else warnings.push(tr('importRequest.warnHeaderSkipped', { v }))
    } else if (
      a === '-d' || a === '--data' || a === '--data-raw' || a === '--data-ascii' ||
      a === '--data-binary' || a === '--data-urlencode'
    ) {
      const v = argOrTake() ?? ''
      if (v.startsWith('@')) {
        warnings.push(tr('importRequest.warnDataFile'))
      } else {
        dataParts.push({ urlencode: a === '--data-urlencode', value: v })
      }
    } else if (a === '-G' || a === '--get') {
      isGet = true
    } else if (a === '--url') {
      url = argOrTake() || url
    } else if (a.startsWith('--')) {
      if (CURL_SKIP_WITH_ARG.has(a.split('=')[0])) {
        if (!a.includes('=')) takeArg()
      } else if (!CURL_SKIP_FLAG.has(a.split('=')[0])) {
        warnings.push(tr('importRequest.warnUnknownOption', { v: a }))
      }
    } else if (a.startsWith('-') && a.length > 1) {
      // 合并短选项（如 -sSk）：逐个字母过
      let consumed = false
      for (const ch of a.slice(1)) {
        const full = '-' + ch
        if (CURL_SKIP_WITH_ARG.has(full)) { takeArg(); consumed = true; break }
      }
      if (!consumed && !/^-([sSkSivLkgfNqoO]+)$/.test(a)) {
        if (a === '-u' || a === '--user') {
          const basic = toBasicAuth(takeArg() || '')
          if (basic) headers['Authorization'] = basic
        } else if (a === '-A' || a === '--user-agent') {
          headers['User-Agent'] = takeArg() || ''
        } else if (a === '-e' || a === '--referer') {
          headers['Referer'] = takeArg() || ''
        } else if (a === '-b' || a === '--cookie') {
          headers['Cookie'] = takeArg() || ''
        } else {
          warnings.push(tr('importRequest.warnUnknownOption', { v: a }))
        }
      }
    } else if (a === '-u' || a === '--user') {
      const basic = toBasicAuth(takeArg() || '')
      if (basic) headers['Authorization'] = basic
    } else if (!url) {
      url = a
    } else {
      warnings.push(tr('importRequest.warnExtraArg', { v: a }))
    }
    i++
  }
  if (!url) return { format: 'curl', parsed: {}, warnings: [tr('importRequest.errNoUrl')] }
  const bodies: string[] = []
  for (const part of dataParts) {
    if (isGet) {
      // GET：全部进 query；urlencode 无等号时补 '='（如 --data-urlencode 'q' → q=）
      putQueryFromPairs(query, part.urlencode && !part.value.includes('=') ? part.value + '=' : part.value, warnings)
    } else if (part.urlencode) {
      // --data-urlencode 'q=a b' → 'q=a%20b'（只编码值部分，保持 key 可读）
      const eq = part.value.indexOf('=')
      bodies.push(eq >= 0
        ? part.value.slice(0, eq) + '=' + encodeURIComponent(part.value.slice(eq + 1))
        : encodeURIComponent(part.value))
    } else {
      bodies.push(part.value)
    }
  }
  const { path, query: urlQuery } = splitUrl(url, warnings)
  Object.assign(query, urlQuery)
  const body = bodies.length ? bodies.join('&') : undefined
  return {
    format: 'curl',
    parsed: {
      method: method || (isGet ? 'GET' : body !== undefined ? 'POST' : 'GET'),
      path,
      headers: Object.keys(headers).length ? headers : undefined,
      query: Object.keys(query).length ? query : undefined,
      body,
    },
    warnings,
  }
}

/* ---------- wget ---------- */

function parseWget(input: string): ImportResult {
  const warnings: string[] = []
  const argv = splitShell(input)
  const headers: Record<string, string> = {}
  const query: Record<string, string> = {}
  let method: string | undefined
  let url: string | undefined
  let body: string | undefined
  let user: string | undefined
  let password = ''
  const takeArg = (idx: number): [string | undefined, number] => [argv[idx + 1], idx + 1]
  let i = 1
  while (i < argv.length) {
    const a = argv[i]
    const eq = a.indexOf('=')
    const key = eq >= 0 ? a.slice(0, eq) : a
    const val = eq >= 0 ? a.slice(eq + 1) : undefined
    if (key === '--method') {
      method = (val ?? takeArg(i)[0] ?? '').toUpperCase() || undefined
      if (val === undefined) i++
    } else if (key === '--header') {
      const h = val ?? takeArg(i)[0] ?? ''
      if (val === undefined) i++
      const c = h.indexOf(':')
      if (c > 0) headers[h.slice(0, c).trim()] = h.slice(c + 1).trim()
      else warnings.push(tr('importRequest.warnHeaderSkipped', { v: h }))
    } else if (key === '--post-data' || key === '--body-data') {
      body = val ?? takeArg(i)[0]
      if (val === undefined) i++
    } else if (key === '--post-file') {
      warnings.push(tr('importRequest.warnPostFile'))
    } else if (key === '--body-file') {
      warnings.push(tr('importRequest.warnBodyFile'))
    } else if (key === '--user') {
      user = val ?? takeArg(i)[0]
      if (val === undefined) i++
    } else if (key === '--password') {
      password = val ?? takeArg(i)[0] ?? ''
      if (val === undefined) i++
    } else if (['-O', '-o', '-P', '-t', '-T', '-w', '--wait', '-e'].includes(key)) {
      if (val === undefined) i++ // 带参输出类选项直接跳过
    } else if (a.startsWith('-')) {
      warnings.push(tr('importRequest.warnUnknownOption', { v: a }))
    } else if (!url) {
      url = a
    }
    i++
  }
  if (user !== undefined) {
    const basic = toBasicAuth(`${user}:${password}`)
    if (basic) headers['Authorization'] = basic
  }
  if (!url) return { format: 'wget', parsed: {}, warnings: [tr('importRequest.errNoUrl')] }
  const { path, query: urlQuery } = splitUrl(url, warnings)
  Object.assign(query, urlQuery)
  return {
    format: 'wget',
    parsed: {
      method: method || (body !== undefined ? 'POST' : 'GET'),
      path,
      headers: Object.keys(headers).length ? headers : undefined,
      query: Object.keys(query).length ? query : undefined,
      body,
    },
    warnings,
  }
}

/* ---------- PowerShell ---------- */

/** 解析 PowerShell 哈希表 @{ 'k' = 'v'; "k2" = "v2" } → Record */
function parsePsHashtable(inner: string): Record<string, string> {
  const out: Record<string, string> = {}
  const re = /(['"])([\s\S]*?)\1\s*=\s*('(?:[^']|'')*'|"(?:[^"\\]|\\.)*")/g
  let m: RegExpExecArray | null
  while ((m = re.exec(inner))) {
    const k = m[2]
    let v = m[3]
    const q = v[0]
    v = v.slice(1, -1)
    if (q === "'") v = v.replace(/''/g, "'")
    else v = v.replace(/`/g, '')
    out[k] = v
  }
  return out
}

/** 去 PowerShell 引号：'...'（'' 转义）或 "..."（反引号转义去掉） */
function unquotePs(s: string): string {
  const t = s.trim().replace(/;$/, '').trim()
  if (t.length >= 2 && t[0] === "'" && t[t.length - 1] === "'") {
    return t.slice(1, -1).replace(/''/g, "'")
  }
  if (t.length >= 2 && t[0] === '"' && t[t.length - 1] === '"') {
    return t.slice(1, -1).replace(/`([nrt"'`$])/g, (_, c: string) => {
      const map: Record<string, string> = { n: '\n', r: '\r', t: '\t' }
      return map[c] ?? c
    })
  }
  return t
}

/** 按 -Param 取值：支持 -Param value 与 -Param = value 两种写法 */
function psParam(text: string, names: string[]): string | undefined {
  for (const n of names) {
    const re = new RegExp(`-${n}\\b\\s*(?:=\\s*)?`, 'i')
    const m = re.exec(text)
    if (!m) continue
    let rest = text.slice(m.index + m[0].length).trim()
    if (!rest) continue
    if (rest[0] === '@' && rest[1] === '{') {
      let depth = 0
      for (let j = 0; j < rest.length; j++) {
        if (rest[j] === '{') depth++
        if (rest[j] === '}') { depth--; if (depth === 0) return rest.slice(0, j + 1) }
      }
      return rest
    }
    if (rest[0] === "'" || rest[0] === '"') {
      const q = rest[0]
      let j = 1
      while (j < rest.length) {
        if (rest[j] === q) {
          if (q === "'" && rest[j + 1] === "'") { j += 2; continue }
          break
        }
        j++
      }
      return rest.slice(0, j + 1)
    }
    const end = rest.search(/[\s;|]/)
    return end < 0 ? rest : rest.slice(0, end)
  }
  return undefined
}

function parsePowershell(input: string): ImportResult {
  const warnings: string[] = []
  const t = input.trim()
  const headers: Record<string, string> = {}
  const query: Record<string, string> = {}
  const rawUri = psParam(t, ['Uri', 'Url'])
  let positional: string | undefined
  if (!rawUri) {
    // 首个位置参数一般就是 Uri
    const m = /^\s*(?:invoke-(?:restmethod|webrequest)|irm|iwr)\b\s*(?:`?\r?\n?\s*)?('(?:[^']|'')*'|"(?:[^"\\]|\\.)*")/i.exec(t)
    if (m) positional = m[1]
  }
  const uri = rawUri ? unquotePs(rawUri) : positional ? unquotePs(positional) : undefined
  if (!uri) return { format: 'powershell', parsed: {}, warnings: [tr('importRequest.errNoUri')] }
  const rawMethod = psParam(t, ['Method'])
  const method = rawMethod ? unquotePs(rawMethod).toUpperCase() : 'GET'
  const rawHeaders = psParam(t, ['Headers'])
  if (rawHeaders && rawHeaders.trim().startsWith('@{')) {
    Object.assign(headers, parsePsHashtable(rawHeaders.trim().slice(2, -1)))
  } else if (rawHeaders) {
    warnings.push(tr('importRequest.warnHeadersNotHash'))
  }
  const rawCt = psParam(t, ['ContentType'])
  if (rawCt) headers['Content-Type'] = unquotePs(rawCt)
  let body: string | undefined
  const rawBody = psParam(t, ['Body'])
  if (rawBody !== undefined) {
    const ub = unquotePs(rawBody)
    if (/^\s*@\{/.test(ub)) {
      // Body 哈希表：Content-Type 是 json 就转 JSON，否则按 k=v& 拼
      const pairs = parsePsHashtable(ub.trim().replace(/^\s*@\{/, '').replace(/\}\s*$/, ''))
      const isJson = /json/i.test(headers['Content-Type'] || '')
      body = isJson
        ? JSON.stringify(pairs, null, 2)
        : Object.entries(pairs).map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(v)}`).join('&')
    } else {
      body = ub
    }
  }
  const { path, query: urlQuery } = splitUrl(uri, warnings)
  Object.assign(query, urlQuery)
  return {
    format: 'powershell',
    parsed: {
      method,
      path,
      headers: Object.keys(headers).length ? headers : undefined,
      query: Object.keys(query).length ? query : undefined,
      body,
    },
    warnings,
  }
}

/* ---------- fetch ---------- */

/** 字符串感知的花括号匹配：返回从 openIdx 开始配对的 } 下标 */
function matchBrace(text: string, openIdx: number): number {
  let depth = 0
  let q: string | null = null
  for (let j = openIdx; j < text.length; j++) {
    const c = text[j]
    if (q) {
      if (c === '\\') { j++; continue }
      if (c === q) q = null
      continue
    }
    if (c === "'" || c === '"' || c === '`') { q = c; continue }
    if (c === '{') depth++
    if (c === '}') { depth--; if (depth === 0) return j }
  }
  return -1
}

function parseFetch(input: string): ImportResult {
  const warnings: string[] = []
  const t = input.trim()
  const urlM = /fetch\s*\(\s*(`|'|")([\s\S]*?)\1/.exec(t)
  if (!urlM) return { format: 'fetch', parsed: {}, warnings: [tr('importRequest.errNoFetchUrl')] }
  const uri = urlM[2]
  const afterUrl = t.slice(urlM.index + urlM[0].length)
  const optStart = afterUrl.indexOf('{')
  let method = 'GET'
  let body: string | undefined
  const headers: Record<string, string> = {}
  if (optStart >= 0) {
    const optEnd = matchBrace(afterUrl, optStart)
    const opts = optEnd >= 0 ? afterUrl.slice(optStart + 1, optEnd) : afterUrl.slice(optStart + 1)
    const methodM = /method\s*:\s*['"`](\w+)['"`]/i.exec(opts)
    if (methodM) method = methodM[1].toUpperCase()
    // headers: { 'k': 'v' } 或 [[ 'k', 'v' ]]
    const hObjM = /headers\s*:\s*\{/.exec(opts)
    if (hObjM) {
      const hs = optStart + hObjM.index + hObjM[0].length - 1
      const he = matchBrace(afterUrl, hs)
      const inner = he >= 0 ? afterUrl.slice(hs + 1, he) : ''
      const pairRe = /['"`]?([\w-]+)['"`]?\s*:\s*['"`]([\s\S]*?)['"`]\s*[,}]/g
      let pm: RegExpExecArray | null
      let found = false
      while ((pm = pairRe.exec(inner + ','))) { headers[pm[1]] = pm[2]; found = true }
      if (!found) warnings.push(tr('importRequest.warnHeadersEmpty'))
    } else {
      const hArrM = /headers\s*:\s*\[\s*\[([\s\S]*?)\]\s*\]/.exec(opts)
      if (hArrM) {
        const pairRe = /['"`]([\s\S]*?)['"`]\s*,\s*['"`]([\s\S]*?)['"`]/g
        let pm: RegExpExecArray | null
        while ((pm = pairRe.exec(hArrM[1]))) headers[pm[1]] = pm[2]
      }
    }
    // body: '...' / `...` / JSON.stringify({...})
    const strBodyM = /body\s*:\s*(`|'|")([\s\S]*?)\1/.exec(opts)
    const jsM = /body\s*:\s*JSON\.stringify\s*\(/.exec(opts)
    if (strBodyM && (!jsM || strBodyM.index < jsM.index)) {
      body = strBodyM[2]
    } else if (jsM) {
      const openIdx = opts.indexOf('{', jsM.index)
      if (openIdx >= 0) {
        const relEnd = matchBrace(opts, openIdx)
        body = relEnd >= 0 ? opts.slice(openIdx, relEnd + 1) : opts.slice(openIdx)
      } else {
        warnings.push(tr('importRequest.warnStringifyArg'))
      }
    }
    if (body !== undefined && /^(GET|HEAD)$/i.test(method)) {
      warnings.push(tr('importRequest.warnBodyKept', { method }))
    }
  }
  const { path, query } = splitUrl(uri, warnings)
  return {
    format: 'fetch',
    parsed: {
      method,
      path,
      headers: Object.keys(headers).length ? headers : undefined,
      query: Object.keys(query).length ? query : undefined,
      body,
    },
    warnings,
  }
}

/* ---------- HTTP 报文 / URL / JSON ---------- */

function parseHttp(input: string): ImportResult {
  const warnings: string[] = []
  const lines = input.split(/\r?\n/)
  const m = /^(GET|POST|PUT|DELETE|PATCH|HEAD|OPTIONS)\s+(\S+)(?:\s+HTTP\/\d(?:\.\d)?)?\s*$/i.exec(lines[0].trim())
  if (!m) return { format: 'http', parsed: {}, warnings: [tr('importRequest.errBadRequestLine')] }
  const method = m[1].toUpperCase()
  const headers: Record<string, string> = {}
  let j = 1
  for (; j < lines.length; j++) {
    const line = lines[j]
    if (!line.trim()) { j++; break }
    const c = line.indexOf(':')
    if (c > 0) headers[line.slice(0, c).trim()] = line.slice(c + 1).trim()
    else warnings.push(tr('importRequest.warnHeaderSkipped', { v: line }))
  }
  const body = lines.slice(j).join('\n').trim() || undefined
  const target = m[2]
  if (/^https?:\/\//i.test(target)) {
    const { path, query } = splitUrl(target, warnings)
    return {
      format: 'http',
      parsed: {
        method, path,
        headers: Object.keys(headers).length ? headers : undefined,
        query: Object.keys(query).length ? query : undefined,
        body,
      },
      warnings,
    }
  }
  // 相对路径：可能自带 ?query
  const qm = target.indexOf('?')
  const query: Record<string, string> = {}
  if (qm >= 0) putQueryFromPairs(query, target.slice(qm + 1), warnings)
  return {
    format: 'http',
    parsed: {
      method,
      path: qm >= 0 ? target.slice(0, qm) || '/' : target,
      headers: Object.keys(headers).length ? headers : undefined,
      query: Object.keys(query).length ? query : undefined,
      body,
    },
    warnings,
  }
}

function parseUrl(input: string): ImportResult {
  const warnings: string[] = []
  const { path, query } = splitUrl(input.trim(), warnings)
  return {
    format: 'url',
    parsed: {
      path,
      query: Object.keys(query).length ? query : undefined,
    },
    warnings: [...warnings, tr('importRequest.hintUrlOnly')],
  }
}

function parseJson(input: string): ImportResult {
  const t = input.trim()
  try {
    JSON.parse(t)
    return {
      format: 'json',
      parsed: { body: t },
      warnings: [tr('importRequest.hintJsonOnly')],
    }
  } catch {
    return { format: 'unknown', parsed: {}, warnings: [tr('importRequest.errUnrecognized')] }
  }
}

/* ---------- 入口 ---------- */

function withSanitizedHeaders(result: ImportResult): ImportResult {
  if (!result.parsed.headers) return result
  const cleaned = sanitizeClientHeaders(result.parsed.headers)
  return {
    ...result,
    parsed: {
      ...result.parsed,
      headers: Object.keys(cleaned).length ? cleaned : undefined,
    },
  }
}

export function parseImport(input: string): ImportResult {
  const t = (input || '').trim()
  if (!t) return { format: 'unknown', parsed: {}, warnings: [tr('importRequest.needContent')] }
  let result: ImportResult
  switch (detectFormat(t)) {
    case 'curl': result = parseCurl(t); break
    case 'wget': result = parseWget(t); break
    case 'powershell': result = parsePowershell(t); break
    case 'fetch': result = parseFetch(t); break
    case 'http': result = parseHttp(t); break
    case 'url': result = parseUrl(t); break
    case 'json': result = parseJson(t); break
    default:
      result = { format: 'unknown', parsed: {}, warnings: [tr('importRequest.errUnrecognized')] }
  }
  return withSanitizedHeaders(result)
}
