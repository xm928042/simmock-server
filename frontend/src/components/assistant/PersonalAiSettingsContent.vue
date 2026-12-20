<template>
    <p class="pa-hint">{{ t('aiAssistant.personalHint') }}</p>

    <div class="pa-toolbar">
      <el-button type="primary" size="small" @click="openForm()">
        <el-icon><Plus /></el-icon>{{ t('aiAssistant.personalNew') }}
      </el-button>
      <span class="pa-tip">{{ t('aiAssistant.personalDefaultHint') }}</span>
    </div>

    <el-skeleton v-if="loading" :rows="4" animated />

    <!-- 空态只给说明，不再重复渲染「新建」按钮：
         唯一入口是上方工具栏，避免同一屏出现两个同款主按钮。 -->
    <el-empty
      v-else-if="!merged.length"
      :description="t('aiAssistant.personalEmpty')"
      :image-size="72"
    />

    <!--
      个人配置与管理员授权的系统配置合并为一个列表：
      不再上下分区，靠每张卡片的「个人 / 系统」标签区分来源。
      两种行都有「启用」开关：个人行改自己的配置，系统行只落本人的启停偏好
      （不影响其他人和管理员设置）；编辑/测试/删除仍是个人配置专属。
    -->
    <div v-else class="mp-cfg-list pa-list">
      <div
        v-for="row in merged"
        :key="row.key"
        class="mp-cfg-card"
        :class="{ 'is-default': row.is_default, 'is-off': !row.available }"
      >
        <div class="mp-cfg-top">
          <span class="mp-cfg-dot" :class="{ on: row.available }" aria-hidden="true"></span>
          <span class="mp-cfg-name" :title="row.name">{{ row.name }}</span>
          <el-tag size="small" :type="row.source === 'system' ? 'warning' : 'info'">
            {{ row.source === 'system' ? t('aiAssistant.personalSourceSystem') : t('aiAssistant.personalSourcePersonal') }}
          </el-tag>
          <el-tag v-if="row.is_default" size="small" type="success">{{ t('common.state.default') }}</el-tag>
          <el-tag v-if="!row.enabled" size="small" type="info">{{ t('aiAssistant.personalDisabled') }}</el-tag>
          <el-tag v-if="row.source === 'system' && row.granted && !row.granted.has_key" size="small" type="warning">{{ t('aiAssistant.personalGrantedNoKey') }}</el-tag>
          <span class="mp-cfg-spacer"></span>
          <label class="mp-cfg-switch">
            <span>{{ t('common.state.enabled') }}</span>
            <el-switch
              size="small"
              :model-value="row.enabled"
              :loading="busyKeys.has(row.key)"
              @change="(v: boolean) => onToggleRow(row, v)"
            />
          </label>
          <!-- 「设为默认」始终渲染：默认项置灰而不是消失，右侧按钮不会左右跳 -->
          <span class="mp-cfg-actions">
            <el-button
              link type="success" size="small"
              :disabled="!row.available || row.is_default"
              @click="onSetDefault(row)"
              :icon="Check"
            >{{ t('common.action.setDefault') }}</el-button>
            <template v-if="row.personal">
              <el-tooltip :content="t('aiAssistant.personalTest')" placement="top" :show-after="300">
                <el-button link size="small" :icon="Connection" :loading="testingId === row.id" :aria-label="t('aiAssistant.personalTest')" @click="onTest(row.personal!)" />
              </el-tooltip>
              <el-tooltip :content="t('common.action.edit')" placement="top" :show-after="300">
                <el-button link type="primary" size="small" :icon="Edit" :aria-label="t('common.action.edit')" @click="openForm(row.personal!)" />
              </el-tooltip>
              <el-tooltip :content="t('common.action.delete')" placement="top" :show-after="300">
                <el-button class="mp-icon-danger" link size="small" :icon="Delete" :aria-label="t('common.action.delete')" @click="onDelete(row.personal!)" />
              </el-tooltip>
            </template>
          </span>
        </div>
        <div v-if="row.personal" class="mp-cfg-meta" :title="`${row.model} · ${row.personal.base_url}`">
          <span class="mp-cfg-meta-model">{{ row.model }}</span>
          <span class="mp-cfg-meta-sep" aria-hidden="true">·</span>
          <span class="mp-cfg-meta-url">{{ row.personal.base_url }}</span>
          <span class="mp-cfg-meta-sep" aria-hidden="true">·</span>
          <span>{{ protoLabel(row.personal.api_format) }}</span>
        </div>
        <div v-else class="mp-cfg-meta">
          <span class="mp-cfg-meta-model">{{ row.model }}</span>
          <span class="mp-cfg-meta-sep" aria-hidden="true">·</span>
          <span>{{ t('aiAssistant.personalGrantedManaged') }}</span>
        </div>
      </div>
    </div>

    <!-- 新建 / 编辑个人配置：Key 写一次，编辑留空不变更 -->
    <el-dialog
      v-model="formVisible"
      class="pa-config-dialog"
      :title="form.id ? t('aiAssistant.personalDialogEdit') : t('aiAssistant.personalDialogNew')"
      width="560px"
      append-to-body
      :close-on-click-modal="false"
    >
      <el-form :model="form" label-width="100px" size="small">
        <el-form-item :label="t('common.field.name')" required>
          <el-input v-model="form.name" maxlength="100" :placeholder="t('aiAssistant.personalNamePlaceholder')" />
        </el-form-item>
        <el-form-item :label="t('aiAssistant.personalFieldBaseUrl')" required>
          <el-input v-model="form.base_url" placeholder="https://api.example.com/v1" />
          <span class="pa-form-hint">{{ t('aiAssistant.personalBaseUrlHint') }}</span>
        </el-form-item>
        <el-form-item label="API Key" :required="!form.id">
          <el-input
            v-model="form.api_key"
            type="password"
            show-password
            autocomplete="new-password"
            :placeholder="form.id ? t('aiAssistant.personalKeyKeep') : t('aiAssistant.personalKeyPlaceholder')"
          />
          <span class="pa-form-hint">{{ form.id ? t('aiAssistant.personalKeyEditHint') : t('aiAssistant.personalKeyHint') }}</span>
        </el-form-item>
        <el-form-item :label="t('aiAssistant.personalFieldModel')" required>
          <el-input v-model="form.model" :placeholder="t('aiAssistant.personalModelPlaceholder')" />
        </el-form-item>
        <el-form-item :label="t('aiAssistant.personalFieldVision')">
          <el-checkbox v-model="form.supports_vision" />
          <span class="pa-form-hint">{{ t('aiAssistant.personalVisionHint') }}</span>
        </el-form-item>
        <el-form-item :label="t('aiAssistant.personalFieldProtocol')">
          <el-select v-model="form.api_format" style="width: 100%">
            <el-option :label="t('settings.protocolOpenaiOption')" value="openai_chat" />
            <el-option :label="t('settings.protocolAnthropicOption')" value="anthropic" />
            <el-option :label="t('settings.protocolResponsesOption')" value="openai_responses" />
          </el-select>
        </el-form-item>
        <el-form-item v-if="form.api_format === 'openai_chat' || !form.api_format" :label="t('aiAssistant.personalFieldProbe')">
          <el-select v-model="form.probe_mode" style="width: 100%">
            <el-option :label="t('aiAssistant.personalProbeAuto')" value="auto" />
            <el-option :label="t('aiAssistant.personalProbeModels')" value="models" />
            <el-option :label="t('aiAssistant.personalProbeChat')" value="chat" />
          </el-select>
        </el-form-item>
        <el-form-item v-if="auth.user?.is_super_admin ?? auth.user?.is_admin" :label="t('aiAssistant.personalFieldProxy')">
          <el-input v-model="form.proxy_url" :placeholder="t('aiAssistant.personalProxyPlaceholder')" />
          <span class="pa-form-hint">{{ t('aiAssistant.personalProxyHint') }}</span>
        </el-form-item>
        <el-form-item :label="t('aiAssistant.personalFieldTimeout')">
          <el-input-number v-model="form.timeout_s" :min="5" :max="600" :step="5" />
          <span class="pa-form-hint pa-inline">{{ t('settings.unitSecond') }}</span>
        </el-form-item>
        <el-form-item :label="t('aiAssistant.personalFieldBudget')">
          <el-input-number v-model="form.max_tokens" :min="256" :max="200000" :step="1000"
            controls-position="right" :placeholder="t('settings.budgetEmpty')" />
          <span class="pa-form-hint">{{ t('aiAssistant.personalBudgetHint') }}</span>
        </el-form-item>
        <el-form-item :label="t('aiAssistant.personalFieldContextWindow')">
          <el-input-number v-model="form.context_window" :min="4096" :max="2000000" :step="8192"
            controls-position="right" :placeholder="t('settings.contextWindowEmpty')" />
          <span class="pa-form-hint">{{ t('aiAssistant.personalContextWindowHint') }}</span>
        </el-form-item>
        <el-form-item :label="t('common.field.notes')">
          <el-input v-model="form.remark" type="textarea" :rows="2" maxlength="500" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button size="small" @click="formVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
        <el-button size="small" type="primary" :loading="saving" @click="onSave" :icon="Check">
          {{ t('common.action.save') }}
        </el-button>
      </template>
    </el-dialog>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage, ElMessageBox } from 'element-plus'
