/**
 * 全站对比度扫描（项目 D Task 6；复核 I-5 加固）
 *
 * 为什么是独立 e2e 而不是 npm test：要真浏览器 + 真后端（登录态、真实数据），
 * 静态守卫只能算 token 与样式，算不出「元素最终落在什么底色上」。
 *
 * 口径：
 *   - 只扫可见、有自身文本的叶子元素（图标按钮没有文本，不参与文字对比度）
 *   - 背景按祖先链逐层做 alpha 合成（半透明 chip 的底色是算出来的，不是猜的）
 *   - 正文 4.5:1；大字（≥24px，或 ≥18.66px 且粗体）3:1 —— WCAG 1.4.3
 *   - 主题轴：mp.codeTheme = light | dark。B 与 D 共用 <html data-theme>，
 *     所以浅色轮次同时覆盖「代码面板默认浅色」这一面（复核 C-1 的漏检面）。
 *   - 豁免（脚本内写明理由）：
 *       * 禁用控件：WCAG 对 inactive 组件豁免
 *       * .el-switch__action：开关的白色圆钮是形状不是文字
 *       * .monaco-editor：内部由 Monaco 主题渲染，computed color 与最终像素
 *         不同口径（行内 token 的配色由 monacoThemes 单测覆盖）
 *       * .pa-sep / .tp-bar：装饰分隔符与色板条（无文本语义）
 *   - 每个页面有 ready 选择器与最小扫描数：页面没渲染 / 路由被改成空态时
 *     直接失败，不能靠「0 违例」真空通过。
 *   - 项目/接口 id 未显式给定时自动发现（取第一个含接口的项目），避免写死
 *     的 id 在库重建后指向不存在的资源。
 *
 * 已知边界：背景只读 backgroundColor，渐变/图片底按最近纯色底近似；弹窗、
 * 下拉、tooltip 只在打开状态下才存在，本脚本只覆盖 AI 助手停靠栏与登录页
 * 两个常驻面。
 *
 * 跑法（vite dev 5173 + 后端 8000 均在跑）：
 *   node e2e/dark-contrast.cjs
 *   DARK_E2E_THEME=light node e2e/dark-contrast.cjs
 * 环境变量：
 *   DARK_E2E_BASE / DARK_E2E_USER / DARK_E2E_PASS / DARK_E2E_PROJECT / DARK_E2E_API
 *   DARK_E2E_THEME=light|dark（默认 dark）
 * 产物：/tmp/dark-shots-<theme>/<page>.png（全页）
 */
const { chromium } = require('playwright')
const fs = require('node:fs')
const path = require('node:path')

const BASE = process.env.DARK_E2E_BASE || 'http://localhost:5173'
const USER = process.env.DARK_E2E_USER || 'admin'
const PASS = process.env.DARK_E2E_PASS || 'SimMockDev!2026'
const THEME = process.env.DARK_E2E_THEME === 'light' ? 'light' : 'dark'
const SHOTS = process.env.DARK_E2E_SHOTS || `/tmp/dark-shots-${THEME}`

