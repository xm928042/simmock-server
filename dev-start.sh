#!/usr/bin/env bash
# SimMock Server 本地开发启动脚本：PostgreSQL(Docker) + Rust 后端(Axum) + Vue 前端(Vite)。
# 用法：./dev-start.sh            （启动前自动关闭本项目已有前后端/代理服务再重启；Ctrl+C 一并停止，PG 容器保留）
#       STOP_PG=1 ./dev-start.sh  （退出时同时停止 PG 容器）
#
# 可用环境变量覆盖：
#   DATABASE_URL        外部 PostgreSQL 连接串；设置后不再启动 Docker PG 容器
#   PG_PORT             Docker PG 映射到宿主的端口（默认 15433，避开 simmock-pg-test 的 15432）
#   BACKEND_PORT        后端端口（默认 8000；vite 代理固定指向 8000，改动需同步 vite.config.ts）
#   FRONTEND_PORT       前端入口端口（默认 5173；HTTP/1.1 页面与 HTTP/2 gRPC 共用）
#   FRONTEND_INTERNAL_PORT  Vite 实际监听端口（默认 FRONTEND_PORT+1=5174，仅本机内部使用）
#   SIMMOCK_JWT_SECRET / SIMMOCK_MASTER_KEY   开发期默认值仅限本机，严禁用于生产
#   DEV_ADMIN_USER / DEV_ADMIN_PASSWORD       首次自动初始化的超级管理员
set -euo pipefail
set -m  # 后台任务各自成进程组，退出时整组回收（cargo/vite 孙进程不留孤儿）

ROOT="$(cd "$(dirname "$0")" && pwd)"
BACKEND_PORT="${BACKEND_PORT:-8000}"
FRONTEND_PORT="${FRONTEND_PORT:-5173}"
FRONTEND_INTERNAL_PORT="${FRONTEND_INTERNAL_PORT:-$((FRONTEND_PORT + 1))}"
PG_PORT="${PG_PORT:-15433}"
PG_CONTAINER="simmock-pg-dev"
PG_USER="simmock"
PG_PASSWORD="simmock_dev"
PG_DB="simmock"
DEV_ADMIN_USER="${DEV_ADMIN_USER:-admin}"
DEV_ADMIN_PASSWORD="${DEV_ADMIN_PASSWORD:-SimMockDev!2026}"
BACKEND_PID=""
FRONTEND_PID=""
PROXY_PID=""
CLEANED=0

if [ "$FRONTEND_INTERNAL_PORT" = "$FRONTEND_PORT" ]; then
  echo "ERROR: FRONTEND_INTERNAL_PORT ($FRONTEND_INTERNAL_PORT) 不能与 FRONTEND_PORT 相同" >&2
  exit 1
fi
if [ "$FRONTEND_INTERNAL_PORT" = "$BACKEND_PORT" ] || [ "$FRONTEND_PORT" = "$BACKEND_PORT" ]; then
  echo "ERROR: 前端端口 ($FRONTEND_PORT / $FRONTEND_INTERNAL_PORT) 不能与 BACKEND_PORT ($BACKEND_PORT) 相同" >&2
  exit 1
fi

export PATH="$HOME/.cargo/bin:$PATH"

