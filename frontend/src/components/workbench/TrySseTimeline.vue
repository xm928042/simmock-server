<!--
  SSE 在线调试时间线：用 fetch + ReadableStream 接收 text/event-stream，
  逐帧解析、格式化并限制在 500 帧内存上限内。
-->
<template>
  <section class="sse-timeline">
    <div class="sse-controls">
      <div class="sse-url-bar">
        <el-select
          v-model="method"
          size="small"
          class="sse-method"
          :aria-label="t('try.methodAria')"
          :disabled="active"
        >
          <el-option label="GET" value="GET" />
          <el-option label="POST" value="POST" />
        </el-select>
        <el-input
          v-model="pathInput"
          size="small"
          class="sse-path"
          :aria-label="t('try.pathAria')"
          :disabled="active"
          placeholder="/events/stream"
        />
        <el-tooltip
          :content="t('try.notConfigured')"
          :disabled="active || !!props.mockBaseUrl"
          placement="top"
        >
          <span class="sse-start-wrap">
            <el-button
              type="primary"
              size="small"
              :icon="active ? VideoPause : VideoPlay"
              :loading="status === 'connecting'"
              :disabled="!active && !props.mockBaseUrl"
              @click="active ? stopStream() : startStream()"
            >
              {{ active ? t('protocol.trySseStop') : t('protocol.trySseStart') }}
            </el-button>
          </span>
        </el-tooltip>
        <el-button size="small" plain class="sse-clear-btn" :icon="Delete" @click="clearFrames">
          {{ t('protocol.trySseClear') }}
        </el-button>
      </div>

    </div>

    <div class="sse-req-card">
      <div class="sse-req-head">
        <div class="sse-req-tabs" role="tablist" :aria-label="t('try.headersAria')">
          <button
            type="button"
            role="tab"
            class="sse-req-tab"
            :class="{ 'is-on': activeReqTab === 'headers' }"
            :aria-selected="activeReqTab === 'headers' ? 'true' : 'false'"
            @click="activeReqTab = 'headers'"
          >
            {{ t('protocol.trySseHeadersTab') }}
            <span class="sse-req-cnt">{{ headersKeyCount }}</span>
          </button>
          <button
            v-if="method === 'POST'"
            type="button"
            role="tab"
            class="sse-req-tab"
            :class="{ 'is-on': activeReqTab === 'body' }"
            :aria-selected="activeReqTab === 'body' ? 'true' : 'false'"
            @click="activeReqTab = 'body'"
          >{{ t('protocol.trySseBodyTab') }}</button>
        </div>
        <div class="sse-req-actions">
          <el-button size="small" link :disabled="active" @click="fillLastEventId">
            {{ t('protocol.trySseFillLastEventId') }}
          </el-button>
          <el-button size="small" link :icon="MagicStick" :disabled="active" @click="formatActiveJson">
            {{ t('common.action.format') }}
          </el-button>
          <el-button size="small" link :icon="reqCollapsed ? ArrowDown : ArrowUpBold" @click="reqCollapsed = !reqCollapsed">
            {{ reqCollapsed ? t('try.expand') : t('try.collapse') }}
          </el-button>
        </div>
      </div>
      <div v-show="!reqCollapsed" class="sse-req-body">
        <el-input
          v-if="activeReqTab === 'headers'"
          v-model="headersText"
          type="textarea"
          :rows="6"
          class="sse-req-textarea"
          :aria-label="t('try.headersAria')"
          :disabled="active"
          resize="vertical"
        />
        <el-input
          v-else
          v-model="bodyText"
          type="textarea"
          :rows="6"
          class="sse-req-textarea"
          :aria-label="t('try.rawBodyAria')"
          :disabled="active"
          resize="vertical"
        />
      </div>
    </div>

    <div class="sse-stream-section">
      <div class="sse-stream-head">
        <span class="sse-stream-title">{{ t('protocol.sseSectionEvents') }}</span>
        <div class="sse-stream-meta">
          <span v-if="statusText" class="sse-status-text">{{ statusText }}</span>
          <span v-if="status === 'streaming'" class="sse-status-meta">
            {{ t('protocol.trySseReceiving', { n: frames.length, sec: elapsedSec }) }}
          </span>
          <span v-else-if="status === 'done'" class="sse-status-meta">
            {{ t('protocol.trySseCompleted', { n: frames.length }) }}
          </span>
        </div>
      </div>

      <el-alert
        v-if="errorTitle"
        class="sse-error"
        type="error"
        :closable="false"
        show-icon
        :title="errorTitle"
      >
        <template #default>
          <pre v-if="errorDetail" class="sse-error-detail">{{ errorDetail }}</pre>
        </template>
      </el-alert>

      <el-alert
        v-if="truncated"
        class="sse-truncated"
        type="warning"
        :closable="false"
        show-icon
        :title="t('protocol.trySseTruncated')"
      />

      <div class="sse-frames" :class="{ 'is-empty': !frames.length && !active }" role="log">
        <div v-if="!frames.length" class="sse-empty">{{ t('protocol.trySseEmpty') }}</div>
        <article v-for="f in frames" :key="f.index" class="sse-frame">
          <header class="sse-frame-head">
            <span class="sse-frame-index">#{{ f.index }}</span>
            <span class="sse-frame-time">+{{ f.elapsedMs }}ms</span>
            <el-tag size="small" class="sse-frame-event">{{ f.event }}</el-tag>
            <span v-if="f.id" class="sse-frame-id">id: {{ f.id }}</span>
          </header>
          <pre class="sse-frame-data">{{ f.data }}</pre>
        </article>
      </div>
    </div>
  </section>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { ArrowDown, ArrowUpBold, Delete, MagicStick, VideoPause, VideoPlay } from '@/components/icons'
