import { ElMessage } from 'element-plus'
import api, { loadStoredToken } from '@/api/client'
import type { PermissionAction } from '@/api/aiAssistant'
import { currentLocaleTag } from '@/locales'
import { userFacingErrorText } from '@/utils/errorText'
import { sweepUiStateForLogout } from '@/utils/logoutSweep'
import { createSseParser } from '@/utils/sseFrames'

export interface V2FormField {
  name: string
  label_key: string
  control: 'text' | 'textarea' | 'number' | 'select' | 'switch' | 'code' | 'readonly_code'
  required: boolean
  options: Array<string | { value: string | number; label: string }>
  secret: boolean
  readonly: boolean
  value: unknown
  display_value?: string
}

export interface V2TargetField {
  name: string
  label_key: string
  value: string | null
  display_value?: string
}

export interface V2StepForm {
  tool: string
  fields: V2FormField[]
  key_values: Array<{ name: string; label_key: string; value: unknown }>
  targets?: V2TargetField[]
}

export interface V2StepReference {
  op_id: string
  api_id: string | null
  example_id: string | null
  phase: string
  effective: boolean
  name: string
}

export interface V2StepImpact {
  target_type?: string
  target_ids?: string[]
  names?: string[]
  impact_digest?: string
  summary?: Record<string, number>
  references?: V2StepReference[]
  error_code?: string
}

export interface V2Step {
  step_key: string
  tool_name: string
  status: string
  input: Record<string, unknown>
  depends_on: string[]
  output: Record<string, unknown> | null
  error_code: string | null
  error_message?: string | null
  error_message_en?: string | null
  approval_digest: string | null
  impact?: V2StepImpact | null
  grant_mode?: string | null
  attempts: number
  latest_effect_id?: string | null
  can_undo?: boolean
  form?: V2StepForm | null
}

export interface V2Clarification {
  key: string
  prompt: string
  required: boolean
  reason?: string | null
  step_id?: string | null
  field_path?: string | null
  control?: 'text' | 'select' | 'number' | 'switch'
  options?: { value: string | number; label: string }[]
  options_truncated?: boolean
  ready?: boolean
  blocked_by?: string[]
}

export interface V2ReplanError {
  code: string
  message_key: string
}

export interface V2OutlineStep {
  title: string
  description?: string
  tool_hint?: string
}

export interface V2OutlineCheckpoint {
  after_step_index?: number
  title: string
  instruction: string
  action_kind?: 'configure_datasource' | 'upload_asset' | 'external_setup' | 'manual_verify' | 'other'
  resume_goal?: string
  skippable?: boolean
}

export interface V2PlanOutline {
  goal: string
  summary: string
  can_auto_steps: V2OutlineStep[]
  manual_checkpoints: V2OutlineCheckpoint[]
  assumptions: string[]
  questions: string[]
  explicit_project_creation?: boolean
  target_project_id?: string | null
  domains?: string[]
  needs_confirmation?: boolean
  user_feedback_history?: string[]
}

export interface V2PlanProgressEvent {
  stage: string
  message: string
  attempt?: number | null
}

export interface V2RollbackSkippedItem {
  step_key: string
  tool_name: string
  reason: string
  reason_en: string
}

export interface V2RollbackSummary {
  requested: boolean
  undone_count: number
  undone_step_keys: string[]
  skipped: V2RollbackSkippedItem[]
}

export interface V2RollbackPreview {
  can_rollback: boolean
  undoable_step_keys: string[]
  non_undoable_step_keys: string[]
  blocked_reason: string | null
}

export interface V2Task {
  id: string
  request_text: string
  plan: Record<string, unknown>
  goal: string
  summary: string
  status: string
  project_id: string | null
  created_at: string
  updated_at: string
  steps: V2Step[]
  clarifications: V2Clarification[]
  revision?: number
  plan_version?: number
  allowed_actions?: string[]
  rollback_preview?: V2RollbackPreview | null
  rollback?: V2RollbackSummary | null
  outline?: V2PlanOutline | null
  proposed_plan?: Record<string, unknown> | null
  replan_feedback?: string | null
  replan_error?: V2ReplanError | null
}

const WORKFLOW_BASE = '/api/ai/workflows'
const BASE = `${WORKFLOW_BASE}/tasks`

