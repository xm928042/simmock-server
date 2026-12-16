/**
 * 项目树。
 *
 * Rust 后端提供平铺列表 `GET /api/projects/{projectId}/directories` 与
 * `GET /api/projects/{projectId}/apis`；前端在浏览器侧按 `parent_id` /
 * `directory_id` 与 `sort_order` 组装成目录树，保持调用方 `TreeDirectory` /
 * `ProjectTree` 契约不变。
 */
import type { AxiosResponse } from 'axios'
import api from './client'
import type { ApiItem } from './apis'
import type { Directory } from './directories'

export interface TreeDirectory {
  id: string
  name: string
  parent_id: string | null
  path?: string
  sort_order?: number
  children: TreeDirectory[]
  apis: ApiItem[]
}

export interface ProjectTree {
  directories: TreeDirectory[]
  root_apis: ApiItem[]
}

async function fetchAllApis(
  projectId: string,
  config?: { signal?: AbortSignal },
): Promise<{ items: ApiItem[]; resp: AxiosResponse }> {
  const first = await api.get<{ items: ApiItem[]; total: number; page_size: number }>(
    `/api/projects/${projectId}/apis`,
    { ...config, params: { page: 1, page_size: 200 } },
  )
  const items = [...(first.data?.items ?? [])]
  const total = first.data?.total ?? items.length
  const pageSize = first.data?.page_size || 200
  let page = 2
  while (items.length < total) {
    const next = await api.get<{ items: ApiItem[]; total: number }>(
      `/api/projects/${projectId}/apis`,
      { ...config, params: { page, page_size: pageSize } },
    )
    const batch = next.data?.items ?? []
    if (batch.length === 0) break
    items.push(...batch)
    page += 1
  }
  return { items, resp: first }
}

function buildProjectTree(directories: Directory[], apis: ApiItem[]): ProjectTree {
  const dirMap = new Map<string, TreeDirectory>()
  for (const d of directories) {
    dirMap.set(d.id, {
      id: d.id,
      name: d.name,
      parent_id: d.parent_id ?? null,
      path: d.path,
      sort_order: d.sort_order ?? 0,
      children: [],
      apis: [],
    })
  }

  const roots: TreeDirectory[] = []
  for (const d of directories) {
    const node = dirMap.get(d.id)!
    const parent = d.parent_id ? dirMap.get(d.parent_id) : undefined
    if (parent) {
      parent.children.push(node)
    } else {
      roots.push(node)
    }
  }

  const rootApis: ApiItem[] = []
  for (const item of apis) {
    const target = item.directory_id ? dirMap.get(item.directory_id) : undefined
    if (target) {
      target.apis.push(item)
    } else {
      rootApis.push(item)
    }
  }

  const sortTree = (dirs: TreeDirectory[]) => {
    dirs.sort((a, b) => (a.sort_order ?? 0) - (b.sort_order ?? 0) || a.name.localeCompare(b.name))
    for (const d of dirs) {
      d.apis.sort((a, b) => (a.sort_order ?? 0) - (b.sort_order ?? 0) || (a.path || '').localeCompare(b.path || ''))
      sortTree(d.children)
    }
  }
  sortTree(roots)
  rootApis.sort((a, b) => (a.sort_order ?? 0) - (b.sort_order ?? 0) || (a.path || '').localeCompare(b.path || ''))

  return { directories: roots, root_apis: rootApis }
}

export async function getProjectTree(
  projectId: string,
  config?: { signal?: AbortSignal },
): Promise<AxiosResponse<ProjectTree>> {
  const [dirsRes, apisResult] = await Promise.all([
    api.get<{ items: Directory[] }>(`/api/projects/${projectId}/directories`, config),
    fetchAllApis(projectId, config),
  ])
  const tree = buildProjectTree(dirsRes.data?.items ?? [], apisResult.items)
  return {
    ...dirsRes,
    data: tree,
  }
}
