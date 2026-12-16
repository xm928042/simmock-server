/**
 * 数据银行抽屉消费一次性 AI handoff 的纯判定。
 *
 * 为什么单独成文件：串行化（覆盖确认框未决时不并发消费第二份 draft）、项目匹配
 * 与只读门禁都是**行为判据**。如果只在 .vue 里写，守卫就只能复制一份镜像；
 * review G1 的教训是镜像会与生产编排漂移（生产改坏、镜像仍绿）。
 * 这里给组件与守卫同一份真源。
 *
 * 本文件不碰 store、不发请求：只接收状态快照返回决策，副作用（打开弹窗、
 * 清 handoff、toast）由组件执行。
 */
import type { BankOpHandoffPayload } from '../stores/assistantHandoff.ts'

export interface BankOpHandoffConsumeInput {
  /** 抽屉当前是否可见 */
  visible: boolean
  /** 抽屉绑定的项目 id（route/props） */
  drawerProjectId: string
  /** 只读访客：弹窗打不开，也不得消费草稿 */
  readonly: boolean
  /**
   * 消费进行中：已开始解析（可能正在 getOperation）**或**已把 draft 交给
   * BankOpDialog、尚未收到 `draft-consumed`（含覆盖确认框未决）。
   *
   * 这段时间新 handoff 必须留在 store 里排队，不能替换 prop —— 否则两份
   * draft 并发消费，旧确认框的结果会把新草稿 SQL 覆盖回去。
   */
  busy: boolean
  /** store 里的待消费 handoff（一次性内存跳转） */
  pending: BankOpHandoffPayload | null
}

export type BankOpHandoffConsumeDecision =
  | { action: 'skip'; reason: 'hidden' | 'no-pending' | 'project-mismatch' | 'busy' | 'readonly' }
  | { action: 'consume'; draft: BankOpHandoffPayload }

/**
 * 判定本次是否该消费 pending。
 *
 * 顺序即优先级：不可见 → 没东西 → 不是本项目 → 串行化门（busy）→ 只读。
 * `busy` 放在只读之前：只读是「不能消费」，busy 是「已经有一份在消费」，
 * 两种都不动 pending，但排障时原因必须可区分。
 */
export function planBankOpHandoffConsume(
  input: BankOpHandoffConsumeInput,
): BankOpHandoffConsumeDecision {
  if (!input.visible) return { action: 'skip', reason: 'hidden' }
  const draft = input.pending
  if (!draft) return { action: 'skip', reason: 'no-pending' }
  if (draft.project_id !== input.drawerProjectId) return { action: 'skip', reason: 'project-mismatch' }
  if (input.busy) return { action: 'skip', reason: 'busy' }
  if (input.readonly) return { action: 'skip', reason: 'readonly' }
  /** 原样保留整单 prefill / 消歧提示，不在这里增删字段或改写签名。 */
  return { action: 'consume', draft }
}

/**
 * 异步 `getOperation` 返回后，本次 handoff 是否仍然有效。
 *
 * 失效的四种形态：抽屉已关、项目已切、handoff 已被更新的一份覆盖、已被清空。
 * 任一成立都不许继续打开弹窗 —— 尤其不能把项目 A 的操作行开进项目 B 的抽屉。
 */
export function isBankOpHandoffStillCurrent(input: {
  pending: BankOpHandoffPayload | null
  draft: BankOpHandoffPayload
  visible: boolean
  drawerProjectId: string
}): boolean {
  return input.visible
    && input.drawerProjectId === input.draft.project_id
    && input.pending === input.draft
}

/**
 * WorkbenchView：handoff 属于当前路由项目时才自动打开数据银行抽屉。
 * 跨项目时 assistantPageBridge 已经 router.push 到目标项目，本函数不负责导航。
 */
export function shouldOpenBankDrawerFor(
  pending: BankOpHandoffPayload | null,
  projectId: string,
): boolean {
  return pending !== null && pending.project_id === projectId
}
