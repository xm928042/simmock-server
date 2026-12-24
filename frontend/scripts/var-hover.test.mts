/**
 * `${…}` 悬浮定位的纯逻辑守卫（utils/varHover.ts）。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/var-hover.test.mts
 * 预期末行「N 条断言全部通过」，退出码 0。
 *
 * 为什么单开：
 *   - `spanAtOffset` 是 plain 悬浮「鼠标落在哪个变量上」的唯一判据。它必须复用
 *     `utils/varTokens.ts` 的 `scanVarSpans`（引擎同口径的词法），不能自己写第二份
 *     `${` 配对扫描 —— 本项目已多次栽在「手写第二份词法器」上。这里钉边界
 *     （起始字符算命中、闭合花括号算命中、`$${` 是转义字面量、未闭合仍返回 span）。
 *   - `charOffsetAt` 依赖 canvas/DOM，node 里跑不了真测量；但它的**可靠性前提**
 *     必须在源码里钉住：字体取 computed `font`、扣 padding/border、加
 *     scrollLeft/scrollTop、读 letterSpacing，测不准时返回 null 而不是猜一个错值。
 *   - `placeHoverCard` 是固定定位浮层的视口夹逼，两个组件共用（不许各写一份）。
 */
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { dirname, join } from 'node:path'
import {
  spanAtOffset,
  charOffsetAt,
  placeHoverCard,
} from '../src/utils/varHover.ts'

const here = dirname(fileURLToPath(import.meta.url))
const read = (...p: string[]) => readFileSync(join(here, '..', ...p), 'utf8')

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

// ---- 1) spanAtOffset：命中区间与边界 ----
{
  const text = 'a ${vars.global.uid} b'
  // 开区间是 2（$）、闭括号在 19（}）；end = 20
  eq(spanAtOffset(text, 2)?.inner, 'vars.global.uid', '起始 `$` 字符命中（含左边界）')
  eq(spanAtOffset(text, 10)?.inner, 'vars.global.uid', '表达式内部命中')
  eq(spanAtOffset(text, 19)?.inner, 'vars.global.uid', '闭括号 `}` 字符命中（end - 1）')
  eq(spanAtOffset(text, 1), null, '变量前一个字符不命中')
  eq(spanAtOffset(text, 20), null, 'end（`}` 之后）不命中')
  eq(spanAtOffset(text, -1), null, '负偏移不命中')
  eq(spanAtOffset(text, 999), null, '超出文本长度不命中')
  eq(spanAtOffset('', 0), null, '空串不命中')
}

// ---- 2) 多个变量：取覆盖该偏移的那一个 ----
{
  const text = '${a} x ${b}'
  eq(spanAtOffset(text, 1)?.inner, 'a', '第一个变量')
  eq(spanAtOffset(text, 3)?.inner, 'a', '第一个变量的 `}`')
  eq(spanAtOffset(text, 7)?.inner, 'b', '第二个变量')
  eq(spanAtOffset(text, 5), null, '两个变量之间的普通文本不命中')
}

// ---- 3) 与 scanVarSpans 同口径：转义 / 嵌套 / 引号 / 未闭合 ----
{
  eq(spanAtOffset('$${vars.global.x}', 3), null, '$${ 是转义字面量，不产出可 hover 的变量')
  const nested = '${json_parse({"a": 1})}'
  eq(spanAtOffset(nested, 6)?.inner, 'json_parse({"a": 1})', '嵌套花括号整体是一个变量')
  const quoted = '${fn("}")}'
  eq(spanAtOffset(quoted, 4)?.closed, true, '引号里的 } 不提前闭合')
  const unclosed = 'x ${vars.global.'
  eq(spanAtOffset(unclosed, 5)?.closed, false, '未闭合仍返回 span（closed=false，由调用方决定不预览）')
  eq(spanAtOffset(unclosed, 3)?.inner, 'vars.global.', '未闭合 span 的 inner 到串尾')
}

// ---- 4) placeHoverCard：固定定位浮层不跑出视口 ----
{
  eq(placeHoverCard(100, 100, 1200, 800), { left: 112, top: 116 }, '常规位置在鼠标右下方')
  eq(placeHoverCard(1100, 100, 1200, 800), { left: 852, top: 116 }, '右边缘向左夹逼（1200-8-340）')
  eq(placeHoverCard(-100, 100, 1200, 800), { left: 8, top: 116 }, '左边缘留 8px')
  eq(placeHoverCard(100, 790, 1200, 800), { left: 112, top: 730 }, '下边缘翻到鼠标上方（790-48-12）')
  eq(placeHoverCard(100, -50, 1200, 800), { left: 112, top: 8 }, '顶部留 8px')
}