import { createSseStreamParser, type ParsedSseFrame } from '@/utils/sseParser'
import { sanitizeClientHeaders } from '@/utils/lastCallContext'

const props = defineProps<{
  visible: boolean
  mockBaseUrl?: string
  apiPath?: string
  apiMethod?: string
  initialQuery?: Record<string, string>
  initialHeaders?: Record<string, string>
  initialBody?: string | null
}>()
const emit = defineEmits<{ (e: 'sent'): void }>()

const { t } = useI18n()

const MAX_FRAMES = 500

type SseStatus = 'idle' | 'connecting' | 'streaming' | 'done' | 'stopped' | 'error'

interface SseFrameItem {
  index: number
  elapsedMs: number
  event: string
  id: string | null
  data: string
}

const method = ref<'GET' | 'POST'>(props.apiMethod === 'POST' ? 'POST' : 'GET')
const pathInput = ref(props.apiPath || '/')
const headersText = ref(formatHeaders(props.initialHeaders))
const bodyText = ref(props.initialBody ?? '')
const frames = ref<SseFrameItem[]>([])
const truncated = ref(false)
const status = ref<SseStatus>('idle')
const errorTitle = ref('')
const errorDetail = ref('')
const elapsedSec = ref(0)
const activeReqTab = ref<'headers' | 'body'>('headers')
const reqCollapsed = ref(false)

const controllerRef = ref<AbortController | null>(null)
let seq = 0
let nextIndex = 1
let timer: ReturnType<typeof setInterval> | null = null

const active = computed(() => status.value === 'connecting' || status.value === 'streaming')
const statusText = computed(() => {
  switch (status.value) {
    case 'connecting':
      return t('protocol.trySseConnecting')
    case 'streaming':
      return t('protocol.trySseStreaming')
    case 'done':
      return t('protocol.trySseDone')
    case 'stopped':
      return t('protocol.trySseStopped')
    case 'error':
      return t('protocol.trySseError')
    default:
      return ''
  }
})

function formatHeaders(headers?: Record<string, string>): string {
  const cleaned = sanitizeClientHeaders(headers)
  if (Object.keys(cleaned).length === 0) return '{}'
  try {
    return JSON.stringify(cleaned, null, 2)
  } catch {
    return '{}'
  }
}

const headersKeyCount = computed(() => {
  const raw = headersText.value.trim()
  if (!raw) return 0
  try {
    const parsed = JSON.parse(raw)
    return parsed && typeof parsed === 'object' && !Array.isArray(parsed)
      ? Object.keys(parsed).length
      : 0
  } catch {
    return 0
  }
})

function fillLastEventId(): void {
  const raw = headersText.value.trim()
  let parsed: Record<string, unknown> = {}
  if (raw) {
    try {
      const val = JSON.parse(raw)
      if (!val || typeof val !== 'object' || Array.isArray(val)) {
        throw new Error('not object')
      }
      parsed = { ...(val as Record<string, unknown>) }
    } catch {
      ElMessage.warning(t('protocol.trySseInvalidHeaders'))
      return
    }
  }
  for (const key of Object.keys(parsed)) {
    if (key.toLowerCase() === 'last-event-id') {
      delete parsed[key]
    }
  }
  const latestId =
    frames.value.find((f) => typeof f.id === 'string' && f.id.trim().length > 0)?.id?.trim() ?? ''
  parsed['Last-Event-ID'] = latestId
  headersText.value = JSON.stringify(parsed, null, 2)
  activeReqTab.value = 'headers'
  reqCollapsed.value = false
}

