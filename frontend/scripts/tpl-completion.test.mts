// vars. 家族补全的纯逻辑。判据全是字符串运算，抽出来才能在没有 jsdom /
// 没有 monaco 的 node 里守住（本仓 scripts/*.test.mts 的既有打法）。
//
// 跑法：cd frontend && node --experimental-strip-types scripts/tpl-completion.test.mts
// 预期末行「全部通过（tpl-completion：N 条断言）」，退出码 0。
//
// ============================ 断言清单 ============================
//   matchVarsPrefix         18 条（root / namespace / members / 让路）
//   buildVarsNamespaceSeeds 10 条（两个层级都提示 + token==='vars' 必须补点的陷阱）
//   buildGlobalVarSeeds     16 条（过滤 / 说明回退 / sortText 分组 / value 不出现）
//   typedReplaceRange        5 条（区间算术，含 1-based 列边界）
//   vars.interface 家族     11 条（members(interface)/namespace 分流、global 不退化、让路）
//   buildInterfaceVarSeeds  12 条（过滤 / detail 点明接口级 / 空名单）
//   合计 72 条（2026-10-14 按实跑重点过；以末行实测为准）
// =================================================================
import { SOURCE_AUTO } from '../src/utils/varSource.ts'
import {
  matchVarsPrefix,
  memberExprAt,
  buildVarsNamespaceSeeds,
  buildGlobalVarSeeds,
  buildInterfaceVarSeeds,
  buildRootTemplateVarSeeds,
  typedReplaceRange,
  GLOBAL_VAR_PREFIX,
  INTERFACE_VAR_PREFIX,
  type BankVarMeta,
} from '../src/utils/tplCompletion.ts'

let fails = 0
let checks = 0
function eq(actual: unknown, expected: unknown, label: string) {
  checks++
  const a = JSON.stringify(actual)
  const b = JSON.stringify(expected)
  if (a !== b) {
    fails++
    console.error(`✗ ${label}\n    期望 ${b}\n    实得 ${a}`)
  }
}

// ---- matchVarsPrefix：分支判定 ----
{
  const m = (s: string) => matchVarsPrefix(s)
  // root / namespace 级：还在打命名空间
  eq(m('vars'), { level: 'namespace', typed: '' }, "'vars' → namespace")
  eq(m('vars.'), { level: 'namespace', typed: '' }, "'vars.' → namespace")
  eq(m('vars.g'), { level: 'namespace', typed: 'g' }, "'vars.g' → namespace typed=g")
  eq(m('vars.gl'), { level: 'namespace', typed: 'gl' }, "'vars.gl' → namespace")
  eq(m('vars.global'), { level: 'namespace', typed: 'global' }, "'vars.global'（无点）→ 仍是 namespace")
  eq(m('vars.globalX'), { level: 'namespace', typed: 'globalX' }, "'vars.globalX' → namespace")
  // members 级：该列变量名了
  eq(m('vars.global.'), { level: 'members', ns: 'global', typed: '' }, "'vars.global.' → members(global) 空 typed")
  eq(m('vars.global.a'), { level: 'members', ns: 'global', typed: 'a' }, "'vars.global.a' → members(global) typed=a")
  eq(m('vars.global.auth_to'), { level: 'members', ns: 'global', typed: 'auth_to' }, "部分变量名 → members(global)")
  // 让路：不是 vars 家族 / 标识符已断
  eq(m('myvars.global.'), null, "'myvars.' 不是 vars 家族")
  eq(m('varsx.global.'), null, "'varsx' 不是 vars 家族")
  eq(m('request.vars'), null, "表达式中间的不算")
  eq(m('vars.global.au '), null, "typed 含空格 → 表达式已往下走，让路")
  eq(m('vars.global.au + 1'), null, "含运算符 → 让路")
  eq(m('vars.global.au"'), null, "含引号 → 让路")
  eq(m(''), null, "空串 → null")
  // 末尾 token 语义：与既有 request. 分支一致（TemplateEditor.vue:297 取末尾词）
  eq(m('x + vars.global.au'), { level: 'members', ns: 'global', typed: 'au' }, "表达式末尾的 vars.global.au 仍命中")
  eq(m('json_parse(b).vars'), null, "函数调用链尾部的 vars 不是命名空间")
}

