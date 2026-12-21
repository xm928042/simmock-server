/**
 * 用户手册抽屉交互块解析与上下文构建纯函数（唯一真源）。
 *
 * 从 `ManualDrawer.vue` 拆出，确保 Node `--experimental-strip-types` 守卫脚本
 * 可脱离 Vue / axios 直接对真实中英文手册执行严格测试。
 */
import type { FakerLocale, RequestCtx } from '@/api/template'

/**
 * 与 `simmock-faker` 内嵌 12 语种保持一致的前端兜底表（纯 ASCII，避免硬编码中文文案）。
 * 抽屉打开 / 项目列表挂载时先用它首屏渲染下拉选项，待 `/api/template/faker/locales`
 * 返回后以服务端响应（含本地化中文 `label`）为准刷新。
 */
export const EMBEDDED_FAKER_LOCALE_FALLBACKS: readonly FakerLocale[] = [
  { code: 'zh_CN', label: 'Simplified Chinese', label_en: 'Simplified Chinese', native: 'zh-CN', short: 'zh', deprecated: '' },
  { code: 'zh_TW', label: 'Traditional Chinese', label_en: 'Traditional Chinese', native: 'zh-TW', short: 'zh_tw', deprecated: '' },
  { code: 'en', label: 'English (Neutral)', label_en: 'English (Neutral)', native: 'English', short: 'en', deprecated: '' },
  { code: 'en_US', label: 'English (United States)', label_en: 'English (United States)', native: 'English (US)', short: 'en_us', deprecated: '' },
  { code: 'en_GB', label: 'English (United Kingdom)', label_en: 'English (United Kingdom)', native: 'English (UK)', short: 'en_gb', deprecated: '' },
  { code: 'ja_JP', label: 'Japanese', label_en: 'Japanese', native: 'ja-JP', short: 'ja', deprecated: '' },
  { code: 'ko_KR', label: 'Korean', label_en: 'Korean', native: '한국어', short: 'ko', deprecated: '' },
  { code: 'de_DE', label: 'German', label_en: 'German', native: 'Deutsch', short: 'de', deprecated: '' },
  { code: 'fr_FR', label: 'French', label_en: 'French', native: 'Français', short: 'fr', deprecated: '' },
  { code: 'es_ES', label: 'Spanish', label_en: 'Spanish', native: 'Español', short: 'es', deprecated: '' },
  { code: 'pt_BR', label: 'Portuguese (Brazil)', label_en: 'Portuguese (Brazil)', native: 'Português (Brasil)', short: 'pt', deprecated: '' },
  { code: 'ru_RU', label: 'Russian', label_en: 'Russian', native: 'Русский', short: 'ru', deprecated: '' },
]

export type ManualBlockKind = 'live-template' | 'ai-prompt' | null
export type LiveFakerLocaleMode = 'none' | 'multi' | 'zh_CN_only'

const CN_ONLY_FAKER_METHODS = new Set([
  'id_card_cn',
  'bank_card_cn',
  'plate_cn',
  'uscc',
  'mobile',
])

/**
 * 判断 `live-template` 代码块对 `faker.*` 语种的依赖模式：
 * - `none`：不含受当前项目/预览语种影响的 `faker.<method>`（含仅使用固定前缀如 `faker_en.*`）
 * - `zh_CN_only`：包含中国大陆校验位专用方法（`id_card_cn` / `bank_card_cn` / `plate_cn` / `uscc` / `mobile`）
 * - `multi`：包含通用 `faker.*` 方法或 `faker.locale`，支持在 12 语种间实时切换
 */
export function detectLiveFakerLocaleMode(code: string): LiveFakerLocaleMode {
  const matches = code.matchAll(/\bfaker\.([a-z_][a-z0-9_]*)\b/gi)
  let hasDynamicFaker = false
  for (const m of matches) {
    const member = m[1].toLowerCase()
    if (CN_ONLY_FAKER_METHODS.has(member)) {
      return 'zh_CN_only'
    }
    hasDynamicFaker = true
  }
  return hasDynamicFaker ? 'multi' : 'none'
}

export interface LiveTemplateBlock {
  id: string
  code: string
  lang: string
  ctxJson: string | null
  requestCtx?: RequestCtx
  ctxError: string | null
  fakerLocaleMode: LiveFakerLocaleMode
}

