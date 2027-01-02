# 视频源隐私与局域网 MJPEG 摄像头代理安全规范

> 所属总入口：[`safety.md`](../safety.md)（本文件保留原 `§4.13` 编号）。

### 4.13 三类视频源隐私与局域网 MJPEG 摄像头代理隔离门禁（r118 / r119 / r120，2026-12-16）

- **本机 USB 与小智抓拍隐私边界**：本机 USB 摄像头打开 `/camera` 绝不自动采集，仅用户点击「开始预览」才调用 `getUserMedia`，切源/离页/后台/`pagehide`/桌面托盘隐藏（`moss:window-hidden`）立即停止全部视频轨，macOS 声明 `NSCameraUsageDescription`；小智硬件抓拍不自动触发，仅手动点击或显式开启自动刷新按串行节拍抓取，且设备拾音/思考/播报期间自动让路。
- **源码与测试隔离**：`crates/laser-api/src/camera/mod.rs` 负责设置、密钥、桌面权限、CORS 和下行写流。`crates/moss-lan-camera/src/` 下的 `stream.rs` 管理单活状态，`stream/{desktop,snapshot,upstream}.rs` 分别负责桌面启动、语音抓拍和上游收流，`multipart.rs` 与 `multipart/jpeg.rs` 负责分片与图像校验。
  - 模拟子网、回环源和超时覆盖仅供单测，跨 crate 只允许在 `laser-api` 的 `[dev-dependencies]` 启用 `test-fixtures`。正式构建只使用 `CameraNetworkPolicy::SystemLan`，校验后的连接地址只读。
- **严格 SSRF 白名单（默认拒绝）**：
  - `crates/moss-lan-camera/src/endpoint.rs` 在解析 URL 前逐段校验规范点分十进制 IPv4，通过单次本机网卡枚举快照（fail-closed；Windows 调 `GetAdaptersAddresses`（带 `GAA_FLAG_INCLUDE_GATEWAYS`）读取 `IfType`、`Description` 与网关，无条件排除 `PPP(23)` / `PROP_VIRTUAL(53)` / `TUNNEL(131)` 及 WireGuard / Wintun / OpenVPN / TAP-Windows / VMware / VirtualBox / WSL / Default Switch，Hyper-V 仅在无 IPv4 网关时排除以保留外部虚拟交换机，并直接使用 `OnLinkPrefixLength` 防止 `/32` 误拒；非 Windows 排除 VPN/TUN/WireGuard/Tailscale/Clash/WSL/Docker/网桥 `bridge`/`br-`/`vmnet`/`vboxnet` 等虚拟网卡），所有平台均再用零发包 UDP 内核路由复核确认出站网卡同属该 RFC1918 直连子网，仅放行本机物理局域网直连对端（排除本机全部网卡 IP、子网网络/广播地址、回环、`169.254.0.0/16`、CGNAT `100.64/10`、TUN `198.18/15`、IPv6、域名/mDNS `.local`、十六进制/八进制/整数/短格式 IPv4、内嵌凭据、查询参数、锚点、反斜杠与 `%` 编码），仅放行固定端口 `80/81/8080/8081/443/8443` 与固定路径 `/video` / `/videofeed` / `/stream` / `/mjpeg` / `/mjpeg/1` / `/cam.mjpeg` / `/live`。
  - 上游使用独立受限 `reqwest::Client`（`.no_proxy()`、禁重定向、禁重试、3 秒建连超时、严守系统信任库 TLS 校验不忽略自签证书——证书不被信任或未含该 IP 时返回 502 `camera_tls_untrusted` 且握手阶段即中止不外发凭据、逐条校验所有 `Content-Encoding` 头拒非 `identity` 值、绝不转发 MOSS 桌面会话或 Bearer 头）。
