/**
 * 全站深色主题（项目 D）守卫。
 *
 * 仓库没有可视化回归链，能做的是「变量覆盖完整性 + WCAG 对比度算术」：
 *   - 浅色 token 的每一枚都必须有深色覆盖（漏一枚 = 某处保持浅色）；
 *   - 文字/背景组合按 WCAG 公式实算，而不是引用设计稿的数字；
 *   - 弹层走 Teleport，九类全局覆盖必须显式出现；
 *   - 首屏 dataset 必须早于 createApp。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/dark-theme.test.mts
 */
import { existsSync, readFileSync, readdirSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('..', import.meta.url))
let pass = 0
let fails = 0
function yes(cond: boolean, label: string) {
  if (cond) { pass++; console.log(`✓ ${label}`) }
  else { console.error(`✗ ${label}`); fails++ }
}
function readOr(rel: string): string {
  const p = `${root}${rel}`
  if (!existsSync(p)) { yes(false, `${rel} 不存在`); return '' }
  return readFileSync(p, 'utf8')
}

/* ---------- WCAG 对比度 ---------- */
function parseHex(raw: string): [number, number, number] | null {
  const m = raw.trim().match(/^#([0-9a-f]{6})$/i)
  if (!m) return null
  return [0, 2, 4].map((i) => parseInt(m[1].slice(i, i + 2), 16)) as [number, number, number]
}
function lin(c: number): number {
  const v = c / 255
  return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4
}
function luminance(rgb: [number, number, number]): number {
  return 0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])
}
function contrast(a: [number, number, number], b: [number, number, number]): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x)
  return (hi + 0.05) / (lo + 0.05)
}
function blockOf(src: string, selector: string): string {
  const start = src.indexOf(selector)
  if (start < 0) return ''
  const open = src.indexOf('{', start)
  let depth = 1
  for (let i = open + 1; i < src.length; i++) {
    if (src[i] === '{') depth++
    else if (src[i] === '}') { depth--; if (depth === 0) return src.slice(open + 1, i) }
  }
  return ''
}
function varsIn(block: string, prefix: string): Map<string, string> {
  const out = new Map<string, string>()
  for (const m of block.matchAll(new RegExp(`(${prefix}[\\w-]*)\\s*:\\s*([^;]+);`, 'g'))) out.set(m[1], m[2].trim())
  return out
}
/** 颜色/语义 token 的完整集合：--mp-color-* + --mp-chip-* + --mp-on-soft-*。
    chip 与 on-soft 不在 --mp-color- 前缀里，漏掉它们就等于允许某枚徽标保持浅色。 */
function semanticVars(block: string): Map<string, string> {
  const out = new Map<string, string>()
  for (const m of block.matchAll(/(--mp-(?:color|chip|on-soft)-[\w-]*)\s*:\s*([^;]+);/g)) out.set(m[1], m[2].trim())
  return out
}

/* ============ 1) 挂载与首屏时序 ============ */
console.log('\n== 1) main.ts 挂载 ==')
{
  const main = readOr('src/main.ts')
  const iTheme = main.indexOf("import './styles/theme.css'")
  const iDark = main.indexOf("import './styles/dark.css'")
  yes(iTheme >= 0, 'main.ts 引入 theme.css')
  yes(iDark > iTheme && iDark >= 0, '★dark.css 紧跟 theme.css（顺序决定同权重下的最终值）')
  const iSet = main.indexOf('document.documentElement.dataset.theme')
  const iCreate = main.indexOf('createApp(App)')
  yes(iSet >= 0 && iCreate >= 0 && iSet < iCreate, '★首屏 dataset 写入早于 createApp（避免浅色闪一帧）')
  yes(/from '\.\/stores\/codeTheme'|from '\.\/stores\/codeTheme\.ts'/.test(main),
    '首屏主题复用 codeTheme 的归一化函数（不写第二套解析）')
}

/* ============ 2) dark.css 变量覆盖完整性 ============ */
const theme = readOr('src/styles/theme.css')
const dark = readOr('src/styles/dark.css')
const rootBlock = blockOf(theme, ':root {')
const darkBlock = blockOf(dark, ':root[data-theme="dark"]')
{
  yes(!!darkBlock, 'dark.css 有 :root[data-theme="dark"] 块')
  yes(/color-scheme:\s*dark/.test(darkBlock), '深色块声明 color-scheme: dark（原生滚动条/控件跟随）')

  const lightVars = semanticVars(rootBlock)
  const darkVars = semanticVars(darkBlock)
  const missing = [...lightVars.keys()].filter((k) => !darkVars.has(k))
  yes(lightVars.size >= 25, `theme.css 解析到 ${lightVars.size} 个语义色 token（数量不足说明解析坏了）`)
  yes(missing.length === 0, `★每个浅色语义色 token 都有深色覆盖（漏：${missing.join(', ') || '无'}）`)

  for (const k of ['--el-color-primary', '--el-text-color-primary', '--el-text-color-regular',
    '--el-border-color', '--el-bg-color', '--el-bg-color-page', '--el-fill-color-blank', '--el-mask-color']) {
    yes(darkBlock.includes(`${k}:`), `${k} 在深色块里重映射`)
  }
}

/* ---------- 深色规则与浅底检测（§8/§9 共用；不写第二份实现） ---------- */
const darkRules = [...dark.matchAll(/(:root\[data-theme="dark"\][^{}]*)\{([^{}]*)\}/g)]
  .map((m) => ({ sel: m[1], decl: m[2] }))
