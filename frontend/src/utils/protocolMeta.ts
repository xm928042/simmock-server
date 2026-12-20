/**
 * 多协议元信息与复制命令生成（纯工具层，零 DOM/Vue 依赖）。
 *
 * 覆盖 http / graphql / sse / websocket / grpc 五种协议：
 * - 标准化别名（ws → websocket、gql → graphql）；
 * - 徽标短名、默认 Method、可选 Method 列表与锁定状态；
 * - 路径占位符；
 * - curl / websocat / grpcurl 复制命令（所有动态参数按 POSIX shell 单引号转义）。
 */
import type { ApiProtocol, GrpcMethodSpec, HttpMethod } from '../api/apis.ts'

export const PROTOCOL_OPTIONS: ApiProtocol[] = [
  'http',
  'graphql',
  'sse',
  'websocket',
  'grpc',
]

const HTTP_METHODS: HttpMethod[] = [
  'GET',
  'POST',
  'PUT',
  'DELETE',
  'PATCH',
  'HEAD',
  'OPTIONS',
]

const ALLOWED_METHODS: Record<ApiProtocol, HttpMethod[]> = {
  http: HTTP_METHODS,
  graphql: ['POST', 'GET'],
  sse: ['GET', 'POST'],
  websocket: ['GET'],
  grpc: ['POST'],
}

const DEFAULT_METHOD: Record<ApiProtocol, HttpMethod> = {
  http: 'GET',
  graphql: 'POST',
  sse: 'GET',
  websocket: 'GET',
  grpc: 'POST',
}

const PATH_PLACEHOLDER: Record<ApiProtocol, string> = {
  http: '/api/path',
  graphql: '/graphql',
  sse: '/events/stream',
  websocket: '/ws/chat',
  grpc: 'pkg.Service/Method',
}

export function normalizeProtocol(raw?: string | null): ApiProtocol {
  const value = (raw ?? '').trim().toLowerCase()
  if (value === 'ws') return 'websocket'
  if (value === 'gql') return 'graphql'
  if (
    value === 'http'
    || value === 'graphql'
    || value === 'sse'
    || value === 'websocket'
    || value === 'grpc'
  ) {
    return value
  }
  return 'http'
}

export function protocolBadgeText(protocol: ApiProtocol, method?: string): string {
  switch (protocol) {
    case 'http':
      return (method || 'GET').toUpperCase()
    case 'graphql':
      return 'GQL'
    case 'sse':
      return 'SSE'
    case 'websocket':
      return 'WS'
    case 'grpc':
      return 'gRPC'
  }
}

export function protocolDefaultMethod(protocol: ApiProtocol): HttpMethod {
  return DEFAULT_METHOD[protocol] ?? 'GET'
}

export function protocolAllowedMethods(protocol: ApiProtocol): HttpMethod[] {
  return [...(ALLOWED_METHODS[protocol] ?? HTTP_METHODS)]
}

export function isMethodLocked(protocol: ApiProtocol): boolean {
  return protocol === 'websocket' || protocol === 'grpc'
}

export function protocolPathPlaceholder(protocol: ApiProtocol): string {
  return PATH_PLACEHOLDER[protocol] ?? '/api/path'
}

/** POSIX shell 单引号转义：值内每个 ' 变成 '\''，整体包在单引号里。 */
export function shellSingleQuote(value: string): string {
  return `'${value.replace(/'/g, "'\\''")}'`
}

function headerArgs(headers?: [string, string][]): string[] {
  return (headers ?? []).map(([key, value]) => `-H ${shellSingleQuote(`${key}: ${value}`)}`)
}

/** grpcurl / gRPC 头部值不能带前导空格：输出 `Key:Value` 并去掉首尾空白。 */
function grpcHeaderArgs(headers?: [string, string][]): string[] {
  return (headers ?? []).map(
    ([key, value]) => `-H ${shellSingleQuote(`${key.trim()}:${value.trim()}`)}`,
  )
}

function regexEscapeChar(esc: string): string {
  switch (esc) {
    case 'd': return '0'
    case 'D': return 'x'
    case 'w': return 'a'
    case 'W': return '-'
    case 's': return ' '
    case 'S': return 'x'
    case 'n': return '\n'
    case 't': return '\t'
    case 'r': return '\r'
    default: return esc
  }
}

