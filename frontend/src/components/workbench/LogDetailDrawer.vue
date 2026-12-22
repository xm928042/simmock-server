<!--
  日志详情抽屉。

  设计取舍：
  - request / response 分两栏。前面只是 ``<pre>{{ JSON.stringify(detail, null, 2) }}</pre>``，
    一坨字串看起来不友好；这里改成 KV 表 + body 美化。
  - headers / query 用 el-table 渲染，方便复制单个值。
  - body 自动识别 JSON：能 parse 就 indent=2 美化；其它情况按原文显示。
  - 想保留「看原始 JSON」的退路：右上角用「结构化 / 原文」开关切换视图。
-->
<template>
  <el-drawer v-model="open" :title="t('logs.detailTitle')" direction="rtl" :size="drawerSize" :close-on-click-modal="true" class="ld-drawer">
    <template v-if="detail">
      <header class="ld-summary">
        <!-- 请求行：方法 + 命中点 + 路径 + 复制完整地址 -->
        <div class="ld-reqline">
          <protocol-badge :protocol="detail.protocol" :method="detail.request_method" :path="detail.request_path" size="md" />
          <el-tag :type="statusTagType(detail.response_status)" size="small">
            {{ detail.response_status }}
          </el-tag>
          <el-tooltip
            v-if="detail.ai_step_id != null"
            :content="detail.ai_actor ? t('logs.aiSourceTip', { actor: detail.ai_actor }) : t('logs.aiSourceTipAnon')"
            placement="top"
          >
            <el-tag size="small" type="primary" effect="plain">{{ t('logs.aiSourceTag') }}</el-tag>
          </el-tooltip>
          <el-tooltip
            :content="detail.api_id ? t('logs.hitApi') : t('logs.missApi')"
            placement="top"
          >
            <span class="ld-dot" :class="{ 'is-hit': !!detail.api_id }"></span>
          </el-tooltip>
          <code class="ld-path" :title="detail.request_path">{{ detail.request_path }}</code>
        </div>

        <!-- 操作行：复现 / 跳模板 / 问 AI；原文开关右对齐 -->
        <div class="ld-actions">
          <el-tooltip
            :content="detail.api_id ? t('logs.replayTip') : t('logs.replayTipDisabled')"
            placement="top"
          >
            <span>
              <el-button
                size="small"
                plain
                :disabled="!detail.api_id"
                @click="onReplay"
                :icon="VideoPlay"
              >{{ t('logs.replay') }}</el-button>
            </span>
          </el-tooltip>
          <el-tooltip
            :content="detail.api_id ? t('logs.recordTip') : t('logs.recordTipDisabled')"
            placement="top"
          >
            <span>
              <el-button
                size="small"
                plain
                :disabled="!detail.api_id || !detail.response_body"
                :loading="recording"
                @click="onRecord"
                :icon="Document"
              >{{ t('logs.record') }}</el-button>
            </span>
          </el-tooltip>
          <el-tooltip
            :content="detail.example_id && detail.api_id ? t('logs.goTemplateTip') : t('logs.goTemplateTipDisabled')"
            placement="top"
          >
            <span>
              <el-button
                size="small"
                plain
                :disabled="!detail.api_id || !detail.example_id"
                @click="onGoExample"
                :icon="Link"
              >{{ t('logs.goTemplate') }}</el-button>
            </span>
          </el-tooltip>
          <el-tooltip
            :content="detail.api_id ? t('logs.askAiTip') : t('logs.askAiTipDisabled')"
            placement="top"
          >
            <span>
              <el-button
                size="small"
                plain
                @click="onAskAi"
                :icon="ChatDotRound"
              >{{ t('logs.askAi') }}</el-button>
            </span>
          </el-tooltip>
          <el-switch
            v-model="rawMode"
            size="small"
            :active-text="t('logs.raw')"
            :inactive-text="t('logs.structured')"
            class="ld-toggle"
            :aria-label="t('logs.viewMode')"
            :aria-checked-label="rawMode ? t('logs.raw') : t('logs.structured')"
          />
        </div>

      </header>

      <!-- 正文视口固定高度上限，两种视图共用；切换不牵动抽屉外层布局 -->
      <div ref="viewPort" class="ld-viewport">
        <div v-show="rawMode" class="ld-view ld-view--raw">
          <body-preview-box :text="rawDetailText" format="auto" max-height="none" />
        </div>

        <div v-show="!rawMode" class="ld-view ld-view--structured">
          <section class="ld-section">
          <h2>{{ t('logs.basicInfo') }}</h2>
          <kv-table
            :data="metaKv"
            title=""
            :copy-keys="[t('logs.requestUrl')]"
          />
        </section>

        <!--
          body 字段没匹配上」，而不是只给「未命中模板」四个字。
          无诊断 / 脏数据时整块不渲染；**值永远不显示**（后端只落键名与类别）。
        -->
        <section
          v-if="matchDiagLines.length"
          class="ld-section"
          data-testid="log-match-diagnostics"
        >
          <h2>{{ t('logs.matchDiagnosis') }}</h2>
          <ul class="ld-match-diag">
            <li v-for="(line, i) in matchDiagLines" :key="i">{{ line }}</li>
          </ul>
        </section>

        <!--
          上游快照（设计规格 §6）：本次调用实际引用了哪些上游响应快照。
          `upstream_refs` 为 null / 缺字段 / 空数组 / 脏元素时**整块不渲染** ——
          抽屉是排障最后一站，宁可少一块也不能因为一个脏字段白屏。
        -->
        <section v-if="upstreamRefs.length" class="ld-section">
          <h2>{{ t('logs.upstream') }}</h2>
          <div class="ld-upstream">
            <div
              v-for="(r, i) in upstreamRefs"
              :key="`${r.kind}-${r.id}-${r.snapshotId}-${i}`"
              class="ld-upstream-row"
            >
              <el-tag size="small" type="info">{{ upstreamKindLabel(r.kind) }}</el-tag>
              <span class="ld-upstream-id" :title="r.id">#{{ shortId(r.id) }}</span>
              <span class="ld-upstream-snap" :title="r.snapshotId ?? undefined">
                {{ r.snapshotId === null ? '—' : t('logs.snapshot', { id: '#' + shortId(r.snapshotId) }) }}
              </span>
              <span class="ld-upstream-at">{{ r.at ? formatTime(r.at) : '—' }}</span>
            </div>
          </div>
        </section>

        <el-tabs v-model="activeTab" class="ld-tabs">
          <el-tab-pane :label="t('logs.tabRequest')" name="request" lazy>
            <kv-table
              title="Headers"
              :data="detail.request_headers"
            />
            <kv-table
              title="Query"
              :data="detail.request_query"
            />
            <body-view
              title="Body"
              :text="detail.request_body || ''"
            />
          </el-tab-pane>
          <el-tab-pane :label="t('logs.tabResponse')" name="response" lazy>
            <kv-table
              title="Headers"
              :data="detail.response_headers"
            />
            <!--
              任务 11（B5）：图片/资源响应。日志里存的是摘要（正文不入库，
              免认证端点会把日志表灌爆），所以这里给的是**摘要行 + 直达预览**。
              ⚠️ 端点读的是该响应模板**当前**的内容，不是历史快照 ——
              底下一行字明写这件事，指纹对不上时另有提示。
            -->
            <div v-if="isAssetLog" class="log-asset">
              <span class="log-asset-sum">{{ logBody.text }}</span>
              <el-button
                v-if="!assetPreviewUrl"
                size="small"
                link
                type="primary"
                :loading="imgLoading"
                :disabled="!previewGate.ok"
                @click="onViewImage"
                :icon="Picture"
              >{{ t('logs.viewImage') }}</el-button>
              <span v-else class="log-asset-now">
                {{ assetPayloadKind === 'url' ? t('logs.externalUrl') : t('logs.currentContent') }}
              </span>
              <!--
                准入失败的**原因常驻显示**，不靠 `:title` 悬停：
                原生 title 在 `disabled` 按钮上多数浏览器不显示（指针根本不触发），
                于是「为什么按钮点不动」就成了只有知道的知道的事。
                常驻小字也让 `onViewImage` 里那条 `if (!gate.ok)` 不再是
                不可达的死代码 —— 它是「点得动但这一条不该有预览」时的兜底。
              -->
              <span v-if="!previewGate.ok" class="log-asset-gate">{{ previewGateText }}</span>
              <!-- 「收起预览」只在真有预览时出现（否则点了没反应，是个死按钮） -->
              <el-button v-if="assetPreviewUrl" size="small" link @click="clearPreview" :icon="Close">
                {{ t('logs.collapsePreview') }}
              </el-button>
              <span v-if="shaHint" class="log-asset-changed">{{ shaHint }}</span>
            </div>
            <p v-if="imgError" class="log-asset-err">{{ imgError }}</p>
            <div v-if="assetPreviewUrl" class="log-asset-preview">
              <a
                v-if="assetPayloadKind === 'url'"
                :href="assetPreviewUrl"
                target="_blank"
                rel="noopener noreferrer"
              >{{ assetPreviewUrl }}</a>
              <img
                v-else
                :src="assetPreviewUrl"
                class="log-asset-img"
                :alt="t('logs.imageAlt')"
              />
            </div>
            <p v-if="isAssetLog" class="log-asset-note">
              {{ t('logs.assetNote') }}
            </p>
            <body-view
              title="Body"
              :text="detail.response_body || ''"
            />
          </el-tab-pane>
          <!--
            步骤明细：后端自 0037 起就一直在写，此前只写不读，界面上无处可看，
            而手册承诺了「每步实际生效的超时毫秒数」与「变量值只记掩码」两处。
            没配步骤（或脏数据被后端降级成 null）时不渲染这个页签，与本文件
            「空内容整块不渲染」的既有约定一致。
          -->
          <el-tab-pane v-if="stepPhases.length" :label="t('logs.tabSteps')" name="steps" lazy>
            <div data-testid="log-steps-detail">
              <div v-for="p in stepPhases" :key="p" class="ld-phase">
                <div class="ld-body-head">
                  <span class="ld-body-title">
                    {{ t('logs.phaseSteps', { phase: phaseLabel(p), n: stepsDetail?.[p]?.length }) }}
                  </span>
                </div>
                <body-preview-box :text="stepsText(p)" format="auto" />
              </div>
            </div>
          </el-tab-pane>
          </el-tabs>
        </div>
      </div>
    </template>

    <el-empty v-else :description="t('logs.emptyDetail')" />
  </el-drawer>
