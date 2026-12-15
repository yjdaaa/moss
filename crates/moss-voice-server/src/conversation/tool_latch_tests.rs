use super::ToolLatch;

/// “开始执行工具”与“作废重来”只能有一个成功，且不会回退。
#[test]
fn tool_start_and_abandon_are_mutually_exclusive() {
    let latch = ToolLatch::default();
    assert!(latch.enter_tools());
    assert!(latch.tools_started());
    assert!(!latch.try_abandon(), "已开始执行工具就不能再作废重来");
    assert!(latch.enter_tools(), "同一轮后续的工具轮次照常执行");

    let latch = ToolLatch::default();
    assert!(latch.try_abandon());
    assert!(!latch.enter_tools(), "作废之后一个工具都不能执行");
    assert!(!latch.tools_started());

    // 两边同时抢：恰好一方成功
    for _ in 0..200 {
        let latch = std::sync::Arc::new(ToolLatch::default());
        let other = latch.clone();
        let task = std::thread::spawn(move || other.enter_tools());
        let abandoned = latch.try_abandon();
        let entered = task.join().unwrap();
        assert!(
            abandoned != entered,
            "abandoned={abandoned} entered={entered}"
        );
    }
}

#[test]
fn kws_exit_trailing_clause_fast_path_and_false_positive_guards() {
    use super::{fuse_command_keyword_hint, is_default_exit_phrase};
    use moss_voice_providers::local::CommandKeyword;

    // 真实实机日志语料：命令词命中退出时，按标点取末分句“退一下吧”秒退
    assert_eq!(
        fuse_command_keyword_hint(CommandKeyword::Exit, "没有，没有，退一下吧。"),
        Some("退下")
    );
    assert_eq!(
        fuse_command_keyword_hint(CommandKeyword::Exit, "好的没事了，你先退下吧"),
        Some("退下")
    );
    // 无命令词命中时原整句判断保持不变（不扩大无 KWS 时的范围）
    assert!(!is_default_exit_phrase("没有，没有，退一下吧。"));
    // 否定、反问、疑问句与无标点长句绝不误退
    assert_eq!(
        fuse_command_keyword_hint(CommandKeyword::Exit, "不要，不要退下"),
        None
    );
    assert_eq!(
        fuse_command_keyword_hint(CommandKeyword::Exit, "你说退下，我就退下吗"),
        None
    );
    assert_eq!(
        fuse_command_keyword_hint(CommandKeyword::Exit, "不要，退下"),
        None
    );
    // 单字/叠词/强化否定前分句也不得落回短句融合误退
    for neg in [
        "不，退下",
        "不不，退下",
        "不要不要，退下",
        "别别，退下",
        "千万不要，退下",
        "不用不用，退下",
    ] {
        assert_eq!(
            fuse_command_keyword_hint(CommandKeyword::Exit, neg),
            None,
            "否定前分句不得误退：{neg}"
        );
    }
    assert_eq!(
        fuse_command_keyword_hint(CommandKeyword::Exit, "算了，退下？"),
        None
    );
    // n101/n115 单句短错听带问号照常改判为退下
    assert_eq!(
        fuse_command_keyword_hint(CommandKeyword::Exit, "看一下？"),
        Some("退下")
    );
    assert_eq!(
        fuse_command_keyword_hint(CommandKeyword::Exit, "问一下？"),
        Some("退下")
    );
    assert_eq!(
        fuse_command_keyword_hint(CommandKeyword::Exit, "没有退一下吧"),
        None,
        "无标点分句的长句不触发末分句快路径"
    );
    // 停止命令词绝不走退出末分句规则
    assert_eq!(
        fuse_command_keyword_hint(CommandKeyword::Stop, "没有，没有，退一下吧。"),
        None
    );
}

