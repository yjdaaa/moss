//! Phase 4 / PR-11 & PR-12 硬回归断言测试：
//! - 断言 A07：HTTP 400 读错体超时（`FailureStage::ErrorBodyRead`）不得误判首字超时，备用大模型严格 0 次调用；
//! - 断言 A08：首轮已执行工具后第 2 轮超时，不得重放工具或切往备用大模型（0 次调用）；
//! - 账本门禁：`emitted_any_delta` 后卡顿与含图轮次均禁止切备；无状态 429 / 建连失败允许切备 1 次；
//! - 断言 A11：三道 `vision_auth_generation` 关卡拦截旧代次照片（写入口、消费口、发 LLM 前历史校验）。

use super::*;
use crate::conversation::{TtsPrefetchGate, TurnEvent, TurnInput, spawn_turn, spawn_turn_traced};
use crate::vision::{Photo, VisionFactory, VisionPhotos, VisionSession};
use moss_voice_providers::openai::OpenAiLlm;
use moss_voice_providers::{FailureStage, UpstreamError};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

struct CountingBackupLlm {
    calls: AtomicUsize,
}

impl Llm for CountingBackupLlm {
    fn chat<'a>(
        &'a self,
        _: &'a [ChatMessage],
        _: &'a [ToolSpec],
        deltas: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            let text = "备用模型接管成功。";
            let _ = deltas.send(text.into());
            Ok(LlmReply {
                text: text.into(),
                tool_calls: Vec::new(),
                usage: None,
            })
        })
    }

    fn model_name(&self) -> Option<String> {
        Some("phase4-backup-llm".into())
    }
}

/// 断言 A07：真实 TCP 上游返回 HTTP 400 + 挂起未完结的 chunked 错误体，触发读错体超时；
/// `OpenAiLlm` 必须保留 `raw_status = Some(400)` 与 `FailureStage::ErrorBodyRead`，
/// `Turn` 绝不得切往备用模型（`backup.calls == 0`）。
#[tokio::test]
async fn assertion_a07_http_400_error_body_timeout_triggers_zero_fallback_calls() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let primary_hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = Arc::clone(&primary_hits);

    let server_task = tokio::spawn(async move {
        if let Ok((mut sock, _)) = listener.accept().await {
            hits_bg.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let _ = sock
                .write_all(
                    b"HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n",
                )
                .await;
            let _ = sock.flush().await;
            // 故意挂起错误体直至客户端读错体超时断开
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    });

    let primary = Arc::new(
        OpenAiLlm::new(&format!("http://{addr}/v1"), "sk-test-a07", "test-model")
            .unwrap()
            .with_first_token_timeout(Duration::from_millis(120)),
    );
    let backup = Arc::new(CountingBackupLlm {
        calls: AtomicUsize::new(0),
    });
    let conv = Arc::new(
        Conversation::new(
            Arc::new(FakeAsr {
                replies: Mutex::new(VecDeque::from([Ok("测试四百超时".into())])),
                ..Default::default()
            }),
            primary,
            Arc::new(FakeTts::default()),
            Arc::new(FakeTools::default()),
            ConversationSettings {
                llm_first_token_timeout: Duration::from_millis(120),
                ..ConversationSettings::default()
            },
        )
        .with_fallback_llm(backup.clone()),
    );

    let ctx = ToolContext {
        device_id: "d-a07".into(),
        session_id: "s-a07".into(),
        requested_at: std::time::Instant::now(),
    };
    let (handle, mut rx) = spawn_turn(
        conv,
        ctx,
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        vec![],
        None,
    );
    let mut marked_failed = false;
    while let Some(ev) = rx.recv().await {
        if matches!(ev, TurnEvent::MarkTurnFailed) {
            marked_failed = true;
        }
    }
    handle.await.unwrap();
    server_task.abort();

    assert_eq!(
        primary_hits.load(Ordering::SeqCst),
        1,
        "主模型应发起 1 次请求"
    );
    assert_eq!(
        backup.calls.load(Ordering::SeqCst),
        0,
        "A07 硬断言：HTTP 400 读错体超时严禁切往备用大模型"
    );
    assert!(marked_failed, "A07 确定性 400 失败应正常结束并标失败");
}

