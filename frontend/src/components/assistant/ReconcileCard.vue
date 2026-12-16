<!--
  对账卡。
  平台**不代查外部系统事实**：这里只展示已知事实（工具、ordinal/代次、派发与
  截止时间、输入摘要、状态），由处理人在外部系统核实后填写证据并给出结论。
  「取消任务 ≠ 债务清除」：任务已取消时卡片仍只读展示未决 effect。
-->
<template>
  <section class="rc" :aria-label="t('aiAssistant.v2ReconcileTitle')">
    <header class="rc-head">
      <strong class="rc-title">{{ t('aiAssistant.v2ReconcileTitle') }}</strong>
      <span class="rc-hint">{{ t('aiAssistant.v2ReconcileHint') }}</span>
    </header>

    <p v-if="hasPartialSuccess(effects)" class="rc-notice is-risk">
      {{ t('aiAssistant.v2ReconcilePartialRisk') }}
    </p>
    <p v-if="outputMissing" class="rc-notice is-muted">
      {{ t('aiAssistant.v2ReconcileOutputMissing') }}
    </p>

    <ul class="rc-list">
      <li v-for="effect in effects" :key="effect.id" class="rc-item">
        <div class="rc-meta">
          <span class="rc-effect-label">
            {{ t('aiAssistant.v2ReconcileEffectMeta', {
              ordinal: effect.effect_ordinal + 1,
              generation: effect.generation + 1,
              attempts: effect.attempt_no,
            }) }}
          </span>
          <span class="rc-state" :class="`is-${effect.state}`">
            {{ stateLabel(effect.state) }}
          </span>
        </div>
        <div class="rc-facts">
          <span v-if="effect.tool_name" class="rc-fact">{{ effect.tool_name }}</span>
          <span class="rc-fact">{{ t('aiAssistant.v2ReconcileDigest', { digest: shortenDigest(effect.input_digest) }) }}</span>
          <span v-if="effect.external_deadline_at" class="rc-fact">
            {{ t('aiAssistant.v2ReconcileDeadline', { time: formatTime(effect.external_deadline_at) }) }}
          </span>
        </div>

        <p v-if="awaitsDeadline(effect)" class="rc-note">
          {{ t('aiAssistant.v2ReconcileDispatchedHint') }}
        </p>

        <template v-if="canAct && isConcludable(effect)">
          <label class="rc-evidence">
            <span class="rc-evidence-label">{{ t('aiAssistant.v2ReconcileEvidence') }}</span>
            <el-input
              :model-value="drafts[effect.id] ?? ''"
              type="textarea"
              :autosize="{ minRows: 2, maxRows: 5 }"
              :maxlength="2000"
              :placeholder="t('aiAssistant.v2ReconcileEvidencePlaceholder')"
              @update:model-value="setDraft(effect.id, $event)"
            />
          </label>
          <p v-if="errorKey && errorEffectId === effect.id" class="rc-error">{{ t(errorKey) }}</p>
          <div class="rc-actions">
            <el-button
              v-if="canConfirmSucceeded(effect)"
              size="small"
              type="primary"
              :loading="busyEffectId === effect.id"
              :disabled="!evidenceIsValid(drafts[effect.id] ?? '')"
              @click="submit(effect, 'succeeded')"
            ><SIcon name="check" class="rc-btn-icon" />{{ t('aiAssistant.v2ReconcileConfirmSucceeded') }}</el-button>
            <el-button
              size="small"
              :loading="busyEffectId === effect.id"
              :disabled="!evidenceIsValid(drafts[effect.id] ?? '')"
              @click="submit(effect, 'not_executed')"
            ><SIcon name="close" class="rc-btn-icon" />{{ t('aiAssistant.v2ReconcileConfirmNotExecuted') }}</el-button>
          </div>
        </template>
      </li>
    </ul>

    <div v-if="canAct && canRetry && canConfirmRetry(effects)" class="rc-retry">
      <p class="rc-note">{{ t('aiAssistant.v2ReconcileRetryHint') }}</p>
      <el-button
        size="small"
        type="primary"
        plain
        :loading="busyEffectId === retryEffect?.id"
        @click="retry()"
      ><SIcon name="refresh" class="rc-btn-icon" />{{ t('aiAssistant.v2ReconcileRetry') }}</el-button>
    </div>
    <!-- 取消带 effect 的任务：允许记录外部事实，但绝不重试/复活计划。
         只有确实存在可裁决 effect 时才提示「可登记」；全部已有结论时按只读展示。 -->
    <p v-if="canAct && !canRetry && hasConcludable" class="rc-note">
      {{ t('aiAssistant.v2ReconcileCancelledNote') }}
    </p>
    <p v-if="!canAct || (canAct && !canRetry && !hasConcludable)" class="rc-note">
      {{ t('aiAssistant.v2ReconcileReadOnly') }}
    </p>
  </section>
</template>

