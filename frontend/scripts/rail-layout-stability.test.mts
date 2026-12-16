/**
 * 左侧菜单「点击后布局不动」回归守卫（2026-11-17）。
 *
 * 缺陷（用户实测）：点左侧菜单时整页抖动。根因有两层，必须同时钉住：
 *   ① App.vue 的 router-view 以 route.path 为 key，点菜单会整棵重建 AppShell。
 *      project 是异步数据：重建首帧为 null → 端点行 v-if 消失 → 项目卡矮
 *      24px → 下方菜单整体上跳，GET 回来再落回。
 *   ② 悬停预览态是组件局部 ref：hover 模式下鼠标停在 rail 上点菜单，重建后
 *      预览被收起 → rail 在指针下方从 232 闪缩到 64（菜单 y 位移 121.89px）。
 *
 * 修法：
 *   - 项目/角色快照放到 utils/railRuntime（跨挂载），重挂首帧直接有内容；
 *   - 数据未就绪时渲染与真实端点行同 class / 同子元素的占位行，高度由同一套
 *     字体与 padding 决定（禁写死 height/padding，字体缩放也不失配）；
 *   - 悬停预览态同样放模块级，并只在 hover 模式 + 常驻收起时允许为 true；
 *   - 登出必须 resetRailRuntime，避免下一个账号看到上一个账号的项目名。
 *
 * 行为级证据见 scripts/rail-nav-stability.runtime.mjs（rAF 逐帧采样，
 * 覆盖 expanded / collapsed+peek / cold+slow 三场景；变异验证记录在本文件末尾）。
 *
 * 跑法：node --experimental-strip-types scripts/rail-layout-stability.test.mts
 */
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { parse } from 'vue/compiler-sfc'
import { classOf, collectElements, directiveOf, normExpr, staticAttr } from './guard-sfc.mts'
import { topRule } from './guard-css.mts'
import {
  readRailNavScrollTop,
  resetRailRuntime,
  writeRailNavScrollTop,
} from '../src/utils/railRuntime.ts'

let pass = 0
let fails = 0
function yes(cond: boolean, label: string, detail = '') {
  if (cond) { pass++; console.log(`✓ ${label}`) }
  else { fails++; console.error(`✗ ${label}${detail ? `\n    ${detail}` : ''}`) }
}

const root = fileURLToPath(new URL('..', import.meta.url))
const read = (p: string) => readFileSync(`${root}${p}`, 'utf8')

const shell = read('src/components/AppShell.vue')
const runtime = read('src/utils/railRuntime.ts')
const { descriptor } = parse(shell)
const els = collectElements(descriptor.template?.ast)
const css = (descriptor.styles ?? []).map((s) => s.content).join('\n')
const script = /<script setup lang="ts">([\s\S]*?)<\/script>/.exec(shell)?.[1] ?? ''

console.log('\n== 1) 端点行占位：同 class、同子元素、紧跟 v-if 按钮 ==')
{
  const ph = els.find(({ node }) =>
    node.type === 1 &&
    node.tag === 'div' &&
    classOf(node).includes('proj-endpoint') &&
    classOf(node).includes('is-placeholder'))
  yes(!!ph, '存在 .proj-endpoint.is-placeholder 占位行')
  yes(!!directiveOf(ph?.node, 'else'), '占位行走 v-else（与真实行互斥，不会同时出现）')

  const parent = ph?.ancestors.at(-1)
  const kids = parent?.children ?? []
  const idx = kids.findIndex((k: any) => k === ph?.node)
  const prev = idx > 0 ? kids[idx - 1] : null
  yes(!!prev && prev.type === 1 && prev.tag === 'button' && classOf(prev).includes('proj-endpoint'),
    '占位行紧跟在真实端点按钮之后')
  const vIf = normExpr(directiveOf(prev, 'if')?.exp?.content ?? '')
  yes(vIf.includes('project') && vIf.includes('mockEndpoint'),
    `真实行仍以 project && mockEndpoint 就绪为条件（实得 ${vIf}）`)

  const kidsOfPh = ph?.node.children ?? []
  yes(kidsOfPh.some((k: any) => k.type === 1 && classOf(k).includes('pe-url')),
    '占位行含 .pe-url（继承端点行的字号/行高）')
  yes(kidsOfPh.some((k: any) => k.type === 1 && classOf(k).includes('pe-icon')),
    '占位行含 .pe-icon（与真实行同一套 flex 高度）')
}

