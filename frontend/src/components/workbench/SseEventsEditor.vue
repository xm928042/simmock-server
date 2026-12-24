<!--
  SSE 事件帧编辑器（协议 = sse 时的响应体区域）。
  每帧对齐后端 SseEventSpec：event / id / delay_ms / data。
  data 使用 VarTextArea 以支持 `${...}` 变量联想与模板输入；
  底色、边框、文字全部消费 --code-* 变量，随代码区浅/深主题切换。
-->
<template>
  <section class="sse-editor" :aria-label="t('protocol.sseSectionEvents')">
    <div class="sse-toolbar">
      <el-button
        size="small"
        type="primary"
        plain
        :icon="Plus"
        :disabled="readonly"
        @click="addBlankFrame"
      >{{ t('protocol.sseAddBlankEvent') }}</el-button>
      <el-button
        size="small"
        plain
        :icon="Plus"
        :disabled="readonly"
        @click="addDoneFrame"
      >{{ t('protocol.sseAddDoneEvent') }}</el-button>
    </div>

    <p v-if="!frames.length" class="sse-empty">{{ t('protocol.sseEmptyEvents') }}</p>
    <div v-else class="sse-frame-list">
      <article v-for="(frame, idx) in frames" :key="idx" class="sse-frame">
        <header class="sse-frame-head">
          <span class="sse-frame-index">{{ t('protocol.sseFrameIndex', { n: idx + 1 }) }}</span>
          <div class="sse-frame-actions">
            <el-button
              size="small"
              link
              :icon="ArrowUpBold"
              :disabled="readonly || idx === 0"
              :aria-label="t('protocol.sseMoveUp')"
              :title="t('protocol.sseMoveUp')"
              @click="moveFrame(idx, -1)"
            />
            <el-button
              size="small"
              link
              :icon="ArrowDownBold"
              :disabled="readonly || idx === frames.length - 1"
              :aria-label="t('protocol.sseMoveDown')"
              :title="t('protocol.sseMoveDown')"
              @click="moveFrame(idx, 1)"
            />
            <el-button
              size="small"
              link
              class="sse-remove"
              :icon="Delete"
              :disabled="readonly"
              :aria-label="t('protocol.sseRemove')"
              :title="t('protocol.sseRemove')"
              @click="removeFrame(idx)"
            />
          </div>
        </header>

        <div class="sse-frame-body">
          <div class="sse-fields">
            <label class="sse-field">
              <span class="sse-label">{{ t('protocol.sseEventField') }}</span>
              <el-input
                :model-value="frame.event"
                size="small"
                :disabled="readonly"
                :placeholder="t('protocol.sseEventPlaceholder')"
                :aria-label="t('protocol.sseEventField')"
                @update:model-value="(val: string) => updateFrame(idx, { event: val })"
              />
            </label>
            <label class="sse-field">
              <span class="sse-label">{{ t('protocol.sseIdField') }}</span>
              <el-input
                :model-value="frame.id ?? ''"
                size="small"
                :disabled="readonly"
                :placeholder="t('protocol.sseIdPlaceholder')"
                :aria-label="t('protocol.sseIdField')"
                @update:model-value="(val: string) => updateFrame(idx, { id: val === '' ? null : val })"
              />
            </label>
            <div class="sse-field sse-field--delay">
              <label class="sse-label">{{ t('protocol.sseDelayField') }}</label>
              <div class="sse-delay-row">
                <el-input-number
                  :model-value="delayOf(frame)"
                  class="sse-delay-input"
                  size="small"
                  :step="100"
                  :disabled="readonly"
                  controls-position="right"
                  :aria-label="t('protocol.sseDelayField')"
                  @update:model-value="(val: number | undefined) => updateFrame(idx, { delay_ms: Number.isFinite(Number(val)) ? Number(val) : 0 })"
                />
                <span class="sse-unit">{{ t('protocol.sseDelayUnit') }}</span>
              </div>
            </div>
          </div>
          <p v-if="delayWarning(frame)" class="sse-warn" role="status">{{ delayWarning(frame) }}</p>
          <div class="sse-field sse-field--data">
            <span class="sse-label">{{ t('protocol.sseDataField') }}</span>
            <var-text-area
              :model-value="frame.data || ''"
              :rows="2"
              :readonly="readonly"
              :placeholder="t('protocol.sseDataPlaceholder')"
              :project-id="props.projectId"
              :api-id="props.apiId"
              scene="mock_text"
              @update:model-value="(val: string) => updateFrame(idx, { data: val })"
            />
          </div>
        </div>
      </article>
    </div>
  </section>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { ArrowDownBold, ArrowUpBold, Delete, Plus } from '@/components/icons'
