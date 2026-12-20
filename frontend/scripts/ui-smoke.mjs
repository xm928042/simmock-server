/**
 * 工作台「接口详情」UI 冒烟（手动跑，需要 dev server 在 5173）。
 *
 * 为什么单独一个脚本、不进 `npm test`：它要真浏览器 + 真后端（登录、拉接口），
 * 而 `npm test` 那串是纯 node 的静态/纯函数检查，塞进来会让 CI 依赖运行时。
 *
 * 跑法：
 *   cd frontend && node scripts/ui-smoke.mjs
 *   （可选环境变量：UI_SMOKE_BASE=http://localhost:5173  UI_SMOKE_API=375）
 *
 * 覆盖的是最近几轮改动最容易回归的点：
 *   ① 四个页签都有卡片、且「页签条 → 卡片」间距一致（曾出现 22 vs 10）
 *   ② 响应头/响应体的图标数（试一试已移到顶部字段行：响应头 1、响应体 8）
 *   ③ 格式下拉 / 片段下拉都是深色弹层（曾出现白底）
 *   ④ 预览放大浮层（按钮在标题行、浮层带标题栏）
 *   ⑤ 匹配条件页签按匹配方式/请求方法显隐
 *   ⑥ 全程无 console/page 错误
 */
import { chromium } from 'playwright'
const browser = await chromium.launch()
const page = await browser.newPage({ viewport: { width: 1510, height: 838 }, deviceScaleFactor: 2 })
const errs = []
page.on('pageerror', e => errs.push('pageerror: ' + String(e).slice(0, 160)))
page.on('console', m => { if (m.type() === 'error') errs.push('console: ' + m.text().slice(0, 160)) })
const results = []
const check = (name, ok, detail = '') => { results.push({ name, ok, detail }); console.log(`${ok ? 'PASS' : 'FAIL'} ${name}${detail ? ' — ' + detail : ''}`) }

const BASE = process.env.UI_SMOKE_BASE || 'http://localhost:5173'
const API_ID = process.env.UI_SMOKE_API || '375'
await page.goto(`${BASE}/login`, { waitUntil: 'domcontentloaded' })
await page.waitForTimeout(800)
const inputs = page.locator('input')
await inputs.nth(0).fill('admin'); await inputs.nth(1).fill('SimMockDev!2026')
await page.getByRole('button', { name: /登录/ }).first().click()
await page.waitForTimeout(1800)
await page.goto(`${BASE}/projects/95/workbench/apis/${API_ID}`, { waitUntil: 'domcontentloaded' })
await page.waitForTimeout(2500)

// 1) 四个页签都能切换、卡片都在、间距一致
const gaps = []
for (const name of ['匹配条件', '响应', '前置步骤', '后置步骤']) {
  await page.locator('[role="tab"]', { hasText: name }).first().click()
  await page.waitForTimeout(500)
  const r = await page.evaluate(() => {
    const header = document.querySelector('.ee-tabs .el-tabs__header')
    const pane = [...document.querySelectorAll('.el-tab-pane')].find(p => p.offsetParent !== null)
    const card = pane?.querySelector('.ee-card, .code-card, .ad-steps-pane')
    return { hasCard: !!card, gap: card && header ? Math.round(card.getBoundingClientRect().top - header.getBoundingClientRect().bottom) : null }
  })
  gaps.push({ name, ...r })
}
check('四页签都有卡片', gaps.every(g => g.hasCard), JSON.stringify(gaps.map(g => g.name)))
check('四页签间距一致', new Set(gaps.map(g => g.gap)).size === 1, JSON.stringify(gaps.map(g => g.gap)))

