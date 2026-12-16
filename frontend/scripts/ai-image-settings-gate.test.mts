/**
 * AI 图片设置的展示守卫（2026-11-17 并入存储组）。
 *
 * 钉住三件事：
 *   1) SETTING_DEFS 里不再有「AI 图片」组：9 个 ai_image_* 键全部属于
 *      「存储」组，且保持总开关第一、存储后端第二的块内顺序；
 *   2) 设置页按总开关（草稿优先）隐藏其余 AI 图片行，脏项仍可见；
 *   3) 旧的「去配置」跳转与提示键已清理（同 Tab 后不再需要）。
 *
 * 贴图按钮 / 三入口 / 上传硬门已由 ai-image-config-gate.test.mts 覆盖，
 * 本文件不重复。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/ai-image-settings-gate.test.mts
 */
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

let pass = 0
let fails = 0
function yes(cond: boolean, label: string, detail = ''): void {
  if (cond) { pass += 1; console.log(`✓ ${label}`) }
  else { fails += 1; console.error(`✗ ${label}${detail ? `\n    ${detail}` : ''}`) }
}

const root = fileURLToPath(new URL('..', import.meta.url))
const read = (p: string): string => readFileSync(`${root}${p}`, 'utf8')
const readRaw = (p: string): string => readFileSync(new URL(p, import.meta.url), 'utf8')
const codeOnly = (src: string): string =>
  src
    .split('\n')
    .filter((line) => !/^\s*(\*|\/\/|#|<!--|--)/.test(line))
    .join('\n')

const view = codeOnly(read('src/views/SystemSettingsView.vue'))

console.log('\n== 后端分组：AI 图片并入存储 ==')
const defs = readRaw('../../backend/src/settings_registry.rs')
const defEntries = [...defs.matchAll(/SettingDef\s*\{([\s\S]*?)\n\s*\},/g)].map((m) => ({
  key: m[1].match(/key:\s*"([a-z0-9_]+)"/)?.[1] ?? '',
  group: m[1].match(/group:\s*"([^"]+)"/)?.[1] ?? '',
  groupEn: m[1].match(/group_en:\s*"([^"]+)"/)?.[1] ?? '',
}))
yes(
  defEntries.length > 0 && defEntries.every((e) => e.group !== 'AI 图片' && e.groupEn !== 'AI images'),
  'SETTING_DEFS 中不再有「AI 图片」分组（Tab 已撤销）',
  `仍存在：${defEntries.filter((e) => e.group === 'AI 图片' || e.groupEn === 'AI images').map((e) => e.key).join(', ')}`,
)

const AI_KEYS = [
  'ai_image_enabled',
  'ai_image_storage_backend',
  'ai_image_retention_days',
  'ai_image_cleanup_interval_h',
  'ai_image_cleanup_batch',
  'ai_image_per_message_max',
  'ai_image_per_request_max',
  'ai_image_session_quota_mb',
  'ai_image_user_quota_mb',
]
const aiEntries = defEntries.filter((e) => AI_KEYS.includes(e.key))
yes(
  JSON.stringify(aiEntries.map((e) => e.key)) === JSON.stringify(AI_KEYS),
  '9 个 AI 图片键保持原顺序（总开关第一、存储后端第二）',
  `实际：${aiEntries.map((e) => e.key).join(', ')}`,
)
yes(
  aiEntries.length === AI_KEYS.length && aiEntries.every((e) => e.group === '存储' && e.groupEn === 'Storage'),
  '9 个 AI 图片键全部属于「存储」组（中英一致）',
)

/* 整组键序钉死：任何键插队/删除/换组都会改变存储 Tab 的布局，必须红。 */
const STORAGE_EXPECTED = [
  'avatar_storage_backend',
  'asset_storage_backend',
  ...AI_KEYS,
  'storage_s3_endpoint',
  'storage_s3_bucket',
  'storage_s3_region',
  'storage_s3_path_prefix',
  'asset_quota_mb',
  'asset_max_file_mb',
]
const storageKeys = defEntries.filter((e) => e.group === '存储').map((e) => e.key)
yes(
  JSON.stringify(storageKeys) === JSON.stringify(STORAGE_EXPECTED),
  '存储组键序固定（两个后端 → AI 图片块 → S3 四项 → 资源限制）',
  `实际：${storageKeys.join(', ')}`,
)

