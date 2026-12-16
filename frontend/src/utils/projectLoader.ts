/**
 * 项目详情「同一次导航内只发一个请求」的共享加载器（UUID 字符串键）。
 */
import { getProject, type Project } from '@/api/projects'

let navEpoch = 0
const inflight = new Map<string, Promise<Project>>()
const done = new Map<string, { epoch: number; project: Project }>()
const invEpoch = new Map<string, number>()

/** 路由变化时由 App.vue 调用：让上一页的项目快照失效 */
export function beginProjectNav(): void {
  navEpoch += 1
}

/** AI 变更/删除项目后立即作废共享项目缓存 */
export function invalidateProjectCache(id: string): void {
  const key = String(id ?? '').trim()
  if (!key) return
  done.delete(key)
  inflight.delete(key)
  invEpoch.set(key, (invEpoch.get(key) ?? 0) + 1)
}

export function loadProjectShared(id: string, opts: { force?: boolean } = {}): Promise<Project> {
  const key = String(id ?? '').trim()
  if (!opts.force) {
    const hit = done.get(key)
    if (hit && hit.epoch === navEpoch) return Promise.resolve(hit.project)
    const pending = inflight.get(key)
    if (pending) return pending
  }
  const epochAtCall = navEpoch
  const invAtCall = invEpoch.get(key) ?? 0
  const req = getProject(key)
    .then((res) => {
      if (epochAtCall === navEpoch && (invEpoch.get(key) ?? 0) === invAtCall) {
        done.set(key, { epoch: epochAtCall, project: res.data })
      }
      return res.data
    })
    .finally(() => {
      if (inflight.get(key) === req) inflight.delete(key)
    })
  inflight.set(key, req)
  return req
}
