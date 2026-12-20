/**
 * 冷加载请求预算审计（2026-11-17）。
 *
 * 回答「刷新一次怎么几百个请求」：dev 下 Vite 按模块服务，每个 .vue/.ts 都是
 * 独立请求（304 只表示协商缓存命中，仍占请求数）；生产构建把同一页面打到
 * 十几个请求。本脚本把「模块请求」与「真实 API」分开统计，并检出重复 API。
 *
 * 实测（项目 75，2026-11-17）：
 *   /settings                dev 243（脚本 233 / API 8）  prod 16（脚本 5 / API 8）
 *   /projects/:id/workbench  dev 366（脚本 358 / API 6）  prod 26（脚本 17 / API 6）
 *   /projects/:id/.../vars   dev 369（脚本 360 / API 7）  prod 29（脚本 19 / API 7）
 *
 * 用法：
 *   node scripts/request-budget.runtime.mjs /settings
 *   node scripts/request-budget.runtime.mjs /settings http://127.0.0.1:4173  # vite preview
 * 退出码：初始加载出现重复 API 或 pageerror 时为 1。
 */
import { chromium } from 'playwright'

const PATH = process.argv[2] ?? '/settings'
const BASE = process.argv[3] ?? process.env.AUDIT_BASE_URL ?? 'http://127.0.0.1:5173'
const API = process.env.AUDIT_API_URL ?? 'http://127.0.0.1:8000'

const lr = await fetch(`${API}/api/auth/login`, {
  method: 'POST', headers: { 'Content-Type': 'application/json' },
  body: JSON.stringify({ username: 'admin', password: 'SimMockDev!2026' }),
})
const token = (await lr.json()).access_token

const browser = await chromium.launch({ headless: true })
const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } })
await ctx.addInitScript((t) => {
  localStorage.setItem('simmock:token', t)
  localStorage.setItem('simmock:lang', 'zh-CN')
  // 复刻真实用户：全局页会回退「上次项目」，AppShell 因此多两个请求
  if (!localStorage.getItem('simmock.rail.lastProject')) {
    localStorage.setItem('simmock.rail.lastProject', '75')
  }
}, token)
const page = await ctx.newPage()
const reqs = []
page.on('request', (r) => reqs.push({ url: r.url(), type: r.resourceType(), method: r.method() }))
const errors = []
page.on('pageerror', (e) => errors.push(String(e)))
await page.goto(`${BASE}${PATH}`, { waitUntil: 'networkidle' })
await page.waitForTimeout(1800)

const byType = {}
for (const r of reqs) byType[r.type] = (byType[r.type] ?? 0) + 1

const api = reqs.filter((r) => {
  try { return new URL(r.url).pathname.startsWith('/api/') } catch { return false }
})
const group = new Map()
for (const r of api) {
  const u = new URL(r.url)
  const key = `${r.method} ${u.pathname}${u.search}`
  group.set(key, (group.get(key) ?? 0) + 1)
}
const dupes = [...group.entries()].filter(([, n]) => n > 1).sort((a, b) => b[1] - a[1])
const urlCount = new Map()
for (const r of reqs) urlCount.set(r.url, (urlCount.get(r.url) ?? 0) + 1)
const dupUrls = [...urlCount.entries()].filter(([, n]) => n > 1)

console.log(`path=${PATH} base=${BASE}`)
console.log(`total=${reqs.length} byType=${JSON.stringify(byType)}`)
console.log(`api_total=${api.length} api_unique=${group.size}`)
console.log('--- 接口调用 ---')
for (const [k, n] of [...group.entries()].sort((a, b) => b[1] - a[1])) console.log(`${n}× ${k}`)
if (dupes.length) {
  console.log('--- 重复接口 ---')
  for (const [k, n] of dupes) console.log(`${n}× ${k}`)
}
if (dupUrls.length) {
  console.log(`--- 重复资源 ${dupUrls.length} 个 ---`)
  for (const [u, n] of dupUrls.slice(0, 10)) console.log(`${n}× ${u}`)
}
if (errors.length) console.log('pageErrors:', errors.slice(0, 5))
const bad = dupes.length > 0 || errors.length > 0
console.log(bad ? '\n有重复接口或运行时错误' : '\n无重复接口')
await browser.close()
process.exit(bad ? 1 : 0)
