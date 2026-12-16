<!--
  助手确认卡：授权卡 / diff 卡 / 删除影响卡三种形态。
  设计口径：
  授权卡：写清「以你的身份做什么」（grantBody），同意后走 store 签发。
  diff 卡：before/after 并排展示，确认执行 = 带票据 apply。
  删除卡：具体清单 + 影响范围计数 + 不可恢复提示（D10 三要素齐全），
  确认按钮按 destructive 语义着色。
  已执行态给一次性撤销按钮；撤销失败（人改过目标）明确说明。
  所有文案走 i18n（组件零中文硬编码，守卫 scripts/ai-assistant-actions.test.mts）。
  组件只负责展示与派发事件；执行/撤销/签发都在 store（动作方法负责
  装载摘要、签票据、处理失败文案），保持组件可被别的容器复用。
-->
<template>
  <div class="ai-card" :class="`ai-card--${card.kind}`" role="group">
    <!--
      卡片出现后必须先向服务端核对执行清单；核对完成前确认按钮禁用，
      核对失败则只能取消。绝不在点击时补算基线。
    -->
    <p v-if="showPreviewState && card.hydrating" class="ai-card-meta">
      {{ t('aiAssistant.actionPreviewing') }}
    </p>
    <div v-else-if="showPreviewState && card.preview_failed" class="ai-preview-recovery" role="alert">
      <p class="ai-card-warning">{{ t('aiAssistant.actionPreviewFailed') }}</p>
      <button
        type="button"
        class="ai-btn"
        :disabled="card.hydrating"
        @click="emit('retry')"
      >
        {{ card.hydrating ? t('aiAssistant.actionPreviewing') : t('aiAssistant.actionPreviewRetry') }}
      </button>
    </div>

    <!-- 授权卡 -->
    <template v-if="card.kind === 'grant'">
      <p class="ai-card-title">
        <el-icon><Key /></el-icon>{{ t('aiAssistant.actionGrantTitle') }}
      </p>
      <p class="ai-card-body">{{ t('aiAssistant.actionGrantBody') }}</p>
      <p v-if="targetLabel" class="ai-card-meta">
        <span class="ai-diff-label">{{ t('aiAssistant.actionSqlName') }}</span>
        <span>{{ targetLabel }}</span>
      </p>
      <p v-if="grantScopeText" class="ai-card-meta">{{ grantScopeText }}</p>
      <div class="ai-card-acts">
        <button type="button" class="ai-btn ai-btn--primary" @click="emit('grant')">
          {{ t('aiAssistant.actionGrantAllow') }}
        </button>
        <button type="button" class="ai-btn" @click="emit('cancel')">
          {{ t('aiAssistant.actionCancel') }}
        </button>
      </div>
    </template>

    <!-- diff 卡（C4/C5 模板变更 / C8 SQL 操作） -->
    <template v-else-if="card.kind === 'diff'">
      <p class="ai-card-title">
        <el-icon><Document /></el-icon>{{ isSqlCard ? t('aiAssistant.actionSqlDiffTitle') : t('aiAssistant.actionDiffTitle') }}
      </p>
      <p v-if="isSqlCard" class="ai-card-body">
        {{ t('aiAssistant.actionSqlSaveHint') }}
      </p>
      <!--
        目标披露：用户必须能核对「确认的清单」=「要执行的清单」，
        只给 id 等于没披露。名称全部来自服务端解析结果。
        C4/C8 共用——模板卡同样要让用户知道改的是哪个项目的哪个示例。
      -->
      <p v-if="card.project_name" class="ai-card-meta">
        <span class="ai-diff-label">{{ t('aiAssistant.actionSqlTargetProject') }}</span>
        <span>{{ card.project_name }}</span>
      </p>
      <p v-if="card.api_path" class="ai-card-meta">
        <span class="ai-diff-label">{{ t('aiAssistant.actionSqlTargetApi') }}</span>
        <span>{{ card.api_path }}</span>
      </p>
      <p v-if="card.example_name" class="ai-card-meta">
        <span class="ai-diff-label">{{ t('aiAssistant.actionSqlTargetExample') }}</span>
        <span>{{ card.example_name }}</span>
      </p>
      <p v-if="card.datasource_name" class="ai-card-meta">
        <span class="ai-diff-label">{{ t('aiAssistant.actionSqlTargetDatasource') }}</span>
        <span>{{ card.datasource_name }}</span>
      </p>
      <p v-if="card.name" class="ai-card-meta">
        <span class="ai-diff-label">{{ t('aiAssistant.actionSqlName') }}</span>
        <span>{{ card.name }}</span>
      </p>
      <!--
        C5 确认清单：顺序即执行顺序，名字来自服务端真值。
        before/after 里只有裸 op_id，光看数字用户没法核对改了什么。
      -->
      <div v-if="card.steps_detail && card.steps_detail.length" class="ai-card-meta ai-steps">
        <span class="ai-diff-label">{{ t('aiAssistant.actionPreStepsList') }}</span>
        <ol class="ai-steps-list">
          <li v-for="(s, i) in card.steps_detail" :key="s.op_id">
            <span class="ai-steps-name" :title="s.name || s.op_id">{{ i + 1 }}. {{ s.name || `#${shortId(s.op_id)}` }}</span>
            <span v-if="!s.required" class="ai-steps-optional">
              {{ t('aiAssistant.actionPreStepsOptional') }}
            </span>
          </li>
        </ol>
      </div>
      <!-- 试运行两态与「必需前置步骤」是 C8 专属：C4 不跑 SQL、也不挂前置步骤 -->
      <template v-if="isSqlCard">
        <p v-if="card.run_ok === true" class="ai-card-meta ai-card-meta--ok">
          {{ t('aiAssistant.actionSqlRunOk') }}
        </p>
        <p v-else-if="card.run_ok === false" class="ai-card-warning">
          {{ t('aiAssistant.actionSqlRunFailed') }}
        </p>
        <!--
          副作用披露：新建的操作会被追加为**必需**前置步骤，
          失败会连带该接口的公开 mock 一起失败。
        -->
        <p class="ai-card-warning">{{ t('aiAssistant.actionSqlRequiredStep') }}</p>
      </template>
      <div class="ai-diff">
        <div class="ai-diff-pane">
          <span class="ai-diff-label">{{ t('aiAssistant.actionBefore') }}</span>
          <pre class="ai-diff-code">{{ card.before }}</pre>
        </div>
        <div class="ai-diff-pane">
          <span class="ai-diff-label ai-diff-label--after">{{ t('aiAssistant.actionAfter') }}</span>
          <pre class="ai-diff-code">{{ card.after }}</pre>
        </div>
      </div>
      <!-- 生成说明：C4 是模板说明、C5 是排序理由、C8 是 SQL 说明——三种都该给 -->
      <p v-if="card.explain" class="ai-card-meta">
        <span class="ai-diff-label">{{ t('aiAssistant.actionExplain') }}</span>
        <span>{{ card.explain }}</span>
      </p>
      <!--
        选区外变更检测：unlocated 诚实说明不弹确认；
        检出 N 处 → 醒目横幅 + 应用时二次确认
      -->
      <p v-if="outsideUnlocated" class="ai-card-warning">
        {{ t('aiAssistant.outsideChangesUnlocated') }}
      </p>
      <p v-else-if="outsideCount > 0" class="ai-card-warning">
        {{ t('aiAssistant.outsideChangesBanner', { n: outsideCount }) }}
      </p>
      <!--
        页面绑定卡的写回按钮。provider 不匹配/只读时禁用或隐藏，
        绝不把 A 页面的生成结果写进 B 页面。页面关闭后退化为经典 apply。
      -->
      <p v-if="isExampleTarget && targetMismatch" class="ai-card-warning">
        {{ t('aiAssistant.actionPageClosed') }}
      </p>
      <p v-else-if="isBankOpTarget && !targetMatched && !targetReadonly" class="ai-card-warning">
        {{ t('aiAssistant.actionBankOpMismatch') }}
      </p>
      <p v-if="applied && isExampleTarget" class="ai-card-meta ai-card-meta--ok">
        {{ t('aiAssistant.actionApplyEditorDone') }}
      </p>
      <p v-else-if="applied && isBankOpTarget" class="ai-card-meta ai-card-meta--ok">
        {{ t('aiAssistant.actionFillFormDone') }}
      </p>
      <div v-if="isExampleTarget" class="ai-card-acts">
        <template v-if="bridgeAvailable">
          <button type="button" class="ai-btn ai-btn--primary" :disabled="applied" @click="applyToPage('buffer')">
            {{ t('aiAssistant.actionApplyEditor') }}
          </button>
          <button type="button" class="ai-btn" :disabled="applied" @click="applyToPage('trial')">
            {{ t('aiAssistant.actionApplyEditorRun') }}
          </button>
          <button type="button" class="ai-btn" :disabled="applied" @click="applyToPage('save')">
            {{ t('aiAssistant.actionApplyEditorSave') }}
          </button>
        </template>
        <template v-else-if="targetMismatch">
          <button type="button" class="ai-btn" disabled>{{ t('aiAssistant.actionApplyEditor') }}</button>
          <button type="button" class="ai-btn" disabled>{{ t('aiAssistant.actionApplyEditorRun') }}</button>
          <button type="button" class="ai-btn" disabled>{{ t('aiAssistant.actionApplyEditorSave') }}</button>
        </template>
        <!-- 页面已关闭：退化为现有 C4「确认执行」；摘要缺失时由 retry 补 preview。 -->
        <template v-else-if="!targetMatched && showsServerConfirm(card)">
          <button type="button" class="ai-btn ai-btn--primary" :disabled="!card.payload_digest" @click="onConfirm">
            {{ t('aiAssistant.actionConfirm') }}
          </button>
        </template>
        <button type="button" class="ai-btn" @click="emit('cancel')">
          {{ t('aiAssistant.actionCancel') }}
        </button>
      </div>
      <div v-else-if="isBankOpTarget" class="ai-card-acts">
        <!-- R26：表单模式不签 grant，任何 bank_op 卡（含 update）都不渲染
             C8「确认执行」；保存入口只在操作弹窗。 -->
        <template v-if="bridgeAvailable">
          <button type="button" class="ai-btn ai-btn--primary" :disabled="applied" @click="applyToPage('fill')">
            {{ t('aiAssistant.actionFillForm') }}
          </button>
          <button type="button" class="ai-btn" :disabled="applied" @click="applyToPage('fill_run')">
            {{ t('aiAssistant.actionFillFormRun') }}
          </button>
        </template>
        <template v-else-if="!targetMatched && !targetReadonly">
          <button type="button" class="ai-btn" disabled>{{ t('aiAssistant.actionFillForm') }}</button>
          <button type="button" class="ai-btn" disabled>{{ t('aiAssistant.actionFillFormRun') }}</button>
        </template>
        <button type="button" class="ai-btn" @click="emit('cancel')">
          {{ t('aiAssistant.actionCancel') }}
        </button>
      </div>
      <div v-else class="ai-card-acts">
        <button v-if="showsServerConfirm(card)" type="button" class="ai-btn ai-btn--primary" :disabled="!card.payload_digest" @click="onConfirm">
          {{ t('aiAssistant.actionConfirm') }}
        </button>
        <button type="button" class="ai-btn" @click="emit('cancel')">
          {{ t('aiAssistant.actionCancel') }}
        </button>
      </div>
    </template>

    <!-- 删除影响卡（C7） -->
    <template v-else-if="card.kind === 'delete'">
      <p class="ai-card-title ai-card-title--danger">
        <el-icon><WarningFilled /></el-icon>{{ t('aiAssistant.actionDeleteTitle') }}
      </p>
      <ul class="ai-del-list">
        <li v-for="tg in card.targets" :key="tg.id">
          <span class="ai-del-name">{{ tg.name }}</span>
          <span class="ai-del-meta">
            {{ impactLine(tg) }}
          </span>
        </li>
      </ul>
      <p class="ai-card-impact">
        {{ t('aiAssistant.actionImpact') }}：
        <span class="ai-impact-recover">{{ recoverText }}</span>
      </p>
      <div class="ai-card-acts">
        <button type="button" class="ai-btn ai-btn--danger" :disabled="!card.payload_digest" @click="emit('confirm')">
          {{ t('aiAssistant.actionConfirm') }}
        </button>
        <button type="button" class="ai-btn" @click="emit('cancel')">
          {{ t('aiAssistant.actionCancel') }}
        </button>
      </div>
    </template>

    <!-- C6 创建项目确认卡 -->
    <template v-else-if="card.kind === 'project'">
      <p class="ai-card-title">
        <el-icon><Document /></el-icon>{{ t('aiAssistant.actionProjectTitle') }}
      </p>
      <ul class="ai-del-list">
        <li>
          <span class="ai-del-name">{{ t('aiAssistant.actionProjectCode') }}</span>
          <span class="ai-del-meta">{{ card.code ?? '—' }}</span>
        </li>
        <li>
          <span class="ai-del-name">{{ t('aiAssistant.actionProjectName') }}</span>
          <span class="ai-del-meta">{{ card.name ?? '—' }}</span>
        </li>
      </ul>
      <div class="ai-card-acts">
        <button type="button" class="ai-btn ai-btn--primary" :disabled="!card.payload_digest" @click="emit('confirm')">
          {{ t('aiAssistant.actionConfirm') }}
        </button>
        <button type="button" class="ai-btn" @click="emit('cancel')">
          {{ t('aiAssistant.actionCancel') }}
        </button>
      </div>
    </template>

    <!-- 已执行：一次性撤销（删除没有撤销实现，M15：C7 依赖回收站，
         卡片不摆一个点了必失败的按钮） -->
    <template v-else-if="card.kind === 'applied'">
      <p class="ai-card-ok">
        <el-icon><CircleCheck /></el-icon>{{ t('aiAssistant.actionApplied') }}
        <span v-if="targetLabel"> · {{ targetLabel }}</span>
      </p>
      <button v-if="undoable" type="button" class="ai-btn" @click="emit('undo')">
        {{ t('aiAssistant.actionUndo') }}
      </button>
    </template>

    <!--
      变量推荐区。放在 kind 分支之外是有意的：经典 C8 卡 apply
      成功后 kind 变成 applied，但 operation_id 刚写回，推荐区要随之可用
      （「确认执行创建操作后可添加」→ 两个动作出现）。默认全部不勾选、
      任何路径都不自动保存；唯一落库入口仍是操作弹窗的保存按钮。
    -->
    <div v-if="suggestionsVisible" class="ai-vars" role="group">
      <div class="ai-vars-head">
        <span class="ai-diff-label">{{ t('aiAssistant.actionRecommendedVars') }}</span>
        <button type="button" class="ai-btn" :disabled="selectableCount === 0" @click="selectAllRows">
          {{ t('aiAssistant.actionSelectAllVars') }}
        </button>
        <button type="button" class="ai-btn" @click="ignoreVars">
          {{ t('aiAssistant.actionIgnoreVars') }}
        </button>
      </div>
      <ul class="ai-vars-list">
        <li
          v-for="(row, i) in suggestionList"
          :key="`${i}-${row.var}`"
          class="ai-vars-row"
          :class="{ 'ai-vars-row--disabled': row.action !== 'add' }"
        >
          <input
            type="checkbox"
            :checked="selectedRows.has(i)"
            :disabled="row.action !== 'add'"
            @change="onRowToggle(i, $event)"
          >
          <span class="ai-vars-name">{{ row.var || '—' }}</span>
          <span class="ai-vars-path">{{ row.path }}</span>
          <span v-if="row.action === 'conflict'" class="ai-vars-tag">
            {{ t('aiAssistant.actionVarExists') }}
          </span>
          <span v-else-if="row.action === 'invalid'" class="ai-vars-tag">
            {{ t('aiAssistant.actionVarInvalid') }}
          </span>
        </li>
      </ul>
      <p v-if="classicCreate" class="ai-card-meta">
        {{ t('aiAssistant.actionConfirmCreateFirst') }}
      </p>
      <p v-else-if="addVarsMismatch" class="ai-card-warning">
        {{ t('aiAssistant.actionBankOpMismatch') }}
      </p>
      <p v-if="draftAdded !== 'none'" class="ai-card-meta ai-card-meta--ok">
        {{ draftAdded === 'partial'
          ? t('aiAssistant.actionDraftAddedPartial')
          : t('aiAssistant.actionDraftAdded') }}
      </p>
      <div v-if="!classicCreate" class="ai-card-acts">
        <button
          type="button"
          class="ai-btn ai-btn--primary"
          :disabled="selectedSuggestions.length === 0 || (targetMatched && targetReadonly)"
          @click="addSelectedVars()"
        >
          {{ t('aiAssistant.actionAddSelectedVars') }}
        </button>
        <button type="button" class="ai-btn" @click="openSqlSettings()">
          {{ t('aiAssistant.actionOpenSqlSettings') }}
        </button>
        <button
          v-if="addVarsMismatch || targetMismatch"
          type="button"
          class="ai-btn"
          @click="openSqlSettings()"
        >
          {{ t('aiAssistant.actionOpenMatchingOp') }}
        </button>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { CircleCheck, Document, Key, WarningFilled } from '@/components/icons'
