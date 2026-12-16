<!--
  资源响应预览：资源格式下替代 ImagePreviewCard。
  三条口径，改之前先读：
  1. **回显跟着正文走**：资源行由父组件按 `parseAssetRef(body)` 取回
  （`asset` + `refState`），本组件只负责取字节与按格式渲染。未保存的正文
  改动也能预览 —— 不再有 ImagePreviewCard 的「保存后才能看」。
  2. **错误只在这里说**：资源卡只描红边框；非法 ID / 资源不存在 / 读取失败 /
  仅成员可见 的完整原因全部由本组件承担。空正文不报错，只说「还没有引用」。
  3. **字节只走 fetchAssetBlob**：`/raw` 需要 Bearer，`<img src>` / `<iframe src>`
  直接拼地址会 401。PDF 用本地 blob 交给浏览器内置阅读器；后端对非位图
  强制 attachment 的 XSS 不变量不因此放宽（Content-Disposition 不参与 blob 渲染）。
  支持：图片 / PDF / 文本 / JSON / CSV（表格 ⇄ 原文）/ XLSX（工作表页签 + 表格）/
  其它二进制（元信息 + 下载）。表格与文本都有行/列/字节上限，超出时明确提示。
-->
<template>
  <div class="arp" :class="{ 'arp--expanded': expanded }">
    <!-- 空正文：不报错 -->
    <div v-if="bodyEmpty" class="arp-state" data-testid="asset-preview-empty">
      <svg class="arp-state-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor"
           stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <rect x="3" y="4" width="18" height="16" rx="2" />
        <path d="m3 15 5-4 4 3 3-2 6 5" />
        <circle cx="8.5" cy="9" r="1.5" />
      </svg>
      <strong>{{ t('exampleEditor.assetPreviewEmptyTitle') }}</strong>
      <p>{{ t('exampleEditor.assetPreviewEmptyHint') }}</p>
    </div>

    <!-- 非法正文：卡片只描红，这里解释原因 -->
    <div v-else-if="invalid" id="asset-preview-error" class="arp-state arp-state--error"
         role="alert" data-testid="asset-preview-invalid">
      <strong>{{ t('exampleEditor.assetPreviewInvalidTitle') }}</strong>
      <p>{{ invalidHint }}</p>
    </div>

    <!-- 等父级把资源行取回来 -->
    <div v-else-if="refState === 'loading' || refState === 'idle'"
         class="arp-state arp-loading" aria-live="polite">
      <div class="arp-skeleton" />
      <div class="arp-skeleton" />
      <div class="arp-skeleton arp-skeleton--short" />
      <p>{{ t('exampleEditor.assetStatusLoading') }}</p>
    </div>

    <div v-else-if="refState === 'restricted'" class="arp-state arp-state--error"
         role="status" data-testid="asset-preview-restricted">
      <strong>{{ t('exampleEditor.assetMemberOnly') }}</strong>
      <p>{{ t('exampleEditor.assetPreviewRestrictedHint') }}</p>
    </div>

    <div v-else-if="refState === 'error'" class="arp-state arp-state--error"
         role="alert" data-testid="asset-preview-ref-error">
      <strong>{{ t('exampleEditor.assetPreviewErrorTitle') }}</strong>
      <p>{{ t('exampleEditor.assetPreviewRefErrorHint') }}</p>
      <button type="button" class="arp-btn" @click="emit('retry')">
        {{ t('common.action.retry') }}
      </button>
    </div>

    <div v-else-if="!asset" class="arp-state arp-state--error"
         role="alert" data-testid="asset-preview-missing" :title="refId ?? ''">
      <strong>{{ t('exampleEditor.assetPreviewMissingTitle', { id: shortId(refId) }) }}</strong>
      <p>{{ t('exampleEditor.assetPreviewMissingHint') }}</p>
    </div>

    <template v-else>
      <header class="arp-head">
        <strong class="arp-name" :title="asset.name">{{ asset.name }}</strong>
        <span class="arp-tag">{{ kindLabel }}</span>
        <span class="arp-meta" :title="asset.mime">{{ metaText }}</span>
        <PreviewActions
          v-if="showActions !== false"
          variant="dark"
          :can-download="asset.kind === 'upload' && kind !== 'pdf'"
          :download-disabled="downloading"
          :open-tab-href="headOpenTabHref"
          :fullscreen="fullscreen"
          :show-fullscreen="showFullscreen"
          @download="download"
          @toggle-fullscreen="emit('toggle-fullscreen')"
        />
      </header>

      <div class="arp-body">
        <!-- URL 型：平台不代抓，只给指针 -->
        <div v-if="asset.kind === 'url'" class="arp-url">
          <p>{{ t('exampleEditor.assetPreviewExternalHint') }}</p>
          <a v-if="externalHref" :href="externalHref" target="_blank" rel="noopener noreferrer">
            {{ externalHref }}
          </a>
          <p v-else class="arp-state--error">{{ t('exampleEditor.assetPreviewNoUrl') }}</p>
        </div>

        <!-- 不可内联的类型（docx / zip 等）：不发全量请求 -->
        <div v-else-if="kind === 'none'" class="arp-binary">
          <svg class="arp-file-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor"
               stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z" />
            <path d="M14 3v6h6" />
          </svg>
          <strong>{{ asset.filename || asset.name }}</strong>
          <p>{{ t('assets.previewUnsupported') }}</p>
        </div>

        <div v-else-if="loading" class="arp-loading">
          <div class="arp-skeleton" />
          <div class="arp-skeleton" />
          <div class="arp-skeleton arp-skeleton--short" />
          <p>{{ t('exampleEditor.assetPreviewLoading') }}</p>
        </div>

        <div v-else-if="loadError" class="arp-state arp-state--error"
             role="alert" data-testid="asset-preview-load-error">
          <strong>{{ t('exampleEditor.assetPreviewErrorTitle') }}</strong>
          <p>{{ loadError }}</p>
          <button type="button" class="arp-btn" @click="retryToken += 1">
            {{ t('common.action.retry') }}
          </button>
        </div>

        <template v-else-if="kind === 'image' || kind === 'pdf'">
          <img
            v-if="kind === 'image' && objectUrl" class="arp-image"
            :src="objectUrl" :alt="asset.name"
          >
          <div v-else-if="kind === 'pdf' && objectUrl" class="arp-pdf-wrap">
            <iframe class="arp-pdf" :src="objectUrl" :title="asset.name" />
          </div>
        </template>

        <template v-else-if="kind === 'csv'">
          <div class="arp-table-tools">
            <div class="arp-seg" role="group" :aria-label="t('exampleEditor.assetPreviewCsvView')">
              <button type="button" :class="{ 'is-on': csvView === 'table' }"
                      :aria-pressed="csvView === 'table'" @click="csvView = 'table'">
                {{ t('exampleEditor.assetPreviewTable') }}
              </button>
              <button type="button" :class="{ 'is-on': csvView === 'raw' }"
                      :aria-pressed="csvView === 'raw'" @click="csvView = 'raw'">
                {{ t('exampleEditor.assetPreviewRaw') }}
              </button>
            </div>
            <span class="arp-hint">{{ t('exampleEditor.assetPreviewFirstRowHeader') }}</span>
          </div>
          <div v-if="csvView === 'table'" class="arp-table-scroll">
            <table v-if="csv.rows.length" class="arp-table">
              <thead>
                <tr>
                  <th class="arp-rownum" scope="col">#</th>
                  <th v-for="(cell, i) in csv.rows[0]" :key="'h' + i" scope="col" :title="cell">
                    {{ cell || i + 1 }}
                  </th>
                </tr>
              </thead>
              <tbody>
                <!-- 与「首行作为表头」的提示同一口径：表头行不再重复当数据行。
                     行号从 2 起，保留原文行号，用户拿它对得上文件里的行。 -->
                <tr v-for="(row, ri) in csv.rows.slice(1)" :key="'r' + ri">
                  <th class="arp-rownum" scope="row">{{ ri + 2 }}</th>
                  <td v-for="(cell, ci) in row" :key="'c' + ci" :title="cell">{{ cell }}</td>
                </tr>
              </tbody>
            </table>
            <p v-else class="arp-empty">{{ t('common.state.empty') }}</p>
          </div>
          <pre v-else class="arp-pre">{{ text?.text }}</pre>
        </template>

        <template v-else-if="kind === 'spreadsheet'">
          <div v-if="sheets.length > 1" class="arp-sheets" role="tablist">
            <button
              v-for="(sheet, i) in sheets" :key="'s' + i" type="button" role="tab"
              :class="{ 'is-on': i === sheetIndex }" :aria-selected="i === sheetIndex"
              @click="sheetIndex = i"
            >{{ sheet.name }}</button>
          </div>
          <div class="arp-table-scroll">
            <table v-if="activeSheet && activeSheet.rows.length" class="arp-table">
              <thead>
                <tr>
                  <th class="arp-rownum" scope="col">#</th>
                  <th v-for="(_, i) in activeSheet.rows[0]" :key="'h' + i" scope="col">{{ i + 1 }}</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="(row, ri) in activeSheet.rows" :key="'r' + ri">
                  <th class="arp-rownum" scope="row">{{ ri + 1 }}</th>
                  <td v-for="(cell, ci) in row" :key="'c' + ci" :title="cell">{{ cell }}</td>
                </tr>
              </tbody>
            </table>
            <p v-else class="arp-empty">{{ t('common.state.empty') }}</p>
          </div>
        </template>

        <body-preview-box
          v-else-if="kind === 'json'"
          :text="text?.text || ''" format="json" :max-height="textMaxHeight"
        />
        <body-preview-box
          v-else-if="kind === 'text'"
          :text="text?.text || ''" format="text" :max-height="textMaxHeight"
        />
      </div>

      <p v-if="footNote" class="arp-foot-note">{{ footNote }}</p>
    </template>
  </div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { fetchAssetBlob, formatBytes, type Asset } from '@/api/assets'
