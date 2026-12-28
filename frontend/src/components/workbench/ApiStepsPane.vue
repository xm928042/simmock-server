<!--
  接口级前后置步骤编辑区（前置/后置页签共用）。
  - steps 与父级 form.pre_steps/post_steps 为同一数组引用，原地变更（push/splice/字段赋值），
    与搬迁前写在 ApiDetailView 模板里的内联写法一致；保存仍由父级整 form 透传。
  - 每步独立超时（timeout_ms，缺省 10s）：不做整段预算，步骤之间不互相挤占时间。
-->
<template>
  <section class="ad-steps-pane">
    <div class="ad-steps-title">
      <span>{{ title }} ({{ (steps || []).length }}/10)</span>
      <span class="ad-steps-hint">{{ hint }}</span>
      <help-icon :tip="helpTip" anchor="data-bank" />
      <el-button
        v-if="canEdit"
        size="small"
        plain
        type="primary"
        class="ad-steps-bank-btn"
        @click="emit('manage-bank')"
      >
        <el-icon><Collection /></el-icon>{{ t('apiSteps.manageBank') }}
      </el-button>
    </div>
    <div class="ad-steps-list">
      <div
        v-for="(step, i) in steps || []"
        :key="i"
        :class="['ad-steps-row', { 'ad-steps-row--drag-over': dragOverIdx === i && dragFromIdx !== null && dragFromIdx !== i }]"
        :draggable="canEdit"
        @mousedown="onRowMouseDown"
        @dragstart="onDragStart($event, i)"
        @dragover.prevent="onDragOver(i)"
        @dragleave="onDragLeave"
        @drop.prevent="onDrop(i)"
        @dragend="onDragEnd"
      >
        <div class="ad-steps-row-main">
          <span class="ad-steps-idx">{{ i + 1 }}.</span>
          <template v-if="!step.kind || step.kind === 'bank_op'">
            <el-select
              :model-value="selectedOpId(step)"
              size="small"
              filterable
              :placeholder="t('apiSteps.pickOp')"
              class="ad-steps-op"
              :disabled="!canEdit"
              @change="(id: string) => onPickOp(step, id)"
            >
              <el-option v-for="op in bankOps" :key="op.id" :value="op.id"
                :label="opLabel(op)" />
            </el-select>
            <el-tooltip
              v-if="!opForStep(step) && opsMode !== 'loading'"
              :content="opsMode === 'restricted'
                ? t('apiSteps.opRestrictedTip')
                : t('apiSteps.opMissingTip', { id: missingRefText(step) })"
              placement="top"
            >
              <span
                class="ad-steps-opname ad-steps-opname--plain"
                :class="{ 'ad-steps-opname--missing': opsMode === 'ready' }"
                :title="missingRefText(step)"
              >
                {{ missingRefBadge(step) }}<template v-if="opsMode === 'ready'"> {{ t('apiSteps.opDeleted') }}</template>
              </span>
            </el-tooltip>
            <span v-else-if="!opForStep(step)" class="ad-steps-opname ad-steps-opname--plain" :title="missingRefText(step)">
              {{ missingRefBadge(step) }}
            </span>
          </template>
          <span v-else class="ad-steps-opname ad-steps-opname--plain">
            [{{ step.kind }}] {{ step.var_name || step.api_key || (step.delay_ms != null ? `${step.delay_ms}ms` : step.id) }}
          </span>
          <div class="ad-steps-tail">
            <div class="ad-steps-timeout">
              <el-tooltip :content="t('apiSteps.timeoutTip')" placement="top">
                <span class="ad-steps-timeout-label">{{ t('apiSteps.timeoutLabel') }}</span>
              </el-tooltip>
              <el-input-number
                :model-value="timeoutSeconds(step)"
                :min="MIN_TIMEOUT_S"
                :max="MAX_TIMEOUT_S"
                :step="0.5"
                :precision="1"
                size="small"
                controls-position="right"
                :disabled="!canEdit"
                @change="(v: number | undefined) => setTimeoutSeconds(step, v)"
              />
              <span class="ad-steps-timeout-unit">{{ t('apiSteps.seconds') }}</span>
            </div>
            <el-tooltip :content="t('apiSteps.testStepTip')" placement="top">
              <span>
                <button
                  type="button"
                  class="ad-steps-iconbtn"
                  :class="{ 'ad-steps-iconbtn--busy': testingStepIdx === i }"
                  :disabled="!canEdit || !selectedOpId(step)"
                  @click="emit('test-step', selectedOpId(step), i)"
                ><el-icon><VideoPlay /></el-icon></button>
              </span>
            </el-tooltip>
            <!-- 开启态不挂 tooltip：勾已染蓝、一眼可辨，再弹一层只会压住图标。
                 关着的状态才需要解释这个开关是干什么的。 -->
            <el-tooltip
              v-if="step.required !== false"
              :content="canEdit ? t('apiSteps.continueFailTip') : readonlyTip"
              placement="top"
            >
              <span>
                <button
                  type="button"
                  class="ad-steps-iconbtn"
                  :disabled="!canEdit"
                  :aria-pressed="false"
                  @click="toggleOptional(step)"
                ><el-icon><CircleCheck /></el-icon></button>
              </span>
            </el-tooltip>
            <button
              v-else
              type="button"
              class="ad-steps-iconbtn ad-steps-iconbtn--on"
              :disabled="!canEdit"
              :aria-pressed="true"
              :title="t('apiSteps.continueFailOn')"
              @click="toggleOptional(step)"
            ><el-icon><CircleCheckFilled /></el-icon></button>
            <el-tooltip v-if="canEdit && opForStep(step)" :content="t('apiSteps.editOpTip')" placement="top">
              <span>
                <button
                  type="button"
                  class="ad-steps-iconbtn"
                  :disabled="!canEdit"
                  @click="emit('edit-op', opForStep(step)!.id)"
                ><el-icon><Edit /></el-icon></button>
              </span>
            </el-tooltip>
            <el-tooltip :content="canEdit ? t('apiSteps.removeStep') : readonlyTip" placement="top">
              <span>
                <button
                  type="button"
                  class="ad-steps-iconbtn ad-steps-iconbtn--danger"
                  :disabled="!canEdit"
                  @click="(steps || []).splice(i, 1)"
                ><el-icon><Delete /></el-icon></button>
              </span>
            </el-tooltip>
          </div>
        </div>
        <!-- 兜底变量只在「失败继续」打开时出现：它是失败继续能生效的前提，
             但常态摊在行里只是噪音（后端 required=false 时 bank.update(fallback)） -->
        <FallbackKvList
          v-if="step.required === false"
          class="ad-steps-fallback"
          :model-value="step.fallback"
          :disabled="!canEdit"
          @update:model-value="(v: Record<string, unknown> | undefined) => { step.fallback = v }"
        />
      </div>
      <div v-if="canEdit" class="ad-steps-actions">
        <el-button size="small" :disabled="!bankOps.length || (steps || []).length >= 10" @click="addStep">
          <el-icon><plus /></el-icon>{{ t('apiSteps.addStep') }}
        </el-button>
      </div>
      <div v-if="!(steps || []).length" class="ad-steps-empty">{{ emptyText }}</div>
    </div>

    <!-- 公共试运行预览：所有步骤的结果攒在这一块（按步号分块），不弹窗。
         折叠粒度是「每条结果各自收放」——点头像行只收放这一条，与响应预览一致；
         顶部只是标题 + 条数，不是开关。 -->
    <section class="ad-steps-preview">
      <div class="ad-steps-preview-title">
        <span>{{ t('apiSteps.previewTitle') }}</span>
        <span v-if="results.length" class="ad-steps-preview-count">{{ results.length }}</span>
      </div>
      <p v-if="!results.length" class="ad-steps-preview-hint">{{ t('apiSteps.previewHint') }}</p>
      <div v-for="r in results" :key="r.stepIdx" class="ad-steps-preview-item">
        <div class="ad-steps-preview-itemline">
          <button
            type="button"
            class="ad-steps-preview-itemhead"
            :aria-expanded="!isFolded(r.stepIdx)"
            @click="toggleFold(r.stepIdx)"
          >
            <el-icon class="ad-steps-caret" :class="{ 'is-folded': isFolded(r.stepIdx) }"><ArrowRight /></el-icon>
            <span class="ad-steps-preview-step">{{ t('apiSteps.stepNo', { n: r.stepIdx + 1 }) }}</span>
            <span class="ad-steps-preview-op">{{ r.opName }}</span>
            <span class="ad-steps-preview-status" :class="r.ok ? 'is-ok' : 'is-fail'">{{ r.ok ? t('apiSteps.ok') : t('apiSteps.fail') }}</span>
            <!-- 失败时 status 已被徽标表达，这里不再重复一遍（曾出现两个「失败」） -->
            <span v-if="r.ok" class="ad-steps-preview-kind">{{ r.status }}</span>
            <span class="ad-steps-preview-ms">{{ r.ms }}ms</span>
          </button>
          <el-tooltip :content="t('common.action.fullscreen')" placement="top">
            <button
              type="button" class="ad-steps-preview-zoom"
              :aria-label="t('common.action.fullscreen')"
              @click="openResultPreview(r)"
            >
              <el-icon><FullScreen /></el-icon>
            </button>
          </el-tooltip>
        </div>
        <div v-show="!isFolded(r.stepIdx)" class="ad-steps-preview-itembody">
          <!-- format 直接用 r.kind：stepTestFormat.detectBodyKind 已按内容嗅探 +
               Content-Type 兜底分出 json/xml/html/text -->
          <body-preview-box :text="r.body" :format="r.kind" />
          <p v-if="r.truncated" class="ad-steps-preview-truncated">{{ t('apiSteps.truncated') }}</p>
          <!--
            静默落库的反馈：如本步显式写回了变量集，当场说明写入了哪些变量。
          -->
          <p v-if="r.writeNote" class="ad-steps-preview-write">{{ r.writeNote }}</p>
        </div>
      </div>
    </section>
    <TextPreviewDialog
      v-model="previewVisible"
      :title="previewTitle"
      :meta="previewMeta"
      :text="previewResult?.body || ''"
      :format="previewResult?.kind || 'text'"
    />
  </section>
