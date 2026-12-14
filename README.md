# CrossOps Studio

跨境电商统一运营与 AI 创作工作台。把原 ABP 创作平台与头程物流经营系统
合并为**一个 Rust workspace + 一套统一认证 + 一个域名**。

本仓库不含任何生产凭据、客户数据或内部域名；部署侧信息一律用占位符或环境变量表示。

## 组成

| 目录 | 来源 | 说明 |
| --- | --- | --- |
| `crates/app-api` | 本项目 | 唯一对外 API：`/api/v2/{auth,studio,ops,mcp,logistics}` 聚合与桥接 |
| `crates/platform-auth` | 本项目 | bcrypt / Argon2id 校验与自动升级，会话 token 摘要 |
| `crates/platform-ai` | 本项目 | AI 网关（进程内全局 + 单账号并发上限） |
| `crates/model-vault` | 本项目 | 模型 / 物流凭据的 AES-GCM 加密仓储 |
| `modules/creative` | ABP 创作平台 | 图片、视频、故事、墨西哥美妆站、语音；**自带 Cargo workspace，故在根 workspace 中 `exclude`**，由 `app-api` 以 path 依赖编入同一二进制 |
| `modules/operations` | 头程物流经营系统 | 经营驾驶舱、物流路由、ML 标题、HS 编码、MLM 盯盘、调度、只读 MCP |
| `frontend/` | 新写 | 统一门户（登录、启动台、运单、账号、物流商凭据） |
| `frontend/creative/` | 由 ABP 前端改造 | 创作工作台，走统一会话，旧 JWT 与旧登录已移除 |
| `modules/operations/static/` | 由 SOP 前端改造 | 经营 / 运营 / 物流驾驶舱，老账号与老凭据表单已隐藏 |
| `migrations/` | 本项目 | `0001`–`0008`，按序号顺序执行到 `crossops_db` |
| `deploy/` | 本项目 | Nginx 站点模板、授权 SQL、旧库只读快照脚本 |

两个上游系统各自保留独立的源码仓库与数据库，本仓库只包含合并后的代码，
不携带其历史，也不回写。

## 架构约束

- **单库多 schema**：`core`（用户、会话、统一任务）、`logistics`（运单、凭据、更新明细、存档）、
  `studio`（素材、视频队列、配置、任务）。
- **旧库只读**：旧业务库仅由 `deploy/snapshot-*.py` 读取并 `COPY` 到新库；
  迁移不复制密码、物流商凭据、API 密钥，也不恢复旧的可执行任务。
- **身份只按 `core_id` 关联**：`studio.users.core_id` 指向 `core.users.id`，同名账号不会继承他人素材。
- **权限**：管理员独占导入、入队、凭据、离线检查、用户管理；`logistics_read` 只给查询与导出。
- **外部动作默认关闭**：`CROSSOPS_CREATIVE_ONLINE` / `CROSSOPS_OPERATIONS_ONLINE` 必须为 `1` 才允许
  真实 AI 生成、审核、飞书同步、物流商登录与定时更新。关闭时相关接口返回 503 且不发请求。
- **站点身份来自配置**：`CROSSOPS_PUBLIC_HOST` 与 `CROSSOPS_PUBLIC_ORIGIN` 决定允许的
  Host / Origin（回环始终允许），源码内不写死域名。
- **两次账密错误停试**：按物流商独立计数，只有明确的账密错误才计数；首次冷却 60 秒，第二次阻断；
  状态持久化，重启、重新保存或清除凭据都不会自动解除，需管理员手动解除。
- **旧排队状态不是任务**：旧库 `status='排队中'` 只是历史显示，新 Worker 只消费
  `logistics.update_items` 里显式创建的明细。

## 构建

```sh
cargo fmt --all -- --check
cargo clippy --offline --locked --workspace --all-targets -j 2 -- -D warnings
cargo test --workspace --offline --locked -j 2
cargo build --offline --locked -j 2 -p app-api --bin app-api
```

前端（离线，复用已有 `node_modules`）：

```sh
cd frontend && node_modules/.bin/vite build --outDir ../target/workbench-dist
cd frontend && node_modules/.bin/vite build creative --base /assets/creative/ --outDir ../../target/creative-dist
```

`modules/operations/static/` 是手写静态资源，无需构建。

## 部署

服务器部署目录只监听回环：

- API：`127.0.0.1:18766`，transient systemd unit，
  `DynamicUser`、`ProtectSystem=strict`、`IPAddressDeny=any` + `IPAddressAllow=localhost`，
  连接串与加密密钥通过 `EnvironmentFile`（600）注入。
- Web：独立 Nginx 容器，`127.0.0.1:18767`，静态根 `frontend/dist`。
- 公网：现有 OpenResty 通过 `deploy/nginx/crossops.conf.template` 渲染后接管 `/`、`/assets/`、
  `/api/v2/`，其余旧代理文件不动，可单独撤下回退。

发布约定：先构建到新的 `target/*-dist`，备份上一版二进制与 `index.html`，
用 `sh -n` 检查脚本，`nginx -t` 后再 reload，失败由 trap 回滚。
`frontend/dist` 是 bind mount，只替换文件、不替换目录。

## 验证

- 迁移完整性：旧库运单、路由事件与排队状态在迁移前后用同一条摘要查询比对，
  快照脚本在目标表非空时拒绝覆盖。
- 接口边界：未登录时 `auth/me`、`ops/api/*`、`studio/*`、`openapi.json` 均为 401；
  写请求缺少 `X-CrossOps: 1` 为 403。
- 物流集成测试需要隔离库（名称以 `crossops_qa_` 开头）：
  `cargo test -p app-api --bin app-api two_strikes_over_http -- --ignored`。

## 只读 MCP

站点下的 `/api/v2/mcp/v1`，Bearer Token，仅暴露 `get_route` / `get_route_history`
两个只读工具。Token 由管理员在个人资料页用当前密码临时领取，服务端只通过
`CROSSOPS_MCP_TOKEN` 环境变量持有，不落库、不入库仓。
