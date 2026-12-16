<!--
  资源引用串单元格
  ## 为什么抽成组件
  「资源 ID」这一列在**两个地方**都要出现：资源库页的列表、响应编辑器里的
  「选择资源」弹窗。原先它连同 `REF_HINT` / `onCopyRef` / `.al-ref` 样式
  全部内联在 `AssetLibraryView.vue` 里 —— 要在弹窗里显示同样的东西，
  抄第二份就等于给自己埋一个「文案改了一处、另一处没改」的坑。
  ## 显示的是 `asset:<id>` 而不是裸数字
  用户往响应模板「资源」格式正文里要粘的就是这一整串（后端严格口径见
  `services/asset_refs.py::_STRICT_RE`）。只给个 `12`，他还得自己拼语法，
  等于没解决问题。
  ## 点一下复制，且成功要说清复制的是哪一串
  页面上不止一个资源，只弹「已复制」用户不知道复制了谁。
  失败也必须提示 —— 非安全上下文（http 局域网）下 `copyToClipboard` 会抛，
  不提示等于「点了没反应」。
  ## 刻意不做的事
  **不进权限 gate**：只读用户（viewer / 公开项目访客）同样要在
  响应模板里引用资源，复制不是「操作」。
  **不用 el-tooltip**：title 属性在窄屏与键盘焦点下都能出提示，
  而这一格本来就窄，塞不下 tooltip 的定位层还容易挡住隔壁列。
-->
<template>
  <button type="button" class="ar-ref" :title="fullHint" @click.stop="onCopy">
    {{ displayText }}
  </button>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { copyToClipboard } from '@/utils/clipboard'
import { shortId } from '@/utils/shortId'

const { t } = useI18n()

const props = defineProps<{ id: string | number }>()

/**
 * 用 computed 而非模块级常量：切语言时提示要跟着变
 */
const refHint = computed(() => t('assets.refHint'))
const fullHint = computed(() => `${refText.value} · ${refHint.value}`)

const refText = computed(() => `asset:${props.id}`)
const displayText = computed(() => `asset:${shortId(props.id)}`)

async function onCopy() {
  try {
    // 读 `.value` 取**当下**的 id：这里若写成模块级常量，复制的就是上一行的
    await copyToClipboard(refText.value)
    ElMessage.success(t('assets.refCopied', { ref: refText.value }))
  } catch {
    // 非安全上下文/旧浏览器下 copyToClipboard 会抛；不提示等于点了没反应
    ElMessage.error(t('common.copy.failed'))
  }
}
</script>

<style scoped>
/* 等宽显示：它是一段代码，不是一串数字。
   仓里没有全局等宽类（`.mono` 是 ProjectListView 的 scoped），
   所以按各组件既有口径就地写一条（与 TemplateEditor/MatchCondRow 同一份
   font-family）；原生 button 的边框/背景全抹掉。 */
.ar-ref {
  display: inline-block;
  max-width: 100%;
  padding: 0;
  border: none;
  background: none;
  cursor: pointer;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  line-height: 1.4;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  color: var(--mp-color-primary);
}
.ar-ref:hover {
  text-decoration: underline;
}
</style>