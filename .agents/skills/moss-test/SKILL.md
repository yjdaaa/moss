---
name: moss-test
description: 当用户说测试、测速、哪个模型快、延迟、卡、语音慢、整链、模拟机、空跑、摄像头/声纹/记忆测试，或要诊断问题是 MOSS 还是云端导致时使用。通过 scripts/ai-test.mjs 在本机安全选测、查前提、跑测试并按真实性原则输出归因诊断报告。
---

# MOSS AI 自主测试操作手册

仓库安全与验证规则以根目录 [`AGENTS.md`](../../../AGENTS.md) 与 [`safety.md`](../../../docs/developer/safety.md) 为唯一规则源；本手册只列操作步骤。

## 1. 先查环境再选测试

先运行只读摸底，不要猜本机状态：

```bash
node scripts/ai-test.mjs list
node scripts/ai-test.mjs doctor
node scripts/ai-test.mjs describe ai.slot
```

按目标点名选测试（不提供“全部跑一遍”）：

| 需求 | 测试 ID | 说明 |
| --- | --- | --- |
| 激光模拟机全套（26 场景 + 12 不变量） | `laser.sim` | 完全隔离，零费用 |
| 刀路生成（文字/图片/画板/矩阵/向导） | `laser.gcode` | 复用 L0 的 `gen_*` 5 场景，零费用 |
| 激光图形几何准确性比对（画板/SVG/文字/图片） | `laser.geometry` | 隔离 `moss-host` + 真实浏览器独立参照物（25 用例或 `--svg` 单文件），产出分色差异图，零费用 |
| 界面交互 / 端到端全栈 | `ui.browser` / `ui.e2e` | Playwright 与隔离 FakeGrbl，零费用 |
| 单模型测速与连通（8 槽） | `ai.slot` | 必带 `--slot <槽位>`；`draw_image` 只做免费账号检查 |
| 内置语音 5 步整链（VAD→ASR→Jev→LLM→TTS） | `ai.chain` | 按需临时起本地模型（不要求语音服务已开）；优先用真人录音 |
| 离线识别 / 离线合成横评 | `voice.asr` / `voice.tts` | 默认只测本地；`voice.asr` 测云端走本机调试入口（`--models cloud --accept-cost`，支持 `--limit` 限条数，本地与云端同表对比） |
| 静音判停复盘 | `voice.endpoint_review` | 只读分析 `logs/process-trace` |
| 真小智联调 / 外放全链 / 问题回归 | `voice.live` / `voice.e2e` / `voice.regression` | 真机项；`voice.regression --asr-only` 可离线仅测本地识别 |
| 激光真机只读核对 / 空跑 | `laser.readonly` / `laser.dryrun` | 真机项；L2 须用户手动开空跑开关 |
| 摄像头拍照与识图 | `camera.capture` | 真机项；只用已选外置 USB/局域网摄像头（绝不弹窗、绝不用内置）；默认只报亮度与清晰度；`--include-image`/`--describe` 须先在桌面打开「允许 AI 测试看照片」开关（打开后持续有效，直到手动关闭），归档不存图 |
| 声纹只读校验 | `voice.speaker` | 纯只读、不写库、匿名序号、不授权动作；仅有上次标定结果不算本次实测通过（退出 3） |
| 长期记忆隔离与提取 | `voice.memory` | 临时目录新库真实迁移/写入/召回/隔离/删除，正式库纯只读；加 `--extract --accept-cost` 实测大模型提取 |

- 单测、lint 与构建只走 `node scripts/verify.mjs --affected --fmt-write`（收尾用 `--finish`），`ai-test.mjs` 不重跑。

## 2. 哪些必须先问用户

1. **付费项**（`may_bill` 非 `no`）：开跑前先说明预计最多发出的上游请求次数。单槽默认 3 轮、整链默认 2 轮，按清单的 `max_requests` 乘轮数估算。先征得同意再加 `--accept-cost`。用户在提示词里给了次数上限时，AI 自行累计当前任务内各次运行的用量并遵守上限，新任务从 0 开始，不沿用上个任务的次数。没有给上限也要事先说明预计次数。
   调试开关打开后一直有效，直到手动关闭。重启 MOSS 会恢复原令牌，期间本机能读到令牌的程序可调用测试接口，可能产生模型费用。
