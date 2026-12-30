/**
 * 术语表禁令守卫：glossary.md「禁用译名」一节里列出的词，不得出现在
 * en locales 的**用户可见文案**里。
 *
 * 为什么需要：术语表此前只是文档。2026-10-29 对抗审计实测两条自创译名
 * （Match Rule / Public Viewer）在 locales 与手册里 0 处使用，却已经被
 * 抄进 apiDetail.ts / logs.ts 的注释去"指导"后来者 —— 一份没有守卫的
 * 规范，连自己定的规则都守不住，还会主动传播错误。
 * 另一条 datasource 一词拼写在错误文案里累积了 17 处，与 32 处正确拼写
 * 并存，用户看得出来（一个词 vs 两个词）。
 *
 * 机制：**禁令的单一真源是 glossary.md 的这一节**，本文件不手抄一份。
 * 之所以单独设一节而不是从「核心术语」表格里正则抽：那三处禁令的
 * markdown 写法各不相同，抽它就得再写一份解析器 —— 必然漂移
 * （见 glossary 里 enumerate 说明）。
 *
 * 扫描范围：只扫 en locales 的**消息值**（字符串字面量内部）。
 * 不扫 key 名（`datasourceEmpty` 这种键名带 datasource 是正确的，
 * 改了会让所有调用方瞬间失效 —— 我第一版正则就是把它当文案改了，
 * 回滚后才加这条判据）；不扫注释（注释引用禁令是为了解释，不是使用）。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/glossary-bans.test.mts
 */
