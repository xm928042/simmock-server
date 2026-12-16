/**
 * 预览/校验 marker 的显示判定（纯函数，可单测）。
 *
 * 背景：
 * 模板里 `${...}` 写在引号外时（如 `"ZSW_ID": ${faker.address()}`），
 * 原始文本不是合法 JSON，`validate` 会报 `json_parse_error` 并画满红线，
 * 但**渲染结果是合法 JSON、真跑 200** —— 属于误报，应该抑制。
 * 反过来，真坏 JSON（缺逗号/尾逗号/截断）的 preview 也可能返回 ok
 * （后端静默回退文本模式），但真跑会 500 —— 这类**不能**抑制。
 * `orphan_branch_key` / `set_not_first` / `sibling_key_dropped` 这类
 * 「引擎静默丢键」的 error，preview 永远看不到，是 validate 存在的意义
 * 任何情况下都要显示。
 *
 * 所以判据是「**只看 json_parse_error，且要求渲染结果本身是合法 JSON**」，
 * 不是简单的「preview.ok 就全清」。
 */

import { headerEntryEnabled } from './httpBodyFormat.ts'

export interface MarkerLike {
  severity: 'warning' | 'error'
  message: string
  code?: string
  line?: number
  column?: number
  endLine?: number
  endColumn?: number
}

export interface PreviewLike {
  ok?: boolean
  mode?: string
  output?: string | null
}

/**
 * 推导响应模板实际是否走 JSON 渲染与 JSON 语法校验。
 *
 * 与后端保持同一优先级：
 * 1) 非 JSON 的显式响应格式（text / xml / html / asset）永远返回 false；
 * 2) 当格式为空或 json 时，读取首个启用的 Content-Type 响应头（跳过 enabled:false）；
 *    - 若为非空静态值（不含 `${`），仅 `application/json` 或 `*+json` 返回 true；
 *    - 否则（无启用头、空串或含 `${` 动态表达式）返回 true。
 */
export function resolveEffectiveIsJson(
  responseFormat: string | null | undefined,
  responseHeaders?: Record<string, unknown> | null,
): boolean {
  const fmt = String(responseFormat || '').trim().toLowerCase()
  if (fmt === 'asset') return false
  if (fmt !== '' && fmt !== 'json') return false

  const headers = responseHeaders || {}
  for (const [k, v] of Object.entries(headers)) {
    if (k.toLowerCase() !== 'content-type') continue
    if (!headerEntryEnabled(v)) continue
    const rawVal = typeof v === 'string' ? v : String((v as { value?: unknown } | null)?.value ?? '')
    const trimmed = rawVal.trim()
    if (!trimmed || trimmed.includes('${')) return true
    const mime = trimmed.toLowerCase().split(';', 1)[0].trim()
    return mime === 'application/json' || mime.endsWith('+json')
  }
  return true
}

/** 渲染结果是否是合法 JSON（空/非字符串一律 false） */
export function isRenderOutputValidJson(output: string | null | undefined): boolean {
  if (typeof output !== 'string') return false
  const t = output.trim()
  if (!t) return false
  try {
    JSON.parse(t)
    return true
  } catch {
    return false
  }
}

/**
 * 决定哪些 marker 要显示。
 *
 * @param markers     validate + preview 合并后的候选 marker
 * @param preview     预览结果（ok / mode / output）
 * @param responseFormat 当前模板格式（只有 json 才谈得上「引号外占位符」误报）
 */
export function filterMarkersForDisplay(
  markers: MarkerLike[],
  preview: PreviewLike | null | undefined,
  responseFormat: string,
): MarkerLike[] {
  const clean = !!preview?.ok
  const outputIsJson = isRenderOutputValidJson(preview?.output)
  return markers.filter((m) => {
    // warning 永远保留
    if (m.severity === 'warning') return true
    // 只有「模板文本不是合法 JSON」这一种误报才可能被抑制
    const code = String(m.code || '')
    if (code !== 'json_parse_error' && code !== 'template.invalid_json') return true
    // 预览失败 / 非 JSON 格式 → 照常显示
    if (!clean || responseFormat !== 'json') return true
    // 渲染结果必须是合法 JSON（真跑才会成功）→ 才能认定这条 parse 错是误报
    return !outputIsJson
  })
}
