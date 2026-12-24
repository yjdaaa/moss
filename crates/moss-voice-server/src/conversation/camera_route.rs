//! 语音多源摄像头选源纯函数状态机与本轮单拍原子闩锁（n235）。
//!
//! 规则：
//! - 每次调用在当刻重新计算可用源集合 `A`（小智自带 / 局域网 / 仅外置 USB，绝不含电脑内置摄像头）；
//! - 同一轮对话至多触发一次实际采集（[`CameraTurnLatch`] 原子一次性消费，失败不恢复）；
//! - 模型显式点名 `source`：在 `A` 中则拍（成功后写本会话 `sticky`），不在 `A` 中直接口头说明原因，绝不换源；
//! - 模型传 `auto`：优先仍可用的会话 `sticky`；否则看 `default_source`：
//!   - 明确指定某源且在 `A` 中则拍；不在 `A` 中时默认（`auto_fallback_unavailable == false`）一律口头反问并列出 `A`，
//!     仅当用户开启高级开关 `auto_fallback_unavailable == true` 且配置了 `priority_order` 时才在选源阶段跳过不可用源并前置提示；
//!   - `Ask`：`A.len() == 0` 报无可用源，`A.len() == 1` 唯一源直拍，`A.len() >= 2` 口头列出 `A` 询问（不消费闩锁）；
//! - 选定目标后采集或识图失败一律 `ToolOutcome::Speak` 如实汇报，绝不换源重试。

use std::sync::atomic::{AtomicU8, Ordering};

/// 语音看图支持的三类摄像头来源（绝不含电脑内置摄像头）。
/// 注：`moss-voice-server` 正式 `[dependencies]` 不依赖 `moss-voice`（仅测试依赖），
/// 与 `PersonaConfig` 相同保留独立运行态枚举，由宿主从 `moss_voice::settings::BuiltinVoiceCameras` 投影。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraSource {
    Xiaozhi,
    Lan,
    Usb,
}

impl CameraSource {
    pub const ALL: [Self; 3] = [Self::Xiaozhi, Self::Lan, Self::Usb];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Xiaozhi => "xiaozhi",
            Self::Lan => "lan",
            Self::Usb => "usb",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "xiaozhi" => Some(Self::Xiaozhi),
            "lan" => Some(Self::Lan),
            "usb" => Some(Self::Usb),
            _ => None,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Xiaozhi => "小智自带摄像头",
            Self::Lan => "局域网摄像头",
            Self::Usb => "外置 USB 摄像头",
        }
    }

    const fn to_u8(self) -> u8 {
        match self {
            Self::Xiaozhi => 1,
            Self::Lan => 2,
            Self::Usb => 3,
        }
    }

    const fn from_u8(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Xiaozhi),
            2 => Some(Self::Lan),
            3 => Some(Self::Usb),
            _ => None,
        }
    }
}

/// 大模型调用 `camera_look_tool` 时传入的 `source` 参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraSourceRequest {
    Auto,
    Explicit(CameraSource),
}

impl CameraSourceRequest {
    pub fn parse(raw: Option<&str>) -> Result<Self, String> {
        let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(Self::Auto);
        };
        if text.eq_ignore_ascii_case("auto") {
            return Ok(Self::Auto);
        }
        CameraSource::parse(text)
            .map(Self::Explicit)
            .ok_or_else(|| {
                "不支持的摄像头来源，请指定 auto、xiaozhi（小智自带）、lan（局域网）或 usb（外置 USB 摄像头）"
                    .to_owned()
            })
    }
}

/// 多源默认选择策略。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum CameraDefaultSource {
    #[default]
    Ask,
    Xiaozhi,
    Lan,
    Usb,
}

impl CameraDefaultSource {
    pub fn as_source(self) -> Option<CameraSource> {
        match self {
            Self::Ask => None,
            Self::Xiaozhi => Some(CameraSource::Xiaozhi),
            Self::Lan => Some(CameraSource::Lan),
            Self::Usb => Some(CameraSource::Usb),
        }
    }
}

/// 调用当刻实时重算的可用摄像头集合 `A` 及各源不可用说明（不含 URL/IP/凭据/USB 硬件 ID）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CameraAvailability {
    pub xiaozhi: bool,
    pub lan: bool,
    pub usb: bool,
    pub xiaozhi_reason: Option<String>,
    pub lan_reason: Option<String>,
    pub usb_reason: Option<String>,
}

