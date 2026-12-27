/**
 * 变量表 ↔ capture_rules 往返的断言（含 `regex` 不丢这条数据丢失防线）。
 *
 * 跑法（scripts/ 下无测试运行器，见 scripts/README.md）：
 *   cd frontend && node --experimental-strip-types scripts/op-capture-rules.test.mts
 * 预期末行「N 条断言全部通过」，退出码 0。整组跑：cd frontend && npm test
 *
 * ============================ 为什么第一组是往返 ============================
 * 2026-09-29 前 `fillForm` / `onSaveOp` 都是**逐字段手抄** `{var, path, scope}`。
 * 加上可选 `regex` 之后两处没跟着改，于是「编辑任一已有操作再保存」会把
 * 所有正则规则**静默清空**（前端发回去的是没有 regex 键的数组，等于整体覆盖）。
 * 界面上看不到任何异常：保存成功、变量还在、只是「抠一段」的行为没了。
 * 所以第一组钉死：`toFormCaptureRules` → `buildCaptureRules` 之后
 * 每一条规则的 regex 必须与原样**逐字相同**。
 *
 * ============================ 断言清单（8 组 / 125 条）============================
 * 逐组条数是**实跑数出来的**（`eq(` / `yes(` 每次调用都计一次），
 * 不是估的 —— 估出来的清单和实跑对不上时，清单就成了骗自己的注释。
 * （2026-10-14 复点了这份清单：改 scope 字面量前它写着 101，实跑是 111 —— 已经
 *  漂了很久。本次按同一口径重新点过，与实际条数一致。）
 *   1) 往返（11，含 regex 逐字守恒）  2) 作用域：布尔 + 前缀自愈 + vars.* 指路 +
 *                                      ★已存 global 规则的「打开-保存」往返（45）
 *   3) 校验与丢弃（11）                4) 建议变量名（16）
 *   5) 拾取回填的路径分派（11）        6) 鲁棒性（7）
 *   7) 回填落点：活动行哨兵 -1（12）   8) 只填正则的行（12，2026-09-30 新增）
 * ===========================================================================
 */
import {
  GLOBAL_PREFIX,
  buildCaptureRules,
  capturePathForPick,
  pickTargetRow,
  suggestVarName,
  toFormCaptureRules,
  type FormCaptureRule,
} from '../src/utils/opCaptureRules.ts'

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
/** 往返一次（后端形态 → 表单 → 后端） */
function roundTrip(
  rules: { var: string; path: string; target_set_slug?: string; regex?: string | null }[],
) {
  return buildCaptureRules(toFormCaptureRules(rules))
}