export const AI_TASK_TIMEOUT_MS = 660_000

export async function listV2Tasks(
  conversationId?: string | null,
  options?: { silent?: boolean },
): Promise<V2Task[]> {
  const { data } = await api.get<V2Task[]>(BASE, {
    params: !conversationId ? undefined : { conversation_id: conversationId },
    silent: options?.silent,
  })
  return data
}

export async function getV2Task(id: string, options?: { silent?: boolean }): Promise<V2Task> {
  return (await api.get<V2Task>(`${BASE}/${id}`, { silent: options?.silent })).data
}

export async function cancelV2Task(
  id: string,
  options?: { rollback?: boolean },
): Promise<V2Task> {
  if (options?.rollback) {
    return (await api.post<V2Task>(`${BASE}/${id}/cancel`, { rollback: true })).data
  }
  return (await api.post<V2Task>(`${BASE}/${id}/cancel`)).data
}

export async function undoV2Effect(taskId: string, effectId: string): Promise<V2Task> {
  return (
    await api.post<V2Task>(
      `${BASE}/${taskId}/effects/${encodeURIComponent(effectId)}/undo`,
    )
  ).data
}

export async function approveV2Step(
  taskId: string,
  stepKey: string,
  digest: string,
  options?: { input?: Record<string, unknown>; revision?: number },
): Promise<V2Task> {
  return (await api.post<V2Task>(
    `${BASE}/${taskId}/steps/${encodeURIComponent(stepKey)}/approve`,
    { digest, input: options?.input, revision: options?.revision },
  )).data
}

export async function patchV2StepInput(
  taskId: string,
  stepKey: string,
  input: Record<string, unknown>,
  revision: number,
): Promise<V2Task> {
  return (await api.patch<V2Task>(
    `${BASE}/${taskId}/steps/${encodeURIComponent(stepKey)}/input`,
    { input, revision },
  )).data
}

export async function getV2StepBody(
  taskId: string,
  stepKey: string,
): Promise<{ body: string; truncated: boolean }> {
  return (await api.get(`${BASE}/${taskId}/steps/${encodeURIComponent(stepKey)}/body`)).data
}

type V2PlanResult = Awaited<ReturnType<typeof planV2Task>>

export interface V2SseStreamOptions {
  onProgress?: (ev: V2PlanProgressEvent) => void
  signal?: AbortSignal
  silent?: boolean
}

