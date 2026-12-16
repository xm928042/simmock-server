<!--
  资源响应卡：`format === 'asset'` 时替代 Monaco 正文编辑器。
  口径（用户拍板，改之前先读）：
  1. **卡片只留输入**：标题 + 「资源 ID」输入框 + 从资源库选择。资源名称、
  缩略图、类型大小、引用数、下发方式一律不在卡里 —— 响应预览负责回显。
  2. **错误只在预览里**：非法 ID 时卡片只描红边框，不写任何红字、不显示
  帮助文本、不做「已选择/未填写/格式错误」徽标。原因由预览区解释。
  3. **清除收进输入框**：输入框右侧一个小 ×，不再有「移除引用」按钮。
  4. **直接提交**：没有「候选 → 应用」两步。选资源或输入即写正文；值为空时
  写空串（等价于移除引用，父级会同时清掉模板级下发覆盖）。
  本组件不碰父级 `form`：正文通过 `update:body` 交给 ExampleEditor，
  保存 / 脏标记 / 资源解析仍由父级统一裁决。
-->
<template>
  <section
    class="arc"
    :aria-label="t('exampleEditor.assetCardAria')"
    data-testid="tpl-asset-card"
  >
    <header class="arc-head">
      <!-- 不是 heading：本卡是页面内子区块，heading 标签会让全站标题大纲连不上；
           section 已有 aria-label 提供可访问名。 -->
      <div class="arc-title">{{ t('exampleEditor.assetCardTitle') }}</div>
      <p class="arc-subtitle">{{ t('exampleEditor.assetCardSubtitle') }}</p>
    </header>

    <div class="arc-field">
      <div class="arc-field-top">
        <label class="arc-label" for="arc-asset-id">{{ t('exampleEditor.assetIdLabel') }}</label>
        <span class="arc-counter" aria-hidden="true">{{ draft.length }} / 128</span>
      </div>
      <div class="arc-row">
        <div class="arc-input-wrap" :class="{ 'is-invalid': showInvalid, 'is-readonly': readonly }">
          <span class="arc-prefix" aria-hidden="true">asset:</span>
          <input
            id="arc-asset-id"
            ref="inputEl"
            class="arc-input"
            data-testid="tpl-asset-ref-input"
            type="text"
            autocomplete="off"
            spellcheck="false"
            :value="draft"
            :placeholder="t('exampleEditor.assetIdPlaceholder')"
            :readonly="readonly"
            :aria-invalid="showInvalid ? 'true' : 'false'"
            :aria-errormessage="showInvalid ? 'asset-preview-error' : undefined"
            @input="onInput"
            @compositionstart="composing = true"
            @compositionend="onCompositionEnd"
            @blur="onBlur"
            @keydown.enter.prevent="onEnter"
          >
          <span v-if="refState === 'loading'" class="arc-spinner" aria-hidden="true" />
          <button
            v-if="!readonly && draft"
            type="button"
            class="arc-clear"
            data-testid="tpl-asset-clear"
            :aria-label="t('exampleEditor.assetClearAria')"
            :title="t('exampleEditor.assetClearAria')"
            @click="onClear"
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                 stroke-linecap="round" aria-hidden="true">
              <path d="m6 6 12 12M18 6 6 18" />
            </svg>
          </button>
        </div>
        <button
          type="button"
          class="arc-pick"
          data-testid="tpl-asset-pick-btn"
          :disabled="readonly"
          @click="emit('pick')"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"
               stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="3" y="4" width="18" height="16" rx="2" />
            <path d="m3 15 5-4 4 3 3-2 6 5" />
            <circle cx="8.5" cy="9" r="1.5" />
          </svg>
          {{ t('exampleEditor.assetPickFromLibrary') }}
        </button>
      </div>
    </div>
  </section>
</template>

<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { assetRefInputOf, isAssetRefPrefixed, parseAssetRef, trimAssetSpace } from '@/utils/assetLibrary'

type RefState = 'idle' | 'loading' | 'ready' | 'error' | 'restricted'

const props = defineProps<{
  /** 正文原文；整串只允许 asset:<id>（父级保存/预览的唯一真源）。 */
  body: string
  /** 父级加载所引用资源的状态；loading 时输入框内显示 spinner。 */
  refState: RefState
  readonly?: boolean
}>()

const emit = defineEmits<{
  (e: 'pick'): void
  (e: 'remove'): void
  (e: 'update:body', value: string): void
}>()

const { t } = useI18n()
const inputEl = ref<HTMLInputElement | null>(null)