import { Check, Close, Connection, Delete, Edit, Plus } from '@/components/icons'

import {
  createMyAIConfig,
  deleteMyAIConfig,
  listMyAIConfigs,
  listMyGrantedAIConfigs,
  setMyAIConfig,
  setMyGrantedAIConfigEnabled,
  testMyAIConfig,
  updateMyAIConfig,
  type GrantedAIConfig,
  type PersonalAIConfig,
  type PersonalAIConfigPayload,
} from '@/api/aiProviders'
import { useAssistantStore } from '@/stores/assistant'
import { useAuthStore } from '@/stores/auth'
import { confirmAction } from '@/utils/confirm'

const props = withDefaults(defineProps<{ autoload?: boolean }>(), { autoload: true })

const { t } = useI18n()
const assistant = useAssistantStore()
// 个人出口代理仅管理员可见（普通用户 400，见规格 §607）
const auth = useAuthStore()

const loading = ref(false)
const saving = ref(false)
const testingId = ref<string | null>(null)
const busyId = ref<string | null>(null)
/** 开关的 loading 按 row.key 记（个人/系统两套 id 可能重号，不能用裸 id）。
 *  用集合而不是单个 key：两行先后切换时，先完成的一行不能把后一行的 loading 抹掉。 */
const busyKeys = ref<Set<string>>(new Set())
/** 列表刷新序号：启停/设默认会并发 load()，晚到的旧响应不能覆盖新状态。 */
let loadSeq = 0
/** 首次加载用骨架；之后的刷新保持列表在场，避免整块闪一下。 */
const hasLoaded = ref(false)
const options = ref<PersonalAIConfig[]>([])
const granted = ref<GrantedAIConfig[]>([])
const formVisible = ref(false)
const form = ref<Partial<PersonalAIConfigPayload> & { id?: string }>({})

