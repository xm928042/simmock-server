/**
 * 有效默认（effective default）—— 与后端 `mock_router.effective_default`
 * / `select_example` 同一口径。
 *
 * 规则：显式 `is_default=true` 优先；没有显式默认时，id 最小的响应模板
 * 接替默认（"第一个当默认"）。删除当前默认后，剩余模板里 id 最小者自动
 * 接替 —— 因此前端只需要在读取时计算，不需要为删除路径补写库请求。
 *
 * 为什么独立成纯函数：默认标签、初始选中、删除回落、批量删除提示全都
 * 依赖它；散在组件里各写一遍必然漂移（该仓库反复吃亏的那类缺陷）。
 */

export interface EffectiveDefaultCandidate {
  id: string
  is_default: boolean
}

/**
 * 返回当前有效默认的 id；空列表返回 null。
 *
 * 多显式默认属于脏数据（后端约束最多 1 条）：取找到的第一条，
 * 与后端 `any(is_default)` 时"不启用虚拟默认"的判据保持一致。
 */
export function effectiveDefaultId(
  examples: readonly EffectiveDefaultCandidate[],
): string | null {
  const explicit = examples.find((e) => e.is_default)
  if (explicit) return explicit.id
  if (examples.length === 0) return null
  return examples.reduce(
    (min, e) => (e.id < min ? e.id : min),
    examples[0].id,
  )
}

/**
 * 新建模板后同步默认标记（原地修改）。
 *
 * 后端 `api_example.create` 恒把新模板设为默认并清掉其它默认；前端若只
 * push 新项，本地列表会同时出现两个「默认」标签（effectiveDefaultId 取
 * 第一条显式默认 → 标签留在旧模板），而 /mock 实际已走新模板。
 * 需原地改 is_default（不换对象引用），避免触发编辑器 modelValue watcher
 * 丢掉用户草稿。
 */
export function clearOtherDefaults<T extends EffectiveDefaultCandidate>(
  examples: T[],
  keepId: string,
): void {
  for (const item of examples) {
    if (item.id !== keepId && item.is_default) item.is_default = false
  }
}
