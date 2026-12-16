/**
 * prefill 一次性消费标记。
 *
 * 为什么是模块级 Set 而不是组件 ref：TaskStepCard 会被「本地 plan 路径」与
 * 「历史会话恢复路径」重复挂载，还有 3s 轮询反复 applyTask——消费标记必须
 * 跨重挂载/轮询生效，否则同一个 prefill 会被反复 bridge.apply。
 *
 * 为什么不写 localStorage/sessionStorage：prefill 只是 UI 交互态，刷新后
 * 「上次会话的卡片」不该凭空重放代填（与 assistantHandoff 的不持久化裁决
 * 同一口径）；模块级 Set 天然随页面刷新清空。
 *
 * key = `${taskId}:${stepKey}`：不带 taskId 会让「任务 1 的 s1」被「任务 2
 * 的 s1」误判成已消费（守卫有跨任务用例钉住）。
 *
 * 消费时机：只有 bridge.apply 最终 ok === true
 * 才 mark；pending / 失败 / cancelled 一律不 mark，由组件的 prefillPending
 * 展示「待填入」，用户点「打开并填入/重试」时先 reset 再消费。
 */

const consumed = new Set<string>()

function keyOf(taskId: string, stepKey: string): string {
  return `${taskId}:${stepKey}`
}

export function markPrefillConsumed(taskId: string, stepKey: string): void {
  consumed.add(keyOf(taskId, stepKey))
}

export function isPrefillConsumed(taskId: string, stepKey: string): boolean {
  return consumed.has(keyOf(taskId, stepKey))
}

export function resetPrefillConsumed(taskId: string, stepKey: string): void {
  consumed.delete(keyOf(taskId, stepKey))
}

/** 只给守卫构造「历史会话恢复时消费标记为空」的场景；不进生产调用链。 */
export function __setPrefillConsumedForTest(taskId: string, stepKey: string, value: boolean): void {
  if (value) markPrefillConsumed(taskId, stepKey)
  else resetPrefillConsumed(taskId, stepKey)
}
