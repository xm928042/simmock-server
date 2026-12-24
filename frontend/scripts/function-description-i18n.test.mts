/**
 * 函数说明「中英双列」的前端守卫（用户截图 #15：补全弹窗整段中文）。
 *
 * 后端那一半由 `backend/tests/test_function_description_en.py` 守着（408 条
 * 每条都带非空 `description_en`）。本文件守**前端取对了**：
 *
 *   1. 取法判据：`locale === 'en' && 英文非空` 才用英文，否则回落中文。
 *      空串/空白串都算「没提供」—— 空串渲染成一片空白，比中文更像 bug。
 *   2. 三个消费点都走同一入口 `utils/fnText.ts`（补全 documentation、
 *      函数库说明行、变量输入补全头）。任何一处改回直读 `.description`
 *      都会让英文界面在那处退回中文 —— 这正是截图里的形态。
 *   3. 真语料形状：方法条目（整段英文）与语言条目（保留 self-name「日本語」）
 *      两种都要正确。
 *
 * 为什么读源码而不是渲染组件：`tplCompletionProvider.ts` 在 monaco 之外没有
 * 可渲染的宿主，`VarInput.vue` 需要 element-plus 运行时 —— 三条接线都是
 * 「这一行必须长这样」的形状，源码断言比搭两套宿主更直接，也更能定位。
 *
 * 跑法（`.mts` 无测试运行器，见 scripts/README.md）：
 *   cd frontend && node --experimental-strip-types \
 *     --import ./scripts/register-guard-hook.mjs \
 *     scripts/function-description-i18n.test.mts
 * 预期末行「全部通过（function-description-i18n：N 条断言）」，退出码 0。
 */
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

import { i18n } from '../src/locales/index.ts'
import { fnDescriptionOf, fnNameOf, fnSignatureOf, localizedText } from '../src/utils/fnText.ts'
import { computeTemplateSuggestions } from '../src/utils/templateSuggestEngine.ts'

const HERE = dirname(fileURLToPath(import.meta.url))
const SRC = join(HERE, '..', 'src')
const readSrc = (rel: string) => readFileSync(join(SRC, rel), 'utf-8')

let pass = 0
let fails = 0
function eq(actual: unknown, expected: unknown, label: string): void {
  if (actual === expected) { pass += 1; console.log(`✓ ${label}`) }
  else {
    fails += 1
    console.error(`✗ ${label}\n    实际 ${JSON.stringify(actual)}\n    期望 ${JSON.stringify(expected)}`)
  }
}
function yes(cond: boolean, label: string, detail = ''): void {
  if (cond) { pass += 1; console.log(`✓ ${label}`) }
  else { fails += 1; console.error(`✗ ${label}${detail ? `\n    ${detail}` : ''}`) }
}

const setLocale = (v: 'zh-CN' | 'en') => { i18n.global.locale.value = v }
/* 语料照抄后端真实形状（`faker_doc.faker_method_entries()` 的一条）。 */
const METHOD = {
  description: '美国银行账号。',
  description_en: 'A US bank account number.',
}
/* 语言条目：英文里**保留该语言的自称**（「日本語」不该被翻译掉）。 */
const LOCALE_ENTRY = {
  description: '日语（自称 日本語，locale `ja_JP`）。',
  description_en: 'Japanese (native 日本語, locale `ja_JP`).',
}
const cjk = /[㐀-䶿一-鿿豈-﫿]/

/* ===========================================================================
 * 1) 取法判据
 * ========================================================================= */
setLocale('zh-CN')
eq(localizedText('中文', 'English'), '中文', '1.1 zh-CN：有英文也取中文（中文是默认口径）')
eq(localizedText('中文'), '中文', '1.2 zh-CN：没有英文取中文')
setLocale('en')
eq(localizedText('中文', 'English'), 'English', '1.3 en：有英文取英文')
eq(localizedText('中文'), '中文', '1.4 en + 英文缺失 → 回落中文（不是空白）')
eq(localizedText('中文', ''), '中文', '★1.5 en + 英文是空串 → 回落中文（空串＝没提供）')
eq(localizedText('中文', '   '), '中文', '★1.6 en + 英文只有空白 → 回落中文（渲染出空白比中文更像 bug）')

/* ===========================================================================
 * 2) fnDescriptionOf：同一条判据套到说明上
 * ========================================================================= */
eq(fnDescriptionOf(METHOD), 'A US bank account number.', '2.1 en：函数说明取英文')
eq(fnDescriptionOf(LOCALE_ENTRY), 'Japanese (native 日本語, locale `ja_JP`).',
   '2.2 en：语言条目的自称原样保留（不是把「日本語」翻成 Japanese）')
