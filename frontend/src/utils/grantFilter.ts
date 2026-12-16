/**
 * 授权列表的「全部 / 已授权 / 未授权」状态筛选。
 *
 * 抽成纯函数是因为它同时被两处使用：系统设置里「数据源预设 → 授权」弹窗的
 * 表格数据，以及 node 守卫（scripts/system-settings-ds-preset.test.mts）的
 * 行为用例。视图里不再手写第二份过滤判据。
 */

/** null=全部，true=已授权，false=未授权。与 AI 授权页签的 grantStatusFilter 同口径。 */
export type GrantStatusFilter = boolean | null

/**
 * 按授权状态过滤候选行；保持候选列表原序，不修改入参。
 *
 * `grantedIds` 是「该预设已授权项目 id」集合：先取授权列表，再过滤候选，
 * 所以授予/撤销后调用方重新拉一遍即可自动生效。
 */
export function filterGrantCandidates<T extends { id: string }>(
  rows: readonly T[],
  grantedIds: ReadonlySet<string>,
  status: GrantStatusFilter,
): T[] {
  if (status == null) return [...rows]
  return rows.filter((row) => grantedIds.has(row.id) === status)
}
