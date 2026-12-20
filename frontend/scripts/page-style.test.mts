/**
 * 列表页页头 / 筛选行样式抽到全局 theme.css（2026-10-10）。
 *
 * 跑法（scripts/ 下无测试运行器，见 scripts/README.md）：
 *   cd frontend && node --experimental-strip-types scripts/page-style.test.mts
 * 预期末行「全部通过」，退出码 0。
 *
 * ================================ 断言清单（7 组）================================
 *   1) theme.css 里有 `.page-header` / `.page-title` / `.page-subtitle` /
 *      `.page-filters` / `.page-filter-input`，且是**全局**样式（无 `:deep()`）、
 *      且 `main.ts` 真的 import 了它
 *   2) ProjectListView / AuditLogsView 不再自带这三段的定义，但模板里的
 *      `class="page-header"` 等**用法仍在**；同文件 `.surface` / `.toolbar`
 *      等其它样式一个都没被误删
 *   3) `.page-filters` 的栅格规格逐字钉死（含那串 min(200px, 100%)）
 *  3b) ★ 2026-10-10 二轮：`.page-title` 22px → 14px（对齐 LogListView 的
 *      `.lg-title`），且**层级靠字重/颜色而不是字号**撑住
 *   4) ★ 抽到全局的值与 **git 历史里两个旧页面的副本逐字一致**
 *      —— ⚠️ `.page-title` 自 2026-10-10 起**例外**：那次是有意改渲染，
 *        所以这一条改成「除 font-size 外逐字一致 + font-size 22→14 逐字钉死」，
 *        比原来的「整条相等」更严（见 group 4 的注释）
 *   5) 负向守卫：全仓其它 `.vue` 也没人自带这套定义（防止第三份副本重新长出来）
 *   6) ★ `.op-code-input` 也抽到全局（BankOpDialog scoped → theme.css），
 *      本地副本已删、死类 `op-expand-dark` 已清
 *
 * ⚠️ 本文件与 `asset-library-edit.test.mts` 同一性质：**源码形状断言，只管字符串
 *   不管运行时**。仓库没有 vitest / jsdom 也没有 SFC 编译链，`.vue` 在 node 里
 *   import 不了。它成立的原因是这次改动的产物全是**纯 CSS 文本**——CSS 的渲染结果
 *   只由「选择器 + 声明」决定，把两段文本比对到逐字相同，就等于比对到逐像素相同。
 *   真正管运行时兜底的是 `npm run vue-tsc`（模板类型）与浏览器实测。
 *
 * ⚠️ 第 4 组的基线取自 git 历史，而不是把期望值硬写在本文件里。这是刻意的：
 *   基线的唯一价值是「旧页面当时**真实**长什么样」，写死一份就退化成了自己断言
 *   自己。代价是本文件依赖 git（本仓测试都在仓库内跑，成立）；为防止本轮改动
 *   提交后基线消失，`baseline()` 会退到 `git log -S` 找到的「删掉它们的那次提交」
 *   的父提交，并把实际用的是哪个 ref 打印出来 —— 换基线时不会是无声无息的。
 *   ⚠️ 基线是**2026-10-10 之前**的历史快照，所以它记的是 22px 的标题。第二轮
 *     把标题改成 14px 之后，「与基线逐字一致」这条断言按定义就该红了 —— 那不是
 *     回归，是我们**主动**改的渲染。所以 group 4 把 `.page-title` 单列出来：
 *     剥掉 font-size 后要求其余声明仍逐字一致，再把 font-size 的 22 → 14 钉死。
 *     这样既不会因为「改了一处就整组放行」而放松，又不会把有意的改动误判成回归。
 * ===========================================================================
 */
import { readFileSync, readdirSync } from 'node:fs'
import { execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { createHash } from 'node:crypto'
import ts from 'typescript'
import { parse as parseSfc } from '@vue/compiler-sfc'
import { parse as parseHtml } from '@vue/compiler-dom'
import {
  contentRogueRules, declsOf, directiveProblems, hasActiveTabResetWatch, lastCompound, norm,
  propProblems, rogueHeightRules,
  rulesOf, skipCssParens, skipCssString, skipCssUrl, splitSelList,
  stripCssComments, topRuleBody, topRuleCount,
} from './_view-guard-lib.mts'

let fails = 0
let pass = 0

function eq(actual: unknown, expected: unknown, label: string) {
  const a = JSON.stringify(actual), e = JSON.stringify(expected)
  if (a !== e) {
    console.error(`✗ ${label}\n    实际 ${a}\n    期望 ${e}`)
    fails++
  } else {
    pass++
    console.log(`✓ ${label}`)
  }
}
function yes(cond: boolean, label: string) {
  if (cond) { pass++; console.log(`✓ ${label}`) }
  else { console.error(`✗ ${label}`); fails++ }
}

const ROOT = fileURLToPath(new URL('../../', import.meta.url))
const read = (rel: string): string => readFileSync(new URL(`../${rel}`, import.meta.url), 'utf8')

const theme = read('src/styles/theme.css')
const main = read('src/main.ts')

/** 通用源码剥注释（.vue / .ts）：HTML 注释**整段**删除，再剥 CSS 注释。
 *  ⚠️ 不能拿它扫 theme.css：CSS 里的 `<!--` / `-->` 只是 CDO/CDC token，
 *  中间规则照常生效；整段删会制造盲区（终审实测可藏 `.mp-fld-l` 定宽规则）。
 *  theme.css 走 stripCssComments。 */
/** 剥 HTML 注释：用真正的 HTML 解析器拿 COMMENT 节点的字节区间再删。
 *  ⚠️ 不能手写 `indexOf('<!--')`：属性值 / `<title>` / `<textarea>` 里的
 *  `<!--` 不是注释，手写扫描会把后面的真实 `<style>`/`<link>` 整段吞掉
 *  （2026-11-03 审计实测 N1-N4）。解析器还会把 `<style>`/`<script>` 当
 *  raw text，字符串里的 `<!--` 不会被误判。 */
const stripHtmlComments = (s: string): string => {
  const ranges: Array<[number, number]> = []
  try {
    const ast = parseHtml(s, { comments: true }) as unknown as { children?: unknown[] }
    const walk = (n: any): void => {
      if (!n || typeof n !== 'object') return
      if (n.type === 3 && n.loc?.start?.offset != null && n.loc?.end?.offset != null) {
        ranges.push([n.loc.start.offset, n.loc.end.offset])
      }
      for (const c of n.children ?? []) walk(c)
    }
    walk(ast)
  } catch { /* 解析失败不剥注释 → 后续判据 fail-closed */ }
  if (!ranges.length) return s
  ranges.sort((a, b) => a[0] - b[0])
  let out = ''
  let i = 0
  for (const [a, b] of ranges) {
    if (a < i) continue
    out += s.slice(i, a) + ' '
    i = b
  }
  return out + s.slice(i)
}
const stripComments = (s: string): string =>
  stripCssComments(stripHtmlComments(s))
/** 把 CSS 字符串字面量替换成空格（保留其余源码）。用于 at-rule/反斜杠/嵌套
 *  判据：`content: "@import"` 是文本，不是导入。 */
const stripCssStrings = (s: string): string => {
  let out = ''
  let i = 0
  while (i < s.length) {
    if (s[i] === '"' || s[i] === "'") {
      i = skipCssString(s, i)
      out += ' '
      continue
    }
    /* 未加引号的 url(...) 也是「值」：里面的 `&` / 反斜杠不是 at-rule
       或选择器语法（data URL 很常见）。 */
    if ((s[i] === 'u' || s[i] === 'U') && s.slice(i, i + 4).toLowerCase() === 'url(') {
      i = skipCssUrl(s, i)
      out += ' '
      continue
    }
    out += s[i]
    i++
  }
  return out
}
/** CSS 块结构：嵌套（样式规则里再出现 `{`）与 EOF 未闭合。
 *  theme.css 与本地 `<style>` 共用同一份词法（字符串/url/函数感知）。 */
const cssBlockIssues = (css: string): { nested: boolean; unclosed: boolean } => {
  const s = stripCssComments(css)
  const stack: boolean[] = []   // true = at-rule 块（可含规则），false = 样式规则块
  let boundary = 0
  let i = 0
  while (i < s.length) {
    const ch = s[i]
    if (ch === '"' || ch === "'") { i = skipCssString(s, i); continue }
    if ((ch === 'u' || ch === 'U') && s.slice(i, i + 4).toLowerCase() === 'url(') {
      i = skipCssUrl(s, i)
      continue
    }
    /* 函数值里的 `{` / `}` / `;` 都不是块结构（见 skipCssParens）。 */
    if (ch === '(' || ch === '[') { i = skipCssParens(s, i); continue }
    if (ch === '{') {
      if (stack.length > 0 && stack[stack.length - 1] === false) {
        return { nested: true, unclosed: false }
      }
      stack.push(s.slice(boundary, i).trim().startsWith('@'))
      boundary = i + 1
    } else if (ch === '}') {
      stack.pop()
      boundary = i + 1
    } else if (ch === ';') {
      boundary = i + 1
    }
    i++
  }
  return { nested: false, unclosed: stack.length > 0 }
}
/**
 * 找出「选择器列表中含 sel」的那一条规则，压成 `选择器 { 声明 }`；找不到返回 null。
 * 选择器列表整体参与比对 —— 否则有人写 `.foo, .page-header {`（给页面标题也套上
 * 栅格）时，下面那些「只断 .page-header 的声明」的判据照样绿。
 */
function ruleOf(css: string, sel: string): string | null {
  for (const r of rulesOf(css)) {
    if (r.sels.includes(sel)) return `${r.sels.join(', ')} { ${r.body} }`
  }
  return null
}
/** 某选择器出现在**几条**规则里。必须钉死为 1 —— 见 group 1 的「唯一性」注释。 */
function ruleCount(css: string, sel: string): number {
  let n = 0
  for (const r of rulesOf(css)) if (r.sels.includes(sel)) n++
  return n
}
/** 从一条规则里取某个属性的值（保留 !important）。取不到返回 ''。 */
function propOf(rule: string | null, prop: string): string {
  /* ⚠️ 三条都不能省（2026-11-03 审计逐条证伪）：
     ① `i`：CSS 属性名与关键字大小写不敏感，`MAX-WIDTH:56px` /
        `overflow:HIDDEN` 在浏览器里照样生效，守卫却全绿；
     ② 取**最后一条**：同一规则内重复声明是后者胜（`font-size:12.5px;
        font-size:0` 浏览器按 0 渲染），原先只取第一条会读到失效值；
     ③ 跳过**空值**：`width:56px; width:;` 里的 `width:;` 是无效声明，
        浏览器丢弃它、保留前一条 56px，而「取最后一条」会读到空串 →
        守卫又全绿。空串不代表属性被清掉，只代表这条声明无效。 */
  const re = new RegExp(`(?:^|[;{\\s])${prop}\\s*:\\s*([^;]*)`, 'gi')
  const all = [...(rule ?? '').matchAll(re)].filter((m) => norm(m[1]) !== '')
  return norm(all.length ? all[all.length - 1][1] : '')
}
/** 定义式（`.page-title {`）判据。`class="page-title"` 这种用法式不匹配。 */
const defines = (css: string, cls: string): boolean =>
  new RegExp(`\\.${cls}\\s*[,{]`).test(stripCssComments(css))

/* ---- 选择器形状判据（theme.css 与 .vue 本地样式共用）--------------------- */
/** 去掉选择器里的字符串，避免把 `[data-x="span"]` 当类型选择器、
 *  `[data-x="[class]"]` 当 class 属性选择器。 */
const selNoStrings = (s: string): string => {
  let out = ''
  let i = 0
  while (i < s.length) {
    if (s[i] === '"' || s[i] === "'") {
      i = skipCssString(s, i)
      out += ' '
      continue
    }
    out += s[i]
    i++
  }
  return out
}
/** 去掉属性选择器（含 `*=` 操作符），只留类/类型/伪类骨架。 */
const selNoAttrs = (s: string): string => s.replace(/\[[^\]]*\]/g, '')
/** 裸元素类型：必须位于选择器起点或组合符/逗号/括号之后。
 *  `.span` / `.foo-label` 是类名，不能算。 */
