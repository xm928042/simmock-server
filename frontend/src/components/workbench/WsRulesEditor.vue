<!--
  WebSocket 规则编辑器（协议 = websocket 时的响应体区域）。
  三段子页签：建连推送 on_connect / 消息回复 on_message / 定时推送 interval_push。
  帧载荷使用 VarTextArea 支持 `${...}` 变量联想；全部读写受控于 modelValue。
-->
<template>
  <section class="wsr-editor" :aria-label="t('protocol.wsRulesTabLabel')">
    <div class="wsr-topbar">
      <div class="wsr-tabs" role="tablist" :aria-label="t('protocol.wsRulesTabLabel')">
        <button
          v-for="tab in tabs"
          :key="tab.value"
          type="button"
          role="tab"
          class="wsr-tab"
          :class="{ 'is-on': activeTab === tab.value }"
          :aria-selected="activeTab === tab.value ? 'true' : 'false'"
          :tabindex="activeTab === tab.value ? 0 : -1"
          :data-wsr-tab="tab.value"
          @click="activeTab = tab.value"
          @keydown="onTabKeydown($event, tab.value)"
        >{{ tab.label }}</button>
      </div>
      <el-button
        v-if="!readonly && activeTab === 'on_connect'"
        size="small"
        type="primary"
        plain
        :icon="Plus"
        @click="addConnectFrame"
      >{{ t('protocol.wsAddConnectFrame') }}</el-button>
      <el-button
        v-if="!readonly && activeTab === 'on_message'"
        size="small"
        type="primary"
        plain
        :icon="Plus"
        @click="addMessageRule"
      >{{ t('protocol.wsAddMessageRule') }}</el-button>
    </div>

    <!-- 建连推送 -->
    <div v-show="activeTab === 'on_connect'" class="wsr-pane" role="tabpanel">
      <p v-if="!rules.on_connect.length" class="wsr-empty">{{ t('protocol.wsOnConnectEmpty') }}</p>
      <div v-else class="wsr-frame-list">
        <div v-for="(frame, idx) in rules.on_connect" :key="`connect-${idx}`" class="wsr-frame-item">
          <div class="wsr-frame-box">
            <div class="wsr-frame-bar">
              <span class="wsr-frame-id">
                <span class="wsr-frame-no">#{{ idx + 1 }}</span>
                <span class="wsr-frame-label">{{ t('protocol.wsPayload') }}</span>
              </span>
              <span class="wsr-frame-tools">
                <div class="wsr-type-seg" role="group" :aria-label="t('protocol.wsFrameType')">
                  <button
                    type="button"
                    class="wsr-type-btn"
                    :class="{ 'is-on': frame.frame_type !== 'binary' }"
                    :disabled="readonly"
                    :aria-pressed="frame.frame_type !== 'binary' ? 'true' : 'false'"
                    @click="updateConnectFrame(idx, { frame_type: 'text' })"
                  >{{ t('protocol.wsFrameTypeText') }}</button>
                  <button
                    type="button"
                    class="wsr-type-btn"
                    :class="{ 'is-on': frame.frame_type === 'binary' }"
                    :disabled="readonly"
                    :aria-pressed="frame.frame_type === 'binary' ? 'true' : 'false'"
                    @click="updateConnectFrame(idx, { frame_type: 'binary' })"
                  >{{ t('protocol.wsFrameTypeBinary') }}</button>
                </div>
                <div class="wsr-frame-ops">
                  <el-button
                    size="small" link :icon="ArrowUpBold"
                    :disabled="readonly || idx === 0"
                    :aria-label="t('protocol.actionMoveUp')"
                    :title="t('protocol.actionMoveUp')"
                    @click="moveConnectFrame(idx, -1)"
                  />
                  <el-button
                    size="small" link :icon="ArrowDownBold"
                    :disabled="readonly || idx === rules.on_connect.length - 1"
                    :aria-label="t('protocol.actionMoveDown')"
                    :title="t('protocol.actionMoveDown')"
                    @click="moveConnectFrame(idx, 1)"
                  />
                  <el-button
                    v-if="!readonly"
                    size="small" link class="wsr-remove" :icon="Delete"
                    :aria-label="t('protocol.actionRemove')"
                    :title="t('protocol.actionRemove')"
                    @click="removeConnectFrame(idx)"
                  />
                </div>
              </span>
            </div>
            <div class="wsr-frame-editor">
              <var-text-area
                :model-value="frame.payload || ''"
                :rows="2"
                :readonly="readonly"
                :placeholder="frame.frame_type === 'binary' ? t('protocol.wsBinaryHint') : t('protocol.wsPayloadPlaceholder')"
                :project-id="props.projectId"
                :api-id="props.apiId"
                scene="mock_text"
                @update:model-value="(val: string) => updateConnectFrame(idx, { payload: val })"
              />
            </div>
          </div>
          <p v-if="binaryPayloadError(frame.frame_type, frame.payload)" class="wsr-warn" role="alert">{{ binaryPayloadError(frame.frame_type, frame.payload) }}</p>
          <p v-else-if="frame.frame_type === 'binary'" class="wsr-hint">{{ t('protocol.wsBinaryHint') }}</p>
        </div>
      </div>
    </div>

    <!-- 消息回复 -->
    <div v-show="activeTab === 'on_message'" class="wsr-pane" role="tabpanel">
      <p v-if="!rules.on_message.length" class="wsr-empty">{{ t('protocol.wsOnMessageEmpty') }}</p>
      <div v-else class="wsr-card-list">
        <article v-for="(rule, ruleIdx) in rules.on_message" :key="`rule-${ruleIdx}`" class="wsr-card">
          <header class="wsr-card-head">
            <span class="wsr-card-idx">{{ t('protocol.wsRuleIndex', { n: ruleIdx + 1 }) }}</span>
            <div class="wsr-card-actions">
              <el-button
                size="small" link :icon="ArrowUpBold"
                :disabled="readonly || ruleIdx === 0"
                :aria-label="t('protocol.actionMoveUp')"
                :title="t('protocol.actionMoveUp')"
                @click="moveMessageRule(ruleIdx, -1)"
              />
              <el-button
                size="small" link :icon="ArrowDownBold"
                :disabled="readonly || ruleIdx === rules.on_message.length - 1"
                :aria-label="t('protocol.actionMoveDown')"
                :title="t('protocol.actionMoveDown')"
                @click="moveMessageRule(ruleIdx, 1)"
              />
              <el-button
                v-if="!readonly"
                size="small" link class="wsr-remove" :icon="Delete"
                :aria-label="t('protocol.wsRemoveRule')"
                :title="t('protocol.wsRemoveRule')"
                @click="removeMessageRule(ruleIdx)"
              />
            </div>
          </header>
          <div class="wsr-card-body">
            <div class="wsr-cond-grid" :class="{ 'is-no-value': !showsValueInput(rule.match_operator) }">
              <label class="wsr-field">
                <span class="wsr-label">{{ t('protocol.wsMatchOperator') }}</span>
                <el-select
                  :model-value="rule.match_operator"
                  size="small"
                  :disabled="readonly"
                  :aria-label="t('protocol.wsMatchOperator')"
                  @update:model-value="(val: string) => updateMessageRule(ruleIdx, { match_operator: val })"
                >
                  <el-option
                    v-for="o in operatorOptionsFor(rule.match_operator)"
                    :key="o.value"
                    :label="o.label"
                    :value="o.value"
                  />
                </el-select>
              </label>
              <label v-if="showsValueInput(rule.match_operator)" class="wsr-field">
                <span class="wsr-label">{{ t('protocol.wsMatchValue') }}</span>
                <el-input
                  :model-value="rule.match_value"
                  size="small"
                  :disabled="readonly"
                  :placeholder="t('protocol.wsMatchValuePlaceholder')"
                  :aria-label="t('protocol.wsMatchValue')"
                  @update:model-value="(val: string) => updateMessageRule(ruleIdx, { match_value: val })"
                />
              </label>
              <div class="wsr-field wsr-field--delay">
                <label class="wsr-label">{{ t('protocol.wsReplyDelay') }}</label>
                <div class="wsr-delay-row">
                  <el-input-number
                    :model-value="replyDelayOf(rule)"
                    class="wsr-delay-input"
                    size="small"
                    :step="100"
                    :disabled="readonly"
                    controls-position="right"
                    :aria-label="t('protocol.wsReplyDelay')"
                    @update:model-value="(val: number | undefined) => updateMessageRule(ruleIdx, { reply_delay_ms: Number.isFinite(Number(val)) ? Number(val) : 0 })"
                  />
                  <span class="wsr-unit">ms</span>
                </div>
              </div>
            </div>
            <p v-if="replyDelayError(rule)" class="wsr-warn" role="status">{{ replyDelayError(rule) }}</p>

            <div class="wsr-replies">
              <div class="wsr-replies-head">
                <span class="wsr-label">{{ t('protocol.wsRepliesTitle', { n: rule.replies.length }) }}</span>
                <el-button
                  v-if="!readonly"
                  size="small"
                  plain
                  :icon="Plus"
                  @click="addReply(ruleIdx)"
                >{{ t('protocol.wsAddReplyFrame') }}</el-button>
              </div>
              <p v-if="!rule.replies.length" class="wsr-empty wsr-empty--inline">{{ t('protocol.wsRepliesEmpty') }}</p>
              <div v-else class="wsr-reply-list">
                <div v-for="(reply, replyIdx) in rule.replies" :key="`reply-${ruleIdx}-${replyIdx}`" class="wsr-frame-item">
                  <div class="wsr-frame-box">
                    <div class="wsr-frame-bar">
                      <span class="wsr-frame-id">
                        <span class="wsr-frame-no">#{{ replyIdx + 1 }}</span>
                        <span class="wsr-frame-label">{{ t('protocol.wsPayload') }}</span>
                      </span>
                      <span class="wsr-frame-tools">
                        <div class="wsr-type-seg" role="group" :aria-label="t('protocol.wsFrameType')">
                          <button
                            type="button"
                            class="wsr-type-btn"
                            :class="{ 'is-on': reply.frame_type !== 'binary' }"
                            :disabled="readonly"
                            :aria-pressed="reply.frame_type !== 'binary' ? 'true' : 'false'"
                            @click="updateReply(ruleIdx, replyIdx, { frame_type: 'text' })"
                          >{{ t('protocol.wsFrameTypeText') }}</button>
                          <button
                            type="button"
                            class="wsr-type-btn"
                            :class="{ 'is-on': reply.frame_type === 'binary' }"
                            :disabled="readonly"
                            :aria-pressed="reply.frame_type === 'binary' ? 'true' : 'false'"
                            @click="updateReply(ruleIdx, replyIdx, { frame_type: 'binary' })"
                          >{{ t('protocol.wsFrameTypeBinary') }}</button>
                        </div>
                        <div v-if="!readonly" class="wsr-frame-ops">
                          <el-button
                            size="small" link class="wsr-remove" :icon="Delete"
                            :aria-label="t('protocol.actionRemove')"
                            :title="t('protocol.actionRemove')"
                            @click="removeReply(ruleIdx, replyIdx)"
                          />
                        </div>
                      </span>
                    </div>
                    <div class="wsr-frame-editor">
                      <var-text-area
                        :model-value="reply.payload || ''"
                        :rows="2"
                        :readonly="readonly"
                        :placeholder="reply.frame_type === 'binary' ? t('protocol.wsBinaryHint') : t('protocol.wsPayloadPlaceholder')"
                        :project-id="props.projectId"
                        :api-id="props.apiId"
                        scene="mock_text"
                        @update:model-value="(val: string) => updateReply(ruleIdx, replyIdx, { payload: val })"
                      />
                    </div>
                  </div>
                  <p v-if="binaryPayloadError(reply.frame_type, reply.payload)" class="wsr-warn" role="alert">{{ binaryPayloadError(reply.frame_type, reply.payload) }}</p>
                  <p v-else-if="reply.frame_type === 'binary'" class="wsr-hint">{{ t('protocol.wsBinaryHint') }}</p>
                </div>
              </div>
            </div>
          </div>
        </article>
      </div>
    </div>

    <!-- 定时推送 -->
    <div v-show="activeTab === 'interval_push'" class="wsr-pane" role="tabpanel">
      <article class="wsr-card">
        <div class="wsr-card-body">
          <div class="wsr-interval-row">
            <label class="wsr-switch-row">
              <span class="wsr-label">{{ t('protocol.wsIntervalEnabled') }}</span>
              <el-switch
                :model-value="interval.enabled"
                :disabled="readonly"
                :aria-label="t('protocol.wsIntervalEnabled')"
                @update:model-value="(val: string | number | boolean) => updateInterval({ enabled: Boolean(val) })"
              />
            </label>
            <div class="wsr-field wsr-field--delay">
              <label class="wsr-label">{{ t('protocol.wsIntervalMs') }}</label>
              <div class="wsr-delay-row">
                <el-input-number
                  :model-value="intervalMsOf()"
                  class="wsr-delay-input"
                  size="small"
                  :step="100"
                  :disabled="readonly"
                  controls-position="right"
                  :aria-label="t('protocol.wsIntervalMs')"
                  @update:model-value="(val: number | undefined) => updateInterval({ interval_ms: Number.isFinite(Number(val)) ? Number(val) : 0 })"
                />
                <span class="wsr-unit">ms</span>
              </div>
            </div>
          </div>
          <p v-if="intervalError()" class="wsr-warn" role="status">{{ intervalError() }}</p>
          <div class="wsr-frame-item">
            <div class="wsr-frame-box">
              <div class="wsr-frame-bar">
                <span class="wsr-frame-id">
                  <span class="wsr-frame-label">{{ t('protocol.wsIntervalPayload') }}</span>
                </span>
                <span class="wsr-frame-tools">
                  <div class="wsr-type-seg" role="group" :aria-label="t('protocol.wsFrameType')">
                    <button
                      type="button"
                      class="wsr-type-btn"
                      :class="{ 'is-on': interval.frame_type !== 'binary' }"
                      :disabled="readonly"
                      :aria-pressed="interval.frame_type !== 'binary' ? 'true' : 'false'"
                      @click="updateInterval({ frame_type: 'text' })"
                    >{{ t('protocol.wsFrameTypeText') }}</button>
                    <button
                      type="button"
                      class="wsr-type-btn"
                      :class="{ 'is-on': interval.frame_type === 'binary' }"
                      :disabled="readonly"
                      :aria-pressed="interval.frame_type === 'binary' ? 'true' : 'false'"
                      @click="updateInterval({ frame_type: 'binary' })"
                    >{{ t('protocol.wsFrameTypeBinary') }}</button>
                  </div>
                </span>
              </div>
              <div class="wsr-frame-editor">
                <var-text-area
                  :model-value="interval.payload || ''"
                  :rows="3"
                  :readonly="readonly"
                  :placeholder="interval.frame_type === 'binary' ? t('protocol.wsBinaryHint') : t('protocol.wsPayloadPlaceholder')"
                  :project-id="props.projectId"
                  :api-id="props.apiId"
                  scene="mock_text"
                  @update:model-value="(val: string) => updateInterval({ payload: val })"
                />
              </div>
            </div>
            <p v-if="binaryPayloadError(interval.frame_type, interval.payload)" class="wsr-warn" role="alert">{{ binaryPayloadError(interval.frame_type, interval.payload) }}</p>
            <p v-else-if="interval.frame_type === 'binary'" class="wsr-hint">{{ t('protocol.wsBinaryHint') }}</p>
          </div>
        </div>
      </article>
    </div>
  </section>
