<!--
  聊天内 V2 任务步骤卡。
  吸收原 AiAssistantTaskFeed.vue 的全部执行逻辑后替代之：数据源由"列表 +
  5s 固定轮询"改为"单任务 getV2Task + 活跃态 3s 轮询"（终态与 blocked
  不自行变化，轮询即停）。两条出现路径共用本组件：
  本地路径：dock 发送规划成功后传 initialTask（plan 响应），首渲免请求；
  恢复路径：历史会话的 assistant 消息带 meta.workflow_task_id，只传
  taskId，挂载时拉服务端真实状态。
-->
<template>
  <article class="tsc">
    <div class="tsc-head">
      <strong class="tsc-goal">{{ task?.goal || task?.summary || t('aiAssistant.v2UntitledTask') }}</strong>
      <div class="tsc-head-meta">
        <!-- 状态只保留一处：图标承载语义，文字留给 tooltip / aria-label。
             此前卡头与步骤行各一个「已阻塞」文字 tag，同一状态重复出现两次。 -->
        <el-tooltip v-if="task" :content="statusLabel(task.status)" placement="top">
          <span
            class="tsc-status-icon"
            :class="[`is-${taskStatusVisual.tone}`, { 'is-spinning': statusSpins(task.status) }]"
            role="img"
            :aria-label="statusLabel(task.status)"
          >
            <el-icon :size="16"><component :is="statusIconComponent" /></el-icon>
          </span>
        </el-tooltip>
        <el-button v-if="task && canTask('cancel')" size="small" :icon="Close" @click="cancel()">{{ t('aiAssistant.v2Cancel') }}</el-button>
      </div>
    </div>
    <!--
      v-html 单一总入口白名单要求本节点是 .tsc 的直接子元素。
      摘要先结构化成「小标题 + 缩进正文」，正文仍走安全渲染实例。
    -->
    <div v-if="isCurrent !== false && task?.summary" class="tsc-summary" v-html="renderPlanSummaryDoc(task.summary, summaryLabels)"></div>

    <el-skeleton v-if="!task && !loadFailed && !listFailed" :rows="3" animated />
    <div v-else-if="!task" class="tsc-load-error">
      <p>{{ loadFailed ? t('aiAssistant.v2TaskLoadFailed') : t('aiAssistant.v2TaskSummaryError') }}</p>
      <el-button size="small" :icon="RefreshLeft" @click="retryLoad">{{ t('aiAssistant.v2TaskLoadRetry') }}</el-button>
    </div>

    <template v-else>
      <div v-if="isCurrent !== false" class="tsc-progress-row">
        <span class="tsc-progress">{{ progressLabel }}</span>
        <!-- 步骤状态条：每段 = 一步，颜色与图标同一套语义（完成绿 / 跳过黄 /
             阻塞红 / 运行蓝 / 待办灰），当前页段高亮；点段直接翻到该步。 -->
        <nav v-if="task?.steps.length" class="tsc-statusbar" :aria-label="t('aiAssistant.v2StatusBarAria')">
          <button
            v-for="(step, index) in task.steps"
            :key="step.step_key"
            type="button"
            class="tsc-statusbar-seg"
            :class="`is-${statusVisual(step.status).tone}`"
            :aria-label="segmentAria(step)"
            :aria-current="index === pageIndex ? 'step' : undefined"
            :title="segmentAria(step)"
            @click="goToStep(index)"
          >
            <!-- 当前页标记：圆点绑定 pageIndex，翻页时跟着走。原描边环已删除
                 （.container 的 overflow-x:auto 会把向外扩 3px 的环裁掉左侧；
                 用户裁决圆点可读性更好）。焦点语义仍由步骤行 is-focused 与
                 读屏后缀表达，不再占用状态条的第二维度。 -->
            <span v-if="index === pageIndex" class="tsc-statusbar-current" aria-hidden="true" />
            <span class="tsc-statusbar-bar" aria-hidden="true" />
          </button>
        </nav>
      </div>
      <p v-if="isCurrent !== false && focusHintKey" class="tsc-focus-hint">{{ t(focusHintKey) }}</p>
      <p v-if="isCurrent !== false && referenceImages?.length" class="tsc-ref-hint">{{ t('aiAssistant.v2ReferenceImagesHint', { n: referenceImages.length }) }}</p>

      <!-- 非当前任务卡：单行折叠态，只给步数与「展开」；summary/进度 meter/
           状态提示/参考图提示都在上面按 isCurrent 收起，避免折叠卡又铺满信息。 -->
      <div v-if="!isCurrent" class="tsc-compact">
        <span class="tsc-compact-text">
          {{ progressLabel }}
          <span v-if="task && ACTIVE_TASK_STATUSES.includes(task.status)" class="tsc-compact-refresh">· {{ t('aiAssistant.v2TaskSummaryExpandToRefresh') }}</span>
        </span>
        <el-button size="small" :icon="Expand" @click="emit('focus-task', task.id)">{{ t('aiAssistant.v2ExpandTask') }}</el-button>
      </div>

      <template v-else>

      <div v-if="task.status === 'needs_clarification' && task.clarifications?.length" class="tsc-clarify">
        <strong>{{ t('aiAssistant.v2NeedsInput') }}</strong>
        <div v-for="q in task.clarifications" :key="q.key" class="tsc-clarify-field">
          <label class="tsc-clarify-label">{{ q.prompt }} <em v-if="q.required">*</em></label>
          <template v-if="q.step_id && q.field_path">
            <el-select
              v-if="q.control === 'select'"
              :model-value="selectDraft(q.key)"
              size="small"
              :disabled="q.ready === false"
              :placeholder="q.reason || t('aiAssistant.v2AnswerPlaceholder')"
              class="tsc-clarify-control"
              popper-class="ai-dock-popper"
              :popper-options="{ strategy: 'fixed' }"
              @update:model-value="setSelectDraft(q.key, $event)"
            >
              <el-option v-for="option in q.options ?? []" :key="String(option.value)" :label="option.label" :value="option.value" />
            </el-select>
            <el-input-number
              v-else-if="q.control === 'number'"
              :model-value="numberDraft(q.key)"
              size="small"
              :controls="false"
              :disabled="q.ready === false"
              :placeholder="q.reason || t('aiAssistant.v2AnswerPlaceholder')"
              class="tsc-clarify-control"
              @update:model-value="setNumberDraft(q.key, $event)"
            />
            <el-switch
              v-else-if="q.control === 'switch'"
              :model-value="switchDraft(q.key)"
              :disabled="q.ready === false"
              @update:model-value="setSwitchDraft(q.key, $event)"
            />
            <el-input
              v-else
              :model-value="textDraft(q.key)"
              size="small"
              :disabled="q.ready === false"
              :placeholder="q.reason || t('aiAssistant.v2AnswerPlaceholder')"
              @update:model-value="setTextDraft(q.key, $event)"
            />
            <small v-if="q.ready === false" class="tsc-clarify-blocked">
              {{ t('aiAssistant.v2ClarificationBlocked', { fields: blockedFieldsText(q) }) }}
            </small>
          </template>
          <small v-else>{{ t('aiAssistant.v2ClarificationHint') }}</small>
        </div>
        <el-button
          v-if="task.status === 'needs_clarification'"
          size="small"
          type="primary"
          :loading="clarificationSubmitting"
          :disabled="clarificationSubmitting || !canSubmitClarifications"
          @click="submitClarifications"
          :icon="Check"
        >{{ t('aiAssistant.v2SubmitAnswers') }}</el-button>
        <!-- 会执行什么。确认/保留按钮仍只在 awaiting_plan_confirmation。 -->
        <div
          v-if="task.proposed_plan && (proposedSummary || proposedSteps.length)"
          class="tsc-clarify-proposal"
        >
          <span class="tsc-proposal-label">{{ t('aiAssistant.v2ReplanProposal') }}</span>
          <p v-if="proposedSummary" class="tsc-proposal-summary">{{ proposedSummary }}</p>
          <ul v-if="proposedSteps.length" class="tsc-proposal-steps">
            <li v-for="item in proposedSteps" :key="item.step_id" class="tsc-proposal-step">
              <el-tag size="small" :type="item.change === 'new' ? 'success' : item.change === 'changed' ? 'warning' : 'info'">
                {{ proposalChangeLabel(item.change) }}
              </el-tag>
              <div class="tsc-proposal-step-text">
                <span class="tsc-proposal-step-title">{{ item.title || item.step_id }}</span>
                <small v-if="item.preview || item.rationale" class="tsc-proposal-step-preview">{{ item.preview || item.rationale }}</small>
              </div>
            </li>
          </ul>
        </div>
      </div>

      <!-- 补充信息区的次级入口：方案不对 → 选一步驳回并重排。与「提交答案」
           是两条 API（rejectV2Step vs answerV2Clarifications）、两个 feedback。 -->
      <div v-if="task.status === 'needs_clarification'" class="tsc-clarify-reject">
        <template v-if="rejectable.length">
          <el-button size="small" :icon="ChatDotRound" @click="toggleClarifyReject">{{ t('aiAssistant.v2ClarifyRejectTitle') }}</el-button>
          <div v-if="clarifyRejectOpen" class="tsc-clarify-reject-body">
            <label class="tsc-clarify-reject-label">{{ t('aiAssistant.v2ClarifyRejectStep') }}</label>
            <el-select
              v-model="clarifyRejectStepKey"
              size="small"
              class="tsc-clarify-reject-select"
              popper-class="ai-dock-popper"
              :popper-options="{ strategy: 'fixed' }"
            >
              <el-option v-for="item in rejectable" :key="item.step_key" :label="stepTitle(item)" :value="item.step_key" />
            </el-select>
            <div v-if="clarifyRejectStep && clarifyRejectStep.impact" class="tsc-impact">
              <span class="tsc-impact-title">{{ t('aiAssistant.v2ImpactScope') }}</span>
              <span v-if="clarifyRejectStep.impact.error_code" class="tsc-impact-error">{{ t('aiAssistant.v2ImpactUnavailable') }}</span>
              <template v-else>
                <span v-if="clarifyRejectStep.impact.names?.length" class="tsc-impact-names">{{ clarifyRejectStep.impact.names.join(' · ') }}</span>
                <span v-if="impactLine(clarifyRejectStep.impact)" class="tsc-impact-counts">{{ impactLine(clarifyRejectStep.impact) }}</span>
              </template>
            </div>
            <el-input
              v-model="clarifyRejectDraft"
              type="textarea"
              :rows="2"
              :maxlength="2000"
              :placeholder="t('aiAssistant.v2ClarifyRejectHint')"
            />
            <div class="tsc-reject-acts">
              <el-button size="small" type="primary" :loading="clarifyRejectSubmitting" :disabled="clarifyRejectSubmitting || !clarifyRejectStepKey || !clarifyRejectDraft.trim()" @click="submitClarificationReject" :icon="Check">{{ t('aiAssistant.v2ClarifyRejectSubmit') }}</el-button>
            </div>
          </div>
        </template>
        <p v-else class="tsc-muted tsc-clarify-reject-empty">{{ t('aiAssistant.v2NoRejectableStep') }}</p>
      </div>

      <div v-if="task.status === 'replanning'" class="tsc-replanning">
        <span class="tsc-spinner" aria-hidden="true" />
        <span>{{ t('aiAssistant.v2ReplanningHint') }}</span>
        <p v-if="replanFailed" class="tsc-replan-error">{{ t('aiAssistant.v2ReplanFailed') }}</p>
        <el-button v-if="replanFailed" size="small" :icon="RefreshLeft" @click="retryReplan">{{ t('aiAssistant.v2ReplanRetry') }}</el-button>
      </div>

      <div v-if="task.status === 'awaiting_outline' && task.outline" class="tsc-outline">
        <strong class="tsc-outline-title">{{ t('aiAssistant.v2OutlineTitle') }}</strong>
        <div v-if="task.outline.can_auto_steps?.length" class="tsc-outline-block">
          <span class="tsc-outline-label">{{ t('aiAssistant.v2OutlineAutoSteps') }}</span>
          <ol class="tsc-outline-list">
            <li v-for="(item, idx) in task.outline.can_auto_steps" :key="`${idx}-${item.title}`" class="tsc-outline-item">
              <span class="tsc-outline-item-title">{{ item.title }}</span>
              <small v-if="item.description" class="tsc-outline-item-desc">{{ item.description }}</small>
            </li>
          </ol>
        </div>
        <div v-if="task.outline.manual_checkpoints?.length" class="tsc-outline-manual">
          <span class="tsc-outline-manual-label">
            <el-icon :size="13"><WarningFilled /></el-icon>
            {{ t('aiAssistant.v2OutlineManualSection') }}
          </span>
          <ul class="tsc-outline-manual-list">
            <li v-for="(cp, idx) in task.outline.manual_checkpoints" :key="`${idx}-${cp.title}`" class="tsc-outline-manual-item">
              <strong>{{ cp.title }}</strong>
              <p>{{ cp.instruction }}</p>
            </li>
          </ul>
        </div>
        <div v-if="task.outline.assumptions?.length" class="tsc-outline-block">
          <span class="tsc-outline-label">{{ t('aiAssistant.v2OutlineAssumptions') }}</span>
          <ul class="tsc-outline-plain-list">
            <li v-for="(item, idx) in task.outline.assumptions" :key="idx">{{ item }}</li>
          </ul>
        </div>
        <div v-if="task.outline.questions?.length" class="tsc-outline-block">
          <span class="tsc-outline-label">{{ t('aiAssistant.v2OutlineQuestions') }}</span>
          <ul class="tsc-outline-plain-list">
            <li v-for="(item, idx) in task.outline.questions" :key="idx">{{ item }}</li>
          </ul>
        </div>
        <el-input
          v-model="outlineFeedback"
          type="textarea"
          :rows="2"
          :maxlength="2000"
          :disabled="props.outlineBusy"
          :placeholder="t('aiAssistant.v2OutlineFeedbackPlaceholder')"
        />
        <div class="tsc-outline-acts">
          <el-button
            v-if="canTask('outline_revise')"
            size="small"
            :disabled="props.outlineBusy || !outlineFeedback.trim()"
            :icon="EditPen"
            @click="reviseOutline"
          >{{ t('aiAssistant.v2OutlineRevise') }}</el-button>
          <el-button
            v-if="canTask('outline_confirm')"
            size="small"
            type="primary"
            :disabled="props.outlineBusy"
            :icon="Check"
            @click="confirmOutline"
          >{{ t('aiAssistant.v2OutlineConfirm') }}</el-button>
        </div>
      </div>

      <div v-if="task.status === 'awaiting_checkpoint' && activeCheckpointInfo" class="tsc-checkpoint">
        <div class="tsc-checkpoint-head">
          <el-icon :size="14" class="tsc-checkpoint-icon"><WarningFilled /></el-icon>
          <strong class="tsc-checkpoint-title">{{ activeCheckpointInfo.title || t('aiAssistant.v2CheckpointTitle') }}</strong>
        </div>
        <p class="tsc-checkpoint-desc">{{ activeCheckpointInfo.instruction }}</p>
        <div v-if="activeCheckpointInfo.projectId" class="tsc-checkpoint-nav">
          <el-button
            size="small"
            plain
            :icon="ArrowRight"
            @click="openCheckpointTarget(activeCheckpointInfo.projectId, activeCheckpointInfo.actionKind)"
          >{{ checkpointNavLabel(activeCheckpointInfo.actionKind) }}</el-button>
        </div>
        <el-input
          v-model="checkpointNote"
          size="small"
          :maxlength="500"
          :placeholder="t('aiAssistant.v2CheckpointNotePlaceholder')"
        />
        <div class="tsc-checkpoint-acts">
          <el-button
            v-if="canTask('checkpoint_skip') && activeCheckpointInfo.skippable"
            size="small"
            :loading="checkpointSkipSubmitting"
            :disabled="checkpointSkipSubmitting || checkpointContinueSubmitting"
            :icon="Close"
            @click="skipCheckpoint"
          >{{ t('aiAssistant.v2CheckpointSkip') }}</el-button>
          <el-button
            v-if="canTask('checkpoint_continue')"
            size="small"
            type="primary"
            :loading="checkpointContinueSubmitting"
            :disabled="checkpointContinueSubmitting || checkpointSkipSubmitting"
            :icon="VideoPlay"
            @click="continueCheckpoint"
          >{{ t('aiAssistant.v2CheckpointContinue') }}</el-button>
        </div>
      </div>

      <div v-if="task.status === 'awaiting_plan_confirmation'" class="tsc-proposal">
        <strong class="tsc-proposal-title">{{ t('aiAssistant.v2ReplanProposal') }}</strong>
        <p v-if="task.replan_feedback" class="tsc-proposal-reason">
          <span class="tsc-proposal-label">{{ t('aiAssistant.v2ReplanReason') }}</span>
          {{ task.replan_feedback }}
        </p>
        <p v-if="proposedSummary" class="tsc-proposal-summary">{{ proposedSummary }}</p>
        <ul class="tsc-proposal-steps">
          <li v-for="item in proposedSteps" :key="item.step_id" class="tsc-proposal-step">
            <el-tag size="small" :type="item.change === 'new' ? 'success' : item.change === 'changed' ? 'warning' : 'info'">
              {{ proposalChangeLabel(item.change) }}
            </el-tag>
            <div class="tsc-proposal-step-text">
              <span class="tsc-proposal-step-title">{{ item.title || item.step_id }}</span>
              <small v-if="item.preview || item.rationale" class="tsc-proposal-step-preview">{{ item.preview || item.rationale }}</small>
            </div>
          </li>
        </ul>
        <p v-if="proposalCompensationCount" class="tsc-proposal-impact">{{ t('aiAssistant.v2ReplanImpact', { n: proposalCompensationCount }) }}</p>
        <p v-if="proposalDeleteCount" class="tsc-proposal-delete">{{ t('aiAssistant.v2ReplanDeleteHint') }}</p>
        <div class="tsc-proposal-acts">
          <el-button v-if="canTask('replan_confirm')" size="small" type="primary" :loading="replanConfirmSubmitting" :disabled="replanConfirmSubmitting" @click="confirmReplan" :icon="Check">{{ t('aiAssistant.v2ReplanConfirm') }}</el-button>
          <el-button v-if="canTask('replan_reject')" size="small" :loading="replanRejectSubmitting" :disabled="replanRejectSubmitting" @click="rejectReplan" :icon="Close">{{ t('aiAssistant.v2ReplanKeepOriginal') }}</el-button>
        </div>
      </div>

      <!-- 计划卡片：每页一步，左右翻页；状态条与页面同步。写操作仍只出现在
           当前焦点页（单焦点契约不变），非焦点页只读并提供「处理这一步」。 -->
      <section v-if="task.steps.length" class="tsc-plan-card" :aria-label="t('aiAssistant.v2PlanCardTitle')">
        <div class="tsc-plan-card-head">
          <span class="tsc-plan-card-title">{{ t('aiAssistant.v2PlanCardTitle') }}</span>
          <!-- 单步任务没有可翻的页：整块翻页控件隐藏（用户实拍：1/1 时的
               左右箭头永远禁用，是纯装饰噪声）。多步任务同理：首/末页的
               反向箭头不展示（用户实拍 1/4 时的 ←），但保留槽位与禁用态，
               避免页码在翻到末页时横向跳动。 -->
          <div v-if="task.steps.length > 1" class="tsc-plan-card-nav">
            <el-button
              size="small"
              text
              :icon="ArrowLeft"
              :class="{ 'is-edge-hidden': pageIndex <= 0 }"
              :disabled="pageIndex <= 0"
              :aria-label="t('aiAssistant.v2PlanPrev')"
              :title="t('aiAssistant.v2PlanPrev')"
              @click="prevStep"
            />
            <span
              class="tsc-plan-card-count"
              aria-live="polite"
              :aria-label="t('aiAssistant.v2PlanPageAria', { current: pageIndex + 1, total: task.steps.length })"
            >{{ pageIndex + 1 }} / {{ task.steps.length }}</span>
            <el-button
              size="small"
              text
              :icon="ArrowRight"
              :class="{ 'is-edge-hidden': pageIndex >= task.steps.length - 1 }"
              :disabled="pageIndex >= task.steps.length - 1"
              :aria-label="t('aiAssistant.v2PlanNext')"
              :title="t('aiAssistant.v2PlanNext')"
              @click="nextStep"
            />
          </div>
        </div>
        <ol class="tsc-steps">
          <li v-for="step in pagedSteps" :key="step.step_key"
            class="tsc-step" :class="{ 'is-current': step.step_key === currentStepKey, 'is-focused': step.step_key === focusedStepKey }">
            <div class="tsc-step-head">
              <!-- 单步任务没有「第几步」的信息：序号徽标隐藏，只留标题。 -->
              <span v-if="task.steps.length > 1" class="tsc-step-no">{{ stepNumber(step) }}</span>
              <span class="tsc-step-title">{{ stepTitle(step) }}</span>
              <!--
                查看/收起内容：内容面板的开关归到步骤标题行。
                原先它是动作行的第三个按钮，420px 停靠宽度下「说明问题 + 查看 +
                批准」放不下，批准按钮被折到第二行只剩一个孤立按钮。
              -->
              <el-button
                v-if="step.step_key === focusedStepKey && step.form?.fields?.length"
                size="small"
                text
                class="tsc-detail-toggle"
                :icon="contentOpen[step.step_key] ? ArrowUpBold : ArrowDown"
                :aria-label="detailToggleLabel(step)"
                :title="detailToggleLabel(step)"
                :aria-expanded="contentOpen[step.step_key] ? 'true' : 'false'"
                :aria-controls="contentOpen[step.step_key] ? detailId(step) : undefined"
                @click="toggleDetail(step)"
              />
              <el-button
                v-if="step.step_key !== focusedStepKey && canUndoStep(step)"
                size="small"
                link
                class="tsc-undo-step"
                :loading="undoingStepKey === step.step_key"
                :disabled="undoingStepKey !== null || batchApproving"
                :icon="RefreshLeft"
                @click="undoStep(step)"
              >{{ t('aiAssistant.v2UndoStep') }}</el-button>
              <el-button v-if="step.step_key !== focusedStepKey" size="small" link class="tsc-switch-step" :icon="ArrowRight" @click="focusStep(step)">{{ t('aiAssistant.v2SwitchStep') }}</el-button>
            </div>
          <small v-if="step.depends_on.length" class="tsc-muted">{{ t('aiAssistant.v2DependsOn') }}: {{ dependencyTitles(step).join(', ') }}</small>
          <template v-if="step.step_key === focusedStepKey">
            <!--
              卡片主体：不依赖编辑表单展开，始终展示
              关键字段行与 SQL 只读块。SQL 用 <pre> 文本节点插值渲染；
              数据源显示 options 的 label，找不到显示占位文案而非裸 id。
            -->
            <div v-if="readonlySqlField(step)" class="tsc-prefill">
              <div class="tsc-prefill-meta">
                <span v-if="datasourceName(step)" class="tsc-prefill-ds">{{ t('aiAssistant.form.bankOp.datasource') }}: {{ datasourceName(step) }}</span>
                <span v-else-if="missingDatasource(step)" class="tsc-prefill-ds tsc-prefill-ds--empty">{{ t('aiAssistant.prefill.noDatasource') }}</span>
                <span class="tsc-prefill-type">{{ t('aiAssistant.prefill.typeReadonlySql') }}</span>
                <el-button
                  v-if="stepSqlText(step)"
                  link
                  size="small"
                  :icon="CopyDocument"
                  class="tsc-prefill-copy"
                  @click="copyStepSql(step)"
                >{{ prefillCopyState[step.step_key] === 'copied' ? t('aiAssistant.prefill.copied') : prefillCopyState[step.step_key] === 'failed' ? t('aiAssistant.prefill.copyFailed') : t('aiAssistant.prefill.copySql') }}</el-button>
              </div>
              <div class="tsc-prefill-sql">
                <span class="tsc-prefill-sql-label">{{ t('aiAssistant.prefill.sqlLabel') }}</span>
                <pre>{{ sqlDisplayText(step) }}</pre>
                <el-button
                  v-if="sqlCollapsible(step)"
                  link
                  size="small"
                  :icon="prefillExpanded[step.step_key] ? ArrowUpBold : ArrowDown"
                  @click="prefillExpanded[step.step_key] = !prefillExpanded[step.step_key]"
                >{{ prefillExpanded[step.step_key] ? t('aiAssistant.form.collapseCode') : t('aiAssistant.form.expandCode') }}</el-button>
              </div>
            </div>
            <!-- prefill 代填回执（Ruling 17/22）：成功「已填入尚未保存」、取消/
                 失败「待填入 + 打开并填入」。apply 在途显示「正在填入」。 -->
            <div v-if="prefillStatus(step) !== 'idle'" class="tsc-prefill-status">
              <template v-if="prefillPending[step.step_key] === 'applying'">
                <span class="tsc-prefill-pending">{{ t('aiAssistant.prefill.applying') }}</span>
              </template>
              <template v-else-if="prefillStatus(step) === 'pending'">
                <span class="tsc-prefill-pending">{{ prefillPendingLabel(step) }}</span>
                <el-button size="small" type="primary" :icon="Check" @click="retryPrefill(step)">{{ t('aiAssistant.prefill.openAndFill') }}</el-button>
              </template>
              <template v-else>
                <span class="tsc-prefill-ok">{{ t('aiAssistant.prefill.filled') }}</span>
              </template>
            </div>
            <!-- 步骤正文按文档块排版：小标题 + 左侧缩进，与上方计划摘要同一套
                 视觉语言；markdown 仍走唯一安全渲染实例（多段/列表/标题都保留）。 -->
            <div v-if="stepPreview(step)" class="tsc-block">
              <span class="tsc-block-title">{{ t('aiAssistant.v2DocSteps') }}</span>
              <div class="tsc-block-body">
                <div class="tsc-step-preview" v-html="renderAssistantMarkdown(stepPreview(step))"></div>
                <em v-if="isStepModified(step)" class="tsc-modified">{{ t('aiAssistant.form.modified') }}</em>
              </div>
            </div>
            <!--
              目标对象：后端 form.targets 下发的只读实体名称（接口/模板/操作/项目）。
              用户 实拍：update 表单只带业务字段，模板名未填时
              看不出改的是哪个对象；页面上看不到内部 id，所以只渲染名称，
              查不到名称时给「已删除或不可见」占位，绝不回落裸 id。
              目标不进草稿与 PATCH。
            -->
            <div v-if="step.form?.targets?.length" class="tsc-block">
              <span class="tsc-block-title">{{ t('aiAssistant.v2TargetTitle') }}</span>
              <div class="tsc-block-body tsc-keyvals">
                <span v-for="target in step.form.targets" :key="target.name" class="tsc-kv">
                  <span class="tsc-kv-label">{{ t(target.label_key) }}</span>
                  <strong class="tsc-kv-value">{{ target.display_value || t('aiAssistant.v2TargetUnknown') }}</strong>
                </span>
              </div>
            </div>
            <!-- 关键值：后端 form.key_values 给出的精确落库值（名称/状态码等）。
                 它回答「具体写成什么」，与上方自然语言描述互补，必须有组标题，
                 否则会像一枚孤立徽标。 -->
            <div v-if="step.form?.key_values?.length" class="tsc-block">
              <span class="tsc-block-title">{{ t('aiAssistant.v2KeyValues') }}</span>
              <div class="tsc-block-body tsc-keyvals">
                <span v-for="kv in step.form.key_values" :key="kv.name" class="tsc-kv">
                  <span class="tsc-kv-label">{{ t(kv.label_key) }}</span>
                  <strong class="tsc-kv-value">{{ kv.value }}</strong>
                </span>
              </div>
            </div>
            <div v-if="step.impact" class="tsc-impact">
              <span class="tsc-impact-title">{{ t('aiAssistant.v2ImpactScope') }}</span>
              <span v-if="step.impact.error_code" class="tsc-impact-error">{{ t('aiAssistant.v2ImpactUnavailable') }}</span>
              <template v-else>
                <span v-if="step.impact.names?.length" class="tsc-impact-names">{{ step.impact.names.join(' · ') }}</span>
                <span v-if="impactLine(step.impact)" class="tsc-impact-counts">{{ impactLine(step.impact) }}</span>
                <!-- 引用风险行：这些 pre/post_steps 不会被删除清理，但删除后
                     会失效——必须让用户在确认前看到（否则确认清单少于实际影响）。 -->
                <span
                  v-if="step.impact.references?.length"
                  class="tsc-impact-counts"
                >{{ t('aiAssistant.v2ImpactStepRefs', { n: step.impact.references.length }) }}</span>
              </template>
            </div>
            <p v-if="stepErrorText(step)" class="tsc-error">{{ stepErrorText(step) }}</p>
            <!--
              对账事实：只在后端确实下发了 effect 时挂载；任务已取消
              时卡片保留只读债务展示（取消任务 ≠ 债务清除）。
            -->
            <ReconcileCard
              v-if="stepEffects(step).length"
              :key="`${task.id}:${step.step_key}`"
              :task-id="task.id"
              :effects="stepEffects(step)"
              :can-act="reconcileGate(task.status).canAct"
              :can-retry="reconcileGate(task.status).canRetry"
              :output-missing="step.error_code === 'completed_unverified'"
              @applied="applyTask"
            />
            <div v-if="step.error_code === 'ai_permission_denied'" class="tsc-permission">
              <span class="tsc-permission-hint">{{ t('aiAssistant.v2PermissionDeniedHint') }}</span>
              <el-button
                size="small"
                type="primary"
                :icon="Setting"
                @click="store.openAssistantPermissions()"
              >{{ t('aiAssistant.permissionOpenSettings') }}</el-button>
            </div>
            <!-- 执行内容：默认只读，点「查看」展开；面板内再点「修改」才进编辑。
                 查看与修改合并为一个入口，避免为了看一眼内容被迫进编辑态。 -->
            <div v-if="step.form?.fields?.length" class="tsc-detail-wrap">
              <div v-if="contentOpen[step.step_key]" :id="detailId(step)" class="tsc-detail">
                <div class="tsc-detail-head">
                  <span class="tsc-detail-title">{{ t('aiAssistant.v2DetailTitle') }}</span>
                  <el-button
                    v-if="canEditStep(step) && !editMode[step.step_key]"
                    link
                    size="small"
                    :type="editIsPrimary(step) ? 'primary' : undefined"
                    :icon="EditPen"
                    @click="startEdit(step)"
                  >{{ t('aiAssistant.form.edit') }}</el-button>
                  <el-button
                    v-if="editMode[step.step_key]"
                    link
                    size="small"
                    :icon="ArrowLeft"
                    @click="cancelEdit(step)"
                  >{{ t('aiAssistant.actionCancel') }}</el-button>
                </div>
                <StepInputForm
                  :fields="step.form.fields"
                  :model-value="stepDraft(step)"
                  :view-only="!editMode[step.step_key]"
                  @update:model-value="(value) => setStepDraft(step.step_key, value)"
                />
                <p v-if="editMode[step.step_key] && step.status === 'awaiting_approval'" class="tsc-detail-hint">{{ t('aiAssistant.v2EditWithApprove') }}</p>
                <div v-if="editMode[step.step_key] && canSaveStep(step)" class="tsc-form-acts">
                  <el-button size="small" type="primary" :disabled="!hasStepChanges(step)" @click="saveStep(step)" :icon="Check">{{ t('aiAssistant.v2SaveStep') }}</el-button>
                </div>
              </div>
            </div>
            <!-- 审批门：需要用户确认的原因单独着色，紧贴动作行，不再混在灰色提示里。 -->
            <p v-if="gateText(step)" class="tsc-gate" :class="gateTone(step)">
              <el-icon class="tsc-gate-icon" aria-hidden="true"><WarningFilled /></el-icon>
              <span>{{ gateText(step) }}</span>
            </p>
            <!--
              步骤动作统一一行：次级「说明问题」→ 主操作「批准」。
              「查看/收起内容」在步骤标题行。
            -->
            <div v-if="showStepActions(step)" class="tsc-step-actions">
              <div class="tsc-action-buttons">
                <!-- 等待补充信息时驳回走补充信息区的独立入口：逐步驳回按钮只保留给
                     其他任务状态（后端 needs_clarification 允许 reject，但不是当前焦点）。 -->
                <div v-if="canRejectStep(step) && task.status !== 'needs_clarification' && showBatchSwitch" class="tsc-split-btn tsc-split-btn--secondary">
                  <el-button
                    v-if="canRejectStep(step) && task.status !== 'needs_clarification' && rejectMode === 'single'"
                    size="small" :disabled="batchApproving"
                    :icon="rejectOpen[step.step_key] ? ArrowUpBold : ChatDotRound"
                    :aria-expanded="rejectOpen[step.step_key] ? 'true' : 'false'"
                    :aria-controls="rejectOpen[step.step_key] ? rejectId(step) : undefined"
                    @click="toggleReject(step)"
                  >{{ t('aiAssistant.v2Reject') }}</el-button>
                  <el-button
                    v-else
                    size="small"
                    :disabled="batchApproving || !canTask('cancel')"
                    :icon="Close"
                    @click="cancel()"
                  >{{ t('aiAssistant.v2RejectAll') }}</el-button>
                  <el-dropdown
                    trigger="click"
                    popper-class="ai-dock-popper tsc-batch-popper"
                    :popper-options="{ strategy: 'fixed' }"
                    @command="onRejectModeChange"
                  >
                    <el-button
                      size="small"
                      class="tsc-split-caret"
                      :disabled="batchApproving"
                      :aria-label="t('aiAssistant.v2RejectSwitchAria')"
                    ><el-icon :size="12"><ArrowDown /></el-icon></el-button>
                    <template #dropdown>
                      <el-dropdown-menu>
                        <el-dropdown-item command="single" :class="{ 'is-active-mode': rejectMode === 'single' }">
                          {{ t('aiAssistant.v2RejectSingleOption') }}
                        </el-dropdown-item>
                        <el-dropdown-item command="all" :disabled="!canTask('cancel')" :class="{ 'is-active-mode': rejectMode === 'all' }">
                          {{ t('aiAssistant.v2RejectAllOption') }}
                        </el-dropdown-item>
                      </el-dropdown-menu>
                    </template>
                  </el-dropdown>
                </div>
                <el-button
                  v-else-if="canRejectStep(step) && task.status !== 'needs_clarification'"
                  size="small" text
                  :icon="rejectOpen[step.step_key] ? ArrowUpBold : ChatDotRound"
                  :aria-expanded="rejectOpen[step.step_key] ? 'true' : 'false'"
                  :aria-controls="rejectOpen[step.step_key] ? rejectId(step) : undefined"
                  @click="toggleReject(step)"
                >{{ t('aiAssistant.v2Reject') }}</el-button>
                <template v-if="canApproveStep(step)">
                  <div v-if="showBatchSwitch" class="tsc-split-btn tsc-split-btn--primary">
                    <el-button
                      size="small"
                      type="primary"
                      :loading="batchApproving || approvingStepKey === step.step_key"
                      :disabled="batchApproving || approvingStepKey !== null || approveBlocked(step)"
                      :icon="Check"
                      @click="approveMode === 'all' ? approveAll(step) : approve(step)"
                    >{{ approveMode === 'all' ? t('aiAssistant.v2ApproveAll') : t('aiAssistant.v2Approve') }}</el-button>
                    <el-dropdown
                      trigger="click"
                      popper-class="ai-dock-popper tsc-batch-popper"
                      :popper-options="{ strategy: 'fixed' }"
                      @command="onApproveModeChange"
                    >
                      <el-button
                        size="small"
                        type="primary"
                        class="tsc-split-caret"
                        :disabled="batchApproving || approvingStepKey !== null"
                        :aria-label="t('aiAssistant.v2ApproveSwitchAria')"
                      ><el-icon :size="12"><ArrowDown /></el-icon></el-button>
                      <template #dropdown>
                        <el-dropdown-menu>
                          <el-dropdown-item command="single" :class="{ 'is-active-mode': approveMode === 'single' }">
                            {{ t('aiAssistant.v2ApproveSingleOption') }}
                          </el-dropdown-item>
                          <el-dropdown-item command="all" :class="{ 'is-active-mode': approveMode === 'all' }">
                            {{ t('aiAssistant.v2ApproveAllOption') }}
                          </el-dropdown-item>
                        </el-dropdown-menu>
                      </template>
                    </el-dropdown>
                  </div>
                  <el-button
                    v-else
                    size="small"
                    type="primary"
                    :loading="approvingStepKey === step.step_key"
                    :disabled="approvingStepKey !== null || approveBlocked(step)"
                    @click="approve(step)"
                    :icon="Check"
                  >{{ t('aiAssistant.v2Approve') }}</el-button>
                </template>
                <el-button
                  v-if="canUndoStep(step)"
                  size="small"
                  :loading="undoingStepKey === step.step_key"
                  :disabled="undoingStepKey !== null || batchApproving || cancellingMode !== null"
                  :icon="RefreshLeft"
                  @click="undoStep(step)"
                >{{ t('aiAssistant.v2UndoStep') }}</el-button>
              </div>
            </div>
            <!-- 说明问题：与「查看与修改」面板同一文档块语言——小标题 + 缩进正文，
                 提交后由 AI 重排，不是删除这一步。 -->
            <div
              v-if="rejectOpen[step.step_key] && task.status !== 'needs_clarification'"
              :id="rejectId(step)"
              class="tsc-reject"
            >
              <span class="tsc-block-title">{{ t('aiAssistant.v2Reject') }}</span>
              <div class="tsc-block-body tsc-reject-body">
                <el-input
                  v-model="rejectDrafts[step.step_key]"
                  type="textarea"
                  :autosize="{ minRows: 3, maxRows: 6 }"
                  :maxlength="2000"
                  :placeholder="t('aiAssistant.v2RejectPlaceholder')"
                />
                <p class="tsc-reject-hint">{{ t('aiAssistant.v2RejectHint') }}</p>
                <!-- 收起复用上方「说明问题」按钮（展开态已显示向上箭头与 aria-expanded），
                     面板内不再放重复的「取消」。 -->
                <div class="tsc-reject-acts">
                  <el-button size="small" type="primary" :disabled="!rejectFeedback(step)" @click="submitReject(step)" :icon="Check">{{ t('aiAssistant.v2RejectSubmit') }}</el-button>
                </div>
              </div>
            </div>
            <el-button v-if="(step.status === 'failed' || step.error_code === 'ai_permission_denied') && canTask('retry')" size="small" @click="retry(step)" :icon="RefreshLeft">{{ t('aiAssistant.v2Retry') }}</el-button>
          </template>
        </li>
        </ol>
      </section>

      <div v-if="!task.steps.length && task.status !== 'awaiting_outline'" class="tsc-empty">
        <p>{{ t('aiAssistant.form.continueChatHint') }}</p>
        <el-button size="small" @click="emit('continue-chat')" :icon="ChatDotRound">{{ t('aiAssistant.form.continueChat') }}</el-button>
      </div>

      <div class="tsc-acts">
        <el-button v-if="canTask('run') && ['queued','running'].includes(task.status)" size="small" type="primary" :loading="continuingTask" :disabled="continuingTask" @click="continueTask()" :icon="VideoPlay">{{ t('aiAssistant.v2Continue') }}</el-button>
        <el-button v-if="task.status === 'paused' && canTask('resume')" size="small" @click="resume()" :icon="VideoPlay">{{ t('aiAssistant.v2Resume') }}</el-button>
        <el-button v-else-if="canTask('pause')" size="small" @click="pause()" :icon="VideoPause">{{ t('aiAssistant.v2Pause') }}</el-button>
      </div>
      </template>
    </template>
    <el-dialog
      v-model="cancelDialogOpen"
      :title="t('aiAssistant.v2CancelDialogTitle')"
      width="440px"
      append-to-body
      :z-index="3200"
      :close-on-click-modal="cancellingMode === null"
      :close-on-press-escape="cancellingMode === null"
      :show-close="cancellingMode === null"
    >
      <div class="tsc-cancel-body">
        <p class="tsc-cancel-desc">{{ t('aiAssistant.v2CancelDialogDesc') }}</p>
        <div v-if="rollbackStepItems.length" class="tsc-cancel-list-wrap">
          <strong class="tsc-cancel-list-title">{{ t('aiAssistant.v2CancelDialogRollbackList', { n: rollbackStepItems.length }) }}</strong>
          <ul class="tsc-cancel-list">
            <li v-for="item in rollbackStepItems" :key="item.step_key">{{ item.title }}</li>
          </ul>
        </div>
        <p v-if="rollbackSkippedStepItems.length" class="tsc-cancel-note">
          {{ t('aiAssistant.v2CancelDialogSkippedHint', { n: rollbackSkippedStepItems.length }) }}
        </p>
        <p v-if="rollbackBlockedMessage" class="tsc-cancel-blocked">{{ rollbackBlockedMessage }}</p>
      </div>
      <template #footer>
        <div class="tsc-cancel-footer">
          <el-button
            size="small"
            :icon="ArrowLeft"
            :disabled="cancellingMode !== null"
            @click="cancelDialogOpen = false"
          >{{ t('aiAssistant.v2CancelBack') }}</el-button>
          <el-button
            size="small"
            :icon="Close"
            :loading="cancellingMode === 'keep'"
            :disabled="cancellingMode !== null"
            @click="executeCancel(false, true)"
          >{{ t('aiAssistant.v2CancelKeepChanges') }}</el-button>
          <el-button
            size="small"
            :icon="RefreshLeft"
            :loading="cancellingMode === 'rollback'"
            :disabled="cancellingMode !== null || Boolean(rollbackBlockedMessage) || rollbackStepItems.length === 0"
            @click="executeCancel(true, true)"
          >{{ t('aiAssistant.v2CancelAndRollback', { n: rollbackStepItems.length }) }}</el-button>
        </div>
      </template>
    </el-dialog>
  </article>
