<!--
  应用外层布局 - 左侧栏导航 + 当前项目卡 + 用户菜单 + 内容容器
  所有需要登录的页面都可以套这层 shell 保证视觉统一。

  视觉：左侧 rail (232px) —— 顶部品牌区 + 当前项目卡（仅项目内路由显示）
        + 分组导航（入口 / 当前项目 / 全局）+ 底部用户卡。
-->
<template>
  <div
    class="app-shell"
    :class="{
      'is-collapsed': railNarrow,
      'is-rail-layout-narrow': railLayoutNarrow,
      'is-peeking': railPeekOpen,
    }"
  >
    <!-- 左侧栏：收起时悬停自动展开预览 -->
    <aside class="app-rail" @mouseenter="onRailEnter" @mouseleave="onRailLeave">
      <div class="rail-brand">
        <router-link to="/projects" class="logo-link" :aria-label="t('shell.brand')">
          <BrandMark class="logo-mark" />
          <span class="logo-text">{{ t('shell.brand') }}</span>
        </router-link>
      </div>

      <!-- 全局搜索（收起态隐藏；悬停预览时按展开态显示） -->
      <global-search :collapsed="railNarrow" />

      <!-- 项目卡与 Mock 端点共用 .proj-box 外框（外框用 div 避免嵌套 button；el-tooltip 仅包 .proj-card 单子元素） -->
      <div v-if="currentProjectId" class="proj-box">
        <el-tooltip
          :content="t('shell.project.cardTip', { name: project?.name || t('shell.project.loading') })"
          placement="right"
          :show-after="150"
          :disabled="!railNarrow"
        >
          <button
            class="proj-card"
            @click="goWorkbench"
          >
          <span class="proj-dot"></span>
          <span class="proj-meta">
            <span class="proj-name">{{ project?.name || t('shell.project.loading') }}</span>
            <span class="proj-sub">{{ project ? project.code : '…' }}</span>
          </span>
          <span
            v-if="project"
            class="proj-vis"
            :class="{ 'is-private': !project.is_public }"
          >
            {{ project.is_public ? t('shell.project.public') : t('shell.project.private') }}
          </span>
          </button>
        </el-tooltip>

        <!-- Mock 端点：位于 el-tooltip 外（ElOnlyChild 约束）；数据未就绪时渲染同 class 占位行避免菜单抖动 -->
        <button
          v-if="project && mockEndpoint"
          class="proj-endpoint"
          :title="t('shell.endpoint.copyTip', { url: mockEndpoint })"
          @click="copyEndpoint"
        >
          <span class="pe-url">{{ mockEndpoint }}</span>
          <el-icon class="pe-icon"><CopyDocument /></el-icon>
        </button>
        <div v-else class="proj-endpoint is-placeholder" aria-hidden="true">
          <span class="pe-url">…</span>
          <el-icon class="pe-icon"><CopyDocument /></el-icon>
        </div>
      </div>

      <!-- 分组导航：收起态下悬停用 tooltip 显示菜单名（el-tooltip 挂载到 body，不会被 rail 的 overflow 裁剪） -->
      <nav class="rail-nav">
        <div class="nav-group">{{ t('shell.nav.groupEntry') }}</div>
        <el-tooltip :content="t('shell.nav.projects')" placement="right" :show-after="150" :disabled="!railNarrow">
          <router-link to="/projects" class="nav-item" :class="{ active: isProjectsRoot && !manualVisible }" :aria-label="t('shell.nav.projects')">
            <el-icon><Grid /></el-icon><span>{{ t('shell.nav.projects') }}</span>
          </router-link>
        </el-tooltip>
        <template v-if="currentProjectId">
          <div class="nav-group">{{ t('shell.nav.groupCurrent') }}</div>
          <el-tooltip :content="t('shell.nav.workbench')" placement="right" :show-after="150" :disabled="!railNarrow">
            <router-link
              :to="workbenchTarget"
              class="nav-item"
              :class="{ active: inWorkbench && !manualVisible }"
              :aria-label="t('shell.nav.workbench')"
            >
              <el-icon><Api /></el-icon><span>{{ t('shell.nav.workbench') }}</span>
            </router-link>
          </el-tooltip>
          <el-tooltip v-if="!isProjectGuest" :content="t('shell.nav.vars')" placement="right" :show-after="150" :disabled="!railNarrow">
            <router-link
              :to="{ name: 'workbench-vars', params: { id: currentProjectId } }"
              class="nav-item"
              :class="{ active: route.name === 'workbench-vars' && !manualVisible }"
              :aria-label="t('shell.nav.vars')"
            >
              <el-icon><Coin /></el-icon><span>{{ t('shell.nav.vars') }}</span>
            </router-link>
          </el-tooltip>
          <el-tooltip v-if="!isProjectGuest" :content="t('shell.nav.assets')" placement="right" :show-after="150" :disabled="!railNarrow">
            <router-link
              :to="{ name: 'workbench-assets', params: { id: currentProjectId } }"
              class="nav-item"
              :class="{ active: route.name === 'workbench-assets' && !manualVisible }"
              :aria-label="t('shell.nav.assets')"
            >
              <el-icon><Assets /></el-icon><span>{{ t('shell.nav.assets') }}</span>
            </router-link>
          </el-tooltip>
          <el-tooltip v-if="!isProjectGuest" :content="t('shell.nav.logs')" placement="right" :show-after="150" :disabled="!railNarrow">
            <router-link
              :to="{ name: 'workbench-logs', params: { id: currentProjectId } }"
              class="nav-item"
              :class="{ active: route.name === 'workbench-logs' && !manualVisible }"
              :aria-label="t('shell.nav.logs')"
            >
              <el-icon><Logs /></el-icon><span>{{ t('shell.nav.logs') }}</span>
            </router-link>
          </el-tooltip>
          <el-tooltip v-if="!isProjectGuest" :content="t('shell.nav.stats')" placement="right" :show-after="150" :disabled="!railNarrow">
            <router-link
              :to="{ name: 'workbench-stats', params: { id: currentProjectId } }"
              class="nav-item"
              :class="{ active: route.name === 'workbench-stats' && !manualVisible }"
              :aria-label="t('shell.nav.stats')"
            >
              <el-icon><TrendCharts /></el-icon><span>{{ t('shell.nav.stats') }}</span>
            </router-link>
          </el-tooltip>
          <el-tooltip v-if="!isProjectGuest" :content="t('shell.nav.settings')" placement="right" :show-after="150" :disabled="!railNarrow">
            <router-link
              :to="{ name: 'project-settings', params: { id: currentProjectId } }"
              class="nav-item"
              :class="{ active: route.name === 'project-settings' && !manualVisible }"
              :aria-label="t('shell.nav.settings')"
            >
              <el-icon><Setting /></el-icon><span>{{ t('shell.nav.settings') }}</span>
            </router-link>
          </el-tooltip>
        </template>
        <template v-if="navProjectRef">
          <div v-if="!currentProjectId" class="nav-group">{{ t('shell.nav.groupCurrent') }}</div>
          <el-tooltip v-if="!isProjectGuest" :content="t('shell.nav.environments')" placement="right" :show-after="150" :disabled="!railNarrow">
            <router-link
              :to="{ name: 'workbench-environments', params: { id: navProjectRef } }"
              class="nav-item"
              :class="{ active: route.name === 'workbench-environments' && !manualVisible }"
              :aria-label="t('shell.nav.environments')"
            >
              <el-icon><Connection /></el-icon><span>{{ t('shell.nav.environments') }}</span>
            </router-link>
          </el-tooltip>
          <el-tooltip v-if="!isProjectGuest" :content="t('shell.nav.scenarios')" placement="right" :show-after="150" :disabled="!railNarrow">
            <router-link
              :to="{ name: 'workbench-scenarios', params: { id: navProjectRef } }"
              class="nav-item"
              :class="{ active: route.name === 'workbench-scenarios' && !manualVisible }"
              :aria-label="t('shell.nav.scenarios')"
            >
              <el-icon><Collection /></el-icon><span>{{ t('shell.nav.scenarios') }}</span>
            </router-link>
          </el-tooltip>
          <el-tooltip v-if="!isProjectGuest" :content="t('shell.nav.loadReports')" placement="right" :show-after="150" :disabled="!railNarrow">
            <router-link
              :to="{ name: 'workbench-load-reports', params: { id: navProjectRef } }"
              class="nav-item"
              :class="{ active: route.name === 'workbench-load-reports' && !manualVisible }"
              :aria-label="t('shell.nav.loadReports')"
            >
              <el-icon><DataLine /></el-icon><span>{{ t('shell.nav.loadReports') }}</span>
            </router-link>
          </el-tooltip>
          <el-tooltip v-if="!isProjectGuest" :content="t('shell.nav.aiWorkflow')" placement="right" :show-after="150" :disabled="!railNarrow">
            <router-link
              :to="{ name: 'workbench-ai-workflow', params: { id: navProjectRef } }"
              class="nav-item"
              :class="{ active: route.name === 'workbench-ai-workflow' && !manualVisible }"
              :aria-label="t('shell.nav.aiWorkflow')"
            >
              <el-icon><MagicStick /></el-icon><span>{{ t('shell.nav.aiWorkflow') }}</span>
            </router-link>
          </el-tooltip>
        </template>
        <div class="nav-group">{{ t('shell.nav.groupGlobal') }}</div>
        <el-tooltip :content="t('shell.nav.aiWorkflow')" placement="right" :show-after="150" :disabled="!railNarrow">
          <router-link to="/ai-workflow" class="nav-item" :class="{ active: route.name === 'ai-workflow' && !manualVisible }" :aria-label="t('shell.nav.aiWorkflow')">
            <el-icon><MagicStick /></el-icon><span>{{ t('shell.nav.aiWorkflow') }}</span>
          </router-link>
        </el-tooltip>
        <el-tooltip :content="t('shell.nav.audit')" placement="right" :show-after="150" :disabled="!railNarrow">
          <router-link to="/audit" class="nav-item" :class="{ active: activeMenu.startsWith('/audit') && !manualVisible }" :aria-label="t('shell.nav.audit')">
            <el-icon><Audit /></el-icon><span>{{ t('shell.nav.audit') }}</span>
          </router-link>
        </el-tooltip>
        <el-tooltip
          v-if="authStore.user?.is_admin"
          :content="t('shell.nav.users')"
          placement="right"
          :show-after="150"
          :disabled="!railNarrow"
        >
          <router-link
            to="/users"
            class="nav-item"
            :class="{ active: activeMenu.startsWith('/users') && !manualVisible }"
            :aria-label="t('shell.nav.users')"
          >
            <el-icon><User /></el-icon><span>{{ t('shell.nav.users') }}</span>
          </router-link>
        </el-tooltip>
        <el-tooltip
          v-if="authStore.user?.is_admin"
          :content="t('shell.nav.system')"
          placement="right"
          :show-after="150"
          :disabled="!railNarrow"
        >
          <router-link
            to="/settings"
            class="nav-item"
            :class="{ active: activeMenu.startsWith('/settings') && !manualVisible }"
            :aria-label="t('shell.nav.system')"
          >
            <el-icon><Operation /></el-icon><span>{{ t('shell.nav.system') }}</span>
          </router-link>
        </el-tooltip>
        <el-tooltip :content="t('shell.nav.manual')" placement="right" :show-after="150" :disabled="!railNarrow">
          <button class="nav-item nav-btn" :class="{ active: manualVisible }" :aria-label="t('shell.nav.manual')" @click="manual.open('')">
            <el-icon><Reading /></el-icon><span>{{ t('shell.nav.manual') }}</span>
          </button>
        </el-tooltip>
      </nav>

      <div class="rail-collapse">
        <!-- 底部只有悬停开关一个语义：展开态是整行形态，收起窄栏态是小图标形态 -->
        <el-tooltip :content="railHoverPeek ? t('shell.rail.hoverOn') : t('shell.rail.hoverOff')" placement="right" :show-after="150">
        <!-- ⚠️ 判据用 railNarrow 而不是 collapsed：窄栏**外观**由 railNarrow 驱动
             （.app-shell 的 is-collapsed 类绑的是它，含 isRailForcedNarrow —— 视口
             <960 时强制窄），而按钮形态原先看 collapsed。用户手动设过「悬停：关」
             后 collapsed 恒为 false，窄视口下就会出现「外观已是 64px 窄栏、按钮还是
             整行形态」——「悬停：开/关」几个字塞进 64px 栏里被裁成一团。
             两边用同一个标志，形态才跟得上一致。 -->
        <button
          v-if="!railNarrow"
          class="collapse-btn"
          :aria-label="t('shell.rail.hoverToggleAria')"
          :aria-expanded="true"
          @click="toggleRailHoverPeek"
        >
          <el-icon><Fold /></el-icon>
          <span>{{ t('shell.rail.hoverRow', { state: railHoverPeek ? t('shell.rail.hoverStateOn') : t('shell.rail.hoverStateOff') }) }}</span>
        </button>
        <button
          v-else
          class="mp-pane-toggle"
          :class="{ 'is-on': railHoverPeek }"
          :aria-label="t('shell.rail.hoverToggleAria')"
          @click="toggleRailHoverPeek"
        >
          <el-icon><Expand /></el-icon>
        </button>
        </el-tooltip>
      </div>

      <div class="rail-user">
        <el-tooltip :content="userDisplayName" placement="right" :show-after="150" :disabled="!railNarrow">
          <el-dropdown @command="handleMenuCmd" @visible-change="userDropdownVisible = $event" trigger="click" placement="top-start" popper-class="user-dropdown">
            <span class="user-trigger" :class="{ 'is-open': userDropdownVisible }">
            <span class="user-avatar">
              <img v-if="avatarSrc" :src="avatarSrc" alt="" class="user-avatar-img" />
              <template v-else>{{ initial }}</template>
            </span>
            <span class="user-meta">
              <span class="user-name">{{ userDisplayName }}</span>
              <span class="user-role">{{ authStore.user?.is_admin ? t('shell.user.admin') : t('shell.user.member') }}</span>
            </span>
            <el-icon class="arrow-icon"><arrow-down /></el-icon>
          </span>
          <template #dropdown>
            <el-dropdown-menu>
              <el-dropdown-item command="preferences">
                <el-icon><User /></el-icon><span>{{ t('shell.user.center') }}</span>
              </el-dropdown-item>
              <el-dropdown-item command="logout" divided>
                <el-icon><SwitchButton /></el-icon><span>{{ t('shell.user.logout') }}</span>
              </el-dropdown-item>
            </el-dropdown-menu>
          </template>
          </el-dropdown>
        </el-tooltip>
      </div>
    </aside>

    <!-- 主内容区 -->
    <main class="app-main">
      <slot />
    </main>

    <!-- 修改密码 -->
    <el-dialog
      v-model="pwdVisible"
      :title="pwdForced ? t('shell.password.forcedTitle') : t('shell.password.title')"
      width="420px"
      :close-on-click-modal="!pwdForced"
      :close-on-press-escape="!pwdForced"
      :show-close="!pwdForced"
    >
      <!-- v-if：每次打开重建，避免上次输入残留（原 openPwdDialog 的重置职责） -->
      <password-change-form v-if="pwdVisible" ref="pwdFormRef" @saved="onPwdSaved" />
      <template #footer>
        <el-button v-if="!pwdForced" @click="pwdVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
        <el-button type="primary" :loading="pwdFormRef?.loading ?? false" @click="onChangePassword" :icon="Check">{{ t('common.action.submit') }}</el-button>
      </template>
    </el-dialog>

  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { Api, ArrowDown, Assets, Audit, BrandMark, Check, Close, Coin, Collection, Connection, CopyDocument, DataLine, Expand, Fold, Grid, Logs, MagicStick, Operation, Reading, Setting, SwitchButton, TrendCharts, User } from '@/components/icons'