<script setup lang="ts">
import { computed, reactive, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import api from '@/api/client'
import type { V2Task } from '@/api/aiAssistantV2'
import { SIcon } from '@/components/icons'
import {
  awaitsDeadline,
  canConfirmRetry,
  canConfirmSucceeded,
  evidenceIsValid,
  hasPartialSuccess,
  isConcludable,
  newConfirmationToken,
  shortenDigest,
  type ReconcileDecision,
  type ReconcileEffect,
} from '@/components/assistant/reconcile'

/**
 * canAct：可写对账结论（含取消带 effect 的任务——债务仍需登记外部事实）。
 * canRetry：仅未取消任务可 confirm_retry；已取消任务禁止复活计划。
 */
const props = withDefaults(defineProps<{
  taskId: string
  effects: ReconcileEffect[]
  canAct: boolean
  canRetry?: boolean
  outputMissing?: boolean
}>(), {
  // fail-closed：取消态误显示 retry 的代价远大于 awaiting 态少显示一个按钮。
  // 唯一挂载点（TaskStepCard）显式传值；将来新增挂载点漏传时宁可不给重试。
  canRetry: false,
})

const emit = defineEmits<{
  (e: 'applied', task: V2Task): void
}>()

const { t, te } = useI18n()
const BASE = '/api/ai/workflows/tasks'

const drafts = reactive<Record<string, string>>({})
const busyEffectId = ref<string | null>(null)
const errorKey = ref('')
const errorEffectId = ref<string | null>(null)
const retryEffect = computed(() =>
  props.effects.find((effect) => effect.state === 'reconciled_not_executed') ?? null,
)
/** 是否存在还能登记结论的 effect：取消态提示措辞按它收敛。 */
const hasConcludable = computed(() => props.effects.some(isConcludable))

/** 未知状态显示原始值：不能把 i18n 键名渲染给用户。 */
function stateLabel(state: string): string {
  const key = `aiAssistant.v2ReconcileState.${state}`
  return te(key) ? t(key) : state
}

function formatTime(value: string): string {
  const date = new Date(value)
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString()
}

function fail(effectId: string, key: string): void {
  errorKey.value = key
  errorEffectId.value = effectId
}

function setDraft(effectId: string, value: string): void {
  drafts[effectId] = value
}

async function submit(
  effect: ReconcileEffect, conclusion: ReconcileDecision,
): Promise<void> {
  const evidence = (drafts[effect.id] ?? '').trim()
  if (!evidenceIsValid(evidence)) {
    fail(effect.id, 'aiAssistant.v2ReconcileEvidenceRequired')
    return
  }
  busyEffectId.value = effect.id
  errorKey.value = ''
  try {
    const resolution = conclusion === 'succeeded' ? 'mark_succeeded' : 'mark_failed'
    const { data } = await api.post<V2Task>(
      `${BASE}/${props.taskId}/reconcile`,
      { effect_id: effect.id, resolution },
    )
    drafts[effect.id] = ''
    emit('applied', data)
  } catch {
    // 具体错误由 API 拦截器提示；卡片保留输入并给一句就地失败说明。
    fail(effect.id, 'aiAssistant.v2ReconcileFailed')
  } finally {
    busyEffectId.value = null
  }
}

async function retry(): Promise<void> {
  const effect = retryEffect.value
  if (!effect) return
  busyEffectId.value = effect.id
  errorKey.value = ''
  try {
    const { data } = await api.post<V2Task>(
      `${BASE}/${props.taskId}/reconcile`,
      {
        effect_id: effect.id,
        resolution: 'advance_generation',
      },
    )
    emit('applied', data)
  } catch {
    fail(effect.id, 'aiAssistant.v2ReconcileFailed')
  } finally {
    busyEffectId.value = null
  }
}
</script>

<style scoped>
.rc { display:flex; flex-direction:column; gap:8px; margin:6px 0 0; padding:10px 12px; border:1px solid var(--mp-color-border-light); border-radius:8px; background:var(--mp-color-bg-soft); }
.rc-head { display:flex; flex-direction:column; gap:2px; }
.rc-title { color:var(--mp-color-text-primary); font-size:12px; }
.rc-hint { color:var(--mp-color-text-secondary); font-size:11px; line-height:1.5; }
.rc-notice { margin:0; padding:6px 8px; border-radius:6px; font-size:11px; line-height:1.5; }
.rc-notice.is-risk { background:var(--mp-color-warning-soft, #fdf6ec); color:var(--mp-color-warning, #b88230); }
.rc-notice.is-muted { background:var(--mp-color-bg-card); color:var(--mp-color-text-secondary); }
.rc-list { display:flex; flex-direction:column; gap:8px; margin:0; padding:0; list-style:none; }
.rc-item { display:flex; flex-direction:column; gap:6px; padding:8px; border:1px solid var(--mp-color-border-light); border-radius:6px; background:var(--mp-color-bg-card); }
.rc-meta { display:flex; align-items:center; justify-content:space-between; gap:8px; min-width:0; }
.rc-effect-label { min-width:0; color:var(--mp-color-text-regular); font-size:11px; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
.rc-state { flex:0 0 auto; padding:1px 6px; border:1px solid var(--mp-color-border-strong); border-radius:999px; color:var(--mp-color-text-secondary); font-size:10px; }
.rc-state.is-ambiguous, .rc-state.is-dispatched { border-color:var(--mp-color-warning, #b88230); color:var(--mp-color-warning, #b88230); }
.rc-state.is-reconciled_succeeded, .rc-state.is-succeeded { border-color:var(--mp-color-success); color:var(--mp-color-success); }
.rc-state.is-failed_known, .rc-state.is-reconciled_not_executed, .rc-state.is-abandoned { border-color:var(--mp-color-danger); color:var(--mp-color-danger); }
.rc-facts { display:flex; flex-wrap:wrap; gap:4px 10px; color:var(--mp-color-text-placeholder); font-size:10px; }
.rc-fact { overflow-wrap:anywhere; }
.rc-note { margin:0; color:var(--mp-color-text-secondary); font-size:11px; line-height:1.5; }
.rc-evidence { display:flex; flex-direction:column; gap:3px; }
.rc-evidence-label { color:var(--mp-color-text-regular); font-size:11px; }
.rc-error { margin:0; color:var(--mp-color-danger); font-size:11px; }
.rc-actions { display:flex; flex-wrap:wrap; gap:8px; }
/* 按钮内图标与文案的间距：SIcon 自带 display:block，EP 按钮是 inline-flex。 */
.rc-btn-icon { margin-right:4px; }
.rc-retry { display:flex; flex-direction:column; gap:6px; align-items:flex-start; }
</style>
