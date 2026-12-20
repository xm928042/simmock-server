#!/usr/bin/env node
/**
 * 按固定场景录制展示素材（webm）与截图。
 *
 * 依赖 seed_demo.py 生成的 seed.json；不启动服务、不改产品代码。
 */

import fs from 'node:fs'
import path from 'node:path'
import { createRequire } from 'node:module'
import { parseArgs } from 'node:util'

import { SCENES, SHOTS } from './scenes.mjs'

const require = createRequire(import.meta.url)

const UI = {
  zh: {
    logs: '调用日志',
    more: '更多',
    bank: '数据银行',
    vars: '变量',
    iface: '接口变量',
    history: '历史会话',
    newChat: '新开会话',
    match: '匹配条件',
    response: '响应',
  },
  en: {
    logs: 'Call Logs',
    more: 'More',
    bank: 'Data Bank',
    vars: 'Variables',
    iface: 'Interface variables',
    history: 'History',
    newChat: 'New chat',
    match: 'Match conditions',
    response: 'Response',
  },
}

const VIEWPORT = { width: 1440, height: 900 }

function initPage({ token, lang }) {
  try {
    localStorage.setItem('simmock:token', token)
    localStorage.setItem('simmock:lang', lang)
  } catch (e) {
    /* about:blank 等受限上下文 */
  }
  const install = () => {
    if (!document.body || document.querySelector('[data-showcase-cursor]')) return
    const dot = document.createElement('div')
    dot.setAttribute('data-showcase-cursor', '')
    Object.assign(dot.style, {
      position: 'fixed',
      left: '0',
      top: '0',
      width: '18px',
      height: '18px',
      marginLeft: '-9px',
      marginTop: '-9px',
      borderRadius: '50%',
      background: 'rgba(37, 99, 235, 0.55)',
      border: '2px solid rgba(255,255,255,0.95)',
      boxShadow: '0 2px 8px rgba(0,0,0,0.25)',
      pointerEvents: 'none',
      zIndex: '999999',
      transition: 'left 80ms linear, top 80ms linear, background 80ms linear',
    })
    document.body.appendChild(dot)
    window.addEventListener('mousemove', (event) => {
      dot.style.left = `${event.clientX}px`
      dot.style.top = `${event.clientY}px`
    }, true)
    window.addEventListener('mousedown', () => {
      dot.style.background = 'rgba(220, 38, 38, 0.7)'
    }, true)
    window.addEventListener('mouseup', () => {
      dot.style.background = 'rgba(37, 99, 235, 0.55)'
    }, true)
  }
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', install)
  } else {
    install()
  }
}

async function waitVisible(page, selector, timeout = 20000) {
  await page.locator(selector).first().waitFor({ state: 'visible', timeout })
}

async function clickText(page, selector, text) {
  const locator = page.locator(selector, { hasText: text }).first()
  await locator.waitFor({ state: 'visible' })
  await locator.click()
}

async function openApiDetail(page, data) {
  await page.goto(`${data.frontend}/projects/${data.seed.project.id}/workbench/apis/${data.seed.apis.orders.id}`)
  await waitVisible(page, '.monaco-editor')
  await waitVisible(page, '.sl-item')
  await page.waitForTimeout(600)
}

async function clickStub(page, name) {
  await page.locator('.sl-item-name', { hasText: name }).first().click()
  await page.waitForTimeout(500)
}

async function openMatchHeaderTab(page, data) {
  await page.getByRole('tab', { name: data.ui.match, exact: true }).click()
  await waitVisible(page, '#ee-match-tab-headers')
  await page.locator('#ee-match-tab-headers').click()
  await page.waitForTimeout(400)
}

async function openResponseTab(page, data) {
  await page.getByRole('tab', { name: data.ui.response, exact: true }).click()
  await waitVisible(page, '.preview-output')
}

async function filterProjects(page, data) {
  await page.goto(`${data.frontend}/projects`)
  const input = page.locator('.page-filter-input input').first()
  await input.waitFor({ state: 'visible' })
  await input.fill(data.seed.project.code)
  await page.locator('.mp-acts button').first().click()
  await waitVisible(page, '.el-table__body-wrapper tbody tr')
  await page.waitForTimeout(900)
}

