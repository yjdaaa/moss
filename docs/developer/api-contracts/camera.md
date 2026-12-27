# 局域网 MJPEG 摄像头代理接口契约

> 所属总索引：[`api-contracts.md`](../api-contracts.md)（本文件保留原 `§3.16` 编号；内置语音 8003 视觉图片接口 `NV12` 与语音多源看图命令见 [`voice-capabilities.md`](voice-capabilities.md)，安全门禁见 [`safety/camera.md`](../safety/camera.md) `§4.13`）。

### 3.16 局域网 MJPEG 摄像头代理（`/api/camera/mjpeg/*`，融合技术书 r118 / r119 / r120）

同端口挂载在 `laser-api`，与内置语音服务和激光设备锁完全解耦。4 条路由一律拒绝查询参数并列入过程记录 `UNTRACED_ROUTES`，控制类接口严格校验请求体 ≤ 4 KiB、拒绝重复 JSON 键与未知字段；`GET /api/camera/mjpeg/stream` 同样先做 HTTP 分帧校验（拒 `Transfer-Encoding` 返回 501，拒非零 `Content-Length` 或非空请求体返回 400）。

- **`GET /api/camera/mjpeg/settings`**（仅 `CallerContext::Desktop`，其余 403）：
  - 返回 `{configured, url, auth:"none"|"basic", has_credentials, revision, corrupted?, warning?}`，绝不返回用户名或密码；
  - 根 `settings.json` 损坏时 fail-closed 返回 400 `invalid_settings`，仅 `camera_mjpeg` 子字段或底层凭据损坏（含合法 JSON 但空/超长/含控制字符的用户名或密码）时标记 `corrupted:true`（`POST /session` 与 `POST /stream` 仍严格 400 阻断）以允许桌面重新填凭据或改用匿名/清除恢复。
