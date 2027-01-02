/**
 * 全局 AI 助手 HTTP 客户端（对接 Rust `ai_assistant.rs` / `ai_actions.rs`）。
 */
import api, { loadStoredToken } from '@/api/client'
import { currentLocaleTag } from '@/locales'
import type { PreStep } from '@/utils/assistantActionRoute'
import type { PermissionAction } from '@/utils/assistantChatItem'
import { sweepUiStateForLogout } from '@/utils/logoutSweep'
import { createSseParser, type SseEvent } from '@/utils/sseFrames'

export { PERMISSION_ACTIONS } from '@/utils/assistantChatItem'
export type { PermissionAction } from '@/utils/assistantChatItem'

const BASE = '/api/ai/assistant'

export interface AssistantContextItem {
  client_id: string
  kind: 'api' | 'page' | 'overlay' | 'log'
  id?: string
  key?: string
  label?: string
}

export interface AssistantContext {
  route: string
  items: AssistantContextItem[]
  project_id?: string | null
  api_id?: string | null
  log_id?: string | null
}

export interface AssistantConversation {
  id: string
  title: string
  updated_at: string
  selected_config_id?: string | null
}

export interface AssistantCitation {
  anchor: string
  title: string
  locale?: string
}

export interface AssistantNavigate {
  route: string
}

export interface AssistantMessageImage {
  id: string
  width: number | null
  height: number | null
  expired: boolean
}

export interface AssistantMessage {
  id: string
  role: string
  content: string
  images?: AssistantMessageImage[]
  meta: {
    citations?: AssistantCitation[]
    navigate?: AssistantNavigate | null
    error?: string | null
    notice?: string | null
    ai_config_id?: string | null
    model?: string | null
    workflow_task_id?: string | null
    permission_denied?: PermissionAction[]
    plan_targets?: Array<{ client_id: string; new?: boolean; example_id?: string }>
    plan_context_usage?: Array<{ client_id: string; role: 'target' | 'reference' | 'unused' }>
  } | null
  created_at: string
}

export interface AssistantConfig {
  configured: boolean
  name: string | null
  model: string | null
  source: string | null
  selected_config_invalid?: boolean
  image_retention_days?: number
  image_enabled?: boolean
  image_per_message_max?: number
  web_ai_assistant_mode?: 'full' | 'lite' | 'disabled'
  mcp_enabled?: boolean
}

export interface AIPermissions {
  allow_create: boolean
  allow_update: boolean
  allow_delete: boolean
  allow_datasource_query: boolean
}

export interface AssistantDone {
  conversation_id: string
  answer?: string | null
  citations: AssistantCitation[]
  navigate: AssistantNavigate | null
  ai_config_id: string | null
  model: string | null
  error: string | null
  notice?: string | null
  plan_targets?: Array<{ client_id: string; new?: boolean; example_id?: string }>
  plan_context_usage?: Array<{ client_id: string; role: 'target' | 'reference' | 'unused' }>
  permission_denied?: PermissionAction[]
  action: ActionCardState | null
}

export interface AssistantStreamPayload {
  conversation_id: string | null
  message: string
  locale?: string
  selected_config_id?: string | null
  context?: AssistantContext | Record<string, never>
  target_client_id?: string
  target_example_id?: string
  image_ids?: string[]
  page_state?: Record<string, unknown> | null
  generation_hint?: string
  signal?: AbortSignal
}

export interface AssistantStreamHandlers {
  onDelta: (chunk: string) => void
  onDone: (done: AssistantDone) => void
  onError: (message: string) => void
}

export async function listAssistantConversations(query = ''): Promise<AssistantConversation[]> {
  const res = await api.get<AssistantConversation[]>(`${BASE}/conversations`, {
    params: { q: query.trim().slice(0, 120), limit: 100 },
  })
  return res.data
}

export async function createAssistantConversation(
  title?: string,
  selectedConfigId?: string | null,
): Promise<AssistantConversation> {
  const res = await api.post<AssistantConversation>(`${BASE}/conversations`, {
    title: title ?? null,
    ...(selectedConfigId !== undefined ? { selected_config_id: selectedConfigId } : {}),
  })
  return res.data
}

export async function deleteAssistantConversation(id: string): Promise<void> {
  await api.delete(`${BASE}/conversations/${id}`)
}

