/**
 * 数据银行「接口变量」默认筛选真机验证（2026-11-12 用户反馈）。
 *
 * 场景：从某个接口页打开数据银行 → 变量 → 接口变量，**默认应带当前接口的
 * 条件并查询出该接口的变量**。挂载点 ExampleEditor 已经通过
 * `:api-id="props.modelValue?.api_id"` 把当前接口传进抽屉。
 *
 * 前置：backend :8000 与 frontend :5173 已在跑（./dev-start.sh）。
 * 跑法：
 *   cd frontend && node scripts/verify-databank-iface-default.mjs
 * 可用环境变量覆盖：
 *   MOCK_TOKEN（默认用 admin/SimMockDev!2026 登录取真 token；仅开发环境）
 *   PID / AID（默认 60/468，种子数据里该接口有 2 个接口变量）
 *
 * 断言（对着真实 DOM + 网络请求，不看源码）：
 *   1. 接口下拉默认选中**当前接口**（label 与后端接口详情对得上，不只是非空）
 *   2. 点击「管理数据银行」之后发出 `scope=interface&api_id=<当前接口>` 查询，
 *      且没有「缺 api_id」的同形请求（后端那种请求是 400）
 *   3. 表格行都属于当前接口（接口列 = api_name 或 #id）
 *   4. 手动清空接口 → 回到占位、不发 400 请求
 *   5. 手动切换接口 → 查询的 api_id 跟着变
 *   6. 全局入口（工作台「更多 → 数据银行」）不带条件 → 下拉空占位 + 零请求
 *
 * ⚠️ 两个曾经让本脚本假绿/假红的坑（对抗审计 P2，2026-11-12 修）：
 *   ① 接口页 ExampleEditor 挂载时 `refreshSampleVars` 也会发**同形状**的
 *      `scope=interface&api_id=...` 请求。所以请求计数必须在点击「管理数据银行」
 *      **之前清空**，不能从页面加载起一路累计。
 *   ② 不能「先无 token goto 目标路由 → 注入 → reload」：鉴权 guard 会在
 *      goto 期间把 URL 改成 /login?redirect=...，reload 就落在登录页（偶发超时）。
 *      改成先落在 /login（无需鉴权）→ 注入 token → goto 目标路由。
 * ⚠️ 必须钉 zh-CN：Playwright 默认 en-US，整页 Tab 文案是英文。
 */
import { chromium } from 'playwright'

const FE = process.env.FE_URL || 'http://127.0.0.1:5173'
const BE = process.env.BE_URL || 'http://127.0.0.1:8000'
const PID = Number(process.env.PID || 60)
const AID = Number(process.env.AID || 468)

let pass = 0
let fails = 0
function ok(cond, label, extra = '') {
  if (cond) { pass++; console.log('  ✓ ' + label) }
  else { fails++; console.log('  ✗ ' + label + (extra ? '  → ' + extra : '')) }
}

async function getToken() {
  if (process.env.MOCK_TOKEN) return process.env.MOCK_TOKEN
  const r = await fetch(`${BE}/api/auth/login`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
      username: process.env.MOCK_USERNAME || 'admin',
      password: process.env.MOCK_PASSWORD || 'SimMockDev!2026',
    }),
  })
  if (!r.ok) throw new Error(`登录失败 ${r.status}: ${(await r.text()).slice(0, 200)}`)
  return (await r.json()).access_token
}

const isIfaceReq = (u) => /\/bank-variables\?/.test(u) && /[?&]scope=interface(&|$)/.test(u)
const hasApi = (u, id) => new RegExp(`[?&]api_id=${id}(&|$)`).test(u)

