/**
 * 多协议纯工具层与数据契约守卫。
 *
 * 覆盖 protocolMeta / mockUrl / sseParser 的行为，以及 cloneApi / cloneExample 源码
 * 是否透传 sse_events、ws_rules 与 vite `/mock` 代理的 ws: true。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/multi-protocol-core.test.mts
 */
import { readFileSync } from 'node:fs'
import {
  PROTOCOL_OPTIONS,
  buildMatchBodyPayload,
  buildProtocolCopyCommand,
  isMethodLocked,
  matchConditionString,
  normalizeProtocol,
  protocolAllowedMethods,
  protocolBadgeText,
  protocolDefaultMethod,
  protocolPathPlaceholder,
  resolvePathParamsInUrl,
  shellSingleQuote,
} from '../src/utils/protocolMeta.ts'
import { buildGrpcEndpointUrl, buildProtocolBaseUrl, buildProtocolMockUrl } from '../src/utils/mockUrl.ts'
import { createSseStreamParser, formatSseWirePreview } from '../src/utils/sseParser.ts'

let pass = 0
let fails = 0
function eq(actual: unknown, expected: unknown, label: string): void {
  if (actual === expected) {
    pass += 1
    console.log(`✓ ${label}`)
  } else {
    fails += 1
    console.error(`✗ ${label}`)
    console.error(`  期望 ${JSON.stringify(expected)}，实得 ${JSON.stringify(actual)}`)
  }
}
function yes(cond: boolean, label: string): void {
  if (cond) {
    pass += 1
    console.log(`✓ ${label}`)
  } else {
    fails += 1
    console.error(`✗ ${label}`)
  }
}

/* ============ 1) 协议元信息 ============ */
console.log('\n== 1) normalizeProtocol / badge / method 矩阵 ==')
{
  eq(PROTOCOL_OPTIONS.join(','), 'http,graphql,sse,websocket,grpc', 'PROTOCOL_OPTIONS 顺序与 5 协议一致')
  eq(normalizeProtocol(undefined), 'http', 'undefined 归一为 http')
  eq(normalizeProtocol(null), 'http', 'null 归一为 http')
  eq(normalizeProtocol(''), 'http', '空串归一为 http')
  eq(normalizeProtocol('ftp'), 'http', '未知协议归一为 http')
  eq(normalizeProtocol('HTTP'), 'http', '大写 HTTP 归一')
  eq(normalizeProtocol(' ws '), 'websocket', 'ws 别名 → websocket')
  eq(normalizeProtocol('GQL'), 'graphql', 'gql 别名 → graphql')
  eq(normalizeProtocol('gRPC'), 'grpc', '大小写混合 grpc 归一')

  eq(protocolBadgeText('http', 'post'), 'POST', 'http 徽标沿用方法名大写')
  eq(protocolBadgeText('http'), 'GET', 'http 无 method 默认 GET')
  eq(protocolBadgeText('graphql', 'POST'), 'GQL', 'graphql 徽标 GQL')
  eq(protocolBadgeText('sse'), 'SSE', 'sse 徽标 SSE')
  eq(protocolBadgeText('websocket'), 'WS', 'websocket 徽标 WS')
  eq(protocolBadgeText('grpc'), 'gRPC', 'grpc 徽标 gRPC')

  eq(protocolDefaultMethod('http'), 'GET', 'http 默认 GET')
  eq(protocolDefaultMethod('graphql'), 'POST', 'graphql 默认 POST')
  eq(protocolDefaultMethod('sse'), 'GET', 'sse 默认 GET')
  eq(protocolDefaultMethod('websocket'), 'GET', 'websocket 默认 GET')
  eq(protocolDefaultMethod('grpc'), 'POST', 'grpc 默认 POST')

  eq(protocolAllowedMethods('http').join(','), 'GET,POST,PUT,DELETE,PATCH,HEAD,OPTIONS', 'http 允许全部 7 个方法')
  eq(protocolAllowedMethods('graphql').join(','), 'POST,GET', 'graphql 允许 POST/GET')
  eq(protocolAllowedMethods('sse').join(','), 'GET,POST', 'sse 允许 GET/POST')
  eq(protocolAllowedMethods('websocket').join(','), 'GET', 'websocket 仅 GET')
  eq(protocolAllowedMethods('grpc').join(','), 'POST', 'grpc 仅 POST')
  yes(!isMethodLocked('http') && !isMethodLocked('graphql') && !isMethodLocked('sse'), 'http/graphql/sse 方法可切换')
  yes(isMethodLocked('websocket') && isMethodLocked('grpc'), 'websocket/grpc 方法锁定')

  eq(protocolPathPlaceholder('http'), '/api/path', 'http 路径占位')
  eq(protocolPathPlaceholder('graphql'), '/graphql', 'graphql 路径占位')
  eq(protocolPathPlaceholder('sse'), '/events/stream', 'sse 路径占位')
  eq(protocolPathPlaceholder('websocket'), '/ws/chat', 'websocket 路径占位')
  eq(protocolPathPlaceholder('grpc'), 'pkg.Service/Method', 'grpc 路径占位')
}

/* ============ 2) Mock URL 协议转换 ============ */
console.log('\n== 2) buildProtocolMockUrl / buildProtocolBaseUrl ==')
{
  const hadWindow = 'window' in globalThis
  const prevWindow = (globalThis as { window?: unknown }).window
  try {
    ;(globalThis as { window?: unknown }).window = { location: { origin: 'http://localhost:5173' } }
    eq(
      buildProtocolMockUrl({ code: 'demo' }, '/ws/chat', 'websocket'),
      'ws://localhost:5173/mock/demo/ws/chat',
      'websocket 将 http:// 转为 ws://',
    )
    eq(
      buildProtocolBaseUrl({ code: 'demo' }, 'websocket'),
      'ws://localhost:5173/mock/demo',
      'base URL 同步转 ws://',
    )
    eq(
      buildProtocolMockUrl({ code: 'demo' }, '/api/path', 'http'),
      'http://localhost:5173/mock/demo/api/path',
      'http 保持 http://',
    )
    eq(
      buildProtocolMockUrl({ code: 'demo' }, '/graphql', 'graphql'),
      'http://localhost:5173/mock/demo/graphql',
      'graphql 保持 http://',
    )
    eq(
      buildProtocolMockUrl({ code: 'demo' }, '/events/stream', 'sse'),
      'http://localhost:5173/mock/demo/events/stream',
      'sse 保持 http://',
    )
    eq(
      buildProtocolMockUrl({ code: 'demo' }, 'pkg.Service/Method', 'grpc'),
      'http://localhost:5173/mock/demo/pkg.Service/Method',
      'grpc 保持 http://',
    )
    ;(globalThis as { window?: unknown }).window = { location: { origin: 'https://mock.example.com' } }
    eq(
      buildProtocolMockUrl({ code: 'demo' }, '/ws/chat', 'websocket'),
      'wss://mock.example.com/mock/demo/ws/chat',
      'websocket 将 https:// 转为 wss://',
    )
  } finally {
    if (hadWindow) (globalThis as { window?: unknown }).window = prevWindow
    else delete (globalThis as { window?: unknown }).window
  }
  eq(
    buildProtocolMockUrl({ code: 'demo' }, '/ws/chat', 'websocket'),
    '/mock/demo/ws/chat',
    '无 origin（测试/SSR）时 websocket 路径原样保留',
  )
  eq(buildProtocolMockUrl(null, '/ws/chat', 'websocket'), '', 'project 为空返回空串')
  eq(buildGrpcEndpointUrl('http://localhost:5173'), 'localhost:5173', 'grpc 端点取 host:port（dev 5173）')
  eq(buildGrpcEndpointUrl('https://mock.example.com'), 'mock.example.com', 'grpc 端点取 host:port（https 去 scheme）')
  eq(buildGrpcEndpointUrl(''), '127.0.0.1:8000', 'grpc 端点无 origin 回退 127.0.0.1:8000')
}