</template>

<script lang="ts">
import type { WsRulesSpec as WsRulesSpecType } from '@/api/examples'

export function isValidWsBase64Content(raw: string): boolean {
  let encoded = (raw || '').trim()
  if (/^base64:/i.test(encoded)) encoded = encoded.slice('base64:'.length)
  encoded = encoded.replace(/\s+/g, '')
  if (!encoded || encoded.length % 4 !== 0) return false
  if (!/^[A-Za-z0-9+/]*={0,2}$/.test(encoded)) return false
  try {
    atob(encoded)
    return true
  } catch {
    return false
  }
}

export function validateWsRules(rules?: WsRulesSpecType | null): string | null {
  if (!rules) return null
  const checkBinary = (frameType?: string, payload?: string): boolean => {
    if (frameType !== 'binary') return true
    const text = (payload || '').trim()
    if (!text) return true
    if (!/^base64:/i.test(text)) return false
    if (text.includes('${')) return true
    return isValidWsBase64Content(text)
  }
  for (const frame of rules.on_connect || []) {
    if (!checkBinary(frame?.frame_type, frame?.payload)) return 'protocol.wsBinaryInvalid'
  }
  for (const rule of rules.on_message || []) {
    const delay = Number(rule?.reply_delay_ms ?? 0)
    if (!Number.isFinite(delay) || delay < 0 || delay > 30000) return 'protocol.wsReplyDelayRangeError'
    for (const reply of rule?.replies || []) {
      if (!checkBinary(reply?.frame_type, reply?.payload)) return 'protocol.wsBinaryInvalid'
    }
  }
  if (rules.interval_push?.enabled) {
    const ms = Number(rules.interval_push.interval_ms)
    if (!Number.isFinite(ms) || ms < 10 || ms > 30000) return 'protocol.wsIntervalRangeError'
    if (!checkBinary(rules.interval_push.frame_type, rules.interval_push.payload)) {
      return 'protocol.wsBinaryInvalid'
    }
  }
  return null
}
</script>

