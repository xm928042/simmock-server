<!--
  「试一试」的请求卡：一张深色卡装下整个模拟请求。
  ## 为什么从「折叠 details + 行内表单 + 三张键值表 + textarea」改成深色卡 + 页签
  旧形态四个问题：① 三张白表竖叠占掉一整屏，而 GET 请求常见只有 query 有值；
  ② 「测试发送」在抽屉最底部，改完 body 要滚回去才能点；③ 响应结果更在按钮下面，
  改任何一个字段都看不见刚发出去的那条；④ 整套长得和「新建操作」毫无关系，而两者
  做的其实是同一件事（描述一次 HTTP 请求）。
  改完之后与 BankOpDialog「新建操作」的请求卡同形：方法 + 路径 + 测试发送在第一行，
  页签条第二行，编辑器在下。样式值逐字取自那边的 .op-* / CodeTemplateCard，但**类名
  全部换成 trc-** —— 那些是 BankOpDialog 的 scoped 样式，跨组件不生效，抄名字只会
  静默掉回浏览器默认（白底黑字），而这正是当年用户连着五轮反馈白块的成因。
  ## 两笔记在账上的损失
  ① Headers 用 JSON 文本框，丢了旧 KvEditor 的**字段名联想**（Content-Type /
  Authorization 那套建议）和免手写转义。换来的是与「新建操作」的 Headers 页签
  完全同形。要找回联想，得在文本框上做字段名补全，那是另一个改动。
  ② path_params 不再有可编辑表格（见下），对模板实时预览的影响：`${path_params.*}`
  现在取的是**从路径推导**的值（commit 时写回 ctx），不再是手填值。手册教的
  `${path_params.id}` 照样能渲染，且渲染出来的就是真实请求会用的那个值。
  ## path_params 为什么没有表格
  它曾是一张键值表，但那是**死控件**：仅匹配时后端 MatchTestRequest 根本没有
  path_params 字段（backend/app/routers/examples.py:558），只用 path 重新提取
  （同文件 629 行 _try_match）；前端「逐条预判」也是拿自己那份 dict 近似算的
  （TryRunner.vue:799-801）。表里改值什么都不变，比没有更糟。
  所以它降级成路径框下的**只读回显**，由上方路径按路由模板实时推导
  （utils/tryRequestCard.ts 的 pathParamsEcho，口径与后端 _template_to_regex 一致）。
  路径框本身就是 path_params 的编辑器：改路径，回显跟着变。
  ## 查询参数的真相是字典，不是路径
  ctx.query 字典是后端 preview / match-test 消费的东西；路径里不放查询串
  （粘贴导入历来就把查询摘进 query，utils/importRequest.ts:118）。用户在路径框里
  手打了 ?a=1 时，@change 会把它摘进 Params 表并从路径里去掉 —— 否则那份查询串会
  被 buildSendUrl 的 searchParams 再拼一遍，发出去两个 a。
