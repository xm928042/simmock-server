import {
  buildSamplePath,
  buildSmartRequest,
  normalizeMatchBodyPath,
  pathMatchesApiRoute,
  samplePathFromRegex,
  scanTemplateBodyRefs,
  scanTemplateHeaderRefs,
  scanTemplateQueryRefs,
  smartFillCtx,
} from '../src/utils/smartRequest.ts'

let checks = 0
let fails = 0
function eq(actual: unknown, expected: unknown, label: string) {
  checks++
  const a = JSON.stringify(actual)
  const b = JSON.stringify(expected)
  if (a !== b) {
    fails++
    console.error(`✗ ${label}\n    期望 ${b}\n    实得 ${a}`)
  }
}

// 1. scanTemplateBodyRefs: request.body.* / req.body.* / default / repeat
{
  const tpl = JSON.stringify({
    n: '${default(request.body.num, 5)}',
    flag: '${default(req.body.vip, true)}',
    items: ["${repeat(request.body.skus, as='s')}", { name: '${s.name}' }],
    copies: ['${repeat(req.body.copies)}', { i: '${index}' }],
    user: '${request.body.user.username}',
    orderId: '${request.body.order_id}',
  })
  const refs = scanTemplateBodyRefs(tpl)
  eq(refs['num'], 5, 'default(request.body.num, 5) 取默认值')
  eq(refs['vip'], true, 'default(req.body.vip, true) 取布尔默认值')
  eq(refs['skus'], [1, 2, 3], 'repeat(request.body.skus, as=...) 生成数组')
  eq(refs['copies'], 3, 'repeat(req.body.copies) 生成数字 3')
  eq(refs['user.username'], 'demo', '嵌套字段名启发式')
  eq(refs['order_id'], '1', 'order_id 启发式')
}

// 2. matchBody 优先，request.body.* 引用补缺
{
  const req = buildSmartRequest({
    apiMethod: 'POST',
    apiPath: '/orders/{id}',
    matchHeaders: { 'X-Env': { operator: 'equalTo', value: 'staging' } },
    matchBody: { 'user.id': { operator: 'equalTo', value: 'u-88' } },
    template: JSON.stringify({
      uid: '${request.body.user.id}',
      items: ['${repeat(request.body.count)}', { idx: '${index}' }],
    }),
  })
  eq(req.path_params, { id: '1' }, 'path_params 占位')
  eq(req.headers, { 'X-Env': 'staging' }, 'matchHeaders 回填')
  eq(JSON.parse(req.body), { user: { id: 'u-88' }, count: 3 }, 'matchBody 与 request.body.* 合并补缺')
}

// 3. 预览默认上下文：gRPC 模板 request.body.name 也能生成示例请求
{
  const req = buildSmartRequest({
    apiMethod: 'POST',
    apiPath: '/demo.Greeter/SayHello',
    template: '{"message":"Hello ${request.body.name} via ${default(request.metadata[\'x-caller\'], \'anonymous\')}"}',
  })
  eq(JSON.parse(req.body), { name: 'demo' }, 'gRPC 模板 request.body.name → 默认 name=demo')
}

// 4. 匹配条件 jsonpath 前缀归一 + 模板 query/header 引用扫描（GraphQL/WS/SSE/gRPC 预览）
{
  eq(normalizeMatchBodyPath('jsonpath:$.variables.id'), 'variables.id', 'jsonpath 前缀归一')
  const gql = buildSmartRequest({
    apiMethod: 'POST',
    apiPath: '/graphql',
    matchBody: { operationName: 'GetUser', 'jsonpath:$.variables.id': '42' },
    template: '{"user":"${graphql.variables.id}","op":"${graphql.operationName}"}',
  })
  eq(
    JSON.parse(gql.body),
    { operationName: 'GetUser', variables: { id: '42' } },
    'GraphQL match_body jsonpath 还原到 variables 且保持字符串类型',
  )
  eq(scanTemplateQueryRefs('hi ${request.query.user} ${default(request.query.room, "lobby")}'),
    { room: 'lobby', user: 'demo' }, '扫描 request.query 引用')
  eq(scanTemplateHeaderRefs("${request.headers['X-Caller']} ${default(request.metadata['x-tenant'], 't1')}"),
    { 'x-tenant': 't1', 'X-Caller': 'value' }, '扫描 request.headers/metadata 引用')
  const ws = buildSmartRequest({
    apiMethod: 'GET',
    apiPath: '/ws/chat',
    template: "welcome ${request.query.user} from ${request.headers['X-Caller']}",
  })
  eq(ws.query, { user: 'demo' }, 'WS 模板 query 引用补缺')
  eq(ws.headers, { 'X-Caller': 'value' }, 'WS 模板 Header 引用补缺')
  const withPath = buildSmartRequest({
    apiMethod: 'GET',
    apiPath: '/products/{id}',
    matchPathParams: { id: { operator: 'equalTo', value: 'sku-42' } },
    template: '{"id":"${path_params.id}"}',
  })
  eq(withPath.path_params, { id: 'sku-42' }, 'path_params 优先取 match_path_params 条件值')
}

