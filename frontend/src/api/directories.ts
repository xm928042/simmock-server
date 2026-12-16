/**
 * 目录相关接口。
 *
 * Directory 是项目下接口的"文件夹"。后端用 parent_id (UUID | null) 维护层级，
 * null 表示根目录。
 */
import type { AxiosResponse } from 'axios'
import api from './client'

export interface Directory {
  id: string
  project_id: string
  parent_id: string | null
  path?: string
  name: string
  sort_order: number
  created_at?: string
  updated_at?: string
}

/** 列出项目下全部目录。 */
export async function listDirectories(projectId: string): Promise<AxiosResponse<Directory[]>> {
  const res = await api.get<{ items: Directory[] }>(`/api/projects/${projectId}/directories`)
  return { ...res, data: res.data?.items ?? [] }
}

/** 新建目录。parent_id 为 null 或省略表示挂到根。 */
export async function createDirectory(
  projectId: string,
  payload: { name: string; parent_id?: string | null; sort_order?: number; path?: string },
): Promise<AxiosResponse<Directory>> {
  const res = await api.post<{ directory: Directory }>(
    `/api/projects/${projectId}/directories`,
    {
      ...payload,
      parent_id: payload.parent_id || null,
    },
  )
  return { ...res, data: res.data.directory }
}

/**
 * 重命名或移动目录（修改 parent_id 即"移动"）。
 *
 * options.silent=true 时，axios 拦截器不再自动弹 ElMessage，业务方自己处理。
 */
export async function updateDirectory(
  projectId: string,
  directoryId: string,
  payload: Partial<Pick<Directory, 'name' | 'parent_id' | 'sort_order' | 'path'>>,
  options?: { silent?: boolean },
): Promise<AxiosResponse<Directory>> {
  const body = {
    ...payload,
    ...(payload.parent_id !== undefined ? { parent_id: payload.parent_id || null } : {}),
  }
  const res = await api.patch<{ directory: Directory }>(
    `/api/projects/${projectId}/directories/${directoryId}`,
    body,
    { silent: options?.silent },
  )
  return { ...res, data: res.data.directory }
}

/** 级联删除目录及其下所有接口。 */
export function deleteDirectory(projectId: string, directoryId: string) {
  return api.delete<{ deleted: boolean; id: string }>(
    `/api/projects/${projectId}/directories/${directoryId}`,
  )
}
