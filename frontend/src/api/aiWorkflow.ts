/**
 * AI 工作流引擎与动作票据接口封装（无版本路径 `/api/ai/...` 与 `/api/users/me/...`）。
 */
import type { AxiosRequestConfig } from 'axios'
import api from './client'

export type AiApiFormat = 'openai_chat' | 'openai_responses'
export type AiProbeMode = 'auto' | 'models_only' | 'completion_only'

export interface AiProviderConfigDto {
  id: string
  scope: 'system' | 'personal'
  owner_user_id: string | null
  name: string
  base_url: string
  model: string
  timeout_s: number
  max_tokens: number | null
  context_window: number | null
  probe_mode: AiProbeMode
  api_format: AiApiFormat
  proxy_url: string | null
  is_enabled: boolean
  thinking_meta: Record<string, unknown> | null
  input_price_per_1m: number | null
  output_price_per_1m: number | null
  remark: string
  is_default: boolean
  default_all: boolean
  supports_vision: boolean
  has_key: boolean
  user_grant_count: number
  created_at: string
  updated_at: string
}

export interface UpsertAiConfigPayload {
  name: string
  base_url: string
  model: string
  api_key?: string
  timeout_s?: number
  max_tokens?: number | null
  context_window?: number | null
  probe_mode?: AiProbeMode
  api_format?: AiApiFormat
  proxy_url?: string | null
  is_enabled?: boolean
  default_all?: boolean
  supports_vision?: boolean
  input_price_per_1m?: number | null
  output_price_per_1m?: number | null
  remark?: string
}

export interface AiUsageItemDto {
  id: string
  user_id: string
  project_id: string | null
  conversation_id: string | null
  ai_config_id: string | null
  model: string
  prompt_tokens: number
  completion_tokens: number
  total_tokens: number
  cost_usd: number | null
  latency_ms: number | null
  created_at: string
}

export interface AiUsageListResponse {
  items: AiUsageItemDto[]
  summary: {
    prompt_tokens: number
    completion_tokens: number
    total_tokens: number
    total_cost_usd: number
  }
}

export interface AiPermissionsDto {
  allow_create: boolean
  allow_update: boolean
  allow_delete: boolean
  allow_datasource_query: boolean
}

export interface AiConversationDto {
  id: string
  project_id: string | null
  user_id: string | null
  scope: string
  kind: string
  title: string
  selected_config_id: string | null
  op_id: string | null
  created_at: string
  updated_at: string
}

export interface AiMessageDto {
  id: string
  role: 'user' | 'assistant' | 'system'
  content: string
  meta: Record<string, unknown> | null
  context: Record<string, unknown> | null
  ai_config_id: string | null
  created_at: string
}

export type DirectActionKind = 'template' | 'project' | 'delete' | 'sql'
export type DeleteTargetType = 'api' | 'example' | 'bank_operation' | 'directory'

export interface DirectActionPreviewRequest {
  conversation_id: string
  kind: DirectActionKind
  project_id?: string
  example_id?: string
  response_body?: string
  code?: string
  name?: string
  description?: string
  target_type?: DeleteTargetType
  target_ids?: string[]
  sql_text?: string
  datasource_id?: string
  operation_id?: string
}

export interface DirectActionPreviewResponse {
  requires_grant: boolean
  payload_digest: string
  target?: Record<string, unknown>
  targets?: Array<Record<string, unknown>>
  form?: Record<string, unknown>
  before?: unknown
  after?: unknown
  creating?: boolean
  recoverable?: boolean
}

export interface AiActionListItemDto {
  id: string
  conversation_id: string | null
  project_id: string | null
  capability: string
  action_type: string
  status: string
  target_type: string
  target_id: string | null
  payload_digest: string
  applied_at: string | null
  undone_at: string | null
  created_at: string
}

export interface PlannedStepInputDto {
  step_key: string
  tool_name: string
  input: Record<string, unknown>
  depends_on: string[]
}

export interface ClarificationItemDto {
  key: string
  prompt: string
  required: boolean
  step_id: string | null
  field_path: string | null
  answered: boolean
  answer: unknown
}

export interface WorkflowStepDto {
  id: string
  step_key: string
  tool_name: string
  input: Record<string, unknown>
  depends_on: string[]
  status: string
  approval_digest: string | null
  approved_at: string | null
  output: Record<string, unknown> | null
  error_code: string | null
  error_detail: string | null
  attempts: number
  impact_digest: string | null
  grant_mode: 'per_action' | 'session_grantable'
  has_body: boolean
}

