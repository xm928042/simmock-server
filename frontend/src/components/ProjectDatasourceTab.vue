<!--
  项目设置 · 数据源 Tab。
  凭据托管模型：
  系统数据源（source=system / preset_id 非空）由系统预设授权物化，连接参数
  与密码都在预设侧托管；项目侧只读，只能启停、测试、设默认。
  项目自建源（source=project）照旧可增删改；新建/编辑不再选择预设。
-->
<template>
  <div class="project-ds-tab">
    <div class="member-toolbar">
      <el-button v-if="!readonly" type="primary" size="small" @click="openDsDialog()">
        <el-icon><plus /></el-icon>{{ t('projects.ds.new') }}
      </el-button>
      <span class="form-tip">{{ t('projects.ds.intro') }}</span>
    </div>
    <div class="mp-cfg-list">
      <div v-for="row in datasources" :key="row.id" class="mp-cfg-card">
        <div class="mp-cfg-top">
          <span class="mp-cfg-dot" :class="{ on: row.is_enabled ?? true }" aria-hidden="true"></span>
          <span class="mp-cfg-name" :title="row.name">{{ row.name }}</span>
          <el-tag v-if="row.source === 'system'" size="small" type="warning">{{ t('projects.ds.sourceSystem') }}</el-tag>
          <el-tag v-else-if="row.source === 'project'" size="small" type="info">{{ t('projects.ds.sourceProject') }}</el-tag>
          <el-tag v-if="row.source === 'system' && row.preset_enabled === false" size="small" type="danger">{{ t('projects.ds.presetDisabled') }}</el-tag>
          <el-tag v-if="row.source === 'system' && row.preset_has_password === false && (row.db_type === 'mysql' || row.db_type === 'postgres')" size="small" type="danger">{{ t('projects.ds.presetNoPassword') }}</el-tag>
          <el-tag v-if="row.id === defaultDatasourceId" size="small" type="success">{{ t('common.state.default') }}</el-tag>
          <span class="mp-cfg-spacer"></span>
          <label class="mp-cfg-switch">
            <span>{{ t('common.state.enabled') }}</span>
            <el-switch
              size="small"
              :model-value="row.is_enabled ?? true"
              :disabled="readonly || Boolean(togglingIds[row.id])"
              :loading="Boolean(togglingIds[row.id])"
              @change="(v: boolean) => onToggleDsEnabled(row, v)"
            />
          </label>
          <span class="mp-cfg-actions">
            <el-tooltip :content="t('projects.ds.test')" placement="top" :show-after="300">
              <el-button link size="small" :icon="Connection" :loading="testingId === row.id" :aria-label="t('projects.ds.test')" @click="onTestDs(row)" />
            </el-tooltip>
            <el-tooltip v-if="!readonly" :content="t('common.action.edit')" placement="top" :show-after="300">
              <el-button link type="primary" size="small" :icon="Edit" :aria-label="isSystemDs(row) ? t('projects.ds.view') : t('common.action.edit')" @click="openDsDialog(row)" />
            </el-tooltip>
            <el-tooltip v-if="!readonly && !isSystemDs(row)" :content="t('projects.ds.clone')" placement="top" :show-after="300">
              <el-button link type="primary" size="small" :icon="CopyDocument" :aria-label="t('common.action.copy')" @click="onCloneDs(row)" />
            </el-tooltip>
            <el-button
              v-if="!readonly && row.id !== defaultDatasourceId"
              link type="success" size="small" @click="onSetDefaultDs(row)"
              :icon="Check"
            >{{ t('common.action.setDefault') }}</el-button>
            <el-tooltip v-if="!readonly && !isSystemDs(row)" :content="t('common.action.delete')" placement="top" :show-after="300">
              <el-button class="mp-icon-danger" link size="small" :icon="Delete" :aria-label="t('common.action.delete')" @click="onDeleteDs(row)" />
            </el-tooltip>
          </span>
        </div>
        <div
          class="mp-cfg-meta"
          :title="`${dbTypeLabel(row.db_type)} · ${row.host}:${row.port ?? '—'} · ${row.database_name} · ${row.username}${row.description ? ` · ${row.description}` : ''}`"
        >
          <span class="mp-cfg-meta-fixed">{{ dbTypeLabel(row.db_type) }}</span>
          <span class="mp-cfg-meta-sep" aria-hidden="true">·</span>
          <span class="mp-cfg-meta-item mp-cfg-meta-url">{{ row.host }}:{{ row.port ?? '—' }}</span>
          <template v-if="row.database_name">
            <span class="mp-cfg-meta-sep" aria-hidden="true">·</span>
            <span class="mp-cfg-meta-item mp-cfg-meta-db">{{ row.database_name }}</span>
          </template>
          <template v-if="row.username">
            <span class="mp-cfg-meta-sep" aria-hidden="true">·</span>
            <span class="mp-cfg-meta-fixed">{{ row.username }}</span>
          </template>
          <template v-if="row.description">
            <span class="mp-cfg-meta-sep" aria-hidden="true">·</span>
            <span class="mp-cfg-meta-item mp-cfg-meta-desc">{{ row.description }}</span>
          </template>
        </div>
      </div>
      <el-empty v-if="!datasources.length" :description="t('projects.ds.empty')" :image-size="72" />
    </div>

    <!-- 数据源编辑对话框（密码写一次：仅新建/复制时填写；系统行只读：全部禁用、隐藏保存） -->
    <el-dialog v-model="dsDialogVisible" :title="isViewingSystem ? t('projects.ds.dialogView') : dsForm.id ? t('projects.ds.dialogEdit') : dsForm.isClone ? t('projects.ds.dialogClone') : t('projects.ds.dialogNew')" width="720px" append-to-body class="mp-form-dialog" :close-on-click-modal="false">
      <el-form :model="dsForm" label-width="90px" size="small" class="mp-form-grid">
        <el-form-item :label="t('common.field.name')" required class="is-full">
          <el-input v-model="dsForm.name" :disabled="isViewingSystem" maxlength="100" :placeholder="t('projects.ds.namePlaceholder')" />
        </el-form-item>
        <el-form-item :label="t('projects.ds.fieldType')" :class="{ 'is-full': dsForm.db_type === 'sqlite' }">
          <el-select v-model="dsForm.db_type" :disabled="isViewingSystem" @change="onDsTypeChange">
            <el-option label="MySQL" value="mysql" />
            <el-option label="PostgreSQL" value="postgres" />
            <el-option :label="t('projects.ds.typeSqlite')" value="sqlite" />
            <el-option :label="t('projects.ds.typeRedis')" value="redis" />
          </el-select>
        </el-form-item>
        <el-form-item v-if="dsForm.db_type !== 'sqlite'" :label="t('projects.ds.fieldPort')" required>
          <el-input-number v-model="dsForm.port" :disabled="isViewingSystem" :min="1" :max="65535" />
        </el-form-item>
        <el-form-item :label="t('projects.ds.fieldHost')" required class="is-full">
          <el-input v-model="dsForm.host" :disabled="isViewingSystem" placeholder="127.0.0.1" />
        </el-form-item>
        <el-form-item :label="dsForm.db_type === 'redis' ? t('projects.ds.fieldDbIndex') : t('projects.ds.fieldDatabase')" required :class="{ 'is-full': dsForm.db_type === 'sqlite' }">
          <el-input v-model="dsForm.database_name" :disabled="isViewingSystem"
            :placeholder="dsForm.db_type === 'redis' ? t('projects.ds.dbIndexPlaceholder') : dsForm.db_type === 'sqlite' ? t('projects.ds.sqlitePathPlaceholder') : t('projects.ds.databasePlaceholder')" />
        </el-form-item>
        <el-form-item v-if="dsForm.db_type !== 'sqlite'" :label="t('projects.ds.fieldUsername')" :required="dsForm.db_type !== 'redis'">
          <el-input v-model="dsForm.username" :disabled="isViewingSystem" :placeholder="dsForm.db_type === 'redis' ? t('projects.ds.redisNoPassword') : t('projects.ds.usernamePlaceholder')" />
        </el-form-item>
        <el-form-item v-if="(!dsForm.id || dsForm.isClone) && dsForm.db_type !== 'sqlite'" :label="t('projects.ds.fieldPassword')" :required="!dsForm.id && dsForm.db_type !== 'redis'" class="is-full">
          <el-input v-model="dsForm.password" :disabled="isViewingSystem" type="password" show-password
            :placeholder="dsForm.db_type === 'redis' ? t('projects.ds.redisPasswordPlaceholder') : t('projects.ds.passwordPlaceholder')" />
          <span v-if="dsForm.isClone" class="db-hint">{{ t('projects.ds.clonePasswordHint') }}</span>
        </el-form-item>
        <el-form-item :label="t('common.field.notes')" class="is-full">
          <el-input v-model="dsForm.description" :disabled="isViewingSystem" type="textarea" :rows="2" maxlength="500" :placeholder="t('projects.ds.descriptionPlaceholder')" />
        </el-form-item>
      </el-form>
      <el-alert v-if="isViewingSystem" type="info" :closable="false" show-icon
        :title="t('projects.ds.systemReadonlyHint')" />
      <template #footer>
        <el-button size="small" @click="dsDialogVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
        <el-button v-if="!isViewingSystem" size="small" type="primary" :loading="saving" @click="onSaveDs" :icon="Check">{{ t('common.action.save') }}</el-button>
      </template>
    </el-dialog>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { ElMessage } from 'element-plus'
