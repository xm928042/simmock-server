// provider 单例 + 项目切换语义的**行为**测试。
//
// 为什么值得一个文件：Task 5 修的两条 Important 都是「改坏了不会立刻红、
// 但功能静默失效」的事，而且都只在浏览器里才看得见——
//   1) `<script setup>` 的顶层绑定是 per-instance 的，注册守卫写在那儿等于
//      没有守卫：放大抽屉（destroy-on-close）每开一次就多注册一个 provider，
//      每条补全项重复一遍；已卸载实例的闭包还会继续报它那个项目的变量名。
//   2) 项目切换只失效 bankVarNames 的缓存、不清 provider 实际读的 bankVars 槽，
//      且无请求序号保护——旧项目的变量名在切换后仍可被联想，快速连切时
//      晚发先至的响应还会把槽长期停在错误项目上。
//
// 两者都能在 node 里直接验：tplCompletionProvider.ts 不静态依赖 @/api/*
// （函数清单由 deps 注入），只 import type monaco，所以能用**假 monaco** 抓到
// 真注册进去的 provider，再用**假 fetcher** 控制请求时序。这比读源码猜结构强：
// 断言直接压在「注册了几次」「此刻 provider 会返回谁」上。
//
// 跑法：cd frontend && node --experimental-strip-types \
//         --import ./scripts/register-guard-hook.mjs \
//         scripts/tpl-completion-provider.test.mts
import {
  registerTplCompletion,
  setCompletionProject,
  setCompletionVarSets,
  refreshCompletionVars,
  disposeTplCompletion,
} from '../src/utils/tplCompletionProvider.ts'
import { setBankVarFetcher, invalidateBankVars } from '../src/utils/bankVarNames.ts'
import type { BankVarNameSet } from '../src/utils/bankVarNames.ts'
import type { BankVarMeta } from '../src/utils/tplCompletion.ts'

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

// ---------------------------------------------------------------------------
// 假 monaco：只实现 provider 注册与 Range，够 provider 跑起来
// ---------------------------------------------------------------------------
const KIND = {
  Method: 0, Function: 1, Constructor: 2, Field: 3, Variable: 4, Class: 5,
  Struct: 6, Interface: 7, Module: 8, Property: 9, Event: 10, Operator: 11,
  Unit: 12, Value: 13, Constant: 14, Enum: 15, EnumMember: 16, Keyword: 17,
  Text: 18, Color: 19, File: 20, Reference: 21, Customcolor: 22, Folder: 23,
  TypeParameter: 24, User: 25, Issue: 26, Snippet: 27,
}
class FakeRange {
  startLineNumber: number; startColumn: number; endLineNumber: number; endColumn: number
  constructor(sl: number, sc: number, el: number, ec: number) {
    this.startLineNumber = sl; this.startColumn = sc
    this.endLineNumber = el; this.endColumn = ec
  }
}
function makeMonaco() {
  const completion: { lang: string; provider: any }[] = []
  const hover: { lang: string; provider: any }[] = []
  const monaco: any = {
    languages: {
      CompletionItemKind: KIND,
      CompletionItemInsertTextRule: { InsertAsSnippet: 4 },
      registerCompletionItemProvider(lang: string, provider: any) {
        completion.push({ lang, provider })
        return { dispose() {} }
      },
      registerHoverProvider(lang: string, provider: any) {
        hover.push({ lang, provider })
        return { dispose() {} }
      },
    },
    Range: FakeRange,
  }
  return { monaco, completion, hover }
}

/** 假 model/position：line 即整行文本，光标落在行尾 */
function at(line: string) {
  return {
    model: {
      getLineContent: () => line,
      getWordUntilPosition: () => ({ startColumn: line.length, endColumn: line.length + 1, word: '' }),
      getWordAtPosition: () => null,
    },
    position: { lineNumber: 1, column: line.length + 1 },
  }
}
/** 直接问 provider：这一行文本、光标在行尾时，它会返回什么 */
async function ask(provider: any, line: string) {
  const { model, position } = at(line)
  return provider.provideCompletionItems(model, position)
}
const labels = (r: any) => (r?.suggestions ?? []).map((s: any) => s.label)
/** 让在飞的请求落地（微任务 + 一个宏任务，足够 async fetcher 跑完） */
const settle = () => new Promise((r) => setTimeout(r, 0))

const DEPS = { loadFunctions: async () => [] }