/* ============ 3) 复制命令生成与单引号转义 ============ */
console.log('\n== 3) buildProtocolCopyCommand ==')
{
  eq(shellSingleQuote("a'b"), "'a'\\''b'", 'shellSingleQuote 按 POSIX 转义单引号')

  const httpGet = buildProtocolCopyCommand({
    protocol: 'http',
    method: 'get',
    url: 'http://localhost:5173/mock/demo/users',
  })
  eq(httpGet, "curl -i -X GET 'http://localhost:5173/mock/demo/users'", 'http GET 命令与现行 onCopyCurl 一致')

  const httpPost = buildProtocolCopyCommand({
    protocol: 'http',
    method: 'POST',
    url: 'http://localhost:5173/mock/demo/users',
    headers: [['X-Token', "a'b"]],
  })
  eq(
    httpPost,
    "curl -i -X POST 'http://localhost:5173/mock/demo/users' -H 'X-Token: a'\\''b' -H 'Content-Type: application/json' -d '{}'",
    'http POST 带请求头并安全转义单引号',
  )

  const graphql = buildProtocolCopyCommand({
    protocol: 'graphql',
    method: 'POST',
    url: 'http://localhost:5173/mock/demo/graphql',
  })
  yes(graphql.startsWith("curl -i -X POST 'http://localhost:5173/mock/demo/graphql'"), 'graphql 使用 POST')
  yes(graphql.includes("-H 'Content-Type: application/json'"), 'graphql 带 JSON Content-Type')
  yes(
    graphql.includes(`-d '{"query":"query { hello }","variables":{}}'`),
    'graphql 默认 query/variables body',
  )
  const graphqlOp = buildProtocolCopyCommand({
    protocol: 'graphql',
    method: 'POST',
    url: 'http://localhost:5173/mock/demo/graphql',
    graphqlOperation: 'GetUser',
    graphqlVariables: { id: '42' },
  })
  yes(
    graphqlOp.includes(`-d '{"query":"query GetUser { hello }","operationName":"GetUser","variables":{"id":"42"}}'`),
    'graphql operationName 与模板 variables 条件进入 body（复制 cURL 可直接命中示例桩）',
  )
  const graphqlNamedOnly = buildProtocolCopyCommand({
    protocol: 'graphql',
    method: 'POST',
    url: 'http://localhost:5173/mock/demo/graphql',
    graphqlOperation: 'ListOrders',
  })
  yes(
    graphqlNamedOnly.includes(`-d '{"query":"query ListOrders { hello }","operationName":"ListOrders","variables":{}}'`),
    'graphql 仅 operationName 条件时也生成合法命名操作',
  )

  const graphqlGet = buildProtocolCopyCommand({
    protocol: 'graphql',
    method: 'GET',
    url: 'http://localhost:5173/mock/demo/graphql',
    headers: [['X-Token', 'abc']],
    graphqlOperation: 'GetUser',
  })
  eq(
    graphqlGet,
    "curl -i -G 'http://localhost:5173/mock/demo/graphql' -H 'X-Token: abc' --data-urlencode 'query=query GetUser { hello }' --data-urlencode 'operationName=GetUser'",
    'graphql GET 使用 -G 与 --data-urlencode 携带查询参数',
  )
  const graphqlGetVars = buildProtocolCopyCommand({
    protocol: 'graphql',
    method: 'GET',
    url: 'http://localhost:5173/mock/demo/graphql',
    graphqlOperation: 'GetUser',
    graphqlVariables: { id: '42' },
  })
  yes(
    graphqlGetVars.includes("--data-urlencode 'variables={\"id\":\"42\"}'"),
    'graphql GET variables 条件进入查询串',
  )
  const graphqlGetNoOp = buildProtocolCopyCommand({
    protocol: 'graphql',
    method: 'GET',
    url: 'http://localhost:5173/mock/demo/graphql',
  })
  yes(
    graphqlGetNoOp.includes(`--data-urlencode 'query=query { hello }'`)
      && !graphqlGetNoOp.includes('operationName='),
    'graphql GET 未填 operationName 时只携带 query 参数',
  )

  eq(
    JSON.stringify(buildMatchBodyPayload({
      'jsonpath:$.user.id': '42',
      name: 'demo',
      '$.items[0].sku': 'A1',
      'jsonpath:$.nested.flag': { operator: 'equalTo', value: true },
      'jsonpath:$.ignored': { operator: 'absent' },
    })),
    '{"user":{"id":"42"},"name":"demo","items":[{"sku":"A1"}],"nested":{"flag":true}}',
    'match_body 条件还原为可命中的嵌套 JSON 请求体（jsonpath / 数组下标 / 运算符）',
  )
  eq(matchConditionString({ operator: 'exists' }), '', 'exists 条件生成空值占位（保留键存在）')
  eq(matchConditionString({ operator: 'absent' }), undefined, 'absent 条件不生成参数')
  eq(matchConditionString({ operator: 'contains', value: 'price' }), 'price', 'contains 条件用原值即可命中')
  eq(matchConditionString({ operator: 'matches', value: '^A[0-9]{3}$' }), 'A000', 'matches 正则生成可命中样例')
  eq(matchConditionString({ operator: 'notEqual', value: 'v1' }), 'v1_ne', 'notEqual 条件生成不同值')
  eq(matchConditionString('plain'), 'plain', '纯字符串条件原样返回')
  eq(
    JSON.stringify(buildMatchBodyPayload({
      'jsonpath:$.page': { operator: 'equalTo', value: 2 },
      'jsonpath:$.sku': { operator: 'matches', value: '^A[0-9]{3}$' },
    })),
    '{"page":2,"sku":"A000"}',
    'buildMatchBodyPayload 保留数字类型并为正则算子生成样例',
  )
  eq(
    resolvePathParamsInUrl('/mock/demo/users/{id}/{slug}', {
      id: { operator: 'equalTo', value: 'a b' },
      slug: 'x',
    }),
    '/mock/demo/users/a%20b/x',
    'match_path_params 条件替换模板路径占位并 URL 编码',
  )
  eq(
    resolvePathParamsInUrl('/mock/demo/users/{missing}', {}),
    '/mock/demo/users/1',
    '无 match_path_params 时路径占位仍回退 1',
  )
  const graphqlQueryOverride = buildProtocolCopyCommand({
    protocol: 'graphql',
    method: 'POST',
    url: 'http://localhost:5173/mock/demo/graphql',
    graphqlOperation: 'GetUser',
    graphqlQuery: 'query GetUser($id: ID!) { user(id: $id) { id } }',
    graphqlVariables: { id: '42' },
  })
  yes(
    graphqlQueryOverride.includes('query GetUser($id: ID!) { user(id: $id) { id } }')
      && graphqlQueryOverride.includes('"operationName":"GetUser"')
      && graphqlQueryOverride.includes('"variables":{"id":"42"}'),
    'graphql 复制命令使用模板 query 条件',
  )
  const httpPostBody = buildProtocolCopyCommand({
    protocol: 'http',
    method: 'POST',
    url: 'http://localhost:5173/mock/demo/orders',
    requestBody: { orderId: '42', items: [{ sku: 'A1' }] },
  })
  yes(
    httpPostBody.includes(`-d '{"orderId":"42","items":[{"sku":"A1"}]}'`),
    'http POST 复制命令使用 match_body 还原的请求体',
  )
  const ssePostBody = buildProtocolCopyCommand({
    protocol: 'sse',
    method: 'POST',
    url: 'http://localhost:5173/mock/demo/events',
    requestBody: { topic: 'orders' },
  })
  yes(ssePostBody.includes(`-d '{"topic":"orders"}'`), 'sse POST 复制命令使用 match_body 还原的请求体')
  const grpcBody = buildProtocolCopyCommand({
    protocol: 'grpc',
    method: 'POST',
    url: 'http://localhost:8000/mock/demo/x',
    grpcSpec: {
      proto_asset_key: 'asset-1',
      service: 'demo.Greeter',
      method_name: 'SayHello',
      call_type: 'unary',
    },
    requestBody: { name: 'demo' },
  })
  yes(grpcBody.includes(`-d '{"name":"demo"}'`), 'grpcurl 复制命令使用 match_body 还原的 ProtoJSON 请求体')

  const sseGet = buildProtocolCopyCommand({
    protocol: 'sse',
    method: 'GET',
    url: 'http://localhost:5173/mock/demo/events',
  })
  eq(
    sseGet,
    "curl -N -i -X GET 'http://localhost:5173/mock/demo/events' -H 'Accept: text/event-stream'",
    'sse GET 使用 curl -N 与 Accept 头',
  )
  const ssePost = buildProtocolCopyCommand({
    protocol: 'sse',
    method: 'POST',
    url: 'http://localhost:5173/mock/demo/events',
  })
  yes(
    ssePost.includes("-H 'Content-Type: application/json' -d '{}'"),
    'sse POST 补 Content-Type 与空 body',
  )

  const ws = buildProtocolCopyCommand({
    protocol: 'websocket',
    method: 'GET',
    url: 'http://localhost:5173/mock/demo/ws',
    headers: [['Sec-WebSocket-Protocol', 'chat']],
  })
  yes(ws.startsWith('websocat '), 'websocket 使用 websocat')
  yes(ws.includes("-H 'Sec-WebSocket-Protocol: chat'"), 'websocket 附自定义握手头')
  yes(ws.includes("'ws://localhost:5173/mock/demo/ws'"), 'websocket URL 转为 ws://')
  eq(
    buildProtocolCopyCommand({
      protocol: 'websocket',
      method: 'GET',
      url: 'ws://localhost:5173/mock/demo/ws',
    }),
    "websocat 'ws://localhost:5173/mock/demo/ws'",
    'websocket 已是 ws:// 时保持原样',
  )

  const grpc = buildProtocolCopyCommand({
    protocol: 'grpc',
    method: 'POST',
    url: 'http://localhost:8000/mock/demo/x',
    grpcSpec: {
      proto_asset_key: 'asset-1',
      service: 'chat.ChatService',
      method_name: 'StreamChat',
      call_type: 'server_streaming',
    },
  })
  eq(
    grpc,
    "grpcurl -plaintext -H 'x-simmock-project:demo' -d '{}' 'localhost:8000' 'chat.ChatService/StreamChat'",
    'grpc 从 grpcSpec 取 service/method 与 host:port，并从 URL 推导 x-simmock-project',
  )
  eq(
    buildProtocolCopyCommand({ protocol: 'grpc', method: 'POST', url: '' }),
    "grpcurl -plaintext -d '{}' '127.0.0.1:8000' 'pkg.Service/Method'",
    'grpc 解析不到 host 时回退 127.0.0.1:8000 与默认方法，且不插入空路由头',
  )
  eq(
    buildProtocolCopyCommand({
      protocol: 'grpc',
      method: 'POST',
      url: 'http://127.0.0.1:8000/mock/demo/chat.ChatService/StreamChat',
    }),
    "grpcurl -plaintext -H 'x-simmock-project:demo' -d '{}' '127.0.0.1:8000' 'chat.ChatService/StreamChat'",
    'grpc 无 grpcSpec 时从 URL path 末两段推导，并自动带上路由头',
  )
  eq(
    buildProtocolCopyCommand({
      protocol: 'grpc',
      method: 'POST',
      url: 'http://localhost:8000/mock/demo/x',
      projectCode: 'proj-x',
      headers: [['X-Token', 'abc']],
      grpcSpec: {
        proto_asset_key: 'asset-1',
        service: 'chat.ChatService',
        method_name: 'StreamChat',
        call_type: 'server_streaming',
      },
    }),
    "grpcurl -plaintext -H 'x-simmock-project:proj-x' -H 'X-Token:abc' -d '{}' 'localhost:8000' 'chat.ChatService/StreamChat'",
    'grpc 显式 projectCode 优先并透传额外请求头',
  )
  eq(
    buildProtocolCopyCommand({
      protocol: 'grpc',
      method: 'POST',
      url: 'http://localhost:8000/mock/demo/x',
      projectCode: 'demo',
      headers: [['X-Simmock-Project', 'custom']],
      grpcSpec: {
        proto_asset_key: 'asset-1',
        service: 'chat.ChatService',
        method_name: 'StreamChat',
        call_type: 'server_streaming',
      },
    }),
    "grpcurl -plaintext -H 'X-Simmock-Project:custom' -d '{}' 'localhost:8000' 'chat.ChatService/StreamChat'",
    'grpc 已有大小写无关 x-simmock-project 头时不重复添加',
  )
  const grpcWithProto = buildProtocolCopyCommand({
    protocol: 'grpc',
    method: 'POST',
    url: 'http://localhost:8000/mock/demo/x',
    grpcSpec: {
      proto_asset_key: 'asset-1',
      service: 'chat.ChatService',
      method_name: 'StreamChat',
      call_type: 'server_streaming',
    },
    protoFileName: 'greeter.proto',
  })
  eq(
    grpcWithProto,
    "grpcurl -plaintext -proto 'greeter.proto' -H 'x-simmock-project:demo' -d '{}' 'localhost:8000' 'chat.ChatService/StreamChat'",
    'grpc 传入 protoFileName 时在 -plaintext 后输出 -proto',
  )
  eq(
    buildProtocolCopyCommand({
      protocol: 'grpc',
      method: 'POST',
      url: 'http://localhost:8000/mock/demo/x',
      grpcSpec: {
        proto_asset_key: 'asset-1',
        service: 'chat.ChatService',
        method_name: 'StreamChat',
        call_type: 'server_streaming',
      },
      protoFileName: "my proto'x.proto",
    }),
    "grpcurl -plaintext -proto 'my proto'\\''x.proto' -H 'x-simmock-project:demo' -d '{}' 'localhost:8000' 'chat.ChatService/StreamChat'",
    'grpc -proto 文件名按 POSIX 单引号转义',
  )
  eq(
    buildProtocolCopyCommand({
      protocol: 'grpc',
      method: 'POST',
      url: 'http://localhost:8000/mock/demo/x',
      grpcSpec: {
        proto_asset_key: 'asset-1',
        service: 'chat.ChatService',
        method_name: 'StreamChat',
        call_type: 'server_streaming',
      },
      projectCode: '  demo  ',
      headers: [['X-Token', ' abc ']],
    }),
    "grpcurl -plaintext -H 'x-simmock-project:demo' -H 'X-Token:abc' -d '{}' 'localhost:8000' 'chat.ChatService/StreamChat'",
    'grpc 头输出 Key:Value 且裁掉首尾空格（避免 gRPC 客户端 Metadata 值带入前导空格）',
  )
  const injected = buildProtocolCopyCommand({
    protocol: 'http',
    method: 'GET',
    url: "http://localhost/mock/demo/a'b",
  })
  yes(injected.includes("'http://localhost/mock/demo/a'\\''b'"), 'URL 内单引号被 POSIX 转义')
}

