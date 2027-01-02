//! OTA 接口：`GET/POST /xiaozhi/ota/`（协议见 `docs/developer/api-contracts/voice-device-ota.md`，固件下发见内置语音技术书 §5.10）。
//!
//! 设备开机时请求一次：登记设备；已允许的设备拿到 WebSocket 地址与 token，未允许的设备拿到地址但 token 为空，
//! 连接后会收到“请在电脑上允许”的提示。WebSocket 地址的主机名取自设备请求 OTA 时用的地址
//! （`Host` 请求头），保证设备能用同一个地址连回来。

use axum::Router;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use moss_xiaozhi_proto::{FirmwareOffer, OtaInfo, OtaReply};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;

use crate::{DeviceStatus, DeviceVisit, Shared, unix_now};

pub(crate) fn registration_error(context: &str, error: &str) -> crate::EventRecord {
    if error == laser_runtime::RuntimeDb::VOICE_DEVICE_CONFLICT_LIMIT {
        return crate::EventRecord::warn(
            crate::DiagCategory::Device,
            format!("{context}：已有 64 条身份冲突记录，本次争用的双方均未登记"),
        )
        .hint("请先把冒用设备移出网络，在设备列表中移除已核实的冲突记录，再让设备重连")
        .detail(error);
    }
    crate::EventRecord::error(
        crate::DiagCategory::Internal,
        format!("{context}：本机设备记录读写出错"),
    )
    .hint("重启 MOSS 再试；一直失败请导出诊断包反馈")
    .detail(error)
}

pub fn router(shared: Arc<Shared>) -> Router {
    let ota = post(ota_post)
        .layer(axum::middleware::from_fn(reject_origin))
        .get(ota_get);
    Router::new()
        .route("/xiaozhi/ota/", ota.clone())
        .route("/xiaozhi/ota", ota)
        .with_state(shared)
}

pub(crate) async fn reject_origin(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if request.headers().contains_key(axum::http::header::ORIGIN) {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({
                "error": "origin_not_allowed",
                "message": "设备接入拒绝浏览器跨源访问"
            })),
        )
            .into_response();
    }
    next.run(request).await
}

async fn ota_get() -> &'static str {
    "MOSS 内置语音服务：OTA 接口运行中"
}
/// 固定 mDNS 局域网主机名：小智设备填入 `http://moss.local:8003/xiaozhi/ota/` 后，换 Wi-Fi 无需重改地址。
pub const MDNS_HOST_LABEL: &str = "moss.local";

/// 判断 IPv4 地址或对应网卡是否属于代理 TUN、VPN 隧道或虚拟机桥接网卡。
pub fn is_virtual_or_tunnel_ipv4(if_name: &str, ip: Ipv4Addr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_link_local() || ip.is_broadcast() {
        return true;
    }
    let octets = ip.octets();
    // 198.18.0.0/15：Clash / Mihomo / Sing-box 等代理软件 TUN 虚拟网卡地址段
    if octets[0] == 198 && (octets[1] == 18 || octets[1] == 19) {
        return true;
    }
    // 100.64.0.0/10：Tailscale / ZeroTier 等 CGNAT 异地组网虚拟地址段
    if octets[0] == 100 && (octets[1] & 0xc0) == 64 {
        return true;
    }
    let lower = if_name.to_ascii_lowercase();
    const VIRTUAL_KEYWORDS: [&str; 18] = [
        "vmware",
        "vmnet",
        "vbox",
        "virtual",
        "vethernet",
        "wsl",
        "hyper-v",
        "docker",
        "tailscale",
        "zerotier",
        "clash",
        "mihomo",
        "sing-box",
        "wintun",
        "wireguard",
        "loopback",
        "npcap",
        "utun",
    ];
    VIRTUAL_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

fn interface_priority(if_name: &str, ip: Ipv4Addr) -> (u8, u8, u8) {
    let lower = if_name.to_ascii_lowercase();
    // 有线网口通常走固定 IP 且更稳定，双网卡（有线 + Wi-Fi）同时在线时优先于无线
    let name_rank = if lower.contains("以太网")
        || lower.contains("ethernet")
        || lower.starts_with("eth")
        || lower.starts_with("enp")
        || lower.starts_with("eno")
        || lower.starts_with("ens")
    {
        0
    } else if lower.contains("wlan")
        || lower.contains("wi-fi")
        || lower.contains("wifi")
        || lower.starts_with("wlp")
        || lower == "en0"
    {
        1
    } else if lower.starts_with("en") {
        2
    } else {
        3
    };
    let octets = ip.octets();
    // Windows 移动热点固定为 192.168.137.1，属于真实可用热点网关；其余 .1 结尾多为未命名的本地虚拟网桥
    let is_windows_hotspot = octets == [192, 168, 137, 1];
    let host_rank = if octets[3] != 1 || is_windows_hotspot {
        0
    } else {
        1
    };
    let private_rank = if ip.is_private() { 0 } else { 1 };
    (name_rank, host_rank, private_rank)
}

/// 询问系统路由表默认出网的真实 IPv4（只用于选路，不发送任何数据；代理 TUN 虚拟网卡会被过滤掉）。
fn default_route_ipv4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:80").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(v4) if !is_virtual_or_tunnel_ipv4("", v4) => Some(v4),
        _ => None,
    }
}

