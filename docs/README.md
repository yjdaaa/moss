# MOSS 文档索引

文档与代码不一致时以代码和测试为准，并顺手修文档。仓库级规则在根目录 [`AGENTS.md`](../AGENTS.md)，每个 crate、应用与前端均有本地 `AGENTS.md` / `CLAUDE.md`，由 `scripts/check-repo-hygiene.mjs` 检查。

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
- [安全入口](developer/safety.md)：改高风险代码前必读。总入口保留 §1–§2、§5–§6 与全章节索引表，§3 与 §4（含 §4.1–§4.14）按业务域拆至 `developer/safety/`（`laser.md`、`voice.md`、`agent-home.md`、`desktop.md`、`camera.md`、`ai-providers.md`）。
- [Web API 契约](developer/api-contracts.md)：总索引与路由映射表，正文按业务域拆至 `developer/api-contracts/`（通用约定、上传与文字任务、工作流与启动、设备连接与动作、材料与试刻、画板、模型供应商、小智能力 / 设备 OTA / 诊断 / 调试、`/v1` 审批鉴权、摄像头、桌面命令）。
- [数据库结构](developer/db-schema.md)：SQLite 表、schema 版本与材料库 JSON 冻结格式。
- [前端行为契约](developer/frontend-behavior.md)：总索引与章节映射表，正文按前端功能目录拆至 `developer/frontend-behavior/`（路由与外壳、开刻与审批、画板、材料实验室、数字孪生、小智、AI 中心、导出与全局提示）。
- [功能字典](developer/feature-glossary.md)：面向非技术读者的功能白话说明，总入口之外按模块拆至 `developer/feature-glossary/`，列出用途、逻辑与风险。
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
- [内置语音技术书](integration/moss-native-voice-spec.md)：内置语音现行运行规则、用户决定、依赖许可证与来源、NV19 长期记忆设计及未完成待验收项。
- [第三方 MCP](integration/moss-external-mcp.md)：NV9 语音中心接入 stdio / Streamable HTTP 服务的用法与契约。
- [语音中心敏感 ACL](integration/voice-private-acl.md)：敏感语音命令的主窗口精确来源校验、两次权限扩大的用户确认记录与验证方法。
- [小智页面与回归核对表](integration/voice-pages.md)：小智分层页面入口与前端回归守护测试对照表。
- [声纹登记](integration/speaker-enrollment.md)：NV16 本地声纹模型、协议与验收边界。
- [小智提示词](integration/xiaozhi-prompts/README.md)只维护 [latest.md](integration/xiaozhi-prompts/latest.md) 中的控制台提示词与知识库文本，历史版本查 Git。

### 专项设计与规划文档

- [创作画板 AI 生图与局部微调设计](integration/draw-ai-design.md)：业界方案调研、方案 A（顶栏生图弹窗 + 选中底部浮条）、6 类工艺预设（供应商配置与多协议扩展见[账本契约](developer/api-contracts/ai-providers.md)和[安全边界](developer/safety/ai-providers.md)）。
- [摄像头画板「透视 / 标定垫图」后续规划](integration/camera-calibration-plan.md)：面向固定机位 USB / 局域网摄像头的 ≥ 6 控制点归一化 DLT 单应性拟合 + 独立校验点（Phase A）与可选广角去畸变（Phase B）对位规划（暂未编码）。

### 修订记录与历史归档

- [融合技术书修订记录](integration/revisions/fusion-technical-spec.md) / [内置语音技术书修订记录](integration/revisions/native-voice-spec.md)：用户确认的设计决定按日期追加在这里。
- [已发布版本更新记录](changelog/)：`CHANGELOG.md` 只保留未发布改动，已发布版本由 `node scripts/archive-changelog.mjs` 归档到这里。
