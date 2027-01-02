# `/api/workflow` 状态机、急停作废、测试标签与启动编号接口契约

> 所属总索引：[`api-contracts.md`](../api-contracts.md)（本文件保留原 `§3.6`、`§3.11b`–`§3.11d` 编号）。

### 3.6 `/api/workflow`

`action` 默认 `status`；`workflow_id`。支持的 action：

| action | 说明 | 失败 |
|---|---|---|
| `preview` / `plan` / `create` | 见下方「`preview` / `plan` / `create`」详述 | 见下方「`preview` / `plan` / `create`」详述 |
| `status` | 见下方「`status`」详述 | 400 / 404 `未找到 workflow` |
| `recent` | 见下方「`recent`」详述 | 400 `invalid_recent_filter` |
| `confirm_send` / `send` | 见下方「`confirm_send` / `send`」详述 | 400 / 404 / 409 / 503 |
| `frame` | 见下方「`frame`」详述 | 400 / 404 / 409 |
| `resume` | 见下方「`resume`」详述 | 400 / 404 / 409 / 503 |
| `cancel` | 置取消并走取消序列；不承诺物理停机。有活动发送或启动预约时一律放行；无活动发送且记录（含标定矩阵）已 `completed` 时拒绝 400 `workflow_completed`，保留 completed 与逐行确认记录，提示如设备仍在运动请走急停（2026-11-05） | 400 / 404 |

