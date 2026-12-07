<template>
  <div class="tc-page aw-page">
    <header class="tc-head">
      <div class="tc-head-text">
        <h1 class="tc-title">{{ t('aiWorkflow.pageTitle') }}</h1>
        <p class="tc-subtitle">{{ t('aiWorkflow.pageSubtitle') }}</p>
      </div>
      <div class="tc-head-actions">
        <el-input
          v-model="projectFilter"
          clearable
          :placeholder="t('aiWorkflow.common.projectFilterPlaceholder')"
          class="aw-proj-filter"
        />
        <el-button :loading="loading" @click="reloadAll">
          <el-icon><Refresh /></el-icon>
          <span>{{ t('aiWorkflow.common.refresh') }}</span>
        </el-button>
      </div>
    </header>

    <el-alert
      v-if="errorBanner"
      type="error"
      :title="errorBanner"
      show-icon
      closable
      @close="errorBanner = ''"
    />

    <el-tabs v-model="activeTab" @tab-change="onTabChange">
      <!-- Tab 1: 多步工作流编排与状态机 -->
      <el-tab-pane :label="t('aiWorkflow.tabs.workflows')" name="workflows">
        <div class="aw-grid">
          <section class="aw-panel">
            <h2 class="aw-section-title">{{ t('aiWorkflow.workflows.planTitle') }}</h2>
            <el-form label-position="top" @submit.prevent="onCreatePlan">
              <el-form-item :label="t('aiWorkflow.workflows.messageLabel')">
                <el-input
                  v-model="planForm.message"
                  type="textarea"
                  :rows="2"
                  :placeholder="t('aiWorkflow.workflows.messagePlaceholder')"
                />
              </el-form-item>
              <el-form-item>
                <el-checkbox v-model="planForm.twoStage">
                  {{ t('aiWorkflow.workflows.twoStageLabel') }}
                </el-checkbox>
              </el-form-item>
              <el-form-item :label="t('aiWorkflow.workflows.stepsJsonLabel')">
                <el-input v-model="planForm.stepsJson" type="textarea" :rows="4" class="tc-mono" />
              </el-form-item>
              <el-button type="primary" :loading="planSubmitting" @click="onCreatePlan">
                <el-icon><MagicStick /></el-icon>
                <span>{{ t('aiWorkflow.workflows.planSubmit') }}</span>
              </el-button>
            </el-form>

            <h2 class="aw-section-title aw-mt">{{ t('aiWorkflow.workflows.taskListTitle') }}</h2>
            <div class="aw-task-list">
              <button
                v-for="task in tasks"
                :key="task.id"
                type="button"
                class="aw-task-item"
                :class="{ 'is-active': selectedTask?.id === task.id }"
                @click="selectTask(task.id)"
              >
                <div class="aw-task-item-top">
                  <span class="aw-task-goal">{{ task.goal || task.request_text }}</span>
                  <el-tag size="small" :type="statusTagType(task.status)">{{ task.status }}</el-tag>
                </div>
                <div class="aw-task-item-meta tc-mono">
                  v{{ task.plan_version }} · r{{ task.revision }} · {{ task.steps.length }} steps
                </div>
              </button>
              <div v-if="tasks.length === 0" class="tc-muted">{{ t('aiWorkflow.common.empty') }}</div>
            </div>
          </section>

          <section class="aw-panel">
            <template v-if="selectedTask">
              <div class="aw-detail-head">
                <div>
                  <h2 class="aw-section-title">{{ selectedTask.goal || selectedTask.request_text }}</h2>
                  <div class="aw-meta-row">
                    <el-tag size="small" :type="statusTagType(selectedTask.status)">
                      {{ t('aiWorkflow.workflows.taskStatus') }}: {{ selectedTask.status }}
                    </el-tag>
                    <span class="tc-mono">
                      {{ t('aiWorkflow.workflows.planVersion') }}: v{{ selectedTask.plan_version }} ·
                      {{ t('aiWorkflow.workflows.revision') }}: r{{ selectedTask.revision }}
                    </span>
                  </div>
                </div>
                <div class="aw-btn-group">
                  <el-button
                    v-if="canRunTask(selectedTask)"
                    type="primary"
                    size="small"
                    :loading="mutating"
                    @click="onRunNextStep"
                  >
                    <el-icon><VideoPlay /></el-icon>
                    <span>{{ t('aiWorkflow.workflows.runNextStep') }}</span>
                  </el-button>
                  <el-button
                    v-if="canPauseTask(selectedTask)"
                    size="small"
                    :loading="mutating"
                    @click="onPauseTask"
                  >
                    <el-icon><VideoPause /></el-icon>
                    <span>{{ t('aiWorkflow.workflows.pauseTask') }}</span>
                  </el-button>
                  <el-button
                    v-if="canResumeTask(selectedTask)"
                    type="primary"
                    size="small"
                    :loading="mutating"
                    @click="onResumeTask"
                  >
                    <el-icon><VideoPlay /></el-icon>
                    <span>{{ t('aiWorkflow.workflows.resumeTask') }}</span>
                  </el-button>
                  <el-button
                    v-if="!['completed', 'cancelled'].includes(selectedTask.status)"
                    size="small"
                    :loading="mutating"
                    @click="onCancelTask"
                  >
                    <el-icon><Close /></el-icon>
                    <span>{{ t('aiWorkflow.workflows.cancelTask') }}</span>
                  </el-button>
                </div>
              </div>

              <!-- 大纲审阅区 -->
              <div v-if="selectedTask.status === 'awaiting_outline'" class="aw-subbox">
                <h3 class="aw-sub-title">{{ t('aiWorkflow.workflows.outlineTitle') }}</h3>
                <div class="aw-inline-row">
                  <el-input
                    v-model="outlineFeedback"
                    :placeholder="t('aiWorkflow.workflows.outlineFeedbackPlaceholder')"
                  />
                  <el-button :loading="mutating" @click="onReviseOutline">
                    <el-icon><Edit /></el-icon>
                    <span>{{ t('aiWorkflow.workflows.outlineRevise') }}</span>
                  </el-button>
                  <el-button type="primary" :loading="mutating" @click="onConfirmOutline">
                    <el-icon><Check /></el-icon>
                    <span>{{ t('aiWorkflow.workflows.outlineConfirm') }}</span>
                  </el-button>
                </div>
              </div>

              <!-- 澄清项提交区 -->
              <div v-if="selectedTask.status === 'awaiting_clarification'" class="aw-subbox">
                <h3 class="aw-sub-title">{{ t('aiWorkflow.workflows.clarificationsTitle') }}</h3>
                <el-form label-position="top">
                  <el-form-item
                    v-for="item in selectedTask.clarifications"
                    :key="item.key"
                    :label="`${item.prompt} (${item.key})`"
                  >
                    <el-input v-model="clarificationAnswers[item.key]" />
                  </el-form-item>
                  <el-button type="primary" size="small" :loading="mutating" @click="onSubmitClarifications">
                    {{ t('aiWorkflow.workflows.clarificationsSubmit') }}
                  </el-button>
                </el-form>
              </div>

              <!-- Ambiguous Reconcile 核对区 -->
              <div v-if="canReconcileTask(selectedTask)" class="aw-subbox aw-subbox-warn">
                <h3 class="aw-sub-title">{{ t('aiWorkflow.workflows.reconcileTitle') }}</h3>
                <div class="aw-btn-group">
                  <el-button size="small" :loading="mutating" @click="onReconcile('advance_generation')">
                    {{ t('aiWorkflow.workflows.reconcileAdvance') }}
                  </el-button>
                  <el-button type="primary" size="small" :loading="mutating" @click="onReconcile('mark_succeeded')">
                    {{ t('aiWorkflow.workflows.reconcileSucceeded') }}
                  </el-button>
                  <el-button size="small" :loading="mutating" @click="onReconcile('mark_failed')">
                    {{ t('aiWorkflow.workflows.reconcileFailed') }}
                  </el-button>
                </div>
              </div>

              <!-- 重规划区 -->
              <div v-if="selectedTask.status === 'replanning' || selectedTask.proposed_plan" class="aw-subbox">
                <h3 class="aw-sub-title">{{ t('aiWorkflow.workflows.replanTitle') }}</h3>
                <div class="aw-btn-group">
                  <el-button size="small" :loading="mutating" @click="onRunReplan">
                    {{ t('aiWorkflow.workflows.replanRun') }}
                  </el-button>
                  <el-button
                    v-if="selectedTask.proposed_revision !== null"
                    type="primary"
                    size="small"
                    :loading="mutating"
                    @click="onConfirmReplan"
                  >
                    {{ t('aiWorkflow.workflows.replanConfirm') }}
                  </el-button>
                  <el-button
                    v-if="selectedTask.proposed_revision !== null"
                    size="small"
                    :loading="mutating"
                    @click="onRejectReplan"
                  >
                    {{ t('aiWorkflow.workflows.replanReject') }}
                  </el-button>
                </div>
              </div>

              <!-- 步骤表 -->
              <h3 class="aw-sub-title aw-mt">{{ t('aiWorkflow.workflows.stepsTitle') }}</h3>
              <el-table :data="selectedTask.steps" size="small" stripe row-key="id">
                <el-table-column prop="step_key" :label="t('aiWorkflow.workflows.colStepKey')" width="95">
                  <template #default="{ row }">
                    <code class="tc-mono">{{ row.step_key }}</code>
                  </template>
                </el-table-column>
                <el-table-column prop="tool_name" :label="t('aiWorkflow.workflows.colTool')" min-width="140" />
                <el-table-column :label="t('aiWorkflow.workflows.colDepends')" width="110">
                  <template #default="{ row }">
                    <span class="tc-mono">{{ row.depends_on.join(', ') || t('aiWorkflow.common.noValue') }}</span>
                  </template>
                </el-table-column>
                <el-table-column :label="t('aiWorkflow.workflows.colStatus')" width="145">
                  <template #default="{ row }">
                    <el-tag size="small" :type="statusTagType(row.status)">{{ row.status }}</el-tag>
                  </template>
                </el-table-column>
                <el-table-column :label="t('aiWorkflow.workflows.colDigest')" min-width="120">
                  <template #default="{ row }">
                    <span class="tc-mono">{{ row.approval_digest ? row.approval_digest.slice(0, 12) : t('aiWorkflow.common.noValue') }}</span>
                  </template>
                </el-table-column>
                <el-table-column :label="t('aiWorkflow.workflows.colActions')" min-width="290">
                  <template #default="{ row }">
                    <div class="aw-btn-group">
                      <el-button
                        size="small"
                        :disabled="!canGrantStep(row)"
                        :loading="mutating"
                        @click="onGrantStep(row.step_key)"
                      >
                        {{ t('aiWorkflow.workflows.grantStep') }}
                      </el-button>
                      <el-button
                        size="small"
                        type="primary"
                        :disabled="!canApproveStep(selectedTask, row)"
                        :loading="mutating"
                        @click="onApproveStep(row.step_key)"
                      >
                        {{ t('aiWorkflow.workflows.approveStep') }}
                      </el-button>
                      <el-button
                        v-if="canRejectStep(selectedTask, row)"
                        size="small"
                        :loading="mutating"
                        @click="onRejectStep(row.step_key)"
                      >
                        {{ t('aiWorkflow.workflows.rejectStep') }}
                      </el-button>
                      <el-button
                        v-if="row.status === 'failed'"
                        size="small"
                        :loading="mutating"
                        @click="onRetryStep(row.step_key)"
                      >
                        {{ t('aiWorkflow.workflows.retryStep') }}
                      </el-button>
                      <el-button
                        v-if="row.has_body"
                        size="small"
                        @click="onViewStepBody(row.step_key)"
                      >
                        {{ t('aiWorkflow.workflows.viewBodyStep') }}
                      </el-button>
                    </div>
                  </template>
                </el-table-column>
              </el-table>

              <div v-if="stepBodyPreview" class="aw-subbox">
                <pre class="aw-msg-body tc-mono">{{ stepBodyPreview }}</pre>
              </div>

              <!-- 副作用 LIFO 撤回表 -->
              <h3 class="aw-sub-title aw-mt">{{ t('aiWorkflow.workflows.effectsTitle') }}</h3>
              <el-table :data="selectedTask.effects" size="small" stripe row-key="id">
                <el-table-column :label="t('aiWorkflow.workflows.colEffectId')" min-width="130">
                  <template #default="{ row }">
                    <code class="tc-mono">{{ row.id.slice(0, 8) }} ({{ row.step_key }} · g{{ row.generation }})</code>
                  </template>
                </el-table-column>
                <el-table-column :label="t('aiWorkflow.workflows.colScopeEpoch')" min-width="170">
                  <template #default="{ row }">
                    <span class="tc-mono">{{ row.effect_scope_key }} · e{{ row.scope_epoch ?? 0 }}</span>
                  </template>
                </el-table-column>
                <el-table-column :label="t('aiWorkflow.workflows.colState')" width="110">
                  <template #default="{ row }">
                    <el-tag size="small" :type="statusTagType(row.state)">{{ row.state }}</el-tag>
                  </template>
                </el-table-column>
                <el-table-column :label="t('aiWorkflow.workflows.colActions')" width="140">
                  <template #default="{ row }">
                    <el-tooltip
                      :content="t('aiWorkflow.workflows.undoLatestOnlyTip')"
                      placement="top"
                    >
                      <span>
                        <el-button
                          size="small"
                          :disabled="!isLatestUndoableEffect(row, selectedTask.effect_scopes)"
                          :loading="mutating"
                          @click="onUndoEffect(row.id)"
                        >
                          {{ t('aiWorkflow.workflows.undoEffect') }}
                        </el-button>
                      </span>
                    </el-tooltip>
                  </template>
                </el-table-column>
              </el-table>
            </template>
            <div v-else class="tc-muted">{{ t('aiWorkflow.workflows.selectTaskHint') }}</div>
          </section>
        </div>
      </el-tab-pane>

      <!-- Tab 2: 直连动作与 Confirm Token -->
      <el-tab-pane :label="t('aiWorkflow.tabs.directActions')" name="directActions">
        <div class="aw-grid">
          <section class="aw-panel">
            <h2 class="aw-section-title">{{ t('aiWorkflow.directActions.permissionsTitle') }}</h2>
            <div class="aw-perm-list">
              <el-checkbox v-model="permissions.allow_create">
                {{ t('aiWorkflow.directActions.allowCreate') }}
              </el-checkbox>
              <el-checkbox v-model="permissions.allow_update">
                {{ t('aiWorkflow.directActions.allowUpdate') }}
              </el-checkbox>
              <el-checkbox v-model="permissions.allow_delete">
                {{ t('aiWorkflow.directActions.allowDelete') }}
              </el-checkbox>
              <el-checkbox v-model="permissions.allow_datasource_query">
                {{ t('aiWorkflow.directActions.allowDatasourceQuery') }}
              </el-checkbox>
            </div>
            <el-button type="primary" size="small" :loading="mutating" @click="onSavePermissions">
              {{ t('aiWorkflow.directActions.savePermissions') }}
            </el-button>

            <h2 class="aw-section-title aw-mt">{{ t('aiWorkflow.directActions.previewTitle') }}</h2>
            <el-form label-position="top">
              <el-form-item :label="t('aiWorkflow.directActions.conversationLabel')">
                <el-select v-model="actionForm.conversation_id" class="aw-full-width">
                  <el-option
                    v-for="conv in conversations"
                    :key="conv.id"
                    :label="conv.title"
                    :value="conv.id"
                  />
                </el-select>
              </el-form-item>
              <el-form-item :label="t('aiWorkflow.directActions.kindLabel')">
                <el-select v-model="actionForm.kind" class="aw-full-width">
                  <el-option value="template" label="template" />
                  <el-option value="project" label="project" />
                  <el-option value="sql" label="sql" />
                  <el-option value="delete" label="delete" />
                </el-select>
              </el-form-item>
              <el-form-item
                v-if="actionForm.kind === 'sql' || actionForm.kind === 'delete'"
                :label="t('aiWorkflow.directActions.projectIdLabel')"
              >
                <el-input v-model="actionForm.project_id" class="tc-mono" />
              </el-form-item>
              <el-form-item
                v-if="actionForm.kind === 'template'"
                :label="t('aiWorkflow.directActions.exampleIdLabel')"
              >
                <el-input v-model="actionForm.example_id" class="tc-mono" />
              </el-form-item>
              <el-form-item
                v-if="actionForm.kind === 'template'"
                :label="t('aiWorkflow.directActions.responseBodyLabel')"
              >
                <el-input v-model="actionForm.response_body" type="textarea" :rows="3" class="tc-mono" />
              </el-form-item>
              <el-form-item
                v-if="actionForm.kind === 'project'"
                :label="t('aiWorkflow.directActions.projectCodeLabel')"
              >
                <el-input v-model="actionForm.code" class="tc-mono" />
              </el-form-item>
              <el-form-item
                v-if="actionForm.kind === 'project'"
                :label="t('aiWorkflow.directActions.projectNameLabel')"
              >
                <el-input v-model="actionForm.name" />
              </el-form-item>
              <el-form-item
                v-if="actionForm.kind === 'sql'"
                :label="t('aiWorkflow.directActions.sqlOpNameLabel')"
              >
                <el-input v-model="actionForm.name" />
              </el-form-item>
              <el-form-item
                v-if="actionForm.kind === 'sql'"
                :label="t('aiWorkflow.directActions.sqlTextLabel')"
              >
                <el-input v-model="actionForm.sql_text" type="textarea" :rows="3" class="tc-mono" />
              </el-form-item>
              <el-form-item
                v-if="actionForm.kind === 'delete'"
                :label="t('aiWorkflow.directActions.deleteTargetTypeLabel')"
              >
                <el-select v-model="actionForm.target_type" class="aw-full-width">
                  <el-option value="example" label="example" />
                  <el-option value="api" label="api" />
                  <el-option value="bank_operation" label="bank_operation" />
                  <el-option value="directory" label="directory" />
                </el-select>
              </el-form-item>
              <el-form-item
                v-if="actionForm.kind === 'delete'"
                :label="t('aiWorkflow.directActions.deleteTargetIdsLabel')"
              >
                <el-input v-model="actionForm.target_ids_raw" type="textarea" :rows="2" class="tc-mono" />
              </el-form-item>
              <div class="aw-btn-group">
                <el-button :loading="mutating" @click="onPreviewAction">
                  {{ t('aiWorkflow.directActions.previewBtn') }}
                </el-button>
                <el-button
                  v-if="actionPreview?.requires_grant && inferDirectActionGrantSpec(actionForm.kind, Boolean(actionForm.operation_id))"
                  :loading="mutating"
                  @click="onGrantDirectAction"
                >
                  {{ t('aiWorkflow.directActions.grantSessionBtn') }}
                </el-button>
                <el-button
                  v-if="actionPreview"
                  :loading="mutating"
                  @click="onIssueConfirmToken"
                >
                  {{ t('aiWorkflow.directActions.issueTokenBtn') }}
                </el-button>
                <el-button
                  v-if="issuedConfirmToken"
                  type="primary"
                  :loading="mutating"
                  @click="onApplyDirectAction"
                >
                  {{ t('aiWorkflow.directActions.applyBtn') }}
                </el-button>
              </div>
            </el-form>

            <div v-if="actionPreview" class="aw-subbox aw-mt">
              <div class="tc-mono">
                {{ t('aiWorkflow.directActions.digestLabel') }}: {{ actionPreview.payload_digest.slice(0, 16) }}
              </div>
              <div class="tc-muted">
                {{ actionPreview.recoverable === false ? t('aiWorkflow.directActions.recoverableFalse') : t('aiWorkflow.directActions.recoverableTrue') }}
              </div>
              <div v-if="issuedConfirmToken" class="tc-mono">
                {{ t('aiWorkflow.directActions.tokenLabel') }}: {{ issuedConfirmToken.slice(0, 16) }}…
              </div>
            </div>
          </section>

          <section class="aw-panel">
            <h2 class="aw-section-title">{{ t('aiWorkflow.directActions.historyTitle') }}</h2>
            <el-table :data="actionsHistory" size="small" stripe row-key="id">
              <el-table-column prop="capability" :label="t('aiWorkflow.workflows.colTool')" min-width="140" />
              <el-table-column :label="t('aiWorkflow.workflows.colStatus')" width="110">
                <template #default="{ row }">
                  <el-tag size="small" :type="statusTagType(row.status)">{{ row.status }}</el-tag>
                </template>
              </el-table-column>
              <el-table-column prop="target_type" :label="t('aiWorkflow.directActions.kindLabel')" width="120" />
              <el-table-column :label="t('aiWorkflow.workflows.colActions')" width="100">
                <template #default="{ row }">
                  <el-button
                    v-if="row.status === 'applied' && row.conversation_id"
                    size="small"
                    :loading="mutating"
                    @click="onUndoDirectAction(row.id, row.conversation_id)"
                  >
                    {{ t('aiWorkflow.directActions.undoAction') }}
                  </el-button>
                </template>
              </el-table-column>
            </el-table>
          </section>
        </div>
      </el-tab-pane>

      <!-- Tab 3: AI 模型与用量 -->
      <el-tab-pane :label="t('aiWorkflow.tabs.providers')" name="providers">
        <div class="aw-grid">
          <section class="aw-panel">
            <h2 class="aw-section-title">{{ t('aiWorkflow.providers.personalTitle') }}</h2>
            <el-form label-position="top">
              <el-form-item :label="t('aiWorkflow.providers.nameLabel')">
                <el-input v-model="configForm.name" />
              </el-form-item>
              <el-form-item :label="t('aiWorkflow.providers.baseUrlLabel')">
                <el-input v-model="configForm.base_url" />
              </el-form-item>
              <el-form-item :label="t('aiWorkflow.providers.modelLabel')">
                <el-input v-model="configForm.model" />
              </el-form-item>
              <el-form-item :label="t('aiWorkflow.providers.formatLabel')">
                <el-select v-model="configForm.api_format" class="aw-full-width">
                  <el-option value="openai_chat" label="openai_chat" />
                  <el-option value="openai_responses" label="openai_responses" />
                </el-select>
              </el-form-item>
              <el-form-item :label="t('aiWorkflow.providers.apiKeyLabel')">
                <el-input
                  v-model="configForm.api_key"
                  type="password"
                  show-password
                  :placeholder="t('aiWorkflow.providers.apiKeyPlaceholder')"
                />
              </el-form-item>
              <div class="aw-btn-group">
                <el-button type="primary" :loading="mutating" @click="onCreatePersonalConfig">
                  <el-icon><Plus /></el-icon>
                  <span>{{ t('aiWorkflow.providers.addPersonal') }}</span>
                </el-button>
                <el-button
                  v-if="isSuperAdmin"
                  :loading="mutating"
                  @click="onCreateSystemConfig"
                >
                  {{ t('aiWorkflow.providers.addSystem') }}
                </el-button>
              </div>
            </el-form>

            <el-table :data="personalConfigs" size="small" stripe row-key="id" class="aw-mt">
              <el-table-column prop="name" :label="t('aiWorkflow.providers.nameLabel')" min-width="120" />
              <el-table-column prop="model" :label="t('aiWorkflow.providers.modelLabel')" min-width="120" />
              <el-table-column :label="t('aiWorkflow.workflows.colActions')" width="190">
                <template #default="{ row }">
                  <div class="aw-btn-group">
                    <el-button size="small" @click="onTestPersonalConfig(row.id)">
                      {{ t('aiWorkflow.providers.testBtn') }}
                    </el-button>
                    <el-button size="small" @click="onSetDefaultConfig(row.id)">
                      {{ row.is_default ? t('aiWorkflow.providers.defaultTag') : t('aiWorkflow.providers.setDefaultBtn') }}
                    </el-button>
                    <button
                      type="button"
                      class="tc-op mp-icon-danger"
                      :aria-label="t('aiWorkflow.common.cancel')"
                      @click="onDeletePersonalConfig(row.id)"
                    >
                      <el-icon :size="16"><Delete /></el-icon>
                    </button>
                  </div>
                </template>
              </el-table-column>
            </el-table>

            <template v-if="isSuperAdmin">
              <h2 class="aw-section-title aw-mt">{{ t('aiWorkflow.providers.systemTitle') }}</h2>
              <el-table :data="systemConfigs" size="small" stripe row-key="id">
                <el-table-column prop="name" :label="t('aiWorkflow.providers.nameLabel')" min-width="120" />
                <el-table-column prop="model" :label="t('aiWorkflow.providers.modelLabel')" min-width="120" />
                <el-table-column :label="t('aiWorkflow.workflows.colActions')" width="140">
                  <template #default="{ row }">
                    <div class="aw-btn-group">
                      <el-button size="small" @click="onTestSystemConfig(row.id)">
                        {{ t('aiWorkflow.providers.testBtn') }}
                      </el-button>
                      <button
                        type="button"
                        class="tc-op mp-icon-danger"
                        :aria-label="t('aiWorkflow.common.cancel')"
                        @click="onDeleteSystemConfig(row.id)"
                      >
                        <el-icon :size="16"><Delete /></el-icon>
                      </button>
                    </div>
                  </template>
                </el-table-column>
              </el-table>
            </template>
          </section>

          <section class="aw-panel">
            <h2 class="aw-section-title">{{ t('aiWorkflow.providers.usageTitle') }}</h2>
            <div class="aw-usage-cards">
              <div class="aw-stat-card">
                <span class="tc-muted">{{ t('aiWorkflow.providers.totalTokens') }}</span>
                <strong class="tc-mono">{{ usage.summary.total_tokens }}</strong>
              </div>
              <div class="aw-stat-card">
                <span class="tc-muted">{{ t('aiWorkflow.providers.totalCost') }}</span>
                <strong class="tc-mono">{{ formatUsdCost(usage.summary.total_cost_usd) }}</strong>
              </div>
            </div>
            <el-table :data="usage.items" size="small" stripe row-key="id" class="aw-mt">
              <el-table-column prop="model" :label="t('aiWorkflow.providers.modelLabel')" min-width="130" />
              <el-table-column prop="total_tokens" :label="t('aiWorkflow.providers.totalTokens')" width="110" />
              <el-table-column :label="t('aiWorkflow.providers.totalCost')" width="120">
                <template #default="{ row }">
                  <span class="tc-mono">{{ formatUsdCost(row.cost_usd) }}</span>
                </template>
              </el-table-column>
            </el-table>
          </section>
        </div>
      </el-tab-pane>

      <!-- Tab 4: 会话列表与消息 -->
      <el-tab-pane :label="t('aiWorkflow.tabs.conversations')" name="conversations">
        <div class="aw-grid">
          <section class="aw-panel">
            <h2 class="aw-section-title">{{ t('aiWorkflow.conversations.createTitle') }}</h2>
            <div class="aw-inline-row">
              <el-input
                v-model="convTitle"
                :placeholder="t('aiWorkflow.conversations.titlePlaceholder')"
              />
              <el-button type="primary" :loading="mutating" @click="onCreateConversation">
                {{ t('aiWorkflow.conversations.createBtn') }}
              </el-button>
            </div>
            <h2 class="aw-section-title aw-mt">{{ t('aiWorkflow.conversations.listTitle') }}</h2>
            <div class="aw-task-list">
              <div
                v-for="conv in conversations"
                :key="conv.id"
                class="aw-task-item"
                :class="{ 'is-active': selectedConvId === conv.id }"
                @click="selectConversation(conv.id)"
              >
                <div class="aw-task-item-top">
                  <span class="aw-task-goal">{{ conv.title }}</span>
                  <button
                    type="button"
                    class="tc-op mp-icon-danger"
                    :aria-label="t('aiWorkflow.common.cancel')"
                    @click.stop="onDeleteConversation(conv.id)"
                  >
                    <el-icon :size="16"><Delete /></el-icon>
                  </button>
                </div>
              </div>
            </div>
          </section>

          <section class="aw-panel">
            <h2 class="aw-section-title">{{ t('aiWorkflow.conversations.messagesTitle') }}</h2>
            <div class="aw-msg-list">
              <div v-for="msg in messages" :key="msg.id" class="aw-msg-item">
                <el-tag size="small">{{ msg.role }}</el-tag>
                <pre class="aw-msg-body">{{ msg.content }}</pre>
              </div>
              <div v-if="messages.length === 0" class="tc-muted">{{ t('aiWorkflow.common.empty') }}</div>
            </div>
          </section>
        </div>
      </el-tab-pane>
    </el-tabs>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import { useRoute } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { ElMessage, ElMessageBox } from 'element-plus'