impl CameraAvailability {
    pub fn contains(&self, source: CameraSource) -> bool {
        match source {
            CameraSource::Xiaozhi => self.xiaozhi,
            CameraSource::Lan => self.lan,
            CameraSource::Usb => self.usb,
        }
    }

    pub fn list(&self) -> Vec<CameraSource> {
        CameraSource::ALL
            .into_iter()
            .filter(|&src| self.contains(src))
            .collect()
    }

    pub fn len(&self) -> usize {
        usize::from(self.xiaozhi) + usize::from(self.lan) + usize::from(self.usb)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn reason_for(&self, source: CameraSource) -> &str {
        let custom = match source {
            CameraSource::Xiaozhi => self.xiaozhi_reason.as_deref(),
            CameraSource::Lan => self.lan_reason.as_deref(),
            CameraSource::Usb => self.usb_reason.as_deref(),
        };
        if let Some(reason) = custom.map(str::trim).filter(|s| !s.is_empty()) {
            return reason;
        }
        match source {
            CameraSource::Xiaozhi => "当前这台小智设备未上报摄像头功能",
            CameraSource::Lan => "局域网摄像头未开启或尚未在电脑 MOSS 配置好地址",
            CameraSource::Usb => {
                "外置 USB 摄像头未开启，或尚未在电脑 MOSS 选定可用的外置 USB 摄像头（不会调用电脑内置摄像头）"
            }
        }
    }
}

/// 多源路由设置投影（与 `BuiltinVoiceCameras` 选源字段一一对应）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CameraRoutePolicy {
    pub default_source: CameraDefaultSource,
    pub auto_fallback_unavailable: bool,
    pub priority_order: Vec<CameraSource>,
}

/// 纯函数选源结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CameraRouteDecision {
    /// 选中具体摄像头准备采集。
    Capture {
        source: CameraSource,
        /// 仅当本轮是用户显式点名（`Explicit`）时为 `true`；采集与识图成功后写入本会话 `sticky`。
        record_sticky: bool,
        /// 仅当开启 `auto_fallback_unavailable` 且默认源不可用而改选其他可用源时非空，
        /// 须在返回说明前置“默认<X>当前不可用，本次使用<Y>”。
        fallback_notice: Option<String>,
    },
    /// 直接口头回应用户，不触发采集、不消费 `CameraTurnLatch`。
    Speak { code: &'static str, message: String },
}

fn join_source_labels(sources: &[CameraSource]) -> String {
    sources
        .iter()
        .map(|s| s.label_zh())
        .collect::<Vec<_>>()
        .join("、")
}

/// 纯函数选源状态机（不做任何弹窗或 I/O，完整遵循 n235 规则）。
pub fn resolve_camera_source(
    request: CameraSourceRequest,
    available: &CameraAvailability,
    sticky: Option<CameraSource>,
    policy: &CameraRoutePolicy,
) -> CameraRouteDecision {
    // 1. 用户显式点名：在 A 中则拍；不在 A 中直接说明原因，绝不换源。
    if let CameraSourceRequest::Explicit(target) = request {
        if available.contains(target) {
            return CameraRouteDecision::Capture {
                source: target,
                record_sticky: true,
                fallback_notice: None,
            };
        }
        return CameraRouteDecision::Speak {
            code: "camera_source_unavailable",
            message: format!(
                "{}当前不可用：{}。",
                target.label_zh(),
                available.reason_for(target)
            ),
        };
    }

    // 2. 用户未点名（auto）
    let avail_list = available.list();
    if avail_list.is_empty() {
        let message = match policy.default_source.as_source() {
            Some(def) => format!(
                "默认{}当前不可用（{}），而且现在没有其他可用摄像头。请在电脑 MOSS 的摄像头页面，允许小智使用局域网摄像头或外置 USB 摄像头（不会用电脑内置摄像头）。",
                def.label_zh(),
                available.reason_for(def)
            ),
            None => "当前没有可用的摄像头。这台小智没有带摄像头，请在电脑 MOSS 的摄像头页面，允许小智使用局域网摄像头或外置 USB 摄像头（不会用电脑内置摄像头）。"
                .to_owned(),
        };
        return CameraRouteDecision::Speak {
            code: "camera_none_available",
            message,
        };
    }

    // 2a. 若本会话记忆过用户此前点名成功选过的源 sticky 且仍在 A 中 → 沿用 sticky
    if let Some(prev) = sticky
        && available.contains(prev)
    {
        return CameraRouteDecision::Capture {
            source: prev,
            record_sticky: false,
            fallback_notice: None,
        };
    }

    // 2b. 看设置 default_source
    if let Some(def) = policy.default_source.as_source() {
        if available.contains(def) {
            return CameraRouteDecision::Capture {
                source: def,
                record_sticky: false,
                fallback_notice: None,
            };
        }
        // 默认源不在 A 中：仅当用户主动开启高级开关 auto_fallback_unavailable 且配置了 priority_order 时才改选首个可用源
        if policy.auto_fallback_unavailable
            && !policy.priority_order.is_empty()
            && let Some(&chosen) = policy
                .priority_order
                .iter()
                .find(|&&cand| available.contains(cand))
        {
            return CameraRouteDecision::Capture {
                source: chosen,
                record_sticky: false,
                fallback_notice: Some(format!(
                    "默认{}当前不可用，本次使用{}",
                    def.label_zh(),
                    chosen.label_zh()
                )),
            };
        }
        let labels = join_source_labels(&avail_list);
        let prompt_tail = if avail_list.len() == 1 {
            format!("当前可用的是{labels}，请问这次要改用它吗？")
        } else {
            format!("当前可用的有：{labels}，请问这次要用哪一个？")
        };
        return CameraRouteDecision::Speak {
            code: "camera_default_unavailable",
            message: format!(
                "默认{}当前不可用（{}）。{prompt_tail}",
                def.label_zh(),
                available.reason_for(def)
            ),
        };
    }

    // 2c. default_source == Ask：单可用源直拍；多源口头列出询问（不消费 CameraTurnLatch）
    if avail_list.len() == 1 {
        return CameraRouteDecision::Capture {
            source: avail_list[0],
            record_sticky: false,
            fallback_notice: None,
        };
    }
    let labels = join_source_labels(&avail_list);
    CameraRouteDecision::Speak {
        code: "camera_ask_source",
        message: format!(
            "当前有 {} 个摄像头可用：{labels}，请问要看哪一个？",
            avail_list.len()
        ),
    }
}

