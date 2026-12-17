#!/usr/bin/env bash
# 启动/停止本项目交付的康养知识图谱 Utopia 实例
# 用法:
#   ./examples/kangyang/scripts/start_utopia.sh start   # 默认：启动数据库容器与 Utopia 服务
#   ./examples/kangyang/scripts/start_utopia.sh stop    # 停止服务（数据库容器保留）
#   ./examples/kangyang/scripts/start_utopia.sh status  # 查看状态
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
KB_HOME="$ROOT/examples/kangyang"
DATA_DIR="$KB_HOME/utopia-state"
BIND="${UTOPIA_BIND_ADDR:-0.0.0.0:1516}"
WEB_DIST="$ROOT/web/dist"
PORT="${BIND##*:}"
BASE="http://127.0.0.1:${PORT}"
DB_CONTAINER="${UTOPIA_DB_CONTAINER:-utopia-kangyang-db}"
DB_IMAGE="${UTOPIA_DB_IMAGE:-pgvector/pgvector:pg17}"
PID_FILE="$KB_HOME/utopia-server.pid"
LOG_DIR="$KB_HOME/logs"
LOG_FILE="$LOG_DIR/utopia-server.log"
BIN="$ROOT/target/debug/utopia-server"
DB_URL="${UTOPIA_DATABASE_URL:-postgres://utopia:utopia@127.0.0.1:1517/utopia}"

cmd="${1:-start}"

status() {
  if curl -sf "$BASE/api/v1/health" >/dev/null 2>&1; then
    LAN_IP="$(hostname -I 2>/dev/null | awk '{print $1}')"
    echo "Utopia: 运行中 (监听 0.0.0.0:${PORT}；本机 $BASE；宿主机 ${LAN_IP:+http://${LAN_IP}:${PORT}})"
  else
    echo "Utopia: 未运行 ($BASE)"
  fi
  if docker ps --format '{{.Names}}' 2>/dev/null | grep -qx "$DB_CONTAINER"; then
    echo "数据库容器: 运行中 ($DB_CONTAINER, 127.0.0.1:1517)"
  else
    echo "数据库容器: 未运行 ($DB_CONTAINER)"
  fi
}

start_db() {
  if ! docker ps -a --format '{{.Names}}' 2>/dev/null | grep -qx "$DB_CONTAINER"; then
    echo "首次创建数据库容器 $DB_CONTAINER ..."
    if ! docker image inspect "$DB_IMAGE" >/dev/null 2>&1; then
      echo "本地缺少镜像 $DB_IMAGE，尝试拉取..."
      docker pull "$DB_IMAGE"
    fi
    docker run -d --name "$DB_CONTAINER" \
      -e POSTGRES_USER=utopia -e POSTGRES_PASSWORD=utopia -e POSTGRES_DB=utopia \
      -p 127.0.0.1:1517:5432 "$DB_IMAGE" >/dev/null
  elif ! docker ps --format '{{.Names}}' | grep -qx "$DB_CONTAINER"; then
    docker start "$DB_CONTAINER" >/dev/null
  fi
  for _ in $(seq 1 30); do
    if docker exec "$DB_CONTAINER" pg_isready -U utopia -d utopia >/dev/null 2>&1; then
      return 0
    fi
    sleep 1
  done
  echo "数据库未在 30 秒内就绪" >&2
  exit 1
}

start() {
  if curl -sf "$BASE/api/v1/health" >/dev/null 2>&1; then
    echo "Utopia 已在运行: $BASE"
    status
    exit 0
  fi
  mkdir -p "$DATA_DIR" "$LOG_DIR"
  start_db
  echo "启动 Utopia 服务 ($BASE)..."
  if [ -x "$BIN" ]; then
    (UTOPIA_DATABASE_URL="$DB_URL" UTOPIA_DATA_DIR="$DATA_DIR" \
      UTOPIA_WEB_DIST="$WEB_DIST" UTOPIA_BIND_ADDR="$BIND" nohup "$BIN" >"$LOG_FILE" 2>&1 & echo $! >"$PID_FILE")
  else
    (cd "$ROOT" && UTOPIA_DATABASE_URL="$DB_URL" UTOPIA_DATA_DIR="$DATA_DIR" \
      UTOPIA_WEB_DIST="$WEB_DIST" UTOPIA_BIND_ADDR="$BIND" nohup cargo run -p utopia-server >"$LOG_FILE" 2>&1 & echo $! >"$PID_FILE")
  fi
  for _ in $(seq 1 90); do
    if curl -sf "$BASE/api/v1/health" >/dev/null 2>&1; then
      LAN_IP="$(hostname -I 2>/dev/null | awk '{print $1}')"
      echo "Utopia 启动成功: $BASE"
      [ -n "${LAN_IP:-}" ] && echo "宿主机/局域网访问: http://${LAN_IP}:${PORT}"
      echo "登录账号: admin@kangyang.local / kangyang12345（仅本地演示，公网部署前请改密）"
      echo "日志: $LOG_FILE"
      exit 0
    fi
    sleep 1
  done
  echo "Utopia 启动超时，请查看日志: $LOG_FILE" >&2
  exit 1
}

stop() {
  if [ -f "$PID_FILE" ]; then
    pid="$(cat "$PID_FILE" || true)"
    if [ -n "${pid:-}" ] && kill -0 "$pid" 2>/dev/null; then
      kill "$pid" || true
      echo "已停止 Utopia 服务 (pid $pid)"
    fi
    rm -f "$PID_FILE"
  else
    # 兼容未通过脚本启动的情况
    pkill -f "target/debug/utopia-server" 2>/dev/null || true
    pkill -f "cargo run -p utopia-server" 2>/dev/null || true
    echo "已请求停止 utopia-server 进程"
  fi
  echo "数据库容器 $DB_CONTAINER 保留运行；如需停止: docker stop $DB_CONTAINER"
}

case "$cmd" in
  start) start ;;
  stop) stop ;;
  status) status ;;
  *) echo "用法: $0 {start|stop|status}" >&2; exit 2 ;;
esac
