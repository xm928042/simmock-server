/**
 * 全局变量「来源」收窄为固定两类 —— UI 层验证（2026-10-12）。
 *
 * 环境：真实后端（127.0.0.1:18002，连开发库 MySQL，跑的是新代码）
 *      + 真实前端 dev（:15173，vite.uitest.config.ts）。
 * 用 playwright 核心库（chromium headless shell）直驱，无需 @playwright/test。
 * 登录走真实 /api/auth/login，token 注入 localStorage。
 *
 * 这条 spec 钉的是**用户看得见的那三件事**（后端行为已在
 * tests/test_bank_variable_source.py 钉过，这里钉界面）：
 *   1. 「来源」下拉恒为两项（手动 / 自动写入），空库也两项 —— 用户报的原始 bug；
 *   2. 来源列只出现这两个值，不再出现操作名（开发库里 project 6 有一行存量
 *      source='测试'，改之前它显示「测试」）；
 *   3. 选「自动写入」真的筛得出那一行，且列里显示的是「自动写入」。
 *
 * 只读：不建/不改任何数据（开发库是用户的，别动）。
 *
 * 运行（frontend/ 下）：
 *   API=http://localhost:18002 FRONT=http://localhost:15173 \
 *     node e2e/global-vars-source.spec.cjs
 */
const { chromium } = require('playwright')
const fs = require('node:fs')

const FRONT = process.env.FRONT ?? 'http://localhost:15173'
const API = process.env.API ?? 'http://localhost:18002'
const PROJECT_ID = process.env.PROJECT_ID ?? '6'
const SHOTS = process.env.SHOTS ?? '/tmp/varsrc-shots'

let pass = 0
let fail = 0
function ok(name, cond, extra = '') {
  if (cond) { pass++; console.log(`PASS  ${name}`) }
  else { fail++; console.log(`FAIL  ${name}  ${extra}`) }
}

async function api(path, { method = 'GET', token, body } = {}) {
  const r = await fetch(`${API}${path}`, {
    method,
    headers: {
      'Content-Type': 'application/json',
      ...(token ? { Authorization: `Bearer ${token}` } : {}),
    },
    ...(body ? { body: JSON.stringify(body) } : {}),
  })
  let json = null
  try { json = await r.json() } catch { /* 非 JSON 不管 */ }
  return { ok: r.ok, status: r.status, json, text: JSON.stringify(json) }
}

