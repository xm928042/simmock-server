<!--
  常用模板片段下拉菜单。
  设计：
  一组手工挑选的"高频"模板段（分页、循环、分支、随机对象等），
  点中后通过 @insert 抛回父组件（ExampleEditor 调 editorRef.insert）
  把片段写到光标位置。
  标签/描述走语言目录（snippetMenu）；片段正文是**代码示例**，
  键名 / 指令 / 占位符不翻译，但示例载荷里的**人类可读文案**（错误提示、
  HTML 页文字）跟界面语言走 —— 英文界面插入 error 片段得到
  `"message": "缺少必填参数"` 会被当成 i18n 漏翻。
  需要换语言的片段写 `snippetEn`，其余两种语言共用 `snippet`。
  这里**不**走后端：片段是 UI 资产，纯前端常量；用户不需要登录
  也能浏览。
-->
<template>
  <!-- ⚠️ 顺序必须是「tooltip 包 dropdown」，不能反过来。
       el-dropdown 会把点击/键盘事件绑到**它的默认插槽子节点**上；把 el-tooltip 放在
       里面时，dropdown 绑的是 tooltip 组件而不是按钮，点击被吃掉 ——
       实测点「片段」毫无反应（下拉不弹、无报错）。 -->
  <el-tooltip :content="t('snippetMenu.tooltip')" placement="top">
    <el-dropdown trigger="click" popper-class="snip-menu-dark" @command="onPick">
      <el-button size="small" link class="ee-code-action" :aria-label="t('snippetMenu.insertSnippet')">
        <el-icon><document-add /></el-icon>
      </el-button>
      <template #dropdown>
        <el-dropdown-menu>
          <el-dropdown-item
            v-for="s in items"
            :key="s.key"
            :command="s.key"
          >
            <div class="snip-row">
              <span class="snip-name">{{ s.label }}</span>
              <span class="snip-desc">{{ s.description }}</span>
            </div>
          </el-dropdown-item>
        </el-dropdown-menu>
      </template>
    </el-dropdown>
  </el-tooltip>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { DocumentAdd } from '@/components/icons'
import { pickSnippetBody } from '@/utils/snippetBody'

interface Snippet {
  key: string
  labelKey: string
  descriptionKey: string
  snippet: string
  /** 英文界面插入的正文（可选）：示例载荷里的**人类可读文案**（错误提示、HTML
   *  页文字）跟界面语言走；纯结构片段（键名、指令、占位符）不需要这一项。
   *  缺省回落到 `snippet`。守卫：后端
   *  `test_frontend_snippet_menu_english_variants_render` 逐个真渲染。 */
  snippetEn?: string
}

/**
 * 片段集合。新增片段时把高频场景放前面；keep simple JSON，
 * 用户拿到后再按自己接口字段调整。
 *
 * ⚠️ snippet 正文里的中文是**示例载荷内容**（插进用户模板里的假数据），
 * 不是界面文案，不进 locale 目录（vue-i18n 的 `{}` 会被当插值）；但示例载荷
 * 里的文案跟界面语言走：需要英文的片段写 `snippetEn`，其余共用 `snippet`。
 * 用户实测推翻了旧的「一律不翻译」：英文界面插入 error 片段得到
 * `"message": "缺少必填参数"`，用户会当成漏翻。标签/说明走 labelKey/descriptionKey。
 */
