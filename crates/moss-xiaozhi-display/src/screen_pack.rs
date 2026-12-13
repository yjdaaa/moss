//! n70 小智全屏画风资源包（2026-11-08 用户决定：“显示整个屏幕，字体压在背景上，一直显示，不要几秒又换回官方”）。
//!
//! 核实自 `78/xiaozhi-esp32` 官方固件（`main/assets.cc`、`main/display/lcd_display.cc`）：
//! - 资源包 `index.json` 的 `emoji_collection` 每项 `{name, file}`，文件可为 GIF（`LvglRawImage::IsGif`，固件循环播放）；
//! - 表情控件 `emoji_box_` 在最底层、尺寸随图片、居中、背景透明，顶栏、状态字与对话字幕都画在它上面，
//!   所以一张屏幕大小的 GIF 会铺满全屏，固件自己的文字叠在上面；表情没有计时器，换下一个表情前一直显示；
//! - 固件在待命 / 连接 / 聆听时固定 `SetEmotion("neutral")`，说话时显示服务端 `llm` 消息里的表情名；
//!   找不到的表情名不改画面（`SetEmotion` 返回 false），所以没刷画风包的设备收到 `hud_listen` 之类的名字也不会花屏；
//! - `skin.{light,dark}.background_image` 是整屏背景（RGB565 + 28 字节 `lv_image_dsc_t` 头，与官方生成器
//!   `AssetsBuilder.convertImageToRgb565` 一致），在表情图未覆盖的区域（及表情被中央预览卡遮挡时）露出：
//!   顶部与底部各 `m` 行（至少 18% 字幕安全区高度）为与默认画风场景逐像素对齐的静止条带，中央为刀路预览卡四周外框；
//!   默认画风的 12 个场景 GIF 仅保留垂直居中的中间动画区（高度 = `屏高 - 2×m`），避免 GIF 换帧触发底部字幕区整屏重绘（n188）。
//!
//! 每个场景背景与装饰先按半分辨率（`320×240` 屏 → `160×120`）画像素画再 2 倍最近邻放大；
//! 小机器人本体在全分辨率画布上按能完整落入中间动画区（含上下跳动）的最大整数像素块倍数绘制（如 `320×240` 下 5 倍 = 130 px 高），边缘保持清晰不插值。
//! 两套画风都打进包里（`hud_*` / `bot_*`），在线切换画风不用重刷：默认画风用裁剪 GIF 配静止背景，非默认画风保留整屏 GIF 覆盖异色背景；
//! 固件固定显示的 `neutral`（待命画面）跟随刷包时选的画风。

use std::collections::BTreeMap;
use std::sync::OnceLock;

use image::codecs::gif::{GifEncoder, Repeat};
use image::{Delay, Frame, Rgb, RgbImage, Rgba, RgbaImage};
use serde_json::json;

use crate::goggle_bot::{
    BotPose, GOGGLE_BOT_FRAME_MS, GOGGLE_BOT_FRAMES, ScreenCardStyle, base64_encode,
    draw_goggle_bot, draw_goggle_bot_12,
};
use crate::render::{draw_moss_optical_eye, draw_text_5x7, put_px, text_width_px};
use crate::wake_pack::{AssetEntry, ScreenExtras};

/// 画风包版本前缀，记在设备偏好 `screen_pack` 里（`moss-screen-2:<style>:<16hex>`，n81 起内置 `noto-v1` 中文字库，n84 起附带内容指纹）。
pub const PACK_VERSION: &str = "moss-screen-2";
/// `MossHud` 与矮屏整屏回退画风的默认帧数与帧间隔（毫秒）。
pub const FRAMES: u8 = 4;
const FRAME_MS: u32 = 300;
const BACKDROP_FILE: &str = "moss_backdrop.raw";

/// 按画风与屏幕裁剪模式返回 `(帧数, 每帧毫秒)`：
/// - `GoggleBot` 在常规屏幕（`cropped_band = true`）下升级为 `12 帧 × 90 ms` 丝滑缓动；
/// - `MossHud` 及 `<75%` 矮屏回退（`96×80`、`160×80`）保持 `4 帧 × 300 ms` 原版产物。
pub const fn style_timing(style: ScreenCardStyle, cropped_band: bool) -> (u8, u32) {
    match (style, cropped_band) {
        (ScreenCardStyle::GoggleBot, true) => (GOGGLE_BOT_FRAMES, GOGGLE_BOT_FRAME_MS),
        _ => (FRAMES, FRAME_MS),
    }
}

/// 画风包里的 12 个场景（复用 [`BotPose`] 作场景名）。
pub const SCENES: [BotPose; 12] = [
    BotPose::IdleBlink,
    BotPose::Listening,
    BotPose::Thinking,
    BotPose::Talking,
    BotPose::Happy,
    BotPose::Sad,
    BotPose::Surprised,
    BotPose::GogglesEngrave,
    BotPose::ApprovalWave,
    BotPose::MusicGroove,
    BotPose::CelebrateDone,
    BotPose::HaltedShield,
];

/// 小智固件认识的 21 个标准表情名；包里把它们指向刷包画风的对应场景。
const STANDARD_EMOTIONS: [&str; 21] = [
    "neutral",
    "happy",
    "laughing",
    "funny",
    "sad",
    "angry",
    "crying",
    "loving",
    "embarrassed",
    "surprised",
    "shocked",
    "thinking",
    "winking",
    "cool",
    "relaxed",
    "delicious",
    "kissy",
    "confident",
    "sleepy",
    "silly",
    "confused",
];

pub fn style_prefix(style: ScreenCardStyle) -> &'static str {
    match style {
        ScreenCardStyle::MossHud => "hud",
        ScreenCardStyle::GoggleBot => "bot",
    }
}

/// 设备上的表情名，例如 `hud_listen`、`bot_engrave`。
pub fn emotion_name(style: ScreenCardStyle, scene: BotPose) -> String {
    format!("{}_{}", style_prefix(style), scene.slug())
}

/// 解析后的设备画风包标记（兼容旧版 `version:style` 与新版 `version:style:16hex`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedPackMarker<'a> {
    pub version: &'a str,
    pub style: &'a str,
    pub fingerprint: Option<&'a str>,
}

/// 设备已装画风包标记与当前期望标记的比对结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackMatchState {
    /// 未安装或无法识别的标记。
    None,
    /// 旧无字库版（`moss-screen-1`），需重刷补齐中文字库。
    FontOutdated,
    /// 当前大版本，但开机画风与当前设置不一致。
    StyleOutdated,
    /// 当前大版本且画风一致，但未带指纹或指纹不一致（底包、字库、屏幕规格或画面资源有更新）。
    AssetsOutdated,
    /// 版本前缀、画风与内容指纹完全一致。
    Installed,
}

pub fn parse_pack_marker(marker: &str) -> Option<ParsedPackMarker<'_>> {
    let mut parts = marker.trim().split(':');
    let version = parts.next()?.trim();
    let style = parts.next()?.trim();
    if version.is_empty() || style.is_empty() {
        return None;
    }
    let fingerprint = match parts.next() {
        None => None,
        Some(fp)
            if fp.len() == 16 && fp.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) =>
        {
            Some(fp)
        }
        Some(_) => return None,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(ParsedPackMarker {
        version,
        style,
        fingerprint,
    })
}