async function main() {
  const token = await getToken()
  const H = { Authorization: `Bearer ${token}` }
  const pre = await fetch(
    `${BE}/api/projects/${PID}/bank-variables?scope=interface&api_id=${AID}&page=1&page_size=200`,
    { headers: H },
  )
  if (!pre.ok) throw new Error(`预检接口变量失败 ${pre.status}: ${(await pre.text()).slice(0, 200)}`)
  const expected = await pre.json()
  // 接口下拉 label 与前端 apiLabel() 同口径：name（method path） / method path
  const apis = await (await fetch(`${BE}/api/projects/${PID}/apis?page=1&page_size=200`, { headers: H })).json()
  const api = apis.items.find((a) => a.id === AID)
  if (!api) throw new Error(`项目 ${PID} 下找不到接口 ${AID}`)
  const apiLabel = api.name ? `${api.name}（${api.method} ${api.path}）` : `${api.method} ${api.path}`
  console.log(`项目 ${PID} 接口 ${AID}「${apiLabel}」下已有 ${expected.total} 个接口变量`)

  const browser = await chromium.launch()
  const context = await browser.newContext({ locale: 'zh-CN' })
  const page = await context.newPage()
  let ifaceReqs = []
  page.on('request', (r) => { if (isIfaceReq(r.url())) ifaceReqs.push(r.url()) })

  // 先落在不需要鉴权的 /login → 注入 token → 再 goto 目标路由（避开 guard 竞态）
  await page.goto(`${FE}/login`, { waitUntil: 'domcontentloaded' })
  await page.evaluate((t) => { localStorage.setItem('simmock:token', t) }, token)
  // 路由是 createWebHistory（非 hash），路径里不要带 `#/`
  await page.goto(`${FE}/projects/${PID}/workbench/apis/${AID}`, { waitUntil: 'domcontentloaded' })
  await page.reload({ waitUntil: 'networkidle' })
  await page.waitForSelector('.api-detail', { timeout: 20000 })
  await page.waitForSelector('.ad-editor', { timeout: 20000 })

  // 清掉 ExampleEditor.refreshSampleVars 在页面加载期间发的同形请求
  ifaceReqs = []
  // 打开前置步骤页签（右侧下方），点「管理数据银行」——接口页打开抽屉的真实路径
  await page.locator('.el-tabs__item', { hasText: '前置步骤' }).first().click({ timeout: 10000 })
  await page.waitForTimeout(400)
  await page.getByRole('button', { name: '管理数据银行' }).first().click({ timeout: 10000 })
  await page.waitForSelector('.db-drawer', { timeout: 10000 })
  await page.waitForTimeout(1200)

  // 切到「变量」→「接口变量」
  await page.locator('.db-drawer .el-tabs__item', { hasText: '变量' }).first().click()
  await page.waitForTimeout(300)
  await page.locator('.db-drawer .el-tabs__item', { hasText: '接口变量' }).first().click()
  await page.waitForTimeout(1500)

  // 断言 1：接口下拉默认选中**当前接口**（不是「随便一个非空值」）
  const sel = page.locator('.db-filter-iface .el-select').first()
  const picked = (await sel.innerText()).trim()
  ok(picked === apiLabel, `接口下拉默认选中当前接口（期望 "${apiLabel}"，实际 "${picked}"）`)

  // 断言 2：点击之后发出带 api_id 的查询，且没有「缺 api_id」的 400 形态请求
  const apiHits = ifaceReqs.filter((u) => hasApi(u, AID))
  const noApiHits = ifaceReqs.filter((u) => !/[?&]api_id=/.test(u))
  ok(apiHits.length >= 1,
    `抽屉打开即按 api_id=${AID} 查询（scope=interface 请求 ${ifaceReqs.length} 次，带当前 api 的 ${apiHits.length} 次）`)
  ok(noApiHits.length === 0, `没有缺 api_id 的同形请求（实际 ${noApiHits.length} 次）`)

  // 断言 3：表格渲染出该接口的变量，且每行接口列都属于当前接口
  const rows = page.locator('.db-iface-table tbody tr')
  const rowCount = await rows.count()
  ok(expected.total === 0 ? rowCount === 0 : rowCount === Math.min(expected.total, 20),
    `接口变量表渲染 ${rowCount} 行（期望 ${Math.min(expected.total, 20)}）`)
  const expectedApiCell = api.name || `#${AID}`
  const cells = await page.locator('.db-iface-table tbody tr td:first-child').allInnerTexts()
  ok(cells.length > 0 && cells.every((c) => c.trim() === expectedApiCell),
    `每行接口列 = "${expectedApiCell}"（实际 ${JSON.stringify(cells.map((c) => c.trim()))}）`)

  // 断言 4：手动清空接口 → 回到占位，且不发 400 请求
  ifaceReqs = []
  await sel.hover()
  await sel.locator('.el-select__clear').click({ timeout: 5000 })
  await page.waitForTimeout(700)
  const cleared = (await sel.innerText()).trim()
  ok(/选择接口/.test(cleared), `手动清空接口 → 下拉回到占位（实际 "${cleared}"）`)
  ok(ifaceReqs.filter((u) => !/[?&]api_id=/.test(u)).length === 0,
    `清空后不发缺 api_id 的请求（scope=interface 请求 ${ifaceReqs.length} 次）`)

  // 断言 5：手动切换接口 → 查询的 api_id 跟着变
  ifaceReqs = []
  await sel.click()
  await page.waitForTimeout(500)
  const opts = page.locator('.el-popper:visible .el-select-dropdown__item')
  const optTexts = await opts.allInnerTexts()
  const otherIdx = optTexts.findIndex((txt) => txt.trim() && txt.trim() !== apiLabel)
  ok(otherIdx >= 0, `接口下拉里有别的接口可选（共 ${optTexts.length} 项）`)
  await opts.nth(otherIdx < 0 ? 0 : otherIdx).click()
  await page.waitForTimeout(1000)
  const lastReq = ifaceReqs[ifaceReqs.length - 1] || ''
  ok(/[?&]api_id=\d+/.test(lastReq) && !hasApi(lastReq, AID),
    `切换接口后查询的 api_id 跟着变（最后一条 ${lastReq.slice(-110)}）`)

  // 断言 6（反向）：工作台全局入口不带 apiId → 下拉空占位 + 零接口变量请求
  ifaceReqs = []
  await page.goto(`${FE}/projects/${PID}/workbench`, { waitUntil: 'domcontentloaded' })
  await page.waitForTimeout(2200)
  await page.getByRole('button', { name: '更多' }).first().click()
  await page.waitForTimeout(400)
  await page.locator('.el-dropdown-menu').getByText('数据银行', { exact: true }).first().click({ timeout: 8000 })
  await page.waitForSelector('.db-drawer', { timeout: 10000 })
  await page.waitForTimeout(800)
  await page.locator('.db-drawer .el-tabs__item', { hasText: '变量' }).first().click()
  await page.waitForTimeout(300)
  await page.locator('.db-drawer .el-tabs__item', { hasText: '接口变量' }).first().click()
  await page.waitForTimeout(500)
  const globalSel = (await page.locator('.db-filter-iface .el-select').first().innerText()).trim()
  ok(/选择接口/.test(globalSel), `全局入口下拉仍为空占位（实际 "${globalSel}"）`)
  ok(ifaceReqs.length === 0, `全局入口不发接口变量请求（实际 ${ifaceReqs.length} 次）`)

  await page.screenshot({ path: '/tmp/databank-iface-default.png', fullPage: false })
  await browser.close()
  console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
  console.log('截图：/tmp/databank-iface-default.png')
  if (fails) process.exit(1)
}

main().catch((e) => { console.error('验证脚本异常：', e); process.exit(2) })
