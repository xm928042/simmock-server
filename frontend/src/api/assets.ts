/**
 * 资源库请求封装：对接 Rust `routers/assets.rs`。
 */
import type { AxiosResponse } from 'axios'
import api from './client'
import { i18n } from '../locales/index.ts'
import { matchesIdPrefix, normalizeIdQuery } from '@/utils/shortId'

export type AssetKind = 'upload' | 'url'
export type Delivery = 'inline' | 'attachment'

export interface Asset {
  id: string
  project_id: string
  asset_key?: string
  /** upload = 存字节；url = 只存地址，运行时 302 */
  kind: AssetKind
  name: string
  mime: string
  mime_type?: string
  filename: string
  size_bytes: number
  url: string | null
  delivery: Delivery
  width: number | null
  height: number | null
  ref_count?: number
  created_at?: string | null
  updated_at?: string | null
}

export interface AssetList {
  items: Asset[]
  total: number
  used_bytes: number
  quota_bytes: number
  max_file_mb?: number
}

export const PAGE_SIZE = 20
export const MAX_PAGE = 1_000_000
export const MAX_ASSET_UPLOAD_BYTES = 32 * 1024 * 1024

export interface AssetListQuery {
  page?: number
  pageSize?: number
  keyword?: string
  kind?: AssetKind | null
  assetId?: string | null
}

interface BackendAsset {
  id: string
  project_id: string
  asset_key: string
  kind: string
  name: string
  relative_path?: string
  mime_type: string
  filename: string
  sha256?: string
  size_bytes: number
  url: string | null
  delivery: Delivery
  metadata_json?: Record<string, unknown> | null
  created_at?: string | null
  updated_at?: string | null
}

function normalizeAsset(raw: BackendAsset): Asset {
  const meta = raw.metadata_json || {}
  return {
    id: raw.id,
    project_id: raw.project_id,
    asset_key: raw.asset_key,
    kind: raw.kind === 'url' ? 'url' : 'upload',
    name: raw.name,
    mime: raw.mime_type || 'application/octet-stream',
    mime_type: raw.mime_type,
    filename: raw.filename,
    size_bytes: raw.size_bytes ?? 0,
    url: raw.url ?? null,
    delivery: raw.delivery === 'attachment' ? 'attachment' : 'inline',
    width: typeof meta.width === 'number' ? meta.width : null,
    height: typeof meta.height === 'number' ? meta.height : null,
    created_at: raw.created_at ?? null,
    updated_at: raw.updated_at ?? null,
  }
}

function makeAssetKey(rawName: string): string {
  const stem = rawName
    .replace(/\.[^.]+$/, '')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '_')
    .replace(/^_+|_+$/g, '')
    .slice(0, 32)
  const suffix = Math.random().toString(36).slice(2, 8)
  return stem ? `${stem}_${suffix}` : `asset_${suffix}`
}

export async function listAssets(
  projectId: string,
  query: AssetListQuery = {},
  config?: { silent?: boolean },
): Promise<AxiosResponse<AssetList>> {
  const { page = 1, pageSize = PAGE_SIZE, keyword, kind, assetId } = query
  const res = await api.get<{
    items: BackendAsset[]
    quota?: {
      used_bytes?: number
      quota_bytes?: number
      max_file_mb?: number
    }
  }>(`/api/projects/${projectId}/assets`, config as any)
  const all = (res.data?.items ?? []).map(normalizeAsset)
  const usedBytes = res.data?.quota?.used_bytes ?? all.reduce((sum, item) => sum + (item.size_bytes || 0), 0)
  const quotaBytes = res.data?.quota?.quota_bytes ?? 200 * 1024 * 1024
  const maxFileMb = res.data?.quota?.max_file_mb

  let filtered = all
  if (kind) {
    filtered = filtered.filter((a) => a.kind === kind)
  }
  if (assetId) {
    const needle = normalizeIdQuery(String(assetId))
    if (needle) {
      filtered = filtered.filter(
        (a) =>
          matchesIdPrefix(a.id, needle, 1) ||
          a.id.toLowerCase().startsWith(needle) ||
          (a.asset_key || '').toLowerCase().includes(needle),
      )
    }
  }
  const kw = (keyword || '').trim().toLowerCase()
  if (kw) {
    filtered = filtered.filter(
      (a) =>
        a.name.toLowerCase().includes(kw) ||
        a.filename.toLowerCase().includes(kw) ||
        (a.asset_key || '').toLowerCase().includes(kw) ||
        matchesIdPrefix(a.id, kw, 4),
    )
  }
  const total = filtered.length
  const start = Math.max(0, (page - 1) * pageSize)
  const items = filtered.slice(start, start + pageSize)

  return {
    ...res,
    data: {
      items,
      total,
      used_bytes: usedBytes,
      quota_bytes: quotaBytes,
      ...(maxFileMb !== undefined ? { max_file_mb: maxFileMb } : {}),
    },
  }
}