/// 计算画风全屏动图、整屏背景、表情映射与皮肤配色的 SHA-256 摘要（按画风 + 半分辨率画布缓存）。
pub fn extras_digest(style: ScreenCardStyle, screen: (u32, u32)) -> Result<[u8; 32], String> {
    use sha2::{Digest, Sha256};
    use std::collections::HashMap;
    use std::sync::Mutex;

    type Key = (&'static str, (u32, u32));
    static CACHE: OnceLock<Mutex<HashMap<Key, [u8; 32]>>> = OnceLock::new();
    let logical = logical_size(screen);
    let key = (style.as_str(), logical);
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(hit) = guard.get(&key)
    {
        return Ok(*hit);
    }
    let extras = build_screen_extras(style, (logical.0 * 2, logical.1 * 2))?;
    let mut hasher = Sha256::new();
    hasher.update(b"moss-screen-extras:v1\0");
    hasher.update(PACK_VERSION.as_bytes());
    hasher.update(b"\0");
    hasher.update(style.as_str().as_bytes());
    hasher.update(b"\0");
    hasher.update(logical.0.to_le_bytes());
    hasher.update(logical.1.to_le_bytes());
    let mut sorted: Vec<&AssetEntry> = extras.entries.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    hasher.update((sorted.len() as u32).to_le_bytes());
    for entry in sorted {
        hasher.update((entry.name.len() as u32).to_le_bytes());
        hasher.update(entry.name.as_bytes());
        hasher.update(entry.width.to_le_bytes());
        hasher.update(entry.height.to_le_bytes());
        hasher.update((entry.data.len() as u64).to_le_bytes());
        hasher.update(&entry.data);
    }
    hasher.update(b"emoji:");
    crate::wake_pack::hash_canonical_json(
        &mut hasher,
        &serde_json::Value::Array(extras.emoji_collection),
    );
    hasher.update(b"skin:");
    if let Some(skin) = &extras.skin {
        crate::wake_pack::hash_canonical_json(&mut hasher, skin);
    } else {
        hasher.update(b"none;");
    }
    let digest: [u8; 32] = hasher.finalize().into();
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 32 {
            guard.clear();
        }
        guard.insert(key, digest);
    }
    Ok(digest)
}

/// 计算画风/字库资源包 16 位十六进制内容指纹（覆盖全屏动图、背景、基础底包非唤醒词资源与实际字库）。
pub fn pack_fingerprint(
    style: ScreenCardStyle,
    screen: (u32, u32),
    fallback_font: Option<crate::glyph_font::FontProfile>,
    base_fp: crate::wake_pack::BasePackFingerprint,
) -> Result<String, String> {
    use sha2::{Digest, Sha256};

    let extras = extras_digest(style, screen)?;
    let mut hasher = Sha256::new();
    hasher.update(b"moss-screen-pack-fp:v1\0");
    hasher.update(extras);
    hasher.update(base_fp.digest);
    if base_fp.has_text_font {
        // 基础包自带 text_font 时打包不塞入兜底字库，重启后即使设备汇报新字号也不漂移指纹
        hasher.update(b"font:from_base\0");
    } else if let Some(profile) = fallback_font {
        hasher.update(b"font:fallback:");
        hasher.update(crate::glyph_font::font_profile_digest(profile));
    } else {
        hasher.update(b"font:none\0");
    }
    let digest: [u8; 32] = hasher.finalize().into();
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

/// 按设备屏幕规格、兜底字库与基础底包指纹生成完整标记（`moss-screen-2:<style>:<16hex>`）。
pub fn pack_marker_for(
    style: ScreenCardStyle,
    screen: (u32, u32),
    fallback_font: Option<crate::glyph_font::FontProfile>,
    base_fp: crate::wake_pack::BasePackFingerprint,
) -> Result<String, String> {
    let fp = pack_fingerprint(style, screen, fallback_font, base_fp)?;
    Ok(format!("{PACK_VERSION}:{}:{fp}", style.as_str()))
}

/// 默认规格（`320×240` + 内置 `20_4` 常用字库 + 无导入底包）的画风包标记。
pub fn pack_marker(style: ScreenCardStyle) -> String {
    pack_marker_for(
        style,
        (320, 240),
        Some(crate::glyph_font::PROFILES[2]),
        crate::wake_pack::fingerprint_base_pack(None),
    )
    .unwrap_or_else(|_| format!("{PACK_VERSION}:{}", style.as_str()))
}

/// 比对设备已装标记与当前期望标记，区分完全一致、换画风、底包/字库有更新与旧无字库版。
pub fn compare_pack_marker(installed: Option<&str>, expected_marker: &str) -> PackMatchState {
    let Some(inst) = installed.and_then(parse_pack_marker) else {
        return PackMatchState::None;
    };
    if inst.version == "moss-screen-1" {
        return PackMatchState::FontOutdated;
    }
    if inst.version != PACK_VERSION {
        return PackMatchState::None;
    }
    let Some(exp) = parse_pack_marker(expected_marker) else {
        return PackMatchState::AssetsOutdated;
    };
    if inst.style != exp.style {
        return PackMatchState::StyleOutdated;
    }
    if inst.fingerprint.is_some() && inst.fingerprint == exp.fingerprint {
        PackMatchState::Installed
    } else {
        PackMatchState::AssetsOutdated
    }
}

/// 设备偏好里的标记是否表示已装有本版画风包（`moss-screen-2`，含旧无指纹两段式标记与三段式指纹标记）。
pub fn marker_installed(marker: &str) -> bool {
    parse_pack_marker(marker).is_some_and(|p| p.version == PACK_VERSION)
}

/// 设备偏好里的标记是否已装有 MOSS 全屏场景动图（含旧版 `moss-screen-1`，在线等待补刷期间仍发全屏场景名）。
pub fn marker_supports_scenes(marker: &str) -> bool {
    parse_pack_marker(marker).is_some_and(|p| matches!(p.version, "moss-screen-1" | PACK_VERSION))
}

/// 标准表情名在包里指向哪个场景（固件待命固定 `neutral` → 待命画面）。
fn alias_scene(name: &str) -> BotPose {
    match name {
        "neutral" | "sleepy" | "relaxed" => BotPose::IdleBlink,
        "thinking" => BotPose::Thinking,
        "sad" | "crying" | "embarrassed" | "angry" => BotPose::Sad,
        "surprised" | "shocked" | "confused" => BotPose::Surprised,
        _ => BotPose::Happy,
    }
}

/// 说话时大模型给出的表情名换成哪个场景；没有明显情绪时显示“说话”。
pub fn speaking_scene(emotion: &str) -> BotPose {
    match emotion {
        "thinking" => BotPose::Thinking,
        "sad" | "crying" | "embarrassed" | "angry" => BotPose::Sad,
        "surprised" | "shocked" | "confused" => BotPose::Surprised,
        "happy" | "laughing" | "funny" | "loving" | "kissy" | "delicious" | "winking" | "cool"
        | "confident" | "silly" => BotPose::Happy,
        _ => BotPose::Talking,
    }
}

/// 半分辨率画布：屏幕宽高各一半（`320×240` → `160×120`）。
pub fn logical_size(screen: (u32, u32)) -> (u32, u32) {
    ((screen.0 / 2).clamp(48, 240), (screen.1 / 2).clamp(40, 240))
}

/// 半分辨率画布下顶部/底部静止条带高度（行数，n188）：至少覆盖 `Layout` 底部 18% 字幕安全区（向上取整）。
pub const fn static_band_margin_logical(logical_h: u32) -> u32 {
    let h = if logical_h < 16 { 16 } else { logical_h };
    (h * 18).div_ceil(100)
}

/// 全屏分辨率下顶部/底部静止条带高度（行数，`= static_band_margin_logical * 2`）。
pub fn static_band_margin_px(screen: (u32, u32)) -> u32 {
    let (_, lh) = logical_size(screen);
    static_band_margin_logical(lh) * 2
}

/// 改前（n188 之前）小机器人在全分辨率下的像素高度（`52 * clamp(avail / 26, 1, 4)`）。
fn legacy_goggle_bot_height_px(logical: (u32, u32)) -> u32 {
    let lh = logical.1.max(16) as i32;
    let avail = lh - (lh * 12 / 100) - (lh * 18 / 100);
    52 * (avail / 26).clamp(1, 4) as u32
}

/// 裁剪方案下小机器人在全分辨率中间动画区内的最大整数像素块倍数。
fn cropped_goggle_bot_scale(logical: (u32, u32)) -> u32 {
    let (lw, lh) = (logical.0.max(16), logical.1.max(16));
    let (fw, fh) = (lw * 2, lh * 2);
    let m = static_band_margin_logical(lh) * 2;
    let full_band_h = fh.saturating_sub(m * 2);
    (full_band_h.min(fw) / 28).max(1)
}

/// 该半分辨率画布是否启用中间动画区裁剪方案（n188）：
/// 若裁剪方案下小机器人高度不到改前（n188 前）的 75%（如 `96×80`、`160×80` 从 52 px 缩为 26 px），
/// 则两套画风都不裁剪，整屏 GIF 与背景图保持 n188 之前的原版产物。
pub fn logical_uses_cropped_band(logical: (u32, u32)) -> bool {
    let cropped_h = 26 * cropped_goggle_bot_scale(logical);
    let legacy_h = legacy_goggle_bot_height_px(logical);
    cropped_h * 4 >= legacy_h * 3
}

/// 该屏幕尺寸是否启用中间动画区裁剪方案（n188）。
pub fn screen_uses_cropped_band(screen: (u32, u32)) -> bool {
    logical_uses_cropped_band(logical_size(screen))
}

/// 全分辨率画布下小机器人实际整数像素块倍数（n188）：
/// 启用裁剪的尺寸取中间动画区最大整数倍数；回退整屏的矮屏保持 n188 前倍数（如 `96×80`、`160×80` 为 `2× = 52 px`）。
pub fn goggle_bot_full_scale(screen: (u32, u32)) -> u32 {
    let logical = logical_size(screen);
    if logical_uses_cropped_band(logical) {
        cropped_goggle_bot_scale(logical)
    } else {
        legacy_goggle_bot_height_px(logical) / 26
    }
}

const RED: Rgb<u8> = Rgb([255, 64, 54]);
const CYAN: Rgb<u8> = Rgb([0, 224, 255]);
const MINT: Rgb<u8> = Rgb([72, 250, 210]);
const AMBER: Rgb<u8> = Rgb([255, 190, 60]);
const WHITE: Rgb<u8> = Rgb([240, 246, 255]);
const DIM: Rgb<u8> = Rgb([40, 54, 76]);
const PINK: Rgb<u8> = Rgb([255, 108, 148]);

fn scale_rgb(c: Rgb<u8>, k: u32) -> Rgb<u8> {
    Rgb([
        (u32::from(c[0]) * k / 255) as u8,
        (u32::from(c[1]) * k / 255) as u8,
        (u32::from(c[2]) * k / 255) as u8,
    ])
}

fn fill(img: &mut RgbImage, x: i32, y: i32, w: i32, h: i32, c: Rgb<u8>) {
    for yy in y..y + h {
        for xx in x..x + w {
            put_px(img, xx, yy, c);
        }
    }
}

/// 圆环（`r` 为外半径，`t` 为粗细）；`step` > 1 时画成虚线。
fn ring(img: &mut RgbImage, cx: i32, cy: i32, r: i32, t: i32, step: i32, c: Rgb<u8>) {
    let inner = (r - t).max(0);
    for dy in -r..=r {
        for dx in -r..=r {
            let d2 = dx * dx + dy * dy;
            if d2 <= r * r && d2 > inner * inner && (step <= 1 || (dx + dy).rem_euclid(step) == 0) {
                put_px(img, cx + dx, cy + dy, c);
            }
        }
    }
}

fn disc(img: &mut RgbImage, cx: i32, cy: i32, r: i32, c: Rgb<u8>) {
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy <= r * r {
                put_px(img, cx + dx, cy + dy, c);
            }
        }
    }
}

