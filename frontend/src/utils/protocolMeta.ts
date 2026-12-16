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
  graphqlOperation?: string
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
    if (method === 'GET') {
      const parts = [
        'curl -i',
        '-G',
        shellSingleQuote(url),
        ...headerArgs(opts.headers),
        `--data-urlencode ${shellSingleQuote('query=query { hello }')}`,
      ]
      if (opts.graphqlOperation) {
        parts.push(`--data-urlencode ${shellSingleQuote(`operationName=${opts.graphqlOperation}`)}`)
      }
      return parts.join(' ')
    }
    const payload: Record<string, unknown> = { query: 'query { hello }' }
    if (opts.graphqlOperation) payload.operationName = opts.graphqlOperation
    payload.variables = {}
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
      parts.push(
        `-H ${shellSingleQuote('Content-Type: application/json')}`,
        `-d ${shellSingleQuote('{}')}`,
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
    return [
      'grpcurl',
      '-plaintext',
      ...headerArgs(grpcHeaders),
      `-d ${shellSingleQuote('{}')}`,
      shellSingleQuote(endpoint.hostPort),
      shellSingleQuote(endpoint.fullMethod),
    ].join(' ')
  }

  const parts = ['curl -i', `-X ${method}`, shellSingleQuote(url), ...headerArgs(opts.headers)]
  if (['POST', 'PUT', 'PATCH', 'DELETE'].includes(method)) {
    parts.push(
      `-H ${shellSingleQuote('Content-Type: application/json')}`,
      `-d ${shellSingleQuote('{}')}`,
    )
  }
  return parts.join(' ')
}
