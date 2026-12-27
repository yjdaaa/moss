# 材料实验室、试刻标定、工时校准与路线开关接口契约

> 所属总索引：[`api-contracts.md`](../api-contracts.md)（本文件保留原 `§2.3`、`§3.7`–`§3.11` 编号）。

### 2.3 `/material-lab` 初始数据来源（已决定 2026-09-14：新增 `GET /v1/material-lab/bootstrap`）

决定：不再在 "组合 17 路由" 与 "新增 /v1" 之间二选一，直接新增 `GET /v1/material-lab/bootstrap`，作为材料实验室页面唯一的首屏初始化接口。理由：组合 4~5 个接口拼首屏必然出现分批到达导致的闪烁与竞态，且接口不定则阶段 6（API）与阶段 7（前端）无法并行。

- 响应包装与 `/api/*` 相同：`{"success": true, "result": {...}}`；`result` 为与旧 `__MATERIAL_LAB_DATA__` 语义等价的单个 JSON 对象，一次请求返回页面首屏所需全部数据（材料列表与选项、最近记录、运行时配置、串口列表等，以阶段 1 提取的字段清单为准）。
- 字段表（Rust 实现）：

  | 字段 | 类型 | 来源 | 说明 |
  |---|---|---|---|
  | `version` | int | 恒为整数 `1`（归档规格 §22 `version` 决定） | 不再透传文件值 |
  | `materials` | object | 材料库 `materials` 嵌套结构，与 `material_params_tool` export 同构，按 db-schema.md §3.6.2 冻结 | 主体数据；含内置预设，用户库文件缺失时即为预设，不是 `{}` |
  | `error` | string \| null | 材料库加载错误 | 文件缺失不是错误（`null`）；只有文件存在但无法解析或 `version` 无法归一化时非空，此时 `materials` 为空对象 |
  | `prototype` | bool | 固定 `false` | 保留 |
  | `defaults.network_host` | string | 固定 `""` | 不猜设备地址 |
  | `defaults.network_telnet_port` | int | 固定 `23` | |
  | `source_path` | string | `LASER_MATERIAL_PARAMS_FILE` 的文件名部分，未设置为 `""` | 任何请求不返回目录成分 |
  | `backup_path` | string | 固定 `""` | |

- 材料库文件缺失或未配置时返回内置 4 种材料，`error` 为 `null`。
- 前端 `/material-lab` 挂载时只调用本接口一次；后续增删改仍走现有 `/api/material-lab/*` 路由，成功后重新拉取 bootstrap 或局部刷新。
- 认证规则同 §5：回环地址免认证，非回环要求 bearer。只读接口，不涉及设备。

### 3.7 `/api/material-lab/preview`

