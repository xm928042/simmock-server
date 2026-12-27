// captureTargets：拖选目标判定 + 整段正文求值 + 「应用」测试闸（规格 §5.1/§5.2/§5.4）
//
// 这三条都是**纯函数**：组件只做编排，判定与求值全在这里，所以
// 「只填正则」这条新路的每一条分支都能在 node 上钉住（CI 挂不了真组件，
// 见规格 §9 第 ④ 条 —— 组件层另有一道 vite SSR 的真组件差分测试）。
import { readFileSync } from 'node:fs'

import {
  dragTarget, canonicalTextFromSource, matchDocument, applyGateOpen, ruleTestNote,
  testNoteStale, literalInPattern, crossLineRefusal,
  type DragTargetKind,
} from '../src/utils/captureTargets.ts'
import { synthRegexFromSelection } from '../src/utils/pickRule.ts'

let fails = 0
let checks = 0
function ok(label: string) { checks++; console.log(`✓ ${label}`) }
function bad(label: string, detail = '') { checks++; fails++; console.error(`✗ ${label}${detail ? `\n    ${detail}` : ''}`) }
function eq(actual: unknown, expected: unknown, label: string) {
  const a = JSON.stringify(actual), e = JSON.stringify(expected)
  if (a !== e) bad(label, `实际 ${a}\n    期望 ${e}`)
  else ok(label)
}
/** 只要「非空」就算过的断言（文案类：内容逐字会变，要的是「有话说」） */
function ok2true(v: unknown, label: string) {
  if (v) ok(label)
  else bad(label, '拿到的是假值')
}
function kindOf(r: Parameters<typeof dragTarget>[0], opts?: Parameters<typeof dragTarget>[1]): DragTargetKind {
  return dragTarget(r, opts).kind
}

// ============================================================================
// dragTarget：框选范围由「本行有没有 path」决定（规格 §5.1）
//
//   有 path            → 正则跑在**那个值**上 → 只能框在值内（既有约束，一个字不改）
//   无 path、有 regex  → 正则跑在**整段 T** 上 → 任意范围（含跨行）
//   两者都空           → 还不构成「只填正则的行」→ 沿用既有值内推导
// ============================================================================
eq(kindOf({ path: '$.rows[0].token', regex: '' }), 'value', '有 path → 目标是对值，范围限值内')
eq(kindOf({ path: '', regex: 'x' }), 'document', '无 path 有 regex → 目标是整段 T，范围不限')
eq(kindOf({ path: '', regex: '' }), 'none', '两者都空 → 不是只填正则的行')
// 空白串与 null 都算「没填」（后端判据是 strip() 后非空，前端必须同口径，
// 否则界面上看着像只填正则、落库却是带空 path 的规则）
eq(kindOf({ path: '   ', regex: 'x' }), 'document', 'path 是空白串 → 仍算无 path')
eq(kindOf({ path: null, regex: 'x' }), 'document', 'path 是 null（后端只填正则的存量形态）→ 算无 path')
eq(kindOf({ path: undefined, regex: undefined }), 'none', '两个字段都没有 → none')
eq(kindOf(null), 'none', 'null 规则 → none（不炸）')
eq(kindOf(undefined), 'none', 'undefined 规则 → none（不炸）')
// 有 path 时 regex 有没有都不影响目标 —— path 才是决定性的那个
eq(kindOf({ path: '$.a', regex: 'Bearer\\s+(\\S+)' }), 'value', 'path + 正则（有值的既有模式）→ 仍是 value')
eq(kindOf({ path: '$.body', regex: '' }), 'value', 'path=$.body（纯文本虚拟叶子）→ value')
// 点过「＋正则」= 这一行被声明成「只填正则的行」：空 path + 正则框已露出
eq(kindOf({ path: '', regex: '' }, { regexRevealed: true }), 'document',
   '空 path + 正则框已露出 → document（意图在行里看得见，规格 §5.1）')
eq(kindOf({ path: '$.a' }, { regexRevealed: true }), 'value', '有 path 时点开正则框不改变目标')
// 返回值就是 {kind} 这一个键（判据写死在一处，别在调用方各判各的）
eq(Object.keys(dragTarget({ path: '', regex: 'x' })).sort(), ['kind'], '返回值只有 kind 一个键')

