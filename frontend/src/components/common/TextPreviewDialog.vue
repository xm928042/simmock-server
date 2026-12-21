<!--
  文本响应全屏预览（试一试 / 前后置步骤结果共用）。

  与资源预览、实时预览保持同一套壳：88% 宽、92vh 上限、白底 chrome、
  顶栏「元信息 + 下载 / 新标签打开 / 全屏」一组动作，正文用 BodyPreviewBox。
  这里只处理文本（JSON/XML/HTML/纯文本）；二进制/图片由各自组件预览。
-->
<template>
  <el-dialog
    :model-value="modelValue"
    :title="title"
    width="88%"
    :fullscreen="fullscreen"
    class="mp-text-preview-dialog"
    append-to-body
    destroy-on-close
    @update:model-value="emit('update:modelValue', $event)"
    @closed="fullscreen = false"
  >
    <div class="mp-text-preview-head">
      <span v-if="meta" class="mp-text-preview-meta" :title="meta">{{ meta }}</span>
      <PreviewActions
        variant="light"
        can-download
        can-open-tab
        show-fullscreen
        :fullscreen="fullscreen"
        @download="onDownload"
        @open-tab="onOpenTab"
        @toggle-fullscreen="fullscreen = !fullscreen"
      />
    </div>
    <BodyPreviewBox :text="text" :format="format" max-height="none" />
  </el-dialog>
</template>

<script setup lang="ts">
import { ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import BodyPreviewBox from './BodyPreviewBox.vue'
import PreviewActions from './PreviewActions.vue'
import { downloadTextPreview, openTextPreview } from '@/utils/textPreview'

const props = withDefaults(defineProps<{
  modelValue: boolean
  title: string
  /** 状态 / 格式 / 字符数等一行元信息 */
  meta?: string
  text: string
  format?: 'auto' | 'json' | 'xml' | 'html' | 'text'
  /** 下载文件名；缺省按 format 生成 response.json/.xml/.html/.txt */
  filename?: string
}>(), {
  meta: '',
  format: 'text',
  filename: '',
})

const emit = defineEmits<{ (e: 'update:modelValue', value: boolean): void }>()
const { t } = useI18n()
const fullscreen = ref(false)

function onOpenTab(): void {
  if (!openTextPreview(props.text, props.format)) {
    ElMessage.warning(t('exampleEditor.popupBlocked'))
  }
}

function onDownload(): void {
  downloadTextPreview(props.text, props.format, props.filename || undefined)
}
</script>

<style scoped>
:global(.mp-text-preview-dialog) {
  display: flex;
  flex-direction: column;
  height: 92vh;
  max-height: calc(100vh - 48px);
  max-height: calc(100dvh - 48px);
}
:global(.mp-text-preview-dialog.is-fullscreen) {
  height: 100%;
  max-height: none;
  margin: 0 !important;
}
:global(.mp-text-preview-dialog .el-dialog__body) {
  flex: 1 1 auto;
  min-height: 0;
  display: flex;
  flex-direction: column;
  gap: 8px;
  overflow: hidden;
}
:global(.mp-text-preview-dialog .mp-body-box) {
  flex: 1 1 auto;
  min-height: 0;
  max-height: none !important;
}
.mp-text-preview-head {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.mp-text-preview-meta {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
</style>
