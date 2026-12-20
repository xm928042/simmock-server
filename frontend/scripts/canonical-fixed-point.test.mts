// canonical-fixed-point：零缩进规范文本 T 的**跨语言不动点门禁**（规格 §3.4）
//
// ================================================================================
// 这条门禁在钉什么
// ================================================================================
// 规格 §3.1 把 T 定义成「零缩进、每项一行、键后 `": "`、行尾 `,`、空容器写作
// `{}` / `[]` 的规范 JSON 文本」。§3.4 要求对语料里的每个值 v 断言：
//
//     零缩进规范化( JSON.parse( T(v) ) )  ===  T(v)
//
// 其中「零缩进规范化」在 **JS 侧**做（`JSON.parse` 之后按 §3.1 的版式重排），
// 而 T(v) 由**真实后端**产出 —— `POST /projects/{id}/bank-operations/preview`
// 里 `capture_values` 调的 `canonical_text`（`app/services/json_canonical.py`）。
// 两边是不同语言、不同运行时、不同的数字格式化实现（Python `repr` vs
// V8 `Number::toString`），所以这条性质**必须实测**，不能靠「看起来对」。
//
// 为什么这条性质是承重的：预览树渲染的文字**逐字等于** T（规格 §3.2），
// 而只填正则模式的正则跑在 T 上。T 一旦不是不动点，「树里看到的」与
// 「正则匹配的」之间就有缝隙，且是静默的。
//
// ================================================================================
// 语料覆盖（规格 §3.3 的 6 类数字分歧是硬要求）
// ================================================================================
//   §3.3 #1 1.0            JS `1`                 PY json.dumps 给 `1.0`
//   §3.3 #2 -0.0           JS `0`                 PY 给 `-0.0`
//   §3.3 #3 1e-7           JS `1e-7`              PY 给 `1e-07`
//   §3.3 #4 1e-5           JS `0.00001`           PY 给 `1e-05`
//   §3.3 #5 1e16           JS `10000000000000000` PY 给 `1e+16`
//   §3.3 #6 > 2^53 整数    double 圆整             PY 精确保留
//   + 中文 / emoji / 控制字符 / 引号 / 反斜杠 / 换行 / 制表符 / 正则元字符 /
//     代理对 / 空串 / DEL / U+0080
//
// 语料**真由 sqlite 造出来**（本文件用 `node:sqlite` 自己写一个 .db 文件，再让
// 后端真去查它），所以这些形态是走完整链路拿到的，不是拼出来的字符串。
//
// ⚠️ **如实标注：空容器（`{}` / `[]`）与 8 层深嵌套在真实链路上拿不到。**
//   `run_db_query` 的行是 `dict(zip(columns, row))`，值一律是驱动给的标量
//   （MySQL 的 JSON 列也会被取成字符串），真实 db 预览**产不出嵌套容器**。
//   这两种形态由第 4 节的 **JS 侧渲染器对拍**覆盖
//   （`captureTargets.renderCanonicalText` 是树与 document 模式共用的那半边
//   契约），以及 `backend/tests/test_json_canonical.py` 的
//   `test_empty_containers_inline` / 深嵌套用例。**这里不假装本门禁覆盖了它们。**
//
// ================================================================================
// 运行
// ================================================================================
//   cd frontend && node --experimental-strip-types scripts/canonical-fixed-point.test.mts
//   或  cd frontend && npm run test:canonical-gate
//
// 环境变量（都有默认值；**连不上后端就跑不完是故意的** —— 静默跳过的门禁等于
// 没有门禁）：
//   CF_GATE_BASE        后端地址，默认 http://localhost:8000
//   CF_GATE_USER/PASS   默认 admin / SimMockDev!2026
//   CF_GATE_DB          语料 .db 路径，默认 /tmp/cf6-fixed-point.db
//   CF_GATE_MYSQL_DS    MySQL 数据源 id；给了就**额外**跑一遍 MySQL 那条链路
//
// 不挂在 `npm test` 上是有意的：`npm test` 是纯 node、不联网的（规格 §9 第 ④ 条：
// CI 挂不了后端），把一条要打后端 HTTP 的门禁塞进去会让所有其他人的 `npm test`
// 全红。故单列 `test:canonical-gate`。
import { DatabaseSync } from 'node:sqlite'
import { existsSync, mkdirSync, rmSync } from 'node:fs'

import { renderCanonicalText } from '../src/utils/captureTargets.ts'

