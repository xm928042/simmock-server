/**
 * 实时预览回显的纯函数守卫：日志请求上下文 → 编辑器模拟请求。
 *
 * 这些函数是「回显上一次调用」与「用此请求试一试」共用的路径解析真源；
 * 一旦路径前缀或类型归一改错，预览会把 `/mock/{项目编码}` 当成接口路径，
 * 或把数字/布尔值塞进模板上下文导致取值与真跑不一致。
 */
import {
  subPathOf,
  strRecord,
  sanitizeClientHeaders,
  SIMMOCK_USER_AGENT,
  ctxFromLastCall,
  mergeAutoHeaders,
  templateNeedsRequestContext,
  undefinedVariableKind,
  type LastCallContextLike,
} from '../src/utils/lastCallContext.ts'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

let checks = 0
let fails = 0
function ok(label: string) { checks++; console.log(`✓ ${label}`) }
function bad(label: string, detail = '') {
  checks++
  fails++
  console.error(`✗ ${label}${detail ? `\n    ${detail}` : ''}`)
}
function yes(cond: boolean, label: string) {
  if (cond) ok(label)
  else bad(label)
}
function eq(actual: unknown, expected: unknown, label: string) {
  const a = JSON.stringify(actual)
  const e = JSON.stringify(expected)
  if (a !== e) bad(label, `实际 ${a}\n    期望 ${e}`)
  else ok(label)
}

// ---- subPathOf：去掉 /mock/{项目编码} ----
eq(subPathOf('/mock/demo-13/health'), '/health', '普通接口路径')
eq(subPathOf('/mock/demo/orders/123'), '/orders/123', '多段路径')
eq(subPathOf('/mock/demo'), '/', '只有项目前缀 → 根路径')
eq(subPathOf('/health'), '/', '非 /mock 前缀 → 根路径（历史脏数据）')
eq(subPathOf(null), '/', 'null → 根路径')
eq(subPathOf(undefined), '/', 'undefined → 根路径')
eq(subPathOf(''), '/', '空串 → 根路径')

// ---- strRecord：JSON 值 → 字符串字典 ----
eq(strRecord(null), {}, 'null → 空字典')
eq(strRecord(undefined), {}, 'undefined → 空字典')
eq(strRecord('not-an-object'), {}, '非对象 → 空字典')
eq(
  strRecord({ page: 2, vip: true, empty: null, nested: { a: 1 }, '': 'drop' }),
  { page: '2', vip: 'true', empty: '', nested: '[object Object]' },
  '数字/布尔/null/嵌套统一字符串化，空 key 丢弃',
)

const base: LastCallContextLike = {
  request_method: 'get',
  request_path: '/mock/demo-13/health',
  request_headers: { 'x-trace': 't', Authorization: '***' },
  request_query: { page: 2 },
  request_body: '{"a":1}',
  client_ip: '203.0.113.9',
}
const fallback = { method: 'POST', path: '/fallback' }

// ---- ctxFromLastCall：正常路径 ----
const normal = ctxFromLastCall(base, fallback)
eq(normal.method, 'GET', 'method 大写')
eq(normal.path, '/health', 'path 去掉项目前缀')
eq(normal.headers, { 'x-trace': 't', Authorization: '***' }, 'headers 字符串化')
eq(normal.query, { page: '2' }, 'query 字符串化')
eq(normal.body, '{"a":1}', 'body 原样')
eq(normal.path_params, {}, 'path_params 留空（日志无法还原占位值）')
eq(normal.client_ip, '203.0.113.9', 'client_ip 用调用方 IP 回显')

eq(
  ctxFromLastCall({ ...base, client_ip: null }).client_ip,
  '',
  'client_ip 为 null（历史行）→ 空串',
)
eq(
  ctxFromLastCall({ ...base, client_ip: undefined }).client_ip,
  '',
  'client_ip 缺字段（老数据）→ 空串',
)

