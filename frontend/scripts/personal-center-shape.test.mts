/**
 * 个人中心（项目 C）形状守卫。
 *
 * 仓库没有 SFC 编译链，.vue 在 node 里 import 不了；能钉住的是「接线与文案」：
 * 路由、菜单、三个 Tab、头像走 Blob（不能直接喂 <img>）、主题点击即生效、
 * 改密收在个人资料弹窗、两语键集合一致。运行时验收另见 Task 6 的浏览器清单。
 */
import { existsSync, readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

import ts from 'typescript'
import { parse as parseSfc } from '@vue/compiler-sfc'
import {
  contentRogueRules, declsOf as declsMapOf, directiveProblems, hasActiveTabResetWatch,
  lastCompound, propProblems, rogueHeightRules, rulesOf, stripCssComments,
  topRuleBody, topRuleCount,
} from './_view-guard-lib.mts'

import {
  EMAIL_MAX_LEN,
  DISPLAY_NAME_MAX_LEN,
  displayNameError,
  emailError,
} from '../src/utils/profileRules.ts'

const root = fileURLToPath(new URL('..', import.meta.url))
let pass = 0
let fails = 0
function yes(cond: boolean, label: string) {
  if (cond) { pass++; console.log(`✓ ${label}`) }
  else { console.error(`✗ ${label}`); fails++ }
}
function eq(actual: unknown, expected: unknown, label: string) {
  const a = JSON.stringify(actual), e = JSON.stringify(expected)
  if (a === e) { pass++; console.log(`✓ ${label}`) }
  else { console.error(`✗ ${label}\n    实际 ${a}\n    期望 ${e}`); fails++ }
}
function readOr(rel: string): string {
  const p = `${root}${rel}`
  if (!existsSync(p)) { yes(false, `${rel} 不存在`); return '' }
  return readFileSync(p, 'utf8')
}
function codeOnly(src: string): string {
  const noHtml = src.replace(/<!--[\s\S]*?-->/g, '')
  const noLine = noHtml.split('\n').map((l) => (/^[ \t]*\/\//.test(l) ? '' : l)).join('\n')
  return noLine.replace(/\/\*[\s\S]*?\*\//g, '')
}
/* 只取 SFC 的 <style scoped> 段：模板里的同名文字不能冒充 CSS 规则。 */
function scopedStyleOf(src: string): string {
  const start = src.indexOf('<style scoped>')
  const end = src.indexOf('</style>', start)
  return start >= 0 && end > start ? src.slice(start + '<style scoped>'.length, end) : ''
}
/* 扁平 CSS 取某选择器（行首锚定）的声明体；找不到返回 ''。
   这些守卫只服务于本文件的 scoped 样式，不处理嵌套/字符串。 */
function declsOf(css: string, selector: string): string {
  const esc = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const m = css.match(new RegExp(`(?:^|\\n)[ \\t]*${esc}[ \\t]*\\{([^}]*)\\}`))
  return m ? m[1] : ''
}

/* ---------- 2026-11-16 审计 P1：不再对原始源码做接线断言 ----------
   P1-2：`// watch(...)`、HTML 注释里的 `<section ref="rootRef">`、模板注释里
   的假 `<style scoped>` 都能让旧正则/切片全绿。改用 @vue/compiler-sfc 的模板
   AST 与 TypeScript AST：注释是 trivia，不产生节点。
   P1-1：`declsOf` 只认第一条精确选择器，后置同名规则/更高特异度规则/媒体查询
   仍能改掉 max-height。这里按 class token 扫全量规则。 */
const parseErrors: string[] = []
function parseView(src: string, label: string): any {
  try {
    const { descriptor, errors } = parseSfc(src, { filename: label })
    for (const e of errors) parseErrors.push(`${label}: ${(e as any)?.message ?? String(e)}`)
    return descriptor
  } catch (e) {
    parseErrors.push(`${label}: ${String(e)}`)
    return null
  }
}
function scopedCssOf(src: string, label: string): string {
  const d = parseView(src, label)
  if (!d) return ''
  return stripCssComments(d.styles.filter((s: any) => s.scoped).map((s: any) => s.content).join('\n'))
}
function scriptSetupOf(src: string, label: string): string {
  const d = parseView(src, label)
  return d?.scriptSetup?.content ?? ''
}
/** scoped + 非 scoped 全部样式：非 scoped 段同样能覆盖根节点，不能只扫 scoped。 */
function allCssOf(src: string, label: string): string {
  const d = parseView(src, label)
  if (!d) return ''
  return stripCssComments(d.styles.map((s: any) => s.content).join('\n'))
}
function templateAstOf(src: string, label: string): any {
  return parseView(src, label)?.template?.ast ?? null
}
function walkElements(node: any, cb: (el: any) => void): void {
  if (!node || typeof node !== 'object') return
  if (node.type === 1) cb(node)
  for (const c of node.children ?? []) walkElements(c, cb)
}
function staticProp(el: any, name: string): string | null {
  for (const p of el.props ?? []) if (p.type === 6 && p.name === name) return p.value?.content ?? ''
  return null
}
function bindingExp(el: any, arg: string): string | null {
  for (const p of el.props ?? []) {
    if (p.type === 7 && p.name === 'bind' && p.arg?.content === arg) return p.exp?.content ?? ''
  }
  return null
}
function elementsWithClassToken(ast: any, token: string): any[] {
  const out: any[] = []
  walkElements(ast, (el) => {
    const cls = staticProp(el, 'class') ?? ''
    if (cls.split(/\s+/).includes(token)) out.push(el)
  })
  return out
}
/** 根节点 :class 只允许 `{ 'is-ai-tab': activeTab === 'ai' }` 这一种形态。
    正则只认子串，`{ 'is-ai-tab': ..., 'pc-tall': true }` 能藏根高度规则。 */
function rootClassCheck(exp: string, label: string): boolean {
  const sf = ts.createSourceFile(label, `const __c = (${exp})`, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)
  const stmt = sf.statements[0]
  const decl = stmt && ts.isVariableStatement(stmt) ? stmt.declarationList.declarations[0] : undefined
  let init: ts.Expression | undefined = decl?.initializer
  while (init && ts.isParenthesizedExpression(init)) init = init.expression
  if (!init || !ts.isObjectLiteralExpression(init) || init.properties.length !== 1) return false
  const p = init.properties[0]
  if (!ts.isPropertyAssignment(p)) return false
  const key = ts.isIdentifier(p.name) || ts.isStringLiteral(p.name) ? p.name.text : null
  if (key !== 'is-ai-tab') return false
  const v = p.initializer
  return ts.isBinaryExpression(v) &&
    v.operatorToken.kind === ts.SyntaxKind.EqualsEqualsEqualsToken &&
    ts.isIdentifier(v.left) && v.left.text === 'activeTab' &&
    ts.isStringLiteral(v.right) && v.right.text === 'ai'
}
function callName(n: ts.CallExpression): string {
  const e = n.expression
  if (ts.isIdentifier(e)) return e.text
  if (ts.isPropertyAccessExpression(e)) return e.name.text
  return ''
}
function allRules(css: string): { sels: string[]; body: string }[] {
  const out: { sels: string[]; body: string }[] = []
  const re = /([^{}]+)\{([^{}]*)\}/g
  let m: RegExpExecArray | null
  while ((m = re.exec(css))) {
    out.push({ sels: m[1].split(',').map((s) => s.trim()).filter(Boolean), body: m[2] })
  }
  return out
}
function ruleCountOf(css: string, selector: string): number {
  return allRules(css).filter((r) => r.sels.includes(selector)).length
}
function bodyHasProp(body: string, prop: string): boolean {
  return new RegExp(`(?:^|[;\\s])${prop.replace(/-/g, '\\-')}\\s*:`, 'i').test(body)
}

/* ============ 1) 资料校验规则（与后端同一口径的行为测试） ============ */
console.log('\n== 1) profileRules ==')
{
  yes(DISPLAY_NAME_MAX_LEN === 100, '昵称上限 100（与 DB String(100) 一致）')
  yes(EMAIL_MAX_LEN === 255, '邮箱上限 255')
  yes(displayNameError('') === 'empty', '空昵称 → empty')
  yes(displayNameError('   ') === 'empty', '全空白昵称 → empty')
  yes(displayNameError(' 张三 ') === null, '普通昵称合法（调用方负责 trim）')
  yes(displayNameError('x'.repeat(101)) === 'tooLong', '101 字符 → tooLong')
  yes(emailError('') === null, '空邮箱合法（= 清空）')
  yes(emailError('zhou@example.com') === null, '正常邮箱合法')
  for (const bad of ['a@', 'no-at', 'a b@c.d', 'a@@b.c', 'a@b', 'x'.repeat(251) + '@a.bc']) {
    yes(emailError(bad) === 'invalid', `非法邮箱被拒：${bad.slice(0, 20)}…`)
  }
}

/* ============ 2) 路由 ============ */
console.log('\n== 2) 路由 ==')
{
  const router = readOr('src/router.ts')
  yes(/path:\s*'\/preferences'/.test(router), '注册 /preferences')
  yes(/name:\s*'preferences'/.test(router), '路由名 preferences')
  yes(/component:\s*\(\)\s*=>\s*import\('@\/views\/PersonalCenterView\.vue'\)/.test(router),
    '懒加载 PersonalCenterView')
  const block = router.slice(router.indexOf("path: '/preferences'"), router.indexOf("path: '/preferences'") + 400)
  yes(/requiresAuth:\s*true/.test(block), '需要登录')
  yes(!/requiresAdmin/.test(block), '★不是管理员路由（所有用户都能进个人中心）')
}

/* ============ 3) 头像菜单简化 ============ */
console.log('\n== 3) 头像菜单 ==')
{
  const shell = readOr('src/components/AppShell.vue')
  const tpl = shell.slice(0, shell.indexOf('<script setup'))
  yes(/command="preferences"/.test(tpl), '菜单有「个人中心」')
  yes(/command="logout"/.test(tpl), '菜单保留「退出登录」')
  for (const gone of ['password', 'ai', 'users', 'settings']) {
    yes(!new RegExp(`command="${gone}"`).test(tpl), `★菜单不再有 command="${gone}"`)
  }
  yes(/cmd === 'preferences'/.test(shell), 'handleMenuCmd 处理 preferences')
  yes(/router\.push\('\/preferences'\)/.test(shell), 'preferences → /preferences')
  yes(!/const openPersonalAiSettings = inject/.test(shell), 'AppShell 不再注入 AI 设置入口')
  yes(/useAvatarUrl\(/.test(shell), '头像触发器读取头像（不再只有首字母）')
}

/* ============ 4) 个人中心视图 ============ */
console.log('\n== 4) PersonalCenterView ==')
{
  const view = readOr('src/views/PersonalCenterView.vue')
  yes(/<app-shell>/.test(view), '使用 AppShell 外壳')
  yes(/class="[^"]*set-page/.test(view), '使用 .set-page 卡片外壳')
  yes(/mp-page-head/.test(view) && /mp-title/.test(view), '页头 .mp-page-head + .mp-title')
  yes(/class="[^"]*ss-tabs/.test(view), '使用 .ss-tabs')
  for (const name of ['profile', 'ai', 'theme']) {
    yes(new RegExp(`<el-tab-pane[^>]*name="${name}"`).test(view), `有 ${name} Tab`)
  }
  yes(/route\.query\.tab/.test(view), '读取 ?tab= 直达参数')
  yes(/queryTab\(route\.query\.tab\)\s*===\s*'ai'/.test(view), '?tab=ai 激活 AI Tab')
  yes(/watch\(\(\)\s*=>\s*route\.query\.tab/.test(view), '已在页面时 query 变化也能切 Tab')
  yes(/router\.replace\(\{\s*query:\s*rest\s*\}\)/.test(view), '从 AI Tab 切走时清掉 ?tab=ai')
  yes((view.match(/<el-tab-pane/g) || []).length === 3, '恰好三个 Tab（改密不再单独占 Tab）')
  yes(!/<el-tab-pane[^>]*name="security"/.test(view), '★账号安全 Tab 已移除（用户要求并入个人资料）')
  yes(/<profile-tab v-if="activeTab === 'profile'"/.test(view),
    '★离开个人资料 Tab 即卸载（切回时草稿从用户重建；替代「重置」按钮）')
  yes(/<profile-tab/.test(view) && /<theme-preference-tab/.test(view), '资料/主题 Tab 复用子组件')
  yes(!/<password-change-form/.test(view) && !/pwdRef/.test(view),
    '★PersonalCenterView 不再直接挂改密表单（已移入 ProfileTab 弹窗）')
  yes(/<personal-ai-settings-content/.test(view), 'AI 配置 Tab 以 embedded 形态复用 Content')
  yes(/lazy/.test(view), 'AI Tab 惰性渲染（不打开就不发配置请求）')
  yes(!/twoFactor|pc-2fa|pc-hint/.test(view), '不再保留两步验证占位与安全页提示样式')
}

/* ============ 4b) 一屏高度链 ============
   缺陷（2026-11-16 用户实测）：个人配置变多后，下方「系统授权配置」被顶出首屏；
   随后用户要求资料/主题 Tab 同样锁一屏（不同分辨率下表单也会撑高整页）。
   根因是 .set-page 不锁高、Tab 内容 min-height:auto，整条高度链不会收缩。
   修法：根卡片/内容区对**三个 Tab**统一锁一屏，AI Tab 另外让个人列表让出高度。
   ⚠️ min-height:0 是收缩链的每一环，删任意一处都会静默退回「整页被顶高」，故逐环钉住。 */
console.log('\n== 4b) 一屏高度链 ==')
{
  const view = readOr('src/views/PersonalCenterView.vue')
  const tpl = templateAstOf(view, 'PersonalCenterView.vue')
  const script = scriptSetupOf(view, 'PersonalCenterView.vue')
  /* scoped + 非 scoped 全部样式：非 scoped 段同样能覆盖根节点。 */
  const css = allCssOf(view, 'PersonalCenterView.vue')
  yes(css.length > 0, '找到样式段（SFC 解析，注释里的 <style> 不能冒充）')

  const sections = elementsWithClassToken(tpl, 'personal-center').filter((el) => el.tag === 'section')
  eq(sections.length, 1, '★根卡片只有一个 section（AST 读取，注释/字符串不能冒充）')
  const sec = sections[0] ?? {}
  yes(staticProp(sec, 'class') === 'personal-center set-page', '★根卡片静态类固定')
  yes(staticProp(sec, 'ref') === 'rootRef', '★根卡片带 rootRef（供切换 Tab 时复位滚动容器）')
  yes(!bindingExp(sec, 'style') && staticProp(sec, 'style') === null &&
     !(sec.props ?? []).some((p: any) => p.type === 7 && p.name === 'bind' && !p.arg),
    '★根节点没有内联 style / 无参 v-bind（可整体透传 class/style）')
  eq(directiveProblems(sec, []).length, 0,
    '★根节点没有 v-if/v-show/v-else（否则页面可能整体不渲染，锁高断言会假绿）')
  const clsExp = bindingExp(sec, 'class') ?? ''
  yes(rootClassCheck(clsExp, 'PersonalCenterView.vue'),
    '★根节点动态类只能是 is-ai-tab，且条件恰为 activeTab === \'ai\'（多一个根类即可藏高度规则）')

  /* 顶层规则唯一 + 生效值（后置声明胜）：条件 at-rule 包裹、同名后置规则、
     `all`/逻辑属性/简写都不能绕过。 */
  eq(topRuleCount(css, '.personal-center'), 1,
    '★根选择器只有一条**顶层**规则（多一条或包进条件 at-rule 都可绕过锁高）')
  const rootBody = topRuleBody(css, '.personal-center')
  const rd = rootBody === null ? null : declsMapOf(rootBody)
  yes(!!rd && rd.get('max-height') === 'calc(100vh - 52px)' && rd.get('min-height') === '0' &&
     propProblems(rd, ['max-height', 'min-height', 'flex']).length === 0,
    '★三个 Tab 的卡片都最高一屏且 min-height 归零，没有 min-block-size/height 等越权属性')
  eq(rogueHeightRules(css, ['personal-center', 'set-page', 'is-ai-tab'], ['.personal-center']).length, 0,
    '★本地样式没有其它规则改写根节点的高度/溢出/伸缩属性（含 section/#app 非 class 主体）')

  const themeCss = readOr('src/styles/theme.css')
  eq(topRuleCount(themeCss, '.set-page'), 1,
     '★theme.css 的 .set-page 只有一条顶层规则（后置同名规则可覆盖 min-height/锁高）')
  const td = declsMapOf(topRuleBody(themeCss, '.set-page') ?? '')
  yes(td.get('min-height') === '0' && !td.has('max-height') && !td.has('all') && !td.has('max-block-size'),
    '★全局 .set-page 仍不锁 max-height、min-height 归零（守卫独立于组件样式）')
  eq(rogueHeightRules(themeCss, ['set-page', 'personal-center'], ['.set-page']).length, 0,
    '★theme.css 没有其它规则改写设置页根节点的高度/溢出/伸缩属性')

  const tabs = declsMapOf(topRuleBody(css, '.personal-center .ss-tabs') ?? '')
  yes(tabs.get('flex') === '1' && tabs.get('min-height') === '0' &&
     !tabs.has('flex-shrink') && !tabs.has('flex-grow') && !tabs.has('flex-basis'),
    'Tab 容器占满卡片剩余高度且可收缩（生效值；不允许再覆盖 flex 长写）')

  const contentSel = '.personal-center :deep(.el-tabs__content)'
  eq(topRuleCount(css, contentSel), 1, '★内容区选择器只有一条顶层规则')
  const content = declsMapOf(topRuleBody(css, contentSel) ?? '')
  yes(content.get('flex') === '1' && content.get('min-height') === '0' &&
     content.get('overflow-x') === 'hidden' && content.get('overflow-y') === 'auto' &&
     propProblems(content, ['flex', 'min-height', 'overflow-x', 'overflow-y']).length === 0,
    '★Tab 内容可收缩且有纵向兜底滚动（资料表单/空态/极矮视口/高缩放时可达）')
  eq(contentRogueRules(css, contentSel).length, 0,
    '★没有等价选择器（如 :deep(.el-tabs > .el-tabs__content)）改写内容区高度/溢出')
  yes(hasActiveTabResetWatch(script, 'PersonalCenterView.vue', parseErrors),
    '★切换 Tab 时复位共享滚动容器（顶层 watch + rootRef 链，死代码/错误目标不能冒充）')

  const paneSel = '.personal-center.is-ai-tab :deep(.el-tab-pane)'
  const pane = declsMapOf(topRuleBody(css, paneSel) ?? '')
  yes(pane.get('height') === '100%' && pane.get('display') === 'flex' &&
     pane.get('flex-direction') === 'column' && pane.get('min-height') === '0',
    '★Tab 面板改为纵向 flex（列表才能成为可收缩项）')

  const listSel = '.personal-center.is-ai-tab :deep(.pa-list)'
  const list = declsMapOf(topRuleBody(css, listSel) ?? '')
  yes(list.get('flex') === '1 1 auto' && list.get('min-height') === '120px' &&
     list.get('max-height') === 'none',
    '★合并后的唯一列表吃满剩余高度、保留 120px 可见下限（极矮视口也不缩成 0）')
  /* 2026-11-17：个人配置与系统授权配置合并为一个列表，第二个授权区的
     高度规则必须一起退场，否则会留下没有对应 DOM 的死规则。 */
  yes(!css.includes('pa-list-granted') && !css.includes('.pa-granted'),
    '★不再有第二个授权列表/授权区规则（上下分层已取消）')
  const contentCss = allCssOf(readOr('src/components/assistant/PersonalAiSettingsContent.vue'),
    'PersonalAiSettingsContent.vue')
  yes(!contentCss.includes('pa-list-granted') && !contentCss.includes('pa-granted'),
    'Content 不再保留授权列表的 32vh 上限')

  yes(parseErrors.length === 0, `★SFC/TS 解析零错误（${parseErrors.join(' / ') || '无'}）`)
}

/* ============ 5) 个人资料 Tab ============ */
console.log('\n== 5) ProfileTab ==')
{
  const pf = readOr('src/components/preferences/ProfileTab.vue')
  yes(/type="file"/.test(pf), '有文件选择器')
  yes(/accept="image\/png,image\/jpeg"/.test(pf), '只接受 JPG/PNG')
  yes(/2 \* 1024 \* 1024/.test(pf), '★前端预检 2MB（服务端仍复判）')
  yes(/uploadMyAvatar\(/.test(pf), '上传调 uploadMyAvatar')
  yes(/updateMyProfile\(/.test(pf), '保存调 updateMyProfile')
  yes(/maxlength="100"/.test(pf), '昵称输入与上限一致')
  yes(/disabled/.test(pf), '用户名只读')
  yes(/useAvatarUrl\(/.test(pf), '头像走 useAvatarUrl（Blob，不是裸 <img src=api>）')
  yes(/auth\.fetchUser\(\)|authStore\.fetchUser\(\)/.test(pf), '上传/保存后刷新当前用户')
  yes(!/lastUpdated/.test(pf), '不再显示上次更新（用户要求去掉）')
  yes(!/preferences\.profile\.reset|function reset\(/.test(pf), '★不再有「重置」按钮（切换 Tab 即清空）')
  yes(/preferences\.profile\.save/.test(pf), '有保存按钮')
  /* 改密弹窗：按钮开窗、表单复用、提交走 expose、成功即关窗。
     属性断言必须切在 <el-dialog> 开标签内：文件顶部注释也写了
     append-to-body / destroy-on-close，全文匹配会让删掉真实属性仍全绿。 */
  yes(/passwordOpen = true/.test(pf), '★「修改密码」按钮打开弹窗')
  const dlgStart = pf.indexOf('<el-dialog')
  const dlgTag = dlgStart >= 0 ? pf.slice(dlgStart, pf.indexOf('>', dlgStart) + 1) : ''
  yes(dlgTag.length > 0, '找到 <el-dialog> 开标签（空切片会让下四条永真）')
  yes(/width="440px"/.test(dlgTag) && /append-to-body/.test(dlgTag),
    '改密弹窗 440px 且挂 body（不被卡片裁剪）')
  yes(/destroy-on-close/.test(dlgTag), '★关闭即销毁（再次打开是干净表单）')
  yes(/:close-on-click-modal="!pwdRef\?\.loading"/.test(dlgTag) &&
    /:close-on-press-escape="!pwdRef\?\.loading"/.test(dlgTag) &&
    /:show-close="!pwdRef\?\.loading"/.test(dlgTag),
    '★提交中遮罩/Esc/关闭按钮全部锁死（避免请求在途销毁后迟到 saved 关掉新窗）')
  yes(/<password-change-form ref="pwdRef" @saved="passwordOpen = false"/.test(pf),
    '★复用 PasswordChangeForm，saved 后关窗')
  yes(/pwdRef\?\.submit\(\)/.test(pf) && /pwdRef\?\.loading/.test(pf),
    '弹窗 footer 绑定 submit()/loading')
  yes(/<el-button :disabled="pwdRef\?\.loading \?\? false"/.test(pf),
    '提交中禁用「取消」')
}

/* ============ 6) 偏好设置 Tab ============ */
console.log('\n== 6) ThemePreferenceTab ==')
{
  const tp = readOr('src/components/preferences/ThemePreferenceTab.vue')
  yes(/useCodeThemeStore\(\)/.test(tp), '使用全局代码区/主题 store')
  yes(/codeThemeStore\.setTheme\('light'\)/.test(tp), '浅色卡 → setTheme(light)')
  yes(/codeThemeStore\.setTheme\('dark'\)/.test(tp), '深色卡 → setTheme(dark)')
  yes(!/tp-preview|tp-live|density|previewHint|localHint/.test(tp),
    '不再保留无功能的预览块、密度占位与底部说明')
  yes(!/\sdisabled\b/.test(tp), '偏好设置不再有禁用占位控件')
  /* 语言行切片：只断言全文件出现 disabled 会被别处占位蒙混。 */
  const langRow = tp.slice(
    tp.indexOf("preferences.theme.language'"),
    tp.indexOf('</el-card>'),
  )
  yes(langRow.length > 0, '找到语言行切片（空切片会让下三条永真）')
  yes(!/\sdisabled\b/.test(langRow), '★语言选择框可用')
  yes(/value="zh-CN"/.test(langRow) && /value="en"/.test(langRow), '★简体中文与 English 两个选项都在')
  yes(/preferences\.theme\.languageEn/.test(langRow), '★English 文案键已接线')
  yes(/@change="onLocaleChange"/.test(langRow) &&
    /function onLocaleChange[\s\S]{0,200}setLocale\(/.test(tp),
    '★切换语言调用 setLocale（i18n / Element Plus / 存储单一真源）')
  yes(!/restoreDefault|preferences\.theme\.restored/.test(tp),
    '★没有「恢复默认」（只有两个主题，直接点卡片即可）')
  yes(!/savePreference|保存偏好/.test(tp), '★没有「保存偏好」空按钮（点击即生效）')
}

/* ============ 7) API 与头像 composable ============ */
console.log('\n== 7) API wiring ==')
{
  const api = readOr('src/api/profile.ts')
  yes(/api\.patch<[^>]+>\('\/api\/auth\/me'/.test(api), 'PATCH /api/auth/me')
  yes(/\/api\/auth\/me\/avatar/.test(api), 'POST /api/auth/me/avatar')
  yes(/bytes/.test(api) && /Content-Type/.test(api), '头像上传直接发送字节并带 Content-Type')
  yes(/responseType:\s*'blob'/.test(api), '取头像字节用 blob（Bearer 才带得出去）')

  const av = readOr('src/composables/useAvatarUrl.ts')
  yes(/createObjectURL/.test(av) && /revokeObjectURL/.test(av),
    '★创建与回收 objectURL 成对出现')
  yes(/watch\(/.test(av) && /immediate:\s*true/.test(av), '跟随 avatar_url 变化')
  yes(/onUnmounted/.test(av), '卸载时回收')
  yes(/token/.test(av), '竞态守卫（旧请求晚到不覆盖新头像）')
}

/* ============ 8) i18n 两语同键 ============ */
console.log('\n== 8) i18n ==')
{
  const zhPath = `${root}src/locales/zh-CN/preferences.ts`
  const enPath = `${root}src/locales/en/preferences.ts`
  yes(existsSync(zhPath) && existsSync(enPath), '两语 preferences.ts 都存在')

  const flatten = (o: Record<string, unknown>, prefix = ''): string[] =>
    Object.entries(o).flatMap(([k, v]) =>
      v && typeof v === 'object' ? flatten(v as Record<string, unknown>, `${prefix}${k}.`) : [`${prefix}${k}`],
    )
  if (existsSync(zhPath) && existsSync(enPath)) {
    const zh = (await import('../src/locales/zh-CN/preferences.ts')).default as Record<string, unknown>
    const en = (await import('../src/locales/en/preferences.ts')).default as Record<string, unknown>
    const zk = flatten(zh).sort(), ek = flatten(en).sort()
    yes(zk.length >= 30, `键数量 ≥30（实测 ${zk.length}）`)
    yes(JSON.stringify(zk) === JSON.stringify(ek), '★两语键集合完全一致')
    const blanks = flatten(en).filter((k) => {
      const v = k.split('.').reduce<unknown>((o, x) => (o as Record<string, unknown>)?.[x], en)
      return typeof v !== 'string' || !v.trim()
    })
    yes(blanks.length === 0, `英语值都非空（空值：${blanks.join(', ') || '无'}）`)
    const zTheme = zh.theme as Record<string, unknown>
    const eTheme = en.theme as Record<string, unknown>
    yes(typeof zTheme.languageEn === 'string' && typeof eTheme.languageEn === 'string',
      '★两语都有 languageEn（English 选项）')
    yes(!/开发中|under development/i.test(`${zTheme.languageHint} ${eTheme.languageHint}`),
      '★语言提示已移除「开发中」占位')
  }

  for (const loc of ['zh-CN', 'en']) {
    const shell = readOr(`src/locales/${loc}/shell.ts`)
    yes(/center:/.test(shell), `${loc} 有 shell.user.center`)
  }
  const zhIndex = readOr('src/locales/zh-CN.ts') + readOr('src/locales/en.ts')
  yes((zhIndex.match(/preferences/g) || []).length >= 4, '两语聚合目录都注册了 preferences 域')
}

/* ============ 9) 语言入口 ============ */
console.log('\n== 9) 语言入口 ==')
{
  const shell = readOr('src/components/AppShell.vue')
  yes(!/LangSwitcher/.test(shell), '★首页侧栏不再挂语言切换（入口统一到个人中心）')
  yes(!/lang-row/.test(shell), '语言行样式一并移除（不留死样式）')
  const login = readOr('src/views/LoginView.vue')
  yes(!/LangSwitcher|lang-switch|login-lang/i.test(login),
    '★登录页不再挂语言切换（默认跟随浏览器语言）')
  yes(!/setLocale/.test(login),
    '登录页也没有内联切换逻辑（别名 import 也会留下 setLocale 字样）')
  const tp = readOr('src/components/preferences/ThemePreferenceTab.vue')
  yes(/setLocale\(/.test(tp), '个人中心是唯一语言入口')
}

console.log(`\n${pass} 条通过 / ${fails} 条失败`)
process.exit(fails === 0 ? 0 : 1)
