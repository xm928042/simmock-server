<!--
  gRPC `.proto` 文件选择与动态裁剪下载弹窗：
    - 复用需要 Bearer 鉴权与 Viewer+ 权限的 listAssets / listApis / fetchAssetBlob；
    - 支持「文件 → 单个 gRPC 接口」两级勾选（公共依赖文件保留整文件勾选）；
    - 同一个 `.proto` 仅勾选部分接口时，通过 pruneProtoSource 动态裁剪仅保留所选 RPC；
    - 勾选全部接口（或公共依赖整文件）时保留原始字节；
    - 单文件与批量下载均自动解析顶层 `import` 并将本地依赖内联到对应 `.proto`（免配置 import path）；
    - 无法安全内联的文件保留原始 `import`，在浏览器端带顶层根目录打包为标准 STORE ZIP 下载。
-->
<template>
  <el-dialog
    :model-value="visible"
    :title="t('protocol.protoDownloadTitle')"
    width="640px"
    class="proto-dl-dialog"
    append-to-body
    destroy-on-close
    @update:model-value="emit('update:visible', Boolean($event))"
  >
    <p class="pdd-subtitle">{{ t('protocol.protoDownloadSubtitle') }}</p>

    <div v-if="!loading && entries.length > 0" class="pdd-toolbar">
      <el-checkbox
        :model-value="allVisibleSelected"
        :indeterminate="someVisibleSelected"
        :disabled="filteredEntries.length === 0 || downloading"
        @change="onToggleSelectAll"
      >
        {{ t('protocol.protoDownloadSelectAll') }}
      </el-checkbox>
      <span class="pdd-count">{{ selectionCountLabel }}</span>
      <el-input
        v-model="keyword"
        size="small"
        clearable
        class="pdd-search"
        :prefix-icon="Search"
        :placeholder="t('protocol.protoDownloadSearchPlaceholder')"
        :aria-label="t('protocol.protoDownloadSearchPlaceholder')"
      />
    </div>

    <div v-if="loading" class="pdd-state">
      {{ t('protocol.grpcProtoAssetLoading') }}
    </div>

    <div v-else-if="entries.length === 0" class="pdd-empty">
      <p class="pdd-empty-text">{{ t('protocol.protoDownloadEmpty') }}</p>
      <el-button
        size="small"
        type="primary"
        plain
        :icon="Upload"
        :disabled="!projectId"
        @click="goAssets"
      >
        {{ t('protocol.grpcProtoAssetEmptyAction') }}
      </el-button>
    </div>

    <div v-else-if="filteredEntries.length === 0" class="pdd-state">
      {{ t('protocol.protoDownloadNoMatch') }}
    </div>

    <ul v-else class="pdd-list">
      <li
        v-for="item in filteredEntries"
        :key="item.asset.id"
        class="pdd-row"
        :class="{
          'is-selected': isEntryPartiallyOrFullySelected(item),
          'is-auto-dep': !isEntryPartiallyOrFullySelected(item) && fallbackDepIdSet.has(item.asset.id),
        }"
      >
        <div class="pdd-row-main">
          <el-checkbox
            :model-value="isEntryFullySelected(item)"
            :indeterminate="isEntryIndeterminate(item)"
            :disabled="downloading"
            @change="(val: unknown) => onToggleFile(item, Boolean(val))"
          />
          <div class="pdd-file-meta">
            <div class="pdd-file-head">
              <span class="pdd-filename">{{ item.asset.filename || item.asset.name }}</span>
              <span v-if="isEntryPruned(item)" class="pdd-pruned-tag">
                {{ t('protocol.protoDownloadPrunedTag') }}
              </span>
              <span
                v-else-if="!isEntryPartiallyOrFullySelected(item) && fallbackDepIdSet.has(item.asset.id)"
                class="pdd-dep-tag"
              >
                {{ t('protocol.protoDownloadAutoDepTag') }}
              </span>
              <span v-else-if="item.apis.length === 0 && item.isCurrent" class="pdd-current-tag">
                {{ t('protocol.protoDownloadCurrentTag') }}
              </span>
              <span class="pdd-size">{{ formatBytes(item.asset.size_bytes) }}</span>
            </div>
            <div
              v-if="item.asset.relative_path && item.asset.relative_path !== item.asset.filename"
              class="pdd-relpath"
            >
              {{ item.asset.relative_path }}
            </div>
          </div>
          <el-tooltip :content="t('protocol.protoDownloadSingleTip')" placement="top">
            <el-button
              size="small"
              link
              type="primary"
              class="pdd-single-btn"
              :icon="Download"
              :loading="singleDownloadingId === item.asset.id"
              :disabled="downloading && singleDownloadingId !== item.asset.id"
              :aria-label="t('protocol.protoDownloadSingleTip')"
              @click="onQuickDownloadFile(item)"
            />
          </el-tooltip>
        </div>

        <ul v-if="item.apis.length > 0" class="pdd-api-list">
          <li
            v-for="api in item.apis"
            :key="api.id"
            class="pdd-api-item"
            :class="{ 'is-checked': selectedApiSet.has(api.id) }"
          >
            <el-checkbox
              :model-value="selectedApiSet.has(api.id)"
              :disabled="downloading"
              @change="(val: unknown) => onToggleApi(api.id, Boolean(val))"
            >
              <span class="pdd-api-label">{{ api.label }}</span>
            </el-checkbox>
            <span v-if="api.id === currentApiIdTrimmed" class="pdd-current-tag">
              {{ t('protocol.protoDownloadCurrentTag') }}
            </span>
          </li>
        </ul>
        <div v-else class="pdd-shared-dep">
          {{ t('protocol.protoDownloadSharedDep') }}
        </div>
      </li>
    </ul>

    <div v-if="inlinedDepPaths.length > 0" class="pdd-dep-notice">
      {{ t('protocol.protoDownloadInlinedDepNotice', { files: inlinedDepPathSummary }) }}
    </div>
    <div v-if="fallbackDeps.length > 0" class="pdd-dep-notice">
      {{
        t('protocol.protoDownloadDepNotice', {
          files: fallbackDepPathSummary,
          rootDir: buildProtoZipRootDirTemplate(props.projectId),
        })
      }}
    </div>
    <div v-if="missingImports.length > 0" class="pdd-missing-notice">
      {{ t('protocol.protoDownloadMissingDepsNotice', { files: missingImportSummary }) }}
    </div>

    <template #footer>
      <div class="pdd-footer">
        <el-button :disabled="downloading" @click="emit('update:visible', false)">
          {{ t('protocol.actionCancel') }}
        </el-button>
        <el-button
          type="primary"
          :icon="Download"
          :loading="batchDownloading"
          :disabled="downloadPlan.length === 0 || downloading"
          @click="onDownloadSelected"
        >
          {{ t('common.action.download') }}
        </el-button>
      </div>
    </template>
  </el-dialog>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { Download, Search, Upload } from '@/components/icons'