async function main() {
  fs.mkdirSync(SHOTS, { recursive: true })

  const login = await api('/api/auth/login', {
    method: 'POST', body: { username: 'admin', password: 'SimMockDev!2026' },
  })
  ok('登录 admin/SimMockDev!2026', login.ok && !!login.json.access_token, login.text.slice(0, 120))
  if (!login.ok) process.exit(1)
  const token = login.json.access_token

  // 页面前先问一次接口：把「下拉该有几项」按接口口径钉死，UI 断言与它比。
  const src = await api(
    `/api/projects/${PROJECT_ID}/bank-variables/sources`, { token })
  ok('GET /sources 恒返回两项', src.ok && src.json.items.length === 2, src.text.slice(0, 160))
  const want = src.json.items
  console.log(`      （接口给的下拉选项：${JSON.stringify(want)}）`)

  const browser = await chromium.launch({ headless: true })
  const page = await browser.newPage({ viewport: { width: 1600, height: 1000 } })
  const errors = []
  page.on('pageerror', (e) => errors.push(String(e).slice(0, 200)))

  await page.goto(FRONT)
  await page.evaluate((t) => localStorage.setItem('simmock:token', t), token)
  await page.goto(`${FRONT}/projects/${PROJECT_ID}/workbench/vars`)
  await page.locator('.mp-page .mp-title').waitFor({ timeout: 20000 })
  // 等表格出数（掩码口径，值列是 ***）
  await page.locator('.el-table__row').first().waitFor({ timeout: 20000 })
  await page.waitForTimeout(600)

  // ---- 1. 来源列只出现枚举值 ----
  // 列序：selection / # / 变量名 / 值 / 来源 / 更新时间 / 操作
  const sourceCells = await page.$$eval(
    '.el-table__row td:nth-child(5)',
    (tds) => tds.map((td) => (td.textContent || '').trim()),
  )
  ok('来源列取到了单元格', sourceCells.length > 0, `n=${sourceCells.length}`)
  const bad = sourceCells.filter((t) => t && !want.includes(t))
  ok('来源列只有枚举值（无操作名）', bad.length === 0,
     `越界值=${JSON.stringify([...new Set(bad)])}`)
  console.log(`      （本页来源列：${JSON.stringify([...new Set(sourceCells)])}）`)

  // ---- 2. 下拉恒两项、顺序与接口一致 ----
  // 查询栏里带「来源」label 的那个 .mp-fld 中的 el-select。
  // ⚠️ EP 把下拉 teleport 到 body，`:visible` 伪类在这套结构上不可靠，改用
  // offsetParent 判可见（分页器也有 el-select，必须过滤掉隐藏的那几个）。
  const srcFld = page.locator('.mp-fld', {
    has: page.locator('.mp-fld-l', { hasText: '来源' }),
  }).first()

  async function readVisibleOptions() {
    await page.waitForTimeout(400)
    return page.$$eval('.el-select-dropdown__item', (els) =>
      els.filter((e) => e.offsetParent !== null)
        .map((e) => (e.textContent || '').trim())
        .filter(Boolean))
  }

  await srcFld.locator('.el-select').click()
  const opts = await readVisibleOptions()
  ok('下拉恰两项', opts.length === 2, `实际=${JSON.stringify(opts)}`)
  ok('下拉顺序与接口一致', JSON.stringify(opts) === JSON.stringify(want),
     `期望=${JSON.stringify(want)}`)
  await page.screenshot({ path: `${SHOTS}/01-dropdown-open.png` })
  await page.keyboard.press('Escape')

  // ---- 3. 选「自动写入」筛得出那一行，且显示成枚举值 ----
  const autoLabel = want.find((s) => s !== '手动') ?? want[1]
  await srcFld.locator('.el-select').click()
  const picked = page.locator('.el-select-dropdown__item').filter({ hasText: autoLabel })
  await picked.last().click()
  await page.getByRole('button', { name: '查询' }).click()
  await page.waitForTimeout(900)

  const filtered = await page.$$eval(
    '.el-table__row td:nth-child(5)',
    (tds) => tds.map((td) => (td.textContent || '').trim()),
  )
  ok('筛「自动写入」有结果', filtered.length > 0,
     '空列表 = 存量操作名行筛不到（= 没改好）')
  ok('筛结果里全是「自动写入」',
     filtered.every((t) => t === autoLabel),
     `实际=${JSON.stringify(filtered)}`)

  // 计数要与接口口径一致（total 驱动分页器）
  const total = await page.locator('.mp-bar-l .mp-sel b').first().textContent()
  const apiFiltered = await api(
    `/api/projects/${PROJECT_ID}/bank-variables?source=${encodeURIComponent(autoLabel)}`,
    { token })
  ok('页面计数与接口 total 一致',
     String(total).trim() === String(apiFiltered.json.total),
     `页面=${total} 接口=${apiFiltered.json.total}`)
  await page.screenshot({ path: `${SHOTS}/02-filtered-auto.png` })

  // ---- 4. 重置回全部 ----
  await page.getByRole('button', { name: '重置' }).click()
  await page.waitForTimeout(900)
  const afterReset = await page.$$eval(
    '.el-table__row td:nth-child(5)',
    (tds) => tds.map((td) => (td.textContent || '').trim()),
  )
  ok('重置后回到全部（含手动行）',
     afterReset.some((t) => t === '手动') && afterReset.length >= filtered.length,
     `实际=${JSON.stringify([...new Set(afterReset)])}`)
  await page.screenshot({ path: `${SHOTS}/03-after-reset.png`, fullPage: false })

  ok('无未捕获页面异常', errors.length === 0, errors.join(' | '))

  await browser.close()
  console.log(`\n${pass} passed, ${fail} failed`)
  console.log(`截图：${SHOTS}/01-dropdown-open.png 02-filtered-auto.png 03-after-reset.png`)
  process.exit(fail === 0 ? 0 : 1)
}

main().catch((e) => { console.error('E2E 崩溃：', e); process.exit(1) })
