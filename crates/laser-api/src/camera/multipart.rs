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

pub(crate) const MAX_BOUNDARY_LEN: usize = 70;
pub(crate) const MAX_PART_HEADER_BYTES: usize = 8 * 1024;
pub(crate) const MAX_JPEG_FRAME_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const MAX_FRAME_SIDE_PX: u32 = 4096;
pub(crate) const MAX_FRAME_PIXELS: u64 = 4_000_000;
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

/// 严格校验单帧 JPEG：SOI/EOI 标记、尺寸上限（防解压炸弹）与真实可解码性。
pub(crate) fn validate_jpeg_frame(bytes: Vec<u8>) -> Result<ValidatedJpegFrame, MultipartError> {
    if bytes.len() > MAX_JPEG_FRAME_BYTES {
        return Err(MultipartError::FrameTooLarge);
    }
    if bytes.len() < 4
        || bytes[0] != 0xFF
        || bytes[1] != 0xD8
        || bytes[bytes.len() - 2] != 0xFF
        || bytes[bytes.len() - 1] != 0xD9
    {
        return Err(MultipartError::InvalidStream(
            "单帧数据不是完整的 JPEG 图片",
        ));
    }

    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_FRAME_SIDE_PX);
    limits.max_image_height = Some(MAX_FRAME_SIDE_PX);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);

    let mut reader = ImageReader::with_format(Cursor::new(&bytes), image::ImageFormat::Jpeg);
    reader.limits(limits.clone());
    let (width, height) = reader
        .into_dimensions()
        .map_err(|_| MultipartError::InvalidStream("JPEG 图片头损坏或尺寸超限"))?;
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

    let mut decoder = ImageReader::with_format(Cursor::new(&bytes), image::ImageFormat::Jpeg);
    decoder.limits(limits);
    decoder
        .decode()
        .map_err(|_| MultipartError::InvalidStream("JPEG 图片内容损坏，无法解码"))?;

    Ok(ValidatedJpegFrame {
        bytes,
        #[cfg(test)]
        width,
        #[cfg(test)]
        height,
    })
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
        // 结束分隔符 `--<boundary>--`（等待后续字节再判定，确保单块与多块切分行为完全一致；无尾换行由 finish_eof 收尾）
        if rest.starts_with(b"--") {
            if rest.len() == 2 {
                return DelimLineMatch::NeedMore;
            }
            if rest[2] == b'\r' {
                if rest.len() < 4 {
                    return DelimLineMatch::NeedMore;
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

fn find_header_end(buf: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i < buf.len() {
        if i + 3 < buf.len() && &buf[i..i + 4] == b"\r\n\r\n" {
            return Some((i, i + 4));
        }
        if i + 1 < buf.len() && &buf[i..i + 2] == b"\n\n" {
            return Some((i, i + 2));
        }
        i += 1;
    }
    None
}

fn find_delimited_body_end(buf: &[u8], delims: &[Vec<u8>]) -> Option<(usize, usize, bool)> {
    // 扫描 `\r\n<delim>` 或 `\n<delim>`
    let mut i = 0;
    while i < buf.len() {
        let (body_end, delim_start) = if buf[i] == b'\n' {
            let be = if i > 0 && buf[i - 1] == b'\r' {
                i - 1
            } else {
                i
            };
            (be, i + 1)
        } else {
            i += 1;
            continue;
        };
        match match_delimiter_at_start(&buf[delim_start..], delims) {
            DelimLineMatch::NextPart(consumed) => {
                return Some((body_end, delim_start + consumed, false));
            }
            DelimLineMatch::EndStream(consumed) => {
                return Some((body_end, delim_start + consumed, true));
            }
            DelimLineMatch::NeedMore => {
                // 等待后续网络分块，避免把不完整分隔线误判为未命中
                return None;
            }
            DelimLineMatch::NoMatch => {}
        }
        i += 1;
    }
    None
}

/// 有界流式 MJPEG 解析器：每次喂入网络分块，产出 0..N 张已验证完整的 JPEG 帧。
pub(crate) struct MultipartParser {
    delims: Vec<Vec<u8>>,
    max_delim_len: usize,
    state: ParserState,
    buf: Vec<u8>,
    preamble_bytes_seen: usize,
    post_fixed_blank_lines: u8,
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
        })
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.state == ParserState::Finished
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) -> Result<Vec<ValidatedJpegFrame>, MultipartError> {
        if self.state == ParserState::Finished || chunk.is_empty() {
            return Ok(Vec::new());
        }
        // 硬保护：任何状态下缓冲区都不能突破单帧上限 + 分隔头余量
        let hard_cap = MAX_JPEG_FRAME_BYTES + MAX_PART_HEADER_BYTES + self.max_delim_len + 128;
        if self.buf.len().saturating_add(chunk.len()) > hard_cap {
            return Err(match self.state {
                ParserState::ReadDelimitedBody | ParserState::ReadFixedBody { .. } => {
                    MultipartError::FrameTooLarge
                }
                _ => MultipartError::InvalidStream("视频流分隔头超过安全长度上限"),
            });
        }
        self.buf.extend_from_slice(chunk);

        let mut frames = Vec::new();
        loop {
            match self.state {
                ParserState::Finished => break,
                ParserState::SeekFirstBoundary => {
                    // 支持直接从第 0 字节开始或有可选 preamble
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
                    // 在前导区按行向前查找首个分隔线（累计前导总字节同样受 8 KiB 上限约束，防无限空行前导 DoS）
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
                        if self.buf.len() > MAX_PART_HEADER_BYTES {
                            return Err(MultipartError::InvalidStream("单帧头部超过 8 KiB 上限"));
                        }
                        break;
                    };
                    if header_end > MAX_PART_HEADER_BYTES {
                        return Err(MultipartError::InvalidStream("单帧头部超过 8 KiB 上限"));
                    }
                    let headers = parse_part_headers(&self.buf[..header_end])?;
                    self.buf.drain(..body_start);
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
                    frames.push(validate_jpeg_frame(body)?);
                    self.post_fixed_blank_lines = 0;
                    self.state = ParserState::ExpectDelimiterAfterFixed;
                }
                ParserState::ExpectDelimiterAfterFixed => {
                    // 跳过帧尾可选 CRLF/LF（最多跳过 2 行空行，防无限空行 DoS）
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
                    let Some((body_end, next_start, is_end)) =
                        find_delimited_body_end(&self.buf, &self.delims)
                    else {
                        if self.buf.len() > MAX_JPEG_FRAME_BYTES + self.max_delim_len + 16 {
                            return Err(MultipartError::FrameTooLarge);
                        }
                        break;
                    };
                    if body_end > MAX_JPEG_FRAME_BYTES {
                        return Err(MultipartError::FrameTooLarge);
                    }
                    let mut trimmed_end = body_end;
                    // 无 Content-Length 推流端常在 JPEG 帧尾与分隔线之间多发 1 个空行（`\r\n` 或 `\n`），至多剥离 1 组
                    if trimmed_end >= 2 && &self.buf[trimmed_end - 2..trimmed_end] == b"\r\n" {
                        trimmed_end -= 2;
                    } else if trimmed_end >= 1 && self.buf[trimmed_end - 1] == b'\n' {
                        trimmed_end -= 1;
                    }
                    let body = self.buf[..trimmed_end].to_vec();
                    self.buf.drain(..next_start);
                    frames.push(validate_jpeg_frame(body)?);
                    self.state = if is_end {
                        ParserState::Finished
                    } else {
                        ParserState::ReadHeaders
                    };
                }
            }
        }
        Ok(frames)
    }

    /// 上游流正常到达 EOF 时收尾：若缓冲恰好停在无尾换行的 `--<boundary>--`（固定或无 Content-Length 末帧），补足结束判定并产出末帧。
    pub(crate) fn finish_eof(&mut self) -> Result<Vec<ValidatedJpegFrame>, MultipartError> {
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
            return self.push(b"\r\n");
        }
        Ok(Vec::new())
    }
}