function formatActiveJson(): void {
  const isHeaders = activeReqTab.value === 'headers'
  const raw = (isHeaders ? headersText.value : bodyText.value).trim()
  if (!raw) return
  try {
    const parsed = JSON.parse(raw)
    if (isHeaders && (!parsed || typeof parsed !== 'object' || Array.isArray(parsed))) {
      throw new Error('not object')
    }
    const formatted = JSON.stringify(parsed, null, 2)
    if (isHeaders) headersText.value = formatted
    else bodyText.value = formatted
  } catch {
    ElMessage.warning(t('protocol.trySseInvalidHeaders'))
  }
}

function stopTimer() {
  if (timer != null) {
    clearInterval(timer)
    timer = null
  }
}

function startTimer(startMs: number) {
  stopTimer()
  timer = setInterval(() => {
    elapsedSec.value = Math.max(0, Math.round((performance.now() - startMs) / 1000))
  }, 200)
}

function abortActive() {
  if (controllerRef.value) {
    try {
      controllerRef.value.abort()
    } catch { /* ignore */ }
    controllerRef.value = null
  }
  stopTimer()
}

function stopStream() {
  seq++
  abortActive()
  if (status.value === 'connecting' || status.value === 'streaming') {
    status.value = 'stopped'
  }
}

function clearFrames() {
  if (active.value) stopStream()
  frames.value = []
  truncated.value = false
  errorTitle.value = ''
  errorDetail.value = ''
  elapsedSec.value = 0
  nextIndex = 1
  status.value = 'idle'
}

function buildUrl(): string {
  let p = (pathInput.value || '/').trim() || '/'
  if (!p.startsWith('/')) p = `/${p}`
  const base = (props.mockBaseUrl || '').replace(/\/+$/, '')
  const origin = typeof window !== 'undefined' && window.location?.origin
    ? window.location.origin
    : 'http://localhost'
  const url = new URL(`${base}${p}`, origin)
  for (const [k, v] of Object.entries(props.initialQuery || {})) {
    if (k) url.searchParams.append(k, v == null ? '' : String(v))
  }
  return url.toString()
}

function parseHeadersInput(): Headers | null {
  const raw = headersText.value.trim()
  const headers = new Headers()
  if (!raw) return headers
  try {
    const parsed = JSON.parse(raw)
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) throw new Error('not object')
    const cleaned = sanitizeClientHeaders(parsed)
    for (const [k, v] of Object.entries(cleaned)) {
      if (k) headers.set(k, v)
    }
    return headers
  } catch {
    status.value = 'error'
    errorTitle.value = t('protocol.trySseError')
    errorDetail.value = t('protocol.trySseInvalidHeaders')
    return null
  }
}

async function readErrorDetail(resp: Response): Promise<string> {
  const text = await resp.text().catch(() => '')
  if (!text) return `${resp.status} ${resp.statusText}`.trim()
  try {
    const parsed = JSON.parse(text) as Record<string, unknown>
    const nested = parsed?.error as Record<string, unknown> | string | undefined
    const candidates = [
      nested && typeof nested === 'object' ? (nested as Record<string, unknown>).message : undefined,
      parsed?.message,
      typeof nested === 'string' ? nested : undefined,
      parsed?.detail,
    ]
    for (const c of candidates) {
      if (typeof c === 'string' && c.trim()) return c
    }
    return JSON.stringify(parsed, null, 2)
  } catch {
    return text
  }
}

function prettyData(data: string): string {
  try {
    const parsed = JSON.parse(data)
    if (parsed !== null && typeof parsed === 'object') {
      return JSON.stringify(parsed, null, 2)
    }
  } catch { /* keep plain text fallback */ }
  return data
}

function pushFrame(raw: ParsedSseFrame, startMs: number) {
  const index = nextIndex++
  frames.value.unshift({
    index,
    elapsedMs: Math.max(0, Math.round(performance.now() - startMs)),
    event: raw.event || 'message',
    id: raw.id,
    data: prettyData(raw.data),
  })
  if (frames.value.length > MAX_FRAMES) {
    frames.value = frames.value.slice(0, MAX_FRAMES)
    truncated.value = true
  }
}

