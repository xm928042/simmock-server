/**
 * Data Bank operation capture rules bidirectional mapping (`toFormCaptureRules` / `buildCaptureRules`).
 */
import { i18n } from '../locales/index.ts'
import { RESERVED_VAR_SET_SLUGS } from './templateSuggestEngine.ts'

const tr = (key: string, named?: Record<string, unknown>): string =>
  i18n.global.t(key, named ?? {}) as string

const VAR_NAME_RE = /^[a-zA-Z_][a-zA-Z0-9_]*$/
const SET_SLUG_RE = /^[a-z_][a-z0-9_]*$/

export const GLOBAL_PREFIX = 'global.'

export interface FormCaptureRule {
  var: string
  path: string
  regex: string
  /** Target variable set slug; empty/undefined defaults to the operation's owning set. */
  target_set_slug?: string
}

export interface WireCaptureRule {
  var: string
  path?: string
  regex?: string
  target_set_slug?: string
}

export type BuildCaptureOutcome =
  | { ok: true; rules: WireCaptureRule[] }
  | { ok: false; error: string }

export function toFormCaptureRules(
  rules:
    | {
        var: string
        path?: string | null
        regex?: string | null
        target_set_slug?: string | null
      }[]
    | null
    | undefined,
): FormCaptureRule[] {
  if (!Array.isArray(rules)) return []
  return rules.map((r) => ({
    var: r.var,
    path: r.path ?? '',
    regex: r.regex || '',
    target_set_slug: (r.target_set_slug || '').trim() || undefined,
  }))
}

export function buildCaptureRules(rules: FormCaptureRule[] | null | undefined): BuildCaptureOutcome {
  const out: WireCaptureRule[] = []
  for (const r of rules || []) {
    const raw = (r.var || '').trim()
    const path = (r.path || '').trim()
    const regex = (r.regex || '').trim()
    if (!raw || (!path && !regex)) continue

    let bare = raw
    let setSlug = (r.target_set_slug || '').trim()
    if (raw.startsWith(GLOBAL_PREFIX)) {
      if (!setSlug) setSlug = 'global'
      bare = raw.slice(GLOBAL_PREFIX.length).trim()
    }
    if (!VAR_NAME_RE.test(bare)) {
      return { ok: false, error: varNameError(raw, bare, raw.startsWith(GLOBAL_PREFIX)) }
    }
    if (setSlug && (!SET_SLUG_RE.test(setSlug) || RESERVED_VAR_SET_SLUGS.has(setSlug))) {
      return { ok: false, error: tr('opCaptureRules.invalidSetSlug', { slug: setSlug }) }
    }
    const rule: WireCaptureRule = {
      var: bare,
      ...(path ? { path } : {}),
    }
    if (regex) rule.regex = regex
    if (setSlug) rule.target_set_slug = setSlug
    out.push(rule)
  }
  return { ok: true, rules: out }
}

function varNameError(raw: string, bare: string, hadGlobalPrefix: boolean): string {
  const m = bare.match(/^vars\.([a-z_][a-z0-9_]*)\.(.+)$/)
  if (m) {
    const [, ns, tail] = m
    if (VAR_NAME_RE.test(tail)) {
      const guide = RESERVED_VAR_SET_SLUGS.has(ns)
        ? tr('opCaptureRules.guideReserved', { name: tail })
        : tr('opCaptureRules.guideSet', { name: tail, set: ns })
      return tr('opCaptureRules.varsRef', { raw, ns, guide })
    }
    return tr('opCaptureRules.varsRefBare', { raw, ns })
  }
  if (hadGlobalPrefix) {
    return tr('opCaptureRules.globalRef', { raw, prefix: GLOBAL_PREFIX })
  }
  return tr('opCaptureRules.plain', { raw })
}

export function capturePathForPick(
  opType: 'db_query' | 'http_request' | 'redis_cmd',
  kind: 'json' | 'text',
  path: string,
): { ok: true; path: string } | { ok: false; reason: string } {
  if (kind === 'text') {
    if (opType !== 'http_request') {
      return { ok: false, reason: tr('opCaptureRules.textNotJson') }
    }
    return { ok: true, path: '$.body' }
  }
  if (opType === 'http_request') {
    if (path === '$') return { ok: true, path: '$.body' }
    return { ok: true, path: `$.body${path.slice(1)}` }
  }
  return { ok: true, path }
}

export function pickTargetRow(active: number, rowCount: number): number {
  if (!Number.isInteger(active) || !Number.isInteger(rowCount)) return -1
  if (active < 0 || active >= rowCount) return -1
  return active
}

function lastSegment(path: string): string {
  const s = (path || '').trim()
  if (!s || s === '$') return ''
  if (s.endsWith(']')) {
    const i = s.lastIndexOf('[')
    if (i < 0) return ''
    const inner = s.slice(i + 1, -1).trim()
    const quoted = (inner.length >= 2
      && ((inner.startsWith("'") && inner.endsWith("'"))
        || (inner.startsWith('"') && inner.endsWith('"'))))
    if (!quoted) return ''
    return inner.slice(1, -1).replace(/\\(.)/g, '$1')
  }
  const i = s.lastIndexOf('.')
  if (i <= 0) return ''
  return s.slice(i + 1)
}

export function suggestVarName(path: string): string {
  const seg = lastSegment(path)
  return VAR_NAME_RE.test(seg) ? seg : ''
}
