/**
 * 系统设置页的草稿逻辑。
 *
 * 起因：系统设置原先是「改一下存一下」——每个控件的 @change 直接 PUT 单个 key。
 * 改成「点保存才提交」后，脏判定 / 限流双控件合成 / 提交前校验这三件事成了
 * 有分支、有正则、有兜底的**真逻辑**，塞在 .vue 里既测不了也读不清，所以抽到这里。
 *
 * 为什么要抽（不是"为了整洁"）：限流项在重构中出过一处**双重转换** bug
 * 展示层把 `N/unit` 拆成次数和单位，写回时又合成 `N/unit`，中途有一层
 * 把「次数」当「完整值」又 parse 了一次，正则匹配不上掉进兜底，
 * 于是「保存成功、库里是 7、界面显示 10」。这类 bug 只有把纯函数单独钉住
 * 才拦得住；塞在 SFC 里就只能靠人眼点出来（当时就是这么发现的）。
 *
 * 本文件只做纯计算：不 import vue、不碰 API、不读 DOM。
 */
import type { SystemSettingItem } from '@/api/systemSettings'
import { i18n } from '../locales/index.ts'

/** 取译文。**调用时**取：模块级常量在 import 时求值，会把语言冻住。 */
const tr = (key: string, named?: Record<string, unknown>): string =>
  i18n.global.t(key, named ?? {}) as string

/** 草稿表：key → 用户本次输入的原始字符串 */
export type Drafts = Record<string, string>

/** 限流项的 key，后端存 `N/second|minute|hour` */
export const RATE_KEY = 'login_rate_limit'
/** 允许显式留空提交的可选字符串设置键（后端对空串有明确语义：桶根 / 默认区域 / 禁用等）。 */
export const ALLOW_EMPTY_KEYS: ReadonlySet<string> = new Set([
  'ai_default_proxy',
  'sqlite_data_dir',
  'storage_s3_endpoint',
  'storage_s3_bucket',
  'storage_s3_region',
  'storage_s3_path_prefix',
])
/** 次数上限，与历史实现一致 */
export const RATE_MAX = 100000

/** 拆 `N/unit`；不合法时给一个**合法**的兜底，保证 UI 永远有值可显示。 */
export function parseRate(value: string | undefined | null): { count: number; unit: string } {
  const m = /^(\d+)\/(second|minute|hour)$/.exec((value || '').trim().toLowerCase())
  if (!m) return { count: 10, unit: 'minute' }
  return { count: Number(m[1]), unit: m[2] }
}

/** 次数输入转整数：非法/越界回 undefined（上限沿用历史实现的步进器） */
export function toCount(v: string): number | undefined {
  const n = Math.floor(Number(v))
  if (!Number.isFinite(n) || n > RATE_MAX) return undefined
  return n
}

/** 环境变量强制项：控件置灰，永远不可改、也永远不算脏。 */
export function isEnvLocked(it: SystemSettingItem): boolean {
  return it.source === 'env' && it.effective === true
}

/**
 * 库里某项的**规范字符串**形态（用于比较，不用于展示）。
 * bool 用 effective 而非 value：环境变量可能与库值不同，而开关显示的是生效值。
 */
export function canonicalOf(it: SystemSettingItem): string {
  if (it.type === 'bool') return it.effective === true ? 'true' : 'false'
  return String(it.value ?? '')
}

/**
 * 该项当前应当展示的原始字符串：有草稿给草稿，否则给库里的值。
 *
 * ⚠️ 限流项走这里拿到的是**完整的 `N/unit`**，不是只有次数；
 * 次数/单位由 rateCount / rateUnit 各自再拆一次。不要在这里对限流项做
 * 「只返回次数」的特判 —— 那正是上面说的双重转换 bug 的来源。
 */
export function draftOf(it: SystemSettingItem, drafts: Drafts): string {
  const d = drafts[it.key]
  if (d !== undefined) return d
  return String(it.value ?? '')
}

/** 该项是否有未保存改动。env 锁定的项永不算脏（控件已置灰，也改不了）。 */
export function isDirty(it: SystemSettingItem, drafts: Drafts): boolean {
  if (isEnvLocked(it)) return false
  const d = drafts[it.key]
  return d !== undefined && d !== canonicalOf(it)
}

