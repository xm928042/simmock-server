// 接线守卫：试运行的 api_id 透传（2026-10-14 二期 Task 9 的 4 路径矩阵）。
//
// 这个 task 的后端语义由 tests/test_bank_run_write_interface_vars.py 钉死；**前端
// 这一侧全是"接线"** —— 少一个 :api-id、少一处 options 透传，功能就静默退化成
// 「接口级变量永远不写」，而且不报任何错（后端判据是"没带 api 上下文"，合法）。
// 这类失效正是本仓反复吃亏的形态，所以逐条钉：
//
//   1) runOperation 的 options 契约：api_id 为 null/undefined **都不发键**
//      （发了 "api_id": null 后端也当没带，但排障时 body 里多一条噪音；
//       真正要防的是有人改成 `body.api_id = options.api_id` 无条件发）
//   2) 三个调用点都真的把 api_id 放进 options（不是只改了签名）
//   3) 旧的位置参数形态**一处都不剩**（漏一处 = 那个入口静默降级，且 TS 不报错
//      到运行时才炸 —— 位置参数与 options 对象在 TS 里是两种类型）
//   4) 两个组件都声明了 apiId prop；ExampleEditor 的**两个**挂载点都传
//      （漏一处 = 那一个入口降级，而两个入口在界面上长得一样）
//   5) DataBankDrawer 用**同一个 prop** 分派，不按挂载点分支
//   6) 闸门 approveOperationRun **不透传** api_id（闸门内部不用它）
//   7) WorkbenchView 全局入口**不传**（矩阵第 4 行的降级路径，传了就变成
//      "在项目级入口写某个接口的接口级变量"，语义错）
//   8) 变量行说明的两版：无 apiId 时**不渲染 interface 半句**

import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { dirname, join } from 'node:path'

const here = dirname(fileURLToPath(import.meta.url))
const read = (...p: string[]) => readFileSync(join(here, '..', ...p), 'utf8')

const bankApi = read('src', 'api', 'bank.ts')
const dialog = read('src', 'components', 'workbench', 'BankOpDialog.vue')
const drawer = read('src', 'components', 'workbench', 'DataBankDrawer.vue')
const example = read('src', 'components', 'workbench', 'ExampleEditor.vue')
const workbench = read('src', 'views', 'WorkbenchView.vue')
const guard = read('src', 'utils', 'bankWriteGuard.ts')
const stepFmt = read('src', 'utils', 'stepTestFormat.ts')
// 文案已迁到 locale 目录：模板断言「用了哪个 key」，目录断言「那个 key 说的还是这句话」
const bankOpZh = read('src', 'locales', 'zh-CN', 'bankOp.ts')
const stepZh = read('src', 'locales', 'zh-CN', 'stepTestFormat.ts')
const dataBankZh = read('src', 'locales', 'zh-CN', 'dataBank.ts')
const stepsPane = read('src', 'components', 'workbench', 'ApiStepsPane.vue')

let fails = 0
let checks = 0
function eq(actual: unknown, expected: unknown, label: string) {
  checks++
  if (actual !== expected) {
    fails++
    console.error(`✗ ${label}\n    期望 ${JSON.stringify(expected)}，实得 ${JSON.stringify(actual)}`)
  }
}
function count(re: RegExp, s: string): number {
  return (s.match(re) ?? []).length
}
/** 取一段源码（从 from 到下一个 to）—— 用于把断言局限在函数体内 */
function slice(s: string, from: string, to: string): string {
  const i = s.indexOf(from)
  if (i < 0) return ''
  const j = s.indexOf(to, i + from.length)
  return j < 0 ? s.slice(i) : s.slice(i, j)
}
/**
 * 取一段源码，**先断言这段真的取到了**，再交给调用方。
 *
 * 为什么必须有这个助手（2026-10-14 二期 Task 10 复审并入项）：本文件第 6/7 组是
 * **否定式**断言（"签名里没有 api_id"、"挂载点没有 :api-id"），而 slice 找不到锚点时
 * 返回空串 —— 空串上做否定断言**恒真**。实测把 WorkbenchView 的 `<data-bank-drawer`
 * 改名（矩阵第 4 行的钉子整体消失）后，34 条断言仍全绿。
 *
 * 这是本仓记录过的同一个烂法（"形状守卫断言会跟着实现烂掉"）：否定式断言在目标消失时
 * 会永真。判据是**锚点**而非被测目标本身 —— 锚点（函数名、组件标签）比"有没有多一个
 * 属性"稳定得多，所以锚点丢失必须单独报红，不能悄悄降级成"通过"。
 */
function sliceOrFail(s: string, from: string, to: string, label: string): string {
  const got = slice(s, from, to)
  eq(got.length > 0, true, `前置：取到了「${label}」这段源码（否则后续否定式断言永真）`)
  return got
}

