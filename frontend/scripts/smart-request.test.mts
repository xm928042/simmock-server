import { buildSmartRequest, scanTemplateBodyRefs } from '../src/utils/smartRequest.ts'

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

if (fails) {
  console.error(`\nsmart-request：${checks} 条断言，${fails} 条失败`)
  process.exit(1)
}
console.log(`全部通过（smart-request：${checks} 条断言）`)
