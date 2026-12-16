/**
 * 假数据语言（Faker locale）下拉的**取文案与搜索判据**。
 *
 * ## 为什么单独抽一层
 * 显示名、搜索匹配、折叠态回显三处必须是同一条判据。后端
 * `/api/template/faker/locales` 同时给中文 `label` 和英文 `label_en`，
 * 英文界面必须取 `label_en`；缺失 / 空串 / 纯空白回落中文 —— 与
 * `utils/fnText.ts` 的函数说明完全同一条回落规则。
 *
 * 用户截图：界面语言是 English，项目设置的 Faker 下拉仍是
 * 「简体中文 / 德语 / 日语」。根因就是只读了 `label`。
 */
import type { FakerLocale } from '@/api/template'
import { localizedText } from '@/utils/fnText'

/** 当前界面语言下的显示名。英文名缺失 / 空白时回落中文。 */
export function fakerLocaleLabel(it: Pick<FakerLocale, 'label' | 'label_en'>): string {
  return localizedText(it.label, it.label_en)
}

/**
 * 当前界面语言下的废弃提示。
 *
 * 无提示时返回空串（调用方用 `v-if` 决定是否渲染）；英文缺失时回落中文。
 */
export function fakerLocaleDeprecated(
  it: Pick<FakerLocale, 'deprecated' | 'deprecated_en'>,
): string {
  return localizedText(it.deprecated, it.deprecated_en)
}

export type FakerLocaleMatchField = 'label' | 'code' | 'native' | null

/**
 * 搜索命中的字段（优先级 label > code > native）。
 *
 * `label` 同时匹配**中英两份名字**：英文界面用户可能记得「日语」，中文界面
 * 用户也可能记得 `Japanese`；只匹配当前语言会让另一半搜索「像是坏了」。
 * 项目原有注释就记着这个坑：el-select 自带的 filter 按 option 的 label
 * 匹配，搜代码或自称会一条都出不来。
 */
export function matchFakerLocale(
  it: Pick<FakerLocale, 'label' | 'label_en' | 'code' | 'native'>,
  query: string,
): FakerLocaleMatchField {
  const q = query.trim().toLowerCase()
  if (!q) return null
  const names = [fakerLocaleLabel(it), it.label_en ?? '', it.label]
  if (names.some((n) => n.trim() !== '' && n.toLowerCase().includes(q))) return 'label'
  if (it.code.toLowerCase().includes(q)) return 'code'
  if (it.native.toLowerCase().includes(q)) return 'native'
  return null
}

/**
 * 过滤 + 排序：命中的更短者排前（搜 `de` 时 `de` 应在 `de_DE` 前）。
 *
 * 不用 el-select 自带的 filter：它按 option 的 label 匹配，输入代码或自称
 * 会一条都搜不出来；而且它没法让「命中的更短者」优先。
 */
export function filterFakerLocales<T extends Pick<FakerLocale, 'label' | 'label_en' | 'code' | 'native'>>(
  list: readonly T[],
  query: string,
): T[] {
  const q = query.trim().toLowerCase()
  if (!q) return list.slice()
  return list
    .filter((it) => matchFakerLocale(it, q) !== null)
    .sort((a, b) => {
      const la = matchFakerLocale(a, q) === 'code' ? a.code.length : fakerLocaleLabel(a).length
      const lb = matchFakerLocale(b, q) === 'code' ? b.code.length : fakerLocaleLabel(b).length
      return la - lb
    })
}

/**
 * 折叠态回显：从**全量**列表按 code 解析当前语言显示名。
 *
 * 不能直接用 el-select `#label` 插槽给的 `label`：首屏选项列表还没加载时，
 * Element Plus 找不到 option，会把 `label` 回落成 `value`；模板若同时渲染
 * `label` + `value` 就变成「ja_JP ja_JP」。
 *
 * 找不到时返回空串，调用方只渲染一次 code —— 不能返回 code 本身，否则
 * 会重新拼出两份编码。
 */
export function fakerLocaleLabelOf(
  list: readonly Pick<FakerLocale, 'code' | 'label' | 'label_en'>[],
  code: string,
): string {
  const it = list.find((x) => x.code === code)
  return it ? fakerLocaleLabel(it) : ''
}