export interface WorkflowEffectDto {
  id: string
  effect_identity: string
  task_id: string
  step_key: string
  effect_ordinal: number
  generation: number
  tool_name: string
  input_digest: string
  state: string
  attempt_no: number
  scope_epoch: number | null
  reconcile_kind: string | null
  approval_record_id: string | null
  effect_scope_key: string
  user_id: string
  conversation_id: string | null
  dispatched_at: string | null
  finished_at: string | null
  created_at: string
  updated_at: string
}

export interface EffectScopeDto {
  id: string
  user_id: string
  effect_scope_key: string
  active_effect_id: string | null
  epoch: number
  state_version: number
  updated_at: string
}

export interface WorkflowTaskDto {
  id: string
  conversation_id: string | null
  project_id: string | null
  request_text: string
  goal: string
  summary: string
  plan: Record<string, unknown>
  outline: unknown
  clarifications: ClarificationItemDto[]
  plan_version: number
  revision: number
  status: string
  cancel_requested: boolean
  pause_requested: boolean
  proposed_plan: Record<string, unknown> | null
  proposed_revision: number | null
  replan_feedback: string | null
  replan_error: unknown
  replan_target_key: string | null
  allowed_actions: string[]
  steps: WorkflowStepDto[]
  effects: WorkflowEffectDto[]
  effect_scopes: EffectScopeDto[]
  completed_at: string | null
  created_at: string
  updated_at: string
}

export interface PlanWorkflowRequest {
  message: string
  project_ref?: string
  project_id?: string
  conversation_id?: string
  two_stage?: boolean
  goal?: string
  summary?: string
  steps?: PlannedStepInputDto[]
  clarifications?: Array<{
    key: string
    prompt: string
    required?: boolean
    step_id?: string
    field_path?: string
  }>
}

export interface PlanWorkflowResponse {
  task: WorkflowTaskDto
  conversation_id: string | null
  plan: Record<string, unknown>
  issues: unknown[]
}

function enc(val: string | number): string {
  return encodeURIComponent(String(val))
}

export function resolveProjectSummary(projectRef: string, config?: AxiosRequestConfig) {
  return api.get<{ project: { id: string; code: string; name: string } }>(
    `/api/projects/${enc(projectRef)}`,
    config,
  )
}

/* ---------- 供应商与用量 ---------- */

export function listSystemAiConfigs(config?: AxiosRequestConfig) {
  return api.get<AiProviderConfigDto[]>('/api/ai/providers', config)
}

export function createSystemAiConfig(payload: UpsertAiConfigPayload, config?: AxiosRequestConfig) {
  return api.post<AiProviderConfigDto>('/api/ai/providers', payload, config)
}

export function updateSystemAiConfig(
  configId: string,
  payload: Partial<UpsertAiConfigPayload>,
  config?: AxiosRequestConfig,
) {
  return api.patch<AiProviderConfigDto>(`/api/ai/providers/${enc(configId)}`, payload, config)
}

export function deleteSystemAiConfig(configId: string, config?: AxiosRequestConfig) {
  return api.delete<{ deleted: boolean }>(`/api/ai/providers/${enc(configId)}`, config)
}

export function testSystemAiConfig(configId: string, config?: AxiosRequestConfig) {
  return api.post<Record<string, unknown>>(`/api/ai/providers/${enc(configId)}/test`, {}, config)
}

export function listPersonalAiConfigs(config?: AxiosRequestConfig) {
  return api.get<AiProviderConfigDto[]>('/api/users/me/ai-configs', config)
}

export function createPersonalAiConfig(payload: UpsertAiConfigPayload, config?: AxiosRequestConfig) {
  return api.post<AiProviderConfigDto>('/api/users/me/ai-configs', payload, config)
}

export function updatePersonalAiConfig(
  configId: string,
  payload: Partial<UpsertAiConfigPayload>,
  config?: AxiosRequestConfig,
) {
  return api.patch<AiProviderConfigDto>(`/api/users/me/ai-configs/${enc(configId)}`, payload, config)
}

export function deletePersonalAiConfig(configId: string, config?: AxiosRequestConfig) {
  return api.delete<{ deleted: boolean }>(`/api/users/me/ai-configs/${enc(configId)}`, config)
}

export function testPersonalAiConfig(configId: string, config?: AxiosRequestConfig) {
  return api.post<Record<string, unknown>>(`/api/users/me/ai-configs/${enc(configId)}/test`, {}, config)
}

export function setDefaultAiConfig(configId: string, config?: AxiosRequestConfig) {
  return api.put<{ default_ai_config_id: string }>('/api/users/me/ai-config', { config_id: configId }, config)
}

export function listAiUsage(projectRef?: string, config?: AxiosRequestConfig) {
  const qs = projectRef ? `?project_ref=${enc(projectRef)}` : ''
  return api.get<AiUsageListResponse>(`/api/ai/usage${qs}`, config)
}

/* ---------- 权限与会话 ---------- */

