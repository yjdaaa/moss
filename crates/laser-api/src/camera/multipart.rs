//! 有界 `multipart/x-mixed-replace` MJPEG 帧解析状态机（Phase 2 / r118）。
//!
//! 特点：
//! - 严格校验 `Content-Type` 与 boundary（1..=70 合法 RFC 2046 字符，兼容带/不带引号及 IP Webcam 前置 `--`）；
//! - 完整支持任意网络分块切分（boundary、头部、JPEG 数据跨 chunk）；
//! - 头部 ≤ 8 KiB、单帧 JPEG ≤ 2 MiB、解码尺寸长边 ≤ 4096 且像素数 ≤ 400 万；
//! - 拒绝非 `image/jpeg`、冲突/非法 `Content-Length`、压缩编码、HTML/SVG、截断或畸形 JPEG。

use std::io::Cursor;

use image::ImageReader;
use image::Limits;
pub(crate) use moss_local_camera::encode::{BURST_MIN_INTERVAL, FrameQuality};
use moss_local_camera::encode::{frame_quality_luma, select_best_frame_index};

use super::VoiceCameraFrame;

pub(crate) const MAX_BOUNDARY_LEN: usize = 70;
pub(crate) const MAX_PART_HEADER_BYTES: usize = 8 * 1024;
pub(crate) const MAX_JPEG_FRAME_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const MAX_FRAME_SIDE_PX: u32 = 4096;
pub(crate) const MAX_FRAME_PIXELS: u64 = 4_000_000;
pub(crate) const VOICE_BURST_FRAME_COUNT: usize = 3;
const MAX_DECODE_ALLOC_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MultipartError {
    InvalidStream(&'static str),
    FrameTooLarge,
}

#[derive(Debug, Clone)]
pub(crate) struct ValidatedJpegFrame {
    pub(crate) bytes: Vec<u8>,
    #[cfg(test)]
    pub(crate) width: u32,
    #[cfg(test)]
    pub(crate) height: u32,
}

#[derive(Debug, Clone)]
pub(crate) enum ParsedFrame {
    /// 已通过体积、SOI/EOI 与分辨率/像素头校验的 JPEG 帧（交付前再由调用方做完整像素解码校验）。
    HeaderValid(ValidatedJpegFrame),
    /// 合法 `image/jpeg` 分片在传输中出现截断或内容损坏（由上游决定首次拒连还是流中有限丢帧）。
    CorruptJpeg(&'static str),
}

fn is_rfc2046_bchar(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'\''
                | b'('
                | b')'
                | b'+'
                | b'_'
                | b','
                | b'-'
                | b'.'
                | b'/'
                | b':'
                | b'='
                | b'?'
                | b' '
        )
}

/// 从上游 HTTP 响应 `Content-Type` 中提取并校验 `multipart/x-mixed-replace` 的 boundary。
/// 返回允许精确匹配的分隔线候选列表（首位为标准 `--<boundary>`；若原 boundary 自带 `--`，追加 `<boundary>` 以兼容 Android IP Webcam）。
pub(crate) fn parse_multipart_boundaries(
    content_type: &str,
) -> Result<Vec<Vec<u8>>, MultipartError> {
    let mut segments = content_type.split(';');
    let media_type = segments
        .next()
        .map(str::trim)
        .unwrap_or("")
        .to_ascii_lowercase();
    if media_type != "multipart/x-mixed-replace" {
        return Err(MultipartError::InvalidStream(
            "上游响应不是 multipart/x-mixed-replace 视频流",
        ));
    }

    let mut found_boundary: Option<String> = None;
    for raw_param in segments {
        let param = raw_param.trim();
        if param.is_empty() {
            continue;
        }
        let Some((k, v)) = param.split_once('=') else {
            continue;
        };
        if !k.trim().eq_ignore_ascii_case("boundary") {
            continue;
        }
        if found_boundary.is_some() {
            return Err(MultipartError::InvalidStream(
                "响应头包含重复的 boundary 参数",
            ));
        }
        let val = v.trim();
        let unquoted = if let Some(inner) = val.strip_prefix('"') {
            let Some(stripped) = inner.strip_suffix('"') else {
                return Err(MultipartError::InvalidStream("boundary 引号未闭合"));
            };
            if stripped.contains('"') || stripped.contains('\\') {
                return Err(MultipartError::InvalidStream("boundary 包含非法转义字符"));
            }
            stripped
        } else {
            if val.contains('"') || val.contains(' ') || val.contains('\t') {
                return Err(MultipartError::InvalidStream("boundary 格式不合法"));
            }
            val
        };
        if unquoted.is_empty()
            || unquoted.len() > MAX_BOUNDARY_LEN
            || unquoted.ends_with(' ')
            || !unquoted.bytes().all(is_rfc2046_bchar)
        {
            return Err(MultipartError::InvalidStream("boundary 长度或字符不合法"));
        }
        found_boundary = Some(unquoted.to_owned());
    }

    let Some(boundary) = found_boundary else {
        return Err(MultipartError::InvalidStream("响应头缺少 boundary 参数"));
    };

    let mut delims = vec![format!("--{boundary}").into_bytes()];
    if boundary.starts_with("--") && boundary.len() > 2 {
        delims.push(boundary.into_bytes());
    }
    Ok(delims)
}

fn jpeg_decode_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_FRAME_SIDE_PX);
    limits.max_image_height = Some(MAX_FRAME_SIDE_PX);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    limits
}

