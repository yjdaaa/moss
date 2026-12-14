//! 小智 USB 一键配网的桌面端接线：并发锁、激光串口占用判断、设备令牌密钥与诊断记录。
//! 读写 NVS、回读校验与失败恢复都在 `moss-usb-provision` crate。

use super::devices::ensure_device_token_secret;
use super::*;

/// 激光雕刻机当前真实占用的全部串口集合（已连接含忙碌柔和接入，或存在在途 / 待确认 / 短 I/O / 长会话）；
/// 已明确断开且无在途任务，或当前连着 Wi-Fi 时为空集合。
fn active_laser_serial_ports(
    host: &laser_host::HostApplication,
) -> std::collections::BTreeSet<String> {
    host.api_service.active_laser_serial_ports()
}

impl BuiltinVoice {
    pub fn usb_provision(&self, input: &Value) -> Result<Value, CenterError> {
        // 读本机 Wi-Fi 与枚举串口列表都不打开串口，不占配网锁：避免窗口聚焦自动刷新串口与读/写板子互相撞锁
        let req = moss_usb_provision::parse_usb_provision_request(input)?;
        if let Some(result) = moss_usb_provision::wifi_query(&req) {
            return result;
        }
        let _guard = if matches!(req, moss_usb_provision::UsbProvisionRequest::Ports {}) {
            None
        } else {
            Some(self.usb_provision_lock.try_lock().map_err(|_| {
                CenterError::new(
                    "usb_provision_busy",
                    409,
                    "正在读写小智板子 Flash，请等当前操作完成后再试",
                )
            })?)
        };
        let laser_ports = active_laser_serial_ports(&self.host);
        let laser_busy = self.host.api_service.device_work_in_progress();
        let temp_dir = self.host.runtime_root.path.join("usb-nvs-tmp");
        let db = &self.host.db;
        let device_secret = || {
            let guard = db.lock().map_err(|_| "数据库锁失败".to_owned())?;
            ensure_device_token_secret(&guard)
        };

        let (result, write_audit) = moss_usb_provision::provision(
            input,
            &laser_ports,
            laser_busy,
            db,
            &device_secret,
            temp_dir,
        )?;

        if let Some((chip_info, ota_written, auto_allowed)) = write_audit {
            let mut rec = EventRecord::info(
                DiagCategory::Device,
                format!(
                    "已通过 USB 向小智（{} · {}）写入 NVS 配置并重启",
                    chip_info.chip, chip_info.mac_address
                ),
            );
            let mut detail_parts = Vec::new();
            if let Some(ota) = ota_written {
                detail_parts.push(format!(
                    "OTA 地址：{}",
                    moss_voice_providers::scrub_diagnostic_text(&ota)
                ));
            }
            if auto_allowed {
                detail_parts.push("已预签发设备密钥并在 MOSS 设为“已允许”".to_string());
            }
            if !detail_parts.is_empty() {
                rec = rec.hint(detail_parts.join("；"));
            }
            self.diagnostics
                .push_from(moss_voice_server::DiagSource::Moss, rec);
        }

        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_provision_ports_does_not_contend_with_flash_lock_while_inspect_returns_busy() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host)).0.unwrap();

        let _held = builtin.usb_provision_lock.lock().unwrap();

        let ports_res = builtin
            .usb_provision(&serde_json::json!({ "action": "ports" }))
            .expect("持有配网锁时枚举串口列表仍应成功，不应报 usb_provision_busy");
        assert!(ports_res["ports"].is_array(), "{ports_res}");

        let inspect_err = builtin
            .usb_provision(&serde_json::json!({ "action": "inspect", "port": "COM3" }))
            .expect_err("持有配网锁时读取板子仍须返回 usb_provision_busy");
        assert_eq!(inspect_err.code, "usb_provision_busy");
        assert_eq!(inspect_err.status, 409);
    }

    #[test]
    fn active_laser_serial_port_ignores_disconnected_historical_verified_connection() {
        let temp = tempfile::tempdir().unwrap();
        let settings_path = temp.path().join("settings.json");
        std::fs::write(
            &settings_path,
            serde_json::json!({
                "laser_verified_connection": {
                    "target": "/dev/cu.usbserial-OLD@115200",
                    "fields": {
                        "connection_mode": "serial",
                        "port": "/dev/cu.usbserial-OLD",
                        "baudrate": 115200
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        let host = laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap();
        assert!(
            host.api_service.verified_connection().is_some(),
            "应已从 settings.json 载入历史 verified_connection"
        );
        assert!(
            !host.api_service.is_laser_connected(),
            "未连接或已断开时 laser_connected 必须为 false"
        );
        assert!(
            active_laser_serial_ports(&host).is_empty(),
            "激光已明确断开且无在途任务时不得封锁历史 verified_connection 串口"
        );
    }
}
