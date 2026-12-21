/**
 * 全站悬浮提示（Tooltip / Popover / 变量悬浮卡）防溢出与防遮挡回归守卫。
 *
 * 1. theme.css 全局纯 Tooltip 限制 max-width: min(320px, calc(100vw - 24px))、
 *    强制换行并提升 z-index >= 4100（高于 AI 停靠栏 3000、弹窗 3250、手册悬停 4000）；
 * 2. 排除 .is-pure / .el-popover / .el-select__popper / .el-dropdown__popper /
 *    .el-picker__popper，且不使用 Chrome 88+ 的 :where()（保持 Chrome 87 兼容）；
 * 3. dark.css 同步覆盖 Element Plus v2.7 的 .el-popper[role="tooltip"].is-dark；
 * 4. AssetPicker / PreviewCallSource / VarInput / VarTextArea 悬浮层均带视口宽度护栏
 *    且 z-index 不被侧栏遮挡；
 * 5. grpcReflectionTip 文案精简至 <= 60 字符。
 */
import { readFileSync } from 'node:fs'
import zhProtocol from '../src/locales/zh-CN/protocol.ts'

let pass = 0
let fail = 0

function yes(cond: unknown, label: string) {
  if (cond) {
    pass += 1
    console.log(`✓ ${label}`)
  } else {
    fail += 1
    console.error(`✗ ${label}`)
  }
}

const read = (rel: string): string => readFileSync(new URL(`../${rel}`, import.meta.url), 'utf8')