<script setup lang="ts">
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { ArrowDownBold, ArrowUpBold, Delete, Plus } from '@/components/icons'
import type {
  WsFrameSpec,
  WsIntervalPushSpec,
  WsOnMessageRule,
  WsRulesSpec,
} from '@/api/examples'
import VarTextArea from './VarTextArea.vue'
import {
  localizedOperatorOptions,
  resolveOperatorOptions,
  showsValueInput,
} from '@/utils/matchOps'

const props = defineProps<{
  modelValue: WsRulesSpec | null | undefined
  projectId?: string
  apiId?: string
  readonly?: boolean
}>()
const emit = defineEmits<{ (e: 'update:modelValue', v: WsRulesSpec): void }>()

const { t } = useI18n()

type SubTab = 'on_connect' | 'on_message' | 'interval_push'
const TAB_ORDER: SubTab[] = ['on_connect', 'on_message', 'interval_push']
const activeTab = ref<SubTab>('on_connect')

function onTabKeydown(e: KeyboardEvent, current: SubTab): void {
  let next = -1
  const at = TAB_ORDER.indexOf(current)
  if (e.key === 'ArrowRight') next = (at + 1) % TAB_ORDER.length
  else if (e.key === 'ArrowLeft') next = (at - 1 + TAB_ORDER.length) % TAB_ORDER.length
  else return
  e.preventDefault()
  const nextTab = TAB_ORDER[next]
  activeTab.value = nextTab
  const root = e.currentTarget instanceof HTMLElement
    ? e.currentTarget.closest('.wsr-tabs')
    : null
  root?.querySelector<HTMLButtonElement>(`[data-wsr-tab="${nextTab}"]`)?.focus()
}