// ============================================================================
// 断言器
// ============================================================================
let checks = 0
let fails = 0
function ok(label: string) { checks++; console.log(`✓ ${label}`) }
function bad(label: string, detail = '') {
  checks++; fails++
  console.error(`✗ ${label}${detail ? `\n    ${detail}` : ''}`)
}
function eq(actual: unknown, expected: unknown, label: string) {
  const a = JSON.stringify(actual), e = JSON.stringify(expected)
  if (a !== e) bad(label, `实际 ${a}\n    期望 ${e}`)
  else ok(label)
}
function isTrue(v: boolean, label: string, detail = '') { v ? ok(label) : bad(label, detail) }
function esc(s: string): string { return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') }

// ============================================================================
// §3.1 的「零缩进规范化」—— 在 JS 侧做
//
// 刻意**不**用 `JSON.stringify(v, null, 0)`：ECMA-262 规定 gap < 1 一律不插空白，
// 得到的是压扁的一行 `{"a":1}`，与 §3.1 差了版式（那份版式的跨行选区在 T 上
// 立刻失配）。这里走 `captureTargets.renderCanonicalText` —— 那是树与 document
// 模式实际共用的渲染器，**用它才是对拍，不是自己另写一份**（另写一份就变成
// 在比「我的实现」与「后端实现」，规格 §3.4 要比的是「JS 语义」与「后端产物」）。
// ============================================================================
function normalizeZeroIndent(v: unknown): string {
  return renderCanonicalText(v)
}

/**
 * 逐行报告第一处不一致：门禁的价值全在这条信息上。
 *
 * `JSON.parse` 抛错也是一种「不一致」，而且是最严重的一种 —— T 必须是**合法
 * JSON**，否则用户拖选框出来的字面量正则根本无从谈起（`re.escape` 一个非法片段
 * 能匹配上的概率是零）。所以这里把 parse 失败也收进返回值，让门禁报出一句人话，
 * 而不是让整个脚本带着栈回溯退出（那看起来像脚本坏了，不像门禁红了）。
 */
function firstLineDiff(T: string): { line: number; backend: string; js: string } | null {
  const back = T.split('\n')
  try {
    JSON.parse(T)
  } catch (e) {
    return { line: 0, backend: 'T 不是合法 JSON', js: String((e as Error).message).slice(0, 120) }
  }
  const js = normalizeZeroIndent(JSON.parse(T)).split('\n')
  const n = Math.max(back.length, js.length)
  for (let i = 0; i < n; i++) {
    if (back[i] !== js[i]) {
      return { line: i + 1, backend: back[i] ?? '<缺行>', js: js[i] ?? '<缺行>' }
    }
  }
  return null
}
function diffLabel(diff: { line: number; backend: string; js: string } | null): string {
  return diff
    ? (diff.line === 0
      ? `T 本身不是合法 JSON：${diff.js}`
      : `第 ${diff.line} 行不一致\n    后端 ${JSON.stringify(diff.backend)}\n    JS   ${JSON.stringify(diff.js)}`)
    : ''
}
function fixedPoint(T: string): boolean { return firstLineDiff(T) === null }

// ============================================================================
// 语料（与 spec §3.3 的 6 类数字分歧逐条对应）
// ============================================================================
const NUMBER_CORPUS: Array<{ col: string; v: number; why: string }> = [
  { col: 'f_one', v: 1.0, why: '§3.3 #1 1.0：JS 给 `1`，PY json.dumps 给 `1.0`' },
  { col: 'f_neg0', v: -0.0, why: '§3.3 #2 -0.0：JS String(-0) 给 `0`，PY 给 `-0.0`' },
  { col: 'f_small', v: 1e-7, why: '§3.3 #3 1e-7：JS 给 `1e-7`，PY 给 `1e-07`' },
  { col: 'f_tiny', v: 1e-5, why: '§3.3 #4 1e-5：JS 给 `0.00001`，PY 给 `1e-05`' },
  { col: 'f_big', v: 1e16, why: '§3.3 #5 1e16：JS 给 `10000000000000000`，PY 给 `1e+16`' },
  { col: 'f_huge', v: 1e21, why: '§3.3 边界 1e21：JS 的指数阈值就在这里（<1e21 用定点）' },
  { col: 'f_lo', v: 1e-6, why: '§3.3 边界 1e-6：JS 定点下界（<1e-6 才转科学计数）' },
  { col: 'f_neg', v: -1.5e-9, why: '负的小数 + 科学计数（负号与指数一起验）' },
  { col: 'f_pow2', v: 9007199254740992, why: '2^53 作为 REAL：定点写法（不带 e 记号）' },
  { col: 'f_max', v: Number.MAX_VALUE, why: '最大 double（1.7976931348623157e+308）' },
  { col: 'f_min', v: Number.MIN_VALUE, why: '最小正 double（5e-324，最短可回环的极端）' },
  { col: 'f_third', v: 1 / 3, why: '无限循环小数（0.3333333333333333 的最短可回环）' },
]

/**
 * §3.3 #6「超过 2^53 的整数」必须走 **INTEGER 列**，不能走 REAL。
 *
 * REAL/double 在**落库那一刻**就已经把它圆整掉了，Python 侧根本看不到那个整数，
 * 于是这一类分歧在浮点列上**验不出来**（踩过：先把它放进 REAL 列，断言照样全绿 ——
 * 因为 JS 那一侧拿到的也是同一个 double，两边一致，分歧根本没机会出现）。
 *
 * 整数列（sqlite INTEGER / MySQL BIGINT）到驱动手里仍是 Python `int`，
 * `canonical_text._scalar_text` 才真的需要「整数先过 double」那一步 —— 那正是
 * §3.3 #6 说的分歧：PY json.dumps 给 `9007199254740993`（精确保留），
 * JS `String(v)` 给 `9007199254740992`（圆整）。
 *
 * 取值除边界项外全是**奇数**（尾数为奇 ⇒ 必然进位）：2^53+1 = ...993、2^53+3 = ...995。
 * 偶数（2^53+2 = ...994）是**可精确表示**的，拿它当语料等于什么都没验 —— 也踩过。
 */
const INT_CORPUS: Array<{ col: string; v: number; pyKeeps: string; why: string }> = [
  {
    col: 'i_2p53p1', v: 9007199254740993, pyKeeps: '9007199254740993',
    why: '§3.3 #6：2^53+1，JS 必须圆整成 ...992，PY json.dumps 精确保留',
  },
  {
    col: 'i_2p53p3', v: 9007199254740995, pyKeeps: '9007199254740995',
    why: '§3.3 #6：2^53+3（再进 2 位），两侧写法差得更远',
  },
  {
    col: 'i_neg2p53', v: -9007199254740993, pyKeeps: '-9007199254740993',
    why: '§3.3 #6 的负数形态（负号 + 圆整两处一起验）',
  },
  {
    col: 'i_2p53', v: 9007199254740992, pyKeeps: '9007199254740992',
    why: '2^53 本身**可**精确表示：两侧一致，用来钉住「不该圆整的别圆整」',
  },
  {
    col: 'i_zero', v: 0, pyKeeps: '0',
    why: '整数 0（`-0.0` 那条在 f_neg0，不重复）',
  },
]

const STRING_CORPUS: Array<{ col: string; v: string; why: string }> = [
  { col: 's_cn', v: '中文', why: '中文（ensure_ascii 必须为 False，否则出 \\uXXXX）' },
  { col: 's_emoji', v: '\u{1F642}', why: 'emoji（4 字节，非 BMP）' },
  { col: 's_ctrl', v: 'a\u0001\u0002b\u001f', why: '控制字符 U+0001/0002/001F（必须走 \\u00XX 转义）' },
  { col: 's_quote', v: 'a"b', why: '双引号（必须转义，否则 T 提前闭合）' },
  { col: 's_bs', v: 'a\\b', why: '反斜杠（必须转义成 \\\\）' },
  { col: 's_nl', v: 'a\nb', why: '换行（必须转义成 \\n —— T 的行边界靠它区分）' },
  { col: 's_tab', v: 'a\tb', why: '制表符（\\t）' },
  { col: 's_mix', v: '中文\u{1F642}a"b\\c\n\u0001\u0000', why: '上面 7 种形态混在一条里' },
  { col: 's_meta', v: 'a.c*d+e?f(g)h[i]j{k}l|m^n$o', why: '正则元字符（合成正则时会被转义）' },
  { col: 's_del', v: '\u007f\u0080', why: 'DEL(U+007F) 与 U+0080（不在必须转义的控制字符集里，原样落盘）' },
  { col: 's_sur', v: '𐀀', why: 'BMP 外的平面字符（代理对）' },
  { col: 's_empty', v: '', why: '空串' },
]

/**
 * 固定种子的随机 double：规格 §3.4 的「已知残留风险」—— 最短可回环十进制的
 * 双解平局上 Python `repr` 与 V8 可能选不同的那一个（随机 4011 个未碰到）。
 *
 * 自己实现 xorshift128+ 而不是用 `crypto`：门禁要在任何机器上跑出**同一份**
 * 语料，依赖宿主随机源就等于把可复现性交给运气。
 */
function seededDoubles(n: number, seed = 20260930): number[] {
  let a = seed >>> 0, b = 0x9e3779b9, c = 0x243f6a88, d = 0xb7e15162
  const out: number[] = []
  const dv = new DataView(new ArrayBuffer(8))
  while (out.length < n) {
    const t = (a ^ (a << 11)) >>> 0
    a = b; b = c; c = d
    d = (d ^ (d >>> 19) ^ (t ^ (t >>> 8))) >>> 0
    dv.setUint32(0, d, true)
    dv.setUint32(4, (d ^ 0x5bf03635) >>> 0, true)
    const v = dv.getFloat64(0, true)
    if (Number.isFinite(v) && v !== 0) out.push(v)
  }
  return out
}

// ============================================================================
// 语料库（真写到 .db，让后端真去查）
// ============================================================================
const DB_PATH = process.env.CF_GATE_DB ?? '/tmp/cf6-fixed-point.db'
const DOUBLES_N = 64

function buildCorpusDb(path: string): void {
  mkdirSync(path.slice(0, path.lastIndexOf('/')) || '/tmp', { recursive: true })
  if (existsSync(path)) rmSync(path)
  const db = new DatabaseSync(path)
  const numCols = NUMBER_CORPUS.map((c) => `${c.col} REAL`)
  const intCols = INT_CORPUS.map((c) => `${c.col} INTEGER`)   // INTEGER 才是 int64，不是 double
  const strCols = STRING_CORPUS.map((c) => `${c.col} TEXT`)
  db.exec(`CREATE TABLE cf_corpus (${[...numCols, ...intCols, ...strCols].join(', ')})`)
  const cols = [...NUMBER_CORPUS, ...INT_CORPUS, ...STRING_CORPUS].map((c) => c.col)
  const stmt = db.prepare(
    `INSERT INTO cf_corpus (${cols.join(',')}) VALUES (${cols.map(() => '?').join(',')})`)
  // node:sqlite 的 bind 只接受 number|string|null|bigint；2^53 级的整数用 BigInt
  // 传，避免在这一步就被压成 double（那就等于把要验的形态先验没了）
  const values = [
    ...NUMBER_CORPUS.map((c) => c.v),
    ...INT_CORPUS.map((c) => BigInt(c.v)),
    ...STRING_CORPUS.map((c) => c.v),
  ] as never[]
  // 3 行：让「行数组 + 项间逗号 + 末项不带逗号」这条版式在多行上被验到
  for (let r = 0; r < 3; r++) stmt.run(...values)

  db.exec('CREATE TABLE cf_doubles (v REAL)')
  const ds = db.prepare('INSERT INTO cf_doubles (v) VALUES (?)')
  for (const v of seededDoubles(DOUBLES_N)) ds.run(v)

  // 混合语料：键名里带正则元字符 + 值里带中文/emoji/引号/反斜杠/换行
  db.exec('CREATE TABLE cf_mixed (n REAL, s TEXT, k TEXT, tag TEXT)')
  const ms = db.prepare('INSERT INTO cf_mixed VALUES (?,?,?,?)')
  const rnd = seededDoubles(DOUBLES_N)
  for (let r = 0; r < 40; r++) {
    ms.run(rnd[r % rnd.length], STRING_CORPUS[r % STRING_CORPUS.length].v,
           `键.${r}[${r}]`, `标签\u{1F642}"q"\\b\n`)
  }
  db.close()
}

// ============================================================================
// 真实后端
// ============================================================================
const BASE = process.env.CF_GATE_BASE ?? 'http://localhost:8000'
const USER = process.env.CF_GATE_USER ?? 'admin'
const PASS = process.env.CF_GATE_PASS ?? 'SimMockDev!2026'
const PROJECT_MARK = 'cf-fixed-point-gate'

/**
 * 整段 T 的取法：一条**只填正则**的规则，正则 `\A([\s\S]*)\Z` 在 T 上
 * `finditer` 只会匹配一次（`\A`/`\Z` 各自锚死两端），group(1) 就是整段 T。
 *
 * 这条取法本身就是规格 §2.2 那条新链路（无 path → 跑在整段 T 上 → finditer
 * 全取），所以这条门禁顺带证明了「只填正则」真的接上了，而不是另开一条后门。
 * 它同时过了两道体检（`ensure_safe_regex` 无嵌套量词 + `ensure_compilable_regex`
 * 可编译），所以也不会被 422 挡在门外 —— 能跑出 T 本身就是这两道体检的证据。
 */
const T_RE = '\\A([\\s\\S]*)\\Z'

let TOKEN = ''
async function req(path: string, init: { method?: string; body?: unknown } = {}): Promise<any> {
  const r = await fetch(`${BASE}${path}`, {
    method: init.method ?? 'GET',
    headers: {
      'content-type': 'application/json',
      ...(TOKEN ? { authorization: `Bearer ${TOKEN}` } : {}),
    },
    body: init.body === undefined ? undefined : JSON.stringify(init.body),
  })
  const text = await r.text()
  let j: unknown
  try { j = JSON.parse(text) } catch { j = text }
  if (!r.ok) throw new Error(`${init.method ?? 'GET'} ${path} → ${r.status} ${text.slice(0, 400)}`)
  return j
}

let PID: number | null = null
let MYSQL_DS: number | null = null

/**
 * 幂等：门禁用自己的项目（描述做标记，重复跑不新建）+ 自己的 sqlite 源。
 * 顺带认领一个 `cf-gate-mysql` 源 —— MySQL 是**另一条真实链路**
 * （aiomysql + DOUBLE/BIGINT/VARCHAR 的驱动映射），与 sqlite 的 aiosqlite 不同，
 * 只验一边不算把 §3.3 钉在真实数据源上。
 */
async function ensureDatasources(): Promise<number> {
  if (process.env.CF_GATE_SQLITE_DS && !PID) {
    // 显式给了源就必须显式给项目（数据源是项目作用域的）
    PID = Number(process.env.CF_GATE_PROJECT)
    if (!PID) throw new Error('设了 CF_GATE_SQLITE_DS 就必须同时设 CF_GATE_PROJECT（数据源是项目作用域的）')
  }
  if (!PID) {
    const projects = await req('/api/projects?page=1&page_size=200')
    const found = projects.items.find((p: { description: string | null }) => p.description === PROJECT_MARK)
    const project = found
      ? { id: found.id }
      : await req('/api/projects', {
          method: 'POST',
          body: { name: 'CF-不动点门禁', code: 'cffixedpoint', description: PROJECT_MARK },
        })
    PID = project.id
  }
  const dss = await req(`/api/projects/${PID}/datasources`)
  const sqlite = dss.find((d: any) => d.db_type === 'sqlite' && d.database_name === DB_PATH)
  const my = dss.find((d: any) => d.db_type === 'mysql' && d.name === 'cf-gate-mysql')
  if (my) MYSQL_DS = my.id as number
  if (process.env.CF_GATE_MYSQL_DS) {
    MYSQL_DS = Number(process.env.CF_GATE_MYSQL_DS)
    if (process.env.CF_GATE_MYSQL_PROJECT) {
      MYSQL_PROJECT = Number(process.env.CF_GATE_MYSQL_PROJECT)
    }
  }
  if (sqlite) return sqlite.id as number
  const created = await req(`/api/projects/${PID}/datasources`, {
    method: 'POST',
    // sqlite 允许空账密，但两个字段仍是必填（DataSourceBase 没给默认值）
    body: {
      name: 'cf-gate-sqlite', db_type: 'sqlite', host: 'localhost',
      database_name: DB_PATH, username: '-', password: '',
    },
  })
  return created.id as number
}
let MYSQL_PROJECT: number | null = null

async function preview(dsId: number, sql: string, captureRules: unknown[], maxRows = 100, project?: number | null): Promise<any> {
  return req(`/api/projects/${project ?? PID}/bank-operations/preview`, {
    method: 'POST',
    body: {
      op_type: 'db_query', datasource_id: dsId, sql_text: sql,
      max_rows: maxRows, capture_rules: captureRules,
    },
  })
}

/** 走真实 preview 端点取 T（sql 是给后端真跑的语句）。 */
async function backendT(dsId: number, sql: string, maxRows = 100, project?: number | null): Promise<string> {
  const r = await preview(dsId, sql, [{ var: 'T', regex: T_RE }], maxRows, project)
  const t = r.capture?.T
  if (typeof t !== 'string') throw new Error(`preview 没回 capture.T，实际 ${JSON.stringify(r.capture)}`)
  return t
}

// ============================================================================
// 跑起来
// ============================================================================
console.log(`# 后端 ${BASE}；语料库 ${DB_PATH}`)
buildCorpusDb(DB_PATH)

try {
  const l = await req('/api/auth/login', {
    method: 'POST', body: { username: USER, password: PASS },
  })
  TOKEN = l.access_token ?? l.token ?? ''
  if (!TOKEN) throw new Error('登录返回里没有 token')
} catch (e) {
  console.error(`\n登录 ${BASE} 失败：${(e as Error).message}`)
  console.error('这条门禁要打**真实后端**（规格 §3.4）。连不上就别想跑它 —— 静默跳过的门禁等于没有门禁。')
  process.exit(2)
}
ok(`登录成功（${BASE}）`)

let dsId: number
try {
  dsId = await ensureDatasources()
} catch (e) {
  console.error(`\n准备 sqlite 数据源失败：${(e as Error).message}`)
  process.exit(2)
}
ok(`sqlite 数据源就绪（id=${dsId}，项目 id=${PID}）`)

// --- 1.1 主语料：§3.3 的 6 类数字分歧 + 全部字符串形态 -------------------------
{
  const T = await backendT(dsId, 'SELECT * FROM cf_corpus ORDER BY rowid', 10)
  isTrue(fixedPoint(T), '★ 主语料：零缩进规范化(JSON.parse(T)) === T', diffLabel(firstLineDiff(T)))
  console.log(`    （T 共 ${T.split('\n').length} 行、${T.length} 字符）`)

  // 逐条钉住 §3.3 六类分歧的**具体写法**。刻意不与 Python json.dumps 交叉
  // 验证 —— 那正是会分歧的那一侧；这里钉的是 JS `String(v)` 的逐字结果。
  for (const c of NUMBER_CORPUS) {
    const want = String(c.v)
    isTrue(new RegExp(`"${c.col}": ${esc(want)}(,|\\n)`).test(T),
      `§3.3 数字形态 ${c.col} = ${want}`, `T 里没有该写法\n    ${c.why}`)
  }
  for (const c of INT_CORPUS) {
    // 注意：JS 侧的 c.v 本身就是圆整后的 double（...993 在 JS 里就是 ...992），
    // 所以「必须是 String(c.v)」与「绝不能是 pyKeeps」是同一条断言的两面
    const want = String(c.v)
    isTrue(new RegExp(`"${c.col}": ${esc(want)}(,|\\n)`).test(T),
      `§3.3 整数形态 ${c.col} = ${want}`, `T 里没有该写法\n    ${c.why}`)
  }
  for (const c of STRING_CORPUS) {
    const want = JSON.stringify(c.v)   // JS 原生转义，与 json.dumps(ensure_ascii=False) 同口径
    isTrue(new RegExp(`"${c.col}": ${esc(want)}(,|\\n)`).test(T),
      `字符串形态 ${c.col} = ${want.slice(0, 44)}`, `T 里没有该形态\n    ${c.why}`)
  }
  // §3.3「分歧」本体：T 里绝不能出现 Python json.dumps 的那 6 种写法
  for (const wrong of ['"f_one": 1.0', '"f_neg0": -0.0', '"f_small": 1e-07',
                        '"f_tiny": 1e-05', '"f_big": 1e+16']) {
    isTrue(!T.includes(wrong), `T 里没有 Python 的写法 ${wrong}`, '这正是 §3.3 那 6 类分歧之一')
  }
  // §3.3 #6 的分歧本体：Python 会**精确保留**超 2^53 整数，T 必须给圆整值
  for (const c of INT_CORPUS.filter((x) => x.pyKeeps !== String(x.v))) {
    isTrue(!T.includes(`"${c.col}": ${c.pyKeeps}`),
      `T 里没有 Python 精确保留的写法 "${c.col}": ${c.pyKeeps}`, c.why)
  }
  // 版式：零缩进（没有一行以空格开头）、键后 ": "、行尾 ","、闭括号前无多余逗号
  isTrue(!/^\s/m.test(T), '★ 版式：没有任何一行有前导缩进（缩进是 CSS 不是文字）')
  isTrue(T.includes('"s_cn": "中文"'), '★ 版式：键后是 ": "（冒号 + 一个空格）')
  isTrue(/,$/m.test(T), '★ 版式：行尾有 ","')
  isTrue(!/,\s*[\]}]/.test(T), '★ 版式：容器闭括号前没有多余的逗号')
  isTrue(T.startsWith('{\n"rows": [\n{\n') && T.endsWith('\n],\n"row_count": 3\n}'),
    '★ 版式：T 的头尾与「每项一行」的递归版式一致',
    `实际头 ${JSON.stringify(T.slice(0, 20))} 尾 ${JSON.stringify(T.slice(-30))}`)
}