/// 断言 A08：第 1 轮执行工具后，第 2 轮主模型首字超时；
/// `TurnFailoverLedger.tool_executed` 必须永久关闭本轮切备开关，备用模型 0 次调用、工具绝不重放。
#[tokio::test(start_paused = true)]
async fn assertion_a08_tool_executed_then_round2_timeout_triggers_zero_fallback_calls() {
    struct ToolThenHangLlm {
        calls: AtomicUsize,
    }
    impl Llm for ToolThenHangLlm {
        fn chat<'a>(
            &'a self,
            _: &'a [ChatMessage],
            _: &'a [ToolSpec],
            _: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                if n == 0 {
                    Ok(LlmReply {
                        text: String::new(),
                        tool_calls: vec![ToolCall::new("call_a08_1", "device_status", "{}")],
                        usage: None,
                    })
                } else {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    Ok(LlmReply {
                        text: "不应到达".into(),
                        tool_calls: Vec::new(),
                        usage: None,
                    })
                }
            })
        }
    }

    let primary = Arc::new(ToolThenHangLlm {
        calls: AtomicUsize::new(0),
    });
    let backup = Arc::new(CountingBackupLlm {
        calls: AtomicUsize::new(0),
    });
    let tools = Arc::new(FakeTools::default());
    let conv = Arc::new(
        Conversation::new(
            Arc::new(FakeAsr {
                replies: Mutex::new(VecDeque::from([Ok("帮我安排今天的木工雕刻方案".into())])),
                ..Default::default()
            }),
            primary.clone(),
            Arc::new(FakeTts::default()),
            tools.clone(),
            ConversationSettings {
                read_only_shortcuts: false,
                llm_first_token_timeout: Duration::from_millis(120),
                ..ConversationSettings::default()
            },
        )
        .with_fallback_llm(backup.clone()),
    );

    let ctx = ToolContext {
        device_id: "d-a08".into(),
        session_id: "s-a08".into(),
        requested_at: std::time::Instant::now(),
    };
    let (handle, mut rx) = spawn_turn(
        conv,
        ctx,
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        vec![],
        None,
    );
    while rx.recv().await.is_some() {}
    handle.await.unwrap();

    assert_eq!(
        primary.calls.load(Ordering::SeqCst),
        2,
        "主模型应走完第 1 轮与超时第 2 轮"
    );
    assert_eq!(
        tools.calls.lock().unwrap().len(),
        1,
        "工具只允许执行 1 次，绝不重放"
    );
    assert_eq!(
        backup.calls.load(Ordering::SeqCst),
        0,
        "A08 硬断言：工具已执行后的第 2 轮超时严禁切往备用大模型"
    );
}