export interface AiPromptBlock {
  id: string
  prompt: string
}

export function classifyFenceLang(lang?: string | null): ManualBlockKind {
  const tokens = (lang ?? '').trim().toLowerCase().split(/\s+/).filter(Boolean)
  if (tokens.includes('live-template')) return 'live-template'
  if (tokens.includes('ai-prompt')) return 'ai-prompt'
  return null
}

/**
 * 扫描 Markdown 中所有围栏代码块，提取与每个 `live-template` 块按文档顺序
 * 一一对应的前置 `<!-- live-ctx: {...} -->` JSON 字符串。
 * 若注释与代码块之间夹杂非空正文或其它围栏块，则重置 `pendingCtx` 避免错配。
 */
export function extractLiveTemplateCtxSequence(markdown: string): Array<string | null> {
  const result: Array<string | null> = []
  const lines = markdown.split(/\r?\n/)
  let inFence = false
  let fenceChar = ''
  let fenceLen = 0
  let pendingCtx: string | null = null

  for (const line of lines) {
    if (inFence) {
      const closeMatch = line.match(/^\s*(`{3,}|~{3,})\s*$/)
      if (closeMatch && closeMatch[1][0] === fenceChar && closeMatch[1].length >= fenceLen) {
        inFence = false
      }
      continue
    }

    const ctxMatch = line.match(/^\s*<!--\s*live-ctx\s*:\s*(\{[\s\S]*?\})\s*-->\s*$/i)
    if (ctxMatch) {
      pendingCtx = ctxMatch[1].trim()
      continue
    }

    const openMatch = line.match(/^\s*(`{3,}|~{3,})(.*)$/)
    if (openMatch) {
      const marker = openMatch[1]
      const info = openMatch[2] ?? ''
      if (classifyFenceLang(info) === 'live-template') {
        result.push(pendingCtx)
      }
      pendingCtx = null
      inFence = true
      fenceChar = marker[0]
      fenceLen = marker.length
      continue
    }

    if (line.trim() !== '') {
      pendingCtx = null
    }
  }

  return result
}

const ALLOWED_BODY_FORMATS = new Set<NonNullable<RequestCtx['body_format']>>([
  'none',
  'raw',
  'urlencoded',
  'form_data',
])

const ALLOWED_RAW_TYPES = new Set<NonNullable<RequestCtx['body_raw_type']>>([
  'json',
  'text',
  'xml',
])

function isPlainRecord(val: unknown): val is Record<string, any> {
  return Boolean(val) && typeof val === 'object' && !Array.isArray(val)
}

/**
 * 将 `<!-- live-ctx: {...} -->` 中的 JSON 白名单解析为只读预览 `RequestCtx`。
 * 严禁透传 `project_id` / `api_id` 等敏感或持久变量上下文。
 */
export function parseLiveCtxToRequest(
  rawJson: string | null,
): { request?: RequestCtx; error: string | null } {
  if (!rawJson || !rawJson.trim()) {
    return { request: undefined, error: null }
  }
  let parsed: unknown
  try {
    parsed = JSON.parse(rawJson)
  } catch {
    return { request: undefined, error: 'invalid_ctx_json' }
  }
  if (!isPlainRecord(parsed)) {
    return { request: undefined, error: 'invalid_ctx_json' }
  }

  const request: RequestCtx = {}
  if (typeof parsed.method === 'string' && parsed.method.trim()) {
    request.method = parsed.method.trim()
  }
  if (typeof parsed.path === 'string' && parsed.path.trim()) {
    request.path = parsed.path.trim()
  }
  if (isPlainRecord(parsed.headers)) {
    request.headers = parsed.headers
  }
  if (isPlainRecord(parsed.query)) {
    request.query = parsed.query
  }
  if (isPlainRecord(parsed.path_params)) {
    request.path_params = parsed.path_params
  }
  if (typeof parsed.client_ip === 'string' && parsed.client_ip.trim()) {
    request.client_ip = parsed.client_ip.trim()
  }
  if (typeof parsed.protocol === 'string' && parsed.protocol.trim()) {
    request.protocol = parsed.protocol.trim()
  }
  if (parsed.body !== undefined && parsed.body !== null) {
    request.body = typeof parsed.body === 'string' ? parsed.body : JSON.stringify(parsed.body)
  }
  if (
    typeof parsed.body_format === 'string'
    && ALLOWED_BODY_FORMATS.has(parsed.body_format as NonNullable<RequestCtx['body_format']>)
  ) {
    request.body_format = parsed.body_format as NonNullable<RequestCtx['body_format']>
  }
  if (
    typeof parsed.body_raw_type === 'string'
    && ALLOWED_RAW_TYPES.has(parsed.body_raw_type as NonNullable<RequestCtx['body_raw_type']>)
  ) {
    request.body_raw_type = parsed.body_raw_type as NonNullable<RequestCtx['body_raw_type']>
  }
  if (Array.isArray(parsed.body_rows)) {
    request.body_rows = parsed.body_rows
      .filter((row): row is { key: string; value: string; enabled?: boolean; type?: string } =>
        isPlainRecord(row) && typeof row.key === 'string' && typeof row.value === 'string')
      .map((row) => ({
        key: row.key,
        value: row.value,
        enabled: typeof row.enabled === 'boolean' ? row.enabled : undefined,
        type: typeof row.type === 'string' ? row.type : undefined,
      }))
  }

  return { request, error: null }
}

/** 若输出为 JSON（或显式 JSON 模式），则缩进美化；否则保持原样文本。 */
export function formatPreviewOutput(output: string, mode?: string): string {
  const trimmed = output.trim()
  if (mode === 'json' || trimmed.startsWith('{') || trimmed.startsWith('[')) {
    try {
      return JSON.stringify(JSON.parse(output), null, 2)
    } catch {
      return output
    }
  }
  return output
}

export interface DescribedLiveRequest {
  method: string
  path: string
  protocol: string | null
  clientIp: string | null
  query: Record<string, string>
  headers: Record<string, string>
  pathParams: Record<string, string>
  body: string | null
  bodyPretty: string | null
  bodyIsJson: boolean
  hasCustomInput: boolean
}

function toStringRecord(input?: Record<string, unknown>): Record<string, string> {
  const out: Record<string, string> = {}
  if (!input) return out
  for (const [k, v] of Object.entries(input)) {
    if (!k.trim()) continue
    out[k] = typeof v === 'string' ? v : (v == null ? '' : String(v))
  }
  return out
}

function formatMaybeJsonBody(raw: string): { pretty: string; isJson: boolean } {
  const trimmed = raw.trim()
  if (trimmed.startsWith('{') || trimmed.startsWith('[')) {
    try {
      return { pretty: JSON.stringify(JSON.parse(trimmed), null, 2), isJson: true }
    } catch {
      return { pretty: raw, isJson: false }
    }
  }
  return { pretty: raw, isJson: false }
}

/** 将 `RequestCtx` 规范化为可读摘要，供手册展开面板与 cURL 生成共用。 */
export function describeLiveRequest(request?: RequestCtx): DescribedLiveRequest {
  const query = toStringRecord(request?.query)
  const headers = toStringRecord(request?.headers)
  const pathParams = toStringRecord(request?.path_params)
  const protocol = request?.protocol?.trim() || null
  const clientIp = request?.client_ip?.trim() || null
  const activeRows = (request?.body_rows ?? []).filter((r) => r.enabled !== false && r.key)
  let body: string | null = typeof request?.body === 'string' && request.body.length > 0
    ? request.body
    : null
  if (!body && activeRows.length > 0) {
    const params = new URLSearchParams()
    for (const row of activeRows) params.append(row.key, row.value)
    body = params.toString()
  }
  const hasBody = body !== null
  const isGraphql = protocol?.toLowerCase() === 'graphql'
  const method = (request?.method?.trim() || (hasBody || isGraphql ? 'POST' : 'GET')).toUpperCase()
  const path = request?.path?.trim() || (isGraphql ? '/mock/<project>/graphql' : '/mock/<project>/<api>')
  const bodyMeta = body ? formatMaybeJsonBody(body) : null
  const hasCustomInput = Boolean(
    request?.method
    || request?.path
    || protocol
    || clientIp
    || Object.keys(query).length > 0
    || Object.keys(headers).length > 0
    || Object.keys(pathParams).length > 0
    || hasBody,
  )
  return {
    method,
    path,
    protocol,
    clientIp,
    query,
    headers,
    pathParams,
    body,
    bodyPretty: bodyMeta?.pretty ?? null,
    bodyIsJson: bodyMeta?.isJson ?? false,
    hasCustomInput,
  }
}

function shellSingleQuote(value: string): string {
  return `'${value.replace(/'/g, `'\\''`)}'`
}

/** 基于 `RequestCtx` 生成 POSIX 单引号安全转义的多行 `curl` 示例命令。 */
export function buildLiveRequestCurl(request?: RequestCtx, origin?: string): string {
  const desc = describeLiveRequest(request)
  const baseOrigin = (origin?.trim() || 'https://mock.example.com').replace(/\/+$/, '')
  const pathPart = desc.path.startsWith('/') ? desc.path : `/${desc.path}`
  const qs = new URLSearchParams()
  for (const [k, v] of Object.entries(desc.query)) {
    qs.append(k, v)
  }
  const queryStr = qs.toString()
  const fullUrl = `${baseOrigin}${pathPart}${queryStr ? `?${queryStr}` : ''}`

  const lines: string[] = [`curl -X ${desc.method} ${shellSingleQuote(fullUrl)}`]
  const hasContentType = Object.keys(desc.headers).some((k) => k.toLowerCase() === 'content-type')
  if (desc.body && desc.bodyIsJson && !hasContentType) {
    lines.push(`  -H ${shellSingleQuote('Content-Type: application/json')}`)
  }
  for (const [k, v] of Object.entries(desc.headers)) {
    lines.push(`  -H ${shellSingleQuote(`${k}: ${v}`)}`)
  }
  if (desc.body) {
    lines.push(`  -d ${shellSingleQuote(desc.body)}`)
  }
  return lines.join(' \\\n')
}

export interface PreviewHeaderRow {
  name: string
  value: string
}

export interface PreviewMetaRow {
  key: 'locale' | 'mode'
  value: string
}

export interface PreviewHeaderSummary {
  headers: PreviewHeaderRow[]
  metaRows: PreviewMetaRow[]
}

/** 构建预览结果「响应头」Tab 所需的结构化行。 */
export function buildPreviewHeaderRows(meta: {
  mode?: string
  contentType?: string | null
  responseHeaders?: Record<string, string> | null
  fakerLocale?: string | null
  fakerLocaleLabel?: string | null
}): PreviewHeaderSummary {
  const mode = (meta.mode ?? 'json').trim().toLowerCase() || 'json'
  const fallbackCt = mode === 'json'
    ? 'application/json; charset=utf-8'
    : mode === 'asset'
      ? 'application/octet-stream'
      : 'text/plain; charset=utf-8'

  const headers: PreviewHeaderRow[] = []
  let hasContentType = false
  if (meta.responseHeaders) {
    for (const [name, value] of Object.entries(meta.responseHeaders)) {
      if (!name.trim()) continue
      if (name.toLowerCase() === 'content-type') hasContentType = true
      headers.push({ name, value })
    }
  }
  if (!hasContentType) {
    headers.unshift({ name: 'Content-Type', value: meta.contentType?.trim() || fallbackCt })
  }

  const metaRows: PreviewMetaRow[] = []
  if (meta.fakerLocale?.trim()) {
    const code = meta.fakerLocale.trim()
    const display = meta.fakerLocaleLabel?.trim()
      ? `${meta.fakerLocaleLabel.trim()} (${code})`
      : code
    metaRows.push({ key: 'locale', value: display })
  }
  metaRows.push({ key: 'mode', value: mode })

  return { headers, metaRows }
}

/** 将响应头摘要格式化为纯文本，供「复制结果」在响应头 Tab 下使用。 */
export function formatPreviewHeadersText(meta: {
  mode?: string
  contentType?: string | null
  responseHeaders?: Record<string, string> | null
  fakerLocale?: string | null
  fakerLocaleLabel?: string | null
}): string {
  const { headers, metaRows } = buildPreviewHeaderRows(meta)
  const lines = headers.map((h) => `${h.name}: ${h.value}`)
  for (const row of metaRows) {
    lines.push(`# ${row.key}: ${row.value}`)
  }
  return lines.join('\n')
}
