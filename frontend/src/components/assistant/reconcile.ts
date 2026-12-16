/**
 * 对账卡的纯判据与数据契约。
 *
 * 后端下发的事实源是 router 的 `V2EffectRead`；这里只镜像展示需要的字段。
 * 「哪些状态算未决 / 可裁决 / 已终结」集中在这一个模块——卡片、步骤卡接线与
 * 前端守卫都从这里取，禁止各写一份（两份手写状态表必然漂移）。
 */
export interface ReconcileEffect {
  id: string
  step_key: string
  effect_ordinal: number
  generation: number
  tool_name: string | null
  state: string
  reconcile_kind: string | null
  attempt_no: number
  input_digest: string
  dispatched_at: string | null
  external_deadline_at: string | null
  finished_at: string | null
}

export type ReconcileDecision = 'succeeded' | 'not_executed'

/** 与后端 effects.enums.EFFECT_STATES 逐值对应（守卫对照两份源文件）。 */
export const RECONCILE_EFFECT_STATES = [
  'prepared',
  'dispatched',
  'succeeded',
  'failed_known',
  'ambiguous',
  'reconciled_succeeded',
  'reconciled_not_executed',
  'abandoned',
] as const

/** 未决：还会阻塞步骤完成、需要人工事实裁决。 */
export const OPEN_EFFECT_STATES = ['prepared', 'dispatched', 'ambiguous'] as const
/** 结论已落地：再次 reconcile 后端会报 effect_already_reconciled。 */
export const CONCLUDED_EFFECT_STATES = [
  'reconciled_succeeded',
  'reconciled_not_executed',
] as const
/** 成功侧已知结果。 */
export const SUCCEEDED_EFFECT_STATES = [
  'succeeded',
  'reconciled_succeeded',
] as const

export function isOpenEffect(effect: ReconcileEffect): boolean {
  return (OPEN_EFFECT_STATES as readonly string[]).includes(effect.state)
}

/** 只有 ambiguous（以及 commit 未知残留的 prepared）允许人工下结论。 */
export function isConcludable(effect: ReconcileEffect): boolean {
  return effect.state === 'ambiguous' || effect.state === 'prepared'
}

/** prepared 只可能是「未派发/提交结果未知」：后端不接受 succeeded 结论。 */
export function canConfirmSucceeded(effect: ReconcileEffect): boolean {
  return effect.state === 'ambiguous'
}

/** dispatched：已发出、后端尚未按 deadline 转 ambiguous，不得抢跑裁决。 */
export function awaitsDeadline(effect: ReconcileEffect): boolean {
  return effect.state === 'dispatched'
}

export function isConcluded(effect: ReconcileEffect): boolean {
  return (CONCLUDED_EFFECT_STATES as readonly string[]).includes(effect.state)
}

/** 已确认未执行 → 允许走 confirm_retry（新代）再发。 */
export function canConfirmRetry(effects: ReconcileEffect[]): boolean {
  return effects.some((effect) => effect.state === 'reconciled_not_executed')
}

/**
 * 任务状态 → 对账卡权限（P1-1：取消带 effect 的任务债务不可丢弃，也不可复活）。
 *
 * - ``awaiting_reconciliation``：可登记结论，也可 confirm_retry 新代；
 * - ``cancelled_with_effect``：已取消但外部请求无法撤回——**只**允许登记
 *   外部事实（债务必须能对账），绝不重新执行、也不恢复计划；
 * - 其余状态：只读展示。
 *
 * 卡片与步骤卡都从这里取，禁止在模板里各写一份状态判断。
 */
export function reconcileGate(status: string): { canAct: boolean; canRetry: boolean } {
  const awaiting = status === 'awaiting_reconciliation'
  return {
    canAct: awaiting || status === 'cancelled_with_effect',
    canRetry: awaiting,
  }
}

/** 部分成功：有成功也有未成功/未执行/废弃——剩余风险必须显式提示。 */
export function hasPartialSuccess(effects: ReconcileEffect[]): boolean {
  const succeeded = effects.filter((effect) =>
    (SUCCEEDED_EFFECT_STATES as readonly string[]).includes(effect.state),
  ).length
  const failed = effects.filter((effect) =>
    ['failed_known', 'reconciled_not_executed', 'abandoned'].includes(effect.state),
  ).length
  return succeeded > 0 && failed > 0
}

export function shortenDigest(digest: string, length = 12): string {
  return (digest || '').slice(0, length)
}

export function evidenceIsValid(text: string): boolean {
  const value = (text || '').trim()
  return value.length > 0 && value.length <= 2000
}

/** 一次性确认令牌：confirm_retry 与代次共同构成幂等键。 */
export function newConfirmationToken(): string {
  const cryptoApi = (globalThis as { crypto?: { randomUUID?: () => string } }).crypto
  if (cryptoApi?.randomUUID) return cryptoApi.randomUUID()
  return `reconcile-${Date.now()}-${Math.random().toString(16).slice(2)}`
}