import { ElMessage, ElMessageBox } from 'element-plus'

import type { ActionCardState } from '@/api/aiAssistant'
import {
  consumeNavigationResult,
  navigationNeedsRecovery,
  useAssistantPageBridgeStore,
  type ApplyMode,
} from '@/stores/assistantPageBridge'
import { useAssistantHandoffStore } from '@/stores/assistantHandoff'
import { routeDiffCard } from '@/utils/assistantActionRoute'
import {
  cardIdentity,
  pageTargetOf,
  showsPreviewState,
  showsServerConfirm,
  suggestionRows,
} from '@/utils/assistantPageMatch'
import { impactParts } from './impactParts'
import { shortId } from '@/utils/shortId'

/**
 * 确认卡的三种形态 + 已执行态。字段与后端 preview 响应同形：
 * grant：签发授权所需五元组（前端展示用不到 capability/action 的完整语义，
 * 但 emit('grant') 时上层要从 card 上取）。
 * diff：before/after 原文（模板 JSON 或 SQL，等宽展示）。
 * delete：目标清单 + 计数 + 可恢复性。
 * applied：apply 成功后的收尾卡（带撤销）。
 *
 * 类型直接用 api 层的 ActionCardState。
 */
const props = defineProps<{ card: ActionCardState }>()
const emit = defineEmits<{
  (e: 'confirm'): void
  (e: 'cancel'): void
  (e: 'grant'): void
  (e: 'undo'): void
  (e: 'retry'): void
}>()

