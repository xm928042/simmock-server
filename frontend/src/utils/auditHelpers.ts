/**
 * Pure audit-log helpers shared by `api/audit.ts`, `AuditLogsView.vue`, and `ProjectSettingsView.vue`.
 * Kept free of Vue / Axios / DOM imports so Node guard tests can import it directly.
 */

export const RESTORABLE_AUDIT_TYPES = new Set([
  'api',
  'example',
  'directory',
  'environment',
  'project',
])

const RESTORABLE_ACTION_VERBS = new Set(['update', 'delete', 'rollback', 'restore'])

/** Extracts the normalized action verb from a namespaced action (e.g. `api.update` -> `update`). */
export function normalizeActionKind(action: string | null | undefined): string {
  const trimmed = (action ?? '').trim().toLowerCase()
  if (!trimmed) return ''
  const dot = trimmed.lastIndexOf('.')
  return dot >= 0 ? trimmed.slice(dot + 1) : trimmed
}

export interface AuditResourceNameSource {
  target_type?: string | null
  target_id?: string | null
  detail?: Record<string, any> | null
  snapshot_before?: Record<string, any> | null
  snapshot_after?: Record<string, any> | null
}

/** Extracts a concise human-readable resource label from audit metadata or snapshots. */
export function extractAuditResourceName(raw: AuditResourceNameSource): string | null {
  const detail = raw.detail ?? null
  const after = raw.snapshot_after ?? null
  const before = raw.snapshot_before ?? null
  const pickStr = (key: string): string | null => {
    for (const src of [detail, after, before]) {
      const val = src?.[key]
      if (typeof val === 'string' && val.trim()) return val.trim()
    }
    return null
  }

  if (raw.target_type === 'api') {
    const method = pickStr('method')
    const path = pickStr('path')
    if (method && path) return `${method} ${path}`
    const name = pickStr('name')
    if (name) return name
  }

  if (raw.target_type === 'environment') {
    const name = pickStr('name')
    const slug = pickStr('slug')
    if (name && slug && name !== slug) return `${name} (${slug})`
    if (name) return name
    if (slug) return slug
  }

  return (
    pickStr('name') ||
    pickStr('path') ||
    pickStr('slug') ||
    pickStr('code') ||
    pickStr('title') ||
    raw.target_id ||
    null
  )
}

export interface RestorableAuditRowLike {
  action: string
  resource_type: string
  user_id?: string | null
  username?: string | null
  snapshot_before: Record<string, any> | null
  snapshot_after: Record<string, any> | null
  has_snapshots?: boolean
  can_restore?: boolean
}

function hasTruncatedFields(value: unknown): boolean {
  if (!value || typeof value !== 'object') return false
  if (Array.isArray(value)) {
    return value.some((item) => hasTruncatedFields(item))
  }
  const obj = value as Record<string, unknown>
  if (obj.__truncated__ === true) return true
  const tf = obj.__truncated_fields__
  if (Array.isArray(tf) && tf.length > 0) return true
  return Object.entries(obj).some(([k, v]) => k !== '__truncated_fields__' && hasTruncatedFields(v))
}

/** Unified restore eligibility check matching backend `is_audit_entry_restorable`. */
export function canRestoreAuditEntry(
  row: RestorableAuditRowLike,
  snapshotPayloadEqualFn?: (
    before: Record<string, any> | null | undefined,
    after: Record<string, any> | null | undefined,
  ) => boolean,
): boolean {
  if (typeof row.can_restore === 'boolean' && !row.can_restore) return false
  const kind = normalizeActionKind(row.action)
  if (!RESTORABLE_ACTION_VERBS.has(kind)) return false
  if (kind === 'delete' && row.user_id == null && row.username?.startsWith('ai:')) return false
  if (!RESTORABLE_AUDIT_TYPES.has(row.resource_type)) return false
  const snap = row.snapshot_before
  if (snap == null) {
    return Boolean(row.has_snapshots && row.can_restore === true)
  }
  if (typeof snap !== 'object') return false
  if (snap.undone_action_id !== undefined || snap.__restore_blocked__) return false
  if (hasTruncatedFields(snap)) return false
  if (
    kind === 'update' &&
    row.user_id == null &&
    row.username?.startsWith('ai:') &&
    snapshotPayloadEqualFn?.(row.snapshot_before, row.snapshot_after)
  ) {
    return false
  }
  return true
}