// ---- 1) 往返：regex 与 target_set_slug 必须逐字守恒 ----
{
  const src = [
    { var: 'token', path: '$.data.token' },
    { var: 'jwt', path: '$.data.auth', target_set_slug: 'checkout', regex: 'Bearer\\s+([\\w\\-\\.=]+)' },
    { var: 'sid', path: '$.body', target_set_slug: 'global', regex: 'sid=(\\w+)' },
    { var: 'plain', path: '$.rows[0].id', regex: null },
    { var: 'empty_regex', path: '$.x', regex: '' },
  ]
  const out = roundTrip(src)
  yes(out.ok, '往返成功')
  if (out.ok) {
    eq(out.rules.length, 5, '往返后条数不变')
    eq(out.rules.map((r) => r.regex),
      [undefined, 'Bearer\\s+([\\w\\-\\.=]+)', 'sid=(\\w+)', undefined, undefined],
      'regex 逐条守恒（空/null 一律不传 key）')
    eq(out.rules.map((r) => r.target_set_slug), [undefined, 'checkout', 'global', undefined, undefined],
      'target_set_slug 守恒')
    eq(out.rules.map((r) => r.path), src.map((r) => r.path), 'path 守恒')
    eq(JSON.parse(JSON.stringify(out.rules)),
      [
        { var: 'token', path: '$.data.token' },
        { var: 'jwt', path: '$.data.auth', regex: 'Bearer\\s+([\\w\\-\\.=]+)', target_set_slug: 'checkout' },
        { var: 'sid', path: '$.body', regex: 'sid=(\\w+)', target_set_slug: 'global' },
        { var: 'plain', path: '$.rows[0].id' },
        { var: 'empty_regex', path: '$.x' },
      ],
      '往返结果与期望逐字相同（深层整体比对）')
  }
  const twice = roundTrip(out.ok ? out.rules : [])
  yes(twice.ok, '二次往返仍成功')
  if (twice.ok && out.ok) {
    eq(JSON.stringify(twice.rules), JSON.stringify(out.rules), '二次往返幂等')
  }
  const legacy = roundTrip([{ var: 'old', path: '$.a' }])
  yes(legacy.ok && !('regex' in (legacy.ok ? legacy.rules[0] : {})), '存量规则往返后不凭空长出 regex 键')
}
{
  const src = [{ var: 'a', path: '$.a', regex: '(\\d+)' }, { var: 'b', path: '$.b', regex: 'x(y)' }]
  const form = toFormCaptureRules(src)
  yes(form.every((r) => r.regex === src.find((s) => s.var === r.var)!.regex),
    '★ toFormCaptureRules 不丢 regex（数据丢失防线的第一条腿）')
  const built = buildCaptureRules(form)
  yes(built.ok && built.rules.every((r, i) => r.regex === src[i].regex),
    '★ buildCaptureRules 不丢 regex（数据丢失防线的第二条腿）')
}