console.log('\n== 2) 占位行样式只去交互，不改几何 ==')
{
  const body = topRule(css, '.proj-endpoint.is-placeholder')
  yes(!!body, '定义了 .proj-endpoint.is-placeholder 规则')
  yes(/pointer-events:\s*none/.test(body), '占位行不可点击')
  const geometry = ['height', 'min-height', 'max-height', 'padding', 'margin', 'font-size', 'line-height']
    .filter((p) => new RegExp(`(^|;|\\s)${p}\\s*:`).test(body))
  yes(geometry.length === 0,
    '占位行不写死任何几何/字体属性（写死就会与真实行脱钩）',
    `发现：${geometry.join(', ')}`)
}

console.log('\n== 3) 项目/角色快照跨挂载（重挂首帧不再闪「加载中」）==')
{
  yes(/export const railPeekOpen = ref\(false\)/.test(runtime),
    'railPeekOpen 是模块级 ref（跨 AppShell 重建保留）')
  yes(/export function resetRailRuntime\([\s\S]*?railPeekOpen\.value = false/.test(runtime),
    'resetRailRuntime 会清掉预览态')
  yes(/export function readRailProjectCache/.test(runtime) && /projectCache = \{ id, project \}/.test(runtime),
    '项目快照有读/写且键带 id')
  yes(/export function readRailRoleCache/.test(runtime) && /roleCache = \{ id, role \}/.test(runtime),
    '角色快照有读/写且键带 id')

  yes(/railPeekOpen,/.test(script) && /from '@\/utils\/railRuntime'/.test(script),
    'AppShell 从 railRuntime 引入 railPeekOpen')
  yes(!/const railPeekOpen = ref\(/.test(script),
    'AppShell 不再声明局部 railPeekOpen（否则重建即收起预览）')
  yes(/railPeekOpen\.value = false/.test(script) && /railHoverPeek\.value \|\| !collapsed\.value/.test(script),
    '挂载时只在不满足「悬停模式 + 常驻收起」时清预览态')

  yes(/const project = ref<Project \| null>\(readRailProjectCache\(currentProjectId\.value\)\)/.test(script),
    'project 初值来自跨挂载快照')
  yes(/project\.value = readRailProjectCache\(id\)/.test(script),
    'watch 内先同步读快照')
  yes(!/async \(id\) => \{\s*project\.value = null/.test(script),
    'watch 开头不再无条件清空 project（那是 24px 上跳的直接来源）')
  yes(/writeRailProjectCache\(id, data\)/.test(script),
    '拉取成功后写回快照')
  yes(/readRailRoleCache\(currentProjectId\.value\)/.test(script) &&
     /writeRailRoleCache\(id, next\)/.test(script) &&
     /clearRailRoleCache\(id\)/.test(script),
    '角色同样读快照 / 成功后写回 / 失败时按 id 清掉')

  const logout = /if \(cmd === 'logout'\) \{([\s\S]*?)\n  \}/.exec(script)?.[1] ?? ''
  yes(/resetRailRuntime\(\)/.test(logout),
    '登出显式 resetRailRuntime（模块级快照不落 storage，logoutSweep 清不到）')
}

console.log('\n== 4) 项目详情同一次导航只请求一次 ==')
{
  const loader = read('src/utils/projectLoader.ts')
  yes(/export function loadProjectShared/.test(loader), '存在共享加载器 loadProjectShared')
  yes(/export function beginProjectNav/.test(loader), '导航纪元由 beginProjectNav 推进')
  yes(/hit\.epoch === navEpoch/.test(loader), '同一纪元直接复用结果（挂载有先后/慢 chunk 也不重复发）')
  const app = read('src/App.vue')
  yes(/beginProjectNav\(\)/.test(app), 'App.vue 在路由变化时推进纪元（上一页快照作废）')

  const consumers = [
    'src/components/AppShell.vue',
    'src/views/WorkbenchView.vue',
    'src/views/ProjectSettingsView.vue',
    'src/components/ProjectDatasourceTab.vue',
  ]
  for (const f of consumers) {
    const src = read(f)
    yes(src.includes('loadProjectShared') && !/await getProject\(/.test(src),
      `${f} 走共享加载器，不再直接 getProject`)
  }

  /* 写操作之后必须 force：同纪元快照可能早于写操作 */
  const settings = read('src/views/ProjectSettingsView.vue')
  yes(/loadProject\(true\)/.test(settings), 'owner 转让后强制刷新（不读变更前快照）')
  const ds = read('src/components/ProjectDatasourceTab.vue')
  yes(/reload\(true\)/.test(ds), '默认数据源变更后强制刷新')
}

console.log('\n== 5) 左侧菜单滚动位置跨挂载保留 ==')
{
  yes(/export function readRailNavScrollTop/.test(runtime) &&
     /export function writeRailNavScrollTop/.test(runtime),
    'railRuntime 导出 readRailNavScrollTop / writeRailNavScrollTop')
  yes(/export function resetRailRuntime\([\s\S]*?railNavScrollTop = 0/.test(runtime),
    'resetRailRuntime 会将 railNavScrollTop 清零')

  const navEl = els.find(({ node }) =>
    node.type === 1 &&
    node.tag === 'nav' &&
    classOf(node).includes('rail-nav'))
  yes(!!navEl, 'AppShell 模板存在 <nav class="rail-nav">')
  const navRefAttr = navEl ? staticAttr(navEl.node, 'ref') : ''
  yes(navRefAttr === 'railNavRef', `<nav class="rail-nav"> 绑定 ref="railNavRef"（实得 ${navRefAttr || '无'}）`)
  const scrollDir = (navEl?.node?.props || []).find((p: any) =>
    p.type === 7 && p.name === 'on' && (p.arg?.content ?? p.arg) === 'scroll')
  const scrollModifiers: string[] = scrollDir?.modifiers?.map((m: any) => m?.content ?? m) ?? []
  const scrollHandler = normExpr(scrollDir?.exp?.content ?? '')
  yes(
    Boolean(scrollDir) && scrollModifiers.includes('passive') && scrollHandler === 'onRailNavScroll',
    `<nav class="rail-nav"> 绑定 @scroll.passive="onRailNavScroll"（实得 ${scrollHandler || '无'}）`,
  )

  yes(
    /readRailNavScrollTop/.test(script) &&
    /writeRailNavScrollTop/.test(script) &&
    /from '@\/utils\/railRuntime'/.test(script),
    'AppShell 从 @/utils/railRuntime 引入 readRailNavScrollTop / writeRailNavScrollTop',
  )
  yes(
    /onMounted\(\(\) => \{[\s\S]*?readRailNavScrollTop\(\)[\s\S]*?railNavRef\.value\.scrollTop\s*=/.test(script),
    'AppShell 在 onMounted 中同步恢复 railNavRef.value.scrollTop',
  )
  yes(
    /onBeforeUnmount\(\(\) => \{[\s\S]*?authStore\.token[\s\S]*?writeRailNavScrollTop\(railNavRef\.value\.scrollTop\)/.test(script),
    'AppShell 在 onBeforeUnmount 中受 authStore.token 守卫后写回 scrollTop',
  )
  yes(
    /function onRailNavScroll\(\) \{[\s\S]*?authStore\.token[\s\S]*?writeRailNavScrollTop\(railNavRef\.value\.scrollTop\)/.test(script),
    'AppShell 在 onRailNavScroll 中受 authStore.token 守卫后记录 scrollTop',
  )

  resetRailRuntime()
  yes(readRailNavScrollTop() === 0, 'resetRailRuntime 后 readRailNavScrollTop 为 0')
  writeRailNavScrollTop(245.5)
  yes(readRailNavScrollTop() === 245.5, 'writeRailNavScrollTop 保留高分屏小数像素')
  writeRailNavScrollTop(-10)
  yes(readRailNavScrollTop() === 0, 'writeRailNavScrollTop 负值安全归一为 0')
  writeRailNavScrollTop(Number.NaN)
  yes(readRailNavScrollTop() === 0, 'writeRailNavScrollTop NaN 安全归一为 0')
  writeRailNavScrollTop(Number.POSITIVE_INFINITY)
  yes(readRailNavScrollTop() === 0, 'writeRailNavScrollTop Infinity 安全归一为 0')
  writeRailNavScrollTop(120)
  resetRailRuntime()
  yes(readRailNavScrollTop() === 0, '再次 resetRailRuntime 后清零为 0')
}

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails) process.exit(1)
console.log('全部通过')

/**
 * 变异验证记录（2026-11-17，行为级由 rail-nav-stability.runtime.mjs 判定）：
 *  A. project 初值改回 null + watch 开头 project.value = null + 占位行 v-if="false"
 *     ⇒ expanded/collapsed 菜单 y 与卡高各位移 24px；cold+slow 占位 0 帧；探针 7 项红。
 *  B. 挂载时无条件 railPeekOpen.value = false（模拟旧的局部 ref）
 *     ⇒ collapsed+peek 场景 rail 宽位移 168px、菜单 y 位移 121.89px；探针 3 项红。
 *  两次变异均从备份还原，并用同一脚本复跑全绿。
 */
