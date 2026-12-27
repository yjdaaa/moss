//! 局域网 MJPEG 摄像头端点安全校验与受限 HTTP 客户端（Phase 2 / r118）。
//!
//! 安全边界（全部默认拒绝）：
//! - 仅允许规范点分十进制 IPv4（解析前逐段检验，阻止十六进制/八进制/整数/短格式/IPv6/域名/DNS 重绑定）；
//! - 仅允许 RFC1918 私网且归属本机有效局域网网卡直连子网的目标（排除本机网卡 IP、网络地址、广播地址、回环、169.254.0.0/16、CGNAT、VPN/TUN 隧道接口，并经内核路由表复核出站接口）；
//! - 仅允许固定端口（80 / 81 / 8080 / 8081 / 443 / 8443）与固定路径（/video / /videofeed / /stream / /live / /mjpeg / /mjpeg/1 / /cam.mjpeg）；
//! - 禁止 URL 内嵌凭据、查询参数、片段、反斜杠、控制字符与百分号编码；
//! - 仅 HTTPS 允许携带 Basic Auth，明文 HTTP 只支持匿名流；
//! - 独立 `reqwest::Client`：禁代理、禁跳转、禁重试、不转发 MOSS 鉴权/来源头。

use std::net::Ipv4Addr;
use std::time::Duration;

use reqwest::header::{ACCEPT, HeaderMap, HeaderValue, USER_AGENT};

pub(crate) const ALLOWED_PORTS: &[u16] = &[80, 81, 8080, 8081, 443, 8443];
pub(crate) const ALLOWED_PATHS: &[&str] = &[
    "/video",
    "/videofeed",
    "/stream",
    "/live",
    "/mjpeg",
    "/mjpeg/1",
    "/cam.mjpeg",
];
pub(crate) const MAX_CAMERA_URL_LEN: usize = 512;
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraScheme {
    Http,
    Https,
}

impl CameraScheme {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }

    pub(crate) fn default_port(self) -> u16 {
        match self {
            Self::Http => 80,
            Self::Https => 443,
        }
    }
}

/// 经过严格白名单校验后的规范化局域网 MJPEG 端点。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedCameraEndpoint {
    pub(crate) scheme: CameraScheme,
    pub(crate) ip: Ipv4Addr,
    pub(crate) port: u16,
    pub(crate) path: String,
    pub(crate) canonical_url: String,
    pub(crate) endpoint_sha256: String,
}

impl ValidatedCameraEndpoint {
    pub fn scheme(&self) -> CameraScheme {
        self.scheme
    }
    pub fn canonical_url(&self) -> &str {
        &self.canonical_url
    }
    pub fn endpoint_sha256(&self) -> &str {
        &self.endpoint_sha256
    }
}

/// 本机一张有效局域网网卡的 IPv4 与子网掩码。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalLanSubnet {
    pub local_ip: Ipv4Addr,
    pub netmask: Ipv4Addr,
}

impl LocalLanSubnet {
    /// 校验子网掩码连续、非 `/0`、非 `/32`，且不宽于其所属 RFC1918 私网超网（防止 `/1` 或 `/8` VPN 掩码绕过子网边界）。
    fn is_valid_rfc1918_mask(self) -> bool {
        if !is_rfc1918_private_ipv4(self.local_ip) {
            return false;
        }
        let mask = u32::from(self.netmask);
        if mask == 0 || mask == u32::MAX || (!mask).wrapping_add(1).count_ones() != 1 {
            return false;
        }
        let [a, b, _, _] = self.local_ip.octets();
        let min_mask = if a == 10 {
            0xFF00_0000u32 // /8
        } else if a == 172 && (16..=31).contains(&b) {
            0xFFF0_0000u32 // /12
        } else if a == 192 && b == 168 {
            0xFFFF_0000u32 // /16
        } else {
            return false;
        };
        mask >= min_mask
    }