console.log('\n== 设置页：开关判据与条件隐藏 ==')
yes(
  /const aiImageEnabled = computed\(\(\) => \{[\s\S]{0,200}?boolDraft\(it\)/.test(view),
  'aiImageEnabled 用 boolDraft（草稿优先）',
)
yes(
  /return it \? boolDraft\(it\) : true/.test(view),
  '配置未加载时回落 true（不误隐藏）',
)
const keysMatch = view.match(/const AI_IMAGE_KEYS = new Set\(\[([\s\S]*?)\]\)/)
const viewKeys = [...(keysMatch?.[1].matchAll(/'([a-z0-9_]+)'/g) ?? [])].map((m) => m[1])
yes(
  JSON.stringify(viewKeys) === JSON.stringify(AI_KEYS),
  '前端 AI_IMAGE_KEYS 与后端 9 键逐一一致（不按中文组名比对）',
  `实际：${viewKeys.join(', ')}`,
)
yes(
  /if \(AI_IMAGE_KEYS\.has\(it\.key\) && it\.key !== 'ai_image_enabled'\) \{[\s\S]{0,120}?return aiImageEnabled\.value \|\| isDirty\(it\)/.test(view),
  '开关关闭时隐藏其余 AI 图片行，未保存的脏项例外',
)
yes(
  /async function onTabChange\(next: string\) \{[\s\S]{0,200}?discardDraftsIfConfirmed\(\)/.test(view),
  'onTabChange 仍走统一的未保存确认',
)

console.log('\n== 同 Tab 后：跳转与提示键已清理 ==')
yes(
  !view.includes('switchTabFromPrompt') && !view.includes('aiImageS3Hint'),
  '设置页不再有「去配置」跳转与提示行',
)
for (const [loc, file] of [['zh-CN', 'src/locales/zh-CN/settings.ts'], ['en', 'src/locales/en/settings.ts']] as const) {
  const catalog = read(file)
  const left = ['aiImageS3HintTitle', 'aiImageS3HintDesc', 'aiImageS3HintAction'].filter((k) => catalog.includes(k))
  yes(left.length === 0, `${loc} 目录已清理三个 S3 提示键`, `残留：${left.join(', ')}`)
}

console.log('\n== 保存后立即同步助手 ==')
yes(
  /import \{ useAssistantStore \} from '@\/stores\/assistant'/.test(view),
  '设置页引入助手 store（保存后可主动刷新配置）',
)
const saveFn = view.match(/async function onSaveTab\([\s\S]*?\n\}/)?.[0] ?? ''
yes(
  /const savedKeys: string\[\] = \[\]/.test(saveFn)
    && /savedKeys\.push\(step\.item\.key\)/.test(saveFn)
    && /savedKeys\.includes\('ai_image_enabled'\)/.test(saveFn)
    && /assistantStore\.config !== null/.test(saveFn)
    && /void assistantStore\.refreshConfig\(\)\.catch/.test(saveFn),
  '保存成功且含总开关时立即刷新助手配置（面板已加载才刷，避免多余请求）',
)

console.log('\n== 面板打开时刷新配置 ==')
const store = codeOnly(read('src/stores/assistant.ts'))
yes(
  /async function openAssistant\([\s\S]*?const hadConfig = config\.value !== null[\s\S]*?await bootstrap\(\)[\s\S]*?if \(hadConfig\) void refreshConfig\(\)\.catch/.test(store),
  'openAssistant 打开面板时按已有配置刷新一次（开关变更重开即生效）',
)
yes(
  /async function refreshConfig\([\s\S]*?conversationId\.value === convId[\s\S]*?context\.value\?\.project_id \?\? null\) === projectId/.test(store),
  'refreshConfig 的作用域竞态保护仍在（晚到响应不覆盖新作用域）',
)

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails) process.exit(1)
