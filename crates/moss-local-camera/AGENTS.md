# moss-local-camera 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 0 层（原生外置 USB 摄像头枚举与按需单帧抓拍），不依赖仓库内任何 crate。

## 1. 职责与核心入口
- 设备分类、目标核验与按需抓拍：`src/lib.rs`（`CameraDeviceKind`、`classify_device_kind`、`validate_capture_target`、`list_devices`、`capture_jpeg`、`request_permission`）
- 帧质量择优与平台实现：`src/encode.rs`（`FrameQuality`、`select_best_frame_index`）、`src/macos.rs`、`src/windows.rs`

## 2. 改前必读
- 外置 USB 硬排除内置镜头与语音多源看图门禁见 [`docs/developer/safety/camera.md`](../../docs/developer/safety/camera.md)（§4.13）与 [`docs/developer/api-contracts/camera.md`](../../docs/developer/api-contracts/camera.md)。

## 3. 改后必跑
- `cargo test -p moss-local-camera` 与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **硬排除内置与虚拟镜头、不回退默认设备**：按系统真实总线与 PnP 属性分类，`capture_jpeg` 双重核验具体 `device_id` 为 `ExternalUsb`，属性缺失一律归 `Unknown` fail-closed，绝不调内置/Continuity/虚拟镜头或回退默认摄像头。
- **抓拍零权限弹窗、枚举不亮灯、拍完即停**：`capture_jpeg` 未授权直返错误，绝不调 `request_permission`；`list_devices` 只读元数据不开流，抓拍后立即停流释放句柄。
- **第 0 层原生纯净边界**：零仓库内 crate 依赖，不引 `nokhwa` / `cameras` / OpenCV，`default = []` 保持纯 Rust 编码与选帧算子。
