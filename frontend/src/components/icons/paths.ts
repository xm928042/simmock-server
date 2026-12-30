/**
 * SimMock 图标几何 · 04「薄雾双调」
 *
 * 规格（来自 frontend/prototypes/icon-system-5-directions.html 方案 04）：
 * - 24 × 24 网格，内容控制在 2–22 内（核心视觉区约 3–21）
 * - 1.6px 线稿 + currentColor 18% 填充
 * - 圆端 / 圆角连接
 * - 只允许 currentColor，不允许任何 hex / rgb
 *
 * 开放路径（箭头、对勾、横线等）必须显式写 fill="none"，
 * 否则 SVG 会隐式闭合路径并填出一块莫名其妙的 18% 色块。
 *
 * 单一真源：SIcon.vue 只渲染本表；scripts/icon-system.test.mts 直接校验本表。
 */
export const ICON_PATHS = {
  /* ---------- 12 个核心语义（导航 / 空状态） ---------- */
  project:
    '<path d="M4 8.2c0-1.5 1.2-2.7 2.7-2.7h3.1c.8 0 1.5.3 2 .9l1.3 1.3h5.2c1.5 0 2.7 1.2 2.7 2.7v6.1c0 1.5-1.2 2.7-2.7 2.7H6.7A2.7 2.7 0 0 1 4 16.5z"/>',
  api:
    '<path d="M7 6.6h10v2.6a5 5 0 0 1-10 0z"/>' +
    '<path d="M9.3 3.2v3.4M14.7 3.2v3.4M12 14.2v6.6" fill="none"/>',
  bank:
    '<ellipse cx="12" cy="6.1" rx="7.4" ry="2.7"/>' +
    '<path d="M4.6 6.1v11.4c0 1.5 3.3 2.7 7.4 2.7s7.4-1.2 7.4-2.7V6.1z"/>' +
    '<path d="M4.6 11.8c0 1.5 3.3 2.7 7.4 2.7s7.4-1.2 7.4-2.7" fill="none"/>',
  run: '<path d="M9 6.4v11.2L18.6 12z"/>',
  logs:
    '<rect x="4.5" y="3.8" width="15" height="16.4" rx="2.6"/>' +
    '<path d="M8 8.2h8M8 12h8M8 15.8h5" fill="none"/>',
  stats:
    '<rect x="4" y="12.4" width="4.2" height="7.6" rx="2"/>' +
    '<rect x="9.9" y="6.8" width="4.2" height="13.2" rx="2"/>' +
    '<rect x="15.8" y="10.2" width="4.2" height="9.8" rx="2"/>',
  assets:
    '<rect x="3.8" y="5" width="16.4" height="4.2" rx="1.4"/>' +
    '<path d="M5.4 9.2h13.2v7.8c0 1.2-1 2.2-2.2 2.2H7.6c-1.2 0-2.2-1-2.2-2.2z"/>' +
    '<path d="M9.6 12.6h4.8" fill="none"/>',
  search:
    '<circle cx="10.7" cy="10.7" r="5.4"/>' +
    '<path d="M14.8 14.8 19 19" fill="none"/>',
  ai:
    '<path d="M12 3.6c.6 3.5 1.9 4.8 5.4 5.4-3.5.6-4.8 1.9-5.4 5.4-.6-3.5-1.9-4.8-5.4-5.4 3.5-.6 4.8-1.9 5.4-5.4z"/>' +
    '<path d="M17.3 15.3c.3 1.6.9 2.2 2.5 2.5-1.6.3-2.2.9-2.5 2.5-.3-1.6-.9-2.2-2.5-2.5 1.6-.3 2.2-.9 2.5-2.5z"/>',
  settings:
    '<path d="M4 8h16M4 16h16" fill="none"/>' +
    '<circle cx="9.4" cy="8" r="2.4"/><circle cx="14.6" cy="16" r="2.4"/>',
  gear:
    '<circle cx="12" cy="12" r="6.2" fill="none"/>' +
    '<circle cx="12" cy="12" r="2.4"/>' +
    '<path d="M18.2 12h2M3.8 12h2M12 5.8v-2M12 18.2v2M16.4 7.6l1.4-1.4M6.2 16.4l1.4 1.4M16.4 16.4l1.4 1.4M6.2 7.6l1.4-1.4" fill="none"/>',
  audit:
    '<path d="M12 3.4 19 6v5.8c0 4.2-2.8 7.4-7 8.8-4.2-1.4-7-4.6-7-8.8V6z"/>' +
    '<path d="M9.2 11.9l2 2 3.8-3.9" fill="none"/>',
  user:
    '<circle cx="12" cy="8" r="3.6"/>' +
    '<path d="M5.2 19.6c.6-3.2 3.3-5.3 6.8-5.3s6.2 2.1 6.8 5.3" fill="none"/>',

  /* ---------- 动作 ---------- */
  trash:
    '<path d="M5 7h14" fill="none"/>' +
    '<path d="M6.6 7l.7 11.6c.1 1.1 1 1.9 2 1.9h5.4c1 0 1.9-.8 2-1.9L17.4 7z"/>' +
    '<path d="M9 7V5.4c0-.8.6-1.4 1.4-1.4h3.2c.8 0 1.4.6 1.4 1.4V7" fill="none"/>' +
    '<path d="M10.2 11v5.8M13.8 11v5.8" fill="none"/>',
  plus: '<path d="M12 5v14M5 12h14" fill="none"/>',
  pencil:
    '<path d="M4.8 19.2l.9-3.8L16.4 4.7c.5-.5 1.4-.5 1.9 0l1 1c.5.5.5 1.4 0 1.9L8.6 18.3z"/>' +
    '<path d="M14.9 6.2l2.9 2.9" fill="none"/>',
  close: '<path d="M6 6l12 12M18 6L6 18" fill="none"/>',
  'circle-close':
    '<circle cx="12" cy="12" r="7.6"/>' +
    '<path d="M9 9l6 6M15 9l-6 6" fill="none"/>',
  refresh:
    '<path d="M18.6 8.2A7.5 7.5 0 1 0 19.5 12" fill="none"/>' +
    '<path d="M19.5 4.4v5h-5" fill="none"/>',
  'chevron-down': '<path d="M6 9l6 6 6-6" fill="none"/>',
  'chevron-right': '<path d="M9 6l6 6-6 6" fill="none"/>',
  'chevron-up': '<path d="M6 15l6-6 6 6" fill="none"/>',
  'chevron-left': '<path d="M15 6l-6 6 6 6" fill="none"/>',
  'arrow-up': '<path d="M12 19V5M6.5 10.5L12 5l5.5 5.5" fill="none"/>',
  'arrow-down': '<path d="M12 5v14M6.5 13.5L12 19l5.5-5.5" fill="none"/>',
  'arrow-up-right': '<path d="M7 17L17 7M8.5 7H17v8.5" fill="none"/>',
  'arrow-left': '<path d="M19 12H5M10.5 6.5L5 12l5.5 5.5" fill="none"/>',
  'wrap-text':
    '<path d="M4 6h16M4 12h13a3.5 3.5 0 0 1 0 7H9M4 19h3" fill="none"/>' +
    '<path d="M12 16.5l-3.5 2.5 3.5 2.5" fill="none"/>',
  external:
    '<path d="M13 5h6v6M19 5l-8 8" fill="none"/>' +
    '<path d="M17 13.5v4.1c0 1.1-.9 2-2 2H6.4c-1.1 0-2-.9-2-2V8.9c0-1.1.9-2 2-2h4.1" fill="none"/>',
  document:
    '<path d="M6 4.5h7.2l4.8 4.8v10.2c0 .9-.7 1.6-1.6 1.6H6c-.9 0-1.6-.7-1.6-1.6V6.1c0-.9.7-1.6 1.6-1.6z"/>' +
    '<path d="M13 4.8V9.5h4.7" fill="none"/>' +
    '<path d="M8 13h8M8 16.4h5.5" fill="none"/>',
  copy:
    '<rect x="8.5" y="8.5" width="11" height="11" rx="1.6"/>' +
    '<path d="M15.5 8.5V6.4c0-1.1-.9-2-2-2H6.4c-1.1 0-2 .9-2 2v7.1c0 1.1.9 2 2 2h2.1" fill="none"/>',
  'document-add':
    '<path d="M6 4.5h6.2L17 9.3v10.2c0 .9-.7 1.6-1.6 1.6H6c-.9 0-1.6-.7-1.6-1.6V6.1c0-.9.7-1.6 1.6-1.6z"/>' +
    '<path d="M12 4.8V9.5h4.7" fill="none"/>' +
    '<path d="M9.5 15h5M12 12.5v5" fill="none"/>',
  fullscreen:
    '<path d="M9 4.5H4.5V9M15 4.5h4.5V9M9 19.5H4.5V15M15 19.5h4.5V15" fill="none"/>',
  send:
    '<path d="M20 4L4 10.8l6.2 2.9L13 20z"/>' +
    '<path d="M10.2 13.7L20 4" fill="none"/>',
  brush:
    '<path d="M14.5 5.5l4 4-7.8 7.8c-.6.6-1.4 1-2.2 1H5.5v-3c0-.8.4-1.6 1-2.2z"/>' +
    '<path d="M13 7l4 4" fill="none"/>',
  image:
    '<rect x="4" y="5" width="16" height="14" rx="2"/>' +
    '<circle cx="9" cy="10" r="1.6" fill="currentColor" fill-opacity="1" stroke="none"/>' +
    '<path d="M4.5 16.5l4.2-4.2c.6-.6 1.5-.6 2.1 0l3.2 3.2 2.2-2.2c.6-.6 1.5-.6 2.1 0l2.2 2.2" fill="none"/>',
  clock:
    '<circle cx="12" cy="12" r="7.6"/>' +
    '<path d="M12 7.5V12l3.2 2" fill="none"/>',
  timer:
    '<circle cx="12" cy="13" r="6.6"/>' +
    '<path d="M12 9.8V13l2.4 1.6M9.5 4.5h5M12 4.5V6.4" fill="none"/>',
  download:
    '<path d="M12 4.5v10M7.8 10.4l4.2 4.2 4.2-4.2" fill="none"/>' +
    '<path d="M4.5 16.5v2c0 .6.4 1 1 1h13c.6 0 1-.4 1-1v-2" fill="none"/>',
  upload:
    '<path d="M12 15.5v-10M7.8 9.6L12 5.4l4.2 4.2" fill="none"/>' +
    '<path d="M4.5 16.5v2c0 .6.4 1 1 1h13c.6 0 1-.4 1-1v-2" fill="none"/>',
  check: '<path d="M5.5 12.5l4 4 9-9" fill="none"/>',
  'circle-check':
    '<circle cx="12" cy="12" r="7.6"/>' +
    '<path d="M8.4 12.2l2.4 2.4 4.8-5" fill="none"/>',
  lock:
    '<rect x="5.5" y="10.5" width="13" height="9.5" rx="2"/>' +
    '<path d="M8.5 10.5V8a3.5 3.5 0 0 1 7 0v2.5" fill="none"/>' +
    '<circle cx="12" cy="15" r="1.2" fill="currentColor" fill-opacity="1" stroke="none"/>',
  unlock:
    '<rect x="5.5" y="10.5" width="13" height="9.5" rx="2"/>' +
    '<path d="M8.5 10.5V8a3.5 3.5 0 0 1 6.7-1.4" fill="none"/>' +
    '<circle cx="12" cy="15" r="1.2" fill="currentColor" fill-opacity="1" stroke="none"/>',
  key:
    '<circle cx="9" cy="12" r="3.5"/>' +
    '<path d="M12.5 12H20M17 12v3M14.5 12v2.2" fill="none"/>',
  moon: '<path d="M19 14.5A7.6 7.6 0 0 1 9.5 5a7.6 7.6 0 1 0 9.5 9.5z"/>',
  sun:
    '<circle cx="12" cy="12" r="4"/>' +
    '<path d="M12 3.2v2.2M12 18.6v2.2M3.2 12h2.2M18.6 12h2.2M5.8 5.8l1.6 1.6M16.6 16.6l1.6 1.6M18.2 5.8l-1.6 1.6M7.4 16.6l-1.6 1.6" fill="none"/>',
  chat:
    '<path d="M4.5 6.5c0-1.1.9-2 2-2h11c1.1 0 2 .9 2 2v7c0 1.1-.9 2-2 2H10l-4.5 3.2V15.5c-.6-.3-1-.9-1-1.6z"/>' +
    '<path d="M8.5 9.5h7M8.5 12.2h4.5" fill="none"/>',
  connection:
    '<circle cx="7" cy="7" r="2.6"/><circle cx="17" cy="17" r="2.6"/>' +
    '<path d="M9 8.8l6 6" fill="none"/>',
  chip:
    '<rect x="6.5" y="6.5" width="11" height="11" rx="2"/>' +
    '<path d="M9 3.5v3M15 3.5v3M9 17.5v3M15 17.5v3M3.5 9h3M3.5 15h3M17.5 9h3M17.5 15h3" fill="none"/>' +
    '<rect x="9.5" y="9.5" width="5" height="5" rx="1" fill="none"/>',
  coin:
    '<circle cx="12" cy="12" r="7.6"/>' +
    '<circle cx="12" cy="12" r="3.2" fill="none"/>',
  folder:
    '<path d="M4 8.2c0-1.5 1.2-2.7 2.7-2.7h3.1c.8 0 1.5.3 2 .9l1.3 1.3h5.2c1.5 0 2.7 1.2 2.7 2.7v6.1c0 1.5-1.2 2.7-2.7 2.7H6.7A2.7 2.7 0 0 1 4 16.5z"/>',
  'folder-add':
    '<path d="M4 8.2c0-1.5 1.2-2.7 2.7-2.7h3.1c.8 0 1.5.3 2 .9l1.3 1.3h5.2c1.5 0 2.7 1.2 2.7 2.7v6.1c0 1.5-1.2 2.7-2.7 2.7H6.7A2.7 2.7 0 0 1 4 16.5z"/>' +
    '<path d="M12 11.5v5M9.5 14h5" fill="none"/>',
  loading: '<path d="M12 4.5a7.5 7.5 0 1 1-7.5 7.5" fill="none"/>',
  menu: '<path d="M4.5 7h15M4.5 12h15M4.5 17h15" fill="none"/>',
  more:
    '<circle cx="6.5" cy="12" r="1.4" fill="currentColor" fill-opacity="1" stroke="none"/>' +
    '<circle cx="12" cy="12" r="1.4" fill="currentColor" fill-opacity="1" stroke="none"/>' +
    '<circle cx="17.5" cy="12" r="1.4" fill="currentColor" fill-opacity="1" stroke="none"/>',
  help:
    '<circle cx="12" cy="12" r="7.6"/>' +
    '<path d="M9.8 9.4a2.4 2.4 0 0 1 4.6.9c0 1.6-2.4 1.9-2.4 3.6" fill="none"/>' +
    '<circle cx="12" cy="17" r="1" fill="currentColor" fill-opacity="1" stroke="none"/>',
  warning:
    '<path d="M12 4.5l8 14H4z"/>' +
    '<path d="M12 9.5v4.2" fill="none"/>' +
    '<circle cx="12" cy="16.4" r="1" fill="currentColor" fill-opacity="1" stroke="none"/>',
  info:
    '<circle cx="12" cy="12" r="7.6"/>' +
    '<path d="M12 11v5" fill="none"/>' +
    '<circle cx="12" cy="8.4" r="1" fill="currentColor" fill-opacity="1" stroke="none"/>',
  'alert-circle':
    '<circle cx="12" cy="12" r="7.6"/>' +
    '<path d="M12 8.2v4.8" fill="none"/>' +
    '<circle cx="12" cy="16.2" r="1" fill="currentColor" fill-opacity="1" stroke="none"/>',
  target:
    '<circle cx="12" cy="12" r="7.6"/><circle cx="12" cy="12" r="3.4" fill="none"/>' +
    '<circle cx="12" cy="12" r="1" fill="currentColor" fill-opacity="1" stroke="none"/>',
  collection:
    '<rect x="5" y="4.5" width="14" height="4.5" rx="1.4"/>' +
    '<rect x="5" y="10" width="14" height="4.5" rx="1.4"/>' +
    '<rect x="5" y="15.5" width="14" height="4" rx="1.4"/>',
  'line-chart':
    '<path d="M4 19.5V4.5M4 19.5h16" fill="none"/>' +
    '<path d="M6.5 15.5l4-4 3 2.5 4.5-5" fill="none"/>',
  link:
    '<path d="M10.5 13.5l3-3" fill="none"/>' +
    '<path d="M8.8 15.2l-1.3 1.3a3.2 3.2 0 0 1-4.5-4.5l2.6-2.6a3.2 3.2 0 0 1 4.5 0" fill="none"/>' +
    '<path d="M15.2 8.8l1.3-1.3a3.2 3.2 0 0 1 4.5 4.5l-2.6 2.6a3.2 3.2 0 0 1-4.5 0" fill="none"/>',
  location:
    '<path d="M12 20s6-5.1 6-9.8A6 6 0 0 0 6 10.2C6 14.9 12 20 12 20z"/>' +
    '<circle cx="12" cy="10" r="2.2" fill="none"/>',
  monitor:
    '<rect x="4" y="5" width="16" height="11" rx="2"/>' +
    '<path d="M9 20h6M12 16v4" fill="none"/>',
  book:
    '<path d="M4.5 5.5c2.8 0 5.2.7 7.5 2.3 2.3-1.6 4.7-2.3 7.5-2.3v12.6c-2.8 0-5.2.7-7.5 2.3-2.3-1.6-4.7-2.3-7.5-2.3z"/>' +
    '<path d="M12 7.8v12.6" fill="none"/>',
  star: '<path d="M12 4.2l2.3 4.7 5.2.8-3.8 3.7.9 5.2-4.6-2.4-4.6 2.4.9-5.2-3.8-3.7 5.2-.8z"/>',
  power:
    '<path d="M12 4v8" fill="none"/>' +
    '<path d="M8.2 6.2a7.4 7.4 0 1 0 7.6 0" fill="none"/>',
  pin:
    '<path d="M9.8 3.6h4.4l-.6 4 3 3v1.5H7.4V10.6l3-3z"/>' +
    '<path d="M12 12.1v8.3" fill="none"/>',
  play: '<path d="M9 6.4v11.2L18.6 12z"/>',
  pause:
    '<rect x="7" y="5.5" width="3.2" height="13" rx="1.4"/>' +
    '<rect x="13.8" y="5.5" width="3.2" height="13" rx="1.4"/>',
} as const

export type IconName = keyof typeof ICON_PATHS