- **`POST /api/camera/mjpeg/settings`**（仅 `CallerContext::Desktop`，局域网先被 `is_reference_data_write` 拦截 403 `lan_read_only`）：
  - 保存：
    - `{action:"save", expected_revision, url, credentials:{action:"keep"|"clear"} | {action:"set", username, password}}`。
    - `expected_revision` 与当前版本不符返回 409 `camera_config_changed`；
    - 地址在解析前强制点分十进制 IPv4 + 本机有效 RFC1918 直连物理局域网子网成员（单次网卡枚举快照 fail-closed：Windows 经 `GetAdaptersAddresses`（带 `GAA_FLAG_INCLUDE_GATEWAYS`）按 `IfType`、`Description` 与网关无条件排除 `PPP(23)` / `PROP_VIRTUAL(53)` / `TUNNEL(131)` 及 WireGuard / OpenVPN / VMware / VirtualBox / WSL / Default Switch，Hyper-V 仅无 IPv4 网关时排除以保留外部虚拟交换机，按 `OnLinkPrefixLength` 取掩码避免 `/32` 误拒；
    - 非 Windows 排除 VPN/TUN/WSL/Docker/`bridge`/`br-`/`vmnet`/`vboxnet` 虚拟网卡、本机网卡 IP、网络/广播地址、回环、`169.254/16`、CGNAT、TUN、IPv6、域名、内嵌凭据/查询/锚点/`%`/`\`，并经零发包 UDP 内核路由复核确认出站网卡同属该局域网）+ 固定端口 `80/81/8080/8081/443/8443` + 固定路径 `/video` / `/videofeed` / `/stream` / `/mjpeg` / `/mjpeg/1` / `/cam.mjpeg` / `/live`，
    - 违例返回 400 `camera_address_blocked`。
    - 明文 HTTP 仅允许匿名，带凭据返回 400 `camera_credentials_require_https`；更换 URL 时禁止 `credentials:"keep"`。
    - 使用 HTTPS 时须由系统信任库信任且证书包含目标 IP（自签或域名不匹配会在握手阶段拒绝并返回 `camera_tls_untrusted` 且不外发凭据、不自动重连）。
    - 原子顺序为先停活跃流 → 清旧凭据 → 写 `settings.json::camera_mjpeg` → 写 SQLite `app_secrets` 键 `camera.mjpeg.basic.v1`（绑定 `endpoint_sha256` 与 `revision`，失败回滚）。
  - 清除：`{action:"forget", expected_revision}`，停活跃流、删凭据并写占位修订号。
- **`POST /api/camera/mjpeg/session`**（仅 `CallerContext::Desktop`）：请求 `{expected_revision, share_lan?:bool}`（`share_lan` 默认 `false`、仅本次有效不落盘），核验版本、地址与凭据完整性后返回内存一次性票据 `{session_id, expires_in_ms:5000}`（不主动连接摄像头）。
- **`POST /api/camera/mjpeg/stop`**（仅 `CallerContext::Desktop`）：请求 `{session_id}`，按 ID 非阻塞立即停止对应待消费或活跃流并返回 `{stopped, last_error?:{code,message}}`（若该会话刚因上游异常/停滞断流且未被其他失败覆盖，则一次性附带真实 `last_error`）。
- **`POST /api/camera/mjpeg/stream`**（仅 `CallerContext::Desktop`，经 `server.rs` 长连接专用入口）：
  - 请求 `{session_id}`，校验 Host/Origin/Desktop-Session 后**非阻塞**一次性消费票据并抢占启动槽，随即**立刻释放 HTTP 连接槽**（在等待旧上游或上游首帧前绝不占用急停预留名额）；
  - 随后在独立长连接阶段等待旧上游释放（最多 1.5 秒，超时 429 `camera_busy`）并在独立单线程 Tokio 运行时用受限 `reqwest::Client`（无代理、禁跳转、禁重试、3 秒建连、逐条检查全部 `Content-Encoding` 头拒任何非 `identity` 值、不转发 MOSS 头；明文 HTTP 遇 401/403 明确提示仅支持匿名、需认证请改用 HTTPS）拉取唯一上游 `multipart/x-mixed-replace`（8 KiB 头部、2 MiB 单帧、兼容 `\r\n\r\n`/`\n\n`/混用 `\n\r\n` 与拆包边界、`O(n)` 边界扫描、8 秒首帧截止、5 秒帧停滞超时、持续 > 16 MiB/s 断流；流中偶发 Wi-Fi 截断的 `image/jpeg` 帧最多连续容忍丢弃 3 帧，首帧或非 JPEG/超限立即断流；每帧严格按流到达顺序完整像素解码校验 ≤ 4096 长边与 400 万像素并零重编码直通原始 JPEG 字节，确保任意 TCP 分包边界下坏帧判定结果完全一致）。
  - 首帧通过校验后返回 `200 OK`、`Content-Type: application/octet-stream`、`Cache-Control: no-store`、`X-Content-Type-Options: nosniff`、`Connection: close`，随后连续写入 `[4 字节大端无符号长度][完整 JPEG 字节]`（桌面 ≤ 30 FPS，慢客户端直接跳旧帧，单帧总写超时 2 秒且按 ≤ 200 ms 轮询取消/关停）。
- **`GET /api/camera/mjpeg/stream`**（仅已配对 `CallerContext::Lan`）：
  - 绝不自行启动上游；未在推流返回 409 `camera_not_streaming`，桌面未勾选本次分享返回 403 `camera_sharing_disabled`，已有 1 台手机观看返回 429 `camera_busy`；通过后发首帧前及每帧前均复核 `share_lan` 与 `auth.is_pairing_active`（覆盖单令牌 64 槽淘汰与全量吊销），并登记手机套接字供 `kick_lan_viewers` 主动 `shutdown` 立即断流；
  - 按同样二进制帧格式推送（手机 ≤ 10 FPS，单帧总写超时 2 秒），且撤销全部配对令牌会同步作废待消费票据与启动中的 `share_lan` 授权。
- **错误码**：`camera_address_blocked`（400）、`camera_credentials_require_https`（400）、`invalid_settings`（400）、`desktop_session_required` / `lan_read_only` / `camera_sharing_disabled`（403）、`camera_not_configured` / `camera_config_changed` / `camera_not_streaming`（409）、`camera_session_expired`（410）、`camera_busy`（429）、`camera_auth_failed` / `camera_tls_untrusted` / `camera_frame_too_large` / `camera_invalid_stream` / `camera_unreachable`（502）、`host_shutting_down`（503）、`camera_timeout`（504）。
