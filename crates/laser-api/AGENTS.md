# laser-api 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 2 层（`laser` 域，见 `scripts/check-crate-layers.mjs`），不得依赖语音域 crate，也不得绕过安全门禁。

## 1. 职责与核心入口

- HTTP/SSE 服务、路由与来源校验：`src/server.rs`、`src/routes.rs`、`src/routes/`、`src/http.rs`、`src/access.rs`、`src/auth.rs`
- 激光发送、急停与运动控制：`src/send/`（`send/launch.rs::launch_send_job_for`、`send/outcome.rs::save_sending_record`）、`src/estop.rs`（`machines_to_stop`）、`src/jobs/`（`launch_estop_epoch`、`launching_workflows`）、`src/safe_action/`（`safe_action.rs`、`framing.rs`、`short_job.rs`）、`src/registration.rs`、`src/bench_run.rs`
- 审批与严格模式：`src/approval.rs`、`src/approval/strict.rs`（`require_r3_authority`、`require_desktop_when_strict`）
- 业务子域：`src/workflow/`、`src/generation/`、`src/material_lab/`、`src/materials.rs`、`src/draw_ai.rs`、`src/draw_ai_cloud.rs`、`src/ai_providers/`、`src/guardian.rs`、`src/process_trace.rs`
- 局域网 MJPEG 设置、密钥、权限和浏览器写流见 `src/camera/mod.rs`，地址校验、解析和取流见 [`moss-lan-camera`](../moss-lan-camera/AGENTS.md)。

## 2. 改前必读文档

- 安全总入口：[`docs/developer/safety.md`](../../docs/developer/safety.md)（§1–§2、CORS 与急停总则）
- 激光发送 / 急停 / 审批 / 空跑：[`docs/developer/safety/laser.md`](../../docs/developer/safety/laser.md)（§3、§4 开头、§4.8）
- 涉及 AI 供应商账本或画板生图另读：[`docs/developer/safety/ai-providers.md`](../../docs/developer/safety/ai-providers.md)（§4.11、§4.14）
- 涉及局域网 MJPEG 摄像头代理另读：[`docs/developer/safety/camera.md`](../../docs/developer/safety/camera.md)（§4.13）
- 对应 API 契约（按改动的子域选读）：[`api-contracts.md`](../../docs/developer/api-contracts.md) 及 [`general.md`](../../docs/developer/api-contracts/general.md)、[`upload-and-text-task.md`](../../docs/developer/api-contracts/upload-and-text-task.md)、[`workflow-and-launch.md`](../../docs/developer/api-contracts/workflow-and-launch.md)、[`device-connection-and-actions.md`](../../docs/developer/api-contracts/device-connection-and-actions.md)、[`materials.md`](../../docs/developer/api-contracts/materials.md)、[`draw.md`](../../docs/developer/api-contracts/draw.md)、[`ai-providers.md`](../../docs/developer/api-contracts/ai-providers.md)、[`camera.md`](../../docs/developer/api-contracts/camera.md)

## 3. 改后必跑验证

- 迭代自检：`cargo test -p laser-api` 与 `node scripts/verify.mjs --affected --fmt-write`
- 改协议目录/供应商准入另跑：`node scripts/check-protocol-catalog.mjs`
- 收尾验收：`node scripts/verify.mjs --finish`（本目录变更会自动触发全量 Rust/前端单测、E2E 并按路径自动快更本机程序；不更新本机程序或仅做纯验证时加 `--no-update`）

## 4. 不可触碰的红线

- **发送门禁零松动**：`launch_send_job_for` 必须按序完成 `require_r3_authority`、`confirmed=true`、物理文件 SHA-256 重算、`check_job_fits_machine`、气泵与 `M3` 超速复核、先落盘 `sending` 再出光；不得绕过或放宽。
- **急停与启动编号不变量**：新增任何运动/出光入口必须先走 `request_scope::enter` + `launch_estop_epoch` 校验急停纪元；不指明机器的急停目标列表只由 `estop.rs::machines_to_stop` 唯一决定；慢 AI 与 MJPEG 代理必须在消费许可后立即归还 HTTP `ConnPermit`，严禁挤占急停通道。
- **CORS 与鉴权隔离**：严禁恢复 `Access-Control-Allow-Origin: *` 或前缀匹配；回环请求须严守 `Host` 白名单与 `Origin` 拒绝跨站 POST；`/api/ai/providers*`、`/api/ai/slots*`、`/api/camera/mjpeg/{settings,session,stop}` 仅放行 `CallerContext::Desktop` 并整条排除 `ProcessTrace`。
- **测试标签只收紧不授权**：`X-Moss-Bench` 与 `X-Moss-Bench-Run` 绝不授予权限或免除审批；非测试源码禁止直接 `eprintln!`（改用 `laser_runtime::app_log`），新增或拆分文件遵守 800 行基线门禁。
