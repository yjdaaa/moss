use super::*;

/// 前端页面路由：刷新这些地址时返回 index.html，由前端决定显示哪一页（摄像头与语音中心只在桌面端显示）。
/// 只允许纯静态页面前缀，并对剩余路径做路径穿越与控制字符校验，避免任何 `/api/*` 或穿越地址借此免鉴权。
pub(crate) fn is_spa_route(route: &str) -> bool {
    let matches_prefix = matches!(
        route,
        "/draw"
            | "/material-lab"
            | "/voice"
            | "/camera"
            | "/twin"
            | "/ai"
            | "/device"
            | "/settings"
    ) || route.starts_with("/draw/")
        || route.starts_with("/ai/")
        || route.starts_with("/device/")
        || route.starts_with("/settings/");
    matches_prefix && route.strip_prefix('/').and_then(safe_asset_path).is_some()
}

const PREVIEW_SUFFIXES: [&str; 9] = [
    ".png", ".jpg", ".jpeg", ".bmp", ".gif", ".webp", ".gcode", ".nc", ".json",
];
const UPLOAD_SUFFIXES: [&str; 8] = [
    ".png", ".jpg", ".jpeg", ".bmp", ".gif", ".webp", ".gcode", ".nc",
];
const GCODE_FILE_SUFFIXES: [&str; 2] = [".gcode", ".nc"];

pub fn resolve_preview_file(
    requested: &std::path::Path,
    allowed_roots: &[std::path::PathBuf],
) -> Result<std::path::PathBuf, String> {
    let suffix = requested
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| format!(".{}", value.to_ascii_lowercase()))
        .unwrap_or_default();
    if !PREVIEW_SUFFIXES.contains(&suffix.as_str()) {
        return Err("不支持预览该文件类型".into());
    }

    // 1. 如果请求的是相对文件名或相对子路径，优先在允许的根目录列表中拼接查找
    for root in allowed_roots {
        let candidate = root.join(requested);
        if let Ok(resolved) = std::fs::canonicalize(&candidate)
            && let Ok(canonical_root) = std::fs::canonicalize(root)
            && resolved.starts_with(canonical_root)
        {
            return Ok(resolved);
        }
    }

    // 2. 如果请求的是完整路径，校验是否位于任一允许的根目录内
    if let Ok(resolved) = std::fs::canonicalize(requested)
        && allowed_roots.iter().any(|root| {
            std::fs::canonicalize(root)
                .ok()
                .is_some_and(|canonical_root| resolved.starts_with(canonical_root))
        })
    {
        return Ok(resolved);
    }

    Err("文件不存在或不在允许的预览目录内".into())
}

pub(crate) fn resolve_gcode_file(
    requested: &std::path::Path,
    allowed_roots: &[std::path::PathBuf],
) -> Result<std::path::PathBuf, String> {
    let suffix = requested
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| format!(".{}", value.to_ascii_lowercase()))
        .unwrap_or_default();
    if !GCODE_FILE_SUFFIXES.contains(&suffix.as_str()) {
        return Err("不支持该刀路文件类型".into());
    }
    for root in allowed_roots {
        let candidate = root.join(requested);
        if let Ok(resolved) = std::fs::canonicalize(&candidate)
            && let Ok(canonical_root) = std::fs::canonicalize(root)
            && resolved.starts_with(canonical_root)
        {
            return Ok(resolved);
        }
    }
    if let Ok(resolved) = std::fs::canonicalize(requested)
        && allowed_roots.iter().any(|root| {
            std::fs::canonicalize(root)
                .ok()
                .is_some_and(|canonical_root| resolved.starts_with(canonical_root))
        })
    {
        return Ok(resolved);
    }
    Err("G-code 刀路文件不存在或不在允许目录内".into())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadResult {
    pub path: std::path::PathBuf,
    pub filename: String,
    pub size: usize,
    pub suffix: String,
}

