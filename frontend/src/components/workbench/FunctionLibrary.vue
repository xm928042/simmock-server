<!--
  函数库抽屉：分类 tab + 函数卡片，点「插入」把示例片段抛回编辑器并自动收起抽屉。

  2026-06 调整：原先「运行表达式」放在 TryRunner（试一试抽屉）里，与
  「测试请求」按钮挤一起；语义割裂，用户分不清哪个按钮做什么。
  现在把「运行表达式」搬到本抽屉底部 —— 上面是函数列表，下面就近试运行，
  形成「查函数 → 复制示例 → 当场试一下」的闭环。
  同一次调整里，「插入」也改成插入即关抽屉：动作链「查函数 → 插入 → 接着
  改模板」不该被留在原地挡着的抽屉截断（「试运行」不关，结果还在输出区看）。
-->
<template>
  <el-drawer
    v-model="open"
    :title="t('workbench.fnLib.title')"
    direction="rtl"
    :size="drawerSize"
    @closed="emit('closed')"
  >
    <div class="fn-search">
      <el-input
        v-model="keyword"
        :placeholder="t('workbench.fnLib.searchPlaceholder')"
        clearable
      />
      <div class="fn-search-count">
        {{ t('workbench.fnLib.count', { shown: displayedFunctions.length, total: displayedTotal }) }}
      </div>
    </div>

    <div v-if="keyword.trim()" class="fn-search-scope-hint">
      {{ t('workbench.fnLib.searchAllHint') }}
    </div>

    <div class="fn-cats" role="tablist" :aria-label="t('workbench.fnLib.title')">
      <button
        v-for="cat in orderedCategories"
        :key="cat.key"
        type="button"
        role="tab"
        :aria-selected="activeCat === cat.key && !keyword.trim()"
        class="fn-cat-pill"
        :class="{ 'is-active': activeCat === cat.key && !keyword.trim() }"
        @click="activeCat = cat.key"
      >
        <span>{{ catLabel(cat) }}</span>
        <span class="fn-cat-count">{{ totalOf(cat.key) }}</span>
      </button>
    </div>

    <div v-loading="loading" class="fn-list">
      <div
        v-for="fn in displayedFunctions"
        :key="fn.name"
        class="fn-card"
      >
        <div class="fn-head">
          <span class="fn-name">{{ fnNameOf(fn) }}</span>
          <div v-if="isSnippet(fn)" class="fn-badge">
            {{ t('workbench.fnLib.snippet') }}
          </div>
          <div v-else class="fn-head-actions">
            <el-button size="small" plain :disabled="running" :icon="VideoPlay" @click="onTry(fn.example)">{{ t('workbench.fnLib.tryRun') }}</el-button>
            <el-button size="small" type="primary" plain :icon="Plus" @click="onInsert(fn.example)">{{ t('workbench.fnLib.insert') }}</el-button>
          </div>
        </div>
        <div class="fn-sig">{{ fnSignatureOf(fn) }}</div>
        <div class="fn-desc" v-html="renderInlineMarkdown(fnDescriptionOf(fn))" />
        <component
          :is="isSnippet(fn) ? 'pre' : 'code'"
          class="fn-eg"
          :class="{ 'fn-eg-multi': isSnippet(fn) }"
        >{{ fn.example }}</component>
      </div>
    </div>

    <template #footer>
      <section class="expr-runner">
        <div class="expr-title">{{ t('workbench.fnLib.runTitle') }}</div>
        <div class="expr-hint">
          <i18n-t keypath="workbench.fnLib.runHint" tag="span">
            <template #bare><code>random_int(1,100)</code></template>
            <template #query><code>request.query.x</code></template>
            <template #tpl><code>{{ '${...}' }}</code></template>
            <template #wrapped><code>{{ '"${random_int(1,100)}"' }}</code></template>
          </i18n-t>
        </div>
        <var-text-area
          :model-value="expr"
          :rows="2"
          :project-id="props.projectId"
          :api-id="props.apiId"
          :request-ctx="props.requestCtx"
          scene="mock_text"
          :placeholder="t('workbench.fnLib.runPlaceholder')"
          @update:model-value="onExprChange"
        />
        <div class="expr-actions">
          <el-button type="primary" plain :loading="running" @click="onRun" :icon="VideoPlay">{{ t('workbench.fnLib.run') }}</el-button>
        </div>
        <template v-if="result">
          <el-divider class="expr-divider" />
          <div v-if="result.ok" class="expr-ok">
            <span class="expr-type">{{ t('workbench.fnLib.typeLabel') }}<el-tag size="small">{{ result.type }}</el-tag></span>
            <body-preview-box :text="formatResult(result.value)" format="auto" max-height="180px" />
          </div>
          <el-alert v-else type="error" show-icon :closable="false">
            <!--
              英文界面读 message_en（目录键 → message_en → 中文），
              不能直接渲染 message。
            -->
            <template #title>{{ result.error?.code }}{{ t('common.sep.label') }}{{ templateErrorText(result.error) }}</template>
          </el-alert>
        </template>
      </section>
    </template>
  </el-drawer>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useDrawerSize } from '@/composables/useDrawerSize'