import {
  Check,
  Close,
  Delete,
  Edit,
  MagicStick,
  Plus,
  Refresh,
  VideoPause,
  VideoPlay,
} from '@/components/icons'
import { useAuthStore } from '@/stores/auth'
import { userFacingErrorText } from '@/utils/errorText'
import {
  answerWorkflowClarifications,
  applyDirectAction,
  approveWorkflowStep,
  cancelWorkflowTask,
  confirmWorkflowOutline,
  confirmWorkflowReplan,
  createConversation,
  createPersonalAiConfig,
  createSystemAiConfig,
  deleteConversation,
  deletePersonalAiConfig,
  deleteSystemAiConfig,
  getAiPermissions,
  getWorkflowStepBody,
  getWorkflowTask,
  grantActionCapability,
  grantWorkflowStep,
  issueConfirmToken,
  listAiUsage,
  listConversationMessages,
  listConversations,
  listDirectActions,
  listPersonalAiConfigs,
  listSystemAiConfigs,
  listWorkflowTasks,
  pauseWorkflowTask,
  planWorkflowTask,
  previewDirectAction,
  reconcileWorkflowTask,
  rejectWorkflowReplan,
  rejectWorkflowStep,
  resolveProjectSummary,
  resumeWorkflowTask,
  retryWorkflowStep,
  reviseWorkflowOutline,
  runWorkflowReplan,
  runWorkflowStep,
  setDefaultAiConfig,
  testPersonalAiConfig,
  testSystemAiConfig,
  undoDirectAction,
  undoWorkflowEffect,
  updateAiPermissions,
  type AiActionListItemDto,
  type AiApiFormat,
  type AiConversationDto,
  type AiMessageDto,
  type AiPermissionsDto,
  type AiProviderConfigDto,
  type AiUsageListResponse,
  type DeleteTargetType,
  type DirectActionKind,
  type DirectActionPreviewRequest,
  type DirectActionPreviewResponse,
  type PlannedStepInputDto,
  type WorkflowTaskDto,
} from '@/api/aiWorkflow'
import {
  canApproveStep,
  canGrantStep,
  canPauseTask,
  canReconcileTask,
  canRejectStep,
  canResumeTask,
  canRunTask,
  formatUsdCost,
  inferDirectActionGrantSpec,
  isLatestUndoableEffect,
  parseUuidCsvList,
  statusTagType,
  validateWorkflowDagDraft,
} from '@/utils/aiWorkflowState'