import BodyPreviewBox from '@/components/common/BodyPreviewBox.vue'
import PreviewActions from '@/components/common/PreviewActions.vue'
import {
  createObjectUrlHolder,
  blobErrorTextOf,
  parseAssetRef,
} from '@/utils/assetLibrary'
import {
  TEXT_PREVIEW_BYTES,
  assetPreviewKindOf,
  csvDelimiterOf,
  decodeTextPreview,
  downloadFilenameOf,
  normalizeSpreadsheetRows,
  parseCsvPreview,
  type CsvPreview,
  type TextPreview,
} from '@/utils/assetPreview'
import { detailToUserText } from '@/utils/errorText'
import { shortId } from '@/utils/shortId'

type RefState = 'idle' | 'loading' | 'ready' | 'error' | 'restricted'

/** 预览路由的唯一判据在这里；父组件传当前解析结果，避免两处各解析一遍。 */
const props = withDefaults(defineProps<{
  projectId: string
  body: string
  refId: string | null
  asset: Asset | null
  refState: RefState
  /** 放大浮层里用大尺寸（同一组件两处渲染，不再重复实现一套预览）。 */
  expanded?: boolean
  /** 外层弹窗当前是否全屏；show-fullscreen=true 时头部渲染切换按钮。 */
  fullscreen?: boolean
  showFullscreen?: boolean
  /**
   * 是否渲染头部动作组（下载 / 新标签打开 / 全屏）。
   * 默认渲染（弹窗需要）；内嵌预览显式传 false —— 它只有一两百像素高，
   * 再塞一排图标会和卡片头的来源/放大按钮分成两行。
   */
  showActions?: boolean
}>(), {
  // 可选 boolean prop 缺省时 Vue 会按 Boolean 转成 false（不是 undefined），
  // 必须显式给 true，否则不传该 prop 的弹窗/内嵌预览会把「新标签打开/全屏」一起吞掉。
  showActions: true,
})

