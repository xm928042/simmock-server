/**
 * `<script setup>` 顶层初始化顺序 / TDZ 回归守卫。
 *
 * 背景：提交 b4d0a299 在 `BankOpDialog.vue` 的 `blankForm()` 里读取了
 * `availableSets.value`，但 `const loadedSets` / `const availableSets` 写在
 * `const opForm = ref<OpForm>(blankForm())` 之后。因为 `function blankForm()`
 * 函数提升，组件挂载时直接抛出：
 *   ReferenceError: Cannot access 'availableSets' before initialization
 * 导致 `ExampleEditor` 挂载失败、`ApiDetailView` 永久停留在 loading 遮罩。
 *
 * 守卫范围：
 *   1) 明确校验 `BankOpDialog.vue` 中 `loadedSets`、`availableSets` 声明早于 `opForm`；
 *   2) 对 `BankOpDialog.vue` 及同批改动的 `DataBankDrawer.vue`、`ExampleEditor.vue`、
 *      `DesktopAuthView.vue`、`DesktopTokensTab.vue` 解析 `<script setup>` AST：
 *      检查顶层同步执行的表达式中（含对本地 `function` 的递归调用，但跳过
 *      `computed` / `watch` / 回调箭头函数与函数表达式等惰性求值体）引用的
 *      顶层 `const` / `let` 绑定，是否均在调用点之前完成声明。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/bank-op-dialog-init.test.mts
 */
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { parse } from '@vue/compiler-sfc'
import ts from 'typescript'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const FRONTEND_ROOT = path.resolve(__dirname, '..')

const TARGET_FILES = [
  'src/components/workbench/BankOpDialog.vue',
  'src/components/workbench/DataBankDrawer.vue',
  'src/components/workbench/ExampleEditor.vue',
  'src/views/DesktopAuthView.vue',
  'src/components/preferences/DesktopTokensTab.vue',
]

/** 收集 BindingName 中绑定的标识符名称。 */
function collectBindingNames(name: ts.BindingName, out: string[]): void {
  if (ts.isIdentifier(name)) {
    out.push(name.text)
    return
  }
  if (ts.isObjectBindingPattern(name) || ts.isArrayBindingPattern(name)) {
    for (const el of name.elements) {
      if (ts.isBindingElement(el)) collectBindingNames(el.name, out)
    }
  }
}

/** 是否为非值引用位置（类型节点、属性名、对象键名、声明名等）。 */
function isValueIdentifierRef(node: ts.Identifier): boolean {
  const parent = node.parent
  if (!parent) return false
  if (ts.isTypeNode(parent) || ts.isTypeReferenceNode(parent) || ts.isExpressionWithTypeArguments(parent)) return false
  if (ts.isPropertyAccessExpression(parent) && parent.name === node) return false
  if (ts.isPropertyAssignment(parent) && parent.name === node) return false
  if (ts.isMethodDeclaration(parent) && parent.name === node) return false
  if (ts.isPropertySignature(parent) && parent.name === node) return false
  if (ts.isParameter(parent) && parent.name === node) return false
  if (ts.isVariableDeclaration(parent) && parent.name === node) return false
  if (ts.isFunctionDeclaration(parent) && parent.name === node) return false
  if (ts.isImportSpecifier(parent) || ts.isImportClause(parent) || ts.isNamespaceImport(parent)) return false
  if (ts.isExportSpecifier(parent) || ts.isLabeledStatement(parent) || ts.isBreakStatement(parent) || ts.isContinueStatement(parent)) return false
  if (ts.isMetaProperty(parent)) return false
  return true
}

