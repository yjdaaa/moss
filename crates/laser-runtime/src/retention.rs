//! 语音对话记录与完整过程记录共用的“保留时长”（2026-12-04 用户决定，技术书 n213）。
//!
//! 存在 `settings.json` 顶层 `history_retention_days`：缺省或 `0` 表示永久保存，只允许
//! [`ALLOWED_DAYS`] 里的几档。文字记录（`voice_chat_logs`）与过程记录日期目录都按同一个天数到期删除，
//! 到期线都是“本地日历日”：保留最近 N 天（含今天），更早的整天才删；永远不按条数或占用大小删。

use chrono::{Local, NaiveDate, TimeZone};

use crate::settings_store::SettingsMap;

/// `settings.json` 顶层键。
pub const KEY: &str = "history_retention_days";
/// 允许的保留天数：永久 / 1 年 / 90 天 / 30 天。
pub const ALLOWED_DAYS: [i64; 4] = [0, 365, 90, 30];

/// 读出保留天数；缺省、类型不对、不在允许档位内一律按永久（0）处理，绝不因为读不懂设置而删数据。
pub fn days_from_settings(settings: &SettingsMap) -> i64 {
    settings
        .get(KEY)
        .and_then(serde_json::Value::as_i64)
        .filter(|days| ALLOWED_DAYS.contains(days))
        .unwrap_or(0)
}

/// 到期线日期：早于它的日期整天到期。`days <= 0`（永久）返回 `None`。
pub fn oldest_kept_date(days: i64, today: NaiveDate) -> Option<NaiveDate> {
    if days <= 0 {
        return None;
    }
    today.checked_sub_days(chrono::Days::new((days - 1) as u64))
}

/// 到期线对应的本地零点（毫秒时间戳）：`at_ms` 小于它的文字记录到期。永久返回 `None`。
pub fn cutoff_ms(days: i64, today: NaiveDate) -> Option<i64> {
    let date = oldest_kept_date(days, today)?;
    let midnight = date.and_hms_opt(0, 0, 0)?;
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map(|at| at.timestamp_millis())
}

/// 以当前本地日期计算的 [`cutoff_ms`]。
pub fn cutoff_ms_now(days: i64) -> Option<i64> {
    cutoff_ms(days, Local::now().date_naive())
}

/// 返回当前本地日历日 `(年, 月, 日)` 以及距离下一个本地自然日零点的剩余时长（对齐 `cutoff_ms_now` 与过程记录目录跨天边界）。
pub fn local_day_and_until_next_midnight() -> ((i32, u32, u32), std::time::Duration) {
    use chrono::Datelike;
    let now = Local::now();
    let today = now.date_naive();
    let until = today
        .succ_opt()
        .and_then(|tomorrow| tomorrow.and_hms_opt(0, 0, 0))
        .and_then(|midnight| Local.from_local_datetime(&midnight).earliest())
        .and_then(|next| {
            let diff_ms = (next.timestamp_millis() - now.timestamp_millis()).max(1_000);
            u64::try_from(diff_ms)
                .ok()
                .map(std::time::Duration::from_millis)
        })
        .unwrap_or_else(|| std::time::Duration::from_secs(60));
    ((today.year(), today.month(), today.day()), until)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings(value: serde_json::Value) -> SettingsMap {
        let mut map = SettingsMap::new();
        map.insert(KEY.into(), value);
        map
    }

    #[test]
    fn unset_or_unreadable_means_forever_and_only_listed_tiers_are_accepted() {
        assert_eq!(days_from_settings(&SettingsMap::new()), 0);
        assert_eq!(days_from_settings(&settings(json!(null))), 0);
        assert_eq!(days_from_settings(&settings(json!("30"))), 0);
        assert_eq!(
            days_from_settings(&settings(json!(7))),
            0,
            "不在档位内不生效"
        );
        assert_eq!(days_from_settings(&settings(json!(-30))), 0);
        for days in [365, 90, 30] {
            assert_eq!(days_from_settings(&settings(json!(days))), days);
        }
    }

    #[test]
    fn cutoff_keeps_n_calendar_days_including_today_and_forever_has_no_cutoff() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 4).unwrap();
        assert_eq!(
            oldest_kept_date(30, today),
            NaiveDate::from_ymd_opt(2026, 11, 5)
        );
        assert_eq!(oldest_kept_date(0, today), None);
        assert_eq!(cutoff_ms(0, today), None);
        let cutoff = cutoff_ms(30, today).unwrap();
        let midnight = Local
            .from_local_datetime(
                &NaiveDate::from_ymd_opt(2026, 11, 5)
                    .unwrap()
                    .and_hms_opt(0, 0, 0)
                    .unwrap(),
            )
            .earliest()
            .unwrap();
        assert_eq!(cutoff, midnight.timestamp_millis());
    }
}
