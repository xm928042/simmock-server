<!--
  项目工作台总框架：
  左侧：项目目录 / 接口树（DirectoryTree）
  右侧：根据子路由展示 接口详情 / 调用日志 / 空态
  **四个「不针对某个接口」的页面走全屏**（`isFullWidthRoute`）：调用日志、
  全局变量、资源库、调用统计。它们与接口树没有操作关系——日志/变量/资源/统计
  都从属于当前项目，树在这里既选不中什么、也改不了什么，留着只是把内容挤窄。
  于是隐藏左栏，让表格/图表独占整宽。
  ⚠️ 调用统计是 补进来的（用户截图圈出左栏：「调用统计里不展示
  接口目录，与其余页面保持一致」）——它和调用日志是同一类页面，此前被漏掉。
  用 `v-show`（而非 `v-if`）是关键：切回工作台时树状态（展开/选中/滚动）
  与数据都还在，无需重拉、也不会闪一下。
  这层组件只负责框架；树本身的逻辑、详情逻辑都在子组件里。
-->
<template>
  <app-shell>
    <div ref="workbenchRef" class="workbench" :class="{ 'is-overlay': isOverlay }">
      <!--
        收起态把手：目录原位一条竖线；悬停预览、点击固定（36px 热区）。
        预览展开后的宽限期内以 ghost 形态（绝对定位、盖在面板左缘）
        接住紧接着的点击，避免落进刚滑到指针下的目录树。
      -->
      <pane-handle
        v-if="!isFullWidthRoute && (dirFloating || !dirOpen || dirGhostHit)"
        :ghost="dirOpen && !dirFloating && dirGhostHit"
        tone="dir"
        controls="wb-dir-panel"
        :label="t('workbench.dirHandleLabel')"
        :tip="t('workbench.dirHandleTip')"
        @enter="onDirHandleEnter"
        @leave="onDirHandleLeave"
        @press="pinDir"
        @click="pinDir"
      />
      <aside
        id="wb-dir-panel"
        v-show="!isFullWidthRoute"
        class="wb-side"
        :class="{
          'wb-side--overlay': isOverlay,
          'wb-side--collapsed': !dirOpen,
          'wb-side--floating': dirFloating,
        }"
        :style="isOverlay ? undefined : { width: sideWidth + 'px' }"
        @mouseenter="dirPanelEnter"
        @mouseleave="dirPanelLeave"
      >
        <div class="wb-side-head">
          <div class="wb-title-row">
            <span class="wb-title-dot"></span>
            <span class="wb-title">{{ project?.name || t('workbench.loading') }}</span>
            <!--
              只保留图钉（固定 / 取消固定）：取消固定后指针移出即自动收起，
              不再单独放收起按钮。浮层宽度（<1120）下不显示——固定与否都会
              自动收起，按钮无意义。
            -->
            <div v-if="!isOverlay" class="wb-title-actions">
              <el-tooltip
                :content="dirPinned ? t('workbench.dirUnpin') : t('workbench.dirPin')"
                placement="bottom"
              >
                <button
                  class="mp-pane-toggle"
                  :class="{ 'is-on': dirPinned }"
                  :aria-pressed="dirPinned"
                  :aria-label="dirPinned ? t('workbench.dirUnpin') : t('workbench.dirPin')"
                  @click="toggleDirPin"
                >
                  <el-icon><pin /></el-icon>
                </button>
              </el-tooltip>
            </div>
          </div>
          <!--
            侧栏顶部操作菜单：
            成员：新建目录 / 新建接口 / 更多（…）
            访客：按钮保留但禁用，tooltip 说明仅成员可编辑，
            并提示联系负责人/项目管理员加人（站内无申请入口，别把用户指向设置页）。
            「更多」下拉收纳低频项：导出 / 导入 / 数据银行。
            日志 / 设置 / 手册已移入全局左侧菜单，这里不再重复放。
          -->
          <nav class="wb-actions" role="toolbar" :aria-label="t('workbench.projectActionsAria')">
            <el-tooltip
              :content="canEditProject ? t('workbench.newDirTip') : readonlyTip"
              placement="bottom"
            >
              <span>
                <button class="wb-action" :disabled="!canEditProject" @click="onCreateDir">
                  <el-icon><folder-add /></el-icon>
                  <span>{{ t('workbench.newDir') }}</span>
                </button>
              </span>
            </el-tooltip>
            <el-tooltip
              :content="canEditProject ? t('workbench.newApiTip') : readonlyTip"
              placement="bottom"
            >
              <span>
                <button class="wb-action" :disabled="!canEditProject" @click="onCreateApi">
                  <el-icon><plus /></el-icon>
                  <span>{{ t('workbench.newApi') }}</span>
                </button>
              </span>
            </el-tooltip>
            <el-dropdown v-if="canEditProject" trigger="click" @command="onMoreCommand">
              <button class="wb-action">
                <el-icon><more-filled /></el-icon>
                <span>{{ t('workbench.more') }}</span>
              </button>
              <template #dropdown>
                <el-dropdown-menu>
                  <el-dropdown-item command="export" :disabled="exporting">
                    <el-icon><download /></el-icon>{{ t('workbench.export') }}
                  </el-dropdown-item>
                  <el-dropdown-item command="import" :disabled="importing">
                    <el-icon><upload /></el-icon>{{ t('workbench.import') }}
                  </el-dropdown-item>
                  <el-dropdown-item command="bank">
                    <el-icon><coin /></el-icon>{{ t('workbench.dataBank') }}
                  </el-dropdown-item>
                  <el-dropdown-item command="toggle-auto-collapse" divided>
                    <el-icon><fold /></el-icon>{{ autoCollapseOnSelect ? t('workbench.autoCollapseOff') : t('workbench.autoCollapseOn') }}
                  </el-dropdown-item>
                </el-dropdown-menu>
              </template>
            </el-dropdown>
          </nav>
        </div>
        <!--
          隐藏的文件选择器：点导入按钮触发 click，文件 change 后再走 onImportFile
        -->
        <input
          ref="fileInputRef"
          type="file"
          accept=".json,application/json"
          class="hidden-file-input"
          @change="onImportFile"
        />
      <directory-tree
        ref="treeRef"
        :project-id="projectId"
        :selected-api-id="selectedApiId"
        :focus-dir-id="focusDirId"
        :readonly="!canEditProject"
        @select="onSelectApi"
      />
      </aside>

      <!-- 拖拽调整宽度：收起态 / 浮层态没有可拖的边 -->
      <div
        v-if="!isFullWidthRoute && !isOverlay && dirPinned"
        class="wb-resize-handle"
        @mousedown="onResizeStart"
        @dblclick="resetSideWidth"
      ></div>

      <section class="wb-main">
        <router-view :key="workbenchChildKey" @api-basic-saved="treeRef?.reload()" />
      </section>

      <!-- 浮层遮罩：点一下收起两侧面板（与 Esc 同一出口）。
           全屏路由（日志/变量/资源/统计）没有两侧面板，遮罩不能跟过去。 -->
      <Transition name="mp-overlay-fade">
        <div v-if="isOverlay && anyPaneOpen && !isFullWidthRoute" class="wb-overlay-mask" @click="closeAllPanes" />
      </Transition>
    </div>

    <!-- 变量/操作增删改后失效模板补全的变量名册缓存：否则回接口页打
         ${vars.global. 时列出的还是旧名单（缓存只在切项目/整页刷新时才换）。
         与 ExampleEditor.onBankChanged 同一处理，见 utils/bankVarNames。 -->
    <data-bank-drawer
      v-if="bankVisible"
      v-model:visible="bankVisible"
      :project-id="projectId || ''"
      :readonly="!canEditProject"
      @changed="invalidateBankVars"
    />

    <!-- 导入三步向导之预览：新增清单 / 冲突清单 + 策略三选 -->
    <el-dialog
      v-model="importDialogVisible"
      :title="t('workbench.importTitle')"
      width="640px"
      :close-on-click-modal="false"
    >
      <div v-if="importPreview" class="import-preview">
        <div class="ip-summary">
          {{ t('workbench.importSummary', { apis: importPreview.new_apis.length, conflicts: importPreview.conflicts.length }) }}
        </div>
        <div class="ip-strategy">
          <span class="ip-label">{{ t('workbench.conflictStrategy') }}</span>
          <el-radio-group v-model="importStrategy" size="small" :disabled="importPreview.conflicts.length === 0">
            <el-radio-button value="rename">{{ t('workbench.importRename') }}</el-radio-button>
            <el-radio-button value="skip">{{ t('workbench.importSkip') }}</el-radio-button>
            <el-radio-button value="overwrite">{{ t('workbench.importOverwrite') }}</el-radio-button>
          </el-radio-group>
        </div>
        <el-alert
          v-if="importStrategy === 'overwrite' && importPreview.conflicts.length > 0"
          type="error"
          :closable="false"
          show-icon
          class="ip-warn"
        >
          <template #title>{{ t('workbench.overwriteWarn') }}</template>
        </el-alert>
        <div v-if="importPreview.conflicts.length > 0" class="ip-section">
          <div class="ip-section-title">{{ t('workbench.conflictsTitle', { n: importPreview.conflicts.length }) }}</div>
          <el-table :data="importPreview.conflicts" size="small" max-height="220">
            <el-table-column prop="method" :label="t('workbench.colMethod')" width="80" />
            <el-table-column prop="path" :label="t('workbench.colPath')" min-width="160" />
            <el-table-column :label="t('workbench.colExistingToIncoming')" min-width="180">
              <template #default="{ row }">
                {{ row.existing_name || t('workbench.unnamed') }}{{ t('workbench.templateCountSuffix', { n: row.existing_examples }) }}
                →
                {{ row.incoming_name || t('workbench.unnamed') }}{{ t('workbench.templateCountSuffix', { n: row.incoming_examples }) }}
              </template>
            </el-table-column>
          </el-table>
        </div>
        <div v-if="importPreview.new_apis.length > 0" class="ip-section">
          <div class="ip-section-title">{{ t('workbench.incomingTitle', { n: importPreview.new_apis.length }) }}</div>
          <el-table :data="importPreview.new_apis" size="small" max-height="180">
            <el-table-column prop="method" :label="t('workbench.colMethod')" width="80" />
            <el-table-column prop="path" :label="t('workbench.colPath')" min-width="160" />
            <el-table-column prop="name" :label="t('workbench.colName')" min-width="140" />
            <el-table-column prop="incoming_examples" :label="t('workbench.colTemplateCount')" width="80" />
          </el-table>
        </div>
      </div>
      <template #footer>
        <el-button @click="importDialogVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
        <el-button
          type="primary"
          :loading="importConfirming"
          :icon="Check"
          @click="onConfirmImport"
        >
          {{ t('workbench.confirmImport') }}
        </el-button>
      </template>
    </el-dialog>
  </app-shell>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, provide, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { Check, Close, Coin, Download, Fold, FolderAdd, MoreFilled, Pin, Plus, Upload } from '@/components/icons'
import { ElMessage, ElMessageBox } from 'element-plus'

import AppShell from '@/components/AppShell.vue'
import DirectoryTree from '@/components/workbench/DirectoryTree.vue'
import DataBankDrawer from '@/components/workbench/DataBankDrawer.vue'
import PaneHandle from '@/components/workbench/PaneHandle.vue'
import { anyPaneOpen, closeAllPanes, setPanesOverlay, usePaneCollapse } from '@/composables/usePaneCollapse'
import type { Project } from '@/api/projects'
import { invalidateProjectCache, loadProjectShared } from '@/utils/projectLoader'
import { listMembers } from '@/api/members'
import { useAuthStore } from '@/stores/auth'
import {
  exportProject,
  importOpenApi,
  importProject,
  previewImport,
  type PortConflictStrategy,
  type PortExport,
  type PortImportPreview,
} from '@/api/port'
import { invalidateBankVars, onBankVarsInvalidated } from '@/utils/bankVarNames'
import { invalidateProjectApiDetailCache, invalidateProjectPreviewCache } from '@/utils/apiDetailCache'
import { preloadMonacoModules } from '@/utils/monacoModelPool'
import {
  onAssistantApplied,
  shouldRefreshProjectDetail,
  shouldReloadWorkbenchTree,
} from '@/utils/assistantApplied'
import { useAssistantOverlay } from '@/composables/useAssistantOverlay'
import { useAssistantHandoffStore } from '@/stores/assistantHandoff.ts'
import { shouldOpenBankDrawerFor } from '@/utils/bankOpHandoffConsume.ts'

const { t } = useI18n()
const route = useRoute()
const router = useRouter()
const auth = useAuthStore()

const projectId = computed(() => String(route.params.id ?? ''))
const routeProjectRef = computed(() => String(route.params.id ?? '').trim())
const effectiveProjectRef = computed(() =>
  project.value?.code ||
  (project.value?.id != null ? String(project.value.id) : '') ||
  (routeProjectRef.value && /^\d+$/.test(routeProjectRef.value) ? '' : routeProjectRef.value),
)
const workbenchChildKey = computed(() => {
  if (route.name === 'workbench-api') {
    return `workbench-api:${String(route.params.id ?? '')}`
  }
  return route.path
})

function invalidateWorkbenchCaches(pid: string) {
  invalidateProjectApiDetailCache(pid)
  invalidateProjectPreviewCache(pid)
}

const stopBankVarsInvalidated = onBankVarsInvalidated((pid) => {
  invalidateWorkbenchCaches(pid ?? (projectId.value || ''))
})
onBeforeUnmount(stopBankVarsInvalidated)
const project = ref<Project | null>(null)
/** 项目成员 user_id 缓存（判断可编辑用；公开项目访客不在里面） */
const strictMemberIds = ref<string[]>([])
/** 可写成员 user_id（viewer 只读，不在里面） */
const writableMemberIds = ref<string[]>([])
/** 具备项目管理员/负责人权限的成员 user_id */
const adminMemberIds = ref<string[]>([])

function isUserSuperAdmin(user: { is_admin?: boolean; is_super_admin?: boolean } | null | undefined): boolean {
  return Boolean(user?.is_super_admin || user?.is_admin)
}

function matchesCurrentProject(proj: Project | null): boolean {
  if (!proj) return false
  if (projectId.value && proj.id === projectId.value) {
    return true
  }
  if (routeProjectRef.value) {
    return String(proj.id) === routeProjectRef.value || proj.code === routeProjectRef.value
  }
  return false
}

/**
 * 内容可编辑：管理员 / 负责人 / 可写成员。viewer 与公开访客只能查看 + 试一试。
 * 后端写接口有 require_member_strict 兜底，这里只控制 UI 显隐。
 */
const canEditProject = computed(() => {
  const u = auth.user
  if (!u) return false
  if (isUserSuperAdmin(u)) return true
  if (projectLoadFailed.value) return false
  if (matchesCurrentProject(project.value) && String(project.value!.owner_id) === String(u.id)) {
    return true
  }
  if (!membersLoaded.value || membersLoadFailed.value) return false
  return writableMemberIds.value.includes(String(u.id))
})

const canManageAdmin = computed(() => {
  const u = auth.user
  if (!u) return false
  if (isUserSuperAdmin(u)) return true
  if (projectLoadFailed.value) return false
  if (matchesCurrentProject(project.value) && String(project.value!.owner_id) === String(u.id)) {
    return true
  }
  if (!membersLoaded.value || membersLoadFailed.value) return false
  return adminMemberIds.value.includes(String(u.id))
})
/**
 * 我是不是"真实项目成员"（owner ∪ members 含 viewer，与后端 assert_member_only
 * 同一口径）：admin/owner 恒 true；否则查 strictMemberIds（members 列表对公开
 * 项目访客也返回 200，名单里没有就是访客）。
 *
 * 三态：undefined = 名单还没回来。下游（ExampleEditor）用它决定
 * 要不要发 bank-operations / last-request 等成员受限请求——访客发必 403 弹窗
 * 。挂载顺序是子先于父，子组件
 * onMounted 时名单往往未回，必须等 watch 到 true 再补发，不能默认发。
 */
const isStrictMember = computed<boolean | undefined>(() => {
  const u = auth.user
  if (!u) return undefined
  if (isUserSuperAdmin(u)) return true
  // ⚠️ 必须校验当前项目：切项目窗口期 project.value 还是旧项目，
  // 旧项目的 owner 会被误判成新项目的成员 → 对新项目发成员受限请求 → 403 弹窗
  if (matchesCurrentProject(project.value) && String(project.value!.owner_id) === String(u.id)) return true
  if (!projectId.value && !routeProjectRef.value) return undefined
  // 项目详情失败：无法判定成员身份，按未知处理，避免下游误报“不是项目成员”
  if (projectLoadFailed.value) return undefined
  // 名单未回（挂载竞态窗口）：不可判定
  if (!membersLoaded.value) return undefined
  // 名单请求失败：不能把真实成员误判成“非成员”（下游会显示
  // “仅项目成员可查看 / 当前账号不是项目成员”）；保持未知，按加载中处理
  if (membersLoadFailed.value) return undefined
  return strictMemberIds.value.includes(String(u.id))
})
const bankVisible = ref(false)
/** 成员名单是否已回（含失败）：未回时不可判定写权限 */
const membersLoaded = ref(false)
/** 成员名单请求失败：fail-closed 只读，但要告诉用户原因与重试方式 */
const membersLoadFailed = ref(false)
/** 项目详情请求失败（含无权访问/项目已删除）：不能报成“成员权限加载失败” */
const projectLoadFailed = ref(false)
/** 只读 tooltip：加载中/项目失败/成员失败时不能谎称“你当前为只读访问” */
const readonlyTip = computed(() => {
  if (projectLoadFailed.value) return t('workbench.readonlyProjectLoadFailedTip')
  if (!membersLoaded.value) return t('workbench.readonlyLoadingTip')
  if (membersLoadFailed.value) return t('workbench.readonlyLoadFailedTip')
  return t('workbench.readonlyProjectTip')
})

/**
 * 统一 AI 助手入口：一次性 handoff 属于当前路由项目时，自动打开
 * 数据银行抽屉，由 DataBankDrawer 消费草稿（取完整行 / 失败 toast / 清 handoff）。
 *
 * 两点关键：
 * **immediate**：跨项目时 `assistantPageBridge` 已经 `router.push` 到本项目，
 * handoff 早于组件挂载写入 store；挂载时必须读一次 pending，不能只等它变化。
 * **同时 watch projectId**：项目 A → B 的工作台会复用同一个组件实例，
 * `onMounted` 不会再跑，只 watch pending 会漏掉「pending 已存在 + 路由切项目」。
 *
 * 这里只负责「打开抽屉」，不消费也不清 handoff —— 清空必须等目标行确实
 * 取到并打开弹窗之后，避免失败时静默丢失。
 */
const handoff = useAssistantHandoffStore()
watch([() => handoff.pending, projectId], () => {
  if (!projectId.value) return
  if (shouldOpenBankDrawerFor(handoff.pending, projectId.value)) {
    bankVisible.value = true
  }
}, { immediate: true })

// 侧栏宽度拖拽
const sideWidth = ref(360)
const isResizing = ref(false)
const SIDEBAR_MIN = 300
const SIDEBAR_MAX = 600
function sideWidthKey(): string {
  return `simmock:side-width:${projectId.value || ''}`
}
function loadSideWidth() {
  try {
    const raw = localStorage.getItem(sideWidthKey())
    let v = Number(raw)
    // 老默认值 320 放不下一行三个按钮：存量恰好等于 320 的视为"没手动调过"，跟新默认走
    if (raw !== null && v === 320) v = 360
    if (Number.isFinite(v)) sideWidth.value = Math.min(SIDEBAR_MAX, Math.max(SIDEBAR_MIN, v))
  } catch { /* ignore */ }
}
function saveSideWidth() {
  try {
    localStorage.setItem(sideWidthKey(), String(sideWidth.value))
  } catch { /* ignore */ }
}
loadSideWidth()

let activeResizeCleanup: (() => void) | null = null

function onResizeStart(e: MouseEvent) {
  e.preventDefault()
  activeResizeCleanup?.()
  isResizing.value = true
  const startX = e.clientX
  const startWidth = sideWidth.value
  let resizeRaf: number | null = null
  let pendingWidth = startWidth

  function onMouseMove(moveEvent: MouseEvent) {
    const delta = moveEvent.clientX - startX
    pendingWidth = Math.min(SIDEBAR_MAX, Math.max(SIDEBAR_MIN, startWidth + delta))
    if (resizeRaf === null) {
      resizeRaf = requestAnimationFrame(() => {
        resizeRaf = null
        sideWidth.value = pendingWidth
      })
    }
  }

  function cleanup() {
    if (resizeRaf !== null) {
      cancelAnimationFrame(resizeRaf)
      resizeRaf = null
    }
    isResizing.value = false
    document.removeEventListener('mousemove', onMouseMove)
    document.removeEventListener('mouseup', onMouseUp)
    document.body.style.cursor = ''
    document.body.style.userSelect = ''
    if (activeResizeCleanup === cleanup) activeResizeCleanup = null
  }

  function onMouseUp() {
    cleanup()
    sideWidth.value = pendingWidth
    saveSideWidth()
  }

  activeResizeCleanup = cleanup
  document.body.style.cursor = 'col-resize'
  document.body.style.userSelect = 'none'
  document.addEventListener('mousemove', onMouseMove)
  document.addEventListener('mouseup', onMouseUp)
}

function resetSideWidth() {
  sideWidth.value = 360
  saveSideWidth()
}
/** 项目/成员加载代际号：快速连切 A→B→A 时，旧响应后到不能覆盖新名单（P3-2） */
let projectLoadSeq = 0
/* AI project.update 刷新代际号：与 loadProjectAndMembers 独立，避免打断初始 membersLoaded。 */
let projectRefreshSeq = 0
/**
 * 拉当前项目详情 + 成员名单（onMounted 与切项目共用，防两份手写实现漂移）。
 *
 * - getProject 失败必须兜住（P3-1）：否则 unhandled rejection + membersLoaded
 *   永远 false，成员侧的 bankOps/last-request 补发永不发生。
 * - 失败时清空 project 与名单并按访客处理：详情拉不到，受限请求也不该发。
 */
async function loadProjectAndMembers() {
  const seq = ++projectLoadSeq
  projectRefreshSeq += 1
  membersLoaded.value = false
  membersLoadFailed.value = false
  projectLoadFailed.value = false
  strictMemberIds.value = []
  writableMemberIds.value = []
  adminMemberIds.value = []
  project.value = null
  if (!projectId.value) return
  try {
    const [projRes, memRes] = await Promise.allSettled([
      loadProjectShared(projectId.value),
      listMembers(projectId.value),
    ])
    if (seq !== projectLoadSeq) return
    if (projRes.status === 'rejected') {
      strictMemberIds.value = []
      writableMemberIds.value = []
      adminMemberIds.value = []
      projectLoadFailed.value = true
      return
    }
    project.value = projRes.value
    if (memRes.status === 'fulfilled') {
      const rawMembers = memRes.value.data as unknown
      const members = Array.isArray(rawMembers)
        ? (rawMembers as Array<{ user_id: string | number; role: string }>)
        : Array.isArray((rawMembers as { items?: unknown[] } | null)?.items)
          ? (rawMembers as { items: Array<{ user_id: string | number; role: string }> }).items
          : []
      strictMemberIds.value = members.map((m) => String(m.user_id))
      writableMemberIds.value = members
        .filter((m) => m.role !== 'viewer')
        .map((m) => String(m.user_id))
      adminMemberIds.value = members
        .filter((m) => m.role === 'admin' || m.role === 'owner')
        .map((m) => String(m.user_id))
    } else {
      /* 非成员看公开项目也允许失败，可编辑态按访客处理 */
      strictMemberIds.value = []
      writableMemberIds.value = []
      adminMemberIds.value = []
      membersLoadFailed.value = true
    }
  } finally {
    // 只有最新一代加载才允许把 membersLoaded 置 true：被取代的旧请求
    // 置 true 会让 isStrictMember 用旧名单提前判定
    if (seq === projectLoadSeq) membersLoaded.value = true
  }
}

// 切项目时按项目恢复宽度
watch(projectId, () => {
  treeReloadQueued = false
  loadSideWidth()
  restoreDir(readSideCollapsed())
  loadAutoCollapse()
  // 实例复用不重挂（onMounted 只跑一次），这里重拉 project + members；
  // 代际号保证快速连切时旧响应不覆盖新名单（P3-2）
  void loadProjectAndMembers()
})

/**
 * 目录面板收起 / 悬停预览 / 固定（按项目持久化）。
 * 状态机与响应模板列表共用 usePaneCollapse（设计真源：
 * docs/ui-proto/workbench-pane-rail.html）：
 * - 收起态只留一条竖线；悬停预览、点击固定、图钉取消固定后移开自动收起
 * - 悬停预览不写盘，只有显式操作才记偏好
 * - autoCollapseOnSelect：选中接口后自动收起（默认关）
 */
function sideCollapsedKey(): string {
  return `simmock:side-collapsed:${projectId.value || ''}`
}
function readSideCollapsed(): boolean {
  try {
    return localStorage.getItem(sideCollapsedKey()) === '1'
  } catch { return false }
}
function saveSideCollapsed(collapsed: boolean) {
  try {
    localStorage.setItem(sideCollapsedKey(), collapsed ? '1' : '0')
  } catch { /* ignore */ }
}
const {
  open: dirOpen,
  pinned: dirPinned,
  ghostHit: dirGhostHit,
  pin: pinDir,
  close: closeDir,
  dismiss: dismissDir,
  togglePin: toggleDirPin,
  handleEnter: dirHandleEnter,
  handleLeave: dirHandleLeave,
  panelEnter: dirPanelEnter,
  panelLeave: dirPanelLeave,
  restore: restoreDir,
} = usePaneCollapse('dir', {
  persist: saveSideCollapsed,
  initialCollapsed: readSideCollapsed(),
})
/**
 * ghost 把手盖在面板左缘，指针事件不再落到面板本身：展开后把 enter/leave
 * 转发给面板处理器，维持「进入面板取消收起、离开面板延迟收起」的语义。
 * 收起态仍是原来的悬停预览。
 */
function onDirHandleEnter() {
  if (dirOpen.value) dirPanelEnter()
  else dirHandleEnter()
}
function onDirHandleLeave() {
  if (dirOpen.value) dirPanelLeave()
  else dirHandleLeave()
}

const autoCollapseOnSelect = ref(false)
function autoCollapseKey(): string {
  return `simmock:side-auto-collapse:${projectId.value || ''}`
}
function loadAutoCollapse() {
  try {
    autoCollapseOnSelect.value = localStorage.getItem(autoCollapseKey()) === '1'
  } catch { autoCollapseOnSelect.value = false }
}
function saveAutoCollapse() {
  try {
    localStorage.setItem(autoCollapseKey(), autoCollapseOnSelect.value ? '1' : '0')
  } catch { /* ignore */ }
}
loadAutoCollapse()

/**
 * 浮层模式按**容器宽度**判断，而不是 window.innerWidth：
 * 打开 AI 助手时主区被让位 420px，窗口宽度没变、工作台却已经放不下
 * 目录 + 编辑器 + 模板三栏（旧逻辑仍塞在流内，编辑器被压到 ~220px）。
 * 1120 来自 demo 实测断点（docs/ui-proto/workbench-pane-rail.html）。
 */
const OVERLAY_BREAKPOINT = 1120
const workbenchRef = ref<HTMLElement | null>(null)
const isOverlay = ref(false)
let workbenchObserver: ResizeObserver | null = null
function measureWorkbench(width: number) {
  const next = width < OVERLAY_BREAKPOINT
  if (next === isOverlay.value) return
  isOverlay.value = next
  setPanesOverlay(next)
}
/**
 * 未固定 = 悬停预览，面板浮在内容上（absolute），编辑区不参与每一帧的
 * 宽度重排。旧实现收起态仍占文档流：悬停展开时 .wb-main 实测扫过 12 个
 * 中间几何值、位移 316px —— 与 AppShell 侧栏同一类抖动。
 * 固定（pinned）才是用户主动的并排布局，才允许内容让位。
 */
const dirFloating = computed(() => !isOverlay.value && !dirPinned.value)
/** Esc 关闭浮层（与点遮罩同一出口）；悬停抑制由各面板的 dismiss 负责 */
function onOverlayKeydown(e: KeyboardEvent) {
  if (e.key !== 'Escape' || !isOverlay.value) return
  closeAllPanes()
}
onMounted(() => {
  const el = workbenchRef.value
  if (el) {
    measureWorkbench(el.clientWidth)
    if (typeof ResizeObserver !== 'undefined') {
      workbenchObserver = new ResizeObserver((entries) => {
        const width = entries[0]?.contentRect.width
        if (typeof width === 'number') measureWorkbench(width)
      })
      workbenchObserver.observe(el)
    }
  }
  window.addEventListener('keydown', onOverlayKeydown)
})
let workbenchUnmounted = false
let treeReloadQueued = false
onBeforeUnmount(() => {
  workbenchUnmounted = true
  projectLoadSeq += 1
  projectRefreshSeq += 1
  treeReloadQueued = false
  workbenchObserver?.disconnect()
  workbenchObserver = null
  activeResizeCleanup?.()
  setPanesOverlay(false)
  window.removeEventListener('keydown', onOverlayKeydown)
})

const exporting = ref(false)
const importing = ref(false)
const fileInputRef = ref<HTMLInputElement | null>(null)
const treeRef = ref<InstanceType<typeof DirectoryTree> | null>(null)

/**
 * AI 任务执行完成后重拉接口目录 / 当前项目详情。
 *
 * V2 任务卡只更新聊天里的步骤状态；新增/修改的接口已经落库，但工作台目录树
 * 按项目过滤：别的项目页收到这条广播时不重拉本页。
 * 用户裁决停留当前页，所以这里只 reload，不跳转/不自动打开目标接口。
 */
const stopAssistantApplied = onAssistantApplied((detail) => {
  // project.update / restore：重拉当前项目对象（刷新 workbenchProject 名称/公开态/配置）。
  if (shouldRefreshProjectDetail(detail, projectId.value)) {
    const pid = projectId.value
    const seq = ++projectRefreshSeq
    invalidateProjectCache(pid)
    invalidateWorkbenchCaches(pid)
    void loadProjectShared(pid, { force: true })
      .then((data) => {
        if (workbenchUnmounted || seq !== projectRefreshSeq || projectId.value !== pid) return
        project.value = data
      })
      .catch(() => {})
    return
  }
  // bank_op 事件由数据银行抽屉自己消费（刷新/高亮/定位），目录树
  // 不受影响；不提前返回会让每次 AI 建/改操作都白拉一遍接口目录。
  if (
    (detail.resource_kind === 'api_steps' || detail.resource_kind === 'bank_variable' || detail.resource_kind === 'asset')
    && (detail.project_id == null || detail.project_id === projectId.value)
  ) {
    invalidateWorkbenchCaches(projectId.value || '')
  }
  if (!shouldReloadWorkbenchTree(detail)) return
  // project_id 为空 = 非项目级动作（如新建项目），同样刷新当前目录；微任务合并同轮多步变更。
  if (detail.project_id == null || detail.project_id === projectId.value) {
    invalidateWorkbenchCaches(projectId.value || '')
    if (workbenchUnmounted || treeReloadQueued) return
    treeReloadQueued = true
    const pid = projectId.value
    queueMicrotask(() => {
      treeReloadQueued = false
      if (workbenchUnmounted || projectId.value !== pid) return
      void treeRef.value?.reload()
    })
  }
})
onBeforeUnmount(stopAssistantApplied)

/**
 * 把 project 注入到下游：ApiDetailView 需要 project.code 来拼 mock URL。
 * 用 provide 而不是 props，因为中间隔了 router-view，props drilling 麻烦。
 */
provide('workbenchProject', project)
provide('workbenchProjectRef', effectiveProjectRef)
/** 内容可编辑态：详情/树/银行等只读模式共用 */
provide('canEditProject', canEditProject)
/** 管理员可编辑态：Admin+ 治理动作共用 */
provide('canManageAdmin', canManageAdmin)
/** 真实成员三态（undefined 判定中）：下游据此决定发不发成员受限请求 */
provide('isStrictMember', isStrictMember)
/** 只读原因（加载中 / 加载失败 / 普通只读）：步骤面板等下游共用同一措辞 */
provide('workbenchReadonlyTip', readonlyTip)

// 当前选中的接口 id（用来高亮树节点）；从路由参数读
const selectedApiId = computed(() =>
  route.params.apiId ? String(route.params.apiId) : null,
)
/** 审计日志跳目录：workbench-home?dirId=... → 展开并高亮对应目录节点 */
const focusDirId = computed(() => {
  if (route.name !== 'workbench-home') return null
  const raw = route.query.dirId
  const s = Array.isArray(raw) ? raw[0] : raw
  return typeof s === 'string' && s.trim() ? s.trim() : null
})
/**
 * 「不针对某个接口」的四个页面走全屏：调用日志 / 全局变量 / 资源库 / 调用统计。
 * 它们的入口都在全局侧栏，与接口树没有操作关系；树留着只会把内容挤窄。
 * 侧栏、拖拽手柄、三段感应条、遮罩都跟着它走（见模板里 5 处 v-show）。
 * ⚠️ 新增此类页面时必须加进这个集合 —— 少了就会出现「同一类页面，有的带
 * 目录树有的不带」的不一致。
 */
const FULL_WIDTH_ROUTES = new Set([
  'workbench-logs',
  'workbench-vars',
  'workbench-assets',
  'workbench-stats',
])
const isFullWidthRoute = computed(() => FULL_WIDTH_ROUTES.has(route.name as string))
/*
 * 全屏路由没有目录/模板列：浮层态离开工作台时收起面板，避免 open 状态与
 * 遮罩残留到下一页（实测日志页上遮罩仍在、拦截第一下点击）。
 * 流式布局不动面板状态：`v-show` 已经隐藏侧栏，返回时原样恢复；
 * 无条件 close 会让「目录被关、模板重挂载后从偏好恢复」两边不一致。
 */
watch(isFullWidthRoute, (full) => {
  if (full && isOverlay.value) closeAllPanes()
})

let idlePreloadCancel: (() => void) | null = null

onMounted(async () => {
  if (typeof window !== 'undefined') {
    const ric = (window as unknown as {
      requestIdleCallback?: (cb: () => void, opts?: { timeout: number }) => number
      cancelIdleCallback?: (id: number) => void
    }).requestIdleCallback
    const cic = (window as unknown as {
      cancelIdleCallback?: (id: number) => void
    }).cancelIdleCallback
    if (typeof ric === 'function') {
      const id = ric(() => { void preloadMonacoModules() }, { timeout: 1500 })
      idlePreloadCancel = () => { cic?.(id) }
    } else {
      const timer = window.setTimeout(() => { void preloadMonacoModules() }, 300)
      idlePreloadCancel = () => { window.clearTimeout(timer) }
    }
  }
  await Promise.all([
    auth.user ? Promise.resolve() : auth.fetchUser(),
    loadProjectAndMembers(),
  ])
})

onBeforeUnmount(() => {
  idlePreloadCancel?.()
  idlePreloadCancel = null
})

async function onSelectApi(apiId: string) {
  // 先导航、确认没被「未保存修改」确认框取消，再收面板：
  // 原先先收起后 push，用户取消导航时接口没切、目录却已关闭/偏好被改。
  const failure = await router.push({
    name: 'workbench-api',
    params: { id: projectId.value, apiId },
  })
  if (failure) return
  // 浮层态选完接口立即收起目录（只收视图，不改在流内的偏好）；
  // 流内则尊重「选中接口后自动收起」开关
  if (isOverlay.value) dismissDir()
  else if (autoCollapseOnSelect.value) closeDir()
}

/**
 * 顶部「新建目录 / 新建接口」按钮：直接调 DirectoryTree 暴露的 prompt 方法，
 * 在根节点（parentId=0）下创建。这样让"建一个全新目录/接口"这种高频操作
 * 始终一键可达，不必再走右键菜单或工具条小图标。
 */
function onCreateDir() {
  if (!canEditProject.value) return
  treeRef.value?.promptCreateDir?.(null)
}
function onCreateApi() {
  if (!canEditProject.value) return
  treeRef.value?.promptCreateApi?.(null)
}

/** 「更多」下拉的命令分发：导出 / 导入 / 数据银行（日志/设置/手册已移入全局菜单） */
function onMoreCommand(cmd: string) {
  if (cmd === 'export') onExport()
  else if (cmd === 'import' && canEditProject.value) onImportClick()
  else if (cmd === 'bank') bankVisible.value = true
  else if (cmd === 'toggle-auto-collapse') {
    autoCollapseOnSelect.value = !autoCollapseOnSelect.value
    saveAutoCollapse()
    ElMessage.success(autoCollapseOnSelect.value ? t('workbench.autoCollapseEnabled') : t('workbench.autoCollapseDisabled'))
  }
}

/**
 * 导出：调后端 export 拿到完整快照 → 在浏览器侧拼成 Blob 触发下载。
 * 文件名带项目 code + 时间戳，便于多次导出区分。
 */
async function onExport() {
  if (!projectId.value) return
  exporting.value = true
  try {
    const { data } = await exportProject(projectId.value)
    const blob = new Blob([JSON.stringify(data, null, 2)], {
      type: 'application/json',
    })
    const url = URL.createObjectURL(blob)
    const a = document.createElement('a')
    const code = (data.project as { code?: string }).code || 'project'
    // 时间戳精确到秒，避免一次性多次导出文件覆盖
    const ts = new Date()
      .toISOString()
      .replace(/[:.]/g, '-')
      .slice(0, 19)
    a.href = url
    a.download = `simmock-${code}-${ts}.json`
    document.body.appendChild(a)
    a.click()
    document.body.removeChild(a)
    URL.revokeObjectURL(url)
    ElMessage.success(t('workbench.exportedJson'))
  } finally {
    exporting.value = false
  }
}

/** 点导入按钮：触发隐藏 input 的文件选择对话框。*/
function onImportClick() {
  fileInputRef.value?.click()
}

/**
 * 文件选完后的处理（三步向导）：
 * 1. 读文件 → 解析 JSON（格式错直接报错）
 * 2. 调后端 import-preview → 弹预览框（新增清单/冲突清单 + 策略三选）
 * 3. 确认 → 按策略导入 → 弹摘要 → 重拉树
 */
const importDialogVisible = ref(false)
const importPreview = ref<PortImportPreview | null>(null)
const importStrategy = ref<PortConflictStrategy>('rename')
const importPayload = ref<PortExport | null>(null)
const importConfirming = ref(false)

async function onImportFile(event: Event) {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  // 清空 value 防止下次选同一个文件不触发 change
  input.value = ''
  if (!file) return
  importing.value = true
  try {
    // 前端 10MB 预警，超限不读文件直接拒
    if (file.size > 10 * 1024 * 1024) {
      ElMessage.error(t('workbench.fileTooLarge'))
      return
    }
    const text = await file.text()
    let parsed: PortExport
    try {
      parsed = JSON.parse(text) as PortExport
    } catch (e) {
      ElMessage.error(t('workbench.invalidJson'))
      return
    }
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      ElMessage.error(t('workbench.unsupportedFormat'))
      return
    }
    if (
      parsed.schema_version !== 1
      && parsed.schema_version !== 2
      && (parsed as any).format !== 'simmock.project'
      && !(parsed as any).openapi
    ) {
      ElMessage.error(t('workbench.unsupportedFormat'))
      return
    }
    // OpenAPI 专线（无预览，冲突按改名；可在导入后到列表整理）
    if ((parsed as any).openapi) {
      const nPaths = Object.keys((parsed as any).paths || {}).length
      try {
        await ElMessageBox.confirm(
          t('workbench.openApiConfirm', { version: String((parsed as any).openapi), n: nPaths }),
          t('workbench.openApiTitle'),
          { type: 'info', confirmButtonText: t('workbench.confirmImport'), cancelButtonText: t('common.action.cancel') },
        )
      } catch { return }
      importing.value = true
      try {
        const { data: summary } = await importOpenApi(projectId.value, parsed as any)
        invalidateWorkbenchCaches(projectId.value || '')
        ElMessage.success(
          t('workbench.openApiImported', {
            apis: summary.apis_created,
            renamed: summary.apis_renamed,
            stubs: summary.examples_created,
          }),
        )
        await treeRef.value?.reload()
      } finally {
        importing.value = false
      }
      return
    }
    const { data: preview } = await previewImport(projectId.value, parsed)
    importPayload.value = parsed
    importPreview.value = preview
    // 无冲突时策略无意义，锁死改名（与旧行为一致）
    importStrategy.value = 'rename'
    importDialogVisible.value = true
  } catch (e) {
    // 异常由 axios 拦截器统一弹错误，这里不重复
  } finally {
    importing.value = false
  }
}