// ---- 5) 源码前提：charOffsetAt 的测量口径与「测不准就隐藏」 ----
{
  const src = read('src', 'utils', 'varHover.ts')
  eq(/getComputedStyle\(el\)/.test(src), true, '字体/间距取自 getComputedStyle(el)')
  eq(/style\.font/.test(src), true, 'canvas 字体取 computed font 简写')
  eq(/letterSpacing/.test(src), true, '计数 letterSpacing（canvas measureText 不含它）')
  eq(/paddingLeft/.test(src) && /paddingTop/.test(src), true, '扣掉 padding')
  eq(/borderLeftWidth/.test(src) && /borderTopWidth/.test(src), true, '扣掉 border')
  eq(/scrollLeft/.test(src), true, '输入框横向滚动计入 scrollLeft')
  eq(/scrollTop/.test(src), true, 'textarea 纵向滚动计入 scrollTop')
  eq(/measureText\(/.test(src), true, '逐字符宽度用 canvas measureText')
  eq(/scanVarSpans/.test(src), true, 'spanAtOffset 复用 utils/varTokens.scanVarSpans（不写第二份词法）')
  // charOffsetAt 在 node 下没有 document，必须安全返回 null 而不是抛
  eq(charOffsetAt(null as never, { clientX: 0, clientY: 0 }), null, '无元素时返回 null（node 环境安全）')
}

// ---- 5b) charOffsetAt 的行为断言：构造「不可测」场景，必须返回 null ----
// 2026-11-13 评审 I-2：原来的 `/return null/` 是近似永真式（文件里任意一处即可满足），
// 不能证明这些分支真的隐藏浮层。这里用最小 DOM 桩（fake input/textarea + canvas +
// getComputedStyle）逐条跑真实分支：line-height normal / 软换行 / tab / 坐标越界。
{
  const g = globalThis as any
  const saved = {
    window: g.window,
    document: g.document,
    HTMLInputElement: g.HTMLInputElement,
    HTMLTextAreaElement: g.HTMLTextAreaElement,
  }
  class FakeInput {
    value = ''
    clientWidth = 100
    clientHeight = 20
    scrollLeft = 0
    scrollTop = 0
    /** 内容总高：默认等于可视高（无滚动）；textarea 用例可覆写成更大的值。 */
    scrollHeight = this.clientHeight
    __style: Record<string, string> = {}
    getBoundingClientRect() { return { left: 0, top: 0, width: this.clientWidth, height: this.clientHeight } }
  }
  // 注意声明顺序：子类字段初始化在父类之后按序执行，scrollHeight 在这里重算，
  // 否则会继承父类算出的 20（与 clientHeight=60 不一致，等于凭空造出一个负滚动量）。
  class FakeTextArea extends FakeInput {
    clientHeight = 60
    scrollHeight = this.clientHeight
  }
  const style = (over: Record<string, string> = {}) => ({
    font: '12px sans-serif',
    fontStyle: 'normal',
    fontWeight: '400',
    fontSize: '12px',
    fontFamily: 'sans-serif',
    paddingLeft: '0px',
    paddingRight: '0px',
    paddingTop: '0px',
    paddingBottom: '0px',
    borderLeftWidth: '0px',
    borderTopWidth: '0px',
    letterSpacing: 'normal',
    lineHeight: '20px',
    ...over,
  })
  const ctx = { font: '', measureText: (s: string) => ({ width: s.length * 10 }) }
  g.HTMLInputElement = FakeInput
  g.HTMLTextAreaElement = FakeTextArea
  g.document = { createElement: () => ({ getContext: () => ctx }) }
  g.window = { getComputedStyle: (el: any) => el.__style }
  try {
    const input = new FakeInput() as any
    input.value = 'abc'
    input.__style = style()
    eq(charOffsetAt(input, { clientX: 15, clientY: 5 }), 1, '单行输入：每字 10px，x=15 → 第 2 个字符')
    eq(charOffsetAt(input, { clientX: 5, clientY: 25 }), null, '单行输入：y 超出内容盒 → null（不猜）')

    const area = new FakeTextArea() as any
    area.value = 'abcdef'
    area.__style = style({ lineHeight: 'normal' })
    eq(charOffsetAt(area, { clientX: 5, clientY: 5 }), null, 'textarea line-height: normal → null')

    area.__style = style()
    eq(charOffsetAt(area, { clientX: 15, clientY: 5 }), 1, 'textarea 无折行：x=15 → 第 1 行第 2 个字符')
    area.value = 'ab\ncd'
    eq(charOffsetAt(area, { clientX: 5, clientY: 25 }), 3, 'textarea 第二行：行首偏移 3 + 第 1 个字符')

    // 滚动后的纵向判据（Task 13）：y 是内容坐标（含 scrollTop），上界必须是
    // 内容总高 scrollHeight 而不是可视高 clientHeight —— 旧判据会把滚动后
    // 可视区内的每个点都判成越界，悬浮预览在滚动 textarea 上全失效。
    const scrolled = new FakeTextArea() as any
    scrolled.value = 'ab\ncd\nef\ngh\nij\nkl\nmn\nop\nqr\nst' // 10 行，每行 2 字符
    scrolled.scrollHeight = 200
    scrolled.scrollTop = 100
    scrolled.__style = style()
    // clientY=25 → y=125 → visualRow=6 → 第 7 行「mn」，行首偏移 6*3=18
    eq(charOffsetAt(scrolled, { clientX: 5, clientY: 25 }), 18, 'textarea scrollTop=100：内容坐标 y=125 → 第 7 行行首 18（修复前恒 null）')
    // 双向：放宽上界不等于永真 —— 超出内容总高仍必须 null。
    scrolled.scrollTop = 200
    eq(charOffsetAt(scrolled, { clientX: 5, clientY: 45 }), null, 'textarea scrollTop=200：y=245 > 内容总高 200 → null（放宽后仍有上界）')
    // 防回退：无滚动时第二行命中偏移 3（上面的既有断言）保持绿，见下一条。
    scrolled.scrollTop = 0
    scrolled.value = 'ab\ncd'
    eq(charOffsetAt(scrolled, { clientX: 5, clientY: 25 }), 3, 'textarea 无滚动（scrollHeight=clientHeight）：第二行偏移 3 不回退')

    area.value = 'abcdef'
    area.clientWidth = 35 // contentW=35；60px 宽 → 2 行（模拟软换行）
    eq(charOffsetAt(area, { clientX: 5, clientY: 5 }), null, '软换行（按词边界折行）→ null')

    area.clientWidth = 100
    area.value = 'a\tb'
    eq(charOffsetAt(area, { clientX: 5, clientY: 5 }), null, '含 tab（宽度不可信）→ null')

    area.value = 'ab'
    eq(charOffsetAt(area, { clientX: 5, clientY: 5 }), 0, '正常文本仍可测量（防前面几条靠全局失败混过）')
  } finally {
    g.window = saved.window
    g.document = saved.document
    g.HTMLInputElement = saved.HTMLInputElement
    g.HTMLTextAreaElement = saved.HTMLTextAreaElement
  }
}

// ---- 5c) 静态接线：VarInput 的 plain 分支必须给 el-input 挂 ref="inputRef" 且 plainInputEl 读取 inputRef.value?.input ----
// 缺 ref 或属性路径错位时 `plainInputEl()` 恒为 null，所有 plain 面（匹配条件值 /
// 响应头 / KV 编辑器 / 数据银行弹窗）的联想与悬浮预览都会静默全失效且不报错。
{
  const vue = read('src', 'components', 'workbench', 'VarInput.vue')
  const start = vue.indexOf('<el-input')
  const end = start >= 0 ? vue.indexOf('/>', start) : -1
  const tag = start >= 0 && end > start ? vue.slice(start, end + 2) : ''
  eq(tag.length > 0, true, '前置：取到 VarInput.vue 的 <el-input …/> 标签体')
  eq(tag.includes('ref="inputRef"'), true, '★ el-input 绑定 ref="inputRef"（plainInputEl 的唯一前提）')
  eq(tag.includes('class="var-input-plain"'), true, '★ el-input 保留 class="var-input-plain"（错误红框全局选择器依赖）')
  const fnStart = vue.indexOf('function plainInputEl()')
  const fnEnd = fnStart >= 0 ? vue.indexOf('}', fnStart) : -1
  const fnBody = fnStart >= 0 && fnEnd > fnStart ? vue.slice(fnStart, fnEnd + 1) : ''
  eq(fnBody.includes('inputRef.value?.input'), true, '★ plainInputEl() 读取 inputRef.value?.input')
}

// ---- 6) 共享预览入口：缓存键的**返回串**含 apiId，而不只是签名 ----
// 2026-11-13 评审 I-2（M6）：原来切到签名，删返回串里的 `(apiId ?? '-')` 仍绿。
// 现在从 `return inner +` 起切，逐段钉住拼接结果。
{
  const preview = read('src', 'api', 'varPreview.ts')
  const retStart = preview.indexOf('return inner +')
  const retEnd = preview.indexOf('\n}', retStart)
  const ret = retStart >= 0 ? preview.slice(retStart, retEnd) : ''
  eq(ret.length > 0, true, '前置：取到 hoverCacheKey 的返回串实现')
  eq(/'\|' \+ \(interfaceVars \|\| \[\]\)\.join\(','\)/.test(ret), true, '返回串含 interfaceVars 分段')
  eq(/'\|' \+ \(projectId \?\? '-'\)/.test(ret), true, '★ 返回串含 projectId 分段（换项目不能命中旧项目变量）')
  eq(/'\|' \+ \(apiId \?\? '-'\)/.test(ret), true, '★ 返回串含 apiId 分段（换接口不能命中旧接口级持久值）')
  eq(/ctxHash/.test(ret), true, '返回串含 ctx 哈希')
  const tryCall = preview.slice(preview.indexOf('tryExpression({'), preview.indexOf('})', preview.indexOf('tryExpression({')))
  eq(/projectId/.test(tryCall), true, '★ previewEntry 把 projectId 喂给 tryExpression')
  eq(/apiId/.test(tryCall), true, '★ previewEntry 把 apiId 喂给 tryExpression')
}

if (fails) {
  console.error(`\nvar-hover 守卫失败：${fails} 条`)
  process.exit(1)
}
console.log(`全部通过（var-hover：${pass} 条断言）`)