async function startStream() {
  if (!(props.mockBaseUrl || '').trim()) {
    status.value = 'error'
    errorTitle.value = t('protocol.trySseError')
    errorDetail.value = t('try.notConfigured')
    return
  }
  const mySeq = ++seq
  abortActive()

  frames.value = []
  truncated.value = false
  nextIndex = 1
  errorTitle.value = ''
  errorDetail.value = ''
  elapsedSec.value = 0

  const headers = parseHeadersInput()
  if (!headers) return
  headers.set('Accept', 'text/event-stream')

  const url = buildUrl()
  const controller = new AbortController()
  controllerRef.value = controller
  const startMs = performance.now()
  status.value = 'connecting'
  startTimer(startMs)

  let didSend = false
  try {
    const init: RequestInit = {
      method: method.value,
      headers,
      signal: controller.signal,
    }
    if (method.value === 'POST') {
      if (!headers.has('content-type')) headers.set('Content-Type', 'application/json')
      init.body = bodyText.value
    }
    didSend = true
    const resp = await fetch(url, init)
    if (mySeq !== seq) return

    const contentType = resp.headers.get('content-type') || ''
    if (resp.status >= 400 || !/text\/event-stream/i.test(contentType)) {
      status.value = 'error'
      errorTitle.value = resp.status >= 400
        ? t('protocol.trySseError')
        : t('protocol.trySseNotStream')
      errorDetail.value = await readErrorDetail(resp)
      return
    }

    status.value = 'streaming'
    if (!resp.body) {
      status.value = 'done'
      return
    }

    const reader = resp.body.getReader()
    const decoder = new TextDecoder()
    const parser = createSseStreamParser()

    while (true) {
      const { value, done } = await reader.read()
      if (mySeq !== seq) return
      if (done) break
      if (value && value.length) {
        const chunk = decoder.decode(value, { stream: true })
        if (chunk) {
          for (const frame of parser.feed(chunk)) pushFrame(frame, startMs)
        }
      }
    }

    const tail = decoder.decode()
    if (tail) {
      for (const frame of parser.feed(tail)) pushFrame(frame, startMs)
    }
    for (const frame of parser.flush()) pushFrame(frame, startMs)
    if (mySeq !== seq) return
    status.value = 'done'
  } catch (e: unknown) {
    if (mySeq !== seq) return
    if ((e as { name?: string })?.name === 'AbortError') return
    status.value = 'error'
    errorTitle.value = t('protocol.trySseError')
    errorDetail.value = e instanceof Error ? e.message : String(e)
  } finally {
    if (mySeq === seq) {
      stopTimer()
      if (controllerRef.value === controller) controllerRef.value = null
      if (didSend) emit('sent')
    }
  }
}

watch(
  [() => props.apiPath, () => props.apiMethod],
  () => {
    if (props.visible && !active.value) {
      pathInput.value = props.apiPath || '/'
      method.value = props.apiMethod === 'POST' ? 'POST' : 'GET'
    }
  },
)

watch(method, (m) => {
  if (m !== 'POST') activeReqTab.value = 'headers'
})

watch(
  () => props.visible,
  (v) => {
    if (!v) {
      stopStream()
      return
    }
    pathInput.value = props.apiPath || '/'
    method.value = props.apiMethod === 'POST' ? 'POST' : 'GET'
    headersText.value = formatHeaders(props.initialHeaders)
    bodyText.value = props.initialBody ?? ''
  },
)

onBeforeUnmount(stopStream)
</script>

