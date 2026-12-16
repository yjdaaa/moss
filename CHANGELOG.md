# Changelog

代码修复与功能变更记录，格式参考 Keep a Changelog；条目要求见 [`AGENTS.md`](AGENTS.md)“变更记录”。

## [Unreleased]

### 修复摄像头两期审查全部 21 项缺陷并补齐 USB/局域网实用优化（r120，2026-12-16）

- **现象**：Codex GPT-6.3 对摄像头两期改动（`r118`/`r119`）复审揪出 3 处 Blocker、13 处 Important 与 5 处 Minor 缺陷，涵盖桌面建连等待首帧阻塞 HTTP 急停并发槽、手机分享勾选跨连接残留、改 URL 误带旧凭据、单令牌淘汰/断流窗口、Windows 网卡掩码与 VPN 网卡误判、分包边界与二次方复制及画板延迟恢复叠图；同时缺少 USB 分辨率/帧率与对焦曝光锁、三源独立翻转记忆、`/videofeed`/`/live` 模板与可选退避自动重连。
- **根因与修复**：① 后端（`laser-api`）：`POST /stream` 消费票据即归还 HTTP 槽再等首帧；`endpoint.rs` 单快照+Windows `prefixlen`+排 VPN/TUN+UDP 内核路由校验并扩 `/videofeed`/`/live`；`multipart.rs` 修 3 处分包边界、混用 `\n\r\n` 与 `O(n)` 扫描；`stream.rs` 查全部 `Content-Encoding`、明文 HTTP 401/403 专提示、首/每帧复核 `is_pairing_active`、撤配对作废在途授权并主动 `shutdown` 套接字、2 秒整帧写截止、Wi-Fi 连续 ≤3 帧截断容错且按流序逐帧完整解码防分块漂移；`GET /stream` 入口校分帧、凭据空值判损坏。② 前端：一次性消费复位 `shareLan`、改地址清表单凭据、损坏态给显式恢复、首帧实绘才入 `live`、`O(n)` 解包、USB 可选 480p/720p/1080p 与 15/30 FPS+持久 `deviceId`+对焦/曝光锁、三源独立方向、局域网 4 模板与默认关 2s/4s/8s 自动重连（强 `share_lan:false`）、画板防临时/持久底图叠加；另归档画板透视标定规划文档。
- **验证**：新增 `laser-api` 13 项摄像头单元/集成测试（含 B1/I1–I8/M1–M5 及分块不变性回归）与前端 `cameraState.test.mjs` / `drawScenePersist.test.mjs` / `camera.browser.mjs` 回归；经第 2 轮独立复审（含 Codex 发现分块时序问题与 Carbon High 揪出 5 项前端状态机/约束缺陷）补修后第 3 轮清零签收（0 Blocker / 0 Important / 0 Minor）；`node scripts/verify.mjs --finish --serial`（142 项脚本、全工作区 clippy 与 Rust nextest、ESLint、777 项前端单测、26/26 项浏览器测试、前端构建、41 项回环 E2E 与本机 `MOSS.app` 快更验签）全绿并完成 `/camera` 实屏核验；`endpoint.rs`/`server.rs`/`camera.browser.mjs` 的 Windows 分支待 CI、真实 USB/局域网摄像头待实机验证，状态 `partial / unverified`。
- **关联**：`crates/laser-api/src/{auth,server,camera/{endpoint,multipart,stream,mod},tests/camera}.rs`、`frontend/src/{cameraApi,cameraState,useUsbCamera,useMjpegCamera}.js`、`frontend/src/{pages/CameraPage.jsx,components/draw/useDrawScenePersistence.js,styles/14-app-update-camera.css}`、`frontend/tests/{camera.browser,cameraState.test,drawScenePersist.test}.mjs`、`docs/`。

### 摄像头页新增受控局域网 MJPEG 视频流代理与手机按次只读分享（r119，2026-12-16）

- **现象**：此前 `/camera` 仅支持本机 USB 摄像头与小智单帧抓拍，无法流畅接入闲置手机（IP Webcam）或 ESP32-CAM 等局域网 MJPEG 视频流；直接从前端连接外部局域网地址会破坏 Tauri CSP 边界，且存在 SSRF、凭据泄露、多路拉流拖死设备或占用急停连接槽的风险。
- **根因与修复**：① 后端代理：`laser-api` 新增 `/api/camera/mjpeg/{settings,session,stop,stream}`（独立于语音与激光锁、列入 `UNTRACED_ROUTES` 且禁查询参数），强校点分十进制 IPv4 + 本机 RFC1918 直连子网（跨网卡排本机/网络/广播与超宽掩码）+ 固定端口与 5 路径；受限客户端禁代理/跳转/重试/压缩；有界解析器校 8 KiB 头、2 MiB 单帧与 ≤4096/400 万像素真实 JPEG；单活上游跑独立 Tokio 运行时，升级即释 HTTP 槽保急停名额，下行 `[4B 长度][JPEG]`（桌面 ≤30 / 手机 ≤10 FPS）。② 权限与凭据：配置与开流仅限桌面主窗口，HTTPS Basic Auth 绑定端点哈希与修订号存 `app_secrets`（`camera.mjpeg.basic.v1`），子字段/凭据坏时拒建连并支持清除自愈；手机 `GET /stream` 仅在桌面按次开启分享时限 1 台，托盘隐藏/退出/撤令牌立断。③ 前端：新增 `cameraApi.js` / `useMjpegCamera.js`，三源切换、远程只读观看、真 PNG 导出与临时底图隔离（同步文档与 `r119`）。
- **验证**：新增 `laser-api` 10 项摄像头安全/协议/TCP 流式集成测试与 `moss-desktop` 托盘停流顺序单测，扩展 `cameraState.test.mjs` 与 `camera.browser.mjs`（含桌面/远程手机双上下文实测）；经 2 轮独立只读复审清零（0 Blocker / 0 Important / 0 Minor）；`node scripts/verify.mjs --finish --serial`（142 项脚本、全工作区 clippy 与 Rust nextest、ESLint、776 项前端单测、26/26 项浏览器测试、前端构建、41 项回环 E2E 与本机 `MOSS.app` 快更验签）全绿并完成 `/camera` 实屏核验；`lib.rs` Android 分支与 `server.rs`/`camera.browser.mjs` Windows 分支待 CI、真实局域网摄像头与真机手机待实机验证，状态 `partial / unverified`。
- **关联**：`crates/laser-api/{Cargo.toml,src/{lib,service,auth,access,process_trace,routes,server,tests}.rs,src/routes/system.rs,src/camera/{endpoint,multipart,stream,mod}.rs,src/tests/camera.rs}`、`apps/desktop/src-tauri/src/lib.rs`、`frontend/src/{cameraApi,useMjpegCamera,cameraState,cameraFrame,main}.js`、`frontend/src/{components/SideNav.jsx,pages/CameraPage.jsx,styles/14-app-update-camera.css}`、`frontend/tests/{cameraState.test.mjs,camera.browser.mjs}`、`docs/`。

### 摄像头页新增本机 USB 实时预览，并统一真实 PNG 导出与画板临时参考底图隔离（r118，2026-12-16）

- **现象**：此前 `/camera` 仅支持小智单帧抓拍且绑定桌面内置语音服务，连续刷新卡顿（约 0.8～1.5 帧/秒）、官方链路无法进入；保存照片可能生成 `.jpg`/`.webp` 文件名与桌面端 `export.rs` 扩展名白名单冲突；桌面藏进托盘时 WebView 可能漏发 `visibilitychange` 导致媒体轨道未即时释放。
- **根因与修复**：① 入口与双源：`/camera` 解耦内置语音服务，对桌面端（含官方链路）与本机回环安全浏览器开放（经 `isReadOnlyReferenceClient()` 拦远程、局域网与 Android），新增符合 WAI-ARIA Tabs 语义的「本机摄像头 / 小智抓拍」切换（仅存 `moss_camera_source_v1`），USB 源下页面停轮询小智；② 本机采集与托盘停流：新增 `useUsbCamera.js`（720p/30 FPS、不自启、同步 `statusRef` + 代次/枚举锁防竞态、切设备先停旧流、`play()` 失败停轨且启动期可取消、拔出保留禁用占位不回退内置镜头），macOS `Info.plist` 增 `NSCameraUsageDescription`，`lib.rs` 3 处隐藏路径统一先发 `moss:window-hidden` 再隐藏（失败保可见），前端等监听就绪再采集；③ PNG 与底图隔离：新增 `cameraFrame.js` 统一真实 PNG 导出，USB 垫图标记 `temporary: true` 仅留内存并剥离存档、孤儿文件、预览 `scene_json` 与修订签名（同步 `frontend-behavior.md`、`feature-glossary.md`、`r118`）。
- **验证**：补齐 `cameraState.test.mjs`、`sideNavItems.test.mjs`、`drawScenePersist.test.mjs`、`lib.rs` 托盘隐藏顺序/失败单测及 `camera.browser.mjs` 四角像素 PNG 解码、真 JPEG 重编码、拔出/取消/`play()` 拒绝/托盘监听失败实测；经 3 轮只读复审（含 Codex 6.3 异构首轮 + 独立上下文复核）清零（0 Blocker / 0 Important / 0 Minor）；`node scripts/verify.mjs --finish --serial`（142 项脚本、全工作区 clippy 与 Rust nextest、ESLint、775 项前端单测、26/26 项浏览器测试、前端构建、41 项回环 E2E 与本机 `MOSS.app` 快更验签）全绿并完成 `/camera` 实屏核验；`camera.browser.mjs` Windows 分支及 `lib.rs` Windows/Android 分支待 CI、真实 USB 摄像头待实机验证，状态 `partial / unverified`。
- **关联**：`apps/desktop/src-tauri/{Info.plist,src/lib.rs}`、`frontend/src/{cameraFrame.js,useUsbCamera.js,cameraState.js,drawReference.js,drawConnection.js,drawScenePersist.js,main.jsx}`、`frontend/src/components/{SideNav.jsx,draw/useDrawBoardIO.js,draw/useDrawScenePersistence.js}`、`frontend/src/pages/CameraPage.jsx`、`frontend/src/styles/14-app-update-camera.css`、`frontend/tests/{camera.browser.mjs,cameraState.test.mjs,drawScenePersist.test.mjs,sideNavItems.test.mjs}`、`docs/`。

### 优化 TTS 引号与书名号流式分句，并细化第三方 MCP 停用态权限展示与重连提示（n234，2026-12-15）

- **现象**：TTS 流式分句器此前遇标点直接切句，会把紧随的右引号/括号残留在下一句开头、把短书名号 `《你好，李焕英》` 从中间劈开，且英文 `"OK." Then` 遇闭引号无法在句点切分；第三方 MCP 卡片在服务停用时把工具权限下拉框误显为「禁用」，且修改已启用服务的单工具权限时未提示重连或本机程序重启。
- **根因与修复**：`moss-voice-providers/src/text.rs` 新增 `absorb_closers`（吸收标点后已到达缓冲的闭合引号/括号及句末连标，不跨 `\n` 且冒号后不吞对称直引号 `"`/`'`；英文句点跳过闭引号遇空白正常切句），在 `clean_for_speech` 中剥除跨块残留的句首非对称闭合符（保留英文对称开引号），并由 `Segmenter::find_cut`、`last_pause` 与 `find_display_cut` 共用 `BookTitleGuard`（`《》` 上限 12 字、支持嵌套、超长或遇 `\n` 归零，严守 `Segmenter cut <= DisplaySentenceTracker cut`）；`VoiceMcpCard.jsx` 工具下拉框改读已保存 `config.policies?.[tool.original]`（默认 `ask`），停用时旁注「服务已停用」并支持预改，改权限弹窗按启用/停用及 `stdio` 区分重连/重启提示（同步 `n234` 与 `moss-external-mcp.md`）。
- **验证**：`text.rs` 新增覆盖 13 类引号/书名号/字幕联动/超时与冒号边界的回归测试，`voiceMcp.browser.mjs` 补齐 `streamable_http` 启用/停用与 `stdio` 三态弹窗及停用态策略编辑断言；经 2 轮独立上下文只读复审清零（0 Blocker / 0 Important / 0 Minor）；`node scripts/verify.mjs --finish --serial`（142 项脚本、全工作区 clippy 与 2299 项 Rust 单测、ESLint、772 项前端单测、26/26 项 Playwright 浏览器测试、前端构建与本机 `MOSS.app` 快更验签）全绿；`voiceMcp.browser.mjs` Windows 分支待 CI、真机语音待实测，状态 `partial / unverified`。
- **关联**：`crates/moss-voice-providers/src/text.rs`、`frontend/src/components/VoiceMcpCard.jsx`、`frontend/tests/voiceMcp.browser.mjs`、`docs/integration/moss-external-mcp.md`、`docs/integration/revisions/native-voice-spec.md`。

### 补齐视觉与画板 AI 的 P0 隐私/防乱扣费门禁及 P1 跨平台协议兼容加固（n233 / r117，2026-12-15）

- **现象**：视觉与画板 AI 经官方文档核查与架构审计暴露出 P0 隐私/防乱扣费缺口与跨平台协议隐患：视觉总开关关闭时 Colab 可绕过或误显接管中、失败追踪仍存照片/原文、在途拒图写 `TextOnly` 后被 `still_current` 覆写为 403、含图轮次可能切到备用模型或跨热换/声纹残留历史照片；画板 `/api/draw/ai-parse-instruction` 对异常输出静默降级 `semantic_edit` 易触发付费重绘、损坏配置或并发保存存在错发旧密钥风险，且多平台思考/推理模型与 `gpt-image-*` 存在参数兼容缺口。
- **根因与修复**：① 视觉与语音（`n233`）：总开关优先于 Colab；`still_current` 解耦 `TextOnly` 保 400；`Turn::answer`/`report` 异步复核 `keep_in_history()` 并原地清普通/个人历史图，`replace_pipeline` 清图并递增无锁代次；含图轮禁切 `fallback_llm`；失败追踪仅记元数据；补 Gemini/GPT-5.1+ 关思考、`max_completion_tokens` 切换、共享超时/2 次上限、成功后写缓存、大小写不敏感剥 `<think>`、省略 `content` 2048 重试与数组 `delta`。② 画板 AI（`r117`，收紧 `r116`）：`ai-parse-instruction` 仅显式对象 `{"route":"semantic_edit"}` 路由重绘，异常一律 502；配置/密钥加锁原子读写且损坏 400；新建 `draw_ai_cloud/text.rs`，`gpt-image-*` 省 `response_format` 且仅 400/422 拒参重试一次，补 HTTP 200 错严判、`User-Agent`、摘要 `error_code` 与现役模型示例。
- **验证**：补齐 6 个 Rust crate 与 `draw-ai-bar.browser.mjs` 回归测试；经 Codex 报出 2 处真实缺陷并补修后再经独立上下文 2 轮只读复审清零（0 Blocker / 0 Important / 0 Minor）；`node scripts/verify.mjs --finish --serial`（142 项脚本、全工作区 clippy 与 Rust nextest、ESLint、772 项前端单测、26/26 项 Playwright 浏览器测试、前端生产构建、41 项回环 E2E 与本机 `MOSS.app` 快更验签）全绿并完成 `/draw` 实屏核验；Android/Windows 平台分支待 CI，真机与云端模型待实测，状态 `partial / unverified`。
- **关联**：`crates/laser-contracts/src/draw_ai.rs`、`crates/laser-api/src/{lib,service,process_trace,draw_ai_cloud}.rs`、`crates/laser-api/src/draw_ai_cloud/{text,images,download}.rs`、`crates/moss-voice/src/models/probe.rs`、`crates/moss-voice-providers/src/{openai,text,vision}.rs`、`crates/moss-voice-server/src/{lib,vision,person_context,session/,conversation/}`、`crates/moss-voice-host/src/builtin/vision.rs`、`frontend/src/{drawAiGenerate.js,components/draw/useDrawSelectionAiEdit.js}`、`docs/developer/{api-contracts,safety}.md`、`docs/integration/revisions/`。

### 修复视觉看图响应兼容与结构化诊断，并改写小智拍照上传误报（n232，2026-12-15）

- **现象**：Windows 实机对话中设备成功把照片传到 `/mcp/vision/explain`，但思考型或非标准 OpenAI 兼容视觉模型返回 HTTP 200 后被判为无细项的 `Malformed`；服务端回 502 后，ESP32-S3 固件向 `self.camera.take_photo` 固定回复 `Failed to upload photo`，误导对话大模型判断为摄像头故障并让用户重启小智；403 `vision_disabled` 也缺少无图时间线记录。
- **根因与修复**：`OpenAiVision` 复用 `openai::fast_reply_params` 跨服务商关思考（保持 `max_tokens: 512`）并附带 `User-Agent: moss/<ver>`，400/422 先判拒图再去参重试并记忆 `mark_thinking_off_unsupported`，支持数组 `content`（跳过 `thinking`/`reasoning` 块）与 HTTP 200 内嵌 `error`（忽略空串与 `0`，严判拒图同步写 `TextOnly` 缓存），`endpoint()` 归一化裸阿里兼容域名；`VisionFailure::Malformed(MalformedDetail)` 携带封闭脱敏枚举；服务端保留 502（按类别返回细化 `error.code`）、403 补无图无原文 `vision` 时间线，并新增 `VisionFailureStore`（上限 8、60s TTL、绑定请求起始与下发时刻防串轮，桌面预览不污染），在 `self.camera.take_photo` 报非 `Failed to capture photo` 错时改写为固定安全中文说明（同步 `api-contracts.md`、`safety.md` §4.12 与 `n232`）。
- **验证**：新增 `moss-voice-providers` 7 项、`moss-voice-server` 4 项与 `moss-voice-host` 1 项单元/集成回归（覆盖 `MalformedDetail`、数组 `content`、HTTP 200 内嵌错、400/422 重试缓存与拒图短路、裸域名归一化、`Oversize`、`VisionFailureStore` 时刻防串轮、502/403 无图时间线、预览过期宽限窗与 WebSocket+HTTP+LLM 改写）；经 2 轮 Claude 异构复审清零（0 Blocker / 0 Important）并顺手补齐末轮 2 项 Minor，`node scripts/verify.mjs --finish --serial`（142 项脚本、全工作区 clippy、2286 项 Rust 单测与本机 `MOSS.app` 快更验签）全绿；`builtin/vision.rs` 含 Windows 分支待 CI、真机 ESP32-S3 与云端视觉模型待实机复测，状态 `partial / unverified`。
- **关联**：`crates/moss-voice-providers/src/vision.rs`、`crates/moss-voice-server/src/{vision,lib,session,session/device,session/connect,tests/chat/device_mcp}.rs`、`crates/moss-voice-host/src/builtin/vision.rs`、`docs/developer/{api-contracts,safety}.md`、`docs/integration/revisions/native-voice-spec.md`。

### 修复 AI 中心拍照读卡保存门禁、联调状态提示及筛选高亮与精简顶栏避让（2026-12-15）

- **现象**：AI 中心（`/ai`）存在 3 处逻辑隐患与 4 处视觉/文案问题：拍照读卡缺某项推荐时禁用复选框仍打勾且绕过按钮禁用门禁；保存期间未锁定选卡/重传控件，后台切卡会导致反馈串写或半截中断；桌面内置语音拉状态失败时联调区静默消失；「AI 任务记录」筛选标签无高亮、精简顶栏压住首行文案、联调区仍残存旧“上方对话记录”文案且 940px 窗口下 3 列状态卡过挤、空态存在双主按钮抢焦。
- **根因与修复**：`CardReadCard.jsx` 按 `effective.raster` / `effective.photo` 计算真实勾选态与保存门禁（双缺时引导点选上方深浅表），保存期间锁定选卡/刷新/选照片控件并经 `savingRef`/`pendingCardResyncRef` 防止后台刷新中途换卡（保留 `mountedRef` 让已定参数保存跑完且 `onLog` 必记、仅反馈按当前卡过滤），空态按钮降为 `btn-ghost`；`AiBenchAssistantCard.jsx` 在 `builtin` 模式下补 `#voice-ai-bench-voice-loading` / `#voice-ai-bench-voice-error` 与重试按钮并修正 `aiBench.js` 引导文案；`AiTaskRecordsCard.jsx` 筛选芯片 `is-active` 改为 `.on`；`06-shell.css` 给 `.ai-center-page` 补精简顶栏 `44px` 顶距、`16-voice-tts-bench.css` 放宽 `.is-three-up` 单列断点至 `1080px`（同步 `frontend-behavior.md`）。
- **验证**：扩展 `cardRead.test.mjs`、`laserBenchPrompt.test.mjs` 与 `aiCenterRecords.test.mjs`，经 2 轮异构复审清零（0 Blocker / 0 Important）、Playwright 实屏截屏复核与 `node scripts/verify.mjs --finish --serial`（142 项脚本单测、ESLint、772 项前端单测、26 项浏览器测试、前端构建与本机 `MOSS.app` 快更验签）全绿；无硬件实机依赖变动，状态 `PASS`。
- **关联**：`frontend/src/components/ai/{CardReadCard,AiTaskRecordsCard}.jsx`、`frontend/src/components/voice-builtin/AiBenchAssistantCard.jsx`、`frontend/src/voiceState/aiBench.js`、`frontend/src/styles/{06-shell,16-voice-tts-bench}.css`、`frontend/tests/{cardRead,laserBenchPrompt,aiCenterRecords}.test.mjs`、`docs/developer/frontend-behavior.md`。

