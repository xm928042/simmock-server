"""幂等创建中英双语展示项目，供 README 素材录制使用。

只通过后端公开 API 建数据；不直接写库、不改系统设置。
"""

from __future__ import annotations

import argparse
import json
import sqlite3
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

from showcase_spec import PROJECT_SPECS

ORDER_TEMPLATE = """{
  "code": 0,
  "env": "${vars.global.env_name}",
  "order_no": "${default(vars.interface.order_no, 'SO-1000')}",
  "data": {
    "items": ["${repeat(5)}", {
      "index": "${index1}",
      "no": "SO-${1000 + index1}",
      "status": "${'paid' if index % 2 == 0 else 'pending'}"
    }],
    "total": 5
  },
  "region": {"$if": "default(request.query.region, 'cn') == 'cn'", "$then": "CN", "$else": "US"}
}"""

CAPTURE_RULES = [
    {"var": "order_no", "path": "$.rows[0].order_no", "scope": "interface"},
    {"var": "order_status", "path": "$.rows[0].status", "scope": "global"},
]

# key -> (method, path, directory key)
API_DEFS = {
    "login": ("POST", "/login", "basic"),
    "health": ("GET", "/health", "basic"),
    "orders": ("GET", "/orders", "business"),
    "create_order": ("POST", "/orders", "business"),
    "order_detail": ("GET", "/orders/{id}", "business"),
    "delete_user": ("DELETE", "/users/{id}", "internal"),
}


class ApiError(RuntimeError):
    def __init__(self, status: int, body: str, url: str):
        super().__init__(f"HTTP {status} {url}: {body[:300]}")
        self.status = status
        self.body = body
        self.url = url


class ApiClient:
    def __init__(self, base_url: str):
        self.base_url = base_url.rstrip("/")
        self.token: str | None = None

    def _api(self, path: str) -> str:
        return f"{self.base_url}/api/v1{path}"

    def _request(self, method: str, url: str, payload: dict | None = None):
        data = None if payload is None else json.dumps(payload, ensure_ascii=False).encode("utf-8")
        headers = {"Content-Type": "application/json"}
        if self.token:
            headers["Authorization"] = "Bearer " + self.token
        req = urllib.request.Request(url, data=data, headers=headers, method=method)
        try:
            with urllib.request.urlopen(req, timeout=30) as resp:
                raw = resp.read()
        except urllib.error.HTTPError as exc:
            raise ApiError(exc.code, exc.read().decode("utf-8", "replace"), url) from None
        if not raw:
            return None
        return json.loads(raw)

    def login(self, username: str, password: str) -> str:
        body = self._request("POST", self._api("/auth/login"), {
            "username": username,
            "password": password,
        })
        self.token = body["access_token"]
        return self.token

    def get(self, path: str):
        return self._request("GET", self._api(path))

    def post(self, path: str, payload: dict):
        return self._request("POST", self._api(path), payload)


def find_by_code(projects: list[dict], code: str) -> dict | None:
    for project in projects:
        if project.get("code") == code:
            return project
    return None


def sqlite_path_guard(path: Path, allowed_dir: str = "") -> str:
    resolved = path.expanduser().resolve()
    if allowed_dir.strip():
        root = Path(allowed_dir).expanduser().resolve()
        if resolved != root and root not in resolved.parents:
            raise ValueError(
                f"SQLite path {resolved} is outside sqlite_data_dir {root}; "
                "pass --out under that directory or clear the setting"
            )
    if len(str(resolved)) > 100:
        raise ValueError("SQLite path exceeds 100 characters")
    return str(resolved)


def fetch_sqlite_data_dir(client: ApiClient) -> str:
    body = client.get("/system-settings")
    settings = body.get("settings", []) if isinstance(body, dict) else body
    for item in settings or []:
        if item.get("key") == "sqlite_data_dir":
            return item.get("effective") or ""
    return ""


def run_bank_operation(client, project_id: int, op_id: int, api_id: int) -> tuple[bool, str | None]:
    """跑一次数据银行操作；4xx 与空捕获都记录为可诊断失败，其余错误上抛。"""
    try:
        body = client.post(
            f"/projects/{project_id}/bank-operations/{op_id}/run",
            {"api_id": api_id, "write_project_vars": True},
        )
    except ApiError as exc:
        if not 400 <= exc.status < 500:
            raise
        return False, f"HTTP {exc.status}: {exc.body[:200]}"
    capture = (body or {}).get("capture") or {}
    missing = [
        rule["var"] for rule in CAPTURE_RULES
        if capture.get(rule["var"]) in (None, "")
    ]
    if missing:
        return False, f"captured variables empty: {', '.join(missing)}"
    return True, None


