use super::*;

impl ApiService {
    /// 发送摘要要素：记录中的材料、厚度、参数 + 门禁核对过的 G-code SHA + 发送方式（技术书 §5.4）。
    /// 只读持久化存储，不碰内存表（调用方可能正持有内存表的锁）。
    pub(crate) fn send_digest_facts(
        &self,
        kind: laser_runtime::RecordKind,
        expected_sha: &str,
        record_id: &str,
        object: &serde_json::Map<String, serde_json::Value>,
    ) -> serde_json::Map<String, serde_json::Value> {
        let payload = self
            .store
            .as_ref()
            .and_then(|store| store.get(kind, record_id).ok().flatten())
            .map(|stored| stored.payload)
            .unwrap_or(serde_json::Value::Null);
        let mut facts = approval::record_digest_facts(&payload, object);
        facts.insert(
            "gcode_sha256".into(),
            serde_json::Value::String(expected_sha.trim().to_ascii_lowercase()),
        );
        facts
    }
}

/// 审批卡上的发送摘要（技术书 §9.5.2）：内容、材料、参数与发送方式；不含文件路径与设备地址。
pub(super) fn send_approval_summary(
    label: &str,
    record_id: &str,
    facts: &serde_json::Map<String, serde_json::Value>,
) -> String {
    let mut parts = vec![format!("{label} {record_id}")];
    if let Some(material) = facts
        .get("material")
        .and_then(|v| v.as_str())
        .filter(|v| !v.trim().is_empty())
    {
        match facts.get("thickness_mm").and_then(|v| v.as_f64()) {
            Some(thickness) => parts.push(format!("{material} {thickness} mm")),
            None => parts.push(material.to_owned()),
        }
    }
    if let Some(params) = facts.get("params").and_then(|v| v.as_object()) {
        let mut items = Vec::new();
        for (key, label) in [
            ("power", "功率"),
            ("laser_max_power", "最大功率"),
            ("feed_rate", "速度"),
            ("passes", "遍数"),
        ] {
            if let Some(value) = params.get(key).filter(|v| !v.is_null()) {
                items.push(format!("{label} {value}"));
            }
        }
        if !items.is_empty() {
            parts.push(items.join("，"));
        }
    }
    if let Some(layers) = facts.get("layers").and_then(|v| v.as_array())
        && !layers.is_empty()
    {
        let mut layer_parts = Vec::new();
        for layer in layers {
            let layer_name = layer
                .get("label")
                .and_then(|v| v.as_str())
                .or_else(|| layer.get("kind").and_then(|v| v.as_str()))
                .unwrap_or("图层");
            let mut seg = layer_name.to_owned();
            if let Some(pct) = layer.get("power_percent").filter(|v| !v.is_null()) {
                seg.push_str(&format!(" 功率 {pct}%"));
            } else if let Some(p) = layer.get("power").filter(|v| !v.is_null()) {
                seg.push_str(&format!(" 功率 {p}"));
            }
            if let Some(f) = layer.get("feed_rate").filter(|v| !v.is_null()) {
                seg.push_str(&format!(" 速度 {f}"));
            }
            if let Some(passes) = layer.get("passes").filter(|v| !v.is_null()) {
                seg.push_str(&format!(" {passes} 遍"));
            }
            let air_on = layer.get("air").and_then(|v| v.as_bool()).unwrap_or(false);
            if air_on {
                if let Some(cmd) = layer.get("air_command").and_then(|v| v.as_str()) {
                    seg.push_str(&format!(" 气泵开({cmd})"));
                } else {
                    seg.push_str(" 气泵开");
                }
            } else {
                seg.push_str(" 气泵关");
            }
            layer_parts.push(seg);
        }
        parts.push(layer_parts.join(" → "));
    } else if let Some(air) = facts.get("air_assist").and_then(|v| v.as_object())
        && air.get("used").and_then(|v| v.as_bool()) == Some(true)
    {
        if let Some(cmd) = air.get("command").and_then(|v| v.as_str()) {
            parts.push(format!("气泵开({cmd})"));
        } else {
            parts.push("气泵开".into());
        }
    }
    if let Some(notice) = facts
        .get("air_assist_notice")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(notice.to_owned());
    }
    if let Some(mode) = facts.get("send_mode").and_then(|v| v.as_str()) {
        parts.push(if mode == "sd_offline" {
            "脱机 SD 卡加工".into()
        } else {
            "逐行发送".into()
        });
    }
    if let Some(line) = facts.get("start_from_line").and_then(|v| v.as_u64()) {
        parts.push(format!("从第 {line} 行继续"));
    }
    parts.join("；")
}
