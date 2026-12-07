/**
 * 路由配置 + 鉴权守卫
 *
 * 规则：
 *   - 标记 meta.requiresAuth 的页面，未登录时跳转 /login
 *   - 已登录用户访问 /login 自动重定向到 /projects
 */
import { createRouter, createWebHistory } from 'vue-router'

import { useAuthStore } from '@/stores/auth'

const router = createRouter({
  history: createWebHistory(),
  routes: [
    {
      path: '/',
      redirect: '/projects',
    },
    {
      path: '/login',
      name: 'login',
      // 登录页用懒加载，避免主包过大
      component: () => import('@/views/LoginView.vue'),
    },
    {
      path: '/projects',
      name: 'projects',
      component: () => import('@/views/ProjectListView.vue'),
      meta: { requiresAuth: true },
    },
    {
      path: '/audit',
      name: 'audit',
      component: () => import('@/views/AuditLogsView.vue'),
      meta: { requiresAuth: true },
    },
    {
      path: '/ai-workflow',
      name: 'ai-workflow',
      component: () => import('@/views/AiWorkflowView.vue'),
      meta: { requiresAuth: true },
    },
    {
      // 用户管理：全局视图，仅管理员可访问（路由守卫里按 meta.requiresAdmin 校验）
      path: '/users',
      name: 'users',
      component: () => import('@/views/UserManagementView.vue'),
      meta: { requiresAuth: true, requiresAdmin: true },
    },
    {
      // 系统设置：全局配置项，仅管理员可访问
      path: '/settings',
      name: 'settings',
      component: () => import('@/views/SystemSettingsView.vue'),
      meta: { requiresAuth: true, requiresAdmin: true },
    },
    {
      // 个人中心：资料 / 改密 / AI 配置 / 主题偏好 —— 所有登录用户都可用
      path: '/preferences',
      name: 'preferences',
      component: () => import('@/views/PersonalCenterView.vue'),
      meta: { requiresAuth: true },
    },
    {
      path: '/projects/:id',
      name: 'project-settings',
      component: () => import('@/views/ProjectSettingsView.vue'),
      meta: { requiresAuth: true },
    },
    {
      path: '/projects/:id/ai-workflow',
      redirect: (to) => `/projects/${to.params.id}/workbench/ai-workflow`,
    },
    {
      path: '/projects/:id/workbench',
      name: 'project-workbench',
      component: () => import('@/views/WorkbenchView.vue'),
      meta: { requiresAuth: true },
      children: [
        {
          path: '',
          name: 'workbench-home',
          component: () => import('@/views/WorkbenchHome.vue'),
        },
        {
          path: 'apis/:apiId',
          name: 'workbench-api',
          component: () => import('@/views/ApiDetailView.vue'),
        },
        {
          path: 'vars',
          name: 'workbench-vars',
          component: () => import('@/views/ProjectVarsView.vue'),
        },
        {
          path: 'environments',
          name: 'workbench-environments',
          component: () => import('@/views/ProjectEnvironmentsView.vue'),
        },
        {
          path: 'scenarios',
          name: 'workbench-scenarios',
          component: () => import('@/views/ProjectScenariosView.vue'),
        },
        {
          path: 'load-reports',
          name: 'workbench-load-reports',
          component: () => import('@/views/LoadReportsView.vue'),
        },
        {
          // 资源库：上传一次、多处引用。权限走父路由的 requiresAuth，
          // 写权限由页面 inject('canEditProject') 与后端 require_member_strict 兜
          path: 'assets',
          name: 'workbench-assets',
          component: () => import('@/views/AssetLibraryView.vue'),
        },
        {
          path: 'logs',
          name: 'workbench-logs',
          component: () => import('@/views/LogListView.vue'),
        },
        {
          path: 'stats',
          name: 'workbench-stats',
          component: () => import('@/views/LogStatsView.vue'),
        },
        {
          path: 'ai-workflow',
          name: 'workbench-ai-workflow',
          component: () => import('@/views/AiWorkflowView.vue'),
        },
      ],
    },
    {
      // 兜底 404 路由，匹配所有未声明路径
      path: '/:pathMatch(.*)*',
      name: 'not-found',
      component: () => import('@/views/NotFoundView.vue'),
    },
  ],
})

// 全局前置守卫：根据 meta.requiresAuth 决定是否放行
router.beforeEach(async (to) => {
  const auth = useAuthStore()

  if (to.meta.requiresAuth && !auth.token) {
    // 把目标路径作为 query 带上，登录成功后可以跳回
    return { name: 'login', query: { redirect: to.fullPath } }
  }

  // 已登录用户不应该再看到登录页
  if (to.name === 'login' && auth.token) {
    return { name: 'projects' }
  }

  // requiresAdmin：仅管理员可访问，普通用户跳回项目列表
  //
  // 改成**不阻塞导航**（原实现 await fetchUser）：
  //    阻塞的代价是刷新 / 直接进入 /users 时导航挂起，整页白屏 —— 实测连侧栏
  //    都不渲染，白屏持续到 /users/me 返回（慢时数秒）。而守卫里 await 本来
  //    是为了防「明明是 admin 也点不进去」的竞态，那个用放行 + 拉回来再判
  //    同样能防：admin 一定进得去，非 admin 只是多看一眼再被跳走。
  //    ⚠️ 用户已经点进 /users 才发现的竞态，代价远小于每次刷新都白屏。
  if (to.meta.requiresAdmin) {
    if (!auth.user && auth.token) {
      void auth.fetchUser().then(() => {
        if (!auth.user?.is_admin && router.currentRoute.value.meta.requiresAdmin) {
          void router.replace({ name: 'projects' })
        }
      })
    } else if (!auth.user?.is_admin) {
      return { name: 'projects' }
    }
  }

  return true
})

export default router
