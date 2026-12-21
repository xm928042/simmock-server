/**
 * 匹配条件（Header/Query/Path/Body 共用）的纯逻辑。
 *
 * 为什么要单独成文件：这段判断被四组模板共用（MatchCondRow.vue 消费），而 ExampleEditor.vue
 * 已 2383 行；且这些函数不 import 任何东西、也不依赖 Vue，导出可直接在 node 里调。
 *
 * 本仓库前端**没有测试运行器**（无 vitest/jest，为这一个文件引入测试框架是本末倒置），
 * 按既有约定用 node 的类型剥离跑 `frontend/scripts/match-ops.test.mts`（**已入库**：/tmp 会被清空，
 * 而这份断言清单是本文件唯一的防回归证据；放在 scripts/ 不在 tsconfig 的 include 里，
 * 不进 vue-tsc / vite，理由见 scripts/README.md）。
 *
 * cd frontend && node --experimental-strip-types scripts/match-ops.test.mts
 * # 或整组一起跑（`npm test` 跑的就是这条）：
 * cd frontend && npm test
 *
 * 任何改动（加/删算子、改显隐判定、改占位符文案、改判定顺序）都必须重跑；
 * 红了先判断是实现错还是断言错——**不要改断言去迁就实现**。
 *
 * 断言清单（8 组 / 55 条；括号内是判据来源）：
 *
 * [1] 算子选项集（9 条）——数量=7、value 唯一、label 唯一且非空、每项只有 label/value 两键、
 * value 无前后空白、**与后端算子集双向对齐**（backend/app/services/mock_router.py 的
 * `_check_condition`：多一个前端算子 = 后端静默按 equalTo 算，少一个 = 用户选不到）、
 * **声明顺序 = 手册 §算子一览 顺序**（docs/user-manual.md 算子表）。
 * [2] 中文标签逐项钉死（1 条）——value→label 映射全等；改文案要同步手册与设计稿。
 * [3] resolveOperatorOptions 未知算子自愈（13 条）——已知/空/undefined 不追加；未知算子补
 * **一项**且补在**末尾**、保留原值、label 含原值且标注「未知」；对自身结果再解析幂等（不重复补）；
 * **入参不被就地 mutate**；父级传自定义 options 时判定不写死常量；大小写不混淆。
 * [4] matchValuePlaceholder（7 条）——matches 给正则示例且与通用占位符不同（否则正则提示丢失）；
 * 其余 6 个算子与空/未知值一律用通用占位符「值（支持 ${vars.global.*} / ${vars.interface.*}）」
 * （不误导成正则）；七个算子占位符都非空。
 * [5] showsValueInput（7 条）——absent/exists 不渲染值框、equalTo/matches 渲染；7 个算子里
 * **恰好 5 个**显示值框；脏值（''/zzz/EQUALTO/ABSENT）按比较类对待（后端兜底 equalTo 也比值）。
 * [6] showsRegexTest（4 条）——只有 matches 可测，其余 6 个算子与所有脏值都不可测。
 * [7] showsCaseToggle（10 条）——**后端 honor ci 的算子集**（`_check_condition` 里
 * `if case_insensitive: lower()` 在所有算子分支之前 → 除 absent/exists 外全部生效，
 * 含 matches 与未知算子兜底）逐个点名都必须能开 Aa；absent/exists 不能开；
 * 7 个算子里恰好 5 个显示 Aa；**Aa 与值输入框同生共死**（无值可比则 Aa 无意义）；
 * 存在性算子是唯二两个辅助控件全关的（可补撑位 span，MatchCondRow 的 mcr-act-gap）。
 * [8] 探针矩阵快照（3 条）——11 个探针（7 算子 + '' + zzz + EQUALTO + ABSENT）下三个判定的
 * 完整 true/false 矩阵逐格比对，作为回归基线，任何一格变化都会红。
 *
 * 改动这个文件时**连带检查** MatchCondRow.vue 的操作列宽度。
 * 「正则」行同列要放下 Aa+测+🗑 三件——**宽度预算与失效测法（别用
 * clientWidth − scrollWidth 当余量）的权威注释在 MatchCondRow.vue 的 .mcr-acts 上方**，
 * 别在本文件里维护第二份数字。
 * ===========================================================================
 */

import { i18n } from '../locales/index.ts'

/** 目录取值：调用时取，切语言后立即生效。 */
const tr = (key: string, named?: Record<string, unknown>): string =>
  i18n.global.t(key, named ?? {}) as string

/** 一条匹配条件。父级 ExampleEditor 与子组件 MatchCondRow 共用此类型，不要各写一份。 */
export interface MatchCond {
  _key: string
  key: string
  operator: string
  value: string
  caseInsensitive?: boolean
  /**
   * 是否生效（行级启用勾选框）。缺省 true。
   * false = **保留但不参与匹配**：后端存 `enabled:false` 并在匹配时跳过
   * （见 `mock_router._example_match_score`），不是丢弃。
   */
  enabled?: boolean
}

/**
 * 参与匹配的条件数：有 key 且未停用（enabled 缺省 = 生效）。
 * 空 key 是编辑器占位行；enabled:false 是「保留但不参与匹配」的行（后端会跳过），
 * 两者都不该出现在页签徽标里——试一试/数据银行的 Params 是同一口径。
 */
