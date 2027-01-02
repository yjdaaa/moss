# 前端路由、外壳、存储键、设计令牌与手机布局行为契约

> 所属总索引：[`frontend-behavior.md`](../frontend-behavior.md)（本文件保留原 `§1`、`§5`、`§13`、`§14` 编号；对应 `frontend/src/main.jsx`、`app/`、`features/camera/`、`shared/lib/`）。

## 1. 路由与 API 基址

| 路径 | 页面 | 主要调用 |
| --- | --- | --- |
| `/` | `HomePageV3`、`MakeSheet` | 见下方「`/`」详述。旧书签 `/?p=workbench` 替换为首页，附带 `tool=text`、`image`、`gcode` 时分别打开写字、照片、文件弹层。 |
| `/device/laser` | `LaserPage` | `/api/connection/check`、`/api/connection/disconnect`、`/api/device/link-check`、`/api/device/framing`。子路径 `jog` 打开移动弹层（`/api/safe-action`），`fix` 进入校准。 |
| `/draw` | `DrawPage` | `/api/draw/preview`、`/api/draw/state`、`/api/draw/local-op`、`/api/draw/ai-*`（`ai-settings` / `ai-generate` / `ai-edit` / `ai-parse-instruction` / `ai-cancel`）、`/api/ai/providers*`、`/api/ai/slots*`、`/api/ui/material-recommendation`（带 `target` 及图片层 `purpose=photo`）、`/api/upload/raw`（≥ 128 KiB 的导图，`purpose=draw`）、`/api/connection/check`、`/api/device/framing`、`/api/workflow` |
| `/material-lab` | `MaterialsPage`、`MaterialDetailPage`、`FineCalibrationPage`、`TestBurnSheet` | `/v1/material-lab/bootstrap`（首屏一次）、`/api/material-lab/manage` / `recent` / `export` / `preview` / `send` / `status` / `select-cell`（支持 `save_to` 与 `target`）、`GET` / `POST /api/machines`（读写激光器类型及机器实测材料参数 `set_material_params` / `clear_material_params`） |
| `/device/twin`、`/twin` | `TwinSheet`（设备页或首页上方） | `/api/twin/bundle`、`/v1/events?stream=1`、`/api/workflow`（`recent` / `status`）、`/preview`、`/api/connection/check`、`/api/safe-action`（`status` / `emergency_stop`） |
| `/settings/advanced`（兼容 `/ai`） | `SettingsHome`、`AiCenterPage` | 见下方「`/ai`」详述 |
| `/device/camera`（兼容 `/camera`） | `CameraPage`（桌面端、已配对远程端与本机安全浏览器；独立 Android 隐藏） | 见下方「`/camera`」详述 |
| `/voice` | `VoicePage`（仅桌面端） | 见第 9 节 |

- **`/`（主要调用）**：
  - `/api/ui/runtime-config`、`/api/ui/serial-ports`、`POST /api/ui/discover-controllers`、`/api/ui/material-options`、`/api/ui/material-recommendation`（带 `target` 及图片光栅 `purpose=photo`）、`GET` / `POST /api/machines`（读当前机器名册与 `set_material_params`）、`/api/material-lab/export`（调整库内参数时读取各厚度既有配置）、`/api/connection/check`、`/api/text-task/generate`、`/api/upload`、`/api/upload/raw`（图片与 G-code 原始二进制上传）、`/api/workflow`、`/api/safe-action`（急停 `emergency_stop`、现场移头 `relative_move`、设为工作原点 `set_origin`、解锁 `unlock`）、`/api/system/info`
- **`/ai`（主要调用）**：
  - `GET` / `POST /api/device/link-check`、`GET` / `POST /api/machines`、`/api/upload`（或 `/api/upload/raw`）、`GET /api/material-lab/calibrations`、`POST /api/material-lab/status` / `read-card` / `select-cell`、`/preview`、`/api/system/info`、`/api/settings`（空跑开关与限速）、`POST /api/workflow {action:"recent"}`（AI 任务记录）；
  - 桌面端另读 `GET /v1/approvals?status=all`（只读审批记录），桌面端且为内置语音链路时另经 Tauri 命令 `voice_status`、`voice_builtin_status`、`voice_local_save`、`voice_device_request`、`voice_bench_recordings_manage`、`voice_chat_log_stats`（见第 12 节）