const emit = defineEmits<{
  (e: 'retry'): void
  (e: 'toggle-fullscreen'): void
  /** 头部「新标签打开」的 URL 变化：内嵌预览把它交给卡片头动作行，避免多占一行。 */
  (e: 'open-tab-url', url: string): void
}>()
const { t } = useI18n()

const bodyEmpty = computed(() => parseAssetRef(props.body).kind === 'empty')
const invalid = computed(() => {
  const p = parseAssetRef(props.body)
  return p.kind === 'bad-id' || p.kind === 'bad-shape'
})
const invalidHint = computed(() => {
  const p = parseAssetRef(props.body)
  return p.kind === 'bad-id'
    ? t('exampleEditor.assetPreviewInvalidIdHint')
    : t('exampleEditor.assetPreviewInvalidShapeHint')
})

const kind = computed(() => assetPreviewKindOf(props.asset?.mime, props.asset?.filename))
const kindLabel = computed(() => {
  // URL 型没有可渲染的字节，标签说「外部链接」比说图片/文件更准确；
  // 否则会出现 tag=文件 + meta=外部链接 的重复。
  if (props.asset?.kind === 'url') return t('exampleEditor.assetPreviewExternal')
  const map: Record<string, string> = {
    image: t('exampleEditor.assetPreviewKindImage'),
    pdf: t('exampleEditor.assetPreviewKindPdf'),
    csv: t('exampleEditor.assetPreviewKindCsv'),
    json: t('exampleEditor.assetPreviewKindJson'),
    spreadsheet: t('exampleEditor.assetPreviewKindSheet'),
    text: t('exampleEditor.assetPreviewKindText'),
    none: t('exampleEditor.assetPreviewKindFile'),
  }
  return map[kind.value] || t('exampleEditor.assetPreviewKindFile')
})
const metaText = computed(() => {
  const a = props.asset
  if (!a) return ''
  // URL 型的「外部链接」已在 tag 里，不再重复一遍。
  if (a.kind === 'url') return ''
  const parts: string[] = [a.mime || kindLabel.value, formatBytes(a.size_bytes)]
  if (a.width && a.height) parts.unshift(`${a.width}×${a.height}`)
  return parts.join(' · ')
})