function normalizeFrame(raw?: Partial<WsFrameSpec> | null): WsFrameSpec {
  return {
    frame_type: raw?.frame_type === 'binary' ? 'binary' : 'text',
    payload: typeof raw?.payload === 'string' ? raw.payload : '',
  }
}

function normalizeRule(raw?: Partial<WsOnMessageRule> | null): WsOnMessageRule {
  return {
    match_operator: typeof raw?.match_operator === 'string' && raw.match_operator
      ? raw.match_operator
      : 'equalTo',
    match_value: typeof raw?.match_value === 'string' ? raw.match_value : '',
    reply_delay_ms: typeof raw?.reply_delay_ms === 'number' && Number.isFinite(raw.reply_delay_ms)
      ? raw.reply_delay_ms
      : 0,
    replies: Array.isArray(raw?.replies) ? raw.replies.map((f) => normalizeFrame(f)) : [],
  }
}

function intervalDefault(): WsIntervalPushSpec {
  return { enabled: false, interval_ms: 1000, frame_type: 'text', payload: '' }
}

function normalizeInterval(raw?: Partial<WsIntervalPushSpec> | null): WsIntervalPushSpec | null {
  if (!raw) return null
  return {
    enabled: raw.enabled === true,
    interval_ms: typeof raw.interval_ms === 'number' && Number.isFinite(raw.interval_ms)
      ? raw.interval_ms
      : 1000,
    frame_type: raw.frame_type === 'binary' ? 'binary' : 'text',
    payload: typeof raw.payload === 'string' ? raw.payload : '',
  }
}

