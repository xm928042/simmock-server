/**
 * 用户手册抽屉交互块解析与上下文构建纯函数（唯一真源）。
 *
 * 从 `ManualDrawer.vue` 拆出，确保 Node `--experimental-strip-types` 守卫脚本
 * 可脱离 Vue / axios 直接对真实中英文手册执行严格测试。
 */
import type { RequestCtx } from '@/api/template'

export type ManualBlockKind = 'live-template' | 'ai-prompt' | null

export interface LiveTemplateBlock {
  id: string
  code: string
  lang: string
  ctxJson: string | null
  requestCtx?: RequestCtx
  ctxError: string | null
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