/** 预览框确认：按所选策略执行导入 */
async function onConfirmImport() {
  if (!importPayload.value) return
  importConfirming.value = true
  try {
    const { data: summary } = await importProject(
      projectId.value, importPayload.value, importStrategy.value,
    )
    const parts = [
      t('workbench.summaryDirs', { n: summary.directories_created }),
      t('workbench.summaryApis', { n: summary.apis_created }),
    ]
    if (summary.apis_renamed) parts.push(t('workbench.summaryRenamed', { n: summary.apis_renamed }))
    if (summary.apis_skipped) parts.push(t('workbench.summarySkipped', { n: summary.apis_skipped }))
    if (summary.apis_overwritten) parts.push(t('workbench.summaryOverwritten', { n: summary.apis_overwritten }))
    parts.push(t('workbench.summaryTemplates', { n: summary.examples_created }))
    ElMessage.success(t('workbench.importDone', { list: parts.join(t('common.sep.list')) }))
    if ((summary.warnings || []).length > 0) {
      ElMessage.warning({
        message: t('workbench.warningNotice', { first: summary.warnings[0] }) +
          (summary.warnings.length > 1 ? t('workbench.warningMore', { n: summary.warnings.length }) : ''),
        duration: 8000,
        showClose: true,
      })
    }
    importDialogVisible.value = false
    importPayload.value = null
    invalidateWorkbenchCaches(projectId.value || '')
    await treeRef.value?.reload()
  } catch (e) {
    // 异常由 axios 拦截器统一弹错误，这里不重复
  } finally {
    importConfirming.value = false
  }
}
useAssistantOverlay(() => importDialogVisible.value, 'import-wizard')
</script>