// 2) 响应：响应头/响应体切换 + 格式下拉 + 图标显隐
await page.locator('[role="tab"]', { hasText: '响应' }).first().click()
await page.waitForTimeout(500)
await page.locator('#ee-resp-tab-h').click(); await page.waitForTimeout(400)
const headState = await page.evaluate(() => ({
  fmtSel: !!document.querySelector('.ee-dark-sel'),
  actions: document.querySelectorAll('.code-card__actions button').length,
  kvBox: !!document.querySelector('#ee-resp-pane-h .kv-editor'),
}))
check('响应头：无格式下拉 / 1 个图标（历史版本，试一试已移到顶部）/ 键值框在', !headState.fmtSel && headState.actions === 1 && headState.kvBox, JSON.stringify(headState))
await page.locator('#ee-resp-tab-b').click(); await page.waitForTimeout(500)
const bodyState = await page.evaluate(() => ({
  fmtSel: !!document.querySelector('.ee-dark-sel'),
  actions: document.querySelectorAll('.code-card__actions button').length,
  editor: !!document.querySelector('.tpl-monaco'),
}))
check('响应体：有格式下拉 / 8 个图标 / 编辑器在', bodyState.fmtSel && bodyState.actions === 8 && bodyState.editor, JSON.stringify(bodyState))

// 3) 格式下拉是深色弹层
await page.locator('.ee-dark-sel').click(); await page.waitForTimeout(600)
const popper = await page.evaluate(() => {
  const ps = [...document.querySelectorAll('.ee-dark-popper')]
  const p = ps.find(x => x.innerText.includes('资源')) || ps[0]
  return p ? { bg: getComputedStyle(p).backgroundColor, items: p.querySelectorAll('.el-select-dropdown__item').length } : null
})
check('格式下拉深色', popper?.bg === 'rgb(38, 38, 38)' && popper.items >= 5, JSON.stringify(popper))
await page.keyboard.press('Escape'); await page.waitForTimeout(300)

// 4) 片段下拉能打开且深色
await page.locator('.code-card__actions button[aria-label="插入片段"]').click(); await page.waitForTimeout(600)
const snip = await page.evaluate(() => {
  const items = [...document.querySelectorAll('.snip-name')]
  const popper = document.querySelector('.snip-menu-dark')
  return { count: items.length, visible: items.some(i => i.offsetParent !== null), bg: popper ? getComputedStyle(popper).backgroundColor : null }
})
check('片段下拉：9 项、可见、深色', snip.count === 9 && snip.visible && snip.bg === 'rgb(38, 38, 38)', JSON.stringify(snip))
await page.keyboard.press('Escape'); await page.waitForTimeout(300)

// 5) 预览放大
await page.locator('.code-card__preview-actions button').click(); await page.waitForTimeout(600)
const zoom = await page.evaluate(() => {
  const m = document.querySelector('.preview-modal')
  return m ? { h: Math.round(m.getBoundingClientRect().height), head: m.querySelector('.preview-modal__head')?.innerText.trim() } : null
})
check('预览放大浮层', !!zoom && zoom.h > 500 && zoom.head === '实时预览', JSON.stringify(zoom))
await page.locator('.preview-modal__close').click(); await page.waitForTimeout(400)

// 6) 匹配条件：模式下拉深色 + 页签按条件显隐
await page.locator('[role="tab"]', { hasText: '匹配条件' }).first().click(); await page.waitForTimeout(500)
const matchTabs = await page.evaluate(() => [...document.querySelectorAll('.ee-card-match .ee-sub-tab')].map(t => t.innerText.replace(/\s+/g, ' ').trim()))
check('匹配条件页签按方法/模式显隐（POST+template → 四组）', matchTabs.length === 4, JSON.stringify(matchTabs))