function selHasClass(sel: string, cls: string): boolean {
  return new RegExp(`${cls.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}(?![\\w-])`).test(sel)
}
function declValue(decl: string, prop: RegExp): string | null {
  return decl.split(';').find((x) => prop.test(x)) ?? null
}
/** 浅色中性底：亮度 > 0.5 且三通道跨度 ≤ 40（纯白/灰白/蓝白）；
    高饱和的琥珀/金色/粉色装饰底不算。3 位缩写也要认（#fff 最常见）。 */
function isLightNeutralBg(decl: string): boolean {
  /* var(--token, #fff) 里的 fallback 不是实际渲染色：token 已定义且有深色层。
     不剥掉会把手写 fallback 当成浅底，逼出无意义的例外（实测 #f7f8fa/#eef0f3）。 */
  const effective = decl.replace(/var\([^)]*\)/g, '')
  for (const h of effective.match(/#(?:[0-9a-f]{3}|[0-9a-f]{6})\b/gi) ?? []) {
    const raw = h.length === 4 ? `#${h[1]}${h[1]}${h[2]}${h[2]}${h[3]}${h[3]}` : h
    const rgb = parseHex(raw)
    if (!rgb) continue
    if (luminance(rgb) > 0.5 && Math.max(...rgb) - Math.min(...rgb) <= 40) return true
  }
  return false
}
/** 深色块里真的有「非浅色」背景声明，才算覆盖了这枚浅底 */
function darkSurfaceCovers(cls: string): boolean {
  return darkRules.some(({ sel, decl }) => {
    if (!selHasClass(sel, cls)) return false
    const d = declValue(decl, /^\s*background(?:-color)?\s*:/)
    return !!d && !isLightNeutralBg(d)
  })
}
/** 深色块里真的重设了文字色 */
function darkInkCovers(cls: string): boolean {
  return darkRules.some(({ sel, decl }) => selHasClass(sel, cls) && !!declValue(decl, /(?<![-\w])color\s*:/))
}
/** 把样式表切成规则（展开 @media 等嵌套块，跳过 at-rule 外壳）。
    正则 `([^{}]+)\{([^{}]*)\}` 遇到嵌套块会错位：@media 的外壳会被当成
    选择器、内部规则丢失 —— 新写的浅底就躲进这个盲区。 */
function cssRules(css: string): { sel: string; decl: string }[] {
  const rules: { sel: string; decl: string }[] = []
  const stack: string[] = []
  let buf = ''
  for (const ch of css.replace(/\/\*[\s\S]*?\*\//g, '')) {
    if (ch === '{') { stack.push(buf.trim()); buf = '' }
    else if (ch === '}') {
      const decl = buf
      const sel = stack.pop() ?? ''
      buf = ''
      if (sel && !sel.startsWith('@')) rules.push({ sel, decl })
    } else buf += ch
  }
  return rules
}
function styleBlockOf(src: string): string {
  /* 一个 SFC 可能有多段 <style>（scoped + 全局）；只取最后一段会把前一段
     整块漏掉。全部拼接后再解析。 */
  return [...src.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)].map((m) => m[1]).join('\n')
}
function classesOf(selector: string): string[] {
  return [...selector.matchAll(/\.([a-zA-Z][\w-]*)/g)].map((m) => `.${m[1]}`)
}

