/**
 * `${…}` 输入联想的纯逻辑守卫（utils/varSuggest.ts）。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/var-suggest.test.mts
 * 预期末行「N 条断言全部通过」，退出码 0。
 *
 * 为什么单开：这段逻辑原来长在 VarInput.vue 的 script setup 里，跟着 SFC 走，
 * node 里 import 不到、也就一条断言都没有。Task 8 把它搬成纯模块给
 * VarInput（plain 分支）与 VarTextArea 共用 —— 搬的过程最容易发生的回归是
 * 「顺序变了」（函数清单 400 条排完序把 request/path/vars.* 截掉）与
 * 「插到串尾而不是光标处」，所以这里把顺序、过滤、去重、40 条上限与
 * 光标后内容守恒都钉住。
 */
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { compileScript, parse } from '@vue/compiler-sfc'
import {
  autoCloseTemplateBrace,
  typedTemplateFragment,
  buildVarSuggestions,
  buildVarSuggestionItems,
  insertSuggestion,
  placeSuggestDetailCard,
  REQUEST_CONTEXT_PROPS,
} from '../src/utils/varSuggest.ts'

let fails = 0
let pass = 0
function eq(actual: unknown, expected: unknown, label: string) {
  const a = JSON.stringify(actual), e = JSON.stringify(expected)
  if (a !== e) {
    console.error(`✗ ${label}\n    实际 ${a}\n    期望 ${e}`)
    fails++
  } else {
    pass++
    console.log(`✓ ${label}`)
  }
}

// ---- 1) typedTemplateFragment：光标前是否在 `${xxx` 里 ----
eq(typedTemplateFragment('x ${vars.gl'), 'vars.gl', '串尾的未完成片段被识别')
eq(typedTemplateFragment('${'), '', '刚打出 ${ → 空片段（不是 null）')
eq(typedTemplateFragment('x'), null, '不在占位符里 → null')
eq(typedTemplateFragment(''), null, '空串 → null')
eq(typedTemplateFragment('$'), '', '单个 $ → 空片段（直接触发联想）')
eq(typedTemplateFragment('Bearer $'), '', '空格后的单个 $ → 空片段（直接触发联想）')
eq(typedTemplateFragment('$vars.gl'), 'vars.gl', '裸 $ 前缀被识别')
eq(typedTemplateFragment('$用户'), '用户', '裸 $ 中文前缀被识别')
eq(typedTemplateFragment('$$'), null, '转义 $$ → null（不触发）')
eq(typedTemplateFragment('$$foo'), null, '转义 $$foo → null（不触发）')
eq(typedTemplateFragment('$100'), null, '价格 $100 → null（不误触）')
eq(typedTemplateFragment('$ '), null, '$ 后跟空格 → null（不误触）')
eq(typedTemplateFragment('${a b'), null, '片段里有空格 → null（不是合法表达式前缀）')
eq(typedTemplateFragment('$${vars.gl'), 'vars.gl', '$${ 从第二个 $ 起识别（与引擎转义同口径）')

// ---- 2) 候选顺序：命名空间 → 真实变量 → 函数名 ----
const base = {
  globalNames: ['uid'],
  varSets: [
    { slug: 'checkout', name: 'Checkout', variables: ['tok'] },
    { slug: 'global', name: 'global', variables: ['uid'] },
  ],
  functionNames: ['now'],
}
eq(buildVarSuggestions('vars.gl', base), ['vars.global.'], '按已打片段过滤子命名空间')
eq(buildVarSuggestions('nope', base), [], '没有候选以该片段开头 → 空数组')
eq(buildVarSuggestions('', base),
  ['vars.', 'request.', 'path', 'faker.', 'vars.checkout.tok', 'vars.global.uid', 'vars.checkout.', 'vars.global.', 'now'],
  '空片段（刚打出 ${）→ 全部候选，顺序：命名空间 → 变量 → 子命名空间 → 函数')
eq(buildVarSuggestions('vars.', base),
  ['vars.checkout.', 'vars.global.'],
  'vars. 返回命中的集合子命名空间')
eq(buildVarSuggestions('vars.checkout.', base), ['vars.checkout.tok'],
  '自定义集合前缀命中')

