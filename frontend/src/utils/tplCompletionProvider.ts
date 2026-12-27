/**
 * Module-scoped Monaco completion / hover provider registration for `simmock-template`.
 *
 * Delegates ALL suggestion matching, prefix filtering, alias auto-correction (e.g. `faker_jp.`
 * -> `faker_ja.`), JSON directive key detection, and default-args snippets directly to the
 * single-source engine `templateSuggestEngine.ts` (synced from `simmock-core`).
 */
import type * as MonacoType from 'monaco-editor/esm/vs/editor/editor.api'
import type { FunctionMeta } from '@/api/template'
import type { BankVarMeta } from '@/utils/tplCompletion'
import {
  loadBankVarNames,
  invalidateBankVars,
  getCachedBankVars,
  onBankVarsInvalidated,
} from '@/utils/bankVarNames'
import {
  computeTemplateSuggestions,
  DIRECTIVE_DOCS,
  type UnifiedSuggestionItem,
  type VarSuggestScene,
  type VarSuggestSetEntry,
} from '@/utils/templateSuggestEngine'
import { i18n } from '@/locales/index.ts'
import { fnDescriptionOf, fnNameOf, fnSignatureOf } from '@/utils/fnText'
import { SOURCE_AUTO } from '@/utils/varSource'

const tr = (key: string, named?: Record<string, unknown>): string =>
  i18n.global.t(key, named ?? {}) as string

export const LANG_ID = 'simmock-template'

let monacoRef: typeof MonacoType | null = null
let _completionRegistered = false
let _hoverRegistered = false
let _completionDisposable: MonacoType.IDisposable | null = null
let _hoverDisposable: MonacoType.IDisposable | null = null
let _deps: TplCompletionDeps | null = null

interface GlobalTplDisposables {
  completion: MonacoType.IDisposable | null
  hover: MonacoType.IDisposable | null
}
const GLOBAL_DISPOSABLES_KEY = Symbol.for('simmock.server.tplCompletionDisposables')
function getGlobalDisposables(): GlobalTplDisposables {
  const root = globalThis as Record<PropertyKey, unknown>
  let slot = root[GLOBAL_DISPOSABLES_KEY] as GlobalTplDisposables | undefined
  if (!slot) {
    slot = { completion: null, hover: null }
    root[GLOBAL_DISPOSABLES_KEY] = slot
  }
  return slot
}

let _functionsCache: FunctionMeta[] | null = null
let _functionsPromise: Promise<FunctionMeta[]> | null = null

let bankVars: BankVarMeta[] = []
let bankVarSets: VarSuggestSetEntry[] = []
let currentProjectId = ''
let bankVarsSeq = 0
let bankVarsStale = false
let bankVarsInvSeq = 0

const _unsubscribeBankVarsInvalidated = onBankVarsInvalidated((pid) => {
  if (pid === undefined || pid === currentProjectId) {
    bankVars = []
    bankVarSets = []
    bankVarsStale = true
    bankVarsInvSeq += 1
  }
})

export interface TplCompletionDeps {
  loadFunctions: () => Promise<FunctionMeta[]>
}

async function ensureFunctions(): Promise<FunctionMeta[]> {
  if (_functionsCache && _functionsCache.length > 0) return _functionsCache
  if (!_functionsPromise) {
    _functionsPromise = (_deps?.loadFunctions() ?? Promise.resolve([]))
      .then((f) => {
        if (f.length > 0) _functionsCache = f
        return f
      })
      .catch(() => [])
      .finally(() => {
        _functionsPromise = null
      })
  }
  return _functionsPromise
}

function toMonacoKind(
  kind: UnifiedSuggestionItem['monacoKind'],
): MonacoType.languages.CompletionItemKind {
  return monacoRef!.languages.CompletionItemKind[kind]
}

function formatDetail(item: UnifiedSuggestionItem): string | undefined {
  if (item.isSecret) return tr('varInput.secretMasked')
  if (item.kind === 'function' || item.kind === 'faker') {
    if (item.signature && item.returns) return `${item.signature} -> ${item.returns}`
    if (item.signature) return item.signature
  }
  if (item.detail && item.detail.trim()) return item.detail
  if (item.detailKey) return tr(item.detailKey)
  return undefined
}

