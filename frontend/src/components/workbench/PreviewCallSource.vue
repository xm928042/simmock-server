<!--
  实时预览的数据来源说明：本次渲染用的请求参数来自哪一次调用。
  为什么需要它：预览会自动回显该接口「最近一次调用」的请求参数（跨人、跨设备），
  同时给「想用最新数据」一个明确出口——去「试一试」里填写，而不是在这里猜。
  原本两行说明常驻在
  预览正文上方，把「编辑器 : 预览」的 1:1 又吃掉一截。现在收成一个 info
  图标（挂在预览标题行），hover / 键盘聚焦才展开两行说明与「查看调用日志」。
  预览正文因此与编辑器严格上下等高。
-->
<template>
  <el-popover
    v-if="ctx"
    placement="top-end"
    :width="300"
    trigger="hover"
    :show-after="120"
    :hide-after="80"
    popper-class="preview-source-popper"
  >
    <template #reference>
      <button
        type="button"
        class="preview-source__trigger"
        data-testid="preview-call-source"
        :aria-label="t('exampleEditor.previewSourceAria')"
        :title="t('exampleEditor.previewSourceAria')"
      >
        <el-icon><InfoFilled /></el-icon>
      </button>
    </template>
    <div class="preview-source" data-testid="preview-call-source-detail">
      <p class="preview-source__main">
        {{ t('exampleEditor.previewSource', { time: formatTime(ctx.created_at) }) }}
      </p>
      <p class="preview-source__hint">{{ t('exampleEditor.previewSourceHint') }}</p>
      <button
        v-if="canOpenLog"
        type="button"
        class="preview-source__link"
        data-testid="preview-call-source-log"
        @click="emit('open-log')"
      >
        {{ t('exampleEditor.previewSourceLog') }}
      </button>
    </div>
  </el-popover>
</template>

<script setup lang="ts">
import { useI18n } from 'vue-i18n'
import { formatTime } from '@/utils/datetime'
import { InfoFilled } from '@/components/icons'
import type { LastRequestContext } from '@/api/logs'

defineProps<{
  /** 最近一次调用；null 时不渲染（无记录的场景由预览错误区提示） */
  ctx: LastRequestContext | null
  /** 有项目/接口上下文时才给「查看调用日志」入口 */
  canOpenLog?: boolean
}>()

const emit = defineEmits<{ (e: 'open-log'): void }>()

const { t } = useI18n()
</script>

<style scoped>
/* 悬浮触发图标：高度与预览标题行的放大按钮一致，不参与正文高度分配。 */
.preview-source__trigger {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  padding: 0;
  border: 0;
  border-radius: 4px;
  background: transparent;
  color: var(--code-text-secondary, #909399);
  cursor: help;
}
.preview-source__trigger:hover {
  color: var(--code-text-hover, #c8c9cc);
  background: var(--code-bg-hover, rgba(255, 255, 255, 0.08));
}
.preview-source__trigger:focus-visible {
  outline: 2px solid var(--code-text-secondary, #909399);
  outline-offset: 1px;
}

/* 弹层内容（teleport 到 body，但元素仍带 scoped 属性） */
.preview-source {
  font-size: 12px;
  line-height: 1.6;
  color: var(--el-text-color-regular);
}
.preview-source p {
  margin: 0;
}
.preview-source__hint {
  margin-top: 2px !important;
  color: var(--el-text-color-secondary);
}
.preview-source__link {
  margin-top: 6px;
  padding: 0;
  border: 0;
  background: none;
  color: var(--el-color-primary);
  font-size: 12px;
  line-height: 1.5;
  cursor: pointer;
}
.preview-source__link:hover {
  text-decoration: underline;
}
.preview-source__link:focus-visible {
  outline: 2px solid var(--el-color-primary);
  outline-offset: 2px;
  border-radius: 2px;
}
:global(.el-popper.preview-source-popper) {
  box-sizing: border-box;
  max-width: calc(100vw - 24px);
  z-index: 4100 !important;
}
</style>
