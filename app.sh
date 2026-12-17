#!/usr/bin/env bash
# OntoNexus 根目录一键启停入口：Docker 组件由 docker/ 下的 Compose 管理，
# 本机运行已构建的 release 后端和前端开发服务。默认监听 0.0.0.0。
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
DOCKER_DIR="$ROOT_DIR/docker"
DOCKER_ENV="$DOCKER_DIR/.env"
DOCKER_ENV_EXAMPLE="$DOCKER_DIR/.env.example"
STATE_DIR="$ROOT_DIR/.app"
LOG_DIR="$STATE_DIR/logs"
WEB_DIR="$ROOT_DIR/web"
BIN_DIR="$STATE_DIR/bin"
SERVER_BIN="$BIN_DIR/ontonexus-server"

API_BIND="${ONTONEXUS_BIND_ADDR:-0.0.0.0:${ONTONEXUS_API_PORT:-1516}}"
API_PORT="${API_BIND##*:}"
API_CONNECT_HOST="${API_BIND%:*}"
case "$API_CONNECT_HOST" in
  "" | 0.0.0.0 | "[::]" | ::) API_CONNECT_HOST=127.0.0.1 ;;
esac
API_HEALTH_URL="http://${API_CONNECT_HOST}:${API_PORT}/api/v1/health"
WEB_HOST="${ONTONEXUS_WEB_HOST:-0.0.0.0}"
WEB_PORT="${ONTONEXUS_WEB_PORT:-5173}"
case "$WEB_HOST" in
  "" | 0.0.0.0 | "[::]" | ::) WEB_CONNECT_HOST=127.0.0.1 ;;
  *) WEB_CONNECT_HOST="$WEB_HOST" ;;
esac
WEB_READY_URL="http://${WEB_CONNECT_HOST}:${WEB_PORT}/"

cd "$ROOT_DIR"

usage() {
  cat <<'EOF'
OntoNexus 一键启停脚本

用法：./app.sh {build|start|stop|restart [api]|status|logs|help}

  build          编译 release 后端并安装到 .app/bin/，不重启服务
  start          启动 Docker 组件、后端和前端，首次启动自动构建后端；
                 自动清理遗留孤儿进程并结束占用应用端口的进程
  stop           停止前端、后端和数据库容器（保留数据卷），清理遗留进程
  restart        后端源码有变化时先构建，再重启全部组件
  restart api    后端源码有变化时先构建，再只重启后端
  status         查看数据库、进程与健康检查状态
  logs [组件]    持续查看日志：api、web、db、all（默认 all），Ctrl-C 退出
  help           显示本帮助

默认监听地址（可通过环境变量覆盖）：
  后端  ONTONEXUS_BIND_ADDR=0.0.0.0:1516
  前端  ONTONEXUS_WEB_HOST=0.0.0.0  ONTONEXUS_WEB_PORT=5173
  Docker 组件配置与端口在 docker/.env 中维护。
日志与 PID 文件位于 .app/。
EOF
}

die() {
  printf '错误：%s\n' "$*" >&2
  exit 1
}