export async function renameAssistantConversation(
  id: string,
  title: string,
): Promise<AssistantConversation> {
  const res = await api.patch<AssistantConversation>(`${BASE}/conversations/${id}`, { title })
  return res.data
}

export async function setAssistantConversationModel(
  id: string,
  selectedConfigId: string | null,
): Promise<AssistantConversation> {
  const res = await api.put<AssistantConversation>(`${BASE}/conversations/${id}/model`, {
    selected_config_id: selectedConfigId,
  })
  return res.data
}

export async function fetchAssistantMessages(id: string): Promise<AssistantMessage[]> {
  const res = await api.get<AssistantMessage[]>(`${BASE}/conversations/${id}/messages`)
  return res.data
}

export async function getAssistantConfig(
  projectId?: string,
  conversationId?: string,
): Promise<AssistantConfig> {
  const params: Record<string, string> = {}
  if (projectId) params.project_id = projectId
  if (conversationId) params.conversation_id = conversationId
  const res = await api.get<AssistantConfig>(`${BASE}/config`, { params })
  return res.data
}

export async function getAIPermissions(): Promise<AIPermissions> {
  const res = await api.get<AIPermissions>(`${BASE}/permissions`)
  return res.data
}

export async function putAIPermissions(flags: AIPermissions): Promise<AIPermissions> {
  const res = await api.put<AIPermissions>(`${BASE}/permissions`, flags)
  return res.data
}

// ---------------------------------------------------------------------------
// 写操作动作（统一入口 `/actions/preview` & `/actions/apply`）
// ---------------------------------------------------------------------------

export async function grantAssistantAction(args: {
  conversation_id: string
  project_id: string | null
  capability: string
  action: string
}): Promise<{ granted: boolean }> {
  const res = await api.post(`${BASE}/actions/grant`, args)
  return res.data
}

export type TemplatePayload =
  | { response_body: string }
  | { pre_steps: PreStep[] }

export async function previewTemplateApply(
  args: {
    example_id: string
    conversation_id: string
  } & TemplatePayload,
): Promise<TemplatePreview> {
  const res = await api.post(`${BASE}/actions/preview`, {
    ...args,
    kind: 'template',
  })
  return res.data
}

export async function applyTemplateAction(
  args: {
    example_id: string
    conversation_id: string
    confirm_token: string
  } & TemplatePayload,
): Promise<ActionApplyResult> {
  const res = await api.post(`${BASE}/actions/apply`, {
    ...args,
    kind: 'template',
  })
  return res.data
}

export async function previewProjectCreate(args: {
  conversation_id: string
  code: string
  name: string
  description?: string | null
}): Promise<ProjectPreview> {
  const res = await api.post(`${BASE}/actions/preview`, {
    ...args,
    kind: 'project',
  })
  return res.data
}

export async function applyProjectAction(args: {
  conversation_id: string
  code: string
  name: string
  description?: string | null
  confirm_token: string
}): Promise<ActionApplyResult & { project_id: string | null }> {
  const res = await api.post(`${BASE}/actions/apply`, {
    ...args,
    kind: 'project',
  })
  return res.data
}

export async function previewDeleteTargets(args: {
  conversation_id: string
  project_id: string
  target_type: string
  target_ids: string[]
}): Promise<DeleteImpact> {
  const res = await api.post(`${BASE}/actions/preview`, {
    ...args,
    kind: 'delete',
  })
  return res.data
}

export async function applyDeleteAction(args: {
  conversation_id: string
  project_id: string
  target_type: string
  target_ids: string[]
  names: string[] | null
  confirm_token: string
}): Promise<ActionApplyResult> {
  const res = await api.post(`${BASE}/actions/apply`, {
    ...args,
    kind: 'delete',
  })
  return res.data
}

export async function previewSqlOperation(args: {
  conversation_id: string
  project_id: string
  sql_text: string
  name?: string | null
  datasource_id?: string | null
  bind_example_id?: string | null
  operation_id?: string | null
}): Promise<SqlPreview> {
  const res = await api.post(`${BASE}/actions/preview`, {
    ...args,
    kind: 'sql',
  })
  return res.data
}

export async function applySqlAction(args: {
  conversation_id: string
  project_id: string
  sql_text: string
  name?: string | null
  datasource_id?: string | null
  bind_example_id?: string | null
  operation_id?: string | null
  confirm_token: string
}): Promise<ActionApplyResult & { operation_id: string | null }> {
  const res = await api.post(`${BASE}/actions/apply`, {
    ...args,
    kind: 'sql',
  })
  return res.data
}