/// 校验单帧 JPEG 的体积、SOI/EOI 与头部分辨率/像素安全上限（区分致命超限与偶发传输损坏）。
pub(crate) fn validate_jpeg_header(bytes: Vec<u8>) -> Result<ParsedFrame, MultipartError> {
    if bytes.len() > MAX_JPEG_FRAME_BYTES {
        return Err(MultipartError::FrameTooLarge);
    }
    if bytes.len() < 4
        || bytes[0] != 0xFF
        || bytes[1] != 0xD8
        || bytes[bytes.len() - 2] != 0xFF
        || bytes[bytes.len() - 1] != 0xD9
    {
        return Ok(ParsedFrame::CorruptJpeg("单帧数据不是完整的 JPEG 图片"));
    }

    let limits = jpeg_decode_limits();
    let mut reader = ImageReader::with_format(Cursor::new(&bytes), image::ImageFormat::Jpeg);
    reader.limits(limits);
    let (width, height) = match reader.into_dimensions() {
        Ok(dims) => dims,
        Err(image::ImageError::Limits(_)) => {
            return Err(MultipartError::InvalidStream(
                "视频帧分辨率超出安全上限（长边 ≤ 4096 且像素 ≤ 400 万）",
            ));
        }
        Err(_) => {
            return Ok(ParsedFrame::CorruptJpeg("JPEG 图片头损坏或尺寸异常"));
        }
    };
    if width == 0
        || height == 0
        || width > MAX_FRAME_SIDE_PX
        || height > MAX_FRAME_SIDE_PX
        || (u64::from(width) * u64::from(height)) > MAX_FRAME_PIXELS
    {
        return Err(MultipartError::InvalidStream(
            "视频帧分辨率超出安全上限（长边 ≤ 4096 且像素 ≤ 400 万）",
        ));
    }

    Ok(ParsedFrame::HeaderValid(ValidatedJpegFrame {
        bytes,
        #[cfg(test)]
        width,
        #[cfg(test)]
        height,
    }))
}

/// 完整解码校验 JPEG 像素内容（用于首帧与所有真正发布下发给客户端的帧）。
pub(crate) fn verify_jpeg_full_decode(bytes: &[u8]) -> Result<(), &'static str> {
    let mut decoder = ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Jpeg);
    decoder.limits(jpeg_decode_limits());
    decoder
        .decode()
        .map(|_| ())
        .map_err(|_| "JPEG 图片内容损坏，无法解码")
}

/// 单次完整解码校验 JPEG 像素内容，并同步由第 0 层 `moss_local_camera::encode::frame_quality_luma`
/// 计算 1px 4-邻域拉普拉斯锐度与平均亮度（严守 `MAX_JPEG_FRAME_BYTES` / `MAX_FRAME_SIDE_PX` /
/// `MAX_FRAME_PIXELS` / `MAX_DECODE_ALLOC_BYTES` 门禁，消除重复解码）。
pub(crate) fn decode_verify_jpeg_with_quality(
    bytes: &[u8],
) -> Result<(u32, u32, FrameQuality), &'static str> {
    if bytes.len() > MAX_JPEG_FRAME_BYTES {
        return Err("摄像头单帧超过 2 MiB 上限");
    }
    let mut dim_reader = ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Jpeg);
    dim_reader.limits(jpeg_decode_limits());
    let (hdr_w, hdr_h) = dim_reader
        .into_dimensions()
        .map_err(|_| "JPEG 图片头损坏或尺寸异常")?;
    if hdr_w == 0
        || hdr_h == 0
        || hdr_w > MAX_FRAME_SIDE_PX
        || hdr_h > MAX_FRAME_SIDE_PX
        || (u64::from(hdr_w) * u64::from(hdr_h)) > MAX_FRAME_PIXELS
    {
        return Err("视频帧分辨率超出安全上限");
    }

    let mut decoder = ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Jpeg);
    decoder.limits(jpeg_decode_limits());
    let decoded = decoder
        .decode()
        .map_err(|_| "JPEG 图片内容损坏，无法解码")?;
    let gray = decoded.into_luma8();
    let (width, height) = gray.dimensions();
    if width == 0
        || height == 0
        || width > MAX_FRAME_SIDE_PX
        || height > MAX_FRAME_SIDE_PX
        || (u64::from(width) * u64::from(height)) > MAX_FRAME_PIXELS
    {
        return Err("视频帧分辨率超出安全上限");
    }

    let w = width as usize;
    let h = height as usize;
    let raw = gray.as_raw();
    let quality = frame_quality_luma(w, h, |x, y| raw[y * w + x]);
    Ok((width, height, quality))
}

