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
import {
  autoCloseTemplateBrace,
  typedTemplateFragment,
  buildVarSuggestions,
  insertSuggestion,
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
  interfaceNames: ['tok'],
  functionNames: ['now'],
}
eq(buildVarSuggestions('vars.gl', base), ['vars.global.uid'], '按已打片段过滤')
eq(buildVarSuggestions('nope', base), [], '没有候选以该片段开头 → 空数组')
eq(buildVarSuggestions('', base),
  ['request', 'path', 'faker', 'vars.interface.tok', 'vars.global.uid', 'now'],
  '空片段（刚打出 ${）→ 全部候选，顺序：命名空间 → 接口变量 → 全局变量 → 函数')
eq(buildVarSuggestions('vars.', base),
  ['vars.interface.tok', 'vars.global.uid'],
  '只留片段前缀命中的变量')
eq(buildVarSuggestions('vars.interface.', base), ['vars.interface.tok'],
  '接口级前缀命中')

// ---- 3) 函数清单过滤：指令 / 带参展示名 / 文档占位名一律不收 ----
{
  const opts = {
    globalNames: [],
    interfaceNames: [],
    functionNames: ['now', '$if', 'repeat(arr)', 'vars.global.x', 'path.x', 'x', 'a.b', 'a.b', 'zz'],
  }
  eq(buildVarSuggestions('', opts), ['request', 'path', 'faker', 'a.b', 'now', 'zz'],
    '非法函数名被过滤、重复名去重、函数按字典序')
  eq(buildVarSuggestions('path', opts), ['path'],
    '文档占位名 path.x 不被联想（只余命名空间 path）')
}

// ---- 4) 40 条上限仍然保留（此前函数太多把命名空间挤掉） ----
{
  const many = Array.from({ length: 50 }, (_, i) => `v${i}`)
  const got = buildVarSuggestions('vars.interface.', {
    globalNames: [],
    interfaceNames: many,
    functionNames: [],
  })
  eq(got.length, 40, '候选上限 40 条')
  eq(got[0], 'vars.interface.v0', '截断保留靠前的候选')
  eq(got[39], 'vars.interface.v39', '截断是尾部截断')
}

// ---- 5) insertSuggestion：替换片段、光标落在 } 之后、光标后的内容不动 ----
eq(insertSuggestion('a ${vars.gl', 11, 'vars.global.uid'),
  { text: 'a ${vars.global.uid}', caret: 20 },
  '串尾片段被整体替换为 ${候选}')
eq(insertSuggestion('a ${vars.gl tail', 11, 'vars.global.uid'),
  { text: 'a ${vars.global.uid} tail', caret: 20 },
  '光标之后的文本原样保留（不是只在串尾插入）')
eq(insertSuggestion('ab', 1, 'x'),
  { text: 'a${x}b', caret: 5 },
  '没有可替换片段时按光标位置插入')
eq(insertSuggestion('${vars.gl', 9, 'vars.global.uid'),
  { text: '${vars.global.uid}', caret: 18 },
  '整串就是一个片段')

// ---- 6) 中文变量名补全 ----
eq(typedTemplateFragment('${vars.global.阿萨'), 'vars.global.阿萨', '中文全局变量片段被识别')
eq(
  buildVarSuggestions('vars.global.阿', {
    globalNames: ['阿萨德阿萨德', '其他变量'],
    interfaceNames: [],
    functionNames: [],
  }),
  ['vars.global.阿萨德阿萨德'],
  '中文全局变量前缀匹配',
)
eq(
  insertSuggestion('a ${vars.global.阿', 18, 'vars.global.阿萨德阿萨德'),
  { text: 'a ${vars.global.阿萨德阿萨德}', caret: 23 },
  '中文变量名插入替换整段片段',
)

// ---- 7) 已有闭合花括号与选区重选：吞掉旧表达式及尾部 } ----
eq(
  insertSuggestion('${}', 2, 'vars.global.uid', 2),
  { text: '${vars.global.uid}', caret: 18 },
  '${|} 补全自动吞掉相邻 } 不产生双花括号',
)
eq(
  insertSuggestion('${vars.global.old}', 2, 'vars.global.uid', 17),
  { text: '${vars.global.uid}', caret: 18 },
  '选中 ${...} 内部旧变量重选 → 完整替换旧内容及尾部 }',
)
eq(
  insertSuggestion('${vars.global.old}', 2, 'vars.global.uid', 2),
  { text: '${vars.global.uid}', caret: 18 },
  '光标在 ${|old} 开头重选 → 完整替换旧内容及尾部 }',
)
eq(
  insertSuggestion('${vars.global.old}', 7, 'vars.global.uid', 7),
  { text: '${vars.global.uid}', caret: 18 },
  '光标在 ${vars.|global.old} 中间重选 → 完整替换旧内容及尾部 }',
)
eq(
  insertSuggestion('${vars.a} + ${vars.b}', 2, 'vars.global.uid', 8),
  { text: '${vars.global.uid} + ${vars.b}', caret: 18 },
  '多占位符行修改第一个不影响第二个',
)
eq(
  insertSuggestion('${vars.gl ${other}', 9, 'vars.global.uid', 9),
  { text: '${vars.global.uid} ${other}', caret: 18 },
  '遇下一处 ${ 立即停止，不吞掉后面占位符的 }',
)
eq(
  insertSuggestion('{"a": "${foo", "b": 1}', 12, 'vars.global.uid', 12),
  { text: '{"a": "${vars.global.uid}", "b": 1}', caret: 25 },
  '未闭合 JSON 字符串不误吞外层 JSON 的 }',
)
eq(
  insertSuggestion('{\n  "id": "${"\n}', 13, 'vars.global.uid', 13),
  { text: '{\n  "id": "${vars.global.uid}"\n}', caret: 29 },
  '多行 JSON 不跨行误吞外层 }',
)

// ---- 8) 裸 $ 补全替换与 ${ 自动闭合 ----
eq(
  insertSuggestion('$', 1, 'vars.global.uid', 1),
  { text: '${vars.global.uid}', caret: 18 },
  '单个 $ 补全升级为完整 ${...}',
)
eq(
  insertSuggestion('Bearer $tok', 11, 'vars.global.uid', 11),
  { text: 'Bearer ${vars.global.uid}', caret: 25 },
  'Bearer $tok 补全替换为完整 ${...}',
)
eq(
  insertSuggestion('$old}', 4, 'vars.global.uid', 4),
  { text: '${vars.global.uid}}', caret: 18 },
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

console.log(`\n${pass + fails} 条断言：${pass} 通过, ${fails} 失败`)
if (fails > 0) process.exit(1)
