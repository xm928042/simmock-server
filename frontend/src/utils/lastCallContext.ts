/**
 * 实时预览回显：把「该接口最近一次调用」的请求上下文转成编辑器用的模拟请求。
 *
 * 纯函数、零依赖（只做形状转换），供组件的 `requestCtx` 与 Node 守卫共用。
 * 与「用此请求试一试」的回放槽同源：两处都用 `subPathOf` 去掉 `/mock/{项目编码}`
 * 前缀，避免同一条日志在两个入口解析出不同路径（两份手写实现必漂移）。
 */

/** 日志侧带出的请求项（与后端 `LastRequestContext` 结构兼容）。 */
export interface LastCallContextLike {
  request_method: string | null
  request_path: string | null
  request_headers: Record<string, unknown> | null
  request_query: Record<string, unknown> | null
  request_body: string | null
  /** 历史日志行可能没有该字段（老行/导入数据），按缺失处理。 */
  client_ip?: string | null
}

/** 编辑器预览用的模拟请求（与 `api/template.ts` 的 `RequestCtx` 结构兼容）。 */
export interface PreviewRequestCtx {
  method: string
  path: string
  headers: Record<string, string>
  query: Record<string, string>
  path_params: Record<string, string>
  body: string
  client_ip: string
}

/**
 * 日志里的完整路径 `/mock/{项目编码}/rest` → 编辑器模拟请求用的子路径。
 *
 * 非 `/mock/` 前缀（历史脏数据/直连路径）回退 `/`，与日志详情的
 * 「用此请求试一试」保持同一口径。
 */
export function subPathOf(full: string | null | undefined): string {
  const p = full || '/'
  const m = p.match(/^\/mock\/[^/]+(\/.*)?$/)
  return (m && m[1]) || '/'
}

/**
 * 任意 JSON 值 → 预览请求上下文的字符串字典。
 *
 * 日志的 headers/query 是 JSON 列，历史行里可能有数字/布尔/嵌套对象；
 * 模板按字符串取值，这里统一 `String()`（null/undefined → 空串）。
 */
export function strRecord(v: unknown): Record<string, string> {
  const out: Record<string, string> = {}
  if (v && typeof v === 'object') {
    for (const [k, val] of Object.entries(v as Record<string, unknown>)) {
      if (k) out[k] = val == null ? '' : String(val)
    }
  }
  return out
}

export const SIMMOCK_USER_AGENT = 'SimMock'

const POSTMAN_TOKEN_RE = /postman/i

/**
 * 清洗请求头中的 Postman 残留字段：
 * - 丢弃 key 含 postman（大小写不敏感）的头，如 `postman-token` / `x-postman-*`；
 * - 若 `user-agent` 值含 postman（如 `PostmanRuntime/7.53.0`），归一化为 `SimMock`；
 * - 其余字段沿用 `strRecord` 字符串化口径。
 */
export function sanitizeClientHeaders(
  headers: Record<string, unknown> | null | undefined,
): Record<string, string> {
  const out: Record<string, string> = {}
  if (!headers || typeof headers !== 'object') return out
  for (const [k, val] of Object.entries(headers)) {
    if (!k) continue
    if (POSTMAN_TOKEN_RE.test(k)) continue
    const strVal = val == null ? '' : String(val)
    if (k.toLowerCase() === 'user-agent' && POSTMAN_TOKEN_RE.test(strVal)) {
      out[k] = SIMMOCK_USER_AGENT
    } else {
      out[k] = strVal
    }
  }
  return out
}

/**
 * 最近一次调用 → 预览模拟请求。
 *
 * - `method` 优先用日志里的值；缺失时回落到所属接口的方法。
 * - `path` 只取子路径；不匹配 `/mock/` 前缀时回退接口路径。
 * - `client_ip` 用日志里的调用方 IP 回显（与日志列表同口径）。
 * - `path_params` 日志没有单独保存（只有实际请求路径，无法还原各占位值），
 *   留空；模板引用到它时由预览的「路径参数无法回显」提示引导去「试一试」。
 */
export function ctxFromLastCall(
  ctx: LastCallContextLike,
  fallback: { method?: string | null; path?: string | null } = {},
): PreviewRequestCtx {
  const sub = subPathOf(ctx.request_path)
  return {
    method: (ctx.request_method || fallback.method || 'GET').toUpperCase(),
    path: sub === '/' ? (fallback.path || '/') : sub,
    headers: sanitizeClientHeaders(ctx.request_headers),
    query: strRecord(ctx.request_query),
    path_params: {},
    body: typeof ctx.request_body === 'string' ? ctx.request_body : '',
    client_ip: ctx.client_ip || '',
  }
}