- **`/camera`（主要调用）**：
  - `CameraPage` 顶部画面区与下方设置分组拆为两块并留出间隔（手机端顶栏已展示标题，页内不重复大标题；平板端来源切换卡采用三列等宽排布）。无画面时以点阵底与居中主按钮（「打开摄像头」/「连接」/「抓拍」）呈现，不显示不可用的辅助线、缩放、保存图片、放进画板和清空按钮；有画面后在画面底部展示完整操作条。来源状态统一只在来源卡展示，不在其他位置重复；来源设置、镜像/旋转 180° 与小智访问统一使用 `ui/` 控件。切源、离页和收进托盘仍按原规则释放画面。
  - 给小智看仅能选外接摄像头或已保存的网络摄像头，电脑内置摄像头不可授权。可在外接摄像头缺席时先选用，原设备插回后按原绑定恢复，更换设备仍需用户确认。
  - 支持「本机摄像头（`#camera-source-usb`）」、「网络摄像头（`#camera-source-mjpeg`）」与「小智抓拍（`#camera-source-xiaozhi`）」三视频源（符合 WAI-ARIA Tabs 键盘语义；仅 1 源可用时省略切换条直出面板），切源偏好存 `moss_camera_source_v1`、各源镜像/旋转 180° 分开存 `moss_camera_view_prefs_v2`（兼容迁移旧 `moss_camera_view_prefs`）、USB 镜头/分辨率/帧率偏好存 `moss_camera_usb_prefs_v1`（绝不存手机分享开关）。
  - ① **本机 USB 实时预览（`useUsbCamera.js` / `cameraFrame.js`）**：按用户可选分辨率（`640×480` / 默认 `1280×720` / `1920×1080`）与帧率（`15` / 默认 `30` FPS，均用 `ideal` 兼容廉价摄像头降级）经 `getUserMedia` 本地直出，不走后端；进页不自动开启摄像头，切入 USB 标签或插拔设备时主动只读枚举设备列表（不弹权限框，代次锁防陈旧覆盖），记住持久 `deviceId` 绝不用序号绑定；
  - 打开后若轨道 `getCapabilities()` 支持 `"manual"` 对焦/曝光则按需用 `Chip` 展示「锁定对焦 / 锁定曝光」开关；桌面端通过 `isTauriHost()` 检测宿主并先确认 Tauri 托盘隐藏监听注册成功再允许采集（缺失或失败一律报错阻断），宿主 `hide_main_window` 先切后端 MJPEG 流再发 `moss:window-hidden` 再隐藏（发事件失败保持窗口可见）；
  - 切设备先停旧流，设备拔出保留禁用占位不静默回退内置镜头、重插恢复，且 `requestVideoFrameCallback` 持续 3 秒无新帧时清空 FPS 并提示「画面已停住，请重新点击「打开摄像头」」（恢复出帧自动消除），打开中断等错误提示统一使用「打开摄像头」；切源、离开页、`visibilitychange`/`pagehide` 及 `moss:window-hidden` 立即释放全部视频轨；macOS `Info.plist` 声明 `NSCameraUsageDescription`；
  - ② **网络摄像头 MJPEG 代理流（`cameraApi.js` / `useMjpegCamera.js`）**：桌面主窗口在「视频流地址」输入框配置同局域网 IPv4 地址（提供 IP Webcam `:8080/video` / `:8080/videofeed`、ESP32-CAM `:81/stream`、iOS `:8080/live` 一键模板，支持保留已填完整 URL 或裸 IPv4 / `IPv4:port`（空白填 `<device-ip>` 并自动选中占位），地址或凭据未保存时额外提供一键「保存并连接」（先串行保存再建连）；与可选 HTTPS Basic Auth（不回显密码，改地址自动清空表单凭据并复位分享勾选，凭据损坏态显示显式「重新填写凭据 / 改用匿名保存」恢复操作）；进页绝不自动连摄像头；
  - 点击「连接」消费一次性会话并**立即消耗复位**「本次允许已配对手机观看」勾选（`shareLan` 仅限本次，绝不跨连接延续），前端经 `O(n)` 流式帧解包器读取后端 `[4B BE 长度][JPEG]` 并直到首个有效帧真实绘制到 `#camera-mjpeg-canvas` 才进入 `live`（10 秒首绘超时、连续 5 帧解码失败停流报错）；提供可选「掉线自动重连」（默认关、不落盘，仅曾连上后异常断流时按 2s/4s/8s 最多重试 3 次，且强制 `share_lan: false`）；已配对远程/手机端（`isReadOnlyReferenceClient()`）仅显示只读「电脑分享画面」面板（不显示地址与凭据，只调 `GET /api/camera/mjpeg/stream`）；
  - 切源、切后台、`pagehide`、`moss:window-hidden` 或卸载立即中止并发送 `POST /api/camera/mjpeg/stop`（非主动中断时读取可选 `last_error` 展示真实断流原因，且首帧/建连超时提示 ESP32-CAM 单观看端限制）；
  - ③ **小智抓拍**：经 Tauri 命令 `voice_builtin_status`、`voice_builtin_start`、`voice_device_request`（`capture_photo` / `camera_frame` / `clear_camera_frame`）与 `save_export_file`，等待回传期间主按钮改为可点的「取消等待」（作废本地序号并调 `clear_camera_frame` 清票据与旧缓存帧）；切至本机或网络摄像头源时摄像头页不再轮询小智状态与帧；官方小智链路下展示 `#camera-official-banner`、立即清空本地缓存画面并停止 `camera_frame` 轮询；
  - ④ **共用工具栏与导出/垫图**：三源独立记忆镜像/旋转 180°、预览层支持辅助线（关 / 十字线 / 九宫格，仅叠加显示）与 1×～4× 滚轮/按钮缩放拖拽（双击重置，不影响导出与垫图）、导出按钮三源统一叫「保存图片」输出真实 PNG 字节（`exportVideoFramePng` / `exportBlobFramePng` / `exportImageFramePng`），「垫入画板」时 MJPEG 直接透传原始 JPEG data URL、USB 改为异步 JPEG `toBlob`，均附带宽高且按当前机器有效幅面宽度（`maxWidthMm * 4`，缺省 480 px）落位、带防重入锁，本机 USB 与网络摄像头 MJPEG 帧均标记 `temporary: true` 仅留内存（不写入 `localStorage`、`/api/draw/state`、导出场景与预览 `scene_json`，排除出预览修订签名，且画板远端恢复到达时若已存在内存临时底图会自动过滤迟到的旧持久参考底图防叠加），小智参考底图保持既有持久化兼容（浏览器测试 `tests/camera.browser.mjs`，纯逻辑 `cameraState.js`）。给小智用哪些主机摄像头只在本页设置（n251，仅桌面主窗口，手机与远程页不显示）：「本机摄像头」「网络摄像头」里各有一个「允许小智用这个摄像头」开关，点了就存，打开前弹一个确认框；
  - USB 沿用本页选中的那台，按名字与后台设备对应，认不准让用户选，内置与虚拟摄像头拒绝。允许过任一主机摄像头后才显示「小智默认用哪个摄像头」与收起的「更多选项」（自动换下一个及顺序、哪些小智可以用）。没有看图模型或看图工具被关掉时照样能允许，下面写明后端给的 `unavailable_reason`，缺模型时带「去选看图模型」。语音中心「视觉理解」只留一行「小智可用的摄像头」与跳转。

