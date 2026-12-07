/**
 * AI 工作流状态机与 Effect Scope LIFO 撤回前端纯函数工具。
 */
import type {
  DirectActionKind,
  EffectScopeDto,
  PlannedStepInputDto,
  WorkflowEffectDto,
  WorkflowStepDto,
  WorkflowTaskDto,
} from '../api/aiWorkflow.ts'

export type EpTagType = 'primary' | 'success' | 'warning' | 'danger' | 'info'

export function statusTagType(status: string): EpTagType {
  switch (status) {
    case 'succeeded':
    case 'completed':
    case 'applied':
      return 'success'
    case 'approved':
    case 'running':
      return 'primary'
    case 'awaiting_outline':
    case 'awaiting_clarification':
    case 'awaiting_approval':
    case 'awaiting_reconcile':
    case 'replanning':
    case 'ambiguous':
    case 'paused':
      return 'warning'
    case 'failed':
    case 'rejected':
    case 'cancelled':
      return 'danger'
    default:
      return 'info'
  }
}

/**
 * Strict LIFO invariant: only the latest succeeded effect whose `scope_epoch` matches
 * the scope's current `epoch` (with `active_effect_id === null` and `epoch > 0`) can be undone.
 */
export function isLatestUndoableEffect(
  effect: Pick<WorkflowEffectDto, 'state' | 'effect_scope_key' | 'scope_epoch'>,
  scopes: ReadonlyArray<Pick<EffectScopeDto, 'effect_scope_key' | 'active_effect_id' | 'epoch'>>,
): boolean {
  if (effect.state !== 'succeeded' || effect.scope_epoch === null || effect.scope_epoch <= 0) {
    return false
  }
  const scope = scopes.find((s) => s.effect_scope_key === effect.effect_scope_key)
  if (!scope) return false
  return scope.active_effect_id === null && scope.epoch > 0 && effect.scope_epoch === scope.epoch
}

export function canApproveStep(
  task: Pick<WorkflowTaskDto, 'status'> | null | undefined,
  step: Pick<WorkflowStepDto, 'status'> | null | undefined,
): boolean {
  if (!task || !step) return false
  if (!['awaiting_approval', 'running', 'failed', 'paused'].includes(task.status)) {
    return false
  }
  return !['succeeded', 'running', 'ambiguous'].includes(step.status)
}

export function canRejectStep(
  task: Pick<WorkflowTaskDto, 'status'> | null | undefined,
  step: Pick<WorkflowStepDto, 'status'> | null | undefined,
): boolean {
  if (!task || !step) return false
  if (!['awaiting_approval', 'running', 'failed', 'paused'].includes(task.status)) {
    return false
  }
  return ['awaiting_approval', 'approved', 'pending', 'failed', 'rejected'].includes(step.status)
}

export function canGrantStep(
  step: Pick<WorkflowStepDto, 'grant_mode'> | null | undefined,
): boolean {
  return Boolean(step && step.grant_mode === 'session_grantable')
}

export function canRunTask(task: Pick<WorkflowTaskDto, 'status' | 'pause_requested'> | null | undefined): boolean {
  if (!task || task.pause_requested) return false
  return ['awaiting_approval', 'running'].includes(task.status)
}

export function canPauseTask(task: Pick<WorkflowTaskDto, 'status'> | null | undefined): boolean {
  return Boolean(task && ['awaiting_approval', 'running', 'failed'].includes(task.status))
}

export function canResumeTask(task: Pick<WorkflowTaskDto, 'status'> | null | undefined): boolean {
  return Boolean(task && task.status === 'paused')
}

export function canReconcileTask(task: Pick<WorkflowTaskDto, 'status'> | null | undefined): boolean {
  return Boolean(task && task.status === 'awaiting_reconcile')
}

