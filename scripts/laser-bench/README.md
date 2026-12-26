# 激光雕刻机 AI 自主测试（`scripts/laser-bench/`）

面向 MOSS 激光主链路的自主测试与结构化归档工具集，分为三级边界（融合技术书 `r74` / `r75`）：

| 级别 | 脚本 | 目标与安全边界 |
| --- | --- | --- |
| **L0 模拟机全自动** | `laser-sim-bench.mjs` | 完全隔离：临时运行目录 + 独立 `moss-host serve` + 回环 GRBL/FluidNC 模拟器（`127.0.0.1` 随机端口），不碰用户运行目录或真实设备 |
| **图形几何比对** | `laser-geometry-bench.mjs` | 完全隔离：独立 `moss-host serve` + 真实浏览器独立参照物（SVG 原生渲染 / 画板解析几何 / 同字体独立渲染 / 源图像素）比对实际 G-code 出光段并产出三联分色差异图；支持 `--svg` 单文件与跳过内容核查，零费用、不碰真机 |
| **L1 真机只读核对** | `laser-readonly-check.mjs` | 连用户本机运行中 MOSS 回环接口；强白名单仅放行握手探测（`$$`/`$CD`/`$I`）与状态查询（`?`），忙碌立即阻断；请求带 `X-Moss-Bench: readonly`（后端只收紧不授权，遇运动/发送直接 409 `bench_readonly_blocked`） |
| **L2 真机空跑** | `laser-dryrun-bench.mjs` | 需用户先在 MOSS 桌面端连接机器并打开「允许 AI 真机空跑测试（不出光、限速）」开关（60 分钟自动关闭）；后端最底层强制 `S0` 与限速，请求带 `X-Moss-Bench: dryrun`（空跑未开或到期直接 409 `dry_run_required` 且设备零写入） |
| **真机出光** | — | **永远由用户手动执行**，不交给任何测试脚本或 AI |

## 1. L0 模拟机全自动（`laser-sim-bench.mjs`）

默认覆盖 `scenarios.json` 中的 **26 个场景**：生成（文字/图片/画板/材料矩阵/4 类向导图案）、流式发送（含 `$30=255` 等比换算）、运行中控制（走边框暂停/继续/停止、加工取消 `!→?→0x18`、背压下急停 `0x18` 实时直达、FluidNC `Hold:0|Ln` 断点续雕）、实时倍率（空闲拒绝 + 运行中命中原通道）、移动（走边框/点动/回原点 `G1+S0`/机械回零 `$22=1` 与 `$22=0` 拦截）、故障注入（`ALARM:1`、断连、门开 `Pn:D`、`ALARM:2` 软限位、慢 ACK + 不报行程/超速警告）、安全门禁（未确认、SHA 篡改、超行程、局域网只读/严格模式/跨源）以及**空跑模式强制改写**（`dryrun_mode_enforced`）。

```bash
# 首次运行或改完后端代码后先重新编译（L0 直接复用已有 moss-host 二进制，不会自动重编）
cargo build -p moss-host --release

# 运行全部默认场景（FluidNC 画像）
node scripts/laser-bench/laser-sim-bench.mjs

# 切换 GRBL 1.1 画像或自定义画像 JSON
node scripts/laser-bench/laser-sim-bench.mjs --profile grbl
node scripts/laser-bench/laser-sim-bench.mjs --profile path/to/profile.json

# 仅跑指定场景（可重复传或逗号分隔）并保留临时运行目录排障
node scripts/laser-bench/laser-sim-bench.mjs --scenario send_estop_realtime --scenario dryrun_mode_enforced --keep-runtime

# 指定归档输出目录（默认 <runtime-or-tmp>/laser-bench/sim-<run-id>/）
node scripts/laser-bench/laser-sim-bench.mjs --out-dir /path/to/out
```

### 自动检查的 12 条不变量（`invariants.mjs`）