import type { SseEventSpec } from '@/api/examples'
import VarTextArea from './VarTextArea.vue'

const props = defineProps<{
  modelValue: SseEventSpec[] | null | undefined
  projectId?: string
  apiId?: string
  readonly?: boolean
}>()
const emit = defineEmits<{ (e: 'update:modelValue', v: SseEventSpec[]): void }>()

const { t } = useI18n()

const frames = computed<SseEventSpec[]>(() =>
  Array.isArray(props.modelValue) ? props.modelValue : [],
)

function emitFrames(next: SseEventSpec[]): void {
  if (props.readonly) return
  emit('update:modelValue', next.map((frame) => ({ ...frame })))
}

function updateFrame(idx: number, patch: Partial<SseEventSpec>): void {
  emitFrames(
    frames.value.map((frame, i) => (i === idx ? { ...frame, ...patch } : { ...frame })),
  )
}

function addBlankFrame(): void {
  emitFrames([
    ...frames.value.map((frame) => ({ ...frame })),
    { event: 'message', id: null, delay_ms: 0, data: '' },
  ])
}

function addDoneFrame(): void {
  emitFrames([
    ...frames.value.map((frame) => ({ ...frame })),
    { event: 'done', id: null, delay_ms: 0, data: '[DONE]' },
  ])
}

function moveFrame(idx: number, delta: number): void {
  const target = idx + delta
  if (target < 0 || target >= frames.value.length) return
  const next = frames.value.map((frame) => ({ ...frame }))
  const tmp = next[idx]
  next[idx] = next[target]
  next[target] = tmp
  emitFrames(next)
}

function removeFrame(idx: number): void {
  emitFrames(frames.value.filter((_, i) => i !== idx).map((frame) => ({ ...frame })))
}

function delayOf(frame: SseEventSpec): number {
  const n = Number(frame.delay_ms)
  return Number.isFinite(n) ? n : 0
}

function delayWarning(frame: SseEventSpec): string {
  const n = Number(frame.delay_ms)
  if (!Number.isFinite(n) || n < 0) return t('protocol.sseDelayRangeError')
  if (n > 30000) return t('protocol.sseDelayOverLimit')
  return ''
}
</script>

<style scoped>
.sse-editor {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
  padding: 0;
  border: 0;
  background: transparent;
  color: var(--code-text);
}
.sse-toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  flex: 0 0 auto;
}
.sse-empty {
  margin: 0;
  padding: 18px 10px;
  text-align: center;
  font-size: 12px;
  color: var(--code-text-secondary);
}
.sse-frame-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
}
.sse-frame {
  display: flex;
  flex-direction: column;
  min-width: 0;
  border: 1px solid var(--code-border);
  border-radius: var(--mp-radius-md);
  background: var(--code-bg-soft);
  overflow: hidden;
}
.sse-frame-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 5px 10px;
  background: var(--code-bg-chip);
  border-bottom: 1px solid var(--code-border);
}
.sse-frame-index {
  font-size: 11px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  color: var(--code-text-secondary);
  white-space: nowrap;
}
.sse-frame-actions {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  flex-wrap: nowrap;
  flex: 0 0 auto;
}
.sse-frame-actions :deep(.el-button + .el-button) {
  margin-left: 0;
}
.sse-frame-body {
  padding: 8px 10px;
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
}
.sse-fields {
  display: grid;
  grid-template-columns: minmax(0, 1.1fr) minmax(0, 0.9fr) 144px;
  gap: 8px;
  align-items: start;
  min-width: 0;
}
.sse-field {
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
  font-size: 11px;
  color: var(--code-text-secondary);
}
.sse-field--delay {
  min-width: 0;
}
.sse-delay-row {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: nowrap;
  min-width: 0;
}
.sse-delay-input {
  width: 112px;
  flex: 0 0 112px;
}
.sse-label {
  font-size: 11px;
  color: var(--code-text-secondary);
}
.sse-unit {
  font-size: 11px;
  color: var(--code-text-secondary);
  white-space: nowrap;
  flex: none;
}
.sse-field--data {
  gap: 3px;
}
.sse-warn {
  margin: 0;
  font-size: 11px;
  color: var(--code-warn-text-strong);
}
.sse-remove {
  color: var(--mp-color-danger);
}
.sse-editor :deep(.el-input__inner),
.sse-editor :deep(.el-textarea__inner) {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
}
.sse-editor :deep(.el-textarea__inner) {
  line-height: 18px;
  padding: 5px 8px;
}
@media (max-width: 640px) {
  .sse-fields {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
  .sse-field--delay {
    grid-column: 1 / -1;
  }
}
</style>
