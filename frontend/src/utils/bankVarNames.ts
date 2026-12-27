/**
 * Data Bank variable set roster channel: fetch + cache + invalidation.
 *
 * Keeps module-scoped completion providers (`tplCompletionProvider.ts`) and inline
 * suggest popups (`VarInput` / `VarTextArea`) in sync with project-level named sets
 * (`vars.<set_slug>.<var_name>`).
 */
import type { BankVarMeta } from './tplCompletion'
import type { VarSuggestSetEntry } from './templateSuggestEngine'

export interface BankVarNameSet {
  /** Built-in `global` variable metadata (`${vars.global.*}`). */
  global: BankVarMeta[]
  /** All project variable sets (including `global` and custom sets). */
  sets: VarSuggestSetEntry[]
}

type Fetcher = (projectId: string) => Promise<BankVarNameSet>

let fetcher: Fetcher | null = null

export function setBankVarFetcher(fn: Fetcher | null): void {
  fetcher = fn
}

function toMeta(i: {
  name: string
  description?: string | null
  source?: string | null
  is_secret?: boolean
}): BankVarMeta {
  return {
    name: i.name,
    description: i.description,
    source: i.source,
    isSecret: Boolean(i.is_secret),
  }
}

async function defaultFetcher(projectId: string): Promise<BankVarNameSet> {
  // Dynamic import so node --experimental-strip-types tests can import this file directly.
  const { listBankVarNames } = await import('../api/bank')
  const { data } = await listBankVarNames(projectId)
  const global = (data.items ?? []).map(toMeta)
  const sets: VarSuggestSetEntry[] = Array.isArray(data.sets) && data.sets.length > 0
    ? data.sets
    : [{
        slug: 'global',
        name: 'global',
        isBuiltin: true,
        description: null,
        variables: global.map((v) => ({
          name: v.name,
          description: v.description,
          source: v.source,
          isSecret: v.isSecret,
        })),
      }]
  return { global, sets }
}

interface ProjectCache {
  projectId: string
  global: BankVarMeta[]
  sets: VarSuggestSetEntry[]
}

let cache: ProjectCache | null = null
let cacheEpoch = 0
const invalidationListeners = new Set<(projectId?: string) => void>()

export function onBankVarsInvalidated(fn: (projectId?: string) => void): () => void {
  invalidationListeners.add(fn)
  return () => {
    invalidationListeners.delete(fn)
  }
}

export function getCachedBankVarNames(projectId: string): BankVarNameSet | null {
  if (!projectId) return null
  if (!cache || cache.projectId !== projectId) return null
  return { global: cache.global, sets: cache.sets }
}

export function getCachedBankVars(projectId: string): BankVarMeta[] | null {
  return getCachedBankVarNames(projectId)?.global ?? null
}

export function getCachedBankVarSets(projectId: string): VarSuggestSetEntry[] | null {
  return getCachedBankVarNames(projectId)?.sets ?? null
}

export async function loadBankVarNames(
  projectId: string,
  opts: { force?: boolean } = {},
): Promise<BankVarNameSet> {
  if (!projectId) return { global: [], sets: [] }
  if (!opts.force) {
    const hit = getCachedBankVarNames(projectId)
    if (hit) return hit
  }
  const epochAtCall = cacheEpoch
  try {
    const result = await (fetcher ?? defaultFetcher)(projectId)
    if (epochAtCall === cacheEpoch) {
      cache = {
        projectId,
        global: result.global,
        sets: result.sets,
      }
    }
    return result
  } catch {
    return { global: [], sets: [] }
  }
}

export async function loadBankVars(
  projectId: string,
  opts: { force?: boolean } = {},
): Promise<BankVarMeta[]> {
  return (await loadBankVarNames(projectId, opts)).global
}

export function invalidateBankVars(projectId?: string): void {
  if (projectId === undefined || !cache || cache.projectId === projectId) {
    cacheEpoch += 1
  }
  if (projectId === undefined || (cache && cache.projectId === projectId)) {
    cache = null
  }
  for (const listener of [...invalidationListeners]) {
    try {
      listener(projectId)
    } catch {
      /* single subscriber error does not block other invalidation listeners */
    }
  }
}