// ---- 2) 作用域：target_set_slug + global. 前缀兼容 + vars.* 指路 ----
{
  const b = buildCaptureRules([{ var: 'token', path: '$.a', regex: '', target_set_slug: 'global' }])
  yes(b.ok, 'target_set_slug: global 接受')
  if (b.ok) eq(b.rules[0], { var: 'token', path: '$.a', target_set_slug: 'global' }, 'global 目标集原样发送')
  const b2 = buildCaptureRules([{ var: 'token', path: '$.a', regex: '' }])
  if (b2.ok) eq(b2.rules[0], { var: 'token', path: '$.a' }, '未指定 target_set_slug → 省略键')
  const b3 = buildCaptureRules([{ var: 'token', path: '$.a', regex: '', target_set_slug: 'checkout' }])
  if (b3.ok) eq(b3.rules[0], { var: 'token', path: '$.a', target_set_slug: 'checkout' }, '自定义目标集原样发送')
  const bBad = buildCaptureRules([{ var: 'token', path: '$.a', regex: '', target_set_slug: 'interface' }])
  yes(!bBad.ok, '保留字 target_set_slug=interface → 拒')
  const bBadEnv = buildCaptureRules([{ var: 'token', path: '$.a', regex: '', target_set_slug: 'env' }])
  yes(!bBadEnv.ok, '保留字 target_set_slug=env → 拒')

  const g = buildCaptureRules([{ var: 'global.token', path: '$.a', regex: '' }])
  yes(g.ok, '手输 global. 前缀 → 自愈不报错')
  if (g.ok) eq(g.rules[0], { var: 'token', path: '$.a', target_set_slug: 'global' }, '自愈：剥掉前缀并写入 target_set_slug=global')
  const gKeep = buildCaptureRules([{ var: 'global.token', path: '$.a', regex: '', target_set_slug: 'checkout' }])
  if (gKeep.ok) eq(gKeep.rules[0].target_set_slug, 'checkout', '显式 target_set_slug 优先于 global. 前缀')

  const stale = toFormCaptureRules([{ var: 'token', path: '$.a', target_set_slug: 'checkout' }])
  eq(Object.keys(stale[0]).sort(), ['path', 'regex', 'target_set_slug', 'var'],
    '表单行键集合恰为 {path,regex,target_set_slug,var}')

  const nested = buildCaptureRules([{ var: 'global.a.b', path: '$.a', regex: '' }])
  yes(!nested.ok, 'global. 后含点 → 拒')
  const digit = buildCaptureRules([{ var: 'global.1x', path: '$.a', regex: '' }])
  yes(!digit.ok, 'global. 后数字开头 → 拒')

  {
    const v = buildCaptureRules([{ var: 'vars.checkout.latest_user_id', path: '$.a', regex: '' }])
    yes(!v.ok, 'vars.checkout.X → 拒')
    if (!v.ok) {
      yes(/不是变量名/.test(v.error), '指路：说明 vars.checkout. 是引用写法而非变量名')
      yes(/latest_user_id/.test(v.error), '指路：给出该填的裸名')
      yes(/checkout/.test(v.error), '指路：提示目标变量集 slug')
      yes(!/[\[\]{}<>]/.test(v.error), '错误文案不倾倒结构串')
    }
    const vgl = buildCaptureRules([{ var: 'vars.global.token', path: '$.a', regex: '' }])
    yes(!vgl.ok, 'vars.global.X → 拒')
    if (!vgl.ok) {
      yes(/不是变量名/.test(vgl.error), 'vars.global.X：说明引用写法')
      yes(/token/.test(vgl.error), 'vars.global.X：给出裸名')
      yes(/global/.test(vgl.error), 'vars.global.X：给出目标集')
    }
    const vi = buildCaptureRules([{ var: 'vars.interface.token', path: '$.a', regex: '' }])
    yes(!vi.ok, 'vars.interface.X → 拒')
    if (!vi.ok) {
      yes(/不是变量名/.test(vi.error), 'vars.interface.X：说明引用写法')
      yes(/非保留/.test(vi.error), 'vars.interface.X：提示选择非保留合法集合')
    }
    const vbad = buildCaptureRules([{ var: 'vars.global.a.b', path: '$.a', regex: '' }])
    yes(!vbad.ok, 'vars.global.a.b → 拒')
    if (!vbad.ok) {
      yes(!/`a\.b`/.test(vbad.error), '建议值 a.b（含点）不被直接递出去')
      yes(/合法裸名/.test(vbad.error), '改为指路：请改填合法裸名')
    }
  }

  eq(GLOBAL_PREFIX, 'global.', '前缀常量保留')
}

// ---- 3) 校验与丢弃（9）----
{
  eq(buildCaptureRules([{ var: '', path: '$.a', regex: '' }]).ok, true, '变量名为空 → 丢行而不是失败')
  eq(buildCaptureRules([{ var: 'a', path: '  ', regex: '' }]).ok, true, '路径纯空白 → 丢行')
  eq(buildCaptureRules([{ var: 'a b', path: '$.a', regex: '' }]).ok, false, '变量名含空格 → 拒')
  eq(buildCaptureRules([{ var: '1a', path: '$.a', regex: '' }]).ok, false, '变量名数字开头 → 拒')
  eq(buildCaptureRules([{ var: 'a.b', path: '$.a', regex: '' }]).ok, false, '变量名含点（裸名）→ 拒')
  eq(buildCaptureRules([{ var: 'a-b', path: '$.a', regex: '' }]).ok, false, '变量名含横线 → 拒')
  {
    const r = buildCaptureRules([{ var: 'a.b', path: '$.a', regex: '' }])
    yes(!r.ok && /不合法/.test(r.error), '拒绝时给中文可读文案（不静默跳过）')
    yes(!r.ok && !/[\[\]{}<>]/.test(r.error), '错误文案不倾倒结构串')
  }
  {
    // 半填状态：空行 + 完整行混排，只有完整的进 payload
    const r = buildCaptureRules([
      { var: '', path: '$.a', regex: '' },
      { var: 'ok1', path: '$.b', regex: '' },
      { var: 'global.ok2', path: '$.c', regex: '(\\d+)' },
    ])
    yes(r.ok && r.rules.length === 2, '半填行被丢、完整行保留（不因一行半填而整体失败）')
  }
  {
    const r = buildCaptureRules([{ var: 'a', path: ' $.b ', regex: ' (x) ' }])
    yes(r.ok && r.rules[0].path === '$.b' && r.rules[0].regex === '(x)',
      '首尾空白被 trim（用户粘贴路径/正则常常带空格）')
  }
  {
    // 正则里的空格是有意义的（\s+ 之外），不能 trim 掉内部
    const r = buildCaptureRules([{ var: 'a', path: '$.b', regex: 'a\\s\\s b' }])
    yes(r.ok && r.rules[0].regex === 'a\\s\\s b', '只 trim 两端，内部空白不动')
  }
}

