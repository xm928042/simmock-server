/**
 * 方法 / 匹配 chip 配色单一真源守卫（2026-10-28，页面审核第 4 项）
 *
 * 背景：白字压 Element Plus 默认饱和色只有 2.2~3.1:1（#67c23a 2.24 / #409eff 2.78 /
 * #e6a23c 2.19 / #f56c6c 2.90 / #909399 3.08）。同一个缺陷在四处被手抄过：
 *   - DirectoryTree.vue  .method-tag + .match-chip
 *   - LogListView.vue    .m-tag
 *   - LogDetailDrawer.vue .m-tag
 * 所以配色收敛到 theme.css 的 --mp-chip-* token，本文件钉住三件事：
 *   ① token 存在，且**逐个**算出对 #fff 的对比度 ≥ 4.5:1（不是只断言"变量被引用"）；
 *   ② 四个 .vue 里不再出现手写的旧色值（防下一个人再抄一份）；
 *   ③ 功能性文字不再用 10px（检测器 undersized-ui-text 报的那一档）。
 *
 * ⚠️ 本文件算的是 WCAG 相对亮度，不是"看起来够深" —— 手写色值重抄一遍必须真的红。
 */
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

let pass = 0
let fails = 0
function eq(actual: unknown, expected: unknown, label: string) {
  if (actual === expected) { pass++; console.log(`✓ ${label}`) }
  else { console.error(`✗ ${label}`); console.error(`  期望 "${expected}"，实得 "${actual}"`); fails++ }
}
function yes(cond: boolean, label: string) {
  if (cond) { pass++; console.log(`✓ ${label}`) }
  else { console.error(`✗ ${label}`); fails++ }
}

const read = (rel: string): string =>
  readFileSync(new URL(`../${rel}`, import.meta.url), 'utf8')
const stripCssComments = (s: string): string => s.replace(/\/\*[\s\S]*?\*\//g, '')
const styleOf = (vue: string): string => {
  const out: string[] = []
  for (const m of vue.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)) out.push(m[1])
  return out.join('\n')
}

/* ---------- WCAG 对比度 ---------- */
function luminance(hex: string): number {
  const h = hex.replace('#', '')
  const channels = [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16) / 255)
  const lin = channels.map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4))
  return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]
}
function contrast(a: string, b: string): number {
  const la = luminance(a)
  const lb = luminance(b)
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05)
}

const theme = stripCssComments(read('src/styles/theme.css'))

/* token 名 → 用途（只列本组要守的） */
const CHIP_TOKENS: Array<[string, string]> = [
  ['--mp-chip-get', 'GET 方法标'],
  ['--mp-chip-post', 'POST 方法标'],
  ['--mp-chip-put', 'PUT 方法标'],
  ['--mp-chip-delete', 'DELETE 方法标'],
  ['--mp-chip-patch', 'PATCH 方法标'],
  ['--mp-chip-head', 'HEAD/OPTIONS 方法标'],
  ['--mp-chip-exact', '匹配 chip 精确'],
  ['--mp-chip-template', '匹配 chip 路径参数'],
  ['--mp-chip-contains', '匹配 chip 包含'],
  ['--mp-chip-regex', '匹配 chip 正则'],
  ['--mp-chip-proto-http', '协议徽标 HTTP'],
  ['--mp-chip-proto-graphql', '协议徽标 GraphQL'],
  ['--mp-chip-proto-sse', '协议徽标 SSE'],
  ['--mp-chip-proto-ws', '协议徽标 WebSocket'],
  ['--mp-chip-proto-grpc', '协议徽标 gRPC'],
  ['--mp-on-soft-info', '浅蓝底上的 ID 标（#ecf5ff）'],
]
/* 捕获整条 `--name: value;`（含前导 --，查表键名要对得上）。
 * ⚠️ 只匹配「定义」（名字后紧跟冒号），不匹配 `var(--name)` 里的引用 ——
 *    否则 --el-text-color-placeholder 那行会被误记成第二次定义（本轮踩过）。 */
const TOKEN_VALUE_RE = /(--[\w-]+)\s*:\s*([^;]+);/

