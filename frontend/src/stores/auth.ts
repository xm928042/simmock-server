/**
 * Pinia Auth Store - 管理登录状态与用户信息
 */
import { defineStore } from 'pinia'
import { ref } from 'vue'

import api from '@/api/client'
import { logoutApi, normalizeUser, type UserBrief } from '@/api/auth'
import { clearLastRequestPrefetch } from '@/api/logs'
import { syncLocaleFromUser } from '@/locales'
import {
  LOGIN_NAV_SWEEP_PREFIXES,
  sweepUiStateForLogout,
} from '@/utils/logoutSweep'
import { clearTemplateModelPool } from '@/utils/monacoModelPool'
import { clearApiDetailCache, clearPreviewResultCache } from '@/utils/apiDetailCache'

const STORAGE_KEY = 'simmock:token'
const OLD_STORAGE_KEY = 'mockplant:token'

export const useAuthStore = defineStore('auth', () => {
  function loadToken(): string | null {
    try {
      const t = localStorage.getItem(STORAGE_KEY) || sessionStorage.getItem(STORAGE_KEY)
      if (t) return t
      const old = localStorage.getItem(OLD_STORAGE_KEY)
      if (old) {
        localStorage.setItem(STORAGE_KEY, old)
        localStorage.removeItem(OLD_STORAGE_KEY)
        return old
      }
    } catch {
      // storage 不可用（隐私/受限模式）时按未登录处理
    }
    return null
  }

  const token = ref<string | null>(loadToken())
  const user = ref<UserBrief | null>(null)

  function setToken(newToken: string, remember = true) {
    sweepUiStateForLogout(LOGIN_NAV_SWEEP_PREFIXES)
    token.value = newToken
    try {
      localStorage.removeItem(STORAGE_KEY)
      sessionStorage.removeItem(STORAGE_KEY)
      ;(remember ? localStorage : sessionStorage).setItem(STORAGE_KEY, newToken)
    } catch {
      // ignore
    }
  }

  function replaceToken(newToken: string) {
    token.value = newToken
    try {
      const hasLocal = Boolean(localStorage.getItem(STORAGE_KEY))
      const hasSession = Boolean(sessionStorage.getItem(STORAGE_KEY))
      if (hasSession && !hasLocal) {
        sessionStorage.setItem(STORAGE_KEY, newToken)
      } else if (hasLocal) {
        localStorage.setItem(STORAGE_KEY, newToken)
      }
    } catch {
      // ignore
    }
  }

  /** 登出：先通知后端递增 token_version（忽略网络异常），再清本地状态回到登录页 */
  function logout() {
    if (token.value) {
      void logoutApi().catch(() => {})
    }
    token.value = null
    user.value = null
    sweepUiStateForLogout()
    clearTemplateModelPool()
    clearApiDetailCache()
    clearPreviewResultCache()
    clearLastRequestPrefetch()
    window.location.href = '/login'
  }

  let fetchUserInflight: Promise<void> | null = null

  async function fetchUser() {
    if (!token.value) {
      user.value = null
      return
    }
    if (fetchUserInflight) return fetchUserInflight
    fetchUserInflight = (async () => {
      try {
        const res = await api.get<{ user: UserBrief } | UserBrief>('/api/auth/me')
        const raw = (res.data as { user?: UserBrief })?.user ?? res.data
        const normalized = normalizeUser(raw)
        user.value = normalized
        syncLocaleFromUser(normalized)
      } catch (e) {
        const status = (e as { response?: { status?: number } })?.response?.status
        if (status === 401 && window.location.pathname.startsWith('/login')) {
          logout()
        }
      } finally {
        fetchUserInflight = null
      }
    })()
    return fetchUserInflight
  }

  return {
    token,
    user,
    setToken,
    replaceToken,
    logout,
    fetchUser,
  }
})