function normalizeRules(raw?: WsRulesSpec | null): WsRulesSpec {
  return {
    on_connect: Array.isArray(raw?.on_connect) ? raw.on_connect.map((f) => normalizeFrame(f)) : [],
    on_message: Array.isArray(raw?.on_message) ? raw.on_message.map((r) => normalizeRule(r)) : [],
    interval_push: normalizeInterval(raw?.interval_push ?? null),
  }
}

function cloneRules(src: WsRulesSpec): WsRulesSpec {
  return {
    on_connect: src.on_connect.map((f) => ({ ...f })),
    on_message: src.on_message.map((rule) => ({
      ...rule,
      replies: rule.replies.map((f) => ({ ...f })),
    })),
    interval_push: src.interval_push ? { ...src.interval_push } : null,
  }
}

const rules = computed<WsRulesSpec>(() => normalizeRules(props.modelValue))
const interval = computed<WsIntervalPushSpec>(() => rules.value.interval_push ?? intervalDefault())
const baseOperatorOptions = computed(() => localizedOperatorOptions())

function operatorOptionsFor(current: string): { label: string; value: string }[] {
  return resolveOperatorOptions(baseOperatorOptions.value, current)
}

const tabs = computed<{ value: SubTab; label: string }[]>(() => [
  { value: 'on_connect', label: t('protocol.wsSectionOnConnect', { n: rules.value.on_connect.length }) },
  { value: 'on_message', label: t('protocol.wsSectionOnMessage', { n: rules.value.on_message.length }) },
  { value: 'interval_push', label: t('protocol.wsSectionIntervalPush') },
])

