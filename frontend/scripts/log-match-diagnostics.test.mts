/**
 * 日志详情「匹配诊断」接线守卫（406 具体原因）。
 *
 * 实拍缺陷：用户配好接口与响应模板后调用返回 406，助手与抽屉都只说
 * 「未命中模板」——没人告诉他「请求头 x-tag 缺失」。后端 0088 起把逐模板
 * 失败原因落进 `match_diagnostics`；本守卫钉住前端的归一与展示接线：
 *
 *   1. 纯函数：脏形态降级、上界与后端同口径、**期望值/实际值永不进入视图**；
 *   2. 抽屉真实模板：有诊断才渲染、列表逐行展示、值不显示；
 *   3. 中英文案：关键键两侧都有（缺键会把 key 显示给用户）。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/log-match-diagnostics.test.mts
 */
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { parse } from '@vue/compiler-sfc'
import {
  MATCH_DIAG_MAX_CONDITIONS,
  MATCH_DIAG_MAX_EXAMPLES,
  MATCH_DIAG_MAX_METHODS,
  MATCH_DIAG_MAX_VARS,
  normalizeMatchDiagnostics,
} from '../src/utils/logMatchDiagnostics.ts'

const root = fileURLToPath(new URL('..', import.meta.url))
const read = (p: string) => readFileSync(`${root}${p}`, 'utf8')

let pass = 0
let fails = 0
function check(label: string, fn: () => void) {
  try {
    fn()
    pass += 1
    console.log(`✓ ${label}`)
  } catch (e) {
    fails += 1
    console.error(`✗ ${label}: ${(e as Error).message.split('\n')[0]}`)
  }
}

function stripComments(src: string): string {
  return src
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .replace(/^[ \t]*\/\/.*$/gm, '')
}

function example(overrides: Record<string, unknown> = {}) {
  return {
    example_id: 12,
    name: 'vip',
    is_default: true,
    mode: 'all',
    reason: 'conditions_failed',
    failed: [{
      group: 'headers', key: 'x-tag', operator: 'equalTo', kind: 'missing',
    }],
    failed_truncated: false,
    ...overrides,
  }
}

// ============================================================================
// 1. 纯函数
// ============================================================================
check('1.1 脏形态与遗留 source-only 记录一律降级为 null', () => {
  for (const raw of [
    null, undefined, 'x', 42, [], true,
    { source: 'stub' },
    { source: 'miss' },
    { source: 'pre_step_error', detail: 'boom' },
  ]) {
    assert.equal(normalizeMatchDiagnostics(raw), null)
  }
})

check('1.1b UUID example_id 与白名单 body_format/content_type 保留', () => {
  const uuid = 'd1fa8ade-0576-4e67-9d4f-f2f6aff77620'
  const view = normalizeMatchDiagnostics({
    source: 'stub_miss',
    reason: 'conditions_failed',
    body_format: 'form_urlencoded',
    content_type: 'application/x-www-form-urlencoded; charset=utf-8',
    examples: [example({ example_id: uuid })],
  })
  assert.ok(view)
  assert.equal(view.examples[0].exampleId, uuid)
  assert.equal(view.bodyFormat, 'form_urlencoded')
  assert.equal(view.contentType, 'application/x-www-form-urlencoded')
})

check('1.2 合法结构映射为 camelCase 视图', () => {
  const view = normalizeMatchDiagnostics({
    reason: 'conditions_failed',
    examples: [example({
      failed: [{
        group: 'HEADER', key: 'X-Tag', operator: 'equalTo',
        kind: 'missing', missing_vars: ['vars.global.token'],
      }],
    })],
    truncated: false,
  })
  assert.ok(view)
  assert.equal(view.reason, 'conditions_failed')
  const ex = view.examples[0]
  assert.equal(ex.exampleId, 12)
  assert.equal(ex.name, 'vip')
  assert.equal(ex.isDefault, true)
  assert.equal(ex.failed[0].group, 'headers')
  assert.equal(ex.failed[0].key, 'X-Tag')
  assert.deepEqual(ex.failed[0].missingVars, ['vars.global.token'])
})

check('1.3 未知 kind 降级为 mismatch，未知 example reason 丢弃', () => {
  const view = normalizeMatchDiagnostics({
    reason: 'conditions_failed',
    examples: [
      example({
        failed: [{ group: 'query', key: 'env', kind: 'what', operator: 'x' }],
      }),
      example({ reason: 'nonsense' }),
      'junk',
    ],
  })
  assert.ok(view)
  assert.equal(view.examples.length, 1)
  assert.equal(view.examples[0].failed[0].kind, 'mismatch')
})