fn sort_lan_candidates(
    mut candidates: Vec<(String, Ipv4Addr)>,
    default_route: Option<Ipv4Addr>,
) -> Vec<Ipv4Addr> {
    candidates.sort_by_key(|(name, ip)| {
        let priority = interface_priority(name, *ip);
        // 只有可识别物理网卡（name_rank 为 0..=2）才享受默认出网口加分，避免未命中关键字的全隧道 VPN 抢排第一
        let route_rank = u8::from(!(priority.0 <= 2 && default_route == Some(*ip)));
        (route_rank, priority, ip.octets())
    });
    let mut result = Vec::with_capacity(candidates.len());
    for (_, ip) in candidates {
        if !result.contains(&ip) {
            result.push(ip);
        }
    }
    result
}

/// 枚举本机所有真实局域网 IPv4 地址（已排除 Clash TUN、Tailscale、VMware 等虚拟网卡，
/// 优先系统默认出网口，代理接管默认路由时按有线优先、再无线排序）。
pub fn lan_ipv4_addrs() -> Vec<Ipv4Addr> {
    let Ok(interfaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let candidates: Vec<(String, Ipv4Addr)> = interfaces
        .into_iter()
        .filter(|iface| !iface.is_loopback())
        .filter_map(|iface| match iface.ip() {
            IpAddr::V4(v4) if !is_virtual_or_tunnel_ipv4(&iface.name, v4) => Some((iface.name, v4)),
            _ => None,
        })
        .collect();
    sort_lan_candidates(candidates, default_route_ipv4())
}

/// 本机用于局域网通信的首选地址（只用于选路，不发送任何数据；自动跳过 198.18.0.1 等虚拟网卡）。
pub fn local_ip() -> Option<IpAddr> {
    if let Some(ip) = lan_ipv4_addrs().into_iter().next() {
        return Some(IpAddr::V4(ip));
    }
    default_route_ipv4().map(IpAddr::V4)
}

/// 针对来访设备 `peer` 选择与其同网段的本机真实网卡地址。
pub fn local_ip_for_peer(peer: IpAddr) -> Option<IpAddr> {
    if !peer.is_loopback()
        && !peer.is_unspecified()
        && let Ok(socket) = UdpSocket::bind("0.0.0.0:0")
        && socket.connect(SocketAddr::new(peer, 80)).is_ok()
        && let Ok(local) = socket.local_addr()
    {
        match local.ip() {
            IpAddr::V4(v4) if !is_virtual_or_tunnel_ipv4("", v4) => {
                return Some(IpAddr::V4(v4));
            }
            IpAddr::V6(v6) if !v6.is_loopback() && !v6.is_unspecified() => {
                return Some(IpAddr::V6(v6));
            }
            _ => {}
        }
    }
    local_ip()
}

/// 在局域网物理网卡上启动 `moss.local.` mDNS 广播，使小智固定填写 `http://moss.local:8003/xiaozhi/ota/` 即可跨 Wi-Fi 自动解析。
pub(crate) fn start_mdns_responder(http_port: u16, ws_port: u16) -> Option<mdns_sd::ServiceDaemon> {
    let ips = lan_ipv4_addrs();
    if ips.is_empty() {
        return None;
    }
    let daemon = mdns_sd::ServiceDaemon::new().ok()?;
    let _ = daemon.disable_interface(mdns_sd::IfKind::All);
    for ip in &ips {
        let _ = daemon.enable_interface(IpAddr::V4(*ip));
    }
    let ip_addrs: Vec<IpAddr> = ips.iter().copied().map(IpAddr::V4).collect();
    let host_fqdn = format!("{MDNS_HOST_LABEL}.");
    if let Ok(http_info) = mdns_sd::ServiceInfo::new(
        "_http._tcp.local.",
        "moss-xiaozhi-ota",
        &host_fqdn,
        &ip_addrs[..],
        http_port,
        None,
    ) {
        let _ = daemon.register(http_info);
    }
    let _ = ws_port;
    Some(daemon)
}
/// 从 `Host` 请求头取主机名（去掉端口，保留 IPv6 方括号）。
pub(crate) fn host_without_port(host: &str) -> Option<String> {
    let host = host.trim();
    if host.is_empty() {
        return None;
    }
    if let Some(rest) = host.strip_prefix('[') {
        let (inner, after) = rest.split_once(']')?;
        inner.parse::<std::net::Ipv6Addr>().ok()?;
        if !after.is_empty() {
            let port = after.strip_prefix(':')?;
            if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
        }
        return Some(format!("[{inner}]"));
    }
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name,
        _ => host,
    };
    let valid = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    (valid && !name.is_empty()).then(|| name.to_owned())
}

