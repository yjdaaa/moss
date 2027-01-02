# SVG 导入安全规范

> 所属总入口：[`safety.md`](../safety.md)（原 [`laser.md`](laser.md) §4 开头的 SVG 条目，2027-01-02 拆出）。

r80 / r81（2026-11-28），2027-01-02 样式清洗改为白名单：

- SVG 仅在浏览器内存中经 `frontend/src/shared/engrave/svgImport.js` 与 `svgStyleSanitizer.js` 解析、展开与白名单清洗，再转为纯几何折线 `customData.moss_vector` 参与生成预览，绝不向硬件发数据；
- `<style>` 元素、行内 `style` 属性与展示属性（`fill`/`stroke`/`transform` 等）一律走严格白名单（优先浏览器原生 `CSSStyleSheet` 与惰性文档 CSSOM 解析，非浏览器回退字符串层遇到反斜杠转义即丢弃）：仅保留激光测量与显示实际用到的绘制属性，丢弃全部 `@` 规则（`@import`/`@font-face`/`@media` 等）、自定义属性、`var()`、`image-set()`、`src()`、`cross-fade()` 与外链 `url(...)`，仅将同文档片段 `url(#id)` 映射为 `#000000`；离屏测量经 `DOMParser("image/svg+xml")` + `importNode` 挂载进封闭 Shadow DOM，不再经 `innerHTML`。
- 画板拖放与粘贴 `.svg` 统一经捕获拦截走「导入图案」同一清洗与矢量提取链路（多文件按序导入并保留忽略提示）；导入 `.excalidraw` / `.json` 场景文件仅拒绝 `dataURL` 非 `data:` 开头的外部图片链接并提示用户，其余已存盘场景 `files`（含 Excalidraw 以 `<img>`/canvas 模式展示的 `data:image/svg+xml`）保持逐字节不变，不改写或丢弃用户已有画稿。
- `<use>` / `<symbol>` 展开仅接受同文档 `#id`（外部 URL、`data:`、`javascript:` 及相对路径一律丢弃），并受嵌套深度 ≤ 8、展开元素 ≤ 20000、展开数据 ≤ 10 MB（`maxExpandedBytes`）、总路径段数 ≤ 250000（`maxPathSegments`）与循环检测约束，测量前再次校验总几何字节与路径段数（防小文件大放大卡死主线程与屏幕急停按钮），展开后所有节点仍须经过元素 / 属性 / 样式白名单清洗。
- **绝不把 `.svg` 加入后端 `IMAGE_UPLOAD_SUFFIXES`**，工作台选择 `.svg` 时在前端截断直接走本地矢量解析并内存交接给创作画板，不调用 `/api/upload`、不把原始 SVG 落盘到 `uploads/` 或由后端回传，避免存储型脚本风险；语音 `latest_upload` 仅认位图文件。