/**
 * 外链只允许 http(s) 才渲染成 <a href>。
 *
 * 后端建 URL 型资源时已经只收 http/https（白名单），这里是渲染侧的兜底：
 * 手工改库 / 未来契约回退产出的 `javascript:` 地址一旦进 href，点击就是
 * 在平台域名下执行脚本（存储型 XSS）。判据与 mock 端点的 SSRF 白名单同形。
 */
const externalHref = computed(() => {
  const raw = props.asset?.url ?? ''
  try {
    const parsed = new URL(raw)
    return parsed.protocol === 'http:' || parsed.protocol === 'https:' ? raw : ''
  } catch {
    return ''
  }
})

const holder = createObjectUrlHolder({
  createUrl: (b: Blob) => URL.createObjectURL(b),
  revokeUrl: (u: string) => URL.revokeObjectURL(u),
})
const loading = ref(false)
const loadError = ref('')
const objectUrl = ref('')
/** 头部「新标签打开」：PDF/图片用已取回的 objectURL，外链型用原 URL。 */
const headOpenTabHref = computed(() => {
  if (props.asset?.kind === 'url') return externalHref.value
  if ((kind.value === 'pdf' || kind.value === 'image') && objectUrl.value) {
    return objectUrl.value
  }
  return ''
})
watch(headOpenTabHref, (url) => emit('open-tab-url', url), { immediate: true })
const text = ref<TextPreview | null>(null)
const csv = ref<CsvPreview>({ rows: [], truncated: false })
const sheets = ref<{ name: string; rows: string[][]; truncated: boolean }[]>([])
const sheetIndex = ref(0)
const csvView = ref<'table' | 'raw'>('table')
const downloading = ref(false)
const retryToken = ref(0)
/** 已下载的完整字节：下载按钮复用它，避免图片/PDF 被点一次下载就重下一遍。 */
const fullBlob = ref<Blob | null>(null)

const activeSheet = computed(() => sheets.value[sheetIndex.value] ?? null)
const textMaxHeight = computed(() => (props.expanded ? '70vh' : '320px'))
const tableTruncated = computed(() => {
  if (kind.value === 'csv') return csv.value.truncated
  return !!activeSheet.value?.truncated
})
const footNote = computed(() => {
  if (kind.value === 'csv' || kind.value === 'spreadsheet') {
    if (tableTruncated.value) {
      return t('exampleEditor.assetPreviewTableTruncated', {
        rows: kind.value === 'csv' ? csv.value.rows.length : (activeSheet.value?.rows.length ?? 0),
      })
    }
    if (text.value?.truncated) {
      return t('exampleEditor.assetPreviewTextTruncated', {
        shown: formatBytes(text.value.shownBytes),
        total: formatBytes(text.value.totalBytes),
      })
    }
    return ''
  }
  return text.value?.truncated
    ? t('exampleEditor.assetPreviewTextTruncated', {
        shown: formatBytes(text.value.shownBytes),
        total: formatBytes(text.value.totalBytes),
      })
    : ''
})

