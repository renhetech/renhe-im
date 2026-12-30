# Security & Threat Model

> 明确安全边界、敏感数据、权限假设与重点风险面。

## 信任边界与敏感资产
- **边界**：不可信公网客户端 ↔ 反向代理（TLS 1.3 终结）↔ `renhe-im-server` ↔ 本地磁盘（SQLite DB 与内容寻址媒体目录）。
- **敏感资产**：用户口令哈希、签名密钥（JWT/媒体签名）、Refresh Token 哈希、单聊/群聊消息正文、私有媒体文件、好友关系与多端设备记录。
- **传输加密诚实声明**：v1 采用 TLS 1.3 传输层加密，**非端到端加密（E2EE）**；数据表预留 `cipher_suite` 字段（默认 `0 = TLS_ONLY`）供 v2 可选接入 `OpenMLS`（MIT）。

## 重点威胁与防护要求
1. **凭证泄露与会话劫持**：
   - 口令使用 Argon2id 随机盐哈希存储，禁止明文或弱哈希。
   - 短效 Access Token（15–30 分钟）+ 按 `device_id` 独立可吊销的 Refresh Token（CSPRNG 256-bit，仅以 `HMAC-SHA256` 摘要落库）。
   - WebSocket 建立连接优先使用一次性短效 Ticket（`POST /api/auth/ws-ticket`，30s 有效、单次消费），防止长效 Token 暴露在反代日志 URL 中。
2. **硬编码密钥与配置污染**：
   - 严禁在源码、Dockerfile 或示例配置中提交真实密钥；生产模式缺少 `RENHE_JWT_SECRET` / `RENHE_MEDIA_SIGN_KEY` 立即拒绝启动（Fail-Closed）。
3. **恶意帧 / 慢连接 OOM / 暴力破解**：
   - WSS 单帧限制 `max_message_size = 64 KiB`；每条连接使用有界出站队列防止慢消费者打爆内存。
   - 文本消息限制最大长度（4,000 字符）；单文件上传限制默认 `25 MiB`。
   - 登录/注册端点启用轻量速率限制，防范爆破撞库。
4. **越权访问与注入**：
   - 所有会话读写、撤回、成员管理与媒体下载严格校验当前账号是否为对应会话成员或文件授权方。
   - 全站 SQL 使用参数化查询，禁止字符串拼接；撤回采用软删除墓碑并校验发送者/管理员权限与撤回时间窗。
5. **媒体上传存储型 XSS**：
   - 仅允许白名单图片/音频以 `inline` 方式输出且校验真实魔数/MIME；SVG、HTML 及其他任意附件强制 `Content-Disposition: attachment`、`X-Content-Type-Options: nosniff` 与 `Content-Security-Policy: sandbox`。
6. **PWA 缓存串号**：
   - Service Worker 仅缓存静态 App Shell，禁止缓存任何鉴权 API JSON 或私有媒体响应，防止切换账号数据残留。
7. **开源合规红线**：
   - 通过 `deny.toml` 强制校验依赖许可白名单（MIT/Apache-2.0/BSD/ISC/MPL-2.0/Public Domain），禁止 AGPL/GPL 传染组件。