</template>

<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch, type Component } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import {
  answerV2Clarifications, approveV2Step, cancelV2Task, confirmV2Replan,
  continueV2Checkpoint, getV2StepBody, getV2Task, grantV2Step, patchV2StepInput, pauseV2Task,
  rejectV2Replan, rejectV2Step, resumeV2Task, retryV2Step, runV2Replan,
  runV2TaskStep, skipV2Checkpoint, undoV2Effect,
  type V2FormField, type V2Clarification, type V2Step, type V2StepImpact, type V2Task,
} from '@/api/aiAssistantV2'
import StepInputForm from '@/components/assistant/StepInputForm.vue'
import ReconcileCard from '@/components/assistant/ReconcileCard.vue'
import { reconcileGate, type ReconcileEffect } from '@/components/assistant/reconcile'
import { replanPollAction } from '@/components/assistant/replanPolling'
import { shouldSyncPolling } from '@/components/assistant/replanPolling'
import {
  buildClarificationAnswers,
  canSubmitClarifications as canSubmitClarificationDrafts,
  type ClarificationDraft,
} from '@/components/assistant/clarificationDrafts'
import {
  ACTIVE_TASK_STATUSES, REJECTABLE_STEP_STATUSES, clampPageIndex, focusStepOf, mergeTaskSnapshot,
  nextClarifyRejectTarget, nextReplanFailed, rejectableSteps, shouldAutoDriveReplan,
  taskFocusKind, taskProgress, type TaskFocusKind,
} from '@/components/assistant/taskFocus'
import type { PlanSummaryLabels } from '@/components/assistant/planSummary'
import { renderPlanSummaryDoc } from '@/components/assistant/planSummary'
import {
  statusSpins, statusVisual, type TaskStatusIconKind,
} from '@/components/assistant/taskStatus'
import type { AssistantMessageImage } from '@/api/aiAssistant'
import { impactPartsFromCounts } from '@/components/assistant/impactParts'
import {
  dependencyTitlesOf, planStepsOf, stepTitleOf, type PlanStepLike,
} from '@/components/assistant/stepTitles'
import {
  hasMultiStepBatchToggle,
  isHighRiskDeleteStep,
  nextBatchApprovableStep,
  type TaskActionMode,
} from '@/utils/assistantTaskBatch'
// 旧守卫（ai-assistant-card.test.mts）钉死「整份组件里恰一次广播调用点」：
// emitAssistantApplied 单独一行导入；资源派生函数从同一模块另一行导入，
// 运行时由 ESM 去重，不会加载两份。
import { emitAssistantApplied } from '@/utils/assistantApplied'
import { appliedDetailForStep } from '@/utils/assistantApplied'
import { revertedDetailsForSteps } from '@/utils/assistantApplied'
import {
  foldCode, isCodeCollapsible, isStepFieldChanged, optionLabel, optionValue,
} from '@/utils/stepInputValue'
import { createActionPendingGate } from '@/utils/actionPendingGate'
import { copyToClipboard } from '@/utils/clipboard'
import { renderAssistantMarkdown } from '@/utils/markdown'
import { diffTaskProgress, shouldNotifyTaskProgress, visibleCompletedStepKeys } from '@/utils/assistantTaskProgress'
import { shouldHandoffPrefillFailure, toApplyPayload, type StepPrefill } from '@/utils/prefillPayload'
import {
  consumeNavigationResult, navigationNeedsRecovery, useAssistantPageBridgeStore,
} from '@/stores/assistantPageBridge'
import { useAssistantHandoffStore } from '@/stores/assistantHandoff'
import {
  isPrefillConsumed, markPrefillConsumed, resetPrefillConsumed,
} from '@/stores/prefillConsume'
import { useAssistantStore } from '@/stores/assistant'
import { ArrowDown, ArrowLeft, ArrowRight, ArrowUpBold, ChatDotRound, Check, CircleCheck, CircleClose, Clock, Close, CopyDocument, EditPen, Expand, Loading, QuestionFilled, RefreshLeft, Setting, VideoPause, VideoPlay, WarningFilled } from '@/components/icons'

