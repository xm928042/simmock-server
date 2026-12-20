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

/**
 * 审计动作后缀 → `audit` 命名空间文案 key。
 * 覆盖后端全部 `AuditLogEntry` action 后缀；未知动作由调用方回落原文。
 */
export const AUDIT_ACTION_LABEL_KEYS: Record<string, string> = {
  create: 'audit.opCreate',
  update: 'audit.opUpdate',
  delete: 'audit.opDelete',
  restore: 'audit.opRestore',
  rollback: 'audit.opRollback',
  takeover: 'audit.opTakeover',
  add: 'audit.opAdd',
  remove: 'audit.opRemove',
  update_role: 'audit.opUpdateRole',
  execute: 'audit.opExecute',
  preview: 'audit.opPreview',
  apply: 'audit.opApply',
  undo: 'audit.opUndo',
  tool_execute: 'audit.opToolExecute',
  undo_effect: 'audit.opUndoEffect',
  grant: 'audit.opGrant',
  revoke: 'audit.opRevoke',
  grant_users: 'audit.opGrantUsers',
  revoke_users: 'audit.opRevokeUsers',
  sync_push: 'audit.opSyncPush',
  import_openapi: 'audit.opImportOpenapi',
  change_password: 'audit.opChangePassword',
  update_profile: 'audit.opUpdateProfile',
  logout: 'audit.opLogout',
  blob_upload: 'audit.opBlobUpload',
  to_example: 'audit.opToExample',
  clear: 'audit.opClear',
  cleanup: 'audit.opCleanup',
  upsert: 'audit.opUpsert',
  storage_credentials_update: 'audit.opStorageCredentialsUpdate',
}

export function auditActionLabelKey(action: string | null | undefined): string | null {
  const kind = normalizeActionKind(action)
  return Object.hasOwn(AUDIT_ACTION_LABEL_KEYS, kind) ? AUDIT_ACTION_LABEL_KEYS[kind] : null
}

/**
 * 审计 target_type ∈ 后端全部资源类型 + 历史旧值 → `audit` 命名空间文案 key。
 */
export const AUDIT_RESOURCE_TYPE_LABEL_KEYS: Record<string, string> = {
  project: 'audit.resourceProject',
  api: 'audit.resourceApi',
  example: 'audit.resourceExample',
  directory: 'audit.resourceDirectory',
  environment: 'audit.resourceEnvironment',
  member: 'audit.resourceMember',
  project_member: 'audit.resourceMember',
  user: 'audit.resourceUser',
  comment: 'audit.resourceComment',
  asset: 'audit.resourceAsset',
  asset_blob: 'audit.resourceAssetBlob',
  bank_variable: 'audit.resourceBankVariable',
  bank_operation: 'audit.resourceBankOperation',
  data_source: 'audit.resourceDataSource',
  datasource_preset: 'audit.resourceDatasourcePreset',
  datasource_preset_grant: 'audit.resourceDatasourcePresetGrant',
  datasource_user_grant: 'audit.resourceDatasourceUserGrant',
  ai_config: 'audit.resourceAiConfig',
  ai_workflow_effect: 'audit.resourceAiWorkflowEffect',
  request_log: 'audit.resourceRequestLog',
  system_setting: 'audit.resourceSystemSetting',
  project_token: 'audit.resourceProjectToken',
  ai_user_grant: 'audit.resourceAiGrant',
  ds_grant: 'audit.resourceDsGrant',
}

export function auditResourceTypeLabelKey(type: string | null | undefined): string | null {
  const key = (type ?? '').trim()
  return Object.hasOwn(AUDIT_RESOURCE_TYPE_LABEL_KEYS, key) ? AUDIT_RESOURCE_TYPE_LABEL_KEYS[key] : null
}

/** 审计行跳转到工作台接口 / 响应模板所需的定位信息。 */
export interface AuditJumpTarget {
  projectId: string
  apiId?: string
  exampleId?: string
  directoryId?: string
}

export interface AuditJumpSource {
  project_id?: string | null
  resource_type?: string | null
  target_type?: string | null
  resource_id?: string | null
  target_id?: string | null
  action?: string | null
  detail?: Record<string, any> | null
  snapshot_before?: Record<string, any> | null
  snapshot_after?: Record<string, any> | null
}

