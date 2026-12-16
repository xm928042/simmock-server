/**
 * `${…}` 悬浮预览的**唯一实现**（VarInput 的 Monaco/plain 两支与 VarTextArea 共用）。
 *
 * 从 `components/workbench/VarInput.vue` **搬出**，不是复制。
 * 这段逻辑同时承担三件事：300ms 防抖、成功/失败分档 TTL 缓存、错误文案归一。
 * 三个消费点各抄一份的话，任一处漏了 `api_id` 都只在「换接口后 hover 显示旧值」
 * 这种边角上暴露，而且不报错 —— 所以：
 * 缓存键（`hoverCacheKey`）是本文件的唯一实现，必须含
 * `projectId + apiId + expression`（与 ctx 哈希、接口名册拼串）；
 * 请求参数映射（`projectId` / `apiId` → `tryExpression`）也只在这里。
 */
import { i18n } from '../locales/index.ts'
import { specificErrorText, templateErrorText } from '../utils/errorText'
import { tryExpression } from './template'
import type { RequestCtx } from './template'

const HOVER_OK_TTL = 30000
const HOVER_FAIL_TTL = 10000
const HOVER_CACHE_MAX = 200

export interface PreviewEntryResult {
  /** 已本地化的一行预览文案（成功是「类型 X：值」，失败是「CODE · 原因」）。 */
  text: string
  /** 复制按钮要写进剪贴板的原文（失败时与 text 相同）。 */
  copyText: string
}

interface HoverCacheEntry { t: number; ttl: number; text: string; copyText: string }

const hoverCache = new Map<string, HoverCacheEntry>()
const hoverPending = new Map<string, Promise<PreviewEntryResult>>()

function tr(key: string, named?: Record<string, unknown>): string {
  return i18n.global.t(key, named ?? {}) as string
}

function stableStringify(v: unknown): string {
  if (v === null || typeof v !== 'object') return JSON.stringify(v) ?? ''
  if (Array.isArray(v)) return '[' + v.map(stableStringify).join(',') + ']'
  const o = v as Record<string, unknown>
  return '{' + Object.keys(o).sort().map((k) => JSON.stringify(k) + ':' + stableStringify(o[k])).join(',') + '}'
}

function djb2(s: string): string {
  let h = 5381
  for (let i = 0; i < s.length; i++) h = ((h << 5) + h + s.charCodeAt(i)) >>> 0
  return h.toString(36)
}

/**
 * 缓存键。**三个维度缺一不可**：
 *   - `projectId`：换项目后 `vars.global.*` 是另一批变量；
 *   - `apiId`：换接口后 `vars.interface.*` 是另一批持久值（漏它会显示上一个接口的值）；
 *   - `inner` + ctx 哈希：表达式或请求上下文变了，结果当然不同。
 * interfaceVars 拼串沿用旧实现：名册变化会让 hover 分类措辞变化，一并失效更稳。
 */
export function hoverCacheKey(
  inner: string,
  requestCtx: unknown,
  interfaceVars: string[] | undefined,
  projectId?: string | null,
  apiId?: string | null,
): string {
  let ctxHash = '0'
  try { ctxHash = djb2(stableStringify(requestCtx || {})) } catch { ctxHash = '0' }
  return inner + '|' + (interfaceVars || []).join(',') + '|' + (projectId ?? '-') + '|' + (apiId ?? '-') + '|' + ctxHash
}

function hoverCacheSet(key: string, entry: HoverCacheEntry) {
  if (hoverCache.has(key)) {
    hoverCache.delete(key)
  } else if (hoverCache.size >= HOVER_CACHE_MAX) {
    const oldest = hoverCache.keys().next()
    if (!oldest.done) hoverCache.delete(oldest.value)
  }
  hoverCache.set(key, entry)
}

/**
 * 预览一个 `${…}` 表达式的值（300ms 防抖 + TTL 缓存 + 同键请求合并）。
 * 失败只体现在返回值里，不抛给调用方 —— hover/浮层不该阻断编辑。
 */
export function previewEntry(
  inner: string,
  requestCtx: Record<string, any> | RequestCtx | undefined,
  interfaceVars: string[] | undefined,
  projectId?: string | null,
  apiId?: string | null,
): Promise<PreviewEntryResult> {
  const key = hoverCacheKey(inner, requestCtx, interfaceVars, projectId, apiId)
  const hit = hoverCache.get(key)
  if (hit && Date.now() - hit.t < hit.ttl) {
    hoverCache.delete(key)
    hoverCache.set(key, hit)
    return Promise.resolve({ text: hit.text, copyText: hit.copyText })
  }
  const pending = hoverPending.get(key)
  if (pending) return pending
  const p = new Promise<PreviewEntryResult>((resolve) => {
    setTimeout(async () => {
      hoverPending.delete(key)
      try {
        const { data } = await tryExpression({
          expression: inner.trim(),
          request: (requestCtx || undefined) as RequestCtx | undefined,
          projectId,
          apiId,
        })
        let text: string
        let copyText: string
        if (data.ok) {
          const v = typeof data.value === 'string' ? data.value : JSON.stringify(data.value)
          text = tr('varInput.previewType', { type: data.type ?? 'unknown', value: v })
          copyText = v ?? ''
        } else {
          // 错误态保留单行（含 code），只浮层显示。
          // ⚠️ 不能直接读 `data.error.message`：英文界面要的是 `message_en`
          // （带变量名/表达式片段的文案由后端随错误发）。取法统一走
          // `templateErrorText`（目录键 → message_en → 中文），
          // 与 errorText.ts 的契约一致。
          text = `${data.error?.code ?? 'ERROR'}${tr('common.sep.label')}`
            + (templateErrorText(data.error) || tr('varInput.unknownError'))
          copyText = text
        }
        hoverCacheSet(key, { t: Date.now(), ttl: data.ok ? HOVER_OK_TTL : HOVER_FAIL_TTL, text, copyText })
        resolve({ text, copyText })
      } catch (e: any) {
        // `e.message` 是 axios 引擎英文，不能拼进提示（P2-6）
        // 有具体原因才加「请求失败：」前缀；否则直接用通用文案。
        // 原来写的是 tr('varInput.requestFailed', { msg: userFacingErrorText(e) })，而
        // userFacingErrorText 自身兜底就是「请求失败，请稍后再试」→ 显示成
        // 「请求失败：请求失败，请稍后再试」。
        const specific = specificErrorText(e)
        const text = specific
          ? tr('varInput.requestFailed', { msg: specific })
          : tr('errors.request.failed')
        hoverCacheSet(key, { t: Date.now(), ttl: HOVER_FAIL_TTL, text, copyText: text })
        resolve({ text, copyText: text })
      }
    }, 300)
  })
  hoverPending.set(key, p)
  return p
}
