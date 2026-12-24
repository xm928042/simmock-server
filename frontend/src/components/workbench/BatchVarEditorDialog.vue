<!--
  类 Postman 风格「新建 / 批量新增变量」弹窗。
  遵循 Minimalism & Swiss Style（高对比网格表头、1px 细分隔线、等宽输入）
  与无障碍 UX 规则（行内 onBlur 校验 + aria-describedby + 顶部可聚焦错误摘要）。
  同时服务 ProjectVarsView（全局）与 DataBankDrawer（全局 / 接口）。
-->
<template>
  <el-dialog
    :model-value="visible"
    :title="scope === 'interface' ? t('projectVars.batchDlgIfaceTitle') : t('projectVars.batchDlgTitle')"
    width="min(860px, 94vw)"
    append-to-body
    :close-on-click-modal="false"
    class="bve-dialog"
    @update:model-value="emit('update:visible', $event)"
    @open="onOpen"
  >
    <div class="bve-toolbar">
      <div class="bve-mode-group" role="tablist" :aria-label="t('projectVars.batchDlgTitle')">
        <button
          type="button"
          role="tab"
          :aria-selected="mode === 'table'"
          class="bve-tab"
          :class="{ 'is-active': mode === 'table' }"
          @click="switchMode('table')"
        >
          {{ t('projectVars.batchModeTable') }}
        </button>
        <button
          type="button"
          role="tab"
          :aria-selected="mode === 'bulk'"
          class="bve-tab"
          :class="{ 'is-active': mode === 'bulk' }"
          @click="switchMode('bulk')"
        >
          {{ t('projectVars.batchModeBulk') }}
        </button>
      </div>

      <div class="bve-toolbar-right">
        <span class="bve-count">{{ t('projectVars.batchRowCount', { n: readyCount }) }}</span>
        <el-button
          v-if="mode === 'table' && hasEmptyRows"
          size="small"
          link
          type="primary"
          @click="clearEmptyRows"
        >
          {{ t('projectVars.batchClearEmpty') }}
        </el-button>
      </div>
    </div>

    <div v-if="scope === 'interface'" class="bve-api-row">
      <label class="bve-api-label" for="bve-api-select">{{ t('dataBank.varApiLabel') }} *</label>
      <el-select
        id="bve-api-select"
        v-model="selectedApiId"
        :placeholder="t('dataBank.pickApiPH')"
        filterable
        size="small"
        class="bve-api-select"
      >
        <el-option v-for="a in apiOptions || []" :key="a.id" :label="a.label" :value="a.id" />
      </el-select>
    </div>

    <div
      v-if="summaryErrors.length > 0"
      ref="summaryRef"
      role="alert"
      tabindex="-1"
      class="bve-error-summary"
    >
      <div class="bve-error-summary-title">
        {{ t('projectVars.batchErrorSummary', { n: summaryErrors.length }) }}
      </div>
      <ul class="bve-error-summary-list">
        <li v-for="(err, idx) in summaryErrors" :key="idx">
          <button type="button" class="bve-error-link" @click="focusRowField(err.rowId, err.field)">
            <span v-if="err.rowNumber > 0">{{ t('projectVars.batchRowLabel', { row: err.rowNumber }) }}：</span>
            <span>{{ err.message }}</span>
          </button>
        </li>
      </ul>
    </div>

    <div v-if="mode === 'table'" class="bve-table-wrap">
      <table class="bve-table">
        <thead>
          <tr>
            <th class="bve-col-idx">#</th>
            <th class="bve-col-name">{{ t('projectVars.colVarName') }} *</th>
            <th class="bve-col-val">{{ t('projectVars.batchValueCol') }}</th>
            <th class="bve-col-note">{{ t('projectVars.colNotes') }}</th>
            <th class="bve-col-act" />
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="(row, idx) in displayRows"
            :key="row.id"
            :class="{ 'is-ghost': row.isGhost, 'has-error': Boolean(rowErrors[row.id]?.name || rowErrors[row.id]?.value) }"
          >
            <td class="bve-col-idx">{{ row.isGhost ? '+' : idx + 1 }}</td>
            <td class="bve-col-name">
              <input
                :id="`bve-name-${row.id}`"
                :value="row.name"
                type="text"
                class="bve-cell-input bve-mono"
                :class="{ 'is-invalid': Boolean(rowErrors[row.id]?.name) }"
                :placeholder="row.isGhost ? t('projectVars.batchAddGhostPH') : t('projectVars.namePH')"
                :aria-invalid="Boolean(rowErrors[row.id]?.name)"
                :aria-describedby="rowErrors[row.id]?.name ? `bve-err-name-${row.id}` : undefined"
                maxlength="120"
                autocomplete="off"
                spellcheck="false"
                @input="onCellInput(row, 'name', ($event.target as HTMLInputElement).value)"
                @blur="!row.isGhost && validateSingleRow(row.id)"
              />
              <p v-if="rowErrors[row.id]?.name" :id="`bve-err-name-${row.id}`" class="bve-inline-err">
                {{ rowErrors[row.id]?.name }}
              </p>
            </td>
            <td class="bve-col-val">
              <div class="bve-val-cell">
                <var-input
                  :model-value="row.value"
                  plain
                  :project-id="projectId"
                  :api-id="scope === 'interface' ? (selectedApiId || props.defaultApiId || null) : (props.defaultApiId ?? null)"
                  scene="bank_var"
                  :placeholder="t('projectVars.colValue')"
                  @update:model-value="onCellInput(row, 'value', $event)"
                />
                <button
                  v-if="!row.isGhost"
                  type="button"
                  class="bve-icon-btn"
                  :title="t('projectVars.batchExpandValue')"
                  :aria-label="t('projectVars.batchExpandValue')"
                  @click="openExpandForRow(row.id)"
                >
                  <el-icon :size="14"><full-screen /></el-icon>
                </button>
              </div>
              <p v-if="rowErrors[row.id]?.value" :id="`bve-err-val-${row.id}`" class="bve-inline-err">
                {{ rowErrors[row.id]?.value }}
              </p>
            </td>
            <td class="bve-col-note">
              <input
                :value="row.description"
                type="text"
                class="bve-cell-input"
                :placeholder="t('projectVars.colNotes')"
                maxlength="500"
                @input="onCellInput(row, 'description', ($event.target as HTMLInputElement).value)"
              />
            </td>
            <td class="bve-col-act">
              <button
                v-if="!row.isGhost"
                type="button"
                class="bve-icon-btn is-danger"
                :title="t('projectVars.batchRemoveRow')"
                :aria-label="t('projectVars.batchRemoveRow')"
                @click="removeRow(row.id)"
              >
                <el-icon :size="14"><delete /></el-icon>
              </button>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <div v-else class="bve-bulk-wrap">
      <p class="bve-bulk-hint">{{ t('projectVars.batchBulkHint') }}</p>
      <var-text-area
        :model-value="bulkText"
        :rows="10"
        :project-id="projectId"
        :api-id="scope === 'interface' ? (selectedApiId || props.defaultApiId || null) : (props.defaultApiId ?? null)"
        scene="bank_var"
        :placeholder="t('projectVars.batchBulkPlaceholder')"
        @update:model-value="bulkText = $event"
      />
    </div>

    <template #footer>
      <el-button size="small" :icon="Close" @click="emit('update:visible', false)">
        {{ t('common.action.cancel') }}
      </el-button>
      <el-button
        size="small"
        type="primary"
        :loading="saving"
        :icon="Check"
        @click="onSubmit"
      >
        {{ t('projectVars.batchSaveBtn', { n: readyCount }) }}
      </el-button>
    </template>

    <code-expand-dialog
      v-model="expandVisible"
      :title="expandRowTitle"
      :text="expandText"
      format="text"
      vars-enabled
      :project-id="projectId"
      :api-id="scope === 'interface' ? (selectedApiId || props.defaultApiId || null) : (props.defaultApiId ?? null)"
      scene="bank_var"
      @update:text="onExpandSave"
    />
  </el-dialog>