import { readFileSync, readdirSync, statSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { join } from 'node:path'

import ts from 'typescript'

let pass = 0
let fails = 0
function yes(cond: boolean, label: string, detail = ''): void {
  if (cond) { pass += 1; console.log(`✓ ${label}`) }
  else { fails += 1; console.error(`✗ ${label}${detail ? `\n    ${detail}` : ''}`) }
}

const root = fileURLToPath(new URL('../..', import.meta.url))
const glossary = readFileSync(join(root, 'docs/i18n/glossary.md'), 'utf8')

/* ---- 解析「禁用译名」一节的表格 ----
 *
 * ★ 一次解析，两个集合共用同一判据。
 *   我第二版把 bans 与 NOT_MECHANICAL 各写了一套正则，实测两套对同一条
 *   `datasource（一词）` 给出相反结论（bans 保留、NOT_MECHANICAL 也收录），
 *   于是"它确实未被扫描"的断言对一条**正在被扫描**的词通过 —— 假绿。
 *   根因：两个正则的捕获范围不同（一个匹配整格、一个匹配 term）。
 *   所以改成单次遍历，按同一个谓词分拣。
 *
 * ★ 谓词用 glossary 里的显式 `@conditional` 前缀，不靠中文猜。
 *   我先用"括号内是否含中文"当谓词，实测它把 `datasource（一词）`
 *   （括号里只是形态标注，禁令无条件）和 `endpoint（指「接口」时）`
 *   （括号里是条件说明）归成同一类，错杀前者 —— `一` 也是中文。
 *   语义区别是真实的（一个无条件、一个有条件），但静态上分不干净，
 *   所以要求 glossary 显式标记。 */
const banSection = glossary.split('## 禁用译名')[1]?.split('\n## ')[0] ?? ''
yes(banSection.length > 0, 'glossary 有「禁用译名」一节（读不到就整组失效，必须先红）')

/* ★ 只解析该节里**第一个**表格，遇到非表格行即停。
 *
 * 为什么必须有这条：我在 glossary 那节下面又写了「守卫覆盖面」表格
 * （3 列：面 / 状态）和几段说明。实测当前**没有**被误读成禁令 ——
 * 但那是因为覆盖面表恰好只有两列，而禁令表正则要求三列。
 * 这是运气，不是设计：谁把覆盖面表补成三列，`| datasource | … | … |`
 * 就会被当成一条禁令，接着「en 文案无禁用译名」对一条真文案报红，
 * 而这个红长得像"有人写了禁用词"，会把修的人引去改文案。
 * 所以解析范围收窄到第一个连续表格块。 */
const firstTable: string[] = []
for (const line of banSection.split('\n')) {
  if (!/^\s*\|/.test(line)) {
    if (firstTable.length > 0) break // 表格已开始，遇到非表格行即结束
    continue
  }
  firstTable.push(line)
}
yes(firstTable.length >= 3,
  `禁令表格读到了 ${firstTable.length} 行`,
  '少于 3 行（表头+分隔+至少一条禁令）说明表格被改坏或解析漂了')

/* ★ 钉住表头三列的字面值（2026-10-29 第三轮审计 P3-2 残余）。
 *
 * 只锁列数不够：把表头改成 `| 禁用译名 | 正确译名 | 原因 |`（仍是 3 列），
 * 列数断言全绿，但第 3 组从此吃到「原因」列 —— bans 里每条禁令的 fix
 * 变成一句中文解释，而守卫一切照旧绿。实测过：列序打乱后
 * 「受扫描（4）」的名单看着完全正常，骗过去。
 * 所以表头必须逐字钉死：列序漂移直接红，不靠人发现。 */
const HEADER = ['禁用译名', '原因', '正确译名']
const headerCells = (firstTable[0] ?? '').split('|').map((c) => c.trim()).slice(1, -1)
yes(headerCells.length === HEADER.length && HEADER.every((h, i) => headerCells[i] === h),
  `表头三列顺序未变（${headerCells.join(' / ')}）`,
  `期望 [${HEADER.join(' | ')}]，实测 [${headerCells.join(' | ')}]\n`
  + '    列序决定第 3 组是什么：它必须是"正确译名"，否则禁令报错时给人的修法是错的')

interface Ban { term: string; fix: string }
const bans: Ban[] = []
const NOT_MECHANICAL: string[] = []
/* ★ 按 `|` 分割并锁列数 = 3（2026-10-29 第三轮审计 P3-2 残余）。
 *
 * 原正则 `/^\|\s*([^|]+?)\s*\|\s*([^|]*?)\s*\|\s*([^|]+?)\s*\|/` 是
 * **贪婪列位假设**：加一列（`| 禁用译名 | 备注 | 原因 | 正确译名 |`）时，
 * 第 3 组会吃到「原因」列当 fix，bans 数量不变、守卫 7/7 全绿 ——
 * 列序漂移被无声吸收，而 fix 是报错时给人看的"该改成什么"。
 * 审计在 HEAD 版实测这条仍然静默（06236d2 只收窄了行范围，没管列语义）。
 *
 * 改成按 `|` split，非 3 列直接红：列数/列序错了要让人看见，
 * 而不是让它悄悄改变"这条禁令该改成什么"。 */
for (const line of firstTable) {
  const cells = line.split('|').map((c) => c.trim())
  if (cells.length < 2) continue
  const inner = cells.slice(1, cells.length - 1)
  // ★ 列数检查必须在"跳过表头/分隔行"**之前**：我第一版放在后面，
  //   于是加一列只改了表头与分隔行、数据行仍 3 列时，表头和分隔行
  //   被 term==='禁用译名' / /^-+$/ 跳过，断言一次都没跑，守卫全绿 ——
  //   变异验证当场抓到这个假绿（实测 2 例都绿）。现在先查列数再分类。
  yes(inner.length === 3,
    `表格列数正确（3 列）：${(inner[0] ?? '').slice(0, 24)}`,
    `实测 ${inner.length} 列：[${inner.join(' | ')}]\n    加列/改列序会让第 3 列被当成"正确译名"，`
    + `于是禁令报错时给人的修法是错的。要么保持 3 列，要么同步改本文件的解析。`)
  if (inner.length !== 3) continue
  const term = inner[0]
  if (term === '禁用译名' || /^-+$/.test(term)) continue
  const [, , fix] = inner
  if (term.startsWith('`@conditional`')) NOT_MECHANICAL.push(term.replace(/`@conditional`\s*/, ''))
  else bans.push({ term, fix })
}

/* ★ 两侧名单同时显式列出（2026-10-29 第三轮审计 P2-1）。
 *
 * `@conditional` 前缀是**人工标记**，于是有一个单向失效：有人给一条
 * 无条件禁令错加了前缀，它就静默退出扫描，而守卫一切照旧绿。
 * 审计实测过：把 `| Public Viewer |` 改成 `| \`@conditional\` Public Viewer |`
 * 并补一条无害禁令让计数仍 ≥4，守卫输出
 *   ✓ 「Public Viewer」确实未被本守卫扫描（有条件禁用）   ← 为错误排除背书
 * 唯一兜底是下方硬编码的 terms.includes('Public Viewer')，那不是机制。
 *
 * 修法不是"更小心地加前缀"（那还是靠人），而是把**两个名单都打出来**：
 * 谁在被扫、谁没被扫，每条断言都指名。这样错标的结果是"名单里少了一个
 * 词"，看得见；而不是"静默少扫一个词"。配合下面的数量锁，删/加都会红。 */
console.log(`\n== 禁令分拣 ==\n受扫描（${bans.length}）：${bans.map((b) => b.term).join(' / ')}`
  + `\n不扫描（${NOT_MECHANICAL.length}）：${NOT_MECHANICAL.join(' / ')}`)

/* 数量锁：不扫描的必须**恰好 1 条**（endpoint）。写成 `> 0` 的话，
   有人错标一条无条件禁令进来，计数从 1 变 2 也照样绿 —— 那正是
   P2-1 的静默失效。锁成精确值，多一条就红。 */
yes(NOT_MECHANICAL.length === 1 && NOT_MECHANICAL[0] === 'endpoint',
  `不可机械判定的恰好是 endpoint 一条（实测 ${NOT_MECHANICAL.length} 条：${NOT_MECHANICAL.join(' / ')}）`,
  NOT_MECHANICAL.length !== 1
    ? `多出来的是谁？若你新加了有条件禁令，请同步这里与下方 terms 锁；`
      + `若是把无条件禁令错标成 @conditional，那就是 P2-1 的静默失效`
    : `不扫描的应该是 endpoint，实测是 ${NOT_MECHANICAL[0]}`)
for (const t of NOT_MECHANICAL) {
  yes(!bans.some((b) => b.term === t), `「${t}」确实未被本守卫扫描（有条件禁用）`)
}
yes(bans.length >= 4,
  `从 glossary 读到 ${bans.length} 条禁用译名`,
  '少于 4 条说明表格被改坏了，或本文件的解析与 glossary 漂了')

/* ★ fix 列的形状与内容双锁（2026-10-30 第六轮审计 P0-2，第五轮 P2-3 的兜底不够）。
 *
 * 第五轮我加了「fix 必须是英文」，当时以为它是数据行列序漂移的兜底。
 * 第六轮审计构造了第六种形态，把它一并打穿：
 *
 *   ⑥ 数据行「原因/正确译名」两列**对调**，且把原因列**写成英文**
 *      → rc=0，17/17 全绿。
 *      列数仍 3 → 列数断言不响；表头没动 → 表头锁不响；
 *      而「fix 是英文」这条判据的前提（"正确译名不可能是中文"）在这个形态下
 *      恰好被满足 —— 因为吃进来的是一句**英文**的原因说明。
 *      伤害实测（让 Folder 真出现在 locale）：
 *        ✗ en 文案无禁用译名（1 处）
 *            "Open the Folder" → 应用 Product uses Directory, never Folder
 *      修文案的人被指示"把界面文案改成一句英文句子"。
 *
 * 所以「中文能当探针」只在原因列是中文时成立 —— 那不是正交兜底，
 * 是**同一个假设的两次下注**。真正的兜底是把 fix 钉成**具体值**：
 * 正确译名是有限集合，不需要猜。
 *
 * 逐面覆盖（每条都是实测 rc）：
 *   加列 → 数量锁（4 列时该行被 continue 跳过，bans 少一条）
 *   表头换列序 → 表头字面值锁
 *   数据行换列序 + 原因列中文 → badFix（中文探针）
 *   **数据行换列序 + 原因列英文 → 只有具体值锁** */
const EXPECTED_FIX: Record<string, string> = {
  Folder: 'Directory',
  'Match Rule': 'Match conditions',
  'Public Viewer': 'Passer-by',
  datasource: 'Data Source',
}
const fixDrift = bans.filter((b) => EXPECTED_FIX[b.term] !== undefined && b.fix !== EXPECTED_FIX[b.term])
yes(fixDrift.length === 0,
  `每条禁令的"正确译名"是预期值（${fixDrift.length} 条异常）`,
  fixDrift.map((b) => `${b.term}：预期 ${EXPECTED_FIX[b.term]}，实测 ${JSON.stringify(b.fix.slice(0, 60))}`).join('\n    ')
  + '\n    这不是小事：fix 是禁令报错时给人的"该改成什么"。它变成一句英文说明，'
  + '修文案的人就会照着把界面文案改成那句话。')

/* 新增禁令必须同步上面这张表 —— 否则它只受「是英文」那层保护，
   而第六轮已证明后者可被打穿。 */
const unlisted = bans.filter((b) => EXPECTED_FIX[b.term] === undefined)
yes(unlisted.length === 0,
  `没有未经 EXPECTED_FIX 登记的新禁令（${unlisted.length} 条）`,
  `新禁令：${unlisted.map((b) => b.term).join(' / ')} —— 请在 EXPECTED_FIX 里补上它的正确译名。`
  + '只靠「fix 不含中文」那一层兜不住（换列序 + 原因列写英文即可绕过）')

/* 「是英文」这条保留，但降级为**第二道**：它兜的是 EXPECTED_FIX 未登记的词，
   且与具体值锁维度不同（一个查语义值，一个查字符集）。 */
const badFix = bans.filter((b) => !b.fix || /[一-鿿]/.test(b.fix))
yes(badFix.length === 0,
  `每条禁令的"正确译名"都不含中文（${badFix.length} 条异常）`,
  badFix.map((b) => `${b.term} → ${JSON.stringify(b.fix.slice(0, 60))}`).join('\n    ')
  + '\n    fix 吃到中文说明列，多半是表格加列/改列序导致第 3 组不再是"正确译名"')

/* ---- 扫 en locales 的消息值 ----
 *
 * ★ 字面量切分用 TypeScript 官方 scanner，不自己写正则（2026-10-29 第三轮审计 P1-1/P1-2）。
 *
 * 我原来写的是 `STRING_LITERAL_RE = /(["'])((?:(?!\1)[\s\S])*?)\1/g`，审计实测两个洞：
 *
 *  P1-1 转义引号把它切成错段。`"He said \"Match Rule\" in the Folder"`
 *       切出 `He said \` 与 ` in the Folder` 两段 —— **`Match Rule` 整段丢失**。
 *       这不是理论风险：全仓 6 个 locale 文件共 10 处含 `\"`，
 *       `errors.ts:374` 的 `if_literal_value` 是 200+ 字符长文案，尾部整段被丢。
 *
 *  P1-2 反引号模板字符串完全不在字符类里，一个都不进扫描。
 *       当前 locales 里 0 处反引号定值，但同仓库 `src/utils/tplCompletion.ts`
 *       已有 `key: \`...\`` 写法，这个形态不是不可能出现在 locale 值上 ——
 *       而它一旦出现就是**静默零覆盖**，没有任何断言会提醒。
 *
 * 两个洞同源：**手写第二份词法器**。判据的权威在 TS 的词法里，抄一份正则
 * 只会得到一份更窄的近似。所以这里直接调 typescript 的 scanner：
 * `\"` 转义、反引号、注释边界全部由官方解析器判定，我不再猜。
 * （仓库已装 typescript 5.9.3，`tsconfig` 的依赖，不新增运行时负担。）
 *
 * 附带收益：`.vue` 可以直接喂给 scanner。但**别以为它天然安全** ——
 * 第五轮审计实测纠正过我这句话：template 的**属性值**与 `<style>` 的
 * `content` 会被完整切出来扫，只有 template 的**纯文本**不在 AST 中：
 *   `<div title="Match Rule">`   → ["Match Rule"]    会扫到
 *   `.a::before{content:"Match Rule"}` → 同样会扫到
 *   `<p>Match Rule</p>`          → []                不扫
 * 所以 `.vue` 不是"天然不扫"，而是"扫一部分"。真要在 `.vue` 里引用
 * 禁用词去解释（template 属性里），得先想清楚会不会被本守卫判红。 */
const enDir = join(root, 'frontend/src/locales/en')
function walk(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name)
    if (statSync(p).isDirectory()) walk(p, out)
    /* 只收 .ts。第五轮审计实测：`src/locales/en/` 下 45 个文件全是 .ts，
       我原先列的 8 个扩展名（ts|tsx|mts|cts|js|mjs|jsx|vue）是**死代码** ——
       删掉其中 7 个、甚至只留 ts，守卫都照旧 rc=0，没有任何断言看得见。
       死代码比没有更糟：它让人以为"其它形态也被守着"。
       真要支持新扩展名时，先确认那个目录里真有这种文件再加。 */
    else if (name.endsWith('.ts')) out.push(p)
  }
  return out
}

