import type { V2Step, V2Task } from '@/api/aiAssistantV2'

export type TaskActionMode = 'single' | 'all'

export type BatchNextResult =
  | { kind: 'approve'; step: V2Step }
  | { kind: 'paused_delete'; step: V2Step }
  | { kind: 'done' }

/** 删除等高危步骤（需逐项核对影响范围）永不参与自动批量批准；普通 update_* 步可正常批量推进。 */
export function isHighRiskDeleteStep(
  step: Pick<V2Step, 'tool_name' | 'grant_mode' | 'impact'>,
): boolean {
  const name = (step.tool_name || '').trim().toLowerCase()
  return (
    step.grant_mode === 'per_action'
    || name.startsWith('delete_')
    || name.endsWith('.delete')
    || name.endsWith('_delete')
  )
}

/** 仅当任务卡步骤数大于 1 时，批准/拒绝按钮才展示下拉小三角切换批量模式。 */
export function hasMultiStepBatchToggle(
  task: Pick<V2Task, 'steps'> | null | undefined,
): boolean {
  return (task?.steps?.length ?? 0) > 1
}

/** 从当前任务中挑出下一个可继续批量批准的待审批步骤；遇删除步骤立即暂停。 */
export function nextBatchApprovableStep(
  task: Pick<V2Task, 'steps'>,
  isBlocked: (step: V2Step) => boolean,
): BatchNextResult {
  const ready = task.steps.find(
    (s) => s.status === 'awaiting_approval' && Boolean(s.approval_digest) && !isBlocked(s),
  )
  if (!ready) return { kind: 'done' }
  if (isHighRiskDeleteStep(ready)) {
    return { kind: 'paused_delete', step: ready }
  }
  return { kind: 'approve', step: ready }
}
