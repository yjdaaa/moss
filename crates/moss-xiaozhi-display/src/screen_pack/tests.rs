use super::*;
use crate::wake_pack::{
    ASSETS_MAX_BYTES, WakeTarget, build_package_with_screen, pack_assets, parse_assets,
};
use serde_json::Value;

fn index_of(package: &[u8]) -> (Vec<AssetEntry>, Value) {
    let entries = parse_assets(package).expect("资源包能解析");
    let index = entries
        .iter()
        .find(|e| e.name == "index.json")
        .map(|e| serde_json::from_slice::<Value>(&e.data).expect("index.json 是 JSON"))
        .expect("有 index.json");
    (entries, index)
}

#[test]
fn every_scene_renders_a_full_screen_looping_gif() {
    for style in [ScreenCardStyle::MossHud, ScreenCardStyle::GoggleBot] {
        for scene in SCENES {
            let gif = scene_gif(style, scene, logical_size((320, 240)), true).expect("能编码");
            assert_eq!(&gif[..3], b"GIF", "{style:?} {scene:?}");
            let decoded = image::load_from_memory(&gif).expect("能解码").to_rgb8();
            assert_eq!(
                decoded.dimensions(),
                (320, 240),
                "全屏尺寸 {style:?} {scene:?}"
            );
        }
    }
}

#[test]
fn frames_actually_animate() {
    for style in [ScreenCardStyle::MossHud, ScreenCardStyle::GoggleBot] {
        for scene in SCENES {
            let a = render_scene(style, scene, 0, 160, 120);
            let b = render_scene(style, scene, 1, 160, 120);
            let c = render_scene(style, scene, 2, 160, 120);
            assert!(a != b || b != c, "{style:?} {scene:?} 应该有动画");
        }
    }
}

#[test]
fn extras_cover_both_styles_and_alias_standard_emotions() {
    let extras = build_screen_extras(ScreenCardStyle::GoggleBot, (320, 240)).expect("能生成");
    let names = emoji_names(&extras);
    for scene in SCENES {
        for style in [ScreenCardStyle::MossHud, ScreenCardStyle::GoggleBot] {
            assert!(
                names.contains(&emotion_name(style, scene)),
                "{style:?} {scene:?}"
            );
        }
    }
    let file_of = |name: &str| {
        extras
            .emoji_collection
            .iter()
            .find(|e| e["name"] == name)
            .and_then(|e| e["file"].as_str())
            .map(str::to_owned)
    };
    // 固件待命/聆听固定显示 neutral：指向刷包画风的待命画面
    assert_eq!(file_of("neutral").as_deref(), Some("bot_idle.gif"));
    assert_eq!(file_of("thinking").as_deref(), Some("bot_think.gif"));
    assert_eq!(file_of("crying").as_deref(), Some("bot_sad.gif"));
    for e in &extras.emoji_collection {
        let file = e["file"].as_str().unwrap();
        assert!(
            extras.entries.iter().any(|x| x.name == file),
            "{file} 要在包里"
        );
        assert!(file.len() < 32, "文件名不能超过资源表 32 字节");
    }
    let backdrop = extras
        .entries
        .iter()
        .find(|e| e.name == BACKDROP_FILE)
        .expect("有整屏背景");
    assert_eq!(backdrop.data.len(), 28 + 320 * 240 * 2);
    assert_eq!(backdrop.data[0], 0x19, "LVGL 图片魔数");
    assert_eq!(backdrop.data[1], 0x12, "RGB565");
    assert_eq!(
        u16::from_le_bytes([backdrop.data[4], backdrop.data[5]]),
        320
    );
    assert_eq!(
        u16::from_le_bytes([backdrop.data[6], backdrop.data[7]]),
        240
    );
    let skin = extras.skin.as_ref().expect("有皮肤");
    assert_eq!(skin["dark"]["background_image"], BACKDROP_FILE);
    assert_eq!(skin["light"]["background_image"], BACKDROP_FILE);
    let total: usize = extras.entries.iter().map(|e| e.data.len()).sum();
    eprintln!("全屏画风资源合计 {:.2} MB", total as f64 / 1048576.0);
    assert!(total < 3 * 1024 * 1024, "画风资源 {total} 字节，过大");
}

#[test]
fn package_keeps_base_font_and_other_emoji_but_overrides_same_names() {
    let base_index = serde_json::json!({
        "version": 1,
        "text_font": "font.bin",
        "emoji_collection": [
            {"name": "neutral", "file": "old_neutral.png"},
            {"name": "custom_wave", "file": "wave.png"}
        ],
        "skin": {"dark": {"text_color": "#000000"}}
    });
    let base = pack_assets(&[
        AssetEntry {
            name: "font.bin".into(),
            data: vec![1, 2, 3],
            width: 0,
            height: 0,
        },
        AssetEntry {
            name: "old_neutral.png".into(),
            data: vec![4],
            width: 0,
            height: 0,
        },
        AssetEntry {
            name: "wave.png".into(),
            data: vec![5],
            width: 0,
            height: 0,
        },
        AssetEntry {
            name: "index.json".into(),
            data: serde_json::to_vec(&base_index).unwrap(),
            width: 0,
            height: 0,
        },
    ])
    .unwrap();
    let extras = build_screen_extras(ScreenCardStyle::MossHud, (320, 240)).unwrap();
    let package = build_package_with_screen(Some(&base), &WakeTarget::Default, Some(&extras))
        .expect("能打包");
    assert!(package.len() <= ASSETS_MAX_BYTES);
    let (entries, index) = index_of(&package);
    assert_eq!(index["text_font"], "font.bin", "保留基础包字体");
    assert!(entries.iter().any(|e| e.name == "font.bin"));
    let collection = index["emoji_collection"].as_array().unwrap();
    let neutral: Vec<_> = collection
        .iter()
        .filter(|e| e["name"] == "neutral")
        .collect();
    assert_eq!(neutral.len(), 1, "同名表情只留一个");
    assert_eq!(neutral[0]["file"], "hud_idle.gif");
    assert!(
        collection.iter().any(|e| e["name"] == "custom_wave"),
        "保留其余表情"
    );
    assert_eq!(index["skin"]["dark"]["background_image"], BACKDROP_FILE);
    assert!(index.get("srmodels").is_some(), "唤醒模型照旧");
}

#[test]
fn package_without_screen_has_no_emoji() {
    let package = build_package_with_screen(None, &WakeTarget::Default, None).unwrap();
    let (_, index) = index_of(&package);
    assert!(index.get("emoji_collection").is_none());
    assert!(index.get("skin").is_none());
}

