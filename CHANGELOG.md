# Changelog

代码修复与功能变更记录，格式参考 Keep a Changelog；条目要求见 [`AGENTS.md`](AGENTS.md)“变更记录”。

## [Unreleased]

### 收紧内置语音确认归还与话术边界，采用调参建议后登记新预览候选

- **现象**：用户拒绝或低音量插话被判旁人说话归还询问后，随口一声“嗯/好/行”仍可能触发开刻；“开始了/开始了吧/请确认/小智好”和未加引号的修改类反问存在漏判；采用调参建议后未从 `adopted_workflow_id` 登记新任务候选。
- **根因与修复**：`Question` 增加不可清除的须明确同意标记，因“不是对小智说的”或低音量按旁人丢弃归还时置位（空识别与续说合并不置位但保持已置位，“再说一遍”完整重播有效询问后重置），确认轮判断与消费共用同一 `accepts_user` 入口，置位后仅接受含确认/确定/同意或动作名的整句；收紧同意话术（去掉单独“开始了”，拒绝“开始了吧/请确认/无停顿小智好”）与未加引号刻字复述问句判定；采用调参建议成功及 `remember_preview` 优先按 `adopted_workflow_id` 登记开刻与走边框候选。
- **验证**：先补必改 1、2 复现测试确认修前失败、修后通过，新增采用建议登记新任务与知识库命中确认轮零检索测试；跑通 `verify.mjs --affected --fmt-write` 与 `moss-voice-server`/`moss-voice-host`/`laser-runtime` 全量 nextest。未连接真机。
- **关联**：`moss-voice-server/src/conversation/laser_consent.rs`、`laser_consent/speech.rs`、`session/{turn,input,playback}.rs`、`tests/chat/laser_consent.rs`、`docs/developer/safety/voice.md`。

### 修正内置语音口头确认的误拦，保留严格防绕过门禁并补齐端到端验证

- **现象**：图片与画板刀路落盘回写、草稿转正/回滚会误增预览代次；开启原生联网或旁人插话/空识别/续说合并会吞掉有效询问；走边框或解锁后同轮询问下一动作无法签收，且常见同意/调速说法过窄。
- **根因与修复**：按新正式预览或被询问记录内容真变更判定预览失效（`preview_watch`），刀路冻结、补 SHA、草稿转正/回滚、改名与画板自动草稿不再撤销询问；外部内容（含本机 Agent）仅禁当轮执行不妨碍登记询问，确认轮关闭原生联网、资料检索与历史照片；未执行工具的旁人/空识别/合并轮归还询问且不重置 60 秒，“再说一遍”重播有效询问重计 60 秒；执行后允许登记下一问，开刻/走边框允许旧任务先结束，补齐整句同意/问法/调高倍率/拒绝原因与 `cancel` 分流；60 秒仅在授权消费时判断，授权后到建连不再复查。
- **验证**：新增 `voice_e2e` 8 条真实宿主 + SQLite + FakeGrbl 端到端测试、SQLite 预览监测单测与话术/对抗单测；运行 `verify.mjs --affected --fmt-write` 及 7 个相关 crate 全量 nextest 验证。未连接真实设备。
- **关联**：`laser-runtime/src/preview_watch.rs`、`moss-voice-server/src/conversation/laser_consent.rs`、`laser_consent/speech.rs`、`turn_llm.rs`、`turn_answer.rs`、`session/{turn,input,playback,heard}.rs`、`moss-voice-host/src/builtin/tool_host.rs`、`voice_e2e.rs`。

### 内置语音开刻前核对用户刚刚确认的动作和任务

- **现象**：关闭严格模式时，模型可能听从搜索结果里的指令，自行预览并发送，用户没说过确认。
- **根因与修复**：原先只检查模型填的 `confirmed`。现在按播完的询问、下一句最终识别和实际目标核对一次性同意，60 秒过期，读取外部内容当轮禁止运动。严格模式仍走桌面审批，途中关闭开关也不会转为直接发送。停止类照常执行。
- **验证**：假模型与假后端复现 `search_cannot_authorize_send` 修前误发一次，修后零次。新增 21 个语音用例，假设备覆盖途中关严格模式时零连接、零写入。未连接真机。
- **关联**：`conversation/laser_consent.rs::dispatch`、`session/playback.rs`、`builtin/tool_host.rs`、`approval/strict.rs`、`send/launch.rs`。

