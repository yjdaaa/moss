//! 受管 GPT-SoVITS 的真机验证（默认忽略，需要联网下载约 2 GB 权重和 Python 依赖）。
//!
//! 在本机真实跑一遍“准备 -> 启动 -> 合成”，打印下载与安装体积、启动耗时、常驻内存和实时率：
//!
//! ```text
//! MOSS_GSV_MODELS_DIR=<path> MOSS_GSV_OUT=<path>/preview.wav \
//!   cargo test -p moss-voice --test managed_gpt_sovits_real -- --ignored --nocapture
//! ```
//!
//! 可选环境变量：`MOSS_GSV_VARIANT`（`gpt_sovits` 默认 / `gpt_sovits_v5`）、`MOSS_GSV_BACKEND`（`cpu` 默认 / `cuda`）、
//! `MOSS_GSV_MIRROR`（和语音中心里的“下载地址”一样的镜像设置）、`MOSS_GSV_TEXT`。

use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::AtomicBool,
    time::Instant,
};

use moss_voice::{
    managed_clone::{DownloadMirrors, SAMPLE_TRANSCRIPT, SAMPLE_WAV},
    managed_gpt_sovits::{Backend, GptSovitsVariant, GptSovitsWorker, download_bytes, prepare},
};

fn dir_bytes(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| {
            let Ok(meta) = entry.path().symlink_metadata() else {
                return 0;
            };
            if meta.is_dir() {
                dir_bytes(&entry.path())
            } else {
                meta.len()
            }
        })
        .sum()
}

fn rss_mib(pid: u32) -> u64 {
    // 桥接进程是单个 Python 进程；macOS / Linux 的 ps 以 KiB 返回常驻内存。Windows 没有 ps，返回 0，改看任务管理器。
    let Ok(out) = Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()
    else {
        return 0;
    };
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<u64>()
        .unwrap_or(0)
        / 1024
}

#[test]
#[ignore = "联网下载约 2 GB 并真实运行模型，手动执行"]
fn prepare_start_and_synthesize_on_this_machine() {
    let models: PathBuf = std::env::var("MOSS_GSV_MODELS_DIR")
        .expect("需要 MOSS_GSV_MODELS_DIR")
        .into();
    let variant = match std::env::var("MOSS_GSV_VARIANT").as_deref() {
        Ok("gpt_sovits_v5") => GptSovitsVariant::V5,
        _ => GptSovitsVariant::V2ProPlus,
    };
    let backend = match std::env::var("MOSS_GSV_BACKEND").as_deref() {
        Ok("cuda") => Backend::Cuda,
        _ => Backend::Cpu,
    };
    let mirrors = DownloadMirrors::from_setting(std::env::var("MOSS_GSV_MIRROR").ok().as_deref());
    let cancel = AtomicBool::new(false);
    let started = Instant::now();
    println!(
        "变体 {}，后端 {}，需下载 {:.2} GB",
        variant.label(),
        backend.as_str(),
        download_bytes(variant) as f64 / 1e9
    );
    let last = std::sync::Mutex::new(String::new());
    prepare(
        &models,
        variant,
        backend,
        false,
        &mirrors,
        &cancel,
        &|stage| {
            let mut last = last.lock().unwrap();
            // 进度文字每秒刷新很多次，只在阶段变化时打印
            let head: String = stage.chars().take(14).collect();
            if *last != head {
                println!("[{:>6.0}s] {stage}", started.elapsed().as_secs_f64());
                *last = head;
            }
        },
    )
    .expect("准备失败");
    println!("准备完成，用时 {:.0} 秒", started.elapsed().as_secs_f64());
    let runtime = models.join(".runtime");
    println!(
        "安装目录占用 {:.2} GB（含 Python、依赖、权重）",
        dir_bytes(&runtime) as f64 / 1e9
    );

    let voices = models.join("voices");
    let started = Instant::now();
    let worker = GptSovitsWorker::start(
        &models,
        variant,
        &voices,
        SAMPLE_WAV,
        SAMPLE_TRANSCRIPT,
        &cancel,
        &AtomicBool::new(false),
    )
    .expect("启动失败");
    println!(
        "启动到就绪 {:.1} 秒（含预热合成），设备 {}",
        started.elapsed().as_secs_f64(),
        worker.device().as_str()
    );
    println!("就绪后常驻内存 {} MiB", rss_mib(worker.pid()));

    let text = std::env::var("MOSS_GSV_TEXT")
        .unwrap_or_else(|_| "你好，我是 MOSS。这段语音是在你的电脑上合成的。".into());
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .unwrap();
    let mut wav = Vec::new();
    for round in 0..2 {
        let started = Instant::now();
        let mut response = client
            .post(format!("{}/tts", worker.endpoint()))
            .bearer_auth(worker.token())
            .json(&serde_json::json!({
                "text": text,
                "text_lang": "zh",
                "ref_audio_path": "moss_sample.wav",
                "prompt_text": if variant.needs_prompt_text() { SAMPLE_TRANSCRIPT } else { "" },
                "prompt_lang": "zh",
                "media_type": "wav",
                "streaming_mode": true,
                "text_split_method": "cut5",
                "speed_factor": 1.0,
            }))
            .send()
            .expect("合成请求失败");
        assert!(response.status().is_success(), "HTTP {}", response.status());
        let mut body = Vec::new();
        let mut first = None;
        let mut buffer = [0u8; 16 * 1024];
        loop {
            let read = std::io::Read::read(&mut response, &mut buffer).expect("读取音频");
            if read == 0 {
                break;
            }
            first.get_or_insert_with(|| started.elapsed().as_secs_f64());
            body.extend_from_slice(&buffer[..read]);
        }
        let total = started.elapsed().as_secs_f64();
        let rate = u32::from_le_bytes(body[24..28].try_into().unwrap());
        let seconds = (body.len() - 44) as f64 / 2.0 / f64::from(rate);
        println!(
            "第 {} 次合成：首块 {:.1} 秒，总耗时 {:.1} 秒，音频 {:.1} 秒（{} Hz），实时率 {:.2}",
            round + 1,
            first.unwrap_or_default(),
            total,
            seconds,
            rate,
            total / seconds
        );
        assert!(seconds > 1.0, "合成音频过短");
        wav = body;
    }
    println!("合成后常驻内存 {} MiB", rss_mib(worker.pid()));
    // 流式响应的头里长度字段是占位值，保存为普通 WAV 前补上真实长度
    let data_len = (wav.len() - 44) as u32;
    wav[4..8].copy_from_slice(&(36 + data_len).to_le_bytes());
    wav[40..44].copy_from_slice(&data_len.to_le_bytes());
    if let Ok(out) = std::env::var("MOSS_GSV_OUT") {
        std::fs::write(&out, &wav).unwrap();
        println!("已保存试听音频：{out}");
    }
}