export async function issueConfirmToken(args: {
  conversation_id: string
  kind: 'template' | 'project' | 'delete' | 'sql'
  example_id?: string
  response_body?: string
  pre_steps?: PreStep[]
  code?: string
  name?: string | null
  description?: string | null
  project_id?: string | null
  target_type?: string
  target_ids?: string[]
  names?: string[] | null
  sql_text?: string
  datasource_id?: string | null
  bind_example_id?: string | null
  operation_id?: string | null
  payload_digest: string
}): Promise<{ token: string; expires_in: number }> {
  const res = await api.post(`${BASE}/actions/confirm-token`, args)
  return res.data
}

export async function undoAssistantAction(args: {
  action_id: string
  conversation_id: string
}): Promise<{ undone: boolean }> {
  const res = await api.post(`${BASE}/actions/${args.action_id}/undo`, {
    conversation_id: args.conversation_id,
  })
  return res.data
}

export interface TemplatePreview {
  requires_grant: boolean
  payload_digest?: string
  target?: { example_id: string; name: string; project_id: string }
  before?: string | null
  after?: string | null
}

export interface ProjectPreview {
  requires_grant: boolean
  payload_digest?: string
  form?: { code: string; name: string; description?: string | null }
}

export interface SqlPreview {
  requires_grant: boolean
  payload_digest?: string
  creating?: boolean
  target?: {
    project_id: string
    operation_id: string | null
    bind_example_id: string | null
    name: string | null
    datasource_id: string | null
  }
  before?: string | null
  after?: string | null
}

export interface DeleteImpact {
  payload_digest?: string
  targets: {
    id: string
    type: string
    name: string
    example_count?: number
    variable_count?: number
    api_count?: number
    operation_count?: number
    directory_count?: number
    asset_count?: number
    comment_count?: number
    member_count?: number
    token_count?: number
    conversation_count?: number
    datasource_count?: number
    upstream_snapshot_count?: number
    datasource_preset_grant_count?: number
    datasource_user_grant_count?: number
    ai_capability_grant_count?: number
    bank_operation_count?: number
    ai_conversation_count?: number
    ai_message_count?: number
    ai_image_count?: number
    ai_action_count?: number
    version_count?: number
    example_version_count?: number
  }[]
  recoverable: boolean
}

export interface ActionApplyResult {
  applied: boolean
  action_id: string
}

export interface ActionCardState {
  kind: 'grant' | 'diff' | 'delete' | 'project' | 'applied'
  capability?: string
  payload_kind?: 'response_body' | 'pre_steps' | 'sql'
  action?: string
  example_id?: string | null
  operation_id?: string | null
  datasource_id?: string | null
  explain?: string | null
  run_ok?: boolean | null
  steps_detail?: { op_id: string; name: string; required: boolean }[]
  project_name?: string | null
  api_path?: string | null
  example_name?: string | null
  datasource_name?: string | null
  code?: string
  name?: string
  description?: string | null
  before?: string | null
  after?: string | null
  outside_changes?: Array<{ path?: string; before?: string; after?: string; unlocated?: boolean }>
  project_id?: string | null
  target_type?: string
  target_ids?: string[]
  names?: string[] | null
  targets?: DeleteImpact['targets']
  recoverable?: boolean
  action_id?: string
  payload_digest?: string
  hydrating?: boolean
  preview_failed?: boolean
  apply_target?: 'example_editor' | 'bank_op' | string | null
  page_token?: string | null
  api_id?: string | null
  render_ok?: boolean | null
  syntax_notes?: string[]
  sample_output?: string | null
  created_by_apply?: boolean
  sample_rows?: Record<string, unknown>[]
  row_count?: number
  capture_suggestions?: Array<{ var: string; path: string }>
  attempts?: number
}

function handleEvent(ev: SseEvent, handlers: AssistantStreamHandlers): boolean {
  let data: unknown
  try {
    data = JSON.parse(ev.data)
  } catch {
    handlers.onError('')
    return true
  }
  if (ev.event === 'delta') {
    const { delta } = data as { delta?: unknown }
    handlers.onDelta(typeof delta === 'string' ? delta : '')
  } else if (ev.event === 'done') {
    handlers.onDone(data as AssistantDone)
  }
  return false
}

