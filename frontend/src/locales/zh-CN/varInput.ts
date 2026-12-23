/**
 * 变量输入框的 Monaco hover / 诊断文案（components/workbench/VarInput.vue）。
 *
 * ⚠️ 消息里的 `}` 写成 `{'}'}`：裸 `}` 会让 vue-i18n 的消息编译抛
 * "Unexpected closing brace"（单测 locales-parity 第 7 条会抓到）。
 * `**${expr}**` 里的 `$` 是**字面量**，`{expr}` 才是占位符。
 */
export default {
  fnHeader: '**{name}** — 函数',
  examplePrefix: '示例：`',

  globalWithSource: '**${expr}** — 全局变量（来源：{source}）',
  globalNoSource: '**${expr}** — 全局变量（手动定义或尚未捕获，取不到按 undefined 处理）',
  ifaceWithSource: '**${expr}** — 接口级变量（来源：{source}）',
  ifaceNoSource: '**${expr}** — 接口级变量（本接口未捕获到该名，取不到按 undefined 处理）',
  ctxVar: '**{name}** — 上下文变量（{kind}）',
  unknownVar: '**${expr}** — 未知变量（unknown），不参与渲染，将按原文输出',

  previewLine: '悬浮预览（300ms 防抖）：{text}',
  previewType: '类型 {type}：{value}',
  requestFailed: '请求失败：{msg}',
  unknownError: '未知错误',
  copyPreview: '复制预览值',

  unclosedHover: '**变量未闭合** — 缺少 `{\'}\'}`，补全后方可渲染',
  unclosedMarker: '变量未闭合：缺少 `{\'}\'}`',
  insertVarTrigger: "插入变量或函数（{'${...}'}）",
}
