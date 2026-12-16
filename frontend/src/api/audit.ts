// frontend/src/api/audit.ts
import type { AxiosResponse } from 'axios'
import api from './client'
import { extractAuditResourceName, normalizeActionKind } from '@/utils/auditHelpers'

export { normalizeActionKind }

export interface AuditRestoreWarning {
  code: string
  message: string
  message_en: string
}

export interface AuditRestoreResult {
  restored: boolean
  noop?: boolean
  audit_id: string | null
  restored_from_audit_id: string
  target_type: string
  target_id: string
  warnings: AuditRestoreWarning[]
}

export interface AuditLogEntry {
  id: string
  project_id: string | null
  user_id: string | null
  actor_id?: string | null
  actor_type?: string
  actor_label?: string
  username: string
  display_name?: string | null
  action: 'create' | 'update' | 'delete' | string
  resource_type: string
  target_type?: string
  resource_id: string | null
  target_id?: string | null
  resource_name: string | null
  ai_step_id?: string | null
  detail?: Record<string, any> | null
  snapshot_before: Record<string, any> | null
  snapshot_after: Record<string, any> | null
  has_snapshots?: boolean
  can_restore?: boolean
  request_id?: string | null
  client_ip?: string | null
  created_at: string
}

export interface AuditLogQuery {
  page?: number
  page_size?: number
  resource_type?: string
  action?: string
  user_id?: string
  actor_id?: string
  project_id?: string
  since?: string
  until?: string
  keyword?: string
}

export interface PaginatedAuditLogs {
  items: AuditLogEntry[]
  total: number
  page: number
  page_size: number
}

interface BackendAuditRow {
  id: string
  project_id: string | null
  actor_type: string
  actor_id: string | null
  actor_label: string
  action: string
  target_type: string
  target_id: string | null
  detail: Record<string, any> | null
  snapshot_before?: Record<string, any> | null
  snapshot_after?: Record<string, any> | null
  has_snapshots?: boolean
  resource_name?: string | null
  can_restore?: boolean
  request_id: string | null
  client_ip: string | null
  created_at: string
}

export function normalizeAuditLog(raw: BackendAuditRow): AuditLogEntry {
  const detail = raw.detail || null
  const snapshotBefore = raw.snapshot_before ?? null
  const snapshotAfter = raw.snapshot_after ?? null
  const hasSnapshots =
    raw.has_snapshots ?? (snapshotBefore !== null || snapshotAfter !== null)
  const resourceName =
    raw.resource_name ??
    extractAuditResourceName({
      target_type: raw.target_type,
      target_id: raw.target_id,
      detail,
      snapshot_before: snapshotBefore,
      snapshot_after: snapshotAfter,
    })
  return {
    id: raw.id,
    project_id: raw.project_id,
    user_id: raw.actor_id,
    actor_id: raw.actor_id,
    actor_type: raw.actor_type,
    actor_label: raw.actor_label,
    username: raw.actor_label || 'system',
    display_name: raw.actor_label || null,
    action: raw.action,
    resource_type: raw.target_type,
    target_type: raw.target_type,
    resource_id: raw.target_id,
    target_id: raw.target_id,
    resource_name: resourceName,
    detail,
    snapshot_before: snapshotBefore,
    snapshot_after: snapshotAfter,
    has_snapshots: hasSnapshots,
    can_restore: raw.can_restore,
    request_id: raw.request_id,
    client_ip: raw.client_ip,
    created_at: raw.created_at,
  }
}

export async function fetchAuditLogs(
  projectId: string,
  params: AuditLogQuery = {},
): Promise<AxiosResponse<PaginatedAuditLogs>> {
  const res = await api.get<{
    items: BackendAuditRow[]
    total: number
    page: number
    page_size: number
  }>(`/api/projects/${projectId}/audit-logs`, {
    params: {
      page: params.page,
      page_size: params.page_size,
      resource_type: params.resource_type || undefined,
      action: params.action || undefined,
      actor_id: params.actor_id || params.user_id || undefined,
      since: params.since || undefined,
      until: params.until || undefined,
      keyword: params.keyword || undefined,
    },
  })
  return {
    ...res,
    data: {
      items: (res.data?.items ?? []).map(normalizeAuditLog),
      total: res.data?.total ?? 0,
      page: res.data?.page ?? 1,
      page_size: res.data?.page_size ?? 20,
    },
  }
}

export async function fetchAllAuditLogs(
  params: AuditLogQuery = {},
): Promise<AxiosResponse<PaginatedAuditLogs>> {
  const res = await api.get<{
    items: BackendAuditRow[]
    total: number
    page: number
    page_size: number
  }>('/api/audit-logs', {
    params: {
      page: params.page,
      page_size: params.page_size,
      project_id: params.project_id || undefined,
      resource_type: params.resource_type || undefined,
      action: params.action || undefined,
      actor_id: params.actor_id || params.user_id || undefined,
      since: params.since || undefined,
      until: params.until || undefined,
      keyword: params.keyword || undefined,
    },
  })
  return {
    ...res,
    data: {
      items: (res.data?.items ?? []).map(normalizeAuditLog),
      total: res.data?.total ?? 0,
      page: res.data?.page ?? 1,
      page_size: res.data?.page_size ?? 20,
    },
  }
}

export async function getGlobalAuditLogDetail(
  auditId: string,
): Promise<AuditLogEntry> {
  const res = await api.get<{ item: BackendAuditRow }>(
    `/api/audit-logs/${encodeURIComponent(auditId)}`,
  )
  return normalizeAuditLog(res.data.item)
}

export async function getProjectAuditLogDetail(
  projectId: string,
  auditId: string,
): Promise<AuditLogEntry> {
  const res = await api.get<{ item: BackendAuditRow }>(
    `/api/projects/${encodeURIComponent(projectId)}/audit-logs/${encodeURIComponent(auditId)}`,
  )
  return normalizeAuditLog(res.data.item)
}

export async function restoreAuditLog(
  auditId: string,
  projectId?: string,
): Promise<AxiosResponse<AuditRestoreResult>> {
  const url = projectId
    ? `/api/projects/${encodeURIComponent(projectId)}/audit-logs/${encodeURIComponent(auditId)}/restore`
    : `/api/audit-logs/${encodeURIComponent(auditId)}/restore`
  return api.post<AuditRestoreResult>(url)
}

export async function cleanExpiredAudits(
  days = 180,
): Promise<AxiosResponse<{ deleted: number; retention_days: number }>> {
  return api.delete<{ deleted: number; retention_days: number }>('/api/audit-logs/expired', {
    params: { days },
  })
}

export async function exportAuditLogs(params: AuditLogQuery = {}): Promise<{ data: Blob }> {
  const res = await fetchAllAuditLogs({ ...params, page: 1, page_size: 200 })
  const header = 'id,created_at,actor_label,action,target_type,target_id,project_id'
  const lines = res.data.items.map((row) =>
    [
      row.id,
      row.created_at,
      JSON.stringify(row.username || ''),
      row.action,
      row.resource_type,
      JSON.stringify(row.resource_id || ''),
      row.project_id || '',
    ].join(','),
  )
  return {
    data: new Blob([[header, ...lines].join('\n')], { type: 'text/csv;charset=utf-8' }),
  }
}
