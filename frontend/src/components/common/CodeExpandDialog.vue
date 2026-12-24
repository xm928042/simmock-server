<!--
  CodeExpandDialog：放大窗口的**统一实现**。
  为什么抽它：仓库里有三处放大窗口（BankOpDialog 的 SQL/Headers/Body/URL 放大编辑、
  ProjectVarsView 与 DataBankDrawer 的变量值放大查看），原本都是「一个 el-dialog +
  一个 textarea.op-code-input + 一个关闭按钮」。各写一份的后果不是重复代码，而是
  形态：图标条在**深色卡内部**
  的头部，不是卡外的白底一行。参照 `CodeTemplateCard` 的 `.code-card` /
  `.code-card__header` 同一套几何（#1e1e1e 底 / 1px #3e3e3e 边 / 12px 圆角 /
  头部 border-bottom），用户在两处看到的是同一个东西。
  能力：**只有两个** —— 格式化（走 utils/codeFormat.ts，与响应模板编辑器
  onFormatBody 同一份口径）与自动换行（textarea 的 wrap 属性切换，状态按 storageKey
  记忆）。
  ⚠️ 「全选」与「复制全文」按用户 二轮要求删除：textarea 本身就能
  Ctrl+A / Ctrl+C，多两个图标只是噪音。别再照早期的注释把它们加回来。
  ⚠️ 自动换行要同时改两个 CSS 属性，只设 `wrap="soft"` 或只改 white-space 都不够：
  ① `.op-code-input` 带 `white-space: pre`，**CSS 会覆盖 wrap 属性**；
  ② pre-wrap 默认只在空白处折行，无空格的超长"单词"（long_value_xxx、base64）
  还要 `overflow-wrap: break-word` 才断得开。详见下方 wrapStyle 的注释。
  ⚠️ 编辑与只读用同一套 UI。内容同步走 v-model:text（update:text）。BankOpDialog 那边
  是「与卡内 textarea 同一份 opForm」，所以它传的是 computed 的 getter/setter，
  双向同步仍成立；readonly 时 setter 自己会挡（见那边的兜底闸）。
-->
<template>
  <el-dialog
    :model-value="modelValue"
    :title="title"
    width="88%"
    append-to-body
    :close-on-click-modal="true"
    @update:model-value="$emit('update:modelValue', $event)"
    @open="onOpen"
    @closed="onClosed"
  >
    <!-- 深色卡：头部图标条 + 代码框，一个整体（照 CodeTemplateCard 的几何） -->
    <section class="cex-card">
      <header class="cex-head">
        <span class="cex-acts">
          <el-tooltip v-if="showFormat" :content="formatTip" placement="top">
            <span class="cex-wrap">
              <el-button size="small" link class="ee-code-action" data-testid="cex-format-btn"
                @click="onFormat">
                <el-icon><brush /></el-icon>
              </el-button>
            </span>
          </el-tooltip>
          <el-tooltip :content="t('common.codeExpand.wrapTip')" placement="top">
            <span class="cex-wrap">
              <el-button size="small" link class="ee-code-action" :class="{ 'is-wrap-on': wrapOn }"
                data-testid="cex-wrap-btn" :aria-pressed="wrapOn ? 'true' : 'false'" @click="toggleWrap">
                <SIcon name="wrap-text" class="wrap-glyph" />
              </el-button>
            </span>
          </el-tooltip>
        </span>
        <span class="cex-meta">{{ t('common.codeExpand.chars', { n: text.length }) }}</span>
      </header>
      <var-text-area
        v-if="varsEnabled && !readonly"
        :model-value="inner"
        class="cex-var-input"
        :rows="24"
        :project-id="projectId"
        :api-id="apiId ?? null"
        :interface-names="interfaceNames"
        :global-names="globalNames"
        :scene="scene"
        tone="dark"
        :style="wrapStyle"
        data-testid="cex-textarea"
        @update:model-value="inner = $event"
      />
      <textarea
        v-else
        v-model="inner"
        class="op-code-input cex-input"
        rows="24"
        spellcheck="false"
        :readonly="readonly"
        :wrap="wrapOn ? 'soft' : 'off'"
        :style="wrapStyle"
        data-testid="cex-textarea"
      />
    </section>
    <template #footer>
      <el-button size="small" @click="$emit('update:modelValue', false)" :icon="Close">{{ t('common.action.close') }}</el-button>
    </template>
  </el-dialog>
</template>

