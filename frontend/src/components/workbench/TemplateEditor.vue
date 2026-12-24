<!--
  基于 monaco-editor 的模板编辑器。

  设计取舍：
  - 直接用 monaco-editor 包；不引 vue-monaco-editor 二次封装，
    主要为了精确控制 worker 注册与销毁。
  - 通过 v-model 与父组件交互：父组件给原始字符串，编辑器内部维护
    monaco model 自身的值；onDidChangeModelContent 时反向 emit。
  - 自定义 language=simmock-template：在 JSON 之上叠加 ``${...}``
    占位符与 ``$if/$set/$switch`` 等指令的语法着色。
  - 不引入 monaco 的官方 worker（vite 下会让产物 +3MB）；
    给 MonacoEnvironment.getWorker 返回一个空 shim，让所有语言服务
    回退到主线程。代价是 JSON 校验在主线程跑，对几 KB 模板可接受。
  - 透露 focus / getValue / setValue / insert 给父组件，便于
    "函数库 -> 插入光标处" 等操作。

  ⚠️ 本组件不绑 Ctrl+S：保存逻辑仍在父组件，编辑器的 keydown 会冒到
     window，ExampleEditor 已经装了全局监听，所以快捷键自然能用。
-->
<template>
  <div v-if="monacoOk" ref="hostRef" class="tpl-editor"></div>
  <textarea
    v-else
    ref="taRef"
    v-model="taText"
    class="tpl-fallback"
    :readonly="readonly"
    spellcheck="false"
    @input="emit('update:modelValue', taText)"
  ></textarea>
</template>

<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
// 只引核心 editor.api，避免把 80+ 内置语言全打进产物。
// monaco 的所有 language contrib 都挂在 `monaco-editor` 主入口，
// 而 `editor.api` 只是 monaco namespace 本身 + 必要的 worker 协议；
// 我们自定义的 simmock-template 语言通过 register 注入，不需要任何内置语言。
import type * as MonacoType from 'monaco-editor/esm/vs/editor/editor.api'

let monaco: typeof MonacoType

import { listFunctions, type FunctionMeta } from '@/api/template'
import { useCodeThemeStore } from '@/stores/codeTheme'
import {
  applyMonacoTheme,
  monacoThemeId,
  registerMockapiMonacoThemes,
} from '@/utils/monacoThemes'
// provider 注册与数据槽在**真模块作用域**的 util 里（tplCompletionProvider.ts）。
// 不能留在本文件的 <script setup>：那儿的顶层绑定是 per-instance 的，注册守卫
// 会退化成「每个实例各注册一个 provider」，放大抽屉开几次补全项就重复几份。
import {
  LANG_ID,
  registerTplCompletion,
  setCompletionProject,
  setCompletionCaptureVars,
  refreshCompletionVars,
} from '@/utils/tplCompletionProvider'
import { sharedTemplateModelPool } from '@/utils/monacoModelPool'

const props = defineProps<{
  modelValue: string
  language?: string
  readonly?: boolean
  /** 可选缓存键（如 p:<pid>:ex:<exId>）：传入时走 ITextModel LRU 池保活切换，不传走一次性匿名 model */
  modelKey?: string
  /** 项目 id：补全据此拉「当前项目」的全局变量名（空串 = 未选中项目，不拉） */
  projectId?: string
  /** 当前接口的接口级变量名（`vars.interface.` 的联想名单）。
   *  与 projectId 是**两个层级**：projectId 决定项目级 `vars.global.*` 的名单
   *  （读 bank_variables 表的项目级行），本 prop 决定接口级 `vars.interface.*` 的
   *  名单（来自当前接口前后置步骤的 capture_rules，且只收 `scope !== 'global'` 的
   *  那些）。父组件算好传进来。 */
  captureVars?: string[]
  /** 联想能力场景收口（未传时按 language 自动选 mock_body / mock_text）。 */
  scene?: import('@/utils/varSuggest').VarSuggestScene
}>()

function resolvedModelScene(): import('@/utils/varSuggest').VarSuggestScene {
  if (props.scene) return props.scene
  return !props.language || props.language === 'json' || props.language === LANG_ID
    ? 'mock_body'
    : 'mock_text'
}