import PasswordChangeForm from '@/components/PasswordChangeForm.vue'
import { useAvatarUrl } from '@/composables/useAvatarUrl'
import { useAuthStore } from '@/stores/auth'
import { useManualStore } from '@/stores/manual'
import { getMyRole, type Project } from '@/api/projects'
import { invalidateProjectCache, loadProjectShared } from '@/utils/projectLoader'
import { invalidateBankVars } from '@/utils/bankVarNames'
import { isProjectGuest as isGuestRole, type ProjectRoleState } from '@/utils/guestAccess'
import {
  clearRailPeekTimer,
  clearRailProjectCache,
  clearRailRoleCache,
  ensureRailPointerTracking,
  railPeekOpen,
  RAIL_PEEK_CLOSE_DELAY,
  RAIL_PEEK_OPEN_DELAY,
  readRailProjectCache,
  readRailRoleCache,
  resetRailRuntime,
  scheduleRailPeek,
  writeRailProjectCache,
  writeRailRoleCache,
} from '@/utils/railRuntime'
import GlobalSearch from '@/components/GlobalSearch.vue'
import { copyToClipboard } from '@/utils/clipboard'
import { clearSelection, readSelection } from '@/utils/workbenchMemory'
import {
  deletedResourceIds,
  onAssistantApplied,
  shouldRefreshProjectDetail,
} from '@/utils/assistantApplied'

