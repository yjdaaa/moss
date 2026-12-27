# 创作画板预览、持久化与画板 AI 生图微调接口契约

> 所属总索引：[`api-contracts.md`](../api-contracts.md)（本文件保留原 `§3.2`、`§3.2a`、`§3.2b` 编号）。

### 3.2 `/api/draw/preview`

| 字段 | 类型 | 必填 | 规则 |
|---|---|---|---|
| image_data_url / image_file | string | 二选一 | 见下方「image_data_url / image_file」详述 |
| scene_json | object 或 JSON 字符串 | 否 | 见下方「scene_json」详述 |
| material | string | 是 | |
| thickness_mm | float | 是 | >0 |
| mode | string | 否 | 见下方「mode」详述 |
| image_frame | object | 否 | r150 / 2026-12-27：主图在画板上的紧致导出范围，校验同 `layers.raster_frame`。只接受 `{x,y,width,height}` 四个有限数字，宽高须大于 0，单位为画板单位。宽高留空且按图片加工（`raster`、`outline`、矢量遇位图回退光栅或含图片层的多图层）时前端统一携带：只有图片和文字时导出不留白（0 单位）；含描边线条、笔迹或箭头时四周只留够外缘描边粗细（如 `strokeWidth=2` 每侧留 1 单位 = 0.25 mm，整图比矢量中心线宽 0.5 mm），不会切线。多图层仍用 `layers.raster_frame` 对齐图片层，主图范围不能代替它。 |
| width_mm、height_mm | 可选正数 | 否 | 见下方「width_mm、height_mm」详述 |
| work_area_width_mm、work_area_height_mm | 可选正数 | 否 | 2026-11-28（技术书 r64 / r68 / r78）：机器有效幅面（mm）。请求显式传入优先；缺省或 `null` 时按连接目标逐轴从**后端机器档案 `laser_machine_profiles[target_key].manual_travel` → 最近一次握手固件行程 `laser_verified_connection.machine_limits` → 默认 100 × 100 mm**取值（语音 / MCP 不传时同样命中手填值；**发送前仍按当场读到的固件行程复核，手填值绝不绕过 `job_exceeds_travel`**）；显式提供或取自记忆记录时均须为 `(0, 2000]` 内的有限数字（对齐前端 `MAX_XY_TRAVEL_MM = 2000`），非数字、非有限数、`≤ 0` 或 `> 2000` 直接返回 400，不静默回退 |
| vector_style | string | 否 | 见下方「vector_style」详述 |
| vector_simplify_factor | 可选数字 | 否 | 仅 `outline`：0.25 ~ 8，默认 3 |
| fill_options | object | 否 | 见下方「fill_options」详述 |
| selected_element_ids | string[] | 否 | 仅 `vector`（2026-11-16，对齐 LightBurn“只加工选中图形”，不用选区原点）：只刻这些 Excalidraw 元素（及绑在选中容器上的文字），排版（缩放、居中、过扫描留边）仍按整幅画算，选中部分刻在它在整幅画里的位置；1 ~ 10000 个非空字符串。非矢量模式、选中图片、选中部分没有可刻内容时 400；成功时结果含 `selected_only=true` 与 `selection_note` |
| machine_motion | object | 否 | 2026-11-16 按加速度估算工时：键名与 §3.3 `machine_limits` 相同——`x_accel_mm_s2`、`y_accel_mm_s2`（0 ~ 100000，只给一个时两轴同值）、`x_max_rate_mm_per_min`、`y_max_rate_mm_per_min`（G0 按两轴较大者走，再按方向逐轴封顶）、`junction_deviation_mm`（默认 0.01）；全部可省略，缺省按 1000 mm/s²。自动过扫描缺省时也取两轴加速度较小者。非数字或越界 400 |
| path_options | object | 否 | 仅 `vector`。2026-11-16 对齐 LightBurn 优化设置：`prefer_corners`（闭合轮廓起刀点优先放在转角 > 45° 的尖角，默认 true）、`remove_overlaps`（整条重复的轮廓 / 线段只刻一遍，容差 0.01 mm，默认 true）；切割先内后外由刻法决定，不能在这里关 |
| cut_options | object | 否 | 2026-11-17 技术书 r47 起只用于 `vector_style=cut`（矢量切割）或含 `cut` 图层的多图层请求，键与 §3.4 文字外框切割相同（`kerf_mm`、桥位、引线、过切，默认全关），请求没写的键取材料库该厚度切割条目随材料保存的值；其他模式带非 null 的 `cut_options` 时 400。结果另含 `laser_mode`（`cut` / `engrave`）与 `cut_options`（同 §3.4 回显，含 `report`） |
| layers | object | 否 | 见下方「layers」详述 |
| defer_gcode | bool | 否 | 见下方「defer_gcode」详述 |
| compact_modal | bool | 否 | 默认 `false`（逐字节保持既有 G-code 输出）。显式传 `true` 时启用实验性紧缩模态 G-code v2（同扫描行省略重复 `G1 ` 与小数尾零，标注 `; Format: compact-modal-v2 (experimental)`，**待真机实测评估**）；开启时在 `artifacts.compact_modal=true` 回显 |
| draft | bool | 否 | 默认 `false`（与既有行为完全一致）。显式传 `true` 时将本次画板预览标记为未发送草稿（`result.draft=true`），默认不出现在 `recent`；非布尔返回 400 `invalid_draft_param` |
| replace_draft_id | string | 否 | 仅与 `draft=true` 同用（否则 400 `draft_required`；非法格式 400 `invalid_replace_draft_id`）。原子替换指定未发送草稿（须状态 `preview_ready`、`draft=true` 且不在启动/发送中；发送/启动中返回 409 `device_busy`，已转正/非草稿/非 `preview_ready`/标定记录返回 409 `workflow_id_conflict`，不存在或已被并发替换返回 404 `draft_not_found`），生成新 `workflow_id`、回显 `replaced_draft_id`、删除旧草稿记录并清理其位于 `generated_assets/` 内且不再被任何存活记录引用的独有产物（不删内容寻址缓存 `draw-src-*`/`img-pv-*` 与上传文件） |
| name | string | 否 | 画板作品展示名（兼容别名 `display_name`；非字符串返回 400 `invalid_name`）。按不可信用户输入清洗（去控制字符、折叠空白、限 48 字，缺省或为空时给 `"画板作品"`），绝不参与任何路径拼接 |
| origin | string | 否 | 2026-12-25（融合技术书 r145）：对刀起点，`lower_left`（默认，省略 / `null` / 空串时保持左下角且与改动前逐字节一致，**不跟随全局文字起点 `/api/text-origin`**）或 `center`（激光头对准用户看到的图案正中心，不含过扫描滑行区；单层矢量、轮廓、光栅（含 `defer_gcode` 延迟落盘）与多图层 `layers` 全支持）。`center` 沿用文字的 `place_at_head` 语义：刀路坐标不变，开头以 `G92 X<中心X> Y<中心Y> Z0` 声明起点，多遍遍间回到起点，结尾关光（多图层含气泵时先 `M5 S0` / `M9`）后 `G0` 回到起点再 `M2`；非法值或非字符串返回 400 |
| 连接字段 | 见 §1.5 | 否 | 只记录，不连接设备 |