/// 将字节通过同目录临时文件 + 关闭句柄 + 原子改名写入目标路径（兼容 Windows 替换语义，不留半截文件）。
pub(crate) fn write_file_atomic(target: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let parent = target
        .parent()
        .ok_or_else(|| "目标文件路径缺少父目录".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let file_name = target
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or("artifact");
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));
    {
        let mut file = std::fs::File::create(&tmp_path).map_err(|e| e.to_string())?;
        if let Err(err) = std::io::Write::write_all(&mut file, bytes) {
            drop(file);
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err.to_string());
        }
        // 显式结束作用域释放句柄后再改名，避免 Windows 句柄占用导致替换失败
    }
    if let Err(err) = rename_replace(&tmp_path, target) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

/// 写入内容寻址不可变文件：若目标已存在且字节长度一致直接跳过写盘；并发竞写时安全合并并清理临时文件。
pub(crate) fn write_content_addressed_file(
    target: &std::path::Path,
    bytes: &[u8],
) -> Result<(), String> {
    let expected_len = bytes.len() as u64;
    if std::fs::metadata(target).is_ok_and(|meta| meta.is_file() && meta.len() == expected_len) {
        return Ok(());
    }
    match write_file_atomic(target, bytes) {
        Ok(()) => Ok(()),
        Err(err) => {
            if std::fs::metadata(target)
                .is_ok_and(|meta| meta.is_file() && meta.len() == expected_len)
            {
                Ok(())
            } else {
                Err(err)
            }
        }
    }
}

fn rename_replace(src: &std::path::Path, dst: &std::path::Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        let mut last_err = None;
        for attempt in 0..5 {
            match std::fs::rename(src, dst) {
                Ok(()) => return Ok(()),
                Err(err)
                    if attempt < 4
                        && (err.kind() == std::io::ErrorKind::PermissionDenied
                            || matches!(err.raw_os_error(), Some(5 | 32 | 33))) =>
                {
                    // Windows 防毒/索引器/并发读取常触发 ERROR_ACCESS_DENIED(5)、
                    // ERROR_SHARING_VIOLATION(32) 或 ERROR_LOCK_VIOLATION(33)，做短阶梯退避重试
                    last_err = Some(err);
                    std::thread::sleep(std::time::Duration::from_millis(5 * (attempt + 1)));
                }
                Err(err) => return Err(err.to_string()),
            }
        }
        Err(last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "文件原子替换失败".to_string()))
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(src, dst).map_err(|e| e.to_string())
    }
}

pub(crate) fn save_upload_bytes_with_sha_and_prefix(
    filename: &str,
    bytes: &[u8],
    upload_root: &std::path::Path,
    unix_seconds: u64,
    name_prefix: &str,
) -> Result<(UploadResult, [u8; 32]), String> {
    let basename = filename.rsplit(['\\', '/']).next().unwrap_or(filename);
    let cleaned = basename
        .replace(['<', '>', ':', '"', '|', '?', '*'], "_")
        .chars()
        .filter(|character| !character.is_control())
        .collect::<String>();
    let path = std::path::Path::new(&cleaned);
    let suffix = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| format!(".{}", value.to_ascii_lowercase()))
        .unwrap_or_default();
    if !UPLOAD_SUFFIXES.contains(&suffix.as_str()) {
        return Err("不支持上传该文件类型".into());
    }
    if bytes.is_empty() {
        return Err("上传文件为空".into());
    }
    if bytes.len() > 20 * 1024 * 1024 {
        return Err("上传文件超出 20MB 限制".into());
    }
    if matches!(suffix.as_str(), ".gcode" | ".nc" | ".txt") && bytes.contains(&0) {
        return Err("文本刀路文件不能包含二进制空字节".into());
    }
    let raw_sha256 = crate::sha256_bytes(bytes);
    let digest = sha1::Sha1::digest(bytes);
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("upload")
        .chars()
        .take(32)
        .collect::<String>();
    let saved_name = format!(
        "{name_prefix}{unix_seconds}_{}_{stem}{suffix}",
        &hex::encode(digest)[..10]
    );
    std::fs::create_dir_all(upload_root).map_err(|error| error.to_string())?;
    let destination = upload_root.join(&saved_name);
    write_file_atomic(&destination, bytes)?;
    Ok((
        UploadResult {
            path: destination,
            filename: saved_name,
            size: bytes.len(),
            suffix,
        },
        raw_sha256,
    ))
}