async function enterWorkbench(page, data) {
  await page.locator('.mp-op').first().click()
  await waitVisible(page, '.dir-tree-body')
  await page.waitForTimeout(900)
}

async function expandBusinessDir(page, data) {
  const row = page.locator('.dir-tree-body .el-tree-node__content', {
    hasText: data.seed.dirs.business.name,
  }).first()
  await row.waitFor({ state: 'visible' })
  const icon = row.locator('.el-tree-node__expand-icon').first()
  const expanded = await icon.evaluate((el) => el.classList.contains('expanded')).catch(() => false)
  if (!expanded) await icon.click()
  await page.waitForTimeout(500)
}

async function clickOrdersNode(page, data) {
  const node = page.locator('.dir-tree-body .el-tree-node__content', {
    hasText: data.seed.apis.orders.name,
  }).first()
  await node.waitFor({ state: 'visible' })
  await node.click()
  await waitVisible(page, '.sl-item')
}

async function openDataBank(page, data) {
  await page.goto(`${data.frontend}/projects/${data.seed.project.id}/workbench`)
  await waitVisible(page, '.wb-actions')
  await page.locator('.wb-action', { hasText: data.ui.more }).first().click()
  await page.locator('.el-dropdown-menu__item', { hasText: data.ui.bank }).first().click()
  await waitVisible(page, '.db-filter-ops')
  await page.waitForTimeout(500)
}

async function runDataBankOperation(page, data) {
  if (data.seed.bank.executed !== true) {
    // 数据银行演示依赖一次真实试运行；静默跳过会录出空变量表。
    throw new Error(
      `data bank run failed for ${data.lang}: ${data.seed.bank.error || 'not executed'}`,
    )
  }
  const row = page.locator('.el-table__row', { hasText: data.seed.bank.sql_op_name }).first()
  await row.waitFor({ state: 'visible' })
  await row.locator('.ai-op').first().click()
  const capture = page.locator('.db-run-capture').first()
  await capture.waitFor({ state: 'visible', timeout: 30000 })
  await capture.evaluate((el) => el.scrollIntoView({ block: 'center', behavior: 'instant' }))
  await page.waitForTimeout(900)
  // 试运行结果是一个 append-to-body 的遮罩弹窗，不关掉会拦截后续页签点击
  const dialog = page.locator('.el-dialog:visible').filter({ has: page.locator('.db-run-capture') }).first()
  await dialog.locator('.el-dialog__headerbtn').click()
  await page.waitForTimeout(500)
}

async function openVariablesTab(page, data) {
  await page.getByRole('tab', { name: data.ui.vars, exact: true }).click()
  await page.waitForTimeout(400)
  await page.getByRole('tab', { name: data.ui.iface, exact: true }).click()
  await page.waitForTimeout(600)
  // 接口级变量必须选接口才会加载；不选会停在空表。
  const select = page.locator('.db-filter-api').first()
  if (await select.count()) {
    await select.click()
    const option = page
      .locator('.el-select-dropdown:visible .el-select-dropdown__item', {
        hasText: data.seed.apis.orders.name,
      })
      .first()
    await option.waitFor({ state: 'visible', timeout: 10000 })
    await option.click()
  }
  await page.waitForTimeout(1500)
}

async function openLogsAndDetail(page, data) {
  await clickText(page, '.rail-nav .nav-item', data.ui.logs)
  await waitVisible(page, '.el-table__body-wrapper tbody tr')
  await page.waitForTimeout(600)
  await page.locator('.el-table__body-wrapper tbody tr').first().click()
  await page.locator('.el-drawer:visible').first().waitFor({ state: 'visible', timeout: 20000 })
  await page.waitForTimeout(900)
}

async function openAiPanel(page) {
  if (!(await page.locator('.ai-panel').first().isVisible().catch(() => false))) {
    await page.locator('.ai-ball').first().click()
  }
  await waitVisible(page, '.ai-panel')
  await page.waitForTimeout(1200)
}