- **image_data_url / image_file（规则）**：
  - `image_data_url` 为 `data:image/…;base64,` 图片；`image_file` 为经 `/api/upload/raw` 或 `/api/upload` 上传后的受控位图文件名（仅限允许目录内 `.png/.jpg/.jpeg/.bmp/.gif/.webp`、≤20 MiB，禁 `.svg` 与路径穿越）。二者不可同时提供，均缺失返回 400。
  - `mode=raster`（及非矢量路径）完整解码为图片；`mode=vector` 与多图层（`layers`）为避免解压缩整幅位图，只解析图片头取宽高，校验格式可识别、头部尺寸有效（为 0 时 400）与请求体大小上限，**不校验像素数据**：头部合法但图片体损坏的文件会被接受并原样保存为 `<id>.png`，`/preview` 按文件扩展名原样回传（不解码、不会崩溃），损坏在浏览器渲染该图或按图片刻（光栅 / 位图元素）时才暴露
- **scene_json（规则）**：
  - 存为 `<image>.scene.json`；`mode=vector` 时据此直接生成矢量刀路（缺省时改用光栅并在 `vector_note` 说明）。
  - **导入的 SVG**（2026-11-26，技术书 r66）：`type:"image"` 元素带 `customData.moss_vector` `{version:1, size:[w,h], paths:[{rings, open, fill, stroke}]}`（坐标为相对轮廓左上角的 mm；`rings` 为闭合环、同一项内按非零规则一起填，孔已按方向区分；`open` 为开放线；白色填充另带 `fill_white:true`，白色描边另带 `stroke_white:true` 与 `stroke_width`（mm），缺省当深色）时按矢量处理、不算位图：按元素框等比拉伸，元素 `scale` 为负时翻转、`angle` 旋转；
  - 刻法 `canvas` 按 `fill` / `stroke` 填满 / 描边，`outline` 只描边，`fill` 填满并描边，`cut` 外轮廓与孔整组切（孔反向补偿）。
  - 版本不认识、缺尺寸、坐标非数字返回 400；超过 20000 个图形或 400000 个点拒绝。
  - 不带 `moss_vector` 的图片仍按位图（`has_image`）。
  - 导入 DXF 由前端转成同一格式（全部闭合轮廓放进同一项、按嵌套层数定方向，`fill:false, stroke:true`）。
  - **摄像头参考底图**（r69）：`customData.moss_reference:true` 的图片元素永远跳过——不刻、不算位图、不计入排版范围，前端给激光的导出图也不含它
- **mode（规则）**：
  - `vector`（2026-11-16 起前端默认）直接把场景元素转成刀路：手绘笔画按中心线一笔、不闭合，直线 / 箭头 / 矩形 / 菱形 / 椭圆按形状描边（圆角与弯曲按元素 `roundness` 换算成画板同款曲线，2026-12-24 技术书 r134），有填充色的闭合图形与文字元素用矢量扫描线填满（文字元素转字形轮廓后先焊接，交叠笔画合成一笔，2026-11-17 技术书 r44；`laser_core::vector_plan::scan_fill`，设置见 `fill_options`），先填充、再描轮廓与笔画，2-opt 缩短空走；
  - 场景含用户插入（上传）到画板的图片时，`vector_style=cut` 返回 400 明确拒绝（r63，禁止带切割高功率慢速参数回退为整幅位图扫描），非切割刻法改用 `raster` 并返回 `vector_note`，结果另含 `path_optimization`、`fill_options`（有填充时为实际设置，否则 null）、`removed_duplicates`；
  - `raster`（转图片光栅扫描：2026-11-17 技术书 r45 起与 §3.4 图片预览同一套引擎——透明按白色、按材料线距（可乘 `line_interval_scale` 0.5～3）重采样到成品尺寸，`image_mode` 等图片模式字段同图片预览（默认 `auto`，线稿多按 Otsu 阈值），不支持 `pass_through`；过扫描、双向与扫描偏移取 `fill_options`（同图片预览）；结果另含 `image_mode`、`pixel_size_mm`、`scan_options` 等，同图片预览。此前固定 0.1 mm 点距、灰度 128 一刀切、过扫描固定 1 mm）；
  - `outline`（导出图沿深色区域描边，`trace_grayscale` + 路径优化 + `write_outline`）；其他值 400。
  - 未传时按全局开关（§3.10c：矢量 → `vector`，转图片 → `raster`）；结果另含 `engrave_route`（`vector` 或 `image`）
