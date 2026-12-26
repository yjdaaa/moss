use super::*;

pub(crate) const BENCH_DRY_RUN_REQUIRED_CODE: &str = "dry_run_required";
pub(crate) const BENCH_DRY_RUN_REQUIRED_MSG: &str =
    "空跑模式未开启或已到期，带 X-Moss-Bench: dryrun 的运动、出光或发送请求已拒绝（未向设备写入）";
pub(crate) const BENCH_READONLY_BLOCKED_CODE: &str = "bench_readonly_blocked";
pub(crate) const BENCH_READONLY_BLOCKED_MSG: &str =
    "只读测试标签（X-Moss-Bench: readonly）禁止执行运动、出光或发送操作（未向设备写入）";
pub(crate) const BENCH_TAG_INVALID_CODE: &str = "bench_tag_invalid";
pub(crate) const BENCH_TAG_INVALID_MSG: &str = "X-Moss-Bench 请求头无效（仅支持单个 readonly 或 dryrun），已拒绝运动、出光或发送操作（未向设备写入）";
pub(crate) const BENCH_APPROVAL_NOT_SUPPORTED_CODE: &str = "bench_approval_not_supported";
pub(crate) const BENCH_APPROVAL_NOT_SUPPORTED_MSG: &str =
    "带 X-Moss-Bench 测试标签的运动或发送请求不支持创建桌面审批，请关闭严格模式或在桌面端手动操作";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BenchMotionRejection {
    DryRunRequired,
    ReadonlyBlocked,
    TagInvalid,
    RunRequired,
    RunInvalid,
    RunExpired,
    RunRevoked,
    RunTarget,
}

impl BenchMotionRejection {
    pub(crate) const fn http_status(self) -> u16 {
        match self {
            Self::DryRunRequired
            | Self::ReadonlyBlocked
            | Self::RunRequired
            | Self::RunInvalid
            | Self::RunExpired
            | Self::RunRevoked
            | Self::RunTarget => 409,
            Self::TagInvalid => 400,
        }
    }

    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::DryRunRequired => BENCH_DRY_RUN_REQUIRED_CODE,
            Self::ReadonlyBlocked => BENCH_READONLY_BLOCKED_CODE,
            Self::TagInvalid => BENCH_TAG_INVALID_CODE,
            Self::RunRequired => "bench_run_required",
            Self::RunInvalid => "bench_run_invalid",
            Self::RunExpired => "bench_run_expired",
            Self::RunRevoked => "bench_run_revoked",
            Self::RunTarget => "bench_run_target_mismatch",
        }
    }

    pub(crate) fn from_code(code: &str) -> Option<Self> {
        [
            Self::DryRunRequired,
            Self::ReadonlyBlocked,
            Self::TagInvalid,
            Self::RunRequired,
            Self::RunInvalid,
            Self::RunExpired,
            Self::RunRevoked,
            Self::RunTarget,
        ]
        .into_iter()
        .find(|rejection| rejection.code() == code)
    }

    pub(crate) const fn message(self) -> &'static str {
        match self {
            Self::DryRunRequired => BENCH_DRY_RUN_REQUIRED_MSG,
            Self::ReadonlyBlocked => BENCH_READONLY_BLOCKED_MSG,
            Self::TagInvalid => BENCH_TAG_INVALID_MSG,
            Self::RunRequired => "请携带唯一有效的 X-Moss-Bench-Run 空跑授权",
            Self::RunInvalid => "空跑授权不存在或已被新一轮替代",
            Self::RunExpired => "空跑心跳已超时，请检查机器是否停稳",
            Self::RunRevoked => "本次空跑授权已作废",
            Self::RunTarget => "设备或作业不属于本次空跑",
        }
    }

    pub(crate) fn into_http_error(self) -> (u16, serde_json::Value) {
        (
            self.http_status(),
            failure(
                self.message(),
                Some(serde_json::json!({ "error_code": self.code() })),
            ),
        )
    }

    pub(crate) fn into_http_response(self) -> Vec<u8> {
        let (status, body) = self.into_http_error();
        http_json(status, body)
    }

    pub(crate) fn into_tool_result(self) -> laser_contracts::ToolCallResult {
        laser_contracts::ToolCallResult::with_detail(false, self.message(), self.code())
    }
}