pub(crate) fn save_upload_bytes_with_sha(
    filename: &str,
    bytes: &[u8],
    upload_root: &std::path::Path,
    unix_seconds: u64,
) -> Result<(UploadResult, [u8; 32]), String> {
    save_upload_bytes_with_sha_and_prefix(filename, bytes, upload_root, unix_seconds, "")
}

/// 判断文件名是否属于 MOSS 托管的不可变内容哈希上传/原图快照（可安全登记进 `immutable_file_digests`）。
pub(crate) fn is_immutable_managed_image_name(filename: &str) -> bool {
    filename.starts_with("img-src-")
        || filename.starts_with("draw-src-")
        || filename.starts_with("draw-up-")
        || parse_saved_upload_meta(filename).is_some()
}

pub(crate) fn save_upload_with_sha(
    filename: &str,
    encoded: &str,
    upload_root: &std::path::Path,
    unix_seconds: u64,
) -> Result<(UploadResult, [u8; 32]), String> {
    let basename = filename.rsplit(['\\', '/']).next().unwrap_or(filename);
    let cleaned = basename
        .replace(['<', '>', ':', '"', '|', '?', '*'], "_")
        .chars()
        .filter(|character| !character.is_control())
        .collect::<String>();
    let path = std::path::Path::new(&cleaned);
    let suffix = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| format!(".{}", value.to_ascii_lowercase()))
        .unwrap_or_default();
    if !UPLOAD_SUFFIXES.contains(&suffix.as_str()) {
        return Err("不支持上传该文件类型".into());
    }
    let raw = encoded
        .split_once(',')
        .map(|(_, value)| value)
        .unwrap_or(encoded);
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(raw)
        .map_err(|_| "上传内容不是合法 base64".to_string())?;
    save_upload_bytes_with_sha(filename, &bytes, upload_root, unix_seconds)
}

pub fn save_upload(
    filename: &str,
    encoded: &str,
    upload_root: &std::path::Path,
    unix_seconds: u64,
) -> Result<UploadResult, String> {
    save_upload_with_sha(filename, encoded, upload_root, unix_seconds).map(|(res, _)| res)
}

/// 允许作为 `image=latest_upload` 图片源的后缀（不含 `.gcode` / `.nc` / `.txt`）。
pub const IMAGE_UPLOAD_SUFFIXES: &[&str] = &[".png", ".jpg", ".jpeg", ".bmp", ".gif", ".webp"];

/// `image=latest_upload` 采信最近上传图片的最长有效期（30 分钟，避免误刻很久之前的旧图）。
pub const LATEST_UPLOAD_MAX_AGE_SECS: u64 = 30 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatestUploadedImage {
    pub filename: String,
    pub display_name: String,
    pub uploaded_at: u64,
    pub age_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LatestUploadError {
    NotFound,
    Expired {
        display_name: String,
        uploaded_at: u64,
        age_seconds: u64,
    },
}

/// 判断文件名是否属于内容寻址缓存或用户上传素材（草稿替换与过期清理绝不删除这些共享/缓存文件）。
pub(crate) fn is_content_addressed_or_shared_cache_file(filename: &str) -> bool {
    filename.starts_with("img-src-")
        || filename.starts_with("img-pv-")
        || filename.starts_with("draw-src-")
        || filename.starts_with("draw-up-")
        || filename.starts_with("card-up-")
        || filename.starts_with("card-rect-")
        || parse_saved_upload_meta(filename).is_some()
}

/// 统一清洗展示名称（按不可信用户输入处理）：
/// 替换换行/制表符为空格、剔除其余控制字符、折叠连续空白并限制最大字符数；绝不参与路径拼接。
pub(crate) fn sanitize_display_name(raw: &str, max_chars: usize) -> Option<String> {
    if max_chars == 0 {
        return None;
    }
    let mut normalized = String::with_capacity(raw.len().min(max_chars * 4));
    let mut last_was_space = false;
    for ch in raw.chars() {
        if matches!(ch, '\r' | '\n' | '\t') {
            if !last_was_space && !normalized.is_empty() {
                normalized.push(' ');
                last_was_space = true;
            }
            continue;
        }
        if ch.is_control() {
            continue;
        }
        if ch.is_whitespace() {
            if !last_was_space && !normalized.is_empty() {
                normalized.push(' ');
                last_was_space = true;
            }
        } else {
            normalized.push(ch);
            last_was_space = false;
        }
    }
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return None;
    }
    let count = trimmed.chars().count();
    if count <= max_chars {
        Some(trimmed.to_owned())
    } else if max_chars == 1 {
        Some("…".to_owned())
    } else {
        let mut out: String = trimmed.chars().take(max_chars - 1).collect();
        while out.ends_with(' ') {
            out.pop();
        }
        out.push('…');
        Some(out)
    }
}

