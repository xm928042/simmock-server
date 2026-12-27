// frontend/src/utils/varTokens.ts
import { RESERVED_VAR_SET_SLUGS } from './templateSuggestEngine.ts'

export interface VarSpan { open: number; end: number; inner: string; closed: boolean }
export type VarKind =
  | 'function'
  | 'env'
  | 'global'
  | 'var_set'
  | 'request'
  | 'faker'
  | 'path'
  | 'path_params'
  | 'upstream'
  | 'plain'
  | 'unknown'
  | 'unclosed'

const VALID_SET_SLUG_RE = /^[a-z_][a-z0-9_]*$/
const VALID_VAR_NAME_RE = /^[a-zA-Z_][a-zA-Z0-9_]*$/

export function scanVarSpans(text: string): VarSpan[] {
  const out: VarSpan[] = []
  let i = 0
  while (i < text.length) {
    if (text.startsWith('$${', i)) { i += 3; continue }
    if (!text.startsWith('${', i)) { i++; continue }
    const open = i
    let depth = 1, j = open + 2, inS = false, inD = false
    while (j < text.length && depth > 0) {
      const ch = text[j]
      if (inS) { if (ch === '\\') j++; else if (ch === "'") inS = false }
      else if (inD) { if (ch === '\\') j++; else if (ch === '"') inD = false }
      else if (ch === "'") inS = true
      else if (ch === '"') inD = true
      else if (ch === '{') depth++
      else if (ch === '}') depth--
      j++
    }
    if (depth === 0) {
      out.push({ open, end: j, inner: text.slice(open + 2, j - 1), closed: true })
      i = j
    } else {
      out.push({ open, end: text.length, inner: text.slice(open + 2), closed: false })
      break
    }
  }
  return out
}

export interface ClassifyCtx {
  functions: Set<string>
  varSetSlugs?: Set<string>
}

export function hasVarReferences(text: string): boolean {
  return scanVarSpans(text).length > 0 || text.includes('$${')
}

export function classifyInner(inner: string, ctx: ClassifyCtx): VarKind {
  const s = inner.trim()
  if (!s) return 'unknown'
  if (s.startsWith('env.')) {
    const key = s.slice('env.'.length)
    return VALID_VAR_NAME_RE.test(key) ? 'env' : 'unknown'
  }
  if (s.startsWith('vars.')) {
    const rest = s.slice('vars.'.length)
    const dot = rest.indexOf('.')
    if (dot <= 0) return 'unknown'
    const setSlug = rest.slice(0, dot)
    const varName = rest.slice(dot + 1)
    if (!VALID_SET_SLUG_RE.test(setSlug) || !VALID_VAR_NAME_RE.test(varName)) return 'unknown'
    if (RESERVED_VAR_SET_SLUGS.has(setSlug)) return 'unknown'
    if (setSlug === 'global') return 'global'
    if (ctx.varSetSlugs && ctx.varSetSlugs.size > 0 && !ctx.varSetSlugs.has(setSlug)) {
      return 'unknown'
    }
    return 'var_set'
  }
  const m = /^(request|faker|path|path_params|upstream)[.(]/.exec(s)
  if (m) return m[1] as VarKind
  if (/^faker_(?:zh|zh_cn|zh_tw|en|en_us|en_gb|ja|ja_jp|ko|ko_kr|de|de_de|fr|fr_fr|es|es_es|pt|pt_br|ru|ru_ru)\./.test(s)) {
    return 'faker'
  }
  const b = /^(request|faker|path|path_params|upstream)\[/.exec(s)
  if (b) return b[1] as VarKind
  const fn = /^([a-zA-Z_][a-zA-Z0-9_]*)\s*[.(]/.exec(s)?.[1] ?? ''
  if (fn && ctx.functions.has(fn)) return 'function'
  return 'unknown'
}

export function shouldRender(span: VarSpan, ctx: ClassifyCtx): boolean {
  if (!span.closed) return false
  const k = classifyInner(span.inner, ctx)
  return (
    k === 'function'
    || k === 'env'
    || k === 'global'
    || k === 'var_set'
    || k === 'request'
    || k === 'faker'
    || k === 'path'
    || k === 'path_params'
    || k === 'upstream'
  )
}
