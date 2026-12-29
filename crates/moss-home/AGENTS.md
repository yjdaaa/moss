# moss-home 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 3 层（跨域扩展，只持宿主弱引用），与 `laser-host`、`moss-agent` 同层且互不依赖。

## 1. 职责与核心入口
- 家居控制协调器、同意门禁与发送栅栏：`src/lib.rs`（`HomeControlCoordinator`、`consent`、`prepare`、`approve`、`send_fence`）
- 只读发现、单次提交与备份审计：`src/home_readonly.rs`（`pinned_client`）、`src/voice_home.rs`、`src/voice_home/approved.rs`、`src/voice_home/https_transport.rs`、`src/home_backup_audit.rs`

## 2. 改前必读
- 家居控制、单次提交、凭据封存与备份审计细则见 [`docs/developer/safety/agent-home.md`](../../docs/developer/safety/agent-home.md)（§4.4），敏感窗口 ACL 见 [`docs/developer/safety/desktop.md`](../../docs/developer/safety/desktop.md)（§4.5）。

## 3. 改后必跑
- `cargo test -p moss-home` 与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **默认关闭且动作逐次专用审批**：缺少 `GRANT`、HTTPS 地址、封存令牌或启用白名单实体时一律拒绝；默认逐次桌面批准，仅同批全部设备已由主窗口明确设为直接执行才可在 TurnGate 放行后按策略批准，门锁、报警器和窗帘固定询问，改令牌/白名单或撤同意在 `send_fence` 下同步作废待批单。
- **单次 POST 闭环与结果未知零重发**：批准消费与审计同事务落库后至多一次 `submit_once`；回读超时、网络错误或许可撤销一律记 `result_unknown`，严禁自动重发。
- **固定解析 HTTPS 与脱敏**：只读与控制共用 `pinned_client`（仅回环/私网/Tailscale IP、一次性 DNS 固定、HTTPS、`.no_proxy()`、禁重定向）；对外丢弃敏感属性，备份审计只读非链接普通文件且不提取明文。
