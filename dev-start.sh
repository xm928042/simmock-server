#!/usr/bin/env bash
# SimMock Server 本地开发启动脚本：PostgreSQL(Docker) + Rust 后端(Axum) + Vue 前端(Vite)。
# 用法：./dev-start.sh            （前台运行，Ctrl+C 一并停止后端/前端，PG 容器保留）
#       STOP_PG=1 ./dev-start.sh  （退出时同时停止 PG 容器）
#
# 可用环境变量覆盖：
#   DATABASE_URL        外部 PostgreSQL 连接串；设置后不再启动 Docker PG 容器
#   PG_PORT             Docker PG 映射到宿主的端口（默认 15433，避开 simmock-pg-test 的 15432）
#   BACKEND_PORT        后端端口（默认 8000；vite 代理固定指向 8000，改动需同步 vite.config.ts）
#   FRONTEND_PORT       前端端口（默认 5173，唯一前端入口）
#   SIMMOCK_JWT_SECRET / SIMMOCK_MASTER_KEY   开发期默认值仅限本机，严禁用于生产
#   DEV_ADMIN_USER / DEV_ADMIN_PASSWORD       首次自动初始化的超级管理员
set -euo pipefail
set -m  # 后台任务各自成进程组，退出时整组回收（cargo/vite 孙进程不留孤儿）

ROOT="$(cd "$(dirname "$0")" && pwd)"
BACKEND_PORT="${BACKEND_PORT:-8000}"
FRONTEND_PORT="${FRONTEND_PORT:-5173}"
PG_PORT="${PG_PORT:-15433}"
PG_CONTAINER="simmock-pg-dev"
PG_USER="simmock"
PG_PASSWORD="simmock_dev"
PG_DB="simmock"
DEV_ADMIN_USER="${DEV_ADMIN_USER:-admin}"
DEV_ADMIN_PASSWORD="${DEV_ADMIN_PASSWORD:-SimMockDev!2026}"
BACKEND_PID=""
FRONTEND_PID=""
CLEANED=0

export PATH="$HOME/.cargo/bin:$PATH"

cleanup() {
  [ "$CLEANED" = 1 ] && return 0
  CLEANED=1
  trap - EXIT INT TERM
  local pid
  for pid in "$FRONTEND_PID" "$BACKEND_PID"; do
    [ -n "$pid" ] || continue
    kill -TERM -- "-$pid" 2>/dev/null || kill -TERM "$pid" 2>/dev/null || true
  done
  for _ in 1 2 3 4 5; do
    local any=0
    for pid in "$FRONTEND_PID" "$BACKEND_PID"; do
      [ -n "$pid" ] || continue
      if kill -0 "$pid" 2>/dev/null; then any=1; fi
    done
    [ "$any" = 1 ] || break
    sleep 1
  done
  for pid in "$FRONTEND_PID" "$BACKEND_PID"; do
    [ -n "$pid" ] || continue
    kill -KILL -- "-$pid" 2>/dev/null || kill -KILL "$pid" 2>/dev/null || true
  done
  if [ "${STOP_PG:-0}" = 1 ] && [ -z "${EXTERNAL_DB:-}" ]; then
    docker stop "$PG_CONTAINER" >/dev/null 2>&1 || true
  fi
  echo "Stopped."
}
trap cleanup EXIT
trap 'cleanup; exit 130' INT
trap 'cleanup; exit 143' TERM

require_free_port() {
  local port="$1" name="$2" pid
  pid="$(lsof -nP -iTCP:"$port" -sTCP:LISTEN -t 2>/dev/null | head -n 1 || true)"
  if [ -n "$pid" ]; then
    echo "ERROR: $name 端口 $port 已被占用（PID ${pid}）：" >&2
    ps -o pid=,command= -p "$pid" >&2 || true
    exit 1
  fi
}

wait_http() {
  local url="$1" name="$2" seconds="$3" i=0
  while [ "$i" -lt "$seconds" ]; do
    curl -sf --max-time 2 -o /dev/null "$url" && return 0
    # 进程已死则不再空等
    i=$((i + 1))
    sleep 1
  done
  echo "ERROR: $name 在 ${seconds}s 内未就绪（${url}）" >&2
  return 1
}

alive() {
  local stat
  stat="$(ps -o stat= -p "$1" 2>/dev/null || true)"
  [ -n "$stat" ] && [ "${stat#Z}" = "$stat" ]
}

echo "=== 1. 端口预检 ==="
require_free_port "$BACKEND_PORT" backend
require_free_port "$FRONTEND_PORT" frontend
echo "ports free: backend=$BACKEND_PORT frontend=$FRONTEND_PORT"

echo ""
echo "=== 2. PostgreSQL ==="
if [ -n "${DATABASE_URL:-}" ]; then
  EXTERNAL_DB=1
  echo "使用外部 DATABASE_URL（不启动 Docker 容器）"
