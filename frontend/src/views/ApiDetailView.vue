<!--
  接口详情：
    - 上方 ApiBasicForm：方法 / 路径 / match_type / priority / 名称 / 备注
    - 下方 ExampleList：example 列表 + 编辑器（左模板、右预览）

  默认选中 is_default=true 的 example；没有显式默认时选 id 最小的（与后端
  select_example 同口径：没有默认兜底时把第一个当默认）。
-->
<template>
  <div v-loading="showLoadingMask" class="api-detail">
    <!-- 顶部 Basic Info Bar -->
    <header class="ad-header ad-header--v2">
      <!--
        身份区（方案 A）：接口名称是这一栏的主标识，
        升为 16px 无边框标题输入，独占第一行；方法 + 路径是技术身份，
        下沉到第二行；#ID 与保存留在标题行右侧。
        旧布局四者同排时，名称排在 #ID 之后、和路径同为普通输入框，
        填值后分不清哪个框是名称（用户反馈「显示得不合理」）。
      -->
      <div class="ad-title-row">
        <div class="ad-name-wrap">
          <el-input
            v-model="form.name"
            class="name-input"
            size="small"
            :placeholder="t('apiDetail.namePlaceholder')"
            maxlength="64"
            show-word-limit
            :disabled="!canEdit"
          />
        </div>
        <button
          type="button"
          class="ad-api-id"
          :title="t('common.copy.clickToCopyId', { id: apiId })"
          @click="onCopyId(apiId)"
        >#{{ shortId(apiId) }}</button>
        <div class="ad-save-zone">
          <!--
            不要其余描述」。那句补充说明（保存接口基本信息 + 当前模板、其他模板不受影响）
            搬到 tooltip 里，需要的人才悬停看，按钮上只留动作本身。
          -->
          <el-tooltip :content="t('apiDetail.saveTip')" placement="top">
            <span>
              <el-button v-if="canEdit" type="primary" size="small" :disabled="saving || isApiSyncPending" :loading="saving" @click="onSaveAll" :icon="Check">{{ t('common.action.save') }}</el-button>
            </span>
          </el-tooltip>
        </div>
      </div>
      <div class="ad-addr-row">
        <el-select
          :model-value="currentProtocol"
          class="protocol-select"
          size="small"
          :disabled="!canEdit"
          :aria-label="t('protocol.protocol')"
          @change="onProtocolChange"
        >
          <el-option v-for="p in PROTOCOL_OPTIONS" :key="p" :label="protocolLabel(p)" :value="p" />
        </el-select>
        <el-select
          v-model="form.method"
          class="method-select"
          size="small"
          :disabled="!canEdit || isMethodLocked(currentProtocol)"
        >
          <el-option v-for="m in allowedMethods" :key="m" :label="m" :value="m" />
        </el-select>
        <el-input
          v-model="form.path"
          class="path-input path-input--mono"
          size="small"
          :placeholder="protocolPathPlaceholder(currentProtocol)"
          :disabled="!canEdit"
        />
      </div>
      <div class="ad-desc-row" v-if="canEdit || form.description">
        <el-input
          v-model="form.description"
          class="ad-desc-input"
          size="small"
          :placeholder="t('apiDetail.descPlaceholder')"
          maxlength="200"
          :disabled="!canEdit"
        />
      </div>

      <div class="ad-meta-grid">
        <div class="ad-meta-cell">
          <div class="ad-field-label">{{ t('apiDetail.mockCall') }}</div>
          <div class="ad-url-box">
            <code class="mock-url-text" @click="onCopyMockUrl" :title="mockCallCopyTip">
              <span class="mock-url-value" :title="mockCallTitle">{{ mockCallDisplay }}</span>
              <el-tooltip
                v-if="isRegexMockCall"
                placement="top"
                :show-after="150"
                :content="t('apiDetail.regexMockTip')"
              >
                <button
                  type="button"
                  class="mock-url-regex-tip"
                  :aria-label="t('apiDetail.regexMockTip')"
                  @click.stop
                >
                  <el-icon><warning-circle /></el-icon>
                </button>
              </el-tooltip>
              <el-icon class="mock-url-copy-icon"><document-copy /></el-icon>
            </code>
            <el-tooltip :content="copyCommandTip" placement="top">
              <el-button size="small" @click="onCopyCurl">
                <el-icon><promotion /></el-icon>
                <span>{{ copyCommandLabel }}</span>
              </el-button>
            </el-tooltip>
          </div>
        </div>
        <div class="ad-meta-cell">
          <div class="ad-field-label">{{ t('apiDetail.matchLabel') }}
            <help-icon :tip="t('apiDetail.matchTip')" anchor="match-conditions" />
          </div>
          <!-- 路径匹配方式：决定请求 URL 如何与本接口注册的 path 比对
               * exact：完全相等才命中（默认，最常用）
               * template：path 里写 /orders/{id} 占位，抽到 path_params 供模板使用
               * regex：path 当正则跑，命名组进 path_params
               -->
          <el-select
            v-model="form.match_type"
            size="small"
            class="match-type-select"
            popper-class="match-type-popper"
            :disabled="!canEdit"
            @change="onMatchTypeChange"
          >
            <el-option :label="t('apiDetail.matchExact')" value="exact">
              <div class="mt-opt">
                <span class="mt-opt-label">{{ t('apiDetail.matchExact') }}</span>
              </div>
            </el-option>
            <el-option :label="t('apiDetail.matchTemplate')" value="template">
              <div class="mt-opt">
                <span class="mt-opt-label">{{ t('apiDetail.matchTemplate') }}</span>
              </div>
            </el-option>
            <el-option :label="t('apiDetail.matchContains')" value="contains">
              <div class="mt-opt">
                <span class="mt-opt-label">{{ t('apiDetail.matchContains') }}</span>
              </div>
            </el-option>
            <el-option :label="t('apiDetail.matchRegex')" value="regex">
              <div class="mt-opt">
                <span class="mt-opt-label">{{ t('apiDetail.matchRegex') }}</span>
              </div>
            </el-option>
          </el-select>
        </div>
        <div class="ad-meta-cell">
          <div class="ad-field-label">{{ t('apiDetail.priorityLabel') }}
            <el-tooltip placement="top" :content="t('apiDetail.priorityTip')">
              <span class="ad-help-q">?</span>
            </el-tooltip>
          </div>
          <el-input-number v-model="form.priority" :min="0" :max="1000000" size="small" class="ad-prio-input" controls-position="right" :disabled="!canEdit" />
        </div>
      </div>
      <grpc-spec-bar
        v-if="currentProtocol === 'grpc'"
        :model-value="form.grpc_spec"
        :project-id="form.project_id || projectId"
        :project-code="workbenchProjectCode"
        :current-api-id="apiId"
        :readonly="!canEdit"
        @update:model-value="form.grpc_spec = $event"
        @sync-path="onSyncGrpcPath"
      />
    </header>

    <!-- 接口级前后置已搬进下方响应模板编辑器的“前置步骤 / 后置步骤”页签（ApiStepsPane），数据仍归本页 form 所有 -->
    <!-- 主体：左侧 Example 列表 + 右侧编辑器 -->
    <main class="ad-body">
      <!--
        收起态把手：模板列表原位一条竖线；悬停预览、点击固定（36px 热区）。
        预览展开后的宽限期内以 ghost 形态（绝对定位、盖在面板左缘）
        接住紧接着的点击，避免落进刚滑到指针下的示例列表。
      -->
      <pane-handle
        v-if="stubFloating || !stubOpen || stubGhostHit"
        :ghost="stubOpen && !stubFloating && stubGhostHit"
        tone="stub"
        controls="stub-panel"
        :label="t('apiDetail.stubHandleLabel')"
        :tip="t('apiDetail.stubHandleTip')"
        @enter="onStubHandleEnter"
        @leave="onStubHandleLeave"
        @press="pinStub"
        @click="pinStub"
      />
      <!-- 左侧 Stub 列表：收起态收拢到 0（嵌入式，编辑器跟着挤压）；
        收起态由本组件自己的把手负责展开，不再依赖目录侧的太极胶囊 -->
      <aside
        id="stub-panel"
        class="stub-list"
        :class="{
          'stub-list--collapsed': stubCollapsed,
          'stub-list--overlay': isOverlay,
          'stub-list--floating': stubFloating,
        }"
        @mouseenter="stubPanelEnter"
        @mouseleave="stubPanelLeave"
      >
        <div class="sl-head">
          <span class="sl-title">{{ t('apiDetail.stubListTitle', { n: examples.length }) }}</span>
          <div class="sl-head-actions">
            <!--
              只保留图钉（固定 / 取消固定）：取消固定后指针移出即自动收起，
              不再单独放收起按钮。浮层宽度（<1120）下不显示——固定与否都会
              自动收起，按钮无意义。
            -->
            <el-tooltip
              v-if="!isOverlay"
              :content="stubPinned ? t('apiDetail.stubUnpin') : t('apiDetail.stubPin')"
              placement="bottom"
            >
              <button
                class="mp-pane-toggle"
                :class="{ 'is-on': stubPinned }"
                :aria-pressed="stubPinned"
                :aria-label="stubPinned ? t('apiDetail.stubUnpin') : t('apiDetail.stubPin')"
                @click="toggleStubPin"
              >
                <el-icon><pin /></el-icon>
              </button>
            </el-tooltip>
            <template v-if="canEdit">
            <el-tooltip :content="t('apiDetail.newStubTip')" placement="bottom">
              <el-dropdown trigger="click" @command="onCreateExample">
                <el-button size="small" type="primary" plain>
                  <el-icon><plus /></el-icon>
                </el-button>
                <template #dropdown>
                  <el-dropdown-menu>
                    <el-dropdown-item command="blank">{{ t('apiDetail.tplBlank') }}</el-dropdown-item>
                    <el-dropdown-item command="page">{{ t('apiDetail.tplPage') }}</el-dropdown-item>
                    <el-dropdown-item command="error">{{ t('apiDetail.tplError') }}</el-dropdown-item>
                  </el-dropdown-menu>
                </template>
              </el-dropdown>
            </el-tooltip>
            <!-- 多选/全选/批量删除收进更多，避免标题栏拥挤 -->
            <el-tooltip :content="t('apiDetail.moreOps')" placement="bottom">
              <el-dropdown trigger="click" @command="onStubMoreCommand">
                <el-button size="small">
                  <el-icon><more-filled /></el-icon>
                </el-button>
                <template #dropdown>
                  <el-dropdown-menu>
                    <el-dropdown-item command="toggle-multi">
                      <el-icon><operation /></el-icon>{{ multiSelectMode ? t('common.action.exitMultiSelect') : t('common.action.multiSelect') }}
                    </el-dropdown-item>
                    <el-dropdown-item v-if="multiSelectMode" command="toggle-all">
                      <el-icon><finished /></el-icon>{{ allStubChecked ? t('common.action.unselectAll') : t('common.action.selectAll') }}
                    </el-dropdown-item>
                    <el-dropdown-item
                      v-if="multiSelectMode && checkedStubIds.length > 0"
                      command="batch-delete"
                    >
                      <el-icon><delete /></el-icon>{{ t('apiDetail.deleteSelected', { n: checkedStubIds.length }) }}
                    </el-dropdown-item>
                  </el-dropdown-menu>
                </template>
              </el-dropdown>
            </el-tooltip>
            </template>
          </div>
        </div>
        <div class="sl-items" @contextmenu.prevent="onStubListContextMenu">
          <div
            v-for="(ex, idx) in examples"
            :key="ex.id"
            :class="['sl-item', { active: ex.id === currentExampleId, 'sl-item--drag-over': dragOverId === ex.id, 'sl-item--checked': checkedStubIds.includes(ex.id) }]"
            :draggable="canEdit && !multiSelectMode"
            @click="multiSelectMode ? toggleStubCheck(ex.id) : onSwitchExample(ex.id)"
            @contextmenu.prevent="canEdit && !multiSelectMode && onStubContextMenu($event, ex)"
            @dragstart="onDragStart($event, idx)"
            @dragover.prevent="onDragOver($event, idx)"
            @dragleave="onDragLeave"
            @drop.prevent="onDrop($event, idx)"
            @dragend="onDragEnd"
          >
            <el-checkbox
              v-if="multiSelectMode"
              :model-value="checkedStubIds.includes(ex.id)"
              @change="toggleStubCheck(ex.id)"
              @click.stop
              class="sl-item-checkbox"
            />
            <div class="sl-item-content">
              <div class="sl-item-header">
                <span class="sl-item-name">{{ ex.name }}</span>
                <span class="sl-item-status">{{ ex.status_code }}</span>
              </div>
              <div class="sl-item-meta">
                <el-tag v-if="isEffectiveDefault(ex)" size="small" type="success" effect="plain">{{ t('apiDetail.defaultTag') }}</el-tag>
                <el-tag v-if="ex.is_recorded" size="small" type="warning" effect="plain">{{ t('apiDetail.recordedTag') }}</el-tag>
                <span class="sl-item-body-preview">{{ ex.response_body?.slice(0, 40) || '' }}</span>
              </div>
              <div class="sl-item-footer">
                <span
                  class="sl-item-id"
                  :title="t('common.copy.clickToCopyId', { id: ex.id })"
                  @click.stop="onCopyId(ex.id)"
                >#{{ idx + 1 }}{{ t('apiDetail.stubRef', { id: shortId(ex.id) }) }}</span>
              </div>
            </div>
          </div>
        </div>
      </aside>

      <!-- Stub 卡片右键菜单 -->
      <ul
        v-if="stubCtxMenu.visible"
        ref="stubCtxMenuEl"
        class="stub-ctx-menu"
        :style="{ left: stubCtxMenu.x + 'px', top: stubCtxMenu.y + 'px' }"
        @click.stop
      >
        <li @click="menuCreateStub">
          <el-icon><plus /></el-icon>{{ t('apiDetail.newStub') }}
        </li>
        <li v-if="stubCtxMenu.stub && !isEffectiveDefault(stubCtxMenu.stub)" @click="menuSetDefaultStub">
          <el-icon><star /></el-icon>{{ t('common.action.setDefault') }}
        </li>
        <li @click="menuCloneStub">
          <el-icon><copy-document /></el-icon>{{ t('apiDetail.clone') }}
        </li>
        <li class="danger" @click="menuDeleteStub">
          <el-icon><delete /></el-icon>{{ t('common.action.delete') }}
        </li>
      </ul>

      <!-- Stub 列表空白区域右键菜单 -->
      <ul
        v-if="stubListCtxMenu.visible"
        ref="stubListCtxMenuEl"
        class="stub-ctx-menu"
        :style="{ left: stubListCtxMenu.x + 'px', top: stubListCtxMenu.y + 'px' }"
        @click.stop
      >
        <li @click="menuCreateStubFromList">
          <el-icon><plus /></el-icon>{{ t('apiDetail.newStub') }}
        </li>
      </ul>

      <!-- 右侧编辑器 -->
      <section class="ad-editor">
        <example-editor
          v-if="currentExample"
          ref="editorRef"
          :model-value="currentExample"
          :project-id="form.project_id"
          :project-code="workbenchProjectCode"
          :mock-base-url="mockBaseUrl"
          :api-path="form.path || '/'"
          :api-method="form.method || 'GET'"
          :api-match-type="form.match_type || 'exact'"
          :api-protocol="currentProtocol"
          :api-grpc-spec="form.grpc_spec ?? null"
          :proto-filename="grpcProtoFilename"
          :readonly="!canEdit"
          :api-pre-steps="form.pre_steps"
          :api-post-steps="form.post_steps"
          @saved="onExampleSaved"
        />
        <el-empty v-else :description="t('apiDetail.selectStubHint')" />
      </section>
    </main>
  </div>