const props = withDefaults(defineProps<{
  taskId?: string | null
  initialTask?: V2Task | null
  /** 本卡是否为 dock 的当前任务：非当前历史卡折叠且不轮询。 */
  isCurrent?: boolean
  /** dock 级轮询总开关：收敛为只保留当前卡的详情定时器。 */
  pollEnabled?: boolean
  /** 本地规划路径保存的参考图；历史恢复为 null（不可用），不猜前一条消息。 */
  referenceImages?: AssistantMessageImage[] | null
  /** dock 的任务列表是否已就绪（成功或失败都算）：历史卡据此补拉详情。 */
  listReady?: boolean
  /** 列表请求失败：无快照且非当前的历史卡也必须补拉一次详情。 */
  listFailed?: boolean
  /** Stage 2 大纲确认/调整请求进行中：由 dock 控制，禁用卡片内操作。 */
  outlineBusy?: boolean
  /** dock 直投的大纲确认/调整权威结果，绕过 initialTask 的当前卡屏蔽。 */
  authoritativeTask?: V2Task | null
}>(), {
  // Vue 布尔 prop 缺省会变 false，必须显式给 true，否则默认折叠且永不轮询。
  isCurrent: true,
  pollEnabled: true,
  referenceImages: null,
  listReady: false,
  listFailed: false,
  outlineBusy: false,
  authoritativeTask: null,
})
const emit = defineEmits<{
  (e: 'task-updated', task: V2Task): void
  /** 0 步任务没有可执行内容，回到输入框补充上下文。 */
  (e: 'continue-chat'): void
  /** 非当前折叠卡点「展开」：dock 把该任务切为 currentTaskId。 */
  (e: 'focus-task', taskId: string): void
  /** 人工检查点直达跳转：由 dock 统一持有 router 并导航。 */
  (e: 'checkpoint-nav', projectId: string, actionKind: string): void
  /** Stage 2 确认方案大纲并编译执行步骤（交由 dock 渲染蓝色重新生成 loading 气泡）。 */
  (e: 'outline-confirm', payload: { taskId: string; revision: number; feedback?: string }): void
  /** Stage 2 按意见调整方案大纲（交由 dock 渲染蓝色重新生成 loading 气泡）。 */
  (e: 'outline-revise', payload: { taskId: string; revision: number; feedback: string }): void
}>()
const { t, locale } = useI18n()
const store = useAssistantStore()
const pageBridge = useAssistantPageBridgeStore()

const task = ref<V2Task | null>(null)
/** 首次详情 GET 失败：无快照卡不能永远停在 skeleton，给行内错误 + 重试。 */
const loadFailed = ref(false)
/** 自动推进 replanning 失败：轮询停止，等用户显式重试（显式请求不静默）。 */
const replanFailed = ref(false)
/** per-step 草稿：只有进入编辑态才创建（默认只读查看，不产生草稿）。 */
const formDrafts = ref<Record<string, Record<string, unknown>>>({})
/** 执行内容面板展开态：默认收起，点「查看」展开只读面板。 */
const contentOpen = ref<Record<string, boolean>>({})
/** 面板内编辑态：默认只读，面板内点「修改」才进入编辑。 */
const editMode = ref<Record<string, boolean>>({})
/** 长正文全文缓存：任务载荷只带 2k 前缀，展开查看/进入编辑时按需拉全文。
 *  只覆盖表单值，不冻结其余字段——轮询更新仍能反映到面板。 */
const formBodies = ref<Record<string, { body: string; revision: number }>>({})
/** 驳回说明：per-step，默认收起（与修改表单同一交互口径）。 */
const rejectDrafts = ref<Record<string, string>>({})
const rejectOpen = ref<Record<string, boolean>>({})
const clarificationDrafts = ref<Record<string, ClarificationDraft>>({})

/** 控件与草稿的桥：控件类型不同，值类型也不同；读写集中在这里，
 *  模板不做类型转换（提交资格与组装由 clarificationDrafts 纯函数裁决）。 */
function textDraft(key: string): string {
  const value = clarificationDrafts.value[key]
  return typeof value === 'string' ? value : value == null ? '' : String(value)
}
function numberDraft(key: string): number | undefined {
  const value = clarificationDrafts.value[key]
  return typeof value === 'number' ? value : undefined
}
function selectDraft(key: string): string | number | null {
  const value = clarificationDrafts.value[key]
  return typeof value === 'string' || typeof value === 'number' ? value : null
}
function switchDraft(key: string): boolean {
  return clarificationDrafts.value[key] === true
}
function setTextDraft(key: string, value: string): void {
  clarificationDrafts.value[key] = value
}
function setNumberDraft(key: string, value: number | undefined | null): void {
  clarificationDrafts.value[key] = typeof value === 'number' ? value : null
}
function setSelectDraft(key: string, value: string | number | null | undefined): void {
  clarificationDrafts.value[key] = value ?? null
}
function setSwitchDraft(key: string, value: boolean | string | number): void {
  clarificationDrafts.value[key] = Boolean(value)
}
/** 未就绪提示：blocked_by 是 i18n 键，前端只翻译不推断依赖。 */
function blockedFieldsText(question: V2Clarification): string {
  return (question.blocked_by ?? []).map((key) => t(key)).join('、')
}

/**
 * prefill 代填结果：per-step。
 * pending 非空 = apply 最终未落表（弹窗不可用/取消/失败），卡片显示
 * 「待填入 + 打开并填入」终态而不是假成功。
 */
const prefillPending = ref<Record<string, string>>({})
/** 「打开并填入」显式重试的 stepKey：让已完成的旧 prefill 步骤重新进入
 *  applyTask 的消费候选，同时清掉一次性标记，避免 3s 轮询再次重放。 */
const retryPrefillKeys = ref<Record<string, boolean>>({})
/**
 * per-step 在飞的 apply 键（taskId:stepKey）：轮询与用户重试不得对同一步
 * 并发 apply。
 */
const prefillInFlight = new Set<string>()
/** prefill 步骤的 SQL 展示折叠态（与编辑表单展开无关）。 */
const prefillExpanded = ref<Record<string, boolean>>({})
/** SQL 复制反馈：copied / failed，几秒后清除。 */
const prefillCopyState = ref<Record<string, 'copied' | 'failed'>>({})
let timer: ReturnType<typeof setInterval> | undefined
let refreshSequence = 0
let unmounted = false
let continueRunSeq = 0
let approveActionSeq = 0
let batchApproveSeq = 0
const approvingStepKey = ref<string | null>(null)
const continuingTask = ref(false)
/** 详情请求的在途 taskId：轮询与展开同时触发 refresh 时只允许一个请求。 */
let refreshInFlightFor: string | null = null
/** 重排请求在途标志：3s 轮询不能叠加第二个 /replan/run（服务端租约之外的前端护栏）。 */
let replanInFlight = false

/** 活跃态才轮询（3s）：终态与 blocked 不自行变化，拉了也白拉。
 *  活跃状态清单与可驳回步骤清单只在 components/assistant/taskFocus.ts 定义
 *  一次（守卫 ai-assistant-card / ai-assistant-replan 钉住形状与后端对齐）。 */

/** 会改动已执行内容的补偿工具：提案新增这些步骤时提示「影响范围」。 */
const COMPENSATING_TOOLS = ['project.update', 'api.update', 'api_example.update', 'project.delete', 'api.delete']

/**
 * prefill 判定与展示：判据全部来自 step.output / step.form.fields，
 * 前端不手写第二份字段表。
 */