/// `/api/safe-action` 中受 `X-Moss-Bench` 收紧门禁约束的动作：
/// 仅放行只读 `status`、急停 `emergency_stop`、软复位 `soft_reset`、暂停 `pause`、
/// 停止走边框 `stop_framing`、关激光 `laser_off` 以及不碰设备的 `dry_run=true` 计划预览；
/// 其余会运动、解锁、设原点、继续走边框或调节倍率的动作一律按需收紧（含未知动作，默认拒绝）。
pub(crate) fn is_bench_gated_safe_action(action: &str, plan_only_dry_run: bool) -> bool {
    if plan_only_dry_run {
        return false;
    }
    let norm = action.trim().to_ascii_lowercase();
    if norm.is_empty() {
        return false;
    }
    !matches!(
        norm.as_str(),
        "status" | "emergency_stop" | "soft_reset" | "pause" | "stop_framing" | "laser_off"
    )
}

/// 统一判定 HTTP 请求是否属于会让机器运动、出光或发送刀路/控制指令的入口（供 `X-Moss-Bench` 单一收紧判断点复用）。
/// 急停 `0x18`、软复位、停止/暂停、取消、关激光、只读 `status` 与纯预览生成一律返回 `false`。
pub(crate) fn is_bench_motion_or_send_request(
    method: &str,
    route: &str,
    body: &[u8],
    pre_parsed_body: Option<&serde_json::Value>,
) -> bool {
    if method != "POST" {
        return false;
    }
    match route {
        "/api/text-task/send"
        | "/api/material-lab/send"
        | "/api/device/framing"
        | "/api/device/pointer-fire"
        | "/api/device/link-check" => true,
        "/api/workflow" => {
            let parsed_owned;
            let parsed = match pre_parsed_body {
                Some(v) => Some(v),
                None => {
                    parsed_owned = serde_json::from_slice::<serde_json::Value>(body).ok();
                    parsed_owned.as_ref()
                }
            };
            let action = parsed
                .and_then(|v| v.get("action"))
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_ascii_lowercase());
            matches!(
                action.as_deref(),
                Some("confirm_send" | "send" | "resume" | "frame")
            )
        }
        "/api/safe-action" => {
            let parsed_owned;
            let parsed = match pre_parsed_body {
                Some(v) => Some(v),
                None => {
                    parsed_owned = serde_json::from_slice::<serde_json::Value>(body).ok();
                    parsed_owned.as_ref()
                }
            };
            let Some(obj) = parsed.and_then(|v| v.as_object()) else {
                return false;
            };
            let plan_only = obj.get("dry_run").and_then(|v| v.as_bool()) == Some(true);
            let Some(action) = obj.get("action").and_then(|v| v.as_str()) else {
                return false;
            };
            is_bench_gated_safe_action(action, plan_only)
        }
        _ => false,
    }
}

/// 建连并包裹 `DryRunTransport` 后复核：带 `X-Moss-Bench: dryrun` 时传输句柄必须已锁存空跑策略，
/// 带 `X-Moss-Bench: readonly` 或无效头时一律拒绝；防止“入口检查 → 建连”间隙空跑到期或被用户关闭。
pub(crate) fn verify_bench_transport_latched(
    bench_state: crate::process_trace::BenchHeaderState,
    runs: &crate::bench_run::BenchRuns,
    job: &std::sync::Arc<ActiveJob>,
    action: &str,
    control: bool,
) -> Result<(), BenchMotionRejection> {
    match bench_state {
        crate::process_trace::BenchHeaderState::Absent => Ok(()),
        crate::process_trace::BenchHeaderState::Invalid => Err(BenchMotionRejection::TagInvalid),
        crate::process_trace::BenchHeaderState::Valid(
            crate::process_trace::BenchTraceSource::Readonly,
        ) => Err(BenchMotionRejection::ReadonlyBlocked),
        crate::process_trace::BenchHeaderState::Valid(
            crate::process_trace::BenchTraceSource::Dryrun,
        ) => {
            if job.transport.is_dry_run_latched() {
                runs.bind(job, action, control)
            } else {
                Err(BenchMotionRejection::DryRunRequired)
            }
        }
    }
}