</template>

<script setup lang="ts">
const emit = defineEmits<{ (e: 'api-basic-saved'): void }>()
import HelpIcon from '@/components/common/HelpIcon.vue'
import PaneHandle from '@/components/workbench/PaneHandle.vue'
import { panesOverlay, usePaneCollapse } from '@/composables/usePaneCollapse'
import { computed, inject, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch, type Ref } from 'vue'
import { useRoute, useRouter, onBeforeRouteLeave, onBeforeRouteUpdate } from 'vue-router'
import { Check, CopyDocument, Delete, DocumentCopy, Expand, Finished, MoreFilled, Operation, Pin, Plus, Promotion, Star, WarningCircle } from '@/components/icons'
import { ElMessage, ElMessageBox, ElNotification } from 'element-plus'
import { useI18n } from 'vue-i18n'

import {
  getApi,
  getExampleHits,
  shadowPreview,
  updateApi,
  type ApiItem,
  type ApiProtocol,
  type ApiStep,
  type GrpcMethodSpec,
  type HttpMethod,
  type MatchType,
} from '@/api/apis'
import { loadStoredToken } from '@/api/client'
import { listAssets } from '@/api/assets'
import type { Project } from '@/api/projects'
import {
  cloneExample,
  createExample,
  deleteExample,
  batchDeleteExamples,
  getExample,
  listExamples,
  reorderExamples,
  updateExample,
  type ApiExample,
} from '@/api/examples'
import {
  deletedResourceIds,
  isApiDeletedEvent,
  isProjectDeletedEvent,
  onAssistantApplied,
  type AssistantAppliedDetail,
} from '@/utils/assistantApplied'
import ExampleEditor from '@/components/workbench/ExampleEditor.vue'
import GrpcSpecBar from '@/components/workbench/GrpcSpecBar.vue'
import { isCanceledError } from '@/utils/errorText'
import { clearOtherDefaults, effectiveDefaultId as resolveEffectiveDefaultId } from '@/utils/effectiveDefault'
import { buildGrpcEndpointUrl, buildMockBaseUrl, buildProtocolMockUrl } from '@/utils/mockUrl'
import { samplePathFromRegex } from '@/utils/smartRequest'
import {
  PROTOCOL_OPTIONS,
  buildMatchBodyPayload,
  buildProtocolCopyCommand,
  isMethodLocked,
  matchConditionString,
  normalizeProtocol,
  protocolAllowedMethods,
  protocolPathPlaceholder,
  resolvePathParamsInUrl,
} from '@/utils/protocolMeta'
import { stubTemplates, type StubTemplateKind } from '@/utils/stubTemplates'
import { copyToClipboard } from '@/utils/clipboard'
import { shortId } from '@/utils/shortId'
import { useCtxMenu } from '@/utils/ctxMenu'
import { writeSelection, clearSelection } from '@/utils/workbenchMemory'
import { prefetchLastRequestContext } from '@/api/logs'
import {
  invalidateApiDetailCache,
  invalidatePreviewCacheForApi,
  invalidatePreviewCacheForExample,
  sharedApiDetailCache,
} from '@/utils/apiDetailCache'

const { t, locale } = useI18n()
const route = useRoute()
const router = useRouter()
const projectId = computed(() => String(route.params.id ?? ''))
const apiId = computed(() => String(route.params.apiId ?? ''))
/**
 * `examples` 当前属于哪个接口。
 *
 * 修复：跨接口跳转（试一试 → 跳到命中模板）时 `router.push` 会**同时**
 * 改 `params.apiId` 与 `query.exampleId`，而 `watch(route.query.exampleId)`
 * 在 `load()` 的 await 之前就触发 —— 它拿**旧接口**的 examples 去查新模板 id，
 * 于是误报「模板 #747 不存在或已删除」（模板其实存在，只是属于新接口）。
 * 现在只有「examples 已属于当前 apiId」时才让 watcher 处理，否则交给 load()。
 */
const examplesForApiId = ref<string | null>(null)

// WorkbenchView 把 project 注入下来，用来拼 mock url
const workbenchProject = inject<Ref<Project | null>>('workbenchProject')
/** 内容可编辑（公开项目访客只读）；默认 true 防止非工作台挂载时误锁 */
const canEdit = inject<Ref<boolean>>('canEditProject', ref(true))
const isStrictMember = inject<Ref<boolean | undefined>>('isStrictMember', ref(undefined))
/**
 * 响应模板列表收起 / 悬停预览 / 固定（按接口持久化）。
 * 状态机与接口目录共用 usePaneCollapse（设计真源：
 * docs/ui-proto/workbench-pane-rail.html）：
 * - 收起态只留一条竖线；悬停预览、点击固定、图钉取消固定后移开自动收起
 * - 浮层态（容器 < 1120，含打开 AI 助手）面板浮在编辑器上
 */
const isOverlay = panesOverlay
function stubCollapsedKey(): string {
  return `simmock:stub-collapsed:${apiId.value || ''}`
}
function readStubCollapsed(): boolean {
  try {
    return localStorage.getItem(stubCollapsedKey()) === '1'
  } catch { return false }
}
function saveStubCollapsed(collapsed: boolean) {
  try {
    localStorage.setItem(stubCollapsedKey(), collapsed ? '1' : '0')
  } catch { /* ignore */ }
}
const {
  open: stubOpen,
  pinned: stubPinned,
  ghostHit: stubGhostHit,
  pin: pinStub,
  togglePin: toggleStubPin,
  handleEnter: stubHandleEnter,
  handleLeave: stubHandleLeave,
  panelEnter: stubPanelEnter,
  panelLeave: stubPanelLeave,
  restore: restoreStub,
} = usePaneCollapse('stub', {
  persist: saveStubCollapsed,
  initialCollapsed: readStubCollapsed(),
})
const stubCollapsed = computed(() => !stubOpen.value)
/**
 * 未固定 = 悬停预览：浮层盖在编辑器上，编辑器位置固定不变。
 * 旧实现收起态仍占文档流，悬停展开时编辑器逐帧被挤 —— 与 AppShell
 * 侧栏 / 工作台目录同一类抖动。固定（pinned）才让内容主动让位。
 */
const stubFloating = computed(() => !isOverlay.value && !stubPinned.value)
/**
 * ghost 把手盖在面板左缘，指针事件不再落到面板本身：展开后把 enter/leave
 * 转发给面板处理器，维持「进入面板取消收起、离开面板延迟收起」的语义。
 */
function onStubHandleEnter() {
  if (stubOpen.value) stubPanelEnter()
  else stubHandleEnter()
}
function onStubHandleLeave() {
  if (stubOpen.value) stubPanelLeave()
  else stubHandleLeave()
}

/** 切接口时换收起记忆（按接口存）；浮层态由容器宽度统一驱动，不在这里动 */
watch(apiId, () => {
  restoreStub(readStubCollapsed())
})

/**
 * 关闭/刷新页面的原生拦截：基本信息改了但模板没改时，编辑器内部的
 * beforeunload 不会触发，这里补上。只在卸载那一刻对比一次，无常驻消耗。
 */
function onPageBeforeUnload(e: BeforeUnloadEvent) {
  if (!loadStoredToken()) return
  if (hasBasicChanges() || hasStubChanges()) {
    e.preventDefault()
    e.returnValue = ''
  }
}
let apiDetailUnmounted = false
let loadController: AbortController | null = null
let loadSeq = 0
let hitsSeq = 0
let loadingMaskTimer: ReturnType<typeof setTimeout> | null = null
function clearLoadingMaskTimer() {
  if (loadingMaskTimer) {
    clearTimeout(loadingMaskTimer)
    loadingMaskTimer = null
  }
}
window.addEventListener('beforeunload', onPageBeforeUnload)
onBeforeUnmount(() => {
  apiDetailUnmounted = true
  apiStepsRefreshSeq += 1
  loadSeq += 1
  hitsSeq += 1
  clearLoadingMaskTimer()
  loadController?.abort()
  loadController = null
  window.removeEventListener('beforeunload', onPageBeforeUnload)
})

const loading = ref(false)
const showLoadingMask = ref(false)
const isApiSyncPending = computed(() => loading.value && examplesForApiId.value !== apiId.value)
const saving = ref(false)
const form = reactive<Partial<ApiItem>>({
  protocol: 'http' as ApiProtocol,
  grpc_spec: null as GrpcMethodSpec | null,
  method: 'GET',
  path: '/',
  match_type: 'exact' as MatchType,
  priority: 0,
  name: '',
  description: '',
})

/** 当前表单协议（归一化别名，未知值兜底 http） */
const currentProtocol = computed<ApiProtocol>(() => normalizeProtocol(form.protocol))
/** 当前协议允许的请求方法 */
const allowedMethods = computed<HttpMethod[]>(() => protocolAllowedMethods(currentProtocol.value))

function protocolLabel(p: ApiProtocol): string {
  switch (normalizeProtocol(p)) {
    case 'graphql': return t('protocol.nameGraphql')
    case 'sse': return t('protocol.nameSse')
    case 'websocket': return t('protocol.nameWebsocket')
    case 'grpc': return t('protocol.nameGrpc')
    default: return t('protocol.nameHttp')
  }
}

// 记录上一次保存的 API 基本信息快照；是否"有未保存修改"只在保存 / 切换 /
// 离开等离散时机按需对比一次，不做常驻监听（之前 basicDirty/stubDirty
// computed 被保存按钮 :disabled 绑定，每次击键都触发全量 JSON 序列化，多余消耗）。
let savedBasicSnapshot = JSON.stringify(form)
/** 顶部基本信息表单是否有未保存修改（按需对比） */
function hasBasicChanges(): boolean {
  return JSON.stringify(form) !== savedBasicSnapshot
}

// 拿到 ExampleEditor 的 expose（hasUnsavedChanges / onSave），用于切换 example 前确认 + 统一保存
const editorRef = ref<InstanceType<typeof ExampleEditor> | null>(null)

/** 当前响应模板是否有未保存修改（按需对比，调编辑器快照函数） */
function hasStubChanges(): boolean {
  try {
    return editorRef.value?.hasUnsavedChanges?.() ?? false
  } catch {
    return false
  }
}

// 接口级前后置：数据由 ApiStepsPane 在模板页签内直接编辑 form.pre_steps/post_steps（同引用，原地变更）

