/**
 * Pure logic helpers for template editor variable completion (`vars.<set_slug>.<name>`).
 * No Monaco or API imports so Node `--experimental-strip-types` unit tests run directly.
 */
import { i18n } from '@/locales/index.ts'
import { SOURCE_AUTO } from '@/utils/varSource.ts'
import { RESERVED_VAR_SET_SLUGS, type VarSuggestSetEntry } from '@/utils/templateSuggestEngine.ts'

const tr = (key: string, named?: Record<string, unknown>): string =>
  i18n.global.t(key, named ?? {}) as string

/** Metadata for a bank variable (never carries secret plaintext values). */
export interface BankVarMeta {
  name: string
  description?: string | null
  source?: string | null
  isSecret?: boolean
}

export interface PlainRange {
  startLineNumber: number
  startColumn: number
  endLineNumber: number
  endColumn: number
}

export type SeedKind = 'Function' | 'Field' | 'Variable'

export interface CompletionSeed {
  label: string
  kind: SeedKind
  insertText: string
  detail?: string
  documentation?: string
  filterText?: string
  sortText?: string
}

export const GLOBAL_VAR_PREFIX = 'vars.global.'
export const DEFAULT_VARS_SETS = ['global'] as const
const VALID_SET_SLUG_RE = /^[a-z_][a-z0-9_]*$/

export type VarsMatch =
  | { level: 'namespace'; typed: string }
  | { level: 'members'; setSlug: string; typed: string }

function trailingTokenAt(inner: string): { token: string; start: number } {
  const m = /([\p{ID_Start}_][\p{ID_Continue}.]*)$/u.exec(inner)
  return m ? { token: m[1], start: m.index } : { token: '', start: -1 }
}

function isIdentFragment(s: string): boolean {
  return s === '' || /^[\p{ID_Continue}]*$/u.test(s)
}

export function isValidCustomSetSlug(slug: string): boolean {
  const s = (slug || '').trim()
  return Boolean(s && VALID_SET_SLUG_RE.test(s) && s !== 'global' && !RESERVED_VAR_SET_SLUGS.has(s))
}

export function isValidLookupSetSlug(slug: string): boolean {
  const s = (slug || '').trim()
  return Boolean(s && VALID_SET_SLUG_RE.test(s) && !RESERVED_VAR_SET_SLUGS.has(s))
}

/**
 * Matches `vars`, `vars.`, `vars.<prefix>`, and `vars.<set_slug>.<var_prefix>`.
 */
export function matchVarsPrefix(
  inner: string,
  knownSetSlugs: Iterable<string> = DEFAULT_VARS_SETS,
): VarsMatch | null {
  const { token, start } = trailingTokenAt(inner)
  if (!/^vars(\.|$)/.test(token)) return null
  if (start > 0 && inner[start - 1] === '.') return null

  const known = new Set<string>(['global'])
  for (const slug of knownSetSlugs) {
    if (isValidLookupSetSlug(slug)) known.add(slug)
  }

  const rest = token.slice(4)
  if (rest.startsWith('.')) {
    const afterDot = rest.slice(1)
    const dotIdx = afterDot.indexOf('.')
    if (dotIdx >= 0) {
      const setSlug = afterDot.slice(0, dotIdx)
      const typed = afterDot.slice(dotIdx + 1)
      if (!known.has(setSlug) || !isIdentFragment(typed)) return null
      return { level: 'members', setSlug, typed }
    }
    if (!isIdentFragment(afterDot)) return null
    return { level: 'namespace', typed: afterDot }
  }
  if (rest !== '') return null
  return { level: 'namespace', typed: '' }
}