import { useI18n } from 'vue-i18n'
import { confirmAction } from '@/utils/confirm'
import { Check, Close, Connection, CopyDocument, Delete, Edit, Plus } from '@/components/icons'
import {
  createDataSource,
  deleteDataSource,
  listDataSources,
  testDataSource,
  updateDataSource,
  type DataSource,
  type DataSourcePayload,
} from '@/api/bank'
import { updateProject } from '@/api/projects'
import { loadProjectShared } from '@/utils/projectLoader'
import { useAssistantOverlay } from '@/composables/useAssistantOverlay'

const props = defineProps<{
  projectId: string
  /** 只读（公开项目访客）：隐藏新建/编辑/删除，测试连接照常用 */
  readonly?: boolean
}>()

const emit = defineEmits<{
  /** 任何资产变更后通知父级 */
  (e: 'changed'): void
}>()

const { t } = useI18n()

const datasources = ref<DataSource[]>([])
const saving = ref(false)
const testingId = ref<string | null>(null)
const togglingIds = ref<Record<string, boolean>>({})
const defaultDatasourceId = ref<string | null>(null)
const editingSystemRow = ref(false)
let reloadSeq = 0

async function reload(force = false) {
  const seq = ++reloadSeq
  try {
    const [ds, proj] = await Promise.all([
      listDataSources(props.projectId),
      loadProjectShared(props.projectId, { force }).catch(() => null),
    ])
    if (seq !== reloadSeq) return
    datasources.value = ds.data
    defaultDatasourceId.value = proj?.default_datasource_id ?? null
  } catch { /* 拦截器已提示 */ }
}