check('1.4 无模板：examples 空时 reason 归一为 no_response_templates', () => {
  const view = normalizeMatchDiagnostics({
    reason: 'conditions_failed', examples: [],
  })
  assert.deepEqual(view, {
    reason: 'no_response_templates', examples: [], truncated: false,
    allowedMethods: [],
  })
})

check('1.5 上界与后端同口径（模板 / 条件 / 变量名）', () => {
  const manyExamples = Array.from(
    { length: MATCH_DIAG_MAX_EXAMPLES + 3 },
    (_, i) => example({ example_id: i + 1 }),
  )
  const manyConditions = Array.from(
    { length: MATCH_DIAG_MAX_CONDITIONS + 4 },
    (_, i) => ({
      group: 'query', key: `q${i}`, operator: 'equalTo', kind: 'missing',
    }),
  )
  const manyVars = Array.from(
    { length: MATCH_DIAG_MAX_VARS + 2 }, (_, i) => `vars.global.v${i}`,
  )
  const view = normalizeMatchDiagnostics({
    reason: 'conditions_failed',
    examples: [example({ failed: manyConditions }), ...manyExamples],
    truncated: true,
  })
  assert.ok(view)
  assert.equal(view.examples.length, MATCH_DIAG_MAX_EXAMPLES)
  assert.equal(view.examples[0].failed.length, MATCH_DIAG_MAX_CONDITIONS)
  assert.equal(view.truncated, true)
  const withVars = normalizeMatchDiagnostics({
    reason: 'conditions_failed',
    examples: [example({
      failed: [{
        group: 'headers', key: 'a', operator: 'equalTo',
        kind: 'variable_undefined', missing_vars: manyVars,
      }],
    })],
  })
  assert.equal(withVars?.examples[0].failed[0].missingVars.length,
    MATCH_DIAG_MAX_VARS)
})

check('1.6 期望值 / 实际值永不进入视图（后端即使误塞也丢弃）', () => {
  const view = normalizeMatchDiagnostics({
    reason: 'conditions_failed',
    examples: [example({
      failed: [{
        group: 'headers', key: 'x-tag', operator: 'equalTo', kind: 'mismatch',
        expected: 'vip-secret-9', actual: 'guest-9', rendered: 'vip-secret-9',
      }],
    })],
  })
  const dumped = JSON.stringify(view)
  assert.equal(dumped.includes('vip-secret-9'), false)
  assert.equal(dumped.includes('guest-9'), false)
  assert.equal('expected' in (view!.examples[0].failed[0] as object), false)
})

check('1.7 404 原因与已配置方法：大写/去重/上界/注入过滤', () => {
  // 五类 404 reason 都比 406 的两档更具体，不能被归一降级回 406 语义。
  for (const reason of [
    'project_not_found', 'method_not_matched', 'path_not_matched',
    'path_match_failed', 'path_not_evaluated',
  ]) {
    assert.equal(normalizeMatchDiagnostics({ reason })?.reason, reason,
      `${reason} 被降级`)
  }
  // 原始 examples 非空但全被丢弃时，不能断言「一个模板都没有」。
  const dirty = normalizeMatchDiagnostics({
    reason: 'conditions_failed',
    examples: [{ nope: true }, { reason: 'nonsense' }],
  })
  assert.equal(dirty?.reason, 'conditions_failed')
  assert.deepEqual(dirty?.examples, [])
  // 内层「条件被截断」必须原样带到视图，抽屉据此提示「还有更多条件」。
  const truncated = normalizeMatchDiagnostics({
    reason: 'conditions_failed',
    examples: [example({ failed_truncated: true })],
  })
  assert.equal(truncated?.examples[0].failedTruncated, true)
  const longVar = 'vars.global.' + 'x'.repeat(300)
  const capped = normalizeMatchDiagnostics({
    reason: 'conditions_failed',
    examples: [example({
      failed: [{
        group: 'body', key: 'a', operator: 'equalTo',
        kind: 'variable_undefined', missing_vars: [longVar],
      }],
    })],
  })
  assert.equal(capped?.examples[0].failed[0].missingVars[0].length, 120)
})

