# MOSS 文档索引

文档与代码不一致时以代码和测试为准，并顺手修文档。仓库规则只在根目录 [`AGENTS.md`](../AGENTS.md)。

## 用户

- [快速开始](user/quick-start.md)：Windows / macOS 上启动桌面端或无界面宿主、`.env` 配置、运行目录、局域网配对、第一次雕刻的安全流程、常见问题。
- [FluidNC 烧录后测试清单](user/fluidnc-moss-烧录后测试清单.md)：刷完固件后与 MOSS 联调的逐项检查。

## 开发者

- [架构总览](developer/architecture.md)：进程与入口、crate 分层与依赖方向、HTTP/SSE/MCP 桥、设备层、存储、退出与急停路径、与早期规划稿的已知偏差。
- [安装包与卸载规范](developer/packaging-install.md)：通用 Windows NSIS 已实施；自定义安装目录、快捷方式、升级和可选保留数据。签名、干净 VM 验收及 NV18 原生依赖许可 2026-11-15 决定不再排期。
- [开发规范](developer/standards.md)：目录职责、代码约定、文档约定、PR 检查清单。
- [AI 自主测试手册](../.agents/skills/moss-test/SKILL.md)：统一命令 `scripts/ai-test.mjs` 的选测、前提核查、费用与真机确认、归因与真实性要求（含 `laser.geometry` 激光图形几何比对；单测 / lint / 构建见 `scripts/verify.mjs`）。
- [激光自主测试说明](../scripts/laser-bench/README.md)：L0 模拟机、图形几何比对（画板 / SVG / 文字 / 图片）、L1 真机只读核对与 L2 真机空跑边界及归档结构。
- [构建回执](developer/build-receipts.md)：阶段收尾与交付构建的时间、大小、SHA-256。
- [安全入口](developer/safety.md)：改高风险代码前必读。运行时现实、高风险类别、完整发送链路的每一道门禁、已知未接线项、测试与提示词同步要求。
- [Web API 契约](developer/api-contracts.md)：`/api/*` 与 `/v1/*` 路由的请求、响应、错误码与鉴权规则。
- [数据库结构](developer/db-schema.md)：SQLite 表、schema 版本与材料库 JSON 冻结格式。
- [前端行为契约](developer/frontend-behavior.md)：路由、状态词表与发送覆盖层映射、`localStorage` 键、必须保留的交互行为。
- [功能字典](developer/feature-glossary.md)：面向非技术读者的功能白话说明，按模块列出用途、逻辑与风险。
- [语音 helper 源码与许可审计](developer/voice-helper-license-audit.md)：NV18 专用安装包的源码对应、包内容核查与原生依赖许可阻塞项（未闭环前不得对外分发）。

## 激光硬件与固件

- [激光文档索引](laser/README.md)：硬件基线、当前 MCP 激光工具面、安全规则、材料参数维护规则。
- [FluidNC 固件侧配置](laser/fluidnc-setup.md)：配合 MOSS 需要在固件上开启什么，以及每一项对上位机行为的影响。
- [翼宿 V1.0 适配说明](laser/fluidnc-yisu-v1.md)：采购清单能证明什么、YAML 模板的交付边界、上位机行为。
- [硬件 BOM 基线](laser/hardware-bom.md)：机器规格、软件默认边界、生效的运行时环境变量、BOM 明细。
- [Grbl_ESP32 / FluidNC 网络命令参考](laser/grbl-esp32-network-commands.md)：固件命令、实时字节、高危命令与本仓库策略。
- [小智 GRBL 工具边界](laser/xiaozhi-grbl-tool-boundary.md)：固件侧 `self.grbl.*` 与本仓库 MCP 工具的分工与路由建议。

## 小智集成

### 现行规范与实机手册

- [实机验证顺序与操作手册](integration/moss-hardware-acceptance-plan.md)：从单电脑到三件套的六个阶段，每档的目的、准备、操作与判据。接设备前先看这个。
- [内置语音技术书](integration/moss-native-voice-spec.md)：内置语音总体设计与安全边界（含 NV19 长期记忆与智能上下文）。
- [第三方 MCP](integration/moss-external-mcp.md)：NV9 语音中心接入 stdio / Streamable HTTP 服务的用法与契约。
- [语音中心敏感 ACL](integration/voice-private-acl.md)：声纹、记忆、固件等敏感命令的窗口与来源校验。
- [声纹登记](integration/speaker-enrollment.md)：NV16 本地声纹模型、协议与验收边界。
- [提示词归档](integration/xiaozhi-prompts/README.md)：控制台提示词与知识库文本的唯一维护处；`latest.md` 为当前版本，`history/` 为日期快照。

### 专项设计与规划文档

- [创作画板 AI 生图与局部微调设计](integration/draw-ai-design.md)：业界方案调研、方案 A（顶栏生图弹窗 + 选中底部浮条）、6 类工艺预设与分层落地记录（供应商配置与多协议扩展以统一账本为准）。
- [统一模型供应商账本、能力标签与多协议适配规划](integration/model-provider-registry-plan.md)：跨画板与语音双域分层收口（`moss-ai-protocol` + `laser-runtime`）、统一供应商账本与源站密钥隔离、模型能力打标与多协议生图方案（Phase 1～4 已落地并完成 P0～P4 复审封板）。
- [摄像头画板「透视 / 标定垫图」后续规划](integration/camera-calibration-plan.md)：面向固定机位 USB / 局域网摄像头的 ≥ 6 控制点归一化 DLT 单应性拟合 + 独立校验点（Phase A）与可选广角去畸变（Phase B）对位规划（暂未编码）。

### 修订记录与历史归档

- [融合技术书修订记录](integration/revisions/fusion-technical-spec.md) / [内置语音技术书修订记录](integration/revisions/native-voice-spec.md)：用户确认的设计决定按日期追加在这里。
- [只读历史归档](integration/revisions/)：[融合技术书（已归档）](integration/revisions/moss-desktop-fusion-technical-spec.md)、[NV10～NV19 实施细则（已归档）](integration/revisions/moss-native-voice-implementation.md)、[融合实施 TODO（已归档）](integration/revisions/moss-fusion-implementation-todo.md)、[外部小智服务端版本与模型验证](integration/revisions/self-hosted-model-bench.md)、[2026-10 实施进度日志](integration/revisions/fusion-implementation-log-2026-10.md) 与 [画板 AI 早期交互原型](integration/revisions/draw-ai-prototype.html)。
- [已发布版本更新记录](changelog/)：`CHANGELOG.md` 只保留未发布改动，已发布版本由 `node scripts/archive-changelog.mjs` 归档到这里。
