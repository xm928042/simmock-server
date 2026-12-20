/**
 * 数据银行操作编辑器 —— 变量接线守卫（Task 11）。
 *
 * 为什么需要：四个输入面（SQL / URL / Headers / raw Body）与放大窗共用同一份
 * `opForm`。漏接任一面都**不报错**：`${vars.global.x}` 原样落库、真跑时不解析，
 * 用户以为变量已生效。这正是 Task 10 在「试一试」侧踩过的同族缺陷。
 *
 * 判据只钉任务书点名的承重接线（brief + task-11-rulings.md）：
 *   1) 四输入面换成 VarTextArea / VarInput plain（URL），不再有裸 textarea；
 *   2) BodyKvRows 三处挂载点传 vars-enabled + api-id（否则 key/value 行不联想）；
 *   3) api_id 三处缺口补齐：buildPayload / countBankOperation / confirmWriteRun
 *      + approveOperationRun；DataBankDrawer / ExampleEditor 调用点透传；
 *   4) 放大窗仍走 expandModel（同一份 opForm 写入通道），readonly 兜底闸不失效；
 *   5) 过时文案「字面比对，变量仅着色预览」在 zh/en 两个键都换成「执行前解析」；
 *   6) 变量名册：打开弹窗时 loadBankVarNames(projectId, apiId)；写入变量后
 *      invalidateBankVars(projectId)。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/bank-op-var-wiring.test.mts
 */
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

const read = (rel: string) => readFileSync(fileURLToPath(new URL(`../${rel}`, import.meta.url)), 'utf8')

const DIALOG = read('src/components/workbench/BankOpDialog.vue')
const BODY = read('src/components/workbench/BodyKvRows.vue')
const DRAWER = read('src/components/workbench/DataBankDrawer.vue')
const EXAMPLE = read('src/components/workbench/ExampleEditor.vue')
const BANK_API = read('src/api/bank.ts')
const GUARD = read('src/utils/bankWriteGuard.ts')
const ZH = read('src/locales/zh-CN/exampleEditor.ts')
const EN = read('src/locales/en/exampleEditor.ts')
const PKG = read('package.json')

let fails = 0
let checks = 0
function eq(actual: unknown, expected: unknown, label: string) {
  checks++
  if (actual !== expected) {
    fails++
    console.error(`✗ ${label}\n    期望 ${JSON.stringify(expected)}，实得 ${JSON.stringify(actual)}`)
  }
}
function yes(cond: boolean, label: string) {
  eq(cond, true, label)
}
function count(re: RegExp, s: string): number {
  return (s.match(re) ?? []).length
}
/** 取一段源码；找不到锚点返回空串。**否定式断言前必须用 sliceOrFail**，
 *  否则目标消失后空串上的否定断言恒真（本仓已踩过）。 */
function slice(s: string, from: string, to: string): string {
  const i = s.indexOf(from)
  if (i < 0) return ''
  const j = s.indexOf(to, i + from.length)
  return j < 0 ? s.slice(i) : s.slice(i, j)
}
function sliceOrFail(s: string, from: string, to: string, label: string): string {
  const got = slice(s, from, to)
  yes(got.length > 0, `前置：取到了「${label}」这段源码（否则后续断言永真）`)
  return got
}
/** 模板区（去掉 <style>，避免样式块里的同名类冒充挂载点）。 */
const templateOf = (s: string) => s.slice(0, s.indexOf('<style'))

// ---- 1) 四个输入面 ----
const template = templateOf(DIALOG)
eq(
  count(/<var-text-area/g, template), 3,
  '★ SQL / Headers / raw Body 三面都换成 VarTextArea',
)
eq(
  count(/<textarea/g, template), 0,
  '★ 模板里不再有裸 <textarea>（四个输入面全部接线）',
)
// 锚点不带收尾 `>`：P1-1 后外层 div 多了 role="group" :aria-label（无障碍补偿）。
const urlField = sliceOrFail(template, '<div class="op-url-field"', 'class="op-url-acts"', 'URL 输入区')
yes(/<var-input/.test(urlField), '★ URL 面换成 VarInput')
yes(/(^|\s)plain(\s|$|\n)/.test(urlField), '★ URL 的 VarInput 走 plain（与值输入同一套联想）')
yes(
  /:model-value="opForm\.http_url \?\? ''"/.test(urlField)
    && /@update:model-value="opForm\.http_url = \$event"/.test(urlField),
  '★ URL 仍绑定 opForm.http_url（同一份表单；可空字段走受控写回）',
)