/** 为常见正则生成一个能命中的样例字符串（生成后用 RegExp 验证，失败回退 null）。 */
const MAX_REGEX_SAMPLE_LEN = 256
const MAX_REGEX_SAMPLE_DEPTH = 16

function sampleFromRegex(pattern: string): string | null {
  const src = pattern
  let i = 0
  const parseAtom = (depth: number): string => {
    if (depth > MAX_REGEX_SAMPLE_DEPTH || i >= src.length) return ''
    const ch = src[i]
    let base = ''
    if (ch === '^' || ch === '$') {
      i += 1
      return ''
    }
    if (ch === '[') {
      i += 1
      let negated = false
      if (src[i] === '^') {
        negated = true
        i += 1
      }
      let first = ''
      while (i < src.length && src[i] !== ']') {
        let c = src[i]
        i += 1
        if (c === '\\' && i < src.length) {
          c = regexEscapeChar(src[i])
          i += 1
        }
        if (src[i] === '-' && i + 1 < src.length && src[i + 1] !== ']') {
          i += 2
        }
        if (!first) first = c
      }
      if (src[i] === ']') i += 1
      base = negated ? 'x' : (first || 'a')
    } else if (ch === '(') {
      i += 1
      if (src[i] === '?') {
        i += 1
        if (src[i] === ':') i += 1
        else if (src[i] === 'P' && src[i + 1] === '<') {
          const end = src.indexOf('>', i)
          i = end >= 0 ? end + 1 : i
        } else if (src[i] === '<' && src[i + 1] !== '=' && src[i + 1] !== '!') {
          const end = src.indexOf('>', i)
          i = end >= 0 ? end + 1 : i
        }
      }
      base = parseAlt(')', depth + 1)
      if (src[i] === ')') i += 1
    } else if (ch === '.') {
      i += 1
      base = 'a'
    } else if (ch === '\\') {
      i += 1
      base = regexEscapeChar(src[i] ?? '')
      i += 1
    } else if (ch === '|' || ch === ')') {
      return ''
    } else {
      i += 1
      base = ch
    }
    let min = 1
    const q = src[i]
    if (q === '*') {
      min = 0
      i += 1
    } else if (q === '+') {
      i += 1
    } else if (q === '?') {
      min = 0
      i += 1
    } else if (q === '{') {
      const end = src.indexOf('}', i)
      if (end > i) {
        const m = /^(\d+)(?:,(\d*))?$/.exec(src.slice(i + 1, end))
        if (m) {
          min = Number(m[1])
          i = end + 1
        }
      }
    }
    const repeatCount = Math.min(Math.max(min, 0), 64)
    if (!base || repeatCount === 0) return ''
    return base.repeat(repeatCount).slice(0, MAX_REGEX_SAMPLE_LEN)
  }
  const parseAlt = (stop: string | undefined, depth: number): string => {
    if (depth > MAX_REGEX_SAMPLE_DEPTH) return ''
    let first: string | null = null
    let current = ''
    while (i < src.length && (!stop || src[i] !== stop)) {
      if (src[i] === '|') {
        i += 1
        if (first === null) first = current
        continue
      }
      const next = parseAtom(depth)
      if (current.length < MAX_REGEX_SAMPLE_LEN) {
        current = (current + next).slice(0, MAX_REGEX_SAMPLE_LEN)
      }
    }
    return first ?? current
  }
  try {
    const sample = parseAlt(undefined, 0)
    const jsPattern = pattern.replace(/\(\?P</g, '(?<')
    if (new RegExp(jsPattern, 'u').test(sample)) return sample
  } catch {
    /* fall through */
  }
  return null
}

/**
 * 把匹配条件值转成能命中该条件的字符串（用于复制命令的 Header / Query）。
 * equalTo/contains 用原值；exists 用空串；absent 返回 undefined；matches 生成样例；
 * notEqual/notContains 生成明显不同的值。
 */
export function matchConditionString(raw: unknown): string | undefined {
  if (raw === null || raw === undefined) return undefined
  if (typeof raw === 'string') return raw
  if (typeof raw === 'number' || typeof raw === 'boolean') return String(raw)
  if (typeof raw !== 'object' || Array.isArray(raw)) return undefined
  const obj = raw as Record<string, unknown>
  const op = typeof obj.operator === 'string' ? obj.operator : 'equalTo'
  if (op === 'absent') return undefined
  if (op === 'exists') return ''
  const value = obj.value
  if (value === undefined || value === null) return undefined
  const text = String(value)
  if (op === 'matches' || op === 'regex') return sampleFromRegex(text) ?? text
  if (op === 'notEqual') return `${text}_ne`
  if (op === 'notContains' || op === 'not_contains') return text.includes('q') ? 'w' : 'q'
  return text
}

/** 单个匹配条件的值（兼容 {operator, value} 条件对象）。 */
function matchConditionScalar(raw: unknown): unknown {
  if (
    raw
    && typeof raw === 'object'
    && !Array.isArray(raw)
    && 'value' in (raw as Record<string, unknown>)
  ) {
    return (raw as Record<string, unknown>).value
  }
  return raw
}

function splitMatchPath(path: string): string[] {
  const parts: string[] = []
  let cur = ''
  for (let i = 0; i < path.length; i += 1) {
    const ch = path[i]
    if (ch === '.') {
      if (cur) {
        parts.push(cur)
        cur = ''
      }
      continue
    }
    if (ch === '[') {
      if (cur) {
        parts.push(cur)
        cur = ''
      }
      const end = path.indexOf(']', i)
      if (end < 0) {
        cur += ch
        continue
      }
      const raw = path.slice(i + 1, end).replace(/^['"]|['"]$/g, '')
      if (raw) parts.push(raw)
      i = end
      continue
    }
    cur += ch
  }
  if (cur) parts.push(cur)
  return parts
}

const UNSAFE_PATH_KEYS = new Set(['__proto__', 'constructor', 'prototype'])
const MAX_MATCH_ARRAY_INDEX = 64

function setMatchPathValue(
  target: Record<string, unknown>,
  parts: string[],
  rawValue: unknown,
): void {
  if (parts.length === 0) return
  if (parts.some((seg) => UNSAFE_PATH_KEYS.has(seg))) return
  let node: Record<string, unknown> | unknown[] = target
  for (let i = 0; i < parts.length - 1; i += 1) {
    const seg = parts[i]
    const nextIsArray = /^\d+$/.test(parts[i + 1])
    if (Array.isArray(node)) {
      const idx = /^\d+$/.test(seg) ? Number(seg) : 0
      if (!Number.isInteger(idx) || idx < 0 || idx > MAX_MATCH_ARRAY_INDEX) return
      if (!node[idx] || typeof node[idx] !== 'object') node[idx] = nextIsArray ? [] : {}
      node = node[idx] as Record<string, unknown> | unknown[]
    } else {
      const current = Object.prototype.hasOwnProperty.call(node, seg) ? node[seg] : undefined
      if (!current || typeof current !== 'object' || Array.isArray(current) !== nextIsArray) {
        node[seg] = nextIsArray ? [] : {}
      }
      node = node[seg] as Record<string, unknown> | unknown[]
    }
  }
  const last = parts[parts.length - 1]
  const value = matchConditionScalar(rawValue)
  if (Array.isArray(node)) {
    const idx = /^\d+$/.test(last) ? Number(last) : 0
    if (!Number.isInteger(idx) || idx < 0 || idx > MAX_MATCH_ARRAY_INDEX) return
    node[idx] = value
  } else {
    node[last] = value
  }
}

/**
 * 把示例桩的 match_body 条件（`jsonpath:$.a.b` / `$.a.b` / `a.b`）还原成
 * 一份能命中该条件的 JSON 请求体，用于「复制 cURL / grpcurl」。
 * equalTo（默认）取 value；exists 填空串；absent 跳过；非等值算子尽力取 value。
 */
export function buildMatchBodyPayload(matchBody: unknown): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  if (!matchBody || typeof matchBody !== 'object' || Array.isArray(matchBody)) return out
  for (const [rawKey, rawValue] of Object.entries(matchBody as Record<string, unknown>)) {
    let key = rawKey.trim()
    if (key.startsWith('jsonpath:')) key = key.slice('jsonpath:'.length).trim()
    if (key.startsWith('$')) key = key.slice(1)
    if (key.startsWith('.')) key = key.slice(1)
    const parts = splitMatchPath(key)
    if (parts.length === 0) continue
    let value: unknown = rawValue
    if (rawValue && typeof rawValue === 'object' && !Array.isArray(rawValue)) {
      const obj = rawValue as Record<string, unknown>
      const op = typeof obj.operator === 'string' ? obj.operator : 'equalTo'
      if (op === 'absent') continue
      if (op === 'exists') value = ''
      else if (op === 'matches' || op === 'regex' || op === 'notEqual' || op === 'notContains' || op === 'not_contains') {
        value = matchConditionString(rawValue) ?? ''
      } else if ('value' in obj) value = obj.value
      else continue
    }
    setMatchPathValue(out, parts, value)
  }
  return out
}

/** 把模板路径 `/users/{id}` 中的 `{param}` 替换为 match_path_params 里的条件值（缺省仍为 1）。 */
export function resolvePathParamsInUrl(url: string, matchPathParams: unknown): string {
  if (
    !url
    || !matchPathParams
    || typeof matchPathParams !== 'object'
    || Array.isArray(matchPathParams)
  ) {
    return url
  }
  const params = matchPathParams as Record<string, unknown>
  return url.replace(/\{([^/}]+)\}/g, (_match, rawName: string) => {
    const name = rawName.trim()
    if (!Object.prototype.hasOwnProperty.call(params, name)) return '1'
    const resolved = matchConditionString(params[name])
    return resolved === undefined ? '' : encodeURIComponent(resolved)
  })
}

function toWebSocketUrl(url: string): string {
  if (url.startsWith('https://')) return `wss://${url.slice('https://'.length)}`
  if (url.startsWith('http://')) return `ws://${url.slice('http://'.length)}`
  return url
}

function parseGrpcEndpoint(url: string, spec?: GrpcMethodSpec | null): { hostPort: string; fullMethod: string } {
  let hostPort = ''
  let pathname = ''
  if (url) {
    try {
      const parsed = new URL(url)
      hostPort = parsed.host || ''
      pathname = parsed.pathname || ''
    } catch {
      const trimmed = url.replace(/^[a-z][a-z0-9+.-]*:\/\//i, '')
      const slash = trimmed.indexOf('/')
      const host = slash >= 0 ? trimmed.slice(0, slash) : trimmed
      pathname = slash >= 0 ? trimmed.slice(slash) : ''
      if (host && !host.includes(' ')) hostPort = host
    }
  }

  const specService = spec?.service?.trim() || ''
  const specMethod = spec?.method_name?.trim() || ''
  let fullMethod = specService && specMethod ? `${specService}/${specMethod}` : ''
  if (!fullMethod) {
    const segments = pathname.split('/').filter(Boolean)
    if (segments.length >= 2) {
      fullMethod = `${segments[segments.length - 2]}/${segments[segments.length - 1]}`
    } else if (segments.length === 1) {
      fullMethod = `${segments[0]}/${specMethod || 'Method'}`
    } else {
      fullMethod = `${specService || 'pkg.Service'}/${specMethod || 'Method'}`
    }
  }
  if (!hostPort) hostPort = '127.0.0.1:8000'
  return { hostPort, fullMethod }
}

export interface BuildProtocolCopyCommandOptions {
  protocol: ApiProtocol
  method: string
  url: string
  headers?: [string, string][]
  grpcSpec?: GrpcMethodSpec | null
  /** grpcurl -proto 的文件名（来自所选 .proto 资产；未传时省略该参数） */
  protoFileName?: string
  graphqlOperation?: string
  /** GraphQL variables（来自当前模板 match_body 的 jsonpath:$.variables.* 条件） */
  graphqlVariables?: Record<string, unknown>
  /** GraphQL query 文本（来自模板 match_body 的 query 条件；缺省按操作名生成） */
  graphqlQuery?: string
  /** 从模板 match_body 还原的请求体（HTTP/SSE/gRPC 复制命令优先使用，缺省 `{}`） */
  requestBody?: unknown
  projectCode?: string
}

export function extractProjectCodeFromUrl(url: string): string {
  if (!url) return ''
  let pathname = ''
  try {
    pathname = new URL(url, 'http://localhost').pathname
  } catch {
    return ''
  }
  const match = /^\/mock\/([^/]+)/.exec(pathname)
  if (!match) return ''
  const segment = match[1]
  if (!segment) return ''
  try {
    return decodeURIComponent(segment)
  } catch {
    return segment
  }
}

export function buildProtocolCopyCommand(opts: BuildProtocolCopyCommandOptions): string {
  const protocol = normalizeProtocol(opts.protocol)
  const method = (opts.method || protocolDefaultMethod(protocol)).toUpperCase()
  const url = opts.url || ''

  if (protocol === 'graphql') {
    const opName = (opts.graphqlOperation || '').trim()
    const explicitQuery = (opts.graphqlQuery || '').trim()
    const query = explicitQuery || (opName ? `query ${opName} { hello }` : 'query { hello }')
    const variables = opts.graphqlVariables ?? {}
    const variablesJson = JSON.stringify(variables)
    if (method === 'GET') {
      const parts = [
        'curl -i',
        '-G',
        shellSingleQuote(url),
        ...headerArgs(opts.headers),
        `--data-urlencode ${shellSingleQuote(`query=${query}`)}`,
      ]
      if (opName) {
        parts.push(`--data-urlencode ${shellSingleQuote(`operationName=${opName}`)}`)
      }
      if (Object.keys(variables).length > 0) {
        parts.push(`--data-urlencode ${shellSingleQuote(`variables=${variablesJson}`)}`)
      }
      return parts.join(' ')
    }
    const payload: Record<string, unknown> = { query }
    if (opName) payload.operationName = opName
    payload.variables = variables
    return [
      'curl -i',
      '-X POST',
      shellSingleQuote(url),
      ...headerArgs(opts.headers),
      `-H ${shellSingleQuote('Content-Type: application/json')}`,
      `-d ${shellSingleQuote(JSON.stringify(payload))}`,
    ].join(' ')
  }

  if (protocol === 'sse') {
    const parts = [
      'curl -N -i',
      `-X ${method}`,
      shellSingleQuote(url),
      `-H ${shellSingleQuote('Accept: text/event-stream')}`,
      ...headerArgs(opts.headers),
    ]
    if (method === 'POST') {
      const bodyText = opts.requestBody !== undefined ? JSON.stringify(opts.requestBody) : '{}'
      parts.push(
        `-H ${shellSingleQuote('Content-Type: application/json')}`,
        `-d ${shellSingleQuote(bodyText)}`,
      )
    }
    return parts.join(' ')
  }

  if (protocol === 'websocket') {
    return [
      'websocat',
      ...headerArgs(opts.headers),
      shellSingleQuote(toWebSocketUrl(url)),
    ].join(' ')
  }

  if (protocol === 'grpc') {
    const projectCode = (opts.projectCode || '').trim() || extractProjectCodeFromUrl(url)
    const grpcHeaders: [string, string][] = [...(opts.headers ?? [])]
    if (
      projectCode
      && !grpcHeaders.some(([key]) => key.toLowerCase() === 'x-simmock-project')
    ) {
      grpcHeaders.unshift(['x-simmock-project', projectCode])
    }
    const endpoint = parseGrpcEndpoint(url, opts.grpcSpec)
    const protoFileName = (opts.protoFileName || '').trim()
    const bodyText = opts.requestBody !== undefined ? JSON.stringify(opts.requestBody) : '{}'
    return [
      'grpcurl',
      '-plaintext',
      ...(protoFileName ? [`-proto ${shellSingleQuote(protoFileName)}`] : []),
      ...grpcHeaderArgs(grpcHeaders),
      `-d ${shellSingleQuote(bodyText)}`,
      shellSingleQuote(endpoint.hostPort),
      shellSingleQuote(endpoint.fullMethod),
    ].join(' ')
  }

  const parts = ['curl -i', `-X ${method}`, shellSingleQuote(url), ...headerArgs(opts.headers)]
  if (['POST', 'PUT', 'PATCH', 'DELETE'].includes(method)) {
    const bodyText = opts.requestBody !== undefined ? JSON.stringify(opts.requestBody) : '{}'
    parts.push(
      `-H ${shellSingleQuote('Content-Type: application/json')}`,
      `-d ${shellSingleQuote(bodyText)}`,
    )
  }
  return parts.join(' ')
}