const BARE_TYPE = /(?:^|[\s>+~,(])(?:span|div|label)(?![\w-])/i
/** targeting class 的属性选择器（含 namespace 与存在性写法）。 */
const CLASS_ATTR = /\[\s*(?:\*?\|)?\s*class\b/i
/** targeting class 的**真实**判据（见下）。 */
const NOT_CLASS = /:\s*not\(\s*\[\s*class\s*\]\s*\)/gi
const targetsClassAttr = (sel: string): boolean =>
  CLASS_ATTR.test(sel.replace(NOT_CLASS, ''))
/** 能绕过「类名/类型」限制的结构性伪类。 */
const STRUCTURAL_PSEUDO = /:(?:not|is|where|has|nth-|first-|last-|only-)/i
/** 查询栏子树：mp-query / mp-query-body / mp-grid / mp-grid--4 / mp-grid-fixed。 */
const inQueryTree = (s: string): boolean =>
  /(?:^|[^\w-])mp-(?:query|grid)(?:-{1,2}[\w]+)*(?![\w-])/i.test(s)
/** 状态伪类：命中与否取决于运行期状态/环境，不受类名骨架约束。
 *  查询栏子树里出现 = 可能按 hover/focus/disabled 等重排 label，
 *  绕过「显式类选择器」限制（2026-11-03 审计 P0-2）。 */
const STATE_PSEUDO = new Set([
  'hover', 'active', 'focus', 'focus-visible', 'focus-within', 'target', 'target-within',
  'visited', 'link', 'any-link', 'checked', 'indeterminate', 'default', 'disabled', 'enabled',
  'read-only', 'read-write', 'placeholder-shown', 'valid', 'invalid', 'in-range', 'out-of-range',
  'required', 'optional', 'user-valid', 'user-invalid', 'defined', 'empty', 'root', 'scope',
  'host', 'host-context', 'open', 'popover-open', 'fullscreen', 'modal', 'autofill',
  'playing', 'paused', 'seeking', 'buffering', 'stalled', 'muted', 'picture-in-picture',
  'current', 'past', 'future', 'local-link',
])
/** 顶层复合选择器切分：组合符（空白 / > / + / ~ / ,）在括号外才算。
 *  伪类参数里的空白与逗号由 skipCssParens 整体跳过。 */
const splitSelCompounds = (sel: string): string[] => {
  const out: string[] = []
  let start = 0
  let i = 0
  while (i < sel.length) {
    const c = sel[i]
    if (c === '"' || c === "'") { i = skipCssString(sel, i); continue }
    if (c === '[' || c === '(') { i = skipCssParens(sel, i); continue }
    if (c === '\\') { i += 2; continue }
    if (c === '>' || c === '+' || c === '~' || c === ',' || /\s/.test(c)) {
      out.push(sel.slice(start, i))
      start = i + 1
    }
    i++
  }
  out.push(sel.slice(start))
  return out.map((x) => x.trim()).filter(Boolean)
}
/** 一个复合选择器里「没有类/类型/属性/`*` 锚点」的伪类。
 *  ⚠️ **返回值的语义**是「这个复合选择器不足以约束它匹配谁」的证据列表。
 *  几条容易写错、已由审计实测过的规则：
 *  - `:has(...)` 的主体是**包含**该内层的任意祖先（body/html 都可能命中）
 *    → 内层有锚点**不能**给主体记锚定，必须把 `:has` 本身算作无锚点
 *    （`2026-11-03 审计 P0-1`：`:has(.mp-page){display:none}` 曾 rc=0，
 *    Chromium 里 body/html 都变 display:none）。
 *  - `:deep/:global/:slotted` 的内层是**实际目标**，外层锚点不能抑制内层
 *    的 free（`2026-11-03 审计 P0-2`：`.mp-page:deep(:defined)` 曾 rc=0，
 *    编译成 `.mp-page[data-v] :defined`，命中全部后代）。
 *  - `:is/:where` 的某个分支是 `:has(...)` 时，`:has` 的空返回**不是**锚点
 *    （否则 `:is(:has(.mp-page))` 整条被放行）。
 *  - 伪元素（`::before`）不选择元素本身；legacy 写法 `:before` / `:after` /
 *    `:first-line` / `:first-letter` 同样是伪元素（不是伪类）。
 */
const LEGACY_PSEUDO_ELEMENTS = new Set(['before', 'after', 'first-line', 'first-letter'])
const compoundFreePseudos = (compound: string, inherited: boolean): string[] => {
  let anchored = inherited
  const free: string[] = []
  let i = 0
  while (i < compound.length) {
    const c = compound[i]
    if (c === '"' || c === "'") { i = skipCssString(compound, i); continue }
    if (c === '[') { i = skipCssParens(compound, i); anchored = true; continue }
    if (c === '\\') { i += 2; continue }
    if (c === '.' || c === '#') {
      anchored = true
      i++
      while (/[\w-]/.test(compound[i] ?? '')) i++
      continue
    }
    if (c === '*') { anchored = true; i++; continue }
    if (c === ':') {
      const dbl = compound[i + 1] === ':'
      let j = i + (dbl ? 2 : 1)
      const start = j
      while (/[\w-]/.test(compound[j] ?? '')) j++
      const name = compound.slice(start, j).toLowerCase()
      let inner: string | null = null
      if (compound[j] === '(') {
        const end = skipCssParens(compound, j)
        inner = compound.slice(j + 1, end - 1)
        j = end
      }
      const scopePseudo = inner !== null && /^(?:v-)?(?:deep|global|slotted)$/.test(name)
      if (!dbl && LEGACY_PSEUDO_ELEMENTS.has(name)) {
        /* legacy 单冒号伪元素：和 `::before` 同语义，不是元素本身。 */
        anchored = true
      } else if (scopePseudo) {
        /* Vue 编译期伪类：**内层才是实际目标**，外层锚点只决定作用域。
           所以这里直接返回内层的判据，不让 `.mp-page` 的类锚点把
           `:deep(:defined)` 洗白（2026-11-03 审计 P0-2：
           `.mp-page:deep(:defined)` 编译成 `.mp-page[data-v] :defined`，
           命中页面内全部后代，而旧代码因 `anchored ? [] : free` 放行）。 */
        return splitSelCompounds(inner!)
          .flatMap((alt) => compoundFreePseudos(alt, false))
      } else if (!dbl) {
        if (name === 'has') {
          /* `:has(...)` 是**主体的附加条件**，不改变主体是谁：
             `.mp-sel:has(.el-button)` 的主体仍是 `.mp-sel`，不能因为内层
             有类就给它记锚点，也不能因为内层没锚点就把主体判成无锚点。
             但主体本身没有锚点时，`:has(.mp-page)` 匹配的是「包含 .mp-page
             的任意祖先」= body/html，必须算作无锚点
             （2026-11-03 审计 P0-1：它会让 body/html 一起 display:none）。 */
          if (!anchored) free.push(`:${name}`)
        } else if (inner !== null && /^(not|is|where)$/.test(name)) {
          /* ⚠️ round10 复核裁决（querySelectorAll 实测，勿按审计报告改回）：
             `.zz:is(:has(.mp-page))` / `.zz:has(.a):has(.mp-page)` 的主体
             仍是 `.zz`（实测命中集 ⊆ .zz 元素），带锚点前缀时 :is/:where/
             :has 只是附加条件 —— 放行是**正确**语义，不是逃逸；真正危险
             的裸形态（`:is(:has(.mp-page))` 主体 *）由 `!anchored` 门控
             正常拦截。收集（free.push）保持门控在 !anchored 下。 */
          if (!anchored) {
            free.push(`:${name}`)
            if (name !== 'not') {
              const results = splitSelCompounds(inner).map((a) => compoundFreePseudos(a, false))
              /* 分支里只要出现 `:has` 就不能算锚住：`:is(:has(.x))` 匹配
                 「包含 .x 的任意祖先」，主体仍然不受约束。
                 ⚠️ 用递归收集而非字符串正则：`[data-x="has("]` 的字符串
                 字面量能骗过 `has\s*\(` 正则（round10 P0-1f 的真实成分）。 */
              const hasHas = splitSelCompounds(inner).some((a) =>
                compoundFreePseudos(a, false).some((f) => f === ':has'))
              if (!hasHas && results.every((r) => r.length === 0)) anchored = true
              else for (const r of results) free.push(...r)
            }
          }
        } else if (!anchored) {
          free.push(`:${name}`)
        }
      } else if (inner !== null && /^v-(?:deep|global|slotted)$/.test(name)) {
        /* 旧写法 `::v-deep(...)`：同 scopePseudo，内层才是目标。 */
        return splitSelCompounds(inner)
          .flatMap((alt) => compoundFreePseudos(alt, false))
      } else {
        /* 伪元素本身就是锚点：`::-webkit-scrollbar-thumb:hover` 只作用于
           滚动条伪元素，不可能命中 label。 */
        anchored = true
      }
      i = j
      continue
    }
    /* 标识符起点：ASCII 字母/下划线，或任意非 ASCII 字符（CSS ident 允许）。 */
    if (/[A-Za-z_]/.test(c) || c.charCodeAt(0) >= 0x80) {
      let j = i
      while (/[\w-]/.test(compound[j] ?? '')) j++
      /* 命名空间前缀 `ns|type` / `*|type` / `|type` 也是类型锚点。 */
      if (compound[j] === '|' && compound[j + 1] !== '|') {
        j++
        while (/[\w-]/.test(compound[j] ?? '')) j++
      }
      anchored = true
      i = j
      continue
    }
    i++
  }
  return anchored ? [] : free
}
const unanchoredPseudoClasses = (sel: string): string[] =>
  splitSelCompounds(sel).flatMap((c) => compoundFreePseudos(c, false))
/** 选择器里所有伪类名（不含伪元素），用于状态伪类禁令。
 *  递归进入函数参数：`.mp-query:is(:hover)` 里的 hover 也必须看到。 */
const pseudoClassNames = (sel: string): string[] => {
  const out: string[] = []
  let i = 0
  while (i < sel.length) {
    const c = sel[i]
    if (c === '"' || c === "'") { i = skipCssString(sel, i); continue }
    if (c === '[') { i = skipCssParens(sel, i); continue }
    if (c === '\\') { i += 2; continue }
    if (c === ':') {
      let j = i + 1
      const dbl = sel[j] === ':'
      if (dbl) j++
      const start = j
      while (/[\w-]/.test(sel[j] ?? '')) j++
      const name = sel.slice(start, j).toLowerCase()
      if (!dbl) out.push(name)
      if (sel[j] === '(') {
        const end = skipCssParens(sel, j)
        /* `:is/:not/...` 的参数是真选择器；`::v-deep(...)` 的参数同样。
           其余伪元素参数（`::part(x)`）不是元素选择器。 */
        if (!dbl || /^v-(?:deep|global|slotted)$/.test(name)) {
          out.push(...pseudoClassNames(sel.slice(j + 1, end - 1)))
        }
        j = end
      }
      i = j
      continue
    }
    i++
  }
  return out
}
/**
 * 从一条「选择器 { 声明 }」里**摘掉 font-size 这条声明**，其余原样返回。
 *
 * 用途（2026-10-10 二轮）：标题 22px → 14px 是有意改的渲染，group 4 的
 * 「与 git 基线逐字一致」对它按定义就该红。直接把它移出比对范围就是**放松**
 * —— 那样改任何一个别的属性（字重、颜色、行高、外边距）也照样绿。
 * 正确的做法是「除 font-size 外必须逐字一致」+「font-size 的旧值新值都钉死」，
 * 这样既放过那**唯一**有意的改动，又把其余声明继续按字节锁住。
 */
const withoutFontSize = (rule: string | null): string =>
  (rule ?? '').replace(/(?:^|[;{\s])font-size\s*:[^;}]*/g, ' ').replace(/\s+/g, ' ').trim()

/** 取一个 `.vue` 里全部 `<style>` 段的内容（可能有多段，拼在一起）。
 *  ⚠️ 用 `@vue/compiler-sfc` 解析，不再手写 HTML 扫描：属性值 / `<title>` 里的
 *  `<!--`、脚本字符串里的 `'<style>'`、`<STYLE>` 大小写与 `</style >` 都由
 *  真正的解析器处理（2026-11-03 审计实测手写版会吞掉整段样式）。
 *  ⚠️ 解析 CSS 规则**只能喂这一段**：整份 SFC 拿去跑 `ruleOf`，`<style scoped>`
 *  这个标签名会被算进「选择器」那半截。 */
const styleParseErrors: string[] = []
function styleOf(vue: string, label = 'unknown.vue'): string {
  const out: string[] = []
  try {
    const { descriptor, errors } = parseSfc(vue, { filename: label })
    for (const e of errors) styleParseErrors.push(`${label}: ${(e as any)?.message ?? String(e)}`)
    for (const s of descriptor.styles) out.push(s.content)
  } catch (e) {
    styleParseErrors.push(`${label}: ${String(e)}`)
  }
  return out.join('\n')
}
const walkElements = (node: any, cb: (el: any) => void): void => {
  if (!node || typeof node !== 'object') return
  if (node.type === 1) cb(node)
  for (const c of node.children ?? []) walkElements(c, cb)
}
const elementText = (el: any): string =>
  (el.children ?? []).map((c: any) => (typeof c?.content === 'string' ? c.content : '')).join('')
/** index.html 的 `<style>` 段：用 compiler-dom 的 HTML 解析器。 */
function styleOfIndex(html: string): string {
  const out: string[] = []
  try {
    const ast = parseHtml(html, { comments: true })
    walkElements(ast, (el) => {
      if (String(el.tag).toLowerCase() === 'style') out.push(elementText(el))
    })
  } catch (e) {
    styleParseErrors.push(`index.html: ${String(e)}`)
  }
  return out.join('\n')
}
/** 取脚本里的字符串字面量（含无插值模板字符串 / 模板片段）。
 *  ⚠️ 用 TypeScript 的 AST，不手写 JS 词法器：注释、正则字面量里的
 *  `/*`、模板串都不会让字符串漏掉（2026-11-03 审计实测）。 */
/** 建 SourceFile 并检查语法诊断：`ts.createSourceFile` 对语法错误**不抛异常**，
 *  错误只进 `parseDiagnostics`。不查它，一段语法坏掉的脚本会让字符串/import
 *  扫描静默少读（2026-11-03 审计 P1-2：`const __bad = (` 曾 rc=0）。 */
const createSourceFileChecked = (label: string, code: string, kind: ts.ScriptKind): ts.SourceFile | null => {
  let sf: ts.SourceFile
  try {
    sf = ts.createSourceFile(label, code, ts.ScriptTarget.Latest, true, kind)
  } catch (e) {
    styleParseErrors.push(`${label}: 脚本解析失败 ${String(e)}`)
    return null
  }
  const diags = (sf as unknown as { parseDiagnostics?: ts.Diagnostic[] }).parseDiagnostics ?? []
  for (const d of diags) {
    const msg = typeof d.messageText === 'string' ? d.messageText : d.messageText.messageText
    const pos = d.start === undefined ? '' : `@${d.start}`
    styleParseErrors.push(`${label}: 脚本语法错误 ${pos} ${msg}`)
  }
  return sf
}
const tsStringLiterals = (label: string, code: string, kind: ts.ScriptKind): string[] => {
  const out: string[] = []
  const sf = createSourceFileChecked(label, code, kind)
  if (!sf) return out
  const visit = (n: ts.Node): void => {
    if (ts.isStringLiteral(n) || ts.isNoSubstitutionTemplateLiteral(n)) out.push(n.text)
    else if (ts.isTemplateExpression(n)) {
      out.push(n.head.text)
      for (const s of n.templateSpans) out.push(s.literal.text)
    }
    ts.forEachChild(n, visit)
  }
  visit(sf)
  return out
}
/** import/require/import.meta.glob 的**实参**里的字符串。
 *  与「全部字符串字面量」分开：import 目标不做 prose 过滤（裸包名可以带
 *  空格），而普通字符串（文档/提示文案）仍按路径形状过滤。 */
const tsImportTargets = (label: string, code: string, kind: ts.ScriptKind): string[] => {
  const out: string[] = []
  /* round10 P0-6：`import(变量)` 的拼接拆词逃逸 —— `'./evil' + '.c' + 'ss'`
     存进变量再 import，每段都不像 .css。静态分析不追数据流，正解是
     fail-closed：import/require 的参数必须能静态求值成字符串；
     求不出来的记一条 offender 文本，调用方 pushCss 不匹配任何允许项 → 红。
     全仓现状 22 处动态 import 全部字面量（2026-11-03 实测）→ 0 误伤。 */
  const offenders: string[] = []
  const sf = createSourceFileChecked(label, code, kind)
  if (!sf) return out
  const add = (n: ts.Node): void => {
    if (ts.isStringLiteral(n) || ts.isNoSubstitutionTemplateLiteral(n)) out.push(n.text)
    else if (ts.isTemplateExpression(n) && n.templateSpans.length === 0) {
      /* 无插值模板串 = 字面量。⚠️ round11 P0-2：带插值的模板串不能按
         片段收集 —— `import(\`./evil${v}\`)` 的片段 `./evil` 与 `css`
         单独看都不像 .css，与字面量同路会静默放行；插值 = 运行时值，
         一律走哨兵（fail-closed）。 */
      out.push(n.head.text)
    } else {
      offenders.push(n.getText(sf).trim())
    }
  }
  const visit = (n: ts.Node): void => {
    if ((ts.isImportDeclaration(n) || ts.isExportDeclaration(n)) && n.moduleSpecifier) {
      add(n.moduleSpecifier)
    }
    if (ts.isCallExpression(n)) {
      const e = n.expression
      const dynamicImport = e.kind === ts.SyntaxKind.ImportKeyword
      const requireCall = ts.isIdentifier(e) && e.text === 'require'
      const metaGlob = ts.isPropertyAccessExpression(e) &&
        /^(?:glob|globEager)$/.test(e.name.text) && e.expression.getText(sf) === 'import.meta'
      if (dynamicImport || requireCall || metaGlob) for (const a of n.arguments) add(a)
    }
    ts.forEachChild(n, visit)
  }
  visit(sf)
  if (offenders.length) {
    out.push(`__unresolvable_import__ ${label}: ${offenders.join(' | ')}`)
  }
  return out
}
/** 对模板里的表达式做**受限静态求值**，返回它可能产生的字符串值。
 *  支持：字符串字面量、无插值模板串、`a + b` 拼接、`'x' + 5` 里的字面量部分、
 *  对象字面量里的 `href`/`src` 值。
 *  ⚠️ 无法确定时返回 `null`（调用方 fail-closed）——不能返回空数组，
 *  否则 `:href="someVar"` 会被当成「没有入口」而静默放行
 *  （2026-11-03 审计 P1-1 实测）。
 */
/** 表达式里是否出现「字符串形态」的语法（字符串字面量 / 模板串 / 字符串
 *  拼接；三元只看分支内部——分支本身不算）。round13 P0-1：`:is` 的判定线
 *  不能画在「TS 能否求值」，逃逸线在「运行时是否字符串」—— `st + y`、
 *  `cond ? 'style' : 'svg'`、`` `sty${x}` `` 求不出但运行时就是字符串，
 *  渲染真实 <style>。正解：表达式含字符串形态而求不出 → fail-closed；
 *  纯标识符/组件引用（运行时是组件对象，全仓合法用法）才放行。 */
const exprMentionsStringShape = (exp: string): boolean => {
  const sf = ts.createSourceFile('__exp.ts', `(${exp}\n)`, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)
  const root = sf.statements[0]
  if (!root || !ts.isExpressionStatement(root)) return true
  const visit = (n: ts.Node): boolean => {
    if (ts.isStringLiteral(n) || ts.isNoSubstitutionTemplateLiteral(n) || ts.isTemplateExpression(n)) return true
    if (ts.isBinaryExpression(n) && n.operatorToken.kind === ts.SyntaxKind.PlusToken) return true
    /* 三元不下判——递归分支内部（`a ? B : C` 纯标识符不算字符串形态）。 */
    if (ts.isConditionalExpression(n)) return visit(n.whenTrue) || visit(n.whenFalse)
    return n.getChildren().some(visit)
  }
  return visit((root as ts.ExpressionStatement).expression)
}
const staticStringValues = (exp: string): string[] | null => {
  const sf = ts.createSourceFile('__exp.ts', `(${exp}\n)`, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)
  /** 求值结果：字符串数组（对象字面量可能给出多个 href/src 值）。
   *  `null` = 静态求不出来。 */
  const evalNode = (n: ts.Node): string[] | null => {
    if (ts.isParenthesizedExpression(n)) return evalNode(n.expression)
    if (ts.isStringLiteral(n) || ts.isNoSubstitutionTemplateLiteral(n)) return [n.text]
    if (ts.isNumericLiteral(n)) return [n.text]
    if (ts.isBinaryExpression(n) && n.operatorToken.kind === ts.SyntaxKind.PlusToken) {
      const l = evalNode(n.left)
      const r = evalNode(n.right)
      if (l === null || r === null) return null
      /* 真正的拼接：`'./evil.' + 'css'` 必须得到 `./evil.css`，
         拆成两个值会各自都不以 .css 结尾而漏判（审计 P1-1 实测）。 */
      const out: string[] = []
      for (const a of l) for (const b of r) out.push(a + b)
      return out
    }
    if (ts.isTemplateExpression(n)) {
      let acc = [n.head.text]
      for (const span of n.templateSpans) {
        const v = evalNode(span.expression)
        if (v === null) return null
        const next: string[] = []
        for (const a of acc) for (const b of v) next.push(a + b + span.literal.text)
        acc = next
      }
      return acc
    }
    if (ts.isConditionalExpression(n)) {
      /* round13 P0-1：三元两支都可能成为运行时值（FunctionLibrary 的
         `isSnippet(fn) ? 'pre' : 'code'` 是真实用法）。两支都求得出 →
         合并；任一支求不出 → null（调用方 fail-closed）。 */
      const w = evalNode(n.whenTrue)
      const f = evalNode(n.whenFalse)
      if (w === null || f === null) return null
      return [...w, ...f]
    }
    if (ts.isObjectLiteralExpression(n)) {
      const out: string[] = []
      let ok = true
      for (const p of n.properties) {
        if (!ts.isPropertyAssignment(p)) { ok = false; continue }
        /* 计算键（`{ ['href']: ... }` / `{ [hkey]: ... }`）不能当「键不叫
           href/src」跳过：round10 P0-3a 实测浏览器真的会绑定 href，
           而旧代码 key='' → continue → 返回空数组，与「无入口」不可区分。
           无法归类的键 → 整体 fail-closed。 */
        const key = ts.isIdentifier(p.name) || ts.isStringLiteral(p.name) ? p.name.text : null
        if (key === null) { ok = false; continue }
        if (!/^(?:href|src)$/i.test(key)) continue
        const v = evalNode(p.initializer)
        if (v === null) ok = false
        else out.push(...v)
      }
      return ok ? out : null
    }
    return null
  }
  const root = sf.statements[0]
  if (!root || !ts.isExpressionStatement(root)) return null
  return evalNode(root.expression)
}
/** 静态 import/export 的模块说明符。 */
const tsImportSpecs = (label: string, code: string, kind: ts.ScriptKind): string[] => {
  const out: string[] = []
  const sf = createSourceFileChecked(label, code, kind)
  if (!sf) return out
  const visit = (n: ts.Node): void => {
    if ((ts.isImportDeclaration(n) || ts.isExportDeclaration(n)) &&
        n.moduleSpecifier && ts.isStringLiteral(n.moduleSpecifier)) {
      out.push(n.moduleSpecifier.text)
    }
    ts.forEachChild(n, visit)
  }
  visit(sf)
  return out
}

const VIEW_DIR = 'frontend/src/views'
/** ⚠️ 2026-10-10 三轮起只剩 ProjectListView —— AuditLogsView 已迁到 .mp-* 骨架。 */
/** ⚠️ 2026-10-11 起为空：ProjectListView 也接入 .mp-* 了，旧骨架
    （.page-header 那五个类）在全仓已无任何消费者。group 2 因此整组跳过，
    group 5 的「用法必须还有人用」反证改成断「旧骨架确实退场了」。 */
const PAGES: string[] = []
const HEADER_CLASSES = ['page-header', 'page-title', 'page-subtitle']

/* ===========================================================================
 * 0) 前提：文件都读得到
 * ========================================================================= */
console.log('\n== 0) 前提 ==')
{
  yes(theme.includes('.page-header'), 'theme.css 读得到')
  yes(PAGES.every((f) => read(`src/views/${f}`).length > 0), '两个旧页面都读得到')
}

/* ===========================================================================
 * 1) theme.css 里有那五个选择器，而且是**全局**样式
 * ========================================================================= */
console.log('\n== 1) 抽到全局的五个选择器 ==')
{
  for (const cls of ['page-header', 'page-title', 'page-subtitle', 'page-filters', 'page-filter-input']) {
    yes(defines(theme, cls), `theme.css 里定义了 .${cls}`)
  }

  // 缺陷：`.vue` 的 `<style scoped>` 会被编译成 `.page-header[data-v-xxx]`，
  // 写在 theme.css 里**没有** data 属性，于是命中不了。所以它必须是全局样式 ——
  // 这条由 main.ts 的 import 兜底，漏了就整轮静默失效（页面退回无样式），
  // 而 vue-tsc 对纯 CSS 完全不敏感，只有这里能断。
  // ⚠️ 必须扫**剥掉行注释后**的 main.ts：复审实测 `// import './styles/theme.css'`
  //   这条变异 ESCAPED 过 —— 把 import 注释掉等于整轮失效，而判据照样绿
  //   （import 那串字符还在，只是成了注释）。
  yes(tsImportSpecs('main.ts', main, ts.ScriptKind.TS).includes('./styles/theme.css'),
     '★main.ts 全局 import 了 theme.css（漏了就是整轮静默失效）')

  /* 额外样式表是另一条旁路：default/named/dynamic import、模板字符串、字符串
     拼接（`'./x' + '.css'`）、`<style src>`、`<link href>`、index.html 内联
     <style> 都能注入同选择器规则。做法：任何「像路径的、以 .css 结尾的
     字符串/属性值」都必须登记；query/hash 后缀、空格路径、裸文件名、无引号
     HTML 属性都算。⚠️ 脚本用 TypeScript AST、HTML 用 compiler-dom AST，
     不再手写词法器：注释/正则/模板串/属性值里的 `<!--` 都不会让入口漏掉。 */
  const ALLOWED_CSS = new Set([
    'element-plus/dist/index.css',
    './styles/theme.css',
    /* 项目 D：全站深色覆盖，常载避免切换时 FOUC（2026-11-06） */
    './styles/dark.css',
    /* Windows 排版兼容层：全部规则限定在 html.is-win，仅含排版与浅色对比度变量，
       由 windows-type.test.mts 的 PostCSS 守卫保证不修改布局几何、不引入 !important。 */
    './styles/windows.css',
    /* 自托管西文 UI 字体（Inter 静态 400/500/600/700，仅 latin 切片）。
       这些文件只有 @font-face 声明，不注入任何选择器规则，
       不会绕过下面「theme.css 内框唯一性」等判据；字体栈本身仍只在
       theme.css 的 --mp-font-sans 登记一处。 */
    '@fontsource/inter/latin-400.css',
    '@fontsource/inter/latin-500.css',
    '@fontsource/inter/latin-600.css',
    '@fontsource/inter/latin-700.css',
  ])
  const cssImportOffenders: string[] = []
  const scanFiles = ['index.html',
    ...(readdirSync(new URL('../src/', import.meta.url), { recursive: true }) as string[])
      .filter((p) => /\.(vue|ts|mts|html|js|mjs|cjs|jsx|tsx)$/.test(p))]
  const pushCss = (label: string, raw: string): void => {
    /* `.css` 不是唯一入口：`data:text/css,...` 不带扩展名也能被浏览器应用
       （2026-11-03 审计 P0-3 真引擎实测：label 被改成 width:999px）。
       所以先认 MIME，再认扩展名；两者都没有的裸路径按调用方语义处理。 */
    const trimmed = raw.trim()
    if (/^\s*data:/i.test(trimmed)) {
      if (/text\/css/i.test(trimmed)) cssImportOffenders.push(`${label} → ${raw}`)
      return
    }
    const path = trimmed.split(/[?#]/, 1)[0]
    if (!/\.css$/i.test(path)) return
    if (!ALLOWED_CSS.has(path)) cssImportOffenders.push(`${label} → ${raw}`)
  }
  /** 样式表入口专用：扩展名不是 `.css` 也判红。
   *  `<link rel=stylesheet href=/evil>`（无扩展名）、`<style src="./evil">`、
   *  `.scss/.less` 等编译产物都可能绕过只认 `.css$` 的判据。
   *  ⚠️ 只对**确认是样式表**的入口调用（link 需 rel=stylesheet /
   *  preload as=style），否则 `<img src="x.svg">` 会假红。 */
  const pushStylesheet = (label: string, raw: string): void => {
    const trimmed = raw.trim()
    const path = trimmed.split(/[?#]/, 1)[0]
    if (ALLOWED_CSS.has(path)) return
    if (!path) return
    /* data:text/css、http(s) 绝对 URL、协议相对 URL 一律不许。 */
    if (/^(?:data:|https?:|\/\/)/i.test(trimmed)) {
      cssImportOffenders.push(`${label} → ${raw}`)
      return
    }
    if (/\.css$/i.test(path)) { cssImportOffenders.push(`${label} → ${raw}`); return }
    /* 无扩展名 / 非 css 扩展名的样式表入口：登记表里没有 → 红。 */
    if (!/\.(?:png|jpe?g|gif|svg|webp|ico|avif|woff2?|ttf|otf)$/i.test(path)) {
      cssImportOffenders.push(`${label} → ${raw}（样式表入口无 .css 后缀）`)
    }
  }
  /** `<link>` 的 rel/as 是否让它成为样式表入口。
   *  ⚠️ 动态 `:rel` / `:as`：值**能**静态求值时按求值结果判
   *  （round11 P1-2 实测 `:as="'script'"` 的合法 preload 被一律 dynamic
   *  误伤）；求不出来才返回 'dynamic' → 调用方按疑似入口处理
   *  （round10 P0-3c：`:rel="'stylesheet'" href="/evil.css"` 靠这兜住）。 */
  const isStylesheetLink = (props: any[]): boolean | 'dynamic' => {
    const dynNames: { name: string; exp: string }[] = []
    for (const p of props) {
      /* ⚠️ type 7（动态绑定）的属性名在 p.arg.content，p.name 恒为 'bind'
         —— 按 p.name 过滤会永远 miss（实测踩过：:rel 被当普通绑定跳过）。 */
      if (p.type === 7) {
        if (!p.arg?.isStatic) return 'dynamic'
        const dynName = String(p.arg.content ?? '').toLowerCase()
        /* 只有 rel/as 的**值**被动态化才需要求值；绑定别的属性（:title 等）
           不影响样式表判定。动态属性名（:[k]）无法归类 → dynamic。 */
        if (dynName !== 'rel' && dynName !== 'as') continue
        dynNames.push({ name: dynName, exp: String(p.exp?.content ?? '') })
        continue
      }
    }
    if (dynNames.length) {
      /* ⚠️ round12 P0-1 实测：这里的 return 不能短路其他证据源 ——
         有动态 rel/as 时旧代码直接 return true/false，把静态
         rel="stylesheet" 的证据整个跳过（`:as="'script'"` + 静态
         stylesheet → false → 完整逃逸）。正确语义：所有证据源
         （动态求值 + 静态属性）取**并集**，任何一条命中入口即 true；
         全部命中不了才 false。
         ⚠️ round13 P1-1 实测回归：dynSaysSheet 对 rel 单独命中也算
         sheet，但浏览器的 preload 只有配 as=style 才应用样式 ——
         `:rel="'preload'" :as="'script'"` 被旧逻辑误伤（round11 P1-2
         修过一次又被打破）。修法：把 rel/as **配对**后按对判定，
         与静态分支同一谓词（rel=stylesheet 单独算；rel=preload 必须
         搭 as=style）。 */
      const attr = (n: string): string => {
        const p = props.find((x: any) => x.type === 6 && String(x.name).toLowerCase() === n)
        return String(p?.value?.content ?? '').toLowerCase().trim()
      }
      /* 收集全部（静态 + 可求值动态）rel / as 值。 */
      const relVals: string[] = []
      const asVals: string[] = []
      let unresolvable = false
      for (const { name, exp } of dynNames) {
        const values = staticStringValues(exp)
        if (values === null) { unresolvable = true; break }
        for (const v of values) {
          const t = v.toLowerCase().trim()
          if (name === 'rel') relVals.push(t)
          else asVals.push(t)
        }
      }
      const rel = attr('rel')
      const as = attr('as')
      if (rel) relVals.push(...rel.split(/\s+/).filter(Boolean))
      if (as) asVals.push(...as.split(/\s+/).filter(Boolean))
      /* 动态值求不出 → 无法排除是 stylesheet/preload+as=style → fail-closed。 */
      if (unresolvable) return 'dynamic'
      /* AND 特例：rel 明确全部是非样式表值（icon/script/font/…）时，
         as=style 不会应用样式（浏览器实测 rel=icon + as=style 不请求）→
         直接放行，但 rel 里混入 stylesheet/preload 时不适用。 */
      const relAllNonSheet = relVals.length > 0 &&
        relVals.every((t) => !/(?:^|\s|^)(?:stylesheet|preload)(?:\s|$|$)/.test(t))
      if (relAllNonSheet) return false
      /* 单一谓词（静态/动态同口径）：stylesheet 即入口；
         preload 需配 as=style。 */
      const saysSheet = (rv: string, hasStyleAs: boolean): boolean =>
        /(?:^|\s|^)stylesheet(?:\s|$|$)/.test(rv) ||
        (/(?:^|\s|^)preload(?:\s|$|$)/.test(rv) && hasStyleAs)
      const hasStyleAs = asVals.some((t) => t === 'style')
      return relVals.some((rv) => saysSheet(rv, hasStyleAs))
    }
    const attr = (n: string): string => {
      const p = props.find((x: any) => x.type === 6 && String(x.name).toLowerCase() === n)
      return String(p?.value?.content ?? '').toLowerCase().trim()
    }
    const rel = attr('rel')
    if (/(?:^|\s)stylesheet(?:\s|$)/.test(rel)) return true
    if (/(?:^|\s)preload(?:\s|$)/.test(rel) && attr('as') === 'style') return true
    return false
  }
  /** 模板/HTML 里的内联 style 与 `<style>` 元素（P0-4）：
   *  - 模板内 `<style>` 会被渲染成真实 DOM，浏览器照常应用 → 全仓 0 处，直接禁；
   *  - 静态 `style="..."` 直接改计算样式，绕过全部选择器判据。全仓库有
   *    几十处合法用法（宽度/间距），所以只禁**查询栏子树**里的内联样式：
   *    那里正是 label 定宽/裁剪缺陷的现场，任何内联值都能推翻 theme.css。
   *  ⚠️ 子树判定要看祖先：`<div class="mp-query"><el-input style="width:999px">`
   *    里的那条 style 没写 mp- 类名，只看自身会漏。
   *  动态 `:style` 不禁（无法静态求值，且项目里有用它做宽度自适应的合法用法），
   *  这条残余风险在文末登记。 */
  const inlineStyleOffenders: string[] = []
  const IN_QUERY_TREE = /(?:^|[^\w-])mp-(?:fld|query|grid)(?:-{1,2}[\w]+)*(?![\w-])/i
  /** CSS 形态判定（round15 P0-2 方向反转 + round16 P1-1）：CSS 声明必含
     冒号、多声明含分号；CSS 转义冒号（`width\3a 999px`）不含字面 :; 但
     浏览器 CSS 解析器会展开为 `:` → 反斜杠同判疑似（与 theme.css 侧
     「整体禁反斜杠」口径对齐）。确定无 CSS 语义（纯数字/纯词/无标点
     短语）才放行。 */
  const cssShape = (s: string): boolean => /[:;\\]/.test(s)
  /** 元素身上「class 语义」与「style 语义」文本，**按消费方分列**
   *  （round15 结构盲区 1：文本产出被「类名匹配」与「style 档裁定」两个
   *  消费方共吃，键级求值把 style 键值与 exp 原文推进同一文本后，一边误伤
   *  （P2-1）一边漏报（P0-3）同时暴露）：
   *  - cls：class 语义文本（静态 class 值 + 无参 v-bind 对象的 class 键值 +
   *    :class 对象语法的键名即类名）+ `__dyn__` 哨兵；
   *  - sty：style 语义值（无参 v-bind 对象的 style 键值 = 虚拟 style 属性，
   *    SSR 实测 class+style 并存生效 → 必须与静态 style 属性同档裁定，
   *    round15 P0-3）。
   *  ⚠️ exp 原文不再进 cls：round15 P2-1 实测 `{ 'data-class': 'mp-query' }`
   *  / `{ title: '见 mp-query 面板' }` 的原文被 IN_QUERY_TREE 纯文本误伤
   *  （SSR 证实二者都不产生 class 绑定）——class 语义信息由「静态值 +
   *  键级求值 + 哨兵」全覆盖，原文冗余没有增量防护，只有误伤。
   *  ⚠️ 单一谓词（round11 P0-3 实测漂移）：type 7 的属性名在 p.arg.content，
   *  但**无参** `v-bind="{ class: ... }"` 的属性名在表达式里 —— 所以无参
   *  bind 也要收集 exp，否则 `v-bind="{ class: 'mp-page' }" style="..."`
   *  在 mp-* 档被放行、在 query 档却被抓（一抓一放）。
   *  ⚠️ 只认 class 与**无参 v-bind**（DirectiveNode name='bind' 且无 arg）。
   *  round13 实测踩坑：v-if/v-show/v-model 也是无 arg 的 type 7
   *  （name='if'/'show'/'model'），按「!p.arg 就收」会把全部条件渲染当
   *  class 表达式打哨兵（27 处误伤）。 */
  const classStyleOf = (el: any): { cls: string; sty: string[] } => {
    const clsParts: string[] = []
    const styParts: string[] = []
    for (const p of el.props ?? []) {
      if (p.type === 6 && String(p.name).toLowerCase() === 'class') {
        clsParts.push(String(p.value?.content ?? ''))
        continue
      }
      if (p.type !== 7) continue
      const argStatic = p.arg?.isStatic === true
      const name = argStatic ? String(p.arg.content ?? '').toLowerCase() : ''
      /* ⚠️ round14 P0-1 实测：`(!argStatic && p.arg)` 分支不能删 ——
         `:[k]="v"`（k='class'，script 里 v='mp-page'）被漏收后
         class+style 并存生效（SSR/client 双证），而 :class="v" 同款
         却红（一抓一放）。动态属性名不归类，宁可多看。
         ⚠️ round15 P2-2 裁决不修（fail-closed 多看）：`:[t]="'mp-query'"`
         的值被收进 cls 后若 t 运行时为 'class' 是真 class 绑定（SSR
         实证注入生效），按审计建议「值求得出就不参与匹配」会造出真逃逸；
         全仓 :[ 动态参数 0 处 → 零误伤，多看语义保留。 */
      const isBind = String(p.name ?? '') === 'bind'
      const isVBindObj = isBind && !argStatic && !p.arg
      if (!(name === 'class' || (!argStatic && p.arg) || isVBindObj)) continue
      const exp = String(p.exp?.content ?? '')
      const sf = ts.createSourceFile('__exp.ts', `(${exp}\n)`, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)
      const root = sf.statements[0]
      /* ⚠️ round15 P0-1 实测：剥括号必须 while 循环 —— `({ class: dynV })`
         的 root.expression 是一层 ParenthesizedExpression，单次 isParenthesized
         判定只剥一层，`(({ ... }))` 或 `({ ... })` 之外再包一层就判非对象
         → 落回原文分支 → 值不可见 → 不打哨兵 → 逃（SSR+client 双证）。 */
      let objExpr: ts.Expression | undefined =
        root && ts.isExpressionStatement(root) ? root.expression : undefined
      /* round16 根因修复：哨兵 __dyn__ 只能表示「运行时不可知」，不能表示
         「静态分析没下潜」——三元两支、数组元素、字面量 spread、getter 的
         return 表达式内容都在源码里，逐层下潜；只有真正求不出（标识符/
         函数调用/非字面量 spread）才打哨兵。
         ⚠️ round16 P0-A 实测：`v-bind="cond ? { style: 'width:999px' } : {}"`
         旧代码落非对象分支，staticStringValues 对对象三元返回 []（非 null）
         → cls 无哨兵 + sty 哨兵被消费块跳过 → 三档整体不触发（SSR/client
         双证注入生效）。P0-B 计算键变量/双值键/字面量 spread/getter 同根；
         本轮补测的 `{ style: { width: '999px' } }`（normalizeStyle 对象）、
         `{ class: { 'mp-page': true } }`（normalizeClass 对象）、
         `{ style: ['width:999px'] }`（数组）同族逃逸（SSR 全部生效）。 */
      const DYN = '__dyn__'
      /** 哨兵：vBind 模式 class/style 双不可知；:class 对象语法只有 class
         语义（值只是布尔条件），不产 sty 哨兵。 */
      const dynFor = (vBind: boolean): void => {
        clsParts.push(DYN)
        if (vBind) styParts.push(DYN)
      }
      /** 属性名求值：identifier/字符串 → 小写；计算键单值 → 该值；
         多值/求不出/其它形态 → null。 */
      const keyOf = (name: ts.PropertyName): string | null => {
        if (ts.isIdentifier(name) || ts.isStringLiteral(name)) return String(name.text).toLowerCase()
        if (ts.isComputedPropertyName(name)) {
          const kk = staticStringValues(name.expression.getText(sf))
          if (kk === null) return null
          const norm = kk.map((v) => v.toLowerCase().trim())
          return norm.length === 1 ? norm[0] : null
        }
        return null
      }
      /* round17 P1-1：剥壳统一谓词——括号之外，as/satisfies/非空断言的
         内层表达式内容同样可知（`({ style: ... } as any)` 经 SFC 编译链
         + esbuild 转译后语义完整保留，审计双证）。 */
      const stripWrapper = (n: ts.Expression): ts.Expression => {
        let x: ts.Expression | undefined = n
        while (x && (ts.isParenthesizedExpression(x) || ts.isAsExpression(x) ||
          ts.isSatisfiesExpression(x) || ts.isNonNullExpression(x))) {
          x = x.expression
        }
        return x as ts.Expression
      }
      /** class 值语义（normalizeClass 支持 字符串/数组/对象/三元）：
         对象键即类名，数组元素递归；运行时值 → cls 哨兵。 */
      function classValue(node: ts.Expression | undefined): void {
        while (node && ts.isParenthesizedExpression(node)) node = node.expression
        if (!node) { clsParts.push(DYN); return }
        if (ts.isConditionalExpression(node)) {
          classValue(node.whenTrue)
          classValue(node.whenFalse)
          return
        }
        /* round19 P1-3 同面：值位调用表达式——实参里的对象字面量键即类名
           （`{ class: mk({ 'mp-page': true }) }` 的内容可知），下潜；
           纯标识符/无字面量实参 → cls 哨兵（既有 fail-closed 保持）。 */
        if (ts.isCallExpression(node) || ts.isNewExpression(node)) {
          let dived = false
          const args: readonly ts.Expression[] = ts.isCallExpression(node)
            ? node.arguments
            : (node.arguments ?? [])
          for (const a of args) {
            const inner = stripWrapper(a)
            if (ts.isObjectLiteralExpression(inner)) { classValue(inner); dived = true }
            else if (ts.isConditionalExpression(inner) || ts.isArrayLiteralExpression(inner)) {
              classValue(inner); dived = true
            } else if (ts.isCallExpression(inner) || ts.isNewExpression(inner)) {
              classValue(inner); dived = true
            }
          }
          if (ts.isCallExpression(node)) {
            const callee = stripWrapper(node.expression)
            if ((ts.isArrowFunction(callee) || ts.isFunctionExpression(callee)) && !dived) {
              let retExpr: ts.Expression | undefined
              if (ts.isBlock(callee.body)) {
                const visit = (n: ts.Node): void => {
                  if (retExpr) return
                  if (ts.isReturnStatement(n)) { retExpr = n.expression ?? undefined; return }
                  if (ts.isFunctionLike(n)) return
                  ts.forEachChild(n, visit)
                }
                visit(callee.body)
              } else retExpr = callee.body
              if (retExpr) { classValue(retExpr); dived = true }
            }
          }
          if (!dived) clsParts.push(DYN) /* 全标识符实参 → 类名不可知 */
          return
        }
        if (ts.isObjectLiteralExpression(node)) {
          for (const prop of node.properties) {
            if (ts.isSpreadAssignment(prop)) {
              let sp: ts.Expression = prop.expression
              while (ts.isParenthesizedExpression(sp)) sp = sp.expression
              if (ts.isObjectLiteralExpression(sp) || ts.isConditionalExpression(sp) ||
                  ts.isArrayLiteralExpression(sp)) classValue(sp)
              else clsParts.push(DYN) /* 运行时对象 spread → 类名不可知 */
              continue
            }
            const key = keyOf(prop.name)
            if (key === null) clsParts.push(DYN)
            else clsParts.push(key)
          }
          return
        }
        if (ts.isArrayLiteralExpression(node)) {
          for (const el of node.elements) {
            if (ts.isSpreadElement(el)) clsParts.push(DYN)
            else classValue(el)
          }
          return
        }
        const values = staticStringValues(node.getText(sf))
        if (values === null) clsParts.push(DYN) /* 运行时 class 值 */
        else clsParts.push(...values)
      }
      /** style 值语义（normalizeStyle 支持 字符串/数组/对象/三元）：
         round17 P1-2 判据轴统一——「值里是否含求不出的成分」，不是「值
         是不是字符串」：逐叶递归数组/对象，静态可知叶进 sty、运行时叶放行
         （≈ `:style="v"` 登记残余）。混合数组 `[ 'width:999px', cssVar ]`
         的静态成分仍报（round16 字面量真值面保持），`[cssVar]` 与标量
         `cssVar` 同判（一抓一放封死）。 */
      /** 调用实参叶处置（round24 P2-14：直连实参位与 callee 实参位必须
          同一口径——旧实现 callee 位直接 `styleValue(ca)` 走主出口无条件
          `styParts.push(...values)`，`mk(f('999px')())` 红而 `mk('999px')`
          绿。统一到此入口后两处都按 cssShape 过滤）。
          对象/三元/数组字面量与调用表达式递归下潜；其余按静态求值。 */
      function diveArg(a: ts.Expression): void {
        const inner = stripWrapper(a)
        /* round25 P2-2：实参位的逗号表达式按值语义只看右支（左支求值即
           丢弃）。旧实现落下方 else 的原文兜底，把左支 CSS 文本也收成
           sty —— `mk(('width:...', '999px'))` 红而 `mk('999px')` 绿。 */
        if (ts.isBinaryExpression(inner) &&
            inner.operatorToken.kind === ts.SyntaxKind.CommaToken) {
          diveArg(inner.right)
          return
        }
        if (ts.isObjectLiteralExpression(inner) || ts.isConditionalExpression(inner) ||
            ts.isArrayLiteralExpression(inner)) { styleValue(inner); return }
        if (ts.isCallExpression(inner) || ts.isNewExpression(inner)) { styleValue(inner); return }
        /* round20 P1-4：else 路径不得静默放行——模板串实参
           `mk(\`width:${w}\`)`、二元拼接 `mk('width:' + px)`、
           spread 运算符实参 `mk(...[...])` 的内容部分在源码里
           （head 'width:' / 拼接左支 / 数组元素），staticStringValues
           求不出 → 旧行为静默 return → 关载体后裸奔（SSR+client
           双证注入生效）。⚠️ DYN 哨兵在此无效（消费端
           `some(v !== '__dyn__')` 过滤纯哨兵，round18 盲区 2 重演）
           → 必须产真文本：非纯标识符实参且原文含 CSS 标点 → 收
           原文（cssShape 判据与 valueForUnknownKey 同构）；纯标识符
           实参维持 f5 登记口径放行；求得出且纯词（'999px'）→
           维持放行（e 组正面对照口径）。 */
        const txt = inner.getText(sf)
        const vs = staticStringValues(txt)
        if (vs === null) {
          if (!ts.isIdentifier(inner) && cssShape(txt)) styParts.push(txt)
        }
        else if (vs.some((v) => cssShape(v))) styParts.push(...vs)
      }
      /** 函数字面量体内扫描（round25 P1-3/P1-4 起为 callee 与 getter 的
          共用实现——旧实现各写一份：getter 版扫全部 return + 体内局部
          函数，callee 版只看第一个 return 且遇嵌套函数直接跳过 → 后者
          整类判据不可达）。onValue 承载两处语义差异：getter 的 return 是
          CSS 属性值（styleValue，无条件收）；callee（IIFE）的 return 是
          本调用的实参值（diveArg，cssShape 过滤，与直连实参同判）。 */
      function scanFnBody(
        fn: ts.ArrowFunction | ts.FunctionExpression | ts.GetAccessorDeclaration | ts.MethodDeclaration,
        onValue: (e: ts.Expression) => void,
      ): void {
        const visitLeaf = (n3: ts.Node): void => {
          if (ts.isStringLiteral(n3) || ts.isNoSubstitutionTemplateLiteral(n3)) {
            if (cssShape(n3.text)) onValue(n3)
            return
          }
          if (ts.isTemplateExpression(n3) || ts.isBinaryExpression(n3)) {
            onValue(n3)
            return
          }
          ts.forEachChild(n3, visitLeaf)
        }
        const visitReturns = (n2: ts.Node): void => {
          if (ts.isReturnStatement(n2)) {
            if (n2.expression) onValue(n2.expression)
            return
          }
          if (ts.isFunctionLike(n2)) {
            if (n2.body && !ts.isBlock(n2.body)) {
              onValue(n2.body)
              return
            }
            if (n2.body) visitLeaf(n2.body)
            return
          }
          ts.forEachChild(n2, visitReturns)
        }
        if (!fn.body) return
        if (ts.isBlock(fn.body)) visitReturns(fn.body)
        else onValue(fn.body)
      }
      /** 参数默认值（round25 P1-4：`((css = 'CSS') => css)()` 的字面量
          在默认值里，全路径旧实现都不扫）。解构绑定里的默认值同扫。 */
      function scanParamDefaults(params: readonly ts.ParameterDeclaration[]): void {
        const walk = (n: ts.Node): void => {
          if (ts.isParameter(n) || ts.isBindingElement(n)) {
            if (n.initializer) diveArg(n.initializer)
          }
          ts.forEachChild(n, walk)
        }
        for (const p of params) walk(p)
      }
      function styleValue(node: ts.Expression | undefined): void {
        node = node ? stripWrapper(node) : node
        if (!node) return
        if (ts.isConditionalExpression(node)) {
          styleValue(node.whenTrue)
          styleValue(node.whenFalse)
          return
        }
        /* round25 P2-2 同口径：值位的逗号表达式取右支（左支求值即丢弃，
           其 CSS 文本不承载 style；避免原文兜底把左支收成多看税）。 */
        if (ts.isBinaryExpression(node) &&
            node.operatorToken.kind === ts.SyntaxKind.CommaToken) {
          styleValue(node.right)
          return
        }
        /* round19 P1-3：值位调用表达式——round16/17/18 三轮全修在实参位
           （diveArgs），值位是正交未修面：`{ style: mk({ width: '999px' }) }`
           的实参对象字面量内容就在源码里（SSR 双证注入生效），落
           staticStringValues→null→静默放行。处置：实参/return 里的对象
           字面量递归 styleValue；非对象实参求值后按 cssShape 判（含 CSS
           标点 → sty，对齐 valueForUnknownKey 计算键处置口径；'999px'
           纯词 → 放行）；纯标识符实参的调用与 `{ style: v }` 同口径放行。 */
        if (ts.isCallExpression(node) || ts.isNewExpression(node)) {
          const args: readonly ts.Expression[] = ts.isCallExpression(node)
            ? node.arguments
            : (node.arguments ?? [])
          for (const a of args) diveArg(a)
          /* round25 P1-1/P1-2：callee 是任意求值表达式——只下潜一层
             callee.arguments 会漏掉 `(f('CSS') || g)()`、`(x = f('CSS'))()`、
             `f('CSS')()()` 链、`new C('CSS').m()`（关载体 rc=0 裸奔）。
             非函数字面量 callee 统一递归 styleValue：每次只下潜严格子节点，
             AST 有限 → 必然终止；非调用表达式自然落主出口的原文兜底
             （cssShape → sty，与 valueForUnknownKey 同口径）。 */
          const callee = stripWrapper(node.expression)
          if (ts.isArrowFunction(callee) || ts.isFunctionExpression(callee)) {
            /* round25 P1-3/P1-4/P2-1：函数字面量 callee 与 getter 共用
               scanFnBody（全部 return + 体内局部函数），并扫参数默认值。
               旧实现只取第一个 return、遇嵌套函数直接跳过、默认值不扫。
               IIFE 的返回值就是本调用的实参值 → 叶判据走 diveArg 的
               cssShape 口径：`mk((() => '999px')())` 与 `mk('999px')` 同判。 */
            scanFnBody(callee, diveArg)
            scanParamDefaults(callee.parameters)
          }
          else if (ts.isBinaryExpression(callee) &&
                   callee.operatorToken.kind === ts.SyntaxKind.CommaToken) {
            /* round24 P1-7：逗号表达式 callee —— `mk((0, f('CSS'))())`。
               stripWrapper 剥括号后落 BinaryExpression，Call/New/函数字面量
               三种判据全不接 → 整树静默 return（关载体裸奔 + SSR/client
               双证注入生效）。逗号表达式求值取右支：右支（通常是
               CallExpression）递归 styleValue，其实参再走 diveArg 同一判据。
               左支值被丢弃（副作用仍发生），其字面量不承载 style → 不下潜
               （避免多段逗号把无关左支文本收成 sty 的多看税）。 */
            diveArg(callee.right)
          }
          else styleValue(callee)
          return
        }
        if (ts.isObjectLiteralExpression(node)) {
          /* 键是 CSS 属性名（normalizeStyle 语义）。静态键值对进 sty、
             运行时值叶放行；空对象/无静态声明 → 无 sty 文本（与 M51
             `{ style: {} }` 放行一致）。 */
          for (const prop of node.properties) {
            if (ts.isPropertyAssignment(prop)) styleValue(prop.initializer)
            else if (ts.isSpreadAssignment(prop)) {
              const sp = stripWrapper(prop.expression)
              if (ts.isObjectLiteralExpression(sp) || ts.isConditionalExpression(sp) ||
                  ts.isArrayLiteralExpression(sp)) styleValue(sp)
              /* 运行时 spread ≈ `:style="obj"` 登记残余放行 */
            }
            else if (ts.isGetAccessor(prop) || ts.isMethodDeclaration(prop)) {
              /* round20 P1-4：getter/方法 return 内容在源码里——
                 `{ get width() { return '999px' } }` SSR 双证注入生效，
                 walkObj 同结构是 visitReturns 下潜（round16 P0-B），此处
                 旧注释「登记残余」实为载体断言遮蔽面。⚠️ DYN 哨兵在此
                 无效（消费端 some(v !== '__dyn__') 过滤纯哨兵）→ 必须
                 visitReturns 同构下潜：return 表达式递归 styleValue，
                 字符串 return 自然产 sty 真文本。 */
              /* round23 P1-6 修复 2：getter 体内局部函数别名——
                 `const f = () => '999px;background:url(...)'; return f()`
                 的内容在体内函数体里，visitReturns 原样「不下潜嵌套函数」
                 → 任何判据不可达（关载体 rc=0 裸奔，SSR+client 双证）。
                 嵌套函数体内对字符串/模板串/拼接叶做 cssShape fail-closed
                 扫描（多看方向，纯标识符叶不碰=f5 口径不受波及），命中叶
                 递归 styleValue 走既有判据链产真文本。 */
              /* round25：扫描逻辑抽为 scanFnBody，与 callee 位共用同一实现
                 ——旧版两处手写实现漂移正是 P1-3 的根因（getter 版扫全部
                 return + 局部函数，callee 版只看第一个 return）。 */
              if (prop.body) scanFnBody(prop, styleValue)
            }
            else {
              /* shorthand（`{ width }`）值是运行时标识符 ≈ `{ width: v }`
                 登记残余口径 → 放行（DYN 会被消费端 some(v!=='__dyn__')
                 过滤，推不推效果一致，不推并注明口径以免误读为
                 fail-closed）。 */
            }
          }
          return
        }
        if (ts.isArrayLiteralExpression(node)) {
          for (const el of node.elements) {
            if (ts.isSpreadElement(el)) {
              const sp = stripWrapper(el.expression)
              if (ts.isObjectLiteralExpression(sp) || ts.isConditionalExpression(sp) ||
                  ts.isArrayLiteralExpression(sp)) styleValue(sp)
              continue
            }
            styleValue(el)
          }
          return
        }
        const values = staticStringValues(node.getText(sf))
        if (values === null) {
          /* style 键值是运行时表达式 ≈ `:style="v"`（Vue 同一渲染
             路径）→ 沿全仓 12 处合法 :style 的登记残余风险放行，
             不产 sty 文本（若也打哨兵会造成 `v-bind="{ style: v }"`
             与 `:style="v"` 一抓一放）。 */
          /* round21 P1-5：判据点位正交化——round20 的收原文判据只挂在
             调用实参直连位（1270 行），模板串/拼接从任何递归下潜路径
             （getter return 1314 / IIFE callee 1288 / 三元 1235 / 数组
             1339 / 对象值位 1297）落到这里时，ssv null → 静默放行，原文
             从未过 cssShape（g15 红 vs g20 绿是不正交的直接实证）。顶层
             出口加同款判据：非纯标识符且原文含 CSS 标点 → 收原文；
             纯标识符维持 f5/d1/:style 登记口径放行。⚠️ DYN 哨兵无效
             （消费端 some(v!=='__dyn__') 过滤纯哨兵）→ 必须产真文本。 */
          if (!ts.isIdentifier(node) && cssShape(node.getText(sf))) styParts.push(node.getText(sf))
          return
        }
        styParts.push(...values)
      }
      /** 计算键语义未知/多值时的值处置：值可能是类名（键为 class）也可能
         是 CSS 文本（键为 style）→ class 侧全收（多看）；style 侧只收
         CSS 形态（round16 P0-B `{ [styleKey]: 'width:999px' }`）。 */
      function valueForUnknownKey(node: ts.Expression, mightClass: boolean, mightStyle: boolean): void {
        while (ts.isParenthesizedExpression(node)) node = node.expression
        if (ts.isConditionalExpression(node)) {
          valueForUnknownKey(node.whenTrue, mightClass, mightStyle)
          valueForUnknownKey(node.whenFalse, mightClass, mightStyle)
          return
        }
        if (ts.isArrayLiteralExpression(node)) {
          for (const el of node.elements) {
            if (ts.isSpreadElement(el)) {
              if (mightClass) clsParts.push(DYN)
              if (mightStyle) styParts.push(DYN)
            } else valueForUnknownKey(el, mightClass, mightStyle)
          }
          return
        }
        if (ts.isObjectLiteralExpression(node)) {
          if (mightClass) classValue(node)
          if (mightStyle && node.properties.length > 0) styParts.push(node.getText(sf))
          return
        }
        const values = staticStringValues(node.getText(sf))
        if (values === null) {
          if (mightClass) clsParts.push(DYN)
          if (mightStyle) styParts.push(DYN)
          return
        }
        if (mightClass) clsParts.push(...values)
        if (mightStyle && values.some((v) => cssShape(v))) styParts.push(...values)
      }
      function walkObj(obj: ts.ObjectLiteralExpression, vBind: boolean): void {
        for (const prop of obj.properties) {
          if (ts.isSpreadAssignment(prop)) {
            let sp: ts.Expression = prop.expression
            while (ts.isParenthesizedExpression(sp)) sp = sp.expression
            if (ts.isObjectLiteralExpression(sp) || ts.isConditionalExpression(sp) ||
                ts.isArrayLiteralExpression(sp)) walkExpr(sp, vBind) /* 字面量 spread 内容可见 → 下潜 */
            else dynFor(vBind) /* 运行时对象 spread → 不可知（登记残余） */
            continue
          }
          if (ts.isGetAccessor(prop)) {
            /* getter：return 表达式内容在源码里 → 下潜（round16 P0-B
               `{ get style() { return 'width:999px' } }` SSR 生效）。 */
            if (!vBind) { dynFor(false); continue } /* :class 对象语法的 getter 键语义保持哨兵 */
            const gk = keyOf(prop.name)
            if (gk === null) { dynFor(true); continue }
            if (gk !== 'class' && gk !== 'style') continue
            const visitReturns = (n: ts.Node): void => {
              if (ts.isReturnStatement(n)) {
                if (n.expression) {
                  if (gk === 'class') classValue(n.expression)
                  else styleValue(n.expression)
                }
                return
              }
              if (ts.isFunctionLike(n)) return /* 不下潜嵌套函数 */
              ts.forEachChild(n, visitReturns)
            }
            visitReturns(prop.body)
            continue
          }
          if (!ts.isPropertyAssignment(prop)) { dynFor(vBind); continue }
          if (!vBind) {
            /* :class / :[k] 对象语法：键 = 类名语义（`:class="{ 'mp-query':
               cond }"` 的键就是类名，值是布尔条件）。键进 cls。 */
            if (ts.isComputedPropertyName(prop.name)) {
              const kk = staticStringValues(prop.name.expression.getText(sf))
              if (kk !== null) clsParts.push(...kk.map((v) => v.toLowerCase().trim()))
              else clsParts.push(DYN)
            } else {
              const key = keyOf(prop.name)
              if (key === null) clsParts.push(DYN)
              else clsParts.push(key)
            }
            continue
          }
          /* 无参 v-bind 对象：键 = 属性名语义（Vue 真把 { class, style,
             href... } 逐键当属性绑定）。class 键值 → cls；style 键值 →
             sty（虚拟 style 属性，round15 P0-3）；其余键与 class/style
             语义无关，不进文本（round15 P2-1：data-class/title 键的值
             含 mp-* 字样是纯文本误伤）。 */
          let key: string | null = null
          if (ts.isIdentifier(prop.name) || ts.isStringLiteral(prop.name)) {
            key = String(prop.name.text).toLowerCase()
          } else if (ts.isComputedPropertyName(prop.name)) {
            const kk = staticStringValues(prop.name.expression.getText(sf))
            const kkNorm = kk === null ? null : kk.map((v) => v.toLowerCase().trim())
            if (kkNorm !== null && !kkNorm.includes('class') && !kkNorm.includes('style')) {
              continue /* 键确定非 class/style → 无该语义 */
            }
            if (kkNorm !== null && kkNorm.length === 1) {
              key = kkNorm[0]
            } else {
              valueForUnknownKey(
                prop.initializer,
                kkNorm === null || kkNorm.includes('class'),
                kkNorm === null || kkNorm.includes('style'),
              )
              continue
            }
          } else {
            dynFor(true)
            continue
          }
          if (key === 'class') classValue(prop.initializer)
          else if (key === 'style') styleValue(prop.initializer)
        }
      }
      function walkExpr(node: ts.Expression | undefined, vBind: boolean): void {
        /* ⚠️ round15 P0-1：剥括号必须 while 循环 —— `(({ class: dynV }))`
           之外再包一层就判非对象 → 逃（SSR+client 双证）。
           ⚠️ round17 P1-1：as/satisfies/非空断言内层同样下潜（stripWrapper）。 */
        node = node ? stripWrapper(node) : node
        if (!node) { dynFor(vBind); return }
        if (ts.isConditionalExpression(node)) {
          walkExpr(node.whenTrue, vBind)
          walkExpr(node.whenFalse, vBind)
          return
        }
        if (ts.isArrayLiteralExpression(node)) {
          for (const el of node.elements) {
            if (ts.isSpreadElement(el)) dynFor(vBind)
            else walkExpr(el, vBind)
          }
          return
        }
        if (ts.isObjectLiteralExpression(node)) { walkObj(node, vBind); return }
        /* round17 P1-1：调用/构造表达式——实参里的对象字面量内容就在源码
           里（IIFE `(() => ({ style: ... }))()` / `new Object({...})` /
           `mk({...})` SSR+client 双证注入生效），与 round16 P0-A「三元里
           的对象」同根。实参字面量下潜 walkObj；全标识符实参的调用仍是
           「真正求不出」→ 走兜底哨兵。IIFE 块体下潜 return 表达式。 */
        if (ts.isCallExpression(node) || ts.isNewExpression(node)) {
          let dived = false
          /* round18 P1-1'：diveArgs 递归——实参本身是调用/构造表达式时
             其更深实参里可能藏着字面量（`outer(inner({ style }))` 7 形态
             SSR+client 双证注入生效，AST 是树天然无环）。 */
          const diveArgs = (args: readonly ts.Expression[]): void => {
            for (const a of args) {
              const inner = stripWrapper(a)
              if (ts.isObjectLiteralExpression(inner)) { walkObj(inner, vBind); dived = true }
              else if (ts.isConditionalExpression(inner) || ts.isArrayLiteralExpression(inner)) {
                walkExpr(inner, vBind); dived = true
              } else if (ts.isCallExpression(inner) || ts.isNewExpression(inner)) {
                walkExpr(inner, vBind); dived = true /* 嵌套调用 → 递归下潜 */
              } else if (ts.isArrowFunction(inner) || ts.isFunctionExpression(inner)) {
                /* IIFE：块体 return 的对象字面量下潜；表达式体直接下潜 */
                let retExpr: ts.Expression | undefined
                if (ts.isBlock(inner.body)) {
                  const visit = (n: ts.Node): void => {
                    if (retExpr) return
                    if (ts.isReturnStatement(n)) { retExpr = n.expression ?? undefined; return }
                    if (ts.isFunctionLike(n)) return
                    ts.forEachChild(n, visit)
                  }
                  visit(inner.body)
                } else retExpr = inner.body
                if (retExpr) { walkExpr(retExpr, vBind); dived = retExpr !== undefined }
                else dynFor(vBind)
              } else dynFor(vBind) /* 实参本身是变量 → 不可知 */
            }
          }
          if (ts.isCallExpression(node)) {
            diveArgs(node.arguments)
            /* IIFE：callee 是函数表达式/箭头函数 → return 的对象字面量
               下潜（round17 P1-1a/b：`(() => ({ style: ... }))()` 实参为
               空，对象藏在 callee 里；SSR+client 双证注入生效）。函数
               形参引用的实参值不追踪（真不可知）。 */
            const callee = stripWrapper(node.expression)
            if ((ts.isArrowFunction(callee) || ts.isFunctionExpression(callee)) && !dived) {
              let retExpr: ts.Expression | undefined
              if (ts.isBlock(callee.body)) {
                const visit = (n: ts.Node): void => {
                  if (retExpr) return
                  if (ts.isReturnStatement(n)) { retExpr = n.expression ?? undefined; return }
                  if (ts.isFunctionLike(n)) return
                  ts.forEachChild(n, visit)
                }
                visit(callee.body)
              } else retExpr = callee.body
              if (retExpr) {
                const inner = stripWrapper(retExpr)
                if (ts.isObjectLiteralExpression(inner)) { walkObj(inner, vBind); dived = true }
                else if (ts.isConditionalExpression(inner) || ts.isArrayLiteralExpression(inner)) {
                  walkExpr(inner, vBind); dived = true
                }
              }
            }
          }
          else diveArgs(node.arguments ?? [])
          if (!dived) dynFor(vBind) /* 无字面量实参（如 `f(x)`）→ 整体不可知 */
          return
        }
        const text = node.getText(sf)
        const values = staticStringValues(text)
        if (vBind) {
          /* 无参 v-bind 非字面量形态（变量/调用）：对象形状不可知 →
             style 键可能藏在运行时对象里 → sty 哨兵（round15 P0-3 同根：
             `v-bind="obj"`（obj.style='width:999px'）SSR 生效）。 */
          styParts.push(DYN)
        }
        /* round17 P1-3：v-bind 的字符串/数组字面量值运行时**不产生 class**
           （SSR/client 实证：字符串被当对象迭代成 `attr 0="m" 1="p"...`，
           client 直接报错）——原文推进 cls 是语义不实的纯文本误伤源
           （`v-bind="'mp-query'"` + 子树静态 style 被误报「查询栏子树内」）。
           v-bind 路径不再 push 原文/静态值进 cls（class 语义只由对象键值
           承载）；:class（vBind=false）路径运行时真产生 class，保持原文
           多看。 */
        if (!vBind) {
          if (values !== null && values.length > 0) clsParts.push(...values, text)
          else if (values !== null) clsParts.push(text)
          else clsParts.push(text, DYN)
        } else if (values === null) {
          clsParts.push(DYN) /* 运行时形状：class 语义仍未知，保留哨兵 */
        }
      }
      walkExpr(objExpr, isVBindObj)
    }
    return { cls: clsParts.join(' '), sty: styParts }
  }
  const elHasQueryClass = (el: any): boolean => {
    const text = classStyleOf(el).cls
    /* 哨兵 __dyn__：class 表达式含运行时值 → 可能是 'mp-query'（SSR 实测
       class+style 并存生效）→ 按疑似查询栏元素处理（round13 P1-2）。
       ⚠️ round15 P2-3 裁决不修（fail-closed）：哨兵随 here 向子树传播
       是有意的 —— 哨兵触发时元素可能是真 mp-query（变量值），其子树
       内联样式正是 round10 P0-4 的防护面；砍掉传播即开洞。全仓
       `:class="纯标识符"` 0 处 → 零误伤，传播语义保留。 */
    if (text.includes('__dyn__')) return true
    return IN_QUERY_TREE.test(text)
  }
  const scanInlineStyles = (label: string, root: any): void => {
    /* round10 P0-4：查询栏子树之外还有两个高危内联面 —— ① index.html 的
       html/body/#app（宿主级，任何值都直接改计算样式，当前 0 处）；
       ② .vue 里带 mp-* 骨架类的**同元素**（class 与 style 同标签，能推翻
       theme.css 的骨架布局，当前 0 处）。index.html 的扫描不走 mp 子树
       判定（root 一律视为宿主）；.vue 只对「同元素带 mp- 类」的 style 报，
       其余合法内联样式不动。 */
    const hostLevel = !label.endsWith('.vue') && !label.includes('/')
    const walk = (n: any, inQuery: boolean, el?: any): void => {
      if (!n || typeof n !== 'object') return
      if (n.type === 1) {
        const tag = String(n.tag).toLowerCase()
        const here = inQuery || elHasQueryClass(n)
        /* round12 P2 实测：<component is="style"> 经 runtime-core 的
           resolveDynamicComponent 原样返回字符串 → 渲染成真实 <style>，
           是「模板内联 style 全禁」的完整绕过面。AST 形态：tag='component'
           + 静态 is 属性（type 6）。⚠️ 动态 :is（type 7，exp 是组件/图标
           变量）是全仓 4 处合法用法（图标切换/动态组件），**不能**按疑似
           报——运行时值是组件对象不是字符串 'style'，要求值判定：静态
           求出 'style' 才报，求不出（组件变量）放行并登记残余风险。 */
        const isComponentEl = tag === 'component'
        const staticIs = isComponentEl
          ? String((n.props ?? []).find((p: any) => p.type === 6 && String(p.name).toLowerCase() === 'is')?.value?.content ?? '').toLowerCase().trim()
          : ''
        const dynIsStyle = isComponentEl && (n.props ?? []).some((p: any) => {
          if (p.type !== 7) return false
          const argStatic = p.arg?.isStatic === true
          if (!argStatic || String(p.arg?.content ?? '').toLowerCase() !== 'is') return false
          const exp = String(p.exp?.content ?? '')
          const values = staticStringValues(exp)
          if (values !== null) {
            return values.some((v) => v.toLowerCase().trim() === 'style')
          }
          /* round13 P0-1 实测（真挂载）：`st + y`、`cond ? 'style' : 'svg'`、
             `` `sty${x}` `` 求不出但运行时渲染真实 <style> 且 CSS 生效。
             表达式含字符串形态（字面量/模板串/拼接/三元）→ fail-closed；
             纯标识符（组件对象引用，全仓 4 处合法用法）→ 放行。 */
          return exprMentionsStringShape(exp)
        })
        if (tag === 'style') {
          inlineStyleOffenders.push(`${label} → 模板内联 <style>`)
        } else if (staticIs === 'style' || dynIsStyle) {
          inlineStyleOffenders.push(`${label} → <component is="style">（动态组件渲染内联样式）`)
        }
        /* round18 盲区 5：无参 v-bind 载体哨兵——全仓现网 0 处是
           classStyleOf 全部登记残余口径（运行时 spread/标识符/调用放行）
           的唯一支柱，而 lint/CI 对该写法无拦截，任何新增一行
           `v-bind="..."` 都把登记残余变成现实暴露面。出现即报（载体
           本身就是风险面，与值无关），把「0 载体」从口径变成守卫不变量。 */
        const hasVBindCarrier = (n.props ?? []).some((p: any) =>
          p.type === 7 && String(p.name ?? '') === 'bind' && p.arg?.isStatic !== true && !p.arg)
        if (hasVBindCarrier) {
          inlineStyleOffenders.push(`${label} → <${tag} v-bind="...">（无参 v-bind 载体：整类写法被守卫登记残余口径依赖，禁用）`)
        }
        /* round19 P2-10：v-html 载体哨兵——SSR 实证 v-html 注入
           `<style>`/`<span style>` 原样生效，是与 v-bind 同等效力的模板内
           HTML 注入载体。**只在防护面内报**（hostLevel/here/ownMpClass，
           判定在下方 classStyleOf 之后）：全仓现网 9 处 v-html 数据流已
           逐一溯源为静态/转义（JsonTreeView highlight 转义后仅 class、
           ManualDrawer 后端 manual 内容、FunctionLibrary 静态文案等），
           防护面外放行维持现网合法用法，防护面内出现即报。 */
        const hasVHtml = (n.props ?? []).some((p: any) =>
          p.type === 7 && String(p.name ?? '').toLowerCase() === 'html')
        /* 哨兵 __dyn__：class 表达式含运行时值 → 可能是 mp-* 骨架类
           （SSR 实测 class+style 并存生效）→ mp-* 档按疑似处理
           （round13 P1-2，全仓现状「:class 变量 + 静态 style」同元素
           0 处 → 0 误伤）。 */
        const { cls: classText, sty: styVals } = classStyleOf(n)
        const ownMpClass = classText.includes('__dyn__') ||
          /(?:^|[^\w-])mp-[\w-]/i.test(classText)
        /* round13 P1-3 实测（SSR）：普通元素 `:[k]="'style'"` 设置内联
           style 完全生效，而 link 上同形态 fail-closed 红 —— 两扫描器
           口径不一致。修法：动态属性名绑定在**所有元素**上求值，静态求出
           'style' → 按内联样式报；求不出但含字符串形态 → fail-closed 同报；
           纯标识符（变量兜着不明确语义）→ 放行并登记残余风险。 */
        /* round13 P1-3 → round14 P0-2 重定向：危害载体是「属性名求出
           'style' 时**值**是任意 CSS 文本」（`:[st]="cssText"` 实测
           style="padding:999px" 生效），而不是「值恰是 'style'」（那是
           style="style"，无效声明，无害）。
           ⚠️ round14 实测 AST 关键：动态参数 :[st] 的 arg.content 是
           **方括号内源码原文**（'st' / "'sty'+'le'"），isStatic=false。
           判定轴（属性名表达式 + 值表达式双层）：
           ① 属性名求出 'style'（含拼接/三元）→ 报；
           ② 属性名求不出但含字符串形态 → fail-closed 报；
           ③ 属性名是纯标识符（运行时 title/aria-label/style 皆可能）→
              看**值表达式**：值像 CSS 声明（`prop: value` 形态）→ 报
              （变量属性名 + CSS 字面量值 = 内联样式注入的唯一组合）；
              值不像 CSS → 放行（普通动态属性）。 */
        for (const p of n.props ?? []) {
          if (p.type !== 7) continue
          const argStatic = p.arg?.isStatic === true
          if (argStatic || !p.arg) continue /* 静态名 / 无参 bind 不在此列 */
          const argExp = String(p.arg.content ?? '')
          const argVals = staticStringValues(argExp)
          let suspect = false
          if (argVals !== null) {
            suspect = argVals.some((v) => v.toLowerCase().trim() === 'style')
          } else if (exprMentionsStringShape(argExp)) {
            suspect = true
          } else {
            /* 属性名是变量：值是内联样式注入的唯一载体组合（round14 实测
               `:[st]="'padding:999px'"` 生效）。
               ⚠️ round15 P0-2 实测：单声明白名单正则四盲区（多声明
               `color:red;width:1px`、url 值含冒号 `url(https://…)`、
               超 200 字符长值、对象值 `{ width: '999px' }`）全部 SSR
               真实注入 —— 白名单方向天然漏（CSS 值形态开放）。方向反转
               fail-closed：值含 CSS 标点（`:` / `;` / CSS 转义用的 `\`）
               即疑似 —— CSS 声明必含冒号、多声明必含分号、url 值含冒号；
               确定无 CSS 语义（纯数字 / 纯词 / 无标点短语，如 `'tt'`/
               `999`/`hello world`）才放行。对象值（键非 href/src 被
               staticStringValues 丢弃，得空数组）→ 也报。值求不出 →
               双不可知 fail-closed。全仓 :[ 动态参数 0 处 → 零误伤。 */
            const valExp = String(p.exp?.content ?? '')
            const valVals = staticStringValues(valExp)
            suspect = valVals === null || valVals.length === 0
              ? true
              : valVals.some(cssShape)
          }
          if (suspect) {
            inlineStyleOffenders.push(`${label} → <${tag} :[${p.arg.content}]="...">（动态属性名疑似绑定 style）`)
          }
        }
        for (const p of n.props ?? []) {
          /* 只禁**静态** style 属性（type 6）。`:style="..."` 动态绑定是
             全仓合法用法（BodyPreviewBox/TryRunner 等 12 处，见文末残余
             风险登记），任何档位都不报 —— type 7 的 arg 即使 isStatic
             （:style），值也是运行时表达式，不能按静态值判。 */
          const isStyleAttr = p.type === 6 && /^style$/i.test(String(p.name))
          if (!isStyleAttr) continue
          if (hostLevel) {
            inlineStyleOffenders.push(`${label} → <${tag} style="...">（宿主级内联样式）`)
          } else if (here) {
            inlineStyleOffenders.push(`${label} → <${tag} style="...">（查询栏子树内）`)
          } else if (ownMpClass) {
            inlineStyleOffenders.push(`${label} → <${tag} style="...">（mp-* 骨架元素内联样式）`)
          }
        }
        /* round15 P0-3：无参 v-bind 对象的 style 键 = 虚拟 style 属性
           （SSR 实测 `<div class="mp-page" style="width:999px">`、
           `<div class="mp-query-body" style="width:999px">` 同结果生效，
           载体从静态 style 属性换成 v-bind style 键完全等价）。求出的
           style 值必须与静态 style 属性走**同一三档判定**。
           ⚠️ round16：sty 哨兵语义已收紧为「运行时不可知」（标识符/调用/
           运行时 spread）；字面量形态（三元对象、字面量 spread、getter
           return、normalizeStyle 对象/数组）已由 classStyleOf 下潜为真值
           → 此处跳过 `__dyn__` 不再放过可知内容。 */
        if (styVals.some((v) => v !== '__dyn__')) {
          const virtLabel = `${label} → <${tag} v-bind="{ style: ... }">（v-bind style 键虚拟内联样式）`
          if (hostLevel) inlineStyleOffenders.push(virtLabel + '（宿主级）')
          else if (here) inlineStyleOffenders.push(virtLabel + '（查询栏子树内）')
          else if (ownMpClass) inlineStyleOffenders.push(virtLabel + '（mp-* 骨架元素）')
        }
        /* round19 P2-10：v-html 载体哨兵（三档判定，与静态 style 块同构）
           ——SSR 实证 v-html 注入 `<style>`/`<span style>` 原样生效，是
           与 v-bind 同等效力的模板内 HTML 注入载体。全仓现网 9 处 v-html
           数据流已逐一溯源为静态/转义且均不在防护面内（LoginView 弹层/
           JsonTreeView jtree/DirectoryTree node-label/ManualDrawer/
           FunctionLibrary 均无 mp-* 祖先），防护面外放行维持合法用法，
           防护面内出现即报。 */
        if (hasVHtml) {
          const vhLabel = `${label} → <${tag} v-html="...">（v-html 载体：HTML 注入可携带内联样式/<style>）`
          if (hostLevel) inlineStyleOffenders.push(vhLabel + '（宿主级）')
          else if (here) inlineStyleOffenders.push(vhLabel + '（查询栏子树内）')
          else if (ownMpClass) inlineStyleOffenders.push(vhLabel + '（mp-* 骨架元素）')
        }
        for (const c of n.children ?? []) walk(c, here)
        return
      }
      for (const c of n.children ?? []) walk(c, inQuery)
    }
    walk(root, false)
  }
  const pushCssLiteral = (label: string, raw: string): void => {
    /* 字符串字面量：只认「像路径」的（以 . / @ 开头、无空白、或是拼接出来
       的 `.css` 片段），避免把 `'see ./styles/theme.css'` 这类说明文字判红。 */
    const path = raw.split(/[?#]/, 1)[0]
    const pathLike = raw === '.css' || path === '.css' || raw.startsWith('.') ||
                     raw.startsWith('/') || raw.startsWith('@') || !/\s/.test(raw)
    if (pathLike) pushCss(label, raw)
  }
  const htmlCssRefs = (label: string, root: any): void => {
    walkElements(root, (el) => {
      const tag = String(el.tag).toLowerCase()
      const props = el.props ?? []
      /* 只有**真的会加载样式表**的元素才算入口：`<a href>`、`<img src>`、
         `<link rel=icon>` 都不会应用 CSS，把它们算进来只会制造假红
         （2026-11-03 审计 P2-1 实测）。 */
      const isStyleEl = tag === 'style'
      const sheetState = tag === 'link' ? isStylesheetLink(props) : false
      const isSheetLink = sheetState === true
      /* 动态 rel/动态属性名的 <link> 无法静态判定是否样式表 → fail-closed：
         它的所有 href/src 绑定都按疑似样式表入口处理（round10 P0-3c 实测
         `:rel="'stylesheet'"` 让旧代码把整个元素跳过）。 */
      const isSuspectLink = sheetState === 'dynamic'
      if (!isStyleEl && !isSheetLink && !isSuspectLink) return
      for (const prop of props) {
        if (prop.type === 6) {
          const name = String(prop.name ?? '').toLowerCase()
          if (name !== 'href' && name !== 'src') continue
          pushStylesheet(label, prop.value?.content ?? '')
          continue
        }
        if (prop.type !== 7) continue
        const argStatic = prop.arg?.isStatic === true
        const arg = typeof prop.arg?.content === 'string' && argStatic
          ? prop.arg.content.toLowerCase() : ''
        const exp = typeof prop.exp?.content === 'string' ? prop.exp.content : ''
        /* 动态属性名（`:[k]="..."`）无法归类 → 整体判红（round10 P0-3b）。 */
        if (prop.arg && !argStatic) {
          cssImportOffenders.push(`${label} → <${tag}> 动态属性名绑定无法静态归类: ${prop.arg.content}`)
          continue
        }
        /* `v-bind="{ href: './x.css' }"`（无参数）与 `:href`/`:src` 都要看：
           表达式里的静态字符串逐个判，静态求值不出来的对象整体判红。
           ⚠️ 文本级预过滤只对**非入口元素**生效（普通元素 v-bind="cfg"
           里的 href 字样才用来避免误伤）；入口元素（style/suspect link）
           上的无参绑定必须直接 fail-closed —— round11 P0-1 实测
           `v-bind="cssAttrs"`（对象抽成 script 变量，模板里不见 .css 字样）
           被这行预过滤放行。 */
        if (arg && arg !== 'href' && arg !== 'src') continue
        if (!arg && !isStyleEl && !isSuspectLink && !/(?:href|src|\.css)/i.test(exp)) continue
        const values = staticStringValues(exp)
        if (values === null) {
          cssImportOffenders.push(`${label} → <${tag}> 动态样式表入口无法静态求值: ${exp.trim()}`)
          continue
        }
        for (const v of values) pushStylesheet(label, v)
      }
    })
  }
  const scriptKindOf = (p: string): ts.ScriptKind =>
    /\.tsx$/i.test(p) ? ts.ScriptKind.TSX
    : /\.(ts|mts)$/i.test(p) ? ts.ScriptKind.TS
    : /\.jsx$/i.test(p) ? ts.ScriptKind.JSX
    : ts.ScriptKind.JS
  const scanScriptStrings = (label: string, code: string, kind: ts.ScriptKind): void => {
    /* import 目标即使带空格也必须是登记过的路径；其余字符串按路径形状过滤，
       避免把 `'see ./styles/theme.css'` 这类说明文字判红。 */
    for (const s of tsImportTargets(label, code, kind)) {
      /* fail-closed 哨兵：import/require 参数静态求不出来 → 直接红
         （round10 P0-6：拼接拆词后每段都不像 .css，靠这个兜住）。 */
      if (s.startsWith('__unresolvable_import__ ')) {
        cssImportOffenders.push(s.replace('__unresolvable_import__ ', ''))
        continue
      }
      pushCss(label, s)
    }
    for (const s of tsStringLiterals(label, code, kind)) pushCssLiteral(label, s)
  }
  for (const p of scanFiles) {
    const raw = read(p === 'index.html' ? 'index.html' : `src/${p}`)
    if (p === 'index.html') {
      let ast: any
      try { ast = parseHtml(raw, { comments: true }) } catch (e) {
        cssImportOffenders.push(`${p} → HTML 解析失败: ${String(e)}`)
        continue
      }
      htmlCssRefs(p, ast)
      scanInlineStyles(p, ast)
      walkElements(ast, (el) => {
        if (String(el.tag).toLowerCase() !== 'script') return
        const lang = String((el.props ?? []).find((x: any) => x.type === 6 && x.name === 'lang')?.value?.content ?? '')
        const kind = /^tsx?$/i.test(lang) ? (lang === 'tsx' ? ts.ScriptKind.TSX : ts.ScriptKind.TS) : ts.ScriptKind.JS
        scanScriptStrings(`${p}#script`, elementText(el), kind)
      })
    } else if (p.endsWith('.vue')) {
      try {
        const { descriptor, errors } = parseSfc(raw, { filename: p })
        for (const e of errors) cssImportOffenders.push(`${p} → SFC 解析失败: ${(e as any)?.message ?? String(e)}`)
        for (const s of descriptor.styles) {
          if (s.src) pushStylesheet(p, s.src)
          /* `<style lang="scss">` 允许嵌套，rulesOf 只按纯 CSS 词法解析 →
             内层选择器会从形状判据里消失。当前 0 处 → fail-closed。 */
          if (s.lang && s.lang.toLowerCase() !== 'css') {
            cssImportOffenders.push(`${p} → <style lang="${s.lang}">（非纯 CSS，词法判据不适用）`)
          }
          if (s.module) {
            cssImportOffenders.push(`${p} → <style module>（CSS Modules 改类名，判据对标不上）`)
          }
        }
        /* 外部模板/脚本文件不在本次扫描的文本里，里面的样式与 CSS 入口
           都不可见。当前 0 处 → fail-closed。 */
        if (descriptor.template && descriptor.template.src) {
          cssImportOffenders.push(`${p} → <template src>（外部模板不被扫描）`)
        }
        for (const s of [descriptor.script, descriptor.scriptSetup]) {
          if (s?.src) cssImportOffenders.push(`${p} → <script src>（外部脚本不被扫描）`)
        }
        for (const s of [descriptor.script, descriptor.scriptSetup]) {
          if (!s?.content) continue
          const kind = /^tsx?$/i.test(s.lang ?? '') ? (s.lang === 'tsx' ? ts.ScriptKind.TSX : ts.ScriptKind.TS) : ts.ScriptKind.JS
          scanScriptStrings(p, s.content, kind)
        }
        if (descriptor.template?.ast) {
          htmlCssRefs(p, descriptor.template.ast)
          /* 模板里的 `<style>` 元素会被渲染成真实 DOM，静态 `style="..."`
             直接改计算样式：两者都不在 descriptor.styles 里，本地形状/
             @import 判据看不到（2026-11-03 审计 P0-4 真引擎实测）。 */
          scanInlineStyles(p, descriptor.template.ast)
        }
      } catch (e) {
        cssImportOffenders.push(`${p} → SFC 解析失败: ${String(e)}`)
      }
    } else {
      scanScriptStrings(p, raw, scriptKindOf(p))
    }
  }
  const cssImportUnique = [...new Set(cssImportOffenders)]
  eq(cssImportUnique.length, 0,
     `★ src/index.html 的 .css 引用只许登记过的样式表入口（多出：${cssImportUnique.join(' / ') || '无'}）`)
  const inlineStyleUnique = [...new Set(inlineStyleOffenders)]
  eq(inlineStyleUnique.length, 0,
     `★ 模板/HTML 不许内联 <style> 或 style=""（多出：${inlineStyleUnique.join(' / ') || '无'}）`)

  const localCssImports: string[] = []
  const styleFor = (p: string): string =>
    p === 'index.html' ? styleOfIndex(read('index.html')) : styleOf(read(`src/${p}`), p)
  for (const p of scanFiles) {
    if (p !== 'index.html' && !p.endsWith('.vue')) continue
    /* 先剥注释再剥字符串：`/* @import url(./x.css) *\/` 不是导入，
       `content: "@import"` 也不是。at-rule 名可用转义（`@im\70ort`），
       `@` 后出现反斜杠也判红。 */
    const bare = stripCssStrings(stripCssComments(styleFor(p)))
    if (/@import\b|@[\w-]*\\/i.test(bare)) localCssImports.push(p)
  }
  eq(localCssImports.length, 0,
     `★ .vue/index.html 的 <style> 不许 @import（多出：${localCssImports.join(' / ') || '无'}）`)

  // 缺陷：非 scoped 的普通 .css 里 `:deep()` 不会被编译（那是 vue SFC 编译器的
  // 功能，PostCSS/Vite 处理 .css 时不认），写出来是一条无效选择器，被直接丢弃。
  // 症状是「控件内框怎么都没对齐」，且源码里明明写了那条规则。
  // ⚠️ 判据必须扫**剥掉注释后的** theme.css：这条规则上方那段注释里就写着
  // 「:deep() 无效」，全文匹配会把自己写的提醒判成违规。
  yes(!/:deep\(/.test(stripCssComments(theme)), '★theme.css 里没有 :deep()（非 scoped 样式里它不生效）')
  // 反面对照：内框统一必须走**裸后代选择器**，而且 input / select 共用同一条规则 ——
  // 分成两条各写一遍，几何值迟早会漂（当初外框对齐、框内参差就是这么来的）。
  // 断的是整条选择器列表：`{` 之前只允许是这两个类名，`:deep(` 藏不进去。
  eq((ruleOf(theme, '.page-filter-input .el-input__wrapper') ?? '').split(' {')[0],
     '.page-filter-input .el-input__wrapper, .page-filter-input .el-select__wrapper',
     '★内框统一走裸后代选择器，且 input/select 共用同一条规则')

  // ── 唯一性 ────────────────────────────────────────────────────────────────
  // 缺陷（复审实测 ESCAPED）：在本批规则**后面**再追一条同名规则，
  // `ruleOf`/`propOf` 只认第一条，于是下面所有判据全绿，而浏览器按层叠取的是
  // 后面那条 —— 排版已经被改掉了，没有任何一条断言会响。
  // 「一份样式只写一遍」不只是洁癖：重抄副本正是本轮要根治的缺陷。
  for (const cls of ['page-header', 'page-title', 'page-subtitle', 'page-filters', 'page-filter-input']) {
    eq(ruleCount(theme, `.${cls}`), 1, `（唯一性）.${cls} 在 theme.css 里只定义一次`)
  }
  eq(ruleCount(theme, '.page-filters .el-form-item'), 1, '（唯一性）.page-filters .el-form-item 只定义一次')
  eq(ruleCount(theme, '.page-filter-input .el-input__wrapper'), 1, '（唯一性）input 内框规则只出现一次')
  eq(ruleCount(theme, '.page-filter-input .el-select__wrapper'), 1, '（唯一性）select 内框规则只出现一次')
}

/* ===========================================================================
 * 2) ProjectListView 不再自带定义，但用法仍在，别的样式没被误删
 * ---------------------------------------------------------------------------
 * ⚠️ 2026-10-10 三轮起 PAGES 从两个页面缩到一个：AuditLogsView 已接入
 *    .mp-* 统一骨架，它不再用 .page-header 那三个类，`.surface` / `.toolbar`
 *    也随骨架一起删掉了（查询区改走全局 .mp-query 栅格，卡片角色由 .mp-page
 *    承担）。所以针对它的三条「用法仍在」+ 两条「回归」判定**整体失效**，
 *    换成 AuditLogsView 专属的一组（见 2b）。
 *    ProjectListView 本轮不在统一范围内（用户圈定五页），它继续用
 *    .page-header 那套 —— 所以这条对它的判据原样保留。
 * ========================================================================= */
console.log('\n== 2) ProjectListView 的本地副本已删除、用法仍在 ==')
{
  // ⚠️ PAGES 为空时整组无条件跳过：没有旧骨架页面了，「本地副本已删」这个
  //    守点失去对象。留着空转会让人以为还有页面在用旧骨架。
  if (PAGES.length === 0) {
    console.log('（跳过：旧骨架 .page-header 已无消费者 —— ProjectListView 也已接入 .mp-*）')
  }
  for (const f of PAGES) {
    const view = stripComments(read(`src/views/${f}`))
    const styleAt = view.indexOf('<style')
    yes(styleAt > -1, `${f}：（前提）仍定位得到 <style> 段`)
    const style = view.slice(styleAt)
    yes(style.length > 0, `${f}：（前提）style 段没被整段删空`)

    for (const cls of HEADER_CLASSES) {
      // ⚠️ 判据只认**定义式**（`.page-title {` / `.page-title,`）。写成
      //   `class="page-title"` 的用法不该被判红 —— 那是模板里仍在用这套样式，
      //   正是本轮要保留的东西。
      yes(!defines(view, cls), `★${f}：不再自带 .${cls} 的定义`)
      // 反面对照：删除的是定义，不是用法。全局样式要真能生效，模板里的 class
      // 就必须还在；少了 class 会静默变成「完全没样式的裸标题」。
      yes(view.includes(`class="${cls}"`), `${f}：模板里 class="${cls}" 的用法仍在`)
    }
  }
}

/* ===========================================================================
 * 2b) AuditLogsView 接入 .mp-* 骨架：旧类清干净、新类接上了
 * ---------------------------------------------------------------------------
 * 这组是 group 2 的对偶：那边守「ProjectListView 继续用旧骨架」，这边守
 * 「AuditLogsView 已迁到新骨架」。两边都断，才不会出现「新旧骨架混用」的
 * 中间态（那种状态下五页仍然不是一套样式，而测试全绿）。
 * ========================================================================= */
console.log('\n== 2b) AuditLogsView 已接入 .mp-* 骨架 ==')
{
  const view = stripComments(read('src/views/AuditLogsView.vue'))
  const styleAt = view.indexOf('<style')
  yes(styleAt > -1, 'AuditLogsView：（前提）仍定位得到 <style> 段')
  const style = view.slice(styleAt)

  // 旧骨架的用法必须真的没了（不是只删定义留着 class）
  for (const cls of HEADER_CLASSES) {
    yes(!view.includes(`class="${cls}"`),
       `★AuditLogsView：class="${cls}" 的用法已消失（迁到 .mp-* 了）`)
  }
  // 新骨架必须真的接上了
  yes(/class="mp-page"/.test(view), '★AuditLogsView：最外层是 class="mp-page"')
  yes(/class="mp-sec mp-head"/.test(view), '★AuditLogsView：页头是 .mp-sec.mp-head')
  yes(/class="mp-sec mp-query"/.test(view), '★AuditLogsView：查询栏是 .mp-sec.mp-query')
  yes(/class="mp-sec mp-tbl-scroll"/.test(view), '★AuditLogsView：表格外包 .mp-tbl-scroll')
  // .surface / .toolbar 是**被这次改动删掉**的：留着就是死类（模板不用而样式
  //   还在），下一个人照着加规则会以为「这个页面还有一层卡片」。
  yes(!defines(style, 'surface') && !defines(style, 'toolbar'),
     '★AuditLogsView：.surface / .toolbar 定义与用法都已删（不再是死类）')
  yes(!/class="surface"|class="toolbar"/.test(view),
     '（对照）模板里也没有 class="surface" / class="toolbar" 了')
  // ⚠️ 重置按钮是本轮**新加**的（这页原先只有 查询/导出/清理过期，统一骨架
  //   要求五页都是「查询 + 重置」）。必须连实现一起断 —— 只断模板有按钮的话，
  //   点下去没反应的那种半成品会绿。
  //   2026-10-30：文案已 i18n 化（0059f61），按钮识别改为 onReset 挂点 +
  //   i18n 键（原 <span>重置</span> 字面断言随 i18n 化腐化成假红）。
  yes(/@click="onReset"/.test(view) && /t\('common\.action\.reset'\)/.test(view),
     '★AuditLogsView：查询栏有「重置」按钮（onReset 挂点 + i18n 键）')
  yes(/function onReset\(/.test(view), '★onReset 已实现（不是留了个空壳按钮）')
  yes(/timeRange\.value = null/.test(view),
     '★onReset 连 timeRange 一起清（只清 filters 的话日期选择器还留着，下次查询又带出去）')
}

/* ===========================================================================
 * 3) `.page-filters` 栅格规格逐字钉
 * ========================================================================= */
console.log('\n== 3) 筛选行栅格规格 ==')
{
  const filters = ruleOf(theme, '.page-filters')
  yes(filters !== null, '（前提）定位得到 .page-filters 规则')

  // 缺陷：flex + flex-wrap 给按钮组留不出确定的宽度基准，窄屏下按钮会掉到
  // 任意位置（LogListView 为此迭代过两轮）。auto-fit 栅格是那两轮的结论，
  // 换成 flex 等于把踩过的坑重踩一遍，所以这一串整串钉死、不拆成碎片判据。
  eq(propOf(filters, 'grid-template-columns'),
     'repeat(auto-fit, minmax(min(200px, 100%), 1fr))',
     '★列宽是 repeat(auto-fit, minmax(min(200px, 100%), 1fr))')
  eq(propOf(filters, 'display'), 'grid', '筛选行是 grid（不是 flex-wrap）')
  eq(propOf(filters, 'column-gap'), '16px', '列距 16px')
  eq(propOf(filters, 'row-gap'), '4px', '行距 4px')
  eq(propOf(filters, 'align-items'), 'center', '栅格项垂直居中')

  // 缺陷：EP 的 .el-form-item 默认带 margin-bottom（inline 表单里是 20px），
  // 与 row-gap 叠加会把列挤窄 —— 原来就是靠这条清零的。
  const item = ruleOf(theme, '.page-filters .el-form-item')
  eq(propOf(item, 'margin-bottom'), '0', '（回归）form-item 的下外边距清零')
  eq(propOf(item, 'margin-right'), '0', '（回归）form-item 的右外边距清零')

  // label 固定宽度时输入框要吃掉列内剩余宽度，否则列宽变化时框不跟着伸缩
  eq(propOf(ruleOf(theme, '.page-filter-input'), 'width'), '100% !important',
     '输入控件吃满列宽')

  // 缺陷：EP 默认 el-input(1px 11px) / el-select(4px 12px) 各不相同，外框对齐
  // 但框内文字起始差 1~4px，同行扫过去明显参差。三条几何一起钉，缺一条就复发。
  const wrap = ruleOf(theme, '.page-filter-input .el-input__wrapper')
  eq(propOf(wrap, 'padding'), '1px 11px', '内框 padding 与 el-input 一致')
  eq(propOf(wrap, 'min-height'), '32px', '内框 min-height 钉死 32px')
  eq(propOf(wrap, 'box-sizing'), 'border-box', '内框 box-sizing 钉死（否则高度会多出边框）')
  // select 共用同一条声明 —— 分开写就会两边漂（这正是当初参差的成因）
  eq(ruleOf(theme, '.page-filter-input .el-select__wrapper'), wrap,
     'select 与 input 内框共用同一条声明（不会各写一份而漂移）')
}

/* ===========================================================================
 * 3c) ★ 查询栏 label 不许用**定宽**（2026-11-03 用户截图：英文下被裁）
 *
 * 缺陷实测（浏览器，1680 视口，英文目录）：
 *   Match status 76px / Template ID 70px / Asset name 68px / Username 60px
 * 全部超过 `.mp-fld-l` 的 `width: 56px`，而它有 `white-space: nowrap` →
 * 文字直接溢出压到输入框上，用户看到的是「Match statu|」「Template I|」。
 *
 * 56px 是 2026-10-11 按**中文**最长 4 字（52px）定的，英文文案天然更长。
 * 修法两层（缺一层就复发）：
 *   ① 文案层：英文筛选 label 缩成单词（locales/en/{logs,assets,audit}.ts）；
 *   ② 样式层：`width` → `min-width` —— 中文轨道基准仍是 56px；英文长词时
 *      label 按内容取宽，**同一格内的输入框收缩让位**（栅格轨道宽度不变，
 *      邻列不受影响），而不是裁字。
 *
 * 这条断言钉的是**机制**不是某几个文案：只要定宽回来，下次换任何长词
 * 都会重新溢出，而文案守卫管不到（它只认得当前这批 key）。
 *
 * ⚠️ 2026-11-03 审计证伪：只断 `min-width` + 「没有 width」并不 sound：
 *   ① `max-width:56px; overflow:hidden; text-overflow:ellipsis` 在浏览器里
 *      同样把长词裁成「Match statu|」，守卫却全绿；
 *   ② 文末追加一条同选择器的 `.mp-fld-l { width:56px; overflow:hidden }`
 *      会级联覆盖，而 `ruleOf` 只取第一条，守卫也全绿。
 * 下面把「裁剪类属性的其它写法」和「第二条覆盖规则」一并钉死。
 * ========================================================================= */
console.log('\n== 3c) 查询栏 label 用 min-width 不用定宽 ==')
{
  const fldL = ruleOf(theme, '.mp-fld-l')
  yes(fldL !== null, '（前提）theme.css 里能取到 .mp-fld-l 规则')
  if (fldL !== null) {
    yes(propOf(fldL, 'white-space') === 'nowrap',
       '（前提）.mp-fld-l 仍是 nowrap —— 所以定宽一定会裁字，不是折行')
    /* ruleOf 只取第一条同名规则；后置覆盖规则能绕过下面所有断言。 */
    const hits = [...rulesOf(theme)].filter((r) =>
      /* 不要求点号：`[class~="mp-fld-l"]` 同样能命中 label（终审实测），
         但 `.mp-fld-lite` / `.foo-mp-fld-l` 这类不同类名必须排除。
         必须大小写不敏感：`[class~="MP-FLD-L" i]` 在浏览器里照样命中
         label，而类选择器本身区分大小写，只放过它才是假绿。 */
      r.sels.some((s) => /(?:^|[^\w-])mp-fld-l(?![\w-])/i.test(s)))
    eq(hits.length, 1,
       '★.mp-fld-l 只有一条规则（后置覆盖规则会让上面读到的声明失效）')
    if (hits.length === 1) {
      eq(hits[0].sels.join(', '), '.mp-fld-l',
         '★.mp-fld-l 规则的选择器就是它本身（禁止 .mp-page .mp-fld-l 等更高特异度变体）')
      /* ⚠️ 从 denylist 改成**精确属性/值 allowlist**：终审实测等价的定宽/
         消失写法追不完 —— flex-basis:56px、flex:0 0 56px、flex-shrink:1、
         font:0/1 sans-serif、height+aspect-ratio、animation+@keyframes
         都能绕过逐属性禁令。这里只许下表列出的声明，值也必须匹配。 */
      const FLDL_ALLOW: Record<string, RegExp> = {
        'flex': /^none$/,
        'font-size': /^12\.5px$/,
        'color': /^var\(--mp-color-text-regular\)$/,
        'white-space': /^nowrap$/,
        'min-width': /^56px$/,
        'text-align': /^right$/,
      }
      const decls = declsOf(hits[0].body)
      /* 用 hasOwn 而不是 `p in`：`constructor` / `toString` 等原型链键
         会被判成「已登记」，整条 allowlist 就漏了（终审实测）。 */
      const unknown = [...decls.keys()].filter((p) => !Object.hasOwn(FLDL_ALLOW, p))
      eq(unknown.length, 0,
         `★.mp-fld-l 只许登记过的声明（多出：${unknown.join(' / ') || '无'}）`)
      for (const [p, re] of Object.entries(FLDL_ALLOW)) {
        yes(re.test(decls.get(p) ?? ''),
            `★.mp-fld-l 的 ${p} 必须匹配 ${re}`)
      }
      yes(!hits[0].body.includes('\\'),
          '★.mp-fld-l 规则体不许出现反斜杠（CSS 转义可把 width 写成 w\\69 dth）')
    }
    /* 别名黑名单是无底洞（终审实测 `.mp-fld > :not(input)` / `:where(span)` /
       `:is(span)` / `[class]` / `[class^="mp-fld"]` / `:nth-child(odd)` 都能绕过）。
       改成**作用域精确 allowlist**：凡选择器提到 `mp-fld` 的规则（大小写不敏感），
       必须选择器与属性都登记在 FIELD_ALLOW；多一条规则、多一个属性都红灯。
       只查 width/overflow 这类「裁剪属性」不够 —— 终审实测
       `font:0/1 sans-serif` / `flex:0 0 56px` / `height+aspect-ratio` /
       `animation+@keyframes` 同样能让 label 消失或定宽，却不含这些属性名。
       `.mp-fld-l` 规则由上面的精确 allowlist 单独校验，这里跳过；但
       `[class~="MP-FLD-L" i]` 这类变体会被 hits 计数抓住。 */
    /* 值也要钉：只查属性名时，追加一条 `.mp-fld { display:none }`（或放进
       @media / @supports）名称照样合法，浏览器却让 label 整块消失；规则
       唯一性也要查 —— `ruleOf` 只读第一条，后置规则会级联获胜。 */
    const FIELD_ALLOW: Record<string, Record<string, RegExp>> = {
      // display:flex / align-items / gap / min-width:0 是布局本体
      '.mp-fld': {
        'display': /^flex$/,
        'align-items': /^center$/,
        'gap': /^8px$/,
        'min-width': /^0$/,
      },
      // 日期选择器吃满列宽，不按自身最小宽度溢出
      '.mp-fld .el-date-editor': {
        'width': /^100% !important$/,
        'min-width': /^0$/,
      },
    }
    const mentionsFldL = (s: string): boolean => /(?:^|[^\w-])mp-fld-l(?![\w-])/i.test(s)
    const inFldScope = (s: string): boolean => /(?:^|[^\w-])mp-fld(?![\w-])/i.test(s)
    const offenders: string[] = []
    const ruleCount = new Map<string, number>()
    for (const r of rulesOf(theme)) {
      for (const s of r.sels) {
        if (Object.hasOwn(FIELD_ALLOW, s)) ruleCount.set(s, (ruleCount.get(s) ?? 0) + 1)
      }
      const sel = r.sels.join(', ')
      if (r.sels.some(mentionsFldL)) continue
      if (!r.sels.some(inFldScope)) continue
      if (!Object.hasOwn(FIELD_ALLOW, sel)) {
        offenders.push(`${sel} → 未登记选择器`)
        continue
      }
      const allow = FIELD_ALLOW[sel]
      const decls = declsOf(r.body)
      const unknown = [...decls.keys()].filter((p) => !Object.hasOwn(allow, p))
      if (unknown.length) offenders.push(`${sel} → ${unknown.join('/')}`)
      for (const [p, re] of Object.entries(allow)) {
        if (!re.test(decls.get(p) ?? '')) offenders.push(`${sel} → ${p} 必须是 ${re}`)
      }
    }
    for (const sel of Object.keys(FIELD_ALLOW)) {
      eq(ruleCount.get(sel) ?? 0, 1,
         `★ ${sel} 只有一条规则（@media/@supports 里再来一条会覆盖，ruleOf 只读第一条）`)
    }
    eq(offenders.length, 0,
       `★ .mp-fld 作用域内只有登记过的规则/属性/值（命中：${offenders.join(' | ') || '无'}）`)
    eq(propOf(ruleOf(theme, '.mp-fld'), 'display'), 'flex',
       '★.mp-fld 仍是 display:flex（display:none 会让 label/控件一起消失）')
    /* CSS 原生嵌套 / @scope（2026-11-03 终审实测）：`.mp-fld { & > span {…} }`
       或 `@scope (.mp-fld) { :scope > span {…} }` 的内层选择器都不含
       `.mp-fld` 字面量，上面的作用域扫描看不到，但浏览器照样命中 label。
       theme.css 是纯 CSS、当前未用这些语法 → 直接 fail-closed。 */
    const raw = stripCssComments(theme)
    /* 属性名与 at-rule 名都能用 CSS 转义：`w\69 dth`、`\6f verflow`、
       `@\73 cope`、`@\69 mport` —— 字面量扫描全部失效，浏览器照常执行。
       theme.css 是纯 CSS、当前 0 处反斜杠 → 整文件 fail-closed，需用时再登记。 */
    yes(!raw.includes('\\'),
        '★ theme.css 不许出现反斜杠（CSS 转义可写属性名/at-rule 名，绕过字面量扫描）')
    yes(!/(?:^|[;}])\s*@import\b/i.test(raw),
        '★ theme.css 不许用 @import（导入文件不参与扫描，可藏 .mp-fld-l 定宽规则）')
    yes(!raw.includes('&'),
        '★ theme.css 不许出现 &（CSS 嵌套 & > span 的内层选择器不含 .mp-fld）')
    yes(!/@scope\b/i.test(raw),
        '★ theme.css 不许用 @scope（内层 :scope > span 不含 .mp-fld）')
    /* 命名空间前缀同样能绕过裸类型判据：`x|span` 的 `span` 前面是 `|`，
       BARE_TYPE 的前置边界不认；浏览器里 XHTML 命名空间照常命中 label
       （2026-11-03 审计实测）。theme.css 未用命名空间 → 直接禁。 */
    yes(!/@namespace\b/i.test(raw),
        '★ theme.css 不许用 @namespace（x|span 可绕过裸类型判据）')
    /* 间接类选择器：`[class*="fld-l"]` / `[class]` / `[|class]` / `[*|class]`
       都能命中 label，选择器里却没有 `mp-fld-l` 字面量。theme.css 只允许
       `a:not([class])`（「没有 class 的链接」这一条）→ 其余 targeting class
       的属性选择器（含 namespace 与存在性写法）一律 fail-closed。 */
    const classAttrOffenders: string[] = []
    for (const r of rulesOf(theme)) {
      for (const s of r.sels) {
        if (targetsClassAttr(selNoStrings(s))) {
          classAttrOffenders.push(s)
        }
      }
    }
    eq(classAttrOffenders.length, 0,
       `★ theme.css 不许用 class 属性选择器（多出：${classAttrOffenders.join(' / ') || '无'}）`)
    /* 结构性选择器：`.mp-query-body span` / `.mp-grid > div > span` /
       `:is(span)` 不含 `mp-fld` 字面量，作用域扫描看不到，但照样命中 label。
       theme.css 当前没有任何裸 `span`/`div`/`label` 类型选择器 → 全文件禁用。
       ⚠️ 残余：`.mp-query-body *` 这类只用通配符/祖先的选择器，纯文本
       无法判断它匹配谁，不在本守卫的可判定范围内（见文末残余风险）。 */
    const bareTypeOffenders: string[] = []
    for (const r of rulesOf(theme)) {
      for (const s of r.sels) {
        if (BARE_TYPE.test(selNoStrings(s))) bareTypeOffenders.push(s)
      }
    }
    eq(bareTypeOffenders.length, 0,
       `★ theme.css 不许用裸 span/div/label 选择器（多出：${bareTypeOffenders.join(' / ') || '无'}）`)
    /* 通配符与结构性伪类同样能在不含 mp-fld 字面量时命中 label
       （`:nth-of-type(1)` / `:first-child` / `:not(.zzz)` / `:is(*)` / `html|*`）。
       theme.css 只有两条登记过的 `*` 规则；query/grid 子树里的结构性伪类
       逐条登记并校验声明值。 */
    const STAR_ALLOW = new Set(['.op-code-input *', '.mp-bar-l > *'])
    const starOffenders: string[] = []
    for (const r of rulesOf(theme)) {
      for (const s of r.sels) {
        if (selNoAttrs(selNoStrings(s)).includes('*') && !STAR_ALLOW.has(s)) starOffenders.push(s)
      }
    }
    eq(starOffenders.length, 0,
       `★ theme.css 的 * 选择器只许登记过的两条（多出：${starOffenders.join(' / ') || '无'}）`)
    /* 伪类-only 复合选择器（`:defined`、`:root`、`:hover` 等）没有任何
       class/类型/属性锚点，效果接近 `*`，会绕过上面的通配符禁令
       （2026-11-03 审计 P0-2）。只允许两条按**声明签名**锁死的全局规则：
       `:root` 只许自定义属性，`:focus-visible` 只许 outline。 */
    const UNANCHORED_ALLOW: Record<string, (d: Map<string, string>) => boolean> = {
      ':root': (d) => [...d.keys()].every((k) => k.startsWith('--')),
      ':focus-visible': (d) => [...d.keys()].every((k) => k === 'outline' || k === 'outline-offset'),
      /* round10 P0-7 实测误报：:focus-within / :modal 是纯状态伪类
         （不改变主体范围），theme.css 全局用它们时主体是 *，效果与
         `* { ... }` 同级 —— 但它们的合法场景（表单聚焦态、原生 dialog
         打开态）按声明签名锁死即可，跟 :focus-visible 同型。 */
      ':focus-within': (d) => [...d.keys()].every((k) => k === 'outline' || k === 'outline-offset'),
      ':modal': (d) => [...d.keys()].every((k) => k === 'outline' || k === 'outline-offset'),
    }
    const unanchoredOffenders: string[] = []
    for (const r of rulesOf(theme)) {
      for (const s of r.sels) {
        if (!unanchoredPseudoClasses(selNoStrings(s)).length) continue
        const allow = UNANCHORED_ALLOW[s.trim()]
        if (!allow) { unanchoredOffenders.push(s); continue }
        if (!allow(declsOf(r.body))) unanchoredOffenders.push(`${s}（声明超出登记范围）`)
      }
    }
    eq(unanchoredOffenders.length, 0,
       `★ theme.css 不许用无锚点伪类选择器（多出：${unanchoredOffenders.join(' / ') || '无'}）`)
    /* 状态伪类在 query/grid 子树里等价于「按状态命中任意后代」：
       `.mp-query:hover span` 不含裸类型也会随交互改变 label。子树内一律禁，
       当前 0 处 → 无登记项。 */
    const queryStateOffenders: string[] = []
    for (const r of rulesOf(theme)) {
      for (const s of r.sels) {
        if (!inQueryTree(s)) continue
        const state = pseudoClassNames(selNoStrings(s)).filter((n) => STATE_PSEUDO.has(n))
        if (state.length) queryStateOffenders.push(`${s}（${state.join('/')}）`)
      }
    }
    eq(queryStateOffenders.length, 0,
       `★ .mp-query/.mp-grid 子树里不许状态伪类（多出：${queryStateOffenders.join(' / ') || '无'}）`)
    const QUERY_STRUCT_ALLOW: Record<string, Record<string, RegExp>> = {
      '.mp-grid.mp-grid-fixed > .mp-acts:not(.mp-acts--wide)': {
        'grid-column': /^-2 \/ -1$/,
        'justify-self': /^end$/,
      },
    }
    const queryStructOffenders: string[] = []
    for (const r of rulesOf(theme)) {
      for (const s of r.sels) {
        if (!inQueryTree(s) || !STRUCTURAL_PSEUDO.test(selNoStrings(s))) continue
        if (!Object.hasOwn(QUERY_STRUCT_ALLOW, s)) { queryStructOffenders.push(s); continue }
        const allow = QUERY_STRUCT_ALLOW[s]
        const decls = declsOf(r.body)
        const unknown = [...decls.keys()].filter((x) => !Object.hasOwn(allow, x))
        if (unknown.length) queryStructOffenders.push(`${s} 多出 ${unknown.join('/')}`)
        for (const [x, re] of Object.entries(allow)) {
          if (!re.test(decls.get(x) ?? '')) queryStructOffenders.push(`${s} 的 ${x} 必须是 ${re}`)
        }
      }
    }
    eq(queryStructOffenders.length, 0,
       `★ .mp-query/.mp-grid 子树的结构性伪类只许登记过的规则（多出：${queryStructOffenders.join(' / ') || '无'}）`)
    const blockIssues = cssBlockIssues(theme)
    yes(!blockIssues.nested,
        '★ theme.css 不许用 CSS 嵌套（> span / span 等内层选择器不含 .mp-fld，作用域扫描看不到）')
    /* EOF 未闭合的规则会被浏览器隐式闭合、照常生效；rulesOf 只在 `}`
       时产出，不 fail-closed 就等于漏看（终审实测裁字 20px）。 */
    yes(!blockIssues.unclosed,
        '★ theme.css 的 { 必须全部闭合（EOF 未闭合规则会被浏览器隐式闭合并生效）')
    /* 残余风险（2026-11-03 终审，明确不追）：仍有「显式类/属性锚点」可命中
       label 而不含 mp-fld 字面量（如 `.mp-sec .el-form-item`、`.mp-sec [role]`）
       —— 纯文本无法判断它匹配谁，只能由 UI 评审兜住。本守卫已封死：
       裸 span/div/label、任意 `*`、无锚点伪类、query/grid 子树的状态/结构性
       伪类、class 属性选择器、CSS 转义与额外样式表入口。
       round10 补充裁决（实测）：
       - meta refresh 到 .css 是「导航离开」不是样式应用（sheets=0、
         contentType=text/css、正文即 CSS 源码），不构成注入面，不追；
       - 动态 `:style` 绑定（12 处合法用法）无法静态求值，运行时可注入
         任意样式 —— 由 UI 评审与 code review 兜住，静态守卫不追。 */
  }
}

/* ===========================================================================
 * 3b) ★ 标题 22px → 14px（2026-10-10 二轮），层级靠字重/颜色撑住
 * ========================================================================= */
console.log('\n== 3b) 标题字号与副标题的层级 ==')
{
  const title = ruleOf(theme, '.page-title')
  const sub = ruleOf(theme, '.page-subtitle')
  yes(title !== null && sub !== null, '（前提）.page-title / .page-subtitle 规则可解析')

  // 缺陷本体：四个页面（项目 / 审计日志 / 资源库 / 全局变量）都是工具列表页，
  //   它们的标题在同一层导航里。22px 的标题与调用日志页的 14px 标题并排时，
  //   一眼就能看出不是一套东西（LogListView:800 `.lg-title` 就是 14px/600）。
  eq(propOf(title, 'font-size'), '14px', '★标题是 14px（对齐调用日志页的 .lg-title）')
  // ⚠️ 反面对照的**对象换了**（2026-10-10 三轮）：原来比的是 LogListView 的
  //    .lg-title（那时它是唯一一个 14px 的标题，其余四页是 22px，所以要证
  //    「真的对齐了参照物而不是碰巧同号」）。现在五页统一走 .mp-title，一个
  //    真源，不存在「两个地方可能各漂」的情况 —— 所以对照改成「五页的标题
  //    类**都必须是 .mp-title**，谁自带一份本地标题样式谁红」。
  //    这样断比原来的字号相等更强：字号相等只保证数字巧了，这里保证结构同源。
  const vues: string[] = (readdirSync(new URL('../src/', import.meta.url), { recursive: true }) as string[])
    .filter((p) => p.endsWith('.vue'))
  // 五个目标页（本轮统一的页面）
  const UNIFIED = ['AssetLibraryView.vue', 'ProjectVarsView.vue', 'LogListView.vue',
                   'AuditLogsView.vue', 'UserManagementView.vue']
  const LOCAL_TITLE = ['mp-title', 'mp-page', 'mp-head', 'mp-query']
  for (const f of UNIFIED) {
    const src = read(`src/views/${f}`)
    yes(/class="mp-title"/.test(src), `（对照）${f} 用全局 class="mp-title"`)
    for (const cls of LOCAL_TITLE) {
      yes(!defines(stripComments(src), cls),
         `★${f} 没有自带 .${cls} 定义（五页共用一个真源，不许本地再抄一份）`)
    }
  }
  /* 本地 <style> 会编译成 `.mp-fld-l[data-v-x]`，theme.css 的词法检查看不到；
     查询栏 label 的样式只许在 theme.css。登记项按「选择器 + 声明值」校验 ——
     只放行选择器时，本地 `.mp-fld { display:none; width:56px }` 照样绿
     （终审实测）。 */
  const localSources = [
    ...vues.map((p) => ({ name: p, css: styleOf(read(`src/${p}`), p) })),
    { name: 'index.html', css: styleOfIndex(read('index.html')) },
  ]
  /* 2026-11-18：项目列表删掉了唯一的本地 mp-fld 规则（原"单关键字跨 2 列"
     在范围下拉加入后让两个控件各宽 559px，与全局变量页的 240px 不一致）。
     现在六页查询栏字段宽度统一由 theme.css 的 .mp-grid-fixed + .page-filter-input
     承担；本地 .mp-fld 规则应该为零。 */
  const LOCAL_FLD_ALLOW: Record<string, Record<string, Record<string, RegExp>>> = {}
  const localFldOffenders: string[] = []
  const localFldCount = new Map<string, number>()
  for (const { name: p, css } of localSources) {
    for (const r of rulesOf(css)) {
      for (const s of r.sels) {
        if (!/mp-fld/i.test(s)) continue
        const allow = LOCAL_FLD_ALLOW[p]?.[s]
        if (!allow) { localFldOffenders.push(`${p} → ${s} 未登记`); continue }
        localFldCount.set(`${p}:${s}`, (localFldCount.get(`${p}:${s}`) ?? 0) + 1)
        const decls = declsOf(r.body)
        const unknown = [...decls.keys()].filter((x) => !Object.hasOwn(allow, x))
        if (unknown.length) localFldOffenders.push(`${p} → ${s} 多出 ${unknown.join('/')}`)
        for (const [x, re] of Object.entries(allow)) {
          if (!re.test(decls.get(x) ?? '')) localFldOffenders.push(`${p} → ${s} 的 ${x} 必须是 ${re}`)
        }
      }
    }
  }
  for (const [key, n] of localFldCount) {
    eq(n, 1, `★ ${key} 只有一条本地规则（重复声明会改变级联）`)
  }
  /* 登记项必须真的被命中：组件改写/选择器删掉后，旧条目会永远“通过”
     但不再保护任何东西（与否定式断言同类的假绿）。 */
  for (const [p, sels] of Object.entries(LOCAL_FLD_ALLOW)) {
    for (const s of Object.keys(sels)) {
      eq(localFldCount.get(`${p}:${s}`) ?? 0, 1,
         `★ 本地 .mp-fld* 登记项仍存在且唯一：${p} → ${s}`)
    }
  }
  eq(localFldOffenders.length, 0,
     `★ .vue 本地样式不许定义 .mp-fld*（多出：${localFldOffenders.join(' / ') || '无'}）`)

  /* 本地 scoped 样式同样能命中 label（编译后是 `.mp-fld-l[data-v-x]`），
     而上面只查了选择器里带 mp-fld 的规则。这里**不再按 mp-query/mp-grid
     字面量门控**（审计实测：`span`、`*`、`form span`、`.mp-page span`、
     `:deep(span)` 不含字面量却照样命中 label）。类选择器以外的形状
     （裸 span/div/label、`*`、结构性伪类、class 属性选择器）一律 fail-closed，
     现有组件逐条登记；`:deep(...)` 的内容也在扫描范围内。 */
  const LOCAL_SHAPE_ALLOW: Record<string, Set<string>> = {
    'components/AppShell.vue': new Set(['.app-shell.is-collapsed .nav-item span']),
    'components/assistant/AiAssistantDock.vue': new Set([
      '.ai-history-row span',
      '.model-trigger span',
    ]),
    /* 助手回答的 markdown 首/末元素边距归零：`:first-child`/`:last-child`
       是结构伪类，本地样式默认禁止；这里按 ManualDrawer 的同类用法登记，
       声明体另有哈希钉死（改样式必须重算签名）。 */
    'components/assistant/AssistantMessage.vue': new Set([
      '.markdown-body :deep(> :first-child)',
      '.markdown-body :deep(> :last-child)',
    ]),
    'components/common/CodeExpandDialog.vue': new Set([
      ':global(.el-dialog:has(.cex-card))',
      ':global(.el-dialog:has(.cex-card) .el-dialog__body)',
    ]),
    'components/common/JsonTreeView.vue': new Set(['.jt-caret:not(.is-open)::before']),
    'components/workbench/ApiStepsPane.vue': new Set([
      '.ad-steps-iconbtn:not(:disabled):hover',
      '.ad-steps-iconbtn--danger:not(:disabled):hover',
      '.ad-steps-caret:not(.is-folded)',
      '.ad-steps-preview-item:first-of-type',
    ]),
    'components/workbench/BankOpDialog.vue': new Set([
      '.op-code-card :deep(.cc-run.el-button:hover:not(.is-disabled))',
      '.op-code-card :deep(.cc-run.el-button:active:not(.is-disabled))',
      '.op-native-sel:hover:not(:disabled)',
      '.op-native-input:hover:not(:disabled)',
      '.op-fmt-btn:first-child',
      '.op-fmt-btn:last-child',
      '.op-fmt-btn:hover:not(:disabled)',
    ]),
    'components/workbench/BodyKvRows.vue': new Set([
      '.bkr-row > :nth-child(1)',
      '.bkr-row > :nth-child(2)',
      '.bkr-row > :nth-child(3)',
      '.bkr-row > :nth-child(4)',
      /* 2026-11-18：form-data 行有 5 格（Type 插在第 3 位），4 列栅格会把
         Value 压成删除按钮的 26px。这三条是 5 格模式的覆盖规则，
         由 body-kv-rows-grid.test.mts 钉语义。 */
      '.bkr--form_data .bkr-row > :nth-child(3)',
      '.bkr--form_data .bkr-row > :nth-child(4)',
      '.bkr--form_data .bkr-row > :nth-child(5)',
      '.bkr-in:hover:not(:disabled)',
      '.bkr-head > span',
    ]),
    'components/workbench/ExampleEditor.vue': new Set([
      '.ee-dark-sel:hover:not(:disabled)',
      '.ee-card-dark :deep(.ci-toggle:hover:not(:disabled))',
    ]),
    'components/workbench/FallbackKvList.vue': new Set(['.fb-list-del:not(:disabled):hover']),
    'components/workbench/ManualDrawer.vue': new Set([
      '.markdown-body :deep(> :first-child)',
      '.markdown-body :deep(tbody tr:nth-child(even))',
    ]),
    'components/workbench/TryRequestCard.vue': new Set([
      '.trc-native-sel:hover:not(:disabled)',
      '.trc-native-input:hover:not(:disabled)',
      '.trc-card :deep(.trc-run.el-button:hover:not(.is-disabled))',
      '.trc-card :deep(.trc-run.el-button:active:not(.is-disabled))',
      '.trc-icon-btn:hover:not(:disabled)',
      '.trc-fmt-btn:first-child',
      '.trc-fmt-btn:last-child',
      '.trc-fmt-btn:hover:not(:disabled)',
    ]),
    'components/workbench/TryRunner.vue': new Set(['.sr-head > *']),
    'views/ApiDetailView.vue': new Set([
      '.ad-meta-cell:first-child',
      '.stub-list:not(.stub-list--collapsed)',
      '.name-input:not(.is-disabled) :deep(.el-input__wrapper:hover:not(.is-focus))',
      '.ad-desc-input:not(.is-disabled) :deep(.el-input__wrapper:hover:not(.is-focus))',
    ]),
    'views/LoginView.vue': new Set([
      '.login-btn:hover:not(:disabled)',
      '.login-btn:active:not(:disabled)',
    ]),
    'views/WorkbenchView.vue': new Set(['.wb-side:not(.wb-side--collapsed)']),
  }
  const localShapeOffenders: string[] = []
  const seenShape = new Set<string>()
  for (const { name, css } of localSources) {
    const allow = LOCAL_SHAPE_ALLOW[name] ?? new Set<string>()
    for (const r of rulesOf(css)) {
      for (const s of r.sels) {
        const bare = selNoStrings(s)
        const shapes: string[] = []
        if (targetsClassAttr(bare)) shapes.push('class 属性')
        if (selNoAttrs(bare).includes('*') && !allow.has(s)) shapes.push('通配符')
        if (BARE_TYPE.test(bare) && !allow.has(s)) shapes.push('裸类型')
        if (STRUCTURAL_PSEUDO.test(bare) && s !== 'a:not([class])' && !allow.has(s)) {
          shapes.push('结构伪类')
        }
        /* 无锚点伪类（`:defined`、`:root`、`:hover`）与 query 子树里的状态
           伪类：组件本地样式同样能按状态命中 label，规则与 theme 一致。 */
        if (unanchoredPseudoClasses(bare).length && !allow.has(s)) shapes.push('无锚点伪类')
        if (inQueryTree(s) && pseudoClassNames(bare).some((n) => STATE_PSEUDO.has(n)) &&
            !allow.has(s)) {
          shapes.push('query 状态伪类')
        }
        if (shapes.length) localShapeOffenders.push(`${name} → ${s}（${shapes.join('+')}）`)
        if (allow.has(s)) seenShape.add(`${name}:${s}`)
      }
    }
  }
  eq(localShapeOffenders.length, 0,
     `★ .vue/index.html 本地样式只许显式类选择器形状（多出：${localShapeOffenders.join(' / ') || '无'}）`)
  /* 登记项必须仍然存在：组件重命名/选择器改写后，旧 allowlist 条目会
     永远“通过”但再也保护不到任何东西（与否定式断言同类的假绿）。 */
  for (const [name, sels] of Object.entries(LOCAL_SHAPE_ALLOW)) {
    for (const s of sels) {
      eq(seenShape.has(`${name}:${s}`), true,
         `★ 本地形状登记项仍存在：${name} → ${s}`)
    }
  }
  /* P2-1：只钉「选择器存在」时，把登记规则的规则体改成 `display:none`
     仍然绿。这里把每个登记选择器的**声明体**（出现顺序、normalize 后）
     做 sha256 钉死；同一选择器出现多条规则时全部计入。声明体是机械生成的
     （见 LOCAL_SHAPE_SIG），合法改样式时按新值重算即可。 */
  const shapeBodies = new Map<string, string[]>()
  for (const { name, css } of localSources) {
    for (const r of rulesOf(css)) {
      for (const s of r.sels) {
        const key = `${name}:${s}`
        const list = shapeBodies.get(key) ?? []
        /* ⚠️ 只哈希 body 时，给同一条规则**追加一个选择器**
           （`.allow-sel, :deep(.mp-query .mp-grid) { display:none }`）不会
           改变 allow key 的哈希（2026-11-03 审计 P1-3 实测 rc=0）。
           所以把**整条规则的 selector 列表**也压进签名：追加/重排 selector
           都会让签名变红。 */
        list.push(`${r.sels.join(', ')} => ${norm(r.body)}`)
        shapeBodies.set(key, list)
      }
    }
  }
  const shapeSig = (bodies: string[] | undefined): string =>
    bodies
      ? createHash('sha256').update(JSON.stringify(bodies)).digest('hex').slice(0, 16)
      : 'MISSING'
  const allowShapeKeys = new Set<string>()
  for (const [name, sels] of Object.entries(LOCAL_SHAPE_ALLOW)) {
    for (const s of sels) allowShapeKeys.add(`${name}:${s}`)
  }
  const LOCAL_SHAPE_SIG: Record<string, string> = {
    /* 签名算法：sha256(JSON.stringify(按出现顺序的「selector 列表 => norm(body)」)).slice(0,16)。
       包含 selector 列表：给同一规则追加选择器也会改签名。
       改样式后按此算法重算；不要在测试里加“打印/跳过”开关（会成为绕过口）。 */
    'components/AppShell.vue:.app-shell.is-collapsed .nav-item span': '0426ee072fb7ad2a',
    'components/assistant/AiAssistantDock.vue:.ai-history-row span': 'db102e4607d65468',
    'components/assistant/AiAssistantDock.vue:.model-trigger span': '008163229f52b7c3',
    'components/assistant/AssistantMessage.vue:.markdown-body :deep(> :first-child)': 'a49232e550aa29ec',
    'components/assistant/AssistantMessage.vue:.markdown-body :deep(> :last-child)': 'baf0388e611f8d45',
    'components/common/CodeExpandDialog.vue::global(.el-dialog:has(.cex-card) .el-dialog__body)': 'aa62556b7ac8714e',
    'components/common/CodeExpandDialog.vue::global(.el-dialog:has(.cex-card))': '074e5581da6d9b67',
    'components/common/JsonTreeView.vue:.jt-caret:not(.is-open)::before': 'cbdffc8407c70b6b',
    'components/workbench/ApiStepsPane.vue:.ad-steps-caret:not(.is-folded)': '0bc934fec852e56d',
    'components/workbench/ApiStepsPane.vue:.ad-steps-iconbtn--danger:not(:disabled):hover': 'a50d7fb62738c855',
    'components/workbench/ApiStepsPane.vue:.ad-steps-iconbtn:not(:disabled):hover': 'efe2400a5c601d61',
    'components/workbench/ApiStepsPane.vue:.ad-steps-preview-item:first-of-type': '933ce697c8f5fdf2',
    'components/workbench/BankOpDialog.vue:.op-code-card :deep(.cc-run.el-button:active:not(.is-disabled))': '9fc46ce439d81c13',
    'components/workbench/BankOpDialog.vue:.op-code-card :deep(.cc-run.el-button:hover:not(.is-disabled))': '259d7443a36e72f0',
    'components/workbench/BankOpDialog.vue:.op-fmt-btn:first-child': '2513d719b9791edc',
    'components/workbench/BankOpDialog.vue:.op-fmt-btn:hover:not(:disabled)': 'be226179c68a6e7a',
    'components/workbench/BankOpDialog.vue:.op-fmt-btn:last-child': 'a821be975fce6de8',
    'components/workbench/BankOpDialog.vue:.op-native-input:hover:not(:disabled)': 'af378fd78f2ef2bd',
    'components/workbench/BankOpDialog.vue:.op-native-sel:hover:not(:disabled)': 'af378fd78f2ef2bd',
    'components/workbench/BodyKvRows.vue:.bkr-head > span': '6808271fe0d7340c',
    'components/workbench/BodyKvRows.vue:.bkr-in:hover:not(:disabled)': '6e2993f6e0531f25',
    'components/workbench/BodyKvRows.vue:.bkr-row > :nth-child(1)': '0edcb146c6db6f30',
    'components/workbench/BodyKvRows.vue:.bkr-row > :nth-child(2)': 'ea36c16f81a06bfe',
    'components/workbench/BodyKvRows.vue:.bkr-row > :nth-child(3)': '549584c1f7682817',
    'components/workbench/BodyKvRows.vue:.bkr-row > :nth-child(4)': 'd7ec9f11dc84e8fc',
    'components/workbench/BodyKvRows.vue:.bkr--form_data .bkr-row > :nth-child(3)': '55dc85335f274720',
    'components/workbench/BodyKvRows.vue:.bkr--form_data .bkr-row > :nth-child(4)': '24d729b9c95cd4bb',
    'components/workbench/BodyKvRows.vue:.bkr--form_data .bkr-row > :nth-child(5)': '4f53476553e1a4c4',
    'components/workbench/ExampleEditor.vue:.ee-card-dark :deep(.ci-toggle:hover:not(:disabled))': 'dad26717bcdb4132',
    'components/workbench/ExampleEditor.vue:.ee-dark-sel:hover:not(:disabled)': '07e61921198a1acc',
    'components/workbench/FallbackKvList.vue:.fb-list-del:not(:disabled):hover': '9bb64cc7c7ceaaae',
    'components/workbench/ManualDrawer.vue:.markdown-body :deep(> :first-child)': 'a49232e550aa29ec',
    'components/workbench/ManualDrawer.vue:.markdown-body :deep(tbody tr:nth-child(even))': '7d372cee8347f3c8',
    'components/workbench/TryRequestCard.vue:.trc-card :deep(.trc-run.el-button:active:not(.is-disabled))': '4262ddb1f83366ea',
    'components/workbench/TryRequestCard.vue:.trc-card :deep(.trc-run.el-button:hover:not(.is-disabled))': 'c42c8389a9683686',
    'components/workbench/TryRequestCard.vue:.trc-fmt-btn:first-child': 'ce3198c8c119030f',
    'components/workbench/TryRequestCard.vue:.trc-fmt-btn:hover:not(:disabled)': '338d7b9e36c787d1',
    'components/workbench/TryRequestCard.vue:.trc-fmt-btn:last-child': 'f020cd699dbe3289',
    'components/workbench/TryRequestCard.vue:.trc-icon-btn:hover:not(:disabled)': '7c744e146bce56a1',
    'components/workbench/TryRequestCard.vue:.trc-native-input:hover:not(:disabled)': '1985c5b8ca4709e8',
    'components/workbench/TryRequestCard.vue:.trc-native-sel:hover:not(:disabled)': '1985c5b8ca4709e8',
    'components/workbench/TryRunner.vue:.sr-head > *': '13e9d2a01c10dedd',
    'views/ApiDetailView.vue:.ad-desc-input:not(.is-disabled) :deep(.el-input__wrapper:hover:not(.is-focus))': '1c6314fff3d25409',
    'views/ApiDetailView.vue:.ad-meta-cell:first-child': 'af1d5d1c04b435d8',
    'views/ApiDetailView.vue:.name-input:not(.is-disabled) :deep(.el-input__wrapper:hover:not(.is-focus))': '4d761f02a5f03f3f',
    'views/ApiDetailView.vue:.stub-list:not(.stub-list--collapsed)': '7974ad03c8ba3ef4',
    'views/LoginView.vue:.login-btn:active:not(:disabled)': '7a026cdd825a7380',
    'views/LoginView.vue:.login-btn:hover:not(:disabled)': 'fbbb6eed411a4556',
    'views/WorkbenchView.vue:.wb-side:not(.wb-side--collapsed)': 'd3fabbbd8fb39f28',
  }
  for (const key of allowShapeKeys) {
    eq(LOCAL_SHAPE_SIG[key] ?? 'MISSING', shapeSig(shapeBodies.get(key)),
       `★ 本地形状登记项的声明体未变：${key}`)
  }
  for (const key of Object.keys(LOCAL_SHAPE_SIG)) {
    eq(allowShapeKeys.has(key), true, `★ 本地形状签名没有多余条目：${key}`)
  }

  /* 本地 <style> 的第二组旁路：CSS 转义（`.\\6d p-fld-l`）、嵌套 `&`、
     @scope/@namespace 都能让选择器文本与真实语义脱节。本地样式当前
     0 处 → 直接 fail-closed。字符串先剥掉，`content: "\\2014"` 不误伤。 */
  const localRawOffenders: string[] = []
  for (const { name, css } of localSources) {
    const bare = stripCssStrings(stripCssComments(css))
    if (bare.includes('\\')) localRawOffenders.push(`${name} → 反斜杠`)
    if (bare.includes('&')) localRawOffenders.push(`${name} → &`)
    if (/@scope\b/i.test(bare)) localRawOffenders.push(`${name} → @scope`)
    if (/@namespace\b/i.test(bare)) localRawOffenders.push(`${name} → @namespace`)
    const issues = cssBlockIssues(css)
    if (issues.nested) localRawOffenders.push(`${name} → CSS 嵌套`)
    if (issues.unclosed) localRawOffenders.push(`${name} → { 未闭合`)
  }
  eq(localRawOffenders.length, 0,
     `★ .vue/index.html 本地样式不许用转义/嵌套/@scope/@namespace/未闭合块（多出：${localRawOffenders.join(' / ') || '无'}）`)
  // LogListView 的 .lg-title 必须真的没了（它曾是参照物，留着就是死类 ——
  //   模板不用它而样式还在，会让上面那条「同号是对齐」变成跟空气比）
  const logSrc = stripComments(read('src/views/LogListView.vue'))
  yes(!defines(logSrc, 'lg-title') && !/class="lg-title"/.test(logSrc),
     '★LogListView 的死类 .lg-title 已删（不再有第二处标题样式）')

  // ★ 层级（这一组才是改动的重点）：14 vs 13 只差 1px，字号已经撑不住层级了。
  //   剩下能撑的只有字重与颜色 —— 两条一起钉，少一条层级就糊。
  eq(propOf(title, 'font-weight'), '600', '★标题字重 600（14px 下字重是层级的主要来源）')
  eq(propOf(title, 'color'), 'var(--mp-color-text-primary)',
     '★标题用 text-primary（与副标题的 secondary 拉开一档）')
  eq(propOf(title, 'margin'), '0 0 4px', '★标题下边距仍是 4px（块间距也要留住）')
  eq(propOf(sub, 'font-size'), '13px', '副标题仍是 13px（没跟着标题一起缩）')
  eq(propOf(sub, 'color'), 'var(--mp-color-text-secondary)',
     '★副标题用 text-secondary（与标题的 primary 构成对比）')
  // 字体粗细默认值就是 400，不必声明 —— 但如果有人给副标题也加了 600，
  // 那 14/13 这 1px 的差距就彻底没有任何线索可辨了，所以显式断「不加」。
  yes(!/font-weight/.test(sub ?? ''), '（对照）副标题不额外加粗（否则两行同样重，层级全糊）')
  // ⚠️ 字号不能再大回去：22px 的标题是这个改动的**缺陷本体**，22 会是复发。
  //   这条是有意的收紧 —— 「与基线逐字一致」那条已经因本次改动失效（见 group 4），
  //   如果这里也不钉，「标题字号」这件事就彻底没有任何断言管了。
  yes(propOf(title, 'font-size') !== '22px', '★标题不会退回 22px（那正是本轮要根治的规格）')
}

/* ===========================================================================
 * 4) ★ 与 git HEAD 里旧副本逐字一致
 * ========================================================================= */
console.log('\n== 4) 与旧页面的副本逐字一致 ==')
{
  /** 取某个视图「仍带这三段定义」的最后一个版本。HEAD 命中就直接用；
   *  本轮改动一旦提交，HEAD 就没有了，退到 `git log -S` 找到的那次提交的父提交。 */
  const baseline = (file: string): { src: string; ref: string } | null => {
    const rel = `${VIEW_DIR}/${file}`
    const show = (ref: string): string | null => {
      try {
        return execFileSync('git', ['show', `${ref}:${rel}`],
                            { cwd: ROOT, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 })
      } catch { return null }
    }
    const head = show('HEAD')
    if (head !== null && head.includes('.page-header {')) return { src: head, ref: 'HEAD' }
    // HEAD 已经没有这三段（= 本轮改动已提交）→ 退到「删掉它们的那次提交」的父提交
    let commits: string[] = []
    try {
      commits = execFileSync('git', ['log', '-S.page-header', '--format=%H', '-n', '20', '--', rel],
                             { cwd: ROOT, encoding: 'utf8' }).trim().split('\n').filter(Boolean)
    } catch { /* git 不可用 / 不是仓库 → 下面统一判红 */ }
    for (const c of commits) {
      const parent = show(`${c}^`)
      if (parent !== null && parent.includes('.page-header {')) return { src: parent, ref: `${c.slice(0, 7)}^` }
    }
    return null
  }

  // 基线只解析它的 <style> 段（见 styleOf 的注释：整份 SFC 会把 `<style scoped>`
  // 算进「选择器」，紧跟开标签的那条规则必然解析失败）
  const olds = PAGES.map((f) => {
    const b = baseline(f)
    return b === null
      ? { f, ref: '', src: null, style: '' }
      : { f, ref: b.ref, src: b.src, style: styleOf(b.src, `${f}@${b.ref}`) }
  })
  for (const o of olds) {
    yes(o.src !== null, `（前提）能取到 ${o.f} 的旧版本（基线 ref：${o.ref || '取不到'}）`)
  }

  // ★★★ 本组最承重的一条。抽到全局的这段 CSS 如果与被删掉的副本有任何一字节
  // 不同（哪怕只是把 `var(--mp-color-text-primary)` 写死成 `#0f172a`，或改一个
  // px），两个旧页面的渲染就会变 —— 而「样式抽全局」本身没有任何测试会发现这件事，
  // 因为类型检查不碰 CSS，页面截图也不会有人去逐像素比。
  // 比对口径 = 「选择器列表 + 全部声明」的归一化文本（剥注释 + 折叠空白）：
  // 注释与缩进不影响渲染，不算差异；**声明只要差一个字符就红**。
  //
  // ⚠️ `.page-title` 自 2026-10-10 二轮起**走另一条口径**，不是放行：
  //   基线记的是 22px 的标题，而本轮**有意**把它改成 14px（缺陷本体就是
  //   「四个工具列表页的标题比调用日志大一倍」）。所以对这个类：
  //     ① 剥掉 font-size 后，其余声明仍必须与基线**逐字一致**（字重/颜色/
  //        行高/外边距一个都不许动）；
  //     ② font-size 的旧值（22px）与新值（14px）各自钉死。
  //   若只做 ①不做 ②，等于「字号这条属性从此没人管」；只做 ②不做 ①则是
  //   把整条规则放行 —— 两种都是放松，这里两条都要。
  const RESIZED = new Set(['page-title'])
  for (const o of olds) {
    if (o.src === null) continue
    for (const cls of HEADER_CLASSES) {
      const now = ruleOf(theme, `.${cls}`)
      const before = ruleOf(o.style, `.${cls}`)
      // ⚠️ 这两条「可解析」不是凑数：`ruleOf` 取不到时返回 null，而下一行的
      //   `eq(null, null)` **是绿的** —— 只留 eq 就等于整组自证（首轮实跑真的踩到：
      //   theme.css 里紧跟注释块的两条规则解析失败，却一路比「通过」）。
      //   所以「双方都取不到」必须在这里先红掉，比对才有意义。
      yes(now !== null, `theme.css 里 .${cls} 规则可解析（取不到就没法比）`)
      yes(before !== null, `${o.f} 的旧副本里 .${cls} 规则可解析`)
      if (RESIZED.has(cls)) {
        eq(withoutFontSize(now), withoutFontSize(before),
           `★.${cls} 除 font-size 外与 ${o.f} 的旧副本逐字一致（其余渲染不变）`)
        eq(propOf(before, 'font-size'), '22px', `${o.f} 的旧副本标题确实是 22px（基线没跑偏）`)
        eq(propOf(now, 'font-size'), '14px', `★.${cls} 的 font-size 是 14px（22px → 14px 这次有意改动）`)
      } else {
        eq(now, before, `★.${cls} 与 ${o.f} 的旧副本逐字一致（渲染不变）`)
      }
    }
  }

  // 反面对照：两页旧副本本来就不一样的话（历史上重抄过一次），单独说出来，
  // 而不是让上面三条 eq 变成「各自都对、整体不同」的假绿。
  // ⚠️ 2026-10-10 三轮：PAGES 从两页缩到一页（AuditLogsView 迁到 .mp-*），
  //   olds[1] 不存在了。这条对照**只在还有第二页时才有意义**，所以加长度守卫；
  //   不守卫就是 `ruleOf(undefined.style, ...)` 直接 TypeError 崩掉 —— 而崩溃
  //   会被当成「测试挂了」，看不出是判据本身该退场。
  if (olds.length >= 2) {
    const p = ruleOf(olds[0].style, '.page-title')
    const a = ruleOf(olds[1].style, '.page-title')
    eq(p, a, '（对照）两个旧页面原本就是逐字相同的副本（不存在「只迁了其中一个」）')
  } else {
    // ⚠️ 2026-10-11：PAGES 为空 → 连一个旧骨架页面都没有了，跨页副本对照
    //    彻底失去对象。这里断「确实为空」而不是放行 —— 空转的 else 分支会让
    //    group 4 看着还在守东西，其实什么都没守。
    yes(olds.length === 0, '（对照）旧骨架页面已清零，跨页副本对照不再适用')
  }
}

/* ===========================================================================
 * 5) 负向守卫：全仓不得再长出第三份副本
 * ========================================================================= */
console.log('\n== 5) 全仓无本地副本 ==')
{
  const vues: string[] = (readdirSync(new URL('../src/', import.meta.url), { recursive: true }) as string[])
    .filter((p) => p.endsWith('.vue'))
  yes(vues.length > 10, `（前提）扫到了 ${vues.length} 个 .vue`)

  const LOCAL = ['page-header', 'page-title', 'page-subtitle', 'page-filters', 'page-filter-input']
  const offenders: string[] = []
  for (const rel of vues) {
    const src = stripComments(read(`src/${rel}`))
    for (const cls of LOCAL) {
      if (defines(src, cls)) offenders.push(`${rel}: .${cls}`)
    }
  }
  // 缺陷（就是本轮要根治的那个）：同一段样式在 N 个文件里各存一份，改一处忘了
  // 另一处 → 两个页面渲染开始不一致，而且没人说得清哪份才是对的。
  // 资源库 / 全局变量两页接进来时最容易复发（它们会「照抄附近那个页面」）。
  eq(offenders, [], '★全仓没有任何 .vue 自带这套类的定义（没有第三份副本）')

  // 反面对照：用法必须还在有人用 —— 全删干净说明抽错了方向（页面会裸奔）
  // ⚠️ 2026-10-10 三轮：旧骨架的消费者从四页缩到一页（ProjectListView）——
  //    资源库/全局变量/审计日志迁到 .mp-*，调用日志/用户管理本来就不用这套。
  //    所以阈值从 >=2 降到 >=1，并额外钉「新骨架有五页在用」：旧骨架退场
  //    不等于没人在用，新骨架没人用才是真退场（五页会集体裸奔）。
  // ⚠️ 2026-10-11：ProjectListView 也迁到 .mp-*，旧骨架**彻底退场**。
  //    反证从「必须还有人用」翻转成「必须已无人在用」—— 旧类若还有消费者，
  //    说明有页面没迁完，而那正是「五页不统一」的漏网页面。
  const users = vues.filter((rel) => HEADER_CLASSES.some((c) => read(`src/${rel}`).includes(`class="${c}"`)))
  eq(users, [], '★旧骨架 .page-header 已无任何消费者（七页全迁 .mp-*，漏一页就不统一）')
  const mpUsers = vues.filter((rel) => read(`src/${rel}`).includes('class="mp-page"'))
  eq(mpUsers.length, 7,
     '★恰有 7 个页面接入 .mp-page（资源库/全局变量/调用日志/调用统计/审计日志/用户管理/项目列表）')
  // 新骨架同样不许有人本地自带定义
  const mpOffenders: string[] = []
  for (const rel of vues) {
    for (const cls of ['mp-page', 'mp-title', 'mp-head', 'mp-query', 'mp-bar', 'mp-pager', 'mp-tbl-scroll']) {
      if (defines(stripComments(read(`src/${rel}`)), cls)) mpOffenders.push(`${rel}: .${cls}`)
    }
  }
  eq(mpOffenders, [], '★全仓没有任何 .vue 自带 .mp-* 的定义（与旧骨架同一条规矩）')
}

/* ===========================================================================
 * 6) ★ `.op-code-input` 抽全局 + 死类 `op-expand-dark` 已清（2026-10-10 二轮）
 * ========================================================================= */
console.log('\n== 6) 暗色代码框 .op-code-input 抽全局 ==')
{
  // 抽全局的动因与 .page-title 同源，但要复用它的是**第二个组件**
  // （ProjectVarsView 的「放大查看」弹窗）。留在 BankOpDialog 的 scoped 里，
  // 那边只能重抄；而 scoped 的 data-v 对不上是**静默失效**（掉回浏览器默认
  // 白底黑字 textarea），类型检查与任何字符串断言都发现不了。
  const code = ruleOf(theme, '.op-code-input')
  yes(code !== null, '（前提）theme.css 里能取到 .op-code-input 规则')
  // 唯一性：追一条同名规则在后面，ruleOf 只认第一条 → 下面全部绿而浏览器
  //   取的是后面那条。与 group 1 的唯一性守卫同一条理由。
  eq(ruleCount(theme, '.op-code-input'), 1, '（唯一性）.op-code-input 在 theme.css 只定义一次')
  eq(ruleCount(theme, '.op-code-input:focus'), 1, '（唯一性）:focus 变体只定义一次')
  eq(ruleCount(theme, '.op-code-input[readonly]'), 1, '（唯一性）[readonly] 变体只定义一次')
  // ⚠️ 只断「有定义」不够：删一个声明（少一条 border-radius）渲染就变了，
  //   而纯 CSS 没有任何运行时兜底。所以把承重的几何逐条钉死。
  eq(propOf(code, 'background'), 'var(--code-bg-soft)', '★代码框底色走 --code-bg-soft（浅 #fff / 深 #262626）')
  eq(propOf(code, 'color'), 'var(--code-text)', '★正文色走 --code-text（深色下 #d4d4d4，对比度 11.25:1）')
  eq(propOf(code, 'border'), '1px solid var(--code-border)', '★边框 1px solid var(--code-border)（与卡壳分隔）')
  eq(propOf(code, 'white-space'), 'pre', '★长行不折行（折行会把缩进读乱）')
  eq(propOf(code, 'overflow-x'), 'auto', '长行横向滚动而不是撑破容器')
  yes(/monospace/.test(code ?? ''), '代码框用等宽字体（这是一段代码，不是一段话）')
  // [readonly] 变体不能丢：放大查看弹窗是**只读**的，丢了就退回可编辑态的
  // 亮底，用户会以为能改（实际改了也没地方保存）。
  eq(propOf(ruleOf(theme, '.op-code-input[readonly]'), 'background'), 'var(--code-bg-disabled)',
     '★[readonly] 变体还在（只读展示时压暗一档）')

  // 反面对照：本地副本必须真的删干净了。两处消费者（BankOpDialog 的四个
  // textarea + ProjectVarsView 的放大弹窗）都还在用它，只删定义不删用法
  // 会让那些框**整条掉样式**，而没有任何报错。
  const vues: string[] = (readdirSync(new URL('../src/', import.meta.url), { recursive: true }) as string[])
    .filter((p) => p.endsWith('.vue'))
  const locals: string[] = vues.filter((rel) => defines(stripComments(read(`src/${rel}`)), 'op-code-input'))
  eq(locals, [], '★全仓没有任何 .vue 再自带 .op-code-input 的定义（本地副本已删干净）')
  const users = vues.filter((rel) => stripComments(read(`src/${rel}`)).includes('class="op-code-input'))
  // 2026-10-12 二轮：4 → 3，但**不是少了一个消费者，是三处合成了一处**。
  //   BankOpDialog / ProjectVarsView / DataBankDrawer 的放大弹窗原本各写一份
  //   「el-dialog + textarea.op-code-input + 关闭按钮」，本轮抽成共享组件
  //   CodeExpandDialog（顺带让三处都拿到格式化/自动换行/复制/全选 —— 各写一份的
  //   后果是功能漂移：用户要格式化时只有一处有）。于是 .op-code-input 的用法从
  //   3 个文件收敛到 1 个（外加 BankOpDialog 卡内编辑器与 TryRequestCard 各一处）。
  // 这条判据的用意是「全局那一份没被谁本地重定义、且已知的消费者都还在用它」，
  // **不是**「永远只许 N 个消费者」—— 真有正当复用时改这里，比在新组件里重抄一份
  //   #262626 底色（那正是下面 group 5 要防的第三份副本，且 scoped data-v 对不上时
  //   是静默失效）要好。
  // 2026-11-14（P1-1）：BankOpDialog 的卡内编辑器换成 VarTextArea，根 wrapper
  //   不能再挂 .op-code-input —— 该规则带 overflow-x:auto（另一轴 auto），
  //   候选浮层（wrapper 内的绝对定位子节点）会被裁掉，联想实际不可用。
  //   消费者从 3 → 2：CodeExpandDialog + TryRequestCard（放大窗的原生 textarea）。
  eq(users.sort(), [
    'components/common/CodeExpandDialog.vue',
    'components/workbench/TryRequestCard.vue',
  ], '（对照）恰有 2 个组件在用 .op-code-input（CodeExpandDialog + TryRequestCard 放大窗）')
  // 比数量更强的一条：数量没变也可能某处又挂回去 —— 钉住挂载点本身。
  const bankDialogSrc = read('src/components/workbench/BankOpDialog.vue')
  const vtaMounts = [...bankDialogSrc.matchAll(/<var-text-area[\s\S]*?\/>/g)].map((m) => m[0])
  eq(vtaMounts.length, 3, '（前提）BankOpDialog 仍有三处 var-text-area 挂载点')
  eq(vtaMounts.filter((s) => /class="[^"]*op-code-input/.test(s)), [],
     '★三个 var-text-area 挂载点都不再带 op-code-input（overflow-x:auto 会裁掉候选浮层）')

  // 死类：`op-expand-dark` 挂在放大弹窗上却**零条 CSS 定义**（2026-10-10 清理）。
  // 它留着不是「无害」—— 看着像弹窗壳有暗色样式，真有人照着它加规则就会
  // 以为浅色弹窗是既定设计。所以连用法带定义一起断言消失。
  // ⚠️ 判据扫**剥掉注释后**的源码：文件头与弹窗处都留了「这个死类已删」的说明，
  //   那些注释里必然出现这个类名，全文匹配会把说明当成残留（判成恒红的假缺陷）。
  const srcFiles: string[] = (readdirSync(new URL('../src/', import.meta.url), { recursive: true }) as string[])
    .filter((p) => /\.(vue|css|ts)$/.test(p))
  const darkUsers = srcFiles.filter((rel) => stripComments(read(`src/${rel}`)).includes('op-expand-dark'))
  eq(darkUsers, [], `★死类 op-expand-dark 已无任何定义/用法（扫了 ${srcFiles.length} 个源码文件）`)
  // 反面对照：BankOpDialog 的文件头必须**留下**这条说明 —— 删类不删说明，
  // 下一个人会以为这里从来没挂过东西，又把它加回去。
  yes(/op-expand-dark/.test(read('src/components/workbench/BankOpDialog.vue')),
     '（对照）BankOpDialog 仍留有「死类已删」的说明注释（防复发）')
}

/* ---------------------------------------------------------------------------
 * == 7) 设置页共享类 + 开关/勾选文字降权（2026-10-10）==
 *
 * 这组是被一次**真实事故**逼出来的：theme.css 被另一轮并行改动整体覆盖时，
 * 下面这几个类被连带删掉了，而两个 .vue 还在引用它们 —— 页面照常渲染、
 * 没有任何报错，只是样式悄悄失效（「字体样式怎么没改好」）。
 * 纯 CSS 文件没有运行时兜底，唯一的护栏就是这里的存在性断言。
 */
console.log('\n== 7) 设置页共享类 / 开关勾选文字 ==')
{
  // 存在性 + 关键声明逐条钉住
  // ⚠️ 声明字符串要跟 ruleOf 的输出同形：norm() 只折叠空白、不吃掉冒号后的空格，
  //   所以是 "font-size: 18px" 而不是 "font-size:18px"（踩过一次，全红）。
  const need = [
    ['.mp-page-head', ['display: flex', 'margin-bottom: 12px']],
    ['.mp-page-head h2', ['font-size: 14px']],
    ['.mp-item-name', ['font-size: 14px', 'font-weight: 400', 'var(--mp-color-text-regular)']],
    ['.mp-item-desc', ['font-size: 12px', 'var(--mp-color-text-secondary)']],
    ['.el-checkbox', ['--el-checkbox-font-weight: 400']],
    ['.el-checkbox__label', ['font-weight: 400', 'var(--mp-color-text-secondary)']],
    ['.el-switch__label', ['font-weight: 400', 'var(--mp-color-text-secondary)']],
    ['.el-switch__label.is-active', ['var(--mp-color-primary)']],
    ['.el-checkbox__input.is-checked + .el-checkbox__label', ['var(--mp-color-text-secondary)']],
  ] as const
  for (const [sel, decls] of need) {
    const rule = ruleOf(theme, sel)
    yes(rule !== null, `7.x ${sel} 在 theme.css 里存在`)
    for (const d of decls) {
      yes(rule !== null && rule.includes(d), `7.x ${sel} 含 ${d}`)
    }
  }

  // ★.mp-item-name 必须是 text-regular（跟 el-form-item__label 同色），
  //   写成 text-primary 会让「字号字重都一样、唯独深浅差一档」——
  //   这正是统一后仍被报「字体不一样」的残余部分。
  const name = ruleOf(theme, '.mp-item-name')
  yes(name !== null && !name.includes('--mp-color-text-primary'),
    '7.y .mp-item-name 不用 text-primary（否则与表单 label 深浅不一档）')

  // 引用侧：类不能只在 theme.css 有、页面却没用；也不能页面用了、主题里没有
  const sysv = read('src/views/SystemSettingsView.vue')
  const prjv = read('src/views/ProjectSettingsView.vue')
  yes(/class="mp-page-head/.test(sysv) && /class="mp-page-head/.test(prjv),
    '7.y 两个设置页都在用 .mp-page-head')
  yes(/mp-item-name/.test(sysv), '7.y 系统设置在用 .mp-item-name')
  yes(!/\.mp-page-head\s*\{/.test(stripComments(read('src/views/SystemSettingsView.vue') + read('src/views/ProjectSettingsView.vue'))),
    '7.y 两个设置页都没有本地重定义 .mp-page-head（避免 scoped 副本漂移）')
}

/* ---------------------------------------------------------------------------
 * ⚠️ 本组守不住什么（写明是为了让下一个人别把它当行为验证）：
 *   - CSS 优先级：全局 theme.css 与页面 scoped 样式同时命中同一个类时谁赢，
 *     断不出来（只能靠浏览器实测）；
 *   - theme.css 的 import 顺序、以及它在打包产物里是否被 tree-shake 掉；
 *   - `:global()` / teleport 之类的作用域问题（本轮这三段不涉及）；
 *   - `.page-title` 的字号是「与 LogListView 对齐」这个**意图**：本组只能证明
 *     两处字号相等（+ 本轮钉的 14px），证不了「14px 就是对的」——那是设计决定，
 *     要改只能连参照物一起改，然后这两条会一起红（那正是我们要的行为）。
 *   运行时兜底仍是 `npm run vue-tsc` + 浏览器实测。
 * ------------------------------------------------------------------------- */
/* ===========================================================================
 * 7) ★ 2026-10-28：接入 .mp-page 的页面，其「会溢出的一屏」必须自己成为滚动区
 *
 * 背景（用户提问「使用统计是否应该和调用日志等页面一样保持一屏兼容」引出的真缺陷）：
 *   .mp-page 锁了 `max-height: calc(100vh - 52px)` + `overflow: hidden`，
 *   注释写明「卡片最高一屏，超出由表格内部滚」。调用日志靠 .mp-tbl-scroll 做到了；
 *   而 LogStatsView 的内容天然更高（5 卡片 + 趋势图 + 两张并排表），它的
 *   .stats-body 是 overflow:visible，于是超出部分被
 *   **hidden 直接切掉**——1440×900 实测超出 873px：趋势图下半、状态码分布、
 *   未命中路径全部不可达，页面自身也不出滚动条。
 *
 *   ⚠️ 这个缺陷**量不出来**：documentElement.scrollHeight 被祖先的 hidden 掩盖，
 *     读数是 900（== 视口），看着像"一屏兼容、很健康"。必须逐层量
 *     `.mp-page.scrollHeight vs clientHeight` 与每个子段的 overflow-y 才发现。
 *     所以这条判据守的是「结构上必须是滚动区」，不是守某个像素值。
 *
 * 本组能守的：.mp-page 直接子段里，overflow-y 不是 visible 的那一段必须存在，
 *   且必须是 flex:1 1 auto + min-height:0 + overflow-y:auto 三件套
 *   （照 .mp-tbl-scroll 口径；缺 min-height:0 时 flex 子项不会被压缩，
 *   卡片照样被顶出视口）。
 * 本组守不住的（同文件末段说明）：CSS 优先级、实际滚动量、内容是否真的可达 ——
 *   那些靠浏览器实测（本次已实测 scrollTop 0→873、末行完整可见）。
 * --------------------------------------------------------------------------- */
{
  const stats = read('src/views/LogStatsView.vue')
  const statCss = styleOf(stats, 'LogStatsView.vue')

  /* ① .stats-body 必须同时是滚动区（类是拼接上去的，不是另起一个类） */
  yes(/class="mp-sec stats-body stats-scroll"/.test(stats),
     'LogStatsView 的 stats-body 同时挂 stats-scroll（不新起类名，沿用 .mp-sec 结构）')

  /* ② 三件套逐条钉：flex 收缩 + min-height:0 + overflow-y:auto。
     ⚠️ 必须切出规则体再查：全文件搜会命中 .mp-tbl-scroll 或别处的同名声明
        （同族假绿踩过 5 次，其中一次就是 CSS 正则贪吃抓到别的规则）。 */
  const m = /\.stats-body\.stats-scroll\s*\{([^}]*)\}/.exec(statCss)
  yes(!!m, 'theme/vue 里有 .stats-body.stats-scroll 规则体（切不出=假绿，必须红）')
  const body = m?.[1] ?? ''
  yes(/flex:\s*1 1 auto/.test(body), 'stats-scroll 用 flex:1 1 auto（让出剩余高度）')
  yes(/min-height:\s*0/.test(body),
     'stats-scroll 有 min-height:0（缺它 flex 子项不被压缩，卡片会被顶出视口）')
  yes(/overflow-y:\s*auto/.test(body), 'stats-scroll overflow-y:auto（超出部分本地滚，不被 hidden 切死）')

  /* ③ 反向：不许退回 overflow:visible —— 那正是缺陷本体 */
  const visibleRule = /\.stats-body\s*\{[^}]*overflow[^}]*\}/.exec(statCss)
  yes(!visibleRule, '.stats-body 没有再写 overflow（退回 visible 就是退回缺陷）')

  /* ④ 元断言：.mp-page 的 max-height 锁必须还在。
     有人若把 max-height 去掉来"修"这个页，五页等高就没了 —— 那是拿一个缺陷
     换另一个缺陷，这里要红。 */
  const themeCss = read('src/styles/theme.css')
  yes(/max-height:\s*calc\(100vh - 52px\)/.test(themeCss),
     '.mp-page 的 max-height 仍在（不许靠去掉它来"修"溢出）')
  yes(/\.mp-page\s*\{[^}]*overflow:\s*hidden/.test(themeCss.replace(/\/\*[\s\S]*?\*\//g, '')),
     '.mp-page 仍是 overflow:hidden（它与 max-height 配套，见 theme.css 注释）')
}

/* ---------- 2026-11-16 审计 P1：接线与层叠改走真实 AST ----------
   P1-2：原先在 stripComments(raw) 上做正则。HTML 注释能剥，但脚本里的
   `//` 注释与普通字符串仍能冒充接线；模板注释里的 `<style scoped>` 也会
   被手写切片先命中。改用 @vue/compiler-sfc 的模板 AST 与 TypeScript AST：
   注释是 trivia，不产生节点，无法冒充。
   P1-1：`ruleOf`/`declsOf` 只认第一条精确选择器。后置的同名规则、更高
   特异度规则、条件 at-rule 包裹、同一规则内后置声明都能改掉 max-height，
   而第一条声明仍然「正确」。这里改为：
   ① canonical 规则必须位于顶层（atDepth 0）；
   ② 生效值按「后出现的非空声明胜」；
   ③ `all`/`max-block-size`/逻辑属性/简写一律 fail-closed；
   ④ 按选择器主体扫全量规则，非 class 主体（`section`/`#app ...`/`:is(...)`）
      改写高度属性同样红；
   ⑤ theme.css 里命中设置页根节点的规则纳入同一扫描。 */
const sfcTemplateAst = (vue: string, label: string): any | null => {
  try {
    const { descriptor, errors } = parseSfc(vue, { filename: label })
    for (const e of errors) styleParseErrors.push(`${label}: ${(e as any)?.message ?? String(e)}`)
    return descriptor.template?.ast ?? null
  } catch (e) {
    styleParseErrors.push(`${label}: ${String(e)}`)
    return null
  }
}
const scriptSetupOf = (vue: string, label: string): string => {
  try {
    const { descriptor, errors } = parseSfc(vue, { filename: label })
    for (const e of errors) styleParseErrors.push(`${label}: ${(e as any)?.message ?? String(e)}`)
    return descriptor.scriptSetup?.content ?? ''
  } catch (e) {
    styleParseErrors.push(`${label}: ${String(e)}`)
    return ''
  }
}
const staticProp = (el: any, name: string): string | null => {
  for (const p of el.props ?? []) if (p.type === 6 && p.name === name) return p.value?.content ?? ''
  return null
}
const directiveExp = (el: any, name: string): string | null => {
  for (const p of el.props ?? []) if (p.type === 7 && p.name === name) return p.exp?.content ?? ''
  return null
}
const hasDynamicBinding = (el: any, arg: string): boolean =>
  (el.props ?? []).some((p: any) => p.type === 7 && p.name === 'bind' && p.arg?.content === arg)
const elementsWithClassToken = (ast: any, token: string): any[] => {
  const out: any[] = []
  walkElements(ast, (el) => {
    const cls = staticProp(el, 'class') ?? ''
    if (cls.split(/\s+/).includes(token)) out.push(el)
  })
  return out
}

/* ===========================================================================
 * 8) ★ 系统设置的所有 Tab 必须一屏内滚（2026-11-16）
 *
 * 用户实测：「系统设置里的 AI 配置、AI 个人授权及数据源也同样超过一屏」；
 * 随后截图反馈表明表单型 Tab（出站安全等）在其它分辨率下也会撑高整页。
 * 根因与个人中心 AI Tab 同族：.set-page 刻意不锁高 + Tab 内容 block +
 * el-table 无高度上限，30 条预设时卡片 1256px、页面 1453px（1280×800）。
 *
 * 修法：所有 Tab 共用一套锁定 —— .sys-settings 锁 max-height，并把
 * tabs/content/pane/card/body 打通成可收缩链；表格型 Tab 由 .ss-tbl-scroll
 * 内部滚，表单型 Tab 由卡片内容区自身滚。
 *
 * ⚠️ min-height:0 是每一环的收缩前提（含根节点；min-height 压过 max-height
 * 时锁高会失效）；缺任意一处都会静默退回「整页被顶高」。
 * --------------------------------------------------------------------------- */
{
  const raw = read('src/views/SystemSettingsView.vue')
  const tpl = sfcTemplateAst(raw, 'SystemSettingsView.vue')
  const script = scriptSetupOf(raw, 'SystemSettingsView.vue')
  const css = stripCssComments(styleOf(raw, 'SystemSettingsView.vue'))

  const sections = elementsWithClassToken(tpl, 'sys-settings').filter((el) => el.tag === 'section')
  eq(sections.length, 1, '★根卡片只有一个 section（AST 读取，注释/字符串不能冒充）')
  const sec = sections[0] ?? {}
  yes(staticProp(sec, 'class') === 'sys-settings set-page',
     '★所有 Tab 共用同一套锁一屏外壳（静态类固定）')
  yes(staticProp(sec, 'ref') === 'rootRef', '★根卡片带 rootRef（供切换 Tab 时复位滚动容器）')
  yes(directiveExp(sec, 'if') === 'auth.user?.is_admin', '★仅管理员渲染（v-if 仍在根节点）')
  eq(directiveProblems(sec, ['if:auth.user?.is_admin']).length, 0,
     '★根节点没有额外的 v-if/v-show/v-else（否则页面可能整体不渲染）')
  yes(!hasDynamicBinding(sec, 'class') && !hasDynamicBinding(sec, 'style') && staticProp(sec, 'style') === null &&
     !(sec.props ?? []).some((p: any) => p.type === 7 && p.name === 'bind' && !p.arg),
     '★根节点没有条件 class / 内联 style / 无参 v-bind（不存在「只锁部分 Tab」的分支）')
  yes(hasActiveTabResetWatch(script, 'SystemSettingsView.vue', styleParseErrors),
     '★切换 Tab 时复位共享滚动容器（顶层 watch + rootRef 链，死代码/错误目标不能冒充）')

  eq(topRuleCount(css, '.sys-settings'), 1,
     '★根选择器只有一条**顶层**规则（多一条或包进条件 at-rule 都可绕过锁高）')
  const rootBody = topRuleBody(css, '.sys-settings')
  const rd = rootBody === null ? null : declsOf(rootBody)
  yes(!!rd && rd.get('max-height') === 'calc(100vh - 52px)' && rd.get('min-height') === '0' &&
     propProblems(rd, ['max-height', 'min-height', 'flex']).length === 0,
     '★根卡片最高一屏且 min-height 归零，没有 min-block-size/height/flex 等越权属性')
  eq(rogueHeightRules(css, ['sys-settings', 'set-page'], ['.sys-settings']).length, 0,
     '★本地样式没有其它规则改写根节点的高度/溢出/伸缩属性（含 section/#app 非 class 主体）')

  eq(topRuleCount(theme, '.set-page'), 1,
     '★theme.css 的 .set-page 只有一条顶层规则（后置同名规则可覆盖 min-height/锁高）')
  const themeRoot = topRuleBody(theme, '.set-page')
  const td = themeRoot === null ? null : declsOf(themeRoot)
  yes(!!td && td.get('min-height') === '0' && !td.has('max-height') && !td.has('all') &&
     !td.has('max-block-size'),
     '★全局 .set-page 仍不锁 max-height、min-height 归零（守卫独立于组件样式）')
  eq(rogueHeightRules(theme, ['set-page', 'sys-settings', 'project-settings', 'personal-center'],
       ['.set-page']).length, 0,
     '★theme.css 没有其它规则改写设置页根节点的高度/溢出/伸缩属性')

  const tabsD = declsOf(topRuleBody(css, '.sys-settings .ss-tabs') ?? '')
  yes(tabsD.get('flex') === '1' && tabsD.get('min-height') === '0' &&
     !tabsD.has('flex-shrink') && !tabsD.has('flex-grow') && !tabsD.has('flex-basis'),
     'Tab 容器占满卡片剩余高度且可收缩（生效值；不允许再覆盖 flex 长写）')

  const contentSel = '.sys-settings :deep(.el-tabs__content)'
  eq(topRuleCount(css, contentSel), 1, '★内容区选择器只有一条顶层规则')
  const cd = declsOf(topRuleBody(css, contentSel) ?? '')
  yes(cd.get('flex') === '1' && cd.get('min-height') === '0' &&
     cd.get('overflow-x') === 'hidden' && cd.get('overflow-y') === 'auto' &&
     propProblems(cd, ['flex', 'min-height', 'overflow-x', 'overflow-y']).length === 0,
     '★Tab 内容可收缩且有纵向兜底滚动（简写/逻辑属性/var 均 fail-closed）')
  eq(contentRogueRules(css, contentSel).length, 0,
     '★没有等价选择器（如 :deep(.el-tabs > .el-tabs__content)）改写内容区高度/溢出')

  const paneD = declsOf(topRuleBody(css, '.sys-settings :deep(.el-tab-pane)') ?? '')
  yes(paneD.get('height') === '100%' && paneD.get('display') === 'flex' &&
     paneD.get('flex-direction') === 'column' && paneD.get('min-height') === '0',
     '★Tab 面板改为纵向 flex（卡片/表格才能成为可收缩项）')

  const ssCardD = declsOf(topRuleBody(css, '.sys-settings .ss-card') ?? '')
  yes(ssCardD.get('flex') === '1' && ssCardD.get('min-height') === '0' &&
     ssCardD.get('display') === 'flex' && ssCardD.get('flex-direction') === 'column',
     '★卡片本体铺满面板且可收缩')

  const bodyD = declsOf(topRuleBody(css, '.sys-settings .ss-card :deep(.el-card__body)') ?? '')
  yes(bodyD.get('flex') === '1' && bodyD.get('min-height') === '0' &&
     bodyD.get('display') === 'flex' && bodyD.get('flex-direction') === 'column' &&
     bodyD.get('overflow-y') === 'auto' && !bodyD.has('overflow') && !bodyD.has('overflow-block'),
     '★卡片内容区铺满卡片且自身滚动（表单 Tab 与极矮视口下的分页器都靠它可达）')

  const scrollD = declsOf(topRuleBody(css, '.ss-tbl-scroll') ?? '')
  yes(scrollD.get('flex') === '1 1 auto' && scrollD.get('min-height') === '120px' &&
     scrollD.get('overflow') === 'auto',
     '★表格滚动容器：吃满剩余高度、120px 可见下限、超出自身滚（照 .mp-tbl-scroll 口径）')

  const wrapped = elementsWithClassToken(tpl, 'ss-tbl-scroll').filter((el) =>
    (el.children ?? []).some((c: any) => c.type === 1 && c.tag === 'el-table')).length
  eq(wrapped, 1, '★仅剩个人授权弹窗用表格（2026-11-17 从页签并入 AI 配置），其 el-table 仍包进 .ss-tbl-scroll')
  /* 2026-11-17：数据源 / AI 配置两个 Tab 改为与项目设置一致的卡片列表，
     不再有表格；卡片列表同样必须包进 .ss-list-scroll，否则行数一多照样顶高整页。 */
  const wrappedLists = elementsWithClassToken(tpl, 'ss-list-scroll').filter((el) =>
    (el.children ?? []).some((c: any) =>
      c.type === 1 && staticProp(c, 'class')?.split(/\s+/).includes('mp-cfg-list'))).length
  eq(wrappedLists, 2, '★数据源 / AI 配置的卡片列表都包进 .ss-list-scroll（锁一屏、内部滚）')

  /* 2026-11-17 用户实测：系统设置 → AI 配置的「设为默认」只给非默认行渲染，
     点默认后按钮消失、那一格塌掉（个人中心同款已改为恒渲染置灰）。
     同时 .mp-cfg-actions 的间距在 2px/14px 之间交替：EP 的
     `.el-button + .el-button { margin-left:12px }` 只命中未包裹的那几对，
     与容器 gap 叠加后同排疏密不一。与 .mp-acts 同一条修法：归零 margin。 */
  const setDefaultBtns: any[] = []
  walkElements(tpl, (el) => {
    if (el.tag !== 'el-button') return
    const labelled = (el.children ?? []).some((c: any) =>
      (c.type === 5 && String(c.content?.content ?? '').includes('common.action.setDefault')) ||
      (c.type === 2 && String(c.content ?? '').includes('common.action.setDefault')))
    if (labelled) setDefaultBtns.push(el)
  })
  eq(setDefaultBtns.length, 1, 'AI 配置列表恰有一个「设为默认」按钮（防定位漂移空扫）')
  const sd = setDefaultBtns[0] ?? {}
  /* 审计 P2：只查 v-if 会漏掉 v-show / v-else-if（v-show 同样 display:none）。
     再要求按钮是动作区的直接子元素 —— 外层垫一层 <template v-if> 也会红。 */
  eq(directiveProblems(sd, []).length, 0,
     '★设为默认没有 v-if/v-show/v-else 等条件指令（v-show 也会让这一格塌掉）')
  const sdParents = elementsWithClassToken(tpl, 'mp-cfg-actions')
    .filter((el) => (el.children ?? []).includes(sd))
  eq(sdParents.length, 1,
     '★设为默认是 .mp-cfg-actions 的直接子元素（外层垫 template/v-if 即红）')
  const sdDisabled = ((sd.props ?? []).find((p: any) =>
    p.type === 7 && p.name === 'bind' && p.arg?.content === 'disabled') as any)?.exp?.content ?? ''
  /* 审计 P2：只查两个 token 存在会放过 `is_default || is_enabled`
     （非默认的启用行全部置灰、停用行反而可点）。逐字钉生效表达式，
     等价改写请同步这里。 */
  eq(sdDisabled.replace(/\s+/g, ''), 'row.is_default||!row.is_enabled',
     '★设为默认置灰条件恰为「已是默认 或 已停用」')

  /* 审计 P2：topRuleBody 只读第一条顶层规则，末尾追加同名规则或在 @media
     里覆盖都能把间距改回去而守卫全绿。要求该选择器全文件唯一。 */
  const actsRules = [...rulesOf(theme)].filter((r) => r.sels.includes('.mp-cfg-actions'))
  eq(actsRules.length, 1,
     '★theme.css 里 .mp-cfg-actions 只有一条规则（后置或 @media 内同名规则会静默改回间距）')
  const actsD = declsOf(actsRules[0]?.body ?? '')
  yes(actsD.get('gap') === '8px', `卡片动作区间距只由容器 gap 决定（实得 ${actsD.get('gap')}）`)
  const marginSel = '.mp-cfg-actions .el-button + .el-button'
  const marginRules = [...rulesOf(theme)].filter((r) => r.sels.includes(marginSel))
  eq(marginRules.length, 1, '★相邻按钮 margin 归零规则唯一（后置覆盖即红）')
  eq(declsOf(marginRules[0]?.body ?? '').get('margin-left'),
     '0', '★相邻按钮 margin-left 归零（否则 12px 只加给未被包裹的那几对）')
}

/* ===========================================================================
 * 8b) ★ 项目设置的所有 Tab 同样必须一屏内滚（2026-11-16）
 *
 * 用户实测：「项目配置里的 Advanced / Members / Change History / API Tokens /
 * Data Sources 这几个菜单也有相同问题」。高级设置整页 1214px（1280×800）；
 * 其余四个是表格/卡片列表，行数一多同样把整页撑高；截图反馈表明其它分辨率
 * 下基本信息也会超出。
 *
 * 修法：所有 Tab 共用一套锁定 —— .project-settings 锁 max-height 并把
 * min-height 归零，tabs 与内容区打通成可收缩纵向 flex，由 .el-tabs__content
 * 自身滚动；切换 Tab 时复位 scrollTop（共用滚动容器）。
 * --------------------------------------------------------------------------- */
{
  const raw = read('src/views/ProjectSettingsView.vue')
  const tpl = sfcTemplateAst(raw, 'ProjectSettingsView.vue')
  const script = scriptSetupOf(raw, 'ProjectSettingsView.vue')
  const css = stripCssComments(styleOf(raw, 'ProjectSettingsView.vue'))

  const sections = elementsWithClassToken(tpl, 'project-settings').filter((el) => el.tag === 'section')
  eq(sections.length, 1, '★根卡片只有一个 section（AST 读取，注释/字符串不能冒充）')
  const sec = sections[0] ?? {}
  yes(staticProp(sec, 'class') === 'project-settings set-page',
     '★所有 Tab 共用同一套锁一屏外壳（静态类固定）')
  yes(staticProp(sec, 'ref') === 'rootRef', '★根卡片带 rootRef（供切换 Tab 时复位滚动容器）')
  eq(directiveProblems(sec, []).length, 0,
     '★根节点没有 v-if/v-show/v-else（否则页面可能整体不渲染）')
  yes(!hasDynamicBinding(sec, 'class') && !hasDynamicBinding(sec, 'style') && staticProp(sec, 'style') === null &&
     !(sec.props ?? []).some((p: any) => p.type === 7 && p.name === 'bind' && !p.arg),
     '★根节点没有条件 class / 内联 style / 无参 v-bind（不存在「只锁部分 Tab」的分支）')

  const tabEls = elementsWithClassToken(tpl, 'ps-tabs').filter((el) => el.tag === 'el-tabs')
  eq(tabEls.length, 1, 'el-tabs 带 ps-tabs 类（scoped 才能命中组件根）')
  yes(hasActiveTabResetWatch(script, 'ProjectSettingsView.vue', styleParseErrors),
     '★切换 Tab 时复位共享滚动容器（顶层 watch + rootRef 链，死代码/错误目标不能冒充）')

  eq(topRuleCount(css, '.project-settings'), 1,
     '★根选择器只有一条**顶层**规则（多一条或包进条件 at-rule 都可绕过锁高）')
  const rootBody = topRuleBody(css, '.project-settings')
  const rd = rootBody === null ? null : declsOf(rootBody)
  yes(!!rd && rd.get('max-height') === 'calc(100vh - 52px)' && rd.get('min-height') === '0' &&
     propProblems(rd, ['max-height', 'min-height', 'flex']).length === 0,
     '★根卡片最高一屏且 min-height 归零，没有 min-block-size/height/flex 等越权属性')
  eq(rogueHeightRules(css, ['project-settings', 'set-page'], ['.project-settings']).length, 0,
     '★本地样式没有其它规则改写根节点的高度/溢出/伸缩属性（含 section/#app 非 class 主体）')

  const tabsD = declsOf(topRuleBody(css, '.project-settings .ps-tabs') ?? '')
  yes(tabsD.get('flex') === '1' && tabsD.get('flex-direction') === 'column' &&
     tabsD.get('min-height') === '0' &&
     !tabsD.has('flex-shrink') && !tabsD.has('flex-grow') && !tabsD.has('flex-basis'),
     '★Tab 容器占满卡片剩余高度且可收缩（生效值；不允许再覆盖 flex 长写）')

  const contentSel = '.project-settings :deep(.el-tabs__content)'
  eq(topRuleCount(css, contentSel), 1, '★内容区选择器只有一条顶层规则')
  const cd = declsOf(topRuleBody(css, contentSel) ?? '')
  yes(cd.get('flex') === '1' && cd.get('min-height') === '0' &&
     cd.get('overflow-x') === 'hidden' && cd.get('overflow-y') === 'auto' &&
     propProblems(cd, ['flex', 'min-height', 'overflow-x', 'overflow-y']).length === 0,
     '★Tab 内容区自身滚动（简写/逻辑属性/var 均 fail-closed）')
  eq(contentRogueRules(css, contentSel).length, 0,
     '★没有等价选择器（如 :deep(.el-tabs > .el-tabs__content)）改写内容区高度/溢出')
}

/* 解析器报错必须 fail-closed：解析失败时 styleOf 返回空串，
   所有「本地样式没有违规」都会变成空集合上的永真（2026-11-03 审计）。
   这里把 SFC/HTML/TS 的解析错误集中成一条断言，任何一处失败都红。 */
eq(styleParseErrors.length, 0,
   `★ .vue/index.html/脚本解析零错误（${styleParseErrors.join(' / ') || '无'}）`)

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails > 0) {
  console.log('有断言失败')
  process.exit(1)
}
console.log('全部通过')