// ---- 2) BodyKvRows 三处挂载点 ----
const kvMounts = [...template.matchAll(/<body-kv-rows[\s\S]*?\/>/g)].map((m) => m[0])
eq(kvMounts.length, 3, '前置：模板里有三个 body-kv-rows 挂载点（params / urlencoded / form_data）')
eq(
  kvMounts.every((s) => /(^|\s)vars-enabled(\s|$|\n)/.test(s)),
  true,
  '★ 三个挂载点都传 vars-enabled（否则 key/value 行不启用变量联想/预览）',
)
eq(
  kvMounts.every((s) => /:api-id="apiId \?\? null"/.test(s)),
  true,
  '★ 三个挂载点都传 api-id（接口级变量名册的上下文）',
)

// ---- 3) api_id 三处缺口 ----
const previewType = sliceOrFail(BANK_API, 'export interface OperationPreviewPayload {', '\n}\n', 'OperationPreviewPayload')
yes(/api_id\?: string \| null/.test(previewType), '★ 草稿试运行 payload 声明了 api_id')
const buildPayload = sliceOrFail(DIALOG, 'function buildPayload(', 'async function onRun(', 'buildPayload')
yes(
  /api_id: props\.apiId \?\? undefined/.test(buildPayload),
  '★ buildPayload 把 props.apiId 透传给草稿试运行（null/undefined 都不发键）',
)
const countFn = sliceOrFail(BANK_API, 'export async function countBankOperation(', '\n}\n', 'countBankOperation')
yes(/_?apiId\?: string \| null/.test(countFn), '★ countBankOperation 接受 apiId')
const confirmSig = sliceOrFail(GUARD, 'export async function confirmWriteRun(', '): Promise<boolean>', 'confirmWriteRun 签名')
yes(/apiId\?: string \| null/.test(confirmSig), '★ confirmWriteRun 接受 apiId')
const confirmBody = sliceOrFail(GUARD, 'export async function confirmWriteRun(', '\n}\n', 'confirmWriteRun 函数体')
yes(
  /countBankOperation\(projectId, row\.id, requestCtx, apiId\)/.test(confirmBody),
  '★ confirmWriteRun 把 apiId 透传给 COUNT',
)
const approveSig = sliceOrFail(GUARD, 'export async function approveOperationRun(', '): Promise<', 'approveOperationRun 签名')
yes(/apiId\?: string \| null/.test(approveSig), '★ approveOperationRun 接受 apiId（写操作行数预览必须带接口上下文）')
const approveBody = sliceOrFail(GUARD, 'export async function approveOperationRun(', '\n}\n', 'approveOperationRun 函数体')
yes(
  /confirmWriteRun\(projectId, row, requestCtx, apiId\)/.test(approveBody),
  '★ approveOperationRun 把 apiId 透传给 confirmWriteRun',
)
const drawerRun = sliceOrFail(DRAWER, 'async function onRunOp(', 'runningId.value = row.id', 'DataBankDrawer.onRunOp')
yes(
  /approveOperationRun\(props\.projectId, row, props\.apiId \?\? undefined\)/.test(drawerRun),
  '★ DataBankDrawer 的试运行闸门透传 props.apiId',
)
const exampleTest = sliceOrFail(EXAMPLE, 'async function onTestStep(', 'testingStepIdx.value', 'ExampleEditor.onTestStep')
yes(
  /approveOperationRun\(pid, op, props\.modelValue\?\.api_id \?\? undefined\)/.test(exampleTest),
  '★ ExampleEditor 的「测试这一步」闸门透传当前接口 id',
)

