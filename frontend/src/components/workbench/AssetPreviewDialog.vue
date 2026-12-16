<!--
  资源预览弹窗。
  本组件只做弹窗壳：标题 + 开关 + 把资源交给 `AssetResponsePreview`。
  预览本身与响应模板**同源** —— 不再维护第二套图片/PDF/文本渲染。
  旧实现只认图片/PDF/文本，xlsx（后端嗅探成 application/zip）会退化成
  「不支持内容预览」；复用后 xlsx 页签、CSV 表格/原文、JSON、图片、PDF
  的展示与响应模板逐字一致。
  `destroy-on-close` 不是装饰：`AssetResponsePreview` 用 objectURL 持有字节，
  关窗后必须卸载才能触发它自己的 onBeforeUnmount 回收，否则每预览一次泄漏
  一个 Blob。
-->
<template>
  <el-dialog
    :model-value="modelValue"
    :title="t('assets.previewTitle')"
    width="88%"
    class="ap-preview-dialog"
    destroy-on-close
    @update:model-value="emit('update:modelValue', $event)"
  >
    <AssetResponsePreview
      v-if="asset"
      :project-id="projectId"
      :body="assetRefBody"
      :ref-id="assetId"
      :asset="asset"
      ref-state="ready"
      expanded
    />
  </el-dialog>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import type { Asset } from '@/api/assets'
import AssetResponsePreview from './AssetResponsePreview.vue'

const props = defineProps<{
  modelValue: boolean
  projectId: string
  asset: Asset | null
}>()
const emit = defineEmits<{ (e: 'update:modelValue', value: boolean): void }>()
const { t } = useI18n()

/** 只用于让预览组件内部判定「引用非空」；资源行本身由 `asset` 直接给。 */
const assetRefBody = computed(() => (props.asset ? `asset:${props.asset.id}` : ''))
const assetId = computed(() => props.asset?.id ?? null)
</script>

<style scoped>
/*
 * 一屏展示。这里把弹窗钉在 92vh 内，body 变成可伸缩容器，
 * 滚动交给预览组件自己的 `.arp-table-scroll`（它已有 sticky 表头与行号）。
 * ⚠️ 必须 :global：el-dialog 的 header/body/footer 是 Element Plus 内部节点，
 * scoped 的 data-v 属性不在它们身上；class 落在 .el-dialog 根节点。
 */
:global(.ap-preview-dialog) {
  display: flex;
  flex-direction: column;
  height: 92vh;
  max-height: 92vh;
  margin-top: 4vh !important;
  margin-bottom: 4vh !important;
}
:global(.ap-preview-dialog .el-dialog__body) {
  flex: 1 1 auto;
  min-height: 0;
  overflow: hidden;
  display: flex;
  flex-direction: column;
}
/* AssetResponsePreview 的根是 height:100%；它作为 flex item 还要能收缩，
   否则内部表格会把 body 撑破，滚动条又回到弹窗外面。 */
:global(.ap-preview-dialog .el-dialog__body > .arp) {
  flex: 1 1 auto;
  min-height: 0;
}
</style>
