/**
 * 项目设置 Faker 语言下拉的 i18n / 回显守卫。
 *
 * ## 2026-11-08 用户截图
 * 界面语言是 English（Personal center → Preferences → Language: English），
 * 项目设置 → Advanced 的 Faker 下拉仍显示「简体中文 / 德语 / 日语」；
 * 且首屏折叠态显示 `ja_JP ja_JP`（同一个编码渲染两遍）。
 *
 * ## 根因（两条独立缺陷）
 * 1. 前端只读后端返回的中文 `label`，没用已在响应里、却未声明的 `label_en`。
 * 2. `el-select` 的 `#label` 插槽在选项列表尚未加载时会把 `label` 回落成
 *    `value`；模板同时渲染 `label` 和 `value` → 「ja_JP ja_JP」。
 *    列表原先只在「打开下拉」时才加载，所以首屏必然踩中。
 *
 * ## 判据
 * - 行为：显示名 / 搜索匹配 / 折叠态回显都走 `utils/fakerLocale.ts` 单一入口。
 *   英文界面取 `label_en`（空串、纯空白回落中文，与 fnText 同判据）。
 * - 搜索：英文界面搜 `Japanese`、中文界面搜 `日语`、任一界面搜代码 `ja` /
 *   自称 `日本語` 都能命中。
 * - 折叠态：按 code 从**全量**列表解析；找不到时返回空串，调用方只渲染一次
 *   code，绝不把 `value` 再当 `label` 渲染。
 * - 接线：ProjectSettingsView 的 el-option label、搜索高亮、废弃提示、折叠态
 *   都调用上述入口；页面挂载即加载清单（不等打开下拉）。
 *
 * 跑法：
 *   cd frontend && node --experimental-strip-types \
 *     --import ./scripts/register-guard-hook.mjs scripts/project-faker-locale-i18n.test.mts
 */
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

import { parse as parseSfc } from '@vue/compiler-sfc'
import ts from 'typescript'

import { i18n } from '../src/locales/index.ts'
import {
  fakerLocaleDeprecated,
  fakerLocaleLabel,
  fakerLocaleLabelOf,
  filterFakerLocales,
  matchFakerLocale,
} from '../src/utils/fakerLocale.ts'

const HERE = dirname(fileURLToPath(import.meta.url))
const SRC = join(HERE, '..', 'src')
const readSrc = (rel: string) => readFileSync(join(SRC, rel), 'utf-8')

