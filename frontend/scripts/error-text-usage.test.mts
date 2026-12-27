/**
 * 错误文案链路守卫（P3 收口之后新增，2026-10-29）。
 *
 * 要拦的是什么：`utils/errorText.ts` 是错误文案的**唯一真源**（message_key →
 * message → detail → 传输层 → 兜底）。任何人新写一处
 * `e?.response?.data?.message || t(...)`，就等于把 `message_key` 这条链绕过去：
 * 英文界面会显示中文 message，而 `error-key-coverage` / `locales-parity` 全绿
 * —— 它们只检查目录与生成物，看不见调用点。
 *
 * 本轮实测过这个洞有多大：P3 修完 `userFacingErrorText` 之后，
 * `src/` 里仍有 21 处直接读 `data.message`，其中 10 处是文案渲染。
 *
 * 判据（按**语义**分两类，不是一刀切）：
 *   1. 出现在 `catch` / 错误处理路径上的 `response?.data?.message` → 必须走真源；
 *   2. 布尔判定（如 `data.detail.includes('key_id')`）与非 axios 的 `data`
 *      （如登录响应的 body）不算违规，但必须显式登记在 ALLOW 里。
 * ALLOW 条目按 `文件:行号` 钉死：行号会漂，所以每条都写「这里为什么可以」；
 * 指向的代码消失时守卫变红，逼人回来删条目（而不是留着腐烂）。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/error-text-usage.test.mts
 */
import { readFileSync, readdirSync, statSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { join, relative, sep } from 'node:path'

let pass = 0
let fails = 0
function yes(cond: boolean, label: string, detail = ''): void {
  if (cond) { pass += 1; console.log(`✓ ${label}`) }
  else { fails += 1; console.error(`✗ ${label}${detail ? `\n    ${detail}` : ''}`) }
}

const ROOT = fileURLToPath(new URL('..', import.meta.url))
const SRC = join(ROOT, 'src')

/** 有意不改的少数几处：每条写清理由。键 = `文件:行号`（行号会参与匹配）。 */
const ALLOW: Record<string, string> = {
  // 登录页：data 来自**登录响应体**（不是 axios error.response），且这一行是
  // `specificErrorText(err) || data?.message` 的兜底尾 —— 真源已经先跑过了。
  'src/views/LoginView.vue:243': '真源之后的二次兜底，非绕过',
  // ⚠️ 2026-10-30 审计 P2-8：原有两条豁免（assetImage / assetLibrary 的 docstring）
  // 指向的都是**注释行** —— 主扫描跳过注释，stale 检查却照认，于是"豁免永远有效"。
  // 两处代码里本来就没有绕过真源的取值，豁免纯属噪音，直接删掉。
}

function walk(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name)
    if (statSync(p).isDirectory()) walk(p, out)
    else if (/\.(ts|vue|mts)$/.test(name) && !name.endsWith('.d.ts')) out.push(p)
  }
  return out
}

/* 形态：`response?.data?.message` / `response.data.message` / `data?.message` / `data.message`。
   故意**不**匹配 `data.messages`（那是正常业务字段）。

   ★ 中间变量形态（2026-10-29 对抗审计 P0-3）：上面这个正则只认"同一行写全"，
   而把取值拆成两行就完全绕过：
       const d = e?.response?.data        ← 正则不匹配（这行没有 .message）
       d?.message || e?.message           ← 也不匹配（d 不是 data）
   实测 `BankOpDialog.vue` 的 errText() 正是这个写法，守卫输出
   "没有绕过真源的错误文案取值（0 处）"—— **假绿**，而那行真的有 e?.message 兜底。
   所以除了行级正则，还要在文件内跟踪「谁被赋成了错误响应体的别名」。 */
const RAW_RE = /(?:response\??\.data\??\.message|(?:^|[^\w.])data\??\.message)(?!\w)/g
/* 形态：`data.error?.message` / `result.error?.message` —— `/template/try` 的形状
   （`{ok:false, error:{code,message,message_en}}`）。
   ⚠️ 2026-10-30 审计 P1：RAW_RE 只认 `.data.message`，这两处（VarInput 的悬浮
   试运行、FunctionLibrary 的试运行告警）一直直接渲染 `message`，英文界面掉中文，
   而守卫报 0 违规。容器名限定为已知的响应包装名，避免把 JS 的 `e.error.message`
   或普通业务对象误伤。 */