- 路由在 `main.jsx` 按 `pathname` 前缀切换，`popstate` 同步；`/ai`（左侧导航「AI 中心」，位于「数字孪生」之后、「摄像头」之前）在所有环境均显示与可访问，`/camera` 在桌面端（不区分内置语音或官方小智模式）、已配对远程/局域网客户端（只读观看桌面分享画面）及本机安全桌面浏览器（`cameraPageAvailable`，独立 Android 隐藏）显示与可进，`/voice` 只在桌面端（`isVoiceCenterAvailable`）可进，其他环境回到工作台。
- **路由规范化与手机顶栏返回层级（`app/routes.js`、`app/useAppRouter.js`）**：
  - `canonicalRoutePath` 对 `/material-lab` 保留可选 `thick` 厚度查询参数（`view=fix` 不带 `thick`），切换到另一种材料时导航至不含 `thick` 的目标材料 URL，避免带上旧材料厚度。
  - 小智子页的返回层级由 `features/voice/voiceRoutes.js::voiceParentSection` 单一定义，`routes.js::voiceParentOf` / `parentOf` 与 `VoicePage` 页内返回共用，供手机顶栏返回按钮、`goUp`、`back` 及安卓返回键使用：`/device/voice/who` 返回 `/device/voice/priv`（「记忆和隐私」）；`/device/voice/{music,docs,web,home}` 返回 `/device/voice/more`（「音乐、资料、联网、家居」）；`/device/voice/tools/strict`（「刻东西、查材料、看图」）返回 `/device/voice`（「小智」）；官方小智模式下 `/device/voice/model` 及其模型子页统一返回 `/device/voice`（「小智」），内置模式保持路径层级返回。