cleanup() {
  [ "$CLEANED" = 1 ] && return 0
  CLEANED=1
  trap - EXIT INT TERM
  local pid
  for pid in "$PROXY_PID" "$FRONTEND_PID" "$BACKEND_PID"; do
    [ -n "$pid" ] || continue
    kill -TERM -- "-$pid" 2>/dev/null || kill -TERM "$pid" 2>/dev/null || true
  done
  for _ in 1 2 3 4 5; do
    local any=0
    for pid in "$PROXY_PID" "$FRONTEND_PID" "$BACKEND_PID"; do
      [ -n "$pid" ] || continue
      if kill -0 "$pid" 2>/dev/null; then any=1; fi
    done
    [ "$any" = 1 ] || break
    sleep 1
  done
  for pid in "$PROXY_PID" "$FRONTEND_PID" "$BACKEND_PID"; do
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
  local url="$1" name="$2" seconds="$3" pid="${4:-}" i=0
  while [ "$i" -lt "$seconds" ]; do
    curl -sf --max-time 2 -o /dev/null "$url" && return 0
    if [ -n "$pid" ] && ! alive "$pid"; then
      echo "ERROR: $name 进程已退出（PID ${pid}）" >&2
      return 1
    fi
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

PROTECTED_PIDS=" "
collect_ancestor_pids() {
  local cur="$$"
  local next
  local depth=0
  PROTECTED_PIDS=" "
  while [ -n "$cur" ] && [ "$cur" -gt 1 ] 2>/dev/null && [ "$depth" -lt 64 ]; do
    PROTECTED_PIDS="${PROTECTED_PIDS}${cur} "
    next="$(ps -o ppid= -p "$cur" 2>/dev/null | tr -d '[:space:]' || true)"
    if [ -z "$next" ] || [ "$next" = "$cur" ]; then
      break
    fi
    cur="$next"
    depth=$((depth + 1))
  done
}

is_protected_pid() {
  case "$PROTECTED_PIDS" in
    *" $1 "*) return 0 ;;
    *) return 1 ;;
  esac
}

pid_cwd() {
  lsof -a -p "$1" -d cwd -Fn 2>/dev/null | sed -n 's/^n//p' | head -n 1 || true
}

is_pid_in_root() {
  local cwd
  cwd="$(pid_cwd "$1")"
  [ -n "$cwd" ] && { [ "$cwd" = "$ROOT" ] || [ "${cwd#"$ROOT"/}" != "$cwd" ]; }
}

is_own_server_script() {
  local pid="$1" cmd="$2"
  case "$cmd" in
    *"$ROOT/dev-start.sh"|*"$ROOT/dev-start.sh "*) return 0 ;;
    *"/dev-start.sh"|*"/dev-start.sh "*|"dev-start.sh"|"dev-start.sh "*)
      is_pid_in_root "$pid" && return 0
      ;;
  esac
  return 1
}

is_own_server_cmd() {
  local pid="$1" cmd="$2"
  case "$cmd" in
    *"$ROOT/scripts/dev-proxy.mjs"*|*"$ROOT/frontend/node_modules/.bin/vite"*|*"$ROOT/frontend/"*"vite"*) return 0 ;;
    *"$ROOT/backend/target/debug/simmock-server"|*"$ROOT/backend/target/debug/simmock-server "*) return 0 ;;
    *"$ROOT/backend/target/release/simmock-server"|*"$ROOT/backend/target/release/simmock-server "*) return 0 ;;
    *"scripts/dev-proxy.mjs"*|*"dev-proxy.mjs"*)
      is_pid_in_root "$pid" && return 0
      ;;
    *"target/debug/simmock-server"|*"target/debug/simmock-server "*|*"target/release/simmock-server"|*"target/release/simmock-server "*)
      is_pid_in_root "$pid" && return 0
      ;;
    *"cargo run --bin simmock-server"*)
      is_pid_in_root "$pid" && return 0
      ;;
    *"vite"*)
      is_pid_in_root "$pid" && return 0
      ;;
  esac
  return 1
}