- **`preview` / `plan` / `create`（说明）**：
  - （注：HTTP 直接传 `workflow_id` 撞上在途或已有记录时仍一律返回 409 `device_busy`/`workflow_id_conflict`，绝不放开原地覆盖。MCP 的 `laser_workflow_tool(action=preview)` 会丢弃传入的旧编号并生成新记录；含刀路产物时由服务端冻结真实 64 位 `gcode_sha256`）新记录含 `origin`（2026-11-06：发起方 `CallerContext::label`——`desktop` / `voice` / `mcp_bridge` / `gateway` / `lan` / `loopback` 等，服务端填写，请求自带的 `_origin` 被丢弃；画板预览与采用反馈建议生成的新预览同样记录）、`draft`（布尔，默认 `false`）与统一展示名 `display_name`（文字取前 20 字去控制字符；图片与 G 码剥离目录路径及存盘 `<unix>_<sha10>_` 前缀取原文件名、去控制字符、拒绝 `.`/`..`、限 48 字；画板取请求 `name` 清洗限 48 字，缺省 `"画板作品"`；名字永不参与路径拼接）。
  - 支持可选草稿参数 `draft: true` 与 `replace_draft_id`（仅 `draft=true` 时允许，否则 400 `draft_required`；非布尔 `draft` 400 `invalid_draft_param`；非法 `replace_draft_id` 400 `invalid_replace_draft_id`）：替换始终分配**新** `workflow_id`（响应附 `replaced_draft_id`），在双分片锁（升序防死锁）与存储层单事务内校验旧记录处于 `preview_ready`、`draft=true` 且不在启动/发送中后原子插新删旧；
  - 旧记录在启动/发送中返回 409 `device_busy`，已转正/非草稿/非 `preview_ready`/标定记录返回 409 `workflow_id_conflict`，不存在或已被并发替换返回 404 `draft_not_found`，失败自动清理本次刚生成的孤儿文件；
  - 替换成功后在锁外通过独立只读连接（合并单遍扫描，不占写锁也不阻塞取消/急停）清理旧草稿登记在 `generated_assets/` 内、非内容寻址/上传缓存（保留 `img-src-*`/`img-pv-*`/`draw-src-*`/`draw-up-*`/`card-up-*` 与上传原图/原 G 码）且不再被任何存活 workflow/calibration 引用的文件。
  - 过期与超额未发送草稿清理覆盖 `preview_ready` 以及从未发送（无 `send_result`）的 `cancelled` 草稿（均要求 `draft=true`，默认 TTL 24 小时、保留上限 30 条，SQLite 通过 v29 草稿部分索引 `workflows_draft_updated` 仅扫草稿行），按 10 分钟周期限频执行并在新建草稿超出上限时立即触发。
  - `source_type=text` 时等价于 §3.4；
  - `source_type=image` 需要 `image_file`（已上传文件名，位于预览白名单目录）或 r77 新增的 `image: "latest_upload"`（仅解析运行目录 `uploads/` 中最近 30 分钟内普通图片文件，拒绝符号链接与任意路径；未上传返回 400 `no_uploaded_image`、超时返回 400 `uploaded_image_expired`、非 `latest_upload` 返回 400 `invalid_image_source`；成功在 `artifacts.uploaded_image` 返回 `{file, display_name, uploaded_at, age_seconds, uploaded_ago}`）、`material`、`thickness_mm`（默认 3.0），可选（2026-11-06）`width_mm` / `height_mm`（成品尺寸，只给一边按原图比例，两边都给按比例放进该框）、`pixel_size_mm`（默认取材料库 raster 参数，0.05～1）、
  - `line_interval_scale`（2026-11-16 技术书 r41：行间距 = 材料推荐 `pixel_size_mm` × 倍数，0.5～3，与 `pixel_size_mm` 只能给一个；给了才在产物里回显同名字段；前端质量预设快速 / 均衡 / 精细用 1.5 / 不提交 / 0.8，直通时不提交）、`image_mode`（`auto` 默认：中间灰度占比 >20% 按 Floyd–Steinberg 抖动，否则 Otsu 阈值；`dither`（Floyd–Steinberg）/ `threshold`；2026-11-16 技术书 r38 对齐 LightBurn Image Mode 另增 `jarvis`（Jarvis–Judice–Ninke，照片推荐）/ `stucki` / `atkinson` / `ordered`（8×8 Bayer）/ `halftone`（每格平均灰度画面积对应的圆点）/ `newsprint`（逐像素网点，固定 45°、4 像素网格）/ `sketch`（Sobel 高通，只刻明暗交界）/ `grayscale`（变功率））、`threshold`（0～255，仅阈值模式）、`work_area_width_mm` / `work_area_height_mm`（默认 100）。
  - r38 可选项（缺省即旧行为）：`negative`（布尔，重采样后反相，透明背景反相后同样出光）、`pass_through`（布尔，直通：不重采样、网格即原图像素，行间距 = 成品宽度 ÷ 原图像素宽，须在 0.05～1 mm）、`dot_width_mm`（点宽补偿，≥0 且须小于实际行间距，每段出光两端各缩短一半）、`halftone_cell_mm`（网点网格 mm）或 `halftone_lpi`（每英寸网格数 2.54～508，二者只能给一个；都不给取 max(25.4/50, 4×行间距)，网格须在 2 个像素～10 mm）、`halftone_angle_deg`（-90～90，默认 45）、`gray_levels`（灰度级数 2～64，默认 16，含纯白不出光一级）、`gray_min_power_percent`（灰度最小功率 0～100%，默认 0，须小于本次功率；最黑一级 = 本次功率 `actual_params.laser_max_power`，其余级线性分布，同功率像素合并一段、S 值不超过本次功率）、
  - `midtone_gamma`（中间调 0.4～2.5，默认 1 不调整；在重采样与反相之后按 `255×(v/255)^gamma` 调整，大于 1 中间调更深、多出光，对所有转换方式生效，融合技术书 r107；r111 起图片预览按 `purpose=photo` 叠加这台机器的实测参数——优先机器 `photo`、没有再回退 `raster`，命中已登记机器时在 `artifacts.param_source` 标明来源；中间调按“请求显式 `midtone_gamma` → 这台机器 `photo.midtone_gamma` → 默认 `1.0`”取值，同时回显 `artifacts.midtone_gamma` 与 `artifacts.midtone_gamma_source:"machine"|"request"|"default"`，实际生效的最终 `midtone_gamma` 进入光栅 Stage 2 缓存键 `midtone_gamma_bits`，修改机器中间调后不会命中旧缓存）。
  - 误差扩散类转换（`dither` / `jarvis` / `stucki` / `atkinson`）2026-12-13 起一律蛇形扫描（奇数行从右往左、扩散核镜像），同一张图与旧版本的点阵不再逐点相同。
  - 抖动、网点与 `grayscale` 会把近白像素（灰度 246～255，按反相之后、中间调之前判断）当纯白不出光，免得照片白底刻出杂点、每行扫满整幅；`threshold`、`sketch` 与 `pass_through` 不处理，245 及以下的浅灰底仍按灰度出光。
  - 2026-11-17（技术书 r45）起可选 `fill_options` 的扫描子集（键同 §3.2 / §3.4 的 `fill_options`）：`overscan_mm`（省略或 `auto` 按速度与加速度自动算，下限 1 mm，此前固定 1 mm）、`acceleration_mm_s2`、`bidirectional`（默认 true；false 时只单向出光）、`scan_offset_mm` / `scan_offset_table`（双向扫描偏移，蛇形扫描时每行出光逆着行进方向挪一半；行首行尾的关光滑行夹在幅面内，图片占满行程宽度时最多缩短偏移的一半，不写负坐标；偏移的一半不能超过过扫描，否则 400），没写的键取材料库光栅条目随材料保存的值；
  - 结果另含 `scan_options:{overscan_mm, overscan_auto, bidirectional, scan_offset_mm, scan_offset_table, from_material}`，`frame_mm.max_x` = 宽 + 2 × 实际过扫描。
  - 透明像素按白色不出光；都没给尺寸时按像素间距换算原图，超出幅面（宽度另留两侧各 1 mm 过扫描）自动等比缩小并返回 `auto_fitted=true` 与 `fit_note`，显式尺寸超出直接 400。
  - 产物另含 `gcode_lines`（非空行数）、`gcode_bytes`（文件字节数，延迟物化冻结后补齐）、`gcode_materializing`（仅显式 `defer_gcode=true` 光栅预览返回 `true`，默认同步路径不返回）、`pixel_size_mm`（实际行间距，直通时为推算值）、`image_mode`、`threshold`、`auto_fitted`、`negative`、`pass_through`、`dot_width_mm`、`compact_modal`（仅显式 `compact_modal=true` 时回显 `true`，实验性紧缩模态 v2，**待真机实测评估**；默认 `false` 不改变既有逐字节输出）。
  - 图片光栅预览亦接受可选 `defer_gcode`（布尔，API 默认 `false`，工作台图片预览除轮廓模式外固定传 `true`；为 `true` 时后台有界池异步落盘 `.gcode` 并在 `confirm_send`/`frame`/`resume`/严格模式审批/两点对位/`/preview` 下载前强制阻塞等待冻结再重算物理 SHA-256，等待失败的错误码见本节表后说明）、`compact_modal`（布尔，默认 `false`）、
  - `origin`（2026-12-25 r145：对刀起点，`"lower_left"` 默认［省略 / `null` / 空串与改动前逐字节一致，不跟随全局文字起点］或 `"center"`［激光头对准用户看到的图片正中心，不含过扫描滑行区；光栅二值/灰度、轮廓、直通与 `defer_gcode` 延迟落盘全支持，开头写 `G92 X<中心X> Y<中心Y> Z0`，多遍遍间与结束前关光回到起点；`artifacts.origin`、`origin_note`、`frame_mm`（`center` 为 `[-w/2, +w/2] × [-h/2, +h/2]` 不含过扫描）与 `frame_hull_mm` 均以激光头起点为零点；老记录缺失 `origin` 按 `"lower_left"` 读］；非法值或非字符串返回 400）与 `midtone_gamma`（实际所用中间调，默认 1），网点模式另含 `halftone_cell_mm` / `halftone_lpi` / `halftone_angle_deg`，灰度模式另含 `gray_levels` / `gray_min_power` / `gray_max_power`（S 值，1000 标尺）/ `gray_min_power_percent`；
  - 预览图为实际雕刻的黑白网格（灰度模式按级显示深浅）；
  - `source_type=gcode` 需要 `gcode_file`（传 `origin="center"` 返回 400 明确拒绝，上传 G-code 起点由文件本身决定；r96 ①：用户上传 G-code 工作流含 `M7`/`M8` 时不因固件气泵能力阻断，若固件为 `Unknown`/`Absent` 或引脚指令不匹配，在 `artifacts.air_assist_notice`、`confirmation_snapshot.air_assist_notice` 与顶层 `air_assist_notice` 返回提示文案如 `"文件含气泵指令 M8，固件未报告气泵"`）；
  - 预览图与产物 `width_mm` / `height_mm` 由 `laser_core::gcode::preview_toolpath` 解析（2026-11-16 技术书 r41：跟踪模态 G0/G1/G2/G3、G90/G91、G20/G21、`G92`；XY 平面的 G2/G3 按 0.02 mm 弦高、每段 ≤10° 拆成折线，支持 `I/J`、`R`（负值取大于 180° 的弧）、顺 / 逆时针与整圆；单弧 ≤360 段、整份文件拆分点 ≤400 000，超出或半径无效、G18/G19 平面的弧只画首尾连线；`G53/G28/G30/G10` 行在预览里跳过。只影响画图与尺寸显示，发送前的范围复核仍用 `motion_extents`；两点对位生成的新刀路同样走这里）。生成产物、创建记录并冻结快照