#[test]
fn speaking_emotions_map_to_scenes_and_markers_parse() {
    assert_eq!(speaking_scene("thinking"), BotPose::Thinking);
    assert_eq!(speaking_scene("laughing"), BotPose::Happy);
    assert_eq!(speaking_scene("crying"), BotPose::Sad);
    assert_eq!(speaking_scene("shocked"), BotPose::Surprised);
    assert_eq!(speaking_scene("neutral"), BotPose::Talking);
    assert_eq!(
        emotion_name(ScreenCardStyle::MossHud, BotPose::Listening),
        "hud_listen"
    );
    assert!(marker_installed(&pack_marker(ScreenCardStyle::GoggleBot)));
    assert!(!marker_installed("moss-screen-1:moss_hud"));
    assert!(marker_supports_scenes("moss-screen-1:moss_hud"));
    assert!(marker_supports_scenes(&pack_marker(
        ScreenCardStyle::MossHud
    )));
    assert!(!marker_installed("moss-screen-0:moss_hud"));
    assert!(!marker_installed(""));
}

#[test]
fn package_without_base_embeds_common_chinese_font_and_glyph_meta() {
    let extras = build_screen_extras(ScreenCardStyle::GoggleBot, (320, 240)).unwrap();
    let package =
        build_package_with_screen(None, &WakeTarget::Default, Some(&extras)).expect("能打包");
    assert!(package.len() <= ASSETS_MAX_BYTES);
    let (entries, index) = index_of(&package);
    assert_eq!(index["text_font"], "font_noto_sans_common_20_4.bin");
    assert_eq!(index["text_font_meta"]["bundle"], "noto-v1");
    assert_eq!(index["text_font_meta"]["charset"], "common");
    assert_eq!(index["text_font_meta"]["size"], 20);
    assert_eq!(index["text_font_meta"]["bpp"], 4);
    assert!(
        entries
            .iter()
            .any(|e| e.name == "font_noto_sans_common_20_4.bin")
    );
}

#[test]
fn other_screen_sizes_scale_with_the_screen() {
    let extras = build_screen_extras(ScreenCardStyle::MossHud, (240, 240)).unwrap();
    let m = static_band_margin_px((240, 240));
    let hud_gif = &extras
        .entries
        .iter()
        .find(|e| e.name == "hud_listen.gif")
        .unwrap()
        .data;
    let decoded_hud = image::load_from_memory(hud_gif).unwrap().to_rgb8();
    assert_eq!(decoded_hud.dimensions(), (240, 240 - 2 * m));
    let bot_gif = &extras
        .entries
        .iter()
        .find(|e| e.name == "bot_listen.gif")
        .unwrap()
        .data;
    let decoded_bot = image::load_from_memory(bot_gif).unwrap().to_rgb8();
    assert_eq!(decoded_bot.dimensions(), (240, 240));
}

#[test]
fn n84_pack_marker_combines_version_prefix_and_content_fingerprint() {
    use crate::glyph_font::PROFILES;
    use crate::wake_pack::fingerprint_base_pack;

    let hud = pack_marker(ScreenCardStyle::MossHud);
    let parsed = parse_pack_marker(&hud).expect("三段式标记可解析");
    assert_eq!(parsed.version, PACK_VERSION);
    assert_eq!(parsed.style, "moss_hud");
    assert_eq!(parsed.fingerprint.map(str::len), Some(16));
    assert!(parse_pack_marker("moss-screen-2:moss_hud").is_some());
    assert!(parse_pack_marker("moss-screen-2:moss_hud:not_16_hex").is_none());
    assert!(parse_pack_marker("moss-screen-2:moss_hud:0123456789abcdef:extra").is_none());
    assert!(parse_pack_marker("none").is_none());

    assert_eq!(
        compare_pack_marker(Some(&hud), &hud),
        PackMatchState::Installed
    );
    assert_eq!(
        compare_pack_marker(Some("moss-screen-2:moss_hud"), &hud),
        PackMatchState::AssetsOutdated,
        "旧两段式无指纹标记归为资源待同步，重刷后补齐内容指纹"
    );
    let bot = pack_marker(ScreenCardStyle::GoggleBot);
    assert_eq!(
        compare_pack_marker(Some(&bot), &hud),
        PackMatchState::StyleOutdated
    );
    assert_eq!(
        compare_pack_marker(Some("moss-screen-1:moss_hud"), &hud),
        PackMatchState::FontOutdated
    );
    assert_eq!(compare_pack_marker(None, &hud), PackMatchState::None);
    assert_eq!(
        compare_pack_marker(Some("moss-screen-0:moss_hud"), &hud),
        PackMatchState::None
    );
    assert!(marker_supports_scenes("moss-screen-2:moss_hud"));
    assert!(marker_supports_scenes(&hud));
    assert!(marker_installed("moss-screen-2:moss_hud"));
    assert!(marker_installed(&hud));

    // 底包、字库档位、屏幕分辨率任一变化都必须生成新的内容指纹
    let no_base = fingerprint_base_pack(None);
    let diff_font = pack_marker_for(
        ScreenCardStyle::MossHud,
        (320, 240),
        Some(PROFILES[1]),
        no_base,
    )
    .unwrap();
    assert_ne!(diff_font, hud, "字库档位变化必须刷新指纹");
    assert_eq!(
        compare_pack_marker(Some(&diff_font), &hud),
        PackMatchState::AssetsOutdated
    );

    let diff_screen = pack_marker_for(
        ScreenCardStyle::MossHud,
        (240, 240),
        Some(PROFILES[2]),
        no_base,
    )
    .unwrap();
    assert_ne!(diff_screen, hud, "屏幕分辨率变化必须刷新指纹");

    let base_with_font = pack_assets(&[
        AssetEntry {
            name: "custom_font.bin".into(),
            data: vec![9, 8, 7, 6],
            width: 0,
            height: 0,
        },
        AssetEntry {
            name: "index.json".into(),
            data: serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "text_font": "custom_font.bin"
            }))
            .unwrap(),
            width: 0,
            height: 0,
        },
    ])
    .unwrap();
    let fp_with_font = fingerprint_base_pack(Some(&base_with_font));
    let marker_base_20 = pack_marker_for(
        ScreenCardStyle::MossHud,
        (320, 240),
        Some(PROFILES[2]),
        fp_with_font,
    )
    .unwrap();
    let marker_base_30 = pack_marker_for(
        ScreenCardStyle::MossHud,
        (320, 240),
        Some(PROFILES[3]),
        fp_with_font,
    )
    .unwrap();
    assert_ne!(marker_base_20, hud, "导入底包后指纹必须改变");
    assert_eq!(
        marker_base_20, marker_base_30,
        "底包自带 text_font 时忽略兜底字库档位，防止设备重启汇报新字号导致指纹漂移"
    );
}

