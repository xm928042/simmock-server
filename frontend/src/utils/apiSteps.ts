/**
 * Canonical `ScenarioStepSpec` helpers shared by API editors and unit tests.
 * Pure module (zero Vue/Element Plus imports) for Node `--experimental-strip-types`.
 */
import type { ApiStep, ScenarioStepKind } from '../api/apis.ts'

export interface BankOpRefLike {
  id: string
  key?: string
  set_slug?: string
  name: string
  op_type?: string
}

const VALID_STEP_KINDS = new Set<ScenarioStepKind>(['api_call', 'bank_op', 'set_var', 'delay'])

function asRecord(v: unknown): Record<string, unknown> | null {
  return v && typeof v === 'object' && !Array.isArray(v)
    ? (v as Record<string, unknown>)
    : null
}

function asNonEmptyString(v: unknown): string | undefined {
  if (typeof v !== 'string') return undefined
  const s = v.trim()
  return s.length > 0 ? s : undefined
}

/**
 * Normalizes raw step arrays returned by the backend into `ApiStep[]` without dropping
 * valid `ScenarioStepSpec` entries that omit legacy `op_id`.
 */
export function normalizeApiSteps(raw: unknown): ApiStep[] {
  if (!Array.isArray(raw)) return []
  const out: ApiStep[] = []
  for (let idx = 0; idx < raw.length; idx += 1) {
    const r = asRecord(raw[idx])
    if (!r) continue

    const rawKind = asNonEmptyString(r.kind)?.toLowerCase()
    const opId = asNonEmptyString(r.op_id)
    const opKey = asNonEmptyString(r.operation_key)
    const opSetSlug = asNonEmptyString(r.operation_set_slug)
    const varName = asNonEmptyString(r.var_name)
    const apiKey = asNonEmptyString(r.api_key)

    let kind: ScenarioStepKind
    if (rawKind && VALID_STEP_KINDS.has(rawKind as ScenarioStepKind)) {
      kind = rawKind as ScenarioStepKind
    } else if (opId || opKey) {
      kind = 'bank_op'
    } else if (varName) {
      kind = 'set_var'
    } else if (typeof r.delay_ms === 'number' && Number.isFinite(r.delay_ms)) {
      kind = 'delay'
    } else if (apiKey) {
      kind = 'api_call'
    } else {
      continue
    }

    // Reject incomplete bank_op / set_var entries that have neither canonical nor legacy refs.
    if (kind === 'bank_op' && !opKey && !opId) continue
    if (kind === 'set_var' && !varName) continue

    const step: ApiStep = {
      id: asNonEmptyString(r.id) ?? `step_${idx + 1}`,
      kind,
    }
    if (opKey) step.operation_key = opKey
    if (opSetSlug) step.operation_set_slug = opSetSlug
    if (opId) step.op_id = opId
    if (varName) step.var_name = varName
    if ('value' in r && r.value !== undefined) step.value = r.value
    const targetSetSlug = asNonEmptyString(r.target_set_slug)
    if (targetSetSlug) step.target_set_slug = targetSetSlug
    if (typeof r.delay_ms === 'number' && Number.isFinite(r.delay_ms) && r.delay_ms >= 0) {
      step.delay_ms = Math.round(r.delay_ms)
    }
    if ('override_body' in r && r.override_body !== undefined) {
      step.override_body = r.override_body
    }
    if (apiKey) step.api_key = apiKey
    if (Array.isArray(r.extract)) step.extract = [...r.extract]
    if (Array.isArray(r.assertions)) step.assertions = [...r.assertions]
    if (r.required === false) step.required = false
    if (r.fallback && typeof r.fallback === 'object' && !Array.isArray(r.fallback)) {
      step.fallback = { ...(r.fallback as Record<string, unknown>) }
    }
    const t = Number(r.timeout_ms)
    if (Number.isFinite(t) && t >= 100 && t <= 30_000) step.timeout_ms = Math.round(t)
    out.push(step)
  }
  return out
}

/** Matches a `bank_op` step to its operation record by `(operation_set_slug, operation_key)` or legacy `op_id`. */
export function resolveStepBankOp<T extends BankOpRefLike>(
  step: Pick<ApiStep, 'op_id' | 'operation_key' | 'operation_set_slug'>,
  ops: readonly T[],
): T | undefined {
  const opKey = step.operation_key?.trim()
  const opSet = step.operation_set_slug?.trim() || 'global'
  if (opKey) {
    const exact = ops.find((o) => o.key === opKey && (o.set_slug || 'global') === opSet)
    if (exact) return exact
    if (!step.operation_set_slug) {
      const byKey = ops.find((o) => o.key === opKey)
      if (byKey) return byKey
    }
  }
  if (step.op_id) {
    return ops.find((o) => o.id === step.op_id)
  }
  return undefined
}

/** Updates a step in place (or creates a new step object) referencing `op` via canonical `operation_key` + `operation_set_slug`. */
export function assignBankOpToStep(step: ApiStep, op: BankOpRefLike): void {
  step.kind = 'bank_op'
  if (!step.id?.trim()) step.id = `step_${Math.random().toString(36).slice(2, 8)}`
  if (op.key?.trim()) {
    step.operation_key = op.key.trim()
    step.operation_set_slug = op.set_slug?.trim() || 'global'
    delete step.op_id
  } else {
    step.op_id = op.id
  }
}

/** Builds a new canonical `bank_op` `ScenarioStepSpec` from a Data Bank operation. */
export function createBankOpStep(op: BankOpRefLike, idx: number, timeoutMs = 10_000): ApiStep {
  const step: ApiStep = {
    id: `step_${idx + 1}_${Math.random().toString(36).slice(2, 6)}`,
    kind: 'bank_op',
    extract: [],
    assertions: [],
    timeout_ms: timeoutMs,
  }
  assignBankOpToStep(step, op)
  return step
}

/** Formats `<set_slug> / <op_name>` label for operation dropdowns in step editors. */
export function formatBankOpStepLabel(op: BankOpRefLike): string {
  return `${op.set_slug || 'global'} / ${op.name}`
}

/** Returns a stable display identifier for a missing/unresolved step reference. */
export function stepMissingRefLabel(step: Pick<ApiStep, 'operation_key' | 'operation_set_slug' | 'op_id'>): string {
  if (step.operation_key) {
    return `${step.operation_set_slug || 'global'} / ${step.operation_key}`
  }
  return step.op_id || ''
}
