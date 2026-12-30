use super::*;
use crate::*;

#[test]
fn firmware_gate_rejects_spindle_mode() {
    let fake = FakeGrbl::new(["$32=0".to_string()]);
    let mut device = DeviceConnection::new(fake);
    assert!(device.handshake().is_err());
    assert_eq!(device.state(), DeviceState::Alarm);
}

#[test]
fn realtime_commands_are_separate_from_gcode() {
    let fake = FakeGrbl::new(["$32=1", "ok"].map(str::to_owned));
    let mut device = DeviceConnection::new(fake.clone());
    device.handshake().unwrap();
    device.send_line("M5").unwrap();
    device.emergency_stop().unwrap();
    assert_eq!(fake.lines(), vec!["$$".to_string(), "M5".to_string()]);
    assert_eq!(fake.realtime(), vec![0x18]);
    assert_eq!(device.state(), DeviceState::Alarm);
    assert!(
        device.send_line("G0 X0").is_err(),
        "emergency_stop 锁存传输后不得再允许该通道写出顺序指令"
    );
}

#[test]
fn cancel_orders_hold_status_and_reset() {
    let fake = FakeGrbl::new(["$32=1", "ok", "<Hold:0>"].map(str::to_owned));
    let mut device = DeviceConnection::new(fake.clone());
    device.handshake().unwrap();
    device.cancel().unwrap();
    assert_eq!(fake.realtime(), vec![b'!', b'?', 0x18]);
    assert_eq!(device.state(), DeviceState::Alarm);
}

#[test]
fn stream_cancel_preserves_hold_write_failure_and_blocks_sequential_send() {
    struct FailedHold(FakeGrbl);

    impl DeviceTransport for FailedHold {
        fn write_line(&self, line: &str) -> Result<(), String> {
            self.0.write_line(line)
        }

        fn write_realtime(&self, command: RealtimeCommand) -> Result<(), String> {
            self.0.write_realtime(command)?;
            if command == RealtimeCommand::FeedHold {
                return Err("进给保持写入失败".into());
            }
            Ok(())
        }

        fn read_line(&self) -> Result<Option<String>, String> {
            self.0.read_line()
        }
    }

    let fake = FakeGrbl::new(std::iter::empty());
    let mut device = DeviceConnection::new(FailedHold(fake.clone()));
    device.state = DeviceState::Ready;
    device.auto_report_ms = 100;
    assert_eq!(device.cancel().unwrap_err(), "进给保持写入失败");
    assert_eq!(device.state(), DeviceState::Lost);
    assert_eq!(device.auto_report_ms, 0);
    assert!(device.send_line("M5").is_err());
    assert!(fake.lines().is_empty());
    assert_eq!(fake.realtime(), [b'!', 0x18]);
}

#[test]
fn unlock_and_home_recover_alarm_state() {
    // 解锁：ok 之后仍要等到 Idle（FluidNC 可能跑 after_unlock 宏），中间的 [MSG:INFO: Caution: Unlocked] 被忽略
    let fake = FakeGrbl::new(
        [
            "$30=1000",
            "$32=1",
            "ok",
            "<Alarm|MPos:0,0,0>",
            "[MSG:INFO: Caution: Unlocked]",
            "ok",
            "<Run|MPos:0,0,0>",
            "<Idle|MPos:0,0,0>",
        ]
        .map(str::to_owned),
    );
    let mut device = DeviceConnection::new(fake.clone());
    device.handshake().unwrap();
    assert!(
        device
            .verify_job_ready_adaptive(Duration::from_millis(50))
            .is_err()
    );
    assert_eq!(device.state(), DeviceState::Alarm);

    device.unlock().unwrap();
    assert_eq!(device.state(), DeviceState::Ready);
    assert_eq!(fake.lines().last().unwrap(), "$X");

    // 回零：Home 状态视为忙碌持续等待，不再被当成报警
    let fake = FakeGrbl::new(
        [
            "$30=1000",
            "$32=1",
            "ok",
            "<Alarm|MPos:0,0,0>",
            "ok",
            "<Home|MPos:0,0,0>",
            "<Home|MPos:1,0,0>",
            "<Idle|MPos:0,0,0>",
        ]
        .map(str::to_owned),
    );
    let mut device = DeviceConnection::new(fake.clone());
    device.handshake().unwrap();
    assert!(
        device
            .verify_job_ready_adaptive(Duration::from_millis(50))
            .is_err()
    );
    device.home().unwrap();
    assert_eq!(device.state(), DeviceState::Ready);
    assert_eq!(fake.lines().last().unwrap(), "$H");

    // 解锁只收到 ok 而机器一直不回 Idle：不得标记就绪
    let fake = FakeGrbl::new(
        [
            "$30=1000",
            "$32=1",
            "ok",
            "<Alarm|MPos:0,0,0>",
            "ok",
            "<Alarm|MPos:0,0,0>",
        ]
        .map(str::to_owned),
    );
    let mut device = DeviceConnection::new(fake.clone());
    device.handshake().unwrap();
    assert!(
        device
            .verify_job_ready_adaptive(Duration::from_millis(50))
            .is_err()
    );
    assert!(device.unlock().is_err());
    assert_ne!(device.state(), DeviceState::Ready);
}

#[test]
fn ack_wait_tolerates_status_reports_but_flags_lost_after_silent_heartbeat() {
    /// 响应耗尽后模拟"线路沉默"（读超时 Err）而非 EOF，贴近真实串口/TCP 行为
    struct SilentAfterDrain(FakeGrbl);
    impl DeviceTransport for SilentAfterDrain {
        fn write_line(&self, line: &str) -> Result<(), String> {
            self.0.write_line(line)
        }
        fn write_realtime(&self, c: RealtimeCommand) -> Result<(), String> {
            self.0.write_realtime(c)
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            match self.0.read_line()? {
                Some(line) => Ok(Some(line)),
                None => {
                    std::thread::sleep(Duration::from_millis(50));
                    Err("timed out".into())
                }
            }
        }
    }
    // 规划器满载：ack 前夹杂状态报告，不应误判失联
    let fake = FakeGrbl::new([
        "$32=1".into(),
        "ok".into(),
        "<Run|MPos:1,1,0>".into(),
        "ok".into(),
    ]);
    let mut device = DeviceConnection::new(SilentAfterDrain(fake.clone()));
    device.handshake().unwrap();
    assert!(device.send_line_wait_ack("G1 X1").is_ok());
    // 之后完全沉默：先发 ? 心跳，再 500ms 无字节 → Lost
    let started = Instant::now();
    let err = device.send_line_wait_ack("G1 X2").unwrap_err();
    assert!(err.contains("失联"), "{err}");
    assert_eq!(device.state(), DeviceState::Lost);
    assert!(started.elapsed() >= Duration::from_millis(900));
    assert!(fake.realtime().contains(&b'?'));
}

#[test]
fn handshake_consumes_terminal_ack_and_all_settings() {
    let fake = FakeGrbl::new(["$32=1", "$30=1000", "$130=100", "ok", "error:2"].map(str::to_owned));
    let mut device = DeviceConnection::new(fake);
    let settings = device
        .handshake_with_deadline(Duration::from_secs(1))
        .unwrap();
    assert_eq!(settings.len(), 3);
    assert_eq!(device.max_spindle_speed, Some(1000.0));
    assert_eq!(device.send_line_wait_ack("M5").unwrap_err(), "error:2");
    assert_eq!(device.report_status_mask, None);
}

#[test]
fn handshake_without_terminal_ack_never_becomes_ready() {
    let mut device = DeviceConnection::new(FakeGrbl::new(["$32=1".into()]));
    assert!(device.handshake().unwrap_err().contains("缺少终止 ok"));
    assert_ne!(device.state(), DeviceState::Ready);
}

#[test]
fn preflight_requires_valid_power_scale_and_idle() {
    // 缺少 $30 或非有限正数：拒绝且不发任何指令（包括 ? 预检）
    for max in [None, Some("0"), Some("NaN"), Some("inf"), Some("-5")] {
        let mut responses: Vec<String> = max.map(|m| format!("$30={m}")).into_iter().collect();
        responses.extend(["$32=1".to_string(), "ok".to_string()]);
        let fake = FakeGrbl::new(responses);
        let mut device = DeviceConnection::new(fake.clone());
        device.handshake().unwrap();
        assert!(
            device
                .verify_job_ready_adaptive(Duration::from_secs(1))
                .unwrap_err()
                .contains("$30"),
            "{max:?}"
        );
        assert_eq!(fake.lines(), ["$$"]);
        assert!(fake.realtime().is_empty());
    }
    for state in [
        "<Run|MPos:0,0,0>",
        "<Alarm|MPos:0,0,0>",
        "<Hold:0>",
        "<Check>",
        "<Idle|SD:50,file.nc>",
    ] {
        let fake = FakeGrbl::new(["$30=1000", "$32=1", "ok", state].map(str::to_owned));
        let mut device = DeviceConnection::new(fake.clone());
        device.handshake().unwrap();
        assert!(
            device
                .verify_job_ready_adaptive(Duration::from_secs(1))
                .is_err(),
            "{state}"
        );
        assert_eq!(fake.lines(), ["$$"]);
    }
    let fake = FakeGrbl::new(["$30=1000", "$32=1", "ok", "<Idle|MPos:0,0,0>"].map(str::to_owned));
    let mut device = DeviceConnection::new(fake);
    device.handshake().unwrap();
    assert_eq!(
        device
            .verify_job_ready_adaptive(Duration::from_secs(1))
            .unwrap(),
        1000.0
    );
}