prepare_path() {
  # 非交互 shell 往往没有加载 nvm/cargo 的 PATH，补上常见位置后再找 pnpm/node/cargo。
  local dir
  for dir in "$HOME/.cargo/bin" "$HOME"/.nvm/versions/node/*/bin "$HOME/.local/bin" /usr/local/bin; do
    if [[ -d "$dir" && ":$PATH:" != *":$dir:"* ]]; then
      PATH="$dir:$PATH"
    fi
  done
  export PATH
}

run_pnpm() {
  if command -v pnpm >/dev/null 2>&1; then
    pnpm "$@"
  elif command -v corepack >/dev/null 2>&1; then
    corepack pnpm "$@"
  else
    die "未找到 pnpm，请先安装 Node.js 20+ 与 pnpm。"
  fi
}

ensure_docker_env() {
  if [[ ! -f "$DOCKER_ENV" ]]; then
    [[ -f "$DOCKER_ENV_EXAMPLE" ]] || die "缺少 $DOCKER_ENV_EXAMPLE"
    cp -- "$DOCKER_ENV_EXAMPLE" "$DOCKER_ENV"
    chmod 600 "$DOCKER_ENV" 2>/dev/null || true
    echo "已从 docker/.env.example 生成 docker/.env"
  fi
}

# 读取 docker/.env 中的单项配置供后端生成连接串；显式环境变量优先于文件，
# 与 Compose 的取值顺序一致。在子 shell 中读取，避免覆盖调用者环境。
docker_env_value() {
  local key="$1" fallback="${2:-}" value=""
  if [[ -n "${!key:-}" ]]; then
    printf '%s' "${!key:-}"
    return
  fi
  ensure_docker_env
  value="$(
    set -a
    # shellcheck disable=SC1090
    source "$DOCKER_ENV" >/dev/null 2>&1 || true
    printf '%s' "${!key:-}"
  )"
  printf '%s' "${value:-$fallback}"
}

compose() {
  command -v docker >/dev/null 2>&1 || die "未找到 Docker，请先安装 Docker 与 Docker Compose。"
  docker compose version >/dev/null 2>&1 || die "未找到 docker compose 插件。"
  ensure_docker_env
  (cd "$DOCKER_DIR" && docker compose --env-file .env -f docker-compose.yml "$@")
}

normalize_port() {
  local port="$1" name="$2" value
  [[ "$port" =~ ^[0-9]+$ ]] || die "${name}端口无效：$port"
  [[ "$port" =~ ^0*([0-9]{1,5})$ ]] || die "${name}端口越界：$port"
  value=$((10#${BASH_REMATCH[1]}))
  ((value >= 1 && value <= 65535)) || die "${name}端口越界：$port"
  printf '%s\n' "$value"
}

verify_ports() {
  API_PORT="$(normalize_port "$API_PORT" 后端)"
  WEB_PORT="$(normalize_port "$WEB_PORT" 前端)"
  [[ "$API_PORT" != "$WEB_PORT" ]] || die "后端与前端不能使用同一端口：$API_PORT"
  API_BIND="${API_BIND%:*}:$API_PORT"
  API_HEALTH_URL="http://${API_CONNECT_HOST}:${API_PORT}/api/v1/health"
  WEB_READY_URL="http://${WEB_CONNECT_HOST}:${WEB_PORT}/"
}

database_url() {
  if [[ -n "${ONTONEXUS_DATABASE_URL:-}" ]]; then
    printf '%s' "$ONTONEXUS_DATABASE_URL"
    return
  fi
  local bind port password encoded
  bind="$(docker_env_value ONTONEXUS_DB_BIND 127.0.0.1:1517)"
  port="${bind##*:}"
  password="$(docker_env_value ONTONEXUS_DB_PASSWORD ontonexus)"
  if command -v python3 >/dev/null 2>&1; then
    encoded="$(python3 -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1], safe=""))' "$password")"
  else
    encoded="$password"
  fi
  printf 'postgres://ontonexus:%s@127.0.0.1:%s/ontonexus' "$encoded" "$port"
}

process_ticks() {
  local pid="$1" stat
  IFS= read -r stat <"/proc/$pid/stat" 2>/dev/null || return 1
  stat="${stat##*) }"
  set -- $stat
  printf '%s\n' "${20}"
}

process_running() {
  local pid="$1" stat=""
  [[ "$pid" =~ ^[0-9]+$ ]] || return 1
  kill -0 "$pid" 2>/dev/null || return 1
  IFS= read -r stat <"/proc/$pid/stat" 2>/dev/null || return 1
  stat="${stat##*) }"
  [[ -n "$stat" && "${stat:0:1}" != "Z" && "${stat:0:1}" != "X" ]]
}

proc_environ_has() {
  local pid="$1" needle="$2" entry
  [[ -r "/proc/$pid/environ" ]] || return 1
  while IFS= read -r -d '' entry; do
    [[ "$entry" == "$needle" ]] && return 0
  done <"/proc/$pid/environ" 2>/dev/null || true
  return 1
}

pid_is_ours() {
  local pid_file="$1" pid ticks name
  [[ -f "$pid_file" && -f "$pid_file.ticks" ]] || return 1
  read -r pid <"$pid_file" || return 1
  read -r ticks <"$pid_file.ticks" || return 1
  [[ "$pid" =~ ^[0-9]+$ && "$ticks" =~ ^[0-9]+$ ]] || return 1
  process_running "$pid" || return 1
  [[ "$(process_ticks "$pid" 2>/dev/null || true)" == "$ticks" ]] || return 1
  name="${pid_file##*/}"
  name="${name%.pid}"
  proc_environ_has "$pid" "ONTONEXUS_APP_SERVICE=$name" || return 1
  proc_environ_has "$pid" "ONTONEXUS_APP_ROOT=$ROOT_DIR" || return 1
}