/** 输入框只显示 `asset:` 之后的部分；非法原文（如 `hello`）也按这段展示。 */
function draftOf(body: string): string {
  return assetRefInputOf(body)
}

const draft = ref(draftOf(props.body))

/**
 * 红框只在「看起来已经输完」时出现：失焦 / Enter / 外部载入的非法正文。
 * 打字过程中不闪红 —— 与「错误只在预览里」配套，输入时预览会实时解释原因。
 */
const touched = ref(false)
const invalid = computed(() => {
  const parsed = parseAssetRef(props.body)
  return parsed.kind === 'bad-id' || parsed.kind === 'bad-shape'
})
const showInvalid = computed(() => touched.value && invalid.value)

/**
 * 外部改动（载入 example / AI 回填 / 预览恢复）同步进输入框。
 * @returns 是否把非规范正文改写成了规范形态。
 */
function syncBodyFromProp(next: string): boolean {
  const text = draftOf(next)
  if (text !== draft.value) draft.value = text
  /*
   * 外部正文可能不是规范形态（asset:asset:7、夹零宽字符、前缀后带空格）。
   * 输入框已经显示归一后的 ID，正文必须跟着归一 —— 否则界面看着有效，
   * Ctrl+S 保存的却是脏串。
   * 只在「确实以 asset: 前缀开头且能归一出非空 ID」时回写：
   * `hello` 这类形态错误不能被改写成 asset:hello；
   * `asset:` 这种缺 ID 的输入保持原样，由预览解释，不能悄悄清空。
   */
  const canonical = text === '' ? '' : `asset:${text}`
  /* 只读视图里不能回写正文：红框必须继续亮着，与预览里的错误一致
     （否则只读打开的存量脏数据会「输入框干净、预览报错」）。 */
  const corrected = text !== '' && !props.readonly
    && isAssetRefPrefixed(next) && canonical !== trimAssetSpace(next)
  if (corrected) emitBody(text)
  const parsed = parseAssetRef(next)
  const focused = document.activeElement === inputEl.value
  if (!focused) touched.value = parsed.kind === 'bad-id' || parsed.kind === 'bad-shape'
  return corrected
}

watch(() => props.body, syncBodyFromProp)

function emitBody(value: string) {
  if (props.readonly) return
  emit('update:body', value === '' ? '' : `asset:${value}`)
}

/* IME 组合期间不要归一/回写：改写 el.value 会中断组合输入。 */
const composing = ref(false)

function commitInput(el: HTMLInputElement) {
  /*
   * 粘整串 asset:123 时不叠成 asset:asset:123：资源库/引用单元格复制的就是
   * 整串，输入框里的 prefix 只是视觉固定位。
   * ⚠️ 归一必须发生在**输入时**，不能只等失焦：Ctrl/Cmd+S 保存不会触发
   * blur，等到那时才剥前缀就会把 `asset:asset:123` 写进正文并保存
   * 。只有真的粘了前缀才回写输入框，正常打字
   * 不碰光标。
   */
  const normalized = assetRefInputOf(el.value)
  if (normalized !== el.value) el.value = normalized
  draft.value = normalized
  touched.value = false
  emitBody(normalized)
}

function onInput(e: Event) {
  const el = e.target as HTMLInputElement
  if (composing.value) {
    // 组合中的中间串只回显，不提交；compositionend 再走完整归一。
    draft.value = el.value
    touched.value = false
    return
  }
  commitInput(el)
}

function onCompositionEnd(e: CompositionEvent) {
  composing.value = false
  // 部分浏览器在 compositionend 之后不再补 input，必须在这里提交最终值。
  if (e.target instanceof HTMLInputElement) commitInput(e.target)
}

function normalizeDraft() {
  // 与 onInput 共用同一份归一（单一真源）；这里兜住外部载入 / 手打前缀。
  const trimmed = assetRefInputOf(draft.value)
  if (trimmed !== draft.value) {
    draft.value = trimmed
    emitBody(trimmed)
  }
}

function onBlur() {
  normalizeDraft()
  touched.value = true
}

function onEnter() {
  normalizeDraft()
  touched.value = true
}

function onClear() {
  draft.value = ''
  touched.value = false
  emit('remove')
  nextTick(() => inputEl.value?.focus())
}

onMounted(() => {
  /*
   * 首次挂载就可能拿到非规范正文（历史数据 / 从聊天窗口粘进正文的零宽字符）：
   * watch 只盯之后的变化，不覆盖初值 —— 卡片会显示 392、预览却按原始脏串
   * 报「格式不正确」，两块界面互相打架。
   * 回写成功后正文已是规范形态，红框不该再亮。
   */
  const corrected = syncBodyFromProp(props.body)
  touched.value = corrected ? false : invalid.value
})
</script>

