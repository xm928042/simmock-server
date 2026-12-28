/**
 * 数据银行操作弹窗：一次性 draft（AI 卡片 handoff）消费计划的纯函数。
 *
 * 判据与字段映射都收在这里：旧 C8 的 SQL / suggestions 六类边界、的整单
 * prefill 覆盖确认、七字段 dirty 指纹。组件只做编排，不得内联第二份判据。
 *
 * cd frontend && node --experimental-strip-types scripts/bank-op-draft-apply.test.mts
 * cd frontend && node --experimental-strip-types scripts/bank-op-draft-race.test.mts
 * cd frontend && node --experimental-strip-types scripts/bank-op-page-state.test.mts
 * cd frontend && npm test
 * ===========================================================================
 */
import { needsOverwriteConfirm, planCaptureMerge, type CaptureSuggestion } from './bankOpFormApply.ts'
import type { BankOpHandoffPayload, BankOpPrefillFields } from '../stores/assistantHandoff.ts'

/** 一次性 handoff 消费结果：false=未落表/失败，'cancelled'=用户取消覆盖确认。 */
export type BankOpDraftConsumeResult = boolean | 'cancelled'

/** apply 失败原因：取消与真正失败必须可区分，不能把用户取消报成 prefill_failed。 */
export function bankOpApplyFailureReason(
  result: BankOpDraftConsumeResult,
): 'cancelled' | 'prefill_failed' | null {
  if (result === true) return null
  return result === 'cancelled' ? 'cancelled' : 'prefill_failed'
}

export interface BankOpFormSnapshot {
  name?: string | null
  datasource_id?: string | null
  sql_text?: string | null
  timeout_ms?: number | null
  max_rows?: number | null
  description?: string | null
  captureRules?: Array<Record<string, unknown>> | null
}

export interface BankOpDraftApplyInput {
  currentSql: string | null | undefined
  draft: BankOpHandoffPayload | null
  readonly: boolean
  consumed: boolean
  existingVars?: string[]
  confirmed?: boolean
  /** 整单 fields 的当前表单快照；缺省时按空表单处理。 */
  currentForm?: BankOpFormSnapshot | null
  /**
   * 作者原文的 payload.fields：显式 null 判据必须看「作者写没写
   * 这个键」，不能看归一化结果 —— 归一把缺失键变成默认值，缺 description 的载荷
   * 会被误判成「显式清空」。传了才启用显式 null 判据；缺省（旧调用方）行为不变。
   */
  rawFields?: Record<string, unknown> | null
}

/** 建议行保留 regex/scope；旧 C8 的两键建议仍只产出两键，零回归。 */
export interface BankOpDraftRule {
  var: string
  path: string
  regex?: string
  scope?: 'global'
  target_set_slug?: string
}

export interface BankOpDraftApplyPlan {
  nextSql?: string
  nextFields?: BankOpPrefillFields
  overwriteFields?: string[]
  needsConfirm: boolean
  addRules: BankOpDraftRule[]
  skipReason: 'readonly' | 'consumed' | 'no_draft' | null
  focusCapture: boolean
  conflictNames: string[]
  invalidNames: string[]
  datasourceId?: string
}

const SCALAR_FIELDS = ['name', 'datasource_id', 'sql_text', 'timeout_ms', 'max_rows', 'description'] as const
const FIELD_LABELS: Record<string, string> = {
  name: 'aiAssistant.form.bankOp.name',
  datasource_id: 'aiAssistant.form.bankOp.datasource',
  sql_text: 'aiAssistant.form.bankOp.sql',
  timeout_ms: 'aiAssistant.form.bankOp.timeout',
  max_rows: 'aiAssistant.form.bankOp.maxRows',
  description: 'aiAssistant.form.bankOp.description',
  capture_rules: 'aiAssistant.form.bankOp.captureRules',
}

/** 不含 uid 的七字段稳定指纹；键序固定，规则数组按 normalizeRule 同一真源归一。 */
export function bankOpFormFingerprint(form: BankOpFormSnapshot | null | undefined): string {
  const rules = (form?.captureRules ?? []).map((r) => normalizeRule(r as never))
  return JSON.stringify({
    name: form?.name ?? '',
    datasource_id: form?.datasource_id ?? null,
    sql_text: form?.sql_text ?? '',
    timeout_ms: form?.timeout_ms ?? null,
    max_rows: form?.max_rows ?? null,
    description: form?.description ?? null,
    captureRules: rules,
  })
}

