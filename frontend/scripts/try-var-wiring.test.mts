/**
 * 「试一试」变量接线守卫（TryRunner / TryRequestCard / BodyKvRows / ExampleEditor）。
 *
 * 为什么需要源码形状断言：本仓没有 jsdom / SFC 挂载链，而这些缺陷都属于
 * 「删掉接线后所有纯函数测试仍然全绿」的静默类：
 *   - `onSend` 忘了先 `resolveVars` → 带着 `${vars.*}` 字面量发出请求；
 *   - `onDryRun` 又回到前端复刻算子 → 与后端 `conditions` 口径漂移；
 *   - `ExampleEditor` 忘了传 `apiId` → 接口级变量全部判成未定义；
 *   - `varErrors` 没往输入框透传 → 用户只看到一句「不能发送」，不知道改哪。
 *
 * 判据只绑定**任务书点名的承重接线**，不逐字钉整段实现（实现可读性会变）。
 * Task 10 fix：F1/F2/F3/M8 改成 SFC + TypeScript AST 切片，不再信全文 includes：
 * 样式块、HTML 注释、块注释里的同名字符串不能冒充可执行语句。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/try-var-wiring.test.mts
 * 预期末行「N 条断言全部通过」，退出码 0。整组跑：cd frontend && npm test
 */
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { parse as parseSfc } from '@vue/compiler-sfc'
import ts from 'typescript'

const read = (rel: string) => readFileSync(fileURLToPath(new URL(`../${rel}`, import.meta.url)), 'utf8')
const RUNNER = read('src/components/workbench/TryRunner.vue')
const CARD = read('src/components/workbench/TryRequestCard.vue')
const BODY = read('src/components/workbench/BodyKvRows.vue')
const EXAMPLE = read('src/components/workbench/ExampleEditor.vue')

/** 从 SFC 的 **script** 取顶层函数体 AST，而不是全文 includes：
 *  样式块、HTML 注释与块注释里的同名字符串都不再能满足守卫。
 *  函数体来自 TypeScript 真解析器，注释节点不会进入 statements。
 */