/** 是否为会延迟执行函数体的调用（如 computed/watch/watchEffect/生命周期钩子）。 */
const LAZY_CALLEE_NAMES = new Set([
  'computed',
  'watch',
  'watchEffect',
  'watchPostEffect',
  'watchSyncEffect',
  'onMounted',
  'onBeforeMount',
  'onUpdated',
  'onBeforeUpdate',
  'onUnmounted',
  'onBeforeUnmount',
  'onActivated',
  'onDeactivated',
  'onErrorCaptured',
  'nextTick',
  'defineExpose',
  'setTimeout',
  'setInterval',
  'queueMicrotask',
  'requestAnimationFrame',
])

function isLazyCall(call: ts.CallExpression): boolean {
  if (ts.isIdentifier(call.expression) && LAZY_CALLEE_NAMES.has(call.expression.text)) {
    return true
  }
  return false
}

/** `watch(source, cb)` 的首个参数 `source` 若为函数且 `immediate: true` 时仍会同步求值；常规回调视为惰性。 */
function isImmediateWatchSource(node: ts.Node): boolean {
  const parent = node.parent
  if (!parent || !ts.isCallExpression(parent)) return false
  if (!ts.isIdentifier(parent.expression) || parent.expression.text !== 'watch') return false
  if (parent.arguments[0] !== node) return false
  const opts = parent.arguments[2]
  if (!opts || !ts.isObjectLiteralExpression(opts)) return false
  return opts.properties.some(
    (p) =>
      ts.isPropertyAssignment(p)
      && ((ts.isIdentifier(p.name) && p.name.text === 'immediate')
        || (ts.isStringLiteral(p.name) && p.name.text === 'immediate'))
      && p.initializer.kind === ts.SyntaxKind.TrueKeyword,
  )
}

interface TdzFinding {
  file: string
  binding: string
  usedAtLine: number
  declaredAtLine: number
  via: string
}

interface ScriptAnalysis {
  varOrder: Map<string, number>
  varLines: Map<string, number>
  findings: TdzFinding[]
}

