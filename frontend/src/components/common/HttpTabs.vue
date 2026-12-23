<!--
  共享 HTTP 请求页签条。
  只负责「页签条」：试一试请求卡与数据银行新建操作的接口请求都把页签数据传进来，
  组件按 idPrefix 输出 trc-* 或 op-* 旧类名/DOM id，避免现有 e2e/守卫整体重写。
  Pane 仍由调用方渲染（v-show 保住输入光标/撤销栈）。
  关键口径：
  徽标始终渲染：count 为 0/null 时 display:none 不占位，文字在按钮底块里居中；
  选中下划线挂在 label 文字的 ::after 上（宽度=文字宽），不加整块底色；
  键盘路径 ←/→/Home/End 收敛在这里，切页后 nextTick 聚焦新按钮。
-->
<template>
  <div :class="['htt-tabs', `${prefix}-tabs`]" role="tablist" :aria-label="resolvedAriaLabel">
    <button
      v-for="tab in tabs"
      :key="tab.key"
      type="button"
      :class="[
        'htt-tab',
        `${prefix}-tab`,
        { 'is-on': modelValue === tab.key },
      ]"
      role="tab"
      :id="`${prefix}-tab-${tab.key}`"
      :aria-controls="`${prefix}-pane-${tab.key}`"
      :aria-selected="modelValue === tab.key ? 'true' : 'false'"
      :tabindex="modelValue === tab.key ? 0 : -1"
      @click="emit('update:modelValue', tab.key)"
      @keydown="onKeydown($event, tab.key)"
    >
      <span class="htt-tab-label">{{ tab.label }}</span>
      <span
        v-if="tab.error"
        :class="['htt-tab-err', `${prefix}-tab-err`]"
        :aria-label="tab.errorAria"
      >!</span>
      <span
        v-else
        :class="['htt-tab-n', `${prefix}-tab-n`, { 'is-blank': !tab.count }]"
      >{{ tab.count || '' }}</span>
    </button>
  </div>
</template>

<script setup lang="ts">
import { computed, nextTick } from 'vue'

export interface HttpTabItem {
  key: string
  label: string
  count?: number | null
  error?: boolean
  errorAria?: string
}

const props = defineProps<{
  modelValue: string
  tabs: readonly HttpTabItem[]
  idPrefix: 'trc' | 'op'
  ariaLabel?: string
  "aria-label"?: string
  ariaLabelProp?: string
}>()

const emit = defineEmits<{
  (e: 'update:modelValue', value: string): void
}>()

const prefix = computed(() => props.idPrefix)
const resolvedAriaLabel = computed(() => props.ariaLabel ?? (props['aria-label'] as string | undefined) ?? props.ariaLabelProp ?? '')

function onKeydown(e: KeyboardEvent, key: string) {
  const keys = props.tabs.map((t) => t.key)
  const at = keys.indexOf(key)
  let next: string | undefined
  if (e.key === 'ArrowRight') next = keys[(at + 1) % keys.length]
  else if (e.key === 'ArrowLeft') next = keys[(at - 1 + keys.length) % keys.length]
  else if (e.key === 'Home') next = keys[0]
  else if (e.key === 'End') next = keys[keys.length - 1]
  else return
  e.preventDefault()
  emit('update:modelValue', next!)
  nextTick(() => document.getElementById(`${prefix.value}-tab-${next}`)?.focus())
}
</script>

<style scoped>
.htt-tabs { display: flex; align-items: flex-end; gap: 2px; min-width: 0; }
.htt-tab {
  position: relative; border: 0; border-bottom: 2px solid transparent;
  background: none; cursor: pointer; font: inherit;
  font-size: 12.5px; font-weight: 600; color: var(--code-text-secondary); padding: 6px 10px;
  border-radius: 6px 6px 0 0; display: inline-flex; align-items: center; gap: 0;
  white-space: nowrap;
}
.htt-tab:hover { color: var(--code-text-hover); background-color: var(--code-bg-hover); }
/* 选中下划线只覆盖 label 文字宽，与菜单 el-tabs 的 active-bar 同口径。
   不能按按钮宽度画线：有计数时按钮宽还含徽标（20px + gap 6px），线会拖出尾巴。
   下划线挂 label 的 ::after，bottom 负值把线压到按钮 border box 底部（6px padding + 2px 边框）。 */