const { t } = useI18n()

/** 删除动作没有撤销实现（M15），不显示必失败的「撤销」。 */
const undoable = computed(() => props.card.capability !== 'delete')

/**
 * 卡片对应的对象名（服务端真值）。
 *
 * 验收 66：授权卡与完成态都必须能看出「针对谁」。载荷字段随能力不同，
 * 与后端 action_card_answer 同一取序，但只用于展示，不参与执行判据。
 */
const targetLabel = computed(() => {
  for (const value of [props.card.name, props.card.example_name, props.card.project_name]) {
    if (typeof value === 'string' && value.trim()) return value.trim()
  }
  const first = props.card.targets?.[0]?.name
  if (typeof first === 'string' && first.trim()) return first.trim()
  return typeof props.card.code === 'string' ? props.card.code.trim() : ''
})

/* 选区外变更检测结果。 */
const outsideChanges = computed(() =>
  props.card.kind === 'diff' ? props.card.outside_changes ?? [] : [])
const outsideUnlocated = computed(() =>
  outsideChanges.value.some((c) => c.unlocated))
const outsideCount = computed(() =>
  outsideUnlocated.value ? 0 : outsideChanges.value.length)

/** 应用：检出选区外变更时二次确认（unlocated 只提示不拦）。 */
async function onConfirm(): Promise<void> {
  if (outsideCount.value > 0) {
    try {
      await ElMessageBox.confirm(
        t('aiAssistant.outsideChangesConfirm', { n: outsideCount.value }),
        t('aiAssistant.actionDiffTitle'),
        { type: 'warning', confirmButtonText: t('aiAssistant.actionConfirm'),
          cancelButtonText: t('aiAssistant.actionCancel') },
      )
    } catch {
      return // 用户取消：停留在卡上
    }
  }
  emit('confirm')
}

