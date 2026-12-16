/**
 * 日志字段级 diff 工具
 *
 * 把变更前后两个快照对比成「字段变更列表」，给 AuditDiff 组件渲染。
 * update：对比 before / after，只挑出真正变化的字段
 * create：只有 after，视为全部字段「新增」
 * delete：只有 before，视为全部字段「删除」
 *
 * 不翻译字段名（V1 直接用英文 key），值按类型分类，方便组件区分渲染。
 */

export type DiffKind = 'added' | 'removed' | 'changed'

/** 值的展示分类，决定 AuditDiff 用哪种 UI 呈现 */
export type ValueType = 'short' | 'long' | 'json' | 'scalar'

export interface FieldDiff {
  key: string
  kind: DiffKind
  before: unknown
  after: unknown
  valueType: ValueType
}

// 这些字段是自动生成 / 不可变的，diff 时跳过，避免噪音
import { i18n } from '../locales/index.ts'

/** 取译文。**调用时**取：模块级常量在 import 时求值，会把语言冻住。 */
const tr = (key: string, named?: Record<string, unknown>): string =>
  i18n.global.t(key, named ?? {}) as string

const IGNORED_KEYS = new Set([
  'id',
  'created_at',
  'updated_at',
  'project_id',
  'api_id',
  '__truncated_fields__',
])

// 超过这个长度的字符串视为「长文本」，单独成块展示
const LONG_STRING_THRESHOLD = 80

function classify(before: unknown, after: unknown): ValueType {
  const sample = after !== undefined && after !== null ? after : before
  if (sample === null || sample === undefined) return 'scalar'
  if (typeof sample === 'object') return 'json'
  if (typeof sample === 'string' && sample.length > LONG_STRING_THRESHOLD) {
    return 'long'
  }
  if (typeof sample === 'string') return 'short'
  // number / boolean
  return 'scalar'
}

/** 深比较两个值是否相等（JSON 序列化对比，足够覆盖 mock 数据的快照场景） */
function isEqual(a: unknown, b: unknown): boolean {
  if (a === b) return true
  if (a === null || a === undefined || b === null || b === undefined) {
    // null / undefined 视为等价（后端 None 序列化成 null）
    return (a ?? null) === (b ?? null)
  }
  if (typeof a === 'object' || typeof b === 'object') {
    try {
      return JSON.stringify(a) === JSON.stringify(b)
    } catch {
      return false
    }
  }
  return false
}

/**
 * 计算字段级 diff。
 *
 * @param before 变更前快照（create 时为 null）
 * @param after  变更后快照（delete 时为 null）
 */
export function computeAuditDiff(
  before: Record<string, any> | null | undefined,
  after: Record<string, any> | null | undefined,
): FieldDiff[] {
  const result: FieldDiff[] = []

  // create：只展示 after 的字段
  if (!before && after) {
    for (const key of Object.keys(after)) {
      if (IGNORED_KEYS.has(key)) continue
      if (after[key] === null || after[key] === undefined) continue
      result.push({
        key,
        kind: 'added',
        before: undefined,
        after: after[key],
        valueType: classify(undefined, after[key]),
      })
    }
    return result
  }

  // delete：只展示 before 的字段
  if (before && !after) {
    for (const key of Object.keys(before)) {
      if (IGNORED_KEYS.has(key)) continue
      if (before[key] === null || before[key] === undefined) continue
      result.push({
        key,
        kind: 'removed',
        before: before[key],
        after: undefined,
        valueType: classify(before[key], undefined),
      })
    }
    return result
  }

  // update：对比 before / after，只挑变化的字段
  if (before && after) {
    const keys = new Set([...Object.keys(before), ...Object.keys(after)])
    for (const key of keys) {
      if (IGNORED_KEYS.has(key)) continue
      if (isEqual(before[key], after[key])) continue
      result.push({
        key,
        kind: 'changed',
        before: before[key],
        after: after[key],
        valueType: classify(before[key], after[key]),
      })
    }
  }

  return result
}

/** 把值转成简短可读字符串，null/undefined → 「未设置」 */
export function formatValue(value: unknown): string {
  if (value === null || value === undefined) return tr('auditDiff.notSet')
  if (typeof value === 'boolean') return value ? 'true' : 'false'
  if (typeof value === 'object') {
    try {
      return JSON.stringify(value)
    } catch {
      return String(value)
    }
  }
  return String(value)
}

/**
 * 生成一行变更摘要，用于表格行内快速预览。
 *
 * - delete（仅 before）：返回空串。资源列本身已显示"API GET /xxx"，
 *   再逐字段列"删除 method/path/..."只会让删除记录显得杂乱，没有信息量。
 * - create（仅 after）：返回空串。资源列已说明新建了什么。
 * - update：`path: /old → /new`，多字段附"等 N 项"
 */
export function summarizeAuditDiff(
  before: Record<string, any> | null | undefined,
  after: Record<string, any> | null | undefined,
): string {
  // 删除 / 创建不在行内逐字段展开，避免列表杂乱
  if (!before || !after) return ''

  const diffs = computeAuditDiff(before, after)
  if (diffs.length === 0) return ''
  const first = diffs[0]

  let head: string
  if (first.valueType === 'long' || first.valueType === 'json') {
    // 长文本/JSON 不在行内展开值，只标字段名
    head = tr('auditDiff.fieldChanged', { field: first.key })
  } else {
    head = `${first.key}: ${formatValue(first.before)} → ${formatValue(first.after)}`
  }

  if (diffs.length > 1) {
    return tr('auditDiff.moreItems', { head, n: diffs.length })
  }
  return head
}

/** 稳定序列化：对象键排序，数组保序，用于快照深比较。 */
function stableStringify(value: unknown): string {
  if (value === null || typeof value !== 'object') return JSON.stringify(value) ?? 'undefined'
  if (Array.isArray(value)) return `[${value.map(stableStringify).join(',')}]`
  const obj = value as Record<string, unknown>
  const body = Object.keys(obj)
    .sort()
    .map((k) => `${JSON.stringify(k)}:${stableStringify(obj[k])}`)
    .join(',')
  return `{${body}}`
}

/**
 * before/after 的载荷是否完全相同（忽略来源键 via）。
 *
 * 与后端 `_snapshot_payload_equal` 同口径：M-2 修复前的 AI update
 * 把应用后的新值同时写进 before/after，这类行不能当还原依据。
 * 前端据此隐藏注定被 400 拒绝的还原按钮。
 */
export function snapshotPayloadEqual(
  before: Record<string, any> | null | undefined,
  after: Record<string, any> | null | undefined,
): boolean {
  if (!before || !after) return false
  const strip = (v: Record<string, any>) => {
    const { via: _via, ...rest } = v
    return rest
  }
  const b = strip(before)
  if (Object.keys(b).length === 0) return false
  return stableStringify(b) === stableStringify(strip(after))
}