fn line(img: &mut RgbImage, x0: i32, y0: i32, x1: i32, y1: i32, c: Rgb<u8>) {
    let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
    let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
    let (mut x, mut y, mut err) = (x0, y0, dx + dy);
    loop {
        put_px(img, x, y, c);
        if x == x1 && y == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            y += sy;
        }
    }
}

fn centered_text(img: &mut RgbImage, cx: i32, y: i32, scale: i32, text: &str, c: Rgb<u8>) {
    draw_text_5x7(img, cx - text_width_px(text, scale) / 2, y, scale, text, c);
}

/// 8 个方向的单位向量（×16），用于旋转的唱片指针、光芒。
const DIRS: [(i32, i32); 8] = [
    (16, 0),
    (11, 11),
    (0, 16),
    (-11, 11),
    (-16, 0),
    (-11, -11),
    (0, -16),
    (11, -11),
];

/// 文字安全区：顶部留给固件状态栏，底部留给对话字幕。
struct Layout {
    w: i32,
    h: i32,
    top: i32,
    bottom: i32,
}

impl Layout {
    fn new(img: &RgbImage) -> Self {
        let (w, h) = (img.width() as i32, img.height() as i32);
        Self {
            w,
            h,
            top: h * 12 / 100,
            bottom: h * 18 / 100,
        }
    }
    fn avail(&self) -> i32 {
        self.h - self.top - self.bottom
    }
    fn cx(&self) -> i32 {
        self.w / 2
    }
    fn cy(&self) -> i32 {
        self.top + self.avail() / 2
    }
}

fn corner_brackets(img: &mut RgbImage, len: i32, c: Rgb<u8>) {
    let (w, h) = (img.width() as i32, img.height() as i32);
    for i in 0..len {
        for (x, y) in [
            (2 + i, 2),
            (2, 2 + i),
            (w - 3 - i, 2),
            (w - 3, 2 + i),
            (2 + i, h - 3),
            (2, h - 3 - i),
            (w - 3 - i, h - 3),
            (w - 3, h - 3 - i),
        ] {
            put_px(img, x, y, c);
        }
    }
}

fn border_in_band(img: &mut RgbImage, margin_y: i32, t: i32, c: Rgb<u8>) {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let y0 = margin_y.clamp(0, h / 2);
    let bh = (h - y0 * 2).max(t * 2);
    fill(img, 0, y0, w, t, c);
    fill(img, 0, y0 + bh - t, w, t, c);
    fill(img, 0, y0, t, bh, c);
    fill(img, w - t, y0, t, bh, c);
}

fn hazard_corners_in_band(img: &mut RgbImage, margin_y: i32, size: i32, frame: u8) {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let y0 = margin_y.clamp(0, h / 2);
    let y1 = (h - 1 - y0).max(y0);
    let max_size = ((y1 - y0 + 1) / 2).max(1).min(size);
    let shift = i32::from(frame % 2) * 2;
    for y in 0..max_size {
        for x in 0..(max_size - y) {
            let c = if (x + y + shift) / 3 % 2 == 0 {
                AMBER
            } else {
                Rgb([30, 22, 10])
            };
            put_px(img, x, y0 + y, c);
            put_px(img, w - 1 - x, y0 + y, c);
            put_px(img, x, y1 - y, c);
            put_px(img, w - 1 - x, y1 - y, c);
        }
    }
}

fn hud_background(img: &mut RgbImage, accent: Rgb<u8>) {
    let (w, h) = (img.width() as i32, img.height() as i32);
    for p in img.pixels_mut() {
        *p = Rgb([7, 10, 16]);
    }
    for y in (4..h).step_by(8) {
        for x in (4..w).step_by(8) {
            put_px(img, x, y, Rgb([18, 26, 40]));
        }
    }
    corner_brackets(img, 10, accent);
}

