# 创作画板 AI 生图与局部微调设计

本文沉淀创作画板（`/draw`）引入 AI 生图与选中局部微调的业界调研结论及 MOSS 落地方案。用户已于 2026-12-13 拍板交互布局采用**方案 A（顶栏生图弹窗 + 选中图形底部浮条）**（融合技术书 r113），对应可试玩前端原型见 [`docs/integration/revisions/draw-ai-prototype.html`](revisions/draw-ai-prototype.html)（早期静态交互原型，已归档）。

> 备注：本设计仅作用于画布素材生成与编辑，不触碰发送链路；任何出光与运动仍须经现有预览、材料安全检查与 `confirm_send` 门禁。
>
> **2026-12-16～12-18 统一供应商账本扩展（以 `api-contracts.md` §3.2c / `safety.md` §4.11～§4.14 与 [`model-provider-registry-plan.md`](model-provider-registry-plan.md) 为准）**：除下文保留的旧独立配置（3 协议 + `draw_ai_api_key` 回退）外，画板现已接入统一供应商账本（5 协议：`openrouter` / `openai_compat` / `local_gateway` / `gemini_native` / `dashscope`，密钥共享自 `ai.provider.<id>.api_key`，`draw_image` / `draw_text` 独立绑槽且仅 `draw_text` 支持单层备用槽）；慢 AI 通道改为有界并发（生图/改图 `image=1`、文本解析 `text=2`、测连/列模型 `probe=2`）并支持 `POST /api/draw/ai-cancel` 主动中断（后端释放 `ConnPermit` 后在独立 Tokio 运行时执行）。

进度以本文第 3 节为准，[融合实施 TODO](revisions/moss-fusion-implementation-todo.md) §3e 只放入口与阶段状态。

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
| **OpenRouter 文本模型**（`simple_svg` / 一句话解析） | 同一个 OpenRouter 密钥 | `POST /api/v1/chat/completions` | — | 返回文本，从中提取 `<svg>` 或严格 JSON 动作计划 | 沿用 `feedback.rs` 现有调用方式 |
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
| 镂空掉块提示 | `trace_binary` 已返回 `is_hole` 与 `parent` / `child`，可直接数出“切下来会掉的内部块”（实现用等价的“不接触边缘的白色 4 连通块”计数，免受描摹像素上限约束，见 DA-03b） |
| 线稿 / 中心线排序 | `laser_core::path_opt` 现有空程优化 |
| 位图抖动、中间调 | 预览链路已做（`dither` / `jarvis`、`midtone_gamma`），`craft_post` 不重复做 |
| 落 SVG 到画布 | `useDrawBoardIO.js` 的 `handleImportSvgFile`：拆出 `insertSvgText(svgText, name)`，导入文件与 AI 生成共用 |
| 落位图到画布 | `useDrawBoardIO.js` 参考图导入的 `addFiles` + 图片元素写法 |
| 密钥输入与测试连接 | `JevSettingsSection.jsx`：只显示“已填写”、保存后可「测试连接」（同 `/api/jev/test` 的做法） |
| 外部 HTTP 调用 | `feedback.rs`：`redirect::Policy::none()`、HTTPS 校验、错误脱敏 |

**GitHub / 社区做法（学习思路，按需移植，不直接加依赖）：**