function reset() {
  holder.release()
  objectUrl.value = ''
  text.value = null
  csv.value = { rows: [], truncated: false }
  sheets.value = []
  sheetIndex.value = 0
  fullBlob.value = null
  loadError.value = ''
  loading.value = false
}

const BYTE_KINDS = new Set(['image', 'pdf', 'text', 'json', 'csv', 'spreadsheet'])

async function load() {
  const asset = props.asset
  reset()
  if (!asset) return
  if (asset.kind !== 'upload') return
  if (props.refState !== 'ready') return
  if (!BYTE_KINDS.has(kind.value)) return
  const ticket = holder.begin()
  loading.value = true
  /** 失败的阶段：取字节 vs 本地解析。两者要分开报，否则 404 会被说成「Excel 损坏」。 */
  let phase: 'fetch' | 'parse' = 'fetch'
  try {
    const { data } = await fetchAssetBlob(props.projectId, asset.id)
    if (!holder.isCurrent(ticket)) return
    phase = 'parse'
    fullBlob.value = data
    if (kind.value === 'image' || kind.value === 'pdf') {
      objectUrl.value = holder.adopt(ticket, data)
    } else if (kind.value === 'text' || kind.value === 'json' || kind.value === 'csv') {
      const head = new Uint8Array(await data.slice(0, TEXT_PREVIEW_BYTES).arrayBuffer())
      if (!holder.isCurrent(ticket)) return
      text.value = decodeTextPreview(head, data.size)
      if (kind.value === 'csv') {
        // .tsv 必须按制表符切；只按扩展名判表格却不传分隔符会塌成一列。
        csv.value = parseCsvPreview(text.value.text, {
          delimiter: csvDelimiterOf(asset.mime, asset.filename),
        })
      }
    } else if (kind.value === 'spreadsheet') {
      // 懒加载：SheetJS 一类解析器只在真的打开 Excel 预览时才进包。
      const mod = await import('read-excel-file/browser')
      const parsed = await mod.default(data)
      if (!holder.isCurrent(ticket)) return
      const list: { name: string; rows: string[][]; truncated: boolean }[] = []
      for (const entry of parsed.slice(0, 12)) {
        const rows = normalizeSpreadsheetRows(entry.data)
        list.push({ name: entry.sheet, rows: rows.rows, truncated: rows.truncated })
      }
      sheets.value = list
    }
    if (!holder.isCurrent(ticket)) return
    loading.value = false
  } catch (e) {
    if (!holder.isCurrent(ticket)) return
    const message = kind.value === 'spreadsheet' && phase === 'parse'
      ? t('exampleEditor.assetPreviewXlsxFailed')
      : await blobErrorTextOf(e, t('exampleEditor.assetPreviewErrorTitle'), detailToUserText)
    // 取错误文案也是异步的（可能要读 422 detail）：await 期间用户可能已经
    // 换到另一个资源。旧请求的失败不能写进新资源的 loadError —— 模板里
    // loadError 分支先于内容分支渲染，会把新资源的预览整个遮住。
    if (!holder.isCurrent(ticket)) return
    loadError.value = message
    loading.value = false
  }
}

watch(
  () => [props.asset?.id, props.refState, kind.value, retryToken.value] as const,
  () => { void load() },
  { immediate: true },
)

function triggerDownload(blob: Blob, filename: string) {
  const url = URL.createObjectURL(blob)
  try {
    const a = document.createElement('a')
    a.href = url
    a.download = filename
    a.rel = 'noopener'
    document.body.appendChild(a)
    a.click()
    a.remove()
  } finally {
    // 同步 revoke 在部分浏览器会让下载拿不到字节
    setTimeout(() => URL.revokeObjectURL(url), 0)
  }
}

async function download() {
  const asset = props.asset
  if (!asset || asset.kind !== 'upload' || downloading.value) return
  downloading.value = true
  try {
    const blob = fullBlob.value ?? (await fetchAssetBlob(props.projectId, asset.id)).data
    triggerDownload(blob, downloadFilenameOf(asset))
  } catch (e) {
    ElMessage.error(await blobErrorTextOf(e, t('assets.downloadFailed'), detailToUserText))
  } finally {
    downloading.value = false
  }
}

onBeforeUnmount(() => {
  emit('open-tab-url', '')
  holder.release()
  holder.dispose()
})
</script>

