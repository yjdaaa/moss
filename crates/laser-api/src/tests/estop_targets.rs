//! 不指明机器的急停由后端决定停哪几台（2026-12-26 用户拍板，技术书 r146 / r147）。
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
                Ok(Box::new(OnlineGrbl(machine.clone())) as Box<dyn laser_device::DeviceTransport>)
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
    run_job_on(service, id, target, tcp(target), transport)
        .cancel
        .clone()
}

fn run_job_on(
    service: &ApiService,
    id: &str,
    target: &str,
    spec: laser_device::ConnectionSpec,
    transport: Arc<dyn laser_device::DeviceTransport>,
) -> Arc<ActiveJob> {
    let job = Arc::new(ActiveJob {
        workflow_id: id.into(),
        mode: spec.mode(),
        target: target.into(),
        cancel: Default::default(),
        progress: Default::default(),
        transport,
        started_at: Instant::now(),
        spec: Some(spec),
    });
    service
        .active_jobs
        .lock()
        .unwrap()
        .insert(id.into(), job.clone());
    job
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
    let running = run_job(&service, "wf-b", B, Arc::new(OnlineGrbl(b.clone())));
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

/// 握手成功的事件发出时，这台还没标记“已连接”：此刻按急停必须停它，不能去连候选的另一台。
#[test]
fn machine_between_handshake_and_connected_mark_is_still_stopped() {
    let (service, a, b) = shop_with_busy_b(false);
    let pressed = Arc::new(Mutex::new(None));
    let (weak, seen) = (Arc::downgrade(&service), pressed.clone());
    let once = AtomicBool::new(false);
    service.set_event_sink(Arc::new(move |event| {
        if event.text.starts_with("握手探测成功") && !once.swap(true, Ordering::AcqRel) {
            let service = weak.upgrade().unwrap();
            assert!(
                !service.is_laser_connected(),
                "还没标记已连接才是要测的空档"
            );
            *seen.lock().unwrap() = Some(press_from_page(&service, A, 0).1);
        }
    }));
    let (status, checked) = check_b(&service, laser_contracts::CallerContext::Desktop);
    assert_eq!(status, 200, "{checked}");
    let reply = pressed.lock().unwrap().take().expect("没有走到握手成功");
    assert_eq!(per_machine(&reply), all_sent(&[B]));
    assert_eq!((stops(&a), stops(&b)), (0, 1), "候选的 A 不该去连");
    // 占位已放开，急停锁住的连接也没留在长连接槽里：再按照样停得到
    assert!(!crate::jobs::short_io_contains(
        &service.short_io_targets,
        B
    ));
    let (status, reply) = press(&service);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(stops(&b), 2);
}

fn check_b(
    service: &ApiService,
    caller: laser_contracts::CallerContext,
) -> (u16, serde_json::Value) {
    service.dispatch_json(
        "POST",
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "network",
            "network_host": B.trim_end_matches(":23"), "network_telnet_port": 23
        }),
        caller,
    )
}

/// 语音 / MCP 查连接会借走工作台的长连接：放回去之前，短连接登记一直都在。
#[test]
fn borrowed_session_stays_registered_until_it_is_back_in_its_slot() {
    let (service, _a, _b) = shop_with_busy_b(false);
    assert_eq!(
        check_b(&service, laser_contracts::CallerContext::Desktop).0,
        200
    );
    assert!(service.has_persistent_session());
    service.clear_live_machine_status_for_target("network:192.0.2.2:23");
    // 卡在“握手完、还没放回”之间：拼结果要读机器档案
    let gate = service.machine_profiles.write().unwrap();
    let checking = {
        let service = service.clone();
        std::thread::spawn(move || check_b(&service, laser_contracts::CallerContext::McpBridge))
    };
    wait_until("握手完成", || {
        service.live_machine_status.read().unwrap().is_some()
    });
    assert!(!service.has_persistent_session());
    assert!(crate::jobs::short_io_contains(&service.short_io_targets, B));
    drop(gate);
    assert_eq!(checking.join().unwrap().0, 200);
    assert!(service.has_persistent_session());
    assert!(!crate::jobs::short_io_contains(
        &service.short_io_targets,
        B
    ));
}

/// 已经断掉的旧连接：`refuses` 时写不出去，否则写得出去但一读就是对方已断开。
/// `open` 记着还有几条旧连接没放开；`on_write` 在写失败前执行一次，用来排出确定的先后。
struct DeadLink {
    wire: laser_device::FakeGrbl,
    refuses: bool,
    lifetime: Arc<()>,
    open: Arc<std::sync::atomic::AtomicUsize>,
    on_write: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl DeadLink {
    fn new(refuses: bool) -> (Self, Arc<std::sync::atomic::AtomicUsize>) {
        let open = Arc::new(std::sync::atomic::AtomicUsize::new(1));
        let link = Self {
            wire: laser_device::FakeGrbl::new(Vec::new()),
            refuses,
            lifetime: Arc::new(()),
            open: open.clone(),
            on_write: Mutex::new(None),
        };
        (link, open)
    }
}

impl Drop for DeadLink {
    fn drop(&mut self) {
        self.open.fetch_sub(1, Ordering::AcqRel);
    }
}

impl laser_device::DeviceTransport for DeadLink {
    fn serial_lifetime(&self) -> std::sync::Weak<()> {
        Arc::downgrade(&self.lifetime)
    }

    fn write_line(&self, _line: &str) -> Result<(), String> {
        Err("broken pipe".into())
    }
    fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
        if let Some(run) = self.on_write.lock().unwrap().take() {
            run();
        }
        if self.refuses {
            return Err("broken pipe".into());
        }
        self.wire.write_realtime(command)
    }
    fn read_line(&self) -> Result<Option<String>, String> {
        Ok(None)
    }
    /// 写出去之后，发送线程一读就知道对方已断开。
    fn is_peer_closed(&self) -> bool {
        !self.wire.realtime().is_empty()
    }
}