def order_template(project_spec: dict) -> str:
    return ORDER_TEMPLATE


def _walk_dirs(nodes: list[dict]):
    for node in nodes:
        yield node
        yield from _walk_dirs(node.get("children") or [])


def _find_existing_api(tree: dict, method: str, path: str) -> dict | None:
    candidates = []
    for directory in _walk_dirs(tree.get("directories") or []):
        candidates.extend(directory.get("apis") or [])
    candidates.extend(tree.get("root_apis") or [])
    for api in candidates:
        if api.get("method") == method and api.get("path") == path:
            return api
    return None


def _ensure_sqlite_db(db_path: Path) -> None:
    conn = sqlite3.connect(db_path)
    try:
        conn.execute(
            "CREATE TABLE IF NOT EXISTS orders ("
            "id INTEGER PRIMARY KEY, order_no TEXT NOT NULL, "
            "status TEXT NOT NULL, amount REAL NOT NULL)"
        )
        count = conn.execute("SELECT COUNT(*) FROM orders").fetchone()[0]
        if count == 0:
            rows = [
                (i, f"SO-{1000 + i}", "paid" if i % 2 == 0 else "pending", 100.0 + i)
                for i in range(1, 11)
            ]
            conn.executemany(
                "INSERT INTO orders (id, order_no, status, amount) VALUES (?, ?, ?, ?)",
                rows,
            )
        conn.commit()
    finally:
        conn.close()


def _hit(url: str) -> None:
    req = urllib.request.Request(url, headers={"Accept": "application/json"})
    with urllib.request.urlopen(req, timeout=30) as resp:
        resp.read()


def _items(page) -> list[dict]:
    if isinstance(page, dict):
        return page.get("items") or []
    return page or []