### 修复摄像头页状态门禁、官方链路阻断与照片导出，并优化视口铺满与小图等比放大（2026-12-15）

- **现象**：桌面端「摄像头」页此前存在 3 处逻辑缺陷与 4 处版面问题：设备断线或能力清单确认无拍照工具时抓拍按钮仍滞后可达 4 秒；切到官方小智链路后页内仍显示「启动内置语音服务」并继续轮询 `camera_frame`；无画面仅报错时点「清空画面」才可消错；ESP32-S3 低分辨率画面（320×240）偏小、底部留白过多、左侧服务状态折行，且窄宽精简顶栏会压住卡片顶边。
- **根因与修复**：`cameraState.js` 新增 `cameraEffectiveCaptureState` 合并 4 秒 `builtinStatus` 与高频 `frameMeta`（离线/确认无拍照工具/未开远程控制立即禁拍，`device_tools_ready=false` 保留手动抓拍触发后端 `tools/list` 自愈，按钮与 `shouldAutoCaptureNext` 共用同一门禁）；`main.jsx` 传入 `voiceMode`，官方链路下展示 `#camera-official-banner`、清缓存帧、停轮询并隐藏直启按钮；报错条增 `#camera-error-dismiss` 与 `#camera-clear-btn` 解耦；新增「保存」（`#camera-download-btn`）走纯本地 `dataUrlToBlob`（绕开 Tauri CSP）+ `exportFile`；样式改为弹性视口铺满、保留 `--ob-dock-clearance` 浮窗避让、低分图等比放大与精简顶栏让位（同步 `frontend-behavior.md`）。
- **验证**：扩展 `cameraState.test.mjs` 与 `camera.browser.mjs`（含默认/翻转保存实调 `save_export_file`、跨轮询关错不反弹与新 `error_seq` 重现、能力同步自愈、官方链路 0 次 `camera_frame` / `voice_builtin_start` 调用）；经 3 轮异构复审清零（0 Blocker / 0 Important）、Playwright 实屏截屏指标复核与 `node scripts/verify.mjs --finish --serial`（142 项脚本单测、ESLint、772 项前端单测、26 项浏览器测试、前端构建与本机 `MOSS.app` 快更验签）全绿；`camera.browser.mjs` Windows 分支待 CI、真机 ESP32-S3 抓拍及真实桌面端默认保存待实机复测，状态 `partial / unverified`。
- **关联**：`frontend/src/{cameraState.js,main.jsx,pages/CameraPage.jsx}`、`frontend/src/styles/{06-shell.css,14-app-update-camera.css}`、`frontend/tests/{cameraState.test.mjs,camera.browser.mjs}`、`docs/developer/frontend-behavior.md`。

### 按模块化零行为改动拆分 5 个超大单文件，降低维护耦合与修改风险（2026-12-15）

- **现象**：`moss-voice` 的 `models.rs`（4451 行）与 `settings.rs`（3910 行）、`moss-voice-server` 的 `conversation.rs`（5874 行）、`moss-voice-host` 的 `managed_clone.rs`（4185 行）以及前端 `DrawPage.jsx`（2679 行）长期膨胀，单文件修改易牵连且阅读与审查成本高。
- **根因与修复**：保留全部原有公开导出、接口、默认值与安全门禁不变，零行为改写拆分为子模块目录：`models.rs` 拆为根模块 + 10 个子文件 + 4 个测试文件；`settings.rs` 拆为根模块 + 11 个子文件 + 5 个测试文件；`conversation.rs` 拆为根模块 + 16 个子文件（含 `gate.rs` 原样保留 `TurnGate`/`ToolLatch`、`tools_future` 与快照边界）；`managed_clone.rs` 拆为根模块 + 7 个子文件 + 5 个测试文件（原 `pub(super)` 严格收口为 `pub(in crate::builtin)`、锁顺序与守卫变量原样保留）；`DrawPage.jsx` 完成 D0（13 处源码测试改用 `readPageSource`，断言不变）、D1（4 个顶层 JSX 组件）与 D2（`useDrawDrawer` / `useDrawScenePersistence`），未触碰 D3 预览与发送/急停链路；同步 `architecture.md`、`moss-native-voice-spec.md` 与 `scripts/voice-bench/` 路径注释。
- **验证**：各 crate 拆前后测试总数零变化（`moss-voice` 178、`moss-voice-server` 534、`moss-voice-host` 133）；`conversation.rs`、`managed_clone.rs`、`DrawPage.jsx`（D0–D2）3 项高风险拆分全部经全新上下文异构复审首轮签收（0 Blocker / 0 Important）；`node scripts/verify.mjs --finish --serial --e2e`（142 项脚本、全工作区 clippy 与 2274 项 Rust 单测、ESLint、770 项前端单测、26 项浏览器测试、前端构建、41 项回环 E2E 与本机 `MOSS.app` 快更验签）全绿；`managed_clone/tests.rs` 与 `asr-bench.mjs` 的 Windows 分支待 CI、真实小智与声音克隆待实机复测，状态 `partial / unverified`。
- **关联**：`crates/moss-voice/src/{models.rs,models/,settings.rs,settings/}`、`crates/moss-voice-server/src/{conversation.rs,conversation/}`、`crates/moss-voice-host/src/builtin/{managed_clone.rs,managed_clone/}`、`frontend/src/{pages/DrawPage.jsx,components/draw/{DrawBoardCanvas,DrawFloatingToolbar,DrawBottomDock,DrawDrawer}.jsx,components/draw/{useDrawDrawer,useDrawScenePersistence}.js}`、`frontend/tests/*.test.mjs`。

### 画板 AI 补齐 OpenAI 兼容与阿里云百炼协议，并支持文本模型解析一句话本地微调（r116，2026-12-15）

- **现象**：创作画板 AI 生图此前仅支持 OpenRouter，国内用户无法直连常见 OpenAI 兼容中转或阿里云百炼；选中浮条「一句话微调」仅靠本地固定短句规则，稍复杂的尺寸缩放与图层组合表达就会退回收费云端改图（矢量图还无法走云端改图）。
- **根因与修复**：`DrawAiProviderKind` 扩为 `openrouter` / `openai_compat` / `dashscope`（默认 `openrouter` 兼容旧配置），新增 `draw_ai_cloud/{images,download}.rs` 支持 OpenAI Images（含 multipart 改图）、百炼同步多模态接口与防 SSRF 无鉴权图片下载（禁代理/重定向、私有网段拦截、`resolve_to_addrs` 绑定、20 MiB 与共享 90 秒上限）；换服务强制先删旧密钥再写配置（写新密钥失败仅在回滚设置成功后恢复旧密钥），改图校验 `expected_provider`/`expected_base_url`；新增 `POST /api/draw/ai-parse-instruction` 复用 `svg_model` 解析 1～3 步本地动作（15 秒超时，过程记录只记字数与动作类型）；前端三段路由（解析报错中止不转付费重绘、单次原子撤回、按服务分键确认、切协议清模型名）并同步安全/接口/设计文档与 r116。
- **验证**：新增 `laser-contracts` 协议/解析单测、`download` SSRF 单测、`laser-api` 4 项回环集成测试及前端单测与 2 项浏览器测试（含解析 502 不调重绘、切协议清模型名）；经 2 轮异构复审清零（0 Blocker / 0 Important）与 `node scripts/verify.mjs --finish --serial`（142 项脚本、全工作区 clippy 与 2274 项 Rust、770 项前端、26 项浏览器、前端构建、41 项 E2E、本机 `MOSS.app` 快更验签）全绿；Windows 浏览器测试分支待 CI、三协议真实密钥（含 `gpt-image-1` `response_format`）未联调，状态 `partial / unverified`。
- **关联**：`crates/laser-contracts/src/draw_ai.rs`、`crates/laser-api/src/{draw_ai_cloud.rs,draw_ai_cloud/{download,images}.rs,routes.rs,routes/workflow.rs,process_trace.rs,tests/draw_ai_cloud.rs}`、`frontend/src/{drawAiGenerate.js,drawAiEdit.js,components/draw/{DrawAiSettingsPanel,AiGenerateModal,DrawSelectionAiBar}.jsx,components/draw/useDrawSelectionAiEdit.js}`、`frontend/tests/{drawAiEdit.test,drawAiGenerate.test,draw-ai-generate.browser,draw-ai-bar.browser}.mjs`。

### 全组合语音开口耗时改真机中位数优先并在链路栏展示，同步排除模拟轮次（n231，2026-12-15）

- **现象**：云端 / Edge / Colab / 受管克隆混搭组合无法记录真机开口耗时；顶部「当前语音链路」栏不展示当前组合耗时；4 张方案卡按最近 10 轮最大值展示易受单次冷启动拉高；全服 `latency_summary` 未过滤模拟测试轮次。
- **根因与修复**：`SchemeLatencyStore` 放宽 `ASR`/`TTS` 为“本地 spec 或安全标签”（先脱敏校验再折空白为 `_`，拒绝 `fallback`/`unknown`/密钥/URL/IP/路径），与 `chain_test` 共用标签规则并由 `voice_builtin_status.current_combo_key` 下发当前组合键（不入诊断包；降级回老版本时老版本会忽略新云端键）；`DiagnosticsLog::finish_timing` 写入全服汇总前过滤 `simulated`；前端 `comboLatencyView` / `currentComboLatencyView` 统一改为最近 10 轮中位数（悬停保留最快/最慢与试跑估算），顶部链路栏新增单一 `#voice-builtin-combo-latency` 胶囊，`SchemeCardsSection` 停止写 `localStorage`（仅只读兼容旧缓存；同步 `native-voice-spec.md` n231、`api-contracts.md`、`frontend-behavior.md`）。
- **验证**：新增 `latency_summary_ignores_simulated_turns`、`n231_live_current_combo_key_matches_turn_timing_before_and_after_tts_hot_swap`、`n231_managed_clone_and_colab_shared_tags_align_combo_keys` 并扩展 `scheme_latencies_*`、`n165_chain_test_local_override_*`、`voiceSchemeCards.test.mjs` 与 `voice-center.browser.mjs`；经 3 轮异构复审闭环与 `node scripts/verify.mjs --finish`（142 项脚本单测、全工作区 clippy 与 2263 项 Rust 单测、767 项前端单测、26 项浏览器测试、前端构建与本机 `MOSS.app` 快更验签，单测改本机回环后复跑 `--affected` 全绿）；涉及 `managed_clone.rs` / `voice-center.browser.mjs` 的 Windows 分支待 CI、真机小智待复测，状态 `partial`。
- **关联**：`crates/moss-voice-server/src/{lib,state}.rs`、`crates/moss-voice-host/src/builtin/{scheme_latency,conversation,chain_test,status,device_switch_tests}.rs`、`frontend/src/{voiceState/schemeCards.js,components/voice-builtin/{BuiltinModelGroups,SchemeCardsSection}.jsx}`、`frontend/tests/{voiceSchemeCards.test.mjs,voice-center.browser.mjs}`。

### 补齐运行日志与崩溃同步落盘、前端异常上报、诊断包日志尾部及 llm_request 去重（r115，2026-12-14）

- **现象**：Windows GUI 正式版无控制台窗口，程序崩溃或后台 `eprintln!` 报错硬盘零痕迹；前端未捕获异常不落盘；关闭「完整过程记录」后服务启停与告警也停止落盘；诊断包缺运行日志且启动失败页无法直接打开日志目录；`llm_request` 每轮重复写完整提示词与工具 schema。
- **根因与修复**：下沉脱敏至 `laser_runtime::redact`（同替 `HOME`/`USERPROFILE`）并新增 `app_log`（`<runtime_root>/logs/app/moss.log`，2 MiB × 5 轮转，改名失败保历史退避且 2 倍上限原地截断；有界通道异步写盘 + 崩溃钩子先发 `0x18` 再无锁同步落盘），替换生产 `eprintln!` 并设 `check-repo-hygiene.mjs` 门禁；新增 `errorReport.js` + `report_frontend_error` / `open_app_log_dir`（主窗口来源校验含启动失败页、脱敏限流）；`DiagnosticsLog::push_in_flow` 无条件镜像不含对话原话的系统事件；诊断包 `format_version` 升 `2` 并附 256 KiB 脱敏 `app_log_tail`（契约变更）；`llm_request` 按会话/日期/目录/`clear_epoch` 对首条静态 `system` 与 `tools` 做哈希去重，动态系统消息原位保留（同步 `safety.md`、`api-contracts.md`、`fusion-technical-spec.md` r115）。
- **验证**：新增 `app_log`（含轮转改名失败保历史与 2 倍原地截断）、`redact`、崩溃钩子顺序、`format_app_log_event`、`llm_request` 去重、`client_log`、`errorReport.test.mjs` 与 `checkRustNoEprintln` 单测并扩展诊断包与 Tauri 门禁断言；经 2 轮异构复核清零（0 Blocker / 0 Important）与 `node scripts/verify.mjs --finish`（142 项脚本单测、全工作区 clippy 与 2260 项 Rust 单测、767 项前端单测、26 项浏览器测试、前端构建、41 项回环 E2E 与本机 `MOSS.app` 快更验签）全绿；涉及 Windows/Android 分支、`windows-schema.json` 与 Windows 实机轮转/打包页待 CI 与实机复测，状态 `partial`。
- **关联**：`crates/laser-runtime/src/{redact,app_log,process_trace}.rs`、`crates/laser-host/src/lib.rs`、`crates/moss-voice-server/src/{state,conversation,session.rs,session/{lifecycle,notify,turn}.rs}`、`crates/moss-voice-host/src/builtin/status.rs`、`apps/desktop/src-tauri/src/{client_log,lib}.rs`、`frontend/src/{errorReport.js,main.jsx,components/{VoiceErrorBoundary,ProcessTraceSection}.jsx}`、`scripts/check-repo-hygiene.mjs`。

### 限制思考中续说合并上限、实现 Edge 流式合成并补齐热替换模型日志（n230，2026-12-14）

- **现象**：Windows 实机 44 轮日志暴露 3 处体验与可观测性短板：思考中「用户接着说」无合并上限，连续背景/长话滚雪球到 29.3 秒把本地识别拖慢并致小智超时无回应；微软 Edge TTS 非流式整句缓冲且关闭握手慢，首句延迟 2.5～4.1 秒；`service_hot_swap` 日志未记录切换前后的具体模型名。
- **根因与修复**：`moss-voice-server` 在 `session/input.rs` 为续说合并加 `MAX_FOLLOW_UP_MERGES = 3` 与 `MAX_FOLLOW_UP_AUDIO_MS = 15_000` 上限（封顶后不丢弃当前思考回答、经 `stop_watch` 保留喊「停」急停通道、开播恢复插话，并写 `follow_probe` 封顶记录）；`EdgeTts` 新增 `StreamingEdgeDecoder` 实现 `synthesize_stream`（`nanomp3::frames` 帧前瞻增量解码 MP3/PCM，原始 PCM 已有输出时丢弃末尾 1 字节奇尾，`select!` 响应取消并先吐尾帧再异步短关 WS；行为变化：Edge 句中推流后断连按流式口径播完已收音频并继续下一句，不再整句回退本地重播）；`Conversation::new` 预填初始标签，`try_hot_swap_locked` 输出 `旧 → 新`、`旧 → 关闭`、同模型「参数/地址/密钥更新」与 `changes` 字段（同步 `native-voice-spec.md` n230；第 44 轮中间分句口语退出按防误退原则不扩快路径）。
- **验证**：新增 `n230_follow_up_caps_*`、`n230_follow_up_cap_restores_barge_in_when_speaking_and_resets_next_turn`、`n230_edge_synthesize_stream_*`、`n230_streaming_decoder_handles_*`，扩展 `n229_p1_hot_swap_*`（含 Jev 开→关）与 `follow_probe` 轨迹断言；经 2 轮异构交叉复核清零与 `node scripts/verify.mjs --finish`（141 项脚本单测、全工作区 clippy 与 Rust 单测、本机正式版快更验签，补完最后一条单测后复跑 `--affected` 全部通过；Windows 小智真机 Edge 首帧延迟与续说封顶待实测，状态 `unverified`）。
- **关联**：`crates/moss-voice-server/src/{conversation.rs,session.rs,session/{input,listen,lifecycle,trace}.rs}`、`crates/moss-voice-providers/src/edge.rs`、`crates/moss-voice-host/src/builtin/{conversation,lifecycle}.rs`、`docs/integration/revisions/native-voice-spec.md`。

### 支持内置语音 TTS 与云端链路不断连热替换，及视觉默认自动继承与 32×32 探针缓存（n229 P1，2026-12-14）

- **现象**：切换语音合成（如 Qwen3-TTS 与 Edge 互切）或云端大模型 / 识别 / Jev 时均会触发整服重启、小智断连并冷重载 1 GB 本地模型，且前端切换期间缺少进行中反馈；新配置开启视觉理解时无法自动继承多模态对话大模型，且纯文本对话模型接收图片或勾选留图入历史会反复 400 失败。
- **根因与修复**：`moss-voice-server` 引入 `TtsBundle` / `PipelineBundle` 每轮开场快照与 `Weak` 回收柄，`PlaybackPump` 按快照调起播缓冲；宿主 `apply_settings_change` 优先热替换 TTS 及云端 LLM/ASR/Jev（构建失败保留旧态），重型 GPU 互换、受管克隆、本地 ASR/VAD/KWS、Colab 与在途换不同 `Helper` TTS 走 P0 护栏重启；视觉总开关维持默认关闭、默认来源改为 `VisionSource::Auto`（Colab → 本地 → 云端 → 非纯文本对话模型单入口解析，禁跨源回退），`OpenAiVision` 识别 400/422 拒图并按 `(kind, url, model)` 缓存探针状态，`TextOnly` 时阻断 `ready()` 并强制关闭 `keep_in_history()`；前端补 `#voice-builtin-mix-busy` 与 `VoiceVisionCard` 自动来源及纯文本禁留图提示（同步 `safety.md`、`frontend-behavior.md`、`native-voice-spec.md`）。
- **验证**：新增 `n229_hot_swap_tts_*`、`n229_hot_swap_pipeline_*`、`n229_p1_hot_swap_tts_llm_jev_and_classify_boundaries`、`unsupported_image_400_is_classified_without_model_name_list`、`n229_p1_keep_in_history_*`、`n229_p1_vision_auto_priority_no_silent_failover_and_probe_cache` 单测，更新 `voiceState.test.mjs` 与 `voice-center.browser.mjs`；通过 3 轮异构交叉复核（0 Blocker / 0 Important）与 `node scripts/verify.mjs --finish`（141 项脚本单测、全工作区 clippy 与 2244 项 Rust 单测、764 项前端单测、26 项浏览器测试、前端构建与本机快更；Windows 分支待 CI，真机待实测，状态 `partial` / `unverified`）。
- **关联**：`crates/moss-voice/src/settings.rs`、`crates/moss-voice-providers/src/vision.rs`、`crates/moss-voice-server/src/{lib,conversation,vision,audio/pump,session.rs,session/{turn,listen,input,trace}.rs}`、`crates/moss-voice-host/src/builtin{,.rs,/{lifecycle,conversation,models,laya_jev,vision}.rs}`、`frontend/src/{voiceState/localModels.js,components/{VoiceVisionCard,voice-builtin/BuiltinModelGroups}.jsx}`。

### 加固内置语音重启护栏、免重启宽限期、兜底 TTS 选型与退出命令词快路径（n229 P0，2026-12-14）