import {
  listFunctions,
  tryExpression,
  type FunctionMeta,
  type RequestCtx,
  type TryResult,
} from '@/api/template'
import BodyPreviewBox from '@/components/common/BodyPreviewBox.vue'
import VarTextArea from './VarTextArea.vue'
import { renderInlineMarkdown } from '@/utils/markdown'
import { fnDescriptionOf, fnNameOf, fnSignatureOf, localizedText } from '@/utils/fnText'
import { templateErrorText, userFacingErrorText } from '@/utils/errorText'
import { useAssistantOverlay } from '@/composables/useAssistantOverlay'
import { Plus, VideoPlay } from '@/components/icons'

const { t } = useI18n()

/** 分类 tab 的名字按当前语言取；后端没给 `label_en` 时回落中文。 */
function catLabel(cat: { label: string; label_en?: string }): string {
  return localizedText(cat.label, cat.label_en)
}

const props = defineProps<{
  visible: boolean
  /** 父组件 ExampleEditor 的模拟请求上下文：用作表达式里 ${request.*} 的取值来源 */
  requestCtx?: RequestCtx
  /**
   * 项目 id：试运行要读变量表的持久值才能回显 `${vars.global.X}`。
   * 不传 = 后端不读变量（`tryExpression` 的 `projectId` 缺省），
   * 凡引用全局变量的表达式一律报未定义 —— 与 之前那条"悬浮回显
   * 不了值"的老 bug 是同一个形状（brief 原文：本组件连 projectId 都没传）。
   */
  projectId?: string | null
  apiId?: string | null
}>()
useAssistantOverlay(() => props.visible, 'function-library')
const emit = defineEmits<{
  (e: 'update:visible', v: boolean): void
  (e: 'insert', snippet: string): void
  /**
   * 抽屉关闭动画已结束（透传 el-drawer 的 closed）。
   * 父组件监听它把焦点还给模板编辑器 —— 必须等 closed 而不是 visible 变 false：
   * 关闭瞬间 element-plus 的 focus-trap 才刚把焦点归还给触发按钮，
   * 那时抢焦点会被 trap 覆盖掉。
   */
  (e: 'closed'): void
}>()

const open = computed({
  get: () => props.visible,
  // 重新打开时清掉搜索词：上一次留下的 "zipcode" 会让这次打开的抽屉
  // 只剩一条，用户以为函数库坏了。
  set: (v) => {
    if (v && !props.visible) keyword.value = ''
    emit('update:visible', v)
  },
})

/**
 * 抽屉宽度：桌面 40%，窄屏（<900px）95%。
 * 从写死 size="40%" 改为 useDrawerSize —— 40% 在 390px 视口下
 * 只有 156px，而这是函数库（函数名 + 签名 + 说明 + 示例），156px 连函数名
 * 都显示不全。
 */
const drawerSize = useDrawerSize('40%', '95%')

const categories = ref<{ key: string; label: string; label_en?: string }[]>([])
const functions = ref<FunctionMeta[]>([])
const activeCat = ref('all')
const loading = ref(false)
const keyword = ref('')

const orderedCategories = computed(() => {
  const allTab = { key: 'all', label: t('workbench.fnLib.catAll') }
  const fakerCats = categories.value.filter((c) => c.key === 'faker')
  const others = categories.value.filter((c) => c.key !== 'faker')
  return [allTab, ...fakerCats, ...others]
})

onMounted(async () => {
  loading.value = true
  try {
    const { data } = await listFunctions()
    categories.value = data.categories
    functions.value = data.functions
  } finally {
    loading.value = false
  }
})

