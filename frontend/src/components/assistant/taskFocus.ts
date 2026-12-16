/**
 * AI 助手任务卡的焦点判据。
 *
 * 唯一真源：活跃状态、可驳回步骤状态、状态 → 焦点映射。
 * TaskStepCard / 摘要条只允许从这里 import，不得再手写第二份。
 * 只允许 `import type`：Node `--experimental-strip-types` 直接 import 本模块时依赖类型擦除。
 */
import type { V2Step, V2Task } from '../../api/aiAssistantV2'

/** 活跃任务状态：这些任务仍会推进，需要轮询/焦点。与后端 state.py 的 ALLOWED_ACTIONS 对齐。 */
export const ACTIVE_TASK_STATUSES: readonly string[] = [
  'queued',
  'running',
  'awaiting_approval',
  'needs_clarification',
  'cancelling',
  'replanning',
  'awaiting_plan_confirmation',
  'awaiting_outline',
  'awaiting_checkpoint',
]

/** 可驳回的步骤状态：与后端 replan.REJECTABLE_STEP_STATUSES 逐字对齐。 */
export const REJECTABLE_STEP_STATUSES: readonly string[] = [
  'awaiting_approval',
  'pending',
  'failed',
  'blocked',
]

export type TaskFocusKind =
  | 'clarification'
  | 'approval'
  | 'execution'
  | 'replanning'
  | 'plan_confirmation'
  | 'outline'
  | 'checkpoint'
  | 'paused'
  | 'blocked'
  | 'failed'
  | 'cancelling'
  | 'draft'
  | 'done'
  | 'unknown'

/** 是否允许自动 POST /replan/run。
 *
 * 失败状态（服务端 DTO 的 replan_error，或本地 400/busy 失败位）必须停止
 * 自动推进，只保留用户显式重试；不能把 200 + replanning 当成功继续轮询。
 */
export function shouldAutoDriveReplan(
  task: Pick<V2Task, 'status' | 'replan_error'> | null | undefined,
  replanFailed: boolean,
): boolean {
  return Boolean(task && task.status === 'replanning' && !task.replan_error && !replanFailed)
}

/** 合并一次任务快照后的失败位。
 *
 * 服务端失败信号优先；replanning 下没有信号时保留本地失败位（replan_busy
 * 是 400，回读的 DTO 不带 replan_error，不能被普通刷新清掉）；离开
 * replanning 才清空。
 */
export function nextReplanFailed(
  task: Pick<V2Task, 'status' | 'replan_error'>,
  current: boolean,
): boolean {
  if (task.status !== 'replanning') return false
  return Boolean(task.replan_error) || current
}

/** 任务状态 → 卡片当前唯一焦点的类型；未知状态不猜。 */
export function taskFocusKind(status: string): TaskFocusKind {
  switch (status) {
    case 'needs_clarification': return 'clarification'
    case 'awaiting_approval': return 'approval'
    case 'queued':
    case 'running': return 'execution'
    case 'replanning': return 'replanning'
    case 'awaiting_plan_confirmation': return 'plan_confirmation'
    case 'awaiting_outline': return 'outline'
    case 'awaiting_checkpoint': return 'checkpoint'
    case 'paused': return 'paused'
    case 'blocked': return 'blocked'
    case 'failed': return 'failed'
    case 'cancelling': return 'cancelling'
    case 'draft': return 'draft'
    case 'completed':
    case 'cancelled': return 'done'
    default: return 'unknown'
  }
}

const TERMINAL_STEP_STATUSES = ['completed', 'skipped', 'cancelled']

function isNonTerminalStep(step: V2Step): boolean {
  return !TERMINAL_STEP_STATUSES.includes(step.status)
}

/**
 * 当前唯一焦点步骤。规则按 规格固定：
 * clarification → 第一条能绑定到步骤的澄清；approval → 第一个待审批（否则第一个非终态）；
 * execution → running > awaiting_approval > pending；paused → failed/blocked > 第一个非终态；
 * blocked/failed → 只认同名步骤；其余 kind 无焦点。
 */
