# 创作画板 AI 生图与局部微调设计

本文沉淀创作画板（`/draw`）引入 AI 生图与选中局部微调的业界调研结论及 MOSS 落地方案。用户已于 2026-12-13 拍板交互布局采用**方案 A（顶栏生图弹窗 + 选中图形底部浮条）**（融合技术书 r113）。

> 备注：本设计仅作用于画布素材生成与编辑，不触碰发送链路；任何出光与运动仍须经现有预览、材料安全检查与 `confirm_send` 门禁。
>
> **2026-12-21 第 6B 批统一供应商账本扩展（以 [账本契约 §3.2c](../developer/api-contracts/ai-providers.md) 与 [AI 安全规范 §4.11、§4.14](../developer/safety/ai-providers.md) 为准）**：画板只使用统一供应商账本（5 协议：`openrouter` / `openai_compat` / `local_gateway` / `gemini_native` / `dashscope`，密钥共享自 `ai.provider.<id>.api_key`，`draw_image` / `draw_text` 独立绑槽且仅 `draw_text` 支持单层备用槽）；慢 AI 通道改为有界并发（生图/改图 `image=1`、文本解析 `text=2`、测连/列模型 `probe=2`）并支持 `POST /api/draw/ai-cancel` 主动中断（后端释放 `ConnPermit` 后在独立 Tokio 运行时执行）。

> `GET /api/draw/ai-settings` 仅返回 `{ can_edit, draw_image, draw_edit, draw_text, registry_revision }`。配置入口和协议以 r122 为准。

进度见本文第 3 节。

---

## 1. 业界做法调研与避坑结论

调研覆盖商业头部（xTool Studio / AImake、Glowforge Magic Canvas、LaserPecker）与 2026 年活跃开源激光/画布项目（`barebaric/rayforge`、`amruthwo/BurnCraft`、`KizamuBeam/kizamubeam`、VTracer/Potrace + 骨架提取管线、Excalidraw AI 生态），提炼出 6 条直接指导开发的工程结论：

### 1.1 界面布局与入口共识
- **生图留在画布里，不拆独立大页面**：xTool（画布左侧竖栏）、Glowforge（顶栏 `+` 菜单）、Rayforge（`Tools → Generate Workpiece with AI...`）都把 AI 生图当成与「导入图片 / 导入 SVG」并列的素材入口，生成后一键落画布，不打断排版与预览节奏。
- **局部改图必须上下文触发并约束单选**：xTool 通过选中图片触发编辑面板 / 右键 AI Chat Edit；BurnCraft 把 AI 描边（`TraceMcp`）紧挨传统描边放在 `Image` 工具栏；Rayforge 在源码里硬约束 `len(selected) == 1`（`depthmap/frontend.py`），多选时直接禁用避免歧义。
- **材料与控制区不被 AI 挤压**：商业与开源软件均把模型配置、密钥与账号收在全局设置或独立中心，画布只按需浮出轻量弹窗或上下文条。

### 1.2 解决“AI 画的图不能直接切”的三道防线
通用生图模型输出的图像常带渐变、灰边、噪点、断线和悬浮碎块，同行普遍采用**三段式约束**而非单靠提示词：
1. **提示词制造约束前置**（xTool AImake / Glowforge）：按工艺绑定正向词（纯白底、高对比、闭合粗轮廓、连通结构）与负向词（无渐变、无柔和阴影、无照片写实纹理、无细碎悬浮点）。
2. **简单几何 / 标牌直出毫米级 SVG**（Rayforge `generator.py`）：System Prompt 强约束只输出 `<svg>`、带物理 `width="50mm" height="50mm"` 与一致 `viewBox`、全部闭合路径，跳过位图描边损失；复杂图才走生图模型。
3. **确定性后处理兜底**（VTracer / Potrace 激光工作流共识）：生图返回后必须经过白边裁切、Otsu/自适应二值化、**最小面积阈值剔除孤岛噪点**、节点简化（防止大量冗余锚点导致 GRBL 拐角降速烧糊）以及切割模式的连通性检查。