const LATCH_OPEN: u8 = 0;

/// 单轮拍照原子一次性闩锁（n235）：
/// - 同一轮对话内一旦认领过某摄像头采集，即永久置位，**失败不恢复**；
/// - 防止模型在同一轮内并行调多个摄像头，或在采集/识图失败后自动换源重试。
#[derive(Debug, Default)]
pub struct CameraTurnLatch(AtomicU8);

impl CameraTurnLatch {
    pub fn new() -> Self {
        Self(AtomicU8::new(LATCH_OPEN))
    }

    /// 原子一次性认领本轮采集额度；已被认领时返回 `Err(首次认领的源)`。
    pub fn try_claim(&self, source: CameraSource) -> Result<(), Option<CameraSource>> {
        match self.0.compare_exchange(
            LATCH_OPEN,
            source.to_u8(),
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => Ok(()),
            Err(prev) => Err(CameraSource::from_u8(prev)),
        }
    }

    pub fn is_claimed(&self) -> bool {
        self.0.load(Ordering::Acquire) != LATCH_OPEN
    }

    pub fn claimed_source(&self) -> Option<CameraSource> {
        CameraSource::from_u8(self.0.load(Ordering::Acquire))
    }
}

/// 同轮重复拍照/换源被 [`CameraTurnLatch`] 拦截时的错误码与口头提示。
pub const CAMERA_SOURCE_SWITCH_BLOCKED_CODE: &str = "camera_source_switch_blocked";

pub fn camera_source_switch_blocked_message(previous: Option<CameraSource>) -> String {
    match previous {
        Some(src) => format!(
            "本轮已经尝试过用{}拍照，不会在同一轮自动切换其他摄像头，如需改用别的摄像头请下一句直接告诉我。",
            src.label_zh()
        ),
        None => "本轮已经尝试过拍照，不会在同一轮自动切换其他摄像头，如需改用别的摄像头请下一句直接告诉我。"
            .to_owned(),
    }
}

/// 会话级 `sticky` 摄像头记忆（纯内存原子存储；断连/新会话/重启自动清空，绝不写回持久化设置）。
#[derive(Debug, Default)]
pub struct SessionCameraSticky(AtomicU8);

impl SessionCameraSticky {
    pub fn new() -> Self {
        Self(AtomicU8::new(0))
    }

    pub fn get(&self) -> Option<CameraSource> {
        CameraSource::from_u8(self.0.load(Ordering::Acquire))
    }

    pub fn set(&self, source: CameraSource) {
        self.0.store(source.to_u8(), Ordering::Release);
    }