fn timezone_offset_minutes() -> i32 {
    crate::local_utc_offset_minutes()
}

async fn ota_post(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    let info = match OtaInfo::from_request(header, &body) {
        Ok(info) => info,
        Err(error) => {
            shared.state.event(
                crate::EventRecord::warn(
                    crate::DiagCategory::Firmware,
                    format!("OTA 请求被拒绝（{}）：设备开机上报的信息不完整", peer.ip()),
                )
                .hint("设备固件发来的 OTA 请求缺少必要字段：换用标准小智固件，或检查自编固件")
                .detail(&error),
            );
            return (StatusCode::BAD_REQUEST, error).into_response();
        }
    };
    let visit = DeviceVisit {
        device_id: info.device_id.clone(),
        client_id: info.client_id.clone(),
        model: info.model.clone(),
        firmware_version: info.version.clone(),
        ip: peer.ip().to_string(),
    };
    // 登记、授权核对与快照都走本地 SQLite（同步锁）：放到阻塞线程，不占 tokio 工作线程。
    let registry = shared.registry.clone();
    let registered = tokio::task::spawn_blocking(move || {
        let status = registry.seen(&visit)?;
        // 同 Device-Id 的冒用者也可能从 seen 拿到 Allowed，必须再核对 Client-Id。
        let grant = if status == DeviceStatus::Allowed {
            registry
                .authorize_http(&visit.device_id, &visit.client_id)
                .ok()
                .flatten()
        } else {
            None
        };
        if let Some(grant) = grant {
            registry.bound_ota(&visit, grant, &body);
        }
        Ok::<_, String>((status, grant.is_some()))
    })
    .await
    .unwrap_or_else(|error| Err(format!("登记任务失败：{error}")));
    let (status, bound) = match registered {
        Ok(registered) => registered,
        Err(error) => {
            shared
                .state
                .event(registration_error("OTA 登记设备失败", &error));
            if error == laser_runtime::RuntimeDb::VOICE_DEVICE_CONFLICT_LIMIT {
                return (StatusCode::CONFLICT, error).into_response();
            }
            return (StatusCode::INTERNAL_SERVER_ERROR, "设备登记失败").into_response();
        }
    };
    let raw_host = header("host").as_deref().and_then(host_without_port);
    let host = match raw_host.as_deref() {
        Some(h) if h.eq_ignore_ascii_case("localhost") || h == "0.0.0.0" => {
            local_ip_for_peer(peer.ip())
                .map(|ip| ip.to_string())
                .unwrap_or_else(|| "127.0.0.1".into())
        }
        Some(h) if h.to_ascii_lowercase().ends_with(".local") => {
            if !peer.ip().is_loopback() {
                local_ip_for_peer(peer.ip())
                    .map(|ip| ip.to_string())
                    .unwrap_or_else(|| h.to_owned())
            } else {
                h.to_owned()
            }
        }
        Some(h) => h.to_owned(),
        None => local_ip_for_peer(peer.ip())
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "127.0.0.1".into()),
    };
    // 仅在设备已允许且 Client-Id 与绑定记录一致（bound）时签发 token 与 MQTT 配置，防止仅凭 MAC 冒领签名或探测
    let token = if bound {
        shared
            .signer
            .issue(&info.client_id, &info.device_id, unix_now())
    } else {
        String::new()
    };
    // NV17：只对已允许的设备核对上报版本、下发用户确认过的推送。
    // 2026-11-05：同快照，要求 Client-Id 与绑定记录一致，冒用者上报的版本不会把推送记为已升级。
    let firmware = match (&shared.config.firmware, bound) {
        (Some(host), true) => {
            let host = host.clone();
            let (device, version, elf) = (
                info.device_id.clone(),
                info.version.clone(),
                info.elf_sha256.clone(),
            );
            tokio::task::spawn_blocking(move || {
                let current = crate::firmware::DeviceFirmware {
                    version: &version,
                    elf_sha256: elf.as_deref(),
                };
                host.reported(&device, &current);
                host.offer(&device, &current)
            })
            .await
            .ok()
            .flatten()
        }
        _ => None,
    };
    if let Some(push) = &firmware {
        shared.state.event(crate::EventRecord::info(
            crate::DiagCategory::Firmware,
            format!(
                "OTA：向设备 {} 下发固件 {}（用户已确认推送{}）",
                info.device_id,
                push.version,
                if push.force {
                    "；内容与设备当前固件不同但版本号不更新，按强制安装下发"
                } else {
                    ""
                }
            ),
        ));
    }
    shared.state.event(format!(
        "OTA：设备 {}（{}，固件 {}）{}",
        info.device_id,
        info.model,
        info.version,
        match status {
            DeviceStatus::Allowed if bound => "已允许，已下发连接地址与 token",
            DeviceStatus::Allowed => "设备编号已登记但 Client-Id 不一致，未下发 token",
            DeviceStatus::Pending => "待允许：允许后直接唤醒即可",
            DeviceStatus::Revoked => "已撤销，不下发 token",
        }
    ));
    let reply = OtaReply {
        websocket_url: format!("ws://{host}:{}/xiaozhi/v1/", shared.ws_port),
        token: token.clone(),
        protocol_version: shared.config.protocol_version,
        now_ms: unix_now().saturating_mul(1000),
        timezone_offset_minutes: timezone_offset_minutes(),
        current_version: info.version,
        // n71 常连模式：只给已允许且 Client-Id 绑定一致、拿到 token 的设备；MQTT 用户名是设备编号，密码就是同一个 token
        mqtt: shared
            .mqtt_ports
            .filter(|_| bound && !token.is_empty())
            .map(|ports| moss_xiaozhi_proto::ota::MqttOffer {
                endpoint: format!("{host}:{}", ports.port),
                client_id: info.client_id.clone(),
                username: info.device_id.clone(),
                password: token.clone(),
                publish_topic: crate::mqtt::PUBLISH_TOPIC.into(),
                keepalive: u32::from(crate::mqtt::KEEPALIVE_SECS),
            }),
        firmware: firmware.map(|push| FirmwareOffer {
            version: push.version,
            url: format!(
                "http://{host}:{}/xiaozhi/firmware/{}.bin",
                shared.http_port, push.token
            ),
            force: push.force,
        }),
    };
    axum::Json(reply.to_json()).into_response()
}