const route = useRoute()
const router = useRouter()
const authStore = useAuthStore()
const { t } = useI18n()
const userDropdownVisible = ref(false)

/* ---------- 侧栏展开 / 收起（偏好持久化到 localStorage） ---------- */
const COLLAPSED_KEY = 'simmock.rail.collapsed.v2'
const RAIL_PEEK_KEY = 'simmock.rail.hover-peek.v2'
function readRailHoverPref(): boolean {
  try {
    const raw = localStorage.getItem(RAIL_PEEK_KEY)
    return raw === null ? false : raw === '1'
  } catch { return false }
}
function readCollapsedPref(): boolean {
  try {
    const saved = localStorage.getItem(COLLAPSED_KEY)
    if (saved !== null) return saved === '1'
    // 无历史偏好：悬停默认关闭，宽屏默认全部展开；
    // 仅窄屏（<960px）默认收起
    if (readRailHoverPref()) return true
    return window.innerWidth < 960
  } catch {
    return false
  }
}
const collapsed = ref(readCollapsedPref())

/**
 * 侧栏收起态跟随视口宽度。
 *
 * 缺陷：`readCollapsedPref()` 里的 `innerWidth < 960` **只在 mount 求值一次**，
 * 本组件此前没有任何 resize / matchMedia 监听。于是「宽屏加载 → 拖窄窗口」
 * 这条路径上侧栏赖在 232px 不收，内容区被压到 78px：资源库查询栏的输入框
 * 只剩 9.5~36.5px、字段 label 被裁成半个字、「删除选中」被裁一半，且文档
 * 没有横向滚动条 → 被裁部分点不到（实测 10 个控件出界）。
 * 同宽度**冷加载**是正常的，所以只有缩放窗口 / 分屏 / 停靠 DevTools / 旋转
 * 平板会中招 —— 也正因为冷加载正常，这个问题在按宽度冷加载的测试里看不见。
 *
 * ⚠️ 只在用户**没有手动偏好**时同步：COLLAPSED_KEY 一旦有值，说明用户亲手
 * 点过展开/收起（toggleRailHoverPeek 也会写它）。此时窗口缩放就强行改侧栏，
 * 等于把自动行为盖到用户的选择上 —— 那种"我明明展开了又一缩就没了"更糟。
 * 悬停模式开着时同样已有 COLLAPSED_KEY，天然走不到这里。
 *
 * 与 WorkbenchView 的 onWindowResize同一模式：
 * 原生 resize 监听 + 卸载时 removeEventListener。
 */
