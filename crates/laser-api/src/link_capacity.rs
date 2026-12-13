//! 通信上限实测（融合技术书 r108，2026-12-13）：照片抖动刀路每个像素段都是一行 G-code，串口或 Wi-Fi
//! 送不过来时机器会走走停停，停顿处容易烧深。
//!
//! - 测法（不运动、不出光）：经短作业执行器连发 [`PROBE_LINES`] 行 [`PROBE_LINE`]（停顿 0 秒；项目已用
//!   `G4 P0` 做缓冲区同步），按“行数 / 用时”得出每秒能送多少行。测试行用补零补到与抖动刀路平均行长
//!   （[`RASTER_LINE_BYTES`]，含换行）相同：控制器接收缓冲区按字节记账，行太短会让同时在途的行数偏多，
//!   在 Wi-Fi 这类按往返延迟受限的连接上把每秒行数测高。串口另按波特率折算上限，两者取小。
//!   8 位 GRBL 的瓶颈可能在主板规划，这种测法会估高，精确体检（不出光小范围实走）另做。
//! - 存在运行目录 `settings.json` 的 `laser_link_capacity`：`{目标: {lines_per_sec, ...}}`，目标与工时
//!   自校准相同（连接描述：串口 `端口@波特率` / 网络 `主机:端口`），最多 [`MAX_TARGETS`] 台。
//! - 生成图片位图刀路时，需要的每秒行数超过上限的 [`SAFETY_RATIO`] 就给出提示与建议速度，**不改动**
//!   本次速度（与 r66“超过固件最大速度只提示”同口径）。
use super::*;

pub(crate) const SETTINGS_KEY: &str = "laser_link_capacity";
/// 后端注入生成请求的内部字段（行 / 秒），客户端带来的同名字段会被丢弃。
pub(crate) const INTERNAL_KEY: &str = "_link_lines_per_sec";
/// 一次测量发多少行。
pub(crate) const PROBE_LINES: usize = 300;
/// 抖动照片刀路平均每行字节数（含换行）：测试行按它补长，串口按它折算上限。
pub(crate) const RASTER_LINE_BYTES: f64 = 16.0;
/// 测试行：停顿 0 秒（GRBL / FluidNC 读数时多余的小数位不影响取值），15 个字符加换行 = 16 字节。
pub(crate) const PROBE_LINE: &str = "G4 P0.000000000";
/// 只用上限的这一比例，留出余量。
pub(crate) const SAFETY_RATIO: f64 = 0.85;
pub(crate) const MAX_TARGETS: usize = 8;
/// 建议速度不低于此值（mm/min）。
const MIN_SUGGESTED_FEED: f64 = 100.0;

/// 串口按波特率能送的抖动刀路行数上限（每字节 10 位：起始 + 8 数据 + 停止）。
pub(crate) fn serial_lines_limit(baud: u32) -> f64 {
    f64::from(baud) / 10.0 / RASTER_LINE_BYTES
}

/// 实测行数 / 秒与串口字节上限取小；网络连接没有字节上限。
pub(crate) fn effective_lines_per_sec(measured: f64, serial_baud: Option<u32>) -> f64 {
    match serial_baud {
        Some(baud) if baud > 0 => measured.min(serial_lines_limit(baud)),
        _ => measured,
    }
}

/// 0.1 mm 行距的抖动照片在最坏情况（每个像素都是一段）下不会走走停停的速度上限（mm/min），给界面做参考。
pub(crate) fn photo_feed_hint(lines_per_sec: f64, pixel_mm: f64) -> f64 {
    (lines_per_sec * SAFETY_RATIO * pixel_mm * 60.0 / 10.0).floor() * 10.0
}

/// 这份刀路按当前速度需要每秒送多少行、建议降到多少。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LinkAdvice {
    pub needed_lines_per_sec: f64,
    pub suggested_feed: f64,
}