console.log('\n== 1) token 存在，且白字对比度 ≥ 4.5:1 ==')
{
  const values = new Map<string, string>()
  for (const m of theme.matchAll(new RegExp(TOKEN_VALUE_RE, 'g'))) values.set(m[1], m[2].trim())

  for (const [token, what] of CHIP_TOKENS) {
    const raw = values.get(token)
    yes(!!raw, `${token} 在 theme.css 里定义了（${what}）`)
    if (!raw) continue
    const bg = raw.trim()
    const ratio = contrast(bg, '#ffffff')
    yes(ratio >= 4.5,
       `${token} = ${bg} 配白字 ${ratio.toFixed(2)}:1（≥4.5:1，原 EP 色只有 2.2~3.1:1）`)
  }

  /* --mp-on-soft-info 是浅底上的**文字**色，参照底是 #ecf5ff 不是 #fff */
  const onSoft = values.get('--mp-on-soft-info')?.trim()
  if (onSoft) {
    const r = contrast(onSoft, '#ecf5ff')
    yes(r >= 4.5, `--mp-on-soft-info = ${onSoft} 配 #ecf5ff ${r.toFixed(2)}:1（≥4.5:1，原 #409eff 只有 2.53:1）`)
  }
}

console.log('\n== 2) 四个 .vue 都不再手写旧色值（单一真源）==')
{
  /* 旧的 EP 默认色 + 被替掉的 #606266。⚠️ 只查 **chip 背景声明**：
     这些十六进制色在这些文件里还有合法用途（.hl 高亮、.log-asset-changed、
     .lg-stub-id 等文字色），整段 <style> 一刀切会误伤（本轮第一版就这么写错，
     自己把自己扫红了）。所以要逐条 chip 规则查，而不是全文 grep。 */
  const BANNED = ['#67c23a', '#409eff', '#e6a23c', '#f56c6c', '#909399', '#606266',
                 /* #c0c4cc：EP 旧文字色，白底 1.75:1。LogListView 的 .lg-stub-empty
                    占位破折号曾用它，2026-10-28 换成 --mp-color-text-secondary（4.76:1）。
                    纳入 BANNED 是为了让"换回去"立刻红 —— 上一版我改了代码却没加守卫，
                    变异验证时 T4 全绿才发现（改没守的东西等于没改）。 */
                 '#c0c4cc']
  const CHIP_RULES: Array<[string, string[]]> = [
    ['src/components/workbench/DirectoryTree.vue',
     ['.method-get', '.method-post', '.method-put', '.method-delete', '.method-patch',
      '.method-head', '.method-options', '.match-exact', '.match-template', '.match-contains', '.match-regex']],
    ['src/views/LogListView.vue',
     ['.m-get', '.m-post', '.m-put', '.m-delete', '.m-patch', '.m-head', '.m-options',
      '.lg-stub-empty']],
    ['src/components/workbench/LogDetailDrawer.vue',
     ['.m-get', '.m-post', '.m-put', '.m-delete', '.m-patch', '.m-head', '.m-options']],
  ]
  for (const [f, sels] of CHIP_RULES) {
    const css = stripCssComments(styleOf(read(f)))
    let allToken = true
    /* .lg-stub-empty 是**文字**色占位（不是 chip 背景），走 --mp-color-text-secondary。
       不能拿 --mp-chip-* 去要求它 —— 那是另一个 token 族，混在一个判据里会误伤。
       2026-10-28 实测踩到：把它加进 CHIP_RULES 后 allToken 立刻假红。 */
    const TEXT_ONLY = new Set(['.lg-stub-empty'])
    for (const sel of sels) {
      /* ⚠️ 转义必须写成 \\{ / \\s（模板字符串里两层转义）。写成单层反斜杠时
         经 Python/编辑器中转会退化成字面量，正则匹配不到 → body 取到 '' →
         「没有手写色值」恒真。那是假绿，本轮第一版就这么绿过。
         所以 body 取不到时**必须显式红**，不能默认放行。 */
      const m = new RegExp(`\\.${sel.slice(1)}(?=[\\s,{])[^{}]*\\{([^{}]*)\\}`).exec(css)
      const body = m?.[1]
      yes(body !== undefined, `${f} 里解析得出 ${sel} 规则（解析不到就是假绿，必须红）`)
      const hits = BANNED.filter((c) => (body ?? '').includes(c))
      eq(hits.join(','), '', `${f} ${sel} 的背景不再手写旧色值`)
      if (TEXT_ONLY.has(sel)) {
        if (!(body ?? '').includes('var(--mp-color-text-')) allToken = false
      } else if (!(body ?? '').includes('var(--mp-chip-')) allToken = false
    }
    yes(allToken, `${f} 全部 chip 背景都引用 --mp-chip-* 真源（文字色占位走 --mp-color-text-*）`)
  }

  /* .node-id 是浅底文字，走另一个 token */
  const dt = stripCssComments(styleOf(read('src/components/workbench/DirectoryTree.vue')))
  yes((/\.node-id\s*\{([^}]*)\}/.exec(dt)?.[1] ?? '').includes('var(--mp-on-soft-info)'),
     'DirectoryTree .node-id 用 --mp-on-soft-info（不再手写 #409eff）')
}