// ============================================================================
// canonicalTextFromSource：预览那段文字的零缩进规范文本 T（规格 §3.1）
//
// 界面上给的是 2 空格缩进的 JSON（stepTestFormat.buildStepTestResult），
// 而正则将来跑的是零缩进的 T —— 直接拿缩进版去校验会**假阴性**
// （跨行选区在缩进版上必然匹配不上）。JSON.stringify(v, null, 0) 的版式
// 逐字等于后端 canonical_text（每项一行、`": "`、行尾 `,`、无前导缩进、
// 空容器写作 {} / []），数字与字符串转义由 JS 自己保证。
// ============================================================================
{
  const doc = { rows: [{ user_id: 19 }], meta: {}, arr: [], row_count: 1 }
  const T = canonicalTextFromSource(JSON.stringify(doc, null, 2))
  eq(T, '{\n"rows": [\n{\n"user_id": 19\n}\n],\n"meta": {},\n"arr": [],\n"row_count": 1\n}',
     '2 空格缩进版 → 零缩进规范文本 T')
  eq(canonicalTextFromSource(JSON.stringify(doc, null, 0)), T, '零缩进输入是 T 的不动点（幂等）')
  eq(canonicalTextFromSource('{\n"a": 1\n}\n'), '{\n"a": 1\n}', '输入本来就带尾换行 → T 不带')
  // 数字必须是 JS 的 String(v) 语义（后端为此专门实现了 ECMA-262 格式化）
  eq(canonicalTextFromSource('{"a":1.0,"b":-0.0,"c":1e-7,"d":1e16,"e":1e-5}'),
     '{\n"a": 1,\n"b": 0,\n"c": 1e-7,\n"d": 10000000000000000,\n"e": 0.00001\n}',
     '6 类数字分歧里前端这一侧逐字对齐 JS（1.0→1 / -0.0→0 / 1e-7 / 1e16 / 1e-5）')
  // 非 JSON（纯文本正文 / 退化 pre）→ null：宁可不给，也不给一个对不上的 T
  eq(canonicalTextFromSource('Bearer eyJabc'), null, '非 JSON 正文 → null（不给推导入口）')
  eq(canonicalTextFromSource('{not json'), null, '非法 JSON → null')
  eq(canonicalTextFromSource(''), null, '空正文 → null')
  eq(canonicalTextFromSource('   '), null, '纯空白 → null')
  // 非 ASCII 不转义（与后端 ensure_ascii=False 一致）
  eq(canonicalTextFromSource('{"k":"中文🙂"}'), '{\n"k": "中文🙂"\n}', '中文/emoji 不转义')
  // 非有限值：树与后端都刻意渲染 `1e400`（规格 §9 第 ① 条），前端必须同口径 ——
  // 渲染成 `null` 会让含它的选区在 T 上匹配不上，明明是同一段文字
  eq(canonicalTextFromSource('{"a":1e400,"b":-1e400}'), '{\n"a": 1e400,\n"b": -1e400\n}',
     '非有限值渲染成 1e400（与树、后端逐字一致，不是 null）')
  eq(canonicalTextFromSource('{"a":1e400}').includes('1e400'), true, '含非有限值的选区仍是 T 的子串')
}

// ============================================================================
// matchDocument：只填正则 → 在 T 上 finditer 全取（与后端 apply_capture_regex_document 同语义）
// ============================================================================
{
  const T = '{\n"rows": [\n{\n"username": "viewer1"\n},\n{\n"username": "viewer2"\n}\n],\n"row_count": 2\n}'
  const r = synthRegexFromSelection('"username": "viewer1"')
  const hit = matchDocument(T, r.regex)
  eq(hit.ok, true, '锚键正则在 T 上求值成功')
  eq(hit.ok && hit.values, ['viewer1', 'viewer2'], '多命中 → 全取（列表语义，与后端一致）')
  // 0 命中：不是错误，是「这条正则抓不到东西」
  const zero = matchDocument(T, '"nope"\\s*:\\s*"([^"]*)"')
  eq(zero.ok && zero.values, [], '0 命中 → 空数组（ok 仍为 true，后端也是 0 命中不是报错）')
  // 无捕获组 → 取整个匹配（后端 m.group(1) if groups else group(0)）
  const noGroup = matchDocument('{\n"a": 1\n}', '1')
  eq(noGroup.ok && noGroup.values, ['1'], '无捕获组 → 取 group(0)')
  // 语法错：给中文话术，绝不把 JS 引擎原文抛给界面
  const bad1 = matchDocument(T, '([未闭合')
  eq(bad1.ok, false, '语法错 → ok=false')
  eq(bad1.ok === false && /正则/.test(bad1.reason), true, '语法错文案点名「正则」')
  eq(bad1.ok === false && /括号|量词/.test(bad1.reason), true, '语法错文案给可执行的下一步')
  eq(bad1.ok === false && /SyntaxError|Invalid regular expression/.test(bad1.reason), false,
     '文案里不出现引擎原文 / 英文异常类名（规格 §11）')
  // 空模式 / 空文本：不炸，且语义说清
  eq(matchDocument(T, '').ok, false, '空模式 → ok=false（而不是匹配一切的 ()）')
  eq(matchDocument('', '1').ok && matchDocument('', '1').values, [], '空文本 → 0 命中')
  // 跨行选区合成出的字面量必须能在 T 上命中（整条链的闭环）
  const sel = '"row_count": 2'
  eq(matchDocument(T, synthRegexFromSelection(sel).regex).ok
     && matchDocument(T, synthRegexFromSelection(sel).regex).values, ['2'], '单行键值选区 → 命中 1 个')
  const T2 = '{\n"a": 1,\n"b": 2\n}'
  eq(matchDocument(T2, synthRegexFromSelection('"a": 1,\n"b": 2').regex).ok
     && matchDocument(T2, synthRegexFromSelection('"a": 1,\n"b": 2').regex).values, ['"a": 1,\n"b": 2'],
     '跨行选区 → 在 T 上命中整段（零缩进恒等映射的收益）')
  // 缩进版上匹配不上 → 这正是必须先归一到 T 的原因
  eq(matchDocument(JSON.stringify(JSON.parse(T2), null, 2), synthRegexFromSelection('"a": 1,\n"b": 2').regex).values, [],
     '缩进版上跨行选区零命中（所以测试必须跑在 T 上，不是界面上那段缩进文本）')
}

