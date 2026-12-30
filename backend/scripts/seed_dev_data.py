#!/usr/bin/env python3
"""SimMock Server 开发环境测试数据与 AI 助手配置脚本。

只操作本机 dev 环境（API http://127.0.0.1:8000 + Docker PostgreSQL simmock-pg-dev）。
幂等：按自然键查找已存在的数据并跳过；--fresh 才会删除并重建 demo 项目。

用法：
    python3 backend/scripts/seed_dev_data.py                 # 全量执行
    python3 backend/scripts/seed_dev_data.py --stage preflight
    python3 backend/scripts/seed_dev_data.py --fresh         # 删除 demo 项目后重建
    python3 backend/scripts/seed_dev_data.py --verify-only   # 只做断言验证

注意：AI 助手默认接本机代理 http://127.0.0.1:3425/v1（无需 key）。
代理未运行时 AI stage 会明确失败，不会误报成功。
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

DEFAULT_BASE_URL = "http://127.0.0.1:8000"
DEFAULT_ADMIN_USER = "admin"
DEFAULT_ADMIN_PASSWORD = "SimMockDev!2026"
DEFAULT_DEMO_DB_CONTAINER = "simmock-pg-dev"
DEFAULT_DEMO_DB_NAME = "simmock_demo_bank"
DEFAULT_DEMO_DB_PORT = 15433
DEFAULT_DEMO_DB_USER = "simmock"
DEFAULT_DEMO_DB_PASSWORD = "simmock_dev"
DEFAULT_AI_BASE_URL = "http://127.0.0.1:3425/v1"
DEFAULT_AI_MODEL = "workbuddy-cn/cn:deepseek-v4.1-flash"

STAGE_ORDER = [
    "preflight",
    "demo-db",
    "users",
    "projects",
    "content",
    "bank",
    "project-b",
    "traffic",
    "ai",
    "verify",
]


class Api:
    """Thin JSON client for the SimMock management API."""

    def __init__(self, base_url: str, timeout: float = 30.0) -> None:
        self.base_url = base_url.rstrip("/")
        self.timeout = timeout

    def request(
        self,
        method: str,
        path: str,
        json_body: object | None = None,
        expected: tuple[int, ...] = (200, 201),
        token: str | None = None,
    ) -> object:
        data = None
        headers = {"Accept": "application/json"}
        if json_body is not None:
            data = json.dumps(json_body).encode("utf-8")
            headers["Content-Type"] = "application/json"
        if token:
            headers["Authorization"] = f"Bearer {token}"

        req = urllib.request.Request(
            self.base_url + path, data=data, headers=headers, method=method
        )
        try:
            with urllib.request.urlopen(req, timeout=self.timeout) as resp:
                status = resp.status
                raw = resp.read().decode("utf-8", "replace")
        except urllib.error.HTTPError as err:
            status = err.code
            raw = err.read().decode("utf-8", "replace")

        if status not in expected:
            raise RuntimeError(
                f"{method} {path} -> HTTP {status}: {raw[:500]}"
            )
        if not raw:
            return None
        try:
            return json.loads(raw)
        except json.JSONDecodeError:
            return raw

    def login(self, username: str, password: str) -> str:
        payload = self.request(
            "POST",
            "/api/auth/login",
            {"username": username, "password": password},
            expected=(200,),
        )
        assert isinstance(payload, dict), "login response must be an object"
        return payload["access_token"]


def stage_preflight(api: Api, args: argparse.Namespace) -> str:
    """Verify backend readiness and return the admin JWT."""
    api.request("GET", "/api/health/ready", expected=(200,))
    token = api.login(args.admin_user, args.admin_password)
    return token


DEMO_SCHEMA_SQL = r"""
DROP TABLE IF EXISTS orders;
DROP TABLE IF EXISTS products;
DROP TABLE IF EXISTS customers;