| 字段 | 类型 | 必填 | 默认 / 规则 |
|---|---|---|---|
| material | string | 是 | |
| thickness_mm | float | 是 | >0 |
| laser_mode | string | 否 | `engrave`；`engrave/cut` |
| engraving_mode | string | 否 | `raster`；cut 时置空 |
| matrix_kind | string | 否 | `auto` 随 laser_mode；`raster/outline/engraving` → engrave；否则须 `engrave/cut` |
| rows、columns | int | 否 | 5、5 |
| power_min、power_max、speed_min、speed_max | int | 否 | -1 |
| passes、pass_min、pass_max | int | 否 | 0、1、0 |
| cell_size_mm、gap_mm、x0、y0、fill_step_mm | float | 否 | 5.0、2.0、0、0、0.8 |
| network_host | string | 否 | "" |
| network_transport | string | 否 | `telnet` |
| network_http_port、network_telnet_port、network_timeout | int、int、float | 否 | 设置默认 |
| wait_for_response、run_in_background | bool | 否 | true |
| test_type | string | 否 | `matrix`（默认，对齐 LightBurn Material Test）/ `interval`（对齐 Interval Test）/ `card`（综合测试卡，r108）；r40 起另有首次标定向导的测试图案 `scan_offset` / `overscan` / `kerf`（见下文）；其他值 400 `invalid_test_type`。2026-11-16 起 |
| laser_class | string | 否 | 仅 `test_type=card`：`diode_low`（二极管 5–10W，功率/速度同 matrix 推荐值 ±40%）/ `diode_high`（20W+ 二极管，功率 0.4–1.0×、速度 1.0–2.5×）/ `co2`（CO2 激光管，功率 0.2–0.7×、速度 1.5–4.0×）；请求未提供或为空时，仅在当前目标已连接时按机器名册读取该机器保存的 `laser_class`，未连接或未保存默认 `diode_low`；显式传 `power_min/max`、`speed_min/max` 时以请求为准，速度上限不超过固件 / 机器档案读到的两轴最大速度，功率夹到 `[1, 1000]`；非法值 400 `invalid_laser_class` |
| speeds | int[] | 否 | 仅 `scan_offset`：1～6 个速度（mm/min，1～100000）；缺省为推荐速度的 0.5 / 1 / 1.5 倍（取 100 整） |
| square_mm | float | 否 | 向导测试方块边长，5～50；`scan_offset` 10、`overscan` 15、`kerf` 20 |
| fill_options | object | 否 | 仅 `overscan`：同生成请求的 `fill_options`（没写的键取材料库条目），决定右块的过扫描与两块共用的双向扫描偏移 |
| x_axis、y_axis | string | 否 | 列 / 行参数：`power`（默认列）、`speed`（默认行）、`interval`、`passes`；两轴相同或非法值 400 `invalid_axis`；`interval` 只用于光栅填充（`laser_mode=engrave` 且 `engraving_mode=raster`），否则 400 `axis_not_supported`。`test_type=interval` / `card` 时忽略 |
| interval_min_mm、interval_max_mm | float | 否 | 0.08、0.16；线距轴或线距测试使用，须在 0.01..2 且 min ≤ max |
| passes_min、passes_max | int | 否 | `passes`、`passes`+2（不超过 10）；遍数轴使用，须在 1..10 且 min ≤ max |
| power、speed | int | 否 | 不在轴上时的固定功率（0..1000）/ 速度（>0）；默认材料推荐值（无推荐 400 / 1500） |
| line_interval_mm | float | 否 | 不在轴上时的填充线距（0.01..2）；光栅填充默认取材料推荐的 `pixel_size_mm`，轮廓 / 切割不用 |
| run_order | string | 否 | `risk`（默认，从烧蚀风险最低到最高）/ `grid`（旧的网格顺序）；其他值 400 |
| labels | bool | 否 | true：用内置单线字体刻行列参数值与轴标题 |
| label_power、label_speed、label_height_mm | int、int、float | 否 | 默认风险最低那格的功率（不超过 300）、该格速度（不低于 1500 mm/min，`card` 同时不超过机器最大速度）、3 mm（线距测试与综合测试卡 2.5 mm）；功率 0..1000、速度 >0、字高 1..10，否则 400 |
| cell_size_mm、cell_gap_mm | float | 否 | 12、4（线距测试 8、4；综合测试卡 8、3）；1..50、0..50（上表 Python 时代的 `cell_size_mm/gap_mm` 默认值已不适用） |
| work_area_width_mm、work_area_height_mm | float | 否 | 2026-11-28（技术书 r65 / r68 / r78）：可选机器有效幅面；缺省或 `null` 时按“后端机器档案手填行程 → 最近一次握手固件行程 → 默认 100 mm”取值；提供或取自记忆记录时均须为 `(0, 2000]` 有限数字（越界或非有限数 400），矩阵或向导测试图案整体外框超出时返回 400 `矩阵约 W×H mm，超出当前行程 X×Y mm…` / `测试图案约 W×H mm，超出当前行程 X×Y mm` |
| surface | bool | 否 | 为“表面通用”条目标定（只允许雕刻，切割 400）；记录 `surface_entry=true`，选格时写回 `surface` 条目 |

- Rust 实现：只生成不出光。
- 区间字段缺省或为 -1 时以材料推荐参数为中心取 ±40%；`rows/columns` 限 1..25（线距测试固定 `rows=1`，`columns` 为方块数 2..20、默认 9，传其他 `rows` 400）。
- 成功 `result` 为完整 calibration 记录：`calibration_id`（`cal-<ts>-<seq>`）、`status=prepared`、`cells[]`（`cell_number/id/row/column/x_mm/y_mm/size_mm/power/speed/passes/pixel_size_mm/line_interval_mm`，2026-11-16 起另有 `run_index`（第几个加工）、`x_label`/`y_label`（刻在样板上的值，功率为百分比））、`cell_count`、`width_mm`/`height_mm`（含标注的整体外框）、`gcode_file`、`gcode_sha256`、`confirmation_snapshot`、`time_estimate`、`web.gcode_download_url`，以及 `test_type`、`x_axis`、`y_axis`、`axes{x,y:{param,count,min,max,unit}}`、`fixed{power,speed,passes,line_interval_mm}`、`interval_min_mm/max`、`passes_min/max`、`cell_size_mm`、`cell_gap_mm`、`run_order`、
- `run_sequence`（按加工顺序的 `cell_number`）、`labels{enabled,height_mm,power,speed}`、`surface_entry`。
- `power_min/max`、`speed_min/max` 在该参数不在轴上时等于固定值。
- 记录写入 `calibrations` 表（无 SQLite 时写内存表）。

- **材料测试 / 线距测试（2026-11-16，用户决定对齐 LightBurn，“直接一起修改完在git推送”）**：`laser_core::material::material_test_cells` 按 `MaterialTestSpec` 生成单元格（`cell_number` 仍按行优先，`select-cell` 不变），`risk_order` 按单位面积能量 功率 × 遍数 ÷（速度 × 线距）从低到高排加工顺序（高速、低功率、宽线距、少遍数先刻），`layout_material_test` 在网格上方刻列值与列标题、左侧刻行值与竖排行标题（只标多于 1 格的方向），整体以激光头位置为左下角、坐标全 ≥ 0；
- `build_material_test_gcode` 先刻标注再逐格加工，单元格刀路写法与旧版相同，刀路超过 200 万行 400。
- `run_order=grid, labels=false` 时切割 / 轮廓矩阵的 G-code 与旧版逐字节相同；光栅矩阵的填充线距改为材料推荐值（旧版固定 0.2 mm）。
- 线距测试是一排 8 mm 填充方块（默认 0.08 ~ 0.16 mm、9 块），每块上方刻线距值，目标是相邻扫描线刚好相接。确认、存储、发送门禁与普通矩阵完全相同。

