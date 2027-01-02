use super::*;

fn rejected(server: &VoiceServer, query: &str, status: u16) {
    let url = format!("ws://127.0.0.1:{}/xiaozhi/v1/?{query}", server.ws_port());
    let Err(tungstenite::Error::Http(reply)) = tungstenite::connect(url) else {
        panic!("握手应被拒绝");
    };
    assert_eq!(reply.status().as_u16(), status);
}

#[test]
fn pending_sockets_are_isolated_and_released() {
    let (server, _) = start();
    let sockets: Vec<_> = (0..4)
        .map(|_| connect(&server, &device_headers(None, 1)))
        .collect();
    assert_eq!(server.shared.ws_connections.available_permits(), 64);
    rejected(&server, "device-id=extra&client-id=peer", 503);
    drop(sockets);
    wait_for_release(|| server.shared.pending_ws.in_use() == 0);
}

#[test]
fn oversized_identity_never_registers() {
    let (server, registry) = start();
    rejected(&server, "device-id=peer&client-id=%20", 400);
    let long = "x".repeat(129);
    rejected(&server, &format!("device-id={long}&client-id=peer"), 400);
    rejected(&server, &format!("device-id=peer&client-id={long}"), 400);
    for key in ["device-id", "client-id"] {
        let url = format!("ws://127.0.0.1:{}/", server.ws_port());
        let mut request = url.into_client_request().unwrap();
        for (name, value) in device_headers(None, 1) {
            request.headers_mut().insert(name, value.parse().unwrap());
        }
        request.headers_mut().insert(key, long.parse().unwrap());
        assert!(
            matches!(tungstenite::connect(request), Err(tungstenite::Error::Http(reply)) if reply.status().as_u16()==400)
        );
    }
    assert!(registry.devices.lock().unwrap().is_empty());
}

fn wait_for_release(ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < deadline, "名额未归还");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn other_ip_can_authorize_and_handshake_slots_do_not_limit_live_devices() {
    let (server, registry) = start();
    let shared = &server.shared;
    let held: Vec<_> = (0..4)
        .map(|_| {
            shared
                .pending_ws
                .acquire("192.0.2.1".parse().unwrap())
                .unwrap()
        })
        .collect();
    assert!(
        shared
            .pending_ws
            .acquire("::ffff:192.0.2.1".parse().unwrap())
            .is_none()
    );
    let mut connected = Vec::new();
    for index in 0..6 {
        let id = format!("device-{index}");
        registry.set(&id, DeviceStatus::Allowed);
        let token = TokenSigner::new(SECRET.to_vec()).issue(CLIENT, &id, unix_now());
        let mut headers = device_headers(Some(&token), 1);
        headers[0].1 = id;
        let mut device = connect(&server, &headers);
        assert_eq!(hello(&mut device, 1)["type"], "hello");
        connected.push(device);
    }
    assert_eq!(shared.pending_ws.in_use(), 4);
    assert_eq!(shared.ws_connections.available_permits(), 58);
    drop(held);
    drop(connected);
    wait_for_release(|| {
        shared.ws_connections.available_permits() == 64 && shared.pending_ws.in_use() == 0
    });
}

#[test]
fn global_handshake_capacity_and_http_per_ip_limit() {
    let (server, _) = start();
    let shared = &server.shared;
    let requests: Vec<_> = (0..16)
        .map(|_| {
            shared
                .http_requests
                .acquire(Ipv4Addr::LOCALHOST.into())
                .unwrap()
        })
        .collect();
    assert_eq!(ota(&server, Some(DEVICE)).0, 503);
    assert!(
        shared
            .http_requests
            .acquire("192.0.2.3".parse().unwrap())
            .is_some()
    );
    drop(requests);
    assert_eq!(ota(&server, Some(DEVICE)).0, 200);
    let pending: Vec<_> = (1..=16)
        .map(|i| {
            shared
                .pending_ws
                .acquire(Ipv4Addr::new(192, 0, 2, i).into())
                .unwrap()
        })
        .collect();
    rejected(&server, "device-id=extra&client-id=peer", 503);
    assert_eq!(shared.ws_connections.available_permits(), 64);
    drop(pending);
    let mut failed = connect(&server, &device_headers(None, 1));
    hello(&mut failed, 1);
    wait_for_release(|| shared.pending_ws.in_use() == 0);
    assert_eq!(shared.ws_connections.available_permits(), 64);
}

#[test]
fn hello_timeout_returns_pending_permit() {
    let (server, _) = start();
    let _idle = connect(&server, &device_headers(None, 1));
    assert_eq!(server.shared.pending_ws.in_use(), 1);
    let deadline = Instant::now() + Duration::from_secs(20);
    while server.shared.pending_ws.in_use() > 0 {
        assert!(Instant::now() < deadline, "握手超时未释放名额");
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(server.shared.ws_connections.available_permits(), 64);
}

#[test]
fn full_authorized_pool_rolls_back_new_lease() {
    let (server, registry) = start();
    let held = server
        .shared
        .ws_connections
        .clone()
        .try_acquire_many_owned(64)
        .unwrap();
    registry.set(DEVICE, DeviceStatus::Allowed);
    let token = TokenSigner::new(SECRET.to_vec()).issue(CLIENT, DEVICE, unix_now());
    let mut socket = connect(&server, &device_headers(Some(&token), 1));
    send_json(&mut socket, &hello_text(1, true));
    assert!(matches!(socket.read(), Ok(Message::Close(_))));
    assert!(registry.leases.lock().unwrap().is_empty());
    assert_eq!(server.shared.pending_ws.in_use(), 0);
    drop(held);
    let _reconnected = allowed_device(&server, &registry, 1);
    assert_eq!(server.shared.ws_connections.available_permits(), 63);
}
