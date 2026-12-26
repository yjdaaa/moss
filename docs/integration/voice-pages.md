# 小智页面与回归核对表

从「设备 → 小智」进入。根地址为 `/device/voice`，旧入口通过 `voiceRoutes.js` 映射。非桌面网页不开放小智配置。首页可展开连接详情查看四项指标。运行方式、严格模式、工具与高级端口在各自的页面内修改。官方接入点先保存，再按变更列表确认切换。取消切换不会撤销刚保存的接入点。

- 「小智硬件」选一台后再改名、调音量和亮度、选择画风或推送。首页只有一台在线时可以直接调音量。关掉「新小智连上来先问我」需要单独确认。
- 「记忆和隐私」管理保存范围、保留时长、导出和清空。单条对话删除可在本页撤销 5 秒，离开对话页会立即提交尚未撤销的删除。
- 「音乐、资料、联网、家居」进入相应设置。音乐选目录即保存，手填仍需确认保存。家居连接、设备白名单和备份分别进入，家居动作仍需逐次在桌面批准。
- 「没反应？查一查」查看服务、缺项与地址，手动导出诊断包。「最近发生了什么」查看审批和服务事件。「高级」保留第三方 MCP、本机代理和联调入口。
- 模型区暂时复用原配置界面。模型内定位保留草稿，离开有未保存修改的页面先确认。USB 写入及等待报到时禁止离开。

## 行为与守护测试

实现位于 `frontend/src`，测试位于 `frontend/tests`。表中省略文件后缀，中心指 `voice-center.browser.mjs`，渲染指 `voice-center-render.smoke.mjs`。列出的是覆盖位置，不能据此推断当次运行结果。标为部分的条目还需要额外回归。