function emitRules(next: WsRulesSpec): void {
  if (props.readonly) return
  emit('update:modelValue', cloneRules(next))
}

function addConnectFrame(): void {
  const next = cloneRules(rules.value)
  next.on_connect.push({ frame_type: 'text', payload: '' })
  emitRules(next)
}

function updateConnectFrame(idx: number, patch: Partial<WsFrameSpec>): void {
  const next = cloneRules(rules.value)
  const frame = next.on_connect[idx]
  if (!frame) return
  next.on_connect[idx] = { ...frame, ...patch }
  emitRules(next)
}

function moveConnectFrame(idx: number, delta: number): void {
  const next = cloneRules(rules.value)
  const target = idx + delta
  if (target < 0 || target >= next.on_connect.length) return
  const tmp = next.on_connect[idx]
  next.on_connect[idx] = next.on_connect[target]
  next.on_connect[target] = tmp
  emitRules(next)
}

function removeConnectFrame(idx: number): void {
  const next = cloneRules(rules.value)
  next.on_connect.splice(idx, 1)
  emitRules(next)
}

function addMessageRule(): void {
  const next = cloneRules(rules.value)
  next.on_message.push({
    match_operator: 'equalTo',
    match_value: '',
    reply_delay_ms: 0,
    replies: [],
  })
  emitRules(next)
}

function updateMessageRule(idx: number, patch: Partial<WsOnMessageRule>): void {
  const next = cloneRules(rules.value)
  const rule = next.on_message[idx]
  if (!rule) return
  next.on_message[idx] = { ...rule, ...patch }
  emitRules(next)
}

function removeMessageRule(idx: number): void {
  const next = cloneRules(rules.value)
  next.on_message.splice(idx, 1)
  emitRules(next)
}

function moveMessageRule(idx: number, delta: number): void {
  const next = cloneRules(rules.value)
  const target = idx + delta
  if (target < 0 || target >= next.on_message.length) return
  const tmp = next.on_message[idx]
  next.on_message[idx] = next.on_message[target]
  next.on_message[target] = tmp
  emitRules(next)
}

function addReply(ruleIdx: number): void {
  const next = cloneRules(rules.value)
  const rule = next.on_message[ruleIdx]
  if (!rule) return
  rule.replies.push({ frame_type: 'text', payload: '' })
  emitRules(next)
}

function updateReply(ruleIdx: number, replyIdx: number, patch: Partial<WsFrameSpec>): void {
  const next = cloneRules(rules.value)
  const rule = next.on_message[ruleIdx]
  const reply = rule?.replies[replyIdx]
  if (!rule || !reply) return
  rule.replies[replyIdx] = { ...reply, ...patch }
  emitRules(next)
}