/// 复用第 0 层 `select_best_frame_index`（极暗/死白剔除 + 曝光漂移选稳定帧 + 1px 邻域拉普拉斯择优）
/// 选出最优帧，单帧直接返回零额外计算，保持零重编码直通原 `jpeg_bytes`。
pub(crate) fn pick_sharpest_jpeg_with_quality(
    mut candidates: Vec<(VoiceCameraFrame, FrameQuality)>,
) -> Option<VoiceCameraFrame> {
    if candidates.is_empty() {
        return None;
    }
    if candidates.len() == 1 {
        return candidates.pop().map(|(frame, _)| frame);
    }
    let qualities: Vec<FrameQuality> = candidates.iter().map(|(_, q)| *q).collect();
    let best_idx = select_best_frame_index(&qualities)?;
    if best_idx < candidates.len() {
        Some(candidates.swap_remove(best_idx).0)
    } else {
        candidates.into_iter().next().map(|(frame, _)| frame)
    }
}

fn jpeg_frame_quality(bytes: &[u8]) -> FrameQuality {
    decode_verify_jpeg_with_quality(bytes)
        .map(|(_, _, q)| q)
        .unwrap_or(FrameQuality {
            sharpness: 0.0,
            mean_luma: 0.0,
        })
}

/// 从已校验 JPEG 候选帧列表中挑出综合曝光与锐度最优的一帧（单帧零解码直接返回；零重编码）。
pub(crate) fn pick_sharpest_jpeg(frames: Vec<VoiceCameraFrame>) -> Option<VoiceCameraFrame> {
    let mut iter = frames.into_iter();
    let first = iter.next()?;
    if iter.len() == 0 {
        return Some(first);
    }
    let mut candidates = Vec::with_capacity(iter.len() + 1);
    let q0 = jpeg_frame_quality(&first.jpeg_bytes);
    candidates.push((first, q0));
    for frame in iter {
        let q = jpeg_frame_quality(&frame.jpeg_bytes);
        candidates.push((frame, q));
    }
    pick_sharpest_jpeg_with_quality(candidates)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParserState {
    SeekFirstBoundary,
    ReadHeaders,
    ReadFixedBody { expected_len: usize },
    ExpectDelimiterAfterFixed,
    ReadDelimitedBody,
    Finished,
}

#[derive(Debug)]
struct PartHeaders {
    content_length: Option<usize>,
}

fn parse_part_headers(raw: &[u8]) -> Result<PartHeaders, MultipartError> {
    let text = std::str::from_utf8(raw)
        .map_err(|_| MultipartError::InvalidStream("视频帧头部包含非法 UTF-8 字节"))?;
    let mut is_jpeg = false;
    let mut seen_content_type = false;
    let mut content_length: Option<usize> = None;

    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() {
            continue;
        }
        let Some((name, val)) = line.split_once(':') else {
            return Err(MultipartError::InvalidStream("视频帧头部格式错误"));
        };
        let key = name.trim();
        let value = val.trim();
        if key.eq_ignore_ascii_case("content-type") {
            let media = value
                .split(';')
                .next()
                .map(str::trim)
                .unwrap_or("")
                .to_ascii_lowercase();
            if seen_content_type && media != "image/jpeg" {
                return Err(MultipartError::InvalidStream(
                    "视频帧声明了非 JPEG 内容类型",
                ));
            }
            seen_content_type = true;
            if media != "image/jpeg" {
                return Err(MultipartError::InvalidStream(
                    "视频帧仅允许 image/jpeg，已拦截其他内容类型",
                ));
            }
            is_jpeg = true;
        } else if key.eq_ignore_ascii_case("content-encoding") {
            if !value.eq_ignore_ascii_case("identity") && !value.is_empty() {
                return Err(MultipartError::InvalidStream("不支持压缩编码的视频帧"));
            }
        } else if key.eq_ignore_ascii_case("content-length") {
            if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err(MultipartError::InvalidStream(
                    "视频帧 Content-Length 不合法",
                ));
            }
            let len = value
                .parse::<usize>()
                .map_err(|_| MultipartError::InvalidStream("视频帧 Content-Length 溢出"))?;
            if len == 0 {
                return Err(MultipartError::InvalidStream("视频帧 Content-Length 为 0"));
            }
            if len > MAX_JPEG_FRAME_BYTES {
                return Err(MultipartError::FrameTooLarge);
            }
            if let Some(prev) = content_length
                && prev != len
            {
                return Err(MultipartError::InvalidStream(
                    "视频帧存在相互冲突的 Content-Length",
                ));
            }
            content_length = Some(len);
        }
    }

    if !is_jpeg {
        return Err(MultipartError::InvalidStream(
            "视频帧缺少 image/jpeg 内容类型头",
        ));
    }

    Ok(PartHeaders { content_length })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DelimLineMatch {
    /// 命中下一段分隔线，数值为应消耗的字节数（含行尾换行）
    NextPart(usize),
    /// 命中结束分隔线 `--<boundary>--`
    EndStream(usize),
    /// 前缀匹配但还需要更多字节才能确认行尾
    NeedMore,
    /// 不匹配
    NoMatch,
}

