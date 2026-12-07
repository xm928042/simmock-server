/**
 * 双轨环境管理接口封装（无版本路径 `/api/projects/{projectRef}/environments`）。
 */
import type { AxiosRequestConfig } from 'axios'
import api from './client'

export type EnvironmentScope = 'local' | 'server'

export interface EnvVariableItem {
  key: string
  default_value: string | null
  is_secret: boolean
  description: string
}

export interface EnvironmentDto {
  id: string
  project_id: string
  slug: string
  name: string
  scope: EnvironmentScope
  is_default: boolean
  variables: EnvVariableItem[]
  secret_keys: string[]
  has_secret: boolean
  canonical_hash: string
  created_at: string
  updated_at: string
}

export interface CreateEnvironmentPayload {
  slug: string
  name: string
  scope: EnvironmentScope
  is_default?: boolean
  variables?: EnvVariableItem[]
  secret_values?: Record<string, string>
}

export interface PatchEnvironmentPayload {
  slug?: string
  name?: string
  scope?: EnvironmentScope
  is_default?: boolean
  variables?: EnvVariableItem[]
  secret_values?: Record<string, string>
  clear_secret_keys?: string[]
}

function projectBase(projectRef: string | number): string {
  return `/api/projects/${encodeURIComponent(String(projectRef))}`
}

export function listEnvironments(
  projectRef: string | number,
  scope?: EnvironmentScope,
  config?: AxiosRequestConfig,
) {
  return api.get<{ items: EnvironmentDto[] }>(`${projectBase(projectRef)}/environments`, {
    ...config,
    params: scope ? { scope, ...(config?.params ?? {}) } : config?.params,
  })
}

export function createEnvironment(
  projectRef: string | number,
  payload: CreateEnvironmentPayload,
  config?: AxiosRequestConfig,
) {
  return api.post<{ environment: EnvironmentDto }>(
    `${projectBase(projectRef)}/environments`,
    payload,
    config,
  )
}

export function getEnvironment(
  projectRef: string | number,
  envId: string,
  config?: AxiosRequestConfig,
) {
  return api.get<{ environment: EnvironmentDto }>(
    `${projectBase(projectRef)}/environments/${encodeURIComponent(envId)}`,
    config,
  )
}

export function patchEnvironment(
  projectRef: string | number,
  envId: string,
  payload: PatchEnvironmentPayload,
  config?: AxiosRequestConfig,
) {
  return api.patch<{ environment: EnvironmentDto }>(
    `${projectBase(projectRef)}/environments/${encodeURIComponent(envId)}`,
    payload,
    config,
  )
}

export function deleteEnvironment(
  projectRef: string | number,
  envId: string,
  config?: AxiosRequestConfig,
) {
  return api.delete<{ deleted: boolean; id: string }>(
    `${projectBase(projectRef)}/environments/${encodeURIComponent(envId)}`,
    config,
  )
}
