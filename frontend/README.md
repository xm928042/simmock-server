# SimMock - Frontend

前端基于 Vue 3 + TypeScript + Element Plus + Vite，提供「项目 → 目录 → 接口 →
Example → 日志」的 Mock 管理工作台，内置**数据银行**（操作资产 / 变量）、
**资源库**（图片 / 文件素材，上传一次多处引用）与 **AI 模板助手**
（会话式生成 / 修复）。数据源在「项目设置 → 数据源」维护；AI 配置在
「个人中心 → AI 配置」与「系统设置 → AI 配置 / AI 个人授权」维护。

## 本地开发

详见项目根目录 `README.md` 的「开发环境快速启动」章节。

```bash
npm install
npm run dev
```

开发服务器默认运行在 http://localhost:5173，Vite 自动将 `/api/*` 代理到后端。

## 构建

```bash
npm run build   # vue-tsc 类型检查 + vite build
```

生产环境由后端单容器聚合前端 dist（`SIMMOCK_SERVE_STATIC=true`），同源零跨域，
详见根目录 `DEPLOY.md`。

## 目录结构

```
src/
  api/            请求封装（axios）
                   apis.ts / examples.ts / logs.ts / directories.ts / members.ts /
                   audit.ts / bank.ts（数据银行）/ auth.ts / crypto.ts（登录 RSA 加密）/
                   assets.ts（资源库）/ assetImage.ts（图片/资源响应预览）/
                   client.ts（请求实例）
  components/
    workbench/    工作台组件：
                   DataBankDrawer（数据银行：操作资产 / 变量 Tab）
                   BankOpDialog（操作编辑页：抽屉与前后置步骤行的 ✏️ 共用，
                                 步骤行只开它、不开抽屉）
                   AssetPicker（资源选择器：响应模板「资源」格式下选素材，
                                插入 asset:<资源ID>）
                   TemplateEditor / ExampleEditor / TryRunner / FunctionLibrary /
                   ManualDrawer / DirectoryTree / KvEditor / RequestContextForm /
                   SnippetMenu / LogDetailDrawer ...
    assistant/     统一 AI 助手浮层：
                   AiAssistantDock（全局唯一入口，工作台 / 数据银行 / 设置页共用；
                                   会话、页面上下文 chip、动作卡与生成提示都在这里）
                   AssistantMessage / ActionCard / GenerationHintDialog /
                   TaskStepCard / PersonalAiSettingsContent ...
    AppShell.vue / AuditDiff.vue / PasswordStrength.vue /
    common/         跨工作台复用的组件：
                    ImagePreviewCard（图片/资源响应预览卡，**响应模板编辑器**用；
                                 调用日志抽屉另有一套内联实现，因为它还要出指纹核对
                                 三态提示与准入闸门，那张卡不提供——改预览逻辑记得
                                 两处都要看）
  router.ts       路由配置
  stores/         Pinia 状态管理
  views/          页面视图（WorkbenchView / WorkbenchHome / ApiDetailView /
                   AssetLibraryView（资源库）/ LogListView / AuditLogsView /
                   ProjectListView /
                   ProjectSettingsView / UserManagementView / LoginView ...）
  styles/         全局样式
  utils/          工具函数（assetLibrary.ts：资源库的纯逻辑——缩略图缓存记账、
                   预览通道判读、指纹比对、上传失败文案）
```

## 功能要点

- **工作台**：左侧目录树 → 接口 → Example 编辑与调试；匹配条件、响应头、模板语法、
  `$repeat / $if / $switch / $set / $raw`、内置函数库均支持（见 `docs/user-manual.md`）。
- **数据银行**：操作资产（只读 SQL / HTTP）、环境变量 `${env.*}` 与变量集 `${vars.global.*}` / `${vars.<set_slug>.*}`。
- **数据源**：在「项目设置 → 数据源」登记，密码经服务端公钥 RSA 加密传输。
- **AI 配置**：系统配置（管理员维护，默认全员 / 逐人授权）与个人配置（每个用户自己的），
  项目级 AI 配置已删除。
- **资源库**：项目级图片/文件素材，上传一次、响应模板多处引用。支持本地上传与
  外部链接两种（外链只存地址，响应时 302，**平台不代抓**，因此服务端没有 SSRF 面）。
  响应模板多「图片」「资源」两个格式：前者贴 **<64KB** 的 base64 动态出图
  （上界是排他的，正好 64KB 就拒，与手册 §7.13 一致），后者写
  `asset:<资源ID>` 引用库里的素材。被响应引用的资源删不掉（逐个点名引用它的响应；
  这条保护由写入路径维护，绕过 ORM 的写库与存量脏数据不在其保证内）。
  读接口要求项目成员，写接口更严——公开项目的访客可读不可写。
- **AI 助手**：统一入口 `components/assistant/AiAssistantDock.vue`，基于 OpenAI 兼容协议，
  会话式生成 / 修复响应模板与数据银行 SQL；模板与 SQL 生成统一走
  `POST /api/projects/{id}/ai/assistant/stream`。助手会自动带上当前页面上下文
  （`page_state`），生成结果以动作卡落地（填写表单 / 应用到编辑器 / 直接执行、推荐变量），
  关闭浮层后动作卡不恢复。思考开关由后端自动探测（`thinking_meta`），是否展示由探测结果决定。
- **响应模板历史版本**：Example 每次保存自动生成快照，可查看 / 回滚（每模板最近 50 版）。