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
  varSetWithSource: '**${expr}** — 变量集 `{set}`（来源：{source}）',
  varSetNoSource: '**${expr}** — 变量集 `{set}`（未捕获到该变量时按 undefined 处理）',
  envVarDoc: '**${expr}** — 环境变量（`env.*`）',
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
  ctxVars: "变量集命名空间（vars.{'<'}set_slug{'>'}.*）",
  badgeGlobal: '全局',
  badgeVarSet: '变量集',
  badgeContext: '上下文',
  badgeFaker: 'Faker',
  badgeFunction: '函数',
  badgePreset: '预设',
  aliasCorrected: '将自动纠偏为合法命名空间',
  secretMasked: '密钥变量（已脱敏）',
  kbdHint: '↑↓ 选择 · Enter/Tab 补全 · Esc 关闭',
  detailToggle: '详情',
  detailToggleTip: '查看或固定完整详情',
  detailReturns: '返回',
  detailExample: '示例',
  fakerLocaleZh: '简体中文假数据（zh_CN）',
  fakerLocaleZhTw: '繁体中文假数据（zh_TW）',
  fakerLocaleEn: '中性英语假数据（en）',
  fakerLocaleEnUs: '美式英语假数据（en_US）',
  fakerLocaleEnGb: '英式英语假数据（en_GB）',
  fakerLocaleJa: '日语假数据（ja_JP）',
  fakerLocaleKo: '韩语假数据（ko_KR）',
  fakerLocaleDe: '德语假数据（de_DE）',
  fakerLocaleFr: '法语假数据（fr_FR）',
  fakerLocaleEs: '西班牙语假数据（es_ES）',
  fakerLocalePt: '葡萄牙语假数据（pt_BR）',
  fakerLocaleRu: '俄语假数据（ru_RU）',
}