fn match_delimiter_at_start(buf: &[u8], delims: &[Vec<u8>]) -> DelimLineMatch {
    let mut need_more = false;
    for delim in delims {
        if buf.len() < delim.len() {
            if delim.starts_with(buf) {
                need_more = true;
            }
            continue;
        }
        if !buf.starts_with(delim) {
            continue;
        }
        let rest = &buf[delim.len()..];
        if rest.is_empty() {
            return DelimLineMatch::NeedMore;
        }
        // 结束分隔符 `--<boundary>--`：仅收到单个 `-` 时需继续等待，避免拆包误判 NoMatch（I7）
        if rest == b"-" {
            need_more = true;
            continue;
        }
        if rest.starts_with(b"--") {
            if rest.len() == 2 {
                need_more = true;
                continue;
            }
            if rest[2] == b'\r' {
                if rest.len() < 4 {
                    need_more = true;
                    continue;
                }
                if rest[3] == b'\n' {
                    return DelimLineMatch::EndStream(delim.len() + 4);
                }
                return DelimLineMatch::EndStream(delim.len() + 2);
            }
            if rest[2] == b'\n' {
                return DelimLineMatch::EndStream(delim.len() + 3);
            }
            if rest[2] == b' ' || rest[2] == b'\t' {
                return DelimLineMatch::EndStream(delim.len() + 2);
            }
            continue;
        }
        // RFC 2046 允许分隔线后有可选线性空白再跟 CRLF/LF
        let mut idx = 0;
        while idx < rest.len() && (rest[idx] == b' ' || rest[idx] == b'\t') {
            idx += 1;
            if idx > 64 {
                return DelimLineMatch::NoMatch;
            }
        }
        if idx == rest.len() {
            return DelimLineMatch::NeedMore;
        }
        if rest[idx] == b'\n' {
            return DelimLineMatch::NextPart(delim.len() + idx + 1);
        }
        if rest[idx] == b'\r' {
            if idx + 1 >= rest.len() {
                return DelimLineMatch::NeedMore;
            }
            if rest[idx + 1] == b'\n' {
                return DelimLineMatch::NextPart(delim.len() + idx + 2);
            }
            continue;
        }
    }
    if need_more {
        DelimLineMatch::NeedMore
    } else {
        DelimLineMatch::NoMatch
    }
}

/// 逐行识别分片头结束空行：统一支持 `\r\n\r\n`、`\n\n`、`\r\n\n` 及混用的 `\n\r\n`（M1）。
/// 返回 `(header_end, body_start)`，其中 `header_end` 不含末尾换行与终止空行。
fn find_header_end(buf: &[u8]) -> Option<(usize, usize)> {
    let mut line_start = 0usize;
    while line_start < buf.len() {
        let rel_nl = buf[line_start..].iter().position(|&b| b == b'\n')?;
        let nl = line_start + rel_nl;
        let line_end = if nl > line_start && buf[nl - 1] == b'\r' {
            nl - 1
        } else {
            nl
        };
        if line_end == line_start {
            let mut header_end = line_start;
            if header_end > 0 && buf[header_end - 1] == b'\n' {
                header_end -= 1;
                if header_end > 0 && buf[header_end - 1] == b'\r' {
                    header_end -= 1;
                }
            }
            return Some((header_end, nl + 1));
        }
        line_start = nl + 1;
    }
    None
}

enum DelimScan {
    Found {
        body_end: usize,
        next_start: usize,
        is_end: bool,
    },
    /// 在 `resume_pos` 遇到不完整分隔线前缀或行尾，下次从 `resume_pos` 续扫（O(n)，I8）。
    Pending(usize),
}

fn find_delimited_body_end(buf: &[u8], delims: &[Vec<u8>], start_pos: usize) -> DelimScan {
    // 仅从上次扫描游标 `start_pos` 向前查找 `\r\n<delim>` 或 `\n<delim>`
    let mut i = start_pos.min(buf.len());
    while i < buf.len() {
        let Some(rel_nl) = buf[i..].iter().position(|&b| b == b'\n') else {
            return DelimScan::Pending(buf.len());
        };
        let nl = i + rel_nl;
        let body_end = if nl > 0 && buf[nl - 1] == b'\r' {
            nl - 1
        } else {
            nl
        };
        let delim_start = nl + 1;
        match match_delimiter_at_start(&buf[delim_start..], delims) {
            DelimLineMatch::NextPart(consumed) => {
                return DelimScan::Found {
                    body_end,
                    next_start: delim_start + consumed,
                    is_end: false,
                };
            }
            DelimLineMatch::EndStream(consumed) => {
                return DelimScan::Found {
                    body_end,
                    next_start: delim_start + consumed,
                    is_end: true,
                };
            }
            DelimLineMatch::NeedMore => {
                // 等待后续分块并把游标停在当前 `\n`，不回头重扫已跳过字节
                return DelimScan::Pending(nl);
            }
            DelimLineMatch::NoMatch => {}
        }
        i = nl + 1;
    }
    DelimScan::Pending(buf.len())
}