<style scoped>
/* 嵌入式收起：aside 显示/隐藏走 width 过渡，内容区跟着挤压，无浮层 */
.workbench {
  display: flex;
  gap: 16px;
  position: relative;
  /* 撑满 app-main 纵向剩余空间（app-main 已是纵向 flex）；
   * min-height 保留做兜底，防非 flex 上下文 */
  flex: 1;
  min-height: calc(100vh - 64px - 48px - 56px);
  /*
   * 高度链的封口：没有这条时工作台按内容长高（实测 1093px），
   * 响应模板列表跟着整页滚，永远不会出现自己的滚动条。
   * 52px = .app-main 上下 padding(28+24)，与 theme.css 里 .mp-page 的
   * max-height 用同一口径。封顶后 .ad-body / .sl-items 的 min-height:0
   * 才真正生效，列表与编辑器各自内部滚动。
   */
  max-height: calc(100vh - 52px);
}
/* 浮层模式（容器宽度 < 1120，含打开 AI 助手）：
   目录面板浮在内容之上，不再挤压编辑器；遮罩在 .workbench 内，
   点一下与 Esc 同一出口收起两侧面板（见 usePaneCollapse.closeAllPanes）。 */
.wb-side--overlay {
  position: absolute;
  top: 0;
  bottom: 0;
  left: 0;
  z-index: 34;
  width: 300px !important;
  background: var(--mp-color-bg-card);
  border-radius: 0 var(--mp-radius-md) var(--mp-radius-md) 0;
  box-shadow: 8px 0 24px rgba(15, 23, 42, 0.16);
}
.wb-overlay-mask {
  position: absolute;
  inset: 0;
  z-index: 33;
  background: rgba(15, 23, 42, 0.22);
}
.mp-overlay-fade-enter-active {
  transition: opacity 180ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1));
}
.mp-overlay-fade-leave-active {
  transition: opacity 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1));
}
.mp-overlay-fade-enter-from,
.mp-overlay-fade-leave-to {
  opacity: 0;
}