/** 合并列表的一行：个人配置与系统授权配置共用一个卡片模板。
 *  顺序固定为「个人配置 → 系统授权配置」，各自按 id 倒序（新建在前）。
 *  刻意不按默认置顶：点「设为默认」时卡片不换位，只有标签与按钮状态变化。 */
interface ConfigRow {
  key: string
  source: 'personal' | 'system'
  id: string
  name: string
  model: string
  is_default: boolean
  /** 启用开关的当前值：个人行 = 自己的 is_enabled；系统行 = 本人启停偏好 */
  enabled: boolean
  /** 可用：个人行看是否启用；系统行看 Key 是否可解且本人未停用 */
  available: boolean
  personal?: PersonalAIConfig
  granted?: GrantedAIConfig
}

const byIdDesc = (a: { id: string }, b: { id: string }) => b.id.localeCompare(a.id)

const merged = computed<ConfigRow[]>(() => [
  ...options.value.slice().sort(byIdDesc).map((c): ConfigRow => ({
    key: `personal-${c.id}`,
    source: 'personal',
    id: c.id,
    name: c.name,
    model: c.model,
    is_default: c.is_default,
    enabled: c.is_enabled,
    available: c.is_enabled,
    personal: c,
  })),
  ...granted.value.slice().sort(byIdDesc).map((c): ConfigRow => ({
    key: `system-${c.id}`,
    source: 'system',
    id: c.id,
    name: c.name,
    model: c.model,
    is_default: c.is_default,
    enabled: c.user_enabled,
    available: c.has_key && c.user_enabled,
    granted: c,
  })),
])