/// 有界流式 MJPEG 解析器：按状态增量消费任意网络分块，O(n) 扫描边界，产出帧校验结果。
pub(crate) struct MultipartParser {
    delims: Vec<Vec<u8>>,
    max_delim_len: usize,
    state: ParserState,
    buf: Vec<u8>,
    preamble_bytes_seen: usize,
    post_fixed_blank_lines: u8,
    delim_scan_pos: usize,
}

impl MultipartParser {
    pub(crate) fn new(content_type: &str) -> Result<Self, MultipartError> {
        let delims = parse_multipart_boundaries(content_type)?;
        let max_delim_len = delims.iter().map(Vec::len).max().unwrap_or(0);
        Ok(Self {
            delims,
            max_delim_len,
            state: ParserState::SeekFirstBoundary,
            buf: Vec::with_capacity(64 * 1024),
            preamble_bytes_seen: 0,
            post_fixed_blank_lines: 0,
            delim_scan_pos: 0,
        })
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.state == ParserState::Finished
    }

    /// 严格全解码接口（供单测与全校验调用方使用）：任意损坏帧直接返回 `Err`。
    #[cfg(test)]
    pub(crate) fn push(&mut self, chunk: &[u8]) -> Result<Vec<ValidatedJpegFrame>, MultipartError> {
        let outcomes = self.push_outcomes(chunk)?;
        let mut out = Vec::with_capacity(outcomes.len());
        for item in outcomes {
            match item {
                ParsedFrame::HeaderValid(frame) => {
                    verify_jpeg_full_decode(&frame.bytes).map_err(MultipartError::InvalidStream)?;
                    out.push(frame);
                }
                ParsedFrame::CorruptJpeg(msg) => return Err(MultipartError::InvalidStream(msg)),
            }
        }
        Ok(out)
    }

    /// 严格全解码收尾接口（单测使用）。
    #[cfg(test)]
    pub(crate) fn finish_eof(&mut self) -> Result<Vec<ValidatedJpegFrame>, MultipartError> {
        let outcomes = self.finish_eof_outcomes()?;
        let mut out = Vec::with_capacity(outcomes.len());
        for item in outcomes {
            match item {
                ParsedFrame::HeaderValid(frame) => {
                    verify_jpeg_full_decode(&frame.bytes).map_err(MultipartError::InvalidStream)?;
                    out.push(frame);
                }
                ParsedFrame::CorruptJpeg(msg) => return Err(MultipartError::InvalidStream(msg)),
            }
        }
        Ok(out)
    }

    fn current_buffer_cap(&self) -> usize {
        match self.state {
            ParserState::SeekFirstBoundary => MAX_PART_HEADER_BYTES + self.max_delim_len + 128,
            ParserState::ReadHeaders => MAX_PART_HEADER_BYTES + 16,
            ParserState::ReadFixedBody { expected_len } => expected_len,
            ParserState::ExpectDelimiterAfterFixed => self.max_delim_len + 128,
            ParserState::ReadDelimitedBody => MAX_JPEG_FRAME_BYTES + self.max_delim_len + 128,
            ParserState::Finished => 0,
        }
    }

    /// 增量喂入网络分块：按当前解析状态分段入缓冲，避免合法 2 MiB 帧与下一帧同块到达时误报 `FrameTooLarge`（I7）。
    pub(crate) fn push_outcomes(
        &mut self,
        chunk: &[u8],
    ) -> Result<Vec<ParsedFrame>, MultipartError> {
        if self.state == ParserState::Finished || chunk.is_empty() {
            return Ok(Vec::new());
        }
        let mut frames = Vec::new();
        let mut rest = chunk;

        while !rest.is_empty() && self.state != ParserState::Finished {
            let cap = self.current_buffer_cap();
            let avail = cap.saturating_sub(self.buf.len());
            if avail > 0 {
                let take = rest.len().min(avail);
                self.buf.extend_from_slice(&rest[..take]);
                rest = &rest[take..];
            }
            let prev_len = self.buf.len();
            let prev_state = self.state;
            self.advance_state(&mut frames)?;
            if avail == 0
                && self.state == prev_state
                && self.buf.len() == prev_len
                && self.state != ParserState::Finished
            {
                return Err(match self.state {
                    ParserState::ReadDelimitedBody | ParserState::ReadFixedBody { .. } => {
                        MultipartError::FrameTooLarge
                    }
                    _ => MultipartError::InvalidStream("视频流分隔头超过安全长度上限"),
                });
            }
        }

        Ok(frames)
    }

