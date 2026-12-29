# 数字孪生刀路包、文件上传与文字任务接口契约

> 所属总索引：[`api-contracts.md`](../api-contracts.md)（本文件保留原 `§2.4`、`§3`、`§3.1`–`§3.1a`、`§3.4`–`§3.5` 编号）。

### 2.4 `/api/twin/bundle` 数字孪生二进制刀路包（`MTPB` v1）

参数：`workflow_id` 必填（缺失返回 400；找不到工作流或无关联刀路返回 404）。非回环访问需与 `/preview` 相同的 Bearer 鉴权与来源/主机白名单。

- 响应：`200 OK`，`Content-Type: application/octet-stream`，载荷为 4 字节对齐小端序 `MTPB` v1 二进制流（96 B 固定头 + 可选光栅 1-bit/8-bit 掩码与逐行时间/行号表 + 可选矢量 SoA 数组）。
- 后端先解析记录的有效 `power_scale`（缺省 1000），再以 `(gcode_file, gcode_sha256, power_scale_bits)` 维护 32 MiB 有界进程内存 LRU 缓存（防止同文件同哈希但不同 `power_scale` 如 S255 与 S1000 误命中缓存；光栅预览生成阶段直接写入；`defer_gcode=true` 在后台 `.gcode` 落盘冻结 SHA 之前可先命中同预算、同 `power_scale` 待冻结槽返回 `no-store`，缓存未命中时自动等待后台落盘冻结后再单遍编译；其余任务首次访问按需单遍编译）；
- 有冻结 `gcode_sha256` 且位于 `generated_assets/` 时（含缓存命中）返回 `Cache-Control: private, max-age=3600, immutable`，其余（如 `uploads/` 或待冻结槽）一律返回 `no-store`。
- 未命中缓存而需读盘编译时，若记录冻结了 `gcode_sha256`，会先对读到的文件内容重算 SHA-256 并与记录比对，不一致（预览后文件被改动）返回 `409`（`Cache-Control: no-store`），且绝不写入缓存，避免用旧 SHA 为键缓存新内容；记录未冻结 SHA 时不缓存、返回 `no-store`。
- 未命中编译每次最多读入 128 MiB 源文本，全局同时最多 2 路编译，其余请求最多等待 3 秒，仍无名额返回 `503` 与 `Retry-After: 2`（缓存命中不受限）。
- 安全发送门禁（`confirm_send`）仍始终直接读取物理 `.gcode` 文件并重算 SHA-256，不依赖本接口。

## 3. POST 路由

### 3.1 `/api/upload`

| 字段 | 类型 | 必填 | 规则 |
|---|---|---|---|
| filename | string | 是 | 去路径与 `<>:"/\|?*` 及控制字符；后缀限 `.png .jpg .jpeg .bmp .gif .webp .gcode .nc`（**无 .json**） |
| content_base64 | string | 是 | 允许 `data:…;base64,` 前缀；严格 base64 |

成功 `result`：`{file_path, filename, size, suffix, preview_url}`，`file_path` 与 `filename` 都是保存后的文件名。保存名 `{unix 秒}_{sha1 前 10}_{stem 前 32}{suffix}` 到运行目录 `uploads/`；不登记数据库。HTTP 请求体与原始解码文件上限均为 20 MiB（旧 Base64 路径受约 33% 膨胀影响，前端工作台与画板现已优先走 §3.1a `/api/upload/raw` 原始二进制直传以支持完整 20 MiB 文件）。
失败 400：`不支持上传该文件类型`（detail `{filename, allowed}`）、`上传内容为空`、`上传内容不是合法 base64`、`上传文件为空`、`上传文件超出 20MB 限制`。不做图片魔数校验。

### 3.1a `/api/upload/raw`（原始二进制上传）

免 Base64 膨胀与大 JSON 解析的原始二进制上传入口，沿用与 `/api/upload` 相同的来源/Host/CORS/Bearer/Desktop-Session 鉴权、20 MiB 上限、后缀白名单（`.png .jpg .jpeg .bmp .gif .webp .gcode .nc`，禁 `.svg` / `.json`）与文本刀路 NUL 字节校验。