import { listApis, type ApiItem } from '@/api/apis'
import { fetchAssetBlob, formatBytes, listAssets, type Asset } from '@/api/assets'
import { downloadFilenameOf } from '@/utils/assetPreview'
import { blobErrorTextOf } from '@/utils/assetLibrary'
import { detailToUserText } from '@/utils/errorText'
import {
  buildProtoAssetEntries,
  buildProtoDownloadPlan,
  buildProtoZipFilename,
  buildProtoZipRootDir,
  buildProtoZipRootDirTemplate,
  buildSingleProtoFilename,
  buildStoredZipBytes,
  defaultSelectionState,
  prepareProtoDownloadBundle,
  sanitizeZipEntryPath,
  triggerBlobDownload,
  type ProtoAssetEntry,
  type ProtoDownloadPlanItem,
  type ResolvedProtoDependency,
  type ZipEntryInput,
} from '@/utils/protoDownload'

const MAX_FETCH_CONCURRENCY = 4

const props = defineProps<{
  visible: boolean
  projectId?: string
  projectCode?: string
  currentProtoAssetKey?: string
  currentApiId?: string
}>()

const emit = defineEmits<{
  (e: 'update:visible', value: boolean): void
}>()

const { t } = useI18n()
const router = useRouter()

const loading = ref(false)
const keyword = ref('')
const entries = ref<ProtoAssetEntry[]>([])
const selectedApiIds = ref<string[]>([])
const selectedStandaloneIds = ref<string[]>([])
const singleDownloadingId = ref<string | null>(null)
const batchDownloading = ref(false)
const fallbackDeps = ref<ResolvedProtoDependency[]>([])
const inlinedDepPaths = ref<string[]>([])
const missingImports = ref<string[]>([])
const resolvingDeps = ref(false)
const blobBytesCache = new Map<string, Uint8Array>()
const inFlightBytes = new Map<string, Promise<Uint8Array>>()
const textDecoder = new TextDecoder('utf-8')
const textEncoder = new TextEncoder()
let loadSeq = 0
let depSeq = 0