- **电脑端与平板左右两栏骨架**（2026-12-27，`ui/SplitLayout.jsx`、`app/SplitTabView.jsx`、`shared/lib/phoneLayout.js::useDesktopSplitLayout`）：电脑且视口宽 ≥ 900 px、横放平板以及竖放平板（短边 ≥ 600 px 且非手机横放）下，设备、设置、材料三个页签采用左右两栏（电脑总宽上限 1240 px，左栏 292 px、≤ 1120 px 缩至 232 px；竖放平板保留底部导航与顶栏页标题，左栏按视口平滑落在 196～232 px 且不重复渲染左侧大标题；左栏粘滞独立滚动且放在带 `key` 的右栏 `<main>` 之外，切换条目不重建并保留搜索词、焦点与滚动位置）。`/device`、`/settings`、`/material-lab` 在两栏下右栏直接呈现雕刻机、常用、首个材料（加载中展示 `Spinner`「正在读取材料库…」，读库失败展示「暂时读不到材料库」与调用 `retry` 的「重试」按钮且绝不渲染保存入口，空库展示添加引导），不改写地址历史；第二层隐藏返回链接改用 26 号右栏标题，第三层及以上保留右栏返回链接且左栏维持高亮；`/device/twin` 内嵌右栏并支持占满整宽切换；左栏支持 `ArrowUp/ArrowDown/Home/End` 键盘导航与 `aria-current="page"`。手机（含横屏手机）与电脑 `< 900` 窄窗口保持单列；回归见 `tests/split-layout.browser.mjs`、`tests/tablet-layout.browser.mjs`。
- **首页整页拖入文件**（2026-12-27，`app/useHomeFileDrop.js`、`app/HomeDropOverlay.jsx`、`app/homeDropState.js`、`engrave/makeFileRouter.js`、`apps/desktop/src-tauri/tauri.conf.json`）：
  - 桌面主窗口 `tauri.conf.json` 显式设 `dragDropEnabled: false` 关闭 Tauri 原生拖放截获，让 WebView 正常接收 HTML5 拖放（Android 继承该窗口配置且仅覆盖 CSP，移动端不启用拖放遮罩与提示）。
  - 仅桌面端、位于首页且无弹窗/抽屉/审批窗时接收文件拖放（忽略纯文字或页面元素拖动）；悬停期以浅色半透明遮罩与虚线框展示松手结果，只认浏览器明确给出的文件名或 MIME（拿不到类型时给通用文案不猜），经过子元素不闪，拖出窗口、按 `Escape`、窗口失焦或松手立即收起；层级低于 `#nav-estop`（`--m-z-toast`）且 `pointer-events: none`。
  - 松手复用 `makeFileRouter.js::classifyMakeFile` / `routeMakeFile` 分流：照片打开 `MakeSheet(tool="image")` 并传入 `incomingFile: { seq, file, mode: "image" }`；G 码（`.gcode`/`.nc`）打开 `MakeSheet(tool="file")` 并传入 `incomingFile: { seq, file, mode: "file" }`；SVG / DXF 仅在浏览器内存清洗并移交画板，绝不调用上传接口；多文件提示“一次请只放一个文件”，不支持格式列明支持的后缀；只打开预览，绝不自动开刻。
  - 有弹窗或在首页以外的页面时不接收，但阻止浏览器将整页跳成拖入的文件；画板（`/draw`）内 `.excalidraw` 区域放行 Excalidraw 自带拖放。
- **全部作品搜索与全局搜索**（2026-12-27，`features/home/WorksPage.jsx`、`shared/lib/searchHighlight.js`、`app/GlobalSearchModal.jsx`、`app/globalSearchIndex.js`、`app/useGlobalSearch.js`、`app/ShellChrome.jsx`）：
  - 全部作品页（`/?p=works`）按需调用 `useRecentWorks` 拉取接口上限 200 条（首页仍维持 50 条不拖慢首屏），达到上限时显示“只搜最近 200 件”；搜索框匹配名字与材料并与现有 4 个分类叠加，匹配字以 `<mark>` 高亮，提供清空按钮、实时件数与空态“清空搜索”，内层 `<input>` 去除重复焦点蓝框；非默认筛选与搜索词通过 `replaceState` 同步进 URL（`tab` / `q`）刷新可恢复，加载中、读取失败与空库时隐藏工具栏和计数，桌面搜索框与分段条等高对齐；未完成与取消作品角标统一为“没刻完”。
  - 全局搜索由 `Ctrl/⌘ + K` 或顶栏 `#nav-search`（桌面端带快捷键徽标，960 宽自动隐藏键帽，手机为 ≥44 px 图标按钮，横屏有任务在跑时让位给状态、停止与急停）打开；按需加载材料库与 200 条作品，分“作品 / 材料 / 页面和设置”三组（空词每组最多 3 条、检索每组最多 4 条），支持“木头 / 密钥 / 连不上”等常见同义词；支持 `↑/↓` 选、`Enter` 打开、`Esc` 关闭并还原触发前焦点，中文输入法组词态按回车不触发打开；焦点在输入框或已有其他弹窗/审批窗时快捷键不拦截、不盖住它们；浮层顶部让出 `--estop-safe-top`、层级低于 `#nav-estop` 且按下急停立即收起；作品仅回填预览、材料打开对应详情、页面和设置全部对应真实入口，绝不包含任何让机器动的操作。单测见 `tests/homeDrop.test.mjs`、`tests/globalSearch.test.mjs`，浏览器测试见 `tests/open-drop-search.browser.mjs`。
- 应用渲染前，Tauri 内嵌页通过 `get_backend_origin` 获取实际回环端口；获取失败显示错误与重试入口，不猜测 9666。
- `authSession.getApiBaseUrl` 先用 Tauri 宿主或连接电脑模式给出的后端地址（`backendOrigin`，与页面端口无关）；没有时，在 `127.0.0.1` 或 `localhost` 且非 Vite 端口（5173/5177/5178）时同源；独立 Vite 开发页使用默认 `http://127.0.0.1:9666`。
- 所有请求经 `apiFetch` 附加 Bearer token，收到 401 时派发 `laser-auth-required` 事件弹出配对窗口。
- 桌面端在渲染前还通过 `get_desktop_session` 取得桌面会话（`authSession.refreshDesktopSession`，只存内存，取不到不影响启动），`apiFetch` 与画板的请求只对本机相对路径附加 `X-Moss-Desktop-Session`；收到 403 `desktop_session_invalid` 时重新取会话并只重试一次，其他 403 不重试。浏览器与 Android 没有桌面会话。