</template>

<script setup lang="ts">
import { computed, nextTick, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { Check, Close, Delete, FullScreen } from '@/components/icons'
import { batchCreateVariables, type BankVariable, type BatchBankVarIssue } from '@/api/bank'
import { invalidateBankVars } from '@/utils/bankVarNames'
import CodeExpandDialog from '@/components/common/CodeExpandDialog.vue'
import VarInput from './VarInput.vue'
import VarTextArea from './VarTextArea.vue'

interface DraftRow {
  id: string
  name: string
  value: string
  description: string
}

interface DisplayRow extends DraftRow {
  isGhost: boolean
}

interface SummaryError {
  rowId: string
  rowNumber: number
  field: 'name' | 'value' | 'api'
  message: string
}

const NAME_RE = /^[A-Za-z_][A-Za-z0-9_]*$/
const MAX_VALUE_BYTES = 65_535
const MAX_BATCH_ROWS = 100
const utf8Encoder = typeof TextEncoder !== 'undefined' ? new TextEncoder() : null

const props = withDefaults(
  defineProps<{
    visible: boolean
    projectId: string
    scope?: 'global' | 'interface'
    defaultApiId?: string | null
    apiOptions?: { id: string; label: string }[]
  }>(),
  {
    scope: 'global',
    defaultApiId: null,
    apiOptions: () => [],
  },
)

const emit = defineEmits<{
  (e: 'update:visible', v: boolean): void
  (e: 'saved', variables: BankVariable[], apiId: string | null): void
}>()

const { t, locale } = useI18n()

let rowSeq = 0
function nextRowId(): string {
  rowSeq += 1
  return `bv-${rowSeq}`
}

function makeEmptyRow(): DraftRow {
  return { id: nextRowId(), name: '', value: '', description: '' }
}

const mode = ref<'table' | 'bulk'>('table')
const rows = ref<DraftRow[]>([makeEmptyRow()])
const ghostId = ref(nextRowId())
const bulkText = ref('')
const selectedApiId = ref<string>('')
const saving = ref(false)
const rowErrors = ref<Record<string, { name?: string; value?: string }>>({})
const summaryErrors = ref<SummaryError[]>([])
const summaryRef = ref<HTMLElement | null>(null)

const expandVisible = ref(false)
const expandRowId = ref('')
const expandText = ref('')

const expandRowTitle = computed(() => {
  const row = rows.value.find((r) => r.id === expandRowId.value)
  return t('projectVars.expandTitle', { name: row?.name || t('projectVars.colVarName') })
})

const displayRows = computed<DisplayRow[]>(() => [
  ...rows.value.map((r) => ({ ...r, isGhost: false })),
  { id: ghostId.value, name: '', value: '', description: '', isGhost: true },
])

const hasEmptyRows = computed(() =>
  rows.value.length > 1 && rows.value.some((r) => !r.name.trim() && !r.value && !r.description.trim()),
)

const readyCount = computed(() => {
  const src = mode.value === 'bulk' ? parseBulkLines(bulkText.value) : rows.value
  return src.filter((r) => r.name.trim().length > 0).length
})

function byteLengthOf(text: string): number {
  return utf8Encoder ? utf8Encoder.encode(text).length : text.length
}

function onOpen(): void {
  mode.value = 'table'
  rows.value = [makeEmptyRow()]
  ghostId.value = nextRowId()
  bulkText.value = ''
  selectedApiId.value = props.scope === 'interface' ? (props.defaultApiId || '') : ''
  rowErrors.value = {}
  summaryErrors.value = []
}

function serializeToBulk(list: DraftRow[]): string {
  return list
    .filter((r) => r.name.trim() || r.value || r.description.trim())
    .map((r) => {
      const note = r.description.trim() ? ` # ${r.description.trim()}` : ''
      return `${r.name.trim()}=${r.value}${note}`
    })
    .join('\n')
}

function parseBulkLines(text: string): DraftRow[] {
  const out: DraftRow[] = []
  for (const rawLine of text.split(/\r?\n/)) {
    const trimmed = rawLine.trim()
    if (!trimmed || trimmed.startsWith('#')) continue
    const eqIdx = rawLine.indexOf('=')
    if (eqIdx < 0) {
      out.push({ id: nextRowId(), name: trimmed, value: '', description: '' })
      continue
    }
    const name = rawLine.slice(0, eqIdx).trim()
    const rhs = rawLine.slice(eqIdx + 1)
    let value = rhs
    let description = ''
    const noteMatch = /\s+#\s+(.+)$/.exec(rhs)
    if (noteMatch && noteMatch.index >= 0) {
      value = rhs.slice(0, noteMatch.index)
      description = noteMatch[1].trim()
    }
    out.push({ id: nextRowId(), name, value, description })
  }
  return out
}

function switchMode(next: 'table' | 'bulk'): void {
  if (mode.value === next) return
  if (next === 'bulk') {
    bulkText.value = serializeToBulk(rows.value)
  } else {
    const parsed = parseBulkLines(bulkText.value)
    rows.value = parsed.length > 0 ? parsed : [makeEmptyRow()]
    rowErrors.value = {}
    summaryErrors.value = []
  }
  mode.value = next
}

function onCellInput(row: DisplayRow, field: 'name' | 'value' | 'description', val: string): void {
  if (row.isGhost) {
    if (!val) return
    const promoted: DraftRow = {
      id: ghostId.value,
      name: field === 'name' ? val : '',
      value: field === 'value' ? val : '',
      description: field === 'description' ? val : '',
    }
    ghostId.value = nextRowId()
    rows.value.push(promoted)
    void nextTick(() => {
      if (field === 'name') {
        const el = document.getElementById(`bve-name-${promoted.id}`) as HTMLInputElement | null
        el?.focus()
      }
    })
    return
  }
  const target = rows.value.find((r) => r.id === row.id)
  if (!target) return
  target[field] = val
  if (field === 'name' && rowErrors.value[row.id]?.name) {
    const nextErr = { ...rowErrors.value }
    delete nextErr[row.id]?.name
    rowErrors.value = nextErr
  }
  if (field === 'value' && rowErrors.value[row.id]?.value) {
    const nextErr = { ...rowErrors.value }
    delete nextErr[row.id]?.value
    rowErrors.value = nextErr
  }
}

function removeRow(id: string): void {
  rows.value = rows.value.filter((r) => r.id !== id)
  if (rows.value.length === 0) rows.value.push(makeEmptyRow())
  const nextErr = { ...rowErrors.value }
  delete nextErr[id]
  rowErrors.value = nextErr
}

function clearEmptyRows(): void {
  const nonEmpty = rows.value.filter((r) => r.name.trim() || r.value || r.description.trim())
  rows.value = nonEmpty.length > 0 ? nonEmpty : [makeEmptyRow()]
  rowErrors.value = {}
  summaryErrors.value = []
}

function openExpandForRow(id: string): void {
  const row = rows.value.find((r) => r.id === id)
  if (!row) return
  expandRowId.value = id
  expandText.value = row.value
  expandVisible.value = true
}

function onExpandSave(val: string): void {
  const row = rows.value.find((r) => r.id === expandRowId.value)
  if (row) row.value = val
}

function validateSingleRow(id: string): void {
  const row = rows.value.find((r) => r.id === id)
  if (!row) return
  const next = { ...rowErrors.value }
  const errs: { name?: string; value?: string } = {}
  const trimmed = row.name.trim()
  if (trimmed && !NAME_RE.test(trimmed)) {
    errs.name = t('projectVars.batchNameInvalid')
  }
  const bytes = byteLengthOf(row.value)
  if (bytes > MAX_VALUE_BYTES) {
    errs.value = t('projectVars.batchValueTooLarge', { bytes })
  }
  if (errs.name || errs.value) next[id] = errs
  else delete next[id]
  rowErrors.value = next
}

function validateAll(activeRows: DraftRow[]): SummaryError[] {
  const perRow: Record<string, { name?: string; value?: string }> = {}
  const summary: SummaryError[] = []

  if (props.scope === 'interface' && !selectedApiId.value) {
    summary.push({
      rowId: '',
      rowNumber: 0,
      field: 'api',
      message: t('projectVars.batchApiRequired'),
    })
  }

  const filled = activeRows.filter((r) => r.name.trim() || r.value || r.description.trim())
  if (filled.length === 0) {
    summary.push({
      rowId: '',
      rowNumber: 0,
      field: 'name',
      message: t('projectVars.batchEmptySubmit'),
    })
    rowErrors.value = perRow
    return summary
  }

  if (filled.length > MAX_BATCH_ROWS) {
    summary.push({
      rowId: '',
      rowNumber: 0,
      field: 'name',
      message: t('projectVars.batchLimitExceeded'),
    })
    rowErrors.value = perRow
    return summary
  }

  const seen = new Set<string>()
  filled.forEach((row, idx) => {
    const rowNumber = idx + 1
    const name = row.name.trim()
    const errs: { name?: string; value?: string } = {}
    if (!name || !NAME_RE.test(name)) {
      const msg = !name ? t('projectVars.nameRequired') : t('projectVars.batchNameInvalid')
      errs.name = msg
      summary.push({ rowId: row.id, rowNumber, field: 'name', message: msg })
    } else if (seen.has(name)) {
      const msg = t('projectVars.batchNameDuplicate', { name })
      errs.name = msg
      summary.push({ rowId: row.id, rowNumber, field: 'name', message: msg })
    } else {
      seen.add(name)
    }

    const bytes = byteLengthOf(row.value)
    if (bytes > MAX_VALUE_BYTES) {
      const msg = t('projectVars.batchValueTooLarge', { bytes })
      errs.value = msg
      summary.push({ rowId: row.id, rowNumber, field: 'value', message: msg })
    }

    if (errs.name || errs.value) perRow[row.id] = errs
  })

  rowErrors.value = perRow
  return summary
}

function focusRowField(rowId: string, field: 'name' | 'value' | 'api'): void {
  if (field === 'api') {
    document.getElementById('bve-api-select')?.focus()
    return
  }
  if (!rowId) return
  const el = document.getElementById(`bve-name-${rowId}`) as HTMLInputElement | null
  el?.focus()
}

async function onSubmit(): Promise<void> {
  if (mode.value === 'bulk') {
    const parsed = parseBulkLines(bulkText.value)
    rows.value = parsed.length > 0 ? parsed : [makeEmptyRow()]
    mode.value = 'table'
  }
  const activeRows = rows.value.filter((r) => r.name.trim() || r.value || r.description.trim())
  const errors = validateAll(activeRows)
  summaryErrors.value = errors
  if (errors.length > 0) {
    await nextTick()
    summaryRef.value?.focus()
    return
  }

  saving.value = true
  try {
    const payload = activeRows.map((r) => ({
      name: r.name.trim(),
      value: r.value,
      description: r.description.trim() || undefined,
      scope: props.scope,
      api_id: props.scope === 'interface' ? selectedApiId.value : null,
      source: 'manual',
    }))
    const { data } = await batchCreateVariables(props.projectId, payload)
    invalidateBankVars()
    ElMessage.success(t('projectVars.batchSaved', { n: data.count }))
    emit('update:visible', false)
    emit('saved', data.variables, props.scope === 'interface' ? selectedApiId.value : null)
  } catch (err: any) {
    const backendIssues: BatchBankVarIssue[] = err?.response?.data?.errors || []
    if (Array.isArray(backendIssues) && backendIssues.length > 0) {
      const isEn = String(locale.value).toLowerCase().startsWith('en')
      const perRow: Record<string, { name?: string; value?: string }> = {}
      const summary: SummaryError[] = []
      for (const issue of backendIssues) {
        const targetRow = activeRows[issue.index]
        const msg = isEn ? issue.message_en : issue.message_zh
        if (targetRow) {
          const cur = perRow[targetRow.id] || {}
          if (issue.field === 'value') cur.value = msg
          else cur.name = msg
          perRow[targetRow.id] = cur
          summary.push({
            rowId: targetRow.id,
            rowNumber: issue.index + 1,
            field: issue.field === 'value' ? 'value' : 'name',
            message: msg,
          })
        } else {
          summary.push({ rowId: '', rowNumber: issue.index + 1, field: 'name', message: msg })
        }
      }
      rowErrors.value = perRow
      summaryErrors.value = summary
      await nextTick()
      summaryRef.value?.focus()
    }
  } finally {
    saving.value = false
  }
}
</script>

<style scoped>
.bve-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-bottom: 12px;
}