/**
 * 该条目是不是「JSON 片段」而不是表达式 —— 决定卡片给不给两个按钮。
 *
 * 控制指令（`$if` / `$set` / `${repeat(...)}` 等）是**JSON 结构级**的，
 * 不是表达式。给按钮会在两类场景下产出坏结果，两条各自独立成立：
 *
 * 1. 「插入」把片段塞进编辑器**光标处**，而光标可能落在任何语法不合法的
 *    位置（数组中间、字符串里），插进去就是一份坏 JSON，且**没有任何提示**。
 * 2. 「试运行」**不会报错，而是假成功**：它走 `unwrapTemplateExpr` →
 *    `POST /template/try` → `eval_expression`（**不是** `render_json`），而
 *    `{"$if": ...}` 是合法 Python dict 字面量，会直接求值通过并把未渲染的
 *    模板原样回显 —— 实测 8/8 `ok=true`。`$if` 那条甚至会显示 `$then` /
 *    `$else` 这种真实渲染结果里根本不存在的键，用户会以为自己看到了引擎的
 *    真实行为。所以「跑得出结果」在这里毫无证明力。
 *
 * 所以这类卡片两个按钮都不给，示例改用 `<pre>` 展示完整多行片段，
 * 右上角用一个灰标占位（否则卡片头右侧空一大块，像这一类坏了）。
 *
 * ⚠️ **判据只能写 `kind === 'snippet'`**，不能写 `kind !== 'expr'`：
 * 后端 407 条里只有 22 条带 `kind`；另外 **385 条根本没有这个键** ——
 * 346 条由 `faker_doc.py` 批量生成，39 条手写在 `manual.py` 里
 * （random / time / encode / http / id / utils，**不只是 faker 分类**）。
 * 按「不等于 expr」判会把它们全部误伤成片段 —— 等于给整个函数库去掉两个按钮，
 * 而**没有任何后端测试会红**（后端不渲染模板）。
 *
 * 守卫：`frontend/scripts/function-library-snippet.test.mts`（真渲染 + 真点击）。
 * 这段理由原先以散文形式在 `backend/app/template/manual.py` 里复述了四处，
 * 已随前端落地一并退休 —— 散文承载可执行契约，正是本系列「改 2 处漏第 3 处」
 * 那次返工的成因。
 */
function isSnippet(fn: FunctionMeta): boolean {
  return fn.kind === 'snippet'
}

/**
 * 当前分类下的函数，按搜索词过滤。
 *
 * 搜索是 faker 放开到全集之后的必需品：那个分类有 288 条，不搜的话翻到
 * `zipcode_in_state` 要滚过 250 多张卡片。匹配函数名与说明两处 —— 用户
 * 找 `state` 时可能只记得「州」，找 `iban` 时只记得「银行账号」。
 */
function functionsOf(cat: string) {
  const list = cat === 'all' ? functions.value : functions.value.filter((f) => f.category === cat)
  const kw = keyword.value.trim().toLowerCase()
  if (!kw) return list
  /* 两种语言的说明**都**参与匹配：英文界面里用户可能按中文关键词找
     （「身份证」），也可能按英文（"id card"）。只匹配当前语言会让另一半搜不到。 */
  return list.filter(
    (f) =>
      f.name.toLowerCase().includes(kw) ||
      (f.name_en ?? '').toLowerCase().includes(kw) ||
      f.description.toLowerCase().includes(kw) ||
      (f.description_en ?? '').toLowerCase().includes(kw) ||
      (f.signature_en ?? '').toLowerCase().includes(kw),
  )
}

const displayedFunctions = computed(() =>
  keyword.value.trim() ? functionsOf('all') : functionsOf(activeCat.value),
)

const displayedTotal = computed(() =>
  keyword.value.trim() ? functions.value.length : totalOf(activeCat.value),
)

/** 该分类的条目总数（搜索前），给「N / M 条」用 */
function totalOf(cat: string) {
  if (cat === 'all') return functions.value.length
  return functions.value.filter((f) => f.category === cat).length
}

function onExprChange(val: string) {
  resultSeq += 1
  expr.value = val
}

function onInsert(snippet: string) {
  // 插入即关抽屉：用户的动作链是「查函数 → 插入 → 接着改模板」。
  // 抽屉继续盖在编辑器前面就把这条链断了（还得再点一次关闭按钮）。
  // 只关「插入」；「试运行」留在原地，因为它的结果要看抽屉底部的输出区。
  emit('insert', snippet)
  open.value = false
}

// 表达式调试：抽屉底部独立区域 ---------------------------
const expr = ref('random_int(1, 100)')
const running = ref(false)
const result = ref<TryResult | null>(null)

