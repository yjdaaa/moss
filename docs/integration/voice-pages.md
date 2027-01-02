# 小智页面与回归核对表

从「设备 → 小智」进入。根地址为 `/device/voice`，旧入口通过 `voiceRoutes.js` 映射。非桌面网页不开放小智配置。首页可展开连接详情查看四项指标。运行方式、严格模式、工具与高级端口在各自的页面内修改。官方接入点先保存，再按变更列表确认切换。取消切换不会撤销刚保存的接入点。

- 「小智硬件」选一台后再改名、调音量和亮度、选择画风或推送。首页只有一台在线时可以直接调音量。关掉「新小智连上来先问我」需要单独确认。
- 「记忆和隐私」管理保存范围、保留时长、导出和清空。单条对话删除可在本页撤销 5 秒，离开对话页会立即提交尚未撤销的删除。
- 「音乐、资料、联网、家居」进入相应设置。音乐选目录即保存，手填仍需确认保存。家居连接、设备白名单和备份分别进入，设备页按类型分组，可逐台或同类批量选择每次问我或直接执行，门锁、报警器和窗帘固定询问。
- 「没反应？查一查」查看服务、缺项与地址，手动导出诊断包。「最近发生了什么」查看审批和服务事件。「高级」保留第三方 MCP、本机代理和联调入口。
- 「用什么模型」（ModelPage）管理五步对话流程、本地模型与声音克隆。模型内定位保留草稿，离开有未保存修改的页面先确认。USB 写入及等待报到时禁止离开。

## 行为与守护测试

实现位于 `frontend/src`，测试位于 `frontend/tests`。表中省略文件后缀，中心指 `voice-center.browser.mjs` 和 `voice-center-devices.browser.mjs`，ai-source-switch 包含同名前缀的来源切换、视觉和混搭测试，渲染指 `voice-center-render.smoke.mjs`。列出的是覆盖位置，不能据此推断当次运行结果。标为部分的条目还需要额外回归。

| 项 | 现所在文件 | 守护测试与范围 |
| --- | --- | --- |
| A1 | SettingsPages、useVoiceSettings、voiceApi | 中心开关及取消、渲染急停抢占、syncLagFixes 通知 |
| A2 | SettingsPages、voiceState/settings | 中心禁用开关、voiceState 关闭名单 |
| A3 | AiBenchAssistantCard、HardwarePages、useBuiltinStatus、aiBench | 中心两处结束测试、过期、失败和旧响应 |
| A4 | AiBenchAssistantCard、LaserBenchSection、AppShell | 中心注入确认和空跑标记、laserBenchPrompt。本机 AI 调试开关重启后保留，手动关闭才失效，开启前说明令牌访问和模型费用风险 |
| A5 | SettingsHome、AppShell | targetedFixes、uiPolishB、app-update。部分，未实测加工中更新 |
| A6 | AppShell、AppDialog、DialogEstop | dialog-estop、渲染。部分，未逐一打开所有小智弹层 |
| A7 | useVoiceSettings、SettingsPages | 中心变更清单、取消和切换 |
| A8 | DisplayPages（WakePage、FirmwarePage）、devicePush、voiceApi | 中心逐台取消及固件取消焦点、devicePush、alertSignals |
| A9 | XiaozhiUsbProvisionCard、voiceLeave、useAppRouter | usbProvisionModal、中心写前作废、写后报到及返回拦截。无实板 |
| A10 | HardwarePages（DevicesPage、DevicePage）、VoiceDeviceAllowModal | 中心反向开关和撤销移除取消、voice-device-allow |
| A11 | DisplayPages（FacePage）、useScreenStyle | 中心自动保持的开关与确认 |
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
| B7 | SettingsHome、AppShell | appHooks、uiModalAndScrollFixes。部分，未做明文内存检查 |
| C1 | sourceSwitch、InlineSlotConfigurator | ai-source-switch、ai-config-honesty |
| C2 | SettingsPages、voiceState/settings、localGroupPatch | 中心官方接入、MQTT 和模型独立保存、voiceState |
| C3 | useBuiltinStatus、InlineSlotConfigurator | 中心、ai-source-switch。部分，未穷举同帧双击 |
| C4 | useBuiltinStatus、VoicePage、DisplayPages（WakePage、FirmwarePage）、VoiceHomeApprovalCard、VoiceAgentCard | 中心旧轮询、voiceDiagnostics、voice-home。部分，未穷举并发返回顺序 |
| C5 | LiveDebugTraces、useUndoableDelete | 中心搜索、翻页、删除和撤销、chatLogHistory。部分，卸载提交沿用原 hook |
| C6 | LiveDebugTraces、PrivacyPages、chatLogHistory | 中心缩短保留前导出与确认、chatLogHistory |
| C7 | LiveDebugTraces、PrivacyPages | 中心过程记录确认和磁盘提示 |
| C8 | LocalModelsGroup、voiceState/localModels | 中心、voiceState，部分，未实下载 |
| C9 | BuiltinModelGroup、VoiceVisionCard、ColabBridgeSection | 中心接管定位、voiceState，部分，未逐一实测所有禁用项 |
| C10 | HardwarePages、AppDialog、各输入组件 | uiModalAndScrollFixes、uiOverlays。部分，未遍历所有输入法和字段 |
| C11 | VoicePage、VoiceLayout、BuiltinModelGroups、ManagedCloneGroup | 中心离页和托盘事件、voicePrivacyAcl。部分，未接真实麦克风 |
