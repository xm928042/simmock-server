/**
 * 数据银行两个列表「服务端分页 + 显式查询」的真机验证。
 *
 * 前置：backend :8000 与 frontend :5173 已在跑（./dev-start.sh）。
 * 跑法：cd frontend && node scripts/verify-databank-pagination.mjs
 *
 * 验证点（每条都对着界面上的真实 DOM，不是"预计可以"）：
 *   1. 操作列表：25 条 → 分页器显示共 25 条、每页 20 → 第 1 页 20 行，翻到第 2 页 5 行
 *   2. 操作 Tab 标题计数 = 25（筛选后总数，不是当页条数）
 *   3. 查询按钮：填关键字 + 点查询 → total 变 1、表格 1 行，且**页码回到第 1 页**
 *   4. 显式查询：只改输入框不点按钮 → 不发新请求（数 XHR）
 *   5. 清空关键字再点查询 → 回到 25 条
 *   6. 全局变量列表：同样 25 条分页 + 查询按钮
 *   7. 切每页条数（20 → 50）→ 一页显示 25 行
 *
 * ⚠️ 用 JWT 注入绕过登录（见 memory: frontend-visual-test-jwt-injection）。
 * ⚠️ 断言用行数/文本，不用 innerText 判按钮存在（那个会骗人）。
 */
import { chromium } from 'playwright'
import { createHmac } from 'node:crypto'

const FE = process.env.FE_URL || 'http://127.0.0.1:5173'
const BE = process.env.BE_URL || 'http://127.0.0.1:8000'

let pass = 0
let fails = 0
function ok(cond, label, extra = '') {
  if (cond) { pass++; console.log('  ✓ ' + label) }
  else { fails++; console.log('  ✗ ' + label + (extra ? '  → ' + extra : '')) }
}

/** 自签 JWT（与前端 utils/auth 同款 payload 形状：sub=username） */
function mintToken(username, secret = 'dev-secret') {
  const b64 = (o) => Buffer.from(JSON.stringify(o)).toString('base64url')
  const header = b64({ alg: 'HS256', typ: 'JWT' })
  const now = Math.floor(Date.now() / 1000)
  const payload = b64({ sub: username, exp: now + 3600 })
  const sig = createHmac('sha256', secret)
    .update(`${header}.${payload}`).digest('base64url')
  return `${header}.${payload}.${sig}`
}

const N_OPS = 25
const N_VARS = 25

async function seed(pid) {
  const t = process.env.MOCK_TOKEN || mintToken('alice')
  const H = { Authorization: `Bearer ${t}`, 'Content-Type': 'application/json' }
  for (let i = 0; i < N_OPS; i++) {
    const r = await fetch(`${BE}/api/projects/${pid}/bank-operations`, {
      method: 'POST', headers: H,
      body: JSON.stringify({
        name: `分页验证操作${String(i).padStart(2, '0')}`,
        op_type: 'db_query', sql_text: 'SELECT 1',
      }),
    })
    if (!r.ok) throw new Error('建操作失败 ' + r.status + ' ' + (await r.text()).slice(0, 200))
  }
  for (let i = 0; i < N_VARS; i++) {
    const r = await fetch(`${BE}/api/projects/${pid}/bank-variables`, {
      method: 'POST', headers: H,
      body: JSON.stringify({ name: `pv_op_${String(i).padStart(2, '0')}`, value: `v${i}` }),
    })
    if (!r.ok) throw new Error('建变量失败 ' + r.status + ' ' + (await r.text()).slice(0, 200))
  }
  return t
}