- 请求头：
  - `Content-Type: application/octet-stream`（强制要求，缺失或其他类型返回 400，阻断简单跨站请求）；`X-Upload-Filename` 传递 URL 百分号编码后的原始文件名（可回退查询参数 `?filename=`；CORS 预检 `Access-Control-Allow-Headers` 已放行 `X-Upload-Filename`）。
  - 可选查询参数 `?purpose=draw` 专用于画板内部导出位图（仅允许位图后缀，保存为 `draw-up-*` 至 `generated_assets/`），`?purpose=card` 专用于综合测试卡拍照读卡（仅允许位图后缀，保存为 `card-up-*` 至 `generated_assets/`，遇 `.heic`/`.heif` 或非位图返回 400 `card_image_unsupported`“请把照片存成 JPG 再传”）；两者均不顶替 `uploads/` 内用户主动上传的语音 `latest_upload`；其他未知 `purpose` 返回 400。
- 请求体：原始文件字节（`1 B ~ 20 MiB`），采用同目录临时文件 + 原子改名落盘并登记不可变摘要以供光栅 DAG 缓存免重复读盘。
- 响应与错误格式与 §3.1 `/api/upload` 完全一致；旧 `/api/upload` 保持 100% 兼容。

### 3.4 `/api/text-task/generate`

| 字段 | 类型 | 必填 | 默认 |
|---|---|---|---|
| text、material | string | 是 | `text 不能为空`；2026-11-17（技术书 r44）起给了 `shapes` 或 `border` 时 `text` 可以为空（只刻图形，不读字体） |
| thickness_mm | float | 是 | >0，否则 400 `thickness_mm 必须是大于 0 的数字` |
| engraving_mode | string | 否 | 只用于判断是否切割（`cut`）；不再决定文字刻法（此前写 `raster` 也只描轮廓） |
| text_fill | string | 否 | `outline`（默认，2026-11-06 用户决定）只描字的轮廓，取材料库 outline 参数；`fill` 实心填充：2026-11-16 起改为矢量扫描线（线距 `pixel_size_mm`，从轮廓精确求交，不经过位图；扫描设置见 `fill_options`，默认一次填完、双向、过扫描自动；最后描一遍轮廓），取 raster 参数；`hatch` 排线填充，线距为 `pixel_size_mm` 的 3 倍并描边，取 outline 参数；切割（`laser_mode` / `engraving_mode` 为 `cut`）时闭合轮廓先内后外。填充按非零环绕规则，字内孔不填 |
| text_align | string | 否 | `center`（默认）/ `left` / `right`；换行即分行，选字体和排版时每个制表符按一个空格处理 |
| origin | string | 否 | 2026-11-17 技术书 r48 起缺省时按全局对刀起点（§3.10c `/api/text-origin`，未设置为 `center`）；`center`（用户决定的默认）开刻前激光头对准木牌（图案）中心；`lower_left` 对准木牌左下角（无木牌为文字左下角）。只改开头 `G92` 声明的激光头位置，结束时关光回到起点；`origin` 不是字符串或非 `center` / `lower_left` 时返回 400（省略、`null` 或空串按全局对刀起点） |
| width_mm / height_mm（别名 board_width_mm / board_height_mm） | float | 否 | 木牌尺寸，可只给一边；没给 `font_size_mm` 时自动取能放下的最大字号并居中，给了字号但放不下 400 `…放不进 … 的木牌` |
| safe_margin_mm（别名 margin_mm） | float | 否 | 2；放进木牌时四周留边 |
| pixel_size_mm | float | 否 | 材料库对应参数（0.05～1）；`fill` 的扫描行距与 `hatch` 的排线间距 |
| fill_options | object | 否 | 见下方「fill_options」详述 |
| path_options | object | 否 | 2026-11-16 对齐 LightBurn 优化设置：`prefer_corners`（闭合轮廓起刀点优先放在转角 > 45° 的尖角，默认 true）、`remove_overlaps`（整条重复的轮廓 / 线段只刻一遍，容差 0.01 mm，默认 true）；切割先内后外由刻法决定，不能在这里关 |
| cut_options | object | 否 | 见下方「cut_options」详述 |
| font_size_mm | float | 否 | 10.0；给了木牌尺寸且没填时自动适配 |
| letter_spacing_mm | float | 否 | 0.5 |
| font_path | string | 否 | 缺省使用内置字体 |
| work_area_width_mm / work_area_height_mm | float | 否 | 见下方「work_area_width_mm / work_area_height_mm」详述 |
| engrave_route | string | 否 | 见下方「engrave_route」详述 |
| shapes | array | 否 | 见下方「shapes」详述 |
| border | object | 否 | r44 沿木牌边缘的边框（只描边）：`shape` `rect`（默认）/ `rounded` / `circle` / `ellipse`，`style` `single`（默认）/ `double`，`inset_mm`（外圈离木牌边缘，默认 3）、`gap_mm`（双线间距，默认 1.5）、`corner_radius_mm`（圆角，默认外圈短边的 12%）。矩形类要同时给木牌宽高，圆形给一边即可（取短边）。文字自动适配进最里圈再留 `safe_margin_mm` 的区域（圆 / 椭圆边框按椭圆区域适配，圆角边框避开圆角）；放不下 400 `…放不进边框里面…` |
| text_box | object | 否 | r44 文字区域 `{x_mm, y_mm, width_mm, height_mm}`（坐标同 `shapes`，必须在木牌内，否则 400 `text_box 超出了木牌范围`）：文字以它为中心自动适配（给图形留位置时用），优先于边框 / 整块木牌 |
| text_weld | bool | 否 | r44 字形焊接，默认 `true`：规划前把字形轮廓按非零环绕取并集（对齐 LightBurn “Weld”），笔画交叠或字与字相连的字体不在交叠处多刻 / 多切一道线；填满区域本来就按非零环绕，焊接前后相同。`false` 关闭 |
| machine_motion | object | 否 | 2026-11-16 按加速度估算工时：键名与 §3.3 `machine_limits` 相同——`x_accel_mm_s2`、`y_accel_mm_s2`（0 ~ 100000，只给一个时两轴同值）、`x_max_rate_mm_per_min`、`y_max_rate_mm_per_min`（G0 按两轴较大者走，再按方向逐轴封顶）、`junction_deviation_mm`（默认 0.01）；全部可省略，缺省按 1000 mm/s²。自动过扫描缺省时也取两轴加速度较小者。非数字或越界 400 |
| manual_params | object | 否 | n73：这一次临时指定的 `{power_percent 1~100, feed_rate 100~6000 整数 mm/min, passes 1~5 整数}`，各项可缺省；覆盖材料库推荐或已采用的调参建议，不改材料库；有未知字段或越界 400。图片预览（`/api/workflow` preview）与画板预览同样接受 |
| draft / replace_draft_id | bool / string | 否 | 草稿预览与原子替换旧草稿，语义与错误码同 §3.6 `preview`（默认 `draft=false`，不传时行为与既有完全一致；响应带统一 `display_name`，文字取前 20 字去控制字符，空文字有图形/外框时给 `"图形作品"`/`"外框作品"`） |
| 连接字段 | 见 §1.5 | 否 | 只记录 |