### 主界面 HTML 统一启用严格 CSP，静态资源与 `/preview` 补齐 `nosniff`

- **现象**：桌面主窗口启动后导航至 `laser-api` 提供的本机页面，`tauri.conf.json` 的 CSP 不作用于该页面；同时 `laser-api` 返回 HTML 未带 CSP，静态资源与 `/preview` 未带 `X-Content-Type-Options: nosniff`，Excalidraw 生产构建还默认向 `https://esm.sh` 请求字体。
- **根因与修复**：`laser-api` 在 `http_bytes_wire_with_cache` 对全部 HTML 响应附带 `UI_CONTENT_SECURITY_POLICY`（`default-src 'self'`、`script-src 'self' 'wasm-unsafe-eval'`、不含 `'unsafe-inline'`/`'unsafe-eval'`、`object-src 'none'`、`base-uri 'none'`、`frame-ancestors 'none'`，按最小集合放行 `data:`/`blob:`/Worker/Tauri IPC），对全部静态资源与 `/preview` 附带 `X-Content-Type-Options: nosniff` 并补齐 MIME 映射。Vite 生产构建将 Excalidraw 浏览器端 7 套 SIL OFL 1.1 / MIT 字体（含中文手写回退 `Xiaolai` 全部分片，排除 `serverSide` 专用 GPLv2 `Liberation` v1.05）及首帧脚本/图标/Geist Mono 自托管到 `/assets/`，消除 `esm.sh` 外链并保证局域网手机可用。`tauri.conf.json` 与 Android 配置暂保持不变待真机核验。
- **验证**：`laser-api` 新增 HTTP 响应头单测与路由测试；新增 `csp-headers.browser.mjs` 基于真实生产构建产物与真实 CSP/`nosniff` 头覆盖首页、画板（含中文字体 `Xiaolai` 分片加载与导出字形像素比对、SVG 导入、PNG 与场景导出）、数字孪生 3D、摄像头、语音、设置与局域网手机视角，断言零 CSP 违规与控制台错误。未在 Windows WebView2 与 Android 真机实测。
- **关联**：`crates/laser-api/src/http.rs`、`crates/laser-api/src/files.rs`、`crates/laser-api/src/routes/workflow.rs`、`frontend/vite.config.mjs`、`frontend/tests/csp-headers.browser.mjs`。

### 导入 SVG 的样式清洗改为严格白名单，拦截 CSS 转义与外链绕过

- **现象**：导入恶意 SVG 时，`<style>`、行内 `style` 或展示属性里的 CSS 转义（如 `\75rl(...)`、`@\69mport`）及 `image-set()` 等写法可绕过原有正则清洗，触发外部网络请求。
- **根因与修复**：`sanitizeStyleText` 原先只按黑名单正则替换 `@import` 和 `url(...)`。现改由 `svgStyleSanitizer.js` 优先经浏览器原生 CSSOM（无浏览器环境则凡含反斜杠转义即丢弃）做严格白名单清洗，仅保留激光矢量测量与显示实际用到的绘制属性和颜色 / 数值 / 关键字值，丢弃全部 `@` 规则与外链 `url(...)`（本地 `url(#id)` 仍映射 `#000000`）；离屏测量改用 XML `DOMParser` + `importNode`；画板拖放与粘贴 `.svg` 依次走「导入图案」并保留忽略提示。已存盘与导出的画板场景 `files` 仅以 `<img>`/canvas 方式展示，不再二次改写（仅在导入场景 JSON 时拒绝非 `data:` 外部链接并提示）。
- **验证**：`svgImport.test.mjs` 覆盖绕过与场景存盘原样保真单测（修前失败、修后通过）；`svg-import.browser.mjs` 实测导入全部变体与场景 SVG 经图片工具/存盘/重开/导出 PNG/预览外部请求均为 0、脚本不执行，并回归多文件拖放与画板浏览器测试。
- **关联**：`svgStyleSanitizer.js`、`svgImport.js`、`drawConnection.js`、`useDrawBoardIO.js`、`DrawBoardCanvas.jsx`。

