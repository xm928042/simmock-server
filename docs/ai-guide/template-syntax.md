# SimMock 模板语法与空上下文实时预览规范

1. **请求上下文根变量（必须使用 `request.*`）**
   - 可用根键：`request.body`、`request.query`、`request.path_params`、`request.headers`、`request.form`、`request.method`、`request.path`、`request.raw_body`、`request.client_ip`（共 9 个）。
   - **严禁**写 `req.*` 或裸写 `query.*` / `body.*` / `headers.*` / `path_params.*`。
   - **语法引擎是 SimMock 原生表达式（基于 Jinja 风格沙箱，非 JS）**：逻辑运算用 `and` / `or` / `not` 与 `x if cond else y`，**严禁**写 `&&`、`||`、`!`、`? :` 或 JavaScript 函数（如 `Date.now()`、`Math.random()`、`pm.*`）。

2. **空请求实时预览兜底规则（强约束）**
   - 编辑器实时预览或收到空请求时，`request.body` 为 `null`，`request.query` / `request.path_params` / `request.headers` / `request.form` 为 `{}`。
   - **取请求体字段必须写**：`${default(request.body, {}).get('字段名', '默认值')}`；若需多字段复用，在 JSON 首键使用 `"$set": {"req_body": "${default(request.body, {})}"}`，再引用 `${req_body.get('字段名', '默认值')}`。
   - **`default(val, fallback)` 必须严格传 2 个参数**（第 2 个参数为默认值，如 `${default(request.query.id, '1001')}`、`${default(request.body, {})}`），**严禁**只传 1 个参数（如 `${default(x)}`）。
   - **严禁**裸写 `${req.body.xxx}`、`${request.body.xxx}` 或 `${default(request.body.xxx, '默认值')}`（`request.body` 为 `null` 时对 `null` 取属性会直接触发未定义报错）。
   - 取 `query` / `path_params` / `headers` / `form` 字段**必须**使用 `default(...)`：如 `${default(request.query.doc_no, 'LL-20261214')}`、`${default(request.path_params.id, '1001')}`、`${default(request.headers['X-Trace-Id'], '')}`。
   - 取环境变量使用 `${default(env.变量名, '默认值')}`（公开 Mock 网关仅注入非敏感环境变量，密钥环境变量永不暴露）；取数据银行变量集建议使用 `${default(vars.global.变量名, '默认值')}` 或 `${default(vars.<set_slug>.变量名, '默认值')}`；可能缺省的自定义变量集先兜底容器：`${default(vars.ns, {}).get('k', '默认值')}`。

3. **官方内置函数白名单（严禁臆造 `${datetime.now}` / `${Date.now()}`）**
   - **时间**：`now()`、`now_ms()`、`now_iso()`、`date_format(now(), '%Y-%m-%d %H:%M:%S')`、`date_parse(str, fmt)`、`date_add(ts, delta_secs)`
   - **ID 与随机**：`uuid()`、`uuid_short()`、`snowflake()`、`incr(key)`、`random_int(min, max)`、`random_float(min, max)`、`random_str(len)`、`random_choice(items)`、`random_sample(items, k)`、`random_bool()`、`random_weighted(items)`
   - **工具与编解码**：`default(val, fallback)`、`len(val)`、`range(start, end, step?)`、`sum(arr)`、`max(arr)`、`min(arr)`、`json_dumps(val)`、`json_parse(str)`、`md5(s)`、`sha1(s)`、`sha256(s)`、`base64_encode(s)`、`base64_decode(s)`、`url_encode(s)`、`url_decode(s)`、`hex_encode(s)`、`hex_decode(s)`、`jwt_sign(payload, secret, alg?)`、`jwt_decode(token)`（`random_int(min, max)`、`random_float(min, max)` 等为**顶层内置函数**，严禁写成 `faker.random_int()`，且必填参数不可省略）

