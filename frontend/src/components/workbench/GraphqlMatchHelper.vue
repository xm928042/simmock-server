<!--
  GraphQL 专用匹配助手：
    - operationName 快捷项：读写 match_body 中 operationName / operation_name /
      $.operationName / jsonpath:$.operationName 条件的值；
    - variables 快捷项：把 jsonpath:$.variables.<name>（以及 $.variables. / variables.）
      条件展示为「变量名 + 匹配值」列表，新增/修改/删除后统一规范化为
      jsonpath:$.variables.<name>。
  组件本身不持有表单真源：全部读写都经 rows prop 与 update:rows 事件与
  ExampleEditor.matchConditions.body 单向同步，其余非 GraphQL 条件原样保留。
-->
<template>
  <section class="gmh-card" :aria-label="t('protocol.graphqlHelperTitle')">
    <div class="gmh-head">
      <span class="gmh-title">{{ t('protocol.graphqlHelperTitle') }}</span>
    </div>

    <div class="gmh-field">
      <span class="gmh-label">{{ t('protocol.graphqlOperationName') }}</span>
      <el-input
        :model-value="operationName"
        class="gmh-input"
        size="small"
        clearable
        :disabled="readonly"
        :placeholder="t('protocol.graphqlOperationNamePlaceholder')"
        :aria-label="t('protocol.graphqlOperationName')"
        @update:model-value="onOperationNameUpdate"
      />
    </div>

    <div class="gmh-vars">
      <div class="gmh-vars-head">
        <span class="gmh-label">{{ t('protocol.graphqlVariables') }}</span>
        <el-button
          v-if="!readonly"
          size="small"
          plain
          :icon="Plus"
          @click="addVariable"
        >{{ t('protocol.graphqlAddVariable') }}</el-button>
      </div>
      <p v-if="!variables.length" class="gmh-empty">{{ t('protocol.graphqlEmptyHint') }}</p>
      <div v-else class="gmh-var-list">
        <div v-for="v in variables" :key="v._key" class="gmh-var-row">
          <el-input
            :model-value="v.name"
            class="gmh-var-name"
            size="small"
            :disabled="readonly"
            :placeholder="t('protocol.graphqlVariableKey')"
            :aria-label="t('protocol.graphqlVariableKey')"
            @update:model-value="(val: string) => updateVariable(v._key, { name: val })"
          />
          <el-input
            :model-value="v.value"
            class="gmh-var-value"
            size="small"
            :disabled="readonly"
            :placeholder="t('protocol.graphqlVariableValue')"
            :aria-label="t('protocol.graphqlVariableValue')"
            @update:model-value="(val: string) => updateVariable(v._key, { value: val })"
          />
          <el-button
            v-if="!readonly"
            size="small"
            link
            type="danger"
            :icon="Delete"
            :aria-label="t('protocol.graphqlRemoveVariable')"
            @click="removeVariable(v._key)"
          />
        </div>
      </div>
    </div>

    <p class="gmh-hint">{{ t('protocol.graphqlQueryHint') }}</p>
  </section>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { Delete, Plus } from '@/components/icons'
import type { MatchCond } from '@/utils/matchOps'

const props = defineProps<{
  rows: MatchCond[]
  readonly?: boolean
}>()
const emit = defineEmits<{ (e: 'update:rows', v: MatchCond[]): void }>()

const { t } = useI18n()

const OP_KEYS = [
  'operationName',
  'operation_name',
  '$.operationName',
  'jsonpath:$.operationName',
]
const VAR_PREFIX = 'jsonpath:$.variables.'
const LEGACY_VAR_PREFIXES = ['$.variables.', 'variables.']

function isOperationRow(row: MatchCond): boolean {
  return OP_KEYS.includes(row.key)
}

function variableNameOf(key: string): string | null {
  if (key.startsWith(VAR_PREFIX)) return key.slice(VAR_PREFIX.length)
  for (const prefix of LEGACY_VAR_PREFIXES) {
    if (key.startsWith(prefix)) return key.slice(prefix.length)
  }
  return null
}

