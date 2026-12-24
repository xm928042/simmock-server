/**
 * 模板编辑器补全的**纯逻辑层**——不 import monaco、不 import api。
 *
 * 为什么必须抽出来：补全的判据（光标是否在 `${}` 内、是否该弹变量名、该替换
 * 哪一段）全是字符串运算，而 monaco 的 provider 注册 / Range / 编辑器实例都是
 * 副作用。混在一个 SFC 里就只能靠浏览器手测——本仓没有 jsdom、没有
 * @vue/test-utils，`scripts/*.test.mts` 的既有打法也碰不到 monaco 运行时。
 * 于是这一层独立成文件，判据由 node 单测守住，SFC 只做薄适配。
 */

/**
 * 取译文。**必须**在调用时取（`tr(...)` 而不是模块级常量）：`t()` 在 import
 * 时求值会把语言冻在那一刻，之后切语言这些补全项不会变。
 */
import { i18n } from '@/locales/index.ts'
import { SOURCE_AUTO } from '@/utils/varSource.ts'
const tr = (key: string, named?: Record<string, unknown>): string =>
  i18n.global.t(key, named ?? {}) as string

/** 一条全局变量的补全元数据。**刻意不带 value**：变量常存 token/口令，
 *  列表页默认就是掩码口径（ProjectVarsView 头部约定），补全浮层更不该显示。 */
export interface BankVarMeta {
  name: string
  description?: string | null
  source?: string | null
  isSecret?: boolean
}

/** 纯区间（不依赖 monaco.Range，适配层再转）。 */
export interface PlainRange {
  startLineNumber: number
  startColumn: number
  endLineNumber: number
  endColumn: number
}

export type SeedKind = 'Function' | 'Field' | 'Variable'

/** 一条补全种子。字段与 monaco CompletionItem 同名同义，适配层只做透传 + 补 range。 */
export interface CompletionSeed {
  label: string
  kind: SeedKind
  insertText: string
  detail?: string
  documentation?: string
  filterText?: string
  sortText?: string
}

/** `vars.global.` 字面前缀。项目级变量：数据银行落库，跨接口共享。
 *  后端见 `routers/mock.py::_load_bank_vars`（按 project_id 读 bank_variables）。 */
export const GLOBAL_VAR_PREFIX = 'vars.global.'
/**
 * `vars.interface.` 字面前缀。接口级变量：本接口上次落库的值 + 本次请求期捕获。
 */
export const INTERFACE_VAR_PREFIX = 'vars.interface.'

/** 受支持的 vars 子命名空间，与后端 `_HEADER_KNOWN_NS`、手册 §6.2 三方对账。
 *
 *  **interface 与 global 是两个层级，不是新旧关系**：
 *  - `interface` 接口级——本接口上次落库的值 + 本次请求期捕获，换一个接口就看不到
 *  - `global`    项目级——数据银行落库，跨接口共享
 *
 *  ⚠️ 这是「保证存在、前端拿得到名单」的集合，不是「只允许这些」：调用方塞的
 *  自定义命名空间仍然可用，只是前端没有名单、补全不提示它。将来加第三种层级，
 *  在此加一项 + 后端白名单加一项即可，判据不用改。 */
export const VARS_NAMESPACES = ['interface', 'global'] as const
export type VarsNamespace = (typeof VARS_NAMESPACES)[number]

export type VarsMatch =
  | { level: 'namespace'; typed: string }
  | { level: 'members'; ns: VarsNamespace; typed: string }

/**
 * 取 `${` 之后到光标这段文本的**末尾 token**（可能带点）及其起始下标。
 * 与 TemplateEditor 里 request. 分支取词的正则同源，保证两条分支口径一致。
 * 下标用于排除「属性访问」：`json_parse(b).vars` 的末尾 token 也是 `vars`，
 * 但它取的是某个对象的 vars 属性，不是 vars 命名空间。
 */
function trailingTokenAt(inner: string): { token: string; start: number } {
  const m = /([\p{ID_Start}_][\p{ID_Continue}.]*)$/u.exec(inner)
  return m ? { token: m[1], start: m.index } : { token: '', start: -1 }
}

/** 标识符片段（可能为空串）。出现空格/引号/运算符即算「表达式已往下走」。 */
function isIdentFragment(s: string): boolean {
  return s === '' || /^[\p{ID_Continue}]*$/u.test(s)
}

/**
 * `vars.` 家族的分支判定。
 *
 * - `vars` / `vars.` / `vars.i` / `vars.interface` / `vars.g` → **namespace** 级：提示 interface 与 global
 * - `vars.interface.<名>` → **members** 级（ns='interface'）：提示接口级变量名
 * - `vars.global.<名>` → **members** 级（ns='global'）：提示项目级变量名
 * - 其它（`myvars.` / `varsx` / 含空格运算符）→ null，交回通用分支
 *
 * 为什么 `vars.interface`（无点）算 namespace 而不是 members：此刻用户还没打点，
 * 若直接给变量名，选中后会插入成 `vars.interfacetoken`。
 */