function stepPrefill(step: V2Step): StepPrefill | null {
  const prefill = (step.output as Record<string, unknown> | null)?.prefill
  return (prefill ?? null) as StepPrefill | null
}

/** prefill 回执状态：消费成功 / 明确失败 / 尚未回填。历史任务恢复时不能把
 *  「没有 pending」当成已成功——消费标记是模块级、刷新后会被清空。 */
function prefillStatus(step: V2Step): 'ok' | 'pending' | 'idle' {
  if (!task.value || !stepPrefill(step)) return 'idle'
  const pending = prefillPending.value[step.step_key]
  if (pending) return 'pending'
  return isPrefillConsumed(task.value.id, step.step_key) ? 'ok' : 'idle'
}

/** 卡片主体的 sql_text 只读字段：来自 step.form.fields（后端单一真源），
 *  与编辑表单展开无关；response_body 等 code 控件不受影响。 */
function readonlySqlField(step: V2Step): V2FormField | null {
  const field = step.form?.fields?.find(
    (item) => item.name === 'sql_text' && item.control === 'readonly_code',
  )
  return field ?? null
}

/** SQL 全文：优先 prefill.fields（后端 20k 全文），回退表单字段的 value。 */
function stepSqlText(step: V2Step): string {
  const prefillFields = stepPrefill(step)?.fields as Record<string, unknown> | undefined
  const raw = prefillFields && typeof prefillFields.sql_text === 'string'
    ? prefillFields.sql_text
    : readonlySqlField(step)?.value
  return typeof raw === 'string' ? raw : ''
}

/* 卡片主体展示文本：折叠态用 foldCode 截前 12 行/2000 字符。 */
function sqlDisplayText(step: V2Step): string {
  const raw = stepSqlText(step)
  if (!raw) return ''
  return prefillExpanded.value[step.step_key] ? raw : foldCode(raw)
}

function sqlCollapsible(step: V2Step): boolean {
  return isCodeCollapsible(stepSqlText(step))
}

/** 数据源名称：从 options 按 value 找 label；找不到显示占位文案，绝不显示裸 id。 */
function datasourceName(step: V2Step): string {
  const field = step.form?.fields?.find((item) => item.name === 'datasource_id')
  if (!field || !field.options?.length) return ''
  const hit = field.options.find((option) => optionValue(option) === field.value)
  return hit ? optionLabel(hit) : ''
}

/** 项目没有数据源（options 空）：步骤不可批准（Ruling 17 §4）。 */
function missingDatasource(step: V2Step): boolean {
  const field = step.form?.fields?.find((item) => item.name === 'datasource_id')
  if (!field) return false
  return !field.options?.length
}

/** 批准闸门：依赖就绪之外，数据源下拉为空也阻断（理由可见）。 */
function approveBlocked(step: V2Step): boolean {
  return !depsReady(step) || missingDatasource(step)
}

const currentStepKey = computed(() => {
  const steps = task.value?.steps ?? []
  return steps.find((s) => !['completed', 'blocked'].includes(s.status))?.step_key ?? null
})

/* 状态焦点：状态 → 唯一焦点类型；未知状态不猜。 */
const focusKind = computed(() => task.value ? taskFocusKind(task.value.status) : 'unknown')
const progress = computed(() => taskProgress(task.value ?? { steps: [] }))

/** 用户点「处理这一步」后临时覆盖自动焦点；任务/状态变化时回到自动焦点。 */
const focusedStepKeyOverride = ref<string | null>(null)

const focusedStepKey = computed(() => {
  if (!task.value) return null
  // 非当前卡不展开任何步骤，折叠态也不暴露步骤动作。
  if (props.isCurrent === false) return null
  const override = focusedStepKeyOverride.value
  if (override && task.value.steps.some((s) => s.step_key === override)) return override
  return focusStepOf(task.value)?.step_key ?? null
})

/** 计划卡片当前页：按后端 steps 原始顺序分页（序号稳定，不因焦点重排）。 */
const pageIndex = ref(0)
const pagedSteps = computed<V2Step[]>(() => {
  const step = task.value?.steps[pageIndex.value]
  return step ? [step] : []
})

/** 翻页只改展示页，不改焦点；写动作仍只出现在焦点页。 */
function goToStep(index: number): void {
  pageIndex.value = clampPageIndex(index, task.value?.steps.length ?? 0)
}
function prevStep(): void { goToStep(pageIndex.value - 1) }
function nextStep(): void { goToStep(pageIndex.value + 1) }

/** 焦点推进时页码跟随；用户手动翻页后若焦点没变，页码不会被轮询抢回。 */
watch(focusedStepKey, (key) => {
  if (!key) return
  const index = task.value?.steps.findIndex((step) => step.step_key === key) ?? -1
  if (index >= 0) pageIndex.value = index
}, { immediate: true })
/** 计划增删（重排确认）后夹逼页码，避免停在已不存在的页。 */
watch(() => task.value?.steps.length ?? 0, (length) => {
  pageIndex.value = clampPageIndex(pageIndex.value, length)
})

/** 卡头唯一状态图标：图标种类 → 组件；色调与文字语义来自 taskStatus.ts。 */
const STATUS_ICONS: Record<TaskStatusIconKind, Component> = {
  check: CircleCheck,
  warning: WarningFilled,
  close: CircleClose,
  clock: Clock,
  loading: Loading,
  pause: VideoPause,
  edit: EditPen,
  help: QuestionFilled,
}
const taskStatusVisual = computed(() => statusVisual(task.value?.status))
const statusIconComponent = computed(() => STATUS_ICONS[taskStatusVisual.value.icon])

/** 摘要小标题文案：结构化渲染时按 UI 语言输出，不跟随模型原文的块名语言。 */
const summaryLabels = computed<PlanSummaryLabels>(() => ({
  plan: t('aiAssistant.v2DocPlan'),
  steps: t('aiAssistant.v2DocSteps'),
  note: t('aiAssistant.v2DocNote'),
}))

/** 状态条单段的读屏文案：步骤名 + 状态文字（颜色之外的第二重语义）；
 *  焦点段追加「当前焦点」：视觉上只有当前页圆点，焦点语义靠读屏文案补足。 */
function segmentAria(step: V2Step): string {
  const label = t('aiAssistant.v2StatusSegmentAria', {
    title: stepTitle(step),
    status: statusLabel(step.status),
  })
  return step.step_key === focusedStepKey.value
    ? `${label}${t('aiAssistant.v2FocusSegmentSuffix')}`
    : label
}

/** 每个状态都有一句「现在该做什么」；unknown 不显示。 */
const FOCUS_HINT_KEYS: Partial<Record<TaskFocusKind, string>> = {
  clarification: 'aiAssistant.v2FocusClarify',
  approval: 'aiAssistant.v2FocusApproval',
  execution: 'aiAssistant.v2FocusExecution',
  replanning: 'aiAssistant.v2FocusReplanning',
  plan_confirmation: 'aiAssistant.v2FocusPlanConfirmation',
  outline: 'aiAssistant.v2FocusOutline',
  checkpoint: 'aiAssistant.v2FocusCheckpoint',
  paused: 'aiAssistant.v2FocusPaused',
  blocked: 'aiAssistant.v2FocusBlocked',
  failed: 'aiAssistant.v2FocusFailed',
  cancelling: 'aiAssistant.v2FocusCancelling',
  draft: 'aiAssistant.v2FocusDraft',
  done: 'aiAssistant.v2FocusDone',
}
const focusHintKey = computed<string | null>(() => FOCUS_HINT_KEYS[focusKind.value] ?? null)

/** 顺序号按任务原始 steps 取，分页后仍显示真实序号。 */
function stepNumber(step: V2Step): number {
  const index = task.value?.steps.findIndex((item) => item.step_key === step.step_key) ?? -1
  return index + 1
}

/** 非焦点行「处理这一步」：只改焦点，不直接执行任何动作。 */
function focusStep(step: V2Step): void {
  focusedStepKeyOverride.value = step.step_key
}

const progressLabel = computed(() => {
  if (!progress.value.total) return ''
  return `${t('aiAssistant.v2StepProgress')} ${progress.value.done}/${progress.value.total}`
})

/** plan step 的 title 在 plan JSON 里（TaskPlan 契约），V2Step 展开层没有——
 *  从 plan_json 的 steps 数组按 step_key 找，找不到回落 tool_name。 */
function stepTitle(step: V2Step): string {
  return stepTitleOf(step, task.value?.plan)
}

/**
 * 依赖行展示名：与步骤标题同一口径，不能把 make_project 这类内部
 * step_key 直接展示给普通用户。
 */
function dependencyTitles(step: V2Step): string[] {
  return dependencyTitlesOf(step, task.value?.steps ?? [], task.value?.plan)
}

/**
 * 步骤内容预览：planner 在 plan 里写的自然语言摘要，
 * 说清这一步会新增/修改什么（名称、关键可见值），替代原始 input/output
 * JSON——后者会暴露 api_id/status_code 等内部契约。旧任务没有 preview
 * → 回落 rationale（同为自然语言）；两者都没有则不渲染。
 */
function stepPreview(step: V2Step): string {
  const found = planStepsOf(task.value?.plan).find((s) => s.step_id === step.step_key)
  return (found?.preview || found?.rationale || '').trim()
}

/** 步骤错误：优先展示后端持久化的 issue.message；旧任务只有兜底码时
 *  翻译成一句可读提示。机器码只用于内部诊断，绝不当正文展示给用户。 */
function stepErrorVisible(step: V2Step): boolean {
  // 只在这两个状态展示错误：error_detail 是持久化字段，重试成功/重新排队后
  // 即使后端漏清，也不能把上一轮的错误文案继续挂在步骤卡上。
  return step.status === 'failed' || step.status === 'blocked'
}

function stepErrorText(step: V2Step): string {
  if (!stepErrorVisible(step)) return ''
  // 稳定文案带英文半：英文界面显示英文，而不是落库时的中文。
  if (locale.value === 'en' && step.error_message_en) return step.error_message_en
  if (step.error_message) return step.error_message
  if (step.error_code === 'plan_validation_failed') return t('aiAssistant.v2PlanValidationFailed')
  // 权限拒绝有专用提示块（含去设置按钮），不再重复一句泛化失败文案。
  if (step.error_code === 'ai_permission_denied') return ''
  // 没有持久化文案时按状态给可操作提示，不把 ai_xxx 这类机器码漏给用户。
  return t(step.status === 'blocked' ? 'aiAssistant.v2FocusBlocked' : 'aiAssistant.v2FocusFailed')
}

/** 后端只在待对账/带 effect 取消的任务上下发 effects；类型未在 V2Step 声明
 *  （api 客户端不在本任务白名单），读取处集中在本函数，便于契约收敛。 */
function stepEffects(step: V2Step): ReconcileEffect[] {
  return (step as V2Step & { effects?: ReconcileEffect[] }).effects ?? []
}

/** 依赖步骤全部 completed/skipped 才能审批：提前授权会因 $ref 解析不出项目而失败。 */
function depsReady(step: V2Step): boolean {
  return (step.depends_on ?? []).every((key) => {
    const status = task.value?.steps.find((item) => item.step_key === key)?.status
    return status === 'completed' || status === 'skipped'
  })
}

/** 全文覆盖：只对仍标记 body_truncated 的步骤生效，且 revision 必须与任务一致
 *  （重排会换计划，旧缓存不能盖新正文）。 */
function stepBodyOverride(step: V2Step): string | null {
  if (step.input?.body_truncated !== true || !task.value) return null
  const cached = formBodies.value[step.step_key]
  return cached && cached.revision === (task.value.revision ?? 1) ? cached.body : null
}

/** 按需拉取长正文全文：展开只读面板与进入编辑态共用，避免面板展示 2k 前缀
 *  而批准执行的是全文。返回 false 表示拉取失败（错误已由拦截器提示）。 */
async function loadStepBody(step: V2Step): Promise<boolean> {
  if (stepBodyOverride(step) !== null) return true
  const taskId = task.value?.id
  if (step.input?.body_truncated !== true || taskId == null) return true
  // 先钉住发起时的任务与 revision：await 期间轮询/保存/重排可能推进 revision，
  // 晚到的旧正文不能贴上新 revision 的标签（否则会被 stepBodyOverride 当成
  // 当前全文，用于查看/编辑/批准）。被取代的请求按失败处理，调用方不打开面板。
  const revision = task.value?.revision ?? 1
  try {
    const { body } = await getV2StepBody(taskId, step.step_key)
    if (task.value?.id !== taskId || (task.value.revision ?? 1) !== revision) return false
    formBodies.value = {
      ...formBodies.value,
      [step.step_key]: { body, revision },
    }
    return true
  } catch {
    return false
  }
}

/** revision 变化后重拉已展开的长正文：展示层不能从全文静默退回 2k 前缀
 *  却仍允许批准（批准绑定的是服务端全文）。拉取失败就收起面板。 */
async function refetchOpenBody(step: V2Step): Promise<void> {
  const taskId = task.value?.id
  const revision = task.value?.revision ?? 1
  if (taskId == null || step.input?.body_truncated !== true) return
  try {
    const { body } = await getV2StepBody(taskId, step.step_key)
    if (task.value?.id !== taskId || (task.value.revision ?? 1) !== revision) return
    formBodies.value = {
      ...formBodies.value,
      [step.step_key]: { body, revision },
    }
  } catch {
    if (task.value?.id !== taskId || (task.value.revision ?? 1) !== revision) return
    const open = { ...contentOpen.value }
    delete open[step.step_key]
    contentOpen.value = open
  }
}

/** revision 前进后的失效处理：旧全文缓存与按旧基线产生的草稿都不能再落到
 *  新 revision 上；已展开的长正文按新 revision 重拉，失败则收起面板。
 *  独立成函数，避免把 applyTask 里的候选步骤循环与 prefill 提取混在一起。 */
function resetAfterRevision(next: V2Task): void {
  formBodies.value = {}
  const hadDrafts = Object.keys(formDrafts.value).length > 0
  const hadEdits = Object.keys(editMode.value).some((key) => editMode.value[key])
  const hadClarificationDrafts = Object.values(clarificationDrafts.value).some(
    (value) => value !== '' && value !== null && value !== undefined,
  )
  // 澄清问题属于某个 revision 的提案/计划；revision 变了，旧草稿不能
  // 静默带到新问题（同 key 可能含义不同）。
  clarificationDrafts.value = {}
  outlineFeedback.value = ''
  if (hadDrafts || hadEdits || hadClarificationDrafts) {
    formDrafts.value = {}
    editMode.value = {}
    ElMessage.info(t('aiAssistant.v2TaskUpdatedReset'))
  }
  for (const step of next.steps) {
    if (contentOpen.value[step.step_key] && step.input?.body_truncated === true) {
      void refetchOpenBody(step)
    }
  }
}

/** 表单基线值：后端下发的 form.fields[].value；长正文用拉到的全文覆盖。 */
function formValues(step: V2Step): Record<string, unknown> {
  const values: Record<string, unknown> = {}
  for (const field of step.form?.fields ?? []) values[field.name] = field.value ?? ''
  const body = stepBodyOverride(step)
  if (body !== null && 'response_body' in values) values.response_body = body
  return values
}

/** 动作显隐以服务端 allowed_actions 为准：state.py 矩阵是唯一真源，
 *  前端手写第二份状态清单必然与后端漂移，按钮就会点出 400。 */
function canTask(action: string): boolean {
  return (task.value?.allowed_actions ?? []).includes(action)
}

/**
 * 可保存的步骤：待审批、blocked/failed（改完由路由重跑 review 或再点
 * 重试），以及 needs_clarification。删除类/笼统步骤
 * 没有表单，只能驳回后二次对话。任务级还要允许 edit（replanning 等状态
 * 下整份计划已冻结）。
 */
function canEditStep(step: V2Step): boolean {
  return ['awaiting_approval', 'blocked', 'failed', 'needs_clarification'].includes(step.status)
    && Boolean(step.form?.fields?.length)
    && canTask('edit')
}

/** blocked/failed 的主动作是「修改」（修完才能重跑 review），此时编辑按钮
 *  取 primary；其余状态的主操作是「批准/提交答案」，编辑保持次级。 */
function editIsPrimary(step: V2Step): boolean {
  return step.status === 'blocked' || step.status === 'failed'
}

/** 待审批且当前用户可批准：审批主按钮只在这一条判据下出现。 */
function canApproveStep(step: V2Step): boolean {
  return step.status === 'awaiting_approval'
    && Boolean(step.approval_digest)
    && canTask('approve')
}

const cancelDialogOpen = ref(false)
const cancellingMode = ref<'keep' | 'rollback' | null>(null)
const undoingStepKey = ref<string | null>(null)

const rollbackPreview = computed(() => task.value?.rollback_preview ?? null)

const rollbackStepItems = computed(() => {
  const keys = rollbackPreview.value?.undoable_step_keys ?? []
  const steps = task.value?.steps ?? []
  return keys.map((key) => {
    const step = steps.find((s) => s.step_key === key)
    return {
      step_key: key,
      title: step ? stepTitle(step) : key,
    }
  })
})

const rollbackSkippedStepItems = computed(() => {
  const keys = rollbackPreview.value?.non_undoable_step_keys ?? []
  const steps = task.value?.steps ?? []
  return keys.map((key) => {
    const step = steps.find((s) => s.step_key === key)
    return step ? stepTitle(step) : key
  })
})

const rollbackBlockedMessage = computed(() => {
  const reason = rollbackPreview.value?.blocked_reason
  if (!reason) return ''
  if (reason === 'active_effect') return t('aiAssistant.v2CancelDialogBlockedActive')
  return reason === 'missing_snapshot'
    ? t('aiAssistant.v2CancelDialogBlockedSnapshot')
    : t('aiAssistant.v2CancelDialogBlockedScope')
})

const hasRollbackSteps = computed(
  () => rollbackStepItems.value.length > 0 || Boolean(rollbackPreview.value?.blocked_reason),
)