1. `laser_off_before_move_or_framing`（安全）：移动和无光走边框前先关光（`M5`/`S0`）
2. `laser_off_after_terminal`（安全）：任务结束、取消、急停后激光关闭，`0x18` 后同连接不再发刀路
3. `g90_restored_after_relative_move`（安全）：`G91` 相对移动后恢复 `G90`
4. `spindle_s_within_dollar30`（安全）：所有 `S` 值不超过固件 `$30` 换算上限
5. `laser_on_within_firmware_travel`（安全）：固件报行程时出光段范围加起点不超行程
6. `estop_realtime_not_queued`（安全）：急停 `0x18` 经原任务实时通道低延迟直达、不被排队 G-code 阻塞
7. `gcode_sha256_matches_preview`（安全）：发送的物理 G-code SHA-256 与预览一致
8. `resume_start_line_and_no_duplicate_burn`（安全）：续雕从 `resumable_from_line + 1` 开始，预定位关光且不重复出光
9. `override_only_during_active_job_same_channel`（安全）：倍率字节仅在运行中任务期间发往原任务通道，空闲必拒
10. `homing_disabled_when_dollar22_zero`（安全）：固件 `$22=0` 时后端不得向控制器发送 `$H`
11. `time_estimate_deviation`（提示）：记录工时估算与模拟物理耗时偏差，偏差大时标为提示（不致非 0 退出）
12. `warnings_consistent_with_reality`（功能）：后端返回的 `warnings` 与固件/工况一致

## 2. L1 真机只读核对（`laser-readonly-check.mjs`）

前提：用户已在 MOSS App 连接好激光机且无运行中/待确认停机任务。

```bash
node scripts/laser-bench/laser-readonly-check.mjs
node scripts/laser-bench/laser-readonly-check.mjs --url http://127.0.0.1:9666 --out-dir /path/to/out
# 如需显式指定串口目标，--port 传串口名（如 <serial-port>），网页回环地址用 --url
```

所有请求均先过 `assertReadOnlyRequest` 白名单校验，并附带请求头 `X-Moss-Bench: readonly`（记录 `ProcessTrace` 来源并由后端只收紧、不授权：遇运动/出光/发送直接返回 409 `bench_readonly_blocked` 且设备零写入，急停 `0x18` / 停止 / 取消 / 只读 `status` 照常放行）。

## 3. L2 真机空跑测试（`laser-dryrun-bench.mjs`）

前提：
1. 用户已在 MOSS 桌面端连接好激光机，无运行中或待确认停机任务；
2. 用户已在 MOSS 桌面端「AI 中心 › AI 测试与验收 › 激光雕刻机测试」打开 **「允许 AI 真机空跑测试（不出光、限速）」** 开关（可设限速上限 `300–5000 mm/min`，默认 `2000`，60 分钟自动关闭）。

```bash
node scripts/laser-bench/laser-dryrun-bench.mjs
node scripts/laser-bench/laser-dryrun-bench.mjs --scenario dryrun_framing,dryrun_text_small
```