const currentApiIdTrimmed = computed(() => (props.currentApiId || '').trim())
const downloading = computed(() => batchDownloading.value || singleDownloadingId.value !== null)
const selectedApiSet = computed(() => new Set(selectedApiIds.value))
const selectedStandaloneSet = computed(() => new Set(selectedStandaloneIds.value))

const filteredEntries = computed<ProtoAssetEntry[]>(() => {
  const kw = keyword.value.trim().toLowerCase()
  if (!kw) return entries.value
  const out: ProtoAssetEntry[] = []
  for (const item of entries.value) {
    const filename = (item.asset.filename || '').toLowerCase()
    const relPath = (item.asset.relative_path || '').toLowerCase()
    const assetKey = (item.asset.asset_key || '').toLowerCase()
    const name = (item.asset.name || '').toLowerCase()
    const fileHit =
      filename.includes(kw)
      || relPath.includes(kw)
      || assetKey.includes(kw)
      || name.includes(kw)
    if (fileHit) {
      out.push(item)
      continue
    }
    const matchedApis = item.apis.filter(
      (api) => api.label.toLowerCase().includes(kw) || api.name.toLowerCase().includes(kw),
    )
    if (matchedApis.length > 0) {
      out.push({ ...item, apis: matchedApis })
    }
  }
  return out
})

const totalApiCount = computed(() => entries.value.reduce((sum, item) => sum + item.apis.length, 0))

const downloadPlan = computed<ProtoDownloadPlanItem[]>(() => (
  buildProtoDownloadPlan(entries.value, selectedApiSet.value, selectedStandaloneSet.value)
))

const allProtoAssets = computed<Asset[]>(() => entries.value.map((item) => item.asset))
const fallbackDepIdSet = computed(() => new Set(fallbackDeps.value.map((d) => d.asset.id)))
const effectiveFileCount = computed(() => downloadPlan.value.length + fallbackDeps.value.length)
const inlinedDepPathSummary = computed(() => inlinedDepPaths.value.join(', '))
const fallbackDepPathSummary = computed(() => fallbackDeps.value.map((d) => d.zipPath).join(', '))
const missingImportSummary = computed(() => missingImports.value.join(', '))

const selectionCountLabel = computed(() => {
  if (totalApiCount.value > 0) {
    if (fallbackDeps.value.length > 0) {
      return t('protocol.protoDownloadSelectedApiCountWithDeps', {
        selected: selectedApiIds.value.length,
        total: totalApiCount.value,
        files: effectiveFileCount.value,
        deps: fallbackDeps.value.length,
      })
    }
    return t('protocol.protoDownloadSelectedApiCount', {
      selected: selectedApiIds.value.length,
      total: totalApiCount.value,
      files: downloadPlan.value.length,
    })
  }
  return t('protocol.protoDownloadSelectedCount', {
    selected: selectedStandaloneIds.value.length,
    total: entries.value.length,
  })
})

function isEntryFullySelected(item: ProtoAssetEntry): boolean {
  if (item.apis.length === 0) return selectedStandaloneSet.value.has(item.asset.id)
  return item.apis.every((api) => selectedApiSet.value.has(api.id))
}

function isEntryIndeterminate(item: ProtoAssetEntry): boolean {
  if (item.apis.length === 0) return false
  const hitCount = item.apis.filter((api) => selectedApiSet.value.has(api.id)).length
  return hitCount > 0 && hitCount < item.apis.length
}

function isEntryPartiallyOrFullySelected(item: ProtoAssetEntry): boolean {
  return isEntryFullySelected(item) || isEntryIndeterminate(item)
}