export function getAiPermissions(config?: AxiosRequestConfig) {
  return api.get<AiPermissionsDto>('/api/ai/assistant/permissions', config)
}

export function updateAiPermissions(payload: AiPermissionsDto, config?: AxiosRequestConfig) {
  return api.put<AiPermissionsDto>('/api/ai/assistant/permissions', payload, config)
}

export function getAssistantRuntimeConfig(config?: AxiosRequestConfig) {
  return api.get<Record<string, unknown>>('/api/ai/assistant/config', config)
}

export function listConversations(projectRef?: string, config?: AxiosRequestConfig) {
  const qs = projectRef ? `?project_ref=${enc(projectRef)}` : ''
  return api.get<AiConversationDto[]>(`/api/ai/assistant/conversations${qs}`, config)
}

export function createConversation(
  payload: { project_ref?: string; title?: string },
  config?: AxiosRequestConfig,
) {
  return api.post<AiConversationDto>('/api/ai/assistant/conversations', payload, config)
}

export function renameConversation(convId: string, title: string, config?: AxiosRequestConfig) {
  return api.patch<AiConversationDto>(`/api/ai/assistant/conversations/${enc(convId)}`, { title }, config)
}

export function deleteConversation(convId: string, config?: AxiosRequestConfig) {
  return api.delete<{ deleted: boolean }>(`/api/ai/assistant/conversations/${enc(convId)}`, config)
}

export function listConversationMessages(convId: string, config?: AxiosRequestConfig) {
  return api.get<AiMessageDto[]>(`/api/ai/assistant/conversations/${enc(convId)}/messages`, config)
}

/* ---------- Direct Actions 与 Confirm Token ---------- */

export function listDirectActions(conversationId?: string, config?: AxiosRequestConfig) {
  const qs = conversationId ? `?conversation_id=${enc(conversationId)}` : ''
  return api.get<AiActionListItemDto[]>(`/api/ai/assistant/actions${qs}`, config)
}

export function grantActionCapability(
  payload: { conversation_id: string; project_id?: string; capability: string; action: 'create' | 'update' },
  config?: AxiosRequestConfig,
) {
  return api.post<{ granted: boolean; scope_key: string }>('/api/ai/assistant/actions/grant', payload, config)
}

export function previewDirectAction(payload: DirectActionPreviewRequest, config?: AxiosRequestConfig) {
  return api.post<DirectActionPreviewResponse>('/api/ai/assistant/actions/preview', payload, config)
}

export function issueConfirmToken(
  payload: DirectActionPreviewRequest & { payload_digest: string },
  config?: AxiosRequestConfig,
) {
  return api.post<{ token: string; expires_in: number }>('/api/ai/assistant/actions/confirm-token', payload, config)
}

export function applyDirectAction(
  payload: DirectActionPreviewRequest & { confirm_token: string },
  config?: AxiosRequestConfig,
) {
  return api.post<Record<string, unknown>>('/api/ai/assistant/actions/apply', payload, config)
}

export function undoDirectAction(actionId: string, conversationId: string, config?: AxiosRequestConfig) {
  return api.post<{ undone: boolean }>(`/api/ai/assistant/actions/${enc(actionId)}/undo`, { conversation_id: conversationId }, config)
}

/* ---------- 多步 AI 工作流状态机 ---------- */

export function planWorkflowTask(payload: PlanWorkflowRequest, config?: AxiosRequestConfig) {
  return api.post<PlanWorkflowResponse>('/api/ai/workflows/plan', payload, config)
}

export function listWorkflowTasks(projectRef?: string, config?: AxiosRequestConfig) {
  const qs = projectRef ? `?project_ref=${enc(projectRef)}` : ''
  return api.get<WorkflowTaskDto[]>(`/api/ai/workflows/tasks${qs}`, config)
}

export function getWorkflowTask(taskId: string, config?: AxiosRequestConfig) {
  return api.get<WorkflowTaskDto>(`/api/ai/workflows/tasks/${enc(taskId)}`, config)
}

export function confirmWorkflowOutline(taskId: string, revision: number, config?: AxiosRequestConfig) {
  return api.post<WorkflowTaskDto>(`/api/ai/workflows/tasks/${enc(taskId)}/outline/confirm`, { revision }, config)
}

export function reviseWorkflowOutline(
  taskId: string,
  revision: number,
  feedback: string,
  config?: AxiosRequestConfig,
) {
  return api.post<WorkflowTaskDto>(`/api/ai/workflows/tasks/${enc(taskId)}/outline/revise`, { revision, feedback }, config)
}

export function replaceWorkflowPlan(
  taskId: string,
  payload: { revision: number; goal?: string; summary?: string; steps: PlannedStepInputDto[] },
  config?: AxiosRequestConfig,
) {
  return api.put<WorkflowTaskDto>(`/api/ai/workflows/tasks/${enc(taskId)}/plan`, payload, config)
}

