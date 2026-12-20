#!/usr/bin/env python3
"""Read-only migration checks and pre-upgrade backup for the local app.sh launcher."""

import datetime
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from urllib.parse import parse_qsl, unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]
BACKUPS = ROOT / ".app" / "backups"
MIB = 1024 * 1024


def require(condition, message):
    if not condition:
        raise ValueError(message)


def version():
    cargo = (ROOT / "Cargo.toml").read_text().split("[workspace.package]", 1)[1]
    match = re.search(r'(?m)^version\s*=\s*"([^"]+)"', cargo.split("\n[", 1)[0])
    web = json.loads((ROOT / "web/package.json").read_text())["version"]
    require(match and match[1] == web, "Cargo.toml 与 web/package.json 的版本不一致")
    return web


def setting(key):
    """The server inherits exported variables and reads the nearest .env via dotenvy."""
    if key in os.environ:
        return os.environ[key].strip()
    for parent in (ROOT, *ROOT.parents):
        path = parent / ".env"
        if path.is_file():
            for line in path.read_text(encoding="utf-8-sig").splitlines():
                m = re.match(rf"^\s*(?:export\s+)?{key}\s*=\s*(.*)$", line)
                if m:
                    # Never evaluate shell expressions or guess an expanded connection URL.
                    value = re.split(r"\s+#", m[1], maxsplit=1)[0].strip()
                    if value[:1] in ('"', "'") and value[-1:] == value[:1]:
                        value = value[1:-1]
                    require(not any(c in value for c in "$\\'\""), f"请显式导出 {key} 以确定备份目标")
                    return value
            break
    return ""


def pg_command():
    """Use the same DB as the API. Keep credentials out of process arguments."""
    app = urlsplit(os.environ["ONTONEXUS_DATABASE_URL"])
    migration = setting("ONTONEXUS_MIGRATION_URL")
    db = urlsplit(migration) if migration else app

    def endpoint(url):
        require(url.scheme in ("postgres", "postgresql") and url.hostname and url.path.strip("/"),
                "无法识别 PostgreSQL 连接目标")
        return url.hostname, url.port or 5432, unquote(url.path[1:])

    host, port, name = endpoint(db)
    require(endpoint(app) == (host, port, name), "业务连接和迁移连接必须指向同一个数据库")
    container = os.environ.get("APP_DB_CONTAINER")
    if container and not migration:
        ports = subprocess.check_output(["docker", "port", container, "5432/tcp"], text=True)
        require(host == "127.0.0.1" and name == "ontonexus"
                and any(addr in (f"127.0.0.1:{port}", f"0.0.0.0:{port}") for addr in ports.splitlines()),
                "Compose 数据库端口与应用不一致，停止升级")
        return ["docker", "exec", "-i", container], {"PGUSER": "ontonexus", "PGDATABASE": name}

    # Explicit external databases use host PostgreSQL client tools.
    env = {"PGHOST": host, "PGPORT": str(port), "PGDATABASE": name,
           "PGUSER": unquote(db.username or ""), "PGPASSWORD": unquote(db.password or ""),
           "PGCONNECT_TIMEOUT": "10"}
    for url in (app, db):
        for key, value in parse_qsl(url.query):
            require(key in ("sslmode", "sslrootcert", "sslcert", "sslkey", "connect_timeout", "application_name"),
                    "数据库连接参数无法安全映射到 PostgreSQL 客户端")
            if url is db:
                env["PGAPPNAME" if key == "application_name" else "PG" + key.upper()] = value
    return [], env


def pg(tool, *args, **kwargs):
    prefix, settings = pg_command()
    # pg_restore reads the stream offline, without a target database.
    if prefix:
        if tool != "pg_restore":
            prefix.extend(["env", "PGUSER=ontonexus", "PGDATABASE=ontonexus"])
        env = None
    else:
        env = {k: v for k, v in os.environ.items() if not k.startswith("PG")}
        if tool != "pg_restore":
            env.update(settings)
    subprocess.run([*prefix, tool, *args], env=env, check=True, **kwargs)


def migrations():
    expected = {}
    for file in sorted((ROOT / "migrations").glob("*.sql")):
        number = int(file.name.split("_", 1)[0])
        require(number not in expected, f"迁移编号重复 {number}")
        expected[number] = hashlib.sha384(file.read_bytes()).hexdigest()
    require(expected, "未找到数据库迁移")
    return expected


def database_state():
    # Check all SQLx checksums. Gaps in migration numbers are intentional.
    sql = r"""
BEGIN READ ONLY;
SELECT pg_database_size(current_database());
SELECT to_regclass('_sqlx_migrations') IS NOT NULL AS tracked \gset
\if :tracked
SELECT version, success, encode(checksum, 'hex') FROM _sqlx_migrations ORDER BY version;
SELECT 'untracked' WHERE NOT EXISTS (SELECT 1 FROM _sqlx_migrations)
 AND EXISTS (SELECT 1 FROM pg_tables WHERE schemaname = current_schema()
             AND tablename <> '_sqlx_migrations');
\else
SELECT 'untracked' WHERE EXISTS (
 SELECT 1 FROM pg_tables WHERE schemaname = current_schema()
);
\endif
COMMIT;
"""
    with tempfile.TemporaryFile() as out:
        pg("psql", "-XqAtw", "-v", "ON_ERROR_STOP=1", input=sql.encode(), stdout=out)
        out.seek(0)
        size, *rows = out.read().decode().splitlines()
    expected = migrations()
    applied = {}
    for row in rows:
        require(row != "untracked", "已有业务表但没有 SQLx 迁移记录，无法自动升级")
        number, success, digest = row.split("|")
        number = int(number)
        require(success == "t" and expected.get(number) == digest,
                f"迁移 {number:04} 未成功、已被改写或来自更新版本，停止自动升级")
        applied[number] = digest
    pending = len(expected) - len(applied)
    print(f"数据库迁移 {max(applied, default=0):04} → {max(expected):04}，"
          f"已执行 {len(applied)}/{len(expected)}，待执行 {pending}", file=sys.stderr)
    return int(size), applied, pending


