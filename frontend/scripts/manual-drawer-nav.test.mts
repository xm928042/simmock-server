/**
 * 用户手册目录交互守卫：折叠章节树 / 悬停预览摘要 / 拖拽调宽与持久化。
 *
 * 2026-12-17 用户反馈：手册左侧目录不能拖拽调宽、条目被截断看不全、章节太长。
 * 改造包含三块：
 *   1. h2 章节 → h3 小节树，默认全部折叠（只显示章），点箭头/标题展开；
 *   2. 目录项悬停显示完整标题 + 该节纯文本摘要（Teleport 到 body，不被窄栏裁掉）；
 *   3. 目录右侧 12px 拖拽手柄调整宽度（指针拖拽 + 键盘 ←→/Home/End + 双击复位），
 *      宽度写 localStorage，刷新后保留。
 *
 * 纯函数（树构造 / 摘要 / 宽度钳制）直接 import 做行为断言；组件接线与 CSS
 * 形状用源码判据（仓库无 vitest/jsdom，.vue 在 node 里跑不起来）。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/manual-drawer-nav.test.mts
 */
import { readFileSync } from 'node:fs'

import {
  MANUAL_NAV_DEFAULT_WIDTH,
  MANUAL_NAV_MAX_WIDTH,
  MANUAL_NAV_MIN_WIDTH,
  buildManualNavTree,
  clampManualNavWidth,
  markdownPreview,
  parentChapterIdOf,
  parseManualNavWidth,
} from '../src/utils/manualNav.ts'

let pass = 0
let fails = 0
function yes(cond: boolean, label: string, detail = ''): void {
  if (cond) { pass += 1; console.log(`✓ ${label}`) }
  else { fails += 1; console.error(`✗ ${label}${detail ? `\n    ${detail}` : ''}`) }
}
function eq(actual: unknown, expected: unknown, label: string): void {
  const a = JSON.stringify(actual)
  const e = JSON.stringify(expected)
  yes(a === e, label, a === e ? '' : `实际 ${a}\n    期望 ${e}`)
}

/* ---------- 1) 章节树构造 ---------- */
console.log('\n== 1) 章节树：h2 为章，h3 归入所属章')
{
  const entries = [
    { id: 'a', text: 'A 章', level: 2 },
    { id: 'a1', text: 'A.1 小节', level: 3 },
    { id: 'a2', text: 'A.2 小节', level: 3 },
    { id: 'b', text: 'B 章', level: 2 },
    { id: 'b1', text: 'B.1 小节', level: 3 },
    { id: 'c', text: 'C 章', level: 2 },
  ]
  const tree = buildManualNavTree(entries)
  eq(tree.map((c) => c.id), ['a', 'b', 'c'], '顶层只保留 h2 章（顺序不变）')
  eq(tree[0].children.map((s) => s.id), ['a1', 'a2'], 'h3 小节挂到最近的 h2 章下')
  eq(tree[1].children.map((s) => s.id), ['b1'], '第二个章的小节归属正确')
  eq(tree[2].children, [], '没有 h3 的章 children 为空数组')
  eq(entries[0] as any, { id: 'a', text: 'A 章', level: 2 }, '不修改入参条目（复制 children）')

  const orphan = buildManualNavTree([{ id: 'x', text: '孤立 h3', level: 3 }])
  eq(orphan.map((c) => c.id), ['x'], '前无 h2 的孤立 h3 保留为顶层条目（不丢目录）')
  eq(buildManualNavTree([]), [], '空输入返回空树')
}

/* ---------- 2) 锚点 → 所属章 ---------- */
console.log('\n== 2) 锚点归属：展开折叠章用')
{
  const tree = buildManualNavTree([
    { id: 'a', text: 'A', level: 2 },
    { id: 'a1', text: 'A.1', level: 3 },
    { id: 'a2', text: 'A.2', level: 3 },
    { id: 'b', text: 'B', level: 2 },
  ])
  eq(parentChapterIdOf(tree, 'a1'), 'a', '命中子节返回所属章 id')
  eq(parentChapterIdOf(tree, 'a2'), 'a', '同章第二个子节也命中')
  eq(parentChapterIdOf(tree, 'a'), '', '锚点就是章本身时不要求展开')
  eq(parentChapterIdOf(tree, 'missing'), '', '未知锚点返回空串')
  eq(parentChapterIdOf(tree, ''), '', '空锚点返回空串')
}