export interface AssetInstantUploadResult {
  matched: boolean
  asset: Asset | null
}

/** 秒传预检：Rust 侧未提供基于哈希的免内容创建入口，返回未命中走标准上传。 */
export async function instantUploadAsset(
  _projectId: string,
  _body: { sha256: string; filename: string; size_bytes: number; name?: string },
  _silent = false,
): Promise<{ data: AssetInstantUploadResult }> {
  return { data: { matched: false, asset: null } }
}

export async function uploadAssets(
  projectId: string,
  files: File[],
  name?: string,
  silent = false,
): Promise<{ data: Asset[] }> {
  const created: Asset[] = []
  for (const file of files) {
    if (file.size > MAX_ASSET_UPLOAD_BYTES) {
      throw {
        response: {
          status: 413,
          data: {
            error: {
              code: 'server.payload_too_large',
              message_zh: i18n.global.t('assets.fileTooLarge', {
                name: file.name,
                size: formatBytes(file.size),
                limit: '32MB',
              }),
              message_en: `${file.name} (${formatBytes(file.size)}) exceeds the 32MB per-file limit`,
            },
          },
        },
      }
    }
    const stem = file.name.replace(/\.[^.]+$/, '') || file.name
    const effectiveName = name ? name.trim() : Array.from(stem.trim()).slice(0, 120).join('')
    const res = await api.post<{ asset: BackendAsset }>(
      `/api/projects/${projectId}/assets/upload`,
      file,
      {
        params: {
          asset_key: makeAssetKey(file.name),
          kind: 'mock_attachment',
          name: effectiveName,
          filename: file.name,
          mime_type: file.type || 'application/octet-stream',
          delivery: 'inline',
        },
        headers: {
          'Content-Type': 'application/octet-stream',
        },
        silent,
      },
    )
    created.push(normalizeAsset(res.data.asset))
  }
  return { data: created }
}

/** URL 型：只存地址，服务端永不代抓。 */
export async function createUrlAsset(
  projectId: string,
  body: { name: string; url: string },
): Promise<AxiosResponse<Asset>> {
  const res = await api.post<{ asset: BackendAsset }>(`/api/projects/${projectId}/assets`, {
    asset_key: makeAssetKey(body.name || 'url'),
    kind: 'url',
    name: body.name,
    filename: body.name || 'url',
    url: body.url,
    delivery: 'inline',
  })
  return { ...res, data: normalizeAsset(res.data.asset) }
}

/** 占位更新兼容层（Rust `assets` 资源采用不可变新建与删除语义）。 */
export async function updateAsset(
  _projectId: string,
  _id: string,
  _body: Partial<Pick<Asset, 'name' | 'delivery' | 'url'>>,
): Promise<never> {
  throw new Error('Asset metadata update is not supported by the Rust server; recreate the asset instead.')
}

export function deleteAsset(projectId: string, id: string) {
  return api.delete<{ deleted: boolean; id: string }>(
    `/api/projects/${projectId}/assets/${id}`,
  )
}

export interface AssetBatchDeleteResult {
  deleted: string[]
  failed: { id: string; reason: string }[]
}

export async function batchDeleteAssets(
  projectId: string,
  ids: string[],
): Promise<{ data: AssetBatchDeleteResult }> {
  const deleted: string[] = []
  const failed: { id: string; reason: string }[] = []
  await Promise.all(
    ids.map(async (id) => {
      try {
        await deleteAsset(projectId, id)
        deleted.push(id)
      } catch (err: any) {
        failed.push({
          id,
          reason: err?.response?.data?.error?.message_zh || err?.message || 'Delete failed',
        })
      }
    }),
  )
  return { data: { deleted, failed } }
}

export function rawUrl(projectId: string, id: string): string {
  return `/api/projects/${projectId}/assets/${id}?download=true`
}

export function fetchAssetBlob(projectId: string, id: string, silent = true) {
  return api.get<Blob>(`/api/projects/${projectId}/assets/${id}?download=true`, {
    responseType: 'blob',
    silent,
  })
}

export function formatBytes(n: number): string {
  if (!Number.isFinite(n) || n < 0) return '—'
  if (n < 1024) return `${n} B`
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)}KB`
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)}MB`
  return `${(n / 1024 / 1024 / 1024).toFixed(2)}GB`
}
