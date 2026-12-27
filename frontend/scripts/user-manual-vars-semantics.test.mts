/**
 * 变量语义手册守卫（Task 12 A3b；第二/三轮外部审计后加固）。
 *
 * 判据演进：
 *  1) 短语 includes 会被反向语义骗过（「…这一说法并不成立」仍命中关键词）。
 *  2) 只扫「引用块 + 首个锚点」会被两种写法骗过（外部审计实测全绿）：
 *     a. 在真实引用块后追加普通段落「即便表达式非法，发送与预判也会照常进行」；
 *     b. 在真实引用块前插入一份正确引用块 + `#### 占位小节`，把真实块改回旧文案。
 * 现在的判据：
 *  - 锚点全文档唯一（重复锚点直接红）；
 *  - 规范句在「锚点所在 ### 段」的引用块里逐字等值存在；
 *  - 锚点后到下一个标题前**不得出现普通段落**；
 *  - 锚点所在 H3 段内各级**标题行逐条固定**（标题也能承载承诺，BD 实测 J/K/L/M/N）；
 *  - 锚点所在 H3 段（截到越界 ## 章标题前）的**非引用正文用 sha256 冻结**
 *    （普通段落/列表/表格/代码块都能承载承诺：BD 实测 I/P/U/V/W 全为 0 红后所加）；
 *  - 锚点所在 H3 段内**非锚点引用块**的句子集合逐块精确固定（追加/搬移即红）；
 *  - 旧错误句全文档缺席（不能藏在别的段/别的标题下）；
 *  - 响应头 §6.2 的独立透传语义单独钉住。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/user-manual-vars-semantics.test.mts
 */
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

const read = (rel: string) => readFileSync(fileURLToPath(new URL(rel, import.meta.url)), 'utf8')
const zh = read('../../docs/user-manual.md')
const en = read('../../docs/user-manual.en.md')

let pass = 0
let fails = 0
function yes(cond: boolean, label: string) {
  if (cond) { pass++; console.log(`✓ ${label}`) }
  else { console.error(`✗ ${label}`); fails++ }
}

const occurrences = (text: string, needle: string) => text.split(needle).length - 1

/** 锚点唯一：插入第二份「正确段落」骗过首个命中，直接红。 */
function uniqueAnchor(text: string, anchor: string): boolean {
  return occurrences(text, anchor) === 1
}

