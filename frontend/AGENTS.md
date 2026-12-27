# frontend 模块开发规则

全局规则见根目录 [`AGENTS.md`](../AGENTS.md)。本目录承载 React 18 + Vite 前端，严守 `app → features → shared` 单向引用层级（白名单已清零，见 `scripts/check-frontend-layers.mjs`）与单文件 800 行基线门禁（`scripts/check-file-size.mjs`）。

## 1. 职责与核心入口

- 入口与外壳：`src/main.jsx`、`src/app/`（`AppShell`、`ShellChrome`、`ApprovalCenter`、`AiPreviewCenter`、`JobProgressDock`、`VoiceActivityDock`、`DialogEstop`、`SendOverlay`、`DeviceConnectionModal`、`AlertStack`、`routes.js`）、`src/pages/`
- 业务功能目录：`src/features/{home,make,draw,materials,twin,camera,voice,device,settings}/`
- 共享层与样式：`src/shared/{ai,alerts,api,device,engrave,job,lib,materials,voice,workbench}/`、`src/ui/`（总入口 `src/ui/index.css`，按固定顺序 `@import` `tokens.css`、`global.css`、`base.css`、`controls.css`、`overlays.css`、`shell.css`、`pages/home.css`）、`src/api/`、`src/state/`、`src/voiceState/`

## 2. 改前必读文档

- 前端行为契约总索引：[`docs/developer/frontend-behavior.md`](../docs/developer/frontend-behavior.md)，按改动功能选读 [`routing-and-shell.md`](../docs/developer/frontend-behavior/routing-and-shell.md)、[`engrave-and-send.md`](../docs/developer/frontend-behavior/engrave-and-send.md)、[`draw.md`](../docs/developer/frontend-behavior/draw.md)、[`materials-and-lab.md`](../docs/developer/frontend-behavior/materials-and-lab.md)、[`twin.md`](../docs/developer/frontend-behavior/twin.md)、[`voice-overview-and-devices.md`](../docs/developer/frontend-behavior/voice-overview-and-devices.md)、[`voice-models-and-clone.md`](../docs/developer/frontend-behavior/voice-models-and-clone.md)、[`voice-privacy-and-logs.md`](../docs/developer/frontend-behavior/voice-privacy-and-logs.md)、[`ai-center.md`](../docs/developer/frontend-behavior/ai-center.md)、[`settings-and-alerts.md`](../docs/developer/frontend-behavior/settings-and-alerts.md)
- 涉及开刻/急停/审批/空跑、AI 账号、摄像头、语音或弹窗时，先读 [`docs/developer/standards.md`](../docs/developer/standards.md) 及对应安全分片：[`safety/laser.md`](../docs/developer/safety/laser.md)、[`safety/ai-providers.md`](../docs/developer/safety/ai-providers.md)、[`safety/camera.md`](../docs/developer/safety/camera.md)、[`safety/voice.md`](../docs/developer/safety/voice.md)、[`safety/desktop.md`](../docs/developer/safety/desktop.md)
- 接口契约索引：[`docs/developer/api-contracts.md`](../docs/developer/api-contracts.md)

## 3. 改后必跑验证

- 静态门禁与单测：`node scripts/check-frontend-layers.mjs && node scripts/check-file-size.mjs && npm --prefix frontend run lint && npm --prefix frontend test`
- 浏览器测试（改交互、弹窗、急停、布局或页面时）：`node scripts/test-frontend-browser.mjs`（可按改动跑对应 `frontend/tests/*.browser.mjs`）
- 迭代 / 收尾验证：`node scripts/verify.mjs --affected --fmt-write`；收尾跑 `node scripts/verify.mjs --finish`（自动跑 lint、单测、构建、浏览器测试并按路径自动快更本机程序，改 API/急停/发送路径自动追加 E2E；不更新本机程序或仅做纯验证时加 `--no-update`）

## 4. 不可触碰的红线

- **分层与目录约束**：严禁 `features/<A>` 引用 `features/<B>`、`shared` 引用 `features`/`app`、`features` 引用 `app`/`pages`；禁止在 `src/` 顶层（除 `main.jsx`）或已删除的旧 `components/`、`styles/` 子目录新增文件；禁止调换 `src/ui/index.css` `@import` 顺序。
- **急停与发送状态诚实**：急停按钮一律直调 `pressEstop` 发一次 `/api/safe-action {action:"emergency_stop"}`，绝不改走 `workflow cancel`、不排队、不在前端猜停哪几台；新弹窗须接入 `DialogEstop` 避让（`--estop-safe-top`）、`Escape` 栈顶关闭与危险确认默认聚焦取消；后端答 `unknown`/`indeterminate` 时严禁猜成“已停止”或自动解锁重试。
- **只读与隐私红线**：前端只调后端路由不直连硬件；全局提示与系统通知只做展示与导航，绝不发写请求；供应商明文密钥仅存于组件内存并经 `RevealableKey` 切页/隐藏立即清除；USB/MJPEG 摄像头离页或收进托盘必须立即停流，`.svg` 仅在前端清洗绝不上传 `/api/upload`。
- **令牌与测试陷阱**：字号与圆角须过 `tests/designTokens.test.mjs`；手机布局只认 `<html>` 类名（`is-phone` 等）；比较截图二进制必须用 `assert.ok(a.equals(b))`，严禁 `deepEqual` 撑爆内存。
- 前端确认一律 `await showConfirm(...)`（`appDialog.js`），新页面入口挂 `<AppDialogHost />`；直接调用 `confirm`/`alert`、`window.confirm`/`alert` 会被 `frontend/eslint.config.js` 拦截（桌面端原生确认框返回 Promise，直接判布尔值会跳过确认）。
- 前端渲染预算（2026-11-29 加门禁，融合技术书 r84 / r85）：`backdrop-filter` 只给吸顶顶栏、弹窗、下拉菜单、固定浮层这类窄条或静态覆盖层（上限见下述测试的 NEW_UI_BACKDROP_FILTER_BUDGET），随页面滚动的大卡片、全高侧栏以及按钮、标签、表头格、列表项等成批元素均不得挂 `backdrop-filter`；卡片聚光等高频写入的 CSS 自定义属性必须声明 `@property { inherits: false; }` 并在滚动期暂停重绘；无限循环动画只动 `transform` / `opacity`（发光呼吸用伪元素静态 `box-shadow` + `opacity`）；全屏装饰层不用实时 SVG 滤镜与混合模式；`window` / `document` 上的滚轮与触摸监听必须 `passive: true`；Windows 桌面主窗口在 `tauri.conf.json` 保持 `--force-high-performance-gpu` 并显式保留 wry 默认禁用的三项特性。由 `tests/renderBudget.test.mjs` 检查，确需超预算时调高上限并写明原因。
- 前端 lint 与 Hooks：`npm run lint` 零 error：Hooks 只能在组件顶层调用，“关闭即重置”的弹窗写外层判断 `visible`、内层组件放 Hooks；`react-hooks/exhaustive-deps` 暂为 warning，逐步清理。