</template>

<script setup lang="ts">
import { computed, inject, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { ArrowRight, CircleCheck, CircleCheckFilled, Collection, Delete, Edit, FullScreen, Plus, VideoPlay } from '@/components/icons'
import type { ApiStep } from '@/api/apis'
import type { BankOperation } from '@/api/bank'
import {
  assignBankOpToStep,
  createBankOpStep,
  formatBankOpStepLabel,
  resolveStepBankOp,
  stepMissingRefLabel,
} from '@/utils/apiSteps'
import HelpIcon from '@/components/common/HelpIcon.vue'
import FallbackKvList from './FallbackKvList.vue'

const { t } = useI18n()

const MAX_API_STEPS = 10
/** 单步超时：缺省 10s；区间与后端一致（100ms ~ 30s），此处按 0.1s 精度展示 */
const DEFAULT_TIMEOUT_S = 10
const MIN_TIMEOUT_S = 0.1
const MAX_TIMEOUT_S = 30

/** 一步的试运行结果：由父组件跑完后回填；本组件只负责按步号分块展示。
 *  形态与判定见 utils/stepTestFormat（db 走 JSON，http 按 XML/HTML/text 分形）。 */
import type { StepTestResult } from '@/utils/stepTestFormat'
import BodyPreviewBox from '@/components/common/BodyPreviewBox.vue'
import TextPreviewDialog from '@/components/common/TextPreviewDialog.vue'
import { shortId } from '@/utils/shortId'

const props = defineProps<{
  kind: 'pre' | 'post'
  /** 与父级 form.pre_steps/post_steps 同一引用，原地变更 */
  steps: ApiStep[] | null | undefined
  bankOps: BankOperation[]
  canEdit: boolean
  /** 操作列表状态：ready 才允许显示「已删除」；restricted=访客；loading=未加载完 */
  opsState?: 'ready' | 'loading' | 'restricted'
  /** 公共预览里的结果（父组件持有，跑一次写一条） */
  results?: StepTestResult[]
  /** 正在试运行的步号：该行的 ▷ 转圈，防重复点 */
  testingStepIdx?: number | null
}>()

/** manage-bank：开数据银行抽屉；edit-op：只开该操作的编辑弹窗（不开抽屉）；
 *  test-step：试运行第 idx 步引用的操作（真实执行由父组件做，它有 projectId） */
const emit = defineEmits<{
  (e: 'manage-bank'): void
  (e: 'edit-op', opId: string): void
  (e: 'test-step', opId: string, stepIdx: number): void
}>()

/** 已有操作不存在时，「已删除」只在 opsState=ready 时出现（访客/加载中不谎报） */
const opsMode = computed(() => props.opsState || 'ready')

/** 预览默认全部展开：跑完就能看见结果；折叠粒度是每条结果各自收放 */
const results = computed(() => props.results || [])
/** 步骤结果全屏预览（与试一试/资源预览同一套壳） */
const previewVisible = ref(false)
const previewResult = ref<StepTestResult | null>(null)
const previewTitle = computed(() => (
  previewResult.value
    ? `${t('apiSteps.previewTitle')} · ${t('apiSteps.stepNo', { n: previewResult.value.stepIdx + 1 })}`
    : t('apiSteps.previewTitle')
))
const previewMeta = computed(() => {
  const r = previewResult.value
  if (!r) return ''
  return [
    r.ok ? t('apiSteps.ok') : t('apiSteps.fail'),
    r.status,
    `${r.ms}ms`,
    r.opName,
  ].filter(Boolean).join(' · ')
})
function openResultPreview(r: StepTestResult) {
  previewResult.value = r
  previewVisible.value = true
}
/** 已折叠的步号集合（默认都展开） */
const folded = ref<Set<number>>(new Set())
function isFolded(stepIdx: number): boolean {
  return folded.value.has(stepIdx)
}
function toggleFold(stepIdx: number) {
  // 换新 Set 而非原地 mutate：ref 包裹的 Set 变更不保证触发依赖更新
  const next = new Set(folded.value)
  if (next.has(stepIdx)) next.delete(stepIdx)
  else next.add(stepIdx)
  folded.value = next
}

const isPre = computed(() => props.kind === 'pre')
const title = computed(() => t(isPre.value ? 'apiSteps.titlePre' : 'apiSteps.titlePost'))
// 捕获按每条规则的 target_set_slug 写入对应变量集（缺省为操作所属变量集），
// 模板里用 ${vars.<set_slug>.变量名} 或 ${vars.global.变量名} 引用。
const hint = computed(() => t(isPre.value ? 'apiSteps.hintPre' : 'apiSteps.hintPost'))
const helpTip = computed(() => t(isPre.value ? 'apiSteps.helpTipPre' : 'apiSteps.helpTipPost'))
const emptyText = computed(() => t(isPre.value ? 'apiSteps.emptyPre' : 'apiSteps.emptyPost'))

const opForStep = (step: ApiStep): BankOperation | undefined =>
  resolveStepBankOp(step, props.bankOps || [])

const selectedOpId = (step: ApiStep): string =>
  opForStep(step)?.id ?? step.op_id ?? ''

function onPickOp(step: ApiStep, id: string) {
  const hit = (props.bankOps || []).find((o) => o.id === id)
  if (hit) {
    assignBankOpToStep(step, hit)
  } else {
    step.op_id = id
  }
}

function missingRefText(step: ApiStep): string {
  return stepMissingRefLabel(step)
}

function missingRefBadge(step: ApiStep): string {
  if (step.operation_key) return `${step.operation_set_slug || 'global'} / ${step.operation_key}`
  return step.op_id ? `#${shortId(step.op_id)}` : ''
}

/** 只读态下禁用按钮的说明（工作台会按成员名单加载中/失败注入更准确的原因；
 *  独立挂载时回落到通用文案，与 WorkbenchView 工具栏同一措辞） */
const injectedReadonlyTip = inject<{ value: string } | undefined>(
  'workbenchReadonlyTip', undefined,
)
const readonlyTip = computed(
  () => injectedReadonlyTip?.value || t('workbench.readonlyProjectTip'),
)

/** 下拉里的一项：`<set_slug> / <op_name>` */
function opLabel(op: BankOperation): string {
  return formatBankOpStepLabel(op)
}

function toggleOptional(step: ApiStep) {
  if (!props.canEdit) return
  step.required = step.required === false ? undefined : false
  // 关掉失败继续时一并清掉兜底变量：它只在 required=false 时被读，
  // 留着就成了永远不生效的死配置（下次勾上又悄悄回来，更难懂）
  if (step.required !== false && step.fallback) step.fallback = undefined
}

// ===== 拖拽调顺序（与响应模板列表同一套原生 DnD 模式）=====
// 整行 draggable（无单独手柄）。但行内有输入框/下拉/按钮，在这些控件上
// 按下拖动是「选文本」或「点控件」，不能被当成拖行——所以在 mousedown
// 记下起点，dragstart 时若起点落在交互控件内就取消本次拖拽。
const dragFromIdx = ref<number | null>(null)
const dragOverIdx = ref<number | null>(null)
/** 交互控件选择器：命中则本次按下不允许起拖 */
const NO_DRAG_SEL = 'input, textarea, button, .el-select, .el-input-number, .el-tooltip__trigger'

function onRowMouseDown(e: MouseEvent) {
  const t = e.target as HTMLElement | null
  dragArmed = !!(t && !t.closest(NO_DRAG_SEL))
}
let dragArmed = false

function onDragStart(event: DragEvent, idx: number) {
  if (!dragArmed) {
    event.preventDefault()
    return
  }
  dragArmed = false
  dragFromIdx.value = idx
  if (event.dataTransfer) {
    event.dataTransfer.effectAllowed = 'move'
    // Firefox 要求必须 setData 才会启动拖拽
    event.dataTransfer.setData('text/plain', String(idx))
  }
}
function onDragOver(idx: number) {
  if (dragFromIdx.value === null || dragFromIdx.value === idx) {
    dragOverIdx.value = null
    return
  }
  dragOverIdx.value = idx
}
function onDragLeave() {
  dragOverIdx.value = null
}
function onDrop(toIdx: number) {
  const fromIdx = dragFromIdx.value
  dragOverIdx.value = null
  if (fromIdx === null || fromIdx === toIdx) return
  const list = props.steps
  if (!Array.isArray(list) || !props.canEdit) return
  const next = [...list]
  const [moved] = next.splice(fromIdx, 1)
  next.splice(toIdx, 0, moved)
  // props.steps 是父级 form.pre_steps/post_steps 的同一引用，原地替换
  // 数组内容（splice 搬移）以保持引用不变，父级保存时能透传新顺序
  list.splice(0, list.length, ...next)
}
function onDragEnd() {
  dragFromIdx.value = null
  dragOverIdx.value = null
  dragArmed = false
}

/** 展示用（秒）：缺省/脏值回落 10s，夹到后端区间，与 resolve_step_timeout_ms 同口径 */
function timeoutSeconds(step: ApiStep): number {
  const ms = step.timeout_ms
  if (typeof ms !== 'number' || !Number.isFinite(ms) || ms <= 0) return DEFAULT_TIMEOUT_S
  return clampSeconds(ms / 1000)
}
function setTimeoutSeconds(step: ApiStep, v: number | undefined) {
  const s = typeof v === 'number' && Number.isFinite(v) ? v : DEFAULT_TIMEOUT_S
  step.timeout_ms = Math.round(clampSeconds(s) * 1000)
}
/** 夹到 [0.1, 30] 秒，保留 0.1s 精度（避免浮点尾数进 JSON） */
function clampSeconds(s: number): number {
  return Math.min(MAX_TIMEOUT_S, Math.max(MIN_TIMEOUT_S, Math.round(s * 10) / 10))
}

function addStep() {
  const list = props.steps
  if (!props.canEdit || !Array.isArray(list)) return
  const firstOp = (props.bankOps || [])[0]
  if (!firstOp || list.length >= MAX_API_STEPS) return
  list.push(createBankOpStep(firstOp, list.length, DEFAULT_TIMEOUT_S * 1000))
}

/** fallback 双向已移到 FallbackKvList（列表式 key/value 编辑） */
</script>

<style scoped>
.ad-steps-title {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 13px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}
.ad-steps-hint {
  font-weight: normal;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
/* 「管理数据银行」靠右：标题行左半是只读说明，右半留给动作 */
.ad-steps-bank-btn { margin-left: auto; }
.ad-steps-list {
  margin-top: 6px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
/* 每步一个浅底行：拖拽/图标操作都收在行内，兜底输入（开启失败继续时）占第二行 */
.ad-steps-row {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 6px 8px;
  border: 1px solid var(--mp-color-border-light);
  border-radius: 4px;
  background: var(--mp-color-bg-soft);
}
.ad-steps-row--drag-over {
  border-color: var(--mp-color-primary, #409eff);
  background: var(--mp-color-primary-soft, #ecf5ff);
}
.ad-steps-row-main {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
/* 第一列宽度：操作下拉与兜底区的「变量名」共用同一个值。
   两者的容器宽度差 28px（兜底区为对齐序号徽标而右移），所以不能用各自的
   百分比——那会恒定差出一截。改用 cqi（按本面板容器宽度算的百分比），
   两边取到同一个绝对长度，构造上就相等，且面板变宽时一起放大。
   FallbackKvList 通过 CSS 变量继承取同一个值。 */
.ad-steps-pane {
  /* 回退：不支持容器查询时的定值 */
  --ad-col-key: 240px;
}
@supports (container-type: inline-size) {
  .ad-steps-pane {
    container-type: inline-size;
    /* 下限压到 140px：窄面板下「下拉 + 超时 + 4 图标」一行约需 422px，
       下限定得过高就必然换行。cqi 让这一列随面板连续缩放，无需断点。 */
    --ad-col-key: clamp(140px, 26cqi, 420px);
  }
}
.ad-steps-op { flex: 0 0 var(--ad-col-key); min-width: 0; }
/* 右侧动作组：超时 + 三个图标按钮。整体是一个 flex 单元，窄容器下
   整组换行到第二行，不会把操作名挤没（窗口化/侧栏收起时都靠这个） */
.ad-steps-tail {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex: 0 0 auto;
  margin-left: auto;
}
/*
 * 操作名不再单独显示：下拉里已经是「#id 名称 · 类型」，再挂一个同名链接
 * 等于同一个名字出现两次（用户反馈「看不懂为什么要这些」）。
 * 这里只保留「操作已删除」的异常态提示。
 */
.ad-steps-opname--plain {
  color: var(--mp-color-text-secondary);
  font-size: 12px;
  flex: 0 1 auto;
  min-width: 0;
}
.ad-steps-opname--missing { color: var(--mp-chip-template); }
/* 图标按钮：替代原先的「失败继续」勾选框与「移除」文字按钮 */
.ad-steps-iconbtn {
  border: 1px solid var(--mp-color-border-light);
  background: var(--mp-color-bg-card);
  border-radius: 4px;
  width: 26px;
  height: 26px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: var(--mp-color-text-secondary);
  cursor: pointer;
  flex: 0 0 auto;
}
.ad-steps-iconbtn:disabled {
  cursor: not-allowed;
  opacity: 0.5;
  background: var(--mp-color-bg-soft);
}
.ad-steps-iconbtn:not(:disabled):hover { color: var(--mp-color-primary, #409eff); border-color: var(--mp-color-primary, #409eff); }
/* 开启态：白框不变，只把勾染成蓝色。
   不要反过来做成「蓝底白勾」——用户明确要求白框蓝勾；且实心勾在白底上
   比白勾在蓝底上更醒目（细白线在深底小尺寸下发虚）。 */
.ad-steps-iconbtn--on {
  color: var(--mp-color-primary, #409eff);
  background: var(--mp-color-bg-card);
  border-color: var(--mp-color-border-light);
}
/* 试运行中：转圈提示（与抽屉里 runningId 的 loading 态一致） */
.ad-steps-iconbtn--busy { color: var(--mp-color-primary, #409eff); }
.ad-steps-iconbtn--danger:not(:disabled):hover { color: var(--mp-chip-delete); border-color: var(--mp-chip-delete); }
/* 单步超时：标签 + 数字输入 + 单位，横向紧凑排布 */
.ad-steps-timeout {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex: 0 0 auto;
}
.ad-steps-timeout-label,
.ad-steps-timeout-unit {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  white-space: nowrap;
}
.ad-steps-timeout :deep(.el-input-number) { width: 84px; }
/*
 * 步骤序号：朴素的「1. 2. 3.」，不做圆徽标。
 * 宽度仍固定 20px —— 下方 .ad-steps-fallback 的 28px 左移量依赖它（20 + 8）。
 */
.ad-steps-idx {
  width: 20px;
  height: 20px;
  /* 与同行的操作下拉/超时输入框完全同口径：12px / #d4d4d4（实测那两处就是这个值） */
  color: var(--code-text);
  font-size: 12px;
  font-variant-numeric: tabular-nums;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex: 0 0 auto;
}
/* 兜底变量区整体右移一个「序号徽标 + 间距」的宽度（20 + 8 = 28px），
   让「变量名」输入框的左边缘与上方操作下拉的左边缘对齐；同一行里的
   「新增一行」横条继承这个左边缘，于是三者左对齐成一条竖线。
   徽标宽度写死 20px（见 .ad-steps-idx），10 步上限内不会变。 */
.ad-steps-fallback {
  margin-left: 28px;
  width: calc(100% - 28px);
}

/* ===== 公共试运行预览（深色 code 块 + 折叠，与响应模板预览同一套观感）===== */
.ad-steps-preview {
  margin-top: 8px;
  background: var(--code-bg);
  border: 1px solid var(--code-border);
  border-radius: 8px;
  padding: 8px 10px;
  color: var(--code-text);
}
/* 顶部只是标题 + 条数，不是折叠开关 */
.ad-steps-preview-title {
  display: flex;
  align-items: center;
  gap: 6px;
  color: var(--code-tok-key);
  font-size: 13px;
}
/* 每条结果的头像行：整行可点，点了只收放这一条 */
.ad-steps-preview-itemline {
  display: flex;
  align-items: center;
  gap: 4px;
}
.ad-steps-preview-itemhead {
  background: none;
  border: 0;
  color: var(--code-text);
  cursor: pointer;
  font-size: 12px;
  padding: 4px 6px;
  margin: 0;
  border-radius: 4px;
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  flex: 1 1 auto;
  min-width: 0;
  text-align: left;
}
.ad-steps-preview-zoom {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 24px;
  padding: 0;
  border: 1px solid transparent;
  border-radius: 4px;
  background: none;
  color: var(--code-text-secondary);
  cursor: pointer;
}
.ad-steps-preview-zoom:hover {
  background: var(--code-bg-chip);
  color: var(--code-text);
}
.ad-steps-preview-zoom:focus-visible {
  outline: 2px solid var(--mp-color-primary);
  outline-offset: 1px;
}
.ad-steps-preview-itemhead:hover { background: var(--code-bg-chip); }
.ad-steps-caret { transition: transform 0.15s ease; color: #8b949e; }
.ad-steps-caret.is-folded { transform: rotate(0deg); }
.ad-steps-caret:not(.is-folded) { transform: rotate(90deg); }
.ad-steps-preview-count {
  background: var(--code-border);
  border-radius: 8px;
  padding: 0 6px;
  font-size: 11px;
  color: var(--code-text);
}
.ad-steps-preview-hint {
  margin: 8px 0 0;
  font-size: 12px;
  color: #8b949e;
}
.ad-steps-preview-item {
  border-top: 1px solid var(--code-border);
  padding-top: 6px;
  margin-top: 6px;
}
.ad-steps-preview-item:first-of-type { border-top: 0; padding-top: 0; margin-top: 0; }
.ad-steps-preview-itembody { margin-top: 4px; }
.ad-steps-preview-step { color: var(--code-tok-key); }
.ad-steps-preview-op { color: var(--code-text); }
.ad-steps-preview-status.is-ok { color: var(--code-ok-text); }
.ad-steps-preview-status.is-fail { color: var(--code-fail-text); }
.ad-steps-preview-ms { color: var(--code-text-secondary); margin-left: auto; }
.ad-steps-preview-kind { color: var(--code-text-secondary); }
.ad-steps-preview-truncated {
  margin: 4px 0 0;
  font-size: 11px;
  color: #d29922;
}
/* 落库反馈：用「信息」色（不是警告色）——它是既定语义的告知，不是异常。
   但必须与截断提示同级的显眼度：一行可读的正文，不能缩成浅灰小字。 */
.ad-steps-preview-write {
  margin: 6px 0 0;
  font-size: 12px;
  color: var(--el-color-primary);
}
.ad-steps-fallback :deep(textarea) {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
}
.ad-steps-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.ad-steps-empty {
  font-size: 12px;
  line-height: 1.6;
  color: var(--el-text-color-secondary);
}

/* 窄面板：尾组换行后的对齐兜底。
   必须放在样式表末尾——上面的 .ad-steps-tail{margin-left:auto} 与本规则
   同优先级，写在它后面才会生效（先前放在前面被覆盖，实测 460px 下
   margin-left 仍解析成 186px）。
   只写 .ad-steps-tail 这类「容器的后代」：@container 查的是最近祖先容器，
   给容器自己（.ad-steps-pane）写在这里永远不匹配。 */
@container (max-width: 460px) {
  /* 换行后不再靠 margin-left:auto 甩到最右（左边一大段空白、看着与步骤脱节），
     缩进 28px 与下拉左缘对齐，让这一行读起来是上一步的延续 */
  .ad-steps-tail { margin-left: 28px; }
}

/*
 * 这里原本是浅色面板（行底 #fafbfc、图标按钮白底），贴在深色卡旁很突兀。
 * 用「喂 EP 变量 + 覆盖几处写死的浅色」的方式，不逐个改子元素。
 */
.ad-steps-pane {
  background: var(--code-bg);
  border: 1px solid var(--code-border);
  border-radius: 12px;
  padding: 12px 14px;
  color: var(--code-text);
  --el-fill-color-blank: var(--code-bg-soft);
  --el-input-bg-color: var(--code-bg-soft);
  --el-input-border-color: var(--code-border);
  --el-input-text-color: var(--code-text);
  --el-input-placeholder-color: var(--code-placeholder);
  --el-text-color-regular: var(--code-text);
  --el-text-color-primary: var(--code-text);
  --el-border-color: var(--code-border);
  --el-border-color-light: var(--code-border);
  --el-border-color-lighter: var(--code-border);
}
.ad-steps-title { color: var(--code-text-strong); }
.ad-steps-hint { color: var(--code-text-secondary); }
.ad-steps-row {
  background: var(--code-bg-soft);
  border-color: var(--code-border);
}
.ad-steps-row--drag-over {
  background: var(--code-bg-selected);
  border-color: var(--code-border-selected);
}
.ad-steps-iconbtn {
  background: var(--code-bg-soft);
  border-color: var(--code-border);
  color: var(--code-text-secondary);
}
.ad-steps-iconbtn:disabled { background: var(--code-bg-disabled); }
.ad-steps-iconbtn--on { background: var(--code-bg-soft); border-color: var(--code-border); }
.ad-steps-pane :deep(.el-input__wrapper),
.ad-steps-pane :deep(.el-select__wrapper) {
  box-shadow: none !important;
  border: 1px solid var(--code-border);
  background: var(--code-bg-soft);
}
.ad-steps-pane :deep(.el-input__inner),
.ad-steps-pane :deep(.el-select__selected-item) { color: var(--code-text); }

/*
 * 深色化收尾 —— 步骤序号徽标 + 超时数字框的上下箭头按钮
 * 原本都是浅色（徽标 #ecf5ff 底 + 蓝字；EP 的 spinner 是白底），
 * 贴在深色卡里格外亮。
 */
.ad-steps-idx { color: var(--code-text); }
.ad-steps-pane :deep(.el-input-number__increase),
.ad-steps-pane :deep(.el-input-number__decrease) {
  background: var(--code-bg-soft);
  color: var(--code-text-secondary);
  border-color: var(--code-border);
}
.ad-steps-pane :deep(.el-input-number__increase:hover),
.ad-steps-pane :deep(.el-input-number__decrease:hover) {
  color: var(--code-text);
}

/* 「管理数据银行」按钮改深色（原来是 EP 的浅蓝 plain，贴在深色卡上很跳） */
.ad-steps-bank-btn {
  background: var(--code-bg-soft);
  border-color: var(--code-border);
  color: var(--code-tok-key);
}
.ad-steps-bank-btn:hover,
.ad-steps-bank-btn:focus {
  background: var(--code-bg-hover);
  border-color: var(--code-border-hover);
  color: var(--code-text-hover);
}

</style>
