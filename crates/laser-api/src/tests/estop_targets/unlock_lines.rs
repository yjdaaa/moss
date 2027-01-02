//! 带凭证解锁借用真实的长连接槽。只在复查阶段向 FakeGrbl 插入异步行。
use super::*;
use laser_device::{DeviceTransport, RealtimeCommand};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Drain,
    Reply,
}

struct SerialInput {
    machine: AlarmMachine,
    phase: Phase,
    lines: Mutex<VecDeque<(&'static str, u64)>>,
}

impl SerialInput {
    // 即时行进入与握手共享的实际接收队列，未读的兄弟行会被下次 $$ 读到。
    fn enqueue_ready(&self) {
        let mut lines = self.lines.lock().unwrap();
        let mut input = self.machine.input.lock().unwrap();
        while let Some(&(line, 0)) = lines.front() {
            input.push_back(line.into());
            lines.pop_front();
        }
    }
}

impl DeviceTransport for SerialInput {
    fn write_line(&self, line: &str) -> Result<(), String> {
        self.machine.write_line(line)?;
        if line == "$CD" && self.phase == Phase::Drain {
            self.enqueue_ready();
        }
        Ok(())
    }
    fn write_realtime(&self, cmd: RealtimeCommand) -> Result<(), String> {
        if cmd.byte() == b'?' && self.phase == Phase::Reply {
            self.enqueue_ready();
        }
        self.machine.write_realtime(cmd)
    }
    fn read_line(&self) -> Result<Option<String>, String> {
        self.machine.read_line()
    }
    fn read_line_timeout(&self, _: Duration) -> Result<Option<String>, String> {
        let phase = if self.machine.wire.realtime().contains(&b'?') {
            Phase::Reply
        } else {
            Phase::Drain
        };
        if phase == self.phase
            && self.machine.wire.lines().last().is_some_and(|s| s == "$CD")
            && let Some((line, ms)) = self.lines.lock().unwrap().pop_front()
        {
            // 模拟 Windows 不按请求缩短底层读超时，返回指定时刻到达的行。
            if ms > 0 {
                std::thread::sleep(Duration::from_millis(ms));
            }
            return Ok(Some(line.into()));
        }
        self.machine.read_line()
    }
}

fn inject(s: &ApiService, machine: &AlarmMachine, phase: Phase, lines: Vec<(&'static str, u64)>) {
    let mut session = s
        .take_persistent_session_matching(&serial().canonical_target_key())
        .unwrap();
    session.raw_transport = Arc::new(SerialInput {
        machine: machine.clone(),
        phase,
        lines: Mutex::new(lines.into()),
    });
    s.store_persistent_session(session);
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Expected {
    Unlock,
    Idle,
    NewAlarm,
    Dirty,
}

fn check(phase: Phase, lines: Vec<(&'static str, u64)>, expected: Expected) {
    let (s, machine, request) = serial_alarm("Alarm");
    let label = format!("{phase:?} {lines:?}");
    inject(&s, &machine, phase, lines);
    let (code, body) = post(&s, "/api/safe-action", request);
    let success = expected == Expected::Unlock;
    assert_eq!(machine.unlocks(), usize::from(success), "{label} {body}");
    assert_eq!(code, if success { 200 } else { 409 }, "{label} {body}");
    assert_eq!(
        s.has_persistent_session(),
        expected != Expected::Dirty,
        "{label} {body}"
    );
    assert!(!machine.wire.realtime().contains(&0x18));
    assert!(s.uncertain_jobs.lock().unwrap().is_empty());
    if !success {
        assert_eq!(body["detail"]["error_code"], "state_changed", "{label}");
        assert_eq!(
            machine.wire.realtime().contains(&b'?'),
            phase == Phase::Reply || expected == Expected::NewAlarm,
            "{label}"
        );
    }
    if expected == Expected::NewAlarm {
        assert!(
            body["result"]
                .as_str()
                .unwrap()
                .contains("机器刚刚又报了警，请重新核对"),
            "{label} {body}"
        );
    }
    if success {
        s.check_connected_target_presence();
    }
    let live = s.current_laser_live_status_json(false);
    match expected {
        Expected::Dirty => assert!(live.is_null(), "{label} {live}"),
        Expected::NewAlarm => assert_eq!(live["state"], "Alarm", "{label}"),
        _ => assert_eq!(live["state"], "Idle", "{label}"),
    }
}

#[test]
fn unlock_line_matrix() {
    use Expected::*;
    for (line, drain, reply) in [
        ("<Idle|MPos:0,0,0>", Unlock, Idle),
        ("<Alarm|MPos:0,0,0>", Unlock, Unlock),
        ("", Unlock, Unlock),
        ("   ", Unlock, Unlock),
        ("[MSG:INFO: WiFi connected]", Unlock, Unlock),
        ("[MSG:WARN: Low memory]", Unlock, Unlock),
        ("[GC:G0 G54]", Unlock, Unlock),
        ("[G54:0,0,0]", Unlock, Unlock),
        ("ALARM:1", NewAlarm, NewAlarm),
        ("[MSG:INFO: ALARM: Hard limit]", NewAlarm, NewAlarm),
        ("ok", Dirty, Dirty),
        ("error:9", Dirty, Dirty),
        ("[MSG:ERR: bad setting]", Dirty, Dirty),
        ("[MSG:FATAL: stopped]", Dirty, Dirty),
        ("Grbl 1.1h", Dirty, Dirty),
        ("[VER:3.7]", Dirty, Dirty),
        ("[MSG:INFO: Restarting]", Dirty, Dirty),
        ("unexpected", Dirty, Dirty),
    ] {
        check(Phase::Drain, vec![(line, 0)], drain);
        check(Phase::Reply, vec![(line, 0)], reply);
    }
}

#[test]
fn unlock_new_alarm_keeps_red_bar_through_repeated_notices() {
    let (s, machine, req) = serial_alarm("Alarm");
    for _ in 0..3 {
        inject(
            &s,
            &machine,
            Phase::Drain,
            vec![
                ("[MSG:WARN: Low memory]", 0),
                ("[GC:G0]", 0),
                ("ALARM:2", 0),
            ],
        );
        let (code, body) = post(&s, "/api/safe-action", req.clone());
        assert_eq!(code, 409, "{body}");
        assert!(s.has_persistent_session());
        let info = s
            .dispatch_json(
                "GET",
                "/api/system/info",
                &serde_json::Value::Null,
                laser_contracts::CallerContext::Desktop,
            )
            .1;
        let live = &info["result"]["laser_live_status"];
        assert_eq!(live["state"], "Alarm");
        assert!(live["unlock_token"].is_string());
        assert_eq!(machine.unlocks(), 0);
    }
}

#[test]
fn unlock_slow_drain_finishes_after_notice() {
    check(
        Phase::Drain,
        vec![("[MSG:INFO: WiFi]", 500), ("ok", 500)],
        Expected::Unlock,
    );
}

#[test]
fn unlock_periodic_status_does_not_exhaust_budget() {
    check(
        Phase::Drain,
        vec![("<Idle|MPos:1,2,3>", 200); 5],
        Expected::Unlock,
    );
}

#[test]
fn unlock_slow_line_still_rejects_alarm_and_dirty_channel() {
    check(Phase::Drain, vec![("ALARM:3", 10)], Expected::NewAlarm);
    check(
        Phase::Drain,
        vec![("[MSG:ERR: fault]", 10)],
        Expected::Dirty,
    );
}

#[test]
fn unlock_notice_flood_is_bounded_in_both_phases() {
    for phase in [Phase::Drain, Phase::Reply] {
        check(phase, vec![("[MSG:INFO: WiFi]", 0); 16], Expected::Dirty);
    }
}

fn paired_alarm(phase: Phase) {
    let (s, machine, request) = serial_alarm("Alarm");
    inject(
        &s,
        &machine,
        phase,
        vec![("[MSG:INFO: ALARM: Hard limit]", 0), ("ALARM:1", 0)],
    );
    let (code, body) = post(&s, "/api/safe-action", request.clone());
    assert_eq!(code, 409, "{body}");
    assert!(
        body["result"]
            .as_str()
            .unwrap()
            .contains("机器刚刚又报了警")
    );
    assert_eq!(machine.unlocks(), 0);
    assert!(s.has_persistent_session());
    assert_eq!(machine.wire.realtime(), b"?");
    let residual = machine.input.lock().unwrap().clone();
    let (code, body) = post(&s, "/api/safe-action", request);
    assert_eq!(code, 200, "{phase:?} 剩余 {residual:?}，再次解锁 {body}");
    assert!(residual.is_empty(), "{residual:?}");
    // 两次发送前核对，加上成功写出 $X 后的 Idle 确认。
    assert_eq!(machine.wire.realtime(), b"???");
    assert_eq!(machine.unlocks(), 1);
    assert!(s.has_persistent_session());
}

#[test]
fn paired_alarm_in_drain_allows_immediate_retry() {
    paired_alarm(Phase::Drain);
}

#[test]
fn paired_alarm_in_reply_allows_immediate_retry() {
    paired_alarm(Phase::Reply);
}

#[test]
fn fresh_alarm_requires_status_and_clean_channel() {
    for phase in [Phase::Drain, Phase::Reply] {
        for state in ["Idle", "timeout", "EOF", "Alarm"] {
            let (s, machine, request) = serial_alarm(state);
            let mut lines = vec![("ALARM:2", 0)];
            if state == "Alarm" {
                lines.push(("ok", 0));
            }
            inject(&s, &machine, phase, lines);
            let (code, body) = post(&s, "/api/safe-action", request);
            assert_eq!(code, 409, "{body}");
            assert_eq!(machine.unlocks(), 0);
            assert_eq!(s.has_persistent_session(), state == "Idle");
            let live = s.current_laser_live_status_json(false);
            if state == "Idle" {
                assert_eq!(live["state"], "Idle");
                assert!(
                    body["result"]
                        .as_str()
                        .unwrap()
                        .contains("机器刚刚又报了警")
                );
            } else {
                assert!(live.is_null());
                assert!(
                    !body["result"]
                        .as_str()
                        .unwrap()
                        .contains("机器刚刚又报了警")
                );
            }
        }
    }
}
