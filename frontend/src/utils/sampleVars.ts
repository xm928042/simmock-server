/**
 * Request-level sample variables pulled from project Data Bank variable sets.
 */
import { listVariables, type BankVariable } from '@/api/bank.ts'

const PAGE_SIZE = 200
const MAX_PAGES = 20
const MAX_ITEMS = 50
const MAX_VALUE_LENGTH = 500

function accepted(item: BankVariable, names: Set<string>, setSlug: string): boolean {
  if (!names.has(item.name) || item.value == null) return false
  return (item.set_slug || 'global') === setSlug
}

export async function loadSampleVarValues(
  projectId: string,
  names: string[],
  setSlug = 'global',
): Promise<Record<string, string>> {
  const allow = new Set(names)
  const result: Record<string, string> = {}
  if (!projectId || allow.size === 0) return result

  for (let page = 1; page <= MAX_PAGES; page++) {
    let items: BankVariable[] = []
    let total = 0
    try {
      const { data } = await listVariables(projectId, {
        page,
        pageSize: PAGE_SIZE,
        setSlug,
        silent: true,
      })
      items = Array.isArray(data?.items) ? data.items : []
      total = Number(data?.total) || 0
    } catch {
      break
    }
    for (const item of items) {
      if (Object.keys(result).length >= MAX_ITEMS) break
      if (!accepted(item, allow, setSlug)) continue
      if (item.name in result) continue
      result[item.name] = String(item.value).slice(0, MAX_VALUE_LENGTH)
    }
    if (items.length < PAGE_SIZE || page * PAGE_SIZE >= total || items.length === 0) break
    if (Object.keys(result).length >= MAX_ITEMS) break
  }
  return result
}

export function limitSampleVars(
  globalValues: Record<string, string>,
): Record<string, Record<string, string>> {
  const take = (values: Record<string, string>, quota: number) =>
    Object.fromEntries(Object.entries(values).slice(0, Math.max(0, quota)))
  return { global: take(globalValues, MAX_ITEMS) }
}