/// 需要的每秒行数（总行数 / 预估用时）超过上限的 [`SAFETY_RATIO`] 时返回建议；否则 `None`。
/// 预估用时大体随速度反比变化，建议速度按比例缩小并向下取整到 10。
pub(crate) fn link_feed_advice(
    feed: f64,
    gcode_lines: usize,
    estimated_seconds: f64,
    lines_per_sec: f64,
) -> Option<LinkAdvice> {
    if !(feed.is_finite() && feed > 0.0)
        || !(estimated_seconds.is_finite() && estimated_seconds > 0.0)
        || !(lines_per_sec.is_finite() && lines_per_sec > 0.0)
        || gcode_lines == 0
    {
        return None;
    }
    let needed = gcode_lines as f64 / estimated_seconds;
    let budget = lines_per_sec * SAFETY_RATIO;
    if needed <= budget {
        return None;
    }
    let suggested = ((feed * budget / needed) / 10.0).floor() * 10.0;
    Some(LinkAdvice {
        needed_lines_per_sec: needed,
        suggested_feed: suggested.max(MIN_SUGGESTED_FEED),
    })
}

/// 提示文案（直接给人看；建议速度另在 `artifacts.link_feed_limit` 结构化返回）。
pub(crate) fn link_rate_warning(feed: f64, lines_per_sec: f64, advice: LinkAdvice) -> String {
    format!(
        "这台机器实测每秒约能送 {:.0} 行，这张图按 {:.0} mm/min 雕刻每秒要送约 {:.0} 行，\
         会走走停停、停顿处可能烧深；建议把速度降到 {:.0} mm/min 以下",
        lines_per_sec, feed, advice.needed_lines_per_sec, advice.suggested_feed
    )
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 记一次测量结果（就地修改设置映射），超过 [`MAX_TARGETS`] 台时去掉最久没测的。
pub(crate) fn record(
    settings: &mut serde_json::Map<String, serde_json::Value>,
    target: &str,
    entry: serde_json::Value,
) {
    let mut store = settings
        .get(SETTINGS_KEY)
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    store.insert(target.to_owned(), entry);
    while store.len() > MAX_TARGETS {
        let oldest = store
            .iter()
            .filter(|(key, _)| key.as_str() != target)
            .min_by_key(|(_, v)| v.get("measured_at").and_then(|t| t.as_u64()).unwrap_or(0))
            .map(|(key, _)| key.clone());
        match oldest {
            Some(key) => {
                store.remove(&key);
            }
            None => break,
        }
    }
    settings.insert(SETTINGS_KEY.into(), serde_json::Value::Object(store));
}

/// 某台机器记下的有效每秒行数。
pub(crate) fn lines_per_sec_for(
    settings: &serde_json::Map<String, serde_json::Value>,
    target: &str,
) -> Option<f64> {
    settings
        .get(SETTINGS_KEY)?
        .get(target)?
        .get("lines_per_sec")?
        .as_f64()
        .filter(|v| v.is_finite() && *v > 0.0)
}

impl ApiService {
    /// 生成预览时这台机器的通信上限（行 / 秒）：目标按工时自校准同样的规则确定，没测过为 `None`。
    pub(crate) fn link_capacity_for_request(
        &self,
        request: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<f64> {
        self.runtime_path.as_ref()?;
        let settings = read_runtime_settings(self.runtime_path.as_deref());
        if !settings.contains_key(SETTINGS_KEY) {
            return None;
        }
        let target = self.machine_target_for_preview(request)?;
        lines_per_sec_for(&settings, &target)
    }

    /// `GET /api/device/link-check`：各台机器记下的通信上限。
    pub(crate) fn link_capacity_status(&self) -> serde_json::Value {
        let settings = read_runtime_settings(self.runtime_path.as_deref());
        let targets: Vec<serde_json::Value> = settings
            .get(SETTINGS_KEY)
            .and_then(|v| v.as_object())
            .map(|store| {
                store
                    .iter()
                    .map(|(target, entry)| {
                        let mut item = entry.as_object().cloned().unwrap_or_default();
                        item.insert("target".into(), serde_json::json!(target));
                        serde_json::Value::Object(item)
                    })
                    .collect()
            })
            .unwrap_or_default();
        serde_json::json!({ "targets": targets })
    }

    /// `POST /api/device/link-check`：测这台机器每秒能送多少行（不运动、不出光），结果按连接目标记下。
    /// 只给工作台 / 画板界面的人手动用（与点射同样的来访限制），必须 `confirmed=true`。
    pub(crate) fn run_link_check(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        if !matches!(
            ctx,
            laser_contracts::CallerContext::Desktop | laser_contracts::CallerContext::Loopback
        ) && !matches!(
            ctx,
            laser_contracts::CallerContext::Lan { pairing_id } if !pairing_id.is_empty()
        ) {
            return http_json(
                403,
                failure(
                    "测通信速度只能在 MOSS 界面由人手动操作",
                    Some(serde_json::json!({"error_code": "link_check_not_allowed"})),
                ),
            );
        }
        if self.desktop_session.get().is_some()
            && matches!(ctx, laser_contracts::CallerContext::Loopback)
        {
            return http_json(
                403,
                failure(
                    "测通信速度只能在 MOSS 桌面端操作",
                    Some(serde_json::json!({"error_code": "desktop_session_required"})),
                ),
            );
        }
        if object.get("confirmed").and_then(|v| v.as_bool()) != Some(true) {
            return http_json(
                400,
                failure(
                    "测通信速度会向雕刻机发送指令，请先确认（confirmed=true）",
                    Some(serde_json::json!({"error_code": "confirmation_required"})),
                ),
            );
        }
        if let Err((status, body)) = self.require_desktop_when_strict(ctx, "link_check") {
            return http_json(status, body);
        }
        let spec = match self.connection_spec_from_request(object) {
            Ok(spec) => spec,
            Err(error) => {
                return http_json(
                    400,
                    failure(
                        format!("连接参数无效: {error}"),
                        Some(serde_json::json!({"error_code": "connection_params_invalid"})),
                    ),
                );
            }
        };
        // 走一遍与走边框相同的刀路门禁，确认测试行原样下发
        let lines =
            match laser_device::prepare_gcode_lines(&vec![PROBE_LINE; PROBE_LINES].join("\n")) {
                Ok(prepared) if prepared.lines.len() == PROBE_LINES => prepared.lines,
                Ok(_) | Err(_) => {
                    return http_json(
                        500,
                        failure(
                            "测通信速度的测试指令没有通过刀路门禁",
                            Some(serde_json::json!({"error_code": "link_check_failed"})),
                        ),
                    );
                }
            };
        let elapsed = std::sync::Mutex::new(None);
        let job = ShortDeviceJob {
            label: "测通信速度",
            id_prefix: "linkcheck-",
            failed_code: "link_check_failed",
            cancelled_code: "link_check_cancelled",
            travel_check: None,
            send_elapsed: Some(&elapsed),
        };
        let job_id = match self.run_short_device_job(
            object,
            None,
            lines,
            &job,
            None,
            self.is_manual_workbench_caller(ctx),
        ) {
            Ok(job_id) => job_id,
            Err(response) => return response,
        };
        let seconds = elapsed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .map(|d| d.as_secs_f64())
            .filter(|s| *s > 0.0)
            .unwrap_or(f64::MIN_POSITIVE);
        let measured = PROBE_LINES as f64 / seconds;
        let serial_baud = match &spec {
            laser_device::ConnectionSpec::Serial { baud_rate, .. } => Some(*baud_rate),
            laser_device::ConnectionSpec::Tcp { .. } => None,
        };
        let effective = effective_lines_per_sec(measured, serial_baud);
        let round1 = |v: f64| (v * 10.0).round() / 10.0;
        let mut entry = serde_json::json!({
            "lines_per_sec": round1(effective),
            "measured_lines_per_sec": round1(measured),
            "probe_lines": PROBE_LINES,
            "probe_seconds": (seconds * 1000.0).round() / 1000.0,
            "photo_feed_hint_mm_per_min": photo_feed_hint(effective, 0.1),
            "measured_at": now_secs(),
        });
        if let Some(baud) = serial_baud {
            entry["serial_lines_limit"] = serde_json::json!(round1(serial_lines_limit(baud)));
        }
        let target = spec.describe();
        if self.runtime_path.is_some()
            && let Err(error) = update_runtime_settings(self.runtime_path.as_deref(), |settings| {
                record(settings, &target, entry.clone())
            })
        {
            return http_json(
                500,
                failure(
                    format!("测量完成但没有保存：{error}"),
                    Some(serde_json::json!({"error_code": "settings_write_failed"})),
                ),
            );
        }
        self.invalidate_runtime_settings_cache();
        let mut result = entry;
        result["target"] = serde_json::json!(target);
        result["job_id"] = serde_json::json!(job_id);
        http_json(200, success(result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_line_matches_raster_line_length_and_passes_gcode_gate() {
        assert_eq!(
            PROBE_LINE.len() + 1,
            RASTER_LINE_BYTES as usize,
            "测试行加换行须与刀路平均行长相同"
        );
        let prepared = laser_device::prepare_gcode_lines(PROBE_LINE).unwrap();
        assert_eq!(prepared.lines, [PROBE_LINE], "门禁不得改动测试行");
        // 只有停顿：没有坐标、功率或模态改变
        assert!(!PROBE_LINE.contains(['X', 'Y', 'Z', 'S', 'F', 'M']));
    }

    #[test]
    fn serial_limit_and_effective_rate_take_the_smaller() {
        // 115200 波特 ≈ 11520 字节 / 秒，按 16 字节一行 ≈ 720 行 / 秒
        assert!((serial_lines_limit(115_200) - 720.0).abs() < 1e-9);
        assert_eq!(effective_lines_per_sec(1500.0, Some(115_200)), 720.0);
        assert_eq!(effective_lines_per_sec(400.0, Some(115_200)), 400.0);
        assert_eq!(effective_lines_per_sec(1500.0, None), 1500.0);
        // 0.1 mm 行距最坏每像素一行：720 × 0.85 × 0.1 × 60 = 3672 → 取整到 3670
        assert_eq!(photo_feed_hint(720.0, 0.1), 3670.0);
    }

    #[test]
    fn advice_only_when_needed_rate_exceeds_budget() {
        // 6000 行 / 10 秒 = 600 行/秒；上限 1000 × 0.85 = 850 够用
        assert_eq!(link_feed_advice(3000.0, 6000, 10.0, 1000.0), None);
        // 上限 400 × 0.85 = 340 < 600：建议 3000 × 340 / 600 = 1700
        let advice = link_feed_advice(3000.0, 6000, 10.0, 400.0).unwrap();
        assert!((advice.needed_lines_per_sec - 600.0).abs() < 1e-9);
        assert_eq!(advice.suggested_feed, 1700.0);
        // 建议不低于 100
        assert_eq!(
            link_feed_advice(200.0, 100_000, 1.0, 10.0)
                .unwrap()
                .suggested_feed,
            100.0
        );
        for (feed, lines, secs, cap) in [
            (0.0, 10, 1.0, 1.0),
            (100.0, 0, 1.0, 1.0),
            (100.0, 10, 0.0, 1.0),
            (100.0, 10, 1.0, f64::NAN),
        ] {
            assert_eq!(link_feed_advice(feed, lines, secs, cap), None);
        }
        let text = link_rate_warning(3000.0, 400.0, advice);
        assert!(text.starts_with("这台机器实测每秒约能送 400 行"), "{text}");
        assert!(text.contains("1700 mm/min"), "{text}");
    }

    #[test]
    fn record_keeps_newest_targets_and_lookup_reads_back() {
        let mut settings = serde_json::Map::new();
        for i in 0..(MAX_TARGETS + 2) {
            record(
                &mut settings,
                &format!("host{i}:23"),
                serde_json::json!({"lines_per_sec": 100.0 + i as f64, "measured_at": i as u64}),
            );
        }
        let store = settings[SETTINGS_KEY].as_object().unwrap();
        assert_eq!(store.len(), MAX_TARGETS);
        assert!(!store.contains_key("host0:23") && !store.contains_key("host1:23"));
        assert_eq!(
            lines_per_sec_for(&settings, &format!("host{}:23", MAX_TARGETS + 1)),
            Some(100.0 + (MAX_TARGETS + 1) as f64)
        );
        assert_eq!(lines_per_sec_for(&settings, "nobody:23"), None);
    }
}