/// 停机状态不明的任务，手里还拿着 `transport`。
fn leave_uncertain(
    service: &ApiService,
    target: &str,
    spec: laser_device::ConnectionSpec,
    transport: Arc<dyn laser_device::DeviceTransport>,
    connection_lost: bool,
) -> Arc<UncertainJob> {
    let progress = laser_device::JobProgress::default();
    progress
        .connection_lost
        .store(connection_lost, Ordering::Release);
    let job = ActiveJob {
        workflow_id: "wf-lost".into(),
        mode: spec.mode(),
        target: target.into(),
        cancel: Default::default(),
        progress: Arc::new(progress),
        transport,
        started_at: Instant::now(),
        spec: Some(spec.clone()),
    };
    let uncertain = UncertainJob::from_active(&job, Some(spec));
    service
        .uncertain_jobs
        .lock()
        .unwrap()
        .insert("wf-lost".into(), uncertain.clone());
    uncertain
}

#[test]
fn uncertain_job_with_a_dead_link_is_redialed_by_the_same_press() {
    // (写不写得出去, 事先知不知道断线)
    for (refuses, lost) in [(true, false), (false, false), (true, true), (false, true)] {
        let (service, shop) = shop();
        let b = shop.power_on(B);
        let (link, _) = DeadLink::new(refuses);
        leave_uncertain(&service, B, tcp(B), Arc::new(link), lost);
        let (status, reply) = press(&service);
        assert_eq!(status, 200, "refuses={refuses} lost={lost} {reply}");
        assert_eq!(stops(&b), 1, "refuses={refuses} lost={lost}");
        assert_eq!(shop.dialed(), [B], "只重连一次");
        // 换上的新连接还能用，再按不必重连
        assert_eq!(press(&service).0, 200);
        assert_eq!((stops(&b), shop.dialed().len()), (2, 1));
    }
}

#[test]
fn unreachable_uncertain_machine_is_reported_and_retried_by_the_next_press() {
    for refuses in [true, false] {
        let (service, shop) = shop();
        let (link, _) = DeadLink::new(refuses);
        leave_uncertain(&service, B, tcp(B), Arc::new(link), false);
        let (status, reply) = press(&service);
        assert_eq!(status, 400, "refuses={refuses} {reply}");
        assert_eq!(per_machine(&reply), [(B.to_owned(), false)]);
        let b = shop.power_on(B);
        let (status, reply) = press(&service);
        assert_eq!(status, 200, "refuses={refuses} {reply}");
        assert_eq!(stops(&b), 1);
    }
}

const PORT: &str = "COM7@115200";

/// 串口只能开一次：旧连接没放开时重开必定失败。
fn serial_shop(
    persistent: bool,
) -> (
    Arc<ApiService>,
    laser_device::FakeGrbl,
    Arc<Mutex<Option<Arc<std::sync::atomic::AtomicUsize>>>>,
) {
    let machine = laser_device::FakeGrbl::new(vec!["Grbl 1.1f ['$' for help]".to_owned(); 8]);
    let old: Arc<Mutex<Option<Arc<std::sync::atomic::AtomicUsize>>>> = Default::default();
    let (dial, held) = (machine.clone(), old.clone());
    let factory: TransportFactory = Arc::new(move |_spec: &laser_device::ConnectionSpec| {
        let open = held
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .load(Ordering::Acquire);
        if open > 0 {
            return Err("串口被占用".into());
        }
        Ok(Box::new(OnlineGrbl(dial.clone())) as Box<dyn laser_device::DeviceTransport>)
    });
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    );
    let service = if persistent {
        service.with_persistent_transport_factory(factory)
    } else {
        service.with_transport_factory(factory)
    };
    (Arc::new(service), machine, old)
}

fn serial() -> laser_device::ConnectionSpec {
    laser_device::ConnectionSpec::Serial {
        port: "COM7".into(),
        baud_rate: 115_200,
    }
}

#[test]
fn serial_release_waits_for_close_even_after_last_transport_reference() {
    let (link, _) = DeadLink::new(false);
    // 模拟外层已析构，裸急停句柄仍在关闭。第二轮检查时才释放，无需靠调度碰运气。
    let closing = std::cell::Cell::new(Some(link.lifetime.clone()));
    let boxed: Box<dyn laser_device::DeviceTransport> = Box::new(link);
    let link: Arc<dyn laser_device::DeviceTransport> = Arc::new(
        laser_device::DryRunTransport::wrap(boxed, Default::default()),
    );
    let dead = DeadLinks::default();
    dead.add(TransportRef::capture(&link));
    drop(link);
    let polls = std::cell::Cell::new(0);
    dead.wait_released(PORT, || {
        polls.set(polls.get() + 1);
        if polls.get() == 2 {
            closing.take();
        }
    })
    .unwrap();
    assert_eq!(polls.get(), 2);
}

#[test]
fn serial_port_is_released_before_it_is_reopened() {
    for refuses in [true, false] {
        let (service, machine, old) = serial_shop(false);
        let (link, open) = DeadLink::new(refuses);
        *old.lock().unwrap() = Some(open);
        let link: Arc<dyn laser_device::DeviceTransport> = Arc::new(link);
        let job = leave_uncertain(&service, PORT, serial(), link.clone(), false);
        // 另一处还拿着旧句柄，等任务丢掉它之后才放手
        let holder = std::thread::spawn(move || {
            wait_until("任务丢掉旧句柄", || job.current_handle().is_none());
            drop(link);
        });
        let (status, reply) = press(&service);
        assert_eq!(status, 200, "refuses={refuses} {reply}");
        assert_eq!(stops(&machine), 1);
        holder.join().unwrap();
    }
}