- **桌面主窗口独占控制 + 手机按次显式分享**：
  - 配置、会话与桌面推流（`/api/camera/mjpeg/{settings,session,stop}` 与 `POST /stream`）强制要求 `CallerContext::Desktop`（拒绝普通回环、局域网、语音、MCP 桥、网关与审批），且不放宽前端 `tauri.conf.json` CSP；桌面勾选「本次允许已配对手机观看」（默认关闭、不落盘）仅对当次连接生效，发起连接后前端立即复位勾选项（改地址、断流、自动重连或隐藏窗口绝不延续分享）。
  - `GET /api/camera/mjpeg/stream` 仅允许已配对 `CallerContext::Lan` 在活跃分享期订阅（全局最多 1 台，第 2 台 429 `camera_busy`）；发首帧前与每帧前均在线校验 `share_lan` 与 `auth.is_pairing_active`（覆盖 90 天未使用过期、64 槽淘汰与全量吊销，检查本身不续期），撤销配对会同步作废待消费票据及启动中的 `share_lan` 授权并主动 `shutdown` 手机套接字立即断流。
- **凭据隔离与 fail-closed**：
  - 明文 HTTP 仅允许匿名访问（遇 401/403 明确提示需改用 HTTPS）；HTTPS Basic Auth 凭据仅存 SQLite `app_secrets`（键 `camera.mjpeg.basic.v1`），绑定 `endpoint_sha256` 与配置 `revision`，不写入 `settings.json`、不由任何接口返回、不进过程记录（4 条路由列入 `UNTRACED_ROUTES`）。
  - 更改地址前端自动清空旧表单凭据并由后端禁止沿用旧凭据；配置损坏或底层凭据空值/非法/不匹配一律 400 fail-closed，前端提供显式「重新填写凭据」或「改用匿名保存」恢复路径，绝不静默降级匿名。
- **单活资源上限与急停隔离**：
  - `CameraMjpegHub` 全局仅 1 条活跃上游（独立单线程 Tokio 运行时，与激光设备/作业/DB 锁零交集）；`POST /api/camera/mjpeg/stream` 在非阻塞消费票据后**先归还普通 HTTP 连接名额**再等待旧上游退出与上游首帧，绝不因慢/挂起摄像头挤占本机急停预留槽。
  - 有界 `O(n)` 解析器强制校验 8 KiB 分片头、2 MiB 单帧、`image/jpeg`（每帧按流序 100% 完整像素解码校验长边 ≤ 4096 / 像素 ≤ 400 万并零重编码直通；流中偶发 Wi-Fi 截断帧最多连续容忍丢弃 3 帧且任意分包边界结果一致，首帧或非 JPEG/超限立即断流）、8 秒首帧截止、5 秒帧停滞超时、16 MiB/s 持续超速断流与 2 秒单帧总写截止；
  - 桌面宿主 `hide_main_window` 与 `shutdown_desktop_services` 在 Rust 侧直接调用 `ApiService::stop_camera_mjpeg_streams()` 兜底切断上游，不依赖 WebView 事件可达。