#[test]
fn r115_llm_request_trace_deduplicates_unchanged_system_and_tools() {
    use super::{
        ChatMessage, LlmRequestDedupCache, ToolSpec, build_llm_request_trace_payload_with,
    };
    let cache = LlmRequestDedupCache::default();
    let day1 = chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
    let day2 = chrono::NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
    let dir_a = Some(std::path::PathBuf::from("logs/process-trace"));
    let dir_b = Some(std::path::PathBuf::from("custom/trace"));
    let turn1_msgs = vec![
        ChatMessage::system("你是 MOSS 语音助手。"),
        ChatMessage::system("当前时间：2026-12-14 10:00"),
        ChatMessage::user("现在几点了？"),
    ];
    let tools = vec![ToolSpec {
        name: "laser_status".into(),
        description: "查询状态".into(),
        parameters: serde_json::json!({"type": "object"}),
    }];

    // 1) 同会话首次：写全量 messages 与 tools 及双哈希
    let first = build_llm_request_trace_payload_with(
        1,
        false,
        &turn1_msgs,
        &tools,
        day1,
        dir_a.clone(),
        Some(0),
        Some(&cache),
    );
    assert_eq!(first["message_count"], 3);
    assert_eq!(first["tool_count"], 1);
    assert_eq!(first["messages"].as_array().unwrap().len(), 3);
    assert_eq!(first["tools"].as_array().unwrap().len(), 1);
    assert!(first.get("system_same").is_none());
    assert!(first.get("tools_same").is_none());
    let sys_hash = first["system_sha256"].as_str().unwrap().to_owned();
    let tools_hash = first["tools_sha256"].as_str().unwrap().to_owned();
    assert_eq!(sys_hash.len(), 64);
    assert_eq!(tools_hash.len(), 64);

    // 2) 下一轮只有动态时钟行（messages[1]）变了、messages[0] 与 tools 未变：
    // 必须命中 system_same=true 且原位保留动态 system 与用户消息
    let turn2_msgs = vec![
        ChatMessage::system("你是 MOSS 语音助手。"),
        ChatMessage::system("当前时间：2026-12-14 10:01"),
        ChatMessage::user("过了一分钟吗？"),
    ];
    let second = build_llm_request_trace_payload_with(
        2,
        false,
        &turn2_msgs,
        &tools,
        day1,
        dir_a.clone(),
        Some(0),
        Some(&cache),
    );
    assert_eq!(second["message_count"], 3);
    assert_eq!(second["tool_count"], 1);
    assert_eq!(second["system_same"], true);
    assert_eq!(second["tools_same"], true);
    assert_eq!(second["system_sha256"], sys_hash);
    assert_eq!(second["tools_sha256"], tools_hash);
    assert!(second.get("tools").is_none());
    let second_msgs = second["messages"].as_array().unwrap();
    assert_eq!(second_msgs.len(), 2);
    assert_eq!(second_msgs[0]["role"], "system");
    assert!(
        second_msgs[0]["content"]
            .as_str()
            .unwrap()
            .contains("10:01"),
        "动态时钟 system 消息必须原位保留"
    );
    assert_eq!(second_msgs[1]["role"], "user");

    // 3) 首条静态系统提示词变化：重写全量 messages，工具未变继续省略
    let changed_sys_msgs = vec![
        ChatMessage::system("你是 MOSS 新人设。"),
        ChatMessage::user("继续聊"),
    ];
    let third = build_llm_request_trace_payload_with(
        3,
        false,
        &changed_sys_msgs,
        &tools,
        day1,
        dir_a.clone(),
        Some(0),
        Some(&cache),
    );
    assert!(third.get("system_same").is_none());
    assert_eq!(third["tools_same"], true);
    assert_eq!(third["messages"].as_array().unwrap().len(), 2);
    assert!(third.get("tools").is_none());

    // 4) 用户清空过程记录（clear_epoch 递增）：强制重写全量 system 与 tools
    let after_clear = build_llm_request_trace_payload_with(
        4,
        false,
        &changed_sys_msgs,
        &tools,
        day1,
        dir_a.clone(),
        Some(2),
        Some(&cache),
    );
    assert!(after_clear.get("system_same").is_none());
    assert!(after_clear.get("tools_same").is_none());
    assert_eq!(after_clear["messages"].as_array().unwrap().len(), 2);
    assert_eq!(after_clear["tools"].as_array().unwrap().len(), 1);

    // 5) 跨零点：重写全量
    let next_day = build_llm_request_trace_payload_with(
        5,
        false,
        &changed_sys_msgs,
        &tools,
        day2,
        dir_a,
        Some(2),
        Some(&cache),
    );
    assert!(next_day.get("system_same").is_none());
    assert!(next_day.get("tools_same").is_none());
    assert_eq!(next_day["messages"].as_array().unwrap().len(), 2);
    assert_eq!(next_day["tools"].as_array().unwrap().len(), 1);

    // 6) 切换过程记录目录：重写全量
    let switched_dir = build_llm_request_trace_payload_with(
        6,
        false,
        &changed_sys_msgs,
        &tools,
        day2,
        dir_b,
        Some(2),
        Some(&cache),
    );
    assert!(switched_dir.get("system_same").is_none());
    assert!(switched_dir.get("tools_same").is_none());
    assert_eq!(switched_dir["messages"].as_array().unwrap().len(), 2);
    assert_eq!(switched_dir["tools"].as_array().unwrap().len(), 1);
}