// ---- buildVarsNamespaceSeeds：两个层级 + 「token==='vars' 必须补点」的陷阱 ----
{
  // 2026-10-13：namespace 级提示 **interface 与 global 两项**（两个层级，不是一项）。
  // 旧实现只提示 global，那时这里断的是 length===1。
  // 2026-10-14：接口级的名字由 `bank` 改名为 `interface`（与后端硬切同步）。
  const labelsOf = (token: string) => buildVarsNamespaceSeeds(token).map((x) => x.label)
  eq(labelsOf('vars.'), ['interface', 'global'], "两个层级都提示，interface 在前")
  eq(labelsOf('vars.g'), ['interface', 'global'], "还在打 'g' 时也两项都提示")
  // 陷阱：token 正好是 'vars'（还没打点）时，插进去必须自带点，
  // 否则会得到 'varsglobal' / 'varsinterface' 这种坏串
  const at = (token: string, label: string) =>
    buildVarsNamespaceSeeds(token).find((x) => x.label === label)!
  eq(at('vars', 'interface').insertText, '.interface', "token='vars' → interface 必须补点")
  eq(at('vars', 'global').insertText, '.global', "token='vars' → global 必须补点")
  eq(at('vars.', 'global').insertText, 'global', "token='vars.' → 不补点")
  eq(at('vars.g', 'global').insertText, 'global', "token='vars.g' → 不补点（g 会被区间替换掉）")
  eq(at('vars.', 'interface').filterText, 'interface', "filterText 锚在全名上")
  // sortText 让 interface 排前：用户刚配完前后置步骤就来写模板，接口级更可能是他想要的
  eq(at('vars.', 'interface').sortText! < at('vars.', 'global').sortText!, true, "interface 排在 global 前")
  // detail 必须说清两个层级的差别，否则用户不知道挑哪个
  eq(/接口级/.test(at('vars.', 'interface').detail || ''), true, "interface 的 detail 点明接口级")
  eq(/项目级/.test(at('vars.', 'global').detail || ''), true, "global 的 detail 点明项目级")
}

// ---- buildGlobalVarSeeds ----
{
  // ⚠️ user_id 的 description 必须是 null：下面那条断言「无 description + 自动写入
  // → 标注来源」的**前提就是它没有 description**。若照 brief 初稿写成
  // '当前用户'，这条与 auth_token 那条（有 description → 用作 detail）就互相矛盾：
  // 任何「description 优先」的实现都不可能同时满足两者。（实现侧的口径见
  // buildGlobalVarSeeds 的注释：detail 回退链 description → source。）
  //
  // (b) 类型必须是 `BankVarMeta & { value?: string }` 且 auth_token 真带 value：
  //     「种子里不出现 value」那条（下面 :117）要承重，夹具里就得**有** value
  //     可漏。纯 BankVarMeta 时任何回归写出的 `value: v.value` 都是 undefined，
  //     而 JSON.stringify 会丢掉 undefined 属性 —— 那条断言会恒绿，等于没守。
  const VARS: (BankVarMeta & { value?: string })[] = [
    { name: 'auth_token', description: '登录态 token', source: '手动', value: 'sk-live-abc' },
    { name: 'auth_expired', description: null, source: '手动' },
    { name: 'user_id', description: null, source: SOURCE_AUTO },
  ]
  const labels = (typed: string) => buildGlobalVarSeeds(VARS, typed).map((s) => s.label)

  eq(labels(''), ['auth_expired', 'auth_token', 'user_id'], "空 typed → 全量（排序后）")
  eq(labels('auth'), ['auth_expired', 'auth_token'], "前缀过滤")
  eq(labels('auth_t'), ['auth_token'], "更短前缀")
  eq(labels('nope'), [], "无匹配 → 空列表（不是崩）")

  // 排序：手动维护的排在接口写回的前面（写回项是运行时副产品）
  const sorted = buildGlobalVarSeeds(VARS, '')
  eq(sorted[0].sortText?.startsWith('0_'), true, "首位是手动的（sortText 0_ 前缀）")
  eq(sorted[sorted.length - 1].sortText?.startsWith('1_'), true, "末位是自动写入的（1_ 前缀）")

  // detail 回退链：有 description 用它；没有则按 source 给一句话
  const byName = Object.fromEntries(buildGlobalVarSeeds(VARS, '').map((s) => [s.label, s]))
  eq(byName['auth_token'].detail, '登录态 token', "有 description → 用作 detail")
  eq(byName['auth_expired'].detail, '全局变量', "无 description + 手动 → 回退「全局变量」")
  eq(byName['user_id'].detail, '全局变量（来自接口写回）', "无 description + 自动写入 → 标注来源")
  eq(byName['auth_token'].documentation, '登录态 token', "documentation 同步给（hover 也吃它）")
  eq(byName['auth_expired'].documentation, undefined, "无 description 时 documentation 为 undefined")

  // filterText 必须是全名：monaco 默认按光标处单词过滤，而区间只覆盖 typed
  eq(byName['auth_token'].filterText, 'auth_token', "filterText 锚全名，规避前缀过滤空集")
  eq(byName['auth_token'].insertText, 'auth_token', "insertText 是全名（区间只替换 typed 那段）")
  eq(byName['auth_token'].kind, 'Variable', "kind=Variable")

  // 安全：value 永不进种子。夹具刻意带 value: 'sk-live-abc'（见上文 (b)），
  // 这样将来真有人写出 `value: v.value` 这条会红 —— 而不是被 JSON.stringify
  // 丢掉 undefined 后恒绿。（BankVarMeta 本身仍无 value 字段，这是结构性保证；
  // 本断言守的是「有人把 value 接进种子对象」那条路。）
  eq(JSON.stringify(buildGlobalVarSeeds(VARS, '')).includes('sk-'), false, "种子里不出现 value")

  // 常量
  eq(GLOBAL_VAR_PREFIX, 'vars.global.', "前缀常量")
}