.bve-mode-group {
  display: inline-flex;
  padding: 2px;
  border: 1px solid var(--mp-color-border);
  border-radius: 6px;
  background: var(--mp-color-bg-soft);
}

.bve-tab {
  height: 26px;
  padding: 0 12px;
  border: 0;
  border-radius: 4px;
  background: transparent;
  color: var(--mp-color-text-secondary);
  font-size: 12px;
  font-weight: 500;
  cursor: pointer;
}

.bve-tab.is-active {
  background: var(--mp-color-bg-card);
  color: var(--mp-color-text-primary);
  box-shadow: 0 1px 2px rgba(15, 23, 42, 0.08);
}

.bve-toolbar-right {
  display: inline-flex;
  align-items: center;
  gap: 10px;
}

.bve-count {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}

.bve-api-row {
  display: flex;
  align-items: center;
  gap: 10px;
  margin-bottom: 12px;
}

.bve-api-label {
  font-size: 12px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
  white-space: nowrap;
}

.bve-api-select {
  flex: 1 1 auto;
  max-width: 420px;
}

.bve-error-summary {
  margin-bottom: 12px;
  padding: 10px 12px;
  border: 1px solid var(--mp-color-danger);
  border-radius: 6px;
  background: var(--mp-color-danger-soft, rgba(239, 68, 68, 0.08));
  color: var(--mp-color-danger);
  font-size: 12px;
  outline: none;
}