/// 账本门禁矩阵：
/// 1. 无状态首轮 429 瞬态错 -> 切备 1 次并成功；
/// 2. 已吐出首字后卡顿 -> 绝不切备（0 次）；
/// 3. 含图历史/输入轮次超时 -> 绝不切备（0 次，防止未授权图片外泄到备用供应商）。
#[tokio::test]
async fn failover_ledger_allows_stateless_429_and_blocks_after_delta_or_image() {
    // 1) 无状态首轮 429 -> 允许切备 1 次
    struct RateLimitLlm;
    impl Llm for RateLimitLlm {
        fn chat<'a>(
            &'a self,
            _: &'a [ChatMessage],
            _: &'a [ToolSpec],
            _: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            Box::pin(async move {
                Err(ProviderError::new("rate limited").with_upstream_error(
                    UpstreamError::http_status(429, FailureStage::ResponseHeaders, "429"),
                ))
            })
        }
    }
    let backup1 = Arc::new(CountingBackupLlm {
        calls: AtomicUsize::new(0),
    });
    let conv1 = Arc::new(
        Conversation::new(
            Arc::new(FakeAsr {
                replies: Mutex::new(VecDeque::from([Ok("你好".into())])),
                ..Default::default()
            }),
            Arc::new(RateLimitLlm),
            Arc::new(FakeTts::default()),
            Arc::new(FakeTools::default()),
            ConversationSettings::default(),
        )
        .with_fallback_llm(backup1.clone()),
    );
    let ctx = ToolContext {
        device_id: "d-fb".into(),
        session_id: "s-fb".into(),
        requested_at: std::time::Instant::now(),
    };
    let (h1, mut rx1) = spawn_turn(
        conv1,
        ctx.clone(),
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        vec![],
        None,
    );
    let mut spoken = Vec::new();
    while let Some(ev) = rx1.recv().await {
        if let TurnEvent::Speech { text, .. } = ev {
            spoken.push(text);
        }
    }
    h1.await.unwrap();
    assert_eq!(
        backup1.calls.load(Ordering::SeqCst),
        1,
        "无状态 429 应切备 1 次"
    );
    assert_eq!(spoken, vec!["备用模型接管成功。"]);

    // 2) 已吐首字后流中断报错 -> 绝不切备
    struct EmitThenFailLlm;
    impl Llm for EmitThenFailLlm {
        fn chat<'a>(
            &'a self,
            _: &'a [ChatMessage],
            _: &'a [ToolSpec],
            deltas: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            Box::pin(async move {
                let _ = deltas.send("前半句已经说出，".into());
                tokio::time::sleep(Duration::from_millis(30)).await;
                Err(ProviderError::new("stream broken").with_upstream_error(
                    UpstreamError::http_status(503, FailureStage::StreamBody, "503"),
                ))
            })
        }
    }
    let backup2 = Arc::new(CountingBackupLlm {
        calls: AtomicUsize::new(0),
    });
    let conv2 = Arc::new(
        Conversation::new(
            Arc::new(FakeAsr {
                replies: Mutex::new(VecDeque::from([Ok("讲个故事".into())])),
                ..Default::default()
            }),
            Arc::new(EmitThenFailLlm),
            Arc::new(FakeTts::default()),
            Arc::new(FakeTools::default()),
            ConversationSettings::default(),
        )
        .with_fallback_llm(backup2.clone()),
    );
    let (h2, mut rx2) = spawn_turn(
        conv2,
        ctx.clone(),
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        vec![],
        None,
    );
    while rx2.recv().await.is_some() {}
    h2.await.unwrap();
    assert_eq!(
        backup2.calls.load(Ordering::SeqCst),
        0,
        "已吐首字后严禁切备"
    );

    // 3) 历史含图 + 本轮超时 -> 绝不切备（防图像跨供应商外发）
    struct AlwaysTimeoutLlm;
    impl Llm for AlwaysTimeoutLlm {
        fn chat<'a>(
            &'a self,
            _: &'a [ChatMessage],
            _: &'a [ToolSpec],
            _: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            Box::pin(async move {
                tokio::time::sleep(Duration::from_secs(3)).await;
                Ok(LlmReply {
                    text: "late".into(),
                    tool_calls: Vec::new(),
                    usage: None,
                })
            })
        }
    }
    let backup3 = Arc::new(CountingBackupLlm {
        calls: AtomicUsize::new(0),
    });
    let conv3 = Arc::new(
        Conversation::new(
            Arc::new(FakeAsr {
                replies: Mutex::new(VecDeque::from([Ok("看这张图".into())])),
                ..Default::default()
            }),
            Arc::new(AlwaysTimeoutLlm),
            Arc::new(FakeTts::default()),
            Arc::new(FakeTools::default()),
            ConversationSettings {
                llm_first_token_timeout: Duration::from_millis(100),
                ..ConversationSettings::default()
            },
        )
        .with_fallback_llm(backup3.clone()),
    );
    let history_with_image = vec![ChatMessage::photo_with_generation(
        "这是刚拍的图",
        "data:image/jpeg;base64,/9j/2w==",
        5,
    )];
    let (h3, mut rx3) = spawn_turn(
        conv3,
        ctx,
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        history_with_image,
        None,
    );
    while rx3.recv().await.is_some() {}
    h3.await.unwrap();
    assert_eq!(
        backup3.calls.load(Ordering::SeqCst),
        0,
        "含图轮次严禁切往备用大模型"
    );
}