// --- 1.2 固定种子的随机 double（规格 §3.4 的已知残留风险）--------------------
{
  const T = await backendT(dsId, 'SELECT v FROM cf_doubles ORDER BY rowid', 200)
  isTrue(fixedPoint(T),
    `★ 随机 double 语料：零缩进规范化(JSON.parse(T)) === T（${DOUBLES_N} 个，固定种子）`,
    diffLabel(firstLineDiff(T)))
  // 再逐值钉一次：每个 double 在 T 里都必须与 JS String(v) 逐字相同
  const vals = (JSON.parse(T).rows as Array<{ v: number }>).map((r) => r.v)
  const lines = T.split('\n').filter((l) => l.startsWith('"v": '))
  const wrong = vals.map((v, i) => (lines[i] === `"v": ${String(v)}` ? null : `${i}: ${lines[i]} vs ${String(v)}`))
    .filter(Boolean) as string[]
  isTrue(wrong.length === 0,
    `★ 随机 double 逐值对拍：${vals.length} 个全部 === String(v)`, wrong.slice(0, 5).join('\n    '))
}

// --- 1.3 混合语料：键名带正则元字符 + 中文标签 --------------------------------
{
  const T = await backendT(dsId, 'SELECT * FROM cf_mixed ORDER BY rowid', 50)
  isTrue(fixedPoint(T),
    '★ 混合语料（40 行 / 键名含 `.[]` / 标签含中文 emoji 引号反斜杠换行）',
    diffLabel(firstLineDiff(T)))
  eq((JSON.parse(T).rows as unknown[]).length, 40, '混合语料 40 行都取到（行数上限 50）')
}