/**
 * 后端 /template/try 接口要的是"裸表达式"（random_int(1, 100)），
 * 而函数库里展示的示例为了和"插入到模板"场景一致，全用 ${...} 包了
 * 一层模板字面量。如果原样把 ${...} 灌给后端，会被表达式解析器当成
 * 非法字符报 unexpected char '$' at 0。
 *
 * 这里做最小入口适配：运行前剥外层 ${...}（仅识别 "整段就是一个
 * ${...}" 的情况；用户故意把字面量当字符串混在里面的少见情况不动）。
 */
function unwrapTemplateExpr(raw: string): string {
  const s = (raw || '').trim()
  if (s.startsWith('${') && s.endsWith('}')) {
    // 简单平衡：去掉外层 ${ 和 }，内部允许嵌套花括号
    return s.slice(2, -1).trim()
  }
  return s
}

// 点击某个函数卡的「试运行」：把示例写到表达式框并立刻执行一次，
// 避免用户复制粘贴这一步
async function onTry(snippet: string) {
  // ⚠️ 必须**先推进序号再写 expr**：
  // 序号原本只在 `onRun()` 里 `++resultSeq`，而 `expr` 是 `v-model` 绑定的 ——
  // `mySeq === resultSeq` 仍成立 → 把上一轮的结果写进这一轮。
  // 实测：结果区显示 `RESULT-FOR[$random_int(1,100)]`，表达式框里却是
  // `USER_TYPED_EXPR` —— 序号守卫以为它最新，其实表达式已经换了。
  // 让"写表达式"和"发起请求"共用同一个递增入口，序号就与表达式同步推进。
  resultSeq += 1
  expr.value = snippet
  await onRun()
}

// 试运行序号：**迟到的旧响应不许覆盖新结果**。
// 连点「试运行」时，完成顺序不一定是点击顺序（晚发先至）。原来
// `result.value = data` 是无条件写入，用户最终看到的是**第一次点**的那个
// 表达式的结果 —— 而且不需要任何错误发生，正常 200 也能复现。
// ⚠️ 为什么不用 abort：`tryExpression` 的签名**没有 config 参数**
// （`api/template.ts`），这条路在 API 层就无法被中断，只能靠序号丢弃。
let resultSeq = 0

async function onRun() {
  running.value = true
  // 序号在这里也自增（用户可能直接点「运行」而不经过 onTry）。
  // 关键是：`onTry` / 手改 expr 的路径已经提前自增过，两个入口共用同一个计数器，
  // 所以"表达式变了"一定伴随"序号变了"。
  const mySeq = ++resultSeq
  try {
    const ctx: RequestCtx = props.requestCtx || {
      method: 'GET', path: '/', headers: {}, query: {},
      path_params: {}, body: '', client_ip: '',
    }
    const { data } = await tryExpression({
      expression: unwrapTemplateExpr(expr.value),
      request: ctx,
      // 与 ExampleEditor 的实时预览同一条取数链路：两个命名空间各读各的表
      // （见 backend template_tools._build_ctx_with_vars）。不带这两个值
      // 不是报错、是**静默**判未定义 —— 所以是接线守卫
      // （scripts/preview-vars-api-id-wiring.test.mts）钉的对象。
      projectId: props.projectId,
      apiId: props.apiId,
    })
    // **迟到的旧响应直接丢弃**：只有最新一轮才允许写结果
    if (mySeq === resultSeq) result.value = data
  } catch (e: any) {
    // ⚠️ **必须 catch**：原来只有 `finally`，
    // 429（限流）/ 网络失败时异常逃逸成 unhandled rejection，而
    // `result.value` 还留着上一次的旧值 —— 用户点「试运行」看到的是旧结果，
    // 以为新的表达式算出来了。清成错误态，让文案说清是哪一轮失败的。
    const status = e?.response?.status
    /* 走错误文案真源（utils/errorText.ts）：`message_key` → `message` → detail →
       传输层 → 兜底。原来这里自己直读响应体的 message 字段，英文界面会显示
       中文原文（守卫 error-text-usage 就是拦这个的）。 */
    const msg = userFacingErrorText(e)
    if (mySeq === resultSeq) {
      result.value = {
        ok: false,
        error: {
          code: status ? `http_${status}` : 'request_failed',
          /* `msg` 多半是后端 `message`（中文原文）；它的翻译由后端另发
             `message_key` 解决，这里只负责把外层句式本地化。 */
          message: status
            ? t('workbench.fnLib.runFailedHttp', { status, msg })
            : t('workbench.fnLib.runFailed', { msg }),
        },
      }
    }
  } finally {
    // 只有最新一轮负责解除运行态；迟到的那一轮不许把按钮提前解锁
    if (mySeq === resultSeq) running.value = false
  }
}

