/**
 * UUID / 短 ID 统一格式化、前缀识别与复制辅助。
 *
 * 兼容 `node --experimental-strip-types` 直接加载（零 Vue / Element Plus 依赖）。
 */

export const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i
export const SHORT_ID_LEN = 8

/** 判断是否为标准 36 位 UUID（忽略大小写）。 */
export function isUuid(raw: string | number | null | undefined): boolean {
  if (raw === null || raw === undefined) return false
  return UUID_RE.test(String(raw).trim())
}

/**
 * 返回用于 UI 展示的紧凑短 ID：
 * - 标准 UUID 截断为前 `len` 位（默认 8 位，即首段十六进制），保持等宽对齐与单行可控；
 * - 非 UUID（如旧整数 ID、自定义 slug/key）原样返回；
 * - null/undefined/空串返回 `''`。
 */
export function shortId(raw: string | number | null | undefined, len = SHORT_ID_LEN): string {
  if (raw === null || raw === undefined) return ''
  const s = String(raw).trim()
  if (!s) return ''
  if (UUID_RE.test(s)) {
    return s.slice(0, Math.max(1, len))
  }
  return s
}

/** 返回带 `#` 前缀的紧凑短 ID（空值返回 `''`）。 */
export function formatHashId(raw: string | number | null | undefined, len = SHORT_ID_LEN): string {
  const s = shortId(raw, len)
  return s ? `#${s}` : ''
}

/**
 * 归一搜索输入里的 ID 查询串：
 * - trim 空白
 * - 剥离可选前导 `#` 或 `asset:`（大小写不敏感）
 * - 再 trim 并转小写
 */
export function normalizeIdQuery(raw: string | null | undefined): string {
  let s = (raw ?? '').trim()
  if (!s) return ''
  if (/^asset:/i.test(s)) {
    s = s.slice(6).trim()
  }
  if (s.startsWith('#')) {
    s = s.slice(1).trim()
  }
  return s.toLowerCase()
}

/**
 * 判断查询串是否为可用于匹配 UUID 前缀的合法十六进制前缀：
 * - 允许前导 `#`（由内部剥离）
 * - 长度 `minLen..=36`
 * - 仅含 `[0-9a-f-]`，不以 `-` 开头，不含连续 `--`
 * - 十六进制字符数不少于 `minLen`
 */
export function isUuidPrefix(raw: string | null | undefined, minLen = 4): boolean {
  const s = normalizeIdQuery(raw)
  if (!s || s.length < minLen || s.length > 36) return false
  if (s.startsWith('-') || s.includes('--')) return false
  if (!/^[0-9a-f-]+$/.test(s)) return false
  const hexCount = s.replace(/-/g, '').length
  return hexCount >= minLen
}

/**
 * 判断候选 ID 是否与用户输入的完整 ID 或 UUID 前缀匹配（忽略大小写）。
 */
export function matchesIdPrefix(
  id: string | null | undefined,
  rawQuery: string | null | undefined,
  minLen = 4,
): boolean {
  if (!id) return false
  const q = normalizeIdQuery(rawQuery)
  if (!q) return false
  const target = id.trim().toLowerCase()
  if (!target) return false
  if (target === q) return true
  if (isUuidPrefix(q, minLen)) {
    return target.startsWith(q)
  }
  return false
}
