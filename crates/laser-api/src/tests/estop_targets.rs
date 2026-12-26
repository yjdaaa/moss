//! 不指明机器的急停由后端决定停哪几台（2026-12-26 用户拍板，技术书 r141 / r142）。
//! 每台假设备各记各的实时字节，核对的都是“哪台真的收到了 0x18”。

use super::*;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const A: &str = "192.0.2.1:23";
const B: &str = "192.0.2.2:23";

fn tcp(target: &str) -> laser_device::ConnectionSpec {
    laser_device::ConnectionSpec::Tcp {
        host: target.trim_end_matches(":23").into(),
        port: 23,
    }
}

/// 写 0x18 时一直不返回的通道，`release` 后才放行，免得测试线程留在后台。
struct StuckTransport {
    released: Arc<AtomicBool>,
}

impl laser_device::DeviceTransport for StuckTransport {
    fn write_line(&self, _line: &str) -> Result<(), String> {
        Ok(())
    }
    fn write_realtime(&self, _command: laser_device::RealtimeCommand) -> Result<(), String> {
        while !self.released.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(5));
        }
        Err("通道没有响应".into())
    }
    fn read_line(&self) -> Result<Option<String>, String> {
        Ok(None)
    }
}

#[derive(Default)]
struct Shop {
    online: Mutex<HashMap<String, laser_device::FakeGrbl>>,
    dialed: Mutex<Vec<String>>,
}

impl Shop {
    fn power_on(&self, target: &str) -> laser_device::FakeGrbl {
        let machine = laser_device::FakeGrbl::new(vec!["Grbl 1.1f ['$' for help]".to_owned(); 8]);
        self.online
            .lock()
            .unwrap()
            .insert(target.into(), machine.clone());
        machine
    }

    fn dialed(&self) -> Vec<String> {
        self.dialed.lock().unwrap().clone()
    }
}

fn shop() -> (Arc<ApiService>, Arc<Shop>) {
    let shop = Arc::new(Shop::default());
    let dial = shop.clone();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_transport_factory(Arc::new(move |spec: &laser_device::ConnectionSpec| {
        let target = spec.canonical_target_key();
        dial.dialed.lock().unwrap().push(target.clone());
        match dial.online.lock().unwrap().get(&target) {
            Some(machine) => {
                Ok(Box::new(machine.clone()) as Box<dyn laser_device::DeviceTransport>)
            }
            None => Err("connection refused".into()),
        }
    }));
    (Arc::new(service), shop)
}

fn run_job(
    service: &ApiService,
    id: &str,
    target: &str,
    transport: Arc<dyn laser_device::DeviceTransport>,
) -> laser_device::CancellationToken {
    let cancel = laser_device::CancellationToken::default();
    service.active_jobs.lock().unwrap().insert(
        id.into(),
        Arc::new(ActiveJob {
            workflow_id: id.into(),
            mode: "network",
            target: target.into(),
            cancel: cancel.clone(),
            progress: Default::default(),
            transport,
            started_at: Instant::now(),
            spec: Some(tcp(target)),
        }),
    );
    cancel
}

fn post(service: &ApiService, route: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
    service.dispatch_json(
        "POST",
        route,
        &body,
        laser_contracts::CallerContext::Desktop,
    )
}

fn press(service: &ApiService) -> (u16, serde_json::Value) {
    post(
        service,
        "/api/safe-action",
        serde_json::json!({"action": "emergency_stop", "confirmed": true}),
    )
}

fn press_with_candidate(service: &ApiService, target: &str) -> (u16, serde_json::Value) {
    press_from_page(service, target, 60 * 60 * 1000)
}