// ---- 3) 函数清单过滤：指令 / 带参展示名 / 文档占位名一律不收 ----
{
  const opts = {
    globalNames: [],
    varSets: [],
    functionNames: ['now', '$if', 'repeat(arr)', 'vars.global.x', 'path.x', 'x', 'a.b', 'a.b', 'zz'],
  }
  eq(buildVarSuggestions('', opts),
    ['vars.', 'request.', 'path', 'faker.', 'vars.global.', 'a.b', 'now', 'zz'],
    '非法函数名被过滤、重复名去重、函数按字典序')
  eq(buildVarSuggestions('path', opts), ['path'],
    '文档占位名 path.x 不被联想（只余命名空间 path）')
}

// ---- 4) 40 条上限仍然保留（此前函数太多把命名空间挤掉） ----
{
  const many = Array.from({ length: 50 }, (_, i) => `v${i}`)
  const got = buildVarSuggestions('vars.checkout.', {
    globalNames: [],
    varSets: [{ slug: 'checkout', variables: many }],
    functionNames: [],
  })
  eq(got.length, 40, '候选上限 40 条')
  eq(got[0], 'vars.checkout.v0', '截断保留靠前的候选')
  eq(got[39], 'vars.checkout.v39', '截断是尾部截断')
}

// ---- 5) insertSuggestion：替换片段、光标落在 } 之后、光标后的内容不动 ----
eq(insertSuggestion('a ${vars.gl', 11, 'vars.global.uid'),
  { text: 'a ${vars.global.uid}', caret: 20, reopenSuggest: false },
  '串尾片段被整体替换为 ${候选}')
eq(insertSuggestion('a ${vars.gl tail', 11, 'vars.global.uid'),
  { text: 'a ${vars.global.uid} tail', caret: 20, reopenSuggest: false },
  '光标之后的文本原样保留（不是只在串尾插入）')
eq(insertSuggestion('ab', 1, 'x'),
  { text: 'a${x}b', caret: 5, reopenSuggest: false },
  '没有可替换片段时按光标位置插入')
eq(insertSuggestion('${vars.gl', 9, 'vars.global.uid'),
  { text: '${vars.global.uid}', caret: 18, reopenSuggest: false },
  '整串就是一个片段')

// ---- 6) 中文变量名补全 ----
eq(typedTemplateFragment('${vars.global.阿萨'), 'vars.global.阿萨', '中文全局变量片段被识别')
eq(
  buildVarSuggestions('vars.global.阿', {
    globalNames: ['阿萨德阿萨德', '其他变量'],
    functionNames: [],
  }),
  ['vars.global.阿萨德阿萨德'],
  '中文全局变量前缀匹配',
)
eq(
  insertSuggestion('a ${vars.global.阿', 18, 'vars.global.阿萨德阿萨德'),
  { text: 'a ${vars.global.阿萨德阿萨德}', caret: 23, reopenSuggest: false },
  '中文变量名插入替换整段片段',
)

