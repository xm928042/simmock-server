/**
 * 正文/查询串键值行编辑器（components/workbench/BodyKvRows.vue）。
 *
 * `n` 是**行号**（1 起）：读屏用户看不到视觉行，必须有「第 N 行」才知道
 * 当前在改哪一条。英文用 `row {n}`，不要写成 `{n} row`（意思会变成"一行"）。
 */
export default {
  type: '类型',
  enableRow: '启用第 {n} 行',
  keyAria: '第 {n} 行字段名',
  typeAria: '第 {n} 行类型',
  valueAria: '第 {n} 行字段值',
  deleteAria: '删除第 {n} 行',

  typeText: '文本',
  typeFile: '文件',
  replaceFile: '更换',
  pickFile: '选择文件',

  addField: '新增字段',
  addParam: '新增参数',
  addHeader: '新增请求头',
  modeTable: '表格',
  modeJson: 'JSON',
  switchToTable: '切换为键值表格',
  switchToJson: '切换为原始 JSON',
  headersJsonInvalidSwitch: '当前 Headers 不是合法 JSON，请先修复后再切换为表格',

  urlAssetRejected: '{name} 是外部链接，不保存文件内容，不能作为请求体',
}