impl ApiService {
    /// 统一收紧判断：仅对携带 `X-Moss-Bench` 请求头的运动、出光或发送请求生效；
    /// 标签只收紧、绝不授予权限；不带标签直接放行；头无效/重复按 400 `bench_tag_invalid` 拒绝。
    pub(crate) fn check_bench_motion_allowed(
        &self,
        bench_state: crate::process_trace::BenchHeaderState,
    ) -> Result<(), BenchMotionRejection> {
        match bench_state {
            crate::process_trace::BenchHeaderState::Absent => Ok(()),
            crate::process_trace::BenchHeaderState::Invalid => {
                Err(BenchMotionRejection::TagInvalid)
            }
            crate::process_trace::BenchHeaderState::Valid(
                crate::process_trace::BenchTraceSource::Readonly,
            ) => Err(BenchMotionRejection::ReadonlyBlocked),
            crate::process_trace::BenchHeaderState::Valid(
                crate::process_trace::BenchTraceSource::Dryrun,
            ) => {
                if self.is_dry_run_active() {
                    if self
                        .uncertain_jobs
                        .lock()
                        .map_or(true, |jobs| !jobs.is_empty())
                    {
                        self.bench_runs.invalidate("stop_unconfirmed");
                    }
                    self.bench_runs.check(None)
                } else {
                    Err(BenchMotionRejection::DryRunRequired)
                }
            }
        }
    }

    /// 系统设置与 Jev 密钥查看/测试门禁：禁止语音、MCP 桥、网关与局域网会话调用；桌面会话启用后仅允许受信任桌面端调用。
    pub(crate) fn require_operator_settings_access(
        &self,
        ctx: &laser_contracts::CallerContext,
    ) -> Option<Vec<u8>> {
        if matches!(
            ctx,
            laser_contracts::CallerContext::Voice { .. }
                | laser_contracts::CallerContext::McpBridge
                | laser_contracts::CallerContext::Approval { .. }
                | laser_contracts::CallerContext::Gateway { .. }
                | laser_contracts::CallerContext::Lan { .. }
        ) || (self.desktop_session.get().is_some()
            && !matches!(ctx, laser_contracts::CallerContext::Desktop))
        {
            return Some(http_json(
                403,
                failure(
                    "该设置只能在 MOSS 桌面端操作",
                    Some(serde_json::json!({"error_code": "desktop_session_required"})),
                ),
            ));
        }
        None
    }
}

/// 浏览器来源白名单（技术书 §6.5）：Tauri 2 内嵌页。
const TAURI_ORIGINS: [&str; 2] = ["http://tauri.localhost", "tauri://localhost"];
/// 前端开发 / 预览端口（`frontend/package.json` 的 5177、5178，Vite 默认 5173）；仅 debug 构建的回环请求允许。
const DEV_LOOPBACK_ORIGINS: [&str; 6] = [
    "http://127.0.0.1:5173",
    "http://localhost:5173",
    "http://127.0.0.1:5177",
    "http://localhost:5177",
    "http://127.0.0.1:5178",
    "http://localhost:5178",
];
/// 判断浏览器 `Origin` 是否允许跨源访问。精确匹配 scheme + host + port，不做前缀或大小写归一。
///
/// 允许：Tauri 内嵌页；与请求 `Host` 同源（MOSS 自己提供的页面，含局域网访问）；
/// debug 构建下回环请求的前端开发端口；`extra`（`MOSS_ALLOWED_ORIGINS`）。
pub fn is_allowed_origin(
    origin: &str,
    host_header: Option<&str>,
    loopback: bool,
    extra: &[String],
) -> bool {
    is_allowed_origin_with_dev(origin, host_header, loopback, extra, cfg!(debug_assertions))
}