- **综合测试卡（r108，`test_type=card`，`laser_core::test_card`）**：只用于光栅 / 填充雕刻（`laser_mode=engrave` 且 `engraving_mode=raster`，否则 400 `axis_not_supported`），默认 5×5（可用 `rows`/`columns` 1..25 覆盖，默认单格 8 mm、间距 3 mm、字高 2.5 mm，便于在常见 100×100 mm 小幅面一次烧出）。
- 整张卡以左下角为原点、坐标全部 ≥ 0，由下至上依次排布四角 4×4 mm 实心定位标记（左下角右侧间隔 1 mm 附 1.5×1.5 mm 方向标记，离格子、标注与灰阶条均 ≥ 3 mm）、10 级 6×6 mm 抖动灰阶条（从左到右由白 255 到黑 0，第 0 级纯白不出光，按材料推荐线距或 0.1 mm 经 `dither_u8_flat_serpentine` Floyd–Steinberg 抖动并复用光栅扫描行写出器，自动过扫描已计入左右留白与返回尺寸）、≥ 4 mm 空隙、以及带单线标注的功率 × 速度格子。
- 灰阶条与定位标记功率 / 速度取本卡实际功率 / 速度区间中点（`diode_low` 缺省时即材料推荐雕刻参数，高功率二极管 / CO2 / 显式区间下仍落在当前区间与机器速度上限内）。
- 响应在 `matrix` 已有字段基础上增加 `laser_class`、`laser_class_source`（`"request" | "machine" | "default"`，标明此次综合测试卡激光器类型取自显式请求、机器名册还是默认值 `diode_low`）与 `card_layout{width_mm, height_mm, fiducials[{corner, x_mm, y_mm, size_mm}], orientation_mark{x_mm, y_mm, size_mm}, cells[{cell_number, x_mm, y_mm, size_mm, power, speed}], gray_strip{x_mm, y_mm, step_width_mm, height_mm, power, speed, pixel_size_mm, overscan_mm, steps[{index, gray, x_mm}]}}`（顶层 `cells` 与 `card_layout.cells` 同序同编号，`select-cell` 照常写回材料库）。
- 刀路约束：全文件仅开头一条 `G92 X0 Y0 Z0`，中途不再出现 `G92`；加工顺序固定为定位标记 → 标注 → 灰阶条 → 格子（沿用风险排序）；`laser_core::gcode::motion_extents` 范围不超过 `width_mm × height_mm`（含灰阶条过扫描）；通过 `laser_device::prepare_gcode_lines` 门禁且 S 值不超过本卡最大功率；落盘、冻结物理 SHA-256、存标定记录，沿用 `/api/material-lab/send` 发送，超出机器幅面 400。

- **首次标定向导的测试图案（r40，2026-11-16，`laser_core::wizard_patterns`）**：与矩阵一样只生成、落盘、冻结 SHA-256、存为 calibration 记录（`wizard_pattern:true`、`next_actions:["send"]`、`rows=1`、`cells[]` 带 `overscan_mm` / `scan_offset_mm` / `x_label`、`square_mm`、`pattern{…, hint}`、`labels.enabled=false`），发送照常走 §3.8 的确认与完整门禁；
- `select-cell` 对这三种记录返回 400 `pattern_not_selectable`（结果由用户量好后在向导里填写）。
- 记录另含 `matched_thickness_mm` 与如实的 `surface_entry`（2026-11-17 技术书 r43）：标明测试参数取自哪个材料库条目（雕刻在所选厚度没有光栅参数时回退到“表面通用”或最近厚度；切缝只认同厚度），向导的 `save_layer_options` 写回同一条目。

| test_type | 加工内容 | 参数来源 | 用户量什么、存到哪 |
|---|---|---|---|
| `scan_offset` | 一排实心方块，每块一个速度，偶数行往右、奇数行往左横扫，偏移 0，过扫描按速度与 `machine_motion` 加速度自动 | 材料库光栅条目的功率、线距（`power` / `line_interval_mm` 可覆盖）；无光栅条目 400 | 每块来回两行出光的错位（行行拖后填正数）→ 前端按速度并进本机填充设置的 `scan_offset_table`（跟机器走，不进材料库） |
| `overscan` | 两块实心方块：左块不过扫描，右块按当前过扫描；两块都用当前扫描偏移 | 同上；`pattern.overscan_mm` / `overscan_auto` 回显右块设置 | 右块两头是否发黑 → 发黑时建议填机器加速度或加大过扫描，`save_layer_options` 存进光栅条目 `fill_options.overscan_mm` |
| `kerf` | 沿 `square_mm`（默认 20）见方外框切 `passes` 圈，不做切缝补偿，`laser_mode=cut` | 该厚度的切割条目（功率、速度、遍数，可覆盖）；没有切割条目 400 | 切下来方块的边长 m → 切缝宽度 w = square − m，每边烧掉 w/2，切缝补偿 `kerf_mm = (square − m) / 2`（`laser_core::wizard_patterns::kerf_offset_mm`，±2 mm 内），`save_layer_options` 存进切割条目 `cut_options.kerf_mm` |

