/**
 * 代码区主题 store 的行为断言 + 源码形状检查。
 *
 * 跑法：
 *   cd frontend && node --experimental-strip-types scripts/code-theme-store.test.mts
 *
 * ⚠️ 行为断言只测 normalizeStoredTheme（纯函数）；store 本体依赖 Pinia 运行时，
 *    无法在 node 里 activate，那部分只能是源码形状断言。
 */
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import {
  CODE_THEME_DATASET_ATTR,
  CODE_THEME_STORAGE_KEY,
  normalizeStoredTheme,
} from '../src/stores/codeTheme.ts'

let pass = 0
let fails = 0
function yes(cond: boolean, label: string) {
  if (cond) { pass++; console.log(`✓ ${label}`) }
  else { console.error(`✗ ${label}`); fails++ }
}

/* ============ 1) normalizeStoredTheme：只认精确 'dark'，其余回落 light ============ */
{
  yes(normalizeStoredTheme('dark') === 'dark', "存过 'dark' → dark")
  yes(normalizeStoredTheme('light') === 'light', "存过 'light' → light")
  yes(normalizeStoredTheme(null) === 'light', '从未存过（null）→ light')
  yes(normalizeStoredTheme('') === 'light', '空串 → light')
  yes(normalizeStoredTheme('DARK') === 'light', '大小写不精确（DARK）→ light（不猜意图）')
  yes(normalizeStoredTheme('system') === 'light', "非法值 'system' → light（当前只支持手动二档）")
  yes(normalizeStoredTheme(undefined) === 'light', 'undefined → light')
}

/* ============ 2) 常量 ============ */
{
  yes(CODE_THEME_STORAGE_KEY === 'mp.codeTheme', 'storage key 固定 mp.codeTheme')
  yes(CODE_THEME_DATASET_ATTR === 'theme', 'dataset 属性名固定 theme（→ <html data-theme>）')
}

/* ============ 3) store 源码形状 ============ */
const root = fileURLToPath(new URL('..', import.meta.url))
const raw = readFileSync(`${root}src/stores/codeTheme.ts`, 'utf8')