function isEntryPruned(item: ProtoAssetEntry): boolean {
  if (item.apis.length === 0) return false
  const original = entries.value.find((e) => e.asset.id === item.asset.id)
  const fullCount = original ? original.apis.length : item.apis.length
  const selectedInFile = (original ? original.apis : item.apis)
    .filter((api) => selectedApiSet.value.has(api.id)).length
  return selectedInFile > 0 && selectedInFile < fullCount
}

const allVisibleSelected = computed(() => (
  filteredEntries.value.length > 0
  && filteredEntries.value.every((item) => isEntryFullySelected(item))
))

const someVisibleSelected = computed(() => {
  if (filteredEntries.value.length === 0) return false
  let selectedUnits = 0
  let totalUnits = 0
  for (const item of filteredEntries.value) {
    if (item.apis.length === 0) {
      totalUnits += 1
      if (selectedStandaloneSet.value.has(item.asset.id)) selectedUnits += 1
    } else {
      totalUnits += item.apis.length
      selectedUnits += item.apis.filter((api) => selectedApiSet.value.has(api.id)).length
    }
  }
  return selectedUnits > 0 && selectedUnits < totalUnits
})

function clearDepState(): void {
  depSeq += 1
  fallbackDeps.value = []
  inlinedDepPaths.value = []
  missingImports.value = []
  resolvingDeps.value = false
}

async function loadAssetBytes(pid: string, assetId: string): Promise<Uint8Array> {
  const cached = blobBytesCache.get(assetId)
  if (cached) return cached
  const inflight = inFlightBytes.get(assetId)
  if (inflight) return inflight
  const promise = (async () => {
    try {
      const { data } = await fetchAssetBlob(pid, assetId)
      const buf = await data.arrayBuffer()
      const bytes = new Uint8Array(buf)
      blobBytesCache.set(assetId, bytes)
      return bytes
    } finally {
      inFlightBytes.delete(assetId)
    }
  })()
  inFlightBytes.set(assetId, promise)
  return promise
}

async function loadDialogData(): Promise<void> {
  const seq = ++loadSeq
  blobBytesCache.clear()
  inFlightBytes.clear()
  clearDepState()
  const pid = (props.projectId || '').trim()
  if (!pid) {
    entries.value = []
    selectedApiIds.value = []
    selectedStandaloneIds.value = []
    loading.value = false
    return
  }
  loading.value = true
  try {
    const [assetsRes, apisRes] = await Promise.all([
      listAssets(pid, { page: 1, pageSize: 500 }, { silent: true }),
      listApis(pid, 200).catch(() => null),
    ])
    if (seq !== loadSeq) return
    const assets: Asset[] = assetsRes.data?.items ?? []
    const apis: ApiItem[] = apisRes?.data?.items ?? []
    const built = buildProtoAssetEntries(assets, apis, props.currentProtoAssetKey)
    entries.value = built
    const initial = defaultSelectionState(built, props.currentApiId)
    selectedApiIds.value = initial.apiIds
    selectedStandaloneIds.value = initial.standaloneAssetIds
  } catch (e) {
    if (seq !== loadSeq) return
    entries.value = []
    selectedApiIds.value = []
    selectedStandaloneIds.value = []
    ElMessage.error(await blobErrorTextOf(e, t('protocol.protoDownloadFailed'), detailToUserText))
  } finally {
    if (seq === loadSeq) loading.value = false
  }
}

watch(
  downloadPlan,
  async (plan) => {
    const seq = ++depSeq
    const pid = (props.projectId || '').trim()
    if (!props.visible || !pid || plan.length === 0) {
      fallbackDeps.value = []
      inlinedDepPaths.value = []
      missingImports.value = []
      resolvingDeps.value = false
      return
    }
    resolvingDeps.value = true
    try {
      const bundle = await prepareProtoDownloadBundle(
        plan,
        allProtoAssets.value,
        async (asset) => textDecoder.decode(await loadAssetBytes(pid, asset.id)),
      )
      if (seq !== depSeq) return
      fallbackDeps.value = bundle.fallbackDeps
      inlinedDepPaths.value = bundle.inlinedDepPaths
      missingImports.value = bundle.missingImports
    } catch {
      if (seq !== depSeq) return
      fallbackDeps.value = []
      inlinedDepPaths.value = []
      missingImports.value = []
    } finally {
      if (seq === depSeq) resolvingDeps.value = false
    }
  },
)