| 项 | 现所在文件 | 守护测试与范围 |
| --- | --- | --- |
| A1 | SettingsPages、useVoiceSettings、voiceApi | 中心开关及取消、渲染急停抢占、syncLagFixes 通知 |
| A2 | SettingsPages、voiceState/settings | 中心禁用开关、voiceState 关闭名单 |
| A3 | AiBenchAssistantCard、HardwarePages、useBuiltinStatus、aiBench | 中心两处结束测试、过期、失败和旧响应 |
| A4 | AiBenchAssistantCard、LaserBenchSection、AppShell | 中心注入确认和空跑标记、laserBenchPrompt。24 小时自动关闭由后端执行，未实等 |
| A5 | SettingsModal、AppShell | targetedFixes、uiPolishB、app-update。部分，未实测加工中更新 |
| A6 | AppShell、AppDialog、DialogEstop | dialog-estop、渲染。部分，未逐一打开所有小智弹层 |
| A7 | useVoiceSettings、SettingsPages | 中心变更清单、取消和切换 |
| A8 | DisplayPages、VoiceWakeWordCard、devicePush、voiceApi | 中心逐台取消及固件取消焦点、devicePush、alertSignals |
| A9 | XiaozhiUsbProvisionCard、voiceLeave、useAppRouter | usbProvisionModal、中心写前作废、写后报到及返回拦截。无实板 |
| A10 | HardwarePages、BuiltinDevicesPanel、VoiceDeviceAllowModal | 中心反向开关和撤销移除取消、voice-device-allow |
| A11 | DisplayPages、BuiltinScreenPreview | 中心自动保持的开关与确认 |
| A12 | VoiceHomeCard、VoiceHomeApprovalCard | voice-home、homeSettingsRules、中心离页清令牌。部分，未实测家居审批 |
| A13 | ExtensionPages、VoiceAgentCard、VoiceMcpCard | 中心代理默认关闭、严格模式及停止，voiceMcp |
| A14 | VoiceSpeakerCard | voice-speaker 采集、取消、标定与按人记忆，部分，未逐个验证删除对话框 |
| A15 | PrivacyPages、VoiceContextCard、voiceContextState | voice-context、voice-speaker |
| A16 | VoiceCameraAccess、useVoiceUsbWatch、CameraPage | voice-camera-access 内置禁用、逐台绑定、托盘停查 |
| B1 | AppShell、RevealableKey | ai-provider-list、ai-providers。部分，未覆盖每个供应商和托盘时序 |
| B2 | InlineKeyReplaceRow、ProviderAddressRow、InlineSlotConfigurator | ai-config-honesty、ai-providers |
| B3 | InlineSlotConfigurator | ai-config-honesty、ai-source-switch，部分，未穷举所有附属操作 |
| B4 | InlineSlotConfigurator | ai-source-switch、ai-providers |
| B5 | ModelTestHistory、BuiltinModelGroups | 中心手动试跑、ai-providers。部分，未逐项核对批量计费清单 |
| B6 | confirmDeleteProvider、KeyManagerDrawer | ai-provider-list、ai-providers |
| B7 | SettingsModal、AppShell | appHooks、uiModalAndScrollFixes。部分，未做明文内存检查 |
| C1 | sourceSwitch、InlineSlotConfigurator | ai-source-switch、ai-config-honesty |
| C2 | SettingsPages、voiceState/settings、localGroupPatch | 中心官方接入、MQTT 和模型独立保存、voiceState |
| C3 | useBuiltinStatus、InlineSlotConfigurator | 中心、ai-source-switch。部分，未穷举同帧双击 |
| C4 | useBuiltinStatus、VoicePage、VoiceWakeWordCard、VoiceFirmwareCard、VoiceHomeApprovalCard、VoiceAgentCard | 中心旧轮询、voiceDiagnostics、voice-home。部分，未穷举并发返回顺序 |
| C5 | LiveDebugTraces、useUndoableDelete | 中心搜索、翻页、删除和撤销、chatLogHistory。部分，卸载提交沿用原 hook |
| C6 | LiveDebugTraces、PrivacyPages、chatLogHistory | 中心缩短保留前导出与确认、chatLogHistory |
| C7 | LiveDebugTraces、PrivacyPages | 中心过程记录确认和磁盘提示 |
| C8 | LocalModelsGroup、voiceState/localModels | 中心、voiceState，部分，未实下载 |
| C9 | BuiltinModelGroup、VoiceVisionCard、ColabBridgeSection | 中心接管定位、voiceState，部分，未逐一实测所有禁用项 |
| C10 | HardwarePages、AppDialog、各输入组件 | uiModalAndScrollFixes、uiOverlays。部分，未遍历所有输入法和字段 |
| C11 | VoicePage、VoiceLayout、BuiltinModelGroups、ManagedCloneGroup | 中心离页和托盘事件、voicePrivacyAcl。部分，未接真实麦克风 |

## 旧界面断言如何迁移

- 页签选中、隐藏面板和分组展开改查完整路径、返回层级、子卡是否挂载。壳测试仍校验刷新驻留及连续两次返回。
- 数字孪生的固定圆角、字号和顶栏相邻顺序已不适用。检查首页头像实际尺寸、收起时隐藏指标、展开后四项齐全。模型保存栏继续量贴底距离。
- 运行方式菜单改成页面，原菜单的 Esc、触发按钮焦点和折叠高度无法逐项沿用。现在检查进入、返回、变更列表、取消零写入和确认。严格模式及切换确认框在三档宽度检查急停。
- 标签未保存圆点改查离开确认、取消后内容保留和保存后输入清空。跨模型定位仍要展开、滚动和落焦。
- USB 折叠排位和设备行内推送面板已取消。检查未访问不扫描、报到时不能返回、改字段撤销确认、进入单台后只对该台发请求，批量逐台核对。固件和唤醒词离页后停止轮询。
- 记忆、声纹、家居的折叠断言改查页面与卸载，摄像头和声纹测试使用真实导航 hook 核对目标。事件与聊天分两页验证筛选和逐批展开。
- 旧工作台的整站布局测试仍依赖旧首页；以上检查未覆盖其全部场景。旧样式像素与页签排序不作等价通过声明。
