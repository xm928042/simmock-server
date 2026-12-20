/**
 * V2 任务状态转换（纯函数）。
 *
 * 任务卡的 approve / continue / 3s 轮询都会用同一份逻辑更新状态。把「哪些步骤
 * 刚完成、任务是否刚进入终态」从组件里抽出来，是为了能直接跑逻辑测试，而不是
 * 只拿源码字符串守卫（那种守卫会跟着实现一起漂移）。
 *
 * 首次挂载（prev === null）必须返回空转换：历史会话里已经完成的任务卡不应在
 * 恢复时再弹一次「执行成功」。
 */

export interface TaskProgressStep {
  step_key: string
  status: string
  /* V2Step.tool_name 透传；缺省不参与本文件判定。 */
  tool_name?: string
  /** V2Step.output 透传：prefill 排除判据（visibleCompletedStepKeys）读它。 */
  output?: Record<string, unknown> | null
}

export interface TaskProgressTask {
  status: string
  steps?: TaskProgressStep[] | null
}

export interface TaskProgressDiff {
  /** 本次从非 completed 变成 completed 的步骤 key（保持后端返回顺序）。 */
  newlyCompletedStepKeys: string[]
  /** 本次从非 completed 进入 completed 终态。 */
  enteredCompleted: boolean
  /** 本次进入 failed / blocked 终态。 */
  enteredFailed: boolean
  /** 本次因撤回/取消回滚从 completed 退回非 completed 的步骤 key（仅非空时附带）。 */
  revertedStepKeys?: string[]
}

const EMPTY: TaskProgressDiff = {
  newlyCompletedStepKeys: [],
  enteredCompleted: false,
  enteredFailed: false,
}

const FAILED_STATUSES = new Set(['failed', 'blocked'])

/**
 * 步骤 output.prefill 存在（非 null/undefined）即「载荷已生成」，不是可见执行。
 * 单一真源：shouldNotifyTaskProgress 与 visibleCompletedStepKeys 都走这里，
 * 禁止第二份 prefill 判据（两份手写实现必然漂移）。
 */
function isPrefillStep(
  step: { output?: Record<string, unknown> | null } | undefined,
): boolean {
  const prefill = step?.output?.prefill
  return prefill !== null && prefill !== undefined
}

export function diffTaskProgress(
  prev: TaskProgressTask | null,
  next: TaskProgressTask,
): TaskProgressDiff {
  if (prev == null) return { ...EMPTY, newlyCompletedStepKeys: [] }

  const before = new Set(
    (prev.steps ?? [])
      .filter((step) => step.status === 'completed')
      .map((step) => step.step_key),
  )
  const newlyCompletedStepKeys = (next.steps ?? [])
    .filter((step) => step.status === 'completed' && !before.has(step.step_key))
    .map((step) => step.step_key)

  const nextByKey = new Map((next.steps ?? []).map((step) => [step.step_key, step.status]))
  const revertedStepKeys = (prev.steps ?? [])
    .filter((step) => {
      if (step.status !== 'completed') return false
      const nextStatus = nextByKey.get(step.step_key)
      return nextStatus !== undefined && nextStatus !== 'completed'
    })
    .map((step) => step.step_key)

  const diff: TaskProgressDiff = {
    newlyCompletedStepKeys,
    enteredCompleted: prev.status !== 'completed' && next.status === 'completed',
    enteredFailed:
      !FAILED_STATUSES.has(prev.status) && FAILED_STATUSES.has(next.status),
  }
  if (revertedStepKeys.length > 0) {
    diff.revertedStepKeys = revertedStepKeys
  }
  return diff
}

/**
 * 这次状态更新是否值得广播“页面该刷新了”。
 *
 * 判定必须是纯函数而不是组件里的裸 if：3s 轮询每 3 秒走一次 applyTask，
 * 一旦条件退化成无条件（或被删掉），活跃任务会持续广播、工作台反复重拉目录树。
 * 守卫测试直接喂 diff 就能钉住这个语义，不依赖源码字符串。
 *
 * Ruling 19：prefill-only 的新完成不计为可见进度——prefill 只是「载荷已生成」
 * 的步骤（后端 completed 只代表这一含义），把它当成「执行成功」广播/弹 toast
 * 就是假成功。steps 缺省时保持旧布尔语义（本文件早于 prefill 的调用方）。
 */
export function shouldNotifyTaskProgress(
  diff: TaskProgressDiff,
  steps?: readonly (TaskProgressStep | { step_key: string; status: string; output?: Record<string, unknown> | null })[] | null,
): boolean {
  if ((diff.revertedStepKeys?.length ?? 0) > 0) return true
  if (steps != null) {
    const visible = visibleCompletedStepKeys(diff, steps)
    if (visible.length > 0) return true
    // 失败永远提示（与 prefill 无关）。
    if (diff.enteredFailed) return true
    // 没有可见完成、也没有整体完成：新完成全是 prefill（或没有新完成），抑制。
    if (!diff.enteredCompleted) return false
    // 整体进入 completed 不能只看新完成：末步可能上一轮就已完成（不在
    // newlyCompletedStepKeys 里）。只要 steps 中存在任一非 prefill 的
    // completed 步骤就是真实完成；全 prefill 才抑制（Ruling 19）。
    // steps 里没有任何 completed 步骤（含 steps=[]）保持旧语义广播一次。
    const completed = steps.filter((step) => step.status === 'completed')
    return completed.length === 0 || completed.some((step) => !isPrefillStep(step))
  }
  return (
    diff.newlyCompletedStepKeys.length > 0
    || diff.enteredCompleted
    || diff.enteredFailed
  )
}

/**
 * 本次新完成的步骤里，**对用户可见的**（不带 output.prefill 的）step key，
 * 保持后端返回顺序。
 *
 * Ruling 19：成功 toast / emitAssistantApplied 的计数只认这份清单；组件不得
 * 手写 `newlyCompletedStepKeys.length`（第二份计数必然与这里漂移）。
 * output 为 null / output.prefill 为 null 的步骤是普通完成，可见。
 * 将用它派生 assistantApplied 的 resource 扩展字段。
 */
export function visibleCompletedStepKeys(
  diff: Pick<TaskProgressDiff, 'newlyCompletedStepKeys'>,
  steps: readonly (TaskProgressStep | { step_key: string; status: string; output?: Record<string, unknown> | null })[] | null | undefined,
): string[] {
  if (steps == null) return [...diff.newlyCompletedStepKeys]
  const byKey = new Map(steps.map((step) => [step.step_key, step]))
  return diff.newlyCompletedStepKeys.filter((key) => !isPrefillStep(byKey.get(key)))
}