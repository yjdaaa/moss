# 代码审查准则（REVIEW.md）

本文件定义本仓库代码审查的红线、深审范围与输出契约。仓库总则见 [`AGENTS.md`](AGENTS.md)。

## 1. 输出与收敛契约

1. **首行先给结论**：第一行写明实质性问题总数；无实质缺陷直接输出 `无问题（no issues）`，不凑建议。
2. **精确定位与归类**：每条必须给出真实 `文件路径:行号`（严禁猜测），标注 `[Important]`（本次必须处理）或 `[Pre-existing]`（存量老问题），并点明**漏洞类别**，修复时连坐横扫同批同类文件。
   - `[Important]` 只用于会真出事的问题：急停漏发或停错、未经确认就出光、该空跑却真出光、重复刻或把刻过的说成没启动、凭据或隐私外泄、误付费、数据丢失、主要功能不可用，以及触犯第 2 节红线。其余写成建议，不挡合并。
   - 每条 `[Important]` 都要写出一步步走得通的触发步骤和后果；时序类尽量附测试或模拟机（`FakeGrbl` / `sim-grbl`）复现，没复现的注明“仅读代码推断”和触发所需的条件。
3. **过滤噪音与收敛**：排版、`rules-of-hooks`、原生 `confirm`/`alert`、crate 分层、`Cargo.toml` lints/测试特性、`.ps1` ASCII 与本机路径/密钥扫描已由 `node scripts/verify.mjs --quick` 拦截，审查直接忽略风格偏好并聚焦状态机、并发、安全边界与契约同步；有验收清单时先逐条对照清单。
4. **轮次**：首轮全查，第 2～3 轮只查补丁及其直接调用方，逐条答“已修好 / 没修好”，已裁定关掉的不重提；满 3 轮仍有 `[Important]` 时停止打补丁，由作者重想设计后交人工拍板。

## 2. 一票否决红线（触犯必标 `[Important]`）

- **激光与运动门禁**：生成/预览不得触碰硬件；完整发送与 `/api/device/framing` 严禁绕过 `require_r3_authority`、物理 G-code SHA-256 二次复算、行程复核（`job_exceeds_travel`）或 `evaluate_material`；急停 `0x18` 必须走实时通道不排队；发送或外控结果未知时严禁自动重发。
- **外发与凭据**：账本异常一律 fail-closed 拒发，不回退旧配置；每个实发 URL 重算 `CredentialBindingScope`，失配或指向 MOSS 自身端口即 0 次外发；媒体下载剥离鉴权头、`.no_proxy()`、禁重定向；付费生图/改图提交与含图轮次结果未知时严禁自动重发或跨源静默回退（仅用户显式配置的 `voice_llm` / `draw_text` 单层切备在建连失败、首包前超时或 429/5xx 下例外，受 `TurnFailoverLedger` 与总预算 2 次约束）；摄像头只连 RFC1918 直连局域网，严禁 `danger_accept_invalid_certs` 等放宽 TLS 校验写法；账本与摄像头控制路由仅放行桌面主窗口并整条排除过程记录。
- **语音抢跑与急停**：新增任何由大模型触发、有副作用的执行路径必须排在 `TurnGate`（`Turn::wait_release`）之后（仅整句停止快路径除外）；停止类工具必须留在 `ALWAYS_ENABLED_TOOLS`。
- **权限、来源与隐私**：新外控/隐私能力默认关闭；Tauri 主窗口特权命令开头必须固定 `main` 窗口与精确回环来源，创建窗口命令必须为 `async fn`；CORS 与回环 `Host` 白名单不得放宽；声纹仅作提示，绝不授权任何动作；禁止写入真实设备地址、密钥、串口号或本机绝对路径。

## 3. 高危深审路径（`Deep` 档）

改动命中以下路径时，先对照 [`docs/developer/safety.md`](docs/developer/safety.md) 逐条核验状态机、并发与安全边界：

- `crates/laser-device/`、`crates/laser-api/`（发送门禁 / 审批 / CORS / `camera/` / `ai_providers.rs` / `draw_ai_cloud/`）、`crates/moss-lan-camera/`（地址白名单、凭据传输、取流与测试特性隔离）、`crates/laser-host/`
- `crates/moss-ai-protocol/`、`crates/laser-runtime/src/provider_registry/`
- `crates/moss-voice-server/`、`crates/moss-voice-providers/`、`crates/moss-voice-host/src/builtin/{registry_bridge,vision}.rs`、`crates/moss-mcp-client/`、`apps/desktop/src-tauri/`

## 4. 高频漏改与运行时踩坑清单（细节见 [`docs/developer/standards.md`](docs/developer/standards.md)）

- **工具注册五件套**：增删改工具须同步 `ToolCatalog`、`dispatch_tool_call_with`、`tool_risk`、`tests/golden/mcp_tools.json` 与 `jev.rs` 粗筛归组（严禁单工具平铺 `noul`）。
- **类型与分层边界**：`laser-core`、`laser-device`、`laser-tools` 严禁依赖 `serde_json` 或直连数据库/设备。
- **契约、跨端与文档同步**：改路由、错误码、默认行为或小智提示词时，同批同步 `docs/` 与测试断言；改单平台 `#[cfg]` 或 `.sh`/`.ps1` 分支须同步核对兄弟平台；弹窗页面入口确保挂载 `<AppDialogHost />`。
- **有界等待与容量上限**：外部 I/O（串口/TCP/HTTP/WS/子进程/DNS）、重试与轮询须有**总截止时间**或次数上限及取消出口；流式分包、队列、不可信结构递归（SVG/目录树）与 `useEffect`/事件联动须限容量/深度并防环，禁无界缓冲或 O(n^2) 拼接。
- **禁静默吞错与越界降级**：严查静态门禁盲区——前端悬空 `Promise` 与空 `catch {}`、Rust `let _ =` / `.ok()` 吞状态或落盘错、丢弃 `JoinHandle` 异常、漏判子进程非零 `ExitStatus`；配置、凭据或上游输出损坏/异常须 fail-closed 直接报错，禁静默降级默认源站、匿名请求、未经显式配置的备用模型或付费重绘。
- **锁边界、快路径与异步竞态**：禁持锁（含 `tokio::sync::Mutex`）或占连接槽等待慢 I/O，异步内重计算/同步 I/O 走 `spawn_blocking`，防阻塞 `0x18` 急停与语音 `FastStop`；跨 `.await`、审批/弹窗、重连或切换目标/协议后须复核代次（epoch/revision）与当前目标，能力缓存键须用 `credential_fingerprint`（不用账本内部递增的 `key_revision`），防乱序回包覆写或旧凭据串轮；只读探测与失败预检禁改状态、污染缓存或后台开未握手串口（防 DTR 复位）。
- **异常、取消与隐藏对称回收**：报错早退、取消、超时、组件卸载或窗口藏入托盘时，须对称回收定时器、媒体轨、串口/Socket（脏信道禁归还 `persistent_session`）、未决异步监听（如 Tauri `listen`）、`.moss-part` 临时文件及整棵子进程树（进程组 / `moss-process` Job Object，等退尽再删临时目录）。

## 5. 忽略路径

跳过 `target/`、`frontend/dist/`、`node_modules/`、`*.lock`、`package-lock.json`、`apps/desktop/src-tauri/gen/`、`docs/developer/build-receipts.md`。