/* ============ 4) SSE 流解析器 ============ */
console.log('\n== 4) createSseStreamParser ==')
{
  {
    const p = createSseStreamParser()
    eq(p.feed('event: add\nda').length, 0, '半个 data 行不产出帧')
    eq(p.feed('ta: 1\nda').length, 0, '跨 chunk 拆分的数据仍等待完整帧')
    const frames = p.feed('ta: 2\n\n')
    eq(frames.length, 1, '结束空行产出 1 帧')
    eq(frames[0]?.event, 'add', 'event 字段解析')
    eq(frames[0]?.data, '1\n2', '多行 data 以 \\n 拼接')
    eq(frames[0]?.id, null, '未给 id 时为 null')
    eq(frames[0]?.raw, 'event: add\ndata: 1\ndata: 2', 'raw 保留帧原始行')
  }
  {
    const p = createSseStreamParser()
    eq(p.feed('data: hi\r').length, 0, 'chunk 末尾 CR 暂不派发')
    const frames = p.feed('\n\r\n')
    eq(frames.length, 1, '跨 chunk 的 CRLF + 空行正确派发')
    eq(frames[0]?.data, 'hi', 'CRLF 换行解析一致')
  }
  {
    const p = createSseStreamParser()
    const frames = p.feed('data: a\rdata: b\r\r')
    eq(frames.length, 1, '裸 CR 换行也能分帧')
    eq(frames[0]?.data, 'a\nb', '裸 CR 下多行 data 拼接')
  }
  {
    const p = createSseStreamParser()
    eq(p.feed(': keep-alive\n\n').length, 0, '注释行与空块不产出帧')
    eq(p.feed('\n\n').length, 0, '连续空行不产出帧')
    const first = p.feed('id: 7\ndata: x\n\n')
    eq(first.length, 1, '注释后正常事件帧产出')
    eq(first[0]?.id, '7', 'id 字段更新')
    const second = p.feed('id: bad\0id\ndata: y\n\n')
    eq(second[0]?.id, '7', '含 NUL 的 id 不更新（保留上一个 id）')
    eq(second[0]?.data, 'y', '含 NUL 的 id 不影响 data')
  }
  {
    const p = createSseStreamParser()
    const frames = p.feed('data:  two\n\n')
    eq(frames[0]?.data, ' two', '冒号后仅剥除一个空格')
    eq(frames[0]?.event, 'message', 'event 缺省为 message')
  }
  {
    const p = createSseStreamParser()
    eq(p.feed('data: tail').length, 0, '无结尾空行时 feed 不产出')
    const tail = p.flush()
    eq(tail.length, 1, 'flush 吐出未闭合末帧')
    eq(tail[0]?.data, 'tail', 'flush 末帧数据完整')
    eq(p.flush().length, 0, 'flush 幂等（再次调用无帧）')
  }
}

/* ============ 5) SSE wire-format 预览 ============ */
console.log('\n== 5) formatSseWirePreview ==')
{
  const text = formatSseWirePreview([
    { event: 'message', id: '1', delay_ms: 100, data: 'hello' },
    { event: 'done', id: null, delay_ms: 50, data: 'line1\nline2' },
    { event: '', delay_ms: 0, data: 'x' },
  ])
  eq(
    text,
    'id: 1\nevent: message\ndata: hello\n\nevent: done\ndata: line1\ndata: line2\n\ndata: x',
    '多帧拼接：id 可选 / event 非空 / data 按行拆分 / 帧间空行',
  )
  eq(formatSseWirePreview([]), '', '空帧列表返回空串')
}