/** 用 TS scanner 取出源码里所有字符串/模板字面量的**值**（不含引号本身）。
 *  key 名（`datasourceEmpty:`）与注释天然不在其中 —— 这是"只扫值不改键"
 *  的作用域保证，不靠细心。
 *
 *  ★ 必须显式收 TemplateHead / TemplateMiddle / TemplateTail（2026-10-29 第五轮审计 P1-1）。
 *    只写 `ts.isStringLiteralLike(n)` 会漏掉**所有带 `${}` 插值的模板字符串**：
 *    实测 kind=16/17/18 三种 isStringLiteralLike 都是 **false**，于是
 *    `` `Pick the ${x} Folder` `` 整段进不了扫描。而且这是**净回归** ——
 *    被它替换掉的手写正则至少还能扫到插值段里的双引号禁用词。
 *    这不是理论风险：`errors.ts:358` / `:382` 已经是带插值的模板值，
 *    目前恰好不含禁用词所以守卫绿；一旦有人在插值的静态段写个 Folder，
 *    就静默放行，而 commit message 声称这个洞已封死。 */
function stringLiterals(code: string): string[] {
  const sf = ts.createSourceFile('probe.ts', code, ts.ScriptTarget.Latest, true)
  const out: string[] = []
  const visit = (n: ts.Node): void => {
    if (ts.isStringLiteralLike(n)
        || n.kind === ts.SyntaxKind.TemplateHead
        || n.kind === ts.SyntaxKind.TemplateMiddle
        || n.kind === ts.SyntaxKind.TemplateTail) {
      out.push((n as ts.StringLiteralLike).text)
    }
    ts.forEachChild(n, visit)
  }
  visit(sf)
  return out
}