/// 伪随机但固定的星点位置。
fn star_at(i: i32, w: i32, h: i32) -> (i32, i32) {
    let n = i as u32;
    let a = n.wrapping_mul(2_654_435_761).wrapping_add(17) >> 8;
    let b = n.wrapping_mul(1_597_334_677).wrapping_add(29) >> 8;
    ((a % w.max(1) as u32) as i32, (b % h.max(1) as u32) as i32)
}

fn bot_background_with_band(img: &mut RgbImage, frame: u8, margin_y: i32, total_frames: u8) {
    let (w, h) = (img.width() as i32, img.height() as i32);
    for p in img.pixels_mut() {
        *p = Rgb([11, 15, 25]);
    }
    let smooth12 = total_frames >= 12;
    for i in 0..22 {
        let (x, y) = star_at(i, w, h);
        // 上下静止条带固定按第 0 帧星点亮度绘制（与整屏背景逐像素一致），仅中间动画区柔和呼吸闪烁
        if y < margin_y || y >= h - margin_y {
            let c = if i % 4 == 0 {
                Rgb([150, 190, 230])
            } else {
                Rgb([36, 48, 72])
            };
            put_px(img, x, y, c);
        } else if smooth12 {
            // 12 帧多级星光呼吸，消除 4 帧硬跳闪烁
            const TWINKLE: [Rgb<u8>; 12] = [
                Rgb([150, 190, 230]),
                Rgb([118, 154, 196]),
                Rgb([78, 106, 146]),
                Rgb([46, 62, 92]),
                Rgb([36, 48, 72]),
                Rgb([36, 48, 72]),
                Rgb([46, 62, 92]),
                Rgb([78, 106, 146]),
                Rgb([118, 154, 196]),
                Rgb([164, 206, 244]),
                Rgb([132, 170, 212]),
                Rgb([86, 114, 154]),
            ];
            let idx = ((i * 3 + i32::from(frame)).rem_euclid(12)) as usize;
            put_px(img, x, y, TWINKLE[idx]);
        } else {
            let c = if (i + i32::from(frame)) % 4 == 0 {
                Rgb([150, 190, 230])
            } else {
                Rgb([36, 48, 72])
            };
            put_px(img, x, y, c);
        }
    }
}

fn restore_static_bands(img: &mut RgbImage, static_base: &RgbImage, margin_y: u32) {
    let (w, h) = img.dimensions();
    let m = margin_y.min(h / 2);
    for y in (0..m).chain(h.saturating_sub(m)..h) {
        for x in 0..w {
            img.put_pixel(x, y, *static_base.get_pixel(x, y));
        }
    }
}

/// 一个像素八分音符。
fn note(img: &mut RgbImage, x: i32, y: i32, c: Rgb<u8>) {
    fill(img, x, y + 3, 2, 2, c);
    fill(img, x + 1, y, 1, 3, c);
    put_px(img, x + 2, y, c);
    put_px(img, x + 3, y + 1, c);
}

/// 四角小星星。
fn sparkle(img: &mut RgbImage, x: i32, y: i32, big: bool, c: Rgb<u8>) {
    put_px(img, x, y, WHITE);
    for d in 1..=(if big { 2 } else { 1 }) {
        put_px(img, x + d, y, c);
        put_px(img, x - d, y, c);
        put_px(img, x, y + d, c);
        put_px(img, x, y - d, c);
    }
}