console.log('\n== 3) 功能性 chip 文字 ≥ 11px（10px 是 undersized-ui-text 那档）==')
{
  for (const [f, cls] of [
    ['src/components/workbench/DirectoryTree.vue', '.method-tag'],
    ['src/components/workbench/DirectoryTree.vue', '.match-chip'],
    ['src/views/LogListView.vue', '.m-tag'],
    ['src/components/workbench/LogDetailDrawer.vue', '.m-tag'],
  ] as Array<[string, string]>) {
    const css = stripCssComments(styleOf(read(f)))
    const m = new RegExp(`\\${cls}\\s*\\{([^}]*)\\}`).exec(css)
    yes(!!m, `${f} 里找得到 ${cls} 规则`)
    const fs = /font-size\s*:\s*([\d.]+)px/.exec(m?.[1] ?? '')
    eq(fs?.[1], '11', `${f} ${cls} 的 font-size 是 11px（原 10px）`)
  }
  /* .node-id 是同文件的同类小字，一并钉住 */
  const dt = stripCssComments(styleOf(read('src/components/workbench/DirectoryTree.vue')))
  const nid = /\.node-id\s*\{([^}]*)\}/.exec(dt)
  eq(/font-size\s*:\s*([\d.]+)px/.exec(nid?.[1] ?? '')?.[1], '11', 'DirectoryTree .node-id 的 font-size 是 11px（原 10px）')
  yes((nid?.[1] ?? '').includes('var(--mp-on-soft-info)'), 'DirectoryTree .node-id 用 --mp-on-soft-info（不再手写 #409eff）')
}

console.log('\n== 4) placeholder token 不被当正文色用 ==')
{
  /* --mp-color-text-placeholder 只允许出现在 token 定义 + 喂给 --el-text-color-placeholder。
     当正文/辅助文字色用它在白底上只有 2.56:1 —— 那档是给 input placeholder 的。 */
  const FILES = [
    'src/components/AppShell.vue',
    'src/views/ProjectSettingsView.vue',
    'src/views/ProjectVarsView.vue',
    'src/views/SystemSettingsView.vue',
    'src/views/UserManagementView.vue',
    'src/views/AssetLibraryView.vue',
  ]
  for (const f of FILES) {
    const src = read(f)
    eq(src.includes('var(--mp-color-text-placeholder'), false, `${f} 不再把 placeholder token 当正文色`)
  }
  /* theme.css 自身只准在 :root 定义 + 映射给 EP 那两处出现 */
  const defs = (theme.match(/--mp-color-text-placeholder\s*:/g) ?? []).length
  eq(defs, 1, 'theme.css 里只**定义**一次 --mp-color-text-placeholder（引用不算定义）')
  yes(theme.includes('--el-text-color-placeholder: var(--mp-color-text-placeholder)'),
     '它仍映射给 Element Plus 的 placeholder（真占位符继续用它）')
}