// ---- 7) 已有闭合花括号与选区重选：吞掉旧表达式及尾部 } ----
eq(
  insertSuggestion('${}', 2, 'vars.global.uid', 2),
  { text: '${vars.global.uid}', caret: 18, reopenSuggest: false },
  '${|} 补全自动吞掉相邻 } 不产生双花括号',
)
eq(
  insertSuggestion('${vars.global.old}', 2, 'vars.global.uid', 17),
  { text: '${vars.global.uid}', caret: 18, reopenSuggest: false },
  '选中 ${...} 内部旧变量重选 → 完整替换旧内容及尾部 }',
)
eq(
  insertSuggestion('${vars.global.old}', 2, 'vars.global.uid', 2),
  { text: '${vars.global.uid}', caret: 18, reopenSuggest: false },
  '光标在 ${|old} 开头重选 → 完整替换旧内容及尾部 }',
)
eq(
  insertSuggestion('${vars.global.old}', 7, 'vars.global.uid', 7),
  { text: '${vars.global.uid}', caret: 18, reopenSuggest: false },
  '光标在 ${vars.|global.old} 中间重选 → 完整替换旧内容及尾部 }',
)
eq(
  insertSuggestion('${vars.a} + ${vars.b}', 2, 'vars.global.uid', 8),
  { text: '${vars.global.uid} + ${vars.b}', caret: 18, reopenSuggest: false },
  '多占位符行修改第一个不影响第二个',
)
eq(
  insertSuggestion('${vars.gl ${other}', 9, 'vars.global.uid', 9),
  { text: '${vars.global.uid} ${other}', caret: 18, reopenSuggest: false },
  '遇下一处 ${ 立即停止，不吞掉后面占位符的 }',
)
eq(
  insertSuggestion('{"a": "${foo", "b": 1}', 12, 'vars.global.uid', 12),
  { text: '{"a": "${vars.global.uid}", "b": 1}', caret: 25, reopenSuggest: false },
  '未闭合 JSON 字符串不误吞外层 JSON 的 }',
)
eq(
  insertSuggestion('{\n  "id": "${"\n}', 13, 'vars.global.uid', 13),
  { text: '{\n  "id": "${vars.global.uid}"\n}', caret: 29, reopenSuggest: false },
  '多行 JSON 不跨行误吞外层 }',
)
eq(
  insertSuggestion('${fn("}")}', 2, 'vars.global.uid', 2),
  { text: '${vars.global.uid}', caret: 18, reopenSuggest: false },
  '双引号内 } 不提前截断占位符替换',
)
eq(
  insertSuggestion("${fn('}')}", 2, 'vars.global.uid', 2),
  { text: '${vars.global.uid}', caret: 18, reopenSuggest: false },
  '单引号内 } 不误作占位符闭合',
)

// ---- 8) 裸 $ 补全替换与 ${ 自动闭合 ----
eq(
  insertSuggestion('$', 1, 'vars.global.uid', 1),
  { text: '${vars.global.uid}', caret: 18, reopenSuggest: false },
  '单个 $ 补全升级为完整 ${...}',
)
eq(
  insertSuggestion('Bearer $tok', 11, 'vars.global.uid', 11),
  { text: 'Bearer ${vars.global.uid}', caret: 25, reopenSuggest: false },
  'Bearer $tok 补全替换为完整 ${...}',
)
eq(
  insertSuggestion('$old}', 4, 'vars.global.uid', 4),
  { text: '${vars.global.uid}}', caret: 18, reopenSuggest: false },
  '裸 $ 不吞后方无关 }',
)
eq(
  autoCloseTemplateBrace('$', '${', 2),
  { text: '${}', caret: 2 },
  '键入 { 紧跟 $ 时自动闭合为 ${|}',
)
eq(
  autoCloseTemplateBrace('${}', '${', 2),
  null,
  '退格删除不触发自动闭合',
)
eq(
  autoCloseTemplateBrace('', '${', 2),
  null,
  '多字符粘贴不触发自动闭合',
)
eq(
  autoCloseTemplateBrace('$}', '${}', 2),
  null,
  '光标后已有 } 不重复补齐',
)