</template>

<script setup lang="ts">
import { computed, defineComponent, h, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { useAssistantStore } from '@/stores/assistant'
import {
  ASK_AI_STORAGE_KEY,
  buildSafeLogMethodSummary,
  classifyLogStatusForAi,
  type AskAiSlot,
} from '@/utils/askAiHandoff'
import { ChatDotRound, Close, Document, DocumentCopy, Link, Picture, VideoPlay } from '@/components/icons'
import { ElIcon, ElMessage } from 'element-plus'
import { logToExample } from '@/api/logs'
import { confirmAction } from '@/utils/confirm'
import { isRawConfirmRequired } from '@/utils/logRecording'

import type { LogDetail, LogStepDetail, LogStepsDetail } from '@/api/logs'
import { formatTime } from '@/utils/datetime'
import { copyToClipboard } from '@/utils/clipboard'
import { shortId } from '@/utils/shortId'
import { subPathOf } from '@/utils/lastCallContext'
import {
  normalizeMatchDiagnostics,
  type MatchConditionView,
  type MatchExampleView,
  type MatchGroup,
} from '@/utils/logMatchDiagnostics'
import { matchRuleLabel } from '@/utils/matchRuleLabel'
import { operatorLabel } from '@/utils/matchOps'
import { specificErrorText } from '@/utils/errorText'
import BodyPreviewBox from '@/components/common/BodyPreviewBox.vue'
import ProtocolBadge from '@/components/workbench/ProtocolBadge.vue'
import { fetchExampleImage, exampleImageErrorText } from '@/api/assetImage'
import { useDrawerSize } from '@/composables/useDrawerSize'
import { useAssistantOverlay } from '@/composables/useAssistantOverlay'
import {
  createObjectUrlHolder,
  logBodyKindOf,
  logPreviewGate,
  logPreviewGateText,
  readExampleImagePayload,
  sha256HexOf as sha256Hex,
  shaHintOf,
  shaUnknownCauseOf,
  shaVerdictOf,
} from '@/utils/assetLibrary'

const { t } = useI18n()

const props = defineProps<{
  visible: boolean
  detail: LogDetail | null
  /** 所属项目 id（回放跳转用） */
  projectId?: string | null
  /** 所属项目编码（用于拼接完整 /mock/{code} 请求地址） */
  projectCode?: string | null
}>()
const emit = defineEmits<{ (e: 'update:visible', v: boolean): void }>()

const open = computed({
  get: () => props.visible,
  set: (v) => emit('update:visible', v),
})

useAssistantOverlay(() => props.visible, 'log-detail')

/**
 * 抽屉宽度：桌面 55%，窄屏（<900px）95%。
 * 从写死 size="55%" 改为 useDrawerSize —— 55% 在 390px 视口下
 * 只有 215px，日志详情的请求/响应两块基本没法看；窄屏给 95% 才够。
 * （"绝不超出视口"由 theme.css 的 .el-drawer{max-width:calc(100vw - 32px)} 兜底。）
 */
const drawerSize = useDrawerSize('55%', '95%')

/**
 * 用此请求试一试——把方法/路径/头/query/body 存入回放槽，
 * 跳到对应接口详情页，编辑器自动打开试一试复现。未命中请求无 api 挂载，
 * 按钮禁用并解释。
 */
const router = useRouter()
const assistant = useAssistantStore()
function onReplay() {
  const d = props.detail
  if (!d?.api_id || !props.projectId) return
  try {
    sessionStorage.setItem(
      'simmock:replay',
      JSON.stringify({
        apiId: d.api_id,
        projectId: props.projectId,
        ctx: {
          method: d.request_method || 'GET',
          path: d.request_path && d.request_path.startsWith('/mock/')
            ? subPathOf(d.request_path)
            : (d.request_path && d.request_path.startsWith('/') ? d.request_path : subPathOf(d.request_path)),
          headers: d.request_headers || {},
          query: d.request_query || {},
          body: d.request_body || '',
        },
      }),
    )
  } catch {
    ElMessage.error(t('logs.replayStashFailed'))
    return
  }
  open.value = false
  router.push({
    name: 'workbench-api',
    params: { id: props.projectId, apiId: d.api_id },
  })
}

const recording = ref(false)
async function onRecord() {
  const d = props.detail
  if (!d?.api_id || !props.projectId) return
  recording.value = true
  try {
    try {
      await logToExample(props.projectId, d.id)
    } catch (e: any) {
      // 展示副本与原文有差异：必须让用户明确知道要发布未脱敏原文。
      // 只认后端精确键，普通 409 / 脱敏/空 body 错误照旧走失败提示。
      if (!isRawConfirmRequired(e)) throw e
      const ok = await confirmAction(
        specificErrorText(e),
        t('logs.recordRawConfirmTitle'),
      )
      if (!ok) return
      await logToExample(props.projectId, d.id, true)
    }
    ElMessage.success(t('logs.recordedStub'))
  } catch (e: any) {
    // 走真源：`detail` 可能是中文数组/字符串，`e.message` 是引擎英文（P2-5）
    ElMessage.error(specificErrorText(e) || t('logs.recordFailed'))
  } finally {
    recording.value = false
  }
}

/**
 * 带日志问 AI。
 *
 * 修复三处断链：
 * 1. 未命中接口（api_id=null）的日志以前按钮直接禁用——恰恰是这类最需要
 * 排障；现在任何可见日志都能问。
 * 2. 旧实现只写 `simmock:ai-ask` 并跳模板页，但面板重构后没有消费方
 * （提示「已带入」实际输入框是空的）。现在写完直接打开助手，由面板在
 * 打开时消费草稿。
 * 3. **不把请求头/请求体/响应体/模板名拼进用户消息**：这些字段由调用方
 * 或项目成员控制，拼进消息后会被意图判据当成用户指令扫描。助手按
 * 日志 ID 读取脱敏后的平台字段，原文留在日志详情里看。
 */
function onAskAi() {
  const d = props.detail
  if (!d) return
  const statusKind = classifyLogStatusForAi(d)
  const statusLabel = d.response_status ?? '—'
  const summary = buildSafeLogMethodSummary(d.request_method, d.protocol, d.response_status) || '—'
  const label = t('logs.aiContextLogChip', {
    shortId: shortId(d.id),
    summary,
  })
  let question = ''
  let placeholder = t('logs.aiPlaceholderGeneric')
  switch (statusKind) {
    case 'stub_miss':
      question = t('logs.aiPromptStubMiss')
      placeholder = t('logs.aiPlaceholderStubMiss')
      break
    case 'route_miss':
      question = t('logs.aiPromptRouteMiss')
      placeholder = t('logs.aiPlaceholderRouteMiss')
      break
    case 'server_error':
      question = t('logs.aiPromptServerError', { status: statusLabel })
      placeholder = t('logs.aiPlaceholderServerError', { status: statusLabel })
      break
    case 'client_error_hit':
      question = t('logs.aiPromptClientErrorHit', { status: statusLabel })
      placeholder = t('logs.aiPlaceholderClientError', { status: statusLabel })
      break
    case 'client_error_miss':
      question = t('logs.aiPromptClientErrorMiss', { status: statusLabel })
      placeholder = t('logs.aiPlaceholderClientError', { status: statusLabel })
      break
    case 'success_hit':
      question = ''
      placeholder = t('logs.aiPlaceholderSuccessHit', { status: statusLabel })
      break
    default:
      question = ''
      placeholder = t('logs.aiPlaceholderGeneric')
      break
  }
  const slot: AskAiSlot = {
    question,
    placeholder,
    log: {
      id: d.id,
      label,
      statusKind,
      status: d.response_status ?? null,
    },
  }
  try {
    sessionStorage.setItem(ASK_AI_STORAGE_KEY, JSON.stringify(slot))
  } catch {
    ElMessage.error(t('logs.stashFailed'))
    return
  }
  open.value = false
  void assistant.openAssistant({
    route: router.currentRoute.value.path,
    items: [],
    project_id: props.projectId ?? d.project_id ?? null,
    api_id: d.api_id ?? null,
    log_id: d.id,
  })
}

/** 跳到命中模板：关抽屉后打开对应接口详情并选中该模板 */
function onGoExample() {
  const d = props.detail
  if (!d?.api_id || !d?.example_id || !props.projectId) return
  open.value = false
  router.push({
    name: 'workbench-api',
    params: { id: props.projectId, apiId: d.api_id },
    query: { exampleId: String(d.example_id) },
  })
}

/** 基本信息 KV（与下方请求/响应共用同一表格组件，样式统一） */
const metaKv = computed(() => {
  const d = props.detail
  if (!d) return null
  const api = d.api_name
    ? (d.api_id ? `${d.api_name} #${shortId(d.api_id)}` : d.api_name)
    : (d.api_id ? `#${shortId(d.api_id)}` : '—')
  const example = d.example_name
    ? (d.example_id ? `${d.example_name} #${shortId(d.example_id)}` : d.example_name)
    : (d.example_id ? `#${shortId(d.example_id)}` : '—')
  const total = d.total_ms ?? d.latency_ms
  const base: Record<string, string> = {
    [t('logs.apiName')]: api,
    [t('logs.kvMatchType')]: matchRuleLabel(d.matched_rule),
    [t('logs.colName')]: example,
    [t('logs.kvLatency')]: t('logs.latencyValue', {
      total,
      render: d.latency_ms ?? '-',
      delay: d.delay_ms ?? 0,
    }),
    [t('logs.colClient')]: d.client_ip || '—',
  }
  if (d.ai_step_id != null) {
    base[t('logs.kvSource')] = d.ai_actor
      ? t('logs.kvSourceAi', { actor: d.ai_actor })
      : t('logs.kvSourceAiAnon')
  }
  base[t('logs.colTime')] = formatTime(d.created_at)
  base[t('logs.requestUrl')] = fullUrl.value || d.request_path || '—'
  return base
})

/** 拼接用户实际发送的完整请求地址：origin + (/mock/{projectCode}) + request_path + query */
const fullUrl = computed(() => {
  const d = props.detail
  if (!d?.request_path) return ''
  const origin = typeof window !== 'undefined' ? window.location.origin : ''
  let path = d.request_path
  const code = (props.projectCode || '').trim()
  if (code && d.protocol !== 'grpc' && !path.startsWith('/mock/')) {
    const normalizedSub = path.startsWith('/') ? path : `/${path}`
    path = `/mock/${encodeURIComponent(code)}${normalizedSub}`
  }
  let url = `${origin}${path}`
  const query = d.request_query
  if (query && Object.keys(query).length > 0) {
    const qs = new URLSearchParams(query as Record<string, string>).toString()
    if (qs) url += `?${qs}`
  }
  return url
})

/**
 * 上游快照引用（设计规格 §6）：`GET /logs/{id}` 新增字段 `upstream_refs`：
 * `[{kind: 'api'|'example', id, snapshot_id, at}] | null`。
 *
 * 归一原则与 `stepsDetail` 一致 —— 抽屉是排障最后一站，脏形态的期望表现是
 * 「少一块」，不是整个抽屉白屏：
 * - 非数组（null / 对象 / 字符串）→ 空数组（模板整块不渲染）
 * - 元素非对象 → 跳过
 * - 元素缺 kind / id → 跳过该条；缺 snapshot_id → 保留并显示「—」
 *   （后端 schema 允许 None，且「引用了 api 12」本身就是排障信息）
 * - `at` 缺失/非字符串 → 空串（展示为 `—`，不影响整条）
 * - 数字接受 number 与纯数字字符串；NaN / Infinity / 其它形态 → 跳过
 *
 * 类型：`LogDetail`（api/logs.ts）本任务不改，故用交叉类型收窄读取该新字段，
 * 不做运行时假设（读到的仍是 `unknown`，必须先归一）。
 */
interface UpstreamRefItem {
  kind: string
  id: string
  /** 快照 id；脏数据/缺字段时为 null（展示「—」，不丢整条） */
  snapshotId: string | null
  at: string
}
type LogDetailWithUpstream = LogDetail & { upstream_refs?: unknown }

const UPSTREAM_KIND_KEY: Record<string, string> = {
  api: 'logs.upstreamApi',
  example: 'logs.upstreamExample',
}
/** kind 显示名；未知 kind 原样回显（后端加新 kind 时前端不会变成空白） */
function upstreamKindLabel(kind: string): string {
  const key = UPSTREAM_KIND_KEY[kind]
  return key ? t(key) : kind
}
/** ID 字段归一：支持 UUID 字符串与有限数字，其余 → null */
function upstreamId(v: unknown): string | null {
  if (typeof v === 'string' && v.trim()) return v.trim()
  if (typeof v === 'number' && Number.isFinite(v)) return String(v)
  return null
}
function normalizeUpstreamRefs(raw: unknown): UpstreamRefItem[] {
  if (!Array.isArray(raw)) return []
  const out: UpstreamRefItem[] = []
  for (const item of raw) {
    if (!item || typeof item !== 'object' || Array.isArray(item)) continue
    const rec = item as Record<string, unknown>
    const kind = typeof rec.kind === 'string' ? rec.kind.trim() : ''
    const id = upstreamId(rec.id)
    if (!kind || id === null) continue
    out.push({
      kind,
      id,
      snapshotId: upstreamId(rec.snapshot_id),
      at: typeof rec.at === 'string' ? rec.at : '',
    })
  }
  return out
}
const upstreamRefs = computed<UpstreamRefItem[]>(() =>
  normalizeUpstreamRefs((props.detail as LogDetailWithUpstream | null)?.upstream_refs),
)

/* ---------------------------------------------------------------------------
 * 406 未匹配模板：具体是哪个条件没匹配上（0088 `match_diagnostics`）
 *
 * 实拍缺陷：用户配好接口与响应模板后调用返回 406，抽屉只显示「未命中模板」，
 * 助手也只会复述同一句——没人告诉他「请求头 x-tag 缺失」。
 * 结构归一与上界在 utils（可单测）；这里只做 i18n 渲染。
 * ------------------------------------------------------------------------- */
const matchDiag = computed(() => normalizeMatchDiagnostics(
  props.detail?.match_diagnostics,
))

const MATCH_GROUP_KEY: Record<MatchGroup, string> = {
  headers: 'logs.matchGroupHeaders',
  query: 'logs.matchGroupQuery',
  body: 'logs.matchGroupBody',
  path: 'logs.matchGroupPath',
}

function matchConditionText(cond: MatchConditionView): string {
  const group = t(MATCH_GROUP_KEY[cond.group])
  switch (cond.kind) {
    case 'missing':
      return t('logs.matchCondMissing', { group, key: cond.key })
    case 'unexpected':
      return t('logs.matchCondUnexpected', { group, key: cond.key })
    case 'variable_undefined':
      return cond.missingVars.length
        ? t('logs.matchCondVarUndefined', {
            group, key: cond.key, vars: cond.missingVars.join(', '),
          })
        : t('logs.matchCondVarUndefinedNoNames', { group, key: cond.key })
    case 'bad_expr':
      return t('logs.matchCondBadExpr', { group, key: cond.key })
    default:
      return t('logs.matchCondMismatch', {
        group, key: cond.key, operator: operatorLabel(cond.operator),
      })
  }
}

function matchExampleLabel(ex: MatchExampleView): string {
  let label: string
  if (ex.name && ex.exampleId !== null) {
    label = t('logs.matchTemplateLabel', { name: ex.name, id: shortId(ex.exampleId) })
  } else if (ex.name) {
    label = ex.name
  } else if (ex.exampleId !== null) {
    label = `#${shortId(ex.exampleId)}`
  } else {
    label = t('logs.matchTemplateUnnamed')
  }
  if (ex.isDefault) label += t('logs.matchTemplateDefault')
  return label
}

const matchDiagLines = computed<string[]>(() => {
  const diag = matchDiag.value
  if (!diag) return []
  if (diag.reason === 'no_response_templates') {
    return [t('logs.matchNoTemplates')]
  }
  if (diag.reason === 'project_not_found') {
    return [t('logs.matchProjectNotFound')]
  }
  if (diag.reason === 'path_not_matched') {
    return [t('logs.matchPathNotMatched')]
  }
  if (diag.reason === 'path_match_failed') {
    return [t('logs.matchPathMatchFailed')]
  }
  if (diag.reason === 'path_not_evaluated') {
    return [t('logs.matchPathNotEvaluated')]
  }
  if (diag.reason === 'method_not_matched') {
    const methods = diag.allowedMethods.join(t('logs.matchMethodSep'))
    return [methods
      ? t('logs.matchMethodNotMatched', { methods })
      : t('logs.matchMethodNotMatchedNoList')]
  }
  const lines: string[] = []
  for (const ex of diag.examples) {
    const label = matchExampleLabel(ex)
    if (ex.reason === 'no_enabled_conditions') {
      lines.push(t('logs.matchDisabledTemplate', { label }))
      continue
    }
    const conds = ex.failed.map(matchConditionText)
    if (!conds.length) continue
    const conditions = conds.join(t('logs.matchCondSep'))
    lines.push(ex.mode === 'any'
      ? t('logs.matchAnyTemplate', { label, conditions })
      : t('logs.matchTemplate', { label, conditions }))
  }
  if (diag.examples.some((ex) => ex.failedTruncated)) {
    lines.push(t('logs.matchMoreConditions'))
  }
  if (diag.truncated) lines.push(t('logs.matchMoreTemplates'))
  const hasBodyFailure = diag.examples.some((ex) => ex.failed.some((c) => c.group === 'body'))
  if (hasBodyFailure && diag.bodyFormat) {
    lines.push(
      diag.contentType
        ? t('logs.matchBodyFormatHintWithCt', {
            contentType: diag.contentType,
            format: diag.bodyFormat,
          })
        : t('logs.matchBodyFormatHint', { format: diag.bodyFormat }),
    )
  }
  return lines
})

// 「原文」视图：保留 JSON 全文显示，方便复制完整 payload；按需首次切入再序列化，避免默认结构化态白算大图。
const rawMode = ref(false)
const rawModeVisited = ref(false)
const rawDetailText = computed(() => {
  if ((!rawMode.value && !rawModeVisited.value) || !props.detail) return ''
  return JSON.stringify(props.detail, null, 2)
})
const viewPort = ref<HTMLElement>()
const viewScrollTop: Record<'raw' | 'structured', number> = { raw: 0, structured: 0 }

// el-switch 的 @change 在 v-model 翻转后触发：此时旧视图已隐藏，不能再从 DOM 读它的 scrollTop。
// 因此在 @change 之前用 watch 的 pre 回调先记录旧模式与旧位置；真值翻转后再由 syncRawModeScroll 恢复新模式的位置。
let previousRawMode = rawMode.value
// 用 watchPre 抢在 v-model 翻转 / DOM 隐藏前保存旧视图位置。
watch(rawMode, (next, prev) => {
  if (next) rawModeVisited.value = true
  const el = viewPort.value
  if (el) viewScrollTop[prev ? 'raw' : 'structured'] = el.scrollTop
  previousRawMode = next
  void nextTick(() => {
    const target = viewPort.value
    if (target) target.scrollTop = viewScrollTop[next ? 'raw' : 'structured']
  })
})
function syncRawModeScroll(): void {
  // @change 在 watch 的 DOM 更新后触发，这里只兜底，不再读/写旧视图位置。
  const target = viewPort.value
  if (target) {
    const expected = viewScrollTop[rawMode.value ? 'raw' : 'structured']
    if (Math.abs(target.scrollTop - expected) > 1) target.scrollTop = expected
  }
}

/** 请求 / 响应 / 步骤 小页签（仅结构化视图） */
const activeTab = ref<'request' | 'response' | 'steps'>('request')
// 切日志时页签回到请求，避免上一条停留在响应态造成误读；
// rawMode 视图偏好保留，但两条日志的阅读位置必须彼此独立。
watch(
  () => props.detail?.id,
  () => {
    activeTab.value = 'request'
    rawModeVisited.value = rawMode.value
    viewScrollTop.raw = 0
    viewScrollTop.structured = 0
    previousRawMode = rawMode.value
    const el = viewPort.value
    if (el) el.scrollTop = 0
  },
)

/** 阶段键与显示名。只认 pre / post，与后端写入侧一致。 */
const STEP_PHASES = ['pre', 'post'] as const
type StepPhase = (typeof STEP_PHASES)[number]
function phaseLabel(p: StepPhase): string {
  return t(p === 'pre' ? 'logs.phasePre' : 'logs.phasePost')
}

/**
 * 步骤明细归一。
 *
 * 后端已把脏形态（SQL NULL / JSON null / 顶层非对象 / 阶段非数组）降级过了，
 * 这里再收一道是因为抽屉是排障最后一站：万一后端归一漏了某种形态，
 * 期望的表现是「少一个页签」，而不是整个抽屉白屏。
 * 变量值原样透传——后端写入时就已掩码，前端不二次脱敏也不尝试还原。
 */
const stepsDetail = computed<LogStepsDetail | null>(() => {
  const raw: unknown = props.detail?.steps_detail
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const out: LogStepsDetail = {}
  for (const p of STEP_PHASES) {
    const arr = (raw as Record<string, unknown>)[p]
    if (Array.isArray(arr) && arr.length > 0) out[p] = arr as LogStepDetail[]
  }
  return Object.keys(out).length > 0 ? out : null
})

/** 实际有明细的阶段（两个都空就不渲染页签） */
const stepPhases = computed<StepPhase[]>(() =>
  STEP_PHASES.filter((p) => (stepsDetail.value?.[p]?.length ?? 0) > 0),
)

/** 阶段明细转 pretty JSON 交给 BodyPreviewBox，与 Body 区同一形态 */
function stepsText(p: StepPhase): string {
  return JSON.stringify(stepsDetail.value?.[p] ?? [], null, 2)
}

/* ---------------------------------------------------------------------------
 * 任务 11（B5）：图片/资源响应的「查看图片」
 *
 * 日志里存的是摘要（`CT · 字节数 · sha256 前 8 位`），**没有正文**——
 * 免认证的 mock 端点会把日志表灌爆。所以预览只能回 §7 的预览端点
 * 现取现解，而那读到的是**模板当前**的内容，不是这一条日志发生时的快照。
 * 这一点写进了界面文案，不是只写在注释里。
 * ------------------------------------------------------------------------- */

/** 响应体的形态判读（判据在 utils，可单测；此处不含任何判定规则）。 */
const logBody = computed(() => logBodyKindOf(props.detail?.response_body))
const isAssetLog = computed(() => logBody.value.kind !== 'plain')

const imgLoading = ref(false)
const imgError = ref('')
/** objectURL 或外链地址；URL 型资源拿到的是指针（平台不代抓），不是字节。 */
const assetPreviewUrl = ref('')
const assetPayloadKind = ref<'bytes' | 'url'>('bytes')
const shaVerdict = ref<'same' | 'changed' | 'unknown'>('unknown')

// 与预览卡同一套 holder：在途请求 + 卸载/切日志的 objectURL 生命周期
// （资源可达 11MB，漏一次就是一次静默泄漏）。
const assetHolder = createObjectUrlHolder({
  createUrl: (b: Blob) => URL.createObjectURL(b),
  revokeUrl: (u: string) => URL.revokeObjectURL(u),
})

const previewGate = computed(() => logPreviewGate(props.detail?.example_id, props.projectId))
const previewGateText = computed(() => logPreviewGateText(previewGate.value))
/**
 * 当前内容的完整摘要（拿不到时为空串）。留着是为了给 `shaHintOf` 判成因 ——
 * 「环境不支持」与「日志摘要脏」是两回事，文案不能说错（见 ShaUnknownCause）。
 */
const shaCurHex = ref('')
/** 指纹提示：成因由 `shaUnknownCauseOf` 从同一组判据推出。 */
const shaHint = computed(() =>
  shaHintOf(
    shaVerdict.value,
    assetPayloadKind.value,
    !!assetPreviewUrl.value,
    shaUnknownCauseOf(shaVerdict.value, logBody.value.kind === 'summary' ? logBody.value.sha : '', shaCurHex.value),
  ),
)

/**
 * 清空预览态。**本组件唯一的「复位函数」**。
 *
 * ## ⚠️ 不变式：`imgLoading` 的复位**只由这里负责**
 *
 * `imgLoading` 在 `onViewImage` 开头置 true，而收尾那行是
 * `finally { if (assetHolder.isCurrent(ticket)) imgLoading = false }`
 * **带 ticket 守卫的**。切日志会走 `clearPreview()` → `assetHolder.release()`
 * → `current = null` → 在途请求的 `isCurrent(ticket)` **必然为 false**
 * → `finally` 那行**不执行**；而上一版的 `clearPreview` 又没复位 `imgLoading`。
 * 结果：**没有任何路径**再把它置回 false。Element Plus 的
 * `use-button` 里 `disabled = _disabled || loading` 且 `handleClick` 直接
 * return，于是按钮**永久转圈且点不动**，直到整页刷新或换路由
 * （本抽屉在 `LogListView` 里是常驻挂载、不带 `v-if`，关抽屉重开也不复位）。
 *
 * 复现：点「查看图片」→ 请求在飞（资源可达 11MB，慢链路上是秒级）
 * → 切到另一条日志 → 新那条的按钮就废了。
 *
 * 所以**凡是进入「无预览」状态的路径，都必须经过本函数**，
 * 且本函数必须复位**全部**预览态：`assetPreviewUrl` / `assetPayloadKind` /
 * `imgError` / `shaVerdict` / **`imgLoading`**。
 * 新增预览态时记得同步加到这里 —— 漏一个的代价可能是「按钮永久卡死」
 * （`imgLoading`）或「上一条的内容挂在新那条上」（其余几个）。
 *
 * 这条路径**没有单元测试**（仓库无 jsdom，SFC 挂不上组件树），只有
 * `asset-library.test.mts` 9f 的接线 tripwire 盯着「本函数复位了 imgLoading」。
 */
function clearPreview() {
  assetHolder.release()
  assetPreviewUrl.value = ''
  assetPayloadKind.value = 'bytes'
  imgError.value = ''
  shaVerdict.value = 'unknown'
  shaCurHex.value = ''
  imgLoading.value = false   // ★见上：漏这一行会让「查看图片」永久转圈且点不动
}

/** 字节的 sha256（十六进制小写）。环境不支持时给 null —— 不给空串冒充摘要。 */
async function sha256HexOf(blob: Blob): Promise<string | null> {
  // ⚠️ `crypto.subtle` 只在 secure context 里存在（实测：纯 http + 非 localhost
  // 主机名下 `isSecureContext === false`，Chromium 129）。内部局域网部署正是
  // 那个形态，所以判据（连同 null 的语义）搬进 `utils/assetLibrary.ts::sha256HexOf`，
  // 它把 `subtle` 做成入参 —— 测试里能注入 `null` 把这条路径钉成行为，
  // 而不是钉成一句「我记得这里要判一下」的注释。
  return sha256Hex(await blob.arrayBuffer())
}

async function onViewImage() {
  // ⚠️ **先** clearPreview()，**后**判准入：上一版是「先判准入、过了才清」，
  // 于是准入失败那条路径带着上一条日志的残留状态（预览图/提示还在）。
  // 现在无论走哪条分支，进入时都是干净的。
  clearPreview()
  const gate = previewGate.value
  if (!gate.ok) {
    imgError.value = logPreviewGateText(gate)
    return
  }
  // 上面已判过 gate.ok，这里两个 id 必然存在（判据是 utils 的纯函数，单测覆盖）
  const exId = props.detail!.example_id as string
  const projectId = props.projectId as string
  const ticket = assetHolder.begin()
  imgLoading.value = true
  try {
    const { data } = await fetchExampleImage(projectId, exId)
    const payload = await readExampleImagePayload(data)
    if (!assetHolder.isCurrent(ticket)) return
    if (payload.kind === 'url') {
      // URL 型资源只回指针：平台不代抓（服务端永不请求那个地址）。
      assetPayloadKind.value = 'url'
      assetPreviewUrl.value = payload.url
      return
    }
    if (!(payload.blob instanceof Blob)) throw new TypeError(t('logs.previewNotBlob'))
    assetPayloadKind.value = 'bytes'
    assetPreviewUrl.value = assetHolder.adopt(ticket, payload.blob)
    if (!assetPreviewUrl.value) return   // 已过期/已废弃：adopt 返回空串
    const cur = await sha256HexOf(payload.blob)
    if (!assetHolder.isCurrent(ticket)) return
    const sha = logBody.value.kind === 'summary' ? logBody.value.sha : ''
    shaCurHex.value = cur || ''
    shaVerdict.value = shaVerdictOf(sha, cur)
  } catch (e) {
    if (!assetHolder.isCurrent(ticket)) return
    // 错误体也是 Blob（见 api/assetImage 模块头第 3 条），必须从里面抠文案
    imgError.value = await exampleImageErrorText(e, t('logs.previewUnavailable'))
  } finally {
    if (assetHolder.isCurrent(ticket)) imgLoading.value = false
  }
}

// 换一条日志就把上一条的预览收掉：否则「图已变更」与预览图会挂在**新**那条上，
// 而它俩描述的是上一条 —— 那是本项目登记过的「切一次就错位」形态。
//
// ⚠️ 这里**只能** release，不能 dispose：`dispose` 是**永久**废弃
// （`begin` 之后 `current` 恒为 null、`adopt` 恒返回空串），放在这里会让
// 「查看图片」从**第二条**日志起就永远不出图。release 已经能让在途请求被判
// 过期（`current = null`），正是这里要的语义。
watch(
  () => props.detail?.id,
  () => {
    clearPreview()
  },
)

// 两步**都必需**：release 回收当前在册的 objectURL（漏了就是当前这张图泄漏），
// dispose 让在途请求回来时 adopt 被拒（漏了就是卸载后接管一个没人回收的 url）。
// ⚠️ 顺序**无关**（实测：holder.dispose() 不清 live，先 dispose 也照样回收）——
// 上一版这里注释写「顺序不能换」并配了一条 order 断言，那是**过度声称**：
// 断言的是一个不存在的行为差异。诚实口径：两者都要，顺序随意。
onBeforeUnmount(() => {
  assetHolder.release()
  assetHolder.dispose()
})

function statusTagType(s: number | null | undefined) {
  if (typeof s !== 'number') return 'info'
  if (s >= 500) return 'danger'
  if (s >= 400) return 'warning'
  return 'success'
}

/**
 * KvTable：把 ``{ a: '1', b: '2' }`` 渲染成两列表格。
 *
 * 写成同文件局部组件避免再开一份独立 .vue。data 为 null/undefined/空对象
 * 时整块不渲染（无占位文案）。copyKeys 命中的行在值后追加复制图标
 *（与接口管理 Mock URL 的复制图标同式），点击复制该行原始值。
 */
const KvTable = defineComponent({
  name: 'KvTable',
  props: {
    title: { type: String, default: '' },
    data: {
      type: Object as () => Record<string, any> | null | undefined,
      default: null,
    },
    copyKeys: {
      type: Array as () => string[],
      default: () => [] as string[],
    },
  },
  setup(p) {
    const { t } = useI18n()
    async function copyRowValue(raw: unknown) {
      const text = typeof raw === 'object' && raw !== null ? JSON.stringify(raw) : String(raw ?? '')
      if (!text) return
      try {
        await copyToClipboard(text)
        ElMessage.success(t('logs.copied'))
      } catch {
        ElMessage.error(t('common.copy.failed'))
      }
    }
    return () => {
      const entries = p.data
        ? Object.entries(p.data).map(([k, v]) => ({
            key: k,
            // 值用 String 强转，对象/数组先 stringify，避免 cell 渲染失败
            value:
              typeof v === 'object' && v !== null
                ? JSON.stringify(v)
                : String(v),
            raw: v,
          }))
        : []
      // 空内容整块不渲染（无占位文案），避免"无请求头"与 Body 的"无"两套风格
      if (entries.length === 0) return null
      return h('div', { class: 'kv-table-block' }, [
        // 无标题时不占位：基本信息这类由外层 .ld-section h2 统一样式
        p.title ? h('div', { class: 'kv-table-title' }, p.title) : null,
        h(
          'table',
          { class: 'kv-table' },
          [
            h('tbody', entries.map((e) =>
              h('tr', { key: e.key }, [
                h('td', { class: 'kv-k' }, e.key),
                h('td', { class: 'kv-v' }, [
                  e.value,
                  p.copyKeys.includes(e.key)
                    ? h('button', {
                        type: 'button',
                        class: 'kv-copy',
                        title: t('common.action.copy'),
                        onClick: () => copyRowValue(e.raw),
                      }, [
                        h(ElIcon, null, { default: () => h(DocumentCopy) }),
                      ])
                    : null,
                ]),
              ]),
            )),
          ],
        ),
      ])
    }
  },
})

/**
 * BodyView：Body 展示（标题 + 结构化树）。
 * - JSON / XML / HTML 走公共 JsonTreeView（与接口编辑器预览同一组件），
 *   默认全展、节点可逐层折叠，工具条可一键全展/全收
 * - 纯文本走行号版式（内核 text 分支，JsonTreeView 内部处理）
 * - 空内容整块不渲染
 * 写成同文件 defineComponent，避免再开一份独立 .vue
 */
const BodyView = defineComponent({
  name: 'BodyView',
  props: {
    title: { type: String, required: true },
    text: { type: String, default: '' },
  },
  setup(p) {
    return () => {
      const body = p.text || ''
      // 空内容整块不渲染（无占位文案）
      if (!body.trim()) return null
      return h('div', { class: 'ld-body' }, [
        h('div', { class: 'ld-body-head' }, [
          h('span', { class: 'ld-body-title' }, p.title),
        ]),
        h(BodyPreviewBox, { text: body, format: 'auto' }),
      ])
    }
  },
})
</script>

<!-- Teleport 到 body 的抽屉根节点打不到本组件 scoped 属性；body 布局规则必须全局写，
     用 .ld-drawer 限定作用域，避免影响其它抽屉。 -->
<style>
.ld-drawer .el-drawer__body {
  display: flex;
  flex-direction: column;
  min-height: 0;
  overflow: hidden;
}
</style>

<style scoped>
.ld-summary {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding-bottom: 12px;
  border-bottom: 1px solid var(--mp-color-border-light);
  margin-bottom: 12px;
}

/* 请求行：方法 + 命中点 + 路径 + 复制 */
.ld-reqline {
  display: flex;
  align-items: center;
  gap: 8px;
}
.ld-dot {
  width: 8px;
  height: 8px;
  flex: none;
  border-radius: 50%;
  background: var(--mp-color-warning);
}
.ld-dot.is-hit {
  background: var(--mp-color-success);
}
.ld-path {
  flex: 1;
  min-width: 0;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12.5px;
  color: var(--mp-color-text-primary);
  background: var(--mp-color-bg-soft);
  border: 1px solid var(--mp-color-border-light);
  border-radius: 8px;
  padding: 6px 10px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

/* 操作行：三个动作左聚，视图切换推到最右 */
.ld-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.ld-actions .ld-toggle {
  margin-left: auto;
  flex: 0 0 auto;
}
/* 两个标签常驻在轨道两侧，只有颜色随 rawMode 切换；滑块只做状态指示，
   不携带文字移动，避免「原文/结构化」左右跳动。
   Element Plus 关闭态渲染 active-text 在左、inactive-text 在右，这里按该项目
   的语义把左侧固定为「结构化」、右侧固定为「原文」。 */
.ld-actions .ld-toggle {
  --el-switch-on-color: var(--mp-color-primary);
  --el-switch-off-color: var(--mp-color-primary);
  --el-switch-border-color: var(--mp-color-border-light);
  gap: 2px;
}
.ld-actions .ld-toggle .el-switch__label {
  font-size: 12px;
  margin: 0;
  color: var(--mp-color-text-secondary);
}
.ld-actions .ld-toggle .el-switch__label.is-active {
  color: var(--mp-color-primary);
}
.ld-actions .ld-toggle .el-switch__core {
  width: 34px !important;
  min-width: 34px !important;
  height: 18px !important;
  border-radius: 9px !important;
}

/* 内容视口：两种视图共用一个固定高度上限的滚动容器。
   v-show 常驻避免切换时外层高度从 901px 突变到 661px，滚动位置由 rawMode 监听分别保存。 */
.ld-viewport {
  flex: 1;
  min-height: 0;
  margin-top: 8px;
  overflow-y: auto;
  overscroll-behavior: contain;
}
.ld-view--raw, .ld-view--structured { min-height: 100%; }

.ld-section { padding-bottom: 6px; }
/*
 * 区块小标题：基本信息 / 上游快照。
 * ⚠️ 用 h2 不是 h4：抽屉是 teleport 到 body 的独立
 * landmark（EP 给它 role=dialog + aria-label=标题），内部标题从 h2 起算。
 * 原来用 h4 而全站 <h3> 数量为 0 —— 屏幕阅读器的标题导航会从 h1 直接跳到 h4，
 * 中间两级不存在。改成 h2 后层级连续。
 */
.ld-section h2 {
  margin: 4px 0 8px;
  font-size: 13px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}

/* 上游快照：一行一条引用（kind 中文名 / id / 快照 id / 时间），
   字号与基本信息 KV 表一致，id 用等宽字方便对照日志。 */
.ld-upstream {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.ld-upstream-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  font-size: 12.5px;
}
.ld-upstream-id {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  color: var(--mp-color-text-primary);
}
.ld-upstream-snap {
  color: var(--mp-color-text-secondary, #909399);
}
.ld-upstream-at {
  color: var(--mp-color-text-tertiary, #909399);
}
/* 406 匹配诊断：列表式，键名等宽以便对照配置 */
.ld-match-diag {
  margin: 0;
  padding-left: 18px;
  display: flex;
  flex-direction: column;
  gap: 4px;
  font-size: 12.5px;
  line-height: 1.55;
  color: var(--mp-color-text-secondary, #606266);
}
.ld-match-diag li::marker {
  color: var(--mp-color-text-tertiary, #909399);
}

/* 请求 / 响应小页签：紧凑，与二级小标题同高 */
.ld-tabs :deep(.el-tabs__header) {
  margin-bottom: 8px;
}
.ld-tabs :deep(.el-tabs__item) {
  height: 32px;
  line-height: 32px;
  padding: 0 12px;
  font-size: 13px;
}
.ld-tabs :deep(.el-tabs__nav-wrap::after) {
  height: 1px;
}

.ld-body { margin-top: 8px; }
/* 步骤明细的每个阶段块：前后置之间留白，其余沿用 Body 区的标题/盒子 */
.ld-phase { margin-top: 8px; }
/* 二级小标题：Body（与 KV 表格的 Headers / Query / 基本信息同级同式）。
 * 必须 :deep：标题节点由同文件 BodyView（defineComponent，非 SFC）渲染，
 * 拿不到本 SFC 的 scope id，裸 .ld-body-title 永不命中（实测回退到 16px 深色字） */
:deep(.ld-body-title) {
  font-size: 12px;
  font-weight: 600;
  color: var(--mp-color-text-secondary);
  margin-bottom: 4px;
}

/* Body 深底盒子与「原始 JSON」盒子均已由 BodyPreviewBox 统一提供
 * （原 :deep(.body-wrap) / :deep(.body-box) / .raw-box 随组件换掉一并删除：
 *   盒子自带 #262626 底、边框、圆角与 #d4d4d4 正文色） */

:deep(.ld-body-head) {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 4px;
}

:deep(.kv-table-block) { margin-bottom: 10px; }
/* 二级小标题：基本信息 / Headers / Query（与 Body 同级同式） */
:deep(.kv-table-title) {
  font-size: 12px;
  font-weight: 600;
  color: var(--mp-color-text-secondary);
  margin-bottom: 4px;
}
:deep(.kv-table) {
  width: 100%;
  border-collapse: collapse;
  font-size: 12.5px;
  border: 1px solid var(--mp-color-border-light);
}
:deep(.kv-table td) {
  border: 1px solid var(--mp-color-border-light);
  padding: 4px 8px;
  vertical-align: top;
  word-break: break-all;
}
:deep(.kv-table .kv-k) {
  background: var(--mp-color-bg-soft);
  width: 30%;
  color: var(--mp-color-text-regular);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
}
:deep(.kv-table .kv-v) {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
}
/* 行内复制图标（与接口管理 Mock URL 的复制图标同式）：默认浅灰，hover 主色 */
:deep(.kv-copy) {
  margin-left: 8px;
  padding: 0;
  border: none;
  background: transparent;
  cursor: pointer;
  color: var(--mp-color-text-tertiary, #909399);
  vertical-align: -2px;
}
:deep(.kv-copy:hover) {
  color: var(--mp-color-primary, #409eff);
}
:deep(.kv-copy .el-icon) {
  font-size: 13px;
}

/* 配色取 theme.css 的 --mp-chip-*：白字压 EP 默认饱和色只有 2.2~3.1:1，
   这里全部 ≥4.5:1（唯一真源在 theme.css，勿再手写色值）。 */
.m-tag {
  font-size: 11px;
  font-weight: 700;
  padding: 1px 6px;
  border-radius: 3px;
  color: #fff;
}
/* 任务 11（B5）：图片/资源响应摘要行与预览 */
.log-asset {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 8px 0 4px;
  flex-wrap: wrap;
}
.log-asset-sum {
  font-size: 12px;
  color: var(--mp-color-text-secondary, #909399);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  word-break: break-all;
}
.log-asset-now {
  font-size: 12px;
  color: var(--mp-color-text-secondary, #909399);
}
.log-asset-changed {
  font-size: 12px;
  color: var(--mp-chip-template);
}
/* 准入失败的原因：常驻小字（不靠 title 悬停，disabled 控件上 title 不显示） */
.log-asset-gate {
  font-size: 12px;
  color: var(--mp-color-text-tertiary, #909399);
}
/* 正文不入库这句话是规格 §8 的硬性要求，必须**看得见**（不能只写在注释里） */
.log-asset-note {
  font-size: 11px;
  color: var(--mp-color-text-tertiary, #909399);
  margin: 4px 0 0;
}
.log-asset-err {
  font-size: 12px;
  color: var(--mp-chip-delete);
  margin: 4px 0 0;
  word-break: break-all;
}
.log-asset-preview { margin-top: 6px; }
.log-asset-preview a {
  color: var(--el-color-primary, #409eff);
  font-size: 12px;
  word-break: break-all;
}
.log-asset-img {
  max-width: 100%;
  max-height: 260px;
  object-fit: contain;
  border: 1px solid var(--mp-color-border-light, #eef0f3);
  border-radius: 4px;
  background: var(--mp-color-bg-card);
  display: block;
}

.m-get { background: var(--mp-chip-get-solid); }
.m-post { background: var(--mp-chip-post-solid); }
.m-put { background: var(--mp-chip-put-solid); }
.m-delete { background: var(--mp-chip-delete-solid); }
.m-patch { background: var(--mp-chip-patch-solid); }
.m-head, .m-options { background: var(--mp-chip-head-solid); }
</style>