export function countEnabledConds(rows: MatchCond[]): number {
  return rows.filter((r) => !!r.key && r.enabled !== false).length
}

/** 运算符选项集。7 项，与后端 mock_router._check_condition 实现的算子一一对应。 */
export const MATCH_OPERATOR_OPTIONS: { labelKey: string; value: string }[] = [
  { labelKey: 'matchOps.opEqualTo', value: 'equalTo' },
  { labelKey: 'matchOps.opNotEqual', value: 'notEqual' },
  { labelKey: 'matchOps.opContains', value: 'contains' },
  { labelKey: 'matchOps.opNotContains', value: 'notContains' },
  { labelKey: 'matchOps.opMatches', value: 'matches' },
  { labelKey: 'matchOps.opExists', value: 'exists' },
  { labelKey: 'matchOps.opAbsent', value: 'absent' },
]

/**
 * 当前语言的算子选项。
 *
 * 是**函数**不是常量：常量在 import 时求值一次，切语言后下拉标签会停在旧语言。
 * 值（equalTo/…）是后端契约，永远不翻译。
 */
export function localizedOperatorOptions(): { label: string; value: string }[] {
  return MATCH_OPERATOR_OPTIONS.map((o) => ({ label: tr(o.labelKey), value: o.value }))
}

/**
 * 后端算子码 → 当前语言标签（展示层用；值本身永远不翻译）。
 *
 * 实测缺陷：调用日志抽屉的 406 诊断把 `equalTo` 原样拼进
 * 「…的值不满足 equalTo 条件」。复用上面的唯一选项表，避免再手写第二份映射。
 *
 * 未知算子原样返回 —— 用户至少能看到「不满足 zzz 条件」并据此排查，
 * 比显示 `matchOps.opZzz` 或空串更接近真相；空值返回空串。
 */
export function operatorLabel(op: string | null | undefined): string {
  if (!op) return ''
  const found = MATCH_OPERATOR_OPTIONS.find((o) => o.value === op)
  return found ? tr(found.labelKey) : op
}

/**
 * 未知运算符自愈：存量/导入数据里的 operator 若不在选项集内，下拉会显示空白，
 *
 * 刻意**不**把未知值变成可选入口：后端对未知算子一律按 equalTo 处理
 * （mock_router._check_condition 末尾 return actual_str == expected_str），
 * 提供可选项等于允许用户创建会被静默算错的条件。
 */
export function resolveOperatorOptions(
  options: { label: string; value: string }[],
  current: string,
): { label: string; value: string }[] {
  if (!current || options.some(o => o.value === current)) return options
  return [...options, { label: tr('matchOps.unknownOp', { op: current }), value: current }]
}

export function matchValuePlaceholder(op: string): string {
  return tr(op === 'matches' ? 'matchOps.regexPlaceholder' : 'matchOps.valuePlaceholder')
}

/**
 * 不比对值、只判存在性的算子。
 *
 * 这两个算子是 showsValueInput 与 showsCaseToggle 的**共同**排除项，必须成对使用：
 * 没有值可比时，"忽略大小写" 无从谈起；能比值时，后端就一定会 honor caseInsensitive。
 */
const EXISTENCE_OPS: string[] = ['absent', 'exists']

/**
 * Aa（忽略大小写）的可见性，与"该算子是否比对值"同口径。
 *
 * 真源在后端 `mock_router._check_condition`：`if case_insensitive: actual_str = actual_str.lower()`
 * 位于**所有算子分支之前**，所以 ci 对除 absent/exists 外的每一个算子都生效——
 * 包括 `matches`（`re.search` 收到的是已转小写的窗口）与未知算子（末尾 `return actual_str == expected_str` 兜底）。
 *
 * 曾经这里只放 equalTo/notEqual/contains/notContains 四个「字面比较」算子，是错的：
 *  1. 手册 §算子一览 明写 `matches` 「可开启忽略大小写」、匹配条件示例 1 的注也写
 *     「适用于除 exists/absent 外的全部值比较算子，**含正则**」——界面给不出这个入口 = 手册承诺落不了地；
 *  2. 后端本来就 honor，存量/导入数据里 `caseInsensitive: true` 的 matches 条件会真的忽略大小写，
 *     而界面上看不到 Aa 开关，用户无从判断为什么大小写不同也命中（隐藏状态）。
 * 3. 本组件的「测」按钮本来就按 `item.caseInsensitive ? 'i' : ''` 编译正则（见 MatchCondRow.testMatchRegex），
 *     同一个字段在「测」里有意义、在 Aa 上却没有入口，自相矛盾。
 */
export function showsCaseToggle(op: string): boolean {
  return !EXISTENCE_OPS.includes(op)
}

/** 「测」按钮只在正则算子下出现 */
export function showsRegexTest(op: string): boolean {
  return op === 'matches'
}

/** 存在/不存在不比对值，此时不渲染值输入框（与 showsCaseToggle 同一份排除集） */
export function showsValueInput(op: string): boolean {
  return !EXISTENCE_OPS.includes(op)
}