/** 后端步骤归一化：只保留 op_id/required/fallback/timeout_ms，其余丢弃 */
function normalizeApiSteps(raw: unknown): ApiStep[] {
  if (!Array.isArray(raw)) return []
  const out: ApiStep[] = []
  for (const s of raw) {
    if (!s || typeof s !== 'object') continue
    const r = s as Record<string, unknown>
    const opId = String(r.op_id ?? '').trim()
    if (!opId) continue
    const step: ApiStep = { op_id: opId }
    if (r.required === false) step.required = false
    if (r.fallback && typeof r.fallback === 'object') {
      step.fallback = { ...(r.fallback as Record<string, unknown>) }
    }
    // timeout_ms 缺失/脏值不落到 form：交给 ApiStepsPane 按 10s 展示，
    // 避免把后端回落后的默认值当成用户显式配置存回去
    const t = Number(r.timeout_ms)
    if (Number.isFinite(t) && t >= 100 && t <= 30_000) step.timeout_ms = Math.round(t)
    out.push(step)
  }
  return out
}

/** 接口级前后置编辑已搬进 ApiStepsPane（模板页签内），增删与 fallback 解析见该组件；数据仍归本页 form 所有，随保存透传 */

const examples = ref<ApiExample[]>([])
/**
 * 有效默认：显式 is_default 优先；没有时 id 最小的模板接替默认。
 *
 * 与后端 select_example / match-test 同口径。只在读取时虚拟化，不写库
 * 因此删除当前默认后无需额外请求，列表自然把剩余最小 id 标为默认。
 */
const effectiveDefaultId = computed<string | null>(
  () => resolveEffectiveDefaultId(examples.value),
)
function isEffectiveDefault(ex: ApiExample): boolean {
  return ex.id === effectiveDefaultId.value
}
/* 近 7 天命中数 + 条件摘要 */
const exampleHits = ref<Record<string, number>>({})
function condCounts(ex: ApiExample): [number, number, number, number] {
  const n = (o: any) => (o ? Object.keys(o).length : 0)
  return [n(ex.match_headers), n(ex.match_query), n(ex.match_body), n((ex as any).match_path_params)]
}
function condSummary(ex: ApiExample): string {
  const [h, q, b, p] = condCounts(ex)
  const total = h + q + b + p
  if (!total) return isEffectiveDefault(ex) ? t('apiDetail.condFallback') : t('apiDetail.condUnconditional')
  const mode = (ex as any).match_mode === 'any' ? t('apiDetail.condAny') : t('apiDetail.condAll')
  return `H${h} Q${q} B${b} P${p}·${mode}`
}
async function loadExampleHits(targetId = apiId.value, signal?: AbortSignal) {
  const pid = workbenchProject?.value?.id || projectId.value
  if (!pid || !targetId) return
  const seq = ++hitsSeq
  try {
    // 静默：接口被删/无权时只保留 load() catch 里那条 apiGone 提示，
    // 否则 example-hits 的 404 会在它上面再叠一条红色原始报错。
    const { data } = await getExampleHits(pid, targetId, 7, { signal, silent: true })
    if (apiDetailUnmounted || seq !== hitsSeq || signal?.aborted) return
    exampleHits.value = data || {}
  } catch (e: any) {
    if (isCanceledError(e) || signal?.aborted) return
    /* 看板失败不挡主列表 */
  }
}

const currentExampleId = ref<string | null>(null)

/**
 * 把「当前位置」记进 workbench 记忆，供侧栏「工作台」返回时还原。
 *
 * 为什么记这里而不是在 AppShell 里监听路由：模板的选中项有几条**不经过路由**
 * 的变化路径——新建、克隆、删除当前项后回落默认。
 * 只认路由的话，这几种切走再回来会落到旧模板上。挂在 `currentExampleId` 上
 * 则「屏幕上显示的是哪张」与「记下来的是哪张」永远一致。
 */
watch(
  [currentExampleId, apiId],
  ([exId, id]) => {
    if (!id || !form.project_id) return
    // 跨接口切换期间 examples 还是旧接口的：等新接口选定模板后再写记忆
    if (examplesForApiId.value !== id) return
    // 项目 id 取 form.project_id（load() 从接口填的），而不是路由的 params.id ——
    // 后者在接口详情页存在，但换成 form 这份「已与后端对齐」的值更稳，
    // 且写记忆发生在接口加载之后，不存在「project_id 还没填就先记了空」。
    writeSelection(form.project_id, { apiId: id, exampleId: exId })
  },
  { immediate: true },
)

// 单独跟踪当前正在切换默认的 example id，让按钮显示 loading 同时屏蔽重复点击
const settingDefaultId = ref<string | null>(null)
// 同理，跟踪当前正在克隆的 example id，避免双击重复发起
const cloningExampleId = ref<string | null>(null)
const currentExample = computed(() =>
  examples.value.find((e) => e.id === currentExampleId.value) || null,
)

// ----------- 多选模式 -----------
const multiSelectMode = ref(false)
const checkedStubIds = ref<string[]>([])
const allStubChecked = computed(() =>
  examples.value.length > 0 && checkedStubIds.value.length === examples.value.length,
)

function toggleMultiSelect() {
  multiSelectMode.value = !multiSelectMode.value
  if (!multiSelectMode.value) {
    checkedStubIds.value = []
  }
}

/** 标题栏「更多」命令分发：多选 / 全选 / 批量删除 */
function onStubMoreCommand(cmd: string) {
  if (cmd === 'toggle-multi') toggleMultiSelect()
  else if (cmd === 'toggle-all') toggleSelectAllStubs()
  else if (cmd === 'batch-delete') onBatchDeleteStubs()
}

function toggleSelectAllStubs() {
  if (allStubChecked.value) {
    checkedStubIds.value = []
  } else {
    checkedStubIds.value = examples.value.map((e) => e.id)
  }
}

function toggleStubCheck(id: string) {
  const idx = checkedStubIds.value.indexOf(id)
  if (idx >= 0) {
    checkedStubIds.value.splice(idx, 1)
  } else {
    checkedStubIds.value.push(id)
  }
}

async function onBatchDeleteStubs() {
  if (!canEdit.value || isApiSyncPending.value) return
  if (checkedStubIds.value.length === 0) return
  try {
    const killsDefault =
      effectiveDefaultId.value !== null &&
      checkedStubIds.value.includes(effectiveDefaultId.value)
    const killsAll = checkedStubIds.value.length >= examples.value.length
    await ElMessageBox.confirm(
      t('apiDetail.batchDeleteConfirm', {
        n: checkedStubIds.value.length,
        detail: killsDefault
          ? t(killsAll
            ? 'apiDetail.batchDeleteDetailAll'
            : 'apiDetail.batchDeleteDetailDefault')
          : '',
      }),
      t('apiDetail.batchDeleteTitle'),
      { type: 'warning', confirmButtonText: t('common.action.delete'), cancelButtonText: t('common.action.cancel') },
    )
    await batchDeleteExamples(form.project_id || projectId.value, apiId.value, checkedStubIds.value)
    ElMessage.success(t('apiDetail.deletedCount', { n: checkedStubIds.value.length }))
    // 从本地列表移除已删除的
    const deletedIds = new Set(checkedStubIds.value)
    invalidateApiDetailCache(apiId.value)
    for (const did of deletedIds) invalidatePreviewCacheForExample(did)
    examples.value = examples.value.filter((e) => !deletedIds.has(e.id))
    // 如果当前选中的被删除了，切到有效默认（无显式默认时 = 最小 id）
    if (currentExampleId.value && deletedIds.has(currentExampleId.value)) {
      currentExampleId.value = effectiveDefaultId.value
    }
    checkedStubIds.value = []
    multiSelectMode.value = false
  } catch {
    // 用户取消
  }
}

/**
 * 拼出可访问的 mock URL：
 * - 外层命名空间是 project.code（后端只认 /mock/{code}）
 * - 接口 path 已经以 / 开头，所以直接拼
 * - 不强制 origin，使用 location.origin 让本地 / 测试 / 生产环境通用
 * - 路径里的 {param} 不替换，让测试工程师自己改成具体值
 */
const isRegexMockCall = computed(() => currentProtocol.value !== 'grpc' && form.match_type === 'regex')
const regexSamplePath = ref('')

watch(
  [() => form.path, () => form.match_type, currentProtocol],
  ([path]) => {
    if (isRegexMockCall.value && path) {
      regexSamplePath.value = samplePathFromRegex(path, undefined, { random: true })
    } else {
      regexSamplePath.value = ''
    }
  },
  { immediate: true },
)

const mockUrl = computed(() => {
  if (isRegexMockCall.value) {
    const sample = regexSamplePath.value || samplePathFromRegex(form.path || '')
    return buildProtocolMockUrl(workbenchProject?.value, sample, currentProtocol.value)
  }
  return buildProtocolMockUrl(workbenchProject?.value, form.path, currentProtocol.value)
})
const workbenchProjectCode = computed(() => workbenchProject?.value?.code || '')
/* 复制用 URL——{param} 占位替换为示例值 1，直接 curl 可调通 */
const mockUrlForCopy = computed(() => mockUrl.value.replace(/\{[^/]+\}/g, '1'))
/** gRPC 没有 `/mock/{code}/...` 形式的调用 URL：展示 host:port，项目通过 Metadata 路由 */
const grpcEndpoint = computed(() => (currentProtocol.value === 'grpc' ? buildGrpcEndpointUrl() : ''))
const mockCallDisplay = computed(() => (currentProtocol.value === 'grpc' ? grpcEndpoint.value : mockUrl.value))
const mockCallTitle = computed(() =>
  currentProtocol.value === 'grpc'
    ? t('apiDetail.grpcEndpointTip', {
        endpoint: grpcEndpoint.value,
        project: workbenchProject?.value?.code || '',
        path: form.path || '',
      })
    : mockUrl.value,
)
const mockCallCopyTip = computed(() =>
  currentProtocol.value === 'grpc'
    ? t('apiDetail.copyGrpcEndpointTitle')
    : t('apiDetail.copyMockUrlTitle'),
)
const mockUrlHasParams = computed(() => /\{[^/]+\}/.test(mockUrl.value))
const copyCommandLabel = computed(() => {
  if (currentProtocol.value === 'websocket') return t('protocol.btnWebsocat')
  if (currentProtocol.value === 'grpc') return t('protocol.btnGrpcurl')
  return 'cURL'
})
const copyCommandTip = computed(() => {
  if (currentProtocol.value === 'websocket') return t('protocol.copyWebsocat')
  if (currentProtocol.value === 'grpc') return t('protocol.copyGrpcurl')
  return t('apiDetail.copyCurlTip')
})

/**
 * 试一试用的 mock 基础 URL：origin + /mock/{code}（不带 api path）。
 * 试一试里的"模拟请求 path"由用户自由填（比如把模板 /orders/{id} 改成
 * /orders/123 看真实命中），所以这里只给前缀。
 */
const mockBaseUrl = computed(() => buildMockBaseUrl(workbenchProject?.value))

/** 当前 gRPC 接口所选 .proto 资产的文件名（grpcurl -proto 用）；解析不到为空串 */
const grpcProtoFilename = ref('')
let grpcProtoFilenameSeq = 0
async function resolveGrpcProtoFilename(): Promise<void> {
  const seq = ++grpcProtoFilenameSeq
  const key = (form.grpc_spec?.proto_asset_key || '').trim()
  const pid = form.project_id || projectId.value
  if (currentProtocol.value !== 'grpc' || !key || !pid) {
    grpcProtoFilename.value = ''
    return
  }
  try {
    const { data } = await listAssets(pid, { page: 1, pageSize: 200 }, { silent: true })
    if (seq !== grpcProtoFilenameSeq) return
    const items = data?.items ?? []
    const hit = items.find(
      (a) => (a.asset_key || '') === key || a.filename === key || a.name === key,
    )
    grpcProtoFilename.value = hit?.filename || ''
  } catch {
    if (seq === grpcProtoFilenameSeq) grpcProtoFilename.value = ''
  }
}

watch(
  () => [currentProtocol.value, form.project_id, form.grpc_spec?.proto_asset_key] as const,
  () => {
    void resolveGrpcProtoFilename()
  },
  { immediate: true },
)

/**
 * Mock URL 横向滚轮：URL 超长被截断时，悬浮上去滚滚轮即可横向查看全文。
 * 只靠 CSS 的 overflow-x 在部分浏览器（Safari）下竖滚轮不会自动转横滚，
 * 所以这里显式接管；短 URL 无溢出时不拦截，页面正常滚动不受影响。
 */

async function onCopyMockUrl() {
  try {
    if (currentProtocol.value === 'grpc') {
      const endpoint = grpcEndpoint.value
      await copyToClipboard(endpoint)
      ElMessage.success(
        t('apiDetail.copyGrpcEndpoint', {
          endpoint,
          project: workbenchProject?.value?.code || '',
        }),
      )
      return
    }
    if (isRegexMockCall.value) {
      const nextPath = samplePathFromRegex(form.path || '', undefined, { random: true })
      regexSamplePath.value = nextPath
      const url = buildProtocolMockUrl(workbenchProject?.value, nextPath, currentProtocol.value)
      await copyToClipboard(url)
      ElMessage.success(t('apiDetail.copyMockRegex', { path: nextPath }))
      return
    }
    await copyToClipboard(mockUrlForCopy.value)
    ElMessage.success(
      mockUrlHasParams.value
        ? t('apiDetail.copyMockWithParams', { param: '{param}' })
        : t('apiDetail.copyMock'),
    )
  } catch {
    ElMessage.error(t('apiDetail.copyFailed'))
  }
}