function formatDocumentation(item: UnifiedSuggestionItem): MonacoType.IMarkdownString | undefined {
  if (item.isSecret) return undefined
  if (item.monacoKind === 'Keyword' && item.signature && item.detailKey) {
    return { value: '```\n' + item.signature + '\n```\n\n' + tr(item.detailKey) }
  }
  if (item.kind === 'function' || item.kind === 'faker') {
    const parts: string[] = []
    if (item.detail) parts.push(item.detail)
    if (item.correctedFromAlias) parts.push(`*${tr('varInput.aliasCorrected')}*`)
    if (item.example) parts.push(tr('tplProvider.examplePrefix') + item.example + '`')
    return parts.length ? { value: parts.join('\n\n') } : undefined
  }
  if (item.documentation) {
    const value = item.documentation.startsWith('tplCompletion.')
      ? tr(item.documentation)
      : item.documentation
    return { value }
  }
  return undefined
}

function activeLocale(): string {
  const loc = i18n.global.locale
  return typeof loc === 'string' ? loc : (loc as { value?: string })?.value ?? 'zh-CN'
}

export function setCompletionProject(projectId: string): void {
  const pid = projectId || ''
  const changed = pid !== currentProjectId
  currentProjectId = pid
  if (changed) {
    bankVars = []
    bankVarSets = []
    bankVarsStale = false
    invalidateBankVars()
    void refreshCompletionVars(true)
  } else if (pid && (bankVarsStale || getCachedBankVars(pid) === null)) {
    void refreshCompletionVars(false)
  }
}

export function setCompletionVarSets(sets: VarSuggestSetEntry[]): void {
  bankVarSets = sets
}

export async function refreshCompletionVars(force = false): Promise<void> {
  const seq = ++bankVarsSeq
  const invAtCall = bankVarsInvSeq
  const pid = currentProjectId || ''
  if (!pid) {
    bankVars = []
    bankVarSets = []
    bankVarsStale = false
    return
  }
  const roster = await loadBankVarNames(pid, { force })
  if (seq !== bankVarsSeq) return
  if (invAtCall !== bankVarsInvSeq) return
  bankVars = roster.global
  bankVarSets = roster.sets
  bankVarsStale = false
}

export function disposeTplCompletion(): void {
  const globalSlot = getGlobalDisposables()
  const localCompletion = _completionDisposable
  const localHover = _hoverDisposable
  localCompletion?.dispose()
  if (globalSlot.completion && globalSlot.completion !== localCompletion) {
    globalSlot.completion.dispose()
  }
  localHover?.dispose()
  if (globalSlot.hover && globalSlot.hover !== localHover) {
    globalSlot.hover.dispose()
  }
  _completionDisposable = null
  _hoverDisposable = null
  globalSlot.completion = null
  globalSlot.hover = null
  _completionRegistered = false
  _hoverRegistered = false
  _functionsCache = null
  _functionsPromise = null
  bankVars = []
  bankVarSets = []
  bankVarsStale = false
  currentProjectId = ''
}

const DIRECTIVE_MAP = new Map(DIRECTIVE_DOCS.map((d) => [d.key, d]))
const HOVER_CTX_MAP: Record<string, string> = {
  env: 'tplProvider.ctxEnv',
  vars: 'tplProvider.ctxVars',
  request: 'tplProvider.ctxRequest',
  path: 'tplProvider.ctxPath',
  faker: 'tplProvider.ctxFaker',
}

