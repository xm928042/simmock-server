// frontend/src/utils/varSuggest.ts
/**
 * Thin Server-side adapter delegating 100% of autocomplete & matching logic to the
 * single-source engine `templateSuggestEngine.ts` (synced from `simmock-core`).
 *
 * Hard constraints:
 * - Zero runtime framework imports (runs cleanly in Node `--experimental-strip-types`);
 * - Zero hardcoded CJK characters (all labels resolve via `detailKey` in i18n);
 * - Strict Server variable scope: named Data Bank sets `vars.<set_slug>.*` (`includeFlatVars: false`).
 */
import {
  applyTemplateSuggestion,
  autoCloseTemplateBrace,
  CN_ONLY_FAKER_FALLBACK,
  computeTemplateSuggestions,
  DIRECTIVE_DOCS,
  FAKER_LOCALE_NAMESPACES,
  FN_DEFAULT_ARGS,
  matchFakerNamespacePrefix,
  REQUEST_CONTEXT_PROPS,
  RESERVED_VAR_SET_SLUGS,
  resolveStaticSuggestions,
  SCENE_CAPABILITIES,
  typedTemplateFragment,
  type FakerLocaleNamespace,
  type FakerNamespaceMatch,
  type SceneCapabilities,
  type UnifiedSuggestionItem,
  type VarSuggestBankEntry,
  type VarSuggestEnvEntry,
  type VarSuggestFnEntry,
  type VarSuggestScene,
  type VarSuggestSetEntry,
  type VarSuggestionKind,
} from './templateSuggestEngine.ts'

export {
  autoCloseTemplateBrace,
  CN_ONLY_FAKER_FALLBACK,
  DIRECTIVE_DOCS,
  FAKER_LOCALE_NAMESPACES,
  FN_DEFAULT_ARGS,
  matchFakerNamespacePrefix,
  REQUEST_CONTEXT_PROPS,
  RESERVED_VAR_SET_SLUGS,
  resolveStaticSuggestions,
  SCENE_CAPABILITIES,
  typedTemplateFragment,
}

export type {
  FakerLocaleNamespace,
  FakerNamespaceMatch,
  SceneCapabilities,
  VarSuggestBankEntry,
  VarSuggestEnvEntry,
  VarSuggestFnEntry,
  VarSuggestScene,
  VarSuggestSetEntry,
  VarSuggestionKind,
}

export type VarSuggestionItem = UnifiedSuggestionItem

export interface VarSuggestContext {
  scene?: VarSuggestScene
  includeEnvVars?: boolean
  envVars?: VarSuggestEnvEntry[]
  globalVars?: VarSuggestBankEntry[]
  varSets?: VarSuggestSetEntry[]
  functions: VarSuggestFnEntry[]
  locale?: string
}

export interface VarSuggestOptions {
  globalNames?: string[]
  varSets?: Array<{ slug: string; name?: string; variables: string[] }>
  functionNames: string[]
  envNames?: string[]
}

export function buildVarSuggestionItems(query: string, ctx: VarSuggestContext): VarSuggestionItem[] {
  const effectiveSets: VarSuggestSetEntry[] =
    ctx.varSets && ctx.varSets.length > 0
      ? ctx.varSets
      : [{
          slug: 'global',
          name: 'global',
          isBuiltin: true,
          variables: ctx.globalVars || [],
        }]
  const hasExplicitEnv = Boolean(ctx.includeEnvVars)
  const res = computeTemplateSuggestions({
    beforeCaret: `\${${query ?? ''}`,
    mode: 'request',
    scene: ctx.scene ?? 'mock_text',
    includeFlatVars: false,
    includeEnvVars: hasExplicitEnv,
    envVars: ctx.envVars,
    globalVars: ctx.globalVars,
    varSets: effectiveSets,
    functions: ctx.functions || [],
    locale: ctx.locale,
    templateSuggest: true,
    isMonaco: false,
  })
  return res.items
}

export function buildVarSuggestions(query: string, opts: VarSuggestOptions): string[] {
  const sets: VarSuggestSetEntry[] = (opts.varSets || []).map((s) => ({
    slug: s.slug,
    name: s.name || s.slug,
    isBuiltin: s.slug === 'global',
    variables: (s.variables || []).map((name) => ({ name })),
  }))
  if (!sets.some((s) => s.slug === 'global')) {
    sets.unshift({
      slug: 'global',
      name: 'global',
      isBuiltin: true,
      variables: (opts.globalNames || []).map((name) => ({ name })),
    })
  }
  const envVars = (opts.envNames || []).map((key) => ({ key }))
  return buildVarSuggestionItems(query, {
    includeEnvVars: envVars.length > 0,
    envVars,
    varSets: sets,
    functions: (opts.functionNames || []).map((name) => ({ name })),
  }).map((item) => item.label)
}

export const insertSuggestion = applyTemplateSuggestion

export interface SuggestDetailPlacement {
  left: number
  top: number
  width: number
  placement: 'right' | 'left' | 'bottom' | 'top'
}

export function placeSuggestDetailCard(
  popup: { left: number; top: number; width: number; height: number },
  card: { width: number; height: number },
  viewport: { width: number; height: number },
  gap = 6,
  margin = 8,
): SuggestDetailPlacement {
  const clamp = (v: number, min: number, max: number) => Math.max(min, Math.min(v, max))
  const maxWidth = Math.max(180, Math.min(card.width, viewport.width - margin * 2))
  const clampedTop = clamp(popup.top, margin, Math.max(margin, viewport.height - card.height - margin))

  const rightLeft = popup.left + popup.width + gap
  if (rightLeft + maxWidth <= viewport.width - margin) {
    return {
      left: rightLeft,
      top: clampedTop,
      width: maxWidth,
      placement: 'right',
    }
  }

  const leftLeft = popup.left - gap - maxWidth
  if (leftLeft >= margin) {
    return {
      left: leftLeft,
      top: clampedTop,
      width: maxWidth,
      placement: 'left',
    }
  }

  const width = Math.min(Math.max(popup.width, maxWidth), viewport.width - margin * 2)
  const left = clamp(popup.left, margin, Math.max(margin, viewport.width - width - margin))

  const bottomTop = popup.top + popup.height + gap
  if (bottomTop + card.height <= viewport.height - margin) {
    return {
      left,
      top: bottomTop,
      width,
      placement: 'bottom',
    }
  }

  const topTop = popup.top - gap - card.height
  if (topTop >= margin) {
    return {
      left,
      top: topTop,
      width,
      placement: 'top',
    }
  }

  return {
    left,
    top: clamp(viewport.height - card.height - margin, margin, Math.max(margin, viewport.height - margin)),
    width,
    placement: 'bottom',
  }
}