- **`preview` / `plan` / `create`（失败）**：
  - 400 `invalid_draft_param` / `invalid_replace_draft_id` / `draft_required` / `未指定图片素材路径` / `找不到指定的素材图片文件` / `no_uploaded_image` / `uploaded_image_expired` / `invalid_image_source` / `未指定 G-code 刀路路径` / `找不到指定的 G-code 刀路文件` / `图片尺寸为0` / `成品尺寸 … 超出机器幅面` / `image_mode 只能是 …` / `negative 必须是 true 或 false`（`pass_through` 同）/ `dot_width_mm 不能为负数` / `dot_width_mm（点宽补偿）必须小于行间距 …` / `halftone_cell_mm 与 halftone_lpi 只能给一个` / `halftone_lpi 必须在 2.54 ~ 508 之间` / `网点网格须在 2 个像素 … ~ 10 mm 之间` / `halftone_angle_deg 必须在 -90 ~ 90 度之间` / `gray_levels 必须是 2 ~ 64 的整数` / `gray_min_power_percent …` / `直通模式的行间距 … 须在 0.05 ~ 1 mm 之间` / `pixel_size_mm 与 line_interval_scale 只能给一个` / `line_interval_scale（行间距倍数）须在 0.5 ~ 3 之间`；
  - 404 `draft_not_found`；409 `device_busy` / `workflow_id_conflict`