// ---- typedReplaceRange：区间算术 ----
{
  // monaco 列是 1-based；光标在第 10 列时，前 3 个字符占 7/8/9 列
  eq(typedReplaceRange(3, 10, 'abc'), { startLineNumber: 3, startColumn: 7, endLineNumber: 3, endColumn: 10 }, "typed='abc' → 替换 7..10")
  eq(typedReplaceRange(3, 10, ''), { startLineNumber: 3, startColumn: 10, endLineNumber: 3, endColumn: 10 }, "空 typed → 零宽区间")
  eq(typedReplaceRange(1, 1, ''), { startLineNumber: 1, startColumn: 1, endLineNumber: 1, endColumn: 1 }, "行首零宽")
  eq(typedReplaceRange(1, 2, 'a'), { startLineNumber: 1, startColumn: 1, endLineNumber: 1, endColumn: 2 }, "单字符 → 起点不低于 1")
  // 防御：typed 比列还长（理论上不该发生）时不允许算出 0 或负列
  eq(typedReplaceRange(1, 1, 'abc').startColumn, 1, "越界时起点钳到 1")
}

// ---- vars.interface：接口级变量的联想（2026-10-13 新增，2026-10-14 改名）-----
// interface 与 global 是两个层级：interface 是挂在**当前接口**上的变量（本接口的
// 持久值 + 本次请求期捕获），global 是项目级落库变量。判据必须分别认出，不能只认一个。
{
  const m = (t: string) => matchVarsPrefix(t)
  // members 级：该列接口级变量名了
  eq(m('vars.interface.'), { level: 'members', ns: 'interface', typed: '' }, "'vars.interface.' → members(interface)")
  eq(m('vars.interface.latest_user_id'), { level: 'members', ns: 'interface', typed: 'latest_user_id' },
     "'vars.interface.latest_user_id' → members(interface) 全名")
  eq(m('vars.interface.la'), { level: 'members', ns: 'interface', typed: 'la' }, "部分名 → members(interface)")
  // namespace 级：还在打 interface 这个词本身
  eq(m('vars.interface'), { level: 'namespace', typed: 'interface' }, "'vars.interface'（无点）→ namespace")
  eq(m('vars.i'), { level: 'namespace', typed: 'i' }, "'vars.i' → namespace")
  eq(m('vars.in'), { level: 'namespace', typed: 'in' }, "'vars.in' → namespace")
  // global 仍须照旧判成 members(global)——不能因为加了 interface 就退化
  eq(m('vars.global.'), { level: 'members', ns: 'global', typed: '' }, "global 不受影响")
  eq(m('vars.global.au'), { level: 'members', ns: 'global', typed: 'au' }, "global 部分名不受影响")
  // 让路：属性访问 / 非 vars 家族 / 含空格
  eq(m('json_parse(b).vars.interface.'), null, "属性访问仍让路")
  eq(m('myvars.interface.'), null, "非 vars 家族让路")
  eq(m('vars.interface.a '), null, "typed 含空格让路")
}

