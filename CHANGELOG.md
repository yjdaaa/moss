# Changelog

代码修复与功能变更记录，格式参考 Keep a Changelog；条目要求见 [`AGENTS.md`](AGENTS.md)“变更记录”。

## [Unreleased]

### 创作画板后端支持多图层单任务：图片雕刻、矢量雕刻、切割合成一份 G-code（2026-12-07）

- **现象**：画板整张画布只能用一种刻法和一组功率速度，做“里面浅雕、外圈切透”的木牌要分两次下发；插入图片后矢量切割直接报错、矢量雕刻把矢量线降级成光栅。
- **根因与修复**：按 r95 第 1 步：`laser-core` 写出器拆成头、程序体、尾，新增 `write_layered_job` 按“图片 → 矢量雕刻 → 切割（先内后外）”合成，整份文件只有一行 `G92` 和一个 `M2`，层内按遍数重复不回原点；`/api/draw/preview` 新增可选 `layers`（显式元素归层，位图只进图片层，每层功率、速度、遍数沿用现有范围），图文按同一排版对齐，结果新增 `artifacts.layers` 逐层摘要；文件只写一次、只算一次 SHA-256，刀路门禁不变。不带 `layers` 的旧请求输出逐字节不变。画板请求体上限提高到 20 MiB 以容纳图片层。气泵与图层界面在后续步骤开放。
- **验证**：新增单一 `G92` / `M2`、层顺序、逐层功率与进给、遍数、光栅偏移对齐、走边框不出冷却与功率、旧请求金样与 SHA-256 不变、物理文件 SHA 与行区间对账及篡改拦截等测试；`laser-core` 145、`laser-api` 302 项通过，`verify.mjs --finish` 通过。未实机雕刻切割。
- **关联**：`laser-core::gcode::{job::write_layered_job, writer, raster, preview::preview_layered_rgba}`、`laser-api::generation::{draw, draw_layers}`、`sketch::partition_explicit_layers`、`feedback::apply_layer_param_overrides`、`routes/workflow.rs`。
