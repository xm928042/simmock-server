/**
 * 模板调试相关接口。
 *
 * 这些接口给"模板编辑器 + 函数库 + 用户手册"几个面板用，
 * 不直接对接 Mock 引擎本身——Mock 引擎的渲染发生在 mock 入口路由。
 */
import type { AxiosRequestConfig, AxiosResponse } from 'axios'
import api from './client'

export interface RequestCtx {
  method?: string
  path?: string
  headers?: Record<string, any>
  query?: Record<string, any>
  body?: string | null
  path_params?: Record<string, any>
  client_ip?: string | null
  /**
   * 请求正文的**格式分类**（与「数据银行 → 新建 → 接口请求」的 Body
   * 四分类一致）。缺省按 raw 处理，老数据/老调用点行为不变。
   * `body` 仍保存序列化后的字符串（urlencoded 形如 `a=1&b=2`；form_data 为空），
   * `body_rows` 只在 urlencoded / form_data 下有意义。
   */
  body_format?: 'none' | 'raw' | 'urlencoded' | 'form_data'
  /** raw 的子类型（决定默认 Content-Type）。 */
  body_raw_type?: 'json' | 'text' | 'xml'
  /** urlencoded / form_data 的键值行（有序、可停用）。 */
  body_rows?: { key: string; value: string; enabled?: boolean; type?: string }[]
  /** 可选协议提示（如 `graphql`）。 */
  protocol?: string
}

export interface PreviewResult {
  ok: boolean
  mode: 'json' | 'text' | string
  output?: string | null
  faker_locale?: string | null
  content_type?: string | null
  response_headers?: Record<string, string> | null
  error?: { code: string; message: string; message_en?: string | null; path?: string | null } | null
}

export interface ValidateIssue {
  level: 'error' | 'warning'
  code: string
  message: string
  /** 英文同义文案；缺省/空串时前端回落中文 `message`（见 utils/errorText.ts）。 */
  message_en?: string | null
  path?: string | null
  // 1-based 行 / 列 / 区间，给编辑器 setMarkers 用
  line?: number | null
  column?: number | null
  end_line?: number | null
  end_column?: number | null
}

export interface ValidateResult {
  ok: boolean
  mode: string
  issues: ValidateIssue[]
}

export interface TryResult {
  ok: boolean
  value?: any
  type?: string | null
  error?: { code: string; message: string; message_en?: string | null; path?: string | null } | null
}

export interface FunctionMeta {
  name: string
  category: string
  signature: string
  /** 中文说明。**永远有**（AI 知识库按中文关键词匹配，也是英文缺失时的回落）。 */
  description: string
  /**
   * 英文说明。**可能没有这个键，也可能是空串** —— 两种都当「没有英文」，回落到
   * `description`。取用一律走 `utils/fnText.ts` 的 `fnDescriptionOf()`，别在这里
   * 自己判 locale：四处消费点各写一遍必然漂移。
   */
  description_en?: string
  /**
   * 名称 / 签名的英文半。只有**含中文**的条目才需要（指令类的
   * 占位符 `变量名` / `<字段>`）；与 `description_en` 同一条约定，取用走
   * `fnText.ts` 的 `fnNameOf()` / `fnSignatureOf()`。
   */
  name_en?: string
  signature_en?: string
  example: string
  returns: string
  /** 仅 faker 分类：为 true 时仅支持 zh_CN 语种。 */
  cn_only?: boolean
  /** 合法默认参数（不含括号），由 simmock-core 实测验证可直接执行。 */
  default_args?: string | null
  /**
   * 面板行为开关：
   * - `expr`（缺省）：合法表达式，给「试运行」「插入」两个按钮
   * - `snippet`：JSON 结构级片段（`$if` / `$switch` / `${repeat(...)}` 等），**不给按钮** ——
   *   插到光标处插进去就是语法错；「试运行」也只会**假成功**
   *   （`/template/try` 走 eval_expression，把它当 dict 字面量求值后原样回显）
   *
   * ⚠️ **可选**：后端 407 条里只有 22 条带这个键；另外 385 条没有 ——
   * 346 条由 faker_doc 批量生成，39 条手写在 manual.py 里（random / time /
   * encode / http / id / utils），**不只是 faker 分类**。
   * 读侧必须按缺省（expr）处理，不能假设它一定存在。
   */
  kind?: 'expr' | 'snippet'
}

export interface FunctionsResp {
  categories: {
    key: string
    label: string
    /** 英文名；缺省时前端回落 `label`（与函数说明同一条规则）。 */
    label_en?: string
  }[]
  functions: FunctionMeta[]
}