function asId(value: unknown): string | null {
  if (typeof value === 'string') {
    const trimmed = value.trim()
    return trimmed ? trimmed : null
  }
  if (typeof value === 'number' && Number.isFinite(value)) return String(value)
  return null
}

function firstId(...values: unknown[]): string | null {
  for (const v of values) {
    const id = asId(v)
    if (id) return id
  }
  return null
}

/**
 * 审计行 → 工作台跳转目标（接口 / 响应模板）。
 *
 * - `example.*`（含 rollback/restore、request_log.to_example）跳到
 *   `/projects/{projectId}/workbench/apis/{apiId}?exampleId={exampleId}`；
 *   api_id 优先取 detail，其次快照（列表接口不带快照，展开详情后回填）。
 * - `api.*` 跳到对应接口（无 exampleId）。
 * - delete 动作不生成目标（资源已删除，跳过去只会 404/提示模板不存在）；
 *   无法解析 projectId / apiId / exampleId 时返回 null，调用方按普通文本渲染。
 */
/** 跳转候选：已确认资源类型与 id，但 api_id / project_id 可能还需按 id 反查（如 AI 工作流审计行）。 */
export interface AuditJumpCandidate {
  kind: 'example' | 'api' | 'directory'
  projectId: string | null
  apiId: string | null
  exampleId: string | null
  directoryId: string | null
}

/**
 * 删除类审计行不可跳转：
 * - 普通 CRUD 的 `*.delete`；
 * - AI 直接动作的 undo（target_id 是 action id，不是资源 id）；
 * - AI 动作 detail.action === 'delete'；
 * - 工作流工具 `delete_*`（action 都是 ai_workflow.tool_execute，只能看 detail.tool_name）。
 */
function isDestructiveAudit(row: AuditJumpSource): boolean {
  const verb = normalizeActionKind(row.action)
  if (verb === 'delete' || verb === 'undo') return true
  const detail = row.detail ?? null
  const tool = typeof detail?.tool_name === 'string' ? detail.tool_name.trim() : ''
  if (tool.startsWith('delete_')) return true
  if (detail?.action === 'delete') return true
  return false
}

export function resolveAuditJumpCandidate(row: AuditJumpSource | null | undefined): AuditJumpCandidate | null {
  if (!row || isDestructiveAudit(row)) return null
  const type = (row.resource_type ?? row.target_type ?? '').trim()
  const detail = row.detail ?? null
  const before = row.snapshot_before ?? null
  const after = row.snapshot_after ?? null
  const projectId = asId(row.project_id)
  const targetId = firstId(row.target_id, row.resource_id)
  if (type === 'example') {
    const exampleId = firstId(targetId, after?.id, before?.id)
    if (!exampleId) return null
    const apiId = firstId(detail?.api_id, after?.api_id, before?.api_id)
    return { kind: 'example', projectId, apiId, exampleId, directoryId: null }
  }
  if (type === 'api') {
    const apiId = firstId(targetId, after?.id, before?.id)
    if (!apiId) return null
    return { kind: 'api', projectId, apiId, exampleId: null, directoryId: null }
  }
  if (type === 'directory') {
    if (!projectId) return null
    const directoryId = firstId(targetId, after?.id, before?.id)
    if (!directoryId) return null
    return { kind: 'directory', projectId, apiId: null, exampleId: null, directoryId }
  }
  return null
}

export function resolveAuditJumpTarget(row: AuditJumpSource | null | undefined): AuditJumpTarget | null {
  const candidate = resolveAuditJumpCandidate(row)
  if (!candidate || !candidate.projectId) return null
  if (candidate.kind === 'directory') {
    if (!candidate.directoryId) return null
    return { projectId: candidate.projectId, directoryId: candidate.directoryId }
  }
  if (!candidate.apiId) return null
  if (candidate.kind === 'example') {
    if (!candidate.exampleId) return null
    return { projectId: candidate.projectId, apiId: candidate.apiId, exampleId: candidate.exampleId }
  }
  return { projectId: candidate.projectId, apiId: candidate.apiId }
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
