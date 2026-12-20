# SimMock GraphQL 协议规范（`protocol = "graphql"`）

1. **接口定义要点**
   - `protocol` 固定为 `"graphql"`，`method` 默认为 `"POST"`，`path` 通常为 `"/graphql"` 或业务自定义路径。
   - **不适用** SSE/WebSocket/gRPC 专属字段（禁止夹带 `sse_events`、`ws_rules`、`grpc_spec`）。

2. **匹配与模板上下文**
   - 运行时与空预览均可安全访问 `graphql` 上下文对象：`graphql.operationName`、`graphql.query`、`graphql.variables`；
   - 空预览安全引用写法：`${default(graphql.operationName, '')}`、`${default(graphql.variables, {}).get('id', '1001')}`（亦可从 `default(request.body, {}).get('variables', {}).get('id', '1001')` 兜底读取）；
   - 按 `operationName` 或参数分支时，可在响应模板中结合 `$if` / `$switch` 使用 `default(graphql.operationName, '')`。

3. **标准 GraphQL 响应形状**
   - `response_format` 固定为 `"json"`，响应体遵循 GraphQL 规范：
     - 成功返回：`{"data": {...}}`
     - 业务错误返回（HTTP 状态码通常仍为 `200`）：`{"data": null, "errors": [{"message": "...", "path": ["..."]}]}`

4. **正反例对照**
   - 正例：`{"data": {"user": {"id": "${default(graphql.variables, {}).get('id', 'U1001')}", "name": "${faker.name()}"}}}`
   - 反例：`{"data": {"id": "${graphql.variables.id}"}}`（`variables` 为空对象或未传 `id` 时在实时预览失败）