watch(
  () => props.visible,
  (isOpen) => {
    if (isOpen) {
      keyword.value = ''
      void loadDialogData()
    }
  },
  { immediate: true },
)

function onToggleApi(apiId: string, checked: boolean): void {
  const next = new Set(selectedApiIds.value)
  if (checked) next.add(apiId)
  else next.delete(apiId)
  selectedApiIds.value = Array.from(next)
}

function onToggleFile(item: ProtoAssetEntry, checked: boolean): void {
  if (item.apis.length === 0) {
    const nextStandalone = new Set(selectedStandaloneIds.value)
    if (checked) nextStandalone.add(item.asset.id)
    else nextStandalone.delete(item.asset.id)
    selectedStandaloneIds.value = Array.from(nextStandalone)
    return
  }
  const nextApis = new Set(selectedApiIds.value)
  for (const api of item.apis) {
    if (checked) nextApis.add(api.id)
    else nextApis.delete(api.id)
  }
  selectedApiIds.value = Array.from(nextApis)
}

function onToggleSelectAll(checked: unknown): void {
  const nextApis = new Set(selectedApiIds.value)
  const nextStandalone = new Set(selectedStandaloneIds.value)
  for (const item of filteredEntries.value) {
    if (item.apis.length === 0) {
      if (checked) nextStandalone.add(item.asset.id)
      else nextStandalone.delete(item.asset.id)
    } else {
      for (const api of item.apis) {
        if (checked) nextApis.add(api.id)
        else nextApis.delete(api.id)
      }
    }
  }
  selectedApiIds.value = Array.from(nextApis)
  selectedStandaloneIds.value = Array.from(nextStandalone)
}

function bytesToArrayBuffer(bytes: Uint8Array): ArrayBuffer {
  return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength) as ArrayBuffer
}

async function prewarmAssetBytes(pid: string, assetIds: readonly string[]): Promise<void> {
  let nextIdx = 0
  let firstError: unknown = null

  async function worker(): Promise<void> {
    while (firstError === null) {
      const idx = nextIdx
      nextIdx += 1
      if (idx >= assetIds.length) return
      try {
        await loadAssetBytes(pid, assetIds[idx])
      } catch (err) {
        if (firstError === null) firstError = err
        return
      }
    }
  }

  const workerCount = Math.min(MAX_FETCH_CONCURRENCY, assetIds.length)
  await Promise.all(Array.from({ length: workerCount }, () => worker()))
  if (firstError !== null) throw firstError
}