/** 需要「先核对执行清单」的三种待确认卡（授权卡没有清单；bank_op 无 C8 preview）。 */
const showPreviewState = computed(() => showsPreviewState(props.card))

/**
 * C8 的 diff 卡（SQL 操作）。判定走与 dock 完全相同的纯函数
 * 两边各写一份条件时，一旦漂移就会出现「卡片按 SQL 渲染、执行走模板通道」
 * 这种最危险的错配。
 */
const isSqlCard = computed(() => routeDiffCard(props.card) === 'sql')

/* ------------------------------------------------------------------ */
/* 页面写回（apply_target）与变量推荐 */
/* ------------------------------------------------------------------ */

const bridge = useAssistantPageBridgeStore()
const handoff = useAssistantHandoffStore()

/** apply_target 决定写回通道；未知/缺省 = 经典 C4/C5/C8 卡。 */
const applyTarget = computed(() => pageTargetOf(props.card))
const isExampleTarget = computed(() => applyTarget.value === 'example_editor')
const isBankOpTarget = computed(() => applyTarget.value === 'bank_op')
/** 写回/严格匹配载荷：只带契约里的实体字段，不夹带 after/name 等模型产物。 */
const identity = computed(() => cardIdentity(props.card))

/**
 * 页面匹配单次出口：只调一次 `bridge.matchPage`，matched /
 * state / hasProvider 都来自同一次扫描。不能并列再读任意 kind 的栈顶状态
 * 那会把下层可写页面误判成只读（或反之）。
 */