const RAIL_AUTO_BREAKPOINT = 960
/** 窄屏强制收侧栏的开关（见 railNarrow 的注释）。跟着视口宽度实时更新。 */
const isRailForcedNarrow = ref(
  typeof window === 'undefined' ? false : window.innerWidth < RAIL_AUTO_BREAKPOINT,
)
/** 与 onWindowResize 分开：那个管「无手动偏好时自动收」，这个管「窄屏一律收」，
 *  两件事触发条件不同，合成一个会互相干扰。 */
function onRailForcedNarrowResize() {
  isRailForcedNarrow.value = window.innerWidth < RAIL_AUTO_BREAKPOINT
}
function onWindowResize() {
  let saved = null
  try { saved = localStorage.getItem(COLLAPSED_KEY) } catch { /* ignore */ }
  if (saved !== null) return
  const shouldCollapse = window.innerWidth < RAIL_AUTO_BREAKPOINT
  if (shouldCollapse !== collapsed.value) collapsed.value = shouldCollapse
}
onMounted(() => { window.addEventListener('resize', onWindowResize) })
onMounted(() => { window.addEventListener('resize', onRailForcedNarrowResize) })
onUnmounted(() => { window.removeEventListener('resize', onWindowResize) })
onUnmounted(() => { window.removeEventListener('resize', onRailForcedNarrowResize) })
/**
 * 悬停开关翻转 + 配套默认态（无条件执行）：
 * OFF→ON：先收起进悬停模式（否则展开态下悬停感应区不存在，机制永远触发不了）；
 * ON→OFF：先展开进手动模式。
 * 配套态会写偏好，等同于用户亲手点了一次收起/展开。
 */
/** 底部悬停开关即总控：开=收起进悬停，关=固定展开（无条件配套显隐）。 */
function toggleRailHoverPeek() {
  railHoverPeek.value = !railHoverPeek.value
  try {
    localStorage.setItem(RAIL_PEEK_KEY, railHoverPeek.value ? '1' : '0')
  } catch { /* ignore */ }
  clearRailPeekTimer()
  // 防御：切到手动展开（悬停关）时，模块级预览态可能因竞态残留为 true；
  // 不清掉的话 rail 会顶着 232px 的展开外观挤住内容（手动模式没有收回路径）。
  railPeekOpen.value = false
  collapsed.value = railHoverPeek.value
  try {
    localStorage.setItem(COLLAPSED_KEY, collapsed.value ? '1' : '0')
  } catch { /* ignore */ }
}

/**
 * 全局菜单悬停预览展开/收回。
 *
 * 收起窄栏本身就是感应区，悬停 150ms 自动展开，移出 300ms 自动收回。
 * rail 是 fixed 浮层，.app-shell 的左边距只由常驻状态决定，预览不改它
 * （旧 flex 流内 width 过渡曾逐帧挤压内容，实测 main.x 扫过 14 个中间值）。
 * ⚠️ 预览是**临时状态**，绝不写 COLLAPSED_KEY：旧实现把展开/收起都写盘，
 * 用户只是把鼠标扫过左栏，常驻偏好就被改写了。
 */
const railHoverPeek = ref(readRailHoverPref())
/*
 * 预览展开态存在 utils/railRuntime（模块级 railPeekOpen）：
 * 点菜单会以 route.path 为 key 重建 AppShell；若它是局部 ref，鼠标还停在
 * rail 上时预览就被收起，rail 会在指针下方闪缩一次。
 * ⚠️ 开/收定时器与指针安全网也在 railRuntime（模块级）：点菜单重挂后指针
 * 脱离旧 rail，浏览器不会对已脱离元素补发 mouseleave，onRailLeave 永远
 * 不执行 —— 没有安全网 rail 就永久卡在 232px。
 * 定时器必须模块级：mouseleave 在旧实例上挂起的 300ms 收回定时器若随组件
 * 卸载被清掉，railPeekOpen（模块级）同样无人收。
 */
/* 防御：悬停模式关闭 / 未常驻收起时，不允许残留的预览态把 rail 撑开 */
if (!railHoverPeek.value || !collapsed.value) railPeekOpen.value = false
/* 预览时序常量由 railRuntime 导出（AppShell 与指针安全网共用，避免漂移） */
/** 布局窄栏：用户偏好或视口强制。决定主内容左边距，不随悬停预览变化。 */
const railLayoutNarrow = computed(() => collapsed.value || isRailForcedNarrow.value)
/** 视觉窄栏：布局窄栏且不在预览中。决定文字隐藏 / 图标形态 / tooltip。 */
const railNarrow = computed(() => railLayoutNarrow.value && !railPeekOpen.value)
function canRailPeek(): boolean {
  return railHoverPeek.value && collapsed.value
}
function onRailEnter() {
  if (!canRailPeek()) return
  scheduleRailPeek(() => {
    if (!canRailPeek()) return
    railPeekOpen.value = true
  }, RAIL_PEEK_OPEN_DELAY)
}
function onRailLeave() {
  clearRailPeekTimer()
  // 只在悬停模式下自动收回；固定展开（悬停关）没有可收回的预览
  if (!railHoverPeek.value || !railPeekOpen.value) return
  scheduleRailPeek(() => {
    railPeekOpen.value = false
  }, RAIL_PEEK_CLOSE_DELAY)
}
/* 收回安全网：重挂后 mouseleave 不补发时的兜底（见 railRuntime 注释） */
ensureRailPointerTracking()

// 高亮当前菜单
const activeMenu = computed(() => route.path)

/**
 * 全局用户手册：抽屉与 openManual 的注入都在 App.vue（登录后任何页面都能开，
 * 包括不经过 AppShell 的助手面板）。这里只读 visible 做导航高亮与侧栏收起判断。
 */
const manual = useManualStore()
const manualVisible = computed(() => manual.visible)

/**
 * 当前项目上下文（粘性）：
 * 项目内路由（/projects/:id/*）→ 取路由 id，并记为"上次项目"；
 * 项目列表 / / 用户等全局页 → 回退"上次项目"，项目卡与项目分组保留，
 * 点工作台/日志/设置可直接回去；只有选中别的项目才会替换记忆。
 */