const SNIPPETS: Snippet[] = [
  {
    key: 'list',
    labelKey: 'snippetMenu.list.label',
    // ⚠️ 描述里**不能出现 `$repeat`**：它**不是引擎指令**
    // （数组循环写作 `["${repeat(...)}", ...]`），引擎与静态侧都会把它当笔误报错。
    // 同轮的 tplCompletionProvider / TemplateEditor 都已改口，只有这里漏了。
    descriptionKey: 'snippetMenu.list.description',
    snippet:
      `{\n` +
      `  "code": 0,\n` +
      `  "data": [\n` +
      `    "\${repeat(random_int(3, 5))}",\n` +
      `    {\n` +
      `      "id": "\${uuid()}",\n` +
      `      "name": "\${faker.name()}",\n` +
      `      "created_at": "\${now_iso()}",\n` +
      `      "index": "\${loop.index0}"\n` +
      `    }\n` +
      `  ]\n` +
      `}`,
  },
  {
    key: 'pagination',
    labelKey: 'snippetMenu.pagination.label',
    descriptionKey: 'snippetMenu.pagination.description',
    // ⚠️ 值必须**带引号**：原来写成值位置没引号的 `${...}`，
    // 那会让整段 JSON 解析失败、回退文本模式 —— 而同一片段里的 `"${repeat(...)}"`
    // **只在 JSON 模式有效**，两种模式都跑不通（实测报 `undefined_variable: repeat`）。
    // 带引号后：JSON 模式对"整串就是一个占位符"仍保留原始类型（数字还是数字）。
    // ⚠️ 反引号里的 `${` 必须写成 `\${`，否则 **JS 会当场插值**（这里没有那个变量）。
    snippet:
      `{\n` +
      `  "code": 0,\n` +
      `  "msg": "ok",\n` +
      `  "page": "\${request.query.page | default(1) | int}",\n` +
      `  "page_size": "\${request.query.size | default(10) | int}",\n` +
      `  "total": "\${random_int(50, 200)}",\n` +
      `  "data": [\n` +
      `    "\${repeat(request.query.size | default(10) | int)}",\n` +
      `    { "id": "\${uuid()}", "name": "\${faker.name()}" }\n` +
      `  ]\n` +
      `}`,
  },
  {
    key: 'branch',
    labelKey: 'snippetMenu.branch.label',
    descriptionKey: 'snippetMenu.branch.description',
    snippet:
      `{\n` +
      `  "$if": "\${default(request.headers['X-User-Role'], '') == 'admin'}",\n` +
      `  "$then": { "code": 0, "data": "admin payload" },\n` +
      `  "$else": { "code": 403, "msg": "forbidden" }\n` +
      `}`,
  },
  {
    key: 'switch',
    labelKey: 'snippetMenu.switch.label',
    descriptionKey: 'snippetMenu.switch.description',
    // 引擎要求 `$switch` 为标量表达式并配合 `cases` 对象映射（可选 `$default` 兜底）。
    snippet:
      `{\n` +
      `  "$switch": "\${default(request.query.type, '')}",\n` +
      `  "cases": {\n` +
      `    "a": { "kind": "alpha" },\n` +
      `    "b": { "kind": "beta" }\n` +
      `  },\n` +
      `  "$default": { "kind": "unknown" }\n` +
      `}`,
  },
  {
    key: 'set',
    labelKey: 'snippetMenu.set.label',
    descriptionKey: 'snippetMenu.set.description',
    snippet:
      `{\n` +
      `  "$set": { "uid": "\${uuid()}", "ts": "\${now_ms()}" },\n` +
      `  "user_id": "\${uid}",\n` +
      `  "timestamp": "\${ts}"\n` +
      `}`,
  },
  {
    key: 'echo',
    labelKey: 'snippetMenu.echo.label',
    descriptionKey: 'snippetMenu.echo.description',
    snippet:
      `{\n` +
      `  "code": 0,\n` +
      `  "received": "\${request.body}",\n` +
      `  "from_ip": "\${request.client_ip}"\n` +
      `}`,
  },
  {
    key: 'xml_resp',
    labelKey: 'snippetMenu.xmlResp.label',
    descriptionKey: 'snippetMenu.xmlResp.description',
    snippet:
      `<response>\n` +
      `  <code>0</code>\n` +
      `  <msg>ok</msg>\n` +
      `  <data>\n` +
      `    <id>\${uuid()}</id>\n` +
      `    <name>\${faker.name()}</name>\n` +
      `    <created_at>\${now_iso()}</created_at>\n` +
      `  </data>\n` +
      `</response>`,
  },
  {
    key: 'html_page',
    labelKey: 'snippetMenu.htmlPage.label',
    descriptionKey: 'snippetMenu.htmlPage.description',
    snippet:
      `<!DOCTYPE html>\n` +
      `<html lang="zh-CN">\n` +
      `<head>\n` +
      `  <meta charset="UTF-8" />\n` +
      `  <title>\${faker.name()} 的主页</title>\n` +
      `  <style>body{font-family:sans-serif;padding:24px}h1{color:var(--code-bg-hover)}</style>\n` +
      `</head>\n` +
      `<body>\n` +
      `  <h1>Hello, \${faker.name()}!</h1>\n` +
      `  <p>当前时间：\${now_iso()}</p>\n` +
      `  <p>追踪 ID：\${uuid_short()}</p>\n` +
      `</body>\n` +
      `</html>`,
    snippetEn:
      `<!DOCTYPE html>\n` +
      `<html lang="en">\n` +
      `<head>\n` +
      `  <meta charset="UTF-8" />\n` +
      `  <title>\${faker.name()}'s homepage</title>\n` +
      `  <style>body{font-family:sans-serif;padding:24px}h1{color:var(--code-bg-hover)}</style>\n` +
      `</head>\n` +
      `<body>\n` +
      `  <h1>Hello, \${faker.name()}!</h1>\n` +
      `  <p>Current time: \${now_iso()}</p>\n` +
      `  <p>Trace ID: \${uuid_short()}</p>\n` +
      `</body>\n` +
      `</html>`,
  },
  {
    key: 'error',
    labelKey: 'snippetMenu.error.label',
    descriptionKey: 'snippetMenu.error.description',
    snippet:
      `{\n` +
      `  "code": 400,\n` +
      `  "error": "bad_request",\n` +
      `  "message": "缺少必填参数",\n` +
      `  "trace_id": "\${uuid_short()}"\n` +
      `}`,
    snippetEn:
      `{\n` +
      `  "code": 400,\n` +
      `  "error": "bad_request",\n` +
      `  "message": "Missing required parameter",\n` +
      `  "trace_id": "\${uuid_short()}"\n` +
      `}`,
  },
]

const { t, locale } = useI18n()

/** 标签/描述在**渲染时**才取目录：常量里调 t() 会在 import 时把语言冻住 */
const items = computed(() =>
  SNIPPETS.map((s) => ({ ...s, label: t(s.labelKey), description: t(s.descriptionKey) })),
)

const emit = defineEmits<{ (e: 'insert', snippet: string): void }>()

function onPick(key: string) {
  const s = SNIPPETS.find((x) => x.key === key)
  if (!s) return
  /* 示例载荷里的中文文案（错误提示、HTML 页文字）跟界面语言走；纯结构片段
     没有 snippetEn，两种语言共用。取值点必须在**点击时**——进 items 的
     computed 会把语言冻在首次渲染。选择逻辑在 utils/snippetBody.ts，
     守卫 `sample-payload-i18n.test.mts` 直接 import 真跑三档。 */
  emit('insert', pickSnippetBody(s, locale.value === 'en'))
}
</script>

<style scoped>
.snip-label { margin-left: 4px; }
.snip-row {
  display: flex;
  align-items: baseline;
  gap: 10px;
  min-width: 220px;
}
.snip-name { font-weight: 600; color: var(--code-text-strong); }
.snip-desc { color: var(--code-text-secondary); font-size: 12px; }
</style>