async function runScene(key, page, data) {
  switch (key) {
    case 'hero': {
      await filterProjects(page, data)
      await enterWorkbench(page, data)
      await expandBusinessDir(page, data)
      await clickOrdersNode(page, data)
      await page.waitForTimeout(900)
      break
    }
    case 'template': {
      await openApiDetail(page, data)
      await clickStub(page, data.seed.examples.prod.name)
      await openMatchHeaderTab(page, data)
      await page.waitForTimeout(1200)
      await clickStub(page, data.seed.examples.default.name)
      await openResponseTab(page, data)
      await page.waitForTimeout(900)
      break
    }
    case 'try-log': {
      await openApiDetail(page, data)
      await page.locator('.ee-meta-try').first().click()
      await waitVisible(page, '.trc-run')
      await page.locator('.trc-run').first().click()
      await page.locator('.send-result').first().waitFor({ state: 'visible', timeout: 30000 })
      await page.waitForTimeout(1500)
      await page.keyboard.press('Escape')
      await page.waitForTimeout(700)
      await openLogsAndDetail(page, data)
      break
    }
    case 'databank': {
      await openDataBank(page, data)
      await runDataBankOperation(page, data)
      await openVariablesTab(page, data)
      break
    }
    default:
      throw new Error(`unknown scene: ${key}`)
  }
}

async function captureShot(key, page, data) {
  switch (key) {
    case 'projects': {
      await filterProjects(page, data)
      break
    }
    case 'api-stub': {
      await openApiDetail(page, data)
      await clickStub(page, data.seed.examples.prod.name)
      await openMatchHeaderTab(page, data)
      await page.waitForTimeout(1000)
      break
    }
    case 'template': {
      await openApiDetail(page, data)
      await waitVisible(page, '.preview-output')
      await page.waitForTimeout(800)
      break
    }
    case 'databank': {
      await openDataBank(page, data)
      await runDataBankOperation(page, data)
      await openVariablesTab(page, data)
      break
    }
    case 'logs': {
      await page.goto(`${data.frontend}/projects/${data.seed.project.id}/workbench/logs`)
      await waitVisible(page, '.el-table__body-wrapper tbody tr')
      await page.waitForTimeout(600)
      await page.locator('.el-table__body-wrapper tbody tr').first().click()
      await page.locator('.el-drawer:visible').first().waitFor({ state: 'visible', timeout: 20000 })
      await page.waitForTimeout(900)
      break
    }
    case 'ai': {
      await page.goto(`${data.frontend}/projects/${data.seed.project.id}/workbench`)
      await waitVisible(page, '.dir-tree-body')
      await openAiPanel(page)
      // 两种语言都展示默认空状态：引导用户可以创建项目 / 接口 / 模板。
      const newChat = page.locator(`button[aria-label="${data.ui.newChat}"]`).first()
      if (await newChat.count()) {
        await newChat.click()
        await page.waitForTimeout(900)
      }
      data.aiSource = (await page.locator('.ai-empty').count()) ? 'empty-state' : 'history'
      await page.waitForTimeout(800)
      break
    }
    default:
      throw new Error(`unknown shot: ${key}`)
  }
}

function checkSeed(seed) {
  if (!seed || !seed.base_url || !seed.frontend_url) {
    throw new Error('seed.json missing base_url/frontend_url')
  }
  for (const lang of ['zh', 'en']) {
    const data = seed.languages?.[lang]
    if (!data) throw new Error(`seed.json missing language: ${lang}`)
    for (const key of ['project', 'dirs', 'apis', 'examples', 'bank']) {
      if (!data[key]) throw new Error(`seed.json ${lang} missing ${key}`)
    }
    for (const [key, value] of Object.entries(data.dirs)) {
      if (!value.id || !value.name) throw new Error(`seed.json ${lang}.dirs.${key} incomplete`)
    }
    for (const key of ['orders', 'order_detail']) {
      if (!data.apis[key]?.id || !data.apis[key]?.name) throw new Error(`seed.json ${lang}.apis.${key} incomplete`)
    }
    for (const key of ['default', 'prod', 'page2']) {
      if (!data.examples[key]?.id || !data.examples[key]?.name) throw new Error(`seed.json ${lang}.examples.${key} incomplete`)
    }
    if (data.bank.executed !== true || !data.bank.sql_op_name) {
      throw new Error(
        `seed.json ${lang}.bank not ready: ${data.bank.error || 'operation not executed'}`,
      )
    }
  }
  const expected = ['databank', 'hero', 'template', 'try-log']
  const actual = SCENES.map((s) => s.key).sort()
  if (actual.join(',') !== expected.join(',')) throw new Error('SCENES keys mismatch')
  console.log('check ok: zh, en')
}