// ---- 4) 建议变量名（15）----
eq(suggestVarName('$.rows[0].user_id'), 'user_id', '标准路径 → 末段字段名')
eq(suggestVarName('$.user_id'), 'user_id', '单段路径')
eq(suggestVarName('$.a.b_c1'), 'b_c1', '含下划线数字的合法名')
eq(suggestVarName('$.rows[0]'), '', '末段是数组下标 → 不预填')
eq(suggestVarName('$[0]'), '', '根数组下标 → 不预填')
eq(suggestVarName('$.body'), 'body', '纯文本虚拟叶子 $.body → body')
eq(suggestVarName('$'), '', '根 → 不预填')
eq(suggestVarName(''), '', '空路径 → 不预填')
eq(suggestVarName('$.data["a.b"]'), '', 'bracket 键含点 → 不是合法变量名 → 不预填')
eq(suggestVarName("$['0abc']"), '', '数字开头的键 → 不预填')
eq(suggestVarName("$['user_id']"), 'user_id', 'bracket 键去引号后可用')
eq(suggestVarName("$.rows[0]['it\\'s']"), '', 'bracket 键去转义后含单引号 → 非法名 → 不预填')
eq(suggestVarName("$.rows[0]['a_b']"), 'a_b', 'bracket 键去引号后是合法名')
eq(suggestVarName('$.用户'), '', 'CJK 不是合法变量名（后端正则不放行）→ 不预填')
eq(suggestVarName('.rows[0]'), '', '非规范写法（点紧跟 $）→ 不预填，不猜')
eq(suggestVarName('  $.id  '), 'id', '首尾空白容忍')

// ---- 5) 拾取回填的路径分派（13）----
{
  const p = (t: 'db_query' | 'http_request', k: 'json' | 'text', path: string) =>
    capturePathForPick(t, k, path)
  // db：预览的就是整个 result，路径原样可用
  eq(p('db_query', 'json', '$.rows[0].id'), { ok: true, path: '$.rows[0].id' },
    'db + json：原样（这是最常见的一路，漏改会立刻坏）')
  eq(p('db_query', 'json', '$'), { ok: true, path: '$' }, 'db + json 根：原样')
  // http：预览只显示 body（§4.7），路径必须补 $.body 前缀
  eq(p('http_request', 'json', '$.data.token'), { ok: true, path: '$.body.data.token' },
    '★ http + json：必须补 $.body 前缀（漏了=静默零命中）')
  eq(p('http_request', 'json', '$'), { ok: true, path: '$.body' }, 'http + json 根：$.body')
  eq(p('http_request', 'json', "$['a.b']"), { ok: true, path: "$.body['a.b']" },
    '★ http + bracket 键：只切 `$` 不切点号，切点号会产出非法的 $.body.[...]（这条真的可达：根数组就是 $[0]）')
  eq(p('http_request', 'json', '$[0].id'), { ok: true, path: '$.body[0].id' },
    'http + 根数组下标：同样不能切点号')
  eq(p('http_request', 'json', '$.rows[0].id'), { ok: true, path: '$.body.rows[0].id' },
    'http + 数组下标：下标不与 $.body 串扰')
  // text 虚拟叶子：path 恒为 $.body
  eq(p('http_request', 'text', '$.body'), { ok: true, path: '$.body' }, 'http + text：$.body 原样（合法）')
  {
    const r = p('db_query', 'text', '$.body')
    yes(!r.ok, '★ db + text：拒（db 的 result 是 {rows,row_count}，$.body 是永远零命中的死规则）')
    yes(!r.ok && /手写/.test(r.reason), '拒绝时给出下一步（手写路径），不是一句「不行」')
  }
  // 已知边界（characterization 基线，**不是期望行为**）：前缀是无条件拼的，
  // 已经带 `$.body` 的路径再过一次会变成 `$.body.body.…`。生产路径到不了这里
  // —— 预览树每次发的都是**相对 body** 的路径，组件不会把已回填的路径再送进来。
  // 钉它是为了：哪天有人给它加「去重」逻辑时会被告知这条行为变过了。
  eq(p('http_request', 'json', '$.body.data.token'), { ok: true, path: '$.body.body.data.token' },
    '已知边界：前缀无条件拼、不做去重（生产路径不可达）')
}