else
  command -v docker >/dev/null || { echo "ERROR: 未找到 docker，请安装或设置 DATABASE_URL" >&2; exit 1; }
  docker info >/dev/null 2>&1 || { echo "ERROR: Docker daemon 未运行，请先启动 Docker Desktop" >&2; exit 1; }
  if docker ps --format '{{.Names}}' | grep -qx "$PG_CONTAINER"; then
    echo "$PG_CONTAINER already running"
  elif docker ps -a --format '{{.Names}}' | grep -qx "$PG_CONTAINER"; then
    docker start "$PG_CONTAINER" >/dev/null
    echo "Started existing $PG_CONTAINER"
  else
    require_free_port "$PG_PORT" postgres
    docker run -d --name "$PG_CONTAINER" \
      -p "127.0.0.1:$PG_PORT:5432" \
      -e POSTGRES_USER="$PG_USER" -e POSTGRES_PASSWORD="$PG_PASSWORD" -e POSTGRES_DB="$PG_DB" \
      -v simmock_pg_dev_data:/var/lib/postgresql/data \
      postgres:16-alpine >/dev/null
    echo "Created $PG_CONTAINER (127.0.0.1:$PG_PORT)"
  fi
  i=0
  until docker exec "$PG_CONTAINER" pg_isready -U "$PG_USER" -d "$PG_DB" >/dev/null 2>&1; do
    i=$((i + 1))
    [ "$i" -ge 60 ] && { echo "ERROR: PostgreSQL 60s 内未就绪" >&2; exit 1; }
    sleep 1
  done
  # 容器已存在时端口以实际映射为准
  PG_PORT="$(docker port "$PG_CONTAINER" 5432/tcp | head -n 1 | sed 's/.*://')"
  export DATABASE_URL="postgres://$PG_USER:$PG_PASSWORD@127.0.0.1:$PG_PORT/$PG_DB"
fi
echo "PostgreSQL ready"

echo ""
echo "=== 3. Backend (cargo run :$BACKEND_PORT) ==="
export SIMMOCK_BIND_ADDR="0.0.0.0:$BACKEND_PORT"
export SIMMOCK_JWT_SECRET="${SIMMOCK_JWT_SECRET:-dev-only-jwt-secret-change-me-0123456789abcdef}"
export SIMMOCK_MASTER_KEY="${SIMMOCK_MASTER_KEY:-dev-only-master-key-change-me-0123456789abcdef}"
export SIMMOCK_SERVE_STATIC="false"   # 开发期前端由 vite(5173) 提供
export RUST_LOG="${RUST_LOG:-info}"
cd "$ROOT/backend"
cargo run --bin simmock-server &
BACKEND_PID=$!
echo "Backend PID: ${BACKEND_PID}（首次编译可能需数分钟）"
# 首次编译耗时长：等待上限 600s，期间进程死亡立即失败
i=0
until curl -sf --max-time 2 -o /dev/null "http://127.0.0.1:$BACKEND_PORT/api/health/ready"; do
  alive "$BACKEND_PID" || { echo "ERROR: 后端进程已退出，见上方日志" >&2; exit 1; }
  i=$((i + 1))
  [ "$i" -ge 600 ] && { echo "ERROR: 后端 600s 内未就绪" >&2; exit 1; }
  sleep 1
done
echo "Backend ready"

# 首次初始化超级管理员（仅用户表为空时成功；已初始化则 4xx，忽略）
if curl -s -o /dev/null -w '%{http_code}' -X POST "http://127.0.0.1:$BACKEND_PORT/api/auth/setup" \
  -H 'Content-Type: application/json' \
  -d "{\"username\":\"$DEV_ADMIN_USER\",\"password\":\"$DEV_ADMIN_PASSWORD\"}" | grep -q '^2'; then
  echo "已初始化超级管理员：$DEV_ADMIN_USER / $DEV_ADMIN_PASSWORD"
else
  echo "超级管理员已存在（沿用此前设置的账号密码）"
fi

echo ""
echo "=== 4. Frontend (vite :$FRONTEND_PORT) ==="
cd "$ROOT/frontend"
[ -d node_modules ] || npm install
npm run dev -- --strictPort --port "$FRONTEND_PORT" --host 127.0.0.1 &
FRONTEND_PID=$!
echo "Frontend PID: $FRONTEND_PID"
wait_http "http://127.0.0.1:$FRONTEND_PORT/" frontend 60 || exit 1

echo ""
echo "=== All services ready ==="
echo "Backend:  http://127.0.0.1:$BACKEND_PORT   (health: /api/health/ready)"
echo "Frontend: http://127.0.0.1:$FRONTEND_PORT"
echo "Login:    $DEV_ADMIN_USER / ${DEV_ADMIN_PASSWORD}（首次初始化账号）"
echo "DB:       ${DATABASE_URL//:$PG_PASSWORD@/:***@}"
echo "Press Ctrl+C to stop."

while :; do
  alive "$BACKEND_PID" || { echo "ERROR: backend 已退出" >&2; exit 1; }
  alive "$FRONTEND_PID" || { echo "ERROR: frontend 已退出" >&2; exit 1; }
  sleep 1
done