export function previewTemplate(
  payload: {
    template: string
    mode?: 'auto' | 'json' | 'text'
    request?: RequestCtx
    /**
     * 项目 id。**只用来读该项目的项目级持久变量**（`api_id IS NULL` 的行），
     * 让预览能渲染出 `${vars.global.*}`。
     * 缺省 = 不读，`${vars.global.X}` 在预览里判未定义。
     */
    project_id?: string | null
    /**
     * 接口 id。**只用来读该接口的接口级持久值**，
     * 喂进 `${vars.interface.*}` —— 与 `project_id` 并列在顶层，故意**不放进
     * `RequestCtx`**：`RequestCtx` 是「模板里能引用的请求上下文」，而 api_id 是
     * 「读哪一批持久值」的维度（后端 `PreviewRequest.api_id` 有完整理由）。
     * 缺省 = 不读接口级，`${vars.interface.X}` 在预览里判未定义。
     */
    api_id?: string | null
    /**
     * 该示例**真实**走不走 JSON 渲染（后端 `PreviewRequest.is_json`）。
     * 真跑按 Content-Type 决定，预览原来按内容嗅探 —— 两者不同会让
     * 「JSON 示例 + body 不以 `{` 开头」出现「预览 ok、真跑 500」。
     * 传了后端就以它为准；缺省 = 沿用嗅探（向后兼容）。
     */
    is_json?: boolean | null
    /**
     * 示例的响应格式（json / xml / html / text / asset）。
     * **asset 必须单独处理**：真跑对 asset 完全不渲染、只用 `parse_redirect_body`
     * 严格解析 `asset:<数字>`，预览同语义才不会出现「预览绿、真跑 500」。
     */
    format?: string | null
    /**
     * 该示例的**响应头原始值**。后端用它按真跑同款规则推算 Content-Type → is_json
     * 前端自算对不齐模板渲染/空串回落/禁用行等边界。
     */
    response_headers?: Record<string, unknown> | null
    /**
     * 可选显式 Faker 语种（如 `zh_CN` / `en` / `ja_JP`）。
     * 手册预览等不传 `project_id` 的只读试跑场景可通过它控制假数据语种，
     * 不读取任何项目持久变量。
     */
    faker_locale?: string | null
  },
  config?: AxiosRequestConfig,
) {
  return api.post<PreviewResult>('/api/template/preview', payload, config)
}

export function validateTemplate(
  payload: {
    template: string
    mode?: 'auto' | 'json' | 'text'
    /** 示例的响应格式（json / xml / html / text / asset）。
     *  非 JSON 格式走文本插值，`$if/$switch/$set/$raw` 不会被解析 ——
     *  后端据此把「JSON 模板选错格式」报成 error。 */
    format?: string | null
    /** 真跑是否走 JSON 渲染（含响应头显式 Content-Type 的覆盖结果）。
     *  显式值优先于 format；两端都不传时后端保持旧行为。 */
    is_json?: boolean | null
    /** 该示例的响应头原始值（用于与 preview 同源推算 Content-Type → is_json）。 */
    response_headers?: Record<string, unknown> | null
  },
  config?: AxiosRequestConfig,
) {
  return api.post<ValidateResult>('/api/template/validate', payload, config)
}

/** 一段纯 JSON 原文里重复出现的键（后端解析前检测，含最后一次出现的位置）。 */
export interface JsonDuplicateKey {
  key: string
  /** 与 validate 同一 path 约定：`$` / `.key` / `[i]`。 */
  path: string
  /** 1-based；指向**最后**一次出现（解析保留的正是它）。 */
  line?: number | null
  column?: number | null
}

/**
 * 检查一段纯 JSON 原文里的重复键。
 *
 * 只在**解析前**有意义：`JSON.parse` 之后后一个键已经覆盖前一个，信息不可
 * 恢复。数据银行的 Headers / 请求上下文用这个接口兜住，判据与模板校验共用
 * 后端 `DuplicateKeyDict`（前端没有权威 JSON 词法器，不自己写第二份）。
 */
export function checkJsonDuplicates(
  text: string,
  config?: AxiosRequestConfig,
) {
  return api.post<{ valid: boolean; duplicates: JsonDuplicateKey[] }>(
    '/api/template/json-duplicates',
    { text },
    config,
  )
}

export function tryExpression(payload: {
  expression: string
  request?: RequestCtx
  /**
   * 项目 id：传了才会读该项目的项目级持久变量喂 vars.global，
   * hover 回显 `${vars.global.X}` 才有值可言。
   */
  projectId?: string | null
  /**
   * 接口 id：同 `previewTemplate` 的 `api_id`，取该接口的接口级持久值喂
   * `${vars.interface.X}`（hover 回显那条路）。
   */
  apiId?: string | null
}) {
  return api.post<TryResult>('/api/template/try', {
    ...payload,
    project_id: payload.projectId ?? undefined,
    api_id: payload.apiId ?? undefined,
  })
}