-->
<template>
  <code-template-card
    ref="cardEl"
    class="trc-card"
    :style="pinMinHeight ? { minHeight: `${pinMinHeight}px` } : undefined"
  >
    <!-- 第一行：方法 + 路径 + 测试发送。测试发送与当前在哪个页签无关，任何页签下
         都得能点；塞进页签就会只对一个可见。 -->
    <template #top>
      <div class="trc-req-row">
        <!-- 原生 select 而不是 el-select：EP 那套 wrapper 的底色/描边走自己的变量
             与规则，在 #1e1e1e 上要一路覆盖，而覆盖一旦不生效就是一块白。 -->
        <!-- ⚠️ @change 不能省：v-model 只改本地草稿，不上报父组件；父级的 localCtx
             不更新，「测试发送」发出去的就是旧方法（只改方法时必然复现，实测
             GET→POST 服务端仍收 GET）。path/ip/body 各有 @input、headers 走
             onHeadersInput、query 走 onQueryRows，唯独 select 没有原生 input 事件。 -->
        <select
          v-model="local.method" class="trc-native-sel trc-method" :aria-label="t('try.methodAria')"
          @change="commit"
        >
          <option v-for="m in METHODS" :key="m" :value="m">{{ m }}</option>
        </select>
        <div
          class="trc-path-field" role="group" :aria-label="t('try.pathAria')"
          @focusout="onPathChange" @keydown.enter="onPathChange"
        >
          <var-input
            :model-value="local.path || ''"
            plain
            tone="dark"
            :trigger-offset-right="66"
            placeholder="/api/xxx"
            :project-id="projectId || ''"
            :api-id="apiId ?? null"
            scene="outbound_request"
            :invalid="!!pathVarError"
            @update:model-value="onPathInput"
          />
          <span class="trc-path-acts">
            <el-tooltip :content="t('try.copyPath')" placement="top">
              <button type="button" class="trc-icon-btn" :aria-label="t('try.copyPath')" @click="copyPath">
                <el-icon><document-copy /></el-icon>
              </button>
            </el-tooltip>
            <el-tooltip :content="t('try.expandEdit')" placement="top">
              <button type="button" class="trc-icon-btn" :aria-label="t('try.expandPathAria')" @click="expandField = 'path'">
                <el-icon><full-screen /></el-icon>
              </button>
            </el-tooltip>
          </span>
        </div>
        <!-- Headers 非法时禁用发送：否则发出去的是上一次的合法头，而用户以为自己
             改的那版生效了（改 token 场景下就是 401 且原因不明）。禁用态要包一层
             span，EP 对 disabled 的 el-button 不派发鼠标事件，不包看不到原因。 -->
        <el-tooltip :content="sendTip" placement="top">
          <span class="trc-run-wrap">
            <el-button
              class="trc-run" :loading="sending"
              :disabled="!mockBaseUrl || !!headersErr" @click="emit('send')"
            >
              <el-icon><video-play /></el-icon>{{ t('try.send') }}
            </el-button>
          </span>
        </el-tooltip>
      </div>

      <!-- path_params 只读回显：紧跟路径框，因为它就是路径的一种看法 -->
      <p class="trc-echo" :class="{ 'is-warn': echo.kind === 'miss' }" :title="echoTip">
        <span>{{ echoText }}</span>
        <span v-if="echo.kind === 'ok'" class="trc-echo-tag">{{ t('try.echoExtracted') }}</span>
        <span v-else-if="echo.kind === 'miss'" class="trc-echo-tag">{{ t('try.echoTemplate', { path: apiPath || t('try.notConfigured') }) }}</span>
      </p>

      <div class="trc-meta-row">
        <span class="trc-meta-label">{{ t('try.clientIp') }}</span>
        <input
          v-model="local.client_ip" class="trc-native-input trc-ip" type="text"
          :placeholder="t('try.optional')" :aria-label="t('try.clientIp')" @input="commit"
        >
      </div>
      <!--
        Mock 端点独立成行：与客户端 IP 同行时只剩几百 px，URL 一长就折成两三行
        碎字。
      -->
      <p class="trc-meta-hint">{{ t('try.mockEndpoint', { url: mockBaseUrl || t('try.notConfigured') }) }}</p>
    </template>

    <!-- 页签条：统一由 HttpTabs 提供，保留 trc-* 类名和 trc-tab-* DOM id。 -->
    <template #format>
      <HttpTabs
        v-model="activeTab"
        id-prefix="trc"
        :tabs="tabsWithMeta"
        :aria-label="t('try.tablistAria')"
      />
    </template>

    <template #actions>
      <el-tooltip :content="fmtTip" placement="top">
        <span>
          <button type="button" class="trc-icon-btn" :disabled="!canFormat" :aria-label="t('try.formatJsonAria')" @click="onFormat">
            <el-icon><brush /></el-icon>
          </button>
        </span>
      </el-tooltip>
      <el-tooltip :content="t('try.copyTabTip')" placement="top">
        <button type="button" class="trc-icon-btn" :aria-label="t('try.copyTabAria')" @click="onCopyTab">
          <el-icon><document-copy /></el-icon>
        </button>
      </el-tooltip>
      <el-tooltip :content="activeTab === 'params' ? t('try.paramsNoExpand') : t('try.expandEdit')" placement="top">
        <span>
          <button type="button" class="trc-icon-btn" :disabled="activeTab === 'params'" :aria-label="t('try.expandEdit')" @click="expandField = activeTab">
            <el-icon><full-screen /></el-icon>
          </button>
        </span>
      </el-tooltip>
    </template>

    <!-- v-show 而不是 hidden：保住每个文本框的光标/滚动/撤销栈（BankOpDialog 同） -->
    <template #editor>
      <!--
        三个页签**统一高度**（此前 Params / Headers / Body 内容长短不同，
        切页签时整张卡片会跳）。定高容器 + 每个页签内部滚动。
      -->
      <div class="trc-panes">
      <div v-show="activeTab === 'params'" id="trc-pane-params" class="trc-pane" role="tabpanel" aria-labelledby="trc-tab-params">
        <!-- 复用 BodyKvRows：有序 + 可停用，与「新建操作」的 Params 页签同一个组件、
             同一套深色样式。停用的行不进 ctx.query，但留在表里。 -->
        <div class="trc-pane-fill trc-pane-fill--boxed">
          <body-kv-rows
            :model-value="queryRows" mode="params" :project-id="projectId || ''"
            vars-enabled :api-id="apiId ?? null" :var-errors="varErrors"
            scene="outbound_request"
            @update:model-value="onQueryRows"
          />
        </div>
        <p v-if="dupKeys.length" class="trc-dup">
          {{ t('try.dupKeys', { keys: dupKeys.join(t('common.sep.list')) }) }}
        </p>
      </div>

      <div v-show="activeTab === 'headers'" id="trc-pane-headers" class="trc-pane" role="tabpanel" aria-labelledby="trc-tab-headers">
        <div class="trc-hdr-toolbar">
          <div class="trc-fmt-group">
            <button
              type="button" class="trc-fmt-btn"
              :class="{ 'is-on': headersMode === 'table' }"
              @click="switchHeadersMode('table')"
            >{{ t('bodyKvRows.modeTable') }}</button>
            <button
              type="button" class="trc-fmt-btn"
              :class="{ 'is-on': headersMode === 'json' }"
              @click="switchHeadersMode('json')"
            >{{ t('bodyKvRows.modeJson') }}</button>
          </div>
        </div>
        <div v-if="headersMode === 'table'" class="trc-pane-fill trc-pane-fill--boxed">
          <body-kv-rows
            :model-value="headerRows" mode="headers" :project-id="projectId || ''"
            vars-enabled :api-id="apiId ?? null" :var-errors="varErrors"
            scene="outbound_request"
            @update:model-value="onHeaderRows"
          />
        </div>
        <div v-else class="trc-pane-fill">
          <var-text-area
            :model-value="headersText" class="trc-fill-ta"
            :class="{ 'is-invalid': !!headersErr }"
            tone="dark"
            :project-id="projectId || ''" :api-id="apiId ?? null"
            scene="outbound_request"
            :invalid="!!headersVarError"
            placeholder='{"Content-Type": "application/json"}'
            :aria-label="t('try.headersAria')"
            @update:model-value="onHeadersTextInput"
          />
        </div>
      </div>

      <div v-show="activeTab === 'body'" id="trc-pane-body" class="trc-pane" role="tabpanel" aria-labelledby="trc-tab-body">
        <!-- 与「数据银行 → 新建 → 接口请求」一致的 Body 四分类 -->
        <div class="trc-fmt-row">
          <div class="trc-fmt-group" role="radiogroup" :aria-label="t('try.bodyFormatAria')" @keydown="onFmtKeydown">
            <button
              v-for="f in BODY_FORMATS" :key="f.value" type="button" class="trc-fmt-btn"
              :class="{ 'is-on': bodyFormat === f.value }"
              role="radio" :aria-checked="bodyFormat === f.value ? 'true' : 'false'"
              :tabindex="bodyFormat === f.value ? 0 : -1"
              @click="onFormatChange(f.value)"
            >
              {{ f.label }}
            </button>
          </div>
          <select
            v-if="bodyFormat === 'raw'" v-model="bodyRawType"
            class="trc-native-sel" :aria-label="t('try.rawSubtypeAria')" @change="applyBodyToCtx"
          >
            <option v-for="r in RAW_TYPES" :key="r.value" :value="r.value">{{ r.label }}</option>
          </select>

        </div>

        <!-- 定高容器：四种格式切换时卡片高度保持一致（此前 raw 217px、
             form-data 127px、urlencoded 105px，切页签会跳）。 -->
        <div class="trc-pane-fill">
          <div class="trc-body-editor">
            <p v-if="bodyFormat === 'none'" class="trc-pane-note trc-pane-note--flat">
              {{ t('try.bodyNoneHint') }}
            </p>
            <var-text-area
              v-else-if="bodyFormat === 'raw'"
              :model-value="local.body || ''" class="trc-body-raw"
              :rows="6"
              tone="dark"
              :project-id="projectId || ''" :api-id="apiId ?? null"
              scene="outbound_request"
              :invalid="!!bodyVarError"
              :placeholder="t('try.rawBodyPlaceholder')"
              :aria-label="t('try.rawBodyAria')"
              @update:model-value="onRawBodyInput"
            />
            <body-kv-rows
              v-else-if="bodyFormat === 'urlencoded'"
              :model-value="urlencRows" mode="urlencoded" :project-id="projectId ?? ''"
              vars-enabled :api-id="apiId ?? null" :var-errors="varErrors"
              scene="outbound_request"
              @update:model-value="onBodyRows"
            />
            <body-kv-rows
              v-else
              :model-value="formDataRows" mode="form_data" :project-id="projectId ?? ''"
              vars-enabled :api-id="apiId ?? null" :var-errors="varErrors"
              scene="outbound_request"
              @update:model-value="onBodyRows"
            />
          </div>
        </div>
      </div>
      </div>
      <!-- 唯一错误回显位：字段只标红框、页签标 !，原因统一在这里说一次。
           放在页签容器之后（不在 tabpanel 内），切页签不会丢；两路错误共用
           同一个元素，避免「Headers JSON 错误 + 变量阻断」上下各弹一条。 -->
      <inline-error-hint
        v-if="errorBanner"
        class="trc-error-banner"
        :title="errorBanner.title"
        :detail="errorBanner.detail"
        :location="errorBanner.location"
      />
    </template>
  </code-template-card>

  <!-- 放大编辑：复用增强版 CodeExpandDialog（保留 `${...}` 联想、格式化与换行记忆）。 -->
  <code-expand-dialog
    v-model="expandOpen"
    v-model:text="expandText"
    :title="t('try.expandTitle', { name: expandTitle })"
    :format="expandField === 'path' ? 'text' : 'json'"
    vars-enabled
    :project-id="projectId || ''"
    :api-id="apiId ?? null"
    scene="outbound_request"
    storage-key="simmock:try-card-expand-wrap"
    @update:model-value="onExpandToggle"
  />
