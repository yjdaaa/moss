use super::*;

/// 抢跑：静音 250 ms 就开始识别与请求大模型，但这句话明显没说完时先扣住——不开口、不执行工具；
/// 用户接着说完，合并重来，被放弃的那一轮里大模型发起的工具调用一次都没执行。
#[test]
fn unfinished_sentence_is_held_and_its_tool_call_never_runs_when_the_user_continues() {
    verify_abandoned_tool("get_time");
}

#[test]
fn abandoned_agent_turn_never_reaches_the_host() {
    verify_abandoned_tool("agent_codex");
    verify_abandoned_tool("agent_claude_code");
}

fn verify_abandoned_tool(tool: &str) {
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([call(tool), say(&["调好了。"])])),
        ..FakeLlm::default()
    };
    let (server, registry, fakes) = start_chat(
        llm,
        &["帮我把功率调到", "帮我把功率调到八十"],
        Duration::from_secs(120),
    );
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    let mut half = tone(UP, 300.0, 600, 8000.0);
    half.extend(silence(UP, 600));
    send_audio(&mut device, 1, &uplink(&half));
    assert_eq!(read_json(&mut device)["text"], "帮我把功率调到");
    // 大模型瞬间就要调工具，但这句话停在“调到”上：闸门没放行
    std::thread::sleep(Duration::from_millis(300));
    assert!(fakes.tools.calls.lock().unwrap().is_empty());
    send_audio(&mut device, 1, &uplink(&half));
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "听:帮我把功率调到八十",
            "tts:start",
            "句:调好了。",
            "tts:stop"
        ]
    );
    assert!(
        fakes.tools.calls.lock().unwrap().is_empty(),
        "被放弃那一轮的工具调用没有执行"
    );
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|event| event.text.contains("像是还没说完"))
    );
}