// ---- 1) runOperation options 契约 ----
eq(
  /api_id\?: string \| null/.test(bankApi), true,
  '★ runOperation 的 options 声明了 api_id?: string | null',
)
eq(
  /if \(options\?\.api_id\) body\.api_id = options\.api_id/.test(bankApi), true,
  '★ api_id 为空/null/undefined 都不发这个键',
)
eq(
  /if \(options\?\.write_project_vars\) body\.write_project_vars = true/.test(bankApi), true,
  '★ write_project_vars 仍是"显式传 true 才发"（默认不发）',
)
eq(
  /options\?: \{\s*\n\s*request_ctx\?:/.test(bankApi), true,
  '★ runOperation 第三个形参是 options 对象（旧的位置参数形态已删）',
)
// 响应两字段：不声明的话 `data.interface_written_vars` 直接 TS 编译错，
// 但**只声明不消费**同样要防（消费点在下面第 8 组）
eq(
  /interface_written_vars\?: Record<string, unknown>/.test(bankApi), true,
  '★ OperationRunResult 声明了 interface_written_vars',
)
eq(
  /interface_skipped_vars\?: \{ name: string; reason: string \}\[\]/.test(bankApi), true,
  '★ OperationRunResult 声明了 interface_skipped_vars',
)

// ---- 2) 三个调用点都真的带了 api_id ----
const dialogRun = slice(dialog, 'async function onWriteRule(', 'const aiTip = computed')
eq(
  /runOperation\(props\.projectId, opId, \{/.test(dialogRun), true,
  '★ BankOpDialog 的行内写入按钮走 options 形态',
)
eq(
  /api_id: props\.apiId \?\? undefined/.test(dialogRun), true,
  '★ BankOpDialog 把 props.apiId 透传（undefined 时 runOperation 不发键）',
)
eq(
  /write_project_vars: true/.test(dialogRun), true,
  '★ BankOpDialog 的行内写入按钮显式勾 write_project_vars（矩阵第 1 行）',
)
eq(
  /target_var: varName/.test(dialogRun) && /target_scope: scope/.test(dialogRun), true,
  '★ 行内写入带上 target_var / target_scope，只写本行（不批量）',
)

const drawerRun = slice(drawer, 'async function onRunOp(', '// ---- 变量 ----')
eq(
  /runOperation\(props\.projectId, row\.id, \{/.test(drawerRun), true,
  '★ DataBankDrawer 的「运行」走 options 形态',
)
eq(
  /api_id: props\.apiId \?\? undefined/.test(drawerRun), true,
  '★ DataBankDrawer 的「运行」透传 props.apiId（矩阵第 3 行）',
)
// 判据取代码行 `write_project_vars: true`（不能只搜词：注释里就写着"不勾
// write_project_vars"，搜词会被自己的注释骗红）
eq(
  count(/write_project_vars: true/g, drawerRun), 0,
  '★ DataBankDrawer 的「运行」**不勾** write_project_vars（只想看结果）',
)

const exampleRun = slice(example, 'async function onTestStep(', '/** 同一步重跑覆盖旧结果')
eq(
  /runOperation\(pid, opId, \{/.test(exampleRun), true,
  '★ ExampleEditor 的「测试这一步」走 options 形态',
)
eq(
  /api_id: props\.modelValue\?\.api_id \?\? undefined/.test(exampleRun), true,
  '★ ExampleEditor 的「测试这一步」透传当前接口 id（矩阵第 2 行）',
)
eq(
  count(/write_project_vars: true/g, exampleRun), 0,
  '★ ExampleEditor 的「测试这一步」**不勾** write_project_vars',
)

// ---- 3) 旧位置参数形态一处都不剩 ----
// 逐个钉旧形态的**原文**：正则扫"第 3 个实参不是 {"那种写法会误伤注释与文档
// （bank.ts 的 docstring 里就写着签名），逐个原文比对既准又能被变异打中。
eq(
  /runOperation\(props\.projectId, opId, null, true\)/.test(dialog), false,
  '★ BankOpDialog 没有残留 `runOperation(pid, opId, null, true)` 旧形态',
)
eq(
  /runOperation\(props\.projectId, row\.id, approval\.requestCtx\)/.test(drawer), false,
  '★ DataBankDrawer 没有残留 `runOperation(pid, id, ctx)` 旧形态',
)
eq(
  /runOperation\(pid, opId, approval\.requestCtx\)/.test(example), false,
  '★ ExampleEditor 没有残留 `runOperation(pid, opId, ctx)` 旧形态',
)
eq(
  count(/runOperation\(/g, dialog + drawer + example), 3,
  '★ runOperation 的调用点正好 3 个（新增/删除调用点都要同步这份守卫）',
)

// ---- 4) props 声明 + ExampleEditor 两个挂载点都传 ----
eq(
  /apiId\?: string \| null/.test(slice(dialog, 'const props = defineProps', 'const emit = defineEmits')),
  true, '★ BankOpDialog 声明了 apiId?: string | null prop',
)
eq(
  /apiId\?: string \| null/.test(slice(drawer, 'const props = defineProps', 'const emit = defineEmits')),
  true, '★ DataBankDrawer 声明了 apiId?: string | null prop',
)
// 逐个挂载点钉（不是数总数）：ExampleEditor 的 AI 模板助手挂点已在 Task 7 删除；
// 数据银行抽屉与直挂操作弹窗仍必须各自透传 api_id。
eq(
  /:api-id="props\.modelValue\?\.api_id"/.test(slice(example, '<data-bank-drawer', '/>')),
  true, '★ ExampleEditor 的抽屉挂载点传了 api-id（矩阵第 3 行的入口）',
)
eq(
  /:api-id="props\.modelValue\?\.api_id"/.test(slice(example, '<bank-op-dialog', '/>')),
  true, '★ ExampleEditor 的直挂弹窗挂载点传了 api-id（矩阵第 1/2 行的入口）',
)
eq(
  /:api-id="props\.apiId"/.test(drawer), true,
  '★ DataBankDrawer 把它收到的 apiId 转给抽屉里的 BankOpDialog',
)

// ---- 5) 同一个 prop 分派，不按挂载点分支 ----
// 2026-11-14 Task 11 起是**4 处**：第四个消费点是「试运行闸门」
// （approveOperationRun(..., props.apiId)），与 runOperation 同一个来源。
// 2026-11-12 先是 3 处：转给弹窗 + 运行透传 + 接口变量默认筛选。
// ★ 计数必须剥掉注释再数：注释/文档里为解释而写的 `props.apiId` 会让计数失真。
//   HTML 注释、块注释、行注释三类都要剥（与 data-bank-drawer-filters.test.mts
//   的 `code` 同口径），否则「块注释掉一行初始化」仍会被数进 3 处而假绿。
const drawerCode = drawer
  .replace(/<!--[\s\S]*?-->/g, '')
  .replace(/\/\*[\s\S]*?\*\//g, '')
  .replace(/^[ \t]*\/\/.*$/gm, '')
eq(
  count(/props\.apiId/g, drawerCode), 4,
  '★ DataBankDrawer 里 props.apiId 恰好 4 处消费（转给弹窗 + 运行透传 + 闸门透传 + 接口变量默认筛选）',
)
// ★ 承重：默认筛选必须读的是同一个 prop，不能另造一份上下文。
eq(
  /const ifaceApiFilter = ref<string \| undefined>\(props\.apiId \?\? ''\)/.test(drawerCode),
  true,
  '★ 接口变量默认筛选复用同一个 props.apiId（工作台全局入口不传 → 仍为未选）',
)
eq(
  /api_id: props\.apiId \?\? undefined/.test(drawerRun), true,
  '★ 运行时的 api_id 判据只有 `?? undefined` 一层（没有按挂载点的 if 分支）',
)

// ---- 6) 闸门透传 apiId（Task 11 裁决更新） ----
// 2026-11-14 Task 11：原断言「闸门签名里没有 api_id」已过时 —— 写操作的 COUNT
// 预览必须带接口上下文，否则含 `${vars.interface.*}` 的写操作会 400。
// 新判据：签名收 apiId、且真的传给 confirmWriteRun。
const guardSig = sliceOrFail(guard, 'export async function approveOperationRun(', '): Promise<',
                            'approveOperationRun 的签名')
eq(
  /apiId\?: string \| null/.test(guardSig), true,
  '★ approveOperationRun 的签名收 apiId（Task 11：闸门内的 COUNT 需要接口上下文）',
)
const approveBody = sliceOrFail(guard, 'export async function approveOperationRun(', '\n}\n',
                                'approveOperationRun 的函数体')
eq(
  /confirmWriteRun\(projectId, row, requestCtx, apiId\)/.test(approveBody), true,
  '★ approveOperationRun 把 apiId 透传给 confirmWriteRun',
)

// ---- 7) WorkbenchView 全局入口不传（降级） ----
eq(
  /:api-id/.test(sliceOrFail(workbench, '<data-bank-drawer', '/>', 'WorkbenchView 的抽屉挂载点')), false,
  '★ WorkbenchView 的全局入口**不传** api-id（矩阵第 4 行：降级为只写全局）',
)

// ---- 8) 变量行说明两版 ----
const hint = slice(dialog, '<p class="op-var-global-hint">', '</p>')
eq(
  /bankOp\.globalLeadWithApi/.test(hint)
    && /不勾 = 写入当前接口的接口级变量（立即落库）｜勾 = 写项目级/.test(bankOpZh), true,
  '★ 有 apiId 版文案点明"不勾 = 写当前接口的接口级变量（立即落库）"',
)
eq(
  /<template v-if="hasApiId">/.test(hint) && /<template v-else>/.test(hint), true,
  '★ 说明是两版（v-if/v-else），不是一版硬写死',
)
const elseHalf = hint.slice(hint.indexOf('<template v-else>'))
eq(
  /vars\.interface/.test(elseHalf), false,
  '★ 无 apiId 版**不渲染** interface 半句（渲染了用户会以为接口变量也写进去了）',
)
eq(
  /bankOp\.globalLeadNoApi/.test(elseHalf)
    && /勾「全局」= 写回全局变量/.test(bankOpZh), true,
  '★ 无 apiId 版保留了 global 半句',
)
eq(
  /bankOp\.refInterface/.test(hint.slice(0, hint.indexOf('<template v-else>')))
    && /vars\.interface/.test(bankOpZh), true,
  '★ 有 apiId 版提到了 vars.interface 的引用形态',
)
// 两个命名空间分别回报（合成一句用户分不清哪个变量落在哪一层）
eq(
  /data\.interface_written_vars/.test(dialogRun) && /data\.written_vars/.test(dialogRun), true,
  '★ BankOpDialog 分别消费 interface_written_vars 与 written_vars',
)

// ---- 9) 矩阵第 2/3 行的**静默落库**必须当场说出来 ----
// Task 9 复审 Important：步骤 ▷「测试这一步」与抽屉「运行」带 api 上下文时会把
// 接口级变量**立即落库**（spec 显式语义，不是 bug），但 tooltip 只写「试运行」、
// 结果面只列「捕获的银行变量」（不区分是否落库）—— 而操作编辑弹窗的 ▶ 又明说
// 「只在本弹窗内预览，**不写**全局变量」。**同一个词「试运行」在两处语义相反**，
// 用户会被骗：他以为只是看了一眼结果，实际上库已经改了。
// 修法：响应里 interface_written_vars 非空时，结果面必须当场点明落了哪些、落到哪层。
const buildFn = sliceOrFail(stepFmt, 'export function buildStepTestResult(', 'export function buildStepTestFailure',
                            'buildStepTestResult 实现')
eq(/interface_written_vars/.test(buildFn), true,
  '★ buildStepTestResult 读了 interface_written_vars（静默落库的唯一线索）')
eq(/writeNote/.test(buildFn), true,
  '★ buildStepTestResult 产出 writeNote（否则结果面没有可渲染的东西）')
eq(/stepTestFormat\.writtenVars/.test(stepFmt)
   && /已写入本接口的接口级变量/.test(stepZh), true,
  '★ 文案点明「本接口的接口级变量」——只说「已写入变量」用户不知道该去哪个 Tab 找')
// 单点实现：两个调用点（步骤 ▷ / 抽屉「运行」）共用 buildStepTestResult，
// 所以守卫钉的是**唯一那个 chokepoint**，而不是两处模板各钉一遍。
const failFn = sliceOrFail(stepFmt, 'export function buildStepTestFailure(', '\n}\n',
                           'buildStepTestFailure 实现')
eq(/writeNote/.test(failFn), true, '★ 失败路径也回 writeNote（字段恒在，别让模板拿到 undefined）')
eq(
  /interface\.interface_written_vars|interface_written_vars/.test(stepFmt), true,
  '前置：落库线索来自 interface_written_vars（不是 written_vars——那两条路径不勾写入）',
)
// 结果面渲染：两个消费点各一处
eq(
  /v-if="r\.writeNote"/.test(stepsPane), true,
  '★ ApiStepsPane（步骤 ▷「测试这一步」）渲染 writeNote',
)
eq(
  /v-if="runResultView\.writeNote"/.test(drawer), true,
  '★ DataBankDrawer（抽屉「运行」）渲染 writeNote',
)
// 反面：不许把它塞进 tooltip 了事（tooltip 只在 hover 时可见，而落库是已经发生的事实）
eq(
  /t\('dataBank\.run'\)/.test(drawer) && /run: '试运行'/.test(dataBankZh), true,
  '前置：抽屉的按钮 tooltip 仍是「试运行」（本 task 不改它，改的是结果面）',
)

if (fails) {
  console.error(`\n接线守卫失败：${fails} / ${checks} 条`)
  process.exit(1)
}
console.log(`全部通过（bank-op-run-api-id：${checks} 条断言）`)