4. **官方 `faker.*()` 白名单（必须带尾随 `()`，严禁 `faker.numerify` 等未定义方法）**
   - **默认/中文语种直接写 `faker.method()`**（如 `faker.company()`、`faker.name()`）；仅跨语种时才使用 12 语种官方前缀（`faker_zh.*` / `faker_zh_tw.*` / `faker_en.*` / `faker_en_us.*` / `faker_en_gb.*` / `faker_ja.*` / `faker_ko.*` / `faker_de.*` / `faker_fr.*` / `faker_es.*` / `faker_pt.*` / `faker_ru.*`）。**前端联想会自动纠偏常见别名，但 AI 直接输出必须使用官方前缀，严禁写不存在的 `faker_cn.*`、`faker_zh_CN.*`、`faker_jp.*`、`faker_us.*`、`faker_kr.*`、`faker_tw.*`、`faker_uk.*`、`faker_br.*`**。
   - **中文校验位专属（`zh_CN`）**：`faker.id_card_cn()`、`faker.bank_card_cn()`、`faker.plate_cn()`、`faker.uscc()`、`faker.mobile()`
   - **通用 / 12 语种本地化（共 33 个方法）**：`faker.name()`、`faker.first_name()`、`faker.last_name()`、`faker.phone()`、`faker.phone_number()`、`faker.email()`、`faker.address()`、`faker.city()`、`faker.province()`、`faker.state()`、`faker.company()`、`faker.sentence()`、`faker.paragraph()`、`faker.text()`、`faker.uuid()`、`faker.unix_timestamp()`、`faker.latitude()`、`faker.longitude()`、`faker.color_hex()`、`faker.color_name()`、`faker.file_ext()`、`faker.semver()`、`faker.currency_code()`、`faker.language_tag()`、`faker.ipv4()`、`faker.ipv6()`、`faker.user_agent()`、`faker.binary()`

5. **JSON AST 指令与动态键（仅 `json` 响应格式可用，`text` 禁用）**
   - 全部 7 个合法指令：`$set`、`$if`、`$then`、`$else`、`$switch`、`$default`、`$raw`；
   - `$set` 必须是所在 JSON 对象的**第一个 key**，后续字段可直接引用其变量；
   - `$if` / `$then` / `$else`：`$if` 不能与普通兄弟键并列，条件表达式内字段同样须用 `default(...)` / `.get(...)` 兜底；
   - `$switch` / `cases` / `$default`：对象映射语法 `{ "$switch": "<expr>", "cases": { "<k>": <node> }, "$default": <node> }`（严禁写成数组）；
   - `$raw`：按字面量保留原 JSON 结构不展开；
   - **动态 JSON 对象键**：对象键支持 `"${...}"` 动态渲染（豁免 `template.unknown_directive`），字面量 `"${...}"` 需转义为 `"$${...}"`；
   - **变量值受限展开**：数据银行变量值支持 `${...}` 组合引用（运行时最多展开 3 层，自引用/互引用环报错 `template.var_cycle_detected`）；
   - 数组重复：`["${repeat(3)}", {"id": "${loop.index1}", "name": "${faker.name()}"}]`（循环内固定用 `loop.index0` / `loop.index1` / `loop.first` / `loop.last` / `loop.length`，严禁直接裸写 `index`，除非写 `repeat(3, index='i')`）。

6. **标准 `pre_steps` / `post_steps` 契约（`ScenarioStepSpec`）**
   - 每步必须包含 `id` 与 `kind`（`set_var` / `bank_op` / `delay`）；其中 `set_var` 必填 `var_name` 与 `value`，执行后写入当前请求变量 `${vars.<var_name>}`（不可当成无前缀顶层变量直接裸写）。
   - **严禁**输出 `{"type": "script", ...}` 或 JS 回调代码块。

7. **按场景的能力可用边界**
   - **匹配条件**：支持 `${vars.global.*}` / `${vars.<set_slug>.*}`、当前入站请求 `${request.*}`（可做跨字段签名比对，如 `${md5(request.body.id + vars.global.secret)}`）及确定性内置函数；`${env.*}` 仅用于模板、响应头与操作输入（不在匹配条件中解析）；不支持随机函数、`faker.*` 与 `http_*`。
   - **主动发请求 / 试一试**：无入站 `request.*` 上下文（仅支持 `vars.*`、内置函数、`faker.*` 与 `http_*`）。
   - **接口前后置步骤**：支持 `request.*`、变量、函数与 `faker.*`，不支持 `http_*`。
   - **独立数据银行变量/步骤与压测主循环**：不支持 `request.*` 与 `http_*`。
