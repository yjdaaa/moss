# Changelog

代码修复与功能变更记录，格式参考 Keep a Changelog；条目要求见 [`AGENTS.md`](AGENTS.md)“变更记录”。

## [Unreleased]

### 导入 SVG 的样式清洗改为严格白名单，拦截 CSS 转义与外链绕过

- **现象**：导入恶意 SVG 时，`<style>`、行内 `style` 或展示属性里的 CSS 转义（如 `\75rl(...)`、`@\69mport`）及 `image-set()` 等写法可绕过原有正则清洗，触发外部网络请求。
- **根因与修复**：`sanitizeStyleText` 原先只按黑名单正则替换 `@import` 和 `url(...)`。现改由 `svgStyleSanitizer.js` 优先经浏览器原生 CSSOM（无浏览器环境则凡含反斜杠转义即丢弃）做严格白名单清洗，仅保留激光矢量测量与显示实际用到的绘制属性和颜色 / 数值 / 关键字值，丢弃全部 `@` 规则与外链 `url(...)`（本地 `url(#id)` 仍映射 `#000000`）；离屏测量改用 XML `DOMParser` + `importNode`；画板导入、拖放、粘贴、场景存盘恢复与导出均经 `sanitizeSceneFiles` 兜底清洗。设计软件常规 class 与渐变语义不变。
- **验证**：`svgImport.test.mjs` 新增绕过与场景文件清洗单测（16 项通过，修前失败、修后通过）；`svg-import.browser.mjs` 实测导入全部变体外部请求为 0，并回归画板相关浏览器测试与 `--affected`。
- **关联**：`svgStyleSanitizer.js`、`svgImport.js`、`drawConnection.js`、`drawScenePersist.js`、`useDrawBoardIO.js`、`useDrawScenePersistence.js`、`DrawBoardCanvas.jsx`。

### 后端慢时，刚打开的开刻确认框不再自己关掉

- **现象**：打开创作弹层后首次预览一出来就点“开始雕刻”，若推荐参数这时才返回，确认框会自己消失且没有提示，还多算一次预览。不会误出光。
- **根因与修复**：自动预览没等推荐参数，先按默认功率速度算了一遍。现在等推荐参数读到、失败或 15 秒超时后再算，期间主按钮不可点。确认框开着时参数真变了仍会作废且不发送，并新增提示说明没有开刻、没有接着刻或没有走边框；用户取消和急停放弃不弹。安全门禁与接口不变。
- **验证**：新增 5 项单测和 1 个浏览器场景，均为修前失败、修后通过；假后端每次晚 300 毫秒时，5 个相关浏览器测试通过。未连接真实设备。
- **关联**：`useWorkbenchAssets.js::recommendationPending`、`useEngravePreview.js`、`useEngraveSend.js`、`engraveSendResume.js`、`useEngraveFraming.js`。

### 上一次 CI 变红后，下一次推送不再跳过没修好的部分

- **现象**：CI 只按本次推送的改动选测。上一次变红、这一次只改别处时，失败的检查会被跳过而显示全绿，发版检查也会放行。
- **根因与修复**：选测基准由“上一个提交”改为“main 最近一次通过的提交”，变红的范围会一直重跑到通过。查不到通过记录、接口报错或基准不是祖先时跑全量。`changes` 任务为此增加只读的 `actions: read`；PR 选测不变。同时修正复验工作流把彩色输出误报为“没有跑起来”。
- **验证**：新增 1 项场景测试，用临时仓库和模拟接口覆盖变红后只改文档、正常推送、无记录、接口报错和重跑旧提交。未在 GitHub 实跑。
- **关联**：`scripts/ci-changes.mjs::lastGreenCommit`、`.github/workflows/ci.yml`。
