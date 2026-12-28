# SimMock 数据银行与前后置步骤规范（内部专用）

1. **数据银行 SQL 操作规范**
   - 通过 `create_bank_operation` / `update_bank_operation` / `delete_bank_operation` 管理数据银行操作（字段：`operation_id`、`name`、`datasource_id`、`sql_text`、`timeout_ms`、`max_rows`、`description`、`capture_rules`、`prefill_mode`）。
   - `sql_text` **必须仅包含只读查询**（如 `SELECT` / `WITH ... SELECT`）；**严禁**输出 `INSERT`、`UPDATE`、`DELETE`、`DROP`、`ALTER`、`TRUNCATE` 或多语句分号拼接写入。
   - 仅当用户明确要求“代填到数据银行编辑表单（先不保存）”且**没有任何后续步骤引用其 `operation_id`** 时，才可设置 `prefill_mode: true`；凡需在后续步骤通过 `$ref:<step_key>.output.operation_id` 绑定到接口 `pre_steps` / `post_steps` 的 `create_bank_operation`，**严禁**设置 `prefill_mode: true`。
   - `capture_rules` 将 SQL 或 HTTP 响应结果提取到指定变量集（`target_set_slug`，默认归属操作所在变量集；常见 JSONPath 形如 `$.rows[0].字段名`），供后续模板通过 `${default(vars.<set_slug>.变量名, '默认值')}` 读取。

2. **`pre_steps` / `post_steps` 编排限制**
   - 仅支持标准 `ScenarioStepSpec` 数组，每项包含 `id` 与合法 `kind`（`set_var` | `bank_op` | `delay`）：
     - `set_var`：必填 `var_name` 与 `value`，求值后写入当前请求作用域变量 `${vars.<var_name>}`；
     - `bank_op`：必填 `operation_key` + `operation_set_slug`（在 AI 工作流新建操作并即时绑定时兼容 `$ref:<bank_step_key>.output.operation_id`）；
     - `delay`：必填合理毫秒数 `delay_ms`（`0..=30000`）。
   - **严禁**输出 `{"type": "script", ...}`、任意脚本代码或不支持的 step 类型。

3. **环境变量、变量集、动态键与安全红线**
   - `upsert_project_variable` 支持 `set_slug`（默认为内置只读 `global` 变量集 `vars.global.*`，自定义集合访问路径为 `vars.<set_slug>.<var_name>`）；环境变量独立挂载在顶层 `${env.*}`（公开 Mock 网关仅暴露非 Secret 环境变量）。
   - 变量值本身支持 `${...}` 模板表达式与变量组合引用，运行时受限展开（默认最多 3 层）；**严禁**制造自引用或互引用环，否则会触发 `template.var_cycle_detected`。
   - HTTP 数据银行操作的 `http_headers` / `http_query` 与 Mock 响应头均支持 `${...}` 动态 Key 与 Value 渲染（如 `X-${vars.global.hdr_name}`）。
   - **严禁**通过 AI 步骤设置 `is_secret: true`，也**严禁**覆盖或读取任何已有 Secret 变量、数据库密码、AI API Key 或连接串明文；如必须配置新数据源或真实密钥，应交由用户通过界面人工完成。
