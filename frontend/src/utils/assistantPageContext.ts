/**
 * 全局 AI 助手：当前页面 → 展示名的映射。
 *
 * `route.name` 是稳定的页面标识（比 `route.path` 里的 id 段更适合进提示词），
 * 前端把它作为 `context.page` 发给后端，planner 的 `_safe_page_context` 再用
 * 同一份键集合白名单过滤（两端集合由 ai-assistant-dock 守卫对账）。
 *
 * 只收「有明确页面语义」的路由；login / not-found 等不展示也不上报。
 */
export const PAGE_LABEL_KEYS: Readonly<Record<string, string>> = {
  projects: 'shell.nav.projects',
  audit: 'shell.nav.audit',
  users: 'shell.nav.users',
  settings: 'shell.nav.system',
  'project-settings': 'shell.nav.settings',
  'workbench-home': 'shell.nav.workbench',
  'workbench-api': 'aiAssistant.pageApiDetail',
  'workbench-vars': 'shell.nav.vars',
  'workbench-environments': 'shell.nav.environments',
  'workbench-scenarios': 'shell.nav.scenarios',
  'workbench-load-reports': 'shell.nav.loadReports',
  'workbench-assets': 'shell.nav.assets',
  'workbench-logs': 'shell.nav.logs',
  'workbench-stats': 'shell.nav.stats',
  'ai-workflow': 'shell.nav.aiWorkflow',
  'workbench-ai-workflow': 'shell.nav.aiWorkflow',
}

/** 路由名 → i18n 键；未知路由返回 null（调用方据此隐藏页面标签）。 */
export function pageLabelKey(routeName: unknown): string | null {
  if (typeof routeName !== 'string') return null
  return PAGE_LABEL_KEYS[routeName] ?? null
}

/** 路由名 → 稳定页面 key；未知路由返回 null。 */
export function pageKeyForRoute(routeName: unknown): string | null {
  if (typeof routeName !== 'string') return null
  return Object.prototype.hasOwnProperty.call(PAGE_LABEL_KEYS, routeName)
    ? routeName
    : null
}

/**
 * 弹窗/抽屉上下文：浮层打开时比 page 更具体。
 *
 * key 同时是后端 `_OVERLAY_KEYS` 的白名单成员；两端集合由
 * ai-assistant-dock 守卫直接读后端源码对账。新增浮层两侧都要加。
 */
export const OVERLAY_LABEL_KEYS: Readonly<Record<string, string>> = {
  'data-bank': 'aiAssistant.overlayDataBank',
  'bank-op': 'aiAssistant.overlayBankOp',
  'code-expand': 'aiAssistant.overlayExpand',
  'preview-zoom': 'aiAssistant.overlayPreviewZoom',
  'log-detail': 'aiAssistant.overlayLogDetail',
  'try-runner': 'aiAssistant.overlayTryRunner',
  manual: 'aiAssistant.overlayManual',
  'function-library': 'aiAssistant.overlayFunctionLibrary',
  'asset-picker': 'aiAssistant.overlayAssetPicker',
  'variable-edit': 'aiAssistant.overlayVariableEdit',
  'asset-edit': 'aiAssistant.overlayAssetEdit',
  'datasource-edit': 'aiAssistant.overlayDatasourceEdit',
  'settings-dialog': 'aiAssistant.overlaySettingsDialog',
  'user-dialog': 'aiAssistant.overlayUserDialog',
  'project-settings-dialog': 'aiAssistant.overlayProjectSettingsDialog',
  'project-create': 'aiAssistant.overlayProjectCreate',
  'import-wizard': 'aiAssistant.overlayImportWizard',
  'example-dialog': 'aiAssistant.overlayExampleDialog',
}

export type AssistantOverlayKey = keyof typeof OVERLAY_LABEL_KEYS
