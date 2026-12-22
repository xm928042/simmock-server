# gRPC 工作台 `.proto` 文件常驻下载与批量勾选下载 产品需求文档（PRD）

> **功能标识**：`grpc-proto-download`  
> **创建日期**：`2026-12-21`  
> **状态**：`已锁版`  
> **涉及仓库**：`simmock-server`  
> **关联架构章节**：[simmock-architecture.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/docs/architecture/simmock-architecture.md)

---

## 1. 背景与问题定义

- **要解决的真实痛点**：
  - 在 `simmock-server` 团队协作台的 gRPC 接口详情页与「试一试」抽屉中，用户虽然能看到当前绑定的 `.proto` 资产名称和可复制的 `grpcurl -proto ...` 命令，但**没有直接下载 `.proto` 文件的入口**；
  - 当接口未开启「允许服务端反射」时，开发者需要跳转至项目资源库逐个查找并下载 `.proto` 文件才能在桌面调试工具或 `grpcurl` 中调用；即便开启了反射，团队成员也经常需要获取原始 `.proto` 契约文件用于客户端代码生成、评审或离线归档。
- **目标用户与使用场景**：
  - 覆盖具备项目查看权限（`Viewer+`）的已登录成员（开发者、测试工程师、项目管理员、项目负责人、平台管理员）；
  - 高频场景：调试 gRPC 接口时直接下载当前 `.proto`；或在弹窗中勾选/全选项目内多个 `.proto` 接口契约一次打包下载。
- **核心价值与成功指标**：
  - 工作台内 2 次点击即可完成当前 `.proto` 或多文件批量 ZIP 下载，无需跳转资源库；
  - 零新增公开路由、零未鉴权下载暴露面，所有字节下载严格走现有 Bearer 鉴权链路。

---

## 2. 目标与非目标（Scope & Non-Goals）

### 2.1 本期目标（Goals）
- 在接口详情页 `GrpcSpecBar.vue` 与「试一试」抽屉 `TryGrpcCard.vue` **固定常驻**提供「下载 `.proto`」入口（无论 `use_reflection` 开或关，也不受 `readonly` 限制）；
- 提供统一的 `.proto` 选择下载弹窗 `ProtoDownloadDialog.vue`，支持：
  - **「文件 → 单个 gRPC 接口」两级勾选**：同一个 `.proto` 文件内的多个 RPC 接口各自独立勾选，文件头复选框支持全选/半选；未直接绑定接口的公共依赖 `.proto` 保留整文件勾选；
  - 默认精准预选当前正在查看的单个接口（若无 `currentApiId` 则回退当前文件全部接口或唯一项）；
  - 搜索过滤、全选（含半选态）与单行快捷下载；
  - **动态裁剪 `.proto` 源文件**：同一个 `.proto` 仅勾选部分接口时，通过词法级裁剪器 `pruneProtoSource` 仅保留所选 `(service, method)` 的 `rpc` 定义（并完整保留 `syntax`/`package`/`import`/`message`/`enum` 等定义，清空的 `service` 块自动移除）；勾选全部接口或公共依赖整文件时保留原始字节；
  - **自动解析并附带 `import` 传递依赖**：在弹窗预览及下载执行阶段（含单行快捷下载）自动解析顶层 `import` 语句（支持 `public`/`weak`/`option`、单/双引号与相对路径归一化），通过 BFS 防环收集项目内传递依赖 `.proto`；内置 `google/protobuf/*` well-known 类型忽略缺失告警，其余未匹配依赖给出警告提示；
  - **单文件与批量下载均自动内联，免 `Add import paths`**：对每个主选 `.proto` 独立解析其传递依赖并优先通过词法级内联器 `prepareProtoDownloadBundle` + `bundleSingleProtoWithDependencies` 将依赖的 `message`/`enum` 合并为自包含 `.proto` 文件（即使「全选」同时勾选了被依赖的公共 `.proto`，每个服务文件仍会完成内联，保留各自 `package`/`service`，自动改写跨包类型引用并处理顶层重名冲突、提升 well-known `import`）；仅当某个文件语法版本不一致、`edition`、`extend`、顶层枚举值冲突或存在缺失依赖时保留原始 `import` 并将其非主选本地依赖放入 ZIP 的 `fallbackDeps`；
  - **多文件 ZIP 根目录包裹**：涉及 ≥2 个输出文件时，在浏览器端以 `<project_id>-<time>-protos/` 作为顶层根目录打包为 `<project_id>-<time>-protos.zip`（无压缩标准 `.zip`），单文件则统一命名为 `<project_code>-<api_name>-<time>.proto`（多 RPC 整文件或公共依赖回退为原文件名主干）；解压后任一已内联 `.proto` 可直接导入 Postman，存在回退依赖时提示将 `<project_id>-<time>-protos` 根目录填入 Postman `Add import paths` 或 `grpcurl -import-path`；
