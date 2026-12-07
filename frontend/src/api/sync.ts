/**
 * 三路双向同步与内容寻址 Blob 流式传输接口封装（无版本路径）。
 */
import type { AxiosRequestConfig } from 'axios'
import api from './client'
import type { EnvironmentScope, EnvVariableItem } from './environments'

export interface SyncProjectMeta {
  code: string
  name: string
  description: string
  faker_locale: string
  base_path: string
  default_port: number
  global_headers: Record<string, string>
  upstream_proxy?: {
    enabled: boolean
    target_env_slug: string
    record_on_miss: boolean
  } | null
}

export interface SyncEnvironmentSpec {
  slug: string
  name: string
  scope: EnvironmentScope
  is_default: boolean
  variables: EnvVariableItem[]
}

export interface SyncBankDataSourceSpec {
  key: string
  name: string
  scope?: EnvironmentScope
  managed_by_server?: boolean
  [key: string]: unknown
}

export interface SyncBankSpec {
  datasources: SyncBankDataSourceSpec[]
  variables: unknown[]
  operations: unknown[]
}

export interface SyncAssetManifestEntry {
  asset_key: string
  kind: string
  relative_path: string
  sha256: string
  size_bytes: number
  mime_type: string
}

export interface SimMockProjectEnvelope {
  format: string
  exported_at: string
  project: SyncProjectMeta
  directories: string[]
  environments: SyncEnvironmentSpec[]
  apis: unknown[]
  bank: SyncBankSpec
  scenarios: unknown[]
  load_plans: unknown[]
  assets_manifest: SyncAssetManifestEntry[]
}

export interface SyncPullParams {
  env_scope?: EnvironmentScope
  include_local_envs?: boolean
}

export interface SyncPullResponse {
  project: SimMockProjectEnvelope
  base_hashes: Record<string, string>
}

export type SyncEntityKind =
  | 'directory'
  | 'api'
  | 'environment'
  | 'bank'
  | 'scenario'
  | 'load_plan'
  | 'asset'

export type SyncConflictStatus =
  | 'unchanged'
  | 'local_modified'
  | 'remote_modified'
  | 'converged'
  | 'conflict'

export type SyncAction =
  | 'skip'
  | 'push'
  | 'pull'
  | 'update_base'
  | 'resolve_conflict'

export interface SyncItemDiff {
  kind: SyncEntityKind
  entity_key: string
  status: SyncConflictStatus
  action: SyncAction
  base_hash?: string
  local_hash?: string
  remote_hash?: string
  readonly_server_managed: boolean
}

export interface SyncPlan {
  items: SyncItemDiff[]
  unchanged_count: number
  push_count: number
  pull_count: number
  converged_count: number
  conflict_count: number
  skipped_local_envs: string[]
}

export interface SyncPushPayload {
  project: SimMockProjectEnvelope
  base_hashes?: Record<string, string>
  include_local_envs?: boolean
  conflict_strategy?: 'fail' | 'local' | 'force_local'
}

export interface SyncPushResponse {
  ok: boolean
  synced: boolean
  project_code: string
  base_hashes: Record<string, string>
  missing_asset_blobs: string[]
}

export interface AssetBlobPutResponse {
  ok: boolean
  sha256: string
  object_id?: string | null
  size_bytes: number
}

function projectBase(projectRef: string | number): string {
  return `/api/projects/${encodeURIComponent(String(projectRef))}`
}

export function pullProjectSync(
  projectRef: string | number,
  params?: SyncPullParams,
  config?: AxiosRequestConfig,
) {
  return api.get<SyncPullResponse>(`${projectBase(projectRef)}/sync/pull`, {
    ...config,
    params: params ? { ...params, ...(config?.params ?? {}) } : config?.params,
  })
}

export function pushProjectSync(
  projectRef: string | number,
  payload: SyncPushPayload | SimMockProjectEnvelope,
  params?: { env_scope?: EnvironmentScope },
  config?: AxiosRequestConfig,
) {
  return api.post<SyncPushResponse>(`${projectBase(projectRef)}/sync/push`, payload, {
    ...config,
    params: params ? { ...params, ...(config?.params ?? {}) } : config?.params,
  })
}

export function getAssetBlobUrl(projectRef: string | number, sha256: string): string {
  return `${projectBase(projectRef)}/assets/blobs/${encodeURIComponent(sha256)}`
}

export function headAssetBlob(
  projectRef: string | number,
  sha256: string,
  config?: AxiosRequestConfig,
) {
  return api.head<void>(getAssetBlobUrl(projectRef, sha256), { silent: true, ...config })
}

export function putAssetBlob(
  projectRef: string | number,
  sha256: string,
  body: Blob | ArrayBuffer | Uint8Array,
  contentType = 'application/octet-stream',
  config?: AxiosRequestConfig,
) {
  const payload =
    body instanceof Uint8Array
      ? body.buffer.slice(body.byteOffset, body.byteOffset + body.byteLength)
      : body
  return api.put<AssetBlobPutResponse>(
    getAssetBlobUrl(projectRef, sha256),
    payload,
    {
      ...config,
      params: contentType
        ? { mime_type: contentType, ...(config?.params ?? {}) }
        : config?.params,
      headers: {
        'Content-Type': contentType,
        ...(config?.headers ?? {}),
      },
    },
  )
}