/** 页内扫描：返回 { scanned, violations[] }。注入到 evaluate，不能引用外部变量。 */
function scanPage(arg) {
  const { scope } = arg
  const parse = (s) => {
    const m = (s || '').match(/rgba?\(([\d.]+),\s*([\d.]+),\s*([\d.]+)(?:,\s*([\d.]+))?\)/)
    return m ? { rgb: [+m[1], +m[2], +m[3]], a: m[4] === undefined ? 1 : +m[4] } : null
  }
  const lin = (c) => {
    const v = c / 255
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4
  }
  const lum = ([r, g, b]) => 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
  const over = (fg, bg) => {
    const a = fg.a + bg.a * (1 - fg.a)
    return {
      rgb: [0, 1, 2].map((i) => (fg.rgb[i] * fg.a + bg.rgb[i] * bg.a * (1 - fg.a)) / a),
      a,
    }
  }
  /** 渐变底近似：取渐变里第一枚不透明色（登录页、主按钮都是深色渐变）。
      只读 backgroundColor 时这些面会被当成白底，白色文字会假报 1:1。 */
  const gradientBase = (img) => {
    if (!img || img === 'none' || !img.includes('gradient')) return null
    const cs = [...img.matchAll(/rgba?\([^)]*\)/g)]
      .map((m) => parse(m[0]))
      .filter((c) => c && c.a > 0)
    return cs.find((c) => c.a === 1) || cs[cs.length - 1] || null
  }
  /** 祖先链合成：从最底层（html）往上叠，得到元素真实底色。
      同一元素内 background-image 画在 background-color 之上。 */
  const effBg = (el) => {
    const layers = []
    for (let n = el; n; n = n.parentElement) {
      const st = getComputedStyle(n)
      const g = gradientBase(st.backgroundImage)
      const c = parse(st.backgroundColor)
      if (g) layers.push(g)
      if (c && c.a > 0) layers.push(c)
    }
    let bg = { rgb: [255, 255, 255], a: 1 }
    for (let i = layers.length - 1; i >= 0; i--) bg = over(layers[i], bg)
    return bg
  }
  const ratio = (a, b) => {
    const [hi, lo] = [lum(a), lum(b)].sort((x, y) => y - x)
    return (hi + 0.05) / (lo + 0.05)
  }
  const label = (el) => {
    const cls = el.className && el.className.split
      ? '.' + el.className.split(' ').filter(Boolean).slice(0, 3).join('.')
      : ''
    return el.tagName.toLowerCase() + cls
  }
  const SELECTOR = [
    'h1', 'h2', 'h3', 'h4', 'p', 'span', 'td', 'th', 'label', 'a', 'button', 'li', 'code',
    '.el-button', '.el-table__cell', '.el-tabs__item', '.mp-item-desc',
    '.el-form-item__label', '.el-message__content',
    '.el-dropdown-menu__item', '.el-select-dropdown__item', '.el-message-box__content',
  ].join(',')
  const root = scope ? document.querySelector(scope) : document.body
  if (!root) return { scanned: 0, violations: [], error: 'scope missing' }
  const violations = []
  let scanned = 0
  const nodes = [root, ...root.querySelectorAll(SELECTOR)]
  for (const el of nodes) {
    if (el === root) continue
    if (el.closest('[disabled], .is-disabled, [aria-disabled="true"]')) continue
    if (el.closest('.el-switch__action')) continue
    if (el.closest('.monaco-editor')) continue
    if (el.closest('.pa-sep, .tp-bar')) continue
    if (el.childElementCount > 0) continue
    const txt = (el.textContent || '').trim()
    if (!txt) continue
    const st = getComputedStyle(el)
    if (st.display === 'none' || st.visibility === 'hidden' || el.getClientRects().length === 0) continue
    const fg = parse(st.color)
    if (!fg) continue
    let alpha = fg.a
    // 祖先 opacity<1 会让文字实际变淡，按 alpha 计入
    for (let n = el; n; n = n.parentElement) alpha *= parseFloat(getComputedStyle(n).opacity) || 1
    const bg = effBg(el)
    const fgOver = over({ rgb: fg.rgb, a: alpha }, bg)
    const size = parseFloat(st.fontSize)
    const bold = (parseInt(st.fontWeight, 10) || 400) >= 700
    const large = size >= 24 || (size >= 18.66 && bold)
    const min = large ? 3 : 4.5
    const r = ratio(fgOver.rgb, bg.rgb)
    scanned++
    if (r < min) {
      violations.push({
        sel: label(el),
        text: txt.slice(0, 24),
        fg: st.color,
        bg: `rgb(${bg.rgb.map((v) => Math.round(v)).join(', ')})`,
        ratio: +r.toFixed(2),
        min,
      })
    }
  }
  return { scanned, violations }
}

