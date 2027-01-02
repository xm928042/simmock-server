<!--
  项目设置页 - 基本信息编辑 + 成员管理
-->
<template>
  <app-shell>
    <section ref="rootRef" class="project-settings set-page">
    <!--
      页头：与系统设置同一套 .mp-page-head（见 theme.css）。
      补上 —— 此前本页直接从 Tab 条开始，与系统设置并排看时
      「一个有大标题一个小标题、一个什么都没有」，像两个产品。
    -->
    <header class="mp-page-head mp-sec ps-head">
      <div>
        <h1 class="mp-title">{{ t('projects.settings.title') }}</h1>
      </div>
    </header>
    <el-tabs v-model="activeTab" v-loading="loading" class="ps-tabs mp-card-tabs">
      <el-tab-pane :label="t('projects.settings.tabBasic')" name="basic" class="basic-pane">
        <el-alert
          v-if="!canManage"
          type="info"
          show-icon
          :closable="false"
          :title="t('projects.settings.readonlyTip')"
          style="max-width: 640px; margin-top: 16px"
        />
        <el-form
          :model="form"
          label-width="100px"
          style="max-width: 640px; margin-top: 16px"
          :disabled="!canManage"
        >
          <el-form-item :label="t('projects.columns.code')">
            <el-input v-model="form.code" disabled />
          </el-form-item>
          <el-form-item :label="t('projects.columns.name')">
            <el-input v-model="form.name" :disabled="!canManage" />
          </el-form-item>
          <el-form-item :label="t('projects.columns.description')">
            <el-input v-model="form.description" type="textarea" :rows="3" :disabled="!canManage" />
          </el-form-item>
          <el-form-item :label="t('projects.columns.visibility')">
            <el-switch v-model="form.is_public" :active-text="t('projects.create.publicText')" :inactive-text="t('projects.create.privateText')" :disabled="!canDeleteProject" />
          </el-form-item>
        </el-form>

        <!-- 访客联系负责人卡（站内无申请流程，加人由负责人/项目管理员操作） -->
        <el-alert
          v-if="showApplyCard"
          type="info"
          :closable="false"
          show-icon
          style="max-width: 640px; margin-top: 16px"
        >
          <template #title>{{ t('projects.settings.readonlyTip') }}</template>
          <template #default>
            <div>{{ ownerName ? t('projects.settings.ownerLine', { name: ownerName }) : t('projects.settings.ownerLineUnknown') }}</div>
            <el-button link type="primary" size="small" @click="copyProjectLink" :icon="CopyDocument">{{ t('projects.settings.copyLink') }}</el-button>
          </template>
        </el-alert>
        <!-- 底部操作条（保存身份字段）：与系统设置 .ss-actions 同规格 -->
        <div class="ss-actions" v-if="canManage">
          <span class="ss-actions-tip">
            {{ basicDirtyBasic.length ? t('common.unsavedCount', { n: basicDirtyBasic.length }) : t('common.noChanges') }}
          </span>
          <el-button size="small" :disabled="basicDirtyBasic.length === 0" @click="onResetBasic" :icon="RefreshLeft">{{ t('common.action.reset') }}</el-button>
          <el-button size="small" type="primary" :loading="saving" :disabled="basicDirtyBasic.length === 0" @click="onSaveBasic" :icon="Check">{{ t('common.action.save') }}</el-button>
        </div>
      </el-tab-pane>

      <el-tab-pane :label="t('projects.settings.tabAdvanced')" name="advanced" class="advanced-pane" lazy>
        <el-form
          :model="form"
          label-width="100px"
          style="max-width: 640px; margin-top: 16px"
          :disabled="!canManage"
        >
          <el-form-item :label="t('projects.settings.fakerLabel')">
            <el-select
              v-model="form.faker_locale"
              :disabled="!canManage || localesLoading"
              filterable
              :filter-method="onLocaleFilter"
              :loading="localesLoading"
              :placeholder="t('projects.settings.fakerSearchPlaceholder')"
              style="width: 320px"
              @visible-change="onLocaleDropdownToggle"
              @change="localeQuery = ''"
              @clear="localeQuery = ''"
            >
              <template #prefix><el-icon><search /></el-icon></template>
              <template #label="{ value }">
                <span v-if="selectedLocaleLabel(value)" class="lo-selected">{{ selectedLocaleLabel(value) }}</span>
                <span v-if="value" class="lo-selected-code">{{ value }}</span>
              </template>
              <el-option
                v-for="it in filteredLocales"
                :key="it.code"
                :label="fakerLocaleLabel(it)"
                :value="it.code"
              >
                <div class="lo-row">
                  <span class="lo-label">
                    <span v-if="fakerLocaleDeprecated(it)" class="lo-dep" :title="fakerLocaleDeprecated(it)">⚠</span>
                    <span v-html="highlightMatch(fakerLocaleLabel(it), localeQuery)" />
                  </span>
                  <span class="lo-code">{{ it.code }}</span>
                </div>
                <div v-if="localeQuery && matchFakerLocale(it, localeQuery) === 'native'" class="lo-native">
                  {{ t('projects.settings.nativeLabel', { native: it.native }) }}
                </div>
                <div v-if="fakerLocaleDeprecated(it)" class="lo-dep-tip">{{ fakerLocaleDeprecated(it) }}</div>
              </el-option>
              <template #empty>
                <div class="lo-empty">
                  {{ t('projects.settings.noLocaleMatch', { query: localeQuery }) }}
                  <div class="lo-empty-tip">
                    <i18n-t keypath="projects.settings.localeHint" tag="span">
                      <template #code1><code>de</code></template>
                      <template #code2><code>Deutsch</code></template>
                    </i18n-t>
                  </div>
                </div>
              </template>
            </el-select>
            <div class="form-tip">
              <i18n-t keypath="projects.settings.fakerHelp" tag="span">
                <template #code><code>faker</code></template>
              </i18n-t>
              <i18n-t keypath="projects.settings.fakerHelp2" tag="span">
                <template #code><code>faker("ja_JP").name()</code></template>
              </i18n-t>
            </div>
          </el-form-item>
          <el-form-item :label="t('projects.settings.logRetention')">
            <div class="retention-row">
              <el-input-number
                v-model="retentionDays"
                :min="1"
                :max="3650"
                :step="1"
                step-strictly
                :precision="0"
                :disabled="!canManage || retentionForever"
                controls-position="right"
                :placeholder="t('projects.settings.daysPlaceholder')"
                style="width: 150px"
              />
              <span class="retention-unit">{{ t('projects.settings.daysUnit') }}</span>
              <el-checkbox
                v-model="retentionForever"
                class="retention-forever"
                :disabled="!canManage"
              >{{ t('projects.settings.keepForever') }}</el-checkbox>
            </div>
            <div class="form-tip">
              {{ t('projects.settings.retentionHelp') }}
            </div>
          </el-form-item>
          <el-form-item :label="t('projects.settings.globalHeaders')">
            <div style="width: 100%">
              <kv-editor
                :model-value="form.global_headers || {}"
                :readonly="!canManage"
                @update:model-value="(v) => { form.global_headers = v }"
              />
              <div class="form-tip">{{ t('projects.settings.globalHeadersHelp') }}</div>
            </div>
          </el-form-item>
          <el-form-item :label="t('projects.settings.fallback')">
            <div style="width: 100%">
              <el-switch
                v-model="fallbackEnabled"
                :disabled="!canManage"
                :active-text="t('projects.settings.enabled')"
                :inactive-text="t('projects.settings.disabled')"
              />
              <div class="form-tip">
                {{ t('projects.settings.fallbackHelp') }}
              </div>
              <template v-if="fallbackEnabled">
                <el-input
                  v-model="fallbackBaseUrl"
                  :disabled="!canManage"
                  placeholder="https://api.example.com/v1"
                  style="max-width: 420px; margin-top: 8px"
                />
                <div style="display: flex; gap: 16px; align-items: center; margin-top: 8px; flex-wrap: wrap">
                  <span>{{ t('projects.settings.timeout') }}</span>
                  <el-input-number v-model="fallbackTimeout" :min="1" :max="30" :disabled="!canManage" size="small" />
                  <span>{{ t('projects.settings.seconds') }}</span>
                </div>
              </template>
            </div>
          </el-form-item>
          <el-form-item :label="t('projects.settings.recordMisses')">
            <div style="width: 100%">
              <el-switch v-model="form.record_misses" :disabled="!canManage" />
              <div class="form-tip">
                {{ t('projects.settings.recordMissesHelp') }}
              </div>
            </div>
          </el-form-item>
          <el-form-item :label="t('projects.settings.corsOrigins')">
            <div style="width: 100%">
              <el-input
                v-model="corsText"
                type="textarea"
                :rows="3"
                :disabled="!canManage"
                placeholder="https://app.example.com&#10;http://localhost:3000"
              />
              <div class="form-tip">
                {{ t('projects.settings.corsHelp') }}
                {{ t('projects.settings.corsHelp2') }}
              </div>
            </div>
          </el-form-item>
        </el-form>
        <!-- 底部操作条（保存配置字段） -->
        <div class="ss-actions" v-if="canManage">
          <span class="ss-actions-tip">
            {{ basicDirtyAdvanced.length ? t('common.unsavedCount', { n: basicDirtyAdvanced.length }) : t('common.noChanges') }}
          </span>
          <el-button size="small" :disabled="basicDirtyAdvanced.length === 0" @click="onResetAdvanced" :icon="RefreshLeft">{{ t('common.action.reset') }}</el-button>
          <el-button size="small" type="primary" :loading="saving" :disabled="basicDirtyAdvanced.length === 0" @click="onSaveAdvanced" :icon="Check">{{ t('common.action.save') }}</el-button>
        </div>

        <!-- 危险操作：去掉顶部标题与说明，保留禁用/删除项的名称与描述 -->
        <div v-if="canDeleteProject" class="mp-danger-zone">
          <div class="dz-item">
            <span class="dz-item-icon" :class="{ 'is-off': form.is_disabled }" aria-hidden="true">
              <el-icon><component :is="form.is_disabled ? VideoPlay : VideoPause" /></el-icon>
            </span>
            <div class="dz-item-body">
              <div class="dz-item-name">{{ form.is_disabled ? t('projects.settings.enableProject') : t('projects.settings.disableProject') }}</div>
              <div class="dz-item-desc">{{ t('projects.settings.disableDesc') }}</div>
            </div>
            <el-button
              :icon="form.is_disabled ? Unlock : Lock"
              :loading="togglingDisable"
              @click="onToggleDisable"
            >{{ form.is_disabled ? t('projects.settings.enabled') : t('projects.settings.disabled') }}</el-button>
          </div>
          <div class="dz-item dz-item--destructive">
            <span class="dz-item-icon is-danger" aria-hidden="true"><el-icon><Delete /></el-icon></span>
            <div class="dz-item-body">
              <div class="dz-item-name">{{ t('projects.settings.deleteProject') }}</div>
              <div class="dz-item-desc">{{ t('projects.settings.deleteDesc') }}</div>
            </div>
            <el-button @click="onDeleteProjectAsk" :icon="Delete">{{ t('common.action.delete') }}</el-button>
          </div>
        </div>
      </el-tab-pane>

      <el-tab-pane :label="t('projects.settings.tabMembers')" name="members" lazy>
        <el-alert
          v-if="!canManageMembers"
          type="info"
          show-icon
          :closable="false"
          :title="t('projects.settings.memberReadonlyTip')"
          style="margin-bottom: 12px"
        />
        <div v-if="canManageMembers" class="member-toolbar">
          <el-button type="primary" :icon="Plus" @click="addMembersVisible = true">
            {{ t('projects.members.add') }}
          </el-button>
          <el-button plain @click="transferDirectVisible = true" :icon="ArrowRight">
            {{ t('projects.members.transfer') }}
          </el-button>
        </div>

        <!--
          列表操作栏：与资源库 / 全局变量 / 调用日志同一套「计数 + 已选 + 批量删除」。
          添加面向"还没加入的人"，收进弹窗；移除作用于眼前这些成员行，留在列表上下文
          里完成。owner 行不可勾选（见下方 selection 列的 selectable）。
        -->
        <div v-if="canManageMembers" class="member-batch-bar">
          <span class="mp-sel">{{ t('projects.members.totalMembers', { n: members.length }) }}</span>
          <!-- 计数可点：弹出来看选了哪些、能单条取消勾选。与资源库/调用日志同一处置 ——
               只显示一个数字的话，选多了想核对得回表格里逐行找。 -->
          <i18n-t keypath="projects.members.selectedMembers" tag="span" class="mp-sel">
            <template #n>
              <el-button
                link
                type="primary"
                :icon="CircleCheck"
                class="member-sel-count"
                :disabled="selectedMemberRows.length === 0"
                @click="memberSelectedVisible = true"
              >{{ selectedMemberRows.length }}</el-button>
            </template>
          </i18n-t>
          <el-button
            link
            type="primary"
            :disabled="selectedMemberRows.length === 0"
            @click="clearMemberSelection"
          >
            <el-icon><Close /></el-icon><span>{{ t('logs.clear') }}</span>
          </el-button>
          <el-button
            :disabled="selectedMemberRows.length === 0"
            :loading="batchRemoving"
            @click="onBatchRemoveMembers"
          >
            <el-icon><Delete /></el-icon><span>{{ t('projects.members.batchRemove') }}</span>
          </el-button>
        </div>

        <el-table
          ref="memberTableRef"
          :data="pagedMembers"
          row-key="user_id"
          stripe
          :empty-text="t('projects.members.empty')"
          @selection-change="onMemberSelectionChange"
        >
          <!-- 多选列（批量移除用）。owner 不可勾选：负责人只能走「转让」，
               后端 remove 接口也会拒绝。row-key 保证翻页保留选中。 -->
          <el-table-column
            v-if="canManageMembers"
            type="selection"
            width="44"
            reserve-selection
            :selectable="isMemberSelectable"
            :resizable="false"
          />
          <!-- 行号列：用 makeRowIndex 让分页下的行号跨页连续（否则每页从 1 重来）。
               列宽 96px 理由见 UserManagementView 主表 # 列注释。 -->
          <el-table-column type="index" label="#" width="96" :index="rowIndex" />
          <el-table-column prop="username" :label="t('projects.members.username')" min-width="120" />
          <el-table-column prop="display_name" :label="t('projects.members.displayName')" min-width="100">
            <template #default="{ row }">
              <span v-if="row.display_name">{{ row.display_name }}</span>
              <span v-else class="member-empty">—</span>
            </template>
          </el-table-column>
          <el-table-column :label="t('projects.members.role')" width="100">
            <template #default="{ row }">
              <el-tag :type="memberRoleTagType(row.role)" size="small">
                {{ memberRoleLabel(row.role) }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column :label="t('projects.members.joinedAt')" prop="joined_at" width="180">
            <template #default="{ row }">
              <span class="member-time" :title="utcTitle(row.joined_at)">{{ formatTime(row.joined_at) }}</span>
            </template>
          </el-table-column>
          <!-- 操作列走全站图标习语（theme.css .mp-ops/.mp-op）：30×30 图标 + tooltip，
               语义色交给 hover（删除红），列宽 160 与 UserManagementView 4 枚图标口径一致。
               曾经的文字 link 按钮 4 个超 400px，330px 固定列宽 + nowrap 会把按钮压变形。 -->
          <el-table-column :label="t('common.actions')" width="160" align="center" class-name="member-actions" v-if="canManageMembers">
            <template #default="{ row }">
              <div v-if="row.role !== 'owner'" class="mp-ops">
                <el-tooltip :content="t('projects.members.makeOwner')" placement="top">
                  <button
                    type="button"
                    class="mp-op"
                    :aria-label="t('projects.members.makeOwner')"
                    @click="onTransferAsk(row)"
                  >
                    <el-icon :size="18"><Star /></el-icon>
                  </button>
                </el-tooltip>
                <el-tooltip v-if="row.role === 'viewer'" :content="t('projects.members.makeMember')" placement="top">
                  <button
                    type="button"
                    class="mp-op"
                    :aria-label="t('projects.members.makeMember')"
                    @click="onSetRole(row, 'member')"
                  >
                    <el-icon :size="18"><User /></el-icon>
                  </button>
                </el-tooltip>
                <el-tooltip v-else :content="t('projects.members.makeViewer')" placement="top">
                  <button
                    type="button"
                    class="mp-op"
                    :aria-label="t('projects.members.makeViewer')"
                    @click="onSetRole(row, 'viewer')"
                  >
                    <el-icon :size="18"><Reading /></el-icon>
                  </button>
                </el-tooltip>
                <el-tooltip v-if="row.role !== 'admin'" :content="t('projects.members.makeAdmin')" placement="top">
                  <button
                    type="button"
                    class="mp-op"
                    :aria-label="t('projects.members.makeAdmin')"
                    @click="onSetRole(row, 'admin')"
                  >
                    <el-icon :size="18"><Key /></el-icon>
                  </button>
                </el-tooltip>
                <el-tooltip v-else :content="t('projects.members.removeAdmin')" placement="top">
                  <button
                    type="button"
                    class="mp-op"
                    :aria-label="t('projects.members.removeAdmin')"
                    @click="onSetRole(row, 'member')"
                  >
                    <el-icon :size="18"><User /></el-icon>
                  </button>
                </el-tooltip>
                <el-tooltip :content="t('projects.members.remove')" placement="top">
                  <button
                    type="button"
                    class="mp-op is-danger"
                    :aria-label="t('projects.members.remove')"
                    @click="onRemoveMemberAsk(row)"
                  >
                    <el-icon :size="18"><Delete /></el-icon>
                  </button>
                </el-tooltip>
              </div>
              <!-- 负责人行只有「转让」一个动作：无可接任者时禁用但 tooltip 仍可触发
                   （原生 button 不加 disabled 属性，用 is-disabled + 点击守卫，AuditLogsView 同款）。 -->
              <div v-else class="mp-ops">
                <el-tooltip
                  :content="transferCandidates.length === 0 ? t('projects.members.noTransferCandidate') : t('projects.members.transferTip')"
                  placement="top"
                >
                  <button
                    type="button"
                    class="mp-op"
                    :class="{ 'is-disabled': transferCandidates.length === 0 }"
                    :aria-label="t('projects.members.makeMember')"
                    :aria-disabled="transferCandidates.length === 0"
                    @click="transferCandidates.length === 0 || onDemoteAsk()"
                  >
                    <el-icon :size="18"><User /></el-icon>
                  </button>
                </el-tooltip>
              </div>
            </template>
          </el-table-column>
        </el-table>

        <el-pagination
          v-model:current-page="memberPage"
          v-model:page-size="memberPageSize"
          :page-sizes="[20, 50, 100, 200]"
          :total="members.length"
          layout="prev, pager, next, sizes, total"
          class="member-pagination"
          @size-change="onMemberSizeChange"
        />
      </el-tab-pane>

      <el-tab-pane v-if="canManage" :label="t('projects.settings.tabAudit')" name="audit" lazy>
        <div class="audit-toolbar">
          <el-select
            v-model="auditFilters.resource_type"
            :placeholder="t('projects.audit.resourcePlaceholder')"
            clearable
            style="width: 140px"
          >
            <el-option :label="t('projects.audit.all')" value="" />
            <el-option :label="t('projects.audit.project')" value="project" />
            <el-option :label="t('audit.resourceApi')" value="api" />
            <el-option :label="t('projects.audit.example')" value="example" />
            <el-option :label="t('projects.audit.directory')" value="directory" />
            <el-option :label="t('projects.audit.environment')" value="environment" />
            <el-option :label="t('projects.audit.member')" value="member" />
            <el-option :label="t('projects.audit.aiGrant')" value="ai_user_grant" />
            <el-option :label="t('projects.audit.dsGrant')" value="ds_grant" />
          </el-select>
          <el-select
            v-model="auditFilters.action"
            :placeholder="t('projects.audit.actionPlaceholder')"
            clearable
            style="width: 120px"
          >
            <el-option :label="t('projects.audit.all')" value="" />
            <el-option :label="t('projects.audit.create')" value="create" />
            <el-option :label="t('projects.audit.update')" value="update" />
            <el-option :label="t('projects.audit.delete')" value="delete" />
            <el-option :label="t('projects.audit.restoreOp')" value="restore" />
            <el-option :label="t('projects.audit.rollback')" value="rollback" />
          </el-select>
          <el-button type="primary" :icon="Search" :loading="auditLoading" @click="onAuditQuery">{{ t('common.action.search') }}</el-button>
          <span class="audit-count" v-if="!auditLoading">
            {{ t('common.count.items', { n: auditTotal }) }}
          </span>
        </div>

        <el-table
          v-loading="auditLoading"
          :data="auditLogs"
          row-key="id"
          :empty-text="t('projects.audit.empty')"
          class="audit-table"
          @expand-change="onAuditExpand"
        >
          <el-table-column type="expand">
            <template #default="{ row }">
              <div class="audit-expand">
                <div v-if="auditExpandingIds[row.id]" v-loading="true" style="min-height: 48px" />
                <audit-diff v-else :before="row.snapshot_before" :after="row.snapshot_after" />
              </div>
            </template>
          </el-table-column>
          <el-table-column :label="t('projects.audit.actor')" width="160">
            <template #default="{ row }">
              <div class="audit-actor-cell">
                <span class="audit-user">{{ row.display_name || row.username }}</span>
                <el-tooltip v-if="row.ai_step_id != null" :content="t('audit.aiBadgeTip')" placement="top">
                  <el-tag size="small" type="primary" effect="plain" class="audit-ai-tag">{{ t('audit.aiBadge') }}</el-tag>
                </el-tooltip>
              </div>
            </template>
          </el-table-column>
          <el-table-column :label="t('projects.audit.action')" width="120">
            <template #default="{ row }">
              <el-tag
                :type="actionTagType(row.action)"
                size="small"
                effect="light"
              >
                {{ actionLabel(row.action) }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column :label="t('projects.audit.resource')" min-width="240">
            <template #default="{ row }">
              <div class="audit-resource-cell">
                <span class="audit-resource">
                  <span class="audit-resource-type">{{ resourceTypeLabel(row.resource_type) }}</span>
                  <button
                    v-if="auditJumpCandidate(row)"
                    type="button"
                    class="audit-resource-name audit-resource-link"
                    :title="t('audit.openResource')"
                    @click.stop="openAuditTarget(row)"
                  >{{ isUuid(row.resource_name) ? formatHashId(row.resource_name) : (row.resource_name || '—') }}</button>
                  <span
                    v-else
                    class="audit-resource-name"
                    :title="row.resource_name || undefined"
                  >{{ isUuid(row.resource_name) ? formatHashId(row.resource_name) : (row.resource_name || '—') }}</span>
                </span>
                <span v-if="changeSummary(row)" class="audit-change-summary">
                  {{ changeSummary(row) }}
                </span>
              </div>
            </template>
          </el-table-column>
          <el-table-column :label="t('projects.audit.time')" width="180">
            <template #default="{ row }">
              <span :title="utcTitle(row.created_at)">{{ formatTime(row.created_at) }}</span>
            </template>
          </el-table-column>
          <el-table-column :label="t('common.actions')" width="100" align="right">
            <template #default="{ row }">
              <el-button
                v-if="canRestoreAudit(row) && canManage"
                link
                type="primary"
                :loading="auditRestoringId === row.id"
                :icon="RefreshLeft"
                @click="onRestoreAuditAsk(row)"
              >
                {{ t('projects.audit.restore') }}
              </el-button>
              <span v-else class="audit-empty">—</span>
            </template>
          </el-table-column>
        </el-table>

        <el-pagination
          v-if="auditTotal > 0"
          v-model:current-page="auditPage"
          :page-size="auditPageSize"
          :total="auditTotal"
          layout="prev, pager, next"
          class="audit-pagination"
          @current-change="loadAuditLogs"
        />
      </el-tab-pane>
      <el-tab-pane v-if="canManage" :label="t('projects.settings.tabTokens')" name="tokens" lazy>
        <div class="member-toolbar token-toolbar">
          <el-button type="primary" size="small" @click="tokenDialogVisible = true" :icon="Key">
            {{ t('projects.tokens.create') }}
          </el-button>
          <el-button size="small" @click="openProjectMcpConfig('')">
            {{ t('projects.tokens.mcpConfigBtn') }}
          </el-button>
          <span class="form-tip">{{ t('projects.tokens.tip') }}</span>
        </div>
        <el-table :data="tokens" stripe :empty-text="t('projects.tokens.empty')">
          <el-table-column prop="name" :label="t('projects.tokens.name')" min-width="140" />
          <el-table-column prop="scopes" :label="t('projects.tokens.scopes')" width="130">
            <template #default="{ row }">
              <el-tag size="small" :type="row.scopes.includes('write') ? 'success' : 'info'">
                {{ row.scopes.includes('write') ? t('projects.tokens.readWrite') : t('projects.tokens.readOnly') }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column :label="t('projects.tokens.expires')" width="150">
            <template #default="{ row }">{{ row.expires_at ? formatTime(row.expires_at) : t('projects.tokens.neverExpires') }}</template>
          </el-table-column>
          <el-table-column :label="t('projects.tokens.status')" width="90">
            <template #default="{ row }">
              <el-tag size="small" :type="row.revoked ? 'danger' : 'success'">
                {{ row.revoked ? t('projects.tokens.revoked') : t('projects.tokens.active') }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column :label="t('common.actions')" width="170" align="right">
            <template #default="{ row }">
              <template v-if="!row.revoked">
                <el-button link type="primary" size="small" @click="openProjectMcpConfig('')">{{ t('projects.tokens.mcpConfigBtn') }}</el-button>
                <el-button class="mp-icon-danger" link size="small" @click="onRevokeToken(row)" :icon="Close">{{ t('projects.tokens.revoke') }}</el-button>
              </template>
            </template>
          </el-table-column>
        </el-table>
        <el-alert
          v-if="newTokenRaw"
          type="success"
          :closable="false"
          show-icon
          style="max-width: 860px; margin-top: 12px"
        >
          <template #title>{{ t('projects.tokens.createdTitle') }}</template>
          <template #default>
            <code class="token-raw">{{ newTokenRaw }}</code>
            <el-button link type="primary" size="small" @click="copyTokenRaw" :icon="CopyDocument">{{ t('projects.tokens.copy') }}</el-button>
            <el-button link type="primary" size="small" @click="openProjectMcpConfig(newTokenRaw)">{{ t('projects.tokens.mcpConfigBtn') }}</el-button>
          </template>
        </el-alert>
        <McpConfigDialog
          :model-value="projectMcpConfigOpen"
          token-kind="smp"
          :token-value="projectMcpTokenValue"
          :project-code="form.code"
          @update:model-value="onProjectMcpConfigVisibilityChange"
        />
      </el-tab-pane>
      <el-tab-pane v-if="isProjectMember" :label="t('projects.settings.tabDatasource')" name="datasources" lazy>
        <project-datasource-tab
          :project-id="projectId"
          :readonly="!canManage"
        />
      </el-tab-pane>
    </el-tabs>
    </section>

    <el-dialog v-model="tokenDialogVisible" :title="t('projects.tokens.dialogTitle')" width="440px">
      <el-form :model="tokenForm" label-width="80px">
        <el-form-item :label="t('projects.columns.name')">
          <el-input v-model="tokenForm.name" :placeholder="t('projects.tokens.namePlaceholder')" maxlength="100" />
        </el-form-item>
        <el-form-item :label="t('projects.tokens.scopes')">
          <el-radio-group v-model="tokenForm.scopes">
            <el-radio-button value="read">{{ t('projects.tokens.scopeRead') }}</el-radio-button>
            <el-radio-button value="write">{{ t('projects.tokens.scopeWrite') }}</el-radio-button>
          </el-radio-group>
        </el-form-item>
        <el-form-item :label="t('projects.tokens.validity')">
          <el-select v-model="tokenForm.expires_days" :placeholder="t('projects.tokens.neverExpires')" clearable style="width: 100%">
            <!-- value 用 '' 而不是 null：EP 的 el-option value 类型声明不含 null，
                 传 null 会在控制台报 type check 警告。'' 同时是 el-select clearable
                 清除时 emit 的默认值（EP valueOnClear 默认 ''），哨兵天然对齐。 -->
            <el-option :label="t('projects.tokens.neverExpires')" value="" />
            <el-option :label="t('projects.tokens.days30')" :value="30" />
            <el-option :label="t('projects.tokens.days90')" :value="90" />
            <el-option :label="t('projects.tokens.days365')" :value="365" />
          </el-select>
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="tokenDialogVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
        <el-button type="primary" :loading="tokenCreating" @click="onCreateToken" :icon="Plus">{{ t('common.action.create') }}</el-button>
      </template>
    </el-dialog>

    <!-- 添加成员：搜索 + 未加入成员列表 + 复选批量添加（候选由后端排除已加入者） -->
    <AddMembersDialog
      v-model="addMembersVisible"
      :project-id="projectId"
      @added="loadMembers"
    />

    <!-- 已选成员：点操作栏计数打开，可核对、可单条取消选择（与资源库/调用日志同一处置）。
         这里的「移除」只把该行移出选中集合，不会移除成员。 -->
    <el-dialog v-model="memberSelectedVisible" :title="t('projects.members.selectedTitle')" width="820px">
      <el-table :data="selectedMemberRows" :empty-text="t('projects.members.selectedEmpty')" max-height="360">
        <el-table-column type="index" label="#" width="64" />
        <el-table-column prop="username" :label="t('projects.members.username')" min-width="140" />
        <el-table-column prop="display_name" :label="t('projects.members.displayName')" min-width="120">
          <template #default="{ row }">
            <span v-if="row.display_name">{{ row.display_name }}</span>
            <span v-else class="member-empty">—</span>
          </template>
        </el-table-column>
        <el-table-column :label="t('projects.members.role')" width="110">
          <template #default="{ row }">
            <el-tag :type="memberRoleTagType(row.role)" size="small">{{ memberRoleLabel(row.role) }}</el-tag>
          </template>
        </el-table-column>
        <el-table-column :label="t('projects.members.joinedAt')" width="170">
          <template #default="{ row }">
            <span :title="utcTitle(row.joined_at)">{{ formatTime(row.joined_at) }}</span>
          </template>
        </el-table-column>
        <el-table-column :label="t('common.actions')" width="126" align="right">
          <template #default="{ row }">
            <el-button class="mp-icon-danger" link size="small" :icon="Delete" @click="unselectMember(row.user_id)">
              {{ t('projects.members.unselect') }}
            </el-button>
          </template>
        </el-table-column>
      </el-table>
      <template #footer>
        <el-button :icon="Close" @click="clearMemberSelection">{{ t('logs.clear') }}</el-button>
        <el-button type="primary" :icon="Close" @click="memberSelectedVisible = false">{{ t('common.action.close') }}</el-button>
      </template>
    </el-dialog>

        <!-- 直接指定用户名转让（非成员自动先加入，一步完成） -->
    <el-dialog v-model="transferDirectVisible" :title="t('projects.members.transfer')" width="440px">
      <el-autocomplete
        v-model="transferDirectName"
        :fetch-suggestions="queryUsers"
        :trigger-on-focus="true"
        value-key="username"
        :placeholder="t('projects.members.transferPlaceholder')"
        style="width: 100%"
      >
        <template #default="{ item }">
          <div class="user-suggest">
            <span class="us-name">{{ item.username }}</span>
            <span v-if="item.display_name" class="us-display">{{ item.display_name }}</span>
          </div>
        </template>
      </el-autocomplete>
      <template #footer>
        <el-button @click="transferDirectVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
        <el-button type="primary" :loading="transferring" @click="onTransferDirect" :icon="ArrowRight">{{ t('projects.members.transfer') }}</el-button>
      </template>
    </el-dialog>

    <!-- 负责人主动让位：必须选一位成员接任，保证项目始终有负责人 -->
    <el-dialog v-model="transferDialogVisible" :title="t('projects.members.transferDialogTitle')" width="440px">      <p style="margin: 0 0 12px; color: var(--mp-color-text-regular); font-size: 13.5px">
        {{ t('projects.members.transferDialogText') }}
      </p>
      <el-select
        v-model="transferTargetId"
        :placeholder="t('projects.members.transferPlaceholder')"
        style="width: 100%"
      >
        <el-option
          v-for="m in transferCandidates"
          :key="m.user_id"
          :value="m.user_id"
          :label="m.display_name || m.username || String(m.user_id)"
        />
      </el-select>
      <template #footer>
        <el-button @click="transferDialogVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
        <el-button
          type="primary"
          :icon="ArrowRight"
          :loading="transferring"
          :disabled="transferTargetId == null"
          @click="onTransferConfirm"
        >
          {{ t('projects.members.confirmTransfer') }}
        </el-button>
      </template>
    </el-dialog>
    <!-- 删除项目：二次确认（输入项目名称防误触） -->
    <el-dialog v-model="deleteDialogVisible" :title="t('projects.settings.deleteProject')" width="440px" :show-close="true">
      <div class="delete-confirm">
        <p class="delete-confirm-text">
          {{ t('projects.settings.deleteConfirmText', { name: form.name }) }}
        </p>
        <el-input
          v-model="deleteConfirmName"
          :placeholder="t('projects.settings.deleteConfirmPlaceholder', { name: form.name || t('projects.settings.projectName') })"
          clearable
          @keyup.enter="onDeleteProjectConfirm"
        />
      </div>
      <template #footer>
        <el-button @click="deleteDialogVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
        <el-button type="primary" :icon="Delete" :disabled="!deleteConfirmed" @click="onDeleteProjectConfirm">
          {{ t('projects.settings.deleteConfirm') }}
        </el-button>
      </template>
    </el-dialog>
  </app-shell>
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { ElMessage, ElMessageBox } from 'element-plus'
import {
  canManageProjectSettings,
  canViewProjectAudit,
  isProjectMember as isMemberOfProject,
  type ProjectPermissionInput,
} from '@/utils/guestAccess'
import { ArrowRight, Check, CircleCheck, Close, CopyDocument, Delete, Key, Lock, Plus, Reading, RefreshLeft, Search, Star, Unlock, User, VideoPause, VideoPlay } from '@/components/icons'

import AppShell from '@/components/AppShell.vue'
import AddMembersDialog from '@/components/AddMembersDialog.vue'
import AuditDiff from '@/components/AuditDiff.vue'
import ProjectDatasourceTab from '@/components/ProjectDatasourceTab.vue'
import KvEditor from '@/components/workbench/KvEditor.vue'
import { confirmAction } from '@/utils/confirm'
import {
  deleteProject,
  updateProject,
  type Project,
} from '@/api/projects'
import { invalidateProjectCache, loadProjectShared } from '@/utils/projectLoader'
import {
  onAssistantApplied,
  shouldRefreshProjectDetail,
  type AssistantAppliedDetail,
} from '@/utils/assistantApplied'
import {
  batchRemoveMembers,
  listMembers,
  removeMember,
  setMemberRole,
  transferOwner,
  type ProjectMember,
} from '@/api/members'
import { searchUsers, type UserBrief } from '@/api/auth'
import { fetchAuditLogs, restoreAuditLog, type AuditLogEntry } from '@/api/audit'
import {
  createProjectToken,
  listProjectTokens,
  revokeProjectToken,
  type ProjectToken,
} from '@/api/project-tokens'
import McpConfigDialog from '@/components/common/McpConfigDialog.vue'
import { snapshotPayloadEqual, summarizeAuditDiff } from '@/utils/auditDiff'
import {
  auditActionLabelKey,
  auditResourceTypeLabelKey,
  canRestoreAuditEntry,
  normalizeActionKind,
  resolveAuditJumpCandidate,
  resolveAuditJumpTarget,
  type AuditJumpTarget,
} from '@/utils/auditHelpers'
import { globalSearch } from '@/api/search'
import { listFakerLocales, type FakerLocale } from '@/api/template'
import { defaultFakerLocale } from '@/api/projects'
import {
  fakerLocaleDeprecated,
  fakerLocaleLabel,
  fakerLocaleLabelOf,
  filterFakerLocales,
  matchFakerLocale,
} from '@/utils/fakerLocale'
import { copyToClipboard } from '@/utils/clipboard'
import { formatTime, utcTitle } from '@/utils/datetime'
import { escapeHtmlFull } from '@/utils/highlight'
import { makeRowIndex } from '@/utils/rowIndex'
import { formatHashId, isUuid } from '@/utils/shortId'
import { useAuthStore } from '@/stores/auth'
import { useAssistantOverlay } from '@/composables/useAssistantOverlay'

const route = useRoute()
const router = useRouter()
const { t, locale } = useI18n()
const auth = useAuthStore()
const projectId = computed(() => String(route.params.id || ''))

type ProjectTab = 'basic' | 'advanced' | 'members' | 'audit' | 'tokens' | 'datasources'
const activeTab = ref<ProjectTab>('basic')
/*
 * 全部 Tab 锁一屏：高级设置是长表单，成员/变更历史/
 * API 令牌是表格，数据源是卡片列表，基本信息在极矮视口下也会超出；统一由
 * Tab 内容区自身滚动。
 */
/* 共享滚动容器的复位锚点（见下方 watch）：多个 Tab 共用同一个
   .el-tabs__content，切换时要把它滚回顶部，否则会串用上一个 Tab 的位置。 */
const rootRef = ref<HTMLElement | null>(null)
const loading = ref(false)
const saving = ref(false)

/* ---------- 日志保留期 ----------
 *
 * 数据模型仍是 `log_retention_days: number | null`（NULL=永久保留），但控件从
 * 「固定档位下拉」换成「任意天数输入框 + 永久保留勾选」，因为合规要求常是
 * 「N 天」这种非档位值（90 / 180 / 365 常见，45 / 120 / 1000 也会出现）。
 *
 * 为什么用两个 computed 而不是直接绑 form：
 * el-input-number 不能绑 null（会 NaN/告警），而「永久保留」在数据层就是
 * null。拆成 number 输入 + boolean 勾选两个视图，中间做一次映射，
 * form 里始终只存后端认识的形态。
 */
const DEFAULT_RETENTION_DAYS = 30

const form = reactive<Partial<Project>>({
  code: '',
  name: '',
  description: '',
  is_public: false,
  is_disabled: false,
  global_headers: {},
  cors_origins: [],
  fallback_upstream: null,
  record_misses: false,
  // 30 天：与后端 ProjectCreate.log_retention_days 的默认值一致
  // （新建项目 → 后端落库 30；此处只是让「加载前」也不闪空）
  log_retention_days: DEFAULT_RETENTION_DAYS,
  faker_locale: '',
})

const retentionForever = computed({
  get: () => form.log_retention_days == null,
  set: (v: boolean) => {
    if (v) form.log_retention_days = null
    // 从「永久保留」切回来时给个可用值；用 30 而不是最小值 1：
    // 1 天等于「日志一进来就被判过期」，几乎必然是误操作。
    else if (form.log_retention_days == null) form.log_retention_days = DEFAULT_RETENTION_DAYS
  },
})
const retentionDays = computed({
  get: () => form.log_retention_days ?? undefined,
  set: (v: number | undefined) => { form.log_retention_days = v ?? null },
})
// 未命中透传：用独立开关 + 字段，保存时组装成 fallback_upstream 对象。
const fallbackEnabled = computed({
  get: () => !!form.fallback_upstream?.enabled,
  set: (v: boolean) => {
    form.fallback_upstream = {
      enabled: v,
      base_url: form.fallback_upstream?.base_url || '',
      timeout_s: form.fallback_upstream?.timeout_s || 10,
      headers: form.fallback_upstream?.headers || {},
      allow_private: form.fallback_upstream?.allow_private || false,
    }
  },
})
const fallbackBaseUrl = computed({
  get: () => form.fallback_upstream?.base_url || '',
  set: (v: string) => {
    form.fallback_upstream = {
      enabled: form.fallback_upstream?.enabled || false,
      base_url: v,
      timeout_s: form.fallback_upstream?.timeout_s || 10,
      headers: form.fallback_upstream?.headers || {},
      allow_private: form.fallback_upstream?.allow_private || false,
    }
  },
})
const fallbackTimeout = computed({
  get: () => form.fallback_upstream?.timeout_s || 10,
  set: (v: number | undefined) => {
    form.fallback_upstream = {
      enabled: form.fallback_upstream?.enabled || false,
      base_url: form.fallback_upstream?.base_url || '',
      timeout_s: v ?? 10,
      headers: form.fallback_upstream?.headers || {},
      allow_private: form.fallback_upstream?.allow_private || false,
    }
  },
})
/* 加载时的原始值：保存前对比可见性是否变更 */
const orig = reactive({ is_public: false })

/* ---------- 基本信息「未保存改动」：服务端快照 + 逐字段对比 ----------
 *
 * 与系统设置的 drafts 中间层不同，本页 form 直接绑定控件，故用「服务端快照 +
 * 逐字段对比」判脏（参照 ApiDetailView 的 savedBasicSnapshot）。但**不用它的
 * JSON.stringify(form) 全量对比**——底部操作条的 tip / 按钮 disabled 需实时
 * 反映脏状态，全量序列化会在每次击键时重算（ApiDetailView:530-531 踩过此坑），
 * 故改为逐字段轻量 computed（身份字段 === + global_headers 浅比），与系统设置
 * dirtyOf(g).length（逐项比、computed、同驱 tip 与 disabled）同思路。
 *
 * 归一化陷阱：global_headers 比前须 null→{} 且丢空 key 行（KvEditor 会丢空 key）；
 * log_retention_days 把 undefined 归一成 null（el-input-number 清空给 undefined）。 */
type BasicSnap = {
  name: string
  description: string
  is_public: boolean
  faker_locale: string
  log_retention_days: number | null
  global_headers: Record<string, string>
  cors_origins: string[]
  fallback_enabled: boolean
  fallback_base_url: string
  fallback_timeout_s: number
  fallback_allow_private: boolean
  record_misses: boolean
}
/** global_headers 归一：null→{}、丢空 key 行，保证「空表」与 null 判为相等 */
function normHeaders(h: Record<string, string> | null | undefined): Record<string, string> {
  const out: Record<string, string> = {}
  for (const k in (h || {})) if (k) out[k] = (h as Record<string, string>)[k]
  return out
}
/** global_headers 浅比（一层 Record<string,string>，比较 key 集合与各值） */
function headersEqual(
  a: Record<string, string> | null | undefined,
  b: Record<string, string> | null | undefined,
): boolean {
  const na = normHeaders(a)
  const nb = normHeaders(b)
  const ka = Object.keys(na)
  if (ka.length !== Object.keys(nb).length) return false
  return ka.every((k) => na[k] === nb[k])
}
/** 从当前 form 抓一份归一化快照（加载后 / 保存成功后写入 savedBasic） */
function snapBasic(): BasicSnap {
  return {
    name: form.name || '',
    description: form.description || '',
    is_public: !!form.is_public,
    faker_locale: form.faker_locale || '',
    log_retention_days: form.log_retention_days ?? null,
    global_headers: normHeaders(form.global_headers),
    cors_origins: [...(form.cors_origins || [])],
    fallback_enabled: !!form.fallback_upstream?.enabled,
    fallback_base_url: form.fallback_upstream?.base_url || '',
    fallback_timeout_s: form.fallback_upstream?.timeout_s || 10,
    fallback_allow_private: !!form.fallback_upstream?.allow_private,
    record_misses: !!form.record_misses,
  }
}
/** 基本信息快照；loadProject / onSave 成功后刷新为基准 */
const savedBasic = ref<BasicSnap>(snapBasic())
/** 基本信息 Tab 改动过的身份字段 key，length 即「N 项未保存」（仅计数；将来展示时按 key 翻译） */
const basicDirtyBasic = computed<string[]>(() => {
  const s = savedBasic.value
  const out: string[] = []
  if ((form.name || '') !== s.name) out.push('name')
  if ((form.description || '') !== s.description) out.push('description')
  if (!!form.is_public !== s.is_public) out.push('visibility')
  return out
})
/** 高级设置 Tab 改动过的配置字段 key（同上，仅计数） */
const basicDirtyAdvanced = computed<string[]>(() => {
  const s = savedBasic.value
  const out: string[] = []
  if ((form.faker_locale || '') !== s.faker_locale) out.push('faker_locale')
  if ((form.log_retention_days ?? null) !== s.log_retention_days) out.push('log_retention_days')
  if (!headersEqual(form.global_headers, s.global_headers)) out.push('global_headers')
  if ((form.cors_origins || []).join('\n') !== s.cors_origins.join('\n')) out.push('cors_origins')
  if (!!form.fallback_upstream?.enabled !== s.fallback_enabled) out.push('fallback_enabled')
  if ((form.fallback_upstream?.base_url || '') !== s.fallback_base_url) out.push('fallback_base_url')
  if ((form.fallback_upstream?.timeout_s || 10) !== s.fallback_timeout_s) out.push('fallback_timeout_s')
  if (!!form.fallback_upstream?.allow_private !== s.fallback_allow_private) out.push('fallback_allow_private')
  if (!!form.record_misses !== s.record_misses) out.push('record_misses')
  return out
})
/** 基本信息 Tab：丢弃改动，还原 3 个身份字段为服务端原始态 */
function onResetBasic() {
  const s = savedBasic.value
  form.name = s.name
  form.description = s.description
  form.is_public = s.is_public
}
/** 高级设置 Tab：丢弃改动，还原 3 个配置字段为服务端原始态 */
function onResetAdvanced() {
  const s = savedBasic.value
  form.faker_locale = s.faker_locale
  form.log_retention_days = s.log_retention_days
  // 拷贝而非直接引用：避免 form 与快照共享同一对象，后续编辑相互污染
  form.global_headers = { ...s.global_headers }
  form.cors_origins = [...s.cors_origins]
  form.fallback_upstream = s.fallback_enabled
    ? {
        enabled: true,
        base_url: s.fallback_base_url,
        timeout_s: s.fallback_timeout_s,
        headers: form.fallback_upstream?.headers || {},
        allow_private: s.fallback_allow_private,
      }
    : null
  form.record_misses = s.record_misses
}

/* ---------- 假数据语言（faker_locale） ----------
 *
 * 93 个 locale 的下拉。两个要点决定了这个控件长什么样：
 *
 * 1. **收起态必须带代码**：da_DK 与 dk_DK 的中文名都是「丹麦语」，
 *    只显示 label 时用户分不清自己选中的是哪个。所以选中后显示
 *    「丹麦语 · dk_DK」。
 * 2. **搜索要能匹配三个字段**：中文名（德语）、代码（de）、
 *    自称（Deutsch）—— 用户三种都会试，只匹配一种会让另外两种「像是坏了」。
 */
const localeOptions = ref<FakerLocale[]>([])
const localesLoading = ref(false)
/** el-select 的搜索词。**不用 filter-method**，因为要「命中高亮」：
   filter-method 只能决定留不留，拦不住"哪个字段命中"。 */
const localeQuery = ref('')

async function loadFakerLocales() {
  localesLoading.value = true
  try {
    const { data } = await listFakerLocales()
    localeOptions.value = data.locales ?? []
    // 后端给了 default；存量项目若拿到空值（极老数据）兜到它
    if (!form.faker_locale) form.faker_locale = data.default || defaultFakerLocale()
  } catch {
    localeOptions.value = []
    ElMessage.warning(t('projects.settings.fakerLoadFailed'))
  } finally {
    localesLoading.value = false
  }
}

/**
 * 折叠态显示名：从**全量**列表按 code 解析当前语言名。
 *
 * ⚠️ 不能直接用 el-select `#label` 插槽给的 `label`：首屏选项列表还没加载时
 * 它找不到 option，会把 `label` 回落成 `value`；模板再渲染 `value` 就变成
 * 「ja_JP ja_JP」。找不到时返回空串，只显示一次代码。
 */
function selectedLocaleLabel(code: string): string {
  return fakerLocaleLabelOf(localeOptions.value, code)
}

/** 搜索过滤/排序：判据在 `utils/fakerLocale`（中英名、代码、自称四类都可搜）。 */
const filteredLocales = computed(() =>
  filterFakerLocales(localeOptions.value, localeQuery.value),
)

/**
 * el-select 的 filter-method：**只用它把搜索词取出来**，过滤由
 * `filteredLocales` + `v-for` 完成。
 *
 * ⚠️ 两个坑（都实测踩过）：
 *
 * 1. **不能靠 v-model 拿搜索词**：el-select 的 filterable 内部维护自己的
 *    query，`@change` 抛出来的是**选中的值**不是搜索词。绑一个本地 ref
 *    到 v-model 上会得到永远为空的 computed —— 症状是「搜『德语』能筛出
 *    4 条（那是 el-select 自带的 label 过滤），搜『de』却把 93 条全放出来」。
 *
 * 2. **不能指望 filterMethod 的返回值**：查 element-plus 的
 *    `useSelect.mjs`，调用是 `props.filterMethod(val)` —— **返回值被丢弃**，
 *    它只是个 void 通知。返回过滤数组不会有任何效果（实测：93 项恒定不变）。
 *    所以真正决定显示哪些的是 `v-for` 绑的 `filteredLocales`。
 */
function onLocaleFilter(query: string): void {
  localeQuery.value = query ?? ''
}

/** 转义后包一层 <mark>，避免用户输入被当成 HTML（v-html 是有风险的）。 */
function highlightMatch(label: string, query: string): string {
  const safe = escapeHtmlFull(label)
  const q = query.trim()
  if (!q) return safe
  const escapedQ = escapeHtmlFull(q)
  const idx = safe.toLowerCase().indexOf(escapedQ.toLowerCase())
  if (idx < 0) return safe
  return (
    safe.slice(0, idx)
    + '<mark>' + safe.slice(idx, idx + escapedQ.length) + '</mark>'
    + safe.slice(idx + escapedQ.length)
  )
}

/** 下拉打开时兜底重试（首次加载在 onMounted；失败后用户再点开可重拉）。 */
function onLocaleDropdownToggle(visible: boolean) {
  if (visible && localeOptions.value.length === 0) void loadFakerLocales()
}

const members = ref<ProjectMember[]>([])
/** 添加成员弹窗（搜索 + 多选批量添加；候选由后端排除已加入者） */
const addMembersVisible = ref(false)
/** 批量移除进行中：与行内单条操作分开，避免 loading 互相抢占 */
const batchRemoving = ref(false)
/** 表格多选快照：翻页后只存 id 取不到行数据；row-key="user_id" 保证跨页保留选中 */
const selectedMemberRows = ref<ProjectMember[]>([])
const memberTableRef = ref<{
  clearSelection?: () => void
  toggleRowSelection?: (row: unknown, selected?: boolean) => void
} | null>(null)
/** 已选成员弹窗：点操作栏计数打开（与资源库/调用日志同一处置） */
const memberSelectedVisible = ref(false)

/** 角色标签：主表与「已选成员」弹窗必须同一套文案/配色（同一个东西两种写法会让人以为是两个字段） */
function memberRoleLabel(role: string) {
  return role === 'owner'
    ? t('projects.members.owner')
    : role === 'viewer'
      ? t('projects.members.viewer')
      : role === 'admin'
        ? t('projects.members.admin')
        : t('projects.members.member')
}
function memberRoleTagType(role: string): 'success' | 'warning' | 'danger' | 'info' {
  return role === 'owner'
    ? 'success'
    : role === 'viewer'
      ? 'warning'
      : role === 'admin'
        ? 'danger'
        : 'info'
}

/**
 * 从「已选成员」弹窗里单条取消勾选。
 * ⚠️ 必须调 toggleRowSelection：表格带 row-key + reserve-selection，翻页回来会按
 * key 恢复选中；只改本地快照的话，那行下次翻回来又变成勾选态（同资源库）。 */
function unselectMember(userId: string) {
  selectedMemberRows.value = selectedMemberRows.value.filter((r) => r.user_id !== userId)
  memberTableRef.value?.toggleRowSelection?.(
    members.value.find((r) => r.user_id === userId),
    false,
  )
}

function onMemberSelectionChange(rows: ProjectMember[]) {
  selectedMemberRows.value = rows
}
/** owner 只能走「转让」，不能勾选移除（后端 remove 接口同样拒绝） */
function isMemberSelectable(row: ProjectMember) {
  return row.role !== 'owner'
}
function clearMemberSelection() {
  memberSelectedVisible.value = false
  selectedMemberRows.value = []
  memberTableRef.value?.clearSelection?.()
}

/* 成员列表前端分页（项目内成员量小，一次拉全量再切片；转让选接任人用全量不受影响） */
const memberPage = ref(1)
const memberPageSize = ref(20)
const pagedMembers = computed(() => {
  const start = (memberPage.value - 1) * memberPageSize.value
  return members.value.slice(start, start + memberPageSize.value)
})
/** # 列行号：把 el-table 的页内下标换算成跨页连续的全局行号 */
const rowIndex = makeRowIndex(
  () => memberPage.value,
  () => memberPageSize.value,
)
/** 切换每页条数后从第一页看 */
function onMemberSizeChange() {
  memberPage.value = 1
}

/**
 * 项目设置（基本信息 / 高级 / 数据源 / API 令牌）：owner、项目管理员
 * （members 名单里 role=admin）或平台管理员可改，对齐后端 require_project_admin。
 */
const permissionInput = computed<ProjectPermissionInput>(() => ({
  isAdmin: !!(auth.user?.is_super_admin ?? auth.user?.is_admin),
  userId: auth.user?.id ?? null,
  ownerId: form.owner_id ?? null,
  members: members.value,
}))

const canManage = computed(() => canManageProjectSettings(permissionInput.value))

/** 成员管理：与设置同口径（后端 require_project_admin）。 */
const canManageMembers = computed(() => canManage.value)

/** 访客与成员判断（showApplyCard 依赖）。 */
const canEditContent = computed(() => canViewProjectAudit(permissionInput.value))

/** 数据源 tab 可见：真实成员（含 viewer）；访客直输 URL 时藏。 */
const isProjectMember = computed(() => isMemberOfProject(permissionInput.value))

/** 删除项目仅 owner / 平台管理员可见（后端 require_owner）。 */
const canDeleteProject = computed(() => {
  const u = auth.user
  if (!u) return false
  if (u.is_super_admin ?? u.is_admin) return true
  return form.owner_id != null && form.owner_id === u.id
})

/** 跨域来源 textarea <-> string[]（一行一个；空行忽略） */
const corsText = computed({
  get: () => (form.cors_origins || []).join('\n'),
  set: (v: string) => {
    form.cors_origins = v.split('\n').map((s) => s.trim()).filter(Boolean)
  },
})

const auditLogs = ref<AuditLogEntry[]>([])
const auditLoading = ref(false)
const auditTotal = ref(0)
const auditPage = ref(1)
const auditPageSize = 20
const auditFilters = reactive({
  resource_type: '',
  action: '',
})

async function loadProject(force = false) {
  loading.value = true
  try {
    const data = await loadProjectShared(projectId.value, { force })
    Object.assign(form, data)
    if (!form.global_headers) form.global_headers = {}
    if (!form.cors_origins) form.cors_origins = []
    // 存量项目可能拿到空值（老数据 / 后端回退），兜到默认语言，
    // 免得下拉显示空白、用户以为没设置
    if (!form.faker_locale) form.faker_locale = defaultFakerLocale()
    orig.is_public = !!data.is_public
    savedBasic.value = snapBasic()
  } catch {
    /* 拦截器已提示 */
  } finally {
    loading.value = false
  }
}

async function loadMembers() {
  try {
    const res = await listMembers(projectId.value)
    members.value = res.data
    // 当前页因移除变空时自动退一页（第一页除外）
    if (pagedMembers.value.length === 0 && memberPage.value > 1) {
      memberPage.value -= 1
    }
  } catch {
    /* 拦截器已提示 */
  }
}

async function onSaveBasic() {
  if (!canManage.value) return
  // 高危变更先确认。私有转公开 → 全站登录用户可读可导出。
  if (!orig.is_public && form.is_public) {
    try {
      await ElMessageBox.confirm(
        t('projects.settings.publicConfirm'),
        t('projects.settings.highRiskTitle'),
        { type: 'warning', confirmButtonText: t('projects.settings.confirmSave'), cancelButtonText: t('common.action.cancel') },
      )
    } catch { return }
  }
  saving.value = true
  const submittedBasic = {
    name: form.name || '',
    description: form.description || '',
    is_public: !!form.is_public,
  }
  try {
    // 只提交身份字段；后端部分更新（exclude_unset），配置字段不被触碰。
    await updateProject(projectId.value, {
      name: form.name,
      description: form.description,
      ...(canDeleteProject.value ? { is_public: form.is_public } : {}),
    })
    orig.is_public = submittedBasic.is_public
    // 仅回写本次提交的身份字段，绝不覆盖「高级设置」Tab 未保存草稿的基线
    savedBasic.value = {
      ...savedBasic.value,
      ...submittedBasic,
    }
    ElMessage.success(t('projects.settings.saved'))
  } catch {
    /* 拦截器已提示 */
  } finally {
    saving.value = false
  }
}

async function onSaveAdvanced() {
  if (!canManage.value) return
  saving.value = true
  const submittedFakerLocale = form.faker_locale || defaultFakerLocale()
  const submittedFallbackEnabled = !!form.fallback_upstream?.enabled
  const submittedFallbackBaseUrl = submittedFallbackEnabled ? (form.fallback_upstream?.base_url || '').trim() : ''
  const submittedFallbackTimeoutS = submittedFallbackEnabled ? (form.fallback_upstream?.timeout_s || 10) : 10
  const submittedFallbackAllowPrivate = submittedFallbackEnabled ? !!form.fallback_upstream?.allow_private : false
  const submittedAdvanced = {
    faker_locale: submittedFakerLocale,
    log_retention_days: form.log_retention_days ?? null,
    global_headers: normHeaders(form.global_headers),
    cors_origins: [...(form.cors_origins || [])],
    fallback_enabled: submittedFallbackEnabled,
    fallback_base_url: submittedFallbackBaseUrl,
    fallback_timeout_s: submittedFallbackTimeoutS,
    fallback_allow_private: submittedFallbackAllowPrivate,
    record_misses: !!form.record_misses,
  }
  try {
    // 只提交配置字段；后端部分更新，身份字段不被触碰。
    await updateProject(projectId.value, {
      faker_locale: submittedFakerLocale,
      log_retention_days: form.log_retention_days ?? null,
      // ⚠️ global_headers 传 {} = 清空（用户删空即为意图）；「不传」才保留，这里总传当前值。
      global_headers: form.global_headers || {},
      cors_origins: form.cors_origins || [],
      fallback_upstream: submittedFallbackEnabled
        ? {
            enabled: true,
            base_url: submittedFallbackBaseUrl,
            timeout_s: submittedFallbackTimeoutS,
            headers: form.fallback_upstream?.headers || {},
            allow_private: submittedFallbackAllowPrivate,
          }
        : null,
      record_misses: !!form.record_misses,
    })
    if (!form.faker_locale) form.faker_locale = submittedFakerLocale
    if (!submittedFallbackEnabled) {
      form.fallback_upstream = null
    } else if (form.fallback_upstream) {
      form.fallback_upstream.base_url = submittedFallbackBaseUrl
      form.fallback_upstream.timeout_s = submittedFallbackTimeoutS
      form.fallback_upstream.allow_private = submittedFallbackAllowPrivate
    }
    // 仅回写本次提交的配置字段，保留「基本设置」Tab 未保存草稿的脏状态
    savedBasic.value = {
      ...savedBasic.value,
      ...submittedAdvanced,
    }
    ElMessage.success(t('projects.settings.saved'))
  } catch {
    /* 拦截器已提示 */
  } finally {
    saving.value = false
  }
}

/**
 * 转让对话框的取数函数：cb 接受候选数组；
 * 失败时回 []，让下拉里显示"暂无候选"而不是把页面带崩。
 * ⚠️ 这个下拉**不能**过滤已加入成员：接任人本来就该从现有成员/任意用户里选。
 */
async function queryUsers(
  q: string,
  cb: (items: UserBrief[]) => void,
) {
  try {
    const res = await searchUsers(q || '', 10)
    cb(res.data)
  } catch {
    cb([])
  }
}

/* 成员/访客互转 */
async function onSetRole(row: ProjectMember, role: 'member' | 'viewer' | 'admin') {
  if (!canManage.value) return
  const label = role === 'viewer'
    ? t('projects.members.roleViewer')
    : role === 'admin' ? t('projects.members.roleAdmin') : t('projects.members.roleMember')
  const ok = await confirmAction(
    t('projects.members.confirmRole', { name: row.username, role: label }),
    t('projects.members.roleConfirmTitle'),
  )
  if (!ok) return
  await setMemberRole(projectId.value, row.user_id, role)
  ElMessage.success(t('projects.members.roleUpdated'))
  await loadMembers()
}

async function onRemoveMemberAsk(row: ProjectMember) {
  if (!canManage.value) return
  const ok = await confirmAction(
    t('projects.members.confirmRemove', { name: row.username }),
    t('projects.members.removeConfirmTitle'),
  )
  if (ok) await onRemoveMember(row)
}
async function onRemoveMember(row: ProjectMember) {
  try {
    await removeMember(projectId.value, row.user_id)
    ElMessage.success(t('projects.members.removed'))
    // reserve-selection 会保留已不存在的行：不清选中，计数与后续批量请求都会带上幽灵行
    clearMemberSelection()
    await loadMembers()
  } catch {
    /* 拦截器已提示 */
  }
}

/** 可接任负责人的候选（除负责人外的所有成员） */
const transferCandidates = computed(() =>
  members.value.filter(m => m.role !== 'owner'),
)
const transferDialogVisible = ref(false)
const transferTargetId = ref<string | null>(null)
const transferring = ref(false)

/** 成员行「设为负责人」：二次确认后直接转让，原负责人自动变成员 */
async function onTransferAsk(row: ProjectMember) {
  const ok = await confirmAction(
    t('projects.members.transferConfirm', { name: row.username }),
    t('projects.members.transferTitle'),
  )
  if (!ok) return
  await doTransfer(row.user_id)
}

/** 负责人行「设为成员」：必须先选接任者 */
function onDemoteAsk() {
  if (transferCandidates.value.length === 0) return
  transferTargetId.value = null
  transferDialogVisible.value = true
}
async function onTransferConfirm() {
  if (transferTargetId.value == null) return
  await doTransfer(transferTargetId.value)
  transferDialogVisible.value = false
}

/** 直接指定用户名转让：精确用户名直转；否则解析一次，非成员自动先加入 */
const transferDirectVisible = ref(false)
const transferDirectName = ref('')
async function onTransferDirect() {
  const input = transferDirectName.value.trim()
  if (!input) {
    ElMessage.warning(t('projects.members.inputRequired'))
    return
  }
  let userId: string | null = null
  const { data: candidates } = await searchUsers(input, 10)
  const byUsername = candidates.filter(c => c.username === input)
  if (byUsername.length > 0) userId = byUsername[0].id
  else if (candidates.length === 1) userId = candidates[0].id
  else {
    ElMessage.warning(candidates.length > 1 ? t('projects.members.userAmbiguousExact') : t('projects.members.userNotFound', { name: input }))
    return
  }
  const ok = await confirmAction(
    t('projects.members.transferConfirmDirect', { name: input }),
    t('projects.members.transferTitle'),
  )
  if (!ok) return
  transferDirectVisible.value = false
  transferDirectName.value = ''
  await doTransfer(userId)
}

async function doTransfer(userId: string) {
  transferring.value = true
  try {
    await transferOwner(projectId.value, userId)
    ElMessage.success(t('projects.members.transferred'))
    // owner 行与角色都变了；选中快照同样要清（reserve-selection 会保留旧行对象）
    clearMemberSelection()
    // owner_id 变了：基本信息的可编辑态 + 成员列表都要重拉
    // （force：不能读转让前的快照，否则页面还是旧 owner）
    await Promise.all([loadProject(true), loadMembers()])
  } catch {
    /* 拦截器已提示 */
  } finally {
    transferring.value = false
  }
}

/**
 * 批量移除选中的成员（与资源库 / 全局变量同一套交互）。
 * owner 行不可勾选；后端仍逐条防御（owner / 已不是成员 -> failed）。
 */
async function onBatchRemoveMembers() {
  if (!canManageMembers.value || selectedMemberRows.value.length === 0) return
  const ids = selectedMemberRows.value.map((r) => r.user_id)
  // 与后端单次上限同口径：超过时明确提示，不让用户点完确认才吃 400
  if (ids.length > 50) {
    ElMessage.warning(t('errors.member.batchTooLarge'))
    return
  }
  const ok = await confirmAction(
    t('projects.members.batchRemoveConfirm', { n: ids.length }),
    t('projects.members.batchRemoveTitle'),
  )
  if (!ok) return
  batchRemoving.value = true
  try {
    const { data } = await batchRemoveMembers(projectId.value, ids)
    if (data.removed.length > 0) {
      ElMessage.success(t('projects.members.batchRemoved', { n: data.removed.length }))
    }
    if (data.failed.length > 0) {
      ElMessage.warning(t('projects.members.batchRemovePartial', { n: data.failed.length }))
    }
    clearMemberSelection()
    await loadMembers()
  } catch {
    /* 拦截器已提示 */
  } finally {
    batchRemoving.value = false
  }
}
/* 访客联系负责人卡（只提示联系负责人，无站内申请入口） + 危险区 */
const showApplyCard = computed(() => {
  const u = auth.user
  return !!u && !canManage.value && !canEditContent.value
})
const ownerName = computed(() => {
  const o = members.value.find((m) => m.user_id === form.owner_id)
  return o?.display_name || o?.username || ''
})
function copyProjectLink() {
  const url = window.location.href
  copyToClipboard(url).then(
    () => ElMessage.success(t('projects.members.copyLinkSuccess')),
    () => ElMessage.error(t('projects.members.copyLinkFailed')),
  )
}
async function onDeleteProjectAsk() {
  deleteConfirmName.value = ''
  deleteDialogVisible.value = true
}
/** 二次确认：输入项目名称后方可删除（防误触） */
const deleteDialogVisible = ref(false)
const deleteConfirmName = ref('')
const deleteConfirmed = computed(
  () => deleteConfirmName.value.trim() === (form.name || '').trim() && (form.name || '').trim() !== '',
)
async function onDeleteProjectConfirm() {
  if (!deleteConfirmed.value) return
  deleteDialogVisible.value = false
  deleteConfirmName.value = ''
  await deleteProject(projectId.value)
  ElMessage.success(t('projects.settings.deletedMsg'))
  router.replace('/projects')
}
/** 禁用 / 启用项目：禁用后 Mock 返回 503，管理端照常可用 */
const togglingDisable = ref(false)
async function onToggleDisable() {
  if (!canManage.value) return
  const toDisable = !form.is_disabled
  const ok = await confirmAction(
    toDisable
      ? t('projects.settings.disableConfirm', { name: form.name })
      : t('projects.settings.enableConfirm', { name: form.name }),
    toDisable ? t('projects.settings.disableTitle') : t('projects.settings.enableTitle'),
  )
  if (!ok) return
  togglingDisable.value = true
  try {
    const { data } = await updateProject(projectId.value, { is_disabled: toDisable })
    form.is_disabled = data.is_disabled
    ElMessage.success(toDisable ? t('projects.settings.disabledMsg') : t('projects.settings.enabledMsg'))
  } catch {
    /* 拦截器已提示 */
  } finally {
    togglingDisable.value = false
  }
}
/* 项目级 API 令牌（CI 服务账号），仅负责人管理 */
const tokens = ref<ProjectToken[]>([])
const tokenDialogVisible = ref(false)
const tokenCreating = ref(false)
// expires_days 用 '' 表示「永不过期」（对应 el-option 的 value=""），
// 提交时才 || null 转成后端要的 null；直接用 null 会让 EP 报 value 类型警告。
const tokenForm = reactive<{ name: string; scopes: 'read' | 'write'; expires_days: number | '' }>({
  name: '',
  scopes: 'read',
  expires_days: '',
})
const newTokenRaw = ref('')
const projectMcpConfigOpen = ref(false)
const projectMcpTokenValue = ref('')
function openProjectMcpConfig(plaintext: string) {
  projectMcpTokenValue.value = plaintext
  projectMcpConfigOpen.value = true
}
function onProjectMcpConfigVisibilityChange(open: boolean) {
  projectMcpConfigOpen.value = open
  if (!open) {
    projectMcpTokenValue.value = ''
  }
}
let tokensSeq = 0
async function loadTokens() {
  const seq = ++tokensSeq
  try {
    const { data } = await listProjectTokens(projectId.value)
    if (seq !== tokensSeq) return
    tokens.value = data
  } catch { /* 拦截器已提示 */ }
}
async function onCreateToken() {
  if (!tokenForm.name.trim()) {
    ElMessage.warning(t('projects.tokens.nameRequired'))
    return
  }
  tokenCreating.value = true
  try {
    const { data } = await createProjectToken(projectId.value, {
      name: tokenForm.name.trim(),
      scopes: tokenForm.scopes,
      // '' / undefined（clearable 清除）都归一成 null；选项里没有 0，|| 不会误伤
      expires_days: tokenForm.expires_days || null,
    })
    newTokenRaw.value = data.raw
    tokenForm.name = ''
    tokenDialogVisible.value = false
    await loadTokens()
  } finally {
    tokenCreating.value = false
  }
}
async function onRevokeToken(row: ProjectToken) {
  const ok = await confirmAction(
    t('projects.tokens.confirmRevoke', { name: row.name }),
    t('projects.tokens.revokeTitle'),
  )
  if (!ok) return
  await revokeProjectToken(projectId.value, row.id)
  ElMessage.success(t('projects.tokens.revokedMsg'))
  await loadTokens()
}
function copyTokenRaw() {
  copyToClipboard(newTokenRaw.value).then(
    () => ElMessage.success(t('projects.tokens.copied')),
    () => ElMessage.error(t('projects.tokens.copyFailed')),
  )
}

let auditSeq = 0
async function loadAuditLogs() {
  const seq = ++auditSeq
  auditLoading.value = true
  try {
    const res = await fetchAuditLogs(projectId.value, {
      page: auditPage.value,
      page_size: auditPageSize,
      ...(auditFilters.resource_type && { resource_type: auditFilters.resource_type }),
      ...(auditFilters.action && { action: auditFilters.action }),
    })
    if (seq !== auditSeq) return
    auditLogs.value = res.data.items
    auditTotal.value = res.data.total
  } catch {
    /* 拦截器已提示 */
  } finally {
    if (seq === auditSeq) auditLoading.value = false
  }
}

function actionTagType(action: string) {
  const kind = normalizeActionKind(action)
  if (kind === 'create') return 'success'
  if (kind === 'update') return 'primary'
  if (kind === 'delete') return 'danger'
  if (kind === 'restore' || kind === 'rollback') return 'warning'
  return 'info'
}

function actionLabel(action: string) {
  const key = auditActionLabelKey(action)
  return key ? t(key) : action
}

function resourceTypeLabel(type: string) {
  const key = auditResourceTypeLabelKey(type)
  return key ? t(key) : type
}

function changeSummary(row: AuditLogEntry): string {
  return summarizeAuditDiff(row.snapshot_before, row.snapshot_after)
}

/** 接口 / 响应模板审计行 → 工作台对应页面；删除类与其它类型返回 null */
function jumpRow(row: AuditLogEntry) {
  return { ...row, project_id: row.project_id ?? projectId.value }
}

function auditJumpCandidate(row: AuditLogEntry) {
  return resolveAuditJumpCandidate(jumpRow(row))
}

async function resolveJumpTargetBySearch(row: AuditLogEntry): Promise<AuditJumpTarget | null> {
  const candidate = auditJumpCandidate(row)
  if (!candidate || candidate.kind === 'directory') return null
  const queryId = candidate.exampleId ?? candidate.apiId
  if (!queryId) return null
  try {
    const { data } = await globalSearch(queryId, { silent: true })
    if (candidate.kind === 'example') {
      const hit = data.examples?.find((e) => e.id === candidate.exampleId)
      const projectId = candidate.projectId ?? hit?.project_id ?? null
      if (!hit?.api_id || !projectId) return null
      return { projectId, apiId: hit.api_id, exampleId: hit.id }
    }
    const hit = data.apis?.find((a) => a.id === candidate.apiId)
    const projectId = candidate.projectId ?? hit?.project_id ?? null
    if (!hit || !projectId) return null
    return { projectId, apiId: hit.id }
  } catch {
    return null
  }
}

let jumpSeq = 0
async function openAuditTarget(row: AuditLogEntry) {
  const seq = ++jumpSeq
  const source = jumpRow(row)
  let target = resolveAuditJumpTarget(source) ?? await resolveJumpTargetBySearch(row)
  if (seq !== jumpSeq) return
  if (!target) {
    ElMessage.warning(t('audit.openResourceMissing'))
    return
  }
  if (target.directoryId) {
    router.push({
      name: 'workbench-home',
      params: { id: target.projectId },
      query: { dirId: target.directoryId },
    })
    return
  }
  router.push({
    name: 'workbench-api',
    params: { id: target.projectId, apiId: target.apiId },
    ...(target.exampleId ? { query: { exampleId: target.exampleId } } : {}),
  })
}

const auditExpandingIds = ref<Record<string, boolean>>({})

async function onAuditExpand(row: AuditLogEntry, expandedRows?: AuditLogEntry[]) {
  if (expandedRows && !expandedRows.some((r) => r.id === row.id)) return
  if (!row.has_snapshots || row.snapshot_before !== null || row.snapshot_after !== null) return
  if (auditExpandingIds.value[row.id]) return
  auditExpandingIds.value = { ...auditExpandingIds.value, [row.id]: true }
  try {
    const { getProjectAuditLogDetail } = await import('@/api/audit')
    const detail = await getProjectAuditLogDetail(projectId.value, row.id)
    Object.assign(row, detail)
  } catch {
    /* 拦截器已提示 */
  } finally {
    const next = { ...auditExpandingIds.value }
    delete next[row.id]
    auditExpandingIds.value = next
  }
}

const auditRestoringId = ref<string | null>(null)

function canRestoreAudit(row: AuditLogEntry) {
  return canRestoreAuditEntry(row, snapshotPayloadEqual)
}

async function onRestoreAuditAsk(row: AuditLogEntry) {
  const ok = await confirmAction(
    t('projects.audit.confirmRestore', { type: resourceTypeLabel(row.resource_type) }),
    t('projects.audit.restoreTitle'),
  )
  if (ok) await onRestoreAudit(row)
}
async function onRestoreAudit(row: AuditLogEntry) {
  auditRestoringId.value = row.id
  try {
    const res = await restoreAuditLog(row.id, projectId.value)
    ElMessage.success(t('projects.audit.restored'))
    for (const w of res.data?.warnings ?? []) {
      const text = locale.value === 'en' ? (w.message_en || w.message) : (w.message || w.message_en)
      if (text) ElMessage.warning({ message: text, duration: 6000 })
    }
    await loadAuditLogs()
    if (row.resource_type === 'project') {
      await loadProject(true)
    }
  } catch {
    /* 拦截器已提示 */
  } finally {
    auditRestoringId.value = null
  }
}

const permissionsResolved = ref(false)

function applyTabFromQuery(raw: unknown): void {
  const qtab = String(Array.isArray(raw) ? raw[0] ?? '' : raw ?? '')
  if (qtab === 'ai' || qtab === 'aidata' || qtab === 'datasources') {
    activeTab.value = !permissionsResolved.value || isProjectMember.value ? 'datasources' : 'basic'
  }
}

watch(isProjectMember, (member) => {
  if (permissionsResolved.value && !member && activeTab.value === 'datasources') {
    activeTab.value = 'basic'
  }
})

watch(() => route.query.tab, (val) => {
  applyTabFromQuery(val)
})

watch(activeTab, (tab) => {
  /* 多个 Tab 共用 .el-tabs__content 这一个滚动容器：不复位就会串用
     上一个 Tab 的位置（实测「成员」滚到底后直接切「高级设置」，表单会从
     底部打开、上半部分全在视口外）。等 DOM 切换完成后再滚回顶部。 */
  nextTick(() => {
    rootRef.value?.querySelector<HTMLElement>('.el-tabs__content')?.scrollTo({ top: 0 })
  })
  if (tab !== 'datasources') {
    const qtab = String(Array.isArray(route.query.tab) ? route.query.tab[0] ?? '' : route.query.tab ?? '')
    if (qtab === 'datasources' || qtab === 'ai' || qtab === 'aidata') {
      const { tab: _drop, ...rest } = route.query
      void router.replace({ query: rest })
    }
  }
  if (tab === 'audit') {
    auditPage.value = 1
    loadAuditLogs()
  }
  if (tab === 'tokens') {
    newTokenRaw.value = ''
    loadTokens()
  }
})

/* 变更历史显式查询：改完筛选条件点按钮才查 */
function onAuditQuery() {
  auditPage.value = 1
  loadAuditLogs()
}

let projectSettingsUnmounted = false
let projectRefreshSeq = 0
let stopAssistantApplied: (() => void) | null = null

function hasProjectDraft(): boolean {
  return basicDirtyBasic.value.length > 0 || basicDirtyAdvanced.value.length > 0
}

async function refreshProjectAfterAssistantApply(detail: AssistantAppliedDetail): Promise<void> {
  const pid = projectId.value
  if (!shouldRefreshProjectDetail(detail, pid)) return
  if (loading.value || saving.value) return
  if (hasProjectDraft()) {
    ElMessage.warning(t('projects.settings.assistantAppliedDirty'))
    return
  }
  const seq = ++projectRefreshSeq
  invalidateProjectCache(pid)
  try {
    const data = await loadProjectShared(pid, { force: true })
    if (projectSettingsUnmounted || seq !== projectRefreshSeq || projectId.value !== pid) return
    if (hasProjectDraft()) {
      ElMessage.warning(t('projects.settings.assistantAppliedDirty'))
      return
    }
    Object.assign(form, data)
    if (!form.global_headers) form.global_headers = {}
    if (!form.cors_origins) form.cors_origins = []
    if (!form.faker_locale) form.faker_locale = defaultFakerLocale()
    orig.is_public = !!data.is_public
    savedBasic.value = snapBasic()
  } catch {
    /* 拉取失败保留旧表单 */
  }
}

onMounted(async () => {
  stopAssistantApplied = onAssistantApplied((detail) => {
    void refreshProjectAfterAssistantApply(detail)
  })
  // 支持 ?tab=datasources 直达；旧 ?tab=ai / aidata 已无对应页面，统一落到数据源
  applyTabFromQuery(route.query.tab)
  // 清单必须在首屏就加载：折叠态要靠它把 code 解析成显示名，否则
  // el-select 会把 label 回落成 value，渲染出「ja_JP ja_JP」。
  await Promise.all([
    auth.user ? Promise.resolve() : auth.fetchUser(),
    loadProject(),
    loadMembers(),
    loadFakerLocales(),
  ])
  permissionsResolved.value = true
  if (!isProjectMember.value && activeTab.value === 'datasources') {
    activeTab.value = 'basic'
  }
})
onBeforeUnmount(() => {
  projectSettingsUnmounted = true
  projectRefreshSeq += 1
  tokensSeq += 1
  auditSeq += 1
  stopAssistantApplied?.()
  stopAssistantApplied = null
})
useAssistantOverlay(() => tokenDialogVisible.value || addMembersVisible.value || memberSelectedVisible.value || transferDirectVisible.value || transferDialogVisible.value || deleteDialogVisible.value, 'project-settings-dialog')
</script>

<style scoped>
/* 基本信息底部操作条 .ss-actions / .ss-actions-tip 已提炼到 theme.css 作全局共用类。 */
/*
 * 全部 Tab 锁一屏 ----------
 * 用户实测：高级设置整页 1214px，成员/变更历史/API 令牌/数据源
 * 还会随行数继续变长；截图反馈表明其它分辨率下基本信息也会超出。故所有 Tab
 * 都锁根卡片一屏，并把 tabs 打通成可收缩纵向 flex，由 Tab 内容区自身滚动。
 * 注意 .set-page 是 overflow:hidden（裁圆角），所以滚动容器必须放在它内部。
 */
.project-settings {
  /* 52px = .app-main 上下 padding(28+24)，与 .mp-page / 系统设置同口径 */
  max-height: calc(100vh - 52px);
  /* min-height 会压过 max-height；不归零则锁高在长内容下失效 */
  min-height: 0;
}
.project-settings .ps-tabs {
  flex: 1;
  flex-direction: column;
  min-height: 0;
}
.project-settings :deep(.el-tabs__content) {
  flex: 1;
  min-height: 0;
  /* 正常高度不滚；长表单/长列表时在卡片内滚，底部分页与操作条都能到达。 */
  overflow-x: hidden;
  overflow-y: auto;
}
.member-toolbar {
  margin-bottom: 16px;
}
/* 列表操作栏：计数 / 已选 / 清空 / 批量移除同组，与五页 .mp-bar 同一视觉语义。
   这里不用 .mp-bar 是因为它按整页容器查询排版，而成员区在设置页 Tab 内。 */
.member-batch-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  margin-bottom: 12px;
}
/*
 * API Tokens：按钮与说明是同一行的旁注关系。没有这条时两者是裸行内元素，
 * 「New Token」和说明文字直接粘在一起。
 * .form-tip 默认带 margin-top:4px（给「输入框下一行提示」用），行内旁注要归零。
 */
.token-toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.token-toolbar .form-tip {
  margin-top: 0;
}
/* 时间单行显示，不在日期空格处折行（与调用日志列表一致） */
.member-time {
  white-space: nowrap;
  font-size: 12.5px;
  color: var(--el-text-color-regular);
  font-variant-numeric: tabular-nums;
}
.member-empty {
  color: var(--el-text-color-placeholder);
}
/* 提示文字走系统次级文本 token，不再用 Element 默认灰 var(--mp-color-text-secondary) */
.form-tip {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  margin-top: 4px;
}
/* 日志保留：输入框 + 「天」+ 永久保留勾选排成一行 */
.retention-row {
  display: flex;
  align-items: center;
  gap: 8px;
}
.retention-unit {
  color: var(--mp-color-text-secondary);
  font-size: 13px;
  /* 与输入框的下沿视觉对齐，而不是跟着行高居中 */
  margin-left: -4px;
}
/* el-checkbox 自带 margin-right: 30px / margin-bottom: 12px，间距交给上面的 flex gap。
   字重问题已在 theme.css 里全局处理（.el-checkbox / .el-switch__label → 400）。 */
.retention-forever {
  margin-right: 0;
  margin-bottom: 0;
}
/* ---------- 假数据语言下拉 ---------- */
/* 一行两栏：左中文名（可高亮）、右 locale 代码。
   代码右对齐成一列，93 项扫读时能快速比对 —— 而代码是区分
   da_DK / dk_DK（中文名都是「丹麦语」）的唯一依据。 */
.lo-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  min-height: 22px;
}
.lo-label {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.lo-label :deep(mark) {
  background: var(--el-color-warning-light-9);
  color: var(--el-color-warning-dark-2);
  border-radius: 2px;
  padding: 0 1px;
}
/* 等宽：它是一段标识符，不是一个词。与全站 asset:<id> 同一套 font-family。 */
.lo-code {
  flex-shrink: 0;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
.lo-dep {
  color: var(--mp-color-warning);
  cursor: help;
}
.lo-native {
  font-size: 11px;
  color: var(--mp-color-text-secondary);
  padding-left: 2px;
}
.lo-dep-tip {
  font-size: 11px;
  color: var(--mp-color-warning);
  padding-left: 2px;
}
/* 空态要给出路：「没找到」会被当成功能坏了 */
.lo-empty {
  padding: 12px 8px;
  font-size: 13px;
  color: var(--mp-color-text-secondary);
  text-align: center;
}
.lo-empty-tip {
  margin-top: 6px;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
.lo-empty-tip code {
  background: var(--mp-color-bg-soft, #f5f7fa);
  padding: 0 4px;
  border-radius: 3px;
}
/* 收起态：中文名 + 代码 */
.lo-selected-code {
  margin-left: 6px;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
/* 变更历史无操作占位 */
.audit-empty {
  color: var(--el-text-color-placeholder);
}
/*
 * 危险区（通栏、淡化视觉）：从右列白卡片改为基本信息底部通栏分区，
 * 去卡中卡 + 去浓烈红/橙警示色，与全站中性风格统一；上方一条分隔线与内容隔开。
 */
.mp-danger-zone {
  margin-top: 20px;
  padding-top: 16px;
  border-top: 1px solid var(--mp-color-border-light);
}
/* 操作项：图标 + 右侧按钮；项之间细分隔线；左右贴齐表单 */
.dz-item {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 14px 0;
}
.dz-item + .dz-item {
  border-top: 1px solid var(--mp-color-border-light);
}
/* 破坏性项悬停：极淡中性底（去原淡红 #fff7f7） */
.dz-item--destructive {
  transition: background 150ms ease;
}
.dz-item--destructive:hover {
  background: var(--mp-color-bg-soft);
}
.dz-item-icon {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 32px;
  height: 32px;
  flex: none;
  border-radius: var(--mp-radius-md);
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-secondary);
  font-size: 16px;
}
/* 已禁用态：图标转绿，暗示"当前停机、可恢复" */
.dz-item-icon.is-off {
  background: var(--mp-color-success-soft);
  color: var(--mp-color-success);
}
/* 删除项图标：中性 soft（去原淡红底 + 红字；破坏性由按钮的 plain danger 传达） */
.dz-item-icon.is-danger {
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-secondary);
}
.dz-item-body {
  flex: 1;
  min-width: 0;
}
.dz-item-name {
  font-size: 13.5px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}
.dz-item-desc {
  margin-top: 2px;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  line-height: 1.5;
}
/* 删除二次确认框文案 */
.delete-confirm-text {
  margin: 0 0 12px;
  font-size: 13.5px;
  line-height: 1.65;
  color: var(--mp-color-text-regular);
}
.delete-confirm-text strong {
  color: var(--mp-color-danger);
}
.token-raw {
  display: inline-block;
  max-width: 100%;
  overflow-wrap: anywhere;
  font-family: ui-monospace, Menlo, Consolas, monospace;
  background: var(--mp-color-bg-soft);
  padding: 4px 8px;
  border-radius: 4px;
  margin-right: 8px;
}
.member-pagination {
  padding: 8px 12px;
  border-top: 1px solid var(--mp-color-border-light);
  justify-content: flex-end;
}

/* 自动联想里的一行：用户名加粗，姓名灰色辅助，管理员 tag 在右侧 */
.user-suggest {
  display: flex;
  align-items: center;
  gap: 8px;
  line-height: 1.6;
}
.us-name {
  font-weight: 500;
  color: var(--mp-color-text-primary);
}
.us-display {
  color: var(--mp-color-text-secondary);
  font-size: 12.5px;
}
.us-role {
  margin-left: auto;
}

.audit-toolbar {
  display: flex;
  align-items: center;
  gap: 12px;
  margin-bottom: 16px;
}
.audit-count {
  font-size: 12.5px;
  color: var(--mp-color-text-secondary);
  margin-left: auto;
}
.audit-actor-cell {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.audit-user {
  font-weight: 500;
  color: var(--mp-color-text-primary);
}
.audit-ai-tag {
  flex-shrink: 0;
}
.audit-resource-cell {
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.audit-resource {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  max-width: 100%;
  min-width: 0;
}
.audit-resource-type {
  flex-shrink: 0;
  font-size: 11px;
  color: var(--mp-color-text-secondary);
  background: var(--mp-color-bg-soft);
  padding: 1px 6px;
  border-radius: 4px;
}
.audit-resource-name {
  color: var(--mp-color-text-primary);
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.audit-resource-link {
  padding: 0;
  border: 0;
  background: transparent;
  font: inherit;
  line-height: inherit;
  text-align: left;
  color: var(--mp-color-primary);
  cursor: pointer;
}
.audit-resource-link:hover {
  text-decoration: underline;
}
.audit-resource-link:focus-visible {
  outline: 2px solid var(--mp-color-primary);
  outline-offset: 2px;
  border-radius: 3px;
}
.audit-change-summary {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  font-family: 'JetBrains Mono', 'SFMono-Regular', Menlo, Consolas, monospace;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 100%;
}
.audit-expand {
  padding: 8px 16px 16px;
}
.audit-pagination {
  margin-top: 16px;
  justify-content: flex-end;
}
</style>