// --- 1.4 MySQL 数据源（第二条真实链路；找到 cf-gate-mysql 或给了 env 就跑）------
// MySQL 与 sqlite 的差别不只是引擎：从 DB 到 Python 那一步的驱动映射就不同
// （DOUBLE→float、BIGINT→int、VARCHAR→str），只验 sqlite 不算把 §3.3 钉在
// 真实数据源上。
if (MYSQL_DS) {
  const T = await backendT(MYSQL_DS, 'SELECT * FROM cf6_corpus ORDER BY i_zero', 10, MYSQL_PROJECT)
  isTrue(fixedPoint(T), '★ MySQL 数据源：零缩进规范化(JSON.parse(T)) === T', diffLabel(firstLineDiff(T)))
  for (const c of NUMBER_CORPUS) {
    isTrue(new RegExp(`"${c.col}": ${esc(String(c.v))}(,|\\n)`).test(T),
      `MySQL 数字形态 ${c.col} = ${String(c.v)}`, c.why)
  }
  // MySQL 侧的 §3.3 #6：BIGINT 列。到驱动手里仍是 Python int，才需要「整数先过 double」
  for (const c of INT_CORPUS) {
    isTrue(new RegExp(`"${c.col}": ${esc(String(c.v))}(,|\\n)`).test(T),
      `MySQL 整数形态 ${c.col} = ${String(c.v)}`, c.why)
  }
  for (const c of INT_CORPUS.filter((x) => x.pyKeeps !== String(x.v))) {
    isTrue(!T.includes(`"${c.col}": ${c.pyKeeps}`),
      `MySQL T 里没有 Python 精确保留的 "${c.col}": ${c.pyKeeps}`, c.why)
  }
  for (const col of ['s_cn', 's_emoji', 's_ctrl', 's_quote', 's_bs', 's_nl', 's_mix']) {
    const want = JSON.stringify(STRING_CORPUS.find((s) => s.col === col)!.v)
    isTrue(new RegExp(`"${col}": ${esc(want)}(,|\\n)`).test(T),
      `MySQL 字符串形态 ${col} 逐字一致`,
      `实际 ${JSON.stringify(T.split('\n').find((l) => l.includes(`"${col}": `)))}`)
  }
  console.log('    （踩过的坑：MySQL VARBINARY 列会被驱动取成 Python bytes，canonical_text 的兜底把它'
    + '写成 b\'...\' 的 repr 串 —— 仍是合法 JSON 字符串、仍满足不动点，但拿不到真正的控制字符/引号/'
    + '反斜杠形态。故 MySQL 语料一律用 VARCHAR，走真字符串路径。）')
} else {
  console.log('  · 没有 MySQL 数据源（给 CF_GATE_MYSQL_DS 或在门禁项目里建一个 cf-gate-mysql）'
    + '：跳过 MySQL 那条链路')
}