/* ============ 3) 对比度实算 ============ */
{
  const darkVars = varsIn(darkBlock, '--mp-color-')
  const get = (k: string): [number, number, number] | null => {
    const raw = darkVars.get(k)
    return raw ? parseHex(raw.replace(/var\([^)]+\)/, '')) : null
  }
  const bgPage = get('--mp-color-bg-page')
  const bgCard = get('--mp-color-bg-card')
  const bgSoft = get('--mp-color-bg-soft')
  yes(!!bgPage && !!bgCard && !!bgSoft, '三个背景 token 都是可解析的十六进制（rgba 无法算对比度就该在这里红）')

  const cases: [string, string, number][] = [
    ['--mp-color-text-primary', '--mp-color-bg-page', 4.5],
    ['--mp-color-text-primary', '--mp-color-bg-card', 4.5],
    ['--mp-color-text-primary', '--mp-color-bg-soft', 4.5],
    ['--mp-color-text-regular', '--mp-color-bg-card', 4.5],
    ['--mp-color-text-regular', '--mp-color-bg-soft', 4.5],
    ['--mp-color-text-secondary', '--mp-color-bg-card', 4.5],
    ['--mp-color-text-secondary', '--mp-color-bg-soft', 4.5],
    ['--mp-color-primary', '--mp-color-bg-page', 4.5],
    ['--mp-color-primary', '--mp-color-bg-card', 4.5],
    /* placeholder 也承载信息（筛选项「全部」、空值「—」），按正文算 */
    ['--mp-color-text-placeholder', '--mp-color-bg-page', 4.5],
    ['--mp-color-text-placeholder', '--mp-color-bg-card', 4.5],
    ['--mp-color-text-placeholder', '--mp-color-bg-soft', 4.5],
  ]
  for (const [fgK, bgK, min] of cases) {
    const fg = get(fgK), bg = get(bgK)
    if (!fg || !bg) { yes(false, `${fgK} / ${bgK} 缺值`); continue }
    const r = contrast(fg, bg)
    yes(r >= min, `${fgK} 在 ${bgK} 上 ${r.toFixed(2)}:1 ≥ ${min}`)
  }

  /* rgba 语义底（danger-soft / primary-soft）不能直接被 parseHex 读取；
     impact 文字是 11px，必须按「实际叠加后的背景」实算。
     旧 danger #e06a6a 在 danger-soft 上 4.19、叠 primary-soft 后 3.35，
     会在这里红；#f0a3a3 分别是 6.82 / 5.46。 */
  type Layer = { rgb: [number, number, number]; alpha: number }
  function parseLayer(raw: string): Layer | null {
    const value = raw.trim()
    const varMatch = value.match(/^var\((--mp-color-[\w-]+)\)$/)
    if (varMatch) {
      const resolved = darkVars.get(varMatch[1])
      return resolved ? parseLayer(resolved) : null
    }
    const rgba = value.match(/^rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)(?:\s*,\s*([\d.]+))?\s*\)$/i)
    if (rgba) {
      return {
        rgb: [Number(rgba[1]), Number(rgba[2]), Number(rgba[3])],
        alpha: rgba[4] == null ? 1 : Number(rgba[4]),
      }
    }
    const rgb = parseHex(value)
    return rgb ? { rgb, alpha: 1 } : null
  }
  function over(top: Layer, bottom: [number, number, number]): [number, number, number] {
    return top.rgb.map((c, i) => Math.round(top.alpha * c + (1 - top.alpha) * bottom[i])) as [number, number, number]
  }
  function darkDeclOf(cls: string, prop: RegExp): string {
    for (const { sel, decl } of darkRules) {
      if (!selHasClass(sel, cls)) continue
      const found = declValue(decl, prop)
      if (found) return found.slice(found.indexOf(':') + 1).trim()
    }
    return ''
  }
  const primarySoft = parseLayer(darkVars.get('--mp-color-primary-soft') ?? '')
  const dangerSoft = parseLayer(darkVars.get('--mp-color-danger-soft') ?? '')
  const tscImpactBg = parseLayer(darkDeclOf('.tsc-impact', /^\s*background(?:-color)?\s*:/))
  // .tpd-* 随 TaskPlanDetail 浮层下线（2026-11-16），只保留任务卡内的 .tsc-impact。
  yes(!!bgCard && !!primarySoft && !!dangerSoft && !!tscImpactBg,
    '对比度背景层可解析（card / primary-soft / danger-soft / impact 底）')
  if (bgCard && primarySoft && dangerSoft && tscImpactBg) {
    const focusedCard = over(primarySoft, bgCard)
    const backgrounds: [string, string, [number, number, number]][] = [
      ['tsc-impact', '.tsc-impact-title', over(tscImpactBg, bgCard)],
      ['tsc-impact+primary-soft', '.tsc-impact-title', over(tscImpactBg, focusedCard)],
    ]
    for (const [label, cls, bg] of backgrounds) {
      const raw = darkDeclOf(cls, /(?<![-\w])color\s*:/)
      const layer = parseLayer(raw)
      if (!layer) { yes(false, `${label} 文字色不可解析：${raw || '缺规则'}`); continue }
      const r = contrast(over(layer, bg), bg)
      yes(r >= 4.5, `${label} ${raw} 实算 ${r.toFixed(2)}:1 ≥ 4.5`)
    }
  }
  /* 补充信息区（.tsc-clarify）在浅色主题里是「浅黄底 + 深棕字」。
     深色只换底色不换字色，label / 说明 / 阻塞提示会掉到 1.7~3.2:1
     （2026-11-16 用户实测「黄色字体完全看不清」）。按实际叠加后的
     warning 底逐条实算。 */
  const tscClarifyBg = parseLayer(darkDeclOf('.tsc-clarify', /^\s*background(?:-color)?\s*:/))
  yes(!!tscClarifyBg, 'tsc-clarify 背景层可解析')
  /* 选择器必须「以目标串结尾」而不是「包含」：子串匹配会让
     `.tsc-clarify-field small` 误命中后面的 `small.tsc-clarify-blocked`
     规则（删掉 generic 规则仍绿，实测踩过）。 */
  function darkRuleExact(suffix: string, prop: RegExp): string {
    for (const { sel, decl } of darkRules) {
      for (const part of sel.split(',')) {
        if (!part.trim().endsWith(suffix)) continue
        const found = declValue(decl, prop)
        if (found) return found.slice(found.indexOf(':') + 1).trim()
      }
    }
    return ''
  }
  if (bgCard && tscClarifyBg) {
    const clarifyBg = over(tscClarifyBg, bgCard)
    /* 标签用「实际被断言的选择器」，不要用祖先类冒充：
       若规则被改到父级，这里的精确匹配会失配而变红。 */
    for (const cls of [
      '.tsc-clarify-label',
      '.tsc-clarify-field small',
      '.tsc-clarify-field em',
      '.tsc-clarify-field small.tsc-clarify-blocked',
    ]) {
      const raw = darkRuleExact(cls, /(?<![-\w])color\s*:/)
      const layer = parseLayer(raw)
      if (!layer) { yes(false, `tsc-clarify 文字色不可解析：${cls} ${raw || '缺规则'}`); continue }
      const r = contrast(over(layer, clarifyBg), clarifyBg)
      yes(r >= 4.5, `tsc-clarify ${cls} ${raw} 实算 ${r.toFixed(2)}:1 ≥ 4.5`)
    }
  }
  /* 只读 SQL 预填块（.tsc-prefill）底色本来就是 bg-soft token，但字色
     仍是浅色档 #3e4c63 / #8a97aa / #5b6a82 / #166534 / #b45309。 */
  if (bgSoft) {
    for (const cls of ['.tsc-prefill-ds', '.tsc-prefill-type', '.tsc-prefill-sql-label', '.tsc-prefill-ok', '.tsc-prefill-pending']) {
      const raw = darkDeclOf(cls, /(?<![-\w])color\s*:/)
      const layer = parseLayer(raw)
      if (!layer) { yes(false, `tsc-prefill 文字色不可解析：${cls} ${raw || '缺规则'}`); continue }
      const r = contrast(over(layer, bgSoft), bgSoft)
      yes(r >= 4.5, `tsc-prefill ${cls} ${raw} 实算 ${r.toFixed(2)}:1 ≥ 4.5`)
    }
  }
}

