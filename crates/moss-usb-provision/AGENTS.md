# moss-usb-provision 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 2 层（`voice` 域，仅桌面端使用），禁止依赖 `laser-*` 第 2 层业务 crate。

## 1. 职责与核心入口
- 串口枚举、NVS 读写校验与预签设备令牌：`src/lib.rs`（`UsbProvisionRequest`、`UsbFlasherSession`、`write_verified`、`sweep_usb_temp_dir`）
- 本机 Wi-Fi 只读查询与系统设置跳转：`src/wifi.rs`

## 2. 改前必读
- 激光占用串口保护与敏感主窗口 ACL 见 [`docs/developer/safety/desktop.md`](../../docs/developer/safety/desktop.md)（§4.5），设备撤销与绑定规则见 [`docs/developer/safety/voice.md`](../../docs/developer/safety/voice.md)（§4.1）。

## 3. 改后必跑
- `cargo test -p moss-usb-provision` 与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **激光串口避让、显式确认与防覆写撤销**：操作前必须排除宿主传入的激光占用串口；写入须 `confirmed=true` 并核对 `expected_mac`，`auto_allow` 默认关，解除已 `revoked` 设备须显式 `unrevoke=true` 且匹配 `expected_status_revision`。
- **芯片侧 MD5 回读校验与临时文件清零**：`write_verified` 写后校验 `flash_md5`，失败自动写回原配置并复核；临时读出文件覆写清零后删除，Wi-Fi SSID 查询结果绝不写诊断日志。
- **分层与测试隔离**：禁止依赖 `laser-*` 业务域 crate；单测经 `UsbFlasherSession` 假实现运行，不触碰真实串口与登录钥匙串。