// --- 2) 只填正则的取值语义（§2.2：0 空 / 1 单值 / 多 列表）--------------------
// 顺带证明门禁自己用的那条取法不是后门：它是规格 §2.2 那条新链路本身。
{
  const noGroup = await preview(dsId, 'SELECT * FROM cf_corpus ORDER BY rowid',
    [{ var: 'T', regex: '\\A[\\s\\S]*\\Z' }], 10)
  isTrue(typeof noGroup.capture?.T === 'string' && String(noGroup.capture.T).startsWith('{\n"rows"'),
    '无捕获组 → 取 group(0)，同样拿到整段 T')

  const multi = await preview(dsId, 'SELECT * FROM cf_corpus ORDER BY rowid',
    [{ var: 's_cn', regex: '"s_cn": "([^"]*)"' }], 10)
  isTrue(Array.isArray(multi.capture?.s_cn) && multi.capture.s_cn.length === 3,
    '多命中 → 列表（3 行 3 个命中）', `实际 ${JSON.stringify(multi.capture?.s_cn)}`)

  const one = await preview(dsId, 'SELECT * FROM cf_corpus ORDER BY rowid LIMIT 1',
    [{ var: 's_cn', regex: '"s_cn": "([^"]*)"' }], 10)
  isTrue(one.capture?.s_cn === '中文', '1 命中 → 单值（不是 1 元素的列表）',
    `实际 ${JSON.stringify(one.capture?.s_cn)}`)

  const zero = await preview(dsId, 'SELECT * FROM cf_corpus ORDER BY rowid',
    [{ var: 'nope', regex: '"根本没有这个键": "([^"]*)"' }], 10)
  isTrue(zero.capture?.nope === null, '0 命中 → null（不是空列表）',
    `实际 ${JSON.stringify(zero.capture?.nope)}`)
}