<script setup lang="ts">
import { computed, ref, type CSSProperties } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { Brush, Close, SIcon } from '@/components/icons'
import { formatCodeText, type CodeFormatKind } from '@/utils/codeFormat'
// 三条"腿"经 helpers 传给 codeFormat（它刻意零运行时依赖，见该模块文件头）。
//   · 保精度 JSON 美化 —— 不是 JSON.stringify(JSON.parse(x))！那条路会把 20 位以上
// 的整数换成科学计数法
//   · XML/HTML 美化 —— 与 BankOpDialog 卡内 ✎ 同一份
//   · SQL 美化 —— 同上；关键字判定器从 sqlTokens 动态加载（Monaco 拿不到就降级）
import { prettyJsonLossless } from '@/utils/jsonPretty'
import { formatXml } from '@/utils/highlight'
import { formatSql } from '@/utils/sqlFormat'
import { loadSqlKeywordSource } from '@/utils/sqlTokens'
import { useAssistantOverlay } from '@/composables/useAssistantOverlay'
import VarTextArea from '@/components/workbench/VarTextArea.vue'

const props = withDefaults(defineProps<{
  modelValue: boolean
  title: string
  /** 弹窗里的文本。编辑模式下由 v-model:text 双向同步回调用方。 */
  text: string
  /** 只读查看（变量值）还是可编辑（BankOpDialog 的操作字段） */
  readonly?: boolean
  /** 决定格式化按钮按哪种规则美化；'text' 时按钮不渲染（去了首尾空白没意义） */
  format?: CodeFormatKind
  /** 换行状态的记忆 key。不传则不记忆（每次打开都回到默认开）。 */
  storageKey?: string
  /**
   * 调用方强制关掉格式化按钮（即便 format 不是 text）。
   *
   * ⚠️ 目前三个调用方都没传它，所以实际生效的只有 showFormat 里 `format !== 'text'`
   *    那一条。留着是为了"某个场景就是不该让用户重排"时不用改组件 —— 但它不是摆设：
   *    showFormat 的逻辑里有它，删了要同步改那一行。
   */
  canFormat?: boolean
  /** 启用 `${...}` 联想（仅非只读态生效）。 */
  varsEnabled?: boolean
  projectId?: string | null
  apiId?: string | null
  interfaceNames?: string[]
  globalNames?: string[]
  scene?: import('@/utils/varSuggest').VarSuggestScene
}>(), {
  readonly: false,
  format: 'json',
  storageKey: '',
  canFormat: true,
  varsEnabled: false,
  projectId: null,
  apiId: null,
  interfaceNames: undefined,
  globalNames: undefined,
  scene: undefined,
})

const emit = defineEmits<{
  (e: 'update:modelValue', v: boolean): void
  (e: 'update:text', v: string): void
}>()

// 放大窗口是全站共用实现；打开时告知全局助手当前在看/改哪一层。
useAssistantOverlay(() => props.modelValue, 'code-expand')

/* 四处界面文案（换行提示 / 字符数 / 格式化按钮 / 关闭）+ 一条空内容提示。
 * ⚠️ 字符数是**唯一带数**的一条：英文按 `{n}` 走单复数档，`1 character` 与
 * `11 characters` 都要对 —— 这是用户截图里「11 字符」那一处。 */
const { t } = useI18n()

/**
 * v-model 的本地副本。
 *
 * ⚠️ readonly 时**照常往外抛**（emit update:text），这是有意的：readonly 弹窗里的
 * 「✎格式化」要能真的重排文本，不抛出去 textarea 就是死的。
 * 真正拦住"改回源数据"的是各调用方：ProjectVarsView / DataBankDrawer 把它绑在一个
 * 用完即弃的临时 ref 上（抛了也不写回任何持久状态）；BankOpDialog 的 setter 自己
 * `if (props.readonly) return` 挡一道。所以这里没有"注释说不抛、代码却抛"的分歧。
 */
const inner = computed({
  get: () => props.text,
  set: (v: string) => emit('update:text', v),
})

// ---- 自动换行（状态记忆，与 ExampleEditor 的 tpl-wrap 同思路）----
const wrapOn = ref(true)
/**
 * 换行开关实际改的**两个** CSS 属性：
 *
 * 1. `white-space: pre-wrap` —— 全局 `.op-code-input` 带 `white-space: pre`
 * （theme.css，被 page-style.test.mts 钉死那条），而 **CSS 的 white-space 会覆盖
 * textarea 的 wrap 属性**。只设 `wrap="soft"` 一点用都没有。
 * 2. `overflow-wrap: break-word` —— 光有 pre-wrap **还不够**：pre-wrap 默认只在
 * 空白处折行，而 `long_value_xxxxx…` / base64 / 无空格长 URL 是**一个没有空格的
 * 超长单词**，`.op-code-input` 又显式带着 `overflow-wrap: normal`，于是它折不动，
 * 照旧横向滚。break-word 才允许在这种单词内部断行。
 *
 * 关掉换行时回到 `pre` + `normal`：长行横向滚，正是「不自动换行」的语义。
 */
const wrapStyle = computed<CSSProperties>(() => ({
  whiteSpace: wrapOn.value ? 'pre-wrap' : 'pre',
  overflowWrap: wrapOn.value ? 'break-word' : 'normal',
}))