// ---- mergeAutoHeaders：日志自动头做底座，用户行覆盖同名头 ----
eq(
  mergeAutoHeaders({ host: '127.0.0.1:8000', accept: '*/*' }, {}),
  { host: '127.0.0.1:8000', accept: '*/*' },
  '用户行没有时保留日志自动头（Host 不再丢）',
)
eq(
  mergeAutoHeaders({ host: '127.0.0.1:8000' }, { Host: 'example.test' }),
  { Host: 'example.test' },
  '同名头大小写不敏感，用户值覆盖且保留用户拼写',
)
eq(
  mergeAutoHeaders({ host: '127.0.0.1:8000' }, { 'x-demo': 'demo-12' }),
  { host: '127.0.0.1:8000', 'x-demo': 'demo-12' },
  '不同名头两侧都保留',
)
eq(mergeAutoHeaders(null, { A: '1' }), { A: '1' }, '没有日志头时原样返回用户行')
eq(mergeAutoHeaders({ n: 1, b: true }, {}), { n: '1', b: 'true' },
  '日志头值统一字符串化')

// ---- undefinedVariableKind：只有点名的 request.* 才归因到调用记录 ----
const U = (msg: string, en: string | null = null) => ({
  code: 'undefined_variable', message: msg, message_en: en,
})
const S = (hasCall: boolean, loadFailed = false, userTouched = false) =>
  ({ hasCall, loadFailed, userTouched })

eq(undefinedVariableKind(null, S(true)), 'other', '没有错误 → other')
eq(undefinedVariableKind({ code: 'render_error', message: 'request.query.x' }, S(true)),
  'other', '别的错误码 → other（不抢归因）')
eq(undefinedVariableKind(U('变量未定义：nope_var。'), S(true)),
  'other', '拼写错误（非 request.*）→ 通用提示，不归因到调用记录')
eq(undefinedVariableKind(U('变量未定义：vars.interface.token。'), S(true)),
  'other', 'vars.* 缺失 → 通用提示')
eq(undefinedVariableKind(U('变量未定义：request.query.page。'), S(true)),
  'has_call', 'request.query + 有记录 → 最近调用里没有该值')
eq(undefinedVariableKind(U('变量未定义：request.query.page。'), S(true, true)),
  'load_failed', 'request.* + 读日志失败 → 不能说成「从未调用」')
eq(undefinedVariableKind(U('变量未定义：request.query.page。'), S(false, false, true)),
  'user_touched', '用户接管试一试后 → 不再声称用最近调用')
eq(undefinedVariableKind(U('变量未定义：request.path_params.id。'), S(true)),
  'path_params', '路径参数 → 专属说明（日志无法还原占位值）')
eq(
  undefinedVariableKind(
    { code: 'template.undefined_variable', message: '未定义的模板变量或表达式：`request.body.name`', message_en: 'Undefined: request.body.name' },
    S(false),
  ),
  'no_call',
  '真实后端错误码 template.undefined_variable 同样归因（此前 code 前缀不匹配掉进通用提示）',
)
eq(undefinedVariableKind(U('Variable undefined: request.headers.x', 'Variable undefined: request.headers.x'), S(true)),
  'has_call', '英文 message 里同样识别 request.*')

// ---- ctxFromLastCall：缺失/脏值回落 ----
eq(
  ctxFromLastCall({ ...base, request_method: null }, fallback).method,
  'POST',
  'method 缺失回落接口方法',
)
eq(
  ctxFromLastCall({ ...base, request_method: null }).method,
  'GET',
  'method 与 fallback 都缺失 → GET',
)
eq(
  ctxFromLastCall({ ...base, request_path: '/legacy' }, fallback).path,
  '/fallback',
  '非 /mock 路径回落接口路径',
)
eq(
  ctxFromLastCall({ ...base, request_path: null }, fallback).path,
  '/fallback',
  'path 缺失回落接口路径',
)
eq(
  ctxFromLastCall({ ...base, request_body: null }).body,
  '',
  'body null → 空串',
)
eq(
  ctxFromLastCall({ ...base, request_headers: null, request_query: null }).headers,
  {},
  'headers null → 空字典',
)