#[test]
fn handle_replaced_by_someone_else_is_kept_and_used() {
    let (service, shop) = shop();
    let fresh = laser_device::FakeGrbl::new(vec!["Grbl 1.1f ['$' for help]".to_owned(); 8]);
    let (link, _) = DeadLink::new(true);
    let slot: Arc<std::sync::OnceLock<Arc<UncertainJob>>> = Default::default();
    let (swap, next) = (slot.clone(), fresh.clone());
    *link.on_write.lock().unwrap() = Some(Box::new(move || {
        *swap.get().unwrap().transport.lock().unwrap() = Some(Arc::new(OnlineGrbl(next)));
    }));
    let job = leave_uncertain(&service, B, tcp(B), Arc::new(link), false);
    assert!(slot.set(job).is_ok());
    let (status, reply) = press(&service);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(stops(&fresh), 1);
    assert!(shop.dialed().is_empty(), "别人刚换上的连接直接用");
}

#[test]
fn idle_session_that_died_is_redialed_by_the_same_press() {
    for refuses in [true, false] {
        let (service, machine, old) = serial_shop(true);
        let (link, open) = DeadLink::new(refuses);
        *old.lock().unwrap() = Some(open);
        service.set_laser_connected_spec(&serial());
        service.store_persistent_session(crate::service::PersistentTargetSession {
            target_key: crate::machine_profiles::connection_target_key(&serial()),
            canonical_target: PORT.into(),
            raw_transport: Arc::new(link),
            deferred_handshake: false,
        });
        assert!(service.has_persistent_session());
        let (status, reply) = press(&service);
        assert_eq!(status, 200, "refuses={refuses} {reply}");
        assert_eq!(stops(&machine), 1, "refuses={refuses}");
    }
}

/// 正在刻时连接刚断、发送线程还没察觉：三个入口都要在同一次按下重连发出，任务还占着那条断线通道也一样。
#[test]
fn running_job_with_a_dead_link_is_redialed_by_the_same_press() {
    let entries = [
        serde_json::json!({}),
        serde_json::json!({"job_id": "wf-b"}),
        serde_json::json!({
            "connection_mode": "network", "host": B.trim_end_matches(":23"), "telnet_port": 23
        }),
    ];
    for refuses in [true, false] {
        for entry in &entries {
            let (service, shop) = shop();
            let (a, b) = (shop.power_on(A), shop.power_on(B));
            let cancel_a = run_job(&service, "wf-a", A, Arc::new(a.clone()));
            let (link, _) = DeadLink::new(refuses);
            let cancel_b = run_job(&service, "wf-b", B, Arc::new(link));
            let mut body = serde_json::json!({"action": "emergency_stop", "confirmed": true});
            body.as_object_mut()
                .unwrap()
                .extend(entry.as_object().unwrap().clone());
            let (status, reply) = post(&service, "/api/safe-action", body);
            assert_eq!(status, 200, "refuses={refuses} {entry} {reply}");
            assert_eq!(stops(&b), 1, "refuses={refuses} {entry}");
            assert_eq!(shop.dialed(), [B], "只重连断掉的那台，只连一次");
            assert!(cancel_b.is_cancelled());
            // 另一台正常在刻：全停时走自己的通道，只停一台时不受影响
            let all = entry.as_object().unwrap().is_empty();
            assert_eq!(
                (stops(&a), cancel_a.is_cancelled()),
                (usize::from(all), all)
            );
        }
    }
}

/// 传输层看不出断开，发送线程读到断线后记在任务进度上，同样要重连。
#[test]
fn running_job_reported_lost_right_after_the_write_is_redialed() {
    let (service, shop) = shop();
    let b = shop.power_on(B);
    let silent = laser_device::FakeGrbl::new(Vec::new());
    let job = run_job_on(&service, "wf-b", B, tcp(B), Arc::new(silent.clone()));
    let sender = std::thread::spawn(move || {
        wait_until("原通道写出", || stops(&silent) == 1);
        job.progress.connection_lost.store(true, Ordering::Release);
    });
    let (status, reply) = press(&service);
    sender.join().unwrap();
    assert_eq!(status, 200, "{reply}");
    assert_eq!(stops(&b), 1);
}

#[test]
fn unreachable_running_machine_is_reported_and_retried_by_the_next_press() {
    for refuses in [true, false] {
        let (service, shop) = shop();
        let (link, _) = DeadLink::new(refuses);
        run_job(&service, "wf-b", B, Arc::new(link));
        let (status, reply) = press(&service);
        assert_eq!(status, 400, "refuses={refuses} {reply}");
        assert_eq!(per_machine(&reply), [(B.to_owned(), false)]);
        let b = shop.power_on(B);
        let (status, reply) = press(&service);
        assert_eq!(status, 200, "refuses={refuses} {reply}");
        assert_eq!(stops(&b), 1);
    }
}

/// 发送线程收尾：把任务从“在刻”转成“停机状态不明”，再放开自己手里的。
fn settle_as_uncertain(service: &ApiService, id: &str, uncertain: Arc<UncertainJob>) {
    let mut running = service.active_jobs.lock().unwrap();
    let mut unknown = service.uncertain_jobs.lock().unwrap();
    running.remove(id);
    unknown.insert(id.into(), uncertain);
}

