<!--
  正文/查询串的键值行编辑器（0047）。Params、urlencoded、form-data 三个页签共用。
  ## 为什么不用现成的 KvEditor
  `KvEditor` 的 modelValue 是 `Record<string, string>` —— **dict 表达不了两件事**：
  ① 有序（表单字段的顺序有时是语义）；② 停用（关掉的参数不出现在 URL 里，但用户
  想让它留在表里，改个值再勾回来）。所以这里用有序数组 + enabled。
  ## 为什么这个组件必须是独立的 .vue
  两个源码形状钉子（capture-targets.test.mts）：
  它取 `BankOpDialog.vue` 里**第一条** `grid-template-columns`，并断言变量表恰好
  5 个 `role="columnheader"`。
  本组件的栅格与表头语义放进 BankOpDialog 会直接把那条测试打红。
  `ai-panel-shell.test.mts` 要求 BankOpDialog 模板里每个 `.db-*` 类都有 CSS。
  本组件的类都是自己的，不掺和。
-->
<template>
  <div class="bkr" :class="{ 'bkr--form_data': mode === 'form_data' }">
    <div class="bkr-row bkr-head">
      <span />
      <span>Key</span>
      <span v-if="mode === 'form_data'">{{ t('bodyKvRows.type') }}</span>
      <span>Value</span>
      <span />
    </div>
    <div v-for="(r, i) in rows" :key="i" class="bkr-row">
      <input
        type="checkbox" :checked="r.enabled" :disabled="readonly"
        :aria-label="t('bodyKvRows.enableRow', { n: i + 1 })"
        @change="onToggle(i, ($event.target as HTMLInputElement).checked)"
      >
      <div v-if="varsEnabled" class="bkr-var-key">
        <var-input
          :model-value="r.key"
          plain
          placeholder="Key"
          tone="dark"
          :readonly="readonly"
          :project-id="projectId"
          :api-id="apiId ?? null"
          :interface-vars="interfaceVars"
          :static-suggestions="mode === 'headers' ? headerKeySuggestions : []"
          :open-static-on-focus="mode === 'headers'"
          :scene="scene"
          :invalid="!!keyErrorOf(i, r)"
          @update:model-value="onKey(i, $event)"
        />
      </div>
      <input
        v-else
        class="bkr-in" type="text" :value="r.key" :disabled="readonly" placeholder="Key"
        :aria-label="t('bodyKvRows.keyAria', { n: i + 1 })"
        @input="onKey(i, ($event.target as HTMLInputElement).value)"
      >
      <select
        v-if="mode === 'form_data'" class="bkr-in bkr-type" :value="r.type ?? 'text'"
        :disabled="readonly" :aria-label="t('bodyKvRows.typeAria', { n: i + 1 })"
        @change="onType(i, ($event.target as HTMLSelectElement).value as 'text' | 'file')"
      >
        <option value="text">{{ t('bodyKvRows.typeText') }}</option>
        <option value="file">{{ t('bodyKvRows.typeFile') }}</option>
      </select>
      <!-- 文件行：Value 位放资产选择，不放文本输入 -->
      <div v-if="mode === 'form_data' && (r.type ?? 'text') === 'file'" class="bkr-file">
        <span v-if="r.assetName" class="bkr-file-name" :title="r.assetName">{{ r.assetName }}</span>
        <button type="button" class="bkr-file-btn" :disabled="readonly" @click="pickAsset(i)">
          {{ r.assetId ? t('bodyKvRows.replaceFile') : t('bodyKvRows.pickFile') }}
        </button>
      </div>
      <!-- 文本值：varsEnabled 时用 VarInput plain 支持 ${…} 预览/联想；
           文件行仍走上面的资产分支（文件行没有可解析的文本）。 -->
      <div v-else-if="varsEnabled" class="bkr-var-value">
        <var-input
          :model-value="r.value"
          plain
          placeholder="Value"
          tone="dark"
          :readonly="readonly"
          :project-id="projectId"
          :api-id="apiId ?? null"
          :interface-vars="interfaceVars"
          :static-suggestions="mode === 'headers' ? getHeaderValueSuggestions(r.key) : []"
          :open-static-on-focus="mode === 'headers' && getHeaderValueSuggestions(r.key).length > 0"
          :scene="scene"
          :invalid="!!errorOf(i, r)"
          @update:model-value="onValue(i, $event)"
        />
      </div>
      <input
        v-else class="bkr-in" type="text" :value="r.value" :disabled="readonly" placeholder="Value"
        :aria-label="t('bodyKvRows.valueAria', { n: i + 1 })"
        @input="onValue(i, ($event.target as HTMLInputElement).value)"
      >
      <button
        type="button" class="bkr-del" :disabled="readonly" :aria-label="t('bodyKvRows.deleteAria', { n: i + 1 })"
        @click="onRemove(i)"
      >
        <el-icon><delete /></el-icon>
      </button>
    </div>
    <button v-if="!readonly" type="button" class="bkr-add" @click="onAdd">
      <el-icon><plus /></el-icon>{{ mode === 'form_data' ? t('bodyKvRows.addField') : mode === 'headers' ? t('bodyKvRows.addHeader') : t('bodyKvRows.addParam') }}
    </button>

    <asset-picker v-model="pickerVisible" :project-id="projectId" @pick="onPicked" />
  </div>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
