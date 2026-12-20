/**
 * 代码卡图标工具栏 / API 令牌操作条 / 工作台三栏的间距与布局守卫（2026-11-08）。
 *
 * 前两处用户截图：
 *   1) 响应模板卡头部那排图标忽远忽近 —— EP 的 `.el-button + .el-button`
 *      margin-left:12px 与容器 gap:4px 叠加，直接相邻的 40px、被 tooltip/
 *      dropdown 包一层的 28px（实测 x: 1253,1281,1309,1349,1389,...）。
 *   2) 项目设置 → API 令牌：`New Token` 与说明文字是裸行内元素，零间距。
 *   3) 接口详情页：目录树选中行没有可见选中态；响应模板列表没有背景块、
 *      超过一屏也不产生自己的滚动条（整页跟着长高）。
 *
 * ## 为什么用 SFC AST + 顶层声明求值，而不是正则
 *
 * 第二轮审计实测出的假绿：把模板类名改掉、把说明文字挪出操作条、把归零规则
 * 塞进 @media、在后面追加一条 12px 覆盖、把 0 改成 0.5px —— 原来的「文本里
 * 存在这串字符」断言全绿。所以这里：
 *   · 模板断言走 `vue/compiler-sfc` 的 AST（注释节点不会被当成元素）；
 *   · CSS 断言求「顶层规则里该选择器的**最后一条**声明」，@media 内的不算，
 *     后来覆盖的算，值必须精确等于 0 / 4px / 8px / flex / center / wrap。
 *
 * 第三组另补了第一版实测出的三个假绿（2026-11-08 独立审计）：
 *   · 只查 style 内容不查 `scoped` —— 把 `<style scoped>` 改成 `<style>` 后
 *     `:deep()` 在浏览器里完全失效，源码文本却一模一样；
 *   · 只查顶层精确选择器 —— `@media { .workbench.is-narrow { max-height:none } }`
 *     看不见，窄屏整页又重新长高；
 *   · 只查 `overflow-y:auto` —— 把 `.ad-body`/`.sl-items` 的 min-height:0
 *     高度链删掉，auto 仍在，但列表照样没有可滚动空间。
 * 所以第三组的判据是「所有规则（含 @media）里、主体命中该类的每一条声明」。
 *
 * 跑法：node --experimental-strip-types scripts/card-actions-spacing.test.mts
 */
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { compileStyle, parse as parseSfc } from 'vue/compiler-sfc'
import { bindExpr, childNodes, classOf, collectElements, directiveOf, normExpr, staticAttr, textOf } from './guard-sfc.mts'

let pass = 0
let fails = 0
function yes(cond: boolean, label: string) {
  if (cond) { pass++; console.log(`✓ ${label}`) }
  else { console.error(`✗ ${label}`); fails++ }
}