/// 串口在刻时断线，重连途中任务正好转成“停机状态不明”：等旧句柄放开再重开，转过去的记录也不留断掉的句柄。
/// `early` 时转换读到的还是“没断线”，会把旧句柄一起带过去。
#[test]
fn running_serial_job_turning_uncertain_mid_redial_is_still_stopped() {
    for early in [false, true] {
        let (service, machine, old) = serial_shop(false);
        let (link, open) = DeadLink::new(true);
        *old.lock().unwrap() = Some(open);
        let slot: Arc<Mutex<Option<Arc<UncertainJob>>>> = Default::default();
        let job_slot: Arc<Mutex<Option<Arc<ActiveJob>>>> = Default::default();
        if early {
            let (made, job) = (slot.clone(), job_slot.clone());
            *link.on_write.lock().unwrap() = Some(Box::new(move || {
                let job = job.lock().unwrap().take().unwrap();
                *made.lock().unwrap() = Some(UncertainJob::from_active(&job, Some(serial())));
            }));
        }
        let job = run_job_on(&service, "wf-s", PORT, serial(), Arc::new(link));
        *job_slot.lock().unwrap() = Some(job.clone());
        let sender = {
            let (service, job_slot) = (service.clone(), job_slot.clone());
            std::thread::spawn(move || {
                wait_until("急停记下断线", || {
                    job.progress.connection_lost.load(Ordering::Acquire)
                });
                job_slot.lock().unwrap().take();
                let uncertain = slot
                    .lock()
                    .unwrap()
                    .take()
                    .unwrap_or_else(|| UncertainJob::from_active(&job, Some(serial())));
                assert_eq!(uncertain.current_handle().is_some(), early);
                settle_as_uncertain(&service, "wf-s", uncertain.clone());
                uncertain
            })
        };
        let (status, reply) = press(&service);
        assert_eq!(status, 200, "early={early} {reply}");
        assert_eq!(stops(&machine), 1, "early={early}");
        let uncertain = sender.join().unwrap();
        assert!(uncertain.current_handle().is_none(), "early={early}");
        // 转过去之后再按，照样停得到
        let (status, reply) = press(&service);
        assert_eq!(status, 200, "early={early} {reply}");
        assert_eq!(stops(&machine), 2, "early={early}");
    }
}

/// 两次急停共用同一条已断的串口长连接：前一次等后一次也写失败、放开之后，才能重开。
struct SharedDeadLink {
    lifetime: Arc<()>,
    open: Arc<std::sync::atomic::AtomicUsize>,
    writes: Arc<std::sync::atomic::AtomicUsize>,
    first_gave_up: Box<dyn Fn() -> bool + Send + Sync>,
}

impl Drop for SharedDeadLink {
    fn drop(&mut self) {
        self.open.fetch_sub(1, Ordering::AcqRel);
    }
}

impl laser_device::DeviceTransport for SharedDeadLink {
    fn serial_lifetime(&self) -> std::sync::Weak<()> {
        Arc::downgrade(&self.lifetime)
    }
    fn write_line(&self, _line: &str) -> Result<(), String> {
        Err("broken pipe".into())
    }
    fn write_realtime(&self, _command: laser_device::RealtimeCommand) -> Result<(), String> {
        if self.writes.fetch_add(1, Ordering::AcqRel) == 0 {
            wait_until("后一次也借到这条连接", || {
                self.writes.load(Ordering::Acquire) > 1
            });
        } else {
            wait_until("前一次写失败并放开", || (self.first_gave_up)());
        }
        Err("broken pipe".into())
    }
    fn read_line(&self) -> Result<Option<String>, String> {
        Ok(None)
    }
}

#[test]
fn two_quick_presses_on_a_dead_idle_serial_session_still_get_through() {
    let (service, machine, old) = serial_shop(true);
    let open = Arc::new(std::sync::atomic::AtomicUsize::new(1));
    let writes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    *old.lock().unwrap() = Some(open.clone());
    service.set_laser_connected_spec(&serial());
    let targets = service.short_io_targets.clone();
    service.store_persistent_session(crate::service::PersistentTargetSession {
        target_key: crate::machine_profiles::connection_target_key(&serial()),
        canonical_target: PORT.into(),
        raw_transport: Arc::new(SharedDeadLink {
            lifetime: Arc::new(()),
            open,
            writes: writes.clone(),
            first_gave_up: Box::new(move || !crate::jobs::short_io_contains(&targets, PORT)),
        }),
        deferred_handshake: false,
    });
    let first = {
        let service = service.clone();
        std::thread::spawn(move || press(&service))
    };
    wait_until("前一次开始写", || writes.load(Ordering::Acquire) == 1);
    let second = press(&service);
    let first = first.join().unwrap();
    assert_eq!((first.0, second.0), (200, 200), "{first:?} {second:?}");
    assert!(stops(&machine) >= 1);
}

/// 派线程失败的那台恰好卡住时，别的台也已经写出。
#[test]
fn a_stuck_machine_without_its_own_thread_does_not_hold_up_the_rest() {
    let other_done = Arc::new(AtomicBool::new(false));
    let works: Vec<Box<dyn CloneWork>> = vec![
        Box::new({
            let other = other_done.clone();
            move || {
                // 卡到另一台写完为止；轮不到另一台就一直卡到放弃
                let give_up = Instant::now() + Duration::from_secs(2);
                while !other.load(Ordering::Acquire) && Instant::now() < give_up {
                    std::thread::yield_now();
                }
                other.load(Ordering::Acquire)
            }
        }),
        Box::new({
            let done = other_done.clone();
            move || {
                done.store(true, Ordering::Release);
                true
            }
        }),
    ];
    let first = AtomicBool::new(true);
    let results = crate::estop::run_on_each(
        works.into_iter().map(|work| move || work.run()).collect(),
        Instant::now() + Duration::from_secs(5),
        |work| {
            if first.swap(false, Ordering::AcqRel) {
                return Err(std::io::Error::other("线程数已满"));
            }
            std::thread::spawn(work);
            Ok(())
        },
    );
    assert_eq!(results, [Some(true), Some(true)]);
}

