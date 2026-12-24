<!--
  WebSocket 在线控制台：浏览器原生 WebSocket 建连、发送文本/二进制帧，
  双向消息流限制 500 条并保持纯文本渲染。
-->
<template>
  <section class="ws-console">
    <el-alert
      class="ws-header-limit"
      type="warning"
      :closable="false"
      show-icon
      :title="t('protocol.tryWsBrowserHeaderLimit')"
    />

    <div class="ws-controls">
      <div class="ws-url-bar">
        <div class="ws-path">
          <var-input
            :model-value="pathInput"
            plain
            :readonly="active"
            :project-id="props.projectId || ''"
            :api-id="props.apiId ?? null"
            :interface-vars="props.interfaceVars"
            scene="outbound_request"
            placeholder="/ws/chat"
            @update:model-value="pathInput = $event"
          />
        </div>
        <el-tooltip
          :content="t('try.notConfigured')"
          :disabled="active || !!props.mockBaseUrl"
          placement="top"
        >
          <span class="ws-connect-wrap">
            <el-button
              type="primary"
              size="small"
              :icon="active ? CircleClose : Connection"
              :disabled="!active && !props.mockBaseUrl"
              @click="active ? disconnect() : connect()"
            >
              {{ active ? t('protocol.tryWsDisconnect') : t('protocol.tryWsConnect') }}
            </el-button>
          </span>
        </el-tooltip>
        <span class="ws-status" :class="`is-${status}`">
          <span class="ws-status-dot" aria-hidden="true"></span>
          {{ statusLabel }}
        </span>
      </div>
      <div class="ws-subproto-row">
        <span class="ws-subproto-label">{{ t('protocol.tryWsProtocols') }}</span>
        <el-input
          v-model="subprotocolInput"
          size="small"
          class="ws-protocols"
          :aria-label="t('protocol.tryWsProtocols')"
          :disabled="active"
          :placeholder="t('protocol.tryWsProtocolsPlaceholder')"
        />
      </div>
      <div class="ws-url-line">
        <span class="ws-url-label">{{ t('protocol.tryWsUrl') }}</span>
        <code class="ws-url">{{ wsUrl }}</code>
      </div>
    </div>

    <div class="ws-compose">
      <el-select
        v-model="frameType"
        size="small"
        class="ws-frame-type"
        :aria-label="t('protocol.wsFrameType')"
        :disabled="!isConnected"
      >
        <el-option :label="t('protocol.tryWsFrameTypeText')" value="text" />
        <el-option :label="t('protocol.tryWsFrameTypeBinary')" value="binary" />
      </el-select>
      <div class="ws-payload">
        <var-text-area
          :model-value="payloadInput"
          :rows="2"
          :readonly="!isConnected"
          :project-id="props.projectId || ''"
          :api-id="props.apiId ?? null"
          :interface-names="props.interfaceVars"
          scene="outbound_request"
          :placeholder="frameType === 'binary'
            ? t('protocol.tryWsSendBinaryHint')
            : t('protocol.tryWsSendPlaceholder')"
          @update:model-value="payloadInput = $event"
        />
      </div>
      <el-button
        type="primary"
        size="small"
        class="ws-send-btn"
        :icon="Promotion"
        :disabled="!isConnected"
        @click="sendMessage"
      >
        {{ t('protocol.tryWsSend') }}
      </el-button>
      <el-button size="small" plain class="ws-clear-btn" :icon="Delete" @click="clearMessages">
        {{ t('protocol.tryWsClear') }}
      </el-button>
    </div>

    <el-alert
      v-if="truncated"
      class="ws-truncated"
      type="warning"
      :closable="false"
      show-icon
      :title="t('protocol.tryWsTruncated')"
    />

    <div class="ws-messages" role="log">
      <div v-if="!messages.length" class="ws-empty">{{ t('protocol.tryWsEmpty') }}</div>
      <div v-for="m in messages" :key="m.id" class="ws-msg" :class="`is-${m.dir}`">
        <span class="ws-msg-dir" :title="dirLabel(m.dir)">
          {{ dirGlyph(m.dir) }} {{ dirLabel(m.dir) }}
        </span>
        <span class="ws-msg-time">{{ fmtTime(m.ts) }}</span>
        <el-tag v-if="m.dir !== 'system'" size="small" class="ws-msg-kind">
          {{ kindLabel(m.kind) }}
        </el-tag>
        <pre class="ws-msg-payload">{{ m.payload }}</pre>
      </div>
    </div>
  </section>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { CircleClose, Connection, Delete, Promotion } from '@/components/icons'