const LAST_PROJECT_KEY = 'simmock.rail.lastProject'
const routeProjectId = computed(() => {
  const id = Number(route.params.id)
  return Number.isFinite(id) && id > 0 ? id : null
})
function readLastProject(): number | null {
  try {
    const id = Number(localStorage.getItem(LAST_PROJECT_KEY))
    return Number.isFinite(id) && id > 0 ? id : null
  } catch {
    return null
  }
}
const rememberedProjectId = ref<number | null>(readLastProject())
watch(
  routeProjectId,
  (id) => {
    if (!id) return
    rememberedProjectId.value = id
    try {
      localStorage.setItem(LAST_PROJECT_KEY, String(id))
    } catch {
      /* 无痕模式等写失败可忽略 */
    }
  },
  { immediate: true },
)
function clearLastProject() {
  rememberedProjectId.value = null
  try {
    localStorage.removeItem(LAST_PROJECT_KEY)
  } catch {
    /* 忽略 */
  }
}
const currentProjectId = computed(() => routeProjectId.value ?? rememberedProjectId.value)
const navProjectRef = computed(() =>
  String(route.params.id ?? '').trim() ||
  (currentProjectId.value != null ? String(currentProjectId.value) : ''),
)

/**
 * 侧栏「工作台」的目标：**带上上次看的接口与响应模板**，而不是固定回空态。
 *
 * 从资源库/调用日志切回来时，若回 `workbench-home` 就等于把刚才那张卡片丢了。
 * 那两个值在切走时已记进 workbench 记忆（由 ApiDetailView 写，见
 * `utils/workbenchMemory.ts`），这里读回来拼成路由对象；没有记录时退回
 * `workbench-home`（安全的一侧）。
 *
 * 用 `computed` 而非 `:to` 内联对象：`:to` 传新对象时 router 每次都当新
 * location 比较，内联会制造多余导航与重复点击态。
 */
const workbenchTarget = computed(() => {
  // ⚠️ **必须显式依赖 `route.fullPath`**。记忆存在 localStorage 里，那是
  // **非响应式**来源；本组件又比 ApiDetailView 先挂载，所以挂载那一刻记忆
  // 还没写。若只依赖 `currentProjectId`，这个 computed 只算一次就把
  // 「空态目标」缓存住，之后永不重算 —— 表现正是「记忆写了但点工作台仍回空态」。
  // 挂上路由后：只要发生导航（含从资源库/日志切回来）就会重算，此时记忆已在。
  void route.fullPath
  const id = currentProjectId.value
  if (id == null) return { name: 'workbench-home' }
  const sel = readSelection(id)
  if (!sel) return { name: 'workbench-home', params: { id } }
  return {
    name: 'workbench-api',
    params: { id, apiId: sel.apiId },
    // 有具体模板才带 ?exampleId=，否则让详情页走「默认模板」那条路
    ...(sel.exampleId != null ? { query: { exampleId: String(sel.exampleId) } } : {}),
  }
})

const isProjectsRoot = computed(() => route.name === 'projects')
const inWorkbench = computed(() => {
  const n = route.name as string | undefined
  return n === 'workbench-home' || n === 'workbench-api'
})

/**
 * 当前项目信息（供项目卡展示），切项目时重拉。
 *
 * 初始值与重挂后的第一帧都先读跨挂载快照：App.vue 的 router-view 以
 * route.path 为 key，点菜单会整棵重建 AppShell；若首帧固定为 null，项目卡
 * 会显示「加载中」且端点行消失（矮 24px），下方菜单整体上跳再落回。
 * 快照键带项目 id，切换项目仍会回到占位态（高度由模板里的占位行锁住）。
 */
const project = ref<Project | null>(readRailProjectCache(currentProjectId.value))
let appShellUnmounted = false
let projectRefreshSeq = 0
let stopAssistantApplied: (() => void) | null = null
onMounted(() => {
  stopAssistantApplied = onAssistantApplied((detail) => {
    // 即使 ExampleEditor / ProjectVarsView 都未挂载，bank_variable 写完也要清共享名册缓存。
    if (detail.resource_kind === 'bank_variable' && detail.action !== 'prefill') {
      if (detail.project_id != null) invalidateBankVars(detail.project_id)
      return
    }
    if (detail.resource_kind === 'project' && detail.action === 'delete') {
      const deletedIds = deletedResourceIds(detail)
      for (const delId of deletedIds) {
        invalidateProjectCache(delId)
        clearRailProjectCache(delId)
        clearRailRoleCache(delId)
        clearSelection(delId)
      }
      if (rememberedProjectId.value != null && deletedIds.includes(rememberedProjectId.value)) {
        clearLastProject()
      }
      if (currentProjectId.value != null && deletedIds.includes(currentProjectId.value)) {
        projectRefreshSeq += 1
        project.value = null
        projectRole.value = null
      }
      if (routeProjectId.value != null && deletedIds.includes(routeProjectId.value)) {
        ElMessage.warning(t('projects.settings.assistantDeleted'))
        // 推迟到微任务再跳：让 ApiDetailView 等同轮同步监听先置 bypassDirtyLeaveGuard，
        // 否则有未保存修改的详情页会被脏确认框拦死在已删项目上。
        queueMicrotask(() => {
          if (appShellUnmounted) return
          void router.replace({ name: 'projects' }).catch(() => {})
        })
      }
      return
    }
    const targetId = currentProjectId.value
    if (targetId != null && shouldRefreshProjectDetail(detail, targetId)) {
      const seq = ++projectRefreshSeq
      invalidateProjectCache(targetId)
      void loadProjectShared(targetId, { force: true })
        .then((data) => {
          if (appShellUnmounted || seq !== projectRefreshSeq || currentProjectId.value !== targetId) return
          project.value = data
          writeRailProjectCache(targetId, data)
        })
        .catch(() => {})
    }
  })
})
onUnmounted(() => {
  appShellUnmounted = true
  projectRefreshSeq += 1
  stopAssistantApplied?.()
  stopAssistantApplied = null
})
watch(
  currentProjectId,
  async (id) => {
    projectRefreshSeq += 1
    if (!id) {
      project.value = null
      return
    }
    project.value = readRailProjectCache(id)
    try {
      const data = await loadProjectShared(id)
      // 旧响应防串：快速切项目时，A 的响应不能盖掉 B 的卡片
      if (currentProjectId.value !== id) return
      project.value = data
      writeRailProjectCache(id, data)
    } catch {
      // 路由指定的项目：拦截器已提示，卡片保持"加载中"；
      // 记忆回退的项目：可能已被删除/无权限，清掉记忆避免幽灵卡片
      // （下次进入真实项目路由会自动重记，自愈）。
      if (routeProjectId.value !== id) clearLastProject()
    }
  },
  { immediate: true },
)

/**
 * 当前项目角色（切项目重拉；带 pid 防旧响应）。失败 fail-open：菜单不隐藏。
 * 访客（public 项目非成员）只保留工作台 —— 其余入口后端都是 member-only。
 */