async function login(baseUrl, username, password) {
  const res = await fetch(`${baseUrl}/api/auth/login`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ username, password }),
  })
  if (!res.ok) throw new Error(`login failed: HTTP ${res.status}`)
  const body = await res.json()
  return body.access_token
}

async function main() {
  const { values } = parseArgs({
    options: {
      lang: { type: 'string' },
      only: { type: 'string' },
      'base-url': { type: 'string' },
      seed: { type: 'string', default: 'scripts/showcase/.work/seed.json' },
      out: { type: 'string', default: 'scripts/showcase/.work' },
      username: { type: 'string', default: 'admin' },
      password: { type: 'string', default: 'SimMockDev!2026' },
      check: { type: 'boolean', default: false },
    },
  })

  const seed = JSON.parse(fs.readFileSync(values.seed, 'utf8'))
  if (values.check) {
    checkSeed(seed)
    return
  }

  if (!values.lang || !['zh', 'en'].includes(values.lang)) {
    throw new Error('--lang zh|en is required')
  }
  const lang = values.lang
  const frontend = (values['base-url'] || seed.frontend_url).replace(/\/$/, '')
  const outDir = values.out
  const only = values.only ? new Set(values.only.split(',').map((s) => s.trim())) : null
  const token = await login(seed.base_url, values.username, values.password)

  fs.mkdirSync(path.join(outDir, 'videos', lang), { recursive: true })
  fs.mkdirSync(path.join(outDir, 'shots', lang), { recursive: true })

  const { chromium } = require('../../frontend/node_modules/playwright')
  const browser = await chromium.launch({ headless: true })
  try {
    for (const scene of SCENES) {
      if (only && !only.has(scene.key)) continue
      const rawDir = path.join(outDir, 'videos', lang, `${scene.key}-raw`)
      fs.rmSync(rawDir, { recursive: true, force: true })
      fs.mkdirSync(rawDir, { recursive: true })
      const context = await browser.newContext({
        viewport: VIEWPORT,
        recordVideo: { dir: rawDir, size: VIEWPORT },
      })
      await context.addInitScript(initPage, { token, lang: lang === 'zh' ? 'zh-CN' : 'en' })
      const page = await context.newPage()
      const data = { lang, frontend, seed: seed.languages[lang], ui: UI[lang], aiSource: null }
      const started = Date.now()
      let failure = null
      try {
        await runScene(scene.key, page, data)
      } catch (err) {
        failure = err
      } finally {
        const remain = scene.duration_s * 1000 - (Date.now() - started)
        if (remain > 0) await page.waitForTimeout(remain)
        await context.close()
      }
      if (failure) throw failure
      const videos = fs.readdirSync(rawDir).filter((f) => f.endsWith('.webm'))
      if (videos.length !== 1) {
        throw new Error(`expected 1 video for ${scene.key}, got ${videos.length}`)
      }
      fs.renameSync(path.join(rawDir, videos[0]), path.join(outDir, 'videos', lang, `${scene.key}.webm`))
      fs.rmSync(rawDir, { recursive: true, force: true })
      console.log(`scene ${lang}/${scene.key} ok`)
    }

    for (const shot of SHOTS) {
      if (only && !only.has(shot.key)) continue
      const context = await browser.newContext({ viewport: VIEWPORT })
      await context.addInitScript(initPage, { token, lang: lang === 'zh' ? 'zh-CN' : 'en' })
      const page = await context.newPage()
      const data = { lang, frontend, seed: seed.languages[lang], ui: UI[lang], aiSource: null }
      try {
        await captureShot(shot.key, page, data)
        await page.evaluate(() => document.querySelector('[data-showcase-cursor]')?.remove())
        const file = path.join(outDir, 'shots', lang, `shot-${shot.key}.png`)
        await page.screenshot({ path: file })
        if (shot.key === 'ai') {
          fs.writeFileSync(
            path.join(outDir, 'shots', lang, 'ai.json'),
            JSON.stringify({ source: data.aiSource || 'unknown' }),
            'utf8',
          )
        }
        console.log(`shot ${lang}/${shot.key} ok`)
      } finally {
        await context.close()
      }
    }
  } finally {
    await browser.close()
  }
}

main().catch((err) => {
  console.error(err)
  process.exit(1)
})