/** prefill fields 归一化；未知字段不会进入表单白名单。 */
export function bankOpPrefillPayload(value: unknown): BankOpPrefillFields {
  const f = (value && typeof value === 'object' ? value : {}) as Record<string, unknown>
  const rules = Array.isArray(f.capture_rules) ? f.capture_rules : []
  return {
    name: typeof f.name === 'string' ? f.name : '',
    datasource_id: typeof f.datasource_id === 'string' ? f.datasource_id : '',
    sql_text: typeof f.sql_text === 'string' ? f.sql_text : '',
    timeout_ms: typeof f.timeout_ms === 'number' ? f.timeout_ms : 0,
    max_rows: typeof f.max_rows === 'number' ? f.max_rows : 0,
    description: typeof f.description === 'string' ? f.description : null,
    capture_rules: rules.filter((x) => !!x && typeof x === 'object').map((x) => {
      const r = x as Record<string, unknown>
      const rule: BankOpPrefillFields['capture_rules'][number] = {
        var: typeof r.var === 'string' ? r.var : '',
      }
      if (typeof r.path === 'string') rule.path = r.path
      if (typeof r.regex === 'string' || r.regex === null) rule.regex = r.regex
      if (r.scope === 'global') rule.scope = 'global'
      if (typeof r.target_set_slug === 'string' && r.target_set_slug.trim()) {
        rule.target_set_slug = r.target_set_slug.trim()
      }
      return rule
    }),
  }
}

/** 确认框只列字段名（i18n key，不拼 HTML），供组件调用 t()。 */
export function bankOpFieldLabels(fields: string[]): string[] {
  return fields.map((f) => FIELD_LABELS[f] ?? `aiAssistant.form.bankOp.${f}`)
}

function isEmpty(v: unknown): boolean {
  return v === null || v === undefined || v === ''
}

/**
 * capture_rules 归一：唯一真源，current/incoming/fingerprint
 * 共用 —— **以 `global` 布尔为准**，绝不读陈旧 `scope` 键。用户取消 global 后
 * 表单行可能是 `global:false` + `scope:'global'` 残留并存，按 scope 归一会把
 * 同值 prefill 误判成「无变化」不弹确认，写回时 `global:true` 静默复活。
 */
function normalizeRule(r: { var?: unknown; path?: unknown; regex?: unknown; global?: unknown; scope?: unknown }): { var: string; path: string; regex: string; global: boolean } {
  return {
    var: typeof r.var === 'string' ? r.var : '',
    path: typeof r.path === 'string' ? r.path : '',
    regex: typeof r.regex === 'string' ? r.regex : '',
    // 归一口径的单一真源：`global` 布尔缺省时读 scope（prefill 载荷与旧后端行
    // 只有 scope:'global'，没有布尔正主）；布尔存在时以布尔为准 —— scope 是
    // 陈旧残留（用户取消 global 后 `global:false` + `scope:'global'` 并存），
    // 绝不能反向复活。
    global: r.global === undefined ? r.scope === 'global' : r.global === true,
  }
}

function currentRules(form: BankOpFormSnapshot | null | undefined): string {
  return JSON.stringify((form?.captureRules ?? []).map(normalizeRule))
}

/** prefill 规则与表单快照用同一归一真源，避免同值也弹覆盖确认。 */
function incomingRules(fields: BankOpPrefillFields): string {
  return JSON.stringify(fields.capture_rules.map(normalizeRule))
}

/** 可空字段：显式 null 表示清空，缺省/'' 才表示无内容不覆盖。 */
const EXPLICIT_NULL_FIELDS = new Set<string>(['description'])