/* ============ 6) 源码契约断言 ============ */
console.log('\n== 6) 数据契约与 Vite 代理源码 ==')
{
  const read = (rel: string): string => readFileSync(new URL(`../${rel}`, import.meta.url), 'utf8')
  const apisSrc = read('src/api/apis.ts')
  const cloneApiStart = apisSrc.indexOf('export async function cloneApi')
  const cloneApiEnd = apisSrc.indexOf('export async function batchDelete')
  const cloneApiBody = cloneApiStart >= 0 && cloneApiEnd > cloneApiStart
    ? apisSrc.slice(cloneApiStart, cloneApiEnd)
    : ''
  yes(cloneApiBody !== '', 'apis.ts 解析到 cloneApi 函数体（解析不到必须红）')
  yes(cloneApiBody.includes('sse_events'), 'cloneApi 透传 sse_events')
  yes(cloneApiBody.includes('ws_rules'), 'cloneApi 透传 ws_rules')
  yes(cloneApiBody.includes('protocol:') && cloneApiBody.includes('grpc_spec:'), 'cloneApi 保留 protocol 与 grpc_spec')

  const examplesSrc = read('src/api/examples.ts')
  const cloneExStart = examplesSrc.indexOf('export async function cloneExample')
  const cloneExEnd = examplesSrc.indexOf('export interface MatchTestRequest')
  const cloneExBody = cloneExStart >= 0 && cloneExEnd > cloneExStart
    ? examplesSrc.slice(cloneExStart, cloneExEnd)
    : ''
  yes(cloneExBody !== '', 'examples.ts 解析到 cloneExample 函数体（解析不到必须红）')
  yes(cloneExBody.includes('sse_events'), 'cloneExample 透传 sse_events')
  yes(cloneExBody.includes('ws_rules'), 'cloneExample 透传 ws_rules')

  const viteSrc = read('vite.config.ts')
  const mockProxyAt = viteSrc.indexOf("'/mock'")
  const mockProxyBody = mockProxyAt >= 0 ? viteSrc.slice(mockProxyAt, mockProxyAt + 260) : ''
  yes(mockProxyBody !== '', 'vite.config.ts 解析到 /mock 代理块')
  yes(/\bws:\s*true\b/.test(mockProxyBody), 'vite.config.ts /mock 代理启用 ws: true')

  yes(apisSrc.includes('export type ApiProtocol'), 'apis.ts 导出 ApiProtocol')
  yes(apisSrc.includes('export type GrpcCallType'), 'apis.ts 导出 GrpcCallType')
  yes(apisSrc.includes('export interface GrpcMethodSpec'), 'apis.ts 导出 GrpcMethodSpec')
  yes(examplesSrc.includes('export interface SseEventSpec'), 'examples.ts 导出 SseEventSpec')
  yes(examplesSrc.includes('export interface WsRulesSpec'), 'examples.ts 导出 WsRulesSpec')
  const logsSrc = read('src/api/logs.ts')
  const logBriefStart = logsSrc.indexOf('export interface LogBrief')
  const logBriefEnd = logsSrc.indexOf('export interface LogStepDetail')
  const logBriefBody = logBriefStart >= 0 && logBriefEnd > logBriefStart ? logsSrc.slice(logBriefStart, logBriefEnd) : ''
  yes(logBriefBody.includes('protocol?: string'), 'LogBrief 声明 protocol?: string')
}

/* ============ 7) 统一协议徽标与目录树静态契约 ============ */
console.log('\n== 7) ProtocolBadge / DirectoryTree 静态契约 ==')
{
  const read = (rel: string): string => readFileSync(new URL(`../${rel}`, import.meta.url), 'utf8')
  const badgeSrc = read('src/components/workbench/ProtocolBadge.vue')
  yes(badgeSrc.includes('normalizeProtocol'), 'ProtocolBadge.vue 使用 normalizeProtocol')
  yes(badgeSrc.includes('protocolBadgeText'), 'ProtocolBadge.vue 使用 protocolBadgeText')
  yes(/font-size:\s*11px/.test(badgeSrc), 'ProtocolBadge.vue 徽标字号为 11px')
  yes(badgeSrc.includes('protocol.badgeTip'), 'ProtocolBadge.vue 使用 protocol.badgeTip 提示')
  yes(badgeSrc.includes('proto-tag') && badgeSrc.includes('--mp-chip-get-solid'),
    'ProtocolBadge.vue 消费协议/方法 token')

  const treeSrc = read('src/components/workbench/DirectoryTree.vue')
  yes(/import\s+ProtocolBadge\s+from/.test(treeSrc), 'DirectoryTree.vue 引入 ProtocolBadge')
  yes(/<protocol-badge\b/.test(treeSrc), 'DirectoryTree.vue 模板渲染 protocol-badge')
  const submitStart = treeSrc.indexOf('async function submitNewApi')
  const submitEnd = treeSrc.indexOf('async function onNodeDrop', submitStart)
  const submitBody = submitStart >= 0 && submitEnd > submitStart
    ? treeSrc.slice(submitStart, submitEnd)
    : ''
  yes(submitBody !== '', 'DirectoryTree.vue 解析到 submitNewApi 函数体')
  yes(
    submitBody.includes('createApi(')
      && /protocol:\s*newApiForm\.protocol/.test(submitBody)
      && /method:\s*newApiForm\.method/.test(submitBody),
    'submitNewApi 向 createApi 传入 protocol 与 method',
  )
  yes(treeSrc.includes('protocol:') && treeSrc.includes('protocolTok'),
    'DirectoryTree.vue 含 protocol: 搜索解析逻辑')
}