const pageMatch = computed(() => {
  const target = applyTarget.value
  return target === null ? null : bridge.matchPage(target, identity.value)
})
const targetMatched = computed(() => !!pageMatch.value?.matched)
/** 匹配的页面只读：不渲染写回按钮（只保留取消/查看）。 */
const targetReadonly = computed(() =>
  !!pageMatch.value?.matched && !!pageMatch.value?.state?.readonly)
/** bridgeAvailable：匹配且非只读——唯一允许写回页面的判据。 */
const bridgeAvailable = computed(() => targetMatched.value && !targetReadonly.value)
/** 同 kind provider 存在但无唯一可写匹配 = 结果来自另一个编辑页面或双开。 */
const targetMismatch = computed(() =>
  !!pageMatch.value && !pageMatch.value.matched && pageMatch.value.hasProvider)

/** 本地写回态：成功后禁用写回按钮，避免同一结果被重复应用。 */
const applied = ref(false)

/** 写回页面：buffer/trial/save（示例编辑器）或 fill/fill_run（数据银行表单）。 */
async function applyToPage(mode: ApplyMode): Promise<void> {
  const target = applyTarget.value
  if (target === null || applied.value) return
  const payload = target === 'example_editor'
    ? { ...identity.value, body: props.card.after ?? '' }
    : { ...identity.value, sql: props.card.after ?? '' }
  const res = await bridge.apply(target, mode, payload)
  if (res.ok) applied.value = true
  // Ruling 24（T9 fix）：cancelled 是用户在覆盖确认里选了「取消」的**终态**，
  // 不是失败——渲染中性提示，不弹红色「写回失败」。
  else if (res.reason === 'cancelled') ElMessage.info(t('aiAssistant.actionApplyCancelled'))
  // P1-5：fill 落表成功但 run 端点失败 —— 卡片**不禁用**（用户
  // 还可以只填不跑），给「填入成功但运行失败」终态而不是红色「写回失败」。
  else if (res.reason === 'run_failed') ElMessage.warning(t('aiAssistant.actionFillRunFailed'))
  else ElMessage.error(t('aiAssistant.actionApplyFailed'))
}