// ============================================================================
// applyGateOpen：「应用」在测试跑过之前禁用（规格 §5.4，不可绕过的闸）
// ============================================================================
eq(applyGateOpen({ tested: false, ok: false }), false, '没测过 → 不许应用')
eq(applyGateOpen({ tested: false, ok: true }), false, '没测过就算 ok=true 也不许应用（ok 不能顶替 tested）')
eq(applyGateOpen({ tested: true, ok: false }), false, '测过但没命中 → 不许应用')
eq(applyGateOpen({ tested: true, ok: true }), true, '测过且命中 → 放行')
// 判据必须**同时**看两个字段：任一被去掉都放行 = 闸门失效
{
  const g = { tested: true, ok: true }
  eq(applyGateOpen(g), applyGateOpen({ tested: true, ok: true }), '判据可复算（纯函数）')
  eq(Object.keys(g).sort(), ['ok', 'tested'], '闸门状态就两个字段，别加第三个来稀释判据')
}

// ============================================================================
// ruleTestNote：测试结论 → note 条的呈现（2026-09-30 修缺陷 2）
//
// 缺陷本体：`onTestRule` 的**只填正则**分支把「0 命中」的 message 塞进 `error`
// ⇒ 界面显示**红色「求值失败」**；而**有 path** 分支的 0 命中 `error` 是空串
// ⇒ 显示**灰色「无命中」**。同一件事实、两种颜色，用户会以为只填正则这条路坏了。
//
// 最强的一条判据不是「每种情况各返回什么」，而是**两种模式的 0 命中必须同色** —
// 那正是缺陷本身。下面第一组就是这么写的。
// ============================================================================
{
  // ---- 判据本体：0 命中在两种模式下必须落到**同一条**中性分支 ----
  // 文案存在局部变量里而不是从返回值上取 —— `RuleTestNote` **没有** `message`
  // 字段（它只带 error/hint/values），从返回值上取会取到 undefined。
  const DOC_ZERO_MSG = '在这段正文上零命中（0 个）；换个框选范围或手写正则'
  const VAL_ZERO_MSG = '零命中（0 个）；换个框选范围或手写正则'
  const docZero = ruleTestNote({ ok: false, hits: 0, zeroHit: true, message: DOC_ZERO_MSG })
  const valZero = ruleTestNote({ ok: false, hits: 0, zeroHit: true, message: VAL_ZERO_MSG })
  eq(docZero.error === '', true, '只填正则·0 命中 → 不是 error（修前是，于是显示红「求值失败」）')
  eq(valZero.error === '', true, '有 path·0 命中 → 不是 error')
  eq(docZero.error, valZero.error, '★ 两种模式的 0 命中 error 同为「空」（缺陷 2 的本体）')
  eq(docZero.values, [], '0 命中 → values 为空数组（模板据此走灰色「无命中」）')
  eq(valZero.values, [], '有 path 的 0 命中 → values 同样为空数组')
  // 出路说明不能跟着 0 命中一起丢：丢掉的话用户只剩一个没有下文的灰标签
  eq(/换个框选范围|手写正则/.test(docZero.hint), true, '0 命中 → hint 保留出路说明')
  eq(docZero.hint, DOC_ZERO_MSG, '0 命中的 hint 就是那句 message（一句话不写两遍）')
  eq(valZero.hint, VAL_ZERO_MSG, '有 path 的 0 命中同样给 hint（两模式同口径）')
  // 0 命中**不能**变成 ok：应用闸必须继续关着（规则落库后每次捕获都是 null）
  eq(docZero.values.length > 0, false, '0 命中不给值（应用闸仍关着）')

  // ---- 真故障仍必须是红色：这条不许被「统一口径」顺手一起变灰 ----
  for (const [name, r] of [
    ['正则语法错', { ok: false, hits: 0, message: '这条推导出来的正则语法不对，请检查括号、方括号、量词与分组名' }],
    ['正文截断', { ok: false, hits: 0, message: '正文已截断（预览只有前 200KB），在截断视图上求值给出的命中数不可信；请调小行数上限或改写正则' }],
    ['非 JSON', { ok: false, hits: 0, message: '这段正文不是 JSON，只填正则的规则跑在规范 JSON 正文上；请改用 JSONPath' }],
    ['空正则', { ok: false, hits: 0, message: '这条推导出来的正则是空的，没法用' }],
  ] as const) {
    const n = ruleTestNote(r)
    eq(n.error, r.message, `${name} → 红色「求值失败」+ 原 message（不是故障就不该变灰）`)
    eq(n.hint, '', `${name} → 不给 hint（那是 0 命中专用的出路说明）`)
    eq(n.values, [], `${name} → values 为空`)
  }
  // **不带 zeroHit 标记**的一律算故障：判据必须落在这个显式标记上，
  // 不能靠「有没有 values 数组」这种能从别处漏出来的形状差别
  eq(ruleTestNote({ ok: false, hits: 0, values: [], message: '零命中' }).error, '零命中',
     '没标 zeroHit 的 0 命中形状 → 按故障处理（缺省即故障，宁可严格）')

  // ---- 命中：三档（1 个 / 多个）都不该出现 error 或 hint ----
  {
    const one = ruleTestNote({ ok: true, hits: 1, message: '命中 1 个', values: ['a'] })
    eq([one.error, one.hint, one.values], ['', '', ['a']], '命中 1 个 → 无 error 无 hint，值原样')
    const many = ruleTestNote({ ok: true, hits: 3, message: '命中 3 个', values: ['a', 'b', 'c'] })
    eq([many.error, many.hint, many.values], ['', '', ['a', 'b', 'c']], '命中多个 → 同上')
    // 命中但没带 values（宿主省略了）→ 空数组而不是崩
    eq(ruleTestNote({ ok: true, hits: 1, message: '命中 1 个' }).values, [], '命中但不带 values → 空数组（不抛）')
  }
  // ---- message 为空的故障也有话可说，不能给用户一个空红框 ----
  eq(ruleTestNote({ ok: false, hits: 0 }).error, '求值失败', '故障且 message 为空 → 兜底「求值失败」而不是空红框')
  // ---- 0 命中且 message 为空：仍走灰色（zeroHit 优先于 message 有无）----
  {
    const n = ruleTestNote({ ok: false, hits: 0, zeroHit: true })
    eq(n.error, '', 'zeroHit 且 message 为空 → 仍是灰色（不因缺文案翻成红色）')
  }
}