export function matchVarsPrefix(inner: string): VarsMatch | null {
  const { token, start } = trailingTokenAt(inner)
  // 必须是独立的 vars 标识符：后面跟点或直接结束
  if (!/^vars(\.|$)/.test(token)) return null
  // 且前面不能是点：`json_parse(b).vars` 是属性访问，不是命名空间
  if (start > 0 && inner[start - 1] === '.') return null

  const rest = token.slice(4) // 去掉 'vars'

  // 已深入到某个受支持的命名空间之后（interface / global 走同一条解析，避免两套口径漂移）
  for (const ns of VARS_NAMESPACES) {
    const marker = `.${ns}`
    if (!rest.startsWith(marker)) continue
    const tail = rest.slice(marker.length)
    if (tail === '') {
      // 'vars.interface' / 'vars.global' —— 还没打点，仍是命名空间级
      return { level: 'namespace', typed: ns }
    }
    if (tail[0] !== '.') {
      // 'vars.interfaceX' / 'vars.globalX' —— 还在打命名空间。typed 必须是 `vars.` 之后的
      // **整个**片段（即 rest.slice(1)），不能只给 tail：那会把 'interfaceX' 截成 'X'，
      // 与下面命名空间那一支的口径不一致（那边给的就是整个片段）。
      return { level: 'namespace', typed: rest.slice(1) }
    }
    const typed = tail.slice(1) // 'vars.interface.latest_user_id' → 'latest_user_id'
    if (!isIdentFragment(typed)) return null
    return { level: 'members', ns, typed }
  }

  // 命名空间级：'vars' / 'vars.' / 'vars.i' / 'vars.in' / 'vars.g'
  const typed = rest.startsWith('.') ? rest.slice(1) : rest
  if (!isIdentFragment(typed)) return null
  return { level: 'namespace', typed }
}

/** 每个命名空间给用户的说明。两个层级必须说清差别，否则用户不知道挑哪个。 */
const NS_DOC: Record<VarsNamespace, { detailKey: string; documentationKey: string }> = {
  interface: {
    detailKey: 'tplCompletion.nsInterfaceDetail',
    documentationKey: 'tplCompletion.nsInterfaceDoc',
  },
  global: {
    detailKey: 'tplCompletion.nsGlobalDetail',
    documentationKey: 'tplCompletion.nsGlobalDoc',
  },
}

/**
 * namespace 级的种子：提示 `interface` 与 `global` 两个层级。
 *
 * `token === 'vars'` 时 insertText 必须自带点：此时光标紧跟在 `vars` 之后，
 * 区间是零宽的，插 `global` 会得到 `varsglobal`。
 *
 * `sortText` 让 interface 排在 global 前：用户刚配完前后置步骤就来写模板，接口级
 * 是他此刻最可能想要的；项目级是常驻的，晚一位不妨。
 */
export function buildVarsNamespaceSeeds(token: string): CompletionSeed[] {
  return VARS_NAMESPACES.map((ns) => ({
    label: ns,
    kind: 'Field' as const,
    insertText: token === 'vars' ? `.${ns}` : ns,
    detail: tr(NS_DOC[ns].detailKey),
    documentation: tr(NS_DOC[ns].documentationKey),
    filterText: ns,
    sortText: ns === 'interface' ? '0_interface' : '1_global',
  }))
}

/**
 * members 级（`vars.interface.`）的种子：由接口级变量名造补全项。
 *
 * 数据源与 global **不同**：global 读 `bank_variables` 表的项目级行（跨接口），
 * interface 来自**当前接口**——该接口的持久值 + 本次请求期前后置步骤的
 * `capture_rules`。所以它是一个独立的入参，不跟全局变量的槽混。
 *
 * `filterText` 用全名而非 typed：monaco 的默认过滤是对「光标处单词」做前缀
 * 匹配，而我们算的区间只覆盖 typed 那一段，两者口径不一致时会「列表空了」。
 */
export function buildInterfaceVarSeeds(caps: string[], typed: string): CompletionSeed[] {
  const out: CompletionSeed[] = []
  for (const name of caps) {
    if (typed && !name.startsWith(typed)) continue
    out.push({
      label: name,
      kind: 'Variable' as const,
      insertText: name,
      detail: tr('tplCompletion.ifaceVarDetail'),
      filterText: name,
      sortText: `0_${name}`,
    })
  }
  return out
}

