# Docker 组件

本目录管理 OntoNexus 的容器组件（PostgreSQL + pgvector，以及可选的完整应用镜像）；
根目录的 `./app.sh` 负责一键启动/停止本机后端与前端进程。Docker 组件可以不由
`app.sh` 启动，直接在本目录使用 `docker compose up -d` 管理。

| 文件 | 职责 |
| --- | --- |
| `docker-compose.yml` | 数据库 `db` 与可选 `app` 服务（`--profile app`） |
| `docker-compose.build.yml` | 叠加在 `docker-compose.yml` 上从源码构建应用镜像 |
| `.env.example` | 不含真实凭据的 Docker 组件配置模板 |
| `.env` | 本机实际配置（自动生成，不纳入版本控制） |
| `init-app-role.sh` | 首次初始化时创建可选受限数据库角色 |

## 本地启动

首次使用可复制模板（根目录执行 `./app.sh start` 时若缺少 `.env` 也会自动生成）：

```bash
cp -n .env.example .env
docker compose up -d --wait db
```

查看和停止：

```bash
docker compose ps
docker compose logs -f db
docker compose stop db      # 停止容器，数据卷保留
```

修改 `docker/.env` 的数据库端口或口令后，重新执行 `docker compose up -d --wait db`；
数据库口令只在数据卷首次初始化时生效，已有卷需在库内同步执行 `ALTER USER`。

## 完整容器部署

```bash
docker compose -f docker-compose.yml -f docker-compose.build.yml \
  --profile app up -d --build
```

默认镜像标签在 `docker/.env` 的 `ONTONEXUS_IMAGE` 中配置。数据库数据在命名卷
`dbdata`，应用原文与全文索引在仓库根目录的 `data/`。