// ===========================================================================
// Important 1：provider 必须全局只有一个，且数据只来自「当前项目」
// ===========================================================================
{
  disposeTplCompletion()
  invalidateBankVars()
  const { monaco, completion, hover } = makeMonaco()

  // 模拟：卡内编辑器挂载 + 放大抽屉开 3 次（每次都是新实例 → 各调一次注册）
  for (let i = 0; i < 4; i++) registerTplCompletion(monaco, DEPS)
  eq(completion.length, 1, '注册 4 次只落地 1 个 completion provider（per-instance 守卫下这里是 4）')
  eq(hover.length, 1, 'hover provider 同样只有一个')

  // 数据只认当前项目：先给 93 喂一份，切到 81 后不得再报 93 的名字
  setBankVarFetcher(async (pid: string) => ({
    global: [{ name: `var_of_${pid}`, description: null, source: '手动' }],
    sets: [{ slug: 'global', name: 'global', isBuiltin: true, variables: [{ name: `var_of_${pid}`, description: null, source: '手动' }] }],
  }))
  setCompletionProject('93')
  await settle()
  eq(labels(await ask(completion[0].provider, '${vars.global.')), ['var_of_93'], '项目 93：列出 93 的变量')

  setCompletionProject('81')
  // 同步读：81 的请求还没 resolve，但 93 的名字必须已经不见了（Important 2 的前半）
  eq(labels(await ask(completion[0].provider, '${vars.global.')), [], '切到 81 后、新请求 resolve 前：不报 93 的变量名')
  await settle()
  eq(labels(await ask(completion[0].provider, '${vars.global.')), ['var_of_81'], '81 的响应落地后：列 81 的变量')
  setBankVarFetcher(null)
}

// ===========================================================================
// Important 2：过期响应必须被序号丢弃（晚发先至不能把槽停在错误项目上）
// ===========================================================================
{
  disposeTplCompletion()
  invalidateBankVars()
  const { monaco, completion } = makeMonaco()
  registerTplCompletion(monaco, DEPS)

  // 两个项目的响应都由我们手动放行，用来造「晚发先至」
  const release: Record<string, (v: BankVarNameSet) => void> = {}
  setBankVarFetcher(
    (pid: string) =>
      new Promise((resolve) => {
        release[pid] = resolve as (v: BankVarNameSet) => void
      }),
  )
  const p = completion[0].provider

  // --- 情形 A：连切三地，只有最后一次切换的响应能落地 ---
  setCompletionProject('93') // 请求在飞（seq=1）
  setCompletionProject('81') // 请求在飞（seq=2）
  setCompletionProject('77') // 请求在飞（seq=3）
  release['81']({ global: [{ name: 'v81', description: null, source: '手动' }], sets: [{ slug: 'global', name: 'global', isBuiltin: true, variables: [{ name: 'v81', description: null, source: '手动' }] }] })
  await settle()
  eq(labels(await ask(p, '${vars.global.')), [], '中间那次切换（81）的响应迟到 → 丢弃，列表仍空')
  release['93']({ global: [{ name: 'v93', description: null, source: '手动' }], sets: [{ slug: 'global', name: 'global', isBuiltin: true, variables: [{ name: 'v93', description: null, source: '手动' }] }] })
  await settle()
  eq(labels(await ask(p, '${vars.global.')), [], '最早那次切换（93）的响应更迟到 → 同样丢弃')
  release['77']({ global: [{ name: 'v77', description: null, source: '手动' }], sets: [{ slug: 'global', name: 'global', isBuiltin: true, variables: [{ name: 'v77', description: null, source: '手动' }] }] })
  await settle()
  eq(labels(await ask(p, '${vars.global.')), ['v77'], '最后一次切换（77）的响应 → 落地')

  // --- 情形 B：新响应已落地后，旧响应才到 ---
  release['93'] = release['81'] = undefined as any
  setCompletionProject('93') // seq=4，在飞
  setCompletionProject('81') // seq=5，在飞
  release['81']({ global: [{ name: 'v81b', description: null, source: '手动' }], sets: [{ slug: 'global', name: 'global', isBuiltin: true, variables: [{ name: 'v81b', description: null, source: '手动' }] }] })
  await settle()
  eq(labels(await ask(p, '${vars.global.')), ['v81b'], '较新的一次（81）先落地 → 生效')
  release['93']({ global: [{ name: 'v93b', description: null, source: '手动' }], sets: [{ slug: 'global', name: 'global', isBuiltin: true, variables: [{ name: 'v93b', description: null, source: '手动' }] }] }) // 迟到的 93
  await settle()
  eq(labels(await ask(p, '${vars.global.')), ['v81b'], '迟到的 93 被序号丢弃：不会把槽改回 93')

  setBankVarFetcher(null)
}