// ---- 9) 结构化联想：空库 vars / vars. / request. / faker. / 大小写不敏感 / 脱敏 / 二级钻取 ----
{
  const emptyCtx = {
    globalVars: [],
    varSets: [{ slug: 'global', name: 'global', isBuiltin: true, variables: [] }],
    functions: [],
  }
  eq(
    buildVarSuggestionItems('vars', emptyCtx).map((i) => i.label),
    ['vars.', 'vars.global.'],
    '空变量项目输入 vars 仍给出命名空间候选',
  )
  eq(
    buildVarSuggestionItems('vars.', emptyCtx).map((i) => i.label),
    ['vars.global.'],
    '空变量项目输入 vars. 仍给出 global 子命名空间',
  )
  eq(
    buildVarSuggestionItems('vars.', {
      ...emptyCtx,
      includeEnvVars: true,
      envVars: [{ key: 'BASE_URL' }],
    }).map((i) => i.label),
    ['vars.global.'],
    'env 变量不会混入 vars.* 命名空间',
  )
  eq(
    buildVarSuggestionItems('env.', {
      ...emptyCtx,
      includeEnvVars: true,
      envVars: [{ key: 'BASE_URL' }],
    }).map((i) => i.label),
    ['env.BASE_URL'],
    '显式启用 includeEnvVars 时支持 env.* 候选',
  )
  eq(
    buildVarSuggestionItems('request.', emptyCtx).map((i) => i.label),
    REQUEST_CONTEXT_PROPS.map((p) => `request.${p.name}`),
    'request. 给出完整 9 个属性',
  )
  eq(
    buildVarSuggestionItems('request.HEA', emptyCtx).map((i) => i.label),
    ['request.headers'],
    'request. 支持大小写不敏感前缀匹配',
  )

  const richCtx = {
    globalVars: [
      { name: 'API_TOKEN', description: '明文绝不进候选', source: 'manual', isSecret: true },
      { name: 'my_user_id', description: '用户 ID', source: 'auto' },
      { name: 'user_id', description: null, source: 'manual' },
    ],
    varSets: [
      {
        slug: 'global',
        name: 'global',
        isBuiltin: true,
        variables: [
          { name: 'API_TOKEN', description: '明文绝不进候选', source: 'manual', isSecret: true },
          { name: 'my_user_id', description: '用户 ID', source: 'auto' },
          { name: 'user_id', description: null, source: 'manual' },
        ],
      },
      {
        slug: 'checkout',
        name: 'Checkout',
        isBuiltin: false,
        variables: [{ name: 'orderToken', description: '订单令牌' }],
      },
    ],
    functions: [
      { name: 'random_int', signature: 'random_int(min, max)', description: '随机整数', description_en: 'Random integer' },
      { name: 'uuid', signature: 'uuid()', description: '随机 UUID', description_en: 'Random UUID' },
      { name: 'faker.name', signature: 'faker.name()', description: '随机姓名' },
    ],
    locale: 'en-US',
  }

  const secretHit = buildVarSuggestionItems('vars.global.api_', richCtx)
  eq(secretHit.length, 1, 'vars.global. 大小写不敏感命中密钥变量')
  eq(secretHit[0].isSecret, true, '密钥变量保留 isSecret 标记')
  eq(secretHit[0].detail, undefined, '密钥变量清空 description/detail 防止泄露')
  eq(secretHit[0].detailKey, 'varInput.secretMasked', '密钥变量使用脱敏文案键')

  const scoreOrder = buildVarSuggestionItems('vars.global.user_id', richCtx).map((i) => i.label)
  eq(scoreOrder, ['vars.global.user_id', 'vars.global.my_user_id'], '精确匹配排在子串匹配之前')

  const autoHit = buildVarSuggestionItems('vars.global.my_user_id', richCtx)[0]
  eq(autoHit.detailKey, 'tplCompletion.globalFromWriteback', 'auto 来源映射写回文案键')

  eq(
    buildVarSuggestionItems('faker.', richCtx).map((i) => i.label),
    ['faker.name'],
    'faker. 仅列出 faker 方法',
  )
  eq(
    buildVarSuggestionItems('rand', richCtx)[0].detail,
    'Random integer',
    '英文 locale 使用 description_en',
  )

  const varsNs = buildVarSuggestionItems('vars', emptyCtx)[0]
  eq(
    insertSuggestion('${vars}', 6, varsNs, 6),
    { text: '${vars.}', caret: 7, reopenSuggest: true },
    '选中 vars. 保持 } 在右、光标停在点后并重开二级联想',
  )
  const globalNs = buildVarSuggestionItems('vars.', emptyCtx).find((i) => i.label === 'vars.global.')!
  eq(
    insertSuggestion('${vars.}', 7, globalNs, 7),
    { text: '${vars.global.}', caret: 14, reopenSuggest: true },
    '选中 vars.global. 保持 } 在右、光标停在点后并重开变量联想',
  )
  const randFn = buildVarSuggestionItems('random_int', richCtx)[0]
  eq(
    insertSuggestion('${rand}', 6, randFn, 6),
    { text: '${random_int(1, 100)}', caret: 13, selectEnd: 19, reopenSuggest: false },
    '必填带参函数补全填入默认参数并高亮参数选区',
  )
  const uuidFn = buildVarSuggestionItems('uuid', richCtx)[0]
  eq(
    insertSuggestion('${uu}', 4, uuidFn, 4),
    { text: '${uuid()}', caret: 9, reopenSuggest: false },
    '无参函数补全后光标落在 } 之后',
  )
  eq(
    buildVarSuggestionItems('vars.orderToken', richCtx).some((i) => i.label === 'vars.orderToken'),
    false,
    '服务端严禁生成扁平 vars.<name> 候选',
  )

  // Faker 层级收口、12 语种切换联想与 cn_only 过滤
  const fakerCtx = {
    globalVars: [],
    functions: [
      { name: 'faker.name', signature: 'faker.name()', cn_only: false, description: '姓名' },
      { name: 'faker.id_card_cn', signature: 'faker.id_card_cn()', cn_only: true, description: '身份证' },
      { name: 'faker.mobile', signature: 'faker.mobile(operator?)', cn_only: true, description: '手机号' },
    ],
  }
  eq(
    buildVarSuggestionItems('', fakerCtx).some((i) => i.label === 'faker.name'),
    false,
    '根级空 ${ 不再平铺 faker.* 方法',
  )
  const fakerPrefixItems = buildVarSuggestionItems('faker', fakerCtx).map((i) => i.label)
  eq(fakerPrefixItems.includes('faker.'), true, '${faker 包含 faker.')
  eq(fakerPrefixItems.includes('faker_ja.'), true, '${faker 包含 faker_ja.')
  eq(fakerPrefixItems.includes('faker_zh.'), true, '${faker 包含 faker_zh.')
  eq(
    buildVarSuggestionItems('faker_jp', fakerCtx)[0]?.label,
    'faker_ja.',
    '${faker_jp 通过别名命中 faker_ja.',
  )
  eq(
    buildVarSuggestionItems('faker.', fakerCtx).map((i) => i.label),
    ['faker.id_card_cn', 'faker.mobile', 'faker.name'],
    '${faker. 返回含 cn_only 在内的全部方法',
  )
  eq(
    buildVarSuggestionItems('faker_ja.', fakerCtx).map((i) => i.label),
    ['faker_ja.name'],
    '${faker_ja. 仅返回非 cn_only 方法且带 faker_ja. 前缀',
  )
  eq(
    buildVarSuggestionItems('faker_ja_jp.', fakerCtx).map((i) => i.label),
    ['faker_ja_jp.name'],
    '${faker_ja_jp. 完整语种前缀同样过滤 cn_only',
  )
  // 别名纠偏：faker_jp. / faker_cn. / faker_us. 自动纠偏到合法前缀并标 correctedFromAlias
  const jpAlias = buildVarSuggestionItems('faker_jp.', fakerCtx)
  eq(jpAlias.map((i) => i.label), ['faker_ja.name'], '${faker_jp. 纠偏到 faker_ja.name 且排除 cn_only')
  eq(jpAlias[0]?.correctedFromAlias, true, '${faker_jp. 标记 correctedFromAlias')
  const cnAlias = buildVarSuggestionItems('faker_cn.', fakerCtx)
  eq(
    cnAlias.map((i) => i.label),
    ['faker_zh.id_card_cn', 'faker_zh.mobile', 'faker_zh.name'],
    '${faker_cn. 纠偏到 faker_zh. 且保留 cn_only',
  )
  eq(
    buildVarSuggestionItems('faker_us.', fakerCtx).map((i) => i.label),
    ['faker_en_us.name'],
    '${faker_us. 纠偏到 faker_en_us. 且排除 cn_only',
  )
  const mobileItem = buildVarSuggestionItems('faker.mobile', fakerCtx)[0]
  eq(
    insertSuggestion('${faker.mob}', 11, mobileItem, 11),
    { text: '${faker.mobile()}', caret: 17, reopenSuggest: false },
    '全可选参数函数 faker.mobile(operator?) 补全后光标落在 } 之后',
  )

  // ---- 10) 场景能力矩阵收口 ----
  const sceneCtxBase = {
    globalVars: [{ name: 'secret' }],
    varSets: [
      { slug: 'global', name: 'global', isBuiltin: true, variables: [{ name: 'secret' }] },
      { slug: 'checkout', name: 'Checkout', isBuiltin: false, variables: [{ name: 'order_id' }] },
    ],
    functions: [
      { name: 'md5', signature: 'md5(str)', description: 'MD5' },
      { name: 'random_int', signature: 'random_int(min, max)', description: '随机整数' },
      { name: 'http_get', signature: 'http_get(url, opts?)', description: 'GET' },
      { name: 'faker.name', signature: 'faker.name()', description: '姓名' },
    ],
  }
  eq(
    buildVarSuggestionItems('request.', { ...sceneCtxBase, scene: 'outbound_request' }).length,
    0,
    'outbound_request 严禁联想 request.*',
  )
  eq(
    buildVarSuggestionItems('request.', { ...sceneCtxBase, scene: 'match_condition' }).length,
    9,
    'match_condition 保留 request.*（支持跨字段签名比对）',
  )
  eq(
    buildVarSuggestionItems('md', { ...sceneCtxBase, scene: 'match_condition' }).some((i) => i.label === 'md5'),
    true,
    'match_condition 保留确定性纯函数 md5',
  )
  eq(
    buildVarSuggestionItems('rand', { ...sceneCtxBase, scene: 'match_condition' }).some((i) => i.label === 'random_int'),
    false,
    'match_condition 屏蔽随机函数 random_int',
  )
  eq(
    buildVarSuggestionItems('faker.', { ...sceneCtxBase, scene: 'match_condition' }).length,
    0,
    'match_condition 屏蔽 faker.*',
  )
  eq(
    buildVarSuggestionItems('http_', { ...sceneCtxBase, scene: 'match_condition' }).length,
    0,
    'match_condition 屏蔽 http_*',
  )
  eq(
    buildVarSuggestionItems('request.', { ...sceneCtxBase, scene: 'bank_var' }).length,
    0,
    'bank_var 屏蔽 request.*',
  )
  eq(
    buildVarSuggestionItems('http_', { ...sceneCtxBase, scene: 'bank_var' }).length,
    0,
    'bank_var 屏蔽 http_*',
  )
  eq(
    buildVarSuggestionItems('request.', { ...sceneCtxBase, scene: 'api_step' }).length,
    9,
    'api_step 保留 request.*',
  )
  eq(
    buildVarSuggestionItems('http_', { ...sceneCtxBase, scene: 'api_step' }).length,
    0,
    'api_step 屏蔽 http_*',
  )
  eq(
    buildVarSuggestionItems('request.', { ...sceneCtxBase, scene: 'bank_step' }).length,
    0,
    'bank_step 屏蔽 request.*',
  )
  eq(
    buildVarSuggestionItems('md', { ...sceneCtxBase, scene: 'assertion' }).some((i) => i.label === 'md5'),
    true,
    'assertion 保留确定性纯函数 md5',
  )
  eq(
    buildVarSuggestionItems('rand', { ...sceneCtxBase, scene: 'assertion' }).length,
    0,
    'assertion 屏蔽随机函数 random_int',
  )
}

