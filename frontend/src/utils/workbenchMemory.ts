/**
 * 记住「每个项目上次看的接口 + 响应模板」，供侧栏「工作台」返回时精确还原（UUID 字符串版）。
 */

export interface WorkbenchSelection {
  apiId: string
  exampleId: string | null
}

const KEY_PREFIX = 'simmock.workbench.sel.'

function keyOf(projectId: string): string {
  return KEY_PREFIX + projectId
}

function validId(v: unknown): string | null {
  if (typeof v !== 'string') return null
  const trimmed = v.trim()
  return trimmed.length > 0 ? trimmed : null
}

export function readSelection(projectId: string | null | undefined): WorkbenchSelection | null {
  const pid = validId(projectId)
  if (pid === null) return null
  try {
    const raw = localStorage.getItem(keyOf(pid))
    if (!raw) return null
    const o = JSON.parse(raw) as unknown
    if (typeof o !== 'object' || o === null) return null
    const rec = o as Record<string, unknown>
    const apiId = validId(rec.apiId)
    if (apiId === null) return null
    const exampleId = rec.exampleId == null ? null : validId(rec.exampleId)
    return { apiId, exampleId }
  } catch {
    return null
  }
}

export function writeSelection(
  projectId: string | null | undefined,
  sel: { apiId: string; exampleId?: string | null },
): void {
  const pid = validId(projectId)
  const apiId = validId(sel?.apiId)
  if (pid === null || apiId === null) return
  const exampleId = sel.exampleId == null ? null : validId(sel.exampleId)
  try {
    localStorage.setItem(keyOf(pid), JSON.stringify({ apiId, exampleId }))
  } catch {
    /* ignore */
  }
}

export function clearSelection(projectId: string | null | undefined): void {
  const pid = validId(projectId)
  if (pid === null) return
  try {
    localStorage.removeItem(keyOf(pid))
  } catch {
    /* ignore */
  }
}