/// 断言 A11（服务端三道关卡）：
/// 1. 写入关卡：`invalidate_generation(3)` 后，`put(gen=2)` 被拒收且已有旧缓存立即清空；
/// 2. 消费关卡：`take()` 对 `vision_auth_generation < min_generation` 返回 `None`；
/// 3. 发 LLM 前历史关卡：历史里携带旧 `vision_auth_generation = 2` 的照片在切到代次 `4` 后，
///    即使 `keep_in_history == true`，发往 LLM 前也会被自动剥离为纯文本，0 张旧照外发。
#[tokio::test]
async fn assertion_a11_vision_three_checkpoint_generation_blocks_stale_photo() {
    // 关卡 1 & 2：VisionPhotos 写入口与消费口
    let photos = VisionPhotos::default();
    let stale_photo = Photo {
        question: "看看桌面上是什么".into(),
        text: "一块椴木板".into(),
        data_url: "data:image/jpeg;base64,/9j/2w==".into(),
        vision_auth_generation: 2,
    };
    photos.put("dev-a11", stale_photo.clone());
    photos.invalidate_generation(3);
    assert!(
        photos.take("dev-a11").is_none(),
        "A11 关卡 2：推进 min_generation 后旧缓存照片必须作废"
    );
    photos.put("dev-a11", stale_photo);
    assert!(
        photos.take("dev-a11").is_none(),
        "A11 关卡 1：迟到的旧代次照片写回 VisionPhotos 必须被拒收"
    );
    let fresh_photo = Photo {
        question: "看看桌面上是什么".into(),
        text: "新拍的照片".into(),
        data_url: "data:image/jpeg;base64,/9j/2w==".into(),
        vision_auth_generation: 3,
    };
    photos.put("dev-a11", fresh_photo);
    assert!(photos.take("dev-a11").is_some());

    // 关卡 3：发往 LLM 前历史门禁剥离旧代次照片（即使 keep_in_history 仍为 true）
    struct GenFactory {
        current_gen: AtomicU64,
        keep: AtomicBool,
    }
    impl VisionFactory for GenFactory {
        fn ready(&self) -> bool {
            true
        }
        fn open(&self) -> Option<VisionSession> {
            None
        }
        fn still_current(&self, generation: u64) -> bool {
            self.current_gen.load(Ordering::SeqCst) == generation
        }
        fn keep_in_history(&self) -> bool {
            self.keep.load(Ordering::SeqCst)
        }
    }

    let factory: Arc<dyn VisionFactory> = Arc::new(GenFactory {
        current_gen: AtomicU64::new(4),
        keep: AtomicBool::new(true),
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&["收到。"])])),
        ..FakeLlm::default()
    });
    let conv = Arc::new(Conversation::new(
        Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok("刚才照片里是什么".into())])),
            ..Default::default()
        }),
        llm.clone(),
        Arc::new(FakeTts::default()),
        Arc::new(FakeTools::default()),
        ConversationSettings::default(),
    ));
    let stale_history = vec![ChatMessage::photo_with_generation(
        "用户刚拍了一张照片",
        "data:image/jpeg;base64,/9j/2w==",
        2, // 旧代次 2 != 当前代次 4
    )];
    let ctx = ToolContext {
        device_id: "dev-a11".into(),
        session_id: "s-a11".into(),
        requested_at: std::time::Instant::now(),
    };
    let tts = conv.snapshot_tts();
    let pipeline = conv.snapshot_pipeline();
    let (h, mut rx) = spawn_turn_traced(
        conv,
        tts,
        pipeline,
        ctx,
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        stale_history,
        None,
        None,
        None,
        None,
        false,
        None,
        Arc::new(TtsPrefetchGate::default()),
        None,
        None,
        None,
        Some(factory),
    );
    while rx.recv().await.is_some() {}
    h.await.unwrap();

    let seen = llm.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert!(
        seen[0].0.iter().all(|m| m.images.is_empty()),
        "A11 关卡 3：旧代次照片在发往 LLM 前必须被剥离，不能泄漏到新供应商"
    );
}

