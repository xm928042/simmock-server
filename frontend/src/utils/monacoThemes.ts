/**
 * Monaco 的全局主题定义（项目 B：代码区 light/dark）。
 *
 * 为什么单独成模块：
 *   - Monaco 的 theme 是**全局单例**：`editor.create({ theme })` 与
 *     `editor.setTheme()` 都作用于全页所有实例。
 *   - 主题 ID 必须有唯一真源。TemplateEditor 与 VarInput 各写一份定义的话，
 *     谁后注册谁赢 —— 曾经 VarInput 用 `simmock-light` 这个同名 ID 注册过
 *     另一套（白底、无 GitHub 配色）定义，晚挂载时会把全局浅色主题顶掉。
 *   - 两个组件都必须在 monaco 动态 import 完成后调用 `registerMockapiMonacoThemes`
 *     （defineTheme 幂等，重复调用安全），确保「VarInput 先挂载」的页面
 *     也有 'simmock-light' 可用。
 *
 * 本模块只 import 类型（`import type`），运行时零依赖，node 里可直接单测。
 */
import type * as MonacoType from 'monaco-editor/esm/vs/editor/editor.api'
import type { CodeTheme } from '@/stores/codeTheme'

export const MONACO_THEME_LIGHT = 'simmock-light'
export const MONACO_THEME_DARK = 'simmock-dark'

/** 当前 store 主题 → Monaco 主题 ID */
export function monacoThemeId(theme: CodeTheme): string {
  return theme === 'dark' ? MONACO_THEME_DARK : MONACO_THEME_LIGHT
}

/**
 * 注册浅/深两套主题。幂等：同一 ID 重复 defineTheme 是覆盖，不会抛错。
 * 浅色取 GitHub Light，深色沿用原 simmock-dark（SimMock 响应视图深色风格）。
 */
export function registerMockapiMonacoThemes(monaco: typeof MonacoType): void {
  monaco.editor.defineTheme(MONACO_THEME_LIGHT, {
    base: 'vs',
    inherit: true,
    rules: [
      { token: 'placeholder.bracket', foreground: '8250df', fontStyle: 'bold' },
      { token: 'support.function', foreground: '0550ae' },
      { token: 'variable', foreground: '953800' },
      { token: 'type.identifier', foreground: '8250df', fontStyle: 'italic' },
      { token: 'key', foreground: '0550ae' },
      { token: 'tag', foreground: '0550ae' },
      { token: 'attribute.name', foreground: '0550ae' },
      { token: 'attribute.value', foreground: '0a3069' },
      { token: 'string', foreground: '0a3069' },
      { token: 'string.quote', foreground: '0a3069' },
      { token: 'string.escape', foreground: 'b45309' },
      { token: 'operator', foreground: '6e7781' },
      { token: 'delimiter', foreground: '6e7781' },
      { token: 'number', foreground: '0550ae' },
      { token: 'keyword', foreground: '0550ae' },
      { token: 'comment', foreground: '6e7781', fontStyle: 'italic' },
    ],
    colors: {
      'editor.background': '#fafbfc',
      'editor.foreground': '#24292f',
      'editor.lineHighlightBackground': '#f1f5f9',
      'editorLineNumber.foreground': '#94a3b8',
      'editorCursor.foreground': '#2563eb',
      'editor.selectionBackground': '#dbeafe',
      'editorWidget.background': '#ffffff',
      'editorWidget.border': '#cbd5e1',
      'editorSuggestWidget.background': '#ffffff',
      'editorSuggestWidget.border': '#cbd5e1',
      'editorSuggestWidget.foreground': '#0f172a',
      'editorSuggestWidget.selectedBackground': '#e8eef3',
      // 选中行前景与匹配高亮均显式指定 Graphite Blueprint 高对比档，避免内置主题白字/亮青发虚。
      'editorSuggestWidget.selectedForeground': '#0f172a',
      'editorSuggestWidget.selectedIconForeground': '#2f6690',
      'editorSuggestWidget.highlightForeground': '#2f6690',
      'editorSuggestWidget.focusHighlightForeground': '#1e465f',
      'editorSuggestWidgetStatus.foreground': '#5f6b7a',
      'editorHoverWidget.background': '#ffffff',
      // 滚动条滑块与代码面原生滚动条同色（theme.css 的 --code-scroll-thumb /
      // --code-scroll-thumb-hover）。Monaco 主题色表是字面量，取不了 CSS 变量；
      // 守卫 scripts/code-theme-store.test.mts 核对两侧逐值一致。
      'scrollbarSlider.background': '#cbd5e1',
      'scrollbarSlider.hoverBackground': '#64748b',
      'scrollbarSlider.activeBackground': '#64748b',
    },
  })

  monaco.editor.defineTheme(MONACO_THEME_DARK, {
    base: 'vs-dark',
    inherit: true,
    rules: [
      { token: 'placeholder.bracket', foreground: 'c586c0', fontStyle: 'bold' },
      { token: 'support.function', foreground: 'dcdcaa' },
      { token: 'variable', foreground: '4ec9b0' },
      { token: 'type.identifier', foreground: 'c586c0', fontStyle: 'italic' },
      { token: 'key', foreground: '9cdcfe' },
      { token: 'tag', foreground: '569cd6' },
      { token: 'attribute.name', foreground: '9cdcfe' },
      { token: 'attribute.value', foreground: 'ce9178' },
      { token: 'string', foreground: 'ce9178' },
      { token: 'string.quote', foreground: 'ce9178' },
      { token: 'string.escape', foreground: 'd7ba7d' },
      { token: 'operator', foreground: '808080' },
      { token: 'delimiter', foreground: '808080' },
      { token: 'number', foreground: 'b5cea8' },
      { token: 'keyword', foreground: '569cd6' },
      { token: 'comment', foreground: '6a9955', fontStyle: 'italic' },
    ],
    colors: {
      'editor.background': '#1e1e1e',
      'editorWidget.background': '#2a2d34',
      'editorWidget.border': '#3a3b40',
      'editorSuggestWidget.background': '#2a2d34',
      'editorSuggestWidget.border': '#3a3b40',
      'editorSuggestWidget.foreground': '#e9e7e2',
      'editorSuggestWidget.selectedBackground': '#374252',
      'editorSuggestWidget.selectedForeground': '#e9e7e2',
      'editorSuggestWidget.selectedIconForeground': '#8fb3d9',
      'editorSuggestWidget.highlightForeground': '#8fb3d9',
      'editorSuggestWidget.focusHighlightForeground': '#a8c6e6',
      'editorSuggestWidgetStatus.foreground': '#a7a6a2',
      'scrollbarSlider.background': '#4a4a4a',
      'scrollbarSlider.hoverBackground': '#6b6b6b',
      'scrollbarSlider.activeBackground': '#6b6b6b',
    },
  })
}

/** 把用户选择的主题应用到全局（一次性影响所有编辑器实例） */
export function applyMonacoTheme(monaco: typeof MonacoType, theme: CodeTheme): void {
  monaco.editor.setTheme(monacoThemeId(theme))
}