<style scoped>
.arp {
  display: flex;
  flex-direction: column;
  gap: 10px;
  /*
   * 不设 min-height：内嵌预览区由父级 flex 分配高度（短视口只有 ~70px）。
   * 原先的 170px 下限会让 .arp 撑破 .preview-output（overflow:hidden），
   * 空态说明文字被整段裁掉。
   */
  min-height: 0;
  height: 100%;
  min-width: 0;
  color: var(--code-text);
}
.arp--expanded { min-height: 60vh; }

.arp-head {
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: 30px;
  min-width: 0;
  /*
   * PDF 阅读器/内嵌预览自带工具栏时，头部动作必须保持单行：
   * 名称与 meta 允许省略，不能被动作组挤到第二行。
   */
  flex-wrap: nowrap;
}
.arp-name {
  flex: 0 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 13px;
  font-weight: 600;
}
.arp-tag {
  flex: 0 0 auto;
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--code-bg-chip);
  color: var(--code-text-secondary);
  font-size: 11px;
}
.arp-meta {
  flex: 0 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--code-text-secondary);
  font-family: ui-monospace, monospace;
  font-size: 11px;
}
/*
 * ⚠️ 必须用 `.arp-btn.arp-btn--head` 双类：同特异度的 `.arp-btn`
 * （源顺序在后）会把 padding 覆盖回 `0 10px`，28px 按钮的内容盒只剩
 * 8px，16px 图标横向溢出、贴住边框。
 */
.arp-btn.arp-btn--head {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  margin-left: auto;
  width: 28px;
  height: 28px;
  padding: 0;
  line-height: 0;
}
.arp-btn--head svg { width: 16px; height: 16px; }

.arp-body {
  display: flex;
  flex: 1 1 auto;
  flex-direction: column;
  gap: 8px;
  min-height: 0;
  min-width: 0;
}

.arp-state {
  display: flex;
  flex: 1 1 auto;
  flex-direction: column;
  align-items: center;
  /* safe center：内容放得下时垂直居中；高于容器时退化为顶部对齐，
     配合 overflow-y 保证极端矮视口也能从头读完整段说明（纯 center
     会把上半段顶进不可达区）。不支持 safe 的浏览器退回 center。 */
  justify-content: center;
  justify-content: safe center;
  gap: 6px;
  padding: 24px 16px;
  min-height: 0;
  overflow-y: auto;
  text-align: center;
  color: var(--code-text-secondary);
}
.arp-state strong { color: var(--code-text); font-size: 13px; }
.arp-state p { margin: 0; max-width: 420px; font-size: 12px; line-height: 1.6; }
.arp-state--error strong { color: var(--el-color-danger); }
.arp-state-icon { width: 34px; height: 34px; opacity: .55; }

.arp-loading {
  display: flex;
  flex: 1 1 auto;
  flex-direction: column;
  gap: 8px;
  justify-content: center;
  padding: 12px 2px;
  color: var(--code-text-secondary);
  font-size: 12px;
}
.arp-skeleton {
  height: 12px;
  border-radius: 4px;
  background: var(--code-bg-chip);
  animation: arp-pulse 1.2s ease-in-out infinite;
}
.arp-skeleton--short { width: 55%; }
@keyframes arp-pulse { 50% { opacity: .45; } }

.arp-btn {
  align-self: flex-start;
  height: 28px;
  padding: 0 10px;
  border: 1px solid var(--code-border);
  border-radius: var(--mp-radius-md);
  background: var(--code-bg);
  color: var(--code-text);
  font-size: 12px;
  cursor: pointer;
}
/* 本地样式守卫禁结构伪类：禁用态用同特异度的后置规则压回底色。 */
.arp-btn:hover { background: var(--code-bg-chip); }
.arp-btn:disabled { opacity: .55; cursor: not-allowed; background: var(--code-bg); }

.arp-image {
  display: block;
  max-width: 100%;
  max-height: 340px;
  margin: 0 auto;
  object-fit: contain;
  border: 1px solid var(--code-border);
  border-radius: 6px;
  background: var(--code-bg);
}
.arp--expanded .arp-image { max-height: calc(78vh - 120px); }

