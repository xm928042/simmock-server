<!--
  紧凑短 ID 展示胶囊：标准 UUID 展示前 8 位，悬浮提示完整 ID，点击复制完整 ID。
-->
<template>
  <button
    v-if="displayText"
    type="button"
    class="sm-short-id"
    :class="{ 'is-muted': muted }"
    :title="tooltipText"
    @click.stop="onCopy"
  >
    {{ displayText }}
  </button>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { copyToClipboard } from '@/utils/clipboard'
import { shortId } from '@/utils/shortId'

const props = withDefaults(
  defineProps<{
    id: string | number | null | undefined
    prefix?: string
    copyValue?: string
    muted?: boolean
  }>(),
  {
    prefix: '',
    copyValue: undefined,
    muted: false,
  },
)

const { t } = useI18n()

const fullValue = computed(() => {
  if (props.copyValue !== undefined) return props.copyValue
  return props.id === null || props.id === undefined ? '' : String(props.id).trim()
})

const displayText = computed(() => {
  const s = shortId(props.id)
  return s ? `${props.prefix}${s}` : ''
})

const tooltipText = computed(() =>
  fullValue.value ? t('common.copy.clickToCopyId', { id: fullValue.value }) : '',
)

async function onCopy() {
  if (!fullValue.value) return
  try {
    await copyToClipboard(fullValue.value)
    ElMessage.success(t('common.copy.idCopied', { id: fullValue.value }))
  } catch {
    ElMessage.error(t('common.copy.failed'))
  }
}
</script>

<style scoped>
.sm-short-id {
  display: inline-block;
  max-width: 100%;
  padding: 1px 6px;
  border: 1px solid transparent;
  border-radius: 4px;
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-secondary);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  font-weight: 500;
  line-height: 1.4;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  cursor: pointer;
  transition: color 0.15s ease, background 0.15s ease, border-color 0.15s ease;
}
.sm-short-id:hover {
  color: var(--mp-color-primary);
  background: var(--mp-color-primary-soft);
  border-color: var(--mp-color-primary-soft);
}
.sm-short-id.is-muted {
  background: transparent;
  padding: 0 2px;
}
</style>