// ElMessage 不随 app.use(ElementPlus) 全局注册，必须显式导入（与 BankOpDialog 同）
import { ElMessage } from 'element-plus'
import { Delete, Plus } from '@/components/icons'
import AssetPicker from './AssetPicker.vue'
import VarInput from './VarInput.vue'
import type { Asset } from '@/api/assets'
import {
  COMMON_REQUEST_HEADER_NAMES,
  getHeaderValueSuggestions,
  type BodyFormRow,
} from '@/utils/httpBodyFormat'

const headerKeySuggestions = [...COMMON_REQUEST_HEADER_NAMES]

const props = defineProps<{
  modelValue: BodyFormRow[]
  /** params / urlencoded / headers 只有文本列；form_data 多一列类型，文件行走资产库 */
  mode: 'params' | 'urlencoded' | 'form_data' | 'headers'
  projectId: string
  readonly?: boolean
  varsEnabled?: boolean
  apiId?: string | null
  interfaceVars?: string[]
  /**
   * 字段级变量错误，key 与 TryRunner 的 flattenItems 同口径：
   * params 行是 `query.<key>` / `query_key.<i>`，headers 行是 `headers.<key>` / `headers_key.<i>`，
   * urlencoded/form-data 行是 `body_rows.<i>.value` / `body_rows.<i>.key`。
   */
  varErrors?: Record<string, string>
  /** 联想能力场景收口（透传给 VarInput）。 */
  scene?: import('@/utils/varSuggest').VarSuggestScene
}>()
const emit = defineEmits<{ (e: 'update:modelValue', v: BodyFormRow[]): void }>()
const { t } = useI18n()

const rows = computed(() => props.modelValue)
const pickerVisible = ref(false)
/** 正在给哪一行选文件。null 表示选择器没开。 */
const pickingIndex = ref<number | null>(null)

function commit(next: BodyFormRow[]) {
  emit('update:modelValue', next)
}
function onToggle(i: number, on: boolean) {
  const next = rows.value.slice()
  next[i] = { ...next[i], enabled: on }
  commit(next)
}
function onKey(i: number, v: string) {
  const next = rows.value.slice()
  next[i] = { ...next[i], key: v }
  commit(next)
}
function onValue(i: number, v: string) {
  const next = rows.value.slice()
  next[i] = { ...next[i], value: v }
  commit(next)
}
/**
 * 行级变量错误。key 口径必须与 TryRunner.flattenItems 一致：
 * Params 发送时是 query 字典（`query.<key>`），两种表单正文是行数组
 * （`body_rows.<i>.value`，用行号因为同名字段可以重复）。
 */
