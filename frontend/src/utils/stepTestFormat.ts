/**
 * 步骤试运行结果 → 预览展示形态。
 *
 * 数据银行操作有两类，试运行返回的形状完全不同：
 * - db_query     → {rows, row_count, ...}，本质是 JSON
 * - http_request → {status, headers, body, truncated}，body 可能是对象
 *                  （合法 JSON 被解析过）也可能是原始文本
 *
 * 后者要按 Content-Type / 内容嗅探分出 json / xml / html / text 四种，
 * 否则请求一个页面时预览里是一坨转义后的标签源码，没法看。
 *
 * 单独成文件而不是塞在组件里：这段判定有分支，值得能单独推理/验证。
 */
import { PREVIEW_HIGHLIGHT_MAX } from './highlight'
import type { BankOperation } from '@/api/bank'
import { i18n } from '../locales/index.ts'
import { shortId } from './shortId.ts'

/** 取译文。**调用时**取：模块级常量在 import 时求值，会把语言冻住。 */
const tr = (key: string, named?: Record<string, unknown>): string =>
  i18n.global.t(key, named ?? {}) as string

export type TestBodyKind = 'json' | 'xml' | 'html' | 'text'

/** 单条步骤的试运行结果（预览框按这个渲染） */
export interface StepTestResult {
  stepIdx: number
  opName: string
  ok: boolean
  ms: number
  /** 状态摘要：db 显示行数，http 显示状态码与 Content-Type */
  status: string
  kind: TestBodyKind
  /** 交给 highlightBody 着色的纯文本（已按上限截断） */
  body: string
  /** body 因超长被截断（前端预览上限，非后端 1MB 截断） */
  truncated: boolean
  /**
   * 本次试运行**顺手落库**的接口级变量名单（非空 = 已写入）。
   *
   * 为什么必须有这个字段：
   * 带 api 上下文的两条路径（步骤 ▷「测试这一步」/ 抽屉「运行」）会把接口级变量
   * **立即落库** —— 这是 spec 显式要的语义，但界面上原来只写「试运行」、结果面
   * 只列「捕获的银行变量」（不区分是否落库），而操作编辑弹窗的 ▶ 又明说
   * 「只在本弹窗内预览，**不写**全局变量」。**同一个词「试运行」在两处语义相反**，
   * 用户以为只是看了一眼结果，实际库已经改了。所以有落库就当场说清落了哪些、
   * 落到哪一层（哪一层决定他要去哪个 Tab 找它）。
   *
   * 恒为字符串（空串 = 没落库）：字段恒在，模板不必判 undefined。
   */
  writeNote: string
}

/**
 * 「本次顺手落库了哪些接口级变量」那句话（空串 = 没落库）。
 *
 * 只提**接口级**：这两条路径都不勾 `write_project_vars`，全局桶恒空 ——
 * 为它写一个永不渲染的分支比没有更坏（本项目对「永不渲染的分支」有明确判据）。
 */
function writeNoteOf(data: { written_vars?: Record<string, unknown> | null } | null): string {
  const names = Object.keys(data?.written_vars || {})
  return names.length
    ? tr('stepTestFormat.writtenVars', { list: names.join(tr('stepTestFormat.nameSep')) })
    : ''
}

function headerOf(headers: unknown, name: string): string {
  if (!headers || typeof headers !== 'object') return ''
  const h = headers as Record<string, unknown>
  const hit = Object.keys(h).find((k) => k.toLowerCase() === name)
  return hit ? String(h[hit] ?? '') : ''
}

/**
 * 判定响应体展示形态。
 *
 * 以内容嗅探为主、Content-Type 为辅，顺序不能反：
 * highlightBody 本身就是按文本嗅探着色的（< 开头走 XML、{ / [ 走 JSON），
 * 如果标签按 Content-Type 判，就会出现「徽标写 HTML、实际按 JSON 着色」
 * 的自相矛盾。服务端说 text/html 却发 JSON 的站点并不罕见。
 * Content-Type 只在 body 为空（没内容可嗅探）时用来兜底。
 */
