# SimMock gRPC 协议规范（`protocol = "grpc"`）

1. **接口与 `grpc_spec` 必填契约**
   - `protocol` 固定为 `"grpc"`，`method` 通常为 `"POST"`，建议 `path` 与服务方法保持语义一致（例如 `"/InventoryService/Deduct"`）。
   - **必须提供 `grpc_spec` 对象**，包含：
     - `service`：服务名（如 `"inventory.InventoryService"`）；
     - `method_name`：RPC 方法名（如 `"Deduct"`）；
     - `call_type`：仅允许 **`unary`** | **`server_streaming`** | **`client_streaming`** | **`bidi_streaming`**；
     - `proto_asset_key`：已登记在资源库中的 `.proto` 契约资产 key。
   - **禁止**在 gRPC 示例中混入 `sse_events` 或 `ws_rules`。

2. **响应模板写法**
   - `response_format` 使用 `"json"`，以 JSON 映射表示 Protobuf 响应消息字段（SimMock 会按 `.proto` 定义编码/回传）。
   - 若引用入参字段，空预览时按请求体兜底写法引用：`${default(request.body, {}).get('sku_id', 'SKU-1001')}`，避免裸写 `${request.body.sku_id}`。

3. **`.proto` 资产前置边界**
   - 若环境中尚未上传或登记对应的 `.proto` 资产，切勿编造虚假的 `proto_asset_key` UUID 或路径，应先引导用户上传 `.proto` 后再绑定真实 `proto_asset_key`。