const { t } = useI18n()
const route = useRoute()
const authStore = useAuthStore()

const routeProjectId = computed(() => {
  const id = route.params.id
  return typeof id === 'string' && id.trim() ? id.trim() : ''
})
const isSuperAdmin = computed(() => {
  const user = authStore.user as { is_admin?: boolean; is_super_admin?: boolean } | null | undefined
  return Boolean(user?.is_super_admin || user?.is_admin)
})

const activeTab = ref('workflows')
const projectFilter = ref(routeProjectId.value)
const resolvedProjectUuid = ref('')
const loading = ref(false)
const mutating = ref(false)
const planSubmitting = ref(false)
const errorBanner = ref('')

const tasks = ref<WorkflowTaskDto[]>([])
const selectedTask = ref<WorkflowTaskDto | null>(null)
const outlineFeedback = ref('')
const stepBodyPreview = ref('')
const clarificationAnswers = reactive<Record<string, string>>({})

const planForm = reactive({
  message: '',
  twoStage: true,
  stepsJson: JSON.stringify(
    [
      {
        step_key: 's1',
        tool_name: 'create_directory',
        input: { path: '/ai-generated' },
        depends_on: [],
      },
    ],
    null,
    2,
  ),
})

const permissions = reactive<AiPermissionsDto>({
  allow_create: false,
  allow_update: false,
  allow_delete: false,
  allow_datasource_query: false,
})

