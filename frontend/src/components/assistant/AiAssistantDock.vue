<!--
  全局 AI 助手面板（悬浮球 + 面板）。
  设计口径（spec D2/M8）：
  全局唯一、跟着人走：切页面不丢会话，只有用户点「新开会话」才断开；
  每次发送都带上当前页面上下文（route / project_id / api_id）；
  手册引用点击后走 inject('openManual')；
  跳转是 router.push，不是给用户一条链接。
-->
<template>
  <div class="ai-dock">
    <!-- 收起态：悬浮球 -->
    <button
      v-if="!store.open"
      ref="ballEl"
      class="ai-ball"
      :class="{ dragging: ballDragging }"
      type="button"
      :style="ballStyle"
      :aria-label="t('aiAssistant.button')"
      :title="t('aiAssistant.ballHint')"
      @pointerdown="onBallPointerDown"
      @pointermove="onBallPointerMove"
      @pointerup="onBallPointerUp"
      @pointercancel="onBallPointerCancel"
      @click="onBallClick"
      @contextmenu.prevent="resetBall"
      @keydown="onBallKeydown"
    >
      <el-icon :size="22"><ChatDotRound /></el-icon>
    </button>

    <!-- 展开态：面板 -->
    <Transition name="ai-dock-slide">
      <section
        v-if="store.open"
        class="ai-panel"
        role="dialog"
        :aria-label="t('aiAssistant.title')"
        @keydown.esc="store.closeAssistant()"
      >
      <header class="ai-head">
        <div class="ai-brand">
          <span class="ai-brand-mark"><el-icon><ChatDotRound /></el-icon></span>
          <span class="ai-head-main">
            <span class="ai-title">{{ t('aiAssistant.title') }}</span>
          </span>
        </div>
        <div class="ai-head-acts">
          <!-- 空会话没有可离开的上下文，开新会话是无效动作。 -->
          <button v-if="!isModeDisabled && store.messages.length" class="ai-icon-btn" type="button" :aria-label="t('aiAssistant.newChat')" @click="startNewChat()"><el-icon><Plus /></el-icon></button>
          <button v-if="!isModeDisabled" class="ai-icon-btn" type="button" :aria-label="t('aiAssistant.history')" :class="{ active: historyOpen }" @click="toggleHistory"><el-icon><Clock /></el-icon></button>
          <button v-if="!isModeDisabled" class="ai-icon-btn" type="button" :aria-label="t('aiAssistant.permissionsMenu')" @click="openPermissions"><el-icon><Setting /></el-icon></button>
          <button class="ai-icon-btn" type="button" :aria-label="t('aiAssistant.close')" @click="store.closeAssistant()"><el-icon><Close /></el-icon></button>
        </div>
      </header>
      <div v-if="isModeDisabled" class="ai-no-model ai-mcp-onboarding">
        <div class="ai-no-model-head">
          <span class="ai-no-model-mark"><el-icon><MagicStick /></el-icon></span>
          <strong class="ai-no-model-title">{{ t('common.mcpConfig.disabledTitle') }}</strong>
        </div>
        <p class="ai-no-model-desc">{{ t('common.mcpConfig.disabledDesc') }}</p>
        <el-button class="ai-no-model-action" size="small" type="primary" :icon="Setting" @click="mcpConfigDialogOpen = true">
          {{ t('common.mcpConfig.openGuideBtn') }}
        </el-button>
      </div>
      <template v-else>
      <div v-if="isModeLite" class="ai-warn ai-lite-banner">
        <span class="ai-warn-text">{{ t('common.mcpConfig.liteBanner') }}</span>
        <el-button size="small" @click="mcpConfigDialogOpen = true">{{ t('common.mcpConfig.openGuideBtn') }}</el-button>
      </div>
      <div class="ai-session-bar">
        <span class="session-title">{{ t('aiAssistant.currentConversation') }}{{ activeConversationTitle }}</span>
      </div>
      <!-- 同会话多任务定位层；失败时也要渲染（显示「状态暂不可用」）。 -->
      <TaskSummaryBar
        v-if="taskList.length > 1 || taskListError"
        :tasks="sortedTaskList"
        :current-task-id="currentTaskId"
        :loading="taskListLoading"
        :error="taskListError"
        :truncated="taskListTruncated"
        @select="selectTask"
      />
      <div class="ai-content">
        <div ref="bodyEl" class="ai-body">
          <div v-if="!store.messages.length" class="ai-empty">
            <div class="welcome-mark"><el-icon><ChatDotRound /></el-icon></div>
            <strong>{{ t('aiAssistant.welcomeTitle') }}</strong>
            <p>{{ t('aiAssistant.empty') }}</p>
            <div class="welcome-caps">
              <button type="button" @click="useQuickPrompt('aiAssistant.welcomeCapProjectPrompt')">
                <strong>{{ t('aiAssistant.welcomeCapProject') }}</strong>
                <span class="welcome-cap-desc">{{ t('aiAssistant.welcomeCapProjectDesc') }}</span>
              </button>
              <button type="button" @click="useQuickPrompt('aiAssistant.welcomeCapTemplatePrompt')">
                <strong>{{ t('aiAssistant.welcomeCapTemplate') }}</strong>
                <span class="welcome-cap-desc">{{ t('aiAssistant.welcomeCapTemplateDesc') }}</span>
              </button>
              <button type="button" @click="useQuickPrompt('aiAssistant.welcomeCapDebugPrompt')">
                <strong>{{ t('aiAssistant.welcomeCapDebug') }}</strong>
                <span class="welcome-cap-desc">{{ t('aiAssistant.welcomeCapDebugDesc') }}</span>
              </button>
              <button type="button" @click="useQuickPrompt('aiAssistant.welcomeCapBatchPrompt')">
                <strong>{{ t('aiAssistant.welcomeCapBatch') }}</strong>
                <span class="welcome-cap-desc">{{ t('aiAssistant.welcomeCapBatchDesc') }}</span>
              </button>
            </div>
            <p v-if="!noModelAvailable" class="welcome-hint">{{ t('aiAssistant.welcomeHint') }}</p>
          </div>
          <template v-for="(m, i) in store.messages" :key="m.id ?? ('local-' + i)">
            <!-- 规划摘要消息（带 taskId）以步骤卡呈现：卡片自带 plan summary，
                 气泡正文与其重复，故任务消息只渲染卡不渲染气泡。卡片的
                 initialTask 命中本地缓存（本会话新规划）免首拉；未命中
                 （历史恢复）只传 taskId，由组件拉服务端真实状态。 -->
            <template v-if="m.role === 'assistant' && m.taskId != null">
              <TaskStepCard
                v-show="outlineBusyTaskId !== m.taskId"
                :id="'ai-task-card-' + m.taskId" :task-id="m.taskId"
                :initial-task="taskCards.find((t) => t.id === m.taskId) ?? taskList.find((t) => t.id === m.taskId) ?? null"
                :is-current="currentTaskId === m.taskId" :poll-enabled="currentTaskId === m.taskId"
                :reference-images="taskImages.get(m.taskId) ?? null"
                :list-ready="taskListReady" :list-failed="taskListError"
                :outline-busy="outlineBusyTaskId === m.taskId"
                :authoritative-task="authoritativeTasks[m.taskId] ?? null"
                @task-updated="onTaskUpdated" @continue-chat="focusComposer"
                @focus-task="selectTask" @checkpoint-nav="openCheckpointTarget"
                @outline-confirm="onOutlineConfirm" @outline-revise="onOutlineRevise"
              />
              <AssistantMessage
                v-if="outlineBusyTaskId === m.taskId && outlinePendingMessage"
                :message="outlinePendingMessage"
              />
              <!-- 任务卡分支不渲染 message.content；权限正文单独展示。 -->
              <p v-if="outlineBusyTaskId !== m.taskId && m.permissionMessage" class="ai-permission-message">{{ m.permissionMessage }}</p>
              <!-- 混合请求（可执行步骤 + 被裁剪的权限动作）两张卡并列。 -->
              <PermissionDeniedCard
                v-if="outlineBusyTaskId !== m.taskId && m.permissionDenied.length"
                :actions="m.permissionDenied"
              />
            </template>
            <AssistantMessage v-else :message="m"
              @open-manual="openManual" @navigate="onNavigate"
              @action-confirm="(card) => void onActionConfirm(card, m)"
              @action-cancel="(card) => onActionCancel(card, m)"
              @action-grant="(card) => void onActionGrant(card, m)"
              @action-undo="(card) => void onActionUndo(card, m)"
              @action-retry="(card) => void store.hydrateActionCard(card)" />
          </template>
          <!-- 0 步回答里申报本地素材缺失时的附加行动卡；回答本身仍走 SSE。 -->
          <MaterialBoundaryCard
            v-if="materialBoundary"
            :file-name="materialBoundary.fileName"
            @open-assets="openMaterialAssets"
            @replan="replanMaterialBoundary"
            @dismiss="materialBoundary = null"
          />
        </div>
        <!--
          历史浮层：.ai-content 的绝对定位子层，不是聊天主区的
          flex 兄弟项——开/关不改变 .ai-body 宽度，DOM 不重建（v-if 只作用于
          浮层本身），滚动位置天然保留（验收 2/3）。
        -->
        <aside v-if="historyOpen" class="ai-history-overlay">
          <div class="ai-history-head"><strong>{{ t('aiAssistant.history') }}</strong><button class="ai-icon-btn" type="button" :aria-label="t('aiAssistant.close')" @click="historyOpen = false"><el-icon><Close /></el-icon></button></div>
          <el-input
            v-model="historyQuery"
            size="small"
            clearable
            :placeholder="t('aiAssistant.searchHistory')"
            @keydown.enter.prevent="searchHistory"
            @clear="searchHistory"
          />
          <div class="ai-history-list">
            <template v-for="group in conversationGroups" :key="group.key">
              <div class="history-group-title">{{ group.label }}</div>
              <div v-for="item in group.items" :key="item.id" class="ai-history-entry" :class="{ selected: item.id === store.conversationId }">
                <el-input v-if="editingConversationId === item.id" v-model="editingTitle" size="small" @keydown.enter.prevent="saveConversationTitle(item.id)" />
                <button v-else type="button" class="ai-history-row" @click="onSelectConversation(item.id)">
                  <span :title="item.title || item.id">{{ item.title || ('#' + shortId(item.id)) }}</span>
                  <small>{{ formatHistoryTime(item.updated_at) }}</small>
                </button>
                <span class="history-actions">
                  <button v-if="editingConversationId === item.id" type="button" :aria-label="t('aiAssistant.saveTitle')" @click="saveConversationTitle(item.id)"><el-icon><Check /></el-icon></button>
                  <button v-else type="button" :aria-label="t('aiAssistant.rename')" @click="beginRename(item.id, item.title)"><el-icon><EditPen /></el-icon></button>
                  <button type="button" :aria-label="t('aiAssistant.deleteConversation')" @click="removeConversation(item.id)"><el-icon><Delete /></el-icon></button>
                </span>
              </div>
            </template>
            <p v-if="!filteredConversations.length" class="ai-history-empty">{{ t('aiAssistant.noHistory') }}</p>
          </div>
        </aside>
        <!-- 操作权限浮层（同一 .ai-content 定位上下文，开/关不改变聊天区宽度）。 -->
        <AiPermissionsOverlay />
      </div>

      <!--
        无可用模型：警告条 / 模型行 / 上下文托盘合并为一张空态卡，只留一个
        明确动作；此时「添加上下文」没有意义。
      -->
      <div v-if="noModelAvailable" class="ai-no-model">
        <div class="ai-no-model-head">
          <span class="ai-no-model-mark"><el-icon><MagicStick /></el-icon></span>
          <strong class="ai-no-model-title">{{ t('aiAssistant.modelEmpty') }}</strong>
        </div>
        <p class="ai-no-model-desc">{{ t('aiAssistant.modelEmptyHint') }}</p>
        <el-button class="ai-no-model-action" size="small" type="primary" :icon="Setting" @click="goSettings">{{ t('aiAssistant.settings') }}</el-button>
      </div>

      <div v-if="store.config && !store.config.configured && !noModelAvailable" class="ai-warn">
        <span class="ai-warn-text">{{
          selectedModelId != null || store.config.selected_config_invalid
            ? t('aiAssistant.modelUnavailable')
            : t('aiAssistant.notConfigured')
        }}</span>
        <!-- 失效 pin 是「就地重选」而不是逼用户新开会话：下拉就在下面，
             点这里直接展开，选完 onModelSelect 会改写本会话的 pin。 -->
        <el-button
          v-if="store.config.selected_config_invalid"
          size="small"
          @click="openModelDropdown()"
          :icon="RefreshLeft"
        >{{ t('aiAssistant.reselectModel') }}</el-button>
        <el-button
          v-else-if="selectedModelId != null"
          size="small"
          @click="startNewChat()"
          :icon="Plus"
        >{{ t('aiAssistant.newChat') }}</el-button>
        <el-button v-else size="small" @click="goSettings" :icon="Setting">{{ t('aiAssistant.settings') }}</el-button>
      </div>

      <div v-if="!noModelAvailable" class="ai-model-row">
        <span>{{ t('aiAssistant.modelLabel') }}</span>
        <el-dropdown
          ref="modelDropdownRef"
          trigger="click"
          placement="top-end"
          popper-class="ai-dock-popper ai-model-popper"
          :popper-options="{ strategy: 'fixed', modifiers: [{ name: 'preventOverflow', options: { padding: 12 } }] }"
          @command="onModelSelect"
        >
          <button class="model-trigger" type="button" :title="selectedModelTitle">
            <span>{{ selectedModelLabel }}</span>
            <el-icon><ArrowDown /></el-icon>
          </button>
          <template #dropdown>
            <el-dropdown-menu>
              <el-dropdown-item
                v-for="item in modelOptions"
                :key="item.id"
                :command="String(item.id)"
                class="ai-model-option"
                @mouseenter="startModelMarquee"
                @mouseleave="stopModelMarquee"
                @focusin="startModelMarquee"
                @focusout="stopModelMarquee"
              >
                <!--
                  两列固定槽位：第一列放当前默认标记，第二列放系统标记。
                  默认槽无标记时仍占位，否则单标记行的显示器图标会贴左、
                  双标记行被对勾推到右侧，上下对不齐。
                -->
                <span class="ai-model-marks">
                  <span
                    class="ai-model-mark is-default"
                    :role="item.is_effective_default ? 'img' : undefined"
                    :aria-label="item.is_effective_default ? t('aiAssistant.modelDefault') : undefined"
                    :title="item.is_effective_default ? t('aiAssistant.modelDefault') : undefined"
                  ><el-icon v-if="item.is_effective_default"><CircleCheck /></el-icon></span>
                  <span
                    class="ai-model-mark is-system"
                    :role="item.scope === 'system' ? 'img' : undefined"
                    :aria-label="item.scope === 'system' ? t('aiAssistant.modelSystemScope') : undefined"
                    :title="item.scope === 'system' ? t('aiAssistant.modelSystemScope') : undefined"
                  ><el-icon v-if="item.scope === 'system'"><Monitor /></el-icon></span>
                </span>
                <!-- 单行省略；悬停/聚焦时用 transform 跑马灯（合成层动画，不触发布局），
                     静态文本负责省略号与无障碍树，覆盖层只做视觉位移。 -->
                <span class="ai-model-option-clip">
                  <span class="ai-model-option-text" :title="`${item.name} · ${item.model}`">{{ item.name }} · {{ item.model }}</span>
                  <span class="ai-model-option-marquee" aria-hidden="true">{{ item.name }} · {{ item.model }}</span>
                </span>
              </el-dropdown-item>
            </el-dropdown-menu>
          </template>
        </el-dropdown>
      </div>
      <!--
        上下文托盘：默认空；「添加上下文」只列当前可加实体。
        条目是显式素材（A+B 模型）：切页不增删，切项目才清空。
        的页面桥实时 chip（示例编辑器 / 数据银行操作弹窗）也
        挂在这一行，无 provider 时隐藏——不再单独占一行。
      -->
      <div v-if="!noModelAvailable || contextItems.length" class="ai-context-tray">
        <div v-if="activePage" class="ai-page-chip" :title="activePage.label">
          <el-icon><Location /></el-icon>
          <span class="ai-page-chip-text">{{ activePage.label }}</span>
        </div>
        <span
          v-for="ctx in contextItems"
          :key="ctx.client_id"
          class="ai-context-chip"
          :title="ctx.kind === 'log'
            ? t('aiAssistant.contextLogTitle') + (ctx.id ?? ctx.label ?? '')
            : t('aiAssistant.currentPage') + (ctx.label ?? '')"
        >
          <el-icon><Document v-if="ctx.kind === 'log'" /><Location v-else /></el-icon>
          <span class="ai-context-text">{{ ctx.label }}</span>
          <button
            class="ai-context-remove"
            type="button"
            :aria-label="t('aiAssistant.contextRemove')"
            @click="removeItem(ctx.client_id)"
          ><el-icon><Close /></el-icon></button>
        </span>
        <el-dropdown
          v-if="!noModelAvailable"
          trigger="click"
          placement="top-start"
          popper-class="ai-context-popper ai-context-menu ai-dock-popper"
          :popper-options="{
            strategy: 'fixed',
            modifiers: [
              { name: 'preventOverflow', options: { padding: 12 } },
              { name: 'flip', options: { fallbackPlacements: ['top-start', 'top-end', 'bottom-start'] } },
            ],
          }"
          @command="onContextCommand"
        >
          <button class="ai-context-add" type="button" :aria-label="t('aiAssistant.contextAdd')">
            <el-icon><Plus /></el-icon>
            <span>{{ t('aiAssistant.contextAdd') }}</span>
          </button>
          <template #dropdown>
            <el-dropdown-menu class="ai-context-menu">
              <template v-if="currentApiOption">
                <el-dropdown-item disabled class="ai-context-group">{{ t('aiAssistant.contextApiGroup') }}</el-dropdown-item>
                <el-dropdown-item
                  :command="'api:' + currentApiOption.id"
                  :disabled="isApiAdded(currentApiOption.id)"
                >
                  <span class="ai-context-option">{{ currentApiOption.label }}</span>
                  <el-icon v-if="isApiAdded(currentApiOption.id)" class="ai-context-check"><Check /></el-icon>
                </el-dropdown-item>
              </template>
              <el-dropdown-item disabled class="ai-context-group">{{ t('aiAssistant.contextPageGroup') }}</el-dropdown-item>
              <el-dropdown-item
                v-for="key in pageOptions"
                :key="'page:' + key"
                :command="'page:' + key"
                :disabled="isItemAdded('page', key)"
              >
                <span class="ai-context-option">{{ t(PAGE_LABEL_KEYS[key]) }}</span>
                <el-icon v-if="isItemAdded('page', key)" class="ai-context-check"><Check /></el-icon>
              </el-dropdown-item>
              <template v-if="activeOverlayKey">
                <el-dropdown-item disabled class="ai-context-group">{{ t('aiAssistant.contextOverlayGroup') }}</el-dropdown-item>
                <el-dropdown-item
                  :command="'overlay:' + activeOverlayKey"
                  :disabled="isItemAdded('overlay', activeOverlayKey)"
                >
                  <span class="ai-context-option">{{ t(activeOverlayLabelKey) }}</span>
                  <el-icon v-if="isItemAdded('overlay', activeOverlayKey)" class="ai-context-check"><Check /></el-icon>
                </el-dropdown-item>
              </template>
            </el-dropdown-menu>
          </template>
        </el-dropdown>
      </div>
      <p v-if="imageEnabled && pendingImages.length" class="ai-image-notice">
        {{ t('aiAssistant.imageSendNotice', { days: retentionDays }) }}
      </p>
      <footer
        class="ai-foot"
        @paste="onPaste"
        @dragover.prevent
        @drop.prevent="onDrop"
      >
        <input
          v-if="imageEnabled"
          ref="fileInputRef"
          class="ai-image-input"
          type="file"
          accept="image/png,image/jpeg,image/webp"
          multiple
          hidden
          @change="onFilePicked"
        />
        <div class="ai-composer">
          <el-input
            ref="inputRef"
            v-model="draft"
            type="textarea"
            :autosize="{ minRows: 3, maxRows: 6 }"
            resize="none"
            :maxlength="MESSAGE_LIMIT"
            :placeholder="composerPlaceholder"
            @keydown.enter.exact.prevent="onEnter"
          />
          <div class="ai-composer-actions">
            <template v-if="imageEnabled">
              <div v-for="img in pendingImages" :key="img.id" class="ai-composer-thumb">
                <button
                  type="button"
                  class="ai-composer-thumb-open"
                  :aria-label="t('aiAssistant.imageOpen')"
                  @click="openPendingPreview(img)"
                >
                  <img :src="img.previewUrl" :alt="t('aiAssistant.imageAlt')" />
                </button>
                <button
                  type="button"
                  class="ai-composer-thumb-remove"
                  :aria-label="t('aiAssistant.imageRemove')"
                  @click.stop="removeImage(img.id)"
                ><el-icon><Close /></el-icon></button>
              </div>
              <button
                type="button"
                class="ai-composer-icon"
                :aria-label="uploading ? t('aiAssistant.imageUploading') : t('aiAssistant.imageAdd')"
                :aria-busy="uploading ? 'true' : 'false'"
                :disabled="uploading || store.sending || planning || pendingImages.length >= imageLimit"
                @click="pickImages"
              >
                <el-icon v-if="uploading" class="is-loading"><Loading /></el-icon>
                <el-icon v-else><Picture /></el-icon>
              </button>
            </template>
            <button
              v-if="store.sending"
              type="button"
              class="ai-composer-send ai-composer-stop"
              :aria-label="t('aiAssistant.stop')"
              @click="store.stop()"
            ><el-icon><VideoPause /></el-icon></button>
            <button
              v-else
              type="button"
              class="ai-composer-send"
              :aria-label="t('aiAssistant.send')"
              :aria-busy="planning ? 'true' : 'false'"
              :disabled="!canSend"
              @click="submit"
            >
              <el-icon v-if="planning" class="is-loading"><Loading /></el-icon>
              <el-icon v-else><ArrowUpBold /></el-icon>
            </button>
          </div>
        </div>
      </footer>
      </template>
      </section>
    </Transition>
  </div>
  <GenerationHintDialog
    v-model:visible="hintDialogVisible"
    :capability="hintCapability"
    @submit="onGenerationHintSubmit"
  />
  <el-dialog
    v-model="draftConflictOpen"
    :title="t('aiAssistant.draftConflictTitle')"
    width="460px"
    :z-index="3200"
    append-to-body
    destroy-on-close
    @closed="incomingManualDraft = ''"
  >
    <div class="ai-draft-conflict-body">
      <p class="ai-draft-conflict-desc">{{ t('aiAssistant.draftConflictDesc') }}</p>
      <pre class="ai-draft-conflict-preview">{{ incomingManualDraft }}</pre>
    </div>
    <template #footer>
      <el-button :icon="Close" @click="onDraftConflictCancel">{{ t('aiAssistant.draftConflictCancel') }}</el-button>
      <el-button :icon="Plus" @click="onDraftConflictAppend">{{ t('aiAssistant.draftConflictAppend') }}</el-button>
      <el-button type="primary" :icon="Check" @click="onDraftConflictReplace">{{ t('aiAssistant.draftConflictReplace') }}</el-button>
    </template>
  </el-dialog>
  <AssistantImagePreview
    :open="previewOpen"
    :src="previewSrc"
    :alt="t('aiAssistant.imageAlt')"
    @close="closePreview"
  />
  <McpConfigDialog
    v-model="mcpConfigDialogOpen"
    token-kind="smu"
  />
