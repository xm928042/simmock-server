# i18n 术语表

设计 §9 要求本文件存在，且 locale key 与用户手册共用同一套译名。
**它此前从未被创建** —— 2026-10-29 审计时才发现只有设计文档里的表格，
没有可执行文件，于是「接口 / 响应模板（旧称 Stub） / Response Template」在英文目录里各译各的。

## 用法

- 改 `src/locales/en/*.ts` 或用户手册英文版时，下表左侧的中文概念必须用右侧英文。
- 拿不准时先 grep 本表关键词，看仓库里已有的写法，不要自创。
- 新增概念请先加进本表再写文案（否则下一个人又会自创一个译名）。

## 核心术语

| 中文 | English | 备注 |
|---|---|---|
| 项目 | Project | |
| 目录 | Directory | 不要用 Folder |
| 接口 | API | **不要用 endpoint 指「接口」**；endpoint 仅用于 AI 服务地址等真实 URL 概念 |
| 响应模板 | Response Template（行内可用 Template） | 正式名；旧文案里的 Stub / Response stub 为历史别名，不再新增（用户可见文案与手册已统一为「模板 / template」） |
| 匹配条件 | Match conditions | 用户可见译名以 **Match conditions** 为准（locales 10 处 / 手册 19 处，含手册自己的术语表）。**不要写 Match Rule** —— 那是我 2026-10-29 建本表时凭「匹配」二字自创的，全仓 0 处消息值用过，反而被抄进了 apiDetail / logs 的注释去指导别人 |
| 模板 | Template | |
| 模板语法 | Template Syntax | |
| 内置函数 | Built-in Function | |
| 数据银行 | Data Bank | |
| 数据源 | Data Source | 两词，中间有空格。**不要写 datasource 一词** —— 错误文案里已累积 17 处一词拼写（见下文边界情况），与 32 处正确拼写并存 |
| 操作资产 | Operation Asset | |
| 变量 | Variable | |
| 变量集合 | Variable Set | 替代已废弃的「接口变量」（变量归属 `global` 或自定义变量集） |
| 全局变量 | Global Variable | |
| 调用日志 | Call Log | |
| 调用统计 | Call Stats | |
| 审计日志 | Audit Log | |
| 变更历史 | Change History | |
| 项目负责人 | Owner | |
| 项目管理员 | Project Admin | |
| 平台管理员 | Platform Admin | |
| 成员 | Member | |
| 访客 | Viewer | |
| 路人 | Passer-by | 手册角色表用的就是这个译名；**Public Viewer 是全仓 0 处使用的自创译名**，别用 |
| 公开项目 | Public Project | |
| 试一试 | Try It | |
| 导入 / 导出 | Import / Export | |

## 已知的边界情况

- **`mock endpoint` 不是「接口」**：它指 mock 服务对外暴露的地址
  （如 `https://host/mock/abc123`），是域名词，保留 endpoint。
  判据：能否替换成 URL —— 能的就是地址，不能的就是接口。
- **`endpointUnavailable` 等错误码**指 AI 服务地址，同样保留 endpoint。

## 禁用译名（机器可读，`glossary-bans.test.mts` 读这一节）

> 本节是上面「核心术语」里散落的「不要用 X」的**唯一机器可读出处**。
> 之所以单独列一节：那三处禁令的 markdown 写法各不相同
> （`不要用 Folder` / `**不要用 endpoint 指「接口」**` / `**…别用**`），
> 想从表格里正则抽出禁用词，就得写第三份解析器 —— 那必然漂移。
> 所以禁令在这里显式写死，守卫只读这一节。
> **加一条禁用译名时，同时在这里加一行**，否则它不受任何守卫保护。

| 禁用译名 | 原因 | 正确译名 |
|---|---|---|
| Folder | 本产品用「目录」 | Directory |
| Match Rule | 2026-10-29 建表时凭「匹配」二字自创，全仓 0 处消息值用过 | Match conditions |
| Public Viewer | 自创译名，手册角色表用的是 Passer-by | Passer-by |
| datasource | glossary 裁决「数据源」为两词；错误文案里曾累积 17 处一词拼写 | Data Source |
| `@conditional` endpoint | endpoint 仅用于 mock 地址 / AI 服务地址等真实 URL | API |

**`@conditional` 前缀 = 有条件禁用**，本守卫不扫它（见下方 enumerate 说明）。
标记是显式的，不靠"括号里有没有中文"去猜 —— 我试过用中文判据，
实测它把 `datasource（一词）`（括号里只有形态标注，禁令无条件）
和 `endpoint（指「接口」时）`（括号里是条件说明）分成同一类，
错杀前者。所以宁可要一个显式前缀。

**enumerate 说明（守卫为何不逐条 grep）**：最后一行 `endpoint` 是**有条件**
禁用（指「接口」时），不能简单 grep —— `mock endpoint` / `endpointUnavailable`
必须放行，而"这个 endpoint 是不是指接口"静态上判不了（要判它能否换成 URL，
得理解句子语义）。该条由人工评审把关，守卫显式登记为"不可机械判定"并断言
它确实没被扫。故上表 **4 条无条件禁用 + 1 条有条件**，这个区分写在这里，
是为了让后来者知道「守卫没查 endpoint」不是遗漏，而是它不可机械判定。

## 守卫覆盖面（enumerate：禁令在哪些面生效，哪些面没有）

`glossary-bans.test.mts` 只扫 **`frontend/src/locales/en/` 下 .ts 的消息值**。
2026-10-29 按「一个洞有多个面」枚举过其余各面，结论如下 —— 留在这里是为了
让后来者知道哪些面**已经查过且干净**，不必重新查，也知道哪些面**没人守**：

| 面 | 状态 |
|---|---|
| `frontend/src/locales/en/*.ts` 消息值 | **有守卫**（glossary-bans） |
| 同上：key 名 | 有意不扫 —— key 必须保持驼峰（`datasourceEmpty`），改了会让后端 6 处 `key="errors.…"` 引用全部失效 |
| 同上：注释 | 有意不扫 —— 注释引用禁令是为了解释（apiDetail.ts / logs.ts 就写着"不要写 Match Rule"） |
| `frontend/src/**/*.vue` 模板硬编码英文 | 查过，0 处（文案都走 i18n） |
| 后端 `backend/app/**/*.py` | 查过，用户可见英文文案里 0 处；`Datasource` 大写 494 处**全是** Python 标识符或 `key="errors.…"` 引用，不是文案 |
| `docs/user-manual.en.md` | **无人守**（手册是独立文本，不在 locales 里）。它自己有 36 处 `datasource` 一词拼写未收敛 —— 已知欠账，见下 |

**已知欠账：手册里的 36 处 `datasource`**。用户看得见（一个词 vs 两个词），
但没有守卫管手册正文的词形，收敛它要逐句改 36 处英文且不影响任何代码，
属纯文案批处理。defer 原因：本轮重点是「让译名不再漂」的机制，
不是清历史存量；且手册改动会动 slug 周边的正文，需与 typeset 那批一起做。