export function registerTplCompletion(
  m: typeof MonacoType,
  deps: TplCompletionDeps,
): boolean {
  monacoRef = m
  _deps = deps
  if (_completionRegistered) return false
  _completionRegistered = true

  const globalSlot = getGlobalDisposables()
  globalSlot.completion?.dispose()
  globalSlot.completion = null

  _completionDisposable = m.languages.registerCompletionItemProvider(LANG_ID, {
    triggerCharacters: ['.', '$', '{'],
    async provideCompletionItems(model, position) {
      const line = model.getLineContent(position.lineNumber)
      const beforeCaret = line.slice(0, position.column - 1)
      const afterCaret = line.slice(position.column - 1)
      const snapshotBankVars = bankVars
      const snapshotVarSets = bankVarSets
      const functions = await ensureFunctions()

      const modelScene = (model as unknown as Record<string, unknown>).__simmockScene as
        | VarSuggestScene
        | undefined
      const langId = typeof model.getLanguageId === 'function' ? model.getLanguageId() : LANG_ID
      const defaultScene: VarSuggestScene =
        !langId || langId === 'json' || langId === LANG_ID ? 'mock_body' : 'mock_text'
      const normalizedSets: VarSuggestSetEntry[] = snapshotVarSets.length > 0
        ? snapshotVarSets.map((s) => ({
            ...s,
            variables: s.variables.map((v) => ({
              ...v,
              source: v.source === SOURCE_AUTO ? 'auto' : v.source,
            })),
          }))
        : [{
            slug: 'global',
            name: 'global',
            isBuiltin: true,
            variables: snapshotBankVars.map((v) => ({
              name: v.name,
              description: v.description,
              source: v.source === SOURCE_AUTO ? 'auto' : v.source,
              isSecret: v.isSecret,
            })),
          }]
      const res = computeTemplateSuggestions({
        beforeCaret,
        afterCaret,
        mode: 'request',
        scene: modelScene ?? defaultScene,
        includeFlatVars: false,
        includeEnvVars: false,
        varSets: normalizedSets,
        functions,
        locale: activeLocale(),
        templateSuggest: true,
        isMonaco: true,
      })

      if (res.trigger === 'none') {
        return { suggestions: [] }
      }

      const range = new monacoRef!.Range(
        position.lineNumber,
        Math.max(1, position.column - res.replaceLen),
        position.lineNumber,
        position.column,
      )

      const suggestions: MonacoType.languages.CompletionItem[] = res.items.map((item) => {
        const doc = formatDocumentation(item)
        const base: MonacoType.languages.CompletionItem = {
          label: item.label,
          kind: toMonacoKind(item.monacoKind),
          insertText: item.monacoInsertText,
          filterText: item.filterText,
          detail: formatDetail(item),
          ...(doc ? { documentation: doc } : {}),
          ...(item.sortText ? { sortText: item.sortText } : {}),
          ...(item.monacoIsSnippet
            ? { insertTextRules: monacoRef!.languages.CompletionItemInsertTextRule.InsertAsSnippet }
            : {}),
          ...(item.retriggerSuggest
            ? { command: { id: 'editor.action.triggerSuggest', title: 'Trigger Suggest' } }
            : {}),
          range,
        }
        return base
      })

      return { incomplete: true, suggestions }
    },
  })
  globalSlot.completion = _completionDisposable

  if (!_hoverRegistered) {
    _hoverRegistered = true
    globalSlot.hover?.dispose()
    globalSlot.hover = null
    _hoverDisposable = m.languages.registerHoverProvider(LANG_ID, {
      async provideHover(model, position) {
        if ((model as unknown as Record<string, unknown>).__varInput) return null
        const word = model.getWordAtPosition(position)
        if (!word) return null
        const line = model.getLineContent(position.lineNumber)
        const token = word.word

        const charBefore = word.startColumn >= 2 ? line.charAt(word.startColumn - 2) : ''
        const dollarKey = charBefore === '$' ? '$' + token : null
        if (dollarKey && DIRECTIVE_MAP.has(dollarKey)) {
          const d = DIRECTIVE_MAP.get(dollarKey)!
          return {
            range: new monacoRef!.Range(
              position.lineNumber,
              word.startColumn - 1,
              position.lineNumber,
              word.endColumn,
            ),
            contents: [
              { value: tr('tplProvider.directiveHeader', { key: dollarKey }) },
              { value: '```\n' + d.signature + '\n```' },
              { value: tr(d.descriptionKey) },
            ],
          }
        }

        const prefix = line.slice(0, word.startColumn - 1)
        const lastOpen = prefix.lastIndexOf('${')
        const lastClose = prefix.lastIndexOf('}')
        if (lastOpen < 0 || lastOpen < lastClose) return null

        const functions = await ensureFunctions()
        const fn = functions.find((f) => f.name === token)
        if (fn) {
          return {
            contents: [
              { value: `**${fnNameOf(fn)}** — \`${fn.category}\`` },
              { value: '```\n' + fnSignatureOf(fn) + ' -> ' + fn.returns + '\n```' },
              { value: fnDescriptionOf(fn) },
              { value: tr('tplProvider.examplePrefix') + fn.example + '`' },
            ],
          }
        }

        const ctxKey = HOVER_CTX_MAP[token]
        if (ctxKey) {
          return { contents: [{ value: `**${token}** — ${tr(ctxKey)}` }] }
        }
        return null
      },
    })
    globalSlot.hover = _hoverDisposable
  }

  return true
}

if (import.meta.hot) {
  import.meta.hot.dispose(() => {
    _unsubscribeBankVarsInvalidated()
    disposeTplCompletion()
  })
}
