/**
 * Monaco 模板补全的上下文变量与指令文档（utils/tplCompletionProvider.ts）。
 *
 * ⚠️ `directiveSwitch` 里的花括号必须写成 `{'{'}` / `{'}'}`：裸 `{ ... }` 会被
 * vue-i18n 当成占位符（`{ "$else": ... }` 这种带引号的内容会直接抛
 * "Invalid token in placeholder"）。英文同理。
 */
export default {
  ctxEnv: '环境变量（env.*）',
  ctxVars: "变量集命名空间（vars.{'<'}set_slug{'>'}.*）",
  ctxRequest: '请求对象（method/path/headers/query/body/...）',
  ctxPath: '路径参数 dict',
  ctxFaker: 'faker 命名空间（faker.name() 等）',

  propMethod: 'HTTP 方法',
  propPath: '请求路径（不含 query）',
  propHeaders: '请求头 dict（key 大小写敏感）',
  propQuery: '查询参数 dict',
  propPathParams: '路径参数 dict',
  propBody: '请求体（JSON 自动解析为对象，非 JSON 为原始文本，空为 null）',
  propRawBody: '原始 body 字符串',
  propForm: '表单字段 dict（application/x-www-form-urlencoded）',
  propClientIp: '客户端 IP 字符串',

  directiveIf: "**仅 JSON 模式**：XML/HTML/文本不解析本指令，条件表达式请改用 ${'{'}A if 条件 else B{'}'}。条件分支：表达式为真取 $then，否则取 $else；缺 $else 时该节点被移除。",
  directiveThen: '**仅 JSON 模式**。$if 为真时使用的子节点。',
  directiveElse: '**仅 JSON 模式**。$if 为假时使用的子节点。可省略。',
  directiveSet: '**仅 JSON 模式**：XML/HTML/文本不解析本指令。声明局部变量；同对象其它键可直接引用这些名字。',
  directiveSwitch:
    "**仅 JSON 模式**：XML/HTML/文本不解析本指令，条件表达式请改用 ${'{'}A if 条件 else B{'}'}。多分支选择：与 cases 对象映射配合使用（{'{'} \"$switch\": \"expr\", \"cases\": {'{'} \"k\": ... {'}'}, \"$default\": ... {'}'}）。",
  directiveDefault: '**仅 JSON 模式**。配合 $switch 使用的兜底分支节点；未命中任何 cases 键时返回。',
  directiveRaw: '**仅 JSON 模式**：XML/HTML/文本不解析本指令。原样输出，跳过模板渲染。常用于把整段 JSON 直接透出。',

  directiveHeader: '**{key}** — Mock API Platform 指令',
  examplePrefix: '示例：`',
}