clear_stale_state() {
  local pid_file="$STATE_DIR/$1.pid"
  if [[ -f "$pid_file" ]] && ! pid_is_ours "$pid_file"; then
    rm -f -- "$pid_file" "$pid_file.ticks"
  fi
}

ppid_of() {
  local pid="$1" stat
  IFS= read -r stat <"/proc/$pid/stat" 2>/dev/null || return 1
  stat="${stat##*) }"
  set -- $stat
  printf '%s' "$2"
}

is_protected_pid() {
  local candidate="$1" cur="$$"
  [[ "$candidate" =~ ^[0-9]+$ ]] || return 0
  ((candidate <= 1)) && return 0
  [[ "$candidate" == "$$" || "$candidate" == "$PPID" ]] && return 0
  while [[ "$cur" =~ ^[0-9]+$ ]] && ((cur > 1)); do
    [[ "$candidate" == "$cur" ]] && return 0
    cur="$(ppid_of "$cur" 2>/dev/null || true)"
  done
  return 1
}

protected_process_name() {
  case "${1,,}" in
    systemd | init | sshd | docker | dockerd | containerd | containerd-shim* | postgres | postmaster)
      return 0
      ;;
  esac
  return 1
}

proc_cmdline() {
  local pid="$1" cmd=""
  cmd="$(tr '\0' ' ' <"/proc/$pid/cmdline" 2>/dev/null || true)"
  cmd="${cmd:0:160}"
  printf '%s' "${cmd:-未知命令}"
}

managed_pids() {
  local service="${1:-all}" dir pid
  for dir in /proc/[0-9]*; do
    pid="${dir##*/}"
    [[ "$pid" =~ ^[0-9]+$ ]] || continue
    [[ -O "$dir" ]] || continue
    process_running "$pid" || continue
    proc_environ_has "$pid" "ONTONEXUS_APP_ROOT=$ROOT_DIR" || continue
    if [[ "$service" == "all" ]]; then
      if proc_environ_has "$pid" "ONTONEXUS_APP_SERVICE=api" ||
        proc_environ_has "$pid" "ONTONEXUS_APP_SERVICE=web"; then
        is_protected_pid "$pid" && continue
        printf '%s\n' "$pid"
      fi
    elif proc_environ_has "$pid" "ONTONEXUS_APP_SERVICE=$service"; then
      is_protected_pid "$pid" && continue
      printf '%s\n' "$pid"
    fi
  done
  return 0
}