- 复用现有需要 Bearer 鉴权与 `ProjectRole::Viewer` 校验的资产 API，仅限已登录成员下载；
- 在未开启服务端反射时，强化 `TryGrpcCard.vue` 中的引导文案，提示用户点击下载 `.proto` 使用。

### 2.2 明确非目标（Non-Goals）
- 不提供免登录/匿名的公开 `.proto` 下载链接；
- 不在服务端新增专门的 `.proto` 依赖打包接口；单文件依赖内联在浏览器端词法级完成，仅覆盖同语法（`proto3`/`proto2`）无 `extend` 与无顶层枚举值冲突的安全场景（其余情况自动回退为保留原始目录结构的 ZIP）；
- 不修改 `simmock-core` 共享契约结构体、不修改 PostgreSQL 数据库 Schema DDL、不改动 `simmock-desktop`。

---

## 3. 核心用户故事与端到端流程

### 3.1 用户故事
- 作为**已登录的项目成员（含只读 `Viewer`）**，我希望在 gRPC 接口配置栏和「试一试」抽屉中随时看到并点击「下载 `.proto`」按钮，以便快速获取当前接口绑定的 `.proto` 契约文件，而不需要跳转到资源库查找。
- 作为**联调/测试工程师**，我希望在点击下载后的弹窗中可以按关键词搜索、勾选或全选项目内的多个 `.proto` 文件（并看到各自关联的 gRPC 接口），以便一次下载全部需要的契约文件。
- 作为**项目安全管理员**，我希望 `.proto` 下载严格要求登录态和项目查看权限，以便防止内部契约文件被未授权访问。

### 3.2 端到端业务流程与状态机

```mermaid
flowchart TD
    A["点击 GrpcSpecBar 或 TryGrpcCard 中的「下载 .proto」"] --> B["打开 ProtoDownloadDialog"]
    B --> C["并行拉取项目资产 listAssets + gRPC 接口 listApis"]
    C --> D["过滤可下载 .proto 并聚合关联接口，自动预选当前接口 .proto"]
    D --> E{"用户操作"}
    E -->|"行内快捷下载 / 仅勾选 1 个并下载"| F["调用 fetchAssetBlob (Bearer + Viewer 鉴权)"]
    F --> G["触发单个原始 .proto 下载"]
    E -->|"勾选 ≥2 个并打包下载"| H["有限并发 (≤4) 拉取全部 Blob"]
    H --> I{"全部成功?"}
    I -->|"否"| J["阻断打包并弹出结构化双语错误提示"]
    I -->|"是"| K["纯 TS 生成无压缩标准 PKZIP (防 Zip Slip + 去重)"]
    K --> L["触发 <project_code>-protos.zip 下载"]
```

---

## 4. 详细功能需求规格（Functional Requirements）

| 编号 | 需求模块 | 详细规则（前置条件、输入、处理逻辑、输出与默认行为） |
| :--- | :--- | :--- |
| `FR-01` | 常驻入口 | 在 `GrpcSpecBar.vue` 头部动作区与 `TryGrpcCard.vue` 中固定展示「下载 `.proto`」按钮（图标 `Download`）。不受 `use_reflection` 开关与 `readonly` 限制；仅在无 `projectId` 或已加载且项目无任何 `.proto` 资产时禁用（`GrpcSpecBar`）。 |
| `FR-02` | 选择弹窗与聚合展示 | `ProtoDownloadDialog.vue` 打开时并行调用 `listAssets(projectId, { page: 1, pageSize: 500 }, { silent: true })` 与 `listApis(projectId, 200)`；排除 `kind === 'url'` 资产，仅保留 `.proto`（扩展名 `.proto` 或 MIME 含 `proto`）。按 `.proto` 聚合关联的 gRPC 接口（优先展示 `service/method_name`，回退 `path` / `name`）；无关联接口的 `.proto` 标注为「公共依赖 / 未直接绑定接口」。`listApis` 失败时优雅降级为仅展示 `.proto` 文件列表，不阻断下载。 |
| `FR-03` | 两级勾选与默认预选 | 每个 `.proto` 文件下逐行展示关联的 gRPC 接口复选框（文件头支持全选/半选）；打开弹窗时传入 `currentApiId` 默认精准预选当前正在查看的单个接口（标记「当前接口」徽标）；若无 `currentApiId` 则回退当前文件全部接口或唯一可选项。顶部计数同时显示已选接口数与涉及文件数。 |
| `FR-04` | 搜索与全选 | 弹窗顶部提供全选复选框（含 `indeterminate` 半选态，作用域为当前筛选可见的所有接口与公共依赖文件）、已选计数及搜索框（文件命中保留全部接口，否则仅展示匹配接口行）。 |
| `FR-05` | 动态裁剪、单/批量依赖内联与 ZIP | 行内快捷下载或批量勾选下载时，均会通过 `prepareProtoDownloadBundle` 按每个主选文件独立执行裁剪与传递 `import` 依赖解析（即使「全选」同时包含 `common.proto` 等被依赖文件，每个主文件仍独立内联其依赖）。单文件与批量输出中可安全内联的 `.proto` 均自动合并为自包含文件（免配置 Postman `Add import paths`）；仅当某文件无法安全内联（如 `proto2`/`proto3` 混用、`edition`、`extend`、顶层枚举值冲突或存在缺失依赖）时，保留原始 `import` 并将其非主选本地依赖纳入 `fallbackDeps`。最终仅 1 个输出文件时直接下载 `<project_code>-<api_name>-<time>.proto`（整文件多 RPC 或无绑定接口回退原文件名主干）；涉及 ≥2 个输出文件时通过标准 PKZIP（STORE + CRC32 + UTF-8 `0x0800`）以 `<project_id>-<time>-protos/` 顶层根目录打包下载 `<project_id>-<time>-protos.zip`（时间戳格式均为本地 14 位 `YYYYMMDDHHmmss`）。 |
| `FR-06` | 未开启反射强化引导 | `TryGrpcCard.vue` 根据 `grpcSpec?.use_reflection === true` 动态切换说明文案：开启反射时说明可免 `-proto` 自动发现也可随时下载；关闭反射时明确提示当前未开启反射，建议点击「下载 `.proto`」供调试工具或 `grpcurl -proto` 使用。 |