console.log('\n== 5) 搜索结果显示所属项目名走 project_names，不靠 projects ==')
{
  /* P0 #1：接口/模板/日志命中时，`projects` 数组是空的（它只含名字本身命中的项目），
     所以前端必须读后端随结果返回的 `project_names`。只查 projects 会退回裸 id，
     用户仍然不知道这条接口属于哪个项目（实测踩过：拼出 "· /path" 的残行）。 */
  const gs = read('src/components/GlobalSearch.vue')
  const api = read('src/api/search.ts')
  yes(/project_names/.test(api), 'search.ts 的 GlobalSearchResult 声明了 project_names')
  yes(/project_names\?\.[^)]*/.test(gs), 'GlobalSearch 读 project_names（不是只查 projects）')
  yes(/#\$\{(?:shortId\()?id/.test(gs) || /`#\$\{(?:shortId\()?id/.test(gs), 'projName 仍有 #id 兜底（project_names 缺失时不显示空串）')
  /* 接口行必须走 apiSub()：project_id 为 null 时直接拼「项目名 · path」会留下前导孤点。
     ⚠️ 判据写成「模板里出现 apiSub(a)」，**不要**写成否定式正则去匹配那串拼接原文 ——
     第一版那么写，变异验证时把模板改回直接拼，断言依然全绿（正则里的 `·`
     转义后匹配不上）。否定式判据在目标消失时会永真，踩过两次了。 */
  yes(/class="gs-sub">\{\{ apiSub\(a\) \}\}/.test(gs),
     '接口行调用 apiSub(a)（project_id 为空时只显示 path，不留前导孤点）')
  yes(/const apiSub = \(a: \{ project_id: string \| null; path: string \}\): string/.test(gs),
     'apiSub() 的签名显式接受 project_id 可为 null')
  /* 下面四条钉 projName 回退链的**形状**。都是 2026-10-28 用 7 条边界数据实测过的
     （/tmp/probe-projname.mjs），每一条对应一个具体的坏渲染：
       · `id == null` 必须双等号 —— 同时挡 null 与 undefined。改 `===` 会让
         undefined 漏过去，模板行渲染出 "undefined · /path"。
       · `??` 不能改成 `||` —— 后端明确给了空项目名时（`{"11": ""}`），
         `||` 会把它升级成 `#11`，等于否认后端的事实。`??` 只对 null/undefined 回退。
       · project_names 必须排在 projects.find 之前 —— 顺序反了会让新字段被旧数据覆盖。
       · apiSub 必须是三元，不能是模板拼接 —— 拼接正是 P0 #1 第一版的 bug。 */
  yes(/if \(id == null\) return ''/.test(gs),
     'projName 用 `id == null` 挡 null 与 undefined（改成 === 会漏 undefined）')
  yes(/project_names\?\.\[String\(id\)\] \?\? /.test(gs),
     '回退链用 ?? 不用 ||（空项目名不应被升级成 #id）')
  /* ⚠️ 顺序判据必须切到函数体内再比：第一版用 `gs.indexOf('project_names')`，
     命中的是 projName 上方注释里的 'project_names'（比代码更靠前），
     于是把回退链整个调换顺序，断言依然全绿 —— 假绿。锚点必须落在目标那一处。 */
  const bodyStart = gs.indexOf('const projName =')
  const body = bodyStart >= 0 ? gs.slice(bodyStart, bodyStart + 600) : gs
  yes(body.indexOf('project_names') < body.indexOf('projects.find'),
     'project_names 优先于 projects.find（新字段排在旧数据前面）')
  yes(/return p \? `\$\{p\} · \$\{a\.path\}` : a\.path/.test(gs),
     'apiSub 用三元：无项目名时只显示 path，不留下前导孤点')
  /* 模板行与日志行必须与 apiSub **同构**（判项目名是否非空，不是判 project_id）。
     原先是 `e.project_id ? projName(...) : '模板 #'+id` 和
     `l.project_id ? projName(...)+' · ' : ''` —— 判的是 project_id。
     project_id 非空但项目名为空串时（DB nullable=False，但历史数据/手工 SQL
     可能写入空串；代码路径上所有写入点都有 `or code` 兜底，当前不可达），
     实测会拼出前导孤点 " · /o · 200"。 */
  /* 2026-10-30：兜底文案改走 i18n 键 `shell.search.templateFallback`，
     中文渲染与原先逐字一致（`模板 #7`）。字面量被替换成 `t(...)` 调用，
     正则随之更新 —— **仍钉整行形状**，不放宽成「只要出现 projName」：
     放宽后把判据改回 project_id 三元也照样命中（否定式/宽松判据的永真陷阱）。 */
  yes(/\{\{ projName\(e\.project_id\) \|\| t\('shell\.search\.templateFallback', \{ id: shortId\(e\.id\) \}\) \}\}/.test(gs),
     '模板行判的是项目名（projName(...) || 兜底），不是 project_id')
  yes(/\{\{ apiLogSub\(l\) \}\}/.test(gs), '日志行走 apiLogSub()（与 apiSub 同构）')
  yes(/const apiLogSub = \(l: \{ project_id: string \| null; path: string; status: number \}\): string/.test(gs),
     'apiLogSub() 签名显式接受 project_id 可为 null')
  yes(/return `\$\{p \? p \+ ' · ' : ''\}\$\{l\.path\} · \$\{l\.status\}`/.test(gs),
     'apiLogSub 用三元：无项目名时不留下前导孤点')
}