/* ============ 8) ApiDetailView / GrpcSpecBar 多协议契约 ============ */
console.log('\n== 8) ApiDetailView / GrpcSpecBar 契约 ==')
{
  const read = (rel: string): string => readFileSync(new URL(`../${rel}`, import.meta.url), 'utf8')
  const detailSrc = read('src/views/ApiDetailView.vue')
  const applyStart = detailSrc.indexOf('function applyApiToForm')
  const applyEnd = detailSrc.indexOf('function selectInitialExampleId', applyStart)
  const applyBody = applyStart >= 0 && applyEnd > applyStart ? detailSrc.slice(applyStart, applyEnd) : ''
  yes(applyBody !== '', 'ApiDetailView.vue 解析到 applyApiToForm 函数体')
  yes(applyBody.includes('protocol: normalizeProtocol(api.protocol)'), 'applyApiToForm 写回 protocol')
  yes(applyBody.includes('grpc_spec:') && applyBody.includes('api.grpc_spec'), 'applyApiToForm 写回 grpc_spec')
  yes(detailSrc.includes('buildProtocolMockUrl'), 'ApiDetailView.vue 使用 buildProtocolMockUrl')
  yes(detailSrc.includes('buildMatchBodyPayload') && detailSrc.includes('resolvePathParamsInUrl'),
    'ApiDetailView.vue 复制命令还原 match_body 与 match_path_params')
  yes(detailSrc.includes('graphqlVariablesFromExample') && detailSrc.includes('graphqlVariables:'),
    'ApiDetailView.vue 从 match_body 重建 GraphQL variables 并传给复制命令')
  yes(detailSrc.includes('buildGrpcEndpointUrl') && detailSrc.includes('mockCallDisplay')
    && detailSrc.includes('{{ mockCallDisplay }}'),
    'ApiDetailView.vue 对 gRPC 展示 host:port 端点而非 /mock URL')
  yes(detailSrc.includes('buildProtocolCopyCommand'), 'ApiDetailView.vue 使用 buildProtocolCopyCommand')
  yes(/import\s+GrpcSpecBar\s+from/.test(detailSrc), 'ApiDetailView.vue 引入 GrpcSpecBar')
  yes(/<grpc-spec-bar\b/.test(detailSrc), 'ApiDetailView.vue 模板渲染 grpc-spec-bar')
  yes(detailSrc.includes('onProtocolChange') && detailSrc.includes('protocol.switchConfirm'),
    'ApiDetailView.vue 协议切换有确认与处理')
  yes(detailSrc.includes('protocolAllowedMethods') && detailSrc.includes('isMethodLocked'),
    'ApiDetailView.vue 方法选项按协议过滤并锁定')
  yes(detailSrc.includes(':api-protocol="currentProtocol"')
    && detailSrc.includes(':api-grpc-spec="form.grpc_spec ?? null"'),
    'ApiDetailView.vue 向 ExampleEditor 透传协议与 grpc_spec')
  yes(/class="protocol-select"/.test(detailSrc) && /\.protocol-select\s*\{[^}]*width:\s*118px/.test(detailSrc),
    'protocol-select 宽度走 scoped 118px')

  const grpcSrc = read('src/components/workbench/GrpcSpecBar.vue')
  yes(grpcSrc.includes('proto_asset_key'), 'GrpcSpecBar.vue 含 proto_asset_key')
  yes(grpcSrc.includes('call_type'), 'GrpcSpecBar.vue 含 call_type')
  yes(grpcSrc.includes('listAssets') && grpcSrc.includes('.proto'), 'GrpcSpecBar.vue 拉取并过滤 .proto 资产')
  yes(grpcSrc.includes("'sync-path'"), 'GrpcSpecBar.vue 声明 sync-path 事件')
  yes(grpcSrc.includes("router.push({ name: 'workbench-assets', params: { id: props.projectId } })"),
    'GrpcSpecBar.vue 无 .proto 资产时走 workbench-assets 命名路由')
  yes(!/\/projects\/\$\{props\.projectId\}\/assets/.test(grpcSrc),
    'GrpcSpecBar.vue 不再拼接不存在的 /projects/:id/assets 路径')
  yes(/grid-template-columns:\s*repeat\(4,\s*minmax\(0,\s*1fr\)\)/.test(grpcSrc),
    'GrpcSpecBar.vue 使用响应式 4 列 grid')
  yes(/<el-select\b[^>]*\bv-model="callType"/.test(grpcSrc),
    'GrpcSpecBar.vue 调用模式使用 el-select')
  yes(grpcSrc.includes('use_reflection'), 'GrpcSpecBar.vue 含 use_reflection')
  yes(grpcSrc.includes('gsb-head-actions') && grpcSrc.includes('protocol.grpcUseReflection')
    && grpcSrc.includes('protocol.grpcReflectionTip'),
    'GrpcSpecBar.vue 头部动作区展示允许服务端反射开关与说明提示')
  yes(detailSrc.includes('grpcProtoFilename') && detailSrc.includes(':proto-filename="grpcProtoFilename"'),
    'ApiDetailView.vue 解析 proto 文件名并下传给 ExampleEditor')
  yes(!/#[0-9a-fA-F]{3,6}\b/.test(grpcSrc), 'GrpcSpecBar.vue 不写死颜色字面量（全走主题 token）')
}


/* ============ 8b) 匹配条件按协议支持矩阵守卫 ============ */
console.log('\n== 8b) 匹配条件按协议支持矩阵 ==')
{
  const read = (rel: string): string => readFileSync(new URL(`../${rel}`, import.meta.url), 'utf8')
  const editor = read('src/components/workbench/ExampleEditor.vue')
  yes(/protocol === 'graphql' \|\| protocol === 'grpc'[\s\S]{0,120}return true/.test(editor),
    'GraphQL GET 与 gRPC 的 Body 匹配条件仍展示（不再被 GET 方法隐藏）')
  yes(editor.includes('grpcMetadataHint'), 'gRPC Header 条件展示 metadata 匹配说明')
  yes(editor.includes('ee-grpc-routing-bar') && editor.includes('x-simmock-project:') && editor.includes('onCopyGrpcRoutingHeader'),
    'gRPC Metadata 页签顶部展示只读 x-simmock-project 路由头并支持一键复制')
  yes(!/matchConditions\.headers\.push\([\s\S]{0,120}x-simmock-project/i.test(editor),
    '不会将 x-simmock-project 自动写入可编辑的 matchConditions.headers')
  yes(editor.includes("isGrpc ? 'Metadata' : 'Header'"), 'gRPC 的 Header 页签标签改为 Metadata')
  yes(/isGrpc && o\.value === 'query'\) return o\.count > 0/.test(editor)
    && /isGrpc && o\.value === 'path'\) return o\.count > 0/.test(editor),
    'gRPC 无存量条件时隐藏 Query/Path 页签（有存量才保留用于删除）')
  yes(editor.includes('applySmartPreviewDefaults') && editor.includes('smartFillCtx(requestCtx.value, makeFillInput())')
    && /applySmartPreviewDefaults\(\)\n(?:\s*hydratePreviewFromCache\(\)\n)?\s*schedulePreview\(/.test(editor),
    '实时预览默认使用与试一试同源的智能预填示例上下文（而非空请求直接报错）')
  yes(/if \(!ctxUserTouched\.value\) applySmartPreviewDefaults\(\)/.test(editor),
    '有最近调用记录时也补齐模板引用的缺失字段（空 body 不再报错）')
  yes(/currentProtocol === 'grpc' && matchConditions\.query\.length/.test(editor)
    && editor.includes('grpcQueryIgnoredWarn'), 'gRPC 存量 Query 条件提示不生效')
  yes(/currentProtocol === 'grpc' && matchConditions\.path\.length/.test(editor)
    && editor.includes('grpcPathIgnoredWarn'), 'gRPC 存量 Path 条件提示不生效且可删')
  yes(!/size="small" class="ee-match-add" @click="addMatchCondition\('query'\)"[^>]*v-if="!readonly"/.test(editor)
    && /!readonly && currentProtocol !== 'grpc'[^>]*@click="addMatchCondition\('query'\)"/.test(editor),
    'gRPC 隐藏「添加 Query 条件」按钮')
  yes(/!readonly && hasPathParams && currentProtocol !== 'grpc'[^>]*@click="addMatchCondition\('path'\)"/.test(editor),
    'gRPC 隐藏「添加 Path 条件」按钮')
  const zhLoc = read('src/locales/zh-CN/exampleEditor.ts')
  const enLoc = read('src/locales/en/exampleEditor.ts')
  yes(zhLoc.includes('grpcPathIgnoredWarn') && enLoc.includes('grpcPathIgnoredWarn'),
    'gRPC Path 条件不支持说明中英文齐全')
  yes(zhLoc.includes('grpcRoutingAutoTag') && enLoc.includes('grpcRoutingAutoTag')
    && zhLoc.includes('grpcRoutingCopyTip') && enLoc.includes('grpcRoutingCopyTip')
    && zhLoc.includes('grpcRoutingCopied') && enLoc.includes('grpcRoutingCopied'),
    '双语 locale 包含 gRPC 自动路由提示条全部文案')
}

/* ============ 9) 多协议编辑器与 ExampleEditor 接线契约 ============ */
console.log('\n== 9) 多协议编辑器与 ExampleEditor 接线契约 ==')
{
  const read = (rel: string): string => readFileSync(new URL(`../${rel}`, import.meta.url), 'utf8')

  const graphqlHelperSrc = read('src/components/workbench/GraphqlMatchHelper.vue')
  yes(graphqlHelperSrc.includes("defineEmits<{ (e: 'update:rows', v: MatchCond[]): void }>"),
    'GraphqlMatchHelper.vue 声明单向 update:rows 事件')
  yes(graphqlHelperSrc.includes("'operationName'")
    && graphqlHelperSrc.includes("'operation_name'")
    && graphqlHelperSrc.includes("'$.operationName'")
    && graphqlHelperSrc.includes("'jsonpath:$.operationName'"),
    'GraphqlMatchHelper.vue 兼容四种 operationName 键名')
  yes(graphqlHelperSrc.includes("'jsonpath:$.variables.'")
    && graphqlHelperSrc.includes("'$.variables.'")
    && graphqlHelperSrc.includes("'variables.'"),
    'GraphqlMatchHelper.vue 解析 jsonpath/$.variables./variables. 三种变量前缀')
  yes(graphqlHelperSrc.includes('protocol.graphqlHelperTitle')
    && graphqlHelperSrc.includes('protocol.graphqlOperationName')
    && graphqlHelperSrc.includes('protocol.graphqlVariables'),
    'GraphqlMatchHelper.vue 全部文案走 protocol.* 词条')
  yes(!/var\(--(?!code-|mp-)/.test(graphqlHelperSrc),
    'GraphqlMatchHelper.vue 只消费 --code-* / --mp-* 主题变量')

  const sseSrc = read('src/components/workbench/SseEventsEditor.vue')
  yes(sseSrc.includes('SseEventSpec') && sseSrc.includes("emit('update:modelValue'"),
    'SseEventsEditor.vue 受控读写 SseEventSpec[]')
  yes(sseSrc.includes("event: 'message'") && sseSrc.includes("event: 'done'")
    && sseSrc.includes("data: '[DONE]'"),
    'SseEventsEditor.vue 提供空白帧与完成帧默认值')
  yes(sseSrc.includes("t('protocol.sseFrameIndex'")
    && sseSrc.includes("t('protocol.sseDelayOverLimit'")
    && sseSrc.includes('tabular-nums'),
    'SseEventsEditor.vue 等宽帧序号与超限提示')
  yes(sseSrc.includes('VarTextArea') && sseSrc.includes('<var-text-area'),
    'SseEventsEditor.vue 的 data 使用 VarTextArea')
  yes(sseSrc.includes('var(--code-bg-soft)')
    && sseSrc.includes('var(--code-border)')
    && sseSrc.includes('var(--code-text)'),
    'SseEventsEditor.vue 样式消费 --code-* 代码主题变量')
  const sseEditorRule = sseSrc.match(/\.sse-editor\s*\{[^}]*\}/)?.[0] ?? ''
  yes(!sseSrc.includes('height: 100%') && !/overflow:\s*auto/.test(sseEditorRule),
    'SseEventsEditor.vue 去除 height:100% 内层滚动壳')
  yes(!/#[0-9a-fA-F]{3,6}\b/.test(sseSrc),
    'SseEventsEditor.vue 不写死颜色字面量')

  const wsSrc = read('src/components/workbench/WsRulesEditor.vue')
  yes(wsSrc.includes('WsRulesSpec') && wsSrc.includes("emit('update:modelValue'"),
    'WsRulesEditor.vue 受控读写 WsRulesSpec')
  yes(wsSrc.includes("'on_connect'") && wsSrc.includes("'on_message'")
    && wsSrc.includes("'interval_push'"),
    'WsRulesEditor.vue 含建连/消息/定时三区')
  yes(wsSrc.includes('localizedOperatorOptions') && wsSrc.includes('showsValueInput'),
    'WsRulesEditor.vue 复用算子选项与 showsValueInput 判定')
  yes(wsSrc.includes('protocol.wsReplyDelayRangeError')
    && wsSrc.includes('protocol.wsIntervalRangeError')
    && wsSrc.includes('protocol.wsBinaryHint'),
    'WsRulesEditor.vue 区间校验与二进制提示走 protocol.* 词条')
  yes(wsSrc.includes('<var-text-area') && wsSrc.includes('var(--code-bg-soft)')
    && wsSrc.includes('var(--code-border)'),
    'WsRulesEditor.vue 载荷使用 VarTextArea 并消费代码主题变量')
  const wsEditorRule = wsSrc.match(/\.wsr-editor\s*\{[^}]*\}/)?.[0] ?? ''
  yes(!wsSrc.includes('height: 100%') && !/overflow:\s*auto/.test(wsEditorRule),
    'WsRulesEditor.vue 去除 height:100% 内层滚动壳')
  yes(wsSrc.includes("t('protocol.wsRepliesTitle'"),
    'WsRulesEditor.vue 回复区标题使用 protocol.wsRepliesTitle')
  yes(!/#[0-9a-fA-F]{3,6}\b/.test(wsSrc),
    'WsRulesEditor.vue 不写死颜色字面量')
  const examplesContractSrc = read('src/api/examples.ts')
  yes(examplesContractSrc.includes('frame_type?: WsFrameType'),
    'examples.ts 的 WsIntervalPushSpec 包含 frame_type?: WsFrameType')
  yes(wsSrc.includes('wsr-frame-box')
    && wsSrc.includes('updateInterval({ frame_type:')
    && wsSrc.includes("raw.frame_type === 'binary'"),
    'WsRulesEditor.vue 的 interval_push 使用 wsr-frame-box 并兼容 frame_type')
  yes(wsSrc.includes('isValidBase64Content') && wsSrc.includes('binaryPayloadError')
    && wsSrc.includes("t('protocol.wsBinaryInvalid')")
    && wsSrc.includes('moveMessageRule'),
    'WsRulesEditor.vue 含二进制帧 Base64 实时校验与 on_message 规则排序')

  const editorSrc = read('src/components/workbench/ExampleEditor.vue')
  yes(editorSrc.includes('GraphqlMatchHelper') && editorSrc.includes('SseEventsEditor')
    && editorSrc.includes('WsRulesEditor'),
    'ExampleEditor.vue 引入三个多协议编辑器组件')
  yes(editorSrc.includes('ee-code-card--structured'),
    'ExampleEditor.vue 为结构化协议绑定 ee-code-card--structured')
  yes(editorSrc.includes('const currentProtocol = computed<ApiProtocol>(() => normalizeProtocol(props.apiProtocol))'),
    'ExampleEditor.vue 归一化当前协议')
  yes(editorSrc.includes('formatSseWirePreview'),
    'ExampleEditor.vue 使用 formatSseWirePreview 生成 SSE wire 预览')
  yes(editorSrc.includes('form.sse_events = Array.isArray(next.sse_events) ? next.sse_events.map((e) => ({ ...e })) : null'),
    'ExampleEditor.vue 在 modelValue 同步时深拷贝 sse_events')
  yes(editorSrc.includes('form.ws_rules = next.ws_rules ? JSON.parse(JSON.stringify(next.ws_rules)) : null'),
    'ExampleEditor.vue 在 modelValue 同步时深拷贝 ws_rules')
  yes(editorSrc.includes('form.sse_events = Array.isArray(data.sse_events) ? data.sse_events.map((e) => ({ ...e })) : null')
    && editorSrc.includes('form.ws_rules = data.ws_rules ? JSON.parse(JSON.stringify(data.ws_rules)) : null'),
    'ExampleEditor.vue 在 onSave 回填时归一化 sse_events / ws_rules')
  yes(editorSrc.includes("t('protocol.sseSectionEvents')")
    && editorSrc.includes('form.sse_events?.length || 0')
    && editorSrc.includes('sseWirePreview')
    && editorSrc.includes('<body-preview-box :text="sseWirePreview" format="text" />'),
    'ExampleEditor.vue SSE 响应页签与实时 wire 预览接线')
  yes(editorSrc.includes('<graphql-match-helper')
    && editorSrc.includes(':rows="matchConditions.body"')
    && editorSrc.includes('@update:rows="onGraphqlRowsUpdate"'),
    'ExampleEditor.vue GraphQL 匹配助手与 matchConditions.body 同步')
  yes(editorSrc.includes("currentProtocol === 'websocket'")
    && editorSrc.includes("wsSubprotocolValue")
    && editorSrc.includes("'Sec-WebSocket-Protocol'")
    && editorSrc.includes("t('protocol.wsSubprotocolMatch')"),
    'ExampleEditor.vue WebSocket 子协议快捷输入条接线')
  yes(editorSrc.includes('<sse-events-editor') && editorSrc.includes('<ws-rules-editor')
    && editorSrc.includes(':model-value="form.sse_events"')
    && editorSrc.includes(':model-value="form.ws_rules"'),
    'ExampleEditor.vue 响应体按协议渲染 SSE / WS 编辑器')
  yes(editorSrc.includes("t('protocol.grpcStatusQuickAdd')")
    && editorSrc.includes('GRPC_STATUS_OPTIONS')
    && editorSrc.includes('grpcStatusValue')
    && editorSrc.includes('grpcMessageValue'),
    'ExampleEditor.vue gRPC 响应头快捷填写条接线')
  const tryRunnerTag = editorSrc.match(/<try-runner\b[\s\S]*?\/>/)?.[0] ?? ''
  yes(tryRunnerTag.includes(':api-protocol="currentProtocol"'),
    '<try-runner> 透传 :api-protocol="currentProtocol"')
  yes(tryRunnerTag.includes(':api-grpc-spec="props.apiGrpcSpec ?? null"'),
    '<try-runner> 透传 :api-grpc-spec="props.apiGrpcSpec ?? null"')
  yes(editorSrc.includes('isJsonOnlyProtocol'),
    'ExampleEditor.vue 使用 isJsonOnlyProtocol 收敛 JSON / ProtoJSON 响应格式')
  yes(editorSrc.includes('protocol.grpcBodyProtoJsonHint'),
    'ExampleEditor.vue 展示 gRPC ProtoJSON 内联引导')
  yes(tryRunnerTag.includes(`:api-method="props.apiMethod || 'GET'"`),
    '<try-runner> 透传 :api-method="props.apiMethod || \'GET\'"')
  yes(tryRunnerTag.includes(`:project-code="props.projectCode || ''"`),
    '<try-runner> 透传 :project-code="props.projectCode || \'\'"')
  yes(editorSrc.includes(`:disabled="readonly || currentProtocol === 'websocket'"`)
    && editorSrc.includes('protocol.wsStatusLockedTip')
    && editorSrc.includes("form.status_code = 101"),
    'ExampleEditor.vue WebSocket 状态码锁定 101 并展示提示')
  yes(editorSrc.includes(`v-if="currentProtocol !== 'websocket'" class="meta-item-delay"`),
    'ExampleEditor.vue WebSocket 隐藏握手层模板延时项')

  const detailSrc = read('src/views/ApiDetailView.vue')
  const createFn = detailSrc.slice(
    detailSrc.indexOf('async function onCreateExample('),
    detailSrc.indexOf('function onExampleSaved('),
  )
  yes(createFn.includes("kind === 'blank'")
    && createFn.includes("currentProtocol.value === 'graphql'")
    && createFn.includes('JSON.stringify({ data: {}, errors: [] }, null, 2)'),
    'ApiDetailView.vue GraphQL 空白模板默认返回 data/errors 结构')
  yes(createFn.includes("currentProtocol.value === 'websocket' ? 101 : tpl.status_code"),
    'ApiDetailView.vue WebSocket 新模板默认状态码 101')
  yes(createFn.includes("currentProtocol.value === 'sse'")
    && createFn.includes("sse_events = [{ event: 'message'"),
    'ApiDetailView.vue SSE 新模板附带示例事件帧')
}