/* ============ 4) 弹层与组件覆盖 ============ */
console.log('\n== 4) 弹层与组件覆盖 ==')
{
  const selectors = [
    '.el-dialog', '.el-drawer', '.el-message', '.el-message-box', '.el-notification',
    '.el-dropdown-menu', '.el-select-dropdown', '.el-tooltip__popper', '.el-popper',
    '.el-table', '.el-input__wrapper', '.el-button--primary', '.el-pagination',
    '.el-tabs__item', '.el-card', '.el-empty',
  ]
  for (const sel of selectors) {
    const esc = sel.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
    yes(new RegExp(`:root\\[data-theme="dark"\\][^{]*${esc}`).test(dark),
      `${sel} 有深色覆盖（挂 body 的 Teleport 不会继承页面样式）`)
  }
  /* 空态插图：EL 默认 9 档浅灰渐变（#fcfcfd → #d5d7de）在深色下像一块白砖
     （2026-11-25 用户实测「很炸裂」）。必须在 .el-empty 上覆盖全部 fill 变量，
     并把最亮一档压到卡片底附近：浅色主题里它相对 #fbfaf6 也只有 ~1.4:1，
     深色同量级才不刺眼；上限 2:1 同时挡住「改回近白」。 */
  const emptyBlock = blockOf(dark, ':root[data-theme="dark"] .el-empty {')
  const emptyFills = varsIn(emptyBlock, '--el-empty-fill-color-')
  yes(emptyFills.size === 10, `★深色空态插图覆盖 10 档 fill 变量（实际 ${emptyFills.size}）`)
  const card = parseHex(varsIn(darkBlock, '--mp-color-').get('--mp-color-bg-card') ?? '')
  const brightest = parseHex(emptyFills.get('--el-empty-fill-color-9') ?? '')
  if (card && brightest) {
    const r = contrast(brightest, card)
    yes(r <= 2, `★深色空态插图最亮一档对卡片底 ${r.toFixed(2)}:1 ≤ 2（不刺眼）`)
    yes(r >= 1.15, `深色空态插图仍可见（${r.toFixed(2)}:1 ≥ 1.15）`)
  } else {
    yes(false, '深色空态插图颜色可解析（前置，解析失败会让上两条静默跳过）')
  }
  /* 抽屉分隔线不得用 border（2026-11-17 用户实测：切深/浅主题时整页抖一下）。
     EP 的 .el-drawer 自带 `transition: all .3s`；深色规则里新增 1px
     border-left 时，Chromium 把 border-left-width 从 medium(3px) 补间到 1px，
     边框参与布局 → 抽屉正文先缩 3px 再回 1px（实测 clientWidth 600→597→
     598→599）。inset box-shadow 不参与布局，动画期间宽度恒定。
     选择器带 ` {` 精确匹配根规则，避免误取到 .el-drawer__header 块。 */
  const drawerBlock = blockOf(dark, ':root[data-theme="dark"] .el-drawer {')
  yes(!!drawerBlock, '深色 .el-drawer 覆盖块可读取（前置，空块会让下一条否定断言永真）')
  yes(
    !/(?:^|[;{\s])border(?:-(?:left|right|top|bottom))?(?:-width)?\s*:/.test(drawerBlock),
    '★深色 .el-drawer 不用 border 做分隔（EP 的 transition:all 会从 medium 3px 补间，切主题时抽屉宽度抖 3px）',
  )
  yes(/inset 1px 0 0/.test(drawerBlock),
    '深色抽屉分隔线走 inset box-shadow（不参与布局，切主题零位移）')

  /* 主按钮反色：亮蓝底 + 白字只有 ~2.2:1 */
  const btnBlock = blockOf(dark, ':root[data-theme="dark"] .el-button--primary')
  yes(!!btnBlock, '深色主按钮有覆盖块（空块会让下一条否定断言永真）')
  yes(!/background(-color)?:\s*var\(--mp-color-primary\)/.test(btnBlock),
    '★深色主按钮不用 var(--mp-color-primary) 当底色（白字对比度不足）')

  /* 反色主按钮的「纸字」不能漏进 link/plain/text 变体：
     dark 的 :root[data-theme="dark"] .el-button--primary 特异性 (0,3,0)
     高于 EP 的 .el-button--primary.is-link (0,2,0)，不显式覆盖就会拿到
     --mp-color-bg-page —— 深色下与卡片底同色，按钮等于隐形。
     （2026-11-07 用户实测：系统设置「编辑」看不见，只剩警告/危险色。） */
  const variantBlock = blockOf(dark, ':root[data-theme="dark"] .el-button--primary.is-plain')
  yes(!!variantBlock, '深色主按钮变体覆盖块存在（前置，空块会让否定断言永真）')
  for (const v of ['is-link', 'is-text', 'is-plain']) {
    yes(
      new RegExp(`:root\\[data-theme="dark"\\] \\.el-button--primary\\.${v}\\b`).test(dark),
      `深色 .el-button--primary.${v} 有显式覆盖（否则继承反色纸字，深色下隐形）`,
    )
  }
  yes(/--el-button-text-color:\s*var\(--mp-color-primary\)/.test(variantBlock),
    '变体文字回到主色（不是 --mp-color-bg-page）')
  yes(/--el-button-hover-link-text-color:\s*var\(--mp-color-primary-hover\)/.test(variantBlock),
    '链接变体 hover 用 primary-hover（EP 的 link hover 只认这个变量）')
}

/* ============ 5) 列表页骨架 / 实心主色控件 / 壳层字面量 ============ */
console.log('\n== 5) 列表页与壳层覆盖 ==')
{
  /* .mp-query 是 theme.css 里唯一写死近白底的骨架块（#fcfdfe） */
  yes(/:root\[data-theme="dark"\] \.mp-query\s*\{/.test(dark),
    '★.mp-query 有深色规则（theme.css 写死 #fcfdfe）')
  /* 其余骨架类消费 --mp-*：一旦有人改回字面量，这里就红 */
  for (const cls of ['.mp-page', '.mp-head', '.mp-bar', '.mp-pager']) {
    const b = blockOf(theme, `${cls} {`)
    yes(!!b, `theme.css 有 ${cls} 块`)
    yes(!/#(?:fff|ffffff|f8fafc|f1f5f9|fcfdfe)\b/i.test(b),
      `${cls} 不写死浅色底（消费 --mp-* 变量）`)
  }

  /* 实心主色控件：背景不能用亮蓝 token，否则白字 <3:1；
     石墨图纸起改为与主按钮同款的反色墨面（var(--mp-color-text-primary)）。 */
  const radioSel = ':root[data-theme="dark"] .el-radio-button.is-active .el-radio-button__inner,'
  const radioBlock = blockOf(dark, radioSel)
  yes(!!radioBlock, '深色选中态分段选择器有覆盖块')
  yes(/background-color:\s*var\(--mp-color-text-primary\)/i.test(radioBlock),
    '★选中态分段选择器用反色墨面（var(--mp-color-text-primary)），不是亮蓝实心底')
  yes(!radioBlock.includes('var(--mp-color-primary)'),
    '★实心主色控件不把亮蓝文字 token 当底色')

  /* AppShell 三处浅色字面量的深色兜底 */
  yes(dark.includes('.proj-box:hover'), 'AppShell 项目卡 hover 边框有深色覆盖')
  yes(/\.proj-vis\s*\{\s*color:\s*#56d364/i.test(dark),
    'AppShell 可见性胶囊深绿字提亮（浅色 #15803d 在深底 3.8:1）')
  yes(dark.includes('.user-avatar'), 'AppShell 头像描边有深色覆盖')
  /* 禁用态：WCAG 豁免 4.5，但低于 3 就等于"看不见" */
  const elTextVars = varsIn(darkBlock, '--el-text-color-')
  const bgCard = parseHex((varsIn(darkBlock, '--mp-color-').get('--mp-color-bg-card') || '').trim())
  const disabled = parseHex(elTextVars.get('--el-text-color-disabled') || '')
  yes(!!disabled && !!bgCard, '禁用文字色可解析为十六进制')
  if (disabled && bgCard) {
    const r = contrast(disabled, bgCard)
    yes(r >= 3, `禁用文字在卡片底上 ${r.toFixed(2)}:1 ≥ 3（可见但明确不可用）`)
  }
}

/* ============ 6) 设置页 / 个人中心外壳 ============ */
console.log('\n== 6) 设置页与个人中心 ==')
{
  /* 这两类是设置页与个人中心共用的外壳；实测消费变量，不需要深色选择器。
     守卫的是「不要为了深色又写回浅色字面量」。 */
  for (const cls of ['.set-page', '.ss-actions']) {
    const b = blockOf(theme, `${cls} {`)
    yes(!!b, `theme.css 有 ${cls} 块`)
    yes(/var\(--mp-/.test(b), `${cls} 消费 --mp-* 变量`)
    yes(!/#(?:fff|ffffff|f8fafc|f1f5f9|fcfdfe)\b/i.test(b), `${cls} 不写死浅色底`)
  }
  /* 设置页子 Tab 的 .ss-card 深色下透明（由 .set-page 提供卡片底），本地不得写白底。
     改密并入个人资料后 PersonalCenterView 不再挂卡片，副本留在两个子 Tab 里。 */
  for (const rel of [
    'src/components/preferences/ProfileTab.vue',
    'src/components/preferences/ThemePreferenceTab.vue',
  ]) {
    const card = blockOf(readOr(rel), '.ss-card {')
    yes(!!card, `${rel} 有本地 .ss-card 覆盖块`)
    yes(/background:\s*transparent/.test(card), `${rel} 的 .ss-card 深色下透出外层卡片底`)
  }
}

/* ============ 7) 双用途徽标：文字色 vs 实心底 ============ */
console.log('\n== 7) 徽标实心底 ==')
{
  const darkVars = varsIn(darkBlock, '--mp-chip-')
  const solids = [...darkVars.keys()].filter((k) => k.endsWith('-solid'))
  yes(solids.length === 15, `深色实心徽标底 ${solids.length}/15 枚（含 5 协议徽标；缺一枚 = 某白字低于 4.5）`)
  for (const k of solids) {
    const rgb = parseHex(darkVars.get(k) || '')
    if (!rgb) { yes(false, `${k} 不是可解析的十六进制`); continue }
    const r = contrast(rgb, [255, 255, 255])
    yes(r >= 4.5, `${k} 白字 ${r.toFixed(2)}:1 ≥ 4.5`)
  }
  /* 实心底必须走 -solid：chip 本身在深色下是亮色文字 token */
  const offenders: string[] = []
  const walk = (rel: string): void => {
    for (const ent of readdirSync(`${root}${rel}`, { withFileTypes: true })) {
      const p = `${rel}${ent.name}`
      if (ent.isDirectory()) walk(`${p}/`)
      else if (/\.(vue|css)$/.test(ent.name)) {
        const src = readFileSync(`${root}${p}`, 'utf8')
        if (/background(?:-color)?\s*:\s*var\(--mp-chip-[a-z]+\)/.test(src)) offenders.push(p)
      }
    }
  }
  walk('src/')
  yes(offenders.length === 0,
    `★实心徽标底统一取 -solid（仍是裸 chip 的文件：${offenders.join(', ') || '无'}）`)
}

/* ============ 8) 全站硬编码浅色面 ============ */
console.log('\n== 8) 全站硬编码浅色面 ==')
{
  /* 2026-11-16：旧三段感应条已换成文档流把手（.mp-pane-handle），
     线的灰色与强调色都走主题 token，不需要深色专用覆盖。 */
  yes(darkBlock.includes('--el-color-error-light-9'),
    '★EP alert--error 走 error 命名空间，补 light-9（否则出厂 #fef0f0 在深色下是白块）')

  /* 旧版是「手写正则颜色表 + 手写文件清单」：`#f0f9eb / #fafbfc / #f9f9f9 /
     #fef2f2` 都不在表里，工作台"浅色面清零"因此恒真（2026-11-06 复核实测）。
     现在改成全仓扫描：任何 .vue 样式块里的浅色中性底，都要在 dark.css 里
     有同名类的非浅色背景规则。例外只按类名（语义身份）列，不按色值列 ——
     色值表会漂，类名不会。 */
  const DARK_BG_EXEMPT = new Map<string, string>([
    ['.tp-swatch-light', '主题预览色板本身就要展示浅色主题'],
    ['.tp-swatch-dark', '主题预览色板本身就要展示深色主题'],
    ['.cfg-dot', '状态圆点：语义色（启用/禁用），不是承载文字的面'],
    ['.pa-dot', '同上'],
  ])
  /* 选择器里没有类名的块无法按类名映射到深色规则；这里的已知项由 §9 的
     显式断言兜住（.tsc pre）。新增无类名浅底必须显式登记，否则红。 */
  const CLASSLESS_OK = new Set(['src/components/assistant/TaskStepCard.vue|pre'])

  const walkVue = (rel: string): string[] => {
    const out: string[] = []
    for (const ent of readdirSync(`${root}${rel}`, { withFileTypes: true })) {
      const p = `${rel}${ent.name}`
      if (ent.isDirectory()) out.push(...walkVue(`${p}/`))
      else if (ent.name.endsWith('.vue')) out.push(p)
    }
    return out
  }
  const lightBlocks: { file: string; sel: string }[] = []
  const uncovered: string[] = []
  for (const f of walkVue('src/')) {
    const style = styleBlockOf(readFileSync(`${root}${f}`, 'utf8'))
    if (!style) continue
    for (const { sel, decl } of cssRules(style)) {
      const bg = declValue(decl, /^\s*background(?:-color)?\s*:/)
      if (!bg || !isLightNeutralBg(bg)) continue
      lightBlocks.push({ file: f, sel })
      const classes = classesOf(sel)
      if (classes.some((c) => DARK_BG_EXEMPT.has(c))) continue
      if (!classes.length) {
        if (!CLASSLESS_OK.has(`${f}|${sel}`)) uncovered.push(`${f} ${sel}（无类名且未登记）`)
        continue
      }
      for (const cls of classes) {
        if (!darkSurfaceCovers(cls)) uncovered.push(`${f} ${sel} → ${cls}`)
      }
    }
  }
  /* 阈值只用来防解析退化为空集。2026-11-07 助手面板由写死 #fff 改为
     token 表面后，浅底块从 34 降到 17；阈值随之下调到 12（仍能拦住空集/
     解析退化，留 5 块正常重构余量）。新增浅底必须带深色覆盖，不靠数字兜。 */
  yes(lightBlocks.length >= 12,
    `全仓解析到 ${lightBlocks.length} 个浅底样式块（数量不足说明解析坏了）`)
  yes(uncovered.length === 0,
    `★全仓浅底都有深色覆盖（漏：${uncovered.slice(0, 8).join(' | ') || '无'}）`)

  /* 自证：检测器必须认出复核时实际漏掉的四种颜色，且不冤枉深底/高饱和色 */
  const mustCatch = ['#f0f9eb', '#fafbfc', '#f9f9f9', '#fef2f2', '#ecf3ff', '#fff']
  const mustPass = ['#1e1e1e', '#2563eb', '#f0a0a0', '#2a2a2a']
  yes(mustCatch.every((c) => isLightNeutralBg(`background: ${c}`)),
    `浅底检测器命中 ${mustCatch.join('/')}`)
  yes(!mustPass.some((c) => isLightNeutralBg(`background: ${c}`)),
    `浅底检测器不冤枉 ${mustPass.join('/')}`)
}

/* ============ 8b) 代码面板字面量墨色 / 底色 ============ */
console.log('\n== 8b) 代码面板字面量 ==')
{
  /* 项目 B 的约定：代码面板内颜色一律取 --code-*。复核发现浅色主题下还残留
     一批深色时代的字面量（#e8e8e8 字、#fff hover、#1a1a1a 输入框底），
     在默认浅色主题里要么不可读、要么是一块深色孤岛。这里按亮度机械判定：
       - 近白墨色（亮度 > 0.6）出现在文字/描边属性 → 浅色底上不可读
       - 近黑背景（亮度 < 0.16）→ 深色孤岛
     例外只按选择器身份列（状态徽标底色是行内高饱和色；主题色板要展示两套）。 */
  const INK_PROP = /^\s*(?:color|border(?:-(?:top|right|bottom|left))?-color|--el-button-hover-link-text-color|--el-button-active-color|--el-button-text-color|--el-text-color-primary|--el-input-placeholder-color|--el-text-color-placeholder)\s*:/i
  const BG_PROP = /^\s*background(?:-color)?\s*:/i
  const INK_EXEMPT = /\.(?:th|sr)-status\b/   // 白字配 statusColor() 行内高饱和底
  const BG_EXEMPT = /\.tp-swatch-(?:light|dark)\b/  // 主题预览必须展示两套色板
  const expandHex = (h: string): string =>
    h.length === 4 ? `#${h[1]}${h[1]}${h[2]}${h[2]}${h[3]}${h[3]}` : h
  const hexLum = (h: string): number | null => {
    const rgb = parseHex(expandHex(h))
    return rgb ? luminance(rgb) : null
  }
  const flat = (s: string): string => s.replace(/\s+/g, ' ').trim()

  const walkCodeFiles = (rel: string): string[] => {
    const out: string[] = []
    for (const ent of readdirSync(`${root}${rel}`, { withFileTypes: true })) {
      const p = `${rel}${ent.name}`
      if (ent.isDirectory()) out.push(...walkCodeFiles(`${p}/`))
      else if (ent.name.endsWith('.vue')) out.push(p)
    }
    return out
  }
  const inkHits: string[] = []
  const bgHits: string[] = []
  let codeDecls = 0
  /* 代码面板上下文：类名前缀是代码组件命名空间，或该规则本身消费 --code-*。
     不按"文件里出现过 --code-"整文件放行 —— 同一文件可能既有站点 UI
     又有代码面板，整文件放行会误伤前者。 */
  const CODE_CTX = /\.(?:jt-|ee-|op-|trc-|ad-steps-|snip-|cc-|cex-|code-|preview-|markdown-body)\b/
  const scan = (file: string, style: string, selectorAllow?: RegExp): void => {
    for (const { sel, decl } of cssRules(style)) {
      if (selectorAllow && !selectorAllow.test(sel)) continue
      if (!selectorAllow && !CODE_CTX.test(sel) && !decl.includes('var(--code-')) continue
      for (const d of decl.split(';')) {
        if (INK_PROP.test(d)) {
          codeDecls++
          for (const h of d.match(/#(?:[0-9a-f]{3}|[0-9a-f]{6})\b/gi) ?? []) {
            const l = hexLum(h)
            if (l !== null && l > 0.6 && !INK_EXEMPT.test(sel)) inkHits.push(`${file} ${flat(sel)} ${h}`)
          }
        }
        if (BG_PROP.test(d)) {
          codeDecls++
          for (const h of d.match(/#(?:[0-9a-f]{3}|[0-9a-f]{6})\b/gi) ?? []) {
            const l = hexLum(h)
            if (l !== null && l < 0.16 && !BG_EXEMPT.test(sel)) bgHits.push(`${file} ${flat(sel)} ${h}`)
          }
        }
      }
    }
  }
  for (const f of walkCodeFiles('src/')) {
    const src = readFileSync(`${root}${f}`, 'utf8')
    if (!src.includes('var(--code-')) continue
    scan(f, styleBlockOf(src))
  }
  /* theme.css 的代码面板段落混在全局样式里：只按选择器身份扫，避免把
     "主按钮白字 + 饱和底"这类合法组合误判成代码面板问题。 */
  scan('src/styles/theme.css', theme,
    /\.(?:ee-code-action|wrap-glyph|snip-menu-dark|ee-dark-popper)\b/)
  yes(codeDecls >= 60, `代码面板共扫描 ${codeDecls} 条颜色声明（数量不足说明文件筛选坏了）`)
  yes(inkHits.length === 0, `★代码面板不得再写近白墨色字面量（违规：${inkHits.slice(0, 40).join(' | ') || '无'}）`)
  yes(bgHits.length === 0, `★代码面板不得再写近黑底字面量（违规：${bgHits.slice(0, 6).join(' | ') || '无'}）`)
}

/* ============ 9) 助手停靠栏 / 登录页 / 图标 ============ */
console.log('\n== 9) 助手栏与登录页 ==')
{
  /* 指定 emoji 集合：图标一律走 Element Plus 图标，不得出现在模板与文案里 */
  const EMOJI = /[\u{1F4C4}\u{1F4AC}\u{2728}\u{1F5BC}\u{1F4CB}\u{1F550}\u{1F4AD}]/u
  /* 自证：正则必须能命中指定字符，且不误伤排版符号（否则下面的扫描是空转） */
  yes(EMOJI.test('📄💬✨🖼📋🕐💭'), 'emoji 守卫自检：正则命中全部 7 个指定字符')
  yes(!EMOJI.test('★ ✓ ⚠ ✦'), 'emoji 守卫不误伤排版符号 ★ ✓ ⚠ ✦')

  const templateOf = (src: string): string => {
    const start = src.indexOf('<template>')
    const end = src.lastIndexOf('</template>')
    return start >= 0 && end > start ? src.slice(start + '<template>'.length, end) : ''
  }
  const emojiHits: string[] = []
  const walkTemplates = (rel: string): void => {
    for (const ent of readdirSync(`${root}${rel}`, { withFileTypes: true })) {
      const p = `${rel}${ent.name}`
      if (ent.isDirectory()) walkTemplates(`${p}/`)
      else if (ent.name.endsWith('.vue') && EMOJI.test(templateOf(readFileSync(`${root}${p}`, 'utf8')))) {
        emojiHits.push(p)
      }
    }
  }
  walkTemplates('src/')
  const walkLocales = (rel: string): void => {
    for (const ent of readdirSync(`${root}${rel}`, { withFileTypes: true })) {
      const p = `${rel}${ent.name}`
      if (ent.isDirectory()) walkLocales(`${p}/`)
      else if (ent.name.endsWith('.ts') && EMOJI.test(readFileSync(`${root}${p}`, 'utf8'))) emojiHits.push(p)
    }
  }
  walkLocales('src/locales/')
  yes(emojiHits.length === 0, `★模板/文案无指定 emoji（命中：${emojiHits.join(', ') || '无'}）`)

  /* 浅底覆盖：从组件样式里机械地找出「浅色中性底」的每个类，
     要求 dark.css 的 :root[data-theme="dark"] 选择器里出现同名类。
     不手写清单——组件新增一枚浅底，守卫自动要求深色覆盖。 */
  const SURFACE_FILES = [
    'src/components/assistant/AiAssistantDock.vue',
    'src/components/assistant/AssistantMessage.vue',
    'src/components/assistant/TaskStepCard.vue',
    'src/views/LoginView.vue',
  ]
  const uncovered: string[] = []
  let lightBlocks = 0
  for (const f of SURFACE_FILES) {
    const style = styleBlockOf(readFileSync(`${root}${f}`, 'utf8'))
    yes(!!style, `${f} 有样式块（解析失败会让下一条否定断言永真）`)
    for (const { sel, decl } of cssRules(style)) {
      const bgDecl = declValue(decl, /^\s*background(?:-color)?\s*:/)
      if (!bgDecl || !isLightNeutralBg(bgDecl)) continue
      lightBlocks++
      for (const cls of classesOf(sel)) {
        if (!darkSurfaceCovers(cls)) uncovered.push(`${f} ${sel} → ${cls}`)
      }
    }
  }
  yes(lightBlocks >= 10, `四个面共解析到 ${lightBlocks} 个浅底样式块（数量不足说明解析坏了）`)
  yes(uncovered.length === 0, `★浅底样式块都有深色覆盖（漏：${uncovered.join(' | ') || '无'}）`)

  /* 无类名的 pre 块（TaskStepCard 的代码预览）与登录表单墨色文字：
     这几条是「选择器里没有类」或「白卡内的墨色字」，机械规则抓不到，显式钉住。 */
  yes(/:root\[data-theme="dark"\] \.tsc pre\s*\{/.test(dark), '任务卡代码预览 pre 有深色底')
  const loginInk = ['.form-title', '.form-subtitle', '.input-label', '.forgot-link', '.apply-link', '.form-footer']
  for (const cls of loginInk) {
    yes(darkInkCovers(cls), `登录卡墨色字 ${cls} 有深色覆盖（白卡内墨色字在深底不可读）`)
  }
  yes(/:root\[data-theme="dark"\] \.login-right \.el-input__wrapper\s*\{/.test(dark),
    '登录输入框描边有深色覆盖（本地 !important 浅灰边会压过全局）')
}

/* ============ 10) 深色语义 tag 文字色 ============ */
{
  /* 容器中性化（bg-soft + 发丝边）只去掉彩色底块的噪声，状态语义
     （2xx/5xx、启用/停用、成功/失败）必须保留 —— 浅色主题下 tag 文字
     本来就是绿的/红的，深色全压成同一个灰等于删语义。
     对比度按 tag 实际底色 --mp-color-bg-soft 计算。 */
  const vars = semanticVars(darkBlock)
  const bg = parseHex(vars.get('--mp-color-bg-soft') || '')
  yes(!!bg, `取得到深色 --mp-color-bg-soft（${vars.get('--mp-color-bg-soft') || '空'}）`)
  const TAG_MAP: Array<[string, string]> = [
    ['success', '--mp-color-success'],
    ['warning', '--mp-color-warning'],
    ['danger', '--mp-color-danger'],
    ['info', '--mp-on-soft-info'],
  ]
  for (const [type, token] of TAG_MAP) {
    const sel = `:root[data-theme="dark"] .el-tag.el-tag--${type}`
    const rule = darkRules.find((r) => r.sel.trim() === sel)
    const tokenRe = new RegExp(`color:\\s*var\\(${token.replace(/[()]/g, '\\$&')}\\)`)
    yes(!!rule && tokenRe.test(rule.decl),
      `深色 .el-tag--${type} 文字色用 ${token}（切不出=被中性化规则吞掉，必须红）`)
    const hex = parseHex(vars.get(token) || '')
    yes(!!hex, `取得到深色 ${token}（下面那条对比度才有意义）`)
    if (bg && hex) {
      const ratio = contrast(hex, bg)
      yes(ratio >= 4.5, `深色 tag ${type} 配 bg-soft = ${ratio.toFixed(2)}:1（≥4.5:1）`)
    }
  }
}

console.log(`\n${pass} 条通过 / ${fails} 条失败`)
process.exit(fails === 0 ? 0 : 1)
