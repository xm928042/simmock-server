/**
 * 数据银行操作的捕获规则校验（utils/opCaptureRules.ts）：变量名不合法时的三种指路，
 * 以及「正文不是 JSON、回填不了路径」。
 */
export default {
  guideSet: '请改填裸名 `{name}`，并将目标变量集设为 `{set}`',
  guideReserved: '请改填裸名 `{name}`，并在变量集下拉中选择非保留的合法集合',
  varsRef:
    '变量名 {raw} 不合法：`vars.{ns}.` 是模板里引用变量时的写法，不是变量名本身。{guide}',
  varsRefBare:
    '变量名 {raw} 不合法：`vars.{ns}.` 是模板里引用变量时的写法，不是变量名本身。请改填合法裸名（字母开头，仅字母数字下划线）',
  invalidSetSlug:
    '目标变量集 slug `{slug}` 不合法：须匹配 ^[a-z_][a-z0-9_]*$ 且不得为保留命名空间',
  globalRef: '变量名 {raw} 不合法：{prefix} 后须接裸名（字母开头，仅字母数字下划线）',
  plain: '变量名 {raw} 不合法：字母开头，仅字母数字下划线',
  textNotJson: '这段正文不是 JSON，没法自动回填路径；请在变量行手写 JSONPath 与正则',
}