/** 单步 LIFO 撤回：只对后端标明 `can_undo` 且有 `latest_effect_id` 的已完成步骤展示。 */
function canUndoStep(step: V2Step): boolean {
  return step.status === 'completed'
    && step.can_undo === true
    && Boolean(step.latest_effect_id)
    && canTask('undo_effect')
    && !batchApproving.value
    && cancellingMode.value === null
}

/** 动作行是否渲染：驳回、审批或单步撤回。 */
function showStepActions(step: V2Step): boolean {
  // 「查看/收起内容」已移到步骤标题行，动作行只保留驳回、批准与单步撤回。
  // 不能再拿「有字段」当条件，否则补充信息 / 已完成等无动作步骤会
  // 留下一条空的 8px 动作条。
  return canApproveStep(step)
    || canUndoStep(step)
    || (canRejectStep(step) && task.value?.status !== 'needs_clarification')
}

/** 审批门文案与色调：缺数据源/依赖未就绪用更强的提示色。 */
function gateText(step: V2Step): string {
  if (step.status !== 'awaiting_approval' || !step.approval_digest) return ''
  if (!depsReady(step)) return t('aiAssistant.v2ApproveAfterDeps')
  if (missingDatasource(step)) return t('aiAssistant.prefill.noDatasource')
  return t('aiAssistant.v2ApprovalRequired')
}

function gateTone(step: V2Step): string {
  if (!depsReady(step)) return 'is-blocked'
  return missingDatasource(step) ? 'is-danger' : 'is-gate'
}

/** 面板 id 带任务 id：step_key 只在任务内唯一，同一会话多张任务卡会撞 IDREF。 */
function detailId(step: V2Step): string {
  return `tsc-detail-${task.value?.id ?? props.taskId ?? 'card'}-${step.step_key}`
}

/** 说明问题面板 id 同上：跨卡唯一，aria-controls 才解析到本卡面板。 */
function rejectId(step: V2Step): string {
  return `tsc-reject-${task.value?.id ?? props.taskId ?? 'card'}-${step.step_key}`
}

/** 查看入口文案：可编辑步骤明确「查看与修改」，只读步骤只承诺查看。 */
function detailToggleLabel(step: V2Step): string {
  if (contentOpen.value[step.step_key]) return t('aiAssistant.v2CollapseContent')
  return canEditStep(step) ? t('aiAssistant.v2ViewEditContent') : t('aiAssistant.v2ViewContent')
}

/** 驳回入口：任务级 reject 动作 + 步骤级可驳回状态（两端清单对齐）。
 *  笼统步骤（没有表单）也走这里，说明由用户写清后交给二次 AI 对话。 */
function canRejectStep(step: V2Step): boolean {
  return canTask('reject') && REJECTABLE_STEP_STATUSES.includes(step.status)
}

function toggleReject(step: V2Step): void {
  rejectOpen.value = {
    ...rejectOpen.value,
    [step.step_key]: !rejectOpen.value[step.step_key],
  }
}

function rejectFeedback(step: V2Step): string {
  return (rejectDrafts.value[step.step_key] ?? '').trim()
}

/** 驳回只提交说明：具体怎么改由 AI 在完整任务上下文里评估（单步或整份提案）。 */
async function submitReject(step: V2Step): Promise<void> {
  const feedback = rejectFeedback(step)
  if (!task.value || !feedback) return
  try {
    const updated = await rejectV2Step(task.value.id, step.step_key, feedback)
    rejectOpen.value = { ...rejectOpen.value, [step.step_key]: false }
    void applyTask(updated)
    // 立即驱动一次评估，之后由 3s 轮询接管；不要让用户干等第一个间隔。
    void driveReplan()
  } catch { /* API interceptor displays the error */ }
}

/** 删除步骤的影响范围：复用 C7 人工删除卡的计数文案，两条链同一套名词。 */
function impactLine(impact: V2StepImpact): string {
  return impactPartsFromCounts(impact.summary ?? {}, t).join(' · ')
}

interface ProposalStepView extends PlanStepLike {
  step_id: string
  change: 'new' | 'changed' | 'kept'
}