- **fill_options（默认）**：
  - 只对 `fill` / `hatch` 有效。
  - 过扫描让扫描线越出笔画：放进木牌时两侧留边至少为过扫描距离；`lower_left` 且没给木牌时激光头在过扫描范围的左下角（`frame_mm.min_x` = 过扫描距离），运动不往起点负方向越界。
  - 2026-11-16 对齐 LightBurn Fill 模式，全部可省略：`grouping`（`all` 默认，每行横穿所有图形、图形之间 `G1 S0` 匀速滑过 / `individual` 一块块蛇形扫完 / `contour` 沿轮廓填：从边往里每隔一个线距走一圈，放不下一圈的窄处沿中线走一道，没有扫描线，所以扫描角度、交叉、双向、过扫描与扫描偏移都不起作用、也不留过扫描的边，最外圈就是边，填满的文字与图形不再另外描边（没填的图形与边框照旧描；外框切割任务不能用，400）；图形太复杂算不过来时 400 并提示换“一次填完” / `auto` 把前三种各规划一遍、按 `machine_motion` 估整件单遍用时，自动用最短的，相同取靠前的；排线刻法（`text_fill=hatch`）、外框切割或开了 `cross_hatch` 时不考虑 `contour`，`contour` 太复杂时跳过它；排版位置与 `all` 一致。2026-12-25）、`angle_deg`（扫描角度，按机器视角逆时针，0 横扫，±360 内）、`cross_hatch`（再转 90° 扫一遍，默认 false）、`bidirectional`（默认 true；false 时回程不出光）、
  - `overscan_mm`（每行两头关光多走的距离；省略、null 或 `"auto"` 按 v²/(2a) 自动、取 0.1 mm 整、限 1 ~ 20；数字 0 ~ 20，0 关闭）、`acceleration_mm_s2`（自动过扫描用，默认 1000）、`scan_offset_mm`（双向扫描错位补偿 ±2，每行逆着行进方向挪一半）、`scan_offset_table`（2026-11-16 对齐 LightBurn Scanning Offset Adjustment：`[[速度 mm/min, 偏移 mm], …]`，1 ~ 32 行，速度 > 0 且不重复、偏移 ±2，可乱序（按速度排好），按本次加工速度线性插值、低于首行 / 高于末行取端点值，给了就覆盖 `scan_offset_mm`；省略、null 或空数组不用表）；
  - 越界或类型不对 400