/// 统计给定画风与屏幕尺寸下，全部 12 个场景 × 全部帧在整屏高度上的顶部连续静止行数、底部连续静止行数与总静止行数。
fn measure_static_rows(style: ScreenCardStyle, screen: (u32, u32)) -> (u32, u32, u32) {
    let (lw, lh) = logical_size(screen);
    let (fw, fh) = (lw * 2, lh * 2);
    let (frame_count, _) = style_timing(style, logical_uses_cropped_band((lw, lh)));
    let mut frames_all = Vec::with_capacity(SCENES.len() * usize::from(frame_count));
    for scene in SCENES {
        for f in 0..frame_count {
            frames_all.push(render_scene_full(style, scene, f, (lw, lh)));
        }
    }
    let first = &frames_all[0];
    let row_static = |y: u32| -> bool {
        frames_all[1..]
            .iter()
            .all(|img| (0..fw).all(|x| img.get_pixel(x, y) == first.get_pixel(x, y)))
    };
    let top = (0..fh).take_while(|&y| row_static(y)).count() as u32;
    let bottom = (0..fh).rev().take_while(|&y| row_static(y)).count() as u32;
    let any_static = (0..fh).filter(|&y| row_static(y)).count() as u32;
    (top, bottom, any_static)
}

#[test]
fn n188_static_row_analysis_across_supported_screen_sizes_and_styles() {
    let screens = [
        (96, 80),
        (128, 128),
        (128, 160),
        (160, 80),
        (160, 128),
        (240, 240),
        (240, 280),
        (240, 320),
        (320, 240),
        (360, 360),
        (480, 320),
        (480, 480),
    ];
    for style in [ScreenCardStyle::MossHud, ScreenCardStyle::GoggleBot] {
        let extras = build_screen_extras(style, (320, 240)).unwrap();
        let extras_bytes: usize = extras.entries.iter().map(|e| e.data.len()).sum();
        let pkg = build_package_with_screen(None, &WakeTarget::Default, Some(&extras)).unwrap();
        eprintln!(
            "[n188 SIZE 320x240] style={} extras={} B, full_pkg={} B",
            style.as_str(),
            extras_bytes,
            pkg.len()
        );
        for &(sw, sh) in &screens {
            let (lw, lh) = logical_size((sw, sh));
            let fh = lh * 2;
            let m = static_band_margin_px((sw, sh));
            assert!(
                m >= (fh * 18).div_ceil(100),
                "margin {m} must cover >=18% subtitle safe zone of {fh}"
            );
            let (top, bottom, total) = measure_static_rows(style, (sw, sh));
            eprintln!(
                "[n188 STATIC] style={:<10} screen={}x{} (logical={}x{}, full={}x{}, m={}px, cropped={}): top={}, bottom={}, total_static={}/{}",
                style.as_str(),
                sw,
                sh,
                lw,
                lh,
                lw * 2,
                fh,
                m,
                screen_uses_cropped_band((sw, sh)),
                top,
                bottom,
                total,
                fh
            );
            if screen_uses_cropped_band((sw, sh)) {
                assert!(
                    top >= m && bottom >= m,
                    "{style:?} {sw}x{sh}: expected top/bottom static >= {m}, got top={top} bottom={bottom}"
                );
            } else {
                assert!(
                    matches!((sw, sh), (96, 80) | (160, 80)),
                    "仅小机器人缩减超过 25% 的矮屏回退整屏：{sw}x{sh}"
                );
                assert_eq!((top, bottom), (0, 0), "{style:?} {sw}x{sh} 回退原版整屏");
            }
        }
    }
}