### 3.8 `/api/material-lab/send`

| 字段 | 规则 |
|---|---|
| calibration_id | 必填 |
| confirmed | **必须为 true**，否则 400 `发送测试矩阵需要 confirmed=true` |
| require_dry_run | 可选布尔（2026-12-26）；为 `true` 时表示用户确认的是空跑，建连前与建连后发第一行前核对空跑仍开启，已关闭或到期返回 400 `dry_run_required_but_disabled` 且不向设备发任何内容，不带时行为不变 |
| launch_id | 可选字符串（2026-12-26 r147）；格式 `lnch-<generation>-<nonce>`，随试刻发出并在 `/api/material-lab/status` 返回 `launch` 对象，详见 §3.11d；不带时行为不变 |
| connection_mode | `network`（默认）或 `serial` |
| serial 时 | `port \| serial_port`（空 → 400 `请选择或填写串口号`）、`baudrate` |
| network 时 | `network_host`（空且无默认 host → 400 `请填写设备 host/IP`）、`network_http_port`、`network_telnet_port`、`network_timeout`；`network_transport` 固定 `telnet` |
| wait_for_response、run_in_background | true |

- Rust 实现：与 `/api/workflow confirm_send` 同一套门禁——记录不存在 404 `calibration_missing`；`sending/completed/failed/cancelled` 状态 400 `calibration_not_sendable`；物理刀路 SHA-256 重算不一致 400 `send_gate_rejected`；预览用了机器专属数据且目标机器与绑定 `machine_id` 不一致返回 409 `preview_machine_mismatch`；
- 设备不可达/握手失败 400 `device_unreachable`/`device_not_ready`；同一设备已有在途作业 409 `device_busy`。
- 通过后由 JobWorker 后台逐行下发，响应 `status=sending` 与 `send_result{running,total_lines,lines_sent,target}`，终态由发送线程写回记录。
- `POST /api/material-lab/status {calibration_id}` 返回带实时进度的记录，供前端轮询；缺 id 400 `calibration_id 不能为空`，不存在 404 `未找到标定矩阵`。

### 3.9 `/api/material-lab/select-cell`

- `calibration_id` 必填；`cell_number` int 默认 0；`thickness_mm` float 默认 0.0；`material`、`laser_mode`、`engraving_mode`、`notes` string 默认 ""；
- r111 起新增可选 `save_to`（`"library"` 缺省 / `"machine"` / `"both"`）、`target`（可选连接描述，缺省时按请求连接字段 → 当前/记住连接 → `record.send_result.target` 确定目标机器）、`mode`（可选 `raster|outline|cut|photo`，缺省由 `laser_mode`/`engraving_mode` 映射）与 `midtone_gamma`（仅 `mode="photo"` 允许，0.4～2.5）。

Rust 实现：`cell_number` 必须在 1..cell_count；缺省的 material/thickness/laser_mode/engraving_mode 从 calibration 记录回填；非法 `save_to` 返回 400 `invalid_save_to`。
- `save_to="library"`（默认，与既有行为完全一致）：
  - 把单元格的 `power→laser_max_power`、`speed→feed_rate`、`passes`（及线距 `line_interval_mm`→`pixel_size_mm`，材料库里 `pixel_size_mm` 即填充扫描线距 / 光栅点距）以 `source=calibration`（线距测试为 `interval_test`）经 `manage(save)` 写入材料库文件与 SQLite，并在记录上写 `selected_cell`（2026-11-16 起含 `line_interval_mm`、`surface`）。
  - 2026-11-16 起可选 `title`（条目标题，同 `manage(save)`）与 `surface`（写回表面通用条目；缺省时跟随记录的 `surface_entry`，切割 400）；默认 `notes` 写明测试类型与该格功率、速度、遍数、线距。
  - 成功 `result`：`{calibration_id, cell_number, selected_cell, materials, speech}`。
- `save_to="machine"` 或 `"both"`（r111）：
  - 按测试卡 / 矩阵对应的材料、厚度与模式写入该台机器名册 `materials`（`source:"select_cell"`，附 `calibration_id`）；若记录绑定了 `machine_id` 且与本次保存目标不是同一台机器，未带 `confirm_other_machine:true` 时返回 409 `card_machine_mismatch`（提示“这张卡是在「A」上烧的，确定存到「B」？”）；目标未登记返回 404 `machine_not_registered`（且 `"both"` 不会留下通用库半截写入）；
  - `"both"` 同时按现有 `manage(save)` 逻辑同步写入通用材料库（`mode="photo"` 映射到通用库 `engrave.raster`，不写 `midtone_gamma`）。
  - 成功 `result`：`{calibration_id, cell_number, selected_cell, save_to, machine:{id, display_name, kind, key, entry, materials}, materials（save_to="both" 时为更新后的通用库快照，"machine" 时为 null）, speech}`。

### 3.9a `/api/material-lab/read-card`（综合测试卡拍照读卡，r108 第 3 步）

