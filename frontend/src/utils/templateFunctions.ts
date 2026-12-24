import { listFunctions, type FunctionMeta } from '@/api/template'

let cachedFunctions: FunctionMeta[] = []
let inflightPromise: Promise<FunctionMeta[]> | null = null

export function getCachedTemplateFunctions(): FunctionMeta[] {
  return cachedFunctions
}

export async function loadTemplateFunctions(): Promise<FunctionMeta[]> {
  if (cachedFunctions.length > 0) return cachedFunctions
  if (inflightPromise) return inflightPromise
  inflightPromise = listFunctions()
    .then((r) => {
      const items = r.data.functions || []
      if (items.length > 0) {
        cachedFunctions = items
      }
      return cachedFunctions
    })
    .catch(() => [])
    .finally(() => {
      inflightPromise = null
    })
  return inflightPromise
}