/// 改前（n188 之前）`MossHud` 场景绘制参考实现，用于逐像素核对第 3 条显式列出的视觉差异与中间区零偏差场景。
fn legacy_render_hud_for_test(scene: BotPose, frame: u8, w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::new(w.max(16), h.max(16));
    let l = Layout::new(&img);
    let f = i32::from(frame % FRAMES);
    let (cx, cy) = (l.cx(), l.cy());
    let r = (l.avail() * 3 / 10).max(8);
    let accent = match scene {
        BotPose::ApprovalWave => AMBER,
        BotPose::CelebrateDone | BotPose::Happy => MINT,
        BotPose::Sad => Rgb([80, 120, 220]),
        BotPose::Listening | BotPose::Surprised | BotPose::Talking => CYAN,
        _ => RED,
    };
    hud_background(&mut img, accent);
    match scene {
        BotPose::IdleBlink => {
            let k = [170, 230, 255, 210][f as usize];
            draw_moss_optical_eye(&mut img, cx, cy, r, scale_rgb(RED, k), RED);
            let span = (cx - r - 14).max(4);
            for x in 8..8 + span {
                put_px(&mut img, x, cy, DIM);
                put_px(&mut img, l.w - 1 - x, cy, DIM);
            }
            let dash = 8 + (f * span / 4);
            fill(&mut img, dash, cy - 1, 4, 3, CYAN);
            fill(&mut img, l.w - 4 - dash, cy - 1, 4, 3, CYAN);
        }
        BotPose::Listening => {
            draw_moss_optical_eye(&mut img, cx, cy, r, RED, MINT);
            for k in 0..3 {
                let step = (f + k * 2) % 6;
                let rr = r + 4 + step * 4;
                let fade = 255 - step as u32 * 36;
                ring(&mut img, cx, cy, rr, 1, 2, scale_rgb(MINT, fade));
            }
        }
        BotPose::Thinking => {
            draw_moss_optical_eye(&mut img, cx, cy, r, scale_rgb(AMBER, 200), AMBER);
            let rr = r + 8;
            for seg in 0..12 {
                let active = (seg - f * 3).rem_euclid(12) < 3;
                let ang = seg as f32 * std::f32::consts::TAU / 12.0;
                let c = if active { AMBER } else { DIM };
                for t in 0..3 {
                    let rad = (rr + t) as f32;
                    for w_off in -1..=1 {
                        let a2 = ang + w_off as f32 * 0.07;
                        put_px(
                            &mut img,
                            cx + (rad * a2.cos()) as i32,
                            cy + (rad * a2.sin()) as i32,
                            c,
                        );
                    }
                }
            }
        }
        BotPose::Talking => {
            let k = if f % 2 == 0 { 255 } else { 190 };
            draw_moss_optical_eye(&mut img, cx, cy, r, scale_rgb(RED, k), CYAN);
            const HEIGHTS: [i32; 8] = [3, 7, 11, 6, 9, 4, 10, 5];
            for i in 0..5 {
                let hgt = HEIGHTS[((i + f) % 8) as usize] * l.avail() / 60;
                let x = cx + r + 6 + i * 5;
                fill(&mut img, x, cy - hgt, 3, hgt * 2 + 1, CYAN);
                fill(&mut img, l.w - 1 - x - 2, cy - hgt, 3, hgt * 2 + 1, CYAN);
            }
        }
        BotPose::Happy => {
            draw_moss_optical_eye(&mut img, cx, cy, r, MINT, MINT);
            for k in 0..3 {
                let y = cy + r - ((f * 5 + k * 10) % (r * 2).max(10));
                for side in [cx - r - 14, cx + r + 10] {
                    line(&mut img, side, y + 3, side + 2, y, MINT);
                    line(&mut img, side + 2, y, side + 4, y + 3, MINT);
                }
            }
        }
        BotPose::Sad => {
            let blue = Rgb([70, 110, 210]);
            draw_moss_optical_eye(&mut img, cx, cy, r, scale_rgb(blue, 180), blue);
            for col in 0..8 {
                let x = 10 + col * (l.w - 20) / 7;
                if (x - cx).abs() <= r + 2 {
                    continue;
                }
                let y = l.top + (f * 6 + col * 13) % l.avail().max(1);
                fill(&mut img, x, y, 1, 4, scale_rgb(blue, 200));
            }
        }
        BotPose::Surprised => {
            draw_moss_optical_eye(&mut img, cx, cy, r, WHITE, CYAN);
            ring(
                &mut img,
                cx,
                cy,
                r + 4 + f * 3,
                1,
                1,
                scale_rgb(WHITE, 255 - f as u32 * 50),
            );
            if f % 2 == 0 {
                draw_text_5x7(&mut img, cx - r - 18, cy - 10, 3, "!", WHITE);
                draw_text_5x7(&mut img, cx + r + 6, cy - 10, 3, "!", WHITE);
            }
        }
        BotPose::GogglesEngrave => {
            for x in (6..l.w - 6).step_by(2) {
                put_px(&mut img, x, cy, Rgb([90, 30, 30]));
            }
            for y in (l.top..l.h - l.bottom).step_by(2) {
                put_px(&mut img, cx, y, Rgb([90, 30, 30]));
            }
            draw_moss_optical_eye(&mut img, cx, cy, r, RED, RED);
            for i in 0..6 {
                let (dx, dy) = DIRS[((i + f) % 8) as usize];
                let rad = r + 4 + (i * 3 + f * 2) % 8;
                put_px(&mut img, cx + dx * rad / 16, cy + dy * rad / 16, AMBER);
            }
            draw_text_5x7(&mut img, 8, l.top + 2, 1, "LASER ON", RED);
        }
        BotPose::ApprovalWave => {
            border_in_band(
                &mut img,
                0,
                2,
                if f % 2 == 0 {
                    AMBER
                } else {
                    Rgb([110, 80, 20])
                },
            );
            draw_moss_optical_eye(&mut img, cx, cy, r, AMBER, AMBER);
            centered_text(&mut img, cx, cy + r + 4, 1, "WAIT PC AUTH", AMBER);
        }
        BotPose::MusicGroove => {
            disc(&mut img, cx, cy, r, Rgb([18, 18, 26]));
            for g in [r - 3, r - 7, r - 11] {
                if g > r / 3 {
                    ring(&mut img, cx, cy, g, 1, 1, Rgb([42, 42, 58]));
                }
            }
            let (dx, dy) = DIRS[(f * 2 % 8) as usize];
            line(
                &mut img,
                cx,
                cy,
                cx + dx * r / 16,
                cy + dy * r / 16,
                Rgb([130, 130, 150]),
            );
            disc(&mut img, cx, cy, r / 3, RED);
            disc(&mut img, cx, cy, 1, Rgb([10, 10, 14]));
            for k in 0..2 {
                let y = cy + 10 - ((f * 6 + k * 14) % 28);
                note(&mut img, cx - r - 14, y, CYAN);
                note(&mut img, cx + r + 8, y + 7, PINK);
            }
        }
        BotPose::CelebrateDone => {
            draw_moss_optical_eye(&mut img, cx, cy, r, MINT, MINT);
            for (i, (dx, dy)) in DIRS.iter().enumerate() {
                if (i as i32 + f) % 2 == 0 {
                    line(
                        &mut img,
                        cx + dx * (r + 3) / 16,
                        cy + dy * (r + 3) / 16,
                        cx + dx * (r + 11) / 16,
                        cy + dy * (r + 11) / 16,
                        if i % 4 == 0 { AMBER } else { MINT },
                    );
                }
            }
            centered_text(&mut img, cx, cy + r + 13, 1, "DONE", MINT);
        }
        BotPose::HaltedShield => {
            hazard_corners_in_band(&mut img, 0, 14, frame);
            border_in_band(
                &mut img,
                0,
                2,
                if f % 2 == 0 { RED } else { Rgb([90, 20, 18]) },
            );
            draw_moss_optical_eye(&mut img, cx, cy, r, RED, RED);
            centered_text(&mut img, cx, cy + r + 4, 1, "HALT", RED);
        }
    }
    img
}

fn decode_gif_frames_rgb(bytes: &[u8]) -> Vec<(RgbImage, u32)> {
    use image::AnimationDecoder as _;
    let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)).unwrap();
    decoder
        .into_frames()
        .map(|res| {
            let frame = res.unwrap();
            let (numer, denom) = frame.delay().numer_denom_ms();
            let ms = numer / denom.max(1);
            let rgba = frame.into_buffer();
            let rgb = RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
                let p = rgba.get_pixel(x, y);
                Rgb([p[0], p[1], p[2]])
            });
            (rgb, ms)
        })
        .collect()
}

fn to_rgb565(p: Rgb<u8>) -> u16 {
    (u16::from(p[0] >> 3) << 11) | (u16::from(p[1] >> 2) << 5) | u16::from(p[2] >> 3)
}