#[test]
fn verify_job_ready_adaptive_accepts_valid_scales() {
    for max in ["255", "1000", "500"] {
        let fake = FakeGrbl::new([
            format!("$30={max}"),
            "$32=1".into(),
            "ok".into(),
            "<Idle>".into(),
        ]);
        let mut device = DeviceConnection::new(fake);
        device.handshake().unwrap();
        let scale = device
            .verify_job_ready_adaptive(Duration::from_secs(1))
            .unwrap();
        assert_eq!(scale, max.parse::<f64>().unwrap());
    }
}

#[test]
fn wait_until_sd_completed_tracks_percentage_and_finishes_on_idle() {
    let responses = [
        "<Run|MPos:10,20,0|SD:25.00,/sd/job.gcode>".into(),
        "<Run|MPos:30,40,0|SD:75.00,/sd/job.gcode>".into(),
        "<Idle|MPos:0,0,0>".into(),
    ];
    let fake = FakeGrbl::new(responses);
    let mut device = DeviceConnection::new(fake);
    device.state = DeviceState::Ready;
    let progress = Arc::new(JobProgress::default());
    progress.total_lines.store(100, Ordering::Relaxed);
    let cancel = CancellationToken::default();
    device
        .wait_until_sd_completed(Duration::from_secs(2), Some(&progress), Some(&cancel))
        .unwrap();
    assert_eq!(progress.lines_sent.load(Ordering::Relaxed), 100);
    assert_eq!(device.state(), DeviceState::Ready);
}

/// 2026-11-09：表里没有的新错误码也能看到原因——FluidNC 默认 `verbose_errors: true`，
/// 在 `error:N` 之前先发 `[MSG:ERR: …]`，上位机把它拼进报错（不额外发 `$E` 查询）。
#[test]
fn unknown_error_code_still_carries_firmware_explanation() {
    let fake = FakeGrbl::new(
        ["[MSG:ERR: Brand new firmware check failed]", "error:199"].map(str::to_owned),
    );
    let mut device = DeviceConnection::new(fake);
    device.state = DeviceState::Ready;
    let error = device.send_line_wait_ack("G1 X1 F600").unwrap_err();
    assert!(error.contains("error:199"), "{error}");
    assert!(
        error.contains("Brand new firmware check failed"),
        "带上固件自己的原因: {error}"
    );
}

/// 2026-11-09：按 FluidNC 源码规则（JSON 每满 100 个字符切一行；Telnet 原样、串口每段加 `[JSON:`；
/// 哈希为大写十六进制）构造 `$File/ShowHash` 输出，哈希被切成两行时仍能拼出并核对。
#[test]
fn sd_file_hash_is_reassembled_from_100_char_json_chunks() {
    let sha = "9F2C4E7A1B3D5F60718293A4B5C6D7E8F90A1B2C3D4E5F60718293A4B5C6D7E8";
    let json = format!(
        r#"{{"signature":{{"algorithm":"SHA2-256","value":"{sha}"}},"path":"/sd/moss_job.gcode"}}"#
    );
    let chunks: Vec<String> = json
        .as_bytes()
        .chunks(100)
        .map(|chunk| String::from_utf8(chunk.to_vec()).unwrap())
        .collect();
    assert!(
        chunks.len() >= 2 && !chunks[0].contains(sha),
        "哈希确实被切开"
    );
    for uart in [false, true] {
        let mut lines: Vec<String> = chunks
            .iter()
            .map(|chunk| {
                if uart {
                    format!("[JSON:{chunk}")
                } else {
                    chunk.clone()
                }
            })
            .collect();
        lines.push("ok".into());
        let mut device = DeviceConnection::new(FakeGrbl::new(lines.clone()));
        assert_eq!(
            device.verify_sd_file_hash(
                "/sd/moss_job.gcode",
                &sha.to_ascii_lowercase(),
                Duration::from_secs(1)
            ),
            Ok(true),
            "uart={uart}"
        );
        let mut device = DeviceConnection::new(FakeGrbl::new(lines));
        let mismatch = device
            .verify_sd_file_hash(
                "/sd/moss_job.gcode",
                &"0".repeat(64),
                Duration::from_secs(1),
            )
            .unwrap_err();
        assert!(mismatch.contains("不匹配"), "{mismatch}");
    }
    // 固件没有返回哈希（未启用 HashFS）：仍按“没有哈希”处理，由上层拒绝执行
    let mut device = DeviceConnection::new(FakeGrbl::new(["ok".to_owned()]));
    assert_eq!(
        device.verify_sd_file_hash("/sd/x.gcode", &"0".repeat(64), Duration::from_secs(1)),
        Ok(false)
    );
}

#[test]
fn unknown_status_never_triggers_unlock_in_resume_preflight() {
    let fake =
        FakeGrbl::new(["$30=1000", "$32=1", "ok", "<Mystery|MPos:0,0,0>"].map(str::to_owned));
    let mut device = DeviceConnection::new(fake.clone());
    device.handshake().unwrap();
    let err = device
        .verify_job_ready_for_resume(Duration::from_secs(1))
        .unwrap_err();
    assert!(err.contains("未知状态"), "{err}");
    assert_eq!(
        fake.lines(),
        vec!["$$".to_owned()],
        "Unknown 状态绝不能触发自动 $X 解锁"
    );
}

#[test]
fn partial_cd_fails_and_single_axis_cd_preserves_existing_limits() {
    // 1. 仅配置 x 轴的 $CD 不得擦除 $$ 返回的 $131（y 行程）与加速度
    let fake = FakeGrbl::new(
        [
            "$30=1000",
            "$32=1",
            "$130=200",
            "$131=180",
            "$120=900",
            "ok",
            "axes:",
            "  x:",
            "    max_travel_mm: 250",
            "ok",
        ]
        .map(str::to_owned),
    );
    let mut device = DeviceConnection::new(fake);
    device.handshake().unwrap();
    assert_eq!(device.load_features(Duration::from_secs(1)), Ok(true));
    assert_eq!(device.travel_limits.x_travel_mm, Some(250.0));
    assert_eq!(device.travel_limits.y_travel_mm, Some(180.0));
    assert_eq!(device.travel_limits.x_accel_mm_s2, Some(900.0));

    // 2. 半截 $CD（缺少 ok）必须拒收且不得加载或擦除既有行程
    struct StallingCdTransport {
        reads: std::sync::atomic::AtomicUsize,
    }
    impl DeviceTransport for StallingCdTransport {
        fn write_line(&self, _line: &str) -> Result<(), String> {
            Ok(())
        }
        fn write_realtime(&self, _command: RealtimeCommand) -> Result<(), String> {
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            match self.reads.fetch_add(1, Ordering::Relaxed) {
                0 => Ok(Some("$30=1000".into())),
                1 => Ok(Some("$32=1".into())),
                2 => Ok(Some("$130=300".into())),
                3 => Ok(Some("$131=220".into())),
                4 => Ok(Some("ok".into())),
                5 => Ok(Some("axes:".into())),
                6 => Ok(Some("  x:".into())),
                7 => Ok(Some("    max_travel_mm: 50".into())),
                _ => {
                    std::thread::sleep(Duration::from_millis(15));
                    Err("timed out".into())
                }
            }
        }
    }
    let mut dev2 = DeviceConnection::new(StallingCdTransport {
        reads: std::sync::atomic::AtomicUsize::new(0),
    });
    dev2.handshake().unwrap();
    assert!(
        dev2.load_features(Duration::from_millis(60)).is_err(),
        "未收到终止 ok 的半截 $CD 必须失败"
    );
    assert!(dev2.features.is_none());
    assert_eq!(dev2.travel_limits.x_travel_mm, Some(300.0));
    assert_eq!(dev2.travel_limits.y_travel_mm, Some(220.0));
    let dirty_err = dev2.send_line("G1 X1").unwrap_err();
    assert!(dirty_err.contains("未排空"), "{dirty_err}");
}

/// 2026-11-09：FluidNC 的 `$SD/Run` 回推迟应答（文件跑完才回 ok）。发出后直接监控：
/// 发出后的第一次空闲不能当完成，进入 SD 运行后按百分比推进度，收到推迟的 ok 后回到空闲才完成。
#[test]
fn run_sd_file_waits_for_start_then_completes_on_deferred_ok() {
    let responses = [
        "<Idle|MPos:0,0,0>",
        "<Run|MPos:10,20,0|SD:40.00,/sd/job.gcode>",
        "<Run|MPos:30,40,0|SD: job.gcode: Sent>",
        "ok",
        "<Idle|MPos:0,0,0>",
    ]
    .map(str::to_owned);
    let fake = FakeGrbl::new(responses);
    let mut device = DeviceConnection::new(fake.clone());
    device.state = DeviceState::Ready;
    let progress = Arc::new(JobProgress::default());
    progress.total_lines.store(100, Ordering::Relaxed);
    device
        .run_sd_file_and_wait(
            "/sd/job.gcode",
            Duration::from_secs(5),
            Some(&progress),
            None,
        )
        .unwrap();
    assert_eq!(fake.lines(), vec!["$SD/Run=/sd/job.gcode".to_owned()]);
    assert_eq!(progress.lines_sent.load(Ordering::Relaxed), 100);
    assert_eq!(device.state(), DeviceState::Ready);
    assert!(!device.sd_job_active, "结束后放开顺序信道");
}