yes(cjk.test(fnDescriptionOf(LOCALE_ENTRY)), '2.3 前提：上述语料里确实有汉字（否则 2.2 测不到东西）')
/* 缺字段 / 旧后端：`description_en` 不存在时不能渲染成 undefined。 */
eq(fnDescriptionOf({ description: '仅中文' }), '仅中文', '2.4 en + 字段不存在 → 回落中文')
eq(fnDescriptionOf({ description: '仅中文', description_en: '' }), '仅中文',
   '★2.5 en + 字段是空串 → 回落中文')
setLocale('zh-CN')
eq(fnDescriptionOf(METHOD), '美国银行账号。', '2.6 zh-CN：函数说明取中文')

/* ===========================================================================
 * 3) 三个消费点都走同一入口（源码接线）
 * ========================================================================= */
const fnLib = readSrc('components/workbench/FunctionLibrary.vue')
const provider = readSrc('utils/tplCompletionProvider.ts')
const engine = readSrc('utils/templateSuggestEngine.ts')
const varInput = readSrc('components/workbench/VarInput.vue')

yes(fnLib.includes("renderInlineMarkdown(fnDescriptionOf(fn))"),
    '★3.1 函数库说明行走 fnDescriptionOf（截图里的面板）')
yes(!/renderInlineMarkdown\(\s*fn\.description\s*\)/.test(fnLib),
    '3.2 反面：没有直读 `fn.description` 的残留（改回一处就退回中文）')
yes(provider.includes('documentation: doc') && provider.includes('formatDocumentation(item)')
    && provider.includes('locale: activeLocale()')
    && engine.includes('detail: localizedDoc(fn, locale)')
    && engine.includes('fn.description_en && fn.description_en.trim()'),
    '★3.3 编辑器补全的 documentation 经统一引擎 localizedDoc 产出并由 provider 渲染（截图里的弹窗）')
