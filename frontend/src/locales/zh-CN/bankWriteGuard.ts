/**
 * 数据银行写操作的闸门文案（utils/bankWriteGuard.ts）：表名兜底、请求上下文弹窗、
 * 写确认红框。
 *
 * ⚠️ `ctxMustBeObject` 里的 JSON 示例有花括号，必须用 {'{'} / {'}'} 转义，
 *    并因此整条改用双引号字符串（单引号会被转义语法里的 ' 截断）。
 */
export default {
  unknownTable: '未知表',
  jsonParseFailed: 'JSON 解析失败：{msg}',
  ctxMustBeObject:
    "请求上下文必须是一个 JSON 对象，如 {'{'} \"query\": {'{'} \"id\": 1{'}'}{'}'}",

  ctxPrompt:
    'SQL 里有 :request.* 形式的绑定占位。试运行没有真实请求，请贴一份请求上下文（JSON），形状如下；可以改成你实际的入参，留空表示不提供上下文：\n{sample}',
  ctxPromptTitle: '请求上下文',
  ctxPromptConfirm: '用这份参数',
  cancel: '取消',

  // 重复键：检测在后端（解析前原文），文案在这里。键名片段 `xxx` 是给用户
  // 对照原文用的，别改成纯文本——JSON 原文里键名带引号，反引号能减少歧义。
  ctxDuplicateTitle: '请求上下文有重复的键',
  ctxDuplicateKeys:
    '请求上下文里有重复的键：{keys}。JSON 解析只会保留最后一个值，前面的不会生效，请删掉重复的键再试。',
  ctxDuplicateKey: '`{key}`',
  ctxDuplicateKeyAt: '`{key}`（第 {line} 行）',
  ctxDuplicateMore: '，另有 {n} 个重复键未列出',
  ctxDuplicateSep: '、',

  countUnavailable: '未知（该语句不支持行数预览，如 INSERT）',
  rowsAfterExec: '影响行数将在执行后返回',
  countRows: '{count} 行',
  countByParam: '（按你给的参数预览）',

  confirmText: '该操作将写入表 {table}，预估影响 {count}{noWhere}，确认执行？',
  confirmNonSqlText: '即将执行写入操作：{summary}（{count}），确认执行？',
  noWhere: '（无 WHERE 条件）',
  confirmTitle: '写入确认',
  confirmOk: '确认执行',
}
