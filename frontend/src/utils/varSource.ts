/**
 * 变量来源（source）的**唯一显示入口**。
 *
 * 为什么要有这个文件：`source` 是后端受控枚举（`app/models/bank_variable.py`
 * 的 `VARIABLE_SOURCES`），值本身是中文（「手动 / 自动写入」），同时它又承担
 * 三个互不相容的身份：
 * 1. **数据值**：`list_variables?source=` 的筛选参数，写错就 400；
 * 2. **排序哨兵**：`tplCompletion.ts` 靠 `v.source === '自动写入'` 决定补全排序；
 * 3. **界面文案**：表格单元格、筛选下拉的 option label。
 *
 * 之前这三个身份混在一处：模板里直接写 `row.source`，英文界面下
 * 整列露出中文；而 `dataBank.manualSource` 这个已存在的 i18n 键只在
 * `row.source` 为空串时兜底，正常路径永远不经过它。
 *
 * 判据的统一放在这里（单一真相）：判定恒用**后端的中文原值**，渲染恒走 i18n。
 * 二者不可交换 —— 若按当前语言去判定，英文界面下 `'手动'` 永远匹配不上，
 * 排序与写回标注会一起静默失效（这个坑在 tplCompletion.ts 里已有注释，
 * 但那时只有它一个消费者，还没到需要单独抽文件的规模）。
 *
 * ⚠️ 不要在这里 `import { useI18n }`：本模块被 `tplCompletion.ts` 引用，而它是
 * 模块级单例（补全 provider 的闭包在组件外），过早绑定 i18n 实例会让语言切换
 * 后补全浮层仍显示旧语言。所以用 `tr()` 延迟取词（同 tplCompletion.ts）。
 */
import { i18n } from '@/locales/index.ts'

/** 取译文。调用时求值，不冻语言（同 tplCompletion.ts 的理由）。 */
const tr = (key: string): string => i18n.global.t(key) as string

/** 后端受控枚举的中文原值（与 `VARIABLE_SOURCES` 逐字一致，是数据哨兵）。 */
export const SOURCE_MANUAL = '手动'
export const SOURCE_AUTO = '自动写入'

/** 后端已知的全部来源值。新增来源时后端同步加，这里跟着加，并补 i18n 键。 */
const ALL_SOURCES: readonly string[] = [SOURCE_MANUAL, SOURCE_AUTO]

/**
 * 来源值 → i18n 键。判据与渲染的分离点：
 * 判定永远拿中文原值比（`isAutoSource`），这里只负责**怎么显示**。
 */
const SOURCE_KEYS: Record<string, string> = {
  [SOURCE_MANUAL]: 'varSource.manual',
  [SOURCE_AUTO]: 'varSource.auto',
}

/** 未知来源（理论上不可达：后端已归一）也按原文显示，不抛、不吞。 */
export function sourceLabel(raw: string | null | undefined): string {
  const key = raw ? SOURCE_KEYS[raw] : undefined
  return key ? tr(key) : (raw ?? tr('varSource.manual'))
}

/** 筛选项：恒定两项，顺序与后端 `VARIABLE_SOURCES` 相同（空库也两项）。 */
export function sourceOptions(): { value: string; label: string }[] {
  return ALL_SOURCES.map((v) => ({ value: v, label: tr(SOURCE_KEYS[v]) }))
}
