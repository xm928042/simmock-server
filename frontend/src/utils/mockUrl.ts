/**
 * Mock URL 拼接工具。
 *
 * **所有 mock 请求都由 `/mock/{project_code}/{api_path}` 命中**，项目 code
 * 就是 URL 命名空间；项目没有其它前缀字段。
 * 保证「接口详情复制的 URL / 试一试默认地址 / cURL 命令」三处一致。
 */

export interface MockUrlProject {
  code: string
}

/** 保证路径以 "/" 开头，且末尾不带多余 "/"。 */
function normalizePath(p: string | null | undefined): string {
  if (!p) return ''
  const withSlash = p.startsWith('/') ? p : `/${p}`
  return withSlash.replace(/\/+$/, '')
}

/** 获取当前站点 origin，SSR / 测试环境下退化为空串。 */
function currentOrigin(): string {
  if (typeof window !== 'undefined' && window.location?.origin) {
    return window.location.origin
  }
  return ''
}

/**
 * 拼出可访问的 mock URL：`origin + /mock/{code} + api_path`。
 *
 * 用于「接口详情顶部展示的 mock URL」「复制到剪贴板」「cURL 命令」。
 */
export function buildMockUrl(
  project: MockUrlProject | null | undefined,
  apiPath: string | null | undefined,
): string {
  if (!project) return ''
  const origin = currentOrigin()
  const codePart = `/mock/${project.code}`
  const path = normalizePath(apiPath)
  return `${origin}${codePart}${path}`
}

/**
 * 试一试基础 URL：`origin + /mock/{code}`（不含 api path）。
 *
 * 试一试里 path 由用户自由填，这里只给前缀。
 */
export function buildMockBaseUrl(
  project: MockUrlProject | null | undefined,
): string {
  if (!project) return ''
  const origin = currentOrigin()
  return `${origin}/mock/${project.code}`
}

/** gRPC 客户端端点显示值：`host:port`（无 scheme / 路径）；无 origin 时回退 `127.0.0.1:8000`。 */
export function buildGrpcEndpointUrl(origin?: string): string {
  const raw = origin ?? currentOrigin()
  if (!raw) return '127.0.0.1:8000'
  try {
    return new URL(raw).host
  } catch {
    const trimmed = raw.replace(/^[a-z][a-z0-9+.-]*:\/\//i, '').replace(/\/.*$/, '')
    return trimmed || '127.0.0.1:8000'
  }
}

/** WebSocket 协议下把 http(s):// 换成 ws(s)://；无协议前缀（空 origin）保持原样。 */
function protocolSchemeUrl(url: string, protocol?: string | null): string {
  if (!url) return url
  if ((protocol || '').toLowerCase() === 'websocket') {
    if (url.startsWith('https://')) return `wss://${url.slice('https://'.length)}`
    if (url.startsWith('http://')) return `ws://${url.slice('http://'.length)}`
  }
  return url
}

/** 按协议调整 mock URL：websocket 使用 ws:// / wss://，其余保持原样。 */
export function buildProtocolMockUrl(
  project: MockUrlProject | null | undefined,
  apiPath: string | null | undefined,
  protocol?: string | null,
): string {
  return protocolSchemeUrl(buildMockUrl(project, apiPath), protocol)
}

/** 按协议调整 mock 基础 URL：websocket 使用 ws:// / wss://，其余保持原样。 */
export function buildProtocolBaseUrl(
  project: MockUrlProject | null | undefined,
  protocol?: string | null,
): string {
  return protocolSchemeUrl(buildMockBaseUrl(project), protocol)
}
