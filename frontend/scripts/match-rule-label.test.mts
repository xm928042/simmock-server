/**
 * 匹配结论 / 算子标签守卫（已入库；仓库无前端测试运行器）。
 *
 * 缺陷背景（2026-11-17 实测）：中文界面「试一试」结论胶囊显示
 *   **经 exact 命中**
 * —— 后端 `X-Mock-Matched-Rule` 的取值是内部码（exact/template/contains/regex），
 * 前端把它原样插进了 `try.hitBy` 文案。调用日志抽屉的 406 诊断同源：
 * `logs.matchCondMismatch` 把 `equalTo` 等算子码原样拼进「…的值不满足 equalTo 条件」。
 *
 * 判据：
 *   1. 四种匹配方式在 zh/en 两侧都有**与内部码不同**的文案（不许把码当译文）；
 *   2. matched_rule 的失败原因码也有两侧文案；
 *   3. 目录键在 zh/en 双侧真实存在（防只改一侧 / 键名拼错静默渲染键名）；
 *   4. 未知值原样返回 —— 宁可露出内部码，也不许渲染 i18n 键名或空串；
 *   5. 空值按调用方给的占位符返回（日志详情用 '—'，试一试因 v-if 只传非空）。
 *   6. 算子标签复用 matchOps 的唯一真源，同样双侧可译、未知值原样返回。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/match-rule-label.test.mts
 *   或：cd frontend && npm test
 */
import zhCN from '../src/locales/zh-CN.ts'
import en from '../src/locales/en.ts'
import { i18n } from '../src/locales/index.ts'
import { MATCH_RULE_KEYS, matchRuleLabel } from '../src/utils/matchRuleLabel.ts'
import { MATCH_OPERATOR_OPTIONS, operatorLabel } from '../src/utils/matchOps.ts'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { parse } from '@vue/compiler-sfc'

let pass = 0
let fails = 0
function eq(label: string, actual: unknown, expected: unknown) {
  const ok = JSON.stringify(actual) === JSON.stringify(expected)
  if (ok) { pass++; console.log(`✓ ${label}`) }
  else {
    fails++
    console.error(`✗ ${label}\n    实际: ${JSON.stringify(actual)}\n    期望: ${JSON.stringify(expected)}`)
  }
}
function yes(cond: boolean, label: string) {
  if (cond) { pass++; console.log(`✓ ${label}`) }
  else { fails++; console.error(`✗ ${label}`) }
}

const prev = i18n.global.locale.value
function setLocale(loc: 'zh-CN' | 'en') {
  i18n.global.locale.value = loc as typeof prev
}
function leaf(catalog: unknown, key: string): unknown {
  return key.split('.').reduce<any>((o, k) => (o && typeof o === 'object' ? o[k] : undefined), catalog)
}

/* ---------------------------------------------------------------- 1. 映射表 */
console.log('\n[1] matched_rule 映射表')
eq('四种匹配方式都在映射表里', ['exact', 'template', 'contains', 'regex'].filter(
  (k) => !(k in MATCH_RULE_KEYS)), [])
eq('失败原因码都在映射表里', [
  'not_matched', 'stub_miss', 'not_found_api', 'render_failed', 'pre_steps_failed',
  'post_steps_failed', 'project_disabled', 'fallback_error', 'fallback_upstream',
  'invalid_asset_body', 'route_reject',
].filter((k) => !(k in MATCH_RULE_KEYS)), [])
eq('映射表的值只放目录键（不存译文）', Object.entries(MATCH_RULE_KEYS).filter(
  ([, v]) => !v.startsWith('logs.rule')), [])
/* 键位错配（contains 指向 ruleRegex）时「值以 logs.rule 开头」和「译文≠内部码」
   都仍然成立 —— 只有全等断言能抓住。顺序也必须一致（JSON.stringify 逐键比对）。 */