function analyzeVueSetup(relPath: string): ScriptAnalysis {
  const fullPath = path.join(FRONTEND_ROOT, relPath)
  const raw = fs.readFileSync(fullPath, 'utf8')
  const { descriptor, errors } = parse(raw, { filename: relPath })
  assert.equal(errors.length, 0, `${relPath}: SFC 解析失败: ${errors.map(String).join('; ')}`)
  assert.ok(descriptor.scriptSetup, `${relPath}: 缺少 <script setup>`)

  const code = descriptor.scriptSetup.content
  const lineOffset = descriptor.scriptSetup.loc.start.line - 1
  const sf = ts.createSourceFile(
    `${relPath}.ts`,
    code,
    ts.ScriptTarget.Latest,
    true,
    ts.ScriptKind.TS,
  )

  const varOrder = new Map<string, number>()
  const varLines = new Map<string, number>()
  const lexicalVars = new Set<string>()
  const localFuncs = new Map<string, ts.FunctionDeclaration>()

  sf.statements.forEach((stmt, idx) => {
    if (ts.isVariableStatement(stmt)) {
      const isLexical = (stmt.declarationList.flags & (ts.NodeFlags.Const | ts.NodeFlags.Let)) !== 0
      for (const decl of stmt.declarationList.declarations) {
        const names: string[] = []
        collectBindingNames(decl.name, names)
        for (const n of names) {
          varOrder.set(n, idx)
          varLines.set(n, lineOffset + sf.getLineAndCharacterOfPosition(decl.name.getStart(sf)).line + 1)
          if (isLexical) lexicalVars.add(n)
        }
      }
    } else if (ts.isFunctionDeclaration(stmt) && stmt.name && stmt.body) {
      localFuncs.set(stmt.name.text, stmt)
    }
  })

  const findings: TdzFinding[] = []

  function collectScopeBindings(node: ts.Node): Set<string> {
    const locals = new Set<string>()
    if (ts.isFunctionLike(node)) {
      for (const p of node.parameters) {
        const names: string[] = []
        collectBindingNames(p.name, names)
        for (const n of names) locals.add(n)
      }
      if (ts.isBlock(node.body!)) {
        for (const s of node.body.statements) {
          if (ts.isVariableStatement(s)) {
            for (const d of s.declarationList.declarations) {
              const names: string[] = []
              collectBindingNames(d.name, names)
              for (const n of names) locals.add(n)
            }
          } else if (ts.isFunctionDeclaration(s) && s.name) {
            locals.add(s.name.text)
          }
        }
      }
    } else if (ts.isBlock(node)) {
      for (const s of node.statements) {
        if (ts.isVariableStatement(s)) {
          for (const d of s.declarationList.declarations) {
            const names: string[] = []
            collectBindingNames(d.name, names)
            for (const n of names) locals.add(n)
          }
        }
      }
    } else if (ts.isForStatement(node) || ts.isForInStatement(node) || ts.isForOfStatement(node)) {
      if (node.initializer && ts.isVariableDeclarationList(node.initializer)) {
        for (const d of node.initializer.declarations) {
          const names: string[] = []
          collectBindingNames(d.name, names)
          for (const n of names) locals.add(n)
        }
      }
    } else if (ts.isCatchClause(node) && node.variableDeclaration) {
      const names: string[] = []
      collectBindingNames(node.variableDeclaration.name, names)
      for (const n of names) locals.add(n)
    }
    return locals
  }

  function scanSync(
    node: ts.Node,
    stmtIdx: number,
    shadowed: Set<string>,
    callStack: string[],
    visitedFuncs: Set<string>,
  ): void {
    // 跳过类型级节点
    if (
      ts.isTypeAliasDeclaration(node)
      || ts.isInterfaceDeclaration(node)
      || ts.isTypeNode(node)
    ) {
      return
    }

    // 跳过惰性调用的参数（computed/watch/onMounted 等）
    if (ts.isCallExpression(node)) {
      // 被调用者本身仍需检查
      scanSync(node.expression, stmtIdx, shadowed, callStack, visitedFuncs)
      if (ts.isIdentifier(node.expression) && localFuncs.has(node.expression.text) && !shadowed.has(node.expression.text)) {
        const fnName = node.expression.text
        for (const arg of node.arguments) {
          scanSync(arg, stmtIdx, shadowed, callStack, visitedFuncs)
        }
        if (!visitedFuncs.has(fnName)) {
          visitedFuncs.add(fnName)
          const fnDecl = localFuncs.get(fnName)!
          const nextShadow = new Set([...shadowed, ...collectScopeBindings(fnDecl)])
          scanSync(fnDecl.body!, stmtIdx, nextShadow, [...callStack, `${fnName}()`], visitedFuncs)
        }
        return
      }
      if (isLazyCall(node)) {
        // 仅检查 immediate: true 的 watch source
        if (ts.isIdentifier(node.expression) && node.expression.text === 'watch' && node.arguments[0] && isImmediateWatchSource(node.arguments[0])) {
          const srcArg = node.arguments[0]
          if (ts.isArrowFunction(srcArg) || ts.isFunctionExpression(srcArg)) {
            const nextShadow = new Set([...shadowed, ...collectScopeBindings(srcArg)])
            scanSync(srcArg.body, stmtIdx, nextShadow, [...callStack, 'watch(immediate)'], visitedFuncs)
          } else {
            scanSync(srcArg, stmtIdx, shadowed, callStack, visitedFuncs)
          }
        }
        return
      }
      for (const arg of node.arguments) {
        scanSync(arg, stmtIdx, shadowed, callStack, visitedFuncs)
      }
      return
    }

    // 普通箭头函数 / 函数表达式 / 函数声明体默认不在此处同步执行
    if (ts.isArrowFunction(node) || ts.isFunctionExpression(node) || ts.isFunctionDeclaration(node) || ts.isMethodDeclaration(node)) {
      return
    }

    if (ts.isIdentifier(node) && isValueIdentifierRef(node)) {
      const name = node.text
      if (!shadowed.has(name) && lexicalVars.has(name)) {
        const declIdx = varOrder.get(name)!
        if (declIdx > stmtIdx) {
          const usedAtLine = lineOffset + sf.getLineAndCharacterOfPosition(node.getStart(sf)).line + 1
          const declaredAtLine = varLines.get(name)!
          findings.push({
            file: relPath,
            binding: name,
            usedAtLine,
            declaredAtLine,
            via: callStack.length ? callStack.join(' -> ') : 'top-level',
          })
        }
      }
      return
    }

    let nextShadow = shadowed
    if (ts.isBlock(node) || ts.isForStatement(node) || ts.isForInStatement(node) || ts.isForOfStatement(node) || ts.isCatchClause(node)) {
      const locals = collectScopeBindings(node)
      if (locals.size > 0) nextShadow = new Set([...shadowed, ...locals])
    }

    ts.forEachChild(node, (child) => scanSync(child, stmtIdx, nextShadow, callStack, visitedFuncs))
  }

  sf.statements.forEach((stmt, idx) => {
    if (ts.isFunctionDeclaration(stmt) || ts.isTypeAliasDeclaration(stmt) || ts.isInterfaceDeclaration(stmt) || ts.isImportDeclaration(stmt)) {
      return
    }
    if (ts.isVariableStatement(stmt)) {
      for (const decl of stmt.declarationList.declarations) {
        if (decl.initializer) {
          // 自身声明未完成时同样处于 TDZ：使用 declIdx === idx，所以只查 > idx 会漏掉自身，
          // 这里重点守卫“声明在之后的绑定”（declIdx > idx），与 BankOpDialog TDZ 回归同口径。
          scanSync(decl.initializer, idx, new Set(), [], new Set())
        }
      }
      return
    }
    scanSync(stmt, idx, new Set(), [], new Set())
  })

  return { varOrder, varLines, findings }
}