- **`status`（说明）**：
  - 返回记录（补齐 `display_name`）并叠加内存中的实时 `send_result`（`running, total_lines, lines_sent, target, phase, error, warnings?, progress_percent, estimated_total_seconds, remaining_seconds, remaining_text`）；
  - r77 起基于已校准的 `time_estimate.estimated_seconds` 与实时进度计算预计剩余秒数 `remaining_seconds` 与中文 `remaining_text`（估算或进度缺失时返回 `null` / `"未知"`，绝不编造；暂停时标明已暂停，终态 `completed` 剩余 0 秒）；
  - 2026-12-26（r147）起传可选 `launch_id` 时同步返回 `launch` 对象（`{launch_id, state, voided, record_id, approval_id, target, error, error_code, terminal_status, send_result}`，`state` 为 `unknown`/`materializing`/`waiting_approval`/`connecting`/`started`/`rejected`/`voided`/`finished`/`indeterminate`，本代次登记缺失时按 `workflow_id` 对照持久 `send_result.launch_id` 核对，不传时行为不变；该编号已确认结束，或记录已是 `completed`/`failed` 时，不再用收尾中的实时进度把顶层状态盖回 `sending`）。
  - 省略 `workflow_id` 时**不解析任何筛选或 `limit` 字段**（未知字段与旧工具参数如 `origin:"center"`、`status:"running"`、`limit:"10"` 一律忽略），固定返回最近 50 条非草稿记录、实时进度与中文 `speech` 摘要（r86 / r87：存在 `failed` + `send_result.phase="result_unknown"` 时开头提示有任务结果未知待确认，可续雕的 `cancelled` 标明 `可以从断点继续（resume）`，不可续雕标明 `不可继续走边框或发送`；`wf-…` 编号仅置于末尾 `（workflow_id：…，仅供调用工具，不要念出来）` 附注）
- **`recent`（说明）**：
  - 返回最近记录列表（每条均带 `display_name` 并叠加实时 `send_result`）、`limit`、`has_more` 与 `speech`。
  - **默认不返回未发送过的草稿（`draft=true`）**，非草稿老记录（无 `draft` 字段）照旧返回并自动补算 `display_name`。
  - 为避免与既有工具字段撞名，`origin`、`status`、`source_type` 一律忽略；
  - 可选参数：`limit`（1～200 整数，默认 50；传了越界或非整数等非法值一律回退默认 50、不报错）、`include_drafts`（布尔，默认 `false`）、`status_filter`（字符串或字符串数组，支持 `preview_ready`/`sending`/`completed`/`cancelled`/`failed`，`"all"` 或空串表示不筛）、`origin_filter`（字符串或字符串数组，支持 `desktop`/`loopback`/`lan`/`voice`/`mcp_bridge`/`gateway`/`approval` 以及别名 `xiaozhi`/`ai` 等价于 `["voice","mcp_bridge","gateway"]`）、`source_filter`（字符串或字符串数组，支持 `text`/`image`/`gcode`/`draw`）；
  - 其余非法筛选返回 400 `invalid_recent_filter`。`speech` 规则不变（r86 / r87）
- **`confirm_send` / `send`（说明）**：
  - 必须 `confirmed=true`；不接受请求自带的 `start_from_line`（400 `resume_line_not_allowed`）；可选 `launch_id`（2026-12-26 r147，格式 `lnch-<generation>-<nonce>`，详见 §3.11d；不带时旧调用行为不变）；
  - 可选 `require_dry_run: true`（2026-12-26：前端空跑确认框写“激光不会亮”时携带，建连前与建连锁存 `DryRunTransport` 后、发第一行之前均复核空跑仍开启，空跑已关或到期返回 400 `dry_run_required_but_disabled` 且不向设备发送任何指令，不带时行为与原有一致）；
  - 门禁顺序：记录存在 → 状态可发送（`sending/completed/failed/cancelled` 拒绝，`workflow_not_sendable`）→ 必须具备冻结 64 位 SHA-256 的有效快照（缺 SHA 的老数据一并拒绝，`confirmation_snapshot_missing`/`send_gate_rejected`）→ **持单 workflow 分片锁与启动预约复核记录存在且可发送，若为草稿则原子转正（`draft=false`、`promoted_at`）并挂上 RAII 回滚守卫后继续**（若后续在发送线程真正启动前发生任何失败［如 SHA 不符、机器绑定不符、设备连不上、行程/气泵/行校验拒发等］，在释放启动预约前于分片锁内自动恢复 `draft=true` 并清除 `promoted_at`；
  - 仅当发送线程真正启动或严格模式返回 202 `approval_required` 等待桌面审批时保持转正，待批文件继续受保护且审批被拒/过期后不恢复；转正及回滚窗口期间任何并发草稿替换或再次开刻均被 409 `device_busy` 拒绝，若草稿在进入锁前已被替换则返回 404 绝不误刻新草稿）→ 物理文件 SHA-256 重算一致（`send_gate_rejected`）→ 机器绑定复核（预览用了机器专属数据时按本次发送目标解析机器，同一 `machine_id` 放行，不一致返回 409 `preview_machine_mismatch`）→ 设备连接（开连接即入活动任务表）、
  - 握手、`$CD`、物理二次 SHA-256 与行程复核、**气泵能力实时复核**（r95 / r96 ①：按 `workflow_air_gate_policy` 判断工作流来源——画板生成 `source_type=draw` 及画板两点对位派生的刀路含 `M7`/`M8` 时，在行程复核之后、`$X` 解锁前核对当场 `$CD` 能力，非 `Present` 或指令不符返回 400 `air_assist_unavailable` 并提示“请重新做一次连接检查，或把该层气泵关掉”；用户上传 `source_type=gcode` 工作流照旧放行，不符时在严格模式审批摘要与 `send_result.air_assist_notice` 给出提示）、预检、行校验（§1 增补：拒绝未配对或嵌套圆括号注释、控制字符（含注释内的单独 `\r`、`0x7F`）、块删除符 `/` 与行内 `%`，以及任何 `$` 系统指令与 `[ESP...]`，均为 400 `gcode_line_invalid`）→ 同设备无在途作业（409 `device_busy`；宿主退出时 503 `host_shutting_down`）。
  - 通过后后台逐行发送，响应 `status=sending` 与 `send_result`（空跑模式开启时将功率改写为 `S0` 并限速，但原样保留 `M7`/`M8`/`M9` 气泵开关，r95 ④）。
  - 可带 `offline_sd=true`（或 `send_mode=sd_offline`）走 SD 脱机模式（仅网口；固件不返回文件哈希时不执行 `$SD/Run`，任务记为 failed，2026-10-14）；SD 脱机上传端口取 `network_http_port`，其次 `http_port`，都缺省时为 80，给出的值必须是 1..=65535 的整数，否则在连接设备前返回 400 `sd_http_port_invalid`，不截断、不回落到 80（2026-11-05）
