<!--
  助手消息气泡。

  只负责展示与派发事件：手册锚点交给上层（dock 注入的 openManual），
  跳转交给上层（dock 的 router.push）。这样消息组件不依赖路由与 provide，
  以后放进别的容器（比如工作台侧栏）也能用。
-->
<template>
  <!-- 角色类写成静态可枚举的三元：模板串 `` `ai-msg--${role}` `` 会让
       page-style 守卫的 __dyn__ 哨兵判定「类名运行期不可知 → 可能是
       mp-query」，进而把下方的 v-html 误报进防护面。两支都是字面量，
      守卫可静态求值，判定即为真值。 -->
  <div class="ai-msg" :class="message.role === 'user' ? 'ai-msg--user' : 'ai-msg--assistant'">
    <div class="ai-bubble" :class="{ 'ai-bubble--loading': isLoading }">
      <div v-if="isLoading" class="ai-loading" role="status" aria-live="polite">
        <span class="ai-loading-spinner" aria-hidden="true" />
        <span>{{ message.loadingText }}</span>
      </div>
      <!-- 用户消息附图（懒加载缩略图；过期显示占位） -->
      <div v-if="message.images?.length" class="ai-msg-images">
        <template v-for="img in message.images" :key="img.id">
          <el-tooltip v-if="img.expired" :content="t('aiAssistant.imageExpired')" placement="top">
            <span class="ai-msg-image-expired" :aria-label="t('aiAssistant.imageExpired')">
              <el-icon><Picture /></el-icon>
            </span>
          </el-tooltip>
          <img
            v-else-if="imageUrls[img.id]"
            :src="imageUrls[img.id]"
            class="ai-msg-image"
            loading="lazy"
            :alt="t('aiAssistant.imageAlt')"
            :title="t('aiAssistant.imageOpen')"
            @click="openPreview(img.id)"
          />
          <span v-else class="ai-msg-image-loading" :aria-label="t('aiAssistant.imageLoading')" />
        </template>
      </div>
      <!--
        墓碑：动作卡被删除/取消后的终态行。taskId 仍保留在
        消息上，任务卡渲染不受影响；这里只说明这张卡已经结束。
      -->
      <p v-if="tombstoneStatus" class="ai-tombstone">
        <span class="ai-tombstone-dot" aria-hidden="true" />
        {{ tombstoneStatus === 'completed'
          ? t('aiAssistant.v2Status.completed')
          : t('aiAssistant.v2Status.cancelled') }}
      </p>
      <p v-if="message.content && message.role !== 'assistant'" class="ai-text">{{ message.content }}</p>
      <div v-else-if="message.content.trim()" class="ai-text markdown-body" v-html="renderedContent"></div>
      <p v-else-if="message.pending && !isLoading" class="ai-pending">{{ t('aiAssistant.thinking') }}</p>

      <div v-if="message.citations.length" class="ai-cites">
        <span class="ai-cites-label">{{ t('aiAssistant.citations') }}</span>
        <button
          v-for="c in message.citations"
          :key="c.anchor"
          type="button"
          class="ai-chip"
          :title="`${c.title} · ${t('aiAssistant.openManual')}`"
          @click="emit('open-manual', c.anchor)"
        >
          {{ citationLabel(c.title) }}
        </button>
      </div>

      <button
        v-if="message.navigate"
        type="button"
        class="ai-nav"
        @click="emit('navigate', message.navigate.route)"
      >
        <el-icon><Right /></el-icon>{{ t('aiAssistant.navigate') }}
      </button>

      <!--
        生成降级说明：答案照常给，但要说明"为什么没生成"。
        与 error 分开渲染：error 是"这轮失败了"，notice 是"降级了但仍有答案"。
      -->
      <!--
        计划目标徽标（目标/参考/未用到）——数据来自 plan.targets ∪
        context_usage 申报，经 meta 持久化，历史恢复后仍在。
      -->
      <div v-if="message.role === 'assistant' && message.planTargets.length" class="ai-plan-badges">
        <span
          v-for="b in message.planTargets"
          :key="b.clientId"
          class="ai-chip"
          :class="{
            'ai-chip--target': b.role === 'target',
            'ai-chip--unused': b.role === 'unused',
          }"
        >{{
          b.role === 'target' ? t('aiAssistant.planTarget', { name: b.clientId })
            : b.role === 'reference' ? t('aiAssistant.planRef', { name: b.clientId })
              : t('aiAssistant.planUnused', { name: b.clientId })
        }}</span>
      </div>

      <p v-if="message.notice" class="ai-notice">{{ message.notice }}</p>

      <p v-if="message.error !== null" class="ai-error">{{ errorText }}</p>

      <ActionCard
        v-if="message.action"
        :card="message.action"
        @confirm="emit('action-confirm', message.action)"
        @cancel="emit('action-cancel', message.action)"
        @grant="emit('action-grant', message.action)"
        @undo="emit('action-undo', message.action)"
        @retry="emit('action-retry', message.action)"
      />

      <!-- 服务端权限拒绝（本轮回答 / 历史恢复）→ 「去开启」提示卡。 -->
      <PermissionDeniedCard
        v-if="message.role === 'assistant' && message.permissionDenied.length"
        :actions="message.permissionDenied"
      />
    </div>
  </div>
  <AssistantImagePreview
    :open="previewOpen"
    :src="previewSrc"
    :alt="t('aiAssistant.imageAlt')"
    @close="closePreview"
  />
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, reactive, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { Picture, Right } from '@/components/icons'

