/**
 * 补全 / hover provider 的**真模块作用域**注册与数据槽。
 *
 * 为什么必须独立成模块，而不是留在 TemplateEditor.vue 的 `<script setup>` 里：
 * `<script setup>` 的顶层绑定是 **per-instance** 的。用 @vue/compiler-sfc 实编
 * 这个 SFC（`compileScript(parse(src))`）可以看到，`let _completionRegistered`、
 * `let bankVars`、`function registerCompletion` 全部落在 `setup(__props, { expose,
 * emit }) {` 之后——每个组件实例各持一份。后果有两条，都是真会咬人的：
 *
 *   1) **provider 只增不销**：卡内编辑器挂载注册 provider #1；放大抽屉是
 *      `el-dialog ... destroy-on-close`，每次打开都是新实例，守卫形同不存在，
 *      `registerCompletionItemProvider` 的返回值又被丢弃（没人 dispose），于是
 *      开 N 次放大抽屉就有 N+1 个 provider 同时服务 `simmock-template`，
 *      每条补全项在列表里出现 N+1 份。
 *   2) **跨项目变量名泄漏**：已卸载实例的 provider 闭包仍抓着它自己那份
 *      `bankVars`，而它的 `refreshBankVars` 再也不会被调用。用户在项目 93 打开过
 *      放大编辑器再切到 81，泄漏的 provider 会继续报 93 的变量名——正是
 *      `bankVarNames` 注释里「两个项目的变量 id 会撞车」要防的那件事。
 *
 * 搬到真模块作用域后，注册点全局唯一、数据槽全局唯一，两条一起消失。本文件因此
 * **不静态依赖任何 `@/api/*`**（函数清单由调用方注入，见 `TplCompletionDeps`），
 * 只 `import type` monaco 与 `FunctionMeta`——这样 node 能直接 import 它，
 * 单测可以用假 monaco + 假 fetcher 真跑 provider（见
 * `scripts/tpl-completion-provider.test.mts`），比读源码猜结构强得多。
 *
 * ⚠️ 为什么不学常规做法在 `onBeforeUnmount` 里 dispose：provider 是**全局单例**，
 * 由卡内编辑器与放大抽屉的多个实例共享。任实例卸载时它还活着（另一个实例还要用），
 * 在 per-instance 的卸载钩子里 dispose 会把别人手里的补全一起干掉。而它也不该被
 *  dispose：闭包只抓模块级状态，不抓任何编辑器实例，没有可回收的东西。
 * 「只增」的病灶是 per-instance 守卫，不是缺少 dispose——修好守卫后它既不增，
 * 也无销可谈。`disposeTplCompletion()` 仅留给测试与 HMR 场景显式调用。
 */
import type * as MonacoType from 'monaco-editor/esm/vs/editor/editor.api'
import type { FunctionMeta } from '@/api/template'
import {
  matchVarsPrefix,
  buildVarsNamespaceSeeds,
  buildGlobalVarSeeds,
  buildInterfaceVarSeeds,
  buildRootTemplateVarSeeds,
  typedReplaceRange,
  memberExprAt,
  type BankVarMeta,
  type SeedKind,
} from '@/utils/tplCompletion'
import { loadBankVars, invalidateBankVars, getCachedBankVars, onBankVarsInvalidated } from '@/utils/bankVarNames'

/**
 * 取译文。**必须**在调用时取（`tr(...)` 而不是模块级常量）：`t()` 在 import
 * 时求值会把语言冻在那一刻，之后切语言这些补全项不会变。
 */
import { i18n } from '@/locales/index.ts'
import { fnDescriptionOf, fnNameOf, fnSignatureOf } from '@/utils/fnText'
const tr = (key: string, named?: Record<string, unknown>): string =>
  i18n.global.t(key, named ?? {}) as string

/** 自定义语言 id。TemplateEditor 的 monarch 注册与这里的 provider 注册共用它，
 *  两边必须是同一个字符串，否则 provider 注册到一个没人用的语言上。 */
export const LANG_ID = 'simmock-template'

/**
 * 能**原样插入模板**的名字：裸标识符或点分标识符（`faker.name`）。
 *
 * 为什么需要：函数清单里有 7 条不是标识符的
 * 「展示型」条目 —— `vars.<自定义>.x`、`$${ 转义`、`${repeat(n)}`、
 * `faker("xx_XX")` 等。旧逻辑只要 `signature` 里有 `(` 就补 `($0)`，于是
 * `${repeat(n)}($0)` / `faker("xx_XX")($0)` 被插进编辑器 —— 必然报错。
 * 这些条目也不该用原始中文名：它们是占位示例，英文界面要插 `vars.<custom>.x`
 * （`name_en` 存在时），所以走 `fnNameOf`。
 *
 * 真函数（裸标识符）仍插原始 `f.name` —— 引擎只认中文名。
 */