const actionForm = reactive<{
  conversation_id: string
  kind: DirectActionKind
  project_id: string
  example_id: string
  response_body: string
  code: string
  name: string
  sql_text: string
  operation_id: string
  target_type: DeleteTargetType
  target_ids_raw: string
}>({
  conversation_id: '',
  kind: 'template',
  project_id: '',
  example_id: '',
  response_body: '{"ok":true}',
  code: '',
  name: '',
  sql_text: 'SELECT 1',
  operation_id: '',
  target_type: 'example',
  target_ids_raw: '',
})
const actionPreview = ref<DirectActionPreviewResponse | null>(null)
const issuedConfirmToken = ref('')
const actionsHistory = ref<AiActionListItemDto[]>([])

const personalConfigs = ref<AiProviderConfigDto[]>([])
const systemConfigs = ref<AiProviderConfigDto[]>([])
const usage = ref<AiUsageListResponse>({
  items: [],
  summary: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0, total_cost_usd: 0 },
})
const configForm = reactive<{
  name: string
  base_url: string
  model: string
  api_format: AiApiFormat
  api_key: string
}>({
  name: '',
  base_url: 'https://api.openai.com/v1',
  model: 'gpt-4o-mini',
  api_format: 'openai_chat',
  api_key: '',
})

const conversations = ref<AiConversationDto[]>([])
const selectedConvId = ref('')
const messages = ref<AiMessageDto[]>([])
const convTitle = ref('')