/// 页面在 `opened_ms_ago` 毫秒前打开，带着它启动时要自动连接的那台按急停。
fn press_from_page(
    service: &ApiService,
    target: &str,
    opened_ms_ago: u64,
) -> (u16, serde_json::Value) {
    post(
        service,
        "/api/safe-action",
        serde_json::json!({
            "action": "emergency_stop", "confirmed": true,
            "startup_candidate": {
                "connection_mode": "network",
                "host": target.trim_end_matches(":23"), "telnet_port": 23,
                "opened_ms_ago": opened_ms_ago
            }
        }),
    )
}

/// 回执里每台的 `(地址, 是否写出)`，按地址排好。
fn per_machine(reply: &serde_json::Value) -> Vec<(String, bool)> {
    let mut list: Vec<_> = reply["targets"]
        .as_array()
        .unwrap_or_else(|| panic!("回执没有逐台结果: {reply}"))
        .iter()
        .map(|item| {
            assert!(
                !item["message"].as_str().unwrap().is_empty(),
                "每台都要说明原因: {reply}"
            );
            (
                item["target"].as_str().unwrap().to_owned(),
                item["sent"].as_bool().unwrap(),
            )
        })
        .collect();
    list.sort();
    list
}

fn all_sent(targets: &[&str]) -> Vec<(String, bool)> {
    targets.iter().map(|t| ((*t).to_owned(), true)).collect()
}

fn stops(machine: &laser_device::FakeGrbl) -> usize {
    machine.realtime().iter().filter(|b| **b == 0x18).count()
}

#[test]
fn two_running_jobs_are_both_stopped_by_one_press() {
    let (service, shop) = shop();
    let (a, b) = (shop.power_on(A), shop.power_on(B));
    let cancel_a = run_job(&service, "wf-a", A, Arc::new(a.clone()));
    let cancel_b = run_job(&service, "wf-b", B, Arc::new(b.clone()));
    let (status, reply) = press(&service);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(per_machine(&reply), all_sent(&[A, B]));
    assert_eq!((stops(&a), stops(&b)), (1, 1));
    assert!(cancel_a.is_cancelled() && cancel_b.is_cancelled());
    assert!(shop.dialed().is_empty(), "正在刻的走自己的通道，不另开连接");
}

/// 必改 2：B 在刻、后端连着 A，界面带来的启动地址又是 B。
#[test]
fn running_machine_and_connected_idle_machine_are_both_stopped() {
    for candidate in [None, Some(B)] {
        let (service, shop) = shop();
        let (a, b) = (shop.power_on(A), shop.power_on(B));
        service.set_laser_connected_spec(&tcp(A));
        run_job(&service, "wf-b", B, Arc::new(b.clone()));
        let (status, reply) = match candidate {
            Some(target) => press_with_candidate(&service, target),
            None => press(&service),
        };
        assert_eq!(status, 200, "{reply}");
        assert_eq!(per_machine(&reply), all_sent(&[A, B]));
        assert_eq!((stops(&a), stops(&b)), (1, 1));
    }
}

/// 语音与 MCP 的急停最后都走这个入口，规则相同；同一台既在刻又连着只发一次。
#[test]
fn voice_and_mcp_entry_stops_every_related_machine_once() {
    let (service, shop) = shop();
    let (a, b) = (shop.power_on(A), shop.power_on(B));
    service.set_laser_connected_spec(&tcp(A));
    run_job(&service, "wf-a", A, Arc::new(a.clone()));
    let running = run_job(&service, "wf-b", B, Arc::new(b.clone()));
    let unknown = service.active_jobs.lock().unwrap().remove("wf-b").unwrap();
    service.uncertain_jobs.lock().unwrap().insert(
        "wf-b".into(),
        UncertainJob::from_active(&unknown, Some(tcp(B))),
    );
    let args =
        serde_json::from_value(serde_json::json!({"action": "Emergency_Stop", "confirmed": true}))
            .unwrap();
    let result = service.handle_safe_action(&args, &laser_contracts::CallerContext::Desktop);
    assert!(result.success, "{result:?}");
    assert!(
        result.result.contains(A) && result.result.contains(B),
        "{result:?}"
    );
    assert_eq!((stops(&a), stops(&b)), (1, 1));
    assert!(running.is_cancelled());
}