async function main() {
  fs.mkdirSync(SHOTS, { recursive: true })

  // 1) 登录拿 token（明文通道，仅本地开发种子账号）
  const resp = await fetch(`${BASE}/api/auth/login`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ username: USER, password: PASS }),
  })
  if (!resp.ok) throw new Error(`登录失败 ${resp.status}：${(await resp.text()).slice(0, 200)}`)
  const { access_token: token } = await resp.json()
  if (!token) throw new Error('登录响应没有 access_token')

  const getJson = async (p) => {
    const r = await fetch(`${BASE}${p}`, { headers: { Authorization: `Bearer ${token}` } })
    if (!r.ok) throw new Error(`GET ${p} → ${r.status}`)
    return r.json()
  }
  /** 解析演示目标：显式 env 优先；否则取第一个真的有接口的项目。
      写死 id 的旧版在库重建后会让工作台页退化成空态而扫描数仍然 >3。 */
  async function resolveTargets() {
    let pid = process.env.DARK_E2E_PROJECT || ''
    let aid = process.env.DARK_E2E_API || ''
    const projects = await getJson('/api/projects?page=1&page_size=20')
    const items = projects.items || []
    if (!pid) {
      for (const p of items) {
        const ar = await getJson(`/api/projects/${p.id}/apis?page=1&page_size=1`)
        if ((ar.items || []).length) { pid = String(p.id); break }
      }
      if (!pid) throw new Error('找不到含接口的项目，无法扫描工作台')
    }
    if (!aid) {
      const ar = await getJson(`/api/projects/${pid}/apis?page=1&page_size=1`)
      const first = (ar.items || [])[0]
      if (!first) throw new Error(`项目 ${pid} 没有接口，无法扫描接口详情`)
      aid = String(first.id)
    }
    return { pid, aid }
  }
  const { pid: PID, aid: AID } = await resolveTargets()
  console.log(`theme=${THEME} project=${PID} api=${AID} shots=${SHOTS}`)

  const PAGES = [
    { name: 'projects', path: '/projects', ready: '.mp-page', min: 20 },
    { name: 'audit', path: '/audit', ready: '.mp-page', min: 20 },
    { name: 'users', path: '/users', ready: '.mp-page', min: 20 },
    { name: 'settings', path: '/settings', ready: '.sys-settings, .set-page', min: 20 },
    { name: 'preferences', path: '/preferences', ready: '.personal-center, .set-page', min: 20 },
    { name: 'project-settings', path: `/projects/${PID}`, ready: '.set-page, .mp-page, .ps-head', min: 10 },
    { name: 'workbench-home', path: `/projects/${PID}/workbench`, ready: '.workbench, .placeholder', min: 10 },
    { name: 'workbench-api', path: `/projects/${PID}/workbench/apis/${AID}`, ready: '.api-detail, .ee-body', min: 20 },
    { name: 'workbench-vars', path: `/projects/${PID}/workbench/vars`, ready: '.mp-page', min: 20 },
    { name: 'workbench-assets', path: `/projects/${PID}/workbench/assets`, ready: '.mp-page', min: 20 },
    { name: 'workbench-logs', path: `/projects/${PID}/workbench/logs`, ready: '.mp-page', min: 20 },
    { name: 'workbench-stats', path: `/projects/${PID}/workbench/stats`, ready: '.mp-page', min: 10 },
  ]

  const browser = await chromium.launch()

  // 2) 登录态上下文：token + 主题在首屏脚本前注入
  const authed = await browser.newContext({ viewport: { width: 1440, height: 900 } })
  await authed.addInitScript(({ tok, theme }) => {
    try {
      localStorage.setItem('mp.codeTheme', theme)
      localStorage.setItem('simmock:token', tok)
    } catch (e) { /* storage 不可用时页面按未登录处理，下面会判跳转 */ }
  }, { tok: token, theme: THEME })
  const page = await authed.newPage()

  const results = []
  for (const p of PAGES) {
    await page.goto(`${BASE}${p.path}`, { waitUntil: 'networkidle' })
    await page.waitForTimeout(700)
    const url = new URL(page.url())
    if (url.pathname.startsWith('/login')) {
      throw new Error(`${p.name} 被重定向到登录页（token 注入失败）：${page.url()}`)
    }
    try {
      await page.waitForSelector(p.ready, { timeout: 15000 })
    } catch {
      throw new Error(`${p.name} 未出现 ready 选择器 ${p.ready}（页面没渲染或资源不存在）：${page.url()}`)
    }
    const r = await page.evaluate(scanPage, { scope: null })
    await page.screenshot({ path: path.join(SHOTS, `${p.name}.png`), fullPage: true })
    results.push({ ...p, ...r })
  }

  // 3) AI 助手面板（开态）。扫描范围限定 .ai-dock，避免把背景页重复计一遍
  await page.goto(`${BASE}/projects/${PID}/workbench/apis/${AID}`, { waitUntil: 'networkidle' })
  await page.waitForTimeout(600)
  const ball = page.locator('.ai-ball')
  if (await ball.count()) {
    await ball.first().click()
    await page.waitForTimeout(900)
    const open = await page.locator('.ai-panel').count()
    if (!open) throw new Error('点击 .ai-ball 后面板未打开（选择器或交互变了）')
    const r = await page.evaluate(scanPage, { scope: '.ai-dock' })
    await page.screenshot({ path: path.join(SHOTS, 'assistant-dock.png'), fullPage: true })
    results.push({ name: 'assistant-dock', path: '(dock)', min: 5, ...r })
  }

  // 4) 登录页：独立上下文（无 token，否则会被守卫重定向回 /projects）
  const anonymous = await browser.newContext({ viewport: { width: 1440, height: 900 } })
  await anonymous.addInitScript((theme) => {
    try { localStorage.setItem('mp.codeTheme', theme) } catch (e) {}
  }, THEME)
  const loginPage = await anonymous.newPage()
  await loginPage.goto(`${BASE}/login`, { waitUntil: 'networkidle' })
  await loginPage.waitForTimeout(700)
  await loginPage.waitForSelector('.login-page', { timeout: 15000 })
  const lr = await loginPage.evaluate(scanPage, { scope: '.login-page' })
  await loginPage.screenshot({ path: path.join(SHOTS, 'login.png'), fullPage: true })
  results.push({ name: 'login', path: '/login', min: 5, ...lr })

  await browser.close()

  // 5) 汇总。扫描数过小说明页面没渲染/选择器失效，同违例一样算失败
  let violations = 0
  for (const r of results) {
    const flag = r.violations.length ? '✗' : '✓'
    console.log(`${flag} ${r.name.padEnd(18)} scanned=${String(r.scanned).padStart(4)} violations=${r.violations.length}`)
    for (const v of r.violations) {
      console.log(`    ${v.sel} "${v.text}" fg=${v.fg} bg=${v.bg} ${v.ratio}:1 < ${v.min}`)
    }
    if (r.scanned < r.min) {
      console.log(`    ✗ 扫描数 ${r.scanned} < ${r.min}（页面未渲染或选择器失效，不能算通过）`)
      violations++
    }
    violations += r.violations.length
  }
  console.log(`\n${THEME} 轮：${results.length} 个页面扫描完成；违例 ${violations} 条；截图 ${SHOTS}/`)
  process.exit(violations === 0 ? 0 : 1)
}

main().catch((e) => {
  console.error(e)
  process.exit(1)
})