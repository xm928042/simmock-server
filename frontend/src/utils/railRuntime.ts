/**
 * AppShell 跨挂载运行时状态。
 *
 * 为什么需要它：`App.vue` 的 router-view 以 `route.path` 为 key，点任何左侧
 * 菜单都会把整棵页面组件（含 AppShell）重建。若项目信息、角色、悬停预览态、
 * 左侧菜单滚动位置只存在组件实例里，重挂后的第一帧就要么闪回「加载中 + 无端点行」
 * （项目卡矮 24px，下方菜单上跳再落回），要么把悬停预览收起（rail 在鼠标下方变窄），
 * 要么左侧菜单滚动条跳回顶部。
 *
 * 这里只放**展示用**快照与临时 UI 态：
 * 项目 / 角色缓存键都带项目 id，切换项目不会串数据；
 * 权限仍由后端判定，缓存不参与授权；
 * 登出必须调 `resetRailRuntime()`，避免下一个账号看到上一个账号的项目名或菜单滚动位置。
 */
import { ref } from 'vue'

import type { Project } from '@/api/projects'
import type { ProjectRoleState } from '@/utils/guestAccess'

/** 悬停预览展开态（跨挂载保留；仅当 hover 模式 + 常驻收起时才有意义） */
export const railPeekOpen = ref(false)

/**
 * 预览开/收定时器槽（模块级，共享单槽：开与收互斥，后到者胜）。
 *
 * 为什么必须在模块级：点菜单会整棵重建 AppShell（router-view 以 path 为 key）。
 * 「点菜单 → 鼠标快速移出」时 mouseleave 先在旧实例上触发、挂起 300ms 收回
 * 定时器；重挂发生时组件卸载 —— 若定时器是组件内的并被 onUnmounted 清掉，
 * railPeekOpen（模块级）就无人收，rail 从此永久卡在 232px。
 * 指针留在菜单上跨重挂的场景不受影响：浏览器会在新 rail 挂到指针下后补发
 * 合成 mouseenter（实测），重新武装开启定时器。
 */
let railPeekTimer: ReturnType<typeof setTimeout> | null = null

export function clearRailPeekTimer(): void {
  if (railPeekTimer !== null) {
    clearTimeout(railPeekTimer)
    railPeekTimer = null
  }
}

export function scheduleRailPeek(fn: () => void, delay: number): void {
  clearRailPeekTimer()
  railPeekTimer = setTimeout(() => {
    railPeekTimer = null
    fn()
  }, delay)
}

/** 预览时序（AppShell 与指针安全网共用同一组常量，避免两处漂移） */
export const RAIL_PEEK_OPEN_DELAY = 150
export const RAIL_PEEK_CLOSE_DELAY = 300

let railPointerTracking = false
let pointerInsideRail = false

/**
 * 预览收回安全网：指针离开 rail 矩形时收回。
 *
 * 为什么 mouseleave 不够：点菜单 → AppShell 整棵重挂（router-view 以 path 为
 * key），指针下的旧 .app-rail 从 DOM 移除。浏览器**不会**对已脱离的元素补发
 * mouseleave（enter/leave 不冒泡、依赖目标元素存活），用户随后把鼠标移到内容
 * 区只会在新目标上派发 enter —— onRailLeave 永远不执行，railPeekOpen 无人收，
 * rail 永久卡在 232px。运行时脚本没抓到：等 2.6s 再移鼠标时重挂后的合成
 * hover 更新已重建 hover 链，落在竞态窗口之外。
 *
 * pointermove 冒泡到 document、不依赖目标元素存活：用「指针进出 rail 矩形」
 * 的**翻转**判定进出（不做进出就不动定时器，避免逐次移动反复重排 300ms）。
 * 正常路径 mouseleave 先到；两者共用单槽定时器（scheduleRailPeek），后到者
 * 覆盖，互不冲突。「外→内」翻转不在这里处理 —— onRailEnter 会把单槽定时器
 * 改挂 150ms 开启，预览继续。
 */
export function ensureRailPointerTracking(): void {
  if (railPointerTracking || typeof document === 'undefined') return
  railPointerTracking = true
  document.addEventListener(
    'pointermove',
    (e: PointerEvent) => {
      if (!railPeekOpen.value) return
      const rail = document.querySelector('.app-rail')
      if (!rail) return
      const r = rail.getBoundingClientRect()
      const inside =
        e.clientX >= r.left && e.clientX <= r.right &&
        e.clientY >= r.top && e.clientY <= r.bottom
      if (inside === pointerInsideRail) return
      pointerInsideRail = inside
      if (!inside) {
        scheduleRailPeek(() => {
          railPeekOpen.value = false
        }, RAIL_PEEK_CLOSE_DELAY)
      }
    },
    { passive: true },
  )
}

let projectCache: { id: string; project: Project } | null = null
let roleCache: { id: string; role: ProjectRoleState } | null = null
let railNavScrollTop = 0

export function readRailNavScrollTop(): number {
  return railNavScrollTop
}

export function writeRailNavScrollTop(top: number): void {
  railNavScrollTop = Number.isFinite(top) && top > 0 ? top : 0
}

export function readRailProjectCache(id: string | null | undefined): Project | null {
  if (!id || projectCache?.id !== id) return null
  return projectCache.project
}

export function writeRailProjectCache(id: string, project: Project): void {
  projectCache = { id, project }
}

/** 项目被 AI 删除或失效时清除侧栏项目展示快照。 */
export function clearRailProjectCache(id: string): void {
  if (projectCache?.id === id) projectCache = null
}

export function readRailRoleCache(id: string | null | undefined): ProjectRoleState | null {
  if (!id || roleCache?.id !== id) return null
  return roleCache.role
}

export function writeRailRoleCache(id: string, role: ProjectRoleState): void {
  roleCache = { id, role }
}

/** 只清对应项目的角色快照：快速切项目时，旧项目的失败不能清掉新项目刚写入的缓存 */
export function clearRailRoleCache(id: string): void {
  if (roleCache?.id === id) roleCache = null
}

/** 登出/切换账号 */
export function resetRailRuntime(): void {
  clearRailPeekTimer()
  railPeekOpen.value = false
  projectCache = null
  roleCache = null
  railNavScrollTop = 0
}