## 5. `localStorage` 键

| 键 | 页面 | 内容 |
| --- | --- | --- |
| `laser-forge-conn-mode`、`laser-forge-serial-port`、`laser-forge-baud`、`laser-forge-host`、`laser-forge-telnet-port` | 全局（顶栏设备连接面板、主页、创作画板、材料实验室、数字孪生、AI 预览） | 唯一持久化的设备连接方式与参数（2026-11-23 r58 起全站统一读写单一存储源，`readUnifiedConnection` 按模式校验非空目标，旧工作台无模式残留串口不会遮蔽画板 `laserLab.*` 已存网络 IP，`writeUnifiedConnection` 先合并完整五项字段写入 `laser-forge-*` 再清理旧 `laserLab.*` 连接键并通过 `moss:device-connection` 事件跨页实时同步） |
| `laser-forge-mat`、`laser-forge-thick`、`laser-forge-text`、`laser-forge-font-size`、`laser-forge-text-style`、`laser-forge-last-sent-sha256` | 主页 | 文字任务表单、文字刻法（兼容旧值 `raster` 归一为 `fill`）与最近一次已下发刀路的物理 SHA-256（防原位重复烧穿提醒） |
| `laserLab.origin` | 画板 | 本地起点偏好。默认 `center`，可选 `lower_left`。独立于全局文字起点 |
| `laserLab.material`、`laserLab.thickness_mm`、`laserLab.width_mm`、`laserLab.height_mm`、`laserLab.image_strategy`、`laserLab.vector_style`、`laserLab.image_mode`、`laserLab.line_interval_scale`、`laserLab.vector_simplify_factor` | 画板 | 画板非连接表单（旧版 `laserLab.connection_mode` / `network_host` / `network_telnet_port` / `port` / `baudrate` 仅作升级回退读取，不再双写；存储被禁用时逐项用默认值） |
| `laserLab.authToken` | 全局 | 局域网配对 token |
| `laserLab.repeatSend.v1.lastAcceptedFingerprint` | 画板 | 重复发送防呆 |
| `moss_draw_layout_v2` | 画板 | 创作画板三张卡片（`board` / `draw-material` / `draw-send`，原 `draw-device` 已并入画布底部常驻连接条）自由画布位置、宽高与锁定状态 |
| `moss_close_action` | 全局 | 桌面端关闭行为（`ask` / `tray` / `exit`；存储不可用时按 `ask`，2026-11-05） |
| `moss_desktop_notify` | 全局 | 「桌面通知」总开关（`0` / `false` 关闭，未设置或存储不可用时默认开启；`alertsState.js::readDesktopNotify` / `writeDesktopNotify`，写入后派发 `moss:alert-prefs`）。只存浏览器本机存储：它只决定前端要不要请求系统通知，后端不读，与 `moss_close_action`、`moss_hide_top_pills` 同属界面偏好，所以不进后端 `settings.json`（2026-12-05 r89） |
| `moss_yisu_workspace_limits_v1`、`moss_yisu_material_config_v1`、`moss_yisu_hud_collapsed_v1`、`moss_yisu_stage_height_v1` | 数字孪生 | `moss_yisu_workspace_limits_v1` 在 r78 迁移后仅本地缓存各连接目标的固件握手 `hardware` / `identity` / `safety`（手填行程 `manual` 统一存后端 `laser_machine_profiles`，运行期动态合并）；其余三项为纯 3D 视口材料板尺寸与起点（材料内偏移控件已删除，读写恒置 0 并清理遗留偏移键）、浮层收起状态与视口高度 |
| `moss_wb_layout_v3`、`moss_ui_fold_wb-head-jog`、`moss_ui_fold_wb-console-drawer` | 历史数据 | 旧工作台已移除，不再读写这些布局键。 |
| `moss_job_dock_minimized` | 全局 | 任务面板是否收回顶栏状态胶囊 |
| `moss_voice_dismissed_hints` | 小智 | 已关闭的官方小智设备地址提示（`readDismissedVoiceHints` / `dismissVoiceHint`） |
| `moss_ui_fold_lab-wizard` | 材料实验室 | 首次标定向导整体展开/收起偏好（`open` / `closed`；六步全完成时自动收起但不写全局 `closed`、回看展开显示「收起」，点未完成时的「稍后」才记 `closed`，切换未标定新材料仍自动展开，读写均 `try/catch`） |
| `moss_camera_view_prefs_v2`（兼容迁移旧 `moss_camera_view_prefs`）、`moss_camera_source_v1`、`moss_camera_usb_prefs_v1` | 摄像头 | 三视频源各自独立的水平镜像 / 旋转 180° 偏好、上次视频源标签（`usb` / `mjpeg` / `xiaozhi`）及 USB 持久设备 `deviceId` / 分辨率（`480p` / 默认 `720p` / `1080p`，对应 `640×480` / `1280×720` / `1920×1080`）/ 帧率（`15` / `30`）偏好（均不保存手机分享开关、自动重连开关或摄像头密码） |
| `moss_ai_hardware_acceptance_v1` | AI 中心 | 「待实机验收清单」各条目的本地勾选备忘（仅存已勾选条目 ID 的布尔映射，改动代码后需人工重验，后端不读） |
| `moss.draw.aiEditConsent.v2:<provider_id>:<protocol>:<canonical_origin>:<approved_service_path_prefix>` | 画板 | 选中位图首次云端语义重绘外发确认记忆：使用四元组键并强制携带 `expected_target`，后端返回 `409 draw_ai_target_changed` 时前端刷新配置并重弹确认窗；一句话微调按“本地关键词 → `draw_text` 四态门禁（`disabled`/`invalid` 直接报错禁穿透）与 `POST /api/draw/ai-parse-instruction` → 位图云端语义重绘”三段分流（2026-12-16） |