/** 稳定序列化：key 顺序不同不代表计划变了。 */
function stableJson(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(stableJson).join(',')}]`
  if (value && typeof value === 'object') {
    const entries = Object.entries(value as Record<string, unknown>)
      .filter(([, item]) => item !== undefined)
      .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
    return `{${entries.map(([key, item]) => `${JSON.stringify(key)}:${stableJson(item)}`).join(',')}}`
  }
  return JSON.stringify(value) ?? 'null'
}

/** 提案 vs live plan 的逐步变更点：新增 / 调整 / 保留。 */
const proposedSteps = computed<ProposalStepView[]>(() => {
  if (!task.value) return []
  const live = new Map(
    planStepsOf(task.value.plan).map((item) => [item.step_id ?? '', item]),
  )
  return planStepsOf(task.value.proposed_plan).map((item) => {
    const old = live.get(item.step_id ?? '')
    const change: ProposalStepView['change'] = !old
      ? 'new'
      : stableJson([old.tool, old.input, old.depends_on])
          !== stableJson([item.tool, item.input, item.depends_on])
        ? 'changed'
        : 'kept'
    return { ...item, step_id: item.step_id ?? '', change }
  })
})

const proposedSummary = computed(() => {
  const summary = (task.value?.proposed_plan as { summary?: unknown } | null | undefined)?.summary
  return typeof summary === 'string' ? summary : ''
})

/** 提案新增的补偿步骤数：这些步骤会修改/删除已落地内容，必须明示。 */
const proposalCompensationCount = computed(() =>
  proposedSteps.value.filter(
    (item) => item.change === 'new' && COMPENSATING_TOOLS.includes(item.tool ?? ''),
  ).length,
)

/** 提案里的删除步骤：其影响范围要等执行前重新计算并再次确认。 */
const proposalDeleteCount = computed(() =>
  proposedSteps.value.filter(
    (item) => item.change === 'new' && ['project.delete', 'api.delete'].includes(item.tool ?? ''),
  ).length,
)

function proposalChangeLabel(change: ProposalStepView['change']): string {
  const suffix = change === 'new' ? 'New' : change === 'changed' ? 'Changed' : 'Kept'
  return t(`aiAssistant.v2ReplanChange${suffix}`)
}

/** 确认整份提案：revision 是 If-Match，服务端据此拒绝过期提案。 */
async function confirmReplan(): Promise<void> {
  const current = task.value
  if (!current) return
  await replanConfirmGate.run(async () => {
    try {
      void applyTask(await confirmV2Replan(current.id, current.revision ?? 1))
    } catch { /* API interceptor displays the error */ }
  })
}

/* 保留原计划：放弃提案，避免覆盖用户没看过的编排。 */
async function rejectReplan(): Promise<void> {
  const current = task.value
  if (!current) return
  await replanRejectGate.run(async () => {
    try {
      void applyTask(await rejectV2Replan(current.id))
    } catch { /* API interceptor displays the error */ }
  })
}

/** 展开/收起只读面板：查看不进入编辑态，但长正文要先拉全文再展开，
 *  否则面板标题说「将执行的字段」、展示的却是 2k 前缀。 */
async function toggleDetail(step: V2Step): Promise<void> {
  const open = !contentOpen.value[step.step_key]
  if (open && !(await loadStepBody(step))) return
  contentOpen.value = { ...contentOpen.value, [step.step_key]: open }
}

/** 进入编辑态前确保草稿就绪：全文基线由 loadStepBody 统一拉取并覆盖
 *  response_body，避免用户编辑时用截断值覆盖 step.body_text。 */
async function ensureStepDraft(step: V2Step): Promise<boolean> {
  if (formDrafts.value[step.step_key]) return true
  if (!(await loadStepBody(step))) return false
  formDrafts.value = { ...formDrafts.value, [step.step_key]: formValues(step) }
  return true
}

async function startEdit(step: V2Step): Promise<void> {
  if (!(await ensureStepDraft(step))) return
  editMode.value = { ...editMode.value, [step.step_key]: true }
}

/** 取消编辑：丢弃未保存草稿，回到只读（面板保持展开）。 */
function cancelEdit(step: V2Step): void {
  forgetStepDraft(step.step_key)
}

/** 表单基线：formValues 已把拉到的全文覆盖进 response_body。 */
function stepBase(step: V2Step): Record<string, unknown> {
  return formValues(step)
}

function stepDraft(step: V2Step): Record<string, unknown> {
  return formDrafts.value[step.step_key] ?? stepBase(step)
}

function setStepDraft(stepKey: string, value: Record<string, unknown>): void {
  formDrafts.value = { ...formDrafts.value, [stepKey]: value }
}

/** 用户改过字段 → preview 仍是 AI 原描述，必须标注，别让人以为是新值。 */
function isStepModified(step: V2Step): boolean {
  const draft = formDrafts.value[step.step_key]
  if (!draft) return false
  const base = stepBase(step)
  return Object.keys(base).some(
    (name) => isStepFieldChanged(base[name], draft[name]),
  )
}

/** 只提交改过的字段：partial merge 既避免整份覆盖，也避免把 plan_json
 *  里 2k 的正文摘要当成完整正文存回去。 */
function dirtyStepPatch(step: V2Step): Record<string, unknown> {
  const base = stepBase(step)
  const draft = formDrafts.value[step.step_key] ?? base
  const patch: Record<string, unknown> = {}
  for (const name of Object.keys(base)) {
    if (isStepFieldChanged(base[name], draft[name])) patch[name] = draft[name]
  }
  return patch
}

/** blocked/failed 的修改没有「批准」入口，必须能单独保存（保存后路由重跑 review）。 */
function canSaveStep(step: V2Step): boolean {
  return canEditStep(step) && ['blocked', 'failed', 'needs_clarification'].includes(step.status)
}

function hasStepChanges(step: V2Step): boolean {
  return Object.keys(dirtyStepPatch(step)).length > 0
}

/** 只清草稿，不动展开态与全文缓存：轮询把步骤推出可编辑状态时用。
 *  全文缓存按 revision 失效，取消编辑后再次查看不必重复拉取。 */
function clearStepDraft(stepKey: string): void {
  const drafts = { ...formDrafts.value }
  delete drafts[stepKey]
  formDrafts.value = drafts
}

function forgetStepDraft(stepKey: string): void {
  clearStepDraft(stepKey)
  editMode.value = { ...editMode.value, [stepKey]: false }
}

async function saveStep(step: V2Step): Promise<void> {
  if (!task.value) return
  const patch = dirtyStepPatch(step)
  if (!Object.keys(patch).length) {
    forgetStepDraft(step.step_key)
    return
  }
  try {
    const updated = await patchV2StepInput(
      task.value.id, step.step_key, patch, task.value.revision ?? 1,
    )
    forgetStepDraft(step.step_key)
    void applyTask(updated)
    ElMessage.success(t('aiAssistant.v2StepSaved'))
  } catch { /* API interceptor displays the error */ }
}

const canSubmitClarifications = computed(() =>
  canSubmitClarificationDrafts(
    task.value?.clarifications ?? [], clarificationDrafts.value,
  ),
)

/** 三个提交 action 的在途门：按 action 粒度各一把，不锁整卡。
 *  双击/回车连发只执行第一次；失败与成功都在 finally 复位；切任务 clear。 */
const clarificationSubmitGate = createActionPendingGate()
const replanConfirmGate = createActionPendingGate()
const replanRejectGate = createActionPendingGate()
const clarificationSubmitting = clarificationSubmitGate.pending
const replanConfirmSubmitting = replanConfirmGate.pending
const replanRejectSubmitting = replanRejectGate.pending

const checkpointContinueSubmitting = ref(false)
const checkpointSkipSubmitting = ref(false)
const outlineFeedback = ref('')
const checkpointNote = ref('')

const activeCheckpointStep = computed<V2Step | null>(() =>
  task.value?.steps.find(
    (s) => s.tool_name === 'workflow.manual_checkpoint' && s.status === 'waiting_manual',
  ) ?? null,
)

const activeCheckpointInfo = computed(() => {
  const step = activeCheckpointStep.value
  if (!step) return null
  const out = (step.output ?? {}) as Record<string, unknown>
  const inp = (step.input ?? {}) as Record<string, unknown>
  const pid = typeof out.project_id === 'string' && out.project_id
    ? out.project_id
    : (typeof task.value?.project_id === 'string' && task.value.project_id ? task.value.project_id : null)
  return {
    stepKey: step.step_key,
    title: String(out.title ?? inp.title ?? ''),
    instruction: String(out.instruction ?? inp.instruction ?? ''),
    actionKind: String(out.action_kind ?? inp.action_kind ?? 'other'),
    projectId: pid,
    skippable: out.skippable !== false && inp.skippable !== false,
  }
})

function checkpointNavLabel(actionKind: string): string {
  if (actionKind === 'configure_datasource') return t('aiAssistant.v2CheckpointOpenBank')
  if (actionKind === 'upload_asset') return t('aiAssistant.v2CheckpointOpenAssets')
  return t('aiAssistant.v2CheckpointOpenProject')
}

function openCheckpointTarget(projectId: string, actionKind: string): void {
  emit('checkpoint-nav', projectId, actionKind)
}

/* 大纲/检查点异步动作单调序号：快切 A→B→A 时拒绝旧响应回写新态。 */
let orchestratorActionSeq = 0

function confirmOutline(): void {
  const current = task.value
  if (!current || props.outlineBusy) return
  emit('outline-confirm', {
    taskId: current.id,
    revision: current.revision ?? 1,
    feedback: outlineFeedback.value.trim() || undefined,
  })
}

function reviseOutline(): void {
  const current = task.value
  const feedback = outlineFeedback.value.trim()
  if (!current || !feedback || props.outlineBusy) return
  emit('outline-revise', {
    taskId: current.id,
    revision: current.revision ?? 1,
    feedback,
  })
}

async function continueCheckpoint(): Promise<void> {
  const current = task.value
  const cp = activeCheckpointInfo.value
  if (!current || !cp || checkpointContinueSubmitting.value) return
  const taskId = current.id
  const actionSeq = ++orchestratorActionSeq
  checkpointContinueSubmitting.value = true
  try {
    const next = await continueV2Checkpoint(taskId, cp.stepKey, {
      revision: current.revision ?? 1,
      note: checkpointNote.value.trim() || undefined,
      locale: locale.value,
    })
    if (actionSeq !== orchestratorActionSeq || task.value?.id !== taskId) return
    checkpointNote.value = ''
    applyTask(next)
    ElMessage.success(t('aiAssistant.v2CheckpointContinued'))
  } catch { /* API interceptor displays the error */ }
  finally {
    if (actionSeq === orchestratorActionSeq && task.value?.id === taskId) {
      checkpointContinueSubmitting.value = false
    }
  }
}

async function skipCheckpoint(): Promise<void> {
  const current = task.value
  const cp = activeCheckpointInfo.value
  if (!current || !cp || checkpointSkipSubmitting.value) return
  const taskId = current.id
  const actionSeq = ++orchestratorActionSeq
  checkpointSkipSubmitting.value = true
  try {
    const next = await skipV2Checkpoint(taskId, cp.stepKey, {
      revision: current.revision ?? 1,
      locale: locale.value,
    })
    if (actionSeq !== orchestratorActionSeq || task.value?.id !== taskId) return
    checkpointNote.value = ''
    applyTask(next)
    ElMessage.success(t('aiAssistant.v2CheckpointSkipped'))
  } catch { /* API interceptor displays the error */ }
  finally {
    if (actionSeq === orchestratorActionSeq && task.value?.id === taskId) {
      checkpointSkipSubmitting.value = false
    }
  }
}

/**
 * 补充信息区的独立驳回：默认收起，展开时默认选中第一个可驳回步骤。
 * 与「提交答案」是两条 API、两个提交 handler、两套校验，不共用状态。
 */
const clarifyRejectOpen = ref(false)
const clarifyRejectStepKey = ref<string | null>(null)
const clarifyRejectDraft = ref('')
/** 可驳回步骤唯一真源：allowed_actions.reject + REJECTABLE_STEP_STATUSES。 */
const rejectable = computed(() => (task.value ? rejectableSteps(task.value) : []))
const clarifyRejectStep = computed(() =>
  rejectable.value.find((step) => step.step_key === clarifyRejectStepKey.value) ?? null,
)

function toggleClarifyReject(): void {
  const opening = !clarifyRejectOpen.value
  const next = nextClarifyRejectTarget(
    opening,
    clarifyRejectStepKey.value,
    clarifyRejectDraft.value,
    rejectable.value.map((step) => step.step_key),
  )
  clarifyRejectOpen.value = opening
  clarifyRejectStepKey.value = next.stepKey
  clarifyRejectDraft.value = next.draft
}

function resetClarifyReject(): void {
  clarifyRejectOpen.value = false
  clarifyRejectStepKey.value = null
  clarifyRejectDraft.value = ''
}

/** 独立提交：只调 rejectV2Step(step_key, feedback)，成功后用服务端快照覆盖本地。
 *  submitting 同时挡住重复点击/回车：第二次请求会 400 并弹失败 toast。 */
const clarifyRejectSubmitting = ref(false)
async function submitClarificationReject(): Promise<void> {
  if (clarifyRejectSubmitting.value) return
  if (!task.value || !clarifyRejectStepKey.value || !clarifyRejectDraft.value.trim()) return
  clarifyRejectSubmitting.value = true
  try {
    const updated = await rejectV2Step(
      task.value.id, clarifyRejectStepKey.value, clarifyRejectDraft.value.trim(),
    )
    await applyTask(updated)
    ElMessage.success(t('aiAssistant.v2ClarifyRejectSubmitted'))
    resetClarifyReject()
  } catch { /* API interceptor displays the error */ } finally {
    clarifyRejectSubmitting.value = false
  }
}

async function refresh(): Promise<void> {
  if (props.taskId == null || unmounted) return
  if (refreshInFlightFor === props.taskId) return
  const sequence = ++refreshSequence
  refreshInFlightFor = props.taskId
  loadFailed.value = false
  try {
    const next = await getV2Task(props.taskId, { silent: true })
    if (sequence !== refreshSequence) return
    if (unmounted) return
    void applyTask(next)
  } catch {
    // 序号已变说明有更新的动作/请求接管，旧失败不再污染 UI；静默请求只在卡内显示。
    if (!unmounted && sequence === refreshSequence) loadFailed.value = true
  } finally {
    if (refreshInFlightFor === props.taskId) refreshInFlightFor = null
  }
}

/** 无快照卡首次 GET 失败后的显式重试；refresh 自带按 taskId 在途去重。 */
function retryLoad(): void {
  loadFailed.value = false
  void refresh()
}

async function applyTask(next: V2Task): Promise<void> {
  if (unmounted || (props.taskId != null && next.id !== props.taskId)) return
  // 先算出「本次新完成了什么」再覆盖状态：approve / continue / 3s 轮询都走
  // 这一条路径，成功反馈与刷新信号只在这里发，避免三个调用点各写一份。
  // prev=null（历史任务恢复）不产生转换：已完成的旧任务不该再弹成功。
  const diff = diffTaskProgress(task.value, next)
  // 动作响应（approve / continue / 暂停 / 重试）直接进这里，而 3s 轮询可能
  // 还在飞：作废旧序号，否则旧快照晚到会用「上一状态」覆盖刚拿到的推进，
  // 下一次轮询又把这批转换算一遍 → 重复成功/失败提示与重复广播。
  refreshSequence += 1
  // 任务 id 变化（含首渲 null→id）才清旧草稿；同一任务的 3s 活跃轮询
  // 反复走这里，无条件赋值会把用户正在编辑的表单草稿静默清掉。
  const previousTask = task.value
  const sameTask = previousTask != null && previousTask.id === next.id
  const revisionChanged = sameTask
    && (next.revision ?? 1) !== (previousTask.revision ?? 1)
  if (!sameTask) {
    formBodies.value = {}
    formDrafts.value = {}
    contentOpen.value = {}
    editMode.value = {}
    clarificationDrafts.value = {}
  }
  task.value = next
  // 失败信号来自 DTO；replan_busy 的 400 没有 DTO 信号，靠 current 保留。
  replanFailed.value = nextReplanFailed(next, replanFailed.value)
  // 修订前进：旧全文与按旧基线产生的草稿都不能再落到新 revision 上。
  if (revisionChanged) resetAfterRevision(next)
  loadFailed.value = false
  // 步骤已经执行完（或离开可编辑状态）后退出编辑态并丢弃未保存草稿；
  // 只读面板保持展开，用户仍能查看这一步实际提交了什么。
  // 必须放在 task.value = next 之后——canEditStep 读的是最新任务状态。
  const exitedEditKeys = next.steps
    .filter((step) => editMode.value[step.step_key] && !canEditStep(step))
    .map((step) => step.step_key)
  if (exitedEditKeys.length) {
    const editing = { ...editMode.value }
    for (const key of exitedEditKeys) {
      editing[key] = false
      clearStepDraft(key)
    }
    editMode.value = editing
  }
  // prefill 代填消费：对本次新完成（或用户显式重试）
  // 且带 output.prefill 的步骤，未消费过才 bridge.apply('fill')。只有 ok === true
  // 才 mark consumed（T9 P1-A：pending/失败/取消不得记成功）；cancelled 是用户
  // 终态，不是失败。历史恢复的已完成任务不进入候选，不会静默重放。
  for (const step of diff.newlyCompletedStepKeys.length ? next.steps : Object.keys(retryPrefillKeys.value).map((key) => next.steps.find((item) => item.step_key === key))) {
    if (!step || !diff.newlyCompletedStepKeys.includes(step.step_key)
      && !retryPrefillKeys.value[step.step_key]) continue
    const prefill = stepPrefill(step)
    if (!prefill) continue
    const prefillKind = typeof prefill.kind === 'string' ? prefill.kind : ''
    const payload = toApplyPayload(prefill)
    if (!payload || prefillKind !== 'bank_op' || isPrefillConsumed(next.id, step.step_key)) continue
    // fix 轮询/动作响应/用户重试共享同一在飞键，同一步
    // 不得并发 apply（第二次会被弹窗的 consumedDraftKey 拒后回写假失败）。
    const inflightKey = `${next.id}:${step.step_key}`
    if (prefillInFlight.has(inflightKey)) continue
    prefillInFlight.add(inflightKey)
    try {
      // 先置 pending 再 await：轮询/用户操作不会让卡片停在「无状态」一帧。
      prefillPending.value = { ...prefillPending.value, [step.step_key]: 'applying' }
      let result: { ok: boolean; reason?: string } = { ok: false, reason: 'apply_failed' }
      try {
        result = await pageBridge.apply(prefillKind as 'bank_op', 'fill', payload)
      } catch {
        result = { ok: false, reason: 'apply_failed' }
      }
      // 一次性重试标记用完即清：不管成功/失败，下一次 3s 轮询都不再重放。
      const retries = { ...retryPrefillKeys.value }
      delete retries[step.step_key]
      retryPrefillKeys.value = retries
      if (result.ok === true) {
        markPrefillConsumed(next.id, step.step_key)
        const pending = { ...prefillPending.value }
        delete pending[step.step_key]
        prefillPending.value = pending
      } else if (!isPrefillConsumed(next.id, step.step_key)) {
        // 另一路已成功消费时不得用本路失败覆盖成功回执（P2-2b）。
        prefillPending.value = { ...prefillPending.value, [step.step_key]: result.reason ?? 'apply_failed' }
      }
    } finally {
      prefillInFlight.delete(inflightKey)
    }
  }
  // 回写 dock 的 taskCards 缓存：卡片重新挂载时 initialTask 不会退回旧快照。
  emit('task-updated', next)
  for (const question of next.clarifications ?? []) {
    // 控件类型决定空值形态：文本框要 ''，下拉/数字/开关用 null（不存在
    // number 上调用 .trim() 的路径，也不把 null 当成用户填过的 0）。
    const empty: ClarificationDraft =
      question.control && question.control !== 'text' ? null : ''
    clarificationDrafts.value[question.key] ??= empty
  }
  // Ruling 19：成功反馈只认「可见完成」（剔除 prefill 步骤）；计数走 helper
  // 单一真源，组件不手写 newlyCompletedStepKeys.length。
  const visibleKeys = visibleCompletedStepKeys(diff, next.steps)
  // fix 整体完成可能没有任何「新完成」步骤（末步上一轮已完成），
  // 不能只看 visibleKeys；判定与广播同走 shouldNotifyTaskProgress 单一真源。
  if (diff.enteredCompleted && shouldNotifyTaskProgress(diff, next.steps)) {
    ElMessage.success(t('aiAssistant.v2TaskCompleted'))
  } else if (visibleKeys.length > 0) {
    ElMessage.success(
      t('aiAssistant.v2StepCompleted', { n: visibleKeys.length }),
    )
  }
  if (diff.enteredFailed) ElMessage.error(t('aiAssistant.v2TaskFailed'))
  if (shouldNotifyTaskProgress(diff, next.steps)) {
    // 可见完成步骤里带落库资源的逐条广播（数据银行据此刷新/高亮/
    // 定位新操作）；其余可见步骤（或「只失败、无可见完成」）补一条旧形态事件，
    // 让目录树等旧消费者保持原行为。prefill 步骤不在 visibleKeys 里，因此
    // 绝不在上面的 prefill 消费循环里广播。
    const appliedProjectId = next.project_id ?? null
    const visibleSteps = visibleKeys
      .map((key) => next.steps.find((step) => step.step_key === key))
      .filter((step): step is V2Step => step != null)
    const appliedDetails = visibleSteps
      // 银行操作 + 响应模板共用同一派生入口：后者带 example_id/api_id，
      // 当前接口详情页据此重拉/追加模板。
      .map((step) => appliedDetailForStep(step, appliedProjectId))
      .filter((detail): detail is NonNullable<typeof detail> => detail != null)
    if (visibleSteps.length > appliedDetails.length
      || (visibleSteps.length === 0 && diff.enteredFailed)) {
      // 旧形态：不携带资源字段，旧消费者按原语义处理。
      appliedDetails.push({
        capability: 'v2_task',
        project_id: next.project_id ?? null,
        example_id: null,
      })
    }
    if (diff.revertedStepKeys?.length) {
      appliedDetails.push(...revertedDetailsForSteps(previousTask?.steps, diff.revertedStepKeys, appliedProjectId ?? previousTask?.project_id ?? null))
    }
    // 单一广播调用点（旧守卫钉死「恰一次」）：运行时按可见步骤逐条发。
    for (const detail of appliedDetails) emitAssistantApplied(detail)
  }
  if (!unmounted) syncPolling()
}

/** prefill 待填入的文案：cancelled 是用户终态（不算失败），其余按「目标弹窗
 *  不可用」处理（Ruling 22/24）。 */
function prefillPendingLabel(step: V2Step): string {
  const reason = prefillPending.value[step.step_key]
  if (!reason) return ''
  return reason === 'cancelled'
    ? t('aiAssistant.prefill.cancelled')
    : t('aiAssistant.prefill.pending')
}

/**
 * 「打开并填入 / 重试」：
 * 弹窗还开着就直接重试填入；弹窗已关则走 openBankOpSettings 的 handoff
 * 打开目标弹窗并携带整单 fields（打开即代填），绝不先清状态再 GET 重跑。
 * Ruling 17 §3 的「不导航」已被本修复作废——手册 §23.12 承诺点击必须能恢复。
 */
async function retryPrefill(step: V2Step): Promise<void> {
  if (!task.value) return
  const prefill = stepPrefill(step)
  const payload = prefill ? toApplyPayload(prefill) : null
  const key = `${task.value.id}:${step.step_key}`
  if (!payload || typeof payload.project_id !== 'string' || !payload.project_id) return
  if (prefillInFlight.has(key)) return
  prefillInFlight.add(key)
  try {
    // 显式重试先清旧回执（保留既有「重试清消费标记」语义）；正常路径
    // pending 与 consumed 互斥，属防御性清理。
    resetPrefillConsumed(task.value.id, step.step_key)
    // 1) 弹窗已开：直接重试填入（不导航）。
    let result: { ok: boolean; reason?: string } = { ok: false, reason: 'apply_failed' }
    try {
      result = await pageBridge.apply('bank_op', 'fill', payload)
    } catch { /* 保持失败 */ }
    if (result.ok === true) {
      markPrefillConsumed(task.value.id, step.step_key)
      const pending = { ...prefillPending.value }
      delete pending[step.step_key]
      prefillPending.value = pending
      return
    }
    // 弹窗已开/载荷问题（cancelled、prefill_failed、readonly 等）不得走
    // handoff：抽屉 openOpDialog 会关闭再重开目标弹窗，丢弃未保存编辑并再次
    // 确认。仅「目标弹窗不可用/不匹配」三类才允许 handoff。
    if (!shouldHandoffPrefillFailure(result.reason)) {
      prefillPending.value = { ...prefillPending.value, [step.step_key]: result.reason ?? 'apply_failed' }
      return
    }
    // 2) 弹窗不可用：handoff 打开目标弹窗并携带整单 fields（打开即代填）。
    //    不设 retry key、不再 getV2Task/applyTask：避免与弹窗消费并发二次 apply。
    //    导航成功之前绝不清 pending：失败/抛异常时必须保留「打开并填入」入口。
    try {
      await pageBridge.openBankOpSettings({
        ...payload,
        project_id: payload.project_id,
        sql: payload.sql ?? '',
        suggestions: [],
        fields: payload.fields,
      })
    } catch {
      ElMessage.error(t('aiAssistant.handoffNavigationFailed'))
      useAssistantHandoffStore().clearBankOpDraft()
      return
    }
    const outcome = consumeNavigationResult()
    if (navigationNeedsRecovery(outcome, payload.project_id)) {
      ElMessage.error(t('aiAssistant.handoffNavigationFailed'))
      useAssistantHandoffStore().clearBankOpDraft()
      return
    }
    const pending = { ...prefillPending.value }
    delete pending[step.step_key]
    prefillPending.value = pending
  } finally {
    prefillInFlight.delete(key)
  }
}

/** 复制 SQL 全文（折叠不影响复制内容）；失败降级提示，不静默吞。 */
async function copyStepSql(step: V2Step): Promise<void> {
  const sql = stepSqlText(step)
  if (!sql) return
  try {
    await copyToClipboard(sql)
    prefillCopyState.value = { ...prefillCopyState.value, [step.step_key]: 'copied' }
  } catch {
    prefillCopyState.value = { ...prefillCopyState.value, [step.step_key]: 'failed' }
  }
  window.setTimeout(() => {
    const next = { ...prefillCopyState.value }
    delete next[step.step_key]
    prefillCopyState.value = next
  }, 2000)
}

/** 轮询一跳：replanning 是「客户端驱动的异步评估」，必须推进 /replan/run；
 *  其它活跃状态只需读取任务。 */
async function pollTick(): Promise<void> {
  if (document.hidden || batchApproving.value) return
  const current = task.value
  if (!current) return
  const action = replanPollAction(current.status, replanFailed.value)
  if (action === 'idle') return
  if (action === 'refresh') {
    // 失败后只读轮询：GET 不会调模型；再次 POST 只由用户显式「重试」触发。
    await refresh()
    return
  }
  if (!shouldAutoDriveReplan(current, replanFailed.value)) return
  await driveReplan()
}

/** explicit=true 只给卡内「重试」按钮：保留非静默错误反馈；自动轮询静默。 */
async function driveReplan(explicit = false): Promise<void> {
  if (replanInFlight) return
  if (unmounted) return
  const current = task.value
  if (!current || current.status !== 'replanning') return
  if (!explicit && !shouldAutoDriveReplan(current, replanFailed.value)) return
  replanInFlight = true
  const sequence = ++refreshSequence
  try {
    const next = await runV2Replan(current.id, { silent: !explicit })
    if (sequence === refreshSequence) {
      // 200 不代表成功：服务端会把 provider/parse 失败连同稳定 replan_error
      // 下发；必须据此停自动推进，而不是把 replanning 当作可继续轮询。
      replanFailed.value = Boolean(next.replan_error)
      void applyTask(next)
    }
  } catch {
    if (sequence === refreshSequence) {
      replanFailed.value = true
      syncPolling()
      // POST 可能已落库但响应丢失（或另一标签页已推进状态）：回读一次，
      // 若服务端已进入 needs_clarification/终态，卡片必须跟着离开 replanning，
      // 不能永久停在“重试只会 400”的状态。
      await refresh()
    }
  } finally {
    replanInFlight = false
  }
}

async function retryReplan(): Promise<void> {
  replanFailed.value = false
  syncPolling()
  await driveReplan(true)
}

function syncPolling(): void {
  if (unmounted) {
    if (timer !== undefined) {
      clearInterval(timer)
      timer = undefined
    }
    return
  }
  const active = shouldSyncPolling({
    hasTask: task.value != null,
    isCurrent: props.isCurrent !== false,
    pollEnabled: props.pollEnabled !== false && !props.outlineBusy,
    status: task.value?.status ?? '',
    activeStatuses: ACTIVE_TASK_STATUSES,
  })
  if (active && timer === undefined) {
    timer = setInterval(() => { void pollTick() }, 3000)
  } else if (!active && timer !== undefined) {
    clearInterval(timer)
    timer = undefined
  }
}

async function submitClarifications() {
  const current = task.value
  if (!canSubmitClarifications.value || !current) return
  await clarificationSubmitGate.run(async () => {
    const answers = buildClarificationAnswers(
      current.clarifications ?? [], clarificationDrafts.value,
    )
    try {
      const updated = await answerV2Clarifications(
        current.id, answers, current.revision,
      )
      void applyTask(updated)
      ElMessage.success(t('aiAssistant.v2AnswersSaved'))
    } catch {
      // API interceptor displays the error. 旧 revision / 并发回答失败后，
      // 重新拉当前问题，别让用户继续在旧快照上提交。
      await refresh()
    }
  })
}

const approveMode = ref<TaskActionMode>('single')
const rejectMode = ref<TaskActionMode>('single')
const batchApproving = ref(false)
let batchStopped = false

const showBatchSwitch = computed(() => hasMultiStepBatchToggle(task.value))

function onApproveModeChange(cmd: string) {
  if (cmd === 'single' || cmd === 'all') approveMode.value = cmd
}

function onRejectModeChange(cmd: string) {
  if (cmd === 'single' || cmd === 'all') rejectMode.value = cmd
}

async function approve(step: V2Step, fromBatch = false, pinnedTaskId?: string): Promise<V2Task | null> {
  if (unmounted || !step.approval_digest || !task.value) return null
  if (!fromBatch && (batchApproving.value || approvingStepKey.value !== null)) return null
  const activeTaskId = pinnedTaskId ?? task.value.id
  if (task.value.id !== activeTaskId) return null
  const patch = dirtyStepPatch(step)
  const hasPatch = Object.keys(patch).length > 0
  const actionSeq = fromBatch ? approveActionSeq : ++approveActionSeq
  if (!fromBatch) approvingStepKey.value = step.step_key
  try {
    // per_action 步骤（删除/资产删除等）没有会话级预授权：grant 路由对它们
    // 明确返回 400，必须先跳过 grant 直接批准。
    if (step.grant_mode !== 'per_action') {
      await grantV2Step(activeTaskId, step.step_key)
    }
    if (unmounted || task.value?.id !== activeTaskId) return null
    const updated = await approveV2Step(
      activeTaskId, step.step_key, step.approval_digest,
      hasPatch ? { input: patch, revision: task.value.revision ?? 1 } : undefined,
    )
    if (unmounted || task.value?.id !== activeTaskId) return null
    if (hasPatch) forgetStepDraft(step.step_key)
    void applyTask(updated)
    const queued = (await refreshTask()) ?? updated
    if (unmounted || task.value?.id !== activeTaskId) return null
    if (queued && queued.id === activeTaskId) {
      const afterContinue = await continueTask(queued)
      if (unmounted || task.value?.id !== activeTaskId) return null
      const latest = await refreshTask()
      if (unmounted || task.value?.id !== activeTaskId) return null
      return latest ?? afterContinue ?? queued
    }
    await refresh()
    return !unmounted && task.value?.id === activeTaskId ? task.value : null
  } catch {
    /* API interceptor displays the error */
    return null
  } finally {
    if (!fromBatch && actionSeq === approveActionSeq && approvingStepKey.value === step.step_key) {
      approvingStepKey.value = null
    }
  }
}

/** 批量批准：顺序审批所有就绪的非删除步骤；遇到不可逆删除步骤立即暂停等待逐项确认。 */
async function approveAll(initialStep: V2Step) {
  if (unmounted || !initialStep.approval_digest || !task.value || batchApproving.value) return
  if (isHighRiskDeleteStep(initialStep)) {
    ElMessage.warning(t('aiAssistant.v2BatchPausedAtDelete'))
    return
  }
  const pinnedTaskId = task.value.id
  const batchSeq = ++batchApproveSeq
  batchApproving.value = true
  batchStopped = false
  try {
    let current: V2Step | null = initialStep
    const maxSteps = Math.min(Math.max(task.value.steps.length, 1), 100)
    for (let i = 0; i < maxSteps && current && !batchStopped && !unmounted; i += 1) {
      if (unmounted || batchSeq !== batchApproveSeq || task.value?.id !== pinnedTaskId) break
      const latest = await approve(current, true, pinnedTaskId)
      if (unmounted || batchSeq !== batchApproveSeq || batchStopped || !latest || latest.id !== pinnedTaskId || latest.status !== 'awaiting_approval') break
      const next = nextBatchApprovableStep(latest, approveBlocked)
      if (next.kind === 'paused_delete') {
        focusStep(next.step)
        const pauseIdx = latest.steps.findIndex((item) => item.step_key === next.step.step_key)
        if (pauseIdx >= 0) pageIndex.value = pauseIdx
        ElMessage.warning(t('aiAssistant.v2BatchPausedAtDelete'))
        break
      }
      if (next.kind === 'done') break
      current = next.step
    }
  } finally {
    if (batchSeq === batchApproveSeq) batchApproving.value = false
  }
}

async function refreshTask(): Promise<V2Task | null> {
  if (task.value == null || unmounted) return null
  // 与 refresh() 共用同一序号：approve 链里的 GET 也可能晚到，
  // 旧响应不能覆盖已经落地的新状态（否则终态会重复提示/广播）。
  const targetId = task.value.id
  const sequence = ++refreshSequence
  try {
    const next = await getV2Task(task.value.id, { silent: true })
    if (sequence !== refreshSequence) return null
    if (unmounted || task.value?.id !== targetId) return null
    void applyTask(next)
    return next
  } catch { return null }
}

async function continueTask(from?: V2Task): Promise<V2Task | null> {
  if (unmounted || continuingTask.value) return null
  const start = from ?? task.value
  if (!start || (task.value != null && task.value.id !== start.id)) return null
  const runSeq = ++continueRunSeq
  continuingTask.value = true
  try {
    // The API intentionally executes one step per request. Advance the ready
    // dependency chain here, stopping at any human gate or terminal state.
    let current = start
    for (let count = 0; count < 100; count += 1) {
      if (unmounted || runSeq !== continueRunSeq || (task.value != null && task.value.id !== start.id)) break
      if (!['queued', 'running'].includes(current.status)) break
      current = await runV2TaskStep(start.id)
      if (unmounted || runSeq !== continueRunSeq || (task.value != null && task.value.id !== start.id)) break
      void applyTask(current)
      if (current.status === 'awaiting_approval' || current.status === 'needs_clarification'
        || current.status === 'blocked' || current.status === 'paused'
        || ['completed', 'failed', 'cancelled', 'cancelling'].includes(current.status)) break
    }
    return current
  } catch {
    /* API interceptor */
    return null
  } finally {
    if (runSeq === continueRunSeq) continuingTask.value = false
  }
}

async function pause() { if (task.value) { try { void applyTask(await pauseV2Task(task.value.id)) } catch { /* API interceptor */ } } }
async function resume() { if (task.value) { try { void applyTask(await resumeV2Task(task.value.id)) } catch { /* API interceptor */ } } }
async function retry(step: V2Step) { if (task.value) { try { void applyTask(await retryV2Step(task.value.id, step.step_key)) } catch { /* API interceptor */ } } }
async function undoStep(step: V2Step): Promise<void> {
  if (!task.value || !step.latest_effect_id || undoingStepKey.value !== null) return
  const targetTaskId = task.value.id
  undoingStepKey.value = step.step_key
  try {
    const updated = await undoV2Effect(targetTaskId, step.latest_effect_id)
    if (unmounted || task.value?.id !== targetTaskId) return
    focusedStepKeyOverride.value = null
    await applyTask(updated)
    ElMessage.success(t('aiAssistant.v2StepUndone'))
  } catch { /* API interceptor displays the error */ } finally {
    if (task.value?.id === targetTaskId) undoingStepKey.value = null
  }
}

async function cancel(): Promise<void> {
  if (!task.value) return
  if (!hasRollbackSteps.value) {
    await executeCancel(false, false)
    return
  }
  cancelDialogOpen.value = true
}

async function executeCancel(rollback: boolean, fromDialog: boolean): Promise<void> {
  if (!task.value || cancellingMode.value !== null) return
  const targetTaskId = task.value.id
  batchStopped = true
  continueRunSeq += 1
  cancellingMode.value = rollback ? 'rollback' : 'keep'
  try {
    const updated = await cancelV2Task(targetTaskId, rollback ? { rollback: true } : undefined)
    if (unmounted || task.value?.id !== targetTaskId) return
    cancelDialogOpen.value = false
    await applyTask(updated)
    if (rollback) {
      const rb = updated.rollback
      if (rb?.skipped?.length) {
        ElMessage.success(t('aiAssistant.v2CancelledRolledBackWithSkipped', {
          n: rb.undone_count,
          skipped: rb.skipped.length,
        }))
      } else {
        ElMessage.success(t('aiAssistant.v2CancelledRolledBack', {
          n: rb?.undone_count ?? 0,
        }))
      }
    } else if (fromDialog) {
      ElMessage.info(t('aiAssistant.v2CancelledKept'))
    }
  } catch {
    // 并发冲突或权限变更时立即刷新最新状态；若已不可取消则收起弹窗。
    if (!unmounted && task.value?.id === targetTaskId) {
      const latest = await refreshTask()
      if (latest && !(latest.allowed_actions ?? []).includes('cancel')) {
        cancelDialogOpen.value = false
      }
    }
  } finally {
    if (task.value?.id === targetTaskId) cancellingMode.value = null
  }
}

function statusLabel(value: string) {
  const key = 'aiAssistant.v2Status.' + value
  const translated = t(key)
  return translated === key ? value : translated
}

/** 消费同一任务的列表快照：列表级字段走 mergeTaskSnapshot，本地完整载荷保真。
 *  空卡直接 apply；已有本地任务只吸收同 id 且更新的快照，避免晚到列表倒回状态。 */
function absorbSnapshot(snapshot: V2Task | null | undefined): void {
  if (!snapshot) return
  // 当前卡有自己的全量轮询。列表载荷 include_output=False：把步骤提前标成
  // completed 却不带 output.prefill，随后完整 GET 因「已完成」不再触发自动代填。
  if (props.isCurrent !== false && task.value != null) return
  if (task.value == null) {
    void applyTask(snapshot)
    return
  }
  if (task.value.id !== snapshot.id) return
  const merged = mergeTaskSnapshot(task.value, snapshot)
  if (merged !== task.value) void applyTask(merged)
}

onMounted(() => {
  if (props.initialTask) absorbSnapshot(props.initialTask)
  // 非当前历史卡不各自发详情请求：等 dock 把它切为当前后再拉。
  else if (props.isCurrent !== false) void refresh()
})
onUnmounted(() => {
  if (timer !== undefined) { clearInterval(timer); timer = undefined }
  unmounted = true
  batchStopped = true
  refreshSequence += 1
  continueRunSeq += 1
  approveActionSeq += 1
  batchApproveSeq += 1
})

watch(() => props.taskId, () => {
  if (timer !== undefined) { clearInterval(timer); timer = undefined }
  batchStopped = true
  refreshSequence += 1
  continueRunSeq += 1
  approveActionSeq += 1
  batchApproveSeq += 1
  batchApproving.value = false
  approvingStepKey.value = null
  continuingTask.value = false
  cancelDialogOpen.value = false
  cancellingMode.value = null
  undoingStepKey.value = null
  approveMode.value = 'single'
  rejectMode.value = 'single'
  focusedStepKeyOverride.value = null
  pageIndex.value = 0
  rejectOpen.value = {}
  rejectDrafts.value = {}
  prefillPending.value = {}
  prefillCopyState.value = {}
  loadFailed.value = false
  replanFailed.value = false
  clarificationSubmitGate.clear()
  replanConfirmGate.clear()
  replanRejectGate.clear()
  checkpointContinueSubmitting.value = false
  checkpointSkipSubmitting.value = false
  orchestratorActionSeq++
  outlineFeedback.value = ''
  checkpointNote.value = ''
  resetClarifyReject()
  if (!props.initialTask && props.isCurrent !== false) void refresh()
})
// 列表快照（含折叠卡每 3s 的列表回填）晚到：空卡直接消费，已有本地任务
// 合并同 id 的 status/allowed_actions/步骤状态；本地 plan/input/output/form/impact 不覆盖。
watch(() => props.initialTask, (snapshot) => {
  absorbSnapshot(snapshot)
})
// 列表就绪（成功或失败）后，仍无快照的卡补拉一次详情：列表失败时 currentTaskId
// 可能为 null，不能等「切为当前」才拉；refresh 自带按 taskId 在途去重。
// immediate 覆盖「挂载时列表已经 ready」的关面板重开/超 50 条历史场景。
watch(() => props.listReady, (ready) => {
  if (!ready || task.value != null || props.initialTask) return
  void refresh()
}, { immediate: true })
// 状态推进后回到自动焦点；补充信息区里的临时选择与逐步驳回表单都不跨状态保留。
watch(() => task.value?.status, (status) => {
  focusedStepKeyOverride.value = null
  rejectOpen.value = {}
  resetClarifyReject()
  if (status !== 'replanning') replanFailed.value = false
})
// 从折叠态展开时立即拉一次详情并启动 timer；折叠时停 timer。
watch([() => props.isCurrent, () => props.pollEnabled], ([isCurrent], [prevIsCurrent]) => {
  syncPolling()
  if (props.isCurrent !== false && (isCurrent !== prevIsCurrent || (props.pollEnabled !== false && !task.value))) void refresh()
})
// 大纲确认/调整在途时暂停详情轮询（dock 持有 SSE），结束后恢复。
watch(() => props.outlineBusy, () => {
  syncPolling()
})
// dock 直投的权威任务快照（大纲确认/调整完成）：绕过 absorbSnapshot 的当前卡屏蔽直接应用。
watch(() => props.authoritativeTask, (next) => {
  if (!next || next.id !== props.taskId || next === task.value) return
  if ((next.revision ?? 1) < (task.value?.revision ?? 0)) return
  void applyTask(next)
})
</script>

<style scoped>
.tsc { display:flex; flex-direction:column; gap:9px; margin-bottom:12px; padding:12px; border:1px solid #dbeafe; border-radius:12px; background:#fff; box-shadow:0 1px 4px rgba(23,57,107,.06); }
.tsc-head { display:flex; align-items:flex-start; justify-content:space-between; gap:8px; }
.tsc-goal { color:#263650; font-size:13px; overflow-wrap:anywhere; }
.tsc-summary { margin:0; max-width:100%; min-width:0; overflow-wrap:anywhere; color:#64748b; font-size:12px; }
/* 文档化摘要：小标题 + 左缩进正文。v-html 内容没有 scoped 属性，全部走 :deep。 */
.tsc-summary :deep(.tsc-doc-sec) { margin:0; }
.tsc-summary :deep(.tsc-doc-sec + .tsc-doc-sec) { margin-top:7px; }
/*
 * 小节标题：12px 加粗 + 主色文字。摘要「计划/将执行/注意」与步骤正文的
 * 「将执行/目标对象/关键值」同一口径。不加侧边色条：正文已有左边线，
 * 标题靠字重与颜色分层即可（装饰性侧条是模板化 AI UI 的常见特征）。
 */
.tsc-summary :deep(.tsc-doc-title),
.tsc-block-title { color:var(--mp-color-text-primary); font-size:12px; font-weight:700; line-height:1.4; letter-spacing:.02em; }
.tsc-summary :deep(.tsc-doc-title) { margin:0 0 2px; }
.tsc-summary :deep(.tsc-doc-body) { min-width:0; padding-left:9px; border-left:2px solid var(--mp-color-border-light); color:var(--mp-color-text-regular); font-size:12px; line-height:1.6; overflow-wrap:anywhere; }
.tsc-summary :deep(.tsc-doc-body--plain) { padding-left:0; border-left:0; }
.tsc-step-preview { max-width:100%; min-width:0; color:var(--mp-color-text-regular); font-size:12px; line-height:1.65; overflow-wrap:anywhere; }
/* 文档块：小标题 + 左侧缩进正文，与计划摘要的 .tsc-doc-* 同一视觉语言。 */
.tsc-block { display:flex; flex-direction:column; gap:3px; margin-top:8px; min-width:0; }
.tsc-block-body { min-width:0; padding-left:9px; border-left:2px solid var(--mp-color-border-light); }
.tsc-summary :deep(p), .tsc-step-preview :deep(p) { margin:0; }
/* 段落之间保持间距；采用标准 Markdown 顶格段落与悬挂缩进列表，避免松散列表序号单独换行。 */
.tsc-step-preview :deep(p + p),
.tsc-summary :deep(.tsc-doc-body p + p) { margin-top:6px; }
.tsc-step-preview :deep(h1), .tsc-step-preview :deep(h2),
.tsc-step-preview :deep(h3), .tsc-step-preview :deep(h4) { margin:0 0 4px; color:var(--mp-color-text-primary); font-size:12px; font-weight:700; line-height:1.45; }
.tsc-summary :deep(ul), .tsc-step-preview :deep(ul),
.tsc-summary :deep(ol), .tsc-step-preview :deep(ol) { margin:4px 0; padding-left:1.85em; list-style-position:outside; }
.tsc-summary :deep(li > p), .tsc-step-preview :deep(li > p) { margin:2px 0; }
.tsc-step-preview :deep(li + li),
.tsc-summary :deep(li + li) { margin-top:2px; }
.tsc-summary :deep(pre), .tsc-step-preview :deep(pre) { display:block; max-width:100%; overflow-x:auto; white-space:pre-wrap; overflow-wrap:anywhere; }
.tsc-summary :deep(table), .tsc-step-preview :deep(table) { display:block; max-width:100%; overflow-x:auto; }
.tsc-summary :deep(img), .tsc-step-preview :deep(img) { max-width:100%; height:auto; }
.tsc-progress { color:var(--mp-color-primary); font-size:11px; font-weight:600; }
.tsc-head-meta { display:flex; align-items:center; flex:0 0 auto; gap:6px; }
/* 卡头唯一状态图标：颜色只为辅助，语义由图标 + title/aria-label 承担。 */
.tsc-status-icon { display:inline-flex; align-items:center; justify-content:center; flex:0 0 auto; width:22px; height:22px; border-radius:999px; }
.tsc-status-icon.is-success { color:var(--mp-color-success); }
.tsc-status-icon.is-danger { color:var(--mp-color-danger); }
.tsc-status-icon.is-warning { color:var(--mp-color-warning); }
.tsc-status-icon.is-primary { color:var(--mp-color-primary); }
.tsc-status-icon.is-muted { color:var(--mp-color-text-placeholder); }
.tsc-status-icon.is-spinning .el-icon { animation:tsc-spin 1.1s linear infinite; }
.tsc-progress-row { display:flex; align-items:center; gap:8px; flex-wrap:wrap; }
/* 步骤状态条：24px 点击热区，内层 6px 视觉条；步骤多时横向滚动。 */
.tsc-statusbar { display:flex; align-items:center; flex:1 1 220px; gap:2px; min-width:0; overflow-x:auto; padding:0; scrollbar-width:thin; }
.tsc-statusbar-seg { position:relative; display:flex; align-items:center; flex:1 1 0; min-width:24px; max-width:48px; height:24px; padding:9px 0; border:0; background:none; cursor:pointer; }
/* 当前页标记：4px 圆点落在段上方，跟随 pageIndex（翻页时移动）。 */
.tsc-statusbar-current { position:absolute; top:2px; left:50%; width:4px; height:4px; margin-left:-2px; border-radius:50%; background:var(--mp-color-primary); box-shadow:0 0 0 2px var(--mp-color-bg-card); }
.tsc-statusbar-bar { display:block; width:100%; height:6px; border-radius:999px; background:var(--mp-color-border-strong); transition:background-color .2s ease; }
.tsc-statusbar-seg.is-success .tsc-statusbar-bar { background:var(--mp-color-success); }
.tsc-statusbar-seg.is-danger .tsc-statusbar-bar { background:var(--mp-color-danger); }
.tsc-statusbar-seg.is-warning .tsc-statusbar-bar { background:var(--mp-color-warning); }
.tsc-statusbar-seg.is-primary .tsc-statusbar-bar { background:var(--mp-color-primary); }
/* 待办/灰色段也要 ≥3:1：border-strong 在浅色下对白底仅 1.76:1。 */
.tsc-statusbar-seg.is-muted .tsc-statusbar-bar { background:var(--mp-color-text-placeholder); }
.tsc-statusbar-seg:hover .tsc-statusbar-bar { filter:brightness(1.08); }
.tsc-statusbar-seg:focus-visible { outline:2px solid var(--mp-color-primary); outline-offset:2px; border-radius:4px; }
.tsc-focus-hint { margin:0; color:var(--mp-color-text-secondary); font-size:11px; line-height:1.5; overflow-wrap:anywhere; }
.tsc-ref-hint { margin:0; color:var(--mp-color-text-placeholder); font-size:10px; overflow-wrap:anywhere; }
.tsc-compact { display:flex; align-items:center; justify-content:space-between; flex-wrap:wrap; gap:8px; padding:7px 9px; border:1px solid var(--mp-color-border-light); border-radius:9px; background:var(--mp-color-bg-soft); color:var(--mp-color-text-secondary); font-size:11px; }
.tsc-compact-refresh { color:var(--mp-color-text-placeholder); }
.tsc-clarify { padding:9px; border-radius:9px; background:#fff8e9; color:#795a24; font-size:12px; }
.tsc-clarify strong { display:block; margin-bottom:4px; }
.tsc-clarify-field { display:flex; flex-direction:column; gap:5px; margin-top:8px; }
.tsc-clarify-label { color:#5b4a2a; font-size:11px; }
.tsc-clarify-field em { color:#d97706; font-style:normal; }
.tsc-clarify-field small { color:#8b7350; font-size:10px; }
.tsc-clarify-control { width:100%; }
.tsc-clarify-blocked { color:#a16207; }
.tsc-clarify-reject { display:flex; flex-direction:column; gap:7px; padding:9px; border:1px solid var(--mp-color-border-light); border-radius:9px; background:var(--mp-color-warning-soft); font-size:12px; }
.tsc-clarify-reject-body { display:flex; flex-direction:column; gap:6px; }
.tsc-clarify-reject-label { color:var(--mp-color-warning); font-size:11px; }
.tsc-clarify-reject-select { width:100%; }
.tsc-clarify-reject-empty { margin:0; }
/* 计划卡片：头部（标题 + 翻页）与单页步骤体；页面切换不重排 DOM。 */
.tsc-plan-card { display:flex; flex-direction:column; gap:8px; padding:10px 11px; border:1px solid var(--mp-color-border-light); border-radius:10px; background:var(--mp-color-bg-card); }
.tsc-plan-card-head { display:flex; align-items:center; justify-content:space-between; gap:8px; min-height:24px; }
.tsc-plan-card-title { color:var(--mp-color-text-secondary); font-size:11px; font-weight:700; letter-spacing:.02em; }
.tsc-plan-card-nav { display:flex; align-items:center; gap:2px; margin-left:auto; }
.tsc-plan-card-count { min-width:40px; color:var(--mp-color-text-secondary); font-size:11px; text-align:center; font-variant-numeric:tabular-nums; }
.tsc-plan-card-nav :deep(.el-button) { min-width:24px; min-height:24px; margin-left:0; padding:4px; }
.tsc-plan-card-nav :deep(.is-edge-hidden) { visibility:hidden; }
.tsc-steps { display:flex; flex-direction:column; gap:6px; margin:0; padding:0; list-style:none; }
.tsc-step { padding:10px 11px; border:1px solid var(--mp-color-border-light); border-radius:9px; }
.tsc-step.is-focused { border-color:#93c5fd; background:var(--mp-color-primary-soft); box-shadow:inset 3px 0 0 var(--mp-color-primary); }
.tsc-step-head { display:flex; align-items:flex-start; gap:8px; }
.tsc-step-no { flex:0 0 auto; min-width:14px; color:#94a3b8; font-size:11px; font-weight:700; line-height:1.55; }
.tsc-step.is-current .tsc-step-no { color:#2563eb; }
.tsc-step-title { flex:1; min-width:0; color:var(--mp-color-text-primary); font-size:13px; font-weight:600; line-height:1.55; overflow-wrap:anywhere; }
.tsc-switch-step { min-height:24px; padding:4px 6px; }
.tsc-undo-step { min-height:24px; padding:4px 6px; }
.tsc-cancel-body { display:flex; flex-direction:column; gap:10px; }
.tsc-cancel-desc { margin:0; color:var(--mp-color-text-regular); font-size:13px; line-height:1.55; }
.tsc-cancel-list-wrap { display:flex; flex-direction:column; gap:4px; padding:8px 10px; border-radius:8px; background:var(--mp-color-bg-soft); border:1px solid var(--mp-color-border-light); }
.tsc-cancel-list-title { color:var(--mp-color-text-primary); font-size:12px; font-weight:600; }
.tsc-cancel-list { margin:0; padding-left:1.3em; color:var(--mp-color-text-regular); font-size:12px; line-height:1.6; max-height:180px; overflow-y:auto; }
.tsc-cancel-note { margin:0; color:var(--mp-color-text-secondary); font-size:12px; line-height:1.5; }
.tsc-cancel-blocked { margin:0; padding:8px 10px; border-radius:8px; background:var(--mp-color-warning-soft); color:var(--mp-color-warning); font-size:12px; line-height:1.5; }
.tsc-cancel-footer { display:flex; justify-content:flex-end; flex-wrap:wrap; gap:8px; }
.tsc-cancel-footer :deep(.el-button + .el-button) { margin-left:0; }
/* 内容面板开关（标题行）：与翻页箭头同规格的图标按钮；全文案在 title/aria-label。 */
.tsc-detail-toggle { flex:0 0 auto; min-height:24px; padding:4px 6px; }
.tsc-muted { color:#8a97aa; font-size:10px; }
.tsc-keyvals { display:flex; flex-wrap:wrap; gap:6px; margin-top:0; }
.tsc-prefill { display:flex; flex-direction:column; gap:5px; margin-top:5px; padding:7px 9px; border-radius:9px; background:var(--mp-color-bg-soft); border:1px solid var(--mp-color-border-light); }
.tsc-prefill-meta { display:flex; align-items:baseline; flex-wrap:wrap; gap:8px; font-size:11px; }
.tsc-prefill-ds { color:#3e4c63; font-weight:600; overflow-wrap:anywhere; }
.tsc-prefill-ds--empty { color:#b45309; font-weight:400; }
.tsc-prefill-type { color:#8a97aa; }
.tsc-prefill-copy { margin-left:auto; font-size:11px; }
.tsc-prefill-sql { display:flex; flex-direction:column; gap:2px; }
.tsc-prefill-sql-label { color:#5b6a82; font-size:10px; }
.tsc-prefill-sql pre { max-height:320px; overflow:auto; white-space:pre-wrap; overflow-wrap:anywhere; font-family:ui-monospace, SFMono-Regular, Menlo, monospace; font-size:11px; color:var(--mp-color-text-regular); margin:0; }
.tsc-prefill-sql .el-button { align-self:flex-start; }
.tsc-prefill-status { display:flex; align-items:center; flex-wrap:wrap; gap:8px; margin-top:5px; font-size:11px; }
.tsc-prefill-ok { color:#166534; }
.tsc-prefill-pending { color:#b45309; overflow-wrap:anywhere; }
.tsc-kv { display:inline-flex; align-items:baseline; gap:4px; padding:2px 7px; border-radius:999px; background:#eef4ff; border:1px solid #d8e5fb; }
.tsc-kv-label { color:#64748b; font-size:10px; }
.tsc-kv-value { color:#1d4ed8; font-size:11px; font-weight:700; overflow-wrap:anywhere; }
.tsc-modified { margin-left:6px; color:#b45309; font-size:10px; font-style:normal; }
.tsc-error { margin:2px 0 0; color:var(--mp-color-danger); font-size:11px; line-height:1.5; overflow-wrap:anywhere; }
.tsc-permission { display:flex; align-items:center; justify-content:space-between; flex-wrap:wrap; gap:8px; margin-top:6px; padding:7px 9px; border-radius:9px; background:#fff8e9; border:1px solid #f3e0c2; }
.tsc-permission-hint { color:#795a24; font-size:11px; line-height:1.5; }
/* 只读查看/编辑面板：与步骤卡再分一层，避免表单控件和正文糊在一起。 */
.tsc-detail { display:flex; flex-direction:column; gap:9px; margin-top:8px; padding:10px 11px; border:1px solid var(--mp-color-border-light); border-radius:9px; background:var(--mp-color-bg-card); }
.tsc-detail-head { display:flex; align-items:center; justify-content:space-between; gap:8px; }
.tsc-detail-title { color:var(--mp-color-text-secondary); font-size:10px; font-weight:700; letter-spacing:.04em; }
.tsc-detail-hint { margin:0; color:var(--mp-color-text-secondary); font-size:11px; line-height:1.5; }
.tsc-detail :deep(.sif) { margin-top:0; }
/* 审批门：需要确认的原因必须与正文分离着色（amber），缺数据源用 danger。 */
.tsc-gate { display:flex; align-items:flex-start; gap:6px; margin:8px 0 0; padding:6px 9px; border:1px solid var(--mp-color-border-light); border-radius:8px; font-size:11px; line-height:1.5; overflow-wrap:anywhere; }
.tsc-gate.is-gate { background:var(--mp-color-warning-soft); border-color:var(--mp-color-warning-soft); color:var(--mp-color-warning); }
.tsc-gate.is-danger { background:var(--mp-color-danger-soft); border-color:var(--mp-color-danger-soft); color:var(--mp-color-danger); }
.tsc-gate.is-blocked { background:var(--mp-color-bg-soft); color:var(--mp-color-text-secondary); }
.tsc-gate-icon { flex:0 0 auto; margin-top:1px; }
/* 动作行：按钮组靠右且允许窄宽换行，避免分体按钮被左边界裁切变形。 */
.tsc-step-actions { display:flex; align-items:center; justify-content:flex-end; flex-wrap:wrap; gap:6px; margin-top:8px; }
.tsc-action-buttons { display:flex; align-items:center; justify-content:flex-end; flex-wrap:wrap; row-gap:6px; column-gap:6px; max-width:100%; margin-left:auto; }
.tsc-action-buttons :deep(.el-button + .el-button) { margin-left:0; }
.tsc-split-btn { display:inline-flex; align-items:stretch; flex-shrink:0; }
.tsc-split-btn > .el-button { border-top-right-radius:0; border-bottom-right-radius:0; }
.tsc-split-btn :deep(.tsc-split-caret) { padding:0 6px; min-width:22px; border-top-left-radius:0; border-bottom-left-radius:0; border-left:1px solid rgba(255,255,255,0.28); }
.tsc-split-btn--secondary :deep(.tsc-split-caret) { margin-left:-1px; border-left:1px solid var(--mp-color-border); }
.tsc-impact { display:flex; align-items:baseline; flex-wrap:wrap; gap:6px; margin-top:5px; padding:5px 8px; border-radius:8px; background:#fff4f2; border:1px solid #f6d7d0; font-size:11px; }
.tsc-impact-title { color:#9a5a4e; font-weight:600; }
.tsc-impact-names { color:#7c3f34; overflow-wrap:anywhere; }
.tsc-impact-counts { color:#8a5a50; }
.tsc-impact-error { color:#b45309; }
.tsc-reject { display:flex; flex-direction:column; gap:3px; margin-top:8px; padding:10px 11px; border-radius:9px; background:var(--mp-color-bg-card); border:1px solid var(--mp-color-border-light); }
.tsc-reject-body { display:flex; flex-direction:column; gap:6px; }
.tsc-reject-hint { margin:0; color:var(--mp-color-text-placeholder); font-size:11px; line-height:1.5; }
.tsc-reject :deep(.el-textarea__inner) { font-size:12px; line-height:1.55; }
.tsc-form-acts { display:flex; justify-content:flex-end; margin-top:6px; }
.tsc-reject-acts { display:flex; align-items:center; justify-content:flex-end; gap:8px; }
.tsc-reject-acts :deep(.el-button + .el-button) { margin-left:0; }
.tsc-replanning { display:flex; align-items:center; flex-wrap:wrap; gap:8px; padding:8px 10px; border-radius:9px; background:#eef4ff; border:1px solid #d8e5fb; color:#3b5b86; font-size:12px; }
.tsc-replan-error { flex:1 1 100%; margin:0; color:var(--mp-color-danger); font-size:11px; }
.tsc-load-error { display:flex; flex-direction:column; align-items:flex-start; gap:8px; padding:10px; border:1px solid var(--mp-color-border-light); border-radius:9px; background:var(--mp-color-bg-soft); color:var(--mp-color-danger); font-size:12px; }
.tsc-load-error p { margin:0; }
.tsc-spinner { flex:0 0 auto; width:12px; height:12px; border-radius:50%; border:2px solid var(--mp-color-border-strong); border-top-color:var(--mp-color-primary); animation:tsc-spin .8s linear infinite; }
@keyframes tsc-spin { to { transform:rotate(360deg); } }
.tsc-proposal { display:flex; flex-direction:column; gap:7px; padding:10px; border-radius:10px; background:#f7f9ff; border:1px solid #cfdcf6; }
.tsc-proposal-title { color:#1e3a66; font-size:12px; }
.tsc-proposal-reason, .tsc-proposal-summary { margin:0; color:#52627a; font-size:11px; line-height:1.6; overflow-wrap:anywhere; }
.tsc-proposal-label { margin-right:4px; color:#8a6a35; font-weight:600; }
.tsc-proposal-steps { display:flex; flex-direction:column; gap:5px; margin:0; padding:0; list-style:none; }
.tsc-proposal-step { display:flex; align-items:flex-start; gap:7px; }
.tsc-proposal-step-text { display:flex; flex-direction:column; gap:2px; min-width:0; }
.tsc-proposal-step-title { color:#3e4c63; font-size:11px; overflow-wrap:anywhere; }
.tsc-proposal-step-preview { color:#7b8799; font-size:11px; line-height:1.5; overflow-wrap:anywhere; }
.tsc-proposal-impact { margin:0; color:#9a5a4e; font-size:11px; }
.tsc-proposal-delete { margin:0; color:#b45309; font-size:11px; }
.tsc-proposal-acts { display:flex; justify-content:flex-end; flex-wrap:wrap; gap:8px; }
.tsc-outline, .tsc-checkpoint { display:flex; flex-direction:column; gap:8px; padding:11px 12px; border-radius:10px; background:var(--mp-color-bg-soft); border:1px solid var(--mp-color-border-light); }
.tsc-outline-title, .tsc-checkpoint-title { color:var(--mp-color-text-primary); font-size:13px; font-weight:600; }
.tsc-outline-block { display:flex; flex-direction:column; gap:4px; }
.tsc-outline-label { color:var(--mp-color-text-secondary); font-size:11px; font-weight:600; }
.tsc-outline-list { margin:0; padding-left:1.5em; display:flex; flex-direction:column; gap:4px; }
.tsc-outline-item { color:var(--mp-color-text-primary); font-size:12px; line-height:1.5; }
.tsc-outline-item-title { font-weight:500; }
.tsc-outline-item-desc { display:block; color:var(--mp-color-text-secondary); font-size:11px; line-height:1.45; }
.tsc-outline-plain-list { margin:0; padding-left:1.35em; color:var(--mp-color-text-secondary); font-size:11px; line-height:1.55; }
.tsc-outline-manual { display:flex; flex-direction:column; gap:5px; padding:8px 10px; border-radius:8px; background:var(--mp-color-warning-soft); border:1px solid var(--mp-color-warning-soft); }
.tsc-outline-manual-label { display:inline-flex; align-items:center; gap:5px; color:var(--mp-color-warning); font-size:11px; font-weight:600; }
.tsc-outline-manual-list { margin:0; padding-left:1.25em; display:flex; flex-direction:column; gap:4px; }
.tsc-outline-manual-item { color:var(--mp-color-text-primary); font-size:12px; line-height:1.5; }
.tsc-outline-manual-item p { margin:2px 0 0; color:var(--mp-color-text-secondary); font-size:11px; }
.tsc-outline-acts, .tsc-checkpoint-acts { display:flex; justify-content:flex-end; flex-wrap:wrap; gap:8px; }
.tsc-outline-acts :deep(.el-button + .el-button), .tsc-checkpoint-acts :deep(.el-button + .el-button) { margin-left:0; }
.tsc-checkpoint-head { display:flex; align-items:center; gap:6px; }
.tsc-checkpoint-icon { color:var(--mp-color-warning); flex-shrink:0; }
.tsc-checkpoint-desc { margin:0; color:var(--mp-color-text-regular); font-size:12px; line-height:1.6; overflow-wrap:anywhere; }
.tsc-checkpoint-nav { display:flex; align-items:center; gap:8px; }
@media (prefers-reduced-motion: reduce) {
  .tsc-spinner { animation:none; }
  .tsc-status-icon.is-spinning .el-icon { animation:none; }
  .tsc-statusbar-bar { transition:none; }
}
.tsc-empty { padding:9px; border-radius:9px; background:#f6f8fc; color:#52627a; font-size:12px; }
.tsc-empty p { margin:0 0 6px; }
.tsc-acts { display:flex; justify-content:flex-end; flex-wrap:wrap; gap:8px; margin-top:2px; }
/* 390px 窄屏：标题/状态与步骤头允许换行，长标题和动作按钮不会横向撑破容器。 */
@media (max-width: 480px) {
  .tsc-head { flex-wrap:wrap; }
  .tsc-head-meta { width:100%; justify-content:flex-end; }
  .tsc-progress-row { align-items:flex-start; }
  .tsc-statusbar { flex-basis:100%; }
  .tsc-step-head { flex-wrap:wrap; }
  .tsc-action-buttons { width:100%; flex-wrap:wrap; }
}
</style>