.arp-pdf-wrap { display: flex; flex-direction: column; gap: 6px; min-height: 0; }
.arp-pdf {
  width: 100%;
  height: 420px;
  border: 1px solid var(--code-border);
  border-radius: 6px;
  /* iframe 的 PDF 阅读器自己铺底；外层跟随主题，深色下不闪白。 */
  background: var(--code-bg);
}
.arp--expanded .arp-pdf { height: 72vh; }
.arp-open-tab {
  align-self: flex-end;
  color: var(--el-color-primary);
  font-size: 11px;
  text-decoration: none;
}

.arp-url {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 14px;
  border: 1px dashed var(--code-border);
  border-radius: 6px;
  font-size: 12px;
  overflow-wrap: anywhere;
}
.arp-url p { margin: 0; color: var(--code-text-secondary); }
.arp-url a { color: var(--el-color-primary); }

.arp-binary {
  display: flex;
  flex: 1 1 auto;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 28px 16px;
  text-align: center;
  color: var(--code-text-secondary);
}
.arp-binary strong { color: var(--code-text); font-size: 13px; overflow-wrap: anywhere; }
.arp-binary p { margin: 0; font-size: 12px; }
.arp-file-icon { width: 42px; height: 42px; opacity: .55; }

.arp-table-tools {
  display: flex;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
.arp-seg {
  display: inline-flex;
  padding: 2px;
  border: 1px solid var(--code-border);
  border-radius: 6px;
  background: var(--code-bg);
}
.arp-seg button {
  height: 24px;
  padding: 0 10px;
  border: 0;
  border-radius: 4px;
  background: transparent;
  color: var(--code-text-secondary);
  font-size: 11.5px;
  cursor: pointer;
}
.arp-seg button.is-on {
  background: var(--code-bg-chip);
  color: var(--code-text);
}
.arp-hint { color: var(--code-text-secondary); font-size: 11px; }

.arp-sheets {
  display: flex;
  gap: 2px;
  overflow-x: auto;
  border-bottom: 1px solid var(--code-border);
}
.arp-sheets button {
  flex: 0 0 auto;
  height: 28px;
  padding: 0 10px;
  border: 0;
  border-bottom: 2px solid transparent;
  background: transparent;
  color: var(--code-text-secondary);
  font-size: 12px;
  cursor: pointer;
}
.arp-sheets button.is-on {
  border-bottom-color: var(--el-color-primary);
  color: var(--code-text);
}

.arp-table-scroll {
  flex: 1 1 auto;
  min-height: 0;
  max-height: 320px;
  overflow: auto;
  border: 1px solid var(--code-border);
  border-radius: 6px;
}
.arp--expanded .arp-table-scroll { max-height: 68vh; }
.arp-table {
  border-collapse: collapse;
  min-width: 100%;
  font-size: 12px;
  font-variant-numeric: tabular-nums;
}
.arp-table th,
.arp-table td {
  max-width: 280px;
  padding: 5px 9px;
  border-bottom: 1px solid var(--code-border);
  border-right: 1px solid var(--code-border);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  text-align: left;
}
.arp-table thead th {
  position: sticky;
  top: 0;
  z-index: 1;
  background: var(--code-bg-chip);
  color: var(--code-text-secondary);
  font-weight: 500;
}
.arp-table tbody th { color: var(--code-text-secondary); font-weight: 400; }
.arp-rownum {
  position: sticky;
  left: 0;
  z-index: 2;
  min-width: 36px;
  background: var(--code-bg-soft);
  text-align: right;
  font-family: ui-monospace, monospace;
}
.arp-table thead .arp-rownum { z-index: 3; background: var(--code-bg-chip); }
.arp-empty { margin: 0; padding: 18px; color: var(--code-text-secondary); font-size: 12px; }

.arp-pre {
  flex: 1 1 auto;
  min-height: 0;
  max-height: 320px;
  margin: 0;
  padding: 10px 12px;
  overflow: auto;
  border: 1px solid var(--code-border);
  border-radius: 6px;
  background: var(--code-bg-soft);
  color: var(--code-text);
  font-family: ui-monospace, monospace;
  font-size: 12px;
  line-height: 1.55;
  white-space: pre;
}
.arp--expanded .arp-pre { max-height: 68vh; }

.arp-foot-note {
  flex: 0 0 auto;
  margin: 0;
  color: var(--code-text-secondary);
  font-size: 11px;
}
</style>
