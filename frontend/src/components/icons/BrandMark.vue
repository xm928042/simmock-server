<!--
  品牌标记 · 曜石黑响应栈。

  深邃曜石黑渐变底板 + 顶部受光细边（确保深色主题侧栏底 #1d1e22 下边界清晰不融入背景），
  承托两张视觉居中的磨砂/纯白 mock 响应卡；前卡刻画高饱和工程蓝 { } 括号与天青蓝状态点
  （卡片是响应、括号是 JSON/接口、状态点是返回）。
  96 视图盒、圆角 22，与桌面端 app-icon.svg 及 logo.svg 同源；favicon.svg 简化为单层大卡以保证 16px 清晰度。
  侧栏 28px、登录页 54px 均由父级 width/height 缩放复用。
-->
<template>
  <svg
    class="brand-mark"
    viewBox="0 0 96 96"
    aria-hidden="true"
    focusable="false"
  >
    <defs>
      <linearGradient id="sm-brand-bg" x1="48" y1="0" x2="48" y2="96" gradientUnits="userSpaceOnUse">
        <stop offset="0%" stop-color="#262930" />
        <stop offset="45%" stop-color="#16181d" />
        <stop offset="100%" stop-color="#0b0c0f" />
      </linearGradient>
      <radialGradient id="sm-brand-sheen" cx="48" cy="6" r="64" fx="48" fy="6" gradientUnits="userSpaceOnUse">
        <stop offset="0%" stop-color="#ffffff" stop-opacity="0.10" />
        <stop offset="100%" stop-color="#ffffff" stop-opacity="0" />
      </radialGradient>
      <linearGradient id="sm-brand-rim" x1="48" y1="0" x2="48" y2="96" gradientUnits="userSpaceOnUse">
        <stop offset="0%" stop-color="#ffffff" stop-opacity="0.26" />
        <stop offset="45%" stop-color="#ffffff" stop-opacity="0.06" />
        <stop offset="100%" stop-color="#000000" stop-opacity="0.35" />
      </linearGradient>
      <linearGradient id="sm-brand-back" x1="14" y1="18" x2="68" y2="58" gradientUnits="userSpaceOnUse">
        <stop offset="0%" stop-color="#ffffff" stop-opacity="0.18" />
        <stop offset="100%" stop-color="#cbd5e1" stop-opacity="0.09" />
      </linearGradient>
      <linearGradient id="sm-brand-front" x1="23" y1="30" x2="81" y2="74" gradientUnits="userSpaceOnUse">
        <stop offset="0%" stop-color="#ffffff" />
        <stop offset="100%" stop-color="#f1f5f9" />
      </linearGradient>
      <linearGradient id="sm-brand-brace" x1="33" y1="41" x2="63" y2="63" gradientUnits="userSpaceOnUse">
        <stop offset="0%" stop-color="#3182ce" />
        <stop offset="100%" stop-color="#1d4f82" />
      </linearGradient>
      <clipPath id="sm-brand-clip">
        <rect width="96" height="96" rx="22" />
      </clipPath>
    </defs>
    <rect width="96" height="96" rx="22" fill="url(#sm-brand-bg)" />
    <g clip-path="url(#sm-brand-clip)">
      <rect width="96" height="96" fill="url(#sm-brand-sheen)" />
    </g>
    <rect x="0.75" y="0.75" width="94.5" height="94.5" rx="21.25" fill="none" stroke="url(#sm-brand-rim)" stroke-width="1.5" />
    <rect x="14" y="18" width="54" height="40" rx="8" fill="url(#sm-brand-back)" stroke="#ffffff" stroke-opacity="0.20" stroke-width="1" />
    <rect x="23" y="30" width="58" height="44" rx="9" fill="url(#sm-brand-front)" />
    <path
      d="M 41 41 C 37.5 41 36.5 43 36.5 46.5 L 36.5 48.5 C 36.5 50.5 35 51.5 33 52 C 35 52.5 36.5 53.5 36.5 55.5 L 36.5 57.5 C 36.5 61 37.5 63 41 63"
      fill="none"
      stroke="url(#sm-brand-brace)"
      stroke-width="4.4"
      stroke-linecap="round"
      stroke-linejoin="round"
    />
    <path
      d="M 55 41 C 58.5 41 59.5 43 59.5 46.5 L 59.5 48.5 C 59.5 50.5 61 51.5 63 52 C 61 52.5 59.5 53.5 59.5 55.5 L 59.5 57.5 C 59.5 61 58.5 63 55 63"
      fill="none"
      stroke="url(#sm-brand-brace)"
      stroke-width="4.4"
      stroke-linecap="round"
      stroke-linejoin="round"
    />
    <circle cx="70.5" cy="61.5" r="3.4" fill="#0ea5e9" />
  </svg>
</template>

<style scoped>
.brand-mark {
  display: block;
}
</style>
