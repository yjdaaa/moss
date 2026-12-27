use super::*;

impl ApiService {
    /// `/api/device/framing` 的完整处理（参数校验 → 严格模式授权 → 执行 → 诊断事件 → 结束授权），
    /// 工作台按钮与语音“按预览走边框”（`/api/workflow` action=frame）共用。
    pub(crate) fn framing_with_authority(
        &self,
        mut object: serde_json::Map<String, serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
        short_job_watch: Option<&std::sync::Arc<crate::jobs::ShortJobWatch>>,
    ) -> Vec<u8> {
        if self.is_shutdown_requested() {
            return http_json(
                503,
                failure(
                    "服务正在关闭，已拒绝走边框操作",
                    Some(serde_json::json!({"error_code":"host_shutting_down"})),
                ),
            );
        }
        // 先校验整数参数，审批摘要与实际下发使用同一份已校验的值（2026-11-05）。
        if let Err(error) = framing_feed_and_power(&object) {
            return framing_params_invalid(error);
        }
        // 橡皮筋轮廓同样先校验，非法时不创建审批（与 run_framing 用同一套默认范围）
        let number =
            |key: &str, default: f64| object.get(key).and_then(|v| v.as_f64()).unwrap_or(default);
        let bounds = (
            number("min_x", 0.0),
            number("min_y", 0.0),
            number("max_x", 100.0),
            number("max_y", 100.0),
        );
        if let Err(error) = crate::safe_action::framing_outline(&object, bounds) {
            return framing_params_invalid(error);
        }
        if let Some((status, body)) = self.reject_disconnected_non_workbench(&object, ctx) {
            return http_json(status, body);
        }
        // 严格模式检查点（技术书 §6.2）：走边框真实驱动机器
        let framing_facts = approval::framing_digest_facts(&object);
        let framing_summary = framing_approval_summary(&framing_facts);
        let framing_authority = match self.require_r3_authority(
            ctx,
            approval::R3Action {
                kind: laser_contracts::ApprovalKind::Framing,
                target_record: "framing",
                facts: framing_facts,
                request: &object,
                summary: framing_summary,
            },
        ) {
            Ok(authority) => authority,
            Err((status, body)) => return http_json(status, body),
        };
        if let approval::R3Authority::Approval(record) = &framing_authority {
            match record.connection.as_ref() {
                Some(connection) => object = approval::object_with_connection(&object, connection),
                None => {
                    let (status, body) =
                        approval::error_response(&approval::ApprovalError::Mismatch);
                    self.finish_r3_authority(
                        &framing_authority,
                        &Err((status, body.clone())),
                        None,
                    );
                    return http_json(status, body);
                }
            }
        }
        let response = self.run_framing(&object, ctx, short_job_watch);
        let outcome = if response.starts_with(b"HTTP/1.1 200") {
            Ok(serde_json::Value::Null)
        } else {
            let body = http_response_json(&response);
            let message = body["result"].as_str().unwrap_or("走边框未完成").to_owned();
            self.emit_event(LaserEvent {
                level: LaserEventLevel::Error,
                text: format!("走边框没有完成：{message}"),
                hint: Some(
                    laser_failure_hint(&message)
                        .unwrap_or("到设备旁确认机器状态，排除原因后再走边框")
                        .to_owned(),
                ),
                detail: Some(body.to_string()),
            });
            if body["detail"]["error_code"] == crate::workflow::DRY_RUN_REQUIRED_BLOCKED_CODE {
                Err((400, body))
            } else {
                Err((400, failure("走边框未完成", None)))
            }
        };
        self.finish_r3_authority(&framing_authority, &outcome, None);
        response
    }