/* ---------- 3) 宽度钳制与持久化解析 ---------- */
console.log('\n== 3) 目录宽度：默认/上下界/持久化解析')
{
  eq(MANUAL_NAV_DEFAULT_WIDTH, 160, '默认宽度 160（与改造前固定列宽一致）')
  eq(MANUAL_NAV_MIN_WIDTH, 140, '最小宽度 140')
  eq(MANUAL_NAV_MAX_WIDTH, 400, '最大宽度 400')
  eq(clampManualNavWidth(240), 240, '区间内原样返回')
  eq(clampManualNavWidth(10), MANUAL_NAV_MIN_WIDTH, '低于下限钳到最小宽度')
  eq(clampManualNavWidth(9999), MANUAL_NAV_MAX_WIDTH, '高于上限钳到最大宽度')
  eq(clampManualNavWidth(Number.NaN), MANUAL_NAV_DEFAULT_WIDTH, 'NaN 回落默认值')
  eq(clampManualNavWidth(Number.POSITIVE_INFINITY), MANUAL_NAV_DEFAULT_WIDTH, 'Infinity 回落默认值')
  eq(clampManualNavWidth(200.6), 201, '取整')
  eq(clampManualNavWidth(350, 300), 300, '自定义 max 生效（正文最小宽度保护）')
  eq(clampManualNavWidth(200, 100), MANUAL_NAV_MIN_WIDTH, 'max 低于 min 时仍不突破 min')
  eq(parseManualNavWidth(null), MANUAL_NAV_DEFAULT_WIDTH, '缺失存储值回落默认')
  eq(parseManualNavWidth(undefined), MANUAL_NAV_DEFAULT_WIDTH, 'undefined 回落默认')
  eq(parseManualNavWidth(''), MANUAL_NAV_DEFAULT_WIDTH, '空串回落默认')
  eq(parseManualNavWidth('   '), MANUAL_NAV_DEFAULT_WIDTH, '空白串回落默认')
  eq(parseManualNavWidth('not-a-number'), MANUAL_NAV_DEFAULT_WIDTH, '损坏值回落默认')
  eq(parseManualNavWidth('250'), 250, '合法字符串解析')
  eq(parseManualNavWidth(' 220 '), 220, '带空格解析')
  eq(parseManualNavWidth('9999'), MANUAL_NAV_MAX_WIDTH, '越界存储值钳到上限')
  eq(parseManualNavWidth('-5'), MANUAL_NAV_MIN_WIDTH, '负值钳到下限')
}

