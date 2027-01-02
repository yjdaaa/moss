# Changelog

代码修复与功能变更记录，格式参考 Keep a Changelog；条目要求见 [`AGENTS.md`](AGENTS.md)“变更记录”。

## [Unreleased]

### 小智身份冲突不再挤占普通登记名额，拒绝后仍可移除重连

- **现象**：冲突满额时新设备无法登记，拒绝冲突设备后无法移除，直接移除又可能触发自动允许。
- **根因与修复**：普通待允许与冲突各限 64 条，冲突满额时删除新争用登记并提示。数据库 v32 记住因冲突移除的编号，重连须手动允许，普通撤销仍禁止移除。
- **验证**：新增 5 项 Rust 和 2 项界面回归，含 full_conflict_queue_preserves_normal_registration_and_rejects_overflow，未接实机。
- **关联**：`voice/registration.rs`、`DbRegistry::seen`、`registration_error`、`builtinDeviceView`。

### 手机令牌续期写入失败时仍能通过鉴权

- **现象**：磁盘写入失败会让已配对手机的急停请求收到 401，旧凭据迁移失败也会中断使用。
- **根因与修复**：续期先更新内存，释放状态锁再写盘，失败一分钟后可重试。旧凭据保留，过期按使用时判断，回拨不延长暂停，临时码可用时输错返回 400。
- **验证**：新增 5 项并更新 3 项鉴权回归，含 failed_renewal_allows_estop_and_retries_with_backoff，使用隔离 HTTP 预演，未连实机。
- **关联**：`auth.rs::AuthManager`、`PairState::paused_until`。

### 语音设备握手单独限流，未授权连接不占正式名额

- **现象**：等待 hello 的连接会占用正式连接名额，单个地址也能占满语音 HTTP 服务。
- **根因与修复**：握手全局 16、每 IP 4，授权通过后转入正式 64 个名额。HTTP 每 IP 限 16，设备和客户端编号上限均为 128 字节。
- **验证**：新增 6 项假设备回归，含 pending_sockets_are_isolated_and_released 和 hello_timeout_returns_pending_permit，未连实机。
- **关联**：`limits.rs`、`session/connect.rs::upgrade` 与 `run`。

### 手机配对限制跨地址试错，固定码和闲置手机授权 90 天过期

- **现象**：换地址可反复尝试配对，固定码和长期闲置的授权一直有效。
- **根因与修复**：固定码默认关闭，一小时错 20 次暂停，临时码错 20 次作废。旧凭据从首次加载算 90 天，使用令牌续期且每天最多写一次，满 64 台淘汰最久未用者。桌面显示到期日和暂停提示。
- **验证**：新增 7 项配对回归，含 revoke_and_renew_cannot_resurrect_pairing 和旧格式迁移，扩展设置浏览器测试，未接真机。
- **关联**：`auth.rs::AuthManager`、`routes/system.rs`、`PhoneLinkSection.jsx`。

### 同一编号的待允许小智出现身份冲突后不能直接允许

- **现象**：两台设备报同一编号时，电脑可能把权限给先登记的一台。
- **根因与修复**：数据库 v31 保存冲突并原子拒绝允许，升级默认无冲突。列表和弹窗提示移除重连或 USB 绑定，已允许设备保持原绑定。
- **验证**：新增 2 项数据库回归（含 concurrent_conflict_and_allow_serialize），扩展设备界面单测与弹窗测试，未连实机。
- **关联**：`voice/registration.rs`、`bind_usb_voice_device`、`VoiceDeviceAllowModal.jsx`。

### 网页无法通过语音握手或开机登记自动获准

- **现象**：打开网页时，浏览器可能用陌生设备编号触发自动允许。
- **根因与修复**：WebSocket 和两个 OTA POST 入口统一在登记前拒绝携带 Origin 的请求，返回 403。保留 GET 自检和固件正常接入。
- **验证**：新增 1 项 browser_origin_rejected_before_auto_allow，覆盖假设备和两个路径，未连实机。
- **关联**：`session/connect.rs::router`、`ota.rs::reject_origin`。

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