- **`frame`（说明）**：
  - 按预览走边框（2026-11-18，技术书 r51；r78 同步走边框形状）：必须 `workflow_id` 与 `confirmed=true`（缺确认 400 `confirmation_required`）；带非 0 `power` 400 `framing_light_not_allowed`。
  - 门禁：记录存在（404 `workflow_not_found`）→ 状态可发送（同 `confirm_send`，`workflow_not_sendable`；对 `draft=true` 草稿照常可用且**不会让草稿提前转正**，两点对位 `/api/registration/preview` 与反馈采纳 `/api/feedback/accept` 同样对草稿可用且不提前转正原草稿）→ 物理刀路 SHA-256 重算一致（`send_gate_rejected`）→ 记录有有效 `artifacts.frame_mm`（否则 400 `framing_not_available`，如导入 G-code）。
  - 范围只取预览冻结的 `frame_mm`（以及全局 `laser_framing_shape == "hull"` 时取服务端冻结的 `artifacts.frame_hull_mm`，缺失或校验未过自动回落为外接矩形），请求自带的 `min_*` / `max_*` / `outline` / `feed_rate` 一概不用；
  - 服务端固定 `relative_to_head=true`、`power=0`、`feed_rate=2000` 后交给 §3.13 `/api/device/framing` 同一套处理（参数校验、R3 授权、语音授权、设备占用、Idle 预检、活动作业 `framing-…`）。
  - 严格模式下按走边框（`ApprovalKind::Framing`）建审批（含生效 `outline`），批准后按冻结的范围重放 `/api/device/framing`。
  - 成功 `result` 在走边框结果上加 `workflow_id`、`framing_shape`（`"box"|"hull"`）、`next_actions`、`hint`；不改记录状态，可再走或接着 `confirm_send`。
  - 内置语音（`laser_host::voice_tool_call`）不等走完：边框一开始走（出现新的活动作业 `framing-…`）就回话，走边框在后台照常执行，用户途中可暂停 / 继续 / 停止（§3.13，2026-11-18 r52）。
  - 走边框途中由语音 / 小智 / 网关对一份 workflow 调 `cancel`，且唯一的活动作业是还没在停止的走边框、这份 workflow 存在且在等待发送（不在启动或发送中）：停的是走边框（同 `stop_framing`），预览保留，响应 `detail.framing_stopped`；界面、空编号、正在启动或发送的任务照常取消。
  - 内置语音放弃等待（20 秒内没开始）后同一次请求不再开始，409 `short_job_abandoned`。
  - 门禁另含材料安全复核（400 `material_safety_blocked`，同 `confirm_send`）；`power: null` 视为没给