import type { ChatItem } from '@/stores/assistant'
import type { ActionCardState } from '@/api/aiAssistant'
import { assistantImagePath } from '@/api/aiAssistant'
import api from '@/api/client'
import { renderAssistantMarkdown } from '@/utils/markdown'
import { stripSlugMarker } from '@/utils/manualSlug'
import ActionCard from './ActionCard.vue'
import AssistantImagePreview from './AssistantImagePreview.vue'
import PermissionDeniedCard from './PermissionDeniedCard.vue'

const props = defineProps<{ message: ChatItem }>()
const emit = defineEmits<{
  (e: 'open-manual', anchor: string): void
  (e: 'navigate', route: string): void
  (e: 'action-confirm', card: ActionCardState): void
  (e: 'action-cancel', card: ActionCardState): void
  (e: 'action-grant', card: ActionCardState): void
  (e: 'action-undo', card: ActionCardState): void
  (e: 'action-retry', card: ActionCardState): void
}>()

const { t } = useI18n()

/** 展示层剥离手册锚点标记（如 `（template-syntax）`），同时防御历史脏数据缺失 title。 */
function citationLabel(title: unknown): string {
  return typeof title === 'string' ? stripSlugMarker(title) : ''
}

/** 等待首包/规划结果：显示 spinner 胶囊；正文一到就让位给正常气泡。
 *  空白帧不算正文：旧后端/代理可能先送空串或换行，若用裸 content 判空，
 *  胶囊会在用户还没看到任何内容时就消失。 */
const isLoading = computed(() =>
  props.message.pending && !!props.message.loadingText && !props.message.content.trim(),
)

/**
 * 动作卡被摘除（取消 / 授权后继续 / 撤销）时，dock 现有路径只把
 * `msg.action` 置 null。这里补一条本地终态：已执行 → 已完成，其余 → 已取消。
 * 服务端墓碑优先：历史恢复的 kind=tombstone 直接读服务端终态，不靠事件补。
 */
const removedCardStatus = ref<'cancelled' | 'completed' | null>(null)
watch(
  () => props.message.action,
  (next, prev) => {
    if (prev && !next) {
      // grant 卡被摘除有两条语义（同意后继续 / 拒绝授权），组件拿不到区分
      // 依据，不能武断标终态；留给正文与后续消息说明。
      removedCardStatus.value = prev.kind === 'applied'
        ? 'completed'
        : prev.kind === 'grant' ? null : 'cancelled'
    } else if (next) {
      removedCardStatus.value = null
    }
  },
)
const tombstoneStatus = computed<'cancelled' | 'completed' | null>(() => {
  if (props.message.kind === 'tombstone') {
    return props.message.tombstoneStatus ?? 'cancelled'
  }
  if (props.message.kind === 'action_card' && !props.message.action) {
    return removedCardStatus.value
  }
  return null
})

/* 用户消息附图（GET 需要 Bearer，<img src> 带不了头，先拉 blob） ---- */
const imageUrls = reactive<Record<string, string>>({})
const loadingImages = new Set<string>()
let imagesDisposed = false

