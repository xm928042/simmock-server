/**
 * 左侧菜单布局稳定性运行时验收（2026-11-17）。
 *
 * 缺陷：App.vue 的 router-view 以 route.path 为 key，点左侧菜单会整棵重建
 * AppShell（项目卡数据异步、悬停预览态是组件局部 ref），于是：
 *   ① 项目卡闪回「加载中」，端点行消失 → 项目卡矮 24px，下方菜单上跳再落回；
 *   ② hover 模式下鼠标停在 rail 上点菜单，预览被收起 → rail 在指针下闪缩。
 *
 * 本脚本在真实浏览器里按 rAF 逐帧采样，跑两个场景：
 *   expanded  —— 常驻展开，点「全局变量」：项目卡高度 / 菜单 y / 主内容 x 必须不变；
 *   collapsed —— 常驻收起 + 悬停预览，悬停展开后点菜单：rail 宽 / 菜单 y /
 *                主内容 x 必须不变，且移开鼠标后 rail 仍能收回 64px。
 *
 * 2026-11-17 用户实测第二轮追加场景：
 *   rapid-leave —— 点菜单后 80ms 快速移出鼠标，rail 必须收回。重挂后浏览器
 *                不对已脱离 DOM 的旧 rail 补发 mouseleave，onRailLeave 永不
 *                执行，rail 曾永久卡 232px；现由 railRuntime 的模块级定时器 +
 *                pointermove 安全网兜底。⚠️ 慢速场景（等 2.6s 才移鼠标）落在
 *                竞态窗口之外，抓不到这个缺陷 —— 窗口内的快速移出必须单测。
 *                （「预览展开时整体右移让位」曾一并实现，用户裁决撤销：保留
 *                纯浮层，不做让位。）
 *
 * 前置：后端 8000、前端 5173 已启动。用法：
 *   node scripts/rail-nav-stability.runtime.mjs
 * 可选环境变量：AUDIT_BASE_URL / AUDIT_API_URL / AUDIT_USERNAME /
 *   AUDIT_PASSWORD / AUDIT_PROJECT_ID
 */
import { chromium } from 'playwright'

const BASE = process.env.AUDIT_BASE_URL ?? 'http://127.0.0.1:5173'
const API = process.env.AUDIT_API_URL ?? 'http://127.0.0.1:8000'
const USER = process.env.AUDIT_USERNAME ?? 'admin'
const PASS = process.env.AUDIT_PASSWORD ?? 'SimMockDev!2026'

const lr = await fetch(`${API}/api/auth/login`, {
  method: 'POST',
  headers: { 'Content-Type': 'application/json' },
  body: JSON.stringify({ username: USER, password: PASS }),
})
if (!lr.ok) throw new Error(`登录失败 ${lr.status}: ${await lr.text()}`)
const token = (await lr.json()).access_token

let projectId = Number.parseInt(process.env.AUDIT_PROJECT_ID ?? '', 10)
if (!Number.isFinite(projectId)) {
  const pr = await fetch(`${API}/api/projects`, { headers: { Authorization: `Bearer ${token}` } })
  if (!pr.ok) throw new Error(`项目列表失败 ${pr.status}`)
  const data = await pr.json()
  projectId = (Array.isArray(data) ? data : data.items ?? [])[0]?.id
}
if (!projectId) throw new Error('没有可用项目')

const browser = await chromium.launch({ headless: true })
let failures = 0

/** 一帧快照用 querySelector 现取 —— 重建后节点会换，不能缓存引用。 */
function installSampler() {
  window.__samples = []
  window.__sampling = true
  const t0 = performance.now()
  function read() {
    const box = document.querySelector('.proj-box')
    const rail = document.querySelector('.app-rail')
    const main = document.querySelector('.app-main')
    const name = document.querySelector('.proj-name')
    const navs = [...document.querySelectorAll('.rail-nav .nav-item')]
    const target = navs.find((n) => (n.getAttribute('aria-label') || '').includes('全局变量')) || navs[0]
    return {
      t: Math.round(performance.now() - t0),
      boxH: box ? +box.getBoundingClientRect().height.toFixed(2) : null,
      railW: rail ? +rail.getBoundingClientRect().width.toFixed(2) : null,
      mainX: main ? +main.getBoundingClientRect().x.toFixed(2) : null,
      navY: target ? +target.getBoundingClientRect().y.toFixed(2) : null,
      name: name?.textContent?.trim() ?? null,
      placeholder: !!document.querySelector('.proj-endpoint.is-placeholder'),
    }
  }
  window.__readState = read
  function tick() {
    if (!window.__sampling) return
    window.__samples.push(read())
    if (performance.now() - t0 < 2500) requestAnimationFrame(tick)
  }
  requestAnimationFrame(tick)
}