/** resolve-vars 的一个待解析字段：`key` 是字段标识，`text` 是原文。 */
export interface ResolveVarsItem {
  key: string
  text: string
  /**
   * 渲染形态：
   * `text`（缺省）：整段文本替换（header 值、urlencoded/form-data 行等）；
   * `json`：先 `json.loads` → 逐字符串叶子渲染 → 重新序列化。
   * JSON 正文里插入含引号的值不会再把文档变成非法 JSON。
   */
  kind?: 'text' | 'json'
}

/**
 * resolve-vars 的单项结果。
 *
 * **`text` 为 null 即该字段渲染失败**（缺引用 / 非法表达式 / 扫描截断）：
 * 此时 `missing` / `bad_expr` 给出具体名字，前端把它当**字段级阻断** ——
 * 绝不回退发送字面模板（后端从不返回部分渲染文本，前端也不许"自作主张"
 * 把原文发出去）。响应恒 200，失败体现在每个 item 上而不是 HTTP 状态码。
 */
export interface ResolveVarsItemResult {
  key: string
  text: string | null
  /** 未定义的引用（`vars.global.nope` 这样的原文 strip 形态）。 */
  missing: string[]
  /** 不受支持的非法表达式（函数调用 / 下标 / 非 vars 前缀等）。 */
  bad_expr: string[]
  /** 扫描预算耗尽：后面可能还有引用没扫到，必须当失败处理。 */
  truncated: boolean
}

export interface ResolveVarsResult {
  items: ResolveVarsItemResult[]
}

/**
 * 表单字段的批量变量解析。
 *
 * 后端语义：登录即可调用（带模板工具限流）；`project_id` 传了但无权限
 * （非成员、项目不存在）→ **200 + 两桶全空**，所有引用进 `missing`
 * 前端不需要也不会收到 403。`api_id` 无 `project_id` 时被后端忽略。
 * 解析与真跑同一单一真源（`var_refs.render_refs` + `bank_vars.load_bank_vars`），
 * 不执行模板引擎 —— 表单字段只做变量替换。
 */
export function resolveVars(
  payload: {
    project_id?: string | null
    api_id?: string | null
    items: ResolveVarsItem[]
  },
  config?: AxiosRequestConfig,
) {
  return api.post<ResolveVarsResult>('/api/template/resolve-vars', payload, config)
}

/**
 * 一个可用的假数据语言。
 *
 * `label` 已是后端算好的显示文案（无地区后缀只写语言名、有后缀才加括号），
 * 前端**直接渲染 label**，不要再自己拼「语言（国家）」—— 那套规则依赖
 * 「语言名是否含国名」「是否与同组无后缀项撞名」等判断，抄一份必然分叉。
 */
export interface FakerLocale {
  /** 存进 DB 的值，如 `zh_CN` */
  code: string
  /** 中文名，如 `简体中文`、`德语（德国）` */
  label: string
  /**
   * 英文名；缺省或空串时前端回落 `label`（与函数说明的 `description_en`
   * 同一条规则）。英文界面必须取它，否则整列语言名仍是中文。
   */
  label_en?: string
  /** 该语言自称，如 `Deutsch` —— 搜索要能匹配它 */
  native: string
  /** 语言标记，`${faker_en}` 用它，如 `en` */
  short: string
  /** 非空表示该 locale 已被上游标记废弃，值是替代建议 */
  deprecated: string
  /** `deprecated` 的英文；空串/缺省时回落 `deprecated`。 */
  deprecated_en?: string
}

export interface FakerLocalesResp {
  /** 后端默认语言（当前是 zh_CN） */
  default: string
  locales: FakerLocale[]
}

/**
 * 可用假数据语言清单（项目设置下拉的数据源）。
 *
 * 列表由**后端随 Faker 版本派生**，不是前端硬编码 —— 硬编码会在
 * Faker 升降级后与实际可用集合脱节。
 */
export function listFakerLocales() {
  return api.get<FakerLocalesResp>('/api/template/faker/locales')
}

const _functionsCache = new Map<string, Promise<AxiosResponse<FunctionsResp>>>()

export function listFunctions(category?: string) {
  const key = category ?? ''
  const cached = _functionsCache.get(key)
  if (cached) return cached
  const pending = api.get<FunctionsResp>('/api/template/functions', {
    params: category ? { category } : undefined,
  }).catch((err) => {
    _functionsCache.delete(key)
    throw err
  })
  _functionsCache.set(key, pending)
  return pending
}

export function getManual(lang?: string) {
  return api.get<{ format: string; lang?: string; content: string }>(
    '/api/template/manual',
    { params: lang ? { lang } : undefined },
  )
}
