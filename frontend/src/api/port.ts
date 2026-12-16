/**
 * 项目导入导出：对接 Rust `/sync/pull`、`/sync/push` 与 `/import-openapi`。
 */
import type { AxiosResponse } from 'axios'
import api from './client'
import { currentLocaleTag } from '@/locales'
import { uiLangFor } from '@/utils/uiLang'
import { listApis } from './apis'

export interface PortExport {
  schema_version?: number
  format?: string
  project: Record<string, unknown>
  directories: unknown[]
  apis: Array<Record<string, unknown>>
  [key: string]: unknown
}

export interface PortImportSummary {
  directories_created: number
  apis_created: number
  apis_renamed: number
  apis_skipped: number
  apis_overwritten: number
  examples_created: number
  warnings: string[]
}

/** 导入冲突策略：改名 / 跳过 / 覆盖 */
export type PortConflictStrategy = 'rename' | 'skip' | 'overwrite'

export interface PortPreviewConflict {
  method: string
  path: string
  existing_api_id: string
  existing_name?: string | null
  incoming_name?: string | null
  incoming_examples: number
  existing_examples: number
}

export interface PortPreviewNew {
  method: string
  path: string
  name?: string | null
  incoming_examples: number
}

export interface PortImportPreview {
  new_apis: PortPreviewNew[]
  conflicts: PortPreviewConflict[]
}

export async function exportProject(projectId: string): Promise<AxiosResponse<PortExport>> {
  const res = await api.get<{ project: PortExport; base_hashes: Record<string, string> }>(
    `/api/projects/${projectId}/sync/pull`,
  )
  const envelope = res.data.project
  return {
    ...res,
    data: {
      schema_version: 2,
      ...envelope,
    },
  }
}

export async function previewImport(
  projectId: string,
  data: PortExport,
): Promise<{ data: PortImportPreview }> {
  const res = await listApis(projectId, 200)
  const existingMap = new Map<string, { id: string; name?: string | null }>()
  for (const item of res.data?.items ?? []) {
    existingMap.set(`${(item.method || 'GET').toUpperCase()} ${item.path}`, {
      id: item.id,
      name: item.name,
    })
  }
  const newApis: PortPreviewNew[] = []
  const conflicts: PortPreviewConflict[] = []
  for (const rawApi of data.apis ?? []) {
    const method = String(rawApi.method || 'GET').toUpperCase()
    const path = String(rawApi.path || '/')
    const name = typeof rawApi.name === 'string' ? rawApi.name : null
    const incomingExamples = Array.isArray(rawApi.examples) ? rawApi.examples.length : 0
    const existing = existingMap.get(`${method} ${path}`)
    if (existing) {
      conflicts.push({
        method,
        path,
        existing_api_id: existing.id,
        existing_name: existing.name ?? null,
        incoming_name: name,
        incoming_examples: incomingExamples,
        existing_examples: 0,
      })
    } else {
      newApis.push({
        method,
        path,
        name,
        incoming_examples: incomingExamples,
      })
    }
  }
  return { data: { new_apis: newApis, conflicts } }
}

export async function importProject(
  projectId: string,
  data: PortExport,
  conflictStrategy: PortConflictStrategy = 'rename',
): Promise<AxiosResponse<PortImportSummary>> {
  const preview = await previewImport(projectId, data)
  const cleanPayload: Record<string, unknown> = { ...data }
  delete cleanPayload.schema_version

  const res = await api.post<Record<string, unknown>>(
    `/api/projects/${projectId}/sync/push`,
    {
      project: cleanPayload,
      conflict_strategy: conflictStrategy,
      locale: uiLangFor(currentLocaleTag()),
    },
    { params: { force_local: true } },
  )

  const newCount = preview.data.new_apis.length
  const conflictCount = preview.data.conflicts.length
  const examplesCount = (data.apis ?? []).reduce(
    (sum, item) => sum + (Array.isArray(item.examples) ? item.examples.length : 0),
    0,
  )

  return {
    ...res,
    data: {
      directories_created: Array.isArray(data.directories) ? data.directories.length : 0,
      apis_created: newCount,
      apis_renamed: conflictStrategy === 'rename' ? conflictCount : 0,
      apis_skipped: conflictStrategy === 'skip' ? conflictCount : 0,
      apis_overwritten: conflictStrategy === 'overwrite' ? conflictCount : 0,
      examples_created: examplesCount,
      warnings: Array.isArray(res.data?.warnings) ? (res.data.warnings as string[]) : [],
    },
  }
}

/* OpenAPI 3 导入（Rust 原生 `/import-openapi`）。 */
export function importOpenApi(
  projectId: string,
  spec: Record<string, unknown>,
  conflictStrategy: PortConflictStrategy = 'rename',
) {
  return api.post<PortImportSummary>(
    `/api/projects/${projectId}/import-openapi`,
    { spec, conflict_strategy: conflictStrategy, locale: uiLangFor(currentLocaleTag()) },
  )
}