async function postV2SseStream<T>(
  url: string,
  body: Record<string, unknown>,
  options: V2SseStreamOptions,
): Promise<T> {
  const token = loadStoredToken()
  const headers: Record<string, string> = {
    'Content-Type': 'application/json',
    Accept: 'text/event-stream',
    'Accept-Language': currentLocaleTag(),
  }
  if (token) headers.Authorization = `Bearer ${token}`
  const reportAndThrow = (err: unknown): never => {
    if (!options.silent) {
      ElMessage.error(userFacingErrorText(err))
    }
    throw err
  }
  let res: Response
  try {
    res = await fetch(url, {
      method: 'POST',
      headers,
      signal: options.signal,
      body: JSON.stringify(body),
    })
  } catch (rawErr) {
    if ((rawErr as { name?: string } | null)?.name === 'AbortError') {
      throw rawErr
    }
    const netErr = new Error('Network error') as Error & { code?: string }
    netErr.code = 'ERR_NETWORK'
    return reportAndThrow(netErr)
  }
  if (!res.ok) {
    if (res.status === 401) {
      sweepUiStateForLogout()
      window.location.href = '/login?reason=expired'
      throw new Error('Unauthorized')
    }
    let errData: unknown = null
    try {
      errData = await res.json()
    } catch { /* fallback below */ }
    const err = new Error(`HTTP ${res.status}`) as Error & {
      response?: { status: number; data?: unknown }
    }
    err.response = { status: res.status, data: errData }
    return reportAndThrow(err)
  }
  if (!res.body) {
    return reportAndThrow(new Error('Empty plan stream'))
  }
  const reader = res.body.getReader()
  const decoder = new TextDecoder()
  const parser = createSseParser()
  const state: {
    doneResult: T | null
    streamErr: {
      message?: string
      message_key?: string
      key?: string
      params?: Record<string, unknown>
      message_en?: string
      detail?: unknown
      code?: number | string
      status_code?: number
    } | null
  } = { doneResult: null, streamErr: null }
  const consume = (ev: { event: string; data: string }): boolean => {
    if (ev.event === 'progress') {
      try {
        const parsed = JSON.parse(ev.data) as V2PlanProgressEvent
        options.onProgress?.(parsed)
      } catch { /* ignore malformed progress */ }
      return false
    }
    if (ev.event === 'done') {
      state.doneResult = JSON.parse(ev.data) as T
      return true
    }
    if (ev.event === 'error') {
      try {
        state.streamErr = JSON.parse(ev.data) as typeof state.streamErr
      } catch {
        state.streamErr = { message: ev.data }
      }
      return true
    }
    return false
  }
  try {
    for (;;) {
      const { done, value } = await reader.read()
      if (done) break
      for (const ev of parser.push(decoder.decode(value, { stream: true }))) {
        if (consume(ev)) {
          await reader.cancel().catch(() => {})
          break
        }
      }
      if (state.doneResult || state.streamErr) break
    }
    if (!state.doneResult && !state.streamErr) {
      for (const ev of parser.push(decoder.decode())) {
        if (consume(ev)) break
      }
      for (const ev of parser.flush()) {
        if (consume(ev)) break
      }
    }
  } catch (readErr) {
    if ((readErr as { name?: string } | null)?.name === 'AbortError') {
      throw readErr
    }
    return reportAndThrow(readErr)
  } finally {
    reader.releaseLock?.()
  }
  if (state.streamErr) {
    const errInfo = state.streamErr
    const status = typeof errInfo.status_code === 'number'
      ? errInfo.status_code
      : (errInfo.code === 401 ? 401 : 400)
    if (status === 401) {
      sweepUiStateForLogout()
      window.location.href = '/login?reason=expired'
      throw new Error('Unauthorized')
    }
    const err = new Error(errInfo.message || 'Planning failed') as Error & {
      response?: { status: number; data?: Record<string, unknown> }
    }
    err.response = {
      status,
      data: {
        message: errInfo.message,
        message_key: errInfo.message_key ?? errInfo.key,
        params: errInfo.params,
        message_en: errInfo.message_en,
        detail: errInfo.detail,
      },
    }
    return reportAndThrow(err)
  }
  if (!state.doneResult) {
    return reportAndThrow(new Error('Plan stream ended without result'))
  }
  return state.doneResult
}

async function planV2TaskStream(
  args: Record<string, unknown>,
  options: V2SseStreamOptions,
): Promise<V2PlanResult> {
  return postV2SseStream<V2PlanResult>(
    `${WORKFLOW_BASE}/plan/stream`,
    { ...args, orchestrate: true },
    options,
  )
}

export async function planV2Task(
  args: {
    message: string
    project_id?: string | null
    conversation_id?: string | null
    context?: Record<string, unknown>
    locale?: string
    selected_config_id?: string | null
    image_ids?: string[]
    page_state?: Record<string, unknown> | null
  },
  options?: {
    onProgress?: (ev: V2PlanProgressEvent) => void
    signal?: AbortSignal
  },
): Promise<{
  task: V2Task | null
  conversation_id: string
  plan: Record<string, unknown>
  issues: Array<Record<string, unknown>>
  context_missing?: Array<{ kind: string; name?: string; client_id?: string }>
  generation?: { capability: string; page_kind?: string | null } | null
  permission_denied?: PermissionAction[]
  permission_message?: string | null
  boundary?: string | null
  kind?: 'answer' | 'generate' | 'execute' | 'write' | null
  intent_reason?: string | null
}> {
  if (options?.onProgress) {
    return planV2TaskStream(args as Record<string, unknown>, options)
  }
  return (
    await api.post(`${WORKFLOW_BASE}/plan`, args, {
      timeout: AI_TASK_TIMEOUT_MS,
      signal: options?.signal,
    })
  ).data
}

export async function confirmV2Outline(
  taskId: string,
  payload: { revision: number; feedback?: string; selected_config_id?: string | null; locale?: string },
  options?: V2SseStreamOptions,
): Promise<V2Task> {
  if (options?.onProgress) {
    return postV2SseStream<V2Task>(
      `${BASE}/${taskId}/outline/confirm/stream`,
      payload as Record<string, unknown>,
      options,
    )
  }
  return (await api.post<V2Task>(`${BASE}/${taskId}/outline/confirm`, payload, {
    timeout: AI_TASK_TIMEOUT_MS,
    signal: options?.signal,
    silent: options?.silent,
  })).data
}