// ===========================================================================
// F1（终审 ledger #41）：非 force 刷新不得覆盖在飞的 force 刷新
//
// 复现路径（终审探针 probe-regress.mts）：数据银行 CRUD → 父组件 refreshBankVars()
// 发出 force 请求（在飞）→ 用户打开放大抽屉，同项目触发一次**非 force** 刷新，
// 而 loadBankVars 非 force 命中缓存时是**同步 resolve** 的，且同样 ++bankVarsSeq
// → force 响应回来被判过期丢弃 → 新变量始终不出现，直到切项目/整页刷新。
// ===========================================================================
{
  disposeTplCompletion()
  invalidateBankVars()
  const { monaco, completion } = makeMonaco()
  registerTplCompletion(monaco, DEPS)
  const p = completion[0].provider

  // a) 先有一次成功加载，缓存里是 CRUD 前的旧名单
  setBankVarFetcher(async () => ({ global: [{ name: 'old_var', description: null, source: '手动' }], sets: [{ slug: 'global', name: 'global', isBuiltin: true, variables: [{ name: 'old_var', description: null, source: '手动' }] }] }))
  setCompletionProject('93')
  await settle()
  eq(labels(await ask(p, '${vars.global.')), ['old_var'], 'a) 初次加载：旧名单')

  // b) 数据银行 CRUD → force 重拉，响应在飞
  let releaseFresh: (() => void) | null = null
  setBankVarFetcher(
    () =>
      new Promise((res) => {
        releaseFresh = () => res({ global: [{ name: 'new_var', description: null, source: '手动' }], sets: [{ slug: 'global', name: 'global', isBuiltin: true, variables: [{ name: 'new_var', description: null, source: '手动' }] }] })
      }),
  )
  void refreshCompletionVars(true)
  await settle()
  eq(labels(await ask(p, '${vars.global.')), ['old_var'], 'b) force 在飞：仍是旧值（正常）')

  // c) 此时用户打开放大抽屉：同项目、非 force 刷新
  setCompletionProject('93')
  await settle()
  eq(labels(await ask(p, '${vars.global.')), ['old_var'], 'c) 抽屉打开（非 force）：没有被旧缓存覆盖')

  // d) CRUD 的 force 响应此刻才落地
  releaseFresh!()
  await settle()
  eq(labels(await ask(p, '${vars.global.')), ['new_var'], 'd) force 落地后：新变量出现（未被判过期丢弃）')

  setBankVarFetcher(null)
}

// ===========================================================================
// F2（终审新发现）：变量 CRUD 失效缓存后，同项目重新挂载必须拿到新名单
//
// ProjectVarsView 的增/删/批量删与 WorkbenchView 的 data-bank-drawer 都会调
// invalidateBankVars()（全仓原先只有 ExampleEditor.onBankChanged 一处接了）。
// 失效之后用户回到工作台、编辑器**同项目**重新挂载，必须能取到新名单——
// 否则「新建了变量却看不见」，且没有任何报错。
// ===========================================================================
{
  disposeTplCompletion()
  invalidateBankVars()
  const { monaco, completion } = makeMonaco()
  registerTplCompletion(monaco, DEPS)
  const p = completion[0].provider

  // 1) 编辑器挂载（项目 93）
  setBankVarFetcher(async () => ({ global: [{ name: 'old_var', description: null, source: '手动' }], sets: [{ slug: 'global', name: 'global', isBuiltin: true, variables: [{ name: 'old_var', description: null, source: '手动' }] }] }))
  setCompletionProject('93')
  await settle()
  eq(labels(await ask(p, '${vars.global.')), ['old_var'], '1) 编辑器挂载：旧名单')

  // 2) 用户在「全局变量」页新建变量：服务端已有 new_var，该页 CRUD 成功后
  //    invalidateBankVars() 把名册缓存清掉（F2 接上的那几处）
  setBankVarFetcher(async () => ({ global: [{ name: 'new_var', description: null, source: '手动' }], sets: [{ slug: 'global', name: 'global', isBuiltin: true, variables: [{ name: 'new_var', description: null, source: '手动' }] }] }))
  invalidateBankVars()

  // 3) 回到工作台，ExampleEditor 重新挂载：setCompletionProject('93')，同项目
  setCompletionProject('93')
  await settle()
  eq(labels(await ask(p, '${vars.global.')), ['new_var'], '2) 同项目重新挂载：拿到新名单')

  // 3b) 缓存已恢复有效后，再重复挂载（抽屉反复开）不该再发请求
  let calls = 0
  setBankVarFetcher(async () => {
    calls++
    return { global: [{ name: 'new_var', description: null, source: '手动' }], sets: [{ slug: 'global', name: 'global', isBuiltin: true, variables: [{ name: 'new_var', description: null, source: '手动' }] }] }
  })
  setCompletionProject('93')
  setCompletionProject('93')
  await settle()
  eq(calls, 0, '3b) 缓存有效时重复挂载不发请求（不为无谓刷新顶掉在飞的 force）')

  setBankVarFetcher(null)
}

// ===========================================================================
// F3（终审新发现）：空种子分支也必须标 incomplete
//
// monaco 0.52.2 的 completionModel.getIncompleteProvider() 判的是
// `items.length > 0 && items[0].container.incomplete` —— 返回 0 条的 provider
// 永远不算 incomplete，于是 suggestModel 的「打字就重新问 provider」分支不成立，
// 落到 else 后 auto 触发 + 空列表 → cancel()，控件收起；同一词内后续字符都不再
// 触发重新询问，用户看到一片空白，直到打 . / $ / { 或 Ctrl+Space。
// 名册还在飞时用户打 ${vars.global. 正是这条路径。
// ===========================================================================
{
  disposeTplCompletion()
  invalidateBankVars()
  const { monaco, completion } = makeMonaco()
  registerTplCompletion(monaco, DEPS)
  const p = completion[0].provider

  // 名册还在飞：此刻 members 级拿不到任何种子
  setBankVarFetcher(() => new Promise<BankVarNameSet>(() => {}))
  setCompletionProject('93')
  await settle()
  const inflight = await ask(p, '${vars.global.')
  eq(inflight.suggestions, [], 'F3a) 名册在飞：无建议')
  eq(inflight.incomplete, true, 'F3b) 空种子也标 incomplete（否则控件收起且同词内不再重新询问）')

  // 前缀无匹配同样是空种子，口径必须一致
  setBankVarFetcher(async () => ({ global: [{ name: 't5_alpha_token', description: null, source: '手动' }], sets: [{ slug: 'global', name: 'global', isBuiltin: true, variables: [{ name: 't5_alpha_token', description: null, source: '手动' }] }] }))
  setCompletionProject('81')
  await settle()
  const noMatch = await ask(p, '${vars.global.zzz')
  eq(noMatch.suggestions, [], 'F3c) 前缀无匹配：无建议')
  eq(noMatch.incomplete, true, 'F3d) 前缀无匹配也标 incomplete')

  setBankVarFetcher(null)
}

