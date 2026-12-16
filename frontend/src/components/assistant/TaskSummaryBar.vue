<!--
  同会话多任务摘要条。
  只负责定位与选择，不放任何写动作：服务端任务列表是状态/目标/步数的事实源，
  当前任务由 dock 持有。失败与截断都必须显式降级，不能假装列表完整。
-->
<template>
  <nav class="ai-task-summary" :aria-label="t('aiAssistant.v2TaskSummaryTitle')">
    <p v-if="error" class="ai-task-summary-note is-error">{{ t('aiAssistant.v2TaskSummaryError') }}</p>
    <p v-else-if="loading && !tasks.length" class="ai-task-summary-note">{{ t('aiAssistant.v2TaskSummaryLoading') }}</p>
    <ol v-else class="ai-task-summary-list">
      <li v-for="task in tasks" :key="task.id">
        <button
          type="button"
          class="ai-task-summary-item"
          :class="{ 'is-current': task.id === currentTaskId }"
          :aria-current="task.id === currentTaskId ? 'true' : undefined"
          :title="goalText(task)"
          @click="emit('select', task.id)"
        >
          <span class="ai-task-summary-goal">{{ goalText(task) }}</span>
          <span class="ai-task-summary-meta">
            <span class="ai-task-summary-status">{{ statusText(task.status) }}</span>
            <span class="ai-task-summary-steps">{{ stepsText(task) }}</span>
          </span>
        </button>
      </li>
    </ol>
    <p v-if="truncated" class="ai-task-summary-note">{{ t('aiAssistant.v2TaskSummaryTruncated') }}</p>
  </nav>
</template>

<script setup lang="ts">
import { useI18n } from 'vue-i18n'
import type { V2Task } from '@/api/aiAssistantV2'
import { taskProgress } from '@/components/assistant/taskFocus'

defineProps<{
  tasks: V2Task[]
  currentTaskId: string | null
  loading: boolean
  error: boolean
  truncated: boolean
}>()

const emit = defineEmits<{
  (e: 'select', id: string): void
}>()

const { t, te } = useI18n()

function goalText(task: V2Task): string {
  return task.goal || task.summary
}

/** 未知状态显示原始值：不能把 i18n 键名渲染给用户。 */
function statusText(status: string): string {
  const key = 'aiAssistant.v2Status.' + status
  return te(key) ? t(key) : status
}

function stepsText(task: V2Task): string {
  const { done, total } = taskProgress(task)
  return t('aiAssistant.v2TaskSummarySteps', { done, total })
}
</script>

<style scoped>
/* 窄屏（390px）：条内横向滚动，页面本身不产生横向滚动。 */
.ai-task-summary { display:flex; flex:0 0 auto; flex-direction:column; gap:4px; min-width:0; padding:6px 14px; border-bottom:1px solid var(--mp-color-border-light); background:var(--mp-color-bg-soft); }
.ai-task-summary-list { display:flex; align-items:center; gap:8px; min-width:0; margin:0; padding:0 0 2px; list-style:none; overflow-x:auto; }
.ai-task-summary-list li { flex:0 0 auto; min-width:0; }
.ai-task-summary-item { display:inline-flex; align-items:center; gap:6px; max-width:min(240px, 70vw); min-width:0; padding:4px 9px; border:1px solid var(--mp-color-border-light); border-radius:999px; background:var(--mp-color-bg-card); color:var(--mp-color-text-regular); font-size:11px; cursor:pointer; }
.ai-task-summary-item:hover { border-color:var(--mp-color-border-strong); color:var(--mp-color-text-primary); }
.ai-task-summary-item.is-current { border-color:var(--mp-color-text-primary); color:var(--mp-color-text-primary); font-weight:600; }
.ai-task-summary-goal { min-width:0; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
.ai-task-summary-meta { display:inline-flex; flex:0 0 auto; align-items:center; gap:5px; color:var(--mp-color-text-secondary); font-size:10px; }
.ai-task-summary-status { white-space:nowrap; }
.ai-task-summary-steps { white-space:nowrap; }
.ai-task-summary-note { margin:0; color:var(--mp-color-text-secondary); font-size:11px; }
.ai-task-summary-note.is-error { color:var(--mp-color-danger); }
</style>