export function buildVarsNamespaceSeeds(
  token: string,
  varSets: ReadonlyArray<Pick<VarSuggestSetEntry, 'slug' | 'name' | 'description' | 'isBuiltin'>> = [
    { slug: 'global', name: 'global', isBuiltin: true },
  ],
): CompletionSeed[] {
  const sets = varSets.length > 0 ? varSets : [{ slug: 'global', name: 'global', isBuiltin: true }]
  return sets
    .filter((s) => isValidLookupSetSlug(s.slug))
    .map((set) => {
      const isGlobal = set.slug === 'global'
      const customDetail = isGlobal
        ? tr('tplCompletion.nsGlobalDetail')
        : (set.description?.trim() || (set.name && set.name !== set.slug ? set.name : tr('tplCompletion.nsVarSetDetail')))
      return {
        label: set.slug,
        kind: 'Field' as const,
        insertText: token === 'vars' ? `.${set.slug}` : set.slug,
        detail: customDetail,
        documentation: isGlobal ? tr('tplCompletion.nsGlobalDoc') : tr('tplCompletion.nsVarSetDoc'),
        filterText: set.slug,
        sortText: `${isGlobal || set.isBuiltin ? '0' : '1'}_${set.slug}`,
      }
    })
}

export function buildSetVarSeeds(
  setSlug: string,
  vars: BankVarMeta[],
  typed: string,
): CompletionSeed[] {
  const isGlobal = setSlug === 'global'
  const out: CompletionSeed[] = []
  for (const v of vars) {
    if (typed && !v.name.startsWith(typed)) continue
    const desc = v.isSecret ? undefined : v.description?.trim()
    const detail = v.isSecret
      ? tr('varInput.secretMasked')
      : desc || (isGlobal
        ? (v.source === SOURCE_AUTO
          ? tr('tplCompletion.globalFromWriteback')
          : tr('tplCompletion.globalPlain'))
        : tr('tplCompletion.varSetVarDetail'))
    out.push({
      label: v.name,
      kind: 'Variable' as const,
      insertText: v.name,
      detail,
      documentation: desc || undefined,
      filterText: v.name,
      sortText: `${v.source === SOURCE_AUTO ? '1' : '0'}_${v.name}`,
    })
  }
  out.sort((a, b) => {
    const x = a.sortText ?? ''
    const y = b.sortText ?? ''
    return x < y ? -1 : x > y ? 1 : 0
  })
  return out
}

export function buildGlobalVarSeeds(vars: BankVarMeta[], typed: string): CompletionSeed[] {
  return buildSetVarSeeds('global', vars, typed)
}

export function buildRootTemplateVarSeeds(
  varSets: ReadonlyArray<VarSuggestSetEntry>,
  typed: string,
): CompletionSeed[] {
  const out: CompletionSeed[] = []
  const seen = new Set<string>()
  const needle = (typed || '').toLowerCase()
  const matches = (candidate: string): boolean => !needle || candidate.toLowerCase().includes(needle)

  for (const set of varSets) {
    if (!isValidLookupSetSlug(set.slug)) continue
    const isGlobal = set.slug === 'global'
    for (const v of set.variables) {
      const expr = `vars.${set.slug}.${v.name}`
      if (seen.has(expr) || !matches(expr)) continue
      seen.add(expr)
      const desc = v.isSecret ? undefined : v.description?.trim()
      out.push({
        label: expr,
        kind: 'Variable',
        insertText: expr,
        detail: v.isSecret
          ? tr('varInput.secretMasked')
          : desc || (isGlobal
            ? (v.source === SOURCE_AUTO
              ? tr('tplCompletion.globalFromWriteback')
              : tr('tplCompletion.globalPlain'))
            : tr('tplCompletion.varSetVarDetail')),
        documentation: desc || undefined,
        filterText: expr,
        sortText: `${isGlobal ? '01' : '02'}_${set.slug}_${v.name}`,
      })
    }
  }
  return out
}

export function memberExprAt(inner: string): string {
  const m = /([\p{ID_Start}_$][\p{ID_Continue}$]*(?:\.[\p{ID_Continue}$]*)*)$/u.exec(inner)
  return m ? m[1] : ''
}

export function typedReplaceRange(
  lineNumber: number,
  column: number,
  typed: string,
): PlainRange {
  const startColumn = Math.max(1, column - typed.length)
  return {
    startLineNumber: lineNumber,
    startColumn,
    endLineNumber: lineNumber,
    endColumn: column,
  }
}