### 1.3 避开「线稿双线陷阱」（Double-Line Trap）
- **踩坑原因**：对细线条图像直接跑外轮廓追踪（Suzuki-Abe / Potrace / VTracer），算法会同时描出线条的左右两侧，把一笔画变成两条紧挨着的平行闭环，激光往返烧两遍导致木板焦黑或切穿。
- **工程解法**：
  - 实心剪影走现有外轮廓描边（`laser_core::trace::trace_binary`）；
  - 细线稿分两条路：简单图形直出 SVG 单线路径；位图线稿在二值化后提供**中心线骨架提取**（如 Zhang-Suen 细化 / `skeleton-tracing` 思路）或保留高对比位图走光栅直刻，避免机械描成双线。

### 1.4 局部微调必须“确定性与语义分流”（防重绘漂移）
- **踩坑原因**：把“线条加粗、缩放 80mm、加切割外框、去杂点、切变刻”这类操作也交给图像编辑模型重画，不仅耗时花钱，还会让原图主体走形（比如把猫的脸画变样）。
- **工程解法**：
  - 几何/工艺/清理操作走**本地确定性算法**（矢量直接改属性或做偏置轮廓，位图走像素形态学膨胀/腐蚀与连通域滤噪），原图零漂移、毫秒级响应；
  - 只有对选中图片做**内容级语义增删改**（如“去掉背景树”“戴副墨镜”“简化毛发纹理”）才调用云端图像编辑接口，并按原包围盒坐标与尺寸原地替换。

### 1.5 主流图像生成 / 编辑接口协议差异
国内外常见云端生图/改图接口并非统一格式。第一版先接了 OpenRouter（2026-12-13，r113 ⑧）；2026-12-15 按用户确认补齐 **OpenAI Images 兼容中转**（`openai_compat`）与 **阿里云百炼 DashScope 原生同步多模态**（`dashscope`，`qwen-image` / `qwen-image-edit`）。

| 协议类型 | 代表服务 | 文生图入口 | 选图编辑方式 | 返回形态与注意 | 核实状态 |
| --- | --- | --- | --- | --- | --- |
| **OpenRouter Images** | OpenRouter（多家图片模型） | `POST /api/v1/images`（JSON：`model`、`prompt`、`n`、`size` / `aspect_ratio`、`response_format`） | 同一端点传 `input_references`：`[{ "type": "image_url", "image_url": { "url": "data:image/png;base64,..." } }]`，最多 16 张 | `response_format` 默认 `b64_json`；`url` 是 24 小时内有效的签名链接。`n` 为 1～10，但只支持单张的服务商会拒绝 `n > 1`。新图片模型只上这个端点，旧模型也可走 `/api/v1/chat/completions` 带 `modalities` | 2026-12-13 对照官方 API 参考核实 |
| **OpenRouter 文本模型**（`simple_svg` / 一句话解析） | 绑定 OpenRouter 的 `draw_text` | `POST /api/v1/chat/completions` | — | 返回文本，从中提取 `<svg>` 或严格 JSON 动作计划 | 沿用 `feedback.rs` 现有调用方式 |
| **OpenAI Images 兼容**（`openai_compat`） | OpenAI、国内兼容中转站 | `POST <base_url>/images/generations`（JSON，`size: "1024x1024"`、`response_format: "b64_json"`） | `POST <base_url>/images/edits`（`multipart/form-data`，`image` PNG + `model`/`prompt`/`n`/`response_format`） | 优先读 `data[0].b64_json`；仅返回 `data[0].url` 时经独立无鉴权 SSRF 防护客户端下载（禁代理、禁跳转、检公网 IP 并固定连接地址）；文本通道走 `<base_url>/chat/completions` | 2026-12-15 对照官方 API 文档核实并实现（真密钥待联调） |
| **阿里云百炼 DashScope**（`dashscope`） | Qwen-Image / Qwen-Image-Edit（同步） | `POST <origin>/api/v1/services/aigc/multimodal-generation/generation`（`size: "1024*1024"`、`prompt_extend: false`、`watermark: false`） | 同一端点 `input.messages[0].content` 并排传 `{"image": "data:image/png;base64,..."}` 与 `{"text": ...}`（`watermark: false`） | 从 `output.choices[0].message.content[].image` 取 `data:image/...` 或 24 小时临时 HTTPS URL 并经 SSRF 防护下载；文本通道与模型列表走 `<origin>/compatible-mode/v1/{chat/completions,models}` | 2026-12-15 对照阿里云官方文档核实并实现（真密钥待联调） |