function showError(err: unknown) {
  errorBanner.value = userFacingErrorText(err)
}

function replaceTaskInList(updated: WorkflowTaskDto) {
  selectedTask.value = updated
  stepBodyPreview.value = ''
  const idx = tasks.value.findIndex((item) => item.id === updated.id)
  if (idx >= 0) {
    tasks.value.splice(idx, 1, updated)
  } else {
    tasks.value.unshift(updated)
  }
}

async function resolveFilterProjectUuid() {
  const refVal = projectFilter.value.trim()
  if (!refVal) {
    resolvedProjectUuid.value = ''
    return
  }
  try {
    const { data } = await resolveProjectSummary(refVal, { silent: true })
    resolvedProjectUuid.value = data.project.id
    if (!actionForm.project_id) {
      actionForm.project_id = data.project.id
    }
  } catch {
    resolvedProjectUuid.value = ''
  }
}

async function reloadTasks() {
  const { data } = await listWorkflowTasks(projectFilter.value || undefined, { silent: true })
  tasks.value = data
  if (selectedTask.value) {
    const fresh = data.find((item) => item.id === selectedTask.value?.id)
    if (fresh) selectedTask.value = fresh
  } else if (data.length > 0) {
    selectedTask.value = data[0]
  }
}

async function reloadDirectActions() {
  const [permRes, histRes] = await Promise.all([
    getAiPermissions({ silent: true }),
    listDirectActions(actionForm.conversation_id || undefined, { silent: true }),
  ])
  Object.assign(permissions, permRes.data)
  actionsHistory.value = histRes.data
}