- **`resume`（说明）**：
  - 可选 `launch_id`（r147，详见 §3.11d）与 `require_dry_run: true`。
  - 仅在停机记录拥有设备直接证实的执行边界（`resume_boundary_source="device_hold_ln"` 且 `lines_completed==resumable_from_line>0`，由 `use_line_numbers: true` 加顺序 `N` 行号后经 `Hold:0\|Ln:K` 确认 `K-1`，禁止裸用入队 ACK `lines_sent` 或缓冲估算）且 `can_resume=true` 时才可续传（进度不能证实时取消后 `can_resume=false`、拒绝续雕）；
  - r112 起空跑模式下产生的断点在 `send_result` 记录 `dry_run=true`，当空跑关闭或到期时，对外 `status`/`recent`/SSE 投影 `can_resume=false` 并附 `resume_blocked_code="resume_from_dry_run_blocked"` 与 `resume_blocked_reason="这个断点是空跑时记的，请从头重新发送"`，`action=resume` 返回 400 `resume_from_dry_run_blocked` 且不连接设备；
  - 空跑仍开启时才允许按空跑续雕（锁存 `DryRunTransport`，全行 `S0`）；丢弃客户端自报 `_origin_mpos`/`_artifacts`/`_require_dry_run`；
  - 要求 `confirmed=true`、**结构化规范连接目标（兼容 `127.0.0.1:23`、`tcp://127.0.0.1:23`、`COM3@115200`、`serial:COM3:115200` 等价写法）与原任务一致**、快照与物理刀路 SHA-256 在 `$X` 解锁前校验一致、记录未全量完成，且非 SD 脱机模式（`mode=sd_offline`、缺/异目标/缺断点/缺安全来源/缺协调 `MPos` 返回 400 `workflow_not_resumable`）。
  - 设备明确处于无物理报警引脚阻断的 `<Alarm>` 时才经 `verify_job_ready_for_resume_cancellable` 发送 `$X` 解锁（`Unknown` 禁止自动解锁）；
  - 续发前按首轮开工记录的 `origin_mpos` 与当前 `MPos` 重建 `0x18` 清空的 `G92` 坐标偏移（依赖 `G92`/`G91` 物理锚点却缺 `origin_mpos` 或 `current_mpos` 时阻断），在 `M5 S0` 下 `G0` 预定位至断点坐标并恢复 `F`/`M3`/`M4`/`G90`/`G91`、气泵模态（追踪 `M7`/`M8`/`M9`：断点落在开气泵层内时在回到断点恢复进给后、出光前补发 `M7`/`M8`，落在关气泵层内则确保 `M9`，r95 ②）及首条切割行的模态 `S`，不篡改原刀路计数（2026-11-18）

严格模式（`MOSS_FUSION_STRICT=true`，§5 桌面会话）下，`confirm_send` / `send` / `resume` 在上述门禁之后、连接设备之前追加授权检查：桌面会话照常执行；小智桥接 / 局域网 / 网关返回 202 `result.status="approval_required"`，记录状态不变；本机回环无会话返回 403 `strict_mode_blocked`。标定矩阵发送（§3.8）与文字任务发送（§3.5）相同。

内置语音的 R3 调用开启严格模式时返回 202 `approval_required`。关闭时，工具入口核对口头同意（忽略空值字段并兼容 `confirmed` 字符串，拒绝原因区分未连接、任务不存在、参数多余、外部内容与等用户确认；60 秒期限只在消费那一刻判断，不因刀路落盘校验重计），发送和走边框在 `require_r3_authority` 复核实时有效性，授权通过后到建连之间不再复查 60 秒、新预览与严格模式，仅复核急停纪元与会话撤销。口头同意失效或仅申请审批的请求在转发途中遇到严格模式关闭时，返回 409 `detail.error_code="confirmation_required"`，不连接设备；后端明确拒绝（如行程超限）会消耗本次同意，须重新确认。

`defer_gcode=true` 的预览在后台落盘冻结前被等待时（`confirm_send` / `send`、`resume`、`frame`、严格模式审批、两点对位与 `/preview` 下载），等待失败另返回：409 `gcode_materialization_cancelled`（被同一发起方、同一机器、同一素材生成更晚的预览取代；被取代的预览生成时照常返回 200，到这一步才报错）、500 `gcode_materialization_failed`（后台写文件失败）、504 `gcode_materialization_timeout`（60 秒内未落盘）。三者都不连接设备，重新生成预览即可。

未知 action → 400 `未知 workflow action`。`update`、`feedback`、`regenerate` 不是 workflow action：反馈调参与重生成是独立 MCP 工具。响应经 §1.4。

### 3.11b 急停作废之前的请求：`estop_pressed`（2026-12-24，技术书 r137）

- 请求收到之后、启动之前，目标设备按过急停（或有人发过没说明目标的急停）时，不连接设备并返回 409，`result` 为“已按急停，本次未发送，请重新确认”，`detail.error_code` 为 `estop_pressed`。
- 适用于 `/api/workflow` 的 `confirm_send` / `send` / `resume` / `frame`、`/api/text-task/send`、`/api/material-lab/send`、`/api/device/framing`、`/api/device/pointer-fire`、`/api/device/link-check`，以及 `/v1/approvals/{id}/approve`（此时审批保持 `pending`，`detail.approval` 带回当前审批）。
- `/api/safe-action` 的运动、解锁、提高倍率与继续走边框同样拒绝，沿用该接口的格式：HTTP 400、`detail` 为字符串 `estop_pressed`。重新提交即按新请求处理，不需要等待。
- 启动之后才按的急停仍是原来的 `workflow_cancelled` / `framing_cancelled` 等。