/* 自证：四种形态都要切对。这条不是装饰 —— 它钉住 P1-1/P1-2 两个洞
   不再回来：谁把 stringLiterals 换回手写正则、或退回只认
   isStringLiteralLike，对应那条会立刻红。
 *
 * ★ 样本必须含**带插值的模板**（第五轮审计 P3-2 实测的教训）：
 *   我上一版样本只有「双引号转义 / 单引号 / 无插值反引号」，于是把
 *   插值漏扫那个洞原样写进实现，守卫 16/16 全绿 —— 自证的样本集比
 *   实现的能力集窄，就成了洞的掩盖机制。现在补上第四种形态。 */
const SCANNER_SELFTEST = stringLiterals(
  'a: "He said \\"Match Rule\\" in the Folder", b: \'x\','
  + ' c: `Pick the Match Rule`, d: `Pick the ${x} Folder`, e: `a ${x} b "Match Rule" c`',
)
yes(SCANNER_SELFTEST.length === 7
    && SCANNER_SELFTEST[0] === 'He said "Match Rule" in the Folder'
    && SCANNER_SELFTEST[2] === 'Pick the Match Rule'
    && SCANNER_SELFTEST[3] === 'Pick the '
    && SCANNER_SELFTEST[4] === ' Folder'
    // 插值**后面**的静态段也必须收进来：它自己又是一段
    && SCANNER_SELFTEST[5] === 'a '
    && SCANNER_SELFTEST[6] === ' b "Match Rule" c',
  '字面量切分：双引号转义 / 单引号 / 反引号 / **带插值的模板**四种都完整取出',
  `实测切出 ${SCANNER_SELFTEST.length} 段：${JSON.stringify(SCANNER_SELFTEST)}`
  + '\n    插值模板的静态段（TemplateHead/Middle/Tail）必须单独收 ——'
  + ' isStringLiteralLike 对 kind 16/17/18 返回 false')