export function detectBodyKind(rawBody: string, contentType: string, isHttp: boolean): TestBodyKind {
  if (!isHttp) return 'json'
  const t = rawBody.trim()
  if (t) {
    if (t.startsWith('{') || t.startsWith('[')) return 'json'
    if (t.startsWith('<')) {
      const head = t.slice(0, 200).toLowerCase()
      return head.includes('<!doctype html') || head.includes('<html') ? 'html' : 'xml'
    }
    return 'text'
  }
  // 空 body：只能问服务端要的是什么
  const ct = contentType.toLowerCase()
  if (ct.includes('json')) return 'json'
  if (ct.includes('html')) return 'html'
  if (ct.includes('xml')) return 'xml'
  return 'text'
}

/** 后端 1MB 截断标记：http_request 结果里的 truncated 字段 */
function httpSummary(result: Record<string, unknown>, kind: TestBodyKind): string {
  const status = result.status
  const ct = headerOf(result.headers, 'content-type')
  const parts: string[] = []
  parts.push(typeof status === 'number' ? String(status) : tr('stepTestFormat.unknownStatus'))
  if (ct) parts.push(ct.split(';')[0].trim())
  parts.push(kind.toUpperCase())
  if (result.truncated === true) parts.push(tr('stepTestFormat.truncatedByBackend'))
  return parts.join(' · ')
}

function dbSummary(result: Record<string, unknown>): string {
  const n = Number(result.row_count)
  const rows = Array.isArray(result.rows) ? result.rows.length : undefined
  const parts = ['JSON']
  if (Number.isFinite(n)) parts.push(tr('stepTestFormat.rowCount', { n }))
  else if (rows !== undefined) parts.push(tr('stepTestFormat.rowCount', { n: rows }))
  return parts.join(' · ')
}

/**
 * 组装一条展示用结果。data 是 runOperation 的响应体
 * （{op_type, result, capture}）；失败时 ok=false 只带错误文案。
 */
export function buildStepTestResult(
  op: BankOperation, stepIdx: number, ms: number,
  data: { op_type?: string; result?: unknown;
          written_vars?: Record<string, unknown> | null } | null,
): StepTestResult {
  const opName = op.name || `#${shortId(op.id)}`
  const result = (data?.result ?? {}) as Record<string, unknown>
  const effectiveType = data?.op_type || op.op_type
  const isHttp = effectiveType === 'http_request' || effectiveType === 'http_call'

  let rawBody: string
  if (isHttp) {
    const b = result.body
    rawBody = typeof b === 'string' ? b : b == null ? '' : JSON.stringify(b, null, 2)
  } else {
    rawBody = JSON.stringify(result, null, 2)
  }

  const contentType = isHttp ? headerOf(result.headers, 'content-type') : ''
  const kind = detectBodyKind(rawBody, contentType, isHttp)

  const truncated = rawBody.length > PREVIEW_HIGHLIGHT_MAX
  return {
    stepIdx,
    opName,
    ok: true,
    ms,
    status: isHttp ? httpSummary(result, kind) : dbSummary(result),
    kind,
    body: truncated ? rawBody.slice(0, PREVIEW_HIGHLIGHT_MAX) : rawBody,
    truncated,
    writeNote: writeNoteOf(data),
  }
}

/** 失败结果：只带错误首句，不整页倾倒（拦截器已弹过 toast） */
export function buildStepTestFailure(
  op: BankOperation, stepIdx: number, ms: number, message: string,
): StepTestResult {
  return {
    stepIdx,
    opName: op.name || `#${shortId(op.id)}`,
    ok: false,
    ms,
    status: tr('stepTestFormat.statusFailed'),
    kind: 'text',
    body: message,
    truncated: false,
    // 失败时后端也可能已经落了库（写回在渲染之后）——但这条路径拿不到响应体
    // （抛异常了），所以只能报空。宁可漏报也不猜：猜一个名单等于编造落库事实。
    writeNote: '',
  }
}