### 3.11c 测试标签收紧门禁：`dry_run_required` / `bench_readonly_blocked` / `bench_approval_not_supported` / `bench_tag_invalid`（2026-12-25，技术书 r140）

- 请求头 `X-Moss-Bench` 由 `routes.rs` 与 `server.rs` 共用 `parse_bench_header` 解析，**只收紧、绝不授予任何权限**，不带该头的正常请求行为完全不变。
- 命中以下会让机器运动、出光或发送指令的入口时：`/api/workflow`（`confirm_send` / `send` / `resume` / `frame`）、`/api/text-task/send`、`/api/material-lab/send`、`/api/device/framing`、`/api/device/pointer-fire`、`/api/device/link-check`、`/api/safe-action`（除只读 `status`、急停/软复位、`pause`/`stop_framing`、`laser_off` 及 `dry_run=true` 计划预览外的全部动作），以及 `/v1/approvals/{id}/approve`（激光类审批，拒绝时不消耗审批并在 `detail.approval` 带回当前审批）：

- **`X-Moss-Bench: dryrun`**：
  - 要求空跑模式在入口与建连锁存 `DryRunTransport` 后均处于已开启/已锁存状态（`DeviceTransport::is_dry_run_latched`，默认 `false`）；未开启、满 60 分钟到期或建连间隙关闭时拒绝，返回 HTTP **409**、`detail.error_code = "dry_run_required"`，零字节发往设备（运行中活动任务上的实时倍率与继续走边框同样复核原任务句柄已锁存空跑策略）。
  - 后端在 `GET /api/system/info` 与 `POST /api/settings` 中返回 `laser_bench_run_lease: true`，供 L2 空跑脚本与统一命令 `scripts/ai-test.mjs` 拒连不带后端强制门禁的旧版 MOSS。
- **`X-Moss-Bench: readonly`**：无论空跑开关是否开启一律拒绝，返回 HTTP **409**、`detail.error_code = "bench_readonly_blocked"`，零字节发往设备。
- **严格模式不创建审批**：携带 `X-Moss-Bench` 头且在严格模式下会触发桌面审批的运动/发送请求（如已配对局域网、语音、网关）直接返回 HTTP **409**、`detail.error_code = "bench_approval_not_supported"`，不创建审批记录，避免审批丢标签并在空跑到期后以正常功率重放。
- **非法或重复请求头（fail-closed）**：`X-Moss-Bench` 头存在但值为空、无法识别、含逗号多值或出现多个头时，对运动/发送类请求返回 HTTP **400**、`detail.error_code = "bench_tag_invalid"`，零字节发往设备；对空跑设置开关同样返回 403 `bench_cannot_toggle_dry_run`。
- 急停 `0x18`（`emergency_stop`）、软复位（`soft_reset`）、停止/暂停（`pause` / `stop_framing`）、取消（`/api/workflow cancel`）、关激光（`laser_off`）、只读 `status` 与连接探测（`/api/connection/check`）及预览生成在任何 `X-Moss-Bench` 头（含无效头）下均照常放行。

#### L2 空跑授权（r144，2026-12-26）

仅本机回环或桌面，统一 `POST /api/bench/run/{action}`，带 `X-Moss-Bench: dryrun`，不记过程记录。旧版缺少 `laser_bench_run_lease: true` 时禁止执行。授权不能代替空跑开关、确认、审批或任何发送门禁。

| action | 请求及结果 |
| --- | --- |
| `start` | 空对象。要求开关生效、已完成握手、实时 Idle 且无阻断引脚、无启动中、运行中或待确认作业，全进程仅一轮。返回 `result.{run_id,lease_ms}`，随机 128 位十六进制编号，租期 3000 ms。 |
| `heartbeat` | 本行及以下操作和所有带 dryrun 标签的运动均须携带唯一 `X-Moss-Bench-Run: <run_id>`。到期前才可续约。 |
| `status` | 不续约。与心跳、结束、计划取消共用 `result.{valid,reason,active_job_id,ready,last_status_report,actions:[{action,job_id,stopped}],stopped}`。仅保留最近一轮，未确认停稳一律为 false。 |
| `end` | 幂等作废并触发停止，可继续查询。原因包括 `ended`、`estop`、`heartbeat_timeout`、`dry_run_closed`、`cancelled`、`not_sent`、`motion_failed`、`no_active_job`、`persist_failed`、`result_unknown`、`stop_unconfirmed`、`shutdown`。 |
| `checkpoint` | 仅取消本轮正在发送的作业，旧授权立即失效。保留设备行号和待确认停机机制。操作者在界面确认停机后可带原编号调用 `start` 领取新编号，期间目标或急停纪元变化则拒绝。测试标签不能调用 `acknowledge-stop` 代为确认。 |

