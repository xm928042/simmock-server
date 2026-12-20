/**
 * 用户手册目录树的纯函数工具（唯一真源）。
 *
 * 目录交互（章节折叠 / 悬停预览 / 拖拽调宽）里有三类不含 Vue 状态的逻辑，
 * 抽到这里以便 `scripts/manual-drawer-nav.test.mts` 直接做行为断言：
 *
 *   1. `buildManualNavTree`：把 marked 产出的扁平 h2/h3 列表合成「章 → 小节」树。
 *   2. `markdownPreview`：把 markdown 正文变成单行纯文本摘要（悬停预览用）。
 *   3. 宽度钳制与持久化解析：拖拽 / 键盘 / localStorage 共用同一组上下界。
 */

export interface ManualNavEntry {
  id: string
  text: string
  level: number
}

export interface ManualNavChapter extends ManualNavEntry {
  children: ManualNavEntry[]
}

/** 目录默认宽度（与改造前固定列宽一致）。 */
export const MANUAL_NAV_DEFAULT_WIDTH = 160
export const MANUAL_NAV_MIN_WIDTH = 140
export const MANUAL_NAV_MAX_WIDTH = 400

/**
 * 扁平标题列表 → 章节树：h2 是章，其后的 h3 归入该章。
 * 没有前置 h2 的孤立 h3 作为顶层条目保留，避免整篇目录消失。
 */
export function buildManualNavTree(entries: readonly ManualNavEntry[]): ManualNavChapter[] {
  const chapters: ManualNavChapter[] = []
  let current: ManualNavChapter | null = null
  for (const entry of entries) {
    if (entry.level === 2 || current === null) {
      current = { ...entry, children: [] }
      chapters.push(current)
    } else {
      current.children.push({ ...entry })
    }
  }
  return chapters
}

/** 锚点若是某章下的 h3 小节，返回所属章 id；否则返回空串（章自身/未命中）。 */
export function parentChapterIdOf(tree: readonly ManualNavChapter[], anchorId: string): string {
  if (!anchorId) return ''
  for (const chapter of tree) {
    if (chapter.children.some((child) => child.id === anchorId)) return chapter.id
  }
  return ''
}

/** 宽度钳制：非有限值回落默认值，其余按 [MIN, min(MAX, max)] 取整。 */
export function clampManualNavWidth(
  width: number,
  max: number = MANUAL_NAV_MAX_WIDTH,
): number {
  const upper = Math.max(MANUAL_NAV_MIN_WIDTH, Math.min(MANUAL_NAV_MAX_WIDTH, max))
  if (!Number.isFinite(width)) return MANUAL_NAV_DEFAULT_WIDTH
  return Math.min(upper, Math.max(MANUAL_NAV_MIN_WIDTH, Math.round(width)))
}

/** 解析 localStorage 里的宽值；缺失/损坏统一回落默认值。 */
export function parseManualNavWidth(raw: string | null | undefined): number {
  if (raw == null || raw.trim() === '') return MANUAL_NAV_DEFAULT_WIDTH
  const parsed = Number(raw)
  return clampManualNavWidth(parsed)
}

/**
 * markdown 正文 → 单行纯文本摘要。
 *
 * 只用于目录悬停预览（走 `{{ }}` 插值，天然转义），不保留任何标记：
 * 围栏代码块整段跳过、HTML 标签去掉、链接保留文字、表格行去竖线、
 * 标题/引用/列表前缀与星号反引号一律剥掉，空白折叠成单行，超长截断加省略号。
 */
export function markdownPreview(body: string, maxLength = 180): string {
  if (!body) return ''
  let text = body
    .replace(/```[\s\S]*?```/g, ' ')
    .replace(/<[^>]*>/g, '')
    .replace(/!\[[^\]]*\]\([^)]*\)/g, ' ')
    .replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
    .replace(/^[ \t]*#{1,6}[ \t]+/gm, ' ')
    .replace(/^[ \t]*>[ \t]?/gm, ' ')
    .replace(/^[ \t]*(?:[-*+]|\d+\.)[ \t]+/gm, ' ')
    .replace(/^[ \t]*\|?[ \t:|-]+\|[ \t:|-]*$/gm, ' ')
    .replace(/\|/g, ' ')
    .replace(/[*~`]+/g, '')
    .replace(/\s+/g, ' ')
    .trim()
  if (text.length > maxLength) text = `${text.slice(0, maxLength).trimEnd()}…`
  return text
}

export type ManualNavGroupKey =
  | 'getting_started'
  | 'template_and_protocols'
  | 'debug_and_ai'
  | 'team_and_ops'

export interface ManualNavGroup {
  key: ManualNavGroupKey
  chapters: ManualNavChapter[]
}

export const MANUAL_CHAPTER_GROUPS: Record<ManualNavGroupKey, readonly string[]> = {
  getting_started: ['terminology', 'quickstart', 'workbench', 'api-and-stubs'],
  template_and_protocols: [
    'match-conditions',
    'response-headers',
    'template-syntax',
    'functions',
    'multi-protocol',
    'full-example',
  ],
  debug_and_ai: [
    'try-runner',
    'log-rules',
    'troubleshooting',
    'priority',
    'safety',
    'ai-assistant',
  ],
  team_and_ops: [
    'projects',
    'members',
    'port',
    'audit',
    'accounts',
    'auth',
    'performance-tuning',
    'cli-openapi',
  ],
}

const MANUAL_GROUP_ORDER: readonly ManualNavGroupKey[] = [
  'getting_started',
  'template_and_protocols',
  'debug_and_ai',
  'team_and_ops',
]

const CHAPTER_TO_GROUP = new Map<string, ManualNavGroupKey>(
  MANUAL_GROUP_ORDER.flatMap((groupKey) =>
    MANUAL_CHAPTER_GROUPS[groupKey].map((id) => [id, groupKey] as const),
  ),
)

/**
 * 将平铺的 h2 章按逻辑场景分入 4 组，不改变每章自身的数据结构与 children。
 * 未命中映射表的新增章节兜底归入 team_and_ops，空分组自动省略。
 */
export function buildManualNavGroups(chapters: readonly ManualNavChapter[]): ManualNavGroup[] {
  const buckets = new Map<ManualNavGroupKey, ManualNavChapter[]>(
    MANUAL_GROUP_ORDER.map((key) => [key, []]),
  )
  for (const chapter of chapters) {
    const groupKey = CHAPTER_TO_GROUP.get(chapter.id) ?? 'team_and_ops'
    buckets.get(groupKey)!.push(chapter)
  }
  return MANUAL_GROUP_ORDER
    .map((key) => ({ key, chapters: buckets.get(key)! }))
    .filter((group) => group.chapters.length > 0)
}