function applySceneToModel(model: MonacoType.editor.ITextModel | null | undefined): void {
  if (!model) return
  ;(model as unknown as Record<string, unknown>).__simmockScene = resolvedModelScene()
}
const emit = defineEmits<{ (e: 'update:modelValue', v: string): void }>()

/** 代码区 light/dark 全局开关（项目 B）。Monaco 主题是全局单例，
 *  这里 watch 一次就能让全页所有编辑器（含 VarInput）一起切。 */
const codeThemeStore = useCodeThemeStore()
watch(
  () => codeThemeStore.theme,
  (next) => {
    // monaco 尚未动态 import 完成时跳过；onMounted 的 create 会带上当前主题
    if (monaco) applyMonacoTheme(monaco, next)
  },
)

const hostRef = ref<HTMLDivElement | null>(null)
let editor: MonacoType.editor.IStandaloneCodeEditor | null = null
let activeModelKey = ''
let activeModelPooled = false
// SimMock 变量药丸：${...} 整段 inline decoration id（按编辑器实例持有）
let varDecoIds: string[] = []
let varDecoTimer: ReturnType<typeof setTimeout> | null = null
const monacoOk = ref(true)
const taRef = ref<HTMLTextAreaElement | null>(null)
const taText = ref(props.modelValue || '')
// 用一个标记屏蔽"watch 反写引起的内容变更事件"，避免双向同步死循环
// 编程式设值时跳过 emit，避免回环
let isSettingProgrammatically = false

// ---------------------------------------------------------------------------
// 1) Monaco "无 worker" 兜底
//    给 MonacoEnvironment 一个空 worker shim，规避 vite 下额外打 worker
//    的复杂度；语言服务全部回退到主线程跑。
// ---------------------------------------------------------------------------
if (typeof window !== 'undefined' && !(window as any).MonacoEnvironment) {
  ;(window as any).MonacoEnvironment = {
    getWorker: () =>
      ({
        postMessage: () => {},
        terminate: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        onmessage: null,
        onerror: null,
      } as unknown as Worker),
  }
}