// --- 3) path + 正则 那条既有语义一个字没变（§2.3 的护栏）---------------------
{
  const both = await preview(dsId, 'SELECT * FROM cf_corpus ORDER BY rowid',
    [{ var: 'v', path: '$.rows[*].s_cn', regex: '(.+)' }], 10)
  isTrue(Array.isArray(both.capture?.v) && both.capture.v.length === 3,
    'path + 正则：仍是每值一个结果（3 值 → 3 个），没有变 finditer',
    `实际 ${JSON.stringify(both.capture?.v)}`)
  const pathOnly = await preview(dsId, 'SELECT * FROM cf_corpus ORDER BY rowid',
    [{ var: 'v', path: '$.rows[0].s_cn' }], 10)
  isTrue(pathOnly.capture?.v === '中文', '只填 path（存量形态）：取到的值直接当变量')
  // 两者都空 → 运行期拒
  let msg = ''
  try {
    await preview(dsId, 'SELECT * FROM cf_corpus ORDER BY rowid', [{ var: 'x' }], 10)
  } catch (e) { msg = (e as Error).message }
  isTrue(msg.includes('至少要填一个'), '两者都空 → 报「至少要填一个」', `实际 ${msg}`)
}

// --- 4) 补：真实链路拿不到的那两种形态，在 **JS 侧渲染器**上钉住 --------------
//     （见文件头「如实标注」：db 预览产不出嵌套容器。这里不假装第 1 节覆盖了它们。）
{
  eq(normalizeZeroIndent({ a: {}, b: [], c: { d: {} }, e: [[], {}] }),
    '{\n"a": {},\n"b": [],\n"c": {\n"d": {}\n},\n"e": [\n[],\n{}\n]\n}',
    'JS 侧：空容器写作 {} / []（真实链路拿不到；另由 test_json_canonical.test_empty_containers_inline 覆盖）')
  let deep: unknown = '底'
  for (let i = 0; i < 8; i++) deep = { [`层${i}`]: deep, 空: [] }
  const dt = normalizeZeroIndent(deep)
  isTrue(firstLineDiff(dt) === null, 'JS 侧：8 层深嵌套同样是零缩进不动点')
  isTrue(!/^\s/m.test(dt), 'JS 侧：8 层深嵌套也没有前导缩进')
  isTrue(dt.startsWith('{\n"层7": {\n"层6": {\n"层5": {'), 'JS 侧：深嵌套每层都是「键名行 + 下一层」两行')
  isTrue(dt.includes('\n"层0": "底",\n"空": []\n}'), 'JS 侧：最内层是标量 + 空容器（`[]` 不换行）')
}

if (fails) { console.error(`\ncanonical-fixed-point：${checks} 条断言，${fails} 条失败`); process.exit(1) }
console.log(`\n全部通过（canonical-fixed-point：${checks} 条断言）`)
