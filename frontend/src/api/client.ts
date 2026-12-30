/**
 * Axios 实例
 *
 * 全局配置：
 *   - baseURL 留空，配合 Vite 的 /api 代理使用
 *   - 请求拦截器：自动塞入 Bearer token
 *   - 响应拦截器：401 错误统一登出 / 其他错误默认弹 ElMessage
 *
 * 业务方如果需要"自己处理错误展示"，传 ``{ silent: true }`` 即可：
 *   axios.post('/x', body, { silent: true })
 * 拦截器不会再弹默认 message，但仍会 reject 给业务。
 */
import axios, { type AxiosRequestConfig } from 'axios'
import { ElMessage } from 'element-plus'
import { isCanceledError, userFacingErrorText } from '@/utils/errorText'
import { sweepUiStateForLogout } from '@/utils/logoutSweep'
import { safePostLoginRedirect } from '@/utils/desktopAuth'
import { i18n } from '../locales/index.ts'

declare module 'axios' {
  // 给 axios 的 config 扩一个布尔字段，让 TS 端能识别
  export interface AxiosRequestConfig {
    silent?: boolean
    /** 跳过 401 自动登出+跳转：用于“旧密码错误”等业务型 401，避免误登出 */
    skipAuthRedirect?: boolean
  }
}

/**
 * 全局超时 60s。
 *
 * 为什么不是 30s：后端**单步**超时上限恰好也是 30s
 * （`step_runner.py`：`max(0.1, min(timeout_ms or 5000, 30_000) / 1000)`），
 * 而前置/后置步骤是**串行**跑的。两边都设 30s 的话，前端必然先断
 * 后端那句「查询超时（30s），请优化 SQL 或调大 timeout_ms」永远送不到用户眼前，
 * 用户只看到一个不知所谓的前端超时。60s 留出余量，好让**单个**跑满上限的步骤
 * 能把后端自己的超时文案带回来。
 *
 * 注意这只是「前端等多久」，与「后端认为该不该超时」是两件事：调大这里
 * 不会让慢 SQL 变快，只是让慢 SQL 的失败原因能如实送达。
 * 需要真正等更久的接口（如 AI 生成）仍各自覆盖 timeout，见 api/bank.ts。
 */
const api = axios.create({
  baseURL: '',
  timeout: 60000,
})

/**
 * 钉死「前端超时必须 > 后端单步超时上限」。
 *
 * 这不是洁癖：`step_runner.py` 把 timeout_ms 夹在 30_000ms 以内，而这个值是
 * 用户在步骤行上能配出来的**合法**输入。曾经两边都是 30s，于是用户把某步设成
 * 30s 时，前端总是先断——后端精心写的「查询超时（30s），请优化 SQL 或调大
 * timeout_ms」根本没机会送达，用户只看到一个前端自己的超时。
 *
 * 代价：万一以后有人把后端单步上限调大，这里会**响**。这正是它存在的意义
 */
export const MIN_STEP_TIMEOUT_MS = 30_000
const GLOBAL_TIMEOUT_MS = api.defaults.timeout ?? 0
if (GLOBAL_TIMEOUT_MS <= MIN_STEP_TIMEOUT_MS) {
  // 只 warn 不抛：抛了会让整个应用白屏，而这是个「配置漂移」提醒。
  console.warn(
    `[client] 全局 timeout=${GLOBAL_TIMEOUT_MS}ms 不得超过后端单步超时上限 ` +
      `${MIN_STEP_TIMEOUT_MS}ms，否则前端会抢在后端之前断，吞掉后端自己的超时文案。`,
  )
}

// 请求拦截器：每次请求自动带上 token（如果有）。
// token 可能在 localStorage（记住我）或 sessionStorage（本次会话），两处都认。
export function loadStoredToken(): string | null {
  try {
    return localStorage.getItem('simmock:token') || sessionStorage.getItem('simmock:token')
  } catch {
    return null
  }
}
api.interceptors.request.use((config) => {
  const token = loadStoredToken()
  if (token) {
    config.headers = config.headers || {}
    config.headers['Authorization'] = `Bearer ${token}`
  }
  // 语言随每次请求发出（而不是切换时推送一次），避免旧请求带着旧语言
  config.headers = config.headers || {}
  config.headers['Accept-Language'] = i18n.global.locale.value
  return config
})

// 响应拦截器：
// - 业务页里的 401：token 失效，清本地状态并跳回登录页（不弹 toast，避免和登录页提示重复）
// - 登录页里的 401（输错密码）：必须弹 toast，否则用户毫无感知
// - 其它非 2xx：默认弹 ElMessage；config.silent=true 时跳过
// 后端错误体兼容 {message} / {detail} / 纯字符串三种形态
api.interceptors.response.use(
  (response) => response,
  (error) => {
    // 用户主动取消（如 AI 生成「停止」按钮）：不弹错误提示
    if (isCanceledError(error)) {
      return Promise.reject(error)
    }
    const status = error?.response?.status
    const data = error?.response?.data
    // 所有错误形态（AppError、422 detail、诊断消息与网络错误）都走统一真源。
    // 不在拦截器里直接读取 data.message，避免英文界面显示中文或泄露 Axios 原文。
    const message = userFacingErrorText(error)

    const onLoginPage = window.location.pathname.startsWith('/login')
    const skipAuthRedirect = !!error?.config?.skipAuthRedirect

    // 401 且非“业务型 401”（如修改密码旧密码错误）才视为 token 失效 → 登出跳转
    if (status === 401 && !onLoginPage && !skipAuthRedirect) {
      // 与 authStore.logout() 同口径清 UI 状态：只 removeItem token 会让
      // simmock.workbench.sel.* 等跨账号残留
      sweepUiStateForLogout()
      // reason=expired：登录页据此回填一条「登录已失效」提示；redirect 保留原路径与查询参数
      const currentTarget = `${window.location.pathname}${window.location.search}${window.location.hash}`
      const safeTarget = safePostLoginRedirect(currentTarget)
      window.location.href = `/login?reason=expired&redirect=${encodeURIComponent(safeTarget)}`
      return Promise.reject(error)
    }

    if (!error?.config?.silent) {
      ElMessage.error(message)
    }

    return Promise.reject(error)
  },
)

export default api
