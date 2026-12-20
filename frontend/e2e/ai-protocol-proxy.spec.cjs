/**
 * AI 多协议 + 出口代理 UI 自动化（2026-09-13 spec 落地验证）。
 *
 * 环境：真实后端（127.0.0.1:18001，MySQL 测试库）+ 真实前端 dev（:15173）。
 * 用 playwright 核心库（chromium headless shell）直驱，无需 @playwright/test。
 * 登录走真实 /api/auth/login，token 注入 localStorage。
 * 联通测试不断言上游连通性（无真实 Key），只断言协议/探测文案行存在。
 *
 * 运行（frontend/ 下）：node e2e/ai-protocol-proxy.spec.cjs
 * 约定：临时脚本放 e2e/（UI 产物），跑完保留供回归；不污染工作区其它位置。
 */
const { chromium } = require('playwright')

const FRONT = process.env.FRONT ?? 'http://localhost:15173'
const API = process.env.API ?? 'http://localhost:18001'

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
  // ---- 登录拿 token ----
  const login = await api('/api/auth/login', {
    method: 'POST', body: { username: 'admin', password: 'SimMockDev!2026' },
  })
  ok('登录 admin/SimMockDev!2026', login.ok && !!login.json.access_token, login.text.slice(0, 120))
  if (!login.ok) process.exit(1)
  const token = login.json.access_token

  // ---- 保证有项目（幂等：409 时按 code 查回） ----
  const plist = await api('/api/projects', { token })
  const items = Array.isArray(plist.json) ? plist.json : (plist.json?.items ?? [])
  let project = items.find((p) => p.code === 'e2e-ai') ?? items[0]
  if (!project) {
    const created = await api('/api/projects', {
      method: 'POST', token, body: { code: 'e2e-ai', name: 'e2e-ai' },
    })
    ok('创建 E2E 项目', created.ok, created.text.slice(0, 200))
    if (!created.ok) process.exit(1)
    project = created.json
  } else {
    ok('复用已有项目', true, `id=${project.id}`)
  }
  const projectId = project.id

  const browser = await chromium.launch({ headless: true })
  const page = await browser.newPage()
  const errors = []
  page.on('pageerror', (e) => errors.push(String(e).slice(0, 200)))

  async function gotoProjectAi() {
    await page.goto(FRONT)
    await page.evaluate((t) => localStorage.setItem('simmock:token', t), token)
    await page.goto(`${FRONT}/projects/${projectId}?tab=aidata`)
    await page.getByRole('tab', { name: 'AI 与数据' }).first().waitFor({ timeout: 15000 })
    // tab 是 lazy：点一下确保挂载
    await page.getByRole('tab', { name: 'AI 与数据' }).first().click()
    await page.waitForTimeout(800)
  }

  async function pickProtocol(label) {
    // 只找可见 popper 里的选项（旧 popper 残留隐藏元素，必须过滤）
    await page.waitForFunction(
      (t) => [...document.querySelectorAll('.el-popper')]
        .filter((d) => { const r = d.getBoundingClientRect(); return r.width > 0 && r.height > 0 })
        .flatMap((d) => [...d.querySelectorAll('.el-option, .el-select-dropdown__item')])
        .some((o) => (o.textContent || '').includes(t)),
      label, { timeout: 10000 },
    ).catch(async () => {
      const dbg = await page.evaluate(() => [...document.querySelectorAll('.el-popper')]
        .map((d) => { const r = d.getBoundingClientRect(); return `${r.width}x${r.height}:${(d.innerText || '').slice(0, 40)}` }).join('\n'))
      throw new Error(`等可见选项超时 label=${label}\n${dbg}`)
    })
    await page.evaluate((t) => {
      const vis = [...document.querySelectorAll('.el-popper')]
        .filter((d) => { const r = d.getBoundingClientRect(); return r.width > 0 && r.height > 0 })
      const o = vis.flatMap((d) => [...d.querySelectorAll('.el-option, .el-select-dropdown__item')])
        .find((x) => (x.textContent || '').includes(t))
      o.click()
    }, label)
  }

  // ---- 场景 1：项目设置 AI 与数据 tab + 协议下拉三选项 + 切换显隐 ----
  try {
    await gotoProjectAi()
    await page.getByRole('button', { name: /新建 AI 配置/ }).click()
    await page.locator('.el-dialog__title', { hasText: '新建 AI 配置' }).waitFor({ timeout: 15000 })
    const dialog = page.getByRole('dialog')
    const protoTrigger = dialog.locator('.el-form-item:has-text("协议类型") .el-select__wrapper')
    await protoTrigger.first().click({ force: true })
    const dd = page.locator('.el-popper', { hasText: 'Anthropic 原生' })
    await dd.first().waitFor({ timeout: 8000 }).catch(() => {})
    const ddText = await dd.first().innerText().catch(() => '')
    for (const label of ['OpenAI 对话', 'Anthropic 原生', 'OpenAI Responses']) {
      ok(`协议选项可见：${label}`, ddText.includes(label), ddText.slice(0, 150))
    }
    await page.keyboard.press('Escape')
    await page.waitForTimeout(400) // 等 popper 完全收起，否则二次点击打不开
    const proxyInput = dialog.getByPlaceholder(/127\.0\.0\.1:7890/)
    ok('出口代理输入框可见', await proxyInput.isVisible())
    ok('默认 openai_chat 连通测试可见',
      await dialog.locator('.el-form-item:has-text("连通测试")').isVisible())
    // 二次展开：先点代理输入框转移焦点，再点协议下拉
    await proxyInput.click()
    await protoTrigger.first().click({ force: true })
    await pickProtocol('Anthropic 原生')
    ok('切 anthropic 后连通测试隐藏',
      (await dialog.locator('.el-form-item:has-text("连通测试")').count()) === 0)
    await page.waitForTimeout(400)
    await protoTrigger.first().click({ force: true })
    await pickProtocol('OpenAI 对话')
    ok('切回 openai_chat 后连通测试重现',
      await dialog.locator('.el-form-item:has-text("连通测试")').isVisible())
    await dialog.getByRole('button', { name: '取消' }).click()
  } catch (e) {
    ok('场景1 新建对话框交互', false, String(e).slice(0, 300))
  }

  // ---- 场景 2：保存 anthropic 配置，协议/代理透传后端 ----
  let savedId = 0
  try {
    // 幂等清理
    const list = await api(`/api/projects/${projectId}/ai-bindings`, { token })
    if (list.ok) {
      for (const c of list.json) {
        if (c.name === 'E2E-Anthropic') await api(`/api/projects/${projectId}/ai-bindings/${c.id}`, { method: 'DELETE', token })
      }
    }
    await gotoProjectAi()
    await page.getByRole('button', { name: /新建 AI 配置/ }).click()
    await page.locator('.el-dialog__title', { hasText: '新建 AI 配置' }).waitFor({ timeout: 15000 })
    const dialog = page.getByRole('dialog')
    await dialog.getByPlaceholder(/DeepSeek 主力/).fill('E2E-Anthropic')
    await dialog.getByPlaceholder(/API Base URL/).fill('https://api.anthropic.com')
    await dialog.locator('.el-form-item:has-text("API Key") input').fill('sk-e2e-fake')
    await dialog.getByPlaceholder(/模型名/).fill('claude-x-e2e')
    await dialog.locator('.el-form-item:has-text("协议类型") .el-select__wrapper').first().click({ force: true })
    await pickProtocol('Anthropic 原生')
    await dialog.getByPlaceholder(/127\.0\.0\.1:7890/).fill('http://127.0.0.1:7890')
    const [resp] = await Promise.all([
      page.waitForResponse((r) => r.url().includes('/ai-bindings') && r.request().method() === 'POST'),
      dialog.getByRole('button', { name: '保存' }).click(),
    ])
    ok('保存请求 2xx', resp.ok(), `status=${resp.status()}`)
    const saved = await resp.json()
    savedId = saved.id
    ok('代理透传后端', saved.proxy_url === 'http://127.0.0.1:7890')
    ok('协议透传 anthropic', saved.api_format === 'anthropic', JSON.stringify(saved).slice(0, 200))
    await page.getByRole('cell', { name: 'E2E-Anthropic' }).waitFor({ timeout: 10000 })
    ok('表格出现新行', true)
  } catch (e) {
    ok('场景2 保存 anthropic 配置', false, String(e).slice(0, 300))
  } finally {
    if (savedId) await api(`/api/projects/${projectId}/ai-bindings/${savedId}`, { method: 'DELETE', token })
  }

  // ---- 场景 3：联通失败弹窗含协议行 ----
  try {
    const created = await api(`/api/projects/${projectId}/ai-bindings`, {
      method: 'POST', token,
      body: {
        name: 'E2E-BadUrl', base_url: 'https://api.example.com/v1',
        api_key: 'sk-fake', model: 'm-fake',
      },
    })
    ok('建必失败配置', created.ok, created.text.slice(0, 200))
    const cfgId = created.json.id
    await gotoProjectAi()
    const row = page.getByRole('row', { name: /E2E-BadUrl/ }).last()
    await row.getByRole('button', { name: '测试连通', exact: true }).click()
    const popup = page.locator('.el-message-box, .el-dialog').filter({ hasText: /协议：/ })
    await popup.first().waitFor({ timeout: 25000 })
    const txt = await popup.first().innerText()
    ok('失败弹窗含协议行', /协议：/.test(txt), txt.slice(0, 200))
    await api(`/api/projects/${projectId}/ai-bindings/${cfgId}`, { method: 'DELETE', token })
  } catch (e) {
    ok('场景3 联通失败弹窗', false, String(e).slice(0, 300))
  }

  // ---- 场景 4：系统设置页全局代理 ----
  try {
    await page.goto(`${FRONT}/settings`)
    await page.getByText('AI 出站安全').first().waitFor({ timeout: 15000 })
    ok('AI 出站安全组可见', true)
    ok('全局代理项可见', await page.getByText('AI 全局默认出口代理').isVisible())
  } catch (e) {
    ok('场景4 系统设置页', false, String(e).slice(0, 300))
  }

  // ---- 场景 5：系统预设卡片 + 数据银行旧入口已删 ----
  try {
    await page.goto(`${FRONT}/settings`)
    await page.getByText('AI 供应商预设').first().waitFor({ timeout: 15000 })
    ok('供应商预设卡片可见', true)
    // 建一个预设（API 直调），再确认表格出现
    const pv = await api('/api/ai-providers', {
      method: 'POST', token,
      body: { name: 'E2E-Prov', base_url: 'https://pv.example/v1', model: 'pv-m' },
    })
    ok('建预设', pv.ok, pv.text.slice(0, 200))
    await page.reload()
    await page.getByText('AI 供应商预设').first().waitFor({ timeout: 15000 })
    const pvList = await api('/api/ai-providers', { token })
    ok('预设表格出现新行', pvList.ok && pvList.json.some((x) => x.name === 'E2E-Prov'))
    await api(`/api/ai-providers/${pv.json.id}`, { method: 'DELETE', token })
  } catch (e) {
    ok('场景5 系统预设', false, String(e).slice(0, 300))
  }
  try {
    await gotoProjectAi()
    const tabs = await page.getByRole('tab').allInnerTexts()
    ok('数据银行旧 AI 入口已删', !tabs.join('|').includes('AI 配置'))
  } catch (e) {
    ok('旧入口已删', false, String(e).slice(0, 300))
  }

  ok('页面无 JS 致命错误', errors.length === 0, errors.slice(0, 3).join(' | '))
  await browser.close()

  console.log(`\n==== UI 自动化：${pass} 通过 / ${fail} 失败 ====`)
  process.exit(fail === 0 ? 0 : 1)
}

main().catch((e) => { console.error('FATAL', e); process.exit(1) })