- [LingDong-/skeleton-tracing](https://github.com/LingDong-/skeleton-tracing)（MIT，含 Rust 实现，2022 年后未更新）：先 Zhang-Suen 细化，再分治递归把骨架追踪成折线。`imageproc` 没有细化算法，DA-13 按它移植细化与追踪两步。
- [KDRAW](https://pypi.org/project/kdraw/)：把骨架看成“端点—交叉点”图，剪掉短毛刺再排序路径。DA-13 学它的**剪毛刺**，否则中心线会带大量小枝杈、雕出来全是碎线；排序用仓库现有 `path_opt`。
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
| **创作画板 `/draw` · 「AI 生图」弹窗内「模型设置」** | 开关与模型配置（2026-12-13 用户确认放在创作画板，r113；2026-12-15 r116 扩展协议选择） | 支持选择接口协议（OpenRouter / OpenAI 兼容中转 / 阿里云百炼 DashScope）：切换协议时自动切换默认地址并清空旧模型名，填密钥、选生图 / 改图 / SVG 文本模型、点「测试连接」或「读取可用模型」；自定义地址收在“高级”里（非默认协议自动展开）。所有环境都能看到是否已配置，修改权限见 §2.5。不放 AI 中心，用户在画板里就能配完直接用 |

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
   - **自然语言输入（阶段 3）**：先走本地关键词规则，未命中时可选由轻量文本 LLM 输出受限 JSON 枚举 `LocalEditAction`（如 `ScaleToMm`、`SetStrokeWidth`、`MorphDilatePx`、`AddOffsetCutFrame`、`DenoiseIslands`、`MoveToLayer`），仍未命中且选中的是位图时才进入 B 路。
   - **执行位置**：矢量属性改动直接在前端 `updateScene` 完成；位图加粗/变细、去杂点、外轮廓切割框调后端 `POST /api/draw/local-op` 由 `laser-core` 纯算法完成。
2. **B 路：云端语义重绘（仅当选中对象为位图且指令涉及画面内容增删改）**
   - 前端将选中图片的 PNG 字节、原包围盒与当前预设发给 `POST /api/draw/ai-edit`。
   - 后端拼装对应工艺约束 + 用户指令，按配置的协议调用图像编辑端点，返回图经过 `craft_post` 清理后，前端严格按原包围盒 `(x, y, w, h)` 原位替换，按 §1.6 写入撤销。

### 2.4 Crate 分层与模块落点

遵守仓库依赖方向（见 [`docs/developer/architecture.md`](../developer/architecture.md) §2）：`laser-core` 零网络，跨 crate 数据只走 `laser-contracts` 强类型（`laser-contracts/tests/type_boundary.rs` 禁止 `laser-core` 使用 `serde_json::Value` 动态访问）；激光域与语音域互不依赖；`laser-api` 保持同步实现（现有依赖为阻塞式 `reqwest`）。

| crate / 目录 | 模块（规划） | 职责 |
| --- | --- | --- |
| `crates/laser-contracts` | `src/draw_ai.rs`（在 `lib.rs` 导出） | `CraftStylePreset`、`LocalEditAction`、`DrawAiProviderKind`、`DrawAiSettings`（不含密钥）、`DrawAiGenerateRequest/Result`、`DrawAiEditRequest/Result`、`DrawLocalOpRequest/Result` |
| `crates/laser-core` | `src/craft_post.rs` | 纯算法：白边自动裁切、Otsu 二值化、连通域小孤岛清理、镂空掉块统计、形态学膨胀 / 腐蚀 / 闭运算、外扩切割框、按目标尺寸重采样、（阶段 3）中心线骨架提取。尽量组合 §1.7 列出的现有函数与 `imageproc` |
| `crates/laser-api` | `src/draw_ai.rs`、`src/ai_tasks.rs`、`src/draw_ai_cloud.rs` 与 `src/draw_ai_cloud/{async_upstream,text}.rs`；路由分发接在 `src/routes/workflow.rs` 与 `src/server.rs` | 支持 `openrouter`、`openai_compat`、`local_gateway`、`gemini_native` 与 `dashscope`（同步多模态 + 明确版本异步轮询）；支持 Images、Chat 多模态与 Gemini 原生生图/改图/文本；慢 AI 立即归还 HTTP `ConnPermit` 并由 Tokio `tokio::select!` 支持 `/api/draw/ai-cancel` 与 TCP 断连即时中断；无鉴权 SSRF 防护异步图片下载器 |
| `crates/laser-api` 其他登记点 | `src/routes.rs`、`src/access.rs`、`src/process_trace.rs` | 见 §2.5「新路由登记清单」 |
| `crates/laser-runtime` | `settings.json` + `app_secrets`（`db/secrets.rs`） | `settings.json` 新增 `draw_ai`（`enabled` 默认 `false`、`provider` 默认 `openrouter`、`base_url` 默认 `https://openrouter.ai/api/v1`、`image_model`、`edit_model`、`svg_model`）；密钥只存 `app_secrets`，键名 `draw_ai_api_key`（与现有 `jev_api_key` 同一命名风格），不进 `settings.json` |
| `frontend/src` | `components/draw/AiGenerateModal.jsx`、`components/draw/DrawAiSettingsPanel.jsx`、`components/draw/DrawSelectionAiBar.jsx` | 接入 `DrawPage.jsx` 顶栏、弹窗内模型设置与底部选中浮条、撤销（§1.6）；落画布复用 `useDrawBoardIO.js`（拆出 `insertSvgText`） |

### 2.5 安全、隐私、鉴权与失败回退约束
- **只改画布，不出光**：三个新路由均属于素材编辑，不接触 `laser-device`、不创建发送任务；生成图落画布后走现有 `/api/draw/preview` → 材料安全校验 → 确认发送链。
- **默认关闭与隐私**：AI 生图会把提示词、B 路还会把画布图片发给第三方服务，按 AGENTS.md「外部控制与隐私能力」处理——`draw_ai.enabled` 默认关闭；配置入口在创作画板（§2.7 ①），开启开关、修改接口地址与密钥按 AGENTS.md 只允许在经来源校验的桌面主窗口进行，网页 / 手机的画板只显示是否已配置；B 路第一次上传前弹确认，写明“会把选中图片发给 <服务名>”。
- **SVG 安全清洗**：`simple_svg` 的结果走前端现有 `sanitizeSvgText`（已剥离脚本、事件属性、外链等，与用户导入 SVG 同一套）；后端只检查大小上限与根元素为 `<svg>`，不另写第二套清洗器。
- **网络边界**：沿用 `feedback.rs` 规则——仅允许 `https://`（本地测试允许 `http://127.0.0.1` / `localhost`），禁止自动跟随 HTTP 重定向，报错信息不回显密钥、完整 URL 或上游原始错误正文。
- **返回图片是 URL 时的下载策略（2026-12-15 r116 更新）**：OpenRouter 固定收 `b64_json`、不下载 URL；OpenAI 兼容中转（域名无法预置）与 DashScope 需下载上游临时图片链接时，改用**独立无鉴权 SSRF 防护下载器**（替代早期草案里的固定域名白名单）：仅允许 `https://`（本机回环测试桩除外）、不带 `Authorization` 头、`.no_proxy()`、不跟随跳转、有界超时 DNS 解析后检查全部 IP 排除全部 IANA 特殊/私网/回环/链路本地/映射地址并用 `resolve_to_addrs` 固定连接地址防 DNS 重绑定；与上游请求共用 90 秒总预算、下载体积上限 20 MiB、先读头部再解码（长边 ≤ 4096，PNG / JPEG / WebP），超限或报错直接拒绝且不回显签名链接。
- **长请求与急停优先**：生图 / 改图常需 10～60 秒。设上游超时（建议 90 秒）；同一时刻只允许一个 AI 请求，第二个返回 409 `draw_ai_busy`；前端提供“取消”（只丢弃结果，上游可能已计费，文案写明）。实现前先确认 `laser-api` 的请求处理线程模型，**长请求不得占住急停、停止等路由的处理**；如有占用风险，AI 请求改到独立工作线程排队。
- **失败不破坏画布**：任何模型超时、额度不足或格式异常时保持原画布元素不变，给出简明中文提示，不写撤销快照。

**新路由登记清单**（每个新路由都要逐项落实，DA-04 / DA-08 / DA-11 各自检查）：

| 登记点 | 要做什么 |
| --- | --- |
| `src/routes/workflow.rs` | 在 `("POST", "/api/draw/preview")` 等分支旁加分发 |
| `src/routes.rs` 的 `pre_parsed_limit` | `local-op` / `ai-edit` 要带 PNG，按 `/api/draw/preview` 的 20 MiB 档登记；`ai-generate` 按小 JSON 档 |
| `src/access.rs` | 配置接口按写入处理（局域网只读模式下拒绝）；`ai-generate` / `ai-edit` / `local-op` 只产生画布素材、不改设置，局域网与配对手机都可调用（§2.7 ②），不加进写入名单 |
| `src/process_trace.rs` | 加中文路由标签；三个新路由进 `SUMMARY_ONLY_ROUTES`，不把提示词全文与 base64 图片写进过程记录；密钥字段走现有脱敏 |
| [`docs/developer/api-contracts.md`](../developer/api-contracts.md) | 按 `standards.md` 先写契约：请求 / 响应字段、错误码（如 `draw_ai_disabled`、`draw_ai_busy`、`draw_ai_upstream_failed`） |

### 2.6 落画布的物理尺寸（2026-12-13 用户确认，r113）

生图返回的是像素图，落到画布必须给出毫米尺寸，否则雕刻尺寸与分辨率不可控：

- 默认长边 50 mm，且不超过当前幅面（按“手填 → 固件 → 默认 100 mm”取到的行程）的 80%；放在画布可视区中心。
- 位图按“像素 ÷ 毫米”得到分辨率；低于当前 `image` 层行距对应的分辨率时，在弹窗与落画布后提示“图片分辨率不够，放大后会发糊，建议缩小或重新生成”。
- `simple_svg` 以 SVG 自带的 `mm` 宽高为准，同样受幅面上限约束。
- **按落画布尺寸重采样**：画板本机保存的图片数据总量上限是 `MAX_FILES_CHARS = 3_000_000`（`frontend/src/drawScenePersist.js`），超了只存元素、刷新后图片丢失。模型返回的 1～2K 大图在后处理时按“落画布长边 mm × 当前行距对应的每毫米像素数”重采样（再留约 2 倍余量，长边封顶 2048 px）；二值预设存成黑白 PNG。保存的原图（§2.2）同样按此上限压缩，放不下时只保留处理后的图并提示“原图太大未保存，重调阈值需重新生成”。

### 2.7 已确认的决定（2026-12-13，融合技术书 r113）

用户对四项待定决定的答复（原话：“1.放到创作画板中最好 2.能  3.可以  4。不需要”），以及随后对协议顺序的决定：

1. **配置入口放创作画板**：开关与模型设置放在「AI 生图」弹窗里，不放 AI 中心。修改权限仍按 AGENTS.md 外部能力规则只在桌面主窗口开放，网页 / 手机只显示是否已配置。
2. **局域网与手机可以调用**生图、改图与本地微调（包括局域网只读模式，因为不改设置）；单并发与超时限制照常。
3. **落画布默认尺寸按 §2.6**：长边 50 mm、不超过幅面 80%、分辨率不够时提示。
4. **不沿用已有的 OpenRouter 密钥**：AI 生图用自己的 `draw_ai_api_key`，不读语音设置或 AI 反馈的密钥（不照搬 `feedback.rs` 的 `can_reuse_openrouter_llm_key`）。
5. **第一版只接 OpenRouter**（2026-12-13，原话：“稳定，先接OpenRouter，写进文档吧”）：生图、改图与 `simple_svg` 共用一个 OpenRouter 密钥。
6. **补齐国内双协议与一句话轻量模型解析**（2026-12-15，融合技术书 r116）：用户确认同时接入 `openai_compat`（OpenAI Images 兼容中转）与 `dashscope`（阿里云百炼 DashScope 同步多模态），并复用 `svg_model` 为一句话微调做 1～3 步确定性动作解析；未命中确定性操作且选中位图时按原逻辑走云端重绘并在界面明示已走云端语义重绘，解析接口报错直接中止提示而不静默升级重绘。

---

## 3. 实施 TODO 清单（按阶段小步定锚）

标记：`[ ]` 未开始　`[~]` 进行中　`[x]` 完成　`[!]` 阻塞　`[-]` 不做。每一步都能单独验证；涉及新路由的步骤都要过 §2.5「新路由登记清单」。

### 阶段 0：前置对齐与强类型契约
- [x] **DA-01 补充技术书修订记录**（2026-12-13）
  - 做：在 [融合技术书修订记录](revisions/fusion-technical-spec.md) 顶部追加 r113（方案 A 交互决策与本文链接）；在 [融合实施 TODO](revisions/moss-fusion-implementation-todo.md) 加 §3e 入口。
  - 检查：不覆盖其他会话条目，`node scripts/check-repo-hygiene.mjs` 通过。
- [x] **DA-02 在 `laser-contracts` 定义强类型契约**（2026-12-13）
  - 做：新增 `crates/laser-contracts/src/draw_ai.rs`：`CraftStylePreset`（含 `default_layer` / `channel` / `is_binary`）、`DrawLayerTarget`、`DrawAiProviderKind`（仅 `openrouter`）、`DrawAiSettings`（默认关闭、未知字段拒绝、地址与模型名校验）、`DrawAiSettingsStatus`、`LocalEditAction`（只含需后端算的位图动作，含本地重调 `reprocess`；缩放、描边宽度、换图层留在前端）、`DrawLocalOpRequest/Result`、`DrawAiGenerateRequest`、`DrawAiEditRequest`、`DrawAiGenerateResult` + `DrawAiOutput`（`bitmap` / `svg`）、`CraftPostStats`、`DrawAiErrorCode`（字符串与 HTTP 状态固定）、上限常量与 `draw_ai_target_long_side_mm`；`api-contracts.md` §3.2b 写草案。
  - 检查：`cargo test -p laser-contracts`（含 `type_boundary`）通过，draw_ai 单测 13 个；clippy 零警告。
  - 备注：默认模型名未写死，DA-07 / DA-09a 用 OpenRouter 的图片模型列表接口给出可选项后再定默认值。
- [x] **DA-02b 核实协议（只读调研）**（2026-12-13）
  - 做：OpenRouter Images API 已对照官方 API 参考核实并写入 §1.5；OpenAI 兼容与 DashScope 不在第一版，接入时再核实。
- [x] **DA-00 原型文件去留**（2026-12-13 用户同意随文档提交，`2d18e17`）
  - 做：原型随本文一起提交（本文多处引用它）；DA-14 决定保留为设计参照。
  - 检查：`node scripts/check-repo-hygiene.mjs` 通过（原型里不含真实地址、密钥或本机路径）。

### 阶段 1：画板底部选中浮条 + 本地确定性微调（零外部模型依赖）
- [x] **DA-03a `craft_post.rs` 基础清理**（2026-12-13）
  - 做：新增 `crates/laser-core/src/craft_post.rs`：
    - `decode_limited`：只认 PNG / JPEG / WebP，先读头部、长边超 4096 直接拒绝，透明处按白色合成（复用 `image_job::flatten_on_white`）。
    - `clean(gray, CleanOptions)`：裁白边 → 重采样 → （二值预设）二值化 → 去黑色小孤岛并填白色小针孔，返回处理后图、实际阈值与去杂点面积、是否裁边、分辨率是否不够、`CraftPostStats`。非二值预设（木刻、写实）只裁边和重采样，保留灰阶。
    - 复用 `image::{otsu_threshold, threshold, resize_area, crop}` 与 `imageproc::region_labelling::connected_components`；黑色按 8 连通、白色按 4 连通，接触图片边缘的白色是背景，不当针孔填。
  - 取舍：
    - 裁白边只忽略不超过 4 像素的孤立小点，防止单个噪点撑大边界，又不会把“字母 i 的点”这类真实小细节裁掉；大图先缩到 1024 再找边界，四周留长边 2%（至少 2 像素）白边。
    - 重采样只缩不放：长边取“落画布长边 × 每毫米像素数 × 2”，封顶 2048；原图不够时标 `low_resolution`，由界面提示。
    - 默认去杂点面积按 0.2 mm² 换算成像素（至少 2 像素）；`reprocess` 可传入阈值与面积覆盖默认值。
  - 检查：`craft_post` 单测 18 个（空白 / 米白底 / 全黑 / 角落噪点 / 远处小细节 / 针孔 / 环内大白洞 / 手动阈值 / 缩放与封顶 / 分辨率不足 / 灰阶保留 / 大图缩小检测 / 斜角连通 / 确定性 / 解码格式与超限）；clippy 零警告（含 Windows 目标），`type_boundary` 通过。
- [x] **DA-03b `craft_post.rs` 形态学与切割框**（2026-12-13 完成）
  - 做：在 `craft_post.rs` 新增：
    - `morph(gray, MorphOp, radius_px)`：加粗 / 变细 / 补断线，半径 1～20 像素，欧氏距离（转角是圆的）。输入先按中灰分界当二值图读；`imageproc` 以白为前景，所以黑色加粗 = 白色 `erode`、变细 = `dilate`、补断线 = `open`。变细后整条消失的原有线条计入 `removed_island_count`，全部消失返回 `NothingLeft`。
    - `count_dropouts`：沿剪影切割时会掉出来的内部块数 = 不接触边缘的白色 4 连通块，与 `trace_binary` 的 `is_hole` 一一对应（单测交叉核对），但不受描摹 400 万像素上限约束（2048×2048 输出会超）。`clean` 的二值结果同时带上该数。
    - `cut_frame(gray, CutFrameOptions)`：内容（≤ 245 灰度）用 `resize_darkest` 保守缩到工作栅格（含余量长边 ≤ 1024），`euclidean_squared_distance_transform` 外扩 `offset_mm`，`trace_binary` 只取顶层外轮廓（内部镂空不切），超过 800 节点均匀抽稀；路径单位 mm、以元素左上角为原点，宽高分别换算，兼容非等比拉伸。内容离得比两倍外扩还远时分成多块，返回 `piece_count`。
    - 挂孔：放在内容最高一行里离水平中心最近的像素正上方（DA-04 起改为优先挂在面积最大的一块上，见 DA-04）；孔边离内容 ≥ max(外扩, 1 mm)，挂耳圆壁厚 ≥ max(外扩, 1.5 mm)，且必与外扩区域相连，不会多出一块；挂孔圆作为最后一条闭合路径。
  - 取舍：加粗时内容离边缘不足半径就四周等量补白边（`pad_px`），不截断；DA-04 返回新宽高，前端按新旧像素比例放大元素并保持中心不动。外框不用多边形偏置库，栅格误差约一个工作像素。
  - 检查：`craft_post` 单测共 30 个，新增 12 个（字母 O / 8 / C 掉块数与 `is_hole` 一致、加粗半径与补边、变细丢细线与全消失、补断线不变粗、参数与空白拦截、灰度输入二值化、圆环外框闭合包住全部内容且半径误差 < 0.3 mm、挂孔位置与壁厚、远近两块分块、非等比拉伸、大外扩工作栅格与节点预算）；clippy 零警告（含 Windows 目标），`type_boundary` 通过。
- [x] **DA-04 后端本地微调路由 `POST /api/draw/local-op`**（2026-12-13 完成）
  - 做：新增 `crates/laser-api/src/draw_ai.rs`（`handle_local_op` / `run_local_op`），六个动作全部接通：`denoise`（新增 `craft_post::denoise`，尺寸不变、不裁边）、`thicken` / `thin` / `close_gaps`、`add_cut_frame`、`reprocess`（重跑 `clean`）。图片只收 `data:image/...;base64,`，先按编码长度和解码字节挡 20 MiB，再走 `decode_limited`；结果编码成黑白 PNG 数据 URL。契约 `DrawLocalOpRequest` 加 `raster_px_per_mm?`（默认 10，供 `reprocess` 重采样）与 `validate()`。
  - §2.5 登记清单：`routes/workflow.rs` 分发；`routes.rs` `pre_parsed_limit` 按 20 MiB 档；`access.rs` 不进写入名单（局域网与配对手机可调，单测覆盖）；`process_trace.rs` 加中文标签并进 `SUMMARY_ONLY_ROUTES`，请求与响应只记字节数、不另存图片；`api-contracts.md` 路由总表、请求体上限与 §3.2b 改为正式契约。
  - 取舍：
    - 失败沿用全站 `{success:false, result, detail:{error_code}}`，不另起 `{code, message}` 格式；状态码由 `DrawAiErrorCode::http_status` 决定。
    - 输入不是纯黑白时（例如用户对写实图点了加粗），先按中灰分界转黑白并在 `warnings` 提示，不拒绝。
    - 切割框动作的 `stats` 全为 0，分块数放 `warnings`，不为此扩契约字段。
    - 挂孔改为优先挂在面积最大的一块上：写路由测试时发现，角落一个离主体较远的杂点会单独成块，而它恰好是全图最高点，孔就挂到了杂点上。若大块上方的孔位离别的内容太近，退回全图最高点（那里上方一定没有内容），孔边离内容的保证不变。
    - 本动作在 HTTP 处理线程同步执行；2048 像素以内的形态学 / 距离变换是亚秒级，不占急停通道（`server.rs` 每个连接一个线程，回环连接另有预留名额，急停在自己的连接上处理）。
  - 检查：路由单测 5 个（三种位图动作与统计、灰度输入提示与重调低分辨率提示、切割框闭合 mm 路径与局域网放行与分块提示、8 类非法输入的状态码与错误码、过程记录只有字节数不含图片正文）；`craft_post` 单测 32 个（新增去杂点、挂孔挂大块与被挡回退）；契约单测新增请求校验。
- [x] **DA-05a 撤销方案实测（小验证，先于浮条）**（2026-12-13 完成，结论见 §1.6）
  - 做：在 `DrawPage.jsx` 试 `updateScene` 带 `captureUpdate: CaptureUpdateAction.IMMEDIATELY`，确认 Cmd/Ctrl+Z 能找回元素；图层归属另存快照；按 §1.6 实现“之后又改了画布就作废”。原生撤销不可用时退回全量外部快照，并更新本文 §1.6。
  - 检查：浏览器测试覆盖“AI 改动 → 撤回 → 元素与图层逐项一致”“AI 改动 → 再画一笔 → 撤回按钮失效”。
- [x] **DA-05b 底部选中浮条 `DrawSelectionAiBar.jsx`（3 个按钮）**（2026-12-13 完成）
  - 实现：纯逻辑 `frontend/src/drawAiEdit.js`（选中判断、mm 换算、外框落画布、补边几何、撤回快照与作废），动作 `components/draw/useDrawSelectionAiEdit.js`，界面 `components/draw/DrawSelectionAiBar.jsx`。矢量加外框时先用 `exportToBlob` 按画布外观导出白底 PNG（包围盒由 `getCommonBounds` 给出，已含旋转），位图直接送原图、外框按元素旋转换回画布坐标；外框默认外扩 2 mm，进切割层，原来没分层时画布上所有未归层图形一并进各自默认的雕刻层（审查后修订：最初只放原图形，别的图形会变成“未归层、不雕刻”）。
  - 检查：前端单测 8 个、浏览器测试 `tests/draw-ai-bar.browser.mjs`（未选 / 多选 / 单选、矢量加粗与原生撤销、浮条撤回与作废、位图加粗请求与补边几何、外框落画布与分层及撤回）；原有画板浏览器测试全部通过。
  - 做：复用 `selectedElementIds` 实现单选亮起、多选提示、未选隐藏；按钮只做 `加粗线条`、`去杂点`、`加切割外框` + 「撤回本次修改」；矢量前端直改，位图走 `/api/draw/local-op`。
  - 检查：前端单测与浏览器测试覆盖单选 / 多选 / 未选切换、三个按钮各一次、撤回，且现有预览与发送不受影响（改后预览自动标过期）。
- [-] **DA-05c 浮条补充按钮（可选，暂不做）**：按“界面先简单”的原则先不加；移图层已有图层面板，后端已支持 `thin`，以后有需要再加按钮。
  - 做：`变细线条`、`移到雕刻层 / 切割层`（复用图层面板逻辑）；先确认画板已有对齐能力，`居中幅面` 已有就不做。
  - 检查：同 DA-05b；位图点“移到切割层”时给出与图层面板一致的提示。
- [x] **DA-06 阶段 1 收尾与定锚**（2026-12-13 完成：`frontend-behavior.md` 与 `CHANGELOG.md` 已同步，`--finish` 通过）
  - 做：同步 `api-contracts.md`、`frontend-behavior.md` 与 `CHANGELOG.md`，跑 `node scripts/verify.mjs --finish`。

### 阶段 2：顶栏「AI 生图」弹窗 + 6 工艺预设 + 模型配置
§2.7 各项决定已确认，按其实现。

- [x] **DA-07 配置与密钥存储**（2026-12-13 完成）
  - 实现：`crates/laser-api/src/draw_ai_cloud.rs`。配置直接用 `laser_runtime::settings_store` 读写 `settings.json` 的 `draw_ai` 段（不另在 `laser-runtime` 建模块，读不到按默认关闭）；`GET / POST /api/draw/ai-settings` 与 `POST /api/draw/ai-test`（`test` 查 `GET /key`，`models` 读 `GET /images/models`，均已对照 OpenRouter 官方 API 参考核实，不产生费用）。默认模型名不写死，由「读取可用模型」给出下拉（DA-01 备注的待定项）。门禁复用 `require_operator_settings_access`，`ai-settings` / `ai-test` 的 `POST` 加入 `is_reference_data_write`；`safety.md` §4.11 写明边界。
  - 检查完成：持久化重启、`settings.json` 不含密钥、接口不回密钥、局域网 403 `lan_read_only`、MCP 桥 403 `settings_read_only`、6 类非法设置 400、测试连接与模型列表（含局域网 403）。
  - 做：`laser-runtime` 与 `crates/laser-api/src/settings.rs` 接入 `draw_ai`（字段与默认值见 §2.4）；配置接口带「测试连接」（参照 `/api/jev/test`，只回“可用 / 不可用 + 简短原因”）；密钥存 `app_secrets` 的 `draw_ai_api_key`，接口只回传 `has_key`；配置接口只在桌面主窗口可写、局域网只读模式拒绝写入；三个 AI 路由不进写入名单（§2.7 ① ②）；不读取其他功能的密钥（§2.7 ④）。
  - 检查：持久化重启单测、`settings.json` 不含密钥的断言、局域网只读模式改配置 403 但调用生图放行的单测、未开启时三个 AI 路由返回 `draw_ai_disabled`。
- [x] **DA-08a 生图适配层：OpenRouter Images + `simple_svg`**（2026-12-13 完成）
  - 实现：`POST /api/draw/ai-generate` 在 `draw_ai_cloud.rs`；`post_process` 按预设清理后，线稿 / 木刻 / 写实出位图（黑白预设附长边 ≤ 1024 的灰度原图供本地重调），剪影 / 印章用 `trace_binary` 描成 mm 单位的闭合 `evenodd` SVG（剪影落切割层、印章落雕刻层，矢量层不能放位图），`simple_svg` 取回复里的 `<svg>`。单并发用 `ApiService::draw_ai_busy`（离开作用域自动释放）；登记清单：分发、`pre_parsed_limit` 64 KiB、不进局域网写入名单、过程记录 `SUMMARY_ONLY_ROUTES`、契约文档。
  - 检查完成：本机回环 HTTP 桩覆盖成功（校验请求体与 Bearer）、剪影描边与掉块提示、`simple_svg`、401 / 402 / 500 / 302 不跟随 / 只给 URL / 超大图、超时 504、并发 409 且其他路由 0.5 秒内照常响应、未开启 / 未配置、局域网可调用。
  - 做：`laser-api/src/draw_ai.rs` 只接 OpenRouter：`POST /api/v1/images`（`n: 1`、`response_format: "b64_json"`）生图，`/api/v1/chat/completions` 直出 SVG；内置 6 类预设的正 / 负向提示词模板；返回图经 `craft_post` 清理并重采样，同时返回原图供本地重调（§2.2）；超时、单并发（409 `draw_ai_busy`）、错误脱敏；新增 `POST /api/draw/ai-generate` 并完成 §2.5 登记清单。
  - 检查：本地 mock HTTP 桩覆盖成功、超时、4xx / 5xx 脱敏、重定向不跟随、超大图拒绝；急停等路由在 AI 请求进行中仍即时响应。
- [x] **DA-08b 国内双协议（OpenAI Images 兼容中转 + 阿里云百炼 DashScope Qwen-Image 同步）与一句话轻量模型确定性解析**（2026-12-15 完成，结果状态 `unverified`：未用真实密钥联调）
  - 实现：`crates/laser-contracts/src/draw_ai.rs` 扩展 `DrawAiProviderKind::{OpenRouter, OpenAiCompat, DashScope}`、`DrawAiParseInstructionRequest/Result`、`DrawParsedEditAction` 及 `DrawAiEditRequest::{expected_provider, expected_base_url}`；`crates/laser-api/src/draw_ai_cloud/{download,images,text}.rs` 与 `draw_ai_cloud.rs` 实现多协议生图/改图/测连/模型列表、独立无鉴权 SSRF 防护下载器（`no_proxy` + 禁重定向 + 禁私网/特殊段 IP + `resolve_to_addrs` 固定解析地址 + 共用 90 秒预算）、切换协议/源站防旧密钥泄露校验，以及 `POST /api/draw/ai-parse-instruction`（复用 `svg_model`，15 秒超时，最多 3 步确定性动作，r117 收紧为仅显式 `{"route":"semantic_edit"}` 才路由重绘，空输出/坏 JSON/越界一律 502 `draw_ai_invalid_output` 中止，过程记录只记指令字符数与动作类型）；前端 `DrawAiSettingsPanel` 开放三协议下拉与自动默认地址切换，`useDrawSelectionAiEdit` 实现“本地关键词 → 文本模型解析（单次原子撤回执行 `scale_to_mm`/`move_to_layer` 等 1～3 步）→ 位图云端语义重绘（按协议+地址分桶确认并明示已走云端重绘）”。
  - 检查完成：回环桩覆盖 `openai_compat`（`b64_json` + URL 无鉴权下载 + multipart 改图 + SVG）、`dashscope`（源站规范化 + 同步多模态生图/改图 + 兼容文本）、SSRF 特殊 IP / 302 禁跳 / 20 MiB 截断 / 预算超时、切协议防旧密钥泄露与 `expected_provider`/`expected_base_url` 校验、`/api/draw/ai-parse-instruction` 复合动作与过程记录脱敏；前端单测与 `draw-ai-bar.browser.mjs` / `draw-ai-generate.browser.mjs` 浏览器实测全绿。
- [x] **DA-09a 创作画板内的模型设置**（2026-12-13 完成：`DrawAiSettingsPanel.jsx`，SSR 单测覆盖未配置 / 已配置 / 只读）
  - 做：新增 `DrawAiSettingsPanel.jsx`，作为「AI 生图」弹窗里的「模型设置」页：开关、密钥（只显示是否已填，参照 `JevSettingsSection.jsx`）、生图与 SVG 模型名（给默认值）、「测试连接」；接口地址收在“高级”；非桌面主窗口只读显示是否已配置。弹窗未配置时直接停在这一页。
  - 检查：前端单测覆盖未配置、已配置、无权限修改三种显示。
- [x] **DA-09b 顶栏「AI 生图」弹窗**（2026-12-13 完成）
  - 实现：`AiGenerateModal.jsx` + 纯逻辑 `drawAiGenerate.js`；落画布在 `DrawPage.jsx::placeAiResult`：位图按建议尺寸（1 mm = 4 单位）放在现有内容右侧，SVG 复用 `useDrawBoardIO.placeImportedVector`（导入 SVG 同一清洗链）；经浮条的 `commitWithUndo` 进原生撤销与「撤回本次修改（AI 生图）」。归层规则（审查后修订）：画布已分层时放进对应图层；没分层时只有切割结果要分层，并先把已有图形放进默认层；图片雕刻与矢量雕刻结果不强行分层（否则之后画的图形都会变成“未归层”）。原图只保存在弹窗里用于阈值滑块重调，不随元素存进画布（避免撑爆 `MAX_FILES_CHARS`）；关掉页面后要重调需重新生成。
  - 检查完成：浏览器测试 `tests/draw-ai-generate.browser.mjs`（未配置进设置页、保存后不回显密钥、生成请求带幅面、滑块只调 `local-op`、空画布线稿进图片层且尺寸正确、剪影 SVG 进切割层、「再来一张」并排、撤回）。刷新后图片仍在由既有画布保存机制保证（位图为黑白 PNG，体积远低于上限）。
  - 做：`DrawPage.jsx` 顶栏紧挨「导入 SVG/DXF」加按钮与 `AiGenerateModal.jsx`（6 预设卡 + 提示词 + 生成 1 张 / 「再来一张」并排比较 + 黑白阈值与去杂点滑块本地重调 + 取消 + 一键落画布）；按 §2.2 归入图层、按 §2.6 定尺寸并提示分辨率；落画布进撤销（§1.6）；未开启或未配置时直接切到弹窗内「模型设置」页（桌面），网页 / 手机提示“请在电脑端的创作画板里配置”。
  - 检查：浏览器测试覆盖未配置时进入模型设置页、mock 生图落画布、6 个预设各自落对图层、尺寸不超幅面、滑块重调不发网络请求、落画布后刷新页面图片仍在（未超 `MAX_FILES_CHARS`）、撤回。
- [x] **DA-10 阶段 2 收尾与定锚**（2026-12-13 软件部分完成，结果状态 `unverified`：未用真实密钥联调）
  - 检查完成：`every_image_preset_output_generates_gcode_through_draw_preview` 把 5 个图片预设的后处理产物送进 `/api/draw/preview`，剪影（切割）、印章（轮廓）走导入矢量链、位图走光栅链都能出 G-code，刀路落在建议尺寸内；`simple_svg` 的 SVG→矢量由前端「导入 SVG」测试覆盖。文档与 `CHANGELOG.md` 已同步。
  - 做：每个预设的 mock 产物都走一遍 `/api/draw/preview` 能出 G-code（剪影、印章描出闭合轮廓，位图走光栅）；同步文档与 `CHANGELOG.md`，跑 `node scripts/verify.mjs --finish`。
  - 真模型联调要用真实密钥、会产生费用，**每次先征得用户同意**；没联调前结果状态写 `unverified`。

### 阶段 3：选中位图语义改图（B 路）+ 一句话输入 + 细线稿中心线
- [x] **DA-11 后端语义改图路由 `POST /api/draw/ai-edit`**（2026-12-13 完成）
  - 实现：`draw_ai_cloud.rs::handle_draw_ai_edit`。选中位图解码后转灰度 PNG（长边 ≤ 2048）作为 `input_references` 发给改图模型（`edit_model`，空则用 `image_model`），`aspect_ratio` 取 OpenRouter 枚举里最接近元素宽高比的一个；提示词要求“只改指令要求的部分、保持主体与构图”，并守住预设工艺约束。只接受落图片雕刻层的预设（不传按 `photo_engrave`），剪影 / 印章 / 几何标牌是矢量、不能走这条路。超大图在外发前拦下（413），失败只回错误、不回半成品，占用随请求结束释放。登记清单：分发、`pre_parsed_limit` 20 MiB、不进局域网写入名单、过程记录只记字节数、契约文档。
  - 检查完成：回环桩校验 `input_references` 是 PNG 数据 URL、模型与比例正确、局域网可调；矢量预设 400；超大图 413 且未外发；上游 500 时 502 且不含结果、随后可再试。
  - 做：在 `draw_ai.rs` 用 OpenRouter Images 的 `input_references`（选中图片转 data URL）做图生图；只接受位图；返回图经 `craft_post` 清理；完成 §2.5 登记清单。
  - 检查：mock 桩覆盖成功、超大图拦截、失败时不返回半成品。
- [x] **DA-12 前端 B 路原地替换 + 一句话输入框**（2026-12-13 完成；2026-12-15 r116 升级三段分流）
  - 实现：浮条单选时提供输入框 `#draw-ai-bar-input`。本地规则（`drawAiEdit.js::parseDrawAiInstruction`）先命中常见短指令（加粗 / 变细 / 去杂点 / 外框 / 单步毫米尺寸 / 单步换层）；未命中且已配 `svg_model` 时先调 `POST /api/draw/ai-parse-instruction` 解析 1～3 步确定性动作并在单次原子 `commit()` 内执行（支持复合句如“缩到 80mm 宽并挪到切割层”，一次撤回还原尺寸与图层；解析接口报错直接提示失败，绝不静默发图重绘）；模型判定 `semantic_edit` 或未配文本模型时，仅对位图进入 `POST /api/draw/ai-edit`（矢量明确提示仅支持确定性操作）。第一次外发图片前按「协议 + 服务地址」分桶弹确认（默认 OpenRouter 沿用 `moss.draw.aiEditConsent.v1`，其余带 `:<provider>:<base_url>` 后缀），并随请求带 `expected_provider` / `expected_base_url` 由后端复核；完成后状态文案明示“已走云端语义重绘”，结果按宽高比放进原包围盒居中原位替换并进撤销。
  - 检查完成：前端单测（规则命中与优先级、变细线宽、原位适配）；浏览器测试（“加粗一点”不调改图、矢量说语义指令被拦、第一次先确认且确认前不外发、原位替换几何、撤回、第二次不再询问）。
  - 做：浮条加一句话输入框：本地关键词规则 → （可选）文本 LLM 受限枚举 `LocalEditAction` → 仍未命中且选中位图才走 B 路；B 路第一次上传前按 §2.5 弹确认；返回后按原包围盒原位替换并进撤销。
  - 检查：浏览器测试验证“加粗一点”类指令走 A 路不调用 `ai-edit`、语义指令走 B 路、替换后位置 / 尺寸不变、撤回后元素与图层逐项一致。
- [x] **DA-13 `craft_post.rs` 细线稿中心线骨架提取（消除双线陷阱）**（2026-12-13 完成）
  - 实现：`craft_post::centerline`：Zhang-Suen 细化（按 skeleton-tracing 的思路自写，未引入依赖）→ 按交叉数（8 邻域 0→1 跳变次数）区分端点 / 线上 / 分叉，楼梯形斜线的拐角不会被误判为分叉 → 剪掉短于 0.6 mm、一端悬空一端接分叉的毛刺（KDRAW 思路，只剪一轮）→ 从端点 / 分叉点沿骨架走成折线、余下闭环单独成条 → Douglas-Peucker 简化（0.05 mm）、丢掉 0.3 mm 以下的碎段，总节点上限 40000。生成请求加 `centerline`（只对 `line_art`），结果是只描边的开放折线 SVG、落矢量雕刻层；弹窗线稿预设多一个“转成单线矢量”勾选。路径排序交给预览链路既有的空程优化，不在这里重复。
  - 检查完成：粗横线 / 粗斜线 / L 形各出 1 条且沿中线、带毛刺仍 1 条、T 形 3 条、圆环 1 条闭环、空白与参数拦截；路由测试把 L 形线稿的中心线经 `/api/draw/preview` 出 G-code 且刀路落在建议尺寸内。
  - 做：为 `line_art` 新增单线骨架提取：移植 skeleton-tracing 的 Zhang-Suen 细化与分治追踪（§1.7，MIT），学 KDRAW 剪掉短毛刺，再做节点简化、用 `path_opt` 排序；结果作为矢量落 `engrave` 层；`line_art` 预设在弹窗里多一个“转成单线矢量”选项。
  - 检查：单测用合成细线图验证输出路径数为 1、带毛刺的线剪完仍为 1 条、节点数在预算内，且经 `/api/draw/preview` 正常出 G-code。
- [x] **DA-14 阶段 3 收尾与交付验证**（2026-12-13 软件部分完成，结果状态 `unverified`：未用真实密钥联调、未实机出光）
  - 收尾审查（2026-12-13，两个独立审查代理分别通读后端与前端，结论逐条复核后修复）：
    - 后端：大图裁白边改用“区域最暗”缩小检测，细线不再被当成白边裁掉；纯黑白输入 Otsu 落到 0 / 255 时改用 191 分界，缩小后 1 像素细线不丢；补断线在内容贴边时补 `半径 + 1` 白边算完再裁回，不再把窄白边填黑；`simple_svg` 遇到弯引号的 `viewBox` 不再按字节切片崩溃，且只取第一段 `<svg>`；挂孔从最高格子的上边缘量起、去掉 1 像素宽限，另补一段竖颈保证低分辨率下挂耳不脱开；`target_long_side_mm` 上限 10000；密钥只收可见 ASCII；中心线遇到墨色过半的实心图直接拒绝；`local-op` 每个服务同时最多 4 个（409 `draw_ai_busy`）。
    - 前端：AI 放 SVG 改为只建元素、经撤销入口一次写回（之前原生撤销会撤掉上一步）；切到分层时把已有图形放进默认层；撤回快照同时比较图层；阈值重调序号与置灰；外框导出倍数随尺寸收缩；一句话本地规则排除否定与复合句；AI 改图先查配置再问外发；请求回来重新取元素；裁剪 / 翻转图片限制；外框线宽高；取消文案；改图模型输入框。
    - 已知限制（未改）：原生撤销撤掉新增元素后再重做，图层归属不会自动恢复；外扩距离按画布 1 mm = 4 单位算，成品若在「宽 / 高」里整体缩放，外扩距离随之等比变化。
  - 早期原型已归档至 `docs/integration/revisions/draw-ai-prototype.html`（不参与构建、不随产品发布）；文档与 `CHANGELOG.md` 已同步，`--finish` 通过。交付级验证（`--full --e2e` 与安装包）按 AGENTS.md 在阶段性发版时另跑。
  - 做：同步文档与 `CHANGELOG.md`，将早期原型归档至 `docs/integration/revisions/draw-ai-prototype.html`，跑 `node scripts/verify.mjs --finish`。
