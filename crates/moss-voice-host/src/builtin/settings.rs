//! 设置文件与密钥读写、密钥与设置的原子提交、时间与数据库错误映射等通用小工具。

use super::*;

pub(super) fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// 字符串版本（设备登记、记忆等内部接口用）：大白话在前，脱敏后的原始错误在括号里。
pub(super) fn db_error(error: impl std::fmt::Debug) -> String {
    format!(
        "MOSS 本机设置数据库读写失败（原始信息：{}）",
        moss_voice_providers::scrub_diagnostic_text(&format!("{error:?}"))
    )
}

/// 本机数据库失败：界面只说大白话，原始错误（Debug 文本，已脱敏）放进 `detail`（2026-11-07 n68）。
pub(super) fn db_failure(error: impl std::fmt::Debug) -> CenterError {
    internal("MOSS 本机设置数据库读写失败，请重启 MOSS 再试；一直失败请导出诊断包反馈").with_detail(
        moss_voice_providers::scrub_diagnostic_text(&format!("{error:?}")),
    )
}

pub(super) fn internal(message: impl Into<String>) -> CenterError {
    CenterError::new("voice_internal", 500, message)
}

/// 密钥存 `app_secrets`、其余配置存 `settings.json`，两处无法共用一个事务：先在事务内写密钥，
/// 再写设置；设置写入失败时按原值还原密钥，不留下“已开启但缺密钥”或“密钥已换、设置未变”的
/// 半写状态（2026-10-13 审查，NV11-4）。调用方须持有数据库锁，避免校验与写入之间被并发保存改动。
pub(super) fn commit_secrets_then_settings(
    db: &laser_runtime::db::RuntimeDb,
    changes: &[(String, Option<String>)],
    save_settings: impl FnOnce() -> Result<(), CenterError>,
) -> Result<(), CenterError> {
    let previous = db
        .apply_secret_changes(changes, now())
        .map_err(db_failure)?;
    let Err(error) = save_settings() else {
        return Ok(());
    };
    if let Err(restore) = db.restore_secrets(&previous, now()) {
        return Err(
            internal(format!("{}；密钥还原也失败，请重新保存", error.message)).with_detail(
                moss_voice_providers::scrub_diagnostic_text(&format!("{restore:?}")),
            ),
        );
    }
    Err(error)
}

impl BuiltinVoice {
    pub(super) fn hotwords(&self, local: &BuiltinLocal) -> Vec<String> {
        let materials: Vec<String> = self
            .host
            .db
            .lock()
            .ok()
            .and_then(|db| db.export_material_library().ok())
            .map(|library| library.materials.into_keys().collect())
            .unwrap_or_default();
        moss_voice::settings::effective_hotwords(&local.custom_hotwords, &materials)
    }

    pub(super) fn settings_file(&self) -> std::path::PathBuf {
        self.host.runtime_root.path.join("settings.json")
    }

    pub(super) fn settings(&self) -> moss_voice::VoiceSettings {
        moss_voice::settings::load(&self.settings_file())
    }
}

#[cfg(test)]
mod commit_tests {
    use super::{CenterError, commit_secrets_then_settings};
    use laser_runtime::db::RuntimeDb;

    #[test]
    fn settings_failure_restores_secrets() {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret("voice.plugin.weather", "old", 1.).unwrap();
        let changes = vec![
            ("voice.plugin.weather".to_owned(), None),
            ("voice.plugin.rag".to_owned(), Some("new-rag".to_owned())),
        ];
        let error = commit_secrets_then_settings(&db, &changes, || {
            Err(CenterError::new(
                "plugin_settings_failed",
                500,
                "插件配置保存失败",
            ))
        })
        .unwrap_err();
        assert_eq!(error.code, "plugin_settings_failed");
        assert_eq!(
            db.get_secret("voice.plugin.weather").unwrap().as_deref(),
            Some("old")
        );
        assert_eq!(db.get_secret("voice.plugin.rag").unwrap(), None);
    }

    #[test]
    fn settings_success_keeps_new_colab_secret() {
        let db = RuntimeDb::open_memory().unwrap();
        let changes = vec![(
            moss_voice::colab::COLAB_SECRET_NAME.to_owned(),
            Some("colab-token-123".to_owned()),
        )];
        let mut saved = false;
        commit_secrets_then_settings(&db, &changes, || {
            saved = true;
            Ok(())
        })
        .unwrap();
        assert!(saved);
        assert_eq!(
            db.get_secret(moss_voice::colab::COLAB_SECRET_NAME)
                .unwrap()
                .as_deref(),
            Some("colab-token-123")
        );
    }

    #[test]
    fn colab_secret_rolls_back_when_settings_write_fails() {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret(moss_voice::colab::COLAB_SECRET_NAME, "old-colab-key", 1.0)
            .unwrap();
        let changes = vec![(
            moss_voice::colab::COLAB_SECRET_NAME.to_owned(),
            Some("new-colab-key".to_owned()),
        )];
        let err = commit_secrets_then_settings(&db, &changes, || {
            Err(CenterError::new(
                "voice_settings_write_failed",
                500,
                "设置文件写入失败",
            ))
        })
        .unwrap_err();
        assert_eq!(err.code, "voice_settings_write_failed");
        assert_eq!(
            db.get_secret(moss_voice::colab::COLAB_SECRET_NAME)
                .unwrap()
                .as_deref(),
            Some("old-colab-key")
        );
    }
}