<style scoped>
.sse-timeline {
  display: flex;
  flex-direction: column;
  gap: 10px;
  flex: 1 1 auto;
  width: 100%;
  max-width: 100%;
  min-width: 0;
  box-sizing: border-box;
}
.sse-controls {
  display: flex;
  flex-direction: column;
  gap: 8px;
  width: 100%;
  max-width: 100%;
  min-width: 0;
  box-sizing: border-box;
}
.sse-url-bar {
  display: flex;
  align-items: center;
  gap: 6px;
  width: 100%;
  max-width: 100%;
  min-width: 0;
  box-sizing: border-box;
  flex-wrap: nowrap;
}
.sse-method { width: 78px; flex: 0 0 78px; }
.sse-path { flex: 1 1 0; min-width: 0; width: auto; }
.sse-start-wrap, .sse-clear-btn { flex: 0 0 auto; white-space: nowrap; }
.sse-req-card {
  display: flex;
  flex-direction: column;
  min-width: 0;
  width: 100%;
  max-width: 100%;
  box-sizing: border-box;
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-md);
  background: var(--mp-color-bg-card);
  overflow: hidden;
}
.sse-req-head {
  min-height: 32px;
  padding: 0 10px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  background: var(--mp-color-bg-soft);
  border-bottom: 1px solid var(--mp-color-border-light);
}
.sse-req-tabs {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  min-width: 0;
}
.sse-req-tab {
  appearance: none;
  border: 0;
  border-radius: var(--mp-radius-sm);
  background: transparent;
  color: var(--mp-color-text-secondary);
  font-size: 12px;
  line-height: 22px;
  padding: 2px 7px;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  cursor: pointer;
  white-space: nowrap;
}
.sse-req-tab:hover {
  background: var(--mp-color-bg-card);
  color: var(--mp-color-text-primary);
}
.sse-req-tab.is-on {
  background: var(--mp-color-bg-card);
  color: var(--mp-color-text-primary);
  font-weight: 600;
}
.sse-req-cnt {
  font-size: 10px;
  line-height: 14px;
  padding: 0 4px;
  border-radius: 7px;
  background: var(--code-bg-chip);
  color: var(--code-text-secondary);
  font-weight: 500;
  font-variant-numeric: tabular-nums;
}
.sse-req-actions {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex: 0 0 auto;
}
.sse-req-actions :deep(.el-button + .el-button) {
  margin-left: 0;
}
.sse-req-body {
  display: flex;
  min-width: 0;
  background: var(--code-bg);
}
.sse-req-textarea {
  width: 100%;
  min-width: 0;
  box-sizing: border-box;
}
.sse-path :deep(.el-input__inner) {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  line-height: 18px;
}
.sse-req-textarea :deep(.el-textarea__inner) {
  border: 0 !important;
  box-shadow: none !important;
  border-radius: 0 !important;
  background: var(--code-bg) !important;
  color: var(--code-text);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  line-height: 19px;
  padding: 8px 10px;
  min-height: 132px;
  max-height: 280px;
}
.sse-req-textarea :deep(.el-textarea__inner:focus) {
  box-shadow: none !important;
}
.sse-stream-section {
  display: flex;
  flex-direction: column;
  gap: 8px;
  flex: 1 1 auto;
  min-width: 0;
  min-height: 0;
}
.sse-stream-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
  min-height: 20px;
}
.sse-stream-title {
  font-size: 12px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}
.sse-stream-meta {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  font-size: 12px;
}
.sse-status-text { color: var(--mp-color-text-primary); font-weight: 600; }
.sse-status-meta { color: var(--mp-color-text-secondary); font-variant-numeric: tabular-nums; }
.sse-error-detail {
  margin: 4px 0 0;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  white-space: pre-wrap;
  word-break: break-word;
}
.sse-frames {
  display: flex;
  flex-direction: column;
  gap: 8px;
  flex: 1 1 240px;
  min-height: 220px;
  max-height: none;
  width: 100%;
  max-width: 100%;
  min-width: 0;
  box-sizing: border-box;
  overflow-y: auto;
  padding: 8px;
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-md);
  background: var(--mp-color-bg-soft);
}
.sse-frames.is-empty {
  flex: 0 0 auto;
  min-height: 112px;
  max-height: 160px;
}
@media (max-width: 400px) {
  .sse-url-bar { flex-wrap: wrap; }
  .sse-path { flex: 1 1 100%; }
}
.sse-empty {
  padding: 18px 8px;
  text-align: center;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
.sse-frame {
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-sm);
  background: var(--mp-color-bg-card);
  overflow: hidden;
}
.sse-frame-head {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  padding: 5px 8px;
  border-bottom: 1px solid var(--mp-color-border-light);
  font-size: 11px;
  color: var(--mp-color-text-secondary);
}
.sse-frame-index { font-weight: 600; color: var(--mp-color-text-primary); }
.sse-frame-time { font-variant-numeric: tabular-nums; }
.sse-frame-id {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.sse-frame-data {
  margin: 0;
  padding: 8px 10px;
  background: var(--code-bg);
  color: var(--code-text);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  line-height: 1.5;
  white-space: pre-wrap;
  word-break: break-word;
  max-height: 260px;
  overflow: auto;
}
</style>