async function runScenario({ collapsed }) {
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } })
  await ctx.addInitScript(
    ({ t, collapsed }) => {
      localStorage.setItem('simmock:token', t)
      localStorage.setItem('simmock:lang', 'zh-CN')
      localStorage.setItem('simmock.rail.collapsed.v2', collapsed ? '1' : '0')
      localStorage.setItem('simmock.rail.hover-peek.v2', collapsed ? '1' : '0')
    },
    { t: token, collapsed },
  )
  const page = await ctx.newPage()
  const errors = []
  page.on('pageerror', (e) => errors.push(String(e)))
  /* 项目详情 GET 计数：AppShell 与 WorkbenchView 同一次重挂都会要这份数据，
     共用 loadProjectShared 后一次导航只准发 1 个请求。 */
  const projectGets = []
  page.on('request', (r) => {
    const u = new URL(r.url())
    if (r.method() === 'GET' && /^\/api\/v1\/projects\/\d+$/.test(u.pathname)) projectGets.push(u.pathname)
  })
  await page.goto(`${BASE}/projects/${projectId}/workbench`, { waitUntil: 'networkidle' })
  await page.waitForTimeout(800)
  const initialProjectGets = projectGets.length
  projectGets.length = 0

  if (collapsed) {
    await page.mouse.move(30, 420)
    await page.waitForTimeout(600)
    const w = await page.evaluate(() => {
      const rail = document.querySelector('.app-rail')
      return rail ? +rail.getBoundingClientRect().width.toFixed(2) : null
    })
    if (w === null || w < 200) throw new Error(`悬停预览没展开（railW=${w}）`)
  }

  await page.evaluate(installSampler)
  await page.getByRole('link', { name: '全局变量' }).click()
  await page.waitForTimeout(2600)
  const samples = await page.evaluate(() => window.__samples)
  const after = await page.evaluate(() => window.__readState())

  // 悬停模式：移开鼠标后必须能收回，证明预览态没被"永久钉死"
  let collapsedBack = null
  if (collapsed) {
    await page.mouse.move(900, 420)
    await page.waitForTimeout(600)
    collapsedBack = await page.evaluate(() => window.__readState().railW)
  }

  const range = (key) => {
    const vals = samples.map((s) => s[key]).filter((v) => v != null)
    return vals.length ? Math.round((Math.max(...vals) - Math.min(...vals)) * 100) / 100 : null
  }
  const result = {
    scenario: collapsed ? 'collapsed+peek' : 'expanded',
    samples: samples.length,
    boxH_shift: range('boxH'),
    railW_shift: range('railW'),
    mainX_shift: range('mainX'),
    navY_shift: range('navY'),
    loading_frames: samples.filter((s) => s.name === '加载中…' || s.name === '加载中').length,
    placeholder_frames: samples.filter((s) => s.placeholder).length,
    initialProjectGets,
    clickProjectGets: projectGets.length,
    final: after,
    collapsedBack,
    pageErrors: errors,
  }
  console.log(JSON.stringify(result))

  const modeExpected = collapsed ? 'collapsed+peek' : 'expanded'
  const checks = [
    [result.navY_shift === 0, `${modeExpected}: 菜单 y 不得位移（实得 ${result.navY_shift}px）`],
    [result.boxH_shift === 0, `${modeExpected}: 项目卡高度不得变化（实得 ${result.boxH_shift}px）`],
    [result.mainX_shift === 0, `${modeExpected}: 主内容 x 不得位移（实得 ${result.mainX_shift}px）`],
    [result.railW_shift === 0, `${modeExpected}: rail 宽不得闪缩（实得 ${result.railW_shift}px）`],
    [result.initialProjectGets === 1, `${modeExpected}: 首次进入只发 1 个项目详情请求（实得 ${result.initialProjectGets}）`],
    [result.clickProjectGets <= 1, `${modeExpected}: 点一次菜单最多 1 个项目详情请求（实得 ${result.clickProjectGets}；同一次导航复用快照可为 0）`],
    [result.pageErrors.length === 0, `${modeExpected}: 无 pageerror`],
  ]
  if (collapsed) {
    checks.push([Math.round(collapsedBack) === 64, `collapsed: 移开鼠标后 rail 收回 64px（实得 ${collapsedBack}）`])
  }
  for (const [ok, label] of checks) {
    console.log(`${ok ? '✓' : '✗'} ${label}`)
    if (!ok) failures++
  }
  await ctx.close()
}

/**
 * 冷加载：直接打开工作台，并把项目详情 GET 人为拖慢 —— 项目卡必须先渲染
 * 占位行（同高），数据到达后高度不得变化。
 */