### 4.1 桌面端交互规格（`simmock-desktop`）
- 本期不涉及 `simmock-desktop` 改动。

### 4.2 服务端与团队协作规格（`simmock-server`）
- **接口与权限可见性**：完全复用现有 `GET /api/projects/{project_ref}/assets` 与 `GET /api/projects/{project_ref}/assets/{id}?download=true`；任何具备 `ProjectRole::Viewer` 及以上权限的已登录成员均可下载。
- **审计与并发**：复用后端既有鉴权与存储读取路径；前端弹窗使用递增 `loadSeq` 防止慢请求覆写新状态，批量拉取限制并发度 ≤4。

### 4.3 CLI 行为规格（`simmock-cli`）
- 本期不涉及 `simmock-cli` 改动。

---

## 5. 协议、数据契约与三仓职责分工

### 5.1 上游共享内核（`simmock-core`）
- 无改动；不涉及 `schemas/simmock-project.schema.json`、`contracts.ts`、Canonical Hash 或三路双向同步逻辑。

### 5.2 桌面端宿主与存储（`simmock-desktop`）
- 无改动。

### 5.3 服务端存储与接口（`simmock-server`）
- PostgreSQL 表结构 DDL：无改动（`simmock_assets` 已保存 `relative_path`、`filename`、`mime_type`、`kind` 与对象内容）。
- 后端 HTTP API：无改动；前端 [assets.ts](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/api/assets.ts) 补齐 `Asset.relative_path?: string` 字段映射以便 ZIP 内保留安全相对目录。

---

## 6. 边界条件、异常处理与错误文案