async function reloadProviders() {
  const tasksReq: Promise<unknown>[] = [
    listPersonalAiConfigs({ silent: true }).then(({ data }) => {
      personalConfigs.value = data
    }),
    listAiUsage(projectFilter.value || undefined, { silent: true }).then(({ data }) => {
      usage.value = data
    }),
  ]
  if (isSuperAdmin.value) {
    tasksReq.push(
      listSystemAiConfigs({ silent: true }).then(({ data }) => {
        systemConfigs.value = data
      }),
    )
  }
  await Promise.all(tasksReq)
}

async function reloadConversations() {
  const { data } = await listConversations(projectFilter.value || undefined, { silent: true })
  conversations.value = data
  if (!actionForm.conversation_id && data.length > 0) {
    actionForm.conversation_id = data[0].id
  }
  if (!selectedConvId.value && data.length > 0) {
    await selectConversation(data[0].id)
  }
}

async function reloadAll() {
  loading.value = true
  errorBanner.value = ''
  try {
    await resolveFilterProjectUuid()
    await Promise.all([reloadTasks(), reloadConversations(), reloadDirectActions(), reloadProviders()])
  } catch (err) {
    showError(err)
  } finally {
    loading.value = false
  }
}

function onTabChange() {
  errorBanner.value = ''
}

async function selectTask(taskId: string) {
  try {
    const { data } = await getWorkflowTask(taskId, { silent: true })
    replaceTaskInList(data)
  } catch (err) {
    showError(err)
  }
}

async function onCreatePlan() {
  let steps: PlannedStepInputDto[] = []
  try {
    steps = JSON.parse(planForm.stepsJson) as PlannedStepInputDto[]
    if (!Array.isArray(steps) || validateWorkflowDagDraft(steps) !== null) {
      errorBanner.value = t('aiWorkflow.workflows.invalidStepsJson')
      return
    }
  } catch {
    errorBanner.value = t('aiWorkflow.workflows.invalidStepsJson')
    return
  }

  planSubmitting.value = true
  errorBanner.value = ''
  try {
    const { data } = await planWorkflowTask(
      {
        message: planForm.message,
        project_ref: projectFilter.value || undefined,
        two_stage: planForm.twoStage,
        steps,
      },
      { silent: true },
    )
    replaceTaskInList(data.task)
    planForm.message = ''
    ElMessage.success(t('aiWorkflow.workflows.taskUpdatedToast'))
  } catch (err) {
    showError(err)
  } finally {
    planSubmitting.value = false
  }
}

async function runMutation(fn: () => Promise<WorkflowTaskDto>, toastKey = 'aiWorkflow.workflows.taskUpdatedToast') {
  mutating.value = true
  errorBanner.value = ''
  try {
    const updated = await fn()
    replaceTaskInList(updated)
    ElMessage.success(t(toastKey))
  } catch (err) {
    showError(err)
  } finally {
    mutating.value = false
  }
}

async function onConfirmOutline() {
  if (!selectedTask.value) return
  await runMutation(async () => (await confirmWorkflowOutline(selectedTask.value!.id, selectedTask.value!.revision, { silent: true })).data)
}

async function onReviseOutline() {
  if (!selectedTask.value) return
  await runMutation(async () => (await reviseWorkflowOutline(selectedTask.value!.id, selectedTask.value!.revision, outlineFeedback.value, { silent: true })).data)
  outlineFeedback.value = ''
}

async function onSubmitClarifications() {
  if (!selectedTask.value) return
  await runMutation(async () => (await answerWorkflowClarifications(selectedTask.value!.id, selectedTask.value!.revision, { ...clarificationAnswers }, { silent: true })).data)
}

async function onGrantStep(stepKey: string) {
  if (!selectedTask.value) return
  await runMutation(
    async () => (await grantWorkflowStep(selectedTask.value!.id, stepKey, { silent: true })).data,
    'aiWorkflow.workflows.stepGrantedToast',
  )
}

async function onApproveStep(stepKey: string) {
  if (!selectedTask.value) return
  await runMutation(
    async () => (await approveWorkflowStep(selectedTask.value!.id, stepKey, { revision: selectedTask.value!.revision }, { silent: true })).data,
    'aiWorkflow.workflows.stepApprovedToast',
  )
}

async function onRejectStep(stepKey: string) {
  if (!selectedTask.value) return
  try {
    const { value } = await ElMessageBox.prompt(t('aiWorkflow.workflows.rejectPrompt'), t('aiWorkflow.workflows.rejectStep'), {
      confirmButtonText: t('aiWorkflow.common.confirm'),
      cancelButtonText: t('aiWorkflow.common.cancel'),
    })
    await runMutation(async () => (await rejectWorkflowStep(selectedTask.value!.id, stepKey, value, { silent: true })).data)
  } catch {
    /* canceled */
  }
}

async function onRetryStep(stepKey: string) {
  if (!selectedTask.value) return
  await runMutation(async () => (await retryWorkflowStep(selectedTask.value!.id, stepKey, { silent: true })).data)
}