// ---- 10) Vue 3 SFC 默认值守卫：可选 boolean prop 必须用 withDefaults 显式默认 true ----
{
  const here = dirname(fileURLToPath(import.meta.url))
  const sfcFiles = [
    '../src/components/workbench/VarInput.vue',
    '../src/components/workbench/VarTextArea.vue',
  ]
  for (const rel of sfcFiles) {
    const src = readFileSync(join(here, rel), 'utf-8')
    const hasWithDefaults = /withDefaults\(\s*defineProps<[\s\S]*?>\(\)\s*,\s*\{[\s\S]*?\btemplateSuggest\s*:\s*true\b[\s\S]*?\}\s*\)/.test(src)
    eq(hasWithDefaults, true, `${rel} 源码显式声明 withDefaults(defineProps, { templateSuggest: true })`)
    const { descriptor, errors } = parse(src, { filename: rel })
    eq(errors.length, 0, `${rel} SFC parse 无错误`)
    const compiled = compileScript(descriptor, { id: rel })
    const propDefaultTrue = /templateSuggest:\s*\{\s*type:\s*Boolean,\s*required:\s*false,\s*default:\s*true\s*\}/.test(
      compiled.content,
    )
    eq(propDefaultTrue, true, `${rel} 编译产物中 templateSuggest 默认值为 true（防 Vue 3 强转 false）`)
  }
}