function removeReply(ruleIdx: number, replyIdx: number): void {
  const next = cloneRules(rules.value)
  const rule = next.on_message[ruleIdx]
  if (!rule) return
  rule.replies.splice(replyIdx, 1)
  emitRules(next)
}

function updateInterval(patch: Partial<WsIntervalPushSpec>): void {
  const next = cloneRules(rules.value)
  const base = next.interval_push ?? intervalDefault()
  next.interval_push = { ...base, ...patch }
  emitRules(next)
}

function replyDelayOf(rule: WsOnMessageRule): number {
  const n = Number(rule.reply_delay_ms)
  return Number.isFinite(n) ? n : 0
}

function replyDelayError(rule: WsOnMessageRule): string {
  const n = Number(rule.reply_delay_ms)
  if (!Number.isFinite(n) || n < 0 || n > 30000) return t('protocol.wsReplyDelayRangeError')
  return ''
}

function isValidBase64Content(raw: string): boolean {
  return isValidWsBase64Content(raw)
}

function binaryPayloadError(frameType?: string, payload?: string): string {
  if (frameType !== 'binary') return ''
  const text = (payload || '').trim()
  if (!text) return ''
  if (text.includes('${')) {
    return /^base64:/i.test(text) ? '' : t('protocol.wsBinaryInvalid')
  }
  if (!/^base64:/i.test(text)) return t('protocol.wsBinaryInvalid')
  if (!isValidBase64Content(text)) return t('protocol.wsBinaryInvalid')
  return ''
}

function intervalMsOf(): number {
  const n = Number(interval.value.interval_ms)
  return Number.isFinite(n) ? n : 0
}

function intervalError(): string {
  if (!interval.value.enabled) return ''
  const n = Number(interval.value.interval_ms)
  if (!Number.isFinite(n) || n < 10 || n > 30000) return t('protocol.wsIntervalRangeError')
  return ''
}
</script>