def digest(file):
    sha = hashlib.sha256()
    with file.open("rb") as stream:
        for chunk in iter(lambda: stream.read(MIB), b""):
            sha.update(chunk)
    return sha.hexdigest()


def check_space(path, needed):
    free = shutil.disk_usage(path).free
    require(free >= needed, f"{path} 可用 {free // MIB} MiB，预计需要 {needed // MIB} MiB")


def backup_inputs(db_size):
    data = (ROOT / (setting("ONTONEXUS_DATA_DIR") or "data")).resolve()
    require(data.is_dir(), f"没有找到数据目录 {data}，请核对 ONTONEXUS_DATA_DIR")
    require(data not in BACKUPS.resolve().parents and data != BACKUPS.resolve(), "备份目录不能位于数据目录内")
    if BACKUPS.exists():
        require(not BACKUPS.is_symlink() and BACKUPS.stat().st_uid == os.getuid(), "备份目录所有者不匹配")
    size = sum(p.stat().st_size for p in data.rglob("*") if p.is_file() and not p.is_symlink())
    # pg_dump and the final archive coexist until all checks complete.
    check_space(BACKUPS if BACKUPS.exists() else BACKUPS.parent, db_size * 2 + size + 128 * MIB)
    return data


def backup(db_size, applied, previous_version):
    data = backup_inputs(db_size)
    BACKUPS.mkdir(mode=0o700, exist_ok=True)
    require(not BACKUPS.is_symlink() and BACKUPS.stat().st_uid == os.getuid(), "备份目录所有者不匹配")
    BACKUPS.chmod(0o700)
    now = datetime.datetime.now(datetime.timezone.utc)
    name = f"before-{now:%Y%m%dT%H%M%S%fZ}-db{max(applied):04}.tar.gz"
    archive = BACKUPS / name
    with tempfile.TemporaryDirectory(dir=BACKUPS) as tmp:
        stage = Path(tmp)
        dump = stage / "pg_dump.custom"
        with dump.open("wb") as out:
            pg("pg_dump", "-w", "-Fc", stdout=out)
        with dump.open("rb") as stream:
            pg("pg_restore", "--file=/dev/null", stdin=stream)
        # Match ontonexus-cli restore. Its schema_version counts migrations.
        manifest = {
            "schema_version": len(applied), "ontonexus_version": previous_version,
            "created_at": now.isoformat(),
            "components": {
                "pg_dump": {"path": dump.name, "format": "pg_dump -Fc", "bytes": dump.stat().st_size},
                "data_dir": {"path": "data", "present": True, "secret_key": False},
            },
            "checksums": {dump.name: "sha256:" + digest(dump)},
        }
        info = stage / "manifest.json"
        info.write_text(json.dumps(manifest, indent=2))

        def regular(member):
            if Path(member.name).name == "secret.key":
                return None
            require(member.isfile() or member.isdir(), "数据目录含链接或特殊文件，无法安全打包")
            return member

        part = stage / name
        with tarfile.open(part, "w:gz", compresslevel=3) as tar:
            tar.add(dump, dump.name)
            tar.add(info, info.name)
            tar.add(data, "data", filter=regular)
        subprocess.run(["gzip", "-t", str(part)], check=True)
        checksum = digest(part)
        part.chmod(0o600)
        part.replace(archive)
        archive.with_name(name + ".sha256").write_text(f"{checksum}  {name}\n")
    print(f"已验证升级前备份 {archive}（请单独保管密钥）")


def main():
    command, *args = sys.argv[1:]
    if command == "version":
        print(version())
        return
    if command == "space":
        check_space(Path(args[0]), int(args[1]) * MIB)
        return
    if command in ("web", "health"):
        response = json.load(sys.stdin)
        expected = "ontonexus-web" if command == "web" else "ontonexus"
        require(response["name"] == expected and (command == "web" or response["status"] == "ok"),
                "服务标识或健康状态不匹配")
        print(response["version"])
        return
    db_size, applied, pending = database_state()
    if command == "plan":
        if applied and (pending or args[0] == "changed"):
            backup_inputs(db_size)
            print("backup")
        else:
            print("init" if pending else "current")
    elif command == "backup":
        require(applied, "迁移记录在备份之前发生变化")
        backup(db_size, applied, args[0])
    elif command == "verify":
        require(not pending, "数据库仍有未执行的迁移")
    else:
        raise ValueError("未知启动检查命令")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.CalledProcessError, KeyError, IndexError) as error:
        sys.exit(f"启动检查失败，{error}")
