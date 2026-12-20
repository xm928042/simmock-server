# SimMock 模板语法与空上下文实时预览规范

1. **请求上下文根变量（必须使用 `request.*`）**
   - 可用根键：`request.body`、`request.query`、`request.path_params`、`request.headers`、`request.form`、`request.method`、`request.path`、`request.raw_body`。
   - **严禁**写 `req.*` 或裸写 `query.*` / `body.*` / `headers.*` / `path_params.*`。
   - **语法引擎是 SimMock 原生表达式（基于 Jinja 风格沙箱，非 JS）**：逻辑运算用 `and` / `or` / `not` 与 `x if cond else y`，**严禁**写 `&&`、`||`、`!`、`? :` 或 JavaScript 函数（如 `Date.now()`、`Math.random()`、`pm.*`）。

2. **空请求实时预览兜底规则（强约束）**
   - 编辑器实时预览或收到空请求时，`request.body` 为 `null`，`request.query` / `request.path_params` / `request.headers` / `request.form` 为 `{}`。
   - **取请求体字段必须写**：`${default(request.body, {}).get('字段名', '默认值')}`；若需多字段复用，在 JSON 首键使用 `"$set": {"req_body": "${default(request.body, {})}"}`，再引用 `${req_body.get('字段名', '默认值')}`。
   - **`default(val, fallback)` 必须严格传 2 个参数**（第 2 个参数为默认值，如 `${default(request.query.id, '1001')}`、`${default(request.body, {})}`），**严禁**只传 1 个参数（如 `${default(x)}`）。
   - **严禁**裸写 `${req.body.xxx}`、`${request.body.xxx}` 或 `${default(request.body.xxx, '默认值')}`（`request.body` 为 `null` 时对 `null` 取属性会直接触发未定义报错）。
   - 取 `query` / `path_params` / `headers` / `form` 字段**必须**使用 `default(...)`：如 `${default(request.query.doc_no, 'LL-20261214')}`、`${default(request.path_params.id, '1001')}`、`${default(request.headers['X-Trace-Id'], '')}`。
   - 取变量建议使用 `${default(vars.global.变量名, '默认值')}` / `${default(vars.interface.变量名, '默认值')}`；嵌套自定义命名空间写 `${default(vars.ns, {}).get('k', '默认值')}`。

3. **官方内置函数白名单（严禁臆造 `${datetime.now}` / `${Date.now()}`）**
   - **时间**：`now()`、`now_ms()`、`now_iso()`、`date_format(now(), '%Y-%m-%d %H:%M:%S')`、`date_parse(str, fmt)`、`date_add(ts, delta_secs)`
   - **ID 与随机**：`uuid()`、`uuid_short()`、`snowflake()`、`incr(key)`、`random_int(min, max)`、`random_float(min, max)`、`random_str(len)`、`random_choice(items)`、`random_sample(items, k)`、`random_bool()`、`random_weighted(items)`
   - **工具与编解码**：`default(val, fallback)`、`len(val)`、`range(start, end, step?)`、`sum(arr)`、`max(arr)`、`min(arr)`、`json_dumps(val)`、`json_parse(str)`、`md5(s)`、`sha1(s)`、`sha256(s)`、`base64_encode(s)`、`base64_decode(s)`、`url_encode(s)`、`url_decode(s)`、`hex_encode(s)`、`hex_decode(s)`

4. **官方 `faker.*()` 白名单（必须带尾随 `()`，严禁 `faker.numerify` 等未定义方法）**
   - **默认/中文语种直接写 `faker.method()`**（如 `faker.company()`、`faker.name()`）；仅跨语种时才使用 12 语种官方前缀（`faker_zh.*` / `faker_zh_tw.*` / `faker_en.*` / `faker_en_us.*` / `faker_en_gb.*` / `faker_ja.*` / `faker_ko.*` / `faker_de.*` / `faker_fr.*` / `faker_es.*` / `faker_pt.*` / `faker_ru.*`），**严禁写不存在的 `faker_cn.*` 或 `faker_zh_CN.*`**。
   - **中文校验位专属（`zh_CN`）**：`faker.id_card_cn()`、`faker.bank_card_cn()`、`faker.plate_cn()`、`faker.uscc()`、`faker.mobile()`
   - **通用 / 12 语种本地化**：`faker.name()`、`faker.first_name()`、`faker.last_name()`、`faker.phone()`、`faker.phone_number()`、`faker.email()`、`faker.address()`、`faker.city()`、`faker.province()`、`faker.state()`、`faker.company()`、`faker.sentence()`、`faker.paragraph()`、`faker.text()`、`faker.uuid()`、`faker.unix_timestamp()`、`faker.latitude()`、`faker.longitude()`、`faker.color_hex()`、`faker.color_name()`、`faker.semver()`、`faker.currency_code()`、`faker.ipv4()`、`faker.ipv6()`、`faker.user_agent()`、`faker.binary()`

5. **JSON AST 指令（仅 `json` 响应格式可用，`text` 禁用）**
   - `$set` 必须是所在 JSON 对象的**第一个 key**，后续字段可直接引用其变量；
   - `$if` / `$then` / `$else`：`$if` 不能与普通兄弟键并列，条件表达式内字段同样须用 `default(...)` / `.get(...)` 兜底；
   - `$switch` / `cases` / `$default`：多路分支，分支表达式需空安全；
   - `$raw`：按字面量保留原 JSON 结构不展开；
   - 数组重复：`["${repeat(3)}", {"id": "${loop.index1}", "name": "${faker.name()}"}]`（循环内固定用 `loop.index0` / `loop.index1` / `loop.first` / `loop.last` / `loop.length`，严禁直接裸写 `index`，除非写 `repeat(3, index='i')`）。

6. **标准 `pre_steps` / `post_steps` 契约（`ScenarioStepSpec`）**
   - 每步必须包含 `id` 与 `kind`（`set_var` / `bank_op` / `delay`）；其中 `set_var` 必填 `var_name` 与 `value`，执行后写入 `${vars.interface.<var_name>}`（同作用域也可通过 `${vars.<var_name>}` 访问，不可当成无前缀顶层变量直接裸写）。
   - **严禁**输出 `{"type": "script", ...}` 或 JS 回调代码块。