| 字段 | 类型 | 必填 | 规则 |
|---|---|---|---|
| calibration_id | string | 是 | 已有标定记录 ID；不存在 404 `calibration_missing`，记录不是 `test_type=card` 400 `not_a_test_card` |
| image_file | string | 是 | 经 `/api/upload` 或 `/api/upload/raw`（推荐 `?purpose=card`，产出 `card-up-*` 至 `generated_assets/`）上传后的受控目录内相对路径；严格限制在允许目录内，拒绝 `..`、绝对路径、盘符前缀与指向目录外的符号链接（400 `invalid_image_path`），不存在 404 `image_not_found`，非位图、HEIC/HEIF 或超过尺寸上限（单边 > 12000 px 或总像素 > 64 MP）返回 400 `card_image_unsupported`（HEIC 提示“请把照片存成 JPG 再传”） |

**安全与调用方边界**：只读照片与标定记录，**不连接设备、不发送指令、不修改通用材料库或机器参数**（写回参数由界面经 `POST /api/machines` `set_material_params` 或 `/api/material-lab/select-cell` 完成）。调用方与 `/api/material-lab/preview` 相同（工作台身份，不要求 `confirmed=true`）；因不改动材料库或机器参考参数，不计入 `is_reference_data_write`，局域网已配对手机客户端可上传照片并读卡，写回参数仍受 `lan_read_only` 约束。

- **算法与产物**：`laser_core::card_reader::read_test_card` 解码前先用 `ImageReader` 校验尺寸并设解码内存上限（单边 ≤ 12000 px、总像素 ≤ 64 MP，超限返回 `ImageUnsupported`），超大 RGBA 图像先按长边 ≤ 2000 px 缩放再白底展平，同时保留彩色与灰度，通过多策略二值化（局部自适应 + Otsu）与连通域二阶矩筛选四个 4 mm 实心定位块，借助左下角右侧 1 mm 处的 1.5 mm 方向小方块分辨全部 8 种旋转 / 镜像姿态，以 `Projection::from_control_points` 透视摆正并生成摆正 PNG（默认 10 px/mm、长边封顶 1600 px），落盘到生成目录（命名 `{calibration_id}-rectified-{sha10}.png`，可经 `/preview?path=...` 获取）。
- 在未出光区域（灰阶条第 0 级、四边定位块边距、灰阶条与格子空隙、格间空隙）采样并稳健拟合二维光照平面，对每格与灰阶条每级取中间 60% 区域计算深浅 `d = clamp((局部背景 − 均值) / 局部背景, 0, 1)`、反光过曝比例（像素 ≥ 252）与亮度标准差（`std_dev / 局部背景 > 0.14` 标为 `uneven:true`“可能烧焦或不均匀”）。
- 最新一次读卡结果追加保存进该标定记录的 `card_reading` 字段（不改 `status` 与 `gcode_sha256`）。

**推荐与中间调规则**：
- **雕刻（`raster`）**：在 `darkness ≥ 0.70` 且 `uneven == false` 的格子里选 `power / speed` 最小者（平局取 `speed` 更高）；无达标格时回退选最深一格并警告“整体偏浅，建议加大功率或降低速度重烧”（若存在达标深浅格但全部标为 `uneven`，另附烧焦不均匀提示）。
- **照片（`photo`）**：同一规则，深浅门槛 `darkness ≥ 0.85`。
- **中间调（`midtone_gamma`）**：
  - 灰阶条第 `i` 级设定深浅 `t_i = 1 − gray_i / 255`，实测深浅 `m_i` 除以第 9 级归一化后做分段线性插值 `m(t)`，在 `0.50..=2.00` 以 `0.01` 步长最小化 `Σ (m(1 − (1 − t_i)^g) − t_i)^2`（与 `laser_core::raster::apply_tone_gamma` 同向：`out = 255 × (v / 255)^g`，`g > 1` 中间调更深），结果夹到 `MIN_MIDTONE_GAMMA..=MAX_MIDTONE_GAMMA`（`0.4..=2.5`）。
  - 灰阶条动态范围 `< 0.20`、第 0 级过深（`> 0.25`）或非单调回落过大（最大回落 `> 0.05` 或显著回落超过 2 处）时不返回 `midtone_gamma` 并在 `warnings` 说明原因；`quality.midtone_note` 始终注明“中间调按灰阶条的功率 / 速度标定”。

**成功响应 `result`**：
`{calibration_id, material, thickness_mm, rectified_image_file, rectified_image_url, source_image_file, read_at, cells:[{cell_number, power, speed, darkness, uneven}], gray_strip:[{index, gray, darkness}], recommendations:{raster:{cell_number, laser_max_power, feed_rate, passes, darkness, met_target}, photo:{cell_number, laser_max_power, feed_rate, passes, darkness, met_target, midtone_gamma?}}, warnings:[], quality:{confidence("high"|"medium"|"low"), summary, orientation_mark_error_mm, max_angle_deviation_deg, min_px_per_mm, background_mean, background_uniformity, glare_detected, midtone_fit_rmse?, midtone_note}}`。

**错误码（`detail.error_code`）**：