#[test]
fn run_sd_file_reports_firmware_refusal_and_honours_cancel() {
    // 文件不存在等：固件立即回 error（不是推迟应答），按失败报告
    let fake =
        FakeGrbl::new(["[MSG:ERR: /sd/missing.gcode not found]", "error:60"].map(str::to_owned));
    let mut device = DeviceConnection::new(fake);
    device.state = DeviceState::Ready;
    let error = device
        .run_sd_file_and_wait("/sd/missing.gcode", Duration::from_secs(2), None, None)
        .unwrap_err();
    assert!(error.contains("error:60"), "{error}");

    // 作业进行中取消：走 ! → ? → 0x18 停机序列，不再卡在等推迟的 ok
    let fake = FakeGrbl::new(["<Run|MPos:1,1,0|SD:10.00,/sd/job.gcode>".to_owned()]);
    let mut device = DeviceConnection::new(fake.clone());
    device.state = DeviceState::Ready;
    let cancel = CancellationToken::default();
    let progress = Arc::new(JobProgress::default());
    progress.total_lines.store(100, Ordering::Relaxed);
    cancel.cancel();
    let error = device
        .wait_sd_job(Duration::from_secs(2), Some(&progress), Some(&cancel), true)
        .unwrap_err();
    assert!(error.contains("用户取消"), "{error}");
    assert!(fake.realtime().contains(&0x18), "取消要发出软复位");
}

#[test]
fn verify_sd_file_hash_checks_sha256() {
    let sha = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    let fake = FakeGrbl::new([
        format!(
            "{{\"signature\":{{\"algorithm\":\"SHA2-256\",\"value\":\"{sha}\"}},\"path\":\"/sd/test.gcode\"}}"
        ),
        "ok".to_string(),
    ]);
    let mut device = DeviceConnection::new(fake);
    assert!(
        device
            .verify_sd_file_hash("/sd/test.gcode", sha, Duration::from_secs(1))
            .is_ok()
    );

    // 校验失败分支
    let fake_bad = FakeGrbl::new([
            "{\"signature\":{\"algorithm\":\"SHA2-256\",\"value\":\"0000000000000000000000000000000000000000000000000000000000000000\"},\"path\":\"/sd/test.gcode\"}".to_string(),
            "ok".to_string(),
        ]);
    let mut device_bad = DeviceConnection::new(fake_bad);
    let err = device_bad
        .verify_sd_file_hash("/sd/test.gcode", sha, Duration::from_secs(1))
        .unwrap_err();
    assert!(err.contains("物理校验不匹配"), "{err}");
}

#[test]
fn wait_until_idle_treats_home_and_door_as_transient_not_alarm() {
    let fake = FakeGrbl::new(
        [
            "<Home|MPos:0,0,0>",
            "<Door:1|MPos:0,0,0>",
            "<Hold:0>",
            "<Idle|MPos:0,0,0>",
        ]
        .map(str::to_owned),
    );
    let mut device = DeviceConnection::new(fake);
    device.state = DeviceState::Ready;
    device
        .wait_until_idle(Duration::from_secs(2), None)
        .unwrap();
    assert_eq!(device.state(), DeviceState::Ready);

    for bad in ["<Sleep>", "<Check>", "<Alarm|MPos:0,0,0>"] {
        let mut device = DeviceConnection::new(FakeGrbl::new([bad.to_string()]));
        device.state = DeviceState::Ready;
        let err = device
            .wait_until_idle(Duration::from_secs(1), None)
            .unwrap_err();
        assert!(err.contains("异常状态"), "{bad}: {err}");
    }
}

#[test]
fn preflight_rejects_blocking_pins_and_explains_which_one() {
    for (pins, expect) in [("E", "急停按钮"), ("XF", "故障输入"), ("D", "安全门")] {
        let status = format!("<Idle|MPos:0,0,0|Pn:{pins}>");
        let fake = FakeGrbl::new([
            "$30=1000".to_string(),
            "$32=1".to_string(),
            "ok".to_string(),
            status,
        ]);
        let mut device = DeviceConnection::new(fake);
        device.handshake().unwrap();
        let err = device
            .verify_job_ready_adaptive(Duration::from_secs(1))
            .unwrap_err();
        assert!(err.contains(expect), "{pins}: {err}");
        assert_eq!(device.state(), DeviceState::Alarm);
    }
    // 限位字母 X/Y 不阻断（只是限位开关状态）
    let fake =
        FakeGrbl::new(["$30=1000", "$32=1", "ok", "<Idle|MPos:0,0,0|Pn:XY>"].map(str::to_owned));
    let mut device = DeviceConnection::new(fake);
    device.handshake().unwrap();
    assert!(
        device
            .verify_job_ready_adaptive(Duration::from_secs(1))
            .is_ok()
    );
}

#[test]
fn gcode_preparation_strips_comments_rejects_long_and_non_ascii_lines() {
    assert_eq!(strip_gcode_comments("G1 X1 ; 中文注释"), "G1 X1");
    assert_eq!(strip_gcode_comments("G1 (inline) X2 (more)"), "G1  X2");
    assert_eq!(strip_gcode_comments("; 全注释"), "");
    assert_eq!(strip_gcode_comments("(unclosed G1"), "");

    let text = "; header 中文\nG1 X1 ; trailing\n\nM5\n";
    let p = prepare_gcode_lines(text).unwrap();
    assert_eq!(p.lines, vec!["G1 X1", "M5"]);
    assert_eq!(p.comment_stripped_lines, 2);
    assert_eq!(p.skipped_lines, 2);

    let long = format!("G1 X{}", "1".repeat(260));
    let err = prepare_gcode_lines(&format!("M5\n{long}\n")).unwrap_err();
    assert!(err.contains("第 2 行") && err.contains("254"), "{err}");

    let err = prepare_gcode_lines("G1 X1 Y中\n").unwrap_err();
    assert!(err.contains("非 ASCII"), "{err}");

    // send_line 层同样拒绝，且不写入传输层
    let fake = FakeGrbl::new([]);
    let mut device = DeviceConnection::new(fake.clone());
    device.state = DeviceState::Ready;
    assert!(device.send_line(&long).is_err());
    assert!(fake.lines().is_empty());
}

#[test]
fn sd_wait_rejects_sequential_commands_and_parses_sent_terminator() {
    let responses = [
        "<Run|MPos:10,20,0|SD:25.00,/sd/job.gcode>".into(),
        "<Run|MPos:30,40,0|SD: job.gcode: Sent>".into(),
        "<Idle|MPos:0,0,0>".into(),
    ];
    let fake = FakeGrbl::new(responses);
    let mut device = DeviceConnection::new(fake.clone());
    device.state = DeviceState::Ready;
    let progress = Arc::new(JobProgress::default());
    progress.total_lines.store(200, Ordering::Relaxed);
    device
        .wait_until_sd_completed(Duration::from_secs(2), Some(&progress), None)
        .unwrap();
    assert_eq!(progress.lines_sent.load(Ordering::Relaxed), 200);
    assert!(!device.sd_job_active);

    // SD 作业进行中：顺序指令立即被拒绝，不等心跳超时
    let mut busy = DeviceConnection::new(FakeGrbl::new([]));
    busy.state = DeviceState::Ready;
    busy.sd_job_active = true;
    let started = Instant::now();
    let err = busy.send_line_wait_ack("M5").unwrap_err();
    assert!(err.contains("SD 脱机作业"), "{err}");
    assert!(started.elapsed() < Duration::from_millis(100));
    assert!(busy.unlock().unwrap_err().contains("SD 脱机作业"));
}

#[test]
fn firmware_explanation_lines_are_attached_to_following_alarm_or_error() {
    let fake = FakeGrbl::new(["[MSG:INFO: ALARM: Unhomed]", "ALARM:14"].map(str::to_owned));
    let mut device = DeviceConnection::new(fake);
    device.state = DeviceState::Ready;
    let err = device.send_line_wait_ack("G1 X1").unwrap_err();
    assert!(err.starts_with("ALARM:14"), "{err}");
    assert!(err.contains("Unhomed"), "{err}");
    assert!(diagnose_device_message(&err).unwrap().contains("未回零"));

    let fake = FakeGrbl::new(["[MSG:ERR: Read-only setting]", "error:162"].map(str::to_owned));
    let mut device = DeviceConnection::new(fake);
    device.state = DeviceState::Ready;
    let err = device.send_line_wait_ack("$30=1000").unwrap_err();
    assert_eq!(err, "error:162 (Read-only setting)");
    assert!(diagnose_device_message(&err).unwrap().contains("只读设置"));
}

#[test]
fn reset_detection_covers_restart_message_and_ver_banner() {
    let banners = [
        "Grbl 3.9 [FluidNC v3.9.1 (wifi) for help]",
        "[MSG:INFO: Restarting]",
        "[VER:3.9 FluidNC v3.9.1:]",
    ];
    for banner in banners {
        assert!(is_reset_banner(banner), "{banner}");
        let mut device = DeviceConnection::new(FakeGrbl::new([banner.to_string()]));
        device.state = DeviceState::Ready;
        let err = device.send_line_wait_ack("M5").unwrap_err();
        assert!(err.contains("复位"), "{banner}: {err}");
        assert_eq!(device.state(), DeviceState::Lost);
    }
    assert!(!is_reset_banner("[MSG:INFO: Caution: Unlocked]"));
}

