/**
 * 匹配算子（utils/matchOps.ts）：7 个算子标签、未知算子自愈项、值输入占位符。
 * 顺序与后端 mock_router._check_condition 的算子一一对应，改顺序要同步手册。
 */
export default {
  opEqualTo: '等于',
  opNotEqual: '不等于',
  opContains: '包含',
  opNotContains: '不包含',
  opMatches: '正则',
  opExists: '存在',
  opAbsent: '不存在',
  unknownOp: '{op}（未知）',
  regexPlaceholder: '输入正则表达式，如 ^\\d+$',
  valuePlaceholder: "值（支持 {'${env.*}'} / {'${'}vars.{'<'}set_slug{'>'}.*{'}'}）",
}