// ===========================================================================
// 回归：分支判定 / 区间 / 守卫 / request. 分支不受重构影响
// ===========================================================================
{
  disposeTplCompletion()
  invalidateBankVars()
  const { monaco, completion } = makeMonaco()
  registerTplCompletion(monaco, DEPS)
  const p = completion[0].provider
  // ⚠️ auth_token 刻意带 value：下面「种子里不出现 value」那条要承重，
  //    夹具里就得**有** value 可漏（否则该断言恒绿，等于没守）。
  setBankVarFetcher(async () => ({
    global: [
      { name: 't5_alpha_token', description: '验收用主 token', source: '手动', value: 'sk-live-abc' } as BankVarMeta,
      { name: 't5_beta_id', description: null, source: '自动写入' },
    ],
    sets: [
      {
        slug: 'global',
        name: 'global',
        isBuiltin: true,
        variables: [
          { name: 't5_alpha_token', description: '验收用主 token', source: '手动' },
          { name: 't5_beta_id', description: null, source: '自动写入' },
        ],
      },
      {
        slug: 'checkout',
        name: 'Checkout',
        isBuiltin: false,
        variables: [
          { name: 'latest_user_id', description: null, source: 'manual' },
          { name: 'order_count', description: null, source: 'manual' },
          { name: 'user_id', description: null, source: 'manual' },
        ],
      },
    ],
  }))
  setCompletionProject('93')
  await settle()

  eq(labels(await ask(p, '${vars')), ['global', 'checkout'], '${vars → global + checkout')
  eq(labels(await ask(p, '${vars.')), ['global', 'checkout'], '${vars. → global + checkout')
  eq(labels(await ask(p, '${vars.g')), ['global', 'checkout'], '${vars.g → global + checkout')
  eq(labels(await ask(p, '${vars.global')), ['global', 'checkout'], '${vars.global → global + checkout')

  const all = await ask(p, '${vars.global.')
  eq(labels(all), ['t5_alpha_token', 't5_beta_id'], '${vars.global. → 全部变量，手动在前')
  eq(all.suggestions[0].detail, '验收用主 token', '有 description → 用作 detail')
  eq(all.suggestions[1].detail, '全局变量（来自接口写回）', '无 description + 自动写入 → 标注来源')
  eq(all.suggestions.every((s: any) => s.kind === KIND.Variable), true, 'kind 映射成 monaco 的 Variable')
  eq(
    JSON.stringify(all.suggestions).includes('sk-live'),
    false,
    '种子里不出现 value',
  )

  const checkoutAll = await ask(p, '${vars.checkout.')
  eq(labels(checkoutAll), ['latest_user_id', 'order_count', 'user_id'], '${vars.checkout. → 自定义集合变量名')
  eq(checkoutAll.suggestions[0].detail, '变量集变量（数据银行）', 'detail 点明自定义集合变量')
  eq(labels(await ask(p, '${vars.checkout.la')), ['latest_user_id'], 'checkout 前缀收窄')
  eq(labels(await ask(p, '${vars.checkout.nope')), [], 'checkout 无匹配 → 空')
  const checkoutNarrow = await ask(p, '${vars.checkout.la')
  eq(
    checkoutNarrow.suggestions[0].range,
    { startLineNumber: 1, startColumn: 17, endLineNumber: 1, endColumn: 19 },
    "typed='la' → 区间覆盖 17..19",
  )
  eq(labels(await ask(p, '${vars.interface.')), [], 'vars.interface.* 不再联想任何变量')

  setCompletionVarSets([
    {
      slug: 'global',
      name: 'global',
      isBuiltin: true,
      variables: [
        { name: 't5_alpha_token', description: '验收用主 token', source: '手动' },
        { name: 't5_beta_id', description: null, source: '自动写入' },
      ],
    },
    { slug: 'checkout', name: 'Checkout', isBuiltin: false, variables: [{ name: 'tok_c', source: 'manual' }] },
  ])
  eq(labels(await ask(p, '${vars.checkout.')), ['tok_c'], 'setCompletionVarSets 更新自定义集合')
  eq(labels(await ask(p, '${vars.global.')).includes('tok_c'), false, '自定义集合名不混入 global')

  // 前缀收窄
  eq(labels(await ask(p, '${vars.global.t5_a')), ['t5_alpha_token'], '前缀收窄')
  eq(labels(await ask(p, '${vars.global.beta')), [], '非前缀子串 → 空（startsWith 口径）')

  const narrowed = await ask(p, '${vars.global.t5_a')
  eq(
    narrowed.suggestions[0].range,
    { startLineNumber: 1, startColumn: 15, endLineNumber: 1, endColumn: 19 },
    "typed='t5_a' → 区间覆盖 15..19（${vars.global. 之后那 4 个字符）",
  )
  const nsRange = (await ask(p, '${vars.')).suggestions[0].range
  eq(
    nsRange,
    { startLineNumber: 1, startColumn: 8, endLineNumber: 1, endColumn: 8 },
    "typed='' → 零宽区间（纯插入）",
  )
  const rootInsert = (await ask(p, '${vars')).suggestions[0]
  eq(rootInsert.insertText, '.global', "token='vars' → global 自带点")

  // ${...} 守卫：不在占位符内不补
  eq((await ask(p, 'plain text')).suggestions, [], '非占位符 → 空')
  eq((await ask(p, '${vars.global.} x')).suggestions, [], '占位符已闭合 → 空')

  // request. 分支回归
  const req = await ask(p, '${request.')
  eq(
    labels(req).sort().join(','),
    'body,client_ip,form,headers,method,path,path_params,query,raw_body',
    '${request. 给出完整 9 个属性（与 Rust TemplateRequestContext 一致）',
  )
  eq(req.incomplete, true, 'request 分支也标 incomplete（monaco 才会重新问 provider）')

  setBankVarFetcher(null)
}