2. **真小智测试**（`voice.live`、`voice.e2e`、非 `--asr-only` 的 `voice.regression`）：真实链路可能扣费，必须先征得用户同意再加 `--accept-cost`。真实对话的上游请求数无法从轮数推算。
3. **激光真机项**（`laser.readonly`、`laser.dryrun`）：必须单独点名，不进任何默认组合；L2 空跑须由用户亲自在桌面开开关。仅支持后端一次性授权（`laser_bench_run_lease`），失联 3 秒由后端停止。取消后须操作者在现场核实并在界面确认停机才可另开授权续雕，禁止代确认。报告若提示可能仍在运动，首先提醒用户到机器旁核实，必要时按实体急停。静止样本不能证明运动中未出光或未超速。

## 3. 连接与前提表（用 `doctor` 核对）

| 测试类别 | 必备前提 | 谁来解决 |
| --- | --- | --- |
| `laser.sim` / `laser.gcode` / `ui.e2e` | 已构建 `moss-host`（`cargo build -p moss-host --release`） | AI / 开发者 |
| `laser.geometry` | 最新已构建 `moss-host`（源码更新后须重编）+ `frontend/node_modules/playwright` + 可用 Chromium/Chrome/Edge 浏览器 | AI / 开发者 |
| `ui.browser` / `ui.e2e` | `frontend/node_modules/playwright` 已安装 | AI / 开发者 |
| `ai.slot` / `ai.chain` | MOSS 运行中 + 桌面开启「允许本机 AI 调试注入」（内置语音与官方小智模式均可开启；`ai.chain` 不要求内置语音服务运行，看 manifest `available`） | 用户 |
| `voice.tts` | MOSS 运行中 + 开启调试注入 + 启动内置语音服务 | 用户 |
| `voice.asr` | 本地已装识别模型 + `moss-voice-local` + 已标注 `.label.json` 语料（测云端另需开启调试注入 + 已绑定 `voice_asr` + `--accept-cost`） | 用户（语料/模型/开关）+ AI（helper） |
| `voice.live` / `voice.e2e` / `voice.regression` | 开启调试注入 + 内置语音服务 + 真小智在线（`voice.e2e` 另需真人录音与外放播放器） | 用户 |
| `laser.readonly` / `laser.dryrun` | MOSS 运行中 + 激光机实时已连接（`laser_connected=true`）且空闲（L2 另需手动开空跑开关） | 用户 |
| `camera.capture` | 开启调试注入 + 已在桌面连接并授权外置 USB 或局域网摄像头（加 `--include-image`/`--describe` 另需在桌面打开「允许 AI 测试看照片」开关，云端识图须 `--accept-cost`） | 用户 |
| `voice.speaker` | 开启调试注入 + 已装声纹模型 + 登记 ≥2 人 + 内存具备每人 ≥3 段测试音（仅存上次标定结果时退出 3） | 用户 |
| `voice.memory` | 开启调试注入（加 `--extract` 另需绑定语音对话大模型并传 `--accept-cost`） | 用户 |

## 4. 运行、对比与退出码

```bash
node scripts/ai-test.mjs run laser.gcode
node scripts/ai-test.mjs run laser.geometry
node scripts/ai-test.mjs run laser.geometry --self-check
node scripts/ai-test.mjs run laser.geometry --svg demo.svg --style fill --width 40
node scripts/ai-test.mjs run ai.slot --slot draw_image
node scripts/ai-test.mjs run ai.slot --slot voice_llm --count 3 --accept-cost
node scripts/ai-test.mjs run ai.chain --count 2 --accept-cost
node scripts/ai-test.mjs run voice.asr --models cloud --limit 5 --accept-cost
node scripts/ai-test.mjs run laser.readonly --json
node scripts/ai-test.mjs run camera.capture --source auto
node scripts/ai-test.mjs run camera.capture --describe --accept-cost
node scripts/ai-test.mjs run voice.speaker
node scripts/ai-test.mjs run voice.memory --extract --accept-cost
node scripts/ai-test.mjs compare <dirA> <dirB>
```