    /// 语音 / 小智按预览走边框（2026-11-18 用户决定，技术书 r51）：`/api/workflow` action=frame。
    /// 范围只取这份预览记录的 `artifacts.frame_mm`，与预览窗“先走边框”同一参照（以激光头当前位置为原点、
    /// 走完回到起点）；功率固定 0 只空走不出光、速度 2000 mm/min。请求里的坐标 / 轮廓 / 速度一概不用，
    /// 带了非 0 功率直接拒绝。先过与 confirm_send 相同的状态与刀路 SHA-256 门禁，保证走的就是之后要刻的那份；
    /// 必须 `confirmed=true`；严格模式审批、语音授权、设备占用与急停沿用 `/api/device/framing`。
    /// 走完不改 workflow 状态：挪好材料后可再走一次，或在用户确认开始后 confirm_send。
    pub(crate) fn workflow_frame(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
        short_job_watch: Option<&std::sync::Arc<crate::jobs::ShortJobWatch>>,
    ) -> Vec<u8> {
        let Some(workflow_id) = object
            .get("workflow_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
        else {
            return http_json(400, failure("workflow_id 不能为空", None));
        };
        if object.get("confirmed").and_then(|v| v.as_bool()) != Some(true) {
            return http_json(
                400,
                failure(
                    "走边框会让机器运动：先向用户说明并得到明确确认，再带 confirmed=true",
                    Some(serde_json::json!({"error_code": "confirmation_required"})),
                ),
            );
        }
        if object
            .get("power")
            .filter(|power| !power.is_null())
            .is_some_and(|power| power.as_f64() != Some(0.0))
        {
            return http_json(
                400,
                failure(
                    "按预览走边框只空走、不出光；需要弱光指示请在电脑工作台操作",
                    Some(serde_json::json!({"error_code": "framing_light_not_allowed"})),
                ),
            );
        }
        if let Err((status, body)) = self.ensure_gcode_materialized(&workflow_id) {
            return http_json(status, body);
        }
        let stored = match self.with_effective_store(|store| {
            store.get(laser_runtime::RecordKind::Workflow, &workflow_id)
        }) {
            Ok(Some(stored)) => stored,
            Ok(None) => {
                return http_json(
                    404,
                    failure(
                        "找不到这份预览，请先生成预览",
                        Some(serde_json::json!({"error_code": "workflow_not_found"})),
                    ),
                );
            }
            Err(_) => return http_json(500, failure("读取 workflow 失败", None)),
        };
        let status = stored
            .status
            .as_deref()
            .or_else(|| stored.payload.get("status").and_then(|v| v.as_str()));
        if let Some(reason) = crate::workflow::workflow_send_blocked_reason(status) {
            return http_json(
                400,
                failure(
                    reason,
                    Some(serde_json::json!({"error_code": "workflow_not_sendable"})),
                ),
            );
        }
        // 与 confirm_send / resume 相同的材料安全复核（PVC 等直接拒绝）
        if let Err(error) = crate::materials::validate_material_safety_in_payload(&stored.payload) {
            return http_json(
                400,
                failure(
                    error,
                    Some(serde_json::json!({"error_code": "material_safety_blocked"})),
                ),
            );
        }
        let gate = crate::workflow::build_send_preflight(&stored.payload, &self.send_gcode_roots())
            .and_then(|(preflight, _, _)| {
                laser_device::authorize_send(&preflight).map_err(|error| error.to_string())
            });
        if let Err(error) = gate {
            return http_json(
                400,
                failure(
                    format!("走边框安全门禁未通过: {error}"),
                    Some(serde_json::json!({"error_code": "send_gate_rejected"})),
                ),
            );
        }
        let frame = &stored.payload["artifacts"]["frame_mm"];
        let value = |key: &str| {
            frame
                .get(key)
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite())
        };
        let (Some(min_x), Some(max_x), Some(min_y), Some(max_y)) = (
            value("min_x"),
            value("max_x"),
            value("min_y"),
            value("max_y"),
        ) else {
            return http_json(
                400,
                failure(
                    "这份预览没有记录加工范围（例如导入的 G-code 起点由文件决定），不能按预览走边框",
                    Some(serde_json::json!({"error_code": "framing_not_available"})),
                ),
            );
        };
        if max_x <= min_x || max_y <= min_y {
            return http_json(
                400,
                failure(
                    "这份预览的加工范围为空，不能走边框",
                    Some(serde_json::json!({"error_code": "framing_not_available"})),
                ),
            );
        }
        let round = |v: f64| (v * 1000.0).round() / 1000.0;
        let (r_min_x, r_max_x, r_min_y, r_max_y) =
            (round(min_x), round(max_x), round(min_y), round(max_y));
        let mut framing = object.clone();
        for key in ["action", "workflow_id", "outline", "feed_rate", "power"] {
            framing.remove(key);
        }
        framing.insert("relative_to_head".into(), serde_json::Value::Bool(true));
        framing.insert("min_x".into(), serde_json::json!(r_min_x));
        framing.insert("max_x".into(), serde_json::json!(r_max_x));
        framing.insert("min_y".into(), serde_json::json!(r_min_y));
        framing.insert("max_y".into(), serde_json::json!(r_max_y));
        framing.insert("feed_rate".into(), serde_json::json!(2000));
        framing.insert("power".into(), serde_json::json!(0));
        // r78：沿用后端全局走边框形状设置；若选了 `hull` 且该预览冻结了有效外轮廓 `frame_hull_mm`，
        // 仅由服务端填入 `outline`（绝不信任调用方传入的 outline），并随 framing_digest_facts 进入审批摘要。
        // 双向扫描偏移（±2 mm 以内，半偏移 ≤1 mm）可让实际出光凸包略超出笔画外框 frame_mm，
        // 仅在冻结凸包落在 frame_mm 外扩 2.1 mm 以内时按凸包包络同步收齐 min_*/max_*，保证审批摘要与实际轮廓一致。
        let mut used_hull = false;
        if self.framing_shape() == crate::machine_profiles::FramingShape::Hull
            && let Some(hull) = stored
                .payload
                .get("artifacts")
                .and_then(|a| a.get("frame_hull_mm"))
                .filter(|v| v.is_array())
        {
            const HULL_SCAN_OFFSET_SLACK_MM: f64 = 2.1;
            let expanded_bounds = hull.as_array().and_then(|items| {
                let mut h_min_x = r_min_x;
                let mut h_max_x = r_max_x;
                let mut h_min_y = r_min_y;
                let mut h_max_y = r_max_y;
                for item in items {
                    let pair = item.as_array().filter(|p| p.len() == 2)?;
                    let (x, y) = (pair[0].as_f64()?, pair[1].as_f64()?);
                    if !x.is_finite()
                        || !y.is_finite()
                        || x < r_min_x - HULL_SCAN_OFFSET_SLACK_MM
                        || x > r_max_x + HULL_SCAN_OFFSET_SLACK_MM
                        || y < r_min_y - HULL_SCAN_OFFSET_SLACK_MM
                        || y > r_max_y + HULL_SCAN_OFFSET_SLACK_MM
                    {
                        return None;
                    }
                    h_min_x = h_min_x.min(round(x));
                    h_max_x = h_max_x.max(round(x));
                    h_min_y = h_min_y.min(round(y));
                    h_max_y = h_max_y.max(round(y));
                }
                Some((h_min_x, h_min_y, h_max_x, h_max_y))
            });
            if let Some((e_min_x, e_min_y, e_max_x, e_max_y)) = expanded_bounds {
                framing.insert("outline".into(), hull.clone());
                if framing_outline(&framing, (e_min_x, e_min_y, e_max_x, e_max_y))
                    .ok()
                    .flatten()
                    .is_some()
                {
                    framing.insert("min_x".into(), serde_json::json!(e_min_x));
                    framing.insert("max_x".into(), serde_json::json!(e_max_x));
                    framing.insert("min_y".into(), serde_json::json!(e_min_y));
                    framing.insert("max_y".into(), serde_json::json!(e_max_y));
                    used_hull = true;
                } else {
                    framing.remove("outline");
                }
            }
        }
        let response = self.framing_with_authority(framing, ctx, short_job_watch);
        if !response.starts_with(b"HTTP/1.1 200") {
            return response;
        }
        let mut body = http_response_json(&response);
        body["result"]["workflow_id"] = serde_json::Value::String(workflow_id);
        body["result"]["framing_shape"] =
            serde_json::Value::String(if used_hull { "hull" } else { "box" }.into());
        body["result"]["next_actions"] = serde_json::json!(["frame", "confirm_send", "cancel"]);
        body["result"]["hint"] = serde_json::Value::String(if used_hull {
            "边框已按图形外轮廓空走一圈（未出光），激光头已回到起点。请用户核对材料位置；挪好后可再走一次，用户明确说确认开始后再 confirm_send".into()
        } else {
            "边框已空走一圈（未出光），激光头已回到起点。请用户核对材料位置；挪好后可再走一次，用户明确说确认开始后再 confirm_send".into()
        });
        http_json(200, body)
    }