<style scoped>
.arc {
  box-sizing: border-box;
  padding: 14px;
  border: 1px solid var(--code-border);
  border-radius: var(--mp-radius-lg);
  background: var(--code-bg-soft);
  color: var(--code-text);
  font-size: 13px;
}

.arc-head { display: flex; flex-direction: column; gap: 4px; }
.arc-title {
  margin: 0;
  font-size: 15px;
  font-weight: 600;
  line-height: 1.3;
}
.arc-subtitle {
  margin: 0;
  color: var(--code-text-secondary);
  font-size: 12px;
  line-height: 1.5;
}

.arc-field { margin-top: 16px; }
.arc-field-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  margin-bottom: 6px;
}
.arc-label {
  color: var(--code-text-secondary);
  font-size: 12px;
  font-weight: 500;
}
.arc-counter {
  color: var(--code-text-secondary);
  font-family: ui-monospace, monospace;
  font-size: 11px;
  font-variant-numeric: tabular-nums;
}

.arc-row {
  display: flex;
  align-items: stretch;
  gap: 8px;
  min-width: 0;
}

.arc-input-wrap {
  display: flex;
  flex: 1 1 auto;
  align-items: center;
  gap: 2px;
  min-width: 0;
  height: 34px;
  padding: 0 8px;
  border: 1px solid var(--code-border);
  border-radius: var(--mp-radius-md);
  background: var(--code-bg);
  transition: border-color .15s, box-shadow .15s;
}
.arc-input-wrap:focus-within {
  border-color: var(--el-color-primary);
  box-shadow: 0 0 0 1px var(--el-color-primary) inset;
}
.arc-input-wrap.is-invalid { border-color: var(--el-color-danger); }
.arc-input-wrap.is-invalid:focus-within {
  border-color: var(--el-color-danger);
  box-shadow: 0 0 0 1px var(--el-color-danger) inset;
}
.arc-input-wrap.is-readonly { opacity: .72; }

.arc-prefix {
  flex: 0 0 auto;
  color: var(--code-text-secondary);
  font-family: ui-monospace, monospace;
  font-size: 12.5px;
}
.arc-input {
  flex: 1 1 auto;
  min-width: 0;
  height: 100%;
  padding: 0;
  border: 0;
  outline: 0;
  background: transparent;
  color: var(--code-text);
  font-family: ui-monospace, monospace;
  font-size: 13px;
}
.arc-input::placeholder { color: var(--code-text-secondary); opacity: .8; }

.arc-spinner {
  flex: 0 0 auto;
  width: 12px;
  height: 12px;
  border: 2px solid var(--code-border);
  border-top-color: var(--el-color-primary);
  border-radius: 50%;
  animation: arc-spin .8s linear infinite;
}
@keyframes arc-spin { to { transform: rotate(360deg); } }

.arc-clear {
  display: inline-flex;
  flex: 0 0 auto;
  align-items: center;
  justify-content: center;
  /* WCAG 2.2 AA 目标尺寸下限 24×24：20×20 的命中区在高 DPI / 触屏上太小。
     图标仍是 14px，视觉密度不变，只是可点区域放大。 */
  width: 24px;
  height: 24px;
  margin-left: 0;
  padding: 0;
  border: 0;
  border-radius: 4px;
  background: transparent;
  color: var(--code-text-secondary);
  cursor: pointer;
}
.arc-clear:hover { background: var(--code-bg-chip); color: var(--code-text); }
.arc-clear svg { width: 14px; height: 14px; }

.arc-pick {
  display: inline-flex;
  flex: 0 0 auto;
  align-items: center;
  justify-content: center;
  gap: 6px;
  height: 34px;
  padding: 0 12px;
  border: 1px solid var(--code-border);
  border-radius: var(--mp-radius-md);
  background: var(--code-bg);
  color: var(--code-text);
  font-size: 12.5px;
  white-space: nowrap;
  cursor: pointer;
}
/* 本地样式守卫禁结构伪类：禁用态用同特异度的后置规则压回底色。 */
.arc-pick:hover { background: var(--code-bg-chip); }
.arc-pick:disabled { opacity: .55; cursor: not-allowed; background: var(--code-bg); }
.arc-pick svg { width: 16px; height: 16px; }

@media (max-width: 560px) {
  .arc-row { flex-direction: column; }
  .arc-pick { width: 100%; }
}
</style>
