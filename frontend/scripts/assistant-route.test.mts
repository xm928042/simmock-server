/**
 * 确认卡通道分派 + SQL 载荷构造的行为测试（纯函数，无 jsdom）。
 *
 * 为什么不用文本断言：`ai-assistant-actions.test.mts` 只能钉「某个名字出现过」，
 * 钉不住「分支归属」与「参数取值」——第四轮审计实测 5 类真实退化（交换分支、
 * 丢字段、before/after 互换、删空名拦截、摘要传空串）在 40/40 全绿下通过。
 * 这里改成直接跑函数：真值表 + 完整对象断言。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/assistant-route.test.mts
 * 预期末行「全部通过」，退出码 0。
 */
import {
  buildSqlCardRequest,
  parsePreSteps,
  routeDiffCard,
  type SqlCardRequest,
} from '../src/utils/assistantActionRoute.ts'

let pass = 0
let fails = 0
function yes(cond: boolean, label: string) {
  if (cond) { pass++; console.log(`✓ ${label}`) }
  else { console.error(`✗ ${label}`); fails++ }
}
function eq(actual: unknown, expected: unknown, label: string) {
  const ok = JSON.stringify(actual) === JSON.stringify(expected)
  if (!ok) console.error(`  实际=${JSON.stringify(actual)} 期望=${JSON.stringify(expected)}`)
  yes(ok, label)
}

console.log('\n== routeDiffCard 真值表 ==')
// 判据：只认「渠道 + 能力」都自洽的组合，其余一律 reject（默认拒绝）。
const ROUTES: [string, { capability?: string; payload_kind?: 'response_body' | 'pre_steps' | 'sql' }, string][] = [
  ['SQL 能力（无载荷通道声明）', { capability: 'sql' }, 'sql'],
  ['SQL 载荷通道', { payload_kind: 'sql' }, 'sql'],
  ['两者一致', { capability: 'sql', payload_kind: 'sql' }, 'sql'],
  ['矛盾：SQL 能力 + 模板载荷', { capability: 'sql', payload_kind: 'response_body' }, 'reject'],
  ['矛盾：模板能力 + SQL 载荷', { capability: 'response_template', payload_kind: 'sql' }, 'sql'],
  ['响应体载荷', { payload_kind: 'response_body' }, 'template'],
  ['前置步骤载荷', { payload_kind: 'pre_steps' }, 'template'],
  ['模板能力（老卡无 payload_kind）', { capability: 'response_template' }, 'template'],
  ['前置步骤能力（老卡无 payload_kind）', { capability: 'pre_steps' }, 'template'],
  ['两个字段都没有（审计 I-3 的主场景）', {}, 'reject'],
  ['未知能力', { capability: 'unknown_cap' }, 'reject'],
]
for (const [label, card, expected] of ROUTES) {
  eq(routeDiffCard(card), expected, `${label} → ${expected}`)
}
// 单独一条：能力为空串也必须拒绝（空串是 truthy 判断里最容易被放过的形态）
eq(routeDiffCard({ capability: '' }), 'reject', '空能力串 → reject')

console.log('\n== buildSqlCardRequest：create ==')
const createCard = {
  project_id: 7,
  after: 'SELECT 1',
  name: '  查订单  ',
  datasource_id: 3,
  example_id: 11,
  operation_id: null,
}
const createReq = buildSqlCardRequest(createCard, 99)
eq(createReq, {
  conversation_id: 99,
  project_id: 7,
  sql_text: 'SELECT 1',
  name: '查订单',
  datasource_id: 3,
  bind_example_id: 11,
  operation_id: null,
} as SqlCardRequest, 'create 载荷逐字段正确（name 去空白、bind=example_id）')
yes(createReq?.sql_text === 'SELECT 1', 'sql_text 取自 after（不是 before）')

// 缺一不可的前置条件：任一不满足返回 null，调用方按失败处理
eq(buildSqlCardRequest({ ...createCard }, null), null, 'conversation 为空 → null')
eq(buildSqlCardRequest({ ...createCard, project_id: undefined }, 99), null, '缺 project_id → null')
eq(buildSqlCardRequest({ ...createCard, after: '' }, 99), null, '空 SQL → null')
eq(buildSqlCardRequest({ ...createCard, after: null }, 99), null, 'SQL 为 null → null')
eq(buildSqlCardRequest({ ...createCard, name: '   ' }, 99), null, 'create 空名 → null')
eq(buildSqlCardRequest({ ...createCard, name: undefined }, 99), null, 'create 无 name → null')

console.log('\n== buildSqlCardRequest：update ==')
const updateReq = buildSqlCardRequest({
  project_id: 7,
  after: 'SELECT 2',
  name: '这个名字不该被采用',
  datasource_id: 3,
  example_id: 11,
  operation_id: 55,
}, 99)
eq(updateReq, {
  conversation_id: 99,
  project_id: 7,
  sql_text: 'SELECT 2',
  name: null,
  datasource_id: 3,
  bind_example_id: null,
  operation_id: 55,
} as SqlCardRequest, 'update 载荷：name=null、bind=null、带 operation_id')
// update 不要求 name（服务端据此跳过一致性比对），前置条件仍要齐
eq(buildSqlCardRequest({ operation_id: 55 }, 99), null, 'update 缺 project/sql → null')
const updateNoName = buildSqlCardRequest({
  project_id: 7, after: 'SELECT 3', datasource_id: 3,
  example_id: 11, operation_id: 56,
}, 99)
eq(updateNoName?.name, null, 'update 未给 name → null（不声明改名意图）')

console.log('\n== parsePreSteps：C5 载荷解析 ==')
// 卡片 after 是模型产物；解析失败必须整体失败。部分采纳会让
// 「确认的清单」≠「执行的清单」（少的步骤没人知道）。
eq(parsePreSteps('[{"op_id":"5"},{"op_id":"7","required":false}]'),
  [{ op_id: '5' }, { op_id: '7', required: false }], '合法数组原样返回')
eq(parsePreSteps('[]'), null, '空数组 → null（空清单不是「清空前置步骤」）')
eq(parsePreSteps(''), null, '空字符串 → null')
eq(parsePreSteps(null), null, 'null → null')
eq(parsePreSteps('not json'), null, '非 JSON → null')
eq(parsePreSteps('{"op_id":"5"}'), null, '对象不是数组 → null')
eq(parsePreSteps('[{"op_id":5}]'), null, '数字 op_id → null（现行契约为非空字符串 UUID）')
eq(parsePreSteps('[{"op_id":"   "}]'), null, '空白 op_id → null')
eq(parsePreSteps('[{"op_id":"5"},{"x":1}]'), null,
  '任一项缺 op_id → 整体 null（不部分采纳）')

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails > 0) { console.log('有断言失败'); process.exit(1) }
console.log('全部通过')