export async function reviseV2Outline(
  taskId: string,
  payload: { revision: number; feedback: string; selected_config_id?: string | null; locale?: string },
  options?: V2SseStreamOptions,
): Promise<V2Task> {
  if (options?.onProgress) {
    return postV2SseStream<V2Task>(
      `${BASE}/${taskId}/outline/revise/stream`,
      payload as Record<string, unknown>,
      options,
    )
  }
  return (await api.post<V2Task>(`${BASE}/${taskId}/outline/revise`, payload, {
    timeout: AI_TASK_TIMEOUT_MS,
    signal: options?.signal,
    silent: options?.silent,
  })).data
}

export async function continueV2Checkpoint(
  taskId: string,
  stepKey: string,
  payload: { revision: number; note?: string; selected_config_id?: string | null; locale?: string },
): Promise<V2Task> {
  return (await api.post<V2Task>(
    `${BASE}/${taskId}/checkpoints/${encodeURIComponent(stepKey)}/continue`,
    payload,
    { timeout: AI_TASK_TIMEOUT_MS },
  )).data
}

export async function skipV2Checkpoint(
  taskId: string,
  stepKey: string,
  payload: { revision: number; selected_config_id?: string | null; locale?: string },
): Promise<V2Task> {
  return (await api.post<V2Task>(
    `${BASE}/${taskId}/checkpoints/${encodeURIComponent(stepKey)}/skip`,
    payload,
    { timeout: AI_TASK_TIMEOUT_MS },
  )).data
}

export async function grantV2Step(taskId: string, stepKey: string): Promise<V2Task> {
  return (await api.post<V2Task>(
    `${BASE}/${taskId}/steps/${encodeURIComponent(stepKey)}/grant`,
  )).data
}

export async function runV2TaskStep(taskId: string): Promise<V2Task> {
  return (await api.post<V2Task>(`${BASE}/${taskId}/run`)).data
}

export async function pauseV2Task(id: string): Promise<V2Task> {
  return (await api.post<V2Task>(`${BASE}/${id}/pause`)).data
}

export async function resumeV2Task(id: string): Promise<V2Task> {
  return (await api.post<V2Task>(`${BASE}/${id}/resume`)).data
}

export async function retryV2Step(taskId: string, stepKey: string): Promise<V2Task> {
  return (await api.post<V2Task>(`${BASE}/${taskId}/steps/${encodeURIComponent(stepKey)}/retry`)).data
}

export async function rejectV2Step(
  taskId: string,
  stepKey: string,
  feedback: string,
): Promise<V2Task> {
  return (await api.post<V2Task>(
    `${BASE}/${taskId}/steps/${encodeURIComponent(stepKey)}/reject`,
    { feedback },
  )).data
}

export async function runV2Replan(
  taskId: string,
  options?: { silent?: boolean },
): Promise<V2Task> {
  return (await api.post<V2Task>(
    `${BASE}/${taskId}/replan/run`,
    undefined,
    { silent: options?.silent, timeout: AI_TASK_TIMEOUT_MS },
  )).data
}

export async function confirmV2Replan(taskId: string, revision: number): Promise<V2Task> {
  return (await api.post<V2Task>(
    `${BASE}/${taskId}/replan/confirm`,
    { revision },
  )).data
}

export async function rejectV2Replan(taskId: string): Promise<V2Task> {
  return (await api.post<V2Task>(`${BASE}/${taskId}/replan/reject`)).data
}

export async function updateV2TaskPlan(
  taskId: string,
  plan: Record<string, unknown>,
  revision: number,
): Promise<V2Task> {
  return (await api.put<V2Task>(`${BASE}/${taskId}/plan`, { plan, revision })).data
}

export async function answerV2Clarifications(
  taskId: string,
  answers: Record<string, unknown>,
  revision?: number,
): Promise<V2Task> {
  const body: Record<string, unknown> = { answers }
  if (revision !== undefined) body.revision = revision
  return (await api.post<V2Task>(`${BASE}/${taskId}/clarifications`, body)).data
}