#[test]
fn stuck_machine_neither_delays_the_other_nor_swallows_its_result() {
    let (service, shop) = shop();
    let b = shop.power_on(B);
    let released = Arc::new(AtomicBool::new(false));
    run_job(
        &service,
        "wf-a",
        A,
        Arc::new(StuckTransport {
            released: released.clone(),
        }),
    );
    run_job(&service, "wf-b", B, Arc::new(b.clone()));
    let pressed = Instant::now();
    let (status, reply) = press(&service);
    let answered = pressed.elapsed();
    released.store(true, Ordering::Release);
    let (_, written) = b
        .realtime_events()
        .into_iter()
        .find(|(byte, _)| *byte == 0x18)
        .expect("B 没收到急停");
    assert!(
        written.duration_since(pressed) < Duration::from_millis(500),
        "B 被 A 拖慢"
    );
    assert!(answered < Duration::from_secs(5), "{answered:?}");
    assert_eq!(status, 400, "{reply}");
    assert_eq!(
        per_machine(&reply),
        [(A.to_owned(), false), (B.to_owned(), true)]
    );
}

#[test]
fn unreachable_connected_machine_is_reported_while_running_one_stops() {
    let (service, shop) = shop();
    let b = shop.power_on(B);
    service.set_laser_connected_spec(&tcp(A));
    run_job(&service, "wf-b", B, Arc::new(b.clone()));
    let (status, reply) = press(&service);
    assert_eq!(status, 400, "{reply}");
    assert_eq!(
        per_machine(&reply),
        [(A.to_owned(), false), (B.to_owned(), true)]
    );
    assert_eq!(stops(&b), 1);
    let result = reply["result"].as_str().unwrap();
    assert!(
        result.find(A).unwrap() < result.find(B).unwrap(),
        "没停住的排前面: {result}"
    );
}

#[test]
fn stopping_one_job_by_id_leaves_the_other_machine_running() {
    let (service, shop) = shop();
    let (a, b) = (shop.power_on(A), shop.power_on(B));
    run_job(&service, "wf-a", A, Arc::new(a.clone()));
    let cancel_b = run_job(&service, "wf-b", B, Arc::new(b.clone()));
    let (status, reply) = post(
        &service,
        "/api/safe-action",
        serde_json::json!({"action": "emergency_stop", "confirmed": true, "job_id": "wf-a"}),
    );
    assert_eq!(status, 200, "{reply}");
    assert_eq!((stops(&a), stops(&b)), (1, 0));
    assert!(!cancel_b.is_cancelled());
}

#[test]
fn connected_machine_wins_over_startup_candidate() {
    let (service, shop) = shop();
    let (a, b) = (shop.power_on(A), shop.power_on(B));
    service.set_laser_connected_spec(&tcp(A));
    let (status, reply) = press_with_candidate(&service, B);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(per_machine(&reply), all_sent(&[A]));
    // 必改 3：回执就算丢了，之后 B 自动连上也不会再补发
    service.set_laser_connected_spec(&tcp(B));
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!((stops(&a), stops(&b)), (1, 0));
    assert_eq!(shop.dialed(), [A]);
}

#[test]
fn startup_candidate_is_dialed_and_stopped_before_any_handshake() {
    let (service, shop) = shop();
    let b = shop.power_on(B);
    let (status, reply) = press_with_candidate(&service, B);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(per_machine(&reply), all_sent(&[B]));
    assert_eq!(
        b.wire_events().first(),
        Some(&laser_device::FakeWireEvent::Realtime(0x18))
    );
    assert!(b.lines().is_empty(), "连上就发，不先握手: {:?}", b.lines());
}

