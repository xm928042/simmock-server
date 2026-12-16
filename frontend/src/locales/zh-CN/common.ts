/**
 * 通用文案：所有页面都可能复用的动作、状态与计数。
 *
 * 口径（2026-10-28 i18n 设计 §5.3）：
 * - 一个 key 一句完整文案，禁止把句子拆开拼接；
 * - 参数用 `{n}` / `{name}`，中英同名；
 * - 英文复数用 `|` 语法（中文只有一档）。
 */
export default {
  action: {
    save: '保存',
    cancel: '取消',
    submit: '提交',
    delete: '删除',
    edit: '编辑',
    create: '创建',
    multiSelect: '多选',
    exitMultiSelect: '退出多选',
    selectAll: '全选',
    unselectAll: '取消全选',
    remove: '移除',
    close: '关闭',
    confirm: '确定',
    copy: '复制',
    refresh: '刷新',
    search: '查询',
    reset: '重置',
    format: '格式化',
    expand: '放大编辑',
    retry: '重试',
    setDefault: '设为默认',
    deleted: '已删除',
    codeThemeToLight: '切到浅色',
    codeThemeToDark: '切到深色',
    download: '下载',
    fullscreen: '全屏预览',
    exitFullscreen: '退出全屏',
  },
  state: {
    loading: '加载中…',
    normal: '正常',
    disabled: '已禁用',
    public: '公开',
    private: '私有',
    enabled: '启用',
    default: '默认',
    failed: '失败',
    empty: '（空）',
    manual: '手动',
  },
  all: '全部',
  filter: {
    collapse: '收起筛选',
    expand: '展开筛选',
  },
  list: {
    totalItems: '共 {n} 条',
  },
  count: {
    items: '{n} 条',
    total: '共 {n} 个',
  },

  /* 代码放大弹窗（components/common/CodeExpandDialog.vue）：换行提示与字符计数。
     `chars` 是唯一带数的一条 —— 英文必须走复数档，`1 character` / `11 characters`。 */
  codeExpand: {
    wrapTip: '自动换行：开/关（状态自动记忆）',
    chars: '{n} 字符',
  },
  unsavedCount: '{n} 项未保存',
  noChanges: '暂无改动',
  actions: '操作',
  sep: {
    list: '、',
    semicolon: '；',
    /* 标签与值之间的冒号（`类型：int`、`40001：参数错误`）。英文要半角+空格。 */
    label: '：',
  },
  helpAria: '查看帮助',
  resizeColumnTip: '拖拽调整列宽',
  confirmTitle: '操作确认',
  field: {
    name: '名称',
    notes: '备注',
  },
  copy: {
    success: 'Mock 端点已复制',
    failed: '复制失败，请手动复制',
    idCopied: '已复制 ID：{id}',
    clickToCopyId: 'ID: {id}（点击复制完整 ID）',
    clonedName: '{name}（副本）',
  },
  password: {
    ruleLength: '长度 8 - 128 位',
    ruleUpper: '含大写字母',
    ruleLower: '含小写字母',
    ruleDigit: '含数字',
    ruleNoSpace: '不含空格',
    needLength: '密码长度需为 8 - 128 位',
    needUpper: '密码需含大写字母',
    needLower: '密码需含小写字母',
    needDigit: '密码需含数字',
    needNoSpace: '密码不能含空格',
    mustBeString: '密码必须是字符串',
  },
}