import VarInput from './VarInput.vue'
import VarTextArea from './VarTextArea.vue'

const props = defineProps<{
  visible: boolean
  mockBaseUrl?: string
  apiPath?: string
  initialSubprotocol?: string
  projectId?: string
  apiId?: string | null
  interfaceVars?: string[]
}>()

const { t } = useI18n()

const MAX_MESSAGES = 500

type WsStatus = 'idle' | 'connecting' | 'connected' | 'closed'
type WsDir = 'out' | 'in' | 'system'
type WsKind = 'text' | 'binary'

interface WsMessageItem {
  id: number
  dir: WsDir
  ts: number
  kind: WsKind
  payload: string
}

const pathInput = ref(props.apiPath || '/')
const subprotocolInput = ref(props.initialSubprotocol || '')
const payloadInput = ref('')
const frameType = ref<WsKind>('text')
const status = ref<WsStatus>('idle')
const messages = ref<WsMessageItem[]>([])
const truncated = ref(false)
const ws = ref<WebSocket | null>(null)
let messageSeq = 0

const isConnected = computed(() => status.value === 'connected')
const active = computed(() => status.value === 'connecting' || status.value === 'connected')
const statusLabel = computed(() => {
  switch (status.value) {
    case 'connecting':
      return t('protocol.tryWsConnecting')
    case 'connected':
      return t('protocol.tryWsConnected')
    case 'closed':
      return t('protocol.tryWsDisconnected')
    default:
      return t('protocol.tryWsIdle')
  }
})

function currentOrigin(): string {
  return typeof window !== 'undefined' && window.location?.origin ? window.location.origin : ''
}

function schemeWs(origin: string): string {
  return origin.startsWith('https://') ? `wss://${origin.slice(8)}` : `ws://${origin.slice(7)}`
}