async function readErrorMessage(res: Response): Promise<string> {
  try {
    const body: unknown = await res.json()
    if (typeof body === 'string') return body
    if (body && typeof body === 'object') {
      const { message, detail, error } = body as {
        message?: unknown
        detail?: unknown
        error?: { message_zh?: unknown; message_en?: unknown }
      }
      if (typeof message === 'string') return message
      if (typeof detail === 'string') return detail
      if (typeof error?.message_zh === 'string') return error.message_zh
      if (typeof error?.message_en === 'string') return error.message_en
    }
  } catch {
    /* 非 JSON 响应体 */
  }
  return ''
}

export function buildAssistantStreamBody(
  payload: AssistantStreamPayload,
  localeTag: string,
): Record<string, unknown> {
  return {
    conversation_id: payload.conversation_id,
    message: payload.message,
    locale: payload.locale ?? localeTag,
    context: payload.context ?? {},
    ...(payload.selected_config_id !== undefined
      ? { selected_config_id: payload.selected_config_id }
      : {}),
    ...(payload.target_client_id ? { target_client_id: payload.target_client_id } : {}),
    ...(payload.target_example_id ? { target_example_id: payload.target_example_id } : {}),
    ...(payload.image_ids?.length ? { image_ids: payload.image_ids } : {}),
    ...(payload.page_state !== undefined ? { page_state: payload.page_state } : {}),
    ...(payload.generation_hint !== undefined
      ? { generation_hint: payload.generation_hint }
      : {}),
  }
}

export async function streamAssistant(
  payload: AssistantStreamPayload,
  handlers: AssistantStreamHandlers,
): Promise<void> {
  const token = loadStoredToken()
  const headers: Record<string, string> = {
    'Content-Type': 'application/json',
    Accept: 'text/event-stream',
    'Accept-Language': currentLocaleTag(),
  }
  if (token) headers.Authorization = `Bearer ${token}`

  let res: Response
  try {
    res = await fetch(`${BASE}/stream`, {
      method: 'POST',
      headers,
      signal: payload.signal,
      body: JSON.stringify(buildAssistantStreamBody(payload, currentLocaleTag())),
    })
  } catch (err) {
    if (payload.signal?.aborted) return
    if ((err as Error)?.name === 'AbortError') return
    handlers.onError('')
    return
  }

  if (!res.ok) {
    if (res.status === 401) {
      sweepUiStateForLogout()
      window.location.href = '/login?reason=expired'
      return
    }
    handlers.onError(await readErrorMessage(res))
    return
  }

  if (!res.body) {
    handlers.onError('')
    return
  }

  const reader = res.body.getReader()
  const decoder = new TextDecoder()
  const parser = createSseParser()
  try {
    for (;;) {
      const { done, value } = await reader.read()
      if (done) break
      for (const ev of parser.push(decoder.decode(value, { stream: true }))) {
        if (handleEvent(ev, handlers)) {
          await reader.cancel().catch(() => {})
          return
        }
      }
    }
    for (const ev of parser.push(decoder.decode())) {
      if (handleEvent(ev, handlers)) return
    }
    for (const ev of parser.flush()) {
      if (handleEvent(ev, handlers)) return
    }
  } catch (err) {
    if (payload.signal?.aborted || (err as Error)?.name === 'AbortError') return
    handlers.onError('')
  } finally {
    reader.releaseLock?.()
  }
}

// AI 图片 ----

export interface UploadedAssistantImage {
  id: string
  width: number
  height: number
  size_bytes: number
  thumb_size_bytes: number
}

/** 上传压缩后的图片（逐张发送原始二进制到 `/api/ai/assistant/images`）。 */
export async function uploadAssistantImages(
  files: Blob[],
): Promise<UploadedAssistantImage[]> {
  const uploaded: UploadedAssistantImage[] = []
  for (const blob of files) {
    const res = await api.post<{
      id: string
      mime?: string
      size_bytes: number
    }>(`${BASE}/images`, blob, {
      headers: {
        'Content-Type': blob.type || 'image/webp',
      },
    })
    uploaded.push({
      id: res.data.id,
      width: 0,
      height: 0,
      size_bytes: res.data.size_bytes,
      thumb_size_bytes: res.data.size_bytes,
    })
  }
  return uploaded
}

/** 图片读取地址（需要 Bearer；展示层用 api 拉 blob 后转 objectURL）。 */
export function assistantImagePath(id: string, thumb = false): string {
  return `${BASE}/images/${id}${thumb ? '?thumb=true' : ''}`
}