console.log('== 1) 全局 Tooltip 样式规则 ==')
{
  const theme = read('src/styles/theme.css')
  const dark = read('src/styles/dark.css')
  const tooltipSelector =
    '.el-popper[role="tooltip"]:not(.is-pure):not(.el-popover):not(.el-select__popper):not(.el-dropdown__popper):not(.el-picker__popper)'

  yes(theme.includes(tooltipSelector), 'theme.css 含精确的纯 Tooltip 选择器并排除 select/dropdown/popover/picker')
  yes(theme.includes('max-width: min(320px, calc(100vw - 24px))'), 'theme.css 限制纯 Tooltip 最大宽度并防窄屏溢出')
  yes(theme.includes('white-space: normal'), 'theme.css 强制纯 Tooltip 自动换行')
  yes(theme.includes('overflow-wrap: break-word'), 'theme.css 纯 Tooltip 启用长词断行')
  yes(theme.includes('z-index: 4100 !important'), 'theme.css 纯 Tooltip z-index 高于 AI 停靠栏与抽屉（>=4100）')
  const themeNoComments = theme.replace(/\/\*[\s\S]*?\*\//g, '')
  yes(!/:where\(/.test(themeNoComments), 'theme.css 不使用 Chrome 88+ 的 :where() 选择器')
  yes(theme.includes(':not(.ap-url-tip)'), 'theme.css 为 ap-url-tip 保留独立 max-width 460px 规则')
  yes(
    dark.includes('.el-popper[role="tooltip"].is-dark:not(.is-pure):not(.el-popover)'),
    'dark.css 覆盖 Element Plus v2.7 暗色 Tooltip 选择器',
  )
}

console.log('\n== 2) 局部自定义悬浮卡片 / Popover 护栏 ==')
{
  const assetPicker = read('src/components/workbench/AssetPicker.vue')
  const previewSource = read('src/components/workbench/PreviewCallSource.vue')
  const varInput = read('src/components/workbench/VarInput.vue')
  const varTextArea = read('src/components/workbench/VarTextArea.vue')

  yes(
    assetPicker.includes('max-width: min(460px, calc(100vw - 24px))'),
    'AssetPicker .ap-url-tip 在窄屏下不超过视口减 24px',
  )
  yes(
    previewSource.includes(':global(.el-popper.preview-source-popper)')
      && previewSource.includes('max-width: calc(100vw - 24px)')
      && previewSource.includes('z-index: 4100 !important'),
    'PreviewCallSource 悬浮弹层防窄屏溢出且 z-index 4100 高于侧栏',
  )
  yes(
    /\.var-hover-card\s*\{[\s\S]*?z-index:\s*4100;[\s\S]*?max-width:\s*min\(340px,\s*calc\(100vw - 24px\)\);/.test(varInput),
    'VarInput .var-hover-card z-index 4100 且限制视口宽度',
  )
  yes(
    /\.var-hover-card\s*\{[\s\S]*?z-index:\s*4100;[\s\S]*?max-width:\s*min\(340px,\s*calc\(100vw - 24px\)\);/.test(varTextArea),
    'VarTextArea .var-hover-card z-index 4100 且限制视口宽度',
  )
}

console.log('\n== 3) 过长悬浮文案精简校验 ==')
{
  const tip = String(zhProtocol.grpcReflectionTip ?? '')
  yes(tip.length > 0 && tip.length <= 60, `zh-CN grpcReflectionTip 已精简（当前 ${tip.length} 字符 <= 60）`)
  const dlTip = String(zhProtocol.grpcDownloadProtoTip ?? '')
  yes(dlTip.length > 0 && dlTip.length <= 40, `zh-CN grpcDownloadProtoTip 已精简（当前 ${dlTip.length} 字符 <= 40）`)
}

console.log('\n== 4) 全局 Dialog 居中与单滚动条约束 ==')
{
  const theme = read('src/styles/theme.css')
  const protoDlg = read('src/components/workbench/ProtoDownloadDialog.vue')
  const addMembersDlg = read('src/components/AddMembersDialog.vue')
  const assetPicker = read('src/components/workbench/AssetPicker.vue')

  yes(
    /\.el-overlay-dialog\s*\{[\s\S]*?display:\s*flex;[\s\S]*?align-items:\s*center;[\s\S]*?justify-content:\s*center;[\s\S]*?overflow:\s*hidden;/.test(theme),
    'theme.css .el-overlay-dialog 设为 flex 居中且隐藏外层滚动条',
  )
  yes(
    /\.el-dialog\s*\{[\s\S]*?margin:\s*0\s*!important;[\s\S]*?max-height:\s*calc\(100vh - 48px\);[\s\S]*?max-height:\s*calc\(100dvh - 48px\);/.test(theme),
    'theme.css .el-dialog 居中限高且带 vh 兜底',
  )
  yes(
    /\.el-dialog\.is-fullscreen\s*\{[\s\S]*?max-width:\s*none;[\s\S]*?max-height:\s*none;/.test(theme),
    'theme.css .el-dialog.is-fullscreen 复位宽高上限',
  )
  yes(
    /:global\(\.proto-dl-dialog \.el-dialog__body\)\s*\{[\s\S]*?flex-direction:\s*column;[\s\S]*?overflow:\s*hidden;/.test(protoDlg)
      && !/\.pdd-list\s*\{[\s\S]*?max-height:\s*380px/.test(protoDlg),
    'ProtoDownloadDialog 仅内部列表滚动（无双滚动条）',
  )
  yes(
    /:global\(\.add-members-dialog \.el-dialog__body\)\s*\{[\s\S]*?flex-direction:\s*column;[\s\S]*?overflow:\s*hidden;/.test(addMembersDlg)
      && !/\.am-list\s*\{[\s\S]*?max-height:\s*360px/.test(addMembersDlg),
    'AddMembersDialog 仅内部列表滚动（无双滚动条）',
  )
  yes(
    /:global\(\.ap-dialog \.el-dialog__body\)\s*\{[\s\S]*?flex-direction:\s*column;[\s\S]*?overflow:\s*hidden;/.test(assetPicker)
      && !assetPicker.includes('height="380"'),
    'AssetPicker 仅内部表格滚动（无双滚动条）',
  )
}

console.log(`\n${pass + fail} 条断言：${pass} 通过 / ${fail} 失败`)
if (fail > 0) process.exit(1)
console.log('全部通过')