### 小智身份冲突满额时暂停自动允许，手动允许时复核客户端编号

- **现象**：冲突满额时重新登记可能被自动允许，确认期间换了身份的同编号设备也可能获准。电脑时钟回拨还会延长手机配对锁定。
- **根因与修复**：数据库更新时核对冲突数和确认时的客户端编号，满额暂停自动允许，身份变化返回 409 并刷新。单 IP 锁定截止时间同步收紧到 900 秒内。
- **验证**：六个 crate 1938 项通过、12 项默认忽略，含 stale_allow_dialog_cannot_approve_replacement_client。前端 lint、1002 项单测和 3 项浏览器测试通过，未接实机。
- **关联**：`auto_allow_voice_device`、`voice_device_set_status`、`VoiceDeviceAllowModal`、`AuthManager`。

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

### CI 上偶发失败的测试自动重跑一次，通过就放行并记入不稳定名单

- **现象**：main 最近 40 次 CI 有 27 次变红，多数是测试在慢机器上偶发误报，一条误报就让整轮失败、安装包不打。
- **根因与修复**：CI 的 Rust 与浏览器测试失败后各重跑一次，仍失败照样拦下。急停、出光、审批、权限、密钥相关的不重跑，激光域默认全部不重跑，只放行 16 个核对过的用例。重跑后通过的写警告并汇总成名单，`scripts/flaky-tests.mjs` 可查，发版前自动显示。本机验证、`ci-fix` 复验和发版门禁不变。
- **验证**：新增 15 项脚本单测；用临时用例实跑两套运行器，偶发的放行并记名，两次都失败的、安全相关的失败一次的都拦下；规则与 nextest 的真实清单逐条一致。汇总任务未在 GitHub 实跑。
- **关联**：`.config/nextest.toml`、`scripts/browser-retry.mjs`、`scripts/flaky-tests.mjs`、`scripts/github-annotations.mjs::parseFlakyTests`、`ci.yml::flaky-summary`。

### 后端慢时，刚打开的开刻确认框不再自己关掉

- **现象**：打开创作弹层后首次预览一出来就点“开始雕刻”，若推荐参数这时才返回，确认框会自己消失且没有提示，还多算一次预览。不会误出光。
- **根因与修复**：自动预览没等推荐参数，先按默认功率速度算了一遍。现在等推荐参数读到、失败或 15 秒超时后再算，期间主按钮不可点。确认框开着时参数真变了仍会作废且不发送，并新增提示说明没有开刻、没有接着刻或没有走边框；用户取消和急停放弃不弹。安全门禁与接口不变。
- **验证**：新增 5 项单测和 1 个浏览器场景，均为修前失败、修后通过；假后端每次晚 300 毫秒时，5 个相关浏览器测试通过。未连接真实设备。
- **关联**：`useWorkbenchAssets.js::recommendationPending`、`useEngravePreview.js`、`useEngraveSend.js`、`engraveSendResume.js`、`useEngraveFraming.js`。

### 停机未确认、关气泵和报警只在全站顶部显示一条，确认由后端按当时状态把关