/// 从图片或 G-code 路径/保存文件名中提取用户原文件名作为展示名：
/// 剥离目录路径（`/` 与 `\`）、剥离存盘时的 `<unix>_<sha10>_` 与内部上传前缀、剔除控制字符、拒绝 `.` / `..` 并限长。
pub(crate) fn extract_upload_display_name(raw: &str, max_chars: usize) -> Option<String> {
    let without_controls: String = raw.chars().filter(|c| !c.is_control()).collect();
    let trimmed = without_controls.trim();
    if trimmed.is_empty() {
        return None;
    }
    let basename = trimmed.rsplit(['/', '\\']).next().unwrap_or("");
    let basename = strip_windows_drive_prefix(basename);
    if basename.is_empty() || matches!(basename, "." | "..") {
        return None;
    }
    let stripped_internal = basename
        .strip_prefix("draw-up-")
        .or_else(|| basename.strip_prefix("card-up-"))
        .unwrap_or(basename);
    let original = parse_saved_upload_meta(stripped_internal)
        .map(|(_, display)| display)
        .unwrap_or_else(|| stripped_internal.to_owned());
    let final_base = original.rsplit(['/', '\\']).next().unwrap_or("");
    let final_base = strip_windows_drive_prefix(final_base).trim();
    if final_base.is_empty() || matches!(final_base, "." | "..") {
        return None;
    }
    sanitize_display_name(final_base, max_chars)
}

fn strip_windows_drive_prefix(name: &str) -> &str {
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        &name[2..]
    } else {
        name
    }
}

pub(crate) fn parse_saved_upload_meta(filename: &str) -> Option<(u64, String)> {
    let (ts_part, rest) = filename.split_once('_')?;
    let ts = ts_part.parse::<u64>().ok()?;
    let (hash_part, display) = rest.split_once('_')?;
    if hash_part.len() == 10
        && hash_part.bytes().all(|b| b.is_ascii_hexdigit())
        && !display.is_empty()
    {
        Some((ts, display.to_owned()))
    } else {
        None
    }
}

/// 在 MOSS 上传目录 `upload_root` 内查找最近上传的一张普通图片文件（严格拒绝符号链接与子目录，
/// 仅限 [`IMAGE_UPLOAD_SUFFIXES`]，超时返回 [`LatestUploadError::Expired`]）。
pub fn find_latest_uploaded_image(
    upload_root: &std::path::Path,
    now_unix: u64,
    max_age_secs: u64,
) -> Result<LatestUploadedImage, LatestUploadError> {
    let entries = std::fs::read_dir(upload_root).map_err(|_| LatestUploadError::NotFound)?;
    let mut best: Option<(u64, String, String)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Some(filename) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        // 防御性纵深：画板内部导图与读卡测试卡照片绝不顶替用户主动上传的“最近图片”
        if filename.starts_with("draw-up-") || filename.starts_with("card-up-") {
            continue;
        }
        let suffix = path
            .extension()
            .and_then(|v| v.to_str())
            .map(|v| format!(".{}", v.to_ascii_lowercase()))
            .unwrap_or_default();
        if !IMAGE_UPLOAD_SUFFIXES.contains(&suffix.as_str()) {
            continue;
        }
        let (uploaded_at, display_name) = parse_saved_upload_meta(&filename).unwrap_or_else(|| {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            (mtime, filename.clone())
        });
        let better = match &best {
            None => true,
            Some((best_ts, best_name, _)) => {
                uploaded_at > *best_ts || (uploaded_at == *best_ts && filename > *best_name)
            }
        };
        if better {
            best = Some((uploaded_at, filename, display_name));
        }
    }
    let Some((uploaded_at, filename, display_name)) = best else {
        return Err(LatestUploadError::NotFound);
    };
    let age_seconds = now_unix.saturating_sub(uploaded_at);
    if age_seconds > max_age_secs {
        return Err(LatestUploadError::Expired {
            display_name,
            uploaded_at,
            age_seconds,
        });
    }
    Ok(LatestUploadedImage {
        filename,
        display_name,
        uploaded_at,
        age_seconds,
    })
}