    /// 判断目标 IP 是否为本子网的网络地址或定向广播地址（非 `/31` 点对点子网）。
    fn is_network_or_broadcast(self, target: Ipv4Addr) -> bool {
        if !self.is_valid_rfc1918_mask() {
            return false;
        }
        let mask = u32::from(self.netmask);
        if mask == 0xFFFF_FFFE {
            return false;
        }
        let network = u32::from(self.local_ip) & mask;
        let broadcast = network | !mask;
        let tgt = u32::from(target);
        tgt == network || tgt == broadcast
    }

    fn contains_peer(self, target: Ipv4Addr) -> bool {
        if !self.is_valid_rfc1918_mask() {
            return false;
        }
        let mask = u32::from(self.netmask);
        let local = u32::from(self.local_ip);
        let tgt = u32::from(target);
        if tgt == local {
            return false;
        }
        let network = local & mask;
        if (tgt & mask) != network {
            return false;
        }
        !self.is_network_or_broadcast(target)
    }
}

/// 局域网目标校验策略：生产模式始终枚举真实本机网卡；仅 `#[cfg(any(test, feature = "test-fixtures"))]` 可注入模拟子网或回环测试源。
#[derive(Debug, Clone, Default)]
pub enum CameraNetworkPolicy {
    #[default]
    SystemLan,
    #[cfg(any(test, feature = "test-fixtures"))]
    InjectedSubnets(Vec<LocalLanSubnet>),
    #[cfg(any(test, feature = "test-fixtures"))]
    TestLoopback { allowed_ports: Vec<u16> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraError {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl CameraError {
    pub fn new(status: u16, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    pub(crate) fn address_blocked(message: impl Into<String>) -> Self {
        Self::new(400, "camera_address_blocked", message)
    }
}

/// 是否为允许的 RFC1918 私网 IPv4（排除回环、169.254.0.0/16 链路本地、CGNAT、TUN、组播、广播、公网）。
pub(crate) fn is_rfc1918_private_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168)
}

/// 严格点分十进制 IPv4 解析：恰好 4 段十进制数字，每段 0..=255，禁止前导零、十六进制、八进制与缩写。
pub(crate) fn parse_strict_ipv4(host: &str) -> Option<Ipv4Addr> {
    let mut parts = host.split('.');
    let mut octets = [0u8; 4];
    for slot in &mut octets {
        let seg = parts.next()?;
        if seg.is_empty() || seg.len() > 3 || !seg.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if seg.len() > 1 && seg.starts_with('0') {
            return None;
        }
        *slot = seg.parse::<u8>().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(Ipv4Addr::from(octets))
}

/// 由 CIDR 前缀长度构造 IPv4 掩码（仅接受 `1..=31`，拒绝 `/0` 与 `/32`）。
pub(crate) fn mask_from_prefixlen(prefixlen: u8) -> Option<Ipv4Addr> {
    if !(1..=31).contains(&prefixlen) {
        return None;
    }
    let bits = u32::MAX.checked_shl(32 - u32::from(prefixlen))?;
    Some(Ipv4Addr::from(bits))
}

/// 跨平台计算网卡实际子网掩码：非 Windows 下若 `netmask` 为 `/0` 或 `/32`，回退由 `prefixlen` 还原。
#[cfg(any(not(windows), test))]
pub(crate) fn effective_ipv4_netmask_for_platform(
    netmask: Ipv4Addr,
    prefixlen: u8,
    prefer_prefixlen: bool,
) -> Ipv4Addr {
    if prefer_prefixlen {
        return mask_from_prefixlen(prefixlen).unwrap_or(netmask);
    }
    let mask_u32 = u32::from(netmask);
    if mask_u32 == 0 || mask_u32 == u32::MAX {
        return mask_from_prefixlen(prefixlen).unwrap_or(netmask);
    }
    netmask
}

/// 识别并排除 VPN / TUN / 代理 / 容器 / 虚拟机网桥等虚拟隧道网卡名称，避免把跨网 VPN 或虚机路由误认作本机直连局域网。
pub(crate) fn is_excluded_tunnel_interface(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    // Linux 容器网卡名为 `veth<id>`，而 Windows Hyper-V 外部虚拟交换机名为 `vEthernet (<名称>)`，
    // 故不能用裸 `"veth"` 前缀误伤 `vEthernet (External)`。
    if lower.starts_with("veth") && !lower.starts_with("vethernet") {
        return true;
    }
    const PREFIXES: &[&str] = &[
        "utun",
        "tun",
        "tap",
        "wg",
        "ppp",
        "ipsec",
        "gif",
        "stf",
        "llw",
        "awdl",
        "anpi",
        "bridge",
        "br-",
        "vmnet",
        "vboxnet",
        "docker",
        "virbr",
        "cni",
        "flannel",
        "podman",
        "zt",
        "tailscale",
    ];
    if PREFIXES.iter().any(|p| lower.starts_with(p)) {
        return true;
    }
    const SUBSTRINGS: &[&str] = &[
        "tailscale",
        "wireguard",
        "wintun",
        "openvpn",
        "tap-windows",
        "zerotier",
        "clash",
        "mihomo",
        "sing-box",
        "nordlynx",
        "mullvad",
        "cloudflare",
        "warp",
        "vpn",
        "vmware",
        "virtualbox",
        "vethernet (wsl",
        "vethernet (default switch",
    ];
    SUBSTRINGS.iter().any(|s| lower.contains(s))
}

/// Windows `IfType` 排除表：`IF_TYPE_PPP(23)`、`IF_TYPE_PROP_VIRTUAL(53)`、`IF_TYPE_TUNNEL(131)`。
#[cfg(any(windows, test))]
pub(crate) const EXCLUDED_WINDOWS_IF_TYPES: &[u32] = &[23, 53, 131];

/// 按网卡元数据（Windows `IfType`、驱动描述、友好名与是否存在 IPv4 网关）判断是否排除该接口；纯函数便于全平台单测。
/// 说明：`Hyper-V` 外部虚拟交换机（`vEthernet (<名称>)`）接管物理网卡并持有 IPv4 默认网关，必须保留；仅无网关的内部/宿主机交换机排除。
#[cfg(any(windows, test))]
pub(crate) fn is_excluded_adapter_metadata(
    friendly_name: &str,
    description: &str,
    if_type: Option<u32>,
    has_ipv4_gateway: bool,
) -> bool {
    if if_type.is_some_and(|t| EXCLUDED_WINDOWS_IF_TYPES.contains(&t)) {
        return true;
    }
    if is_excluded_tunnel_interface(friendly_name) || is_excluded_tunnel_interface(description) {
        return true;
    }
    description.to_ascii_lowercase().contains("hyper-v") && !has_ipv4_gateway
}

struct LanInterfaceSnapshot {
    all_local_ipv4s: Vec<Ipv4Addr>,
    lan_subnets: Vec<LocalLanSubnet>,
}

/// 单次网卡快照：同时收集全部本机 IPv4（含隧道/虚拟网卡，防止指向本机任何接口）与可用于直连局域网的非隧道私网子网；
/// 枚举失败一律 fail-closed 拒绝，避免分两次枚举产生竞态或漏判。
#[cfg(not(windows))]
fn system_lan_snapshot() -> Result<LanInterfaceSnapshot, CameraError> {
    let ifaces = if_addrs::get_if_addrs().map_err(|_| {
        CameraError::address_blocked("无法读取本机网卡列表，已按安全策略拒绝连接局域网摄像头")
    })?;
    let mut all_local_ipv4s = Vec::new();
    let mut lan_subnets = Vec::new();
    for iface in ifaces {
        if let if_addrs::IfAddr::V4(ref v4) = iface.addr {
            let ip = v4.ip;
            if !all_local_ipv4s.contains(&ip) {
                all_local_ipv4s.push(ip);
            }
            if iface.is_loopback() || is_excluded_tunnel_interface(&iface.name) {
                continue;
            }
            if is_rfc1918_private_ipv4(ip) {
                let netmask = effective_ipv4_netmask_for_platform(v4.netmask, v4.prefixlen, false);
                let subnet = LocalLanSubnet {
                    local_ip: ip,
                    netmask,
                };
                if !lan_subnets.contains(&subnet) {
                    lan_subnets.push(subnet);
                }
            }
        }
    }
    Ok(LanInterfaceSnapshot {
        all_local_ipv4s,
        lan_subnets,
    })
}

/// Windows 专有快照：调用 `GetAdaptersAddresses` 读取 `IfType` 与 `Description`，
/// 防止 WireGuard/OpenVPN/VMware 等用户可改名的 `FriendlyName` 绕过隧道网卡排除。
#[cfg(windows)]
fn system_lan_snapshot() -> Result<LanInterfaceSnapshot, CameraError> {
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NO_DATA, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_INCLUDE_PREFIX, GAA_FLAG_SKIP_ANYCAST,
        GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses,
        IF_TYPE_SOFTWARE_LOOPBACK, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    unsafe fn wide_ptr_to_string(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        unsafe {
            while *ptr.add(len) != 0 {
                len += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
        }
    }

    let flags = GAA_FLAG_INCLUDE_PREFIX
        | GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    let mut buf_len: u32 = 15 * 1024;
    let mut buf: Vec<u64> = Vec::new();
    let mut status = ERROR_BUFFER_OVERFLOW;
    for _ in 0..4 {
        let u64_len = (buf_len as usize)
            .div_ceil(std::mem::size_of::<u64>())
            .max(1);
        buf.resize(u64_len, 0);
        // SAFETY: `buf` 按 8 字节对齐分配且实际字节容量 >= `buf_len`，指针在本次调用期间有效。
        status = unsafe {
            GetAdaptersAddresses(
                AF_INET as u32,
                flags,
                std::ptr::null(),
                buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut buf_len,
            )
        };
        if status != ERROR_BUFFER_OVERFLOW {
            break;
        }
    }
    if status == ERROR_NO_DATA {
        return Ok(LanInterfaceSnapshot {
            all_local_ipv4s: Vec::new(),
            lan_subnets: Vec::new(),
        });
    }
    if status != NO_ERROR {
        return Err(CameraError::address_blocked(
            "无法读取本机网卡列表，已按安全策略拒绝连接局域网摄像头",
        ));
    }

    let mut all_local_ipv4s = Vec::new();
    let mut lan_subnets = Vec::new();
    let mut adapter = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while !adapter.is_null() {
        // SAFETY: `GetAdaptersAddresses` 返回 `NO_ERROR`，链表节点在 `buf` 存活期间有效。
        let node = unsafe { &*adapter };
        let friendly = unsafe { wide_ptr_to_string(node.FriendlyName) };
        let description = unsafe { wide_ptr_to_string(node.Description) };
        let is_loopback = node.IfType == IF_TYPE_SOFTWARE_LOOPBACK;
        let has_ipv4_gateway = !node.FirstGatewayAddress.is_null();
        let excluded = is_loopback
            || is_excluded_adapter_metadata(
                &friendly,
                &description,
                Some(node.IfType),
                has_ipv4_gateway,
            );

        let mut unicast = node.FirstUnicastAddress;
        while !unicast.is_null() {
            // SAFETY: 同上，单播地址节点在 `buf` 存活期间有效。
            let uaddr = unsafe { &*unicast };
            let sock_len = uaddr.Address.iSockaddrLength as usize;
            if !uaddr.Address.lpSockaddr.is_null() && sock_len >= std::mem::size_of::<SOCKADDR_IN>()
            {
                let sin = unsafe { &*(uaddr.Address.lpSockaddr as *const SOCKADDR_IN) };
                if sin.sin_family == AF_INET {
                    let octets = unsafe { sin.sin_addr.S_un.S_un_b };
                    let ip = Ipv4Addr::new(octets.s_b1, octets.s_b2, octets.s_b3, octets.s_b4);
                    if !all_local_ipv4s.contains(&ip) {
                        all_local_ipv4s.push(ip);
                    }
                    if !excluded
                        && !ip.is_loopback()
                        && is_rfc1918_private_ipv4(ip)
                        && let Some(netmask) = mask_from_prefixlen(uaddr.OnLinkPrefixLength)
                    {
                        let subnet = LocalLanSubnet {
                            local_ip: ip,
                            netmask,
                        };
                        if !lan_subnets.contains(&subnet) {
                            lan_subnets.push(subnet);
                        }
                    }
                }
            }
            unicast = uaddr.Next;
        }
        adapter = node.Next;
    }
    Ok(LanInterfaceSnapshot {
        all_local_ipv4s,
        lan_subnets,
    })
}

/// 通过内核路由表（无包外发的 UDP `connect`）复核目标 IP 的实际出站源地址确实落在已放行的直连局域网接口上。
fn verify_outbound_lan_route(
    target: Ipv4Addr,
    port: u16,
    matching_subnets: &[LocalLanSubnet],
) -> Result<(), CameraError> {
    let sock = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
        .map_err(|_| CameraError::address_blocked("无法校验局域网出站路由，已拒绝连接"))?;
    sock.connect((target, port)).map_err(|_| {
        CameraError::address_blocked("目标 IP 不可经由本机直连局域网路由到达，已拦截")
    })?;
    let Ok(std::net::SocketAddr::V4(local_v4)) = sock.local_addr() else {
        return Err(CameraError::address_blocked(
            "无法确认目标 IP 的局域网出站接口，已拦截",
        ));
    };
    let src_ip = *local_v4.ip();
    if !matching_subnets.iter().any(|sub| sub.local_ip == src_ip) {
        return Err(CameraError::address_blocked(
            "目标 IP 的实际出站网卡不是允许的直连局域网接口（可能经由 VPN/隧道路由），已拦截",
        ));
    }
    Ok(())
}

/// 按严格白名单校验并规范化局域网 MJPEG 地址（保存配置与每次建立连接时各调用一次）。
pub fn validate_camera_endpoint(
    raw_url: &str,
    policy: &CameraNetworkPolicy,
) -> Result<ValidatedCameraEndpoint, CameraError> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_CAMERA_URL_LEN {
        return Err(CameraError::address_blocked(
            "视频地址不能为空，且长度不能超过 512 字符",
        ));
    }
    if trimmed
        .bytes()
        .any(|b| !b.is_ascii() || b <= 0x20 || b == 0x7F)
    {
        return Err(CameraError::address_blocked(
            "视频地址包含空白、控制字符或非 ASCII 字符",
        ));
    }
    if trimmed.contains('\\')
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains('@')
        || trimmed.contains('%')
    {
        return Err(CameraError::address_blocked(
            "视频地址不允许包含账号密码、查询参数、锚点、反斜杠或百分号编码",
        ));
    }

    let (scheme, rest) = if let Some(r) = trimmed.strip_prefix("http://") {
        (CameraScheme::Http, r)
    } else if let Some(r) = trimmed.strip_prefix("https://") {
        (CameraScheme::Https, r)
    } else if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("http://") {
        (CameraScheme::Http, &trimmed[7..])
    } else if trimmed.len() >= 8 && trimmed[..8].eq_ignore_ascii_case("https://") {
        (CameraScheme::Https, &trimmed[8..])
    } else {
        return Err(CameraError::address_blocked(
            "仅支持 http:// 或 https:// 局域网视频地址（例如 http://<device-ip>:81/stream）",
        ));
    };

    let Some((authority, path_tail)) = rest.split_once('/') else {
        return Err(CameraError::address_blocked(
            "视频地址必须包含固定视频路径（仅支持 /video、/videofeed、/stream、/live、/mjpeg、/mjpeg/1、/cam.mjpeg）",
        ));
    };
    let path = format!("/{path_tail}");
    if !ALLOWED_PATHS.contains(&path.as_str()) {
        return Err(CameraError::address_blocked(
            "视频路径不在允许范围内（仅支持 /video、/videofeed、/stream、/live、/mjpeg、/mjpeg/1、/cam.mjpeg）",
        ));
    }
    if authority.is_empty() || authority.contains('[') || authority.contains(']') {
        return Err(CameraError::address_blocked(
            "首版仅支持局域网 IPv4 地址，不支持 IPv6 或空主机名",
        ));
    }

    let (host_raw, port) = match authority.split_once(':') {
        Some((h, p)) => {
            if p.is_empty()
                || p.len() > 5
                || p.starts_with('0')
                || !p.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(CameraError::address_blocked("端口号格式不合法"));
            }
            let parsed_port = p
                .parse::<u16>()
                .map_err(|_| CameraError::address_blocked("端口号超出范围"))?;
            (h, parsed_port)
        }
        None => (authority, scheme.default_port()),
    };

    let Some(ip) = parse_strict_ipv4(host_raw) else {
        return Err(CameraError::address_blocked(
            "主机必须为标准点分十进制局域网 IPv4（首版不支持域名、.local 或非常规 IP 写法）",
        ));
    };

    validate_ip_and_port(ip, port, policy)?;

    let canonical_url = if port == scheme.default_port() {
        format!("{}://{}{}", scheme.as_str(), ip, path)
    } else {
        format!("{}://{}:{}{}", scheme.as_str(), ip, port, path)
    };

    // 纵深防御：再交标准 URL 解析器复核全部组成字段完全一致
    let parsed = url::Url::parse(&canonical_url)
        .map_err(|_| CameraError::address_blocked("视频地址格式无法解析"))?;
    if parsed.scheme() != scheme.as_str()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.path() != path
        || parsed.port_or_known_default() != Some(port)
        || parsed.host_str() != Some(ip.to_string().as_str())
    {
        return Err(CameraError::address_blocked("视频地址规范化校验未通过"));
    }

    let endpoint_sha256 = crate::sha256_hex(canonical_url.as_bytes());
    Ok(ValidatedCameraEndpoint {
        scheme,
        ip,
        port,
        path,
        canonical_url,
        endpoint_sha256,
    })
}

fn validate_ip_and_port(
    ip: Ipv4Addr,
    port: u16,
    policy: &CameraNetworkPolicy,
) -> Result<(), CameraError> {
    match policy {
        CameraNetworkPolicy::SystemLan => {
            if !ALLOWED_PORTS.contains(&port) {
                return Err(CameraError::address_blocked(
                    "端口不在允许范围内（仅支持 80、81、8080、8081、443、8443）",
                ));
            }
            if !is_rfc1918_private_ipv4(ip) {
                return Err(CameraError::address_blocked(
                    "仅允许访问局域网私网 IPv4（10.x / 172.16-31.x / 192.168.x），已拦截公网、回环及保留地址",
                ));
            }
            let snapshot = system_lan_snapshot()?;
            if snapshot.all_local_ipv4s.contains(&ip) {
                return Err(CameraError::address_blocked(
                    "不允许将本机自身 IP 作为局域网摄像头上游地址",
                ));
            }
            if snapshot
                .lan_subnets
                .iter()
                .any(|sub| sub.is_network_or_broadcast(ip))
            {
                return Err(CameraError::address_blocked(
                    "目标 IP 属于本机直连子网的网络地址或广播地址，已拦截",
                ));
            }
            let matching_subnets: Vec<LocalLanSubnet> = snapshot
                .lan_subnets
                .iter()
                .copied()
                .filter(|sub| sub.contains_peer(ip))
                .collect();
            if matching_subnets.is_empty() {
                return Err(CameraError::address_blocked(
                    "目标 IP 不在本机当前直连的局域网子网内（或为网络/广播地址），已拦截",
                ));
            }
            verify_outbound_lan_route(ip, port, &matching_subnets)?;
            Ok(())
        }
        #[cfg(any(test, feature = "test-fixtures"))]
        CameraNetworkPolicy::InjectedSubnets(subnets) => {
            if !ALLOWED_PORTS.contains(&port) {
                return Err(CameraError::address_blocked(
                    "端口不在允许范围内（仅支持 80、81、8080、8081、443、8443）",
                ));
            }
            if !is_rfc1918_private_ipv4(ip) {
                return Err(CameraError::address_blocked(
                    "仅允许访问局域网私网 IPv4（10.x / 172.16-31.x / 192.168.x），已拦截公网、回环及保留地址",
                ));
            }
            if subnets.iter().any(|s| s.local_ip == ip) {
                return Err(CameraError::address_blocked(
                    "不允许将本机自身 IP 作为局域网摄像头上游地址",
                ));
            }
            if subnets.iter().any(|sub| sub.is_network_or_broadcast(ip)) {
                return Err(CameraError::address_blocked(
                    "目标 IP 属于本机直连子网的网络地址或广播地址，已拦截",
                ));
            }
            if !subnets.iter().any(|sub| sub.contains_peer(ip)) {
                return Err(CameraError::address_blocked(
                    "目标 IP 不在本机当前直连的局域网子网内（或为网络/广播地址），已拦截",
                ));
            }
            Ok(())
        }
        #[cfg(any(test, feature = "test-fixtures"))]
        CameraNetworkPolicy::TestLoopback { allowed_ports } => {
            if !ip.is_loopback() {
                return Err(CameraError::address_blocked("测试模式仅允许回环模拟源地址"));
            }
            if !allowed_ports.contains(&port) && !ALLOWED_PORTS.contains(&port) {
                return Err(CameraError::address_blocked("端口不在测试白名单内"));
            }
            Ok(())
        }
    }
}

/// 构造受限异步 `reqwest::Client`：禁代理、禁跳转、禁重试、无连接池复用、3 秒建连超时。
pub(crate) fn build_restricted_camera_client() -> Result<reqwest::Client, CameraError> {
    let mut headers = HeaderMap::new();
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("multipart/x-mixed-replace, image/jpeg;q=0.9"),
    );
    let ua = format!("moss/{}", env!("CARGO_PKG_VERSION"));
    if let Ok(val) = HeaderValue::from_str(&ua) {
        headers.insert(USER_AGENT, val);
    }
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(CONNECT_TIMEOUT)
        .pool_max_idle_per_host(0)
        .default_headers(headers)
        .build()
        .map_err(|_| CameraError::new(502, "camera_unreachable", "无法初始化摄像头网络客户端"))
}

/// 沿错误源链识别 TLS 证书校验失败（避免误报为“设备未开机/地址错误”且不放宽证书校验）。
fn is_tls_certificate_error(err: &reqwest::Error) -> bool {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(node) = current {
        let msg = node.to_string().to_ascii_lowercase();
        if msg.contains("invalid peer certificate")
            || msg.contains("unknown issuer")
            || msg.contains("self-signed")
            || msg.contains("certificate verify failed")
            || msg.contains("not valid for name")
            || msg.contains("certificate expired")
            || msg.contains("certificate is not valid")
            || msg.contains("no certificates presented")
        {
            return true;
        }
        current = node.source();
    }
    false
}

/// 将 `reqwest` 底层错误折叠为固定脱敏中文提示与错误码，不回显上游 URL 或原始底层细节。
pub fn map_reqwest_error(err: &reqwest::Error) -> CameraError {
    if err.is_timeout() {
        CameraError::new(
            504,
            "camera_timeout",
            "连接局域网摄像头超时，请检查设备是否在线（ESP32-CAM 同时只允许一个观看端，请关闭浏览器中打开的视频页）",
        )
    } else if err.is_redirect() {
        CameraError::new(
            502,
            "camera_invalid_stream",
            "摄像头返回重定向，出于安全策略已拒绝跟随跳转",
        )
    } else if is_tls_certificate_error(err) {
        CameraError::new(
            502,
            "camera_tls_untrusted",
            "摄像头 HTTPS 证书不受本机信任（自签证书或未包含该 IP）；请将设备证书加入系统信任库且确保证书包含该 IP，或改用匿名 HTTP 流",
        )
    } else {
        CameraError::new(
            502,
            "camera_unreachable",
            "无法连接到局域网摄像头，请确认设备已开机、在同一局域网且地址端口正确",
        )
    }
}