## 13. 全站字号阶梯与圆角令牌（2026-12-23 r132；2026-12-27 统一迁入 `src/ui/tokens.css`）

- 令牌定义在 `src/ui/tokens.css`：字号按 `--m-fs-12`（12px）、`--m-fs-13`（13px）、`--m-fs-14`（14px）至 `--m-fs-h1` 收口为 ≥ 12px 的整数档；圆角由 `--m-r-in`（8px）、`--m-r-ctl`（12px）、`--m-r-card`（13px / 深色 11px）等令牌统一定义，胶囊（`999px`）与正圆（`50%`）保持原样。列表行（`.m-row`）内普通 `Tile` 统一浅灰底深色图标（仅首页四入口、红色警告与显式 `status` 状态色保留彩色），说明文字字号统一提升为 `--m-fs-14`（窄处保持 `--m-fs-13`），手机端同步生效。
- 静态门禁 `tests/designTokens.test.mjs` 扫描 `src/ui/**/*.css`、`src/features/**/*.css`、`src/shared/**/*.css` 与 JSX：
  - `src/ui/**` 严格要求字号仅用 `var(--m-fs-*)`、圆角仅用 `var(--m-r-*)` / `0` / `50%` / `999px` / `inherit`，颜色字面量仅允许出现在 `src/ui/tokens.css`，并校验五套颜色主题的对比度 ≥ 4.5。
  - 功能域与共享样式禁止半像素字号和小于 12px 的可读文字；JSX 内联样式同时校验字号与圆角白名单。
