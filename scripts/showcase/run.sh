#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
BACKEND_URL="${BACKEND_URL:-http://localhost:8000}"
FRONTEND_URL="${FRONTEND_URL:-http://localhost:5173}"
WORK="scripts/showcase/.work"
SEED="$WORK/seed.json"

# 本机依赖预检：node / Playwright / ffmpeg / Pillow / 字体。
# macOS 是本仓库的实测平台；Linux 需把 ffmpeg 放进 PATH，并安装 CJK 字体
#（fonts-noto-cjk 或 fonts-wqy-zenhei）。
command -v node >/dev/null || { echo "node not found (need >= 18)"; exit 1; }
node -e 'const [major] = process.versions.node.split(".").map(Number); if (major < 18) { console.error(`node ${process.versions.node} too old; need >= 18`); process.exit(1) }'
test -f frontend/node_modules/playwright/package.json || { echo "Playwright missing: run npm install in frontend/"; exit 1; }
backend/.venv/bin/python - <<'PY'
import sys
sys.path.insert(0, "scripts/showcase")
import build_assets
print("ffmpeg:", build_assets.find_ffmpeg())
for lang in ("zh", "en"):
    print("font:", lang, build_assets.load_font(lang).path)
PY

curl -fsS "$BACKEND_URL/api/health" >/dev/null || { echo "backend not ready: $BACKEND_URL"; exit 1; }
curl -fsS "$FRONTEND_URL/" >/dev/null || { echo "frontend not ready: $FRONTEND_URL"; exit 1; }

# 前置检查：管理员可登录；打印已有 showcase 项目数（幂等复用，不报错）
backend/.venv/bin/python - "$BACKEND_URL" <<'PY'
import json, sys, urllib.request
base = sys.argv[1].rstrip("/")
def call(path, payload=None, token=None):
    data = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = "Bearer " + token
    req = urllib.request.Request(base + path, data=data, headers=headers)
    return json.loads(urllib.request.urlopen(req).read())
tok = call("/api/auth/login", {"username": "admin", "password": "SimMockDev!2026"})["access_token"]
projects = call("/api/projects?search=showcase-", token=tok)
items = projects.get("items", projects) if isinstance(projects, dict) else projects
existing = [p["code"] for p in items if p["code"].startswith("showcase-")]
print("admin login ok; existing showcase projects:", existing or "none")
PY

backend/.venv/bin/python scripts/showcase/seed_demo.py --base-url "$BACKEND_URL" --frontend-url "$FRONTEND_URL" --username admin --password SimMockDev!2026 --out "$SEED"

python3 - "$SEED" <<'PY'
import json, sys
from pathlib import Path
p = Path(sys.argv[1])
assert p.exists(), "seed.json missing after seed_demo.py"
data = json.loads(p.read_text())
for lang in ("zh", "en"):
    assert lang in data.get("languages", {}), f"missing language: {lang}"
    bank = data["languages"][lang].get("bank") or {}
    assert bank.get("executed") is True, (
        f"{lang}: data bank operation did not run: {bank.get('error') or 'no error recorded'}"
    )
print("seed ok:", ", ".join(data["languages"]), "(data bank executed)")
PY

# 录制脚本先自检 seed 与场景定义，失败就不要开跑（避免录到一半才炸）。
node scripts/showcase/record.mjs --check --seed "$SEED"
node --test scripts/showcase/scenes.test.mjs

node scripts/showcase/record.mjs --lang zh --seed "$SEED" --out "$WORK"
node scripts/showcase/record.mjs --lang en --seed "$SEED" --out "$WORK"
backend/.venv/bin/python scripts/showcase/build_assets.py --work "$WORK" --out docs/showcase/assets
backend/.venv/bin/python -m pytest scripts/showcase --noconftest -q
echo "showcase assets rebuilt"