.wb-side {
  flex: 0 0 auto;
  width: 360px;
  background: var(--mp-color-bg-card);
  border: 1px solid var(--mp-color-border-light);
  border-radius: var(--mp-radius-md);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  transform: none;
  transition:
    max-width 200ms var(--mp-ease-drawer, cubic-bezier(0.32, 0.72, 0, 1)),
    opacity 150ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    transform 200ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    margin 200ms var(--mp-ease-drawer, cubic-bezier(0.32, 0.72, 0, 1)),
    visibility 0s 200ms;
  max-width: 640px;
}
/* 展开态 visibility 立刻恢复 */
/* 未固定 = 悬停预览：浮层盖在内容上，编辑区位置固定不变。
   与 --overlay 的区别：宽度跟随用户拖拽的 sideWidth（内联 style），
   不是固定 300。absolute 不参与 flex，收起时的 max-width 过渡也不会
   挤压 .wb-main（旧实现实测悬停一次编辑区扫过 12 个几何值、位移 316px）。 */
.wb-side--floating {
  position: absolute;
  top: 0;
  bottom: 0;
  left: 0;
  z-index: 34;
  border-radius: 0 var(--mp-radius-md) var(--mp-radius-md) 0;
  box-shadow: 8px 0 24px rgba(15, 23, 42, 0.16);
}
.wb-side:not(.wb-side--collapsed) {
  transition:
    max-width 240ms var(--mp-ease-drawer, cubic-bezier(0.32, 0.72, 0, 1)),
    opacity 200ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    transform 240ms var(--mp-ease-drawer, cubic-bezier(0.32, 0.72, 0, 1)),
    margin 240ms var(--mp-ease-drawer, cubic-bezier(0.32, 0.72, 0, 1)),
    visibility 0s 0s;
}
/* 嵌入式收起：收拢到 0，内容区被占位条+面板残余挤压，无浮层 */
.wb-side--collapsed {
  max-width: 0;
  opacity: 0;
  transform: translateX(-10px);
  margin: 0 -8px;
  border-width: 0;
  visibility: hidden;
  pointer-events: none;
}
@media (prefers-reduced-motion: reduce) {
  .wb-side,
  .wb-side:not(.wb-side--collapsed) {
    transform: none !important;
    transition: opacity 120ms ease !important;
  }
  .mp-overlay-fade-enter-active,
  .mp-overlay-fade-leave-active {
    transition: opacity 100ms ease !important;
  }
}

