/**
 * 资源响应卡 / 预览 / 缩略图的源码形状守卫（2026-11-17 重设计后）。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/asset-response-card.test.mts
 * 预期末行「N 条断言：N 通过 / 0 失败」，退出码 0。
 *
 * ⚠️ 仓库没有 SFC 编译 / vitest / jsdom，组件行为只能做源码形状断言；
 * 真值域由 `npm run build`（vue-tsc + 模板编译）与浏览器实测兜底。
 *
 * 本文件钉的是**用户拍板的版式**，不是旧版：
 *   - 卡片只有：标题/副标题、资源 ID 输入框（asset: 前缀 + 计数 + 清除 ×）、
 *     从资源库选择。没有缩略图、名称、类型大小、引用数、徽标、帮助文本、
 *     行内红字、下发方式、待应用确认条。
 *   - 错误只在预览里：非法 ID 时卡片只描红边框（is-invalid）+ aria-invalid。
 *   - 选资源 / 输入即写正文；清除 = 移除引用（同时清 asset_delivery）。
 */
import { existsSync, readFileSync } from 'node:fs'

let pass = 0
let fails = 0
function yes(cond: boolean, label: string) {
  if (cond) { pass++; console.log(`✓ ${label}`) }
  else { console.error(`✗ ${label}`); fails++ }
}

/** 剥注释：否定式断言必须只读可执行代码，否则注释里的「被禁写法」会把它喂绿。 */
function codeOnly(src: string): string {
  return src
    .replace(/<!--[\s\S]*?-->/g, '')
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .replace(/^[ \t]*\/\/.*$/gm, '')
}

const root = new URL('../', import.meta.url)
const read = (p: string) => readFileSync(new URL(p, root), 'utf8')
const exists = (p: string) => existsSync(new URL(p, root))

const thumbPath = 'src/components/workbench/AssetThumb.vue'
yes(exists(thumbPath), 'AssetThumb.vue 存在')
if (!exists(thumbPath)) process.exit(1)
const thumb = read(thumbPath)