/* 当前模板 equalTo 条件 → curl 的 query/header */
function condEqualPairs(obj: any): [string, string][] {
  const out: [string, string][] = []
  if (obj && typeof obj === 'object') {
    for (const [k, v] of Object.entries(obj)) {
      const value = matchConditionString(v)
      if (value !== undefined) out.push([k, value])
    }
  }
  return out
}

/** 单个匹配条件的值（兼容 {operator:'equalTo', value} 形态） */
function matchConditionScalar(raw: any): unknown {
  if (raw && typeof raw === 'object' && !Array.isArray(raw) && 'value' in raw) {
    return (raw as any).value
  }
  return raw
}

/** 从当前模板 match_body 的 jsonpath:$.variables.* / $.variables.* / variables.* 条件重建 variables */
function graphqlVariablesFromExample(ex: ApiExample | null): Record<string, unknown> {
  const payload = buildMatchBodyPayload((ex as any)?.match_body)
  const vars = payload.variables
  return vars && typeof vars === 'object' && !Array.isArray(vars)
    ? (vars as Record<string, unknown>)
    : {}
}

function scalarString(raw: unknown): string | undefined {
  const value = matchConditionScalar(raw)
  if (typeof value !== 'string') return undefined
  const trimmed = value.trim()
  return trimmed || undefined
}

/** 从当前模板 match_body 里读取 GraphQL operationName（兼容各路径别名与条件对象） */
function graphqlOperationFromExample(ex: ApiExample | null): string | undefined {
  const body = (ex as any)?.match_body
  if (!body || typeof body !== 'object') return undefined
  for (const key of [
    'operationName',
    'operation_name',
    '$.operationName',
    '$.operation_name',
    'jsonpath:$.operationName',
    'jsonpath:$.operation_name',
  ]) {
    if (key in body) return scalarString((body as any)[key])
  }
  return undefined
}

/** 从当前模板 match_body 里读取 GraphQL query 条件（有则复制命令直接用该 query） */
function graphqlQueryFromExample(ex: ApiExample | null): string | undefined {
  const body = (ex as any)?.match_body
  if (!body || typeof body !== 'object') return undefined
  for (const key of ['query', '$.query', 'jsonpath:$.query']) {
    if (key in body) return scalarString((body as any)[key])
  }
  return undefined
}