- **width_mm、height_mm（规则）**：
  - 成品尺寸。
  - 手填一边按比例算另一边，两边都填锁定比例放进该框，超出可用幅面返回 400。缺省、空串、null 或 0 视为没填。
  - 两边都没填时统一按**画板真实比例**（默认 `0.25 mm/画板单位`，即 1 mm = 4 单位；含导入 SVG/DXF 时沿用其 `moss_vector.canvas_mm_per_unit`，缺省 0.25，须有限且在 `(0, 100]` 内，否则 400）换算（2026-12-27 用户拍板：“板上多大就刻多大”）：
    - `vector`：沿用整幅场景几何外框 × 比例（再加过扫描或引线余量，只刻选中也按整幅排版，纯一维线夹紧最小边 0.1 mm）；
    - `raster`、`outline` 和矢量遇位图回退光栅：优先用 `image_frame`（含前端导出的描边留白，因此有描边的手画图比矢量中心线略宽一个描边厚度；纯照片无描边差异为 0），未传 `image_frame` 但带有效 `scene_json` 时直接按场景元素画板外框 × 比例；
    - 多图层（`layers`）：按所有非空层外框（`layers.raster_frame ∪` 矢量层外框）× 比例（优先取雕刻层、切割层、图片层导入比例，否则 0.25）；只有图片层参与时成品宽度不含过扫描，左下角起刻的 `frame_mm` 仍含两侧滑行；
    - 采用画板原比例时返回 `native_size:true` 与 `fit_note`。**仅当请求既无 `image_frame` 又无有效 `scene_json`（只传一张图的旧接口调用）时，保持旧规则按导出图每像素 `0.1 mm` 换算**。放不下机器幅面才等比缩小并返回 `auto_fitted:true` 与说明，每侧留该轴行程的 2%、至少 2 mm（r71），光栅另预留实际过扫描。
- **vector_style（规则）**：
  - 仅 `vector`（2026-11-17 技术书 r46 / r47）：`canvas`（按画布颜色：设了背景色的闭合图形填满、线条颜色可见的描边，文字填满并描边；缺省值，只为接口兼容）/ `outline`（闭合图形与文字只描边，只设了背景色的图形也描边）/ `fill`（闭合图形与文字都填满并描边）/ `cut`（r47：沿闭合图形与文字轮廓切穿，开放线条沿线切；先内后外规划，切缝补偿按嵌套层数定方向——偶数层是零件外框往外、奇数层是孔往孔里，同一段文字整组补偿；规划后再加桥位、引线、过切；必须有该厚度的切割参数，否则 400“材料库里还没有「…」的切割参数…”）；手绘、开放直线与箭头在非切割刻法下始终刻一笔。
  - `fill` 取材料库填充（raster）参数，`cut` 取切割参数，其余取描边参数。
  - **白色表示不刻**（2026-12-25，技术书 r139；三个通道都大于 245 算白色，画板深色主题下显示为画布底色）：`fill` / `canvas` 下白色图形、文字与线条不出光，画在它下面的填充与线条被盖住的部分也不刻，全被盖住时 400；`outline` 下白图案压在非白色填充上才描边，单独的白框与白线不刻；`cut` 不看颜色。
  - 只刻选中或分图层时，不在范围里的元素自己不刻，其中的白色照样遮挡；互相交叉的白色图形太多、算不过来时 400。
  - 结果回显 `vector_style`；其他值 400。
  - 前端画板提供 `outline`（默认）/ `fill` / `cut` 并总是显式发送
- **fill_options（规则）**：
  - 仅 `vector`，用于有填充色的图形与文字元素（线距取材料像素间距）；重叠的填充图形（含一个包住另一个）先合并再填，重叠处只刻一遍，不重叠的各自单独填；有填充时成品四周再让出过扫描距离，关光滑行也不越出成品范围。
  - 2026-11-16 对齐 LightBurn Fill 模式，全部可省略：`grouping`（`all` 默认，每行横穿所有图形、图形之间 `G1 S0` 匀速滑过 / `individual` 一块块蛇形扫完 / `contour` 沿轮廓填：从边往里每隔一个线距走一圈，放不下一圈的窄处沿中线走一道，没有扫描线，所以扫描角度、交叉、双向、过扫描与扫描偏移都不起作用、也不留过扫描的边，最外圈就是边，填满的图形不再另外描边（没填的图形与开放线条照旧描）；图形太复杂算不过来时 400 并提示换“一次填完” / `auto` 把前三种各规划一遍、按 `machine_motion` 估整件单遍用时，自动用最短的，相同取靠前的；开了 `cross_hatch` 时不考虑 `contour`，`contour` 太复杂时跳过它；排版位置与 `all` 一致。2026-12-25）、`angle_deg`（扫描角度，按机器视角逆时针，0 横扫，±360 内）、`cross_hatch`（再转 90° 扫一遍，默认 false）、`bidirectional`（默认 true；false 时回程不出光）、`overscan_mm`（每行两头关光多走的距离；省略、null 或 `"auto"` 按 v²/(2a) 自动、取 0.1 mm 整、限 1 ~ 20；数字 0 ~ 20，0 关闭）、
  - `acceleration_mm_s2`（自动过扫描用，默认 1000）、`scan_offset_mm`（双向扫描错位补偿 ±2，每行逆着行进方向挪一半）、`scan_offset_table`（2026-11-16 对齐 LightBurn Scanning Offset Adjustment：`[[速度 mm/min, 偏移 mm], …]`，1 ~ 32 行，速度 > 0 且不重复、偏移 ±2，可乱序（按速度排好），按本次加工速度线性插值、低于首行 / 高于末行取端点值，给了就覆盖 `scan_offset_mm`；省略、null 或空数组不用表）；越界或类型不对 400