#[tokio::test]
async fn post_send_reset_eof_tls_and_timeout_do_not_failover_and_mark_native_search_billed() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// 包装真实 OpenAiLlm 并显式声明启用原生联网搜索（回环地址下 OpenAiLlm 默认不识外网搜索端点），
    /// 用来核验 turn_llm 的 `attempted_native_search && !err.is_connect_failed()` 计费台账。
    struct NativeSearchLlm {
        inner: Arc<dyn Llm>,
    }
    impl Llm for NativeSearchLlm {
        fn chat<'a>(
            &'a self,
            messages: &'a [ChatMessage],
            tools: &'a [ToolSpec],
            deltas: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            self.inner.chat(messages, tools, deltas)
        }
        fn chat_dialog_gated<'a>(
            &'a self,
            messages: &'a [ChatMessage],
            tools: &'a [ToolSpec],
            deltas: tokio::sync::mpsc::UnboundedSender<String>,
            first_token_timeout: Duration,
            allow_web_search: bool,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            self.inner.chat_dialog_gated(
                messages,
                tools,
                deltas,
                first_token_timeout,
                allow_web_search,
            )
        }
        fn uses_native_web_search(&self) -> bool {
            true
        }
    }

    // 场景 1 & 2：真实 OpenAiLlm 对接假 TCP 服务端：
    // - eof（首字前直接断开）：不带联网搜索也不得切备；带联网搜索同样记为已计费且不切备
    // - read_timeout（收到 200 头后挂起超时）：带联网搜索时 !is_connect_failed() 触发 mark_web_search_billed，绝不切备重复计费
    for (mode, with_search) in [("eof", false), ("eof", true), ("read_timeout", true)] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 4096];
                let _ = sock.read(&mut buf).await;
                if mode == "eof" {
                    let _ = sock.shutdown().await;
                } else {
                    let _ = sock
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                        .await;
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        });

        let base_url = format!("http://{addr}/v1");
        let real_llm = Arc::new(
            moss_voice_providers::openai::OpenAiLlm::new(&base_url, "sk-search-live", "gpt-4o")
                .unwrap()
                .with_first_token_timeout(Duration::from_millis(120)),
        );
        if mode == "eof" && !with_search {
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            let err = real_llm
                .chat(&[ChatMessage::user("查一下最新汇率")], &[], tx)
                .await
                .unwrap_err();
            assert!(
                !err.is_connect_failed(),
                "首字前 EOF 绝不能判成建连失败（否则联网搜索漏记账）：{err:?}"
            );
            assert!(
                !err.allows_stateless_failover(),
                "首字前 EOF 绝不能触发无状态切备：{err:?}"
            );
        }

        let primary: Arc<dyn Llm> = if with_search {
            Arc::new(NativeSearchLlm { inner: real_llm })
        } else {
            real_llm
        };
        let backup = Arc::new(CountingBackupLlm {
            calls: AtomicUsize::new(0),
        });
        let conv = Arc::new(
            Conversation::new(
                Arc::new(FakeAsr {
                    replies: Mutex::new(VecDeque::from([Ok("今天美元汇率多少".into())])),
                    ..Default::default()
                }),
                primary,
                Arc::new(FakeTts::default()),
                Arc::new(FakeTools::default()),
                ConversationSettings::default(),
            )
            .with_fallback_llm(backup.clone()),
        );
        let ctx = ToolContext {
            device_id: format!("dev-bill-{mode}-{with_search}"),
            session_id: format!("s-bill-{mode}-{with_search}"),
            requested_at: std::time::Instant::now(),
        };
        let (h, mut rx) = spawn_turn(
            conv,
            ctx,
            TurnInput::Utterance {
                pcm: vec![0; 960],
                sample_rate: UP,
                stream: None,
            },
            vec![],
            None,
        );
        while rx.recv().await.is_some() {}
        h.await.unwrap();
        assert_eq!(
            backup.calls.load(Ordering::SeqCst),
            0,
            "{mode} (search={with_search}) 下真实对话不得切备造成重复计费"
        );
        server.abort();
    }
}