// ---- 接线守卫：组件真的把 mergeAutoHeaders 接进两条路径 ----
// 只测纯函数挡不住「组件删掉接线」的静默回归：删掉 onTryCtxUpdate 的合并后
// 全部守卫仍会绿（2026-11-12 另一会话审查指出）。这里按函数切片逐字钉住。
const exSrc = readFileSync(
  fileURLToPath(new URL('../src/components/workbench/ExampleEditor.vue', import.meta.url)),
  'utf8',
)
/**
 * 切片后必须剥注释再断言：`includes` 会把「注释掉的实现」当成实现——
 * 实测把合并行行首加 `// ` 后，守卫仍全绿（2026-11-12 另一会话复验指出）。
 * 口径与 `bank-op-run-api-id.test.mts` 的 `drawerCode` 一致：HTML / 块 /
 * 整行行注释三类；行注释用整行锚点，避免误伤字符串里的 `https://`。
 */
function stripComments(s: string): string {
  return s
    .replace(/<!--[\s\S]*?-->/g, '')
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .replace(/^[ \t]*\/\/.*$/gm, '')
}
function fnBody(name: string): string {
  const at = exSrc.indexOf(`function ${name}(`)
  if (at < 0) return ''
  // 组件函数都是顶层缩进 0；内部嵌套块的 `}` 前面有空格，不会命中 `\n}`。
  const end = exSrc.indexOf('\n}', at)
  return end < 0 ? '' : stripComments(exSrc.slice(at, end))
}
const onTry = fnBody('onTryCtxUpdate')
yes(
  onTry.includes('headers: mergeAutoHeaders(lastCallCtx.value?.request_headers, next.headers)'),
  'onTryCtxUpdate 把日志自动头合并进用户上下文（逐字）',
)
yes(onTry.includes('schedulePreview()'), 'onTryCtxUpdate 合并后仍调度预览')
const loader = fnBody('loadLastCallContext')
yes(
  loader.includes('if (ctxUserTouched.value) mergeLastCallHeaders(data)'),
  '日志迟到且用户已接管时只补自动头（逐字）',
)
yes(
  loader.includes('else applyLastCallContext(data)'),
  '用户未接管时仍整包回填（逐字）',
)
const mergeFn = fnBody('mergeLastCallHeaders')
yes(
  mergeFn.includes('headers: mergeAutoHeaders(ctx.request_headers, requestCtx.value.headers)'),
  'mergeLastCallHeaders 以日志请求头为底座（逐字）',
)

// ---- 变异哨兵：确认断言真的绑在实现上（不是恒真）----
if (subPathOf('/mock/demo/health') === '/mock/demo/health') {
  bad('哨兵：subPathOf 未去掉项目前缀')
}

// ---- templateNeedsRequestContext：判断是否需等 last-request ----
eq(templateNeedsRequestContext('{"name": "${faker.name()}"}'), false, 'Faker 模板无需等 last-request')
eq(templateNeedsRequestContext('{"v": "${vars.global.token}"}'), false, 'vars.* 模板无需等 last-request')
eq(templateNeedsRequestContext(''), false, '空模板无需等 last-request')
eq(templateNeedsRequestContext(null, null), false, 'null 模板与响应头无需等 last-request')
eq(templateNeedsRequestContext('{"q": "${request.query.id}"}'), true, '引用 request.query 需等 last-request')
eq(templateNeedsRequestContext('{"id": "${path.id}"}'), true, '引用 path.* 需等 last-request')
eq(templateNeedsRequestContext('{"id": "${path_params.id}"}'), true, '引用 path_params.* 需等 last-request')
eq(templateNeedsRequestContext('{"$if": "request.method == \'POST\'", "$then": 1, "$else": 2}'), true, '$if 裸表达式引用 request 也需等 last-request')
eq(templateNeedsRequestContext('{"ok": true}', { 'X-Trace': '${request.headers.trace}' }), true, '响应头引用 request 需等 last-request')
eq(templateNeedsRequestContext('{"ok": true}', { items: [{ value: '${path.slug}' }] }), true, '数组结构响应头引用 path 需等 last-request')
eq(templateNeedsRequestContext('{"requested_at": "${now()}"}'), false, '单词 boundary：requested_at 不误命中 request')
eq(templateNeedsRequestContext('{"path": "/api/orders", "request": "ok"}'), false, '普通 JSON 键名 path/request 不误命中')
eq(templateNeedsRequestContext('{"raw": "${request}"}'), true, '${request} 整体引用仍命中')
eq(templateNeedsRequestContext('{"$if": "request[\'query\'][\'a\']", "$then": 1}'), true, '下标访问 request[...] 仍命中')

