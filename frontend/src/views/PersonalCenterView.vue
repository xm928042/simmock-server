<!--
  个人中心（项目 C）：所有登录用户可访问（不挂 requiresAdmin）。

  三个 Tab：
    profile   头像 / 昵称 / 邮箱 / 改密（改密走弹窗；强制改密仍由 AppShell 兜底）
    ai        个人 AI 配置（复用 PersonalAiSettingsContent，惰性渲染）
    theme     代码区主题（点击即生效，无「保存偏好」空按钮）

  改密不再单独占 Tab：整页表单割裂，收进个人资料的按钮 + 弹窗。
-->
<template>
  <app-shell>
    <section ref="rootRef" class="personal-center set-page" :class="{ 'is-ai-tab': activeTab === 'ai' }">
      <header class="mp-page-head mp-sec pc-head">
        <div class="pc-title">
          <h1 class="mp-title">{{ t('preferences.title') }}</h1>
        </div>
      </header>

      <el-tabs v-model="activeTab" class="ss-tabs mp-card-tabs">
        <el-tab-pane :label="t('preferences.tabs.profile')" name="profile">
          <!-- 离开即卸载：切走再回来时草稿从当前用户重建，等价于「切换 Tab 清空」 -->
          <profile-tab v-if="activeTab === 'profile'" />
        </el-tab-pane>

        <!-- lazy：不打开这个 Tab 就不发 /ai/configs 请求 -->
        <el-tab-pane :label="t('preferences.tabs.ai')" name="ai" lazy>
          <personal-ai-settings-content />
        </el-tab-pane>

        <el-tab-pane :label="t('preferences.tabs.tokens')" name="tokens" lazy>
          <desktop-tokens-tab />
        </el-tab-pane>

        <el-tab-pane :label="t('preferences.tabs.theme')" name="theme">
          <theme-preference-tab />
        </el-tab-pane>
      </el-tabs>
    </section>
  </app-shell>
</template>

<script setup lang="ts">
import { nextTick, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRoute, useRouter } from 'vue-router'

import AppShell from '@/components/AppShell.vue'
import PersonalAiSettingsContent from '@/components/assistant/PersonalAiSettingsContent.vue'
import DesktopTokensTab from '@/components/preferences/DesktopTokensTab.vue'
import ProfileTab from '@/components/preferences/ProfileTab.vue'
import ThemePreferenceTab from '@/components/preferences/ThemePreferenceTab.vue'

const { t } = useI18n()
const route = useRoute()
const router = useRouter()

/** ?tab= 读取：数组取首个；只认 'ai'，其它值保持默认「个人资料」。 */
function queryTab(raw: unknown): string {
  return String(Array.isArray(raw) ? raw[0] ?? '' : raw ?? '')
}
function resolvedTab(raw: unknown): string {
  const q = queryTab(raw)
  if (q === 'ai' || q === 'tokens' || q === 'theme') return q
  return 'profile'
}
// 助手「去设置」直达 /preferences?tab=ai；同页 query 变化不重建组件，
// 另需 watcher 承接。
const activeTab = ref(resolvedTab(route.query.tab))
watch(() => route.query.tab, (raw) => {
  const q = queryTab(raw)
  if (q === 'ai' || q === 'tokens' || q === 'theme') activeTab.value = q
})
/*
 * 三个 Tab 共用一个 .el-tabs__content 滚动容器：不复位会串用上一个 Tab 的
 * 滚动位置。
 */
const rootRef = ref<HTMLElement | null>(null)
watch(activeTab, (tab) => {
  nextTick(() => {
    rootRef.value?.querySelector<HTMLElement>('.el-tabs__content')?.scrollTo({ top: 0 })
  })
  // 从指定 Tab 手动切走时清掉 ?tab=：否则刷新会被送回旧 Tab。
  const qt = queryTab(route.query.tab)
  if ((qt === 'ai' || qt === 'tokens' || qt === 'theme') && tab !== qt) {
    const { tab: _drop, ...rest } = route.query
    void router.replace({ query: rest })
  }
})
</script>

<style scoped>
/* 与系统设置同款外壳：.set-page 已提供外观，这里只补布局与容器查询基准。 */
.personal-center {
  flex: 1;
  display: flex;
  flex-direction: column;
  min-height: 0;
  /*
   * 52px = .app-main 上下 padding(28+24)，与 .mp-page / 系统设置同口径。
   * 三个 Tab 全部锁一屏：资料表单在小分辨率/高缩放
   * 下同样会撑高整页，统一由 Tab 内容区自身滚动。
   */
  max-height: calc(100vh - 52px);
  container-type: inline-size;
  container-name: pc-page;
}
.pc-head { flex: none; }

/* ---------- AI Tab：个人配置 + 系统授权配置同屏 ----------
   个人配置与系统授权配置上下排布。个人配置增多时，若沿用 .pa-list 的 52vh
   固定上限，两区相加会把授权区顶出首屏。因此 AI Tab 额外把 Tab 面板改成
   可收缩纵向 flex：个人列表让出高度、内部滚动，授权区始终留在屏内。
   根卡片与内容区的「锁一屏 + 内容滚动」是三个 Tab 共用的（见上）。 */
.personal-center .ss-tabs {
  flex: 1;
  flex-direction: column;
  min-height: 0;
}
.personal-center :deep(.el-tabs__content) {
  flex: 1;
  min-height: 0;
  /* 正常高度不滚；空态 / 极矮视口（如 200% 缩放）/ 高缩放下作为兜底，
     避免 overflow:hidden 把授权区裁成不可达。 */
  overflow-x: hidden;
  overflow-y: auto;
}
.personal-center.is-ai-tab :deep(.el-tab-pane) {
  height: 100%;
  display: flex;
  flex-direction: column;
  min-height: 0;
}
/*
 * 个人 + 系统授权合并为一个列表：不再有第二个授权区，
 * 列表作为唯一可收缩项吸收全部高度差额。有剩余时不拉伸，不够时缩到
 * 可用高度并内部滚；120px 下限保证极矮视口下列表不缩成 0。
 */
.personal-center.is-ai-tab :deep(.pa-list) {
  flex: 1 1 auto;
  min-height: 120px;
  max-height: none;
}
</style>