- **cut_options（默认）**：
  - 外框切割质量（2026-11-16 对齐 LightBurn Line 模式 / Cut 设置，融合技术书 r36），只用于切割（`laser_mode` / `engraving_mode` 为 `cut`），全部可省略、默认全关（不传与传 `{}` 的 G-code 完全相同）；雕刻任务带了生效的设置 400。
  - `kerf_mm`（切缝补偿 ±2 mm，正值往外、负值往里，内孔自动反向，零件保持设计尺寸；按非零环绕先把重叠笔画合并，内缩时消失的小图形丢掉、全部消失 400，轮廓数变化写进回显 `note`）、`tab_count`（每个闭合图形的桥位个数 0 ~ 100 的整数）或 `tab_spacing_mm`（每隔多少 mm 一个，1 ~ 1000，至少 1 个；与 `tab_count` 二选一，都填 400）、`tab_width_mm`（默认 0.5，0.05 ~ 10；桥位沿周长均匀分布、第一个离起刀点半个间距，总宽不超过周长一半，放不下的图形不加）、`tabs_skip_inner`（默认 true，被别的图形包着的内部图形不加桥位）、`lead_in_mm` / `lead_out_mm`（0 ~ 10，总在废料一侧：外轮廓在外、内孔在孔里；会碰到任何轮廓或落到零件一侧的那一条不加）、`lead_angle_deg`（1 ~ 90，默认 90 = 沿起刀点两边法线的角平分线；越小越贴着起刀边从后方切入）、`overcut_mm`（0 ~ 10，回到起点后沿轮廓多切，最多一圈，落进桥位时停在桥位前）。
  - 桥位是 `G1 … S0` 关光匀速滑过；切缝外扩与引线计入木牌留边（同过扫描），`lower_left` 起点不往负方向越界。
  - 规划阶段的出光长度自检照旧（对补偿后的轮廓），桥位 / 引线 / 过切后处理另行自检（轮廓上走过的长度 = 周长 + 过切，出光总长 = 规划出光 − 桥位 + 引线 + 过切），不符拒绝生成；越界或类型不对 400（中文说明）
- **work_area_width_mm / work_area_height_mm（默认）**：
  - 2026-11-28（技术书 r65 / r68 / r78）：请求显式传入优先；缺省或 `null` 时按连接目标逐轴采用“后端机器档案 `manual_travel` → 记住的固件行程 → 默认 100 mm”；提供或取自记忆记录时均须为 `(0, 2000]` 内的有限数字，非数字、非有限数、`≤ 0` 或 `> 2000` 返回 400；成品超出时 400 `成品约 W × H mm，超出机器幅面…`（2026-11-06；r44 起含图形）。
  - `/api/workflow` 图片预览同样按该规则取值并按 `(0, 2000]` 校验。
  - 此外请求省略 `machine_motion` 或 `fill_options` 扫描偏移时，后端同步按“请求显式 → 后端机器档案（手填运动参数 / 扫描偏移校准）→ 记住的固件运动参数 → 默认（1000 mm/s² / 0）”自动补全，并在 `time_estimate.acceleration_origin`（`"request"|"manual"|"firmware"|"default"`）与 `fill_options.scan_offset_origin` / `scan_options.scan_offset_origin`（`"request"|"machine_profile"|"default"`）回显来源