// ===========================================================================
// projectId 为 0：不发请求，槽清空
// ===========================================================================
{
  disposeTplCompletion()
  invalidateBankVars()
  const { monaco, completion } = makeMonaco()
  registerTplCompletion(monaco, DEPS)
  let called = false
  setBankVarFetcher(async () => {
    called = true
    return { global: [{ name: 'should_not_appear', description: null, source: '手动' }], sets: [{ slug: 'global', name: 'global', isBuiltin: true, variables: [{ name: 'should_not_appear', description: null, source: '手动' }] }] }
  })
  setCompletionProject('93')
  await settle()
  eq(called, true, '有项目 id 时会发请求')
  setCompletionProject('')
  await settle()
  eq(labels(await ask(completion[0].provider, '${vars.global.')), [], 'projectId=0 → 不联想任何变量名')
  setBankVarFetcher(null)
  disposeTplCompletion()
}

// ===========================================================================
// 替换区间必须覆盖「点分表达式」——否则会插出 fakerfaker.XX
//
// 用户实测缺陷：文本里本来有 `faker.`，重新打 `.` 触发联想并回显后变成
// `faker.faker.name()`（甚至 `fakerfaker.`）。根因是 monaco 的
// getWordUntilPosition 按点断词，在 `faker.` 处返回零宽区间。
// ===========================================================================
{
  disposeTplCompletion()
  invalidateBankVars()
  const { monaco, completion } = makeMonaco()
  registerTplCompletion(monaco, DEPS)
  setCompletionProject('')

  // `${faker.` —— 光标在第 9 列，表达式 `faker.` 长 6 → 起点第 3 列
  const r1 = await ask(completion[0].provider, '${faker.')
  const fakerItem = (r1?.suggestions ?? []).find((x: any) => x.label === 'faker')
  eq(
    fakerItem ? { s: fakerItem.range.startColumn, e: fakerItem.range.endColumn } : null,
    { s: 3, e: 9 },
    '★`${faker.` 的替换区间覆盖整段 `faker.`（不是零宽，否则插成 fakerfaker）',
  )

  // `${fak` —— 区间覆盖 `fak`（第 3..6 列）
  const r2 = await ask(completion[0].provider, '${fak')
  const anyItem = (r2?.suggestions ?? [])[0]
  eq(
    anyItem ? { s: anyItem.range.startColumn, e: anyItem.range.endColumn } : null,
    { s: 3, e: 6 },
    '★`${fak` 的替换区间覆盖已打的前缀',
  )

  // `${request.` —— 插完整路径，区间覆盖 `request.`
  const r3 = await ask(completion[0].provider, '${request.')
  const m = (r3?.suggestions ?? []).find((x: any) => x.label === 'method')
  eq(m?.insertText, 'request.method', '★request 分支插完整路径（区间已覆盖 request.）')
  eq(
    m ? { s: m.range.startColumn, e: m.range.endColumn } : null,
    { s: 3, e: 11 },
    '★`${request.` 的替换区间覆盖 `request.`',
  )

  // 根级 `${` / `${v` / `${var` 必须暴露 vars. (带 triggerSuggest) 与 vars.interface.* / vars.global.*
  setBankVarFetcher(async () => ({
    global: [
      { name: 'tenant_id', description: null, source: 'manual' },
      { name: 'secret_key', description: 'hidden', source: 'manual', isSecret: true },
    ],
    sets: [
      {
        slug: 'global',
        name: 'global',
        isBuiltin: true,
        variables: [
          { name: 'tenant_id', description: null, source: 'manual' },
          { name: 'secret_key', description: 'hidden', source: 'manual', isSecret: true },
        ],
      },
      {
        slug: 'checkout',
        name: 'Checkout',
        isBuiltin: false,
        variables: [{ name: 'req_tok', source: 'manual' }],
      },
    ],
  }))
  setCompletionProject('99')
  await settle()

  const rootEmpty = await ask(completion[0].provider, '${')
  const rootLabels = labels(rootEmpty)
  eq(rootLabels.includes('vars.'), true, '根级 `${` 包含 vars. 命名空间')
  eq(rootLabels.includes('vars.checkout.req_tok'), true, '根级 `${` 包含 vars.<set_slug>.*')
  eq(rootLabels.includes('vars.global.tenant_id'), true, '根级 `${` 包含 vars.global.*')
  eq(rootLabels.includes('vars.tenant_id'), false, '根级 `${` 不生成扁平 vars.<name>')
  eq(rootLabels.some((l: string) => l.startsWith('vars.interface.')), false, '根级 `${` 不再出现 vars.interface.*')
  const varsItem = (rootEmpty?.suggestions ?? []).find((x: any) => x.label === 'vars.')
  eq(varsItem?.command?.id, 'editor.action.triggerSuggest', 'vars. 附带 triggerSuggest 命令以继续展开二级补全')
  const secretItem = (rootEmpty?.suggestions ?? []).find((x: any) => x.label === 'vars.global.secret_key')
  eq(secretItem?.detail, '密钥变量（已脱敏）', '根级密钥变量脱敏')
  eq(secretItem?.documentation, undefined, '根级密钥变量不泄密 description')

  const rootVar = await ask(completion[0].provider, '${var')
  eq(labels(rootVar).includes('vars.'), true, '输入 `${var` 也能看到 vars.')
  eq(labels(rootVar).includes('vars.global.tenant_id'), true, '输入 `${var` 也能看到 vars.global.*')

  setBankVarFetcher(null)
  disposeTplCompletion()
}

