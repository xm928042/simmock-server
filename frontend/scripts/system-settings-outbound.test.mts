/**
 * 统一出站安全设置的守卫：
 *
 *   1) 「出站允许名单」行只在「允许出站访问内网」打开时展示（草稿即时生效），
 *      「出站禁止名单」始终可见；
 *   2) 术语统一为「内网」：「私网」不再出现在这组用户可见文案里；
 *   3) 后端 SETTING_DEFS 含统一三键 `outbound_allow_private` / `outbound_allowlist` / `outbound_denylist`；
 *   4) 用户手册同步这套叫法，且不再把 SSRF 防护写成「黑名单」。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/system-settings-outbound.test.mts
 */
import { readFileSync } from 'node:fs'
import zhSettings from '../src/locales/zh-CN/settings.ts'
import enSettings from '../src/locales/en/settings.ts'
import zhProjects from '../src/locales/zh-CN/projects.ts'
import enProjects from '../src/locales/en/projects.ts'

let pass = 0
let fails = 0
function yes(cond: boolean, label: string, detail = ''): void {
  if (cond) { pass += 1; console.log(`✓ ${label}`) }
  else { fails += 1; console.error(`✗ ${label}${detail ? `\n    ${detail}` : ''}`) }
}

const read = (p: string): string => readFileSync(new URL(p, import.meta.url), 'utf8')
const VIEW = '../src/views/SystemSettingsView.vue'
const view = read(VIEW)
const backend = read('../../backend/src/settings_registry.rs')
const manualZh = read('../../docs/user-manual.md')
const manualEn = read('../../docs/user-manual.en.md')

/* ---- 1) 显隐：允许名单绑定总开关（boolDraft），禁止名单始终可见 ---- */
yes(/v-if="g\.name === '出站安全' && outboundPrivateAllowed"/.test(view),
  '允许名单行 v-if 含 outboundPrivateAllowed（总开关关闭时不展示）')
yes(/const outboundPrivateAllowed = computed\(\(\) => \{[\s\S]{0,220}?boolDraft\(it\)/.test(view),
  'outboundPrivateAllowed 用 boolDraft（草稿即时生效）')
yes(/openListDialog\('outbound_denylist'\)/.test(view) && /openListDialog\('outbound_allowlist'\)/.test(view),
  '允许/禁止名单共享弹窗入口')

/* ---- 2) 术语：设置页文案统一「内网」 ---- */
yes(zhSettings.allowlistName === '出站允许名单', `zh allowlistName = 出站允许名单（实际：${zhSettings.allowlistName}）`)
yes(zhSettings.denylistName === '出站禁止名单', `zh denylistName = 出站禁止名单（实际：${zhSettings.denylistName}）`)
yes(zhSettings.allowTitle === '管理出站允许名单', `zh allowTitle = 管理出站允许名单（实际：${zhSettings.allowTitle}）`)
yes(zhSettings.denyTitle === '管理出站禁止名单', `zh denyTitle = 管理出站禁止名单（实际：${zhSettings.denyTitle}）`)
yes(enSettings.allowlistName === 'Outbound allowlist', `en allowlistName = Outbound allowlist（实际：${enSettings.allowlistName}）`)
yes(enSettings.denylistName === 'Outbound denylist', `en denylistName = Outbound denylist（实际：${enSettings.denylistName}）`)
yes(!/私网/.test(zhSettings.privateNetTip) && !/私网/.test(zhSettings.privateNetAria),
  'AI 内网提示统一为“内网”', `${zhSettings.privateNetTip}`)
yes(!/private/i.test(enSettings.privateNetTip), 'en 内网提示统一为 internal', enSettings.privateNetTip)

/* 后端 SETTING_DEFS：统一出站安全三项中英标签对齐 */
const EXPECTED: [string, string, string][] = [
  ['outbound_allow_private', '允许出站访问内网', 'Allow outbound access to internal addresses'],
  ['outbound_allowlist', '出站允许名单', 'Outbound allowlist'],
  ['outbound_denylist', '出站禁止名单', 'Outbound denylist'],
]
function defBlock(key: string): string {
  const m = backend.match(new RegExp(`SettingDef\\s*\\{[\\s\\S]*?key:\\s*"${key}"[\\s\\S]*?\\n\\s*\\},`))
  return m ? m[0] : ''
}
for (const [key, zh, en] of EXPECTED) {
  const block = defBlock(key)
  yes(!!block, `SETTING_DEFS 有 ${key} 定义`)
  yes(block.includes(`label: "${zh}"`), `${key} 中文标签 = ${zh}`)
  yes(block.includes(`label_en: "${en}"`), `${key} 英文标签 = ${en}`)
}
yes(EXPECTED.map(([k]) => k).every((k) => !/私网/.test(defBlock(k))), '出站安全三项文案中不再出现“私网”')

/* 项目透传说明不包含“私网”或旧的“内网回调白名单” */
yes(!/私网/.test(zhProjects.settings.fallbackHelp), '透传说明不再出现“私网”', zhProjects.settings.fallbackHelp)
yes(!zhProjects.settings.fallbackHelp.includes('内网回调白名单'), 'zh 透传说明同步为统一出站安全')
yes(!enProjects.settings.fallbackHelp.includes('internal callback allowlist'), 'en 透传说明同步为统一出站安全')

/* ---- 3) 手册：术语统一 + SSRF 不再写成“黑名单” ---- */
for (const [label, text, terms] of [
  ['zh', manualZh, ['outbound_denylist', 'outbound_allowlist', 'outbound_allow_private', '出站允许名单', 'SSRF 防护']],
  ['en', manualEn, ['outbound_denylist', 'outbound_allowlist', 'outbound_allow_private', 'Outbound security', 'SSRF protection']],
] as const) {
  for (const term of terms) yes(text.includes(term), `${label} 手册含「${term}」`)
}
yes(!manualZh.includes('SSRF 黑名单'), 'zh 手册不再把 SSRF 防护写成“黑名单”')
yes(!manualEn.includes('SSRF blocklist'), 'en 手册不再把 SSRF 防护写成“blocklist”')
yes(manualZh.includes('总开关关闭时「出站允许名单」这一行不展示'), 'zh 手册说明了允许名单行的显隐规则')

console.log(`\n${pass} passed, ${fails} failed`)
if (fails > 0) process.exit(1)