// ---- sanitizeClientHeaders：移除 Postman 残留头并归一化 User-Agent ----
eq(
  sanitizeClientHeaders({
    'postman-token': '[REDACTED]',
    'Postman-Token': 'abc',
    'x-postman-interceptor-id': '123',
    'user-agent': 'PostmanRuntime/7.53.0',
    host: '127.0.0.1:8000',
    accept: '*/*',
    'x-trace': 't-1',
    '': 'drop',
  }),
  {
    'user-agent': SIMMOCK_USER_AGENT,
    host: '127.0.0.1:8000',
    accept: '*/*',
    'x-trace': 't-1',
  },
  '移除所有 postman* 请求头，并将 PostmanRuntime UA 统一为 SimMock',
)
eq(
  sanitizeClientHeaders({ 'User-Agent': 'CustomClient/1.0', 'x-env': 'dev' }),
  { 'User-Agent': 'CustomClient/1.0', 'x-env': 'dev' },
  '非 Postman 的自定义 User-Agent 原样保留',
)
eq(
  ctxFromLastCall({
    ...base,
    request_headers: {
      'postman-token': '[REDACTED]',
      'user-agent': 'PostmanRuntime/7.53.0',
      host: '127.0.0.1:8000',
    },
  }).headers,
  { 'user-agent': 'SimMock', host: '127.0.0.1:8000' },
  'ctxFromLastCall 自动清洗日志里的 Postman 头',
)
eq(
  mergeAutoHeaders(
    {
      'postman-token': '[REDACTED]',
      'user-agent': 'PostmanRuntime/7.53.0',
      host: '127.0.0.1:8000',
    },
    {
      'Postman-Token': 'stale',
      'User-Agent': 'PostmanRuntime/7.53.0',
      'x-demo': '1',
    },
  ),
  { host: '127.0.0.1:8000', 'User-Agent': 'SimMock', 'x-demo': '1' },
  'mergeAutoHeaders 同时清洗日志底座与用户行里的 Postman 头',
)

// ---- 接线守卫：确认各试一试与导入入口均接入 sanitizeClientHeaders ----
const readRel = (rel: string) => readFileSync(fileURLToPath(new URL(rel, import.meta.url)), 'utf8')
const sseSrc = stripComments(readRel('../src/components/workbench/TrySseTimeline.vue'))
const tryRunnerSrc = stripComments(readRel('../src/components/workbench/TryRunner.vue'))
const importSrc = stripComments(readRel('../src/utils/importRequest.ts'))
yes(
  sseSrc.includes('sanitizeClientHeaders(headers)') && sseSrc.includes('sanitizeClientHeaders(parsed)'),
  'TrySseTimeline.vue 在回显与发送前均清洗请求头',
)
yes(
  tryRunnerSrc.includes('const cleanHeaders = sanitizeClientHeaders(ctx.headers)')
    && tryRunnerSrc.includes('headers: sanitizeClientHeaders(item?.headers)')
    && tryRunnerSrc.includes('headers: sanitizeClientHeaders(item.headers)')
    && tryRunnerSrc.includes('headers: sanitizeClientHeaders(ctx.headers)'),
  'TryRunner.vue 在历史加载/回填/发送/预判路径均清洗请求头',
)
yes(
  stripComments(exSrc).includes('headers: sanitizeClientHeaders(c.headers)'),
  'ExampleEditor.vue 回放槽消费路径清洗请求头',
)
yes(
  importSrc.includes('sanitizeClientHeaders(result.parsed.headers)'),
  'importRequest.ts 粘贴导入路径清洗请求头',
)

console.log(`\nlast-call-context：${checks} 条断言，${fails} 失败`)
if (fails > 0) process.exit(1)