stop_pids() {
  local label="$1"
  shift
  local targets=""
  local pid cmd i any
  for pid in "$@"; do
    [ -n "$pid" ] || continue
    is_protected_pid "$pid" && continue
    alive "$pid" || continue
    case " $targets " in
      *" $pid "*) continue ;;
    esac
    targets="${targets:+$targets }$pid"
    cmd="$(ps -o command= -p "$pid" 2>/dev/null || true)"
    echo "Stopping existing $label (PID $pid): $cmd"
  done
  [ -n "$targets" ] || return 0
  for pid in $targets; do
    kill -TERM "$pid" 2>/dev/null || true
  done
  i=0
  while [ "$i" -lt 25 ]; do
    any=0
    for pid in $targets; do
      if alive "$pid"; then
        any=1
      fi
    done
    [ "$any" = 0 ] && return 0
    sleep 0.2
    i=$((i + 1))
  done
  for pid in $targets; do
    if alive "$pid"; then
      echo "Force killing $label (PID $pid)"
      kill -KILL "$pid" 2>/dev/null || true
    fi
  done
  sleep 0.2
}

check_port_ownership() {
  local port="$1" name="$2" port_pids pid cmd
  port_pids="$(lsof -nP -iTCP:"$port" -sTCP:LISTEN -t 2>/dev/null || true)"
  for pid in $port_pids; do
    [ -n "$pid" ] || continue
    is_protected_pid "$pid" && continue
    cmd="$(ps -o command= -p "$pid" 2>/dev/null || true)"
    if ! is_own_server_cmd "$pid" "$cmd"; then
      echo "ERROR: $name 端口 $port 已被其他进程占用（PID ${pid}）：" >&2
      echo "  $cmd" >&2
      exit 1
    fi
  done
}

stop_existing_services() {
  collect_ancestor_pids

  # Fail fast before killing anything if any target port belongs to an unrelated process.
  check_port_ownership "$BACKEND_PORT" backend
  check_port_ownership "$FRONTEND_PORT" frontend
  check_port_ownership "$FRONTEND_INTERNAL_PORT" vite-internal

  local script_pids="" orphan_pids="" pid cmd line
  while IFS= read -r line; do
    [ -n "$line" ] || continue
    pid="$(printf '%s\n' "$line" | awk '{print $1}')"
    cmd="$(printf '%s\n' "$line" | sed 's/^[[:space:]]*[0-9][0-9]*[[:space:]]*//')"
    [ -n "$pid" ] || continue
    is_protected_pid "$pid" && continue
    if is_own_server_script "$pid" "$cmd"; then
      script_pids="${script_pids:+$script_pids }$pid"
    fi
  done <<EOF
$(ps -eo pid=,command= 2>/dev/null || true)
EOF

  if [ -n "$script_pids" ]; then
    # shellcheck disable=SC2086
    stop_pids "dev-start.sh" $script_pids
  fi

  local port port_pids own_port_pids=""
  for port in "$BACKEND_PORT" "$FRONTEND_PORT" "$FRONTEND_INTERNAL_PORT"; do
    port_pids="$(lsof -nP -iTCP:"$port" -sTCP:LISTEN -t 2>/dev/null || true)"
    for pid in $port_pids; do
      [ -n "$pid" ] || continue
      is_protected_pid "$pid" && continue
      cmd="$(ps -o command= -p "$pid" 2>/dev/null || true)"
      if is_own_server_cmd "$pid" "$cmd"; then
        own_port_pids="${own_port_pids:+$own_port_pids }$pid"
      else
        echo "ERROR: 端口 $port 已被其他进程占用（PID ${pid}）：" >&2
        echo "  $cmd" >&2
        exit 1
      fi
    done
  done
  if [ -n "$own_port_pids" ]; then
    # shellcheck disable=SC2086
    stop_pids "simmock-server service" $own_port_pids
  fi

  while IFS= read -r line; do
    [ -n "$line" ] || continue
    pid="$(printf '%s\n' "$line" | awk '{print $1}')"
    cmd="$(printf '%s\n' "$line" | sed 's/^[[:space:]]*[0-9][0-9]*[[:space:]]*//')"
    [ -n "$pid" ] || continue
    is_protected_pid "$pid" && continue
    if is_own_server_cmd "$pid" "$cmd"; then
      orphan_pids="${orphan_pids:+$orphan_pids }$pid"
    fi
  done <<EOF
$(ps -eo pid=,command= 2>/dev/null || true)
EOF

  if [ -n "$orphan_pids" ]; then
    # shellcheck disable=SC2086
    stop_pids "simmock-server orphan" $orphan_pids
  fi

  local wait_i=0
  while [ "$wait_i" -lt 25 ]; do
    if ! lsof -nP -iTCP:"$BACKEND_PORT" -sTCP:LISTEN >/dev/null 2>&1 \
      && ! lsof -nP -iTCP:"$FRONTEND_PORT" -sTCP:LISTEN >/dev/null 2>&1 \
      && ! lsof -nP -iTCP:"$FRONTEND_INTERNAL_PORT" -sTCP:LISTEN >/dev/null 2>&1; then
      break
    fi
    sleep 0.2
    wait_i=$((wait_i + 1))
  done
}