/** 某 Tab 内所有脏项，保持传入顺序（提示文案里「N 项未保存」按界面顺序读）。 */
export function dirtyOf(items: SystemSettingItem[], drafts: Drafts): SystemSettingItem[] {
  return items.filter((it) => isDirty(it, drafts))
}

/** 开关草稿值（el-switch 要 boolean）。无草稿时取**生效值**：环境变量可能覆盖库值。 */
export function boolDraft(it: SystemSettingItem, drafts: Drafts): boolean {
  const d = drafts[it.key]
  if (d !== undefined) return d === 'true'
  return it.effective === true
}

/**
 * 数字步进器草稿值：空串 → undefined，否则转数字；转不成返回 undefined。
 *
 * 「90.」「abc」这类中间态会归一成 undefined，框里显示为空而不是 NaN ——
 * 这些都是 int 型设置，小数没有意义，让用户补完整再显示更省事。
 */
export function intDraft(it: SystemSettingItem, drafts: Drafts): number | undefined {
  const raw = draftOf(it, drafts).trim()
  if (raw === '') return undefined
  const n = Number(raw)
  return Number.isFinite(n) ? n : undefined
}

/** 限流：次数输入框显示什么。 */
export function rateCount(it: SystemSettingItem, drafts: Drafts): string {
  return String(parseRate(draftOf(it, drafts)).count)
}

/** 限流：单位下拉显示什么。 */
export function rateUnit(it: SystemSettingItem, drafts: Drafts): string {
  return parseRate(draftOf(it, drafts)).unit
}

/** 改次数：保留草稿里的单位，只换次数。非法输入也照存 —— 校验在保存时才做，
 *  否则用户打错一位数字，光标就被弹回原值，没法继续改。 */
export function setRateCount(it: SystemSettingItem, drafts: Drafts, v: string): Drafts {
  const trimmed = v.trim()
  const count = trimmed === '' ? '' : (toCount(v) ?? v)
  return { ...drafts, [it.key]: `${count}/${rateUnit(it, drafts)}` }
}

/** 改单位：保留草稿里的次数。 */
export function setRateUnit(it: SystemSettingItem, drafts: Drafts, u: string): Drafts {
  return { ...drafts, [it.key]: `${rateCount(it, drafts)}/${u}` }
}

export type SavePlan =
  | { kind: 'skip'; item: SystemSettingItem }
  | { kind: 'submit'; item: SystemSettingItem; value: string }

/**
 * 提交前校验：把某 Tab 的脏项拆成「能发」和「不能发」。
 *
 * 为什么不直接边发边判断：不能发的项根本不该进网络请求 —— 发了就是一次
 * 注定 4xx 的往返，还会把提示搞成「后端说不行」而不是「这里填错了」。
 */
export function planTabSave(items: SystemSettingItem[], drafts: Drafts): SavePlan[] {
  return dirtyOf(items, drafts).map((item) => {
    const v = drafts[item.key] ?? ''
    // 默认禁止把必填/数值项清空提交；但后端明确支持空串语义的可选字符串项（如 S3 路径前缀、区域、代理、SQLite 目录）允许留空保存。
    if (v === '' && !ALLOW_EMPTY_KEYS.has(item.key)) return { kind: 'skip' as const, item }
    if (item.key === RATE_KEY) {
      const r = parseRate(v)
      // 注意 parseRate 对非法值给的是**合法兜底**，所以这里要额外确认
      // 「原值确实长得像 N/unit」，否则 'abc' 会被兜底成 10/minute 静默提交。
      if (!/^\d+\/(second|minute|hour)$/i.test(v.trim()) || r.count < 1) {
        return { kind: 'skip' as const, item }
      }
    }
    return { kind: 'submit' as const, item, value: v }
  })
}

/** 给「保存失败」的提示用：label（原因）。**必须传草稿值** ——
 *  原因来自用户输入，传 item.value（库里的旧值）会答非所问：
 *  清空了一个本来就有值的框，提示却说「格式不对」。 */
export function describeSkip(item: SystemSettingItem, draftValue: string): string {
  if (item.key === RATE_KEY) return tr('systemSettingsDraft.ratePositiveInt', { label: item.label })
  return tr('systemSettingsDraft.describeSkip', {
    label: item.label,
    reason: draftValue === '' ? tr('systemSettingsDraft.empty') : tr('systemSettingsDraft.badFormat'),
  })
}