// 5. 最近调用是空 body 时，智能预填仍补上模板引用的 request.body.name
{
  const merged = smartFillCtx(
    { method: 'POST', path: '/demo.Greeter/SayHello', headers: {}, query: {}, path_params: {}, body: '{}', client_ip: '' },
    { apiMethod: 'POST', apiPath: '/demo.Greeter/SayHello', template: '{"message":"Hello ${request.body.name}"}' },
  )
  eq(JSON.parse(merged.body), { name: 'demo' }, '空 body 最近调用也能补齐模板引用字段')
  const existing = smartFillCtx(
    { method: 'POST', path: '/x', headers: {}, query: {}, path_params: {}, body: '{"name":"alice"}', client_ip: '' },
    { apiMethod: 'POST', apiPath: '/x', template: '{"message":"Hello ${request.body.name}"}' },
  )
  eq(JSON.parse(existing.body), { name: 'alice' }, '最近调用已有的 name 不被默认 demo 覆盖')
}

// 6. 正则 / 模板 / 包含路由示例路径生成与合法路径保留
{
  const cases: Array<{ pattern: string; expected: string; params?: Record<string, string>; jsRe: RegExp }> = [
    { pattern: '^/refund/[0-9]+$', expected: '/refund/123', jsRe: /^\/refund\/[0-9]+$/ },
    {
      pattern: '^/api/v\\d+/orders/(?P<id>[a-z0-9-]+)$',
      expected: '/api/v123/orders/a',
      jsRe: /^\/api\/v\d+\/orders\/(?<id>[a-z0-9-]+)$/,
    },
    {
      pattern: '^/api/v\\d+/orders/(?P<id>[a-z0-9-]+)$',
      expected: '/api/v123/orders/ord-9',
      params: { id: 'ord-9' },
      jsRe: /^\/api\/v\d+\/orders\/(?<id>[a-z0-9-]+)$/,
    },
    { pattern: '^/items/(foo|bar)/\\d{4}$', expected: '/items/foo/1111', jsRe: /^\/items\/(foo|bar)\/\d{4}$/ },
    { pattern: '^/files/.*\\.png$', expected: '/files/demo.png', jsRe: /^\/files\/.*\.png$/ },
    { pattern: '^/users/[a-z]+/?$', expected: '/users/a', jsRe: /^\/users\/[a-z]+\/?$/ },
  ]
  for (const c of cases) {
    const out = samplePathFromRegex(c.pattern, c.params)
    eq(out, c.expected, `samplePathFromRegex(${c.pattern}${c.params ? ', params' : ''})`)
    eq(c.jsRe.test(out), true, `生成的示例路径 ${out} 必须命中正则 ${c.pattern}`)
    eq(pathMatchesApiRoute(out, c.pattern, 'regex'), true, `pathMatchesApiRoute(${out}) 应为 true`)
  }

  eq(
    buildSmartRequest({ apiMethod: 'GET', apiPath: '^/refund/[0-9]+$', apiMatchType: 'regex' }).path,
    '/refund/123',
    'buildSmartRequest regex 生成可命中路径',
  )
  eq(
    buildSmartRequest({
      apiMethod: 'GET',
      apiPath: '/products/{id}',
      apiMatchType: 'template',
      matchPathParams: { id: { operator: 'equalTo', value: 'sku-42' } },
    }).path,
    '/products/sku-42',
    'buildSmartRequest template 展开占位符并优先使用 matchPathParams',
  )
  eq(
    buildSmartRequest({ apiMethod: 'GET', apiPath: 'orders/list', apiMatchType: 'contains' }).path,
    '/orders/list',
    'buildSmartRequest contains 补前导 /',
  )

  eq(
    smartFillCtx(
      { method: 'GET', path: '/refund/1001', headers: {}, query: {}, path_params: {}, body: '', client_ip: '' },
      { apiMethod: 'GET', apiPath: '^/refund/[0-9]+$', apiMatchType: 'regex' },
    ).path,
    '/refund/1001',
    'smartFillCtx 保留已命中正则路由的真实路径',
  )
  eq(
    smartFillCtx(
      { method: 'GET', path: '^/refund/[0-9]+$', headers: {}, query: {}, path_params: {}, body: '', client_ip: '' },
      { apiMethod: 'GET', apiPath: '^/refund/[0-9]+$', apiMatchType: 'regex' },
    ).path,
    '/refund/123',
    'smartFillCtx 替换残留的原始正则路径',
  )
  eq(
    smartFillCtx(
      { method: 'GET', path: '/', headers: {}, query: {}, path_params: {}, body: '', client_ip: '' },
      { apiMethod: 'GET', apiPath: '^/refund/[0-9]+$', apiMatchType: 'regex' },
    ).path,
    '/refund/123',
    'smartFillCtx 覆盖重填（path=/）时填入示例路径',
  )
  eq(
    smartFillCtx(
      { method: 'GET', path: '/products/{id}', headers: {}, query: {}, path_params: {}, body: '', client_ip: '' },
      {
        apiMethod: 'GET',
        apiPath: '/products/{id}',
        apiMatchType: 'template',
        matchPathParams: { id: { operator: 'equalTo', value: 'sku-42' } },
      },
    ).path,
    '/products/sku-42',
    'smartFillCtx template 路由下替换未展开的占位路径',
  )
  eq(
    smartFillCtx(
      { method: 'GET', path: '/products/999', headers: {}, query: {}, path_params: {}, body: '', client_ip: '' },
      {
        apiMethod: 'GET',
        apiPath: '/products/{id}',
        apiMatchType: 'template',
        matchPathParams: { id: { operator: 'equalTo', value: 'sku-42' } },
      },
    ).path,
    '/products/999',
    'smartFillCtx template 路由下保留已展开的合法路径',
  )
}

