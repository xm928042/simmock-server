/**
 * AI 助手悬浮球位置工具守卫。
 *
 * 钉两层：
 *   1. 行为：视口夹取、存储解析/序列化、受限存储容错；
 *   2. 接线：悬浮球确实绑定了 pointer 事件、拖拽态样式与复位键。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/ai-ball-drag.test.mts
 */
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { bodyOf, stripComments } from './guard-source.mts'
import {
  AI_BALL_DRAG_THRESHOLD,
  AI_BALL_MARGIN,
  AI_BALL_STORAGE_KEY,
  clampBallPosition,
  clearBallPosition,
  layoutViewportSize,
  parseStoredBallPosition,
  readBallPosition,
  saveBallPosition,
  serializeBallPosition,
} from '../src/utils/assistantBallPosition.ts'

let pass = 0
let fails = 0
function yes(cond: boolean, label: string) {
  if (cond) { pass++; console.log(`✓ ${label}`) }
  else { fails++; console.error(`✗ ${label}`) }
}

const ball = { width: 58, height: 58 }
const vp = { width: 1200, height: 800 }
const same = (a: { x: number; y: number }, b: { x: number; y: number }) =>
  a.x === b.x && a.y === b.y

// 常量
yes(AI_BALL_STORAGE_KEY === 'simmock.aiBall.pos', 'storage key 固定 simmock.aiBall.pos')
yes(AI_BALL_MARGIN === 8, '边距固定 8px')
yes(AI_BALL_DRAG_THRESHOLD === 4, '拖拽阈值固定 4px')

// clamp
yes(same(clampBallPosition({ x: 100, y: 100 }, ball, vp), { x: 100, y: 100 }), '视口内位置原样保留')
yes(same(clampBallPosition({ x: -50, y: -50 }, ball, vp), { x: 8, y: 8 }), '左上越界夹到 8px')
yes(same(clampBallPosition({ x: 9999, y: 9999 }, ball, vp), { x: 1134, y: 734 }), '右下越界夹到视口内')
yes(same(clampBallPosition({ x: NaN, y: Infinity }, ball, vp), { x: 8, y: 8 }), 'NaN/Infinity 回落左上边距')
yes(same(clampBallPosition({ x: 10, y: 10 }, ball, { width: 40, height: 40 }), { x: 0, y: 0 }), '视口小于球时贴 0 而不是负 margin')

// parse
yes(parseStoredBallPosition(null) === null, 'null → 无记录')
yes(parseStoredBallPosition('not json') === null, '非 JSON → 无记录')
yes(parseStoredBallPosition('{"x":1}') === null, '缺字段 → 无记录')
yes(parseStoredBallPosition('{"x":-1,"y":2}') === null, '负数 → 无记录')
yes(parseStoredBallPosition('{"x":"1","y":2}') === null, '字符串数字 → 无记录')
yes(parseStoredBallPosition('{"x":1,"y":2}')?.x === 1, '合法记录 → 取回 x')
yes(parseStoredBallPosition('{"x":99999,"y":2}')?.x === 99999, '超视口记录保留，交给 clamp 处理')

// serialize
yes(serializeBallPosition({ x: 10.6, y: 20.2 }) === '{"x":11,"y":20}', '序列化四舍五入到整数')

// 视口尺寸：fixed 的包含块是布局视口（不含经典滚动条），优先 clientWidth/Height
{
  const layout = layoutViewportSize(
    { clientWidth: 1185, clientHeight: 785 },
    { innerWidth: 1200, innerHeight: 800 },
  )
  yes(layout.width === 1185 && layout.height === 785, '有滚动条时用布局视口（clientWidth/Height）')
  const fallback = layoutViewportSize(
    { clientWidth: 0, clientHeight: 0 },
    { innerWidth: 1200, innerHeight: 800 },
  )
  yes(fallback.width === 1200 && fallback.height === 800, 'clientWidth 为 0 时回落 innerWidth/Height')
  const noDom = layoutViewportSize(null, null)
  yes(noDom.width === 0 && noDom.height === 0, '无 DOM 环境回落 0（守卫可加载）')
}

// storage 容错
{
  const map = new Map<string, string>()
  const stub = {
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => { map.set(k, v) },
    removeItem: (k: string) => { map.delete(k) },
  }
  saveBallPosition({ x: 12, y: 34 }, stub)
  yes(readBallPosition(stub)?.x === 12, 'stub storage 可写可读')
  clearBallPosition(stub)
  yes(readBallPosition(stub) === null, 'clear 后读回 null')
  const throwing = {
    getItem: () => { throw new Error('denied') },
    setItem: () => { throw new Error('denied') },
    removeItem: () => { throw new Error('denied') },
  }
  yes(readBallPosition(throwing) === null, '受限存储读取不抛，回落 null')
  yes((() => { try { saveBallPosition({ x: 1, y: 1 }, throwing); return true } catch { return false } })(), '受限存储写入静默')
}

