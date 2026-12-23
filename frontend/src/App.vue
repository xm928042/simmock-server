<!--
  根组件 - router-view + 全局浮层。
  全局布局 (导航条 / 侧栏) 放到 components/AppShell.vue 里，由具体页面按需引用；
  这里只放**所有页面共用**的浮层：全局 AI 助手悬浮面板、用户手册抽屉。
  个人 AI 配置没有浮层入口，统一走个人中心（/preferences）的「AI 配置」Tab。
  AI 助手只在根组件挂载一次，切换页面时会话与任务面板保持连续。
-->
<template>
  <!-- 助手停靠时给页面让出右侧宽度（窄屏仍走悬浮层，见 dock 的媒体查询）。 -->
  <div class="app-view" :class="{ 'is-dock-open': dockOpen }">
    <!--
      顶层 key：同一工作台项目内切换不同接口/日志/变量/资源/统计时保留外层 WorkbenchView 与 AppShell
      不整棵销毁；跨项目（params.id 变化）或非工作台页面变化时按 path 重建实例。
    -->
    <router-view :key="topRouteKey" />
  </div>

  <AiAssistantDock v-if="showDock" />
  <!--
    手册抽屉：v-if 而非 v-show —— ManualDrawer 靠 visible 的 false→true 重新
    按 anchor 定位，常驻反而会丢定位（见 stores/manual.ts 的说明）。
  -->
  <ManualDrawer
    v-if="manual.visible"
    v-model:visible="manual.visible"
    :anchor="manual.anchor"
  />
</template>

<script setup lang="ts">
import { computed, defineAsyncComponent, provide, watch } from 'vue'
import { useRoute } from 'vue-router'

import { useAuthStore } from '@/stores/auth'
import { useAssistantStore } from '@/stores/assistant'
import { useManualStore } from '@/stores/manual'
import { beginProjectNav } from '@/utils/projectLoader'

const route = useRoute()
const manual = useManualStore()
const authStore = useAuthStore()
const assistant = useAssistantStore()

const AiAssistantDock = defineAsyncComponent({
  loader: () => import('@/components/assistant/AiAssistantDock.vue'),
  onError(err, _retry, fail) {
    console.warn('[App] AiAssistantDock chunk load failed', err)
    assistant.closeAssistant()
    fail()
  },
})
const ManualDrawer = defineAsyncComponent({
  loader: () => import('@/components/workbench/ManualDrawer.vue'),
  onError(err, _retry, fail) {
    console.warn('[App] ManualDrawer chunk load failed', err)
    manual.close()
    fail()
  },
})

const topRouteKey = computed(() => {
  const top = route.matched[0]
  if (top?.name === 'project-workbench') {
    return `project-workbench:${String(route.params.id ?? '')}`
  }
  return route.path
})

const showDock = computed(() => route.name !== 'login' && !!authStore.token)
const dockOpen = computed(() => showDock.value && assistant.open)

// 深层组件（HelpIcon / ExampleEditor）统一走这个注入键；
// 键名与三处 inject 逐字一致，守卫见 scripts/manual-provider.test.mts
provide('openManual', manual.open)

// 个人 AI 配置的入口统一在个人中心（/preferences 的「AI 配置」Tab）；
// 助手「去设置」直接路由到 ?tab=ai。守卫见 scripts/ai-assistant-dock.test.mts。

// 路由变化时自动关闭手册抽屉（迁移前在 AppShell，行为保持不变）
// 同时推进项目快照的导航纪元：上一页的 GET /projects/:id 结果立即作废，
// 新页面里 AppShell 与页面组件共享同一次请求（见 utils/projectLoader.ts）
watch(() => route.fullPath, () => {
  manual.close()
  beginProjectNav()
})

// Element Plus 的对话框/抽屉都 append 到 body，`.app-view` 的 padding 管不到它们；
// 停靠时给它们同样的右侧让位，否则弹出层的右上角关闭键会被 420px 的助手面板盖住。
watch(dockOpen, (open) => {
  document.body.classList.toggle('ai-dock-open', open)
}, { immediate: true })
</script>

<style>
/* 全局基础样式：去掉浏览器默认 margin，让页面占满视口 */
html, body, #app {
  margin: 0;
  padding: 0;
  height: 100%;
}
/* 助手停靠宽度 token 定义在 styles/theme.css 的 :root（单处真源）。 */
.app-view { min-height: 100vh; }
@media (min-width: 1100px) {
  .app-view.is-dock-open { padding-right: var(--ai-dock-width); }
  /* 弹层同样让位：否则右上角关闭键被助手面板盖住（body 是 append-to-body 的根）。 */
  body.ai-dock-open .el-overlay-dialog { padding-right: var(--ai-dock-width); box-sizing: border-box; }
  body.ai-dock-open .el-overlay-message-box { padding-right: var(--ai-dock-width); box-sizing: border-box; }
  body.ai-dock-open .el-overlay .el-drawer { right: var(--ai-dock-width); }
  /* 右上角通知与面板同侧：不偏移会被面板整块盖住，任务完成提示直接消失。 */
  body.ai-dock-open .el-notification { right: calc(var(--ai-dock-width) + 16px); }
}
/* 字体、颜色、背景由 styles/theme.css 统一接管，这里不再硬编码 */
</style>