function formatResult(v: unknown): string {
  if (typeof v === 'string') return v
  try {
    return JSON.stringify(v, null, 2)
  } catch {
    return String(v)
  }
}
</script>

<style scoped>
/* 搜索框常驻在 tab 之上：切分类时不清空，换个分类接着找同一个词 */
.fn-search {
  display: flex;
  align-items: center;
  gap: 10px;
  margin-bottom: 10px;
}
.fn-search-count {
  flex: none;
  font-size: 12px;
  color: var(--el-text-color-secondary);
  white-space: nowrap;
}
.fn-search-scope-hint {
  margin-bottom: 6px;
  font-size: 11.5px;
  color: var(--mp-color-text-secondary);
}
.fn-cats {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-bottom: 12px;
}
.fn-cat-pill {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 26px;
  padding: 0 9px;
  border: 1px solid var(--mp-color-border);
  border-radius: 999px;
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-regular);
  font-size: 12px;
  line-height: 1;
  cursor: pointer;
}
.fn-cat-pill:hover {
  border-color: var(--mp-color-primary);
  color: var(--mp-color-primary);
}
.fn-cat-pill.is-active {
  border-color: var(--mp-color-primary);
  background: var(--mp-color-primary-soft);
  color: var(--mp-color-primary);
  font-weight: 600;
}
.fn-cat-count {
  font-size: 11px;
  color: var(--mp-color-text-secondary);
}
.fn-cat-pill.is-active .fn-cat-count {
  color: var(--mp-color-primary);
}
.fn-list { display: flex; flex-direction: column; gap: 10px; }
.fn-card {
  border: 1px solid var(--mp-color-border-light);
  border-radius: 4px;
  padding: 8px 10px;
  background: var(--mp-color-bg-card);
}
.fn-head {
  display: flex; justify-content: space-between; align-items: center;
  margin-bottom: 4px;
  gap: 8px;
}
.fn-head-actions { display: flex; gap: 6px; }
.fn-name { font-weight: 600; color: var(--mp-color-text-primary); }
.fn-sig {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12.5px; color: var(--mp-color-text-regular); margin-bottom: 2px;
}
.fn-desc { font-size: 12.5px; color: var(--mp-color-text-regular); margin-bottom: 4px; }
/* v-html 渲染出的行内标记：不铺样式的话 `<code>` 与正文同色，等于白渲染 */
.fn-desc :deep(code) {
  background: var(--mp-color-bg-soft);
  border-radius: 3px;
  padding: 0 3px;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
}
.fn-desc :deep(strong) { color: var(--mp-color-text-primary); font-weight: 600; }
.fn-eg {
  display: block;
  background: var(--mp-color-bg-soft);
  padding: 4px 6px;
  border-radius: 3px;
  font-size: 12px;
}
/* 片段类条目的「不给按钮」占位标记 */
.fn-badge {
  flex: none;
  font-size: 11.5px;
  color: var(--mp-color-text-secondary);
  border: 1px dashed var(--mp-color-border);
  border-radius: 3px;
  padding: 1px 6px;
  white-space: nowrap;
}
/* 多行 JSON 片段：现有 .fn-eg 是单行样式，直接塞多行 JSON 会挤成一坨 */
.fn-eg-multi {
  white-space: pre;
  overflow-x: auto;
  margin: 0;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
}

/* 抽屉底部表达式区：和上面列表留出明显间隔，视觉上独立成块 */
.expr-runner {
  /* footer 插槽已经自带上边线和内边距，这里只要轻量背景区分 */
  background: var(--mp-color-bg-soft);
  margin: -16px -20px;            /* 抵消 footer 默认 padding，让背景铺满 */
  padding: 12px 20px;
}
.expr-title {
  font-weight: 600;
  color: var(--mp-color-text-primary);
  margin-bottom: 4px;
}
.expr-hint {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  margin-bottom: 6px;
  line-height: 1.5;
}
.expr-hint code {
  background: var(--mp-color-primary-soft);
  color: var(--mp-color-primary);
  padding: 0 4px;
  border-radius: 3px;
  font-size: 11.5px;
}
.expr-actions {
  margin-top: 8px;
  display: flex;
  justify-content: flex-end;
}
.expr-divider { margin: 12px 0 10px; }
.expr-ok { display: flex; flex-direction: column; gap: 6px; }
.expr-type { font-size: 12.5px; color: var(--mp-color-text-regular); }
</style>
