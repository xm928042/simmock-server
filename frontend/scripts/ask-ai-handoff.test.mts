/**
 * 日志详情「问 AI」交接契约守卫（脱离浏览器直接测纯函数行为）。
 *
 * 覆盖：
 *   1. classifyLogStatusForAi 全部状态分类（success_hit / stub_miss / route_miss /
 *      server_error / client_error_hit / client_error_miss / unknown）
 *   2. buildSafeLogMethodSummary 白名单方法/协议 + 合法状态码清洗，防路径/模板名注入
 *   3. readAskAiSlot / consumeAskAiHandoff 支持 2xx 正常命中空草稿 + 日志芯片 + 占位引导，
 *      兼容旧格式 `{ question }`，忽略旧 `context` / 脏 `log` 字段
 *   4. consumeAskAiDraft 在空问题场景返回 null，不强塞假草稿
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/ask-ai-handoff.test.mts
 */
import assert from 'node:assert/strict'
import {
  ASK_AI_STORAGE_KEY,
  buildSafeLogMethodSummary,
  classifyLogStatusForAi,
  consumeAskAiDraft,
  consumeAskAiHandoff,
  mergeAskAiDraft,
  readAskAiSlot,
  type AskAiStorage,
} from '../src/utils/askAiHandoff.ts'

function makeStorage(initial?: Record<string, string>): AskAiStorage & { data: Map<string, string> } {
  const data = new Map<string, string>(Object.entries(initial ?? {}))
  return {
    data,
    getItem: (key) => data.get(key) ?? null,
    removeItem: (key) => { data.delete(key) },
  }
}

let passed = 0
function test(name: string, fn: () => void): void {
  fn()
  passed += 1
}

const LOG_UUID = '663ffa9f-f00f-47f5-b780-69e7ca7c3822'

test('classifyLogStatusForAi: success_hit for 2xx/3xx with api or example', () => {
  assert.equal(
    classifyLogStatusForAi({ response_status: 200, api_id: 'a1', example_id: 'e1', example_name: 'ok' }),
    'success_hit',
  )
  assert.equal(
    classifyLogStatusForAi({ response_status: 204, api_id: 'a1' }),
    'success_hit',
  )
  assert.equal(
    classifyLogStatusForAi({ response_status: 302, example_name: 'redir' }),
    'success_hit',
  )
})

test('classifyLogStatusForAi: stub_miss takes priority on rule or api+406 without example_id', () => {
  assert.equal(
    classifyLogStatusForAi({ response_status: 406, api_id: 'a1', example_id: null, matched_rule: 'stub_miss' }),
    'stub_miss',
  )
  assert.equal(
    classifyLogStatusForAi({ response_status: 406, api_id: 'a1', example_id: null }),
    'stub_miss',
  )
  assert.equal(
    classifyLogStatusForAi({ response_status: 200, api_id: 'a1', matched_rule: 'stub_miss' }),
    'stub_miss',
  )
})

test('classifyLogStatusForAi: route_miss for unmatched 404 or miss rule without api_id', () => {
  assert.equal(
    classifyLogStatusForAi({ response_status: 404, api_id: null }),
    'route_miss',
  )
  assert.equal(
    classifyLogStatusForAi({ response_status: 400, api_id: null, matched_rule: 'miss' }),
    'route_miss',
  )
})

test('classifyLogStatusForAi: server_error for 5xx', () => {
  assert.equal(
    classifyLogStatusForAi({ response_status: 500, api_id: 'a1', example_id: 'e1' }),
    'server_error',
  )
  assert.equal(
    classifyLogStatusForAi({ response_status: 502, api_id: null }),
    'server_error',
  )
})

test('classifyLogStatusForAi: client_error_hit vs client_error_miss for 4xx', () => {
  assert.equal(
    classifyLogStatusForAi({ response_status: 400, api_id: 'a1', example_id: 'e1' }),
    'client_error_hit',
  )
  assert.equal(
    classifyLogStatusForAi({ response_status: 401, api_id: 'a1', example_name: 'unauth' }),
    'client_error_hit',
  )
  assert.equal(
    classifyLogStatusForAi({ response_status: 400, api_id: 'a1', example_id: null }),
    'client_error_miss',
  )
})

