/**
 * 日志详情里的未命中诊断归一（`match_diagnostics`，后端 0088）：
 * 406 逐模板失败条件 + 404 的 project_not_found / method_not_matched /
 * path_not_matched / path_match_failed / path_not_evaluated。
 *
 * 后端只给分组 / 键名 / 算子 / 失败类别 / 未定义变量名，**绝不含值**
 * （期望值可能来自变量渲染出的密钥，实际值可能是调用方凭据）。这里再
 * 收一道：抽屉是排障最后一站，脏形态的期望表现是「少一块」，不是白屏——
 * 与 `stepsDetail` / `upstreamRefs` 的归一原则一致。
 */

export type MatchGroup = 'headers' | 'query' | 'body' | 'path'
export type MatchKind =
  | 'missing'
  | 'unexpected'
  | 'mismatch'
  | 'variable_undefined'
  | 'bad_expr'
export type MatchExampleReason = 'conditions_failed' | 'no_enabled_conditions'
/** 404 的细分原因与 406 共用同一列：抽屉与 AI 都走同一条渲染链路。 */
export type MatchDiagnosticsReason =
  | 'no_response_templates'
  | 'conditions_failed'
  | 'project_not_found'
  | 'method_not_matched'
  | 'path_not_matched'
  | 'path_match_failed'
  | 'path_not_evaluated'

export interface MatchConditionView {
  group: MatchGroup
  key: string
  operator: string
  kind: MatchKind
  missingVars: string[]
}

export type MatchBodyFormat =
  | 'json'
  | 'form_urlencoded'
  | 'multipart_form_data'
  | 'xml'
  | 'text'
  | 'empty'

export interface MatchExampleView {
  exampleId: string | number | null
  name: string | null
  isDefault: boolean
  mode: 'all' | 'any'
  reason: MatchExampleReason
  failed: MatchConditionView[]
  failedTruncated: boolean
}

export interface MatchDiagnosticsView {
  reason: MatchDiagnosticsReason
  examples: MatchExampleView[]
  truncated: boolean
  allowedMethods: string[]
  bodyFormat?: MatchBodyFormat | null
  contentType?: string | null
}

/** 与后端 `_GROUP_ALIASES` 同口径：历史/手写数据里的单数写法也认。 */
const GROUP_ALIASES: Record<string, MatchGroup> = {
  header: 'headers',
  headers: 'headers',
  query: 'query',
  qs: 'query',
  body: 'body',
  json: 'body',
  path: 'path',
  path_params: 'path',
}
const KINDS: ReadonlySet<string> = new Set([
  'missing', 'unexpected', 'mismatch', 'variable_undefined', 'bad_expr',
])
const EXAMPLE_REASONS: ReadonlySet<string> = new Set([
  'conditions_failed', 'no_enabled_conditions',
])
const API_REASONS: ReadonlySet<string> = new Set([
  'project_not_found', 'method_not_matched',
  'path_not_matched', 'path_match_failed', 'path_not_evaluated',
])
const BODY_FORMATS: ReadonlySet<string> = new Set([
  'json', 'form_urlencoded', 'multipart_form_data', 'xml', 'text', 'empty',
])
/** 与后端 MATCH_DIAG_MAX_EXAMPLES / MATCH_DIAG_MAX_CONDITIONS 同口径。 */
export const MATCH_DIAG_MAX_EXAMPLES = 5
export const MATCH_DIAG_MAX_CONDITIONS = 6
export const MATCH_DIAG_MAX_VARS = 4
export const MATCH_DIAG_MAX_METHODS = 10

function asRecord(value: unknown): Record<string, unknown> | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return null
  return value as Record<string, unknown>
}

function cleanText(value: unknown, limit = 120): string | null {
  if (typeof value !== 'string') return null
  const text = value.trim()
  return text ? text.slice(0, limit) : null
}

function cleanId(value: unknown): string | number | null {
  if (typeof value === 'number' && Number.isInteger(value) && value > 0) {
    return value
  }
  if (typeof value === 'string') {
    const trimmed = value.trim()
    if (trimmed && trimmed.length <= 64) return trimmed
  }
  return null
}

function cleanBodyFormat(value: unknown): MatchBodyFormat | null {
  if (typeof value !== 'string') return null
  const lower = value.trim().toLowerCase()
  return BODY_FORMATS.has(lower) ? (lower as MatchBodyFormat) : null
}