yes(!/documentation:\s*\{\s*value:\s*f\.description\b/.test(provider),
    '3.4 反面：补全 documentation 没有直读 `f.description`')
yes(varInput.includes('fnDescriptionOf(meta)'), '3.5 变量输入的补全头走 fnDescriptionOf')
yes(!/head\.push\(\{\s*value:\s*meta\.description\s*\}\)/.test(varInput),
    '3.6 反面：补全头没有直读 `meta.description`')

/* 类型契约：字段没声明时 TS 会在调用处报不认识，接线就断了。 */
const apiTypes = readSrc('api/template.ts')
yes(/description_en\?: string/.test(apiTypes), '3.7 FunctionMeta 声明了可选 description_en')
yes(/label_en\?: string/.test(apiTypes), '3.8 分类声明了可选 label_en（tab 标签同一条回落规则）')

/* 搜索要同时匹配中英：英文界面下输入英文关键词必须能过滤（FunctionLibrary）。 */
yes(fnLib.includes('description_en') && /includes\(kw\)/.test(fnLib),
    '3.9 函数库搜索同时匹配英文说明（英文界面下搜英文能命中）')

/* ===========================================================================
 * 4) 自证：判据不是恒真
 * ========================================================================= */
setLocale('en')
yes(localizedText('中文', 'English') !== localizedText('中文'),
    '★4.1 en 下两分支结果不同（否则 1.x 那组都在空跑）')
setLocale('en')
eq(fnDescriptionOf({ description: 'A', description_en: 'B' }), 'B', '4.2 en 下只有英文分支可达')
setLocale('zh-CN')
eq(fnDescriptionOf({ description: 'A', description_en: 'B' }), 'A', '★4.3 zh-CN 下只有中文分支可达')

/* ===========================================================================
 * 5) 名称 / 签名同样是渲染字段（2026-10-30 截图 #18：英文界面卡片标题夹中文）
 * ========================================================================= */
/* 指令类条目的真实形状（`manual.py` 的 `$set`）：名称是 ASCII，签名带中文占位符。 */
const DIRECTIVE = {
  name: '$set',
  signature: '"$set": {"变量名": "表达式"}',
  name_en: '$set',
  signature_en: '"$set": {"<var name>": "expression"}',
}
/* context 条目：名称与签名**都**含中文。 */
const CONTEXT = {
  name: 'vars.<自定义>.x',
  signature: 'vars.<命名空间>.<name>',
  name_en: 'vars.<custom>.x',
  signature_en: 'vars.<namespace>.<name>',
}

setLocale('en')
eq(fnNameOf(CONTEXT), 'vars.<custom>.x', '5.1 en：名称取英文')
eq(fnSignatureOf(CONTEXT), 'vars.<namespace>.<name>', '5.2 en：签名取英文')
yes(!cjk.test(fnNameOf(CONTEXT)) && !cjk.test(fnSignatureOf(CONTEXT)),
    '5.3 英文名称/签名里没有汉字（截图里的形态）')
eq(fnSignatureOf(DIRECTIVE), '"$set": {"<var name>": "expression"}', '5.4 en：指令签名取英文')
setLocale('zh-CN')
eq(fnNameOf(CONTEXT), 'vars.<自定义>.x', '5.5 zh-CN：名称取中文')
eq(fnSignatureOf(CONTEXT), 'vars.<命名空间>.<name>', '5.6 zh-CN：签名取中文')
setLocale('en')
eq(fnNameOf({ name: '仅中文' }), '仅中文', '5.7 en + 没有英文名称 → 回落中文（不是 undefined）')
eq(fnSignatureOf({ signature: '中文' }), '中文', '5.8 en + 没有英文签名 → 回落中文')
eq(fnSignatureOf({ signature: '中文', signature_en: '   ' }), '中文',
   '★5.9 en + 英文签名只有空白 → 回落中文（与 description 同一条判据）')

/* 接线：三处消费点都必须走取法入口，且 `:key` 仍用原始 name（键要稳定）。 */
yes(fnLib.includes('{{ fnNameOf(fn) }}'), '★5.10 函数库卡片标题走 fnNameOf')
yes(fnLib.includes('{{ fnSignatureOf(fn) }}'), '★5.11 函数库签名行走 fnSignatureOf')
yes(fnLib.includes(':key="fn.name"'), '5.12 反面：`v-for` 的 key 仍是原始 name（不能用翻译后的名字当键）')
yes(!/\{\{\s*fn\.signature\s*\}\}/.test(fnLib), '5.13 反面：模板里没有直读 `fn.signature` 的残留')
yes(varInput.includes('fnNameOf(meta)') && varInput.includes('fnSignatureOf(meta)'),
    '★5.14 变量输入补全头走 fnNameOf / fnSignatureOf')
yes(!/'\+\s*meta\.signature\s*\+'/.test(varInput), '5.15 反面：补全头没有直读 `meta.signature`')
yes(provider.includes('detail: formatDetail(item)')
    && provider.includes('return item.signature')
    && engine.includes('signature: sig')
    && engine.includes('fnDisplaySignature(fn, locale)'),
    '★5.16 补全的 detail 经统一引擎 fnDisplaySignature 产出并由 provider 渲染')
yes(/name_en\?: string/.test(apiTypes) && /signature_en\?: string/.test(apiTypes),
    '5.17 FunctionMeta 声明了可选 name_en / signature_en')
yes(fnLib.includes('name_en') && fnLib.includes('signature_en'),
    '5.18 搜索同时匹配英文名称/签名（英文界面下搜 escape 能命中 `$${ 转义`）')

/* 自证：判据不是恒真 */
yes(fnNameOf(CONTEXT) !== 'vars.<自定义>.x', '★5.19 en 下名称两分支结果不同（否则 5.x 在空跑）')
setLocale('zh-CN')
yes(fnNameOf(CONTEXT) !== 'vars.<custom>.x', '★5.20 zh-CN 下名称两分支结果不同')

/* ---- 2026-10-30 审计 P1-1 / P2-1：补全 hover 与列表 label ----
   ⚠️ 原来的 3.3/3.4 只盯 `documentation`（补全详情），hover 面板是**另一条**
   渲染路径（`contents` 数组），一直直读中文；补全 label 同理。用户截图问的
   就是"注释"，所以这两处不覆盖等于没闭环。 */
yes(
  provider.includes('fnNameOf(fn)') && provider.includes('fnSignatureOf(fn)') && provider.includes('fnDescriptionOf(fn)'),
  '★5.21 补全 hover 的名称/签名/说明都走 fnText',
)
yes(!/value:\s*fn\.description\b/.test(provider), '5.22 反面：hover 没有直读 `fn.description`')
yes(!/value:\s*fn\.signature\b/.test(provider), '5.23 反面：hover 没有直读 `fn.signature`')
yes(provider.includes('label: item.label')
    && engine.includes('label: displayName')
    && engine.includes('fnDisplayName(fn, locale)'),
    '★5.24 补全列表 label 经统一引擎 fnDisplayName 产出')
// 统一引擎下：insertText / monacoInsertText 由 buildCallParts(fn.name.trim(), ...) 产出，
// 永远插原始函数名（绝不插翻译后的 name_en），同时在运行时断言中英双态与占位过滤。
yes(engine.includes('buildCallParts(fn.name.trim(), fn.signature || sig, defaultArgs, isBareDollar)')
    && !engine.includes('buildCallParts(displayName'),
    '5.25 ★insertText 仍用原始 `fn.name.trim()`（引擎只认原始名，翻译后的名字插不进去）')
yes(!provider.includes('`${fnNameOf(f)}($0)`') && !engine.includes('`${displayName}($0)`'),
    '5.26 反面：insertText 绝不插翻译后的函数名')
yes(engine.includes('INSERTABLE_FN_RE.test(exprName)')
    && engine.includes('VALID_FN_NAME_RE.test(fn.name) && !DOC_PLACEHOLDER_RE.test(fn.name)'),
    '5.27 ★展示型条目（`${repeat(n)}` / `faker("xx_XX")`）在统一引擎中被过滤或禁止补成 `...($0)`')

const DEMO_FN = {
  name: 'demo_fn',
  name_en: 'demo_fn_en',
  signature: 'demo_fn(甲)',
  signature_en: 'demo_fn(a)',
  description: '中文说明',
  description_en: 'English description',
}
const BLANK_EN_FN = {
  name: 'blank_en_fn',
  name_en: '   ',
  signature: 'blank_en_fn()',
  signature_en: '   ',
  description: '仅中文',
  description_en: '   ',
}
const PLACEHOLDER_FNS = [
  DEMO_FN,
  BLANK_EN_FN,
  { name: '${repeat(n)}', signature: '${repeat(n)}', description: 'repeat', description_en: 'repeat' },
  { name: 'faker("xx_XX")', signature: 'faker("xx_XX")', description: 'faker', description_en: 'faker' },
  { name: 'vars.<自定义>.x', name_en: 'vars.<custom>.x', signature: 'vars.<自定义>.x', signature_en: 'vars.<custom>.x', description: 'ctx', description_en: 'ctx' },
  { name: 'foo..bar', signature: 'foo..bar()', description: 'non-insertable', description_en: 'non-insertable' },
]
const enRes = computeTemplateSuggestions({
  beforeCaret: '${',
  globalVars: [],
  interfaceVars: [],
  functions: PLACEHOLDER_FNS,
  locale: 'en',
  isMonaco: true,
})
const zhRes = computeTemplateSuggestions({
  beforeCaret: '${',
  globalVars: [],
  interfaceVars: [],
  functions: PLACEHOLDER_FNS,
  locale: 'zh-CN',
  isMonaco: true,
})
const enDemo = enRes.items.find((it) => it.id === 'fn:demo_fn')
const zhDemo = zhRes.items.find((it) => it.id === 'fn:demo_fn')
const enBlank = enRes.items.find((it) => it.id === 'fn:blank_en_fn')
const enBadDotted = enRes.items.find((it) => it.id === 'fn:foo..bar')
eq(enDemo?.label, 'demo_fn_en', '5.28a en 运行时：label 取 name_en')
eq(enDemo?.signature, 'demo_fn(a)', '5.28b en 运行时：signature 取 signature_en')
eq(enDemo?.detail, 'English description', '5.28c en 运行时：detail 取 description_en')
eq(enDemo?.insertText, 'demo_fn()', '5.28d en 运行时：insertText 仍插原始 name')
eq(enDemo?.monacoInsertText, 'demo_fn($0)', '5.28e en 运行时：monacoInsertText 仍插原始 name($0)')
eq(zhDemo?.label, 'demo_fn', '5.28f zh-CN 运行时：label 回落中文/原始 name')
eq(zhDemo?.signature, 'demo_fn(甲)', '5.28g zh-CN 运行时：signature 取中文')
eq(zhDemo?.detail, '中文说明', '5.28h zh-CN 运行时：detail 取中文')
eq(enBlank?.label, 'blank_en_fn', '5.28i en 运行时：空白 name_en 回落原始 name')
eq(enBlank?.signature, 'blank_en_fn()', '5.28j en 运行时：空白 signature_en 回落中文')
eq(enBlank?.detail, '仅中文', '5.28k en 运行时：空白 description_en 回落中文')
yes(!enRes.items.some((it) => it.label === 'vars.<自定义>.x' || it.insertText.includes('<自定义>') || it.insertText.includes('repeat(n)') || it.insertText.includes('faker("xx_XX")')),
    '5.28l 展示型占位条目在统一引擎补全列表中被过滤，英文界面绝不插入中文占位')
eq(enBadDotted?.insertText, 'foo..bar', '5.28m 非法插值形态不会被补成 ...($0)')
eq(enBadDotted?.monacoIsSnippet, false, '5.28n 非法插值形态不走 snippet 模式')

if (fails > 0) {
  console.error(`\n有 ${fails} 条失败`)
  process.exit(1)
}
console.log(`\n全部通过（function-description-i18n：${pass} 条断言）`)