async function executePlanDownload(
  pid: string,
  primaryPlan: readonly ProtoDownloadPlanItem[],
  closeOnSuccess: boolean,
): Promise<void> {
  const now = new Date()
  await prewarmAssetBytes(pid, primaryPlan.map((p) => p.asset.id))
  const bundle = await prepareProtoDownloadBundle(
    primaryPlan,
    allProtoAssets.value,
    async (asset) => textDecoder.decode(await loadAssetBytes(pid, asset.id)),
  )
  const totalCount = bundle.files.length + bundle.fallbackDeps.length

  if (totalCount === 1 && bundle.files.length === 1) {
    const only = bundle.files[0]
    const bytes = only.contentText !== null
      ? textEncoder.encode(only.contentText)
      : await loadAssetBytes(pid, only.asset.id)
    const blob = new Blob([bytesToArrayBuffer(bytes)], {
      type: only.contentText !== null
        ? 'text/plain;charset=utf-8'
        : (only.asset.mime_type || 'text/plain;charset=utf-8'),
    })
    const singleApiName = only.selectedApis.length === 1
      ? (only.selectedApis[0].name || only.selectedApis[0].methodName || only.selectedApis[0].label)
      : ''
    const singleFilename = buildSingleProtoFilename({
      projectCode: props.projectCode || props.projectId,
      apiName: singleApiName,
      fallbackFilename: downloadFilenameOf(only.asset),
      now,
    })
    triggerBlobDownload(blob, singleFilename)
    if (only.pruned && only.inlined) {
      ElMessage.success(
        t('protocol.protoDownloadPrunedInlinedSuccess', {
          count: only.keptCount,
          deps: only.inlinedPaths.length,
        }),
      )
    } else if (only.inlined) {
      ElMessage.success(
        t('protocol.protoDownloadInlinedSuccess', {
          deps: only.inlinedPaths.length,
        }),
      )
    } else if (only.pruned) {
      ElMessage.success(t('protocol.protoDownloadPrunedSuccess', { count: only.keptCount }))
    } else {
      ElMessage.success(t('protocol.protoDownloadSuccess'))
    }
    if (closeOnSuccess) {
      emit('update:visible', false)
    }
    return
  }

  const rootDir = buildProtoZipRootDir(props.projectId, now)
  const zipEntries: ZipEntryInput[] = []
  for (const file of bundle.files) {
    const data = file.contentText !== null
      ? textEncoder.encode(file.contentText)
      : await loadAssetBytes(pid, file.asset.id)
    zipEntries.push({
      path: `${rootDir}/${file.entryPath}`,
      data,
    })
  }
  for (const dep of bundle.fallbackDeps) {
    const data = await loadAssetBytes(pid, dep.asset.id)
    const entryPath = sanitizeZipEntryPath(
      bundle.zipPathOverrides[dep.asset.id] || dep.asset.relative_path || dep.asset.filename,
      downloadFilenameOf(dep.asset),
    )
    zipEntries.push({
      path: `${rootDir}/${entryPath}`,
      data,
    })
  }

  const zipBytes = buildStoredZipBytes(zipEntries)
  const blob = new Blob([bytesToArrayBuffer(zipBytes)], { type: 'application/zip' })
  triggerBlobDownload(blob, buildProtoZipFilename(props.projectId, now))
  if (bundle.fallbackDeps.length > 0) {
    ElMessage.success(
      t('protocol.protoDownloadZipWithDepsSuccess', {
        count: totalCount,
        deps: bundle.fallbackDeps.length,
      }),
    )
  } else if (bundle.inlinedDepPaths.length > 0) {
    ElMessage.success(
      t('protocol.protoDownloadZipInlinedSuccess', {
        count: bundle.files.length,
        deps: bundle.inlinedDepPaths.length,
      }),
    )
  } else {
    ElMessage.success(t('protocol.protoDownloadZipSuccess', { count: totalCount }))
  }

  if (closeOnSuccess) {
    emit('update:visible', false)
  }
}

async function onQuickDownloadFile(item: ProtoAssetEntry): Promise<void> {
  const pid = (props.projectId || '').trim()
  if (!pid || downloading.value) return
  const original = entries.value.find((e) => e.asset.id === item.asset.id) ?? item
  const selectedInFile = original.apis.filter((api) => selectedApiSet.value.has(api.id))
  const planItem: ProtoDownloadPlanItem =
    selectedInFile.length > 0 && selectedInFile.length < original.apis.length
      ? { asset: original.asset, selectedApis: selectedInFile, prune: true }
      : selectedInFile.length === 1
        ? { asset: original.asset, selectedApis: selectedInFile, prune: false }
        : selectedInFile.length === 0 && original.apis.length === 1
          ? { asset: original.asset, selectedApis: original.apis, prune: false }
          : { asset: original.asset, selectedApis: [], prune: false }

  singleDownloadingId.value = original.asset.id
  try {
    await executePlanDownload(pid, [planItem], false)
  } catch (e) {
    ElMessage.error(await blobErrorTextOf(e, t('protocol.protoDownloadFailed'), detailToUserText))
  } finally {
    singleDownloadingId.value = null
  }
}

async function onDownloadSelected(): Promise<void> {
  const pid = (props.projectId || '').trim()
  const plan = downloadPlan.value
  if (!pid || downloading.value || plan.length === 0) return

  batchDownloading.value = true
  try {
    await executePlanDownload(pid, plan, true)
  } catch (e) {
    ElMessage.error(await blobErrorTextOf(e, t('protocol.protoDownloadFailed'), detailToUserText))
  } finally {
    batchDownloading.value = false
  }
}

function goAssets(): void {
  if (!props.projectId) return
  emit('update:visible', false)
  router.push({ name: 'workbench-assets', params: { id: props.projectId } }).catch(() => {})
}
</script>