/// 必改 4：第一次没连上，机器随后能连了，由同一次请求发出，不靠界面判断握手结果。
#[test]
fn startup_candidate_is_retried_within_the_same_request() {
    let (service, shop) = shop();
    let presser = {
        let service = service.clone();
        std::thread::spawn(move || press_with_candidate(&service, B))
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while shop.dialed().is_empty() {
        assert!(Instant::now() < deadline, "没有去连启动候选地址");
        std::thread::sleep(Duration::from_millis(5));
    }
    let b = shop.power_on(B);
    let (status, reply) = presser.join().unwrap();
    assert_eq!(status, 200, "{reply}");
    assert_eq!(stops(&b), 1);
}

#[test]
fn unreachable_startup_candidate_gives_up_and_never_fires_later() {
    let (service, shop) = shop();
    let pressed = Instant::now();
    let (status, reply) = press_with_candidate(&service, B);
    assert_eq!(status, 400, "{reply}");
    assert_eq!(per_machine(&reply), [(B.to_owned(), false)]);
    assert!(pressed.elapsed() < Duration::from_secs(11));
    let b = shop.power_on(B);
    service.set_laser_connected_spec(&tcp(B));
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(stops(&b), 0, "请求结束后手动连上不得补发");
}

#[test]
fn startup_candidate_is_ignored_after_the_user_disconnected() {
    let (service, shop) = shop();
    let b = shop.power_on(B);
    service.set_laser_connected_spec(&tcp(B));
    assert_eq!(
        post(
            &service,
            "/api/connection/disconnect",
            serde_json::json!({})
        )
        .0,
        200
    );
    let (_, reply) = press_with_candidate(&service, B);
    assert!(!per_machine(&reply).iter().any(|(t, _)| t == B), "{reply}");
    assert_eq!(stops(&b), 0);
    // 之后重新连上过，再掉线时又可以按启动地址去连
    service.set_laser_connected_spec(&tcp(B));
    service.set_laser_connected(false);
    assert_eq!(press_with_candidate(&service, B).0, 200);
    assert_eq!(stops(&b), 1);
}

/// 断开之后重新打开的页面又会自动连接那台，急停也要去连它；断开前就开着的页面（例如手机）不去连。
#[test]
fn page_opened_after_the_disconnect_still_dials_its_startup_machine() {
    let (service, shop) = shop();
    let b = shop.power_on(B);
    let disconnect = || {
        post(
            &service,
            "/api/connection/disconnect",
            serde_json::json!({}),
        )
        .0
    };
    assert_eq!(disconnect(), 200);
    std::thread::sleep(Duration::from_millis(60));
    let (status, reply) = press_from_page(&service, B, 10);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(stops(&b), 1);
    let _ = press_from_page(&service, B, 5_000);
    assert_eq!(stops(&b), 1, "断开前就开着的页面不去连");
    assert_eq!(disconnect(), 200);
    let _ = press_from_page(&service, B, 1_000);
    assert_eq!(stops(&b), 1, "打开之后又断开的也不去连");
}

/// 必改 1、5：按下时没连着的设备、早先任务用过的旧设备，都不会被这一次按下牵连。
#[test]
fn machines_unrelated_at_press_time_never_receive_the_stop() {
    let (service, shop) = shop();
    let (a, b) = (shop.power_on(A), shop.power_on(B));
    service.set_laser_connected_spec(&tcp(A));
    service.set_laser_connected(false);
    let _ = press(&service);
    service.set_laser_connected_spec(&tcp(B));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!((stops(&a), stops(&b)), (0, 0));
    assert_eq!(press(&service).0, 200);
    assert_eq!((stops(&a), stops(&b)), (0, 1));
}

#[test]
fn connecting_launch_is_voided_and_its_machine_stopped() {
    let (service, shop) = shop();
    let (a, b) = (shop.power_on(A), shop.power_on(B));
    let connecting = laser_device::CancellationToken::default();
    {
        let mut launching = service.launching_workflows.lock().unwrap();
        launching.active.insert("wf-b".into(), connecting.clone());
        launching.active_targets.insert("wf-b".into(), B.into());
    }
    service.set_laser_connected_spec(&tcp(A));
    let (status, reply) = press(&service);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(per_machine(&reply), all_sent(&[A, B]));
    assert!(connecting.is_cancelled());
    assert_eq!((stops(&a), stops(&b)), (1, 1));
}

#[test]
fn every_press_sends_again() {
    let (service, shop) = shop();
    let (a, b) = (shop.power_on(A), shop.power_on(B));
    service.set_laser_connected_spec(&tcp(A));
    run_job(&service, "wf-b", B, Arc::new(b.clone()));
    let presses: Vec<_> = (0..2)
        .map(|_| {
            let service = service.clone();
            std::thread::spawn(move || press(&service))
        })
        .collect();
    for press in presses {
        assert_eq!(press.join().unwrap().0, 200);
    }
    assert_eq!((stops(&a), stops(&b)), (2, 2));
}

#[test]
fn connected_machine_is_still_stopped_right_after_its_job_ended() {
    let (service, shop) = shop();
    let a = shop.power_on(A);
    service.set_laser_connected_spec(&tcp(A));
    run_job(&service, "wf-a", A, Arc::new(a.clone()));
    service.active_jobs.lock().unwrap().remove("wf-a");
    let (status, reply) = press(&service);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(per_machine(&reply), all_sent(&[A]));
    assert_eq!(stops(&a), 1);
}

#[test]
fn preview_only_stop_writes_nothing() {
    let (service, shop) = shop();
    let (a, b) = (shop.power_on(A), shop.power_on(B));
    service.set_laser_connected_spec(&tcp(A));
    let cancel = run_job(&service, "wf-b", B, Arc::new(b.clone()));
    let (status, reply) = post(
        &service,
        "/api/safe-action",
        serde_json::json!({"action": "emergency_stop", "confirmed": true, "dry_run": true}),
    );
    assert_eq!(status, 200, "{reply}");
    assert_eq!((stops(&a), stops(&b)), (0, 0));
    assert!(!cancel.is_cancelled() && shop.dialed().is_empty());
}

/// 界面按完就关掉、网络断开，后端照样把每台停完。
#[test]
fn client_hanging_up_does_not_cut_the_stop_short() {
    use std::io::Write;
    let (service, shop) = shop();
    let (a, b) = (shop.power_on(A), shop.power_on(B));
    service.set_laser_connected_spec(&tcp(A));
    run_job(&service, "wf-b", B, Arc::new(b.clone()));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || ApiService::serve(listener, service));
    let body = r#"{"action":"emergency_stop","confirmed":true}"#;
    let mut client = std::net::TcpStream::connect(address).unwrap();
    write!(
        client,
        "POST /api/safe-action HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    client.shutdown(std::net::Shutdown::Both).unwrap();
    drop(client);
    let deadline = Instant::now() + Duration::from_secs(5);
    while (stops(&a), stops(&b)) != (1, 1) {
        assert!(Instant::now() < deadline, "{:?}", (stops(&a), stops(&b)));
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// 会答握手、但不答 `$H` 的机器：回零一直没完成。`silent` 时连握手也不答。
struct BusyMachine {
    wire: laser_device::FakeGrbl,
    replies: Mutex<std::collections::VecDeque<String>>,
    silent: bool,
}

impl laser_device::DeviceTransport for BusyMachine {
    fn write_line(&self, line: &str) -> Result<(), String> {
        self.wire.write_line(line)?;
        if self.silent || line == "$H" {
            return Ok(());
        }
        let mut replies = self.replies.lock().unwrap();
        if line == "$$" {
            replies.extend(["$22=1", "$30=1000", "$32=1"].map(str::to_owned));
        }
        replies.push_back("ok".into());
        Ok(())
    }
    fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
        if command == laser_device::RealtimeCommand::StatusQuery {
            if !self.silent {
                self.replies
                    .lock()
                    .unwrap()
                    .push_back("<Idle|MPos:0,0,0|FS:0,0>".into());
            }
            return Ok(());
        }
        self.wire.write_realtime(command)
    }
    fn read_line(&self) -> Result<Option<String>, String> {
        if let Some(line) = self.replies.lock().unwrap().pop_front() {
            return Ok(Some(line));
        }
        std::thread::sleep(Duration::from_millis(5));
        Err("read timed out".into())
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "没等到：{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A 照常在线，B 是 `BusyMachine`，握手也走这里给的假设备。
fn shop_with_busy_b(
    silent: bool,
) -> (
    Arc<ApiService>,
    laser_device::FakeGrbl,
    laser_device::FakeGrbl,
) {
    let a = laser_device::FakeGrbl::new(vec!["Grbl 1.1f ['$' for help]".to_owned(); 8]);
    let b = laser_device::FakeGrbl::new(Vec::new());
    let (dial_a, dial_b) = (a.clone(), b.clone());
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_persistent_transport_factory(Arc::new(move |spec: &laser_device::ConnectionSpec| {
        Ok(if spec.canonical_target_key() == A {
            Box::new(dial_a.clone()) as Box<dyn laser_device::DeviceTransport>
        } else {
            Box::new(BusyMachine {
                wire: dial_b.clone(),
                replies: Default::default(),
                silent,
            })
        })
    }));
    (Arc::new(service), a, b)
}

#[test]
fn machine_homing_by_explicit_address_is_stopped_with_the_connected_one() {
    let (service, a, b) = shop_with_busy_b(false);
    service.set_laser_connected_spec(&tcp(A));
    let homing = {
        let service = service.clone();
        std::thread::spawn(move || {
            post(
                &service,
                "/api/safe-action",
                serde_json::json!({
                    "action": "home", "confirmed": true, "connection_mode": "network",
                    "host": B.trim_end_matches(":23"), "telnet_port": 23
                }),
            )
        })
    };
    wait_until("B 开始回零", || {
        b.lines().iter().any(|line| line == "$H")
    });
    let (status, reply) = press(&service);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(per_machine(&reply), all_sent(&[A, B]));
    assert!(stops(&a) >= 1 && stops(&b) >= 1);
    assert_ne!(homing.join().unwrap().0, 200, "被急停的回零不能报成功");
}

#[test]
fn machine_still_handshaking_is_stopped_when_nothing_is_connected() {
    let (service, a, b) = shop_with_busy_b(true);
    let connecting = {
        let service = service.clone();
        std::thread::spawn(move || {
            post(
                &service,
                "/api/connection/check",
                serde_json::json!({
                    "connection_mode": "network",
                    "network_host": B.trim_end_matches(":23"), "network_telnet_port": 23
                }),
            )
        })
    };
    wait_until("B 开始握手", || {
        crate::jobs::short_io_contains(&service.short_io_targets, B)
    });
    assert!(!service.is_laser_connected());
    let (status, reply) = press(&service);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(per_machine(&reply), all_sent(&[B]));
    assert_eq!((stops(&a), stops(&b)), (0, 1));
    let _ = connecting.join();
}

/// 局域网扫描会顺路问到别人的机器：只是扫描时打开的连接不算相关设备。
#[test]
fn machine_merely_seen_by_a_lan_scan_is_left_alone() {
    let (service, shop) = shop();
    let (a, b) = (shop.power_on(A), shop.power_on(B));
    service.set_laser_connected_spec(&tcp(A));
    let _scan =
        crate::jobs::register_scanned_target(&service.short_io_targets, B, Arc::new(b.clone()));
    let (_, reply) = press(&service);
    assert_eq!(per_machine(&reply), all_sent(&[A]));
    assert_eq!((stops(&a), stops(&b)), (1, 0));
}