</template>

<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'
import { ElMessage } from 'element-plus'
import { useI18n } from 'vue-i18n'
import { Brush, Check, Close, DocumentCopy, FullScreen, VideoPlay } from '@/components/icons'

import type { RequestCtx } from '@/api/template'
import type { MatchType } from '@/api/apis'
import CodeTemplateCard from './CodeTemplateCard.vue'
import HttpTabs from '@/components/common/HttpTabs.vue'
import BodyKvRows from './BodyKvRows.vue'
import VarInput from './VarInput.vue'
import VarTextArea from './VarTextArea.vue'
import CodeExpandDialog from '../common/CodeExpandDialog.vue'
import InlineErrorHint from '../common/InlineErrorHint.vue'
import { copyToClipboard } from '@/utils/clipboard'
import { prettyJsonLossless } from '@/utils/jsonPretty'
import {
  BODY_FORMATS, RAW_TYPES, contentTypeOfFormat, countHeaderKeys, headerRowsFromText,
  headersTextFromRows, queryDictFromRows, queryPairsFromUrl, queryRowsFromCtx,
  rowToWire, serializeUrlencoded, setContentTypeHeader,
  type BodyFormat, type BodyFormRow, type RawType,
} from '@/utils/httpBodyFormat'
import {
  parseHeadersText, pathForParamExtraction, pathParamsEcho, serializeHeaders,
  type HeadersParseError,
} from '@/utils/tryRequestCard'
import { applyCtx, ctxSnapshot, normalizeCtx } from '@/utils/requestCtxSync'

const METHODS = ['GET', 'POST', 'PUT', 'DELETE', 'PATCH', 'HEAD', 'OPTIONS']

const { t } = useI18n()

const props = defineProps<{
  modelValue: RequestCtx
  /** 所属 API 的路由模板（如 /orders/{id}）—— path_params 回显的推导依据 */
  apiPath?: string
  /** 所属 API 的匹配方式。只有 template 才在前端推导 path_params */
  apiMatchType?: MatchType
  mockBaseUrl?: string
  projectId?: string
  /** 所属接口 id：变量名册 / 接口级预览要读接口作用域；缺省只读项目级 */
  apiId?: string | null
  /**
   * 字段级变量错误（TryRunner 的 resolveCtx 产出）：key 与发送时的
   * flattenItems 同口径（path / headers.<k> / query.<k> / body /
   * body_rows.<i>.value）。只做展示，不参与发送。
   */
  varErrors?: Record<string, string>
  /**
   * 上次发送/预判被变量解析拦下时的聚合提示（TryRunner 产出）。
   * 与 Headers JSON 语法错误共用卡片底部同一个错误回显位，避免两处各弹一条。
   */
  blockedTitle?: string
  blockedDetail?: string
  sending?: boolean
  /**
   * 宿主展开历史试运行时要钉住的卡片高度（px）。
   * 组件根是 `<code-template-card>` + 放大编辑弹窗的 fragment，外部 `:style`
   * 无法自动透传（Vue 会告警 "Extraneous non-props attributes"），所以由 prop
   * 落到真正的根节点上；`null` = 不钉。
   */
  pinMinHeight?: number | null
}>()
const emit = defineEmits<{
  (e: 'update:modelValue', v: RequestCtx): void
  (e: 'send'): void
}>()

/* 根节点引用：宿主（TryRunner）展开历史前用它量当前高度。
 * 不能直接读组件实例的 $el —— 本组件有两个根（卡片 + 放大弹窗），$el 拿到的是
 * fragment 锚点而不是 DOM 元素，调用 getBoundingClientRect 会直接抛。 */
const cardEl = ref<InstanceType<typeof CodeTemplateCard> | null>(null)
defineExpose({ rootEl: () => (cardEl.value?.$el as HTMLElement | undefined) ?? null })

/**
 * 本地草稿 + 与父组件双向同步的护栏。
 *
 * 父级会整对象替换 ctx（打开抽屉的 cloneCtx、智能预填、补缺/覆盖重填、粘贴导入、
 * 历史回填）。不比对就把新值灌回来，会和自己的 emit 互触发成环 —— requestCtxSync
 * 里那段「请求体丢失」的事故就是这么来的。这里用快照判等：自己刚发出去的内容
 * （lastEmitted）原样回灌时直接忽略。
 */
const local = reactive<RequestCtx>(normalizeCtx(props.modelValue))
let lastEmitted = ctxSnapshot(local)

/** 查询参数行。真相是 ctx.query 字典，这里只是它的编辑形态（有序 + 可停用）。 */
const queryRows = ref<BodyFormRow[]>(queryRowsFromCtx(props.modelValue))
/** Headers 页签的 JSON 文本。与 BankOpDialog 的 httpHeadersText 同一种存法。 */
const headersText = ref(serializeHeaders(props.modelValue.headers))
/** Headers 编辑视图：默认表格，可一键切换 JSON（双向同步）。 */
const headersMode = ref<'table' | 'json'>('table')
const headerRows = ref<BodyFormRow[]>(headerRowsFromText(headersText.value) ?? [])
/** null = 合法；结构化的 title/detail/location 供字段下方的错误条分层展示 */
const headersErr = ref<HeadersParseError | null>(null)