#[test]
fn sd_hash_verification_reports_unverified_when_hashfs_missing() {
    let fake = FakeGrbl::new(["ok".to_string()]);
    let mut device = DeviceConnection::new(fake);
    let zeros = "0".repeat(64);
    assert!(
        !device
            .verify_sd_file_hash("/sd/x.nc", &zeros, Duration::from_secs(1))
            .unwrap()
    );
}

/// 2026-11-18：等待完成时控制器一直处于保持（用户暂停走边框去摆木板），时间超过无进展超时也要接着等，
/// 恢复后正常完成；暂停状态跟着控制器报告走（保持 → paused，恢复运行 → 不再 paused）。
#[test]
fn wait_until_idle_keeps_waiting_through_a_long_hold() {
    struct HoldThenIdle {
        started: Instant,
    }
    impl DeviceTransport for HoldThenIdle {
        fn write_line(&self, _line: &str) -> Result<(), String> {
            Ok(())
        }
        fn write_realtime(&self, _command: RealtimeCommand) -> Result<(), String> {
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            std::thread::sleep(Duration::from_millis(10));
            let elapsed = self.started.elapsed();
            Ok(Some(if elapsed < Duration::from_millis(900) {
                "<Hold:0|MPos:1,2,0>".into()
            } else {
                "<Idle|MPos:0,0,0>".into()
            }))
        }
    }
    let progress = Arc::new(crate::JobProgress::default());
    let mut device = DeviceConnection::new(HoldThenIdle {
        started: Instant::now(),
    });
    device.progress_sink = Some(progress.clone());
    device.state = DeviceState::Ready;
    let watcher = {
        let progress = progress.clone();
        std::thread::spawn(move || {
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(850) {
                if progress.paused.load(std::sync::atomic::Ordering::Acquire) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            false
        })
    };
    // 无进展超时 400 ms，保持持续 900 ms（超过无进展超时 2 倍以上，且留足 CI 并发调度余量）
    device
        .wait_until_idle(Duration::from_millis(400), None)
        .expect("保持期间不能判超时");
    assert_eq!(device.state(), DeviceState::Ready);
    assert!(watcher.join().unwrap(), "保持期间应显示已暂停");
    assert!(
        !progress.paused.load(std::sync::atomic::Ordering::Acquire),
        "恢复后不再显示暂停"
    );
}

#[test]
fn sd_monitor_distinguishes_normal_cancellation_from_firmware_failure() {
    let cancel = CancellationToken::default();
    cancel.cancel();
    let fake = FakeGrbl::new(["<Hold:0|MPos:0,0,0>".to_owned()]);
    let mut device = DeviceConnection::new(fake.clone());
    assert!(
        !device
            .wait_sd_job_or_cancel(Duration::from_secs(2), None, Some(&cancel), true)
            .unwrap()
    );
    assert_eq!(fake.realtime(), [b'?', b'!', b'?', 0x18]);

    for (reply, state) in [
        ("ALARM:1", DeviceState::Alarm),
        ("Grbl 1.1h ['$' for help]", DeviceState::Lost),
    ] {
        assert_sd_cancel_reports_firmware_error(reply, state);
    }
    let fake = FakeGrbl::new(Vec::<String>::new());
    let mut device = DeviceConnection::new(fake.clone());
    let error = device
        .wait_sd_job_or_cancel(Duration::from_secs(2), None, Some(&cancel), true)
        .unwrap_err();
    assert!(error.contains("连接断开"), "{error}");
    assert_eq!(fake.realtime(), [b'?', b'!', b'?', 0x18]);
}

fn assert_sd_cancel_reports_firmware_error(reply: &str, state: DeviceState) {
    let cancel = CancellationToken::default();
    cancel.cancel();
    let fake = FakeGrbl::new([reply, "<Hold:0|MPos:0,0,0>"].map(str::to_owned));
    let mut device = DeviceConnection::new(fake.clone());
    device.state = DeviceState::Ready;
    device.auto_report_ms = 100;
    let error = device
        .wait_sd_job_or_cancel(Duration::from_secs(2), None, Some(&cancel), true)
        .unwrap_err();
    assert!(error.contains(reply), "{error}");
    assert_eq!(device.state(), state);
    assert_eq!(device.auto_report_ms, 0);
    assert!(device.send_line("M5").is_err());
    assert!(fake.lines().is_empty());
    assert_eq!(fake.realtime(), [b'?', b'!', b'?', 0x18]);
}

#[test]
fn sd_cancel_reports_alarm_status_as_failure() {
    assert_sd_cancel_reports_firmware_error("<Alarm|MPos:0,0,0>", DeviceState::Alarm);
}

#[test]
fn sd_cancel_preserves_deferred_error() {
    assert_sd_cancel_reports_firmware_error("error:60", DeviceState::Lost);
}

#[test]
fn sd_cancel_reports_disconnect_after_status_loses_sd_field() {
    struct CancelOnStatus {
        fake: FakeGrbl,
        cancel: CancellationToken,
    }

    impl DeviceTransport for CancelOnStatus {
        fn write_line(&self, line: &str) -> Result<(), String> {
            self.fake.write_line(line)
        }

        fn write_realtime(&self, command: RealtimeCommand) -> Result<(), String> {
            self.fake.write_realtime(command)
        }

        fn read_line(&self) -> Result<Option<String>, String> {
            let line = self.fake.read_line()?;
            if line.as_deref() == Some("<Run|MPos:1,0,0>") {
                // 监控仍在等停稳，但最后一份运行报告已去掉 SD 字段。
                self.cancel.cancel();
            }
            Ok(line)
        }
    }

    let fake =
        FakeGrbl::new(["<Run|SD:10.00,/sd/job.gcode>", "<Run|MPos:1,0,0>"].map(str::to_owned));
    let cancel = CancellationToken::default();
    let mut device = DeviceConnection::new(CancelOnStatus {
        fake: fake.clone(),
        cancel: cancel.clone(),
    });
    device.state = DeviceState::Ready;

    let error = device
        .run_sd_file_or_cancel("/sd/job.gcode", Duration::from_secs(2), None, Some(&cancel))
        .unwrap_err();
    assert!(error.contains("连接断开"), "{error}");
    assert_eq!(device.state(), DeviceState::Disconnected);
    assert_eq!(fake.lines(), ["$SD/Run=/sd/job.gcode"]);
    assert_eq!(fake.realtime(), [b'?', b'!', b'?', 0x18]);
}

#[test]
fn verify_sd_file_hash_rejects_unterminated_reset_and_eof() {
    let sha = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    let hash_line = format!(
        "{{\"signature\":{{\"algorithm\":\"SHA2-256\",\"value\":\"{sha}\"}},\"path\":\"/sd/test.gcode\"}}"
    );
    // 1. 收到匹配哈希但紧接着连接断开（无终止 ok）→ 必须失败并标记 Disconnected
    let mut eof_dev = DeviceConnection::new(FakeGrbl::new([hash_line.clone()]));
    let eof_err = eof_dev
        .verify_sd_file_hash("/sd/test.gcode", sha, Duration::from_millis(80))
        .unwrap_err();
    assert!(eof_err.contains("断开"), "{eof_err}");
    assert_eq!(eof_dev.state(), DeviceState::Disconnected);

    // 2. 收到匹配哈希后遇复位横幅 → 必须失败并标记 Lost
    let mut reset_dev = DeviceConnection::new(FakeGrbl::new([
        hash_line.clone(),
        "Grbl 3.7 ['$' for help]".into(),
    ]));
    let reset_err = reset_dev
        .verify_sd_file_hash("/sd/test.gcode", sha, Duration::from_millis(80))
        .unwrap_err();
    assert!(reset_err.contains("复位"), "{reset_err}");
    assert_eq!(reset_dev.state(), DeviceState::Lost);

    // 3. 收到匹配哈希但尾随 ok 超时未到 → 必须失败并标记顺序信道脏
    struct HashWithoutOk {
        line: String,
        sent: std::sync::atomic::AtomicBool,
    }
    impl DeviceTransport for HashWithoutOk {
        fn write_line(&self, _line: &str) -> Result<(), String> {
            Ok(())
        }
        fn write_realtime(&self, _command: RealtimeCommand) -> Result<(), String> {
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            if !self.sent.swap(true, Ordering::SeqCst) {
                return Ok(Some(self.line.clone()));
            }
            std::thread::sleep(Duration::from_millis(15));
            Err("timed out".into())
        }
    }
    let mut stalled = DeviceConnection::new(HashWithoutOk {
        line: hash_line,
        sent: std::sync::atomic::AtomicBool::new(false),
    });
    let timeout_err = stalled
        .verify_sd_file_hash("/sd/test.gcode", sha, Duration::from_millis(50))
        .unwrap_err();
    assert!(timeout_err.contains("未收到终止 ok"), "{timeout_err}");
    assert_eq!(stalled.state(), DeviceState::Lost);
    let dirty_err = stalled.send_line("G1 X1").unwrap_err();
    assert!(dirty_err.contains("未排空"), "{dirty_err}");
}

#[test]
fn cd_reset_blocks_subsequent_idle_preflight() {
    let fake = FakeGrbl::new(
        [
            "$30=1000",
            "$32=1",
            "ok",
            "axes:",
            "[MSG:INFO: Restarting]",
            "<Idle|MPos:0,0,0>",
        ]
        .map(str::to_owned),
    );
    let mut device = DeviceConnection::new(fake);
    device.handshake().unwrap();
    let cd_err = device.load_features(Duration::from_secs(1)).unwrap_err();
    assert!(cd_err.contains("复位"), "{cd_err}");
    assert_eq!(device.state(), DeviceState::Lost);
    let err = device
        .verify_job_ready_adaptive(Duration::from_secs(1))
        .unwrap_err();
    assert!(err.contains("复位") && err.contains("连接断开"), "{err}");
}

#[test]
fn cd_alarm_and_error3_are_distinguished_in_load_features_and_probe() {
    // 1. 旧 GRBL 返回 error:3 视为不支持 $CD，静默返回 Ok(false)
    let grbl = FakeGrbl::new(["$30=1000", "$32=1", "ok", "error:3"].map(str::to_owned));
    let mut dev = DeviceConnection::new(grbl);
    dev.handshake().unwrap();
    assert_eq!(dev.load_features(Duration::from_secs(1)), Ok(false));
    assert_eq!(dev.state(), DeviceState::Ready);

    // 2. $CD 期间触发 ALARM 必须向上报错，且 probe_opened_device 不得伪报激光模式就绪
    let spec = crate::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: 23,
    };
    let alarming = FakeGrbl::new(["$30=1000", "$32=1", "ok", "ALARM:1"].map(str::to_owned));
    let report = crate::probe_opened_device(&spec, Box::new(alarming), Duration::from_secs(1));
    assert!(!report.laser_mode_ok, "{}", report.summary);
    assert!(report.summary.contains("报警"), "{}", report.summary);
}

