# Nginx 站点片段

`crossops.conf.template` 是交给现有 OpenResty 站点的 include 片段，用于接管
`/`、`/index.html`、`/assets/`、`/api/v2/`、`/api/v2/studio/`、`/api/v2/ops/`、
`/api/v2/mcp/`、Excel 预检上传，以及两个工作台入口页的 CSP。

模板里的 `${CROSSOPS_PUBLIC_HOST}` 必须渲染成实际站点的域名后再安装；**不要把真实域名
提交进仓库**。

```sh
# 1. 渲染（示例：站点域名放在环境变量里）
export CROSSOPS_PUBLIC_HOST='app.example.com'
mkdir -p /tmp/crossops-nginx
sed "s/\${CROSSOPS_PUBLIC_HOST}/${CROSSOPS_PUBLIC_HOST}/g" \
  deploy/nginx/crossops.conf.template > /tmp/crossops-nginx/crossops.conf

# 2. 备份现有片段后安装到 OpenResty 站点的 proxy include 目录
SITE_DIR=/opt/example/www/sites/"$CROSSOPS_PUBLIC_HOST"
cp -p "$SITE_DIR/proxy/crossops.conf" "/var/backups/crossops.conf.$(date +%s)" 2>/dev/null || true
install -m 644 /tmp/crossops-nginx/crossops.conf "$SITE_DIR/proxy/crossops.conf"

# 3. 语法检查通过才重载
docker exec <openresty-container> nginx -t && docker exec <openresty-container> nginx -s reload
```

回退：把备份覆盖回去，再 `nginx -t` + `nginx -s reload`；本片段只新增 location，
原有 `fallback.conf` / `root.conf` / `uploads.conf` / `websocket.conf` 不需要改动。
撤下本片段后旧站点的默认 location 会重新生效。

约定：

- 上游固定为回环 `127.0.0.1:18766`（API）与 `127.0.0.1:18767`（Web），并对上游使用
  `proxy_set_header Host localhost`，这样回环 Web 只接受 `Host localhost/127.0.0.1`。
- 上传大小按路由分级：常规接口 8k、Excel 预检 4m、创作上传与会话 86m、MCP 16k。
- 工作台入口页单独下发 CSP 并隐藏上游的同名头，避免两份策略叠加。
- WebSocket 只在 `/api/v2/studio/` 上启用 `Upgrade`。