// ---- 11) 联想弹窗主题 token 与 WCAG AA (≥4.5:1) 对比度守卫 ----
{
  const here = dirname(fileURLToPath(import.meta.url))
  const popupSrc = readFileSync(join(here, '../src/components/workbench/VarSuggestPopup.vue'), 'utf-8')
  for (const hex of ['#7dd3fc', '#c4b5fd', '#93c5fd', '#86efac', '#fcd34d', '#cbd5e1']) {
    eq(popupSrc.toLowerCase().includes(hex), false, `VarSuggestPopup.vue 不含硬编码色值 ${hex}`)
  }

  const themeCss = readFileSync(join(here, '../src/styles/theme.css'), 'utf-8')
  const darkCss = readFileSync(join(here, '../src/styles/dark.css'), 'utf-8')
  const lightBlock = themeCss.slice(0, themeCss.indexOf(':root[data-theme="dark"]'))
  const darkBlock = darkCss.slice(darkCss.indexOf(':root[data-theme="dark"]'))

  const parseVars = (block: string): Map<string, string> => {
    const out = new Map<string, string>()
    for (const m of block.matchAll(/(--mp-suggest-[\w-]+)\s*:\s*([^;]+);/g)) {
      out.set(m[1], m[2].trim())
    }
    return out
  }
  const lightVars = parseVars(lightBlock)
  const darkVars = parseVars(darkBlock)

  const kinds = ['env', 'global', 'interface', 'context', 'faker', 'function', 'preset'] as const
  const requiredTokens = [
    '--mp-suggest-bg',
    '--mp-suggest-border',
    '--mp-suggest-shadow',
    '--mp-suggest-hover-bg',
    '--mp-suggest-footer-bg',
    ...kinds.flatMap((k) => [`--mp-suggest-badge-${k}-bg`, `--mp-suggest-badge-${k}-fg`]),
  ]
  for (const tok of requiredTokens) {
    eq(lightVars.has(tok), true, `theme.css 浅色定义 ${tok}`)
    eq(darkVars.has(tok), true, `dark.css 深色定义 ${tok}`)
  }

  type RGB = [number, number, number]
  const parseHex = (raw: string): RGB => {
    const m = raw.trim().match(/^#([0-9a-f]{6})$/i)
    if (!m) throw new Error(`Expected 6-digit hex color, got: ${raw}`)
    return [0, 2, 4].map((i) => parseInt(m[1].slice(i, i + 2), 16)) as RGB
  }
  const compositeOver = (raw: string, base: RGB): RGB => {
    const trimmed = raw.trim()
    if (trimmed.startsWith('#')) return parseHex(trimmed)
    const m = trimmed.match(/^rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*(?:,\s*([0-9.]+)\s*)?\)$/i)
    if (!m) throw new Error(`Expected hex or rgba color, got: ${raw}`)
    const r = Number(m[1])
    const g = Number(m[2])
    const b = Number(m[3])
    const a = m[4] === undefined ? 1 : Number(m[4])
    return [
      Math.round(r * a + base[0] * (1 - a)),
      Math.round(g * a + base[1] * (1 - a)),
      Math.round(b * a + base[2] * (1 - a)),
    ]
  }
  const lum = (rgb: RGB): number => {
    const lin = (c: number) => {
      const v = c / 255
      return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4
    }
    return 0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])
  }
  const contrast = (a: RGB, b: RGB): number => {
    const [hi, lo] = [lum(a), lum(b)].sort((x, y) => y - x)
    return (hi + 0.05) / (lo + 0.05)
  }

  const lightSurface = parseHex(lightVars.get('--mp-suggest-bg')!)
  const darkSurface = parseHex(darkVars.get('--mp-suggest-bg')!)
  for (const kind of kinds) {
    const lFg = parseHex(lightVars.get(`--mp-suggest-badge-${kind}-fg`)!)
    const lBg = compositeOver(lightVars.get(`--mp-suggest-badge-${kind}-bg`)!, lightSurface)
    const lRatio = contrast(lFg, lBg)
    eq(lRatio >= 4.5, true, `浅色 badge ${kind} 对比度 ${lRatio.toFixed(2)}:1 ≥ 4.5`)

    const dFg = parseHex(darkVars.get(`--mp-suggest-badge-${kind}-fg`)!)
    const dBg = compositeOver(darkVars.get(`--mp-suggest-badge-${kind}-bg`)!, darkSurface)
    const dRatio = contrast(dFg, dBg)
    eq(dRatio >= 4.5, true, `深色 badge ${kind} 对比度 ${dRatio.toFixed(2)}:1 ≥ 4.5`)
  }
}

