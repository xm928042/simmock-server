/**
 * Shared normalization and contract helpers for Data Bank operations,
 * two-hop write previews, HTTP config serialization, and Redis write hints.
 *
 * Pure module (zero Vue/Element Plus imports) so Node `--experimental-strip-types`
 * tests can exercise real backend response fixtures directly.
 */
import type { BodyFormRowWire } from './httpBodyFormat.ts'

export interface NormalizedWritePreview {
  needs_confirmation: boolean
  confirm_token: string | null
  confirm_expires_at: string | null
  preview_sql: string | null
  estimated_rows: number | null
}

export interface NormalizedOperationResult {
  operation_key?: string
  op_type: string
  duration_ms: number
  status_code: number
  result: unknown
  result_json: unknown
  capture: Record<string, unknown>
  capture_skipped: number
  written_vars?: Record<string, unknown>
  skipped_vars?: { name: string; set_slug?: string; reason: string }[]
  preview_only: boolean
  need_confirm: boolean
  confirm_token: string | null
  confirm_expires_at: string | null
  preview_sql: string | null
  estimated_rows: number | null
  affected_rows: number | null
  count_unavailable: boolean
  write_preview: NormalizedWritePreview
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null
}

function asFiniteNumber(value: unknown): number | null {
  if (typeof value === 'number' && Number.isFinite(value)) return value
  if (typeof value === 'string' && value.trim() !== '') {
    const n = Number(value)
    if (Number.isFinite(n)) return n
  }
  return null
}

function asStringOrNull(value: unknown): string | null {
  return typeof value === 'string' && value.trim() !== '' ? value : null
}

/** Canonicalizes operation type names so HTTP operations always use `http_call`. */
export function normalizeOpType(rawType: unknown): string {
  const s = typeof rawType === 'string' ? rawType.trim().toLowerCase() : ''
  if (s === 'http_request' || s === 'http_call') return 'http_call'
  if (s === 'redis_cmd') return 'redis_cmd'
  return s || 'db_query'
}

/**
 * Normalizes both `/bank-operations/preview` and `/bank-operations/{id}/execute`
 * responses across legacy and unified server payload shapes.
 */
