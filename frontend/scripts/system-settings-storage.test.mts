/**
 * 存储设置三件套的守卫（2026-11-05 用户裁决 A）：
 *
 *   1) type='backend' 必须渲染成下拉（db/local/s3 三档），不是文本框；
 *   2) S3 四项仅在任一后端选了 s3 时展示（含未保存草稿），脏项永可见；
 *   3) S3 凭据有前端入口（不然配了 endpoint/bucket 也没处填 AK/SK）；
 *   4) 资源限制三项并入「存储」组（原「资源限制」Tab 撤销）；
 *   5) 新增文案中英文都齐。
 *
 * 为什么用源码断言：这些是**条件渲染**与**接线**，vue-tsc 只验类型，
 * 模板里少一个 v-if / 少一个 API 调用照样编译通过。判据钉的是行为分支
 * 的存在与方向，不是实现细节。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/system-settings-storage.test.mts
 */
import { readFileSync } from 'node:fs'
import { i18n } from '../src/locales/index.ts'

let pass = 0
let fails = 0
function yes(cond: boolean, label: string, detail = ''): void {
  if (cond) { pass += 1; console.log(`✓ ${label}`) }
  else { fails += 1; console.error(`✗ ${label}${detail ? `\n    ${detail}` : ''}`) }
}

const read = (p: string): string => readFileSync(new URL(`../src/${p}`, import.meta.url), 'utf8')
const readRaw = (p: string): string => readFileSync(new URL(p, import.meta.url), 'utf8')

const VIEW = 'views/SystemSettingsView.vue'
const API = 'api/systemSettings.ts'
const view = read(VIEW)
const api = read(API)

// ---- 1) 类型层：SystemSettingItem 认识 backend ----
yes(/type:\s*'bool'\s*\|\s*'int'\s*\|\s*'str'\s*\|\s*'backend'/.test(api),
  `${API} 的 type 联合包含 'backend'`, '缺了它 TS 会把 backend 当 str，模板分支也写不出来')

// ---- 2) 渲染层：backend 走 el-select，且三档齐全 ----
yes(/v-else-if="it\.type === 'backend'"/.test(view),
  `${VIEW} 有 backend 的独立渲染分支`)
yes(/<el-select[^>]*\n?\s*v-else-if="it\.type === 'backend'"/.test(view),
  'backend 分支渲染的是 el-select（不是 el-input）')
for (const v of ['db', 'local', 's3']) {
  yes(new RegExp(`<el-option[^>]*value="${v}"`).test(view), `下拉含 ${v} 档`)
}
yes(!/<el-input[^>]*\n?\s*v-else-if="it\.type === 'backend'"/.test(view),
  'backend 分支内没有 el-input（避免下拉/文本框并存的两套控件）')

// ---- 3) 条件展示：S3 四项由 s3Active 控制，判据读草稿 ----
yes(/const S3_KEYS = new Set\(\[[\s\S]*?'storage_s3_endpoint'[\s\S]*?'storage_s3_bucket'[\s\S]*?'storage_s3_region'[\s\S]*?'storage_s3_path_prefix'/.test(view),
  'S3_KEYS 完整列出四个键')
yes(/const BACKEND_KEYS = \['avatar_storage_backend', 'asset_storage_backend', 'ai_image_storage_backend'\]/.test(view),
  'BACKEND_KEYS 覆盖三个后端键（头像/资源/AI 图片任一为 s3 即激活）')
yes(/const s3Active = computed\(\(\) =>[\s\S]{0,400}?draftOf\(it\) === 's3'/.test(view),
  's3Active 用 draftOf 判定（未保存的草稿也要立即生效）', '写成 it.value 会让下拉切到 s3 后字段不出现')
yes(/function showSettingRow[\s\S]{0,600}?S3_KEYS\.has\(it\.key\)[\s\S]{0,200}?s3Active\.value \|\| isDirty\(it\)/.test(view),
  'S3 行 = s3Active 或脏（脏项藏起来会让「N 项未保存」找不到对应行）')
yes(/v-if="showSettingRow\(it\)"/.test(view),
  '模板行使用 showSettingRow 作为唯一可见性判据')

// ---- 4) 凭据入口：API + 对话框 + 仅 s3 时展示 ----
yes(/export function fetchStorageCredentials\(\)/.test(api)
  && /\/api\/admin\/storage-credentials/.test(api),
  `${API} 有凭据查询函数且指向独立端点`)
yes(/export function updateStorageCredentials\(access_key: string, secret_key: string\)/.test(api),
  `${API} 有凭据写入函数（access/secret 双参数）`)
yes(/\/admin\/storage-credentials/.test(api) && /api\.put</.test(api),
  '凭据写入走 PUT 独立端点（不混进 SETTING_DEFS 的单项 PUT）')
yes(/async function loadStorageCredentials\(\)/.test(view)
  && /await fetchStorageCredentials\(\)/.test(view),
  `${VIEW} 加载时查询凭据状态`)
yes(/async function onSaveStorageCred\(\)/.test(view)
  && /await updateStorageCredentials\(access, secret\)/.test(view),
  `${VIEW} 保存凭据调用写入函数`)
yes(/g\.name === '存储' && s3Active/.test(view),
  '凭据行只在存储 Tab 且 s3 激活时展示（与 S3 字段同屏）')
yes(/credentialsPairRequired/.test(view),
  '前端先拦「只填一项」（与后端双填/双清契约同口径）')

// ---- 5) 后端分组：资源限制两项并入存储组 ----
const settingDefs = readRaw('../../backend/src/settings_registry.rs')
for (const key of ['asset_quota_mb', 'asset_max_file_mb']) {
  const m = settingDefs.match(new RegExp(`SettingDef\\s*\\{[\\s\\S]*?key:\\s*"${key}"[\\s\\S]*?\\n\\s*\\},`))
  yes(!!m && /group:\s*"存储"/.test(m[0]), `${key} 的 group 是「存储」`)
}
yes(!/group:\s*"资源限制"/.test(settingDefs),
  '后端不再有「资源限制」分组（Tab 撤销，避免空组残留）')

// ---- 6) 文案双语 ----
const KEYS = [
  'backendDb', 'backendLocal', 'backendS3',
  'storageCredentials', 'storageCredentialsDesc', 'storageCredentialsHint',
  'storageAccessKey', 'storageAccessKeyPlaceholder',
  'storageSecretKey', 'storageSecretKeyPlaceholder',
  'credentialsPairRequired', 'credentialsSaved', 'credentialsCleared',
]
const prev = i18n.global.locale.value
for (const loc of ['zh-CN', 'en'] as const) {
  i18n.global.locale.value = loc as typeof prev
  const missing = KEYS.filter((k) => {
    const out = i18n.global.t(`settings.${k}`)
    return out === `settings.${k}` || !out.trim()
  })
  yes(missing.length === 0, `${loc} 目录含全部 ${KEYS.length} 个新增 settings.* 键`,
    `缺：${missing.join(', ')}`)
}
i18n.global.locale.value = prev

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails) process.exit(1)