// ---- 12) 详情浮卡定位与 VarSuggestPopup 结构守卫 ----
{
  // 1) 宽视口优先放弹窗右侧
  const rightPlaced = placeSuggestDetailCard(
    { left: 100, top: 120, width: 320, height: 268 },
    { width: 288, height: 140 },
    { width: 1280, height: 720 },
  )
  eq(rightPlaced.placement, 'right', '宽视口下详情卡优先置于弹窗右侧')
  eq(rightPlaced.left, 426, '右侧定位 left = popup.left + popup.width + 6')
  eq(rightPlaced.top, 120, '纵坐标充足时与弹窗顶部对齐')

  // 2) 弹窗贴右边缘时自动翻转到左侧
  const leftPlaced = placeSuggestDetailCard(
    { left: 900, top: 120, width: 320, height: 268 },
    { width: 288, height: 140 },
    { width: 1280, height: 720 },
  )
  eq(leftPlaced.placement, 'left', '弹窗贴右边缘时自动翻转到左侧')
  eq(leftPlaced.left, 606, '左侧定位 left = popup.left - 6 - width')

  // 3) 极窄视口左右都放不下时回落下方/上方且不越界
  const narrowPlaced = placeSuggestDetailCard(
    { left: 40, top: 40, width: 320, height: 200 },
    { width: 288, height: 140 },
    { width: 420, height: 640 },
  )
  eq(narrowPlaced.placement, 'bottom', '极窄视口左右放不下时回落下方')
  eq(narrowPlaced.left >= 8 && narrowPlaced.left + narrowPlaced.width <= 420 - 8, true, '窄视口下方定位不越界')

  const narrowFlipTop = placeSuggestDetailCard(
    { left: 40, top: 360, width: 320, height: 220 },
    { width: 288, height: 140 },
    { width: 420, height: 600 },
  )
  eq(narrowFlipTop.placement, 'top', '极窄视口下方也放不下时翻转上方')
  eq(narrowFlipTop.left >= 8 && narrowFlipTop.left + narrowFlipTop.width <= 420 - 8, true, '窄视口上方定位不越界')

  // 4) 弹窗贴底时纵坐标夹紧在视口内
  const clampedBottom = placeSuggestDetailCard(
    { left: 100, top: 620, width: 320, height: 200 },
    { width: 288, height: 140 },
    { width: 1280, height: 720 },
  )
  eq(clampedBottom.top >= 8 && clampedBottom.top + 140 <= 720 - 8, true, '贴底时纵坐标夹紧在视口内')
  eq(clampedBottom.top, 572, '贴底时 top = viewport.height - card.height - 8')

  // 5) SFC 解析与防失焦/结构守卫
  const here = dirname(fileURLToPath(import.meta.url))
  const popupPath = join(here, '../src/components/workbench/VarSuggestPopup.vue')
  const popupSrc = readFileSync(popupPath, 'utf-8')
  const { errors } = parse(popupSrc, { filename: 'VarSuggestPopup.vue' })
  eq(errors.length, 0, 'VarSuggestPopup.vue SFC parse 无错误')
  eq(popupSrc.includes('var-suggest-detail-card'), true, '包含详情浮卡 .var-suggest-detail-card')
  eq(popupSrc.includes('var-suggest-info-btn'), true, '包含行内详情按钮 .var-suggest-info-btn')
  eq(popupSrc.includes('var-suggest-footer-toggle'), true, '包含底部详情切换按钮 .var-suggest-footer-toggle')
  eq(popupSrc.includes('@mousedown.stop.prevent'), true, '详情按钮包含 @mousedown.stop.prevent 防失焦与防误选')
  eq(popupSrc.includes('<button\n          v-for="(item, idx) in items"'), false, '候选项不再使用 button 嵌套 button')
  eq(/role="option"[\s\S]*?<button[^>]*class="var-suggest-info-btn"/.test(popupSrc), true, '行容器改为 div[role=option] 包裹 info 按钮')
}

console.log(`\n${pass + fails} 条断言：${pass} 通过, ${fails} 失败`)
if (fails > 0) process.exit(1)