    fn advance_state(&mut self, frames: &mut Vec<ParsedFrame>) -> Result<(), MultipartError> {
        loop {
            match self.state {
                ParserState::Finished => break,
                ParserState::SeekFirstBoundary => {
                    match match_delimiter_at_start(&self.buf, &self.delims) {
                        DelimLineMatch::NextPart(consumed) => {
                            self.buf.drain(..consumed);
                            self.state = ParserState::ReadHeaders;
                            continue;
                        }
                        DelimLineMatch::EndStream(consumed) => {
                            self.buf.drain(..consumed);
                            self.state = ParserState::Finished;
                            break;
                        }
                        DelimLineMatch::NeedMore => break,
                        DelimLineMatch::NoMatch => {}
                    }
                    if let Some(nl) = self.buf.iter().position(|&b| b == b'\n') {
                        self.preamble_bytes_seen = self.preamble_bytes_seen.saturating_add(nl + 1);
                        self.buf.drain(..=nl);
                        if self.preamble_bytes_seen > MAX_PART_HEADER_BYTES {
                            return Err(MultipartError::InvalidStream(
                                "视频流起始前导超过 8 KiB 仍未出现合法分隔符",
                            ));
                        }
                        continue;
                    }
                    if self.preamble_bytes_seen.saturating_add(self.buf.len())
                        > MAX_PART_HEADER_BYTES
                    {
                        return Err(MultipartError::InvalidStream(
                            "视频流起始前导超过 8 KiB 仍未出现合法分隔符",
                        ));
                    }
                    break;
                }
                ParserState::ReadHeaders => {
                    let Some((header_end, body_start)) = find_header_end(&self.buf) else {
                        // 预留最多 4 字节给未完整到达的 `\r\n\r\n` 终止符（I7）
                        if self.buf.len() > MAX_PART_HEADER_BYTES + 4 {
                            return Err(MultipartError::InvalidStream("单帧头部超过 8 KiB 上限"));
                        }
                        break;
                    };
                    if header_end > MAX_PART_HEADER_BYTES {
                        return Err(MultipartError::InvalidStream("单帧头部超过 8 KiB 上限"));
                    }
                    let headers = parse_part_headers(&self.buf[..header_end])?;
                    self.buf.drain(..body_start);
                    self.delim_scan_pos = 0;
                    self.state = match headers.content_length {
                        Some(expected_len) => ParserState::ReadFixedBody { expected_len },
                        None => ParserState::ReadDelimitedBody,
                    };
                }
                ParserState::ReadFixedBody { expected_len } => {
                    if self.buf.len() < expected_len {
                        break;
                    }
                    let body: Vec<u8> = self.buf.drain(..expected_len).collect();
                    // 先推进状态再校验 JPEG，确保流中丢弃单帧坏图时解析器保持同步
                    self.post_fixed_blank_lines = 0;
                    self.state = ParserState::ExpectDelimiterAfterFixed;
                    frames.push(validate_jpeg_header(body)?);
                }
                ParserState::ExpectDelimiterAfterFixed => {
                    while self.post_fixed_blank_lines < 2 {
                        if self.buf.starts_with(b"\r\n") {
                            self.buf.drain(..2);
                            self.post_fixed_blank_lines += 1;
                        } else if self.buf.starts_with(b"\n") {
                            self.buf.drain(..1);
                            self.post_fixed_blank_lines += 1;
                        } else {
                            break;
                        }
                    }
                    if self.buf.is_empty() || self.buf == b"\r" {
                        break;
                    }
                    match match_delimiter_at_start(&self.buf, &self.delims) {
                        DelimLineMatch::NextPart(consumed) => {
                            self.buf.drain(..consumed);
                            self.post_fixed_blank_lines = 0;
                            self.state = ParserState::ReadHeaders;
                        }
                        DelimLineMatch::EndStream(consumed) => {
                            self.buf.drain(..consumed);
                            self.post_fixed_blank_lines = 0;
                            self.state = ParserState::Finished;
                            break;
                        }
                        DelimLineMatch::NeedMore => break,
                        DelimLineMatch::NoMatch => {
                            return Err(MultipartError::InvalidStream(
                                "固定长度 JPEG 帧后未紧跟合法 MIME 分隔符",
                            ));
                        }
                    }
                }
                ParserState::ReadDelimitedBody => {
                    match find_delimited_body_end(&self.buf, &self.delims, self.delim_scan_pos) {
                        DelimScan::Pending(resume_pos) => {
                            self.delim_scan_pos = resume_pos;
                            // 仅当已扫过的纯帧体字节必然超过 2 MiB + 1 组可选空行与换行时判超限（I7）
                            if resume_pos > MAX_JPEG_FRAME_BYTES + 3 {
                                return Err(MultipartError::FrameTooLarge);
                            }
                            break;
                        }
                        DelimScan::Found {
                            body_end,
                            next_start,
                            is_end,
                        } => {
                            let mut trimmed_end = body_end;
                            if trimmed_end >= 2
                                && &self.buf[trimmed_end - 2..trimmed_end] == b"\r\n"
                            {
                                trimmed_end -= 2;
                            } else if trimmed_end >= 1 && self.buf[trimmed_end - 1] == b'\n' {
                                trimmed_end -= 1;
                            }
                            if trimmed_end > MAX_JPEG_FRAME_BYTES {
                                return Err(MultipartError::FrameTooLarge);
                            }
                            let body = self.buf[..trimmed_end].to_vec();
                            self.buf.drain(..next_start);
                            self.delim_scan_pos = 0;
                            self.state = if is_end {
                                ParserState::Finished
                            } else {
                                ParserState::ReadHeaders
                            };
                            frames.push(validate_jpeg_header(body)?);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// 上游流正常到达 EOF 时收尾：若缓冲恰好停在无尾换行的 `--<boundary>--`（固定或无 Content-Length 末帧），补足结束判定并产出末帧。
    pub(crate) fn finish_eof_outcomes(&mut self) -> Result<Vec<ParsedFrame>, MultipartError> {
        if self.state == ParserState::Finished || self.buf.is_empty() {
            return Ok(Vec::new());
        }
        let ends_with_bare_close = self.delims.iter().any(|d| {
            self.buf.len() >= d.len() + 2 && {
                let tail = &self.buf[self.buf.len() - (d.len() + 2)..];
                tail.starts_with(d) && tail.ends_with(b"--")
            }
        });
        if ends_with_bare_close {
            return self.push_outcomes(b"\r\n");
        }
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, Luma, Rgb, RgbImage};

    fn encode_gray_jpeg(img: &GrayImage) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
        out.into_inner()
    }

    fn make_checkerboard_gray(width: u32, height: u32, block: u32) -> GrayImage {
        GrayImage::from_fn(width, height, |x, y| {
            let v = if ((x / block) + (y / block)).is_multiple_of(2) {
                240
            } else {
                16
            };
            Luma([v])
        })
    }

    fn box_blur_gray(src: &GrayImage, radius: i32) -> GrayImage {
        let (w, h) = src.dimensions();
        GrayImage::from_fn(w, h, |x, y| {
            let mut acc = 0u32;
            let mut cnt = 0u32;
            for dy in -radius..=radius {
                let ny = (y as i32 + dy).clamp(0, h as i32 - 1) as u32;
                for dx in -radius..=radius {
                    let nx = (x as i32 + dx).clamp(0, w as i32 - 1) as u32;
                    acc += u32::from(src.get_pixel(nx, ny).0[0]);
                    cnt += 1;
                }
            }
            Luma([(acc / cnt) as u8])
        })
    }

    #[test]
    fn decode_verify_jpeg_with_quality_handles_1280_even_grid_and_rejects_bad_inputs() {
        let sharp_img = make_checkerboard_gray(96, 72, 8);
        let medium_img = box_blur_gray(&sharp_img, 2);
        let blurry_img = box_blur_gray(&sharp_img, 6);
        let solid_img = GrayImage::from_pixel(96, 72, Luma([128]));

        let (w, h, q_sharp) =
            decode_verify_jpeg_with_quality(&encode_gray_jpeg(&sharp_img)).unwrap();
        assert_eq!((w, h), (96, 72));
        let (_, _, q_medium) =
            decode_verify_jpeg_with_quality(&encode_gray_jpeg(&medium_img)).unwrap();
        let (_, _, q_blurry) =
            decode_verify_jpeg_with_quality(&encode_gray_jpeg(&blurry_img)).unwrap();
        let (_, _, q_solid) =
            decode_verify_jpeg_with_quality(&encode_gray_jpeg(&solid_img)).unwrap();

        assert!(
            q_sharp.sharpness > q_medium.sharpness * 3.0,
            "expected sharp ({}) >> medium ({})",
            q_sharp.sharpness,
            q_medium.sharpness
        );
        assert!(
            q_medium.sharpness > q_blurry.sharpness * 2.0,
            "expected medium ({}) > blurry ({})",
            q_medium.sharpness,
            q_blurry.sharpness
        );
        assert_eq!(q_solid.sharpness, 0.0);
        assert!((q_solid.mean_luma - 128.0).abs() < 2.0);

        // 1280x720 偶数宽度 + 周期 4 细条纹（旧偶步长 step=4 会发生相位混叠漏检，现复用奇数步长+行偏置 1px 算子稳健检出）
        let hd_stripe_sharp = GrayImage::from_fn(1280, 720, |x, _y| {
            let v = if (x % 4) < 2 { 235 } else { 20 };
            Luma([v])
        });
        let hd_stripe_blur = box_blur_gray(&hd_stripe_sharp, 5);
        let (_, _, q_hd_sharp) =
            decode_verify_jpeg_with_quality(&encode_gray_jpeg(&hd_stripe_sharp)).unwrap();
        let (_, _, q_hd_blur) =
            decode_verify_jpeg_with_quality(&encode_gray_jpeg(&hd_stripe_blur)).unwrap();
        assert!(
            q_hd_sharp.sharpness > 500.0 && q_hd_sharp.sharpness > q_hd_blur.sharpness * 4.0,
            "1280-wide period-4 stripes must score sharply without step-4 grid aliasing: sharp={}, blur={}",
            q_hd_sharp.sharpness,
            q_hd_blur.sharpness
        );

        // 宽高 < 3 时 decode 合法但 sharpness == 0.0 且保留 mean_luma
        let tiny = encode_gray_jpeg(&GrayImage::from_pixel(2, 16, Luma([100])));
        let (tw, th, q_tiny) = decode_verify_jpeg_with_quality(&tiny).unwrap();
        assert_eq!((tw, th), (2, 16));
        assert_eq!(q_tiny.sharpness, 0.0);
        assert!((q_tiny.mean_luma - 100.0).abs() < 3.0);

        // 损坏数据与超安全尺寸均报错
        assert!(decode_verify_jpeg_with_quality(b"not-a-jpeg").is_err());
        let mut oversize_buf = Cursor::new(Vec::new());
        RgbImage::from_pixel(4200, 16, Rgb([50, 60, 70]))
            .write_to(&mut oversize_buf, image::ImageFormat::Jpeg)
            .unwrap();
        assert!(decode_verify_jpeg_with_quality(&oversize_buf.into_inner()).is_err());
    }

    #[test]
    fn pick_sharpest_jpeg_filters_dark_and_exposure_drift_and_keeps_tie_order() {
        assert!(pick_sharpest_jpeg(Vec::new()).is_none());
        assert!(pick_sharpest_jpeg_with_quality(Vec::new()).is_none());

        let sharp_img = make_checkerboard_gray(80, 60, 8);
        let medium_img = box_blur_gray(&sharp_img, 2);
        let blurry_img = box_blur_gray(&sharp_img, 6);

        let f_blurry = VoiceCameraFrame {
            jpeg_bytes: encode_gray_jpeg(&blurry_img),
            width: 80,
            height: 60,
        };
        let f_sharpest = VoiceCameraFrame {
            jpeg_bytes: encode_gray_jpeg(&sharp_img),
            width: 80,
            height: 60,
        };
        let f_medium = VoiceCameraFrame {
            jpeg_bytes: encode_gray_jpeg(&medium_img),
            width: 80,
            height: 60,
        };

        // 单帧直接原样返回
        let single = pick_sharpest_jpeg(vec![f_blurry.clone()]).unwrap();
        assert_eq!(single, f_blurry);

        // 三帧 [模糊, 最清晰, 较模糊] 精准挑中第 2 帧
        let picked = pick_sharpest_jpeg(vec![f_blurry.clone(), f_sharpest.clone(), f_medium])
            .expect("must pick");
        assert_eq!(picked, f_sharpest);

        // 极暗噪点帧（mean_luma < 20，即使局部噪点拉普拉斯方差更高）必须被剔除，选中正常亮度帧
        let dark_noisy_img = GrayImage::from_fn(80, 60, |x, y| {
            let v = if x.is_multiple_of(6) && y.is_multiple_of(6) {
                250
            } else {
                2
            };
            Luma([v])
        });
        let dark_bytes = encode_gray_jpeg(&dark_noisy_img);
        let (_, _, q_dark) = decode_verify_jpeg_with_quality(&dark_bytes).unwrap();
        assert!(
            q_dark.mean_luma < 20.0 && q_dark.sharpness > 0.0,
            "expected underexposed noisy frame, got {q_dark:?}"
        );
        let f_dark = VoiceCameraFrame {
            jpeg_bytes: dark_bytes,
            width: 80,
            height: 60,
        };
        let normal_picked = pick_sharpest_jpeg(vec![f_dark, f_blurry.clone()]).unwrap();
        assert_eq!(normal_picked, f_blurry);

        // 同分（均为正常曝光纯色帧，sharpness == 0.0 且亮度漂移 <= 6%）保留先到达的第 1 帧
        let tie_first = VoiceCameraFrame {
            jpeg_bytes: encode_gray_jpeg(&GrayImage::from_pixel(32, 32, Luma([120]))),
            width: 32,
            height: 32,
        };
        let tie_second = VoiceCameraFrame {
            jpeg_bytes: encode_gray_jpeg(&GrayImage::from_pixel(32, 32, Luma([122]))),
            width: 32,
            height: 32,
        };
        assert_ne!(tie_first.jpeg_bytes, tie_second.jpeg_bytes);
        let tie_winner = pick_sharpest_jpeg(vec![tie_first.clone(), tie_second]).unwrap();
        assert_eq!(tie_winner, tie_first);
    }
}