- **layers（规则）**：
  - 2026-12-07（技术书 r95，S1 + S2）：多图层单任务先雕后切与气泵控制。
  - 结构 `{version?:1, raster_image_data_url?, raster_image_file?, raster_frame?:{x,y,width,height}, items:[{kind, element_ids, vector_style?, power_percent?, feed_rate?, passes?, air?}]}`（`raster_image_file` 与 `raster_image_data_url` 二选一，语义同顶层 `image_file`）。
  - 需同时传 `scene_json`；与顶层 `mode` / `vector_style` / `laser_mode` / `manual_params` / `feedback_params` / `selected_element_ids` 互斥（并存返回 400 `detail.error_code="layers_conflict"`）；不传或为 `null` 时走旧单模式路径、输出逐字节不变。
  - `items` 含 1~3 项且 `kind`（`image` 图片雕刻 / `engrave` 矢量雕刻 / `cut` 切割）不重复，未知键拒绝；`element_ids` 为属于该层的画板元素 ID 数组（`0~10000` 个非空字符串，跨层重复 ID 返回 400，未显式归层的绑定文字 `containerId` 跟随容器）；位图元素只能放入 `image` 层，`engrave` 与 `cut` 层包含位图返回 400；无有效图形的空层自动忽略并写入 `artifacts.layer_note`（全空返回 400）；
  - `image` 层非空时须同时提供 `raster_image_data_url`（或 `raster_image_file`，只含该层元素、`exportPadding:0`）与 `raster_frame`（画板坐标正宽高外框）。
  - `vector_style`（`canvas` / `outline` / `fill`）仅允许在 `engrave` 层；`power_percent`（`1~100`）、`feed_rate`（`100~6000` 整数）、`passes`（`1~5` 整数）省略时按该层查材料推荐（`cut` 层非空且材料库无该厚度切割参数时照旧 400）。
  - **气泵 `air`（r95 ②③，S2）**：完全以最近一次工作台握手记住的固件气泵三态能力（`Present { command: "M8"|"M7" }` / `Absent` / `Unknown`）为准，不猜且不支持手动放行（传入 `air_command` / `air_override` / `air_assist_override` 一律 400 `air_assist_unavailable`）；
  - 当能力为 `Present` 时省略 `air` 默认切割层 `true`、雕刻层 `false`，当能力为 `Absent` 或 `Unknown` 时省略 `air` 全部默认 `false` 且不报错，任何层显式传 `air:true` 则返回 400 `detail.error_code="air_assist_unavailable"` 并给出中文原因（区分固件 `$CD` 明确无引脚 `NO_PIN` 与固件未报告冷却配置）。
  - 后端按所有非空矢量层外框 ∪ `raster_frame` 统一排版对齐，固定按 **`image` → `engrave`（先填充后描线）→ `cut`（先内后外）** 合成单份 G-code（全文件唯一 `G92`；**仅当至少一层启用气泵时**才在文件头写 `M9`、开气泵层在关光后首个 `G0` 空走前写 `M8`/`M7` 并在该层全部遍数结束后写 `M9`、文件尾写 `M5 S0` / `M9` / `M2`；没有任何层启用气泵时整份文件不出现 `M7`/`M8`/`M9`、文件尾为 `M5 S0` / `M2`，r96 ②；单次写盘与单次 SHA-256，层内多遍连续执行不回原点）
- **defer_gcode（规则）**：
  - 默认 `false`（同步落盘并返回冻结 `gcode_sha256` 与 `confirmation_snapshot`）。
  - 显式传 `true` 时仅对单层光栅模式启用后台有界池异步落盘：接口先返回预览图、`MTPB` 孪生缓存、工时、凸包与 `artifacts.gcode_materializing=true`（不返回伪 SHA，`confirmation_snapshot=null`），同一发起方、同一目标机器、同一素材的较新预览（按生成开始先后）或取消自动中止旧任务（零孤儿文件），不同机器互不取消，生成较早却后入队的预览以 409 取消；排队中的刀路估算内存合计超过 128 MiB 时改在请求线程同步落盘；
  - 过程记录在落盘冻结后按冻结 SHA-256 校验补存 G-code 附件（`generate_attachment`，失败记 `attachment_failed`）；`confirm_send` / `frame` / 严格模式审批 / `/api/registration/preview` / `/preview?path=*.gcode`（含 `&download=1`）全部自动阻塞等待落盘冻结后再按既有门禁重算物理 SHA-256