    /// 走边框：真实驱动机器沿外接矩形运动，按发送链路对待（2026-10-14）。
    /// 与完整发送相同的设备占用检查、握手与 Idle 预检；运行期间登记为活动作业（`framing-…`），
    /// 顶栏 / 页面急停与取消都能找到它。默认不出光（`power` 缺省 0），弱光指示需显式传 `power`。
    pub(crate) fn run_framing(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
        short_job_watch: Option<&std::sync::Arc<crate::jobs::ShortJobWatch>>,
    ) -> Vec<u8> {
        if object.get("air").and_then(|v| v.as_bool()) == Some(true)
            || object.get("air_assist").and_then(|v| v.as_bool()) == Some(true)
        {
            return http_json(
                400,
                failure(
                    "走边框严禁开启气泵",
                    Some(serde_json::json!({"error_code": "framing_air_forbidden"})),
                ),
            );
        }
        let permit = match self.voice_permit(ctx) {
            Ok(permit) => permit,
            Err((status, body)) => return http_json(status, body),
        };
        let min_x = object.get("min_x").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let min_y = object.get("min_y").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let max_x = object
            .get("max_x")
            .and_then(|v| v.as_f64())
            .unwrap_or(100.0);
        let max_y = object
            .get("max_y")
            .and_then(|v| v.as_f64())
            .unwrap_or(100.0);
        let (feed_rate, power) = match framing_feed_and_power(object) {
            Ok(values) => values,
            Err(error) => return framing_params_invalid(error),
        };

        // 2026-11-16 橡皮筋走边框（对齐 LightBurn）：带 `outline` 时沿多边形走，否则走外接矩形
        let outline = match framing_outline(object, (min_x, min_y, max_x, max_y)) {
            Ok(outline) => outline,
            Err(error) => return framing_params_invalid(error),
        };
        let generated = match &outline {
            Some(points) => {
                laser_core::gcode::generate_outline_framing_gcode(points, feed_rate, power)
            }
            None => laser_core::gcode::generate_framing_gcode(
                min_x, min_y, max_x, max_y, feed_rate, power,
            ),
        };
        let framing_gcode = match generated {
            Ok(g) => g,
            Err(e) => return http_json(400, failure(format!("生成走边框 G-code 失败: {e}"), None)),
        };
        // relative_to_head（2026-11-06，AI 预览窗“先走边框”）：以激光头当前位置为 (0,0)，范围取预览返回的
        // frame_mm（可为负），与即将开刻的任务同一参照；生成器结尾的 G0 X0 Y0 即回到起点
        let framing_gcode =
            if object.get("relative_to_head").and_then(|v| v.as_bool()) == Some(true) {
                format!("G21\nG92 X0 Y0 Z0\n{framing_gcode}")
            } else {
                framing_gcode
            };
        let lines: Vec<String> = match laser_device::prepare_gcode_lines(&framing_gcode) {
            Ok(p) => p.lines,
            Err(e) => return http_json(400, failure(format!("走边框 G-code 校验失败: {e}"), None)),
        };
        let job = ShortDeviceJob {
            label: "走边框",
            id_prefix: "framing-",
            failed_code: "framing_failed",
            cancelled_code: "framing_cancelled",
            travel_check: Some(&framing_gcode),
            zero_power: power == 0,
            send_elapsed: None,
        };
        let mark_connected = self.is_manual_workbench_caller(ctx)
            || matches!(ctx, laser_contracts::CallerContext::Approval { .. });
        let outcome = match self.run_short_device_job(
            object,
            permit,
            lines,
            &job,
            short_job_watch,
            mark_connected,
        ) {
            Ok(outcome) => outcome,
            Err(response) => return response,
        };
        let bounds =
            serde_json::json!({ "min_x": min_x, "min_y": min_y, "max_x": max_x, "max_y": max_y });
        let dry_run = outcome.dry_run;
        let effective_laser_on = !dry_run && power > 0;
        let mut body = serde_json::json!({
            "message": if dry_run && power > 0 {
                "走边框完成（空跑模式已拦截出光）"
            } else if dry_run {
                "走边框完成（空跑模式）"
            } else {
                "走边框完成"
            },
            "job_id": outcome.job_id,
            "laser_on": effective_laser_on,
            "bounds": bounds,
        });
        if dry_run {
            body["dry_run"] = serde_json::json!(true);
        }
        http_json(200, success(body))
    }
}