const hits: string[] = []
for (const file of walk(enDir)) {
  const rel = file.replace(`${root}/`, '')
  for (const body of stringLiterals(readFileSync(file, 'utf8'))) {
    for (const b of bans) {
      // 词形：禁用词本身 + 复数（datasource → datasources）
      const re = new RegExp(`\\b${b.term.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}s?\\b`, 'i')
      if (re.test(body)) hits.push(`${rel}: ${JSON.stringify(body.slice(0, 90))} → 应用 ${b.fix}`)
    }
  }
}
yes(hits.length === 0,
  `en 文案无禁用译名（${hits.length} 处）`,
  hits.slice(0, 10).join('\n    '))

/* ---- 扫 en 用户手册的**正文**（2026-10-30 第六轮审计 P1-1）----
 *
 * ★ glossary.md 第 3 行自称「locale key 与用户手册共用同一套译名」，
 *   而这一句此前**零守卫背书** —— 本守卫只扫 locales。
 *   实测（第六轮，只读 docs/user-manual.en.md，大小写不敏感 + 词边界）：
 *     datasource 36 处（locales 侧 0 处）；**扣除围栏代码块与反引号 URL 后，
 *     正文里实到 27 处** —— 这 27 才是本轮锁住的起算点，36 是未过滤的数。
 *     match rule   1 处（locales 侧 0 处）
 *     folder / public viewer 0 处
 *   也就是说 glossary-bans 报「en 文案无禁用译名（0 处）」的同时，
 *   手册里有 37 处用户可见的同一类问题，且 glossary 对"手册与 locale
 *   共用译名"这件事没有任何机制保证。那句承诺是空的。
 *
 * ★ 为什么手册要单独一组、不并进上面那组：手册不是 TS，
 *   `stringLiterals()` 对它无意义（没有字符串字面量）。手册要按**行**扫，
 *   且它有三类必须豁免的形态：
 *     1. 围栏代码块内 —— 示例命令/JSON 里可能有真实字段名；
 *     2. 反引号包裹的**标识符/路径** —— 实测 `/datasource-presets/{id}/test`
 *        是真实 URL 路径，不是译名，改了接口就坏；
 *     3. zh 手册 —— 禁用词都是英文，中文手册命中只能是误报。
 *   这三条豁免让"扫手册"从"能扫"变成"扫得准"，缺一条就会误报一堆，
 *   然后被人整组关掉。
 *
 * ★ 27 处 datasource 未在本轮修（defer，原因见执行报告）：
 *   它们是分散在 33 章里的正文措辞，逐句改要人工判断语气，
 *   与 typeset 那批一起做更省事。本轮只把**扫描面**建起来，
 *   并修掉那 1 处 `match rule`（自创译名，glossary 明确裁决过）。 */