.bve-error-summary-title {
  font-weight: 600;
  margin-bottom: 4px;
}

.bve-error-summary-list {
  margin: 0;
  padding-left: 16px;
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.bve-error-link {
  border: 0;
  padding: 0;
  background: transparent;
  color: inherit;
  font-size: 12px;
  text-decoration: underline;
  cursor: pointer;
  text-align: left;
}

.bve-table-wrap {
  max-height: 400px;
  overflow: auto;
  border: 1px solid var(--mp-color-border);
  border-radius: 8px;
  background: var(--mp-color-bg-card);
}

.bve-table {
  width: 100%;
  min-width: 680px;
  border-collapse: collapse;
  table-layout: fixed;
}

.bve-table thead th {
  position: sticky;
  top: 0;
  z-index: 3;
  height: 34px;
  padding: 0 10px;
  border-bottom: 1px solid var(--mp-color-border);
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-secondary);
  font-size: 12px;
  font-weight: 600;
  text-align: left;
  white-space: nowrap;
}

.bve-table tbody td {
  padding: 6px 8px;
  border-bottom: 1px solid var(--mp-color-border-light);
  vertical-align: top;
}

.bve-table tbody tr:last-child td {
  border-bottom: 0;
}

.bve-table tbody tr.is-ghost td {
  background: var(--mp-color-bg-soft);
  opacity: 0.85;
}