pub(crate) fn is_allowed_origin_with_dev(
    origin: &str,
    host_header: Option<&str>,
    loopback: bool,
    extra: &[String],
    allow_dev_loopback: bool,
) -> bool {
    if origin.is_empty() || origin != origin.trim() || origin == "null" {
        return false;
    }
    if TAURI_ORIGINS.contains(&origin) {
        return true;
    }
    if allow_dev_loopback && loopback && DEV_LOOPBACK_ORIGINS.contains(&origin) {
        return true;
    }
    if extra.iter().any(|item| item == origin) {
        return true;
    }
    if let Some(host) = host_header.map(str::trim).filter(|host| !host.is_empty())
        && origin
            .strip_prefix("http://")
            .or_else(|| origin.strip_prefix("https://"))
            .is_some_and(|rest| rest == host)
    {
        return true;
    }
    false
}

/// 回环连接的 `Host` 白名单（防 DNS 重绑定，技术书 §6.5）。
///
/// 允许：IPv4 / 方括号 IPv6 字面量、`localhost`（不区分大小写），以及 `extra_origins`
/// （`MOSS_ALLOWED_ORIGINS`）里出现的主机名。端口可有可无，但必须是合法 `u16` 十进制数字。
/// 只对回环连接生效：非回环连接本来就要 Bearer 鉴权，局域网主机名访问不受影响。
pub fn is_allowed_loopback_host(host: &str, extra_origins: &[String]) -> bool {
    let Some(name) = moss_ai_protocol::ssrf::host_name_without_port(host.trim()) else {
        return false;
    };
    if name.eq_ignore_ascii_case("localhost") || name.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    if let Some(inner) = name
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    {
        return inner.parse::<std::net::Ipv6Addr>().is_ok();
    }
    extra_origins.iter().any(|origin| {
        origin
            .split_once("://")
            .and_then(|(_, rest)| moss_ai_protocol::ssrf::host_name_without_port(rest))
            .is_some_and(|extra| extra.eq_ignore_ascii_case(name))
    })
}

/// 局域网（手机）连接不允许的“参考数据”写操作（技术书 §9.8）：材料库增删改与导入、校准单元格存为推荐参数、系统设置、
/// Jev 密钥测试。雕刻机操作（连接、预览、发送、走边框、急停、安全动作）与只读查询不受影响。
pub fn is_reference_data_write(method: &str, route: &str, body: &[u8]) -> bool {
    if method != "POST" {
        return false;
    }
    match route {
        // select-cell 会把校准单元格保存为材料推荐参数
        // time-calibration 只有清除（reset）一种写操作（r40）
        // machines 写入（设置激光器类型）属于参考数据修改
        "/api/settings"
        // 完整过程记录的状态（含本机目录）与清空（n105）
        | "/api/process-trace"
        | "/api/jev/test"
        | "/api/material-lab/select-cell"
        | "/api/time-calibration"
        | "/api/machines"
        // 雕刻路线全局开关（r45）与文字对刀起点（r48）、画板状态持久化（#24）
        | "/api/engrave-route"
        | "/api/text-origin"
        | "/api/draw/state"
        // 局域网 MJPEG 摄像头配置与推流控制（r118）：仅桌面主窗口可写，局域网设备严禁修改
        | "/api/camera/mjpeg/settings"
        | "/api/camera/mjpeg/session"
        | "/api/camera/mjpeg/stop"
        | "/api/camera/mjpeg/stream" => true,
        "/api/material-lab/manage" => {
            let action = serde_json::from_slice::<serde_json::Value>(body)
                .ok()
                .and_then(|value| {
                    value
                        .get("action")
                        .and_then(|a| a.as_str())
                        .map(str::to_owned)
                });
            // 只有导出是只读；解析失败或缺 action 一律按写入拒绝
            action.as_deref() != Some("export")
        }
        _ => false,
    }
}