export function focusStepOf(
  task: Pick<V2Task, 'status' | 'steps' | 'clarifications'>,
): V2Step | null {
  const kind = taskFocusKind(task.status)
  const steps = task.steps
  switch (kind) {
    case 'clarification': {
      for (const clarification of task.clarifications ?? []) {
        if (!clarification.step_id) continue
        const bound = steps.find((step) => step.step_key === clarification.step_id)
        if (bound) return bound
      }
      return null
    }
    case 'approval':
      return steps.find((step) => step.status === 'awaiting_approval')
        ?? steps.find(isNonTerminalStep)
        ?? null
    case 'execution':
      return steps.find((step) => step.status === 'running')
        ?? steps.find((step) => step.status === 'awaiting_approval')
        ?? steps.find((step) => step.status === 'pending')
        ?? null
    case 'paused':
      return steps.find((step) => step.status === 'failed' || step.status === 'blocked')
        ?? steps.find(isNonTerminalStep)
        ?? null
    case 'checkpoint':
      return steps.find((step) => step.status === 'waiting_manual')
        ?? steps.find(isNonTerminalStep)
        ?? null
    case 'blocked':
      return steps.find((step) => step.status === 'blocked') ?? null
    case 'failed':
      return steps.find((step) => step.status === 'failed') ?? null
    default:
      return null
  }
}

/** 可驳回步骤：任务有 reject 动作 + 步骤状态与后端同口径。任务状态不参与本判据。 */
export function rejectableSteps(task: Pick<V2Task, 'steps' | 'allowed_actions'>): V2Step[] {
  if (!task.allowed_actions?.includes('reject')) return []
  return task.steps.filter((step) => REJECTABLE_STEP_STATUSES.includes(step.status))
}

/** 单比例进度：只统计 completed，percent 四舍五入，空任务为 0。 */
export function taskProgress(task: Pick<V2Task, 'steps'>): { done: number; total: number; percent: number } {
  const total = task.steps.length
  const done = task.steps.filter((step) => step.status === 'completed').length
  return { done, total, percent: total ? Math.round((done / total) * 100) : 0 }
}

/** planner 申报的缺失素材：任一 kind="asset" 即命中，无文件名返回空字符串。 */
export function missingAssetName(
  items: readonly { kind?: string; name?: string }[] | null | undefined,
): string | null {
  if (!items) return null
  for (const item of items) {
    if (item.kind === 'asset') return item.name ?? ''
  }
  return null
}

/**
 * 当前任务：保留用户已选任务（终态也可回顾）；列表被服务端截断时，
 * 已选任务不在响应里不能当成「已消失」，否则 51+ 任务会每 3s 被轮询
 * 重置到别的任务、旧卡反复折叠。完整列表确认消失才回落。
 * 回落顺序：第一个活跃任务 → 列表第一条 → null。
 */
export function resolveCurrentTaskId(
  previous: string | null,
  tasks: readonly Pick<V2Task, 'id' | 'status' | 'updated_at'>[],
  truncated = false,
): string | null {
  if (previous != null) {
    if (tasks.some((task) => task.id === previous)) return previous
    if (truncated) return previous
  }
  const active = tasks.find((task) => ACTIVE_TASK_STATUSES.includes(task.status))
  if (active) return active.id
  return tasks[0]?.id ?? null
}

/**
 * 把任务列表快照的「列表级事实」合进卡片本地完整任务。
 *
 * 列表接口不带 output、plan 为空（服务端 include_plan/include_output=false），
 * 但带最新 status / allowed_actions / 同名步骤状态。折叠卡不轮询，只能靠
 * 这份快照吸收后台完成/暂停/恢复；因此这里只覆盖列表可信字段，绝不覆盖
 * 本地已加载的 plan、步骤 input/output/form/impact（草稿在组件 ref 里，
 * 本函数也碰不到）。旧快照（updated_at 更小）返回 local，防止晚到的列表
 * 响应把动作响应刚推进的状态倒回去；无变化也返回 local，避免 watcher
 * applyTask → emit → taskCards 更新 → watcher 的循环。
 */