- **engrave_route（默认）**：
  - 2026-11-17 技术书 r45：`vector` / `image`，缺省按全局开关（§3.10c）。
  - `image` 转图片：文字（一律实心，`text_fill` 的描边 / 排线不生效、结果 `text_fill=fill`）、填满的图形、描边图形与直线（线宽取 0.3 mm 与两倍线距的较大者）按材料线距（`pixel_size_mm`）渲染成黑白位图，网格与版面左下角对齐，再逐行扫描（`write_raster`，过扫描 / 双向 / 扫描偏移取 `fill_options`，偏移的一半不能超过过扫描），整件取 raster 参数；排版、起点、`frame_mm` 与矢量完全相同。
  - 外框切割（`laser_mode=cut`）始终走矢量并在 `route_note` 说明。
  - 结果另含 `engrave_route`（实际路线）、`route_note`（文字刻法被改为实心或切割改走矢量时的说明，否则 null）、`raster`（`{grid_width, grid_height, pixel_size_mm}`，矢量时 null）；位图超过 1600 万像素 400
- **shapes（默认）**：
  - 2026-11-17 技术书 r44 基础图形（`laser_core::shapes`，轮廓按公式生成，曲线弦高误差 0.01 mm），最多 32 个（含边框线）。
  - 坐标 mm、**木牌中心为原点、x 向右、y 向上**。
  - 每项：`kind`（`circle` / `ellipse` / `rect` / `polygon` / `star` / `heart` / `line`），`x_mm` / `y_mm`（中心，默认 0），尺寸 `size_mm`（圆的直径、正多边形 / 星形的外接直径；`heart` 只给一边时宽:高 = 1:0.9）或 `width_mm` + `height_mm`（椭圆、矩形必须两边都有），直线用 `length_mm`（或 `width_mm`）；`rect` 可带 `corner_radius_mm`（超过短边一半按一半）；
  - `polygon` 的 `sides` 3～24（默认 6）、`star` 的 `points` 3～24（默认 5）与 `inner_ratio` 0.1～0.95（默认正星形比例，五角星 0.382）；`rotation_deg` 逆时针；`fill`：`outline`（默认）/ `fill`（也接受布尔），直线不能填满。尺寸 0.5～2000 mm。正多边形、星形第一个角朝上。
  - 图形超出木牌（填满时含过扫描）400 `…超出了木牌…`；与文字墨迹框（外扩 0.2 mm）相交、或填满的图形把文字包在里面 400 `…和文字重叠了…`（只描边的外框围着文字不算）。
  - 有填满的图形时整件取材料库 raster 参数（同 `text_fill=fill`），填满一律按 `pixel_size_mm` 实心线距，扫描设置同 `fill_options`；切割（`laser_mode=cut`）时图形不能填满（400 `切割时图形不能填满`），切缝补偿对每个图形单独做