const INSERTABLE = /^[A-Za-z_$][\w$]*(\.[A-Za-z_$][\w$]*)*$/
const BARE_DOLLAR_RE = /(^|[^$])\$([\p{ID_Start}_][\p{ID_Continue}$.]*)?$/u

function isJsonDirectiveKeyPos(prefix: string, afterCursor: string): boolean {
  if (!/"\$[\p{ID_Start}_]*$/u.test(prefix)) return false
  return /^"\s*:/.test(afterCursor) || /^\s*(?:[{,]\s*)?"\$[\p{ID_Start}_]*$/u.test(prefix)
}

async function provideBareDollarCompletions(
  prefix: string,
  afterCursor: string,
  position: MonacoType.IPosition,
): Promise<MonacoType.languages.CompletionList> {
  const m = BARE_DOLLAR_RE.exec(prefix)
  if (!m) return { suggestions: [] }

  const bareTyped = m[2] ?? ''
  const bareRange = new monacoRef!.Range(
    position.lineNumber,
    Math.max(1, position.column - (1 + bareTyped.length)),
    position.lineNumber,
    position.column,
  )
  const suggestions: MonacoType.languages.CompletionItem[] = []

  // JSON 键位（如 `"$": ...`）优先补全 SimMock 指令（$if / $then / $else / $set / $switch / $raw）
  if (isJsonDirectiveKeyPos(prefix, afterCursor)) {
    const qLower = bareTyped.toLowerCase()
    for (const [key, doc] of Object.entries(DIRECTIVE_DOCS)) {
      if (qLower && !key.slice(1).toLowerCase().startsWith(qLower)) continue
      suggestions.push({
        label: key,
        kind: monacoRef!.languages.CompletionItemKind.Keyword,
        insertText: key,
        filterText: key,
        detail: tr(doc.descriptionKey),
        documentation: { value: '```\n' + doc.signature + '\n```\n\n' + tr(doc.descriptionKey) },
        sortText: `00_${key}`,
        range: bareRange,
      })
    }
  }

  // $request.xxx 钻取
  if (bareTyped.startsWith('request.')) {
    const reqItems: MonacoType.languages.CompletionItem[] = REQUEST_PROPS.map((p) => {
      const fullExpr = `request.${p.label}`
      return {
        label: p.label,
        kind: monacoRef!.languages.CompletionItemKind.Field,
        insertText: `\${${fullExpr}}`,
        filterText: `$${fullExpr}`,
        detail: tr(p.detailKey),
        range: bareRange,
      }
    })
    return { incomplete: true, suggestions: [...suggestions, ...reqItems] }
  }

  // $vars.* 钻取
  const varsMatch = matchVarsPrefix(bareTyped)
  if (varsMatch) {
    const seeds =
      varsMatch.level === 'members'
        ? varsMatch.ns === 'interface'
          ? buildInterfaceVarSeeds(interfaceCaps, varsMatch.typed)
          : buildGlobalVarSeeds(bankVars, varsMatch.typed)
        : buildVarsNamespaceSeeds(bareTyped)
    const varsItems: MonacoType.languages.CompletionItem[] = seeds.map((s) => {
      if (varsMatch.level === 'members') {
        const fullExpr = `vars.${varsMatch.ns}.${s.insertText}`
        return {
          ...s,
          kind: seedKindToMonaco(s.kind),
          insertText: `\${${fullExpr}}`,
          filterText: `$${fullExpr}`,
          range: bareRange,
        }
      }
      const fullNs = `vars.${s.label}`
      return {
        ...s,
        kind: seedKindToMonaco(s.kind),
        insertText: `\\\${${fullNs}.$0}`,
        insertTextRules: monacoRef!.languages.CompletionItemInsertTextRule.InsertAsSnippet,
        command: { id: 'editor.action.triggerSuggest', title: 'Trigger Suggest' },
        filterText: `$${fullNs}`,
        range: bareRange,
      }
    })
    return { incomplete: true, suggestions: [...suggestions, ...varsItems] }
  }

  // 根级变量 + 上下文命名空间 + 函数（自动包裹 `${...}`）
  const rootVarItems: MonacoType.languages.CompletionItem[] = buildRootTemplateVarSeeds(
    bankVars,
    interfaceCaps,
    bareTyped,
  ).map((s) => ({
    ...s,
    kind: seedKindToMonaco(s.kind),
    insertText: `\${${s.insertText}}`,
    filterText: `$${s.insertText}`,
    range: bareRange,
  }))

  const varItems: MonacoType.languages.CompletionItem[] = CTX_VARS.map((v) =>
    v.triggerSuggest
      ? {
          label: v.label,
          kind: monacoRef!.languages.CompletionItemKind.Variable,
          insertText: `\\\${${v.insertText}$0}`,
          insertTextRules: monacoRef!.languages.CompletionItemInsertTextRule.InsertAsSnippet,
          filterText: `$${v.insertText}`,
          detail: tr(v.detailKey),
          sortText: v.sortText,
          command: { id: 'editor.action.triggerSuggest', title: 'Trigger Suggest' },
          range: bareRange,
        }
      : {
          label: v.label,
          kind: monacoRef!.languages.CompletionItemKind.Variable,
          insertText: `\${${v.insertText}}`,
          filterText: `$${v.insertText}`,
          detail: tr(v.detailKey),
          sortText: v.sortText,
          range: bareRange,
        },
  )

  const functions = await ensureFunctions()
  const fnItems: MonacoType.languages.CompletionItem[] = functions.map((f) => {
    const insertable = INSERTABLE.test(f.name)
    const hasParens = insertable && f.signature.includes('(')
    const displayName = fnNameOf(f)
    return {
      label: displayName,
      kind: monacoRef!.languages.CompletionItemKind.Function,
      insertText: hasParens
        ? `\\\${${f.name}($0)}`
        : insertable
          ? `\${${f.name}}`
          : displayName,
      ...(hasParens
        ? { insertTextRules: monacoRef!.languages.CompletionItemInsertTextRule.InsertAsSnippet }
        : {}),
      filterText: `$${insertable ? f.name : displayName}`,
      detail: `${fnSignatureOf(f)} -> ${f.returns}`,
      documentation: {
        value: fnDescriptionOf(f) + '\n\n' + tr('tplProvider.examplePrefix') + f.example + '`',
      },
      sortText: `20_${f.name}`,
      range: bareRange,
    }
  })

  return { incomplete: true, suggestions: [...suggestions, ...rootVarItems, ...varItems, ...fnItems] }
}

// ---------------------------------------------------------------------------
// 模块级状态：整个页面生命周期内只有一份
// ---------------------------------------------------------------------------
let monacoRef: typeof MonacoType | null = null
/** 注册守卫。**必须是模块级**：per-instance 的守卫等于没有守卫（见文件头）。 */
let _completionRegistered = false
let _hoverRegistered = false
let _completionDisposable: MonacoType.IDisposable | null = null
let _hoverDisposable: MonacoType.IDisposable | null = null
let _deps: TplCompletionDeps | null = null

interface GlobalTplDisposables {
  completion: MonacoType.IDisposable | null
  hover: MonacoType.IDisposable | null
}
const GLOBAL_DISPOSABLES_KEY = Symbol.for('simmock.server.tplCompletionDisposables')
function getGlobalDisposables(): GlobalTplDisposables {
  const root = globalThis as Record<PropertyKey, unknown>
  let slot = root[GLOBAL_DISPOSABLES_KEY] as GlobalTplDisposables | undefined
  if (!slot) {
    slot = { completion: null, hover: null }
    root[GLOBAL_DISPOSABLES_KEY] = slot
  }
  return slot
}

/** 函数清单缓存。同样必须是模块级：provider 闭包是模块级的，它抓的缓存也必须是，
 *  否则每个编辑器实例各拉一次 /template/functions。 */
let _functionsCache: FunctionMeta[] | null = null
let _functionsPromise: Promise<FunctionMeta[]> | null = null

/** 当前项目的全局变量元数据（项目级，`vars.global.` 用）。provider 只读这个槽；
 *  由 refreshCompletionVars 写入。 */
let bankVars: BankVarMeta[] = []
/** 当前接口的接口级变量名（`vars.interface.` 用）。与 bankVars 是**两个层级**：
 *  bankVars 槽装的是**项目级**全局变量元数据（跨接口共享），本槽装的是**当前接口**
 *  的变量名（该接口的持久值 + 前后置步骤 capture_rules 捕获名）。数据源不同，
 *  所以是独立入参见 setCompletionCaptureVars，不跟 bankVars 混。 */
let interfaceCaps: string[] = []
/** 补全要服务的项目 id。模块级：provider 拿不到实例 prop，项目上下文经这里进来。 */
let currentProjectId = ''
/** 请求序号：快速连切项目时，晚发先至的旧响应必须被丢弃（见 refreshCompletionVars）。 */
let bankVarsSeq = 0
/* 缓存失效版本：未挂载编辑器期间变量被改或期间失效时标记陈旧，重新挂载时必同步。 */
let bankVarsStale = false
let bankVarsInvSeq = 0

const _unsubscribeBankVarsInvalidated = onBankVarsInvalidated((pid) => {
  if (pid === undefined || pid === currentProjectId) {
    bankVars = []
    bankVarsStale = true
    bankVarsInvSeq += 1
  }
})

/** 调用方注入的网络依赖。只为「不静态 import @/api/*」而存在。 */
export interface TplCompletionDeps {
  /** 拉模板函数清单；失败应由实现侧兜成空数组（与旧 ensureFunctions 口径一致）。 */
  loadFunctions: () => Promise<FunctionMeta[]>
}

// 上下文里能直接访问的变量名（来自 build_default_context）
const CTX_VARS = [
  { label: 'vars.', insertText: 'vars.', detailKey: 'tplProvider.ctxVars', triggerSuggest: true, sortText: '00_vars' },
  { label: 'request', insertText: 'request', detailKey: 'tplProvider.ctxRequest', triggerSuggest: false, sortText: '01_request' },
  { label: 'path', insertText: 'path', detailKey: 'tplProvider.ctxPath', triggerSuggest: false, sortText: '02_path' },
  { label: 'faker', insertText: 'faker', detailKey: 'tplProvider.ctxFaker', triggerSuggest: false, sortText: '03_faker' },
  // ⚠️ **没有裸 `client_ip`**：它在引擎里是 `request.client_ip`（手册 §7.2 明写
  // "必须带 `request.` 前缀，裸写会报变量未定义"）。这里原来列了裸名，补出来必然报错
  // 。`request.client_ip` 在 REQUEST_PROPS 里 ✓。
]

const REQUEST_PROPS = [
  { label: 'method', detailKey: 'tplProvider.propMethod' },
  { label: 'path', detailKey: 'tplProvider.propPath' },
  { label: 'headers', detailKey: 'tplProvider.propHeaders' },
  { label: 'query', detailKey: 'tplProvider.propQuery' },
  { label: 'path_params', detailKey: 'tplProvider.propPathParams' },
  { label: 'body', detailKey: 'tplProvider.propBody' },
  { label: 'raw_body', detailKey: 'tplProvider.propRawBody' },
  { label: 'form', detailKey: 'tplProvider.propForm' },
  { label: 'client_ip', detailKey: 'tplProvider.propClientIp' },
]

// Mock API Platform 指令 key 的描述（hover 时展示）；与 monarch tokenizer 同步维护
const DIRECTIVE_DOCS: Record<string, { signature: string; descriptionKey: string }> = {
  $if: {
    signature: '"$if": "<expr>", "$then": <node>, "$else": <node>',
    descriptionKey: 'tplProvider.directiveIf',
  },
  $then: {
    signature: '"$then": <node>',
    descriptionKey: 'tplProvider.directiveThen',
  },
  $else: {
    signature: '"$else": <node>',
    descriptionKey: 'tplProvider.directiveElse',
  },
  // ⚠️ **没有 `$repeat` 这个指令**：数组循环的写法是
  // 「数组首元素是 `"${repeat(数组, as='x')}"`」—— 由函数库的 `${repeat(...)}`
  // 条目负责补全与 hover。这里原来有一个 `$repeat` 键，于是编辑器会在用户写
  // `$repeat` 时弹出"看起来像官方指令"的文档，把人引导到一个**引擎里不存在**的名字
  // （引擎现在会对未知 `$` 键报 `unknown_directive`，但编辑器不该先教错）。
  $set: {
    signature: '"$set": { "name": <value>, ... }',
    descriptionKey: 'tplProvider.directiveSet',
  },
  $switch: {
    // ⚠️ 原来写的是 `"$switch": "<expr>", "branches": {...}` + `$default` ——
    // **引擎里没有 branches / $default 这两个名字**（全局实测：
    // 引擎要求 `$switch` 的值必须是**数组**，否则报 `switch_must_be_list`）。
    signature: '"$switch": [ { "$if": "<expr>", "$then": <node> }, ..., { "$else": <node> } ]',
    descriptionKey: 'tplProvider.directiveSwitch',
  },
  $raw: {
    signature: '"$raw": <node>',
    descriptionKey: 'tplProvider.directiveRaw',
  },
}

async function ensureFunctions(): Promise<FunctionMeta[]> {
  if (_functionsCache) return _functionsCache
  if (!_functionsPromise) {
    _functionsPromise = (_deps?.loadFunctions() ?? Promise.resolve([]))
      .then((f) => {
        _functionsCache = f
        return _functionsCache
      })
      .catch(() => [])
  }
  return _functionsPromise
}

/**
 * CompletionSeed.kind 是字符串字面量（纯逻辑层刻意不 import monaco 的枚举），
 * 这里映射回 monaco 的 CompletionItemKind。
 */
function seedKindToMonaco(kind: SeedKind): MonacoType.languages.CompletionItemKind {
  return monacoRef!.languages.CompletionItemKind[kind]
}

// ---------------------------------------------------------------------------
// 项目上下文 / 数据槽
// ---------------------------------------------------------------------------
/**
 * 设定补全要服务的项目。
 *
 * 项目**变化**时三件事一起做，缺一不可：
 * 1) `currentProjectId` 换掉（provider 下次拉取用新项目）；
 * 2) `bankVars = []` —— provider 读的就是这个槽。只失效 bankVarNames 的缓存
 * 不清它，从切换那一刻到新请求 resolve 之前，上一个项目的变量名仍然会被
 * 联想出来（brief：「旧项目的变量名必须立刻失效，不能留着被联想出来」）；
 * 3) `invalidateBankVars()`（省略参数 = 全清）+ force 重拉。
 *
 * 项目没变时（例如放大抽屉每次打开都调一次）**不是无条件刷新**：
 * 缓存里已有本项目的名单 → 什么都不做。非 force 的 `loadBankVars` 命中缓存时
 * 是**同步 resolve** 的，而它同样要 `++bankVarsSeq`——无谓的刷新会把在飞的
 * force 刷新（数据银行 CRUD 后父组件调 `refreshBankVars()`）顶成过期响应：
 * （终审探针复现的正是这条：d) force 响应落地后仍是 old_var）。
 * 缓存里没有（首挂加载失败没写缓存 / 变量 CRUD 后 `invalidateBankVars()`
 * 清过）→ 重试一次。判据用**缓存**而不是「槽是否为空」：槽里留着旧名单时
 * 缓存恰恰是唯一能告诉你「这份数据是否还有人认」的东西；只看槽会让
 * 「CRUD 失效缓存 → 同项目重新挂载」拿不到新名单（F2 要修的那件事）。
 */
export function setCompletionProject(projectId: string): void {
  const pid = projectId || ''
  const changed = pid !== currentProjectId
  currentProjectId = pid
  if (changed) {
    bankVars = []
    bankVarsStale = false
    // 接口级变量名是**挂在接口上**的：换项目意味着换一套接口，旧名单必须立刻失效，
    // 否则会把上一个项目某个接口的接口级变量名联想出来（与 bankVars 同理）。
    interfaceCaps = []
    invalidateBankVars()
    void refreshCompletionVars(true)
  } else if (pid && (bankVarsStale || getCachedBankVars(pid) === null)) {
    void refreshCompletionVars(false)
  }
}

/**
 * 设定当前接口的接口级变量名（`vars.interface.` 的联想名单）。
 *
 * 调用时机：编辑器挂载、接口的前后置步骤变更后。由父组件从**当前接口引用到的**
 * 操作的 `capture_rules[].var` 算好传进来（只收 `scope !== 'global'` 的那些，
 * global 规则写的是项目级变量）——provider 闭包是模块级的，拿不到实例 prop。
 */
export function setCompletionCaptureVars(caps: string[]): void {
  interfaceCaps = caps
}

/**
 * 拉取（或复用缓存）当前项目的全局变量名。
 * 调用时机：编辑器挂载、项目切换、父组件在变量增删改后显式调用。
 */
export async function refreshCompletionVars(force = false): Promise<void> {
  // 先落序号：任何一次调用都让在飞的旧响应作废（连切 93→81→77 时，
  // 93 的响应可能最后才到，不丢就会把 bankVars 长期停在错误项目上）。
  const seq = ++bankVarsSeq
  const invAtCall = bankVarsInvSeq
  const pid = currentProjectId || ''
  if (!pid) {
    bankVars = []
    bankVarsStale = false
    return
  }
  const vars = await loadBankVars(pid, { force })
  if (seq !== bankVarsSeq) return // 过期响应：丢弃，别覆盖新项目的名单
  if (invAtCall !== bankVarsInvSeq) return // 期间变量缓存失效：丢弃，避免陈旧快照回写
  bankVars = vars
  bankVarsStale = false
}

/** 测试/HMR 用：摘掉 provider 并清空模块级状态。 */
export function disposeTplCompletion(): void {
  const globalSlot = getGlobalDisposables()
  const localCompletion = _completionDisposable
  const localHover = _hoverDisposable
  localCompletion?.dispose()
  if (globalSlot.completion && globalSlot.completion !== localCompletion) {
    globalSlot.completion.dispose()
  }
  localHover?.dispose()
  if (globalSlot.hover && globalSlot.hover !== localHover) {
    globalSlot.hover.dispose()
  }
  _completionDisposable = null
  _hoverDisposable = null
  globalSlot.completion = null
  globalSlot.hover = null
  _completionRegistered = false
  _hoverRegistered = false
  _functionsCache = null
  interfaceCaps = []
  _functionsPromise = null
  bankVars = []
  bankVarsStale = false
  currentProjectId = ''
}

// ---------------------------------------------------------------------------
// provider 注册（幂等；全局只注册一次）
// ---------------------------------------------------------------------------
/**
 * 注册补全与 hover provider。**幂等**：重复调用（多个编辑器实例挂载）只在第一次
 * 真正注册，之后只刷新 monaco 引用。返回是否发生了首次注册，供调用方观测。
 */
export function registerTplCompletion(
  m: typeof MonacoType,
  deps: TplCompletionDeps,
): boolean {
  monacoRef = m
  _deps = deps
  if (_completionRegistered) return false
  _completionRegistered = true

  const globalSlot = getGlobalDisposables()
  globalSlot.completion?.dispose()
  globalSlot.completion = null

  _completionDisposable = m.languages.registerCompletionItemProvider(LANG_ID, {
    // ., $ 都触发；其它字母靠 quickSuggestions
    triggerCharacters: ['.', '$', '{'],
    // ⚠️ incomplete:true 是**承重**的，不是可选的礼貌标记。
    // monaco 的 suggestModel._onNewContext 只在两种情况下重新调用 provider：
    //   1) 打了触发字符（. $ {）
    //   2) 上一次的结果标了 incomplete
    // 否则它只拿「缓存下来的条目」按模糊子序列重新过滤。实测：
    // 输入 ${vars.global.beta 时列表仍显示 t5_beta_id —— 纯逻辑层按 startsWith
    // 早返回空了，provider 根本没被再调用；输入 ${vars 时列表停在通用分支的
    // vars.* 文档条目上，vars 分支的 global 从未露面。
    // 标了 incomplete 后每敲一键都重新问 provider，本层自己做的前缀收窄才生效。
    async provideCompletionItems(model, position) {
      // 仅在 ${ ... } 内部触发：往前扫到本行起点，看最近一个 ${ 是否
      // 早于最近一个 }；否则不补
      const line = model.getLineContent(position.lineNumber)
      const prefix = line.slice(0, position.column - 1)
      const lastOpen = prefix.lastIndexOf('${')
      const lastClose = prefix.lastIndexOf('}')
      if (lastOpen < 0 || lastOpen < lastClose) {
        return provideBareDollarCompletions(prefix, line.slice(position.column - 1), position)
      }

      // 触发段：${ 之后到光标
      const inner = prefix.slice(lastOpen + 2)
      // 替换区间 = 光标前的整段「点分成员表达式」（含末尾点）。
      // 不能用 monaco 的 getWordUntilPosition：它按点断词，`faker.` 处返回的是
      // 零宽区间，插入完整标签就变成 `faker.` + `faker.name()` = `faker.faker.name()`
      // （用户实测：「重新打 . 联想回显后又多出来一个 faker，变成 fakerfaker.XX」）。
      const expr = memberExprAt(inner)
      const range = new monacoRef!.Range(
        position.lineNumber,
        Math.max(1, position.column - expr.length),
        position.lineNumber,
        position.column,
      )

      // request.xxx 场景：直接给 REQUEST_PROPS。
      // 插入**完整路径**（`request.method`）：区间已经覆盖 `request.`，
      // 只插 `method` 会把前缀一并替换掉。
      if (expr.startsWith('request.')) {
        return {
          incomplete: true,
          suggestions: REQUEST_PROPS.map((p) => ({
            label: p.label,
            kind: monacoRef!.languages.CompletionItemKind.Field,
            insertText: `request.${p.label}`,
            detail: tr(p.detailKey),
            range,
          })),
        }
      }

      // vars. 家族：命名空间级提示 global，members 级提示变量名。
      // 必须单独分支：若只并进下面的通用列表，用户输入 vars.global. 时表达式
      // 就是 'vars.global.'，monaco 按它前缀过滤函数/变量列表得空集，弹窗不出现。
      const varsMatch = matchVarsPrefix(inner)
      if (varsMatch) {
        // 两个层级各拉各的名单：interface 是接口级变量名（setCompletionCaptureVars
        // 喂，只含 scope !== 'global' 的捕获规则），global 是项目级落库变量
        // （bankVars 槽）。混在一起会让用户把接口级变量名当成项目变量引用，或反之。
        const seeds =
          varsMatch.level === 'members'
            ? varsMatch.ns === 'interface'
              ? buildInterfaceVarSeeds(interfaceCaps, varsMatch.typed)
              : buildGlobalVarSeeds(bankVars, varsMatch.typed)
            : buildVarsNamespaceSeeds(expr)
        // ⚠️ 空种子也必须带 incomplete:true，不能只返回 { suggestions: [] }。
        // monaco 0.52.2 的 completionModel.getIncompleteProvider() 判的是
        // `items.length > 0 && items[0].container.incomplete`——**返回 0 条的
        // provider 永远不算 incomplete**，于是 suggestModel._onNewContext 的
        // 「打字就重新问 provider」分支不成立，落到 else 后 items.length===0 且
        // 是 auto 触发 → cancel()，控件收起；用户接着打的同一词内字符都不再触发
        // 重新询问，看到的是一片空白，直到打 . / $ / { 或 Ctrl+Space。
        // 名册还在飞时用户打 ${vars.global. 正是这条路径（Review Focus #1 的竞态）。
        if (!seeds.length) return { incomplete: true, suggestions: [] }
        // 区间只覆盖用户已打的那几个字符：monaco 默认的取词口径按点断词，
        // 会把 vars.global.au 切成 au，插下去就剩半个名字。
        const r = typedReplaceRange(
          position.lineNumber,
          position.column,
          varsMatch.typed,
        )
        return {
          incomplete: true,
          suggestions: seeds.map((s) => ({
            ...s,
            kind: seedKindToMonaco(s.kind),
            range: new monacoRef!.Range(
              r.startLineNumber,
              r.startColumn,
              r.endLineNumber,
              r.endColumn,
            ),
          })),
        }
      }

      // 通用：根级变量（vars.interface.* / vars.global.*）+ 上下文命名空间 + 函数
      const rootVarItems = buildRootTemplateVarSeeds(bankVars, interfaceCaps, expr).map((s) => ({
        ...s,
        kind: seedKindToMonaco(s.kind),
        range,
      }))
      const functions = await ensureFunctions()
      const fnItems = functions.map((f) => ({
        // ⚠️ label 走 `fnNameOf`（英文界面显示 `name_en`），但 `insertText`
        // 必须保留原始 `f.name` —— 引擎只认中文名。
        label: fnNameOf(f),
        kind: monacoRef!.languages.CompletionItemKind.Function,
        // 用 snippet 在补全后把光标放进括号内（$0 是 monaco 的占位符）
        // ⚠️ 签名里没有 `(` 的条目**不能补 `()`**：那 76 条里 20 条（context 14 +
        // directive 5 + faker_lang 1）补成 `name()` 后**必然报错** ——
        // `${request.method()}` → 'str' object is not callable；
        // `${path.x()}` / `${vars.global.x()}` → 变量未定义；`${$set()}` → 语法错。
        // 编辑器主动教一个必然失败的写法。
        // 有 `(` 的（真函数、`faker.name()`）照旧把光标放进括号里。
        insertText: INSERTABLE.test(f.name)
          ? (f.signature.includes('(') ? `${f.name}($0)` : f.name)
          : fnNameOf(f),
        insertTextRules:
          monacoRef!.languages.CompletionItemInsertTextRule.InsertAsSnippet,
        detail: `${fnSignatureOf(f)} -> ${f.returns}`,
        documentation: {
          value: fnDescriptionOf(f) + '\n\n' + tr('tplProvider.examplePrefix') + f.example + '`',
        },
        sortText: `20_${f.name}`,
        range,
      }))
      const varItems = CTX_VARS.map((v) => ({
        label: v.label,
        kind: monacoRef!.languages.CompletionItemKind.Variable,
        insertText: v.insertText,
        detail: tr(v.detailKey),
        sortText: v.sortText,
        ...(v.triggerSuggest
          ? { command: { id: 'editor.action.triggerSuggest', title: 'Trigger Suggest' } }
          : {}),
        range,
      }))
      return { incomplete: true, suggestions: [...rootVarItems, ...varItems, ...fnItems] }
    },
  })
  globalSlot.completion = _completionDisposable

  if (!_hoverRegistered) {
    _hoverRegistered = true
    globalSlot.hover?.dispose()
    globalSlot.hover = null
    _hoverDisposable = m.languages.registerHoverProvider(LANG_ID, {
      /**
       * Hover 提示：
       *   - 把光标放到 ``"$if"`` / ``"$switch"`` 等指令 key 上，弹出文档片段
       *   - 把光标放到 ${ ... } 内的函数名上，弹出函数签名 + 描述
       * 不在 placeholder 内的标识符不响应，避免普通字符串里的英文单词被误判。
       */
      async provideHover(model, position) {
        if ((model as any).__varInput)
          return null // VarInput 自有 hover 已覆盖同 model，全局 provider 让路（RULING-2 共存延续）
        const word = model.getWordAtPosition(position)
        if (!word) return null
        const line = model.getLineContent(position.lineNumber)
        const token = word.word

        // 1) 指令 key：当前 token 形如 $if/$switch/...，且前面紧跟 "
        //    （即 JSON 对象 key 形式 "$if"）。token 本身被 monaco 切成
        //    不带 $ 的部分，所以我们额外检查 word.startColumn-2 的字符
        //    是不是 $。
        const charBefore =
          word.startColumn >= 2 ? line.charAt(word.startColumn - 2) : ''
        const dollarKey = charBefore === '$' ? '$' + token : null
        if (dollarKey && DIRECTIVE_DOCS[dollarKey]) {
          const d = DIRECTIVE_DOCS[dollarKey]
          return {
            range: new monacoRef!.Range(
              position.lineNumber,
              word.startColumn - 1,
              position.lineNumber,
              word.endColumn,
            ),
            contents: [
              { value: tr('tplProvider.directiveHeader', { key: dollarKey }) },
              { value: '```\n' + d.signature + '\n```' },
              { value: tr(d.descriptionKey) },
            ],
          }
        }

        // 2) 占位符内函数 / 变量：仅在 ${...} 内才响应
        const prefix = line.slice(0, word.startColumn - 1)
        const lastOpen = prefix.lastIndexOf('${')
        const lastClose = prefix.lastIndexOf('}')
        if (lastOpen < 0 || lastOpen < lastClose) return null

        // 2.1 函数（从缓存里找）
        const functions = await ensureFunctions()
        const fn = functions.find((f) => f.name === token)
        if (fn) {
          return {
            // ⚠️ hover 是用户截图里「补全注释」的那条路径，三处都必须走
            // `fnText`，否则补全列表是英文、悬浮卡片仍是中文。
            // `find` 的键仍是原始 `f.name`：模板里写的就是中文名。
            contents: [
              { value: `**${fnNameOf(fn)}** — \`${fn.category}\`` },
              {
                value: '```\n' + fnSignatureOf(fn) + ' -> ' + fn.returns + '\n```',
              },
              { value: fnDescriptionOf(fn) },
              { value: tr('tplProvider.examplePrefix') + fn.example + '`' },
            ],
          }
        }

        // 2.2 上下文变量
        const ctx = CTX_VARS.find((v) => v.label.replace(/\.$/, '') === token)
        if (ctx) {
          return {
            contents: [{ value: `**${ctx.label}** — ${tr(ctx.detailKey)}` }],
          }
        }

        return null
      },
    })
    globalSlot.hover = _hoverDisposable
  }

  return true
}

if (import.meta.hot) {
  import.meta.hot.dispose(() => {
    _unsubscribeBankVarsInvalidated()
    disposeTplCompletion()
  })
}