// ===========================================================================
// 裸 $ 触发（JSON 键位指令补全 + 字符串值/表达式自动包裹 ${...}）
// ===========================================================================
{
  const askAt = async (provider: any, line: string, column: number) =>
    provider.provideCompletionItems(
      {
        getLineContent: () => line,
        getWordUntilPosition: () => ({ startColumn: column, endColumn: column, word: '' }),
        getWordAtPosition: () => null,
      },
      { lineNumber: 1, column },
    )

  disposeTplCompletion()
  invalidateBankVars()
  const { monaco, completion } = makeMonaco()
  registerTplCompletion(monaco, {
    loadFunctions: async () => [
      {
        name: 'random_int',
        category: 'random',
        signature: 'random_int(min, max)',
        returns: 'int',
        description: '随机整数',
        example: '${random_int(1, 10)}',
      },
      {
        name: 'uuid',
        category: 'id',
        signature: 'uuid()',
        returns: 'str',
        description: 'UUID',
        example: '${uuid()}',
      },
    ],
  })
  setBankVarFetcher(async () => ({
    global: [{ name: 'uid', description: null, source: '手动' }],
    sets: [
      { slug: 'global', name: 'global', isBuiltin: true, variables: [{ name: 'uid', description: null, source: '手动' }] },
      { slug: 'checkout', name: 'Checkout', isBuiltin: false, variables: [{ name: 'tok', description: null, source: '捕获' }] },
    ],
  }))
  setCompletionProject('93')
  await settle()
  const p = completion[0].provider

  // 1) JSON 键位 `"$": "${x}"`（光标在 $ 后第 3 列）→ 仅返回合法 $ 指令，绝不混入函数或变量
  const keyRes = await askAt(p, '"$": "${x}"', 3)
  const ifItem = keyRes.suggestions.find((s: any) => s.label === '$if')
  const rawItem = keyRes.suggestions.find((s: any) => s.label === '$raw')
  const keyUid = keyRes.suggestions.find((s: any) => s.label === 'vars.global.uid')
  const keyRand = keyRes.suggestions.find((s: any) => s.label === 'random_int')
  eq(ifItem?.insertText, '$if', 'JSON 键位 $ 补全 $if 为字面量指令')
  eq(ifItem?.sortText, '00_$if', 'JSON 键位 $if 排在最前')
  eq(rawItem?.insertText, '$raw', 'JSON 键位 $ 含 $raw 指令')
  eq(ifItem?.range ? { s: ifItem.range.startColumn, e: ifItem.range.endColumn } : null, { s: 2, e: 3 }, 'JSON 键位替换区间覆盖 $')
  eq(Boolean(keyUid), false, 'JSON 键位 $ 不混入变量')
  eq(Boolean(keyRand), false, 'JSON 键位 $ 不混入函数')
  eq(keyRes.suggestions.some((s: any) => s.label === '$default'), true, 'JSON 键位 $ 含 $default 指令')
  eq(keyRes.suggestions.length, 7, 'JSON 键位 $ 仅返回 7 个合法指令')

  // 2) JSON 值位 `"id": "$"` → 不含指令，函数用 Snippet 转义 \${...(${1:default_args})}
  const valRes = await askAt(p, '"id": "$"', 9)
  eq(valRes.suggestions.some((s: any) => s.label === '$if'), false, 'JSON 值位 $ 不提示指令')
  const valUid = valRes.suggestions.find((s: any) => s.label === 'vars.global.uid')
  const valRand = valRes.suggestions.find((s: any) => s.label === 'random_int')
  eq(valUid?.insertText, '${vars.global.uid}', 'JSON 值位 $ 变量插入 ${vars.global.uid}')
  eq(valRand?.insertText, '\\${random_int(${1:1, 100})}', 'JSON 值位 $ 带参函数插入默认参数 snippet')
  eq(valRand?.insertTextRules, 4, 'JSON 值位 $ 带参函数启用 InsertAsSnippet')

  // 3) 钻取路径 `"id": "$vars.global."` 与 `"id": "$request."`
  const gvRes = await askAt(p, '"id": "$vars.global."', 21)
  eq(gvRes.suggestions[0]?.insertText, '${vars.global.uid}', '$vars.global. 钻取包裹为 ${vars.global.uid}')
  eq(gvRes.suggestions[0]?.range ? { s: gvRes.suggestions[0].range.startColumn, e: gvRes.suggestions[0].range.endColumn } : null, { s: 8, e: 21 }, '$vars.global. 替换区间从 $ 开始')
  const rqRes = await askAt(p, '"id": "$request."', 17)
  eq(rqRes.suggestions.find((s: any) => s.label === 'method')?.insertText, '${request.method}', '$request. 钻取包裹为 ${request.method}')

  // 4) 防误触：$$、$$foo、$100、$ 空格、普通文本
  eq(labels(await askAt(p, '"$$"', 4)), [], '$$ 不触发补全')
  eq(labels(await askAt(p, '"$$foo"', 7)), [], '$$foo 不触发补全')
  eq(labels(await askAt(p, '"$100"', 6)), [], '$100 不触发补全')
  eq(labels(await askAt(p, '"$ "', 4)), [], '$ 空格不触发补全')
  eq(labels(await askAt(p, '"hello"', 7)), [], '普通文本不触发补全')

  setBankVarFetcher(null)
  disposeTplCompletion()
}