async function onCopyCurl() {
  const ex = currentExample.value
  const qrys = condEqualPairs((ex as any)?.match_query)
  const allowQuery = currentProtocol.value !== 'grpc'
  let url = resolvePathParamsInUrl(mockUrl.value, (ex as any)?.match_path_params)
  if (allowQuery && qrys.length) {
    const sep = url.includes('?') ? '&' : '?'
    url += sep + qrys.map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(v)}`).join('&')
  }
  const command = buildProtocolCopyCommand({
    protocol: currentProtocol.value,
    method: form.method || 'GET',
    url,
    headers: condEqualPairs((ex as any)?.match_headers),
    grpcSpec: form.grpc_spec ?? null,
    protoFileName: grpcProtoFilename.value,
    graphqlOperation: graphqlOperationFromExample(ex),
    graphqlVariables: graphqlVariablesFromExample(ex),
    graphqlQuery: graphqlQueryFromExample(ex),
    requestBody: buildMatchBodyPayload((ex as any)?.match_body),
    projectCode: workbenchProject?.value?.code || '',
  })
  try {
    await copyToClipboard(command)
    if (allowQuery && qrys.length) {
      ElMessage.success(t('apiDetail.copyCurlWithParams'))
    } else if (currentProtocol.value === 'websocket' || currentProtocol.value === 'grpc') {
      ElMessage.success(t('protocol.copied'))
    } else {
      ElMessage.success(t('apiDetail.copyCurl'))
    }
  } catch {
    ElMessage.error(
      currentProtocol.value === 'grpc' ? t('protocol.copyFailed') : t('apiDetail.copyFailed'),
    )
  }
}

async function onProtocolChange(nextRaw: string) {
  if (!canEdit.value) return
  const next = normalizeProtocol(nextRaw)
  if (next === currentProtocol.value) return
  try {
    await ElMessageBox.confirm(
      t('protocol.switchConfirm'),
      t('protocol.switchTitle'),
      {
        type: 'warning',
        confirmButtonText: t('protocol.actionConfirm'),
        cancelButtonText: t('protocol.actionCancel'),
      },
    )
  } catch {
    return
  }
  form.protocol = next
  if (next === 'graphql' || next === 'grpc') {
    form.method = 'POST'
  } else if (next === 'websocket') {
    form.method = 'GET'
  } else if (next === 'sse') {
    if (form.method !== 'GET' && form.method !== 'POST') form.method = 'GET'
  }
  ElMessage.success(t('protocol.switchDone'))
}

function onSyncGrpcPath(nextPath: string) {
  form.path = nextPath
}

/**
 * API → 基本信息表单的唯一映射。
 *
 * load() 与 AI 刷新共用一份，避免两处字段清单漂移。
 */
function applyApiToForm(api: ApiItem): void {
  Object.assign(form, {
    protocol: normalizeProtocol(api.protocol),
    grpc_spec: api.grpc_spec ? { ...api.grpc_spec } : null,
    method: api.method,
    path: api.path,
    match_type: api.match_type,
    priority: api.priority,
    name: api.name || '',
    description: api.description || '',
    project_id: api.project_id,
    pre_steps: normalizeApiSteps(api.pre_steps),
    post_steps: normalizeApiSteps(api.post_steps),
  })
}

function selectInitialExampleId(ex: ApiExample[], warnMissingRequested: boolean): string | null {
  const requested = requestedExampleId()
  if (requested !== null) {
    if (ex.some((e) => e.id === requested)) {
      return requested
    }
    if (warnMissingRequested) {
      ElMessage.warning(t('apiDetail.stubNotFound', { n: shortId(requested) }))
    }
  }
  const def = ex.find((e) => e.id === resolveEffectiveDefaultId(ex))
  return def?.id ?? null
}

async function load() {
  const targetApiId = apiId.value
  if (!targetApiId) return
  loadController?.abort()
  const ac = new AbortController()
  loadController = ac
  const seq = ++loadSeq
  const syncBasicFromApi = (api: ApiItem) => {
    applyApiToForm(api as ApiItem)
    savedBasicSnapshot = JSON.stringify(form)
    prevMatchType.value = api.match_type || 'exact'
  }
  clearLoadingMaskTimer()
  multiSelectMode.value = false
  checkedStubIds.value = []
  closeStubCtxMenu()
  closeStubListCtxMenu()
  dragFromIdx.value = null
  dragOverId.value = null
  settingDefaultId.value = null
  cloningExampleId.value = null
  exampleHits.value = {}
  assistantRefreshSeq.clear()
  loading.value = true
  const pidForCache = workbenchProject?.value?.id || projectId.value
  if (pidForCache && isStrictMember.value === true) {
    prefetchLastRequestContext(pidForCache, targetApiId)
  }
  const cached = pidForCache ? sharedApiDetailCache.get(pidForCache, targetApiId) : null
  if (cached) {
    syncBasicFromApi(cached.api as ApiItem)
    examples.value = cached.examples
    examplesForApiId.value = targetApiId
    currentExampleId.value = selectInitialExampleId(cached.examples, false)
    showLoadingMask.value = false
  } else {
    examplesForApiId.value = null   // 加载期间 examples 还属于旧接口
    showLoadingMask.value = false
    loadingMaskTimer = setTimeout(() => {
      loadingMaskTimer = null
      if (!apiDetailUnmounted && seq === loadSeq && loading.value) {
        showLoadingMask.value = true
      }
    }, 120)
  }
  void loadExampleHits(targetApiId, ac.signal)
  try {
    const [{ data: api }, { data: ex }] = await Promise.all([
      // 两个都 silent：接口可能刚好被删了/无权访问（尤其从侧栏「工作台」还原
      // 上次位置时）。那不是异常路径，交给下面的 catch 说人话，而不是弹接口层
      // 的原始报错。examples 不 silent 会红弹「API xxx 不存在」双 toast
      getApi(pidForCache, targetApiId, { silent: true, signal: ac.signal }),
      listExamples(pidForCache, targetApiId, { silent: true, signal: ac.signal }),
    ])
    if (apiDetailUnmounted || seq !== loadSeq || ac.signal.aborted) return
    const cachePid = (api as ApiItem).project_id || pidForCache
    if (cachePid) {
      sharedApiDetailCache.set(cachePid, targetApiId, { api: api as ApiItem, examples: ex })
    }
    if (cached) {
      // 后台复验：仅在表单未脏时同步，避免覆盖用户已编辑内容
      if (!hasBasicChanges()) {
        syncBasicFromApi(api as ApiItem)
      }
      const exChanged = JSON.stringify(ex) !== JSON.stringify(examples.value)
      if (exChanged) {
        const activeId = currentExampleId.value
        const activeEx = activeId != null ? examples.value.find((e) => e.id === activeId) : undefined
        if (hasStubChanges() && activeEx && ex.some((e) => e.id === activeEx.id)) {
          examples.value = ex.map((e) => (e.id === activeEx.id ? activeEx : e))
        } else {
          examples.value = ex
          const requested = requestedExampleId()
          if (requested !== null) {
            currentExampleId.value = selectInitialExampleId(ex, true)
          } else if (!ex.some((e) => e.id === currentExampleId.value)) {
            currentExampleId.value = selectInitialExampleId(ex, false)
          }
        }
      } else {
        const requested = requestedExampleId()
        if (requested !== null && currentExampleId.value !== requested) {
          if (!hasStubChanges() || !ex.some((e) => e.id === requested)) {
            currentExampleId.value = selectInitialExampleId(ex, true)
          }
        }
      }
      examplesForApiId.value = targetApiId
    } else {
      // 加载完成即为干净基线，否则保存会被误判为"有修改"
      //（初始快照是空表单默认值，还多了 project_id 键）
      syncBasicFromApi(api as ApiItem)
      examples.value = ex
      examplesForApiId.value = targetApiId
      currentExampleId.value = selectInitialExampleId(ex, true)
    }
  } catch (e) {
    if (apiDetailUnmounted || seq !== loadSeq || ac.signal.aborted || isCanceledError(e)) return
    invalidateApiDetailCache(targetApiId)
    invalidatePreviewCacheForApi(targetApiId)
    // 接口取不到（被删 / 无权 / 网络故障）。原本这里是 `try/finally` 无 catch，
    // 失败会变成 unhandled rejection 并把人留在半加载的坏页面上。
    // 侧栏「工作台」会还原上次看的位置，这让「那个接口已被删除」变得可达。
    // 清掉这条失效记录并退回工作台空态——空态是安全的一侧。
    // ⚠️ 用路由的项目 id 清，不能用 form.project_id —— 它只在 load **成功**
    // 后才被接口填上，失败路径上恒为 undefined，clearSelection 会清个寂寞
    clearSelection(projectId.value)
    const pid = projectId.value
    ElMessage.warning(t('apiDetail.apiGone'))
    router.replace(
      pid
        ? { name: 'workbench-home', params: { id: pid } }
        : { name: 'projects' },
    ).catch(() => {})
  } finally {
    clearLoadingMaskTimer()
    if (loadController === ac) loadController = null
    if (seq === loadSeq) {
      loading.value = false
      showLoadingMask.value = false
    }
  }
}

/**
 * 助手应用 / 撤销后的刷新。
 *
 * 不刷新时编辑器停在旧数据（响应体、名称、示例级 pre_steps），Save 却仍可点
 * 后端已改成落 ai_apply 版本（旧编辑器再保存会 409），但显示仍然骗人。这里按
 * example_id 重新拉一次：有未保存修改时**不覆盖**用户草稿，只提示；否则替换
 * 列表项，ExampleEditor 的 modelValue watcher 会重置表单与干净基线。
 *
 * v2 任务批准后也会走这里（api_example.* 步骤现在带 example_id）。
 * 新建模板不在当前列表里时改走 addCreatedExample：只追加列表、不碰编辑器。
 */
/**
 * 连续两次 AI 应用同一条模板时，慢的旧响应不能覆盖快的新响应。
 * 按示例 id 分槽：不同模板各自刷新，批量批准/一轮多步时不能相互作废
 * （全局单序号会让先到的模板刷新被后到的事件丢弃，而它恰好是当前页
 * 正在看的那条）。同一条模板的两次刷新仍按序号串行。
 */
const assistantRefreshSeq = new Map<string, number>()
function beginAssistantRefresh(exampleId: string): number {
  const seq = (assistantRefreshSeq.get(exampleId) ?? 0) + 1
  assistantRefreshSeq.set(exampleId, seq)
  return seq
}

/**
 * AI 新建/更新模板但当前列表里还没有这条：拉取后追加。
 *
 * create 要追加；update 也要兜住「同一任务先 create 后 update 同一模板，
 * create 的 GET 还没落地」的竞态——只认 create 会把后到的 update 永久丢掉。
 * 只动列表、不碰当前编辑器（即使有未保存草稿），所以不需要脏检查；
 * 用 api_id 限定「属于当前接口」，跨接口的事件在这里忽略。
 *
 * ⚠️ 刻意**不共用** update 的 assistantRefreshSeq：同一批可能连续 create
 * 多个模板（一条任务一次建 10 个），共用序号会让先到的追加被后到的事件
 * 作废，只有最后一个能进列表。不同 id 的追加互不覆盖，只需：
 * ① await 后复检接口（期间切走接口不能把旧接口模板塞进新列表）；
 * ② 按 id 去重（重复广播不产生重复项）。
 */
async function addMissingExample(detail: AssistantAppliedDetail): Promise<void> {
  if ((detail.action !== 'create' && detail.action !== 'update') || detail.example_id == null) return
  if (apiDetailUnmounted || loading.value || examplesForApiId.value !== apiId.value) return
  const targetApiId = detail.api_id
  if (targetApiId == null || targetApiId !== apiId.value) return
  const pid = workbenchProject?.value?.id || projectId.value
  if (!pid) return
  try {
    const { data } = await getExample(pid, targetApiId, detail.example_id)
    if (apiDetailUnmounted || loading.value || examplesForApiId.value !== apiId.value) return
    if (targetApiId !== apiId.value) return
    // 后端新建恒把新模板设为默认并清掉其它默认；本地只 push 会出现两个
    // 「默认」标签（/mock 已走新模板）。原地清标记，不换对象引用。
    if (data.is_default) clearOtherDefaults(examples.value, data.id)
    if (!examples.value.some((e) => e.id === data.id)) examples.value.push(data)
    invalidateApiDetailCache(targetApiId)
    invalidatePreviewCacheForExample(data.id)
  } catch {
    // 没取到就等下次进页/切接口重拉，不打断当前编辑
  }
}

/** 当前接口或所属项目已被 AI 删除时，安全退回工作台/项目列表（绕过脏拦截）。 */
function leaveDeletedApi(messageKey: string): void {
  if (apiDetailUnmounted) return
  const pid = projectId.value
  bypassDirtyLeaveGuard = true
  clearSelection(pid)
  ElMessage.warning(t(messageKey))
  router.replace(
    pid
      ? { name: 'workbench-home', params: { id: pid } }
      : { name: 'projects' },
  ).then((failure) => {
    if (failure) bypassDirtyLeaveGuard = false
  }).catch(() => {
    bypassDirtyLeaveGuard = false
  })
}

/** API 级前后置步骤刷新序号：连续两条事件时，旧的 API 响应不能覆盖新步骤。 */
let apiStepsRefreshSeq = 0

/**
 * API 级前置/后置步骤与接口元信息刷新（`api_steps.update` / `api.update`）。
 *
 * 用 applyApiToForm 写回**整份映射后的表单**，而不是只写 pre/post 两个字段：
 * 同一任务可能同时跑了 api.update 与 api_steps.update，只写部分字段却重设整表
 * 干净基线，会让页面保留旧值却显示「已保存」。
 * 两次 hasBasicChanges 复查保证表单在这期间没有任何用户输入，同时同步
 * prevMatchType，避免用户随后取消宽泛匹配弹窗时回滚到旧值。
 */
async function refreshApiStepsAfterAssistantApply(
  detail: AssistantAppliedDetail,
): Promise<void> {
  if (detail.api_id == null || detail.api_id !== apiId.value) return
  const pid = workbenchProject?.value?.id
  if (detail.project_id != null && pid != null && detail.project_id !== pid) return
  // 页面正在 load：它的响应可能比本刷新更旧，等下一次事件/刷新，避免互相覆盖。
  if (apiDetailUnmounted || loading.value) return
  if (hasBasicChanges()) {
    if (detail.resource_kind === 'api') ElMessage.warning(t('apiDetail.assistantAppliedApiDirty'))
    else ElMessage.warning(t('apiDetail.assistantAppliedStepsDirty'))
    return
  }
  const seq = ++apiStepsRefreshSeq
  const reqPid = pid || projectId.value
  if (!reqPid) return
  try {
    const { data: api } = await getApi(reqPid, apiId.value, { silent: true })
    if (apiDetailUnmounted || seq !== apiStepsRefreshSeq || detail.api_id !== apiId.value) return
    // await 期间用户可能开始编辑：二次复查，绝不覆盖草稿。
    if (hasBasicChanges()) {
      if (detail.resource_kind === 'api') ElMessage.warning(t('apiDetail.assistantAppliedApiDirty'))
      else ElMessage.warning(t('apiDetail.assistantAppliedStepsDirty'))
      return
    }
    // 整表写回（含前置/后置步骤与 api.update 元数据），随后同步干净基线与匹配方式快照。
    applyApiToForm(api as ApiItem)
    savedBasicSnapshot = JSON.stringify(form)
    prevMatchType.value = api.match_type || 'exact'
    invalidateApiDetailCache(api.id)
  } catch {
    // 拉取失败保留旧表单；下次保存的版本冲突检查会兜住
  }
}

async function refreshAfterAssistantApply(
  detail: AssistantAppliedDetail,
): Promise<void> {
  if (apiDetailUnmounted) return
  // 当前项目被 AI 删除：先置绕过标记，让 AppShell 的微任务路由跳转不被脏提示拦死。
  if (isProjectDeletedEvent(detail, projectId.value)) {
    bypassDirtyLeaveGuard = true
    return
  }
  // 当前接口被 AI 删除：清空工作台记忆并回到工作台首页（绕过脏拦截）。
  if (isApiDeletedEvent(detail, apiId.value)) {
    const pid = workbenchProject?.value?.id || projectId.value
    if (detail.project_id != null && pid && detail.project_id !== pid) return
    leaveDeletedApi('apiDetail.assistantDeletedApi')
    return
  }
  // 目录被 AI 删除可能级联删掉当前接口：探测接口是否存在，仅 404 时离开，500/网络错不误跳。
  if (detail.resource_kind === 'directory' && detail.action === 'delete') {
    const pid = workbenchProject?.value?.id || projectId.value
    if (detail.project_id != null && pid && detail.project_id !== pid) return
    if (loading.value) return
    const targetApiId = apiId.value
    if (!targetApiId || !pid) return
    try {
      await getApi(pid, targetApiId, { silent: true })
    } catch (err: any) {
      if (!apiDetailUnmounted && err?.response?.status === 404 && apiId.value === targetApiId) {
        leaveDeletedApi('apiDetail.assistantDeletedApi')
      }
    }
    return
  }
  // AI 试发请求（api.try_send）：只更新近 7 天模板命中数，不刷表单或列表。
  if (detail.resource_kind === 'request_log') {
    const pid = workbenchProject?.value?.id
    if (detail.project_id != null && pid != null && detail.project_id !== pid) return
    if (detail.api_id === apiId.value && !loading.value) void loadExampleHits()
    return
  }
  if (detail.resource_kind === 'api_steps' || (detail.resource_kind === 'api' && detail.action === 'update')) {
    await refreshApiStepsAfterAssistantApply(detail)
    return
  }
  if (detail.example_id == null) return
  const pid = workbenchProject?.value?.id
  if (detail.project_id != null && pid != null && detail.project_id !== pid) return
  if (detail.action === 'delete') {
    // AI 删除模板：支持单条与批量 id；从当前列表移除，正在看的模板被删时
    // 若有未保存草稿先提示已丢弃，再回落有效默认并清掉 URL 陈旧 ?exampleId=。
    const deleteIds = deletedResourceIds(detail)
    const idsToRemove = deleteIds.length > 0 ? deleteIds : [detail.example_id]
    const idSet = new Set(idsToRemove)
    if (!examples.value.some((e) => idSet.has(e.id))) return
    const wasCurrent = currentExampleId.value != null && idSet.has(currentExampleId.value)
    if (wasCurrent && hasStubChanges()) {
      ElMessage.warning(t('apiDetail.assistantDeletedCurrentStubDirty'))
    }
    for (const id of idsToRemove) {
      const at = examples.value.findIndex((e) => e.id === id)
      if (at >= 0) examples.value.splice(at, 1)
      invalidatePreviewCacheForExample(id)
    }
    invalidateApiDetailCache(apiId.value)
    checkedStubIds.value = checkedStubIds.value.filter((id) => !idSet.has(id))
    if (wasCurrent) currentExampleId.value = resolveEffectiveDefaultId(examples.value)
    const qStub = requestedExampleId()
    if (qStub != null && idSet.has(qStub)) {
      const nextQuery = { ...route.query }
      delete nextQuery.exampleId
      router.replace({ query: nextQuery }).catch(() => {})
    }
    return
  }
  if (!examples.value.some((e) => e.id === detail.example_id)) {
    // 列表里没有这条：create 追加；update 兜住「create 的 GET 还没落地」
    // 的竞态（同样按 api_id 限定当前接口）。delete 已在上面单独处理。
    await addMissingExample(detail)
    return
  }
  // 序号必须在**脏检查**提前返回之前自增：否则本次因「有草稿」提前返回时，
  // 前一次仍在途的刷新不会被作废，回来后会把用户草稿覆盖掉。
  const seq = beginAssistantRefresh(detail.example_id)
  const isCurrent = currentExampleId.value === detail.example_id
  // 脏检查必须限定「正在编辑的那条模板」：编着模板 A 时 AI 改了模板 B，不能误报并跳过 B。
  if (isCurrent && editorRef.value?.hasUnsavedChanges?.()) {
    ElMessage.warning(t('apiDetail.assistantAppliedDirty'))
    return
  }
  try {
    // 先取版本、后取内容：两次请求之间若发生并发写，得到「旧版本 + 新内容」，
    // 保存会 409（安全）；反过来「新版本 + 旧内容」会以新 If-Match 静默覆盖。
    // undefined = 取版本失败 → 不落版本，保留编辑器旧值（宁可 409）。
    const version = isCurrent
      ? await editorRef.value?.fetchLatestVersion?.()
      : undefined
    if (assistantRefreshSeq.get(detail.example_id) !== seq) return
    const reqPid = pid || projectId.value
    if (!reqPid) return
    const { data } = await getExample(reqPid, apiId.value, detail.example_id)
    // await 期间可能：① 又来了一次应用（seq 过期）；② 用户切到并开始编辑该模板
    // （草稿会被下面的 splice 重置丢掉）；③ 切走了示例（版本不能串号）；④ 页面已卸载。
    if (apiDetailUnmounted) return
    if (assistantRefreshSeq.get(detail.example_id) !== seq) return
    if (currentExampleId.value === detail.example_id && editorRef.value?.hasUnsavedChanges?.()) {
      ElMessage.warning(t('apiDetail.assistantAppliedDirty'))
      return
    }
    // 后端更新若把本模板设为默认，本地列表也须同步清掉其它默认标记（避免双默认标签）。
    if (data.is_default) clearOtherDefaults(examples.value, data.id)
    // await 期间列表可能变了：按 id 重新定位，不按旧下标写回
    const at = examples.value.findIndex((e) => e.id === detail.example_id)
    if (at >= 0) examples.value.splice(at, 1, data)
    invalidateApiDetailCache(apiId.value)
    invalidatePreviewCacheForExample(detail.example_id)
    // id 不变 → ExampleEditor 的 id watcher 不会重跑；内容与版本都取到后才
    // 显式落版本，否则下一次保存拿旧 If-Match 必 409。
    if (
      isCurrent &&
      currentExampleId.value === detail.example_id &&
      version !== undefined
    ) {
      editorRef.value?.setLatestVersion?.(version ?? null)
    }
  } catch {
    // 刷新失败不打断当前编辑：下次切换 / 保存时的版本冲突检查会兜住
  }
}
const stopAssistantApplied = onAssistantApplied((detail) => {
  void refreshAfterAssistantApply(detail)
})
onBeforeUnmount(stopAssistantApplied)

/**
 * 日志跳转用：从 ?exampleId= 解析目标模板 id。
 * 非数字（缺省/乱串）返回 null——调用方按默认模板处理，不弹警告。
 */
function requestedExampleId(): string | null {
  const raw = route.query.exampleId
  const s = Array.isArray(raw) ? raw[0] : raw
  if (typeof s !== 'string') return null
  const trimmed = s.trim()
  return trimmed ? trimmed : null
}

/** ?exampleId= 变化（同接口内跳转另一模板）：脏检查后切换；目标不存在则警告并保持当前 */
watch(
  () => route.query.exampleId,
  async (v) => {
    // 跨接口跳转时 examples 还是旧接口的 —— 由 load() 在加载完后按 ?exampleId= 选中
    if (!apiId.value || examplesForApiId.value !== apiId.value) return
    if (examples.value.length === 0) return
    const raw = Array.isArray(v) ? v[0] : v
    const n = typeof raw === 'string' ? raw.trim() : ''
    if (!n) return
    if (n === currentExampleId.value) return
    if (!examples.value.some((e) => e.id === n)) {
      ElMessage.warning(t('apiDetail.stubGone', { n: shortId(n) }))
      return
    }
    if ((await confirmDiscardIfDirty()) === false) {
      // 用户选继续编辑：把 URL  query 拧回当前模板，避免地址与选中不一致
      router.replace({ query: { ...route.query, exampleId: String(currentExampleId.value ?? '') } }).catch(() => {})
      return
    }
    currentExampleId.value = n
  },
)

async function onCopyId(id: string) {
  if (!id) return
  try {
    await copyToClipboard(id)
    ElMessage.success(t('common.copy.idCopied', { id }))
  } catch {
    ElMessage.error(t('common.copy.failed'))
  }
}

/**
 * 切换 example 前的拦截：
 * 当前编辑器有未保存修改时，先弹个确认；用户选"放弃"才真的切。
 * 不能放在 watch 里做拦截——因为 currentExampleId 是 v-model 模式的本地状态，
 * 在 setter 阶段拦截需要 setter 函数，复杂；这里把 li 的 click handler
 * 改成显式调用，简单直接。
 */
async function onSwitchExample(id: string) {
  if (isApiSyncPending.value) return
  if (id === currentExampleId.value) return
  if (await confirmDiscardIfDirty() === false) return
  currentExampleId.value = id
  // 手动切换后把 ?exampleId= 同步进 URL：刷新/分享可复现当前模板；replace 不污染历史
  if (String(route.query.exampleId ?? '') !== String(id)) {
    router.replace({ query: { ...route.query, exampleId: String(id) } }).catch(() => {})
  }
}

/**
 * 公用未保存确认：当前编辑器有未改保存时弹确认弹窗。
 * 返回 true 表示"可以继续/丢弃"，false 表示"用户取消、保持原状"。
 * 抽公共方法是为了让 切 Stub / 切 API / 离开本路由 三处复用同一文案
 * 和按钮顺序，体验一致。
 */
async function confirmDiscardIfDirty(): Promise<boolean> {
  if (!loadStoredToken()) return true
  if (!hasBasicChanges() && !hasStubChanges()) return true
  try {
    await ElMessageBox.confirm(
      t('apiDetail.discardConfirm'),
      t('apiDetail.discardTitle'),
      {
        type: 'warning',
        confirmButtonText: t('apiDetail.leaveConfirm'),
        cancelButtonText: t('apiDetail.keepEditing'),
      },
    )
    return true
  } catch {
    return false
  }
}

/** 当当前接口或项目被 AI 删除时由 leaveDeletedApi / project.delete 置位，绕过未保存离开确认。 */
let bypassDirtyLeaveGuard = false

/**
 * 路由更新拦截：在 /projects/X/workbench/apis/1 ↔ /apis/2 之间切换属于
 * 路由 update（同一个组件实例复用）。在 props.apiId 真正变化之前问一下，
 * 用户选「继续编辑」则中断本次导航。
 */
onBeforeRouteUpdate(async (to, from, next) => {
  if (to.params.apiId === from.params.apiId) {
    next()
    return
  }
  if (bypassDirtyLeaveGuard) {
    bypassDirtyLeaveGuard = false
    next(true)
    return
  }
  const ok = await confirmDiscardIfDirty()
  next(ok)
})

/**
 * 路由离开拦截：跳到日志、回到项目列表、退出登录等情况触发。
 * 关闭/刷新页面由 ExampleEditor 内部的 beforeunload 监听负责，
 * 那是浏览器原生弹窗，不能定制文案但能拦住整页关闭。
 */
onBeforeRouteLeave(async (_to, _from, next) => {
  if (!loadStoredToken()) {
    next(true)
    return
  }
  if (bypassDirtyLeaveGuard) {
    bypassDirtyLeaveGuard = false
    next(true)
    return
  }
  const ok = await confirmDiscardIfDirty()
  next(ok)
})

/**
 * 切离 template/regex 时，Path 条件提不出参数成死条件。
 * 有残留则二次确认，确认后立即清除落库（结构性变更不等保存按钮）。
 */
const prevMatchType = ref<string>('exact')
async function onMatchTypeChange(v: string) {
  if (!canEdit.value || isApiSyncPending.value) { form.match_type = prevMatchType.value as any; return }
  // 切到 contains/regex 先看覆盖面（同 method 接口都可能被吞流量）
  if (v === 'contains' || v === 'regex') {
    try {
      const { data: shadowed, truncated } = await shadowPreview(
        form.project_id || projectId.value, form.method || 'GET', apiId.value,
        form.path || '', v,
      )
      // 截断时不能把 length 当总数：服务端扫描有墙钟预算，
      // 返回的只是"已扫描部分"，必须显式告诉用户自己再核一遍。
      if (shadowed.length > 0 || truncated) {
        const list = shadowed.slice(0, 8)
          .map((a) => `${a.method} ${a.path}${a.name ? `（${a.name}）` : ''}`)
          .join('\n')
        // 截断有两种来源（扫描时间预算 / 结果条数上限），文案统一说"已达上限"
        // 而不是"时间上限"；ElMessageBox 默认纯文本，不能用 Markdown 的 **。
        const more = truncated
          ? t('apiDetail.shadowTruncated', { n: shadowed.length })
          : (shadowed.length > 8 ? t('apiDetail.shadowMore', { n: shadowed.length }) : '')
        await ElMessageBox.confirm(
          t('apiDetail.shadowConfirm', { list, more }),
          t('apiDetail.shadowTitle'),
          { type: 'warning', confirmButtonText: t('apiDetail.switchConfirm'), cancelButtonText: t('common.action.cancel') },
        )
      }
    } catch {
      // 取消或网络失败一律回滚下拉框，安全优先
      form.match_type = prevMatchType.value as any
      return
    }
  }
  if (v === 'template' || v === 'regex') {
    prevMatchType.value = v
    return
  }
  const affected = examples.value.filter(
    (e) => e.match_path_params && Object.keys(e.match_path_params).length > 0,
  )
  if (affected.length === 0) {
    prevMatchType.value = v
    return
  }
  try {
    await ElMessageBox.confirm(
      t('apiDetail.clearDeadConfirm', { n: affected.length }),
      t('apiDetail.clearDeadTitle'),
      { type: 'warning', confirmButtonText: t('apiDetail.clearAndContinue'), cancelButtonText: t('common.action.cancel') },
    )
  } catch {
    form.match_type = prevMatchType.value as any
    return
  }
  try {
    for (const ex of affected) {
      const { data: updated } = await updateExample(form.project_id || projectId.value, apiId.value, ex.id, { match_path_params: null })
      const idx = examples.value.findIndex((e) => e.id === ex.id)
      if (idx >= 0) examples.value[idx] = updated
      invalidatePreviewCacheForExample(ex.id)
    }
    invalidateApiDetailCache(apiId.value)
    prevMatchType.value = v
    ElMessage.success(t('apiDetail.clearedDead', { n: affected.length }))
  } catch {
    form.match_type = prevMatchType.value as any
  }
}

async function onSaveAll() {
  if (!canEdit.value || isApiSyncPending.value) return
  // 名称必填，空名称禁存（否则目录树与日志无法辨识）
  if (!(form.name || '').trim()) {
    ElMessage.warning(t('apiDetail.nameRequired'))
    return
  }
  // 按需对比一次，决定本次保存什么；都没改就直接提示返回，避免空 PUT
  const needBasic = hasBasicChanges()
  const needStub = hasStubChanges()
  if (!needBasic && !needStub) {
    ElMessage.info(t('apiDetail.noChanges'))
    return
  }
  saving.value = true
  try {
    let savedBasic = false
    // 保存 API 基本信息（如果有修改）：发请求前冻结快照，避免在途继续编辑被吞掉
    if (needBasic) {
      const trimmedPath = (form.path ?? '').trim()
      const mt = form.match_type || 'exact'
      if (
        trimmedPath &&
        form.protocol !== 'grpc' &&
        (mt === 'exact' || mt === 'template') &&
        !trimmedPath.startsWith('/')
      ) {
        form.path = `/${trimmedPath}`
      } else if (form.path !== trimmedPath) {
        form.path = trimmedPath
      }
      const submittedBasicSnapshot = JSON.stringify(form)
      const { data: savedApi } = await updateApi(form.project_id || projectId.value, apiId.value, form)
      if (savedApi?.path && JSON.stringify(form) === submittedBasicSnapshot) {
        form.path = savedApi.path
        savedBasicSnapshot = JSON.stringify(form)
      } else {
        savedBasicSnapshot = submittedBasicSnapshot
      }
      invalidateApiDetailCache(apiId.value)
      invalidatePreviewCacheForApi(apiId.value)
      savedBasic = true
      // 名称/路径变了要同步左侧目录树显示
      emit('api-basic-saved')
    }
    // 保存当前 Stub（如果有修改）—— onSave 内部会弹带模板名的提示，直接返回
    if (needStub && editorRef.value?.onSave) {
      await editorRef.value.onSave()
      if (savedBasic) ElMessage.success(t('apiDetail.basicSaved'))
      return
    }
    // 仅保存了基本信息时才弹提示
    if (savedBasic) {
      ElMessage.success(t('apiDetail.basicSaved'))
    }
  } catch (e: any) {
    // updateApi / updateExample 失败时 axios 拦截器已弹错误 toast，这里静默
  } finally {
    saving.value = false
  }
}

/**
 * 新建三选一（空 JSON / 列表分页 / 错误体）。
 * 正文是**仿后端响应体**的示例数据（不是界面文案），但示例值跟界面语言走
 * 英文界面新建 Error body 却拿到「参数错误」是个假 bug 信号
 * 。两个语言的常量都维护在 utils/stubTemplates.ts，
 * 守卫直接 import 真跑，不在 .vue 里堆三元表达式。
 */
async function onCreateExample(kind: string = 'blank') {
  if (!canEdit.value || isApiSyncPending.value) return
  if ((await confirmDiscardIfDirty()) === false) return
  const templates = stubTemplates(locale.value === 'en')
  const tpl = templates[kind as StubTemplateKind] || templates.blank
  const payload: Partial<ApiExample> = {
    name: t('apiDetail.stubName', { n: examples.value.length + 1 }),
    status_code: currentProtocol.value === 'websocket' ? 101 : tpl.status_code,
    is_default: examples.value.length === 0,
    response_body: currentProtocol.value === 'graphql' && kind === 'blank'
      ? JSON.stringify({ data: {}, errors: [] }, null, 2)
      : tpl.body,
    response_headers: currentProtocol.value === 'sse' || currentProtocol.value === 'websocket'
      ? {}
      : { 'Content-Type': 'application/json' },
  }
  if (currentProtocol.value === 'sse') {
    payload.sse_events = [{ event: 'message', id: null, delay_ms: 0, data: '{"ok":true}' }]
  }
  const { data } = await createExample(form.project_id || projectId.value, apiId.value, payload)
  examples.value.push(data)
  invalidateApiDetailCache(apiId.value)
  currentExampleId.value = data.id
}

function onExampleSaved(updated: ApiExample) {
  const ownerApiId = updated.api_id || apiId.value
  invalidateApiDetailCache(ownerApiId)
  invalidatePreviewCacheForExample(updated.id)
  if (updated.api_id !== apiId.value || examplesForApiId.value !== apiId.value) return
  // 切换默认时原地更新其它 example 的 is_default，不调用 load() 冲掉顶层接口未保存编辑。
  const exists = examples.value.some((e) => e.id === updated.id)
  if (exists) {
    examples.value = examples.value.map((e) =>
      e.id === updated.id
        ? updated
        : updated.is_default
          ? { ...e, is_default: false }
          : e,
    )
  } else {
    examples.value = [
      ...examples.value.map((e) => (updated.is_default ? { ...e, is_default: false } : e)),
      updated,
    ]
  }
}

/**
 * 在列表项上点"设为默认"。
 *
 * 这里不复用 load()：因为整列表重拉会导致用户在编辑器里的草稿状态、
 * 折叠态、滚动位置全部丢失。所以只在本地数组里把所有 is_default 翻成
 * false，再把目标那条置为 true。后端的"同 API 唯一默认"约束已经
 * 在 PUT /examples 内部维护好，前端只是把视图同步过去。
 */
async function onSetDefault(ex: ApiExample) {
  if (isApiSyncPending.value || isEffectiveDefault(ex)) return
  settingDefaultId.value = ex.id
  try {
    const { data } = await updateExample(form.project_id || projectId.value, apiId.value, ex.id, { is_default: true })
    examples.value = examples.value.map((e) =>
      e.id === ex.id ? data : { ...e, is_default: false },
    )
    invalidateApiDetailCache(apiId.value)
    ElMessage.success(t('apiDetail.defaultSet', { name: ex.name }))
  } finally {
    settingDefaultId.value = null
  }
}

/**
 * 克隆一个 example。
 *
 * 后端会自动选不冲突的 name（追加「（副本）」/「（副本）-2」/...），
 * 并把 is_default 强制为 false。
 * 这里不重拉整个列表，原因和 onSetDefault 一样：保持编辑器草稿、
 * 折叠态等本地视图不被破坏，只在数组末尾 push 新条目并切到它，
 * 方便用户在它的基础上继续微调。
 */
async function onCloneExample(ex: ApiExample) {
  if (isApiSyncPending.value) return
  if ((await confirmDiscardIfDirty()) === false) return
  cloningExampleId.value = ex.id
  try {
    const { data } = await cloneExample(form.project_id || projectId.value, apiId.value, ex.id)
    examples.value.push(data)
    invalidateApiDetailCache(apiId.value)
    currentExampleId.value = data.id
    // 克隆体继承全部条件但非默认，易"改名即以为生效"。
    // 有条件时明确提示并引导去试一试验证。
    const hasConds = [data.match_headers, data.match_query, data.match_body, data.match_path_params]
      .some((c) => c && Object.keys(c).length > 0)
    if (hasConds && !data.is_default) {
      try {
        await ElMessageBox.confirm(
          t('apiDetail.cloneHasConds', { name: data.name }),
          t('apiDetail.cloneTitle'),
          { type: 'info', confirmButtonText: t('apiDetail.goTry'), cancelButtonText: t('apiDetail.gotIt') },
        )
        editorRef.value?.openTry?.()
      } catch { /* 用户选知道了 */ }
    } else {
      ElMessage.success(t('apiDetail.cloned', { name: data.name }))
    }
  } finally {
    cloningExampleId.value = null
  }
}

function onExampleDeleted(id: string) {
  invalidateApiDetailCache(apiId.value)
  invalidatePreviewCacheForExample(id)
  examples.value = examples.value.filter((e) => e.id !== id)
  if (currentExampleId.value === id) {
    currentExampleId.value = effectiveDefaultId.value
  }
}

async function onDeleteExample(id: string) {
  if (isApiSyncPending.value) return
  await deleteExample(form.project_id || projectId.value, apiId.value, id)
  // 删错指引
  ElNotification.success({
    title: t('apiDetail.deletedNotifyTitle'),
    message: t('apiDetail.deletedNotifyMsg'),
    duration: 6000,
  })
  onExampleDeleted(id)
}

// ----------- Stub 右键菜单 -----------
const stubCtxMenu = ref<{ visible: boolean; x: number; y: number; stub: ApiExample | null }>({
  visible: false, x: 0, y: 0, stub: null,
})
const stubListCtxMenu = ref<{ visible: boolean; x: number; y: number }>({
  visible: false, x: 0, y: 0,
})

const stubCtxMenuEl = ref<HTMLElement | null>(null)
const stubListCtxMenuEl = ref<HTMLElement | null>(null)
const { open: openStubCtxMenu, close: closeStubCtxMenu } = useCtxMenu(stubCtxMenu, stubCtxMenuEl)
const { open: openStubListCtxMenu, close: closeStubListCtxMenu } = useCtxMenu(
  stubListCtxMenu,
  stubListCtxMenuEl,
)

function onStubContextMenu(event: MouseEvent, ex: ApiExample) {
  event.preventDefault()
  event.stopPropagation()
  closeStubListCtxMenu()
  stubCtxMenu.value.stub = ex
  // capture 阶段监听关闭，见 @/utils/ctxMenu
  openStubCtxMenu(event.clientX, event.clientY)
}

function onStubListContextMenu(event: MouseEvent) {
  event.preventDefault()
  closeStubCtxMenu()
  // capture 阶段监听关闭，同上
  openStubListCtxMenu(event.clientX, event.clientY)
}

async function menuCreateStub() {
  if (!canEdit.value) return
  closeStubCtxMenu()
  await onCreateExample()
}

async function menuCreateStubFromList() {
  if (!canEdit.value) return
  closeStubListCtxMenu()
  await onCreateExample()
}

async function menuCloneStub() {
  if (!canEdit.value) return
  const ex = stubCtxMenu.value.stub
  closeStubCtxMenu()
  if (!ex) return
  await onCloneExample(ex)
}

async function menuSetDefaultStub() {
  if (!canEdit.value) return
  const ex = stubCtxMenu.value.stub
  closeStubCtxMenu()
  if (!ex || isEffectiveDefault(ex)) return
  await onSetDefault(ex)
}

async function menuDeleteStub() {
  if (!canEdit.value) return
  const ex = stubCtxMenu.value.stub
  closeStubCtxMenu()
  if (!ex) return
  try {
    const isDefaultStub = isEffectiveDefault(ex)
    const isOnlyTemplate = examples.value.length <= 1
    await ElMessageBox.confirm(
      t('apiDetail.deleteConfirm', {
        name: ex.name,
        detail: isDefaultStub
          ? t(isOnlyTemplate
            ? 'apiDetail.deleteDetailOnlyTemplate'
            : 'apiDetail.deleteDetailDefault')
          : '',
      }),
      t('apiDetail.deleteTitle'),
      { type: 'warning' },
    )
    await onDeleteExample(ex.id)
  } catch {
    // 用户取消
  }
}

// ----------- Stub 拖拽排序 -----------
const dragFromIdx = ref<number | null>(null)
const dragOverId = ref<string | null>(null)

function onDragStart(event: DragEvent, idx: number) {
  dragFromIdx.value = idx
  event.dataTransfer!.effectAllowed = 'move'
  event.dataTransfer!.setData('text/plain', String(idx))
}

function onDragOver(event: DragEvent, idx: number) {
  if (dragFromIdx.value === null || dragFromIdx.value === idx) {
    dragOverId.value = null
    return
  }
  dragOverId.value = examples.value[idx].id
}

function onDragLeave() {
  dragOverId.value = null
}

async function onDrop(event: DragEvent, toIdx: number) {
  if (!canEdit.value || isApiSyncPending.value) return
  const fromIdx = dragFromIdx.value
  dragOverId.value = null
  if (fromIdx === null || fromIdx === toIdx) return

  const list = [...examples.value]
  const [moved] = list.splice(fromIdx, 1)
  list.splice(toIdx, 0, moved)
  examples.value = list

  // 写入后端
  const items = list.map((ex, i) => ({ id: ex.id, sort_order: i }))
  try {
    await reorderExamples(form.project_id || projectId.value, apiId.value, items)
    invalidateApiDetailCache(apiId.value)
    ElMessage.success(t('apiDetail.sorted'))
  } catch {
    await load()
  }
}

function onDragEnd() {
  dragFromIdx.value = null
  dragOverId.value = null
}

// ⚠️ 必须放在 <script setup> 最末尾：load() 在 await 前同步读写 assistantRefreshSeq /
// prevMatchType / closeStubCtxMenu / closeStubListCtxMenu / dragFromIdx / dragOverId，
// 若在它们声明之前执行 immediate watch，首次挂载/刷新页面会触发 TDZ ReferenceError。
watch(apiId, load, { immediate: true })
</script>

<style scoped>
.api-detail {
  flex: 1;
  display: flex;
  flex-direction: column;
  min-height: 0;
}

/* ===== 顶部信息栏 ===== */
.ad-header {
  border-bottom: 1px solid var(--mp-color-border);
  padding: 8px 12px;
  background: var(--mp-color-bg-card);
}
.ad-header-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
}
.ad-header-row-primary {
  /* 接口定义本身：方法 + 路径 + tag */
}
.ad-header-row-secondary {
  margin-top: 8px;
  padding-top: 8px;
  border-top: 1px dashed var(--mp-color-border-light, #ebeef5);
}
.ad-url-group {
  display: flex;
  align-items: center;
  gap: 6px;
  flex: 1 1 auto;
  min-width: 0;          /* 让内部 ellipsis 真的生效 */
}
.ad-prio-label {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  white-space: nowrap;   /* 防止「优」「先」「级」被压成竖排 */
  margin-right: 2px;
}
.ad-prio-input { width: 96px; flex: 0 0 auto; }
/* 与 .path-input 同一条道理：el-select 原先 style="width:150px" 写死，
   而 .ad-meta-grid 的列宽由视口决定（宽屏 1fr 实测只有 140px），
   150px 的控件会向右溢出 26px、压住「优先级」那一格。
   改成吃满列宽 + max-width 保住宽屏下的观感宽度。 */
.match-type-select { width: 100%; max-width: 150px; min-width: 0; }
.ad-prio-hint {
  font-size: 11px;
  color: var(--mp-color-text-secondary);
  white-space: nowrap;
  cursor: help;
}
.ad-method-path {
  display: flex;
  align-items: center;
  gap: 6px;
}
.ad-api-id {
  font-size: 11px;
  color: var(--mp-color-text-secondary);
  background: var(--mp-color-bg-soft);
  border: 1px solid transparent;
  border-radius: 4px;
  padding: 2px 6px;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-weight: 500;
  font-variant-numeric: tabular-nums;
  flex-shrink: 0;
  white-space: nowrap;
  cursor: pointer;
  transition: color 0.15s ease, background 0.15s ease;
}
.ad-api-id:hover {
  color: var(--mp-color-primary);
  background: var(--mp-color-primary-soft);
}
.protocol-select { width: 118px; flex: 0 0 auto; }
.method-select { width: 88px; }
/*
 * 方案 A：路径与名称各占一行，宽度都由 flex 分配。
 * 旧版两者同排时 path 限 300px、name 限 220px，是对 grid 列宽的妥协；
 * 现在 path 在 .ad-addr-row 里吃满整行，name 在标题行里吃满整行。
 */
.path-input { width: 100%; max-width: none; min-width: 0; }
.name-input { width: 100%; max-width: none; min-width: 0; }
.ad-header-row-desc { margin-top: 8px; }
.ad-header-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: nowrap;            /* 第二行的右侧控件块尽量保持一行 */
  flex: 0 0 auto;
}
.mock-url-text {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  background: var(--mp-color-bg-soft);
  padding: 3px 8px;
  border-radius: 4px;
  flex: 1 1 auto;
  min-width: 0;
  cursor: pointer;
  transition: background 0.15s ease;
}
.mock-url-text:hover {
  background: var(--mp-color-primary-soft);
}
.mock-url-value {
  flex: 1 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.mock-url-regex-tip {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 18px;
  height: 18px;
  padding: 0;
  border: 0;
  border-radius: 50%;
  background: transparent;
  color: var(--el-color-primary, #409eff);
  font-size: 14px;
  line-height: 1;
  cursor: help;
  transition: background-color 0.15s ease, color 0.15s ease;
}
.mock-url-regex-tip:hover {
  background: var(--mp-color-primary-soft);
  color: var(--el-color-primary);
}
.mock-url-regex-tip:focus-visible {
  outline: 2px solid var(--el-color-primary);
  outline-offset: 1px;
}
.mock-url-regex-tip :deep(.el-icon) { font-size: 14px; }
.mock-url-copy-icon {
  flex: 0 0 auto;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
.mock-url-text:hover .mock-url-copy-icon {
  color: var(--mp-color-primary, #409eff);
}

/* ===== 页头 v2 ===== */
.ad-header--v2 { padding: 12px 16px; }
/* 标题行只放身份：名称吃掉整行剩余宽度，#ID 与保存靠右。
   名称是 16px 无边框输入（静态看起来像标题，hover/聚焦才显出可编辑）。
   层级由字号承担，不用 600/700 字重：深色下加粗会亮过 Save 主按钮。 */
.ad-title-row {
  display: flex;
  align-items: center;
  gap: 10px;
}
.ad-name-wrap { display: flex; flex: 1 1 auto; min-width: 0; }
.ad-name-wrap .el-input { flex: 1; min-width: 0; }
/*
 * ⚠️ 必须 !important：theme.css 的 .el-input__wrapper 有
 * `box-shadow: ... !important` 的全站边框，不加这一层压不住，
 * 名称会退回普通输入框外观。
 */
.name-input :deep(.el-input__wrapper) {
  box-shadow: none !important;
  background: transparent;
  padding: 2px 8px;
}
.name-input:not(.is-disabled) :deep(.el-input__wrapper:hover:not(.is-focus)) {
  /* 用 border-strong 而不是 border：深色下 border(#2e3036) 与页头底色
     #1d1e22 只有 1.26:1，hover 几乎不可见。
     ⚠️ is-disabled 挂在根元素 .el-input 上，wrapper 上只有 is-focus
     （EP 2.14.2，终审实测只读项目里 wrapper:hover:not(.is-disabled)
     仍命中）——排除必须写在根级。is-focus 也要排除：hover 选择器比
     .is-focus 多一个伪类，不排除会把聚焦态压回 hover 样式（实测）。 */
  box-shadow: 0 0 0 1px var(--mp-color-border-strong) inset !important;
  background: var(--mp-color-bg-soft);
}
.name-input :deep(.el-input__wrapper.is-focus) {
  box-shadow: 0 0 0 1px var(--mp-color-primary) inset !important;
  background: var(--mp-color-bg-card);
}
.name-input :deep(.el-input__inner) {
  height: 28px;
  font-size: 16px;
  font-weight: 500;
}
.name-input :deep(.el-input__count) { font-size: 11px; }
/* 地址行：方法 + 路径。path 吃满，不再限 300px。
   路径用等宽字体区分，不再加粗（700 在深色下过亮，压过名称）。 */
.ad-addr-row {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 6px;
}
.ad-addr-row .method-select { flex: 0 0 auto; }
.ad-addr-row .path-input { flex: 1 1 auto; }
.path-input--mono :deep(.el-input__inner) {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-weight: 500;
}
.ad-save-zone { display: flex; align-items: center; gap: 8px; flex: 0 0 auto; }
.ad-desc-row { margin-top: 8px; }
/* 同 .name-input：主题的全局边框是 !important，这里不跟着加就压不住。 */
.ad-desc-input :deep(.el-input__wrapper) { box-shadow: none !important; background: transparent; }
.ad-desc-input:not(.is-disabled) :deep(.el-input__wrapper:hover:not(.is-focus)) { box-shadow: 0 0 0 1px var(--mp-color-border-strong) inset !important; background: var(--mp-color-bg-soft); }
.ad-desc-input :deep(.el-input__wrapper.is-focus) { box-shadow: 0 0 0 1px var(--el-color-primary) inset !important; background: var(--mp-color-bg-card); }
.ad-meta-grid { display: grid; grid-template-columns: 1.5fr 1fr 1fr; gap: 0; margin-top: 10px; border-top: 1px solid var(--mp-color-border-light); border-bottom: 1px solid var(--mp-color-border-light); padding: 8px 0; }
.ad-meta-cell { padding: 0 16px; min-width: 0; }
.ad-meta-cell:first-child { padding-left: 0; }
.ad-meta-cell + .ad-meta-cell { border-left: 1px solid var(--mp-color-border-light); }
.ad-field-label { font-size: 10px; letter-spacing: .1em; text-transform: uppercase; color: var(--mp-color-text-secondary); margin-bottom: 4px; display: flex; align-items: center; gap: 6px; }
.ad-help-q { width: 15px; height: 15px; border-radius: 50%; background: var(--mp-color-bg-soft); color: var(--mp-color-text-secondary); font-size: 11px; display: inline-flex; align-items: center; justify-content: center; cursor: help; }
.ad-url-box { display: flex; align-items: center; gap: 6px; }
.ad-url-box .mock-url-text { flex: 1 1 auto; }
/* 窄屏**不要**把三格齐平塌成三行。
   「Mock 调用」确实需要满宽（URL 长），但「路由匹配」(150px) 与「优先级」(96px)
   是固定宽控件 —— 齐平塌成整行会在右侧各空出约 460px，还白占两行高度：
   实测 800px 视口下这块 194px，内容只需约 85px。
   改成「URL 独占一行 + 两个窄控件并排一行」，行高省回约 110px。 */
@media (max-width: 900px) {
  /* 三列：前两列 max-content 贴着「路由匹配」「优先级」这两个固定宽控件并排，
     第三列 minmax(0,1fr) 只负责吃掉余量。**不能只写两列**——那样
     「Mock 调用」的 grid-column:1/-1 只跨到两列之和，URL 反而比原来更挤。 */
  .ad-meta-grid { grid-template-columns: max-content max-content minmax(0, 1fr); column-gap: 16px; }
  .ad-meta-cell { padding: 0; }
  .ad-meta-cell:first-child { grid-column: 1 / -1; }
  /* 两格并排，竖分隔线会紧贴控件故去掉；上边框与行间距沿用基础规则，
     两格同在第二行，保留反而左右一致 */
  .ad-meta-cell + .ad-meta-cell { border-left: 0; }
}

/* ===== 主体 ===== */
.ad-body {
  /*
   * 两栏第一条横线的共用高度（含 1px 底边线，border-box 口径）：
   * 左栏是 .sl-head（响应模板标题栏），右栏是 .ee-meta（名称/状态码行）。
   * 用户评审：左侧底边 264、右侧 258.8，差 5px 肉眼可见。
   * 高度只能在共同祖先上定一次 —— 任一栏单独写死都会再次漂移。
   */
  --ad-top-row-h: 43px;
  flex: 1;
  display: flex;
  min-height: 0;
  position: relative;
}

/* ===== 左侧 Stub 列表（嵌入式收起，收拢走过渡，编辑器跟着挤压） ===== */
.stub-list {
  flex: 0 0 248px;
  max-width: 400px;
  border-right: 1px solid var(--mp-color-border-light);
  display: flex;
  flex-direction: column;
  /*
   * 与右侧编辑器同材质（bg-card）：列表栏和编辑区合起来是**一张**卡，
   * 中间只留这条 1px 分隔线。
   */
  background: var(--mp-color-bg-card);
  overflow: hidden;
  transform: none;
  transition:
    max-width 200ms var(--mp-ease-drawer, cubic-bezier(0.32, 0.72, 0, 1)),
    opacity 150ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    transform 200ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    visibility 0s 200ms;
}
/* 浮层模式（容器 < 1120，含打开 AI 助手）：模板列表浮在编辑器上，
   不再挤压编辑区。必须排在 .stub-list--collapsed 之前——两者同时存在时
   以收起态（max-width:0）为准。 */
.stub-list--overlay {
  position: absolute;
  top: 0;
  bottom: 0;
  left: 0;
  z-index: 34;
  width: 280px;
  max-width: 280px;
  border-radius: 0 var(--mp-radius-md) var(--mp-radius-md) 0;
  box-shadow: 8px 0 24px rgba(15, 23, 42, 0.16);
}
/* 未固定 = 悬停预览：浮层盖在编辑器上，编辑器位置固定不变。
   必须排在 .stub-list--collapsed 之前 —— 两者同时存在时以收起态
   （max-width: 0）为准。 */
.stub-list--floating {
  position: absolute;
  top: 0;
  bottom: 0;
  left: 0;
  z-index: 34;
  width: 280px;
  max-width: 280px;
  border-radius: 0 var(--mp-radius-md) var(--mp-radius-md) 0;
  box-shadow: 8px 0 24px rgba(15, 23, 42, 0.16);
}
.stub-list:not(.stub-list--collapsed) {
  transition:
    max-width 240ms var(--mp-ease-drawer, cubic-bezier(0.32, 0.72, 0, 1)),
    opacity 200ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    transform 240ms var(--mp-ease-drawer, cubic-bezier(0.32, 0.72, 0, 1)),
    visibility 0s 0s;
}
.stub-list--collapsed {
  max-width: 0;
  opacity: 0;
  transform: translateX(-10px);
  border-right-width: 0;
  visibility: hidden;
  pointer-events: none;
}
@media (prefers-reduced-motion: reduce) {
  .stub-list,
  .stub-list:not(.stub-list--collapsed) {
    transform: none !important;
    transition: opacity 120ms ease !important;
  }
}
/* 高度与右栏 .ee-meta（名称/状态码行）共用 --ad-top-row-h：两栏第一条横线
   必须落在同一 y。box-sizing 必须显式写 —— 本仓库没有全局 border-box，
   content-box 下 min-height 不含 1px 底边线，两侧会各算各的（差 5px 的根因）。 */
.sl-head {
  box-sizing: border-box;
  display: flex;
  align-items: center;
  justify-content: space-between;
  min-height: var(--ad-top-row-h, 43px);
  padding: 0 12px;
  border-bottom: 1px solid var(--mp-color-border-light);
}
.sl-title {
  font-weight: 600;
  font-size: 12px;
  color: var(--mp-color-text-primary);
}
.sl-head-actions {
  display: flex;
  align-items: center;
  gap: 2px;
}
/*
 * 卡片密度（序号/条件摘要/命中数）
 *
 * 用户截图：模板列表没有背景块，看不出它是一个列表；条目超过
 * 一屏时整页一起滚，列表自己没有滚动条。当时把它做成了一块**内嵌底板**
 * （bg-card + 圆角 + 1px 描边 + 8px margin）。
 *
 * 用户评审第二次：「响应模板还是单独的」「右侧还是高于中间」。
 * 底板的代价是两条：①与编辑器之间多出 8px 灰缝 + 一道独立边框，读作
 * 两张卡而不是一张；②底板底边因为 8px margin + 1px 描边，比左、右两栏
 * 早 9px 收口。所以底板取消，列表直接铺在 .stub-list 的 bg-card 上：
 * 与编辑器同底色，唯一分界是 .stub-list 的 1px 右边框；
 * 底边铺到 .wb-main 的 8px 圆角处，与左右两栏同高收口；
 * 条目仍靠 hover / 选中态（bg-soft + 左侧 2px 条）读出可点；
 * scrollbar-gutter: stable —— 始终预留滚动条位置，条目增减时列表
 * 不左右跳；配合下面的自定义滚动条，超出时滚动条常驻可见；
 * 滚动仍由 .sl-items 自己承担（flex:1 + min-height:0 链已在 .ad-body 上）。
 */
.sl-items {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  scrollbar-gutter: stable;
  margin: 0;
  padding: 6px 8px;
  background: transparent;
  border-radius: 0;
  box-shadow: none;
}
/* 滚动条用项目占位色，不用全局为白底设计的 #cbd5e1（深色面上是一条白杠）。 */
.sl-items::-webkit-scrollbar { width: 8px; }
.sl-items::-webkit-scrollbar-track { background: transparent; }
.sl-items::-webkit-scrollbar-thumb {
  background: var(--mp-color-text-placeholder);
  border-radius: 8px;
  border: 2px solid transparent;
  background-clip: padding-box;
}
.sl-items::-webkit-scrollbar-thumb:hover {
  background: var(--mp-color-text-primary);
  background-clip: padding-box;
}
.sl-item {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 10px;
  margin-bottom: 4px;
  border-radius: 6px;
  cursor: pointer;
  border: 1px solid transparent;
  transition: background 150ms, border-color 150ms;
}
.sl-item-content {
  flex: 1;
  min-width: 0;
}
.sl-item:hover {
  background: var(--mp-color-bg-soft);
  border-color: transparent;
}
/* 列表底板改成 bg-card 后，选中条目若还用 bg-card 会与底板融在一起。
   改用 bg-soft + 左侧 2px 条：与侧边栏 .nav-item.active、目录树选中行同口径。 */
.sl-item.active {
  background: var(--mp-color-bg-soft);
  border-color: transparent;
  box-shadow: inset 2px 0 0 var(--mp-color-text-primary);
}
.sl-item-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 2px;
}
.sl-item-name {
  font-weight: 500;
  font-size: 13px;
  color: var(--mp-color-text-primary);
}
.sl-item-footer {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  margin-top: 4px;
}
.sl-item-id {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 10px;
  color: var(--mp-color-text-placeholder);
  background: transparent;
  border: 0;
  padding: 0;
  font-weight: 500;
  font-variant-numeric: tabular-nums;
  min-width: 0;
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  cursor: pointer;
}
.sl-item-id:hover {
  color: var(--mp-color-primary);
}
.sl-item-status {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11px;
  font-weight: 600;
  color: var(--mp-color-text-secondary);
  padding: 0;
  font-variant-numeric: tabular-nums;
}
.sl-item-meta {
  display: flex;
  align-items: center;
  gap: 6px;
}
.sl-item-body-preview {
  font-size: 11px;
  color: var(--mp-color-text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  flex: 1;
}
/* 多选模式：勾选状态 */
.sl-item-checkbox {
  flex-shrink: 0;
  height: auto;
}
.sl-item--checked {
  background: var(--mp-color-bg-soft) !important;
  border-color: var(--mp-color-border-strong) !important;
}

/* 拖拽状态 */
.sl-item[draggable='true'] {
  cursor: grab;
}
.sl-item[draggable='true']:active {
  cursor: grabbing;
}
.sl-item--drag-over {
  border-top: 2px solid var(--mp-color-primary) !important;
}

/* Stub 右键菜单（复用目录树 ctx-menu 风格） */
.stub-ctx-menu {
  position: fixed;
  z-index: 3000;
  list-style: none;
  margin: 0;
  padding: 4px 0;
  background: var(--mp-color-bg-card);
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-md);
  box-shadow: 0 2px 12px rgba(0, 0, 0, 0.1);
  min-width: 140px;
}
.stub-ctx-menu li {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 6px 14px;
  font-size: 13px;
  cursor: pointer;
  color: var(--mp-color-text-regular);
  transition: background 0.12s;
}
.stub-ctx-menu li:hover {
  background: var(--mp-color-bg-soft);
}
.stub-ctx-menu li.danger {
  color: var(--mp-chip-delete);
}
.stub-ctx-menu li.danger:hover {
  background: var(--el-color-danger-light-9);
}

/* ===== 右侧编辑器 ===== */
.ad-editor {
  flex: 1;
  min-width: 0;
  /*
   * 缺 min-height:0 时 flex 子项不会收缩到内容高度以下，
   * 整条链（api-detail → ad-body → ad-editor → example-editor → ee-body）
   * 会被内容撑高，卡片也就没法「撑满一屏」。
   */
  min-height: 0;
  display: flex;
  flex-direction: column;
  background: var(--mp-color-bg-card);
}

</style>