// ---- 4) 放大窗与卡内同一份写入通道 ----
yes(/v-model:text="expandModel"/.test(template), '★ 放大窗仍走 expandModel（单一写入通道）')
const expandModel = sliceOrFail(DIALOG, 'const expandModel = computed<string>({', '// ---- 格式化 / 复制 ----', 'expandModel')
const expandFields = ['sql_text', 'http_url', 'httpHeadersText', 'http_body']
eq(
  expandFields.every((f) => new RegExp(`f\\.${f}`).test(expandModel)),
  true,
  '★ expandModel 覆盖 SQL / URL / Headers / Body 四个字段（漏一面 = 放大窗吞掉该面的变量）',
)
yes(/if \(props\.readonly\) return/.test(expandModel), '★ 放大窗 readonly 兜底闸仍在（禁止绕过 :readonly）')

// ---- 5) 过时文案（钉具体键，不做全文件禁词） ----
const zhHint = sliceOrFail(ZH, "matchModeHint:", "\n", 'zh matchModeHint')
yes(!/字面比对|变量仅着色预览/.test(zhHint), '★ zh matchModeHint 不再声称「字面比对 / 变量仅着色预览」')
yes(/执行前解析/.test(zhHint), '★ zh matchModeHint 明确「变量将在执行前解析」')
const zhDetail = sliceOrFail(ZH, "matchModeDetail:", "\n", 'zh matchModeDetail')
yes(!/字面比对|变量仅着色预览/.test(zhDetail), '★ zh matchModeDetail 不再声称「字面比对 / 变量仅着色预览」')
yes(/执行前解析/.test(zhDetail), '★ zh matchModeDetail 明确「变量将在执行前解析」')
const enHint = sliceOrFail(EN, "matchModeHint:", "\n", 'en matchModeHint')
yes(!/only highlighted in the preview/i.test(enHint), '★ en matchModeHint 不再声称「only highlighted in the preview」')
yes(/resolved before execution/i.test(enHint), '★ en matchModeHint 明确「resolved before execution」')
const enDetail = sliceOrFail(EN, "matchModeDetail:", "\n", 'en matchModeDetail')
yes(!/only highlighted in the preview/i.test(enDetail), '★ en matchModeDetail 不再声称「only highlighted in the preview」')
yes(/resolved before execution/i.test(enDetail), '★ en matchModeDetail 明确「resolved before execution」')

// ---- 6) 变量名册 ----
const openWatch = sliceOrFail(DIALOG, 'watch(() => props.modelValue', 'clearPendingPrefill(false)', '打开弹窗的 watch')
yes(
  /loadBankVarNames\(props\.projectId, props\.apiId \?\? null/.test(openWatch),
  '★ 打开弹窗时按 projectId + apiId 预载变量名册',
)
const writeRun = sliceOrFail(DIALOG, 'async function onWriteRule(', 'async function', 'onWriteRule')
yes(
  /invalidateBankVars\(props\.projectId\)/.test(writeRun),
  '★ 写入变量成功后失效名册缓存（否则新变量不在联想里）',
)

// ---- 6b) 名册真的进入候选（BD P1：预载缓存没人读 = 效果为零） ----
const VAR_TEXTAREA = read('src/components/workbench/VarTextArea.vue')
yes(
  /import \{[^}]*loadBankVarNames[^}]*\} from '@\/utils\/bankVarNames'/.test(VAR_TEXTAREA),
  '★ VarTextArea 自加载名册（与 VarInput 同口径；调用方不传 props 也能联想）',
)
// 必须按行首锚定：`async function ensureRoster()` 也含子串 `ensureRoster()`，
// 裸包含断言在删掉调用行后仍绿（R14 变异 M11 实测）。
yes(/^ensureRoster\(\)$/m.test(VAR_TEXTAREA), '★ VarTextArea 在挂载时调用 ensureRoster()')
const refreshFn = sliceOrFail(VAR_TEXTAREA, 'function refreshSuggestions(', 'function closeSuggest', 'refreshSuggestions')
yes(
  /globalNames: globalNameList\.value/.test(refreshFn)
    && /interfaceNames: interfaceNameList\.value/.test(refreshFn),
  '★ 候选读的是合并后的 globalNameList/interfaceNameList（不是只读 props）',
)
const rosterComputed = sliceOrFail(VAR_TEXTAREA, 'const globalNameList = computed', 'async function ensureRoster', '名册合并')
yes(
  /\.\.\.\(props\.globalNames \|\| \[\]\)/.test(rosterComputed)
    && /\.\.\.cachedGlobalNames\.value/.test(rosterComputed)
    && /\.\.\.\(props\.interfaceNames \|\| \[\]\)/.test(rosterComputed)
    && /\.\.\.cachedInterfaceNames\.value/.test(rosterComputed),
  '★ 名册合并 props 与缓存两份来源（global 与 interface 各自都要有缓存来源）',
)