check('1.8 404 已配置方法：大写/去重/上界/注入过滤', () => {
  const view = normalizeMatchDiagnostics({
    reason: 'METHOD_NOT_MATCHED',
    allowed_methods: [
      'get', 'GET', 7, '<b>', 'p'.repeat(20),
      ...Array.from({ length: MATCH_DIAG_MAX_METHODS + 3 }, (_, i) => `M${i}`),
    ],
  })
  assert.ok(view)
  assert.equal(view.reason, 'method_not_matched')
  assert.deepEqual(view.allowedMethods.slice(0, 2), ['GET', 'PPPPPPPPPP'])
  assert.ok(view.allowedMethods.length <= MATCH_DIAG_MAX_METHODS)
  assert.equal(JSON.stringify(view).includes('<b>'), false)
  assert.equal(JSON.stringify(view).includes('<B>'), false)
  // 未知 reason 仍按 406 的两档降级
  const unknown = normalizeMatchDiagnostics({ reason: 'what', examples: [] })
  assert.equal(unknown?.reason, 'no_response_templates')
})

// ============================================================================
// 2. 抽屉接线
// ============================================================================
const drawerSrc = read('src/components/workbench/LogDetailDrawer.vue')
const drawerSfc = parse(drawerSrc, { filename: 'LogDetailDrawer.vue' })
const drawerTemplate = drawerSfc.descriptor.template?.content ?? ''
const drawerScript = stripComments(
  drawerSfc.descriptor.scriptSetup?.content ?? '',
)
/* 规则码 → 文案的映射已收进 utils/matchRuleLabel.ts（单一真源，2026-11-17）。
   守卫不能只钉抽屉自己的副本：映射搬走后抽屉仍可能显示内部码（exact）。
   所以 rule* 键改钉**唯一实现**，另钉抽屉确实调用了它。 */
const matchRuleScript = stripComments(read('src/utils/matchRuleLabel.ts'))

check('2.1 SFC 解析无错误且取到模板/脚本', () => {
  assert.equal(drawerSfc.errors.length, 0)
  assert.ok(drawerTemplate.length > 1000)
  assert.ok(drawerScript.length > 1000)
})

check('2.2 只在有诊断时渲染，且逐行展示', () => {
  const start = drawerTemplate.indexOf('data-testid="log-match-diagnostics"')
  assert.ok(start > 0, '缺少匹配诊断区块')
  const sectionStart = drawerTemplate.lastIndexOf('<section', start)
  const block = drawerTemplate.slice(
    sectionStart, drawerTemplate.indexOf('</section>', start),
  )
  assert.match(block, /v-if="matchDiagLines\.length"/)
  assert.match(block, /v-for="\(line, i\) in matchDiagLines"/)
  assert.match(block, /t\('logs\.matchDiagnosis'\)/)
})