const activeTab = ref<'params' | 'headers' | 'body'>('params')

/*
 * Body 格式分类 ----------------
 * 与「数据银行 → 新建 → 接口请求」的 Body 四分类一致：none / form-data /
 * x-www-form-urlencoded / raw(+子类型)。此前这里只有一个裸 textarea，
 * 想发表单只能自己拼字符串、还得手写 Content-Type。
 */
const bodyFormat = ref<BodyFormat>('raw')
const bodyRawType = ref<RawType>('json')
const urlencRows = ref<BodyFormRow[]>([])
const formDataRows = ref<BodyFormRow[]>([])

// 初次挂载就要按 ctx 里的格式还原（放在 ref 声明之后：seedBody 会读这些 ref，
// 提前调用会踩 const 的 TDZ —— 实测整组件 setup 抛 ReferenceError、抽屉打不开）。
seedBody(props.modelValue)

watch(
  () => props.modelValue,
  (v) => {
    if (ctxSnapshot(v) === lastEmitted) return
    seedFrom(v)
  },
  { deep: true },
)

function seedFrom(v: RequestCtx) {
  applyCtx(local, v)
  queryRows.value = queryRowsFromCtx(v)
  headersText.value = serializeHeaders(v.headers)
  headerRows.value = headerRowsFromText(headersText.value) ?? []
  headersErr.value = null
  seedBody(v)
}

/** 把 `a=1&b=2` 拆回有序行（老数据 / 外部回填只有 body 字符串时用）。 */
function urlencRowsFromText(text: string): BodyFormRow[] {
  if (!text) return []
  return text.split('&').filter(Boolean).map((pair) => {
    const at = pair.indexOf('=')
    const rawK = at < 0 ? pair : pair.slice(0, at)
    const rawV = at < 0 ? '' : pair.slice(at + 1)
    let key = rawK
    let value = rawV
    try {
      key = decodeURIComponent(rawK)
      value = decodeURIComponent(rawV)
    } catch {
      // 非法百分号编码：保留原文，不猜
    }
    return { key, value, enabled: true } as BodyFormRow
  })
}

function seedBody(v: RequestCtx) {
  const fmt = (v.body_format ?? 'raw') as BodyFormat
  bodyFormat.value = fmt
  bodyRawType.value = (v.body_raw_type ?? 'json') as RawType
  const rows = (v.body_rows ?? []) as BodyFormRow[]
  const normalized = rows.map((r) => ({ ...r, enabled: r.enabled !== false }))
  if (fmt === 'form_data') {
    formDataRows.value = normalized
    urlencRows.value = []
  } else if (fmt === 'urlencoded') {
    urlencRows.value = normalized.length ? normalized : urlencRowsFromText(v.body ?? '')
    formDataRows.value = []
  } else {
    urlencRows.value = []
    formDataRows.value = []
  }
}

/** 把当前格式写回 ctx（body 字符串 + body_rows + body_format）。 */
function applyBodyToCtx() {
  const fmt = bodyFormat.value
  local.body_format = fmt
  local.body_raw_type = bodyRawType.value
  if (fmt === 'none') {
    local.body = ''
    local.body_rows = []
  } else if (fmt === 'raw') {
    // 正文由 textarea 的 v-model 维护，这里只清掉行数据
    local.body_rows = []
  } else if (fmt === 'urlencoded') {
    local.body = serializeUrlencoded(urlencRows.value)
    local.body_rows = urlencRows.value.map(rowToWire)
  } else {
    // form-data 的正文由浏览器用 FormData 生成（boundary 不可预知）
    local.body = ''
    local.body_rows = formDataRows.value.map(rowToWire)
  }
  syncContentType()
  commit()
}

/** 按格式同步 Content-Type（form-data 交给浏览器带 boundary，不写死）。 */
function syncContentType() {
  const ct = contentTypeOfFormat(bodyFormat.value, bodyRawType.value)
  // none / form_data 没有可写的 Content-Type（form_data 的 boundary 由浏览器生成）。
  // **此时不能动用户已有的 headers** —— 之前会把 Content-Type 删掉，于是切到 none
  // 时 Headers 计数 1→0、切回来 0→1，页签宽度跟着来回跳（用户反馈）。
  if (!ct) return
  const next = setContentTypeHeader(headersText.value, ct)
  if (!next.ok) return
  headersText.value = next.text
  headerRows.value = headerRowsFromText(next.text) ?? headerRows.value
  const parsed = parseHeadersText(next.text)
  if (parsed.ok) {
    local.headers = parsed.headers
    headersErr.value = null
  }
}

function onFormatChange(fmt: BodyFormat) {
  if (bodyFormat.value === fmt) return
  bodyFormat.value = fmt
  applyBodyToCtx()
}

function onBodyRows(next: BodyFormRow[]) {
  if (bodyFormat.value === 'urlencoded') urlencRows.value = next
  else formDataRows.value = next
  applyBodyToCtx()
}

function onFmtKeydown(e: KeyboardEvent) {
  const order = BODY_FORMATS.map((f) => f.value)
  const at = order.indexOf(bodyFormat.value)
  let next = at
  if (e.key === 'ArrowRight') next = (at + 1) % order.length
  else if (e.key === 'ArrowLeft') next = (at - 1 + order.length) % order.length
  else return
  e.preventDefault()
  onFormatChange(order[next])
}

/**
 * 上报草稿。除了发出去，还把推导出的 path_params 一并写进 ctx。
 *
 * 为什么必须写回：dry-run 的「逐条预判」（TryRunner 消费后端 match-test
 * conditions 的 actual）和模板 `${path_params.*}` 的实时预览消费的都是
 * ctx.path_params。删掉可编辑表格之后，
 * 这个字典再没有 UI 能校正它（smartFill 只会把占位符填成 '1'），于是同一功能流里
 * 会出现两个值：卡片回显 id=123，逐条预判却写「回显 1」。写回之后三者同源。
 *
 * 只在 template 路由写：exact/contains 后端明确不提参数，regex 后端提得到但前端
 * 推不出（Python 正则不敢搬到 JS），这两种情况保持原状，不用一个错的值覆盖。
 */
function commit() {
  if (echo.value.kind === 'ok') local.path_params = { ...echo.value.params }
  else if (echo.value.kind === 'miss') local.path_params = {}
  lastEmitted = ctxSnapshot(local)
  emit('update:modelValue', normalizeCtx(local))
}

