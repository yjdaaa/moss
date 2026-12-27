use super::*;

impl ApiService {
    /// 低功率点射（2026-11-16，对齐 LightBurn “Fire”）：没有红光指示的机器在两点对位时，
    /// 以极低功率原地打一个点看清激光头位置。只给工作台 / 画板界面的人手动用：
    /// 语音、小智 MCP、网关与审批重放一律 403；启用了桌面会话时不带会话的本机回环进程 403；
    /// 严格模式下只有桌面会话可用（点射不进审批队列）。
    /// 功率 S1..=10（0~1000 标尺，下发时按 `$30` 换算）、时长 10..=200 ms，越界拒绝不截断；
    /// 必须 `confirmed=true`。走与走边框相同的设备占用、握手、Idle 预检与活动作业登记（`pointer-…`），
    /// 关光行 `M5 S0` 与开光行一起进入控制器缓冲区；失败或取消时补发实时 0x18。
    pub(crate) fn run_pointer_fire(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        if object.get("air").and_then(|v| v.as_bool()) == Some(true)
            || object.get("air_assist").and_then(|v| v.as_bool()) == Some(true)
        {
            return http_json(
                400,
                failure(
                    "点射严禁开启气泵",
                    Some(serde_json::json!({"error_code": "framing_air_forbidden"})),
                ),
            );
        }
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
                    "点射只能在工作台或画板界面由人手动操作，语音与 AI 工具不能出光",
                    Some(serde_json::json!({"error_code": "pointer_fire_not_allowed"})),
                ),
            );
        }
        // 桌面版里工作台 / 画板总以桌面会话来访：不带会话的本机进程不能出光（与确认停机、设置一致）
        if self.desktop_session.get().is_some()
            && matches!(ctx, laser_contracts::CallerContext::Loopback)
        {
            return http_json(
                403,
                failure(
                    "点射只能在 MOSS 桌面端的工作台或画板里操作",
                    Some(serde_json::json!({"error_code": "desktop_session_required"})),
                ),
            );
        }
        let (power, duration_ms) = match pointer_fire_params(object) {
            Ok(values) => values,
            Err(error) => {
                return http_json(
                    400,
                    failure(
                        format!("点射参数无效：{error}"),
                        Some(serde_json::json!({"error_code": "pointer_fire_params_invalid"})),
                    ),
                );
            }
        };
        if object.get("confirmed").and_then(|v| v.as_bool()) != Some(true) {
            return http_json(
                400,
                failure(
                    "点射会出光，请先确认（confirmed=true）",
                    Some(serde_json::json!({"error_code": "confirmation_required"})),
                ),
            );
        }
        if let Err((status, body)) = self.require_desktop_when_strict(ctx, "pointer_fire") {
            return http_json(status, body);
        }
        let lines = pointer_fire_lines(power, duration_ms);
        let job = ShortDeviceJob {
            label: "点射",
            id_prefix: "pointer-",
            failed_code: "pointer_fire_failed",
            cancelled_code: "pointer_fire_cancelled",
            travel_check: None,
            zero_power: false,
            send_elapsed: None,
        };
        match self.run_short_device_job(
            object,
            None,
            lines,
            &job,
            None,
            self.is_manual_workbench_caller(ctx),
        ) {
            Ok(outcome) => {
                let dry_run = outcome.dry_run;
                let mut body = serde_json::json!({
                    "message": if dry_run {
                        "点射完成（空跑模式已拦截出光）"
                    } else {
                        "点射完成，激光已关闭"
                    },
                    "job_id": outcome.job_id,
                    "power": if dry_run { 0 } else { power },
                    "laser_on": !dry_run,
                    "duration_ms": duration_ms,
                });
                if dry_run {
                    body["dry_run"] = serde_json::json!(true);
                }
                http_json(200, success(body))
            }
            Err(response) => response,
        }
    }
}