function errorOf(i: number, r: BodyFormRow): string | undefined {
  const errs = props.varErrors
  if (!errs) return undefined
  if (props.mode === 'params') return errs[`query.${r.key}`]
  if (props.mode === 'headers') return errs[`headers.${r.key}`]
  return errs[`body_rows.${i}.value`]
}
function keyErrorOf(i: number, r: BodyFormRow): string | undefined {
  const errs = props.varErrors
  if (!errs) return undefined
  if (props.mode === 'params') return errs[`query_key.${i}`] || errs[`query_key.${r.key}`]
  if (props.mode === 'headers') return errs[`headers_key.${i}`] || errs[`headers_key.${r.key}`]
  return errs[`body_rows.${i}.key`]
}
function onType(i: number, v: 'text' | 'file') {
  const next = rows.value.slice()
  // 切成文件时先不指资产：让用户显式选一个。留着旧的 assetId 会让他以为
  // 已经配好了，而那个资产可能根本不是他想发的那个。
  next[i] = { ...next[i], type: v, assetId: null, assetName: null }
  commit(next)
}
function onRemove(i: number) {
  const next = rows.value.slice()
  next.splice(i, 1)
  commit(next)
}
function onAdd() {
  commit([...rows.value, { key: '', value: '', enabled: true, type: 'text' }])
}

function pickAsset(i: number) {
  pickingIndex.value = i
  pickerVisible.value = true
}

/**
 * 选中资产。**URL 型一律拒**：它只存地址不存字节，选了对请求体没有任何贡献，
 * 而执行端到那时才 400（用户白配一场）。这里当场拒掉并说清原因。
 */
function onPicked(asset: Asset) {
  const i = pickingIndex.value
  pickingIndex.value = null
  if (i === null) return
  if (asset.kind !== 'upload') {
    ElMessage.warning(t('bodyKvRows.urlAssetRejected', { name: asset.name }))
    return
  }
  const next = rows.value.slice()
  next[i] = { ...next[i], assetId: asset.id, assetName: asset.name }
  commit(next)
}
</script>

<style scoped>
.bkr {
  display: flex; flex-direction: column; gap: 6px;
}
.bkr-row { display: flex; align-items: center; gap: 6px; }
/* 栅格活在本组件里，不进 BankOpDialog（capture-targets.test.mts 取那里的第一条） */
.bkr-row > :nth-child(1) { flex: 0 0 18px; display: flex; justify-content: center; }
.bkr-row > :nth-child(2) { flex: 1 1 40%; min-width: 0; }
.bkr-row > :nth-child(3) { flex: 1 1 60%; min-width: 0; }
.bkr-row > :nth-child(4) { flex: 0 0 26px; display: flex; justify-content: center; }
/*
 * form-data 行有 5 格（勾选 / Key / Type / Value / 删除），上面四条按 4 格写，
 * Value 会落在第 4 格继承删除按钮的 26px。
 * 这里把 Type 固定、Value 移到第 4 格吃弹性宽、删除按钮移到第 5 格。
 */
.bkr--form_data .bkr-row > :nth-child(3) { flex: 0 0 110px; }
.bkr--form_data .bkr-row > :nth-child(4) { flex: 1 1 60%; min-width: 0; }
.bkr--form_data .bkr-row > :nth-child(5) { flex: 0 0 26px; display: flex; justify-content: center; }
/* 键值输入框：原生 input/select，不用 EP 那套（理由同 BankOpDialog 的 .op-native-*：
   在深色卡上覆盖一旦不生效就是一块白）。 */
