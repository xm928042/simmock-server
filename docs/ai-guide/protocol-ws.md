# SimMock WebSocket 双向规则规范（`protocol = "websocket"`）

1. **接口与规则位置**
   - 接口定义：`protocol` 固定为 `"websocket"`，`method` 通常为 `"GET"`；**禁止**混用 `sse_events` 或 `grpc_spec`。
   - 响应示例通过 `ws_rules` 三段式对象定义连接行为，包含 `on_connect`、`on_message`、`interval_push` 三个可选分区。

2. **`ws_rules` 结构与硬约束**
   - **`on_connect`**：建连后主动发送的消息数组；
   - **`on_message`**：按客户端来信匹配并自动回复的规则数组（含匹配模式与回复内容）；
   - **`interval_push`**：按固定周期持续推送的规则，其中 `interval_ms` 必须满足 **`10 <= interval_ms <= 30000`**；
   - 所有延迟字段 `reply_delay_ms` 必须满足 **`0 <= reply_delay_ms <= 30000`**；
   - **二进制帧约定**：若某条回复/推送使用 `base64:` 前缀表示二进制帧，则 `base64:` 之后的内容**必须是合法 Base64 字符串**。

3. **消息上下文与空预览兜底**
   - 回复模板可访问当前来信上下文 `message.text`、`message.payload`、`message.json` 以及握手请求 `request.query` / `request.headers`。
   - 必须使用空安全兜底：`${default(message.text, 'ping')}`、`${default(message.json, {}).get('type', 'chat')}`、`${default(request.query.token, 'guest')}`。

4. **反例提醒**
   - **严禁**把 `interval_ms` 设为 `< 10`（如 `5`）或 `> 30000`；
   - **严禁**输出无效 `base64:!!!` 二进制帧或裸写 `${message.json.action}` 不加 `default(message.json, {}).get(...)`。