/// 本机用于局域网通信的 IPv4 地址：对外“连接”一个 UDP 套接字（不发送任何数据包）后读本地地址。
/// 没有网络或只有回环时返回空。
pub(crate) fn primary_lan_ipv4() -> Option<std::net::Ipv4Addr> {
    let is_usable_lan_v4 = |ip: std::net::Ipv4Addr| -> bool {
        if ip.is_loopback() || ip.is_unspecified() || ip.is_link_local() || ip.is_broadcast() {
            return false;
        }
        let o = ip.octets();
        // 排除 198.18.0.0/15 (Clash/Sing-box TUN) 与 100.64.0.0/10 (Tailscale CGNAT)
        !(o[0] == 198 && (o[1] == 18 || o[1] == 19)) && !(o[0] == 100 && (o[1] & 0xc0) == 64)
    };
    for probe in [
        "192.0.2.1:9",
        "10.255.255.254:9",
        "192.168.1.1:9",
        "172.16.0.1:9",
    ] {
        if let Ok(socket) = std::net::UdpSocket::bind("0.0.0.0:0")
            && socket.connect(probe).is_ok()
            && let Ok(addr) = socket.local_addr()
            && let std::net::IpAddr::V4(ip) = addr.ip()
            && is_usable_lan_v4(ip)
        {
            return Some(ip);
        }
    }
    None
}

/// 构造调用方上下文：进程内调用方显式给出的优先；否则回环 → `Loopback`，局域网配对 → `Lan`。
pub(crate) fn caller_context_for(
    ctx_override: Option<laser_contracts::CallerContext>,
    loopback: bool,
    pairing_id: Option<String>,
) -> laser_contracts::CallerContext {
    if let Some(ctx) = ctx_override {
        return ctx;
    }
    match (loopback, pairing_id) {
        (false, Some(pairing_id)) => laser_contracts::CallerContext::Lan { pairing_id },
        // 非回环且未鉴权只可能访问公开 GET 路由，不触发任何需要身份的动作
        (false, None) => laser_contracts::CallerContext::Lan {
            pairing_id: String::new(),
        },
        (true, _) => laser_contracts::CallerContext::Loopback,
    }
}

/// 请求体里的身份类字段一律删除（技术书 §6.4 规则 1，验收 A-36）：身份只由入口构造，不能自报。
const IDENTITY_FIELDS: [&str; 6] = [
    "caller_context",
    "caller",
    "_caller",
    "desktop_session",
    "approval_id",
    "gateway_session",
];

pub(crate) fn strip_identity_fields(object: &mut serde_json::Map<String, serde_json::Value>) {
    for key in IDENTITY_FIELDS {
        object.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::is_allowed_loopback_host;

    #[test]
    fn loopback_host_enforces_u16_port_and_preserves_ipv6_brackets() {
        let none: Vec<String> = Vec::new();
        assert!(is_allowed_loopback_host("localhost:65535", &none));
        assert!(is_allowed_loopback_host("[::1]:9666", &none));
        assert!(is_allowed_loopback_host("[2001:db8::1]:9666", &none));
        assert!(is_allowed_loopback_host("192.0.2.10:9666", &none));

        for bad in [
            "localhost:65536",
            "localhost:99999",
            "127.0.0.1:+80",
            "[::1]:99999",
            "[localhost]",
            "[127.0.0.1]",
            "[evil]:9666",
        ] {
            assert!(!is_allowed_loopback_host(bad, &none), "{bad:?}");
        }

        let extra = vec!["http://evil:8080".to_owned()];
        assert!(is_allowed_loopback_host("evil:9666", &extra));
        assert!(!is_allowed_loopback_host("[evil]:9666", &extra));
        assert!(!is_allowed_loopback_host("evil:99999", &extra));
    }
}