export function inferDirectActionGrantSpec(
  kind: DirectActionKind,
  hasOperationId = false,
): { capability: string; action: 'create' | 'update' } | null {
  switch (kind) {
    case 'template':
      return { capability: 'template_edit', action: 'update' }
    case 'project':
      return { capability: 'project_create', action: 'create' }
    case 'sql':
      return { capability: 'sql_operation', action: hasOperationId ? 'update' : 'create' }
    case 'delete':
      return null
  }
}

export function parseUuidCsvList(raw: string): string[] {
  return raw
    .split(/[\s,]+/)
    .map((s) => s.trim())
    .filter(Boolean)
}

export type DagValidationIssue =
  | { code: 'empty_steps' }
  | { code: 'empty_step_key'; index: number }
  | { code: 'whitespace_step_key'; stepKey: string }
  | { code: 'duplicate_step_key'; stepKey: string }
  | { code: 'missing_dependency'; stepKey: string; dependency: string }
  | { code: 'cycle_detected'; stepKey: string }

/**
 * Client-side pre-flight check matching `simmock-server::ai::workflow::validate_step_dag`.
 */
export function validateWorkflowDagDraft(
  steps: ReadonlyArray<Pick<PlannedStepInputDto, 'step_key' | 'depends_on'>>,
): DagValidationIssue | null {
  if (steps.length === 0) {
    return { code: 'empty_steps' }
  }
  const keys = new Set<string>()
  for (let i = 0; i < steps.length; i += 1) {
    const raw = steps[i].step_key
    const trimmed = raw.trim()
    if (!trimmed) {
      return { code: 'empty_step_key', index: i }
    }
    if (raw !== trimmed) {
      return { code: 'whitespace_step_key', stepKey: raw }
    }
    if (keys.has(trimmed)) {
      return { code: 'duplicate_step_key', stepKey: trimmed }
    }
    keys.add(trimmed)
  }

  const adj = new Map<string, string[]>()
  for (const step of steps) {
    for (const depRaw of step.depends_on) {
      const dep = depRaw.trim()
      if (depRaw !== dep) {
        return { code: 'whitespace_step_key', stepKey: depRaw }
      }
      if (!keys.has(dep) || dep === step.step_key) {
        return { code: 'missing_dependency', stepKey: step.step_key, dependency: depRaw }
      }
    }
    adj.set(step.step_key, [...step.depends_on])
  }

  const state = new Map<string, number>() // 0/undef = unvisited, 1 = visiting, 2 = visited
  const visit = (node: string): string | null => {
    const cur = state.get(node) ?? 0
    if (cur === 1) return node
    if (cur === 2) return null
    state.set(node, 1)
    for (const dep of adj.get(node) ?? []) {
      const hit = visit(dep)
      if (hit) return hit
    }
    state.set(node, 2)
    return null
  }

  for (const step of steps) {
    const cycleNode = visit(step.step_key)
    if (cycleNode) {
      return { code: 'cycle_detected', stepKey: cycleNode }
    }
  }
  return null
}

export function formatUsdCost(value: number | null | undefined): string {
  if (typeof value !== 'number' || !Number.isFinite(value) || value < 0) {
    return '$0.0000'
  }
  return `$${value.toFixed(4)}`
}

export function maskApiKeyHint(hasKey: boolean): string {
  return hasKey ? 'sk-••••••••' : ''
}

export interface ParsedSseEvent {
  event: string
  data: string
}

export function parseSseEventChunk(rawChunk: string): ParsedSseEvent[] {
  const frames = rawChunk.split(/\r?\n\r?\n/)
  const out: ParsedSseEvent[] = []
  for (const frame of frames) {
    const trimmed = frame.trim()
    if (!trimmed) continue
    let event = 'message'
    const dataLines: string[] = []
    for (const line of trimmed.split(/\r?\n/)) {
      if (line.startsWith('event:')) {
        event = line.slice(6).trim()
      } else if (line.startsWith('data:')) {
        dataLines.push(line.slice(5).trimStart())
      }
    }
    if (dataLines.length > 0) {
      out.push({ event, data: dataLines.join('\n') })
    }
  }
  return out
}
