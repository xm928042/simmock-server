/**
 * 5 个 VarTextArea 面的候选浮层运行时可见性探针（P1-1）。
 *
 * 面：BankOpDialog SQL / BankOpDialog Headers / BankOpDialog raw Body /
 *     TryRequestCard Headers / TryRequestCard raw Body。
 * 判据（每个面）：浮层渲染出候选；浮层中心 elementFromPoint 落在 .var-suggest 内；
 *   浮层矩形完整在视口内；浮层父节点是 body（Teleport 生效，祖先 overflow 无关）。
 *
 * 跑法：cd frontend && node scripts/_probe_5_faces.mjs
 */
import { chromium } from 'playwright'

const FE = process.env.FE_URL || 'http://127.0.0.1:5173'
const BE = process.env.BE_URL || 'http://127.0.0.1:8000'
const PID = Number(process.env.PID || 60)
const AID = Number(process.env.AID || 468)

const rows = []
const ok = (label, detail) => rows.push({ label, pass: true, detail: detail || '' })
const no = (label, detail) => rows.push({ label, pass: false, detail: detail || '' })

async function getToken() {
  const r = await fetch(`${BE}/api/auth/login`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ username: 'admin', password: 'SimMockDev!2026' }),
  })
  if (!r.ok) throw new Error(`登录失败 ${r.status}`)
  return (await r.json()).access_token
}

async function probeFace(page, label, selector) {
  let ta = null
  try {
    ta = page.locator(selector).first()
    await ta.waitFor({ state: 'visible', timeout: 8000 })
    await ta.click()
    await ta.fill('${')
    await page.waitForTimeout(700)
    const res = await page.evaluate(() => {
      const all = [...document.querySelectorAll('.var-suggest')]
      const el = all.find((e) => e.getClientRects().length > 0)
      if (!el) return { found: false }
      const r = el.getBoundingClientRect()
      const x = r.left + r.width / 2
      const y = r.top + r.height / 2
      const hit = document.elementFromPoint(x, y)
      return {
        found: true,
        count: el.querySelectorAll('.var-suggest-item').length,
        parentIsBody: el.parentElement === document.body,
        inViewport: r.top >= 0 && r.left >= 0
          && r.bottom <= window.innerHeight && r.right <= window.innerWidth,
        hitInSuggest: !!(hit && hit.closest('.var-suggest')),
        rect: { left: Math.round(r.left), top: Math.round(r.top), w: Math.round(r.width), h: Math.round(r.height) },
      }
    })
    if (!res.found) return no(label, '浮层未出现')
    const detail = `items=${res.count} rect=${JSON.stringify(res.rect)} parentBody=${res.parentIsBody}`
    if (res.count > 0 && res.parentIsBody && res.inViewport && res.hitInSuggest) ok(label, detail)
    else no(label, detail)
  } catch (e) {
    no(label, String(e).slice(0, 160))
  } finally {
    // 清空输入让浮层自然收起。**不能按 Escape**：el-dialog 默认
    // close-on-press-escape，会把操作弹窗/试一试面板整个关掉，后续面就没了。
    if (ta) await ta.fill('').catch(() => {})
    await page.waitForTimeout(150)
  }
}

async function probeUrlPadding(page) {
  const res = await page.evaluate(() => {
    const el = document.querySelector('.op-url-field .el-input__wrapper')
    if (!el) return null
    const s = getComputedStyle(el)
    return { paddingRight: s.paddingRight, borderRadius: s.borderRadius }
  })
  // 66px 是给 .op-url-acts（right:6px 的复制/展开按钮）留的位；被通用规则压成
  // 10px 时长 URL 尾部会被按钮盖住（BD P2，运行时实测过）。
  if (res && res.paddingRight === '66px') ok('BankOp URL 右侧留位', JSON.stringify(res))
  else no('BankOp URL 右侧留位', JSON.stringify(res))
}

async function probeUrlStates(page) {
  const wrapper = page.locator('.op-url-field .el-input__wrapper').first()
  try {
    const read = () => wrapper.evaluate((el) => getComputedStyle(el).borderColor)
    const base = await read()
    await wrapper.hover()
    await page.waitForTimeout(350)
    const hover = await read()
    await wrapper.click()
    await page.waitForTimeout(350)
    const focus = await read()
    // 只判「交互后变色」，不钉具体色值（主题 token 会变）；被基础规则反压时两者
    // 都等于 base（BD 实测 aec24cee 的回归形态）。
    if (hover !== base) ok('BankOp URL hover 高亮', `base=${base} hover=${hover}`)
    else no('BankOp URL hover 高亮', `hover 未变色（${hover}）`)
    if (focus !== base) ok('BankOp URL focus 高亮', `base=${base} focus=${focus}`)
    else no('BankOp URL focus 高亮', `focus 未变色（${focus}）`)
  } catch (e) {
    no('BankOp URL hover/focus 高亮', String(e).slice(0, 140))
  }
}