- 并发恒为 1；整链客户端超时 200 秒（大于后端 180 秒上限）；遇 401/402/403/429/余额不足或 409 `laser_job_active` 立即停止不重试；409 仅对 `test_busy`/`voice_turn_active` 等一次再试一次。
- 结果与归档中的 `billable_requests` 只统计本次运行。按实际数（`actual`）或最多可能发出的次数（`upper_bound`）累计：仅确定发生在外发前的拒绝码（如 `cost_not_accepted`、`test_busy`、`laser_job_active`、旧版 `quota_exhausted` 等）计 `0`，其余 4xx（如中途取消 `test_cancelled`、配置变更 `config_changed`、令牌失效 `debug_disabled` / `unauthorized`）、5xx、超时与断连一律按本次请求最多次数计入 `upper_bound`。无法确定时标记 `unknown`，有任务上限时不得把未知当成零。旧版桌面返回 429 `quota_exhausted` 时如实报告并提示更新 MOSS。
- 加 `--json` 时 stdout 只输出单行 JSON，日志全部走 stderr。
- 归档默认落在 `<runtime>/ai-test/<run-id>/`（含 `run.json`、`samples.jsonl`、`samples.csv`、`summary.json`、`report.md`），不混入桌面 `localStorage`，`--out-dir` 禁止指向仓库内。
- 统一退出码：`0` 通过且有效样本 ≥1；`1` 未通过或工具出错；`2` 违反安全检查；`3` 没测（未连接/未授权/缺 `--accept-cost`/未实现）；`4` 参数写错。

## 5. 归因规则（只看实证，不猜）

- **第三方**：上游 5xx；或建连响应头快而 `first_reasoning_ms` 慢；或整链扣除 `prepare_ms` 与步骤后未归因开销小而云端首字慢。
- **对方或网络（无法再细分）**：仅凭 `headers_ms` 慢，不能写死属第三方。
- **待定 / MOSS（429）**：先查本侧是否多发或并发；单并发无多发线索标“待定”。
- **账号配置**：401 / 403 / 权限不足 / 余额或账户配额不足。
- **MOSS**：400 / 422；同一 `provider_id` + `model_id` 单测通而整链失败；或整链扣除 `prepare_ms` 与各步骤后未归因耗时偏大（`prepare_ms` 为 `null` 时不得下此结论）。
- **MOSS 设置**：整链粗筛（`jev`）超 750 ms（注明真实对话会自动放行，不中断回答）。
- **无法区分**：连不上或超时且缺少状态码与分段证据。
- 必注口径：`voice_asr` 单测发 440 Hz 音，只说明通和快、不说明准；整链用合成音或由备用合成顶替主合成（不算主链通过）须醒目标明；`local_gateway` 须注明无法确认实际模型是否在本机。

## 6. 诊断报告模板

向用户汇报时沿用归档 `report.md` 结构，第一段必先写没测什么：

```markdown
1. 未测项目与原因：<先列全部 not_tested 项、缺失前提与下一步>
2. 已测结论与证据：<每项给 status、evidence 等级、n、时间、子归档相对路径>
3. 延迟统计：<始终写 n；cold 单列不丢弃；n<5 仅给 min/median/max；n≥20 才给 P95；备用合成单独归组>
4. 归因与依据：<第三方 / 对方或网络 / MOSS / MOSS 设置 / 账号配置 / 待定 / 无法区分，逐条附数字或状态码依据>
```

## 7. 真实性硬规则

1. **没连就是没测**：开测前真实查询/握手，只认实时连接与可读取状态，没连上或读不到返回 `not_tested`（退出 3）并写清要连什么、怎么连。
2. **中途断开作废**：请求中途断连标 `voided`，不计入通过。
3. **不顶替**：模拟机不冒充真机，备用模型不冒充主模型（整链触发备用合成不算主链通过），旧结果不冒充本次。
4. **不编数字与默认名**：没测到写 `null`，未知模型名写“未知”；`first_token_ms`/`headers_ms`/`first_reasoning_ms`/`first_audio_ms`/`prepare_ms` 各自独立，绝不互相冒充。
5. **证据等级与零样本拦截**：每个通过必须带 `evidence`（`simulated`/`software`/`local_real`/`cloud_real`/`device_real`/`device_readonly`/`device_dryrun`）、时间、次数与相对归档路径；有效样本为 0 绝不通过。
6. **四种结论**：只用 `passed` / `failed` / `not_tested` / `error`。

## 8. 禁止事项

- 绝不开放或绕路执行：**真机出光**、**固件/唤醒词推送**、**USB 写入配网**、**家居控制**、**真的生成或改图**。
- 绝不透传选设备或选地址参数（`--url`、`--host`、`--telnet-port`、`--port`、`--serial-port`、`--mode`、`--baudrate`、`--token-file`）。
- 绝不代开空跑开关或调试开关；绝不把假服务或模拟机结果写成实机验收；归档与汇报中不出现真实密钥、令牌、设备 IP、串口名或本机绝对路径。