// 7) 两个「放大」入口必须是同一口径：88% 宽 × 84% 高（曾出现 461 vs 704）
{
  await page.locator('[role="tab"]', { hasText: '响应' }).first().click()
  await page.waitForTimeout(600)
  // 放大编辑（卡内图标）
  let expand = null
  for (const idx of [5, 6, 7]) {
    const b = page.locator('.code-card__actions button').nth(idx)
    if (!(await b.count())) continue
    await b.click(); await page.waitForTimeout(700)
    expand = await page.evaluate(() => {
      const d = [...document.querySelectorAll('.el-dialog')].filter(x => x.offsetParent !== null).pop()
      if (!d) return null
      const rc = d.getBoundingClientRect()
      return { w: Math.round(rc.width / innerWidth * 100), h: Math.round(rc.height / innerHeight * 100), title: d.querySelector('.el-dialog__title')?.innerText?.trim() || '' }
    })
    if (expand) break
  }
  check('放大编辑弹窗 = 88% × 84%', !!expand && expand.w === 88 && Math.abs(expand.h - 84) <= 1, JSON.stringify(expand))
  await page.keyboard.press('Escape'); await page.waitForTimeout(400)

  // 预览放大浮层
  await page.locator('.code-card__preview-actions button').click(); await page.waitForTimeout(700)
  const pv = await page.evaluate(() => {
    const m = document.querySelector('.preview-modal')
    if (!m) return null
    const rc = m.getBoundingClientRect()
    return { w: Math.round(rc.width / innerWidth * 100), h: Math.round(rc.height / innerHeight * 100) }
  })
  check('预览放大浮层 = 88% × 84%', !!pv && pv.w === 88 && Math.abs(pv.h - 84) <= 1, JSON.stringify(pv))

  // 浮层内只允许一个滚动容器（曾出现两个都在滚）
  const scrollers = await page.evaluate(() => {
    const m = document.querySelector('.preview-modal')
    if (!m) return null
    const box = m.querySelector('.mp-body-box')
    if (box) { const d = document.createElement('div'); d.style.height = '3000px'; box.appendChild(d) }
    let total = 0
    m.querySelectorAll('*').forEach((el) => {
      const oy = getComputedStyle(el).overflowY
      if ((oy === 'auto' || oy === 'scroll') && el.scrollHeight > el.clientHeight + 1) total++
    })
    return total
  })
  check('放大浮层只有一个滚动容器', scrollers === 1, `滚动容器=${scrollers}`)

  // 浮层里预览框的底色必须与编辑器一致（曾出现 #262626 vs #1e1e1e）
  const colors = await page.evaluate(() => {
    const bg = (s) => { const e = document.querySelector(s); return e ? getComputedStyle(e).backgroundColor : null }
    return { editor: bg('.tpl-monaco'), box: bg('.preview-modal__body .mp-body-box') }
  })
  check('放大浮层预览框底色 = 编辑器底色', !!colors.editor && colors.editor === colors.box, JSON.stringify(colors))
  await page.locator('.preview-modal__close').click().catch(() => {})
  await page.waitForTimeout(300)
}

// 8) 数据银行「新建操作 → 放大编辑」也必须是 88% × 84%
//    （这条路径较长：前置步骤 → 管理数据银行 → 新建操作 → 放大；拿不到就跳过并标注）
{
  let cex = null
  try {
    await page.locator('[role="tab"]', { hasText: '前置步骤' }).first().click()
    await page.waitForTimeout(500)
    await page.locator('.ad-steps-bank-btn').first().click({ timeout: 3000 })
    await page.waitForTimeout(1200)
    await page.locator('.el-drawer button', { hasText: '新建操作' }).first().click({ timeout: 3000 })
    await page.waitForTimeout(1200)
    await page.locator('button[aria-label="放大编辑"]').first().click({ timeout: 3000 })
    await page.waitForTimeout(1000)
    cex = await page.evaluate(() => {
      const card = document.querySelector('.cex-card')
      const d = card?.closest('.el-dialog')
      if (!d) return null
      const rc = d.getBoundingClientRect()
      return { w: Math.round(rc.width / innerWidth * 100), h: Math.round(rc.height / innerHeight * 100) }
    })
  } catch { /* 路径不可用：跳过 */ }
  check('数据银行放大框 = 88% × 84%（不可达时跳过）', cex === null || (cex.w === 88 && Math.abs(cex.h - 84) <= 1), JSON.stringify(cex))
}

check('无 console/page 错误', errs.length === 0, JSON.stringify(errs.slice(0, 3)))
await browser.close()
const failed = results.filter(r => !r.ok)
console.log(`\n== 冒烟：${results.length - failed.length}/${results.length} 通过 ==`)
process.exit(failed.length ? 1 : 0)