// ============================================================================
// 接线护栏（**源码级**）：证明组件真的调了 ruleTestNote（否则上面全是死代码断言）
// 纯函数断言钉不住「有人调用」—— 与本文件下方那组同一处置，理由见那里的注释。
// ============================================================================
{
  const read = (rel: string) => readFileSync(new URL(`../${rel}`, import.meta.url), 'utf8')
  const dlg = read('src/components/workbench/BankOpDialog.vue')
  const body = (src: string, from: string, to?: string) => {
    const i = src.indexOf(from)
    if (i < 0) return ''
    const j = to ? src.indexOf(to, i) : -1
    return src.slice(i, j < 0 ? undefined : j)
  }
  const onTest = body(dlg, 'async function onTestRule', 'function hideTest')
  const has = (hay: string, needle: string, label: string) => {
    if (hay.includes(needle)) ok(label)
    else bad(label, `源码里找不到：${JSON.stringify(needle)}`)
  }
  // 两条分支都走 ruleTestNote：任何一条绕过它，0 命中的颜色就又不一致了
  eq((onTest.match(/ruleTestNote\(/g) ?? []).length, 2,
     'onTestRule 的两条分支（只填正则 / 有 path）都调 ruleTestNote')
  has(onTest, 'zeroHit:', 'onTestRule 显式标 zeroHit（0 命中不是故障）')
  // 修前那行是 `error: out.ok ? \'\' : out.message` —— 它把 0 命中塞进 error
  const stillOld = onTest.includes("error: out.ok ? '' : out.message")
  if (stillOld) bad('onTestRule 仍把 0 命中的 message 塞进 error（修前那行回来了）')
  else ok('修前那行 `error: out.ok ? ... : out.message` 已不在（0 命中不再进 error）')
  // evaluateOnDocument 的 0 命中分支必须带 zeroHit
  has(body(dlg, 'function evaluateOnDocument', 'async function testDerived'), 'zeroHit: true',
     'evaluateOnDocument 的 0 命中分支标了 zeroHit')
  // 模板：hint 用中性样式而不是红框
  has(body(dlg, 'v-else-if="testState[r.uid]!.hint"'), 'cc-dim op-var-test-hint',
     '模板把 0 命中的出路说明渲染成灰色（cc-dim），不是红框（el-alert type=error）')
  // ---- 存量形态不许被顺手改掉：只读/加载中/异常三条老分支仍照旧 ----
  // 只读短路在 `testDerived` 里（不是 `onTestRule`）—— 判据得落在对的函数体上，
  // 否则这条断言会因为找错地方而恒红，把真的回归淹没掉
  has(body(dlg, 'async function testDerived', 'async function onTestRule'), "t('bankOp.testTipReadonly')",
     '只读模式的短路仍在（testDerived 里）')
  has(onTest, "values: [], error: errText(e, t('bankOp.evalFailed'))", 'catch 分支仍是红色 error（真故障）')
  has(onTest, 'loading: true, shown: true, path, regex', '加载态仍只置 loading，不预判 error')
}

// ============================================================================
// 接线护栏（**源码级**，不是行为测试 —— 说清它是什么、能钉什么、不能钉什么）
//
// 为什么需要：仓里没有 jsdom（规格 §9 第 ④ 条），组件里那三处「闸」既不在纯函数里、
// 也不在可渲染的模板片段里。删掉其中任何一处，纯函数断言照样全绿 —— 上一轮的
// `applyGateOpen` 变异只证明了**判据**被钉住了，没证明**有人调用它**。
// 这一组钉的就是「有人调用」：三道闸各一处，全删全红。
// 它**不能**证明行为正确（那要真浏览器），所以不放进「行为断言」的计数里，
// 浏览器那一半由 5173 上的实测补上。
// ============================================================================
{
  const read = (rel: string) => readFileSync(new URL(`../${rel}`, import.meta.url), 'utf8')
  const pbb = read('src/components/common/PickableBodyBox.vue')
  const dlg = read('src/components/workbench/BankOpDialog.vue')
  const has = (hay: string, needle: string, label: string) => {
    if (hay.includes(needle)) ok(label)
    else bad(label, `源码里找不到：${JSON.stringify(needle)}`)
  }
  const lacks = (hay: string, needle: string, label: string) => {
    if (!hay.includes(needle)) ok(label)
    else bad(label, `源码里仍然有：${JSON.stringify(needle)}`)
  }
  // applyPending / deriveDocumentSelection 两个函数体单独切出来，避免「别处也有」
  // 造成的假绿
  const body = (src: string, from: string, to?: string) => {
    const i = src.indexOf(from)
    if (i < 0) return ''
    const j = to ? src.indexOf(to, i) : -1
    return src.slice(i, j < 0 ? undefined : j)
  }

  // ① 按钮：应用必须绑 :disabled="!applyOpen"，且 applyOpen 走纯函数
  has(pbb, ':disabled="!applyOpen"', '① 「应用」按钮绑 :disabled="!applyOpen"')
  has(pbb, 'applyGateOpen(pending.value?.gate', '① applyOpen 由 captureTargets.applyGateOpen 算出（不是模板上现写的 &&）')
  // ② emit 之前再判一次（值真正写进 capture_rules 之前的最后一道）
  has(body(pbb, 'function applyPending'), 'applyGateOpen(p.gate)',
    '② applyPending 里再判一次 applyGateOpen（disabled 之外的兜底）')
  has(body(pbb, 'function applyPending'), 'testedHits: p.testedHits',
    '② applyPending 发出去的是带 testedHits 的 detail（落库那一步要判命中数）')
  // ③ 宿主侧：applyPick 判 scope + 判 testedHits
  has(body(dlg, 'function applyPick'), "scope === 'document'",
    "③ 宿主的 applyPick 判 scope==='document'（不判 path 空不空：text 叶子恒为 $.body）")
  has(body(dlg, 'function applyPick'), 'applyGateOpen(', '③ 宿主的 applyPick 也用 applyGateOpen + testedHits 再判一次')
  has(body(dlg, 'function applyPick'), 'row.path = \'\'', '③ 只填正则回填时 path 保持空（否则正则作用对象整个换掉）')
  // ④ 截断闸在 document 分支里同样生效（规格 §3.5）
  const docBranch = body(pbb, 'function deriveDocumentSelection', 'function onOver')
  has(docBranch, 'effectiveTruncated.value', '④ 只填正则的推导分支里先判截断（正文被切过一律不给推导）')
  has(docBranch, 'T.includes(sel)', '④ 只填正则的推导分支要求选区是 T 的子串（恒等映射，不是坐标换算）')
  has(docBranch, 'canonicalTextFromSource(props.text)', '④ 推导基准是预览那段 T，不是界面上那段缩进文本')
  // 推导失败必须**看得见**（静默是最糟的失败形态）
  has(body(pbb, 'const hintText'), 'if (deriveFail.value) return deriveFail.value',
    '④ 只填正则模式下推导失败的原因会显示在 note 条上（不被模式提示盖掉）')
  // ⑤ 既有链路不许被顺手改掉
  has(pbb, 'renderedToSourceOffsets(leaf.rendered, original)', '⑤ 有 path 的那条既有推导仍在（renderedToSourceOffsets 非线性映射）')
  {
    const onUp = body(pbb, 'function onUp', 'function lengthWarn')
    const docAt = onUp.indexOf('if (documentMode.value)')
    // ⚠️ i18n 迁移把形参 `t`（tail）改名成 `endOff`（`t` 被 useI18n 占了），
    //   所以这里按形态匹配而不是钉死形参名 —— 钉的仍是「有 path 那条链路在 doc 分支之后」。
    const legacyAt = onUp.search(/coversWholeValue\(start, s, \w+\)/)
    if (docAt > 0 && legacyAt > docAt) ok('⑤ document 分支在既有链路**之前** return（有 path 时仍限制在值内）')
    else bad('⑤ document 分支在既有链路**之前** return（有 path 时仍限制在值内）', `docAt=${docAt} legacyAt=${legacyAt}`)
  }
  // ⑥ max_rows 三处同值（界面初值 / payload 兜底 / 后端 schema 默认）
  has(dlg, 'max_rows: 1000', '⑥ 新表单初值是 1000（与后端 schema 默认同值）')
  has(dlg, 'f.max_rows ?? 1000', '⑥ payload 兜底是 1000（与初值同值）')
  lacks(dlg, 'max_rows ?? 100,', '⑥ BankOpDialog 里不再有 max_rows 的 100 兜底')
}

// ============================================================================
// testNoteStale：测试结论是否已过期
//
// 缺陷本体：note 条渲染的是 `testState[uid].regex` —— **上次测试时的快照**，
// 而 testState 只在 clearRun()（换试运行样例）时清空。改 v-model 不让它失效，
// 于是上一轮的绿色「命中 1 个」会一直替**当前**这条从没测过的正则背书。
// ============================================================================
{
  const cur = { path: '$.rows[0].username', regex: 'v([A-Za-z0-9]+)' }
  eq(testNoteStale(undefined, cur), false, '没测过 → 不是「过期」')
  eq(testNoteStale({ path: cur.path, regex: cur.regex }, cur), false, '路径正则都没动 → 不过期')
  eq(testNoteStale({ path: '$.rows[0].id', regex: cur.regex }, cur), true, '路径改了 → 过期')
  eq(testNoteStale({ path: cur.path, regex: 'v([A-Za-z0-9]+¡)' }, cur), true, '正则改了 → 过期（D5 那条 ¡）')
  eq(testNoteStale({ path: cur.path, regex: '' }, cur), true, '正则被清空 → 过期')
  eq(testNoteStale({ path: cur.path, regex: undefined as unknown as string }, cur), true,
     '正则变成 undefined → 过期（不能当成「没改」）')
  eq(testNoteStale({ path: '', regex: '' }, { path: '', regex: '' }), false,
     '只填正则模式：两个都空不算改动')
}

// ============================================================================
// literalInPattern：零命中诊断（点名模式里数据中不存在的字面量）
// ============================================================================
{
  eq(literalInPattern('v([A-Za-z0-9]+¡)', 'viewer1'), '¡', 'D5：点出数据里没有的那个字面量')
  eq(literalInPattern('^tok(en)$', 'token'), null, '字面量都在 → 不诊断')
  eq(literalInPattern('[A-Za-z0-9]+', 'viewer1'), null, '抽不出字面量 → 不诊断')
  eq(literalInPattern('name', '用户名'), 'name', '非 ASCII 数据也能诊断（不能只认 ASCII）')
  eq(literalInPattern('a.b', 'axb'), null, '. 是元字符，不算字面量')
  eq(literalInPattern('a\\.b', 'a.b'), null, '转义序列还原成真字符后能找到 → 不诊断')
  eq(literalInPattern('a\\.b', 'axb'), 'a.b', '转义序列还原后仍不在数据里 → 点出还原后的真字符')
  eq(literalInPattern('(foo|bar)', 'baz'), 'foo',
     '分支里的字面量是候选（启发式，允许误报 —— 调用方只当提示，不改 ok）')
  eq(literalInPattern('(foo|barbaz)', 'baz'), 'barbaz', '等长时取先出现的那个（判据可复算）')
  eq(literalInPattern('Bearer\\s+(eyJ)', 'Bearer abcdef'), 'eyJ', '取最长的**缺失**那段（误报率最低）')
  eq(literalInPattern('v([A-Za-z0-9]+¡)', 'v'.repeat(300) + '¡'), null,
     '两段字面量都在数据里 → 不诊断')
  eq(literalInPattern('[^abc]x', 'zzz'), 'x', '否定字符类的内容不当字面量')
  // \uXXXX / \xXX / \p{...} 要整段跳过：不跳的话 `00a1` 会被当成字面量，
  // 而数据里是 `¡`、根本没有「00a1」这串字符 —— 每次都报一个**假的**缺失。
  eq(literalInPattern('(\\u00a1)', 'x'), null, '\\u00a1 不产出假字面量 00a1')
  eq(literalInPattern('(\\x41)', 'x'), null, '\\x41 同样不产出假字面量')
  eq(literalInPattern('a(\\u00a1)b', 'x'), 'a', '夹在中间时照报真缺的 a，而不是 00a1')
  eq(literalInPattern('a(\\u00a1)b', 'ab'), null, 'a/b 都在 → 不报')
}

// ============================================================================
// PickableBodyBox：容错/精确切换 + 应用前自检
//
// 两条纪律（都有测试钉着）：
// - 切换模式 = 换一条正则，那条**没测过** ⇒ 闸门必须复位。不复位就是让
//   上一轮的绿灯替一条从没测过的正则放行。
// - 应用前必须跑 `verifyDerived`：`applyGateOpen` 只判 `tested && ok`，
//   从不比对捕获值，不在这里拦就等于没有闸。
// ============================================================================
{
  const read = (rel: string) => readFileSync(new URL(`../${rel}`, import.meta.url), 'utf8')
  const pbb = read('src/components/common/PickableBodyBox.vue')
  const dlg = read('src/components/workbench/BankOpDialog.vue')
  const body = (src: string, from: string, to?: string) => {
    const i = src.indexOf(from)
    if (i < 0) return ''
    const j = to ? src.indexOf(to, i) : -1
    return src.slice(i, j < 0 ? undefined : j)
  }
  const has = (hay: string, needle: string, label: string) => {
    if (hay.includes(needle)) ok(label)
    else bad(label, `源码里找不到：${JSON.stringify(needle)}`)
  }
  // 应用前的自检：过度捕获唯一的防线
  has(body(pbb, 'function applyPending'), 'verifyDerived(', '① 应用前跑 verifyDerived')
  has(body(pbb, 'function applyPending'), "gate = { tested: false, ok: false }", '② 自检失败就复位闸门')
  has(body(pbb, 'function applyPending'), 'deriveFail.value = v.reason', '③ 自检失败把中文原因摆出来')
  has(pbb, 'pending.mode', '④ note 条上有容错/精确切换')
  has(body(pbb, 'function switchMode'), "gate = { tested: false, ok: false }", '⑤ 切换模式复位闸门')
  has(body(pbb, 'function switchMode'), 'p.testedHits = 0', '⑥ 切换模式把命中数一并归零')
  // 只填正模式的推导是 synthRegexFromSelection（锚在键上），没有容错/精确之分
  has(pbb, '!isDocumentPending && canSwitchMode', '⑦ 只填正则模式不给模式切换')
  // D4：测试结论过期
  has(dlg, 'testNoteStale(', '⑧ 变量表接了 testNoteStale（判据只有一处，不在模板上现写）')
  has(dlg, "t('bankOp.staleTest')", '⑨ 过期时给出提示（文案走目录键 bankOp.staleTest）')
  has(dlg, 'isStaleTest', '⑩ 判据经一个具名函数，模板只渲染')
}

// ============================================================================
// 「填到…」列已移除（2026-09-30 用户要求）+ 活动行的键盘路径仍在承重
//
// 那一列把**全局** activeRule 显示成每行一格（每行渲染同一个值），是冗余 + 误导。
// 它当初的追认理由是「键盘用户唯一的显式入口」——那条理由过期了：↑↓ 切活动行的
// 路径（onRowKeydown → setActiveRule）是后来加的。所以删列的前提是键盘路径仍在，
// 这一组就是把那个前提钉住：删掉 onRowKeydown 里的 `setActiveRule(next)` 必红。
//
// 同样是**源码级**护栏（不是行为测试）：仓里没有 jsdom，组件模板的列数与 grid 档数
// 对不对齐、行上 ↑↓ 换不换活动行，要真浏览器验（5173）。这里钉的是
// 「模板里没有那一列」+「grid 档数 = cell 数」+「键盘 setter 仍被调用」三件形状事实。
// ============================================================================
{
  const read = (rel: string) => readFileSync(new URL(`../${rel}`, import.meta.url), 'utf8')
  const dlg = read('src/components/workbench/BankOpDialog.vue')
  const has = (hay: string, needle: string, label: string) => {
    if (hay.includes(needle)) ok(label)
    else bad(label, `源码里找不到：${JSON.stringify(needle)}`)
  }
  const lacks = (hay: string, needle: string, label: string) => {
    if (!hay.includes(needle)) ok(label)
    else bad(label, `源码里仍然有：${JSON.stringify(needle)}`)
  }
  const body = (src: string, from: string, to?: string) => {
    const i = src.indexOf(from)
    if (i < 0) return ''
    const j = to ? src.indexOf(to, i) : -1
    return src.slice(i, j < 0 ? undefined : j)
  }

  // ---- ① 那列没了：模板里不留任何一格 / 一个占位文案 ----
  // 变量表模板整段切出来，避免「别处也有 op-var-ops」造成的假绿
  const tpl = body(dlg, '<div class="op-var-table" role="grid"', '<p v-if="!opForm.captureRules.length"')
  const head = body(dlg, '<div class="op-var-head" role="row">', '<!-- aria-label 是**行**的')
  lacks(tpl, 'op-var-fill', '① 变量表模板里没有 op-var-fill 那一格了')
  // 段内只可能残留「说明它被删了」的注释，所以另外盯住两个真会渲染的东西：
  // 表头的列文案，和那个 el-select 本体（谁想把它加回来都会红）
  lacks(head, '填到', '① 表头没有「填到…」这一列')
  has(tpl, '<el-select', '① 变量表保留目标集合下拉（target_set_slug）')
  lacks(dlg, 'FILL_PLACEHOLDER', '① 占位文案常量连同它的 docstring 一起删了')
  lacks(tpl, '@update:model-value="setActiveRule"',
    '① 模板不再调 setActiveRule（那一列是它原先的调用方）')

  // ---- ② 表头与行的 grid 档数必须都等于 cell 数（5），否则「操作」列错位 ----
  // 2026-10-12：第 2 列是「全局」复选框（52px），插在变量名右侧。
  const headCols = (head.match(/role="columnheader"/g) ?? []).length
  eq(headCols, 5, '② 表头是 5 列（变量名 / 全局 / 路径 / 正则 / 操作）')
  const tracks = /grid-template-columns:\s*([^;]+);/.exec(dlg)?.[1]?.trim() ?? ''
  eq(tracks.split(/\s+/).length, headCols,
    `② grid 档数（${tracks}）= 表头列数（${headCols}）；多一档会让「操作」列落进正则列`)
  lacks(tracks, '108px', '② 「填到…」那一档的 108px 宽度已去掉')
  // 行内源码里 op-var-cell 出现 5 次 = 变量名 + 全局 + 路径 + 正则(v-if) +
  // 正则(v-else)，渲染出来是 4 格（正则二选一）+「操作」= 5，与档数一致。
  // 数 5 次是为了「多塞回去一格」必红 —— 删列时最容易漏的是把某格忘了从模板里摘干净。
  const rowCells = (body(dlg, 'class="op-var-row" role="row"', 'class="op-var-cell op-var-ops"')
    .match(/class="op-var-cell/g) ?? []).length
  eq(rowCells, 5, '② 每行 4 格渲染值（正则列 v-if/v-else 二选一）+「操作」= 5，与档数一致')

  // ---- ③ 键盘路径仍在承重：↑↓ 必须真的换活动行，不只是挪焦点 ----
  const kd = body(dlg, 'function onRowKeydown', 'function revealRegex')
  has(kd, 'setActiveRule(next)', '★ 删掉下拉后，↑↓ 切活动行靠的就是这一行（键盘用户唯一路径）')
  has(kd, 'e.preventDefault()', '③ ↑↓ 在行上被吃掉（否则会连带滚页面）')
  has(kd, 'rowEls[next]?.focus()', '③ 焦点跟着活动行走（不只是改了状态）')
  has(dlg, 'function setActiveRule', '③ setActiveRule 函数还在（键盘路径的收口，不可清成死代码）')
  has(dlg, "@keydown=\"onRowKeydown($event, i)\"", '③ 行上仍绑着 onRowKeydown')
  // 活动行的视觉/可及标记一条都不能跟着这列一起消失
  has(tpl, "'is-active': i === activeRule", '③ 活动行的类名绑定还在（蓝色左边框 + 淡蓝底）')
  has(tpl, ':aria-selected="i === activeRule"', '③ aria-selected 还在')
  has(tpl, 'class="op-var-caret"', '③ 行首「▶」徽标还在')
  has(tpl, '@click="activeRule = i"', '③ 点行切活动行还在（鼠标路径）')
  // 活动行有效 ⇒ 回填进它；无效 ⇒ 新建一行（键盘路径的落点语义）
  const pick = body(dlg, 'function applyPick', 'const p2 = ')
  has(pick, 'pickTargetRow(activeRule.value', '③ 点值回填仍经 pickTargetRow 决定落进哪一行')
}

// ============================================================================
// crossLineRefusal：跨行选区被拒的那句人话
//
// 缺陷本体：原文案是「选区没有落在同一个值上，无法推导；请只在一个值内部拖选」
// —— 一条**死路**。它既没说为什么被卡（这一行有 path，正则只能作用在它取到的
// 那个值上），也没说清「清空路径就能在整段正文上跨行框选」这条出路。
// 用户只能一次次重拖同一段。
//
// 判据放这里（纯函数、可钉）而不是写在组件里：文案的**分支**也是契约。
// ============================================================================
{
  const has = (s: string, n: string) => (s.includes(n) ? ok(n + ` —— 命中「${n}」`) : bad(n, `实际：${s}`))
  const no = (s: string, n: string) => (!s.includes(n) ? ok(`不含「${n}」`) : bad(n, `实际含了：${s}`))

  const withPath = crossLineRefusal('$')
  has(withPath, '$', '路径被点名（用户能对上自己在填什么）')
  has(withPath, '清空', '说清「清空路径」这条出路')
  has(withPath, '跨行', '说清清空之后能跨行')
  has(withPath, '点', '保留「直接点那个值」这条更省事的出路')
  no(withPath, '再拖一次', '不说「请再拖一次」这种空话')

  const noPath = crossLineRefusal('   ')
  eq(noPath !== withPath, true, '路径为空白时走另一条文案')
  no(noPath, '   ', '空白路径不会被原样打印出来')

  const none = crossLineRefusal(null)
  ok2true(none.length > 0, 'path 缺省也有话可说（不返回空串）')
  has(none, '路径', '缺省时也要点名路径这件事')

  const long = crossLineRefusal('$'.repeat(200) + 'x')
  eq(long.length < 300, true, `超长路径被截断（实际 ${long.length} 字符）`)
}

if (fails) { console.error(`\ncapture-targets：${checks} 条断言，${fails} 条失败`); process.exit(1) }
console.log(`\n全部通过（capture-targets：${checks} 条断言）`)