export function answerWorkflowClarifications(
  taskId: string,
  revision: number,
  answers: Record<string, unknown>,
  config?: AxiosRequestConfig,
) {
  return api.post<WorkflowTaskDto>(`/api/ai/workflows/tasks/${enc(taskId)}/clarifications`, { revision, answers }, config)
}

export function patchWorkflowStepInput(
  taskId: string,
  stepKey: string,
  payload: { revision: number; input: Record<string, unknown> },
  config?: AxiosRequestConfig,
) {
  return api.patch<WorkflowTaskDto>(
    `/api/ai/workflows/tasks/${enc(taskId)}/steps/${enc(stepKey)}/input`,
    payload,
    config,
  )
}

export function getWorkflowStepBody(taskId: string, stepKey: string, config?: AxiosRequestConfig) {
  return api.get<{ body: string; truncated: boolean }>(
    `/api/ai/workflows/tasks/${enc(taskId)}/steps/${enc(stepKey)}/body`,
    config,
  )
}

export function grantWorkflowStep(taskId: string, stepKey: string, config?: AxiosRequestConfig) {
  return api.post<WorkflowTaskDto>(
    `/api/ai/workflows/tasks/${enc(taskId)}/steps/${enc(stepKey)}/grant`,
    {},
    config,
  )
}

export function approveWorkflowStep(
  taskId: string,
  stepKey: string,
  payload: { revision?: number; input?: Record<string, unknown> } = {},
  config?: AxiosRequestConfig,
) {
  return api.post<WorkflowTaskDto>(
    `/api/ai/workflows/tasks/${enc(taskId)}/steps/${enc(stepKey)}/approve`,
    payload,
    config,
  )
}

export function rejectWorkflowStep(
  taskId: string,
  stepKey: string,
  feedback: string,
  config?: AxiosRequestConfig,
) {
  return api.post<WorkflowTaskDto>(
    `/api/ai/workflows/tasks/${enc(taskId)}/steps/${enc(stepKey)}/reject`,
    { feedback },
    config,
  )
}

export function retryWorkflowStep(taskId: string, stepKey: string, config?: AxiosRequestConfig) {
  return api.post<WorkflowTaskDto>(
    `/api/ai/workflows/tasks/${enc(taskId)}/steps/${enc(stepKey)}/retry`,
    {},
    config,
  )
}

export function runWorkflowStep(taskId: string, config?: AxiosRequestConfig) {
  return api.post<WorkflowTaskDto>(`/api/ai/workflows/tasks/${enc(taskId)}/run`, {}, config)
}

export function reconcileWorkflowTask(
  taskId: string,
  payload: { resolution: 'advance_generation' | 'mark_succeeded' | 'mark_failed'; effect_id?: string },
  config?: AxiosRequestConfig,
) {
  return api.post<WorkflowTaskDto>(`/api/ai/workflows/tasks/${enc(taskId)}/reconcile`, payload, config)
}

export function undoWorkflowEffect(taskId: string, effectId: string, config?: AxiosRequestConfig) {
  return api.post<WorkflowTaskDto>(
    `/api/ai/workflows/tasks/${enc(taskId)}/effects/${enc(effectId)}/undo`,
    {},
    config,
  )
}

export function runWorkflowReplan(taskId: string, config?: AxiosRequestConfig) {
  return api.post<WorkflowTaskDto>(`/api/ai/workflows/tasks/${enc(taskId)}/replan/run`, {}, config)
}

export function confirmWorkflowReplan(taskId: string, revision: number, config?: AxiosRequestConfig) {
  return api.post<WorkflowTaskDto>(
    `/api/ai/workflows/tasks/${enc(taskId)}/replan/confirm`,
    { revision },
    config,
  )
}

export function rejectWorkflowReplan(taskId: string, config?: AxiosRequestConfig) {
  return api.post<WorkflowTaskDto>(
    `/api/ai/workflows/tasks/${enc(taskId)}/replan/reject`,
    {},
    config,
  )
}

export function pauseWorkflowTask(taskId: string, config?: AxiosRequestConfig) {
  return api.post<WorkflowTaskDto>(`/api/ai/workflows/tasks/${enc(taskId)}/pause`, {}, config)
}

export function resumeWorkflowTask(taskId: string, config?: AxiosRequestConfig) {
  return api.post<WorkflowTaskDto>(`/api/ai/workflows/tasks/${enc(taskId)}/resume`, {}, config)
}

export function cancelWorkflowTask(taskId: string, config?: AxiosRequestConfig) {
  return api.post<WorkflowTaskDto>(`/api/ai/workflows/tasks/${enc(taskId)}/cancel`, {}, config)
}
