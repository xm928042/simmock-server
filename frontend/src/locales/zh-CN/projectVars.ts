/**
 * 全局变量页：查询栏、批量操作条、变量表、已选弹窗与新建/编辑弹窗。
 */
export default {
  // ---- 页头 / 查询栏 ----
  pageTitle: '全局变量',
  fieldVarName: '变量名',
  searchVarPH: '搜索变量名',
  fieldSource: '来源',
  sourceAll: '全部',
  reset: '重置',

  // ---- 操作条 ----
  countTotal: '共 {n} 条',
  selectedCount: '已选 {n} 条',
  clear: '清空',
  deleteSelected: '删除选中',
  newVar: '新建变量',

  // ---- 表格 ----
  colVarName: '变量名',
  colValue: '值',
  colSource: '来源',
  colUpdatedAt: '更新时间',
  colActions: '操作',
  cellClickExpand: '点击放大查看',
  readonly: '只读',

  // ---- 已选弹窗 ----
  selectedTitle: '已选变量',
  emptySelected: '暂无已选',
  remove: '移除',
  close: '关闭',

  // ---- 编辑弹窗 ----
  dlgEdit: '编辑变量',
  dlgNew: '新建变量',
  namePH: '字母开头，含字母/数字/下划线',
  colNotes: '备注',
  readonlySuffix: '（只读）',

  // ---- 脚本消息 ----
  expandTitle: '变量值：{name}',
  expandNotesTitle: '备注：{name}',
  nameRequired: '请输入变量名',
  secretLabel: '机密变量',
  secretKeepPlaceholder: '留空保留现有密文；如需清除请勾选下方「清除密文」',
  clearSecretLabel: '清除现有密文',
  saved: '变量已保存',
  deleteConfirm: '删除变量「{name}」？模板里引用它的位置将取不到值。',
  deleteConfirmTitle: '删除确认',
  deleted: '已删除',
  batchConfirm: '删除选中的 {n} 个变量？模板里引用它们的位置将取不到值。',
  batchConfirmTitle: '批量删除确认',
  batchDeleted: '已删除 {n} 个变量',
  batchNoneDeleted: '一个都没删掉：{list}',
  batchPartial: '已删除 {del} 个，{fail} 个失败：{list}',

  // ---- 类 Postman 批量新增弹窗 ----
  batchDlgTitle: '新建 / 批量新增变量',
  batchDlgIfaceTitle: '新建 / 批量新增变量集变量',
  batchModeTable: '表格模式',
  batchModeBulk: '批量文本',
  batchClearEmpty: '清理空行',
  batchRowCount: '待保存 {n} 条',
  batchValueCol: "值（支持 {'${}'} 联想）",
  batchAddGhostPH: '+ 添加新变量（输入即新增）',
  batchBulkPlaceholder: "每行一条 KEY=VALUE，支持 {'# 备注'}；例如：\nhost=https://api.example.com\ntrace_id={'${faker.uuid()}'} # 链路追踪 ID",
  batchBulkHint: "支持直接粘贴 .env / KEY=VALUE 文本，切回「表格模式」自动解析并校验；支持 {'${}'} 联想。",
  batchExpandValue: '放大编辑值',
  batchRemoveRow: '删除此行',
  batchErrorSummary: '有 {n} 处需要修正后才能保存：',
  batchRowLabel: '第 {row} 行',
  batchNameInvalid: '变量名须以字母或下划线开头，仅含字母/数字/下划线',
  batchNameDuplicate: '当前批次内存在重复变量名「{name}」',
  batchValueTooLarge: '值超出 65535 UTF-8 字节上限（当前 {bytes} 字节）',
  batchEmptySubmit: '请至少填写 1 条变量名',
  batchLimitExceeded: '单次最多新增 100 条变量',
  batchApiRequired: '请先选择所属接口',
  batchSaved: '已新增 {n} 个变量',
  batchSaveBtn: '保存全部（{n}）',
}