- 后端最底层（`DryRunTransport` + 发送预检 + SD 上传路径）强制所有 `S` 改写为 `S0`、任务开头补 `G21 G94 G1 M5 S0 F<折算上限>`、`G0`（含 `G53 G0`）改写为 `G1 F<折算上限> S0`、裸 `G53` 与复位后裸坐标行补 `G1`、`F` 钳在折算上限（`dry_run_max_feed_mm_min / 2`，留足 200% 最大进给倍率余量）；急停 `0x18` 与实时倍率照常可用；行程与越界检查照常生效。
- 空跑期间，发送预检直接拒绝含 `G28` / `G30`（回预存位置，按快速速度移动；返回 `dry_run_rapid_home_blocked`）、`G93`（反时间进给）、`G20`（英制单位）或外部固件文件/宏执行（`$LocalFS/Run`、`$Macro`、`$RM`、`$N0=`/`$N1=`、外部 `$SD/Run`）的文件，传输层兜底遇到时替换为无运动注释 `; dry-run blocked <code>` 并记录带来源标签的告警；仅保存坐标不运动的 `G28.1` / `G30.1` 放行。
- **`$H` 机械回零说明**：`$H` 按固件自身配置的回零速度移动，空跑模式下保持放行（前提是固件 `$22=1`；FluidNC 固件内配置的 `macros.after_homing` 等本地宏受控制器自身配置约束）。
- **后端版本与门禁能力核验**：L2 预检与统一命令 `scripts/ai-test.mjs` 均强制检查 `/api/system/info` 返回 `laser_bench_dry_run_enforced === true`；缺失或为假时（旧版 MOSS）一律阻断、提示“请先更新 MOSS”，零运动请求。
- 全部请求附带 `X-Moss-Bench: dryrun`，在完整过程记录中标为 `source: "ai_laser_bench_dryrun"` /「AI 激光测试 · 空跑」并由后端强制收紧：若空跑开关未开、满 60 分钟到期或中途被用户关闭，后端对一切运动、出光与发送动作（含建连后复核防间隙）返回 409 `dry_run_required` 且设备零写入；严格模式拒建审批返 409 `bench_approval_not_supported`；头格式错误或重复返 400 `bench_tag_invalid`；空跑开启期间所有激光记录（含手动操作）另标 `dry_run: true` /「空跑模式」。
- **中止锁与停稳核验**：收到 `dry_run_required`、异常、`SIGINT`/`SIGTERM`、外部取消或任一作业未确认停稳时，统一请求入口立即锁死所有运动/发送/续雕/点动/倍率请求并退出轮询；清理仅经独立停止/只读白名单客户端对本脚本自己启动的作业发 `stop_framing` / `cancel`。走边框在发请求前即预登记待确认作业，超时/断线/中断均不删登记，仅按发送前后 `/api/jobs/stop-targets` 差集与规范化目标唯一认领（认不准绝不代停他人作业）；作业是否停稳严格以 `/api/jobs/stop-targets`（不在运行也不在待确认停机列表）及 `send_result.phase !== "result_unknown"` 为准，未确认停稳时立即停止余下场景并在报告首部醒目提示“**机器可能仍在运动，请人工确认**”。
- **严格校验与防误报**：脚本拒绝不认识的参数、缺值 `--scenario` 与不存在的场景名且不碰设备；实际执行场景数为 0 按非 0 退出。状态检查对有效功率样本（`FS:` `S`）与有效速度样本（`FS:`/`F:` `F`）分别独立计数，任一为 0 均判失败；最终 `Idle` 必须来自收尾专门状态查询（HTTP 成功、业务成功、解析成功且晚于最后一次动作），绝不拿历史 `Idle` 充数；`pollWorkflow` 超时显式失败，4 次实时倍率逐次核验成功；断点不可用、取消前已完成或 `$22=0` 均按 `NOT_TESTED`（未测）回报而非通过。
- 覆盖场景：走边框（含暂停/继续）、约 `20×10 mm` 原点附近小文字任务、取消与断点续雕、点动与回原点、机械回零（仅 `$22=1` 时）、实时倍率；场景结论区分 `PASS` / `FAIL` / `NOT_TESTED` 并同步回报给 `scripts/ai-test.mjs`。

## 4. 图形几何准确性比对（`laser-geometry-bench.mjs` / `laser.geometry`）

`laser.gcode` 只验证刀路生成与 SHA-256，不检查图形本身是否刻反、漏块、尺寸偏移或孔洞被填。`laser.geometry` 在隔离 `moss-host` 与真实 Chromium 浏览器中验证「刻出来的图形到底对不对」：

