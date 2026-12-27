use super::*;
use moss_voice_server::{SNAPSHOT_HELLO, SNAPSHOT_INFO_LIVE, SNAPSHOT_LISTEN, SNAPSHOT_STATUS};

const DEVICE: &str = "ota-grace";
const CLIENT: &str = "bound-client";
const OLD: &str = r#"{"board":{"type":"old"}}"#;

fn check_ota(body: &str, expected: &str) {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let registry = Arc::new(DbRegistry {
        db: host.db.clone(),
        host: host.clone(),
        settings_file: builtin.settings_file(),
        chat_log_enabled: builtin.debug_trace_enabled.clone(),
        chat_log_epoch: builtin.chat_log_epoch.clone(),
    });
    let server = VoiceServer::start(
        ServerConfig {
            bind: std::net::Ipv4Addr::LOCALHOST.into(),
            ws_port: 0,
            http_port: 0,
            ..Default::default()
        },
        registry.clone(),
    )
    .unwrap();
    let http = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();
    let ota = |client: &str, report: &str| {
        let reply: Value = http
            .post(format!(
                "http://127.0.0.1:{}/xiaozhi/ota/",
                server.http_port()
            ))
            .header("Device-Id", DEVICE)
            .header("Client-Id", client)
            .body(report.to_owned())
            .send()
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .unwrap();
        !reply["websocket"]["token"].as_str().unwrap().is_empty()
    };
    let row = || {
        host.db
            .lock()
            .unwrap()
            .voice_device(DEVICE)
            .unwrap()
            .unwrap()
    };
    let grace = || registry.allow_tokenless_session(DEVICE, CLIENT);
    let snapshots = || {
        let r = row();
        (
            r.info_json,
            r.info_at,
            r.hello_json,
            r.hello_at,
            r.status_json,
            r.status_at,
            r.listen_json,
            r.listen_at,
        )
    };

    assert!(!ota(CLIENT, body));
    assert_eq!(snapshots(), Default::default());
    builtin.set_device_status(DEVICE, "allowed").unwrap();
    assert!(grace());
    assert!(ota(CLIENT, OLD));
    assert!(!grace());
    assert_eq!(row().info_json.as_deref(), Some(OLD));
    let before = snapshots();
    let old_grant = row().decided_at.unwrap();
    builtin.set_device_status(DEVICE, "revoked").unwrap();
    assert!(!ota(CLIENT, body));
    assert_eq!(snapshots(), before);
    builtin.set_device_status(DEVICE, "allowed").unwrap();
    assert!(grace());
    // 上次核验通过的 OTA 如延迟到重新允许后写入，不得关闭本次宽限期。
    assert!(
        !host
            .db
            .lock()
            .unwrap()
            .voice_device_bound_ota(DEVICE, CLIENT, old_grant, body, now(),)
            .unwrap()
    );
    assert!(!ota("spoof", body));
    assert_eq!(snapshots(), before);
    assert!(grace());

    for kind in [
        SNAPSHOT_HELLO,
        SNAPSHOT_STATUS,
        SNAPSHOT_LISTEN,
        SNAPSHOT_INFO_LIVE,
    ] {
        for rejected in ["", &"x".repeat(8193)] {
            registry.device_snapshot(DEVICE, kind, rejected);
            assert_eq!(snapshots(), before);
            assert!(grace());
        }
    }
    assert!(ota(CLIENT, body));
    assert_eq!(row().info_json.as_deref(), Some(expected));
    assert!(!grace(), "绑定 OTA 已签发 token，仍允许免令牌直连");
}

#[test]
fn bound_ota_at_snapshot_limit_updates_info_and_closes_grace() {
    let body = format!(r#"{{"x":"{}"}}"#, "x".repeat(8192 - 8));
    check_ota(&body, &body);
}

#[test]
fn oversized_bound_ota_keeps_info_and_closes_grace() {
    check_ota(&format!(r#"{{"x":"{}"}}"#, "x".repeat(8193 - 8)), OLD);
}

#[test]
fn empty_bound_ota_keeps_info_and_closes_grace() {
    check_ota("", OLD);
}