- **公共动效与步进器留白**（2026-12-27，`src/ui/{spring.js,useStepperHold.js,useSlidingIndicator.js,overlayGhost.js,capsuleMorph.js,useCapsuleSheet.js,RollingNumber.jsx,motion.css}`；单测 `tests/spring.test.mjs`、`tests/stepperHold.test.mjs`，浏览器测试 `tests/motion.browser.mjs`、`tests/run-capsule.browser.mjs`）：
  - 弹簧参数集中声明在 `spring.js`（参考 `fursonek/smooth` 的 `smooth-motion` 参数，MIT/Apache-2.0，不引入动画库）：打开 ω=17/ζ=0.76，收起 ω=24/ζ=1，状态胶囊展开 ω=15/ζ=0.78，状态胶囊缩回 ω=19/ζ=1，选中块 ω=22/ζ=0.82；系统开启 `prefers-reduced-motion: reduce` 时全部动效直接到位或关闭；动效样式集中放 `src/ui/motion.css`（追加在 `src/ui/index.css` 末尾）。
  - `Stepper` 单击仍走 `onClick` 加一格；按住 400 ms 后连续加减（150 ms → 28 ms），每次基于最新值计算，长按或滑移超 8 px 后的紧邻指针 `click` 不再多加；松手、指针取消、移动超 8 px、失去捕获、窗口失焦、页面隐藏、到上下限、变禁用、卸载与按下急停（`estopBus`）一律立即停；手机从按钮起手竖向滑屏不改数值；仅用于参数草稿，移头（`JogSheet`）不加长按连续移动。`.m-stepper-val` 左右内边距 14 px、不换行，由 `.m-stepper-sizer` 按最长可能值预留等宽避免长按按钮晃动（含 Verdana 加粗宽字体两侧到分隔线均 ≥10 px），直接输入态同宽，手机 360/390 宽不溢出。
  - 选中块滑动由 `useSlidingIndicator` 统一服务 `Segmented` 与电脑顶栏 `.m-ftabs`：首次出现、尺寸变化、动态增删选项直接到位，仅切换选项时弹簧滑行；无选中项隐藏，支持多行与横向滚动并抵消祖先缩放；脚本未运行前保留原选中底色；手机底部五格 `.m-tabbar` 不加滑块。
  - `Sheet` 默认顶栏只保留唯一关闭入口：普通弹层仅右上角 `×`（`closeLabel=""`）；传了有含义文字关闭（如 `完成`、`收起`）时渲染左上文字按钮并去掉右上角 `×`；材料库六个弹层和实机验收清单不再传多余的 `headerLeft={null}`，关闭仍只有右上角 `×`；其余已显式传 `headerLeft={null}` 的调用方保持兼容；Escape、遮罩防拖选关闭、返回键与 `--estop-safe-top` 急停避让不变。审批卡（`ApprovalCenter`）与 AI 预览窗（`AiPreviewCenter`）只留「稍后处理 / 稍后再看」文字入口并去掉重复 `×`，保留“稍后”语义不变为拒绝或取消。
  - **紧急提醒顶条避让与无偏移居中（2026-12-31）**：`EmergencyAlertBar` 通过 Portal 挂于 `--m-z-emergency: 10050`（高于普通遮罩 `--m-z-pop: 9999`，低于急停 `--m-z-estop: 2147483000`），紧贴顶栏与手机状态行下方（`--m-nav-estop-safe-top`）渲染；`DialogEstop` 同时监听 `moss:emergency-bar-layout`，把 `--estop-safe-top` 提升为急停安全线与红条头栏下缘 `+8px` 的较大值，使全站弹层、确认框、下拉与搜索自动避让红条；任务面板胶囊展开（`capsuleMorph.js` / `useCapsuleSheet.js`）同样计入红条头栏底边并监听 `moss:emergency-bar-layout` 重排，电脑端与手机端均不遮挡红条且不压急停；桌面与竖放平板 `.m-scrim` 使用 flex 列上下对称占位，审批与 AI 预览底缘锚定保证红条突发出现或消失时「确认开刻 / 同意」等主按钮纵向位移为 0px 不造成误触；`useModalFocusTrap` 与 `AppDialog` / `Picker` 将 `#emergency-alert-bar` 纳入可达范围，触发红条动作时自动收起临时下拉菜单（`moss:emergency-action`），焦点在展开红条列表内按 `Escape` 仅收起列表不关背后弹层。
  - 下拉控件统一为 `ui/Picker` 与 `ui/PickerSelect`：支持分组（`groups` / `{ label, options }`）、禁用项（`disabled` / `aria-disabled`）、长列表内部滚动、方向键 / `Home` / `End` / `PageUp` / `PageDown` / 首字速查、`Escape` 仅关自身不误关下层弹窗、触屏 ≥44 px 热区与 Portal 挂载（`--m-z-pop`，在弹窗与横向滚动栏内不被裁切）。语音、摄像头、孪生与模型设置里的下拉都已迁到 `PickerSelect`，不再挂全局原生 `<select>` 增强器。
  - `Sheet` 与 `AppDialog` 在支持 CSS `linear()` 的浏览器使用带轻微回弹的打开动画（旧浏览器退回现有曲线）；关闭/卸载时真实弹层立刻卸载，焦点、Esc、`abandonOnEstop` 与发送确认时序不变，另挂视觉影子（`aria-hidden="true"`、`inert`、`pointer-events: none`，剥除全部 `id`/`data-*`/`name`/`role`/`tabindex` 与旧遮罩类名，层级不高于原弹层且 ≤199 永远低于急停，保留内部滚动位置，手机底部向下收）约 0.2 s 收完即删；减少动态效果、因急停关闭（按急停同时清掉已有影子）、同刻换弹层、含密钥弹层（`KeyManagerDrawer`、`AuthModal`、`AiGenerateModal` 及任何密码框/`data-secret-input`/`RevealableKey`）一律不做影子；画布与视频无法拷贝有效像素时替换为静态主题底色不闪黑。急停按钮不加任何动画或延迟。
  - `Sheet` 可选 `originSelector`（仅 `JobProgressDock` 传入 `#nav-hardware-status`）：电脑端停靠于胶囊右缘与上缘（不压右侧急停，极窄窗口自动往里收或下移到急停安全线下方），手机竖屏从状态行往下展开并左右各留 14 px，手机横屏与胶囊不可见时退回普通打开方式；展开由 15/0.78 弹簧驱动外壳位置/宽/高/圆角与内容等比缩放（到位后清空全部行内尺寸交回自然排版，动画中按下面板内按钮立即暂停弹簧防按钮逃逸、松手继续走完，保证展开后 50 ms 内停下来与单台急停随时点得中）；收起由影子按 19/1 从当前位置和速度缩回胶囊，缩到一半再打开由新面板无缝接力；全程 `#nav-estop` 中心与四角直接可达。

## 14. 手机与平板布局（2026-12-24，融合技术书 r135；2026-12-27 补齐平板竖放宽幅排版与横放触控放大）

