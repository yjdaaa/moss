//! 语音中心设置（技术书 §9.4.2 / §9.4.3，实施清单 P4-01）。
//!
//! 存放在运行目录 `settings.json` 的 `voice` 对象中，读-改-写时保留其他键；顶层 `mcp_endpoint`
//! 仍是 MOSS 小智桥连接的官方接入点（官方与内置链路共用）。模型密钥**不**保存在这里：
//! 内置语音服务（NV5）的密钥存 SQLite `app_secrets`（名称见 [`builtin_secret_name`]），这里只存地址与模型名。
//!
//! 2026-11-17 起删除自建服务端链路：旧的 `"mode": "self_hosted"` 按内置链路读取，
//! 启动时由 [`migrate_legacy_self_hosted`] 改写文件并恢复备份的官方接入点。

mod home_transfer;
pub use crate::colab::BuiltinColab;
pub use home_transfer::{export_home_template, parse_home_template};

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::local_models::{ModelKind, ModelSpec};
use crate::models::{ProviderKind, Section};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceMode {
    /// 官方小智（默认，保持现状）
    #[default]
    Official,
    /// MOSS 内置语音服务（内置语音技术书，NV5）：设备 OTA 指向 MOSS，内置服务随 MOSS 启动。
    ///
    /// 2026-11-17 删除的自建链路（`self_hosted`）按内置链路读取：那时设备 OTA 已指向本机，
    /// 内置服务监听同样的 8000 / 8003 端口。
    #[serde(alias = "self_hosted")]
    Builtin,
}

impl VoiceMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Official => "official",
            Self::Builtin => "builtin",
        }
    }
}

fn default_builtin_ws_port() -> u16 {
    8000
}

fn default_builtin_http_port() -> u16 {
    8003
}

fn default_builtin_mqtt_port() -> u16 {
    1883
}

fn default_builtin_udp_port() -> u16 {
    8888
}

fn default_speed() -> f32 {
    1.0
}

mod corrections;
mod home;
mod local;
mod persona;
mod plugins;
mod providers;
mod store;
mod tuning;
mod vision_jev;
mod voice;

pub use corrections::*;
pub use home::*;
pub use local::*;
pub use persona::*;
pub use plugins::*;
pub use providers::*;
pub use store::*;
pub use tuning::*;
pub use vision_jev::*;
pub use voice::*;

#[cfg(test)]
mod tests;