后端直接生成光栅、轮廓或多图层合成 G-code（`generate_draw_artifacts`），写入运行目录 `generated_assets/`，创建 `source_type="draw"` 的 workflow（同时记录发起方 `origin` 与统一展示名 `display_name`）并冻结 `confirmation_snapshot`。
- 成功 `result` 含 `workflow_id`、`status=preview_ready`、`gcode_file`、`gcode_sha256`、`gcode_lines`（非空行数）、`gcode_bytes`（文件字节数）、`image_file`、`time_estimate`、`origin`（`"lower_left"` 或 `"center"`；历史老记录缺失该字段时读回与反馈重生成均按 `"lower_left"` 处理）、`origin_note`（`"开刻前把激光头移到图案左下角"` / `"开刻前把激光头移到图案中心"`）、`frame_mm:{min_x,max_x,min_y,max_y}`（以激光头起点为零点供红光走边框：`center` 为 `[-w/2, +w/2] × [-h/2, +h/2]` 不含过扫描，光栅按实际像素网格宽高居中）、`frame_hull_mm`（出光点凸包 `[[x,y],…]`，以激光头起点为原点，供橡皮筋走边框；含圆弧或出光点不足时为 null）、`artifacts.width_mm/height_mm/mode`（实际成品尺寸与生成方式）、`artifacts.canvas_mm_per_unit`（2026-12-27：本次排版实际使用的 mm / 画板单位比例——矢量与多图层取 `LayoutTransform.scale`，按图片加工取成品宽 ÷ `image_frame` 或场景外框宽；含过扫描、引线、自动缩小或手填宽高时均给真实比例；无画板范围的旧纯图请求省略该字段；随 workflow 持久化，经 `POST /api/workflow {action:"status"}` 恢复可见）、
- `artifacts.param_source`（r111：命中已登记机器时为 `{kind:"machine"|"library", machine_name?, source?, updated_at?}`，未命中已登记机器时省略；单模式 `raster` 与多图层 `image` 层按 `photo → raster` 叠加查找，并同 §3.6 回显 `artifacts.midtone_gamma` 与 `artifacts.midtone_gamma_source`）、`draw_lab:{job_summary, content_fingerprint}` 与 §1.4 的 `web`。
- 持久化并回传的 `result.input` 剥离 `image_data_url`、`scene_json` 与 `layers.raster_image_data_url`（场景文件已落盘为 `artifacts.scene_file`，反馈采纳时从该文件回载，缺失或损坏直接报错不静默降级）。`outline` 没有可描边的深色图形时 400。
- 多图层请求成功时 `artifacts.mode="layers"`、`artifacts.actual_params=null`、`artifacts.laser_mode`（含非空切割层时为 `"cut"`，否则 `"engrave"`）、`artifacts.air_assist:{used:bool, command:"M8"|"M7"|null, capability:{state:"present"|"absent"|"unknown", command:"M8"|"M7"|null}}`，
- 并新增 `artifacts.layers[]`（每项含 `index`、`kind`、`label`、`mode`、`elements`、`power`、`power_scale`、`power_percent`、`feed_rate`、`passes`、`air`、`air_command:"M8"|"M7"|null`、`laser_mode`、剥注释后的待发送行号区间 `lines:[start,end)`、`estimated_seconds`，命中已登记机器时另含该层 `param_source`，`engrave` 层另含 `vector_style`、`cut` 层另含 `cut_options`；`draw_lab.job_summary` 同步带 `mode:"layers"`、`layers` 与 `air_assist`）以及合成白底彩色刀路预览图 `path_preview_file`。
- 2026-11-17（技术书 r49）起画板记录的 `draw_lab.job_summary` 按实际模式填写：`mode` 为 `vector` / `raster` / `outline`（此前矢量也写成 `raster`，摘要“策略”显示错），另有 `vector_style`（矢量刻法）、`task_type`（`cut` / `engrave`）与 `pixel_size_mm`（光栅线距）；
- 2026-11-26（技术书 r68 / r97）起当 MOSS 生成的 `M4` 雕刻或切割层有效进给速度大于 `machine_motion` 两轴最大速度中的较小值时，`artifacts.warnings` 与 `draw_lab.job_summary.warnings` 返回非阻断提示（雕刻层提示 `"雕刻速度 X mm/min 超过固件最大速度 Y mm/min，固件会自动降速，工时与出光效果会偏离设定"`，切割层提示 `"切割速度 X mm/min 超过固件最大速度 Y mm/min，固件会限速、用时变长"`，均不夹紧或修改原速度；未超速时不带该键）；
- 仅当上传 G-code（含两点对位变换后的 G-code）中真正使用 `M3` 恒功率的出光运动段在 X 或 Y 轴的速度分量高于可信的对应轴 `max_rate_mm_per_min`（仅采信最近握手读回的固件上限或后端已保存机器档案 `laser_machine_profiles`，固件优先于手填档案；请求自带的 `machine_motion` 只用于非阻断提示，不触发拦截）时，预览阶段才返回 HTTP 400 `detail.error_code="feed_exceeds_max_rate"` 并提示“请在原软件里把速度降到 N mm/min 以下重新导出”（可信上限未知时保持原有警告行为，不拦截）。
失败 400：各校验文案；`保存画板素材失败: …`。前端未收录的字段（`threshold`、`dither_algorithm`、`raster_quality_strategy` 等）当前被忽略。

### 3.2a `/api/draw/state`（创作画板持久化状态）

- **本机权限边界**：上游仍先执行来源与 Bearer 鉴权（非回环未鉴权返回 401）。
  - 进入该路由后，`GET` 与 `POST` 仅允许本机调用方（`CallerContext::Desktop` 与 `CallerContext::Loopback`）；局域网配对连接（`CallerContext::Lan`，其中 `POST` 由上游 `is_reference_data_write` 返回 403 `lan_read_only`，`GET` 由本路由返回 403）以及语音、MCP 桥、审批、网关调用方全部返回 `403`（`画板状态只能在本机界面访问`），避免局域网终端读出或改写桌面本机画布。
- **接口行为**：读写运行目录 `draw_state.json`，供桌面端在端口变化或重启后恢复画板（含 `exists`、`scene`、`last_preview`、`form`、`last_accepted_fingerprint`）。`POST` 请求体上限 8 MiB，支持局部字段补丁更新，已知字段的值格式不符返回 400。GET 或 POST 发现损坏的存档会先改名为 `draw_state.json.corrupt-<时间戳>`，再从空状态继续。
- **设备连接选择**：
  - `form` 只保存 `material`、`thickness_mm`、`width_mm`、`height_mm`、`image_strategy`、`vector_style`、`image_mode`、`line_interval_scale`、`halftone_cell_mm`、`halftone_angle_deg`、`gray_min_power_percent`、`vector_simplify_factor`、`custom_params`、`custom_power`、`custom_feed`、`custom_passes` 和 `selected_only`。其他合法键名（包括连接和凭据字段）直接丢弃。
  - 串口与网络目标仍由当前浏览器的画板设置或工作台继承逻辑决定，前端恢复时忽略旧存档中的连接字段。
- **非本机前端退路**：非本机浏览器（如局域网手机 / 平板端）收到 `GET` 的 403（或其他失败响应）时，保留前端现有的错误退回本机缓存机制——画布、图片与上个任务仅保存在各自浏览器的 `localStorage` 中，不读取桌面本机画布。

IPv6 网络目标显示为 `[<device-ip>]:<端口>`。续雕比对同一地址和端口，也接受早期记录的同目标无括号格式。