#[cfg(test)]
mod tests {
    use super::{host_without_port, is_virtual_or_tunnel_ipv4, sort_lan_candidates};
    use std::net::Ipv4Addr;

    #[test]
    fn host_header_parsing() {
        assert_eq!(
            host_without_port("192.168.1.5:8003").as_deref(),
            Some("192.168.1.5")
        );
        assert_eq!(
            host_without_port("moss.local:8003").as_deref(),
            Some("moss.local")
        );
        assert_eq!(host_without_port("moss-pc").as_deref(), Some("moss-pc"));
        assert_eq!(
            host_without_port("[fe80::1]:8003").as_deref(),
            Some("[fe80::1]")
        );
        assert_eq!(host_without_port(""), None);
        assert_eq!(host_without_port("evil/host:80"), None);
        // 畸形方括号 Host（非合法 IPv6 或 ] 后尾随非法字符）必须拒绝
        assert_eq!(host_without_port("[evil.example/p?x=1#]:8003"), None);
        assert_eq!(host_without_port("[fe80::1]evil:8003"), None);
        assert_eq!(host_without_port("[fe80::1]:abc"), None);
        assert_eq!(host_without_port("[::1]"), Some("[::1]".to_owned()));
    }

    #[test]
    fn virtual_and_tunnel_interfaces_are_filtered_out() {
        // Clash / Sing-box TUN 虚拟网卡 (198.18.0.0/15) 必须被过滤
        assert!(is_virtual_or_tunnel_ipv4(
            "Meta",
            Ipv4Addr::new(198, 18, 0, 1)
        ));
        assert!(is_virtual_or_tunnel_ipv4(
            "utun3",
            Ipv4Addr::new(198, 19, 1, 1)
        ));
        // Tailscale CGNAT (100.64.0.0/10) 必须被过滤
        assert!(is_virtual_or_tunnel_ipv4(
            "Tailscale",
            Ipv4Addr::new(100, 101, 50, 60)
        ));
        // VMware 虚拟网卡必须被过滤
        assert!(is_virtual_or_tunnel_ipv4(
            "VMware Network Adapter VMnet8",
            Ipv4Addr::new(192, 168, 51, 1)
        ));
        // 真实 WLAN 局域网地址保留
        assert!(!is_virtual_or_tunnel_ipv4(
            "WLAN",
            Ipv4Addr::new(10, 12, 19, 12)
        ));
        assert!(!is_virtual_or_tunnel_ipv4(
            "Wi-Fi",
            Ipv4Addr::new(192, 168, 1, 105)
        ));
    }