console.log('\n== 1) AssetThumb：objectURL 生命周期与取字节边界 ==')
{
  yes(/createObjectUrlHolder/.test(thumb), '使用 utils 的 createObjectUrlHolder')
  yes(/const holder = createObjectUrlHolder\(/.test(thumb), '缩略图持有自己的 objectURL holder')
  yes(/const ticket = holder\.begin\(\)/.test(thumb), '请求前 begin() 取 ticket')
  yes(/holder\.isCurrent\(ticket\)/.test(thumb), '在途响应先判是否过期')
  yes(/holder\.adopt\(ticket/.test(thumb), 'adopt 登记 objectURL')
  yes(/onBeforeUnmount\(\(\) => \{[\s\S]{0,160}?holder\.release\(\)[\s\S]{0,160}?holder\.dispose\(\)/.test(thumb),
    '卸载时 release 与 dispose 都要调（漏 release 就是漏回收）')
  yes(/thumbLimiter\.run\(/.test(thumb), '取字节走 thumbLimiter 限流')
  yes(/kind\s*!==\s*'upload'/.test(thumb), 'URL 型不取字节')
  yes(/isPreviewableImageMime\(/.test(thumb), '非位图不取字节（白名单与后端同源）')
  yes(/fetchAssetBlob\(/.test(thumb), '字节来自带 Bearer 的 fetchAssetBlob')
  yes(!/rawUrl\(/.test(thumb) && !/src="\/assets/.test(thumb), '不直连 /assets 或 rawUrl')
  yes(/<img[\s\S]{0,120}?:src="url"/.test(thumb), '图片只渲染 objectURL')
}

const cardPath = 'src/components/workbench/AssetResponseCard.vue'
yes(exists(cardPath), 'AssetResponseCard.vue 存在')
if (!exists(cardPath)) process.exit(1)
const card = codeOnly(read(cardPath))

console.log('\n== 2) 资源卡只留输入（2026-11-17 版式）==')
{
  yes(/data-testid="tpl-asset-card"/.test(card), '卡片根节点存在')
  yes(/t\('exampleEditor\.assetCardTitle'\)/.test(card), '标题走 assetCardTitle')
  yes(/t\('exampleEditor\.assetCardSubtitle'\)/.test(card), '副标题走 assetCardSubtitle')
  yes(/t\('exampleEditor\.assetIdLabel'\)/.test(card), '输入框有可见 label')
  yes(/data-testid="tpl-asset-ref-input"/.test(card), '输入框 testid 存在')
  yes(/class="arc-prefix"[^>]*>asset:</.test(card), '输入框内固定 asset: 前缀')
  yes(/\{\{\s*draft\.length\s*\}\}\s*\/\s*128/.test(card), '右侧显示 n / 128 计数')
  yes(/data-testid="tpl-asset-clear"/.test(card) && /emit\('remove'\)/.test(card),
    '清除 × 在输入框内并 emit remove')
  yes(/v-if="!readonly && draft"/.test(card), '清除只在可编辑且非空时出现')
  yes(/data-testid="tpl-asset-pick-btn"/.test(card) && /emit\('pick'\)/.test(card),
    '从资源库选择按钮存在且 emit pick')
  yes(/t\('exampleEditor\.assetPickFromLibrary'\)/.test(card), '选择按钮文案走 assetPickFromLibrary')

  // 用户明确删掉的四类东西：一个都不许回来
  yes(!/asset-thumb|AssetThumb|assetThumbAlt/.test(card), '★卡片里没有缩略图')
  yes(!/assetRefCount|ref_count|assetRefCount/.test(card), '★没有引用数')
  yes(!/el-radio-group|tpl-delivery-group|assetDelivery|deliveryPreview|deliveryDownload/.test(card),
    '★没有下发方式控件')
  yes(!/tpl-pending-asset|tpl-apply-asset|onApplyAsset|pendingAsset|assetApplyHint/.test(card),
    '★没有待应用确认条 / 应用按钮')
  yes(!/arc-error|assetInvalidTitle|assetInvalidHint|assetEmptyTitle|assetManualId|assetRefHelp/.test(card),
    '★没有行内红字 / 错误标题 / 帮助文本 / 空态大卡')
  yes(!/badge|已选择|未填写|格式错误/.test(card), '★没有状态徽标')
}

console.log('\n== 3) 卡片提交、红框与只读 ==')
{
  yes(/parseAssetRef\(/.test(card), '合法性判定复用 parseAssetRef（不自己写正则）')
  yes(/emit\('update:body',\s*value === '' \? '' : `asset:\$\{value\}`\)/.test(card),
    '★提交形态固定为 asset:<value>（空值写空串）')
  yes(/function commitInput\(el: HTMLInputElement\)[\s\S]{0,800}?assetRefInputOf\(el\.value\)[\s\S]{0,300}?emitBody\(normalized\)/.test(card)
      && /function onInput[\s\S]{0,400}?commitInput\(el\)/.test(card),
    '★输入即提交，且输入时先归一（Ctrl/Cmd+S 不触发 blur，等到失焦才剥前缀会存成 asset:asset:123）')
  yes(/function normalizeDraft\(\)[\s\S]{0,200}?assetRefInputOf\(draft\.value\)/.test(card),
    '失焦归一复用同一实现（不在两处各写一份剥前缀）')
  yes(/if \(normalized !== el\.value\) el\.value = normalized/.test(card),
    '★归一结果回写 DOM input（只改 draft 会让显示与正文脱节）')
  yes(/text !== '' && !props\.readonly[\s\S]{0,160}?isAssetRefPrefixed\(next\)[\s\S]{0,200}?emitBody\(text\)/.test(card),
    '★外部回填的脏正文（asset:asset:7 / 夹零宽字符）要回写归一，否则保存的仍是脏串；`text !== \'\'` 与只读短路都必须留在判据里')
  yes(/function syncBodyFromProp\(next: string\): boolean/.test(card)
      && /watch\(\(\) => props\.body, syncBodyFromProp\)/.test(card),
    'watch 与初值归一共用一份实现（不在两处各写一份剥前缀）')
  yes(/canonical !== trimAssetSpace\(next\)/.test(card),
    '★回写判据用后端同口径空白；用 trim() 会把 U+FEFF 当空白吃掉，FEFF 脏串不回写 → /mock 每次 500')
  yes(/onMounted\(\(\) => \{[\s\S]{0,600}?syncBodyFromProp\(props\.body\)/.test(card),
    '★初值也要归一：watch 不覆盖挂载时的脏正文，否则输入框显示 392 而预览报「格式不正确」')
  yes(/const corrected = syncBodyFromProp\(props\.body\)[\s\S]{0,200}?touched\.value = corrected \? false : invalid\.value/.test(card),
    '初值回写成功后不亮红框')
  yes(/@compositionstart="composing = true"/.test(card)
      && /@compositionend="onCompositionEnd"/.test(card)
      && /if \(composing\.value\)/.test(card),
    '★IME 组合期间不归一/不回写（改写 el.value 会中断组合输入）')
  yes(/function onCompositionEnd\(e: CompositionEvent\)[\s\S]{0,300}?commitInput\(e\.target\)/.test(card),
    '★compositionend 必须补提交最终值（部分浏览器之后不再补 input 事件）')
  const commitFn = card.match(/function commitInput\(el: HTMLInputElement\)[\s\S]*?\n\}/)?.[0] ?? ''
  yes(commitFn.length > 0, 'commitInput 可定位（切空会让后面的断言永假）')
  yes(/touched\.value = false/.test(commitFn),
    '★打字清红框发生在 commitInput（别处同串不能替它担保）')
  yes(/function onBlur\(\)[\s\S]{0,200}?touched\.value = true/.test(card)
      && /function onEnter\(\)[\s\S]{0,200}?touched\.value = true/.test(card),
    '失焦/Enter 才定红框')
  yes(/'is-invalid': showInvalid/.test(card), '★非法时只描红边框')
  yes(/:aria-invalid="showInvalid \? 'true' : 'false'"/.test(card), '非法时有 aria-invalid')
  yes(!/type="error"|el-alert|role="alert"/.test(card), '卡片内不渲染任何错误文案块')
  yes(/if \(props\.readonly\) return/.test(card), '只读时 emitBody 直接短路')
  yes(/:readonly="readonly"/.test(card) && /:disabled="readonly"/.test(card),
    '只读时输入框 readonly、选择按钮 disabled')
  yes(/watch\(\s*\(\)\s*=>\s*props\.body/.test(card), '外部正文变化同步进输入框')
  yes(!/\bform\./.test(card), '卡片不直接写父级 form')
}

const edPath = 'src/components/workbench/ExampleEditor.vue'
yes(exists(edPath), 'ExampleEditor.vue 存在')
if (!exists(edPath)) process.exit(1)
const ed = codeOnly(read(edPath))

console.log('\n== 4) ExampleEditor 接线 ==')
{
  yes(/<asset-response-card\s+v-if="isBinaryFormat"/.test(ed), '资源格式渲染卡片')
  yes(/<template-editor\s+v-else/.test(ed), '非资源格式仍渲染 Monaco（v-else 紧邻）')
  yes(/:body="form\.response_body \|\| ''"/.test(ed) && /:ref-state="refState"/.test(ed)
      && /:readonly="readonly"/.test(ed), '卡片只接收正文 / 引用状态 / 只读')
  const cardTags = (ed.match(/<asset-response-card\b/g) || []).length
  const previewTags = (ed.match(/<asset-response-preview\b/g) || []).length
  const bodyBindings = (ed.match(/:body="form\.response_body \|\| ''"/g) || []).length
  const stateBindings = (ed.match(/:ref-state="refState"/g) || []).length
  yes(cardTags === 1 && previewTags === 2
      && bodyBindings === cardTags + previewTags && stateBindings === bodyBindings,
    '★每个卡片/预览实例都接正文与引用状态（删任一处接线，计数就对不上）')
  yes(/@pick="assetPickerVisible = true"/.test(ed) && /@remove="onRemoveAsset"/.test(ed)
      && /@update:body="onResponseBodyChange"/.test(ed), '三个动作都接到父组件')
  yes(!/:pending="pendingAsset"/.test(ed) && !/v-model:delivery/.test(ed)
      && !/@apply="onApplyAsset"/.test(ed), '★旧版 pending / delivery / apply 接线已移除')
  yes(!/function onApplyAsset|function onCancelPendingAsset|pendingAsset\s*=\s*ref/.test(ed),
    '★父组件不再保留待应用状态与处理器')

  // 必须把「成员未回」那个分支单独截出来再判：只在全文里找
  // `if (...undefined) {` 到 `= null` 的距离，会命中后面「id 为空」分支的
  // null（那个分支本来就有），变异掉真正这句时仍然全绿（2026-11-17 实测）。
  const loadRef = ed.match(/(?:async )?function loadReferencedAsset\(\)[\s\S]*?\n\}/)?.[0] ?? ''
  yes(loadRef.length > 0, 'loadReferencedAsset 可定位（切空会让后面的断言永假）')
  const pendingMember = loadRef.match(/if \(isStrictMember\.value === undefined\) \{[\s\S]*?\n  \}/)?.[0] ?? ''
  yes(pendingMember.length > 0, '「成员判定未回」分支可定位')
  yes(/referencedAsset\.value = null/.test(pendingMember)
      && /refState\.value = referencedAssetId\.value != null \? 'loading' : 'idle'/.test(pendingMember),
    '★成员判定未回时清旧资源，并按有无引用区分 loading/idle（清空后不能一直转圈）')
  yes(/const message = [\s\S]{0,160}?await blobErrorTextOf[\s\S]{0,400}?if \(!holder\.isCurrent\(ticket\)\) return/.test(
    codeOnly(read('src/components/workbench/AssetResponsePreview.vue'))),
    '★资源预览组件在异步取文案后复检 ticket（弹窗与响应模板共用这一份实现）')

  const picked = ed.match(/(?:async )?function onAssetPicked\([\s\S]*?\n\}/)?.[0] ?? ''
  yes(picked.length > 0, 'onAssetPicked 可定位（切空会让后面的断言永假）')
  yes(/!isBinaryFormat\.value/.test(picked) && /props\.readonly/.test(picked),
    '★选资源写入前有格式 + 只读两层防御')
  yes(/form\.response_body = `asset:\$\{a\.id\}`/.test(picked),
    '★选资源直接写 asset:<id>（模板字符串钉死）')
  yes(/resetAssetDelivery\(\)/.test(picked), '★换资源时清模板级下发覆盖')

  const bodyChange = ed.match(/(?:async )?function onResponseBodyChange\([\s\S]*?\n\}/)?.[0] ?? ''
  yes(bodyChange.length > 0, 'onResponseBodyChange 可定位')
  yes(/form\.response_body = next/.test(bodyChange) && /resetAssetDelivery\(\)/.test(bodyChange),
    '★正文变化时清模板级下发覆盖（控件不可见后仍会跟着旧资源复活）')

  const remove = ed.match(/(?:async )?function onRemoveAsset\([\s\S]*?\n\}/)?.[0] ?? ''
  yes(remove.length > 0, 'onRemoveAsset 可定位')
  yes(/form\.response_body = ''/.test(remove) && /resetAssetDelivery\(\)/.test(remove),
    '★移除引用同时清正文与下发覆盖')
  yes(/asset_delivery\s*=\s*null/.test(ed), '重置写显式 null（exclude_unset 语义）')

  yes(!/ImagePreviewCard|image-preview-card/.test(ed), '★旧的 ImagePreviewCard 接线已移除')
  yes((ed.match(/<asset-response-preview/g) ?? []).length === 2,
    '★内嵌预览与放大浮层都用新预览组件')
  yes(/<asset-response-preview[\s\S]{0,420}?\n\s*expanded\b/.test(ed),
    '★放大浮层传 expanded')
  yes((ed.match(/@retry="loadReferencedAsset"/g) ?? []).length === 2,
    '两处预览的「重试」都接父级重新取资源')

  yes(/<snippet-menu v-if="!readonly && activeResp === 'b' && !isBinaryFormat"/.test(ed), '资源格式隐藏片段菜单')
  yes(/activeResp === 'b' && !isBinaryFormat[\s\S]{0,300}?functionVisible = true/.test(ed), '资源格式隐藏函数库')
  yes(/activeResp === 'b' && !isBinaryFormat[\s\S]{0,300}?onFormatBody\(\)/.test(ed), '资源格式隐藏格式化')
  yes(/activeResp === 'b' && !isBinaryFormat[\s\S]{0,300}?tpl-expand-btn/.test(ed), '资源格式隐藏放大编辑')
  yes(/activeResp === 'b' && !isBinaryFormat[\s\S]{0,300}?tpl-wrap-btn/.test(ed), '资源格式隐藏换行')
  yes(/activeResp === 'b' && !isBinaryFormat[\s\S]{0,300}?tpl-theme-btn/.test(ed), '资源格式隐藏主题')
}

const previewPath = 'src/components/workbench/AssetResponsePreview.vue'
yes(exists(previewPath), 'AssetResponsePreview.vue 存在')
if (!exists(previewPath)) process.exit(1)
const preview = codeOnly(read(previewPath))

console.log('\n== 5) 响应预览：取字节、格式矩阵、上限 ==')
{
  yes(/fetchAssetBlob\(/.test(preview), '字节来自带 Bearer 的 fetchAssetBlob')
  yes(!/rawUrl\(|exampleImageUrl\(|fetchExampleImage\(/.test(preview),
    '★不直连 /raw，也不走旧的 example image 端点')
  yes(/createObjectUrlHolder/.test(preview) && /holder\.begin\(\)/.test(preview)
      && /holder\.isCurrent\(/.test(preview) && /holder\.release\(\)/.test(preview)
      && /onBeforeUnmount\(/.test(preview),
    'objectURL 生命周期完整（ticket / release / 卸载）')
  yes(/onBeforeUnmount\(\(\) => \{[\s\S]{0,120}?holder\.release\(\)[\s\S]{0,120}?holder\.dispose\(\)/.test(preview),
    '★卸载时 release + dispose 都要调（同串在 reset() 里也有，必须钉在 onBeforeUnmount 内）')
  yes(/assetPreviewKindOf\(/.test(preview), '按 assetPreviewKindOf 分流')
  for (const kind of ['image', 'pdf', 'csv', 'spreadsheet', 'json', 'text', 'none']) {
    yes(new RegExp(`kind === '${kind}'`).test(preview), `有 ${kind} 分支`)
  }
  yes(/await import\('read-excel-file\/browser'\)/.test(preview),
    '★xlsx 解析器是动态 import（不进首屏包）')
  yes(!/^import .*read-excel-file/m.test(preview), 'xlsx 解析器没有静态导入')
  yes(/parseCsvPreview\(/.test(preview) && /normalizeSpreadsheetRows\(/.test(preview),
    '★CSV / 工作表都走统一的截断函数')
  yes(/csvDelimiterOf\(asset\.mime, asset\.filename\)/.test(preview),
    '★TSV 按制表符切列（判定成表格却按逗号切会塌成一列）')
  yes(/v-for="\(cell, i\) in csv\.rows\[0\]"[\s\S]{0,160}?\{\{\s*cell \|\| i \+ 1\s*\}\}/.test(preview),
    '★CSV 首行作为表头渲染（与界面提示同一口径）')
  yes(/v-for="\(row, ri\) in csv\.rows\.slice\(1\)"/.test(preview)
      && /\{\{\s*ri \+ 2\s*\}\}/.test(preview),
    '★表头行不重复当数据行，且行号保留原文行号')
  yes(/phase === 'parse'/.test(preview),
    '★Excel 解析失败与取字节失败分开报（404 不能说成文件损坏）')
  yes(/csvView === 'table'/.test(preview) && /csvView = 'raw'/.test(preview),
    'CSV 有表格 ⇄ 原文切换')
  yes(/sheetIndex/.test(preview) && /role="tablist"/.test(preview), 'Excel 有工作表页签')
  yes(/downloadFilenameOf\(/.test(preview) && /triggerDownload\(/.test(preview),
    '下载复用 downloadFilenameOf + 本地 blob')
  yes(/expanded/.test(preview), '支持放大尺寸')
  yes(!/v-html/.test(preview), '★wrapper 不直接使用 v-html（文本行经 JsonTreeView 的 v-html，转义由 highlight-escape.test.mts 守护）')
  yes(/asset\.kind !== 'upload'/.test(preview), 'URL 型不取字节')
  yes(/if \(props\.asset\?\.kind === 'url'\) return t\('exampleEditor\.assetPreviewExternal'\)/.test(preview),
    'URL 型标签直接说「外部链接」（不再 tag=文件 + meta=外部链接 重复）')
  yes(/externalHref/.test(preview)
      && /parsed\.protocol === 'http:' \|\| parsed\.protocol === 'https:'/.test(preview),
    '★外链只有 http(s) 才渲染成 href（javascript: 不成为可点击链接）')
  yes(/refState === 'loading'/.test(preview) && /refState === 'restricted'/.test(preview)
      && /refState === 'error'/.test(preview) && /!asset/.test(preview),
    '加载 / 仅成员 / 读取失败 / 资源不存在各有分支')
  yes(/<img[\s\S]{0,200}?:src="objectUrl"/.test(preview)
      && /<iframe[\s\S]{0,200}?:src="objectUrl"/.test(preview),
    '★图片/PDF 只渲染 objectURL（退回直连 /raw 会 401）')
  yes(/const invalid = computed\([\s\S]{0,200}?parseAssetRef\(props\.body\)/.test(preview),
    '非法判定复用 parseAssetRef（不自己写第二份正则）')
  yes(/data\.slice\(0, TEXT_PREVIEW_BYTES\)/.test(preview),
    '★文本只取前 TEXT_PREVIEW_BYTES（全量塞进 pre 会卡死主线程）')
  yes(/const message = [\s\S]{0,500}?await blobErrorTextOf[\s\S]{0,500}?if \(!holder\.isCurrent\(ticket\)\) return/.test(preview),
    '★异步取错误文案后复检 ticket（旧错误不能盖住新资源）')
}

console.log('\n== 6) 预览是错误文案的唯一出口 ==')
{
  yes(/id="asset-preview-error"/.test(preview), '非法 ID 的错误块有 id（输入框 aria-errormessage 指向它）')
  for (const key of [
    'assetPreviewEmptyTitle', 'assetPreviewInvalidTitle', 'assetPreviewInvalidIdHint',
    'assetPreviewInvalidShapeHint', 'assetPreviewRestrictedHint', 'assetPreviewErrorTitle',
    'assetPreviewMissingTitle', 'assetPreviewXlsxFailed',
  ]) {
    yes(new RegExp(`t\\('exampleEditor\\.${key}'`).test(preview), `预览使用 ${key}`)
  }
}

const pkg = read('package.json')
console.log('\n== 7) 守卫已注册与依赖声明 ==')
{
  yes(pkg.includes('scripts/asset-response-card.test.mts'), 'asset-response-card.test.mts 已进 test 链')
  yes(pkg.includes('scripts/asset-preview.test.mts'), 'asset-preview.test.mts 已进 test 链')
  const pkgJson = JSON.parse(pkg)
  yes(/^9\.\d+\.\d+$/.test(pkgJson.dependencies['read-excel-file'] ?? ''),
    'read-excel-file 是精确版本依赖（无 ^ / ~ 漂移）')
}

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails > 0) {
  console.error('有断言失败')
  process.exit(1)
}
console.log('全部通过')