async function loadThumb(id: string) {
  if (imageUrls[id] || loadingImages.has(id) || imagesDisposed) return
  loadingImages.add(id)
  try {
    const res = await api.get(assistantImagePath(id, true), {
      responseType: 'blob',
      silent: true,
    })
    if (imagesDisposed) return
    imageUrls[id] = URL.createObjectURL(res.data)
  } catch {
    /* 图片可能已被清理：保留占位，不打断消息渲染 */
  } finally {
    loadingImages.delete(id)
  }
}

watch(
  () => props.message.images,
  (images) => {
    for (const img of images ?? []) {
      if (!img.expired) void loadThumb(img.id)
    }
  },
  { immediate: true },
)

const previewOpen = ref(false)
const previewSrc = ref<string | null>(null)
let previewObjectUrl: string | null = null
let previewSequence = 0

function releasePreviewObjectUrl() {
  if (previewObjectUrl) {
    URL.revokeObjectURL(previewObjectUrl)
    previewObjectUrl = null
  }
}

async function openPreview(id: string) {
  const thumb = imageUrls[id]
  if (!thumb) {
    ElMessage.error(t('aiAssistant.imageOpenFailed'))
    return
  }
  const sequence = ++previewSequence
  // 先展示已加载的缩略图，再异步换成原图；用户点击后立即有反馈。
  previewSrc.value = thumb
  previewOpen.value = true
  try {
    const res = await api.get(assistantImagePath(id), {
      responseType: 'blob',
      silent: true,
    })
    const url = URL.createObjectURL(res.data)
    if (sequence !== previewSequence) {
      URL.revokeObjectURL(url)
      return
    }
    releasePreviewObjectUrl()
    previewObjectUrl = url
    previewSrc.value = url
  } catch {
    // 原图加载失败时保留缩略图，预览仍然可用。
  }
}

function closePreview() {
  previewSequence++
  previewOpen.value = false
  previewSrc.value = null
  releasePreviewObjectUrl()
}

onBeforeUnmount(() => {
  imagesDisposed = true
  previewSequence++
  releasePreviewObjectUrl()
  for (const url of Object.values(imageUrls)) URL.revokeObjectURL(url)
})

/** 助手回答按 markdown 排版（用户自己的消息保持纯文本，避免把输入内容
 *  当标记渲染）。renderAssistantMarkdown 已转义原始 HTML 并限制链接协议。 */
const renderedContent = computed(() =>
  props.message.role === 'assistant' ? renderAssistantMarkdown(props.message.content) : '',
)

/**
 * 错误码 → 文案。空串表示「后端没给文案」（网络中断 / 帧损坏），
 * 与 null（无错误）是两回事，见 stores/assistant.ts 的 ChatItem 注释。
 */
const errorText = computed(() => {
  const code = props.message.error
  if (!code) return t('aiAssistant.error')
  if (code === 'ai_not_configured') return t('aiAssistant.notConfigured')
  if (code === 'llm_failed') return t('aiAssistant.error')
  return code
})
</script>

<style scoped>
.ai-msg {
  display: flex;
  margin-bottom: 12px;
}
.ai-msg--user {
  justify-content: flex-end;
}
.ai-bubble {
  max-width: 86%;
  padding: 8px 12px;
  border-radius: var(--mp-radius-md);
  font-size: 13px;
  line-height: 1.6;
  color: var(--mp-color-text-primary);
  background: var(--mp-color-bg-soft);
  overflow-wrap: anywhere;
}
.ai-msg--assistant .ai-bubble {
  background: var(--mp-color-bg-card);
  border: 1px solid var(--mp-color-border-light);
}
/* 加载态：气泡外壳让位给蓝色胶囊，避免「白框里再套一个蓝胶囊」的双层边框。
   必须带上 .ai-msg--assistant：上面的 `.ai-msg--assistant .ai-bubble`
   （scoped 后 0,3,0）会压过单类选择器（0,2,0），实测外层残留卡片底色 + 1px 边框。 */