### 3.2b 创作画板 AI 生图与局部微调（`local-op` / `ai-settings` / `ai-generate` / `ai-parse-instruction` / `ai-edit` 均已实现，融合技术书 r113）

设计见 [创作画板 AI 生图与局部微调设计](../../integration/draw-ai-design.md)。字段与错误码由 `laser_contracts::draw_ai` 定义；已注册 `POST /api/draw/local-op`（DA-04）、`/api/draw/ai-generate`（DA-08a）、`/api/draw/ai-parse-instruction` 与 `/api/draw/ai-edit`（DA-11）。

- **通用**：
  - 图片一律以 `data:image/...;base64,` 数据 URL 传递（`image_data_url`），与 Excalidraw `addFiles` 的 `dataURL` 同形；请求体（含 base64 编码后的图片）不超过 20 MiB，即图片本身约 15 MiB 以内，长边不超过 4096 px、只认 PNG / JPEG / WebP（透明处按白色），处理后长边不超过 2048 px。
  - 失败沿用全站格式 `{ success: false, result: <简短中文>, detail: { error_code } }`，HTTP 状态由错误码决定，`result` 不含密钥、完整 URL 或上游原文。
  - 生成、指令解析与微调路由只处理画布素材，不接触设备，局域网与配对手机都可调用（r113 ⑤）；过程记录对指令解析只记字符数和动作类型，其余只记请求与响应的字节数，不另存图片。
- `GET /api/draw/ai-settings` 仅返回 `{ can_edit, draw_image, draw_edit, draw_text, registry_revision }`。仅桌面主窗口的 `can_edit` 为真。
  - 未初始化时 `registry_revision` 为 0。
  - 三个通道各含 `readiness`、`binding_mode`，可附 `provider_id`、`provider_name`、`protocol`、`model`、`binding_scope`、`reason`。
  - 移除 `POST /api/draw/ai-settings` 与 `POST /api/draw/ai-test`，配置、测连和模型刷新见 §3.2c。
- **`POST /api/draw/local-op`**（DA-04，已实现）：请求 `{ image_data_url, size: { width_mm, height_mm }（元素当前画布尺寸，0～10000）, raster_px_per_mm?（1～50，默认 10，只用于 reprocess）, action, ...动作参数 }`，动作字段与其余字段平铺在同一层。不需要 AI 开启，不联网。
  - `denoise { min_area_px? }`：去掉面积小于阈值的黑色孤岛并填平同样大小的白色针孔，尺寸不变；不传面积按 0.2 mm² 用图片像素 / `size` 换算。
  - `thicken` / `thin` / `close_gaps { radius_px（1～20） }`：加粗 / 变细 / 补断线，欧氏距离、转角为圆。加粗时内容离图片边缘不足半径会四周等量补白边，返回的 `bitmap.width_px / height_px` 随之变大，前端按新旧像素比例放大元素并保持中心不动。变细后整条消失的线条计入 `stats.removed_island_count` 并在 `warnings` 提示。
  - `add_cut_frame { offset_mm（0.5～20）, hang_hole_diameter_mm?（2～10） }`：内容（灰度 ≤ 245）外扩后取最外层轮廓，返回 `cut_frame`：闭合路径数组（mm，元素左上角为原点、y 向下，可超出元素范围，工作栅格与回毫米统一按同一 `ppm` 像素中心对齐，细扁图形不失真），先是各块外框（面积从大到小），有挂孔时最后一条是挂孔圆；内容分得太开时分成多块并在 `warnings` 提示块数；此动作 `bitmap` 为空、`stats` 全为 0。
    - 挂孔优先放在面积最大一块的最高点正上方，孔边离内容 ≥ max(外扩, 1 mm)、外壁厚 ≥ max(外扩, 1.5 mm)。
  - `reprocess { threshold?, min_area_px? }`：用保存的原图按二值预设重跑清理（裁白边 → 按 `size` 长边 × `raster_px_per_mm` × 2 缩小、封顶 2048 → 阈值，不传用 Otsu → 去杂点），原图分辨率不够时在 `warnings` 提示。重新裁白边后宽高比可能略变，前端按返回的像素宽高保持长边。
  - 输入不是纯黑白时，`denoise` 与三种形态学动作先按中灰分界转黑白，并在 `warnings` 提示。
  - 响应 `DrawLocalOpResult` `{ action, bitmap?: { image_data_url（黑白 PNG）, width_px, height_px }, cut_frame?, stats: { island_count, removed_island_count, dropout_count（沿剪影切割会掉出的内孔数） }, warnings }`。
  - 错误：未知动作、字段或参数越界、不是 `data:image/...;base64,`、base64 不合法、空白图、处理后没有内容 → 400 `invalid_request`；超过 20 MiB、长边超 4096 或格式不支持 → 413 `image_too_large`；同时进行的本地微调已有 4 个 → 409 `draw_ai_busy`。
