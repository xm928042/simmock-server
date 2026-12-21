<!--
  gRPC 接口专属配置带：
    - .proto 资产（自动拉取项目资产并按扩展名 / MIME 过滤）
    - Service / Method / 四态调用模式 / 服务端反射开关
    - 「同步路径」把 Service/Method 回填到接口 path

  所有字段改动都 emit 完整 GrpcMethodSpec，父级用 v-model 受控。
-->
<template>
  <section class="grpc-spec-bar">
    <div class="gsb-head">
      <span class="gsb-title">{{ t('protocol.grpcSpecTitle') }}</span>
      <div class="gsb-head-actions">
        <el-tooltip :content="t('protocol.grpcReflectionTip')" placement="top">
          <el-checkbox
            v-model="useReflection"
            size="small"
            class="gsb-checkbox"
            :disabled="readonly"
          >{{ t('protocol.grpcUseReflection') }}</el-checkbox>
        </el-tooltip>
        <el-tooltip :content="downloadTip" placement="top">
          <el-button
            class="gsb-download-btn"
            size="small"
            plain
            :icon="Download"
            :disabled="!canOpenDownload"
            @click="downloadDialogVisible = true"
          >
            {{ t('protocol.grpcDownloadProto') }}
          </el-button>
        </el-tooltip>
        <el-button
          class="gsb-sync-btn"
          size="small"
          type="primary"
          plain
          :icon="Refresh"
          :disabled="!canSyncPath"
          @click="onSyncPath"
        >
          {{ t('protocol.grpcSyncPath') }}
        </el-button>
      </div>
    </div>

    <div v-if="!loadingAssets && protoAssets.length === 0" class="gsb-empty">
      <span class="gsb-empty-text">{{ t('protocol.grpcProtoAssetEmpty') }}</span>
      <el-button
        class="gsb-empty-action"
        size="small"
        link
        type="primary"
        :icon="Upload"
        :disabled="!projectId"
        @click="goAssets"
      >
        {{ t('protocol.grpcProtoAssetEmptyAction') }}
      </el-button>
    </div>

    <div class="gsb-grid">
      <div class="gsb-field gsb-field--proto">
        <span class="gsb-label">{{ t('protocol.grpcProtoAsset') }}</span>
        <el-select
          v-model="protoAssetKey"
          class="gsb-select"
          size="small"
          :disabled="readonly || loadingAssets"
          :placeholder="loadingAssets
            ? t('protocol.grpcProtoAssetLoading')
            : t('protocol.grpcProtoAssetPlaceholder')"
          :aria-label="t('protocol.grpcProtoAsset')"
        >
          <el-option
            v-for="asset in protoAssets"
            :key="asset.id"
            :label="`${asset.name} (${asset.filename})`"
            :value="asset.asset_key || asset.filename"
          />
        </el-select>
      </div>

      <div class="gsb-field">
        <span class="gsb-label">{{ t('protocol.grpcService') }}</span>
        <el-input
          v-model="service"
          class="gsb-input"
          size="small"
          :disabled="readonly"
          :placeholder="t('protocol.grpcServicePlaceholder')"
          :aria-label="t('protocol.grpcService')"
        />
      </div>

      <div class="gsb-field">
        <span class="gsb-label">{{ t('protocol.grpcMethodName') }}</span>
        <el-input
          v-model="methodName"
          class="gsb-input"
          size="small"
          :disabled="readonly"
          :placeholder="t('protocol.grpcMethodPlaceholder')"
          :aria-label="t('protocol.grpcMethodName')"
        />
      </div>

      <div class="gsb-field gsb-field--calltype">
        <span class="gsb-label">{{ t('protocol.grpcCallType') }}</span>
        <el-select
          v-model="callType"
          class="gsb-select"
          size="small"
          :disabled="readonly"
          :aria-label="t('protocol.grpcCallType')"
        >
          <el-option
            v-for="opt in callTypeOptions"
            :key="opt.value"
            :label="opt.label"
            :value="opt.value"
          />
        </el-select>
      </div>
    </div>

    <proto-download-dialog
      v-model:visible="downloadDialogVisible"
      :project-id="props.projectId"
      :project-code="props.projectCode"
      :current-proto-asset-key="protoAssetKey"
      :current-api-id="props.currentApiId"
    />
  </section>
</template>

<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { Download, Refresh, Upload } from '@/components/icons'
import type { GrpcCallType, GrpcMethodSpec } from '@/api/apis'
import { listAssets, type Asset } from '@/api/assets'
import ProtoDownloadDialog from '@/components/workbench/ProtoDownloadDialog.vue'
import { isDownloadableProtoAsset } from '@/utils/protoDownload'

const props = defineProps<{
  modelValue: GrpcMethodSpec | null | undefined
  projectId?: string
  projectCode?: string
  currentApiId?: string
  readonly?: boolean
}>()
const emit = defineEmits<{
  (e: 'update:modelValue', v: GrpcMethodSpec): void
  (e: 'sync-path', path: string): void
}>()

const { t } = useI18n()
const router = useRouter()

const CALL_TYPE_VALUES: GrpcCallType[] = [
  'unary',
  'server_streaming',
  'client_streaming',
  'bidi_streaming',
]

function normalizeSpec(raw?: GrpcMethodSpec | null): GrpcMethodSpec {
  const callType = raw?.call_type as GrpcCallType | undefined
  return {
    proto_asset_key: raw?.proto_asset_key || '',
    service: raw?.service || '',
    method_name: raw?.method_name || '',
    call_type: callType && CALL_TYPE_VALUES.includes(callType) ? callType : 'unary',
    use_reflection: raw?.use_reflection === true,
  }
}