const enManual = readFileSync(join(root, 'docs/user-manual.en.md'), 'utf8')
function manualProseLines(md: string): { line: number; text: string }[] {
  const out: { line: number; text: string }[] = []
  let inFence = false
  md.split('\n').forEach((text, i) => {
    if (/^\s*```/.test(text)) { inFence = !inFence; return }
    if (inFence) return
    // 反引号包裹的内容整段去掉：那里放的是标识符、路径、命令
    out.push({ line: i + 1, text: text.replace(/`[^`]*`/g, '') })
  })
  return out
}
const manualHits: string[] = []
for (const { line, text } of manualProseLines(enManual)) {
  for (const b of bans) {
    const re = new RegExp(`\\b${b.term.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}s?\\b`, 'i')
    if (re.test(text)) {
      manualHits.push(`user-manual.en.md:${line}  ${text.trim().slice(0, 80)} → 应用 ${b.fix}`)
    }
  }
}
/* 这一条**故意报红**：36 处 datasource 是已知未修项（见上）。
   写成断言 0 处会立刻红，而红的意义是"这批债还在"——
   所以用 count 锁住它的**增长**：修一处减一处可以，变多就说明有人新写了。
   这是"已知债务"与"守卫恒真"之间的折中：不假装已清零，也不放任增长。 */