/// 2026-12-11：`$$` 发出后最先到达的是 ALARM:，设置输出与终止 ok 还在后面——信道必须标脏并记下欠一个 ok，
/// 否则 laser_off / unlock 会把 `$$` 的 ok 当成自己的回执，句柄还会被放回长连接槽。
#[test]
fn handshake_marks_channel_dirty_when_alarm_arrives_before_settings() {
    let fake = FakeGrbl::new(["ALARM:1", "$30=1000", "$32=1", "ok"].map(str::to_owned));
    let mut device = DeviceConnection::new(fake);
    let error = device.handshake().unwrap_err();
    assert!(
        error.contains("ALARM:1") || error.contains("报警"),
        "{error}"
    );
    assert_eq!(device.state(), DeviceState::Alarm);
    assert!(!device.is_channel_clean_for_reuse());
    assert!(device.handshake_settings_ok_pending());

    // 对照：设置行之后插入 ALARM: 同样标脏并欠一个 ok；`$$` 直接回 error: 则是终止应答，不欠 ok
    let fake = FakeGrbl::new(["$32=1", "ALARM:1", "ok"].map(str::to_owned));
    let mut device = DeviceConnection::new(fake);
    assert!(device.handshake().is_err());
    assert!(!device.is_channel_clean_for_reuse());
    assert!(device.handshake_settings_ok_pending());

    let fake = FakeGrbl::new(["$32=1", "error:9"].map(str::to_owned));
    let mut device = DeviceConnection::new(fake);
    assert!(device.handshake().is_err());
    assert!(!device.is_channel_clean_for_reuse());
    assert!(!device.handshake_settings_ok_pending());
}

#[test]
fn stream_cancel_reports_eof_as_disconnect_while_sending_estop() {
    let fake = FakeGrbl::new(Vec::<String>::new());
    let mut device = DeviceConnection::new(fake.clone());
    device.state = DeviceState::Ready;
    let err = device.cancel().unwrap_err();
    assert!(err.contains("连接断开"), "{err}");
    assert_eq!(device.state(), DeviceState::Disconnected);
    assert_eq!(fake.realtime(), [b'!', b'?', 0x18]);
}

#[test]
fn connection_air_assist_capability_tracks_live_cd_and_resets_on_rehandshake() {
    use crate::{AirAssistCapability, AirAssistCommand};
    let fake = FakeGrbl::new(
        [
            "$30=1000",
            "$32=1",
            "ok",
            "coolant:",
            "  flood_pin: gpio.22",
            "ok",
            "$30=1000",
            "$32=1",
            "ok",
            "error:3",
        ]
        .map(str::to_owned),
    );
    let mut device = DeviceConnection::new(fake);
    assert_eq!(device.air_assist_capability(), AirAssistCapability::Unknown);
    device.handshake().unwrap();
    assert_eq!(device.load_features(Duration::from_secs(1)), Ok(true));
    assert_eq!(
        device.air_assist_capability(),
        AirAssistCapability::Present {
            command: AirAssistCommand::M8
        }
    );

    // 同一连接对象再次握手切到无 $CD 的 GRBL 时，绝不能残留上一轮 FluidNC 气泵能力
    device.handshake().unwrap();
    assert_eq!(device.air_assist_capability(), AirAssistCapability::Unknown);
    assert_eq!(device.load_features(Duration::from_secs(1)), Ok(false));
    assert_eq!(device.air_assist_capability(), AirAssistCapability::Unknown);
}

#[test]
fn validate_and_prepare_gcode_reject_unpaired_or_nested_parentheses() {
    for bad in [
        "G0 X10 (unclosed",
        "G0 X10 ) M8",
        "G0 X10 ((nested) M8)",
        "((nested) M8)",
    ] {
        let line_err = validate_gcode_line(bad).unwrap_err();
        assert!(line_err.contains("括号"), "{bad} -> {line_err}");
        let prep_err = prepare_gcode_lines(&format!("G21\n{bad}\n")).unwrap_err();
        assert!(
            prep_err.contains("第 2 行") && prep_err.contains("括号"),
            "{bad} -> {prep_err}"
        );
    }
    // 合法非嵌套括号及分号注释后的括号照常通过
    let ok = prepare_gcode_lines("G21 (mm ; ok) ; trailing ((ignored))\nG0 (a) X10 (b)\n").unwrap();
    assert_eq!(ok.lines, vec!["G21", "G0  X10"]);
}

#[test]
fn verify_sd_file_hash_without_hash_preserves_loaded_machine_features() {
    use crate::{AirAssistCapability, AirAssistCommand};
    let fake = FakeGrbl::new(
        [
            "$30=1000",
            "$32=1",
            "ok",
            "axes:",
            "  x:",
            "    homing:",
            "      cycle: 1",
            "laser:",
            "  speed_map: 0=0% 1000=100%",
            "control:",
            "  estop_pin: gpio.4",
            "coolant:",
            "  flood_pin: gpio.22",
            "ok",
            // $File/ShowHash 未开启 HashFS 时仅回 ok（无哈希行）
            "ok",
        ]
        .map(str::to_owned),
    );
    let mut device = DeviceConnection::new(fake);
    device.handshake().unwrap();
    assert_eq!(device.load_features(Duration::from_secs(1)), Ok(true));
    let expected_features = device.features.clone().expect("features loaded");
    assert!(expected_features.has_estop_or_fault_pin);
    assert_eq!(
        expected_features.speed_map.as_deref(),
        Some("0=0% 1000=100%")
    );
    assert!(expected_features.x_homing.is_some());
    assert_eq!(
        expected_features.air_assist,
        AirAssistCapability::Present {
            command: AirAssistCommand::M8
        }
    );

    let verified = device
        .verify_sd_file_hash(
            "/sd/job.gcode",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            Duration::from_secs(1),
        )
        .unwrap();
    assert!(!verified);
    assert_eq!(
        device.features.as_ref(),
        Some(&expected_features),
        "固件未回文件哈希时不得清空已读回的急停引脚、speed_map、回零与气泵能力"
    );
}