// ===========================================================================
// 回归：模拟 Vite HMR 重载（旧模块实例遗留全局 disposable 未调用 disposeTplCompletion）
// ===========================================================================
{
  disposeTplCompletion()
  const key = Symbol.for('simmock.server.tplCompletionDisposables')
  const root = globalThis as Record<PropertyKey, unknown>
  let staleCompletionDisposed = 0
  let staleHoverDisposed = 0
  let activeCompletion = 1
  let activeHover = 1
  root[key] = {
    completion: { dispose() { staleCompletionDisposed += 1; activeCompletion -= 1 } },
    hover: { dispose() { staleHoverDisposed += 1; activeHover -= 1 } },
  }
  const monaco: any = {
    languages: {
      CompletionItemKind: KIND,
      CompletionItemInsertTextRule: { InsertAsSnippet: 4 },
      registerCompletionItemProvider() {
        activeCompletion += 1
        return { dispose() { activeCompletion -= 1 } }
      },
      registerHoverProvider() {
        activeHover += 1
        return { dispose() { activeHover -= 1 } }
      },
    },
    Range: FakeRange,
  }

  registerTplCompletion(monaco, DEPS)
  eq(staleCompletionDisposed, 1, 'HMR 重注册前销毁旧 completion disposable')
  eq(staleHoverDisposed, 1, 'HMR 重注册前销毁旧 hover disposable')
  eq(activeCompletion, 1, '重注册后仅保留 1 个活跃 completion provider')
  eq(activeHover, 1, '重注册后仅保留 1 个活跃 hover provider')

  disposeTplCompletion()
  const slot = root[key] as { completion: unknown; hover: unknown }
  eq(activeCompletion, 0, 'disposeTplCompletion 后无活跃 completion provider')
  eq(activeHover, 0, 'disposeTplCompletion 后无活跃 hover provider')
  eq(slot.completion, null, 'disposeTplCompletion 清空全局 completion 槽')
  eq(slot.hover, null, 'disposeTplCompletion 清空全局 hover 槽')
}