const spec = reactive<GrpcMethodSpec>(normalizeSpec(props.modelValue))

function sameSpec(a: GrpcMethodSpec, b: GrpcMethodSpec): boolean {
  return (
    (a.proto_asset_key || '') === (b.proto_asset_key || '')
    && (a.service || '') === (b.service || '')
    && (a.method_name || '') === (b.method_name || '')
    && a.call_type === b.call_type
    && Boolean(a.use_reflection) === Boolean(b.use_reflection)
  )
}

watch(
  () => props.modelValue,
  (nextRaw) => {
    const next = normalizeSpec(nextRaw)
    if (sameSpec(spec, next)) return
    Object.assign(spec, next)
  },
  { deep: true },
)

function emitSpec(): void {
  emit('update:modelValue', { ...spec })
}

const protoAssetKey = computed<string>({
  get: () => spec.proto_asset_key || '',
  set: (v) => {
    spec.proto_asset_key = v || ''
    emitSpec()
  },
})
const service = computed<string>({
  get: () => spec.service || '',
  set: (v) => {
    spec.service = v || ''
    emitSpec()
  },
})
const methodName = computed<string>({
  get: () => spec.method_name || '',
  set: (v) => {
    spec.method_name = v || ''
    emitSpec()
  },
})
const callType = computed<GrpcCallType>({
  get: () => spec.call_type,
  set: (v) => {
    spec.call_type = CALL_TYPE_VALUES.includes(v) ? v : 'unary'
    emitSpec()
  },
})
const useReflection = computed<boolean>({
  get: () => spec.use_reflection === true,
  set: (v) => {
    spec.use_reflection = Boolean(v)
    emitSpec()
  },
})

const callTypeOptions = computed<{ value: GrpcCallType; label: string }[]>(() => [
  { value: 'unary', label: t('protocol.grpcCallUnary') },
  { value: 'server_streaming', label: t('protocol.grpcCallServerStreaming') },
  { value: 'client_streaming', label: t('protocol.grpcCallClientStreaming') },
  { value: 'bidi_streaming', label: t('protocol.grpcCallBidiStreaming') },
])

const protoAssets = ref<Asset[]>([])
const loadingAssets = ref(false)
const downloadDialogVisible = ref(false)
let assetLoadSeq = 0

async function loadProtoAssets(): Promise<void> {
  const pid = props.projectId
  const seq = ++assetLoadSeq
  if (!pid) {
    protoAssets.value = []
    loadingAssets.value = false
    return
  }
  loadingAssets.value = true
  try {
    const { data } = await listAssets(pid, { page: 1, pageSize: 200 })
    if (seq !== assetLoadSeq) return
    protoAssets.value = (data?.items || []).filter(isDownloadableProtoAsset)
  } catch {
    if (seq === assetLoadSeq) protoAssets.value = []
  } finally {
    if (seq === assetLoadSeq) loadingAssets.value = false
  }
}

const canOpenDownload = computed(() => (
  Boolean(props.projectId)
  && (loadingAssets.value || protoAssets.value.length > 0)
))

const downloadTip = computed(() => (
  !loadingAssets.value && protoAssets.value.length === 0
    ? t('protocol.grpcDownloadProtoEmptyTip')
    : t('protocol.grpcDownloadProtoTip')
))

watch(
  () => props.projectId,
  () => {
    void loadProtoAssets()
  },
  { immediate: true },
)

const canSyncPath = computed(() => (
  !props.readonly
  && !!service.value.trim()
  && !!methodName.value.trim()
))

function onSyncPath(): void {
  if (!canSyncPath.value) return
  const path = `/${service.value.trim().replace(/^\/+/, '')}/${methodName.value.trim().replace(/^\/+/, '')}`
  emit('sync-path', path)
  ElMessage.success(t('protocol.grpcSyncedPath', { path }))
}

function goAssets(): void {
  if (!props.projectId) return
  router.push({ name: 'workbench-assets', params: { id: props.projectId } }).catch(() => {})
}
</script>

<style scoped>
.grpc-spec-bar {
  background: var(--mp-color-bg-soft);
  border: 1px solid var(--mp-color-border-light);
  border-radius: var(--mp-radius-md);
  padding: 8px 12px;
  margin-top: 8px;
  min-width: 0;
}
.gsb-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
  margin-bottom: 6px;
}
.gsb-title {
  font-size: 12px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}
.gsb-head-actions {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.gsb-sync-btn,
.gsb-download-btn {
  flex: 0 0 auto;
}
.gsb-empty {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  padding: 6px 8px;
  margin-bottom: 8px;
  border: 1px dashed var(--mp-color-border);
  border-radius: var(--mp-radius-sm);
  background: var(--mp-color-bg-card);
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
.gsb-empty-text {
  min-width: 0;
}
.gsb-empty-action {
  flex: 0 0 auto;
}
.gsb-grid {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 8px;
  align-items: start;
  min-width: 0;
}
.gsb-field {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.gsb-label {
  font-size: 11px;
  color: var(--mp-color-text-secondary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.gsb-select,
.gsb-input {
  width: 100%;
  min-width: 0;
}
.gsb-input :deep(.el-input__inner) {
  font-size: 12px;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
}
.gsb-checkbox {
  min-height: 24px;
  color: var(--mp-color-text-regular);
}
@media (max-width: 820px) {
  .gsb-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}
@media (max-width: 520px) {
  .gsb-grid {
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>