### 1.7 可以直接参考的已有做法

**仓库内现成实现（优先复用，不重写）：**

| 要做的事 | 复用什么 |
| --- | --- |
| 二值化 | `laser_core::image::otsu_threshold`（与现有行为一致，不另用 `imageproc::contrast::otsu_level`） |
| 加粗 / 变细、补断线、去毛刺 | `laser-core` 已依赖 `imageproc 0.25`：`morphology::{dilate, erode, open, close}`（L2 范数即圆形结构元） |
| 去杂点、孤岛统计 | `imageproc::region_labelling::connected_components`（`card_reader.rs` 已在用） |
| 加切割外框 | 不引入多边形偏置库：按外扩距离把前景 `dilate`（或 `distance_transform` 后取阈值），再用 `trace_binary` 取最外层轮廓、`simplify_closed` 简化，天然闭合 |
| 镂空掉块提示 | `trace_binary` 已返回 `is_hole` 与 `parent` / `child`，可直接数出“切下来会掉的内部块”（实现用等价的“不接触边缘的白色 4 连通块”计数，免受描摹像素上限约束，见 `craft_post::count_dropouts`） |
| 线稿 / 中心线排序 | `laser_core::path_opt` 现有空程优化 |
| 位图抖动、中间调 | 预览链路已做（`dither` / `jarvis`、`midtone_gamma`），`craft_post` 不重复做 |
| 落 SVG 到画布 | `useDrawBoardIO.js` 的 `handleImportSvgFile`：拆出 `insertSvgText(svgText, name)`，导入文件与 AI 生成共用 |
| 落位图到画布 | `useDrawBoardIO.js` 参考图导入的 `addFiles` + 图片元素写法 |
| 密钥输入与测试连接 | 统一供应商账本的账号编辑和测连功能 |
| 外部 HTTP 调用 | `feedback.rs`：`redirect::Policy::none()`、HTTPS 校验、错误脱敏 |

**GitHub / 社区做法（学习思路，按需移植，不直接加依赖）：**