// SFC 接线：源码形状断言（组件本体依赖 Vue 运行时，node 里只能钉形状）。
const root = fileURLToPath(new URL('..', import.meta.url))
const read = (p: string) => readFileSync(`${root}${p}`, 'utf8')
const stripHtml = (s: string) => s.replace(/<!--[\s\S]*?-->/g, '')
const dock = stripHtml(read('src/components/assistant/AiAssistantDock.vue'))

yes(/ref="ballEl"/.test(dock), '悬浮球绑定 ballEl')
yes(/:style="ballStyle"/.test(dock), '悬浮球应用位置样式')
yes(/@pointerdown="onBallPointerDown"/.test(dock), 'pointerdown 接线')
yes(/@pointermove="onBallPointerMove"/.test(dock), 'pointermove 接线')
yes(/@pointerup="onBallPointerUp"/.test(dock), 'pointerup 接线')
yes(/@pointercancel="onBallPointerCancel"/.test(dock), 'pointercancel 接线')
yes(/@click="onBallClick"/.test(dock), 'click 走 onBallClick（拖拽后抑制）')
yes(/@contextmenu\.prevent="resetBall"/.test(dock), '右键复位接线')
yes(/@keydown="onBallKeydown"/.test(dock), '键盘微调接线')
yes(/\.ai-ball\s*\{[^}]*touch-action:\s*none/.test(dock), '悬浮球 touch-action:none')
yes(/\.ai-ball\.dragging\s*\{[^}]*cursor:\s*grabbing/.test(dock), '拖拽态光标 grabbing')
yes(/\.ai-ball\.dragging:hover\s*\{[^}]*transform:\s*none/.test(dock), '拖拽态禁用 hover 位移')

const zh = read('src/locales/zh-CN/aiAssistant.ts')
const en = read('src/locales/en/aiAssistant.ts')
yes(/ballHint:/.test(zh) && /ballHint:/.test(en), '中英文都有 ballHint')
yes(/simmock\.aiBall\.pos/.test(read('src/utils/assistantBallPosition.ts')), '存储键含 simmock 前缀')

// 处理函数体：只钉模板接线挡不住“逻辑被删但接线还在”（评审 Important #2/#3）。
const dockCode = stripComments(dock)
const fnBody = (marker: string) => bodyOf(dockCode, marker)
const clickBody = fnBody('function onBallClick(')
yes(/if\s*\(\s*suppressBallClick\s*\)/.test(clickBody), 'onBallClick 有 click 抑制分支')
yes(/suppressBallClick\s*=\s*false/.test(clickBody), 'onBallClick 解除一次性标记')
yes(/toggle\(\)/.test(clickBody), 'onBallClick 未抑制时打开面板')
const endBody = fnBody('function endBallDrag(')
yes(/suppressBallClick\s*=\s*true/.test(endBody), '拖拽结束设置抑制标记')
const moveBody = fnBody('function onBallPointerMove(')
yes(/AI_BALL_DRAG_THRESHOLD/.test(moveBody), '拖拽使用 4px 阈值')
yes(/layoutViewportSize\(\)/.test(moveBody), '拖拽夹取用布局视口')
yes(!/window\.innerWidth/.test(moveBody), '拖拽不使用 innerWidth（滚动条会遮球）')
yes(/width:\s*drag\.width/.test(moveBody), '拖拽尺寸来自按下时的布局测量')
const downBody = fnBody('function onBallPointerDown(')
yes(/ballLayoutRect\(\)/.test(downBody), '拖拽起点用布局坐标')
yes(!/getBoundingClientRect/.test(downBody), '拖拽起点不用 rect（hover 变换会漂移）')
yes(/ballLayoutRect\(\)/.test(fnBody('function clampBallIntoViewport(')), 'resize 夹取用布局坐标')
yes(/ballLayoutRect\(\)/.test(fnBody('function onBallKeydown(')), '键盘微调用布局坐标')
const resetBody = fnBody('function resetBall(')
yes(/clearBallPosition\s*\(/.test(resetBody), '复位清除 storage 记录')
yes(/layoutViewportSize\(\)/.test(fnBody('function clampBallIntoViewport(')), 'resize 夹取用布局视口')
yes(/layoutViewportSize\(\)/.test(fnBody('function onBallKeydown(')), '键盘夹取用布局视口')

// 任何抽屉/弹窗打开时悬浮球都不得位移或隐藏：overlay 栈只用于上下文识别。
yes(!/is-overlay-open/.test(dockCode), '悬浮球不随任何浮层位移/隐藏（已移除 is-overlay-open）')
yes(!/BALL_STAY_OVERLAY_KEYS/.test(dockCode), '不再维护逐浮层的让位白名单')
yes(/activeOverlayKey\s*=\s*computed\(\(\)\s*=>\s*overlayStore\.current\?\.key/.test(dockCode),
  'overlay 栈仍用于助手上下文识别')

if (fails) { console.error(`\n${fails} 项失败`); process.exit(1) }
console.log(`\n${pass} 项通过`)