</template>

<script setup lang="ts">
import { computed, inject, nextTick, onBeforeUnmount, onMounted, reactive, ref, shallowRef, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { ArrowDown, ArrowUpBold, ChatDotRound, Check, CircleCheck, Clock, Close, Delete, Document, EditPen, Loading, Location, MagicStick, Monitor, Picture, Plus, RefreshLeft, Setting, VideoPause } from '@/components/icons'

import AssistantMessage from '@/components/assistant/AssistantMessage.vue'
import AssistantImagePreview from '@/components/assistant/AssistantImagePreview.vue'
import AiPermissionsOverlay from '@/components/assistant/AiPermissionsOverlay.vue'
import McpConfigDialog from '@/components/common/McpConfigDialog.vue'
import GenerationHintDialog from '@/components/assistant/GenerationHintDialog.vue'
import PermissionDeniedCard from '@/components/assistant/PermissionDeniedCard.vue'
import MaterialBoundaryCard from '@/components/assistant/MaterialBoundaryCard.vue'
import { confirmV2Outline, getV2Task, listV2Tasks, planV2Task, reviseV2Outline, type V2Task } from '@/api/aiAssistantV2'
import { planBadgesFromMeta } from '@/stores/assistant'
import { getApi } from '@/api/apis'
import TaskStepCard from '@/components/assistant/TaskStepCard.vue'
import TaskSummaryBar from '@/components/assistant/TaskSummaryBar.vue'
import {
  ACTIVE_TASK_STATUSES,
  missingAssetName,
  mergeTaskSnapshot,
  resolveCurrentTaskId,
  sortTasksForSummary,
  taskListTruncated as taskListTruncatedValue,
} from '@/components/assistant/taskFocus'
import { listMyAvailableAIConfigs, type AvailableAIConfig } from '@/api/aiProviders'
import { ElMessage, ElMessageBox, type DropdownInstance } from 'element-plus'
import { currentLocaleTag } from '@/locales'
import { shortId } from '@/utils/shortId'
import { deleteAssistantConversation, renameAssistantConversation, setAssistantConversationModel, uploadAssistantImages, type AssistantMessageImage } from '@/api/aiAssistant'
import {
  buildReplayFallbackContext,
  freezeAssistantContext, useAssistantStore, type ChatItem,
} from '@/stores/assistant'
import { useAssistantOverlayStore } from '@/stores/assistantOverlay'
import { useAssistantPageBridgeStore } from '@/stores/assistantPageBridge'
import {
  isNavigationIntent, mayBeCallLogQuery, mayBeCapabilityOverview,
} from '@/utils/assistantIntents'
import { ASK_AI_DRAFT_LIMIT, consumeAskAiHandoff, mergeAskAiDraft, type AskAiLogContext } from '@/utils/askAiHandoff'
import { AIInputImageError, compressImageFile } from '@/utils/aiImage'
import { specificErrorText, userFacingErrorText } from '@/utils/errorText'
import { nextPendingHint, pageStateRecord } from '@/utils/generationHint'
import { formatHistoryTime } from '@/utils/datetime'
import {
  AI_BALL_DRAG_THRESHOLD,
  clampBallPosition,
  clearBallPosition,
  layoutViewportSize,
  readBallPosition,
  saveBallPosition,
  type BallPosition,
} from '@/utils/assistantBallPosition'
import {
  OVERLAY_LABEL_KEYS,
  PAGE_LABEL_KEYS,
  pageKeyForRoute,
  pageLabelKey,
} from '@/utils/assistantPageContext'
import { routeDiffCard } from '@/utils/assistantActionRoute'
import { permissionActionsFrom } from '@/utils/assistantChatItem'
import type { ActionCardState, AssistantContext, AssistantContextItem } from '@/api/aiAssistant'

const { t } = useI18n()
const route = useRoute()
const router = useRouter()
const store = useAssistantStore()
const overlayStore = useAssistantOverlayStore()
const bridge = useAssistantPageBridgeStore()
/* 页面桥顶部的实时页面（示例编辑器 / 数据银行操作）；栈顶无有效 provider 时为 null。 */
const activePage = computed(() => bridge.activePage())

// 手册抽屉由 App.vue 提供；默认空函数保证单独挂载时不炸
const openManual = inject<(anchor?: string) => void>('openManual', () => {})

/**
 * 收起态悬浮球的位置与拖拽态。
 * 位置是视口坐标（左上角）；无记录时返回 undefined，继续走 CSS 的右下角默认位。
 */
const ballEl = ref<HTMLButtonElement | null>(null)
const ballPos = ref<BallPosition | null>(readBallPosition())
const ballDragging = ref(false)
let ballDrag: {
  pointerId: number
  startX: number
  startY: number
  originX: number
  originY: number
  width: number
  height: number
  moved: boolean
} | null = null
/** 拖拽结束会补发一次 click；用一次性标记吞掉它，避免顺手打开面板。 */
let suppressBallClick = false
let ballDragRaf: number | null = null
let ballPendingDx = 0
let ballPendingDy = 0
let resizeClampRaf: number | null = null

function cancelBallDragRaf(): void {
  if (ballDragRaf !== null) {
    cancelAnimationFrame(ballDragRaf)
    ballDragRaf = null
  }
}

function onWindowResize(): void {
  if (store.open || resizeClampRaf !== null) return
  resizeClampRaf = requestAnimationFrame(() => {
    resizeClampRaf = null
    clampBallIntoViewport()
  })
}
const ballStyle = computed(() => ballPos.value
  ? {
      left: `${ballPos.value.x}px`,
      top: `${ballPos.value.y}px`,
      right: 'auto',
      bottom: 'auto',
    }
  : undefined)

const draft = ref('')
const draftConflictOpen = ref(false)
const incomingManualDraft = ref('')

function onDraftConflictCancel() {
  draftConflictOpen.value = false
  incomingManualDraft.value = ''
}

function onDraftConflictAppend() {
  draft.value = mergeAskAiDraft(draft.value, incomingManualDraft.value)
  draftConflictOpen.value = false
  incomingManualDraft.value = ''
  void nextTick(() => inputRef.value?.focus?.())
}

function onDraftConflictReplace() {
  draft.value = incomingManualDraft.value.slice(0, ASK_AI_DRAFT_LIMIT)
  draftConflictOpen.value = false
  incomingManualDraft.value = ''
  void nextTick(() => inputRef.value?.focus?.())
}
const planning = ref(false)
/* 已上传、待随本条消息发送的图片。 */
interface PendingImage {
  id: string
  width: number
  height: number
  previewUrl: string
}
const pendingImages = ref<PendingImage[]>([])
const uploading = ref(false)
const fileInputRef = ref<HTMLInputElement | null>(null)
/** 发送提示里的保留天数（来自后端系统设置，取不到时用默认 7）。 */
const retentionDays = computed(() => store.config?.image_retention_days ?? 7)
/** 图片总开关唯一判据；配置未加载时保持默认可用，显式 false 才隐藏。 */
const imageEnabled = computed(() => store.config?.image_enabled !== false)
/** 单条消息上限：后端 /assistant/config 下发，配置未加载时回落 6。 */
const imageLimit = computed(() => store.config?.image_per_message_max ?? 6)
const previewOpen = ref(false)
const previewSrc = ref<string | null>(null)

function openPendingPreview(img: PendingImage) {
  if (!img.previewUrl) return
  previewSrc.value = img.previewUrl
  previewOpen.value = true
}

function closePreview() {
  previewOpen.value = false
  previewSrc.value = null
}

watch(imageEnabled, (enabled) => {
  if (!enabled) clearPendingImages()
})
// plan 在途序号与中止句柄：切会话/新会话/卸载时推进并中止在途 SSE fetch，
// 既丢弃晚到响应又让服务端及时清理预落库回合。
let planSeq = 0
let planAbortController: AbortController | null = null
function abortInFlightPlan() {
  if (planAbortController) {
    planAbortController.abort()
    planAbortController = null
  }
}
const outlineBusyTaskId = ref<string | null>(null)
const outlinePendingMessage = ref<ChatItem | null>(null)
const authoritativeTasks = ref<Record<string, V2Task>>({})
let outlineActionSeq = 0
let outlineAbortController: AbortController | null = null
function abortInFlightOutlineAction(): void {
  // 推进代际：切会话/新会话/卸载后，在途回调、catch、finally 一律作废。
  outlineActionSeq += 1
  if (outlineAbortController) {
    outlineAbortController.abort()
    outlineAbortController = null
  }
  outlineBusyTaskId.value = null
  outlinePendingMessage.value = null
}
/* 生成前补充示例（可选） ---------- */
const hintDialogVisible = ref(false)
const hintCapability = ref<'generate_template' | 'generate_sql'>('generate_template')
/**
 * 本次 /stream 成功前保留的 hint（内存态，刷新即丢）。迁移只走 nextPendingHint：
 * 提交换入、发送失败沿用、成功/取消清空；不写 store、localStorage / sessionStorage。
 */
const pendingHint = ref('')
/** hint 所属的用户输入：只有同一句重试才复用，避免把上一问的示例带进新问题。 */
const pendingHintText = ref('')
let hintResolve: ((hint: string) => void) | null = null
/**
 * 回归修复：grant 卡「同意并继续」重放同一句用户消息时，必须沿用
 * 本轮 /stream 的请求级页面上下文与示例说明。整份 opts 只存内存（键是
 * store.messages 里的用户消息对象，历史卡不恢复），不写消息 / 会话 / 存储。
 */
type ReplayOpts = {
  selectedConfigId: string | null
  opts: NonNullable<Parameters<typeof store.send>[2]>
  /** P1-2（T3c）：首次发送时的上下文快照，授权后重放沿用同一轮项目/页面。 */
  turnContext: ReturnType<typeof currentContext>
}
const replayOpts = new WeakMap<object, ReplayOpts>()

/** 打开浮层并等待用户提交（空串 = 直接生成 / 关闭 / ESC / 遮罩）。 */
function requestGenerationHint(
  capability: 'generate_template' | 'generate_sql',
): Promise<string> {
  hintCapability.value = capability
  hintDialogVisible.value = true
  return new Promise<string>((resolve) => {
    hintResolve = resolve
  })
}

function settleGenerationHint(hint: string): void {
  const resolve = hintResolve
  hintResolve = null
  hintDialogVisible.value = false
  resolve?.(hint)
}

function onGenerationHintSubmit(hint: string): void {
  settleGenerationHint(hint)
}

/** 切会话 / 新会话 / 卸载：解除 await，避免 submit 悬在浮层上。 */
function dismissGenerationHint(): void {
  if (!hintResolve) return
  settleGenerationHint('')
}

// 本会话新规划的任务缓存：卡片渲染的本地路径（—任务分支不重拉
// 服务端消息，本地乐观气泡即真相源；历史恢复走 taskId 路径自行首拉）。
const taskCards = ref<V2Task[]>([])

/* 会话内多任务摘要条与共享轮询 ---------- */
// 服务端任务列表是摘要条的事实源；taskCards 只做新规划首屏与卡片回写缓存。
const taskList = ref<V2Task[]>([])
const currentTaskId = ref<string | null>(null)
const taskListLoading = ref(false)
const taskListError = ref(false)
/** 列表是否已就绪（成功或失败都算）：历史卡等它来补拉详情，避免恢复时 N 个请求。 */
const taskListReady = ref(false)
/** 只保存本地规划路径的 taskId → 参考图；历史恢复没有键，卡片提示不可用。 */
const taskImages = ref<Map<string, AssistantMessageImage[]>>(new Map())
/**
 * 0 步回答申报本地素材缺失时，聊天流末尾的附加行动卡。
 * text 保留原提问（回填输入框复用）；fileName 为空串表示未申报文件名。
 */
const materialBoundary = ref<{ text: string; fileName: string } | null>(null)
let taskListTimer: ReturnType<typeof setInterval> | undefined
let taskListInFlight = false
/** 列表请求代际：切会话/新会话后旧响应（含失败）一律丢弃。 */
let taskListSeq = 0
const sortedTaskList = computed(() => sortTasksForSummary(taskList.value))
const taskListTruncated = computed(() => taskListTruncatedValue(taskList.value))

/** 列表项是摘要缓存（服务端 plan 为 {}）：合入完整快照时保留列表既有的 plan。 */
function mergeSummaryTask(updated: V2Task): void {
  const index = taskList.value.findIndex((item) => item.id === updated.id)
  if (index >= 0) {
    taskList.value.splice(index, 1, { ...updated, plan: taskList.value[index].plan })
  } else {
    taskList.value.push({ ...updated, plan: {} })
  }
}

/** 会话代际变化：清空列表与图片缓存，并作废在途请求。 */
function resetTaskState(): void {
  taskListSeq += 1
  taskListInFlight = false
  taskListLoading.value = false
  taskList.value = []
  currentTaskId.value = null
  taskListError.value = false
  taskListReady.value = false
  taskImages.value = new Map()
  authoritativeTasks.value = {}
}

/** 新任务已落地：在途列表响应不含它，回填会把新任务折叠回旧任务。
 *  作废代际的同时清掉在途标记，否则旧请求的 finally 不再匹配、后续刷新被永久跳过。 */
function invalidateTaskListResponses(): void {
  taskListSeq += 1
  taskListInFlight = false
  taskListLoading.value = false
}

function isSameStepList(prev: V2Task['steps'], next: V2Task['steps']): boolean {
  if (prev.length !== next.length) return false
  for (let i = 0; i < prev.length; i += 1) {
    const a = prev[i]
    const b = next[i]
    if (
      a.step_key !== b.step_key
      || a.status !== b.status
      || (a.attempts ?? 0) !== (b.attempts ?? 0)
      || (a.error_code ?? null) !== (b.error_code ?? null)
      || (a.approval_digest ?? null) !== (b.approval_digest ?? null)
    ) {
      return false
    }
  }
  return true
}

function isSameStringList(prev: string[] = [], next: string[] = []): boolean {
  if (prev.length !== next.length) return false
  for (let i = 0; i < prev.length; i += 1) {
    if (prev[i] !== next[i]) return false
  }
  return true
}

function isSameTaskList(prev: V2Task[], next: V2Task[]): boolean {
  if (prev.length !== next.length) return false
  for (let i = 0; i < prev.length; i += 1) {
    const a = prev[i]
    const b = next[i]
    if (
      a.id !== b.id
      || a.status !== b.status
      || a.updated_at !== b.updated_at
      || (a.revision ?? 1) !== (b.revision ?? 1)
      || (a.plan_version ?? 1) !== (b.plan_version ?? 1)
      || a.goal !== b.goal
      || (a.summary ?? null) !== (b.summary ?? null)
      || (a.clarifications?.length ?? 0) !== (b.clarifications?.length ?? 0)
      || !isSameStringList(a.allowed_actions, b.allowed_actions)
      || !isSameStepList(a.steps ?? [], b.steps ?? [])
    ) {
      return false
    }
  }
  return true
}

function shouldPollTaskList(): boolean {
  if (!store.open || store.conversationId == null) return false
  if (planning.value || taskListError.value) return true
  if (taskList.value.some((item) => ACTIVE_TASK_STATUSES.includes(item.status))) return true
  return taskCards.value.some((item) => ACTIVE_TASK_STATUSES.includes(item.status))
}

async function refreshTaskList(): Promise<void> {
  if (taskListInFlight || store.conversationId == null) return
  const conversationId = store.conversationId
  const sequence = ++taskListSeq
  taskListInFlight = true
  taskListLoading.value = true
  try {
    const list = await listV2Tasks(conversationId, { silent: true })
    // 代际 + 会话双重判据：A 会话的晚到响应不得回填 B 会话。
    if (sequence !== taskListSeq) return
    if (store.conversationId !== conversationId) return
    if (!isSameTaskList(taskList.value, list)) {
      taskList.value = list
    }
    taskListError.value = false
    mergeTaskCardsWithList(list)
    // 列表被 50 条上限截断时，不在响应里的已选任务不能当成已消失。
    currentTaskId.value = resolveCurrentTaskId(
      currentTaskId.value, list, taskListTruncatedValue(list),
    )
  } catch {
    if (sequence !== taskListSeq) return
    taskListError.value = true
  } finally {
    if (sequence === taskListSeq) {
      taskListInFlight = false
      taskListLoading.value = false
      // 成功与失败都算「已就绪」：失败时历史卡也各补一次详情（refresh 自带去重）。
      taskListReady.value = true
      syncTaskListPolling()
    }
  }
}

/** 仅在面板打开、有会话且存在活跃任务（或规划中/出错重试）时维持 3s 轮询；页面隐藏时跳过本轮。 */
function syncTaskListPolling(): void {
  if (shouldPollTaskList()) {
    if (taskListTimer !== undefined) return
    taskListTimer = setInterval(() => {
      if (!document.hidden) void refreshTaskList()
    }, 3000)
    return
  }
  if (taskListTimer !== undefined) {
    clearInterval(taskListTimer)
    taskListTimer = undefined
  }
}

/** 摘要条/折叠卡定位：切当前任务后滚动到对应卡片（不卸载其它卡）。 */
function selectTask(id: string): void {
  currentTaskId.value = id
  void nextTick(() => {
    document.getElementById('ai-task-card-' + id)?.scrollIntoView({ block: 'nearest' })
  })
}

/** 卡片把最新快照回写缓存：历史浮层开关等重挂载场景不能退回旧 initialTask。 */
function onTaskUpdated(updated: V2Task): void {
  const index = taskCards.value.findIndex((item) => item.id === updated.id)
  if (index >= 0) taskCards.value.splice(index, 1, updated)
  else taskCards.value.push(updated)
  // 非当前任务卡完成时摘要条状态跟着更新；列表项保留 plan: {} 摘要缓存。
  mergeSummaryTask(updated)
  syncTaskListPolling()
}

/** 列表快照每 3s 到达：把它合进 taskCards 里的完整任务，折叠卡才能通过
 *  initialTask 吸收后台完成/暂停/恢复。mergeTaskSnapshot 只覆盖列表级字段，
 *  保留卡片的 plan/input/output/form/impact；无变化不换引用，避免渲染循环。 */
function mergeTaskCardsWithList(list: V2Task[]): void {
  if (!taskCards.value.length) return
  const byId = new Map(list.map((task) => [task.id, task]))
  let changed = false
  const next = taskCards.value.map((card) => {
    // 当前卡有自己的全量轮询；列表载荷缺 output.prefill，不能作为它的状态源。
    if (card.id === currentTaskId.value) return card
    const snapshot = byId.get(card.id)
    if (!snapshot) return card
    const merged = mergeTaskSnapshot(card, snapshot)
    if (merged !== card) changed = true
    return merged
  })
  if (changed) taskCards.value = next
}

/** 0 步任务没有可执行内容，把焦点交还输入框补充上下文。 */
function focusComposer(): void {
  void nextTick(() => inputRef.value?.focus?.())
}

/** 去当前项目资源库上传本地文件；没有项目上下文时保留卡片并提示。 */
function openMaterialAssets(): void {
  const routeId = typeof route.params.id === 'string' ? route.params.id.trim() : ''
  const projectId = store.context?.project_id || routeId
  if (projectId) {
    void router.push({ name: 'workbench-assets', params: { id: projectId } })
    return
  }
  ElMessage.warning(t('aiAssistant.v2MaterialNeedProject'))
}

/** 人工接力检查点跳转：数据源配置直达项目设置数据源页签，资源上传去资源库，其它去工作台首页。 */
function openCheckpointTarget(projectId: string, actionKind: string): void {
  if (!projectId) return
  if (actionKind === 'configure_datasource') {
    void router.push({
      name: 'project-settings',
      params: { id: projectId },
      query: { tab: 'datasources' },
    })
    return
  }
  const name = actionKind === 'upload_asset'
    ? 'workbench-assets'
    : 'workbench-home'
  void router.push({ name, params: { id: projectId } })
}

function replanMaterialBoundary(): void {
  if (!materialBoundary.value) return
  draft.value = materialBoundary.value.text
  materialBoundary.value = null
  focusComposer()
}
const historyOpen = ref(false)
/* 历史与权限浮层互斥（同一 .ai-content 覆盖层，避免互相遮挡）。 */
function toggleHistory(): void {
  historyOpen.value = !historyOpen.value
  if (historyOpen.value) store.closeAssistantPermissions()
}
function openPermissions(): void {
  historyOpen.value = false
  store.openAssistantPermissions()
}
const historyQuery = ref('')
const modelOptions = shallowRef<AvailableAIConfig[]>([])
// 空列表与「还在加载」是两回事：加载完成前仍渲染下拉（显示当前默认），
// 避免打开面板瞬间先闪一下「暂无启用模型」再跳回真实模型名。
const modelOptionsLoaded = ref(false)
const selectedModelId = ref<string | null>(null)
const modelDropdownRef = ref<DropdownInstance>()
// 触发按钮里优先显示模型 ID：配置名可能很长，`name · model` 在 420px 面板里
// 会被截成「S...」，用户反而看不到自己选的是哪个模型。完整名称放 title。
const selectedModelLabel = computed(() => {
  if (selectedModelId.value != null) {
    const selected = modelOptions.value.find(item => item.id === selectedModelId.value)
    return selected ? selected.model : t('aiAssistant.modelUnavailable')
  }
  const effectiveDefault = modelOptions.value.find(item => item.is_effective_default)
  return effectiveDefault
    ? effectiveDefault.model
    : (store.config?.model || t('aiAssistant.modelDefault'))
})
const selectedModelTitle = computed(() => {
  if (selectedModelId.value != null) {
    const selected = modelOptions.value.find(item => item.id === selectedModelId.value)
    return selected ? `${selected.name} · ${selected.model}` : t('aiAssistant.modelUnavailable')
  }
  const effectiveDefault = modelOptions.value.find(item => item.is_effective_default)
  return effectiveDefault
    ? `${effectiveDefault.name} · ${effectiveDefault.model}`
    : (store.config?.model || t('aiAssistant.modelDefault'))
})
/** 加载完成且一个可用模型都没有：下部合并为空态卡，警告/模型行/上下文托盘全部收起。 */
const noModelAvailable = computed(() =>
  modelOptionsLoaded.value && modelOptions.value.length === 0,
)
/**
 * 模型名超长时：静止态单行省略号，悬停/聚焦后按实测溢出量跑马灯。
 * 只有真的溢出才启动（短名不会被推着动）；距离多留 12px 呼吸位。
 * 动画只用 transform（合成层，不触发布局）；恒速 30px/s，单程限幅 0.9–8s，
 * 关键帧在两端各留 22% 的停顿（用户两次要求极点多停一会），避免 ease-in-out
 * 在固定位置长时间近似静止。
 * prefers-reduced-motion / 触摸设备在样式层关掉覆盖层，静态省略号与 title 兜底。
 */
function startModelMarquee(event: Event): void {
  const row = event.currentTarget as HTMLElement | null
  const text = row?.querySelector<HTMLElement>('.ai-model-option-text')
  if (!row || !text) return
  const overflow = Math.ceil(text.scrollWidth - text.clientWidth)
  if (overflow <= 0) {
    row.classList.remove('is-marquee')
    return
  }
  const distance = overflow + 12
  // 关键帧：0–22% 起点停，22–50% 位移，50–72% 终点停，72–100% 返回；
  // 单程位移占 28% 周期，所以整个周期 = 单程时长 / 0.28。
  // 两端各停 22%，中间恒速 30px/s。
  const move = Math.min(8, Math.max(0.9, distance / 30))
  const duration = move / 0.28
  row.style.setProperty('--ai-model-marquee-distance', `${distance}px`)
  row.style.setProperty(
    '--ai-model-marquee-duration',
    `${Math.round(duration * 100) / 100}s`,
  )
  row.classList.add('is-marquee')
}
function stopModelMarquee(event: Event): void {
  const row = event.currentTarget as HTMLElement | null
  row?.classList.remove('is-marquee')
}
const editingConversationId = ref<string | null>(null)
const editingTitle = ref('')
const filteredConversations = computed(() => store.conversations)
const conversationGroups = computed(() => {
  const today = new Date()
  today.setHours(0, 0, 0, 0)
  const yesterday = new Date(today)
  yesterday.setDate(yesterday.getDate() - 1)
  const week = new Date(today)
  week.setDate(week.getDate() - 7)
  const groups = new Map<string, { key: string; label: string; items: typeof filteredConversations.value }>()
  for (const item of filteredConversations.value) {
    const date = new Date(item.updated_at)
    const day = new Date(date)
    day.setHours(0, 0, 0, 0)
    const key = day >= today ? 'today' : day >= yesterday ? 'yesterday' : day >= week ? 'week' : 'earlier'
    if (!groups.has(key)) {
      const labels: Record<string, string> = {
        today: t('aiAssistant.historyToday'),
        yesterday: t('aiAssistant.historyYesterday'),
        week: t('aiAssistant.historyLast7Days'),
        earlier: t('aiAssistant.historyEarlier'),
      }
      groups.set(key, { key, label: labels[key], items: [] })
    }
    groups.get(key)!.items.push(item)
  }
  return [...groups.values()]
})
const activeConversationTitle = computed(() => store.conversations.find((item) => item.id === store.conversationId)?.title || t('aiAssistant.newChat'))

/* 上下文托盘 ---------- */
// 上下文不再「自动附带当前页面」——默认空，用户点「添加上下文」
// 才把当前实体（接口/页面/弹窗）作为一条加入；切换页面不自动增删已有条目
// （A+B 素材模型：用户可加两条不同接口做「参考 A 改 B」）。
const contextItems = ref<AssistantContextItem[]>([])
const contextPlaceholder = ref<string | null>(null)
const composerPlaceholder = computed(() => contextPlaceholder.value || t('aiAssistant.placeholder'))
const hasLogContext = computed(() => contextItems.value.some((item) => item.kind === 'log'))
let clientIdSeq = 0

/** 会话内唯一 client_id（c1,c2,…）；plan 响应用它回指条目。 */
function nextClientId(): string {
  clientIdSeq += 1
  return `c${clientIdSeq}`
}

// 当前接口实体：workbench-api 页 + api_id 才可选；标签带 method+path 便于
// 区分同路由不同接口（用户裁决：「同地址必须能区分出来」）。method/path
// 懒加载（getApi 一次缓存）——dock 不引视图层 store，避免耦合。
const API_META_TTL_MS = 30_000
const API_META_MAX_ENTRIES = 200
const apiMetaCache = new Map<string, { method?: string; path?: string; ts: number }>()
async function fetchApiMeta(projectId: string, apiId: string): Promise<{ method?: string; path?: string } | null> {
  const cacheKey = `${projectId}:${apiId}`
  const hit = apiMetaCache.get(cacheKey)
  if (hit && Date.now() - hit.ts < API_META_TTL_MS) {
    apiMetaCache.delete(cacheKey)
    apiMetaCache.set(cacheKey, hit)
    return hit
  }
  try {
    const { data } = await getApi(projectId, apiId, { silent: true })
    const meta = { method: data.method, path: data.path, ts: Date.now() }
    apiMetaCache.delete(cacheKey)
    apiMetaCache.set(cacheKey, meta)
    if (apiMetaCache.size > API_META_MAX_ENTRIES) {
      const oldestKey = apiMetaCache.keys().next().value
      if (oldestKey !== undefined) apiMetaCache.delete(oldestKey)
    }
    return meta
  } catch {
    return null
  }
}

const currentApiOption = ref<{ id: string; label: string } | null>(null)
watch(
  () => [route.name, route.params.id, route.params.apiId] as const,
  async ([name, projectIdRaw, apiId]) => {
    const pid = typeof projectIdRaw === 'string' ? projectIdRaw.trim() : ''
    const id = typeof apiId === 'string' ? apiId.trim() : ''
    if (name !== 'workbench-api' || !pid || !id) {
      currentApiOption.value = null
      return
    }
    const meta = await fetchApiMeta(pid, id)
    if (route.name !== 'workbench-api' || String(route.params.apiId ?? '').trim() !== id) return
    const tail = meta?.method && meta?.path
      ? `${meta.method.toUpperCase()} ${meta.path}`
      : `#${shortId(id)}`
    currentApiOption.value = { id, label: tail }
  },
  { immediate: true },
)

const pageOptions = Object.keys(PAGE_LABEL_KEYS)
const activeOverlayKey = computed(() => overlayStore.current?.key ?? null)
const activeOverlayLabelKey = computed(() => (
  activeOverlayKey.value ? OVERLAY_LABEL_KEYS[activeOverlayKey.value] : ''
))

/** 当前页面/弹窗实体是否已在托盘（菜单里打勾+禁用，防重复）。 */
function isItemAdded(kind: 'page' | 'overlay', key: string): boolean {
  return contextItems.value.some((item) => item.kind === kind && item.key === key)
}
function isApiAdded(id: string): boolean {
  return contextItems.value.some((item) => item.kind === 'api' && item.id === id)
}

function addItem(kind: 'api' | 'page' | 'overlay', payload: { id?: string; key?: string; label: string }): void {
  // 已存在则不加（幂等：菜单已禁用，防御直调）
  if (kind === 'api' && payload.id != null && isApiAdded(payload.id)) return
  if (kind !== 'api' && payload.key && isItemAdded(kind, payload.key)) return
  contextItems.value.push({
    client_id: nextClientId(),
    kind,
    id: payload.id,
    key: payload.key,
    label: payload.label,
  })
  syncContext()
}

function addLogItem(log: AskAiLogContext): void {
  const others = contextItems.value.filter((item) => item.kind !== 'log')
  others.push({
    client_id: nextClientId(),
    kind: 'log',
    id: log.id,
    label: log.label,
  })
  contextItems.value = others
  syncContext()
}

function removeItem(clientId: string): void {
  const removed = contextItems.value.find((item) => item.client_id === clientId)
  contextItems.value = contextItems.value.filter((item) => item.client_id !== clientId)
  if (removed?.kind === 'log' && !contextItems.value.some((item) => item.kind === 'log')) {
    contextPlaceholder.value = null
  }
  syncContext()
}

function onContextCommand(command: string): void {
  const sepIdx = command.indexOf(':')
  const kind = sepIdx >= 0 ? command.slice(0, sepIdx) : command
  const rawKey = sepIdx >= 0 ? command.slice(sepIdx + 1) : ''
  if (kind === 'api') {
    const apiId = rawKey.trim()
    if (!apiId) return
    const option = currentApiOption.value
    if (!option || option.id !== apiId) return
    addItem('api', { id: apiId, label: option.label })
  } else if (kind === 'page') {
    if (pageKeyForRoute(rawKey) !== rawKey || !pageLabelKey(rawKey)) return
    addItem('page', { key: rawKey, label: t(pageLabelKey(rawKey)!) })
  } else if (kind === 'overlay') {
    if (rawKey !== activeOverlayKey.value) return
    addItem('overlay', { key: rawKey, label: t(activeOverlayLabelKey.value) })
  }
}

/** 托盘改动立刻同步到 store：发送读的是 store.context。 */
function syncContext(): void {
  store.updateContext(currentContext())
}

const bodyEl = ref<HTMLElement | null>(null)
const inputRef = ref<{ focus?: () => void } | null>(null)

/**
 * 单条消息的字符上限，必须与后端 `prompt.MESSAGE_LIMIT` 一致
 * （守卫 scripts/ai-assistant-dock.test.mts 直接读后端源码对账）。
 *
 * 后端会按同一个数截断，所以超出的部分即使发出去也到不了模型 ——
 * 在前端挡住，用户当场看得见被截了，而不是发完才发现答案对不上。
 */
const MESSAGE_LIMIT = 4000
const mcpConfigDialogOpen = ref(false)
const assistantMode = computed(() => store.config?.web_ai_assistant_mode ?? 'full')
const isModeDisabled = computed(() => assistantMode.value === 'disabled')
const isModeLite = computed(() => assistantMode.value === 'lite')

const canSend = computed(() => {
  if (isModeDisabled.value || isModeLite.value) return false
  const text = draft.value.trim()
  if (!text || planning.value || uploading.value || outlineBusyTaskId.value !== null) return false
  // 导航、能力总览与调用日志诊断都不依赖模型：无 AI 配置时也必须能发。
  // 日志问题的真正回答由后端确定性事实回答兜底。
  if (isNavigationIntent(text) || mayBeCapabilityOverview(text)
      || mayBeCallLogQuery(text) || hasLogContext.value) return true
  if (selectedModelId.value != null) return true
  return store.config?.configured !== false
})

/* 当前上下文：route/project_id 照旧发送；items 是显式托盘条目。 */
function currentContext(): AssistantContext {
  const params = route.params as Record<string, string | string[] | undefined>
  const pid = typeof params.id === 'string' ? params.id.trim() : ''
  const aid = typeof params.apiId === 'string' ? params.apiId.trim() : ''
  const logItem = contextItems.value.find((item) => item.kind === 'log')
  return {
    route: route.path,
    items: contextItems.value.map((item) => ({ ...item })),
    project_id: pid || null,
    api_id: aid || null,
    log_id: logItem?.id ?? null,
  }
}

/**
 * 悬浮球的**布局**坐标与尺寸。
 * 不能用 getBoundingClientRect：hover 的 translateY(-3px)/scale(1.03) 会被算进去，
 * 拖拽起点因此偏移，且悬停过渡（180ms）期间读数还会随时序漂移。
 * fixed 元素的 computed left/top 是不含 transform 的 used value。
 */
function ballLayoutRect(): { x: number; y: number; width: number; height: number } {
  const el = ballEl.value
  if (!el) return { x: 0, y: 0, width: 0, height: 0 }
  const cs = getComputedStyle(el)
  const left = Number.parseFloat(cs.left)
  const top = Number.parseFloat(cs.top)
  const rect = Number.isFinite(left) && Number.isFinite(top) ? null : el.getBoundingClientRect()
  return {
    x: Number.isFinite(left) ? left : rect?.left ?? 0,
    y: Number.isFinite(top) ? top : rect?.top ?? 0,
    width: el.offsetWidth,
    height: el.offsetHeight,
  }
}

/** 把记录位置夹回当前视口；窗口缩小/关闭面板后调用。 */
function clampBallIntoViewport(): void {
  if (!ballPos.value || !ballEl.value) return
  const layout = ballLayoutRect()
  const next = clampBallPosition(
    ballPos.value,
    { width: layout.width, height: layout.height },
    layoutViewportSize(),
  )
  if (next.x === ballPos.value.x && next.y === ballPos.value.y) return
  ballPos.value = next
  saveBallPosition(next)
}

function onBallPointerDown(e: PointerEvent): void {
  // 只响应主键/单指；右键留给复位。
  if (e.button !== 0) return
  const el = ballEl.value
  if (!el) return
  const layout = ballLayoutRect()
  ballDrag = {
    pointerId: e.pointerId,
    startX: e.clientX,
    startY: e.clientY,
    originX: layout.x,
    originY: layout.y,
    width: layout.width,
    height: layout.height,
    moved: false,
  }
  el.setPointerCapture(e.pointerId)
}

function onBallPointerMove(e: PointerEvent): void {
  const drag = ballDrag
  if (!drag || drag.pointerId !== e.pointerId) return
  const dx = e.clientX - drag.startX
  const dy = e.clientY - drag.startY
  // 阈值内仍算点击：不进入拖拽，也不拦截随后的 click。
  if (!drag.moved && Math.hypot(dx, dy) < AI_BALL_DRAG_THRESHOLD) return
  drag.moved = true
  ballDragging.value = true
  ballPendingDx = dx
  ballPendingDy = dy
  if (ballDragRaf === null) {
    ballDragRaf = requestAnimationFrame(() => {
      ballDragRaf = null
      if (ballDrag !== drag || !ballEl.value) return
      ballPos.value = clampBallPosition(
        { x: drag.originX + ballPendingDx, y: drag.originY + ballPendingDy },
        { width: drag.width, height: drag.height },
        layoutViewportSize(),
      )
    })
  }
  e.preventDefault()
}

function endBallDrag(e: PointerEvent): void {
  const drag = ballDrag
  if (!drag || drag.pointerId !== e.pointerId) return
  cancelBallDragRaf()
  ballDrag = null
  ballDragging.value = false
  const el = ballEl.value
  if (el?.hasPointerCapture?.(e.pointerId)) el.releasePointerCapture(e.pointerId)
  if (!drag.moved) return
  if (el) {
    ballPos.value = clampBallPosition(
      { x: drag.originX + (e.clientX - drag.startX), y: drag.originY + (e.clientY - drag.startY) },
      { width: drag.width, height: drag.height },
      layoutViewportSize(),
    )
  }
  if (ballPos.value) saveBallPosition(ballPos.value)
  // click 在 pointerup 后同一任务内补发：只吞这一下，随后自动解除标记。
  suppressBallClick = true
  window.setTimeout(() => { suppressBallClick = false }, 0)
}

function onBallPointerUp(e: PointerEvent): void {
  endBallDrag(e)
}

function onBallPointerCancel(e: PointerEvent): void {
  endBallDrag(e)
}

function onBallClick(): void {
  if (suppressBallClick) {
    suppressBallClick = false
    return
  }
  toggle()
}

function resetBall(): void {
  cancelBallDragRaf()
  ballPos.value = null
  ballDragging.value = false
  ballDrag = null
  clearBallPosition()
}

/** 键盘兜底：方向键 ±16px 微调，Home 回默认位（拖拽只覆盖指针用户）。 */
function onBallKeydown(e: KeyboardEvent): void {
  if (!ballEl.value) return
  if (e.key === 'Home') {
    e.preventDefault()
    resetBall()
    return
  }
  const deltas: Record<string, [number, number]> = {
    ArrowLeft: [-16, 0],
    ArrowRight: [16, 0],
    ArrowUp: [0, -16],
    ArrowDown: [0, 16],
  }
  const delta = deltas[e.key]
  if (!delta) return
  e.preventDefault()
  const layout = ballLayoutRect()
  const base = ballPos.value ?? { x: layout.x, y: layout.y }
  const next = clampBallPosition(
    { x: base.x + delta[0], y: base.y + delta[1] },
    { width: layout.width, height: layout.height },
    layoutViewportSize(),
  )
  ballPos.value = next
  saveBallPosition(next)
}

onMounted(() => {
  window.addEventListener('resize', onWindowResize)
  // 刷新时视口可能比上次小：首帧后立刻夹一次，避免球停在视口外。
  void nextTick(clampBallIntoViewport)
})

watch(() => store.open, (open) => {
  // 面板展开时球被 v-if 卸载；关闭后按记录位置重新渲染并再夹一次。
  if (!open) void nextTick(clampBallIntoViewport)
})

function toggle() {
  void store.openAssistant(currentContext())
}

function useQuickPrompt(key: string) {
  draft.value = t(key)
  void nextTick(() => inputRef.value?.focus?.())
}

// 上下文随页面更新（spec D3）：会话不丢，但提问打向当前这一页。
// 契约：**只**同步 route/project_id——条目是用户显式添加的，
// 切换页面不自动增删（A+B 素材模型）；切项目才清空（见下）。
watch(
  () => route.fullPath,
  () => {
    // 切项目 → 条目里的接口/页面属于旧项目，引用会全部 missing：清空并提示。
    const params = route.params as Record<string, string | string[] | undefined>
    const nextProjectId = (typeof params.id === 'string' ? params.id.trim() : '') || null
    if (
      contextItems.value.length
      && (store.context?.project_id ?? null) !== nextProjectId
    ) {
      contextItems.value = []
      contextPlaceholder.value = null
      ElMessage.info(t('aiAssistant.contextClearedByProjectSwitch'))
    }
    store.updateContext(currentContext())
  },
)

/* 图片三入口（粘贴 / 拖拽 / 文件选择） ---- */

function pickImages() {
  fileInputRef.value?.click()
}

/** 压缩后上传；任一张失败只提示该张，成功的一张照常进入待发送区。 */
async function ingestImages(files: File[]) {
  // DOM 隐藏之外的硬门：配置途中变 false 也不读文件、不产生上传。
  if (!imageEnabled.value) return
  if (!files.length || uploading.value) return
  // 前端只负责提前收敛（后端上传/绑定仍会独立拒绝）：多选超出上限时保留
  // 前 N 张而不是整批丢弃，用户不会因为一次手滑白等一轮压缩上传。
  const available = Math.max(0, imageLimit.value - pendingImages.value.length)
  if (available <= 0) {
    ElMessage.warning(t('aiAssistant.imageLimitReached', { max: imageLimit.value }))
    return
  }
  const accepted = files.slice(0, available)
  if (accepted.length < files.length) {
    ElMessage.warning(t('aiAssistant.imageLimitReached', { max: imageLimit.value }))
  }
  uploading.value = true
  try {
    const prepared: Blob[] = []
    for (const file of accepted) {
      try {
        prepared.push(await compressImageFile(file))
      } catch (err) {
        if (err instanceof AIInputImageError && err.code === 'too-large') {
          ElMessage.warning(t('aiAssistant.imageTooLarge', { name: file.name }))
        } else if (err instanceof AIInputImageError && err.code === 'unsupported-type') {
          ElMessage.warning(t('aiAssistant.imageTypeUnsupported'))
        } else {
          ElMessage.error(t('aiAssistant.imageUploadFailed'))
        }
      }
    }
    if (!prepared.length) return
    const uploaded = await uploadAssistantImages(prepared)
    // 上传 await 期间管理员可能关掉总开关：watch 只清了当时的数组，
    // 这次在途结果若直接 push 会成为下一条消息的图片。
    if (!imageEnabled.value) {
      clearPendingImages()
      return
    }
    uploaded.forEach((item, index) => {
      const blob = prepared[index]
      pendingImages.value.push({
        id: item.id,
        width: item.width,
        height: item.height,
        previewUrl: blob ? URL.createObjectURL(blob) : '',
      })
    })
  } catch (err) {
    ElMessage.error(specificErrorText(err) || t('aiAssistant.imageUploadFailed'))
  } finally {
    uploading.value = false
  }
}

function onPaste(event: ClipboardEvent) {
  const files = Array.from(event.clipboardData?.files ?? [])
  if (!files.length) return
  event.preventDefault()
  void ingestImages(files)
}

function onDrop(event: DragEvent) {
  const files = Array.from(event.dataTransfer?.files ?? [])
  if (!files.length) return
  void ingestImages(files)
}

function onFilePicked(event: Event) {
  const input = event.target as HTMLInputElement
  const files = Array.from(input.files ?? [])
  // 清空 value：同一张图删掉后还能再次选择（不清空不会触发 change）
  input.value = ''
  void ingestImages(files)
}

function removeImage(id: string) {
  const target = pendingImages.value.find((img) => img.id === id)
  if (target?.previewUrl) URL.revokeObjectURL(target.previewUrl)
  pendingImages.value = pendingImages.value.filter((img) => img.id !== id)
}

function clearPendingImages() {
  for (const img of pendingImages.value) {
    if (img.previewUrl) URL.revokeObjectURL(img.previewUrl)
  }
  pendingImages.value = []
}

// 组件卸载（面板切走/登出）时释放 objectURL，避免长期占用内存；
// 若浮层仍在等待，同时解除 await（否则 submit 永远悬在未决 Promise 上）。
onBeforeUnmount(() => {
  window.removeEventListener('resize', onWindowResize)
  cancelBallDragRaf()
  if (resizeClampRaf !== null) {
    cancelAnimationFrame(resizeClampRaf)
    resizeClampRaf = null
  }
  // 卸载后迟到的 plan 结果不得再落进任何会话；浮层等待同时解除。
  planSeq++
  abortInFlightPlan()
  outlineActionSeq++
  abortInFlightOutlineAction()
  // 列表轮询与在途代际一并作废。
  taskListSeq += 1
  if (taskListTimer !== undefined) {
    clearInterval(taskListTimer)
    taskListTimer = undefined
  }
  clearPendingImages()
  dismissGenerationHint()
})

/** 本地乐观气泡的图片元数据（服务端历史消息由接口返回）。 */
function pendingImageMeta(): AssistantMessageImage[] {
  return pendingImages.value.map((img) => ({
    id: img.id,
    width: img.width,
    height: img.height,
    expired: false,
  }))
}

/** 回车发送，但输入法组词时不发。
 *
 * 拼音输入中按回车是「选候选词」，此时 keydown 带 isComposing（部分浏览器
 * 是 keyCode 229）。不挡的话半成品拼音被当成消息发出，草稿还清空 ——
 * 中文用户每条消息都可能踩到。
 */
function onEnter(e: KeyboardEvent) {
  if (e.isComposing || e.keyCode === 229) return
  void submit()
}

async function submit() {
  const text = draft.value.trim()
  if (!canSend.value || !text) return
  // 新提问不再展示上一轮的素材卡。
  materialBoundary.value = null
  // 开关关闭只丢弃待发送图片；纯文本仍按空 image_ids 正常发送。后端只拒
  // 带图请求，若这里整条 return 会把普通提问也静默吞掉。
  if (!imageEnabled.value) clearPendingImages()
  // 发送读 store.context：本地选中项（含刚移除的）必须先同步过去。
  syncContext()
  // P1-2（T3c）：本轮上下文快照必须在**任何 await 之前**取。plan 与随后的
  // /stream 各是一段网络等待，期间切项目会让一轮提问横跨两个项目；快照
  // 同时进 replayOpts，授权「同意并继续」重放仍属于同一轮。
  // F1：快照必须深冻结——只取引用挡不住后续就地改写字段。
  const turnContext = freezeAssistantContext(currentContext())!
  // 上一轮发送失败保留的 hint 只属于同一句输入：换问题按取消相丢弃，
  // 避免把 A 问题的示例悄悄带进 B 问题。
  const retainedHint = pendingHint.value && pendingHintText.value === text ? pendingHint.value : ''
  if (pendingHint.value && !retainedHint) {
    pendingHint.value = nextPendingHint('', 'cancel')
    pendingHintText.value = ''
  }
  const images = pendingImages.value.slice()
  const imageIds = images.map((img) => img.id)
  draft.value = ''
  if (isNavigationIntent(text)) {
    // 修复轮 D：导航分支不调模型。带图时明确拒绝并清空待发送区，避免图片
    // 静默残留到下一轮误发到另一个问题（后端同样拒带图的导航指令）。
    if (imageIds.length) {
      ElMessage.warning(t('aiAssistant.imageNavigationUnsupported'))
      clearPendingImages()
      if (!draft.value) draft.value = text
      return
    }
    const ok = await store.send(text, selectedModelId.value, { turnContext })
    if (!ok && !draft.value) draft.value = text
    return
  }
  // 处理中气泡：plan 在途的真实反馈，只声明「正在分析」，
  // 不伪造后续阶段；三条出路（任务卡/转问答/失败）都会摘掉它。
  const localUser: ChatItem = {
    id: null, role: 'user', content: text, citations: [], navigate: null,
    error: null, notice: null, pending: false, action: null, taskId: null,
    planTargets: [], images: pendingImageMeta(),
    permissionDenied: permissionActionsFrom(undefined) ?? [],
  }
  // 必须是 reactive 代理：权限拒绝分支直接改这几个字段，裸对象不会触发渲染
  // （store.push 裸对象后改局部变量，子组件 props 引用不变就不再重渲染）。
  const pending = reactive<ChatItem>({
    id: null, role: 'assistant', content: '',
    citations: [], navigate: null, error: null, notice: null,
    pending: true, loadingText: t('aiAssistant.analyzing'),
    action: null, taskId: null, planTargets: [],
    permissionDenied: permissionActionsFrom(undefined) ?? [],
  })
  const dropLocal = () => {
    for (const item of [pending, localUser]) {
      const idx = store.messages.indexOf(item)
      if (idx >= 0) store.messages.splice(idx, 1)
    }
  }
  planning.value = true
  // plan 在途作废序号：用户在「分析中」的 1-4s 窗口里点「新会话」/切历史
  // 是自然行为，plan 返回时若已切走，结果必须整组丢弃——否则旧任务的
  // 摘要卡或旧问题的 SSE 回答会串进新会话（final review I-1）。与 store
  // 的 loadSeq 陈旧响应丢弃同一思路；摘除气泡按引用定位，数组已被
  // newChat 清空时 indexOf=-1 天然安全。
  const seq = ++planSeq
  abortInFlightPlan()
  const controller = new AbortController()
  let cancelled = false
  controller.signal.addEventListener('abort', () => { cancelled = true }, { once: true })
  planAbortController = controller
  try {
    // 会话先落库：plan 可能跑数秒，历史列表不能等它。返回的 id 直接用于
    // 本次 plan —— 等待期间用户若点了「新开会话」，store.conversationId
    // 已被清空，不能再从那里读（会把消息发进新会话）。
    const planConversationId = await store.ensureConversation(text, selectedModelId.value)
    // 乐观气泡必须等 ensure 之后再插：ensure 可能等待在途的会话加载，
    // 而 loadConversation 会整组替换 messages，先插会被静默冲掉。
    // 用户已切走时不插气泡；plan 仍发出，让服务端保住这条用户消息。
    if (seq === planSeq) store.messages.push(localUser, pending)
    const result = await planV2Task({
      message: text,
      project_id: turnContext.project_id ?? null,
      conversation_id: planConversationId,
      // 展开成匿名对象：接口类型没有隐式索引签名，planV2Task 要 Record。
      context: { ...turnContext },
      locale: currentLocaleTag(),
      selected_config_id: selectedModelId.value,
      image_ids: imageIds.length ? imageIds : undefined,
      // 请求级页面状态。pageStateRecord 只做形状收窄（不持久化、
      // 不进 context / meta / 会话历史），直接传 PageState 会 TS2322。
      page_state: pageStateRecord(bridge.currentState()),
    }, {
      signal: controller.signal,
      onProgress: (ev) => {
        if (seq === planSeq && ev.message) pending.loadingText = ev.message
      },
    })
    if (seq !== planSeq) {
      // 任务/边界分支的消息已由服务端保住；0 步分支后端会删掉预落库的
      // 用户消息，而这里又不再走 /stream 重发——不回填草稿就等于吞掉输入。
      if (result.task == null && !result.boundary && !draft.value) draft.value = text
      return
    }
    // 0 步旁路后响应 task 可空；conversation_id 两态都要回写
    // 否则紧随的 store.send 带 null 再建会话，一次提问拆进两个半截会话。
    store.conversationId = result.conversation_id
    if (result.task != null) {
      // 任务分支：判据是「后端建了任务」而非「有步骤」
      // 0 步+必填澄清时后端落库 needs_clarification 任务，按步数判会让
      // 它转 SSE、澄清问题对用户不可达（final review I-2）。本地气泡即
      // 真相源：只摘「分析中」气泡，保留用户气泡；plan 摘要以本地
      // assistant 消息（带 taskId）呈现，挂载点不依赖任何 prior 消息
      // 存在（新会话首条即任务的场景）。0 步任务的 SSE 兜底形态
      // task=null 由 else 接住.
      const pendingIdx = store.messages.indexOf(pending)
      if (pendingIdx >= 0) store.messages.splice(pendingIdx, 1)
      const permissionMessage = result.permission_message ?? ''
      const localReply: ChatItem = {
        id: null, role: 'assistant',
        content: (result.task.summary || result.task.goal)
          + (permissionMessage ? `\n${permissionMessage}` : ''),
        citations: [], navigate: null, error: null, notice: null,
        pending: false, action: null, taskId: result.task.id,
        // 任务卡徽标（targets ∪ context_usage，plan dict 申报）
        planTargets: planBadgesFromMeta({
          plan_targets: (result.plan?.targets ?? []) as unknown[],
          plan_context_usage: (result.plan?.context_usage ?? []) as unknown[],
        }),
        permissionDenied: permissionActionsFrom(result.permission_denied) ?? [],
        permissionMessage,
      }
      store.messages.push(localReply)
      // 参考图只属于本地规划路径：清空待发送区前先按 taskId 缓存下来。
      taskImages.value.set(result.task.id, pendingImageMeta())
      taskCards.value.push(result.task)
      // 摘要条先本地合入首屏，再以服务端列表校准（列表是事实源）。
      mergeSummaryTask(result.task)
      currentTaskId.value = result.task.id
      // 旧任务卡从展开折叠会缩短上方内容，把刚锚定的提问顶出可视区
      // 等折叠与新卡在同一次渲染落地后再锚一次；仍然不落底。
      void nextTick(scrollLatestUserToTop)
      // 新任务已定焦点：作废旧列表响应，随后的 refreshTaskList 才能真正发出。
      invalidateTaskListResponses()
      // 任务分支已接收本次计划：上一条失败请求的 hint 不再适用。
      pendingHint.value = nextPendingHint('', 'cancel')
      pendingHintText.value = ''
      clearPendingImages()
      void store.refreshConversations()
      void refreshTaskList()
      syncTaskListPolling()
    } else {
      // 0 步（task=null）：四种判别，顺序不能反（P1-1）。
      // ① 明确拒绝边界：服务端已落库用户消息与固定回答，本地收敛气泡，
      //    不转 /stream（否则同一问题会再发一遍）。
      // ② 服务端权限裁剪：保留本地用户气泡与图片，把「分析中」气泡收敛成
      //    提示卡宿主；不转 /stream、也不 dropLocal（否则图片与提问一起消失）。
      // ③ generation 预路由：弹补充示例浮层后仍走 /stream。
      // ④ 三者皆空：既有 0-step 兜底（dropLocal + /stream）。
      const boundary = result.boundary ?? ''
      const denied = permissionActionsFrom(result.permission_denied) ?? []
      if (boundary) {
        pending.pending = false
        pending.content = boundary
        clearPendingImages()
        pendingHint.value = nextPendingHint('', 'cancel')
        pendingHintText.value = ''
        void store.refreshConversations()
      } else if (denied.length > 0) {
        pending.pending = false
        pending.content = result.permission_message ?? ''
        pending.permissionDenied = permissionActionsFrom(result.permission_denied) ?? []
        // 图片已在 /v2/plan 首次绑定（服务端保留用户消息），输入区不再重发。
        clearPendingImages()
        pendingHint.value = nextPendingHint('', 'cancel')
        pendingHintText.value = ''
        void store.refreshConversations()
      } else {
        const capability = result.generation?.capability
        let generationHint: string | undefined
      if (capability === 'generate_template' || capability === 'generate_sql') {
        if (retainedHint) {
          // 上一轮 /stream 失败后的重试：沿用同一句输入的 hint，不重复弹层。
          generationHint = retainedHint
        } else {
          const hint = await requestGenerationHint(capability)
          // 等待浮层期间切会话 / 新会话：整组作废，草稿按既有口径回填。
          if (seq !== planSeq) {
            if (!draft.value) draft.value = text
            return
          }
          if (hint) {
            pendingHint.value = nextPendingHint(hint, 'submit')
            pendingHintText.value = text
            generationHint = hint
          } else {
            // 直接生成 / 关闭 / ESC / 遮罩 / 空文本：一律不传 hint。
            pendingHint.value = nextPendingHint('', 'cancel')
            pendingHintText.value = ''
          }
        }
      }
      // 非生成分支若还挂着上一句的 hint：不再适用，按取消相丢弃。
      if (generationHint === undefined && pendingHint.value) {
        pendingHint.value = nextPendingHint('', 'cancel')
        pendingHintText.value = ''
      }
      // 只消费 kind="asset" 的缺失申报，挂一张「先去资源库上传」的
      // 附加行动卡。回答仍由下方 /stream 流式返回：不替换回答、不重复规划。
      const missing = result.context_missing ?? []
      const missingAsset = missingAssetName(result.context_missing)
      if (missingAsset !== null) {
        materialBoundary.value = { text, fileName: missingAsset }
      }
      // send 自己推 user 气泡，本地这组必须先摘掉，否则同句提问出现两次。
      dropLocal()
      // 模型申报缺失实体 → 先推一条 notice 气泡再转 SSE——回答
      // 仍可达（缺失是「没带齐」的提示，不是错误），SSE 兜底照发。
      // asset 已由素材卡承接，notice 只列其余缺失，避免同一文件重复提示。
      const otherMissing = missing.filter((m) => m.kind !== 'asset')
      if (otherMissing.length) {
        const names = otherMissing
          .map((m) => m.name || m.client_id || t('aiAssistant.entityOther'))
          .join('、')
        store.messages.push({
          id: null, role: 'assistant', content: '',
          citations: [], navigate: null, error: null,
          notice: t('aiAssistant.contextMissingHint', { names }),
          pending: false, action: null, taskId: null,
          planTargets: [],
          permissionDenied: permissionActionsFrom(undefined) ?? [],
        } satisfies ChatItem)
      }
      // plan.targets 恰一个 client_id → 回带显式目标。
      // 前端不自行从 targets 推断目标实体——只透传后端已解析的申报。
      const targets = (result.plan?.targets ?? []) as Array<{ client_id?: string }>
      const sole = targets.length === 1 && targets[0]?.client_id
        ? targets[0].client_id!
        : undefined
      // 请求级 page_state：每次发送取当下桥状态（同一个纯函数收窄）。
      // 图片字段不进 requestOpts：grant 重放不重复绑定已发送的图片。
      const requestOpts = {
        ...(sole ? { targetClientId: sole } : {}),
        pageState: pageStateRecord(bridge.currentState()),
        // 直接生成 / 关闭 / ESC / 空文本时不带此键。
        ...(generationHint ? { generationHint } : {}),
      }
      const ok = await store.send(text, selectedModelId.value, {
        ...requestOpts,
        turnContext,
        ...(imageIds.length ? { imageIds } : {}),
        ...(images.length ? { images: pendingImageMeta() } : {}),
      })
      if (ok) {
        // 把本轮请求级上下文挂到刚推入的用户消息上，grant 重放沿用。
        for (let i = store.messages.length - 1; i >= 0; i--) {
          const sent = store.messages[i]
          if (sent.role === 'user') {
            replayOpts.set(sent, {
              selectedConfigId: selectedModelId.value,
              opts: requestOpts,
              turnContext,
            })
            break
          }
        }
        // 本次 /stream 已成功：hint 生命周期结束（刷新/成功都清空）。
        pendingHint.value = nextPendingHint('', 'send-success')
        pendingHintText.value = ''
        clearPendingImages()
      } else {
        // 发送失败：保留 hint，用户点重试时沿用同一份示例。
        pendingHint.value = nextPendingHint(pendingHint.value, 'send-failed')
        if (!draft.value) draft.value = text
      }
      // 历史列表刷新：submit 在 send 之前回写了 conversationId，send 的
      // onDone 判据 created 恒 false，不会自己刷新——不补这一下，首开
      // 欢迎态问完 0 步问题，历史浮层里看不到刚建的会话（final review M-1）。
      void store.refreshConversations()
      }
    }
  } catch (err) {
    if (controller.signal.aborted && seq !== planSeq) return
    if (cancelled && seq === planSeq) {
      pending.pending = false
      dropLocal()
      return
    }
    if (!cancelled) {
      pending.pending = false
      pending.loadingText = undefined
      pending.error = userFacingErrorText(err)
    }
    // 失败时后端没有可找回的用户消息；即便用户已切走，也不能让
    // planSeq 作废把已清空的草稿一起丢掉。
    if (!draft.value) draft.value = text
    if (seq !== planSeq) return
    // Refresh safe model options so a revoked selection is visibly marked
    // unavailable instead of silently presenting the old model label.
    await loadModelOptions()
  } finally {
    if (planAbortController === controller) planAbortController = null
    if (seq === planSeq) planning.value = false
    syncTaskListPolling()
  }
}

// 下拉数据的请求序号。删除/停用个人配置会触发 watcher 重拉，但**先发的慢响应
// 后到**时携带的是删除前的快照，直接落地会把已删配置放回下拉；而头部标签
// （selectedModelLabel）由 modelOptions 计算，于是继续显示一个不存在的模型。
// Playwright 实测：stub 第 1 次 available-ai-configs 延迟 8s，期间删除 BBB，
// 随后第 1 次响应落地 → 下拉重新出现 BBB-Other，头部停在 BBB-Other · b-model。
// 只让最新一次请求落地（与 store.refreshConfig 的陈旧响应丢弃同一思路）。
let modelOptionsSeq = 0
async function loadModelOptions() {
  // 两级化：项目上下文不再改变配置归属，下拉始终可用。
  const seq = ++modelOptionsSeq
  // 新请求在途：先撤销「无模型」结论。失败时保留当前下拉/默认标签，
  // 不把一次网络抖动谎报成「暂无可用模型」。
  modelOptionsLoaded.value = false
  try {
    const rows = (await listMyAvailableAIConfigs()).data
    if (seq !== modelOptionsSeq) return
    modelOptions.value = rows
    modelOptionsLoaded.value = true
  } catch { /* keep the last known safe options on transient failures */ }
}

async function onModelSelect(command: string | number | object) {
  const raw = typeof command === 'string' ? command.trim() : ''
  const selected = raw && raw !== '__default__' ? raw : null
  try {
    if (store.conversationId != null) {
      await setAssistantConversationModel(store.conversationId, selected)
      await store.refreshConversations(historyQuery.value)
    }
    selectedModelId.value = selected
    ElMessage.success(t('aiAssistant.settingsSaved'))
    await store.refreshConfig()
    await loadModelOptions()
  } catch { /* shared API interceptor */ }
}

function onNavigate(name: string) {
  void router.push({ name })
  store.closeAssistant()
}

async function searchHistory() {
  try {
    await store.refreshConversations(historyQuery.value)
  } catch { /* shared API interceptor */ }
}

function onSelectConversation(id: string) {
  // 每个会话有自己的模型选择（0074）；不跟随切换会让按钮显示上一个会话
  // 的模型，下一次发送还会把旧选择写进这个会话。
  selectedModelId.value = store.conversations.find(item => item.id === id)?.selected_config_id ?? null
  planSeq++ // 作废在途 plan：晚到的结果不得落进刚切进来的会话（final review I-1）
  abortInFlightPlan()
  planning.value = false
  outlineActionSeq++
  abortInFlightOutlineAction()
  // 切会话也作废未提交的补充示例（hint 属于上一句输入与上一轮发送）。
  dismissGenerationHint()
  pendingHint.value = nextPendingHint('', 'cancel')
  pendingHintText.value = ''
  historyOpen.value = false // 选中即回到聊天区：浮层绝对定位会一直盖住会话内容
  // 切会话清空多任务摘要与参考图缓存（代际递增作废在途列表响应），
  // 载入完成后按新会话刷新列表；同会话重复选择也走同一条路径。
  // 素材卡属于上一轮回答，切会话一并清空。
  materialBoundary.value = null
  resetTaskState()
  void store.selectConversation(id).then(() => {
    syncTaskListPolling()
    void refreshTaskList()
  })
}

function startNewChat() {
  planSeq++ // 同上：新会话里不允许出现旧会话发起的任务卡/SSE 回答
  abortInFlightPlan()
  planning.value = false
  outlineActionSeq++
  abortInFlightOutlineAction()
  dismissGenerationHint()
  pendingHint.value = nextPendingHint('', 'cancel')
  pendingHintText.value = ''
  store.newChat()
  // 新会话没有任务与本地参考图缓存；列表定时器随之关闭。
  // 素材卡属于上一轮回答，新会话一并清空。
  materialBoundary.value = null
  resetTaskState()
  syncTaskListPolling()
  selectedModelId.value = null
}

/** 展开模型下拉（失效 pin 的「重新选择」入口；未挂载时静默忽略）。 */
function openModelDropdown() {
  modelDropdownRef.value?.handleOpen()
}

function beginRename(id: string, title: string) {
  editingConversationId.value = id
  editingTitle.value = title
}

async function saveConversationTitle(id: string) {
  const title = editingTitle.value.trim()
  if (!title) return
  try {
    await renameAssistantConversation(id, title)
    await store.refreshConversations(historyQuery.value)
    editingConversationId.value = null
  } catch { /* shared API interceptor */ }
}

async function removeConversation(id: string) {
  try {
    await ElMessageBox.confirm(t('aiAssistant.deleteConversationConfirm'), t('aiAssistant.deleteConversation'), { type: 'warning' })
    await deleteAssistantConversation(id)
    if (store.conversationId === id) startNewChat()
    await store.refreshConversations(historyQuery.value)
  } catch { /* cancelled or shared API interceptor */ }
}

// ---------------------------------------------------------------------------
// 确认卡事件 → store 动作。卡片是消息上的数据（ChatItem.action），
// 执行结果写回同一张卡：applied（带撤销）/ 失败留在原地可重试。
// ---------------------------------------------------------------------------

/** 按能力分派确认执行；结果写回卡片。 */
async function onActionConfirm(card: ActionCardState, msg: { action: ActionCardState | null }): Promise<void> {
  const kind = card.kind
  if (kind === 'diff') {
    // diff 卡被三条能力共用：按载荷通道分派，认不出来的一律**不执行**
    // 猜错会把一份 SQL 写进响应模板，宁可让用户重问。
    const route = routeDiffCard(card)
    if (route === 'sql') await store.applySqlCard(card)
    else if (route === 'template') await store.applyTemplateCard(card)
  } else if (kind === 'delete') {
    await store.applyDeleteCard(card)
  } else if (kind === 'project') {
    const result = await store.applyProjectCard(card)
    // 第 5 步：确认 → 执行并跳转到新项目。project_id 来自 apply 响应，
    // 不用 code 反查（同名/编码规则可能变化）。
    if (result === 'applied' && card.project_id != null) {
      store.closeAssistant()
      // 跳到子路由首页：`project-workbench` 只是壳路由，按 name 推它不会匹配
      // 任何子路由 —— 主区空白，且 route.name 不在页面键集合里（上下文丢失）。
      void router.push({ name: 'workbench-home', params: { id: card.project_id } })
    }
  }
  // card 是 reactive 的（挂在对应对上），方法内部已把 kind 改为 applied
  void msg
}

function onActionCancel(card: ActionCardState, msg?: { action: ActionCardState | null }): void {
  // 取消 = 放弃本次动作。
  // 卡片从消息上摘掉，正文消息仍在（历史可查）。
  const target = msg ?? undefined
  if (target) target.action = null
}

const grantingCards = new WeakSet<ActionCardState>()
async function onActionGrant(card: ActionCardState, msg: ChatItem): Promise<void> {
  if (grantingCards.has(card)) return
  grantingCards.add(card)
  try {
    const ok = await store.grantAction(card)
    if (ok) {
      // 授权卡摘掉后必须真的「继续」：
      // 重发触发这张卡的最近一条用户消息，让生成/创建流程接着跑。
      // 不自动续跑时用户得把同一句话再打一遍，grant 卡看起来像没生效。
      msg.action = null
      const idx = store.messages.indexOf(msg)
      for (let i = (idx < 0 ? store.messages.length : idx) - 1; i >= 0; i--) {
        const prev = store.messages[i]
        if (prev.role === 'user') {
          // 同一轮重放必须沿用首次发送的 page_state / generation_hint，
          // 否则 C4 生成卡在授权后失去页面目标，会退化成通用问答。
          const replay = replayOpts.get(prev)
          if (replay) {
            await store.send(prev.content, replay.selectedConfigId, {
              ...replay.opts,
              turnContext: replay.turnContext,
            })
          } else {
            // F3：没有首次发送的快照（刷新后的历史卡/旧版本）。
            // H7：卡片自带 project_id 时用它构造最小上下文重放——**不得**
            // 读当前 store.context（用户可能已切项目）；卡片也没有项目时才
            // 摘卡并请用户重新发送。
            const fallback = buildReplayFallbackContext(card)
            if (fallback) {
              await store.send(prev.content, undefined, {
                turnContext: fallback,
              })
            } else {
              ElMessage.warning(t('aiAssistant.replayContextExpired'))
            }
          }
          break
        }
      }
    }
  } finally {
    grantingCards.delete(card)
  }
}

async function runOutlineAction(
  mode: 'confirm' | 'revise',
  payload: { taskId: string; revision: number; feedback?: string },
): Promise<void> {
  if (outlineBusyTaskId.value !== null) return
  abortInFlightOutlineAction()
  const seq = ++outlineActionSeq
  const controller = new AbortController()
  outlineAbortController = controller
  const pending = reactive<ChatItem>({
    id: null,
    role: 'assistant',
    content: '',
    citations: [],
    navigate: null,
    error: null,
    notice: null,
    pending: true,
    loadingText: t(mode === 'confirm' ? 'aiAssistant.v2OutlineCompiling' : 'aiAssistant.v2OutlineRevising'),
    action: null,
    taskId: null,
    planTargets: [],
    permissionDenied: permissionActionsFrom(undefined) ?? [],
  })
  outlineBusyTaskId.value = payload.taskId
  outlinePendingMessage.value = pending
  void nextTick(scrollToBottom)
  try {
    const streamOpts = {
      signal: controller.signal,
      onProgress: (ev: { message?: string }) => {
        if (seq === outlineActionSeq && ev.message) pending.loadingText = ev.message
      },
    }
    const next = mode === 'confirm'
      ? await confirmV2Outline(
          payload.taskId,
          {
            revision: payload.revision,
            feedback: payload.feedback,
            selected_config_id: selectedModelId.value,
            locale: currentLocaleTag(),
          },
          streamOpts,
        )
      : await reviseV2Outline(
          payload.taskId,
          {
            revision: payload.revision,
            feedback: payload.feedback ?? '',
            selected_config_id: selectedModelId.value,
            locale: currentLocaleTag(),
          },
          streamOpts,
        )
    if (seq !== outlineActionSeq) return
    onTaskUpdated(next)
    authoritativeTasks.value = { ...authoritativeTasks.value, [next.id]: next }
    outlineBusyTaskId.value = null
    outlinePendingMessage.value = null
    ElMessage.success(t(mode === 'confirm' ? 'aiAssistant.v2OutlineCompiled' : 'aiAssistant.v2OutlineRevised'))
    void nextTick(() => {
      document.getElementById('ai-task-card-' + next.id)?.scrollIntoView({ block: 'nearest' })
    })
  } catch {
    if (seq === outlineActionSeq) {
      await loadModelOptions()
      // 409 冲突或「已落库但响应丢失」：回读一次权威任务，避免卡片停在旧 revision。
      // revision/状态未变时不覆盖，保留用户填写的调整意见。
      try {
        const latest = await getV2Task(payload.taskId, { silent: true })
        if (seq === outlineActionSeq
          && ((latest.revision ?? 1) !== payload.revision || latest.status !== 'awaiting_outline')) {
          onTaskUpdated(latest)
          authoritativeTasks.value = { ...authoritativeTasks.value, [latest.id]: latest }
        }
      } catch { /* 回读失败忽略：原错误已由接口层提示 */ }
    }
  } finally {
    if (outlineAbortController === controller) outlineAbortController = null
    if (seq === outlineActionSeq) {
      outlineBusyTaskId.value = null
      outlinePendingMessage.value = null
    }
  }
}

function onOutlineConfirm(payload: { taskId: string; revision: number; feedback?: string }): void {
  void runOutlineAction('confirm', payload)
}

function onOutlineRevise(payload: { taskId: string; revision: number; feedback: string }): void {
  void runOutlineAction('revise', payload)
}

async function onActionUndo(card: ActionCardState, msg: { action: ActionCardState | null }): Promise<void> {
  const ok = await store.undoAction(card)
  if (ok) msg.action = null  // 撤销成功：收尾卡也摘掉
  // 撤销失败（人改过目标/已撤销）保留卡片，错误由 toast 提示（apply 端点 409 文案）
}

function goSettings() {
  // 弹窗已下线：统一进个人中心 AI Tab；刻意不关面板。
  void router.push({ name: 'preferences', query: { tab: 'ai' } })
}

/** 历史载入 / 非实时追加：停在最新消息。 */
function scrollToBottom() {
  const el = bodyEl.value
  if (el) el.scrollTop = el.scrollHeight
}

/**
 * 只有用户发出新问题时才滚动：把最新用户气泡顶到对话区顶部。
 * 回答正文开始的位置紧随其后，规划卡再高也不会把视野拉走。
 */
function scrollLatestUserToTop() {
  const body = bodyEl.value
  if (!body) return
  const users = body.querySelectorAll<HTMLElement>('.ai-msg--user')
  const el = users[users.length - 1]
  if (!el) return
  const delta = el.getBoundingClientRect().top - body.getBoundingClientRect().top
  body.scrollTop = Math.max(0, body.scrollTop + delta - 12)
}

function latestUserMessage(): ChatItem | undefined {
  for (let i = store.messages.length - 1; i >= 0; i--) {
    if (store.messages[i].role === 'user') return store.messages[i]
  }
  return undefined
}

/**
 * 用户新提问：用户气泡 + pending 助手气泡同时入队 → 锚定用户气泡。
 * 历史载入：最新用户消息对象变化但最后一条不是 pending → 落底。
 * 流式增量 / 规划卡替换 pending：不触发滚动。
 */
let previousLatestUser: ChatItem | undefined
watch(
  () => [store.messages.length, latestUserMessage()] as const,
  ([, latest]) => {
    const last = store.messages.at(-1)
    if (latest && last?.pending) {
      void nextTick(scrollLatestUserToTop)
    } else if (latest !== previousLatestUser) {
      void nextTick(scrollToBottom)
    }
    previousLatestUser = latest
  },
  { immediate: true },
)

// 打开面板时把焦点放进输入框，并消费日志「问 AI」的一次性草稿。
// 监听 askRequestSeq 而不是只看 open：助手已经打开时从日志抽屉点「问 AI」，
// open 不会 false→true，旧实现会让槽位静默丢失（输入框是空的）。
watch(
  () => [store.open, store.askRequestSeq] as const,
  ([isOpen], prev) => {
    if (!isOpen) return
    const handoff = consumeAskAiHandoff()
    if (handoff) {
      if (handoff.log) {
        addLogItem(handoff.log)
        contextPlaceholder.value = handoff.placeholder ?? null
      }
      // 输入框已有未发送草稿时追加，不覆盖用户正在写的内容；
      // 正常 2xx/3xx 命中场景只挂载日志上下文与占位引导，不硬塞草稿。
      // 合并后按 3900 预算截断，避免程序化赋值绕过 maxlength 撞后端 422。
      if (handoff.question) {
        draft.value = mergeAskAiDraft(draft.value, handoff.question)
      }
    }
    const manualDraft = store.consumePendingManualDraft()
    if (manualDraft) {
      if (!draft.value.trim()) {
        draft.value = manualDraft.slice(0, ASK_AI_DRAFT_LIMIT)
      } else {
        incomingManualDraft.value = manualDraft
        draftConflictOpen.value = true
      }
    }
    void nextTick(() => inputRef.value?.focus?.())
    if (!prev?.[0] || !modelOptionsLoaded.value) {
      void loadModelOptions()
    }
  },
  { immediate: true },
)

watch(
  () => store.context?.project_id,
  () => { if (store.open) void loadModelOptions() },
)

// 个人配置在弹窗里被新增/删除/停用后，store.refreshConfig 只更新了
// store.config，本地的 modelOptions 还是旧列表 → 头部模型名继续显示已被
// 删除的配置，用户会以为删除没生效。按「生效配置的身份」变化重拉下拉数据；
// configRevision 覆盖「身份没变但可用列表变了」（停用一条非生效配置）。
watch(
  () => [store.config?.source, store.config?.name, store.config?.model,
    store.configRevision] as const,
  () => { if (store.open) void loadModelOptions() },
)

watch(
  () => [store.conversationId, store.conversations] as const,
  () => {
    if (store.conversationId == null) return
    const conversation = store.conversations.find(item => item.id === store.conversationId)
    if (conversation) selectedModelId.value = conversation.selected_config_id ?? null
  },
)

// 会话变化清空摘要（含 taskImages）后按新会话重拉；面板关闭时不提前拉列表，
// 待面板展开时再懒加载；仅开关面板时调整轮询，不清空本地参考图缓存。
watch(
  () => [store.open, store.conversationId] as const,
  ([isOpen, conversationId], [wasOpen, previousConversationId]) => {
    if (conversationId !== previousConversationId) {
      abortInFlightOutlineAction()
      resetTaskState()
      if (isOpen && conversationId != null) void refreshTaskList()
    } else if (isOpen && !wasOpen && conversationId != null) {
      void refreshTaskList()
    }
    syncTaskListPolling()
  },
)
</script>

<style scoped>
/*
 * 停靠式右侧栏：展开时由 App.vue 给页面让出 --ai-dock-width 的宽度，
 * 而不是盖在页面上。
 */
.ai-dock { position:fixed; top:0; right:0; bottom:0; z-index:3000; }
.ai-ball { position:fixed; right:24px; bottom:24px; display:inline-flex; align-items:center; justify-content:center; width:58px; height:58px; border:5px solid var(--mp-color-bg-page); border-radius:50%; background:var(--mp-color-text-primary); color:var(--mp-color-bg-page); cursor:grab; touch-action:none; user-select:none; -webkit-user-select:none; -webkit-touch-callout:none; box-shadow:var(--mp-shadow-lg); transition:transform 160ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)); }
@media (hover: hover) and (pointer: fine) {
  .ai-ball:hover { transform:translateY(-3px) scale(1.03); }
}
.ai-ball:active:not(.dragging) { transform:scale(0.95); }
.ai-ball.dragging { cursor:grabbing; transition:none; }
.ai-ball.dragging:hover { transform:none; }
.ai-ball:focus-visible { outline:2px solid var(--mp-color-text-primary); outline-offset:3px; }
.ai-panel { box-sizing:border-box; display:flex; flex-direction:column; width:var(--ai-dock-width, 420px); height:100%; height:100vh; height:100dvh; border-left:1px solid var(--mp-color-border); background:var(--mp-color-bg-card); box-shadow:var(--mp-shadow-lg); overflow:hidden; }
.ai-dock-slide-enter-active {
  transition:
    transform 220ms var(--mp-ease-drawer, cubic-bezier(0.32, 0.72, 0, 1)),
    opacity 180ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1));
}
.ai-dock-slide-leave-active {
  transition:
    transform 160ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    opacity 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1));
}
.ai-dock-slide-enter-from,
.ai-dock-slide-leave-to {
  opacity: 0;
  transform: translateX(24px);
}
.ai-permission-message { margin:8px 0 0; color:var(--mp-color-text-regular); font-size:12px; line-height:1.6; white-space:pre-wrap; overflow-wrap:anywhere; }
.ai-head { display:flex; flex:0 0 auto; align-items:center; justify-content:space-between; gap:10px; padding:14px 18px; background:var(--mp-color-bg-soft); border-bottom:1px solid var(--mp-color-border-light); }
.ai-brand { display:flex; align-items:center; gap:11px; min-width:0; }
.ai-brand-mark { display:grid; place-items:center; width:38px; height:38px; flex:0 0 auto; border-radius:50%; background:var(--mp-color-bg-page); color:var(--mp-color-text-primary); box-shadow:inset 0 0 0 1px var(--mp-color-border); font-size:19px; }
.ai-head-main { min-width:0; }
.ai-title { font-size:15px; font-weight:700; color:var(--mp-color-text-primary); }
.ai-head-acts { display:flex; align-items:center; gap:5px; }
/* 当前页面 chip；长标签省略，完整值在 title。 */
.ai-page-chip { display:inline-flex; flex:0 1 auto; align-items:center; gap:6px; min-width:0; max-width:100%; padding:3px 8px; border:1px solid var(--mp-color-border-light); border-radius:999px; background:var(--mp-color-bg-soft); color:var(--mp-color-text-regular); font-size:11px; }
.ai-page-chip .el-icon { flex:0 0 auto; color:var(--mp-color-text-secondary); }
.ai-page-chip-text { min-width:0; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
.ai-session-bar { display:flex; flex:0 0 auto; align-items:center; justify-content:space-between; gap:8px; padding:9px 14px; border-bottom:1px solid var(--mp-color-border-light); color:var(--mp-color-text-regular); font-size:12px; font-weight:600; }
.session-title { min-width:0; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
.ai-session-bar .el-icon { color:var(--mp-color-text-secondary); }
.ai-context-tray { display:flex; flex:0 0 auto; flex-wrap:wrap; align-items:center; gap:6px; padding:9px 14px 3px; }
.ai-context-chip { display:inline-flex; align-items:center; gap:4px; max-width:100%; padding:3px 4px 3px 8px; border:1px solid var(--mp-color-border); border-radius:999px; background:var(--mp-color-bg-soft); color:var(--mp-color-text-regular); font-size:11px; }
.ai-context-chip .el-icon { flex:0 0 auto; color:var(--mp-color-text-secondary); }
.ai-context-text { overflow:hidden; text-overflow:ellipsis; white-space:nowrap; max-width:180px; }
.ai-context-remove { display:inline-flex; align-items:center; justify-content:center; width:22px; height:22px; padding:0; border:0; border-radius:50%; background:transparent; color:var(--mp-color-text-secondary); cursor:pointer; }
.ai-context-remove:hover { background:var(--mp-color-bg-soft); color:var(--mp-color-text-primary); }
.ai-context-add { display:inline-flex; align-items:center; gap:3px; padding:3px 8px; border:1px dashed var(--mp-color-border); border-radius:999px; background:transparent; color:var(--mp-color-text-secondary); font-size:11px; cursor:pointer; }
.ai-context-add:hover { border-color:var(--mp-color-border-strong); color:var(--mp-color-text-primary); }
/* 下拉菜单 teleported 到 body，scoped 属性匹配不到，走 popper-class + :global。 */
:global(.ai-dock-popper.ai-context-popper),
:global(.ai-dock-popper.ai-model-popper) {
  overflow: visible;
}
:global(.ai-context-popper .el-dropdown-menu) {
  max-height: min(320px, calc(100vh - 180px));
  max-height: min(320px, calc(100dvh - 180px));
  max-width: min(360px, calc(100vw - 32px));
  overflow-y: auto;
  overscroll-behavior: contain;
}
:global(.ai-context-menu .ai-context-group) { color:var(--mp-color-text-secondary); font-size:11px; }
:global(.ai-context-menu .ai-context-option) { margin-right:18px; min-width:0; overflow-wrap:anywhere; }
:global(.ai-context-menu .ai-context-check) { color:var(--mp-color-text-primary); }
/* 下拉 popper teleport 到 body，默认 z-index 2000+；.ai-dock 是 3000，
   不抬高层级时菜单会开在面板背后（看起来像「点击无响应」）。
   窄屏/横屏下菜单可能比视口更宽或更高，限幅并允许内部滚动。 */
:global(.ai-dock-popper) { z-index:3100 !important; max-width:calc(100vw - 24px); max-height:calc(100vh - 24px); overflow-y:auto; }
@supports (height:100dvh) { :global(.ai-dock-popper) { max-height:calc(100dvh - 24px); } }
:global(.ai-dock-popper .el-dropdown-menu__item) { white-space:normal; overflow-wrap:anywhere; }
/* 任务卡批量批准/拒绝切换菜单：与系统 12px 卡片/菜单体系对齐，单行不换行。 */
:global(.tsc-batch-popper) { width:max-content; border-radius:var(--mp-radius-md); border:1px solid var(--mp-color-border-light); background:var(--mp-color-bg-card); box-shadow:var(--mp-shadow-md); }
:global(.tsc-batch-popper .el-dropdown-menu) { padding:4px; background:transparent; }
:global(.tsc-batch-popper .el-dropdown-menu__item) { white-space:nowrap; overflow-wrap:normal; font-size:12px; line-height:1.5; padding:0 12px; border-radius:var(--mp-radius-sm); color:var(--mp-color-text-regular); }
:global(.tsc-batch-popper .el-dropdown-menu__item.is-active-mode) { color:var(--mp-color-primary); font-weight:600; background:var(--mp-color-primary-soft); }
:global(.tsc-batch-popper .el-dropdown-menu__item.is-disabled) { color:var(--mp-color-text-placeholder); cursor:not-allowed; }
.ai-content { position:relative; display:flex; flex:1 1 auto; min-height:0; }
.ai-history-overlay { position:absolute; inset:0; z-index:5; display:flex; flex-direction:column; gap:10px; padding:13px 14px; background:var(--mp-color-bg-card); border-left:1px solid var(--mp-color-border-light); box-shadow:var(--mp-shadow-md); min-height:0; }
.ai-history-list { display:flex; flex-direction:column; gap:4px; overflow:auto; }
.history-group-title { padding:8px 9px 3px; color:var(--mp-color-text-secondary); font-size:11px; font-weight:600; }
.ai-history-entry { display:flex; align-items:center; gap:3px; min-width:0; border-radius:9px; }
.ai-history-entry.selected { background:var(--mp-color-bg-soft); }
.ai-history-entry .ai-history-row { flex:1; min-width:0; }
.history-actions { display:flex; flex:0 0 auto; opacity:0; transition:opacity 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)); }
.ai-history-entry:hover .history-actions,
.ai-history-entry:focus-within .history-actions,
.ai-history-entry.selected .history-actions { opacity:1; }
@media (hover: none) {
  .history-actions { opacity:1; }
}
.history-actions button { display:inline-flex; align-items:center; justify-content:center; width:28px; height:28px; border:0; border-radius:6px; background:transparent; color:var(--mp-color-text-secondary); cursor:pointer; }
.history-actions button:hover { background:var(--mp-color-bg-soft); color:var(--mp-color-text-primary); }
.ai-history-row { display:flex; flex-direction:column; align-items:flex-start; gap:2px; min-width:0; padding:8px 10px; border:0; border-radius:9px; background:transparent; color:var(--mp-color-text-regular); text-align:left; font-size:12px; cursor:pointer; overflow:hidden; }
.ai-history-row span { width:100%; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
.ai-history-row small { color:var(--mp-color-text-secondary); font-size:11px; }
.ai-history-row:hover { background:var(--mp-color-bg-soft); }
.ai-history-row.selected { background:var(--mp-color-bg-soft); color:var(--mp-color-text-primary); font-weight:600; }
.ai-history-empty { color:var(--mp-color-text-secondary); font-size:12px; text-align:center; }
.ai-body { flex:1 1 auto; min-width:0; min-height:0; padding:14px; overflow-y:auto; background:var(--mp-color-bg-card); }
.ai-model-row { display:flex; flex:0 0 auto; align-items:center; gap:8px; justify-content:space-between; padding:8px 14px; border-top:1px solid var(--mp-color-border-light); color:var(--mp-color-text-secondary); font-size:11px; }
.ai-model-row :deep(.el-dropdown) { flex:1 1 auto; min-width:0; display:flex; justify-content:flex-end; }
/* 无可用模型：一张卡承载「为什么 + 怎么办」，替代警告条 + 模型行 + 上下文托盘。 */
.ai-no-model { display:flex; flex:0 0 auto; flex-direction:column; align-items:flex-start; gap:6px; margin:10px 12px 4px; padding:12px; border:1px solid var(--mp-color-border); border-radius:12px; background:var(--mp-color-bg-soft); }
.ai-no-model-head { display:flex; align-items:center; gap:8px; }
.ai-no-model-mark { display:grid; place-items:center; flex:0 0 auto; width:32px; height:32px; border-radius:50%; background:var(--mp-color-bg-card); color:var(--mp-color-text-primary); box-shadow:inset 0 0 0 1px var(--mp-color-border); font-size:16px; }
.ai-no-model-title { color:var(--mp-color-text-primary); font-size:13px; font-weight:600; line-height:1.4; }
.ai-no-model-desc { margin:0; color:var(--mp-color-text-secondary); font-size:11px; line-height:1.6; }
.ai-no-model-action { align-self:flex-end; }
.model-trigger { display:flex; align-items:center; gap:8px; width:100%; max-width:100%; justify-content:space-between; border:1px solid var(--mp-color-border); border-radius:9px; padding:7px 10px; background:var(--mp-color-bg-soft); color:var(--mp-color-text-regular); font-size:11px; cursor:pointer; }
.model-trigger span { overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
.model-trigger:disabled { cursor:not-allowed; opacity:.72; }
/* 模型下拉（popper teleport 到 body，必须走 :global）：
   列表项不折行，超长名称用省略号；悬停/聚焦后按 JS 实测的溢出量跑马灯。
   宽度对齐面板内下拉的舒适值（384px），窄屏按视口收窄。
   选项多时只让菜单内部滚动（约 8 行），不把整个弹层拉到视口底部；
   这样弹层不会盖住底部输入区，也不会让当前选中项消失在一屏之外。 */
:global(.ai-model-popper .el-dropdown-menu) {
  max-height: min(247px, calc(100vh - 96px));
  max-height: min(247px, calc(100dvh - 96px));
  overflow-y: auto;
  overscroll-behavior: contain;
}
:global(.ai-dock-popper .ai-model-option) { box-sizing:border-box; width:min(384px, calc(100vw - 40px)); gap:8px; min-width:0; }
/* Element Plus 给下拉项里的 <i> 加 margin-right:5px，会破坏图标组的等距。 */
:global(.ai-model-option .el-icon) { margin-right:0; }
/* 两列固定槽位：14 + 4 + 14 = 32px。系统图标永远落在第二列，
   不因本行有没有默认对勾而左右漂移（名称左缘也随之固定）。 */
:global(.ai-model-marks) { display:inline-flex; flex:0 0 auto; align-items:center; gap:4px; }
:global(.ai-model-mark) { display:inline-flex; align-items:center; justify-content:center; width:14px; font-size:14px; line-height:1; }
:global(.ai-model-mark.is-default) { color:var(--mp-color-success); }
:global(.ai-model-mark.is-system) { color:var(--mp-color-text-secondary); }
/* 静态文本直接承载省略号与无障碍树；覆盖层只负责 transform 位移。 */
:global(.ai-model-option-clip) { position:relative; flex:1 1 auto; min-width:0; overflow:hidden; }
:global(.ai-model-option-text) { display:block; overflow:hidden; white-space:nowrap; text-overflow:ellipsis; }
:global(.ai-model-option-marquee) { display:none; position:absolute; top:0; left:0; white-space:nowrap; pointer-events:none; }
/* 只用 transform：合成层动画，不触发布局；恒速 + 两端短停，避免在固定位置近似静止。 */
@media (hover: hover) {
  :global(.ai-model-option.is-marquee:hover .ai-model-option-text),
  :global(.ai-model-option.is-marquee:focus-within .ai-model-option-text) { color:transparent; }
  :global(.ai-model-option.is-marquee:hover .ai-model-option-marquee),
  :global(.ai-model-option.is-marquee:focus-within .ai-model-option-marquee) { display:block; animation:ai-model-marquee var(--ai-model-marquee-duration, 1.5s) linear infinite; }
}
@keyframes ai-model-marquee {
  0%, 22% { transform:translateX(0); }
  50%, 72% { transform:translateX(calc(-1 * var(--ai-model-marquee-distance, 0px))); }
  100% { transform:translateX(0); }
}
@media (prefers-reduced-motion: reduce) {
  .ai-dock-slide-enter-active,
  .ai-dock-slide-leave-active {
    transition: opacity 120ms ease;
  }
  .ai-dock-slide-enter-from,
  .ai-dock-slide-leave-to {
    transform: none;
  }
  .ai-ball:active:not(.dragging) {
    transform: none;
  }
  :global(.ai-model-option.is-marquee:hover .ai-model-option-marquee),
  :global(.ai-model-option.is-marquee:focus-within .ai-model-option-marquee) { display:none; animation:none; }
  :global(.ai-model-option.is-marquee:hover .ai-model-option-text),
  :global(.ai-model-option.is-marquee:focus-within .ai-model-option-text) { color:inherit; }
}
/* 强制色模式会把 transparent 强制成可见色：覆盖层必须关掉，否则真重影。 */
@media (forced-colors: active) {
  :global(.ai-model-option.is-marquee:hover .ai-model-option-marquee),
  :global(.ai-model-option.is-marquee:focus-within .ai-model-option-marquee) { display:none; animation:none; }
  :global(.ai-model-option.is-marquee:hover .ai-model-option-text),
  :global(.ai-model-option.is-marquee:focus-within .ai-model-option-text) { color:inherit; }
}
/* 触摸设备没有 hover，跑马灯不可达：宁可折行，也别把完整名称藏起来。 */
@media (hover: none) {
  :global(.ai-model-option-text) { white-space:normal; overflow-wrap:anywhere; }
}
.ai-empty { display:flex; flex-direction:column; align-items:center; gap:9px; margin:34px 12px; color:var(--mp-color-text-secondary); font-size:12px; line-height:1.7; text-align:center; }
.ai-empty strong { color:var(--mp-color-text-primary); font-size:15px; }
.ai-empty p { max-width:280px; margin:0; }
.welcome-mark { display:grid; place-items:center; width:42px; height:42px; border-radius:50%; background:var(--mp-color-bg-soft); color:var(--mp-color-text-primary); font-size:20px; }
.welcome-caps { display:grid; grid-template-columns:1fr 1fr; gap:8px; margin-top:10px; }
.welcome-caps button { display:flex; flex-direction:column; align-items:stretch; gap:3px; padding:10px 11px; border:1px solid var(--mp-color-border); border-radius:11px; background:var(--mp-color-bg-soft); text-align:left; cursor:pointer; }
.welcome-caps button:hover { border-color:var(--mp-color-border-strong); background:var(--mp-color-bg-page); }
.welcome-caps strong { color:var(--mp-color-text-primary); font-size:12px; }
.welcome-cap-desc { color:var(--mp-color-text-secondary); font-size:11px; line-height:1.5; }
.welcome-hint { margin:4px 0 0; color:var(--mp-color-text-secondary); font-size:11px; }
.ai-warn { display:flex; flex:0 0 auto; align-items:center; gap:8px; padding:8px 14px; border-top:1px solid var(--mp-color-border); background:var(--mp-color-bg-soft); }
.ai-warn-text { flex:1; color:var(--mp-color-warning); font-size:12px; line-height:1.5; }
.ai-foot { display:flex; flex:0 0 auto; align-items:stretch; padding:10px 12px 12px; border-top:1px solid var(--mp-color-border-light); background:var(--mp-color-bg-card); }
.ai-composer { display:flex; flex-direction:column; flex:1 1 auto; min-width:0; border:1px solid var(--mp-color-border); border-radius:14px; background:var(--mp-color-bg-card); overflow:hidden; }
.ai-composer:focus-within { border-color:var(--mp-color-text-primary); box-shadow:0 0 0 2px var(--mp-color-primary-soft); }
.ai-composer :deep(.el-textarea) { width:100%; }
/* 3 行起步，随输入自动长到 6 行；按钮行在同一个圆角框内、文字下方，
   不再用绝对定位压住正文。 */
.ai-composer :deep(.el-textarea__inner) { min-height:64px; padding:10px 12px 2px; line-height:1.5; border:0; border-radius:0; box-shadow:none !important; scrollbar-gutter:stable; }
.ai-composer :deep(.el-textarea__inner:focus) { box-shadow:none !important; }
/* 同上：EP 的隐藏测高 textarea 不复制 scrollbar-gutter，补上避免提前出滚动条。 */
.ai-composer :deep(.el-textarea > textarea[style*="z-index: -1000"]) { scrollbar-gutter:stable; }
.ai-composer-actions { display:flex; flex-wrap:wrap; align-items:center; justify-content:flex-end; gap:6px; padding:6px 8px 8px; }
.ai-composer-thumb { position:relative; flex:0 0 auto; width:32px; height:32px; border:1px solid var(--mp-color-border-light); border-radius:8px; background:var(--mp-color-bg-soft); overflow:visible; }
.ai-composer-thumb-open { display:block; width:100%; height:100%; padding:0; border:0; border-radius:7px; background:transparent; overflow:hidden; cursor:zoom-in; }
.ai-composer-thumb img { display:block; width:100%; height:100%; object-fit:cover; border-radius:7px; }
.ai-composer-thumb-remove { position:absolute; top:-6px; right:-6px; display:inline-flex; align-items:center; justify-content:center; width:20px; height:20px; padding:0; border:1px solid var(--mp-color-border-light); border-radius:50%; background:var(--mp-color-bg-card); color:var(--mp-color-text-secondary); font-size:10px; cursor:pointer; }
.ai-composer-icon { flex:0 0 auto; display:inline-flex; align-items:center; justify-content:center; width:32px; height:32px; padding:0; border:0; border-radius:50%; background:transparent; color:var(--mp-color-text-secondary); cursor:pointer; }
.ai-composer-icon:hover { background:var(--mp-color-bg-soft); color:var(--mp-color-text-primary); }
.ai-composer-icon:disabled { opacity:.45; cursor:not-allowed; }
.ai-composer-send { flex:0 0 auto; display:inline-flex; align-items:center; justify-content:center; width:32px; height:32px; padding:0; border:0; border-radius:50%; background:var(--mp-color-text-primary); color:var(--mp-color-bg-page); cursor:pointer; }
.ai-composer-send:hover { filter:brightness(.92); }
.ai-composer-send:disabled { background:var(--mp-color-bg-soft); color:var(--mp-color-text-placeholder); cursor:not-allowed; filter:none; }
.ai-composer-stop { background:var(--mp-color-danger); color:var(--mp-color-bg-page); }
.ai-composer-stop:hover { filter:brightness(.95); }
/* 窄屏不缩页面（App.vue 只在 ≥1100px 让位），面板恢复成悬浮卡片。 */
@media(max-width:1099px) { .ai-panel { width:min(620px,calc(100vw - 24px)); height:calc(100vh - 24px); height:calc(100dvh - 24px); margin:12px; border:1px solid var(--mp-color-border); border-radius:18px; } }
@media(max-width:640px) { .ai-ball { right:12px; bottom:12px; } .ai-panel { width:calc(100vw - 24px); height:calc(100vh - 24px); height:calc(100dvh - 24px); border-radius:18px; } .ai-history-overlay { padding:10px 9px; } .ai-body { padding:11px; } .history-actions { opacity:1; } }
/* 横屏手机/软键盘把视口压到 420px 以下时，固定头部+3 行输入框会超过面板
   高度；让面板自身滚动，避免输入区被 overflow:hidden 裁掉。下拉菜单同时
   改成贴顶的全宽面板，避免 popper 在极短视口里被定位到屏幕外。 */
@media(max-height:420px) {
  .ai-panel { overflow-y:auto; }
  :global(.ai-dock-popper) {
    top:12px !important; right:12px !important; bottom:auto !important; left:12px !important;
    width:auto !important; max-width:none; max-height:calc(100vh - 24px); max-height:calc(100dvh - 24px); transform:none !important;
  }
  /* popper 已被拉成视口宽：模型项跟随全宽，否则右侧留下点不到的死区。 */
  :global(.ai-dock-popper .ai-model-option) { width:100%; }
}

/* 待发送图片的保留天数提示（缩略图已移入输入框右下角） */
.ai-image-notice { flex:0 0 auto; margin:5px 14px 0; color:var(--mp-color-text-secondary); font-size:11px; line-height:1.5; }
.ai-draft-conflict-body { display:flex; flex-direction:column; gap:10px; }
.ai-draft-conflict-desc { margin:0; font-size:13px; line-height:1.6; color:var(--mp-color-text-regular); }
.ai-draft-conflict-preview {
  margin:0; padding:10px 12px; max-height:180px; overflow:auto;
  border:1px solid var(--mp-color-border-light); border-radius:8px;
  background:var(--mp-color-bg-soft); color:var(--mp-color-text-primary);
  font-size:12.5px; line-height:1.55; white-space:pre-wrap; word-break:break-word;
  font-family:ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
}
</style>