.bkr-in {
  width: 100%; min-width: 0;
  background: var(--code-bg-soft);
  border: 1px solid var(--code-border);
  border-radius: 6px;
  color: var(--code-text);
  font: inherit; font-size: 12.5px;
  padding: 4px 8px;
}
.bkr-in::placeholder { color: #7a7a7a; }
.bkr-in:hover:not(:disabled) { border-color: var(--code-border-hover); }
.bkr-in:focus-visible { outline: 2px solid var(--mp-color-primary); outline-offset: -1px; border-color: var(--mp-color-primary); }
.bkr-in:disabled { background: var(--code-bg-disabled); color: var(--code-text-secondary); }
.bkr-type {
  appearance: none; -webkit-appearance: none; cursor: pointer; padding-right: 22px;
  background-image: var(--code-chevron);
  background-repeat: no-repeat; background-position: right 7px center;
}
/* 勾选框：accent-color 让原生 checkbox 跟着深色面走，不再是个白框 */
.bkr input[type="checkbox"] { accent-color: #4b5563; }

.bkr-head { font-size: 11px; color: var(--code-dim, var(--code-text-secondary)); }
.bkr-head > span { padding-inline: 2px; }
.bkr-type { width: 100%; }
/* 变量输入占满 Value 列；VarInput 的红色行内文案允许换行，不撑破栅格 */
.bkr-var-key,
.bkr-var-value { width: 100%; min-width: 0; }
.bkr-var-key :deep(.el-autocomplete),
.bkr-var-value :deep(.el-autocomplete) { width: 100%; }
/* VarInput plain 走 EP 输入框，默认浅底；本组件的表格在深色卡上，
   与 .bkr-in 同一套 --code-* 皮肤，避免 Key/Value 列变成一块白。 */
.bkr-var-key :deep(.el-input__wrapper),
.bkr-var-value :deep(.el-input__wrapper) {
  background: var(--code-bg-soft);
  box-shadow: 0 0 0 1px var(--code-border) inset;
}
.bkr-var-key :deep(.el-input__wrapper:hover),
.bkr-var-value :deep(.el-input__wrapper:hover) { box-shadow: 0 0 0 1px var(--code-border-hover) inset; }
.bkr-var-key :deep(.el-input__wrapper.is-focus),
.bkr-var-value :deep(.el-input__wrapper.is-focus) {
  box-shadow: 0 0 0 1px var(--mp-color-primary, #2563eb) inset;
}
.bkr-var-key :deep(.el-input__inner),
.bkr-var-value :deep(.el-input__inner) { color: var(--code-text); font-size: 12.5px; }
.bkr-var-key :deep(.el-input__inner::placeholder),
.bkr-var-value :deep(.el-input__inner::placeholder) { color: #7a7a7a; }
.bkr-var-key :deep(.var-insert-btn),
.bkr-var-value :deep(.var-insert-btn) {
  border-color: var(--code-border);
  background: var(--code-bg-soft);
  color: var(--code-text-secondary);
}
.bkr-var-key :deep(.var-insert-btn:hover),
.bkr-var-value :deep(.var-insert-btn:hover) {
  color: var(--mp-color-primary);
  border-color: var(--mp-color-primary);
  background: var(--mp-color-primary-soft);
}
.bkr-file { display: flex; align-items: center; gap: 6px; min-width: 0; }
.bkr-file-name {
  font-size: 12px; color: var(--code-text); overflow: hidden; text-overflow: ellipsis;
  white-space: nowrap; min-width: 0;
}
.bkr-file-btn {
  border: 1px dashed var(--code-border); background: none; color: var(--code-tok-key); font: inherit;
  font-size: 12px; border-radius: 6px; padding: 4px 8px; cursor: pointer; white-space: nowrap;
}
.bkr-file-btn:hover { border-color: var(--code-tok-key); }
.bkr-del {
  border: 0; background: none; color: var(--code-text-secondary); cursor: pointer; padding: 3px;
  border-radius: 4px; display: grid; place-items: center;
}
.bkr-del:hover { color: var(--mp-color-danger); background: rgba(255, 255, 255, 0.08); }
.bkr-add {
  align-self: flex-start; border: 0; background: none; color: var(--code-tok-key); font: inherit;
  font-size: 12px; cursor: pointer; padding: 4px 2px; display: inline-flex; align-items: center; gap: 4px;
}
</style>