export function mergeTaskSnapshot(local: V2Task, snapshot: V2Task): V2Task {
  if (local.id !== snapshot.id) return local
  if (snapshot.updated_at < local.updated_at) return local

  const snapshotSteps = new Map(snapshot.steps.map((step) => [step.step_key, step]))
  let stepsChanged = false
  // 若本地是尚未编译步骤的 awaiting_outline（0 步），而快照已带新编译出的步骤，吸收列表步骤以便折叠卡显示步数；
  // 已有本地步骤时仍只更新同名步骤状态，避免列表裁剪载荷覆盖本地完整步骤（保持既有契约）。
  const steps = local.steps.length === 0 && snapshot.steps.length > 0
    ? ((stepsChanged = true), [...snapshot.steps])
    : local.steps.map((localStep) => {
    const snapshotStep = snapshotSteps.get(localStep.step_key)
    if (!snapshotStep) return localStep
    const mergedStep: V2Step = {
      ...localStep,
      status: snapshotStep.status,
      approval_digest: snapshotStep.approval_digest,
      error_code: snapshotStep.error_code,
      error_message: snapshotStep.error_message !== undefined
        ? snapshotStep.error_message : localStep.error_message,
      error_message_en: snapshotStep.error_message_en !== undefined
        ? snapshotStep.error_message_en : localStep.error_message_en,
      attempts: snapshotStep.attempts,
    }
    if (mergedStep.status !== localStep.status
      || mergedStep.approval_digest !== localStep.approval_digest
      || mergedStep.error_code !== localStep.error_code
      || mergedStep.error_message !== localStep.error_message
      || mergedStep.error_message_en !== localStep.error_message_en
      || mergedStep.attempts !== localStep.attempts) {
      stepsChanged = true
    }
    return mergedStep
  })

  const merged: V2Task = {
    ...local,
    status: snapshot.status,
    allowed_actions: snapshot.allowed_actions ?? local.allowed_actions,
    updated_at: snapshot.updated_at,
    goal: snapshot.goal,
    summary: snapshot.summary,
    project_id: snapshot.project_id !== undefined ? snapshot.project_id : local.project_id,
    revision: snapshot.revision ?? local.revision,
    plan_version: snapshot.plan_version ?? local.plan_version,
    outline: snapshot.outline !== undefined ? snapshot.outline : local.outline,
    proposed_plan: snapshot.proposed_plan !== undefined
      ? snapshot.proposed_plan : local.proposed_plan,
    replan_feedback: snapshot.replan_feedback !== undefined
      ? snapshot.replan_feedback : local.replan_feedback,
    replan_error: snapshot.replan_error !== undefined
      ? snapshot.replan_error : local.replan_error,
    clarifications: snapshot.clarifications ?? local.clarifications,
    steps,
  }
  const taskChanged = merged.status !== local.status
    || JSON.stringify(merged.allowed_actions) !== JSON.stringify(local.allowed_actions)
    || merged.updated_at !== local.updated_at
    || merged.goal !== local.goal
    || merged.summary !== local.summary
    || merged.project_id !== local.project_id
    || merged.revision !== local.revision
    || merged.plan_version !== local.plan_version
    || JSON.stringify(merged.outline) !== JSON.stringify(local.outline)
    || JSON.stringify(merged.proposed_plan) !== JSON.stringify(local.proposed_plan)
    || merged.replan_feedback !== local.replan_feedback
    || JSON.stringify(merged.replan_error) !== JSON.stringify(local.replan_error)
    || JSON.stringify(merged.clarifications) !== JSON.stringify(local.clarifications)
  return taskChanged || stepsChanged ? merged : local
}

/**
 * 补充信息区驳回的展开决策：收起不改变状态；展开时若已有理由且原目标仍在
 * 可驳回列表中，保留原目标（避免「选 B、写理由、折叠再展开」后目标变 A，
 * 一提交就用 B 的理由驳回 A）；否则选第一个可驳回步骤并清空旧理由。
 */
export function nextClarifyRejectTarget(
  opening: boolean,
  previousKey: string | null,
  draft: string,
  rejectableKeys: readonly string[],
): { stepKey: string | null; draft: string } {
  if (!opening) return { stepKey: previousKey, draft }
  if (draft.trim() && previousKey != null && rejectableKeys.includes(previousKey)) {
    return { stepKey: previousKey, draft }
  }
  return { stepKey: rejectableKeys[0] ?? null, draft: '' }
}

/** 摘要条排序：updated_at 倒序，同一时刻按 id 倒序；返回新数组，不改输入。 */
export function sortTasksForSummary<T extends Pick<V2Task, 'id' | 'status' | 'updated_at'>>(
  tasks: readonly T[],
): T[] {
  return [...tasks].sort((a, b) => {
    if (a.updated_at !== b.updated_at) return a.updated_at < b.updated_at ? 1 : -1
    return b.id.localeCompare(a.id)
  })
}

/** 列表达到服务端上限（50）时提示可能截断；只做长度判定，不猜是否真被截断。 */
export function taskListTruncated(tasks: readonly unknown[]): boolean {
  return tasks.length >= 50
}

/**
 * 计划卡页码夹逼：steps 增删后页码必须落在 [0, length-1]；空计划回落 0。
 * 抽成纯函数而不是在组件里再写一份 Math.min/Math.max，守卫才能做行为级边界验证。
 */
export function clampPageIndex(index: number, length: number): number {
  if (length <= 0) return 0
  return Math.min(Math.max(index, 0), length - 1)
}