.wb-resize-handle {
  flex: 0 0 4px;
  width: 4px;
  cursor: col-resize;
  background: transparent;
  transition: background 150ms ease;
  position: relative;
}
.wb-resize-handle:hover,
.wb-resize-handle:active {
  background: var(--mp-color-primary);
  opacity: 0.4;
}

.wb-side-head {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 12px 12px 10px;
  border-bottom: 1px solid var(--mp-color-border-light);
  background: var(--mp-color-bg-card);
}
.hidden-file-input {
  position: absolute;
  width: 0;
  height: 0;
  opacity: 0;
  pointer-events: none;
}
/* 导入预览框 */
.import-preview .ip-summary {
  font-size: 13px;
  color: var(--mp-color-text-regular);
  margin-bottom: 12px;
}
.import-preview .ip-strategy {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 12px;
}
.import-preview .ip-label {
  font-size: 13px;
  color: var(--mp-color-text-primary);
  flex-shrink: 0;
}
.import-preview .ip-warn {
  margin-bottom: 12px;
}
.import-preview .ip-section {
  margin-top: 12px;
}
.import-preview .ip-section-title {
  font-size: 13px;
  font-weight: 600;
  margin-bottom: 6px;
}

.wb-title-row {
  display: flex;
  align-items: center;
  gap: 8px;
}
/* 标题行右侧图钉：固定 / 取消固定（收起按钮已按用户评审移除，取消固定后移出即收起） */
.wb-title-actions {
  display: flex;
  align-items: center;
  gap: 2px;
  flex: none;
}
.wb-title-dot {
  width: 8px;
  height: 8px;
  border-radius: 2px;
  background: var(--mp-color-primary);
  box-shadow: 0 0 0 2px var(--mp-color-primary-soft);
  flex: 0 0 auto;
}
.wb-title {
  font-weight: 600;
  font-size: 14px;
  color: var(--mp-color-text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  flex: 1;
}
/* 标题行右侧图钉：默认略淡，悬停/固定态高亮 */
.wb-title-row .mp-pane-toggle {
  opacity: 0.75;
}
.wb-title-row .mp-pane-toggle:hover,
.wb-title-row .mp-pane-toggle.is-on {
  opacity: 1;
}

/*
 * 侧栏顶部菜单：图标+中文按钮，hover 走主色 soft，active 是当前路由（日志）。
 * 用原生 button 而不是 el-button，控制更细，也避免 el-button-group 把图标尺寸固定死。
 */
.wb-actions {
  display: flex;
  flex-wrap: nowrap;
  gap: 4px;
}
.wb-action {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 6px 10px;
  font-size: 12.5px;
  font-weight: 500;
  white-space: nowrap;
  flex: 0 0 auto;
  color: var(--mp-color-text-regular);
  background: transparent;
  border: 1px solid transparent;
  border-radius: 6px;
  cursor: pointer;
  transition: background 180ms ease, color 180ms ease;
}
.wb-action:hover {
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-primary);
}
.wb-action:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}
.wb-action.active {
  background: var(--mp-color-primary-soft);
  color: var(--mp-color-primary);
}


.wb-main {
  flex: 1;
  background: var(--mp-color-bg-card);
  /*
   * ⚠️ 用 inset box-shadow 而不是 border：border 会占 2px 布局空间，使里面的
   * 列表卡片比 app-main 直下的两页窄 2px、矮 2px
   * 实测五页卡片宽 1201 vs 1203、高 896 vs 898，「几个菜单来回点感觉宽高
   * 有点不一样」就是这 2px。inset shadow 视觉上是同一条 1px 线，但不占位。
   */
  box-shadow: inset 0 0 0 1px var(--mp-color-border-light);
  border-radius: var(--mp-radius-md);
  /*
   * 与 .wb-side 同一种收口：
   * .stub-list / .ad-editor 是直角背景，铺到底会把外壳的 8px 圆角盖掉。
   * 裁切后左右两栏的下圆角一致。下拉/浮层都 teleport 到 body，不受影响。
   */
  overflow: hidden;
  min-width: 0;
  display: flex;
  flex-direction: column;
}
</style>
