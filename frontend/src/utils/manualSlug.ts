/**
 * 手册 heading → 锚点 slug（唯一真源）。
 *
 * 为什么抽出来：`ManualDrawer.vue` 内部也有一份**逐字相同**的 `slugify`，测试里再抄
 * 一份就是第三个解析器，三份迟早漂移（仓库已有同类教训）。这里先落唯一真源，
 * 守卫 `scripts/user-manual-i18n.test.mts` 已改用它。
 *
 * 现状：`ManualDrawer.vue` 尚未切过来 —— 该文件正被另一条并行会话改着
 * （useDrawerSize / 主题变量），改它会把别人的未提交改动混进本次提交。切过来只需把
 * 组件里的本地实现与本地 `ANCHOR_ALIASES` 换成从这里 import，行为完全不变（两份实现
 * 逐字相同）。在那之前，改本文件的 slug 规则必须同步改组件里的那一份。
 *
 * 规则（与历史行为一致，改动等于改所有旧链接）：
 * 1. 标题里**第一个**括号内的 ASCII 片段优先：`## 4. 接口（api-and-stubs）` → `api-and-stubs`；
 * 2. 否则小写、空白转 `-`、去掉非 `[A-Za-z0-9_-]` 与中文的字符、合并连字符。
 * 中文标题会得到中文 slug —— P4 已给全部 89 个标题补了 ASCII 标记，产出 0 个中文 slug。
 */
/** 标题锚点标记的唯一来源：`（terminology）` / `(terminology)`。 */
const SLUG_MARKER_SRC = String.raw`[\(（]([a-zA-Z0-9_-]+)[\)）]`
const SLUG_MARKER = new RegExp(SLUG_MARKER_SRC)
const SLUG_MARKER_WITH_SPACE = new RegExp(String.raw`\s*` + SLUG_MARKER_SRC)

export function slugify(text: string): string {
  const raw = text.trim()
  const kw = raw.match(SLUG_MARKER)
  if (kw) return kw[1].toLowerCase()
  return raw
    .toLowerCase()
    .replace(/\s+/g, '-')
    .replace(/[^\w\u4e00-\u9fa5-]/g, '')
    .replace(/-+/g, '-')
    .replace(/^-|-$/g, '')
}

/**
 * 去掉标题里用于锚点的 ASCII 标记，只留给人看的文字。
 *
 * 锚点 id 仍由 `slugify` 从原标题生成 —— 这里只影响**显示**（目录 / 正文标题 / 搜索）。
 * 直接改 Markdown 删标记会改变所有 heading id，`?` 帮助图标、书签和
 * `user-manual-i18n` 的 zh/en slug parity 都会断，所以标记保留、只在渲染时隐藏。
 *
 * 例：`1. 术语（terminology）` → `1. 术语`；
 *     `13.1 HTTP 出站（http-outbound）（模板 / 步骤 / 接口请求）`
 *     → `13.1 HTTP 出站（模板 / 步骤 / 接口请求）`。
 */
export function stripSlugMarker(text: string): string {
  return text.replace(SLUG_MARKER_WITH_SPACE, '').trim()
}

/**
 * 旧锚点别名：P4 给 34 个标题补 ASCII 标记后，它们的中文 slug 变了。
 * 已经存在用户书签 / 外部链接里的旧锚点必须还能跳 —— 旧 slug → 新 slug。
 *
 * 由 `git show HEAD:docs/user-manual.md` 的标题与新标题**机械对位**生成
 * （同一位置、旧 slug ≠ 新 slug 的 34 条），不要手写。
 */
export const ANCHOR_ALIASES: Record<string, string> = {
  '441-全部满足-任一满足到底怎么算': 'match-all-vs-any',
  '61-content-type-自动派发': 'content-type-dispatch',
  '62-响应头-value-变量渲染': 'header-value-vars',
  '710-预览区行号-折叠': 'preview-pane',
  '90-图片与附件类响应怎么显示为什么这么显示': 'image-responses',
  '91-智能预填打开即带好请求参数': 'smart-prefill',
  '92-请求正文的四种格式与数据银行接口请求一致': 'body-formats',
  '93-响应元信息行的两个图标': 'response-meta-icons',
  '101-资源类响应看摘要点查看图片': 'log-asset-responses',
  '102-调用统计与-metrics': 'call-stats-metrics',
  '103-清理': 'log-cleanup',
  '151-新建项目': 'create-project',
  '152-列表与操作': 'project-list',
  '153-项目设置': 'project-settings',
  '161-角色模型': 'role-model',
  '162-添加成员': 'add-member',
  '163-移除与转让': 'remove-transfer',
  '171-导出': 'export',
  '172-导入': 'import',
  '181-调用日志-vs-审计日志': 'call-vs-audit',
  '182-记什么': 'audit-fields',
  '183-谁能看怎么查': 'audit-access',
  '184-还原': 'audit-restore',
  '191-登录': 'sign-in',
  '192-个人信息': 'profile',
  '193-用户管理管理员专属': 'user-admin',
  '201-系统配置授权项目级管理员专属': 'system-configs',
  '202-用户级授权系统-key管理员专属': 'personal-configs',
  '203-数据源个人授权预设跟随源管理员专属': 'datasource-personal-grants',
  '21-性能调优环境变量': 'performance-tuning',
  '22-命令行openapi-ci': 'cli-openapi',
  '221-导出': 'cli-export',
  '222-导入': 'cli-import',
  '224-契约-diffci-门禁': 'contract-diff',
}