// ===========================================================================
// 回归：${faker.} 必须返回 faker.* 方法并覆盖整段 faker.（不产生 faker.faker.）
// ===========================================================================
{
  disposeTplCompletion()
  invalidateBankVars()
  const { monaco, completion } = makeMonaco()
  registerTplCompletion(monaco, {
    loadFunctions: async () => [
      {
        name: 'faker.name',
        category: 'faker',
        signature: 'faker.name()',
        description: '随机姓名',
        description_en: 'Random name',
        example: '${faker.name()}',
        returns: 'str',
        kind: 'expr',
      },
      {
        name: 'faker.id_card_cn',
        category: 'faker',
        signature: 'faker.id_card_cn()',
        description: '中国身份证号（仅 zh_CN 语种）',
        description_en: 'Chinese ID card (zh_CN only)',
        example: '${faker.id_card_cn()}',
        returns: 'str',
        kind: 'expr',
      },
    ],
  })
  setCompletionProject('')
  const res = await ask(completion[0].provider, '${faker.')
  const nameItem = (res?.suggestions ?? []).find((x: any) => x.label === 'faker.name')
  const idItem = (res?.suggestions ?? []).find((x: any) => x.label === 'faker.id_card_cn')
  eq(Boolean(nameItem), true, '${faker. 返回 faker.name')
  eq(Boolean(idItem), true, '${faker. 返回 faker.id_card_cn')
  eq(nameItem?.insertText, 'faker.name($0)', 'faker.name 插入 snippet faker.name($0)')
  eq(idItem?.insertText, 'faker.id_card_cn($0)', 'faker.id_card_cn 插入 snippet faker.id_card_cn($0)')
  eq(
    nameItem ? { s: nameItem.range.startColumn, e: nameItem.range.endColumn } : null,
    { s: 3, e: 9 },
    'faker.name 替换区间覆盖整段 faker.（不产生 faker.faker.）',
  )
  eq(
    idItem ? { s: idItem.range.startColumn, e: idItem.range.endColumn } : null,
    { s: 3, e: 9 },
    'faker.id_card_cn 替换区间覆盖整段 faker.（不产生 faker.faker.）',
  )

  const rootRes = await ask(completion[0].provider, '${')
  eq(
    (rootRes?.suggestions ?? []).some((x: any) => x.label === 'faker.name'),
    false,
    '根级 `${` 不再平铺 faker.name',
  )
  const jaNs = (rootRes?.suggestions ?? []).find((x: any) => x.label === 'faker_ja.')
  eq(Boolean(jaNs), true, '根级 `${` 包含 faker_ja. 语种命名空间')
  eq(jaNs?.command?.id, 'editor.action.triggerSuggest', 'faker_ja. 附带 triggerSuggest 命令')

  const jaRes = await ask(completion[0].provider, '${faker_ja.')
  eq(
    (jaRes?.suggestions ?? []).some((x: any) => x.label === 'faker_ja.name'),
    true,
    '${faker_ja. 返回 faker_ja.name',
  )
  eq(
    (jaRes?.suggestions ?? []).some((x: any) => x.label === 'faker_ja.id_card_cn'),
    false,
    '${faker_ja. 自动排除 cn_only 方法 faker_ja.id_card_cn',
  )

  // 别名纠偏：${faker_jp.} / ${faker_cn.} / ${faker_us.} / ${faker_kr.} / ${faker_tw.} / ${faker_uk.} / ${faker_br.}
  const aliasCases: Array<[string, string, boolean]> = [
    ['faker_jp.', 'faker_ja.', false],
    ['faker_cn.', 'faker_zh.', true],
    ['faker_us.', 'faker_en_us.', false],
    ['faker_kr.', 'faker_ko.', false],
    ['faker_tw.', 'faker_zh_tw.', false],
    ['faker_uk.', 'faker_en_gb.', false],
    ['faker_br.', 'faker_pt.', false],
  ]
  for (const [typed, canonical, allowCnOnly] of aliasCases) {
    const r = await ask(completion[0].provider, `\${${typed}`)
    const hit = (r?.suggestions ?? []).find((x: any) => x.label === `${canonical}name`)
    eq(Boolean(hit), true, `\${${typed} 纠偏并联想出 ${canonical}name`)
    eq(hit?.filterText, `${typed}name`, `\${${typed} 的 filterText 必须以实际输入前缀开头（防 Monaco 滤空）`)
    eq(hit?.insertText, `${canonical}name($0)`, `\${${typed} 插入规范前缀 ${canonical}name($0)`)
    const hasCnOnly = (r?.suggestions ?? []).some((x: any) => x.label === `${canonical}id_card_cn`)
    eq(hasCnOnly, allowCnOnly, `\${${typed} cn_only 过滤符合预期 (${allowCnOnly})`)
  }

  // 裸 $faker. 与 $faker_jp. 同样生效
  const bareFaker = await ask(completion[0].provider, '$faker.')
  const bareName = (bareFaker?.suggestions ?? []).find((x: any) => x.label === 'faker.name')
  eq(bareName?.filterText, '$faker.name', '裸 $faker. filterText 含 $faker.')
  eq(bareName?.insertText, '\\${faker.name($0)}', '裸 $faker. 插入转义 snippet')

  const bareJp = await ask(completion[0].provider, '$faker_jp.')
  const bareJpName = (bareJp?.suggestions ?? []).find((x: any) => x.label === 'faker_ja.name')
  eq(bareJpName?.filterText, '$faker_jp.name', '裸 $faker_jp. filterText 含 $faker_jp.')
  eq(bareJpName?.insertText, '\\${faker_ja.name($0)}', '裸 $faker_jp. 纠偏插入 \\${faker_ja.name($0)}')

  // ${request.} 的 filterText 必须带 request. 前缀
  const reqFilterCheck = await ask(completion[0].provider, '${request.')
  eq(
    (reqFilterCheck?.suggestions ?? []).every((x: any) => String(x.filterText).startsWith('request.')),
    true,
    '${request. 每条 filterText 均以 request. 开头',
  )
  disposeTplCompletion()
}

if (fails) {
  console.error(`\ntpl-completion-provider：${checks} 条断言，${fails} 条失败`)
  process.exit(1)
}
console.log(`\n全部通过（tpl-completion-provider：${checks} 条断言）`)