/**
 * R19-a 补做：example_editor 卡片在匹配 provider 仍打开时跳过了 hydrate；
 * provider 从有变无且卡片没有摘要 → emit('retry') 一次，由 dock 的现有
 * action-retry 监听器调 store.hydrateActionCard 补 preview（退化成 C4 时
 * 仍有 payload_digest）。retryRequested 防止同一次关闭重复触发。
 *
 * F3：bank_op 卡没有 C8 退化路径（表单模式不签 grant，
 * create 卡无 bind_example_id），retry 只会得到必败的 preview，因此这里
 * 对非 example_editor 目标一律短路；banner 同步不展示「核对失败」。
 */
const retryRequested = ref(false)
watch(targetMatched, (now, prev) => {
  if (applyTarget.value !== 'example_editor') return
  if (now) {
    retryRequested.value = false
    return
  }
  const lostProvider = prev === true
  // 首帧就没有 provider（hydrate 已跳过、也没在核对）：同样补一次，避免
  // 「卡片挂载前页面恰好关闭」留下永远禁用的确认按钮。
  const missingAtMount = prev === undefined
    && !props.card.payload_digest && !props.card.hydrating
  if (!props.card.payload_digest && !retryRequested.value
      && (lostProvider || missingAtMount)) {
    retryRequested.value = true
    emit('retry')
  }
}, { immediate: true })

/* ---- 变量推荐：默认不勾选、不自动保存、不调用变量写入端点 ---- */

const varsIgnored = ref(false)
const selectedRows = ref(new Set<number>())
const draftAdded = ref<'none' | 'ok' | 'partial'>('none')
const addVarsMismatch = ref(false)

/** 已存在/非法行用与弹窗完全相同的 planCaptureMerge 预览（单一真源）。 */
const suggestionList = computed(() =>
  suggestionRows(bridge.currentCaptureVars(), props.card.capture_suggestions))
const suggestionsVisible = computed(() =>
  isSqlCard.value && !varsIgnored.value && suggestionList.value.length > 0)
const selectableCount = computed(() =>
  suggestionList.value.filter((row) => row.action === 'add').length)
/** 勾选且仍可添加的行：UI 与提交同一份过滤，禁用行永远不会被带进草稿。 */
const selectedSuggestions = computed(() =>
  suggestionList.value
    .filter((row, i) => row.action === 'add' && selectedRows.value.has(i))
    .map((row) => ({ var: row.var, path: row.path })))

/**
 * 经典 C8 新建卡：example_id 非空且 operation_id 为空时，操作还没创建，
 * 推荐区两个动作先不出现；C8 apply 成功后 store 写回 operation_id，动作自动出现。
 */
const classicCreate = computed(() =>
  applyTarget.value === null
  && props.card.example_id != null
  && props.card.operation_id == null)

function onRowToggle(index: number, event: Event): void {
  const checked = (event.target as HTMLInputElement | null)?.checked ?? false
  const next = new Set(selectedRows.value)
  if (checked) next.add(index)
  else next.delete(index)
  selectedRows.value = next
}

/** 全选只覆盖可添加行；已存在/非法行保持未勾选。 */
function selectAllRows(): void {
  const next = new Set<number>()
  suggestionList.value.forEach((row, i) => {
    if (row.action === 'add') next.add(i)
  })
  selectedRows.value = next
}

function ignoreVars(): void {
  varsIgnored.value = true
}

/**
 * R50：消费 bridge 在 router.push resolve 后写的一次性结果。只有失败
 * （blocked/failed）或最终项目与卡片不一致才提示并清 handoff；ok（含
 * duplicated）/ 被更新导航接替（无结果）时绝不提示、绝不清 handoff
 */