async function runColdScenario() {
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } })
  await ctx.addInitScript((t) => {
    localStorage.setItem('simmock:token', t)
    localStorage.setItem('simmock:lang', 'zh-CN')
    localStorage.removeItem('simmock.rail.collapsed.v2')
    localStorage.removeItem('simmock.rail.hover-peek.v2')
  }, token)
  await ctx.addInitScript(installSampler)
  const page = await ctx.newPage()
  const errors = []
  page.on('pageerror', (e) => errors.push(String(e)))
  await page.route('**/api/projects/*', async (route) => {
    if (route.request().method() === 'GET') await new Promise((r) => setTimeout(r, 900))
    await route.continue()
  })
  await page.goto(`${BASE}/projects/${projectId}/workbench`, { waitUntil: 'domcontentloaded' })
  await page.waitForTimeout(2800)
  const samples = await page.evaluate(() => window.__samples ?? [])

  const vals = (key) => samples.map((s) => s[key]).filter((v) => v != null)
  const shift = (key) => {
    const v = vals(key)
    return v.length ? Math.round((Math.max(...v) - Math.min(...v)) * 100) / 100 : null
  }
  const result = {
    scenario: 'cold+slow',
    samples: samples.length,
    boxH_shift: shift('boxH'),
    navY_shift: shift('navY'),
    mainX_shift: shift('mainX'),
    loading_frames: samples.filter((s) => s.name === '加载中…' || s.name === '加载中').length,
    placeholder_frames: samples.filter((s) => s.placeholder).length,
    pageErrors: errors,
  }
  console.log(JSON.stringify(result))
  const checks = [
    [result.placeholder_frames > 0, `cold+slow: 占位行确实出现过（${result.placeholder_frames} 帧）`],
    [result.boxH_shift === 0, `cold+slow: 项目卡高度不得变化（实得 ${result.boxH_shift}px）`],
    [result.navY_shift === 0, `cold+slow: 菜单 y 不得位移（实得 ${result.navY_shift}px）`],
    [result.mainX_shift === 0, `cold+slow: 主内容 x 不得位移（实得 ${result.mainX_shift}px）`],
    [result.pageErrors.length === 0, 'cold+slow: 无 pageerror'],
  ]
  for (const [ok, label] of checks) {
    console.log(`${ok ? '✓' : '✗'} ${label}`)
    if (!ok) failures++
  }
  await ctx.close()
}

/**
 * rapid-leave：点菜单后 80ms 快速移出鼠标（落在重挂竞态窗口内），
 * rail 必须收回 64。对照：慢速移出（collapsed 场景的 collapsedBack）落在
 * 窗口之外，抓不到 mouseleave 缺失。
 * 同场验证预览是纯浮层（裁决保留）：展开态主内容 mainX 保持 64 不动。
 */
async function runRapidLeaveScenario() {
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } })
  await ctx.addInitScript((t) => {
    localStorage.setItem('simmock:token', t)
    localStorage.setItem('simmock:lang', 'zh-CN')
    localStorage.setItem('simmock.rail.collapsed.v2', '1')
    localStorage.setItem('simmock.rail.hover-peek.v2', '1')
  }, token)
  const page = await ctx.newPage()
  const errors = []
  page.on('pageerror', (e) => errors.push(String(e)))
  await page.goto(`${BASE}/projects/${projectId}/workbench`, { waitUntil: 'networkidle' })
  await page.waitForTimeout(600)

  // 悬停展开预览
  await page.mouse.move(30, 420)
  await page.waitForTimeout(400)
  const peek = await page.evaluate(() => ({
    railW: +document.querySelector('.app-rail').getBoundingClientRect().width.toFixed(2),
    mainX: +document.querySelector('.app-main').getBoundingClientRect().x.toFixed(2),
  }))

  // 点菜单后 80ms 快速移出（竞态窗口内）
  await page.getByRole('link', { name: '全局变量' }).click()
  await page.waitForTimeout(80)
  await page.mouse.move(800, 400)
  await page.waitForTimeout(1200) // 300ms 收回延迟 + 220ms 过渡 + 余量
  const railW = await page.evaluate(() =>
    +document.querySelector('.app-rail').getBoundingClientRect().width.toFixed(2))
  const mainX = await page.evaluate(() =>
    +document.querySelector('.app-main').getBoundingClientRect().x.toFixed(2))

  const checks = [
    [Math.round(peek.railW) === 232, `rapid-leave: 悬停预览展开 232（实得 ${peek.railW}）`],
    [Math.round(peek.mainX) === 64,
      `rapid-leave: 预览是纯浮层，主内容 mainX 保持 64（实得 ${peek.mainX}）`],
    [Math.round(railW) === 64,
      `rapid-leave: 点菜单后快速移出，rail 收回 64（实得 ${railW}；卡 232 即缺陷复现）`],
    [Math.round(mainX) === 64, `rapid-leave: 主内容回 64（实得 ${mainX}）`],
    [errors.length === 0, 'rapid-leave: 无 pageerror'],
  ]
  for (const [ok, label] of checks) {
    console.log(`${ok ? '✓' : '✗'} ${label}`)
    if (!ok) failures++
  }
  await ctx.close()
}

await runScenario({ collapsed: false })
await runScenario({ collapsed: true })
await runColdScenario()
await runRapidLeaveScenario()
await browser.close()
console.log(failures === 0 ? '\n全部通过' : `\n${failures} 项失败`)
process.exit(failures === 0 ? 0 : 1)