/* ---------------- path_params 只读回显 ---------------- */
const echo = computed(() => pathParamsEcho(props.apiPath, props.apiMatchType, local.path))
const echoText = computed(() => {
  if (echo.value.kind === 'ok') {
    const items = Object.entries(echo.value.params).map(([k, v]) => `${k}=${v}`)
    return t('try.pathParamsEcho', { items: items.join(' · ') })
  }
  // ⚠️ 空路径的判断必须排在 miss 之前：路径被兜底成 '/' 时 echo 也是 miss，
  // 空路径 ≠ 匹配方式不提参数：模板路由本来是提参数的，说成"不提"会让人改接口类型。
  const curPath = (local.path || '').trim()
  if (props.apiMatchType === 'template' && props.apiPath && (curPath === '' || curPath === '/')) {
    return t('try.pathEmpty')
  }
  if (echo.value.kind === 'miss') return t('try.pathMiss')
  return t('try.noPathParamsMode')
})
const echoTip = computed(() => t('try.echoTip'))

/* ---------------- 页签与徽标 ---------------- */
/**
 * 该页签是否持有变量错误。
 *
 * 字段本身只标红框、不再写行内文案（同一条错误只由抽屉底部那条聚合提示
 * 说明一次），页签上的 `!` 就是「错在哪一格」的导航：否则错误落在未激活的
 * 页签里时，用户只看到发送没反应。key 口径与 TryRunner.flattenItems 一致。
 */
function hasVarError(prefix: string): boolean {
  return Object.keys(props.varErrors || {}).some((k) => k.startsWith(prefix))
}
const tabs = computed(() => [
  {
    key: 'params' as const,
    label: 'Params',
    count: queryRows.value.filter((r) => r.enabled && r.key !== '').length,
    err: hasVarError('query.'),
    errAria: t('try.varTabErrAria'),
  },
  {
    key: 'headers' as const,
    label: 'Headers',
    // 解析不出条数时不显示徽标：显示一个错的数比不显示更糟
    count: headersErr.value ? 0 : (countHeaderKeys(headersText.value) ?? 0),
    err: !!headersErr.value || hasVarError('headers.'),
    errAria: headersErr.value ? t('try.headersInvalidAria') : t('try.varTabErrAria'),
  },
  {
    key: 'body' as const,
    label: 'Body',
    count: 0,
    // `body`（raw）与 `body_rows.`（两种表单正文）同一族，前缀一起兜
    err: hasVarError('body'),
    errAria: t('try.varTabErrAria'),
  },
])
const tabsWithMeta = computed(() => tabs.value.map((tab) => ({
  ...tab,
  error: tab.err,
  errorAria: tab.errAria,
})))

/**
 * 同键重复的参数名。
 *
 * 后端 query 是 dict[str,str]（单值），表里两行同键只会发送最后一行的值。不提示
 * 就是「表里 N 行、实际发 1 行」的静默不一致；提示比静默折叠好，也不删用户输入。
 */
const dupKeys = computed(() => {
  const seen = new Set<string>()
  const dups = new Set<string>()
  for (const r of queryRows.value) {
    // 只数会发出去的行：停用行不进 ctx.query（queryDictFromRows 跳过它），
    // 两行同键但一行停用时字典里只有一个值，没有歧义 —— 把它算进去就是误报，
    // 而且「只发送最后一行的值」这句文案也会说错（最后一行可能正是停用那行）。
    if (!r.enabled || !r.key) continue
    if (seen.has(r.key)) dups.add(r.key)
    seen.add(r.key)
  }
  return [...dups]
})

/* ---------------- 查询参数行 ---------------- */
function onQueryRows(next: BodyFormRow[]) {
  queryRows.value = next
  local.query = queryDictFromRows(next)
  commit()
}

/**
 * 路径里手打了查询串 → 摘进 Params 表，并从路径中去掉。
 *
 为什么必须摘：ctx.query 字典才是后端消费的东西，而 buildSendUrl 会把字典里的项
 * 逐一 append 到 URL 上。两份都在，同一个参数就发出去两次。
 * 只在 @change（失焦/回车）做，不在 @input 做 —— 边打字边抢输入框会让人打不完。
 */
function onPathChange() {
  const raw = local.path || ''
  const routePath = pathForParamExtraction(raw)
  const pairs = queryPairsFromUrl(raw)
  local.path = routePath || '/'
  if (pairs.length) {
    // 只做 upsert：路径里出现的键更新进行、没出现的键**原样保留**。
    // ⚠️ 不能用 mergeQueryRows —— 那个函数的语义是「URL 即真相，丢弃不在新查询串
    // 里的启用行」（为 BankOpDialog 设计）。在试一试里 Params 表才是真相，用它会把
    // 用户已配好的参数整行删掉（实测：配了 foo=bar，路径框打 ?x=1 失焦后 foo 消失）。
    const rows = queryRows.value.slice()
    for (const p of pairs) {
      if (!p.key) continue
      const at = rows.findIndex((r) => r.key === p.key)
      if (at >= 0) rows[at] = { ...rows[at], value: p.value, enabled: true }
      else rows.push({ key: p.key, value: p.value, enabled: true })
    }
    queryRows.value = rows
    local.query = queryDictFromRows(rows)
  }
  commit()
}

/* ---------------- Headers JSON ---------------- */
/**
 * 字段级变量错误（来自 TryRunner.resolveCtx）。
 *
 * `varErrors` 的 key 是发送时的**不透明字段 id**：路径/正文各一条，headers
 * 与 query/body_rows 按字段拆开。headers 文本框是整段 JSON，无法把每条错误
 * 钉到字符位置，所以聚合成一条行内提示；BodyKvRows 则按行号/键名精确回填。
 */
const pathVarError = computed(() => props.varErrors?.['path'])
const headersVarError = computed(() => joinVarErrors('headers.'))
const bodyVarError = computed(() => props.varErrors?.['body'])

function joinVarErrors(prefix: string): string {
  const msgs = Object.entries(props.varErrors || {})
    .filter(([k]) => k.startsWith(prefix))
    .map(([, v]) => v)
  return [...new Set(msgs)].join(t('common.sep.semicolon'))
}

/**
 * 卡片底部唯一的错误回显位。
 *
 * 两路错误不再各占一块：当前输入的 Headers JSON 语法错误优先（它让发送按钮
 * 直接不可用），其次是上次发送/预判被变量解析拦下的原因。字段本身只保留红框
 * 与页签 ! —— 同一条信息只在这里完整说一次。
 */
const errorBanner = computed(() => {
  if (headersErr.value) {
    return {
      title: headersErr.value.title,
      detail: headersErr.value.detail,
      location: headersErr.value.location,
    }
  }
  if (props.blockedTitle) {
    return { title: props.blockedTitle, detail: props.blockedDetail || '', location: '' }
  }
  return null
})