const projectRole = ref<ProjectRoleState | null>(readRailRoleCache(currentProjectId.value))
watch(
  currentProjectId,
  async (id) => {
    if (!id) { projectRole.value = null; return }
    // 重挂时先用快照：否则访客的 member-only 菜单会先出现、再消失，右侧同样跳
    const cached = readRailRoleCache(id)
    if (cached) projectRole.value = cached
    try {
      const { data } = await getMyRole(id)
      if (currentProjectId.value !== id) return
      const next: ProjectRoleState = { pid: id, ...data }
      projectRole.value = next
      writeRailRoleCache(id, next)
    } catch {
      if (currentProjectId.value === id) {
        projectRole.value = null
        clearRailRoleCache(id)
      }
    }
  },
  { immediate: true },
)
const isProjectGuest = computed(() =>
  isGuestRole(projectRole.value, currentProjectId.value),
)

function goWorkbench() {
  if (currentProjectId.value) {
    router.push({ name: 'workbench-home', params: { id: currentProjectId.value } })
  }
}

/** 当前项目的 Mock 根地址。用 `location.origin` 而非写死 5173 —— 生产部署时
 *  前端与 /mock 同源，同一个地址拿来就能用（dev 下 /mock 已由 Vite 代理到 8000）。 */
const mockEndpoint = computed(() =>
  project.value ? `${location.origin}/mock/${project.value.code}` : '',
)

async function copyEndpoint() {
  if (!mockEndpoint.value) return
  try {
    await copyToClipboard(mockEndpoint.value)
    ElMessage.success(t('common.copy.success'))
  } catch {
    // copyToClipboard 只在两种剪贴板通道都不可用时才抛；这时让用户自己选文本
    ElMessage.error(t('common.copy.failed'))
  }
}

// 显示名：昵称优先，未设置/旧数据回退账号名
const userDisplayName = computed(
  () => authStore.user?.display_name || authStore.user?.username || t('shell.user.fallback'),
)

// 用户名首字母（中英文均支持），用于头像圆点
const initial = computed(() => {
  const name = authStore.user?.display_name || authStore.user?.username || ''
  return name ? name.slice(0, 1).toUpperCase() : 'U'
})

async function handleMenuCmd(cmd: string) {
  if (cmd === 'logout') {
    // 登出清所有 simmock 前缀键（含「记住我」保存的用户名、UI 状态与语言偏好，
    // 见 utils/logoutSweep.ts 的裁决记录）——换号彻底干净。clearLastProject 与
    // 清理函数前缀重叠，保留为显式兜底，防止将来前缀调整漏清「上次项目」落点。
    // 模块级快照不落 storage，logoutSweep 清不到，必须显式重置（否则下一个
    // 账号重挂 AppShell 时会先看到上一个账号的项目名 / 角色菜单）。
    clearLastProject()
    resetRailRuntime()
    authStore.logout()
  }
  else if (cmd === 'preferences') router.push('/preferences')
}

/* 头像：受保护端点要 Bearer，必须取 Blob（见 useAvatarUrl 注释） */
const { src: avatarSrc } = useAvatarUrl(() => authStore.user?.avatar_url)

/* ---------- 修改密码 dialog（仅保留「强制改密」这一条路径；主动改密在个人中心） ---------- */
const pwdVisible = ref(false)
/** 被强制改密（新建/重置后首登）：弹窗不可关闭，改完才放行 */
const pwdForced = ref(false)
const pwdFormRef = ref<InstanceType<typeof PasswordChangeForm> | null>(null)
function openPwdDialog(forced = false) {
  pwdForced.value = forced
  pwdVisible.value = true
}
watch(
  () => authStore.user?.must_change_password,
  (v) => { if (v) openPwdDialog(true) },
  { immediate: true },
)
function onChangePassword() {
  void pwdFormRef.value?.submit()
}

async function onPwdSaved() {
  pwdVisible.value = false
  pwdForced.value = false
  await authStore.fetchUser()
}
</script>

<style scoped>
.app-shell {
  min-height: 100vh;
  display: flex;
  align-items: stretch;
  /* 左边距 = 侧栏**常驻**宽度（展开 232 / 窄栏 64）。rail 用 fixed 脱离文档流，
     主内容位置只跟这个值走；悬停预览不改它 → 内容区不参与逐帧重排。 */
  padding-left: 232px;
  transition: padding-left 220ms ease;
}
.app-shell.is-rail-layout-narrow {
  padding-left: 64px;
}

/* ---------- 左侧 rail ---------- */
.app-rail {
  /* border-box：width 就是含 1px 右边框的**外沿宽**，与 .app-shell 的
     padding-left 严格相等 —— 否则主内容会与侧栏边框重叠 1px。 */
  box-sizing: border-box;
  width: 232px;
  flex: none;
  background: var(--mp-color-bg-card);
  border-right: 1px solid var(--mp-color-border);
  display: flex;
  flex-direction: column;
  /* fixed 占位：width 过渡只影响侧栏自身，不再挤压 .app-main。
     sticky 时代 rail 参与 flex，宽度每帧变化都推着内容区左右扫。 */
  position: fixed;
  left: 0;
  top: 0;
  z-index: 40;
  height: 100vh;
  overflow: hidden;
  transition: width 220ms ease;
}
.app-shell.is-collapsed .app-rail {
  width: 64px;
}
/* 悬停预览：只让侧栏自己从 64 滑到 232（浮层），主内容位置不变。
   阴影只在预览态出现，表达「这是盖在内容上的临时层」。 */
.app-shell.is-peeking .app-rail {
  box-shadow: 8px 0 24px rgba(15, 23, 42, 0.14);
}

.rail-brand {
  height: 56px;
  flex: none;
  display: flex;
  align-items: center;
  padding: 0 16px;
  border-bottom: 1px solid var(--mp-color-border-light);
}

/* 左：品牌（04 薄雾双调 BrandMark：固定墨底 + 纸白 M，与 favicon 同一资产口径，
 * 不随主题反转；右侧产品名 + 英文副标题；品牌是身份标识，hover 无背景变化、无选中样式） */
.rail-brand .logo-link {
  display: flex;
  align-items: center;
  gap: 10px;
  color: var(--mp-color-text-primary);
  text-decoration: none;
  border-radius: var(--mp-radius-md);
}
.rail-brand .logo-link:hover {
  background: none;
}
.logo-mark {
  width: 28px;
  height: 28px;
  flex: none;
  color: var(--mp-color-text-primary);
}
.logo-text {
  font-size: 14px;
  font-weight: 700;
  letter-spacing: -0.01em;
  line-height: 1.25;
  white-space: nowrap;
}

