/**
 * 任务 / 步骤状态的视觉语义。
 *
 * 改为「一处状态 + 图标」。颜色只做辅助，图标承担主要语义，文字留在
 * tooltip / aria-label 里（不靠颜色传达信息）。
 *
 * 纯函数模块：返回图标种类与色调，**不 import 任何 Vue 组件**，
 * 以便 `node --experimental-strip-types` 直接单测。
 */

export type TaskStatusTone = 'success' | 'danger' | 'warning' | 'primary' | 'muted'

export type TaskStatusIconKind =
  | 'check'
  | 'warning'
  | 'close'
  | 'clock'
  | 'loading'
  | 'pause'
  | 'edit'
  | 'help'

export interface TaskStatusVisual {
  tone: TaskStatusTone
  icon: TaskStatusIconKind
}

/**
 * 状态口径与后端 state.py / workflow.py 对齐：
 * completed → 绿勾
 * blocked → 红色感叹号；failed → 红叉
 * cancelled（被跳过）→ 黄叉
 * 等待人工 → 琥珀色时钟
 * running/replanning → 蓝色旋转
 * 其余未知状态不猜，用灰色问号兜底
 */
const VISUALS: Record<string, TaskStatusVisual> = {
  completed: { tone: 'success', icon: 'check' },
  blocked: { tone: 'danger', icon: 'warning' },
  failed: { tone: 'danger', icon: 'close' },
  cancelled: { tone: 'warning', icon: 'close' },
  awaiting_approval: { tone: 'warning', icon: 'clock' },
  needs_clarification: { tone: 'warning', icon: 'clock' },
  awaiting_plan_confirmation: { tone: 'warning', icon: 'clock' },
  awaiting_outline: { tone: 'warning', icon: 'clock' },
  awaiting_checkpoint: { tone: 'warning', icon: 'pause' },
  waiting_manual: { tone: 'warning', icon: 'pause' },
  skipped: { tone: 'warning', icon: 'close' },
  undone: { tone: 'warning', icon: 'close' },
  pending: { tone: 'muted', icon: 'clock' },
  queued: { tone: 'warning', icon: 'clock' },
  paused: { tone: 'warning', icon: 'pause' },
  running: { tone: 'primary', icon: 'loading' },
  replanning: { tone: 'primary', icon: 'loading' },
  cancelling: { tone: 'muted', icon: 'loading' },
  draft: { tone: 'muted', icon: 'edit' },
}

export function statusVisual(status: string | null | undefined): TaskStatusVisual {
  return VISUALS[status ?? ''] ?? { tone: 'muted', icon: 'help' }
}

/** 只有运行类状态需要旋转；其余图标静止（prefers-reduced-motion 另有兜底）。 */
export function statusSpins(status: string | null | undefined): boolean {
  return statusVisual(status).icon === 'loading'
}