| HTTP | `error_code` | 原因 |
|---|---|---|
| 404 | `calibration_missing` | 未找到对应标定记录 |
| 400 | `not_a_test_card` | 标定记录不是 `test_type=card` |
| 400 | `card_layout_invalid` | 标定记录缺少或损坏 `card_layout` |
| 400 | `invalid_image_path` | `image_file` 越出上传目录或为非法路径 / 越界符号链接 |
| 404 | `image_not_found` | 上传目录内找不到指定照片 |
| 400 | `card_image_unsupported` | 不支持的格式（含 HEIC/HEIF 提示存成 JPG）或文件过大 |
| 400 | `card_fiducials_not_found` | 未找到完整四个定位块 |
| 400 | `card_orientation_unknown` | 找到四定位块但未检出或无法唯一分辨左下角方向标记 |
| 400 | `card_mirrored` | 照片被镜像拍摄 |
| 400 | `card_too_skewed` | 透视变形过大（四角偏离 90° > 25°、对边比 > 1.65 或长宽比畸变 > 1.55） |
| 400 | `card_low_resolution` | 卡片在照片中过小（缩放后有效分辨率 < 3 px/mm） |

### 3.9b `GET /api/material-lab/calibrations`（标定记录摘要列表，r108 第 3 步）

只读列出最近的标定记录摘要，供桌面端与局域网已配对手机在 AI 中心「拍照读卡」里选卡（电脑上生成的测试卡可在手机端直接选到）。非回环请求须携带已配对 Bearer token（未鉴权 401，非公开路由），不计入 `is_reference_data_write`，不进入过程记录时间线。

- **查询参数**：
  - `test_type`（可选）：省略时返回全部标定类型；提供时须为 `matrix` / `interval` / `card` / `scan_offset` / `overscan` / `kerf`，非法值返回 400 `invalid_test_type`。
  - `limit`（可选）：1～50 的整数，默认 10；非法或越界返回 400 `invalid_limit`。
- **排序与返回**：
  - 经 `RuntimeStore::list_recent(RecordKind::Calibration, …)`（无持久化 store 时走内存兼容表）筛选后按 `created_at`（回退 `updated_at`）降序、同秒按 `calibration_id` 降序截断至 `limit` 条。
  - 返回 `{calibrations:[{calibration_id, material, thickness_mm, surface_entry, test_type, created_at, status, has_card_reading, machine_id?, machine_name?}]}`，无记录时为空数组 `[]`；
  - 不返回 `gcode_file`、`cells`、`card_layout`、`card_reading` 或 `confirmation_snapshot` 等大块字段（需完整布局或历史读卡明细时再按单条 `calibration_id` 调 `/api/material-lab/status`）。

### 3.10 `/api/material-lab/manage`

`action` 必填，`save / save_layer_options / delete / import / export`，否则 400。

| action | 字段 | 结果 |
|---|---|---|
| export | 无 | 工具透传；`version` 恒为整数 1，`materials` 含内置预设（db-schema.md §3.6.1、§3.6.2） |
| import | `library_json \| params_json`（支持直接库对象或 `{library}` 导出包装）、`import_mode`（`replace` 默认 / `merge` 合并保留现有其他材料） | 工具 result + `materials` 全量快照 + `backup_path` + `import_mode`。`version` 校验严格：只接受 JSON 数值 `1`/`1.0`；入库前对材料名与别名执行 `validate_material_safety`、校验厚度 >0 与 `ParamCell::validate(1000, 100)`，并将非 1000 `power_scale`（如 255）等比折算归一为 1000 标尺。`backup_path` 只返回文件名 |
| delete | `material` 必填、`thickness_mm` float（数值等价匹配 `"2"` / `"2.0"`；缺省或 `0` 删除整材料；`surface:true` 或 `thickness_mm:"surface"` 只删表面通用条目，没有时 400）、`laser_mode` 默认 engrave、`engraving_mode` 默认 raster、`confirmed` **必须 true** 否则 400 `删除当前参数需要 confirmed=true` | 工具 result + `materials` |
| save | 见下方「save」详述 | 工具 result + `materials` |
| save_layer_options（r40） | `material`（名称或别名）、`thickness_mm`（数值等价匹配）或 `surface:true`、`laser_mode`（默认 engrave）、`engraving_mode`（默认 raster）、雕刻条目 `fill_options` / 切割条目 `cut_options`（对象；null 或空对象清除；放错条目 400）、`merge`（默认 false 整体替换；true 时把给出的键并进原有设置，值为 null 的键删除） | 只改已有条目随材料保存的图层设置，不动功率速度；条目不存在 400 `material_entry_missing`。成功 `{material, thickness_key, laser_mode, engraving_mode, fill_options|cut_options（保存后的值）, materials}` |