/// 走边框进给上限（mm/min）。只挡明显错误的数值；实际速度仍受固件 `$110/$111` 限制。
const FRAMING_MAX_FEED_RATE: i32 = 20_000;

/// 读取走边框的 `feed_rate`（缺省 2000）与 `power`（缺省 0，不出光）。
/// 必须是 JSON 整数且可无损转为 `i32`；`power` 在 G-code S 标尺 0..=1000（下发时再按设备 `$30` 换算），
/// `feed_rate` 在 1..=20000。不截断、不回绕，越界一律拒绝（2026-11-05）。
pub(crate) fn framing_feed_and_power(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<(i32, i32), String> {
    fn read_int(
        object: &serde_json::Map<String, serde_json::Value>,
        key: &str,
        default: i32,
        min: i32,
        max: i32,
    ) -> Result<i32, String> {
        let Some(value) = object.get(key).filter(|value| !value.is_null()) else {
            return Ok(default);
        };
        let parsed = value
            .as_i64()
            .and_then(|raw| i32::try_from(raw).ok())
            .filter(|parsed| (min..=max).contains(parsed));
        parsed.ok_or_else(|| format!("{key} 必须是 {min}..={max} 的整数，收到 {value}"))
    }
    let feed_rate = read_int(object, "feed_rate", 2000, 1, FRAMING_MAX_FEED_RATE)?;
    let power = read_int(object, "power", 0, 0, laser_core::safety::MAX_POWER)?;
    Ok((feed_rate, power))
}

/// 校验走边框多边形：3 ~ 256 个 `[x, y]` 有限数字，且都在给出的矩形范围内（容差 0.01 mm），
/// 这样审批摘要里的范围与实际运动一致。没带或为 null 时走矩形。
pub(crate) fn framing_outline(
    object: &serde_json::Map<String, serde_json::Value>,
    (min_x, min_y, max_x, max_y): (f64, f64, f64, f64),
) -> Result<Option<Vec<(f64, f64)>>, String> {
    let Some(value) = object.get("outline").filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let items = value.as_array().ok_or("outline 必须是 [[x, y], …] 数组")?;
    let max = laser_core::gcode::MAX_FRAMING_OUTLINE_POINTS;
    if items.len() < 3 || items.len() > max {
        return Err(format!("outline 须有 3 ~ {max} 个点"));
    }
    const TOLERANCE: f64 = 0.01;
    items
        .iter()
        .map(|item| {
            let pair = item.as_array().filter(|pair| pair.len() == 2);
            let point = pair.and_then(|pair| Some((pair[0].as_f64()?, pair[1].as_f64()?)));
            match point {
                Some((x, y))
                    if x.is_finite()
                        && y.is_finite()
                        && x >= min_x - TOLERANCE
                        && x <= max_x + TOLERANCE
                        && y >= min_y - TOLERANCE
                        && y <= max_y + TOLERANCE =>
                {
                    Ok((x, y))
                }
                Some(_) => Err("outline 的点超出了 min_x..max_x / min_y..max_y 范围".to_owned()),
                None => Err("outline 的每个点必须是 [x, y] 数字".to_owned()),
            }
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

pub(crate) fn framing_params_invalid(error: String) -> Vec<u8> {
    http_json(
        400,
        failure(
            format!("走边框参数无效：{error}"),
            Some(serde_json::json!({"error_code": "framing_params_invalid"})),
        ),
    )
}
