/**
 * 数据银行抽屉：操作资产表、试运行结果、变量两级（全局 / 接口）与变量编辑弹窗。
 */
export default {
  // ---- 外壳 ----
  title: '数据银行',
  tabOps: '操作（{n}）',

  // ---- 操作面板 ----
  opSearchPH: '搜索名称 / SQL / URL / 备注',
  typeAll: '全部类型',
  typeDbQuery: '数据库查询',
  typeHttp: '接口请求',
  query: '查询',
  newOp: '新建操作',
  colName: '名称',
  colType: '类型',
  colTarget: '目标',
  colCapture: '捕获',
  captureItems: '{n} 项',
  colNotes: '备注',
  colActions: '操作',
  colVarName: '变量名',
  colSource: '来源',
  colValue: '值',
  colRefs: '引用',
  colUpdatedAt: '更新时间',
  colApi: '接口',
  writeTag: '写',
  run: '试运行',
  edit: '编辑',
  del: '删除',
  cellClickExpand: '点击放大查看',

  // ---- 试运行结果 ----
  runResultTitle: '试运行结果',
  capturedVars: '捕获的银行变量：',
  noCaptured: '（无新增变量或全部未命中）',
  captureSkipped: '（本次 {n} 条规则因请求预算耗尽，按未命中处理）',
  runOk: '成功',
  runTruncated: '响应体过长，预览只显示前 200KB',

  // ---- 变量面板 ----
  tabVars: '变量',
  tabGlobal: '全局变量',
  tabInterface: '接口变量',
  varSearchPH: '搜索变量名',
  sourceAll: '全部来源',
  newVar: '新建变量',
  countMatch: '匹配 {n} 条',
  countTotal: '共 {n} 条',
  manualSource: '手动',
  refCount: '{n} 处',
  pickApiPH: '选择接口',
  pickApiHint: '选择接口后查看该接口下的变量',
  emptyPickApi: '先在上方选择一个接口。',
  emptyNoMatch: '无匹配的接口变量。',
  emptyNoVars: '该接口下还没有变量。',

  // ---- 变量编辑弹窗 ----
  varDlgEdit: '编辑变量',
  varDlgNew: '新建变量',
  varNameLabel: '变量名',
  varNamePH: '字母开头，含字母/数字/下划线',
  varValueLabel: '值',
  varApiLabel: '所属接口',
  varNotesLabel: '备注',
  cancel: '取消',
  save: '保存',

  // ---- 脚本消息 ----
  expandValueTitle: '变量值：{name}',
  expandTitle: '{field}：{name}',
  deleteOpConfirm: '删除操作「{name}」？已引用它的前置步骤会失效。',
  deleteVarConfirm: '删除变量「{name}」？模板里引用它的位置将取不到值。',
  deleteConfirmTitle: '删除确认',
  deleted: '已删除',
  ifaceVarNeedsApi: '接口级变量必须选择所属接口',
  varSaved: '变量已保存',
  handoffOpUnavailable: 'AI 指定的操作无法打开（可能已被删除或没有权限），本次跳转已取消。',
}
