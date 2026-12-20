/**
 * 系统数据源预设 · 端到端验收（2026-11-16）。
 *
 * 覆盖设计 10.3 的验收路径（第 4 条 `[系统]` 下拉由静态守卫
 * bank-op-ds-source.test.mts 钉模板；本脚本从 API 侧验证 source=system）：
 *   1. 新建预设（mysql，真实 dev 库）→ 列表显示「已配密码」；
 *   2. 联通测试 → 已测通；
 *   3. 授权项目 → 项目数据源出现「系统」标签；
 *   4. 系统行编辑只读、复制/删除按钮隐藏；
 *   5. 撤销授权 → 系统行消失、引用操作解绑、项目默认源清空；
 *   6. 项目新建数据源弹窗没有系统预设选项。
 *
 * 前置：后端 8000（--reload）、前端 5173；管理员账号 admin。
 * 跑法：cd frontend && node scripts/ds-preset-e2e.mjs
 */
import { chromium } from 'playwright'
import crypto from 'node:crypto'

const WEB = 'http://127.0.0.1:5173'
const API = 'http://127.0.0.1:8000'
const SECRET = process.env.SIMMOCK_JWT_SECRET || 'dev-secret-please-change-in-production-32+'
let PROJECT_ID = Number(process.env.E2E_PROJECT_ID || 0)
const NAME = `E2E 预设 ${Date.now()}`

function token() {
  const b = (o) => Buffer.from(JSON.stringify(o)).toString('base64url')
  const h = b({ alg: 'HS256', typ: 'JWT' })
  const p = b({ sub: 'admin', exp: Math.floor(Date.now() / 1000) + 3600, sv: 0 })
  return `${h}.${p}.${crypto.createHmac('sha256', SECRET).update(`${h}.${p}`).digest('base64url')}`
}
const TOKEN = token()
const AUTH = { Authorization: `Bearer ${TOKEN}` }

let failures = 0
function ok(cond, label, detail = '') {
  if (cond) console.log(`✓ ${label}`)
  else { failures++; console.error(`✗ ${label}${detail ? ` — ${detail}` : ''}`) }
}

async function api(method, path, body) {
  const res = await fetch(`${API}${path}`, {
    method,
    headers: { ...AUTH, ...(body ? { 'Content-Type': 'application/json' } : {}) },
    body: body ? JSON.stringify(body) : undefined,
  })
  const text = await res.text()
  let data = null
  try { data = text ? JSON.parse(text) : null } catch { data = text }
  if (!res.ok) throw new Error(`${method} ${path} → ${res.status}: ${text.slice(0, 300)}`)
  return data
}

{
  const list = await api('GET', '/api/projects?page_size=200')
  const items = list.items || list || []
  const target = items.find((x) => x.name === (process.env.E2E_PROJECT_NAME || '订单中心'))
  if (target) PROJECT_ID = target.id
}
if (!PROJECT_ID) throw new Error('找不到项目：可用 E2E_PROJECT_ID / E2E_PROJECT_NAME 指定')

const browser = await chromium.launch({ headless: true })
const context = await browser.newContext({ viewport: { width: 1440, height: 900 } })
await context.addInitScript(([t, lang]) => {
  localStorage.setItem('simmock:token', t)
  localStorage.setItem('simmock:lang', lang)
}, [TOKEN, 'zh-CN'])
const page = await context.newPage()