- **现象**：Windows 小智真机联调暴露 4 项问题：说话中途切模型立即掐断当前播报且重启偶发端口释放竞态、主 TTS 构造失败导致整服停摆；无 token 免重启宽限会话收到在线 MCP `self.get_system_info` 后改写 `info_at` 导致重启后误报宽限期失效；主用云端 TTS 失败时兜底优先拉起 3.8 GB 克隆模型压垮可用内存并刷 18 条重复 CUDA warmup 日志；命令词模型命中「退出」但带前置短语（如“没有，没有，退一下吧。”）因 4 字限制未走快路径多等约 8 秒。
- **根因与修复**：`VoiceServer` 新增 `has_active_turn()`（含 `user_speaking` 开口说话、思考与播报，过滤安静底噪）与重启路径 `bind_retry_attempts`（5×200ms 短重试）；`restart_if_running` 停服前无锁等待活跃轮次结束（≤15s），主 TTS（云端或 `helper` 存活时的本地合成）构造失败改降级顶上，启动失败清空 `tts_warning`；新增 `SNAPSHOT_INFO_LIVE` 使无 token 会话刷新设备信息不改 `info_at`；兜底 TTS 统一按 `Helper → SpeechCpp → AudioCpp` 排序并两趟按 `available_memory_bytes()` 优先轻模型，`audio_cpp`/`speech_cpp` 共用 `StderrLineDeduper` 折叠重复 stderr；命令词命中「退出」时按标点取末分句走快路径并拦截多分句疑问与否定前分句（同步 `safety.md` §4.1、`native-voice-spec.md` n229）。
- **验证**：新增 `info_live` 保 `info_at`、`has_active_turn` 抗底噪、重启端口短重试、云端主 TTS 降级与启动失败清 `tts_warning`、死 helper 中止启动、兜底轻量化排序与内存门禁、`StderrLineDeduper`、`kws_exit_trailing_clause_fast_path_and_false_positive_guards` 等单测；通过 `node scripts/verify.mjs --finish`（141 项脚本单测、全工作区 clippy 与 2238 项 Rust 单测、764 项前端单测、26 项浏览器测试、41 项回环 E2E 与本机快更；Windows 分支待 CI，真机待复测，状态 `partial` / `unverified`）。
- **关联**：`crates/laser-runtime/src/db/{mod,voice}.rs`、`crates/moss-voice-server/src/{lib,state,conversation,session/{device,listen,connect}}.rs`、`crates/moss-voice-providers/src/{local,audio_cpp,speech_cpp}.rs`、`crates/moss-voice-host/src/builtin/{lifecycle,conversation}.rs`、`docs/developer/safety.md`、`docs/integration/revisions/native-voice-spec.md`。

### 完成 AI 中心二期（r109）：新增待实机验收清单与只读 AI 任务记录，并清理实施 TODO 重复占位行（2026-12-14）

- **现象**：AI 中心缺少待实机验收清单、脱敏提示语复制及按 AI 来源汇看的任务与审批记录；实施 TODO 残留两行重复旧 `[ ]`；`approvalHistoryStatus` 会将 `status:"failed" + phase:"unknown"` 的中断审批标成“失败”。
- **根因与修复**：后端零改动，新增 `aiCenterState.js` 与两张只读卡片：`HardwareAcceptanceCard` 挂入「AI 测试与验收」，以 `moss_ai_hardware_acceptance_v1` 记录 6 项真机待验备忘并提供脱敏引导提示语（复用 `stripSecretsAndPaths` 并补全密钥、MAC、串口、路径与非回环 IPv4/IPv6）；`AiTaskRecordsCard` 挂入默认收起的新分组「AI 任务记录」，展开/可见时只读拉取 `/api/workflow {action:"recent"}`（`isAiOrigin`）与桌面端 `/v1/approvals?status=all`（非桌面端跳过审批接口），与后端 `is_workflow_result_unknown` 对齐识别 `status:"failed" + send_result.phase:"result_unknown"` 为“状态未知”，并修正 `diagnostics.js::approvalHistoryStatus` 优先判 `phase:"unknown" / error_code:"result_unknown"` 为“结果未知”；同步文档并清掉 TODO 重复旧行。
- **验证**：新增 `tests/aiCenterRecords.test.mjs` 单测与 SSR 校验，更新 `voiceState.test.mjs` 与 `voice-center.browser.mjs`（含脱敏边界、`result_unknown`、列表零按钮及非桌面端零 `/v1/approvals` 请求）；通过 `node scripts/verify.mjs --finish`（141 项脚本单测、前端 ESLint、764 项前端单测、26 项 Playwright 浏览器测试、前端构建与本机快更，未改 Rust 未跑 Rust 单测）。未实机验收。
- **关联**：`frontend/src/aiCenterState.js`、`frontend/src/components/ai/{HardwareAcceptanceCard,AiTaskRecordsCard}.jsx`、`frontend/src/pages/AiCenterPage.jsx`、`frontend/src/voiceState/diagnostics.js`、`frontend/src/styles/16-voice-tts-bench.css`、`frontend/tests/{aiCenterRecords.test,voiceState.test,voice-center.browser}.mjs`、`docs/developer/frontend-behavior.md`、`docs/integration/moss-fusion-implementation-todo.md`。

### 修复创作画板异构交叉复核发现的 4 项细节：窄屏开抽屉不压底栏、任务状态未知自动弹告警抽屉、抽屉与原生侧栏互斥（2026-12-14）

- **现象**：在 `901–1120px` 宽下展开右侧悬浮抽屉会压住底部悬浮药丸右半截；任务轮询失联进入未知态时右上「刀路与发送」亮绿点且抽屉收起会藏住告警；`.ob-board-stage` 的 `contain: layout paint` 令悬浮抽屉压住 Excalidraw 自带搜索/素材库侧边栏与帮助弹窗；React 18 `onKeyDown` 合成事件未读 `nativeEvent.isComposing`；4 处浏览器测试断言带 `if (box)` 条件跳过。
- **根因与修复**：`<= 1120px` 下悬浮抽屉展开时隐藏底部重复药丸（抽屉脚栏保留重算与发送）；`DrawPage` 新增 `drawJobUnknown`（状态未知时页签圆点改 `is-warn` 并自动滑出「刀路与发送」）；为浮动抽屉与 Excalidraw `openSidebar` / `openDialog` 增加双向互斥收起；`Escape` 监听改读 `event.nativeEvent?.isComposing`；不改接口、默认值与安全门禁。
- **验证**：将 `shell-chrome`、`workbench-layout` 4 处守卫断言改为严格非空校验，补充 `1040×760` 底栏隐藏、`Escape` 收起抽屉还原焦点与 `inert`、`usability-layout` 实点主菜单「保存场景」导出及抽屉与原生搜索栏双向互斥；通过 `node scripts/verify.mjs --finish`（141 项脚本单测、前端 ESLint、760 项前端单测、26 项 Playwright 浏览器测试、前端生产构建与本机桌面程序快更，未改 Rust 与发送路由未重跑 Rust 单测及 E2E）。未实机连接硬件。
- **关联**：`frontend/src/pages/DrawPage.jsx`、`frontend/src/styles/15-workbench-draw-lab.css`、`frontend/tests/{shell-chrome,usability-layout,workbench-layout}.browser.mjs`。

### 重构创作画板为全屏纯画布与右侧按需双抽屉，保留全部原生图形交互与加工功能（2026-12-14）

- **现象**：创作画板此前上下堆叠 7 层栏位与画布下方两张常驻自由拖拽大卡，首屏画布被压扁且选中图形会触发画布高度跳动；顶部自建按钮与 Excalidraw 原生左上菜单功能重叠，工艺图层与刀路发送区表单重复且嵌套滚动。
- **根因与修复**：按用户确认的 v4 模板（融合技术书 r114）撤掉画板页 48 列自由拖拽网格与常驻底卡，Excalidraw 铺满除顶栏外的全部视口并保留 100% 原生缩放、拖拽平移图形与任意倍率绘图；由 Excalidraw 原生 `<MainMenu>` 接管导入 SVG/DXF、导入/保存场景、导出 PNG 与清空/撤销清空（屏蔽冲突的原生打开/保存/导出/重置项），左上紧邻 `☰` 仅留「AI 生图」与临时浮出的撤销清空/移除底图；底部安全区单枚悬浮药丸 `#draw-board-action-bar` 在选中图形时原地变形为 `#draw-ai-bar`（集成就地归层下拉、快捷预览与取消选中，零画布跳动）；右侧新增按需滑出、宽屏（`>= 1121px`）可图钉固定并排的双抽屉 `#draw-drawer`（默认收起零占位，右上 `renderTopRightUI` 与底栏触发，精简顶栏自动下移避让），「工艺与图层」压缩材料/厚度/刷新为首行并将空图层默认折成单行虚线槽，「刀路与发送」置顶深色刀路预览（右上收进 G-code 下载）+ 统一状态槽 + 3 块默认折叠进阶区（现场移头、两点对位、刻完反馈）+ 吸底发送脚栏；不新增 `backdrop-filter`，全部后端接口、参数默认值与发送/急停安全门禁不变。
- **验证**：同步并加固 6 项画板相关浏览器与 E2E 测试（含原生图形拖拽平移、`#draw-ai-bar-layer` / `#draw-ai-bar-clear-sel`、空图层展开、`<MainMenu>` 5 项、700px 窄屏与 901–1120px 精简顶栏+图钉不坍塌回归）；通过 `node scripts/verify.mjs --finish`（141 项脚本单测、前端 ESLint、760 项前端单测、26 项 Playwright 浏览器交互测试、前端生产构建、41 项回环 E2E 与本机桌面程序快更，未改 Rust 源码未跑 Rust 单测）。未连接真实激光机实测出光。
- **关联**：`frontend/src/pages/DrawPage.jsx`、`frontend/src/components/draw/{DrawSelectionAiBar,DrawMaterialCard,DrawLayersPanel,DrawSendCard}.jsx`、`frontend/src/styles/{06-shell,07-pages,15-workbench-draw-lab}.css`、`frontend/tests/{draw-layers,layered-s4,shell-chrome,usability-layout,workbench-layout}.browser.mjs`、`frontend/tests/e2e/workbench.ui.test.mjs`、`docs/developer/frontend-behavior.md`、`docs/integration/revisions/fusion-technical-spec.md`。

### 修复「对话记录与排障」及全站 7 页 28 处界面控件上下错位与高度不齐（2026-12-14）

- **现象**：「对话记录与排障」的“保留时长”文字飘在下拉顶边、胶囊与按钮高度参差、长回复换行跑偏；全站标准 `.btn` / `input` / `select` 盒高各不相同（39px / 40.5px / 37.8px），`select` 带 `padding !important` 挤压紧凑下拉框，另有摄像头横幅变纵排、Portal 弹窗主按钮塌陷、数字孪生时间轴与语音中心多处表单高低不齐。
- **根因与修复**：公共底座统一标准 `.btn` / 单行 `input`（含无 `type` 输入）/ `select` 为 38px 并去掉 `select` 的 `padding !important`，新增低权重 `.btn-icon`（显式挂 7 处纯图标按钮）、`.btn-sm`、`.btn-secondary`、`.ob-pill--sm` 与全局 `.checkbox-row`；「对话记录与排障」改用 `.voice-inline-field`、`.voice-debug-text` 与 `.voice-tag`，并收口语音中心（Colab 联动按钮并入 `SaveBar`、第三方 MCP 凭据改 3 列网格、服务事件 / 声纹克隆 / 音色弹窗 / 记忆列表）、顶栏胶囊字号、摄像头横幅横排、材料实验室与校准向导、数字孪生时间轴、AI 中心、创作画板、偏好设置弹窗与底部日志抽屉的同类错位；不改业务接口与默认值。
- **验证**：新增 `uiModalAndScrollFixes.test.mjs` 对齐与 `:only-child` 回归守卫；`node scripts/verify.mjs --finish` 全部通过（含前端 ESLint、760 项前端单测、Playwright 浏览器交互测试、前端构建与本机快更）。未连接真实硬件。
- **关联**：`frontend/src/styles/{02-controls,04-draw-workspace,05-console,06-shell,07-pages,08-dialogs-approval,09-voice-center,10-component-inline,11-twin,13-voice-devices,14-app-update-camera,15-workbench-draw-lab,16-voice-tts-bench}.css`、`frontend/src/components/voice-builtin/{LiveDebugTraces,BuiltinDevicesPanel,BuiltinEvents,BuiltinModelGroups,ColabBridgeSection}.jsx`、`frontend/src/components/VoiceMcpCard.jsx`、`frontend/src/pages/TwinPage.jsx`、`frontend/tests/uiModalAndScrollFixes.test.mjs`。

### 语音中心「记录与诊断」去掉“AI 联调与测试已移到 AI 中心”的提示条（2026-12-14）

- **现象**：AI 联调与测试搬到左侧「AI 中心」后，语音中心原位置一直留着一行搬迁提示和跳转按钮，多余占位。
- **根因与修复**：按用户决定删除 `#voice-ai-bench-moved` 提示条、按钮及其样式，并去掉只为它加的 `VoicePage` 的 `onNavigate` 参数；入口只在左侧导航「AI 中心」（内置语音技术书 n228）。
- **验证**：单元测试改为断言提示条不存在，浏览器测试改经左侧导航进入 AI 中心；`node scripts/verify.mjs --finish` 全部通过（759 项前端单测、浏览器测试、前端构建与本机快更）。
- **关联**：`frontend/src/pages/VoicePage.jsx`、`frontend/src/main.jsx`、`frontend/src/styles/16-voice-tts-bench.css`、`frontend/tests/{voice-center.browser,voicePrivacyAcl.test,voiceState.test,laserBenchPrompt.test}.mjs`、`docs/developer/frontend-behavior.md`。

### 修复创作画板 AI 生图审查发现的 8 处问题：剪影切割大图不再扣费后必报错，未分层画布放 AI 结果自动分层（2026-12-14）

- **现象**：剪影切割 / 印章出 2048×2048 图时超过描矢量像素上限，已扣费仍 502；未分层画布放中心线矢量会被当位图甚至描成双线，位图与矢量混放整幅退回光栅；表面材料加切割外框后外框不加工；细扁图形外框外扩缩水、挂孔切穿挂耳；生图与重调阈值没按画板行距算像素；多个前端测试在 Windows 上取错路径；模型回复前言提到 `<svg>` 时截坏；改了密钥没保存就测试会测旧配置。
- **根因与修复**：描摹前超像素上限按比例缩小（全局上限不变）；新放 AI 元素与当前刻法不匹配或会混放时自动分层并提示；表面材料禁用切割外框并说明；`cut_frame` 回毫米统一按工作栅格比例；生图与 `reprocess` 带 `raster_px_per_mm` 并显示重调后的提示与尺寸；测试统一 `fileURLToPath`；`extract_svg` 优先代码块并按嵌套配对；设置面板有未保存改动时禁用测试。
- **验证**：每项先写修前失败的测试；收尾验证发现 DrawPage 在声明前使用 `aiGenerateOpen` 导致画板白屏（8 项浏览器测试失败），已把声明前移后全部通过；`node scripts/verify.mjs --finish` 全部通过（2232 项 Rust 测试、759 项前端单测、浏览器测试、回环 E2E 与本机快更）。未用真实 OpenRouter 出图验证。
- **关联**：`crates/laser-api/src/draw_ai_cloud.rs`、`crates/laser-core/src/{craft_post,trace}.rs`、`frontend/src/{drawAiGenerate,drawAiEdit}.js`、`frontend/src/components/draw/{AiGenerateModal,DrawAiSettingsPanel}.jsx`、`frontend/src/components/draw/useDrawSelectionAiEdit.js`、`frontend/src/pages/DrawPage.jsx`、`frontend/tests/*.test.mjs`。

### 修复代码审查发现的 14 处问题：按 A 机器参数生成的预览不能再发到 B 机器，发送前读机器身份不再可能误打急停（2026-12-14）

- **现象**：预览按 A 机器实测参数生成后可直接发到 B 机器（含同址换机）；发送前读 `$I` 在预检守卫解除后，控制器不应答会被当中途故障；机器只存部分用途参数后同材料其他用途 400；同址换上出厂默认名机器漏判并覆写机器名；读卡可把 A 机器烧的卡存到 B；未连机仍用旧机器参数；读卡照片顶替语音“最近上传”；`/ai` 刷新 404；Jev 查看 / 删除密钥与状态不一致；IPv6 键不匹配；读卡大图无像素上限等。
- **根因与修复**：用了机器专属数据的预览记 `machine_binding`，发送入口与预检读完身份后各核对一次，不一致 409 `preview_machine_mismatch`；读身份移进预检可取消，信道不干净就干净失败；雕刻按用途找最近厚度（切割仍精确）；占位名与有效名互判换机；测试卡绑机器、跨机保存 409 需确认；机器参数只在目标已连接时叠加；读卡上传 `purpose=card`；`/ai` 进 SPA 白名单；Jev 状态带 `key_owner` 并查本地模型是否已下载；IPv6 键保留方括号；读卡解码限 12000 px / 64 MP；USB 配网收集全部占用串口。前端预览只在用了机器参数时随换机过期。
- **验证**：每项先写修前失败的测试，另加同址换机绕过入口核对的回归测试（去掉预检再核对后该测试失败、刀路确实发出）与本地 Jev 文件清单一致性测试；`node scripts/verify.mjs --finish` 全部通过（2229 项 Rust 测试、753 项前端单测、浏览器测试、回环 E2E 与本机快更）。`connection.rs`、`files.rs`、`materials.rs`、`moss-usb-provision` 有 Windows 分支待 CI（partial）。未实机验证。
- **关联**：`crates/laser-api/src/{send,safe_action,machine_registry,materials,workflow,files,connection}.rs`、`crates/laser-api/src/material_lab/{dispatch,preview,card_read}.rs`、`crates/laser-core/src/{material,card_reader}.rs`、`crates/laser-device/src/connection.rs`、`crates/laser-runtime/src/jev_feedback.rs`、`frontend/src/{drawConnection,workbenchParams,cardRead}.js`、`docs/developer/{safety,api-contracts,frontend-behavior}.md`。

### 修复创作画板 AI 生图与选中浮条收尾审查发现的问题：撤销撤错、其他图形被挤出雕刻、细线被裁掉等（2026-12-13）

- **现象**：AI 放剪影后按 Ctrl/⌘+Z 撤掉的是上一张线稿；没分层的画布加切割外框或放剪影后，其余图形变成“未归层、不雕刻”；在图层面板改过后点「撤回本次修改」会冲掉改动；4096 像素大图的 1 像素细边框被当白边裁掉、纯黑白图缩小后细线消失；贴边线条补断线会把边上白边填黑；模型回弯引号的 SVG 让请求崩掉；大尺寸挂孔离内容不足 1 mm；“去掉外框”“不要加粗”反被当成加外框 / 加粗；未配置时仍先问要不要外发图片。
- **根因与修复**：SVG 只建元素、经撤销入口一次写回；切到分层时把已有图形放进默认层，图片 / 矢量结果不强行分层；撤回快照同时比较图层；裁白边检测改“区域最暗”缩小、纯黑白输入改用 191 分界、补断线补 `半径 + 1` 白边后裁回；`viewBox` 按字符取引号且只取第一段 `<svg>`；挂孔从格子上边缘量起并补竖颈；一句话本地规则只认 12 字内短命令、排除否定与复合句；AI 改图先查配置再确认；请求回来按 id 重取元素；另加 `local-op` 每服务最多 4 个并发（409 `draw_ai_busy`）、`target_long_side_mm` ≤ 10000、密钥只收可见 ASCII、中心线拒绝实心大块、外框导出长边 ≤ 4000 px、阈值重调防迟到回复、改图模型输入框。
- **验证**：为审查确认的问题补测试（与修复同时写，未在修复前单独跑过）：`big_image_trim_and_pure_binary_threshold_keep_hairlines`、`close_gaps_near_the_edge_does_not_fill_the_margin`、`hang_hole_keeps_its_clearance_even_on_huge_signs`、`local_op_refuses_when_too_many_are_in_flight`、弯引号与多段 SVG 单测、前端否定句 / 分层 / 快照副本单测，浏览器测试新增原生撤销只撤剪影、切分层后其他图形仍雕刻；`node scripts/verify.mjs --finish` 全部通过。未用真实模型联调、未实机出光。
- **关联**：`crates/laser-core/src/craft_post.rs`、`crates/laser-api/src/{draw_ai,draw_ai_cloud,lib,service}.rs`、`crates/laser-contracts/src/draw_ai.rs`、`frontend/src/{drawAiEdit,drawAiGenerate}.js`、`frontend/src/components/draw/{useDrawSelectionAiEdit.js,useDrawBoardIO.js,AiGenerateModal.jsx,DrawAiSettingsPanel.jsx}`、`frontend/src/pages/DrawPage.jsx`。

### 新增创作画板选中图片一句话 AI 改图与线稿单线矢量，粗线稿不再刻成双线（2026-12-13）