async function onViewStepBody(stepKey: string) {
  if (!selectedTask.value) return
  try {
    const { data } = await getWorkflowStepBody(selectedTask.value.id, stepKey, { silent: true })
    stepBodyPreview.value = data.body
  } catch (err) {
    showError(err)
  }
}

async function onRunNextStep() {
  if (!selectedTask.value) return
  await runMutation(async () => (await runWorkflowStep(selectedTask.value!.id, { silent: true })).data)
}

async function onReconcile(resolution: 'advance_generation' | 'mark_succeeded' | 'mark_failed') {
  if (!selectedTask.value) return
  await runMutation(async () => (await reconcileWorkflowTask(selectedTask.value!.id, { resolution }, { silent: true })).data)
}

async function onUndoEffect(effectId: string) {
  if (!selectedTask.value) return
  await runMutation(async () => (await undoWorkflowEffect(selectedTask.value!.id, effectId, { silent: true })).data)
}

async function onRunReplan() {
  if (!selectedTask.value) return
  await runMutation(async () => (await runWorkflowReplan(selectedTask.value!.id, { silent: true })).data)
}

async function onConfirmReplan() {
  if (!selectedTask.value) return
  await runMutation(async () => (await confirmWorkflowReplan(selectedTask.value!.id, selectedTask.value!.revision, { silent: true })).data)
}

async function onRejectReplan() {
  if (!selectedTask.value) return
  await runMutation(async () => (await rejectWorkflowReplan(selectedTask.value!.id, { silent: true })).data)
}

async function onPauseTask() {
  if (!selectedTask.value) return
  await runMutation(async () => (await pauseWorkflowTask(selectedTask.value!.id, { silent: true })).data)
}

async function onResumeTask() {
  if (!selectedTask.value) return
  await runMutation(async () => (await resumeWorkflowTask(selectedTask.value!.id, { silent: true })).data)
}

async function onCancelTask() {
  if (!selectedTask.value) return
  await runMutation(async () => (await cancelWorkflowTask(selectedTask.value!.id, { silent: true })).data)
}

async function onSavePermissions() {
  mutating.value = true
  errorBanner.value = ''
  try {
    const { data } = await updateAiPermissions({ ...permissions }, { silent: true })
    Object.assign(permissions, data)
    ElMessage.success(t('aiWorkflow.directActions.permissionsSaved'))
  } catch (err) {
    showError(err)
  } finally {
    mutating.value = false
  }
}

function buildActionPayload(): DirectActionPreviewRequest {
  const effectiveProjectId = actionForm.project_id.trim() || resolvedProjectUuid.value || undefined
  return {
    conversation_id: actionForm.conversation_id,
    kind: actionForm.kind,
    project_id: effectiveProjectId,
    example_id: actionForm.kind === 'template' ? actionForm.example_id.trim() || undefined : undefined,
    response_body: actionForm.kind === 'template' ? actionForm.response_body : undefined,
    code: actionForm.kind === 'project' ? actionForm.code.trim() || undefined : undefined,
    name: ['project', 'sql'].includes(actionForm.kind) ? actionForm.name.trim() || undefined : undefined,
    sql_text: actionForm.kind === 'sql' ? actionForm.sql_text : undefined,
    operation_id: actionForm.kind === 'sql' && actionForm.operation_id.trim() ? actionForm.operation_id.trim() : undefined,
    target_type: actionForm.kind === 'delete' ? actionForm.target_type : undefined,
    target_ids: actionForm.kind === 'delete' ? parseUuidCsvList(actionForm.target_ids_raw) : undefined,
  }
}

async function onPreviewAction() {
  mutating.value = true
  errorBanner.value = ''
  issuedConfirmToken.value = ''
  try {
    const { data } = await previewDirectAction(buildActionPayload(), { silent: true })
    actionPreview.value = data
  } catch (err) {
    showError(err)
  } finally {
    mutating.value = false
  }
}

async function onGrantDirectAction() {
  const spec = inferDirectActionGrantSpec(actionForm.kind, Boolean(actionForm.operation_id.trim()))
  if (!spec || !actionForm.conversation_id) return
  mutating.value = true
  errorBanner.value = ''
  try {
    const effectiveProjectId = actionForm.project_id.trim() || resolvedProjectUuid.value || undefined
    await grantActionCapability(
      {
        conversation_id: actionForm.conversation_id,
        project_id: actionForm.kind === 'project' ? undefined : effectiveProjectId,
        capability: spec.capability,
        action: spec.action,
      },
      { silent: true },
    )
    if (actionPreview.value) {
      actionPreview.value = { ...actionPreview.value, requires_grant: false }
    }
    ElMessage.success(t('aiWorkflow.directActions.grantGrantedToast'))
  } catch (err) {
    showError(err)
  } finally {
    mutating.value = false
  }
}

async function onIssueConfirmToken() {
  if (!actionPreview.value) return
  mutating.value = true
  errorBanner.value = ''
  try {
    const { data } = await issueConfirmToken(
      { ...buildActionPayload(), payload_digest: actionPreview.value.payload_digest },
      { silent: true },
    )
    issuedConfirmToken.value = data.token
  } catch (err) {
    showError(err)
  } finally {
    mutating.value = false
  }
}

async function onApplyDirectAction() {
  if (!issuedConfirmToken.value) return
  mutating.value = true
  errorBanner.value = ''
  try {
    await applyDirectAction(
      { ...buildActionPayload(), confirm_token: issuedConfirmToken.value },
      { silent: true },
    )
    issuedConfirmToken.value = ''
    actionPreview.value = null
    await reloadDirectActions()
    ElMessage.success(t('aiWorkflow.directActions.actionAppliedToast'))
  } catch (err) {
    showError(err)
  } finally {
    mutating.value = false
  }
}

async function onUndoDirectAction(actionId: string, convId: string) {
  mutating.value = true
  errorBanner.value = ''
  try {
    await undoDirectAction(actionId, convId, { silent: true })
    await reloadDirectActions()
    ElMessage.success(t('aiWorkflow.directActions.actionUndoneToast'))
  } catch (err) {
    showError(err)
  } finally {
    mutating.value = false
  }
}

async function onCreatePersonalConfig() {
  mutating.value = true
  errorBanner.value = ''
  try {
    await createPersonalAiConfig(
      {
        name: configForm.name,
        base_url: configForm.base_url,
        model: configForm.model,
        api_format: configForm.api_format,
        api_key: configForm.api_key || undefined,
      },
      { silent: true },
    )
    configForm.api_key = ''
    await reloadProviders()
    ElMessage.success(t('aiWorkflow.providers.configSavedToast'))
  } catch (err) {
    showError(err)
  } finally {
    mutating.value = false
  }
}