- 后端按“本次手填 `manual_params` → 这台机器实测 → 通用材料库”取值（r111，详见 §3.13c）生成 G-code 与预览 PNG（运行目录 `generated_assets/`），创建 `source_type="text"` 的 workflow 并冻结快照；
- 命中已登记机器时在 `result.artifacts.param_source`（启用外框切割时同步在 `border_cut_params.param_source`）标明 `{kind:"machine"|"library", machine_name?, source?, updated_at?}`，未命中已登记机器时省略。
- r44 起成功 `result.artifacts` 另含 `shapes`（实际使用的图形，尺寸与默认值已补齐，`fill` 为 `fill` / `outline`）、`shape_count`（含边框线）、`border`、`text_box`、`weld`（`{contours_before, contours_after}`，没有文字或关闭焊接时为 null）；有图形时 `width_mm` / `height_mm` 与 `frame_mm` 是文字与图形合起来的范围，`origin=center` 时激光头仍对准**木牌中心**（不是版面中心）。
- r68 起当有效进给速度超过 `machine_motion` 两轴最大速度中的较小值时，`result.artifacts`（以及 §3.6 图片预览的 `result.artifacts`、§3.7 标定矩阵与测试图案的 `result.warnings` / `result.artifacts.warnings`）另带 `warnings: ["雕刻速度 X mm/min 超过固件最大速度 Y mm/min，固件会自动降速，工时与出光效果会偏离设定"]`，不夹紧或修改原速度。
- 成功 `result` 含 `workflow_id`、`status=preview_ready`、`gcode_file`、`gcode_sha256`、`gcode_lines`、`gcode_bytes`、`image_file`、`font_path`、`material`、`thickness_mm`、`width_mm`、`height_mm`（笔画实际范围）、`font_size_mm`（实际字号）、`text_fill`、`origin`、`origin_note`（开刻前激光头放哪）、`board_width_mm`、`board_height_mm`、`frame_mm:{min_x,max_x,min_y,max_y}`（笔画相对激光头起点的范围，不含过扫描，供走边框）、`glyphs`、`path_optimization`、
- `fill_options`（实际使用的 `{spacing_mm, grouping, grouping_requested, grouping_candidates, angle_deg, cross_hatch, bidirectional, overscan_mm, overscan_auto, scan_offset_mm, scan_offset_source:"fixed"|"table", scan_offset_table}`，`scan_offset_mm` 为实际生效值（用表时为插值结果），`grouping` 为实际填法（`all` / `individual` / `contour`）、`grouping_requested` 为请求的值，`grouping_candidates` 只在请求 `auto` 时有：`[{grouping, estimated_seconds}, …]`，按 all、individual、contour 的顺序列出比较过的填法与单遍秒数（保留 1 位小数，被排除的不列）；实际为 `contour` 时 `overscan_mm`、`scan_offset_mm` 为 0，`overscan_auto`、`cross_hatch` 为 false，只描轮廓时为 null）、
- `cut_options`（切割时回显 `{active, kerf_mm, tab_mode:"off"|"count"|"spacing", tab_count, tab_spacing_mm, tab_width_mm, tabs_skip_inner, lead_in_mm, lead_out_mm, lead_angle_deg, overcut_mm, report:{contours, kerf_contours_before, kerf_contours_after, tabs, tab_gap_mm, contours_without_tabs, lead_ins, lead_outs, leads_skipped, overcut_mm}, note}`，非切割为 null）、`removed_duplicates`、`frame_hull_mm`（出光点凸包，同 §3.2）、
- `time_estimate:{estimated_seconds, estimated_minutes, laser_seconds, non_laser_seconds, model:"acceleration", acceleration_mm_s2:{x,y}, acceleration_source:"machine"|"default"}`（2026-11-16 起按 GRBL 规划器模型估算：梯形加减速、相邻两段按转角偏差公式限速、M3/M4/M5 切换与 G4 处停住；图片、画板、导入 G-code 与标定网格的 `time_estimate` 同样如此，都接受 `machine_motion`）与 §1.4 的 `web`（§3.6 图片与导入 G-code 预览同样在 `artifacts` 附带 `gcode_lines` 与 `gcode_bytes`）。
材料安全门：后端调用 `laser_core::safety::evaluate_material`；PVC、聚氯乙烯及明确危险材料返回 400 `material_safety_blocked`，仅写“塑料”等成分不明描述时同样返回 400 并要求澄清。MCP 工具 `laser_workflow_tool preview`（带 `text`，r44 起带 `shapes` 或 `border` 也算）转发到本路由。

### 3.5 `/api/text-task/send`

白名单字段，其余全部丢弃：

| 字段 | 说明 |
|---|---|
| workflow_id | 必填 |
| confirmed | bool，默认 false；HTTP 层校验，缺失或为 false 时 400 `请确认发送安全选项 (confirmed=true)` |
| connection_mode | 规则同 §3.3 |
| run_in_background、wait_for_response | 默认 true |
| serial 时 | `port \| serial_port`、`baudrate` |
| network 时 | `network_host`（默认 ""）、`network_http_port`、`network_telnet_port`、`network_timeout`；`network_transport` 强制 `telnet` |

确认请求只需提交 `workflow_id` 与 `confirmed=true`（以及本表允许的连接参数）；客户端不提交快照 SHA。服务端加载该 workflow 的 `confirmation_snapshot`，重新计算当前 G-code 文件 SHA-256，并按 §3.6 的门禁顺序校验；任一不一致均拒绝发送。本路由与 `/api/workflow confirm_send` 等价。