/** 路径框：受控写回 + 上报；查询串摘取仍只在 focusout（onPathChange）做。 */
function onPathInput(v: string) {
  local.path = v
  commit()
}

/** Headers 文本：先更新本地 JSON 文本，再走既有解析/上报路径。 */
function onHeadersTextInput(v: string) {
  headersText.value = v
  const parsedRows = headerRowsFromText(v)
  if (parsedRows !== null) {
    headerRows.value = parsedRows
  }
  onHeadersInput()
}

function onHeaderRows(next: BodyFormRow[]) {
  headerRows.value = next
  const nextText = headersTextFromRows(next)
  headersText.value = nextText
  onHeadersInput()
}

function switchHeadersMode(mode: 'table' | 'json') {
  if (headersMode.value === mode) return
  if (mode === 'table') {
    const parsedRows = headerRowsFromText(headersText.value)
    if (parsedRows === null) {
      ElMessage.warning(t('bodyKvRows.headersJsonInvalidSwitch'))
      return
    }
    headerRows.value = parsedRows
  } else {
    headersText.value = headersTextFromRows(headerRows.value)
  }
  headersMode.value = mode
}

/** raw 正文：受控写回 + 上报（VarTextArea 不直接 v-model local.body）。 */
function onRawBodyInput(v: string) {
  local.body = v
  commit()
}

function onHeadersInput() {
  const res = parseHeadersText(headersText.value)
  if (res.ok) {
    headersErr.value = null
    local.headers = res.headers
  } else {
    // 保留上一次的合法值：用户的半截 JSON 是**文本**，不能静默吞成空
    headersErr.value = res
  }
  commit()
}

/* ---------------- 卡片操作：格式化 / 复制 / 放大 ---------------- */
const currentText = computed(() => {
  if (activeTab.value === 'headers') return headersText.value
  if (activeTab.value === 'body') return local.body || ''
  return ''
})
const canFormat = computed(() => {
  const s = currentText.value.trim()
  if (!s) return false
  try { JSON.parse(s); return true } catch { return false }
})
const sendTip = computed(() => {
  if (headersErr.value) return t('try.headersStillInvalid', { detail: headersErr.value.error })
  if (!props.mockBaseUrl) return t('try.noMockBase')
  return t('try.sendTip')
})
const fmtTip = computed(() => {
  if (activeTab.value === 'params') return t('try.paramsNoFormat')
  if (!currentText.value.trim()) return t('try.tabEmpty')
  return canFormat.value ? t('try.fmtTipOk') : t('try.fmtTipBad')
})

function onFormat() {
  if (!canFormat.value) return
  // ⚠️ 不能先 parse 再 stringify：那一趟会按 IEEE 754 重排数字，
  // 20 位以上的整数（雪花 ID、订单号）被抹成科学计数法。与 BankOpDialog /
  // ExampleEditor 同一口径，走纯文本扫描的保精度实现。
  const pretty = prettyJsonLossless(currentText.value)
  if (activeTab.value === 'headers') {
    headersText.value = pretty
    onHeadersInput()
  } else if (activeTab.value === 'body') {
    local.body = pretty
    commit()
  }
}

async function onCopyTab() {
  const text = activeTab.value === 'params'
    ? queryRows.value.filter((r) => r.enabled && r.key !== '')
        .map((r) => `${r.key}=${r.value}`).join('&')
    : currentText.value
  try {
    await copyToClipboard(text)
    ElMessage.success(t('try.copiedTab'))
  } catch {
    ElMessage.error(t('common.copy.failed'))
  }
}

async function copyPath() {
  try {
    await copyToClipboard(local.path || '')
    ElMessage.success(t('try.copiedPath'))
  } catch {
    ElMessage.error(t('common.copy.failed'))
  }
}

/* ---------------- 放大编辑 ---------------- */
const expandField = ref<'path' | 'params' | 'headers' | 'body' | ''>('')
const expandOpen = computed({
  get: () => expandField.value !== '',
  set: (v) => { if (!v) expandField.value = '' },
})
const expandTitle = computed(() => {
  if (expandField.value === 'path') return t('try.expandPath')
  if (!expandField.value) return ''
  return expandField.value.charAt(0).toUpperCase() + expandField.value.slice(1)
})
const expandText = ref('')
watch(expandField, (f) => {
  if (!f) return
  expandText.value = f === 'path' ? (local.path || '')
    : f === 'body' ? (local.body || '')
    : f === 'headers' ? headersText.value
    : ''
})

function onExpandToggle(open: boolean) {
  if (!open) applyExpand()
}

function applyExpand() {
  const f = expandField.value
  if (f === 'path') {
    local.path = expandText.value
    onPathChange()
  } else if (f === 'body') {
    local.body = expandText.value
    commit()
  } else if (f === 'headers') {
    onHeadersTextInput(expandText.value)
  }
  expandField.value = ''
}
</script>

<style scoped>
/* 卡片外壳（#1e1e1e / #3e3e3e / 12px 圆角）由 CodeTemplateCard 提供，这里只写卡内
   自己的件。值与 BankOpDialog 的 .op-* 逐字相同，但那是它的 scoped 样式，跨组件
   不生效 —— 抄名字只会静默掉回浏览器默认样式。第三处再用时抽 theme.css。 */
.trc-fmt-btn {
  background: var(--code-bg-soft);
  border: 1px solid var(--code-border);
  color: var(--code-text-secondary);
  font: inherit;
  font-size: 12px;
  padding: 5px 12px;
  cursor: pointer;
  margin-left: -1px;
  white-space: nowrap;
}
.trc-fmt-btn:first-child { border-radius: 6px 0 0 6px; margin-left: 0; }
.trc-fmt-btn:last-child { border-radius: 0 6px 6px 0; }
.trc-fmt-btn:hover:not(:disabled) { color: var(--code-text); background: var(--code-bg-hover); }
.trc-fmt-btn.is-on {
  background: var(--code-bg-selected);
  border-color: var(--code-border-selected);
  color: var(--code-tok-key);
  /*
   * ⚠️ 不要加 font-weight：选中态改字重会让按钮变宽（实测
   * x-www-form-urlencoded 167px → 174px，整组跟着跳），用户反馈"选中高亮后宽度也会调"。
   * 选中只靠底色 + 字色 + 描边区分，几何尺寸保持不变。
   */
  position: relative;
  z-index: 1;
}