function toWsBase(raw: string): string {
  const b = (raw || '').trim()
  const origin = currentOrigin()
  if (!b) return origin ? schemeWs(origin) : ''
  if (b.startsWith('https://')) return `wss://${b.slice(8)}`
  if (b.startsWith('http://')) return `ws://${b.slice(7)}`
  if (b.startsWith('wss://') || b.startsWith('ws://')) return b
  if (b.startsWith('//')) {
    return `${origin.startsWith('https://') ? 'wss:' : 'ws:'}${b}`
  }
  if (origin) {
    const host = origin.replace(/^https?:\/\//, '')
    return `${schemeWs(origin)}${host}${b.startsWith('/') ? b : `/${b}`}`
  }
  return b
}

const wsUrl = computed(() => {
  let p = (pathInput.value || '/').trim() || '/'
  if (p.startsWith('ws://') || p.startsWith('wss://')) return p
  if (!p.startsWith('/')) p = `/${p}`
  return `${toWsBase(props.mockBaseUrl || '').replace(/\/+$/, '')}${p}`
})

function fmtTime(ts: number): string {
  const d = new Date(ts)
  const p = (n: number, len = 2) => String(n).padStart(len, '0')
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}.${p(d.getMilliseconds(), 3)}`
}

function dirGlyph(dir: WsDir): string {
  if (dir === 'out') return '↑'
  if (dir === 'in') return '↓'
  return '●'
}

function dirLabel(dir: WsDir): string {
  if (dir === 'out') return t('protocol.tryWsOutbound')
  if (dir === 'in') return t('protocol.tryWsInbound')
  return t('protocol.tryWsSystem')
}

function kindLabel(kind: WsKind): string {
  return kind === 'binary' ? t('protocol.tryWsFrameTypeBinary') : t('protocol.tryWsFrameTypeText')
}

function pushMessage(dir: WsDir, kind: WsKind, payload: string) {
  messages.value.unshift({ id: ++messageSeq, dir, ts: Date.now(), kind, payload })
  if (messages.value.length > MAX_MESSAGES) {
    messages.value = messages.value.slice(0, MAX_MESSAGES)
    truncated.value = true
  }
}

function appendSystem(text: string) {
  pushMessage('system', 'text', text)
}

function clearMessages() {
  messages.value = []
  truncated.value = false
}

function bytesToBase64(bytes: Uint8Array): string {
  let binary = ''
  const chunk = 0x8000
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk))
  }
  return btoa(binary)
}

function decodeBase64Payload(raw: string): Uint8Array | null {
  const body = raw.slice('base64:'.length).trim()
  if (!body || !/^[A-Za-z0-9+/]+={0,2}$/.test(body)) return null
  try {
    const padded = body.padEnd(Math.ceil(body.length / 4) * 4, '=')
    const binary = atob(padded)
    const out = new Uint8Array(binary.length)
    for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i)
    return out
  } catch {
    return null
  }
}

function displayBytes(bytes: Uint8Array): { kind: WsKind; payload: string } {
  try {
    const text = new TextDecoder('utf-8', { fatal: true }).decode(bytes)
    if (!/[\u0000-\u0008\u000b\u000c\u000e-\u001f]/.test(text)) {
      return { kind: 'text', payload: text }
    }
  } catch { /* fall back to base64 */ }
  return { kind: 'binary', payload: `base64:${bytesToBase64(bytes)}` }
}

async function handleIncoming(data: unknown) {
  if (typeof data === 'string') {
    pushMessage('in', 'text', data)
    return
  }
  let bytes: Uint8Array | null = null
  if (data instanceof ArrayBuffer) {
    bytes = new Uint8Array(data)
  } else if (typeof Blob !== 'undefined' && data instanceof Blob) {
    bytes = new Uint8Array(await data.arrayBuffer())
  } else if (ArrayBuffer.isView(data)) {
    bytes = new Uint8Array(data.buffer, data.byteOffset, data.byteLength)
  }
  if (!bytes) {
    pushMessage('in', 'text', String(data))
    return
  }
  const shown = displayBytes(bytes)
  pushMessage('in', shown.kind, shown.payload)
}

function connect() {
  if (!(props.mockBaseUrl || '').trim()) {
    status.value = 'closed'
    appendSystem(t('try.notConfigured'))
    return
  }
  disconnect(true)
  const url = wsUrl.value
  if (!url) {
    status.value = 'closed'
    appendSystem(t('protocol.tryWsError'))
    return
  }
  const protocols = subprotocolInput.value
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean)
  let socket: WebSocket
  try {
    socket = protocols.length ? new WebSocket(url, protocols) : new WebSocket(url)
  } catch {
    status.value = 'closed'
    appendSystem(t('protocol.tryWsError'))
    return
  }
  socket.binaryType = 'arraybuffer'
  ws.value = socket
  status.value = 'connecting'

  socket.onopen = () => {
    if (ws.value !== socket) return
    status.value = 'connected'
    appendSystem(t('protocol.tryWsConnected'))
  }
  socket.onmessage = (ev: MessageEvent) => {
    if (ws.value !== socket) return
    void handleIncoming(ev.data)
  }
  socket.onerror = () => {
    if (ws.value !== socket) return
    status.value = 'closed'
    appendSystem(t('protocol.tryWsError'))
  }
  socket.onclose = (ev: CloseEvent) => {
    if (ws.value !== socket) return
    ws.value = null
    status.value = 'closed'
    if (ev.wasClean || ev.code === 1000 || ev.code === 1001) {
      appendSystem(t('protocol.tryWsDisconnected'))
    } else {
      appendSystem(t('protocol.tryWsAbnormalClose', { code: ev.code }))
    }
  }
}

function disconnect(quiet = false) {
  const socket = ws.value
  ws.value = null
  if (socket) {
    socket.onopen = null
    socket.onmessage = null
    socket.onerror = null
    socket.onclose = null
    try {
      socket.close()
    } catch { /* ignore */ }
  }
  const wasActive = status.value === 'connecting' || status.value === 'connected'
  if (wasActive || status.value === 'closed') status.value = 'idle'
  if (!quiet && wasActive) appendSystem(t('protocol.tryWsDisconnected'))
}

function sendMessage() {
  const socket = ws.value
  if (!socket || socket.readyState !== WebSocket.OPEN) return
  const raw = payloadInput.value
  if (frameType.value === 'binary') {
    let bytes: Uint8Array
    if (raw.startsWith('base64:')) {
      const decoded = decodeBase64Payload(raw)
      if (!decoded) {
        ElMessage.error(t('protocol.tryWsInvalidBinary'))
        return
      }
      bytes = decoded
    } else {
      bytes = new TextEncoder().encode(raw)
    }
    try {
      socket.send(bytes)
    } catch {
      ElMessage.error(t('protocol.tryWsError'))
      return
    }
    pushMessage('out', 'binary', raw.startsWith('base64:') ? raw : `base64:${bytesToBase64(bytes)}`)
  } else {
    try {
      socket.send(raw)
    } catch {
      ElMessage.error(t('protocol.tryWsError'))
      return
    }
    pushMessage('out', 'text', raw)
  }
  payloadInput.value = ''
}

watch(
  [() => props.apiPath, () => props.initialSubprotocol],
  () => {
    if (props.visible && !active.value) {
      pathInput.value = props.apiPath || '/'
      subprotocolInput.value = props.initialSubprotocol || ''
    }
  },
)

watch(
  () => props.visible,
  (v) => {
    if (!v) {
      disconnect()
      return
    }
    pathInput.value = props.apiPath || '/'
    subprotocolInput.value = props.initialSubprotocol || ''
  },
)

onBeforeUnmount(() => disconnect())
</script>

<style scoped>
.ws-console {
  display: flex;
  flex-direction: column;
  gap: 10px;
  width: 100%;
  max-width: 100%;
  min-width: 0;
  box-sizing: border-box;
  flex: 1 1 auto;
}
.ws-header-limit {
  padding: 6px 10px;
}
.ws-controls {
  display: flex;
  flex-direction: column;
  gap: 8px;
  width: 100%;
  max-width: 100%;
  min-width: 0;
  box-sizing: border-box;
}
.ws-url-bar {
  display: flex;
  align-items: center;
  gap: 6px;
  width: 100%;
  max-width: 100%;
  min-width: 0;
  box-sizing: border-box;
  flex-wrap: nowrap;
}
.ws-path {
  flex: 1 1 0;
  min-width: 0;
  width: auto;
}
.ws-connect-wrap {
  flex: 0 0 auto;
  white-space: nowrap;
}
.ws-status {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  flex: 0 0 auto;
  padding: 2px 8px;
  border: 1px solid var(--mp-color-border-light);
  border-radius: 999px;
  background: var(--mp-color-bg-soft);
  font-size: 11px;
  color: var(--mp-color-text-secondary);
  white-space: nowrap;
}
.ws-status-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--mp-color-text-secondary);
}
.ws-status.is-connecting .ws-status-dot { background: var(--mp-color-warning); }
.ws-status.is-connected .ws-status-dot { background: var(--mp-color-success); }
.ws-status.is-closed .ws-status-dot { background: var(--mp-color-danger); }
.ws-subproto-row {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  max-width: 100%;
  min-width: 0;
  box-sizing: border-box;
}
.ws-subproto-label {
  flex: 0 0 auto;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  white-space: nowrap;
}
.ws-protocols {
  flex: 1 1 0;
  min-width: 0;
  width: auto;
}
.ws-url-line {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0;
  width: 100%;
  max-width: 100%;
  min-width: 0;
  box-sizing: border-box;
}
.ws-url-label {
  flex: none;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
.ws-url {
  flex: 1;
  min-width: 0;
  padding: 3px 6px;
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-sm);
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-secondary);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ws-compose {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: nowrap;
  width: 100%;
  max-width: 100%;
  min-width: 0;
  box-sizing: border-box;
}
.ws-frame-type { width: 82px; flex: 0 0 82px; }
.ws-payload { flex: 1 1 0; min-width: 0; width: auto; }
.ws-send-btn, .ws-clear-btn { flex: 0 0 auto; white-space: nowrap; }
.ws-compose :deep(.el-button + .el-button) { margin-left: 0; }
.ws-messages {
  display: flex;
  flex-direction: column;
  gap: 6px;
  flex: 1 1 240px;
  min-height: 220px;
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
.ws-console :deep(.el-input__inner),
.ws-console :deep(.el-textarea__inner) {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
}
@media (max-width: 400px) {
  .ws-url-bar { flex-wrap: wrap; }
  .ws-path { flex: 1 1 100%; }
  .ws-compose { flex-wrap: wrap; }
  .ws-payload { flex: 1 1 100%; }
}
.ws-empty {
  padding: 18px 8px;
  text-align: center;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
.ws-msg {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 6px 8px;
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-sm);
  background: var(--mp-color-bg-card);
  font-size: 12px;
}
.ws-msg-dir {
  flex: none;
  min-width: 56px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
  white-space: nowrap;
}
.ws-msg.is-out .ws-msg-dir { color: var(--mp-color-primary); }
.ws-msg.is-in .ws-msg-dir { color: var(--mp-color-success); }
.ws-msg.is-system .ws-msg-dir { color: var(--mp-color-text-secondary); }
.ws-msg-time {
  flex: none;
  color: var(--mp-color-text-secondary);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
.ws-msg-kind { flex: none; }
.ws-msg-payload {
  flex: 1;
  min-width: 0;
  margin: 0;
  padding: 0;
  background: transparent;
  color: var(--code-text);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  line-height: 1.5;
  white-space: pre-wrap;
  word-break: break-word;
}
</style>