export function normalizeOperationResult(raw: unknown): NormalizedOperationResult {
  const obj = asRecord(raw) ?? {}
  const opType = normalizeOpType(obj.op_type)
  const wp = asRecord(obj.write_preview)

  const previewOnly = Boolean(obj.preview_only)
  const needConfirm = Boolean(
    wp?.needs_confirmation ?? obj.needs_confirmation ?? obj.need_confirm ?? false,
  )
  const confirmToken = asStringOrNull(wp?.confirm_token ?? obj.confirm_token)
  const confirmExpiresAt = asStringOrNull(wp?.confirm_expires_at ?? obj.confirm_expires_at)
  const previewSql = typeof (wp?.preview_sql ?? obj.preview_sql) === 'string'
    ? String(wp?.preview_sql ?? obj.preview_sql)
    : null
  const estimatedRows = asFiniteNumber(
    wp?.estimated_rows ?? obj.estimated_rows ?? obj.affected_rows,
  )

  const existingResult = obj.result !== undefined && obj.result !== null
    ? obj.result
    : (obj.result_json !== undefined ? obj.result_json : null)

  let result: unknown = existingResult
  if (opType === 'http_call' && (result === null || result === undefined)) {
    const hasTopLevelHttp = 'status_code' in obj
      || 'status' in obj
      || 'final_url' in obj
      || 'headers' in obj
      || 'body' in obj
    if (hasTopLevelHttp && !needConfirm && !previewOnly) {
      result = {
        status_code: asFiniteNumber(obj.status_code ?? obj.status) ?? 200,
        final_url: obj.final_url ?? null,
        headers: asRecord(obj.headers) ?? {},
        body: obj.body ?? null,
      }
    }
  }

  const resultObj = asRecord(result)
  const rawStatus = asFiniteNumber(
    obj.status_code ?? obj.status ?? resultObj?.status_code ?? resultObj?.status,
  )
  const statusCode = rawStatus ?? 200

  const captureObj = asRecord(obj.capture ?? obj.captured_vars) ?? {}
  const captureSkipped = asFiniteNumber(obj.capture_skipped) ?? 0
  const durationMs = asFiniteNumber(obj.duration_ms ?? resultObj?.duration_ms) ?? 0

  const normalized: NormalizedOperationResult = {
    ...(typeof obj.operation_key === 'string' ? { operation_key: obj.operation_key } : {}),
    op_type: opType,
    duration_ms: durationMs,
    status_code: statusCode,
    result,
    result_json: obj.result_json !== undefined ? obj.result_json : result,
    capture: captureObj,
    capture_skipped: captureSkipped,
    preview_only: previewOnly,
    need_confirm: needConfirm,
    confirm_token: confirmToken,
    confirm_expires_at: confirmExpiresAt,
    preview_sql: previewSql,
    estimated_rows: estimatedRows,
    affected_rows: estimatedRows,
    count_unavailable: Boolean(obj.count_unavailable ?? (needConfirm && estimatedRows === null)),
    write_preview: {
      needs_confirmation: needConfirm,
      confirm_token: confirmToken,
      confirm_expires_at: confirmExpiresAt,
      preview_sql: previewSql,
      estimated_rows: estimatedRows,
    },
  }

  if (obj.written_vars && typeof obj.written_vars === 'object' && !Array.isArray(obj.written_vars)) {
    normalized.written_vars = obj.written_vars as Record<string, unknown>
  }
  if (Array.isArray(obj.skipped_vars)) {
    normalized.skipped_vars = obj.skipped_vars as { name: string; set_slug?: string; reason: string }[]
  }
  return normalized
}

export interface HttpConfigInput {
  http_method?: string | null
  http_url?: string | null
  http_query?: Record<string, string> | null
  http_headers?: Record<string, string> | null
  http_body?: string | null
  http_body_format?: 'none' | 'urlencoded' | 'raw' | 'form_data' | 'binary' | null
  http_raw_type?: 'json' | 'text' | 'xml' | null
  http_urlencoded?: BodyFormRowWire[] | Record<string, string> | null
  http_form_data?: BodyFormRowWire[] | null
  http_body_asset_id?: string | null
  http_follow_redirects?: boolean | null
  timeout_ms?: number | null
}

/** Converts enabled wire rows to a flat key/value object for backend `urlencoded` serialization. */
export function urlencodedToMap(
  input: BodyFormRowWire[] | Record<string, string> | null | undefined,
): Record<string, string> | null {
  if (!input) return null
  if (!Array.isArray(input)) return { ...input }
  const out: Record<string, string> = {}
  for (const row of input) {
    if (!row || row.enabled === false) continue
    const k = String(row.key ?? '').trim()
    if (!k) continue
    out[k] = String(row.value ?? '')
  }
  return out
}

/** Converts backend `urlencoded` object or legacy array back into wire rows for form editing. */
export function urlencodedFromBackend(input: unknown): BodyFormRowWire[] | null {
  if (!input) return null
  if (Array.isArray(input)) return input as BodyFormRowWire[]
  const obj = asRecord(input)
  if (!obj) return null
  return Object.entries(obj).map(([key, value]) => ({
    key,
    value: value == null ? '' : String(value),
    enabled: true,
    type: 'text',
    asset_id: null,
  }))
}

/**
 * Builds `http_config` aligned with backend/Core fields (`query`, `body_format`,
 * `form_data`, `urlencoded`, `timeout_ms`). Does not duplicate params already in `http_url`.
 */