async function main() {
  const token = await getToken()
  const browser = await chromium.launch()
  const context = await browser.newContext({ locale: 'zh-CN', viewport: { width: 1440, height: 900 } })
  const page = await context.newPage()

  await page.goto(`${FE}/login`, { waitUntil: 'domcontentloaded' })
  await page.evaluate((t) => { localStorage.setItem('simmock:token', t) }, token)
  await page.goto(`${FE}/projects/${PID}/workbench/apis/${AID}`, { waitUntil: 'domcontentloaded' })
  await page.reload({ waitUntil: 'networkidle' })
  await page.waitForSelector('.api-detail', { timeout: 20000 })
  await page.waitForTimeout(800)

  // ---------- TryRequestCard 两面 ----------
  try {
    await page.getByRole('button', { name: '试一试' }).first().click({ timeout: 8000 })
    await page.waitForSelector('#trc-tab-headers', { timeout: 8000 })
    await page.locator('#trc-tab-headers').click()
    await probeFace(page, 'TRC Headers', '#trc-pane-headers .trc-fill-ta textarea')
    // tab 条在宽面板右侧、可能落到视口外（x>1440），Playwright 的 actionability
    // 等不到可点位置；探针只关心浮层，直接派发 DOM click。
    await page.evaluate(() => document.getElementById('trc-tab-body')?.click())
    await page.waitForTimeout(300)
    await page.evaluate(() => {
      const b = [...document.querySelectorAll('#trc-pane-body .trc-fmt-btn')]
        .find((e) => (e.textContent || '').trim() === 'raw')
      b?.click()
    })
    await page.waitForTimeout(300)
    await probeFace(page, 'TRC raw Body', '#trc-pane-body .trc-body-raw textarea')
    await page.keyboard.press('Escape').catch(() => {})
    await page.mouse.click(5, 5)
  } catch (e) {
    for (const label of ['TRC Headers', 'TRC raw Body']) {
      if (!rows.some((r) => r.label === label)) no(label, `打开试一试失败：${String(e).slice(0, 140)}`)
    }
  }

  // ---------- BankOpDialog 三面 ----------
  try {
    await page.locator('.el-tabs__item', { hasText: '前置步骤' }).first().click({ timeout: 8000 })
    await page.waitForTimeout(400)
    await page.getByRole('button', { name: '管理数据银行' }).first().click({ timeout: 8000 })
    await page.waitForSelector('.db-drawer', { timeout: 10000 })
    await page.waitForTimeout(800)
    await page.getByRole('button', { name: '新建操作' }).first().click({ timeout: 8000 })
    await page.waitForSelector('.op-var-code textarea', { timeout: 10000 })
    await page.waitForTimeout(500)

    await probeFace(page, 'BankOp SQL', '.op-var-code textarea')

    // 切「接口请求」类型 → Headers / Body 面（el-radio-button 的 label 点击经 DOM 派发，
    // 避免 el-dialog 内 actionability 抖动）
    await page.evaluate(() => {
      const b = [...document.querySelectorAll('.el-radio-button')]
        .find((e) => (e.textContent || '').includes('接口请求'))
      b?.click()
    })
    await page.waitForTimeout(600)
    await probeUrlPadding(page)
    await probeUrlStates(page)
    await page.evaluate(() => document.getElementById('op-tab-headers')?.click())
    await page.waitForTimeout(300)
    // 三个面同时存在于 DOM（v-show），必须按 pane 精确定位，否则 .first() 命中隐藏面。
    await probeFace(page, 'BankOp Headers', '#op-pane-headers .op-var-code textarea')

    await page.evaluate(() => document.getElementById('op-tab-body')?.click())
    await page.waitForTimeout(300)
    await page.evaluate(() => {
      const b = [...document.querySelectorAll('.op-fmt-btn')]
        .find((e) => (e.textContent || '').trim() === 'raw')
      b?.click()
    })
    await page.waitForTimeout(300)
    await probeFace(page, 'BankOp raw Body', '#op-pane-body .op-var-code textarea')
  } catch (e) {
    for (const label of ['BankOp SQL', 'BankOp Headers', 'BankOp raw Body']) {
      if (!rows.some((r) => r.label === label)) no(label, `打开数据银行/操作弹窗失败：${String(e).slice(0, 140)}`)
    }
  }

  await browser.close()

  console.log('\n===== 5 面可见性探针 =====')
  for (const r of rows) console.log(`${r.pass ? '✓' : '✗'} ${r.label}  ${r.detail}`)
  const failed = rows.filter((r) => !r.pass)
  console.log(`\n${rows.length - failed.length}/${rows.length} 项通过（5 个浮层面 + URL 留位/hover/focus）`)
  process.exit(failed.length ? 1 : 0)
}

main().catch((e) => { console.error(e); process.exit(2) })