trait CloneWork: Send {
    fn run(&self) -> bool;
    fn duplicate(&self) -> Box<dyn CloneWork>;
}

impl<F: Fn() -> bool + Clone + Send + 'static> CloneWork for F {
    fn run(&self) -> bool {
        self()
    }
    fn duplicate(&self) -> Box<dyn CloneWork> {
        Box::new(self.clone())
    }
}

impl Clone for Box<dyn CloneWork> {
    fn clone(&self) -> Self {
        (**self).duplicate()
    }
}

/// 一次读进来两个请求：后一个的到达时刻是读进来那一刻，不是轮到处理它的那一刻。
#[test]
fn request_already_received_keeps_its_arrival_time() {
    use std::io::Write;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut server, _) = listener.accept().unwrap();
    let request =
        "POST /api/safe-action HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\n{}";
    client.write_all(request.repeat(3).as_bytes()).unwrap();
    client.shutdown(std::net::Shutdown::Write).unwrap();
    // 等三个都进了接收缓冲，保证一次读完
    let mut peeked = vec![0u8; request.len() * 3];
    wait_until("三个请求都到了", || {
        server.peek(&mut peeked).unwrap() == request.len() * 3
    });
    let mut carry = Default::default();
    let idle = Duration::from_secs(1);
    let mut read = || {
        let (bytes, at) =
            crate::server::read_http_request_buffered(&mut server, &mut carry, idle).unwrap();
        assert_eq!(bytes, request.as_bytes());
        at
    };
    let first = read();
    let handling_first = Instant::now();
    while Instant::now() == handling_first {}
    let (second, third) = (read(), read());
    assert!(first <= second && second <= handling_first, "第二个记晚了");
    assert!(third <= handling_first, "第三个记晚了");
}

fn pending(s: &ApiService) {
    let job = run_job_on(s, "a", A, tcp(A), Arc::new(laser_device::FakeGrbl::new([])));
    s.active_jobs.lock().unwrap().remove("a");
    s.uncertain_jobs.lock().unwrap().insert(
        "a".into(),
        crate::jobs::UncertainJob::from_active(&job, None),
    );
}

fn air(s: &ApiService, id: &str, target: &str) {
    s.manual_air_off_alerts.lock().unwrap().insert(
        target.into(),
        crate::jobs::ManualAirOffAlert {
            run: None,
            generation: Default::default(),
            job_id: id.into(),
            target: target.into(),
            hint: "关气泵".into(),
            created_at: 1,
        },
    );
}

fn alerts(s: &ApiService) -> serde_json::Value {
    s.dispatch_json(
        "GET",
        "/api/jobs/stop-targets",
        &serde_json::Value::Null,
        laser_contracts::CallerContext::Desktop,
    )
    .1["result"]
        .clone()
}

fn ack(s: &ApiService, id: &str, token: &serde_json::Value) -> u16 {
    let (status, body) = post(
        s,
        "/api/jobs/acknowledge-stop",
        serde_json::json!({"job_id":id,"confirmed":true,"confirm_token":token}),
    );
    if status == 409 {
        assert_eq!(body["detail"]["error_code"], "state_changed", "{body}");
    }
    status
}

#[test]
fn confirm_changed_air_set_never_partially_acknowledges() {
    for id in ["a", "other"] {
        let (s, _) = shop();
        pending(&s);
        let first = alerts(&s);
        let key = "network:192.0.2.1:23";
        air(&s, id, key);
        assert_eq!(ack(&s, "a", &first["jobs"][0]["confirm_token"]), 409);
        let both = alerts(&s);
        assert_eq!(both["jobs"][0]["clears_air"], true);
        assert_eq!(both["manual_air_off_alerts"][0]["clears_stop"], id == "a");
        air(&s, id, key);
        assert_eq!(
            ack(&s, "a", &both["jobs"][0]["confirm_token"]),
            409,
            "同秒同编号替换也要失效"
        );
        let replaced = alerts(&s);
        s.manual_air_off_alerts.lock().unwrap().clear();
        assert_eq!(ack(&s, "a", &replaced["jobs"][0]["confirm_token"]), 409);
        assert_eq!(alerts(&s)["jobs"][0]["clears_air"], false);
        air(&s, id, key);
        assert_eq!(ack(&s, "a", &alerts(&s)["jobs"][0]["confirm_token"]), 200);
        assert!(s.uncertain_jobs.lock().unwrap().is_empty());
        assert!(s.manual_air_off_alerts.lock().unwrap().is_empty());
    }
}

#[test]
fn confirm_same_id_reentry_and_estop_invalidate_tokens() {
    let (s, _) = shop();
    pending(&s);
    let token = alerts(&s)["jobs"][0]["confirm_token"].clone();
    assert!(token.is_string());
    pending(&s);
    assert_eq!(ack(&s, "a", &token), 409);
    let next = alerts(&s)["jobs"][0]["confirm_token"].clone();
    crate::jobs::bump_target_estop_epoch(&s.target_estop_epochs, A);
    assert_eq!(ack(&s, "a", &next), 409);
    assert_eq!(ack(&s, "a", &serde_json::Value::Null), 409);
    assert_eq!(s.uncertain_jobs.lock().unwrap().len(), 1);
}

#[test]
fn concurrent_confirmation_has_one_winner() {
    let (s, _) = shop();
    pending(&s);
    air(&s, "b", B);
    let token = alerts(&s)["jobs"][0]["confirm_token"].clone();
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let submit = || {
            start.wait();
            ack(&s, "a", &token)
        };
        let other = scope.spawn(submit);
        let mut results = [submit(), other.join().unwrap()];
        results.sort();
        assert_eq!(results, [200, 409]);
    });
    let item = &alerts(&s)["manual_air_off_alerts"][0];
    assert_eq!(item["job_id"], "b");
    assert_eq!(ack(&s, "b", &item["confirm_token"]), 200);
}