function sfcScript(filename: string, source: string) {
  const { descriptor, errors } = parseSfc(source, { filename })
  const code = descriptor.scriptSetup?.content ?? descriptor.script?.content
  if (errors.length || code == null) throw new Error(`${filename}: SFC 解析失败`)
  const sf = ts.createSourceFile(`${filename}.ts`, code, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)
  if (sf.parseDiagnostics.length) throw new Error(`${filename}: script 解析失败`)
  return { descriptor, sf }
}
function functionDecl(sf: ts.SourceFile, name: string) {
  const all = sf.statements.filter(
    (n): n is ts.FunctionDeclaration => ts.isFunctionDeclaration(n) && n.name?.text === name,
  )
  if (all.length !== 1 || !all[0].body) throw new Error(`函数 ${name} 不唯一或没有函数体`)
  return all[0]
}
function functionBody(sf: ts.SourceFile, name: string) {
  const fn = functionDecl(sf, name)
  return { fn, body: fn.body!, text: fn.body!.getText(sf) }
}
function parseExpression(code: string) {
  const sf = ts.createSourceFile('__expr.ts', `(${code}\n)`, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)
  const expr = sf.statements[0] && ts.isExpressionStatement(sf.statements[0]) ? sf.statements[0].expression : undefined
  if (!expr || sf.parseDiagnostics.length) throw new Error(`表达式解析失败：${code}`)
  return ts.isParenthesizedExpression(expr) ? expr.expression : expr
}
const nodeText = (node: ts.Node) => node.getText(node.getSourceFile())
/** 载荷对象（或载荷调用本身）里是否真的读了解析后的 ctx，而不是只看一眼变量。 */
function includesIdentifier(node: ts.Node, name: string) {
  let found = false
  const visit = (n: ts.Node): void => {
    if (ts.isIdentifier(n) && n.text === name) found = true
    if (!found) n.forEachChild(visit)
  }
  visit(node)
  return found
}
function collectNodes<T extends ts.Node>(root: ts.Node, predicate: (n: ts.Node) => n is T): T[] {
  const out: T[] = []
  const visit = (n: ts.Node): void => {
    if (predicate(n)) out.push(n)
    n.forEachChild(visit)
  }
  visit(root)
  return out
}
function literalTexts(root: ts.Node): string[] {
  const out: string[] = []
  const visit = (n: ts.Node): void => {
    if (ts.isStringLiteral(n) || ts.isNoSubstitutionTemplateLiteral(n)) out.push(n.text)
    if (ts.isTemplateExpression(n)) {
      out.push(nodeText(n), n.head.text)
      for (const span of n.templateSpans) out.push(span.literal.text)
    }
    n.forEachChild(visit)
  }
  visit(root)
  return out
}
function varErrorClearStatements(body: ts.Block): number[] {
  const out: number[] = []
  body.statements.forEach((statement, index) => {
    if (!ts.isExpressionStatement(statement)) return
    const expr = statement.expression
    if (!ts.isBinaryExpression(expr) || expr.operatorToken.kind !== ts.SyntaxKind.EqualsToken) return
    const { left, right } = expr
    if (ts.isPropertyAccessExpression(left)
      && ts.isIdentifier(left.expression) && left.expression.text === 'varErrors'
      && left.name.text === 'value'
      && ts.isObjectLiteralExpression(right) && right.properties.length === 0) out.push(index)
  })
  return out
}
function firstStatementClearsVarErrors(body: ts.Block): boolean {
  const found = varErrorClearStatements(body)
  return found.length === 1 && found[0] === 0
}
function objectPropertyValue(obj: ts.ObjectLiteralExpression, name: string): ts.Expression | null {
  const prop = obj.properties.find((p) => (
    ts.isPropertyAssignment(p) && nodeText(p.name).replace(/^['"]|['"]$/g, '') === name
  ))
  return prop && ts.isPropertyAssignment(prop) ? prop.initializer : null
}
function objectStringKey(obj: ts.ObjectLiteralExpression): string | null {
  const value = objectPropertyValue(obj, 'key')
  return value && ts.isStringLiteral(value) ? value.text : null
}
function elementKeyShape(expr: ts.Node | undefined, head: string, span: string, tail: string): boolean {
  if (!expr || !ts.isElementAccessExpression(expr) || nodeText(expr.expression) !== 'errs') return false
  const arg = expr.argumentExpression
  if (!ts.isTemplateExpression(arg) || arg.head.text !== head || arg.templateSpans.length !== 1) return false
  const first = arg.templateSpans[0]
  return nodeText(first.expression) === span && first.literal.text === tail
}
function usesResolvedCtx(body: ts.Block, decl: ts.VariableDeclaration | undefined, mode: 'send' | 'dry'): boolean {
  if (!decl) return false
  const ids = collectNodes(body, ts.isIdentifier).filter((id) => id.text === 'ctx' && id !== decl.name)
  const namedCalls = collectNodes(body, ts.isCallExpression).filter(
    (call) => mode === 'send' ? nodeText(call.expression) === 'buildSendUrl' : nodeText(call.expression) === 'matchTestExample',
  )
  return ids.length >= 5 && namedCalls.length === 1 && includesIdentifier(namedCalls[0], 'ctx')
    && !includesIdentifier(body, 'localCtx')
}
function resolveCtxDeclaration(body: ts.Block, mode: string): ts.VariableDeclaration | undefined {
  return collectNodes(body, ts.isVariableDeclaration).find((d) => {
    if (!ts.isIdentifier(d.name) || d.name.text !== 'ctx' || !d.initializer) return false
    if (!ts.isAwaitExpression(d.initializer)) return false
    const call = d.initializer.expression
    return ts.isCallExpression(call) && nodeText(call.expression) === 'resolveCtx'
      && call.arguments.length === 1 && ts.isStringLiteral(call.arguments[0])
      && call.arguments[0].text === mode
  })
}
/** 模板属性取真 AST：只认 `<var-input :error="...">`，不认注释/普通字符串。 */
function templateBindings(descriptor: any, tag: string, bindName: string) {
  const out: string[] = []
  const templateAst: any = descriptor.template?.ast
  const visit = (node: any): void => {
    if (node && typeof node === 'object') {
      if (node.type === 1 && node.tag === tag) {
        for (const p of node.props ?? []) {
          if (p?.type === 7 && p.name === 'bind' && p.arg?.content === bindName) {
            out.push(String(p.exp?.content ?? ''))
          }
        }
      }
      for (const k of ['children', 'branches']) {
        for (const child of Array.isArray(node[k]) ? node[k] : []) visit(child)
      }
    }
  }
  if (templateAst) visit(templateAst)
  return out
}
const runnerParsed = sfcScript('TryRunner.vue', RUNNER)
const bodyParsed = sfcScript('BodyKvRows.vue', BODY)
const RUNNER_SCRIPT = runnerParsed.sf
const BODY_SCRIPT = bodyParsed.sf
const resolveCtxBody = functionBody(RUNNER_SCRIPT, 'resolveCtx')
const flattenItemsBody = functionBody(RUNNER_SCRIPT, 'flattenItems')
const errorOfBody = functionBody(BODY_SCRIPT, 'errorOf')
const onSendBody = functionBody(RUNNER_SCRIPT, 'onSend')
const onDryRunBody = functionBody(RUNNER_SCRIPT, 'onDryRun')

let fails = 0
let pass = 0
function yes(cond: boolean, label: string) {
  if (cond) { pass++; console.log(`✓ ${label}`) }
  else { console.error(`✗ ${label}`); fails++ }
}
function no(cond: boolean, label: string) {
  yes(!cond, label)
}

console.log('\n== 1) TryRunner：发送/预判共用 resolveVars ==')
{
  yes(RUNNER.includes("import { resolveVars }") || /resolveVars[\s\S]*from '@\/api\/template'/.test(RUNNER),
    'TryRunner 从 api/template 引入 resolveVars')
  yes(/function resolveCtx\(/.test(RUNNER), '有唯一的 resolveCtx() 入口')
  yes(/await resolveCtx\('send'\)/.test(RUNNER), 'onSend 先走 resolveCtx(send)')
  yes(/await resolveCtx\('dry'\)/.test(RUNNER), 'onDryRun 先走 resolveCtx(dry)')
  yes((RUNNER.match(/await resolveCtx\(/g) || []).length === 2,
    'resolveCtx 只在 onSend / onDryRun 各调一次（没有第三条发送路径绕过）')
  no(RUNNER.includes('function checkDryCond'), '已删除手写算子 checkDryCond')
  no(RUNNER.includes('function buildDryRows'), '已删除 buildDryRows')
  no(RUNNER.includes('function resolveDryBodyActual'), '已删除 resolveDryBodyActual')
  no(/from '@\/api\/examples'[\s\S]*getExample/.test(RUNNER) || RUNNER.includes('getExample('),
    '预判不再另拉 getExample 取条件快照')
  yes(RUNNER.includes('truncated'), '把 truncated 也当失败（扫描预算耗尽可能漏引用）')

  // F1：取 resolveCtx 函数体的第一条**可执行语句**，而不是全文找字面量。
  // M3（删除清空）/ M7（删语句但在 style 注释注入字面量）都必须由此红。
  yes(firstStatementClearsVarErrors(resolveCtxBody.body),
    'F1 resolveCtx 函数体首条可执行语句把 varErrors.value 赋成空对象（style/注释不算）')
  yes(varErrorClearStatements(resolveCtxBody.body).length === 1,
    'F1 resolveCtx 函数体内恰好一条可执行清空赋值（尾部再补一条也不算数）')
  const decoy = '/* varErrors.value = {} */'
  yes((() => {
    const probe = `<template><!-- varErrors.value = {} --><div></div></template>
<style>${decoy}</style>
<script setup lang="ts">async function resolveCtx() {}
</script>`
    return !firstStatementClearsVarErrors(functionBody(sfcScript('probe.vue', probe).sf, 'resolveCtx').body)
  })(), 'F1 自证：style、HTML 注释、块注释里的清空字面量都不算 resolveCtx 首条语句')

  // F2：raw body 派单裁决 = 单个 key:'body' item，且不逐叶子展平。
  const rawItems = collectNodes(flattenItemsBody.body, ts.isObjectLiteralExpression)
    .filter((obj) => objectStringKey(obj) === 'body')
  yes(rawItems.length === 1, 'F2 flattenItems 里恰好一个 key: \'body\' 的 raw 正文项')
  yes(rawItems.length === 1
      && rawItems.some((obj) => nodeText(objectPropertyValue(obj, 'text') ?? ts.factory.createNull()) === 'ctx.body'),
    'F2 该 body 项把整段 ctx.body 作为单个 text 送入 resolveVars')
  const flattenLiterals = literalTexts(flattenItemsBody.body)
  yes(!flattenLiterals.some((s) => /\bbody\.\$\{/.test(s)),
    'F2 flattenItems 不生成 body.${k} 形式的逐叶子键')
  yes(!collectNodes(flattenItemsBody.body, ts.isCallExpression)
      .some((call) => nodeText(call.expression) === 'JSON.parse' && nodeText(call.arguments[0] ?? ts.factory.createNull()) === 'ctx.body'),
    'F2 flattenItems 不对 ctx.body 做 JSON.parse 逐叶子展平')
  // R7（scoped re-review）：保留单一 body 项、再追加逐叶子项仍全绿。
  // 判据落在 raw 分支的结构本身，不枚举绕过字面量的写法。
  const rawIfs = collectNodes(flattenItemsBody.body, ts.isIfStatement)
    .filter((s) => nodeText(s.expression).includes("'raw'") && nodeText(s.expression).includes('ctx.body'))
  const rawPushes = rawIfs.flatMap((s) => collectNodes(s.thenStatement, ts.isCallExpression)
    .filter((call) => nodeText(call.expression) === 'items.push'))
  yes(rawIfs.length === 1 && rawPushes.length === 1
      && rawPushes.every((call) => {
        const obj = call.arguments[0]
        return obj && ts.isObjectLiteralExpression(obj) && objectStringKey(obj) === 'body'
      }),
    'F2 raw 分支只有一次 items.push 且唯一项 key 为 body（不允许追加逐叶子项）')
  yes(!collectNodes(flattenItemsBody.body, ts.isCallExpression)
      .some((call) => nodeText(call.expression) === 'JSON.parse'),
    'F2 flattenItems 不对正文做任何 JSON.parse（含 String(ctx.body) 等变体）')
  const bodyPrefixedKeys = collectNodes(flattenItemsBody.body, ts.isObjectLiteralExpression)
    .filter((obj) => {
      const key = objectPropertyValue(obj, 'key')
      if (!key) return false
      if (ts.isStringLiteral(key) || ts.isNoSubstitutionTemplateLiteral(key)) return key.text.startsWith('body.')
      if (ts.isTemplateExpression(key)) return key.head.text.startsWith('body.')
      if (ts.isBinaryExpression(key)) {
        return collectNodes(key, ts.isStringLiteral).some((lit) => lit.text.startsWith('body.'))
      }
      return false
    })
  yes(bodyPrefixedKeys.length === 0, 'F2 不生成任何 body.<leaf> 静态前缀的逐叶子键')
  yes(flattenItemsBody.text.includes("key: 'path'"), 'items key 用不透明字段 id：path')
  yes(flattenItemsBody.text.includes('headers.${k}') || flattenItemsBody.text.includes("'headers.'"),
    'items key：headers.<k>')
  yes(flattenItemsBody.text.includes('query.${k}') || flattenItemsBody.text.includes("'query.'"),
    'items key：query.<k>')
  yes(flattenItemsBody.text.includes('body_rows.${i}.value') || flattenItemsBody.text.includes("'body_rows.'"),
    'items key：body_rows.<i>.value（重复 key 用行号定位）')

  // M8：解析结果必须流向发送 / 预判载荷；只调 resolveCtx 却丢掉返回值不算数。
  // round2 起多一条「零引用快速路径」成功 return（cloneCtx(localCtx.value)），
  // 它不改变语义（没有引用就没有可替换项），但解析出口仍必须唯一指向 applyResolvedCtx。
  const successReturns = collectNodes(resolveCtxBody.body, ts.isReturnStatement)
    .map((r) => r.expression)
    .filter((e): e is ts.Expression => !!e && !(ts.isToken(e) && e.kind === ts.SyntaxKind.NullKeyword))
  const applyReturns = successReturns.filter((e): e is ts.CallExpression => (
    ts.isCallExpression(e) && nodeText(e.expression) === 'applyResolvedCtx'
  ))
  yes(successReturns.length === 2 && applyReturns.length === 1
      && successReturns[successReturns.length - 1] === applyReturns[0]
      && applyReturns[0].arguments.length === 1 && ts.isIdentifier(applyReturns[0].arguments[0])
      && applyReturns[0].arguments[0].text === 'values',
    'M8 resolveCtx 的解析出口唯一是 applyResolvedCtx(values)（另一条成功 return 只能是无引用快速路径）')
  const fastReturn = successReturns.filter((e): e is ts.CallExpression => (
    ts.isCallExpression(e) && nodeText(e.expression) === 'cloneCtx'
  ))
  yes(fastReturn.length === 1 && nodeText(fastReturn[0].arguments[0]) === 'localCtx.value',
    'M8 零引用快速路径只克隆 localCtx（不做半解析、不丢 varErrors）')
  const sendDecl = resolveCtxDeclaration(onSendBody.body, 'send')
  const dryDecl = resolveCtxDeclaration(onDryRunBody.body, 'dry')
  yes(!!sendDecl, 'M8 onSend 用 const ctx 接住 resolveCtx(send) 的返回值')
  yes(!!dryDecl, 'M8 onDryRun 用 const ctx 接住 resolveCtx(dry) 的返回值')
  yes(usesResolvedCtx(onSendBody.body, sendDecl, 'send'),
    'M8 onSend 函数体用解析后的 ctx 构造 URL/headers/body 并发请求（不是 localCtx）')
  yes(usesResolvedCtx(onDryRunBody.body, dryDecl, 'dry'),
    'M8 onDryRun 函数体把解析后的 ctx 传入 matchTestExample 载荷（不是 localCtx）')
}

console.log('\n== 2) TryRunner：预判消费后端 conditions ==')
{
  yes(RUNNER.includes('data.conditions'), 'onDryRun 直接读取 match-test 的 data.conditions')
  yes(RUNNER.includes('mapConditionsToDryRows'), 'conditions → DryRow 走 utils/tryDryRows 的唯一映射')
  yes(/import \{[^}]*mapConditionsToDryRows/.test(RUNNER), 'mapConditionsToDryRows 是 import 进来的（非本地副本）')
  yes(RUNNER.includes('varErrors'), '字段级错误 varErrors 存在并传给请求卡')
  // 2026-11-17：阻断原因不再由 TryRunner 自己渲染，而是把标题/详情传给请求卡，
  // 与 Headers JSON 语法错误共用卡片底部同一个回显位（两处各弹一条=用户反馈）。
  yes(/blocked-title="varBlockMessage"/.test(RUNNER) && /blocked-detail="varBlockDetail"/.test(RUNNER),
    'TryRunner 把阻断原因作为 blocked-title/detail 传入请求卡')
  yes(!/<inline-error-hint/.test(RUNNER), 'TryRunner 不再自己渲染第二条错误提示')
  // 新旧错误不能并排：用户一改上下文，上一次的红框与阻断回显必须一起清掉。
  const ctxWatcher = collectNodes(RUNNER_SCRIPT, ts.isCallExpression).find((c) => (
    nodeText(c.expression) === 'watch' && c.arguments.length >= 2
    && ts.isIdentifier(c.arguments[0]) && c.arguments[0].text === 'localCtx'
  ))
  const ctxWatchText = ctxWatcher ? nodeText(ctxWatcher.arguments[1]) : ''
  yes(/varErrors\.value = \{\}/.test(ctxWatchText)
      && /varBlockMessage\.value = ''/.test(ctxWatchText)
      && /varBlockDetail\.value = ''/.test(ctxWatchText),
    '请求上下文一变就清掉上次的字段红框与阻断回显（新旧错误不并排）')
}

console.log('\n== 3) TryRequestCard / BodyKvRows 接入变量输入 ==')
{
  yes(/<var-input[\s\S]{0,400}?plain/.test(CARD), '路径框换成 VarInput plain')
  yes(CARD.includes(':model-value="local.path'), '路径框受控于 local.path')
  yes(/<var-text-area[\s\S]{0,300}?headersText/.test(CARD) || /headersText[\s\S]{0,300}?<var-text-area/.test(CARD),
    'headers 文本换成 VarTextArea')
  yes(/<var-text-area[\s\S]{0,300}?local\.body/.test(CARD) || /local\.body[\s\S]{0,300}?<var-text-area/.test(CARD),
    'raw body 换成 VarTextArea')
  yes(CARD.includes('apiId?: string | null'), 'TryRequestCard 新增 apiId prop')
  yes(CARD.includes('varErrors'), 'TryRequestCard 接收 varErrors')
  yes(/vars-enabled|varsEnabled/.test(CARD) && /body-kv-rows[\s\S]{0,400}?vars-enabled/.test(CARD),
    'params/urlencoded/form-data 的 BodyKvRows 打开 varsEnabled')
  yes(/varsEnabled\?: boolean/.test(BODY), 'BodyKvRows 新增 varsEnabled prop')
  yes(/varErrors\?: Record<string, string>/.test(BODY), 'BodyKvRows 新增 varErrors prop')
  yes(/<var-input[\s\S]{0,500}?plain/.test(BODY), 'BodyKvRows 的值列可用 VarInput plain')
  yes(BODY.includes("mode === 'form_data'") && BODY.includes('type ??') ,
    'form-data 文件行分支仍在（文件行不换成变量输入）')

  // F3：字段级错误映射必须真的绑到 VarInput，且键口径与 flattenItems 一致。
  // 2026-11-17：字段只标红框（:invalid），不渲染文案 —— 同一条错误由 TryRunner
  // 底部那条聚合提示统一渲染一次（此前头字段、字段提示条、聚合提示各一份）。
  const invalidBindings = templateBindings(bodyParsed.descriptor, 'var-input', 'invalid')
  yes(invalidBindings.length === 1, 'F3 模板里恰好一个 VarInput 的 :invalid 绑定')
  const invalidExpr = invalidBindings.length === 1 ? parseExpression(invalidBindings[0]) : undefined
  // `!!expr` 是两层 PrefixUnaryExpression，逐层剥到操作数为止
  let errorOperand: ts.Node | undefined = invalidExpr
  while (errorOperand && ts.isPrefixUnaryExpression(errorOperand)
    && errorOperand.operator === ts.SyntaxKind.ExclamationToken) {
    errorOperand = errorOperand.operand
  }
  const errorCall = errorOperand
  yes(!!errorCall && ts.isCallExpression(errorCall)
      && nodeText(errorCall.expression) === 'errorOf'
      && errorCall.arguments.length === 2
      && errorCall.arguments.every((a, idx) => ts.isIdentifier(a) && a.text === (idx === 0 ? 'i' : 'r')),
    'F3 VarInput 的 :invalid 真的调用 !!errorOf(i, r)（行号不是被忽略的死参数）')
  const mapping = collectNodes(errorOfBody.body, ts.isReturnStatement)
    .map((r) => r.expression)
    .find((e): e is ts.ConditionalExpression => !!e && ts.isConditionalExpression(e))
  yes(!!mapping && ts.isBinaryExpression(mapping.condition)
      && mapping.condition.operatorToken.kind === ts.SyntaxKind.EqualsEqualsEqualsToken
      && nodeText(mapping.condition.left) === 'props.mode'
      && ts.isStringLiteral(mapping.condition.right) && mapping.condition.right.text === 'params',
    'F3 errorOf 按 props.mode === params 分派 params / 表单正文两套键')
  yes(!!mapping && elementKeyShape(mapping.whenTrue, 'query.', 'r.key', ''),
    'F3 params 分支用 errs[`query.${r.key}`]（query 字典键）')
  yes(!!mapping && elementKeyShape(mapping.whenFalse, 'body_rows.', 'i', '.value'),
    'F3 表单正文分支用 errs[`body_rows.${i}.value`]（行号取函数参数 i，不是固定 0）')
}

console.log('\n== 3b) 同一条变量错误只渲染一次：字段红框 + 页签 ! + 聚合提示 ==')
{
  // 2026-11-17 用户反馈：Headers 变量表达式非法时，同一句
  // 「变量表达式不受支持：vars.globals.11」在字段内红字、字段旁提示条、
  // 抽屉底部聚合提示各出现一次。裁定：文案只在聚合提示出现一次，
  // 字段只标红框，未激活页签用 ! 导航。
  const cardParsed = sfcScript('TryRequestCard.vue', CARD)
  const VAR_INPUT = read('src/components/workbench/VarInput.vue')
  const VAR_AREA = read('src/components/workbench/VarTextArea.vue')

  const pathInvalid = templateBindings(cardParsed.descriptor, 'var-input', 'invalid')
  yes(pathInvalid.length === 1 && pathInvalid[0] === '!!pathVarError',
    '路径框只标红框（:invalid="!!pathVarError"）')
  const areaInvalid = templateBindings(cardParsed.descriptor, 'var-text-area', 'invalid')
  yes(areaInvalid.length === 2
      && areaInvalid.includes('!!headersVarError') && areaInvalid.includes('!!bodyVarError'),
    'Headers / raw Body 只标红框（:invalid），不再绑 :error 文案')
  yes(templateBindings(cardParsed.descriptor, 'var-input', 'error').length === 0
      && templateBindings(cardParsed.descriptor, 'var-text-area', 'error').length === 0,
    '请求卡不给孩子绑 :error 文案（否则同一句会与聚合提示重复）')

  const hintTitles = templateBindings(cardParsed.descriptor, 'inline-error-hint', 'title')
  yes(hintTitles.length === 1 && hintTitles[0] === 'errorBanner.title',
    '请求卡只有唯一一个错误回显位（标题来自 errorBanner）')

  // 「唯一」还要满足：位置在页签容器之外，且同一元素按 errorBanner 互斥取源。
  const templateAst: any = cardParsed.descriptor.template?.ast
  const walkTemplate = (visit: (node: any, inPane: boolean) => void): void => {
    const rec = (node: any, inPane: boolean): void => {
      if (!node || typeof node !== 'object') return
      const idAttr = (node.props ?? []).find((p: any) => p?.type === 6 && p.name === 'id')
      const nextInPane = inPane || String(idAttr?.value?.content ?? '').startsWith('trc-pane-')
      visit(node, nextInPane)
      for (const k of ['children', 'branches']) {
        for (const child of Array.isArray(node[k]) ? node[k] : []) rec(child, nextInPane)
      }
    }
    rec(templateAst, false)
  }
  let paneHints = 0
  let bannerVIf = ''
  walkTemplate((node, inPane) => {
    if (node.type !== 1 || node.tag !== 'inline-error-hint') return
    if (inPane) paneHints++
    const dir = (node.props ?? []).find((p: any) => p?.type === 7 && p.name === 'if')
    if (dir) bannerVIf = String(dir.exp?.content ?? '')
  })
  yes(paneHints === 0, '错误回显位不在任何 tabpanel 内（切页签不丢，也不在字段旁重复）')
  yes(bannerVIf === 'errorBanner',
    '回显位按 errorBanner 互斥取源：Headers JSON 语法错误优先，其次变量阻断')

  const prefixes = new Set(collectNodes(cardParsed.sf, ts.isCallExpression)
    .filter((c) => nodeText(c.expression) === 'hasVarError')
    .map((c) => c.arguments[0])
    .filter((a): a is ts.StringLiteral => !!a && ts.isStringLiteral(a))
    .map((a) => a.text))
  yes(prefixes.has('query.') && prefixes.has('headers.') && prefixes.has('body'),
    '三个页签都按 varErrors 前缀标 !（错误落在未激活页签时也能找到）')

  yes(/invalid\?: boolean/.test(VAR_INPUT) && !/var-input-error/.test(VAR_INPUT),
    'VarInput 只保留红框，不再渲染行内红字')
  yes(/invalid\?: boolean/.test(VAR_AREA) && !/var-input-error/.test(VAR_AREA),
    'VarTextArea 只保留红框，不再渲染行内红字')

  // 红框不是「写了选择器就算」：theme.css 的 .el-input__wrapper /
  // .el-textarea__inner 基座带 !important，字段态不带就永远被压掉。
  const THEME_CSS = read('src/styles/theme.css')
  yes(/\.var-input-plain\.is-var-error[^{]*\{[^}]*!important/.test(THEME_CSS),
    'VarInput plain 的红框在 theme.css 且带 !important（fragment 根吃不到 scoped）')
  yes(/\.var-textarea\.is-var-error[^{]*\{[^}]*!important/.test(VAR_AREA),
    'VarTextArea 的红框带 !important（否则被 theme.css 基座压掉）')
  yes(/\.trc-fill-ta\.is-invalid[^{]*\{[^}]*!important/.test(CARD),
    'Headers 非法 JSON 的红框同样带 !important')
}

console.log('\n== 4) ExampleEditor 只补 apiId 透传 ==')
{
  yes(/<try-runner[\s\S]{0,500}?:api-id="props\.modelValue\?\.api_id"/.test(EXAMPLE),
    '<try-runner> 传入 :api-id="props.modelValue?.api_id"')
  yes(EXAMPLE.includes('function onTryCtxUpdate('), 'onTryCtxUpdate 函数名未变（last-call-context 逐字切片）')
  yes(EXAMPLE.includes('function loadLastCallContext('), 'loadLastCallContext 函数名未变')
  yes(EXAMPLE.includes('function mergeLastCallHeaders('), 'mergeLastCallHeaders 函数名未变')
}

console.log('\n== 5) P1-1 / P1-2：cloneCtx 与 resolveVars 分批形状 ==')
{
  const cloneBody = functionBody(RUNNER_SCRIPT, 'cloneCtx')
  yes(/return cloneRequestCtx\(src, props\.apiPath\)/.test(cloneBody.text),
    'P1-1 cloneCtx 委托唯一纯函数 cloneRequestCtx（不再手抄七个字段）')
  const cloneCalls = collectNodes(RUNNER_SCRIPT, ts.isCallExpression)
    .filter((call) => nodeText(call.expression) === 'cloneCtx')
  yes(cloneCalls.length === 5,
    'P1-1 初始化 / 打开 / 父级替换 / 零引用快速路径 / applyResolvedCtx 五个调用点都走 cloneCtx')
  yes(!collectNodes(RUNNER_SCRIPT, ts.isFunctionDeclaration)
      .some((fn) => fn.name?.text === 'cloneSendCtx'),
    'P1-1 cloneSendCtx 已退役，发送与 UI 上下文只有一份克隆口径')
  yes(/import \{[^}]*cloneRequestCtx[^}]*\} from '@\/utils\/tryResolve'/.test(RUNNER)
      && /import \{[^}]*splitResolveBatches[^}]*\} from '@\/utils\/tryResolve'/.test(RUNNER)
      && /import \{[^}]*validateOutboundHeaderValues[^}]*\} from '@\/utils\/tryResolve'/.test(RUNNER),
    'P1-1/P1-2/P1-3 从 utils/tryResolve 导入克隆 / 分批 / 头校验')
  const resolveBody = resolveCtxBody.body
  yes(collectNodes(resolveBody, ts.isCallExpression)
      .some((call) => nodeText(call.expression) === 'splitResolveBatches'
        && call.arguments.length === 1 && nodeText(call.arguments[0]) === 'flattenItems()'),
    'P1-2 resolveCtx 先分批（零引用字段在分批层被过滤掉）')
  yes(!!collectNodes(resolveBody, ts.isReturnStatement).some((r) => {
    const e = r.expression
    if (!e || !ts.isCallExpression(e)) return false
    const name = nodeText(e.expression)
    return name === 'cloneCtx' && e.arguments.length === 1
      && nodeText(e.arguments[0]) === 'localCtx.value'
  }), 'P1-2 零引用快速路径直接返回 cloneCtx(localCtx.value)')
  const batchCalls = collectNodes(resolveBody, ts.isCallExpression)
    .filter((call) => nodeText(call.expression) === 'splitResolveBatches')
  yes(batchCalls.length === 1, 'P1-2 分批入口只有一处（不在别处再造一份阈值）')
  const resolveCalls = collectNodes(resolveBody, ts.isCallExpression)
    .filter((call) => nodeText(call.expression) === 'resolveVars')
  yes(resolveCalls.length === 1 && !!collectNodes(resolveBody, ts.isForOfStatement).length,
    'P1-2 resolveVars 调用被放进分批循环（不是无条件一次全量 POST）')
  yes(collectNodes(resolveBody, ts.isCallExpression)
      .some((call) => nodeText(call.expression) === 't' && literalTexts(call)
        .some((v) => v === 'try.varFieldLimit')),
    'P1-2 单字段超上限用可操作文案 varFieldLimit，不复用「变量未定义」')
  yes(collectNodes(resolveBody, ts.isStringLiteral)
      .some((lit) => lit.text === 'try.varResolveFailed')
      && literalTexts(resolveBody).some((v) => v === 'try.varShapeBlocked'),
    'P1-2 形状闸/网络失败与逐项变量失败使用不同错误键')
}

console.log('\n== 6) P1-3 / P1-4：JSON kind、头校验与 form-data 预判载荷 ==')
{
  const kindObjs = collectNodes(flattenItemsBody.body, ts.isObjectLiteralExpression)
    .filter((obj) => !!objectPropertyValue(obj, 'kind'))
  const kindText = kindObjs.length === 1 ? objectPropertyValue(kindObjs[0], 'text') : undefined
  yes(kindObjs.length === 1 && !!kindText && nodeText(kindText) === 'ctx.body',
    'P1-3 只有 raw 正文项带 kind（headers 按对象逐值解析，不需要整段 JSON 渲染）')
  yes(kindObjs.length === 1 && !!objectPropertyValue(kindObjs[0], 'kind')
      && nodeText(objectPropertyValue(kindObjs[0], 'kind')!).includes('isJsonRawBody')
      && nodeText(objectPropertyValue(kindObjs[0], 'kind')!).includes('hasRealSpan')
      && /scanVarSpans\(ctx\.body\)/.test(flattenItemsBody.text),
    'P1-3 kind=json 需「有真实 span 且 isJsonRawBody」双条件（escape-only 不走 JSON 渲染）')
  const rawJsonBody = functionBody(RUNNER_SCRIPT, 'isJsonRawBody')
  yes(rawJsonBody.text.includes('body_raw_type') && /JSON\.parse\(body\)/.test(rawJsonBody.text)
      && rawJsonBody.text.includes('catch'),
    'P1-3 isJsonRawBody 判据 = 先排除显式 text/xml，再要求 JSON.parse 真成功（非严格 JSON 回退 text）')
  yes(RUNNER.includes('validateOutboundHeaderValues'),
    'P1-3 出站头值校验函数在发送/预判共用路径上')
  const guardBody = functionBody(RUNNER_SCRIPT, 'blockOnHeaderInjection')
  yes(literalTexts(guardBody.body).some((v) => v === 'try.varHeaderInjection'),
    'P1-3 头注入写字段级错误键 varErrors[headers.<k>]')
  yes(/validateOutboundHeaderValues\(ctx\.headers/.test(guardBody.text),
    'P1-3 头校验委托共享纯函数（不写第二份 CR/LF 文本匹配）')
  const sendGuard = collectNodes(onSendBody.body, ts.isCallExpression)
    .filter((call) => nodeText(call.expression) === 'blockOnHeaderInjection')
  const dryGuard = collectNodes(onDryRunBody.body, ts.isCallExpression)
    .filter((call) => nodeText(call.expression) === 'blockOnHeaderInjection')
  yes(sendGuard.length === 1 && dryGuard.length === 1,
    'P1-3 发送与预判都过同一道头注入闸')
  const headerCtor = collectNodes(onSendBody.body, ts.isNewExpression)
    .filter((n) => nodeText(n.expression) === 'Headers')
  const sendTry = collectNodes(onSendBody.body, ts.isTryStatement)
  yes(headerCtor.length === 1 && sendTry.some((tr) => collectNodes(tr.tryBlock, ts.isNewExpression)
      .some((n) => nodeText(n.expression) === 'Headers')),
    'P1-3 Headers 构造在 try 内，异常不再表现为点击无反应')
  yes(/const sendsBody = !\['GET', 'HEAD'\]\.includes\(method\)/.test(flattenItemsBody.text)
      && /if \(!sendsBody\) return items/.test(flattenItemsBody.text),
    'P1-4 flattenItems 对 GET/HEAD 不收集 body/rows（不把不会发送的正文送去解析）')
  const dryPayload = collectNodes(onDryRunBody.body, ts.isObjectLiteralExpression)
    .find((obj) => !!objectPropertyValue(obj, 'body'))
  const rowsProp = dryPayload ? objectPropertyValue(dryPayload, 'body_rows') : undefined
  yes(!!dryPayload && !!objectPropertyValue(dryPayload, 'body_format') && !!rowsProp,
    'P1-4 matchTestExample 载荷带 body_format + body_rows（与真跑同份解析后 ctx）')
  yes(!!rowsProp && nodeText(rowsProp).includes('sendsBody')
      && nodeText(rowsProp).includes("ctx.body_format === 'form_data'"),
    'P1-4 只有 form_data 且方法带正文才传行（urlencoded 保持既有序列化串语义）')
  yes(!!dryPayload && !!objectPropertyValue(dryPayload, 'body')
      && nodeText(objectPropertyValue(dryPayload, 'body')!).includes('sendsBody')
      && !!objectPropertyValue(dryPayload, 'body_format')
      && nodeText(objectPropertyValue(dryPayload, 'body_format')!).includes('sendsBody'),
    'P1-4 GET/HEAD 预判不发正文也不传 body_format（与真跑 fetch 一致）')
  const fdLoop = collectNodes(onSendBody.body, ts.isForOfStatement)
    .find((loop) => nodeText(loop).includes('ctx.body_rows'))
  yes(!!fdLoop && /r\.type === 'file'/.test(nodeText(fdLoop)),
    'P1-4 form_data 真跑循环跳过文件行（与预判 form_body_preview 字段集一致）')
  yes(!collectNodes(onDryRunBody.body, ts.isCallExpression)
      .some((call) => nodeText(call.expression) === 'formPreviewBody'),
    'P1-4 formPreviewBody 已退役，组装由后端复用真跑解析（不再维护第二份前端视图）')
}

console.log('\n== round2 Quality 补跑：overwrite 重填 / 粘贴导入保留编辑状态 ==')
{
  const EXAMPLE_SCRIPT = sfcScript('ExampleEditor.vue', EXAMPLE).sf
  const refillBody = functionBody(EXAMPLE_SCRIPT, 'refillTryCtx')
  const baseDecl = collectNodes(refillBody.body, ts.isVariableDeclaration)
    .find((d) => nodeText(d.name) === 'base')
  const cond = baseDecl && baseDecl.initializer && ts.isConditionalExpression(baseDecl.initializer)
    ? baseDecl.initializer : undefined
  const overwriteBase = cond && ts.isObjectLiteralExpression(cond.whenTrue) ? cond.whenTrue : undefined
  const kept = ['body_format', 'body_raw_type', 'body_rows', 'client_ip']
  yes(!!overwriteBase && kept.every((k) => !!objectPropertyValue(overwriteBase!, k)),
    'refillTryCtx(overwrite) 的 base 保留 body_format/body_raw_type/body_rows/client_ip')
  const fillCall = collectNodes(refillBody.body, ts.isCallExpression)
    .find((c) => nodeText(c.expression) === 'smartFillCtx')
  yes(!!fillCall && fillCall.arguments.length > 0 && !ts.isAsExpression(fillCall.arguments[0]),
    'smartFillCtx 调用不再用 as any 掩盖字段缺失')
  const importBody = functionBody(RUNNER_SCRIPT, 'applyImport')
  const ctxObjs = collectNodes(importBody.body, ts.isObjectLiteralExpression)
    .filter((obj) => !!objectPropertyValue(obj, 'headers'))
  yes(ctxObjs.length === 2
      && ctxObjs.every((obj) => kept.slice(0, 3).every((k) => !!objectPropertyValue(obj, k))),
    '粘贴导入 merge/overwrite 两个模式都保留正文格式三字段')
}

console.log(`\n${fails === 0 ? '✅' : '❌'} ${pass} 条断言全部通过${fails ? `，${fails} 条失败` : ''}`)
if (fails) process.exit(1)