orphan_managed_pids() {
  local -a recorded=()
  local name pid_file pid pgid sid rec skip
  for name in api web; do
    pid_file="$STATE_DIR/$name.pid"
    if pid_is_ours "$pid_file"; then
      read -r pid <"$pid_file"
      recorded+=("$pid")
    fi
  done
  while IFS= read -r pid; do
    [[ -n "$pid" ]] || continue
    skip=0
    if (( ${#recorded[@]} > 0 )); then
      pgid="$(ps -o pgid= -p "$pid" 2>/dev/null | tr -d ' ' || true)"
      sid="$(ps -o sid= -p "$pid" 2>/dev/null | tr -d ' ' || true)"
      for rec in "${recorded[@]}"; do
        if [[ "$pid" == "$rec" || "$pgid" == "$rec" || "$sid" == "$rec" ]]; then
          skip=1
          break
        fi
      done
    fi
    ((skip == 0)) && printf '%s\n' "$pid"
  done < <(managed_pids all 2>/dev/null || true)
}

listener_pids() {
  local port="$1"
  if command -v ss >/dev/null 2>&1; then
    { ss -H -ltnp "sport = :$port" 2>/dev/null || true; } |
      grep -oE 'pid=[0-9]+' | cut -d= -f2 | sort -un || true
    return 0
  fi
  if command -v fuser >/dev/null 2>&1; then
    { fuser -n tcp "$port" 2>/dev/null || true; } |
      tr -s ' ' '\n' | grep -E '^[0-9]+$' | sort -un || true
    return 0
  fi
  return 1
}

port_in_use() {
  local port="$1" listening=""
  if command -v ss >/dev/null 2>&1; then
    listening="$(ss -H -ltn "sport = :$port" 2>/dev/null || true)"
    [[ -n "$listening" ]]
    return
  fi
  if command -v fuser >/dev/null 2>&1; then
    fuser -s -n tcp "$port" >/dev/null 2>&1
    return
  fi
  (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null
}

pid_listens_on_port() {
  local pid="$1" port="$2" listener
  if ! command -v ss >/dev/null 2>&1 && ! command -v fuser >/dev/null 2>&1; then
    return 0
  fi
  while IFS= read -r listener; do
    [[ "$listener" == "$pid" ]] && return 0
  done < <(listener_pids "$port" 2>/dev/null || true)
  return 1
}

terminate_pids() {
  local -a pids=("$@")
  local pid i remaining
  (( ${#pids[@]} > 0 )) || return 0
  for pid in "${pids[@]}"; do
    process_running "$pid" || continue
    kill -TERM "$pid" 2>/dev/null || true
    kill -CONT "$pid" 2>/dev/null || true
  done
  for ((i = 0; i < 50; i++)); do
    remaining=0
    for pid in "${pids[@]}"; do
      if process_running "$pid"; then
        remaining=1
        break
      fi
    done
    if ((remaining == 0)); then
      return 0
    fi
    sleep 0.2
  done
  for pid in "${pids[@]}"; do
    process_running "$pid" || continue
    kill -KILL "$pid" 2>/dev/null || true
  done
  for ((i = 0; i < 25; i++)); do
    remaining=0
    for pid in "${pids[@]}"; do
      if process_running "$pid"; then
        remaining=1
        break
      fi
    done
    if ((remaining == 0)); then
      return 0
    fi
    sleep 0.2
  done
  return 1
}

cleanup_managed_processes() {
  local service="$1" label="${2:-$1}"
  local -a pids=()
  local pid pgid i
  mapfile -t pids < <(managed_pids "$service" 2>/dev/null || true)
  (( ${#pids[@]} > 0 )) || return 0

  echo "发现遗留的 ${label} 进程，自动清理："
  for pid in "${pids[@]}"; do
    process_running "$pid" || continue
    echo "  PID $pid：$(proc_cmdline "$pid")"
  done
  for pid in "${pids[@]}"; do
    process_running "$pid" || continue
    pgid="$(ps -o pgid= -p "$pid" 2>/dev/null | tr -d ' ' || true)"
    if [[ "$pgid" == "$pid" ]]; then
      kill -TERM -- "-$pid" 2>/dev/null || true
      kill -CONT -- "-$pid" 2>/dev/null || true
    else
      kill -TERM "$pid" 2>/dev/null || true
      kill -CONT "$pid" 2>/dev/null || true
    fi
  done
  for ((i = 0; i < 50; i++)); do
    mapfile -t pids < <(managed_pids "$service" 2>/dev/null || true)
    if (( ${#pids[@]} == 0 )); then
      return 0
    fi
    sleep 0.2
  done
  mapfile -t pids < <(managed_pids "$service" 2>/dev/null || true)
  for pid in "${pids[@]}"; do
    pgid="$(ps -o pgid= -p "$pid" 2>/dev/null | tr -d ' ' || true)"
    if [[ "$pgid" == "$pid" ]]; then
      kill -KILL -- "-$pid" 2>/dev/null || true
    else
      kill -KILL "$pid" 2>/dev/null || true
    fi
  done
  for ((i = 0; i < 25; i++)); do
    mapfile -t pids < <(managed_pids "$service" 2>/dev/null || true)
    if (( ${#pids[@]} == 0 )); then
      return 0
    fi
    sleep 0.2
  done
  printf '警告：仍有 %s 进程未能清理：%s\n' "$label" "${pids[*]}" >&2
  return 1
}

release_port() {
  local port="$1" name="$2"
  port_in_use "$port" || return 0

  local -a pids=()
  local -a targets=()
  local pid uid comm cmd i remaining
  mapfile -t pids < <(listener_pids "$port" 2>/dev/null || true)
  if (( ${#pids[@]} == 0 )); then
    die "$name 端口 $port 已被占用，但无法识别占用进程（可能属于其他用户）；请手动处理后重试。"
  fi

  echo "$name 端口 $port 已被占用，自动结束占用进程："
  for pid in "${pids[@]}"; do
    [[ "$pid" =~ ^[0-9]+$ ]] || continue
    process_running "$pid" || continue
    if is_protected_pid "$pid"; then
      die "端口 $port 的占用进程 PID $pid 属于当前启动器或系统进程，拒绝自动结束。"
    fi
    uid="$(stat -c '%u' "/proc/$pid" 2>/dev/null || true)"
    if [[ "$uid" != "$(id -u)" ]]; then
      die "端口 $port 的占用进程 PID $pid 属于其他用户，无法自动结束；请用有权限的账户处理。"
    fi
    comm="$(cat "/proc/$pid/comm" 2>/dev/null || true)"
    if protected_process_name "$comm"; then
      die "端口 $port 的占用进程 PID $pid（$comm）受保护，拒绝自动结束。"
    fi
    cmd="$(proc_cmdline "$pid")"
    echo "  PID $pid：$cmd"
    targets+=("$pid")
  done
  if (( ${#targets[@]} == 0 )); then
    port_in_use "$port" || return 0
    die "$name 端口 $port 的占用进程已变化，请重试。"
  fi
  if ! terminate_pids "${targets[@]}"; then
    die "$name 端口 $port 的占用进程未能结束，请检查 PID ${targets[*]}。"
  fi
  for ((i = 0; i < 25; i++)); do
    port_in_use "$port" || return 0
    sleep 0.2
  done
  remaining="$(listener_pids "$port" 2>/dev/null | tr '\n' ' ' || true)"
  die "$name 端口 $port 释放失败，仍被进程 ${remaining:-未知} 占用。"
}

service_ready() {
  local name="$1"
  local pid_file="$STATE_DIR/$name.pid" pid port url
  case "$name" in
    api)
      port="$API_PORT"
      url="$API_HEALTH_URL"
      ;;
    web)
      port="$WEB_PORT"
      url="$WEB_READY_URL"
      ;;
    *) return 1 ;;
  esac
  pid_is_ours "$pid_file" || return 1
  read -r pid <"$pid_file" || return 1
  pid_listens_on_port "$pid" "$port" || return 1
  curl --noproxy '*' --silent --fail --location --max-time 2 "$url" >/dev/null 2>&1
}

start_database() {
  echo "启动 Docker 组件（PostgreSQL + pgvector）..."
  compose up -d --wait --wait-timeout 180 db
}

stop_database() {
  if command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1 && [[ -f "$DOCKER_ENV" ]]; then
    echo "停止 Docker 组件（数据卷保留）..."
    compose stop db || printf '警告：停止数据库容器失败，请检查 docker compose ps。\n' >&2
  fi
}

backend_source_digest() {
  local -a inputs=(Cargo.toml Cargo.lock crates migrations web/src/docs)
  local path
  for path in .cargo/config .cargo/config.toml rust-toolchain rust-toolchain.toml; do
    if [[ -e "$path" ]]; then
      inputs+=("$path")
    fi
  done
  find -L "${inputs[@]}" -type f -print0 |
    LC_ALL=C sort -z |
    xargs -0 -r sha256sum --zero |
    sha256sum | cut -d ' ' -f 1
}

backend_build_record() {
  local binary_digest
  binary_digest="$(sha256sum <"$2")" || return 1
  printf '%s %s\n' "$1" "${binary_digest%% *}"
}

with_app_lock() (
  mkdir -p "$STATE_DIR"
  exec 9>>"$STATE_DIR/backend-build.lock"
  flock 9
  "$@"
)

clean_workspace_release() {
  local target_dir="$1" workspace_packages package
  local -a package_args=()
  # 文件内容变化但时间戳相同时，Cargo 仍可能沿用旧产物。仅清理项目自己的 crate。
  workspace_packages="$(cargo metadata --locked --no-deps --format-version 1 |
    python3 -c 'import json, sys; print("\n".join(package["name"] for package in json.load(sys.stdin)["packages"]))')"
  [[ -n "$workspace_packages" ]] || die "未找到需要重新构建的 Cargo 工作区包。"
  while IFS= read -r package; do
    package_args+=(--package "$package")
  done <<<"$workspace_packages"
  cargo clean --locked --release --target-dir "$target_dir" "${package_args[@]}"
}

build_backend() (
  prepare_path
  local target_dir="${CARGO_TARGET_DIR:-$ROOT_DIR/target}" staged_bin
  local source_digest verified_digest current_record
  mkdir -p "$BIN_DIR"
  source_digest="$(backend_source_digest)"
  if [[ "${1:-}" == if-needed && -f "$SERVER_BIN" && -x "$SERVER_BIN" && -f "$SERVER_BIN.build" ]]; then
    current_record="$(backend_build_record "$source_digest" "$SERVER_BIN")"
    if printf '%s\n' "$current_record" | cmp -s - "$SERVER_BIN.build"; then
      echo "后端发布程序已是当前版本，跳过构建。"
      return
    fi
  fi

  command -v cargo >/dev/null 2>&1 || die "未找到 cargo，请先安装 Rust 1.85+。"
  echo "构建 release 后端 ontonexus-server..."
  if [[ -d "$target_dir/release" ]]; then
    clean_workspace_release "$target_dir"
  fi
  CARGO_TARGET_DIR="$target_dir" cargo build --locked --release -p ontonexus-server --bin ontonexus-server
  verified_digest="$(backend_source_digest)"
  [[ "$source_digest" == "$verified_digest" ]] || die "构建期间后端源码发生了变化，请重新执行。"

  # 先在运行目录写入完整文件，再替换路径。已运行的后端继续使用原程序。
  staged_bin="$(mktemp "$BIN_DIR/.ontonexus-server.XXXXXX")"
  trap 'rm -f -- "$staged_bin" "$staged_bin.build"' EXIT
  install -m 0755 -- "$target_dir/release/ontonexus-server" "$staged_bin"
  backend_build_record "$source_digest" "$staged_bin" >"$staged_bin.build"
  mv -fT -- "$staged_bin" "$SERVER_BIN"
  mv -fT -- "$staged_bin.build" "$SERVER_BIN.build"
  printf '已安装 %s\n' "$SERVER_BIN"
)

require_backend_binary() {
  [[ -f "$SERVER_BIN" && -x "$SERVER_BIN" ]] || die "缺少后端发布程序，请先执行 ./app.sh build。"
}

ensure_web_dependencies() {
  command -v node >/dev/null 2>&1 || die "未找到 node，请先安装 Node.js 20+。"
  if [[ ! -f "$WEB_DIR/node_modules/vite/bin/vite.js" ]]; then
    echo "安装前端依赖..."
    (cd "$WEB_DIR" && run_pnpm install --frozen-lockfile)
  fi
}

write_state() {
  local name="$1" pid="$2"
  printf '%s\n' "$pid" >"$STATE_DIR/$name.pid"
  process_ticks "$pid" >"$STATE_DIR/$name.pid.ticks" || true
}

launch_api() {
  local db_url
  db_url="$(database_url)"
  mkdir -p "$STATE_DIR" "$LOG_DIR"
  printf '\n===== %s 启动后端 =====\n' "$(date '+%F %T')" >>"$LOG_DIR/api.log"
  nohup setsid env \
    ONTONEXUS_APP_ROOT="$ROOT_DIR" \
    ONTONEXUS_APP_SERVICE=api \
    ONTONEXUS_DATABASE_URL="$db_url" \
    ONTONEXUS_BIND_ADDR="$API_BIND" \
    "$SERVER_BIN" >>"$LOG_DIR/api.log" 2>&1 </dev/null 9>&- &
  local pid=$!
  write_state api "$pid"
}

launch_web() {
  local node_bin
  node_bin="$(command -v node)"
  mkdir -p "$STATE_DIR" "$LOG_DIR"
  printf '\n===== %s 启动前端 =====\n' "$(date '+%F %T')" >>"$LOG_DIR/web.log"
  (
    cd "$WEB_DIR"
    exec nohup setsid env \
      ONTONEXUS_APP_ROOT="$ROOT_DIR" \
      ONTONEXUS_APP_SERVICE=web \
      ONTONEXUS_DEV_API="http://${API_CONNECT_HOST}:${API_PORT}" \
      "$node_bin" "$WEB_DIR/node_modules/vite/bin/vite.js" \
      --host "$WEB_HOST" --port "$WEB_PORT" --strictPort
  ) >>"$LOG_DIR/web.log" 2>&1 </dev/null 9>&- &
  local pid=$!
  write_state web "$pid"
}

wait_for_ready() {
  local name="$1" url="$2" pid_file="$3" limit="$4" log_file="$5" port="$6" pid i
  read -r pid <"$pid_file" || die "缺少 $name PID 文件"
  for ((i = 0; i < limit; i++)); do
    if ! process_running "$pid"; then
      printf '%s 启动失败，日志尾部（%s）：\n' "$name" "$log_file" >&2
      tail -n 30 "$log_file" >&2 || true
      return 1
    fi
    if pid_is_ours "$pid_file" && pid_listens_on_port "$pid" "$port" &&
      curl --noproxy '*' --silent --fail --location --max-time 2 "$url" >/dev/null 2>&1; then
      return 0
    fi
    sleep 1
  done
  printf '%s 就绪超时（%s），日志：%s\n' "$name" "$url" "$log_file" >&2
  return 1
}

stop_component() {
  local name="$1"
  local pid_file="$STATE_DIR/$name.pid" pid i
  if ! pid_is_ours "$pid_file"; then
    rm -f -- "$pid_file" "$pid_file.ticks"
    return 0
  fi
  read -r pid <"$pid_file"
  echo "停止 $name（PID $pid）..."
  if [[ "$(ps -o pgid= -p "$pid" 2>/dev/null | tr -d ' ')" == "$pid" ]]; then
    kill -TERM -- "-$pid" 2>/dev/null || true
    kill -CONT -- "-$pid" 2>/dev/null || true
  else
    kill -TERM "$pid" 2>/dev/null || true
    kill -CONT "$pid" 2>/dev/null || true
  fi
  for ((i = 0; i < 50; i++)); do
    process_running "$pid" || break
    sleep 0.2
  done
  if process_running "$pid"; then
    if [[ "$(ps -o pgid= -p "$pid" 2>/dev/null | tr -d ' ')" == "$pid" ]]; then
      kill -KILL -- "-$pid" 2>/dev/null || true
    else
      kill -KILL "$pid" 2>/dev/null || true
    fi
    for ((i = 0; i < 20; i++)); do
      process_running "$pid" || break
      sleep 0.1
    done
  fi
  rm -f -- "$pid_file" "$pid_file.ticks"
}

print_access_info() {
  local host_ip
  host_ip="$(hostname -I 2>/dev/null | awk '{print $1}' || true)"
  host_ip="${host_ip:-<虚拟机IP>}"
  printf '后端：http://%s:%s（监听 %s）\n' "$host_ip" "$API_PORT" "$API_BIND"
  printf '前端：http://%s:%s（监听 %s:%s）\n' "$host_ip" "$WEB_PORT" "$WEB_HOST" "$WEB_PORT"
  printf '日志：./app.sh logs [api|web|db]；停止：./app.sh stop\n'
}

start_api() {
  require_backend_binary
  stop_component api
  cleanup_managed_processes api "后端" || die "无法清理遗留的后端进程。"
  if [[ "${1:-}" == restart ]]; then
    port_in_use "$API_PORT" && die "后端端口 $API_PORT 仍被其他进程占用。"
  else
    release_port "$API_PORT" "后端"
  fi
  launch_api
  echo "等待后端就绪..."
  if ! wait_for_ready "后端" "$API_HEALTH_URL" \
    "$STATE_DIR/api.pid" 120 "$LOG_DIR/api.log" "$API_PORT"; then
    stop_component api
    cleanup_managed_processes api "后端" || true
    return 1
  fi
}

start_command() {
  prepare_path
  verify_ports
  if ! service_ready api && [[ ! -f "$SERVER_BIN" || ! -x "$SERVER_BIN" ]]; then
    build_backend if-needed
  fi
  mkdir -p "$STATE_DIR" "$LOG_DIR"
  clear_stale_state api
  clear_stale_state web

  start_database

  local started_api=0 started_web=0
  if service_ready api; then
    echo "后端已在运行，跳过启动。"
  else
    if pid_is_ours "$STATE_DIR/api.pid"; then
      echo "检测到后端进程存在但服务未就绪，自动重启："
    fi
    start_api
    started_api=1
  fi

  if service_ready web; then
    echo "前端已在运行，跳过启动。"
  else
    if pid_is_ours "$STATE_DIR/web.pid"; then
      echo "检测到前端进程存在但服务未就绪，自动重启："
    fi
    stop_component web
    cleanup_managed_processes web "前端" || die "无法清理遗留的前端进程。"
    release_port "$WEB_PORT" "前端"
    ensure_web_dependencies
    launch_web
    started_web=1
    echo "等待前端就绪..."
    if ! wait_for_ready "前端" "$WEB_READY_URL" \
      "$STATE_DIR/web.pid" 90 "$LOG_DIR/web.log" "$WEB_PORT"; then
      stop_component web
      cleanup_managed_processes web "前端" || true
      if ((started_api)); then
        stop_component api
        cleanup_managed_processes api "后端" || true
      fi
      exit 1
    fi
  fi

  echo "OntoNexus 已启动。"
  print_access_info
}

stop_command() {
  prepare_path
  local had_app=0 cleanup_failed=0
  if pid_is_ours "$STATE_DIR/web.pid" || [[ -n "$(managed_pids all 2>/dev/null || true)" ]]; then
    had_app=1
  fi
  stop_component web
  stop_component api
  cleanup_managed_processes web "前端" || cleanup_failed=1
  cleanup_managed_processes api "后端" || cleanup_failed=1
  stop_database
  if ((had_app == 0)); then
    echo "应用进程未运行。"
  fi
  ((cleanup_failed == 0)) || die "部分遗留进程未能停止，请检查上方 PID。"
  echo "已停止。"
}

restart_command() {
  prepare_path
  verify_ports
  build_backend if-needed
  if [[ "${1:-}" == api ]]; then
    start_api restart
    return
  fi
  stop_command
  start_command
}

show_status() {
  prepare_path
  local rc=0 pid orphans
  echo "Docker 组件："
  if command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1 && [[ -f "$DOCKER_ENV" ]]; then
    if [[ "$(compose ps --status running --services db 2>/dev/null | tr -d '[:space:]')" == "db" ]]; then
      echo "  数据库：运行中（项目 $(docker_env_value COMPOSE_PROJECT_NAME ontonexus)）"
    else
      echo "  数据库：未运行"
      rc=1
    fi
  else
    echo "  数据库：Docker 或 docker/.env 不可用"
    rc=1
  fi

  if service_ready api; then
    read -r pid <"$STATE_DIR/api.pid"
    echo "后端：运行中（PID $pid，监听 $API_BIND，健康检查正常）"
  elif pid_is_ours "$STATE_DIR/api.pid"; then
    echo "后端：进程存在但服务未就绪（${API_HEALTH_URL}）"
    rc=1
  else
    echo "后端：未运行"
    rc=1
  fi

  if service_ready web; then
    read -r pid <"$STATE_DIR/web.pid"
    echo "前端：运行中（PID $pid，监听 $WEB_HOST:$WEB_PORT）"
  elif pid_is_ours "$STATE_DIR/web.pid"; then
    echo "前端：进程存在但服务未就绪（${WEB_READY_URL}）"
    rc=1
  else
    echo "前端：未运行"
    rc=1
  fi

  orphans="$(orphan_managed_pids 2>/dev/null | tr '\n' ' ' || true)"
  if [[ -n "${orphans// /}" ]]; then
    echo "发现遗留的受管进程：PID ${orphans% }（执行 ./app.sh start 或 stop 可自动清理）"
    rc=1
  fi

  if ((rc == 0)); then
    print_access_info
  else
    echo "日志目录：$LOG_DIR"
  fi
  return "$rc"
}

show_logs() {
  local target="${1:-all}" log_file
  mkdir -p "$LOG_DIR"
  case "$target" in
    api | web)
      log_file="$LOG_DIR/$target.log"
      touch "$log_file"
      tail -n 100 -F "$log_file"
      ;;
    db)
      compose logs --tail 100 -f db
      ;;
    all)
      touch "$LOG_DIR/api.log" "$LOG_DIR/web.log"
      tail -n 100 -F "$LOG_DIR/api.log" "$LOG_DIR/web.log"
      ;;
    *)
      die "未知日志组件：$target（可选 api、web、db、all）"
      ;;
  esac
}

case "${1:-start}" in
  build)
    [[ $# -le 1 ]] || die "build 不接受额外参数。"
    with_app_lock build_backend
    ;;
  start)
    [[ $# -le 1 ]] || die "start 不接受额外参数。"
    with_app_lock start_command
    ;;
  stop)
    [[ $# -le 1 ]] || die "stop 不接受额外参数。"
    with_app_lock stop_command
    ;;
  restart)
    [[ $# -le 2 && "${2-api}" == api ]] || die "用法：./app.sh restart [api]"
    with_app_lock restart_command "${2-}"
    ;;
  status)
    [[ $# -le 1 ]] || die "status 不接受额外参数。"
    show_status
    ;;
  logs)
    [[ $# -le 2 ]] || die "logs 最多接受一个组件名：api、web、db 或 all。"
    show_logs "${2:-all}"
    ;;
  help | -h | --help)
    usage
    ;;
  *)
    usage >&2
    exit 2
    ;;
esac