pub(super) fn unlock_request(s: &ApiService) -> serde_json::Value {
    let spec = tcp(A);
    s.set_laser_connected_spec(&spec);
    s.update_live_machine_status(
        &crate::machine_profiles::connection_target_key(&spec),
        "network",
        laser_device::parse_status_report("<Alarm|MPos:0,0,0>").unwrap(),
        false,
    );
    let info = s
        .dispatch_json(
            "GET",
            "/api/system/info",
            &serde_json::Value::Null,
            laser_contracts::CallerContext::Desktop,
        )
        .1;
    let token = &info["result"]["laser_live_status"]["unlock_token"];
    assert!(token.is_string(), "{}", info["result"]["laser_live_status"]);
    serde_json::json!({"action":"unlock","confirmed":true,"host":"192.0.2.1","connection_mode":"network","telnet_port":23,"unlock_token":token})
}

#[test]
fn confirm_unlock_requires_fresh_alarm_without_fallback() {
    for state in [
        "Alarm", "Idle", "Run", "Hold:0", "Door:0", "EOF", "timeout", "legacy",
    ] {
        let machine = AlarmMachine::new(if state == "legacy" { "Idle" } else { state });
        let wire = &machine.wire;
        let s = ApiService::new(
            test_loopback_settings(),
            laser_contracts::builtin_material_library(),
        )
        .with_transport_factory(machine.factory());
        let mut req = unlock_request(&s);
        if state == "legacy" {
            req.as_object_mut().unwrap().remove("unlock_token");
        }
        let (status, body) = post(&s, "/api/safe-action", req);
        let allowed = matches!(state, "Alarm" | "legacy");
        assert_eq!(status, if allowed { 200 } else { 409 }, "{state} {body}");
        if !allowed {
            assert_eq!(body["detail"]["error_code"], "state_changed", "{body}");
        }
        assert_eq!(
            wire.lines().iter().filter(|l| *l == "$X").count(),
            usize::from(allowed),
            "{state}"
        );
        assert!(!wire.realtime().contains(&0x18));
        if state != "legacy" {
            assert_eq!(wire.realtime().first(), Some(&b'?'));
        }
        assert!(s.uncertain_jobs.lock().unwrap().is_empty());
    }
}

#[test]
fn confirm_restart_or_estop_rejects_old_unlock_before_open() {
    let (s, shop1) = shop();
    let request = unlock_request(&s);
    let (next, shop2) = shop();
    let _ = unlock_request(&next);
    crate::jobs::bump_untargeted_estop_epoch(&s.target_estop_epochs);
    for service in [&s, &next] {
        let (status, body) = post(service, "/api/safe-action", request.clone());
        assert_eq!(status, 409, "{body}");
        assert_eq!(body["detail"]["error_code"], "state_changed");
    }
    assert!(shop1.dialed().is_empty() && shop2.dialed().is_empty());
}

#[test]
fn confirm_approval_rechecks_alarm_and_epoch() {
    for (stopped, state) in [(false, "Idle"), (true, "Alarm"), (false, "Alarm")] {
        let db = Arc::new(Mutex::new(laser_runtime::RuntimeDb::open_memory().unwrap()));
        let machine = AlarmMachine::new(state);
        let s = ApiService::new(
            test_loopback_settings(),
            laser_contracts::builtin_material_library(),
        )
        .with_transport_factory(machine.factory())
        .with_strict_mode(true)
        .with_runtime_db(db.clone())
        .with_approval_service(Arc::new(approval::ApprovalService::new(db)));
        let session = s.enable_desktop_session().unwrap();
        let req = unlock_request(&s);
        let (_, pending) = post_with_ctx(
            &s,
            "/api/safe-action",
            &req,
            laser_contracts::CallerContext::Lan {
                pairing_id: "pair_test".into(),
            },
        );
        let id = pending["result"]["approval_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{pending}"));
        let record = s.approvals().unwrap().get(id).unwrap();
        assert_eq!(record.request.unwrap()["unlock_token"], req["unlock_token"]);
        assert!(machine.wire.lines().is_empty());
        if stopped {
            crate::jobs::bump_target_estop_epoch(&s.target_estop_epochs, A);
        }
        let (_, response) = desktop_request(
            &s,
            "POST",
            &format!("/v1/approvals/{id}/approve"),
            Some(&serde_json::json!({"digest":record.digest})),
            Some(&session),
        );
        let sent = machine.wire.lines();
        assert_eq!(sent.is_empty(), stopped, "{response}");
        assert_eq!(
            machine.unlocks(),
            usize::from(!stopped && state == "Alarm"),
            "{response}"
        );
        assert!(s.uncertain_jobs.lock().unwrap().is_empty());
    }
}

#[test]
fn confirm_estop_during_alarm_query_blocks_unlock() {
    let (ready, waiting) = std::sync::mpsc::channel();
    let (release, blocked) = std::sync::mpsc::channel();
    let blocked = Mutex::new(blocked);
    let mut machine = AlarmMachine::new("Alarm");
    let wire = machine.wire.clone();
    machine.after_query = Some(Arc::new(move || {
        ready.send(()).unwrap();
        blocked
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
    }));
    let s = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_transport_factory(machine.factory());
    let req = unlock_request(&s);
    std::thread::scope(|scope| {
        let unlock = scope.spawn(|| post(&s, "/api/safe-action", req));
        waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        let stop=scope.spawn(||post(&s,"/api/safe-action",serde_json::json!({"action":"emergency_stop","confirmed":true,"host":"192.0.2.1","connection_mode":"network","telnet_port":23})));
        let deadline = Instant::now() + Duration::from_secs(3);
        while !wire.realtime().contains(&0x18) && Instant::now() < deadline {
            std::thread::yield_now();
        }
        let stopped = wire.realtime().contains(&0x18);
        release.send(()).unwrap();
        let (status, body) = unlock.join().unwrap();
        stop.join().unwrap();
        assert!(stopped, "急停不等解锁查询");
        assert_ne!(status, 200, "{body}");
        assert_eq!(s.uncertain_jobs.lock().unwrap().len(), 1);
        assert!(!wire.lines().iter().any(|l| l == "$X"));
    });
}