/** 空值不覆盖当前非空值；非空且不同才列进覆盖确认。 */
function planFields(
  fields: BankOpPrefillFields,
  form: BankOpFormSnapshot | null | undefined,
  rawFields?: Record<string, unknown>,
): { nextFields: BankOpPrefillFields; overwriteFields: string[] } {
  const next = { ...fields, capture_rules: fields.capture_rules.map((r) => ({ ...r })) }
  const overwrite: string[] = []
  for (const key of SCALAR_FIELDS) {
    const incoming = fields[key]
    const current = form?.[key]
    const explicitNull = !!rawFields
      && Object.prototype.hasOwnProperty.call(rawFields, key)
      && rawFields[key] === null
      && EXPLICIT_NULL_FIELDS.has(key)
    if (explicitNull) {
      // 显式 null 是「清空」指令：next 保持 null；当前非空时必须让用户确认。
      if (!isEmpty(current)) overwrite.push(key)
    } else if (explicitNull === false && rawFields !== undefined && isEmpty(incoming)
      && Object.prototype.hasOwnProperty.call(rawFields, key) === false) {
      // 作者原文缺这个键：不是清空指令，也不该把归一默认值写进表单。
      if (!isEmpty(current)) (next as unknown as Record<string, unknown>)[key] = current
    } else if (isEmpty(incoming)) {
      if (!isEmpty(current)) (next as unknown as Record<string, unknown>)[key] = current
    } else if (!isEmpty(current) && incoming !== current) {
      overwrite.push(key)
    }
  }
  const currentRuleKey = currentRules(form)
  if (currentRuleKey !== '[]'
    && (fields.capture_rules.length === 0 || incomingRules(fields) !== currentRuleKey)) {
    overwrite.push('capture_rules')
  }
  return { nextFields: next, overwriteFields: overwrite }
}

export function planBankOpDraftApply(input: BankOpDraftApplyInput): BankOpDraftApplyPlan {
  const plan: BankOpDraftApplyPlan = {
    needsConfirm: false,
    addRules: [],
    skipReason: null,
    focusCapture: false,
    conflictNames: [],
    invalidNames: [],
  }
  if (input.readonly) { plan.skipReason = 'readonly'; return plan }
  if (input.consumed) { plan.skipReason = 'consumed'; return plan }
  const draft = input.draft
  if (!draft) { plan.skipReason = 'no_draft'; return plan }

  // 整单 fields 是另一条通道：不与旧 SQL/suggestions 判据混流。
  if (draft.fields) {
    const fields = bankOpPrefillPayload(draft.fields)
    // P1-2：显式 null 只认调用方传进来的作者原文（input.rawFields），
    // 绝不拿归一化结果当原文 —— 归一把缺失键变成默认值，会把「没写 description」
    // 误判成「显式清空」。没传原文就不启用显式 null 判据（归一后的 null 当空值）。
    const rawFields = input.rawFields ?? undefined
    const { nextFields, overwriteFields } = planFields(fields, input.currentForm, rawFields)
    if (overwriteFields.length) {
      plan.overwriteFields = overwriteFields
      plan.needsConfirm = true
      if (input.confirmed === false) return plan
      if (input.confirmed !== true) return plan
    }
    plan.nextFields = nextFields
    return plan
  }

  const existing = (input.existingVars ?? []).map((v) => ({ var: v }))
  const merge = planCaptureMerge(existing, draft.suggestions)
  // planCaptureMerge 归一后只保留 var/path；扩展字段从作者原文按 var/path 逐条补齐，
  // 判重与非法行仍由 planCaptureMerge 单一真源裁决。
  const sourceRows = (Array.isArray(draft.suggestions) ? draft.suggestions : []) as unknown[]
  const rules: BankOpDraftRule[] = merge.rows
    .filter((r) => r.action === 'add')
    .map((r) => {
      const raw = sourceRows.find((x) => {
        if (!x || typeof x !== 'object' || Array.isArray(x)) return false
        const o = x as Record<string, unknown>
        return (typeof o.var === 'string' ? o.var.trim() : '') === r.var
          && (typeof o.path === 'string' ? o.path.trim() : '') === r.path
      }) as Record<string, unknown> | undefined
      const out: BankOpDraftRule = { var: r.var, path: r.path }
      if (raw && typeof raw.regex === 'string' && raw.regex !== '') out.regex = raw.regex
      // toFormCaptureRules 的同一判据：只有字面量 global 才是全局，不能静默降级。
      if (raw?.scope === 'global') out.scope = 'global'
      return out
    })
  plan.conflictNames = merge.conflictNames
  plan.invalidNames = merge.invalidNames

  const incoming = draft.sql ?? ''
  if (needsOverwriteConfirm(input.currentSql, incoming)) {
    if (input.confirmed === false) { plan.needsConfirm = true; return plan }
    if (input.confirmed !== true) { plan.needsConfirm = true; return plan }
    plan.needsConfirm = true
  }
  if (incoming.trim() !== '') plan.nextSql = incoming
  if (draft.operation_id == null && draft.datasource_id != null) {
    plan.datasourceId = draft.datasource_id
  }
  plan.addRules = rules
  plan.focusCapture = true
  return plan
}

/** 供类型检查用：CaptureSuggestion 与 handoff.suggestions 的元素同构。 */
export type { CaptureSuggestion }
