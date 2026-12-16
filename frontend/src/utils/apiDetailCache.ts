/**
 * Pure in-memory SWR (Stale-While-Revalidate) cache for workbench API details
 * and rendered template preview results.
 *
 * Kept framework-agnostic (zero Vue / Element Plus imports) so Node guard
 * tests can import and exercise LRU eviction, TTL expiry, clone isolation, and
 * cross-project isolation directly.
 */

export const DEFAULT_API_DETAIL_MAX = 20
export const DEFAULT_PREVIEW_MAX = 30
export const DEFAULT_CACHE_TTL_MS = 60_000

function cloneValue<T>(v: T): T {
  if (v === null || v === undefined || typeof v !== 'object') return v
  try {
    return JSON.parse(JSON.stringify(v)) as T
  } catch {
    if (Array.isArray(v)) return [...v] as unknown as T
    return { ...(v as Record<string, unknown>) } as T
  }
}

export interface ApiDetailCacheEntry<TApi, TEx> {
  api: TApi
  examples: TEx[]
}

interface StoredApiDetailEntry<TApi, TEx> {
  api: TApi
  examples: TEx[]
  cachedAt: number
}

export function createApiDetailCache<TApi, TEx>(
  maxEntries = DEFAULT_API_DETAIL_MAX,
  ttlMs = DEFAULT_CACHE_TTL_MS,
) {
  const limit = Math.max(1, Math.floor(maxEntries))
  const map = new Map<string, StoredApiDetailEntry<TApi, TEx>>()

  function makeKey(projectId: string, apiId: string): string {
    return `${projectId}:${apiId}`
  }

  function get(
    projectId: string,
    apiId: string,
    now = Date.now(),
  ): ApiDetailCacheEntry<TApi, TEx> | null {
    if (!projectId || !apiId) return null
    const key = makeKey(projectId, apiId)
    const entry = map.get(key)
    if (!entry) return null
    if (now - entry.cachedAt > ttlMs) {
      map.delete(key)
      return null
    }
    // Promote to MRU
    map.delete(key)
    map.set(key, entry)
    return {
      api: cloneValue(entry.api),
      examples: cloneValue(entry.examples),
    }
  }

  function set(
    projectId: string,
    apiId: string,
    value: ApiDetailCacheEntry<TApi, TEx>,
    now = Date.now(),
  ): void {
    if (!projectId || !apiId) return
    const key = makeKey(projectId, apiId)
    if (map.has(key)) map.delete(key)
    map.set(key, {
      api: cloneValue(value.api),
      examples: cloneValue(value.examples),
      cachedAt: now,
    })
    while (map.size > limit) {
      const oldestKey = map.keys().next().value
      if (oldestKey === undefined) break
      map.delete(oldestKey)
    }
  }

  function invalidateApi(apiId: string): void {
    if (!apiId) return
    const suffix = `:${apiId}`
    for (const k of Array.from(map.keys())) {
      if (k.endsWith(suffix)) map.delete(k)
    }
  }

  function invalidateProject(projectId: string): void {
    if (!projectId) return
    const prefix = `${projectId}:`
    for (const k of Array.from(map.keys())) {
      if (k.startsWith(prefix)) map.delete(k)
    }
  }

  function clear(): void {
    map.clear()
  }

  function stats(): { size: number; keys: string[] } {
    return {
      size: map.size,
      keys: Array.from(map.keys()),
    }
  }

  return {
    get,
    set,
    invalidateApi,
    invalidateProject,
    clear,
    stats,
  }
}

export interface PreviewCacheMeta {
  projectId: string
  apiId: string
  exampleId: string
}

export interface PreviewResultEntry<TPreview, TIssue> {
  preview: TPreview
  issues: TIssue[]
}

interface StoredPreviewEntry<TPreview, TIssue> {
  preview: TPreview
  issues: TIssue[]
  meta: PreviewCacheMeta
  cachedAt: number
}

export interface BuildPreviewCacheKeyParams {
  projectId: string
  apiId: string
  exampleId: string
  format: string
  responseBody: string
  responseHeaders?: Record<string, unknown> | null
}