- **生效条件**：
  - 只在 `phoneLayout.js::resolvePhoneLayout` 判断一次，写成 `<html>` 类名：`is-phone`（触屏且宽 ≤ 900px 或高 ≤ 500px，含竖放平板底栏壳）、`is-handset`（其中的手机本身，不含平板）、`is-phone-landscape`（手机横放）、`is-tablet`（触屏、短边 ≥ 600px 且非手机横放）、`is-tablet-portrait`（竖放平板与展开折叠屏，如 600×960、673×841、768×1024、820×1180、884×1104）、`is-tablet-landscape`（横放平板，如 1024×768、1180×820、1366×1024）。
  - 组件用 `usePhoneLayout` / `usePhoneLandscape` / `useTabletLayout` / `useTabletPortrait` / `useDesktopSplitLayout`，全站样式（含 `ui/tablet.css` 与各页 CSS）只认类名，**不写“触屏加尺寸”的媒体条件**（`tests/phoneLayout.test.mjs` 全仓扫描门禁）。
  - 正在输入且宽度没变时不重新判断，软键盘把页面压矮不会切换布局；旋转屏幕（竖放 ↔ 横放）保持两栏容器、弹层、输入内容与画布不重建不丢失。电脑窗口拉窄不算，仍是顶部横排导航。手机与电脑尺寸排版均保持不变。
- **平板竖放与横放适配**（`ui/tablet.css` 及对应页面 CSS）：
  - **竖放平板**：保留底部五格导航；设备、设置、材料走 `SplitLayout` / `SplitTabView` 左右两栏（路由、高亮与返回规则同电脑两栏，顶栏不重复大标题与二级返回）；首页四入口 2×2 完整样图、正在雕刻大卡片横向铺开、最近刻过 3～4 列网格；全部作品页搜索与分类同一行、3～4 列网格；创作窗口预览高度放大至可用高度 40% 以上、设置两列排组（照片模式首组跨两行右列叠放材料与起点，小平板 ≤ 580px 容器自动首组通栏防挤压）、底栏按钮不超宽拉满、软键盘弹出自动压缩预览保输入可见；画板底栏精简为两行释放更大画布；常规弹层、挑选卡、搜索、确认框与正在雕刻面板（`capsuleMorph.js`）均限宽居中或贴胶囊展开，严格避让 `--estop-safe-top` 不遮挡急停。
  - **横放平板**：保持电脑顶栏与左右两栏；所有可点控件（顶栏页签、搜索、状态胶囊、分段、54×44 触控热区开关、步进、列表行、关闭、画板缩放/手柄）均按 `is-tablet*` 规则放大至 ≥ 44px，电脑鼠标端尺寸不变；顶栏搜索与全局搜索隐藏键盘快捷键提示；首次进画板复用 `useDrawBoard` 自动将图案与材料板居中放进画面；创作窗口右栏独立滚动且底栏按钮常驻可见。
  - 浏览器验收见 `tests/tablet-layout.browser.mjs`。
- **安卓返回键**：`MainActivity.kt` 接管返回，调用 `window.__mossHandleBack()`（`main.jsx`，关层逻辑在 `backNavigation.js`）。有弹窗、下拉、抽屉或画板菜单时只关最上层，走各弹窗自己的 Esc 逻辑，待确认的发送按取消处理；没有时回上一页；已在首页、最上层关不掉（正在发送或生成）或连着没有这个函数的旧版电脑时返回 `false`，外壳只把 App 退到后台，不结束进程。新弹窗要能用 Esc 关闭，并用现有遮罩类名。
- **导航**：`SideNav` 在手机上渲染 `.ob-phone-nav`，底部固定一排、短标签、最多 6 个；放不下的「语音中心」从顶栏语音胶囊进。偏好设置 `#nav-settings` 与配对 `#nav-auth` 在顶栏急停左侧，各页位置相同。高度变量 `--ob-bottom-nav-h` 含 `safe-area-inset-bottom`，浮层与页面末尾都按它让位；软键盘弹出时 `<html>` 加 `is-keyboard-open` 并收起导航。切页回到顶部，前进后退恢复原滚动位置。
- **触屏画板**顶部八项工具打开形状等选项。双指平移和缩放，选中条横向滚动，底栏打开材料、怎么刻、大小和任务面板。返回键先关当前弹层，保留画布和撤销记录。
- **手机横屏**压缩底栏，任务胶囊避开开刻按钮。选中条出现后延迟 0.35 秒才可点击，避免点选图形时误触。
- **雕刻机**使用单列分组，移头和连接在 `Sheet` 中进行。方向按钮显示单步距离，手机点击区域至少 44 × 44，顶栏急停保留。
- **数字孪生**：画布 `touch-action: none`，单指旋转、双指缩放；画面高度有上限，外面始终留出可滚动的位置。
- **任务入口**随顶栏状态胶囊常驻。开刻后弹出任务面板，也能从首页横幅打开。手机横放默认收起，单任务按权限提供停止和单台急停，展开只管当次，不改 `moss_job_dock_minimized`。
- **测试**：`tests/phone-layout.browser.mjs`、`tests/phone-twin.browser.mjs`，共用假后端 `tests/_appFixture.mjs`。比较截图或其他二进制一律用 `assert.ok(a.equals(b), 说明)`，不要用 `deepEqual` / `notDeepEqual`：断言失败时 Node 会逐字节生成差异文本，8 KB 数据就要约 2 GB 内存，整张截图会耗尽电脑内存。截图加 `animations: "disabled"`，避免状态灯闪烁被当成画面变化。