- **独立参照物**：原始 SVG 由浏览器原生渲染成高分辨率像素图（不复用 `extractSvgVectors` 输出或后端预览图）；画板基本图形由解析几何独立生成；文字使用同一系统字体文件在浏览器独立渲染；图片直接使用源图像素。
- **独立 G-code 解析**：`gcode-geometry.mjs` 独立解析 `G0/G1/G2/G3`、`G90/G91`、`G20/G21`、`G92`、`M3/M4/M5`、`S` 与模态，仅统计真正出光段；遇不认识的运动指令报错不跳过。
- **比对维度与 r139 / M1 / M5 规则**：尺寸、位置、D4 方向（镜像 / 上下颠倒 / 旋转）、轮廓双向最大距离（漏刻 / 多刻）、填充按光斑宽度还原且应刻参照物同步按光斑半宽外扩后比漏刻 / 多刻面积（总面积容差收紧至 4%，文字 5%）与孔洞 / 白色遮挡留白、漏图形 / 多图形；按主扫描角 + 多方向连续链排除 + 等距行族区分扫描线与描边，任意方向落在合并后外边界内部的非扫描描线均判重复刻（上限 0.50 mm）；遵循 r139 白色规则与 r143 合并描边规则。
- **新鲜度与真实 G-code 破坏自检（M3 / M4）**：记录 `moss-host` 构建时间，若 `crates/` 或 `apps/moss-host` 存在更新的源码则直接返回 `not_tested`（退出码 `3`）并提示重编，不拿旧程序结果报通过；加 `--self-check` 可对 24 项真实跑出的 G-code 逐项执行水平镜像（自动列明并跳过本身左右对称的图形，不计通过）、放大 3%、平移 1 mm、删连续出光、多加一线 5 类破坏变异并汇报「抓到 / 应抓到」。
- **内置 24 项用例**：画板 12 项（矩形、圆、旋转、圆角、带孔填充、重叠填充、重叠填充压白块、无描边底板、白色遮挡填充、白色轮廓、白色切割、开放线条）、自绘 SVG 8 项（`viewBox`+毫米、嵌套变换、3 层奇偶孔洞、贝塞尔曲线与圆弧、`use/symbol`、CSS 类样式、镜像变换、带孔切割）、文字 2 项（`回R` 轮廓与保孔实心填充）、图片 2 项（不对称图案阈值光栅与轮廓）。
- **用户单文件 SVG**：支持 `--svg <文件>`、`--style <canvas|outline|fill|cut>`、`--width <mm>`；被 SVG 导入明确跳过的内容（未转曲文字、外链/位图 `<image>`、外部/循环/超限 `<use>` 等）逐项列为「没刻，原因是…」，绝不算通过也不悄悄忽略；归档只记文件名，不记本机绝对路径。

```bash
# 通过统一入口运行全套 24 项内置比对（证据等级 software）
node scripts/ai-test.mjs run laser.geometry

# 连同真实 G-code 5 类破坏自检一起运行
node scripts/ai-test.mjs run laser.geometry --self-check

# 仅跑指定内置用例，或检验单个用户 SVG
node scripts/ai-test.mjs run laser.geometry --case draw_white_occlusion_fill,svg_evenodd_holes
node scripts/ai-test.mjs run laser.geometry --svg demo.svg --style fill --width 40
```

## 5. 归档结构与退出码

每次运行在仓库外的 `<runtime-or-tmp>/laser-bench/{sim,geom,readonly,dryrun}-<run-id>/` 生成全脱敏归档：

- `steps.jsonl`（L0/L1/L2）/ `cases.jsonl`（几何比对）：每步请求或每用例指标、跳过内容与结论
- `serial.log`（L0）/ `firmware.json`（L1）/ `status-reports.jsonl`（L2）
- `gcode/`（L0 与几何比对）：每个任务的 `.gcode` 副本（L0 另附 `.sha256.json`）
- `diffs/`（几何比对）：每个用例一张三联分色差异图 PNG（左：应刻参考 ｜ 中：实刻刀路 ｜ 右：绿命中 / 蓝漏刻 / 红多刻 / 橙重复）
- `invariants.jsonl`：每条不变量/检查项结果
- `timeline.jsonl` / `timeline.txt`：时间窗内截取的 `ProcessTrace` 片段
- `report.md`：按严重程度排序（安全类最高）的总览报告
- `summary.json`：机器可读摘要

**退出码**：存在安全类违反返回 `2`；存在一般失败、图形不通过或预检阻断返回 `1`；几何比对缺浏览器或 `moss-host` 返回 `3`（`not_tested`）；参数错返回 `4`；全部通过（含仅提示）返回 `0`。