#[test]
fn cancel_waits_for_post_reset_banner_so_immediate_tcp_reconnect_handshake_succeeds() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local_addr");
    let reset_consumed = Arc::new(AtomicBool::new(false));
    let reset_flag = reset_consumed.clone();

    let server = std::thread::spawn(move || {
        // 连接 1：模拟 FluidNC 在 Hold:0 且 cmd_queue 满时 pollChannels(nullptr) 50ms 节流
        let (mut first, _) = listener.accept().expect("accept first");
        let mut saw_hold = false;
        let mut buf = [0u8; 64];
        loop {
            let n = match first.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            for &b in &buf[..n] {
                if b == b'!' {
                    saw_hold = true;
                } else if b == b'?' && saw_hold {
                    let _ = first
                        .write_all(b"<Hold:0|MPos:2.612,2.675,0.000|Bf:5,1194|FS:0,0|Ln:4>\r\n");
                    let _ = first.flush();
                    // 模拟 FluidNC Serial.cpp counter=50 节流窗口（60ms 后才轮询到 0x18）
                    std::thread::sleep(Duration::from_millis(60));
                } else if b == 0x18 {
                    reset_flag.store(true, Ordering::Release);
                    let _ =
                        first.write_all(b"\r\nGrbl 4.1 [FluidNC v4.1.1 (wifi) '$' for help]\r\n");
                    let _ = first.flush();
                    break;
                }
            }
            if reset_flag.load(Ordering::Acquire) {
                break;
            }
        }

        // 连接 2：调用方在 cancel() 返回后立即关闭旧连接并重连发 $$
        if let Ok((mut second, _)) = listener.accept() {
            let _ = second.set_read_timeout(Some(Duration::from_millis(500)));
            let mut req = [0u8; 64];
            if let Ok(n) = second.read(&mut req) {
                let text = String::from_utf8_lossy(&req[..n]);
                // 若上一连接过早断开导致 0x18 丢失，控制器仍卡在 Hold:0 满队列态，不响应 $$
                if reset_flag.load(Ordering::Acquire) && text.contains("$$") {
                    let _ = second.write_all(b"$10=3\r\n$30=1000\r\n$32=1\r\nok\r\n");
                    let _ = second.flush();
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });

    let tcp1 = TcpGrbl::connect(&addr.to_string()).expect("connect first");
    let mut dev1 = DeviceConnection::new(tcp1);
    dev1.state = DeviceState::Ready;
    dev1.cancel().expect("cancel succeeds after reset banner");
    // 复位前捕获的 Hold:0|Ln:4 报告不得被复位横幅清空或覆盖
    assert_eq!(
        dev1.last_cancel_report.as_ref().and_then(|r| r.line_number),
        Some(4)
    );
    // 模拟 release_uncertain_target_handle 立即释放旧连接并马上发起新连接握手
    drop(dev1);
    assert!(
        reset_consumed.load(Ordering::Acquire),
        "关闭旧连接前固件必须已收到并执行 0x18 软复位"
    );

    let tcp2 = TcpGrbl::connect(&addr.to_string()).expect("connect second");
    let mut dev2 = DeviceConnection::new(tcp2);
    let settings = dev2
        .handshake_with_deadline(Duration::from_millis(600))
        .expect("immediate reconnect handshake must succeed");
    assert!(settings.iter().any(|s| s == "$32=1"));
    server.join().expect("server thread");
}

#[test]
fn post_reset_banner_wait_enforces_silent_deadline_min_hold_and_eof_connection_lost() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicBool;

    // 1) 静默设备等待上限：按剩余截止时间收口，不得因默认 500ms 读超时放大到 0.5~1.25s（放宽抖动余量防 Windows CI 误报）
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind silent");
        let addr = listener.local_addr().expect("addr");
        let srv = std::thread::spawn(move || {
            let (_sock, _) = listener.accept().expect("accept");
            std::thread::sleep(Duration::from_millis(800));
        });
        let tcp = TcpGrbl::connect(&addr.to_string()).expect("connect silent");
        let started_120 = Instant::now();
        let outcome_120 = await_transport_post_reset_banner(&tcp, Duration::from_millis(120));
        let elapsed_120 = started_120.elapsed();
        assert_eq!(outcome_120, PostResetBannerOutcome::Timeout);
        assert!(
            elapsed_120 < Duration::from_millis(360),
            "静默设备 120ms 预算下不应阻塞到 500ms 默认读超时，实际耗时 {elapsed_120:?}"
        );

        let started = Instant::now();
        let outcome = await_transport_post_reset_banner(&tcp, POST_RESET_BANNER_WAIT_BUDGET);
        let elapsed = started.elapsed();
        assert_eq!(outcome, PostResetBannerOutcome::Timeout);
        assert!(
            elapsed < Duration::from_millis(400),
            "静默设备 250ms 预算下不应阻塞到 500ms+ 读超时，实际耗时 {elapsed:?}"
        );
        drop(tcp);
        srv.join().expect("join silent");
    }

    // 1b) 共享只写实时包装：is_shared_realtime_only() 返回 true 时立即返回 Shared，不读取也不标断开
    {
        struct DummyShared;
        impl DeviceTransport for DummyShared {
            fn write_line(&self, _line: &str) -> Result<(), String> {
                Ok(())
            }
            fn write_realtime(&self, _cmd: RealtimeCommand) -> Result<(), String> {
                Ok(())
            }
            fn read_line(&self) -> Result<Option<String>, String> {
                panic!("shared transport must never read_line during banner wait");
            }
            fn is_shared_realtime_only(&self) -> bool {
                true
            }
        }
        let progress = Arc::new(JobProgress::default());
        let mut dev = DeviceConnection::new(DummyShared);
        dev.state = DeviceState::Ready;
        dev.progress_sink = Some(progress.clone());
        let outcome = dev.await_post_reset_banner(POST_RESET_BANNER_WAIT_BUDGET);
        assert_eq!(outcome, PostResetBannerOutcome::Shared);
        assert_eq!(outcome.as_str(), "shared");
        assert_eq!(dev.state(), DeviceState::Ready);
        assert!(!progress.connection_lost.load(Ordering::Acquire));
    }

    // 2) 接收缓冲早先残留的旧复位横幅不得在 <100ms 提前结束等待，确保 60ms 节流轮询读到 0x18
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind stale");
        let addr = listener.local_addr().expect("addr");
        let saw_estop = Arc::new(AtomicBool::new(false));
        let saw_estop_bg = saw_estop.clone();
        let srv = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            // 连接刚建立就先吐出欢迎横幅（滞留在客户端接收缓冲中）
            sock.write_all(b"Grbl 4.1 [FluidNC v4.1.1 (wifi) '$' for help]\r\n")
                .expect("write stale banner");
            sock.flush().expect("flush");
            // 模拟 FluidNC 60ms 后才轮询读取 0x18
            std::thread::sleep(Duration::from_millis(65));
            let mut buf = [0u8; 16];
            let _ = sock.set_read_timeout(Some(Duration::from_millis(200)));
            if let Ok(n) = sock.read(&mut buf)
                && buf[..n].contains(&0x18)
            {
                saw_estop_bg.store(true, Ordering::Release);
            }
            std::thread::sleep(Duration::from_millis(120));
        });
        let tcp = TcpGrbl::connect(&addr.to_string()).expect("connect stale");
        // 给内核一点时间让早先的欢迎横幅进入客户端接收缓冲
        std::thread::sleep(Duration::from_millis(15));
        tcp.write_realtime(RealtimeCommand::EmergencyStop)
            .expect("write 0x18");
        let started = Instant::now();
        let outcome = await_transport_post_reset_banner(&tcp, POST_RESET_BANNER_WAIT_BUDGET);
        let elapsed = started.elapsed();
        drop(tcp);
        srv.join().expect("join stale");
        assert_eq!(outcome, PostResetBannerOutcome::Banner);
        assert!(
            elapsed >= POST_RESET_MIN_HOLD,
            "缓冲旧横幅不得早于 100ms 最短保持窗口结束，实际耗时 {elapsed:?}"
        );
        assert!(
            saw_estop.load(Ordering::Acquire),
            "最短保持 100ms 期间节流对端必须在关连接前读到 0x18"
        );
    }

    // 3) 等待横幅期间对端断开（EOF）：返回 PostResetBannerOutcome::Eof 并置位 JobProgress::connection_lost
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind eof");
        let addr = listener.local_addr().expect("addr");
        let srv = std::thread::spawn(move || {
            let (sock, _) = listener.accept().expect("accept");
            std::thread::sleep(Duration::from_millis(20));
            drop(sock);
        });
        let tcp = TcpGrbl::connect(&addr.to_string()).expect("connect eof");
        let progress = Arc::new(JobProgress::default());
        let mut dev = DeviceConnection::new(tcp);
        dev.progress_sink = Some(progress.clone());
        let outcome = dev.await_post_reset_banner(POST_RESET_BANNER_WAIT_BUDGET);
        assert_eq!(outcome, PostResetBannerOutcome::Eof);
        assert_eq!(
            dev.last_post_reset_banner,
            Some(PostResetBannerOutcome::Eof)
        );
        assert!(
            progress.connection_lost.load(Ordering::Acquire),
            "横幅等待期间遇到 EOF 必须标记 connection_lost"
        );
        srv.join().expect("join eof");
    }

    // 4) SD 脱机任务取消：run_sd_file_or_cancel（未手工预绑 progress_sink）在等待复位横幅遇到 EOF 时同样必须置位 progress.connection_lost
    {
        let cancel = CancellationToken::default();
        let progress = Arc::new(JobProgress::default());
        progress.job_has_air_commands.store(true, Ordering::Release);
        let fake = FakeGrbl::new(["ok", "<Hold:0|MPos:0,0,0>"].map(str::to_owned));
        let mut dev = DeviceConnection::new(fake);
        dev.state = DeviceState::Ready;
        // 预先置取消并非已发送 $SD/Run；我们在写出 $SD/Run 后（利用自定义包装在 StatusQuery 时置取消）触发 SD 取消
        struct CancelOnStatus {
            inner: FakeGrbl,
            cancel: CancellationToken,
            queries: std::sync::atomic::AtomicUsize,
        }
        impl DeviceTransport for CancelOnStatus {
            fn write_line(&self, line: &str) -> Result<(), String> {
                self.inner.write_line(line)
            }
            fn write_realtime(&self, command: RealtimeCommand) -> Result<(), String> {
                if command == RealtimeCommand::StatusQuery
                    && self.queries.fetch_add(1, Ordering::AcqRel) == 0
                {
                    self.cancel.cancel();
                }
                self.inner.write_realtime(command)
            }
            fn read_line(&self) -> Result<Option<String>, String> {
                self.inner.read_line()
            }
        }
        let mut sd_dev = DeviceConnection::new(CancelOnStatus {
            inner: FakeGrbl::new(["ok", "<Hold:0|MPos:0,0,0>"].map(str::to_owned)),
            cancel: cancel.clone(),
            queries: std::sync::atomic::AtomicUsize::new(0),
        });
        sd_dev.state = DeviceState::Ready;
        let completed = sd_dev
            .run_sd_file_or_cancel(
                "/sd/air_cut.gcode",
                Duration::from_secs(2),
                Some(&progress),
                Some(&cancel),
            )
            .expect("sd cancel returns Ok(false)");
        assert!(!completed);
        assert!(progress.uses_air_assist.load(Ordering::Acquire));
        assert_eq!(
            sd_dev.last_post_reset_banner,
            Some(PostResetBannerOutcome::Eof)
        );
        assert!(
            progress.connection_lost.load(Ordering::Acquire),
            "SD 脱机取消等待横幅读到 EOF 必须置位 progress.connection_lost"
        );
    }
}