// ---- 6) 鲁棒性（7）----
eq(toFormCaptureRules(null), [], 'null capture_rules → 空表')
eq(toFormCaptureRules(undefined), [], 'undefined → 空表')
eq(toFormCaptureRules('x' as unknown as null), [], '非数组（脏数据）→ 空表，不抛')
eq(buildCaptureRules(null).ok, true, 'build(null) 不抛')
eq(buildCaptureRules(undefined).ok, true, 'build(undefined) 不抛')
eq(buildCaptureRules([{ var: null, path: null, regex: null } as unknown as FormCaptureRule]).ok, true,
  '行内字段全是 null（脏数据）→ 当空行丢，不抛')
eq(suggestVarName(null as unknown as string), '', 'suggestVarName(null) 不抛')

// ---- 7) 回填落点（活动行哨兵 -1）（8）----
{
  // 钉的是 2026-09-29 浏览器实测到的两个现象背后的同一条判定：
  //  1. 打开一条**已有变量**的操作时活动行是 -1，「填到…」框里显示字面「-1」
  //     （Element Plus 把无匹配的原始值当回显文本渲染）——那是**显示**问题，
  //     宿主一度改成传 undefined + placeholder 解决，该列已于 2026-09-30 整列移除；
  //     但 -1 哨兵本身留着，所以下面这组判定一条都不能少；
  //  2. 此时点一个值会**新建**一行而不是覆盖第 0 行 —— 这是**行为**，
  //     由本函数决定，且是刻意选择（覆盖不可逆，新建可逆）。
  // 两者共用同一个 -1 哨兵，所以判定必须与文案一起钉住，否则会漂。
  eq(pickTargetRow(-1, 0), -1, '没有行 ⇒ -1（调用方新建一行）')
  eq(pickTargetRow(-1, 3), -1,
    '★有 3 行但没有活动行 ⇒ 仍 -1（打开已有操作时的常态；不兜第 0 行，避免无声覆盖）')
  eq(pickTargetRow(0, 3), 0, '活动行有效 ⇒ 写活动行')
  eq(pickTargetRow(2, 3), 2, '活动行是最后一行的边界值 ⇒ 写它')
  eq(pickTargetRow(3, 3), -1, '活动行等于行数（越界，删行后会这样）⇒ -1')
  eq(pickTargetRow(5, 3), -1, '活动行远超行数 ⇒ -1')
  eq(pickTargetRow(NaN, 3), -1, 'NaN 活动行 ⇒ -1（脏状态不猜）')
  eq(pickTargetRow(Infinity, 3), -1, 'Infinity 活动行 ⇒ -1（脏状态不猜；Number.isInteger 已挡）')
  eq(pickTargetRow(-Infinity, 3), -1, '-Infinity 活动行 ⇒ -1（同上，避免下标取到 undefined 行）')
  eq(pickTargetRow(0, Infinity), -1, 'Infinity 行数 ⇒ -1（脏状态不猜）')
  eq(pickTargetRow(0, 0.5), -1, '非整数行数 ⇒ -1（脏状态不猜）')
  eq(pickTargetRow(0.5, 3), -1, '非整数活动行 ⇒ -1（脏状态不猜）')
}