const root = fileURLToPath(new URL('..', import.meta.url))
const read = (p: string) => readFileSync(`${root}${p}`, 'utf8')
/** 只剥 CSS 块注释；HTML 注释由 AST 处理（正则看不见注释边界）。 */
const stripCss = (s: string) => s.replace(/\/\*[\s\S]*?\*\//g, '')

/* ---------------- CSS：全部规则（含 @media）+ 最后声明生效 ---------------- */
interface CssRule { sels: string[]; body: string; nested: boolean; media: string | null }
/**
 * 扫描全部规则；`@media` / `@supports` 等块**继续下钻**，里面的规则标 nested。
 * `media` 记录所在块的 prelude（`@media (max-width: 900px)`），
 * 供「窄屏覆盖必须写在正确断点里」这类断言区分 max/min。
 * 单一解析器：effectiveDecl 只看顶层（nested=false），第三组则连 @media 一起查。
 */
function allRules(css: string): CssRule[] {
  const rules: CssRule[] = []
  const scan = (text: string, media: string | null) => {
    let i = 0, depth = 0, selStart = 0, bodyStart = -1, quote = ''
    for (; i < text.length; i++) {
      const ch = text[i]
      if (quote) {
        if (ch === '\\') i++
        else if (ch === quote) quote = ''
        continue
      }
      if (ch === '"' || ch === "'") { quote = ch; continue }
      if (ch === '{') {
        if (depth === 0) bodyStart = i + 1
        depth++
      } else if (ch === '}') {
        depth--
        if (depth === 0 && bodyStart >= 0) {
          const prelude = text.slice(selStart, bodyStart - 1).trim()
          const body = text.slice(bodyStart, i)
          if (prelude.startsWith('@')) scan(body, media ?? prelude)
          else rules.push({ sels: prelude.split(',').map((s) => s.trim()), body, nested: media !== null, media })
          selStart = i + 1
        }
      } else if (ch === ';' && depth === 0) {
        /* @import 这类无块语句：跳过，不污染下一个选择器。 */
        selStart = i + 1
      }
    }
  }
  scan(css, null)
  return rules
}
/** 该选择器在顶层规则里的最终声明值；后出现的规则覆盖先出现的。 */
function effectiveDecl(css: string, selector: string, prop: string): string | null {
  let val: string | null = null
  for (const rule of allRules(stripCss(css))) {
    if (rule.nested || !rule.sels.includes(selector)) continue
    const re = new RegExp(`(?:^|;)\\s*${prop}\\s*:\\s*([^;]+)`, 'g')
    for (const m of rule.body.matchAll(re)) val = m[1].trim()
  }
  return val
}
/** `!important` 不是值的一部分：`red` 与 `red !important` 的有效值相同。 */
function normImportant(v: string): string {
  return v.replace(/\s*!important\s*$/i, '').trim()
}
/**
 * 选择器主体（最后一个组合器后的复合选择器）是否带该类。
 * `.workbench` / `.workbench.is-narrow` / `.foo .workbench` 都算；
 * `.workbench .child` 不算 —— 那条规则作用在 child 上。
 * 伪元素规则（`.sl-items::-webkit-scrollbar-thumb`）不是元素本体，直接排除；
 * 否则给滚动条写的 background 会被当成 `.sl-items` 的 background 来比对。
 */
function targetsClass(sel: string, cls: string): boolean {
  const last = sel.split(/[\s>+~]+/).filter(Boolean).pop() ?? ''
  if (last.includes('::')) return false
  return new RegExp(`\\.${cls}(?![\\w-])`).test(last)
}
/** 所有（含 @media）满足选择器谓词的规则里，某属性的全部声明值，按源码顺序。 */
function declValues(css: string, prop: string, pred: (sel: string) => boolean): string[] {
  const out: string[] = []
  const re = new RegExp(`(?:^|;)\\s*${prop}\\s*:\\s*([^;]+)`, 'g')
  for (const rule of allRules(stripCss(css))) {
    if (!rule.sels.some(pred)) continue
    for (const m of rule.body.matchAll(re)) out.push(m[1].trim())
  }
  return out
}
const allDeclValues = (css: string, cls: string, prop: string): string[] =>
  declValues(css, prop, (s) => targetsClass(s, cls))
/**
 * 不区分选择器与嵌套层级的原始扫描：用于「封口属性」的保守判据。
 * 原生 CSS 嵌套（`.workbench { @media {...} }`）里的声明不以 `;` 开头，
 * 上面按规则体外层 `body` 扫不到，所以封口属性另走这一条（宁可误报不漏报）。
 */
function rawDeclValues(text: string, prop: string): string[] {
  const out: string[] = []
  const re = new RegExp(`(?:^|[;{}\\s])${prop}\\s*:\\s*([^;{}]+)`, 'g')
  for (const m of stripCss(text).matchAll(re)) out.push(m[1].trim())
  return out
}
/** 精确选择器的顶层规则体（含嵌套子规则）原始扫描。 */
function ruleBodyValues(css: string, selector: string, prop: string): string[] {
  const bodies = allRules(stripCss(css))
    .filter((r) => !r.nested && r.sels.includes(selector))
    .map((r) => r.body)
    .join('\n')
  return rawDeclValues(bodies, prop)
}
/**
 * 同上，但把 @media / @supports 里的同名规则一起算。
 * 窄屏覆盖必须两侧都查：只查顶层会漏掉 @media 里的那半条，
 * 断言就退化成「宽屏值还在」——窄屏整行的那一半永远是绿的。
 */
function ruleBodyValuesDeep(css: string, selector: string, prop: string): string[] {
  const bodies = allRules(stripCss(css))
    .filter((r) => r.sels.includes(selector))
    .map((r) => r.body)
    .join('\n')
  return rawDeclValues(bodies, prop)
}
/**
 * 只取**指定媒体条件下**的同名规则。
 * `max-width: 900px` 被改成 `min-width: 900px` 时，Deep 版本仍能读到
 * 声明值（断点语义已反），只有按条件过滤才能发现。
 */
function ruleBodyValuesInMedia(
  css: string, selector: string, prop: string, media: RegExp,
): string[] {
  const bodies = allRules(stripCss(css))
    .filter((r) => r.sels.includes(selector) && r.media !== null && media.test(r.media))
    .map((r) => r.body)
    .join('\n')
  return rawDeclValues(bodies, prop)
}
const px = (v: string | null) => (v == null ? NaN : Number.parseFloat(v))

/* ---------------- SFC 读取 ---------------- */
function templateRoot(file: string): any {
  const { descriptor, errors } = parseSfc(read(file))
  yes(errors.length === 0, `${file} 能解析（0 错误）`)
  return descriptor.template?.ast
}
function styleText(file: string): string {
  const { descriptor } = parseSfc(read(file))
  return descriptor.styles.map((s) => s.content).join('\n')
}
/** 保留每个 style 块是否 scoped：`:deep()` 只在 scoped 下才会编译成后代选择器。 */
function styleBlocks(file: string): Array<{ content: string; scoped: boolean }> {
  const { descriptor } = parseSfc(read(file))
  return descriptor.styles.map((s) => ({ content: s.content, scoped: !!s.scoped }))
}

const TEMPLATE = 'src/components/workbench/CodeTemplateCard.vue'
const SETTINGS = 'src/views/ProjectSettingsView.vue'
const WORKBENCH = 'src/views/WorkbenchView.vue'
const API_DETAIL = 'src/views/ApiDetailView.vue'
const DIR_TREE = 'src/components/workbench/DirectoryTree.vue'
const EXAMPLE_EDITOR = 'src/components/workbench/ExampleEditor.vue'
const theme = read('src/styles/theme.css')
const darkTheme = read('src/styles/dark.css')

console.log('\n== 1) 代码卡图标组：间距只由 gap 决定 ==')
{
  const cardCss = styleText(TEMPLATE)
  /* 模板类名必须真在：类名被改名时 theme.css 的规则就成孤儿，间距回到 12px。 */
  const cardAst = collectElements(templateRoot(TEMPLATE))
  const actions = cardAst.filter(({ node }) => classOf(node).includes('code-card__actions'))
  yes(actions.length === 1, `CodeTemplateCard 模板里有唯一的 .code-card__actions（实得 ${actions.length}）`)
  const slot = actions[0]?.node.children?.find((c: any) => c.type === 1 && c.tag === 'slot')
  yes(staticAttr(slot, 'name') === 'actions',
    '★.code-card__actions 里仍有 <slot name="actions" />（否则图标组整体不渲染）')

  const margin = effectiveDecl(theme, '.code-card__actions .el-button + .el-button', 'margin-left')
  yes(margin !== null && px(margin) === 0,
    `★相邻图标按钮的 EP margin-left 已归零（实得 ${margin}）`)
  const d1 = effectiveDecl(theme, '.code-card__actions .el-dropdown + .el-button', 'margin-left')
  const d2 = effectiveDecl(theme, '.code-card__actions .el-button + .el-dropdown', 'margin-left')
  yes(px(d1) === 0 && px(d2) === 0,
    `★dropdown 与按钮相邻时同样归零（实得 ${d1} / ${d2}）`)

  yes(effectiveDecl(cardCss, '.code-card__actions', 'display') === 'flex',
    '容器仍声明 display:flex（gap 只在 flex/grid 上生效）')
  yes(px(effectiveDecl(cardCss, '.code-card__actions', 'gap')) === 4,
    `容器仍声明 gap:4px（实得 ${effectiveDecl(cardCss, '.code-card__actions', 'gap')}）`)
}

console.log('\n== 2) API 令牌：按钮与说明同一行、有 8px 间距 ==')
{
  const settingsCss = styleText(SETTINGS)
  const ast = collectElements(templateRoot(SETTINGS))
  const bars = ast.filter(({ node }) => {
    const cls = classOf(node)
    return cls.includes('member-toolbar') && cls.includes('token-toolbar')
  })
  yes(bars.length === 1, `令牌操作条挂了 token-toolbar 修饰类（实得 ${bars.length}）`)
  const bar = bars[0]?.node
  const kids: any[] = bar?.children ?? []
  const btnIdx = kids.findIndex((c: any) => c.type === 1 && c.tag === 'el-button'
    && textOf(c).includes("projects.tokens.create"))
  const tipIdx = kids.findIndex((c: any) => c.type === 1 && classOf(c).includes('form-tip')
    && textOf(c).includes('projects.tokens.tip'))
  yes(btnIdx >= 0 && tipIdx >= 0 && tipIdx > btnIdx,
    '★按钮与说明都是操作条的**直接子元素**，且说明在按钮之后（挪出去/交换顺序都要红）')

  yes(effectiveDecl(settingsCss, '.token-toolbar', 'display') === 'flex',
    'token-toolbar 改为 flex 行')
  yes(px(effectiveDecl(settingsCss, '.token-toolbar', 'gap')) === 8,
    `token-toolbar 用 gap:8px（实得 ${effectiveDecl(settingsCss, '.token-toolbar', 'gap')}）`)
  yes(effectiveDecl(settingsCss, '.token-toolbar', 'align-items') === 'center',
    '按钮与说明垂直居中对齐')
  yes(effectiveDecl(settingsCss, '.token-toolbar', 'flex-wrap') === 'wrap',
    '窄屏允许整体换行，不挤压说明文字')
  const tipMt = effectiveDecl(settingsCss, '.token-toolbar .form-tip', 'margin-top')
  yes(px(tipMt) === 0, `★行内旁注归零 .form-tip 的 margin-top（实得 ${tipMt}）`)
}

console.log('\n== 3) 接口详情：目录树选中态 + 响应列表背景块/独立滚动 ==')
{
  const MAX_H = 'calc(100vh - 52px)'
  const MIN_FALLBACK = 'calc(100vh - 64px - 48px - 56px)'
  const wbCss = styleText(WORKBENCH)

  /* 封口属性：顶层/媒体查询/复合选择器 + 原生嵌套体 + 全局样式，四处都查。
     第二轮审计实测：只在 .workbench 规则里加嵌套 @media、写 max-block-size、
     加 min-height:100vh、或在 theme.css 里用 !important 覆盖，旧判据都全绿。 */
  const wbMax = [
    ...allDeclValues(wbCss, 'workbench', 'max-height'),
    ...ruleBodyValues(wbCss, '.workbench', 'max-height'),
  ].map(normImportant)
  yes(wbMax.length > 0 && wbMax.every((v) => v === MAX_H),
    `★所有 .workbench 的 max-height（含 @media/复合/原生嵌套）都是视口口径（实得 ${wbMax.join(' / ') || '空'}）`)
  const wbMaxBlock = [
    ...allDeclValues(wbCss, 'workbench', 'max-block-size'),
    ...ruleBodyValues(wbCss, '.workbench', 'max-block-size'),
  ]
  yes(wbMaxBlock.length === 0,
    `★没有等价的 max-block-size 覆盖（实得 ${wbMaxBlock.join(' / ') || '空'}）`)
  const wbMin = [
    ...allDeclValues(wbCss, 'workbench', 'min-height'),
    ...ruleBodyValues(wbCss, '.workbench', 'min-height'),
  ].map(normImportant)
  yes(wbMin.length > 0 && wbMin.every((v) => v === MIN_FALLBACK),
    `★.workbench 的 min-height 不超过封口（实得 ${wbMin.join(' / ') || '空'}）`)
  /* 全局样式若用更高特异性 / !important 覆盖，scoped 规则会被压过。 */
  for (const [cssText, label] of [[theme, 'theme.css'], [darkTheme, 'dark.css']] as const) {
    const globalVals = [
      ...declValues(cssText, 'max-height', (s) => targetsClass(s, 'workbench')),
      ...declValues(cssText, 'max-block-size', (s) => targetsClass(s, 'workbench')),
      ...declValues(cssText, 'min-height', (s) => targetsClass(s, 'workbench')),
    ].map(normImportant)
    yes(globalVals.length === 0,
      `★${label} 没有 .workbench 的高度覆盖（实得 ${globalVals.join(' / ') || '空'}）`)
  }

  const wbAst = collectElements(templateRoot(WORKBENCH))
  const wbNodes = wbAst.filter(({ node }) => classOf(node).includes('workbench'))
  yes(wbNodes.length === 1,
    '★WorkbenchView 模板里有唯一的 .workbench（类名改名会让上面的 max-height 变孤儿）')
  yes(wbNodes.length === 1 && staticAttr(wbNodes[0].node, 'style') === ''
    && bindExpr(wbNodes[0].node, 'style') === '',
    '★.workbench 根元素没有内联高度覆盖（style / :style 都会压过 scoped 规则）')

  const apiCss = styleText(API_DETAIL)
  /* 同一属性的所有声明（含 @media、原生嵌套）都必须是同一个值：
     前缀选择器 `.stub-list .sl-items {...}` 也能把原规则盖掉，旧判据只查
     精确选择器时这类覆盖全绿（第二轮审计 P1-3）。 */
  const slVals = (prop: string) => [
    ...allDeclValues(apiCss, 'sl-items', prop),
    ...ruleBodyValues(apiCss, '.sl-items', prop),
  ].map(normImportant)
  const allEq = (vals: string[], expected: string) => vals.length > 0 && vals.every((v) => v === expected)
  yes(allEq(slVals('overflow-y'), 'auto'),
    `列表自己滚动：所有 .sl-items 的 overflow-y 都是 auto（实得 ${slVals('overflow-y').join(' / ') || '空'}）`)
  yes(allEq(slVals('scrollbar-gutter'), 'stable'),
    `★滚动条位置常驻：条目增减时列表不左右跳（实得 ${slVals('scrollbar-gutter').join(' / ') || '空'}）`)
  /* 2026-11-17 用户评审第二次：「响应模板还是单独的」「右侧还是高于中间」。
     旧设计（2026-11-08）给列表套了一块 bg-card + 圆角的内嵌底板，已被用户否掉：
     它与编辑器之间多出 8px 灰缝 + 一道独立边框，读作两张卡；底板底边又因
     margin + 描边比左右两栏早 9px 收口。现在列表直接铺在 .stub-list 的
     bg-card 上，与编辑器合成一张卡 —— 判据随之从「有底板」翻转为「无底板」，
     「列表列与编辑器同底色」由紧随其后的 .stub-list 断言接管。
     （旧断言可拿旧实现当变异跑：恢复 background/圆角会让这三条变红。） */
  yes(allEq(slVals('background'), 'transparent'),
    `列表不铺自己的底色（与编辑器同一张卡；实得 ${slVals('background').join(' / ') || '空'}）`)
  yes(allEq(slVals('border-radius'), '0'),
    '列表不做独立圆角面板（底色+圆角会再读成一张单独卡片）')
  yes(allEq(slVals('box-shadow'), 'none'),
    '列表不再画内描边（底板取消后描边会变成多余的分隔线）')
  yes(effectiveDecl(apiCss, '.stub-list', 'background') === 'var(--mp-color-bg-card)',
    '★列表列与编辑器同底色（合成一张卡；改回 bg-page 就退回「灰列里浮一张白卡」）')
  yes(effectiveDecl(apiCss, '.sl-items::-webkit-scrollbar', 'width') === '8px',
    '★列表有自定义滚动条宽度（不设时 macOS 覆盖式滚动条不占位、看不到）')
  yes(effectiveDecl(apiCss, '.sl-items::-webkit-scrollbar-thumb', 'background')
    === 'var(--mp-color-text-placeholder)',
    '★滚动条 thumb 用主题占位色（全局 #cbd5e1 是为白底写的，深色面上是白杠）')
  /* 高度链是「列表能自己滚」的必要条件：overflow-y:auto 只是允许滚，
     真正给它一个有限高度的是整条 min-height:0 链 + .sl-items 的 flex:1。
     第二轮审计实测：删掉 .example-editor 这一层后整页重新长高，旧判据全绿。 */
  for (const [cls, sel, label] of [
    ['api-detail', '.api-detail', '.api-detail'],
    ['ad-body', '.ad-body', '.ad-body'],
    ['ad-editor', '.ad-editor', '.ad-editor'],
    ['sl-items', '.sl-items', '.sl-items'],
    ['example-editor', '.example-editor', '.example-editor（编辑器根节点）'],
  ]) {
    const vals = [
      ...allDeclValues(cls === 'example-editor' ? styleText(EXAMPLE_EDITOR) : apiCss, cls, 'min-height'),
      ...ruleBodyValues(cls === 'example-editor' ? styleText(EXAMPLE_EDITOR) : apiCss, sel, 'min-height'),
    ].map(normImportant)
    yes(vals.length > 0 && vals.every((v) => Number.parseFloat(v) === 0),
      `★${label} 的 min-height:0 高度链在位（实得 ${vals.join(' / ') || '空'}）`)
  }
  const editorCss = styleText(EXAMPLE_EDITOR)
  const eeOverflow = [
    ...allDeclValues(editorCss, 'ee-body', 'overflow-y'),
    ...ruleBodyValues(editorCss, '.ee-body', 'overflow-y'),
  ].map(normImportant)
  yes(allEq(eeOverflow, 'auto'),
    `★.ee-body 自己滚（实得 ${eeOverflow.join(' / ') || '空'}）`)
  const slFlex = slVals('flex')
  yes(allEq(slFlex, '1'),
    `★.sl-items 仍 flex:1 吃掉剩余高度（实得 ${slFlex.join(' / ') || '空'}）`)

  /* 两栏第一条横线必须落在同一 y（2026-11-17 用户评审：左侧「响应模板」标题栏
     底边 264、右侧 .ee-meta 底边 258.8，差 5px 肉眼可见）。
     高度只能由共同祖先 .ad-body 上的 --ad-top-row-h 定一次；两侧都必须
     border-box —— 本仓库没有全局 border-box，content-box 的 min-height
     不含 padding/border，两侧会各算各的（这正是那 5px 的根因）。 */
  const topRowH = ruleBodyValues(apiCss, '.ad-body', '--ad-top-row-h').map(normImportant)
  yes(topRowH.length === 1 && /^\d+px$/.test(topRowH[0]),
    `★.ad-body 定义 --ad-top-row-h（两栏共用的第一条横线高度；实得 ${topRowH.join(' / ') || '空'}）`)
  const slHeadMinH = allDeclValues(apiCss, 'sl-head', 'min-height').map(normImportant)
  const slHeadBox = allDeclValues(apiCss, 'sl-head', 'box-sizing').map(normImportant)
  yes(slHeadMinH.length > 0 && slHeadMinH.every((v) => v.includes('var(--ad-top-row-h')),
    `★.sl-head 高度取共用变量（实得 ${slHeadMinH.join(' / ') || '空'}）`)
  yes(allEq(slHeadBox, 'border-box'),
    `★.sl-head 是 border-box（1px 底边线算进同一高度；实得 ${slHeadBox.join(' / ') || '空'}）`)
  const metaCss = styleText(EXAMPLE_EDITOR)
  const metaMinH = allDeclValues(metaCss, 'ee-meta', 'min-height').map(normImportant)
  const metaBox = allDeclValues(metaCss, 'ee-meta', 'box-sizing').map(normImportant)
  yes(metaMinH.length > 0 && metaMinH.every((v) => v.includes('var(--ad-top-row-h')),
    `★.ee-meta 高度取共用变量（实得 ${metaMinH.join(' / ') || '空'}）`)
  yes(allEq(metaBox, 'border-box'),
    `★.ee-meta 是 border-box（padding/border 都算进同一高度；实得 ${metaBox.join(' / ') || '空'}）`)

  const ACTIVE = (s: string) => targetsClass(s, 'sl-item') && /\.active(?![\w-])/.test(s)
  const actBg = [...declValues(apiCss, 'background', ACTIVE),
    ...ruleBodyValues(apiCss, '.sl-item.active', 'background')].map(normImportant)
  const actShadow = [...declValues(apiCss, 'box-shadow', ACTIVE),
    ...ruleBodyValues(apiCss, '.sl-item.active', 'box-shadow')].map(normImportant)
  yes(allEq(actBg, 'var(--mp-color-bg-soft)')
    && allEq(actShadow, 'inset 2px 0 0 var(--mp-color-text-primary)'),
    `★选中条目在所有覆盖写法下都是 bg-soft + 2px 内嵌条（实得 ${actBg.join(' / ') || '空'} / ${actShadow.join(' / ') || '空'}）`)

  const apiAst = collectElements(templateRoot(API_DETAIL))
  const slItems = apiAst.filter(({ node }) => classOf(node).includes('sl-items'))
  yes(slItems.length === 1,
    `★ApiDetailView 模板里有唯一的 .sl-items（实得 ${slItems.length}）`)
  yes(slItems.length === 1 && slItems[0].ancestors.some((a: any) => classOf(a).includes('stub-list')),
    '★.sl-items 仍在 .stub-list 列内（挪出去会脱离收起逻辑）')
  /* .sl-item 是 :class 数组里的**动态**项（静态 class 属性为空），
     所以要从 bind 表达式里认，classOf 查不到。 */
  const rows = apiAst.filter(({ node }) => bindExpr(node, 'class').includes("'sl-item'")
    && directiveOf(node, 'for'))
  yes(rows.length >= 1, '模板里仍有 v-for 的 .sl-item 行')
  yes(rows.length >= 1 && normExpr(bindExpr(rows[0].node, 'class'))
    .includes("active: ex.id === currentExampleId"),
    '★行上的 active 绑定仍在（没有它，选中样式永不生效）')
  /* 高度链的每一层 CSS 都靠模板里的同名类挂上去；类名被改名时 CSS 守卫会
     全绿而运行时整条链断掉（与 P1-1 同一形态）。 */
  for (const cls of ['api-detail', 'ad-body', 'ad-editor']) {
    yes(apiAst.filter(({ node }) => classOf(node).includes(cls)).length === 1,
      `★模板里 .${cls} 挂载点唯一（类名改名会让高度链 CSS 变孤儿）`)
  }
  const editorAst = collectElements(templateRoot(EXAMPLE_EDITOR))
  yes(editorAst.filter(({ node }) => classOf(node).includes('example-editor')).length === 1,
    '★ExampleEditor 模板里有唯一的 .example-editor（高度链最内层挂载点）')

  const dtAst = collectElements(templateRoot(DIR_TREE))
  const tree = dtAst.filter(({ node }) => node.tag === 'el-tree' && classOf(node).includes('dir-tree-body'))
  yes(tree.length === 1, `★el-tree 挂着 .dir-tree-body（实得 ${tree.length}）`)
  yes(tree.length === 1 && normExpr(bindExpr(tree[0].node, 'highlight-current')) === 'true',
    '★el-tree 仍开启 highlight-current（关掉后 is-current 类根本不会渲染）')
  yes(tree.length === 1 && normExpr(bindExpr(tree[0].node, 'current-node-key')) === 'currentKey',
    '★el-tree 的 current-node-key 仍绑 currentKey（路由选中 API 靠它同步）')

  const dtCss = styleText(DIR_TREE)
  const CUR = '.dir-tree-body :deep(.el-tree-node.is-current > .el-tree-node__content)'
  const CUR_HOVER = '.dir-tree-body :deep(.el-tree-node.is-current > .el-tree-node__content:hover)'
  /* 选中态的所有覆盖写法（前缀选择器 / @media / 原生嵌套）都必须同口径：
     第二轮审计实测 `.dir-tree .dir-tree-body :deep(...)` 一条就能把三者清零而旧判据全绿。 */
  const CUR_PRED = (s: string) => s.includes('dir-tree-body') && s.includes('is-current')
    && targetsClass(s, 'el-tree-node__content')
  const curBg = [...declValues(dtCss, 'background', CUR_PRED),
    ...ruleBodyValues(dtCss, CUR, 'background')].map(normImportant)
  const curShadow = [...declValues(dtCss, 'box-shadow', CUR_PRED),
    ...ruleBodyValues(dtCss, CUR, 'box-shadow')].map(normImportant)
  const curColor = [...declValues(dtCss, 'color', CUR_PRED),
    ...ruleBodyValues(dtCss, CUR, 'color')].map(normImportant)
  yes(allEq(curBg, 'var(--mp-color-bg-soft)')
    && allEq(curShadow, 'inset 2px 0 0 var(--mp-color-text-primary)')
    && allEq(curColor, 'var(--mp-color-text-primary)'),
    `★选中行在所有覆盖写法下都是 bg-soft 底 + 2px 内嵌条 + 主文字色（实得 ${curBg.join(' / ') || '空'} / ${curShadow.join(' / ') || '空'}）`)
  const hoverBg = ruleBodyValues(dtCss, CUR_HOVER, 'background').map(normImportant)
  yes(allEq(hoverBg, 'var(--mp-color-bg-soft)'),
    `★hover 时选中底不被 EP 默认规则盖掉（实得 ${hoverBg.join(' / ') || '空'}）`)
  /* :deep() 只有写在 scoped 样式里才有意义；非 scoped 时浏览器拿到的是一个
     永远匹配不到的选择器（审计实测：`<style scoped>` 改 `<style>` 后
     源码文本不变、旧守卫全绿，运行时选中态消失）。 */
  const curBlocks = styleBlocks(DIR_TREE).filter((b) => b.content.includes(CUR))
  yes(curBlocks.length === 1 && curBlocks[0].scoped,
    '★选中态规则只在一个 style 块里、且必须是 scoped（:deep 在非 scoped 下是死选择器）')
  const curBlock = curBlocks[0]
  if (curBlocks.length === 1) {
    const compiled = compileStyle({
      source: curBlock.content,
      filename: 'DirectoryTree.vue',
      id: 'data-v-guard',
      scoped: true,
    })
    yes(/\.dir-tree-body\[data-v-guard\]\s+\.el-tree-node\.is-current\s*>/.test(compiled.code),
      '★:deep 编译后仍是 .el-tree-node.is-current 的后代选择器（编译产物变了要报）')
  }
}

console.log('\n== 4) 响应模板 meta 行 + 接口头部（2026-11-08 方案 A） ==')
{
  const allEq = (vals: string[], expected: string) => vals.length > 0 && vals.every((v) => v === expected)
  const edCss = styleText(EXAMPLE_EDITOR)
  const apiCss = styleText(API_DETAIL)
  /* `:deep()` 只在 scoped 块里编译成后代选择器；把 <style scoped> 改成
     <style> 后这些规则在浏览器里全部失效，但 styleText 照样读得到。
     第 3 组已经吃过这个假绿，这里显式确认两个文件仍是 scoped。 */
  yes(styleBlocks(EXAMPLE_EDITOR).every((b) => b.scoped)
    && styleBlocks(API_DETAIL).every((b) => b.scoped),
    '★两个 .vue 的 style 块都是 scoped（去掉 scoped 会让 :deep 选择器整体失效）')

  /* --- 响应模板顶部字段行：去掉 Status/Delay 的可见 label 后，
         靠 gap 与定宽控件保持单行；任何一项回退都会让延迟再次被挤到第二行。 --- */
  const formColGap = allDeclValues(edCss, 'meta-form', 'column-gap').map(normImportant)
  const formRowGap = allDeclValues(edCss, 'meta-form', 'row-gap').map(normImportant)
  yes(allEq(formColGap, '10px') && allEq(formRowGap, '8px'),
    `★meta 字段间距只由 gap 决定（实得 column ${formColGap.join(' / ') || '空'} / row ${formRowGap.join(' / ') || '空'}）`)

  const itemMargin = declValues(edCss, 'margin-right',
    (s) => s.includes('meta-form') && targetsClass(s, 'el-form-item')).map(normImportant)
  yes(itemMargin.length > 0 && itemMargin.every((v) => v === '0'),
    `★inline form 的 el-form-item margin-right 已归零（实得 ${itemMargin.join(' / ') || '空'}；不清零会和 gap 叠加）`)

  const nameFlexTop = ruleBodyValues(edCss, '.meta-form :deep(.meta-item-name)', 'flex').map(normImportant)
  const nameMinTop = ruleBodyValues(edCss, '.meta-form :deep(.meta-item-name)', 'min-width').map(normImportant)
  const nameFlexNarrow = ruleBodyValuesInMedia(
    edCss, '.meta-form :deep(.meta-item-name)', 'flex', /@media[^{]*max-width:\s*900px/,
  ).map(normImportant)
  const nameMinNarrow = ruleBodyValuesInMedia(
    edCss, '.meta-form :deep(.meta-item-name)', 'min-width', /@media[^{]*max-width:\s*900px/,
  ).map(normImportant)
  const nameFlexAll = ruleBodyValuesDeep(edCss, '.meta-form :deep(.meta-item-name)', 'flex').map(normImportant)
  yes(allEq(nameFlexTop, '1 1 120px') && allEq(nameMinTop, '110px')
    && allEq(nameFlexNarrow, '1 1 100%') && allEq(nameMinNarrow, '0')
    && nameFlexAll.every((v) => v.startsWith('1 1 ')),
    `★名称字段宽屏 1 1 120px / 窄屏（max-width:900px）整行（实得 宽 ${nameFlexTop.join(' / ') || '空'}；窄 ${nameFlexNarrow.join(' / ') || '空'}；min ${nameMinTop.join(' / ') || '空'} / ${nameMinNarrow.join(' / ') || '空'}）`)

  const nameInputW = allDeclValues(edCss, 'meta-name-input', 'width').map(normImportant)
  yes(allEq(nameInputW, '100%'), `★.meta-name-input 吃满字段（实得 ${nameInputW.join(' / ') || '空'}）`)
  const statusW = allDeclValues(edCss, 'meta-status-input', 'width').map(normImportant)
  yes(allEq(statusW, '72px'), `★状态码固定 72px 窄框（实得 ${statusW.join(' / ') || '空'}）`)
  /* 宽档 96 / ≤460 档 84 / ≤340 档 72（极窄档 "Random…" 截断可接受，
     选项在展开列表里）。 */
  const modeWTop = ruleBodyValues(edCss, '.delay-mode', 'width').map(normImportant)
  const modeWNarrow = ruleBodyValuesInMedia(
    edCss, '.delay-mode', 'width', /@container[^{]*max-width:\s*460px/,
  ).map(normImportant)
  const modeWUltra = ruleBodyValuesInMedia(
    edCss, '.delay-mode', 'width', /@container[^{]*max-width:\s*340px/,
  ).map(normImportant)
  yes(allEq(modeWTop, '96px') && allEq(modeWNarrow, '84px') && allEq(modeWUltra, '72px'),
    `★延迟下拉三档宽 96/84/72（实得 宽 ${modeWTop.join(' / ') || '空'}；窄 ${modeWNarrow.join(' / ') || '空'}；极窄 ${modeWUltra.join(' / ') || '空'}）`)
  const numW = ruleBodyValues(edCss, '.delay-num', 'width').map(normImportant)
  const numWNarrow = ruleBodyValuesInMedia(
    edCss, '.delay-num', 'width', /@container[^{]*max-width:\s*460px/,
  ).map(normImportant)
  /* 88px 是「右侧步进器下 600000 六位数可读」的下限：controls 在两侧时
     76px 只剩 14px 文本区（实测 600000 的 scrollWidth 40px）。
     窄容器（@container ≤460）退回 76px，否则 Random 整组放不进 340px。 */
  yes(allEq(numW, '88px') && allEq(numWNarrow, '76px'),
    `★延迟数字框 88px / 窄容器 76px（实得 宽 ${numW.join(' / ') || '空'}；窄 ${numWNarrow.join(' / ') || '空'}）`)
  /* 容器查询必须有基准：.ee-meta 少了 container-type，@container 永远不触发，
     上面「窄容器 76px」会变成永远读不到的死规则。 */
  const metaCT = allDeclValues(edCss, 'ee-meta', 'container-type').map(normImportant)
  yes(allEq(metaCT, 'inline-size'), `★.ee-meta 是容器查询基准（实得 ${metaCT.join(' / ') || '空'}）`)
  /* 窄容器三行布局：form 占满一行、延迟项独占一行，Try 落到第三行靠右。
     否则 364px 的 meta 里 delay 被 Try 压到 261px，内部溢出盖住 Try。
     与 76px 数字框同用 ≤460 一档：终审实测 400/460 两档之间有 104px 死区，
     Random 组 343px 在 240~343px 容器里被 overflow:hidden 静默裁掉
     「~ ms ⏱」——1200 视口即复现，所以两档必须无缝衔接。 */
  const formBasisNarrow = ruleBodyValuesInMedia(
    edCss, '.meta-form', 'flex-basis', /@container[^{]*max-width:\s*460px/,
  ).map(normImportant)
  const delayItemNarrow = ruleBodyValuesInMedia(
    edCss, '.meta-form :deep(.meta-item-delay)', 'flex', /@container[^{]*max-width:\s*460px/,
  ).map(normImportant)
  const delayItemScroll = ruleBodyValuesInMedia(
    edCss, '.meta-form :deep(.meta-item-delay)', 'overflow-x', /@container[^{]*max-width:\s*460px/,
  ).map(normImportant)
  yes(allEq(formBasisNarrow, '100%') && allEq(delayItemNarrow, '1 1 100%')
    && allEq(delayItemScroll, 'auto'),
    `★窄容器（@container ≤460）form 占满一行、延迟项独占一行且可横滚（实得 ${formBasisNarrow.join(' / ') || '空'}；${delayItemNarrow.join(' / ') || '空'}；${delayItemScroll.join(' / ') || '空'}）`)
  /* 极窄档隐藏「~」和「ms」：它们的语义在 placeholder/aria-label 里，
     不隐藏就放不下（几何账 285 > 260）。 */
  const sepHidden = ruleBodyValuesInMedia(
    edCss, '.delay-sep', 'display', /@container[^{]*max-width:\s*340px/,
  ).map(normImportant)
  const unitHidden = ruleBodyValuesInMedia(
    edCss, '.delay-unit', 'display', /@container[^{]*max-width:\s*340px/,
  ).map(normImportant)
  yes(allEq(sepHidden, 'none') && allEq(unitHidden, 'none'),
    `★极窄档（≤340）隐藏纯展示的 ~ 与 ms（实得 ${sepHidden.join(' / ') || '空'}；${unitHidden.join(' / ') || '空'}）`)
  /* @container 断点档位必须严格递减且齐全（终审 P1：400/460 两档间曾有
     104px 死区，Random 组被静默裁掉）。任何新增档位都必须在这里登记，
     并在真机全宽扫描里验证无裁切。 */
  const containerConds = [...stripCss(edCss).matchAll(/@container[^{]+/g)].map((m) => m[0].trim())
  const expectedTiers = [460, 340, 240]
  const gotTiers = containerConds.map((c) => Number(/max-width:\s*(\d+)px/.exec(c)?.[1]))
  yes(gotTiers.length === expectedTiers.length
    && gotTiers.every((v, i) => v === expectedTiers[i]),
    `★@container 档位严格是 ${expectedTiers.join('/')}（改档位/加档位都会带回归；实得 ${gotTiers.join('/') || '空'}）`)
  /* overflow:hidden 是「万一溢出也不撕裂相邻区域」的最后防线：终审变异
     实测删掉它后 card/page-style 双守卫全绿，必须钉住。 */
  const metaOverflow = allDeclValues(edCss, 'ee-meta', 'overflow').map(normImportant)
  yes(allEq(metaOverflow, 'hidden'), `★.ee-meta 保留 overflow:hidden 最后防线（实得 ${metaOverflow.join(' / ') || '空'}）`)

  const delayItemFlex = ruleBodyValues(edCss, '.meta-form :deep(.meta-item-delay)', 'flex').map(normImportant)
  const delayItemMin = ruleBodyValues(edCss, '.meta-form :deep(.meta-item-delay)', 'min-width').map(normImportant)
  const delayItemMax = ruleBodyValues(edCss, '.meta-form :deep(.meta-item-delay)', 'max-width').map(normImportant)
  yes(allEq(delayItemFlex, '0 1 auto') && allEq(delayItemMin, '0') && allEq(delayItemMax, '100%'),
    `★延迟项允许收缩到容器宽度（实得 ${delayItemFlex.join(' / ') || '空'} / ${delayItemMin.join(' / ') || '空'} / ${delayItemMax.join(' / ') || '空'}）`)
  /* 宽档行可收缩（min-width 0）；窄档起行按内容宽参与布局（收缩会压掉
     数字框），溢出转成 meta-item-delay 上的横向滚动。 */
  const rowShrinkTop = ruleBodyValues(edCss, '.delay-row', 'flex-shrink').map(normImportant)
  const rowMinTop = ruleBodyValues(edCss, '.delay-row', 'min-width').map(normImportant)
  const rowMinNarrow = ruleBodyValuesInMedia(
    edCss, '.delay-row', 'min-width', /@container[^{]*max-width:\s*460px/,
  ).map(normImportant)
  yes(allEq(rowShrinkTop, '1') && allEq(rowMinTop, '0') && allEq(rowMinNarrow, 'max-content'),
    `★延迟组：宽档可收缩，窄档按内容宽+横滚（实得 shrink ${rowShrinkTop.join(' / ') || '空'} / min 宽 ${rowMinTop.join(' / ') || '空'} 窄 ${rowMinNarrow.join(' / ') || '空'}）`)
  const numShrink = ruleBodyValues(edCss, '.delay-num', 'flex-shrink').map(normImportant)
  const numMinTop = ruleBodyValues(edCss, '.delay-num', 'min-width').map(normImportant)
  const numMinUltra = ruleBodyValuesInMedia(
    edCss, '.delay-num', 'min-width', /@container[^{]*max-width:\s*340px/,
  ).map(normImportant)
  yes(allEq(numShrink, '1') && allEq(numMinTop, '72px') && allEq(numMinUltra, '68px'),
    `★数字框可收缩，下限 72px（极窄档 68px）（实得 shrink ${numShrink.join(' / ') || '空'} / min 宽 ${numMinTop.join(' / ') || '空'} 极窄 ${numMinUltra.join(' / ') || '空'}）`)
  const delayWrap = allDeclValues(edCss, 'delay-row', 'flex-wrap').map(normImportant)
  yes(allEq(delayWrap, 'nowrap'), `★延迟整组内部永不换行（实得 ${delayWrap.join(' / ') || '空'}）`)
  const tryML = allDeclValues(edCss, 'ee-meta-try', 'margin-left').map(normImportant)
  yes(allEq(tryML, 'auto'), `★Try It 仍靠右（实得 ${tryML.join(' / ') || '空'}）`)

  const edAst = collectElements(templateRoot(EXAMPLE_EDITOR))
  const edFormItems = edAst.filter(({ node }) => node.tag === 'el-form-item')
  const nameItems = edFormItems.filter(({ node }) => classOf(node).includes('meta-item-name'))
  yes(nameItems.length === 1 && bindExpr(nameItems[0].node, 'label').includes('common.field.name'),
    '★名称字段保留可见 label（去掉后除 Name 外整行没有任何字段名）')

  const statusInputs = edAst.filter(({ node }) => classOf(node).includes('meta-status-input'))
  const statusItem = statusInputs[0]?.ancestors.filter((a: any) => a.tag === 'el-form-item').pop()
  yes(statusInputs.length === 1
    && !!statusItem && bindExpr(statusItem, 'label') === '' && staticAttr(statusItem, 'label') === ''
    && bindExpr(statusInputs[0].node, 'aria-label').includes('exampleEditor.statusCode')
    && bindExpr(statusInputs[0].node, 'title').includes('exampleEditor.statusCode'),
    '★状态码无外置 label（绑定与静态都查），但 aria-label/title 保留语义')

  const delayRows = edAst.filter(({ node }) => classOf(node).includes('delay-row'))
  const delayItem = delayRows[0]?.ancestors.filter((a: any) => a.tag === 'el-form-item').pop()
  const delaySelects = edAst.filter(({ node }) => classOf(node).includes('delay-mode'))
  yes(delayRows.length === 1
    && !!delayItem && bindExpr(delayItem, 'label') === '' && staticAttr(delayItem, 'label') === ''
    && staticAttr(delayRows[0].node, 'role') === 'group'
    && bindExpr(delayRows[0].node, 'aria-label').includes('exampleEditor.delay'),
    '★延迟无外置 label（绑定与静态都查），但 role=group + aria-label 保留语义')
  yes(delaySelects.length === 1 && bindExpr(delaySelects[0].node, 'aria-label').includes('exampleEditor.delay'),
    '★延迟下拉自带 aria-label')
  const delayItems = edAst.filter(({ node }) => classOf(node).includes('meta-item-delay'))
  yes(delayItems.length === 1,
    '★延迟项挂 .meta-item-delay（CSS 的收缩/整行规则挂在它身上，类名丢了规则就成孤儿）')
  const delayNums = edAst.filter(({ node }) => classOf(node).includes('delay-num'))
  yes(delayNums.length === 3
    && delayNums.every(({ node }) => staticAttr(node, 'controls-position') === 'right')
    && delayNums.every(({ node }) => bindExpr(node, 'aria-label').includes('exampleEditor.')),
    '★延迟数字框：步进器右置（两侧会吃掉文本区）+ 各自 aria-label（读屏不再只剩“微调框”）')

  /* --- 接口头部：名称主标题 / 地址行 / 方法路径移出标题行 --- */
  const titleDisplay = allDeclValues(apiCss, 'ad-title-row', 'display').map(normImportant)
  const titleGap = allDeclValues(apiCss, 'ad-title-row', 'gap').map(normImportant)
  yes(allEq(titleDisplay, 'flex') && allEq(titleGap, '10px'),
    `★.ad-title-row 是 flex 且 gap 10（实得 ${titleDisplay.join(' / ') || '空'} / ${titleGap.join(' / ') || '空'}）`)

  const wrapFlex = allDeclValues(apiCss, 'ad-name-wrap', 'flex').map(normImportant)
  const wrapMin = allDeclValues(apiCss, 'ad-name-wrap', 'min-width').map(normImportant)
  yes(allEq(wrapFlex, '1 1 auto') && allEq(wrapMin, '0'),
    `★名称容器吃满标题行（实得 ${wrapFlex.join(' / ') || '空'} / ${wrapMin.join(' / ') || '空'}）`)
  const nameW = allDeclValues(apiCss, 'name-input', 'width').map(normImportant)
  const nameMaxW = allDeclValues(apiCss, 'name-input', 'max-width').map(normImportant)
  yes(allEq(nameW, '100%') && allEq(nameMaxW, 'none'),
    `★名称输入吃满（实得 ${nameW.join(' / ') || '空'} / ${nameMaxW.join(' / ') || '空'}）`)

  const nameFontSize = declValues(apiCss, 'font-size',
    (s) => s.includes('.name-input') && s.includes('.el-input__inner')).map(normImportant)
  const nameWeight = declValues(apiCss, 'font-weight',
    (s) => s.includes('.name-input') && s.includes('.el-input__inner')).map(normImportant)
  yes(allEq(nameFontSize, '16px') && allEq(nameWeight, '500'),
    `★名称 16px / 500 —— 层级靠字号，不靠加粗（实得 ${nameFontSize.join(' / ') || '空'} / ${nameWeight.join(' / ') || '空'}）`)
  const pathWeight = declValues(apiCss, 'font-weight',
    (s) => s.includes('.path-input--mono')).map(normImportant)
  yes(allEq(pathWeight, '500'), `★路径等宽 500，不再加粗（实得 ${pathWeight.join(' / ') || '空'}）`)

  /* theme.css 的 .el-input__wrapper 是 `!important` 边框；名称要静态无框，
     必须用同强度的覆盖，否则会悄悄退回普通输入框（实测被压过一次）。 */
  const nameShadow = declValues(apiCss, 'box-shadow',
    (s) => s.includes('.name-input') && s.includes('.el-input__wrapper')
      && !s.includes(':hover') && !s.includes('.is-focus'))
  yes(nameShadow.length > 0 && nameShadow.every((v) => /^none\s*!important$/.test(v.trim())),
    `★名称静态无边框且是 !important（实得 ${nameShadow.join(' / ') || '空'}）`)

  /* hover 的坑（实测三处，第三处终审才抓到）：
     ① 不排除 .is-disabled，只读项目里名称仍像可编辑；
     ② 不排除 .is-focus，hover 选择器比 .is-focus 多一个伪类、特异性更高，
        聚焦态会被压回 hover 的灰色边框；
     ③ EP 2.14.2 的 is-disabled 挂在**根元素 .el-input** 上，wrapper 上只有
        is-focus——排除写在 wrapper 级恒为真，守卫绿而缺陷在（终审实测
        只读项目 hover 仍高亮）。必须 `.${cls}:not(.is-disabled)` 写在根级。 */
  for (const cls of ['name-input', 'ad-desc-input']) {
    const hoverSels = allRules(stripCss(apiCss)).flatMap((r) => r.sels)
      .filter((s) => s.includes(cls) && s.includes(':hover'))
    yes(hoverSels.length > 0 && hoverSels.every((s) =>
        new RegExp(`^\\.${cls}:not\\(\\.is-disabled\\)`).test(s)
        && s.includes(':not(.is-focus)')),
      `★.${cls} 的 hover 在根级排除禁用、wrapper 级排除聚焦（实得 ${hoverSels.join(' / ') || '空'}）`)
  }
  /* hover 边框值本身也要钉：page-style 签名能抓 body 篡改，但那条只在
     登记选择器上；这里再给 card 一层，两处独立。 */
  const nameHoverShadow = declValues(apiCss, 'box-shadow',
    (s) => s.includes('name-input') && s.includes(':hover')).map(normImportant)
  yes(nameHoverShadow.length > 0
    && nameHoverShadow.every((v) => v.includes('--mp-color-border-strong')),
    `★名称 hover 用 border-strong（实得 ${nameHoverShadow.join(' / ') || '空'}）`)
  const nameFocus = declValues(apiCss, 'box-shadow',
    (s) => s.includes('name-input') && s.includes('.el-input__wrapper.is-focus')).map(normImportant)
  yes(nameFocus.length > 0 && nameFocus.every((v) => v.includes('--mp-color-primary')),
    `★名称聚焦用主色边框（实得 ${nameFocus.join(' / ') || '空'}）`)

  const addrDisplay = allDeclValues(apiCss, 'ad-addr-row', 'display').map(normImportant)
  const addrGap = allDeclValues(apiCss, 'ad-addr-row', 'gap').map(normImportant)
  yes(allEq(addrDisplay, 'flex') && allEq(addrGap, '8px'),
    `★地址行是 flex 且 gap 8（实得 ${addrDisplay.join(' / ') || '空'} / ${addrGap.join(' / ') || '空'}）`)
  const pathFlex = declValues(apiCss, 'flex',
    (s) => s.includes('ad-addr-row') && targetsClass(s, 'path-input')).map(normImportant)
  yes(allEq(pathFlex, '1 1 auto'), `★地址行里的 path 吃满（实得 ${pathFlex.join(' / ') || '空'}）`)

  const hdrAst = collectElements(templateRoot(API_DETAIL))
  const titleRows = hdrAst.filter(({ node }) => classOf(node).includes('ad-title-row'))
  const addrRows = hdrAst.filter(({ node }) => classOf(node).includes('ad-addr-row'))
  yes(titleRows.length === 1 && addrRows.length === 1,
    `★标题行 / 地址行各唯一（实得 ${titleRows.length} / ${addrRows.length}）`)
  if (titleRows.length === 1) {
    const kidClasses = childNodes(titleRows[0].node).filter((n: any) => n.type === 1).map((n: any) => classOf(n))
    const has = (cls: string) => kidClasses.some((c: string[]) => c.includes(cls))
    yes(has('ad-name-wrap') && has('ad-api-id') && has('ad-save-zone')
      && !has('method-select') && !has('path-input'),
      '★标题行只放名称 / #ID / 保存，方法与路径已移出（移回会压掉名称的主标题层级）')
  }
  if (addrRows.length === 1) {
    const kidClasses = childNodes(addrRows[0].node).filter((n: any) => n.type === 1).map((n: any) => classOf(n))
    const has = (cls: string) => kidClasses.some((c: string[]) => c.includes(cls))
    yes(has('method-select') && has('path-input'), '★地址行包含方法与路径')
  }
  const nameInputs = hdrAst.filter(({ node }) => classOf(node).includes('name-input'))
  yes(nameInputs.length === 1
    && nameInputs[0].ancestors.some((a: any) => classOf(a).includes('ad-name-wrap')),
    '★名称输入挂在 .ad-name-wrap 内（类名改名会让主标题样式变孤儿）')
  const rowIndex = (cls: string) => hdrAst.findIndex(({ node }) => classOf(node).includes(cls))
  yes(rowIndex('ad-title-row') >= 0
    && rowIndex('ad-addr-row') > rowIndex('ad-title-row')
    && rowIndex('ad-desc-row') > rowIndex('ad-addr-row'),
    '★模板顺序：标题行 → 地址行 → 描述行')
}

/* 2026-12-17 用户实测：数据银行操作弹窗 SQL 卡的工具栏图标间距 10/10/10/26/18px。
   成因：link 图标按钮 padding 2px（19×19），▶ 试运行是 small 默认 padding（35×24），
   `.cc-sep` 是空 span 只占 margin。统一成 24×24 并让分隔线可见。 */
console.log('\n== BankOpDialog 操作卡工具栏：图标按钮 24×24、分隔线可见 ==')
{
  const dlgCss = styleText('src/components/workbench/BankOpDialog.vue')
  for (const sel of [
    '.op-code-card :deep(.code-card__actions .cc-btn.el-button)',
    '.op-code-card :deep(.code-card__actions .cc-run.el-button)',
  ]) {
    yes(px(effectiveDecl(dlgCss, sel, 'width')) === 24
      && px(effectiveDecl(dlgCss, sel, 'height')) === 24
      && px(effectiveDecl(dlgCss, sel, 'padding')) === 0,
      `★纯图标按钮统一 24×24、padding 0（${sel}）`)
  }
  const sepSel = '.op-code-card :deep(.code-card__actions .cc-sep)'
  yes(px(effectiveDecl(dlgCss, sepSel, 'width')) === 1
    && px(effectiveDecl(dlgCss, sepSel, 'height')) === 14
    && px(effectiveDecl(dlgCss, sepSel, 'margin')) === 0,
    '★工具栏分隔线渲染成 1×14 竖线、不额外加 margin')
}

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails > 0) { console.log('有断言失败'); process.exit(1) }
console.log('全部通过')