#[test]
fn confirm_restart_invalidates_stop_and_air_even_with_identical_records() {
    let (s, _) = shop();
    pending(&s);
    air(&s, "b", B);
    let old = alerts(&s);
    let (next, _) = shop();
    // 刻意保留记录代次，单独验证宿主代次参与凭证。
    *next.uncertain_jobs.lock().unwrap() = s.uncertain_jobs.lock().unwrap().clone();
    *next.manual_air_off_alerts.lock().unwrap() = s.manual_air_off_alerts.lock().unwrap().clone();
    let current = alerts(&next);
    assert_eq!(ack(&next, "a", &old["jobs"][0]["confirm_token"]), 409);
    assert_eq!(
        ack(
            &next,
            "b",
            &old["manual_air_off_alerts"][0]["confirm_token"]
        ),
        409
    );
    assert_eq!(alerts(&next), current);
}

#[test]
fn confirm_valid_token_never_grants_operator_authority() {
    use laser_contracts::CallerContext;
    let db = laser_runtime::RuntimeDb::open_memory().unwrap();
    db.voice_device_seen("test", "client", "", "", "", 0.0)
        .unwrap();
    db.set_voice_device_status("test", laser_runtime::VOICE_DEVICE_ALLOWED, 0.0)
        .unwrap();
    let s = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_db(Arc::new(Mutex::new(db)));
    s.register_voice_session("test", "client", "test").unwrap();
    pending(&s);
    let current = alerts(&s);
    let req = serde_json::json!({"job_id":"a","confirmed":true,"confirm_token":current["jobs"][0]["confirm_token"]});
    for ctx in [
        CallerContext::Voice {
            device_id: "test".into(),
            session_id: "test".into(),
        },
        CallerContext::McpBridge,
        CallerContext::Lan {
            pairing_id: String::new(),
        },
    ] {
        let (status, body) = post_with_ctx(&s, "/api/jobs/acknowledge-stop", &req, ctx);
        assert_eq!(status, 403, "{body}");
        assert_eq!(
            body["detail"]["error_code"],
            "operator_confirmation_required"
        );
        assert_eq!(alerts(&s), current);
    }
}

// 只在写出对应命令时产生应答，避免把未来的状态预装进读缓冲。
#[derive(Clone)]
struct AlarmMachine {
    wire: laser_device::FakeGrbl,
    input: Arc<Mutex<std::collections::VecDeque<String>>>,
    state: Arc<Mutex<&'static str>>,
    after_query: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl AlarmMachine {
    fn new(state: &'static str) -> Self {
        Self {
            wire: laser_device::FakeGrbl::new([]),
            input: Default::default(),
            state: Arc::new(Mutex::new(state)),
            after_query: None,
        }
    }

    fn factory(&self) -> TransportFactory {
        let machine = self.clone();
        Arc::new(move |_| Ok(Box::new(machine.clone())))
    }

    fn unlocks(&self) -> usize {
        self.wire.lines().iter().filter(|s| *s == "$X").count()
    }
}

impl laser_device::DeviceTransport for AlarmMachine {
    fn write_line(&self, line: &str) -> Result<(), String> {
        self.wire.write_line(line)?;
        let state = *self.state.lock().unwrap();
        let mut input = self.input.lock().unwrap();
        match line {
            "$$" if state == "broken" => (),
            "$$" => input.extend(["$32=1", "$22=0", "ok"].map(str::to_owned)),
            "$CD" => {
                input.push_back("error:3".into());
                match state {
                    "stale" => input.push_back("<Alarm|MPos:0,0,0>".into()),
                    "flood" => input.extend(vec!["<Alarm|MPos:0,0,0>".into(); 32]),
                    "dirty" => input.push_back("ok".into()),
                    _ => (),
                }
            }
            "$X" => {
                *self.state.lock().unwrap() = "Idle";
                input.push_back("ok".into());
            }
            _ => panic!("意外写入 {line}"),
        }
        Ok(())
    }
    fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
        self.wire.write_realtime(cmd)?;
        if cmd.byte() == b'?' {
            let state = match *self.state.lock().unwrap() {
                "timeout" | "EOF" => return Ok(()),
                "stale" => "Idle",
                s => s,
            };
            self.input
                .lock()
                .unwrap()
                .push_back(format!("<{state}|MPos:0,0,0>"));
        }
        Ok(())
    }
    fn read_line(&self) -> Result<Option<String>, String> {
        let line = self.input.lock().unwrap().pop_front();
        if let Some(line) = line {
            if line.starts_with('<')
                && self.wire.realtime().contains(&b'?')
                && let Some(f) = &self.after_query
            {
                f();
            }
            return Ok(Some(line));
        }
        if *self.state.lock().unwrap() == "broken"
            || self.wire.realtime().contains(&b'?') && *self.state.lock().unwrap() == "EOF"
        {
            return Ok(None);
        }
        Err("timeout".into())
    }
}