function stableHeadersString(headers?: Record<string, unknown> | null): string {
  if (!headers || typeof headers !== 'object') return '{}'
  const keys = Object.keys(headers).sort()
  if (keys.length === 0) return '{}'
  const entries: Array<[string, unknown]> = keys.map((k) => [k, headers[k]])
  return JSON.stringify(entries)
}

export function buildPreviewCacheKey(params: BuildPreviewCacheKeyParams): string {
  return JSON.stringify([
    params.projectId || '',
    params.apiId || '',
    params.exampleId || '',
    params.format || 'json',
    stableHeadersString(params.responseHeaders),
    params.responseBody || '',
  ])
}

export function createPreviewResultCache<TPreview, TIssue>(
  maxEntries = DEFAULT_PREVIEW_MAX,
  ttlMs = DEFAULT_CACHE_TTL_MS,
) {
  const limit = Math.max(1, Math.floor(maxEntries))
  const map = new Map<string, StoredPreviewEntry<TPreview, TIssue>>()

  function get(
    key: string,
    now = Date.now(),
  ): PreviewResultEntry<TPreview, TIssue> | null {
    if (!key) return null
    const entry = map.get(key)
    if (!entry) return null
    if (now - entry.cachedAt > ttlMs) {
      map.delete(key)
      return null
    }
    map.delete(key)
    map.set(key, entry)
    return {
      preview: cloneValue(entry.preview),
      issues: cloneValue(entry.issues),
    }
  }

  function set(
    key: string,
    entry: PreviewResultEntry<TPreview, TIssue>,
    meta: PreviewCacheMeta,
    now = Date.now(),
  ): void {
    if (!key) return
    if (map.has(key)) map.delete(key)
    map.set(key, {
      preview: cloneValue(entry.preview),
      issues: cloneValue(entry.issues),
      meta: { ...meta },
      cachedAt: now,
    })
    while (map.size > limit) {
      const oldestKey = map.keys().next().value
      if (oldestKey === undefined) break
      map.delete(oldestKey)
    }
  }

  function invalidateExample(exampleId: string): void {
    if (!exampleId) return
    for (const [k, v] of Array.from(map.entries())) {
      if (v.meta.exampleId === exampleId) map.delete(k)
    }
  }

  function invalidateApi(apiId: string): void {
    if (!apiId) return
    for (const [k, v] of Array.from(map.entries())) {
      if (v.meta.apiId === apiId) map.delete(k)
    }
  }

  function invalidateProject(projectId: string): void {
    if (!projectId) return
    for (const [k, v] of Array.from(map.entries())) {
      if (v.meta.projectId === projectId) map.delete(k)
    }
  }

  function clear(): void {
    map.clear()
  }

  function stats(): { size: number; keys: string[] } {
    return {
      size: map.size,
      keys: Array.from(map.keys()),
    }
  }

  return {
    get,
    set,
    invalidateExample,
    invalidateApi,
    invalidateProject,
    clear,
    stats,
  }
}

export const sharedApiDetailCache = createApiDetailCache<any, any>()
export const sharedPreviewCache = createPreviewResultCache<any, any>()

export function invalidateApiDetailCache(apiId: string): void {
  sharedApiDetailCache.invalidateApi(apiId)
}

export function invalidateProjectApiDetailCache(projectId: string): void {
  sharedApiDetailCache.invalidateProject(projectId)
}

export function clearApiDetailCache(): void {
  sharedApiDetailCache.clear()
}

export function invalidatePreviewCacheForExample(exampleId: string): void {
  sharedPreviewCache.invalidateExample(exampleId)
}

export function invalidatePreviewCacheForApi(apiId: string): void {
  sharedPreviewCache.invalidateApi(apiId)
}

export function invalidateProjectPreviewCache(projectId: string): void {
  sharedPreviewCache.invalidateProject(projectId)
}

export function clearPreviewResultCache(): void {
  sharedPreviewCache.clear()
}