eq('映射表与后端契约全等（防键位错配）', MATCH_RULE_KEYS, {
  exact: 'logs.ruleExact',
  template: 'logs.ruleTemplate',
  contains: 'logs.ruleContains',
  regex: 'logs.ruleRegex',
  not_matched: 'logs.ruleNotMatched',
  stub_miss: 'logs.ruleStubMiss',
  not_found_api: 'logs.ruleNoApi',
  render_failed: 'logs.ruleRenderFailed',
  pre_steps_failed: 'logs.rulePreFailed',
  post_steps_failed: 'logs.rulePostFailed',
  project_disabled: 'logs.ruleProjectDisabled',
  fallback_error: 'logs.ruleFallbackError',
  fallback_upstream: 'logs.ruleFallbackUpstream',
  invalid_asset_body: 'logs.ruleInvalidAssetBody',
  route_reject: 'logs.ruleRouteReject',
})
eq('映射值两两不同（任何错位都会撞键）',
  new Set(Object.values(MATCH_RULE_KEYS)).size, Object.keys(MATCH_RULE_KEYS).length)

/* ------------------------------------------------------- 2. 两侧目录键都存在 */
console.log('\n[2] 两侧目录键真实存在')
const missingZh = Object.values(MATCH_RULE_KEYS).filter((k) => typeof leaf(zhCN, k) !== 'string')
const missingEn = Object.values(MATCH_RULE_KEYS).filter((k) => typeof leaf(en, k) !== 'string')
eq('zh-CN 侧缺键', missingZh, [])
eq('en 侧缺键', missingEn, [])

/* ------------------------------------------------- 3. 译文与内部码必须不同 */
console.log('\n[3] 译文不得等于内部码')
for (const [rule] of Object.entries(MATCH_RULE_KEYS)) {
  setLocale('zh-CN')
  const zh = matchRuleLabel(rule)
  setLocale('en')
  const e = matchRuleLabel(rule)
  yes(zh !== rule && e !== rule, `${rule} → zh「${zh}」/ en「${e}」`)
}

/* ------------------------------------------------------------- 4. 具体文案 */
console.log('\n[4] 具体文案（缺陷现场）')
setLocale('zh-CN')
eq('zh exact', matchRuleLabel('exact'), '精确匹配')
eq('zh template', matchRuleLabel('template'), '模板匹配')
eq('zh contains', matchRuleLabel('contains'), '包含匹配')
eq('zh regex', matchRuleLabel('regex'), '正则匹配')
eq('zh not_matched', matchRuleLabel('not_matched'), '未命中模板')
setLocale('en')
eq('en exact', matchRuleLabel('exact'), 'Exact match')
eq('en template', matchRuleLabel('template'), 'Template match')
eq('en contains', matchRuleLabel('contains'), 'Contains match')
eq('en regex', matchRuleLabel('regex'), 'Regex match')
eq('en not_matched', matchRuleLabel('not_matched'), 'No template matched')

/* ------------------------------------------------------- 5. 边界与未知值 */
console.log('\n[5] 边界与未知值')
setLocale('zh-CN')
eq('空串 → 默认占位符', matchRuleLabel(''), '—')
eq('null → 默认占位符', matchRuleLabel(null), '—')
eq('undefined → 默认占位符', matchRuleLabel(undefined), '—')
eq('自定义占位符', matchRuleLabel('', ''), '')
eq('未知值原样返回（不渲染键名）', matchRuleLabel('future_rule'), 'future_rule')
eq('未知值不吞值', matchRuleLabel('EXACT'), 'EXACT')
eq('原型属性不当成映射（constructor）', matchRuleLabel('constructor'), 'constructor')
eq('原型属性不当成映射（__proto__）', matchRuleLabel('__proto__'), '__proto__')
eq('原型属性不当成映射（toString）', matchRuleLabel('toString'), 'toString')

/* --------------------------------------------------------- 6. 算子标签 */
console.log('\n[6] 算子标签')
setLocale('zh-CN')
eq('zh equalTo', operatorLabel('equalTo'), '等于')
eq('zh matches', operatorLabel('matches'), '正则')
setLocale('en')
eq('en equalTo', operatorLabel('equalTo'), 'Equals')
eq('en contains', operatorLabel('contains'), 'Contains')
eq('未知算子原样返回', operatorLabel('futureOp'), 'futureOp')
eq('空算子 → 空串', operatorLabel(''), '')