- **`POST /api/draw/ai-generate`**（DA-08a，已实现；PR-07/08 扩展多协议与可取消异步执行）：
  - 请求 `{ preset, prompt（≤ 500 字）, target_long_side_mm?（默认 50）, work_area?, raster_px_per_mm?（1～50，默认 10）, centerline?（默认 false，只允许 `line_art`，其余 400）, request_id?（可选，关联 `ai-cancel`） }`（未知字段拒绝，请求体上限 64 KiB），`preset` 取 `line_art` / `cut_silhouette` / `stamp_seal` / `woodcut` / `photo_engrave` / `simple_svg`。落画布长边 = 请求值与幅面短边 × 80% 取小。
  - 检查顺序：请求校验（400）→ 绑定供应商停用 409 `draw_ai_disabled` → 未绑定或缺少必要配置 409 `draw_ai_not_configured` → 慢许可池满额 409 `draw_ai_busy`。
  - OpenRouter 图片预设调 `POST {base_url}/images` 或 Chat 多模态 `/chat/completions`，只收内联 base64（不拉取外链）；`openai_compat` 对 `gpt-image-*` 首包省略 `response_format`，其余兼容模型首包带 `response_format: "b64_json"` 且仅在 HTTP 400/422 明确拒绝该字段时去参重试一次（绝不对超时/网络/5xx/下载失败重试，全程附 `User-Agent: moss/<ver>` 并共享 90 秒截止时刻）；
  - 另支持 `gemini_native` 与百炼 `dashscope` 版本精确异步分流（见下表）；图片解码前 ≤ 20 MiB、长边 ≤ 4096，再经 `craft_post::clean` 按预设二值化或保留灰阶、裁白边、按落画布尺寸重采样；
  - `simple_svg` 调下表文本接口（`draw_text`，复用公共思考参数/数组 `content`/`<think>` 剥离/HTTP 200 内嵌错误识别，最多 2 次发送），从回复里提取 `<svg …</svg>`（优先 fenced 代码块，`<svg` 后须为空白或 `>`，按嵌套深度配对外层 `</svg>`，≤ 512 KiB）。
  - 响应 `DrawAiGenerateResult` `{ preset, layer（image / engrave / cut）, size（建议落画布尺寸，mm）, output, stats, model, warnings }`：`line_art` / `woodcut` / `photo_engrave` 的 `output` 为 `{ kind: "bitmap", image_data_url, width_px, height_px, original_data_url? }`（黑白预设附灰度原图、长边 ≤ 1024，供 `local-op` 的 `reprocess` 本地重调）；
  - `cut_silhouette` / `stamp_seal` 描成闭合轮廓 SVG（mm 单位、`evenodd`；像素数超 `laser_core::trace::TRACE_MAX_PIXELS` 如 2048×2048 时先按比例缩到上限内再描并保持 mm 尺寸准确）、`simple_svg` 原样返回 SVG，均为 `{ kind: "svg", svg }`，前端走「导入 SVG」同一清洗链。
  - `line_art` 带 `centerline: true` 时改为提取单线中心线（`craft_post::centerline`），输出只描边的开放折线 SVG（`fill="none"`），`layer` 为 `engrave`。
  - 剪影会掉出内部块或分成多块时在 `warnings` 提示。
  - 上游 90 秒超时 504 `draw_ai_upstream_timeout`；不跟随重定向；401 / 403 / 402 / 429 / 400 / 404 / 其余状态分别给“密钥无效 / 额度不足 / 太频繁 / 拒绝请求 / 地址或模型不存在 / 出错（HTTP n）”的简短中文（502 `draw_ai_upstream_failed`），不回显上游正文与密钥。
  - 非 2xx 摘要过程记录额外附白名单 `error_code`。
  - 请求在鉴权并抢占慢许可后立即归还 `ConnPermit`，转由 Tokio 异步执行并支持实时取消/断连中止（不占急停连接）。
- **`POST /api/draw/ai-parse-instruction`**（r116 新增，r117 收紧，PR-08 切入 `draw_ai_text` 独立池）：
  - 接受 `{ instruction, is_bitmap, current_width_mm?, current_height_mm?, surface_only_material, request_id? }`（必填布尔值，指令 1～200 字，可选当前尺寸为正数且 ≤ 10000 mm，上限 64 KiB，拒绝未知字段）。
  - 按 `draw_text` 绑定取模型和凭据，走独立 `draw_ai_text = 2` 慢许可池（不与 `draw_ai_image = 1` 互相阻塞），与 `simple_svg` 复用文本槽，共享 15 秒总截止时刻（不发 `temperature`，首包 512 token，支持已知平台关思考、`max_completion_tokens` 切换/重试、数组 `content`、`<think>` 剥离与隐藏思考耗尽单次 2048 重试，单次调用最多 2 次 HTTP 发送，仅重试拿到合法正文后写缓存）。
  - 成功返回 `result: { route: "local", actions: [...] }` 或 `result: { route: "semantic_edit" }`。
  - 每步由 `action` 指定，允许 `thicken`、`thin`、`denoise`、`cut_frame`（可传 `offset_mm` 0.5～20、`hang_hole` 布尔值）、`scale_to_mm`（`width_mm` / `height_mm` 至少一项，1～2000）、`move_to_layer`（`layer` 为 `image` / `engrave` / `cut`）。
  - **仅当模型显式输出 `{"route":"semantic_edit"}` 时才路由为语义重绘**；模型空输出、思考截断、HTTP 200 内嵌错误、非 JSON、动作数不在 1～3、未知字段或越界一律返回 502 `draw_ai_invalid_output` 并中止，绝不降级触发付费发图重绘（修订 r116）。此接口不接收图片、不执行动作。前端单独检查图层与材料限制。
- **`POST /api/draw/ai-edit`**（DA-11，已实现；PR-05 扩展 `expected_target`，PR-08 扩展 `request_id?`）：
  - 请求 `{ image_data_url, instruction（≤ 200 字）, size（元素当前 mm 尺寸）, preset?, expected_target: { provider_id, protocol, binding_scope, registry_revision }, request_id? }`（未知字段拒绝，请求体上限 20 MiB）。
  - `preset` 只接受落图片雕刻层的 `line_art` / `woodcut` / `photo_engrave`，不传按 `photo_engrave`，其余 400。
  - 检查顺序与错误码同 `ai-generate`（改图模型取 `extras.edit_model_id`，空则 `model_id`），与位图生图共用 `draw_ai_image = 1` 慢许可池；图片按 `local-op` 同样的规则解码，超限 413 且不外发。
  - 必填 `expected_target`，其中 `binding_scope` 包含 `{ protocol, canonical_origin, approved_service_path_prefix }`。
  - 未绑定返回 `409 draw_ai_not_configured`，供应商、协议、源站、租户路径或版本漂移返回 `409 draw_ai_target_changed`，均不上传。
  - 上传给模型的是灰度 PNG（长边 ≤ 2048），OpenRouter 调 `POST {base_url}/images` `{ model, prompt: 指令 + 保持主体构图 + 预设约束, n: 1, response_format: "b64_json", aspect_ratio: 最接近 size 宽高比的枚举值, input_references: [{ type: "image_url", image_url: { url: <PNG 数据 URL> } }] }`。
  - 响应同 `ai-generate`（`output` 一定是位图，黑白预设同样附原图），失败不返回半成品；前端按结果宽高比放进原包围盒居中原位替换。