#[test]
fn async_alarm_during_identity_cd_hash_and_auto_report_tracks_channel_cleanliness() {
    use std::time::Duration;

    // 1) $I 期间夹杂异步 ALARM:1 后仍收齐 [VER:...] 与 ok：不误截断身份读取，且顺序信道已收齐 ok
    let fake_id_ok = FakeGrbl::new(
        [
            "ALARM:1",
            "[VER:3.7 FluidNC v3.7.17:]",
            "[OPT:V,15,128]",
            "ok",
        ]
        .map(str::to_owned),
    );
    let mut dev_id_ok = DeviceConnection::new(fake_id_ok);
    let id = dev_id_ok
        .query_identity(Duration::from_millis(300))
        .expect("ALARM:1 不得提前终止 $I 导致漏读后续 [VER:...]");
    assert_eq!(dev_id_ok.state(), DeviceState::Alarm);
    assert!(id.version.as_deref().unwrap_or_default().contains("3.7"));
    assert!(dev_id_ok.is_channel_clean_for_reuse());

    // 2) $I 仅收到 ALARM:1 未收到终止 ok（控制器静默超时而非断连 EOF）：保持 Alarm 态且顺序信道必须标脏，禁止放入长连接复用
    struct TimeoutAfterQueue(FakeGrbl);
    impl DeviceTransport for TimeoutAfterQueue {
        fn write_line(&self, line: &str) -> Result<(), String> {
            self.0.write_line(line)
        }
        fn write_realtime(&self, cmd: RealtimeCommand) -> Result<(), String> {
            self.0.write_realtime(cmd)
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            match self.0.read_line()? {
                Some(line) => Ok(Some(line)),
                None => {
                    std::thread::sleep(Duration::from_millis(15));
                    Err("timeout".into())
                }
            }
        }
    }
    let fake_id_dirty = TimeoutAfterQueue(FakeGrbl::new(["ALARM:1"].map(str::to_owned)));
    let mut dev_id_dirty = DeviceConnection::new(fake_id_dirty);
    assert!(
        dev_id_dirty
            .query_identity(Duration::from_millis(60))
            .is_none()
    );
    assert_eq!(dev_id_dirty.state(), DeviceState::Alarm);
    assert!(
        !dev_id_dirty.is_channel_clean_for_reuse(),
        "$I 未收齐 ok 时必须标记顺序信道为脏"
    );

    // 2b) 可取消 $I 读身份：超时阻塞期间收到 cancel 应立刻退出并把信道标脏
    // 由首次读取触发取消：必定发生在读取途中，不依赖另一个线程何时醒来
    struct CancelOnFirstRead {
        inner: TimeoutAfterQueue,
        cancel: CancellationToken,
    }
    impl DeviceTransport for CancelOnFirstRead {
        fn write_line(&self, line: &str) -> Result<(), String> {
            self.inner.write_line(line)
        }
        fn write_realtime(&self, cmd: RealtimeCommand) -> Result<(), String> {
            self.inner.write_realtime(cmd)
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            self.cancel.cancel();
            self.inner.read_line()
        }
    }
    let cancel = CancellationToken::default();
    let fake_id_cancel = CancelOnFirstRead {
        inner: TimeoutAfterQueue(FakeGrbl::new(Vec::<String>::new())),
        cancel: cancel.clone(),
    };
    let mut dev_id_cancel = DeviceConnection::new(fake_id_cancel);
    let started = std::time::Instant::now();
    assert!(
        dev_id_cancel
            .query_identity_cancellable(Duration::from_millis(800), Some(&cancel))
            .is_none()
    );
    assert!(
        started.elapsed() < Duration::from_millis(350),
        "取消应迅速中止 $I 读取，实际耗时 {:?}",
        started.elapsed()
    );
    assert!(
        !dev_id_cancel.is_channel_clean_for_reuse(),
        "$I 被取消中止后必须标记顺序信道为脏"
    );

    // 3) $CD 读取期间触发 ALARM:2：必须标脏
    let fake_cd_alarm =
        FakeGrbl::new(["$30=1000", "$32=1", "ok", "axes:", "ALARM:2"].map(str::to_owned));
    let mut dev_cd = DeviceConnection::new(fake_cd_alarm);
    dev_cd.handshake().unwrap();
    assert!(dev_cd.load_features(Duration::from_millis(200)).is_err());
    assert_eq!(dev_cd.state(), DeviceState::Alarm);
    assert!(!dev_cd.is_channel_clean_for_reuse());

    // 4) $File/ShowHash 期间触发 ALARM:1：标脏且后续拒绝在脏信道上再次读取文件哈希
    let fake_hash_alarm = FakeGrbl::new(["$30=1000", "$32=1", "ok", "ALARM:1"].map(str::to_owned));
    let mut dev_hash = DeviceConnection::new(fake_hash_alarm.clone());
    dev_hash.handshake().unwrap();
    let err = dev_hash
        .verify_sd_file_hash(
            "/sd/a.nc",
            "0000000000000000000000000000000000000000000000000000000000000000",
            Duration::from_millis(200),
        )
        .unwrap_err();
    assert!(err.contains("报警"), "{err}");
    assert!(!dev_hash.is_channel_clean_for_reuse());
    let second_err = dev_hash
        .verify_sd_file_hash(
            "/sd/b.nc",
            "0000000000000000000000000000000000000000000000000000000000000000",
            Duration::from_millis(200),
        )
        .unwrap_err();
    assert!(second_err.contains("未排空"), "{second_err}");
    assert_eq!(
        fake_hash_alarm.lines(),
        vec!["$$", "$File/ShowHash=/sd/a.nc"]
    );

    // 5) FluidNC 设置自动上报（$RI=50）期间收到异步 ALARM:1：必须标脏
    let fake_ri = FakeGrbl::new(
        ["$30=1000", "$32=1", "ok", "axes:", "  x:", "ok", "ALARM:1"].map(str::to_owned),
    );
    let mut dev_ri = DeviceConnection::new(fake_ri);
    dev_ri.handshake().unwrap();
    assert_eq!(dev_ri.load_features(Duration::from_millis(200)), Ok(true));
    assert!(dev_ri.enable_auto_report(50).is_err());
    assert!(!dev_ri.is_channel_clean_for_reuse());

    // 6) disable_auto_report_cancellable 期间遇到 EOF 或 write_line("$RI=0") 失败：必须置 Disconnected 且禁归还长连接
    let fake_ri_eof =
        FakeGrbl::new(["$30=1000", "$32=1", "ok", "axes:", "  x:", "ok", "ok"].map(str::to_owned));
    let mut dev_ri_eof = DeviceConnection::new(fake_ri_eof);
    dev_ri_eof.handshake().unwrap();
    assert_eq!(
        dev_ri_eof.load_features(Duration::from_millis(200)),
        Ok(true)
    );
    assert_eq!(dev_ri_eof.enable_auto_report(50), Ok(true));
    assert!(dev_ri_eof.disable_auto_report_cancellable(None));
    assert_eq!(dev_ri_eof.state(), DeviceState::Disconnected);
    assert!(
        !dev_ri_eof.is_channel_clean_for_reuse(),
        "$RI=0 等待期间遇 EOF 必须标 Disconnected 并拒绝复用长连接"
    );

    struct FailWriteRi0(FakeGrbl);
    impl DeviceTransport for FailWriteRi0 {
        fn write_line(&self, line: &str) -> Result<(), String> {
            if line == "$RI=0" {
                return Err("broken pipe".into());
            }
            self.0.write_line(line)
        }
        fn write_realtime(&self, cmd: RealtimeCommand) -> Result<(), String> {
            self.0.write_realtime(cmd)
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            self.0.read_line()
        }
    }
    let fake_ri_werr = FailWriteRi0(FakeGrbl::new(
        ["$30=1000", "$32=1", "ok", "axes:", "  x:", "ok", "ok"].map(str::to_owned),
    ));
    let mut dev_ri_werr = DeviceConnection::new(fake_ri_werr);
    dev_ri_werr.handshake().unwrap();
    assert_eq!(
        dev_ri_werr.load_features(Duration::from_millis(200)),
        Ok(true)
    );
    assert_eq!(dev_ri_werr.enable_auto_report(50), Ok(true));
    assert!(dev_ri_werr.disable_auto_report_cancellable(None));
    assert_eq!(dev_ri_werr.state(), DeviceState::Disconnected);
    assert!(
        !dev_ri_werr.is_channel_clean_for_reuse(),
        "$RI=0 写出失败必须标 Disconnected 并拒绝复用长连接"
    );

    // 6b) disable_auto_report_checked 写出 $RI=0 失败（及 $CD / $RI 开启 / $File/ShowHash 写失败）：同样必须置 Disconnected 且禁归还长连接
    let fake_ri_checked_werr = FailWriteRi0(FakeGrbl::new(
        ["$30=1000", "$32=1", "ok", "axes:", "  x:", "ok", "ok"].map(str::to_owned),
    ));
    let mut dev_ri_checked_werr = DeviceConnection::new(fake_ri_checked_werr);
    dev_ri_checked_werr.handshake().unwrap();
    assert_eq!(
        dev_ri_checked_werr.load_features(Duration::from_millis(200)),
        Ok(true)
    );
    assert_eq!(dev_ri_checked_werr.enable_auto_report(50), Ok(true));
    assert!(
        dev_ri_checked_werr
            .disable_auto_report_checked(None)
            .is_err()
    );
    assert_eq!(dev_ri_checked_werr.state(), DeviceState::Disconnected);
    assert!(
        !dev_ri_checked_werr.is_channel_clean_for_reuse(),
        "disable_auto_report_checked 在清零 auto_report_ms 后若 write_line($RI=0) 失败，严禁把未关 $RI / 已断连句柄判为可复用"
    );

    struct FailWriteAfterHandshake(FakeGrbl);
    impl DeviceTransport for FailWriteAfterHandshake {
        fn write_line(&self, line: &str) -> Result<(), String> {
            if line != "$$" {
                return Err("broken pipe".into());
            }
            self.0.write_line(line)
        }
        fn write_realtime(&self, cmd: RealtimeCommand) -> Result<(), String> {
            self.0.write_realtime(cmd)
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            self.0.read_line()
        }
    }
    let mut dev_cd_werr = DeviceConnection::new(FailWriteAfterHandshake(FakeGrbl::new(
        ["$30=1000", "$32=1", "ok"].map(str::to_owned),
    )));
    dev_cd_werr.handshake().unwrap();
    assert!(
        dev_cd_werr
            .load_features(Duration::from_millis(200))
            .is_err()
    );
    assert_eq!(dev_cd_werr.state(), DeviceState::Disconnected);
    assert!(!dev_cd_werr.is_channel_clean_for_reuse());

    // 带前导空白/CR 的 `  error:20\r` 在 send_line_wait_ack / classify_line 中必须立即按固件报错返回而非静默吞掉超时
    let mut dev_ws_err = DeviceConnection::new(FakeGrbl::new(
        ["$30=1000", "$32=1", " ok\r", "  error:20\r"].map(str::to_owned),
    ));
    dev_ws_err.handshake().unwrap();
    let ws_err = dev_ws_err.send_line_wait_ack("G1 X10 F600").unwrap_err();
    assert!(ws_err.to_ascii_lowercase().contains("error:20"), "{ws_err}");

    // 7) 带前导空白/CR 的异步 `  ALARM:2\r` 在 $CD 与 $File/ShowHash 中同样识别为 Alarm 并标脏
    let fake_cd_ws_alarm =
        FakeGrbl::new(["$30=1000", "$32=1", "ok", "axes:", "  ALARM:2\r"].map(str::to_owned));
    let mut dev_cd_ws = DeviceConnection::new(fake_cd_ws_alarm);
    dev_cd_ws.handshake().unwrap();
    assert!(dev_cd_ws.load_features(Duration::from_millis(200)).is_err());
    assert_eq!(dev_cd_ws.state(), DeviceState::Alarm);
    assert!(!dev_cd_ws.is_channel_clean_for_reuse());

    let fake_hash_ws_alarm =
        FakeGrbl::new(["$30=1000", "$32=1", "ok", "  ALARM:1\r"].map(str::to_owned));
    let mut dev_hash_ws = DeviceConnection::new(fake_hash_ws_alarm);
    dev_hash_ws.handshake().unwrap();
    assert!(
        dev_hash_ws
            .verify_sd_file_hash(
                "/sd/a.nc",
                "0000000000000000000000000000000000000000000000000000000000000000",
                Duration::from_millis(200),
            )
            .is_err()
    );
    assert_eq!(dev_hash_ws.state(), DeviceState::Alarm);
    assert!(!dev_hash_ws.is_channel_clean_for_reuse());
}