- **save（字段）**：
  - delete 的字段 + `surface`（bool，2026-11-16：存进表面通用条目 `thicknesses.surface`，忽略 `thickness_mm`，只允许雕刻，切割 400；`thickness_mm:"surface"` 等价）+ `title`（可选条目标题，字符串、去首尾空白后 ≤ 60 字，否则 400）+ `laser_min_power` 0、`laser_max_power` 800、`feed_rate` 1200、`travel_rate` 设置默认、`pixel_size_mm` 0.1、`threshold` -1、`passes` 1（数值字段在入库边界统一转为数字，无法转换或越界返回 400；材料名与别名均经 `validate_material_safety` 校验）、`aliases`（数组或中英文逗号分隔，Overwrite 时同步清理已移除旧别名）、`notes`、`source` 默认 manual、`prune_missing_thicknesses`（可选布尔，编辑多厚度规格对象时同步删除未在本次列表中的旧厚度）。
  - **原子批量扩展（D9 已拍板）**：除单厚度参数外，允许传入 `thicknesses` 对象/列表进行多厚度一次性原子保存，后端在单个数据库事务内完成全部更新，失败整体回滚；禁止前端通过循环发送 N 次 HTTP 请求进行多厚度保存。
  - r40 起可带 `fill_options`（雕刻条目）/ `cut_options`（切割条目）：给了就用（null 清除），没给就沿用该位置原条目的图层设置（改功率速度、选格写回不会丢）

**材料库与 LightBurn Material Library 对照（2026-11-16）**：

| LightBurn | MOSS | 说明 |
|---|---|---|
| 材料 → 厚度条目（带 Description） | 材料 → 厚度键 → `engrave.raster` / `engrave.outline` / `cut` 参数格，每格可带 `title`（条目标题，存于参数格 `extra.title`）与 `notes` | 旧库 JSON 与 SQLite 无需迁移，`title` 走现有 `extra` 列 |
| No thickness 条目（表面雕刻） | 厚度键 `surface`（`laser_contracts::SURFACE_THICKNESS_KEY`），只存雕刻参数 | 雕刻推荐：同厚度有该模式参数 > 表面条目 > 最近厚度；切割仍要求真实厚度。`/api/ui/material-recommendation` 命中时 `match="surface"`、带 `title`；`/api/ui/material-options` 对有表面条目的材料加 `surface:true`（厚度列表不变；2026-11-20 起只有表面条目的材料也出现在工作台、画板与材料弹窗的下拉里，按表面通用参数雕刻，切割仍要求真实厚度） |
| 材料测试结果写回 | `select-cell` 写回功率、速度、遍数与线距（`pixel_size_mm`） | 线距即 LightBurn Interval |
| 库条目保存整套图层设置（r40） | 雕刻参数格可带 `fill_options`（`grouping`、`angle_deg`、`cross_hatch`、`bidirectional`、`overscan_mm`），切割参数格可带 `cut_options`（`kerf_mm`、`tab_count` / `tab_spacing_mm`、`tab_width_mm`、`tabs_skip_inner`、`lead_in_mm`、`lead_out_mm`、`lead_angle_deg`、`overcut_mm`），存于参数格 `extra`，值域与生成请求相同 | **双向扫描偏移（含速度表）与机器加速度跟机器走，不进材料库**（放进来 400）。生成请求没写的键回落到推荐条目的值，结果 `fill_options.from_material` / `cut_options.from_material` 列出取自材料库的键；导入的库同样校验 |
| Load / Save / Merge `.clb` | JSON 导出、导入（`replace` / `merge`） | **不支持 `.clb`**：LightBurn 私有 XML，单位与字段（mm/s、百分比功率、图层模式）需人工换算，未做导入器 |
| Assign（复制设置到图层）/ Link（图层跟随库条目） | 画板最多 3 个固定工艺图层（图片雕刻 / 矢量雕刻 / 切割，r95）；每次预览对未手填参数的图层按当时材料库取推荐参数，预览生成后冻结进确认快照 | 行为接近“未填项预览时按库取值、确认后冻结”；不支持图层持久化链接库条目 ID，故 Link **不适用** |
| 每台设备一份材料库 | 通用材料库 + 每台机器名册独立实测表 `laser_machines.machines.<id>.materials`（r111），参数统一按 0~1000 标尺存储、发送时按设备 `$30` 换算 | 生成刀路与推荐接口按“本次手填 → 这台机器实测 → 通用材料库”叠加取值；材料库管理与导出仍只看通用库本身，不同机器实测互不串台 |

### 3.10b `/api/time-calibration`（工时自校准，r40；r109 随机器归并）

- 加工正常完成后（`completed`，非取消 / 失败 / 急停，非空跑，非断点续雕，非 SD 脱机，实际用时 ≥ 20 秒，记录里有预览时的原始估算）发送线程计算“实际 / 预估”比值（超出 0.2～5 视为异常不计），若该目标地址已登记到机器名册 `laser_machines`，样本写入 `laser_machines.machines.<id>.time_calibration.<kind>`（`{ratios:[最近 10 次], updated_at}`，`kind` 为 `serial` 或 `network`），**同时**照旧按机器目标（连接描述：串口 `<serial-port>@<baud>`、网络 `<device-ip>:<port>`）写入运行目录 `settings.json` 的 `laser_time_calibration:{目标:{ratios:[最近 10 次], updated_at}}`（最多 8 台，去掉最久没更新的）；
- 空跑任务（`dry_run` 策略或 `send_result.dry_run`）不写样本；完成结果 `send_result.time_calibration` 回显 `{recorded:true, ratio, samples, factor}` 或 `{recorded:false, reason}`（`not_completed` / `dry_run` / `resumed` / `sd_offline` / `too_short` / `no_estimate` / `outlier` / `no_runtime_dir` / `settings_write_failed`）。