fn serial_alarm(state: &'static str) -> (ApiService, AlarmMachine, serde_json::Value) {
    let machine = AlarmMachine::new(state);
    let s = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_serial_port_lister(Arc::new(Vec::new))
    .with_persistent_transport_factory(Arc::new(|_| panic!("不得重开串口")));
    let spec = serial();
    let target = crate::machine_profiles::connection_target_key(&spec);
    s.set_laser_connected_spec(&spec);
    s.store_persistent_session(crate::service::PersistentTargetSession {
        target_key: target.clone(),
        canonical_target: spec.canonical_target_key(),
        raw_transport: Arc::new(machine.clone()),
        deferred_handshake: false,
    });
    s.update_live_machine_status(
        &target,
        "serial",
        laser_device::parse_status_report("<Alarm|MPos:0,0,0>").unwrap(),
        false,
    );
    let info = s
        .dispatch_json(
            "GET",
            "/api/system/info",
            &serde_json::Value::Null,
            laser_contracts::CallerContext::Desktop,
        )
        .1;
    let token = &info["result"]["laser_live_status"]["unlock_token"];
    assert!(token.is_string());
    let laser_device::ConnectionSpec::Serial { port, baud_rate } = spec else {
        unreachable!()
    };
    let request = serde_json::json!({"action":"unlock","confirmed":true,"connection_mode":"serial","port":port,"baudrate":baud_rate,"unlock_token":token});
    (s, machine, request)
}

#[test]
fn confirm_serial_three_rejections_keep_polling() {
    let (s, machine, request) = serial_alarm("Idle");
    for _ in 0..3 {
        let (code, body) = post(&s, "/api/safe-action", request.clone());
        assert_eq!(code, 409, "{body}");
        assert_eq!(machine.unlocks(), 0);
        assert!(s.has_persistent_session());
        assert_eq!(s.current_laser_live_status_json(false)["state"], "Idle");
    }
    *machine.state.lock().unwrap() = "Alarm";
    s.check_connected_target_presence();
    assert_eq!(s.current_laser_live_status_json(false)["state"], "Alarm");
    assert_eq!(machine.wire.realtime(), b"????");
}

#[test]
fn confirm_serial_home_disabled_keeps_session() {
    let (s, machine, mut request) = serial_alarm("Idle");
    request["action"] = "home".into();
    request.as_object_mut().unwrap().remove("unlock_token");
    let (code, body) = post(&s, "/api/safe-action", request);
    assert_eq!(code, 400, "{body}");
    assert_eq!(body["detail"], "homing_disabled", "{body}");
    assert!(s.has_persistent_session());
    assert!(!machine.wire.lines().iter().any(|s| s == "$H"));
}

#[test]
fn confirm_serial_loss_clears_live_status() {
    for state in ["timeout", "EOF", "broken", "dirty", "flood"] {
        let (s, machine, request) = serial_alarm(state);
        let (code, body) = post(&s, "/api/safe-action", request);
        assert_eq!(
            code,
            if state == "broken" { 400 } else { 409 },
            "{state} {body}"
        );
        if matches!(state, "dirty" | "flood") {
            assert!(machine.wire.realtime().is_empty());
        }
        assert!(!s.has_persistent_session());
        assert_eq!(machine.unlocks(), 0);
        assert!(s.current_laser_live_status_json(false).is_null(), "{state}");
    }
}

#[test]
fn confirm_stale_alarm_before_query_never_unlocks() {
    let (s, machine, request) = serial_alarm("stale");
    let (code, body) = post(&s, "/api/safe-action", request);
    assert_eq!(machine.unlocks(), 0, "{body}");
    assert_eq!(code, 409);
    assert_eq!(s.current_laser_live_status_json(false)["state"], "Idle");
}

#[test]
fn confirm_disconnected_target_rejected_before_open() {
    let (s, dial) = shop();
    let req = unlock_request(&s);
    s.set_laser_connected_spec(&tcp(B));
    let (code, body) = post(&s, "/api/safe-action", req);
    assert_eq!(code, 409, "{body}");
    assert_eq!(body["detail"]["error_code"], "state_changed");
    assert!(dial.dialed().is_empty());
}

#[test]
fn confirm_epoch_only_changes_during_query() {
    let s = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    );
    let epochs = s.target_estop_epochs.clone();
    let mut machine = AlarmMachine::new("Alarm");
    machine.after_query = Some(Arc::new(move || {
        crate::jobs::bump_target_estop_epoch(&epochs, A)
    }));
    let s = s.with_transport_factory(machine.factory());
    let (code, body) = post(&s, "/api/safe-action", unlock_request(&s));
    assert_eq!(code, 409, "{body}");
    assert_eq!(machine.unlocks(), 0);
}

#[test]
fn confirm_approval_digest_binds_unlock_token() {
    let (s, _) = shop();
    let req = unlock_request(&s);
    let facts = crate::approval::safe_action_digest_facts(req.as_object().unwrap());
    assert_eq!(facts["unlock_token"], req["unlock_token"]);
}

#[test]
fn confirm_permission_revoked_during_query() {
    let machine = AlarmMachine::new("Alarm");
    let fake = machine.clone();
    let args: laser_contracts::LaserSafeActionArgs =
        serde_json::from_value(unlock_request(&shop().0)).unwrap();
    let opener: laser_tools::TransportOpener = Arc::new(move |_, _| Ok(Box::new(fake.clone())));
    let res = laser_tools::execute_laser_safe_action_with_gate(&args, &opener, &|| {
        machine.wire.realtime().is_empty()
    });
    assert_eq!(res.detail.as_deref(), Some("state_changed"));
    assert_eq!(machine.wire.realtime(), b"?");
    assert_eq!(machine.unlocks(), 0);
}

mod unlock_lines;

#[test]
fn same_id_ack_keeps_other_machine_air() {
    let (s, _) = shop();
    pending(&s);
    air(&s, "a", A);
    air(&s, "a", B);
    assert_eq!(ack(&s, "a", &alerts(&s)["jobs"][0]["confirm_token"]), 200);
    assert_eq!(alerts(&s)["manual_air_off_alerts"][0]["target"], B);
}

mod restart;