/* ---------- 4) markdown → 悬停预览摘要 ---------- */
console.log('\n== 4) 悬停预览摘要：剥掉 markdown 标记、折叠单行、截断')
{
  eq(markdownPreview(''), '', '空正文返回空串')
  eq(markdownPreview('**粗体** 和 `代码`'), '粗体 和 代码', '去掉粗体与行内代码标记')
  eq(markdownPreview('## 标题\n\n正文段落'), '标题 正文段落', '去掉标题井号并折叠空行')
  eq(markdownPreview('- 条目一\n- 条目二\n1. 条目三'), '条目一 条目二 条目三', '去掉无序/有序列表前缀')
  eq(markdownPreview('> 引用内容'), '引用内容', '去掉引用前缀')
  eq(markdownPreview('看 [链接文字](https://example.com/x) 完'), '看 链接文字 完', '链接只保留文字')
  eq(markdownPreview('![图片说明](https://example.com/a.png)正文'), '正文', '图片整段移除')
  eq(markdownPreview('<details><summary>展开</summary>内容</details>'), '展开内容', 'HTML 标签剥掉')
  eq(markdownPreview('```json\n{"a":1}\n```\n说明文字'), '说明文字', '围栏代码块内容不进摘要')
  const table = markdownPreview('| 标签 | 含义 |\n| --- | --- |\n| 创建 | 首次创建 |')
  eq(table, '标签 含义 创建 首次创建', '表格去竖线/分隔行，保留单元格文字')
  eq(table.includes('|'), false, '表格摘要中没有竖线')
  eq(table.includes('---'), false, '表格摘要中没有分隔符')
  eq(markdownPreview('甲\n\n\n乙').includes('\n'), false, '多行折叠为单行')
  const long = markdownPreview('字'.repeat(300))
  eq(long.endsWith('…'), true, '超长摘要以省略号结尾')
  eq(long.length <= 181, true, '默认 180 字上限（含省略号）')
  eq(markdownPreview('一二三四五六七八九十', 5), '一二三四五…', '自定义截断长度生效')
  const trimmed = markdownPreview('一二三 四五', 4)
  eq(trimmed, '一二三…', '截断后不在省略号前留空格')

  // 真实手册：拿一个真实 h2 小节正文过摘要，确认不是只剩标记
  const manual = readFileSync(new URL('../../docs/user-manual.md', import.meta.url), 'utf8')
  const quickstart = manual.split(/^(?=## )/m).find((part) => part.startsWith('## 2. 快速上手'))
  const body = quickstart ? quickstart.replace(/^## [^\n]*\n/, '') : ''
  const preview = markdownPreview(body)
  yes(preview.length > 20, `真实手册「快速上手」节摘要非空（${preview.length} 字符）`)
  yes(!/\*\*|`|\|/.test(preview), '真实手册摘要无残留 `**` / 反引号 / 竖线')
  yes(!/#{2,}/.test(preview), '真实手册摘要无残留标题井号')
}

/* ---------- 5) 组件接线与样式形状（ManualDrawer.vue） ---------- */
console.log('\n== 5) ManualDrawer 接线：折叠 / 预览 / 拖拽 / 持久化')
{
  const src = readFileSync(
    new URL('../src/components/workbench/ManualDrawer.vue', import.meta.url), 'utf8')
  const codeOnly = src
    .replace(/<!--[\s\S]*?-->/g, '')
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .split('\n')
    .filter((line) => !/^\s*(\/\/|\*)/.test(line))
    .join('\n')

  // 导入与唯一真源
  yes(codeOnly.includes("from '@/utils/manualNav'"), '组件从 manualNav 工具模块导入')
  for (const fn of ['buildManualNavTree', 'markdownPreview', 'parentChapterIdOf', 'clampManualNavWidth', 'parseManualNavWidth']) {
    yes(new RegExp(`\\b${fn}\\(`).test(codeOnly), `调用了 ${fn}`)
  }
  yes(/const tocTree = computed\(\(\) => buildManualNavTree\(toc\.value\)\)/.test(codeOnly),
    'tocTree 由 marked 的扁平 toc 构造')

  // 默认全部折叠 + 展开/折叠控制
  yes(/const expandedChapters = ref<Record<string, boolean>>\(\{\}\)/.test(codeOnly),
    '★默认折叠：expandedChapters 初始为空对象')
  yes(/:aria-expanded="isChapterExpanded\(chapter\.id\)"/.test(codeOnly),
    '章标题箭头带 aria-expanded')
  yes(/@click\.stop="toggleChapter\(chapter\.id\)"/.test(codeOnly),
    '箭头点击独立切换折叠（不影响标题滚动）')
  yes((codeOnly.match(/@mouseenter="schedulePreview\(/g) ?? []).length === 2,
    '章与小节行都绑定了悬停预览（2 处）')
  yes((codeOnly.match(/isChapterExpanded\(chapter\.id\)/g) ?? []).length >= 3,
    '展开状态驱动箭头与子列表渲染')
  yes(/if \(chapter\.children\.length && !isChapterExpanded\(chapter\.id\)\)/.test(codeOnly),
    '点击折叠章标题会自动展开后再滚动')
  yes(/parentChapterIdOf\(tocTree\.value, anchor\)/.test(codeOnly),
    '滚动到子节锚点时自动展开所属章（帮助图标直达可用）')
  yes(/hidePreview\(\)\s*\n\s*stopNavResize\(\)\s*\n\s*expandedChapters\.value = \{\}/.test(codeOnly),
    '关闭抽屉时重置折叠态并清理预览/拖拽（默认全折叠）')

  // 悬停预览
  yes(codeOnly.includes('<Teleport to="body">'), '预览卡 Teleport 到 body，不被目录 overflow 裁切')
  yes(codeOnly.includes('{{ preview.title }}') && codeOnly.includes('{{ preview.text }}'),
    '预览卡用文本插值渲染完整标题与摘要（非 v-html）')
  yes(!/v-html="preview/.test(codeOnly), '预览卡不使用 v-html')
  yes((codeOnly.match(/@mouseleave="hidePreview"/g) ?? []).length === 2,
    '移出章/小节行都会收起预览（2 处）')
  yes(/const PREVIEW_DELAY_MS = 180/.test(codeOnly), '悬停有 180ms 延迟，避免快速划过闪动')
  yes(/z-index: 4000/.test(codeOnly) && /pointer-events: none/.test(codeOnly),
    '预览卡层级高于抽屉且不拦截鼠标')
  yes(/overflow-wrap: anywhere/.test(codeOnly) && /-webkit-line-clamp: 5/.test(codeOnly),
    '预览摘要长词可换行并限制 5 行')

  // 拖拽调宽
  yes(/role="separator"/.test(codeOnly) && /aria-orientation="vertical"/.test(codeOnly),
    '拖拽手柄具备 separator 无障碍语义')
  yes(/:aria-valuenow="displayNavWidth"/.test(codeOnly) && /:aria-valuemin="MANUAL_NAV_MIN_WIDTH"/.test(codeOnly) && /:aria-valuemax="maxNavWidth"/.test(codeOnly),
    '手柄暴露当前宽度与上下界')
  yes(/@pointerdown="onResizerPointerDown"/.test(codeOnly), '指针按下开始拖拽')
  yes(/@keydown="onResizerKeyDown"/.test(codeOnly), '键盘可调整目录宽度')
  yes(/@dblclick="resetNavWidth"/.test(codeOnly), '双击复位默认宽度')
  yes(/grid-template-columns: var\(--manual-nav-width, 160px\) 12px minmax\(0, 1fr\)/.test(codeOnly),
    '★栅格列宽由 --manual-nav-width 驱动（12px 手柄列）')
  yes(/:style="\{ '--manual-nav-width': `\$\{displayNavWidth\}px` \}"/.test(codeOnly),
    '把实际渲染宽度写到栅格 CSS 变量')
  yes(/const displayNavWidth = computed\(\(\) => clampManualNavWidth\(navWidth\.value, maxNavWidth\.value\)\)/.test(codeOnly),
    '★持久化宽度按当前容器再钳一次（窄屏不被历史偏好挤没正文）')
  yes(/new ResizeObserver\(\(\) => \{[\s\S]{0,80}wrapWidth\.value = el\.clientWidth/.test(codeOnly),
    '用 ResizeObserver 跟踪容器宽度')
  yes(/wrapObserver\?\.disconnect\(\)/.test(codeOnly), '卸载时断开 ResizeObserver')
  yes(/\.manual-resizer\s*\{[^}]*cursor:\s*col-resize/.test(codeOnly), '.manual-resizer 光标 col-resize')
  yes(/\.manual-resizer\s*\{[^}]*touch-action:\s*none/.test(codeOnly), '.manual-resizer 禁用触摸滚动')
  yes(/\.nav-text\s*\{[^}]*text-overflow:\s*ellipsis/.test(codeOnly), '目录文字仍保持单行省略号')
  yes(/\.nav-chevron\.is-open\s*\{[^}]*transform:\s*rotate\(90deg\)/.test(codeOnly),
    '展开时箭头旋转 90°')
  yes(/\.nav-item\.is-active-parent\s*\{/.test(codeOnly), '折叠章的当前子节高亮到父章')

  // 持久化与清理
  yes(codeOnly.includes("'simmock:manual-nav-width'"), '宽度持久化键带 simmock: 前缀（登出会清）')
  yes(/try\s*\{[\s\S]{0,120}localStorage\.getItem/.test(codeOnly), '读取宽度包在 try 里（隐私模式兜底）')
  yes(/try\s*\{[\s\S]{0,120}localStorage\.setItem/.test(codeOnly), '写入宽度包在 try 里（隐私模式兜底）')
  yes(/function stopNavResize\(\)[\s\S]{0,400}removeEventListener\('pointermove', onResizerPointerMove\)/.test(codeOnly),
    '拖拽结束移除 pointermove 监听')
  yes(/onBeforeUnmount\(\(\) => \{[\s\S]{0,260}cancelPreviewTimer\(\)/.test(codeOnly),
    '卸载时清理预览定时器')
  yes(/onBeforeUnmount\(\(\) => \{[\s\S]{0,420}removeEventListener\('pointermove', onResizerPointerMove\)/.test(codeOnly),
    '卸载时移除拖拽监听')
  yes(/setPointerCapture\(e\.pointerId\)/.test(codeOnly), '拖拽使用 pointer capture（移出窗口不丢事件）')

  // 既有契约不回归
  yes(codeOnly.includes("useDrawerSize('62%', '95%')"), '保留 useDrawerSize 响应式宽度')
  yes(codeOnly.includes('class="manual-drawer"'), '保留抽屉根类名')
}

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails > 0) {
  console.log('有断言失败')
  process.exit(1)
}
console.log('全部通过')
