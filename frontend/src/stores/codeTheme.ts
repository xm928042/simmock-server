/**
 * 代码区主题 store（项目 B）
 *
 * 一个全局开关控制全站代码面板的配色：
 *   - Monaco 编辑器（TemplateEditor / VarInput 各自动态 import monaco）
 *   - 深色代码面板（ExampleEditor / BankOpDialog / ApiStepsPane / TryRunne
 *     等所有原 #1e1e1e 背景，靠 --code-* 变量驱动）
 *
 * 职责边界：
 *   1. 状态：'light' | 'dark'
 *   2. 持久化：localStorage['mp.codeTheme']（读写失败一律静默，回落 light）
 *   3. DOM：document.documentElement.dataset.theme（→ <html data-theme="...">）
 *
 * ⚠️ 本文件**不 import monaco**：Monaco 在仓库里是组件内动态 import
 * （首屏没有编辑器就不加载，静态 import 会让 bundle 多 ~3MB），而且没有
 * window.monaco 全局。Monaco 的同步由持有实例的组件自己 watch 本 store 完成
 * （见 TemplateEditor.vue 的 theme watcher / VarInput.vue 的 applyGlobalTheme）。
 */
import { defineStore } from 'pinia'
import { ref, watch } from 'vue'

export type CodeTheme = 'light' | 'dark'

export const CODE_THEME_STORAGE_KEY = 'mp.codeTheme'
/* <html data-theme="...">：CSS 变量覆盖的唯一挂载点 */
export const CODE_THEME_DATASET_ATTR = 'theme'
export const THEME_TRANSITION_CLASS = 'mp-theme-transitioning'
export const THEME_TRANSITION_CLEANUP_MS = 320

let themeTransitionTimer: ReturnType<typeof setTimeout> | null = null

export function clearThemeTransitionTimer(): void {
  if (themeTransitionTimer !== null) {
    clearTimeout(themeTransitionTimer)
    themeTransitionTimer = null
  }
}

/**
 * 归一化持久化值：只认精确的 'dark'，其余（含 null / 空串 / 大小写不符 /
 * 未来可能出现的 'system'）全部回落 light。回落而非抛错——存储里的脏值
 * 不该让页面白屏。
 */
export function normalizeStoredTheme(raw: unknown): CodeTheme {
  return raw === 'dark' ? 'dark' : 'light'
}

function readStored(): CodeTheme {
  if (typeof window === 'undefined') return 'light'
  try {
    return normalizeStoredTheme(window.localStorage.getItem(CODE_THEME_STORAGE_KEY))
  } catch {
    // 隐私模式 / 用户禁用存储：读不了就当没存过
    return 'light'
  }
}

function writeStored(v: CodeTheme) {
  if (typeof window === 'undefined') return
  try {
    window.localStorage.setItem(CODE_THEME_STORAGE_KEY, v)
  } catch {
    /* 写失败不影响本次会话内切换 */
  }
}

export const useCodeThemeStore = defineStore('codeTheme', () => {
  const theme = ref<CodeTheme>(readStored())

  // 启动即写 dataset：store 在首个渲染代码区的组件 setup 里创建，
  // 早于该组件首帧，避免「深色用户先看到一帧浅色」（FOUC）。
  if (typeof document !== 'undefined') {
    document.documentElement.dataset.theme = theme.value
  }

  watch(theme, (v) => {
    writeStored(v)
    if (typeof document !== 'undefined' && document.documentElement) {
      const root = document.documentElement
      if (root.dataset.theme !== v) {
        clearThemeTransitionTimer()
        root.classList.add(THEME_TRANSITION_CLASS)
        void root.offsetHeight
        document.documentElement.dataset.theme = v
        const timer = setTimeout(() => {
          themeTransitionTimer = null
          root.classList.remove(THEME_TRANSITION_CLASS)
        }, THEME_TRANSITION_CLEANUP_MS)
        const timerHandle: unknown = timer
        if (
          typeof timerHandle === 'object' &&
          timerHandle !== null &&
          'unref' in timerHandle &&
          typeof (timerHandle as { unref?: () => void }).unref === 'function'
        ) {
          ;(timerHandle as { unref: () => void }).unref()
        }
        themeTransitionTimer = timer
      } else {
        document.documentElement.dataset.theme = v
      }
    }
  })

  function setTheme(v: CodeTheme) {
    if (theme.value === v) return
    theme.value = v
  }

  function toggle() {
    theme.value = theme.value === 'dark' ? 'light' : 'dark'
  }

  return { theme, setTheme, toggle }
})