function newKey(): string {
  return `gmh-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`
}

function createRow(key: string, value: string): MatchCond {
  return {
    _key: newKey(),
    key,
    operator: 'equalTo',
    value,
    caseInsensitive: false,
    enabled: true,
  }
}

function cloneRows(): MatchCond[] {
  return (props.rows || []).map((row) => ({ ...row }))
}

interface VariableView {
  _key: string
  name: string
  value: string
}

const operationName = computed<string>(() => {
  const found = (props.rows || []).find(isOperationRow)
  return found?.value || ''
})

function onOperationNameUpdate(raw: string): void {
  if (props.readonly) return
  const value = raw ?? ''
  const source = props.rows || []
  if (!value.trim()) {
    emit('update:rows', source.filter((row) => !isOperationRow(row)).map((row) => ({ ...row })))
    return
  }
  const firstIdx = source.findIndex(isOperationRow)
  if (firstIdx < 0) {
    emit('update:rows', [...cloneRows(), createRow('operationName', value)])
    return
  }
  const firstKey = source[firstIdx]._key
  const next = source
    .filter((row, idx) => !isOperationRow(row) || idx === firstIdx)
    .map((row) => {
      if (row._key !== firstKey) return { ...row }
      return {
        ...row,
        value,
        operator: row.operator || 'equalTo',
        enabled: true,
      }
    })
  emit('update:rows', next)
}

const variables = computed<VariableView[]>(() => {
  const out: VariableView[] = []
  for (const row of props.rows || []) {
    const name = variableNameOf(row.key)
    if (name === null) continue
    out.push({ _key: row._key, name, value: row.value || '' })
  }
  return out
})

function updateVariable(rowKey: string, patch: { name?: string; value?: string }): void {
  if (props.readonly) return
  const next = (props.rows || []).map((row) => {
    if (row._key !== rowKey) return { ...row }
    const oldName = variableNameOf(row.key) ?? ''
    const name = patch.name !== undefined ? patch.name : oldName
    const value = patch.value !== undefined ? patch.value : row.value
    return {
      ...row,
      key: `${VAR_PREFIX}${name}`,
      value,
      operator: row.operator || 'equalTo',
      enabled: true,
    }
  })
  emit('update:rows', next)
}

function addVariable(): void {
  if (props.readonly) return
  const used = new Set(variables.value.map((v) => v.name))
  let n = variables.value.length + 1
  let name = `var${n}`
  while (used.has(name)) {
    n += 1
    name = `var${n}`
  }
  emit('update:rows', [...cloneRows(), createRow(`${VAR_PREFIX}${name}`, '')])
}

function removeVariable(rowKey: string): void {
  if (props.readonly) return
  emit('update:rows', (props.rows || []).filter((row) => row._key !== rowKey).map((row) => ({ ...row })))
}
</script>

<style scoped>
.gmh-card {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
  margin-bottom: 10px;
  padding: 10px 12px;
  border: 1px solid var(--code-border);
  border-radius: var(--mp-radius-md);
  background: var(--code-bg-soft);
  color: var(--code-text);
}
.gmh-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  min-width: 0;
}
.gmh-title {
  font-size: 12px;
  font-weight: 600;
  color: var(--code-text);
}
.gmh-field,
.gmh-vars {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.gmh-vars-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
  min-width: 0;
}
.gmh-label {
  font-size: 11px;
  color: var(--code-text-secondary);
}
.gmh-input,
.gmh-var-name,
.gmh-var-value {
  min-width: 0;
}
.gmh-var-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
  min-width: 0;
}
.gmh-var-row {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr) auto;
  gap: 6px;
  align-items: center;
  min-width: 0;
}
.gmh-empty,
.gmh-hint {
  margin: 0;
  font-size: 11px;
  color: var(--code-text-secondary);
  line-height: 1.5;
}
</style>
