# 前端行为契约

记录有代码或测试固化、改动时必须保留的前端行为，按当前 `frontend/src` 功能目录分片维护。改这些行为前先读对应分片并同步更新本文与对应测试。

## 分域契约索引

| 分域文档 | 原章节编号 | 对应路由 / 前端目录 | 主要内容 |
| --- | --- | --- | --- |
| [`frontend-behavior/routing-and-shell.md`](frontend-behavior/routing-and-shell.md) | §1、§5、§13、§14 | `app/`、`features/camera/`、`shared/lib/` | 页面路由与 API 基址（含 `/device/camera` 三类视频源）、全部 `localStorage` 键、字号与圆角令牌、手机布局与返回键 |
| [`frontend-behavior/engrave-and-send.md`](frontend-behavior/engrave-and-send.md) | §2、§3、§6（主干）、§8 | `features/home/`、`features/make/`、`shared/device/`、`shared/job/`、`app/` | 状态词表与 `STAGE_MAP`、发送进度轮询、统一设备连接/急停/模态框规范、全局审批卡、AI 预览窗、任务进度浮层 |
| [`frontend-behavior/draw.md`](frontend-behavior/draw.md) | §3.1、§4 | `features/draw/`、`shared/engrave/` | “小智 · 雕刻同步”小窗、雕刻路线与对刀起点、画板矢量/光栅刻法、常驻画板与自动预览、选中浮条与 AI 生图/改图、填充/切割/质量预设、重复发送防呆 |
| [`frontend-behavior/materials-and-lab.md`](frontend-behavior/materials-and-lab.md) | §6（材料实验室） | `features/materials/`、`shared/materials/` | 材料实验室跨页联动、多厚度保存、首次标定向导、材料库读失败只读保护、综合测试卡、每台机器实测参数表与套用最近 |
| [`frontend-behavior/twin.md`](frontend-behavior/twin.md) | §10 | `/device/twin`、`features/twin/`、`twin/` | 3D 翼宿 V1.0 机台建模、离线推演/任务同步/实机遥测三模式、通道同步门禁、渲染器复用与背景性能边界 |
| [`frontend-behavior/voice-overview-and-devices.md`](frontend-behavior/voice-overview-and-devices.md) | §9 | `/device/voice`、`features/voice/`、`voiceState/` | 语音中心外壳与链路切换、小智硬件与 4 步 USB 配网向导、内置服务状态与在线设备控制、设备推送与副屏预览、对话体验分组 |
| [`frontend-behavior/voice-models-and-clone.md`](frontend-behavior/voice-models-and-clone.md) | §9 | `/device/voice`、`features/voice/builtin/`、`shared/ai/` | 模型总控台与两层供应商配置、一键套用方案与耗时、本机声音克隆（IndexTTS / GPT-SoVITS）、视觉来源列表、五步整链试跑与下载启用 |
| [`frontend-behavior/voice-privacy-and-logs.md`](frontend-behavior/voice-privacy-and-logs.md) | §9 | `/device/voice`、`features/voice/`、`voiceState/` | 记忆/声纹/家居/联网插件/本地知识库私密卡片、外置 USB 监听、事件与诊断包、对话记录翻页导出与问题标注、分级确认 |
| [`frontend-behavior/ai-center.md`](frontend-behavior/ai-center.md) | §12 | `/settings/advanced`、`shared/ai/` | AI 调机（机器体检、综合测试卡、拍照读卡）、AI 测试与验收（空跑、语音联调、待实机验收清单）、只读 AI 任务记录 |
| [`frontend-behavior/settings-and-alerts.md`](frontend-behavior/settings-and-alerts.md) | §7、§11 | `features/settings/`、`shared/alerts/`、`shared/workbench/` | 导出目录与流程、工作台自由画布与安全防呆、全局醒目提示横幅与八类系统通知 |