fn render_hud(img: &mut RgbImage, scene: BotPose, frame: u8) {
    let l = Layout::new(img);
    let use_crop = logical_uses_cropped_band(img.dimensions());
    let m_u32 = if use_crop {
        static_band_margin_logical(img.height())
    } else {
        0
    };
    let m = m_u32 as i32;
    let f = i32::from(frame % FRAMES);
    let (cx, cy) = (l.cx(), l.cy());
    let r = (l.avail() * 3 / 10).max(8);
    let accent = if use_crop {
        // 裁剪模式下四角装饰固定为 MOSS 红（与整屏静态背景一致）
        RED
    } else {
        match scene {
            BotPose::ApprovalWave => AMBER,
            BotPose::CelebrateDone | BotPose::Happy => MINT,
            BotPose::Sad => Rgb([80, 120, 220]),
            BotPose::Listening | BotPose::Surprised | BotPose::Talking => CYAN,
            _ => RED,
        }
    };
    hud_background(img, accent);
    let static_base = if use_crop { Some(img.clone()) } else { None };
    match scene {
        BotPose::IdleBlink => {
            let k = [170, 230, 255, 210][f as usize];
            draw_moss_optical_eye(img, cx, cy, r, scale_rgb(RED, k), RED);
            let span = (cx - r - 14).max(4);
            for x in 8..8 + span {
                put_px(img, x, cy, DIM);
                put_px(img, l.w - 1 - x, cy, DIM);
            }
            let dash = 8 + (f * span / 4);
            fill(img, dash, cy - 1, 4, 3, CYAN);
            fill(img, l.w - 4 - dash, cy - 1, 4, 3, CYAN);
        }
        BotPose::Listening => {
            draw_moss_optical_eye(img, cx, cy, r, RED, MINT);
            for k in 0..3 {
                let step = (f + k * 2) % 6;
                let rr = r + 4 + step * 4;
                let fade = 255 - step as u32 * 36;
                ring(img, cx, cy, rr, 1, 2, scale_rgb(MINT, fade));
            }
        }
        BotPose::Thinking => {
            draw_moss_optical_eye(img, cx, cy, r, scale_rgb(AMBER, 200), AMBER);
            let rr = r + 8;
            for seg in 0..12 {
                let active = (seg - f * 3).rem_euclid(12) < 3;
                let ang = seg as f32 * std::f32::consts::TAU / 12.0;
                let c = if active { AMBER } else { DIM };
                for t in 0..3 {
                    let rad = (rr + t) as f32;
                    for w in -1..=1 {
                        let a2 = ang + w as f32 * 0.07;
                        put_px(
                            img,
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
            draw_moss_optical_eye(img, cx, cy, r, scale_rgb(RED, k), CYAN);
            const HEIGHTS: [i32; 8] = [3, 7, 11, 6, 9, 4, 10, 5];
            for i in 0..5 {
                let hgt = HEIGHTS[((i + f) % 8) as usize] * l.avail() / 60;
                let x = cx + r + 6 + i * 5;
                fill(img, x, cy - hgt, 3, hgt * 2 + 1, CYAN);
                fill(img, l.w - 1 - x - 2, cy - hgt, 3, hgt * 2 + 1, CYAN);
            }
        }
        BotPose::Happy => {
            draw_moss_optical_eye(img, cx, cy, r, MINT, MINT);
            for k in 0..3 {
                let y = cy + r - ((f * 5 + k * 10) % (r * 2).max(10));
                for side in [cx - r - 14, cx + r + 10] {
                    line(img, side, y + 3, side + 2, y, MINT);
                    line(img, side + 2, y, side + 4, y + 3, MINT);
                }
            }
        }
        BotPose::Sad => {
            let blue = Rgb([70, 110, 210]);
            draw_moss_optical_eye(img, cx, cy, r, scale_rgb(blue, 180), blue);
            let (rain_y0, rain_span) = if use_crop {
                (m, (l.h - m * 2 - 4).max(1))
            } else {
                (l.top, l.avail().max(1))
            };
            for col in 0..8 {
                let x = 10 + col * (l.w - 20) / 7;
                if (x - cx).abs() <= r + 2 {
                    continue;
                }
                let y = rain_y0 + (f * 6 + col * 13) % rain_span;
                fill(img, x, y, 1, 4, scale_rgb(blue, 200));
            }
        }
        BotPose::Surprised => {
            draw_moss_optical_eye(img, cx, cy, r, WHITE, CYAN);
            ring(
                img,
                cx,
                cy,
                r + 4 + f * 3,
                1,
                1,
                scale_rgb(WHITE, 255 - f as u32 * 50),
            );
            if f % 2 == 0 {
                draw_text_5x7(img, cx - r - 18, cy - 10, 3, "!", WHITE);
                draw_text_5x7(img, cx + r + 6, cy - 10, 3, "!", WHITE);
            }
        }
        BotPose::GogglesEngrave => {
            for x in (6..l.w - 6).step_by(2) {
                put_px(img, x, cy, Rgb([90, 30, 30]));
            }
            let (vy0, vy1) = if use_crop {
                (m, l.h - m)
            } else {
                (l.top, l.h - l.bottom)
            };
            for y in (vy0..vy1).step_by(2) {
                put_px(img, cx, y, Rgb([90, 30, 30]));
            }
            draw_moss_optical_eye(img, cx, cy, r, RED, RED);
            for i in 0..6 {
                let (dx, dy) = DIRS[((i + f) % 8) as usize];
                let rad = r + 4 + (i * 3 + f * 2) % 8;
                put_px(img, cx + dx * rad / 16, cy + dy * rad / 16, AMBER);
            }
            draw_text_5x7(img, 8, vy0 + 2, 1, "LASER ON", RED);
        }
        BotPose::ApprovalWave => {
            border_in_band(
                img,
                m,
                2,
                if f % 2 == 0 {
                    AMBER
                } else {
                    Rgb([110, 80, 20])
                },
            );
            draw_moss_optical_eye(img, cx, cy, r, AMBER, AMBER);
            let label_y = if use_crop {
                (cy + r + 4).min(l.h - m - 8).max(m + 2)
            } else {
                cy + r + 4
            };
            centered_text(img, cx, label_y, 1, "WAIT PC AUTH", AMBER);
        }
        BotPose::MusicGroove => {
            disc(img, cx, cy, r, Rgb([18, 18, 26]));
            for g in [r - 3, r - 7, r - 11] {
                if g > r / 3 {
                    ring(img, cx, cy, g, 1, 1, Rgb([42, 42, 58]));
                }
            }
            let (dx, dy) = DIRS[(f * 2 % 8) as usize];
            line(
                img,
                cx,
                cy,
                cx + dx * r / 16,
                cy + dy * r / 16,
                Rgb([130, 130, 150]),
            );
            disc(img, cx, cy, r / 3, RED);
            disc(img, cx, cy, 1, Rgb([10, 10, 14]));
            for k in 0..2 {
                let y = cy + 10 - ((f * 6 + k * 14) % 28);
                note(img, cx - r - 14, y, CYAN);
                note(img, cx + r + 8, y + 7, PINK);
            }
        }
        BotPose::CelebrateDone => {
            draw_moss_optical_eye(img, cx, cy, r, MINT, MINT);
            for (i, (dx, dy)) in DIRS.iter().enumerate() {
                if (i as i32 + f) % 2 == 0 {
                    line(
                        img,
                        cx + dx * (r + 3) / 16,
                        cy + dy * (r + 3) / 16,
                        cx + dx * (r + 11) / 16,
                        cy + dy * (r + 11) / 16,
                        if i % 4 == 0 { AMBER } else { MINT },
                    );
                }
            }
            let done_y = if use_crop {
                (cy + r + 10).min(l.h - m - 8).max(m + 2)
            } else {
                cy + r + 13
            };
            centered_text(img, cx, done_y, 1, "DONE", MINT);
        }
        BotPose::HaltedShield => {
            hazard_corners_in_band(img, m, 14, frame);
            border_in_band(img, m, 2, if f % 2 == 0 { RED } else { Rgb([90, 20, 18]) });
            draw_moss_optical_eye(img, cx, cy, r, RED, RED);
            let label_y = if use_crop {
                (cy + r + 4).min(l.h - m - 8).max(m + 2)
            } else {
                cy + r + 4
            };
            centered_text(img, cx, label_y, 1, "HALT", RED);
        }
    }
    if let Some(base) = &static_base {
        restore_static_bands(img, base, m_u32);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_bot_decorations(
    img: &mut RgbImage,
    scene: BotPose,
    frame: u8,
    ox: i32,
    oy: i32,
    size: i32,
    s_full: i32,
    use_crop: bool,
) -> Option<RgbImage> {
    let l = Layout::new(img);
    let m_u32 = if use_crop {
        static_band_margin_logical(img.height())
    } else {
        0
    };
    let m = m_u32 as i32;
    let band_h = (l.h - m * 2).max(16);
    let (total_frames, _) = style_timing(ScreenCardStyle::GoggleBot, use_crop);
    let f = i32::from(frame % total_frames);
    let static_base = if use_crop {
        let mut base = RgbImage::new(img.width(), img.height());
        bot_background_with_band(&mut base, 0, m, total_frames);
        Some(base)
    } else {
        None
    };
    bot_background_with_band(img, frame % total_frames, m, total_frames);
    // 脚下投影（半分辨率下 1 单位对应全屏 2 px，4..22 格折算为 2*s_full..11*s_full）
    let floor = if use_crop {
        (oy + size).min(l.h - m - 2)
    } else {
        oy + size
    };
    for x in (ox + 2 * s_full)..(ox + 11 * s_full) {
        put_px(img, x, floor, Rgb([24, 32, 50]));
        put_px(img, x, floor + 1, Rgb([18, 24, 38]));
    }
    let right = ox + size + 3;
    if !use_crop {
        // 矮屏整屏回退：保持 n188 前 4 帧装饰逐像素一致
        match scene {
            BotPose::Listening => {
                let (ex, ey) = (ox + 12 * s_full, oy + 6 * s_full);
                for k in 0..=(f % 4) {
                    let rad = 5 + k * 5;
                    for dy in -rad..=rad {
                        let dx = ((rad * rad - dy * dy) as f32).sqrt() as i32;
                        if dy.abs() < rad * 3 / 4 {
                            put_px(img, ex + dx, ey + dy, scale_rgb(MINT, 255 - k as u32 * 50));
                        }
                    }
                }
            }
            BotPose::Thinking => {
                let bx = right.min(l.w - 30);
                let by = oy + s_full;
                disc(img, bx - 4, by + 18, 1, DIM);
                disc(img, bx, by + 13, 2, DIM);
                fill(img, bx + 2, by, 24, 10, Rgb([28, 38, 58]));
                for d in 0..(f % 4) {
                    fill(img, bx + 6 + d * 6, by + 4, 2, 2, AMBER);
                }
            }
            BotPose::Talking => {
                let lens = [[10, 6, 8], [6, 10, 4], [8, 4, 10], [4, 8, 6]][(f % 4) as usize];
                for (i, len) in lens.iter().enumerate() {
                    let y = oy + 4 * s_full + i as i32 * 5;
                    fill(img, right, y, *len, 2, CYAN);
                }
            }
            BotPose::Happy => {
                for i in 0..6 {
                    let (x, y) = star_at(i + 40, l.w, l.avail());
                    sparkle(
                        img,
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
                disc(img, cx, cy, 5, Rgb([60, 72, 96]));
                disc(img, cx + 6, cy + 1, 4, Rgb([60, 72, 96]));
                disc(img, cx - 6, cy + 2, 3, Rgb([60, 72, 96]));
                for k in 0..3 {
                    let y = cy + 6 + (f * 4 + k * 7) % 20;
                    fill(img, cx - 4 + k * 4, y, 1, 3, Rgb([110, 170, 255]));
                }
            }
            BotPose::Surprised => {
                if f % 2 == 0 {
                    draw_text_5x7(img, right, oy + s_full, 3, "!", AMBER);
                }
            }
            BotPose::GogglesEngrave => {
                let px = right.min(l.w - 26);
                let py = floor - 8;
                fill(img, px, py, 24, 6, Rgb([150, 108, 60]));
                fill(img, px, py, 24, 1, Rgb([190, 140, 84]));
                let burn = 4 + f * 5;
                fill(img, px + 2, py + 3, burn, 1, Rgb([60, 30, 14]));
                put_px(img, px + 2 + burn, py + 3, AMBER);
            }
            BotPose::ApprovalWave => {
                border_in_band(
                    img,
                    0,
                    2,
                    if f % 2 == 0 { AMBER } else { Rgb([90, 68, 20]) },
                );
            }
            BotPose::MusicGroove => {
                for k in 0..2 {
                    let y = oy + size / 2 - ((f * 6 + k * 12) % 24);
                    note(img, (ox - 14).max(2), y, CYAN);
                    note(img, right, y + 6, PINK);
                }
            }
            BotPose::CelebrateDone => {
                for i in 0..16 {
                    let (x, y0) = star_at(i + 80, l.w, l.h);
                    let y = (y0 + f * 5).rem_euclid(l.h);
                    let c = [AMBER, MINT, PINK, CYAN][(i % 4) as usize];
                    fill(img, x, y, 2, 1, c);
                }
            }
            BotPose::HaltedShield => {
                hazard_corners_in_band(img, 0, 14, frame);
                border_in_band(img, 0, 2, if f % 2 == 0 { RED } else { Rgb([90, 20, 18]) });
            }
            BotPose::IdleBlink => {}
        }
        return None;
    }

    // 12 帧丝滑精修版（常规彩屏与语音中心预览）：连续扩散波纹、12 拍声波条与平滑飘落特效
    match scene {
        BotPose::Listening => {
            let (ex, ey) = (ox + 12 * s_full, oy + 6 * s_full);
            for k in 0..3 {
                let phase = (f + k * 4) % 12;
                let rad = 4 + phase * 2;
                let fade = (255 - phase as u32 * 18).max(40);
                for dy in -rad..=rad {
                    let dx = ((rad * rad - dy * dy) as f32).sqrt() as i32;
                    if dy.abs() < rad * 3 / 4 {
                        put_px(img, ex + dx, ey + dy, scale_rgb(MINT, fade));
                    }
                }
            }
        }
        BotPose::Thinking => {
            let bx = right.min(l.w - 30);
            let by = (oy + s_full).max(m);
            if f >= 1 {
                disc(img, bx - 4, by + 18, 1, scale_rgb(CYAN, 150));
            }
            if f >= 2 {
                disc(img, bx, by + 13, 2, scale_rgb(CYAN, 190));
            }
            fill(img, bx + 2, by, 24, 10, Rgb([28, 38, 58]));
            for d in 0..3 {
                let lit = ((f - d * 3).rem_euclid(12)) < 7;
                let c = if lit { AMBER } else { Rgb([68, 58, 36]) };
                fill(img, bx + 6 + d * 6, by + 4, 2, 2, c);
            }
        }
        BotPose::Talking => {
            const BARS_12: [[i32; 3]; 12] = [
                [4, 7, 5],
                [7, 10, 6],
                [10, 12, 8],
                [11, 8, 11],
                [8, 5, 9],
                [5, 9, 6],
                [9, 12, 10],
                [12, 9, 7],
                [7, 6, 11],
                [5, 10, 8],
                [8, 11, 5],
                [6, 8, 4],
            ];
            for (i, len) in BARS_12[f as usize].iter().enumerate() {
                let y = oy + 4 * s_full + i as i32 * 5;
                fill(img, right, y, *len, 2, if i == 1 { MINT } else { CYAN });
            }
        }
        BotPose::Happy => {
            let (sparkle_y0, sparkle_span) = (m + 2, (band_h - 4).max(1));
            for i in 0..6 {
                let (x, y) = star_at(i + 40, l.w, sparkle_span);
                let phase = (i * 2 + f) % 6;
                if phase < 4 {
                    sparkle(
                        img,
                        x,
                        sparkle_y0 + y,
                        phase == 1 || phase == 2,
                        if i % 2 == 0 { AMBER } else { PINK },
                    );
                }
            }
        }
        BotPose::Sad => {
            let cx = (ox - 18).max(10);
            let cy = (oy + 6).max(m + 5);
            disc(img, cx, cy, 5, Rgb([60, 72, 96]));
            disc(img, cx + 6, cy + 1, 4, Rgb([60, 72, 96]));
            disc(img, cx - 6, cy + 2, 3, Rgb([60, 72, 96]));
            for k in 0..3 {
                let y = cy + 6 + (f * 2 + k * 7) % 20;
                fill(img, cx - 4 + k * 4, y, 1, 3, Rgb([110, 170, 255]));
            }
        }
        BotPose::Surprised => {
            const PULSE: [u32; 12] = [255, 240, 200, 150, 190, 240, 255, 230, 180, 140, 185, 235];
            let y = (oy + s_full).max(m + 1);
            draw_text_5x7(img, right, y, 3, "!", scale_rgb(AMBER, PULSE[f as usize]));
        }
        BotPose::GogglesEngrave => {
            let px = right.min(l.w - 26);
            let py = (floor - 8).max(m);
            fill(img, px, py, 24, 6, Rgb([150, 108, 60]));
            fill(img, px, py, 24, 1, Rgb([190, 140, 84]));
            let burn = 2 + (f * 17) / 11;
            fill(img, px + 2, py + 3, burn, 1, Rgb([60, 30, 14]));
            put_px(
                img,
                px + 2 + burn,
                py + 3,
                if f % 2 == 0 { WHITE } else { AMBER },
            );
        }
        BotPose::ApprovalWave => {
            const PULSE: [u32; 12] = [255, 230, 195, 155, 125, 110, 125, 155, 195, 230, 250, 255];
            border_in_band(img, m, 2, scale_rgb(AMBER, PULSE[f as usize]));
        }
        BotPose::MusicGroove => {
            for k in 0..2 {
                let y = oy + size / 2 - ((f * 2 + k * 12) % 24);
                note(img, (ox - 14).max(2), y, CYAN);
                note(img, right, y + 6, PINK);
            }
        }
        BotPose::CelebrateDone => {
            let (conf_y0, conf_span) = (m, band_h);
            for i in 0..16 {
                let (x, y0) = star_at(i + 80, l.w, conf_span);
                let y = conf_y0 + (y0 + f * 2).rem_euclid(conf_span);
                let c = [AMBER, MINT, PINK, CYAN][(i % 4) as usize];
                fill(img, x, y, 2, 1, c);
            }
        }
        BotPose::HaltedShield => {
            hazard_corners_in_band(img, m, 14, (frame / 3) % 2);
            const PULSE: [u32; 12] = [255, 225, 185, 140, 105, 140, 185, 225, 255, 220, 165, 210];
            border_in_band(img, m, 2, scale_rgb(RED, PULSE[f as usize]));
        }
        BotPose::IdleBlink => {}
    }
    if let Some(base) = &static_base {
        restore_static_bands(img, base, m_u32);
    }
    static_base
}

fn render_bot(img: &mut RgbImage, scene: BotPose, frame: u8) {
    let use_crop = logical_uses_cropped_band(img.dimensions());
    if !use_crop {
        let l = Layout::new(img);
        let s = (l.avail() / 26).clamp(1, 4);
        let size = 26 * s;
        let ox = (l.w - size) / 2;
        let oy = l.top + (l.avail() - size) / 2;
        render_bot_decorations(img, scene, frame, ox, oy, size, s * 2, false);
        draw_goggle_bot(img, ox, oy, s, scene, frame);
        return;
    }
    let m_u32 = static_band_margin_logical(img.height());
    let m = m_u32 as i32;
    let band_h = (img.height() as i32 - m * 2).max(16);
    let s = (band_h.min(img.width() as i32) / 28).clamp(1, 4);
    let size = 26 * s;
    let ox = (img.width() as i32 - size) / 2;
    let oy = m + (band_h - size) / 2;
    let static_base = render_bot_decorations(img, scene, frame, ox, oy, size, s * 2, true);
    draw_goggle_bot_12(img, ox, oy, s, scene, frame);
    if let Some(base) = &static_base {
        restore_static_bands(img, base, m_u32);
    }
}

/// 画一帧半分辨率场景。
pub fn render_scene(style: ScreenCardStyle, scene: BotPose, frame: u8, w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::new(w.max(16), h.max(16));
    match style {
        ScreenCardStyle::MossHud => render_hud(&mut img, scene, frame),
        ScreenCardStyle::GoggleBot => render_bot(&mut img, scene, frame),
    }
    img
}

/// 画一帧全分辨率场景：启用裁剪方案的尺寸下背景、星点与装饰按半分辨率画后 2 倍最近邻放大，
/// `GoggleBot` 本体直接在全分辨率画布上按中间动画区最大整数像素块倍数绘制；
/// 矮屏回退尺寸直接对原版半分辨率场景做 2 倍最近邻放大（n188）。
pub fn render_scene_full(
    style: ScreenCardStyle,
    scene: BotPose,
    frame: u8,
    logical: (u32, u32),
) -> RgbImage {
    let (lw, lh) = (logical.0.max(16), logical.1.max(16));
    if !logical_uses_cropped_band((lw, lh)) || style == ScreenCardStyle::MossHud {
        return upscale2(&render_scene(style, scene, frame, lw, lh));
    }
    let (fw, fh) = (lw * 2, lh * 2);
    let m_log = static_band_margin_logical(lh);
    let m_full = m_log * 2;
    let full_band_h = fh.saturating_sub(m_full * 2);
    let s_full = cropped_goggle_bot_scale((lw, lh)) as i32;
    let size_full = 26 * s_full;
    let ox_full = (fw as i32 - size_full) / 2;
    let oy_full = m_full as i32 + (full_band_h as i32 - size_full) / 2;

    let mut half_img = RgbImage::new(lw, lh);
    let static_half = render_bot_decorations(
        &mut half_img,
        scene,
        frame,
        ox_full / 2,
        oy_full / 2,
        13 * s_full,
        s_full,
        true,
    );
    let mut full_img = upscale2(&half_img);
    draw_goggle_bot_12(&mut full_img, ox_full, oy_full, s_full, scene, frame);
    if full_band_h < 28
        && let Some(base) = &static_half
    {
        restore_static_bands(&mut full_img, &upscale2(base), m_full);
    }
    full_img
}

/// 2 倍最近邻放大（像素画放大后边缘仍清楚）。
pub fn upscale2(img: &RgbImage) -> RgbImage {
    let (w, h) = img.dimensions();
    RgbImage::from_fn(w * 2, h * 2, |x, y| *img.get_pixel(x / 2, y / 2))
}

fn encode_gif_with_delay(frames: &[RgbImage], delay_ms: u32) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(16 * 1024);
    {
        let mut encoder = GifEncoder::new_with_speed(&mut out, 10);
        encoder
            .set_repeat(Repeat::Infinite)
            .map_err(|e| format!("设置画风 GIF 循环失败：{e}"))?;
        for rgb in frames {
            let rgba = RgbaImage::from_fn(rgb.width(), rgb.height(), |x, y| {
                let p = rgb.get_pixel(x, y);
                Rgba([p[0], p[1], p[2], 255])
            });
            encoder
                .encode_frame(Frame::from_parts(
                    rgba,
                    0,
                    0,
                    Delay::from_numer_denom_ms(delay_ms, 1),
                ))
                .map_err(|e| format!("编码画风 GIF 帧失败：{e}"))?;
        }
    }
    Ok(out)
}

#[cfg(test)]
fn encode_gif(frames: &[RgbImage]) -> Result<Vec<u8>, String> {
    encode_gif_with_delay(frames, FRAME_MS)
}

/// 裁出半分辨率画布垂直居中的中间动画区（去掉顶部与底部各 `static_band_margin_logical(h)` 行，n188）。
pub fn crop_middle_band(img: &RgbImage) -> RgbImage {
    let (w, h) = img.dimensions();
    let m = static_band_margin_logical(h);
    let band_h = h.saturating_sub(m * 2).max(1);
    RgbImage::from_fn(w, band_h, |x, y| *img.get_pixel(x, m + y))
}

/// 裁出全分辨率画布垂直居中的中间动画区（去掉顶部与底部各 `margin_px` 行，n188）。
pub fn crop_middle_band_full(img: &RgbImage, margin_px: u32) -> RgbImage {
    let (w, h) = img.dimensions();
    let m = margin_px.min(h / 2);
    let band_h = h.saturating_sub(m * 2).max(1);
    RgbImage::from_fn(w, band_h, |x, y| *img.get_pixel(x, m + y))
}

/// 一个场景的循环 GIF：`full` 为真时为全分辨率整屏图，否则是半分辨率预览（语音中心展示）。
pub fn scene_gif(
    style: ScreenCardStyle,
    scene: BotPose,
    logical: (u32, u32),
    full: bool,
) -> Result<Vec<u8>, String> {
    let (frame_count, delay_ms) = style_timing(style, logical_uses_cropped_band(logical));
    let frames: Vec<RgbImage> = (0..frame_count)
        .map(|f| {
            if full {
                render_scene_full(style, scene, f, logical)
            } else {
                render_scene(style, scene, f, logical.0, logical.1)
            }
        })
        .collect();
    encode_gif_with_delay(&frames, delay_ms)
}

/// 刷入设备画风包的裁剪版全屏宽场景 GIF（n188）：只保留垂直居中的中间动画区（高度 = `屏高 - 2×m`），
/// 固件居中摆放后上下各露出 `m` 行静态 `background_image`，底部字幕滚动不再被 GIF 换帧重绘打断。
pub fn cropped_scene_gif(
    style: ScreenCardStyle,
    scene: BotPose,
    logical: (u32, u32),
) -> Result<Vec<u8>, String> {
    let (frame_count, delay_ms) = style_timing(style, logical_uses_cropped_band(logical));
    let m_full = static_band_margin_logical(logical.1) * 2;
    let frames: Vec<RgbImage> = (0..frame_count)
        .map(|f| crop_middle_band_full(&render_scene_full(style, scene, f, logical), m_full))
        .collect();
    encode_gif_with_delay(&frames, delay_ms)
}

/// 雕刻时刀路预览卡（屏幕中央半屏）四周的全屏框，半分辨率画。
/// 启用裁剪的尺寸顶部与底部各 `static_band_margin_logical(h)` 行与同画风场景裁掉的静止条带逐像素一致；
/// 矮屏回退尺寸保持 n188 之前的原版雕刻预览外框（n188）。
pub fn render_backdrop(style: ScreenCardStyle, w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::new(w.max(16), h.max(16));
    let use_crop = logical_uses_cropped_band(img.dimensions());
    let m_u32 = if use_crop {
        static_band_margin_logical(img.height())
    } else {
        0
    };
    let m = m_u32 as i32;
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let (wx, wy, ww, wh) = (iw / 4, ih / 4, iw / 2, ih / 2);
    match style {
        ScreenCardStyle::MossHud => {
            hud_background(&mut img, RED);
            let static_base = if use_crop { Some(img.clone()) } else { None };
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
            if use_crop {
                if wy - 9 >= m {
                    centered_text(&mut img, iw / 2, wy - 9, 1, "MOSS LASER", RED);
                }
                if let Some(base) = &static_base {
                    restore_static_bands(&mut img, base, m_u32);
                }
            } else {
                centered_text(&mut img, iw / 2, wy - 11, 1, "MOSS LASER", RED);
            }
        }
        ScreenCardStyle::GoggleBot => {
            let (total_frames, _) = style_timing(ScreenCardStyle::GoggleBot, use_crop);
            bot_background_with_band(&mut img, 0, m, total_frames);
            let static_base = if use_crop { Some(img.clone()) } else { None };
            for x in wx - 2..wx + ww + 2 {
                put_px(&mut img, x, wy - 2, MINT);
                put_px(&mut img, x, wy + wh + 1, MINT);
            }
            for y in wy - 2..wy + wh + 2 {
                put_px(&mut img, wx - 2, y, MINT);
                put_px(&mut img, wx + ww + 1, y, MINT);
            }
            let s = ((wx - 6) / 26).clamp(1, 2);
            if !use_crop || (ih / 2 - 13 * s >= m && ih / 2 + 13 * s <= ih - m) {
                if use_crop {
                    draw_goggle_bot_12(
                        &mut img,
                        (wx - 26 * s) / 2,
                        ih / 2 - 13 * s,
                        s,
                        BotPose::GogglesEngrave,
                        0,
                    );
                } else {
                    draw_goggle_bot(
                        &mut img,
                        (wx - 26 * s) / 2,
                        ih / 2 - 13 * s,
                        s,
                        BotPose::GogglesEngrave,
                        0,
                    );
                }
            }
            if use_crop {
                if wy - 9 >= m {
                    centered_text(&mut img, iw / 2, wy - 9, 1, "MOSS BOT", MINT);
                }
                if let Some(base) = &static_base {
                    restore_static_bands(&mut img, base, m_u32);
                }
            } else {
                centered_text(&mut img, iw / 2, wy - 11, 1, "MOSS BOT", MINT);
            }
        }
    }
    img
}

/// 转成官方生成器同款 RGB565 背景图（28 字节 `lv_image_dsc_t` 头 + 小端像素）。
pub fn rgb565_image(img: &RgbImage) -> Vec<u8> {
    const LV_IMAGE_HEADER_MAGIC: u32 = 0x19;
    const LV_COLOR_FORMAT_RGB565: u32 = 0x12;
    let (w, h) = img.dimensions();
    let stride = w * 2;
    let data_len = (stride * h) as usize;
    let mut out = Vec::with_capacity(28 + data_len);
    out.extend_from_slice(&((LV_COLOR_FORMAT_RGB565 << 8) | LV_IMAGE_HEADER_MAGIC).to_le_bytes());
    out.extend_from_slice(&((h << 16) | w).to_le_bytes());
    out.extend_from_slice(&stride.to_le_bytes());
    out.extend_from_slice(&(data_len as u32).to_le_bytes());
    out.extend_from_slice(&28u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for p in img.pixels() {
        let v = (u16::from(p[0] >> 3) << 11) | (u16::from(p[1] >> 2) << 5) | u16::from(p[2] >> 3);
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// 生成写进资源包的全屏画风：启用裁剪的尺寸默认画风 12 个场景为居中裁剪 GIF（配静态整屏背景上下条带），
/// 非默认画风 12 个场景保留整屏 GIF（在线免重刷切换画风时完整盖住默认画风背景）；
/// 裁剪后小机器人不足原版 75% 高度的矮屏（如 `96×80`、`160×80`）两套画风均回退整屏原版产物。
pub fn build_screen_extras(
    default_style: ScreenCardStyle,
    screen: (u32, u32),
) -> Result<ScreenExtras, String> {
    let logical = logical_size(screen);
    let use_crop = logical_uses_cropped_band(logical);
    let (fw, fh) = (logical.0 * 2, logical.1 * 2);
    let m = static_band_margin_logical(logical.1) * 2;
    let cropped_fh = fh.saturating_sub(m * 2).max(2);
    let mut extras = ScreenExtras::default();
    for style in [ScreenCardStyle::MossHud, ScreenCardStyle::GoggleBot] {
        let cropped = use_crop && style == default_style;
        let gif_h = if cropped { cropped_fh } else { fh };
        for scene in SCENES {
            let name = emotion_name(style, scene);
            let file = format!("{name}.gif");
            let data = if cropped {
                cropped_scene_gif(style, scene, logical)?
            } else {
                scene_gif(style, scene, logical, true)?
            };
            extras.entries.push(AssetEntry {
                name: file.clone(),
                data,
                width: fw as u16,
                height: gif_h as u16,
            });
            extras
                .emoji_collection
                .push(json!({ "name": name, "file": file }));
        }
    }
    for name in STANDARD_EMOTIONS {
        let file = format!("{}.gif", emotion_name(default_style, alias_scene(name)));
        extras
            .emoji_collection
            .push(json!({ "name": name, "file": file }));
    }
    let backdrop = upscale2(&render_backdrop(default_style, logical.0, logical.1));
    extras.entries.push(AssetEntry {
        name: BACKDROP_FILE.into(),
        data: rgb565_image(&backdrop),
        width: fw as u16,
        height: fh as u16,
    });
    let (text, bg) = match default_style {
        ScreenCardStyle::MossHud => ("#D8E6F5", "#070A10"),
        ScreenCardStyle::GoggleBot => ("#E6F2FF", "#0B0F19"),
    };
    let theme =
        json!({ "text_color": text, "background_color": bg, "background_image": BACKDROP_FILE });
    extras.skin = Some(json!({ "light": theme.clone(), "dark": theme }));
    extras.fallback_font = Some(crate::glyph_font::select_pack_font(
        None,
        Some(screen),
        false,
    ));
    Ok(extras)
}

/// 语音中心展示用：两套画风 × 12 个场景的半分辨率（160×120）GIF data URL，进程内只编码一次。
pub fn cached_scene_gif_catalog() -> &'static BTreeMap<&'static str, BTreeMap<&'static str, String>>
{
    static CACHE: OnceLock<BTreeMap<&'static str, BTreeMap<&'static str, String>>> =
        OnceLock::new();
    CACHE.get_or_init(|| {
        let logical = logical_size((320, 240));
        [ScreenCardStyle::MossHud, ScreenCardStyle::GoggleBot]
            .into_iter()
            .map(|style| {
                let scenes = SCENES
                    .into_iter()
                    .filter_map(|scene| {
                        let gif = scene_gif(style, scene, logical, false).ok()?;
                        Some((
                            scene.slug(),
                            format!("data:image/gif;base64,{}", base64_encode(&gif)),
                        ))
                    })
                    .collect();
                (style.as_str(), scenes)
            })
            .collect()
    })
}

/// 没刷画风包的彩屏试看：把场景第 `frame` 帧画成预览卡（`self.screen.preview_image`，半屏）。
pub fn scene_card_png(
    style: ScreenCardStyle,
    scene: BotPose,
    frame: u8,
    w: u32,
    h: u32,
) -> Result<Vec<u8>, String> {
    let img = render_scene(style, scene, frame, w, h);
    let mut out = Vec::with_capacity(4096);
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|_| "编码场景卡失败".to_owned())?;
    Ok(out)
}

/// 资源包里 `index.json` 的表情条目（测试用）。
pub fn emoji_names(extras: &ScreenExtras) -> Vec<String> {
    extras
        .emoji_collection
        .iter()
        .filter_map(|e| e["name"].as_str().map(str::to_owned))
        .collect()
}

#[cfg(test)]
mod tests;