- **`POST /api/draw/ai-cancel`**（Phase 3 PR-08 新增）：
  - 请求 `{ request_id（1～96 ASCII [A-Za-z0-9_.-]）, task_generation? }`（未知字段拒绝，请求体上限 4 KiB），不进入慢许可池、整条排除 `ProcessTrace`，在 ≤ 50 ms 内返回 `{ cancelled, status（accepted|accepted_pending|already_cancelled|already_finished|stale_generation）, request_id, task_generation?, message }`。
  - 按 `(caller_identity, request_id, task_generation)` 鉴权与代次隔离：跨调用方取消返 `403 ai_cancel_forbidden`；先取消后登记写短期有界墓碑（上限 64、TTL 60 秒）令后续同 `request_id` 任务直接 `409 draw_ai_cancelled` 且 0 次外发；重复取消幂等返 200；旧任务迟到取消（`request_id` 或 `task_generation` 不匹配）返 200 且绝不影响新启动任务（断言 A10）。
  - 生图/改图响应不回传 `request_id`，需取消时由客户端生成并传入。
- **错误码**：`draw_ai_disabled`（409，绑定供应商已停用）、`draw_ai_not_configured`（409，未绑定或缺必要配置）、`draw_ai_busy`（409，已有 AI 请求在进行）、`draw_ai_cancelled`（409，任务已由取消接口、TCP 断连或停机中止）、`draw_ai_target_changed`（409，`RegistryRef` 改图目标协议/源站/租户路径/账本版本已变化，须重新确认）、`invalid_request` / `prompt_too_long` / `invalid_settings`（400）、`ai_cancel_forbidden`（403）、`image_too_large`（413）、`ai_probe_busy`（429，测试连接、槽位测模型或模型刷新并发已满 2 路）、`draw_ai_upstream_failed` / `draw_ai_invalid_output`（502）、`draw_ai_upstream_timeout`（504，上游超时 90 秒）。

| 协议与默认地址 | 测试和模型列表 | 文本接口前缀 | 生图 / 改图 |
| --- | --- | --- | --- |
| `openrouter` · `https://openrouter.ai/api/v1` | `/key`、`/images/models` | 配置地址 | `/images` 或 Chat 多模态 `/chat/completions`（`modalities: ["image", "text"]`），均仅收内联 base64，不拉取外链 |
| `openai_compat` / `local_gateway` · `https://api.openai.com/v1` | `/models`（Magpie 另查 `?kind=image`） | 配置地址（保留中转路径） | `/images/generations` & multipart `/images/edits`，或显式/自动 Chat 多模态 `/chat/completions`（仅收内联与结构化 URL，Markdown 外链默认关闭） |
| `gemini_native` · `https://generativelanguage.googleapis.com` | `/v1beta/models`（`x-goog-api-key` 头） | `/v1beta/models/{id}:generateContent`（`responseModalities: ["TEXT"]`） | `/v1beta/models/{id}:generateContent`（`x-goog-api-key` 头、URL 永不含密钥、Gemini 专用比例表、跳过 `thought: true`、单参考图） |
| `dashscope` · `https://dashscope.aliyuncs.com` | `/compatible-mode/v1/models` | 源站 + `/compatible-mode/v1` | 见下方「`dashscope` · `https://dashscope.aliyuncs.com`」详述 |

- **`dashscope` · `https://dashscope.aliyuncs.com`（生图 / 改图）**：
  - `qwen-image*` 走同步 `multimodal-generation/generation`；`z-image` / `z-image-*` 仅文生图走同步 `multimodal-generation/generation`（仅传 `size: "1024*1024"` 与 `prompt_extend: false`，改图直接拒绝且 0 外发）；
  - `wan2.7-image` / `wan2.7-image-pro`（含快照后缀）支持文生图（`1024*1024`）与参考改图（`1K`，发网前先校验实际像素宽高 `240..=8000` 与比例 `1:8..=8:1`，不传 `prompt_extend`），走异步 `image-generation/generation`；`wan2.6-t2i` 走异步 `image-generation/generation`（按阿里云百炼官方常见比例推荐表 `1280*1280` / `1472*1104` / `1104*1472` / `1696*960` / `960*1696` 映射）；
  - `wan2.5-t2i-preview`/`wanx2.1-t2i-*` 走异步 `text2image/image-synthesis`（按 V2 交集规格 `1024*1024` / `1280*960` / `1280*720` 等映射）；`wanx2.1-imageedit*` 走异步 `image2image/image-synthesis`；未适配 `wan*`/`flux*`（含 `wan2.5-i2i-preview`）明确拒绝（均按版本严格分流，POST 严格 ≤ 1 次，轮询核对 `task_id`）

- 慢 AI 请求（`/api/draw/ai-generate` / `ai-edit` / `ai-parse-instruction`、`/api/ai/providers/test`、`/api/ai/providers/{id}/models/refresh`、`/api/ai/slots/{slot}/test`）在 HTTP 入口完成鉴权、慢许可抢占（`draw_ai_image = 1`、`draw_ai_text = 2`、`provider_admin_probe = 2`，满额立即拒收）与取消登记后**立即归还 `ConnPermit`**，转由 Tokio `tokio::select!` 异步执行，监听 `ai-cancel`、客户端 TCP 断连与停机信号，确保急停（`/api/safe-action`）与控制查询不受阻塞（断言 A12）。
- `/api/draw/ai-generate` / `ai-edit` / `ai-parse-instruction` 可选附带 `request_id` 字段关联取消。