.bve-col-idx {
  width: 38px;
  text-align: center !important;
  color: var(--mp-color-text-secondary);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11.5px;
  padding-top: 12px !important;
}

.bve-col-name {
  width: 28%;
}

.bve-col-val {
  width: 38%;
}

.bve-col-note {
  width: 24%;
}

.bve-col-act {
  width: 44px;
  text-align: center;
}

.bve-cell-input {
  width: 100%;
  height: 30px;
  padding: 0 8px;
  border: 1px solid var(--mp-color-border);
  border-radius: 6px;
  background: var(--mp-color-bg-card);
  color: var(--mp-color-text-primary);
  font-size: 12.5px;
  box-sizing: border-box;
  outline: none;
}

.bve-cell-input:focus {
  border-color: var(--mp-color-primary);
  box-shadow: 0 0 0 1px var(--mp-color-primary) inset;
}

.bve-cell-input.is-invalid {
  border-color: var(--mp-color-danger);
}

.bve-mono {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
}

.bve-val-cell {
  display: flex;
  align-items: center;
  gap: 4px;
}

.bve-val-cell > :first-child {
  flex: 1 1 auto;
  min-width: 0;
}

.bve-icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 26px;
  height: 26px;
  flex-shrink: 0;
  border: 1px solid transparent;
  border-radius: 5px;
  background: transparent;
  color: var(--mp-color-text-secondary);
  cursor: pointer;
}

.bve-icon-btn:hover {
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-primary);
  border-color: var(--mp-color-border);
}

.bve-icon-btn.is-danger:hover {
  color: var(--mp-color-danger);
  border-color: var(--mp-color-danger);
  background: var(--mp-color-danger-soft, rgba(239, 68, 68, 0.08));
}

.bve-inline-err {
  margin: 3px 0 0;
  font-size: 11px;
  line-height: 1.35;
  color: var(--mp-color-danger);
}

.bve-bulk-wrap {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.bve-bulk-hint {
  margin: 0;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
</style>