function readWrap() {
  if (!props.storageKey) return
  try { wrapOn.value = localStorage.getItem(props.storageKey) !== '0' } catch { /* 非浏览器环境 */ }
}
function toggleWrap() {
  wrapOn.value = !wrapOn.value
  if (props.storageKey) {
    try { localStorage.setItem(props.storageKey, wrapOn.value ? '1' : '0') } catch { /* 配额异常 */ }
  }
}
function onOpen() { readWrap() }
function onClosed() { readWrap() }

// ---- 格式化 ----
/**
 * 格式化按钮到底出不出来。
 *
 * `format === 'text'` 时**不渲染**：那一档只会去首尾空白，按钮点了常常"看起来什么都没
 * 发生"（用户以为坏了）。URL、备注走的就是 text 档 —— 它们要的是"看全"，不是"重排"。
 * SQL 才给 sql 规则（见 openExpandCell 的判定）。
 */
const showFormat = computed(() => props.canFormat && props.format !== 'text')

/**
 * 按钮描述统一就是「格式化」，**不点名 JSON/XML/HTML**。
 *
 * 同一个按钮在 BankOpDialog 要服务 SQL/Body/Headers/URL，在变量值那儿又要服务
 * JSON/XML/纯文本 —— 写成「格式化 JSON」在别的调用方是一句错话。规则由 format
 * prop 决定（见 onFormat），UI 不把它说出来：用户点的是「格式化」这个动作，
 * 不是某一种格式。
 */
const formatTip = computed(() => t('common.action.format'))
async function onFormat() {
  const src = props.text
  if (!src.trim()) {
    // 与 utils/codeFormat.ts 的 `codeFormat.empty` 同一条文案 —— 两边都是「点什么都没
    // 发生」的同一个原因，各写一句会让同一件事在界面上有两种说法。
    ElMessage.warning(t('codeFormat.empty'))
    return
  }
  // SQL 那条路要先拿关键字判定器（Monaco tokenizer，动态 import）—— 所以整个函数是
  // async。其它格式是同步纯变换，await 一个已 resolve 的值没有额外代价。
  const sqlKeyword = props.format === 'sql' ? await loadSqlKeywordSource(src) : null
  const r = formatCodeText(src, props.format, {
    prettyJson: prettyJsonLossless,
    formatXml,
    formatSql: (t, kw) => formatSql(t, kw ?? sqlKeyword ?? undefined),
  })
  emit('update:text', r.text)
  if (r.level === 'warning') ElMessage.warning(r.message)
  else ElMessage.success(r.message)
}
</script>

<style scoped>
/* 深色卡：几何逐条照 CodeTemplateCard 的 .code-card（同一套东西，不另造配色） */
.cex-card {
  background: var(--code-bg);
  border: 1px solid var(--code-border);
  border-radius: 12px;
  padding: 12px 14px;
  color: var(--code-text);
}
/* 头部：左图标右字符数，下边一条分隔线（照 .code-card__header） */
.cex-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
  border-bottom: 1px solid var(--code-border);
  padding-bottom: 10px;
  margin-bottom: 6px;
}
.cex-acts {
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
}
.cex-meta {
  font-size: 12px;
  /* 深色底上的次级文字：var(--mp-color-text-secondary) 是给白底选的，落在这儿偏亮 */
  color: var(--code-text-secondary);
  white-space: nowrap;
}
/* el-tooltip 包按钮时的 wrapper（EP 的既有写法） */
.cex-wrap {
  display: inline-flex;
}
.cex-var-input :deep(.el-textarea__inner) {
  width: 100%;
  box-sizing: border-box;
  border: 0;
  border-radius: 0;
  background: transparent;
  box-shadow: none !important;
  color: var(--code-text);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12.5px;
  line-height: 20px;
  padding: 6px 2px;
  resize: vertical;
  white-space: inherit;
  overflow-wrap: inherit;
}
/* 代码框在卡内：去掉自己的边框与底色，让卡的 #1e1e1e 透上来当底
   （响应模板卡的编辑器区就是没有内框的）。.op-code-input 的 #262626 与
   1px 边是给「独立一个框」用的，这里被 scoped 覆盖掉。 */
.cex-input {
  background: transparent;
  border: none;
  border-radius: 0;
  padding: 0;
  min-height: 60vh;
}
/* ⛶ 按钮的「换行开启」态：与 ExampleEditor 的 tpl-wrap-btn 同一个视觉约定 */
.ee-code-action.is-wrap-on {
  color: var(--el-color-primary);
}
.wrap-glyph {
  font-size: 14px;
  line-height: 1;
}

/*
 * 与「实时预览放大」浮层、响应模板「放大编辑」弹窗一致：
 * 原来这里是 80% 宽、`close-on-click-modal: false`（点旁边关不掉）、
 * 高度靠 textarea 的 rows=24 撑，窗口一大一小。
 */
:global(.el-dialog:has(.cex-card)) {
  height: 84vh;
  display: flex;
  flex-direction: column;
}
:global(.el-dialog:has(.cex-card) .el-dialog__body) {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.cex-card {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.cex-input {
  flex: 1;
  min-height: 0;
  resize: none;
}
</style>