async function onCreateSystemConfig() {
  mutating.value = true
  errorBanner.value = ''
  try {
    await createSystemAiConfig(
      {
        name: configForm.name,
        base_url: configForm.base_url,
        model: configForm.model,
        api_format: configForm.api_format,
        api_key: configForm.api_key || undefined,
      },
      { silent: true },
    )
    configForm.api_key = ''
    await reloadProviders()
    ElMessage.success(t('aiWorkflow.providers.configSavedToast'))
  } catch (err) {
    showError(err)
  } finally {
    mutating.value = false
  }
}

async function onTestPersonalConfig(configId: string) {
  mutating.value = true
  errorBanner.value = ''
  try {
    await testPersonalAiConfig(configId, { silent: true })
    ElMessage.success(t('aiWorkflow.providers.configTestedToast'))
  } catch (err) {
    showError(err)
  } finally {
    mutating.value = false
  }
}

async function onTestSystemConfig(configId: string) {
  mutating.value = true
  errorBanner.value = ''
  try {
    await testSystemAiConfig(configId, { silent: true })
    ElMessage.success(t('aiWorkflow.providers.configTestedToast'))
  } catch (err) {
    showError(err)
  } finally {
    mutating.value = false
  }
}

async function onSetDefaultConfig(configId: string) {
  mutating.value = true
  errorBanner.value = ''
  try {
    await setDefaultAiConfig(configId, { silent: true })
    await reloadProviders()
    ElMessage.success(t('aiWorkflow.providers.configSavedToast'))
  } catch (err) {
    showError(err)
  } finally {
    mutating.value = false
  }
}

async function onDeletePersonalConfig(configId: string) {
  mutating.value = true
  errorBanner.value = ''
  try {
    await deletePersonalAiConfig(configId, { silent: true })
    await reloadProviders()
  } catch (err) {
    showError(err)
  } finally {
    mutating.value = false
  }
}

async function onDeleteSystemConfig(configId: string) {
  mutating.value = true
  errorBanner.value = ''
  try {
    await deleteSystemAiConfig(configId, { silent: true })
    await reloadProviders()
  } catch (err) {
    showError(err)
  } finally {
    mutating.value = false
  }
}

async function selectConversation(convId: string) {
  selectedConvId.value = convId
  try {
    const { data } = await listConversationMessages(convId, { silent: true })
    messages.value = data
  } catch (err) {
    showError(err)
  }
}

async function onCreateConversation() {
  mutating.value = true
  errorBanner.value = ''
  try {
    const { data } = await createConversation(
      { project_ref: projectFilter.value || undefined, title: convTitle.value || undefined },
      { silent: true },
    )
    convTitle.value = ''
    conversations.value.unshift(data)
    actionForm.conversation_id = data.id
    await selectConversation(data.id)
    ElMessage.success(t('aiWorkflow.conversations.createdToast'))
  } catch (err) {
    showError(err)
  } finally {
    mutating.value = false
  }
}

async function onDeleteConversation(convId: string) {
  mutating.value = true
  errorBanner.value = ''
  try {
    await deleteConversation(convId, { silent: true })
    conversations.value = conversations.value.filter((c) => c.id !== convId)
    if (selectedConvId.value === convId) {
      selectedConvId.value = ''
      messages.value = []
    }
    ElMessage.success(t('aiWorkflow.conversations.deletedToast'))
  } catch (err) {
    showError(err)
  } finally {
    mutating.value = false
  }
}

onMounted(() => {
  void reloadAll()
})
</script>

<style scoped>
.tc-page {
  padding: 20px 24px;
}

.tc-head {
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  gap: 16px;
  flex-wrap: wrap;
}

.tc-title {
  margin: 0;
  font-size: 20px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}

.tc-subtitle {
  margin: 4px 0 0;
  font-size: 13px;
  color: var(--mp-color-text-secondary);
}

.tc-head-actions {
  display: flex;
  align-items: center;
  gap: 8px;
}

.tc-op {
  background: transparent;
  border: none;
  padding: 4px;
  cursor: pointer;
  color: var(--mp-color-text-secondary);
  border-radius: var(--mp-radius-sm, 4px);
  display: inline-flex;
  align-items: center;
  justify-content: center;
}

.aw-page {
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.aw-proj-filter {
  width: 240px;
}

.aw-full-width {
  width: 100%;
}

.aw-grid {
  display: grid;
  grid-template-columns: minmax(320px, 400px) minmax(0, 1fr);
  gap: 16px;
  align-items: start;
}

@media (max-width: 960px) {
  .aw-grid {
    grid-template-columns: 1fr;
  }
}

.aw-panel {
  border: 1px solid var(--mp-color-border, #e2e8f0);
  border-radius: var(--mp-radius-md, 8px);
  padding: 16px;
  background: var(--mp-color-bg, #ffffff);
}

.aw-section-title {
  margin: 0 0 12px;
  font-size: 15px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}

.aw-sub-title {
  margin: 0 0 8px;
  font-size: 13px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}

.aw-mt {
  margin-top: 16px;
}

.aw-task-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.aw-task-item {
  width: 100%;
  text-align: left;
  padding: 10px 12px;
  border-radius: var(--mp-radius-sm, 6px);
  border: 1px solid var(--mp-color-border, #e2e8f0);
  background: transparent;
  cursor: pointer;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.aw-task-item.is-active {
  border-color: var(--mp-color-primary, #3b82f6);
  background: var(--mp-color-bg-soft, #f8fafc);
}

.aw-task-item-top {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
}

.aw-task-goal {
  font-weight: 500;
  color: var(--mp-color-text-primary);
}

.aw-task-item-meta {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}

.aw-detail-head {
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  gap: 12px;
  flex-wrap: wrap;
}

.aw-meta-row {
  display: flex;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}

.aw-btn-group {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.aw-inline-row {
  display: flex;
  align-items: center;
  gap: 8px;
}

.aw-subbox {
  margin-top: 12px;
  padding: 12px;
  border-radius: var(--mp-radius-sm, 6px);
  background: var(--mp-color-bg-soft, #f8fafc);
  border: 1px solid var(--mp-color-border, #e2e8f0);
}

.aw-subbox-warn {
  border-color: var(--mp-color-warning, #f59e0b);
}

.aw-perm-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin-bottom: 12px;
}

.aw-usage-cards {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 12px;
}

.aw-stat-card {
  padding: 12px;
  border-radius: var(--mp-radius-sm, 6px);
  background: var(--mp-color-bg-soft, #f8fafc);
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.aw-msg-list {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.aw-msg-item {
  padding: 10px;
  border-radius: var(--mp-radius-sm, 6px);
  border: 1px solid var(--mp-color-border, #e2e8f0);
}

.aw-msg-body {
  margin: 6px 0 0;
  white-space: pre-wrap;
  word-break: break-word;
  font-family: inherit;
}

.tc-mono {
  font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
  font-size: 12px;
}

.tc-muted {
  color: var(--mp-color-text-secondary);
  font-size: 12px;
}
</style>