    #[test]
    fn lan_ip_sorting_prefers_default_route_then_wired_over_wifi() {
        let wired = Ipv4Addr::new(192, 168, 8, 127);
        let wifi = Ipv4Addr::new(192, 168, 8, 249);
        let mac_usb_eth = Ipv4Addr::new(192, 168, 8, 88);

        // 代理 TUN 接管默认路由（default_route = None）时，Windows 有线口优先于无线口
        let sorted =
            sort_lan_candidates(vec![("WLAN".into(), wifi), ("以太网".into(), wired)], None);
        assert_eq!(sorted, vec![wired, wifi]);

        // 英文 Ethernet / Linux enp* 同样优先于 Wi-Fi
        let sorted_en = sort_lan_candidates(
            vec![("Wi-Fi".into(), wifi), ("Ethernet".into(), wired)],
            None,
        );
        assert_eq!(sorted_en, vec![wired, wifi]);

        // 系统明确走某张物理网卡（如 macOS 扩展坞有线口 en5）时，默认出网口排第一
        let sorted_route = sort_lan_candidates(
            vec![("en0".into(), wifi), ("en5".into(), mac_usb_eth)],
            Some(mac_usb_eth),
        );
        assert_eq!(sorted_route, vec![mac_usb_eth, wifi]);

        // 全隧道 VPN（名字不在 VIRTUAL_KEYWORDS 里，如 NordLynx）接管默认路由时，不得压过物理无线/有线网卡
        let vpn = Ipv4Addr::new(10, 5, 0, 2);
        let wlan_ip = Ipv4Addr::new(192, 168, 1, 23);
        let sorted_vpn = sort_lan_candidates(
            vec![("NordLynx".into(), vpn), ("WLAN".into(), wlan_ip)],
            Some(vpn),
        );
        assert_eq!(sorted_vpn, vec![wlan_ip, vpn]);

        // 同 IP 去重保持排序
        let deduped = sort_lan_candidates(
            vec![
                ("WLAN".into(), wifi),
                ("以太网".into(), wired),
                ("以太网".into(), wired),
            ],
            None,
        );
        assert_eq!(deduped, vec![wired, wifi]);
    }
}