test('classifyLogStatusForAi: unknown when status missing or unrecognized', () => {
  assert.equal(classifyLogStatusForAi({}), 'unknown')
  assert.equal(classifyLogStatusForAi({ response_status: 200 }), 'unknown')
})

test('buildSafeLogMethodSummary: allows only safe verb/protocol and 100..599 status', () => {
  assert.equal(buildSafeLogMethodSummary('post', 'http', 200), 'POST 200')
  assert.equal(buildSafeLogMethodSummary('', 'grpc', 500), 'GRPC 500')
  assert.equal(buildSafeLogMethodSummary('/admin/secret?token=x', 'http', 406), 'HTTP 406')
  assert.equal(buildSafeLogMethodSummary('POST', 'http', 999), 'POST')
  assert.equal(buildSafeLogMethodSummary('bad method!', 'bad proto!', null), '')
})

test('readAskAiSlot & consumeAskAiHandoff: supports empty question with log chip + placeholder', () => {
  const storage = makeStorage({
    [ASK_AI_STORAGE_KEY]: JSON.stringify({
      question: '',
      placeholder: '已关联 200 命中日志，可直接提问',
      context: { headers: { authorization: 'Bearer secret' } },
      log: {
        id: LOG_UUID,
        label: '日志 #663ffa9f · POST 200',
        statusKind: 'success_hit',
        status: 200,
      },
    }),
  })
  const preview = readAskAiSlot(storage)
  assert.ok(preview)
  assert.equal(preview.question, '')
  assert.equal(preview.placeholder, '已关联 200 命中日志，可直接提问')
  assert.deepEqual(preview.log, {
    id: LOG_UUID,
    label: '日志 #663ffa9f · POST 200',
    statusKind: 'success_hit',
    status: 200,
  })
  assert.equal('context' in preview, false)
  assert.equal(storage.data.has(ASK_AI_STORAGE_KEY), true)

  const consumed = consumeAskAiHandoff(storage)
  assert.deepEqual(consumed, preview)
  assert.equal(storage.data.has(ASK_AI_STORAGE_KEY), false)
})

test('consumeAskAiDraft: keeps backward compatibility and returns null for empty question', () => {
  const legacy = makeStorage({
    [ASK_AI_STORAGE_KEY]: JSON.stringify({ question: '  遗留问题  ' }),
  })
  assert.equal(consumeAskAiDraft(legacy), '遗留问题')
  assert.equal(legacy.data.has(ASK_AI_STORAGE_KEY), false)

  const logOnly = makeStorage({
    [ASK_AI_STORAGE_KEY]: JSON.stringify({
      question: '',
      log: { id: LOG_UUID, label: '日志 #663ffa9f · POST 200', statusKind: 'success_hit', status: 200 },
    }),
  })
  assert.equal(consumeAskAiDraft(logOnly), null)
  assert.equal(logOnly.data.has(ASK_AI_STORAGE_KEY), false)
})

test('readAskAiSlot: rejects invalid log UUID, missing label, or empty slot; coerces unknown statusKind', () => {
  assert.equal(
    readAskAiSlot(makeStorage({ [ASK_AI_STORAGE_KEY]: JSON.stringify({ question: '', log: { id: 'not-a-uuid', label: 'x' } }) })),
    null,
  )
  assert.equal(
    readAskAiSlot(makeStorage({ [ASK_AI_STORAGE_KEY]: JSON.stringify({ question: '', log: { id: LOG_UUID, label: '   ' } }) })),
    null,
  )
  const coerced = readAskAiSlot(makeStorage({
    [ASK_AI_STORAGE_KEY]: JSON.stringify({
      question: '',
      log: { id: LOG_UUID, label: 'Log #663ffa9f', statusKind: 'bogus_kind', status: 42 },
    }),
  }))
  assert.ok(coerced?.log)
  assert.equal(coerced.log.statusKind, 'unknown')
  assert.equal(coerced.log.status, null)
})

test('mergeAskAiDraft: respects existing text and budget', () => {
  assert.equal(mergeAskAiDraft('', '新问题'), '新问题')
  assert.equal(mergeAskAiDraft('已有', '新问题'), '已有\n\n新问题')
  assert.equal(mergeAskAiDraft('abcdef', '123456', 10), 'abcdef\n\n12')
})

console.log(`ask-ai-handoff: ${passed}/${passed} checks passed`)
