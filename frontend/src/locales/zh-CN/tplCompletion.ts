/**
 * 模板编辑器补全（utils/tplCompletion.ts）的层级说明与变量来源回退文案。
 *
 * ⚠️ 只有 `detail`/`documentation` 是界面文案；`v.source === '自动写入'` 那个
 * 判断比对的是**后端数据值**，不翻译（数据契约，翻译了判断就永远不成立）。
 */
export default {
  nsGlobalDetail: '内置全局变量集（跨接口共享）',
  nsGlobalDoc:
    '数据银行内置的 `global` 变量集，跨接口共享，不可删除、重命名或修改 slug。变量名由 `^[a-zA-Z_][a-zA-Z0-9_]*$` 约束。',
  nsVarSetDetail: '自定义变量集（数据银行）',
  nsVarSetDoc:
    "项目下的命名变量集，通过 `vars.{'<'}set_slug{'>'}.{'<'}var_name{'>'}` 引用；slug 须匹配 `^[a-z_][a-z0-9_]*$` 且不得与保留命名空间冲突。",

  varSetVarDetail: '变量集变量（数据银行）',
  globalFromWriteback: '全局变量（来自接口写回）',
  globalPlain: '全局变量',
}