/** 系统数据源判定：preset_id 非空即系统行（唯一来源判据） */
function isSystemDs(row: DataSource): boolean {
  return row.preset_id != null
}

function dbTypeLabel(t?: string) {
  const map: Record<string, string> = {
    mysql: 'MySQL',
    postgres: 'PostgreSQL',
    sqlite: 'SQLite',
    redis: 'Redis',
  }
  return map[t || ''] || t || '—'
}

const dsDialogVisible = ref(false)
const dsForm = ref<Partial<DataSourcePayload> & { id?: string; isClone?: boolean; password?: string }>({})

function openDsDialog(row?: DataSource) {
  editingSystemRow.value = !!row && isSystemDs(row)
  dsForm.value = row
    ? { id: row.id, name: row.name, db_type: row.db_type, host: row.host, port: row.port,
        database_name: row.database_name, username: row.username, description: row.description,
        is_enabled: row.is_enabled ?? true }
    : { db_type: 'mysql', port: 3306, password: '' }
  dsDialogVisible.value = true
}
/** 系统行查看模式：连接参数/名称/备注全部禁用、隐藏保存 */
const isViewingSystem = computed(() =>
  !!dsForm.value.id && !dsForm.value.isClone && editingSystemRow.value,
)

/** 复制为模板：克隆连接参数，密码必填重填（旧密码永不复制） */
function onCloneDs(row: DataSource) {
  editingSystemRow.value = false
  dsForm.value = {
    isClone: true,
    name: t('projects.ds.clonedName', { name: row.name }),
    db_type: row.db_type, host: row.host, port: row.port,
    database_name: row.database_name, username: row.username,
    password: '', description: row.description,
  }
  dsDialogVisible.value = true
}