// ---- 6d) 名册加载链：只 import 不算，拉取/合并/竞态/切换清理逐条钉住 ----
// BD 负向变异实测：删 interface 合并、删竞态闸、把 loadBankVarNames 换空实现、
// 删 watch —— 旧断言全绿。以下每条都按函数体切片，并配一条变异。
const ensureFn = sliceOrFail(VAR_TEXTAREA, 'async function ensureRoster', '\nensureRoster()', 'ensureRoster 函数体')
yes(
  /const set = await loadBankVarNames\(pid, api\)/.test(ensureFn),
  '★ ensureRoster 真的调用 loadBankVarNames(pid, api)（只 import 不拉取 = 名册永远为空）',
)
yes(
  /cachedInterfaceNames\.value = \[\.\.\.new Set\(\[\.\.\.cachedInterfaceNames\.value, \.\.\.set\.interface\.map/.test(ensureFn),
  '★ 拉回的接口名册并进候选（缺这行 = 接口变量永不联想）',
)
yes(
  /if \(props\.apiId !== api\) return/.test(ensureFn),
  '★ 在飞响应按 apiId 双快照丢弃（A 的接口名册不能并进 B）',
)
const rosterWatch = sliceOrFail(
  VAR_TEXTAREA,
  'watch([() => props.projectId, () => props.apiId]',
  'void ensureRoster()',
  '名册 watch',
)
yes(
  /\[pid, api\], \[oldPid, oldApi\]/.test(rosterWatch),
  '★ watch 收新旧值（清理旧上下文需要 oldPid/oldApi）',
)
yes(
  /if \(pid !== oldPid\) \{\s*cachedGlobalNames\.value = \[\]\s*cachedInterfaceNames\.value = \[\]\s*\} else if \(api !== oldApi\) \{\s*cachedInterfaceNames\.value = \[\]/.test(rosterWatch),
  '★ 切换上下文清空旧名册（pid 变清两份 / 仅 api 变清 interface —— 与 VarInput 同口径）',
)

// ---- 6c) P1-1：候选浮层不被祖先裁剪 + URL 面皮肤/无障碍落点 ----
// 根因不是某个容器：op-code-input 的 overflow-x:auto、.trc-body-editor 的
// overflow:auto、el-dialog body 都会裁绝对定位子节点。唯一结构性修法是
// Teleport 到 body + fixed 定位（守卫钉住形态，可见性由运行时探针证明）。
yes(/<Teleport to="body">/.test(VAR_TEXTAREA), '★ 候选浮层 Teleport 到 body（一次性免疫所有祖先 overflow）')
const suggestRule = sliceOrFail(VAR_TEXTAREA, '.var-suggest {', '\n}', '.var-suggest 规则')
yes(/position: fixed/.test(suggestRule), '★ .var-suggest 是 fixed（相对视口，不再被祖先裁剪）')
yes(/suggestPos\.left/.test(VAR_TEXTAREA) || /left: suggestPos/.test(VAR_TEXTAREA),
  '★ fixed 坐标由 textarea 的 getBoundingClientRect 计算（不再靠 top:100%）')
// URL 面：VarInput 是多根模板（fragment），class/aria-label 会丢失并告警。
yes(
  /role="group"/.test(urlField) && /:aria-label="t\('bankOp\.urlAria'\)"/.test(urlField),
  '★ URL 面的无障碍名落在外层 role="group"（fragment 根吞掉组件上的 aria-label）',
)
yes(!/class="op-native-input op-url-input"/.test(urlField),
  '★ URL 的 VarInput 不再传 class（fragment 根会丢弃，深色皮肤改由 .op-url-field deep 命中）')
const dialogSrc = template + DIALOG.slice(DIALOG.indexOf('<style'))
yes(/:deep\(\.el-input__wrapper/.test(dialogSrc) && !/:deep\(\.op-url-input/.test(dialogSrc),
  '★ URL 深色皮肤按内部结构写 deep（旧的 .op-url-input 中间层选择器永不匹配）')
// 右侧留位（BD P2）：通用 `.op-req-row :deep(.el-input__wrapper.el-input__wrapper)`
// 与 URL 规则同特异度，谁在后谁赢。URL 整块必须排在通用块之后（38 裁定：
// 靠顺序，不堆三写特异性）；状态规则再排在基础规则之后，否则交互色被反压。
const urlBaseIdx = DIALOG.indexOf('.op-url-field :deep(.el-input__wrapper.el-input__wrapper) {')
const genericIdx = DIALOG.indexOf('.op-req-row :deep(.el-input__wrapper.el-input__wrapper),')
yes(
  genericIdx > 0 && urlBaseIdx > genericIdx,
  '★ URL 规则块排在通用深色皮肤之后（同特异度靠顺序取胜，否则 padding 被压成 10px）',
)
const urlWrapperRule = sliceOrFail(
  DIALOG,
  '.op-url-field :deep(.el-input__wrapper.el-input__wrapper) {',
  '\n}',
  'URL wrapper 规则',
)
yes(
  /padding: 1px 66px 1px 10px/.test(urlWrapperRule) && /border-radius: 8px/.test(urlWrapperRule),
  '★ URL 右侧 66px 留位 + 8px 圆角（给 .op-url-acts 的复制/展开按钮）',
)
const urlHoverIdx = DIALOG.indexOf('.op-url-field :deep(.el-input__wrapper.el-input__wrapper:hover)')
const urlFocusIdx = DIALOG.indexOf('.op-url-field :deep(.el-input__wrapper.el-input__wrapper.is-focus)')
yes(
  urlBaseIdx > 0 && urlHoverIdx > urlBaseIdx && urlFocusIdx > urlBaseIdx,
  '★ URL 的 :hover / .is-focus 状态规则排在基础规则之后（否则被基础 border-color 反压，高亮失效）',
)
yes(
  /\.op-url-field :deep\(\.el-input__wrapper\.el-input__wrapper:hover\)/.test(DIALOG)
    && /\.op-url-field :deep\(\.el-input__wrapper\.el-input__wrapper\.is-focus\)/.test(DIALOG),
  '★ URL 的 :hover / .is-focus 与基础规则同级（双写类名；降到单写会被 4b 基础规则反压）',
)
// 否定判据（配 urlWrapperRule 前置，块缺失不会永真）：基础规则若堆三写（b5），
// 会压过双写状态规则（b4）——正是 aec24cee 的回归形态，交互色恒为基础色。
yes(
  !/\.op-url-field :deep\(\.el-input__wrapper\.el-input__wrapper\.el-input__wrapper\)/.test(DIALOG),
  '★ URL 基础规则不堆三写（三写会压过状态规则，hover/focus 高亮失效）',
)

// ---- 7) 新守卫注册进 npm test 链 ----
yes(
  PKG.includes('scripts/bank-op-var-wiring.test.mts'),
  '★ 新守卫已注册进 package.json 的 npm test 链（否则永远不会跑）',
)

if (fails) {
  console.error(`\n接线守卫失败：${fails} / ${checks} 条`)
  process.exit(1)
}
console.log(`全部通过（bank-op-var-wiring：${checks} 条断言）`)
