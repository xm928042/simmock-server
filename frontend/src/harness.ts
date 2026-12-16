/**
 * 试一试请求卡的 dev harness（常驻，不进产物）。
 *
 * 为什么留着：仓库的 UI 测试要么需要 MySQL + 真实后端（e2e/global-vars-source.spec.cjs），
 * 要么只能做源码字符串断言，而「只改方法却发出旧方法」这类**接线错误**只有真点了
 * 「测试发送」才能发现。这个页面单独挂载 TryRunner，不依赖登录/DB/后端。
 *
 * 用法：
 *   npx vite --config vite.uitest.config.ts &        # 127.0.0.1:15173
 *   node e2e/try-request-card.spec.cjs               # 断言 + 截图
 * 也可以手开 http://127.0.0.1:15173/harness.html?mock=http://127.0.0.1:PORT 指定 Mock 端点。
 *
 * 不进 dist：vite build 只以 index.html 为入口（已实测 grep dist 零命中）。
 * 会被 CI 的 vue-tsc --noEmit 类型检查（tsconfig 的 include 覆盖 src 下所有 .ts）—— 这是好事：
 * TryRunner 的 prop 一改，这里先红，比 UI 测试半夜才红要早。
 */
import { createApp, h, ref } from 'vue'
import ElementPlus from 'element-plus'
import zhCn from 'element-plus/dist/locale/zh-cn.mjs'
import 'element-plus/dist/index.css'
import { createRouter, createWebHistory } from 'vue-router'
import './styles/theme.css'
import TryRunner from './components/workbench/TryRunner.vue'

const router = createRouter({
  history: createWebHistory(),
  routes: [{ path: '/:p(.*)*', component: { render: () => h('div') } }],
})

/** ?mock=<url> 指定 Mock 端点，e2e 用它指向本地 echo server */
const mockBaseUrl = new URLSearchParams(window.location.search).get('mock')
  || 'http://127.0.0.1:18002/mock/6'

createApp({
  setup() {
    const visible = ref(true)
    const ctx = ref({
      method: 'GET',
      path: '/ERP_WMS/ps/zmmznk_fm_wms_tbpd_re',
      headers: {},
      query: { wsdl: '' },
      path_params: {},
      body: '',
      client_ip: '',
    })
    return () => h(TryRunner, {
      visible: visible.value,
      'onUpdate:visible': (v: boolean) => { visible.value = v },
      requestCtx: ctx.value,
      'onUpdate:requestCtx': (v: unknown) => { ctx.value = v as typeof ctx.value },
      mockBaseUrl,
      // template 路由：path_params 只读回显的推导依据
      apiPath: '/ERP_WMS/ps/{fm}_{wms}',
      apiMatchType: 'template',
      exampleId: '76',
      // 演示夹具：模拟后端返回的 risks 文本（数据），不跟界面语言走
      risks: ['含 1 个前后置步骤（查库/外呼将真实执行）'],
      projectId: '6',
    })
  },
}).use(ElementPlus, { locale: zhCn }).use(router).mount('#app')