.trc-native-sel, .trc-native-input {
  background: var(--code-bg-soft);
  border: 1px solid var(--code-border);
  border-radius: 6px;
  color: var(--code-text);
  font: inherit;
  font-size: 12.5px;
  padding: 5px 8px;
  min-width: 0;
  box-sizing: border-box;
}
.trc-native-sel {
  cursor: pointer;
  appearance: none;
  -webkit-appearance: none;
  /* 原生 select 的箭头在深色下几乎看不见，自己画一个 */
  background-image: var(--code-chevron);
  background-repeat: no-repeat;
  background-position: right 8px center;
  padding-right: 24px;
}
.trc-native-input::placeholder { color: var(--code-placeholder); }   /* 占位符也要 4.5:1（实测 #7a7a7a 只有 3.53） */
.trc-native-sel:hover:not(:disabled), .trc-native-input:hover:not(:disabled) { border-color: var(--code-border-hover); }
.trc-native-sel:focus-visible, .trc-native-input:focus-visible {
  outline: none;
  border-color: var(--mp-color-primary, #2563eb);
}
/* 深色底上只变边框色不够看（1px 蓝边在 #262626 上很弱），补 2px 轮廓 */
.trc-native-sel:focus-visible, .trc-native-input:focus-visible,
.trc-icon-btn:focus-visible, .trc-tab:focus-visible {
  outline: 2px solid var(--code-text-secondary);
  outline-offset: 1px;
}

/* 第一行：方法 + 路径 + 发送。固定单行不折行，避免 hover 弹出 {x} 触发跳屏。 */
.trc-req-row { display: flex; align-items: center; gap: 8px; flex-wrap: nowrap; min-width: 0; }
.trc-req-row .trc-method { flex: 0 0 auto; width: 92px; height: 32px; }
.trc-path-field { position: relative; flex: 1 1 0; min-width: 0; }
.trc-run-wrap { flex: 0 0 auto; display: inline-flex; }
.trc-path-field > .trc-native-input { width: 100%; font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; padding-right: 64px; }
/* 路径框换成 VarInput 后要继承深色卡皮肤（EP 的 plain 输入框默认浅底），
   右侧给复制/放大按钮与 {x} 固定预留空间，避免 hover 改 padding-right 引起抖动。 */
.trc-path-field :deep(.el-input__wrapper) {
  height: 32px;
  padding-right: 11px !important;
  background: var(--code-bg-soft);
  box-shadow: 0 0 0 1px var(--code-border) inset;
}
.trc-path-field :deep(.el-input__wrapper:hover) { box-shadow: 0 0 0 1px var(--code-border-hover) inset; }
.trc-path-field :deep(.el-input__wrapper.is-focus) { box-shadow: 0 0 0 1px var(--mp-color-primary, #2563eb) inset; }
.trc-path-field :deep(.el-input__inner) {
  color: var(--code-text);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  padding-right: 96px;
}
.trc-path-field :deep(.var-input-plain-wrap.has-var-trigger:hover .el-input__wrapper),
.trc-path-field :deep(.var-input-plain-wrap.has-var-trigger:focus-within .el-input__wrapper) {
  padding-right: 11px !important;
}
.trc-hdr-toolbar {
  display: flex;
  align-items: center;
  justify-content: flex-start;
  margin-bottom: 2px;
}
.trc-path-field :deep(.el-input__inner::placeholder) { color: var(--code-placeholder); }
.trc-path-acts { position: absolute; right: 6px; top: 50%; transform: translateY(-50%); display: flex; gap: 2px; }

/* 主操作发送按钮：参照 MengDeck 采用实底主色，固定单行、与方法/路径等高 32px。 */
.trc-card :deep(.trc-run.el-button) {
  height: 32px;
  padding: 0 14px;
  border-radius: 6px;
  font-size: 12.5px;
  font-weight: 600;
  white-space: nowrap;
  flex: 0 0 auto;
  gap: 4px;
  color: #ffffff;
  background: var(--mp-color-primary);
  border: 1px solid var(--mp-color-primary);
}
.trc-card :deep(.trc-run.el-button:hover:not(.is-disabled)) {
  color: #ffffff;
  background: var(--mp-color-primary-hover);
  border-color: var(--mp-color-primary-hover);
}
.trc-card :deep(.trc-run.el-button:active:not(.is-disabled)) {
  color: #ffffff;
  background: var(--mp-color-primary-active);
  border-color: var(--mp-color-primary-active);
}
.trc-card :deep(.trc-run.el-button.is-disabled) {
  color: #ffffff;
  background: var(--mp-color-primary);
  border-color: var(--mp-color-primary);
  opacity: 0.48;
  cursor: not-allowed;
}
.trc-card :deep(.trc-run.el-button:focus-visible) { outline: 2px solid var(--code-text-secondary); outline-offset: 1px; }
:global(:root[data-theme="dark"]) .trc-card :deep(.trc-run.el-button),
:global(:root[data-theme="dark"]) .trc-card :deep(.trc-run.el-button:hover:not(.is-disabled)),
:global(:root[data-theme="dark"]) .trc-card :deep(.trc-run.el-button:active:not(.is-disabled)),
:global(:root[data-theme="dark"]) .trc-card :deep(.trc-run.el-button.is-disabled) {
  color: var(--mp-color-bg-page);
}

/* path_params 只读回显 */
.trc-echo { margin: 7px 0 0; font-size: 11.5px; line-height: 1.6; color: var(--code-text-secondary); }
.trc-echo.is-warn { color: var(--mp-color-warning); }
.trc-dup { font-size: 11.5px; color: var(--mp-color-danger); margin: 8px 0 0; line-height: 1.6; }
.trc-echo-tag {
  border: 1px solid var(--code-border); border-radius: 4px; padding: 0 5px; margin-left: 6px;
  font-size: 10.5px; color: var(--code-text-secondary);
}

/* 第二行：客户端 IP 等请求元信息 */
.trc-meta-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; margin-top: 8px; }
.trc-meta-label { font-size: 12px; color: var(--code-text-secondary); }
.trc-meta-row .trc-ip { width: 180px; }
.trc-meta-hint { font-size: 11.5px; color: var(--code-text-secondary); margin: 6px 0 0; line-height: 1.6; }

/* 图标按钮（深色卡上的辅助操作） */
.trc-icon-btn {
  border: 0; background: none; color: var(--code-text); cursor: pointer; padding: 5px;
  border-radius: 5px; display: grid; place-items: center; line-height: 0;
}
.trc-icon-btn:hover:not(:disabled) { background: var(--code-bg-hover); color: var(--code-text-hover); }
.trc-icon-btn:disabled { color: #6b6b6b; cursor: default; }
.trc-icon-btn:focus-visible { outline: 2px solid var(--code-text-secondary); outline-offset: 1px; }

/*
 * Body 四种格式**定高**，切页签不再改变卡片高度
 * （此前实测 raw 217px / form-data 127px / urlencoded 105px）。
 * 结构：定高容器 → 编辑器区（吃满剩余高度、内容多则内部滚）→ 说明行（固定）。
 * 说明行也固定，是因为四段文案长短不同，放任它撑高就又把高度差带回来了。
 * 容器不再写死 260px。抽屉把剩余高度给请求卡后，这里改为
 * flex:1 吃卡片剩余空间——页签切换仍然定高（高度由父级决定），
 * 但编辑器能随窗口变高。
 */
/*
 * 三个页签的统一骨架 ----
 * 定高容器 → 每个页签 = 填充区（吃掉剩余高度、内部滚）+ 说明行（固定）。
 * 第一版只给容器定高、没让内容铺满，Headers 的 textarea 只有 4 行、下面留一片黑，
 * Params / urlencoded 也一样（用户截图反馈"没有铺满、布局不合理"）。
 */
.trc-card {
  display: flex;
  flex-direction: column;
  min-height: 0;
  /* 供宿主（TryRunner）展开历史时用 inline min-height 钉住卡片高度：
     min-height 默认按 content-box 计算，会把 26px 的 padding/border 再叠上去。 */
  box-sizing: border-box;
}
.trc-card :deep(.code-card__top),
.trc-card :deep(.code-card__header) {
  flex: none;
}
.trc-card :deep(.code-card__editor) {
  flex: 1 1 auto;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.trc-panes {
  height: auto;
  flex: 1 1 auto;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
/* 唯一错误回显位：紧跟页签容器（字段红框 + 页签 ! 之后），压住编辑区不参与
   定高分配 —— 有错误时编辑区缩一点，错误永远完整可见。 */
.trc-error-banner {
  flex: none;
}
.trc-pane {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.trc-pane-fill {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: auto;
}
/* 表格类页签（Params / urlencoded / form-data）：给填充区一个"编辑器区域"外观，
   行少的时候也不是一块无边的黑洞，与代码框同一套配色。 */
.trc-pane-fill--boxed {
  border: 1px solid var(--code-border);
  border-radius: 8px;
  padding: 6px 8px;
  background: var(--code-bg-soft);
}
/* Headers 的文本框铺满填充区（关掉 resize：定高容器里拖动会溢出）。
   ⚠️ 高度链必须逐层给：VarTextArea 根 → .el-textarea → .el-textarea__inner。
   只写根上的 height:100% 时，中间那层 .el-textarea（EP 默认 display:inline-block、
   高 auto）会把 100% 截断成 rows=3 的 70px —— 实测填充区 461.8px、文本框只有
   70px，下方留一片深色空白（用户截图反馈「header 文本框没有铺满」）。 */
.trc-fill-ta {
  flex: 1;
  min-height: 0;
  height: 100%;
  display: flex;
  flex-direction: column;
  resize: none;
  box-sizing: border-box;
}
.trc-fill-ta :deep(.el-textarea) {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
/* VarTextArea 的根是 wrapper，真正吃高度的是内部 textarea；同时补深色卡皮肤 */
.trc-fill-ta :deep(.el-textarea__inner) {
  flex: 1;
  height: 100%;
  min-height: 0;
  resize: none;
  box-sizing: border-box;
  background: var(--code-bg-soft);
  color: var(--code-text);
  box-shadow: 0 0 0 1px var(--code-border) inset;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  /* 原来由根上的全局 .op-code-input 提供；那个类会把候选浮层裁掉（P1-1），
     皮肤下沉到内部 textarea。 */
  white-space: pre;
  overflow-wrap: normal;
  overflow-x: auto;
}
.trc-fill-ta :deep(.el-textarea__inner:hover) { box-shadow: 0 0 0 1px var(--code-border-hover) inset; }
.trc-fill-ta :deep(.el-textarea__inner:focus) { box-shadow: 0 0 0 1px var(--mp-color-primary, #2563eb) inset; }
.trc-fill-ta :deep(.el-textarea__inner::placeholder) { color: var(--code-placeholder); }
/* 非法 JSON：与变量错误的红框分开（两者可以同时存在）。外层规则供既有
   json-error-hint 守卫识别，真正可见的是内部 textarea 的 deep 规则。
   ⚠️ `!important` 与 VarTextArea 同理：theme.css 给 .el-textarea__inner
   的边框带了 !important，不加这句红框不显示。 */
.trc-fill-ta.is-invalid { border-color: var(--mp-color-danger); }
.trc-fill-ta.is-invalid :deep(.el-textarea__inner),
.trc-fill-ta.is-invalid :deep(.el-textarea__inner:focus) {
  box-shadow: 0 0 0 1px var(--mp-color-danger) inset !important;
}
.trc-body-editor {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: auto;
}
/* raw 文本域吃满编辑器区；**关掉 resize** —— 用户拖高会在定高容器里溢出，
   反而制造新的"高度不统一"。要放大编辑请用工具栏的放大按钮。 */
.trc-body-raw {
  flex: 1;
  min-width: 0;
  min-height: 0;
  height: 100%;
  resize: none;
  box-sizing: border-box;
  display: flex;
  flex-direction: column;
}
.trc-body-raw :deep(.el-textarea) { flex: 1; min-height: 0; display: flex; flex-direction: column; }
.trc-body-raw :deep(.el-textarea__inner) {
  flex: 1;
  min-height: 0;
  height: 100%;
  resize: none;
  box-sizing: border-box;
  background: var(--code-bg-soft);
  color: var(--code-text);
  box-shadow: 0 0 0 1px var(--code-border) inset;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  /* 同上：.op-code-input 已从根上移除（裁浮层），文本行为这里补回。 */
  white-space: pre;
  overflow-wrap: normal;
  overflow-x: auto;
}
.trc-body-raw :deep(.el-textarea__inner:hover) { box-shadow: 0 0 0 1px var(--code-border-hover) inset; }
.trc-body-raw :deep(.el-textarea__inner:focus) { box-shadow: 0 0 0 1px var(--mp-color-primary, #2563eb) inset; }
.trc-body-raw :deep(.el-textarea__inner::placeholder) { color: var(--code-placeholder); }
.trc-pane-note--flat { margin: 0; }

.trc-pane-note { font-size: 11.5px; color: var(--code-text-secondary); margin: 8px 0 0; line-height: 1.6; }
.trc-pane-note code { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }
/* 非法 JSON：文本框本身也进入错误态（与 el-alert 的软底红字互相呼应，
   不再只靠下方一行小字）。边框色走语义 token，深浅色自动切换。 */
.trc-fill-ta.is-invalid {
  border-color: var(--mp-color-danger);
}
.trc-expand { margin-top: 4px; }
</style>