const manualCount = manualHits.length
yes(manualCount <= 27,
  `手册正文禁用译名未增长（当前 ${manualCount} 处，上限 27 = 2026-10-30 起算点）`,
  `手册里已有 ${manualCount} 处，超过起算的 27 处：\n    ${manualHits.slice(-10).join('\n    ')}`
  + '\n    → 新增的这几处是本该拦住的新用法。'
  + '\n    → 起算点 27 全部是 datasource 一词拼写，逐句改的债记在执行报告里，与 typeset 同批做。')
console.log(`\n== 手册正文禁用译名（已知债务，锁增长）==\n${manualHits.slice(0, 8).join('\n')}`
  + (manualHits.length > 8 ? `\n……共 ${manualHits.length} 处` : ''))

/* 自证：这一组不是恒真的。glossary 被掏空 / 表格解析坏掉时上面已经红，
   这里再钉一条"禁令表真的读到了 4 条具体词"—— 防止将来有人删空表格
   而守卫因为"0 处命中"而全绿。 */
const terms = bans.map((b) => b.term)
yes(terms.includes('Folder') && terms.includes('Match Rule') && terms.includes('Public Viewer') && terms.includes('datasource'),
  `禁令表内容未变（读到：${terms.join(' / ')}）`,
  `当前只读到：${terms.join(' / ')} —— 少一条就说明 glossary 被改坏或本文件解析漂了`)

/* ---- 禁用已废弃的「接口级变量」与 scope='interface' 语义 ---- */
function walkSrcAll(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name)
    if (statSync(p).isDirectory()) walkSrcAll(p, out)
    else if (/\.(ts|mts|vue)$/.test(name)) out.push(p)
  }
  return out
}
const deprecatedHits: string[] = []
const DEPRECATED_SCOPE_PATTERNS: { label: string; re: RegExp }[] = [
  { label: '接口级变量', re: /接口级变量/ },
  { label: "scope='interface'", re: /scope\s*[:=]\s*['"]interface['"]/i },
  { label: 'scope=interface', re: /scope=interface\b/i },
]
for (const file of walkSrcAll(join(root, 'frontend/src'))) {
  const rel = file.replace(`${root}/`, '')
  const lines = readFileSync(file, 'utf8').split('\n')
  lines.forEach((line, idx) => {
    for (const pat of DEPRECATED_SCOPE_PATTERNS) {
      if (pat.re.test(line)) {
        deprecatedHits.push(`${rel}:${idx + 1} [${pat.label}] ${line.trim().slice(0, 100)}`)
      }
    }
  })
}
yes(deprecatedHits.length === 0,
  `frontend/src 无已废弃「接口级变量」或 scope='interface'（${deprecatedHits.length} 处）`,
  deprecatedHits.slice(0, 20).join('\n    '))

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails > 0) process.exit(1)
console.log('全部通过')