/* 当前项目卡：点回工作台（对齐截图：12px 大圆角 + 绿点 + 项目名/编码两行 + 浅绿胶囊） */
/*
 * 项目卡 + Mock 端点共用的外框。
 * 边框 / 圆角 / 底色只在这一处定义，里面两行都是"无边"的整宽按钮
 * 一个外框两个热区，视觉是一块、交互仍是两个独立动作。
 */
.proj-box {
  margin: 12px 12px 4px;
  width: calc(100% - 24px);
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-md);
  background: var(--mp-color-bg-page);
  overflow: hidden;
  transition: border-color 150ms ease, box-shadow 150ms ease;
}
.proj-box:hover {
  border-color: var(--mp-color-border-strong);
  box-shadow: var(--mp-shadow-sm);
}
.proj-card {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 9px 10px;
  width: 100%;
  border: none;
  border-radius: 0;
  background: transparent;
  text-align: left;
  cursor: pointer;
  font: inherit;
  transition: background 150ms ease;
}
.proj-card:hover {
  background: var(--mp-color-bg-soft);
}
.proj-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--mp-color-success);
  flex: none;
}
.proj-meta {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
}
.proj-name {
  font-size: 13px;
  font-weight: 700;
  line-height: 1.3;
  color: var(--mp-color-text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.proj-sub {
  font-size: 11px;
  color: var(--mp-color-text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
/* 可见性胶囊（对齐原型 pill-green：success-soft 底 + 深绿字 + 满圆角） */
.proj-vis {
  flex: none;
  font-size: 12px;
  font-weight: 600;
  padding: 2px 9px;
  border-radius: 999px;
  white-space: nowrap;
  background: var(--mp-color-success-soft);
  color: #15803d;
}
.proj-vis.is-private {
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-regular);
}

/* Mock 端点：等宽 + 次级色，是"可读的正文"不是占位符（--mp-color-text-placeholder
   在白底上只有 2.56:1，那是给 input placeholder 用的）。 */
/*
 * 端点行：外框内的第二行，靠一条细线和大卡分开 —— 不再有自己的边框/圆角，
 * 否则就是一个框里套一个框。
 */
.proj-endpoint {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 5px 10px;
  /* border-box：width:100% 含左右 padding，端点行正好填满 .proj-box 内宽。
     与 .nav-item 同一约定；content-box 下 100% 只算内容盒，右侧会被
     overflow:hidden 裁掉（复制图标直接消失）。 */
  box-sizing: border-box;
  width: 100%;
  border: none;
  border-top: 1px solid var(--mp-color-border-light);
  border-radius: 0;
  /*
   * 原来是 bg-soft 浅灰底，和上半行
   * （bg-page 白）在同一个框里形成两块色差 —— 框是要"合"的，色块却又"分"了。
   * 统一成透明（= 外框底色），两行只靠那条分隔线和字号/颜色区分。
   * hover 才给浅灰：那是交互反馈，不是版面色块。
   */
  background: transparent;
  cursor: pointer;
  font: inherit;
  text-align: left;
  min-width: 0;
  transition: background 150ms ease, color 150ms ease;
}
.proj-endpoint:hover {
  background: var(--mp-color-bg-soft);
}
/* 加载占位行：沿用 .proj-endpoint 的 padding / border / 字体，只去掉交互，
   让项目卡在异步数据到达前后保持同一高度（写死 px 会在字体缩放时失配）。
   ⚠️ 这里不要再写 height / padding / font-size —— 任何一条都会让占位与
   真实行脱钩，菜单仍会跳。守卫见 scripts/rail-layout-stability.test.mts。 */
.proj-endpoint.is-placeholder {
  pointer-events: none;
  cursor: default;
}
.proj-endpoint.is-placeholder .pe-url {
  /* 不用 --mp-color-text-placeholder：那档在白底上只有 2.56:1，是给 input
     占位符的，守卫禁止当正文/辅助色（scripts/chip-contrast.test.mts §4）。 */
  color: var(--mp-color-text-secondary);
}
.proj-endpoint.is-placeholder .pe-icon {
  visibility: hidden;
}
.pe-url {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11px;
  color: var(--mp-color-text-secondary);
}
.pe-icon {
  flex: none;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
.proj-endpoint:hover .pe-url,
.proj-endpoint:hover .pe-icon {
  color: var(--mp-color-primary);
}

/* 分组导航 */
.rail-nav {
  flex: 1;
  overflow-y: auto;
  overflow-x: hidden;
  padding: 8px;
}
.nav-group {
  font-size: 11px;
  font-weight: 600;
  color: var(--mp-color-text-secondary);
  text-transform: uppercase;
  letter-spacing: 0.06em;
  padding: 12px 10px 6px;
}
.nav-item {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  /* ⚠️ border-box 是承重的：默认 content-box 下 `width:100%` 只算内容盒，
     再加上左右各 10px padding，实测项宽 236px、右边界超出 233px 的侧栏 11px
     （.app-rail 是 overflow:hidden，多出的部分被直接裁掉，选中态的蓝色底框
     右边被切一刀）。加上这条后项宽 = 侧栏内容宽，两态都不会溢出。 */
  box-sizing: border-box;
  padding: 8px 10px;
  border-radius: var(--mp-radius-md);
  font-size: 14px;
  font-weight: 500;
  color: var(--mp-color-text-regular);
  text-decoration: none;
  transition: background 150ms ease, color 150ms ease;
}
.nav-item .el-icon {
  font-size: 17px;
  color: var(--mp-color-text-secondary);
}
.nav-item:hover {
  background: var(--mp-color-bg-soft);
}
.nav-item.active {
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-primary);
  font-weight: 600;
  box-shadow: inset 2px 0 0 var(--mp-color-text-primary);
}
.nav-item.active .el-icon {
  color: var(--mp-color-text-primary);
}
/* 手册入口是 button，需抹掉原生按钮样式以对齐 router-link 外观 */
button.nav-item {
  background: none;
  border: none;
  cursor: pointer;
  font-family: inherit;
  text-align: left;
}

/* 底部用户卡 */
.rail-user {
  padding: 8px;
  border-top: 1px solid var(--mp-color-border-light);
}
.rail-user .el-dropdown {
  width: 100%;
}

.user-trigger {
  cursor: pointer;
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  padding: 8px 10px;
  border-radius: var(--mp-radius-md);
  color: var(--mp-color-text-regular);
  user-select: none;
  transition: background 200ms ease;
}
.user-trigger:hover {
  background: var(--mp-color-bg-soft);
}
.user-trigger.is-open {
  background: var(--mp-color-primary-soft);
}
.user-avatar {
  width: 32px;
  height: 32px;
  flex: none;
  border-radius: 50%;
  background: var(--mp-color-primary-soft);
  color: var(--mp-color-primary);
  font-size: 13px;
  font-weight: 700;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border: 1px solid var(--mp-color-primary-soft);
  overflow: hidden;
}
.user-avatar-img {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
}
.user-meta {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  text-align: left;
}
.user-name {
  font-size: 13px;
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.user-role {
  font-size: 11px;
  color: var(--mp-color-text-secondary);
}
.arrow-icon {
  flex: none;
  font-size: 14px;
  color: var(--mp-color-text-secondary);
  transition: transform 200ms ease, color 200ms ease;
}
.user-trigger:hover .arrow-icon {
  color: var(--mp-color-text-secondary);
}
.user-trigger.is-open .arrow-icon {
  transform: rotate(180deg);
  color: var(--mp-color-primary);
}

/* 收起态：隐藏品牌文字 / 分组标题 / 导航文字 / 项目卡详情 / 用户信息，仅留图标 */
.app-shell.is-collapsed .rail-brand {
  padding: 0;
  justify-content: center;
}
.app-shell.is-collapsed .logo-text {
  display: none;
}
.app-shell.is-collapsed .proj-box {
  margin: 12px 10px 4px;
  width: calc(100% - 20px);
}
.app-shell.is-collapsed .proj-card {
  justify-content: center;
  /* 9px 与展开态 .proj-card 的上下 padding 一致 —— 垂直节奏不随收起跳变 */
  padding: 9px 0;
}
.app-shell.is-collapsed .proj-meta,
.app-shell.is-collapsed .proj-vis,
.app-shell.is-collapsed .proj-endpoint {
  display: none;
}
.app-shell.is-collapsed .rail-nav {
  padding: 8px 10px;
}
/*
 * ⚠️ 收起态的分组标签**不退场**，改成一条 1px 细分隔线。
 * 原先直接 display:none，11 个导航图标连成一片，「入口 / 当前项目 / 全局」
 * 「排版变样」主要就是这一处。留着一条等宽线，分组节奏在两态之间才对得上。
 * 左右内缩 14px（比 44px 图标盒再收 8px），让线比图标窄一圈，不像表格线。
 */
.app-shell.is-collapsed .nav-group {
  display: flex;
  height: 1px;
  margin: 8px 14px;
  padding: 0;
  background: var(--mp-color-border-light);
  font-size: 0;
  line-height: 0;
  color: transparent;
  overflow: hidden;
}
.app-shell.is-collapsed .nav-item {
  justify-content: center;
  /* 8px 与展开态 .nav-item 的上下 padding 一致 */
  padding: 8px 0;
}
.app-shell.is-collapsed .nav-item span {
  display: none;
}
.app-shell.is-collapsed .rail-user {
  padding: 8px 10px;
}
.app-shell.is-collapsed .user-trigger {
  justify-content: center;
  padding: 6px 0;
}
.app-shell.is-collapsed .user-meta,
.app-shell.is-collapsed .arrow-icon {
  display: none;
}

/* 底部收起区：展开态整行按钮，窄栏下竖排（展开图标+悬停开关） */
.rail-collapse {
  padding: 4px 8px 8px;
}
.rail-collapse .collapse-btn {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  width: 100%;
  padding: 8px 10px;
  border: 1px solid transparent;
  border-radius: var(--mp-radius-md);
  background: transparent;
  color: var(--mp-color-text-secondary);
  font: inherit;
  font-size: 13px;
  font-weight: 500;
  cursor: pointer;
  transition: background 150ms ease, color 150ms ease;
}
.rail-collapse .collapse-btn:hover {
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-regular);
}
.rail-collapse .collapse-btn .el-icon {
  font-size: 16px;
}
.app-shell.is-collapsed .rail-collapse {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 4px;
  padding: 4px 10px 8px;
}
.app-shell.is-collapsed .rail-collapse .collapse-btn.is-icon {
  width: auto;
  padding: 8px;
}
@media (prefers-reduced-motion: reduce) {
  .app-rail,
  .app-shell {
    transition: none;
  }
}

.app-main {
  flex: 1;
  box-sizing: border-box;
  min-width: 0;
  overflow-x: hidden;
  width: 100%;
  padding: 28px 32px 24px;
  /* 纵向 flex：内容短的视图（如工作台空态）可 flex:1 撑满剩余高度，
   * 不再依赖 calc(100vh - ...) 硬扣偏移 */
  display: flex;
  flex-direction: column;
}

</style>

<style>
/* 左下角用户菜单：圆角浮层 + 图标行 + 危险项（el-dropdown 挂载到 body，需全局样式） */
.user-dropdown.el-popper {
  border-radius: var(--mp-radius-lg) !important;
  border: 1px solid var(--mp-color-border) !important;
  box-shadow: 0 8px 24px rgba(15, 23, 42, 0.12), 0 2px 6px rgba(15, 23, 42, 0.08) !important;
  padding: 6px !important;
  overflow: hidden;
}
.user-dropdown .el-dropdown-menu {
  width: 200px !important;
  min-width: 200px !important;
  padding: 6px !important;
  border: none !important;
  box-shadow: none !important;
  background: var(--mp-color-bg-card) !important;
}
.user-dropdown .el-dropdown-menu__item {
  display: flex;
  align-items: center;
  gap: 9px;
  padding: 0 12px !important;
  margin: 0;
  border-radius: var(--mp-radius-md);
  font-size: 13.5px;
  font-weight: 500;
  line-height: 1.4;
  color: var(--mp-color-text-regular);
}
.user-dropdown .el-dropdown-menu__item .el-icon {
  font-size: 16px;
  color: var(--mp-color-text-secondary);
}
.user-dropdown .el-dropdown-menu__item:hover,
.user-dropdown .el-dropdown-menu__item:focus {
  background: var(--mp-color-primary-soft) !important;
  color: var(--mp-color-primary) !important;
}
.user-dropdown .el-dropdown-menu__item:hover .el-icon,
.user-dropdown .el-dropdown-menu__item:focus .el-icon {
  color: var(--mp-color-primary) !important;
}
/* divided 分隔线与 Element 默认的 margin 对齐 */
.user-dropdown .el-dropdown-menu__item--divided {
  margin-top: 6px !important;
  border-top: 1px solid var(--mp-color-border-light) !important;
}
.user-dropdown .el-dropdown-menu__item--divided::before {
  display: none !important;
}
</style>
