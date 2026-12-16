/**
 * 操作列图标按钮 + 表头居中 + 审计日志条件数自适应 + 调用统计去接口列表。
 *
 * 2026-10-29 一轮改动的守卫。每条断言对应一个「改坏了用户会再提一次」的点。
 *
 * ⚠️ 这些判据大多是**形状判据**（正则扫源码）；审计日志宽档自适应那组
 *   用 PostCSS AST 做最小级联计算（见第 4 节）。两者都守不住"看起来对不对"——
 *    「按钮居中了吗」「图标认得出吗」只能靠浏览器实测（运行时主验收见
 *    scripts/audit-adaptive.runtime.mjs：六页宽度矩阵 + 连续扫描）。形状判据
 *    守的是「别在下一轮被顺手改回文字按钮 / 改回左对齐」。
 */
import { readdirSync, readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import postcss from 'postcss'
import type { AtRule, Node, Root, Rule } from 'postcss'
import zhCN from '../src/locales/zh-CN.ts'

/* ⚠️ 2026-10-29：i18n 迁移（提交 284cd3e）把页面文案从字面量换成了
   `:label="t('projects.columns.actions')"` —— 一切「源码里有这句话」的字面量
   判据会当场误报成"列/按钮不存在"。所以这里做两件事：
     ① 结构定位（找 .mp-ops 容器再回退到列开标签），不靠 label 文本；
     ② 需要比中文文案的地方用语言包把 t('key') 解析回中文再比。
   判据的本意（"这一列宽 96 且有 2 枚图标按钮"）不变，只是不再绑死写法。 */
const zhText = (key: string): string => {
  const v = key.split('.').reduce<unknown>(
    (o, k) => (o && typeof o === 'object' ? (o as Record<string, unknown>)[k] : undefined),
    zhCN as unknown,
  )
  return typeof v === 'string' ? v : ''
}
/** 模板里 `<span>` 包住的文案位置：字面量或 t('key') 两种写法都认。找不到返回 -1。 */
const spanTextAt = (src: string, text: string): number => {
  const lit = src.indexOf(`<span>${text}</span>`)
  if (lit >= 0) return lit
  const re = /<span>\{\{\s*t\('([\w.]+)'\)\s*\}\}<\/span>/g
  let m: RegExpExecArray | null
  while ((m = re.exec(src))) {
    if (zhText(m[1]) === text) return m.index
  }
  return -1
}

let pass = 0
let fails = 0
function yes(cond: boolean, label: string) {
  if (cond) { pass++; console.log(`✓ ${label}`) }
  else { console.error(`✗ ${label}`); fails++ }
}

const root = fileURLToPath(new URL('..', import.meta.url))
const read = (p: string) => readFileSync(`${root}${p}`, 'utf8')
const theme = read('src/styles/theme.css')
/** 剥掉 CSS 注释：注释里出现的类名/声明不算数（本项目踩过多次假绿）。 */
const stripCss = (s: string) => s.replace(/\/\*[\s\S]*?\*\//g, '')
const css = stripCss(theme)

/* ===========================================================================
 * 1) 通用图标按钮 .mp-ops / .mp-op 的规格在 theme.css
 * ========================================================================= */
console.log('\n== 1) 通用图标操作按钮（.mp-ops/.mp-op）==')
{
  const block = (sel: string) => {
    const m = new RegExp(`\\${sel}\\s*\\{([^}]*)\\}`).exec(css)
    return m?.[1] ?? ''
  }
  const ops = block('.mp-ops')
  const op = block('.mp-op')
  yes(ops !== '', '（前提）theme.css 有 .mp-ops 定义')
  yes(/display:\s*flex/.test(ops) && /justify-content:\s*center/.test(ops),
     '★.mp-ops 是 flex + 居中（操作列里成组居中，不靠 td 的 text-align）')
  yes(/gap:\s*4px/.test(ops), '.mp-ops 间距 4px（图标方块之间比文字按钮更紧）')
  yes(/width:\s*30px/.test(op) && /height:\s*30px/.test(op),
     '★.mp-op 是 30×30 方块（与全局变量页 .vars-op 同规格）')
  yes(/border:\s*none/.test(op) && /background:\s*transparent/.test(op),
     '.mp-op 无边框、透明底（hover 才出底色）')
  yes(/\.mp-op:hover\s*\{[^}]*color:\s*var\(--mp-color-primary\)/.test(css),
     '.mp-op hover 变主色')
  yes(/\.mp-op\.is-danger:hover\s*\{[^}]*color:\s*var\(--mp-color-danger\)/.test(css),
     '★.mp-op.is-danger hover 变危险色（删除类动作与普通动作区分开）')
  yes(/\.mp-op\.is-disabled\s*\{[^}]*cursor:\s*not-allowed/.test(css),
     '★.mp-op.is-disabled 用类而不是 disabled 属性（disabled 不派发 mouseenter，tooltip 弹不出）')
  yes(/\.mp-op-wrap\s*\{[^}]*display:\s*inline-flex/.test(css),
     '.mp-op-wrap 是 inline-flex（裸 inline 会让 tooltip 贴着窄缝弹）')
  yes(/@container mp-page \(max-width:\s*1199px\)[\s\S]*?\.um-ops-cell \.cell\s*\{[^}]*white-space:\s*normal\s*!important/.test(css),
     '用户管理窄容器下解除操作单元格 nowrap 限制')
  yes(/@container mp-page \(max-width:\s*1199px\)[\s\S]*?\.um-ops-cell \.mp-ops\s*\{[^}]*flex-wrap:\s*wrap/.test(css),
     '用户管理窄容器下图标操作允许换行')

  /* 反向：`.vars-op` 的定义必须仍在 ProjectVarsView（project-vars.test.mts
     钉着它）。这条是提醒：**别为了"统一"把 .vars-op 删掉搬进全局**。 */
  const vars = read('src/views/ProjectVarsView.vue')
  yes(/\.vars-op\s*\{/.test(vars), '（防误伤）页面专属 .vars-op 定义仍在 ProjectVarsView（守卫要求）')
}

/* ===========================================================================
 * 2) 四页操作列真的换成了图标按钮
 * ========================================================================= */
console.log('\n== 2) 项目列表 / 资源库 / 审计日志 / 用户管理 操作列图标化 ==')
{
  const CASES: Array<[string, string, number]> = [
    // [文件, 操作列宽度, 该列应有的 .mp-op 个数]
    ['src/views/ProjectListView.vue', '96', 2],
    ['src/views/AssetLibraryView.vue', '128', 3],
    ['src/views/AuditLogsView.vue', '96', 1],
    ['src/views/UserManagementView.vue', '160', 4],
  ]
  for (const [file, expectWidth, expectOps] of CASES) {
    const src = read(file)
    /* 结构定位：先找 .mp-ops 容器，再回退到包住它的那个 el-table-column 开标签。
       不靠 label 文案 —— 它可能是字面量，也可能是 t('...')。 */
    /* ⚠️ 容器 tag 上可能挂 v-if（审计日志 `v-if="canRestore(row)"`、资源库
       `v-if="canEdit"`），所以匹配的是 `class="mp-ops"` 而不是整个 `<div ...>`。
       ⚠️ 类名后允许附加修饰类（2026-11-17：资源库加了 `al-ops` 做右对齐 +
       最小高度）。写死精确字符串会让前提直接变成「找不到容器」，连带该页
       5 条断言全红 —— 红的原因并不是操作列坏了。 */
    const opsAt = src.search(/class="mp-ops(?:\s[^"]*)?"/)
    yes(opsAt > -1, `${file}:（前提）找得到 .mp-ops 容器`)
    const colStart = opsAt > -1 ? src.lastIndexOf('<el-table-column', opsAt) : -1
    const openTag = colStart > -1 ? src.slice(colStart, src.indexOf('>', colStart)) : ''
    const gotW = /width="(\d+)"/.exec(openTag)?.[1] ?? '无'
    yes(gotW === expectWidth, `${file}: 操作列宽度是约定值 ${expectWidth}（实测 ${gotW}）`)
    const at = colStart
    const col = at > -1 ? src.slice(at, src.indexOf('</el-table-column>', opsAt)) : ''
    yes(/class="mp-ops(?:\s[^"]*)?"/.test(col), `${file}: 操作列用全局 .mp-ops 容器`)
    const ops = (col.match(/class="mp-op(?:\s|\")/g) ?? []).length
    // ⚠️ 数 `class="mp-op` 开头：`.mp-op is-danger` 也算一枚，别按精确 class 数
    yes(ops >= expectOps, `${file}: 操作列有 ${expectOps} 枚 .mp-op 图标按钮（实测 ${ops}）`)
    yes(/aria-label="/.test(col), `${file}: ★图标按钮带 aria-label（无可见文字时这是唯一的可读名）`)
    yes(/<el-tooltip\b/.test(col), `${file}: ★图标按钮带 tooltip（鼠标用户也得知道点了会发生什么）`)
    // 反向：操作列里不许再有文字动作按钮（图标化之前的形态）
    const textBtn = /<el-button[^>]*>\s*(编辑|删除|设置|还原|重置密码|启用|禁用|工作台)\s*<\/el-button>/.test(col)
    yes(!textBtn, `${file}: ★操作列里不再有文字动作按钮（图标化的本体）`)
  }
}

/* ===========================================================================
 * 2b) 资源库：滑块独立成「交付方式」列
 *   2026-10-29 用户：「下载开关和编辑按钮换个位置，或单独一列」。
 *   ⚠️ 列名**不能**叫「展示」——asset-library-edit.test.mts 里有一条
 *      `!/label="展示"/` 的反向断言（防旧只读 tag 列复活），叫「展示方式」
 *      会把它打成恒假。这里也顺手钉住这一点，免得下一个人踩。
 * ========================================================================= */
console.log('\n== 2b) 资源库「交付方式」独立列 ==')
{
  const src = read('src/views/AssetLibraryView.vue')
  // ⚠️ 必须剥 HTML 注释：341 行有一段说明注释里原样写着旧列名 `label="展示"`，
  //   不剥的话下面那条反向断言恒红（而删掉注释等于丢掉「为什么删」的来龙去脉）。
  //   2026-10-30：列名已 i18n 化（9bb9c15），label 识别挂 i18n 键
  //   （label="交付方式" 字面断言随 i18n 化腐化成假红）。
  const tpl = src.slice(0, src.indexOf('<script')).replace(/<!--[\s\S]*?-->/g, '')
  yes(/label="交付方式"|:label="t\('assets\.colDelivery'\)"/.test(tpl), '★有独立的「交付方式」列')
  yes(!/label="展示"/.test(tpl),
     '★列名不是「展示」（会撞上 asset-library-edit 的反向断言，那条守的是旧只读 tag 列）')
  const opsAt = tpl.search(/label="操作" width="128"|:label="t\('common\.actions'\)"[^>]*width="128"/)
  const opsCol = tpl.slice(opsAt, tpl.indexOf('</el-table-column>', opsAt))
  yes(opsAt > -1 && !/<el-switch/.test(opsCol),
     '★滑块不在操作列里了（编辑/删除两枚图标独占一格）')
  const delivAt = tpl.search(/label="交付方式"|:label="t\('assets\.colDelivery'\)"/)
  const delivCol = tpl.slice(delivAt, tpl.indexOf('</el-table-column>', delivAt))
  yes(/<el-switch/.test(delivCol), '滑块在「交付方式」列里')
  yes(/:disabled="!canEdit"/.test(delivCol),
     '★只读用户能看见滑块但置灰（拆列前整格被 canEdit 挡住只显示「只读」，信息丢失）')
  // 列序：滑块在「引用」之后、「操作」之前（引用列 label 同样已 i18n 化）
  const refsAt = tpl.search(/label="引用"|:label="t\('assets\.colRefs'\)"/)
  yes(refsAt > -1 && refsAt < delivAt && delivAt < opsAt,
     '★列序是 …引用 → 交付方式 → 操作')
}

/* ===========================================================================
 * 3) 表头统一居中
 * ========================================================================= */
console.log('\n== 3) 表头统一居中 ==')
{
  // 取那条规则的选择器（不是声明），逐项必须在
  const m = /((?:[^{}]*?th\.el-table__cell > \.cell[^{}]*?))\s*\{\s*text-align:\s*center/.exec(css)
  const sel = m?.[1] ?? ''
  yes(sel !== '', '（前提）theme.css 有「表头 .cell 居中」规则')
  yes(/\.mp-tbl-scroll/.test(sel), '★覆盖 .mp-tbl-scroll（六页主表）')
  yes(/\.mp-page/.test(sel),
     '★覆盖 .mp-page（调用统计等页的表格不在 .mp-tbl-scroll 里，2026-10-29 补）')
  yes(/\.el-drawer/.test(sel), '覆盖 .el-drawer（抽屉挂在 body 下，不在 .mp-page 内）')
  // ⚠️ 特异性：必须带 `th.el-table__cell`，否则压不过 EP 的 .is-right 规则
  yes(/th\.el-table__cell/.test(sel),
     '★选择器带 th.el-table__cell（特异性 0,3,1 > EP 的 .is-right 0,3,0）')
  // 反向：别去改单元格对齐（数值右对齐、操作列居中是刻意保留的）
  yes(!/\.mp-page \.el-table__body[^{]*\{[^}]*text-align/.test(css),
     '没有连带改单元格对齐（只动表头）')
}

/* ===========================================================================
 * 4) 审计日志：窄档 3 个条件 / 宽档 4 个并隐藏开关
 * ========================================================================= */
console.log('\n== 4) 审计日志：窄档 3 个条件 / 宽档 4 个并隐藏开关 ==')
{
  const v = read('src/views/AuditLogsView.vue')
  const tpl = v.slice(0, v.indexOf('<script'))
  /* ⚠️ 类名后允许附加类（2026-11-03：第 4 项多了 au-fld-extra 锚点类）。
     原先写死 `class="mp-fld"` 会把加了修饰类的字段漏数 —— 守卫读的不是
     "大致形状"而是精确字符串时，改一个类名就会让前提悄悄变成 3 项。 */
  const flds = tpl.match(/<div class="mp-fld(?:\s[^"]*)?"[^>]*>/g) ?? []
  yes(flds.length === 4, `（前提）审计日志共 4 个筛选项（实测 ${flds.length}）`)
  const hidden = flds.filter((f) => /v-show="filterExpanded"/.test(f))
  yes(hidden.length === 1, '★其中恰好 1 个挂在 v-show="filterExpanded" 上（窄容器收起时只看 3 个）')
  /* 2026-11-03（用户：「可以展示 4 个却只展示 3 个」「展开按钮多余」）：
     容器 ≥1200（5 列档）时 4 条件 + 按钮正好排满一行，收起态没有意义 ——
     自动显示第 4 项并隐藏开关；≤1199 的三档维持 3 项 + 开关。
     ⚠️ 阈值必须与 4 列档边界衔接（4 列 ≤1199 → 自动展开 ≥1200），否则会
     出现「5 列栅格却还收起」或「4 列栅格却已展开」的错档；这两条数字是
     同一件事的两半，改一处必须改另一处。 */
  yes(/au-fld-extra/.test(hidden[0] ?? ''),
     '★第 4 项带 au-fld-extra 锚点类（宽档自动展开的选择器）')
  /* 锚点必须唯一：v-if="false" 的诱饵元素同样带锚点类时，解析器可能选中
     不渲染的那个，把真实元素的 :class 漏掉（第七轮审计 A23）。这里让
     「多个锚点」直接红，不依赖解析器猜哪个是真的。 */
  for (const anchor of ['au-fld-extra', 'au-filter-toggle', 'mp-grid-fixed']) {
    const n = tplOpenTags(anchor).length
    yes(n === 1, `★锚点 ${anchor} 在模板中恰好 1 个（防诱饵/重复元素抢解析，实测 ${n}）`)
  }
  /* ---------- 宽档自动展开：PostCSS AST + 代表宽度级联 ----------
     2026-11-03 第三/四轮独立审计：手写配对器与正则连续失守 —— 字符串里的
     分号/大括号、注释 token 化、转义属性名、后置规则、级联覆盖、:is/:where、
     属性/类型选择器、grid-template 简写、@layer/@scope、媒体逗号 OR 都能让
     「守卫绿、浏览器失效」。这里改用 PostCSS 解析，并在**代表宽度**上算级联：
     !important > 特异度 > 源顺序。
     代表宽度取自实测：宽档 1499/1600/1920，4 列档 1440/1498，窄档 375/560/
     1024/1440/1498。每条契约必须在所有代表宽度上成立。
     ⚠️ 边界：只分析 theme.css；元素类名取自模板；祖先/兄弟选择器、功能伪类、
     属性选择器、伪元素、简写属性、@supports/@layer/@scope、无法解析的媒体
     条件一律保守判「不可判定」→ 判红（宁可误红，不放过假绿）。这不是完整
     浏览器：外部样式表、动态类名、CSS 变量求值不建模；行为验收以
     scripts/audit-adaptive.runtime.mjs 的 computed-style 为准。 */
  let cssRoot: Root
  try {
    cssRoot = postcss.parse(theme)
  } catch (e) {
    console.error(`✗ ★theme.css 无法被 PostCSS 解析：${(e as Error).message}`)
    process.exit(1)
  }

  /** CSS 标识符反转义（`\69 ` → `i`），覆盖 `d\69 splay` 这类伪装。 */
  function unescapeCss(s: string): string {
    return s.replace(/\\([0-9a-fA-F]{1,6}\s?|[\s\S])/g, (_, e: string) => {
      const hex = e.trim()
      return /^[0-9a-fA-F]+$/.test(hex) ? String.fromCodePoint(parseInt(hex, 16)) : e
    })
  }

  interface Target {
    classes: Set<string>
    tag: string
    /** 元素是否带 Vue 动态类绑定；带绑定时未知类可能运行时才出现。 */
    dynamic: boolean
  }
  /** 元素实际挂的类名（宽档断言只关心这个元素）。从**所有**命中锚点的
      开标签里取 `class="..."` / `class='...'`，支持 `class = "..."` 的空格
      写法；不再假设双引号（审计 P2：单引号模板会让守卫漏掉额外类）。
      ⚠️ 必须收集全部命中标签：只取第一个会被 `v-if="false"` 的诱饵抢走，
      真实按钮上的 `:class` 就看不见了（第七轮审计 A23 实测双绿）。 */
  function tplClassSet(anchor: string, text: string = tpl): Set<string> {
    const set = new Set<string>()
    for (const tag of tplOpenTags(anchor, text)) {
      const m = /(?:^|\s)class\s*=\s*("[^"]*"|'[^']*')/.exec(tag)
      if (m) for (const c of m[1]!.slice(1, -1).split(/\s+/).filter(Boolean)) set.add(c)
    }
    if (set.size === 0) set.add(anchor)
    return set
  }
  /** 收集 class 属性**恰好包含**锚点的开标签。锚点必须出现在 class 值里，
      不能只是文本出现（否则 `data-decoy="au-filter-toggle"` 也能命中）。
      必须按引号扫 `>`：`:title="a > b"` 会把正则版截断，看不到后面的
      `:class`（审计 D3）。 */
  function tplOpenTags(anchor: string, text: string = tpl): string[] {
    const out: string[] = []
    let start = text.indexOf('<')
    while (start >= 0) {
      const tagName = /^<[a-zA-Z][\w-]*/.exec(text.slice(start))?.[0]
      if (tagName) {
        let quote = ''
        let end = start + tagName.length
        for (; end < text.length; end++) {
          const ch = text[end]!
          if (quote) {
            if (ch === quote) quote = ''
            continue
          }
          if (ch === '"' || ch === "'") quote = ch
          else if (ch === '>') break
        }
        const tag = text.slice(start, end + 1)
        const cm = /(?:^|\s)class\s*=\s*("[^"]*"|'[^']*')/.exec(tag)
        const classes = cm ? cm[1]!.slice(1, -1).split(/\s+/).filter(Boolean) : []
        if (classes.includes(anchor)) out.push(tag)
      }
      start = text.indexOf('<', start + 1)
    }
    return out
  }
  function tplDynamic(anchor: string, text: string = tpl): boolean {
    const tags = tplOpenTags(anchor, text)
    // 命中多个标签（诱饵、重复元素）时无法确认哪一个才是用户看到的那个 →
    // 一律按动态类处理。任何 v-bind=... 也可能带 class，同样 fail-closed。
    if (tags.length !== 1) return true
    const tag = tags[0]!
    return (
      /(?:^|\s)(?::|v-bind:)class\s*=/.test(tag) ||
      /(?:^|\s)v-bind\s*=/.test(tag)
    )
  }

  /** 按组合符切 compound。括号/方括号/引号内的 `> + ~` 和空格不算组合符：
      否则 `[class~="au-filter-toggle"]` 会被 `~` 拆开，锚点文本丢失后
      规则被误判为「不可能命中」。 */
  function splitCompounds(sel: string): string[] {
    const out: string[] = []
    let buf = ''
    let depth = 0
    let quote = ''
    for (let i = 0; i < sel.length; i++) {
      const ch = sel[i]!
      if (quote) {
        buf += ch
        if (ch === quote && sel[i - 1] !== '\\') quote = ''
        continue
      }
      if (ch === '"' || ch === "'") {
        quote = ch
        buf += ch
        continue
      }
      if (ch === '[' || ch === '(') {
        depth++
        buf += ch
        continue
      }
      if (ch === ']' || ch === ')') {
        depth = Math.max(0, depth - 1)
        buf += ch
        continue
      }
      if (depth === 0 && (ch === '>' || ch === '+' || ch === '~' || /\s/.test(ch))) {
        if (buf.trim()) out.push(buf.trim())
        buf = ''
        continue
      }
      buf += ch
    }
    if (buf.trim()) out.push(buf.trim())
    return out
  }

  /** 去掉功能伪类的参数（保留 `:not()` 形状）。参数是「条件」不是「要求」：
      `:not(.ghost).au-filter-toggle` 仍然命中目标，参数里的未知类不能让
      规则被判成「不可能命中」。支持嵌套括号；引号/方括号内的 `)` 不算
      参数结束 —— 否则 `:not([data-x=")"].ghost).au-filter-toggle` 会在
      字符串的 `)` 处提前截断，把 `.ghost` 当成要求而漏判。 */
  function stripFnArgs(sel: string): string {
    let out = ''
    for (let i = 0; i < sel.length; i++) {
      const m = /^:([A-Za-z-]+)\(/.exec(sel.slice(i))
      if (!m) {
        out += sel[i]
        continue
      }
      out += `:${m[1]}()`
      i += m[0].length
      let depth = 1
      let bracket = 0
      let quote = ''
      while (i < sel.length && depth > 0) {
        const ch = sel[i]!
        if (quote) {
          if (ch === quote && sel[i - 1] !== '\\') quote = ''
        } else if (ch === '"' || ch === "'") {
          quote = ch
        } else if (ch === '[') {
          bracket++
        } else if (ch === ']') {
          bracket = Math.max(0, bracket - 1)
        } else if (bracket === 0 && ch === '(') {
          depth++
        } else if (bracket === 0 && ch === ')') {
          depth--
        }
        i++
      }
      i--
    }
    return out
  }

  type Hit = 'yes' | 'uncertain' | 'no'
  /** 选择器是否可能命中目标元素：
      - 单 compound、类名全中、无属性/伪类/类型 → yes；
      - 伪元素/后代规则/未知类 → no（不作用于元素本身）；
      - 其余无法确定是否命中（:is/:where/:not、属性、类型、祖先/兄弟、
        `*`）→ uncertain，声明一旦出现就判红。 */
  function hitVerdict(sel: string, target: Target): Hit {
    const clean = unescapeCss(sel).replace(/\s+/g, ' ').trim()
    if (/::[A-Za-z-]+/.test(clean)) return 'no' // 伪元素，不作用于元素本身
    const parts = splitCompounds(clean)
    const right = parts[parts.length - 1] ?? ''
    // 命名空间前缀（`html|button`、`*|button`）会把 `html` 误当成类型名，
    // 而 `html|button` 实际仍命中 HTML button。`|` 出现在属性值里也无害：
    // 属性选择器本来就是 uncertain。
    if (right.includes('|')) return 'uncertain'
    const forClasses = stripFnArgs(right)
    const classes = (forClasses.match(/\.([A-Za-z_][\w-]*)/g) ?? []).map((c) => c.slice(1))
    const type = /^([A-Za-z][\w-]*)/.exec(forClasses)?.[1]?.toLowerCase()
    const typeHits = !!type && type === target.tag
    const hasAttr = /\[[^\]]*\]/.test(right)
    const hasFn = /::?[A-Za-z-]+\(/.test(right)
    const hasPseudo = /:(?!:)/.test(right)
    if (classes.length === 0) {
      // 有类型且类型不匹配（input[disabled] / div:hover）→ 可确定不命中。
      if (type && !typeHits) return 'no'
      // 其余无类选择器都要按「可能命中」处理：`*`、类型命中、任意属性
      // （[class*="au-filter"]、[disabled]）、任意功能伪类（:is(button)、
      // :not(.ghost)、:has(.el-icon)、嵌套 :not(:is(...))）和普通伪类
      // （:only-child）。审计已实证这些都能让宽档开关重新出现、窄档
      // 开关消失或第 4 项被 !important 钉死。
      if (typeHits || /\*/.test(right) || hasAttr || hasFn || hasPseudo) return 'uncertain'
      return 'no'
    }
    // 动态类可能只在运行时出现：未知类不能直接判「不可能命中」。
    if (!classes.some((c) => target.classes.has(c))) return target.dynamic ? 'uncertain' : 'no'
    if (!classes.every((c) => target.classes.has(c))) return target.dynamic ? 'uncertain' : 'no'
    if (parts.length > 1) return 'uncertain'
    if (hasAttr || hasFn || hasPseudo || type) return 'uncertain'
    return 'yes'
  }

  /** 嵌套规则（CSS nesting）的最终选择器：& 替换父选择器；
      不带 & 的按后代规则拼 `父 子`。 */
  function effectiveSelectors(rule: Rule): string[] {
    let sels = rule.selectors.map((s) => unescapeCss(s).replace(/\s+/g, ' ').trim())
    let p = rule.parent
    while (p && p.type !== 'root') {
      if (p.type === 'rule') {
        const parents = p.selectors.map((s) => unescapeCss(s).replace(/\s+/g, ' ').trim())
        sels = sels.flatMap((s) =>
          parents.map((parent) => (s.includes('&') ? s.replace(/&/g, parent) : `${parent} ${s}`)),
        )
      }
      p = p.parent
    }
    return sels
  }

  /** 粗略特异度：id=10000 / 类·属性·伪类=100 / 类型=1。只在 yes 选择器上用。 */
  function specificity(sel: string): number {
    const noPseudoEl = sel.replace(/::[A-Za-z-]+/g, '')
    const ids = (noPseudoEl.match(/#[\w-]+/g) ?? []).length
    const classes = (noPseudoEl.match(/\.[\w-]+|\[[^\]]*\]|:(?!:)[\w-]+(?:\([^)]*\))?/g) ?? []).length
    const types = (noPseudoEl.replace(/\[[^\]]*\]/g, '').match(/(^|[\s>+~])([A-Za-z][\w-]*)/g) ?? []).length
    return ids * 10000 + classes * 100 + types
  }

  /** 简写属性会覆盖目标长属性：无法从源码判断最终值 → 判不可判定。 */
  function shorthandFor(declProp: string, targetProp: string): boolean {
    if (targetProp === 'display') return declProp === 'all'
    if (targetProp === 'grid-template-columns') return declProp === 'grid-template' || declProp === 'grid'
    return false
  }

  type Stage = 'wide' | 'four' | 'three' | 'narrow' | 'one'
  interface Ref {
    container: number
    viewport: number
  }
  /** 代表宽度：容器内容盒 / 视口，均来自运行时实测。 */
  const stageRefs: Record<Stage, Ref[]> = {
    wide: [
      { container: 1200, viewport: 1499 },
      // 阈值右侧第一像素 + 中间视口带：@media (min-width:1700px) and
      // (max-width:1800px) 这类只在窄带生效的覆盖规则必须被采到
      // （第七轮审计 P0-2：1750px 可同时藏掉第 4 项和开关）。
      { container: 1201, viewport: 1500 },
      { container: 1301, viewport: 1600 },
      { container: 1401, viewport: 1700 },
      { container: 1451, viewport: 1750 },
      { container: 1501, viewport: 1800 },
      { container: 1551, viewport: 1850 },
      { container: 1621, viewport: 1920 },
      // 2K/4K 也属于宽档：不覆盖的话 `@media (min-width:3000px)` 里的
      // 覆盖规则会被误判为 unreachable（审计 4K 假绿）。
      { container: 2261, viewport: 2560 },
      { container: 3541, viewport: 3840 },
    ],
    four: [
      // 4 列/3 列内容盒边界（860）两侧：全局页视口约 1159、项目内页约 1157
      // （1px 边框差）。10px 连续扫描采不到这一像素带（第九轮审计）。
      { container: 860, viewport: 1157 },
      { container: 860, viewport: 1159 },
      { container: 1141, viewport: 1440 },
      { container: 1199, viewport: 1498 },
    ],
    // 3 列档（560–859 内容盒）：768/1024 两个常用视口 + 860/560 边界。
    three: [
      { container: 859, viewport: 1157 },
      { container: 859, viewport: 1159 },
      { container: 560, viewport: 689 },
      { container: 560, viewport: 691 },
      { container: 637, viewport: 768 },
      { container: 725, viewport: 1024 },
    ],
    narrow: [
      // 非宽档的全部内容盒边界：1200/860/560 两侧 + 常用视口。
      { container: 860, viewport: 1157 },
      { container: 860, viewport: 1159 },
      { container: 859, viewport: 1157 },
      { container: 859, viewport: 1159 },
      { container: 560, viewport: 689 },
      { container: 560, viewport: 691 },
      { container: 559, viewport: 689 },
      { container: 559, viewport: 691 },
      { container: 244, viewport: 375 },
      { container: 429, viewport: 560 },
      { container: 725, viewport: 1024 },
      { container: 1141, viewport: 1440 },
      { container: 1199, viewport: 1498 },
    ],
    // 1 列档（<560 内容盒）：XS 手机 + 560 边界。注意 ≤559 块里先写
    // repeat(2)、后写同特异度 1fr，后者更晚生效 —— 契约钉最终生效值。
    one: [
      { container: 559, viewport: 689 },
      { container: 559, viewport: 691 },
      { container: 244, viewport: 375 },
      { container: 429, viewport: 560 },
    ],
  }

  type Verdict = 'applies' | 'unreachable' | 'unverifiable'
  function atVerdict(at: AtRule, ref: Ref): Verdict {
    const name = at.name.toLowerCase()
    const params = at.params.replace(/\s+/g, ' ').trim().toLowerCase()
    if (name === 'supports') return 'unverifiable'
    if (name !== 'media' && name !== 'container') return 'unverifiable'
    if (name === 'container' && !params.startsWith('mp-page')) return 'unverifiable'
    // 只接受单一/AND 组合的 min/max-width；逗号 OR、not/only、媒体类型、
    // 其他特性（prefers-* 等）一律不可判定，避免「条件不成立却当成生效」。
    const stripped = params
      .replace(/\bmp-page\b/g, '')
      .replace(/\(?\s*(?:min|max)-width\s*:\s*\d+(?:\.\d+)?px\s*\)?/g, '')
      .replace(/\band\b/g, '')
      .trim()
    if (stripped) return 'unverifiable'
    const min = /min-width:\s*(\d+(?:\.\d+)?)px/.exec(params)
    const max = /max-width:\s*(\d+(?:\.\d+)?)px/.exec(params)
    const width = name === 'container' ? ref.container : ref.viewport
    if (min && width < Number(min[1])) return 'unreachable'
    if (max && width > Number(max[1])) return 'unreachable'
    return 'applies'
  }

  interface Cand {
    value: string
    important: boolean
    specificity: number
    order: number
    unverifiable: boolean
  }
  function candidates(prop: string, target: Target, ref: Ref): Cand[] {
    const out: Cand[] = []
    let order = 0
    cssRoot.walkDecls((d) => {
      order += 1
      const p = unescapeCss(d.prop).toLowerCase()
      const direct = p === prop
      const shorthand = shorthandFor(p, prop)
      if (!direct && !shorthand) return
      let rule: Node | undefined = d.parent
      while (rule && rule.type !== 'rule' && rule.type !== 'root') rule = rule.parent
      if (!rule || rule.type !== 'rule') return
      const sels = effectiveSelectors(rule as Rule)
      const hits = sels.map((s) => hitVerdict(s, target))
      const certain = sels.filter((_, i) => hits[i] === 'yes')
      if (certain.length === 0 && !hits.includes('uncertain')) return
      let unreachable = false
      let unverifiable = shorthand || hits.includes('uncertain')
      let pnode: Node | undefined = d.parent
      while (pnode && pnode.type !== 'root') {
        if (pnode.type === 'atrule') {
          const v = atVerdict(pnode as AtRule, ref)
          if (v === 'unreachable') unreachable = true
          if (v === 'unverifiable') unverifiable = true
        }
        pnode = pnode.parent
      }
      if (unreachable) return
      out.push({
        value: d.value,
        important: !!d.important,
        specificity: certain.length ? Math.max(...certain.map(specificity)) : 0,
        order,
        unverifiable,
      })
    })
    return out
  }

  function beats(a: Cand, b: Cand): boolean {
    if (a.important !== b.important) return a.important
    if (a.specificity !== b.specificity) return a.specificity > b.specificity
    return a.order > b.order
  }

  function winnerOf(cands: Cand[]): Cand | null {
    return cands
      .filter((c) => !c.unverifiable)
      .reduce<Cand | null>((best, c) => (!best || beats(c, best) ? c : best), null)
  }

  function contract(
    label: string,
    prop: string,
    target: Target,
    stage: Stage,
    expected: (value: string, important: boolean) => boolean,
    norm: (v: string) => string = (v) => v.replace(/\s+/g, ' ').trim().toLowerCase(),
  ): void {
    const bad: string[] = []
    for (const ref of stageRefs[stage]) {
      const cands = candidates(prop, target, ref)
      const unver = cands.filter((c) => c.unverifiable).length
      const win = winnerOf(cands)
      const ok = !!win && expected(norm(win.value), win.important)
      if (!ok || unver > 0) {
        bad.push(
          `${ref.viewport}px=${win ? `${norm(win.value)}${win.important ? '!' : ''}` : '无'}` +
            (unver ? `(+${unver}不可判定)` : ''),
        )
      }
    }
    yes(bad.length === 0, `${label}：${bad.length ? `失败于 ${bad.join('；')}` : '所有代表宽度通过'}`)
  }

  const extraTarget: Target = {
    classes: tplClassSet('au-fld-extra'),
    tag: 'div',
    dynamic: tplDynamic('au-fld-extra'),
  }
  const toggleTarget: Target = {
    classes: tplClassSet('au-filter-toggle'),
    tag: 'button',
    dynamic: tplDynamic('au-filter-toggle'),
  }
  toggleTarget.classes.add('el-button')
  const gridTarget: Target = {
    classes: tplClassSet('mp-grid-fixed'),
    tag: 'div',
    dynamic: tplDynamic('mp-grid-fixed'),
  }
  const compact = (v: string) => v.replace(/\s+/g, '').toLowerCase()

  contract('★宽档第 4 个条件显示（display:flex !important）', 'display', extraTarget, 'wide',
    (v, imp) => v === 'flex' && imp)
  contract('★宽档隐藏「展开筛选」（display:none !important）', 'display', toggleTarget, 'wide',
    (v, imp) => v === 'none' && imp)
  contract('★.mp-fld 本体 display:flex（宽档覆盖值与之一致）', 'display',
    { classes: new Set(['mp-fld']), tag: 'div' }, 'wide', (v) => v === 'flex')
  contract('★宽档基础栅格 5 列（4 条件 + 按钮 = 5 格）', 'grid-template-columns', gridTarget, 'wide',
    (v) => v === 'repeat(5,minmax(0,1fr))', compact)
  contract('★4 列档基础栅格 4 列（窄档 3 条件 + 按钮 = 4 格）', 'grid-template-columns', gridTarget, 'four',
    (v) => v === 'repeat(4,minmax(0,1fr))', compact)
  contract('★3 列档基础栅格 3 列（560–859 内容盒）', 'grid-template-columns', gridTarget, 'three',
    (v) => v === 'repeat(3,minmax(0,1fr))', compact)
  contract('★1 列档基础栅格 1 列（XS 档最终生效值，不是 repeat(2)）', 'grid-template-columns', gridTarget, 'one',
    (v) => v === '1fr', compact)
  // 列数契约挡不住「display:flex + flex-wrap」——栅格会退化成按内容换行，
  // 列数从 5/4 变成 3 却仍能通过 grid-template-columns 断言（审计 G1）。
  contract('★宽档栅格 display:grid（防被 flex 覆盖）', 'display', gridTarget, 'wide',
    (v) => v === 'grid', compact)
  contract('★窄档栅格 display:grid（防被 flex 覆盖）', 'display', gridTarget, 'narrow',
    (v) => v === 'grid', compact)

  /* 窄档契约：宽档规则不能漏到窄档。
     - 开关必须可见（否则用户无法展开第 4 项）；
     - 第 4 项不能被 !important 钉死（v-show 的内联 display:none 只输给
       !important；窄档若被强制 display:flex，收起态会藏不住）。 */
  const normDisplay = (v: string) => v.replace(/\s+/g, ' ').trim().toLowerCase()
  /* 开关「可见」不能只看 display：visibility:hidden / opacity:0 / 遮罩 /
     裁剪都能让它看得见占位却点不到（第八轮审计 P1-1）。 */
  /* 纯 2D 旋转/倾斜不会让元素不可见（图标 rotate(180deg) 是合法写法），
     只把 translate/scale/matrix/rotateX/rotateY 等会移出或压扁的形态判红
     （第十轮复审：此前任意 transform 都红，旋转图标被误伤）。 */
  const hidesByTransform = (v: string): boolean => {
    const t = v.trim().toLowerCase()
    if (t === 'none') return false
    const rest = t
      .replace(/rotate(?:z)?\([^)]*\)/g, '')
      .replace(/skew[xy]?\([^)]*\)/g, '')
      .replace(/\s+/g, '')
    return rest !== ''
  }
  const hiddenSpecs = [
    ['visibility', (v: string) => /^(hidden|collapse)$/.test(v)],
    ['opacity', (v: string) => Number(v) < 0.5],
    ['content-visibility', (v: string) => v === 'hidden'],
    ['mask-image', (v: string) => v !== 'none'],
    ['-webkit-mask-image', (v: string) => v !== 'none'],
    ['clip-path', (v: string) => v !== 'none'],
    ['filter', (v: string) => /opacity\(\s*0(?:\.\d+)?\s*\)/.test(v)],
    ['transform', hidesByTransform],
  ] as const
  const badHiddenAtNarrow = (target: Target): string[] => {
    const bad: string[] = []
    for (const ref of stageRefs.narrow) {
      for (const [prop, isBad] of hiddenSpecs) {
        const c = candidates(prop, target, ref)
        if (c.some((x) => x.unverifiable)) {
          bad.push(`${ref.viewport}px ${prop}=不可判定`)
          continue
        }
        const w = winnerOf(c)
        if (w && isBad(normDisplay(w.value))) {
          bad.push(`${ref.viewport}px ${prop}=${normDisplay(w.value)}`)
        }
      }
    }
    return bad
  }
  const badToggle: string[] = []
  const badExtra: string[] = []
  for (const ref of stageRefs.narrow) {
    const tc = candidates('display', toggleTarget, ref)
    const tw = winnerOf(tc)
    if (tc.some((c) => c.unverifiable) || (tw && normDisplay(tw.value) === 'none')) {
      badToggle.push(`${ref.viewport}px=${tw ? normDisplay(tw.value) : '无'}`)
    }
    const ec = candidates('display', extraTarget, ref)
    const imp = ec.filter((c) => c.important)
    if (ec.some((c) => c.unverifiable) || imp.length > 0) {
      badExtra.push(`${ref.viewport}px=${imp.map((c) => normDisplay(c.value)).join('/') || '不可判定'}`)
    }
  }
  yes(badToggle.length === 0,
     `★窄档「展开筛选」保持可见${badToggle.length ? `：失败于 ${badToggle.join('；')}` : ''}`)
  yes(badExtra.length === 0,
     `★窄档第 4 项不被 !important 钉死（否则 v-show 失效）${badExtra.length ? `：失败于 ${badExtra.join('；')}` : ''}`)
  const badToggleHidden = badHiddenAtNarrow(toggleTarget)
  yes(badToggleHidden.length === 0,
     `★窄档「展开筛选」没有被透明/遮挡/裁剪藏掉${badToggleHidden.length ? `：失败于 ${badToggleHidden.join('；')}` : ''}`)

  /* 控件级静态契约（第七轮审计 P0-1/P1-3）：
     - 作用在 .au-fld-extra 自身上的可见性属性（mask/opacity/clip/color…）
       无法从源码证明「不会把整个字段藏掉」→ 一律红；
     - 作用在 .au-fld-extra 后代上的同类属性更危险：`.au-fld-extra
       .el-select{display:none}` 能让标签还在、下拉框消失，而容器契约仍绿。
     这些属性当前 theme.css 一条都没有；将来若确需设置，必须同步扩展本守卫
     与运行时断言，不能悄悄放行。 */
  const selfVisibility = new Set([
    'visibility', 'opacity', 'content-visibility', 'mask-image',
    '-webkit-mask-image', '-webkit-text-fill-color', 'clip-path', 'filter',
    'text-indent', 'color', 'transform',
  ])
  const descendantVisibility = new Set([...selfVisibility, 'display'])
  /** anchor 用于识别「后代选择器里的祖先」，target 用于判定元素自身命中。
      ⚠️ 属性选择器祖先（`[class~="au-fld-extra"]`）不在 hitVerdict 的模型里，
      必须单独识别，否则是已实测的静态假阴（第九轮审计）。 */
  const anchorRe = (anchor: string) =>
    new RegExp(
      `\\.${anchor}\\b|\\[\\s*class\\s*[~|^$*]?=\\s*(?:"[^"]*\\b${anchor}\\b|'[^']*\\b${anchor}\\b|[^\\s\\]"']*\\b${anchor}\\b)`,
      'i',
    )
  const visibilityViolations = (anchor: string, target: Target): string[] => {
    const bad: string[] = []
    const re = anchorRe(anchor)
    cssRoot.walkRules((r) => {
      for (const sel of effectiveSelectors(r)) {
        const parts = splitCompounds(sel)
        const selfHit = hitVerdict(sel, target) !== 'no' || re.test(sel)
        const descHit = parts.length > 1 &&
          parts.slice(0, -1).some((p) => re.test(p))
        if (!selfHit && !descHit) continue
        r.walkDecls((d) => {
          const prop = d.prop.toLowerCase()
          const hit = descHit ? descendantVisibility.has(prop) : selfVisibility.has(prop)
          if (!hit) return
          /* transform 按值判定：纯 rotate/skew 不改变可见性，其余形态仍红。 */
          if (prop === 'transform' && !hidesByTransform(d.value)) return
          bad.push(`${sel} { ${prop}: ${d.value} }`)
        })
      }
    })
    return bad
  }
  const badVisibility = visibilityViolations('au-fld-extra', extraTarget)
  yes(badVisibility.length === 0,
     `★第 4 项及其后代没有可见性改写（静态无法证明安全）${badVisibility.length ? `：${badVisibility.slice(0, 3).join('；')}` : ''}`)

  /* 开关后代（`.au-filter-toggle span{opacity:0}`）不在 `badHiddenAtNarrow`
     的 self 模型里；单独扫一层。font-size 排除在外：`.el-icon` 的 13px
     是合法图标尺寸，文字字号由运行时 innerProblems 兜底。 */
  const toggleDescendantProblems = (anchor: string): string[] => {
    const props = new Set([
      'display', 'visibility', 'opacity', 'transform', 'content-visibility',
      'mask-image', '-webkit-mask-image', 'clip-path', 'filter',
    ])
    const re = anchorRe(anchor)
    const bad: string[] = []
    cssRoot.walkRules((r) => {
      for (const sel of effectiveSelectors(r)) {
        const parts = splitCompounds(sel)
        if (parts.length < 2) continue
        if (!parts.slice(0, -1).some((p) => re.test(p))) continue
        r.walkDecls((d) => {
          const prop = d.prop.toLowerCase()
          if (!props.has(prop)) return
          /* 纯 rotate/skew 不改变可见性（图标旋转是合法写法），其余仍红。 */
          if (prop === 'transform' && !hidesByTransform(d.value)) return
          bad.push(`${sel} { ${prop}: ${d.value} }`)
        })
      }
    })
    return bad
  }
  const badToggleDesc = toggleDescendantProblems('au-filter-toggle')
  yes(badToggleDesc.length === 0,
     `★开关后代没有可见性/位移改写${badToggleDesc.length ? `：${badToggleDesc.slice(0, 3).join('；')}` : ''}`)

  /* 自动展开阈值必须接在 4 列档之后（4 列 ≤1199 → 自动展开 ≥1200）。 */
  let fourColWidth: number | null = null
  cssRoot.walkAtRules('container', (at) => {
    const m = /max-width:\s*(\d+)px/.exec(at.params)
    if (!m) return
    let hit4 = false
    at.walkDecls((d) => {
      if (d.prop.toLowerCase() === 'grid-template-columns' && /repeat\(\s*4\s*,/i.test(d.value)) hit4 = true
    })
    if (hit4) fourColWidth = Number(m[1])
  })
  let wideWidth: number | null = null
  cssRoot.walkAtRules('container', (at) => {
    const m = /min-width:\s*(\d+)px/.exec(at.params)
    if (!m) return
    let hasExtra = false
    at.walkRules((r) => {
      if (effectiveSelectors(r).some((s) => hitVerdict(s, extraTarget) !== 'no')) hasExtra = true
    })
    if (hasExtra) wideWidth = Number(m[1])
  })
  yes(fourColWidth !== null && wideWidth !== null && wideWidth === fourColWidth + 1,
     `★自动展开阈值接在 4 列档之后（4 列 ≤${fourColWidth ?? '?'}px / 自动展开 ≥${wideWidth ?? '?'}px）`)
  const tplClean = tpl.replace(/<!--[\s\S]*?-->/g, '')
  yes(!/mp-grid--6/.test(tplClean),
     '★审计页栅格不挂 --6（6 列会让 4 条件 + 按钮只占 5 格，右侧空一格）')
  // 2026-10-30：文案 i18n 化后识别挂 audit.resourceType 键
  yes(/audit\.resourceType[\s\S]{0,200}?v-show="filterExpanded"|v-show="filterExpanded"[\s\S]{0,200}?audit\.resourceType/.test(tpl),
     '★被收起的是「资源类型」（项目/操作/关键字是常驻的三个）')
  yes(/au-filter-toggle/.test(tpl), '页头有「展开筛选」开关（否则隐藏的条件用户无法展开）')
  // 2026-10-29：收起态是 3 项 + 按钮 = 4 格；4 列档下正好一行，5 列档下
  // 空出的第 5 列由宽档自动展开的「资源类型」填满（见本节上面的规则）。
  // 按钮**不能用 --wide（span2）**：4 列档 3+2=5 > 4 必然换行。
  yes(!/mp-acts--wide/.test(tpl),
     '★收起态按钮组不带 --wide（4 列档 3 项 + span1 = 4 格满行；span2 会换行）')
  /* 2026-10-29 第二轮（用户：「审计日志展开后查询按钮没有和查询条件保持在
     同一栏」）：--solo（跨满整行）会让按钮强制另起一行，已删除。默认
     `-2 / -1` 钉最后一列，3 列档下 4 项 + 按钮 = 5 格自然落成「关键字 + 按钮」
     同一行 —— 与调用日志页一致。 */
  yes(/<div class="mp-acts">/.test(tpl),
     '★按钮组用默认 .mp-acts（不挂 --solo：跨满整行会把按钮推到单独一行）')

  // 2026-10-29：--solo 规则已随上面那条改动一并删除（它正是"按钮另起一行"
  // 的成因），这里反过来钉住：theme.css 里不许再有 --solo 的选择器。
  yes(!/\.mp-acts--solo/.test(css),
     '★theme.css 里已无 .mp-acts--solo 规则（跨满整行会让按钮脱离条件行）')
  /* 按钮组的列位只有两种合法形态：--wide 占 -3/-1，默认占 -2/-1。
     `1 / -1` 或 `span ≥3` 会让按钮跨满整行 → 条件与按钮不再同排
     （第八轮审计 P1-2：此前只靠运行时看同排，静态没有列位契约）。 */
  const badActsColumn: string[] = []
  /* 1 / 3 只占 2 列（与 --wide 的 -3/-1 等价），允许；1 / 4 起占 ≥3 列或
     1 / -1 才是「跨满整行」。longhand 与 grid-area 都要看：只查 grid-column
     简写会漏 `grid-column-start:1;grid-column-end:-1`（第九轮审计）。
     第十轮复审补：`auto / span 4`、longhand `auto` + `span 4`、`2 / -1`
     （5 列栅格跨 4 列）此前全漏。负行号按 5 列栅格的 6 条网格线解析。 */
  const spanCount = (v: string): number | null => {
    const m = /^(?:span|auto\s+span)\s+(\d+)$/.exec(v.trim().toLowerCase())
    return m ? Number(m[1]) : null
  }
  const spansWide = (start: string, end: string): boolean => {
    const s = start.trim().toLowerCase()
    const e = end.trim().toLowerCase()
    const se = spanCount(e)
    if (se !== null) return se >= 3
    const ss = spanCount(s)
    if (ss !== null) return ss >= 3
    const num = (v: string): number | null => (/^-?\d+$/.test(v) ? Number(v) : null)
    const sn = num(s)
    const en = num(e)
    if (sn !== null && en !== null) {
      /* 5 列 → 6 条线；-1 是第 6 条，-3 是第 4 条。 */
      const line = (n: number) => (n < 0 ? 7 + n : n)
      return line(en) - line(sn) >= 3
    }
    return false
  }
  cssRoot.walkRules((r) => {
    for (const sel of effectiveSelectors(r)) {
      if (!/\.mp-acts\b/.test(sel)) continue
      let start = ''
      let end = ''
      r.walkDecls((d) => {
        const prop = d.prop.toLowerCase()
        const raw = d.value.replace(/\s+/g, ' ').trim().toLowerCase()
        if (prop === 'grid-column') {
          const [s, e = ''] = raw.split('/').map((x) => x.trim())
          if (spansWide(s, e)) badActsColumn.push(`${sel} { grid-column: ${d.value} }`)
        } else if (prop === 'grid-column-start') {
          start = raw
        } else if (prop === 'grid-column-end') {
          end = raw
        } else if (prop === 'grid-area') {
          const p = raw.split('/').map((x) => x.trim())
          if (p.length >= 4 && spansWide(p[1], p[3])) {
            badActsColumn.push(`${sel} { grid-area: ${d.value} }`)
          }
        } else if (prop === 'grid') {
          badActsColumn.push(`${sel} { grid: ${d.value} }（简写不可判定，禁止放在 .mp-acts）`)
        }
      })
      if (spansWide(start, end)) {
        badActsColumn.push(`${sel} { grid-column-start: ${start}; grid-column-end: ${end} }`)
      }
    }
  })
  yes(badActsColumn.length === 0,
     `★.mp-acts 不跨满整行（1 / -1、1 / ≥4、span ≥3 会把按钮推到下一行）${badActsColumn.length ? `：${badActsColumn.slice(0, 3).join('；')}` : ''}`)

  /* ---------- 2026-11-03：宽档自适应扩到六页 ----------
     用户要求项目列表、全局变量、资源库、调用日志、用户管理、审计日志
     都兼容各分辨率。四页只有 1–3 个条件、没有收起项，天然全显；另外两页
     共享「5 列档多放第 4 项」规则，但只有审计页的收起项会被全部放下。 */
  const logsRaw = read('src/views/LogListView.vue')
  const logsTpl = logsRaw.slice(0, logsRaw.indexOf('<script'))
  const logsFlds = logsTpl.match(/<div class="mp-fld(?:\s[^"]*)?"[^>]*>/g) ?? []
  const logsHidden = logsFlds.filter((f) => /v-show="filterExpanded"/.test(f))
  yes(logsFlds.length === 8, `（前提）调用日志共 8 个筛选项（实测 ${logsFlds.length}）`)
  yes(logsHidden.length === 5, `（前提）调用日志收起 5 项（实测 ${logsHidden.length}）`)
  yes(/lg-fld-extra/.test(logsHidden[0] ?? ''),
     '★调用日志宽档展开的是第一个收起项（状态）')
  yes(tplOpenTags('lg-fld-extra', logsTpl).length === 1,
     '★锚点 lg-fld-extra 在调用日志模板中恰好 1 个')
  yes(/lg-filter-toggle/.test(logsTpl), '调用日志保留展开开关')
  yes(tplOpenTags('lg-filter-toggle', logsTpl).every((tag) => !/mp-filter-toggle--all-fit/.test(tag)),
     '★调用日志开关本体不挂 --all-fit（还有 4 项收起，开关必须保留）')
  yes(/class="au-filter-toggle mp-filter-toggle--all-fit"/.test(tpl),
     '★审计页开关挂 --all-fit（收起项已全部放下）')

  let wideSelectors: string[] = []
  cssRoot.walkAtRules('container', (at) => {
    if (!/min-width:\s*1200px/.test(at.params)) return
    at.walkRules((r) => wideSelectors.push(...effectiveSelectors(r)))
  })
  yes(wideSelectors.some((s) => /\.au-fld-extra\b/.test(s)),
     '★宽档规则包含审计页展开锚点 .au-fld-extra')
  yes(wideSelectors.some((s) => /\.lg-fld-extra\b/.test(s)),
     '★宽档规则包含调用日志展开锚点 .lg-fld-extra')
  yes(wideSelectors.some((s) => /\.mp-filter-toggle--all-fit\b/.test(s)),
     '★宽档隐藏开关靠 --all-fit 修饰类（不是无条件隐藏）')
  yes(!wideSelectors.some((s) => /^\s*\.lg-filter-toggle\s*$/.test(s)),
     '★宽档不无条件隐藏调用日志开关（否则第 5–7 项不可达）')

  const lgExtraTarget: Target = {
    classes: tplClassSet('lg-fld-extra', logsTpl),
    tag: 'div',
    dynamic: tplDynamic('lg-fld-extra', logsTpl),
  }
  contract('★宽档调用日志第 4 项显示（display:flex !important）', 'display', lgExtraTarget, 'wide',
    (v, imp) => v === 'flex' && imp)
  const badLgVisibility = visibilityViolations('lg-fld-extra', lgExtraTarget)
  yes(badLgVisibility.length === 0,
     `★调用日志第 4 项及其后代没有可见性改写（静态无法证明安全）${badLgVisibility.length ? `：${badLgVisibility.slice(0, 3).join('；')}` : ''}`)
  const badLgNarrow = stageRefs.narrow.filter((ref) => {
    const c = candidates('display', lgExtraTarget, ref)
    return c.some((x) => x.unverifiable) || c.some((x) => x.important)
  })
  yes(badLgNarrow.length === 0,
     `★窄档调用日志第 4 项不被 !important 钉死${badLgNarrow.length ? `：失败于 ${badLgNarrow.map((r) => r.viewport + 'px').join('/')}` : ''}`)

  const lgToggleTarget: Target = {
    classes: tplClassSet('lg-filter-toggle', logsTpl),
    tag: 'button',
    dynamic: tplDynamic('lg-filter-toggle', logsTpl),
  }
  lgToggleTarget.classes.add('el-button')
  const badLgWide = stageRefs.wide.filter((ref) => {
    const c = candidates('display', lgToggleTarget, ref)
    const w = winnerOf(c)
    return c.some((x) => x.unverifiable) || (w && normDisplay(w.value) === 'none')
  })
  yes(badLgWide.length === 0,
     `★宽档调用日志开关保持可用${badLgWide.length ? `：失败于 ${badLgWide.map((r) => r.viewport + 'px').join('/')}` : ''}`)
  const badLgToggleHidden = badHiddenAtNarrow(lgToggleTarget)
  yes(badLgToggleHidden.length === 0,
     `★窄档调用日志开关没有被透明/遮挡/裁剪藏掉${badLgToggleHidden.length ? `：失败于 ${badLgToggleHidden.join('；')}` : ''}`)
  const badLgToggleDesc = toggleDescendantProblems('lg-filter-toggle')
  yes(badLgToggleDesc.length === 0,
     `★调用日志开关后代没有可见性/位移改写${badLgToggleDesc.length ? `：${badLgToggleDesc.slice(0, 3).join('；')}` : ''}`)

  for (const [name, file, expected, folded] of [
    // 项目列表只有 2 个查询条件，直接常显，与全局变量同口径（0 个收起项、无展开开关）。
    ['项目列表', 'src/views/ProjectListView.vue', 2, 0],
    ['全局变量', 'src/views/ProjectVarsView.vue', 2, 0],
    ['资源库', 'src/views/AssetLibraryView.vue', 3, 0],
    ['用户管理', 'src/views/UserManagementView.vue', 3, 0],
  ] as const) {
    const raw = read(file)
    const t = raw.slice(0, raw.indexOf('<script'))
    const fs = t.match(/<div class="mp-fld(?:\s[^"]*)?"[^>]*>/g) ?? []
    const hidden = fs.filter((f) => /v-show="filterExpanded"/.test(f))
    yes(fs.length === expected, `${name}：筛选项数量 ${expected}（实测 ${fs.length}）`)
    yes(hidden.length === folded, `${name}：收起项数量 ${folded}（实测 ${hidden.length}）`)
    if (folded === 0) {
      yes(!/(?:au|lg)-filter-toggle/.test(t), `${name}：没有多余的展开开关`)
    } else {
      yes(folded === 1 && /au-fld-extra/.test(hidden[0] ?? ''),
          `${name}：收起项挂在宽档可展开的 au-fld-extra 锚点`)
      yes(/class="au-filter-toggle mp-filter-toggle--all-fit"/.test(t),
          `${name}：展开开关挂 --all-fit（宽档自动展开后隐藏）`)
    }
  }
}

/* ===========================================================================
 * 5) 调用统计不再展示接口维度列表
 * ========================================================================= */
console.log('\n== 5) 调用统计：去掉接口列表 ==')
{
  const raw = read('src/views/LogStatsView.vue')
  /* ⚠️ 必须先剥 HTML 注释再断「已删」：本轮删除处留了一段说明注释，里面
     原样写着「最慢接口 Top 10」「僵尸 Stub」—— 不剥就恒红，而被逼着把
     注释删掉又会丢掉「为什么删」的来龙去脉。 */
  const v = raw.replace(/<!--[\s\S]*?-->/g, '')
  yes(!/最慢接口/.test(v), '★「最慢接口 Top 10」已删（接口明细去调用日志页看）')
  yes(!/僵尸 Stub/.test(v), '★「僵尸 Stub」已删')
  yes(!/stats\.top_slow/.test(v) && !/stats\.never_hit_stubs/.test(v),
     '★两张表的数据源也不再绑定（留着一半等于留了个空壳）')
  // 保留的聚合段一个都不能少（2026-10-30：文案 i18n 化，挂 logs.trend /
  // logs.statusDist / logs.unmatched 键；unmatched 同时是指标卡 label，钉 h2 行）
  for (const [key, label] of [['logs.trend', '请求趋势'], ['logs.statusDist', '状态码分布'], ['logs.unmatched', '未命中路径']] as const) {
    yes(new RegExp(`t\\('${key}'\\)`).test(v), `（防误伤）保留「${label}」（${key}）`)
  }
  yes(/stats-body stats-scroll/.test(v), '（防误伤）.stats-body.stats-scroll 仍在（一屏滚动区守卫依赖它）')
}

console.log('\n== 6) 六页查询栏统一：统一模板类名 + 默认不超过 3 项 ==')
{
  /* 2026-10-29（用户：「将项目列表、全局变量、资源库、审计日志和用户管理
     几个页面都按刚才调用日志的查询栏规则来统一」）。
     统一的规则只有三条，全部钉住：
       ① 栅格带 .mp-grid--4 —— 这是统一后的**模板类名**；宽档实际列数由
          theme.css 的 `.mp-grid.mp-grid-fixed{repeat(5)}` 决定（`--4`
          当前没有对应 CSS 规则，别按名字去实现 4 列：审计页宽档是
          4 条件 + 按钮 = 5 格，改 4 列会让按钮换行，见第 4 节守卫）；
       ② 查询栏按钮组不带 --wide —— --4 下 3 项 + span1 = 4 格满行，
          span2 会把按钮顶到第二行（这正是用户截图里那个"换行"）；
       ③ 收起态可见筛选项 ≤ 3 —— 3 项 + 按钮正好一行；超过就又换行了。
     ⚠️ 第 ③ 条数的是**没有 v-show="filterExpanded" 的** .mp-fld：v-show 的
     那些收起时 display:none、不占格，不算在内。 */
  const PAGES = [
    'ProjectListView', 'ProjectVarsView', 'AssetLibraryView',
    'AuditLogsView', 'UserManagementView', 'LogListView',
  ]
  for (const name of PAGES) {
    const v = read(`src/views/${name}.vue`)
    const tpl = v.slice(0, v.indexOf('<script'))
    const query = /<div class="mp-sec mp-query">([\s\S]*?)<\/form>/.exec(tpl)?.[1] ?? ''
    yes(/class="mp-grid mp-grid-fixed mp-grid--4"/.test(query),
       `${name}：查询栏栅格带 --4（统一类名；宽档实际 5 列）`)
    yes(!/mp-acts--wide/.test(query),
       `${name}：查询栏按钮组不带 --wide（--4 下会顶到第二行）`)
    const flds = query.match(/<div class="mp-fld(?:\s[^"]*)?"[^>]*>/g) ?? []
    const alwaysOn = flds.filter((f) => !/v-show="filterExpanded"/.test(f)).length
    yes(alwaysOn <= 3, `${name}：收起态可见 ${alwaysOn} 项 ≤ 3（3 项 + 按钮 = 一行 ${alwaysOn + 1} ≤ 4 格）`)
  }
}

console.log('\n== 7) 新增类按钮归操作栏左侧（.mp-bar-l）==')
{
  /* 2026-10-29（用户两次强调）：
     ①「之前让你改的几个页面新增功能都有问题，应该放在左侧，和批量重置等
        功能一样放在同一个背景里」—— 曾把「新建」放到 .mp-bar-r（右组），
        窄屏下它和左侧批量按钮抢宽度，用户截图里「新建用户」直接压在
        「批量禁用」上。
     ② 所以规则是：新增属于列表级写入入口，与计数 / 批量操作同组同背景，
        右侧 .mp-bar-r 只留"对整表导出"这类动作（当前只有调用日志页在用）。
     ⚠️ 判据用**标签出现位置**而不是 grep 字符串：这几页的注释里都还会
     提到 .mp-bar-r（解释为什么搬走），抓着字符串会误报。 */
  const CASES: Array<[string, string]> = [
    ['ProjectListView', '新建项目'],
    ['ProjectVarsView', '新建变量'],
    ['AssetLibraryView', '新增'],
    ['UserManagementView', '新建用户'],
  ]
  for (const [name, label] of CASES) {
    const v = read(`src/views/${name}.vue`)
    const tpl = v.slice(0, v.indexOf('<script'))
    const barAt = tpl.indexOf('class="mp-sec mp-bar"')
    const bar = barAt >= 0 ? tpl.slice(barAt, tpl.indexOf('mp-tbl-scroll', barAt)) : ''
    yes(bar !== '', `${name}：（前提）能定位到 .mp-bar 区块`)
    yes(!/<div class="mp-bar-r">/.test(bar),
       `${name}：操作栏已无右侧 .mp-bar-r（新增不单挂在右边）`)
    const lAt = bar.indexOf('<div class="mp-bar-l">')
    const btnAt = spanTextAt(bar, label)
    yes(lAt >= 0 && btnAt > lAt,
       `★${name}：「${label}」在 .mp-bar-l 内（与批量操作同组同背景）`)
  }
}

console.log('\n== 8) 全站操作列图标化（含弹窗表格）==')
{
  /* 2026-11-07 用户：「系统设置里有部分菜单里操作按钮还带中文，且颜色不对看不清」。
     上一轮只改了主列表页，弹窗表格里的操作列（授权管理、可选用户、变量选择）
     漏了 —— 同一缺陷面散在多张表里。这条按**识别键**穷举全部视图，而不是
     钉某一页：以后新增操作列（colOps / colActions / columns.actions）也必须
     走图标按钮，文字动作按钮会当场把守卫打红。 */
  const views = readdirSync(`${root}src/views`).filter((f) => f.endsWith('.vue'))
  let scanned = 0
  for (const file of views) {
    const src = read(`src/views/${file}`)
    for (const m of src.matchAll(/<el-table-column\b[^>]*>/g)) {
      if (!/colOps|colActions|columns\.actions/.test(m[0])) continue
      scanned++
      const end = src.indexOf('</el-table-column>', m.index! + m[0].length)
      const col = src.slice(m.index!, end)
      const where = `${file}:${src.slice(0, m.index!).split('\n').length}`
      yes(/class="(?:mp-ops|vars-ops)"/.test(col),
        `${where} 操作列使用图标按钮容器（mp-ops / vars-ops）`)
      /* 反向判据：el-button 开标签后第一段可见内容若是中文或 `{{ t(`，就是
         文字动作按钮（图标按钮的内容以 `<el-icon` 开头，不会命中）。 */
      const textBtn = /<el-button\b[^>]*>\s*([^<{]*[一-鿿]|\{\{\s*t\()/.test(col)
      yes(!textBtn, `${where} ★操作列没有带文案的 el-button（图标化的本体）`)
    }
  }
  /* 2026-11-17：系统设置的数据源预设 / AI 配置两个 Tab 由表格改成卡片列表，
     操作入口改为 .mp-cfg-actions 里的 el-button（与项目设置同款），
     全站 views 里的表格操作列从 10 降到 8；下限随实现下调，仍保留「非空扫」判据。 */
  yes(scanned >= 8, `（前提）扫到 ${scanned} 个操作列 ≥ 8，避免空扫假绿`)
}

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails > 0) { console.log('有断言失败'); process.exit(1) }
console.log('全部通过')