空跑安全动作登记后，若预检失败且能确认未尝试写入动作指令，返回“本次空跑动作没有发送”，撤回该项登记并以 `not_sent` 作废授权。保留此前动作的记录。`stopped` 仅描述本轮作业，不能据此推断设备当前空闲。已尝试写入但结果不明时，保留动作和待确认停机提示。

授权校验失败返回 409 和 `detail.error_code`。缺失、重复或畸形编号为 `bench_run_required`，编号不匹配为 `bench_run_invalid`，过期或已作废分别为 `bench_run_expired`、`bench_run_revoked`，目标或活动句柄不匹配为 `bench_run_target_mismatch`。开始时可能返回 `bench_run_busy`、`bench_not_ready`、`bench_not_idle`，计划取消无对应活动作业为 `bench_job_missing`。停止、查询与急停不要求编号。

### 3.11d 启动编号与原子作废：`launch_id`、`/api/launches/*`（2026-12-26，技术书 r147）

为消除开刻/续刻/试刻请求无回音时靠计时猜测“机器未启动”的过早解锁风险，`/api/workflow`（`confirm_send` / `send` / `resume`）、`/api/text-task/send` 与 `/api/material-lab/send` 支持可选 `launch_id`（格式 `lnch-<generation>-<nonce>`，非法返回 400 `invalid_launch_id`；不带时语音、MCP 与旧页面行为不变）：

- **全链路登记与持久核对**（与 `launching_workflows` 同锁复用同一取消令牌，不改数据库表结构）：
  - 后端在收到请求即登记 `materializing`（等刀路落盘）→ `waiting_approval`（严格模式 202 待审批）→ `connecting`（正在建连预检）→ `started`（工作线程已提交启动）→ `finished`（已结束，含本次 `terminal_status` 与 `send_result`）或 `rejected` / `voided`。
  - **先存后出光**：首次开刻、续雕、试刻（带不带 `launch_id` 都一样）在启动发送线程之前，持记录转换锁把记录写成 `sending`（本次 `launch_id`、目标、起始行；整份替换上一次的 `send_result`，旧断点同时失效，历史编号留在 `launch_ids`）。
  - 读或写失败返回 500 `workflow_persist_failed` / `calibration_persist_failed`，设备收不到任何刀路行，编号记 `rejected`；作废先到或线程创建失败时，仅撤回仍属于本次发送且未被改动的字段。还原失败会在本进程后续查询或再次开刻该记录时重试。
  - 试刻创建、选格和读卡均持同一记录转换锁，按最新记录局部写回。
- **启动代次**。每次启动时服务随机生成 128 位代次，`GET /api/system/info` 的 `result.launch_generation` 返回 32 位小写十六进制串。客户端先取得代次，再为每次请求生成随机串（8～64 位字母、数字、下划线或短横线）。异代编号含旧版时间戳编号，启动返回 409 `launch_before_restart`，查询与作废均答 `indeterminate`，不登记。前端使旧代次失效，须重新确认并取得新代次，不自动重发。未带编号的调用不变。
- **本代次内保留全部编号的结论**。重复启动返回 409，处理中为 `launch_in_progress`，已拒绝或已结束为 `launch_already_settled`，已作废为 `launch_voided`。内存仅保留最近 512 次结束的完整发送详情，详情缺失时给出 `launch_terminal_unavailable`，`send_result` 为空。编号没有时钟偏移、有效期或淘汰水位。
- **查询**。
  - `GET /api/launches/status?launch_id=<id>&record_id=<rid>` 的 `record_id` 可选。
  - 工作流与试刻状态接口携带 `launch_id` 时按任务编号返回 `result.launch`，字段见 §3.6。实时进度须同时匹配启动编号与活动作业实例。
  - 请求的记录号与登记冲突时，查询和作废均答 `indeterminate`，不返回进度，不取消其他任务。
  - 历史详情缺失时顶层和内层均清空发送结果，不借用后一次的进度。本代次没有登记时核对持久记录。
  - 已结束的返回 `finished`，只剩历史编号时终态与进度均为空。
  - 仅在成功读到完整编号历史且确认不含该编号时返回 `unknown`。
  - 缺记录编号、读库失败、记录不存在或历史被截断而无法核实时返回 `indeterminate`，`voided` 为 false。
- **原子作废**。`POST /api/launches/void` 接受 `{launch_id, record_id?}`，局域网已配对客户端可用，不经过程记录排队。未登记且满足上述 `unknown` 条件，或尚在准备、等待审批时才直接作废，并取消关联请求或拒绝待审批。建连中设置作废请求并有界等待，已启动或已结束则如实返回。不能证实未启动时不得宣称已作废。
- **审批监听与重复刻**。各编号独立跟踪。明确拒绝或作废立即结束，后端仍答 `waiting_approval` 时由后端判到期（最多等 15 分钟），断网到期仍无法核实时按不确定登记。明确开刻后清除该任务的不确定标记。写字照片、画板和 AI 预览窗在确认及提交时均检查冻结的图案指纹和刀路 SHA，任一命中即要求换料或挪位置确认。正常断点续雕仍须原位确认。