echo "=== 1. 端口预检（自动重启已有本项目服务） ==="
stop_existing_services
require_free_port "$BACKEND_PORT" backend
require_free_port "$FRONTEND_PORT" frontend
require_free_port "$FRONTEND_INTERNAL_PORT" vite-internal
echo "ports free: backend=$BACKEND_PORT frontend=$FRONTEND_PORT vite-internal=$FRONTEND_INTERNAL_PORT"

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
export SIMMOCK_BIND_ADDR="${SIMMOCK_BIND_ADDR:-127.0.0.1:$BACKEND_PORT}"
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
echo "=== 4. Frontend (vite :$FRONTEND_INTERNAL_PORT + dev-proxy :$FRONTEND_PORT) ==="
cd "$ROOT/frontend"
[ -d node_modules ] || npm install
npm run dev -- --strictPort --port "$FRONTEND_INTERNAL_PORT" --host 127.0.0.1 &
FRONTEND_PID=$!
echo "Vite PID: $FRONTEND_PID (internal :$FRONTEND_INTERNAL_PORT)"
wait_http "http://127.0.0.1:$FRONTEND_INTERNAL_PORT/" vite 60 "$FRONTEND_PID" || exit 1

# 入口代理：5173 同时承接 HTTP/1.1（透传 Vite）与 HTTP/2 gRPC（h2c 转发后端 :8000）
PROXY_PORT="$FRONTEND_PORT" PROXY_HOST=127.0.0.1 \
  VITE_INTERNAL_PORT="$FRONTEND_INTERNAL_PORT" VITE_HOST=127.0.0.1 \
  BACKEND_PORT="$BACKEND_PORT" BACKEND_HOST=127.0.0.1 \
  node "$ROOT/scripts/dev-proxy.mjs" &
PROXY_PID=$!
echo "Frontend proxy PID: $PROXY_PID (entry :$FRONTEND_PORT, HTTP/1.1 + gRPC h2c)"
wait_http "http://127.0.0.1:$FRONTEND_PORT/" frontend 30 "$PROXY_PID" || exit 1

echo ""
echo "=== All services ready ==="
echo "Backend:  http://127.0.0.1:$BACKEND_PORT   (health: /api/health/ready)"
echo "Frontend: http://127.0.0.1:$FRONTEND_PORT   (gRPC h2c 同端口，SimMock / gRPC 客户端关 TLS 直连)"
echo "Login:    $DEV_ADMIN_USER / ${DEV_ADMIN_PASSWORD}（首次初始化账号）"
echo "DB:       $(printf '%s' "$DATABASE_URL" | sed -E 's#(://[^:/@]+:)[^@]*@#\1***@#')"
echo "Press Ctrl+C to stop."

while :; do
  alive "$BACKEND_PID" || { echo "ERROR: backend 已退出" >&2; exit 1; }
  alive "$FRONTEND_PID" || { echo "ERROR: frontend 已退出" >&2; exit 1; }
  alive "$PROXY_PID" || { echo "ERROR: frontend dev-proxy 已退出" >&2; exit 1; }
  sleep 1
done