#[test]
fn n188_cropped_gif_composited_over_backdrop_matches_full_scene_and_explicit_legacy_diffs() {
    for screen in [(320, 240), (240, 240), (240, 320)] {
        let logical = logical_size(screen);
        let (fw, fh) = (logical.0 * 2, logical.1 * 2);
        let m = static_band_margin_px(screen);
        let expected_h = fh - 2 * m;

        for default_style in [ScreenCardStyle::MossHud, ScreenCardStyle::GoggleBot] {
            let extras = build_screen_extras(default_style, screen).unwrap();
            let backdrop_rgb = upscale2(&render_backdrop(default_style, logical.0, logical.1));
            let backdrop_entry = extras
                .entries
                .iter()
                .find(|e| e.name == BACKDROP_FILE)
                .unwrap();
            assert_eq!(
                (backdrop_entry.width, backdrop_entry.height),
                (fw as u16, fh as u16)
            );

            for style in [ScreenCardStyle::MossHud, ScreenCardStyle::GoggleBot] {
                let (exp_frames, exp_delay_ms) =
                    style_timing(style, logical_uses_cropped_band(logical));
                for scene in SCENES {
                    let file = format!("{}.gif", emotion_name(style, scene));
                    let entry = extras.entries.iter().find(|e| e.name == file).unwrap();
                    let decoded = decode_gif_frames_rgb(&entry.data);
                    assert_eq!(decoded.len(), usize::from(exp_frames), "{file}");
                    for (_, delay_ms) in &decoded {
                        assert_eq!(*delay_ms, exp_delay_ms, "{file} 帧间隔须对齐画风节拍");
                    }

                    if style != default_style {
                        // 非默认画风保留整屏 GIF，在线免重刷切换画风时完整盖住默认画风背景
                        assert_eq!(
                            (entry.width, entry.height),
                            (fw as u16, fh as u16),
                            "{file}"
                        );
                        assert_eq!(decoded[0].0.dimensions(), (fw, fh), "{file}");
                        continue;
                    }

                    // 默认画风：高度 = 屏高 - 2×m，固件居中摆放后上下边距均为 m，绝不覆盖底部 m 行字幕安全区
                    assert_eq!(
                        (entry.width, entry.height),
                        (fw as u16, expected_h as u16),
                        "{file}"
                    );
                    let top_margin = (fh - u32::from(entry.height)) / 2;
                    let bottom_margin = fh - u32::from(entry.height) - top_margin;
                    assert_eq!(top_margin, m, "{file}");
                    assert_eq!(bottom_margin, m, "{file}");
                    assert!(
                        top_margin + u32::from(entry.height) <= fh - m,
                        "{file} 不得覆盖底部 {m} 行字幕安全区"
                    );

                    for (f_idx, (gif_frame, _)) in decoded.iter().enumerate() {
                        assert_eq!(gif_frame.dimensions(), (fw, expected_h), "{file} f={f_idx}");
                        let expected_full = render_scene_full(style, scene, f_idx as u8, logical);

                        // 1. RGB888 逐像素合成校验：背景图 + 居中裁剪 GIF 帧 == 完整场景帧（0 差异）
                        let mut composite = backdrop_rgb.clone();
                        for y in 0..expected_h {
                            for x in 0..fw {
                                composite.put_pixel(x, m + y, *gif_frame.get_pixel(x, y));
                            }
                        }
                        assert_eq!(
                            composite, expected_full,
                            "{screen:?} {default_style:?} {scene:?} f={f_idx} 合成画面须与完整场景逐像素一致"
                        );

                        // 2. 设备端真实 RGB565 帧缓冲逐像素合成校验（直接读取打包的 moss_backdrop.raw）
                        let raw_pixels = &backdrop_entry.data[28..];
                        for y in 0..fh {
                            for x in 0..fw {
                                let actual_565 = if y >= m && y < fh - m {
                                    to_rgb565(*gif_frame.get_pixel(x, y - m))
                                } else {
                                    let idx = ((y * fw + x) * 2) as usize;
                                    u16::from_le_bytes([raw_pixels[idx], raw_pixels[idx + 1]])
                                };
                                let expected_565 = to_rgb565(*expected_full.get_pixel(x, y));
                                assert_eq!(
                                    actual_565, expected_565,
                                    "RGB565 mismatch at ({x}, {y}) in {file} f={f_idx}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    // 3. 对比 n188 之前原整屏帧（320×240 MossHud）：显式列出第 3 条允许的视觉调整，其余场景中间区必须逐像素 0 变化
    let (lw, lh) = logical_size((320, 240));
    let (fw, fh) = (lw * 2, lh * 2);
    let m = static_band_margin_px((320, 240));
    let backdrop_hud = upscale2(&render_backdrop(ScreenCardStyle::MossHud, lw, lh));
    // 显式登记因收拢进中间动画区而与旧版中间区存在预期差异的 5 个场景：
    // - Sad：雨滴起止范围由 14..99 收拢至 22..94
    // - GogglesEngrave：竖向准星起点与 "LASER ON" 标签由顶部条带下移至 m+2
    // - ApprovalWave：闪烁外框由屏幕最外沿内移至中间区上下沿
    // - CelebrateDone："DONE" 字样由 cy+r+13（越过下边界）上移 3 逻辑像素至 cy+r+10
    // - HaltedShield：警示斜纹角与闪烁红框由屏幕最外沿内移至中间区四角与上下沿
    let relocated_middle_scenes = [
        BotPose::Sad,
        BotPose::GogglesEngrave,
        BotPose::ApprovalWave,
        BotPose::CelebrateDone,
        BotPose::HaltedShield,
    ];
    for scene in SCENES {
        for f in 0..FRAMES {
            let legacy = upscale2(&legacy_render_hud_for_test(scene, f, lw, lh));
            let current_crop = upscale2(&crop_middle_band(&render_scene(
                ScreenCardStyle::MossHud,
                scene,
                f,
                lw,
                lh,
            )));
            let mut comp = backdrop_hud.clone();
            for y in 0..(fh - 2 * m) {
                for x in 0..fw {
                    comp.put_pixel(x, m + y, *current_crop.get_pixel(x, y));
                }
            }
            if !relocated_middle_scenes.contains(&scene) {
                // IdleBlink / Listening / Thinking / Talking / Happy / Surprised / MusicGroove：
                // 中间区 [m, fh - m) 与旧版整屏帧完全一致（0 像素差异）！
                for y in m..(fh - m) {
                    for x in 0..fw {
                        assert_eq!(
                            comp.get_pixel(x, y),
                            legacy.get_pixel(x, y),
                            "MossHud {scene:?} f={f} 中间动画区 ({x},{y}) 必须与旧版逐像素一致"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn n188_backdrop_preserves_central_preview_frame_and_updates_pack_fingerprint() {
    for screen in [(320, 240), (240, 320)] {
        let (lw, lh) = logical_size(screen);
        let m_log = static_band_margin_logical(lh);
        let (wx, wy, ww, wh) = (lw as i32 / 4, lh as i32 / 4, lw as i32 / 2, lh as i32 / 2);

        for (style, border_color) in [
            (ScreenCardStyle::MossHud, Rgb([120, 36, 32])),
            (ScreenCardStyle::GoggleBot, MINT),
        ] {
            let bd = render_backdrop(style, lw, lh);
            let scene0 = render_scene(style, BotPose::IdleBlink, 0, lw, lh);

            // 上下 m_log 行与同画风场景静止条带逐像素相等（无标题字或预览框残留）
            for y in (0..m_log).chain((lh - m_log)..lh) {
                for x in 0..lw {
                    assert_eq!(
                        bd.get_pixel(x, y),
                        scene0.get_pixel(x, y),
                        "{style:?} {screen:?} backdrop static band mismatch at ({x}, {y})"
                    );
                }
            }

            // 中央半屏预览窗口四周框线完整保留
            for x in (wx - 2)..(wx + ww + 2) {
                assert_eq!(
                    *bd.get_pixel(x as u32, (wy - 2) as u32),
                    border_color,
                    "{style:?} {screen:?} top preview border missing at x={x}"
                );
                assert_eq!(
                    *bd.get_pixel(x as u32, (wy + wh + 1) as u32),
                    border_color,
                    "{style:?} {screen:?} bottom preview border missing at x={x}"
                );
            }
            for y in (wy - 2)..(wy + wh + 2) {
                assert_eq!(
                    *bd.get_pixel((wx - 2) as u32, y as u32),
                    border_color,
                    "{style:?} {screen:?} left preview border missing at y={y}"
                );
                assert_eq!(
                    *bd.get_pixel((wx + ww + 1) as u32, y as u32),
                    border_color,
                    "{style:?} {screen:?} right preview border missing at y={y}"
                );
            }
        }
    }

    // 语音中心展示用半分辨率 GIF 目录保持完整场景尺寸（160×120）不变
    let catalog = cached_scene_gif_catalog();
    for style_key in ["moss_hud", "goggle_bot"] {
        let idle_data_url = &catalog[style_key]["idle"];
        assert!(idle_data_url.starts_with("data:image/gif;base64,"));
    }
    let card_png =
        scene_card_png(ScreenCardStyle::MossHud, BotPose::Listening, 0, 160, 120).unwrap();
    let card_img = image::load_from_memory(&card_png).unwrap();
    assert_eq!((card_img.width(), card_img.height()), (160, 120));

    // 旧指纹与新包标记比对返回 AssetsOutdated，使语音中心提示重刷同步
    let current_hud = pack_marker(ScreenCardStyle::MossHud);
    assert_eq!(
        compare_pack_marker(
            Some("moss-screen-2:moss_hud:0000000000000000"),
            &current_hud
        ),
        PackMatchState::AssetsOutdated
    );
}

#[test]
fn n188_goggle_bot_full_res_integer_scale_fits_middle_band_and_stays_crisp_across_all_sizes() {
    let expected_scales: &[((u32, u32), u32, bool)] = &[
        ((96, 80), 2, false),
        ((160, 80), 2, false),
        ((128, 128), 2, true),
        ((160, 128), 2, true),
        ((128, 160), 3, true),
        ((240, 240), 5, true),
        ((320, 240), 5, true),
        ((240, 280), 6, true),
        ((240, 320), 7, true),
        ((480, 320), 7, true),
        ((360, 360), 8, true),
        ((480, 480), 10, true),
    ];

    for &(screen, exp_scale, exp_cropped) in expected_scales {
        let (lw, lh) = logical_size(screen);
        let (fw, fh) = (lw * 2, lh * 2);
        let m_log = static_band_margin_logical(lh);
        let m = m_log * 2;
        let full_band_h = fh - 2 * m;

        // 改前（n188 之前）：半分辨率 s = (avail / 26).clamp(1, 4) 再 2 倍放大 → 52 * s
        let legacy_avail = lh as i32 - (lh as i32 * 12 / 100) - (lh as i32 * 18 / 100);
        let pre_n188_h = 52 * (legacy_avail / 26).clamp(1, 4) as u32;
        // 上一版（n188 初版）：半分辨率 s = (band_h_log / 28).clamp(1, 4) 再 2 倍放大
        let prev_band_log = (lh as i32 - m_log as i32 * 2).max(16);
        let prev_raw_h = 52 * (prev_band_log / 28).clamp(1, 4) as u32;
        let prev_visible_h = prev_raw_h.min(full_band_h);

        let scale = goggle_bot_full_scale(screen);
        let bot_h = 26 * scale;
        let cropped = screen_uses_cropped_band(screen);
        eprintln!(
            "[n188 BOT HEIGHT] screen={}x{} (full={}x{}, m={}px, band={}px, cropped={}): pre={}px -> prev={}px(vis {}px) -> now={}px ({}x)",
            screen.0,
            screen.1,
            fw,
            fh,
            m,
            full_band_h,
            cropped,
            pre_n188_h,
            prev_raw_h,
            prev_visible_h,
            bot_h,
            scale
        );

        assert_eq!(cropped, exp_cropped, "{screen:?} 是否启用中间区裁剪");
        assert_eq!(scale, exp_scale, "{screen:?} 整数像素块倍数");
        assert!(
            bot_h * 4 >= pre_n188_h * 3,
            "{screen:?} 实际机器人高度 {bot_h} 不得低于改前 {pre_n188_h} 的 75%"
        );
        if !cropped {
            assert_eq!(bot_h, pre_n188_h, "{screen:?} 回退整屏须保持改前机器人高度");
            continue;
        }
        assert!(
            28 * scale <= full_band_h.min(fw),
            "{screen:?} 含跳动高度 28*{scale} 须完整落入中间区 {full_band_h}"
        );
        assert!(
            28 * (scale + 1) > full_band_h.min(fw),
            "{screen:?} {scale} 须为能完整落入中间区的最大整数倍数"
        );

        let s_i32 = scale as i32;
        let size_full = 26 * s_i32;
        let ox_full = (fw as i32 - size_full) / 2;
        let oy_full = m as i32 + (full_band_h as i32 - size_full) / 2;

        // 静止帧（IdleBlink f=0，dy=0）本体高度精确为 26*scale，且在中间区内上下留白完全对称
        let mut idle0 = RgbImage::new(fw, fh);
        draw_goggle_bot_12(&mut idle0, ox_full, oy_full, s_i32, BotPose::IdleBlink, 0);
        let min_y = (0..fh)
            .find(|&y| (0..fw).any(|x| *idle0.get_pixel(x, y) != Rgb([0, 0, 0])))
            .expect("有机器人像素");
        let max_y = (0..fh)
            .rev()
            .find(|&y| (0..fw).any(|x| *idle0.get_pixel(x, y) != Rgb([0, 0, 0])))
            .expect("有机器人像素");
        assert_eq!(max_y - min_y + 1, bot_h, "{screen:?} 静止本体像素高度");
        assert_eq!(
            min_y - m,
            (fh - m - 1) - max_y,
            "{screen:?} 在中间动画区内垂直居中"
        );

        // 全部 12 姿态 × 12 帧（含 dy = -1 天线跳起与 dy = +1 双脚下蹲）绝不越出中间区，且每个 s×s 像素块内部纯色无插值
        for pose in SCENES {
            for f in 0..GOGGLE_BOT_FRAMES {
                let mut canvas = RgbImage::new(fw, fh);
                draw_goggle_bot_12(&mut canvas, ox_full, oy_full, s_i32, pose, f);
                for y in (0..m).chain((fh - m)..fh) {
                    for x in 0..fw {
                        assert_eq!(
                            *canvas.get_pixel(x, y),
                            Rgb([0, 0, 0]),
                            "{screen:?} {pose:?} f={f} 越出中间动画区 ({x}, {y})"
                        );
                    }
                }
                // 校验 s×s 整数像素块边缘清晰（无半像素插值）：按 (ox_full, oy_full) 网格对齐后每块内颜色一致
                for gy in -1..27 {
                    for gx in -1..27 {
                        let px0 = ox_full + gx * s_i32;
                        let py0 = oy_full + gy * s_i32;
                        if px0 < 0 || py0 < 0 || px0 + s_i32 > fw as i32 || py0 + s_i32 > fh as i32
                        {
                            continue;
                        }
                        let c0 = *canvas.get_pixel(px0 as u32, py0 as u32);
                        for dy in 0..scale {
                            for dx in 0..scale {
                                assert_eq!(
                                    *canvas.get_pixel(px0 as u32 + dx, py0 as u32 + dy),
                                    c0,
                                    "{screen:?} {pose:?} f={f} 像素块 ({gx},{gy}) 内须纯色无插值"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

/// 改前（n188 之前）`GoggleBot` 半分辨率场景绘制参考实现，用于逐字节校验矮屏回退产物。
fn legacy_render_bot_for_test(scene: BotPose, frame: u8, w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::new(w.max(16), h.max(16));
    let l = Layout::new(&img);
    let f = i32::from(frame % FRAMES);
    for p in img.pixels_mut() {
        *p = Rgb([11, 15, 25]);
    }
    for i in 0..22 {
        let (x, y) = star_at(i, l.w, l.h);
        let c = if (i + i32::from(frame)) % 4 == 0 {
            Rgb([150, 190, 230])
        } else {
            Rgb([36, 48, 72])
        };
        put_px(&mut img, x, y, c);
    }
    let s = (l.avail() / 26).clamp(1, 4);
    let size = 26 * s;
    let ox = (l.w - size) / 2;
    let oy = l.top + (l.avail() - size) / 2;
    let floor = oy + size;
    for x in (ox + 4 * s)..(ox + 22 * s) {
        put_px(&mut img, x, floor, Rgb([24, 32, 50]));
        put_px(&mut img, x, floor + 1, Rgb([18, 24, 38]));
    }
    let right = ox + size + 3;
    match scene {
        BotPose::Listening => {
            let (ex, ey) = (ox + 24 * s, oy + 12 * s);
            for k in 0..=(f % 4) {
                let rad = 5 + k * 5;
                for dy in -rad..=rad {
                    let dx = ((rad * rad - dy * dy) as f32).sqrt() as i32;
                    if dy.abs() < rad * 3 / 4 {
                        put_px(
                            &mut img,
                            ex + dx,
                            ey + dy,
                            scale_rgb(MINT, 255 - k as u32 * 50),
                        );
                    }
                }
            }
        }
        BotPose::Thinking => {
            let bx = right.min(l.w - 30);
            let by = oy + 2 * s;
            disc(&mut img, bx - 4, by + 18, 1, DIM);
            disc(&mut img, bx, by + 13, 2, DIM);
            fill(&mut img, bx + 2, by, 24, 10, Rgb([28, 38, 58]));
            for d in 0..(f % 4) {
                fill(&mut img, bx + 6 + d * 6, by + 4, 2, 2, AMBER);
            }
        }
        BotPose::Talking => {
            let lens = [[10, 6, 8], [6, 10, 4], [8, 4, 10], [4, 8, 6]][f as usize];
            for (i, len) in lens.iter().enumerate() {
                let y = oy + 8 * s + i as i32 * 5;
                fill(&mut img, right, y, *len, 2, CYAN);
            }
        }
        BotPose::Happy => {
            for i in 0..6 {
                let (x, y) = star_at(i + 40, l.w, l.avail());
                sparkle(
                    &mut img,
                    x,
                    l.top + y,
                    (i + f) % 3 == 0,
                    if i % 2 == 0 { AMBER } else { PINK },
                );
            }
        }
        BotPose::Sad => {
            let cx = (ox - 18).max(10);
            let cy = oy + 6;
            disc(&mut img, cx, cy, 5, Rgb([60, 72, 96]));
            disc(&mut img, cx + 6, cy + 1, 4, Rgb([60, 72, 96]));
            disc(&mut img, cx - 6, cy + 2, 3, Rgb([60, 72, 96]));
            for k in 0..3 {
                let y = cy + 6 + (f * 4 + k * 7) % 20;
                fill(&mut img, cx - 4 + k * 4, y, 1, 3, Rgb([110, 170, 255]));
            }
        }
        BotPose::Surprised => {
            if f % 2 == 0 {
                draw_text_5x7(&mut img, right, oy + 2 * s, 3, "!", AMBER);
            }
        }
        BotPose::GogglesEngrave => {
            let px = right.min(l.w - 26);
            let py = floor - 8;
            fill(&mut img, px, py, 24, 6, Rgb([150, 108, 60]));
            fill(&mut img, px, py, 24, 1, Rgb([190, 140, 84]));
            let burn = 4 + f * 5;
            fill(&mut img, px + 2, py + 3, burn, 1, Rgb([60, 30, 14]));
            put_px(&mut img, px + 2 + burn, py + 3, AMBER);
        }
        BotPose::ApprovalWave => {
            border_in_band(
                &mut img,
                0,
                2,
                if f % 2 == 0 { AMBER } else { Rgb([90, 68, 20]) },
            );
        }
        BotPose::MusicGroove => {
            for k in 0..2 {
                let y = oy + size / 2 - ((f * 6 + k * 12) % 24);
                note(&mut img, (ox - 14).max(2), y, CYAN);
                note(&mut img, right, y + 6, PINK);
            }
        }
        BotPose::CelebrateDone => {
            for i in 0..16 {
                let (x, y0) = star_at(i + 80, l.w, l.h);
                let y = (y0 + f * 5).rem_euclid(l.h);
                let c = [AMBER, MINT, PINK, CYAN][(i % 4) as usize];
                fill(&mut img, x, y, 2, 1, c);
            }
        }
        BotPose::HaltedShield => {
            hazard_corners_in_band(&mut img, 0, 14, frame);
            border_in_band(
                &mut img,
                0,
                2,
                if f % 2 == 0 { RED } else { Rgb([90, 20, 18]) },
            );
        }
        BotPose::IdleBlink => {}
    }
    draw_goggle_bot(&mut img, ox, oy, s, scene, frame);
    img
}

/// 改前（n188 之前）`render_backdrop` 参考实现，用于逐字节校验矮屏回退产物。
fn legacy_render_backdrop_for_test(style: ScreenCardStyle, w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::new(w.max(16), h.max(16));
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let (wx, wy, ww, wh) = (iw / 4, ih / 4, iw / 2, ih / 2);
    match style {
        ScreenCardStyle::MossHud => {
            hud_background(&mut img, RED);
            for x in wx - 2..wx + ww + 2 {
                put_px(&mut img, x, wy - 2, Rgb([120, 36, 32]));
                put_px(&mut img, x, wy + wh + 1, Rgb([120, 36, 32]));
            }
            for y in wy - 2..wy + wh + 2 {
                put_px(&mut img, wx - 2, y, Rgb([120, 36, 32]));
                put_px(&mut img, wx + ww + 1, y, Rgb([120, 36, 32]));
            }
            for i in 0..6 {
                let y = wy + i * wh / 6 + 2;
                let c = if i < 4 { RED } else { DIM };
                fill(&mut img, wx - 10, y, 5, (wh / 6 - 3).max(1), c);
                fill(&mut img, wx + ww + 5, y, 5, (wh / 6 - 3).max(1), c);
            }
            centered_text(&mut img, iw / 2, wy - 11, 1, "MOSS LASER", RED);
        }
        ScreenCardStyle::GoggleBot => {
            for p in img.pixels_mut() {
                *p = Rgb([11, 15, 25]);
            }
            for i in 0..22 {
                let (x, y) = star_at(i, iw, ih);
                let c = if i % 4 == 0 {
                    Rgb([150, 190, 230])
                } else {
                    Rgb([36, 48, 72])
                };
                put_px(&mut img, x, y, c);
            }
            for x in wx - 2..wx + ww + 2 {
                put_px(&mut img, x, wy - 2, MINT);
                put_px(&mut img, x, wy + wh + 1, MINT);
            }
            for y in wy - 2..wy + wh + 2 {
                put_px(&mut img, wx - 2, y, MINT);
                put_px(&mut img, wx + ww + 1, y, MINT);
            }
            let s = ((wx - 6) / 26).clamp(1, 2);
            draw_goggle_bot(
                &mut img,
                (wx - 26 * s) / 2,
                ih / 2 - 13 * s,
                s,
                BotPose::GogglesEngrave,
                0,
            );
            centered_text(&mut img, iw / 2, wy - 11, 1, "MOSS BOT", MINT);
        }
    }
    img
}

#[test]
fn n188_short_screens_below_75_percent_bot_height_revert_byte_for_byte_to_pre_n188() {
    // 边界核对：96×80、160×80 为 26/52 = 50% < 75% 回退整屏；128×160 为 78/104 = 75% 保留裁剪
    assert!(!screen_uses_cropped_band((96, 80)));
    assert!(!screen_uses_cropped_band((160, 80)));
    assert!(screen_uses_cropped_band((128, 160)));

    for screen in [(96, 80), (160, 80)] {
        let logical = logical_size(screen);
        let (fw, fh) = (logical.0 * 2, logical.1 * 2);

        for default_style in [ScreenCardStyle::MossHud, ScreenCardStyle::GoggleBot] {
            let extras = build_screen_extras(default_style, screen).unwrap();

            // 1. 全部 24 个场景 GIF 尺寸均为整屏 (fw, fh)，且字节流与 n188 前完全相等
            for style in [ScreenCardStyle::MossHud, ScreenCardStyle::GoggleBot] {
                for scene in SCENES {
                    let file = format!("{}.gif", emotion_name(style, scene));
                    let entry = extras.entries.iter().find(|e| e.name == file).unwrap();
                    assert_eq!(
                        (entry.width, entry.height),
                        (fw as u16, fh as u16),
                        "{screen:?} {default_style:?} {file} 须为整屏尺寸"
                    );
                    let legacy_frames: Vec<RgbImage> = (0..FRAMES)
                        .map(|f| {
                            let half = match style {
                                ScreenCardStyle::MossHud => {
                                    legacy_render_hud_for_test(scene, f, logical.0, logical.1)
                                }
                                ScreenCardStyle::GoggleBot => {
                                    legacy_render_bot_for_test(scene, f, logical.0, logical.1)
                                }
                            };
                            upscale2(&half)
                        })
                        .collect();
                    let legacy_gif = encode_gif(&legacy_frames).unwrap();
                    assert_eq!(
                        entry.data, legacy_gif,
                        "{screen:?} {default_style:?} {file} 须与 n188 前产物逐字节一致"
                    );
                }
            }

            // 2. 背景图 moss_backdrop.raw 与 n188 前雕刻预览框产物逐字节相等
            let backdrop_entry = extras
                .entries
                .iter()
                .find(|e| e.name == BACKDROP_FILE)
                .unwrap();
            assert_eq!(
                (backdrop_entry.width, backdrop_entry.height),
                (fw as u16, fh as u16)
            );
            let legacy_backdrop_raw = rgb565_image(&upscale2(&legacy_render_backdrop_for_test(
                default_style,
                logical.0,
                logical.1,
            )));
            assert_eq!(
                backdrop_entry.data, legacy_backdrop_raw,
                "{screen:?} {default_style:?} moss_backdrop.raw 须与 n188 前产物逐字节一致"
            );
        }
    }
}

#[test]
fn goggle_bot_12_frame_silky_pack_encodes_90ms_three_stage_blink_and_distinct_frames() {
    let extras = build_screen_extras(ScreenCardStyle::GoggleBot, (320, 240)).unwrap();
    let bot_idle = extras
        .entries
        .iter()
        .find(|e| e.name == "bot_idle.gif")
        .unwrap();
    let idle_frames = decode_gif_frames_rgb(&bot_idle.data);
    assert_eq!(
        idle_frames.len(),
        12,
        "320×240 goggle_bot 待命场景须为 12 帧"
    );
    assert!(
        idle_frames.iter().all(|(_, ms)| *ms == 90),
        "每帧间隔须为 90ms (11.1fps)"
    );
    // 三段眨眼验证：只比较眼部像素（整帧比较会被每帧不同的星光闪烁与上下浮动带过，删掉眨眼也照样“不同”）。
    // 在纯黑画布上画睁眼 (f=0)、半阖眼睑 (f=5)、闭眼 (f=6)，按各帧上下浮动 dy 对齐后截取眼部 x 8..18、y 11..14
    let eyes = |frame: u8, dy: i32| -> Vec<u8> {
        const S: i32 = 4;
        let (ox, oy) = (8, 8);
        let mut img = image::RgbImage::new(26 * 4 + 16, 26 * 4 + 16);
        crate::goggle_bot::draw_goggle_bot_12(&mut img, ox, oy, S, BotPose::IdleBlink, frame);
        let by = oy + dy * S;
        let mut px = Vec::new();
        for y in (by + 11 * S)..(by + 14 * S) {
            for x in (ox + 8 * S)..(ox + 18 * S) {
                px.extend_from_slice(&img.get_pixel(x as u32, y as u32).0);
            }
        }
        px
    };
    let (open, half, shut) = (eyes(0, 0), eyes(5, 1), eyes(6, 1));
    assert_ne!(open, half, "半阖眼睑帧的眼部须与睁眼帧不同");
    assert_ne!(half, shut, "闭眼帧的眼部须与半阖帧不同");
    assert_ne!(open, shut, "闭眼帧的眼部须与睁眼帧不同");

    // 96×96 独立展示 GIF 同样升级为 12 帧 × 90ms
    let showcase = crate::goggle_bot::encode_goggle_bot_gif(BotPose::Talking).unwrap();
    let talk_frames = decode_gif_frames_rgb(&showcase);
    assert_eq!(talk_frames.len(), 12);
    assert!(talk_frames.iter().all(|(_, ms)| *ms == 90));
}

#[test]
fn largest_screens_fit_assets_partition_with_both_default_styles() {
    // 两种默认画风都会把 GoggleBot 12 帧场景一起打包；取已知最大的 480×480（2026-12-12 实测约 4.1 MB，
    // 480×320 / 360×360 约 2.4 MB），整包不得超过 8 MB 分区，否则大屏设备刷包会失败
    for size in [(480, 480)] {
        for style in [ScreenCardStyle::MossHud, ScreenCardStyle::GoggleBot] {
            let extras = build_screen_extras(style, size).unwrap();
            let package = build_package_with_screen(None, &WakeTarget::Default, Some(&extras))
                .unwrap_or_else(|e| panic!("{size:?} {style:?} 打包失败: {e}"));
            assert!(
                package.len() <= ASSETS_MAX_BYTES,
                "{size:?} {style:?} 整包 {} 字节超过 {ASSETS_MAX_BYTES}",
                package.len()
            );
        }
    }
}