- **语音按需多源看图门禁（n235，Phase 0–3 已接线；默认关闭）**：
  - ① **外置 USB 硬排除内置镜头**：`crates/moss-local-camera`（第 0 层，不引 `nokhwa` / `cameras` / OpenCV）对 Windows / macOS 读取真实总线与设备类型属性（Windows 要求 `removable == true` 或 `in_local_container == false`，属性缺失一律归 `Unknown` fail-closed），`capture_jpeg` 双重校验只放行实时枚举到的 `ExternalUsb` 具体 ID（绝不回退默认摄像头，绝不调 `requestAccess`；`request_permission` 设 60s 上限）；
  - 预热完成后按 `120ms` 最小间隔最多连取 3 帧（第 2/3 帧异常不丢已有好帧，用户取消绝不偷用已抓帧），先停流灭灯再按统一算子（`FrameQuality` + `select_best_frame_index`：剔除平均亮度 `<20` / `>235`、相邻漂移 `>6%` 取后续稳定帧、1px 4-邻域奇数步长拉普拉斯择优）编码返回；
  - 宿主 `DesktopCameraHost` 再用 `usb_capture_lock.try_lock()` 并发互斥并在返回后复核 `config_epoch` 与最新策略（抓拍途中改设置或关开关立即作废，不写摘要不送模型），仅主窗口显式命令 `voice_camera_request_permission` / `voice_camera_test`（`capabilities/voice-vision.json` + `require_main_window`）可触发首次授权；
  - ② **局域网单帧进程内抓取**：`ApiService::voice_camera_mjpeg_snapshot` 不新增 HTTP 路由、不启用 `share_lan`、每次重核白名单与凭据一致性，直接复用第 0 层 `moss-local-camera` 同一套曝光+1px 邻域锐度算子（空闲抓拍单次解码同步算分、收帧即断，桌面同配置播流走 `wait_next_frame` 按 `120ms` 间隔取新帧且退出不关桌面/手机流；两路补帧均最多 3 帧且上限为 `min(首帧 + 600ms, 总截止 - 300ms)`、采集层零重编码直通原帧（后续送视觉模型前再统一重压剥离 EXIF/GPS，见 n236）、空闲可被桌面开流抢占）；
  - ③ **选源、开关、通知与模拟轮边界**：`lan_enabled` 与 `usb_enabled` 默认关闭（前端关→开强制 `showConfirm`；开关在摄像头页，n251 起首次系统授权只在用户打开 USB 开关并点“允许”之后请求，没拿到授权不保存；n254 起没插外置 USB 也能先打开，此时编号为空、恒不可用，插上后在摄像头页由用户点“允许”才绑定，换口后编号变了也要重新确认，绝不按名字自动绑定；**关→开不弹确认的唯一可用例外**：重新打开以前确认过的那台，且同时满足当前一台外置都没插、系统摄像头权限已授予，此时沿用原系统编号，同一编号插回即恢复、不再问；插着任何外置（包括另一台）、编号变了或权限未授予时仍须确认），视觉总开关已取消（n252，2026-12-24 用户确认）：固定枚举 `camera_look_tool`（已登记 `BUILTIN_VOICE_ONLY_TOOLS` 接入 `mcp_disabled_tools`）每轮都交给对话模型，由它按意思决定要不要看，粗筛不剪、不靠词表；
  - 要彻底不让小智看图就在「MOSS 内置工具」里取消它，取消后工具与提示词都不出现，设备自带的 `self.camera.take_photo` 也不给模型、不执行。
  - 工具先查看图模型再选摄像头，没有可用模型时只说原因、不拍照。
  - 旧设置里关着视觉总开关但允许过主机摄像头的，升级后两路主机摄像头改为关闭，要用户到摄像头页重新打开。
  - 并在 `CameraTurnLatch` 原子限制本轮仅拍 1 次（并发/重试被拦返 `Reply` 防吞首路结果，失败/询问返 `Speak` 绝不换源，强制转发旧工具不写 `sticky`），`allowed_devices` 可收窄允许调用主机摄像头的小智（前后端均按 32 台上限报错），`HostCameraSource::capture` 在超时/丢弃/停服时经 `CancelOnDrop` + `CancelBridgeGuard`（创建失败 fail-closed）实时取消，`vision_save` 推进 `VisionAuthTracker` 单调代次并在关开关、换设备、改 `allowed_devices` 或禁工具时清抓拍摘要（只有尺寸、来源等，不含图片）；
  - `host_capture_count` 经 `builtin_status` 触发 `voice-camera` 系统通知；**主机摄像头（USB/LAN）照片全程纯内存、零落盘、不进 `ProcessTrace` 附件，识图后不留原图**（n271；开启照片留进对话历史时只留缩小图；按用户选择保留小智 `/mcp/vision/explain` 成功路径 `trace.save_file`）；模拟轮次与测试时间窗内所有来源统一受 §4.6 「允许 AI 测试看照片」长期开关门禁约束（n270 取代 n262 / n263 一次性许可规定）。