/** 锚点所在行之后到下一个二~四级标题前的局部段（普通段落也在这段里）。 */
function afterAnchor(text: string, anchor: string): string {
  const start = text.indexOf(anchor)
  if (start < 0) return ''
  const lineEnd = text.indexOf('\n', start + anchor.length)
  if (lineEnd < 0) return ''
  const rest = text.slice(lineEnd + 1)
  const m = rest.search(/\n#{1,6} /)
  return m < 0 ? rest : rest.slice(0, m)
}

/** 包含锚点的最近一级 ### 段（内部 #### 不截断）。 */
function enclosingH3(text: string, anchor: string): string {
  const idx = text.indexOf(anchor)
  if (idx < 0) return ''
  const start = text.lastIndexOf('\n### ', idx)
  const end = text.indexOf('\n### ', idx + anchor.length)
  return text.slice(start < 0 ? 0 : start, end < 0 ? text.length : end)
}

/** 锚点所在 ### 段开头到锚点前的局部段（排在锚点**之前**的普通段落也要扫）。 */
function beforeAnchor(text: string, anchor: string): string {
  const idx = text.indexOf(anchor)
  if (idx < 0) return ''
  const start = text.lastIndexOf('\n### ', idx)
  return text.slice(start < 0 ? 0 : start, idx)
}

/** 指定 ### 标题起、到下一个 ### 前的段。 */
function h3Section(text: string, heading: string): string {
  const start = text.indexOf(heading)
  if (start < 0) return ''
  const end = text.indexOf('\n### ', start + heading.length)
  return text.slice(start, end < 0 ? text.length : end)
}

/** H3 段内的各级标题行（含越界进来的 ## 章标题；标题本身也能承载错误承诺，须单独固定）。
 *  跳过 ``` 围栏内的行，避免把代码块里的 `# 注释` 误当标题。 */
function headingLines(section: string): string[] {
  const out: string[] = []
  let fence = false
  for (const line of section.split('\n')) {
    if (/^\s*```/.test(line)) { fence = !fence; continue }
    if (!fence && /^#{1,6} /.test(line)) out.push(line.trimEnd())
  }
  return out
}

/** 锚点 H3 段（截到围栏外的第一个 ## 章标题前）的非引用正文指纹。引用块/标题另有判据；
 *  普通段落/列表/表格/代码块同样能承载承诺（BD 实测 I/P/U/V/W），用 sha256 冻结。
 *  围栏感知：代码块里的 `## 示例` 不能被当成章标题截断（否则其后正文落在冻结区外）。 */
function bodyFingerprint(section: string): string {
  const kept: string[] = []
  let fence = false
  for (const line of section.split('\n')) {
    if (/^\s*```/.test(line)) { fence = !fence; kept.push(line); continue }
    if (!fence && /^## /.test(line)) break
    kept.push(line)
  }
  const body = kept
    .filter((line) => !/^\s*>/.test(line))
    .map((line) => line.trimEnd())
    .join('\n')
    .replace(/\n{2,}/g, '\n\n')
    .trim()
  return createHash('sha256').update(body, 'utf8').digest('hex')
}

/** 段内引用块文本；wrapJoin 还原硬换行（中文 ''、英文 ' '）。 */
function quoteText(section: string, wrapJoin: string): string {
  return section.split('\n')
    .filter((line) => /^\s*>/.test(line))
    .map((line) => line.replace(/^\s*>\s?/, '').trim())
    .join(wrapJoin)
    .replace(/[ \t]+/g, ' ')
}

/** 段内非引用块文本（普通段落/列表/表格）。 */
function nonQuoteText(section: string): string {
  return section.split('\n')
    .filter((line) => !/^\s*>/.test(line))
    .join(' ')
    .replace(/\s+/g, ' ')
}

/** 段内的连续引用块（每个 blockquote 一组，去掉 `>` 前缀并 trim）。 */
function quoteBlocks(section: string): string[][] {
  const blocks: string[][] = []
  let cur: string[] = []
  for (const line of section.split('\n')) {
    if (/^\s*>/.test(line)) {
      cur.push(line.replace(/^\s*>\s?/, '').trim())
    } else if (cur.length) {
      blocks.push(cur)
      cur = []
    }
  }
  if (cur.length) blocks.push(cur)
  return blocks
}

/** 一个引用块的文本；wrapJoin 还原硬换行（中文 ''、英文 ' '）。 */
function blockText(lines: string[], wrapJoin: string): string {
  return lines.join(wrapJoin).replace(/[ \t]+/g, ' ')
}

/** 两个字符串集合完全相等（数量相同且不重复 —— 多了/少了/重复都 false）。 */
function sameSet(actual: string[], expected: string[]): boolean {
  if (actual.length !== expected.length) return false
  const a = new Set(actual)
  const e = new Set(expected)
  return a.size === e.size && [...e].every((x) => a.has(x))
}

/** 句末标点切句；用于「整句等值」判据。 */
function sentences(text: string): string[] {
  return text.split(/(?<=。)|(?<=[.!?])(?=\s)/)
    .map((s) => s.trim())
    .filter(Boolean)
}

const ZH_MATCH = '> 匹配条件 value 输入框支持变量静态着色与悬浮预览'
const EN_MATCH = '> The match condition value input supports static variable coloring'
const ZH_HEADER = '### 6.2 响应头 value 变量渲染'
const EN_HEADER = '### 6.2 Rendering variables in header values'

yes(uniqueAnchor(zh, ZH_MATCH), '中文锚点全文档唯一')
yes(uniqueAnchor(en, EN_MATCH), '英文锚点全文档唯一')

const zhSection = enclosingH3(zh, ZH_MATCH)
const enSection = enclosingH3(en, EN_MATCH)
const zhMatch = quoteText(zhSection, '')
const enMatch = quoteText(enSection, ' ')
const zhSentences = sentences(zhMatch)
const enSentences = sentences(enMatch)

yes(zhSection.length > 0, '中文手册能定位到匹配条件 value 说明段')
yes(enSection.length > 0, '英文手册能定位到 match condition value 说明段')

// 标题行也能承载错误承诺（BD 2026-11-13 实测：向 H3/H4 标题追加句子均 0 红，
// 因为 afterAnchor 截断在标题前、标题从未进入普通段落扫描）。标题集合与顺序逐条固定。
const ZH_HEADINGS = [
  '### 5.2 模板级匹配条件（stub-conditions）',
  '#### 路由模式：全部满足 / 任一满足',
  '#### 单条条件：勾选生效 / 取消勾选保留但不生效',
  '#### 算子一览',
  '#### Body 支持的格式',
  '#### 详细示例',
  '## 6. 响应头（response-headers）',
]
const EN_HEADINGS = [
  '### 5.2 Template-level match conditions (stub-conditions)',
  '#### Routing mode: all must match / any may match',
  '#### A single condition: checked = active / unchecked = kept but inactive',
  '#### Operators at a glance',
  '#### Body formats supported',
  '#### Detailed examples',
  '## 6. Response headers (response-headers)',
]
const zhHeadings = headingLines(zhSection)
const enHeadings = headingLines(enSection)
yes(zhHeadings.length === ZH_HEADINGS.length && zhHeadings.every((h, i) => h === ZH_HEADINGS[i]),
  '中文：锚点段内标题行逐条固定（改标题/追加句子/新增标题即红）')
yes(enHeadings.length === EN_HEADINGS.length && enHeadings.every((h, i) => h === EN_HEADINGS[i]),
  '英文：锚点段内标题行逐条固定（改标题/追加句子/新增标题即红）')

// 锚点 H3 段正文指纹：引用块与标题已各自固定，剩下所有非引用文本（普通段落/列表/
// 表格/代码块）用 sha256 冻结。BD 2026-11-13 实测 I/P/U/V/W 五个位置均能塞换词承诺。
// 有意改这段正文时必须同步更新指纹（失败信息只说指纹不符，diff 需人工看）。
const ZH_BODY_SHA256 = '1555c08f13f85346796de507882f7188c712dda74d3a6cf31f8806feb84a7eb0'
const EN_BODY_SHA256 = '449eb07e69091ead3c967bb35dc687f6e5f7e5cef2ac6877387383b36c0caaf1'
yes(bodyFingerprint(zhSection) === ZH_BODY_SHA256,
  '中文：锚点段正文指纹固定（插段落/改表格/改文案都须更新守卫指纹）')
yes(bodyFingerprint(enSection) === EN_BODY_SHA256,
  '英文：锚点段正文指纹固定（插段落/改表格/改文案都须更新守卫指纹）')

// 规范句：必须逐字存在（不是关键词命中）。改文案 → 守卫红 → 显式更新。
const ZH_CLAIMS = [
  '命中判定前会先解析 `${vars.global.*}` / `${vars.<set_slug>.*}`：**用变量当前值按原算子比对**，不是按字面文本比。',
  '变量未定义时该条条件判为不满足，预判里会显示变量名与「未定义」。',
  '匹配条件解析 `${vars.global.*}` / `${vars.<set_slug>.*}`、当前入站请求 `${request.*}`（支持跨字段比对，如 `${md5(request.body.id + vars.global.secret)}`）及确定性内置函数；`${env.*}` 仅适用于响应模板、响应头与操作输入，不在匹配条件中解析；不支持的表达式（如 `${http_get(\'https://example.com\')}`）属非法引用：该条条件判为不满足，预判里标明非法表达式，但不会阻止本次发送或预判。',
  '要输出字面 `${...}` 请写 `$${...}`。',
  '响应头渲染另有规则：已知项渲染，其余原样透出（见 §6.2）。',
  '「试一试」自身请求字段（路径 / 头 / 查询 / 正文）里的变量会在发送前解析：缺值或非法引用会标红，并同时阻止发送与预判。',
]
const EN_CLAIMS = [
  'Before matching, `${vars.global.*}` / `${vars.<set_slug>.*}` are resolved and **the current value is compared with the configured operator** — not the literal text.',
  'An undefined variable makes that condition fail, and the dry run names the variable as "undefined".',
  'Match conditions resolve `${vars.global.*}` / `${vars.<set_slug>.*}`, the incoming `${request.*}` context (enabling cross-field checks such as `${md5(request.body.id + vars.global.secret)}`), and deterministic built-in functions; `${env.*}` applies only to response templates, response headers, and operation inputs (not match conditions); unsupported expressions (for example `${http_get(\'https://example.com\')}`) are invalid references: the condition fails and the dry run reports an invalid expression, but it does not block this send or the dry run.',
  'To output a literal `${...}`, write `$${...}`.',
  'Response-header rendering follows different rules: known items are rendered and everything else passes through as-is (see §6.2).',
  '"Try It" resolves the variables in its own request fields (path / headers / query / body) before sending; a missing value or invalid reference is highlighted and blocks both sending and the dry run.',
]
for (const claim of ZH_CLAIMS) {
  yes(zhSentences.includes(claim), `中文：规范句逐字存在（${claim.slice(0, 16)}…）`)
}
for (const claim of EN_CLAIMS) {
  yes(enSentences.includes(claim), `英文：规范句逐字存在（${claim.slice(0, 22)}…）`)
}

// 旧错误句/等价改写全文档缺席：不能靠搬到别的段或别的标题下蒙混。
yes(!zh.includes('仍按原样透出') && !zh.includes('照常透出') && !zh.includes('照样透出'),
  '中文：把非法引用说成透出的旧句（含等价改写）全文档缺席')
const enLower = en.toLowerCase()
yes(!enLower.includes('still pass') && !enLower.includes('still passes')
  && !enLower.includes('continue to pass') && !enLower.includes('continues to pass'),
  '英文：把非法引用说成透出的旧句（含等价改写）全文档缺席')

// 锚点前后的普通段落都不许另作行为承诺（引用块才是规范语义的唯一位置）。
// 只取到锚点所在 H3 段内、且不越过下一个标题（#### 子段有自己的主题）。
const ZH_BEHAVIOR = ['发送', '预判', '未定义', '非法引用']
const EN_BEHAVIOR = ['send', 'dry run', 'undefined', 'invalid reference']
const ZH_COUNTER = ['并不成立', '并非', '不成立', '有误', '恰恰相反']
const EN_COUNTER = ['is false', 'is a false', 'not true', 'incorrect', 'is wrong']
const zhLocalNonQuote = sentences(nonQuoteText(
  beforeAnchor(zh, ZH_MATCH) + '\n' + afterAnchor(zh, ZH_MATCH),
))
const enLocalNonQuote = sentences(nonQuoteText(
  beforeAnchor(en, EN_MATCH) + '\n' + afterAnchor(en, EN_MATCH),
))
for (const term of ZH_BEHAVIOR) {
  yes(!zhLocalNonQuote.some((s) => s.includes(term)),
    `中文：普通段落不另作行为承诺（含「${term}」即红）`)
}
for (const term of EN_BEHAVIOR) {
  yes(!enLocalNonQuote.some((s) => s.toLowerCase().includes(term)),
    `英文：普通段落不另作行为承诺（含「${term}」即红）`)
}
for (const term of ZH_COUNTER) {
  yes(!(zhLocalNonQuote.join('') + zhMatch).includes(term), `中文：无反向断言「${term}」`)
}
for (const term of EN_COUNTER) {
  yes(!(enLocalNonQuote.join(' ') + enMatch).toLowerCase().includes(term), `英文：无反向断言「${term}」`)
}

// 结构判据：锚点块结束后到下一个标题之间不得再有任何普通段落。
// 「另起一段换词承诺」曾绕过行为词黑名单（BD 2026-11-13 实测），结构空区才是终态。
yes(nonQuoteText(afterAnchor(zh, ZH_MATCH)).trim() === '',
  '中文：锚点块与下一个标题之间无普通段落（规范语义只居引用块）')
yes(nonQuoteText(afterAnchor(en, EN_MATCH)).trim() === '',
  '英文：锚点块与下一个标题之间无普通段落（规范语义只居引用块）')

// 引用块里额外插入的反向句（规范句等值管不到「另起一句」）。
const ZH_REVERSE_EXTRA = ['不会同时阻止', '不解析', '仍按字面', '按字面比较', '照常进行', '仍会发送']
const EN_REVERSE_EXTRA = ['never resolves', 'not resolved', 'invalid claim', 'contrary to']
for (const bad of ZH_REVERSE_EXTRA) yes(!zhMatch.includes(bad), `中文引用块无反向断言「${bad}」`)
for (const bad of EN_REVERSE_EXTRA) yes(!enMatch.toLowerCase().includes(bad), `英文引用块无反向断言「${bad}」`)

// 引用块按「块」约束：
// - 锚点所在引用块 = 变量语义的唯一位置，句子集合必须**精确等于**允许集
//   （着色说明 3 句 + 规范 6 句）。任何额外句/同义改写都红 —— 不靠猜行为词，
//   否则「也会被同一规则拦住」这类换词承诺永远堵不完（BD 2026-11-13 实测）。
// - 其它引用块不承担行为语义：出现行为词即红（防把承诺搬到别的引用块）。
const ZH_BLOCK_CLAIMS = [
  '匹配条件 value 输入框支持变量静态着色与悬浮预览。',
  '已知 `${函数()}`、`vars.global`、`request` 等前缀才着色，未知原样显示。',
  '编辑入口在匹配 / 响应 / 前置三页签。',
  ...ZH_CLAIMS,
]
const EN_BLOCK_CLAIMS = [
  'The match condition value input supports static variable coloring and hover preview.',
  'Only known prefixes such as `${function()}`, `vars.global`, `request` get colored, unknown ones show as-is.',
  'The edit entry points are the match / response / pre-step tabs.',
  ...EN_CLAIMS,
]
// 非锚点引用块：逐块精确固定（首句 → 其余句子）。该 H3 段里除锚点块外的引用块
// 不承担变量行为语义；任何追加句、块间搬移、新增块都红 —— 行为词黑名单堵不住
// 「也会被同一规则拦住」这类换词承诺（BD 2026-11-13 实测）。
const ZH_FIXED_BLOCKS: Array<[string, string[]]> = [
  ['存储口径：条件对象上的 `enabled` 字段，false 表示未勾选。', [
    '老数据没有该字段，一律按勾选处理，无需迁移。',
  ]],
  ['字段缺失时（含 `notEqual` / `notContains` 在内的值比较类算子）一律判为不满足；只有 `absent` 在缺失时命中。', [
    '空字符串是“存在但为空”（如 `?q=`），不等同于缺失。',
  ]],
  ['路由已命中但所有响应模板条件都不满足（或模板条件全部被勾选停用）时，网关返回 **HTTP `406`** 并保留接口归属与结构化零值泄露 `match_diagnostics`（仅含分组、键名、算子、失败类别与识别格式，不含任何值）；路由本身未命中时返回 **HTTP `404`**。', []],
  ['`GET / HEAD / DELETE / OPTIONS` 接口一般不带 body，界面上不展示 Body 匹配组；若模板里残留 Body 条件会有黄色提示条，需切到 Body 页签逐条用行尾删除键清理（不自动删，避免误伤；删除后需保存才生效）。', []],
  ['点输入框右侧的 **Aa** 按钮切换忽略大小写，高亮即开启。', [
    '开启后 `X-Tag: VIP`、`Vip` 均命中。',
    'Header / Query / Path / Body 四组都支持，适用于除 exists/absent 外的全部值比较算子，含正则。',
  ]],
  ['典型用途：某个模板专门处理「缺少认证头」的请求。', []],
  ['想给“其余所有 id”一个通用响应：再建一个条件全空的默认模板做兜底即可。', []],
  ['存储形态：生效的头仍是 `"头名": "值"`；取消勾选的头存为`"头名": {"value": "值", "enabled": false}`。', [
    '旧数据（纯字符串）行为完全不变。',
  ]],
]
const EN_FIXED_BLOCKS: Array<[string, string[]]> = [
  ['Storage: the `enabled` field on the condition object; false means unchecked.', [
    'Old data without the field is treated as checked; no migration is needed.',
  ]],
  ['When a field is missing, every value-comparison operator (including `notEqual` / `notContains`) is judged as not satisfied; only `absent` matches on a missing field.', [
    'An empty string is "present but empty" (e.g.',
    '`?q=`), which is not the same as missing.',
  ]],
  ['When a route matches but no response template satisfies its conditions (or all conditions are disabled), the gateway returns **HTTP `406`**, retains API attribution, and records zero-value-leak `match_diagnostics` (group, key, operator, failure kind, and detected body format only).', ['Route misses return **HTTP `404`**.']],
  ['`GET / HEAD / DELETE / OPTIONS` APIs normally carry no body, so the Body matching group is not shown in the UI; if a template still has Body conditions, a yellow hint bar appears, and you must switch to the Body tab and remove them one by one with the row-end delete key (they are not deleted automatically, to avoid collateral damage; a deletion takes effect only after saving).', []],
  ['Click the **Aa** button at the right of the input to toggle case-insensitive matching; highlighted means on.', [
    'Once on, both `X-Tag: VIP` and `Vip` match.',
    'All four groups Header / Query / Path / Body support it, for every value-comparison operator except exists/absent, including regex.',
  ]],
  ['Typical use: one template dedicated to requests that lack the auth header.', []],
  ['To give "every other id" a generic response: create another default template with no conditions as the fallback.', []],
  ['Storage form: an active header is still `"name": "value"`; an unchecked header is stored as `"name": {"value": "value", "enabled": false}`.', [
    'Old data (plain strings) behaves exactly as before.',
  ]],
]
const zhBlocks = quoteBlocks(zhSection)
const enBlocks = quoteBlocks(enSection)
const zhAnchorBlock = zhBlocks.find((b) => b.some((l) => l.startsWith(ZH_MATCH.slice(2))))
const enAnchorBlock = enBlocks.find((b) => b.some((l) => l.startsWith(EN_MATCH.slice(2))))
yes(!!zhAnchorBlock, '中文：锚点所在引用块可定位')
yes(!!enAnchorBlock, '英文：锚点所在引用块可定位')
if (zhAnchorBlock) {
  yes(sameSet(sentences(blockText(zhAnchorBlock, '')), ZH_BLOCK_CLAIMS),
    '中文：锚点引用块句子集合恰好等于允许集（额外句/同义改写即红）')
}
if (enAnchorBlock) {
  yes(sameSet(sentences(blockText(enAnchorBlock, ' ')), EN_BLOCK_CLAIMS),
    '英文：锚点引用块句子集合恰好等于允许集（额外句/同义改写即红）')
}
const zhOtherBlockSentences = zhBlocks.filter((b) => b !== zhAnchorBlock)
  .map((b) => sentences(blockText(b, '')))
const enOtherBlockSentences = enBlocks.filter((b) => b !== enAnchorBlock)
  .map((b) => sentences(blockText(b, ' ')))
yes(zhOtherBlockSentences.length === ZH_FIXED_BLOCKS.length, '中文：非锚点引用块数量固定')
yes(enOtherBlockSentences.length === EN_FIXED_BLOCKS.length, '英文：非锚点引用块数量固定')
for (const [head, rest] of ZH_FIXED_BLOCKS) {
  const idx = zhOtherBlockSentences.findIndex((s) => s[0] === head)
  yes(idx >= 0, `中文：非锚点引用块存在（${head.slice(0, 14)}…）`)
  if (idx >= 0) {
    yes(sameSet(zhOtherBlockSentences[idx], [head, ...rest]),
      `中文：非锚点引用块句子集合固定（${head.slice(0, 14)}…）`)
  }
}
for (const [head, rest] of EN_FIXED_BLOCKS) {
  const idx = enOtherBlockSentences.findIndex((s) => s[0] === head)
  yes(idx >= 0, `英文：非锚点引用块存在（${head.slice(0, 20)}…）`)
  if (idx >= 0) {
    yes(sameSet(enOtherBlockSentences[idx], [head, ...rest]),
      `英文：非锚点引用块句子集合固定（${head.slice(0, 20)}…）`)
  }
}
for (const block of zhBlocks.filter((b) => b !== zhAnchorBlock)) {
  for (const s of sentences(blockText(block, ''))) {
    yes(!ZH_BEHAVIOR.some((t) => s.includes(t)),
      `中文：非锚点引用块不含行为承诺（${s.slice(0, 16)}…）`)
  }
}
for (const block of enBlocks.filter((b) => b !== enAnchorBlock)) {
  for (const s of sentences(blockText(block, ' '))) {
    const low = s.toLowerCase()
    yes(!EN_BEHAVIOR.some((t) => low.includes(t)),
      `英文：非锚点引用块不含行为承诺（${s.slice(0, 20)}…）`)
  }
}

// 响应头段保留自己的「已知项渲染、其余原样透出」语义，与匹配条件分开。
const zhHeaderLines = h3Section(zh, ZH_HEADER).split('\n')
  .map((line) => line.replace(/\s+/g, ' ').trim())
const enHeaderLines = h3Section(en, EN_HEADER).split('\n')
  .map((line) => line.replace(/\s+/g, ' ').trim())
yes(zhHeaderLines.includes('其余 `${...}` 原样透出，不求值不报错。规则与编辑器着色一致。'),
  '中文响应头段仍保留「其余原样透出」的独立语义')
yes(enHeaderLines.includes('Everything else in `${...}` passes through as-is, without evaluation or error. The rule matches editor coloring.'),
  '英文响应头段仍保留 passthrough 的独立语义')

console.log(`\n${fails === 0 ? '✅' : '❌'} 全部通过（user-manual-vars-semantics：${pass} 条断言）${fails ? `，${fails} 条失败` : ''}`)
if (fails) process.exit(1)
