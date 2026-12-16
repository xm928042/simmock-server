<!--
  资源缩略图（资源响应卡专用）。

  为什么单独成组件：待应用态同屏要显示「当前」与「将应用」两张图，
  每张图都有自己的在途请求与 objectURL。把 holder / ticket / 释放逻辑封在
  实例里，两张图互不影响，也避免父组件为「哪个 url 对应哪个资源」记账。

  字节只能走 fetchAssetBlob()：`/assets/{id}/raw` 需要 Bearer，直接 <img src>
  会 401；objectURL 的回收用 utils 的 createObjectUrlHolder（与 ImagePreviewCard
  同一套），卸载时 release + dispose 都要调。
-->
<template>
  <span class="at" :class="`at--${size}`" data-testid="asset-thumb">
    <img v-if="url" :src="url" class="at-img" :alt="t('exampleEditor.assetThumbAlt')" />
    <span v-else-if="loading" class="at-ph at-ph--loading" aria-hidden="true" />
    <span v-else-if="failed" class="at-ph" aria-hidden="true"><el-icon><Warning /></el-icon></span>
    <span v-else-if="asset?.kind === 'url'" class="at-ph" aria-hidden="true"><el-icon><Link /></el-icon></span>
    <span v-else-if="asset && !isBitmap" class="at-ph" aria-hidden="true"><el-icon><Document /></el-icon></span>
    <span v-else class="at-ph" aria-hidden="true"><el-icon><Picture /></el-icon></span>
  </span>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { fetchAssetBlob, type Asset } from '@/api/assets'
import { Document, Link, Picture, Warning } from '@/components/icons'
import { createObjectUrlHolder, isPreviewableImageMime, thumbLimiter } from '@/utils/assetLibrary'

const props = defineProps<{
  projectId: string
  asset: Asset | null
  size: 44 | 84
}>()

const { t } = useI18n()

const holder = createObjectUrlHolder({
  createUrl: (b: Blob) => URL.createObjectURL(b),
  revokeUrl: (u: string) => URL.revokeObjectURL(u),
})
const url = ref('')
const loading = ref(false)
const failed = ref(false)

const isBitmap = computed(() => !!props.asset && isPreviewableImageMime(props.asset.mime))

async function load() {
  holder.release()
  url.value = ''
  failed.value = false
  loading.value = false
  const a = props.asset
  // URL 型只存指针（运行时 302），非位图不内联渲染：都不该发字节请求。
  if (!a || a.kind !== 'upload' || !isPreviewableImageMime(a.mime)) return
  const ticket = holder.begin()
  loading.value = true
  try {
    const { data } = await thumbLimiter.run(() => fetchAssetBlob(props.projectId, a.id))
    if (!holder.isCurrent(ticket)) return
    if (!(data instanceof Blob)) throw new TypeError('asset thumbnail response is not a Blob')
    url.value = holder.adopt(ticket, data)
  } catch {
    if (!holder.isCurrent(ticket)) return
    failed.value = true
  } finally {
    // 只有仍是当前的那一次才收尾：过期请求改状态会把新请求的 loading 抹掉
    if (holder.isCurrent(ticket)) loading.value = false
  }
}

watch(
  () => [props.asset?.id, props.asset?.kind, props.asset?.mime, props.projectId] as const,
  load,
  { immediate: true },
)

onBeforeUnmount(() => {
  holder.release()
  holder.dispose()
})
</script>

<style scoped>
.at {
  display: inline-flex;
  flex: 0 0 auto;
  overflow: hidden;
  border: 1px solid var(--code-border);
  border-radius: var(--mp-radius-md);
  background: var(--code-bg-chip);
}
.at--44 { width: 44px; height: 44px; }
.at--84 { width: 84px; height: 84px; }
.at-img { display: block; width: 100%; height: 100%; object-fit: cover; }
.at-ph {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 100%;
  height: 100%;
  color: var(--code-text-secondary);
  font-size: 20px;
}
.at--44 .at-ph { font-size: 16px; }
.at-ph--loading {
  background: linear-gradient(90deg, var(--code-bg-chip), var(--code-bg-hover), var(--code-bg-chip));
  background-size: 200% 100%;
  animation: at-shimmer 1.2s linear infinite;
}
@keyframes at-shimmer {
  to { background-position: -200% 0; }
}
@media (prefers-reduced-motion: reduce) {
  .at-ph--loading { animation: none; }
}
</style>