| 场景类别 | 具体边界用例 | 预期系统行为与双语提示规范（无 500 逃逸） |
| :--- | :--- | :--- |
| **空态 / 无 `.proto`** | 项目尚无上传任何 `.proto` 资产 | 弹窗展示空态并提供「去资源库上传」快捷跳转；`GrpcSpecBar` 按钮禁用并给出悬浮提示。 |
| **筛选无匹配** | 搜索词无任何匹配文件 | 弹窗展示无匹配提示，全选框禁用或仅作用于可见集合。 |
| **未登录 / 越权** | Token 过期（401）或非项目成员（403） | 复用 `fetchAssetBlob` 与 `blobErrorTextOf`，阻断下载并展示双语权限错误提示。 |
| **批量部分失败** | 多选 3 个文件时第 2 个下载失败 | 立即中止打包，**绝不产出残缺 ZIP**，弹出明确错误提示供重试。 |
| **Zip Slip 与重名覆盖** | 资产 `relative_path` 含 `../`、`\`、控制字符，或大小写冲突重名 | `sanitizeZipEntryPath` 严格剥离穿越段与控制字符；`dedupeZipEntryPaths` 大小写不敏感追加 `-2`、`-3` 后缀防止互相覆盖。 |
| **URL 外链型资产** | `kind === 'url'` 的记录文件名恰以 `.proto` 结尾 | `isDownloadableProtoAsset` 严格过滤排除，不出现在可下载列表中。 |
| **接口列表拉取失败** | `listApis` 异常或超时 | 优雅降级为仅展示 `.proto` 文件列表，不阻断用户下载文件。 |
| **传递 / 循环 `import`** | `A -> B -> C` 或 `A -> B -> A` | BFS 使用 `visited` 集合防环并去重，自动附带全部传递依赖，已主动勾选的依赖不会重复入包。 |
| **Well-known 与缺失依赖** | 引用 `google/protobuf/timestamp.proto` 或项目外缺失的 `external/foo.proto` | 内置 `google/protobuf/*` 类型不触发缺失告警（若项目内上传了同名文件仍优先匹配打包）；其他未匹配依赖在弹窗黄色提示栏告知用户手动补充。 |
| **子目录跨根路径导入** | `demo/order/order_service.proto` `import "demo/common.proto"` | 无论单文件还是批量 ZIP 下载，均可自动将 `demo/common.proto` 内联进对应 `.proto` 文件，解压后任一文件均可直接导入 Postman；若发生安全回退，ZIP 统一包裹顶层 `<project_code>-protos/` 根目录并提示将该根目录填入 `Add import paths`（`grpcurl` 使用 `-import-path <project_code>-protos`）。 |

---

## 7. 安全、权限与性能约束

- **Secret 零泄露**：下载仅针对项目 `.proto` 契约文件，不涉及任何环境密钥、数据库密码或 Token 明文；前端 ZIP 生成全程在浏览器内存完成，不经第三方服务。
- **权限与 RBAC 矩阵**（`simmock-server`）：

| 角色 | 查看 `.proto` 列表 | 下载单个 / 打包 ZIP | 上传 / 编辑 `.proto` |
| :--- | :---: | :---: | :---: |
| 未登录 / 匿名 | 拒绝（401） | 拒绝（401） | 拒绝（401） |
| 非项目成员 | 拒绝（403） | 拒绝（403） | 拒绝（403） |
| `Viewer`（访客，只读） | 允许 | **允许** | 拒绝 |
| `Member` / `Admin` / `Owner` / 平台管理员 | 允许 | **允许** | 允许 |

- **出站与防自循环安全**：所有请求均发往同源 `/api/projects/...`，不触发外部出站代理。
- **性能与资源护栏**：批量打包采用有限并发（最大 4 并发），使用无压缩 STORE 模式避免浏览器主线程阻塞（`.proto` 文件通常为 KB 级文本）；Blob ObjectURL 在点击触发后异步 `revokeObjectURL` 回收。

---

## 8. 验收标准与测试矩阵（Acceptance Criteria & Test Matrix）

- **风险定档**：`T1`（UI 组件、纯函数打包逻辑与既有鉴权下载 API 复用，不涉及判定层、DDL 或新增后端安全面）。
- **Golden Tests 增量用例**：不涉及 `simmock-core` 契约，无需新增 Golden Test。
- **端到端验收清单**：
  - [x] 方案设计与代码复用既有 Bearer + `ProjectRole::Viewer` 鉴权下载链路
  - [x] `proto-download.test.mts` 单测覆盖文件识别、关联聚合、默认预选、顶层 `import` 提取、五级资产匹配、BFS 传递/防环依赖解析、well-known/缺失依赖识别、Zip Slip 清洗、重名去重、CRC32 与 ZIP 往返解码、以及组件静态契约
  - [x] `vue-tsc --noEmit`、`npm run build` 及全量前端守卫测试（`multi-protocol-core`、`locales-parity`、`glossary-bans`、`simmock-naming`、`no-hardcoded-cjk`、`i18n-key-usage`、`user-manual-i18n`、`user-manual-markdown`）全绿
  - [x] 中英文用户手册 24.5 节同步更新

---

## 9. 依赖、风险与拓扑交付计划

- **拓扑交付顺序**：本期仅涉及 `simmock-server` 前端（零上游 `simmock-core` 与后端 DDL 改动）：
  1. 补齐 `Asset.relative_path` 并实现纯函数工具 `protoDownload.ts`；
  2. 新增 `ProtoDownloadDialog.vue` 并在 `GrpcSpecBar.vue` 与 `TryGrpcCard.vue` 常驻接入；
  3. 同步双语 i18n 文案与中英文用户手册 24.5 节；
  4. 新增 `proto-download.test.mts` 并执行全量类型检查、构建与守卫测试。
- **已知风险与缓解措施**：
  - 若项目存在超过 200 个 API，关联接口摘要可能仅覆盖前 200 条（不遗漏任何 `.proto` 资产文件本身，后端 `list_assets` 已全量返回项目资产）。
- **待决问题（Open Questions）**：无。