// 7. 随机正则示例采样：不同种子产出不同合法路径且全部命中原正则
{
  const makeRng = (seed: number) => {
    let s = seed >>> 0
    return () => {
      s = (s * 1664525 + 1013904223) >>> 0
      return s / 0x100000000
    }
  }
  const randCases: Array<{ pattern: string; jsRe: RegExp }> = [
    { pattern: '^/refund/[0-9]+$', jsRe: /^\/refund\/[0-9]+$/ },
    { pattern: '^/items/(foo|bar)/\\d{4}$', jsRe: /^\/items\/(foo|bar)\/\d{4}$/ },
    { pattern: '^/api/v\\d+/orders/(?P<id>[a-z0-9-]+)$', jsRe: /^\/api\/v\d+\/orders\/(?<id>[a-z0-9-]+)$/ },
    { pattern: '^/files/.*\\.png$', jsRe: /^\/files\/.*\.png$/ },
    { pattern: '^/users/[a-z]+/?$', jsRe: /^\/users\/[a-z]+\/?$/ },
  ]
  for (const c of randCases) {
    const seen = new Set<string>()
    for (let seed = 1; seed <= 12; seed++) {
      const out = samplePathFromRegex(c.pattern, undefined, { random: true, rng: makeRng(seed * 97) })
      eq(c.jsRe.test(out), true, `随机路径 ${out} 必须命中正则 ${c.pattern}`)
      seen.add(out)
    }
    eq(seen.size > 1, true, `正则 ${c.pattern} 多次随机采样应产出不同地址（实际 ${Array.from(seen).join(', ')}）`)
  }
}

if (fails) {
  console.error(`\nsmart-request：${checks} 条断言，${fails} 条失败`)
  process.exit(1)
}
console.log(`全部通过（smart-request：${checks} 条断言）`)