/* ------------------------------------------------- 7. 消费方接线（防回归） */
console.log('\n[7] 消费方接线')
const root = fileURLToPath(new URL('..', import.meta.url))
const trySrc = readFileSync(`${root}src/components/workbench/TryRunner.vue`, 'utf8')
const trySfc = parse(trySrc, { filename: 'TryRunner.vue' })
const tryScript = trySfc.descriptor.scriptSetup?.content ?? ''
const tryTemplate = trySfc.descriptor.template?.content ?? ''
yes(trySfc.errors.length === 0, 'TryRunner SFC 解析无错误')
yes(/from '@\/utils\/matchRuleLabel'/.test(tryScript), 'TryRunner 引入 matchRuleLabel')
/* 行锚定：只在真正渲染 sr-hit 的那一行找，注释/字符串里出现不算。
   同时钉负向：这一行不得再把 sendResult.hitRule 原样交给文案 —— 那正是
   「经 exact 命中」的原始写法。 */
const hitLine = tryTemplate.split('\n').find((l) => l.includes("t('try.hitBy'")) ?? ''
yes(hitLine.includes('matchRuleLabel(sendResult.hitRule)'),
  'hitBy 的 rule 参数经过 matchRuleLabel')
yes(!/rule:\s*sendResult\.hitRule\b/.test(hitLine),
  'hitBy 的 rule 参数不得直接是后端内部码')

const drawerSrc = readFileSync(`${root}src/components/workbench/LogDetailDrawer.vue`, 'utf8')
const drawerSfc = parse(drawerSrc, { filename: 'LogDetailDrawer.vue' })
const drawerScript = drawerSfc.descriptor.scriptSetup?.content ?? ''
yes(/from '@\/utils\/matchOps'/.test(drawerScript), '日志抽屉引入 operatorLabel')
yes(/operator:\s*operatorLabel\(cond\.operator\)/.test(drawerScript),
  '406 诊断的算子经过 operatorLabel')
/* 抽屉是 matched_rule 的第二个展示点。单独跑本文件时也必须能抓住它回退裸值
   （审计 F2：只靠 log-match-diagnostics 的 2.4 会在单跑时漏报）。 */
yes(/from '@\/utils\/matchRuleLabel'/.test(drawerScript),
  '日志抽屉引入 matchRuleLabel')
yes(/matchRuleLabel\(d\.matched_rule\)/.test(drawerScript),
  '日志详情的匹配方式经过 matchRuleLabel')
yes(!/\[t\('logs\.kvMatchType'\)\]:\s*(ruleLabel|d\.matched_rule)\b/.test(drawerScript),
  '日志详情的匹配方式不得直接展示后端内部码')
/* 逐条判定的短标签是第二份「算子码 → 文案键」映射（TryRunner 的 DRY_OP_KEY）。
   它没有从 MATCH_OPERATOR_OPTIONS 派生，值域必须与唯一选项表逐项对齐，
   否则新增算子时漏改一处会回退显示内部码（审计 F4）。 */
const dryBlock = tryScript.match(/const DRY_OP_KEY[^=]*=\s*\{([\s\S]*?)\n\}/)
yes(Boolean(dryBlock), 'TryRunner 的 DRY_OP_KEY 形状可解析')
const dryKeys = (dryBlock?.[1] ?? '').match(/([A-Za-z][A-Za-z0-9]*)\s*:/g) ?? []
eq('DRY_OP_KEY 的值域 = MATCH_OPERATOR_OPTIONS 的值域',
  dryKeys.map((k) => k.replace(/\s*:$/, '')).sort(),
  MATCH_OPERATOR_OPTIONS.map((o) => o.value).sort())

setLocale(prev as 'zh-CN' | 'en')

console.log(`\n${fails === 0 ? '全部通过' : `失败 ${fails} 条`}（${pass} 通过 / ${fails} 失败）`)
if (fails > 0) process.exit(1)
