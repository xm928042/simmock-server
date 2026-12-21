<!--
  gRPC 在线调试引导卡：浏览器不能原生发起 HTTP/2 gRPC 请求，
  这里展示配置摘要与可复制的 grpcurl 命令。
-->
<template>
  <section class="grpc-card">
    <div class="grpc-notice">
      <div class="grpc-card-title">{{ t('protocol.tryGrpcNoticeTitle') }}</div>
      <p class="grpc-card-body">{{ t('protocol.tryGrpcNoticeBody') }}</p>
    </div>

    <div v-if="!spec" class="grpc-missing">{{ t('protocol.tryGrpcMissingSpec') }}</div>

    <dl class="grpc-meta">
      <div class="grpc-meta-row">
        <dt class="grpc-meta-key">{{ t('protocol.tryGrpcService') }}</dt>
        <dd class="grpc-meta-val">{{ service }}</dd>
      </div>
      <div class="grpc-meta-row">
        <dt class="grpc-meta-key">{{ t('protocol.tryGrpcMethod') }}</dt>
        <dd class="grpc-meta-val">{{ methodName }}</dd>
      </div>
      <div class="grpc-meta-row">
        <dt class="grpc-meta-key">{{ t('protocol.tryGrpcCallType') }}</dt>
        <dd class="grpc-meta-val">{{ callTypeLabel }}</dd>
      </div>
      <div v-if="protoAssetKey" class="grpc-meta-row">
        <dt class="grpc-meta-key">{{ t('protocol.tryGrpcProtoAsset') }}</dt>
        <dd class="grpc-meta-val">{{ protoAssetKey }}</dd>
      </div>
    </dl>

    <div class="grpc-actions">
      <el-button
        v-if="props.projectId"
        size="small"
        plain
        class="grpc-download-btn"
        :icon="Download"
        @click="downloadDialogVisible = true"
      >
        {{ t('protocol.grpcDownloadProto') }}
      </el-button>
    </div>

    <div class="grpc-cmd-box">
      <span class="grpc-cmd-prompt" aria-hidden="true">$</span>
      <pre class="grpc-command">{{ command }}</pre>
      <el-tooltip :content="t('protocol.tryGrpcCopyCommand')" placement="top">
        <el-button
          size="small"
          plain
          class="grpc-copy-btn"
          :icon="copied ? Check : CopyDocument"
          :aria-label="t('protocol.tryGrpcCopyCommand')"
          @click="copyCommand"
        >
          {{ copied ? t('protocol.copied') : t('common.action.copy') }}
        </el-button>
      </el-tooltip>
    </div>
    <p class="grpc-proto-hint">
      {{ protoHintText }}
    </p>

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
import { computed, onBeforeUnmount, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { Check, CopyDocument, Download } from '@/components/icons'
import type { GrpcMethodSpec } from '@/api/apis'
import ProtoDownloadDialog from '@/components/workbench/ProtoDownloadDialog.vue'
import { buildProtocolCopyCommand } from '@/utils/protocolMeta'
import { copyToClipboard } from '@/utils/clipboard'

const props = defineProps<{
  mockUrl?: string
  apiPath?: string
  grpcSpec?: GrpcMethodSpec | null
  projectId?: string
  projectCode?: string
  currentApiId?: string
  protoFilename?: string
}>()

const { t } = useI18n()

const downloadDialogVisible = ref(false)
const spec = computed(() => props.grpcSpec ?? null)
const service = computed(() => spec.value?.service || '—')
const methodName = computed(() => spec.value?.method_name || '—')
const protoAssetKey = computed(() => spec.value?.proto_asset_key || '')
const protoHintText = computed(() => {
  if (!props.protoFilename) return t('protocol.tryGrpcProtoHintNoFile')
  if (spec.value?.use_reflection === true) return t('protocol.tryGrpcProtoHint')
  return t('protocol.tryGrpcProtoHintReflectionOff')
})

const CALL_TYPE_KEYS: Record<string, string> = {
  unary: 'protocol.grpcCallUnary',
  server_streaming: 'protocol.grpcCallServerStreaming',
  client_streaming: 'protocol.grpcCallClientStreaming',
  bidi_streaming: 'protocol.grpcCallBidiStreaming',
}

const callTypeLabel = computed(() => {
  const raw = spec.value?.call_type || ''
  const key = CALL_TYPE_KEYS[raw]
  return key ? t(key) : (raw || '—')
})

const command = computed(() =>
  buildProtocolCopyCommand({
    protocol: 'grpc',
    method: 'POST',
    url: props.mockUrl || '',
    grpcSpec: props.grpcSpec,
    protoFileName: props.protoFilename || '',
    projectCode: props.projectCode,
  }),
)

const copied = ref(false)
let copiedTimer: ReturnType<typeof setTimeout> | null = null

function clearCopiedTimer() {
  if (copiedTimer != null) {
    clearTimeout(copiedTimer)
    copiedTimer = null
  }
}

async function copyCommand() {
  try {
    await copyToClipboard(command.value)
    ElMessage.success(t('protocol.tryGrpcCopied'))
    copied.value = true
    clearCopiedTimer()
    copiedTimer = setTimeout(() => {
      copied.value = false
      copiedTimer = null
    }, 1500)
  } catch {
    ElMessage.error(t('protocol.tryGrpcCopyFailed'))
  }
}

onBeforeUnmount(clearCopiedTimer)
</script>

<style scoped>
.grpc-card {
  display: flex;
  flex-direction: column;
  gap: 12px;
  width: 100%;
  max-width: 100%;
  min-width: 0;
  box-sizing: border-box;
  padding: 0;
  border: 0;
  background: transparent;
}
.grpc-notice {
  padding: 10px 12px;
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-md);
  background: var(--mp-color-bg-soft);
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
  box-sizing: border-box;
}
.grpc-card-title {
  font-size: 13px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}