let pass = 0
let fails = 0
function eq(actual: unknown, expected: unknown, label: string): void {
  if (JSON.stringify(actual) === JSON.stringify(expected)) { pass += 1; console.log(`✓ ${label}`) }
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

/* 语料照抄 `/api/template/faker/locales` 的真实形状。 */
const ZH = {
  code: 'zh_CN', label: '简体中文', label_en: 'Simplified Chinese', native: '中文',
  short: 'zh', deprecated: '', deprecated_en: '',
}
const JA = {
  code: 'ja_JP', label: '日语', label_en: 'Japanese', native: '日本語',
  short: 'ja', deprecated: '', deprecated_en: '',
}
const FR_QC = {
  code: 'fr_QC', label: '法语（魁北克）', label_en: 'French (Quebec)', native: 'Français',
  short: 'fr', deprecated: '已废弃，建议改用 fr_CA', deprecated_en: 'Deprecated; use fr_CA instead',
}
const DE = {
  code: 'de', label: '德语', label_en: 'German', native: 'Deutsch',
  short: 'de', deprecated: '', deprecated_en: '',
}
const DE_DE = {
  code: 'de_DE', label: '德语（德国）', label_en: 'German (Germany)', native: 'Deutsch',
  short: 'de', deprecated: '', deprecated_en: '',
}

/* ===========================================================================
 * 1) 显示名：英文界面必须取 label_en，缺失/空白回落中文
 * ========================================================================= */
setLocale('zh-CN')
eq(fakerLocaleLabel(JA), '日语', '1.1 zh-CN：取中文 label')
eq(fakerLocaleDeprecated(FR_QC), '已废弃，建议改用 fr_CA', '1.2 zh-CN：废弃提示取中文')

setLocale('en')
eq(fakerLocaleLabel(JA), 'Japanese', '★1.3 en：取英文 label_en（截图 bug 的正解）')
eq(fakerLocaleLabel(ZH), 'Simplified Chinese', '1.4 en：默认语言也走英文名')
eq(fakerLocaleDeprecated(FR_QC), 'Deprecated; use fr_CA instead', '1.5 en：废弃提示取 deprecated_en')
eq(fakerLocaleLabel({ label: '某语' }), '某语', '1.6 en + 字段不存在 → 回落中文')
eq(fakerLocaleLabel({ label: '某语', label_en: '' }), '某语', '★1.7 en + 空串 → 回落中文')
eq(fakerLocaleLabel({ label: '某语', label_en: '   ' }), '某语', '★1.8 en + 纯空白 → 回落中文（空白比中文更像 bug）')
eq(fakerLocaleDeprecated({ deprecated: '' }), '', '1.9 无废弃提示时返回空串（调用方据此不渲染）')

/* ===========================================================================
 * 2) 搜索：中文名 / 英文名 / 代码 / 自称四类都命中
 * ========================================================================= */
setLocale('en')
eq(matchFakerLocale(JA, 'Japanese'), 'label', '★2.1 en：搜英文名命中（旧实现只匹配中文，搜不出来）')
eq(matchFakerLocale(JA, '日语'), 'label', '2.2 en：英文界面搜中文名也命中（用户可能记得中文名）')
eq(matchFakerLocale(DE, 'de'), 'code', '2.3 代码命中（德语的名字里不含 de，排除 label 抢先）')
eq(matchFakerLocale(JA, '日本語'), 'native', '2.4 自称命中')
eq(matchFakerLocale(JA, 'zzz'), null, '2.5 不命中返回 null')
eq(matchFakerLocale(JA, '   '), null, '2.6 纯空白不当作搜索词')

setLocale('zh-CN')
eq(matchFakerLocale(JA, '日语'), 'label', '2.7 zh-CN：搜中文名命中')
eq(matchFakerLocale(JA, 'Japanese'), 'label', '2.8 zh-CN：搜英文名也命中（跨语言宽容）')

setLocale('en')
eq(filterFakerLocales([ZH, JA, FR_QC], 'Japanese').map((x) => x.code), ['ja_JP'],
  '★2.9 en：输入 Japanese 只剩 ja_JP（旧实现会放全量 93 条）')
eq(filterFakerLocales([ZH, JA], ''), [ZH, JA], '2.10 空搜索原样返回')
/* ★ 代码命中时按**代码长度**排序，不是按显示名长度。
   语料故意让两者反向：de 的名字长、de_DE 的名字短。若把分支写成
   label.length，顺序会变成 de_DE, de（2026-11-08 审计 P2-1）。 */
const CODE_LONG_NAME = {
  code: 'de', label: 'Alpha long name', label_en: 'Alpha long name', native: 'Alpha',
  short: 'de', deprecated: '', deprecated_en: '',
}
const CODE_SHORT_NAME = {
  code: 'de_DE', label: 'Beta', label_en: 'Beta', native: 'Beta',
  short: 'de', deprecated: '', deprecated_en: '',
}
eq(filterFakerLocales([CODE_SHORT_NAME, CODE_LONG_NAME], 'de').map((x) => x.code), ['de', 'de_DE'],
  '★2.11 代码命中时按代码长度排序（de 在 de_DE 前，与显示名长短无关）')
eq(filterFakerLocales([DE_DE, DE], 'de').map((x) => x.code), ['de', 'de_DE'],
  '2.12 真实语料同样顺序（de 在 de_DE 前）')

/* ===========================================================================
 * 3) 折叠态回显：找不到 code 时返回空串，不能把 value 当 label
 * ========================================================================= */
setLocale('zh-CN')
eq(fakerLocaleLabelOf([ZH, JA], 'ja_JP'), '日语', '3.1 zh-CN：按 code 解析中文名')
setLocale('en')
eq(fakerLocaleLabelOf([ZH, JA], 'ja_JP'), 'Japanese', '3.2 en：按 code 解析英文名')
eq(fakerLocaleLabelOf([ZH, JA], 'xx_XX'), '', '★3.3 未知 code 返回空串（否则模板会渲染出第二个编码）')

/* ===========================================================================
 * 4) 接线：ProjectSettingsView 必须真的调用上述入口
 * ========================================================================= */
const sfcPath = 'views/ProjectSettingsView.vue'
const { descriptor, errors } = parseSfc(readSrc(sfcPath), { filename: sfcPath })
yes(errors.length === 0, '4.1 ProjectSettingsView.vue 可被 SFC 解析器读取')

/* 收集模板里的表达式（属性绑定 + 指令 + 插值），不维护第二份词法器。 */
const templateExprs: string[] = []
function collectExprs(node: any): void {
  if (!node) return
  if (node.type === 5 && node.content?.content) templateExprs.push(node.content.content)
  if (node.type === 7 && node.exp?.content) templateExprs.push(node.exp.content)
  for (const p of node.props ?? []) {
    if (p.type === 7 && p.exp?.content) templateExprs.push(p.exp.content)
  }
  for (const c of node.children ?? []) collectExprs(c)
}
collectExprs(descriptor.template?.ast)

/** 找所有匹配元素上指定指令的参数值（如 el-option 的 :label / v-for）。 */
function directiveArgs(tag: string, dirName: string, argName?: string): string[] {
  const hits: string[] = []
  const visit = (node: any): void => {
    if (!node) return
    if (node.type === 1 && node.tag === tag) {
      for (const p of node.props ?? []) {
        if (p.type === 7 && p.name === dirName && p.exp?.content
            && (argName === undefined || p.arg?.content === argName)) {
          hits.push(p.exp.content)
        }
      }
    }
    for (const c of node.children ?? []) visit(c)
  }
  visit(descriptor.template?.ast)
  return hits
}

/** 表达式空白归一：模板里的换行/缩进不应影响“接线是否相同”的判断 */
function normExpr(s: string): string { return s.replace(/\s+/g, ' ').trim() }

yes(directiveArgs('el-option', 'bind', 'label').includes('fakerLocaleLabel(it)'),
  '★4.2 el-option 的 label 走当前语言入口（不是 it.label）')

/* ★ 搜索接线（2026-11-08 审计 P1-1 的三个变异：v-for 改回 localeOptions、
   filter-method 删掉、onLocaleFilter 置空，原守卫全绿）：
   - 列表必须遍历 filteredLocales，不是 localeOptions；
   - el-select 必须绑定 filter-method，否则 el-select 自带的 label 过滤会接管；
   - onLocaleFilter 必须真的把搜索词写进 localeQuery（filterMethod 的返回值
     被 Element Plus 丢弃，只有写 ref 才生效）。 */
yes(directiveArgs('el-option', 'for').map(normExpr).includes('it in filteredLocales'),
  '★4.2b el-option 遍历 filteredLocales（改回 localeOptions 搜索会整体失效）')
eq(directiveArgs('el-select', 'bind', 'filter-method').map(normExpr), ['onLocaleFilter'],
  '★4.2c el-select 绑定 filter-method=onLocaleFilter')

const rawLabelExprs = templateExprs.filter((e) => /\bit\.label\b/.test(e))
eq(rawLabelExprs.length, 0, '★4.3 模板没有直读 it.label 的残留',
  rawLabelExprs.join('\n    '))
const rawDepExprs = templateExprs.filter((e) => /\bit\.deprecated\b/.test(e))
eq(rawDepExprs.length, 0, '★4.3b 模板没有直读 it.deprecated 的残留',
  rawDepExprs.join('\n    '))

yes(templateExprs.some((e) => e.includes('highlightMatch(fakerLocaleLabel(it)')),
  '4.4 搜索高亮基于当前语言显示名')
yes(templateExprs.some((e) => e.includes('fakerLocaleDeprecated(it)')),
  '4.5 废弃提示走当前语言入口')
yes(directiveArgs('span', 'bind', 'title').includes('fakerLocaleDeprecated(it)'),
  '★4.5b 废弃标记的 title 也走当前语言入口')
yes(templateExprs.some((e) => normExpr(e).includes(
  "matchFakerLocale(it, localeQuery) === 'native'")),
  '★4.5c native 命中提示走 matchFakerLocale（同时证明该导入被使用）')

/* 折叠态插槽：只允许 selectedLocaleLabel(value) + value，不允许 slot 的 label。 */
let labelSlotInterps: string[] = []
const findLabelSlot = (node: any): void => {
  if (!node) return
  if (node.type === 1 && node.tag === 'template') {
    const isLabelSlot = (node.props ?? []).some(
      (p: any) => p.type === 7 && p.name === 'slot' && p.arg?.content === 'label',
    )
    if (isLabelSlot) {
      const out: string[] = []
      const gather = (n: any): void => {
        if (!n) return
        if (n.type === 5 && n.content?.content) out.push(n.content.content)
        for (const c of n.children ?? []) gather(c)
      }
      gather(node)
      labelSlotInterps = out
    }
  }
  for (const c of node.children ?? []) findLabelSlot(c)
}
findLabelSlot(descriptor.template?.ast)
yes(labelSlotInterps.some((e) => e.includes('selectedLocaleLabel(value)')),
  '★4.6 折叠态显示名由 selectedLocaleLabel(value) 自行解析')
eq(labelSlotInterps.filter((e) => e.trim() === 'label').length, 0,
  '★4.7 折叠态不再渲染 el-select 回落的 label（那正是 ja_JP ja_JP 的来源）')
yes(templateExprs.some((e) => e === 'selectedLocaleLabel(value)'),
  '4.8 折叠态插槽表达式已被模板 AST 收集到（防止 4.6/4.7 空跑）')

/* 脚本接线：导入入口 + 挂载时加载清单。 */
const script = descriptor.scriptSetup?.content ?? ''
const scriptSf = ts.createSourceFile('x.ts', script, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)
let utilImport: ts.ImportDeclaration | null = null
let onMountedCall: ts.CallExpression | null = null
const walkTs = (n: ts.Node): void => {
  if (ts.isImportDeclaration(n) && ts.isStringLiteral(n.moduleSpecifier)
      && n.moduleSpecifier.text === '@/utils/fakerLocale') utilImport = n
  if (ts.isCallExpression(n) && ts.isIdentifier(n.expression) && n.expression.text === 'onMounted'
      && !onMountedCall) onMountedCall = n
  ts.forEachChild(n, walkTs)
}
walkTs(scriptSf)
const imported = utilImport
  ? ((utilImport as ts.ImportDeclaration).importClause?.namedBindings as ts.NamedImports | undefined)
      ?.elements.map((e) => e.name.text) ?? []
  : []
for (const fn of ['fakerLocaleLabel', 'fakerLocaleDeprecated', 'fakerLocaleLabelOf',
                  'filterFakerLocales', 'matchFakerLocale']) {
  yes(imported.includes(fn), `4.9 从 utils/fakerLocale 导入 ${fn}`)
}

/** 取 script setup 里某个函数声明的源文本（找不到返回空串）。 */
function functionSource(name: string): string {
  let found = ''
  const visit = (n: ts.Node): void => {
    if (ts.isFunctionDeclaration(n) && n.name?.text === name) found = n.getText(scriptSf)
    ts.forEachChild(n, visit)
  }
  visit(scriptSf)
  return found
}

/* ★ 只断言“调用了入口”还不够：把实现换成直读 `.label` 仍全绿，
   英文界面折叠态会退回中文（2026-11-08 审计 P1-2）。这里钉实现。 */
yes(/fakerLocaleLabelOf\s*\(\s*localeOptions\.value\s*,\s*code\s*\)/
    .test(functionSource('selectedLocaleLabel')),
  '★4.9b selectedLocaleLabel 走 fakerLocaleLabelOf(localeOptions.value, code)（不直读 .label）')
yes(/localeQuery\.value\s*=\s*query/.test(functionSource('onLocaleFilter')),
  '★4.9c onLocaleFilter 真的把搜索词写进 localeQuery（filterMethod 返回值被 EP 丢弃）')

let loadsOnMount = false
if (onMountedCall) {
  const walkCalls = (n: ts.Node): void => {
    if (ts.isCallExpression(n) && ts.isIdentifier(n.expression)
        && n.expression.text === 'loadFakerLocales') loadsOnMount = true
    ts.forEachChild(n, walkCalls)
  }
  // 只看 onMounted 的回调体，不把文件里其它位置的调用算进来
  ;((onMountedCall as ts.CallExpression).arguments[0] as ts.Node | undefined)
    && walkCalls((onMountedCall as ts.CallExpression).arguments[0])
}
yes(loadsOnMount, '★4.10 onMounted 里加载 locale 清单（否则首屏折叠态没有 label 可解析）')

/* 类型契约：字段没声明时 TS 会在调用处报不认识。
   ★ 必须钉在 FakerLocale 上：`label_en?` 在 FunctionsResp.categories 里也有，
   只搜全文会假绿（2026-11-08 审计 P2-2）。 */
const apiSf = ts.createSourceFile(
  'api.ts', readSrc('api/template.ts'), ts.ScriptTarget.Latest, true, ts.ScriptKind.TS,
)
let fakerIface: ts.InterfaceDeclaration | null = null
const walkApi = (n: ts.Node): void => {
  if (ts.isInterfaceDeclaration(n) && n.name.text === 'FakerLocale') fakerIface = n
  ts.forEachChild(n, walkApi)
}
walkApi(apiSf)
const ifaceProps = ((fakerIface as ts.InterfaceDeclaration | null)?.members ?? [])
  .filter(ts.isPropertySignature)
  .map((m) => ({
    name: ts.isIdentifier(m.name) ? m.name.text : '',
    optional: !!m.questionToken,
  }))
const ifaceProp = (name: string) => ifaceProps.find((p) => p.name === name)
yes(ifaceProp('label_en')?.optional === true, '4.11 FakerLocale 声明了可选 label_en')
yes(ifaceProp('deprecated_en')?.optional === true, '4.12 FakerLocale 声明了可选 deprecated_en')

/* ===========================================================================
 * 4b) 新建项目弹窗接线：ProjectListView.vue 必须复用同一套 fakerLocale 入口
 * ========================================================================= */
{
  const createSfcPath = 'views/ProjectListView.vue'
  const { descriptor: createDesc, errors: createErrors } = parseSfc(readSrc(createSfcPath), { filename: createSfcPath })
  yes(createErrors.length === 0, '4b.1 ProjectListView.vue 可被 SFC 解析器读取')

  const createExprs: string[] = []
  const collectCreateExprs = (node: any): void => {
    if (!node) return
    if (node.type === 5 && node.content?.content) createExprs.push(node.content.content)
    if (node.type === 7 && node.exp?.content) createExprs.push(node.exp.content)
    for (const p of node.props ?? []) {
      if (p.type === 7 && p.exp?.content) createExprs.push(p.exp.content)
    }
    for (const c of node.children ?? []) collectCreateExprs(c)
  }
  collectCreateExprs(createDesc.template?.ast)

  const createDirectiveArgs = (tag: string, dirName: string, argName?: string): string[] => {
    const hits: string[] = []
    const visit = (node: any): void => {
      if (!node) return
      if (node.type === 1 && node.tag === tag) {
        for (const p of node.props ?? []) {
          if (p.type === 7 && p.name === dirName && p.exp?.content
              && (argName === undefined || p.arg?.content === argName)) {
            hits.push(p.exp.content)
          }
        }
      }
      for (const c of node.children ?? []) visit(c)
    }
    visit(createDesc.template?.ast)
    return hits
  }

  yes(createDirectiveArgs('el-option', 'bind', 'label').includes('fakerLocaleLabel(it)'),
    '4b.2 ProjectListView el-option 的 label 走 fakerLocaleLabel(it)')
  yes(createDirectiveArgs('el-option', 'for').map(normExpr).includes('it in filteredLocales'),
    '4b.3 ProjectListView el-option 遍历 filteredLocales')
  eq(createDirectiveArgs('el-select', 'bind', 'filter-method').map(normExpr), ['onLocaleFilter'],
    '4b.4 ProjectListView el-select 绑定 filter-method=onLocaleFilter')
  yes(createExprs.some((e) => e === 'selectedLocaleLabel(value)'),
    '4b.5 ProjectListView 折叠态使用 selectedLocaleLabel(value)')
  eq(createExprs.filter((e) => /\bit\.label\b/.test(e)).length, 0,
    '4b.6 ProjectListView 模板无直读 it.label')

  const createScript = createDesc.scriptSetup?.content ?? ''
  yes(createScript.includes('defaultFakerLocale()'), '4b.7 ProjectListView 默认语种复用 defaultFakerLocale()')
  yes(/onMounted\s*\([\s\S]*loadFakerLocales\s*\(/.test(createScript),
    '4b.8 ProjectListView 挂载时预加载 locale 清单')
}

/* ===========================================================================
 * 5) 自证：判据不是恒真
 * ========================================================================= */
setLocale('en')
yes(fakerLocaleLabel(JA) !== '日语', '★5.1 en 下不再返回中文（否则 1.x 那组在空跑）')
setLocale('zh-CN')
yes(fakerLocaleLabel(JA) !== 'Japanese', '5.2 zh-CN 下不会误取英文')

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails > 0) process.exit(1)
console.log('全部通过')