.ai-msg--assistant .ai-bubble.ai-bubble--loading {
  max-width: 100%;
  padding: 0;
  border: 0;
  background: transparent;
}
.ai-loading {
  display: inline-flex;
  align-items: center;
  gap: 9px;
  padding: 8px 14px;
  border: 1px solid #d8e5fb;
  border-radius: 999px;
  background: #eef4ff;
  color: #3b5b86;
  font-size: 13px;
  font-weight: 500;
  line-height: 1.5;
}
.ai-loading-spinner {
  flex: 0 0 auto;
  width: 14px;
  height: 14px;
  border: 2px solid #c7d8f2;
  border-top-color: #2563eb;
  border-radius: 50%;
  animation: ai-loading-spin .8s linear infinite;
}
@keyframes ai-loading-spin {
  to { transform: rotate(360deg); }
}
@media (prefers-reduced-motion: reduce) {
  .ai-loading-spinner { animation: none; }
}
.ai-text {
  margin: 0;
  white-space: pre-wrap;
}
/* 助手 markdown：块级元素自带换行，不能再吃 pre-wrap 的空白节点。 */
.markdown-body {
  white-space: normal;
}
/* 助手 markdown：标准 Markdown 排版（顶格段落 + 悬挂缩进列表）。
   序号标记固定放盒子外侧，避免松散列表 `<li><p>...</p></li>` 把序号折成单独一行。 */
.markdown-body :deep(p) { margin: 6px 0; }
.markdown-body :deep(li > p) { margin: 2px 0; }
/* 首/末子元素的边距归零（与 ManualDrawer 的 markdown 规则同形，已登记
   在 page-style 的 LOCAL_SHAPE_ALLOW：`:first-child` 是结构伪类，本地
   样式默认禁止，理由与哈希钉在守卫里）。 */
.markdown-body :deep(> :first-child) { margin-top: 0; }
.markdown-body :deep(> :last-child) { margin-bottom: 0; }
/* 用户消息附图 */
.ai-msg-images { display:flex; flex-wrap:wrap; gap:6px; margin-bottom:6px; }
.ai-msg-image,
.ai-msg-image-expired,
.ai-msg-image-loading { width:72px; height:72px; border-radius:8px; border:1px solid var(--mp-color-border-light); object-fit:cover; }
.ai-msg-image { cursor:zoom-in; }
.ai-msg-image-expired,
.ai-msg-image-loading { display:inline-flex; align-items:center; justify-content:center; background:var(--mp-color-bg-soft); color:var(--mp-color-text-secondary); }
.markdown-body :deep(ol),
.markdown-body :deep(ul) { margin: 6px 0; padding-left: 1.85em; list-style-position: outside; }
.markdown-body :deep(ol ol),
.markdown-body :deep(ol ul),
.markdown-body :deep(ul ol),
.markdown-body :deep(ul ul) { margin: 3px 0; padding-left: 1.4em; }
.markdown-body :deep(li) { margin: 3px 0; }
.markdown-body :deep(h1), .markdown-body :deep(h2), .markdown-body :deep(h3),
.markdown-body :deep(h4) { margin: 10px 0 6px; line-height: 1.35; }
.markdown-body :deep(h1) { font-size: 16px; }
.markdown-body :deep(h2) { font-size: 15px; }
.markdown-body :deep(h3), .markdown-body :deep(h4) { font-size: 13px; }
.markdown-body :deep(code) {
  padding: 1px 4px;
  border-radius: 4px;
  background: var(--mp-color-bg-soft);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
}
.markdown-body :deep(pre) {
  margin: 8px 0;
  padding: 9px 10px;
  max-height: 320px;
  overflow: auto;
  border: 1px solid var(--mp-color-border-light);
  border-radius: 8px;
  background: #f6f8fc;
}
.markdown-body :deep(pre code) { padding: 0; background: transparent; }
/* 语法高亮（json/html/xml 等）：.hljs-* 只由 renderAssistantMarkdown 产出，
   取色与产品语义色同族，浅底 #f6f8fc 上对比度均 ≥ 4.5:1。 */