check('2.3 归一来自唯一实现 utils，不在组件里重写', () => {
  assert.match(drawerScript, /normalizeMatchDiagnostics\(/)
  assert.match(drawerScript, /from '@\/utils\/logMatchDiagnostics'/)
  assert.equal(drawerScript.includes('missing_vars'), false,
    '组件不直接读后端蛇形字段（归一在 utils）')
})

check('2.4 抽屉按 reason 分支覆盖 406 与五类 404 原因', () => {
  // 只查文案键不够：分支条件被改坏时键还在（F6 变异曾真绿）。
  for (const reason of [
    'no_response_templates', 'project_not_found', 'method_not_matched',
    'path_not_matched', 'path_match_failed', 'path_not_evaluated',
  ]) {
    assert.match(
      drawerScript,
      new RegExp(`diag\\.reason === '${reason}'`),
      `抽屉未按 ${reason} 分支`,
    )
  }
  for (const key of [
    'matchProjectNotFound', 'matchMethodNotMatched',
    'matchMethodNotMatchedNoList', 'matchMethodSep',
    'matchPathNotMatched', 'matchPathMatchFailed', 'matchPathNotEvaluated',
    'matchMoreConditions', 'matchMoreTemplates',
  ]) {
    assert.match(drawerScript, new RegExp(`logs\\.${key}`), `抽屉未接 ${key}`)
  }
  /* 匹配方式/失败原因的统一映射：抽屉必须走 utils，且四个匹配方式都有文案 */
  assert.match(drawerScript, /matchRuleLabel\(d\.matched_rule\)/,
    '抽屉的 matched_rule 展示未走 matchRuleLabel')
  assert.match(drawerScript, /from '@\/utils\/matchRuleLabel'/,
    '抽屉未从 utils/matchRuleLabel 引入映射')
  for (const rule of ['exact', 'template', 'contains', 'regex']) {
    assert.match(matchRuleScript, new RegExp(`${rule}: 'logs\\.rule`),
      `映射未接匹配方式 ${rule}`)
  }
})

check('2.5 兜底/禁用/静态资源/拦截规则都有中文文案', () => {
  for (const rule of [
    'project_disabled', 'fallback_error', 'fallback_upstream',
    'invalid_asset_body', 'route_reject',
  ]) {
    assert.match(matchRuleScript, new RegExp(`${rule}: 'logs\\.rule`),
      `唯一映射未接 ${rule}`)
  }
})

check('2.6 不把请求/响应原文带进诊断区块', () => {
  const marker = drawerTemplate.indexOf('data-testid="log-match-diagnostics"')
  assert.ok(marker > 0)
  const sectionStart = drawerTemplate.lastIndexOf('<section', marker)
  const block = drawerTemplate.slice(
    sectionStart, drawerTemplate.indexOf('</section>', marker),
  )
  for (const banned of [
    'request_headers', 'request_body', 'response_body', 'expected', 'actual',
  ]) {
    assert.equal(block.includes(banned), false,
      `诊断区块模板不得引用 ${banned}`)
  }
})

check('2.7 条件/模板截断提示接在真实信号上', () => {
  assert.match(drawerScript, /examples\.some\(\(ex\) => ex\.failedTruncated\)/)
  assert.match(drawerScript, /diag\.truncated/)
})

check('2.8 算子码经 operatorLabel 本地化（不得显示 equalTo）', () => {
  assert.match(drawerScript, /from '@\/utils\/matchOps'/,
    '抽屉未引入算子标签的唯一实现')
  assert.match(drawerScript, /operator: operatorLabel\(cond\.operator\)/,
    'matchCondMismatch 的 operator 仍是后端内部码')
  assert.equal(/operator: cond\.operator\b/.test(drawerScript), false,
    '不得把 cond.operator 原样交给文案（等价于「不满足 equalTo 条件」）')
})

// ============================================================================
// 3. 中英文案
// ============================================================================
const zh = read('src/locales/zh-CN/logs.ts')
const en = read('src/locales/en/logs.ts')
check('3.1 关键键中英成对存在', () => {
  for (const key of [
    'matchDiagnosis', 'matchNoTemplates', 'matchTemplateLabel',
    'matchTemplateUnnamed', 'matchTemplateDefault', 'matchTemplate',
    'matchAnyTemplate', 'matchDisabledTemplate', 'matchCondSep',
    'matchCondMissing', 'matchCondUnexpected', 'matchCondMismatch',
    'matchCondVarUndefined', 'matchCondVarUndefinedNoNames',
    'matchCondBadExpr', 'matchGroupHeaders', 'matchGroupQuery',
    'matchGroupBody', 'matchGroupPath', 'matchMoreTemplates',
    'matchProjectNotFound', 'matchMethodNotMatched',
    'matchMethodNotMatchedNoList', 'matchMethodSep',
    'matchPathNotMatched', 'matchPathMatchFailed', 'matchPathNotEvaluated',
    'matchMoreConditions',
    'ruleProjectDisabled', 'ruleFallbackError', 'ruleFallbackUpstream',
    'ruleInvalidAssetBody', 'ruleRouteReject', 'ruleStubMiss',
    'matchBodyFormatHint', 'matchBodyFormatHintWithCt',
  ]) {
    assert.match(zh, new RegExp(`^\\s*${key}:`, 'm'), `zh 缺 ${key}`)
    assert.match(en, new RegExp(`^\\s*${key}:`, 'm'), `en 缺 ${key}`)
  }
})

check('3.2 文案不承诺展示值（只描述键名与类别）', () => {
  assert.equal(/matchCond\w+: '.*(期望值|实际值|expected|actual value)/.test(zh), false)
  assert.equal(/matchCond\w+: '.*(expected value|actual value)/.test(en), false)
})

check('3.3 无生效条件文案不武断：未声明条件与全部禁用同一档', () => {
  assert.match(zh, /matchDisabledTemplate: '.*未声明/)
  assert.match(en, /matchDisabledTemplate: '.*no effective match conditions/)
})

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails > 0) process.exit(1)
console.log('全部通过')