<style scoped>
:global(.proto-dl-dialog .el-dialog__body) {
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.pdd-subtitle {
  flex: none;
  margin: 0 0 12px;
  font-size: 12px;
  line-height: 1.5;
  color: var(--mp-color-text-secondary);
}
.pdd-toolbar {
  flex: none;
  display: flex;
  align-items: center;
  gap: 12px;
  flex-wrap: wrap;
  margin-bottom: 10px;
}
.pdd-count {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  white-space: nowrap;
}
.pdd-search {
  flex: 1 1 200px;
  min-width: 160px;
}
.pdd-state,
.pdd-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  padding: 28px 16px;
  border: 1px dashed var(--mp-color-border);
  border-radius: var(--mp-radius-md);
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-secondary);
  font-size: 12px;
  text-align: center;
}
.pdd-empty-text {
  margin: 0;
}
.pdd-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 8px;
  flex: 1 1 auto;
  min-height: 0;
  overflow-y: auto;
}
.pdd-row {
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-md);
  background: var(--mp-color-bg-card);
  padding: 10px 12px;
  transition: border-color 0.15s ease, background-color 0.15s ease;
}
.pdd-row.is-selected {
  border-color: var(--mp-color-primary);
  background: var(--mp-color-bg-soft);
}
.pdd-row.is-auto-dep {
  border-style: dashed;
  border-color: var(--mp-color-info, var(--mp-color-border));
  background: var(--mp-color-bg-soft);
}
.pdd-row-main {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
}
.pdd-file-meta {
  flex: 1 1 auto;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.pdd-file-head {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  min-width: 0;
}
.pdd-filename {
  font-size: 13px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  word-break: break-all;
}
.pdd-current-tag {
  font-size: 11px;
  line-height: 1.4;
  padding: 0 6px;
  border-radius: var(--mp-radius-sm);
  background: var(--mp-color-primary-soft, var(--mp-color-bg-soft));
  color: var(--mp-color-primary);
  border: 1px solid var(--mp-color-primary);
  white-space: nowrap;
}
.pdd-pruned-tag {
  font-size: 11px;
  line-height: 1.4;
  padding: 0 6px;
  border-radius: var(--mp-radius-sm);
  background: var(--mp-color-warning-soft, var(--mp-color-bg-soft));
  color: var(--mp-color-warning);
  border: 1px solid var(--mp-color-warning);
  white-space: nowrap;
}
.pdd-dep-tag {
  font-size: 11px;
  line-height: 1.4;
  padding: 0 6px;
  border-radius: var(--mp-radius-sm);
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-secondary);
  border: 1px solid var(--mp-color-border);
  white-space: nowrap;
}
.pdd-dep-notice,
.pdd-missing-notice {
  flex: none;
  margin-top: 10px;
  padding: 8px 10px;
  border-radius: var(--mp-radius-md);
  font-size: 12px;
  line-height: 1.5;
  word-break: break-word;
}
.pdd-dep-notice {
  border: 1px solid var(--mp-color-border);
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-secondary);
}
.pdd-missing-notice {
  border: 1px solid var(--mp-color-warning);
  background: var(--mp-color-warning-soft, var(--mp-color-bg-soft));
  color: var(--mp-color-warning);
}
.pdd-size {
  font-size: 11px;
  color: var(--mp-color-text-secondary);
  font-variant-numeric: tabular-nums;
}
.pdd-relpath {
  font-size: 11px;
  color: var(--mp-color-text-secondary);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  word-break: break-all;
}
.pdd-api-list {
  list-style: none;
  margin: 8px 0 0 24px;
  padding: 6px 0 0;
  border-top: 1px solid var(--mp-color-border-light);
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.pdd-api-item {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  padding: 2px 6px;
  border-radius: var(--mp-radius-sm);
}
.pdd-api-item.is-checked {
  background: var(--mp-color-bg-card);
}
.pdd-api-label {
  font-size: 12px;
  color: var(--mp-color-text-primary);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  word-break: break-all;
}
.pdd-shared-dep {
  margin: 6px 0 0 24px;
  font-size: 11px;
  color: var(--mp-color-text-secondary);
}
.pdd-single-btn {
  flex: 0 0 auto;
}
.pdd-footer {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
</style>