/**
 * members 级的种子：由变量元数据造补全项。
 *
 * `filterText` 用全名而非 typed：monaco 的默认过滤是对「光标处单词」做前缀
 * 匹配，而我们算的区间只覆盖 typed 那一段，两者口径不一致时会出现「列表空了」。
 * 显式给 filterText 让匹配锚在全名上，typed 只当过滤条件。
 *
 * `sortText` 让「手动维护的」排在「接口写回的」前面：写回项是 mock 请求链路的
 * 运行时副产品，用户真正想引用的多是手动建的那批。**所以必须真的按 sortText
 * 排序**——sortText 只是给 monaco 的排序键，不排就等于没写，列表顺序会退化成
 * 后端返回顺序。
 */
/** SOURCE_AUTO 是后端返回的 source 值（数据哨兵），不是界面文案；
 *  复用 varSource.ts 的常量，避免重复硬编码并保持与后端精确匹配。 */
/**
 * 根级 `${...}` 变量种子：用户输入 `${` / `${v` / `${var` 时即可直接看到
 * 服务端合法的 `vars.interface.<name>` 与 `vars.global.<name>`（严禁生成扁平 `vars.<name>`）。
 */
export function buildRootTemplateVarSeeds(
  bankVars: BankVarMeta[],
  interfaceCaps: string[],
  typed: string,
): CompletionSeed[] {
  const out: CompletionSeed[] = []
  const seen = new Set<string>()
  const needle = (typed || '').toLowerCase()
  const matches = (candidate: string): boolean => !needle || candidate.toLowerCase().includes(needle)

  for (const name of interfaceCaps) {
    const expr = `${INTERFACE_VAR_PREFIX}${name}`
    if (seen.has(expr) || !matches(expr)) continue
    seen.add(expr)
    out.push({
      label: expr,
      kind: 'Variable',
      insertText: expr,
      detail: tr('tplCompletion.ifaceVarDetail'),
      filterText: expr,
      sortText: `01_${name}`,
    })
  }

  for (const v of bankVars) {
    const expr = `${GLOBAL_VAR_PREFIX}${v.name}`
    if (seen.has(expr) || !matches(expr)) continue
    seen.add(expr)
    const desc = v.isSecret ? undefined : v.description?.trim()
    out.push({
      label: expr,
      kind: 'Variable',
      insertText: expr,
      detail: v.isSecret
        ? tr('varInput.secretMasked')
        : desc || (v.source === SOURCE_AUTO
          ? tr('tplCompletion.globalFromWriteback')
          : tr('tplCompletion.globalPlain')),
      documentation: desc || undefined,
      filterText: expr,
      sortText: `02_${v.name}`,
    })
  }

  return out
}

export function buildGlobalVarSeeds(vars: BankVarMeta[], typed: string): CompletionSeed[] {
  const out: CompletionSeed[] = []
  for (const v of vars) {
    if (typed && !v.name.startsWith(typed)) continue
    const desc = v.isSecret ? undefined : v.description?.trim()
    out.push({
      label: v.name,
      kind: 'Variable',
      insertText: v.name,
      detail: v.isSecret
        ? tr('varInput.secretMasked')
        : desc || (v.source === SOURCE_AUTO
          ? tr('tplCompletion.globalFromWriteback')
          : tr('tplCompletion.globalPlain')),
      documentation: desc || undefined,
      filterText: v.name,
      sortText: `${v.source === SOURCE_AUTO ? '1' : '0'}_${v.name}`,
    })
  }
  out.sort((a, b) => {
    const x = a.sortText ?? ''
    const y = b.sortText ?? ''
    return x < y ? -1 : x > y ? 1 : 0
  })
  return out
}

/**
 * 取 `${` 之后到光标的**点分成员表达式**（允许末尾是点）。
 *
 * 为什么不用 monaco 的 `getWordUntilPosition`：它按「点」断词 ——
 * 光标停在 `faker.` 时返回的是**空词**（零宽区间），于是插入完整标签
 * `faker.name()` 就变成 `faker.` + `faker.name()` = `faker.faker.name()`。
 * 用户实测反馈「重新打 . 联想回显后又多出来一个 faker，变成 fakerfaker.XX」。
 * 用整段表达式当替换区间，插入即**替换**（`faker.` → `faker.name()`）。
 *
 * 末尾带点的情形（`faker.`）也要整段吃掉：否则残留的 `.` 会变成
 * `faker..name`。
 */
export function memberExprAt(inner: string): string {
  const m = /([\p{ID_Start}_$][\p{ID_Continue}$]*(?:\.[\p{ID_Continue}$]*)*)$/u.exec(inner)
  return m ? m[1] : ''
}

/**
 * 算「替换 typed 那段」的区间。
 *
 * monaco 列 1-based：光标在第 C 列时，前 L 个字符占 [C-L, C-1] 列，
 * 所以区间是 [C-L, C]。空 typed 得零宽区间（纯插入）。
 */
export function typedReplaceRange(
  lineNumber: number,
  column: number,
  typed: string,
): PlainRange {
  const startColumn = Math.max(1, column - typed.length)
  return {
    startLineNumber: lineNumber,
    startColumn,
    endLineNumber: lineNumber,
    endColumn: column,
  }
}