.htt-tab.is-on {
  color: var(--code-tok-key);
  border-bottom-color: transparent;
}
.htt-tab-label { display: inline-flex; align-items: center; align-self: stretch; position: relative; }
.htt-tab.is-on .htt-tab-label::after {
  content: '';
  position: absolute;
  left: 0;
  right: 0;
  bottom: -8px;
  height: 2px;
  border-radius: 1px;
  background: var(--code-tok-key);
}
.htt-tab:focus-visible { outline: 2px solid var(--code-text-secondary); outline-offset: 1px; }
.htt-tab-n {
  min-width: 20px; max-width: 48px; height: 17px; box-sizing: border-box;
  display: inline-grid; place-items: center; padding: 0 5px; margin-left: 6px;
  font-size: 11px; font-weight: 600; color: var(--code-text-secondary); background: var(--code-bg-chip);
  border: 1px solid var(--code-border-strong); border-radius: 999px; line-height: 1;
  font-variant-numeric: tabular-nums;
  /* 勾选/取消时宽度平滑展开/收起，tab 名不瞬移 */
  transition: max-width 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
              min-width 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
              padding 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
              margin-left 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
              border-width 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
              opacity 120ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1));
}
.htt-tab.is-on .htt-tab-n { color: var(--code-tok-key); border-color: var(--code-border-selected); background: var(--code-bg-selected); }
.htt-tab-n.is-blank {
  max-width: 0; min-width: 0; padding: 0; border-width: 0; margin-left: 0;
  opacity: 0; overflow: hidden;
}
.htt-tab-err {
  font-size: 11px; font-weight: 700; color: var(--code-danger-text); background: var(--code-danger-bg);
  border-radius: 999px; width: 15px; height: 15px; display: inline-grid; place-items: center;
  line-height: 1; margin-left: 6px;
}

/* 旧类名兼容：模板同时挂稳定 htt-* 类与 trc/op 前缀类。关键视觉按 htt-* 命中；
   这里补齐 trc/op 同款声明，让旧选择器单独拿出来用时也不会掉回默认按钮。 */
.trc-tabs, .op-tabs { display: flex; align-items: flex-end; gap: 2px; min-width: 0; }
.trc-tab, .op-tab { display: inline-flex; align-items: center; gap: 0; }
.trc-tab-n, .op-tab-n { min-width: 20px; max-width: 48px; height: 17px; box-sizing: border-box; display: inline-grid; place-items: center; padding: 0 5px; margin-left: 6px; font-size: 11px; font-weight: 600; color: var(--code-text-secondary); background: var(--code-bg-chip); border: 1px solid var(--code-border-strong); border-radius: 999px; line-height: 1; font-variant-numeric: tabular-nums; transition: max-width 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)), min-width 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)), padding 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)), margin-left 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)), border-width 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)), opacity 120ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)); }
.trc-tab.is-on, .op-tab.is-on {
  color: var(--code-tok-key);
  border-bottom-color: transparent;
}
.trc-tab-n.is-blank, .op-tab-n.is-blank { max-width: 0; min-width: 0; padding: 0; border-width: 0; margin-left: 0; opacity: 0; overflow: hidden; }
.trc-tab-err, .op-tab-err { font-size: 11px; font-weight: 700; color: var(--code-danger-text); background: var(--code-danger-bg); border-radius: 999px; width: 15px; height: 15px; display: inline-grid; place-items: center; line-height: 1; margin-left: 6px; }
</style>