// ---- buildInterfaceVarSeeds：接口级变量名种子 --------------------------------
{
  const CAPS = ['latest_user_id', 'order_count', 'user_id']
  const labels = (typed: string) => buildInterfaceVarSeeds(CAPS, typed).map((s) => s.label)
  eq(labels(''), ['latest_user_id', 'order_count', 'user_id'], "空 typed → 全量")
  eq(labels('user'), ['user_id'], "前缀过滤")
  eq(labels('latest'), ['latest_user_id'], "更短前缀")
  eq(labels('nope'), [], "无匹配 → 空列表")

  const one = buildInterfaceVarSeeds(CAPS, '')[0]
  eq(one.kind, 'Variable', "kind=Variable（与 global 同）")
  eq(one.insertText, 'latest_user_id', "insertText 是完整变量名")
  eq(one.filterText, 'latest_user_id', "filterText 锚全名（规避前缀过滤空集）")
  // detail 必须点明这是**接口级**，别和项目级 global 混
  eq(/接口级/.test(one.detail || ''), true, "detail 说明是接口级")
  eq(one.detail, '接口级变量（本接口：持久值 + 本次捕获）', "detail 文案")

  // 空名单不炸（接口没配捕获规则时就是空）
  eq(buildInterfaceVarSeeds([], ''), [], "空名单 → 空种子")
  eq(buildInterfaceVarSeeds([], 'x'), [], "空名单 + 前缀 → 空种子")

  eq(INTERFACE_VAR_PREFIX, 'vars.interface.', "interface 前缀常量")
}

// ---- 中文 / Unicode 变量名补全 ----
{
  eq(
    matchVarsPrefix('vars.global.阿萨'),
    { level: 'members', ns: 'global', typed: '阿萨' },
    "'vars.global.阿萨' → members(global) typed=阿萨",
  )
  eq(
    matchVarsPrefix('vars.interface.中文'),
    { level: 'members', ns: 'interface', typed: '中文' },
    "'vars.interface.中文' → members(interface) typed=中文",
  )
  eq(
    memberExprAt('vars.global.阿萨德阿萨德'),
    'vars.global.阿萨德阿萨德',
    "memberExprAt 支持中文成员路径",
  )
  const CN_VARS: BankVarMeta[] = [
    { name: '阿萨德阿萨德', description: '中文全局变量', source: 'manual' },
    { name: '用户_id1', description: null, source: 'manual' },
  ]
  eq(
    buildGlobalVarSeeds(CN_VARS, '阿萨').map((s) => s.label),
    ['阿萨德阿萨德'],
    "buildGlobalVarSeeds 中文前缀过滤",
  )
}

// ---- buildRootTemplateVarSeeds：根级仅生成 vars.interface.* / vars.global.*，密钥脱敏 ----
{
  const globals: (BankVarMeta & { value?: string })[] = [
    { name: 'API_SECRET', description: '敏感描述', source: 'manual', isSecret: true, value: 'sk-secret-val' },
    { name: 'tenant_id', description: '租户编号', source: SOURCE_AUTO },
  ]
  const roots = buildRootTemplateVarSeeds(globals, ['session_tok'], 'VAR')
  eq(
    roots.map((s) => s.label),
    ['vars.interface.session_tok', 'vars.global.API_SECRET', 'vars.global.tenant_id'],
    '根级大小写不敏感列出 vars.interface.* 与 vars.global.*（无扁平 vars.<name>）',
  )
  const secretSeed = roots.find((s) => s.label === 'vars.global.API_SECRET')!
  eq(secretSeed.detail, '密钥变量（已脱敏）', '根级密钥变量展示脱敏文案')
  eq(secretSeed.documentation, undefined, '根级密钥变量不泄露 description')
  eq(JSON.stringify(roots).includes('sk-secret-val'), false, '根级种子不包含 value')
  eq(
    buildGlobalVarSeeds(globals, 'API_')[0].detail,
    '密钥变量（已脱敏）',
    'buildGlobalVarSeeds 对 isSecret 变量脱敏',
  )
}

if (fails) {
  console.error(`\ntpl-completion：${checks} 条断言，${fails} 条失败`)
  process.exit(1)
}
console.log(`\n全部通过（tpl-completion：${checks} 条断言）`)