.grpc-card-body {
  margin: 0;
  font-size: 12px;
  line-height: 1.6;
  color: var(--mp-color-text-secondary);
}
.grpc-missing {
  padding: 6px 8px;
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-sm);
  background: var(--mp-color-warning-soft);
  color: var(--mp-color-warning);
  font-size: 12px;
}
.grpc-meta {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 8px 12px;
  margin: 0;
  padding: 10px 12px;
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-md);
  background: var(--mp-color-bg-card);
  box-sizing: border-box;
  min-width: 0;
}
.grpc-meta-row {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}
.grpc-meta-key {
  margin: 0;
  font-size: 11px;
  line-height: 1.4;
  color: var(--mp-color-text-secondary);
}
.grpc-meta-val {
  margin: 0;
  min-width: 0;
  font-size: 12px;
  font-weight: 600;
  line-height: 1.5;
  color: var(--mp-color-text-primary);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  word-break: break-all;
}
.grpc-actions {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
}
.grpc-download-btn {
  flex: 0 0 auto;
}
.grpc-cmd-box {
  border: 1px solid var(--code-border);
  border-radius: var(--mp-radius-md);
  background: var(--code-bg);
  padding: 10px 10px 10px 12px;
  display: flex;
  align-items: flex-start;
  gap: 8px;
  min-width: 0;
  box-sizing: border-box;
}
.grpc-cmd-prompt {
  flex: 0 0 auto;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  line-height: 1.5;
  color: var(--code-tok-key);
  user-select: none;
}
.grpc-command {
  margin: 0;
  padding: 0;
  flex: 1 1 auto;
  min-width: 0;
  background: transparent;
  color: var(--code-text);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  line-height: 1.5;
  white-space: pre-wrap;
  word-break: break-word;
  overflow: auto;
}
.grpc-copy-btn {
  flex: 0 0 auto;
  white-space: nowrap;
}
.grpc-proto-hint {
  margin: 0;
  font-size: 12px;
  line-height: 1.5;
  color: var(--mp-color-text-secondary);
}
@media (max-width: 480px) {
  .grpc-meta {
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>