function codeOnly(src: string): string {
  // 顺序有讲究：先去 HTML 注释、再把「整行 //」清空，最后才扫块注释。
  // 反例（本仓真实存在）：某行 // 注释正文里写了「/*」两个字符，若先跑
  // /\/\*[\s\S]*?\*\// 会从这行一路吞到几十行后真正的「*/」，把中间
  // 一大段真代码删掉 —— 之后「不得出现 X」类断言就会恒真（实测吞过
  // TemplateEditor 中 theme: monacoThemeId(...) 这一行）。
  const noHtml = src.replace(/<!--[\s\S]*?-->/g, '')
  const noLine = noHtml.split('\n').map((l) => (/^[ \t]*\/\//.test(l) ? '' : l)).join('\n')
  return noLine.replace(/\/\*[\s\S]*?\*\//g, '')
}
const src = codeOnly(raw)

const datasetWrites = (src.match(/document\.documentElement\.dataset\.theme\s*=/g) || []).length
yes(datasetWrites >= 2,
  `★dataset 写入 ≥2 处（启动一次 + watch 一次；实测 ${datasetWrites}）—— 少一处就有 FOUC 或切换后不生效`)
yes(!/dataset\.codeTheme/.test(src),
  '★不得使用 data-code-theme 命名（spec §7.3 固定 <html data-theme>）')
yes(/defineStore\(\s*'codeTheme'/.test(src), "store id 为 'codeTheme'")
yes(/export const useCodeThemeStore\s*=\s*defineStore/.test(src), '导出 useCodeThemeStore')
yes(/theme\.value === v\)\s*return/.test(src), 'setTheme 同值 no-op（避免无意义写盘与重绘）')

/* Monaco 是组件内动态 import，仓库里没有 window.monaco 全局。
   store 若静态 import monaco，首屏 bundle 多 ~3MB —— 这条就是防回退。 */
yes(!/from ['"]monaco-editor/.test(src),
  '★store 不得静态 import monaco（首屏 bundle 会多 3MB；同步交给组件）')

/* localStorage 读失败（隐私模式）必须回落 light，不能抛。 */
yes(/try\s*\{[\s\S]{0,200}localStorage\.getItem/.test(src),
  'localStorage 读取包在 try 里（隐私模式回落到 light）')

/* ============ 4) Monaco 主题模块：单一真源 ============ */
{
  const { MONACO_THEME_LIGHT, MONACO_THEME_DARK, monacoThemeId, registerMockapiMonacoThemes } =
    await import('../src/utils/monacoThemes.ts')
  yes(MONACO_THEME_LIGHT === 'simmock-light', "全局浅色主题 ID 固定 'simmock-light'")
  yes(MONACO_THEME_DARK === 'simmock-dark', "全局深色主题 ID 固定 'simmock-dark'")
  yes(monacoThemeId('dark') === 'simmock-dark', 'dark → simmock-dark')
  yes(monacoThemeId('light') === 'simmock-light', 'light → simmock-light')

  // defineTheme 在模块内只此一份；两个组件都必须调它，各写一份定义会漂移
  const mt = readFileSync(`${root}src/utils/monacoThemes.ts`, 'utf8')
  yes((mt.match(/defineTheme\(/g) || []).length === 2, '主题定义集中在 monacoThemes.ts（defineTheme × 2）')
  yes(/from '\.\.\/\.\.\/\.\.\/monaco-editor|^import type \* as MonacoType/m.test(codeOnly(mt)),
    'monacoThemes 只 import type monaco（运行时零依赖，node 可测）')

  // 滚动条一致性：Monaco 自绘滑块 vs 全站/预览盒 webkit 滚动条。
  const themeCss = readFileSync(`${root}src/styles/theme.css`, 'utf8')
  const iDarkRoot = themeCss.indexOf(':root[data-theme="dark"]')
  const lightRootCss = themeCss.slice(0, iDarkRoot)
  const darkRootCss = themeCss.slice(iDarkRoot)
  const hexOf = (css: string, token: string): string | null =>
    new RegExp(`${token}\\s*:\\s*(#[0-9a-fA-F]{6})\\s*;`).exec(css)?.[1].toLowerCase() ?? null
  const captured: Record<string, any> = {}
  registerMockapiMonacoThemes({
    editor: {
      defineTheme: (id: string, data: unknown) => { captured[id] = data },
    },
  } as any)
  for (const [label, id, css] of [
    ['浅色', MONACO_THEME_LIGHT, lightRootCss],
    ['深色', MONACO_THEME_DARK, darkRootCss],
  ] as const) {
    const colors = (captured[id]?.colors ?? {}) as Record<string, string>
    const want = hexOf(css, '--code-scroll-thumb')
    const hover = hexOf(css, '--code-scroll-thumb-hover')
    yes(!!want && colors['scrollbarSlider.background']?.toLowerCase() === want,
      `${label} Monaco 滑块色 = --code-scroll-thumb（${want}）`)
    yes(!!hover && colors['scrollbarSlider.hoverBackground']?.toLowerCase() === hover,
      `${label} Monaco 滑块悬停色 = --code-scroll-thumb-hover（${hover}）`)
    yes(colors['scrollbarSlider.activeBackground']?.toLowerCase() === hover,
      `${label} Monaco 滑块按下色与悬停一致（与原生 scrollbar 拖动观感一致）`)
  }
  const thumbRadius = /::-webkit-scrollbar-thumb\s*\{[^}]*border-radius:\s*([^;]+);/.exec(themeCss)?.[1].trim()
  const monacoSlider = /\.monaco-editor \.monaco-scrollable-element > \.scrollbar > \.slider\s*\{([^}]*)\}/.exec(themeCss)?.[1] ?? ''
  yes(thumbRadius === '8px' && new RegExp(`border-radius:\\s*${thumbRadius}`).test(monacoSlider),
    'Monaco 滑块圆角与全局 ::-webkit-scrollbar-thumb 一致（8px）')
  yes(/:root\[data-theme="dark"\] \.mp-body-box::-webkit-scrollbar-thumb[\s\S]*?\{[^}]*background:\s*var\(--code-scroll-thumb\)/.test(themeCss),
    '★深色代码面滚动条使用 --code-scroll-thumb（权重大于 dark.css 全局规则）')
}

/* ============ 5) 组件接线 ============ */
function styleBlocks(src: string): string[] {
  return [...src.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)].map((m) => m[1])
}
function stripCssComments(src: string): string {
  return src.replace(/\/\*[\s\S]*?\*\//g, '')
}

{
  const te = codeOnly(readFileSync(`${root}src/components/workbench/TemplateEditor.vue`, 'utf8'))
  yes(/registerMockapiMonacoThemes\(monaco\)/.test(te), 'TemplateEditor 调用共享注册函数')
  const sbOpts = /scrollbar:\s*\{([^}]*)\}/.exec(te)?.[1] ?? ''
  yes(/verticalScrollbarSize:\s*10\b/.test(sbOpts) && /horizontalScrollbarSize:\s*10\b/.test(sbOpts),
    'Monaco 滚动条热区 10px（对齐 ::-webkit-scrollbar width:10px）')
  yes(/verticalSliderSize:\s*6\b/.test(sbOpts) && /horizontalSliderSize:\s*6\b/.test(sbOpts),
    'Monaco 滑块 6px（居中 2px 留白，对齐原生 thumb 可见宽）')
  yes(/alwaysConsumeMouseWheel:\s*false\b/.test(sbOpts),
    'TemplateEditor 未产生内部滚动时放行滚轮给外层容器（alwaysConsumeMouseWheel: false）')
  yes(/theme: monacoThemeId\(codeThemeStore\.theme\)/.test(te),
    '★create 时主题取 store（写死 simmock-dark 会让深色用户永远进不了浅色）')
  yes(/if \(monaco\) applyMonacoTheme\(monaco, next\)/.test(te),
    '★store 变化 → applyMonacoTheme（monaco 未就绪时守卫跳过）')

  const vi = codeOnly(readFileSync(`${root}src/components/workbench/VarInput.vue`, 'utf8'))
  yes(!/THEME_ID\s*=/.test(vi), '★VarInput 不再自建同名主题 ID（曾用 simmock-light，会覆盖全局）')
  yes(/applyMonacoTheme\(monaco, codeThemeStore\.theme\)/.test(vi),
    'VarInput 先挂载时也把用户选的主题补上一次')
  yes(/registerMockapiMonacoThemes\(monaco\)/.test(vi), 'VarInput 也调用共享注册（保证 ID 已定义）')
  const viSbOpts = /scrollbar:\s*\{([^}]*)\}/.exec(vi)?.[1] ?? ''
  yes(/alwaysConsumeMouseWheel:\s*false\b/.test(viSbOpts),
    'VarInput 单行框不吞掉外层页面滚轮（alwaysConsumeMouseWheel: false）')

  for (const [label, rel] of [
    ['ExampleEditor', 'src/components/workbench/ExampleEditor.vue'],
    ['TryRunner', 'src/components/workbench/TryRunner.vue'],
    ['BankOpDialog', 'src/components/workbench/BankOpDialog.vue'],
  ] as const) {
    const src = codeOnly(readFileSync(`${root}${rel}`, 'utf8'))
    yes(/codeThemeStore\.toggle\(\)/.test(src), `${label} 有切主题入口（codeThemeStore.toggle()）`)
    yes(/useCodeThemeStore\(\)/.test(src), `${label} 使用同一个全局 store`)
  }

  // 切换按钮只改外观，不能被 readonly 禁掉
  const ee = codeOnly(readFileSync(`${root}src/components/workbench/ExampleEditor.vue`, 'utf8'))
  yes(/data-testid="tpl-theme-btn"[^>]*@click="codeThemeStore\.toggle\(\)"/.test(ee),
    'ExampleEditor 主题按钮不带 :disabled（只读态仍可切换）')
}

/* ============ 6) 样式区不得回退到硬编码调色板 ============ */
{
  const PALETTE = /#(?:1e1e1e|262626|2d2d2d|1f1f1f|252526|3e3e3e|d4d4d4|cccccc|858585|9ca3af|6a9955|9cdcfe|ce9178|4ec9b0|c586c0)\b/i
  const files = [
    'src/components/common/BodyPreviewBox.vue',
    'src/components/common/CodeExpandDialog.vue',
    'src/components/common/JsonTreeView.vue',
    'src/components/common/PickableBodyBox.vue',
    'src/components/workbench/ApiStepsPane.vue',
    'src/components/workbench/BankOpDialog.vue',
    'src/components/workbench/BodyKvRows.vue',
    'src/components/workbench/CodeTemplateCard.vue',
    'src/components/workbench/ExampleEditor.vue',
    'src/components/workbench/ManualDrawer.vue',
    'src/components/workbench/TryRequestCard.vue',
    'src/components/workbench/TryRunner.vue',
  ]
  const bad: string[] = []
  for (const rel of files) {
    const src = readFileSync(`${root}${rel}`, 'utf8')
    for (const block of styleBlocks(src)) {
      if (PALETTE.test(stripCssComments(block))) bad.push(rel)
    }
  }
  yes(bad.length === 0, `★<style> 块内不得再出现旧调色板硬编码（实测违规：${bad.join(', ') || '无'}）`)

  const css = readFileSync(`${root}src/styles/theme.css`, 'utf8')
  const iDark = css.indexOf(':root[data-theme="dark"]')
  const lightRoot = css.slice(0, iDark)
  const darkRoot = css.slice(iDark)
  const names = [...new Set([...lightRoot.matchAll(/--code-[a-z-]+\s*:/g)].map((m) => m[0].replace(/\s*:$/, '')))]
  const missingDark = names.filter((n) => !new RegExp(`${n}\\s*:`).test(darkRoot))
  yes(names.length >= 24, `theme.css 定义 ${names.length} 个 --code-* 变量（少于 24 说明解析坏了）`)
  yes(missingDark.length === 0,
    `★每个 --code-* 变量都有深色覆盖（漏：${missingDark.join(', ') || '无'}）`)
  yes(/:root\[data-theme="dark"\]/.test(css), '深色覆盖块挂在 :root[data-theme="dark"]')

  /* 6b) 代码调色板对比度实算。旧版 PALETTE 只列历史深色字面量，
        浅色层残留的 #e8e8e8 字它完全看不见（复核 C-1 就是这么漏的）。 */
  const valsOf = (block: string): Map<string, string> => {
    const out = new Map<string, string>()
    for (const m of block.matchAll(/(--(?:code|mp-color)-[\w-]+)\s*:\s*([^;]+);/g)) out.set(m[1], m[2].trim())
    return out
  }
  const lightV = valsOf(lightRoot)
  /* 代码 token 的深色值在 theme.css 的代码块里；--mp-color-* 的深色值在
     dark.css（项目 D）。两处合并，避免查一个丢一个。 */
  const darkCss = readFileSync(`${root}src/styles/dark.css`, 'utf8')
  const darkV = new Map([...valsOf(darkRoot), ...valsOf(darkCss.slice(darkCss.indexOf(':root[data-theme="dark"]')))])
  const lin = (c: number): number => {
    const v = c / 255
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4
  }
  const contrast = (a: [number, number, number], b: [number, number, number]): number => {
    const lum = (x: [number, number, number]): number => 0.2126 * lin(x[0]) + 0.7152 * lin(x[1]) + 0.0722 * lin(x[2])
    const [hi, lo] = [lum(a), lum(b)].sort((x, y) => y - x)
    return (hi + 0.05) / (lo + 0.05)
  }
  const rgbHex = (v: Map<string, string>, k: string): [number, number, number] | null => {
    const raw = v.get(k)
    const m = raw?.match(/^#([0-9a-f]{6})$/i)
    return m ? ([0, 2, 4].map((i) => parseInt(m[1].slice(i, i + 2), 16)) as [number, number, number]) : null
  }
  const PAIRS: [string, string, number][] = [
    ['--code-text', '--code-bg', 4.5],
    ['--code-text', '--code-bg-soft', 4.5],
    ['--code-text', '--code-bg-hover', 4.5],
    ['--code-text', '--code-bg-selected', 4.5],
    ['--code-text-strong', '--code-bg', 4.5],
    ['--code-text-strong', '--code-bg-soft', 4.5],
    ['--code-text-secondary', '--code-bg', 4.5],
    ['--code-text-secondary', '--code-bg-soft', 4.5],
    ['--code-text-secondary', '--code-bg-chip', 4.5],
    ['--code-text-hover', '--code-bg-hover', 4.5],
    ['--code-placeholder', '--code-bg-soft', 4.5],
    ['--code-tok-key', '--code-bg', 4.5],
    ['--code-warn-text', '--code-warn-bg', 4.5],
    ['--code-warn-text-strong', '--code-warn-bg', 4.5],
    ['--code-danger-text', '--code-danger-bg', 4.5],
  ]
  for (const [label, vars] of [['浅色', lightV], ['深色', darkV]] as const) {
    for (const [fgK, bgK, min] of PAIRS) {
      const fg = rgbHex(vars, fgK), bg = rgbHex(vars, bgK)
      if (!fg || !bg) { yes(false, `${label} ${fgK} / ${bgK} 缺值或不是十六进制`); continue }
      const r = contrast(fg, bg)
      yes(r >= min, `${label} ${fgK} 在 ${bgK} 上 ${r.toFixed(2)}:1 ≥ ${min}`)
    }
  }

}

/* ============ 7) i18n 键两侧齐全 ============ */
{
  for (const loc of ['zh-CN', 'en']) {
    const s = readFileSync(`${root}src/locales/${loc}/common.ts`, 'utf8')
    yes(/codeThemeToLight:/.test(s) && /codeThemeToDark:/.test(s), `${loc} 有主题按钮文案`)
  }
}

/* ============ 8) Monaco 补全弹窗主题对比度与样式统一守卫 ============ */
{
  const { MONACO_THEME_LIGHT, MONACO_THEME_DARK, registerMockapiMonacoThemes } =
    await import('../src/utils/monacoThemes.ts')
  const captured: Record<string, any> = {}
  registerMockapiMonacoThemes({
    editor: {
      defineTheme: (id: string, data: unknown) => { captured[id] = data },
    },
  } as any)

  const requiredKeys = [
    'editorSuggestWidget.background',
    'editorSuggestWidget.border',
    'editorSuggestWidget.foreground',
    'editorSuggestWidget.selectedBackground',
    'editorSuggestWidget.selectedForeground',
    'editorSuggestWidget.highlightForeground',
    'editorSuggestWidget.focusHighlightForeground',
  ]
  const hexToRgb = (hex: string): [number, number, number] => {
    const m = hex.match(/^#([0-9a-f]{6})$/i)
    if (!m) throw new Error(`Invalid hex color: ${hex}`)
    return [0, 2, 4].map((i) => parseInt(m[1].slice(i, i + 2), 16)) as [number, number, number]
  }
  const lin = (c: number) => {
    const v = c / 255
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4
  }
  const contrast = (a: string, b: string) => {
    const lum = (rgb: [number, number, number]) => 0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])
    const [hi, lo] = [lum(hexToRgb(a)), lum(hexToRgb(b))].sort((x, y) => y - x)
    return (hi + 0.05) / (lo + 0.05)
  }

  for (const [label, id] of [['浅色', MONACO_THEME_LIGHT], ['深色', MONACO_THEME_DARK]] as const) {
    const colors = (captured[id]?.colors ?? {}) as Record<string, string>
    for (const key of requiredKeys) {
      yes(Boolean(colors[key]), `${label} Monaco 主题定义 ${key}`)
    }
    const pairs: [string, string][] = [
      ['editorSuggestWidget.selectedForeground', 'editorSuggestWidget.selectedBackground'],
      ['editorSuggestWidget.focusHighlightForeground', 'editorSuggestWidget.selectedBackground'],
      ['editorSuggestWidget.foreground', 'editorSuggestWidget.background'],
      ['editorSuggestWidget.highlightForeground', 'editorSuggestWidget.background'],
    ]
    for (const [fgK, bgK] of pairs) {
      const r = contrast(colors[fgK], colors[bgK])
      yes(r >= 4.5, `${label} ${fgK} 在 ${bgK} 上 ${r.toFixed(2)}:1 ≥ 4.5`)
    }
  }

  const themeCss = readFileSync(`${root}src/styles/theme.css`, 'utf8')
  yes(themeCss.includes('body .monaco-editor .suggest-widget'), 'theme.css 定义 Monaco .suggest-widget 统一皮肤')
  yes(themeCss.includes('var(--mp-suggest-bg)'), 'theme.css Monaco 补全弹窗复用 --mp-suggest-bg')
  yes(themeCss.includes('body .monaco-editor .suggest-details'), 'theme.css 定义 Monaco .suggest-details 统一皮肤')

  for (const [label, rel] of [
    ['TemplateEditor', 'src/components/workbench/TemplateEditor.vue'],
    ['VarInput', 'src/components/workbench/VarInput.vue'],
  ] as const) {
    const sfc = codeOnly(readFileSync(`${root}${rel}`, 'utf8'))
    yes(/showStatusBar:\s*true/.test(sfc), `${label} 开启 Monaco suggest.showStatusBar: true`)
  }
}

/* ============ 9) 全局主题过渡、双层图标与侧栏动效守卫 ============ */
{
  yes(/export const THEME_TRANSITION_CLASS\s*=\s*'mp-theme-transitioning'/.test(src),
    'codeTheme.ts 导出 THEME_TRANSITION_CLASS')
  yes(/export function clearThemeTransitionTimer/.test(src),
    'codeTheme.ts 导出 clearThemeTransitionTimer')

  const themeCss = readFileSync(`${root}src/styles/theme.css`, 'utf8')
  yes(/:root\.mp-theme-transitioning/.test(themeCss), 'theme.css 定义 :root.mp-theme-transitioning')
  yes(/:not\(\[data-mp-motion-preserve\]\)/.test(themeCss), 'theme.css 排除 [data-mp-motion-preserve]')
  yes(/\.mp-icon-swap--theme/.test(themeCss), 'theme.css 定义 .mp-icon-swap--theme 双层图标动画')
  yes(
    /@media\s*\(prefers-reduced-motion:\s*reduce\)[\s\S]*?:root\.mp-theme-transitioning[\s\S]*?\.mp-icon-swap--theme/.test(themeCss),
    'theme.css 在 prefers-reduced-motion 下收敛主题与图标过渡',
  )

  for (const [label, rel] of [
    ['ExampleEditor', 'src/components/workbench/ExampleEditor.vue'],
    ['BankOpDialog', 'src/components/workbench/BankOpDialog.vue'],
    ['TryRunner', 'src/components/workbench/TryRunner.vue'],
  ] as const) {
    const sfc = readFileSync(`${root}${rel}`, 'utf8')
    yes(/mp-icon-swap--theme/.test(sfc) && /data-mp-motion-preserve/.test(sfc),
      `${label} 使用双层平滑主题图标动画`)
  }

  const shellSrc = readFileSync(`${root}src/components/AppShell.vue`, 'utf8')
  yes(/mp-rail-collapse-ctrl/.test(shellSrc), 'AppShell 底部收起控件具备平滑切换动画')
  yes(/transition:\s*padding-left\s+220ms/.test(shellSrc), 'AppShell 主区左内距与侧栏宽度同步过渡')

  const wbSrc = readFileSync(`${root}src/views/WorkbenchView.vue`, 'utf8')
  yes(/mp-overlay-fade/.test(wbSrc) && /--mp-ease-drawer/.test(wbSrc),
    'WorkbenchView 目录侧栏与浮层遮罩具备平滑过渡')

  const adSrc = readFileSync(`${root}src/views/ApiDetailView.vue`, 'utf8')
  yes(/--mp-ease-drawer/.test(adSrc), 'ApiDetailView Stub 侧栏使用统一抽屉缓动曲线')
}

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
process.exit(fails === 0 ? 0 : 1)