// ---------------------------------------------------------------------------
// 2) 自定义语言 simmock-template + 主题
//
//    monarch 用一个简单状态机：root -> string -> placeholder，
//    root 另兼容 XML/HTML 标签 + 文本区 ${...}（JSON 字符串外的变量）。
//    JSON 标点 / 数字 / 关键字基本沿用；额外把 ${ ... } 与
//    "$if" / "$set" / "$switch" 等指令 token 化（**没有 $repeat**，见下方注释）。
// ---------------------------------------------------------------------------
// LANG_ID 从 utils/tplCompletionProvider 引入： monarch 注册与 provider 注册
// 必须锚在同一个语言 id 上，各写一份就有「provider 注册到没人用的语言」的风险。
function registerLanguageAndTheme() {
// register 只做一次（重复注册会抛错），但 tokens provider 和 theme 每次都重设：
// Monaco 单例在 Vite HMR 时不会重建，旧的守卫会导致改了标色规则后不生效。
if (!monaco.languages.getLanguages().some((l) => l.id === LANG_ID)) {
  monaco.languages.register({ id: LANG_ID })
  monaco.languages.setLanguageConfiguration(LANG_ID, {
    brackets: [
      ['{', '}'],
      ['[', ']'],
    ],
    autoClosingPairs: [
      { open: '{', close: '}' },
      { open: '[', close: ']' },
      { open: '"', close: '"' },
    ],
  })
}
{
  monaco.languages.setMonarchTokensProvider(LANG_ID, {
    defaultToken: '',
    tokenPostfix: '.mpt',
    tokenizer: {
      root: [
        [/\/\/.*$/, 'comment'],
        // XML/HTML：注释 / 声明 / DOCTYPE 先吃掉，避免被 tag 规则拆开
        [/<!--/, 'comment', '@xmlComment'],
        [/<\?/, { token: 'comment', next: '@xmlDecl' }],
        [/<![A-Z]+[^>]*>/, 'comment'],
        [/<!\[CDATA\[/, 'comment', '@xmlCdata'],
        // XML 文本里的 ${...}：root 层直接进 placeholder，否则变量会被
        // root 的 number 规则拆开（uuid_v + 4 变绿即来源于此）
        [/\$\{/, { token: 'placeholder.bracket', next: '@placeholder' }],
        // XML/HTML 标签：<tag /</tag，连同 < 一起染 tag 色；> / /> 走 delimiter
        [/<\/?[A-Za-z_][\w\-\.:]*/, 'tag'],
        [/\/?>/, 'delimiter'],
        // 属性名：bare-name 后跟 =（JSON key 都是带引号的，不冲突）
        [/[A-Za-z_][\w\-\.:]*(?=\s*=)/, 'attribute.name'],
        [/=/, 'delimiter'],
        // 单引号属性值（JSON 不用单引号，可安全整段染红，与双引号 string 同色）
        [/'([^'\\]|\\.)*'/, 'attribute.value'],
        [/-?\d+(\.\d+)?([eE][-+]?\d+)?/, 'number'],
        [/\b(true|false|null)\b/, 'keyword'],
        // 把 "$if" / "$set" 等指令 key 单独标（放前面优先匹配）
        [
          // ⚠️ 不含 `$repeat`：**没有这个指令**（数组循环写作 ["${repeat(...)}", ...]）。
          // 把它着色成指令等于教用户一个引擎里不存在的名字。
          /"(\$if|\$then|\$else|\$set|\$switch|\$default|\$raw)"/,
          'type.identifier',
        ],
        // JSON 属性名 key 单独着色（蓝色），与字符串值（暗红）区分
        [/"([^"\\]|\\.)*"(?=\s*:)/, 'key'],
        [/"/, { token: 'string.quote', next: '@string' }],
        [/[{}\[\],:]/, 'delimiter'],
      ],
      string: [
        [/\\./, 'string.escape'],
        // 字符串里遇到 ${ → 切到 placeholder
        [/\$\{/, { token: 'placeholder.bracket', next: '@placeholder' }],
        [/"/, { token: 'string.quote', next: '@pop' }],
        [/[^"\\$]+/, 'string'],
        [/\$/, 'string'],
      ],
      placeholder: [
        [/\}/, { token: 'placeholder.bracket', next: '@pop' }],
        // 函数：标识符紧跟 (
        [/[a-zA-Z_][a-zA-Z0-9_]*(?=\()/, 'support.function'],
        [/[a-zA-Z_\u4e00-\u9fff\u3400-\u4dbf\uf900-\ufaff][a-zA-Z0-9_\u4e00-\u9fff\u3400-\u4dbf\uf900-\ufaff]*/, 'variable'],
        [/'([^'\\]|\\.)*'/, 'string'],
        [/"([^"\\]|\\.)*"/, 'string'],
        [/-?\d+(\.\d+)?/, 'number'],
        [/[+\-*/%=!<>|&?:.,()\[\]]/, 'operator'],
      ],
      xmlComment: [
        [/-->/, { token: 'comment', next: '@pop' }],
        [/[^-]+/, 'comment'],
        [/./, 'comment'],
      ],
      xmlDecl: [
        [/\?>/, { token: 'comment', next: '@pop' }],
        [/[^?]+/, 'comment'],
        [/./, 'comment'],
      ],
      xmlCdata: [
        [/\]\]>/, { token: 'comment', next: '@pop' }],
        [/[^\]]+/, 'comment'],
        [/./, 'comment'],
      ],
    },
  })

  // 浅/深两套主题统一在 utils/monacoThemes.ts 定义（含 simmock-light 的
  // GitHub Light 配色）。ID 必须唯一：VarInput 也调同一个注册函数，
  // 各写一份定义会互相覆盖（见该文件头注释）。
  registerMockapiMonacoThemes(monaco)
}
}
// registerLanguageAndTheme() called inside onMounted after monaco is loaded
// 补全 / hover 的 provider 与它们的数据槽已搬到 utils/tplCompletionProvider.ts
// （真模块作用域，见那里的文件头说明为什么不能留在 <script setup> 里）。
// 本文件只负责：语言与主题注册、编辑器生命周期、把项目上下文喂给 provider。

// ---------------------------------------------------------------------------
// 3) 生命周期
// ---------------------------------------------------------------------------
/**
 * SimMock 变量药丸：把每个 ${...} 整段标上浅橙圆角底。
 * - 括号配对扫描（支持嵌套 ${}，跳过引号内 }），未闭合的标红虚线底
 * - 只画背景 + 圆角，内部函数名/变量的 token 颜色保留
 * - 内容变化后 debounce 250ms 重刷，避免每键一次全量扫描
 */
function refreshVarDecorations() {
  if (!editor || !monaco) return
  const model = editor.getModel()
  if (!model) return
  const text = model.getValue()
  const decorations: MonacoType.editor.IModelDeltaDecoration[] = []
  let i = 0
  while (i < text.length) {
    const open = text.indexOf('${', i)
    if (open < 0) break
    let depth = 1
    let j = open + 2
    let inS = false
    let inD = false
    while (j < text.length && depth > 0) {
      const ch = text[j]
      if (inS) {
        if (ch === '\\') j++
        else if (ch === "'") inS = false
      } else if (inD) {
        if (ch === '\\') j++
        else if (ch === '"') inD = false
      } else if (ch === "'") inS = true
      else if (ch === '"') inD = true
      else if (ch === '$' && text[j + 1] === '{') {
        depth++
        j++
      } else if (ch === '}') depth--
      j++
    }
    if (depth === 0) {
      decorations.push({
        range: monaco.Range.fromPositions(
          model.getPositionAt(open),
          model.getPositionAt(j),
        ),
        options: { inlineClassName: 'mpt-var-pill' },
      })
      i = j
    } else {
      decorations.push({
        range: monaco.Range.fromPositions(
          model.getPositionAt(open),
          model.getPositionAt(text.length),
        ),
        options: { inlineClassName: 'mpt-var-pill mpt-var-unclosed' },
      })
      break
    }
  }
  varDecoIds = editor.deltaDecorations(varDecoIds, decorations)
}
function scheduleVarDecorations() {
  if (varDecoTimer) clearTimeout(varDecoTimer)
  varDecoTimer = setTimeout(refreshVarDecorations, 250)
}

function acquireModelForKey(
  key: string,
  value: string,
  language: string,
): { model: MonacoType.editor.ITextModel; viewState: MonacoType.editor.ICodeEditorViewState | null; reused: boolean; pooled: boolean } {
  if (key) {
    return sharedTemplateModelPool.acquire(
      key,
      value,
      language,
      (val, lang) => monaco.editor.createModel(val, lang),
    )
  }
  return {
    model: monaco.editor.createModel(value, language),
    viewState: null,
    reused: false,
    pooled: false,
  }
}

onMounted(async () => {
  if (!hostRef.value) return
  // 下面三条 console.warn 是**开发者诊断**（带 [TemplateEditor] 前缀，进不了界面），
  // 故意留在代码里不译：它们服务于排障，翻成英文反而不好在日志里 grep。
  try {
    monaco = await import('monaco-editor/esm/vs/editor/editor.api')
  } catch (e) {
    console.warn('[TemplateEditor] Monaco 加载失败，回退到纯文本编辑器', e)
    monacoOk.value = false
    return
  }
  // 折叠与补全两个可选 contribution 并发加载；各自独立 try/catch 降级，失败不阻断编辑器创建。
  const foldingReady = (async () => {
    try {
      await import('monaco-editor/esm/vs/editor/contrib/folding/browser/folding.js')
    } catch (e) {
      console.warn('[TemplateEditor] folding contribution 加载失败，折叠不可用', e)
    }
  })()
  // suggest contribution：**补全弹窗的渲染部件**。
  // editor.api 精简入口只带 format/folding 这类，不含 suggest 控制器。
  // 实证（/tmp vite + Playwright 三变体对照）：只引 editor.api 时
  //   getContribution('editor.contrib.suggestController') === false，
  //   registerCompletionItemProvider 注册的 provider 是**死代码**（provider 在，
  // 但调用它并渲染列表的部件不存在，弹窗不可能出现）；补引 suggestController
  // 后为 true，键入 'he' 后 .suggest-widget 实际弹出。
  // 动态引入（与 editor.api 同模块图），失败不阻断编辑器（降级为无补全）。
  const suggestReady = (async () => {
    try {
      await import('monaco-editor/esm/vs/editor/contrib/suggest/browser/suggestController.js')
    } catch (e) {
      console.warn('[TemplateEditor] suggest contribution 加载失败，补全不可用', e)
    }
  })()
  const hoverReady = (async () => {
    try {
      await import('monaco-editor/esm/vs/editor/contrib/hover/browser/hoverContribution.js')
    } catch (e) {
      console.warn('[TemplateEditor] hover contribution failed to load; hover disabled', e)
    }
  })()
  await Promise.all([foldingReady, suggestReady, hoverReady])
  try {
    registerLanguageAndTheme()
    // 补全 / hover provider：全局只注册一次（模块级守卫），多个编辑器实例
    // （卡内 + 放大抽屉）重复调用是安全的。函数清单经 deps 注入，模块因此
    // 不静态依赖 @/api/*，才能在 node 里被单测直接 import。
    registerTplCompletion(monaco, {
      loadFunctions: () =>
        listFunctions()
          .then((r) => r.data.functions)
          .catch(() => []),
    })
    // 设定补全要服务的项目，并预热全局变量名册：首次输入 ${vars.global. 时名单已在手
    setCompletionProject(props.projectId || '')
    // 接口级变量名（${vars.interface.} 的名单）：与项目级分开喂，两个层级
    setCompletionCaptureVars(props.captureVars || [])
    // ⚠️ 上面几次动态 import 期间组件可能已被卸载（切格式 / 切 example 时会
    // 快速 v-if 掉编辑器）：Vue 已把模板 ref 置空，此时再 create(null) 会抛
    // `Cannot read properties of null (reading 'parentNode')`（Monaco 的
    // registerEditorContainer 读 container.parentNode）。入口那次检查发生在
    // await 之前，兜不住这里。
    let initialAcquired: ReturnType<typeof acquireModelForKey> | null = null
    if (!hostRef.value) return
    editor = monaco.editor.create(hostRef.value, {
      model: (() => {
        const key = props.modelKey || ''
        initialAcquired = acquireModelForKey(key, props.modelValue || '', props.language || LANG_ID)
        activeModelKey = key
        activeModelPooled = initialAcquired.pooled
        applySceneToModel(initialAcquired.model)
        return initialAcquired.model
      })(),
      theme: monacoThemeId(codeThemeStore.theme),
      automaticLayout: true,
      // 浮层（hover 提示 / 补全列表）的渲染层。monaco 默认把「在本编辑器内装不下」的
      // 浮层挂进 .monaco-editor 下的 .overflowingContentWidgets 并用 position:absolute
      // （contentWidgets.js：setPosition(_fixedOverflowWidgets && allowEditorOverflow ?
      // 'fixed' : 'absolute')），而本组件外层 .tpl-editor 是 overflow:hidden（圆角裁切）
      // 浮层一越界就被裁掉。实测：光标贴编辑器底部触发补全时，浮层右边缘
      // 越出容器 23px、下边缘越出 4px，越界区域 elementFromPoint 命中的是外层卡片而非
      // 浮层，即那 23px 真的不可见。开这个选项后浮层改走 _layoutBoxInPage（页面坐标 +
      // 按窗口夹逼），不再受容器裁切。VarInput 单行框早先踩过同一个坑（见其 create 注释）。
      fixedOverflowWidgets: true,
      fontFamily:
        'ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace',
      fontSize: 12.5,
      minimap: { enabled: false },
      // 滚动条对齐全站 webkit 滚动条（theme.css 的 ::-webkit-scrollbar）：
      // 10px 热区居中 6px 滑块（左右各留 2px），颜色走 monacoThemes.ts 的
      // scrollbarSlider.*（与 --code-scroll-thumb / hover 同值）；圆角由
      // theme.css 的 .monaco-editor ... .slider 规则补上。
      scrollbar: {
        verticalScrollbarSize: 10,
        horizontalScrollbarSize: 10,
        verticalSliderSize: 6,
        horizontalSliderSize: 6,
        alwaysConsumeMouseWheel: false,
      },
      scrollBeyondLastLine: false,
      smoothScrolling: true,
      tabSize: 2,
      renderLineHighlight: 'gutter',
      readOnly: props.readonly === true,
      // 折叠（gutter 折叠箭头）：缩进策略 + 箭头常显 + 高亮折叠区
      folding: true,
      foldingStrategy: 'indentation',
      showFoldingControls: 'always',
      foldingHighlight: true,
      // 关掉与 worker 相关的智能感知；JSON schema 校验留给后端 /template/validate
      // M9-B：把字符串内补全打开，因为我们的 ${...} 一定在字符串中。
      // other / comments 仍然关；strings 打开让 quickSuggestions 在字符串里触发。
      quickSuggestions: { other: true, comments: false, strings: true },
      suggestOnTriggerCharacters: true,
      wordBasedSuggestions: 'off',
      suggest: { showWords: false, showStatusBar: true, showInlineDetails: true },
      parameterHints: { enabled: false },
      // M10：开启 hover，让 registerHoverProvider 的提示能显示出来
      hover: { enabled: true },
    })
    if (sizeObserver && hostRef.value) sizeObserver.observe(hostRef.value)

    editor.onDidChangeModelContent(() => {
      scheduleVarDecorations()
      if (isSettingProgrammatically) {
        isSettingProgrammatically = false
        return
      }
      emit('update:modelValue', editor?.getValue() ?? '')
    })
    // 换行开关透传时 monaco 可能尚未就绪（如放大抽屉刚打开）：先收进 pending，
    // 挂载后补下发，避免开关丢失
    if (pendingOptions) {
      editor.updateOptions(pendingOptions)
      pendingOptions = null
    }
    if (initialAcquired?.reused && initialAcquired.viewState) {
      editor.restoreViewState(initialAcquired.viewState)
    }
    refreshVarDecorations()
  } catch (e) {
    console.warn('[TemplateEditor] Monaco init failed, falling back to plain textarea', e)
    if (editor) {
      const curModel = editor.getModel()
      if (activeModelKey && activeModelPooled && curModel) {
        editor.setModel(null)
        sharedTemplateModelPool.release(activeModelKey, curModel, null)
      }
      editor.dispose()
      editor = null
    }
    activeModelKey = ''
    activeModelPooled = false
    monacoOk.value = false
  }
})

/**
 * 容器尺寸变化后让 Monaco 重新量一次。
 *
 * Monaco 只在 `create()` 时量容器；本项目里编辑器容器是 flex 撑开的
 * （`.code-card__editor` 占卡片一半），窗口变大/切页签后容器会变高，
 * 但 Monaco 不会自己重排 —— 表现就是编辑框底部留一大块空白。
 * 用 ResizeObserver 监听容器并调 `layout()`。
 */
let sizeObserver: ResizeObserver | null = null
if (typeof ResizeObserver !== 'undefined') {
  sizeObserver = new ResizeObserver(() => {
    editor?.layout()
  })
}

onBeforeUnmount(() => {
  if (varDecoTimer) clearTimeout(varDecoTimer)
  sizeObserver?.disconnect()
  sizeObserver = null
  if (editor) {
    const curModel = editor.getModel()
    if (curModel && monaco) {
      monaco.editor.setModelMarkers(curModel, 'simmock', [])
    }
    if (activeModelKey && activeModelPooled && curModel) {
      const vs = editor.saveViewState()
      editor.setModel(null)
      sharedTemplateModelPool.release(activeModelKey, curModel, vs)
    } else {
      editor.setModel(null)
      if (curModel && !curModel.isDisposed()) curModel.dispose()
    }
    activeModelKey = ''
    activeModelPooled = false
    editor.dispose()
    editor = null
  }
})

// 必须在 props.modelValue watcher 之前声明：切换示例时先 setModel() 换入新模型，
// 再到 modelValue watcher 时 getValue() 已对齐新值，不会误调 setValue() 破坏独立撤销栈。
watch(
  () => props.modelKey,
  (nextKey) => {
    const key = nextKey || ''
    if (!editor || !monaco) {
      activeModelKey = key
      activeModelPooled = false
      return
    }
    if (key === activeModelKey && editor.getModel()) return
    const prevModel = editor.getModel()
    const prevVs = prevModel ? editor.saveViewState() : null
    if (prevModel) {
      monaco.editor.setModelMarkers(prevModel, 'simmock', [])
    }
    const prevKey = activeModelKey
    const prevPooled = activeModelPooled

    const acquired = acquireModelForKey(key, props.modelValue || '', props.language || LANG_ID)
    activeModelKey = key
    activeModelPooled = acquired.pooled

    // 旧装饰属于旧 model，切换前清空 id 列表；setModel 不触发 onDidChangeModelContent，
    // 显式归零标志确保切换后的首次击键正常 emit。
    varDecoIds = []
    isSettingProgrammatically = false
    monaco.editor.setModelMarkers(acquired.model, 'simmock', [])
    applySceneToModel(acquired.model)
    editor.setModel(acquired.model)
    if (acquired.reused && acquired.viewState) {
      editor.restoreViewState(acquired.viewState)
    } else {
      editor.setScrollTop(0)
      editor.setPosition({ lineNumber: 1, column: 1 })
    }
    refreshVarDecorations()

    if (prevModel) {
      if (prevKey && prevPooled) {
        sharedTemplateModelPool.release(prevKey, prevModel, prevVs)
      } else if (!prevModel.isDisposed()) {
        prevModel.dispose()
      }
    }
  },
)

watch(
  () => props.modelValue,
  (v) => {
    if (editor) {
      if (v !== editor.getValue()) {
        isSettingProgrammatically = true
        editor.setValue(v ?? '')
      }
    } else if (v !== taText.value) {
      taText.value = v ?? ''
    }
  },
)

watch(
  () => [props.language, props.scene],
  () => applySceneToModel(editor?.getModel()),
)

watch(
  () => props.readonly,
  (v) => editor?.updateOptions({ readOnly: v === true }),
)

// 项目切换：旧项目的变量名必须立刻失效，不能留着被联想出来。
// setCompletionProject 内部会做三件事：换 currentProjectId、把 provider 读的
// bankVars 槽清空、invalidateBankVars()（省略参数 = 全清，传 0 是静默 no-op）
// 再 force 重拉。少清槽就会出现「切换后到新请求 resolve 前仍联想旧项目变量名」。
watch(
  () => props.projectId,
  (pid) => setCompletionProject(pid || ''),
)

// 接口的前后置步骤变更 → 接口级变量名换一批。直接覆盖即可：名单本来就是
// 「当前接口」的全量快照，没有需要合并的旧状态。
watch(
  () => props.captureVars,
  (caps) => setCompletionCaptureVars(caps || []),
)

// ---------------------------------------------------------------------------
// 4) expose 给父组件
// ---------------------------------------------------------------------------
// 换行开关等编辑器选项透传：monaco 未就绪时先排队，挂载后补下发
let pendingOptions: Pick<MonacoType.editor.IEditorOptions, 'wordWrap'> | null = null
function updateOptions(opts: Pick<MonacoType.editor.IEditorOptions, 'wordWrap'>) {
  if (editor) editor.updateOptions({ wordWrap: opts.wordWrap })
  else pendingOptions = { ...(pendingOptions || {}), ...opts }
}
function focus() {
  if (editor) editor.focus()
  else taRef.value?.focus()
}
function getValue(): string {
  if (editor) return editor.getValue()
  return taText.value
}
function setValue(v: string) {
  const val = v ?? ''
  if (editor) {
    isSettingProgrammatically = true
    editor.setValue(val)
  } else {
    taText.value = val
  }
}
/**
 * 在光标处插入文本；有选区则替换。
 * "函数库 -> 插入" 调用此方法把代码片段写到光标位置。
 */
function insert(text: string) {
  if (editor) {
    const sel = editor.getSelection()
    const range =
      sel ?? editor.getModel()!.getFullModelRange().collapseToStart()
    editor.executeEdits('insert', [{ range, text, forceMoveMarkers: true }])
    editor.focus()
    return
  }
  const ta = taRef.value
  const s = ta?.selectionStart ?? taText.value.length
  const e = ta?.selectionEnd ?? taText.value.length
  taText.value = taText.value.slice(0, s) + text + taText.value.slice(e)
  emit('update:modelValue', taText.value)
  ta?.focus()
  const pos = s + text.length
  ta?.setSelectionRange(pos, pos)
}

/**
 * 当前选区信息：给 ExampleEditor 在用户点「AI 助手」时
 * 读取，随 context.selection 发给后端 C4。
 * 无选区（纯光标）返回 null；Monaco 与 textarea 双分支同形状：
 * { start, end, text } —— start/end 是 0 基字符偏移，text 是选中文本。
 */
function getSelectionInfo(): { start: number, end: number, text: string } | null {
  if (editor) {
    const sel = editor.getSelection()
    const model = editor.getModel()
    if (!sel || sel.isEmpty() || !model) return null
    return {
      start: model.getOffsetAt(sel.getStartPosition()),
      end: model.getOffsetAt(sel.getEndPosition()),
      text: model.getValueInRange(sel),
    }
  }
  const ta = taRef.value
  if (!ta) return null
  const s = ta.selectionStart
  const e = ta.selectionEnd
  if (s === e) return null
  return { start: s, end: e, text: taText.value.slice(s, e) }
}

/**
 * 给 monaco 模型挂"问题标记"。
 *
 * 入参用通用形状（line/column 1-based、severity 'error'|'warning'），
 * 内部映射到 monaco.MarkerSeverity；marker.source 固定为 simmock，
 * 这样如果以后接入其它语言服务也容易区分来源。
 *
 * 没有 line 的 issue 会落到第 1 行整行高亮，避免"看不见"。
 */
export interface EditorMarker {
  message: string
  severity: 'error' | 'warning' | 'info'
  line?: number | null
  column?: number | null
  endLine?: number | null
  endColumn?: number | null
  code?: string
}

function setMarkers(markers: EditorMarker[]) {
  if (!editor) return
  const model = editor.getModel()
  if (!model) return
  const sev = (s: EditorMarker['severity']) =>
    s === 'error'
      ? monaco.MarkerSeverity.Error
      : s === 'warning'
      ? monaco.MarkerSeverity.Warning
      : monaco.MarkerSeverity.Info
  const items: MonacoType.editor.IMarkerData[] = markers.map((m) => {
    const line = m.line && m.line > 0 ? m.line : 1
    const col = m.column && m.column > 0 ? m.column : 1
    const endLine =
      m.endLine && m.endLine > 0 ? m.endLine : line
    // 没给 endColumn 时尽量扩到行尾，让红线更显眼
    const endColumn =
      m.endColumn && m.endColumn > 0
        ? m.endColumn
        : model.getLineMaxColumn(endLine)
    return {
      severity: sev(m.severity),
      message: m.message,
      startLineNumber: line,
      startColumn: col,
      endLineNumber: endLine,
      endColumn,
      source: 'simmock',
      code: m.code,
    }
  })
  monaco.editor.setModelMarkers(model, 'simmock', items)
}

function clearMarkers() {
  if (!editor) return
  const model = editor.getModel()
  if (!model) return
  monaco.editor.setModelMarkers(model, 'simmock', [])
}

defineExpose({
  focus,
  getValue,
  setValue,
  insert,
  /* 当前选区（无选区 null），ExampleEditor 发送 AI 前读取 */
  getSelectionInfo,
  setMarkers,
  clearMarkers,
  updateOptions,
  /** 供父组件在「数据银行变量增删改」成功后调用，让补全立刻拿到新名单 */
  refreshBankVars: (force = true) => refreshCompletionVars(force),
})
</script>

<style scoped>
.tpl-editor {
  flex: 1;
  min-height: 320px;
  border: 1px solid var(--code-border);
  border-radius: 12px;
  overflow: hidden;
  background: var(--code-bg);
}
/* SimMock 变量药丸：${...} 浅橙底 + 圆角；未闭合标红虚线底 */
:deep(.mpt-var-pill) {
  background: rgba(249, 115, 22, 0.16);
  border-radius: 4px;
  box-decoration-break: clone;
  -webkit-box-decoration-break: clone;
}
:deep(.mpt-var-unclosed) {
  background: rgba(244, 63, 94, 0.13);
  border-bottom: 1px dashed #f43f5e;
}
.tpl-fallback {
  flex: 1;
  width: 100%;
  min-height: 320px;
  padding: 8px;
  border: 1px solid var(--code-border);
  border-radius: 12px;
  background: var(--code-bg);
  color: var(--code-text);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12.5px;
  resize: vertical;
  outline: none;
}
</style>