#[test]
fn prepare_gcode_lines_rejects_embedded_system_execution_and_safety_overrides() {
    for forbidden in [
        "$SD/Run=/sd/evil.gcode",
        "$/SD/Run=/sd/evil.gcode",
        "$//SD/Run=/sd/evil.gcode",
        "$///LocalFS/Run=/littlefs/boot.gcode",
        "(header; bypass) $ S D / R u n = /sd/evil.gcode",
        "$LocalFS/Run=/littlefs/boot.gcode",
        "$LocalFS/Format",
        "$Macro0",
        "$RM=1",
        "$ RM 1",
        "$RM\t1",
        "$ R M 1",
        "$N0=G0 X500",
        "$N=G0 X500",
        "$J=G91 X10 F1000",
        "$/J=G20 G91 X10 F9000 S800",
        "$//J=G28 X0",
        "$H",
        "$//HX",
        "$X",
        "$/X",
        "$C",
        "$/C",
        "$SLP",
        "$/SLP",
        "$NVX",
        "$//NVX",
        "$MD",
        "$/MD",
        "$//Motor/Disable",
        "$ESP444RESTART",
        "$//ESP710FORMAT",
        "$20=0",
        "$020=0",
        "$+20=0",
        "$20.0=0",
        "$-236=0",
        "$032=0",
        "$030=1",
        "$100=1",
        "$101=1",
        "$102=1",
        "$110=99999",
        "$130=99999",
        "$30=1",
        "$32=0",
        "$axes/x/soft_limits=false",
        "$/axes/x/soft_limits=false",
        "$//axes/x/soft_limits=false",
        "$Control/SafetyDoorPin=NO_PIN",
        "$PWM/Hz=1000",
        "$Stepping/Engine=RMT",
        "$Limits/Soft=false",
        "$/Limits/Soft=false",
        "$Config/Filename=other.yaml",
        "$RST=*",
        "$Bye",
        "[ESP220]/sd/evil.gcode",
        "[ESP700]/sd/evil.gcode",
        "[ESP401]P=20 T=I V=0",
        "[ESP444]RESTART",
        "[ESP215]",
        "[ESP710]FORMAT",
        "(note; bypass) [ESP700]/sd/evil.gcode",
        // 默认拒绝（2026-12-12）：无 `=` 的 FluidNC 长命令、单轴脱机与刀路内嵌查询同样拒绝
        "$Settings/Erase",
        "$GCode/Check",
        "$WiFi/Disconnect",
        "$Alarm/Disable",
        "$Alarm/Send",
        "$ME",
        "$MD=X",
        "$I",
        "$$",
        "$ (c) Settings / Erase",
    ] {
        let err = prepare_gcode_lines(&format!("G21\n{forbidden}\nM2\n")).unwrap_err();
        assert!(
            err.contains("第 2 行") && err.contains("禁止在刀路文件中内嵌系统执行指令"),
            "{forbidden} -> {err}"
        );
    }
    assert_eq!(
        strip_gcode_comments("\x01(c) [ESP700]/sd/evil.gcode\x07"),
        "[ESP700]/sd/evil.gcode"
    );
    assert_eq!(strip_gcode_comments("\x0b$NVX"), "$NVX");
}

#[test]
fn prepare_and_validate_reject_control_bytes_even_inside_comments() {
    // SD 脱机原样上传文件字节：注释里的单独 `\r` 会被固件当换行，执行后半截
    for bad in [
        "G1 X10 ; c\rM3 S1000\n",
        "G1 X10 (c\rM3 S1000)\n",
        "M3 S500\u{7f}999\n",
        "G1 X10 ; \u{8}\n",
    ] {
        let err = prepare_gcode_lines(bad).unwrap_err();
        assert!(err.contains("控制字符"), "{bad:?} -> {err}");
    }
    // Windows 换行与行内 Tab 照常
    let ok = prepare_gcode_lines("G21\r\nG1\tX10 ; tab ok\r\nM5\r").unwrap();
    assert_eq!(ok.lines, vec!["G21", "G1\tX10", "M5"]);
    assert!(validate_gcode_line("M3 S500\u{7f}999").is_err());
    assert!(validate_gcode_line("M3 S500\u{7f}").is_err());
}

#[test]
fn prepare_rejects_block_delete_slash_and_inline_percent() {
    // GRBL 不支持块删除，组行时直接丢掉 `/`：`/$20=0` 会以 `$20=0` 执行（关软限位），`X5/00` 会按 X500 走
    for bad in [
        "/$20=0",
        "/ $H",
        "G1 X5/00 S800",
        "G1 X10 F9/000",
        "G1 X5%00",
    ] {
        let err = prepare_gcode_lines(&format!("G21\n{bad}\nM2\n")).unwrap_err();
        assert!(err.contains("第 2 行"), "{bad} -> {err}");
    }
    // 单独一行的程序起止符 `%`、注释里的 `/` 照常
    let ok = prepare_gcode_lines("%\nG1 X10 ; 1/2 power\n(a/b) G1 Y5\n%\n").unwrap();
    assert_eq!(ok.lines, vec!["%", "G1 X10", "G1 Y5", "%"]);
}