<style scoped>
.wsr-editor {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
  min-height: 0;
}
.wsr-topbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.wsr-tabs {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 2px;
  border: 1px solid var(--code-border);
  border-radius: var(--mp-radius-md);
  background: var(--code-bg-chip);
  flex-wrap: wrap;
}
.wsr-tab {
  appearance: none;
  border: 1px solid transparent;
  border-radius: var(--mp-radius-sm);
  background: transparent;
  color: var(--code-text-secondary);
  font-size: 12px;
  line-height: 1.4;
  padding: 4px 8px;
  cursor: pointer;
}
.wsr-tab:hover {
  background: var(--code-bg-hover);
  color: var(--code-text);
}
.wsr-tab.is-on {
  background: var(--code-bg-soft);
  color: var(--code-text);
  font-weight: 500;
  box-shadow: var(--mp-shadow-sm);
  border-color: transparent;
}
.wsr-pane {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
}
.wsr-empty {
  margin: 0;
  padding: 14px 10px;
  text-align: center;
  font-size: 12px;
  color: var(--code-text-secondary);
}
.wsr-empty--inline {
  padding: 8px;
  text-align: left;
}
.wsr-card-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
}
.wsr-card {
  border: 1px solid var(--code-border);
  border-radius: var(--mp-radius-md);
  background: var(--code-bg-soft);
  overflow: hidden;
  min-width: 0;
}
.wsr-card-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 5px 10px;
  background: var(--code-bg-chip);
  border-bottom: 1px solid var(--code-border);
}
.wsr-card-idx {
  font-size: 11px;
  font-weight: 600;
  color: var(--code-text-secondary);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
.wsr-card-actions {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  flex-wrap: nowrap;
  flex: 0 0 auto;
}
.wsr-card-actions :deep(.el-button + .el-button) {
  margin-left: 0;
}
.wsr-card-body {
  padding: 8px 10px;
  display: flex;
  flex-direction: column;
  gap: 6px;
  min-width: 0;
}
.wsr-frame-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
}
.wsr-frame-item {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.wsr-frame-box {
  display: flex;
  flex-direction: column;
  width: 100%;
  min-width: 0;
  box-sizing: border-box;
  border: 1px solid var(--code-border);
  border-radius: var(--mp-radius-sm);
  background: var(--code-bg);
  overflow: hidden;
  transition: border-color 150ms ease, box-shadow 150ms ease;
}
.wsr-frame-box:hover {
  border-color: var(--code-border-strong);
}
.wsr-frame-box:focus-within {
  border-color: var(--mp-color-primary);
  box-shadow: 0 0 0 3px var(--mp-color-primary-soft);
}
.wsr-frame-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 10px;
  padding: 5px 8px 5px 10px;
  background: var(--code-bg-chip);
  border-bottom: 1px solid var(--code-border);
}
.wsr-frame-id {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.wsr-frame-no {
  font-size: 11.5px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  line-height: 1;
  color: var(--code-text-secondary);
}
.wsr-frame-label {
  font-size: 12px;
  font-weight: 500;
  line-height: 1.4;
  color: var(--code-text);
  white-space: nowrap;
}
.wsr-frame-tools {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  margin-left: auto;
}
.wsr-frame-ops {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding-left: 6px;
  border-left: 1px solid var(--code-border);
}
.wsr-frame-ops :deep(.el-button + .el-button) {
  margin-left: 0;
}
.wsr-type-seg {
  display: inline-flex;
  align-items: center;
  padding: 1px;
  border: 1px solid var(--code-border);
  border-radius: 5px;
  background: var(--code-bg);
}
.wsr-type-btn {
  appearance: none;
  border: 0;
  height: 22px;
  padding: 0 8px;
  border-radius: 3px;
  background: transparent;
  color: var(--code-text-secondary);
  font-size: 11.5px;
  line-height: 1;
  cursor: pointer;
  white-space: nowrap;
}
.wsr-type-btn.is-on {
  background: var(--code-bg-selected);
  color: var(--code-tok-key);
  font-weight: 600;
}
.wsr-type-btn:disabled {
  cursor: default;
  opacity: 0.7;
}
.wsr-frame-editor {
  flex: 1 1 0;
  min-width: 0;
}
.wsr-frame-editor :deep(.el-textarea__inner) {
  border: 0 !important;
  box-shadow: none !important;
  border-radius: 0 !important;
  background: transparent !important;
  padding: 8px 10px 10px;
  min-height: 56px;
}
.wsr-field {
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
  font-size: 11px;
  color: var(--code-text-secondary);
}
.wsr-label {
  font-size: 11px;
  color: var(--code-text-secondary);
}
.wsr-cond-grid {
  display: grid;
  grid-template-columns: 124px minmax(0, 1fr) 144px;
  gap: 8px;
  align-items: start;
  min-width: 0;
}
.wsr-cond-grid.is-no-value {
  grid-template-columns: minmax(140px, 1fr) 144px;
}
.wsr-delay-row {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: nowrap;
}
.wsr-delay-input {
  width: 112px;
  flex: 0 0 112px;
}
.wsr-unit {
  font-size: 11px;
  color: var(--code-text-secondary);
  white-space: nowrap;
  flex: none;
}
.wsr-hint,
.wsr-warn {
  margin: 0;
  font-size: 11px;
  line-height: 1.5;
}
.wsr-hint {
  color: var(--code-text-secondary);
}
.wsr-warn {
  color: var(--code-warn-text-strong);
}
.wsr-remove {
  color: var(--mp-color-danger);
}
.wsr-replies {
  display: flex;
  flex-direction: column;
  gap: 6px;
  min-width: 0;
  padding-top: 4px;
  border-top: 1px solid var(--code-border);
}
.wsr-replies-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.wsr-reply-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
}
.wsr-interval-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
}
.wsr-switch-row {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  font-size: 12px;
  color: var(--code-text);
}
.wsr-editor :deep(.el-input__inner),
.wsr-editor :deep(.el-textarea__inner) {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
}
.wsr-editor :deep(.el-textarea__inner) {
  line-height: 18px;
}
@media (max-width: 640px) {
  .wsr-cond-grid,
  .wsr-cond-grid.is-no-value {
    grid-template-columns: minmax(0, 1fr);
  }
}
@media (max-width: 460px) {
  .wsr-frame-id {
    width: 100%;
  }
  .wsr-frame-tools {
    width: 100%;
    justify-content: space-between;
  }
  .wsr-type-btn {
    padding: 0 7px;
  }
}
</style>