function cleanContentType(value: unknown): string | null {
  if (typeof value !== 'string') return null
  const media = value.split(';')[0]?.trim().toLowerCase() ?? ''
  if (!media || media.length > 128) return null
  if (!/^[a-z0-9.+-]+\/[a-z0-9.+-]+$/.test(media)) return null
  return media
}

function cleanMethods(value: unknown): string[] {
  if (!Array.isArray(value)) return []
  const out: string[] = []
  for (const item of value) {
    if (typeof item !== 'string') continue
    const method = item.trim().toUpperCase().slice(0, 10)
    if (!method || !/^[A-Z]+$/.test(method)) continue
    if (!out.includes(method)) out.push(method)
    if (out.length >= MATCH_DIAG_MAX_METHODS) break
  }
  return out
}

function cleanCondition(raw: unknown): MatchConditionView | null {
  const rec = asRecord(raw)
  if (!rec) return null
  const group = GROUP_ALIASES[String(rec.group ?? '').toLowerCase()]
  const key = cleanText(rec.key, 200)
  if (!group || !key) return null
  const kindRaw = String(rec.kind ?? '').toLowerCase()
  const kind = (KINDS.has(kindRaw) ? kindRaw : 'mismatch') as MatchKind
  const operator = cleanText(rec.operator, 40) ?? 'equalTo'
  const missingVars: string[] = []
  if (Array.isArray(rec.missing_vars)) {
    for (const item of rec.missing_vars) {
      const name = cleanText(item, 120)
      if (name && !missingVars.includes(name)) missingVars.push(name)
      if (missingVars.length >= MATCH_DIAG_MAX_VARS) break
    }
  }
  return { group, key, operator, kind, missingVars }
}

function cleanExample(raw: unknown): MatchExampleView | null {
  const rec = asRecord(raw)
  if (!rec) return null
  const reasonRaw = String(rec.reason ?? '').toLowerCase()
  if (!EXAMPLE_REASONS.has(reasonRaw)) return null
  const failed: MatchConditionView[] = []
  if (Array.isArray(rec.failed)) {
    for (const item of rec.failed) {
      const cond = cleanCondition(item)
      if (cond) failed.push(cond)
      if (failed.length >= MATCH_DIAG_MAX_CONDITIONS) break
    }
  }
  return {
    exampleId: cleanId(rec.example_id),
    name: cleanText(rec.name, 100),
    isDefault: rec.is_default === true,
    mode: rec.mode === 'any' ? 'any' : 'all',
    reason: reasonRaw as MatchExampleReason,
    failed,
    failedTruncated: rec.failed_truncated === true,
  }
}

/** 任何形态的 `match_diagnostics` → 视图模型；脏值降级为 null。 */
export function normalizeMatchDiagnostics(
  raw: unknown,
): MatchDiagnosticsView | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const rec = raw as Record<string, unknown>
  const hasReason = typeof rec.reason === 'string' && rec.reason.trim().length > 0
  const hasExamples = Array.isArray(rec.examples)
  // 遗留或命中日志（例如 `{"source":"stub"}` / `{"source":"miss"}`）不含 reason 与 examples，
  // 若强行归一会误判成「该接口还没有配置响应模板」；直接返回 null 隐藏诊断块。
  if (!hasReason && !hasExamples) return null
  const rawHasExamples = hasExamples && (rec.examples as unknown[]).length > 0
  const examples: MatchExampleView[] = []
  if (Array.isArray(rec.examples)) {
    for (const item of rec.examples) {
      const ex = cleanExample(item)
      if (ex) examples.push(ex)
      if (examples.length >= MATCH_DIAG_MAX_EXAMPLES) break
    }
  }
  const reasonRaw = String(rec.reason ?? '').toLowerCase()
  let reason: MatchDiagnosticsReason
  if (API_REASONS.has(reasonRaw)) {
    reason = reasonRaw as MatchDiagnosticsReason
  } else if (reasonRaw === 'no_response_templates') {
    reason = 'no_response_templates'
  } else {
    // 原始 examples 非空但全被丢弃（新 reason / 脏值）时，不能断言
    // 「一个模板都没有」——与后端 normalize 同口径。
    reason = examples.length || rawHasExamples
      ? 'conditions_failed'
      : 'no_response_templates'
  }
  const out: MatchDiagnosticsView = {
    reason,
    examples,
    truncated: rec.truncated === true,
    allowedMethods: cleanMethods(rec.allowed_methods),
  }
  const bodyFormat = cleanBodyFormat(rec.body_format)
  if (bodyFormat) out.bodyFormat = bodyFormat
  const contentType = cleanContentType(rec.content_type)
  if (contentType) out.contentType = contentType
  return out
}