/* ============ 10) TryRunner 多协议在线调试组件契约 ============ */
console.log('\n== 10) TryRunner 多协议在线调试组件契约 ==')
{
  const read = (rel: string): string => readFileSync(new URL(`../${rel}`, import.meta.url), 'utf8')

  const sseSrc = read('src/components/workbench/TrySseTimeline.vue')
  yes(sseSrc.includes('AbortController'), 'TrySseTimeline.vue 使用 AbortController 管理连接')
  yes(sseSrc.includes("headers.set('Accept', 'text/event-stream')"),
    'TrySseTimeline.vue 强制设置 Accept: text/event-stream')
  yes(sseSrc.includes('resp.body.getReader()') && sseSrc.includes('createSseStreamParser'),
    'TrySseTimeline.vue 用 getReader + createSseStreamParser 增量解析')
  yes(sseSrc.includes('decoder.decode()') && sseSrc.includes('parser.flush()'),
    'TrySseTimeline.vue 结束前 flush 最后一个 decoder 与 parser buffer')
  yes(sseSrc.includes('JSON.stringify(parsed, null, 2)'),
    'TrySseTimeline.vue 对 JSON data 自动格式化并保留纯文本兜底')
  yes(sseSrc.includes('MAX_FRAMES = 500') && sseSrc.includes('truncated.value = true'),
    'TrySseTimeline.vue 帧上限 500 并记录 truncated')
  yes(sseSrc.includes('frames.value.unshift(') && sseSrc.includes('frames.value.slice(0, MAX_FRAMES)'),
    'TrySseTimeline.vue 新帧置顶首行并保留最新 500 条')
  yes(sseSrc.includes('controllerRef.value.abort()'), 'TrySseTimeline.vue 停止时立即 abort')
  yes(/watch\(\s*\(\)\s*=>\s*props\.visible/.test(sseSrc) && sseSrc.includes('if (!v)') && sseSrc.includes('stopStream()')
    && sseSrc.includes('onBeforeUnmount(stopStream)'),
    'TrySseTimeline.vue 抽屉关闭与卸载都 stopStream')
  yes(!sseSrc.includes('v-html'), 'TrySseTimeline.vue 不使用 v-html（只用文本插值/pre）')
  yes(sseSrc.includes('!props.mockBaseUrl')
    && sseSrc.includes("!(props.mockBaseUrl || '').trim()")
    && sseSrc.includes("t('try.notConfigured')"),
    'TrySseTimeline.vue 缺 mockBaseUrl 时禁用按钮并拦截 startStream，不打向空 base URL')
  yes(/watch\(\s*\[\s*\(\)\s*=>\s*props\.apiPath\s*,\s*\(\)\s*=>\s*props\.apiMethod\s*\]/.test(sseSrc),
    'TrySseTimeline.vue 监听 apiPath/apiMethod 同步输入并避开 active 态')
  yes(sseSrc.includes('.sse-req-card')
    && sseSrc.includes('protocol.trySseHeadersTab')
    && sseSrc.includes(':rows="6"'),
    'TrySseTimeline.vue 使用 .sse-req-card 请求参数卡片、Headers 页签与 :rows="6" 文本域')
  yes(sseSrc.includes('function fillLastEventId')
    && sseSrc.includes("'Last-Event-ID'")
    && sseSrc.includes('protocol.trySseFillLastEventId'),
    'TrySseTimeline.vue 提供一键填入 Last-Event-ID 按钮并支持携带最新帧 ID')

  const kvEditorSrc = read('src/components/workbench/KvEditor.vue')
  yes(kvEditorSrc.includes('COMMON_RESPONSE_HEADER_NAMES'),
    'KvEditor.vue 复用 COMMON_RESPONSE_HEADER_NAMES 提供响应头联想')
  const httpBodyFormatSrc = read('src/utils/httpBodyFormat.ts')
  const respHeadersStart = httpBodyFormatSrc.indexOf('export const COMMON_RESPONSE_HEADER_NAMES')
  const respHeadersArrStart = respHeadersStart >= 0 ? httpBodyFormatSrc.indexOf('= [', respHeadersStart) : -1
  const respHeadersBlock = respHeadersArrStart >= 0
    ? httpBodyFormatSrc.slice(respHeadersArrStart, httpBodyFormatSrc.indexOf(']', respHeadersArrStart) + 1)
    : ''
  for (const h of ['ETag', 'Content-Disposition', 'X-Accel-Buffering', 'Sec-WebSocket-Protocol']) {
    yes(respHeadersBlock.includes(`'${h}'`), `COMMON_RESPONSE_HEADER_NAMES 响应头联想包含 ${h}`)
  }

  const exampleHeadersSrc = read('src/components/workbench/ExampleEditor.vue')
  for (const h of ['Last-Event-ID', 'Sec-WebSocket-Protocol', 'X-SimMock-Project', 'Idempotency-Key']) {
    yes(exampleHeadersSrc.includes(`'${h}'`), `ExampleEditor.vue 请求头联想包含 ${h}`)
  }

  const wsRulesSrc = read('src/components/workbench/WsRulesEditor.vue')
  yes(wsRulesSrc.includes('.wsr-frame-box') && wsRulesSrc.includes('.wsr-type-seg'),
    'WsRulesEditor.vue 使用 .wsr-frame-box 与 .wsr-type-seg 复合输入盒')

  const exampleEditorSrc = read('src/components/workbench/ExampleEditor.vue')
  const structuredRule = exampleEditorSrc.slice(
    exampleEditorSrc.indexOf('.ee-code-card--structured'),
  )
  yes(structuredRule.includes('overflow: visible')
    && !structuredRule.includes('max-height: 220px')
    && !structuredRule.includes('max-height: 200px'),
    'ExampleEditor.vue 结构化协议预览区自然伸展，不再限高')

  const wsSrc = read('src/components/workbench/TryWsConsole.vue')
  yes(wsSrc.includes('new WebSocket') && wsSrc.includes('wss://') && wsSrc.includes('ws://'),
    'TryWsConsole.vue 将 http(s) 地址转为 ws(s) 并建立 WebSocket')
  yes(wsSrc.includes('window.location') || wsSrc.includes('window.location?.origin'),
    'TryWsConsole.vue 无协议时从 window.location origin 推导 ws(s)')
  yes(wsSrc.includes('TextEncoder') && wsSrc.includes('base64:') && wsSrc.includes('atob'),
    'TryWsConsole.vue 支持 base64: 校验与 UTF-8 TextEncoder 二进制编码')
  yes(wsSrc.includes('socket.close()'), 'TryWsConsole.vue disconnect 调用 socket.close()')
  yes(wsSrc.includes('socket.binaryType = \'arraybuffer\''), 'TryWsConsole.vue 使用 arraybuffer 接收二进制帧')
  yes(wsSrc.includes('MAX_MESSAGES = 500') && wsSrc.includes('truncated.value = true'),
    'TryWsConsole.vue 消息上限 500 并记录 truncated')
  yes(wsSrc.includes('messages.value.unshift(') && wsSrc.includes('messages.value.slice(0, MAX_MESSAGES)'),
    'TryWsConsole.vue 新消息置顶首行并保留最新 500 条')
  yes(wsSrc.includes("protocol.tryWsBrowserHeaderLimit"), 'TryWsConsole.vue 展示浏览器握手 Header 限制提示')
  yes(/watch\(\s*\(\)\s*=>\s*props\.visible/.test(wsSrc) && wsSrc.includes('disconnect()')
    && wsSrc.includes('onBeforeUnmount(() => disconnect())'),
    'TryWsConsole.vue 抽屉关闭与卸载都 disconnect')
  yes(!wsSrc.includes('v-html'), 'TryWsConsole.vue 不使用 v-html（只用文本插值/pre）')
  yes(wsSrc.includes('!props.mockBaseUrl')
    && wsSrc.includes("!(props.mockBaseUrl || '').trim()")
    && wsSrc.includes("t('try.notConfigured')"),
    'TryWsConsole.vue 缺 mockBaseUrl 时禁用按钮并拦截 connect，不连向 Vite HMR WebSocket')
  yes(/watch\(\s*\[\s*\(\)\s*=>\s*props\.apiPath\s*,\s*\(\)\s*=>\s*props\.initialSubprotocol\s*\]/.test(wsSrc),
    'TryWsConsole.vue 监听 apiPath/initialSubprotocol 同步输入并避开 active 态')
  yes(sseSrc.includes('min-width: 0') && sseSrc.includes('box-sizing: border-box'),
    'TrySseTimeline.vue 控件声明 min-width:0 与 box-sizing:border-box')
  yes(wsSrc.includes('min-width: 0') && wsSrc.includes('box-sizing: border-box'),
    'TryWsConsole.vue 控件声明 min-width:0 与 box-sizing:border-box')

  const grpcSrc = read('src/components/workbench/TryGrpcCard.vue')
  yes(grpcSrc.includes('buildProtocolCopyCommand')
    && grpcSrc.includes("protocol: 'grpc'")
    && grpcSrc.includes('protoFileName')
    && grpcSrc.includes('copyToClipboard'),
    'TryGrpcCard.vue 生成并复制带 -proto 的 grpcurl 命令')
  yes(grpcSrc.includes('protocol.tryGrpcNoticeTitle') && grpcSrc.includes('protocol.tryGrpcNoticeBody'),
    'TryGrpcCard.vue 展示中性引导标题与说明')
  yes(grpcSrc.includes('var(--mp-color-bg-soft)') && grpcSrc.includes('var(--mp-color-border)'),
    'TryGrpcCard.vue 消费 --mp-color-bg-soft / --mp-color-border')
  yes(!grpcSrc.includes('grpc-command-head') && grpcSrc.includes('.grpc-cmd-box'),
    'TryGrpcCard.vue 去掉冗余标题条，使用单栏终端命令条 .grpc-cmd-box')
  yes(grpcSrc.includes('projectCode') && grpcSrc.includes('protocol.tryGrpcProtoHint'),
    'TryGrpcCard.vue 透传 projectCode 并展示 -proto 提示')
  yes(!/#[0-9a-fA-F]{3,6}\b/.test(grpcSrc), 'TryGrpcCard.vue 不写死颜色字面量')

  const runnerSrc = read('src/components/workbench/TryRunner.vue')
  yes(runnerSrc.includes('normalizeProtocol(props.apiProtocol)') && runnerSrc.includes('currentProtocol'),
    'TryRunner.vue 归一化当前协议')
  yes(runnerSrc.includes('<try-sse-timeline') && runnerSrc.includes('<try-ws-console')
    && runnerSrc.includes('<try-grpc-card'),
    'TryRunner.vue 渲染 SSE / WS / gRPC 协议分支组件')
  yes(runnerSrc.includes(':visible="open"')
    && runnerSrc.includes(':initial-subprotocol="initialWsSubprotocol"'),
    'TryRunner.vue 向 SSE / WS 组件透传 visible 与初始子协议')
  yes(runnerSrc.includes("'sec-websocket-protocol'"),
    'TryRunner.vue 大小写无关提取 Sec-WebSocket-Protocol 头')
  yes(runnerSrc.includes('protocol.tryGraphqlTitle')
    && runnerSrc.includes("method: 'POST'")
    && runnerSrc.includes("body_format: 'raw'")
    && runnerSrc.includes("body_sub_type: 'json'")
    && runnerSrc.includes('JSON.stringify(payload, null, 2)')
    && runnerSrc.includes('application/json'),
    'TryRunner.vue GraphQL 构建区同步 body / POST / JSON Content-Type')
  yes(runnerSrc.includes('v-if="httpLikeProtocol && history.length"'),
    'TryRunner.vue 非 HTTP 协议不渲染 HTTP 试跑历史')
  yes(!runnerSrc.includes('class="ctx-hint"'),
    'TryRunner.vue 不再渲染多余的 .ctx-hint 说明条')
  yes(runnerSrc.includes(':api-method="props.apiMethod"'),
    'TryRunner.vue 向 SSE 时间线透传 apiMethod')
  yes(runnerSrc.includes(`:project-code="props.projectCode || ''"`),
    'TryRunner.vue 向 gRPC 引导卡透传 projectCode')
  yes(runnerSrc.includes("effectiveMethod === 'GET'")
    && runnerSrc.includes('nextQuery.query = gqlQuery.value')
    && runnerSrc.includes('nextQuery.operationName = op'),
    'TryRunner.vue GraphQL 构建区兼容 GET 查询参数')
  yes(runnerSrc.includes("ctx.query?.query") || runnerSrc.includes('queryObj.query'),
    'TryRunner.vue GraphQL 回显兼容 GET query 参数')

  const zhSrc = read('src/locales/zh-CN/protocol.ts')
  const enSrc = read('src/locales/en/protocol.ts')
  for (const key of [
    'trySseStart', 'trySseStop', 'trySseConnecting', 'trySseStreaming', 'trySseDone',
    'trySseStopped', 'trySseEmpty', 'trySseTruncated', 'trySseHeadersTab', 'trySseBodyTab',
    'tryWsConnect', 'tryWsDisconnect',
    'tryWsConnected', 'tryWsDisconnected', 'tryWsAbnormalClose', 'tryWsSend', 'tryWsClear',
    'tryWsBrowserHeaderLimit', 'tryWsTruncated', 'tryGrpcNoticeTitle', 'tryGrpcNoticeBody',
    'tryGraphqlTitle', 'tryGraphqlQuery', 'tryGraphqlVariables', 'tryGraphqlOperationName',
    'tryGraphqlInvalidVars',
  ]) {
    yes(zhSrc.includes(`${key}:`) && enSrc.includes(`${key}:`),
      `protocol.${key} 中英词条成对存在`)
  }
  yes(zhSrc.includes("tryWsDisconnected: '已断开'"),
    'zh-CN protocol.tryWsDisconnected 为「已断开」')
  yes(!zhSrc.includes("tryWsDisconnected: '异常关闭'"),
    'zh-CN protocol.tryWsDisconnected 不再误写为「异常关闭」')
  yes(zhSrc.includes("tryWsClosed: '已断开'") && enSrc.includes("tryWsClosed: 'Disconnected'"),
    '保留 tryWsClosed 词条不破坏现有引用')
  yes(zhSrc.includes("tryWsAbnormalClose: '异常关闭（code {code}）'")
    && enSrc.includes("tryWsAbnormalClose: 'Closed abnormally (code {code})'"),
    'protocol.tryWsAbnormalClose 中英模板含 code 占位符')
  yes(wsSrc.includes('socket.onclose = (ev: CloseEvent)')
    && wsSrc.includes('ev.wasClean')
    && wsSrc.includes('ev.code === 1000')
    && wsSrc.includes('ev.code === 1001')
    && wsSrc.includes("t('protocol.tryWsDisconnected')")
    && wsSrc.includes("t('protocol.tryWsAbnormalClose', { code: ev.code })"),
    'TryWsConsole.vue 通过 CloseEvent 区分正常关闭与异常关闭提示')
}


/* ============ 11) 调用日志协议展示与用户手册多协议章节 ============ */
console.log('\n== 11) 调用日志协议展示与用户手册多协议章节 ==')
{
  const read = (rel: string): string => readFileSync(new URL(`../${rel}`, import.meta.url), 'utf8')

  const listSrc = read('src/views/LogListView.vue')
  yes(/import\s+ProtocolBadge\s+from\s+['"]@\/components\/workbench\/ProtocolBadge\.vue['"]/.test(listSrc),
    'LogListView.vue 引入 ProtocolBadge')
  yes(listSrc.includes("import { PROTOCOL_OPTIONS, normalizeProtocol } from '@/utils/protocolMeta'"),
    'LogListView.vue 引入 PROTOCOL_OPTIONS 与 normalizeProtocol')
  yes(listSrc.includes("v-model=\"filter.protocol\"")
    && listSrc.includes(":placeholder=\"t('protocol.allProtocols')\"")
    && listSrc.includes('v-for="p in PROTOCOL_OPTIONS"')
    && listSrc.includes('class="page-filter-input"'),
    'LogListView.vue 协议筛选框绑定 filter.protocol 并使用 page-filter-input')
  yes(/<protocol-badge\s+:protocol="row\.protocol"\s+:method="row\.request_method"\s+:path="row\.request_path"\s+size="sm"\s*\/>/.test(listSrc),
    'LogListView.vue 表格用 protocol-badge 渲染协议/方法徽标')
  yes((listSrc.match(/<protocol-badge\b/g) || []).length >= 2,
    'LogListView.vue 主表与已选清单表都接入 protocol-badge')
  yes(listSrc.includes("filter = reactive<LogFilter>({\n  method: undefined,\n  protocol: undefined,"),
    'LogListView.vue filter 初始化包含 protocol')
  yes(listSrc.includes("const COLLAPSED_KEYS = ['status', 'method', 'protocol', 'api_id', 'example_id'] as const"),
    'LogListView.vue COLLAPSED_KEYS 包含 protocol')
  yes(listSrc.includes('if (q.protocol) filter.protocol = q.protocol'),
    'LogListView.vue restoreFromQuery 恢复 protocol')
  const resetStart = listSrc.indexOf('function onReset()')
  const resetEnd = listSrc.indexOf('function onPage(', resetStart)
  const resetBody = resetStart >= 0 && resetEnd > resetStart ? listSrc.slice(resetStart, resetEnd) : ''
  yes(resetBody.includes('protocol: undefined,'), 'LogListView.vue onReset 清空 filter.protocol')
  yes(/\.m-tag\s*\{\s*font-size:\s*11px/.test(listSrc)
    && ['.m-get', '.m-post', '.m-put', '.m-delete', '.m-patch', '.m-head', '.m-options']
      .every((sel) => listSrc.includes(sel)),
    'LogListView.vue 保留 .m-tag（11px）与 .m-get..m-options 守卫 CSS')

  const drawerSrc = read('src/components/workbench/LogDetailDrawer.vue')
  yes(/import\s+ProtocolBadge\s+from\s+['"]@\/components\/workbench\/ProtocolBadge\.vue['"]/.test(drawerSrc),
    'LogDetailDrawer.vue 引入 ProtocolBadge')
  yes(/<protocol-badge\s+:protocol="detail\.protocol"\s+:method="detail\.request_method"\s+:path="detail\.request_path"\s+size="md"\s*\/>/.test(drawerSrc),
    'LogDetailDrawer.vue 请求行用 protocol-badge 渲染协议/方法徽标')
  yes(/\.m-tag\s*\{\s*font-size:\s*11px/.test(drawerSrc)
    && ['.m-get', '.m-post', '.m-put', '.m-delete', '.m-patch', '.m-head', '.m-options']
      .every((sel) => drawerSrc.includes(sel)),
    'LogDetailDrawer.vue 保留 .m-tag（11px）与 .m-get..m-options 守卫 CSS')

  const zhManual = readFileSync(new URL('../../docs/user-manual.md', import.meta.url), 'utf8')
  const enManual = readFileSync(new URL('../../docs/user-manual.en.md', import.meta.url), 'utf8')
  yes(/^## 9\. .*（multi-protocol）$/m.test(zhManual)
    && /^## 9\. .*\(multi-protocol\)$/m.test(enManual),
    '中英文用户手册都有第 24 章 multi-protocol')
  for (const slug of ['protocol-types', 'graphql-mock', 'sse-mock', 'websocket-mock', 'grpc-mock']) {
    yes(zhManual.includes(`（${slug}）`) && enManual.includes(`(${slug})`),
      `中英文用户手册都有 ${slug} 小节`)
  }
  yes(zhManual.includes('jsonpath:$.variables.') && enManual.includes('jsonpath:$.variables.'),
    '手册说明 GraphQL variables 的 jsonpath:$.variables.* 条件')
  yes(zhManual.includes('Sec-WebSocket-Protocol') && enManual.includes('Sec-WebSocket-Protocol')
    && zhManual.includes('base64:') && enManual.includes('base64:'),
    '手册说明 WebSocket 子协议与 base64: 二进制帧')
  yes(zhManual.includes('grpc-status') && enManual.includes('grpc-status')
    && zhManual.includes('grpcurl -plaintext') && enManual.includes('grpcurl -plaintext'),
    '手册说明 gRPC 状态头与 grpcurl 命令')
  yes(zhManual.includes('30000 ms') && enManual.includes('30000 ms'),
    '手册说明 SSE 帧延迟上限 30000 ms')
}

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails > 0) {
  console.log('有断言失败')
  process.exit(1)
}
console.log('全部通过')