async function onToggleDsEnabled(row: DataSource, v: boolean) {
  if (props.readonly || togglingIds.value[row.id]) return
  togglingIds.value = { ...togglingIds.value, [row.id]: true }
  try {
    await updateDataSource(props.projectId, row.id, { is_enabled: v })
    ElMessage.success(v ? t('projects.ds.enabledMsg') : t('projects.ds.disabledMsg'))
    await reload()
    emit('changed')
  } catch { /* 拦截器已提示 */ }
  finally {
    const next = { ...togglingIds.value }
    delete next[row.id]
    togglingIds.value = next
  }
}

/** 设为默认数据源 */
async function onSetDefaultDs(row: DataSource) {
  if (props.readonly) return
  await updateProject(props.projectId, { default_datasource_id: row.id })
  ElMessage.success(t('projects.ds.setDefault', { name: row.name }))
  // force：刚改了默认数据源，不能读变更前的快照
  await reload(true)
  emit('changed')
}

const DS_DEFAULT_PORTS: Record<string, number | null> = { mysql: 3306, postgres: 5432, redis: 6379, sqlite: null }
function onDsTypeChange() {
  const dbType = dsForm.value.db_type || 'mysql'
  dsForm.value.port = DS_DEFAULT_PORTS[dbType] ?? undefined as unknown as number
  if (dbType === 'sqlite') {
    dsForm.value.host = dsForm.value.host || 'localhost'
    dsForm.value.username = dsForm.value.username || '-'
    dsForm.value.password = '-'
  } else if (dbType === 'redis' && !dsForm.value.id) {
    dsForm.value.username = dsForm.value.username || ''
  }
}

async function onSaveDs() {
  if (props.readonly) return
  if (isViewingSystem.value) return
  if (saving.value) return
  saving.value = true
  try {
    const f = dsForm.value
    const isNew = !f.id || f.isClone
    const { id: _id, isClone: _clone, ...rest } = f as Record<string, unknown>
    const basePayload = { ...rest } as unknown as DataSourcePayload
    if (!isNew) {
      const { password: _pw, ...patchPayload } = basePayload as DataSourcePayload & Record<string, unknown>
      await updateDataSource(props.projectId, f.id!, patchPayload)
    } else {
      await createDataSource(props.projectId, basePayload)
    }
    ElMessage.success(t('projects.ds.saved'))
    dsDialogVisible.value = false
    await reload()
    emit('changed')
  } finally {
    saving.value = false
  }
}

async function onDeleteDs(row: DataSource) {
  if (props.readonly) return
  if (isSystemDs(row)) {
    ElMessage.warning(t('projects.ds.systemManagedDelete'))
    return
  }
  if (!(await confirmAction(t('projects.ds.deleteConfirm', { name: row.name }), t('projects.ds.deleteTitle')))) return
  await deleteDataSource(props.projectId, row.id)
  ElMessage.success(t('projects.ds.deleted'))
  await reload()
  emit('changed')
}

async function onTestDs(row: DataSource) {
  testingId.value = row.id
  try {
    const { data } = await testDataSource(props.projectId, row.id)
    if (data.ok) ElMessage.success(t('projects.ds.testOk'))
    else ElMessage.error(t('projects.ds.testFail', { detail: JSON.stringify(data.detail) }))
  } finally {
    testingId.value = null
  }
}

onMounted(() => { void reload() })
defineExpose({ reload })
useAssistantOverlay(() => dsDialogVisible.value, 'datasource-edit')
</script>

<style scoped>
.project-ds-tab {
  max-width: 1100px;
}
.member-toolbar {
  margin-bottom: 16px;
  display: flex;
  align-items: center;
  gap: 8px;
}
/* 工具条提示：对齐系统次级文本（form-tip 只在父页 scoped，子组件需自带一份） */
.form-tip {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  line-height: 1.5;
}
/* 表单内辅助说明：同系统次级文本 */
.db-hint {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  line-height: 1.5;
}

</style>