const NESTED_ERR_RE = /(?:data|result|resp|response)\s*\??\.\s*error\s*\??\.\s*message(?!\w)/g
/** `const d = e?.response?.data` 一类：记下别名，它后面就是错误响应体。 */
const ALIAS_RE =
  /(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*=\s*[^=]*?\b(?:response|res|err|error|e)\s*\??\.\s*data\b(?!\s*[.[])/

/**
 * 注释行不算调用点。**stale 检查也必须用它**：否则一条注释就能让豁免"永远有效"。
 *
 * ⚠️ 2026-10-30 审计：第一版是 `/^\s*(\/\/|\*|\/\*)/`，三种形态都判错 ——
 *   ① 生成器方法 `*gen() { return e?.response?.data?.message }` 行首是 `*`，
 *      被当成块注释**整行跳过**（漏报）；
 *   ② 行尾注释 `const x = 1 // data.message` 不以注释开头 → 算违规（误报）；
 *   ③ `<!-- data.message -->` 模板注释同理（误报）。
 * 现在按字符扫：引号内不算注释、`/* *\/` 与 `<!-- -->` 跨行带状态、`//` 截断整行。
 * 判据返回**去掉注释后的代码**，调用方拿它做匹配（而不是先判"整行是不是注释"）。
 */
interface ScanState { block: null | '/*' | '<!--' }
function stripComments(line: string, st: ScanState): string {
  let out = ''
  let quote: string | null = null
  let i = 0
  while (i < line.length) {
    if (st.block === '/*') {
      const e = line.indexOf('*/', i)
      if (e < 0) return out
      st.block = null; i = e + 2; continue
    }
    if (st.block === '<!--') {
      const e = line.indexOf('-->', i)
      if (e < 0) return out
      st.block = null; i = e + 3; continue
    }
    const c = line[i]
    const n = line[i + 1]
    if (quote) {
      out += c
      if (c === '\\') { out += n ?? ''; i += 2; continue }
      if (c === quote) quote = null
      i += 1; continue
    }
    if (c === '"' || c === "'" || c === '`') { quote = c; out += c; i += 1; continue }
    if (c === '/' && n === '*') { st.block = '/*'; i += 2; continue }
    if (c === '<' && line.startsWith('<!--', i)) { st.block = '<!--'; i += 4; continue }
    if (c === '/' && n === '/') return out
    out += c; i += 1
  }
  return out
}
/** 把整份源码拆成「去注释后的代码行」（行号不变，跨行注释状态贯穿）。 */
function codeLinesOf(src: string): string[] {
  const st: ScanState = { block: null }
  return src.split('\n').map((l) => stripComments(l, st))
}
const isCommentLine = (line: string) => line.trim() === ''

const hits: string[] = []
for (const abs of walk(SRC).sort()) {
  const file = relative(ROOT, abs).split(sep).join('/')
  if (file === 'src/utils/errorText.ts') continue      // 真源本体
  if (file.startsWith('src/locales/')) continue        // 目录是数据不是代码
  const raw = readFileSync(abs, 'utf8').split('\n')
  const lines = codeLinesOf(raw.join('\n'))
  // 第一遍：收集本文件的 `X = …response.data` 别名。
  // ⚠️ 审计实测的绕过：`const d =` 换行写 `e?.response?.data`，单行正则看不到。
  // 这里补「上一行以 = 结尾、本行才出现 response.data」的形态。
  const aliases = new Set<string>()
  lines.forEach((line, i) => {
    const m = ALIAS_RE.exec(line)
    if (m) { aliases.add(m[1]); return }
    const open = /(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*=\s*$/.exec(line)
    if (open && /\b(?:response|res|err|error|e)\s*\??\.\s*data\b/.test(lines[i + 1] ?? '')) {
      aliases.add(open[1])
    }
  })
  lines.forEach((line, i) => {
    const key = `${file}:${i + 1}`
    // 注释行/docstring 不算调用点（但它们若在 ALLOW 里也照样校验存在性）
    if (isCommentLine(line)) return
    // ① 同行写全的形态
    RAW_RE.lastIndex = 0
    if (RAW_RE.test(line)) {
      RAW_RE.lastIndex = 0
      if (!(key in ALLOW)) hits.push(`${key}  ${line.trim().slice(0, 80)}`)
      return
    }
    // ①b 响应体里的嵌套错误对象：`data.error?.message`
    NESTED_ERR_RE.lastIndex = 0
    if (NESTED_ERR_RE.test(line)) {
      NESTED_ERR_RE.lastIndex = 0
      if (!(key in ALLOW)) hits.push(`${key}（嵌套 error）  ${line.trim().slice(0, 80)}`)
      return
    }
    // ② 别名形态：`d?.message` / `d.message`，其中 d 是本文件收过的别名
    for (const a of aliases) {
      const aliasUse = new RegExp(`(?:^|[^\\w.])${a}\\s*\\??\\.\\s*message(?!\\w)`)
      if (aliasUse.test(line)) {
        if (!(key in ALLOW)) hits.push(`${key}（经别名 ${a}）  ${line.trim().slice(0, 80)}`)
        return
      }
    }
  })
}

yes(hits.length === 0, `没有绕过真源的错误文案取值（${hits.length} 处）`,
  hits.join('\n    '))

const clientSource = readFileSync(join(SRC, 'api/client.ts'), 'utf8')
yes(clientSource.includes('userFacingErrorText(error)'),
  'Axios 响应拦截器通过统一真源解析 message_key，并按 message/detail/传输层顺序回退')
const projectListSource = readFileSync(join(SRC, 'views/ProjectListView.vue'), 'utf8')
yes(projectListSource.includes('specificErrorText(e)'),
  '项目列表错误态走 specificErrorText，保留页面自己的最终兜底')

/* ALLOW 里的条目必须真的还在文件里：否则就是腐烂的豁免。 */
const stale: string[] = []
for (const [key, why] of Object.entries(ALLOW)) {
  const [file, lineNo] = key.split(':')
  const abs = join(ROOT, file)
  let ok = false
  try {
    const rawLines = readFileSync(abs, 'utf8').split('\n')
    const line = codeLinesOf(rawLines.join('\n'))[Number(lineNo) - 1] ?? ''
    // ⚠️ 2026-10-30 审计 P2-8 实测的假绿：条目指向的那一行已经被改成**注释**
    // （`// 走真源…data.message…`），主扫描跳过注释、stale 检查却照认，
    // 于是"豁免仍然有效"。两处必须同一条判据 —— 现在都用 stripComments。
    ok = !isCommentLine(line) && RAW_RE.test(line); RAW_RE.lastIndex = 0
  } catch { /* 文件没了 */ }
  if (!ok) stale.push(`${key}（${why}）`)
}
yes(stale.length === 0, `allowlist ${Object.keys(ALLOW).length} 条都还有效（${stale.length} 条腐烂）`,
  stale.join('\n    '))

/* ★ 自证：注释不能把豁免"救活"。 */
const commentKey = Object.keys(ALLOW).find((k) => {
  const [file, lineNo] = k.split(':')
  const rawLines = readFileSync(join(ROOT, file), 'utf8').split('\n')
  return isCommentLine(codeLinesOf(rawLines.join('\n'))[Number(lineNo) - 1] ?? '')
})
yes(commentKey === undefined, 'allowlist 没有靠注释行成立的条目',
  commentKey ? `${commentKey} 指向注释` : '')

/* ★ 自证（2026-10-30 审计后重写）：六种形态逐一钉死。
   上一版只测 `//`、` * `、`/*` 三种开头，恰好把审计发现的三个错判都漏了。 */
const sc = (src: string) => codeLinesOf(src).map((l) => l.trim())
const selfChecks: Array<[boolean, string]> = [
  [sc('// data.message 说明')[0] === '', '行注释整行剥掉'],
  [sc('/* x\n * data.message\n */').every((l) => !l.includes('data.message')), '块注释中间行剥掉'],
  [!sc('const m = 1 // data.message')[0].includes('data.message'), '行尾注释剥掉、代码保留'],
  [sc('<!-- data.message -->')[0] === '', 'HTML 注释剥掉'],
  [sc('*gen() { return e?.response?.data?.message }')[0].includes('data?.message'),
    '★生成器方法（行首 *）不是注释'],
  [sc('const u = "https://x/data.message"')[0].includes('data.message'),
    '字符串里的 // 不截断'],
]
for (const [ok, label] of selfChecks) yes(ok, `self-check：${label}`)
yes(
  selfChecks.every(([ok]) => ok),
  'self-check：注释判定认行注释/块注释，且不把代码行当注释',
)

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails > 0) { console.log('有断言失败'); process.exit(1) }
console.log('全部通过')
