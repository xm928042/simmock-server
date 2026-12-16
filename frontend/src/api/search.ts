/* 全局搜索（对齐 Rust 后端 UUID `/api/search`）。 */
import type { AxiosRequestConfig } from 'axios'
import api from './client'

export interface GlobalSearchResult {
  projects: { id: string; code: string; name: string }[]
  apis: { id: string; project_id: string | null; method: string; path: string; name: string | null }[]
  examples: { id: string; api_id: string; project_id: string | null; name: string }[]
  logs: { id: string; project_id: string | null; path: string; status: number }[]
  project_names: Record<string, string>
}

export function globalSearch(q: string, config?: AxiosRequestConfig) {
  return api.get<GlobalSearchResult>('/api/search', { ...config, params: { q } })
}