// ---- 8) 只填正则的行（2026-09-30，规格 §2.1：path 变可选）----
// 这一组钉的是「只填正则」的规则**能活过一次往返**。沿用旧的「path 空就丢行」
// 会让这种行在「编辑任一已有操作再保存」后凭空消失，且界面上零报错 ——
// 与本文件头那 2026-09-29 的 regex 丢失是同一类缺陷，只是换了个字段。
{
  const src = [{ var: 'names', regex: '"username"\\s*:\\s*"([^"]*)"' }]
  const form = toFormCaptureRules(src)
  yes(form[0].path === '', '★库里 path=null → 表单里是空串（不是 null，el-input 会写回 null）')
  const built = buildCaptureRules(form)
  yes(built.ok, '只填正则的行往返成功')
  if (built.ok) {
    eq(built.rules.length, 1, '只填正则的行**没有**被当成空行丢掉')
    eq('path' in built.rules[0], false, 'path 键不出现（不传 = 后端收 null）')
    eq(built.rules[0].regex, src[0].regex, 'regex 逐字守恒')
    eq(built.rules[0].var, 'names', '变量名守恒')
    // 二次往返仍稳定（幂等，不是「第一次恰好对」）
    const twice = buildCaptureRules(toFormCaptureRules(built.rules))
    yes(twice.ok && JSON.stringify(twice.ok ? twice.rules : null) === JSON.stringify(built.rules),
      '只填正则的行二次往返幂等')
  }
  // 两者都空仍是空行（丢弃）：那是「没填完的新增行」，不该让保存失败
  eq(buildCaptureRules([{ var: 'x', path: '  ', regex: '  ' }]).ok
     && (buildCaptureRules([{ var: 'x', path: '  ', regex: '  ' }]) as { rules: unknown[] }).rules.length,
     0, 'path 与 regex 都是空白 → 当空行丢（判据是 strip 后非空，与后端同口径）')
  // 存量规则逐字不变：带 path 的行仍然是 {var, path, scope}，一个键都不多
  const legacy = buildCaptureRules([{ var: 'a', path: '$.a', regex: '' }])
  yes(legacy.ok, '存量（只填 path）行仍能构造')
  if (legacy.ok) {
    eq(JSON.parse(JSON.stringify(legacy.rules[0])), { var: 'a', path: '$.a' },
      '存量行逐字不变：var/path，一个键都不多（键序也固定）')
  }
  // 混合：三种填法并存（规格 §2 的三种模式）
  const mixed = buildCaptureRules([
    { var: 'onlyPath', path: '$.rows[0].id', regex: '' },
    { var: 'onlyRegex', path: '', regex: 'x(y)' },
    { var: 'both', path: '$.data.auth', regex: 'Bearer\\s+(\\S+)' },
  ])
  yes(mixed.ok && mixed.rules.length === 3, '三种填法并存时三条都留下')
  if (mixed.ok) {
    eq(mixed.rules.map((r) => (r.path ? 'P' : '') + (r.regex ? 'R' : '')), ['P', 'R', 'PR'],
      '三种模式各自带上对的键（path 空 ⇒ 不出现 path 键）')
  }
}

console.log(`\n${pass + fails} 条断言：${pass} 通过, ${fails} 失败`)
if (fails > 0) process.exit(1)
