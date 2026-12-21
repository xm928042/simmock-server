/**
 * 认证域：登录页、修改密码、会话失效。
 *
 * ⚠️ 登录页左侧终端的 JSON 是品牌装饰，但文字同样会被用户读到，
 * 所以 slogan / 彩蛋文案一并入目录；产品名中英文统一为 `SimMock`。
 */
export default {
  login: {
    formAria: 'SimMock 登录',
    terminalTitle: 'SimMock - zsh',
    welcome: '欢迎回来',
    subtitle: '登录你的 SimMock 账户',
    account: '账号',
    username: '用户名',
    password: '密码',
    remember: '记住我',
    forgot: '忘记密码？',
    submit: '登录',
    submitting: '登录中…',
    success: '登录成功 ✓',
    footerLink: '还没有账户？{apply}',
    apply: '申请账号',
    formInvalid: '表单校验未通过',
    usernameRequired: '请输入用户名',
    passwordRequired: '请输入密码',
    sessionExpired: '登录已失效，请重新登录',
    loginSuccess: '登录成功，正在进入工作台…',
    timeout: '登录超时，请重试',
    failed: '登录失败，请稍后再试',
    forgotHint: '忘记密码请联系平台管理员重置',
    registerClosed: '注册功能暂未开放，请联系管理员申请账号',
    terminalBrand: 'SimMock',
    terminalSlogan: '化繁为易，以摹代真',
    interceptResult: '结果',
    interceptHint: '提示',
    interceptReason: '原因',
    starEscaped: '# 它溜走了…',
    starAlmost: '就差一下！',
    starRemaining: '再点中 {n} 次抓住它',
    starCaught: '# 你抓到我了！',
    starTitle: '你很闲？',
  },
}