export function buildNormalizedHttpConfig(
  payload: HttpConfigInput,
): Record<string, unknown> | undefined {
  const hasHttpFields = payload.http_method !== undefined
    || payload.http_url !== undefined
    || payload.http_query !== undefined
    || payload.http_headers !== undefined
    || payload.http_body !== undefined
    || payload.http_body_format !== undefined
    || payload.http_raw_type !== undefined
    || payload.http_urlencoded !== undefined
    || payload.http_form_data !== undefined
    || payload.http_body_asset_id !== undefined
    || payload.http_follow_redirects !== undefined
  if (!hasHttpFields) return undefined

  const cfg: Record<string, unknown> = {
    method: payload.http_method || 'GET',
    url: payload.http_url || '',
    headers: payload.http_headers ?? {},
    body: payload.http_body ?? null,
    body_format: payload.http_body_format ?? null,
    raw_type: payload.http_raw_type ?? null,
    urlencoded: urlencodedToMap(payload.http_urlencoded),
    form_data: payload.http_form_data ?? null,
    body_asset_id: payload.http_body_asset_id ?? null,
  }
  if (payload.http_query && Object.keys(payload.http_query).length > 0) {
    cfg.query = { ...payload.http_query }
  }
  if (payload.http_follow_redirects !== undefined && payload.http_follow_redirects !== null) {
    cfg.follow_redirects = Boolean(payload.http_follow_redirects)
  }
  if (typeof payload.timeout_ms === 'number' && Number.isFinite(payload.timeout_ms) && payload.timeout_ms > 0) {
    cfg.timeout_ms = Math.round(payload.timeout_ms)
  }
  return cfg
}

const REDIS_WRITE_COMMANDS = new Set([
  'SET', 'SETEX', 'PSETEX', 'SETNX', 'MSET', 'MSETNX', 'APPEND', 'INCR', 'INCRBY',
  'INCRBYFLOAT', 'DECR', 'DECRBY', 'DEL', 'UNLINK', 'EXPIRE', 'PEXPIRE', 'EXPIREAT',
  'PEXPIREAT', 'PERSIST', 'RENAME', 'RENAMENX', 'COPY', 'MOVE', 'RESTORE',
  'HSET', 'HSETNX', 'HMSET', 'HDEL', 'HINCRBY', 'HINCRBYFLOAT',
  'LPUSH', 'LPUSHX', 'RPUSH', 'RPUSHX', 'LPOP', 'RPOP', 'LSET', 'LREM', 'LTRIM',
  'LMOVE', 'RPOPLPUSH', 'BLPOP', 'BRPOP',
  'SADD', 'SREM', 'SPOP', 'SMOVE', 'SUNIONSTORE', 'SINTERSTORE', 'SDIFFSTORE',
  'ZADD', 'ZREM', 'ZINCRBY', 'ZPOPMIN', 'ZPOPMAX', 'ZREMRANGEBYRANK', 'ZREMRANGEBYSCORE',
  'ZREMRANGEBYLEX', 'ZUNIONSTORE', 'ZINTERSTORE', 'ZDIFFSTORE',
  'PFADD', 'PFMERGE', 'SETBIT', 'SETRANGE', 'XADD', 'XDEL', 'XTRIM', 'XGROUP', 'XACK',
  'PUBLISH', 'EVAL', 'EVALSHA', 'FLUSHDB', 'FLUSHALL', 'SCRIPT',
])

/** Returns true when a Redis command mutates server state (hint for `is_write`). */
export function isRedisWriteCommand(command: string | null | undefined): boolean {
  const token = String(command ?? '').trim().split(/\s+/)[0]?.toUpperCase() ?? ''
  return token !== '' && REDIS_WRITE_COMMANDS.has(token)
}

/** Returns true for non-idempotent/mutating HTTP methods that require write confirmation. */
export function isNonIdempotentHttpMethod(method: string | null | undefined): boolean {
  const m = String(method ?? '').trim().toUpperCase()
  return m !== '' && m !== 'GET' && m !== 'HEAD' && m !== 'OPTIONS'
}