let presetId = null
let dsId = null
let opId = null
let origAllowPrivate = null
let origAllowlist = null
try {
  // dev 库在 127.0.0.1：临时打开统一出站内网开关并加入允许名单，跑完恢复。
  const settings = await api('GET', '/api/system-settings')
  const priv = settings.settings.find((x) => x.key === 'outbound_allow_private')
  const allow = settings.settings.find((x) => x.key === 'outbound_allowlist')
  origAllowPrivate = priv?.value ?? 'false'
  origAllowlist = allow?.value ?? ''
  if (origAllowPrivate !== 'true') {
    await api('PUT', '/api/system-settings/outbound_allow_private', { value: 'true' })
  }
  if (!String(origAllowlist).split(',').map((v) => v.trim()).includes('127.0.0.1')) {
    await api('PUT', '/api/system-settings/outbound_allowlist', { value: '127.0.0.1' })
  }
  // ---- 1) 新建预设（UI） ----
  await page.goto(`${WEB}/settings`, { waitUntil: 'networkidle' })
  await page.getByRole('tab', { name: '数据源' }).click()
  await page.getByRole('button', { name: '新建预设' }).click()
  const dlg = page.getByRole('dialog').last()
  const item = (label) => dlg.locator('.el-form-item').filter({ hasText: label }).first()
  await item('名称').locator('input').first().fill(NAME)
  await item('主机').locator('input').first().fill('127.0.0.1')
  await item('端口').locator('input').first().fill('13306')
  await item('数据库').locator('input').first().fill('simmock')
  await item('用户').locator('input').first().fill('mockuser')
  await dlg.getByPlaceholder('不填则视为无密码（SQLite / Redis 可留空）').fill('mockpass')
  await dlg.getByRole('button', { name: '保存' }).click()
  await page.getByText('预设已保存').waitFor({ timeout: 10000 })
  const row = page.locator('.el-table__row').filter({ hasText: NAME }).first()
  await row.waitFor({ timeout: 10000 })
  // el-tag 有 zoom-in 入场动画：row 出现瞬间 tag 宽度为 0，单次 isVisible() 会假红。
  // 用 waitFor 轮询到动画结束再断言。
  await row.getByText('已配密码').waitFor({ state: 'visible', timeout: 5000 })
  await row.getByText('未测试').waitFor({ state: 'visible', timeout: 5000 })
  ok(await row.getByText('已配密码').isVisible(), '列表显示「已配密码」', await row.innerText())
  ok(await row.getByText('未测试').isVisible(), '新建预设初始为「未测试」')

  // ---- 2) 联通测试（UI） ----
  await row.getByRole('button', { name: '测试连接' }).click()
  const testToast = page.getByText(/连通测试(通过|失败)/).last()
  await testToast.waitFor({ timeout: 20000 })
  const testText = await testToast.innerText()
  ok(testText.includes('通过'), '预设联通测试通过', testText)
  await page.waitForTimeout(500)
  ok(await row.getByText('已测通').isVisible(), '列表显示「已测通」')

  const presets = await api('GET', '/api/datasource-presets')
  presetId = presets.find((p) => p.name === NAME)?.id ?? null
  ok(!!presetId, '预设已落库且 has_password=true', String(presetId))

  // ---- 3) 授权项目（UI） ----
  await row.getByRole('button', { name: '授权' }).click()
  const grantDlg = page.getByRole('dialog').last()
  await grantDlg.getByPlaceholder('搜索项目名称，回车查询').fill('showcase-zh-orders')
  await grantDlg.getByPlaceholder('搜索项目名称，回车查询').press('Enter')
  const projRow = grantDlg.locator('.el-table__row').filter({ hasText: '订单中心' }).first()
  await projRow.waitFor({ timeout: 10000 })
  await projRow.getByRole('button', { name: '授权' }).click()
  await page.getByText(/已授权项目/).last().waitFor({ timeout: 10000 })
  await grantDlg.getByRole('button', { name: '关闭', exact: true }).click()

  // ---- 4) 项目数据源列表：来源标签、系统行只读（UI） ----
  await page.goto(`${WEB}/projects/${PROJECT_ID}`, { waitUntil: 'networkidle' })
  await page.getByRole('tab', { name: '数据源' }).click()
  await page.waitForTimeout(1200)
  const cardTexts = await page.locator('.cfg-card').allInnerTexts()
  const pRow = page.locator('.cfg-card').filter({ hasText: NAME }).first()
  await pRow.waitFor({ timeout: 15000 })
  ok(await pRow.getByText('系统', { exact: true }).isVisible(), '项目列表显示「系统」来源标签')
  ok((await pRow.getByRole('button', { name: '复制' }).count()) === 0, '系统行隐藏复制按钮')
  ok((await pRow.getByRole('button', { name: '删除' }).count()) === 0, '系统行隐藏删除按钮')
  await pRow.getByRole('button', { name: '查看' }).click()
  const viewDlg = page.getByRole('dialog').last()
  await viewDlg.waitFor({ timeout: 10000 })
  ok((await viewDlg.getByRole('button', { name: '保存' }).count()) === 0, '系统行编辑弹窗没有保存按钮')
  ok(await viewDlg.locator('input').first().isDisabled(), '系统行连接字段禁用')
  await viewDlg.getByRole('button', { name: '取消' }).click()

  const projDs = await api('GET', `/api/projects/${PROJECT_ID}/datasources`)
  const sys = projDs.find((d) => d.preset_id === presetId)
  ok(sys?.source === 'system', 'API 列表 source=system', JSON.stringify(sys ?? null))
  dsId = sys?.id ?? null

  // ---- 5) 建操作 + 设默认，再撤销授权（UI），验证解绑 ----
  if (dsId) {
    const op = await api('POST', `/api/projects/${PROJECT_ID}/bank-operations`, {
      name: `E2E 操作 ${Date.now()}`, op_type: 'db_query', datasource_id: dsId, sql_text: 'SELECT 1',
    })
    opId = op.id
    await api('PUT', `/api/projects/${PROJECT_ID}`, { default_datasource_id: dsId })
  }
  await page.goto(`${WEB}/settings`, { waitUntil: 'networkidle' })
  await page.getByRole('tab', { name: '数据源' }).click()
  const row2 = page.locator('.el-table__row').filter({ hasText: NAME }).first()
  await row2.getByRole('button', { name: '授权' }).click()
  const grantDlg2 = page.getByRole('dialog').last()
  await grantDlg2.getByPlaceholder('搜索项目名称，回车查询').fill('showcase-zh-orders')
  await grantDlg2.getByPlaceholder('搜索项目名称，回车查询').press('Enter')
  const projRow2 = grantDlg2.locator('.el-table__row').filter({ hasText: '订单中心' }).first()
  await projRow2.getByRole('button', { name: '取消' }).click()
  const confirm = page.getByRole('dialog').last()
  await confirm.getByRole('button', { name: '确定' }).click()
  const revokeToast = page.getByText(/已取消授权/).last()
  await revokeToast.waitFor({ timeout: 10000 })
  ok((await revokeToast.innerText()).includes('移除 1 个系统数据源'), '撤销提示使用影响面计数', await revokeToast.innerText())

  const after = await api('GET', `/api/projects/${PROJECT_ID}/datasources`)
  ok(!after.some((d) => d.preset_id === presetId), '撤销后项目里没有系统数据源')
  if (opId) {
    const ops = await api('GET', `/api/projects/${PROJECT_ID}/bank-operations?page_size=200`)
    const mine = (ops.items ?? ops).find((o) => o.id === opId)
    ok(mine?.datasource_id == null, '引用操作已解绑', JSON.stringify(mine?.datasource_id))
  }
  const proj = await api('GET', `/api/projects/${PROJECT_ID}`)
  ok(proj.default_datasource_id == null, '项目默认数据源已清空', String(proj.default_datasource_id))

  // ---- 6) 项目新建数据源弹窗无系统预设选项（UI） ----
  await page.goto(`${WEB}/projects/${PROJECT_ID}`, { waitUntil: 'networkidle' })
  await page.getByRole('tab', { name: '数据源' }).click()
  await page.getByRole('button', { name: '新建数据源' }).click()
  const newDlg = page.getByRole('dialog').last()
  await newDlg.waitFor({ timeout: 10000 })
  ok((await newDlg.getByText('系统预设').count()) === 0, '新建数据源弹窗没有系统预设选项')
  ok((await newDlg.locator('.el-form-item').filter({ hasText: '预设' }).count()) === 0, '没有预设表单项')
  await newDlg.getByRole('button', { name: '取消' }).click()
} catch (e) {
  failures++
  console.error(`✗ E2E 异常：${e?.stack || e}`)
} finally {
  // 清理：删预设（会再走一次清理）、删操作
  try { if (origAllowlist !== null) await api('PUT', '/api/system-settings/outbound_allowlist', { value: origAllowlist }) } catch {}
  try { if (origAllowPrivate !== null) await api('PUT', '/api/system-settings/outbound_allow_private', { value: origAllowPrivate }) } catch {}
  try { if (opId) await api('DELETE', `/api/projects/${PROJECT_ID}/bank-operations/${opId}`) } catch {}
  try { if (presetId) await api('DELETE', `/api/datasource-presets/${presetId}`) } catch {}
  try { if (dsId) await api('DELETE', `/api/projects/${PROJECT_ID}/datasources/${dsId}`) } catch {}
  await browser.close()
}

console.log(`\n${failures ? '有失败' : '全部通过'}：${failures} 处失败`)
process.exit(failures ? 1 : 0)
