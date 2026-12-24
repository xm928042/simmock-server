/**
 * 接口级前后置步骤编辑区（ApiStepsPane）：页头、每行的超时/失败继续/移除、
 * 试运行预览。
 */
export default {
  titlePre: '前置步骤',
  titlePost: '后置步骤',
  hintPre: '按序执行，空则回落模板级',
  hintPost: '响应后执行，按作用域写回变量表',
  helpTipPre: '查看手册：前置步骤与数据银行',
  helpTipPost: '查看手册：后置步骤与数据银行',
  emptyPre: '暂无前置步骤',
  emptyPost: '暂无后置步骤',

  manageBank: '管理数据银行',
  pickOp: '选择数据银行操作',
  typeDbQuery: '数据库查询',
  typeHttp: '接口请求',
  opOption: '#{id} {name} · {type}',
  opMissingTip: '操作 #{id} 已被删除，请重新选择',
  opDeleted: '已删除',
  opRestrictedTip: '仅项目成员可查看操作详情',

  timeoutTip: '单步超时：这一步自己最多跑多久，默认 10 秒',
  timeoutLabel: '超时',
  seconds: '秒',
  testStepTip: '试运行这一步，结果显示在下方预览',
  continueFailTip: '失败继续：这一步失败时跳过（用兜底变量）而不是整单 500',
  continueFailOn: '已开启失败继续，点一下关闭',
  editOpTip: '编辑这个数据银行操作（只开编辑页，不开数据银行抽屉）',
  removeStep: '移除这一步',
  addStep: '添加步骤',

  previewTitle: '步骤预览',
  previewHint: '点步骤上的 ▷ 试运行，结果按步骤显示在这里。',
  stepNo: '第 {n} 步',
  ok: '成功',
  fail: '失败',
  truncated: '响应体过长，预览只显示前 200KB',
}
