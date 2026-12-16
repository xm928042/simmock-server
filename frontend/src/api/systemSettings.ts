// frontend/src/api/systemSettings.ts
import type { AxiosResponse } from 'axios'
import api from './client'

export interface SystemSettingItem {
  key: string
  type: 'bool' | 'int' | 'str' | 'backend'
  label: string
  description: string
  group: string
  label_en?: string
  description_en?: string
  group_en?: string
  placeholder_en?: string
  min?: number | null
  max?: number | null
  placeholder?: string
  value: string
  effective: boolean | number | string
  source: 'db' | 'env' | 'default'
  is_secret?: boolean
  has_value?: boolean
  masked_hint?: string | null
  updated_by?: string | null
  updated_at?: string
}

interface BackendSettingRow {
  key: string
  type?: 'bool' | 'int' | 'str' | 'backend'
  label?: string
  label_en?: string
  description?: string
  description_en?: string
  group?: string
  group_en?: string
  placeholder?: string
  placeholder_en?: string
  min?: number | null
  max?: number | null
  value?: string
  value_text: string | null
  effective?: boolean | number | string
  source?: 'db' | 'env' | 'default'
  is_secret: boolean
  has_value: boolean
  masked_hint: string | null
  updated_by: string | null
  updated_at: string | null
}

function normalizeSetting(raw: BackendSettingRow): SystemSettingItem {
  const val = raw.value ?? raw.value_text ?? ''
  return {
    key: raw.key,
    type: raw.type ?? 'str',
    label: raw.label ?? raw.key,
    label_en: raw.label_en,
    description: raw.description ?? '',
    description_en: raw.description_en,
    group: raw.group ?? 'general',
    group_en: raw.group_en,
    placeholder: raw.placeholder,
    placeholder_en: raw.placeholder_en,
    min: raw.min ?? null,
    max: raw.max ?? null,
    value: val,
    effective: raw.effective ?? (raw.is_secret ? raw.masked_hint || '' : val),
    source: raw.source ?? 'db',
    is_secret: raw.is_secret,
    has_value: raw.has_value,
    masked_hint: raw.masked_hint,
    updated_by: raw.updated_by,
    updated_at: raw.updated_at ?? undefined,
  }
}

export async function fetchSystemSettings(): Promise<
  AxiosResponse<{ settings: SystemSettingItem[] }>
> {
  const res = await api.get<{ settings?: BackendSettingRow[]; items?: BackendSettingRow[] }>(
    '/api/system/settings',
  )
  const list = res.data?.settings ?? res.data?.items ?? []
  return {
    ...res,
    data: {
      settings: list.map(normalizeSetting),
    },
  }
}

export async function updateSystemSetting(
  key: string,
  value: string | boolean | number | null,
  options?: { is_secret?: boolean; description?: string },
): Promise<AxiosResponse<SystemSettingItem>> {
  const res = await api.put<{ setting: BackendSettingRow }>(
    `/api/system/settings/${encodeURIComponent(key)}`,
    {
      value: value === null ? null : String(value),
      ...(options?.is_secret !== undefined ? { is_secret: options.is_secret } : {}),
      ...(options?.description !== undefined ? { description: options.description } : {}),
    },
  )
  return {
    ...res,
    data: normalizeSetting(res.data.setting),
  }
}

export interface StorageCredentialsState {
  has_credentials: boolean
}

export function fetchStorageCredentials() {
  return api.get<StorageCredentialsState>('/api/admin/storage-credentials')
}

export function updateStorageCredentials(access_key: string, secret_key: string) {
  return api.put<StorageCredentialsState>('/api/admin/storage-credentials', {
    access_key,
    secret_key,
  })
}