function protoLabel(fmt?: string) {
  if (fmt === 'anthropic') return 'Anthropic'
  if (fmt === 'openai_responses') return 'Responses'
  return t('settings.protocolOpenai')
}

async function load() {
  const seq = ++loadSeq
  loading.value = !hasLoaded.value
  try {
    const [mine, grantedRes] = await Promise.all([
      listMyAIConfigs(),
      listMyGrantedAIConfigs().catch(() => null),
    ])
    if (seq !== loadSeq) return
    options.value = mine.data
    // 单侧失败（granted 被内层 catch 吞成 null）时保留上一次的系统行，
    // 否则一次网络抖动会让所有系统授权配置从界面消失，用户没法重新启用。
    if (grantedRes) granted.value = grantedRes.data
  } catch {
    // 错误提示由 axios 拦截器统一弹；已有数据时保留最后一次可用列表，
    // 一次网络抖动不该把个人配置和系统配置一起清空。
    if (seq !== loadSeq) return
    if (!hasLoaded.value) {
      options.value = []
      granted.value = []
    }
  } finally {
    if (seq === loadSeq) {
      loading.value = false
      hasLoaded.value = true
    }
  }
}

/** 个人配置变更后，点头部模型名要立刻跟着变，否则用户以为没生效。 */
async function refreshAssistant() {
  try {
    await assistant.refreshConfig()
  } catch {
    // 助手未打开时 refreshConfig 也可能失败；不阻塞配置保存
  }
}

function openForm(row?: PersonalAIConfig) {
  form.value = row
    ? {
        id: row.id,
        name: row.name,
        base_url: row.base_url,
        model: row.model,
        supports_vision: row.supports_vision ?? false,
        api_key: '',
        timeout_s: row.timeout_s,
        max_tokens: row.max_tokens ?? undefined,
        context_window: row.context_window ?? undefined,
        proxy_url: row.proxy_url || '',
        api_format: row.api_format || 'openai_chat',
        probe_mode: row.probe_mode || 'auto',
        remark: row.remark ?? '',
      }
    : {
        name: '',
        base_url: '',
        model: '',
        supports_vision: false,
        api_key: '',
        timeout_s: 600,
        max_tokens: undefined,
        context_window: undefined,
        proxy_url: '',
        api_format: 'openai_chat',
        probe_mode: 'auto',
        remark: '',
      }
  formVisible.value = true
}

async function onSave() {
  const f = form.value
  if (!f.name?.trim() || !f.base_url?.trim() || !f.model?.trim()) {
    ElMessage.warning(t('aiAssistant.personalRequired'))
    return
  }
  if (!f.id && !f.api_key?.trim()) {
    ElMessage.warning(t('aiAssistant.personalKeyRequired'))
    return
  }
  saving.value = true
  try {
    const payload: PersonalAIConfigPayload = {
      name: f.name.trim(),
      base_url: f.base_url.trim(),
      model: f.model.trim(),
      supports_vision: f.supports_vision ?? false,
      timeout_s: f.timeout_s ?? 600,
      max_tokens: f.max_tokens ?? null,
      context_window: f.context_window ?? null,
      proxy_url: (f.proxy_url || '').trim() || null,
      api_format: f.api_format || 'openai_chat',
      probe_mode: f.probe_mode || 'auto',
      remark: f.remark ?? null,
    }
    // 编辑时留空 = 不变更 Key；空串语义是清除，这里刻意不发送
    if ((f.api_key || '').trim()) payload.api_key = f.api_key!.trim()
    if (f.id) {
      const { api_key: _k, ...rest } = payload
      await updateMyAIConfig(f.id, _k ? payload : rest)
    } else {
      await createMyAIConfig(payload)
    }
    ElMessage.success(t('aiAssistant.personalSaved'))
    formVisible.value = false
    await load()
    await refreshAssistant()
  } catch {
    // 拦截器已提示；保持弹窗让用户重试
  } finally {
    saving.value = false
  }
}