/* ========= 6) el-tag 语义色文字：浅底上必须达标 ========= */
{
  /* EP 的 `.el-tag.el-tag--success{--el-tag-text-color:var(--el-color-success)}`
     让 tag 文字吃出厂语义色，浅底上只有 2.0~2.2:1。这是同一类缺陷的第三次出现
     （前两次：el-alert、ElMessage），本站 79 个 el-tag 全中。
     修法：定向覆盖 --el-tag-text-color，**不碰** --el-color-success/warning/info
     （那三个被 62–67 个 EP 组件引用，改了会溢出到按钮/表单/进度条）。 */
  const MAP: Array<[string, string, string]> = [
    ['success', '--mp-chip-get', '#f0f9eb'],
    ['warning', '--mp-chip-template', '#fdf6ec'],
    ['info', '--mp-on-soft-info', '#ecf5ff'],
  ]
  for (const [type, token, lightBg] of MAP) {
    /* ① 规则必须存在，且吃的是既有 token（不引入新色） */
    const re = new RegExp(`\\.el-tag\\.el-tag--${type}\\s*\\{([^}]*)\\}`)
    const body = re.exec(theme)?.[1] ?? ''
    yes(body !== '', `theme.css 里有 .el-tag--${type} 的 --el-tag-text-color 覆盖（切不出=假绿，必须红）`)
    yes(body.includes(`var(${token})`), `.el-tag--${type} 用 ${token}（复用站内既有达标 token）`)

    /* ② 该 token 在浅底与白底（plain 变体的底）上都必须 ≥4.5:1 */
    const m = new RegExp(`${token}\\s*:\\s*([^;]+);`).exec(theme)
    const hex = m?.[1]?.trim() ?? ''
    yes(hex !== '', `取得到 ${token} 的值（下面两条才有意义）`)
    if (hex) {
      const onLight = contrast(hex, lightBg)
      const onWhite = contrast(hex, '#ffffff')
      yes(onLight >= 4.5, `${token}=${hex} 配 light 底 ${lightBg} = ${onLight.toFixed(2)}:1（≥4.5:1，原出厂色 2.0~2.2:1）`)
      yes(onWhite >= 4.5, `${token}=${hex} 配 plain 白底 = ${onWhite.toFixed(2)}:1（≥4.5:1，effect=plain 的 8 处）`)
    }
  }

  /* ③ 反向：不许改全局 --el-color-success/warning/info 来"修" tag */
  for (const v of ['success', 'warning', 'info']) {
    yes(!new RegExp(`--el-color-${v}\\s*:`).test(theme.replace(/\/\*[\s\S]*?\*\//g, '')),
       `没有定义 --el-color-${v}（不靠改全局变量修 tag，那会溢出到 62–67 个组件）`)
  }

  /* ④ danger 不必在这里修：它已随 --el-color-danger 达标。这条钉住那个事实，
     否则将来有人"顺手"给 danger 也加一条覆盖，两处就会漂移。 */
  yes(/--el-color-danger\s*:\s*#dc2626/.test(theme),
     'danger tag 仍靠 --el-color-danger 达标（4.67:1），不在此重复覆盖')
}

/* ========= 7) .lg-stub-empty 的占位破折号：白底上必须看得见 ========= */
{
  /* 2026-10-28 audit 发现：LogListView 的「无模板名」占位符用 #c0c4cc，
     白底 1.75:1 —— 低到连"这里有个占位符"都看不出来。
     已换成 --mp-color-text-secondary（4.76:1）。

     ⚠️ 第 6 组的 BANNED 只挡"手写旧色值"，挡不住"换成另一个**不达标的 token**"：
     实测把 --mp-color-text-placeholder（#94a3b8，白底 2.56:1）换上去，
     129 条断言全绿。所以这里必须**按值算对比度**，不能只查 token 名。
     这正是"断言跟着实现烂掉"：换了个 token 名，语义上还是那个不合格的颜色。 */
  const llv = stripCssComments(styleOf(read('src/views/LogListView.vue')))
  const m = /\.lg-stub-empty\s*\{([^}]*)\}/.exec(llv)
  yes(!!m, 'LogListView 里有 .lg-stub-empty 规则（切不出=假绿，必须红）')
  const body = m?.[1] ?? ''
  const token = /var\((--[\w-]+)\)/.exec(body)?.[1] ?? ''
  yes(token !== '', `.lg-stub-empty 用 token 而不是手写色值（实得 "${token || '手写色'}")`)

  if (token) {
    const hex = new RegExp(`${token}\\s*:\\s*([^;]+);`).exec(theme)?.[1]?.trim() ?? ''
    yes(hex !== '', `取得到 ${token} 的值（下面那条才有意义）`)
    if (hex) {
      const r = contrast(hex, '#ffffff')
      yes(r >= 4.5,
         `${token}=${hex} 配白底 ${r.toFixed(2)}:1（≥4.5:1；占位符也要看得见，#94a3b8 那档 2.56:1 不行）`)
    }
  }
}

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails > 0) { console.log('有断言失败'); process.exit(1) }
console.log('全部通过')