.markdown-body :deep(.hljs-comment),
.markdown-body :deep(.hljs-quote) { color: #64748b; font-style: italic; }
.markdown-body :deep(.hljs-keyword),
.markdown-body :deep(.hljs-selector-tag),
.markdown-body :deep(.hljs-literal),
.markdown-body :deep(.hljs-section) { color: #7c3aed; }
.markdown-body :deep(.hljs-string),
.markdown-body :deep(.hljs-regexp),
.markdown-body :deep(.hljs-addition) { color: #0f766e; }
.markdown-body :deep(.hljs-number),
.markdown-body :deep(.hljs-symbol),
.markdown-body :deep(.hljs-bullet) { color: #b45309; }
.markdown-body :deep(.hljs-title),
.markdown-body :deep(.hljs-name),
.markdown-body :deep(.hljs-attr),
.markdown-body :deep(.hljs-attribute),
.markdown-body :deep(.hljs-variable),
.markdown-body :deep(.hljs-template-variable) { color: #1d4ed8; }
.markdown-body :deep(.hljs-built_in),
.markdown-body :deep(.hljs-type) { color: #0e7490; }
.markdown-body :deep(.hljs-meta) { color: #8b5cf6; }
.markdown-body :deep(.hljs-tag) { color: #64748b; }
.markdown-body :deep(blockquote) {
  margin: 8px 0;
  padding: 2px 10px;
  border-left: 3px solid var(--mp-color-border-light);
  color: var(--mp-color-text-secondary);
}
.markdown-body :deep(table) {
  display: block;
  overflow-x: auto;
  margin: 8px 0;
  border-collapse: collapse;
}
.markdown-body :deep(th), .markdown-body :deep(td) {
  padding: 4px 8px;
  border: 1px solid var(--mp-color-border-light);
}
.markdown-body :deep(a) { color: var(--mp-color-primary, #2563eb); }
.markdown-body :deep(hr) { margin: 10px 0; border: 0; border-top: 1px solid var(--mp-color-border-light); }
.ai-pending {
  margin: 0;
  color: var(--mp-color-text-secondary);
}
.ai-cites {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  margin-top: 8px;
}
.ai-cites-label {
  font-size: 11px;
  color: var(--mp-color-text-secondary);
}
.ai-chip {
  padding: 2px 8px;
  border: 1px solid var(--mp-color-border);
  border-radius: 999px;
  background: var(--mp-color-primary-soft);
  color: var(--mp-color-primary);
  font-size: 11px;
  cursor: pointer;
}
/*
 * 单行胶囊：长手册标题曾在 chip 内部折成两行，底部引用块看起来像乱码。
 * 只作用于引用 chip —— 计划徽标也复用 .ai-chip，但它是没有 title 的 span，
 * 截断后长 client_id 无法查看全文。
 */
.ai-cites .ai-chip {
  min-width: 0;
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ai-chip:hover {
  border-color: var(--mp-color-primary);
}
/* 计划目标徽标。徽标不可点（纯申报披露），与 citations chip 区分开。 */
.ai-plan-badges {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-top: 8px;
}
.ai-plan-badges .ai-chip {
  cursor: default;
}
.ai-plan-badges .ai-chip:hover {
  border-color: var(--mp-color-border);
}
.ai-plan-badges .ai-chip--unused {
  background: transparent;
  color: var(--mp-color-text-secondary);
}
.ai-nav {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  margin-top: 8px;
  padding: 4px 10px;
  border: 1px solid var(--mp-color-primary);
  border-radius: var(--mp-radius-sm);
  background: transparent;
  color: var(--mp-color-primary);
  font-size: 12px;
  cursor: pointer;
}
.ai-nav:hover {
  background: var(--mp-color-primary-soft);
}
.ai-notice {
  margin: 8px 0 0;
  padding: 8px 10px;
  /* 系统既定的提示形态是全框浅底（.el-alert / .ai-nav 同族），不是左侧色条：
     左侧 3px 色条在这个系统里没有先例，而且正是「AI 生成界面」的典型记号。
     文字仍吃 --mp-chip-template（浅黄底上约 4.7:1，达 WCAG AA）。 */
  border: 1px solid var(--mp-color-border-light);
  border-radius: var(--mp-radius-sm);
  background: var(--mp-color-warning-soft);
  color: var(--mp-chip-template);
  font-size: 12px;
  line-height: 1.5;
}

.ai-error {
  margin: 6px 0 0;
  color: var(--mp-color-danger);
  font-size: 12px;
}

/* 墓碑：动作卡结束后的终态行。不用左侧色条（本系统没有这种先例），
   用一枚中性圆点 + 次要文字，与正文保持同一视觉层级。 */
.ai-tombstone {
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 0;
  color: var(--mp-color-text-secondary);
  font-size: 12px;
  line-height: 1.5;
}
.ai-tombstone-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--mp-color-text-secondary);
  flex: 0 0 auto;
}
</style>