- **现象**：AI 生图设计（`docs/integration/draw-ai-design.md`）阶段 3。画板里的图片只能用固定按钮微调，想“给它戴顶帽子”只能重新生成；黑白线稿按矢量轮廓刻时，每条粗线会沿两侧边缘刻成双线。
- **根因与修复**：新增 `/api/draw/ai-edit`（选中位图转灰度 PNG 作为 OpenRouter `input_references` 图生图，比例取最接近原图的枚举值，只接受图片雕刻层预设，超限在外发前拦下，失败不回半成品，与生图共用单并发）；选中浮条加一句话输入，“加粗 / 变细 / 去杂点 / 外框”类走本地规则不外发，其余对位图走 AI 改图，第一次外发前弹确认，结果原位替换可撤回。新增 `craft_post::centerline`（Zhang-Suen 细化 + 交叉数判断端点 / 分叉 + 剪毛刺 + 折线简化），生图请求加 `centerline`（只对 `line_art`），弹窗线稿预设可勾“转成单线矢量”，结果落矢量雕刻层沿线条中间刻一遍。契约见 `api-contracts.md` §3.2b、边界见 `safety.md` §4.11。
- **验证**：`craft_post` 中心线单测 4 个（粗横线 / 斜线 / L 形各 1 条、毛刺剪除、T 形 3 段、圆环闭环、空白拦截）；路由测试新增改图（`input_references`、比例、矢量预设 400、超大图 413 不外发、失败可重试）与中心线经 `/api/draw/preview` 出 G-code；前端单测 `tests/drawAiEdit.test.mjs` 10 个、浏览器测试 `tests/draw-ai-bar.browser.mjs` 新增一句话输入段；`node scripts/verify.mjs --finish` 全部通过。未用真实 OpenRouter 密钥联调、未实机出光，状态 unverified。
- **关联**：`crates/laser-core/src/craft_post.rs`、`crates/laser-contracts/src/draw_ai.rs`、`crates/laser-api/src/{draw_ai_cloud,process_trace,routes}.rs`、`frontend/src/{drawAiEdit,drawAiGenerate}.js`、`frontend/src/components/draw/{DrawSelectionAiBar.jsx,useDrawSelectionAiEdit.js,AiGenerateModal.jsx}`、`docs/developer/{api-contracts,frontend-behavior,safety}.md`。

### 新增创作画板「AI 生图」：6 个激光工艺预设按描述生成并落对图层，模型在画板里配置（2026-12-13）

- **现象**：AI 生图设计（`docs/integration/draw-ai-design.md`）阶段 2。此前画板只能手画或导入现成图片，想要一张适合激光的线稿、剪影或印章得去外部生成再反复处理。
- **根因与修复**：新增 `/api/draw/ai-settings`（默认关闭；开关、模型与 OpenRouter 密钥只能在桌面主窗口改，密钥只存 `app_secrets` 的 `draw_ai_api_key`）、`/api/draw/ai-test`（查密钥、读图片模型列表，不计费）与 `/api/draw/ai-generate`（只接 OpenRouter Images / chat；不跟随重定向、90 秒超时、同时只处理一个、错误不回显上游正文；按预设清理，剪影 / 印章描成闭合轮廓 SVG）。画板顶栏「AI 生图」弹窗：6 张预设卡、生成 / 再来一张并排比较、黑白阈值滑块本地重调、放到画布并按工艺放进图片雕刻 / 矢量雕刻 / 切割层，可撤回。新契约与默认值见 `api-contracts.md` §3.2b、`safety.md` §4.11。
- **验证**：路由测试 9 个（本机回环 HTTP 桩：请求体与 Bearer、剪影描边与掉块提示、`simple_svg`、401 / 402 / 500 / 302 不跟随 / 只给 URL / 超大图、超时 504、并发 409 且其他路由即时响应、局域网与 MCP 桥门禁、持久化重启且密钥不进 `settings.json`）与 5 个预设产物经 `/api/draw/preview` 出 G-code；前端单测 `tests/drawAiGenerate.test.mjs` 6 个、浏览器测试 `tests/draw-ai-generate.browser.mjs`；`node scripts/verify.mjs --finish` 全部通过。未用真实 OpenRouter 密钥联调（会产生费用，需用户同意），状态 unverified。
- **关联**：`crates/laser-api/src/{draw_ai_cloud,access,process_trace,routes}.rs`、`crates/laser-api/src/routes/workflow.rs`、`frontend/src/drawAiGenerate.js`、`frontend/src/components/draw/{AiGenerateModal,DrawAiSettingsPanel}.jsx`、`frontend/src/pages/DrawPage.jsx`、`docs/developer/{api-contracts,frontend-behavior,safety}.md`。

### 新增创作画板选中浮条：一键加粗线条、去杂点、加切割外框并可撤回（2026-12-13）

- **现象**：AI 生图设计（`docs/integration/draw-ai-design.md`）阶段 1。此前画板里的图片想加粗线条、去掉杂点或加一圈切割外框，只能回到外部软件重做；交给图像模型重画又慢又花钱，还会让主体走形。
- **根因与修复**：新增 `laser_core::craft_post`（限尺寸解码、裁白边、重采样、二值化去杂点、形态学加粗 / 变细 / 补断线、外扩切割框与挂孔、掉块统计）与 `POST /api/draw/local-op`（不联网、不需要开启 AI，局域网可调，过程记录只记字节数）；画板单选图形时画布下方出现浮条：矢量直接改线宽，位图与外框走后端，外框以闭合红线落画布并自动放进切割层（原来没分层时原图同时放进对应雕刻层）。改动进 Excalidraw 原生撤销（`captureUpdate: IMMEDIATELY`，Cmd / Ctrl+Z 可找回），浮条另有「撤回本次修改」（连图层一起还原，之后又改了画布即作废）。新契约 `laser_contracts::draw_ai`；不改现有路由与默认值。
- **验证**：`craft_post` 单测 32 个、`draw_ai` 契约单测 14 个、路由单测 5 个（含局域网放行、8 类非法输入、过程记录不含图片）、前端单测 `tests/drawAiEdit.test.mjs` 8 个、浏览器测试 `tests/draw-ai-bar.browser.mjs`（含原生撤销实测）；`node scripts/verify.mjs --finish` 全部通过。未实机出光验证切割外框。
- **关联**：`crates/laser-core/src/craft_post.rs`、`crates/laser-contracts/src/draw_ai.rs`、`crates/laser-api/src/{draw_ai,process_trace,routes}.rs`、`frontend/src/drawAiEdit.js`、`frontend/src/components/draw/{DrawSelectionAiBar.jsx,useDrawSelectionAiEdit.js}`、`frontend/src/pages/DrawPage.jsx`、`docs/developer/{api-contracts,frontend-behavior}.md`。

### 修复语音中心卡片、过程记录、审批红标、远程模型列表与雕刻路线等 5 类显示滞后（2026-12-13）

- **现象**：视觉理解 / 长期记忆卡片常驻后不随状态刷新；在偏好设置清空过程记录后底下仍显示「听录音」并报 404；家居审批与顶栏红标、严格模式提示、唤醒词卡片滞后数秒，声纹下拉只显示裸设备编号；换 API 密钥后模型列表仍是旧账号；雕刻路线与文字起点多窗口不联动，画板重启丢自定义功率速度，清工时校准后旧说明不刷新。
- **根因与修复**：卡片重新显示与关键状态签名变化时静默刷新（未保存输入不被冲掉）；过程记录变更派发 `moss:process-trace-changed`；审批与严格模式操作后立即广播；声纹会话附带设备备注名；提交密钥或删除供应商时清对应模型缓存；`/api/system/info` 增 `laser_engrave_route` / `laser_text_origin`，只读端起点标“只读 · 仅本次”且不被冲回；画板持久化补存自定义参数与 `selectedOnly`；孪生手填行程合并提交；清除工时校准后广播刷新。
- **验证**：每项先写修前失败的测试（`frontend/tests/syncLagFixes.test.mjs` 与 Rust 声纹名、系统信息字段测试）；`node scripts/verify.mjs --finish` 全部通过（2180 项 Rust 测试、724 项前端单测、浏览器测试、回环 E2E 与本机快更）。未实机验证。
- **关联**：`frontend/src/components/{VoiceVisionCard,VoiceContextCard,ProcessTraceSection,VoiceHomeApprovalCard,VoiceWakeWordCard,VoicePluginsCard}.jsx`、`frontend/src/components/voice-builtin/{LiveDebugTraces.jsx,remoteModelsCache.js}`、`frontend/src/{useTextOrigin,useEngraveRoute,processTrace}.js`、`crates/laser-api/src/{draw_state,routes/system}.rs`、`crates/moss-voice-host/src/builtin/speaker.rs`。

### 修复 Jev 加工反馈界面显示就绪而后端用不上、家居保存白名单后残留无法批准的待批单（2026-12-13）

- **现象**：语音中心切到 DeepSeek 对话或只配了自定义中转时仍显示“加工反馈已就绪”，实际 `/api/feedback` 拿不到密钥静默退回本地规则，多处写死“固定 1.13”；家居保存所选设备或关闭语音控制后，顶栏与审批中心一直挂着一条批准按钮置灰的待批单，家居卡开关状态显示反了。
- **根因与修复**：新增 `laser_runtime::jev_feedback::resolve_jev_feedback_config`，`/api/feedback`、`/api/jev/status`、`/api/jev/test` 与语音中心状态共用同一规则（本地 Jev 优先，云端只连官方 OpenRouter，按同口径复用 OpenRouter 密钥，自定义中转明确提示不支持），显示实际模型名，调试输出遮密钥；家居保存白名单、关闭或重新授权控制时在同一事务里把 SQLite 未结的 home_control 待批单置为过期，前端按返回值同步开关。
- **验证**：新增 `c2_1_feedback_status_and_test_reuse_non_active_openrouter_llm_key…`、`c2_1_jev_feedback_status_matches_laser_api_across_relay_edit_and_deepseek_switch`、`consent_disable_expires_open_home_control_approvals_in_sqlite…`、`home_save_and_control_disable_expire_sqlite_home_control_approvals` 与前端单测，修前均失败；`node scripts/verify.mjs --finish` 全部通过（2165 项 Rust 测试、711 项前端单测、浏览器测试、回环 E2E 与本机快更）。未用真实 OpenRouter 账号与 Home Assistant 实测。
- **关联**：`crates/laser-runtime/src/{jev_feedback,db/secrets}.rs`、`crates/laser-api/src/{feedback,settings}.rs`、`crates/laser-api/src/routes/system.rs`、`crates/moss-voice-host/src/builtin/{laya_jev,status,home}.rs`、`crates/moss-home/src/lib.rs`、`frontend/src/{voiceState/jev,homeSettingsRules}.js`、`docs/developer/{safety,api-contracts}.md`。

### 修复空跑时确认框不提示、点射回执谎报出光，数字孪生跨通道串台并轮询未连串口等 7 处显示一套用另一套（2026-12-13）

- **现象**：空跑时 5 类开刻确认框没有提示、点射 / 走边框回执仍说出光、限速显示是实际下发的 2 倍；数字孪生选中未连通道时画另一台机器的坐标并每 2 秒打开未连串口；画板气泵刷新后永久变灰；反馈重生成偷换雕刻路线、漏通信警告；表面通用材料跨页报 400 或被 3mm 档遮蔽；最近任务回填强开自定义；同 G-code 换标尺命中旧 3D 包；手机握手换机不清旧档案。
- **根因与修复**：确认框统一空跑提示，点射 / 走边框空跑回 `laser_on:false, dry_run:true`，顶栏显示实际最快速度；孪生通道不匹配时停轮询不画实时数据；气泵只在通道匹配且有实时数据时直用，否则回退缓存，`/api/system/info` 透出已验证目标能力；反馈沿用原任务路线与起点并补通信警告；surface 规整与原位编辑；回填只在手动 / 反馈调参时开自定义；孪生缓存键加标尺；后端握手确认双方身份不同才清该地址档案。
- **验证**：每项先写修前失败的测试（`dry_run_pointer_fire_and_framing_report_laser_off_and_dry_run_receipt`、`connection_check_clears_machine_profile_on_verified_machine_swap…`、`twin_bundle_cache_distinguishes_power_scale…`、`feedback_accept_inherits_original_route_and_origin…` 及 C1-1～C1-7 前端单测）；`node scripts/verify.mjs --finish` 全部通过（2157 项 Rust 测试、709 项前端单测、浏览器测试、回环 E2E 与本机快更）。`connection.rs` Windows 分支待 CI（partial）。未实机验证。
- **关联**：`crates/laser-api/src/{safe_action,feedback,link_capacity,twin_bundle_cache,machine_profiles,machine_registry,connection}.rs`、`frontend/src/{laserBenchPrompt,twinState,deviceConnection,drawLayers,workbenchParams}.js`、`frontend/src/pages/{TwinPage,DrawPage,HomePage}.jsx`、`docs/developer/{safety,api-contracts,frontend-behavior}.md`。

### 修复换 IP 后工时校准状态显示为空、空跑耗时污染校准、只经发送连上的机器不进名册与「套用最近」读错线距（2026-12-13）

- **现象**：同一台机器换 IP 后向导显示“暂无工时校准”，预览却已按校准系数估时；空跑限速拉长的耗时被记成校准样本；只经发送或走边框握手的机器不出现在机器名册；材料实验室「套用最近」总把线距填 0.1、阈值 -1 并残留上一个条目标题。
- **根因与修复**：`GET /api/time-calibration` 先按机器名册把校准投影到名下全部同通道地址再补旧表，清除时一并清名册与旧表同通道地址；空跑任务不记工时样本；发送与短作业完整握手后，地址未登记时补读只读 `$I` 登记名册（已登记不重复读，失败不阻断）；「套用最近」优先从 `artifacts` 顶层（及 `raster`）读线距与阈值，并清空条目标题。
- **验证**：新增 `time_calibration_status_projects_registered_machine_addresses_and_reset_clears_all_same_kind`、`completed_dry_run_job_never_records_time_calibration_sample`、`send_and_short_job_handshakes_register_machine_without_blocking_on_identity_failure`、`material_lab_recent_reads_top_level_and_nested_pixel_size_and_threshold` 与前端单测，修前均失败；`node scripts/verify.mjs --finish` 全部通过（2152 项 Rust 测试、701 项前端单测、浏览器测试、回环 E2E 与本机快更）。未实机验证。
- **关联**：`crates/laser-api/src/{time_calibration,send,safe_action,machine_registry}.rs`、`crates/laser-api/src/material_lab/mod.rs`、`frontend/src/{materialLabState.js,pages/MaterialLabPage.jsx}`、`docs/developer/{api-contracts,frontend-behavior}.md`。

### 修复画板图片 + 切割层漏传扫描参数并清零切缝补偿、填充设置跨页不同步、机器档案键不统一等 6 处显示与实际下发不一致（2026-12-13）