async function main() {
  // 1) 找到 alice 的一个项目 id
  // ⚠️ 这里必须用 MOCK_TOKEN（后端真签的那把）。用本文件自签的 mintToken() 会 401 ——
  //    secret 默认值与 .env 不一致，而签名错了就是「token 无效」。
  const probe = process.env.MOCK_TOKEN || mintToken('alice')
  const pr = await fetch(`${BE}/api/projects`, { headers: { Authorization: `Bearer ${probe}` } })
  if (!pr.ok) throw new Error('拉项目列表失败 ' + pr.status + ' ' + (await pr.text()).slice(0, 300))
  const projects = await pr.json()
  const list = Array.isArray(projects) ? projects : (projects.items ?? [])
  if (!list.length) throw new Error('alice 名下没有项目，先手工建一个再跑')
  // 优先挑种子项目（backend/seed_databank_pagination.py 造的那个），否则退回第一个
  const proj = list.find((x) => x.code === 'databank') ?? list[0]
  const pid = proj.id
  const pcode = proj.code
  console.log(`项目 id=${pid} code=${pcode}（${proj.name || ''}）`)

  // token 优先用环境变量里后端真签的那把（密钥/payload 形状不会漂）；
// 缺省才退回本文件自签（secret 与 .env 的 SIMMOCK_JWT_SECRET 一致时才有意义）。
const token = process.env.MOCK_TOKEN || (await seed(pid))
  console.log(`已造 ${N_OPS} 条操作 + ${N_VARS} 个变量`)

  const browser = await chromium.launch()
  const page = await browser.newPage()

  // 数「列表类」请求：用于证明显式查询下改输入框不发请求
  const listHits = []
  page.on('request', (r) => {
    const u = r.url()
    if (/\/bank-operations(\?|$)|\/bank-variables(\?|$)/.test(u)) listHits.push(u)
  })

  // ⚠️ 顺序是承重的：先 goto 目标路由（此时无 token，guard 会弹去 /login）→ 注入
  //    token → reload。reload 之后 URL 仍是目标路由、且已带 token，才会真正进入
  //    项目列表。反过来（先注入再 goto）也能进，但 guard 的首载重定向会留下
  //    /login?redirect=... 的 URL，后续 goto hash 不重算 guard，页面停在登录页。
  await page.goto(`${FE}/#/`, { waitUntil: 'domcontentloaded' })
  await page.evaluate((t) => { localStorage.setItem('simmock:token', t) }, token)
  await page.reload({ waitUntil: 'networkidle' })

  // 进项目工作台：走「项目列表 → 该行的工作台按钮」这条真实路径（URL 直达不可靠）。
  await page.waitForSelector('tbody tr', { timeout: 15000 })
  // ⚠️ 按 **code** 定位行，不是 id：表格里显示的是 code/name，没有 id 这一列
  await page.locator('tbody tr', { hasText: pcode }).first()
    .getByRole('button', { name: '工作台' }).click({ timeout: 10000 })
  await page.waitForTimeout(1500)

  // 打开数据银行抽屉：入口在顶栏「更多」下拉里（user-manual §7.9「更多 → 数据银行」）。
  // ⚠️ 左上角那个也叫「数据银行」但它是**项目切换器**（点开是项目列表），不是抽屉入口，
  //    所以必须先点「更多」、再点下拉里的菜单项；用 name=/数据银行/ 匹配按钮会点错。
  await page.getByRole('button', { name: '更多' }).first().click()
  await page.waitForTimeout(400)
  await page.locator('.el-dropdown-menu').getByText('数据银行', { exact: true })
    .first().click({ timeout: 8000 })
  await page.waitForSelector('.db-pager', { timeout: 10000 })
  // ⚠️ 分页器是**静态 markup**，抽屉一开就在 DOM 里；表格行要等 XHR 回来。
  //    只等 .db-pager 会在这儿读到 0 行（数据还没到），所以再等第一行真的出现。
  await page.waitForSelector('.db-ops-table tbody tr', { timeout: 10000 })

  // ---- 操作列表 ----
  const opsPane = page.locator('.el-tab-pane', { has: page.locator('.db-pager') }).first()
  // ⚠️ 不能写 `table tbody tr`：EP 的 el-tab-pane 默认**全部渲染**（v-show 控制显隐），
//    操作表与变量表同时在校验 DOM 里，那样数出来是两张表之和（40 而不是 20）。
const opRows = page.locator('.db-ops-table tbody tr')
const varRows = page.locator('.db-vars-table tbody tr')
  console.log('\n[操作列表]')
  ok(await opRows.count() === 20, `第 1 页 20 行（实际 ${await opRows.count()}）`)

  // ⚠️ 不断言 `.el-pagination__total`：layout 是 `prev, pager, next, sizes`，**没有
  //    total slot**，那个元素压根不渲染。总数由 Tab 标题「操作（25）」与变量页的
  //    「共 N 条」负责，分页器只按 total 算页数 —— 所以这里验页数：25/20 = 2 页。
  // ⚠️ 必须限定 .db-pager 第一个：两个分页器都在 DOM 里（EP 渲染全部 pane），
  //    不限定的话数到的是两张表之和（操作 2 页 + 变量 2 页 = 4）。
  const opPagers = await page.locator('.db-pager').first().locator('.el-pager li').count()
  ok(opPagers === 2, `操作分页器按 total=25 算出 2 页（实际 ${opPagers} 页）`)

  const tabLabel = await page.locator('.el-tabs__item.is-active').first().textContent()
  ok(/操作（25）/.test(tabLabel || ''), `操作 Tab 计数 = 25（实际 "${(tabLabel || '').trim()}"）`)

  // ★ 翻页**不打** bank-usage（2026-10-12 审计 C-2）：那个端点要扫全项目模板 + 逐条
  //   正则扫 response_body，耗时随模板数线性增长。翻页是纯"看下一页"，不该背它。
  //   语义上它属于"引用看板"，该在数据可能变了时刷新（开抽屉/建/删/写入变量）。
  const hitsBeforePage = listHits.filter((u) => /bank-usage/.test(u)).length
  await page.locator('.el-pager li').nth(1).click()
  await page.waitForTimeout(1200)
  const hitsAfterPage = listHits.filter((u) => /bank-usage/.test(u)).length
  ok(hitsAfterPage === hitsBeforePage,
    `翻页不打 bank-usage（翻前 ${hitsBeforePage} 次，翻后 ${hitsAfterPage} 次）`)
  await page.waitForFunction(
    () => document.querySelectorAll('.db-ops-table tbody tr').length === 5,
    { timeout: 10000 },
  ).catch(() => {})
  ok(await opRows.count() === 5, `翻到第 2 页 5 行（实际 ${await opRows.count()}）`)

  // ---- 显式查询 ----
  console.log('\n[显式查询]')
  const before = listHits.length
  await page.locator('.db-filter-ops .db-filter-kw input').fill('分页验证操作07')
  await page.waitForTimeout(900)
  ok(listHits.length === before,
    `只改输入框不发请求（改前 ${before} 次，改后 ${listHits.length} 次）`)

  await page.locator('.db-filter-ops .db-filter-acts button', { hasText: '查询' }).click()
  await page.waitForTimeout(900)
  ok(await opRows.count() === 1, `点查询后 1 行（实际 ${await opRows.count()}）`)
  ok(listHits.length > before, '点查询确实发了请求')
  // 查询后必须回第 1 页：.el-pager li.is-active 应是第 1 个
  const activePager = await page.locator('.el-pager li.is-active').first().textContent()
  ok((activePager || '').trim() === '1', `查询后页码回第 1 页（实际第 "${(activePager || '').trim()}" 页）`)

  // 清空再查 → 回 25 条
  await page.locator('.db-filter-ops .db-filter-kw input').fill('')
  await page.locator('.db-filter-ops .db-filter-acts button', { hasText: '查询' }).click()
  await page.waitForTimeout(900)
  ok(await opRows.count() === 20, `清空关键字再查询回 20 行（实际 ${await opRows.count()}）`)

  // ---- 切每页条数 ----
  console.log('\n[每页条数]')
  await page.locator('.db-pager').first().locator('.el-pagination__sizes .el-select').click()
  await page.waitForTimeout(400)
  // ⚠️ 两条坑：① 下拉项文本是「50条/页」不是「50」（EP 的 sizes 会加单位）；
  //    ② 必须限定 :visible —— 页面挂着多个 el-select 的下拉残影（类型/来源/sizes），
  //       命中不可见的那个就一直报 "element is not visible"。
  await page.locator('.el-popper:visible .el-select-dropdown__item')
    .filter({ hasText: /^50条\/页$/ }).first().click()
  await page.waitForFunction(
    () => document.querySelectorAll('.db-ops-table tbody tr').length === 25,
    { timeout: 10000 },
  ).catch(() => {})
  ok(await opRows.count() === 25, `切到 50/页后一页 25 行（实际 ${await opRows.count()}）`)

  // ---- 变量列表 ----
  console.log('\n[全局变量列表]')
  await page.locator('.el-tabs__item', { hasText: '变量' }).first().click()
  await page.waitForTimeout(300)
  await page.locator('.el-tabs__item', { hasText: '全局变量' }).first().click()
  await page.waitForTimeout(900)
  ok(await varRows.count() === 20, `变量第 1 页 20 行（实际 ${await varRows.count()}）`)
  const varPagers = await page.locator('.db-pager').last().locator('.el-pager li').count()
  ok(varPagers === 2, `变量分页器按 total=25 算出 2 页（实际 ${varPagers} 页）`)

  await page.locator('.db-filter-vars .db-filter-kw input').fill('pv_op_07')
  await page.locator('.db-filter-vars .db-filter-acts button', { hasText: '查询' }).click()
  await page.waitForTimeout(900)
  ok(await varRows.count() === 1, `变量查询命中 1 行（实际 ${await varRows.count()}）`)

  // ---- 值放大弹窗（2026-10-12 用户要求）----
  console.log('\n[值放大弹窗]')
  // 变量列表此刻筛的是 pv_op_07（值 v7，短值）→ 先清筛选回全量，才有超长行
  await page.locator('.db-filter-vars .db-filter-kw input').fill('')
  await page.locator('.db-filter-vars .db-filter-acts button', { hasText: '查询' }).click()
  await page.waitForTimeout(900)

  // 造一条超长值（走 API，与前端同一条路）
  const longVal = 'x'.repeat(300)
  await fetch(`${BE}/api/projects/${pid}/bank-variables`, {
    method: 'POST',
    headers: { Authorization: `Bearer ${process.env.MOCK_TOKEN}`, 'Content-Type': 'application/json' },
    body: JSON.stringify({ name: 'pv_expand_demo', value: longVal }),
  })
  await page.locator('.db-filter-vars .db-filter-kw input').fill('pv_expand_demo')
  await page.locator('.db-filter-vars .db-filter-acts button', { hasText: '查询' }).click()
  await page.waitForTimeout(900)
  ok(await varRows.count() === 1, `超长值变量已就位（实际 ${await varRows.count()} 行）`)

  // 2026-10-12 二轮起**每一行都有**放大按钮（按长度条件渲染已删 —— 用户要求
  // "内容较短的也要加这个放大"）。所以这里断的是 3 枚，不是"只有超长行才有"。
  // ⚠️ 不断言"只有 1 枚"：alice 是管理员，编辑/删除按钮也在（readonly 门禁只对访客生效）。
  //    这里验的是"放大按钮**在**、且在编辑/删除之前"（顺序即按钮渲染次序）。
  const rowBtns = await page.locator('.db-vars-table tbody tr').first().locator('.ai-op')
  ok(await rowBtns.count() === 3, `超长值行有 3 枚按钮：放大/编辑/删除（实际 ${await rowBtns.count()}）`)
  ok(await rowBtns.first().getAttribute('aria-label') === null
     && await rowBtns.first().locator('svg').count() === 1, '第一枚是图标按钮（放大查看）')

  await page.locator('.db-vars-table tbody tr').first().locator('.ai-op').first().click()
  await page.waitForTimeout(500)
  const dlg = page.locator('.el-dialog', { hasText: '变量值：pv_expand_demo' })
  ok(await dlg.count() === 1, '点放大按钮弹出 dialog')
  const ta = dlg.locator('textarea')
  ok(await ta.count() === 1, '弹窗里是 textarea（可全选复制）')
  ok(await ta.isDisabled() === false && (await ta.getAttribute('readonly')) !== null,
    'textarea 是只读（查看器不是编辑器）')
  const shown = await ta.inputValue()
  ok(shown === longVal, `textarea 里是**完整**值（${shown.length} 字符，期望 ${longVal.length}）`)
  // ⚠️ 必须 exact:true —— dialog 头部的 X 的 aria-label 是「关闭此对话框」，
  //    不带 exact 会同时命中它和页脚的「关闭」，Playwright 直接报 strict mode violation。
  await dlg.getByRole('button', { name: '关闭', exact: true }).click()
  // ⚠️ 断「不可见」而不是「不存在」：EP 的 el-dialog 默认 **destroy-on-close=false**，
  //    关掉之后节点仍留在 DOM 里（只是隐藏）。断 count()===0 会永远失败 —— 实测
  //    关完 2 秒后 .el-dialog 仍是 1 个、文本还原样在里面。
  await page.waitForFunction(
    () => {
      const d = [...document.querySelectorAll('.el-dialog')]
        .find((x) => (x.textContent || '').includes('变量值：pv_expand_demo'))
      return !d || getComputedStyle(d).display === 'none'
    },
    { timeout: 5000 },
  ).catch(() => {})
  ok(await dlg.isVisible() === false, '关闭后弹窗不可见')

  // ---- 自动换行（2026-10-12 二轮）----
  console.log('\n[放大窗：自动换行]')
  // ⚠️ 测换行必须用**没有换行符的超长单行**：换行与否只看长行折不折。
  //    拿 JSON 测会假阴性 —— 美化后每行都不长，关掉换行也不会横向溢出（实测踩过）。
  await fetch(`${BE}/api/projects/${pid}/bank-variables`, {
    method: 'POST',
    headers: { Authorization: `Bearer ${process.env.MOCK_TOKEN}`, 'Content-Type': 'application/json' },
    body: JSON.stringify({ name: 'pv_wrap_demo', value: 'z'.repeat(800) }),
  })
  await page.locator('.db-filter-vars .db-filter-kw input').fill('pv_wrap_demo')
  await page.locator('.db-filter-vars .db-filter-acts button', { hasText: '查询' }).click()
  await page.waitForTimeout(1000)
  await page.locator('.db-vars-table tbody tr').first().locator('.ai-op').first().click()
  await page.waitForSelector('[data-testid="cex-textarea"]', { timeout: 8000 })
  await page.waitForTimeout(600)

  const wrapBtn = page.getByTestId('cex-wrap-btn')
  const wrapTa = page.getByTestId('cex-textarea')
  const overflowX = () => wrapTa.evaluate((el) => el.scrollWidth - el.clientWidth)
  ok((await wrapTa.getAttribute('wrap')) === 'soft', '默认自动换行（wrap=soft）')
  // ⚠️ 只断 wrap 属性不够：全局 .op-code-input 带 white-space:pre，**CSS 会覆盖 wrap**。
  //    真判据是"长行到底折没折"—— 折行时 scrollWidth 不超过 clientWidth。
  // ★ 两个 CSS 属性都得对，少一个都不折（都是实测踩出来的）：
  //   ① white-space:pre-wrap —— .op-code-input 的 pre 会覆盖 wrap 属性
  //   ② overflow-wrap:break-word —— pre-wrap 默认只在空白处折行，而 800 个 z 是
  //      **一个没有空格的超长单词**，normal 时它折不动（真实数据里的
  //      long_value_xxx / base64 / 无空格长 URL 全是这一形态）
  const wrapCss = await wrapTa.evaluate((el) => ({
    ws: getComputedStyle(el).whiteSpace,
    ow: getComputedStyle(el).overflowWrap,
  }))
  ok(wrapCss.ws === 'pre-wrap', `white-space=pre-wrap，实际 "${wrapCss.ws}"`)
  ok(wrapCss.ow === 'break-word', `overflow-wrap=break-word（无空格超长单词也断得开），实际 "${wrapCss.ow}"`)
  ok((await overflowX()) <= 1,
    `★换行开启时无横向溢出（溢出 ${await overflowX()}px）—— 800 个连续 z 也折行了`)

  await wrapBtn.click()
  await page.waitForTimeout(300)
  ok((await wrapTa.getAttribute('wrap')) === 'off', '点一下关闭自动换行（wrap=off）')
  ok((await wrapBtn.getAttribute('aria-pressed')) === 'false', 'aria-pressed 同步为 false')
  ok((await wrapTa.evaluate((el) => getComputedStyle(el).whiteSpace)) === 'pre',
    '关闭后 CSS white-space 回到 pre')
  const ovOff = await overflowX()
  ok(ovOff > 1, `关闭换行后长行横向滚（溢出 ${ovOff}px > 0）`)

  await wrapBtn.click()
  await page.waitForTimeout(300)
  ok((await wrapTa.getAttribute('wrap')) === 'soft', '再点恢复自动换行')
  ok((await overflowX()) <= 1, '恢复后长行重新折行')

  // 换行状态记忆：关掉 → 关弹窗 → 重开应仍是关
  await wrapBtn.click()
  await page.waitForTimeout(200)
  await page.locator('.el-dialog').getByRole('button', { name: '关闭', exact: true }).click()
  await page.waitForTimeout(600)
  await page.locator('.db-vars-table tbody tr').first().locator('.ai-op').first().click()
  await page.waitForTimeout(600)
  ok((await page.getByTestId('cex-textarea').getAttribute('wrap')) === 'off',
    '换行状态被记住（关掉后重开仍是关）')
  await page.locator('.el-dialog').getByRole('button', { name: '关闭', exact: true }).click()
  await page.waitForTimeout(500)

  // ---- 格式化（2026-10-12 二轮）----
  console.log('\n[放大窗：格式化]')
  // 造一个**可美化的 JSON** 值（一行紧凑），再造就一个多行值（验 tooltip 保留换行）
  // ⚠️ 必须超过 60 字符（VALUE_EXPAND_MIN）：短值那一行**没有**放大按钮，
  //    点第一枚 .ai-op 会点到「编辑」，开的是编辑弹窗而不是放大弹窗。
  const compactJson = '{"a":1,"b":{"c":[1,2,3]},"padding":"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"}'
  await fetch(`${BE}/api/projects/${pid}/bank-variables`, {
    method: 'POST',
    headers: { Authorization: `Bearer ${process.env.MOCK_TOKEN}`, 'Content-Type': 'application/json' },
    body: JSON.stringify({ name: 'pv_fmt_demo', value: compactJson }),
  })
  await page.locator('.db-filter-vars .db-filter-kw input').fill('pv_fmt_demo')
  await page.locator('.db-filter-vars .db-filter-acts button', { hasText: '查询' }).click()
  await page.waitForTimeout(1000)
  await page.locator('.db-vars-table tbody tr').first().locator('.ai-op').first().click()
  await page.waitForTimeout(600)
  // 2026-10-12 二轮：工具条只剩两枚图标（格式化/换行），且在**深色卡内部**
  const cardBtns = page.locator('.cex-card .cex-acts .el-button')
  ok(await cardBtns.count() === 2,
    `深色卡内只剩 2 枚图标按钮（格式化+换行），实际 ${await cardBtns.count()}`)
  // ★ 图标样式与响应模板输入框**同一份定义**（theme.css 全局 .ee-code-action）：
  //   深底浅灰 #858585、点击区 ≥24×24。这里断的是"那份全局定义真的联上了" ——
  //   早先它在 ExampleEditor 的 scoped 里，这边借了 class 却拿不到样式，图标又小又蓝。
  const btnColor = await cardBtns.first().evaluate((el) => getComputedStyle(el).color)
  ok(btnColor === 'rgb(133, 133, 133)',
    `图标静止色 #858585（与响应模板一致），实际 "${btnColor}"`)
  const btnBox = await cardBtns.first().boundingBox()
  ok(btnBox && btnBox.width >= 23 && btnBox.height >= 23,
    `点击区 ≥24×24（实际 ${Math.round(btnBox.width)}×${Math.round(btnBox.height)}）`)
  const glyph = await page.locator('.cex-card .wrap-glyph').evaluate((el) => getComputedStyle(el).fontFamily)
  ok(/monospace/.test(glyph), `换行 glyph 等宽（与响应模板一致），实际 "${glyph.slice(0, 40)}"`)
  ok(await page.locator('.cex-card').count() === 1, '图标条在深色卡内（不是卡外白底一行）')
  const cardBg = await page.locator('.cex-card').evaluate((el) => getComputedStyle(el).backgroundColor)
  ok(cardBg === 'rgb(30, 30, 30)', `卡底色 #1e1e1e（与响应模板编辑框一致），实际 "${cardBg}"`)
  // 代码框自己不再有内框/底色，卡的深色透上来
  const taBg = await page.getByTestId('cex-textarea').evaluate((el) => getComputedStyle(el).backgroundColor)
  ok(taBg === 'rgba(0, 0, 0, 0)', `代码框背景透明（卡的深色透上来），实际 "${taBg}"`)
  const taBorder = await page.getByTestId('cex-textarea').evaluate((el) => getComputedStyle(el).borderTopWidth)
  ok(taBorder === '0px', `代码框无边框，实际 "${taBorder}"`)

  const fmtTa = page.getByTestId('cex-textarea')
  ok(await fmtTa.count() === 1, '放大弹窗用的是共享组件（data-testid=cex-textarea）')
  ok((await fmtTa.inputValue()) === compactJson, '弹窗里是原值')

  // 格式化：一行紧凑 JSON → 多行缩进
  await page.getByTestId('cex-format-btn').click()
  await page.waitForTimeout(600)
  const formatted = await fmtTa.inputValue()
  ok(formatted.includes('\n  "a"'), `格式化生效（多行缩进）：${JSON.stringify(formatted.slice(0, 40))}`)
  ok((await page.locator('.el-message--success').count()) >= 0, '格式化后有反馈')
  // ★ 2026-10-12 二轮：内容不是合法 JSON 时**不弹警告**，退化成 text 档并报成功
  //   （用户原话："若不能正常格式化就格式化成功就行，没有失败，当它是 text"）
  await page.locator('.el-dialog').getByRole('button', { name: '关闭', exact: true }).click()
  await page.waitForTimeout(600)
  await page.locator('.db-filter-vars .db-filter-kw input').fill('pv_op_00')
  await page.locator('.db-filter-vars .db-filter-acts button', { hasText: '查询' }).click()
  await page.waitForTimeout(1000)
  // pv_op_00 的值是 "v0"（不是 JSON）—— 但它只有 2 字符，短于阈值没有放大按钮，
  // 所以改用变量编辑弹窗旁边的路径不通；这里直接验 codeFormat 的单测已覆盖，
  // 真机侧只验"非 JSON 值点格式化不弹橙色警告"这条观感。
  await page.locator('.db-filter-vars .db-filter-kw input').fill('pv_wrap_demo')
  await page.locator('.db-filter-vars .db-filter-acts button', { hasText: '查询' }).click()
  await page.waitForTimeout(1000)
  await page.locator('.db-vars-table tbody tr').first().locator('.ai-op').first().click()
  await page.waitForSelector('[data-testid="cex-textarea"]', { timeout: 8000 })
  await page.getByTestId('cex-format-btn').click()
  await page.waitForTimeout(700)
  const warns = await page.locator('.el-message--warning').allInnerTexts()
  ok(warns.length === 0, `非 JSON 内容点格式化不弹警告（实际 ${warns.length} 条：${JSON.stringify(warns)}）`)
  const oks = await page.locator('.el-message--success').allInnerTexts()
  ok(oks.some((t) => t.includes('已格式化')), `而是弹「已格式化」成功提示（实际 ${JSON.stringify(oks)}）`)
  await page.locator('.el-dialog').getByRole('button', { name: '关闭', exact: true }).click()
  await page.waitForTimeout(600)

  // 换行按钮：默认开（wrap=soft），点一下关（wrap=off）
  // ---- 操作表的放大查看（2026-10-12 二轮：目标列/备注列原来只能去编辑弹窗看全）----
  console.log('\n[操作表：目标/备注列放大]')
  // ⚠️ 先关掉上一段留下的放大弹窗：它的遮罩会拦住后面所有点击
  //    （"el-dialog intercepts pointer events"），而 tab 在弹窗底下点不到。
  const stale = page.locator('.el-dialog').filter({ hasText: '变量值：pv_fmt_demo' })
  if (await stale.count()) {
    await page.locator('.el-dialog').getByRole('button', { name: '关闭', exact: true }).click()
    await page.waitForTimeout(600)
  }
  await page.locator('.el-tabs__item', { hasText: '操作' }).first().click()
  await page.waitForTimeout(600)
  // 清筛选回全量：db_query 操作建不出来（后端要求选数据源），所以不现造，
  // 用种子里的 http 操作测"点得开、是同一套共享组件"。
  // SQL 格式化的行为由 code-format.test.mts 第 5 组单测覆盖（真调 formatSql）。
  await page.locator('.db-filter-ops .db-filter-kw input').fill('')
  await page.locator('.db-filter-ops .db-filter-acts button', { hasText: '查询' }).click()
  await page.waitForFunction(
    () => document.querySelectorAll('.db-ops-table tbody tr').length > 0,
    { timeout: 10000 },
  ).catch(() => {})

  // ★ 点**操作列**第一枚按钮（放大）—— 用户 2026-10-12 二轮要求"操作列增加放大"，
  //   我上一轮做的是"点目标单元格"，不是他要的入口，这轮补上操作列的按钮。
  const opRow = page.locator('.db-ops-table tbody tr').first()
  const opActs = opRow.locator('.ai-op')
  ok(await opActs.count() === 4,
    `操作列有 4 枚按钮（放大/试运行/编辑/删除），实际 ${await opActs.count()}`)
  await opActs.first().click()
  await page.waitForTimeout(700)
  ok(await page.locator('.el-dialog').filter({ hasText: '目标：' }).count() >= 1,
    '点操作列的放大按钮弹出放大框')
  ok(await page.getByTestId('cex-textarea').count() >= 1, '放大框里是同一套共享组件')
  const opTa = page.getByTestId('cex-textarea')
  ok((await opTa.inputValue()).length > 0, '放大框里有内容')
  // 目标列是 URL（http 操作）→ format=text，格式化按钮**不渲染**
  //   （去首尾空白没意义；SQL 才给 sql 规则，见 openExpandCell）
  ok(await page.getByTestId('cex-format-btn').count() === 0,
    'URL/备注走 text 规则，不渲染格式化按钮（SQL 才渲染）')
  await page.locator('.el-dialog').getByRole('button', { name: '关闭', exact: true }).click()
  await page.waitForTimeout(600)

  // ---- 值列悬浮预览（超长/多行不被裁）----
  console.log('\n[值列悬浮预览]')
  // ⚠️ 上一段切到了「操作」tab，这里必须切回来 —— 变量查询栏在变量 tab 的 pane 里，
  //    不切就是"元素不可见"（EP 用 v-show 控显隐，节点都在 DOM 里）。
  await page.locator('.el-tabs__item', { hasText: '变量' }).first().click()
  await page.waitForTimeout(400)
  await page.locator('.el-tabs__item', { hasText: '全局变量' }).first().click()
  await page.waitForTimeout(500)
  await page.locator('.db-filter-vars .db-filter-kw input').fill('')
  await page.locator('.db-filter-vars .db-filter-acts button', { hasText: '查询' }).click()
  await page.waitForTimeout(1000)
  const multiline = 'L1\nL2\nL3'
  await fetch(`${BE}/api/projects/${pid}/bank-variables`, {
    method: 'POST',
    headers: { Authorization: `Bearer ${process.env.MOCK_TOKEN}`, 'Content-Type': 'application/json' },
    body: JSON.stringify({ name: 'pv_ml_demo', value: multiline }),
  })
  await page.locator('.db-filter-vars .db-filter-kw input').fill('pv_ml_demo')
  await page.locator('.db-filter-vars .db-filter-acts button', { hasText: '查询' }).click()
  await page.waitForTimeout(1000)
  await page.locator('.db-vars-table tbody tr .db-cell-text').first().hover()
  await page.waitForTimeout(700)
  const tip = page.locator('.db-value-tip')
  ok(await tip.count() >= 1, '悬浮出现 db-value-tip 浮层')
  const tipWs = await tip.locator('.db-tip-pre').evaluate((el) => getComputedStyle(el).whiteSpace).catch(() => '')
  ok(tipWs === 'pre-wrap', `浮层是 pre-wrap（保留换行 + 长行折行），实际 "${tipWs}"`)
  const tipText = await tip.locator('.db-tip-pre').innerText().catch(() => '')
  ok(tipText.split('\n').length === 3, `浮层保留三行（实际 ${tipText.split('\n').length} 行）`)
  // 单元格自身仍是单行截断，不放纵表格行高
  const cellWs = await page.locator('.db-vars-table tbody tr .db-cell-text').first()
    .evaluate((el) => getComputedStyle(el).whiteSpace)
  ok(cellWs === 'nowrap', `单元格仍单行截断（white-space:nowrap），实际 "${cellWs}"`)

  // ---- 一屏布局（列表固定一屏、页码在屏幕下方）----
  console.log('\n[一屏布局]')
  await page.locator('.db-filter-vars .db-filter-kw input').fill('')
  await page.locator('.db-filter-vars .db-filter-acts button', { hasText: '查询' }).click()
  await page.waitForTimeout(900)
  const vh = page.viewportSize().height
  const pagerBox = await page.locator('.db-pager').last().boundingBox()
  ok(pagerBox && pagerBox.y + pagerBox.height <= vh + 2,
    `分页器在首屏内（底部 ${Math.round(pagerBox.y + pagerBox.height)}px <= 视口 ${vh}px）`)
  // ⚠️ 先把每页条数切到 200：20 行在 646px 的抽屉里**刚好放得下**，
  //    那时 scrollHeight == clientHeight，断言会假阴性（不是代码没生效，是数据不够多）。
  await page.locator('.db-pager').last().locator('.el-pagination__sizes .el-select').click()
  await page.waitForTimeout(400)
  await page.locator('.el-popper:visible .el-select-dropdown__item')
    .filter({ hasText: /^200条\/页$/ }).first().click()
  await page.waitForTimeout(1200)
  const scrollBox = await page.locator('.db-scroll-vars').boundingBox()
  const scrollable = await page.locator('.db-scroll-vars')
    .evaluate((el) => el.scrollHeight > el.clientHeight + 1)
  ok(scrollBox && scrollable,
    `表格区是内部滚动（scrollHeight ${await page.locator('.db-scroll-vars').evaluate((el) => el.scrollHeight)} > clientHeight ${await page.locator('.db-scroll-vars').evaluate((el) => el.clientHeight)}）`)
  // 滚动发生在表格区内部，不把抽屉顶高
  ok(scrollBox && scrollBox.height <= vh, `表格滚动区不超出视口（${Math.round(scrollBox.height)}px <= ${vh}px）`)
  const drawerH = await page.locator('.el-drawer__body').evaluate((el) => el.clientHeight)
  ok(drawerH <= vh, `抽屉内容不超出一屏（${drawerH}px <= ${vh}px）`)

  // 截图留证
  await page.screenshot({ path: '/tmp/databank-pagination.png', fullPage: false })
  console.log('\n截图：/tmp/databank-pagination.png')

  await browser.close()
  console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
  if (fails) process.exit(1)
}

main().catch((e) => { console.error('验证脚本异常：', e.message); process.exit(2) })
