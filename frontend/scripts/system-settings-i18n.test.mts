/**
 * 系统设置页的双语消费守卫：`placeholder` 这一族也必须按当前语言取。
 *
 * ## 为什么需要
 * `get_effective_settings` 把 label / description / group 都做成双语（`*_en`），
 * 前端 `SystemSettingsView` 也各自走了取值 helper —— 唯独 `placeholder` 在
 * 2026-10-30 审计前是**原样透传中文**、模板直接 `:placeholder="it.placeholder"`，
 * 于是英文界面下 4 个输入框的空值提示仍是中文。
 *
 * 后端已补 `placeholder_en` 并有 `test_setting_placeholder_has_en` 钉住
 * 「声明了 placeholder 就必须有英文」。**这条守卫钉的是另一半**：
 * 后端给了，前端得真的用它。少了这一半，后端测试全绿、界面照旧中文。
 *
 * 判据不猜：直接断言模板里绑的是这个 helper 的返回值，且源码里不再出现
 * `placeholder` 与 `it.` 的裸绑定。
 *
 * 跑法：node --experimental-strip-types scripts/system-settings-i18n.test.mts
 */
import { readFileSync } from 'node:fs'

let pass = 0
let fails = 0
function yes(cond: boolean, label: string, detail = ''): void {
  if (cond) { pass += 1; console.log(`✓ ${label}`) }
  else { fails += 1; console.error(`✗ ${label}${detail ? `\n    ${detail}` : ''}`) }
}

const read = (p: string): string => readFileSync(new URL(`../src/${p}`, import.meta.url), 'utf8')

const VIEW = 'views/SystemSettingsView.vue'
const API = 'api/systemSettings.ts'

const view = read(VIEW)
const api = read(API)

// ---- 1) 类型层：前端知道有 placeholder_en 这个字段 ----
yes(/placeholder_en\?: string/.test(api),
  `${API} 声明了 placeholder_en`, '缺类型时取值会退化成 any 或被漏用')

// ---- 2) 取值层：helper 存在且真读了 placeholder_en ----
const helper = view.match(/function placeholderOf\([\s\S]{0,400}?\n\}/)
yes(!!helper, `${VIEW} 有 placeholderOf helper`)
yes(!!helper && helper[0].includes('it.placeholder_en'),
  'placeholderOf 读的是 placeholder_en', helper ? helper[0] : '')
yes(!!helper && helper[0].includes("currentLocale.value === 'en'"),
  'placeholderOf 按当前语言判定（不是恒取英文）', helper ? helper[0] : '')

// ---- 3) 模板层：绑的是 helper，不是后端中文原值 ----
yes(view.includes(':placeholder="placeholderOf(it)"'),
  '模板绑 placeholderOf(it)')
// 反向：不许再出现裸绑定（含 `it.placeholder` 出现在 :placeholder 上的任何写法）
const naked = view.split('\n')
  .map((line, i) => [line, i + 1] as const)
  .filter(([line]) => /:placeholder="[^"]*\bit\.placeholder\b/.test(line))
yes(naked.length === 0,
  '模板里没有 :placeholder 直绑 it.placeholder',
  naked.map(([l, n]) => `${VIEW}:${n} ${l.trim()}`).join('\n    '))

// ---- 4) Rust 后端设置注册表的双语标签/说明/placeholder 对齐 ----
const backendSrc = readFileSync(
  new URL('../../backend/src/settings_registry.rs', import.meta.url), 'utf8')
const defBlocks = [...backendSrc.matchAll(/SettingDef\s*\{([\s\S]*?)\n\s*\},/g)].map((m) => m[1])
yes(defBlocks.length >= 30, `后端注册表定义数量 >= 30（实际：${defBlocks.length}）`)

const missingEn = defBlocks.filter((b) => {
  const hasLabelEn = /label_en:\s*"[^"]+"/.test(b)
  const hasDescEn = /description_en:\s*"[^"]+"/.test(b)
  const hasGroupEn = /group_en:\s*"[^"]+"/.test(b)
  const ph = b.match(/placeholder:\s*"([^"]*)"/)?.[1] ?? ''
  const phEn = b.match(/placeholder_en:\s*"([^"]*)"/)?.[1] ?? ''
  return !hasLabelEn || !hasDescEn || !hasGroupEn || (ph.length > 0 && phEn.length === 0)
})
yes(missingEn.length === 0, '后端每项 SettingDef 的 label_en / description_en / group_en / placeholder_en 均已对齐')

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails) process.exit(1)