- 满 2 次后校准系数 = 最近比值的中位数（限制 0.5～3）。
- 之后的文字、图片、画板、G-code、对位、反馈重生成与标定（含向导图案）预览的 `time_estimate` 增加 `raw_estimated_seconds`（原始估算）与 `calibration:{factor, samples, source:"recent_jobs"}`，`estimated_seconds` / `estimated_minutes` 改为校准后的值（`laser_seconds` 等分项保持原始值）；
- 预览用哪台机器：请求里给了连接字段（串口须给端口、网络须给主机）用它，否则用当前连着的 / 记住的连接（n73），先按“机器 + 连接方式”取校准、不够样本或未登记再回退旧键 `laser_time_calibration`，仍未确定目标时走 `latest_target` 逻辑；指定目标的机器样本不足时不改动。

- `GET`：
  - `{targets:[{target, samples, factor|null, active, updated_at, machine?:{id, display_name}}], min_samples:2, max_samples:10, min_actual_seconds:20, factor_range:[0.5,3]}`。
  - 与 `GET /api/device/link-check` 同口径：先遍历机器名册 `laser_machines`，把每台机器 `time_calibration.<kind>` 投影到名下全部同通道地址（附 `machine`；同一机器换 IP 后新旧地址均可直接读到）；再补充旧表 `laser_time_calibration` 中未被名册覆盖的目标。
- `POST {action:"reset", target?}`：清除该台（同步清理名册中该机器对应连接方式的 `time_calibration.<kind>` 及旧表 `laser_time_calibration` 中该机器名下全部同通道历史地址；不给 target 时清除全部，保留机器名册本体）；其他 action 400；局域网连接只读（`lan_read_only`）。

### 3.10c `/api/engrave-route`（雕刻路线全局开关，r45）

用户决定（2026-11-17）：“生成策略……下面加一个开关用来转图片还是矢量的，工作台和创作画板都要有并且两个开关是内部是一个东西……语音说的说话也是这样生成的，不能两边不同步”。一个值，存运行目录 `settings.json` 的 `laser_engrave_route`（`"vector"` 默认 / `"image"`，缺省或无效按矢量）；工作台与画板上的开关只是它的两处入口。

- `GET`：`{route}`。
- `POST {route:"vector"|"image"}`：保存并返回 `{route}`；其他值 400；局域网连接只读（`lan_read_only`）；语音与 AI 工具没有改它的入口。
- 生成时的用法：§3.4 文字任务请求没写 `engrave_route` 时按它（工作台不传、始终跟开关；语音 / AI 生成同一条）；§3.2 画板请求没写 `mode` 时按它（矢量 → `vector`，转图片 → `raster`）。采用反馈建议重新生成时沿用原任务 `artifacts.engrave_route` 与起点（原任务缺省时才回退当前全局开关），落盘前剥离内部 `_*` 注入键。

- **文字对刀起点 `/api/text-origin`**（r48，2026-11-17 用户决定：“就按照这么做”——把对刀起点做成后端全局设置，语音没明确说起点时按它）：存运行目录 `settings.json` 的 `laser_text_origin`（`"center"` 默认 / `"lower_left"`，缺省或无效按中心）。
- `GET` 返回 `{origin}`；`POST {origin}` 保存并返回 `{origin}`，其他值 400，局域网只读（`lan_read_only`）。
- §3.4 文字任务请求没写 `origin` 时按它（工作台显式发送当前选择，即它的值；语音 / AI 没说起点就不填），写了就按请求。
- 创作画板与图片任务（r145 起支持在各自预览请求中显式传 `origin="center"` 或 `"lower_left"`）**不跟随本全局设置**，省略时仍默认左下角。
- 工具 `laser_workflow_tool` 的 `origin` 不再写死默认值，说明为“用户没说就不填（文字按工作台所选，照片默认左下角）”。

### 3.11 `/api/material-lab/recent`

- GET 与 POST 都接受；忽略请求体（仍受 64 KiB 限制）。
- 从 workflow 按 `updated_at` 倒序取第一个含有效参数的记录：优先提取 `artifacts.actual_params`（含 `manual_params` 临时自定义参数并归一到 1000 标尺）与 `text_fill`/`mode` 对应的雕刻策略，其中 `threshold` 优先读 `artifacts.threshold`（回退旧数据 `artifacts.actual_params.threshold`，缺省 `-1`），`pixel_size_mm` 优先读 `artifacts.pixel_size_mm` → `artifacts.raster.pixel_size_mm`（回退旧数据 `artifacts.actual_params.pixel_size_mm`，缺省 `0.1`）；
- 无 `actual_params` 时回退查材料库推荐参数。
成功 `result`：`{workflow_id, material, thickness_mm, laser_mode, engraving_mode, params}`。
失败 400：`最近的激光 workflow 中没有可保存的完整材料参数`。