let pass = 0
let fails = 0

function check(cond: boolean, label: string, detail = ''): void {
  if (cond) {
    pass += 1
    console.log(`✓ ${label}`)
  } else {
    fails += 1
    console.error(`✗ ${label}${detail ? `\n    ${detail}` : ''}`)
  }
}

// 1) 明确校验 BankOpDialog.vue 中 loadedSets / availableSets 早于 opForm
const bankOp = analyzeVueSetup('src/components/workbench/BankOpDialog.vue')
const loadedOrder = bankOp.varOrder.get('loadedSets')
const availableOrder = bankOp.varOrder.get('availableSets')
const opFormOrder = bankOp.varOrder.get('opForm')

check(
  loadedOrder !== undefined && opFormOrder !== undefined && loadedOrder < opFormOrder,
  'BankOpDialog.vue: loadedSets 声明早于 opForm',
  `loadedSets=${loadedOrder} (L${bankOp.varLines.get('loadedSets')}), opForm=${opFormOrder} (L${bankOp.varLines.get('opForm')})`,
)
check(
  availableOrder !== undefined && opFormOrder !== undefined && availableOrder < opFormOrder,
  'BankOpDialog.vue: availableSets 声明早于 opForm',
  `availableSets=${availableOrder} (L${bankOp.varLines.get('availableSets')}), opForm=${opFormOrder} (L${bankOp.varLines.get('opForm')})`,
)

// 2) 对 BankOpDialog 及同批改动组件运行 <script setup> 顶层同步调用 TDZ 守卫
for (const file of TARGET_FILES) {
  const analysis = file === 'src/components/workbench/BankOpDialog.vue' ? bankOp : analyzeVueSetup(file)
  const detail = analysis.findings
    .map((f) => `${f.binding}: 使用于 L${f.usedAtLine} (${f.via})，声明于 L${f.declaredAtLine}`)
    .join('\n    ')
  check(analysis.findings.length === 0, `${file}: <script setup> 顶层同步调用无 TDZ 引用`, detail)
}

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails > 0) process.exit(1)
console.log('全部通过')