CREATE TABLE customers (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    city TEXT NOT NULL,
    vip BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE products (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    price NUMERIC(10, 2) NOT NULL,
    category TEXT NOT NULL,
    stock INTEGER NOT NULL
);

CREATE TABLE orders (
    id SERIAL PRIMARY KEY,
    customer_id INTEGER NOT NULL REFERENCES customers(id),
    order_no TEXT NOT NULL UNIQUE,
    amount NUMERIC(10, 2) NOT NULL,
    status TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

INSERT INTO customers (id, name, city, vip) VALUES
    (1, '张伟', '上海', TRUE),
    (2, '李娜', '北京', FALSE),
    (3, '王强', '深圳', TRUE),
    (4, '刘洋', '杭州', FALSE),
    (5, '陈静', '广州', TRUE),
    (6, '杨磊', '成都', FALSE),
    (7, '赵敏', '南京', FALSE),
    (8, '周杰', '武汉', TRUE),
    (9, '吴婷', '西安', FALSE),
    (10, '徐涛', '苏州', FALSE),
    (11, '孙丽', '重庆', TRUE),
    (12, '马超', '天津', FALSE);

INSERT INTO products (id, name, price, category, stock) VALUES
    (1001, '智能手机 Pro', 4999.00, 'electronics', 120),
    (1002, '无线耳机', 399.00, 'electronics', 300),
    (1003, '机械键盘', 699.00, 'electronics', 85),
    (1004, '咖啡豆礼盒', 168.00, 'grocery', 500),
    (1005, '空气炸锅', 599.00, 'appliance', 60),
    (1006, '跑步鞋', 429.00, 'sports', 210),
    (1007, '保温杯', 129.00, 'home', 800),
    (1008, '护手霜套装', 89.00, 'beauty', 350),
    (1009, '儿童绘本', 59.00, 'books', 640),
    (1010, '蓝牙音箱', 299.00, 'electronics', 180),
    (1011, '瑜伽垫', 149.00, 'sports', 260),
    (1012, '桌面台灯', 219.00, 'home', 95);

INSERT INTO orders (customer_id, order_no, amount, status, created_at) VALUES
    (1, 'ORD-20261201', 4999.00, 'PAID', NOW() - INTERVAL '13 days'),
    (2, 'ORD-20261202', 399.00, 'SHIPPED', NOW() - INTERVAL '12 days'),
    (3, 'ORD-20261203', 699.00, 'PAID', NOW() - INTERVAL '11 days'),
    (4, 'ORD-20261204', 168.00, 'COMPLETED', NOW() - INTERVAL '10 days'),
    (5, 'ORD-20261205', 599.00, 'PAID', NOW() - INTERVAL '9 days'),
    (6, 'ORD-20261206', 429.00, 'SHIPPED', NOW() - INTERVAL '8 days'),
    (7, 'ORD-20261207', 129.00, 'COMPLETED', NOW() - INTERVAL '7 days'),
    (8, 'ORD-20261208', 89.00, 'PAID', NOW() - INTERVAL '6 days'),
    (9, 'ORD-20261209', 59.00, 'CANCELLED', NOW() - INTERVAL '5 days'),
    (10, 'ORD-20261210', 299.00, 'PAID', NOW() - INTERVAL '4 days'),
    (11, 'ORD-20261211', 149.00, 'SHIPPED', NOW() - INTERVAL '3 days'),
    (12, 'ORD-20261212', 219.00, 'PAID', NOW() - INTERVAL '2 days');
"""


def run_psql(container: str, user: str, database: str, sql: str) -> str:
    """Run SQL through docker exec psql and return stdout."""
    proc = subprocess.run(
        [
            "docker",
            "exec",
            "-i",
            container,
            "psql",
            "-U",
            user,
            "-d",
            database,
            "-v",
            "ON_ERROR_STOP=1",
            "-tA",
        ],
        input=sql,
        text=True,
        capture_output=True,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"psql failed ({container}/{database}): {proc.stderr.strip()[:800]}"
        )
    return proc.stdout


def stage_demo_db(api: Api, token: str, args: argparse.Namespace) -> None:
    """Create the demo PostgreSQL database with sample tables and rows."""
    del api, token
    if args.demo_db_name != DEFAULT_DEMO_DB_NAME and not args.force_demo_db:
        raise RuntimeError(
            "拒绝在非 demo 库执行 DROP/CREATE："
            f"--demo-db-name={args.demo_db_name}；如确认请加 --force-demo-db"
        )
    exists = run_psql(
        args.demo_db_container,
        args.demo_db_user,
        "postgres",
        f"SELECT 1 FROM pg_database WHERE datname = '{args.demo_db_name}';",
    ).strip()
    if not exists:
        quoted = '"' + args.demo_db_name.replace('"', '""') + '"'
        run_psql(
            args.demo_db_container,
            args.demo_db_user,
            "postgres",
            f"CREATE DATABASE {quoted};",
        )
    run_psql(
        args.demo_db_container,
        args.demo_db_user,
        args.demo_db_name,
        DEMO_SCHEMA_SQL,
    )
    print("demo-db: customers=12 products=12 orders=12")


STATS = {"created": 0, "skipped": 0}

QA_PASSWORD = "SimMockQA!2026"
QA_USERS = [
    ("qa_admin", "QA 管理员", "qa_admin@example.com"),
    ("qa_member", "QA 成员", "qa_member@example.com"),
    ("qa_viewer", "QA 只读", "qa_viewer@example.com"),
]

ECOMMERCE_CODE = "ecommerce-demo"
PAYMENT_CODE = "payment-demo"


def _bump(created: bool) -> None:
    STATS["created" if created else "skipped"] += 1


def _items(api: Api, token: str, path: str) -> list[dict]:
    payload = api.request("GET", path, token=token, expected=(200,))
    if isinstance(payload, dict):
        items = payload.get("items", [])
    elif isinstance(payload, list):
        items = payload
    else:
        items = []
    return [item for item in items if isinstance(item, dict)]


def ensure_user(
    api: Api,
    token: str,
    username: str,
    password: str,
    display_name: str,
    email: str,
    is_super_admin: bool = False,
) -> dict:
    q = urllib.parse.quote(username)
    for user in _items(api, token, f"/api/users?q={q}&page_size=200"):
        if str(user.get("username", "")).lower() == username.lower():
            _bump(False)
            return user
    payload = api.request(
        "POST",
        "/api/users",
        {
            "username": username,
            "password": password,
            "display_name": display_name,
            "email": email,
            "is_super_admin": is_super_admin,
        },
        token=token,
        expected=(201,),
    )
    _bump(True)
    assert isinstance(payload, dict)
    return payload["user"]


def ensure_project(
    api: Api,
    token: str,
    code: str,
    name: str,
    description: str = "",
    **opts: object,
) -> dict:
    q = urllib.parse.quote(code)
    for project in _items(api, token, f"/api/projects?q={q}&page_size=200"):
        if project.get("code") == code:
            _bump(False)
            return project
    body = {"code": code, "name": name, "description": description}
    body.update(opts)
    payload = api.request("POST", "/api/projects", body, token=token, expected=(201,))
    _bump(True)
    assert isinstance(payload, dict)
    return payload["project"]


def delete_project_if_exists(api: Api, token: str, code: str) -> None:
    q = urllib.parse.quote(code)
    for project in _items(api, token, f"/api/projects?q={q}&page_size=200"):
        if project.get("code") == code:
            api.request(
                "DELETE",
                f"/api/projects/{project['id']}",
                token=token,
                expected=(200, 204),
            )
            print(f"deleted project {code}")


def ensure_member(api: Api, token: str, project_ref: str, user_id: str, role: str) -> dict:
    for member in _items(api, token, f"/api/projects/{project_ref}/members"):
        if str(member.get("user_id", "")) == str(user_id):
            _bump(False)
            return member
    payload = api.request(
        "POST",
        f"/api/projects/{project_ref}/members",
        {"user_id": user_id, "role": role},
        token=token,
        expected=(200, 201),
    )
    _bump(True)
    assert isinstance(payload, dict)
    return payload.get("member", payload)


def ensure_token(api: Api, token: str, project_ref: str, name: str, scopes: str) -> dict:
    for existing in _items(api, token, f"/api/projects/{project_ref}/tokens"):
        if existing.get("name") == name:
            _bump(False)
            return existing
    payload = api.request(
        "POST",
        f"/api/projects/{project_ref}/tokens",
        {"name": name, "scopes": scopes},
        token=token,
        expected=(201,),
    )
    _bump(True)
    assert isinstance(payload, dict)
    token_file = Path(__file__).resolve().parents[1] / ".local" / "seed-dev-tokens.json"
    token_file.parent.mkdir(parents=True, exist_ok=True)
    data = {}
    if token_file.exists():
        try:
            data = json.loads(token_file.read_text("utf-8"))
        except json.JSONDecodeError:
            data = {}
    data[f"{project_ref}/{name}"] = {
        "scopes": scopes,
        "plaintext_token": payload.get("plaintext_token"),
    }
    token_file.write_text(json.dumps(data, ensure_ascii=False, indent=2), "utf-8")
    return payload["token"]


def ensure_directory(
    api: Api,
    token: str,
    project_ref: str,
    path: str,
    name: str,
    parent_id: str | None = None,
    sort_order: int = 0,
) -> dict:
    for existing in _items(api, token, f"/api/projects/{project_ref}/directories"):
        if existing.get("path") == path:
            _bump(False)
            return existing
    body: dict[str, object] = {"name": name, "path": path, "sort_order": sort_order}
    if parent_id:
        body["parent_id"] = parent_id
    payload = api.request(
        "POST",
        f"/api/projects/{project_ref}/directories",
        body,
        token=token,
        expected=(201,),
    )
    _bump(True)
    assert isinstance(payload, dict)
    return payload["directory"]


def stage_users(api: Api, token: str, args: argparse.Namespace) -> None:
    del args
    for username, display_name, email in QA_USERS:
        ensure_user(api, token, username, QA_PASSWORD, display_name, email)
    print(f"users: created={STATS['created']} skipped={STATS['skipped']}")


def stage_projects(api: Api, token: str, args: argparse.Namespace) -> None:
    if args.fresh:
        for code in (ECOMMERCE_CODE, PAYMENT_CODE):
            delete_project_if_exists(api, token, code)

    ecommerce = ensure_project(
        api,
        token,
        ECOMMERCE_CODE,
        "电商平台（演示）",
        "覆盖五协议、模板与数据银行的演示项目",
        faker_locale="zh_CN",
        base_path="",
        default_port=9001,
        record_misses=True,
        cors_origins=["https://shop.example.com"],
        global_headers={"X-Global-Mock": "simmock-gw"},
    )
    payment = ensure_project(
        api,
        token,
        PAYMENT_CODE,
        "支付网关（演示）",
        "支付/退款场景演示项目",
        faker_locale="zh_CN",
        base_path="",
        default_port=9002,
        record_misses=True,
        cors_origins=["https://merchant.example.com"],
    )

    users = {
        username: ensure_user(api, token, username, QA_PASSWORD, display_name, email)
        for username, display_name, email in QA_USERS
    }
    ensure_member(api, token, ECOMMERCE_CODE, users["qa_admin"]["id"], "admin")
    ensure_member(api, token, ECOMMERCE_CODE, users["qa_member"]["id"], "member")
    ensure_member(api, token, ECOMMERCE_CODE, users["qa_viewer"]["id"], "viewer")
    ensure_member(api, token, PAYMENT_CODE, users["qa_admin"]["id"], "admin")
    ensure_member(api, token, PAYMENT_CODE, users["qa_member"]["id"], "member")

    ensure_token(api, token, ECOMMERCE_CODE, "qa-read", "read")
    ensure_token(api, token, ECOMMERCE_CODE, "qa-write", "write")
    ensure_token(api, token, PAYMENT_CODE, "merchant-write", "write")

    directories: dict[str, dict] = {}
    for path, name, parent_path, sort_order in [
        ("/users", "用户", None, 0),
        ("/orders", "订单", None, 10),
        ("/orders/refunds", "退款", "/orders", 0),
        ("/products", "商品", None, 20),
        ("/system", "系统", None, 30),
    ]:
        parent_id = directories[parent_path]["id"] if parent_path else None
        directories[path] = ensure_directory(
            api, token, ECOMMERCE_CODE, path, name, parent_id, sort_order
        )

    print(f"projects: created={STATS['created']} skipped={STATS['skipped']}")


DEMO_PROTO = r"""
syntax = "proto3";
package demo;

message HelloRequest {
  string name = 1;
}

message HelloReply {
  string message = 1;
}

service Greeter {
  rpc SayHello (HelloRequest) returns (HelloReply);
  rpc StreamHello (HelloRequest) returns (stream HelloReply);
}
"""

COMMON_PROTO = r"""
syntax = "proto3";
package demo.common;

message Money {
  string currency = 1;
  int64 units = 2;
  int32 nanos = 3;
}

message PageRequest {
  int32 page = 1;
  int32 page_size = 2;
}

message PageResponse {
  int32 page = 1;
  int32 page_size = 2;
  int32 total = 3;
}

message ErrorDetail {
  string code = 1;
  string message = 2;
}
"""

USER_SERVICE_PROTO = r"""
syntax = "proto3";
package demo.user;

message UserProfile {
  string id = 1;
  string name = 2;
  string email = 3;
  int32 age = 4;
}

message GetUserRequest {
  string id = 1;
}

message ListUsersRequest {
  int32 page = 1;
  int32 page_size = 2;
}

message ListUsersResponse {
  repeated UserProfile users = 1;
  int32 total = 2;
}

message CreateUserRequest {
  string name = 1;
  string email = 2;
}

message UpdateUserRequest {
  string id = 1;
  string name = 2;
  string email = 3;
}

message WatchUsersRequest {
  string role = 1;
}

message ResetPasswordRequest {
  string id = 1;
  string new_password = 2;
}

message UserOperationResult {
  bool ok = 1;
  string message = 2;
}

service UserService {
  rpc GetUser (GetUserRequest) returns (UserProfile);
  rpc ListUsers (ListUsersRequest) returns (ListUsersResponse);
  rpc CreateUser (CreateUserRequest) returns (UserProfile);
  rpc UpdateUser (UpdateUserRequest) returns (UserProfile);
  rpc WatchUsers (WatchUsersRequest) returns (stream UserProfile);
}

service UserAdminService {
  rpc ResetPassword (ResetPasswordRequest) returns (UserOperationResult);
  rpc DisableUser (GetUserRequest) returns (UserOperationResult);
}
"""

ORDER_SERVICE_PROTO = r"""
syntax = "proto3";
package demo.order;

import "demo/common.proto";

message OrderItem {
  string sku = 1;
  int32 quantity = 2;
  demo.common.Money unit_price = 3;
}

message Order {
  string id = 1;
  string customer_id = 2;
  repeated OrderItem items = 3;
  demo.common.Money total = 4;
  string status = 5;
}

message CreateOrderRequest {
  string customer_id = 1;
  repeated OrderItem items = 2;
}

message GetOrderRequest {
  string id = 1;
}

message ListOrdersRequest {
  demo.common.PageRequest page = 1;
  string status = 2;
}

message ListOrdersResponse {
  repeated Order orders = 1;
  demo.common.PageResponse page = 2;
}

message StreamOrderEventsRequest {
  string order_id = 1;
}

message OrderEvent {
  string order_id = 1;
  string type = 2;
  string occurred_at = 3;
}

service OrderService {
  rpc CreateOrder (CreateOrderRequest) returns (Order);
  rpc GetOrder (GetOrderRequest) returns (Order);
  rpc ListOrders (ListOrdersRequest) returns (ListOrdersResponse);
  rpc StreamOrderEvents (StreamOrderEventsRequest) returns (stream OrderEvent);
}
"""

INVOICE_PROTO = r"""
syntax = "proto3";
package billing;

import "demo/common.proto";

message InvoiceLine {
  string description = 1;
  int32 quantity = 2;
  demo.common.Money amount = 3;
}

message Invoice {
  string id = 1;
  string customer_id = 2;
  repeated InvoiceLine lines = 3;
  demo.common.Money total = 4;
  string status = 5;
}

message GetInvoiceRequest {
  string id = 1;
}

message IssueInvoiceRequest {
  string customer_id = 1;
  repeated InvoiceLine lines = 2;
}

message DownloadInvoiceRequest {
  string id = 1;
  string format = 2;
}

message InvoiceChunk {
  bytes data = 1;
  string filename = 2;
}

service InvoiceService {
  rpc GetInvoice (GetInvoiceRequest) returns (Invoice);
  rpc IssueInvoice (IssueInvoiceRequest) returns (Invoice);
  rpc DownloadInvoice (DownloadInvoiceRequest) returns (stream InvoiceChunk);
}
"""

LEDGER_PROTO = r"""
syntax = "proto3";
package billing;

import "demo/common.proto";

message GetBalanceRequest {
  string account_id = 1;
}

message Balance {
  string account_id = 1;
  demo.common.Money available = 2;
  demo.common.Money pending = 3;
}

service LedgerService {
  rpc GetBalance (GetBalanceRequest) returns (Balance);
}
"""

PING_PROTO = r"""
syntax = "proto3";
package demo.legacy;

message PingRequest {
  string echo = 1;
}

message PongReply {
  string message = 1;
}

service PingService {
  rpc Ping (PingRequest) returns (PongReply);
}
"""

# 新增 .proto 资产：覆盖下载弹窗的多文件、多 service、公共依赖与未绑定接口场景。
EXTRA_PROTO_ASSETS = [
    {
        "asset_key": "common-proto",
        "kind": "proto",
        "name": "Common Proto",
        "relative_path": "demo/common.proto",
        "filename": "common.proto",
        "content_text": COMMON_PROTO,
    },
    {
        "asset_key": "user-service-proto",
        "kind": "proto",
        "name": "User Service Proto",
        "relative_path": "demo/user/user_service.proto",
        "filename": "user_service.proto",
        "content_text": USER_SERVICE_PROTO,
    },
    {
        "asset_key": "order-service-proto",
        "kind": "proto",
        "name": "Order Service Proto",
        "relative_path": "demo/order/order_service.proto",
        "filename": "order_service.proto",
        "content_text": ORDER_SERVICE_PROTO,
    },
    {
        "asset_key": "invoice-proto",
        "kind": "proto",
        "name": "Invoice Proto",
        "relative_path": "billing/invoice.proto",
        "filename": "invoice.proto",
        "content_text": INVOICE_PROTO,
    },
    {
        "asset_key": "ledger-proto",
        "kind": "proto",
        "name": "Ledger Proto",
        "relative_path": "billing/ledger.proto",
        "filename": "ledger.proto",
        "content_text": LEDGER_PROTO,
    },
    {
        "asset_key": "ping-proto",
        "kind": "proto",
        "name": "Legacy Ping Proto",
        "relative_path": "demo/legacy/ping.proto",
        "filename": "ping.proto",
        "content_text": PING_PROTO,
    },
]

# 新增 gRPC 接口：覆盖 unary / server_streaming、多 service 裁剪与单 RPC 文件。
GRPC_DEMO_APIS = [
    {
        "sort_order": 71,
        "name": "User GetUser",
        "description": "gRPC unary: 查询单个用户",
        "proto_asset_key": "user-service-proto",
        "service": "demo.user.UserService",
        "method": "GetUser",
        "call_type": "unary",
        "example_name": "user-profile",
        "response_body": {
            "id": "${default(request.body.id, 'u-1001')}",
            "name": "${faker.name()}",
            "email": "user-${default(request.body.id, '1001')}@example.com",
            "age": "${random_int(18, 60)}",
        },
    },
    {
        "sort_order": 72,
        "name": "User ListUsers",
        "description": "gRPC unary: 分页查询用户列表",
        "proto_asset_key": "user-service-proto",
        "service": "demo.user.UserService",
        "method": "ListUsers",
        "call_type": "unary",
        "example_name": "user-list",
        "response_body": {
            "users": [
                {
                    "id": "u-1001",
                    "name": "${faker.name()}",
                    "email": "u1001@example.com",
                    "age": 28,
                },
                {
                    "id": "u-1002",
                    "name": "${faker.name()}",
                    "email": "u1002@example.com",
                    "age": 34,
                },
            ],
            "total": 2,
        },
    },
    {
        "sort_order": 73,
        "name": "User CreateUser",
        "description": "gRPC unary: 创建用户",
        "proto_asset_key": "user-service-proto",
        "service": "demo.user.UserService",
        "method": "CreateUser",
        "call_type": "unary",
        "example_name": "user-created",
        "response_body": {
            "id": "${uuid()}",
            "name": "${default(request.body.name, '新用户')}",
            "email": "${default(request.body.email, 'new@example.com')}",
            "age": 25,
        },
    },
    {
        "sort_order": 74,
        "name": "User UpdateUser",
        "description": "gRPC unary: 更新用户资料",
        "proto_asset_key": "user-service-proto",
        "service": "demo.user.UserService",
        "method": "UpdateUser",
        "call_type": "unary",
        "example_name": "user-updated",
        "response_body": {
            "id": "${default(request.body.id, 'u-1001')}",
            "name": "${default(request.body.name, '测试用户')}",
            "email": "${default(request.body.email, 'u1001@example.com')}",
            "age": 29,
        },
    },
    {
        "sort_order": 75,
        "name": "User WatchUsers",
        "description": "gRPC server streaming: 订阅用户变更",
        "proto_asset_key": "user-service-proto",
        "service": "demo.user.UserService",
        "method": "WatchUsers",
        "call_type": "server_streaming",
        "example_name": "watch-users",
        "response_body": [
            {
                "id": "u-1001",
                "name": "${faker.name()}",
                "email": "u1001@example.com",
                "age": 28,
            },
            {
                "id": "u-1003",
                "name": "${faker.name()}",
                "email": "u1003@example.com",
                "age": 31,
            },
        ],
    },
    {
        "sort_order": 76,
        "name": "UserAdmin ResetPassword",
        "description": "gRPC unary: 管理端重置密码（同文件第二个 service）",
        "proto_asset_key": "user-service-proto",
        "service": "demo.user.UserAdminService",
        "method": "ResetPassword",
        "call_type": "unary",
        "example_name": "reset-password",
        "response_body": {
            "ok": True,
            "message": "password reset for ${default(request.body.id, 'u-1001')}",
        },
    },
    {
        "sort_order": 77,
        "name": "UserAdmin DisableUser",
        "description": "gRPC unary: 管理端禁用用户（同文件第二个 service）",
        "proto_asset_key": "user-service-proto",
        "service": "demo.user.UserAdminService",
        "method": "DisableUser",
        "call_type": "unary",
        "example_name": "disable-user",
        "response_body": {
            "ok": True,
            "message": "user ${default(request.body.id, 'u-1001')} disabled",
        },
    },
    {
        "sort_order": 81,
        "name": "Order CreateOrder",
        "description": "gRPC unary: 创建订单（依赖 demo/common.proto）",
        "proto_asset_key": "order-service-proto",
        "service": "demo.order.OrderService",
        "method": "CreateOrder",
        "call_type": "unary",
        "example_name": "order-created",
        "response_body": {
            "id": "${uuid()}",
            "customerId": "${default(request.body.customerId, 'c-1001')}",
            "items": [
                {
                    "sku": "A001",
                    "quantity": 1,
                    "unitPrice": {"currency": "CNY", "units": 399, "nanos": 0},
                }
            ],
            "total": {"currency": "CNY", "units": 399, "nanos": 0},
            "status": "created",
        },
    },
    {
        "sort_order": 82,
        "name": "Order GetOrder",
        "description": "gRPC unary: 查询订单",
        "proto_asset_key": "order-service-proto",
        "service": "demo.order.OrderService",
        "method": "GetOrder",
        "call_type": "unary",
        "example_name": "order-detail",
        "response_body": {
            "id": "${default(request.body.id, 'o-1001')}",
            "customerId": "c-1001",
            "items": [
                {
                    "sku": "A001",
                    "quantity": 2,
                    "unitPrice": {"currency": "CNY", "units": 399, "nanos": 0},
                }
            ],
            "total": {"currency": "CNY", "units": 798, "nanos": 0},
            "status": "paid",
        },
    },
    {
        "sort_order": 83,
        "name": "Order ListOrders",
        "description": "gRPC unary: 分页查询订单",
        "proto_asset_key": "order-service-proto",
        "service": "demo.order.OrderService",
        "method": "ListOrders",
        "call_type": "unary",
        "example_name": "order-list",
        "response_body": {
            "orders": [
                {
                    "id": "o-1001",
                    "customerId": "c-1001",
                    "items": [
                        {
                            "sku": "A001",
                            "quantity": 1,
                            "unitPrice": {"currency": "CNY", "units": 399, "nanos": 0},
                        }
                    ],
                    "total": {"currency": "CNY", "units": 399, "nanos": 0},
                    "status": "paid",
                },
                {
                    "id": "o-1002",
                    "customerId": "c-1002",
                    "items": [],
                    "total": {"currency": "CNY", "units": 0, "nanos": 0},
                    "status": "created",
                },
            ],
            "page": {"page": 1, "pageSize": 20, "total": 2},
        },
    },
    {
        "sort_order": 84,
        "name": "Order StreamOrderEvents",
        "description": "gRPC server streaming: 订阅订单事件",
        "proto_asset_key": "order-service-proto",
        "service": "demo.order.OrderService",
        "method": "StreamOrderEvents",
        "call_type": "server_streaming",
        "example_name": "order-events",
        "response_body": [
            {
                "orderId": "${default(request.body.orderId, 'o-1001')}",
                "type": "created",
                "occurredAt": "${now_iso()}",
            },
            {
                "orderId": "${default(request.body.orderId, 'o-1001')}",
                "type": "paid",
                "occurredAt": "${now_iso()}",
            },
        ],
    },
    {
        "sort_order": 85,
        "name": "Invoice GetInvoice",
        "description": "gRPC unary: 查询发票（billing 命名空间）",
        "proto_asset_key": "invoice-proto",
        "service": "billing.InvoiceService",
        "method": "GetInvoice",
        "call_type": "unary",
        "example_name": "invoice-detail",
        "response_body": {
            "id": "${default(request.body.id, 'inv-1001')}",
            "customerId": "c-1001",
            "lines": [
                {
                    "description": "无线耳机",
                    "quantity": 1,
                    "amount": {"currency": "CNY", "units": 399, "nanos": 0},
                }
            ],
            "total": {"currency": "CNY", "units": 399, "nanos": 0},
            "status": "issued",
        },
    },
    {
        "sort_order": 86,
        "name": "Invoice IssueInvoice",
        "description": "gRPC unary: 开具发票",
        "proto_asset_key": "invoice-proto",
        "service": "billing.InvoiceService",
        "method": "IssueInvoice",
        "call_type": "unary",
        "example_name": "invoice-issued",
        "response_body": {
            "id": "${uuid()}",
            "customerId": "${default(request.body.customerId, 'c-1001')}",
            "lines": [
                {
                    "description": "机械键盘",
                    "quantity": 1,
                    "amount": {"currency": "CNY", "units": 699, "nanos": 0},
                }
            ],
            "total": {"currency": "CNY", "units": 699, "nanos": 0},
            "status": "issued",
        },
    },
    {
        "sort_order": 87,
        "name": "Invoice DownloadInvoice",
        "description": "gRPC server streaming: 分块下载发票",
        "proto_asset_key": "invoice-proto",
        "service": "billing.InvoiceService",
        "method": "DownloadInvoice",
        "call_type": "server_streaming",
        "example_name": "invoice-chunks",
        "response_body": [
            {
                "data": "c2FtcGxlLWludm9pY2U=",
                "filename": "${default(request.body.id, 'inv-1001')}.pdf",
            },
            {
                "data": "c2FtcGxlLWludm9pY2U=",
                "filename": "${default(request.body.id, 'inv-1001')}.pdf",
            },
        ],
    },
    {
        "sort_order": 88,
        "name": "Ledger GetBalance",
        "description": "gRPC unary: 查询账户余额（单 RPC 文件）",
        "proto_asset_key": "ledger-proto",
        "service": "billing.LedgerService",
        "method": "GetBalance",
        "call_type": "unary",
        "example_name": "account-balance",
        "response_body": {
            "accountId": "${default(request.body.accountId, 'acc-1001')}",
            "available": {"currency": "CNY", "units": 1000, "nanos": 0},
            "pending": {"currency": "CNY", "units": 50, "nanos": 500000000},
        },
    },
]

CSV_DATASET = """sku,name,price,category
A001,无线耳机,399,electronics
A002,机械键盘,699,electronics
A003,咖啡豆礼盒,168,grocery
A004,空气炸锅,599,appliance
"""


def json_tpl(obj: object) -> str:
    return json.dumps(obj, ensure_ascii=False)


def ensure_asset(api: Api, token: str, project_ref: str, payload: dict) -> dict:
    for asset in _items(api, token, f"/api/projects/{project_ref}/assets"):
        if asset.get("asset_key") == payload["asset_key"]:
            _bump(False)
            return asset
    res = api.request(
        "POST", f"/api/projects/{project_ref}/assets", payload, token=token, expected=(201,)
    )
    _bump(True)
    assert isinstance(res, dict)
    return res["asset"]


def ensure_api(api: Api, token: str, project_ref: str, payload: dict) -> dict:
    protocol = payload.get("protocol", "http")
    method = str(payload["method"]).upper()
    path = payload["path"]
    for existing in _items(api, token, f"/api/projects/{project_ref}/apis?page_size=200"):
        if (
            existing.get("protocol") == protocol
            and str(existing.get("method", "")).upper() == method
            and existing.get("path") == path
        ):
            _bump(False)
            return existing
    res = api.request(
        "POST", f"/api/projects/{project_ref}/apis", payload, token=token, expected=(201,)
    )
    _bump(True)
    assert isinstance(res, dict)
    return res["api"]


def ensure_example(
    api: Api, token: str, project_ref: str, api_id: str, payload: dict
) -> dict:
    for existing in _items(
        api, token, f"/api/projects/{project_ref}/apis/{api_id}/examples"
    ):
        if existing.get("name") == payload.get("name"):
            _bump(False)
            return existing
    res = api.request(
        "POST",
        f"/api/projects/{project_ref}/apis/{api_id}/examples",
        payload,
        token=token,
        expected=(201,),
    )
    _bump(True)
    assert isinstance(res, dict)
    return res["example"]


def ensure_example_versions(
    api: Api,
    token: str,
    project_ref: str,
    api_id: str,
    example: dict,
    bodies: list[str],
) -> dict:
    current = int(example.get("latest_version_no", 1))
    updated = example
    for body in bodies[current - 1 :]:
        res = api.request(
            "PATCH",
            f"/api/projects/{project_ref}/apis/{api_id}/examples/{example['id']}",
            {"expected_version_no": current, "response_body": body},
            token=token,
            expected=(200,),
        )
        assert isinstance(res, dict)
        updated = res["example"]
        current = int(updated.get("latest_version_no", current + 1))
    return updated


def ensure_bank_set(
    api: Api,
    token: str,
    project_ref: str,
    slug: str,
    name: str,
    description: str = "",
) -> dict:
    for existing in _items(api, token, f"/api/projects/{project_ref}/bank/sets"):
        if existing.get("slug") == slug:
            _bump(False)
            return existing
    res = api.request(
        "POST",
        f"/api/projects/{project_ref}/bank/sets",
        {"slug": slug, "name": name, "description": description},
        token=token,
        expected=(201,),
    )
    _bump(True)
    assert isinstance(res, dict)
    return res["set"]


def ensure_bank_variable(
    api: Api,
    token: str,
    project_ref: str,
    name: str,
    value: str,
    set_slug: str = "global",
    is_secret: bool = False,
    description: str = "",
) -> dict:
    for existing in _items(api, token, f"/api/projects/{project_ref}/bank-variables"):
        existing_set = existing.get("set_slug") or "global"
        if existing.get("name") != name or existing_set != set_slug:
            continue
        _bump(False)
        return existing
    body: dict[str, object] = {
        "name": name,
        "set_slug": set_slug,
        "value": value,
        "is_secret": is_secret,
        "description": description,
    }
    res = api.request(
        "POST",
        f"/api/projects/{project_ref}/bank-variables",
        body,
        token=token,
        expected=(201,),
    )
    _bump(True)
    assert isinstance(res, dict)
    return res["variable"]


def stage_content(api: Api, token: str, args: argparse.Namespace) -> None:
    del args
    ref = ECOMMERCE_CODE
    directories = {
        d["path"]: d for d in _items(api, token, f"/api/projects/{ref}/directories")
    }

    ensure_asset(
        api,
        token,
        ref,
        {
            "asset_key": "greeter-proto",
            "kind": "proto",
            "name": "Greeter Proto",
            "relative_path": "demo/greeter.proto",
            "filename": "greeter.proto",
            "content_text": DEMO_PROTO,
        },
    )
    for asset_payload in EXTRA_PROTO_ASSETS:
        ensure_asset(api, token, ref, asset_payload)
    ensure_asset(
        api,
        token,
        ref,
        {
            "asset_key": "products-csv",
            "kind": "dataset_csv",
            "name": "Products CSV",
            "relative_path": "data/products.csv",
            "filename": "products.csv",
            "content_text": CSV_DATASET,
        },
    )
    ensure_asset(
        api,
        token,
        ref,
        {
            "asset_key": "invoice-attachment",
            "kind": "mock_attachment",
            "name": "Invoice Attachment",
            "relative_path": "files/invoice.txt",
            "filename": "invoice.txt",
            "content_text": "SimMock demo invoice attachment\n",
        },
    )
    ensure_asset(
        api,
        token,
        ref,
        {
            "asset_key": "docs-url",
            "kind": "url",
            "name": "Docs URL",
            "relative_path": "",
            "filename": "docs",
            "url": "https://example.com/docs",
        },
    )

    ensure_bank_variable(api, token, ref, "currency", "CNY")
    ensure_bank_variable(api, token, ref, "greeting", "你好，SimMock")

    products_api = ensure_api(
        api,
        token,
        ref,
        {
            "protocol": "http",
            "method": "GET",
            "path": "/products/{id}",
            "match_type": "template",
            "priority": 10,
            "sort_order": 0,
            "name": "商品详情",
            "description": "路径参数 + 前置变量 + 多指令模板",
            "directory_id": directories["/products"]["id"],
            "pre_steps": [
                {
                    "id": "set-now",
                    "kind": "set_var",
                    "var_name": "now_label",
                    "value": "${now_iso()}",
                },
                {
                    "id": "set-tier",
                    "kind": "set_var",
                    "var_name": "tier_label",
                    "value": "${default(request.headers['x-vip'], 'false') == 'true' and 'vip' or 'normal'}",
                },
            ],
        },
    )
    ensure_example(
        api,
        token,
        ref,
        products_api["id"],
        {
            "name": "default",
            "is_default": True,
            "status_code": 200,
            "response_format": "json",
            "response_delay": 15,
            "delay_strategy": "fixed",
            "response_headers": {
                "X-Request-Id": "${uuid()}",
                "X-Mock-At": "${now_iso()}",
                "X-Tier": "${default(vars.tier_label, 'normal')}",
            },
            "response_body": json_tpl(
                {
                    "$set": {
                        "stock": "${random_int(1, 99)}",
                        "tier": "${default(request.headers['x-vip'], 'false') == 'true' and 'vip' or 'normal'}",
                    },
                    "id": "${default(path_params.id, '1001')}",
                    "name": "${faker.name()} 的商品",
                    "price": "${random_float(9.9, 999.9)}",
                    "currency": "${vars.global.currency}",
                    "greeting": "${vars.global.greeting}",
                    "rendered_at": "${default(vars.now_label, now_iso())}",
                    "stock": "${stock}",
                    "tier": "${tier}",
                    "tags": [
                        "${repeat(3)}",
                        {
                            "tag": "${random_choice(['hot', 'new', 'sale', 'limited'])}",
                            "seq": "${loop.index1}",
                        },
                    ],
                    "channel": {
                        "$switch": "${default(request.query.channel, 'web')}",
                        "cases": {
                            "app": {"name": "app", "label": "APP 端"},
                            "web": {"name": "web", "label": "Web 端"},
                        },
                        "$default": {"name": "other", "label": "其他渠道"},
                    },
                }
            ),
        },
    )

    orders_api = ensure_api(
        api,
        token,
        ref,
        {
            "protocol": "http",
            "method": "POST",
            "path": "/orders",
            "match_type": "exact",
            "priority": 10,
            "sort_order": 10,
            "name": "创建订单",
            "description": "请求头匹配 + 数组循环 + 支付方式分支",
            "directory_id": directories["/orders"]["id"],
        },
    )
    ensure_example(
        api,
        token,
        ref,
        orders_api["id"],
        {
            "name": "vip-order",
            "is_default": False,
            "status_code": 201,
            "response_format": "json",
            "match_headers": {"x-vip": {"operator": "equalTo", "value": "true"}},
            "response_body": json_tpl(
                {
                    "$set": {
                        "order_no": "${snowflake()}",
                        "amount": "${random_float(99, 9999)}",
                    },
                    "order_no": "${order_no}",
                    "amount": "${amount}",
                    "status": "${random_choice(['PAID', 'PENDING', 'SHIPPED'])}",
                    "customer": {
                        "name": "${faker.name()}",
                        "mobile": "${faker.mobile()}",
                        "address": "${faker.address()}",
                        "id_card": "${faker.id_card_cn()}",
                    },
                    "items": [
                        "${repeat(default(request.body.items, []), as='item')}",
                        {"sku": "${item.sku}", "seq": "${loop.index1}"},
                    ],
                    "payment": {
                        "$switch": "${default(request.body.pay_method, 'card')}",
                        "cases": {
                            "card": {"method": "card", "label": "银行卡"},
                            "alipay": {"method": "alipay", "label": "支付宝"},
                        },
                        "$default": {"method": "wechat", "label": "微信"},
                    },
                    "region": {
                        "$if": "${default(request.headers['x-region'], 'cn') == 'cn'}",
                        "$then": {
                            "$if": "${default(request.headers['x-vip'], 'false') == 'true'}",
                            "$then": {"currency": "CNY", "discount": 0.8},
                            "$else": {"currency": "CNY", "discount": 1.0},
                        },
                        "$else": {"currency": "USD", "discount": 1.0},
                    },
                    "vip": True,
                    "created_at": "${now_iso()}",
                }
            ),
        },
    )
    ensure_example(
        api,
        token,
        ref,
        orders_api["id"],
        {
            "name": "normal-order",
            "is_default": True,
            "status_code": 201,
            "response_format": "json",
            "response_body": json_tpl(
                {
                    "$set": {"order_no": "${snowflake()}"},
                    "order_no": "${order_no}",
                    "status": "PENDING",
                    "customer": {"name": "${faker.name()}", "mobile": "${faker.mobile()}"},
                    "items": [
                        "${repeat(default(request.body.items, []), as='item')}",
                        {"sku": "${item.sku}", "seq": "${loop.index1}"},
                    ],
                    "vip": False,
                    "created_at": "${now_iso()}",
                }
            ),
        },
    )

    users_api = ensure_api(
        api,
        token,
        ref,
        {
            "protocol": "http",
            "method": "GET",
            "path": "/users/me",
            "match_type": "exact",
            "priority": 10,
            "sort_order": 20,
            "name": "当前用户",
            "description": "中文 Faker 全家桶 + 编码/时间/自增函数",
            "directory_id": directories["/users"]["id"],
            "post_steps": [
                {
                    "id": "stamp-last-user",
                    "kind": "set_var",
                    "var_name": "last_user_at",
                    "value": "${now_iso()}",
                }
            ],
        },
    )
    ensure_example(
        api,
        token,
        ref,
        users_api["id"],
        {
            "name": "default",
            "is_default": True,
            "status_code": 200,
            "response_format": "json",
            "response_body": json_tpl(
                {
                    "id": "${incr('user_seq')}",
                    "name": "${faker.name()}",
                    "mobile": "${faker.mobile()}",
                    "email": "${faker.email()}",
                    "id_card": "${faker.id_card_cn()}",
                    "bank_card": "${faker.bank_card_cn()}",
                    "company": "${faker.company()}",
                    "city": "${faker.city()}",
                    "address": "${faker.address()}",
                    "uscc": "${faker.uscc()}",
                    "plate": "${faker.plate_cn()}",
                    "md5": "${md5('simmock')}",
                    "sha256": "${sha256('simmock')}",
                    "b64": "${base64_encode('hello-simmock')}",
                    "date": "${date_format(now(), '%Y-%m-%d %H:%M:%S')}",
                    "created_at": "${now_iso()}",
                }
            ),
        },
    )

    search_api = ensure_api(
        api,
        token,
        ref,
        {
            "protocol": "http",
            "method": "GET",
            "path": "/search",
            "match_type": "exact",
            "priority": 10,
            "sort_order": 30,
            "name": "商品搜索",
            "description": "Query 算子分流 + 随机抽样/加权",
            "directory_id": directories["/products"]["id"],
        },
    )
    search_body = json_tpl(
        {
            "keyword": "${default(request.query.keyword, 'all')}",
            "sort": "${default(request.query.sort, 'default')}",
            "total": "${random_int(1, 20)}",
            "items": [
                "${repeat(3)}",
                {
                    "id": "${random_int(1000, 9999)}",
                    "name": "${faker.name()} 的商品",
                    "price": "${random_float(10, 500)}",
                    "score": "${random_float(0, 5)}",
                },
            ],
            "sampled": [
                "${repeat(random_sample(['A', 'B', 'C', 'D'], 2), as='s')}",
                {"sku": "${s}"},
            ],
            "weighted": "${random_weighted([{'value': 'hot', 'weight': 70}, {'value': 'cold', 'weight': 30}])}",
        }
    )
    ensure_example(
        api,
        token,
        ref,
        search_api["id"],
        {
            "name": "price-sort",
            "is_default": False,
            "status_code": 200,
            "response_format": "json",
            "match_query": {"sort": {"operator": "contains", "value": "price"}},
            "response_body": search_body,
        },
    )
    ensure_example(
        api,
        token,
        ref,
        search_api["id"],
        {
            "name": "keyword-exists",
            "is_default": False,
            "status_code": 200,
            "response_format": "json",
            "match_query": {"keyword": {"operator": "exists"}},
            "response_body": search_body,
        },
    )
    ensure_example(
        api,
        token,
        ref,
        search_api["id"],
        {
            "name": "sku-matches",
            "is_default": False,
            "status_code": 200,
            "response_format": "json",
            "match_query": {
                "sku": {"operator": "matches", "value": "^A[0-9]{3}$"}
            },
            "response_body": search_body,
        },
    )
    ensure_example(
        api,
        token,
        ref,
        search_api["id"],
        {
            "name": "default",
            "is_default": True,
            "status_code": 200,
            "response_format": "json",
            "response_body": search_body,
        },
    )

    graphql_api = ensure_api(
        api,
        token,
        ref,
        {
            "protocol": "graphql",
            "method": "POST",
            "path": "/graphql",
            "match_type": "exact",
            "priority": 10,
            "sort_order": 40,
            "name": "GraphQL 端点",
            "description": "operationName + variables 匹配",
        },
    )
    ensure_example(
        api,
        token,
        ref,
        graphql_api["id"],
        {
            "name": "get-user",
            "is_default": True,
            "status_code": 200,
            "response_format": "json",
            "match_body": {
                "operationName": "GetUser",
                "jsonpath:$.variables.id": "42",
            },
            "response_body": json_tpl(
                {
                    "$set": {"op": "${default(request.body.operationName, 'GetUser')}"},
                    "data": {
                        "$if": "${default(request.body.operationName, 'GetUser') == 'GetUser'}",
                        "$then": {
                            "user": {
                                "id": "${default(request.body.variables, {}).get('id', '0')}",
                                "name": "${faker.name()}",
                                "email": "${faker.email()}",
                                "tags": [
                                    "${repeat(3)}",
                                    {"tag": "${random_choice(['a', 'b', 'c'])}"},
                                ],
                            }
                        },
                        "$else": {"error": "unsupported operation"},
                    },
                    "extensions": {"operation": "${op}", "mock": True},
                }
            ),
        },
    )
    ensure_example(
        api,
        token,
        ref,
        graphql_api["id"],
        {
            "name": "list-orders",
            "is_default": False,
            "status_code": 200,
            "response_format": "json",
            "match_body": {"operationName": "ListOrders"},
            "response_body": json_tpl(
                {
                    "$set": {"op": "${default(request.body.operationName, 'ListOrders')}"},
                    "data": {
                        "$if": "${default(request.body.operationName, 'ListOrders') == 'GetUser'}",
                        "$then": {"user": {}},
                        "$else": {"error": "unsupported operation"},
                    },
                    "extensions": {"operation": "${op}", "mock": True},
                }
            ),
        },
    )

    sse_api = ensure_api(
        api,
        token,
        ref,
        {
            "protocol": "sse",
            "method": "GET",
            "path": "/events",
            "match_type": "exact",
            "priority": 10,
            "sort_order": 50,
            "name": "SSE 事件流",
            "description": "多事件模板渲染",
        },
    )
    ensure_example(
        api,
        token,
        ref,
        sse_api["id"],
        {
            "name": "stream",
            "is_default": True,
            "status_code": 200,
            "sse_events": [
                {
                    "event": "tick",
                    "id": "1",
                    "delay_ms": 0,
                    "data": "hello ${default(request.query.topic, 'all')} at ${now_iso()}",
                },
                {
                    "event": "product",
                    "id": "2",
                    "delay_ms": 10,
                    "data": '{"name":"${faker.name()}","price":${random_int(10, 99)}}',
                },
                {"event": "done", "id": "3", "delay_ms": 10, "data": "finished"},
            ],
        },
    )

    ws_api = ensure_api(
        api,
        token,
        ref,
        {
            "protocol": "websocket",
            "method": "GET",
            "path": "/ws/chat",
            "match_type": "exact",
            "priority": 10,
            "sort_order": 60,
            "name": "WebSocket 聊天",
            "description": "on_connect / on_message 模板",
        },
    )
    ensure_example(
        api,
        token,
        ref,
        ws_api["id"],
        {
            "name": "chat",
            "is_default": True,
            "status_code": 101,
            "ws_rules": {
                "on_connect": [
                    {
                        "frame_type": "text",
                        "payload": "welcome ${default(request.query.user, 'guest')} at ${now_iso()}",
                    }
                ],
                "on_message": [
                    {
                        "match_operator": "contains",
                        "match_value": "ping",
                        "reply_delay_ms": 0,
                        "replies": [
                            {
                                "frame_type": "text",
                                "payload": "pong:${message.payload} (${now_iso()})",
                            }
                        ],
                    }
                ],
            },
        },
    )

    grpc_unary = ensure_api(
        api,
        token,
        ref,
        {
            "protocol": "grpc",
            "method": "POST",
            "path": "/demo.Greeter/SayHello",
            "match_type": "exact",
            "priority": 10,
            "sort_order": 70,
            "name": "Greeter SayHello",
            "description": "gRPC unary",
            "grpc_spec": {
                "proto_asset_key": "greeter-proto",
                "service": "demo.Greeter",
                "method_name": "SayHello",
                "call_type": "unary",
            },
        },
    )
    ensure_example(
        api,
        token,
        ref,
        grpc_unary["id"],
        {
            "name": "hello-reply",
            "is_default": True,
            "status_code": 200,
            "response_format": "json",
            "response_body": json_tpl(
                {
                    "message": "Hello ${default(request.body.name, 'World')} via ${default(request.metadata['x-caller'], 'anonymous')}"
                }
            ),
        },
    )
    grpc_stream = ensure_api(
        api,
        token,
        ref,
        {
            "protocol": "grpc",
            "method": "POST",
            "path": "/demo.Greeter/StreamHello",
            "match_type": "exact",
            "priority": 10,
            "sort_order": 80,
            "name": "Greeter StreamHello",
            "description": "gRPC server streaming",
            "grpc_spec": {
                "proto_asset_key": "greeter-proto",
                "service": "demo.Greeter",
                "method_name": "StreamHello",
                "call_type": "server_streaming",
            },
        },
    )
    ensure_example(
        api,
        token,
        ref,
        grpc_stream["id"],
        {
            "name": "stream-replies",
            "is_default": True,
            "status_code": 200,
            "response_format": "json",
            "response_body": json_tpl(
                [
                    {"message": "Part1 ${default(request.body.name, 'World')}"},
                    {"message": "Part2 ${default(request.body.name, 'World')}"},
                ]
            ),
        },
    )

    for grpc_spec in GRPC_DEMO_APIS:
        grpc_api = ensure_api(
            api,
            token,
            ref,
            {
                "protocol": "grpc",
                "method": "POST",
                "path": f"/{grpc_spec['service']}/{grpc_spec['method']}",
                "match_type": "exact",
                "priority": 10,
                "sort_order": grpc_spec["sort_order"],
                "name": grpc_spec["name"],
                "description": grpc_spec["description"],
                "grpc_spec": {
                    "proto_asset_key": grpc_spec["proto_asset_key"],
                    "service": grpc_spec["service"],
                    "method_name": grpc_spec["method"],
                    "call_type": grpc_spec["call_type"],
                },
            },
        )
        ensure_example(
            api,
            token,
            ref,
            grpc_api["id"],
            {
                "name": grpc_spec["example_name"],
                "is_default": True,
                "status_code": 200,
                "response_format": "json",
                "response_body": json_tpl(grpc_spec["response_body"]),
            },
        )

    health_api = ensure_api(
        api,
        token,
        ref,
        {
            "protocol": "http",
            "method": "GET",
            "path": "/health",
            "match_type": "exact",
            "priority": 10,
            "sort_order": 90,
            "name": "健康检查（文本）",
            "directory_id": directories["/system"]["id"],
        },
    )
    ensure_example(
        api,
        token,
        ref,
        health_api["id"],
        {
            "name": "text",
            "is_default": True,
            "status_code": 200,
            "response_format": "text",
            "response_body": "ok ${request.method} at ${now_iso()}",
        },
    )

    debug_api = ensure_api(
        api,
        token,
        ref,
        {
            "protocol": "http",
            "method": "GET",
            "path": "/debug",
            "match_type": "exact",
            "priority": 10,
            "sort_order": 95,
            "name": "调试分支（absent 算子）",
            "description": "Query absent 算子示例",
            "directory_id": directories["/system"]["id"],
        },
    )
    ensure_example(
        api,
        token,
        ref,
        debug_api["id"],
        {
            "name": "absent",
            "is_default": False,
            "status_code": 200,
            "response_format": "text",
            "match_query": {"debug": {"operator": "absent"}},
            "response_body": "debug absent ${request.method}",
        },
    )
    ensure_example(
        api,
        token,
        ref,
        debug_api["id"],
        {
            "name": "default",
            "is_default": True,
            "status_code": 200,
            "response_format": "text",
            "response_body": "debug default",
        },
    )

    xml_api = ensure_api(
        api,
        token,
        ref,
        {
            "protocol": "http",
            "method": "GET",
            "path": "/invoice.xml",
            "match_type": "exact",
            "priority": 10,
            "sort_order": 100,
            "name": "发票 XML",
            "description": "XML 文本插值",
            "directory_id": directories["/system"]["id"],
        },
    )
    ensure_example(
        api,
        token,
        ref,
        xml_api["id"],
        {
            "name": "xml",
            "is_default": True,
            "status_code": 200,
            "response_format": "xml",
            "response_body": "<invoice><id>${uuid()}</id><company>${faker.company()}</company><amount>${random_int(100, 999)}</amount><at>${now_iso()}</at></invoice>",
        },
    )

    html_api = ensure_api(
        api,
        token,
        ref,
        {
            "protocol": "http",
            "method": "GET",
            "path": "/page.html",
            "match_type": "exact",
            "priority": 10,
            "sort_order": 110,
            "name": "演示页面",
            "description": "HTML 文本插值",
            "directory_id": directories["/system"]["id"],
        },
    )
    ensure_example(
        api,
        token,
        ref,
        html_api["id"],
        {
            "name": "html",
            "is_default": True,
            "status_code": 200,
            "response_format": "html",
            "response_body": "<html><body><h1>${faker.name()}</h1><p>${faker.address()}</p><p>${now_iso()}</p></body></html>",
        },
    )

    seasonal = ensure_example(
        api,
        token,
        ref,
        products_api["id"],
        {
            "name": "seasonal",
            "is_default": False,
            "status_code": 200,
            "response_format": "json",
            "match_query": {"season": {"operator": "exists"}},
            "match_path_params": {
                "id": {"operator": "equalTo", "value": "1001"}
            },
            "response_body": json_tpl({"season": "winter", "id": "${default(path_params.id, '1001')}"}),
        },
    )
    ensure_example_versions(
        api,
        token,
        ref,
        products_api["id"],
        seasonal,
        [
            json_tpl({"season": "spring", "id": "${default(path_params.id, '1001')}"}),
            json_tpl({"season": "summer", "id": "${default(path_params.id, '1001')}"}),
        ],
    )

    print(f"content: created={STATS['created']} skipped={STATS['skipped']}")


def ensure_environment(api: Api, token: str, project_ref: str, payload: dict) -> dict:
    for existing in _items(api, token, f"/api/projects/{project_ref}/environments"):
        if (
            existing.get("scope") == payload["scope"]
            and existing.get("slug") == payload["slug"]
        ):
            _bump(False)
            return existing
    res = api.request(
        "POST",
        f"/api/projects/{project_ref}/environments",
        payload,
        token=token,
        expected=(201,),
    )
    _bump(True)
    assert isinstance(res, dict)
    return res["environment"]


def ensure_datasource(api: Api, token: str, project_ref: str, payload: dict) -> dict:
    for existing in _items(api, token, f"/api/projects/{project_ref}/datasources"):
        if existing.get("key") == payload["key"]:
            _bump(False)
            return existing
    res = api.request(
        "POST",
        f"/api/projects/{project_ref}/datasources",
        payload,
        token=token,
        expected=(201,),
    )
    _bump(True)
    assert isinstance(res, dict)
    return res["datasource"]


def ensure_bank_operation(api: Api, token: str, project_ref: str, payload: dict) -> dict:
    for existing in _items(api, token, f"/api/projects/{project_ref}/bank-operations"):
        if existing.get("key") == payload["key"]:
            _bump(False)
            return existing
    res = api.request(
        "POST",
        f"/api/projects/{project_ref}/bank-operations",
        payload,
        token=token,
        expected=(201,),
    )
    _bump(True)
    assert isinstance(res, dict)
    return res["operation"]


def ensure_comment(api: Api, token: str, project_ref: str, payload: dict) -> dict:
    for existing in _items(api, token, f"/api/projects/{project_ref}/comments"):
        if (
            existing.get("body") == payload.get("body")
            and str(existing.get("api_id")) == str(payload.get("api_id"))
        ):
            _bump(False)
            return existing
    res = api.request(
        "POST",
        f"/api/projects/{project_ref}/comments",
        payload,
        token=token,
        expected=(201,),
    )
    _bump(True)
    assert isinstance(res, dict)
    return res["comment"]


def ensure_setting(api: Api, token: str, key: str, value: str) -> None:
    api.request(
        "PUT",
        f"/api/system/settings/{key}",
        {"value": value},
        token=token,
        expected=(200,),
    )


def verify_datasource_and_ops(api: Api, token: str, project_ref: str) -> int:
    datasources = _items(api, token, f"/api/projects/{project_ref}/datasources")
    if not datasources:
        raise RuntimeError("no datasource found")
    ds = datasources[0]
    test = api.request(
        "POST",
        f"/api/projects/{project_ref}/datasources/{ds['id']}/test",
        {},
        token=token,
        expected=(200,),
    )
    if not (isinstance(test, dict) and test.get("ok")):
        raise RuntimeError(f"datasource test failed: {test}")

    operations = _items(
        api, token, f"/api/projects/{project_ref}/bank-operations"
    )
    for op in operations:
        res = api.request(
            "POST",
            f"/api/projects/{project_ref}/bank-operations/{op['id']}/execute",
            {},
            token=token,
            expected=(200,),
        )
        result_json = res.get("result_json") if isinstance(res, dict) else None
        rows = result_json.get("rows") if isinstance(result_json, dict) else None
        if not isinstance(rows, list) or not rows:
            raise RuntimeError(
                f"bank operation {op.get('key')} returned no rows: {str(res)[:300]}"
            )
    return len(operations)


def stage_bank(api: Api, token: str, args: argparse.Namespace) -> None:
    ref = ECOMMERCE_CODE
    ensure_setting(api, token, "outbound_allow_private", "true")
    ensure_setting(
        api,
        token,
        "outbound_allowlist",
        f"127.0.0.1:3425, 127.0.0.1:{args.demo_db_port}",
    )
    ensure_environment(
        api,
        token,
        ref,
        {
            "slug": "local-dev",
            "name": "本地开发",
            "scope": "local",
            "is_default": True,
            "variables": [
                {
                    "key": "BASE_URL",
                    "default_value": "http://127.0.0.1:8000",
                    "is_secret": False,
                    "description": "本地后端地址",
                },
                {
                    "key": "API_TOKEN",
                    "default_value": None,
                    "is_secret": True,
                    "description": "本地访问令牌",
                },
            ],
            "secret_values": {"API_TOKEN": "local-secret-token"},
        },
    )
    ensure_environment(
        api,
        token,
        ref,
        {
            "slug": "server-staging",
            "name": "服务端预发",
            "scope": "server",
            "is_default": True,
            "variables": [
                {
                    "key": "BASE_URL",
                    "default_value": "https://staging.example.com",
                    "is_secret": False,
                    "description": "预发环境地址",
                },
                {
                    "key": "API_TOKEN",
                    "default_value": None,
                    "is_secret": True,
                    "description": "预发访问令牌",
                },
            ],
            "secret_values": {"API_TOKEN": "staging-secret-token"},
        },
    )

    datasource = ensure_datasource(
        api,
        token,
        ref,
        {
            "key": "demo-pg",
            "name": "演示 PostgreSQL",
            "scope": "local",
            "db_type": "postgres",
            "host": "127.0.0.1",
            "port": args.demo_db_port,
            "database_name": args.demo_db_name,
            "username": args.demo_db_user,
            "password": args.demo_db_password,
            "description": "本地 demo 库，供数据银行操作演示",
            "is_enabled": True,
        },
    )

    apis = _items(api, token, f"/api/projects/{ref}/apis?page_size=200")
    products_api = next(a for a in apis if a.get("path") == "/products/{id}")
    ensure_bank_variable(api, token, ref, "latest_order_no", "ORD-20261214")
    products_set = ensure_bank_set(
        api,
        token,
        ref,
        slug="products",
        name="商品变量集",
        description="商品接口演示变量集",
    )
    ensure_bank_variable(
        api,
        token,
        ref,
        "stock_hint",
        "有货",
        set_slug=products_set["slug"],
        description="商品接口专用变量",
    )

    ensure_bank_operation(
        api,
        token,
        ref,
        {
            "key": "list_customers",
            "name": "查询客户列表",
            "op_type": "db_query",
            "datasource_id": datasource["id"],
            "sql_text": "SELECT id, name, city, vip FROM customers ORDER BY id LIMIT 5",
            "capture_rules": [{"var": "first_customer", "path": "$.rows[0].name"}],
            "timeout_ms": 5000,
            "max_rows": 100,
            "is_write": False,
            "description": "只读：演示客户列表",
        },
    )
    ensure_bank_operation(
        api,
        token,
        ref,
        {
            "key": "customer_orders",
            "name": "查询客户订单",
            "op_type": "db_query",
            "datasource_id": datasource["id"],
            "sql_text": "SELECT order_no, amount, status FROM orders WHERE customer_id = 1 ORDER BY id DESC LIMIT 5",
            "capture_rules": [{"var": "latest_order_no", "path": "$.rows[0].order_no"}],
            "timeout_ms": 5000,
            "max_rows": 100,
            "is_write": False,
            "description": "只读：演示客户订单",
        },
    )

    ensure_comment(
        api,
        token,
        ref,
        {"body": "项目级评论：演示数据已就绪，可直接在接口编辑器里试一试。"},
    )
    ensure_comment(
        api,
        token,
        ref,
        {
            "body": "接口级评论：商品详情模板覆盖了 $set / $if / $switch / repeat 与中文 Faker。",
            "api_id": products_api["id"],
        },
    )

    verify_datasource_and_ops(api, token, ref)
    print(f"bank: created={STATS['created']} skipped={STATS['skipped']}")


def stage_project_b(api: Api, token: str, args: argparse.Namespace) -> None:
    del args
    ref = PAYMENT_CODE
    payments_dir = ensure_directory(api, token, ref, "/payments", "支付", None, 0)
    ensure_directory(api, token, ref, "/refunds", "退款", None, 10)

    pay_api = ensure_api(
        api,
        token,
        ref,
        {
            "protocol": "http",
            "method": "POST",
            "path": "/pay",
            "match_type": "exact",
            "priority": 10,
            "sort_order": 0,
            "name": "发起支付",
            "description": "Body 匹配 + 渠道 switch + 签名",
            "directory_id": payments_dir["id"],
        },
    )
    pay_body = json_tpl(
        {
            "$set": {
                "sign": "${sha256(default(request.body.order_id, '') + now_iso())}",
                "expires_at": "${date_add(now(), 1800)}",
            },
            "channel": "${default(request.body.channel, 'unknown')}",
            "order_id": "${default(request.body.order_id, '')}",
            "amount": "${random_float(1, 9999)}",
            "sign": "${sign}",
            "expires_at": "${expires_at}",
            "payload": "${base64_encode(default(request.body.order_id, 'demo'))}",
            "status": "pending",
            "created_at": "${now_iso()}",
        }
    )
    ensure_example(
        api,
        token,
        ref,
        pay_api["id"],
        {
            "name": "alipay",
            "is_default": False,
            "status_code": 200,
            "response_format": "json",
            "match_body": {"channel": {"operator": "equalTo", "value": "alipay"}},
            "response_body": pay_body,
        },
    )
    ensure_example(
        api,
        token,
        ref,
        pay_api["id"],
        {
            "name": "wechat",
            "is_default": False,
            "status_code": 200,
            "response_format": "json",
            "match_body": {"channel": {"operator": "equalTo", "value": "wechat"}},
            "response_body": pay_body,
        },
    )
    ensure_example(
        api,
        token,
        ref,
        pay_api["id"],
        {
            "name": "default",
            "is_default": True,
            "status_code": 200,
            "response_format": "json",
            "response_body": pay_body,
        },
    )

    refund_api = ensure_api(
        api,
        token,
        ref,
        {
            "protocol": "http",
            "method": "GET",
            "path": "^/refund/[0-9]+$",
            "match_type": "regex",
            "priority": 10,
            "sort_order": 10,
            "name": "退款查询",
            "description": "正则路径 + 签名头存在性分支",
        },
    )
    refund_body = json_tpl(
        {
            "$if": "${default(request.headers['x-signature'], '') != ''}",
            "$then": {
                "refund_id": "${request.path}",
                "verified": True,
                "operator": "${faker.name()}",
                "at": "${now_iso()}",
            },
            "$else": {
                "refund_id": "${request.path}",
                "verified": False,
                "reason": "missing signature",
            },
        }
    )
    ensure_example(
        api,
        token,
        ref,
        refund_api["id"],
        {
            "name": "signed",
            "is_default": False,
            "status_code": 200,
            "response_format": "json",
            "match_headers": {"x-signature": {"operator": "exists"}},
            "response_body": refund_body,
        },
    )
    ensure_example(
        api,
        token,
        ref,
        refund_api["id"],
        {
            "name": "default",
            "is_default": True,
            "status_code": 200,
            "response_format": "json",
            "response_body": refund_body,
        },
    )

    health_api = ensure_api(
        api,
        token,
        ref,
        {
            "protocol": "http",
            "method": "GET",
            "path": "/health",
            "match_type": "exact",
            "priority": 10,
            "sort_order": 20,
            "name": "支付健康检查",
            "description": "文本模式",
        },
    )
    ensure_example(
        api,
        token,
        ref,
        health_api["id"],
        {
            "name": "text",
            "is_default": True,
            "status_code": 200,
            "response_format": "text",
            "response_body": "payment ok ${now_iso()}",
        },
    )

    ensure_environment(
        api,
        token,
        ref,
        {
            "slug": "server-prod",
            "name": "生产占位",
            "scope": "server",
            "is_default": True,
            "variables": [
                {
                    "key": "MERCHANT_ID",
                    "default_value": "M20261214",
                    "is_secret": False,
                    "description": "商户号占位",
                }
            ],
        },
    )

    print(f"project-b: created={STATS['created']} skipped={STATS['skipped']}")


def hit_mock(
    base_url: str,
    project_code: str,
    method: str,
    path: str,
    headers: dict[str, str] | None = None,
    body: object | None = None,
) -> tuple[int, str]:
    url = f"{base_url.rstrip('/')}/mock/{project_code}{path}"
    data = json.dumps(body).encode("utf-8") if body is not None else None
    hdrs = dict(headers or {})
    if body is not None:
        hdrs.setdefault("Content-Type", "application/json")
    req = urllib.request.Request(url, data=data, headers=hdrs, method=method)
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            return resp.status, resp.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as err:
        return err.code, err.read().decode("utf-8", "replace")


def stage_traffic(api: Api, token: str, args: argparse.Namespace) -> None:
    del api, token
    calls = [
        {
            "project": ECOMMERCE_CODE,
            "method": "GET",
            "path": "/products/1001?channel=app",
            "headers": {"x-vip": "true"},
            "body": None,
            "expected": 200,
            "contains": ['"tier":"vip"', '"currency":"CNY"', '"rendered_at"'],
        },
        {
            "project": ECOMMERCE_CODE,
            "method": "GET",
            "path": "/products/1002?channel=web",
            "headers": {},
            "body": None,
            "expected": 200,
            "contains": ['"tier":"normal"'],
        },
        {
            "project": ECOMMERCE_CODE,
            "method": "GET",
            "path": "/products/1001?season=winter",
            "headers": {},
            "body": None,
            "expected": 200,
            "contains": ['"season":"summer"'],
        },
        {
            "project": ECOMMERCE_CODE,
            "method": "POST",
            "path": "/orders",
            "headers": {"x-vip": "true", "x-region": "cn"},
            "body": {
                "items": [{"sku": "A001"}, {"sku": "A002"}],
                "pay_method": "alipay",
            },
            "expected": 201,
            "contains": ['"order_no"', '"vip":true', '"discount":0.8', '"items"'],
        },
        {
            "project": ECOMMERCE_CODE,
            "method": "POST",
            "path": "/orders",
            "headers": {},
            "body": {"items": [{"sku": "A003"}]},
            "expected": 201,
            "contains": ['"vip":false'],
        },
        {
            "project": ECOMMERCE_CODE,
            "method": "GET",
            "path": "/users/me",
            "headers": {},
            "body": None,
            "expected": 200,
            "contains": ['"mobile"', '"sha256"', '"company"'],
        },
        {
            "project": ECOMMERCE_CODE,
            "method": "GET",
            "path": "/search?keyword=phone&sort=price",
            "headers": {},
            "body": None,
            "expected": 200,
            "contains": ['"sampled"', '"weighted"'],
        },
        {
            "project": ECOMMERCE_CODE,
            "method": "GET",
            "path": "/search?sku=A001",
            "headers": {},
            "body": None,
            "expected": 200,
            "contains": ['"keyword"'],
        },
        {
            "project": ECOMMERCE_CODE,
            "method": "POST",
            "path": "/graphql",
            "headers": {},
            "body": {
                "operationName": "GetUser",
                "query": "query GetUser($id: ID!) { user(id: $id) { id } }",
                "variables": {"id": "42"},
            },
            "expected": 200,
            "contains": ['"GetUser"', '"user"'],
        },
        {
            "project": ECOMMERCE_CODE,
            "method": "POST",
            "path": "/graphql",
            "headers": {},
            "body": {
                "operationName": "ListOrders",
                "query": "query ListOrders { orders { id } }",
            },
            "expected": 200,
            "contains": ['"unsupported operation"'],
        },
        {
            "project": ECOMMERCE_CODE,
            "method": "GET",
            "path": "/events?topic=orders",
            "headers": {"Accept": "text/event-stream"},
            "body": None,
            "expected": 200,
            "contains": ["event: tick", "event: done"],
        },
        {
            "project": ECOMMERCE_CODE,
            "method": "GET",
            "path": "/health",
            "headers": {},
            "body": None,
            "expected": 200,
            "contains": ["ok GET"],
        },
        {
            "project": ECOMMERCE_CODE,
            "method": "GET",
            "path": "/debug",
            "headers": {},
            "body": None,
            "expected": 200,
            "contains": ["debug absent"],
        },
        {
            "project": ECOMMERCE_CODE,
            "method": "GET",
            "path": "/invoice.xml",
            "headers": {},
            "body": None,
            "expected": 200,
            "contains": ["<invoice>", "<company>"],
        },
        {
            "project": ECOMMERCE_CODE,
            "method": "GET",
            "path": "/page.html",
            "headers": {},
            "body": None,
            "expected": 200,
            "contains": ["<h1>"],
        },
        {
            "project": ECOMMERCE_CODE,
            "method": "GET",
            "path": "/not-exist",
            "headers": {},
            "body": None,
            "expected": 404,
            "contains": ['"code":404'],
        },
        {
            "project": PAYMENT_CODE,
            "method": "POST",
            "path": "/pay",
            "headers": {},
            "body": {"channel": "alipay", "order_id": "ORD-TRAFFIC-1"},
            "expected": 200,
            "contains": ['"channel":"alipay"', '"sign"'],
        },
        {
            "project": PAYMENT_CODE,
            "method": "POST",
            "path": "/pay",
            "headers": {},
            "body": {"channel": "wechat", "order_id": "ORD-TRAFFIC-2"},
            "expected": 200,
            "contains": ['"channel":"wechat"'],
        },
        {
            "project": PAYMENT_CODE,
            "method": "POST",
            "path": "/pay",
            "headers": {},
            "body": {"channel": "card", "order_id": "ORD-TRAFFIC-3"},
            "expected": 200,
            "contains": ['"channel":"card"'],
        },
        {
            "project": PAYMENT_CODE,
            "method": "GET",
            "path": "/refund/42",
            "headers": {"x-signature": "abc"},
            "body": None,
            "expected": 200,
            "contains": ['"verified":true'],
        },
        {
            "project": PAYMENT_CODE,
            "method": "GET",
            "path": "/refund/43",
            "headers": {},
            "body": None,
            "expected": 200,
            "contains": ['"verified":false'],
        },
        {
            "project": PAYMENT_CODE,
            "method": "GET",
            "path": "/health",
            "headers": {},
            "body": None,
            "expected": 200,
            "contains": ["payment ok"],
        },
    ]

    for call in calls:
        status, text = hit_mock(
            args.base_url,
            call["project"],
            call["method"],
            call["path"],
            call["headers"],
            call["body"],
        )
        if status != call["expected"]:
            raise RuntimeError(
                f"traffic {call['method']} {call['project']}{call['path']} -> "
                f"{status}, expected {call['expected']}: {text[:300]}"
            )
        for needle in call["contains"]:
            if needle not in text:
                raise RuntimeError(
                    f"traffic {call['method']} {call['project']}{call['path']} "
                    f"missing {needle!r}: {text[:400]}"
                )
        print(
            f"  {call['project']} {call['method']} {call['path']} -> {status}"
        )

    print(f"traffic: hits={len(calls)}")

def ensure_ai_provider(api: Api, token: str, payload: dict) -> dict:
    providers = api.request("GET", "/api/ai/providers", token=token, expected=(200,))
    if isinstance(providers, list):
        for provider in providers:
            if provider.get("name") == payload["name"]:
                _bump(False)
                return provider
    res = api.request(
        "POST", "/api/ai/providers", payload, token=token, expected=(201,)
    )
    _bump(True)
    assert isinstance(res, dict)
    return res


def stream_assistant(api: Api, token: str, message: str, config_id: str) -> str:
    url = api.base_url + "/api/ai/assistant/stream"
    body = json.dumps(
        {"message": message, "selected_config_id": config_id}
    ).encode("utf-8")
    req = urllib.request.Request(
        url,
        data=body,
        headers={
            "Authorization": f"Bearer {token}",
            "Content-Type": "application/json",
            "Accept": "text/event-stream",
        },
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=180) as resp:
            return resp.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as err:
        detail = err.read().decode("utf-8", "replace")
        raise RuntimeError(
            f"assistant stream failed: HTTP {err.code}: {detail[:500]}"
        ) from err


def stage_ai(api: Api, token: str, args: argparse.Namespace) -> None:
    ensure_setting(api, token, "outbound_allow_private", "true")
    ensure_setting(
        api,
        token,
        "outbound_allowlist",
        f"127.0.0.1:3425, 127.0.0.1:{args.demo_db_port}",
    )

    payload = {
        "name": "本地 Deepseek-V4.1-Flash",
        "base_url": args.ai_base_url,
        "model": args.ai_model,
        "timeout_s": 180,
        "max_tokens": 8192,
        "context_window": 1000000,
        "probe_mode": "auto",
        "api_format": "openai_chat",
        "is_enabled": True,
        "is_default": True,
        "default_all": True,
        "supports_vision": True,
        "remark": "dev 测试用，本机代理无需 key",
    }
    provider = ensure_ai_provider(api, token, payload)
    provider = api.request(
        "PATCH",
        f"/api/ai/providers/{provider['id']}",
        payload,
        token=token,
        expected=(200,),
    )
    assert isinstance(provider, dict)

    api.request(
        "PUT",
        "/api/ai/assistant/permissions",
        {
            "allow_create": True,
            "allow_update": True,
            "allow_delete": True,
            "allow_datasource_query": True,
        },
        token=token,
        expected=(200,),
    )

    probe = api.request(
        "POST",
        f"/api/ai/providers/{provider['id']}/test",
        {},
        token=token,
        expected=(200,),
    )
    assert isinstance(probe, dict)
    if not probe.get("ok"):
        raise RuntimeError(
            "AI provider test failed: "
            f"{probe.get('detail')} (url={probe.get('url')})"
        )

    stream_text = stream_assistant(
        api, token, "用一句话介绍你自己", provider["id"]
    )
    delta_chars = 0
    for line in stream_text.splitlines():
        if line.startswith("data: "):
            try:
                data = json.loads(line[6:])
            except json.JSONDecodeError:
                continue
            if isinstance(data, dict) and isinstance(data.get("delta"), str):
                delta_chars += len(data["delta"])
    if delta_chars == 0:
        raise RuntimeError(
            "AI assistant stream produced no delta content: "
            f"{stream_text[:500]}"
        )

    print(f"ai: provider_test=ok stream_chars={delta_chars}")


def stage_verify(api: Api, token: str, args: argparse.Namespace) -> None:
    failures: list[str] = []

    def check(label: str, ok: bool, detail: str = "") -> None:
        print(f"{'PASS' if ok else 'FAIL'} {label} {detail}".rstrip())
        if not ok:
            failures.append(f"{label} {detail}".strip())

    users = _items(api, token, "/api/users?q=qa_&page_size=200")
    usernames = {u.get("username") for u in users}
    check(
        "users",
        {"qa_admin", "qa_member", "qa_viewer"} <= usernames,
        f"count={len(users)}",
    )

    projects = _items(api, token, "/api/projects?q=-demo&page_size=200")
    codes = {p.get("code") for p in projects}
    check(
        "projects",
        {ECOMMERCE_CODE, PAYMENT_CODE} <= codes,
        f"count={len(projects)}",
    )

    apis = _items(
        api, token, f"/api/projects/{ECOMMERCE_CODE}/apis?page_size=200"
    )
    check("apis", len(apis) >= 12, f"count={len(apis)}")

    grpc_apis = [a for a in apis if a.get("protocol") == "grpc"]
    check("grpc_apis", len(grpc_apis) >= 17, f"count={len(grpc_apis)}")

    assets = _items(
        api, token, f"/api/projects/{ECOMMERCE_CODE}/assets?page_size=100"
    )
    proto_keys = {a.get("asset_key") for a in assets if a.get("kind") == "proto"}
    expected_proto_keys = {"greeter-proto"} | {
        item["asset_key"] for item in EXTRA_PROTO_ASSETS
    }
    check(
        "proto_assets",
        expected_proto_keys <= proto_keys,
        f"count={len(proto_keys)}",
    )

    total_examples = 0
    for api_rec in apis:
        total_examples += len(
            _items(
                api,
                token,
                f"/api/projects/{ECOMMERCE_CODE}/apis/{api_rec['id']}/examples",
            )
        )
    check("examples", total_examples >= 15, f"count={total_examples}")

    envs = _items(
        api, token, f"/api/projects/{ECOMMERCE_CODE}/environments"
    )
    check("environments", len(envs) == 2, f"count={len(envs)}")

    datasources = _items(
        api, token, f"/api/projects/{ECOMMERCE_CODE}/datasources"
    )
    check("datasources", len(datasources) >= 1, f"count={len(datasources)}")

    variables = _items(
        api, token, f"/api/projects/{ECOMMERCE_CODE}/bank-variables"
    )
    check("bank_variables", len(variables) >= 4, f"count={len(variables)}")

    operations = _items(
        api, token, f"/api/projects/{ECOMMERCE_CODE}/bank-operations"
    )
    check("bank_operations", len(operations) == 2, f"count={len(operations)}")

    try:
        op_count = verify_datasource_and_ops(api, token, ECOMMERCE_CODE)
        check("datasource_and_ops", True, f"operations={op_count}")
    except Exception as err:  # noqa: BLE001 - report as verify failure
        check("datasource_and_ops", False, str(err))

    if not args.skip_traffic:
        logs = api.request(
            "GET",
            f"/api/projects/{ECOMMERCE_CODE}/logs?page_size=1",
            token=token,
            expected=(200,),
        )
        log_total = logs.get("total", 0) if isinstance(logs, dict) else 0
        check("logs", log_total > 0, f"total={log_total}")

    if not args.skip_ai:
        providers = api.request(
            "GET", "/api/ai/providers", token=token, expected=(200,)
        )
        provider_count = len(providers) if isinstance(providers, list) else 0
        check("ai_providers", provider_count >= 1, f"count={provider_count}")
        if isinstance(providers, list) and providers:
            probe = api.request(
                "POST",
                f"/api/ai/providers/{providers[0]['id']}/test",
                {},
                token=token,
                expected=(200,),
            )
            ok = isinstance(probe, dict) and bool(probe.get("ok"))
            detail = probe.get("detail", "") if isinstance(probe, dict) else ""
            check("ai_provider_test", ok, str(detail))

    if failures:
        raise RuntimeError("verify failed: " + "; ".join(failures))
    print("verify: all checks passed")


def print_rollback(args: argparse.Namespace) -> None:
    print("")
    print("回滚命令（把 <admin-JWT> 换成管理员登录 token）：")
    print(
        f"  curl -s -X PUT {args.base_url}/api/system/settings/outbound_allow_private "
        '-H "Authorization: Bearer <admin-JWT>" -H \'Content-Type: application/json\' '
        '-d \'{"value":"false"}\''
    )
    print(
        f"  curl -s -X PUT {args.base_url}/api/system/settings/outbound_allowlist "
        '-H "Authorization: Bearer <admin-JWT>" -H \'Content-Type: application/json\' '
        '-d \'{"value":""}\''
    )
    print(
        f"  docker exec {args.demo_db_container} psql -U {args.demo_db_user} "
        f"-d postgres -c 'DROP DATABASE IF EXISTS {args.demo_db_name};'"
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Seed SimMock dev database with representative test data."
    )
    parser.add_argument(
        "--stage",
        action="append",
        choices=STAGE_ORDER + ["all"],
        help="Stage to run (repeatable). Default: all.",
    )
    parser.add_argument("--fresh", action="store_true", help="Delete and recreate demo projects.")
    parser.add_argument("--skip-ai", action="store_true", help="Skip AI assistant configuration.")
    parser.add_argument("--skip-traffic", action="store_true", help="Skip mock traffic generation.")
    parser.add_argument("--verify-only", action="store_true", help="Only run the verify stage.")
    parser.add_argument("--base-url", default=DEFAULT_BASE_URL)
    parser.add_argument("--admin-user", default=DEFAULT_ADMIN_USER)
    parser.add_argument("--admin-password", default=DEFAULT_ADMIN_PASSWORD)
    parser.add_argument("--demo-db-container", default=DEFAULT_DEMO_DB_CONTAINER)
    parser.add_argument("--demo-db-name", default=DEFAULT_DEMO_DB_NAME)
    parser.add_argument(
        "--force-demo-db",
        action="store_true",
        help="Allow DROP/CREATE against a non-default demo database name.",
    )
    parser.add_argument("--demo-db-port", type=int, default=DEFAULT_DEMO_DB_PORT)
    parser.add_argument("--demo-db-user", default=DEFAULT_DEMO_DB_USER)
    parser.add_argument("--demo-db-password", default=DEFAULT_DEMO_DB_PASSWORD)
    parser.add_argument("--ai-base-url", default=DEFAULT_AI_BASE_URL)
    parser.add_argument("--ai-model", default=DEFAULT_AI_MODEL)
    args = parser.parse_args(argv)

    if args.verify_only:
        stages = ["verify"]
    elif args.stage:
        stages = STAGE_ORDER if "all" in args.stage else args.stage
    else:
        stages = STAGE_ORDER
    if args.skip_ai:
        stages = [stage for stage in stages if stage != "ai"]
    if args.skip_traffic:
        stages = [stage for stage in stages if stage != "traffic"]

    api = Api(args.base_url)
    token: str | None = None

    for stage in stages:
        if stage == "preflight":
            token = stage_preflight(api, args)
            print("OK stage=preflight")
            continue
        if token is None:
            token = stage_preflight(api, args)
            print("OK stage=preflight")
        handler = globals().get(f"stage_{stage.replace('-', '_')}")
        if handler is None:
            print(f"ERROR stage={stage}: not implemented yet", file=sys.stderr)
            return 1
        STATS.update(created=0, skipped=0)
        handler(api, token, args)  # type: ignore[misc]
        print(f"OK stage={stage}")

    print_rollback(args)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