- [LingDong-/skeleton-tracing](https://github.com/LingDong-/skeleton-tracing)（MIT，含 Rust 实现，2022 年后未更新）：先 Zhang-Suen 细化，再分治递归把骨架追踪成折线。`imageproc` 没有细化算法，`craft_post::centerline` 参考细化思路自写，再按端点和分叉点追踪。
- [KDRAW](https://pypi.org/project/kdraw/)：把骨架看成“端点—交叉点”图，剪掉短毛刺再排序路径。中心线提取学它的**剪毛刺**，否则中心线会带大量小枝杈、雕出来全是碎线；排序用仓库现有 `path_opt`。
- [inkscape-centerline-trace](https://github.com/fablabnbg/inkscape-centerline-trace)：自动挑阈值再提中心线，印证“阈值可在本地重调”（§2.2）的思路。
- [Rayforge](https://pypi.org/project/rayforge/)：AI 只让 OpenAI 兼容模型直出 SVG 工件，印证 `simple_svg` 是最便宜、最稳的一条路。
- [Sawmill Creek 讨论](https://sawmillcreek.org/threads/seeking-technical-feedback-true-centerline-tracing-algorithm-for-the-double-line-problem.317811/)：成熟软件的中心线描图也不理想，因此中心线保持“可选”，位图直刻始终是兜底。

### 1.6 撤销栈与画布兼容
- MOSS 创作画板基于 Excalidraw 0.18。现有 `DrawPage.jsx` 注释记录“经 `updateScene` 的改动进不了 Excalidraw 自己的撤销历史”，那是**未传 `captureUpdate` 时**的实测结论（0.18 默认按 `EVENTUALLY` 处理）。0.18 已导出 `CaptureUpdateAction`，`updateScene({ elements, captureUpdate: CaptureUpdateAction.IMMEDIATELY })` 会立即进入原生撤销栈，Cmd/Ctrl+Z 理论上可直接找回。
- MOSS 的图层归属（`layersStateRef`）在 Excalidraw 之外，原生撤销恢复不了它。因此方案是：**元素变更优先走原生撤销，图层归属另存外部快照**；DA-05a 先实测确认原生撤销可用，不可用再退回全量外部快照。
- **DA-05a 实测结论（2026-12-13）**：带 `captureUpdate: CaptureUpdateAction.IMMEDIATELY` 的 `updateScene` 确实进入原生撤销栈，浏览器测试里 Cmd / Ctrl+Z 能找回加粗前的线宽。浮条的「撤回本次修改」另存“改动前元素 + 新增元素 id + 改动前图层”，连图层一起还原；原生撤销只还原元素，撤掉新增的外框时图层随 `pruneDeletedLayerElements` 自动清理，再重做时外框不会自动回到切割层（需要重新归层），属已知限制。
- 外部「撤回本次 AI 修改」沿用现有「撤销清空」的作废规则（`DrawPage.jsx` 中清空后又画了东西即作废）：AI 改动之后用户又在画布上做了别的修改，按钮自动失效，避免一键撤回把用户之后画的东西一起抹掉。

---

## 2. MOSS 落地方案（方案 A）

### 2.1 页面职责与界面落点

| 位置 | 新增内容 | 说明 |
| --- | --- | --- |
| **创作画板 `/draw` · 顶栏 `topbar-actions`** | 「AI 生图」按钮（紧邻「导入场景」「导入 SVG/DXF」） | 点击弹出居中模态框：选工艺预设 → 输提示词 → 生成（默认一次 1 张，可点「再来一张」并排比较，省钱也避开部分模型拒绝 `n > 1`）→ 点击落画布并按 §2.2 归入对应图层、按 §2.6 定物理尺寸 |
| **创作画板 `/draw` · 画布底部浮条** | 选中元素上下文条（浮于 `draw-board-action-bar` 正上方） | **未选中时完全隐藏**；单选 1 个元素时亮起（快捷按钮 + 撤回本次修改；一句话输入框阶段 3 才加）；多选时仅提示“请单选 1 个图形再微调” |
| **创作画板 `/draw` ·「账号与模型」** | 分配画板用途 | 桌面主窗口管理账号、测连、刷新模型和绑定槽位。生图与改图使用 `draw_image`，改图优先取 `extras.edit_model_id`。几何标牌和指令解析使用 `draw_text`。 |

### 2.2 六类工艺风格预设（`CraftStylePreset`）

不照搬商业软件堆 70+ 画风，精做 6 个直接对应激光工艺的预设，每项同时绑定「提示词约束 + `laser-core` 后处理 + 画布默认图层」。

画板图层只有三种（`frontend/src/drawLayers.js` 的 `DRAW_LAYER_KINDS`）：`image`（图片雕刻）、`engrave`（矢量雕刻，轮廓 / 填充是**整层**的 `vector_style`，不能按单个元素设）、`cut`（切割）；位图元素不能放进 `engrave` / `cut` 层。预设的落点必须符合这三条：

| 预设 ID | 界面名 | 生成通道 | 提示词核心约束 | `laser-core` 后处理 | 落画布形态与图层 |
| --- | --- | --- | --- | --- | --- |
| `line_art` | 黑白线稿 | 图像 API | 纯白底、等宽粗黑线、线条闭合、无灰调与渐变 | Otsu 二值化 + 闭运算补小断线 + 面积滤噪；阶段 3 起可选中心线骨架 | 阶段 2：二值位图 → `image` 层；阶段 3 骨架矢量 → `engrave` 层 |
| `cut_silhouette` | 剪影切割 | 图像 API | 纯黑实心连通剪影、纯白底、无细碎悬浮块 | 二值化 + 面积清孤岛 + `trace_binary` + 镂空掉块提示（按 `is_hole` 数出内部会掉的块） | 描出的矢量 → `cut` 层 |
| `stamp_seal` | 印章徽章 | 图像 API | 粗闭合外框、高反差、文字与主体粗壮清晰 | 二值化 + 滤噪 + `trace_binary` | 描出的矢量 → `engrave` 层（是否填充由该层 `vector_style` 决定，生成时不改整层设置） |
| `woodcut` | 木刻版画 | 图像 API | 强黑白版画线条、少中间灰过渡 | 白边裁切 + 对比度归一化 | 位图 → `image` 层（推荐 `dither` / `jarvis`） |
| `photo_engrave` | 写实雕绘 | 图像 API | 纯白去背主体、明暗柔和、避免大片死黑 | 白边裁切 + 沿用当前机器/材料 `midtone_gamma` | 位图 → `image` 层（推荐 `jarvis`） |
| `simple_svg` | 几何标牌 | 文本 LLM | 强制只吐 `<svg>`、带物理 `mm` 宽高与匹配 `viewBox`、闭合路径 | 后端只做大小与根标签检查；清洗复用前端 `svgImport.js` 的 `sanitizeSvgText` | 走与「导入 SVG」相同的导入链 → `engrave` 层 |

**保留原图、本地重调不再花钱**：每次生成的原始图片（后处理之前）随元素保存一份（受 §2.6 的体积约束）。弹窗与浮条提供“黑白阈值 / 去杂点强度”滑块，调整时只在本地重跑 `craft_post`，不再调用模型。生成效果不好多半是阈值问题，先调滑块再考虑重新生成。

说明：画板没有“反相”选项（反相只在工作台图片工具里），预设不依赖反相；矢量落图层沿用现有导入 SVG 生成矢量图片元素（`isVectorImageElement`）的方式，不新造元素类型。

### 2.3 选中局部微调的双路分流

前端把当前单选元素的摘要（`element_type`、包围盒宽高 mm、当前图层、是否位图）连同操作提交：

1. **A 路：本地确定性微调（优先命中，零漂移、不花图像 API 费用）**
   - **快捷按钮**（阶段 1 只做前 3 个，后两个阶段 1 内核实现有功能后再定）：
     - `加粗线条` / `变细线条`：位图走形态学膨胀 / 腐蚀；矢量改描边宽度。
     - `去杂点`：位图连通域去小孤岛。
     - `加切割外框（可选挂孔）`：前景按外扩距离膨胀后用 `trace_binary` 取最外层轮廓（§1.7），得到闭合路径放入 `cut` 层。
     - `移到雕刻层 / 移到切割层`：复用图层面板现有的“放入图层”逻辑与位图限制，不另写一套。
     - `居中幅面`：先确认画板现有对齐能力，已有就不在浮条重复做。
   - **自然语言输入（阶段 3）**：本地规则未命中时检查 `draw_text`。就绪时仅发文字与最小选区摘要，执行校验通过的确定性动作。只有显式返回 `semantic_edit` 或文本槽未配置时，才允许位图进入 B 路。停用、失效、请求报错或输出非法都直接中止。
   - **执行位置**：矢量属性改动直接在前端 `updateScene` 完成；位图加粗/变细、去杂点、外轮廓切割框调后端 `POST /api/draw/local-op` 由 `laser-core` 纯算法完成。
2. **B 路：云端语义重绘（仅当选中对象为位图且指令涉及画面内容增删改）**
   - 用户确认目标后，前端向 `POST /api/draw/ai-edit` 提交图片、指令、尺寸、可选预设和必填的 `expected_target: { provider_id, protocol, binding_scope, registry_revision }`。未绑定返回 `409 draw_ai_not_configured`，目标漂移返回 `409 draw_ai_target_changed`，均不上传至供应商。漂移后刷新状态并重新确认。
   - 后端拼装对应工艺约束 + 用户指令，按配置的协议调用图像编辑端点，返回图经过 `craft_post` 清理后，前端严格按原包围盒 `(x, y, w, h)` 原位替换，按 §1.6 写入撤销。

### 2.4 Crate 分层与模块落点

遵守仓库依赖方向（见 [`docs/developer/architecture.md`](../developer/architecture.md) §2）：`laser-core` 零网络，跨 crate 数据只走 `laser-contracts` 强类型（`laser-contracts/tests/type_boundary.rs` 禁止 `laser-core` 使用 `serde_json::Value` 动态访问）；激光域与语音域互不依赖；`laser-api` 保持同步实现（现有依赖为阻塞式 `reqwest`）。

| crate / 目录 | 模块（规划） | 职责 |
| --- | --- | --- |
| `crates/laser-contracts` | `src/draw_ai.rs`（在 `lib.rs` 导出） | `CraftStylePreset`、`LocalEditAction`、`DrawAiSettingsStatus`、`DrawAiExpectedTarget`、`DrawAiGenerateRequest/Result`、`DrawAiEditRequest/Result`、`DrawLocalOpRequest/Result` |
| `crates/laser-core` | `src/craft_post.rs` | 纯算法：白边自动裁切、Otsu 二值化、连通域小孤岛清理、镂空掉块统计、形态学膨胀 / 腐蚀 / 闭运算、外扩切割框、按目标尺寸重采样、（阶段 3）中心线骨架提取。尽量组合 §1.7 列出的现有函数与 `imageproc` |
| `crates/laser-api` | `src/draw_ai.rs`、`src/ai_tasks.rs`、`src/draw_ai_cloud.rs` 与 `src/draw_ai_cloud/{async_upstream,text}.rs`；路由分发接在 `src/routes/workflow.rs` 与 `src/server.rs` | 支持 `openrouter`、`openai_compat`、`local_gateway`、`gemini_native` 与 `dashscope`（同步多模态 + 明确版本异步轮询）；支持 Images、Chat 多模态与 Gemini 原生生图/改图/文本；慢 AI 立即归还 HTTP `ConnPermit` 并由 Tokio `tokio::select!` 支持 `/api/draw/ai-cancel` 与 TCP 断连即时中断；无鉴权 SSRF 防护异步图片下载器 |
| `crates/laser-api` 其他登记点 | `src/routes.rs`、`src/access.rs`、`src/process_trace.rs` | 见 §2.5「新路由登记清单」 |
| `crates/laser-runtime` | `provider_registry` 与 `app_secrets` | 账本管理槽位和凭据，解绑后不再使用旧密钥 |
| `frontend/src` | `components/draw/AiGenerateModal.jsx`、`components/draw/AiProviderRegistryPanel.jsx`、`components/draw/DrawSelectionAiBar.jsx` | 接入 `DrawPage.jsx` 顶栏、账本与底部选中浮条、撤销（§1.6）；落画布复用 `useDrawBoardIO.js`（拆出 `insertSvgText`） |

### 2.5 安全、隐私、鉴权与失败回退约束
- **只改画布，不出光**：三个新路由均属于素材编辑，不接触 `laser-device`、不创建发送任务；生成图落画布后走现有 `/api/draw/preview` → 材料安全校验 → 确认发送链。
- **外发与隐私**。未绑定时不外发。生图发送提示词，语义重绘还会发送选中位图，首次外发前确认供应商、协议、源站和租户路径，明示计费风险。设备上其他用途只有显式绑定同一账号才共用其凭据。
- **SVG 安全清洗**：`simple_svg` 的结果走前端现有 `sanitizeSvgText`（已剥离脚本、事件属性、外链等，与用户导入 SVG 同一套）；后端只检查大小上限与根元素为 `<svg>`，不另写第二套清洗器。
- **网络边界**：云端要求 HTTPS，`local_gateway` 支持回环 HTTP，禁止自动跟随 HTTP 重定向，报错信息不回显密钥、完整 URL 或上游原始错误正文。
- **返回图片是 URL 时的下载策略（2026-12-15 r116 更新）**：OpenRouter 固定收 `b64_json`、不下载 URL；OpenAI 兼容中转（域名无法预置）与 DashScope 需下载上游临时图片链接时，改用**独立无鉴权 SSRF 防护下载器**（替代早期草案里的固定域名白名单）：仅允许公网 HTTPS 或经同源静态路径前缀白名单验证的回环下载、不带 `Authorization` 头、`.no_proxy()`、不跟随跳转、有界超时 DNS 解析后检查全部 IP 排除全部 IANA 特殊/私网/回环/链路本地/映射地址并用 `resolve_to_addrs` 固定连接地址防 DNS 重绑定；与上游请求共用 90 秒总预算、下载体积上限 20 MiB、先读头部再解码（长边 ≤ 4096，PNG / JPEG / WebP），超限或报错直接拒绝且不回显签名链接。
- **长请求与急停优先**。生图和改图共享一个许可，满额返回 `409 draw_ai_busy`。取消时中断后台等待，提示上游已受理的任务可能仍计费。慢请求不得占用急停连接。
- **失败不破坏画布**：任何模型超时、额度不足或格式异常时保持原画布元素不变，给出简明中文提示，不写撤销快照。

真模型联调要用真实密钥、会产生费用，**每次先征得用户同意**；没联调前结果状态写 `unverified`。

**新路由登记清单**（每个新路由都要逐项落实）：

| 登记点 | 要做什么 |
| --- | --- |
| `src/routes/workflow.rs` | 在 `("POST", "/api/draw/preview")` 等分支旁加分发 |
| `src/routes.rs` 的 `pre_parsed_limit` | `local-op` / `ai-edit` 要带 PNG，按 `/api/draw/preview` 的 20 MiB 档登记；`ai-generate` 按小 JSON 档 |
| `src/access.rs` | 账本管理限桌面主窗口；`ai-generate` / `ai-edit` / `local-op` 只产生画布素材、不改设置，局域网与配对手机都可调用（§2.7 ②），不加进写入名单 |
| `src/process_trace.rs` | 加中文路由标签；三个新路由进 `SUMMARY_ONLY_ROUTES`，不把提示词全文与 base64 图片写进过程记录；密钥字段走现有脱敏 |
| [`docs/developer/api-contracts.md`](../developer/api-contracts.md) | 按 `standards.md` 先写契约：请求 / 响应字段、错误码（如 `draw_ai_busy`、`draw_ai_upstream_failed`） |

### 2.6 落画布的物理尺寸（2026-12-13 用户确认，r113）

生图返回的是像素图，落到画布必须给出毫米尺寸，否则雕刻尺寸与分辨率不可控：

- 默认长边 50 mm，且不超过当前幅面（按“手填 → 固件 → 默认 100 mm”取到的行程）的 80%；放在画布可视区中心。
- 位图按“像素 ÷ 毫米”得到分辨率；低于当前 `image` 层行距对应的分辨率时，在弹窗与落画布后提示“图片分辨率不够，放大后会发糊，建议缩小或重新生成”。
- `simple_svg` 以 SVG 自带的 `mm` 宽高为准，同样受幅面上限约束。
- **按落画布尺寸重采样**：画板本机保存的图片数据总量上限是 `MAX_FILES_CHARS = 3_000_000`（`frontend/src/drawScenePersist.js`），超了只存元素、刷新后图片丢失。模型返回的 1～2K 大图在后处理时按“落画布长边 mm × 当前行距对应的每毫米像素数”重采样（再留约 2 倍余量，长边封顶 2048 px）；二值预设存成黑白 PNG。保存的原图（§2.2）同样按此上限压缩，放不下时只保留处理后的图并提示“原图太大未保存，重调阈值需重新生成”。

### 2.7 最初确认的决定（2026-12-13，融合技术书 r113）

用户对配置权限、调用范围和落画布尺寸的决定如下。

1. 只有桌面主窗口可修改供应商和模型配置，网页与手机只读。
2. **局域网与手机可以调用**生图、改图与本地微调（包括局域网只读模式，因为不改设置）；单并发与超时限制照常。
3. **落画布默认尺寸按 §2.6**：长边 50 mm、不超过幅面 80%、分辨率不够时提示。
4. **一句话微调**可解析为 1～3 步确定性动作。解析报错直接中止，不能静默升级重绘。位图走语义重绘时在界面明示。