function markBusy(key: string, busy: boolean) {
  const next = new Set(busyKeys.value)
  if (busy) next.add(key)
  else next.delete(key)
  busyKeys.value = next
}

async function onToggleRow(row: ConfigRow, value: boolean) {
  markBusy(row.key, true)
  try {
    if (row.personal) await onToggleEnabled(row.personal, value)
    else if (row.granted) await onToggleGranted(row.granted, value)
  } finally {
    markBusy(row.key, false)
  }
}

async function onToggleGranted(row: GrantedAIConfig, value: boolean) {
  try {
    await setMyGrantedAIConfigEnabled(row.id, value)
    await load()
    await refreshAssistant()
  } catch {
    // 拦截器已提示
  }
}

async function onToggleEnabled(row: PersonalAIConfig, value: boolean) {
  try {
    await updateMyAIConfig(row.id, { is_enabled: value })
    await load()
    await refreshAssistant()
  } catch {
    // 拦截器已提示
  }
}

async function onSetDefault(row: { id: string; name: string }) {
  busyId.value = row.id
  try {
    await setMyAIConfig(row.id)
    ElMessage.success(t('aiAssistant.personalDefaultSet', { name: row.name }))
    await load()
    await refreshAssistant()
  } catch {
    // 拦截器已提示
  } finally {
    busyId.value = null
  }
}

async function onDelete(row: PersonalAIConfig) {
  const ok = await confirmAction(
    t('aiAssistant.personalDeleteConfirm', { name: row.name }),
    t('aiAssistant.personalDeleteTitle'),
  )
  if (!ok) return
  busyId.value = row.id
  try {
    await deleteMyAIConfig(row.id)
    ElMessage.success(t('aiAssistant.personalDeleted'))
    await load()
    await refreshAssistant()
  } catch {
    // 拦截器已提示
  } finally {
    busyId.value = null
  }
}

async function onTest(row: PersonalAIConfig) {
  testingId.value = row.id
  try {
    const { data } = await testMyAIConfig(row.id)
    if (data.ok) {
      const models = data.models.length
        ? t('aiAssistant.personalTestModels', { n: data.models.length, models: data.models.join(t('projects.ai.modelSep')) })
        : ''
      ElMessage.success(t('aiAssistant.personalTestOk', { url: data.url }) + models)
    } else {
      const esc = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
      const tried = (data.tried || []).filter(Boolean)
      const html = [
        `<div>${esc(data.detail || t('aiAssistant.personalTestFailed')).replace(/\n/g, '<br>')}</div>`,
        data.url ? `<div style="margin-top:8px">${t('aiAssistant.personalTestAddress', { url: '<code>' + esc(data.url) + '</code>' })}</div>` : '',
        tried.length
          ? `<div style="margin-top:8px">${t('aiAssistant.personalTestTried')}<br>${tried.map((x) => `• <code>${esc(x)}</code>`).join('<br>')}</div>`
          : '',
      ].join('')
      ElMessageBox.alert(html, t('aiAssistant.personalTestFailedTitle', { name: row.name }), {
        type: 'error',
        dangerouslyUseHTMLString: true,
        customStyle: { width: '560px', maxWidth: '90vw' },
      })
    }
  } catch {
    // 拦截器已提示
  } finally {
    testingId.value = null
  }
}

defineExpose({ load })
onMounted(() => {
  // dialog 形态由容器在 @open 时调 load；个人中心 Tab 形态自行加载
  if (props.autoload) void load()
})
</script>

<style scoped>
.pa-hint {
  margin: 0 0 12px;
  color: var(--mp-color-text-secondary);
  font-size: 12px;
  line-height: 1.6;
}
.pa-toolbar {
  display: flex;
  align-items: center;
  gap: 12px;
  margin-bottom: 12px;
}
.pa-tip {
  color: var(--mp-color-text-secondary);
  font-size: 12px;
}
/* 卡片视觉与系统级 AI 配置、数据源列表共用 theme.css 的 .mp-cfg-*；
   这里只留列表的滚动约束。 */
.pa-list {
  width: 100%;
  max-height: 52vh;
  overflow: auto;
}
.pa-form-hint {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  line-height: 1.5;
}
.pa-inline {
  margin-left: 8px;
}
</style>
