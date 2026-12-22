# SimMock SSE 流式事件协议规范（`protocol = "sse"`）

1. **接口与响应示例核心字段**
   - 接口定义：`protocol` 固定为 `"sse"`，`method` 通常为 `"GET"` 或 `"POST"`；**禁止**混用 `ws_rules` 或 `grpc_spec`。
   - 响应示例通过 `sse_events` 数组配置多帧推送序列（即使生成整段模板 JSON，也须符合 `sse_events` 帧结构）。

2. **`sse_events` 帧结构与硬约束**
   - 数组每项为 JSON 对象：`{"event": "<事件名>", "id": "<可选帧ID>", "delay_ms": 0, "data": "<字符串载荷>"}`。
   - `delay_ms`：必填或默认整数，必须满足 **`0 <= delay_ms <= 30000`**（单位毫秒，超过 30 秒会直接被校验拒绝）。
   - `data`：**必须是字符串**（若业务需推 JSON 对象，请序列化为字符串或在引号内书写 JSON 文本），支持 `${...}` 模板表达式与空请求兜底（如 `${default(request.body, {}).get('prompt', '默认问题')}`）。
   - 若最后需要流结束标记，显式追加结束帧（如 `{"event": "done", "id": "end", "delay_ms": 50, "data": "[DONE]"}`）。
   - **断线自动续推**：请求携带 `Last-Event-ID` 头时（大小写不敏感），网关自动反向定位匹配的帧 `id` 并从下一帧续推；被跳过帧不等待 `delay_ms`、不渲染模板；命中尾帧返回 `200 OK` 空流；未命中（过期/未知 ID）优雅降级为从头全量推送。

3. **正反例对照**
   - 正例：
     ```json
     [
       {"event": "thinking", "id": "1", "delay_ms": 100, "data": "{\"step\":\"正在分析：${default(request.body, {}).get('query', '订单')}\"}"},
       {"event": "message", "id": "2", "delay_ms": 120, "data": "{\"delta\":\"已完成检索\"}"},
       {"event": "done", "id": "3", "delay_ms": 50, "data": "[DONE]"}
     ]
     ```
   - 反例：`{"event": "delta", "delay_ms": 45000, "data": {"text": "hi"}}`（违规：`delay_ms` 超出 `30000`，且 `data` 为对象而非字符串）。