    pub fn clear(&self) {
        self.0.store(0, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn avail(xiaozhi: bool, lan: bool, usb: bool) -> CameraAvailability {
        CameraAvailability {
            xiaozhi,
            lan,
            usb,
            ..CameraAvailability::default()
        }
    }

    #[test]
    fn explicit_source_captures_and_records_sticky_when_available() {
        let a = avail(true, true, true);
        let policy = CameraRoutePolicy::default();
        for src in CameraSource::ALL {
            assert_eq!(
                resolve_camera_source(CameraSourceRequest::Explicit(src), &a, None, &policy),
                CameraRouteDecision::Capture {
                    source: src,
                    record_sticky: true,
                    fallback_notice: None,
                }
            );
        }
    }

    #[test]
    fn explicit_source_never_falls_back_even_when_auto_fallback_enabled() {
        let a = CameraAvailability {
            xiaozhi: true,
            lan: true,
            usb: false,
            usb_reason: Some("选定的外置 USB 摄像头未连接".into()),
            ..CameraAvailability::default()
        };
        let policy = CameraRoutePolicy {
            default_source: CameraDefaultSource::Usb,
            auto_fallback_unavailable: true,
            priority_order: vec![CameraSource::Usb, CameraSource::Lan, CameraSource::Xiaozhi],
        };
        let decision = resolve_camera_source(
            CameraSourceRequest::Explicit(CameraSource::Usb),
            &a,
            Some(CameraSource::Lan),
            &policy,
        );
        match decision {
            CameraRouteDecision::Speak { code, message } => {
                assert_eq!(code, "camera_source_unavailable");
                assert!(message.contains("外置 USB 摄像头"));
                assert!(message.contains("未连接"));
                assert!(!message.contains("电脑内置"));
            }
            other => panic!("用户显式点名不可用源绝不能换源，实际：{other:?}"),
        }
    }

    #[test]
    fn auto_uses_sticky_when_still_available_and_falls_through_when_gone() {
        let a = avail(true, false, true);
        let policy = CameraRoutePolicy {
            default_source: CameraDefaultSource::Ask,
            ..CameraRoutePolicy::default()
        };
        assert_eq!(
            resolve_camera_source(
                CameraSourceRequest::Auto,
                &a,
                Some(CameraSource::Usb),
                &policy
            ),
            CameraRouteDecision::Capture {
                source: CameraSource::Usb,
                record_sticky: false,
                fallback_notice: None,
            }
        );

        // sticky 源（lan）离线后，回落到 Ask 策略：剩余 2 个可用源应口头询问
        let decision = resolve_camera_source(
            CameraSourceRequest::Auto,
            &a,
            Some(CameraSource::Lan),
            &policy,
        );
        match decision {
            CameraRouteDecision::Speak { code, message } => {
                assert_eq!(code, "camera_ask_source");
                assert!(message.contains("小智自带摄像头"));
                assert!(message.contains("外置 USB 摄像头"));
            }
            other => panic!("sticky 失效且剩余多源时应口头询问，实际：{other:?}"),
        }
    }

    #[test]
    fn auto_ask_zero_one_and_multi_available_matrix() {
        let policy = CameraRoutePolicy {
            default_source: CameraDefaultSource::Ask,
            ..CameraRoutePolicy::default()
        };
        // 0 可用源 -> Speak 报无可用源且提及外置 USB（不引导内置摄像头）
        match resolve_camera_source(
            CameraSourceRequest::Auto,
            &avail(false, false, false),
            None,
            &policy,
        ) {
            CameraRouteDecision::Speak { code, message } => {
                assert_eq!(code, "camera_none_available");
                assert!(message.contains("外置 USB 摄像头"));
                assert!(message.contains("不会用电脑内置摄像头"));
                assert!(
                    message.contains("摄像头页面"),
                    "要说清去哪里打开：{message}"
                );
            }
            other => panic!("expected Speak, got {other:?}"),
        }
        // 1 可用源 -> 唯一可用源不问直接拍
        for (a, expected) in [
            (avail(true, false, false), CameraSource::Xiaozhi),
            (avail(false, true, false), CameraSource::Lan),
            (avail(false, false, true), CameraSource::Usb),
        ] {
            assert_eq!(
                resolve_camera_source(CameraSourceRequest::Auto, &a, None, &policy),
                CameraRouteDecision::Capture {
                    source: expected,
                    record_sticky: false,
                    fallback_notice: None,
                }
            );
        }
        // 2 / 3 可用源 -> 口头询问并列出所有可用源
        match resolve_camera_source(
            CameraSourceRequest::Auto,
            &avail(true, true, true),
            None,
            &policy,
        ) {
            CameraRouteDecision::Speak { code, message } => {
                assert_eq!(code, "camera_ask_source");
                assert!(message.contains("3 个摄像头"));
                assert!(message.contains("小智自带摄像头"));
                assert!(message.contains("局域网摄像头"));
                assert!(message.contains("外置 USB 摄像头"));
            }
            other => panic!("expected Speak ask, got {other:?}"),
        }
    }

    #[test]
    fn default_source_unavailable_asks_by_default_and_never_auto_switches_even_with_single_other_source()
     {
        let a = avail(true, false, false);
        let policy = CameraRoutePolicy {
            default_source: CameraDefaultSource::Usb,
            auto_fallback_unavailable: false,
            priority_order: vec![CameraSource::Usb, CameraSource::Xiaozhi],
        };
        match resolve_camera_source(CameraSourceRequest::Auto, &a, None, &policy) {
            CameraRouteDecision::Speak { code, message } => {
                assert_eq!(code, "camera_default_unavailable");
                assert!(message.contains("外置 USB 摄像头"));
                assert!(message.contains("小智自带摄像头"));
            }
            other => panic!("默认模式禁止擅自换源，实际：{other:?}"),
        }
    }

    #[test]
    fn default_source_unavailable_with_advanced_fallback_and_priority_switches_with_explicit_notice()
     {
        let a = avail(true, true, false);
        let policy = CameraRoutePolicy {
            default_source: CameraDefaultSource::Usb,
            auto_fallback_unavailable: true,
            priority_order: vec![CameraSource::Usb, CameraSource::Lan, CameraSource::Xiaozhi],
        };
        assert_eq!(
            resolve_camera_source(CameraSourceRequest::Auto, &a, None, &policy),
            CameraRouteDecision::Capture {
                source: CameraSource::Lan,
                record_sticky: false,
                fallback_notice: Some("默认外置 USB 摄像头当前不可用，本次使用局域网摄像头".into()),
            }
        );

        // 开启开关但未配置 priority_order：仍不擅自换源，回落口头询问
        let empty_prio = CameraRoutePolicy {
            default_source: CameraDefaultSource::Usb,
            auto_fallback_unavailable: true,
            priority_order: Vec::new(),
        };
        assert!(matches!(
            resolve_camera_source(CameraSourceRequest::Auto, &a, None, &empty_prio),
            CameraRouteDecision::Speak {
                code: "camera_default_unavailable",
                ..
            }
        ));
    }

    #[test]
    fn camera_turn_latch_is_atomic_one_shot_and_never_resets() {
        let latch = CameraTurnLatch::new();
        assert!(!latch.is_claimed());
        assert_eq!(latch.claimed_source(), None);
        assert_eq!(latch.try_claim(CameraSource::Usb), Ok(()));
        assert!(latch.is_claimed());
        assert_eq!(latch.claimed_source(), Some(CameraSource::Usb));
        // 同轮第二次再调同源或换源均被拒绝并报告首次源
        assert_eq!(
            latch.try_claim(CameraSource::Lan),
            Err(Some(CameraSource::Usb))
        );
        assert_eq!(
            latch.try_claim(CameraSource::Usb),
            Err(Some(CameraSource::Usb))
        );
        let msg = camera_source_switch_blocked_message(latch.claimed_source());
        assert!(msg.contains("外置 USB 摄像头") && msg.contains("不会在同一轮自动切换"));
    }

    #[test]
    fn session_camera_sticky_clears_cleanly() {
        let sticky = SessionCameraSticky::new();
        assert_eq!(sticky.get(), None);
        sticky.set(CameraSource::Lan);
        assert_eq!(sticky.get(), Some(CameraSource::Lan));
        sticky.clear();
        assert_eq!(sticky.get(), None);
    }

    #[test]
    fn camera_source_request_parse_rejects_unknown_values() {
        assert_eq!(
            CameraSourceRequest::parse(None),
            Ok(CameraSourceRequest::Auto)
        );
        assert_eq!(
            CameraSourceRequest::parse(Some("")),
            Ok(CameraSourceRequest::Auto)
        );
        assert_eq!(
            CameraSourceRequest::parse(Some("auto")),
            Ok(CameraSourceRequest::Auto)
        );
        assert_eq!(
            CameraSourceRequest::parse(Some("USB")),
            Ok(CameraSourceRequest::Explicit(CameraSource::Usb))
        );
        assert!(CameraSourceRequest::parse(Some("builtin")).is_err());
        assert!(CameraSourceRequest::parse(Some("webcam")).is_err());
    }
}