/**
 * 合并「调用记录里的请求头」与「试一试里的用户行」，给预览上下文用。
 *
 * 为什么需要：`Host` / `User-Agent` / `Accept` 这类头由浏览器自动生成，
 * 用户不会在「试一试」的 Headers 页签里手写；真跑必然带，预览却会因为
 * 用户行里没有它们而报「变量未定义」。日志里存的是真实请求头，作为底座
 * 正好补齐这一层。
 *
 * 合并口径：
 * - 大小写不敏感（HTTP header 名），用户行覆盖日志值；
 * - 保留用户行的拼写（`Host` 不会被日志的 `host` 改写）；
 * - 值统一字符串化，与 `strRecord` 一致。
 *
 * 取舍：用户如果主动删掉某个自动头，下一次回填会把它补回来 —— 预览模拟的是
 * 真实请求，`Host` 等头在真跑里无法被删掉；这比「预览少头导致假报错」更贴近事实。
 */
export function mergeAutoHeaders(
  logged: Record<string, unknown> | null | undefined,
  user: Record<string, unknown> | null | undefined,
): Record<string, string> {
  const out: Record<string, string> = {}
  const keyByLower = new Map<string, string>()
  const put = (key: string, value: unknown) => {
    if (!key) return
    const lower = key.toLowerCase()
    const prev = keyByLower.get(lower)
    // 同名的另一种拼写先移除，避免 `host` 与 `Host` 同时留在对象里。
    if (prev !== undefined && prev !== key) delete out[prev]
    out[key] = value == null ? '' : String(value)
    keyByLower.set(lower, key)
  }
  for (const [k, v] of Object.entries(sanitizeClientHeaders(logged))) put(k, v)
  for (const [k, v] of Object.entries(sanitizeClientHeaders(user))) put(k, v)
  return out
}

/**
 * 预览 `undefined_variable` 的归因分支。
 *
 * `undefined_variable` 不只来自 `request.*`：模板里写错的变量名、`vars.*`、
 * 把函数名当变量，后端都给同一个 code。只有报错信息**点名了 request.\***
 * 时，才谈得上「最近一次调用里没有它」；其余必须保留通用错误提示，
 * 否则拼写错误会被解释成「那次请求没带这个参数」，把人引向错误方向。
 *
 * `path_params` 单独一支：调用日志只存实际请求路径，无法还原占位符的值，
 * 不能说成「那次请求没带」。
 *
 * `user_touched`：用户打开/改过「试一试」后，预览用的是他当前上下文，
 * 不能再声称用的是最近一次调用。
 */
export type UndefinedAttributionKind =
  | 'path_params'
  | 'load_failed'
  | 'user_touched'
  | 'has_call'
  | 'no_call'
  | 'other'

export interface UndefinedAttributionState {
  /** 用户已接管「试一试」的请求上下文 */
  userTouched: boolean
  /** 最近调用记录读取失败（≠ 没有记录） */
  loadFailed: boolean
  /** 确实读到了最近一次调用 */
  hasCall: boolean
}

export function undefinedVariableKind(
  err: {
    code?: string | null
    message?: string | null
    message_en?: string | null
  } | null | undefined,
  state: UndefinedAttributionState,
): UndefinedAttributionKind {
  if (!err) return 'other'
  const code = err.code ?? ''
  if (code !== 'undefined_variable' && code !== 'template.undefined_variable') return 'other'
  // 变量名不翻译，中英文 message 带的是同一个 `request.xxx`。
  const named = `${err.message ?? ''} ${err.message_en ?? ''}`.match(/request\.[a-z_]+/)
  if (!named) return 'other'
  if (named[0] === 'request.path_params') return 'path_params'
  if (state.userTouched) return 'user_touched'
  if (state.loadFailed) return 'load_failed'
  return state.hasCall ? 'has_call' : 'no_call'
}

const REQ_CTX_ACCESS_RE = /\b(?:request|path|path_params)\s*(?:\.|\[)/
const REQ_CTX_INTERP_RE = /\$\{[^}]*\b(?:request|path|path_params)\b/

function hasReqCtxString(s: string): boolean {
  return REQ_CTX_ACCESS_RE.test(s) || REQ_CTX_INTERP_RE.test(s)
}

function hasReqCtxToken(value: unknown): boolean {
  if (typeof value === 'string') return hasReqCtxString(value)
  if (Array.isArray(value)) return value.some(hasReqCtxToken)
  if (value && typeof value === 'object') {
    return Object.values(value as Record<string, unknown>).some(hasReqCtxToken)
  }
  return false
}

/**
 * 判断模板或响应头是否引用了请求上下文（`request` / `path` / `path_params`）。
 *
 * - 未引用时无需等待 `last-request` 接口回显即可立即并发渲染预览，避免
 *   「预览请求只要 36ms、界面却卡在预览加载中近 1 秒」；
 * - 引用时等最近调用记录回填后再渲染，避免一闪而过的「变量未定义」误报。
 */
export function templateNeedsRequestContext(
  template: string | null | undefined,
  headers?: Record<string, unknown> | null,
): boolean {
  if (typeof template === 'string' && hasReqCtxString(template)) return true
  if (headers) return hasReqCtxToken(headers)
  return false
}