async function consumeNavigationOutcome(): Promise<void> {
  const result = consumeNavigationResult()
  if (navigationNeedsRecovery(result, props.card.project_id)) {
    ElMessage.error(t('aiAssistant.handoffNavigationFailed'))
    handoff.clearBankOpDraft()
  }
}

/** 主操作：只追加未保存草稿行；stale 先确认，mismatch 给「打开对应操作」。 */
async function addSelectedVars(force = false): Promise<void> {
  const suggestions = selectedSuggestions.value
  if (suggestions.length === 0) return
  const payload = {
    project_id: props.card.project_id ?? '',
    datasource_id: props.card.datasource_id ?? null,
    operation_id: props.card.operation_id ?? null,
    sql: props.card.after ?? '',
    suggestions,
    page_token: props.card.page_token ?? undefined,
  }
  const result = await bridge.addCaptureSuggestions(
    force ? { ...payload, force: true } : payload,
  )
  if (result === 'stale') {
    try {
      await ElMessageBox.confirm(
        t('aiAssistant.actionSqlMismatchConfirm'),
        t('aiAssistant.actionSqlMismatchTitle'),
        {
          type: 'warning',
          confirmButtonText: t('aiAssistant.actionAddSelectedVars'),
          cancelButtonText: t('aiAssistant.actionCancel'),
        },
      )
    } catch {
      return // 用户取消：不覆盖表单 SQL
    }
    await addSelectedVars(true)
    return
  }
  if (result === 'navigated') {
    await consumeNavigationOutcome()
    return
  }
  if (result === 'mismatch') {
    // 打开的是另一个操作：不写入，给「打开对应操作」走 handoff。
    addVarsMismatch.value = true
    return
  }
  addVarsMismatch.value = false
  draftAdded.value = suggestionList.value.some((row) => row.action !== 'add')
    ? 'partial'
    : 'ok'
  selectedRows.value = new Set()
}

/** 次操作：只打开/跳转并聚焦变量区，不写任何草稿行。 */
async function openSqlSettings(): Promise<void> {
  try {
    await bridge.openBankOpSettings({
      project_id: props.card.project_id ?? '',
      datasource_id: props.card.datasource_id ?? null,
      operation_id: props.card.operation_id ?? null,
      sql: props.card.after ?? '',
      suggestions: [],
    })
  } catch {
    ElMessage.error(t('aiAssistant.actionOpenSqlSettingsFailed'))
    return
  }
  await consumeNavigationOutcome()
}

/* 授权卡披露能力与动作：只写「以你的身份执行」等于没说。 */
const GRANT_CAPABILITY_KEYS: Record<string, string> = {
  sql: 'aiAssistant.capabilitySql',
  project: 'aiAssistant.capabilityProject',
  delete: 'aiAssistant.capabilityDelete',
  response_template: 'aiAssistant.capabilityResponseTemplate',
  pre_steps: 'aiAssistant.capabilityPreSteps',
}
const GRANT_ACTION_KEYS: Record<string, string> = {
  create: 'aiAssistant.capabilityActionCreate',
  update: 'aiAssistant.capabilityActionUpdate',
  delete: 'aiAssistant.capabilityActionDelete',
}
const grantScopeText = computed(() => {
  const capKey = GRANT_CAPABILITY_KEYS[props.card.capability ?? '']
  const actKey = GRANT_ACTION_KEYS[props.card.action ?? '']
  if (!capKey || !actKey) return ''
  return t('aiAssistant.actionGrantScope', {
    capability: t(capKey), action: t(actKey),
  })
})

/** 删除卡单行影响摘要：后端给多少类计数就展示多少类（含级联删除面）。
 *  逻辑在 impactParts.ts 里，守卫可直接调用；这里只负责拼成一行。 */
function impactLine(tg: NonNullable<ActionCardState['targets']>[number]): string {
  return impactParts(tg, t).join(' · ')
}

const recoverText = computed(() =>
  props.card.recoverable
    ? t('aiAssistant.actionRecoverable')
    : t('aiAssistant.actionIrrecoverable'),
)
</script>