def seed_language(client: ApiClient, lang: str, spec: dict, work_dir: Path) -> dict:
    work_dir.mkdir(parents=True, exist_ok=True)
    code = spec["code"]

    projects = _items(client.get(f"/projects?search={urllib.parse.quote(code)}"))
    project = find_by_code(projects, code)
    if project is None:
        project = client.post("/projects", {
            "code": code,
            "name": spec["name"],
            "description": spec["description"],
            "is_public": False,
            "faker_locale": spec["faker_locale"],
        })

    tree = client.get(f"/projects/{project['id']}/tree")
    existing_dirs = {
        node["name"]: node
        for node in (tree.get("directories") or [])
        if node.get("parent_id") == 0
    }
    dirs_info: dict[str, dict] = {}
    for key, name in spec["dirs"].items():
        node = existing_dirs.get(name)
        if node is None:
            node = client.post(f"/projects/{project['id']}/directories", {
                "name": name,
                "parent_id": 0,
            })
        dirs_info[key] = {"id": node["id"], "name": node["name"]}

    apis_info: dict[str, dict] = {}
    for key, (method, path, dir_key) in API_DEFS.items():
        api = _find_existing_api(tree, method, path)
        if api is None:
            api = client.post(f"/projects/{project['id']}/apis", {
                "method": method,
                "path": path,
                "match_type": "template" if "{" in path else "exact",
                "priority": 100,
                "directory_id": dirs_info[dir_key]["id"],
                "name": spec["apis"][key],
            })
        apis_info[key] = {"id": api["id"], "path": api["path"], "name": api["name"]}

    examples_info: dict[str, dict] = {}
    for key, api in apis_info.items():
        examples = client.get(f"/apis/{api['id']}/examples")
        default = next((ex for ex in examples if ex.get("is_default")), None)
        if default is None:
            body = ORDER_TEMPLATE if key == "orders" else json.dumps(
                {"code": 0, "ok": True}, ensure_ascii=False
            )
            default = client.post(f"/apis/{api['id']}/examples", {
                "name": spec["examples"]["default"],
                "status_code": 200,
                "response_headers": {"Content-Type": "application/json"},
                "response_body": body,
                "response_format": "json",
                "is_default": True,
            })
        if key == "orders":
            examples_info["default"] = {"id": default["id"], "name": default["name"]}

    orders_examples = client.get(f"/apis/{apis_info['orders']['id']}/examples")
    by_name = {ex["name"]: ex for ex in orders_examples}
    extra_specs = {
        "prod": {
            "match_headers": {"X-Env": {"operator": "equalTo", "value": "prod"}},
            "body": json.dumps({"source": "prod", "page": 1}),
        },
        "page2": {
            "match_query": {"page": {"operator": "equalTo", "value": "2"}},
            "body": json.dumps({"source": "default", "page": 2}),
        },
    }
    for key, extra in extra_specs.items():
        name = spec["examples"][key]
        example = by_name.get(name)
        if example is None:
            payload = {
                "name": name,
                "status_code": 200,
                "response_headers": {"Content-Type": "application/json"},
                "response_body": extra["body"],
                "response_format": "json",
                "is_default": False,
            }
            if "match_headers" in extra:
                payload["match_headers"] = extra["match_headers"]
            if "match_query" in extra:
                payload["match_query"] = extra["match_query"]
            example = client.post(f"/apis/{apis_info['orders']['id']}/examples", payload)
        examples_info[key] = {"id": example["id"], "name": example["name"]}

    db_path = sqlite_path_guard(work_dir / "showcase.db", fetch_sqlite_data_dir(client))
    _ensure_sqlite_db(Path(db_path))

    datasources = client.get(f"/projects/{project['id']}/datasources")
    ds_name = spec["bank"]["datasource"]
    datasource = next((d for d in datasources if d["name"] == ds_name), None)
    if datasource is None:
        datasource = client.post(f"/projects/{project['id']}/datasources", {
            "name": ds_name,
            "db_type": "sqlite",
            "host": "localhost",
            "database_name": db_path,
            "username": "",
            "password": "",
        })

    ops = _items(client.get(f"/projects/{project['id']}/bank-operations?page_size=200"))
    sql_name = spec["bank"]["sql_op"]
    sql_op = next((o for o in ops if o["name"] == sql_name), None)
    if sql_op is None:
        sql_op = client.post(f"/projects/{project['id']}/bank-operations", {
            "name": sql_name,
            "op_type": "db_query",
            "datasource_id": datasource["id"],
            "sql_text": "SELECT id, order_no, status, amount FROM orders ORDER BY id LIMIT 5",
            "capture_rules": CAPTURE_RULES,
            "is_write": False,
            "max_rows": 100,
        })

    http_name = spec["bank"]["http_op"]
    http_op = next((o for o in ops if o["name"] == http_name), None)
    if http_op is None:
        client.post(f"/projects/{project['id']}/bank-operations", {
            "name": http_name,
            "op_type": "http_request",
            "http_method": "GET",
            "http_url": f"{client.base_url}/mock/{code}/health",
            "is_write": False,
            "max_rows": 100,
        })

    variables = _items(client.get(f"/projects/{project['id']}/bank-variables?page_size=200"))
    if not any(v["name"] == "env_name" and v.get("scope") == "global" for v in variables):
        client.post(f"/projects/{project['id']}/bank-variables", {
            "name": "env_name",
            "value": "showcase",
            "scope": "global",
            "description": spec["bank"]["var_description"],
        })

    executed, error = run_bank_operation(
        client,
        project_id=project["id"],
        op_id=sql_op["id"],
        api_id=apis_info["orders"]["id"],
    )

    logs = client.get(f"/projects/{project['id']}/logs?page_size=1")
    total = logs.get("total", 0) if isinstance(logs, dict) else 0
    if total < 10:
        base = client.base_url
        for _ in range(20):
            _hit(f"{base}/mock/{code}/orders")
        for _ in range(5):
            _hit(f"{base}/mock/{code}/orders/1001")
        for _ in range(5):
            _hit(f"{base}/mock/{code}/health")

    return {
        "project": {"id": project["id"], "code": project["code"], "name": project["name"]},
        "dirs": dirs_info,
        "apis": {
            "orders": apis_info["orders"],
            "order_detail": apis_info["order_detail"],
        },
        "examples": examples_info,
        "bank": {
            "datasource_id": datasource["id"],
            "sql_op_id": sql_op["id"],
            "sql_op_name": sql_op["name"],
            "executed": executed,
            "error": error,
        },
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Seed bilingual showcase projects")
    parser.add_argument("--base-url", default="http://localhost:8000")
    parser.add_argument("--frontend-url", default="http://localhost:5173")
    parser.add_argument("--username", default="admin")
    parser.add_argument("--password", default="SimMockDev!2026")
    parser.add_argument("--out", default="scripts/showcase/.work/seed.json")
    args = parser.parse_args(argv)

    out = Path(args.out)
    work_dir = out.parent
    work_dir.mkdir(parents=True, exist_ok=True)

    client = ApiClient(args.base_url)
    client.login(args.username, args.password)

    doc = {
        "base_url": client.base_url,
        "frontend_url": args.frontend_url.rstrip("/"),
        "languages": {},
    }
    for lang, spec in PROJECT_SPECS.items():
        doc["languages"][lang] = seed_language(client, lang, spec, work_dir)

    out.write_text(json.dumps(doc, ensure_ascii=False, indent=2), encoding="utf-8")
    for lang, info in doc["languages"].items():
        print(lang, info["project"]["id"], info["project"]["code"])
    return 0


if __name__ == "__main__":
    sys.exit(main())