- **现象**：画板“图片层 + 切割层”时双向扫描偏移失效、材料库切缝补偿被 0 覆盖；工作台改的填充设置常驻画板与材料实验室看不到，还会被反向覆盖；改线距或用语音改材料库后旧预览不标过期；同一串口 / 主机写法不同时机器档案裂成两份；材料实验室换机器或改行程后旧标定矩阵不标过期。
- **根因与修复**：有图片层时并入光栅扫描参数、多图层推荐交出 `fill_options` / `cut_options`，没手改就不上送默认切缝；填充设置写入改为读最新再合并并广播 `moss:fill-settings-updated`；推荐接口补 `pixel_size_mm` 并进预览签名；`/api/system/info` 增 `material_write_generation`，前端轮询到变化即刷新；前后端统一目标键规范化（剥 `\\.\`、`COMn` 大写、主机小写去 IPv6 方括号，macOS / Linux 串口保留大小写），旧档案等价键合并；标定矩阵与向导签名纳入幅面、运动参数、填充设置与连接目标。
- **验证**：每项先写修前失败的测试（`material_recommendation_returns_pixel_size_mm`、`system_info_reports_material_write_generation_on_db_and_file_writes`、`target_key_normalization_matches_transport_and_merges_legacy_equivalent…` 及 A2-1～A2-6 前端单测）；黄金样本补 `pixel_size_mm`；`node scripts/verify.mjs --finish` 全部通过（2130 项 Rust 测试、700 项前端单测、浏览器测试、回环 E2E 与本机快更）。Windows 串口分支待 CI（partial）。未实机验证。
- **关联**：`frontend/src/{drawLayers,fillOptions,deviceConnection,linkCheck,materialLabState,materialSelectState,useLaserMachineCalibration}.js`、`frontend/src/pages/{DrawPage,HomePage,MaterialLabPage}.jsx`、`crates/laser-api/src/{machine_profiles,materials}.rs`、`crates/laser-api/src/routes/{material,system}.rs`。

### 修复空跑断点关空跑后续雕会真出光、材料库扩展设置在数据库模式下丢写等 6 处前后端不同步（2026-12-13）

- **现象**：空跑中取消记的断点，关空跑后点续雕会从图案中间真实出光；存到材料库的填充 / 切割 / 切缝补偿设置在默认数据库模式下提示成功却没存上；USB 配网没认出激光正在用的串口；预览会跨通道套用已连机器的参数；铭牌外框“没切透”反馈调到了内文；两点对位不查幅面且丢外框信息。
- **根因与修复**：断点记录 `dry_run`，未开空跑时续雕返回 400 `resume_from_dry_run_blocked`，建连后再确认空跑已锁存（r112）；材料库导入比较 `extra` 并更新；USB 配网按实时连接与在途任务取占用串口；请求显式给了通道却没地址时只回退同通道目标；外框没切透改调外框切割参数；对位预览带连接与幅面、超幅面 400 `job_exceeds_travel` 并继承外框与图层信息。安全行为变更已写入 `safety.md`。
- **验证**：每项先写修前失败的测试再修（`dry_run_breakpoint_cannot_resume_after_dry_run_disabled…`、`sqlite_only_mode_persists_layer_options_and_title_edits`、`active_laser_serial_port_*`、`preview_explicit_connection_mode_with_empty_port_never_borrows_other_channel_machine`、`border_cut_not_cut_through_feedback_adjusts_border_cut_not_inner_text`、`registered_preview_checks_work_area_and_inherits_metadata` 等）；`node scripts/verify.mjs --finish` 全部通过（2114 项 Rust 测试、691 项前端单测、浏览器测试、回环 E2E 与本机快更）。`connection.rs` 有 Windows 分支待 CI（partial）。未实机验证。
- **关联**：`crates/laser-api/src/{send,workflow,feedback,registration,connection,time_calibration}.rs`、`crates/laser-api/src/generation/text.rs`、`crates/laser-runtime/src/db/materials.rs`、`crates/moss-voice-host/src/builtin/usb_provision.rs`、`frontend/src/{estopResumeState,registrationState,workbenchParams}.js`、`docs/developer/{safety,api-contracts,frontend-behavior}.md`。

### AI 中心新增拍照读卡：手机或电脑上传测试卡照片，看推荐格与深浅表，可人工改选，确认后存到这台机器（2026-12-13）

- **现象**：读卡算法只有接口，用户没有地方上传照片、看结果和确认保存；电脑上烧的卡在手机上也选不到。
- **根因与修复**：AI 中心「AI 调机」加「拍照读卡」卡片：按新的只读接口 `GET /api/material-lab/calibrations?test_type=card` 列出最近测试卡（手机与电脑同一份），上传后显示摆正图与推荐格描框、雕刻 / 照片推荐、警告和 5×5 深浅表，可点格改选；保存按雕刻（`select-cell`）→ 照片（`set_material_params`，只存这台机器）顺序，部分失败分别说明。“同时更新通用推荐”只作用于雕刻参数，照片参数不写通用库；读卡返回补 `met_target`（融合技术书 r108 第 3 步、r111）。
- **验证**：新增 `cardRead.test.mjs` 与列表接口、`met_target` 接口测试；浏览器截图用按真实卡片 G-code 渲染的照片读数确认描框落在正确格子、保存请求体正确；`node scripts/verify.mjs --finish` 全部通过（2106 项 Rust 测试、690 项前端单测、浏览器测试、回环 E2E 与本机快更）。未用真实照片实测。实现由 agy（Gemini 4 Neon XHigh）完成、Claude 审查。
- **关联**：`frontend/src/{cardRead.js,components/ai/CardReadCard.jsx,pages/AiCenterPage.jsx}`、`crates/laser-api/src/material_lab/{mod,card_read}.rs`、`crates/laser-api/src/routes/material.rs`、`docs/developer/{api-contracts,frontend-behavior}.md`。

### 综合测试卡拍照读卡：认定位块摆正照片、量每格与灰阶条深浅，给出雕刻、照片推荐格与中间调（2026-12-13）

- **现象**：烧完综合测试卡后只能肉眼挑格子，中间调也无从标定。
- **根因与修复**：新增 `laser_core::card_reader`：多套二值化找四角定位块与方向小方块（认旋转、拒镜像），透视摆正后按拟合的光照平面量深浅，雕刻 / 照片分别按深浅 ≥ 0.70 / 0.85 取能量最小格，按灰阶条拟合中间调；拿不准就失败或警告（反光、光照不均、太斜、分辨率不足、烧焦格）。新增 `POST /api/material-lab/read-card`，只读上传目录内照片，写摆正图与这条标定记录的 `card_reading`，不改材料库与机器参数（融合技术书 r108 第 3 步）。
- **验证**：12 项合成照片单测（四种旋转下每格误差 ≤ 0.006、中间调误差 ≤ 0.01）与 2 项接口测试；Claude 另按真实卡片 G-code 渲染烧痕、加透视 / 渐变 / 噪点 / JPEG 复核：格子误差 ≤ 0.011、线性响应解出中间调 0.97～0.99；`node scripts/verify.mjs --finish` 全部通过（2103 项 Rust 测试、浏览器测试、回环 E2E 与本机快更）。未用真实照片实测。实现由 agy（Gemini 4 Neon XHigh）完成、Claude 审查。
- **关联**：`crates/laser-core/src/card_reader.rs`、`crates/laser-api/src/material_lab/card_read.rs`、`crates/laser-api/src/routes/material.rs`、`docs/developer/api-contracts.md`。

### 材料实验室与工作台显示“这台机器实测 / 通用推荐”，手动改参数时明确选改哪一份（2026-12-13）

- **现象**：后端已按机器取参数，但界面上看不出当前用的是这台机器实测值还是通用推荐，手动修改也只能改通用库。
- **根因与修复**：材料实验室连着已登记机器时逐行显示“当前生效 + 来源”与通用推荐，可清除实测值；手动保存与选格存推荐前弹窗选存到这台机器 / 通用推荐（选格可两边都存，测试卡默认这台机器）；工作台、画板推荐参数与预览参数旁标来源；图片中间调未动过时按这台机器实测值显示且不提交，动过（含拖回 1）就显式提交（融合技术书 r111）。
- **验证**：新增 `machineMaterials.test.mjs` 与工作台中间调提交 / 签名等单测；浏览器截图确认材料实验室两份参数、来源标签与清除按钮；`node scripts/verify.mjs --finish` 全部通过（683 项前端单测、24 项浏览器测试、前端构建与本机快更）。实现由 agy（Gemini 4 Neon XHigh）完成、Claude 审查。未实机验证。
- **关联**：`frontend/src/{machineMaterials,workbenchParams,linkCheck}.js`、`frontend/src/components/{MaterialModal.jsx,material-lab/{LabParamsPanel,MaterialSaveTargetModal}.jsx,workbench/*,draw/*}`、`frontend/src/pages/{MaterialLabPage,HomePage,DrawPage}.jsx`、`docs/developer/frontend-behavior.md`。

### 每台机器一张材料参数表：生成刀路按本次手填、这台机器实测、通用材料库的顺序取值并标明来源（2026-12-13）

- **现象**：材料参数只有一份全局材料库，同一种材料在不同雕刻机上需要的功率、速度不同，但无法按机器分别保存，生成刀路时也看不出参数从哪来。
- **根因与修复**：机器名册加 `materials`（材料 | 厚度 | 用途，用途含 `photo` 与其中间调）；新增 `material_library_for_request` 把这台机器的实测值叠加到通用库副本上，文字、图片、画板、反馈调参、两点对位与材料实验室取推荐值都改用它，返回 `param_source` / `midtone_gamma_source`；`POST /api/machines` 加设置 / 清除实测值（可同时更新通用库，失败整体回滚），`select-cell` 加 `save_to`（缺省仍写通用库）。材料库管理与导出仍只看通用库（融合技术书 r111）。
- **验证**：新增 7 个接口测试（取值顺序与清除、手填优先、照片优先与回退、中间调来源与缓存失效、画板多图层、机器独有材料不进通用库、写入校验与原子性、三种 `save_to`、换 IP 仍取同一份）；没有机器实测时原有黄金样本输出不变；`node scripts/verify.mjs --finish` 全部通过（2089 项 Rust 测试、浏览器测试、回环 E2E 与本机快更）。实现由 agy（Gemini 4 Neon XHigh）完成、Claude 审查。未实机验证。
- **关联**：`crates/laser-api/src/{materials,machine_registry,feedback,registration}.rs`、`crates/laser-api/src/generation/{text,image_upload,draw,draw_layers}.rs`、`crates/laser-api/src/routes/{material,system,workflow}.rs`、`crates/laser-api/src/material_lab/{preview,dispatch}.rs`、`docs/developer/api-contracts.md`。

### 材料实验室可选综合测试卡，AI 中心可设每台机器的激光器类型并一键跳去烧卡（2026-12-13）

- **现象**：综合测试卡只有后端接口，界面上选不到；激光器类型每次要自己记，换了机器不会自动带上。
- **根因与修复**：材料实验室测试类型加「综合测试卡」（只用于光栅雕刻）与激光器类型下拉，生成、确认、发送、轮询与选格全部沿用矩阵流程；机器名册加 `laser_class`，新增 `POST /api/machines`（只给工作台身份，局域网只读客户端被拒），预览没给类型时用这台机器保存的并回显 `laser_class_source`；AI 中心「AI 调机」加综合测试卡卡片，跳转意图只预选测试类型，不自动生成或发送（融合技术书 r108 第 2 步）。
- **验证**：新增名册写入与鉴权、预览按机器取类型与显式优先、请求构造与跳转意图单测；浏览器截图确认 AI 中心卡片与跳到材料实验室后自动选中测试卡和类型；`node scripts/verify.mjs --finish` 全部通过（2082 项 Rust 测试、677 项前端单测、浏览器测试、回环 E2E 与本机快更），其后只改了一句空状态提示并过了 `--affected`。实现由 agy（Gemini 4 Neon XHigh）完成、Claude 审查。未实机烧制。
- **关联**：`crates/laser-api/src/{machine_registry,access}.rs`、`crates/laser-api/src/{material_lab/preview.rs,routes/system.rs}`、`frontend/src/{materialLabState.js,pages/MaterialLabPage.jsx,components/material-lab/*,components/ai/TestCardCard.jsx,pages/AiCenterPage.jsx}`、`docs/developer/{api-contracts,frontend-behavior}.md`。

### 按固件机器名认机器：同一台换 IP 或换 USB / Wi-Fi 后通信速度与工时校准照常接上（2026-12-13）

- **现象**：通信速度与工时校准按连接地址保存，路由器换了 IP、或同一台改用 USB 连接，就被当成新机器，之前测的数据接不上；通信速度只留最近一次，看不出变化。
- **根因与修复**：新增机器名册 `laser_machines`（`machine_registry.rs`）：工作台完整握手读到身份时按 FluidNC 机器名归并地址，名字无效时按地址；通信速度按“机器 + 连接方式”各留最近 10 次，工时校准同样跟着机器走，旧的按地址记录照写照读并作回退；新增只读 `GET /api/machines`，连接检查与 `/api/device/link-check` 返回 `machine` 与 `history`；AI 中心体检卡显示机器名与最近几次结果（融合技术书 r110）。
- **验证**：新增名册归并（换 IP、换串口、地址易主、无名按地址、淘汰）、通信速度历史与回退、换 IP 后预览仍取到上限、工时校准跟随机器与重置等测试；浏览器截图确认机器名与历史显示；`node scripts/verify.mjs --finish` 全部通过（2080 项 Rust 测试、676 项前端单测、浏览器测试、回环 E2E 与本机快更）。实现由 agy（Gemini 4 Neon XHigh）完成、Claude 审查。未实机验证。
- **关联**：`crates/laser-api/src/{machine_registry,link_capacity,time_calibration,connection}.rs`、`crates/laser-api/src/routes/{device,system}.rs`、`frontend/src/{linkCheck,deviceConnection}.js`、`frontend/src/components/ai/MachineCheckupCard.jsx`、`docs/developer/{api-contracts,frontend-behavior}.md`。

### 材料实验室新增综合测试卡：功率×速度格子、抖动灰阶条与四角定位标记一次烧出（2026-12-13）

- **现象**：按机器定制参数要分别烧矩阵、再凭感觉调中间调，且没有给拍照读卡用的定位与位置数据。
- **根因与修复**：`/api/material-lab/preview` 新增 `test_type=card`（只用于光栅填充）：沿用矩阵格子、标注与选格编号，下方加 10 级蛇形抖动灰阶条，四角 4 mm 定位块与左下方向小块；`laser_class`（`diode_low` / `diode_high` / `co2`）定缺省区间，显式区间优先，速度不超过机器最大速度；整份刀路只在文件头一个 `G92`，返回 `card_layout` 各部分毫米位置。发送与选格沿用现有接口（融合技术书 r108 第 2 步）。
- **验证**：新增 `laser_core::test_card` 单测与 3 个接口测试（字段与间距、单一 `G92`、出光范围不超卡片、过刀路门禁、S 不超上限、三种激光器区间、发送与选格写回）；另从生成刀路实测 10 级出光比例 0%→100% 线性；顺带把满载下偶发的受管克隆计时断言改为确定性判断；`node scripts/verify.mjs --finish` 全部通过（2072 项 Rust 测试、浏览器测试、回环 E2E 与本机快更）。未实机烧制。
- **关联**：`crates/laser-core/src/test_card.rs`、`crates/laser-api/src/material_lab/{preview,dispatch}.rs`、`crates/laser-api/src/tests/material_test_routes.rs`、`crates/moss-voice-host/src/builtin/managed_clone.rs`（测试）、`docs/developer/api-contracts.md`。

### 左侧导航新增「AI 中心」，机器体检与 AI 联调测试集中到这里（2026-12-13）

- **现象**：AI 相关功能分散：激光的 AI 测试与空跑开关放在语音中心「记录与诊断」里，官方链路与网页端用户不容易找到；机器体检挤在设备连接面板里。
- **根因与修复**：新增 `/ai` 页面与左侧「AI 中心」（所有环境可见），分「AI 调机」（机器体检 `MachineCheckupCard`）与「AI 测试与验收」（原 `AiBenchAssistantCard` 整卡搬入；非桌面或官方链路只显示激光测试）；语音中心原位置与设备连接面板改为结果加跳转入口，顶栏空跑标记跳到 AI 中心；脚本与文档里的旧路径同步改正。后端不变（融合技术书 r109）。
- **验证**：更新导航、源码守卫与提示词单测，`voice-center.browser.mjs` 改为在 AI 中心操作；浏览器截图确认未连接 / 已连接两种状态与面板跳转；`node scripts/verify.mjs --finish` 全部通过（674 项前端单测、24 项浏览器测试、前端构建与本机快更）。实现由 agy（Gemini 4 Neon XHigh）完成、Claude 审查与补改。
- **关联**：`frontend/src/pages/AiCenterPage.jsx`、`frontend/src/components/ai/MachineCheckupCard.jsx`、`frontend/src/{main.jsx,components/{SideNav,Navbar,DeviceConnectionModal}.jsx,pages/VoicePage.jsx}`、`scripts/{laser-bench,voice-bench}/`、`docs/developer/{frontend-behavior,api-contracts,safety}.md`。

### 设备连接面板新增机器体检：实测通信速度，照片雕刻会走走停停时提示建议速度（2026-12-13）

- **现象**：抖动照片每段像素一行 G-code，串口或 Wi-Fi 送不过来时机器走走停停、停顿处烧深；每台机器、每种连接方式的上限不同，生成时没有据此提醒。
- **根因与修复**：新增 `POST/GET /api/device/link-check`，经走边框同一短作业执行器连发 300 行补长到刀路平均行长的 `G4 P0.000000000`（不运动、不出光）测每秒行数，串口按波特率折算取小，按连接目标存入 `laser_link_capacity`；图片位图预览由后端注入上限，超过 85% 时加中文提示与 `artifacts.link_feed_limit`，不改本次速度；设备连接面板加「机器体检 · 通信速度」。行为变更：新增设备接口，只给界面上的人用（融合技术书 r108）。
- **验证**：新增只发补长停顿行且原样过门禁、未确认与语音来访不开设备、按目标记下、位图预览提示且速度不变、伪造内部字段被丢弃、描边不受影响等接口测试（伪造字段一项经去掉防护验证会失败），以及换算、建议速度、记录淘汰、前端标识与文案单测；浏览器截图确认面板显示；`node scripts/verify.mjs --finish` 全部通过（2066 项 Rust 测试、674 项前端单测、浏览器测试、回环 E2E 与本机快更）。未接实体雕刻机实测。
- **关联**：`crates/laser-api/src/{link_capacity.rs,safe_action.rs,time_calibration.rs,routes/{device,system,workflow}.rs,generation/image_upload.rs}`、`frontend/src/{linkCheck.js,components/DeviceConnectionModal.jsx}`、`docs/developer/{api-contracts,safety,frontend-behavior}.md`。

### 照片抖动改为蛇形扫描减轻斜纹，图片高级设置新增中间调滑块（2026-12-13）

- **现象**：照片用 Floyd–Steinberg、Jarvis 等误差扩散时每行都从左往右扫，大片中间调里会拉出成串的斜纹与竖纹；灰度到功率、像素到出光都是直线映射，材料烧出来中间调偏深或偏浅时没有办法调。
- **根因与修复**：新增 `dither_u8_flat_serpentine`，奇数行从右往左、扩散核镜像，`dither` / `jarvis` / `stucki` / `atkinson` 一律改用；新增 `apply_tone_gamma` 与请求字段 `midtone_gamma`（0.4～2.5，默认 1），重采样与反相后调整并进光栅缓存键，工作台图片高级设置加 0.5～2 的滑块。行为变更：误差扩散类输出与旧版本不再逐点相同；`midtone_gamma` 为 1 时请求与预览签名不变（融合技术书 r107）。
- **验证**：新增蛇形手算 2×2、首行与旧算法一致、平涂灰出光占比、伽马端点与单调、缓存键区分、接口越界拒绝与出光点随中间调单调变化、前端提交 / 摘要 / 回填等测试；基准 2000×2000 Jarvis 端到端 52→72 ms；浏览器截图确认滑块显示与描边模式隐藏；`node scripts/verify.mjs --finish` 全部通过（2061 项 Rust 测试、672 项前端单测、浏览器测试、回环 E2E 与本机快更）。未实机烧制，合适的中间调随材料不同。
- **关联**：`crates/laser-core/src/{raster,image_job}.rs`、`crates/laser-api/src/{raster_dag_cache.rs,generation/{image_upload,draw,draw_layers}.rs}`、`frontend/src/workbenchParams.js`、`frontend/src/components/workbench/WorkbenchImageTool.jsx`、`docs/developer/{api-contracts,frontend-behavior}.md`。

### 刀路 `$` 系统指令改为默认拒绝，`/`、行内 `%` 与控制字符拒发，`G92 Z0` 不再挪 XY 原点，并修复复审查出的确认目标、点动解锁、预览恢复与状态胶囊问题（2026-12-12）

- **现象**：FluidNC 无 `=` 长命令（`$Settings/Erase`、`$WiFi/Disconnect` 等）、刀路内嵌 `$I` 与单轴 `$MD=X` 能穿过前缀黑名单；`/$20=0`、`X5/00` 在 GRBL 上丢掉 `/` 后执行，范围少算；注释里的单独 `\r` 在 SD 脱机原样上传时会被当换行；`G92 Z0` 让范围、预览、走边框与工时挪了 XY 原点；开刻确认框等刀路落盘后仍显示旧目标；点动解锁后换目标方向键不再确认；本轮中途被取代的预览会被弹回；语音中心雕刻机胶囊在有在途任务时仍显示已连接。
- **根因与修复**：发送门禁、空跑传输层与 `motion_extents` 对 `$` 改白名单（只放行主机自身指令与不改限位的纯数字设置），整行拒控制字符、`/` 与行内 `%`；四处 `G92` 只在 X/Y/Z 都缺省时重设原点；确认框与复核共用同一份最新表单；点动解锁绑定确认时的目标键；预览续期加 `preview_epoch`，拾音重启作废孤儿暂停；走边框与完整发送在运动前写连通态并复核未连别的目标、失败不回滚（r106）；前端孪生只在行首跳过非 ASCII 空白；空跑拦截后写给固件的注释只留 ASCII（中文代号的 UTF-8 尾字节在经典 GRBL 上是快移倍率指令）。行为变更：上述刀路返回 `gcode_line_invalid` 拒发（融合技术书 r105）。
- **验证**：新增空跑白名单与控制字符、`/`/`%` 拒发、`G92 Z0` 跨范围/预览/外包/工时一致性、预览被取代与孤儿暂停不弹回、`set_sticky` 底栏补回、眨眼眼部像素比较、480×480 整包不超 8 MB、语音中心胶囊与确认目标源码守卫等测试，新增的语音与眨眼测试均先确认关掉修复后会失败；补完整发送与走边框“已连别的目标不覆盖”、串口急停轮询等到登记句柄或放锁两条出口的测试；满载下偶发的 `cancel_path_error_reports_failed_with_fallback_0x18_and_safe_home_registers_active` 改为等首行运动写出后再取消；`node scripts/verify.mjs --finish` 全部通过（141 项脚本单测、2057 项 Rust 测试、671 项前端单测、24 项浏览器测试、回环 E2E 与本机桌面快更）。未接实体激光机与小智；FluidNC 对 `/`、`%` 的处理与 ESP32 播 12 帧 GIF 的负载未实机核实；Windows 分支待 CI。
- **关联**：`crates/laser-device/src/{protocol,dry_run}.rs`、`crates/laser-core/src/gcode/{parse,preview,framing}.rs`、`crates/laser-api/src/{safe_action,send}.rs`、`crates/moss-voice-server/src/session{.rs,/*.rs}`、`frontend/src/pages/{HomePage,VoicePage}.jsx`、`frontend/src/components/{RegistrationPanel,Navbar}.jsx`、`frontend/src/{twinState,twin/twinBundle,state/mcpStatus}.js`、`docs/developer/{api-contracts,safety,architecture}.md`。

### 升级小智 `goggle_bot` 为 12 帧丝滑动画、修复屏幕状态机 4 项暗病并补齐多设备对话状态同步（2026-12-12）

- **现象**：`goggle_bot` 小智全屏画风与 `96×96` 试看 GIF 仅 `4 帧 × 300ms`（3.3fps），眨眼、嘴型与道具跳变偏顿挫；全屏画风设备在模型判为旁人话（`stay_silent` 触发 `NotForMe`）或无音频静默结束时漏回落环境场景，画面卡在思考态；长耗时工具执行期 `ToolsStarted` 未即时上报 `active_tool` 与屏幕执行字幕；自动拾音遇轻微咳嗽或杂音即清空 `preview_hold` 刀路预览且忽略后不恢复；流式或旁人识别字幕冲掉 `[雕刻中]`/`[待电脑批准]` 常驻字幕后若进度百分比未变则不弹回；多台小智在线时设备列表与右下角悬浮窗未区分哪台处于常连待唤醒或正在对话。
- **根因与修复**：`goggle_bot` 升级为 `12 帧 × 90ms`（三段平滑眨眼、护目镜斜向扫光、12 拍音节嘴型与红核余弦呼吸，严守 `n188` 顶底 ≥18% 静止安全区、RGB565 背景对齐及 `<75%` 矮屏 `4 帧 × 300ms` 回退，最大 `480×480` 整包约 `4.1 MB`，低于 `8 MB` 上限，`pack_fingerprint` 自动更新）；`NotForMe`/`Ignored`/静默 `Done` 调用 `restore_ambient_after_silent_turn` 且 `tts: stop` 清零 `last_screen_emotion`；`ToolsStarted` 即时写入 `SessionView.active_tool` 并推 `[执行中]` 字幕；自动拾音暂存 `PreviewHold` 并在 `Ignored`/`NotForMe` 时恢复（按键/打断照常即清；`preview_epoch` 变过即不恢复，拾音重启作废孤儿暂停）；空闲期 `set_sticky` 额外比对 `last_screen_stt != text` 自动恢复常驻字幕；`BuiltinDevicesPanel` 与 `VoiceActivityDock` 补齐单台实时阶段胶囊与多设备活跃点名。默认值与安全门禁不变。
- **验证**：新增 `goggle_bot_12_frame_silky_pack_encodes_90ms_three_stage_blink_and_distinct_frames`、`screen_pack_recovers_from_not_for_me_reports_live_tools_started_and_restores_sticky_subtitle`、`auto_listen_transient_noise_ignored_preserves_and_restores_color_preview_hold` 及 `builtinDeviceLivePhaseView` / `activeVoiceDeviceTitle` 前后端单测；`node scripts/verify.mjs --finish` 全部通过（141 项脚本单测、2044 项 Rust 单测、667 项前端单测、24 项浏览器测试、41 项回环 E2E 与本机桌面快更）。未连接实体小智彩屏重刷资源包与激光机实测。
- **关联**：`crates/moss-xiaozhi-display/src/{goggle_bot,screen_pack}.rs`、`crates/moss-voice-server/src/{session.rs,session/{device,lifecycle,listen,screen,turn}.rs,tests/chat/screen.rs}`、`frontend/src/{voiceDockState.js,voiceState/devices.js}`、`frontend/src/components/{VoiceActivityDock.jsx,voice-builtin/BuiltinDevicesPanel.jsx}`、`docs/integration/revisions/{native-voice-spec,fusion-technical-spec}.md`（n226 / r104）。

### 修复异步报警脏信道复用、省略终点圆弧与混淆系统指令门禁、对位括号分号注释绕过、英制工时凸包、急停长连接锁及双通道二次校验（2026-12-12）

- **现象**：`$I`/`$CD`/文件哈希/自动上报期间收到异步 `ALARM:`、EOF 或写失败会误报就绪或将未排空/断连信道归还长连接，`unlock` 也可能在脏信道下发 `$X`；省略 `X`/`Y` 的整圆、`G18`/`G19` 仅带 `K` 的圆弧、括号内含 `;` 的对位刀路及带前导注释/多斜杠/浮点设置号的 `$` 与 `[ESP...]` 系统指令可能绕过对位变换、范围复核或空跑改写；`G20` 英制工时与 `burn_hull` 未换算；急停无锁抢取长连接，手动重连未刷新记住的能力；前端各页确认前后通道二次门禁、防重入、孪生词法及 USB 配网折叠保态不一致。
- **根因与修复**：异步 `ALARM:` 改为非终止行并在缺 `ok`、`$I` 报警/断连/复位及 `$CD`/`$I`/`$File/ShowHash`/`$RI` 写失败或 EOF 时标脏置断连（`$I` 排空豁免 `[VER:`），`probe` 与 `unlock` 拒绝就绪复用或在脏信道写 `$X`；`prepare_gcode_lines`、空跑（含 `use_line_numbers` 编号流）与 `motion_extents` 剥净控制字节与 `$` 后 `/` 并拦截 `[ESP...]`、`$MD`、GRBL 浮点/回绕设置号及系统执行/限位改写（传输层仅豁免主机规范 `$SD/Run`、`$File/ShowHash` 与 `$RI`），对位与分层对齐固件单遍括号注释剥离；范围、预览、M3 轴速、`burn_hull`、工时与前后端孪生支持整圆、`K` 弧、`G20` 与 `G92.1`；急停持锁取长连接，手动发送同步刷新能力，前端补齐防重入、最新 ref 复核与配网折叠保态（USB 配网收起保留草稿，n227）。行为变更：刀路内嵌 `$` 系统执行/设置改写与 `[ESP...]` 返回 `gcode_line_invalid` 拒发。
- **验证**：新增 `$I` 报警/断连/复位与 `$RI=0` 断连脏信道、多斜杠/浮点设置号/`[ESP...]` 内嵌系统指令与空跑豁免、两点对位括号内分号防透传、省略终点整圆与 `G18`/`G19` `K` 弧、`G20`/`G92.1` 全链路一致性、急停持锁取长连接及前端孪生词法、画板急停、移头确认后复核与 USB 配网折叠保态等单测与浏览器回归验证；`node scripts/verify.mjs --affected --fmt-write` 通过。未接实体激光机与小智硬件实测。
- **关联**：`crates/laser-device/src/{connection,dry_run,probe,protocol}.rs`、`crates/laser-tools/src/lib.rs`、`crates/laser-core/src/{registration.rs,gcode/{job,parse,framing,preview,twin_bundle}.rs}`、`crates/laser-api/src/{connection,resume,send,safe_action,service}.rs`、`frontend/src/{deviceConnection,globalEstop,registrationState,twinState,twin/twinBundle}.js`、`frontend/src/pages/{HomePage,DrawPage,MaterialLabPage,VoicePage}.jsx`、`frontend/src/components/{AiPreviewCenter,JobProgressDock,RegistrationPanel}.jsx`、`docs/developer/{safety,architecture,frontend-behavior}.md`。

### 收尾验证结尾提示本机没编译的平台分支与只改了一边的成对脚本，规范补上跨平台规则（2026-12-12）

- **现象**：在 macOS 上改了 `cfg(windows)` 代码或只改了 `.sh`，本机验证全绿，问题要到 Windows CI 或 Windows 本机才暴露（曾 5 次在 Windows 上才报 clippy 警告，`windows-schema.json` 多次漏同步）；规范里也没有跨平台总则。
- **根因与修复**：`verify.mjs` 结尾新增「跨平台提示」，列出改动里本机不编译的 Windows / macOS / Android 分支、只改了一边的 `.sh` / `.ps1`、没跟着更新的 Tauri 平台 schema，只提示、不拦截。`AGENTS.md` 新增「跨平台」，交付级改为本机构建当前平台安装包，`partial` 补“改到的其他平台分支尚待 CI”；`standards.md` 新增「平台差异」与测试等待规则；`CONTRIBUTING.md` 补 macOS 开发环境。
- **验证**：`verify.test.mjs` 新增 3 项（平台行识别、宿主平台过滤、成对脚本与 schema 提示）；`node scripts/verify.mjs --finish --no-update` 全部通过（crate 分层、仓库规范、脚本单测）。Windows 主机上的提示输出只有单测覆盖，未在 Windows 上实跑。
- **关联**：`scripts/verify.mjs`（`platformsInLine`、`platformBranchHints`）、`scripts/tests/verify.test.mjs`、`AGENTS.md`、`docs/developer/standards.md`、`CONTRIBUTING.md`。

### 左上角与顶栏、语音中心状态条明确拆分“内置服务”“小智”“雕刻机”三方连接状态（2026-12-12）

- **现象**：内置语音服务启动但未连小智（`device_sessions = 0`）时，左上角机械眼与语音状态条直接亮起红灯笑脸并写“语音就绪·待设备 / 硬件已连·待唤醒”，顶栏也把激光机笼统叫“硬件”、把内置服务与小智挤在一颗“小智 · 内置 · …”胶囊里，无法一眼分清连上的是内置服务、小智还是激光雕刻机。
- **根因与修复**：按融合技术书 r103 将三方状态拆开：① `globalEyeSensorView` 与 `mossEyeTwinView` 新增琥珀色 `waiting` 态（`MossEye` 三点递进等待点阵），左上角单行文案按真实连通组合改为“内置服务已启 / 雕刻机已连 / 雕刻机·服务已启 / 小智已连 (N台) / 雕刻机·小智已连”（官方链路为“官方小智已连 / 雕刻机·官方小智”），不再混称“硬件 / 语音”；② `hardwarePillView` 正名为“雕刻机 · 未连接 / 已连接 / 加工中 …”，新增 `topVoicePills` 将顶栏内置链路拆为 `#nav-builtin-service-status`（“内置服务 · 运行中 / 未启动”）与 `#nav-mcp-status`（“小智 · 未连接 / 已连接”）两颗独立胶囊（官方链路为“官方小智 · 未配置 / 未连接 / 已连接”），语音中心 `#voice-statusline`、语音孪生状态条与底部抽屉同步对齐三方命名。默认值、后端契约与安全门禁不变，无破坏性变更。
- **验证**：更新与新增 `voiceState.test.mjs`、`mcpStatus.test.mjs`（`topVoicePills`）、`hardwareStatus.test.mjs`、`uiPolishB.test.mjs` 及 `usability-layout.browser.mjs`；`node scripts/verify.mjs --finish` 全部通过（静态门禁、脚本单测、前端 ESLint、663 项前端单测、24 项 Playwright 浏览器测试、前端生产构建与本机桌面快更）。未接实体小智与激光机实测。
- **关联**：`frontend/src/voiceState/twin.js`、`frontend/src/state/{hardwareStatus,mcpStatus}.js`、`frontend/src/components/{Navbar,MossEye,MossVoiceTwin,ConsoleDrawer,SettingsModal}.jsx`、`frontend/src/pages/VoicePage.jsx`、`frontend/src/styles/{06-shell,12-job-dock-moss-eye}.css`、`docs/integration/revisions/fusion-technical-spec.md`（r103）。

### 负 R 圆弧不再少算行程范围，数字中间夹空格时空跑拦截、空跑改写与功率换算按固件读法（2026-12-11）

- **现象**：`R` 写法的圆弧按弦中点为心估算范围，负 `R`（大于 180° 的弧）少算近一倍，`G18`/`G19` 平面的圆弧也当 XY 弧算，都能绕过发送前行程复核；`G2 8`、`F1 0000`、`S2 00` 这类数字中间夹空格或括号注释的写法，空跑拦截、空跑改写与功率换算读成 `G2`、`F1`、`S2`，固件却执行成 `G28`、`F10000`、`S200`（`M4 S2 00` 在 255 标尺上换算后功率翻倍）。
- **根因与修复**：`motion_extents` 改用 GRBL 同一公式求 `R` 弧圆心后按经过的象限点计入，跟踪 `G17`~`G19`，非 XY 平面的圆弧返回“无法计算”，交由行程门禁按软限位状态处理。laser-device 新增 `scan_word_value`，按固件口径跳过数字中间的空白与括号注释；`detect_gcode_segment_blocked`、`rewrite_gcode_segment_inner`、`rescale_gcode_line_s` 共用它，功率换算还改为括号与 `;` 注释之外的每个字母都算字地址，注释后紧跟的 `S` 不再漏换算。MOSS 自己生成的 G-code 输出不变。
- **验证**：新增 `motion_extents_finds_true_center_for_r_arcs_and_rejects_other_planes`、`dry_run_reads_numbers_split_by_spaces_or_comments_like_firmware`、`rescale_gcode_line_s_reads_numbers_like_firmware`，原有圆弧、空跑与换算用例不变全部通过；`--finish` 全部通过（Rust 2033 项、前端单测 662 项、浏览器测试、E2E 与快更）。未接实体激光机实测。
- **关联**：`crates/laser-core/src/gcode/parse.rs`（`motion_extents`）、`crates/laser-device/src/dry_run.rs`（`scan_word_value`）、`crates/laser-device/src/connection/job.rs`（`rescale_gcode_line_s`）、`docs/developer/safety.md`。

### 行程门禁算不出范围且软限位未开启时拒发，握手先收到 ALARM 时信道标脏，切换通道卡后移头、对位与走边框按所选通道拦截（2026-12-11）

- **现象**：固件行程已知时，刀路含 `G28`、`$J=`、`$H` 或移动后再切 `G54` 等写法会让行程复核静默放行，软限位没开就可能撞机；`$$` 后最先收到 `ALARM:` 时信道仍算干净，关光会把 `$$` 的 `ok` 当成 `M5` 的确认，句柄还会放回长连接；已连接时点另一张通道卡后，移头、两点对位点射和走边框仍把原通道的“已连接”当成所选通道已握手。
- **根因与修复**：`check_job_fits_machine` 在 `motion_extents` 返回 `Err` 时只在软限位确认开启（`$20=1`）才放行，否则返回 400 `job_exceeds_travel`。行为变更：这类刀路在软限位未开启或状态未知的机器上不再能发送，走边框同样生效（融合技术书 r102）。握手收到 `ALARM:` 一律标脏并记下欠 `$$` 的 `ok`。前端 `resolveHeadJogGuard`、`RegistrationPanel`、工作台与 AI 预览窗的走边框和开刻都改用 `connectedTargetMismatch` 拦截。另修正 `api-contracts.md`、`safety.md`、`frontend-behavior.md` 与前几条变更记录里和代码不符的描述。
- **验证**：新增与修改 `job_travel_check_compares_extents_with_firmware_travel`、`handshake_marks_channel_dirty_when_alarm_arrives_before_settings`、`safe_action_does_not_recycle_dirty_persistent_session`、laser-tools 安全动作 ALARM 先到用例与前端移头 / 走边框 / 对位 / AI 预览门禁用例；`--finish` 全部通过（Rust 2030 项、前端单测 662 项、浏览器 24/24、E2E 全部通过、快更完成）。未接实体激光机实测。
- **关联**：`crates/laser-api/src/generation/mod.rs`、`crates/laser-device/src/connection.rs`（`handshake_with_deadline_cancellable`）、`crates/laser-tools/src/lib.rs`、`frontend/src/registrationState.js`、`frontend/src/components/RegistrationPanel.jsx`、`frontend/src/components/AiPreviewCenter.jsx`、`frontend/src/pages/HomePage.jsx`。

### 收尾验证由约 11 分钟缩短到约 4 分钟，浏览器测试可并发运行（2026-12-11）

- **现象**：`verify.mjs --finish` 全串行，同一场景（laser-core 与前端各改一处）实测 646 s，其中 24 个浏览器测试串行 380 s；前端每构建一次都让 debug 下的 `laser-api` 及其上层重编，快更又重跑一遍 `npm run build`；浏览器测试一并发就有 7 项失败。
- **根因与修复**：verify 改为“静态门禁 → Rust 线 ∥ 前端线（日志写 `target/verify-logs/`）→ 前端生产构建 / E2E / 快更”，新增 `--serial`；浏览器测试默认 4 路并发、慢的先跑，每路独占 `target/vite-cache/lane-N` 依赖缓存；`getApiBaseUrl` 先用 Tauri 给出的后端地址（Vite 顺延到 5174 等端口时不再改走同源），5 个测试补 `strictPort: false`，2 个测试改用 `/@id/` 导入；`laser-api/build.rs` 只在 release 监视 `frontend/dist`；快更的 release 构建开增量编译（只影响本机，安装包与 CI 不变），`dist` 比源码新时跳过前端构建；第三方依赖 dev 构建不带调试信息。装有 cargo-nextest 时 Rust 测试默认改用 nextest（与浏览器测试同时跑时 130 s→63 s，`MOSS_VERIFY_NEXTEST=0` 退回 `cargo test`）；为此修好 4 处满载下的测试时序问题：两个心跳超时用例改为等断线警告写入，视觉撤销用例放宽模型耗时与等待窗口，副屏 HUD 用例静置后跳过在途续期且限 2 次，TLS 契约用例的兜底总时限 3 s→10 s。
- **验证**：同一隔离 worktree 前后对比：646 s → 237 s / 223 s（浏览器 380→131 s，快更构建 92→48 s），两次全部通过；浏览器测试 4 路并发连续 2 次 24/24；脚本单测 + 新增并发分组、执行线缓存、端口顺延、后端地址优先等用例；主仓库 `--finish` 247 s 全部通过并完成快更。负载下取样过早的 `workbench-layout` 改为等两栏稳定再断言（阈值不变）。未在 Windows 上验证 `.ps1` 快更（未改）。
- **关联**：`scripts/verify.mjs`（`groupStages`、`runPlan`）、`scripts/test-frontend-browser.mjs`（`runPool`、`orderByDuration`）、`scripts/quick-update-desktop.sh`、`frontend/src/authSession.js`、`frontend/vite.config.mjs`、`crates/laser-api/build.rs`、`Cargo.toml`。

### 修复审查检出的长连接残留、补握手覆盖记住的连接、掉线误判、脏信道回收与后台落盘附件缺失（2026-12-11）

- **现象**：发送或安全动作直接切到另一台目标时旧串口一直被占；后台补握手期间若已切换机器，会把上一台写回记住的连接；Wi-Fi 掉线复核被守护线程唤醒打断，约 5 ms 就判掉线；安全动作把信道不干净的句柄归还长连接，关光确认还把 `$$` 残留的 `ok` 算作回执；后台落盘预览的过程记录缺 G-code 附件；新预览按入队先后、且跨机器互相取消；同长度同 mtime 的覆盖写会命中旧光栅缓存；物化队列不限内存。
- **根因与修复**：切换连接目标时释放槽里旧目标长连接；补握手持目标读锁复核仍是当前目标才写记住的连接；复核等待等满间隔，只在停机或切换目标时提前结束；安全动作只在顺序信道干净时回收句柄，`$$` 欠终止 `ok` 时关光确认跳过它；附件在落盘冻结后按冻结 SHA-256 校验补存（`generate_attachment`），失败记 `attachment_failed`；取代键改为“发起方 + 目标机器 + 素材”并按生成序号判新旧，较早生成的后到预览照常返回 200，但后台落盘被取消，发送、审批或下载时返回 409 `gcode_materialization_cancelled`；`FileStamp` 加文件头尾 4 KiB 摘要（Windows 另加创建时间），降低同长度覆盖写命中旧缓存的概率，只改中间字节的覆盖写仍可能命中；排队内存超 128 MiB 时同步落盘。
- **验证**：新增长连接释放、补握手竞态、复核等满、脏信道不回收、`$$` 残留 `ok`、附件补存与失败、取代按生成序号与跨机器、同长度覆盖写、队列内存预算等单测，多数回退修复后实跑失败；`--finish` 在隔离 worktree 通过。忙时柔和接入未读 `$32` 即报 `laser_mode_ok` 未改：所有出光路径发送前另行强制 `$32=1`。未接实体激光机实测。
- **关联**：`crates/laser-api/src/{service,connection,safe_action,process_trace,gcode_materializer,raster_dag_cache,routes/workflow}.rs`、`crates/laser-tools/src/lib.rs`、`crates/laser-device/src/connection.rs`。

### 修复审查检出的防重刻提醒缺失、通道卡误显未连接、开刻重入、画板忙碌卡死、重采样与孪生 G92 偏差（2026-12-11）

- **现象**：后台落盘刀路 SHA 未冻结时开刻确认框静默缺少防重刻提醒；只点另一张通道卡后工作台显示未连接而后端仍连着原通道；等落盘期间连点开刻可跑出两条发送流程；采纳对位或调参后画板按钮一直忙；切换工具标签期间完成的上传被丢弃；孪生数据超 2 GiB 时偏移对齐溢出；面积重采样与 P1 前实现有 ±1 灰阶差异；孪生把中途 `G92` 当作移动，几何与预览错位。
- **根因与修复**：确认框在有上次下发记录而本次缺 SHA 时明说无法比对；工作台不再因目标变化自行置未连接，连接摘要对所选通道标“未连接”并注明实际连着的通道，开刻 / 续雕在所选通道与已连接通道不一致时拦截；开刻流程用 `runExclusive` 防重入；画板 busy 由 `previewBusySeqRef` 标记的那次预览复位；上传序号与存活标志归 `HomePage`；`align4` 改用算术取整；重采样落在 .5 附近的像素按原 2D 顺序重算，恢复逐字节一致；孪生 `G92` 只改原点，与 `preview_toolpath` 同口径。
- **验证**：新增确认框文案、通道不一致拦截、防重入、画板 busy、上传写回、`align4` 越界、重采样与参考实现逐字节一致（收回原先放宽的 ±1 断言）、孪生 G92 与预览一致等测试；tie 密集图重采样最多慢约 2 倍，仍为毫秒级；`--finish` 在隔离 worktree 通过。未接实体激光机实测。
- **关联**：`frontend/src/{pages/HomePage,pages/DrawPage,workbenchParams,deviceConnection,twin/twinBundle}.js(x)`、`frontend/src/components/workbench/`、`crates/laser-core/src/{image,gcode/twin_bundle}.rs`。

### 修复审查检出的 G-code 分词绕过行程门禁、注释注入、急停发错通道与检查连接关掉长连接（2026-12-11）

- **现象**：`G1 X 500 Y 400` 这类字母与数字间带空格的行，行程门禁与预览读不到移动而放行，固件照样走到 X500；`M 3` 之后的出光段预览、走边框与孪生都看不见；材料名带换行会在 G-code 注释后起一行可执行指令；第一次移动后再切 `G54`~`G59` 或 `G92.1` 时范围按错误原点计算；表单选着 Wi-Fi、实际连着串口时，页面与顶栏急停把 0x18 发到表单通道，查询后端任务失败也不按已连接设备补发；语音 / MCP“检查连接”会关掉工作台的串口长连接，掉线检测与实时状态失效到下次重连。
- **根因与修复**：`for_each_word` 改为与固件同口径（简单行走单遍快路径，带空白、括号注释、`$` 等写法整行交给 `for_each_firmware_word`，不再认科学计数法）；新增 `gcode_comment_text`，光栅文件头、校准与向导图案写入材料名和备注前把控制字符换成空格；`motion_extents` 在移动或 `G92` 之后遇到坐标系切换、或遇到 `$J=` 点动 / `$H` 回零时返回 `Err`（交给固件软限位，同 `G53`）；顶栏急停在通知页面时复核后端 `target_key` 对应的已连接设备，未被页面认领、也不是刚停下的 running 任务设备时直接补发；工作台、材料实验、孪生页急停经 `withConnectedEstopTarget` 同时发给表单目标与已连接设备；非工作台探测借用长连接成功后放回槽位。行为变更：数字里的 `e` 按固件读作新词，不再按科学计数法解析。
- **验证**：新增分词与固件逐词一致、空格越界被拦、坐标系切换、材料名换行不成指令、顶栏补发已连接设备与去重、MCP 检查后长连接仍在（去掉修复时失败）等单测；3 条依赖科学计数法的旧测试改为固件读法；分词快路径 200 万行 50 ms（原 42 ms，纯固件扫描 90 ms）。未接实体激光机实测。
- **关联**：`crates/laser-core/src/gcode/{parse,raster}.rs`、`crates/laser-core/src/{material,wizard_patterns}.rs`、`crates/laser-api/src/connection.rs`、`frontend/src/{globalEstop,estopBus,usePageEstop,main}.js(x)`、`frontend/src/pages/{HomePage,MaterialLabPage,TwinPage}.jsx`。

### 收口审查遗留缺陷：孪生 bundle 内容校验、会话残留、审计附件、G20 与圆弧建模和程序控制绕过（2026-12-11）

- **现象**：孪生 bundle 按记录 SHA 缓存却不校验文件内容，预览后文件被改仍会以 `immutable` 缓存新几何，且每次未命中可并发读 128 MiB；并发断开时持久会话可残留在槽位；过程记录的 G-code 附件延后拷贝，源文件被改后附件不再是当时那份；桌面运行时本机任意进程可调用 `/api/connection/check`、`disconnect`、`presence`；上传 G-code 的孪生预览忽略 G20、把 G2/G3 当弦线、单独的 `S` 或 `M5` 之后的 `S` 也点亮激光；`G 92`、`M 2` 等带空格写法可绕过分层 body 的程序控制检查。
- **根因与修复**：`/api/twin/bundle` 未命中时先对文件文本算 SHA-256，与记录不符返回 409 `no-store` 且不入缓存，并以 2 个并发编译槽限流（超时 503 `Retry-After`）；持久会话在槽位锁内复核连接目标；G-code 附件按冻结的 `gcode_sha256` 边拷贝边校验，其余附件入队记指纹并在拷贝前后核对，不符记 `attachment_failed`；连接检查、断开、在线探测改用 `is_manual_workbench_caller`（有桌面会话时不再信任回环，无桌面会话的 `moss-host serve` 与 E2E 不受影响）；孪生编码支持 G20 与圆弧细分，激光只由 `M3`/`M4` 点亮并与 `motion_segments` 同口径；`CompactLayerBody` 字段私有化，改由 `untrusted` / `trusted_from_writer` 构造，程序控制检查改用固件同口径词法；`api-contracts.md` 同步 §2.4、§3.2、§3.3。行为变更：本机无桌面会话头的回环调用 `disconnect`、`presence` 返回 403 `connection_control_not_allowed`；`/api/connection/check` 仍返回 200，但降为只读探测，不记下连接、不改连通态。
- **验证**：新增 bundle 文件变更 409 与编译槽 503、持久会话竞态、桌面会话门禁、附件重写与 SHA 校验、仅读头解码、G20 / 圆弧 / M5 后 `S` / 与 `motion_segments` 一致性、13 种程序控制绕过写法等单测；`node scripts/verify.mjs --finish` 在隔离 worktree 内验证。未接实体激光机实测，未对运行中的桌面程序跑 `scripts/laser-bench`。
- **关联**：`crates/laser-core/src/gcode/{twin_bundle,job,preview}.rs`、`crates/laser-api/src/{service,twin_bundle_cache,process_trace,routes/{workflow,device},generation/{mod,draw_layers}}.rs`、`crates/laser-runtime/src/process_trace{,/directory}.rs`、`docs/developer/api-contracts.md`。

### 完成 P3 光栅三级内容寻址缓存、原始二进制上传与可选后台刀路落盘（2026-12-11）

- **现象**：光栅预览每次调功率、速度、过扫描都要重新读盘、解码、重采样、抖动并同步写出整份 `.gcode`；图片上传走 Base64 JSON，约膨胀 33%，接近 20 MiB 的图传不上来；全局状态转移锁让不同任务的预览互相阻塞，材料库每次预览都读 SQLite。
- **根因与修复**：新增 `raster_dag_cache`，按原图 SHA-256 → 网格与反相 → 色调参数分三级缓存，统一 224 MiB 字节预算真 LRU；新增 `POST /api/upload/raw`（强制 `application/octet-stream`，鉴权、后缀白名单与 20 MiB 上限同 `/api/upload`），`/api/draw/preview` 可传 `image_file`；新增 `defer_gcode` 后台落盘（API 默认 `false`；工作台图片预览除轮廓模式外固定传 `true`），落盘前记录不含冻结 SHA，发送、审批、走边框、对位与下载都先等落盘再走原有全部门禁；状态锁改 64 路分片，材料库按写入代数缓存；可选 `compact_modal`（默认关，待实机评估）。默认请求的 G-code 逐字节不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（Rust 2000 项、P3 专项 10 项含 `p3_defer_gcode_opt_in_and_all_safety_gates`，E2E 41/41，浏览器测试与快更）；基准 1000² 调参命中 `defer_gcode` 2.86 ms、同步 8.67 ms，2000² 为 9.72 / 30.25 ms，未达“< 5 ms”目标；12 并发 954 req/s。未接实体激光机实测。
- **关联**：`crates/laser-api/src/{raster_dag_cache,gcode_materializer,workflow,routes/workflow,generation/{image_upload,draw,draw_layers},materials}.rs`、`crates/laser-core/src/{image_job,gcode/{raster,job}}.rs`、`crates/laser-runtime/src/db/{mod,materials}.rs`、`frontend/src/{api/client.js,pages/{HomePage,DrawPage}.jsx}`、`docs/developer/api-contracts.md`。

### 修复审查检出的关光门禁、跨机能力残留、掉线误判与前端急停通道缺陷（2026-12-11）

- **现象**：握手在 `$$` 之后收到 `ALARM:` 时 `laser_off` 被拒、M5 不发；连接 B 机（延迟握手）后未指定目标的预览仍用 A 机的行程与气泵；FluidNC Telnet 槽位占满或串口持久会话 EOF / 写失败时在线检测误判或漏判；前端表单选中的通道与真实连接不同时急停发错通道，点另一张通道卡会断开真实连接且失败后界面仍显示未连接；孪生页 WebGL 上下文丢失后空白、`MTPB` 栅格尺寸无上限、SSE `done` 后任务未结束时状态冻结。
- **根因与修复**：`laser_off` 仅在断连 / 丢失时拒绝，脏信道上改用 `send_laser_off_on_dirty_channel` 直写 `M5` / `S0` 并限时数够 `ok`，失败走 0x18 兜底，`unlock` 仍要求信道干净；`remembered_*` 只认当前连接目标的记录；Telnet 新开连接 EOF 视为占满（Busy）；串口持久会话 EOF / 写失败标记掉线；急停改为实时 `target_key` 优先、空串口返回 null；纯切换通道卡不再断开，失败或忙碌时恢复原连接状态；补 WebGL 上下文恢复、`MTPB` 栅格边长 / 像素数上限与 1-bit 掩码长度校验、SSE 兜底轮询。
- **验证**：新增 `laser_off` / `unlock` 脏信道、跨机记录隔离、Telnet 占满、串口 EOF / 写失败与前端急停目标、通道变化判定、`MTPB` 上限、上下文恢复、SSE 兜底单测；`node scripts/verify.mjs --finish` 在隔离 worktree 内验证。未接实体激光机实测。
- **关联**：`crates/laser-tools/src/lib.rs`（`send_laser_off_on_dirty_channel`）、`crates/laser-api/src/{connection,tests/system_routes}.rs`、`frontend/src/{main.jsx,globalEstop.js,deviceConnection.js,components/{JobProgressDock,TwinStage3D}.jsx,pages/TwinPage.jsx,twin/{stageVisuals,twinBundle}.js}`。

### 完成 P2 数字孪生规范二进制刀路协议、GPU Shader 渲染管线、零高频重渲回放与流式 SSE（2026-12-10）

- **现象**：2000×2000 光栅任务在 3D 数字孪生打开时需拉取 35.4 MB ASCII G-code，JS 主线程 3 遍正则拆出 229 万段对象（耗时 ~1.32 s、RSS 飙升至 2.14 GB、113.4 MB VBO），离线回放以 60 Hz 整页重渲 React 并每秒 30 次重绘上传 Canvas2D 烧灼贴图（倒拖 ~80 ms），静态机台达 ~236 Draw Calls，下发同步仍依赖 1 Hz HTTP 轮询。
- **根因与修复**：后端新增 4 字节对齐 `MTPB` v1 二进制刀路包（32 MiB 真 LRU 缓存与鉴权 `GET /api/twin/bundle`；光栅预览直写缓存，其余单遍编译且支持 300 DPI 无裂纹自底向上折叠，`uploads/` 严格 `no-store`，外部上传注释不写 `artifacts.layers`），新增独立 8 槽流式 SSE（`GET /v1/events?stream=1`，预留 4 回环槽、非法 `Origin` 403、1 s 空闲 FIN 回收）与 `runtime_settings_cache`；前端新增零正则 `parseGcodeCompact` + Web Worker、光栅 2 三角形 GPU 掩码与单缓冲矢量着色器、机台合批与 `InstancedMesh`（补 `dispose()` 与护罩棱线继承）、按需阴影、Ref 驱动 60 fps 回放与单调单步。默认同步落盘、G-code 逐字节格式与安全门禁不变。
- **验证**：补齐 `MTPB` 编码/300 DPI/自顶向下/G0 拆段、`/api/twin/bundle` 鉴权与 `no-store`、SSE 非法 `Origin` 与死连接回收、外部上传注释隔离、`InstancedMesh` 释放、护罩合并棱线与三态单步单测，三轮双轴审查清零；实测 2000² 孪生传输 35.4→0.56 MB（0.65 ms），解码+建图 1,323→3.94 ms（336×），端到端打开 291×，VBO 113.4→0.02 MB，RSS 2,140→69.6 MB（30.7×），100 次拖拽 0.06 ms，WebGL2 帧绘制调用降至 ~49.5 次；`node scripts/verify.mjs --finish` 全工作区验证、浏览器交互测试、回环 E2E 与本机桌面快更全部通过。未接实体激光机实测。
- **关联**：`crates/laser-core/src/gcode/{mod,raster,twin_bundle}.rs`、`crates/laser-runtime/src/settings_store.rs`、`crates/laser-api/{benches/api_pipeline_bench.rs,src/{lib,service,settings,server,send,twin_bundle_cache,routes/{workflow,system},generation/{draw,image_upload},tests/web}.rs}`、`frontend/{src/{api/client,threeDispose,twinState,twin/{twinBundle,gcodeWorker*,buildToolpathLines,buildMachineScene}}.js,src/{components/TwinStage3D,pages/TwinPage}.jsx,tests/{twinBundle,threeDispose,targetedFixes}.test.mjs}`、`scripts/bench-twin.mjs`、`docs/developer/api-contracts.md`。

### 收口 P0/P1 深度审查缺陷并补齐多图层直连 IR、上传单遍扫描、单次排版复用与 HTTP 零拷贝（2026-12-09）

- **现象**：P0/P1 合并审查检出 4 处规范安全隐患（单轴 `I`/`J` 整圆漏判、`TwinPage` 加载失败或抢占后仍切 `job`、`font` 缓存退化 FIFO 且损坏覆写残留旧项、HTTP 头跨块读绕过 64 KiB 上限），以及矢量规划 400 ms 挂钟非确定性截断、多图层与上传 G-code 重复文本扫描、文字外框切割 3 次排版、`ProcessTrace` 开启时双 JSON 解析、CORS 整包拷贝大响应体等遗留缺口。
- **根因与修复**：补单轴 `I`/`J` 整圆检测与无损极值凸包合并；`TwinPage` 仅在成功提交后切 `job`、`useWorkbenchAssets` 过期早退；字体缓存改 `AtomicU64` 真 LRU 并淘汰损坏项；封堵 HTTP 跨块 64 KiB 头绕过并引入 `RawHttpResponse` + `write_vectored` 消除 35 MB CORS 拷贝；`ProcessTrace` 复用单次 JSON 解析并无克隆外置附件；矢量规划改确定性评估预算 + AABB 剪枝/分桶去重，补齐双指针、AET 与可分离并行缩放/分层预览；多图层与矢量接通 `CompactLayerBody` 直连 IR；上传 G-code 与门禁改固件同口径零分配词法器与单遍分析；文字外框切割改 `generate_with_border_cut` 单次排版复用与 `FlatGrid` 光栅化。逐字节格式与安全门禁不变。
- **验证**：补齐单轴整圆、字体真 LRU、跨块 64 KiB 头、`write_vectored`（含部分写/`EINTR`/CORS/Keep-Alive）、`ProcessTrace` 三图层直连 IR、共线与 >256 顶点多图层凸包、固件词法防绕过差分、`G4 S` 停顿、确定性规划、AET `hatch`、可分离 `resize_area`、`generate_with_border_cut` 及前端竞态单测，三轮双轴审查清零；实测 `API R2` 2000² 预览 72.2 ms / 35.4 MB TCP+CORS 11.4 ms、`API Draw Vector` 7.95 ms、`Mixed 3-Layer` 16.74 ms、`Text+BorderCut` 均值 2.09 ms；`node scripts/verify.mjs --finish` 全部通过。未接实体激光机实测。
- **关联**：`crates/laser-core/{benches/pipeline_bench.rs,src/{engine,fill,font,image,vector_plan/{planner,scan,tests},gcode/{mod,estimate,framing,job,parse,preview,raster,writer,tests}}.rs}`、`crates/laser-api/{benches/api_pipeline_bench.rs,src/{http,server,routes,routes/workflow,process_trace,registration,send,generation/{draw,draw_layers,image_upload,options,text},tests/{preview,web}}.rs}`、`frontend/{src/{pages/TwinPage.jsx,components/workbench/useWorkbenchAssets.js},tests/targetedFixes.test.mjs}`、`docs/developer/api-contracts.md`。

### 完成 P1 核心引擎多核扁平化、零文本重解析与硬件 SHA-256 加速（2026-12-09）

- **现象**：大图光栅与复杂矢量链路存在单核串行、锯齿二维数组分配、百万行 `format!` 堆拼接后重复解析 3 遍（工时/凸包/行程）、软件 SHA-256 限速，以及描摹 `HashSet`、全边扫描填充和无剪枝路径排序瓶颈，导致 2000×2000 光栅后端耗 ~702 ms、12 并发吞吐仅 30 req/s。
- **根因与修复**：`laser-core` 引入 `FlatGrid` 扁平网格与 `rayon` 数据并行，实现零 `unsafe`/无自旋数学无死锁斜切块波前并行抖动、`raster_plan_flat` 跳过无用正交扫描、定点字节并行逐字节等价 G-code 写出、1-bit Gray1 PNG 预览编码，以及直连 `PreparedScanline` 的精确工时/O(H) 凸包/行程包络分析（免 3 次文本重解析）；文本解析/凸包/多图层与轮廓预览改零分配与并行，描摹改为扁平整数边环并行简化，扫描填充改稳定 AET，路径优化改保守 AABB+`hypot` 剪枝；`laser-device`/`laser-api` 复用工作区 `ring` 硬件指令与流式分块计算 SHA-256（零新增构建依赖）。G-code 逐字节格式与安全门禁不变。
- **验证**：新增逐字节定点写出、直连 IR 分析（含 `overscan=0`、多遍、折返截断、零位移段、半偶数舍入）、1-bit PNG 往返、12 线程无死锁波前抖动、AET、AABB 剪枝、扁平描摹与 `ring` 流式 SHA-256 差分单测；实测 2000² 光栅 702.4→48.4 ms（14.5×，写出+分析 601.9→11.3 ms 提 53.4×）、1000² API 预览 218.8→26.0 ms、12 并发 30.1→191.2 req/s、BMP 描摹 18.7×、扫描填充 14.0×、路径优化 14.4×；`node scripts/verify.mjs --finish` 全工作区验证通过。未接实体激光机实测。
- **关联**：`Cargo.toml`、`crates/laser-core/src/{raster,image,image_job,trace,path_opt,vector_plan/scan,gcode/{mod,raster,writer,parse,framing,job,preview,tests}}.rs`、`crates/laser-device/src/preflight.rs`、`crates/laser-api/src/{lib,auth,send,workflow,routes/system,material_lab/preview,material_lab_patterns,generation/{mod,options,image_upload,draw,draw_layers,text}}.rs`。

### 固化核心链路性能基准并完成 P0 冗余消除：字体缓存、零多余解码、工作台 G-code 按需懒加载与孪生防双解析/防 OOM（2026-12-09）

- **现象**：文字生成每次重复读盘 20~40 MB 系统 CJK 字体；画板纯矢量/多图层预览重复解析大请求并无用解码 PNG、回传并落库数 MB `scene_json`；图片描边空跑光栅抖动、原图快照重复 PNG 编码、过程记录在 HTTP 线程同步读盘几十 MB 附件；工作台每次预览静默拉取整份 `.gcode` 多次拆行，数字孪生切任务触发双解析且大幅面（>384 mm）烧灼画布突破 1536 px 封顶暴涨内存。
- **根因与修复**：固化 `pipeline_bench`、`api_pipeline_bench` 与 `bench-twin.mjs` 三套标准基准；后端新增受 128 MiB/16 项预算约束的合法字体缓存、消除 HTTP 与工作区参数大请求体重复解析/克隆（补齐连接别名、`try_reserve` 256 KiB 预留封顶与 `TCP_NODELAY`）、画板矢量与多图层仅读 PNG 头尺寸并剥离 `workflow.input` 内联大字段（采纳反馈从 `artifacts.scene_file` 严格回载）、图片描边跳过光栅抖动与原图 PNG 重编码、产物补 `gcode_lines`/`gcode_bytes`、`/preview` 仅对 `generated_assets/` 产物发 `immutable` 缓存头、`ProcessTrace::copy_file` 改后台流式拷贝；前端工作台按需懒加载 G-code 文本，`TwinPage` 原子提交消灭切任务双解析，`computeBurnCanvasSpec` 封顶 1536 px 并分离 `pxPerMmX/Y`。默认同步落盘、G-code 逐字节格式及安全门禁不变。
- **验证**：新增字体缓存、`ProcessTrace::copy_file`、预览产物字段/缓存头/`\u0066eedback_params` 转义拦截/画板反馈回载/跨机隔离及前端懒加载与窄条画布单测；基准实测 CJK 找字 5.05→0.03 ms（168×）、画板多图层 17.72→11.12 ms 且响应缩小 7.3×、矢量响应缩小 11.8×、文字+外框 20.26→12.41 ms；`node scripts/verify.mjs --finish` 全工作区验证通过。未接实体激光机实测。
- **关联**：`crates/laser-core/{benches/pipeline_bench.rs,src/{font,engine,image_job}.rs}`、`crates/laser-runtime/src/process_trace{,.rs,/directory.rs}`、`crates/laser-api/{benches/api_pipeline_bench.rs,src/{http,server,routes,routes/workflow,connection,feedback,process_trace,sketch,generation/{mod,image_upload,draw,draw_layers,text}}.rs}`、`frontend/src/{components/{ConsoleDrawer.jsx,TwinStage3D.jsx,workbench/{useWorkbenchAssets.js,WorkbenchMonitorCard.jsx}},pages/{HomePage.jsx,TwinPage.jsx},twin/buildMachineScene.js}`、`scripts/bench-twin.mjs`、`docs/developer/api-contracts.md`。

### 支持多设备同时保持长连接并实时同步单台激光机运行状态（2026-12-08）

- **现象**：多台电脑（如 1 台 USB 串口 + 多台 Wi-Fi）接入同一台 FluidNC 激光机时，工作台点完连接即断开通道、后台巡检也不透传控制器实时状态，导致一台设备开刻时其余旁观设备仍只显示静态已连接、看不见激光机正在干什么，且雕刻中途新设备接入下发 `$$`/`$CD` 会干扰运行或超出连接上限无明确提示。
- **根因与修复**：按融合技术书 r101：串口打开显式设 `.dtr_on_open(false)`，工作台连通后保留底层长连接会话并供本机发送、走边框、点射与安全动作（含旁观串口急停）借用与干净回收（被动关停不向旁观会话误发 `0x18`）；忙碌中途接入仅发单字节 `?` 置 `deferred_handshake: true`、待回到 `Idle` 自动补完 `$$`/`$CD`/`$I` 校验 `$32=1`，TCP 23 建连即 `EOF` 识别为 `controller_connection_limit` 提示“控制器连接数已满（1 串口 + 4 Wi-Fi）”；`moss-bg-guardian` 在长会话上按忙碌 450 ms / 空闲 1500 ms 轮询 `?` 并经 `/api/system/info` 下发 `laser_live_status`（未鉴权局域网脱敏为 `null`），前端同步更新顶栏胶囊、旁观实时浮层卡 `#job-external-live-card`、3D 孪生实时坐标及外部忙碌防撞按钮锁。既有发送确认、审批、SHA-256 与实时 `0x18` 门禁不变。
- **验证**：新增 `session_probe_handles_busy_controller_without_sequential_commands_and_detects_connection_limit`、`multi_device_persistent_sessions_sync_live_status_handle_busy_join_and_connection_limit` 与前端实时状态/防撞锁/急停兜底单测；`node scripts/verify.mjs --finish` 全部通过（130 项脚本单测、全工作区 Clippy 与单测、631 项前端单测、24/24 浏览器测试、41/41 回环 E2E 与本机快更通过）。未接多台实体电脑与真机并连实测。
- **关联**：`crates/laser-device/src/{transport,dry_run,protocol,connection,probe}.rs`、`crates/laser-tools/src/lib.rs`、`crates/laser-api/src/{service,guardian,connection,jobs,send,safe_action,time_calibration}.rs`、`crates/laser-host/src/lib.rs`、`frontend/src/{main.jsx,globalEstop.js,state/hardwareStatus.js,components/JobProgressDock.jsx,components/DeviceConnectionModal.jsx,pages/TwinPage.jsx}`、`docs/integration/revisions/fusion-technical-spec.md`（r101）。

### 新增后端独立守护线程 `moss-bg-guardian` 并收口断开连接隔离、忙碌未知态与语音体验即改即生效（2026-12-08）

- **现象**：激光机在线巡检原由前端 `15s` 网页定时器驱动，锁屏或窗口在后台时停跑且离线不保留掉线原因，断开连接后语音/MCP 仍回退记住连接、任务忙碌期顶栏仍报在线；同时空跑到点无留痕、审批过期占高频状态写锁、长时挂机不触发垃圾回收，且对话体验设置被改为需点保存生效、作业坞多任务滚动时急停可能滚出视野。
- **根因与修复**：按融合技术书 r99 / r100 新增按需唤醒守护线程 `moss-bg-guardian`（已连接空闲期每 10 秒后台巡检串口枚举与 Wi-Fi 双次只读确认，掉线经 `/api/system/info` 下发原因并移除前端定时器；托管空跑到期单次告警、审批纯后台到期审计与每 6 小时/本地跨天无锁孤儿回收）；`laser_connected=false` 时拦截非工作台自动发起方回退记住连接（桌面手动发送与既有门禁不变），忙碌期顶栏展示“状态未知”，发送真实连通后由后端同步在线态，恢复 `ExperienceGroup` 即改即生效并固定作业坞每项急停按钮可见。
- **验证**：新增 `background_guardian_auto_detects_disconnects_and_tolerates_single_tcp_blip`、`background_guardian_expires_approvals_and_runs_idle_maintenance_safely`、断开后语音/MCP 隔离单测、`DraftNumberInput` 单测及作业坞急停可见浏览器测试；`node scripts/verify.mjs --finish` 全部通过（629 项前端单测、24 项浏览器测试、回环 E2E 与本机快更通过）。未接实体激光机实测拔线。
- **关联**：`crates/laser-api/src/{guardian.rs,connection.rs,service.rs,server.rs,send.rs,safe_action.rs,routes/device.rs,routes/system.rs}`、`crates/laser-device/src/dry_run.rs`、`crates/laser-runtime/src/{retention.rs,db/approvals.rs,db/maintenance.rs}`、`frontend/src/{main.jsx,deviceConnection.js,useAlerts.js,state/hardwareStatus.js,components/voice-builtin/ExperienceGroup.jsx}`、`docs/integration/revisions/fusion-technical-spec.md`（r99、r100）。

### 全站界面体验与性能治理：防串台丢草稿、拉齐工作台与画板交互并消除语音/孪生高频无效重绘（2026-12-07）

- **现象**：标定向导换材料残留未存输入可能串写；语音中心收起分组或切标签会卸载丢草稿，对话 140 ms 轮询与眼球移动带动隐藏标签重算；工作台字高与实验室数字框退格回弹 `0`、实时调参失败无提示，画板缺现场移头、实时调参、底栏走边框与底图清理；孪生页遥测模式底栏仍显示推演倒计时且露 `JobWorker` 术语，临时配对码过期不隐藏，关闭确认框回车误触取消。
- **根因与修复**：新增 `DraftNumberInput` 保留编辑期字符串草稿，覆盖字高、材料参数、标定矩阵与孪生起点；`CalibrationWizard` 换料重置草稿并收紧过扫描渲染条件；画板 `DrawSendCard` 复用十字方向键 `WorkbenchHeadJogPanel` 与就地报错 `LiveOverrideBar`，底栏补「先走边框」，垫入参考底图自动替换旧图并可一键移除，画板与实验室下发成功同步连通态；孪生页按模式切换底栏控制、捕获指针防断触、按需排帧并自适应矮屏高度，相机页去重 `frameMeta` 空转重绘；语音中心冻结非激活标签、`VoiceGroup` 切标签与收起保活（`official-jev` 与 USB 配网保留收起卸载清明文凭据）、`MossVoiceTwin` 直写 CSS 变量、按链路与可见性门控轮询、统一 `ExperienceGroup` 保存并清理内部术语；补齐配对码到期隐藏、`SendOverlay` 焦点环与 `CloseConfirmModal` 默认焦点。硬件安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（130 项脚本单测、全工作区 Clippy 与单测、前端 ESLint 零告警、627 项前端单测、生产构建、24 项 Playwright 浏览器交互测试、41 项回环 E2E 测试及本机桌面程序快更全部通过）。未连接实体激光机与小智硬件实测。
- **关联**：`frontend/src/components/{DraftNumberInput.jsx,CalibrationWizard.jsx,VoiceLayout.jsx,MossVoiceTwin.jsx,SendOverlay.jsx,CloseConfirmModal.jsx,PhoneLinkSection.jsx,JobProgressDock.jsx}`、`frontend/src/components/{workbench/WorkbenchHeadJogPanel.jsx,workbench/WorkbenchMonitorCard.jsx,draw/DrawSendCard.jsx}`、`frontend/src/pages/{HomePage.jsx,DrawPage.jsx,MaterialLabPage.jsx,TwinPage.jsx,CameraPage.jsx,VoicePage.jsx}`、`docs/developer/frontend-behavior.md`。

### 修复 Windows 桌面端点击关闭窗口选“完全退出程序”误报“退出程序只能在 MOSS 主窗口操作”（2026-12-07）

- **现象**：Windows WebView2 主窗口在浏览器后退（如鼠标侧键 / `Alt+Left`）回到初始打包页 `http://tauri.localhost/` 或冷启动导航竞态下，界面因跨域白名单仍正常显示，但点右上角 `×` 选「完全退出程序 / 最小化到托盘」报“关闭操作失败：退出程序只能在 MOSS 主窗口操作”，且后端启动失败页点 `×` 无法关窗。
- **根因与修复**：Tauri 先按 `tauri.conf.json` 加载本地打包源再在 `setup` 中 `navigate` 到 `http://127.0.0.1:<端口>/`，使 `http://tauri.localhost/` 留在 WebView2 历史栈第 0 项；现桌面端新增 `on_page_load` 对落回打包源的 `main` 窗口用 `location.replace` 原地覆盖切回同源后端，`minimize_to_tray` 与 `exit_application` 改用 `require_window_lifecycle_access`（同时接受 `main` 窗口的本进程回环后端来源与本地打包源，继续拒绝非 `main` 窗口与其他本机端口，`get_desktop_session` 及数据/语音特权命令门禁不变），并在后端未就绪时放行 `CloseRequested` 直接收尾关窗。
- **验证**：更新 `main_window_commands_pin_backend_origin` 并新增 `window_lifecycle_accepts_main_bundled_or_backend_origin_only` 单测覆盖回环源、打包源、后端未启动及非主窗口/异端口拦截；`moss-desktop` Clippy 与单测、`voicePrivacyAcl.test.mjs` 及仓库静态门禁通过。待同步到 Windows 实机复核窗口关闭退出。
- **关联**：`apps/desktop/src-tauri/src/lib.rs`（`is_trusted_window_lifecycle`、`require_window_lifecycle_access`、`on_page_load`、`CloseRequested`）、`docs/developer/safety.md`（§4.5）。

### 通信链路支持双配置单活连接/断开与掉线检测，未连接点击真机空跑开关即时提示并可就地连接（2026-12-07）

- **现象**：通信链路只有“握手探测”按钮与“未探测 / 握手通过”文案，缺少明确的连接/断开入口且拔线或关机后仍显示在线，串口与 Wi-Fi 两路配置也无法同时查看优先级；未连接激光机时点击语音中心「允许 AI 真机空跑测试（不出光、限速）」开关显示为手型光标却无任何响应或提示。
- **根因与修复**：按融合技术书 r98：连接面板改为「USB 串口（优先推荐）」与「Wi-Fi 网络（免插线）」双卡并列展示已存参数、单活互斥连接（主按钮改为「连接设备 / 重新检测」与「断开连接」），工作台通信链路卡新增一键「连接 / 断开」；后端 `/api/connection/check` 默认 `auto_fallback` 由 `true` 收紧为 `false` 防网络失败误开串口触发 DTR 重启，新增 `POST /api/connection/disconnect`（忙碌 409 拦截）、`POST /api/connection/presence` 空闲掉线巡检（串口仅查系统枚举列表零打开端口，网络短超时只读查状态）及 `/api/system/info` 的 `laser_connected` 同步；补齐 `.voice-check` 禁用灰态与点击穿透，未连接点空跑开关立即弹窗引导「去连接设备」，并在测试卡旁补上就地「连接设备」按钮。既有发送、审批与急停门禁不变。
- **验证**：新增后端单测 `connection_disconnect_presence_and_single_channel_probe_guards`（单通道防误退串口、忙碌拒断、串口拔线与网络关机检测、未鉴权脱敏）与前端 `dualChannelCardsView` / 断开 / 巡检单测，更新语音中心与易用性浏览器测试覆盖未连接点空跑开关直达连接面板及双通道单活连接；`verify.mjs --finish` 通过。未连接实体激光机验证物理拔线。
- **关联**：`crates/laser-api/src/{connection.rs,service.rs,routes/device.rs,routes/system.rs}`、`frontend/src/{deviceConnection.js,main.jsx,state/hardwareStatus.js}`、`frontend/src/components/{DeviceConnectionModal.jsx,LaserBenchSection.jsx,workbench/WorkbenchLinkCard.jsx}`、`docs/integration/revisions/fusion-technical-spec.md`（r98）。

### 急停与退出补修：急停后任何启动中的任务都不会再发出指令，真正的 M3 超速才拦下（2026-12-07）

- **现象**：上一条修复让急停写出 `0x18` 后等待复位横幅再断开，但退出时逐台“写 → 等”导致后续机器晚收到 `0x18`，运行中退出仍可能丢 `0x18`，同一机器的第二次急停可能排在等待之后；为了不阻塞急停改成另开连接后，正在启动的发送在急停后仍可能解锁并开始加工，串口下还会因端口占用报急停未发出。上传的 M3 恒功率文件速度高于固件上限时固件静默降速，单位长度能量成倍增加。L1 只读核对脚本把握手超时误判为设备占用（另一会话提交 ffeefd4，此前缺记录）。
- **根因与修复**：退出时先给所有目标写完 `0x18` 再统一等待并短停顿；每台机器新增急停计数，急停先递增再发 `0x18`，所有启动路径在登记、`$X`、`$SD/Run`、回零、点动与第一行前复核，变化即中止；串口改为限时借用持有方连接，超时明确报失败；急停后在顺序写入锁内补发一次 `0x18`，漏过的一行之后必跟复位；目标写法统一规范化；横幅等待按截止时间计、最少保持约 100 ms，对端关闭按连接丢失处理并提示“0x18 可能未送达，请按实体急停”。按 r97，只有真正 M3 刀路按分轴速度超过固件读回上限才拦下并提示重新导出，MOSS 生成的雕刻与切割层（M4）只提示用时变长。`speed_map` 显示去引号。
- **验证**：新增只靠急停计数才能拦住的并发急停、回零 / 走边框 / SD 离线 / 退出 / 串口超时路径、补发 `0x18`、大小写别名、对端关闭提示、真 M3 分轴超速等测试；`laser-api` 321、`laser-device` 106、`laser-tools` 9 项通过，`verify.mjs --finish` 通过。主机名与 IP 互为别名不在范围。2026-12-07 实机（XBoard E1.0 / FluidNC v4.1.1，Wi-Fi）空跑复测通过：空闲急停与软复位后立即重连一次握手成功；运行中急停 1 ms 截停、未解锁前新任务被预检拦下；发送启动期并发急停中止启动且零运动指令；运行中退出 MOSS 372 ms 完成 `0x18` 下发，控制器停在报警态、缓冲排空、功率为 0。未出光。
- **关联**：`laser-api::{jobs, safe_action, send, generation::options}`、`laser-device::{connection, transport, protocol}`、`laser-tools`、`scripts/laser-bench/laser-readonly-check.mjs`、`docs/developer/safety.md`。
### 修复 FluidNC 网络取消与短连接急停过早断连丢失 `0x18` 复位及 L2 脚本漏读记住连接（2026-12-07）

- **现象**：FluidNC 经 Wi-Fi Telnet 加工中途取消或无在途任务执行短连接急停/软复位后，若连接数毫秒内关闭会导致 `0x18` 丢失、后续新连接 `$$` 握手超时；多串口机器不传连接参数运行 `laser-dryrun-bench.mjs` 会忽略已记住连接，且 Windows 下 `laser-tools` 因非 Windows 辅助函数报 `dead_code` 阻断工作区 Clippy。
- **根因与修复**：FluidNC 在 `Hold:0` 满单槽 `cmd_queue` 时 `pollChannels(nullptr)` 每 50 ms 才轮询一次实时字节；现 `DeviceConnection::cancel_with_sd_monitoring` 与 `laser-tools` 短连接 `emergency_stop`/`soft_reset` 写出 `0x18` 后均有界等待（250 ms）复位横幅回包再释放连接，不覆盖复位前 `Hold:0|Ln` 断点报告。`laser-dryrun-bench.mjs` 解构 `readRuntimeSettings(...).data`，`run_status_with_timeout` 补齐 `#[cfg(not(target_os = "windows"))]`。
- **验证**：新增 `laser-device` 与 `laser-tools` 回环 TCP 60 ms 节流复位重连单测及 L2 记住串口脱敏单测；工作区 Clippy、单测与 FluidNC v4.1.1 真机空跑核验通过。
- **关联**：`crates/laser-device/src/connection.rs`（`await_transport_post_reset_banner`）、`crates/laser-tools/src/lib.rs`、`crates/laser-api/src/{jobs.rs,safe_action.rs,send.rs}`、`scripts/laser-bench/laser-dryrun-bench.mjs`、`docs/developer/safety.md`。

### 多图层任务在预览、发送确认、审批、作业坞与孪生页逐层显示，断线后提示手动关闭气泵（2026-12-07）

- **现象**：多图层与气泵已能生成和发送，但预览、确认框、审批卡与作业坞只显示单一刻法，看不出哪层切割、哪层开气泵；断线等情况下软件关不了气泵，也没有提醒。
- **根因与修复**：按 r95 / r96 第 4 步：画板用合成预览（灰色位图、蓝色雕刻线、红色切割线）并附图例；发送确认框、审批卡、AI 预览卡逐层列出刻法、功率 %、速度、遍数与气泵（开 M8 / 开 M7 / 关），切割层醒目，确认框回车不触发发送、仍须点击确认；上传 G-code 含气泵指令而固件未报告时显示提示；作业坞与孪生页显示当前层与气泵状态；断线、结果未知或兜底急停失败后显示“请手动关闭气泵”的需处理提示，点「我已关闭气泵」经后端确认后才清除（只清除提示，不操作设备）。
- **验证**：新增 `layeredPreviewAndAir.test.mjs` 与 `layered-s4.browser.mjs`（逐层显示、确认框不可回车确认、审批卡逐层、手动关气泵提示与确认），作业坞、AI 预览、醒目提示、孪生页浏览器测试通过；`verify.mjs --finish` 通过。未实机验证。
- **关联**：`SendConfirmDialog.jsx`、`PreviewImage.jsx`、`JobSummaryCard.jsx`、`ApprovalCenter.jsx`、`AiPreviewCenter.jsx`、`approvalState.js`、`JobProgressDock.jsx`、`jobProgressState.js`、`TwinPage.jsx`、`alertsState.js`。

### 创作画板新增图层面板：选中元素放入图片雕刻 / 矢量雕刻 / 切割，一次下发先雕后切（2026-12-07）

- **现象**：后端已能合成多图层任务，但画板没有入口，用户仍只能整张画布用一种刻法。
- **根因与修复**：按 r95 / r96 第 3 步：画板生成参数区新增图层面板（`DrawLayersPanel.jsx`、`drawLayers.js`），固定“图片雕刻 / 矢量雕刻 / 切割”三行，各自功率、速度、遍数与气泵开关；选中元素后放入对应图层，位图只能进图片层，不可放时按钮禁用并说明原因；归属随画布保存，删除元素时同步移出；未归层元素提示不会雕刻。没有元素归层时仍走原单一刻法、不带 `layers`。气泵开关按设备读回的三态能力启用，没有或未知时禁用并写明原因；空跑确认文案注明气泵照常开关。
- **验证**：新增 `drawLayers.test.mjs`（请求构造、位图归层、气泵可用性）与 `draw-layers.browser.mjs`（归层、请求体、气泵禁用原因、删除移出）；`verify.mjs --finish` 通过。未实机雕刻。
- **关联**：`DrawLayersPanel.jsx`、`drawLayers.js`、`DrawPage.jsx`、`useDrawBoardIO.js`、`drawScenePersist.js`、`deviceConnection.js`、`drawConnection.js`、`laserBenchPrompt.js`。

### 画板多图层任务支持气泵 M7/M8/M9，能否开启完全以固件读回为准（2026-12-07）

- **现象**：固件读回的气泵只是一个是/否，分不清“没有”和“读不到”，也不知道接在 M7 还是 M8；刀路从不输出气泵指令，切割没法自动开气泵防烧焦。
- **根因与修复**：按 r95 / r96 第 2 步：`laser-device` 只认 `coolant:` 段的 `flood_pin`（M8）/ `mist_pin`（M7），能力分为有 / 明确没有 / 未知三态，握手、连接检查与发送前实时读一致；画板图层可开气泵（默认切割开、雕刻关），只有固件报告有气泵才允许，生成时预检、发送预检在行程复核后按当场握手再复核；每层出光前开、层后 M9，只有用到气泵时才写头尾 M9；续雕在气泵层补发开气泵；走边框与点射永不输出 M7/M8；空跑照常开关；审批签名覆盖气泵。用户上传的 G-code 里的 M7/M8 照旧放行，只给出提示。气泵扫描与续雕模态按固件规则去掉空白再分词，括号未配对或嵌套的行被拒；急停仍只走实时 `0x18`，FluidNC 软复位是否立即关气泵待实机核对。
- **验证**：新增能力三态解析、显式开启被拒与缺省关闭、M7/M8/M9 位置与头尾、只在用气泵时写 M9、续雕补发、走边框不出气泵、空跑保留、发送前能力变化拒发、`M0 8` 等写法识别、上传文件放行带提示等测试，FakeGrbl E2E 断言气泵指令顺序；`verify.mjs --finish` 通过。2026-12-07 实机（FluidNC，气泵引脚 `NO_PIN`）核验：能力识别为没有气泵，图层显式开气泵被拒，上传含 M8 的 G-code 放行并附提示；未接实体气泵，气泵继电器开关与软复位断电未实测。
- **关联**：`laser-device::{protocol, connection}`、`laser-contracts`、`laser-core::gcode::job`、`laser-api::{send, resume, safe_action, approval, jobs, generation::draw_layers, routes::system}`、`docs/developer/safety.md`。

### 创作画板后端支持多图层单任务：图片雕刻、矢量雕刻、切割合成一份 G-code（2026-12-07）

- **现象**：画板整张画布只能用一种刻法和一组功率速度，做“里面浅雕、外圈切透”的木牌要分两次下发；插入图片后矢量切割直接报错、矢量雕刻把矢量线降级成光栅。
- **根因与修复**：按 r95 第 1 步：`laser-core` 写出器拆成头、程序体、尾，新增 `write_layered_job` 按“图片 → 矢量雕刻 → 切割（先内后外）”合成，整份文件只有一行 `G92` 和一个 `M2`，层内按遍数重复不回原点；`/api/draw/preview` 新增可选 `layers`（显式元素归层，位图只进图片层，每层功率、速度、遍数沿用现有范围），图文按同一排版对齐，结果新增 `artifacts.layers` 逐层摘要；文件只写一次、只算一次 SHA-256，刀路门禁不变。不带 `layers` 的旧请求输出逐字节不变。画板请求体上限提高到 20 MiB 以容纳图片层。气泵与图层界面在后续步骤开放。
- **验证**：新增单一 `G92` / `M2`、层顺序、逐层功率与进给、遍数、光栅偏移对齐、走边框不出冷却与功率、旧请求金样与 SHA-256 不变、物理文件 SHA 与行区间对账及篡改拦截等测试；`laser-core` 145、`laser-api` 302 项通过，`verify.mjs --finish` 通过。未实机雕刻切割。
- **关联**：`laser-core::gcode::{job::write_layered_job, writer, raster, preview::preview_layered_rgba}`、`laser-api::generation::{draw, draw_layers}`、`sketch::partition_explicit_layers`、`feedback::apply_layer_param_overrides`、`routes/workflow.rs`。