<style scoped>
.ai-card {
  margin-top: 8px;
  padding: 10px 12px;
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-md);
  background: var(--mp-color-bg-page);
  font-size: 12px;
}
.ai-card--delete {
  border-color: var(--mp-color-danger);
}
.ai-card-title {
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 0 0 6px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}
.ai-card-title--danger {
  color: var(--mp-color-danger);
}
.ai-card-body {
  margin: 0 0 8px;
  color: var(--mp-color-text-regular);
  line-height: 1.6;
}
/* C8：执行清单里的名称/说明/试运行结果（只读，不是可编辑表单）。 */
.ai-card-meta {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin: 0 0 6px;
  color: var(--mp-color-text-regular);
  line-height: 1.6;
  overflow-wrap: anywhere;
}
.ai-card-meta--ok {
  color: var(--mp-color-success);
}
.ai-card-acts {
  display: flex;
  gap: 8px;
  margin-top: 8px;
}
/* C5 前置步骤清单：顺序有意义（执行顺序），用有序列表表达 */
.ai-steps {
  flex-direction: column;
  gap: 2px;
}
.ai-steps-list {
  margin: 0;
  padding-left: 0;
  list-style: none;
  line-height: 1.7;
}
.ai-steps-name {
  color: var(--mp-color-text-primary);
}
.ai-steps-optional {
  margin-left: 6px;
  font-size: 11px;
  color: var(--mp-color-text-secondary);
}
/* 变量推荐区（默认不勾选；已存在/非法行灰显禁用） */
.ai-vars {
  margin-top: 10px;
  padding-top: 8px;
  border-top: 1px dashed var(--mp-color-border-light);
}
.ai-vars-head {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  margin-bottom: 6px;
}
.ai-vars-head .ai-diff-label {
  margin: 0;
}
.ai-vars-list {
  margin: 0;
  padding: 0;
  list-style: none;
}
.ai-vars-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  padding: 3px 0;
  color: var(--mp-color-text-regular);
}
.ai-vars-row--disabled {
  opacity: 0.6;
}
.ai-vars-name {
  font-family: var(--mp-font-mono, monospace);
  font-size: 11px;
  color: var(--mp-color-text-primary);
}
.ai-vars-path {
  min-width: 0;
  font-family: var(--mp-font-mono, monospace);
  font-size: 11px;
  color: var(--mp-color-text-secondary);
  overflow-wrap: anywhere;
}
.ai-vars-tag {
  padding: 0 6px;
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-sm);
  font-size: 10px;
  color: var(--mp-color-text-secondary);
}
.ai-btn {
  padding: 4px 12px;
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-sm);
  background: var(--mp-color-bg-card);
  color: var(--mp-color-text-regular);
  font-size: 12px;
  cursor: pointer;
}
.ai-btn:hover {
  border-color: var(--mp-color-primary);
  color: var(--mp-color-primary);
}
.ai-btn:disabled {
  opacity: 0.55;
  cursor: not-allowed;
}
.ai-btn:disabled:hover {
  border-color: var(--mp-color-border);
  color: var(--mp-color-text-regular);
}
.ai-btn--primary:disabled:hover {
  border-color: var(--mp-color-primary);
  color: var(--mp-color-bg-page);
}
.ai-btn--primary {
  border-color: var(--mp-color-primary);
  background: var(--mp-color-primary);
  color: var(--mp-color-bg-page);
}
.ai-btn--primary:hover {
  background: var(--mp-color-primary-hover);
  color: var(--mp-color-bg-page);
}
.ai-btn--danger {
  border-color: var(--mp-color-danger);
  background: var(--mp-color-danger);
  color: var(--mp-color-bg-page);
}
.ai-btn--danger:hover {
  filter: brightness(0.95);
  color: var(--mp-color-bg-page);
}
.ai-diff {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 8px;
}
.ai-diff-pane {
  min-width: 0;
}
.ai-diff-label {
  display: block;
  margin-bottom: 4px;
  font-size: 11px;
  color: var(--mp-color-text-secondary);
}
.ai-diff-label--after {
  color: var(--mp-color-primary);
}
.ai-diff-code {
  margin: 0;
  padding: 6px;
  max-height: 140px;
  overflow: auto;
  border: 1px solid var(--mp-color-border-light);
  border-radius: var(--mp-radius-sm);
  background: var(--mp-color-bg-card);
  font-family: var(--mp-font-mono, monospace);
  font-size: 11px;
  line-height: 1.5;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.ai-del-list {
  margin: 0 0 8px;
  padding-left: 18px;
  color: var(--mp-color-text-regular);
  line-height: 1.7;
}
.ai-del-name {
  font-weight: 500;
}
.ai-del-meta {
  margin-left: 6px;
  color: var(--mp-color-text-secondary);
  font-size: 11px;
}
.ai-card-impact {
  margin: 0 0 4px;
  color: var(--mp-color-text-regular);
}
.ai-impact-recover {
  color: var(--mp-color-danger);
}
.ai-preview-recovery {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  margin-bottom: 6px;
}
.ai-preview-recovery .ai-card-warning {
  margin: 0;
}
.ai-card-warning {
  margin: 0 0 4px;
  color: var(--mp-color-danger);
  font-weight: 500;
}
.ai-card-ok {
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 0 0 8px;
  color: var(--mp-color-success, var(--mp-color-primary));
}

@media (max-width: 560px) {
  .ai-diff {
    grid-template-columns: 1fr;
  }
}
</style>