- **现象**：同一件紧急事在四处重复出现还互相遮挡。确认停机可能连气泵提醒一起清掉却没说明；「解除报警」确认后被程序自己拦下，从不生效；确认期间状态变了，旧确认仍会执行。
- **根因与修复**：旧提醒合并为一条顶部红条，确认框写明机器、默认停在「取消」。后端为每条提醒附凭证，持锁核对一致才清除，中途新增提醒、按过急停或 MOSS 重启即作废。解除报警在写 `$X` 前复查仍在报警。`acknowledge-stop` 与 `safe-action` 各加一个可选字段，不带时行为不变；急停通道、权限与 MCP 参数不变。发送前被拦下不再丢掉串口连接。
- **验证**：新增后端、前端与浏览器测试，覆盖并发确认、急停先后到达、审批重放、机器无回应、中途又报警和串口巡检；模拟控制器端到端通过，未连真机。
- **关联**：`crates/laser-api/src/routes/emergency.rs`、`crates/laser-tools/src/status.rs::require_alarm`、`frontend/src/app/EmergencyAlertBar.jsx`。

### 首页、画板与开刻少走一步，重复的确认框和对位工具各只留一套

- **现象**：首页点「打开文件」还要再选一次；画板与开刻弹层各有一套对位工具和确认框，样式和字段顺序不同；弹窗有两个关闭入口。
- **根因与修复**：没有草稿时首页入口直接选文件，有草稿仍续编。两点对位和开始雕刻确认框统一为一套，安全确认项没有减少。弹窗只留一个关闭入口，原生下拉全部换成 `PickerSelect`；选回当前项不触发改动，避免误清已填的密钥。小智浮条不再挡住页面底部按钮。
- **验证**：前端单测、lint、构建与全部浏览器测试通过，已看 1440 / 1280 / 1024 / 768 / 390 截图；未连真机。
- **关联**：`frontend/src/features/home/`、`frontend/src/features/draw/`、`frontend/src/ui/Picker.jsx::PickerSelect`。

### 测试卡、读卡和精细校准各归一处，材料与摄像头操作固定可见

- **现象**：综合测试卡和拍照读卡藏在高级设置；材料页主按钮会被滚出屏幕，试刻最后一步有两个保存按钮；摄像头三种来源的设置顺序各不相同。
- **根因与修复**：测试卡与读卡并入材料页试刻，「让它刻得更准」归到雕刻机并带上当前材料和厚度，旧地址自动跳转且不会自动出光。材料左栏操作固定可见，试刻只留一个保存按钮，三种摄像头来源按同一顺序排列。
- **验证**：同上；旧地址跳转与试刻保存由浏览器测试覆盖，未连真机和真实摄像头。
- **关联**：`frontend/src/features/materials/TestBurnSheet.jsx`、`frontend/src/features/device/`、`frontend/src/features/camera/`。

### AI 账号和小智模型改成一份清单，点哪项就地改哪项

- **现象**：配一个密钥要穿过几层页面；六步模型分散在多张卡片；对话记录设置有两处，严格模式和导出位置各占一页。
- **根因与修复**：AI 账号改为一列服务商，就地展开，画板与小智共用。模型改为六步清单，成套方案收成一个入口。记录设置只留「记忆和隐私」，严格模式并入工具页且保留二次确认，导出位置并入「常用」，旧地址兼容。删除不再显示的旧语音卡片；接口、付费确认和密钥保存规则不变。
- **验证**：同上；未保存草稿保护、密钥不外显、严格模式确认由浏览器测试覆盖，未调用真实付费模型。
- **关联**：`frontend/src/features/voice/`、`frontend/src/features/settings/`。

### 上一次 CI 变红后，下一次推送不再跳过没修好的部分

- **现象**：CI 只按本次推送的改动选测。上一次变红、这一次只改别处时，失败的检查会被跳过而显示全绿，发版检查也会放行。
- **根因与修复**：选测基准由“上一个提交”改为“main 最近一次通过的提交”，变红的范围会一直重跑到通过。查不到通过记录、接口报错或基准不是祖先时跑全量。`changes` 任务为此增加只读的 `actions: read`；PR 选测不变。同时修正复验工作流把彩色输出误报为“没有跑起来”。
- **验证**：新增 1 项场景测试，用临时仓库和模拟接口覆盖变红后只改文档、正常推送、无记录、接口报错和重跑旧提交。未在 GitHub 实跑。
- **关联**：`scripts/ci-changes.mjs::lastGreenCommit`、`.github/workflows/ci.yml`。