/// 将图片上传距今秒数整理为适合语音播报的中文相对时间。
pub fn format_uploaded_age_zh(age_seconds: u64) -> String {
    if age_seconds < 60 {
        if age_seconds <= 5 {
            "刚刚".into()
        } else {
            format!("{age_seconds} 秒前")
        }
    } else if age_seconds < 3600 {
        let mins = age_seconds / 60;
        let secs = age_seconds % 60;
        if secs == 0 {
            format!("{mins} 分钟前")
        } else {
            format!("{mins} 分 {secs} 秒前")
        }
    } else {
        let hours = age_seconds / 3600;
        let mins = (age_seconds % 3600) / 60;
        if mins == 0 {
            format!("{hours} 小时前")
        } else {
            format!("{hours} 小时 {mins} 分钟前")
        }
    }
}

pub(crate) fn safe_asset_path(path: &str) -> Option<String> {
    let decoded = percent_decode(path);
    if decoded.is_empty() || decoded.chars().any(|c| c == '\0' || c.is_control()) {
        return None;
    }
    // 先把反斜杠统一成正斜杠，再按路径组件检查，防止 Unix 上 `..\..\` 绕过 ParentDir 拦截
    let normalized = decoded.replace('\\', "/");
    let candidate = std::path::Path::new(&normalized);
    if candidate.is_absolute()
        || candidate.components().any(|component| {
            matches!(
                component,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
    {
        return None;
    }
    Some(normalized)
}

/// 将静态页面与嵌入前端资源路径映射到 `FrontendFixture` 相对路径，统一经 `safe_asset_path` 拒绝路径穿越。
pub(crate) fn resolve_embedded_asset(route: &str) -> Option<String> {
    if route == "/" || is_spa_route(route) {
        Some("index.html".to_owned())
    } else if let Some(path) = route.strip_prefix("/assets/") {
        safe_asset_path(path).map(|value| format!("assets/{value}"))
    } else if let Some(path) = route.strip_prefix("/vendor/") {
        safe_asset_path(path).map(|value| format!("vendor/{value}"))
    } else if let Some(path) = route.strip_prefix("/fonts/") {
        safe_asset_path(path).map(|value| format!("fonts/{value}"))
    } else if route == "/theme-boot.js" {
        Some("theme-boot.js".to_owned())
    } else if route == "/favicon.ico" {
        Some("favicon.ico".to_owned())
    } else {
        None
    }
}

pub(crate) fn embedded_content_type(path: &str) -> &'static str {
    match std::path::Path::new(path)
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase())
        .as_deref()
        .unwrap_or("")
    {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

pub(crate) fn content_type(path: &std::path::Path) -> &'static str {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "json" => "application/json",
        "gcode" | "nc" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub fn exposed_path(
    path: &std::path::Path,
    runtime_root: &std::path::Path,
    loopback: bool,
) -> String {
    if loopback {
        path.strip_prefix(runtime_root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    } else {
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("")
            .to_string()
    }
}

pub fn embedded_fixture_is_valid() -> bool {
    FrontendFixture::get("index.html")
        .map(|file| {
            file.data
                .windows(b"<div id=\"root\"></div>".len())
                .any(|window| window == b"<div id=\"root\"></div>")
        })
        .unwrap_or(false)
}
