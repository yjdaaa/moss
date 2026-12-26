//! 多图层单任务 G-code 合成：共享单一 `G92` 原点与结尾 `M2`，固定按“图片雕刻 → 矢量雕刻 → 切割”顺序写出。

use super::parse::{for_each_firmware_word, for_each_word};
use laser_contracts::AirAssistCommand;
use std::fmt::Write as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LayerKind {
    Image,
    Engrave,
    Cut,
}

impl LayerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Engrave => "engrave",
            Self::Cut => "cut",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Image => "图片雕刻",
            Self::Engrave => "矢量雕刻",
            Self::Cut => "切割",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LayerBody {
    pub kind: LayerKind,
    pub power: i32,
    pub feed_rate: i32,
    pub passes: u32,
    pub laser_mode: &'static str,
    pub air: Option<AirAssistCommand>,
    pub body: Vec<String>,
}

/// 剥除注释与空行后的待发送行号区间 `[start_line, end_line)`（0-based，与发送侧 `prepare_gcode_lines` 同口径）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerSpan {
    pub kind: LayerKind,
    pub start_line: usize,
    pub end_line: usize,
}

/// 零分配判断剥除注释（括号外 `;` 后与非嵌套 `(...)`）后是否还有非空白代码字符。
#[inline]
fn has_non_empty_code(line: &str) -> bool {
    let mut in_paren = false;
    for &b in line.as_bytes() {
        if !in_paren {
            match b {
                b';' => break,
                b'(' => in_paren = true,
                _ if !b.is_ascii_whitespace() => return true,
                _ => {}
            }
        } else if b == b')' {
            in_paren = false;
        }
    }
    false
}

/// 零分配判断剥除注释并裁剪空白后是否恰好等于 `"S0"`。
#[inline]
fn stripped_eq_s0(line: &str) -> bool {
    let mut in_paren = false;
    let mut matched = 0u8;
    for &b in line.as_bytes() {
        if !in_paren {
            match b {
                b';' => break,
                b'(' => in_paren = true,
                _ if b.is_ascii_whitespace() => {
                    if matched == 1 {
                        return false;
                    }
                }
                _ => match (matched, b) {
                    (0, b'S') => matched = 1,
                    (1, b'0') => matched = 2,
                    _ => return false,
                },
            }
        } else if b == b')' {
            in_paren = false;
        }
    }
    matched == 2
}

fn body_contains_forbidden_program_control(line: &str) -> bool {
    let mut forbidden = false;
    // 必须与固件同口径分词：`G 92` / `M 2` / `M (c) 8` 固件读作 G92 / M2 / M8，严格词法 `for_each_word` 会漏过
    for_each_firmware_word(line, |letter, value| {
        if forbidden {
            return;
        }
        if (letter == b'G' && (value - 92.0).abs() < 1e-9)
            || (letter == b'M'
                && ((value - 2.0).abs() < 1e-9
                    || (value - 30.0).abs() < 1e-9
                    || (value - 7.0).abs() < 1e-9
                    || (value - 8.0).abs() < 1e-9
                    || (value - 9.0).abs() < 1e-9))
        {
            forbidden = true;
        }
    });
    forbidden
}

/// 读取程序体执行结束后的机器 `(X, Y)` 坐标（绝对毫米，y 向上），供下一层路径规划衔接起点。
/// 逆序查找最近一次出现的有限 `X` 与 `Y`，通常检查末尾 1~2 行即完成。
pub fn last_body_xy(body: &[String], initial: (f64, f64)) -> (f64, f64) {
    let mut x: Option<f64> = None;
    let mut y: Option<f64> = None;
    for line in body.iter().rev() {
        let mut line_x: Option<f64> = None;
        let mut line_y: Option<f64> = None;
        for_each_word(line, |letter, value| {
            if !value.is_finite() {
                return;
            }
            match letter {
                b'X' => line_x = Some(value),
                b'Y' => line_y = Some(value),
                _ => {}
            }
        });
        if x.is_none() {
            x = line_x;
        }
        if y.is_none() {
            y = line_y;
        }
        if x.is_some() && y.is_some() {
            break;
        }
    }
    (x.unwrap_or(initial.0), y.unwrap_or(initial.1))
}

#[inline]
fn append_gcode_line(out: &mut String, prepared_index: &mut usize, line: &str) {
    if has_non_empty_code(line) {
        *prepared_index += 1;
    }
    out.push_str(line);
    out.push('\n');
}

/// 合并 1~3 个非空图层为单份 G-code 程序，强制按 `Image → Engrave → Cut` 排序，返回完整文本与各层行号区间。
pub fn write_layered_job(
    layers: &[LayerBody],
    power_scale: Option<i32>,
) -> Result<(String, Vec<LayerSpan>), &'static str> {
    let scale = power_scale.unwrap_or(1000);
    if scale < 1 || layers.is_empty() || layers.len() > 3 {
        return Err("invalid layered job options");
    }
    let mut ordered: Vec<&LayerBody> = layers.iter().collect();
    ordered.sort_by_key(|layer| layer.kind);
    if ordered.windows(2).any(|pair| pair[0].kind == pair[1].kind) {
        return Err("duplicate layer kind in layered job");
    }
    let mut estimated_bytes = 512usize;
    let mut layer_code_counts = Vec::with_capacity(ordered.len());
    let mut layer_ends_s0 = Vec::with_capacity(ordered.len());
    for layer in &ordered {
        if layer.power < 0
            || layer.power > scale
            || layer.feed_rate < 1
            || !(1..=5).contains(&layer.passes)
            || !matches!(layer.laser_mode, "M3" | "M4")
        {
            return Err("invalid layer parameters");
        }
        let mut code_lines = 0usize;
        let mut body_bytes = 0usize;
        for line in &layer.body {
            if body_contains_forbidden_program_control(line) {
                return Err("layer body must not contain G92 or M2");
            }
            if has_non_empty_code(line) {
                code_lines += 1;
            }
            body_bytes += line.len() + 1;
        }
        if code_lines == 0 {
            return Err("layer body is empty");
        }
        let ends_with_s0 = layer
            .body
            .iter()
            .rev()
            .find(|l| has_non_empty_code(l))
            .is_some_and(|last| stripped_eq_s0(last));
        layer_code_counts.push(code_lines);
        layer_ends_s0.push(ends_with_s0);
        estimated_bytes += (body_bytes + 4) * layer.passes as usize + 128;
    }

    let mut out = String::with_capacity(estimated_bytes);
    let mut prepared_index = 0usize;

    let order_desc = ordered
        .iter()
        .map(|l| l.kind.as_str())
        .collect::<Vec<_>>()
        .join(" > ");
    let mut active_mode = ordered[0].laser_mode;
    out.push_str("; Generated by laser-core (layered job)\n");
    let _ = writeln!(out, "; GRBL laser mode expected: $30={scale}, $32=1");
    let _ = writeln!(out, "; MOSS layers: {} ({order_desc})", ordered.len());
    let any_air = ordered.iter().any(|layer| layer.air.is_some());
    for header in ["G21", "G90", "G94", "G17", "G92 X0 Y0 Z0"] {
        append_gcode_line(&mut out, &mut prepared_index, header);
    }
    if any_air {
        append_gcode_line(&mut out, &mut prepared_index, "M9");
    }
    let _ = writeln!(out, "{active_mode} S0");
    prepared_index += 1;
    append_gcode_line(&mut out, &mut prepared_index, "G0 F3000");

    let total = ordered.len();
    let mut spans = Vec::with_capacity(total);
    for (idx, layer) in ordered.iter().enumerate() {
        let air_desc = layer.air.map_or("off", AirAssistCommand::as_str);
        let _ = writeln!(
            out,
            "; LAYER {}/{total} {} power={}/{scale} feed={} passes={} air={air_desc}",
            idx + 1,
            layer.kind.as_str(),
            layer.power,
            layer.feed_rate,
            layer.passes
        );
        let start_line = prepared_index;
        if layer.laser_mode != active_mode {
            let _ = writeln!(out, "{} S0", layer.laser_mode);
            prepared_index += 1;
            active_mode = layer.laser_mode;
        }
        if let Some(cmd) = layer.air {
            append_gcode_line(&mut out, &mut prepared_index, cmd.as_str());
        }
        let ends_with_s0 = layer_ends_s0[idx];
        let code_lines_per_pass = layer_code_counts[idx];
        for _ in 0..layer.passes {
            for body_line in &layer.body {
                out.push_str(body_line);
                out.push('\n');
            }
            prepared_index += code_lines_per_pass;
            if !ends_with_s0 {
                out.push_str("S0\n");
                prepared_index += 1;
            }
        }
        if layer.air.is_some() {
            append_gcode_line(&mut out, &mut prepared_index, "M9");
        }
        let end_line = prepared_index;
        spans.push(LayerSpan {
            kind: layer.kind,
            start_line,
            end_line,
        });
    }

    out.push_str("; END\n");
    append_gcode_line(&mut out, &mut prepared_index, "M5 S0");
    if any_air {
        append_gcode_line(&mut out, &mut prepared_index, "M9");
    }
    append_gcode_line(&mut out, &mut prepared_index, "M2");

    Ok((out, spans))
}

/// 零 `Vec<String>` 紧凑多图层程序体（由写出器直接产出单块字节流、代码行数与校验标志，免百万行二次扫描）。
///
/// `code_lines` / `ends_with_s0` / 受信标志为私有字段：只能经 [`CompactLayerBody::untrusted`]（全文本词法校验）
/// 或在其上显式调用 [`CompactLayerBody::trusted_from_writer`]（跳过 `G92`/`M2`/`M30`/`M7`/`M8`/`M9` 扫描）构造，
/// 外部无法通过结构体字面量悄悄绕过程序控制门禁。
#[derive(Debug, Clone, PartialEq)]
pub struct CompactLayerBody {
    pub kind: LayerKind,
    pub power: i32,
    pub feed_rate: i32,
    pub passes: u32,
    pub laser_mode: &'static str,
    pub air: Option<AirAssistCommand>,
    pub body_bytes: Vec<u8>,
    code_lines: usize,
    ends_with_s0: bool,
    /// `true` 表示由 `laser-core` 写出器直接生成（保证不含程序控制指令），跳过全文本词法校验。
    trusted_generated: bool,
}

impl CompactLayerBody {
    /// 任意来源的程序体：写出时逐行用固件同口径分词扫描，含 `G92`/`M2`/`M30`/`M7`/`M8`/`M9` 即拒绝，行数与 `S0` 结尾由扫描得出。
    pub fn untrusted(
        kind: LayerKind,
        power: i32,
        feed_rate: i32,
        passes: u32,
        laser_mode: &'static str,
        air: Option<AirAssistCommand>,
        body_bytes: Vec<u8>,
    ) -> Self {
        Self {
            kind,
            power,
            feed_rate,
            passes,
            laser_mode,
            air,
            body_bytes,
            code_lines: 0,
            ends_with_s0: false,
            trusted_generated: false,
        }
    }

    /// 声明程序体是 `laser-core` 写出器（`write_steps_body_with_analysis` / 光栅层体写出器）的原始输出，
    /// 并沿用写出器同时产出的 `code_lines` / `ends_with_s0`。**只能传写出器自己返回的值**：
    /// 受信路径不再扫描程序控制指令，也不核对这两个统计量（调试构建仍会断言不含程序控制指令）。
    #[must_use]
    pub fn trusted_from_writer(mut self, code_lines: usize, ends_with_s0: bool) -> Self {
        self.code_lines = code_lines;
        self.ends_with_s0 = ends_with_s0;
        self.trusted_generated = true;
        self
    }
}

/// 合并 1~3 个紧凑非空图层为单份 G-code 程序，产出文本与 [`write_layered_job`] 逐字节一致，
/// 同时直接返回精确非空总行数（免整包再扫）。
pub fn write_layered_job_compact(
    layers: &[CompactLayerBody],
    power_scale: Option<i32>,
) -> Result<(String, Vec<LayerSpan>, usize), &'static str> {
    write_layered_job_compact_with_modal(layers, power_scale, false)
}

/// 同 [`write_layered_job_compact`]，可选在文件头写入实验性紧缩模态 v2 格式标记（`compact_modal=true` 时生效，默认 `false` 与旧输出逐字节一致）。
pub fn write_layered_job_compact_with_modal(
    layers: &[CompactLayerBody],
    power_scale: Option<i32>,
    compact_modal: bool,
) -> Result<(String, Vec<LayerSpan>, usize), &'static str> {
    write_layered_job_compact_at_head(layers, power_scale, compact_modal, None)
}

/// 同 [`write_layered_job_compact_with_modal`]，额外支持 `head_origin`：
/// - `None`：左下角 `(0, 0)`，写 `G92 X0 Y0 Z0`，结尾 `M5 S0` / 可选 `M9` / `M2`（与旧输出逐字节一致）；
/// - `Some((sx, sy))`：开头写 `G92 X{sx:.3} Y{sy:.3} Z0`，结尾 `M5 S0` / 可选 `M9` 后关光 `G0 X{sx:.3} Y{sy:.3}` 回起点再 `M2`。
pub fn write_layered_job_compact_at_head(
    layers: &[CompactLayerBody],
    power_scale: Option<i32>,
    compact_modal: bool,
    head_origin: Option<(f64, f64)>,
) -> Result<(String, Vec<LayerSpan>, usize), &'static str> {
    let head = head_origin.map(super::normalize_head_origin).transpose()?;
    let scale = power_scale.unwrap_or(1000);
    if scale < 1 || layers.is_empty() || layers.len() > 3 {
        return Err("invalid layered job options");
    }
    let mut ordered: Vec<&CompactLayerBody> = layers.iter().collect();
    ordered.sort_by_key(|layer| layer.kind);
    if ordered.windows(2).any(|pair| pair[0].kind == pair[1].kind) {
        return Err("duplicate layer kind in layered job");
    }
    let mut estimated_bytes = 512usize;
    let mut layer_code_counts = Vec::with_capacity(ordered.len());
    let mut layer_ends_s0 = Vec::with_capacity(ordered.len());
    let mut layer_non_empty_lines = Vec::with_capacity(ordered.len());
    for layer in &ordered {
        if layer.power < 0
            || layer.power > scale
            || layer.feed_rate < 1
            || !(1..=5).contains(&layer.passes)
            || !matches!(layer.laser_mode, "M3" | "M4")
        {
            return Err("invalid layer parameters");
        }
        let body_str =
            std::str::from_utf8(&layer.body_bytes).map_err(|_| "layer body is not valid UTF-8")?;
        let (code_lines, ends_with_s0, non_empty_lines) = if layer.trusted_generated {
            if layer.code_lines == 0 {
                return Err("layer body is empty");
            }
            debug_assert!(
                !body_str
                    .lines()
                    .any(body_contains_forbidden_program_control),
                "受信写出器输出不应含程序控制指令"
            );
            (layer.code_lines, layer.ends_with_s0, layer.code_lines)
        } else {
            let mut code = 0usize;
            let mut non_empty = 0usize;
            let mut last_code_s0 = false;
            for line in body_str.lines() {
                if !line.trim().is_empty() {
                    non_empty += 1;
                }
                if body_contains_forbidden_program_control(line) {
                    return Err("layer body must not contain G92 or M2");
                }
                if has_non_empty_code(line) {
                    code += 1;
                    last_code_s0 = stripped_eq_s0(line);
                }
            }
            if code == 0 {
                return Err("layer body is empty");
            }
            (code, last_code_s0, non_empty)
        };
        layer_code_counts.push(code_lines);
        layer_ends_s0.push(ends_with_s0);
        layer_non_empty_lines.push(non_empty_lines);
        estimated_bytes += (layer.body_bytes.len() + 4) * layer.passes as usize + 128;
    }

    let mut out = String::with_capacity(estimated_bytes);
    let mut prepared_index = 0usize;
    let mut total_non_empty_lines = 0usize;

    let order_desc = ordered
        .iter()
        .map(|l| l.kind.as_str())
        .collect::<Vec<_>>()
        .join(" > ");
    let mut active_mode = ordered[0].laser_mode;
    out.push_str("; Generated by laser-core (layered job)\n");
    let _ = writeln!(out, "; GRBL laser mode expected: $30={scale}, $32=1");
    let _ = writeln!(out, "; MOSS layers: {} ({order_desc})", ordered.len());
    total_non_empty_lines += 3;
    if compact_modal {
        out.push_str("; Format: compact-modal-v2 (experimental)\n");
        total_non_empty_lines += 1;
    }
    let any_air = ordered.iter().any(|layer| layer.air.is_some());
    let g92_line = match head {
        None => "G92 X0 Y0 Z0".to_owned(),
        Some((sx, sy)) => format!("G92 X{sx:.3} Y{sy:.3} Z0"),
    };
    for header in ["G21", "G90", "G94", "G17", g92_line.as_str()] {
        append_gcode_line(&mut out, &mut prepared_index, header);
        total_non_empty_lines += 1;
    }
    if any_air {
        append_gcode_line(&mut out, &mut prepared_index, "M9");
        total_non_empty_lines += 1;
    }
    let _ = writeln!(out, "{active_mode} S0");
    prepared_index += 1;
    total_non_empty_lines += 1;
    append_gcode_line(&mut out, &mut prepared_index, "G0 F3000");
    total_non_empty_lines += 1;

    let total = ordered.len();
    let mut spans = Vec::with_capacity(total);
    for (idx, layer) in ordered.iter().enumerate() {
        let air_desc = layer.air.map_or("off", AirAssistCommand::as_str);
        let _ = writeln!(
            out,
            "; LAYER {}/{total} {} power={}/{scale} feed={} passes={} air={air_desc}",
            idx + 1,
            layer.kind.as_str(),
            layer.power,
            layer.feed_rate,
            layer.passes
        );
        total_non_empty_lines += 1;
        let start_line = prepared_index;
        if layer.laser_mode != active_mode {
            let _ = writeln!(out, "{} S0", layer.laser_mode);
            prepared_index += 1;
            total_non_empty_lines += 1;
            active_mode = layer.laser_mode;
        }
        if let Some(cmd) = layer.air {
            append_gcode_line(&mut out, &mut prepared_index, cmd.as_str());
            total_non_empty_lines += 1;
        }
        let ends_with_s0 = layer_ends_s0[idx];
        let code_lines_per_pass = layer_code_counts[idx];
        let non_empty_per_pass = layer_non_empty_lines[idx];
        let body_str = std::str::from_utf8(&layer.body_bytes).expect("validated UTF-8 layer body");
        let needs_trailing_nl = !body_str.is_empty() && !body_str.ends_with('\n');
        for _ in 0..layer.passes {
            out.push_str(body_str);
            if needs_trailing_nl {
                out.push('\n');
            }
            prepared_index += code_lines_per_pass;
            total_non_empty_lines += non_empty_per_pass;
            if !ends_with_s0 {
                out.push_str("S0\n");
                prepared_index += 1;
                total_non_empty_lines += 1;
            }
        }
        if layer.air.is_some() {
            append_gcode_line(&mut out, &mut prepared_index, "M9");
            total_non_empty_lines += 1;
        }
        let end_line = prepared_index;
        spans.push(LayerSpan {
            kind: layer.kind,
            start_line,
            end_line,
        });
    }

    out.push_str("; END\n");
    total_non_empty_lines += 1;
    append_gcode_line(&mut out, &mut prepared_index, "M5 S0");
    total_non_empty_lines += 1;
    if any_air {
        append_gcode_line(&mut out, &mut prepared_index, "M9");
        total_non_empty_lines += 1;
    }
    if let Some((sx, sy)) = head {
        let ret = format!("G0 X{sx:.3} Y{sy:.3}");
        append_gcode_line(&mut out, &mut prepared_index, &ret);
        total_non_empty_lines += 1;
    }
    append_gcode_line(&mut out, &mut prepared_index, "M2");
    total_non_empty_lines += 1;

    Ok((out, spans, total_non_empty_lines))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gcode::parse::words;
    use crate::gcode::{
        RasterWriterOptions, Step, WriterOptions, generate_framing_gcode,
        generate_outline_framing_gcode, generate_paths_framing_gcode, write_grayscale_raster,
        write_outline, write_raster, write_raster_body, write_steps, write_steps_body,
    };

    fn strip_comment(line: &str) -> String {
        let mut out = String::new();
        let mut in_paren = false;
        for ch in line.chars() {
            if !in_paren {
                match ch {
                    ';' => break,
                    '(' => in_paren = true,
                    _ => out.push(ch),
                }
            } else if ch == ')' {
                in_paren = false;
            }
        }
        out.trim().to_string()
    }

    fn sample_layers() -> (LayerBody, LayerBody, LayerBody) {
        let bitmap = vec![vec![0_u8, 0, 255], vec![255, 0, 0]];
        let raster_plan =
            crate::raster::raster_plan_with_direction(&bitmap, "horizontal", "scanline").unwrap();
        let image_body = write_raster_body(
            &raster_plan,
            3,
            2,
            &RasterWriterOptions {
                pixel_size_mm: 0.5,
                overscan_mm: 1.0,
                work_area_width_mm: 50.0,
                work_area_height_mm: 50.0,
                power: 300,
                feed_rate: 3000,
                laser_mode: "M4",
                snake_scan: true,
                material: None,
                safety_note: None,
                power_scale: Some(1000),
                dot_width_mm: 0.0,
                scan_offset_mm: 0.0,
                origin_offset_mm: (2.0, 4.0),
                compact_modal: false,
            },
        )
        .unwrap();

        let engrave_body = write_steps_body(
            &[
                Step::Travel((5.0, 5.0)),
                Step::Burn((15.0, 5.0)),
                Step::Burn((15.0, 10.0)),
            ],
            &WriterOptions {
                width_mm: 30.0,
                height_mm: 30.0,
                power: 450,
                feed_rate: 1800,
                auto_close: false,
                laser_mode: "M4",
                power_scale: Some(1000),
            },
        )
        .unwrap();

        let cut_body = write_steps_body(
            &[
                Step::Travel((1.0, 1.0)),
                Step::Burn((29.0, 1.0)),
                Step::Burn((29.0, 29.0)),
                Step::Burn((1.0, 29.0)),
                Step::Burn((1.0, 1.0)),
            ],
            &WriterOptions {
                width_mm: 30.0,
                height_mm: 30.0,
                power: 750,
                feed_rate: 400,
                auto_close: false,
                laser_mode: "M4",
                power_scale: Some(1000),
            },
        )
        .unwrap();

        (
            LayerBody {
                kind: LayerKind::Image,
                power: 300,
                feed_rate: 3000,
                passes: 1,
                laser_mode: "M4",
                air: None,
                body: image_body,
            },
            LayerBody {
                kind: LayerKind::Engrave,
                power: 450,
                feed_rate: 1800,
                passes: 1,
                laser_mode: "M4",
                air: None,
                body: engrave_body,
            },
            LayerBody {
                kind: LayerKind::Cut,
                power: 750,
                feed_rate: 400,
                passes: 2,
                laser_mode: "M4",
                air: None,
                body: cut_body,
            },
        )
    }

    #[test]
    fn legacy_writers_byte_identical() {
        let writer_opts = WriterOptions {
            width_mm: 20.0,
            height_mm: 15.0,
            power: 420,
            feed_rate: 1200,
            auto_close: true,
            laser_mode: "M4",
            power_scale: Some(1000),
        };
        let outline = write_outline(
            &vec![vec![(2.0, 3.0), (12.0, 3.0), (12.0, 10.0)]],
            &writer_opts,
        )
        .unwrap();
        assert_eq!(
            outline,
            concat!(
                "; Generated by laser-core\n",
                "; GRBL laser mode expected: $30=1000, $32=1\n",
                "G21\n",
                "G90\n",
                "G94\n",
                "G17\n",
                "G92 X0 Y0 Z0\n",
                "M4 S0\n",
                "G0 F3000\n",
                "G0 X2.000 Y12.000\n",
                "G1 X12.000 Y12.000 S420 F1200\n",
                "G1 X12.000 Y5.000 S420\n",
                "G1 X2.000 Y12.000 S420\n",
                "S0\n",
                "M5\n",
                "M2\n",
            )
        );

        let steps = write_steps(
            &[
                Step::Travel((1.0, 2.0)),
                Step::Coast((2.0, 2.0)),
                Step::Burn((8.0, 2.0)),
                Step::Coast((9.0, 2.0)),
            ],
            &WriterOptions {
                auto_close: false,
                ..writer_opts
            },
        )
        .unwrap();
        assert_eq!(
            steps,
            concat!(
                "; Generated by laser-core (vector plan)\n",
                "; GRBL laser mode expected: $30=1000, $32=1\n",
                "G21\n",
                "G90\n",
                "G94\n",
                "G17\n",
                "G92 X0 Y0 Z0\n",
                "M4 S0\n",
                "G0 F3000\n",
                "G0 X1.000 Y13.000\n",
                "G1 X2.000 Y13.000 S0 F1200\n",
                "G1 X8.000 Y13.000 S420\n",
                "G1 X9.000 Y13.000 S0\n",
                "M5\n",
                "M2\n",
            )
        );

        let bitmap = vec![vec![0_u8, 0, 255], vec![255, 0, 0]];
        let plan =
            crate::raster::raster_plan_with_direction(&bitmap, "horizontal", "scanline").unwrap();
        let raster_opts = RasterWriterOptions {
            pixel_size_mm: 0.2,
            overscan_mm: 1.0,
            work_area_width_mm: 100.0,
            work_area_height_mm: 100.0,
            power: 500,
            feed_rate: 2400,
            laser_mode: "M4",
            snake_scan: true,
            material: Some("椴木".into()),
            safety_note: Some("ok".into()),
            power_scale: Some(1000),
            dot_width_mm: 0.0,
            scan_offset_mm: 0.0,
            origin_offset_mm: (0.0, 0.0),
            compact_modal: false,
        };
        let raster = write_raster(&plan, 3, 2, &raster_opts).unwrap();
        assert_eq!(
            raster,
            concat!(
                "; Generated by ai-laser-gcode-nc\n",
                "; GRBL laser mode expected: $30=1000, $32=1\n",
                "; Material: 椴木; note: ok\n",
                "; Raster mode: black/white dithered scan\n",
                "G21\n",
                "G90\n",
                "G94\n",
                "G17\n",
                "G92 X0 Y0 Z0\n",
                "M4 S0\n",
                "G0 F3000\n",
                "G0 X0.200 Y0.000\n",
                "G1 X1.200 S0 F2400\n",
                "G1 X1.600 S500\n",
                "G1 X2.600 S0\n",
                "G0 X2.400 Y0.200\n",
                "G1 X1.400 S0\n",
                "G1 X1.000 S500\n",
                "G1 X0.000 S0\n",
                "M5\n",
                "M2\n",
            )
        );

        let gray = write_grayscale_raster(
            &[vec![0, 2, 1], vec![1, 0, 2]],
            &[0, 300, 500],
            &raster_opts,
        )
        .unwrap();
        assert_eq!(
            gray,
            concat!(
                "; Generated by ai-laser-gcode-nc\n",
                "; GRBL laser mode expected: $30=1000, $32=1\n",
                "; Material: 椴木; note: ok\n",
                "; Raster mode: grayscale variable power (3 levels)\n",
                "G21\n",
                "G90\n",
                "G94\n",
                "G17\n",
                "G92 X0 Y0 Z0\n",
                "M4 S0\n",
                "G0 F3000\n",
                "G0 X0.000 Y0.000\n",
                "G1 X1.000 S0 F2400\n",
                "G1 X1.200 S300\n",
                "G1 X1.400 S0\n",
                "G1 X1.600 S500\n",
                "G1 X2.600 S0\n",
                "G0 X2.600 Y0.200\n",
                "G1 X1.600 S0\n",
                "G1 X1.400 S300\n",
                "G1 X1.200 S500\n",
                "G1 X0.200 S0\n",
                "M5\n",
                "M2\n",
            )
        );
    }

    #[test]
    fn layered_job_single_g92_and_m2_last() {
        let (image, engrave, cut) = sample_layers();
        let (gcode, spans) = write_layered_job(&[image, engrave, cut], Some(1000)).unwrap();
        let code_lines: Vec<String> = gcode
            .lines()
            .map(strip_comment)
            .filter(|l| !l.is_empty())
            .collect();
        let g92_positions: Vec<usize> = code_lines
            .iter()
            .enumerate()
            .filter_map(|(i, l)| l.starts_with("G92").then_some(i))
            .collect();
        let first_move = code_lines
            .iter()
            .position(|l| l.starts_with("G0 X") || l.starts_with("G1 "))
            .unwrap();
        assert_eq!(g92_positions.len(), 1, "只能有一行 G92: {g92_positions:?}");
        assert!(g92_positions[0] < first_move, "G92 必须在首条运动之前");

        let m2_positions: Vec<usize> = code_lines
            .iter()
            .enumerate()
            .filter_map(|(i, l)| (l == "M2").then_some(i))
            .collect();
        assert_eq!(
            m2_positions,
            vec![code_lines.len() - 1],
            "M2 只能出现在最后一行"
        );
        assert_eq!(spans.len(), 3);
        assert!(spans[0].start_line < spans[0].end_line);
        assert_eq!(spans[0].end_line, spans[1].start_line);
        assert_eq!(spans[1].end_line, spans[2].start_line);
        assert!(spans[2].end_line < code_lines.len());
        assert!(
            !code_lines
                .iter()
                .any(|l| matches!(l.as_str(), "M7" | "M8" | "M9")),
            "没有任何层启用气泵时整份文件不得出现 M7/M8/M9: {code_lines:?}"
        );
        assert_eq!(
            &code_lines[code_lines.len() - 2..],
            &["M5 S0".to_string(), "M2".to_string()],
            "未启用气泵时结尾应为 M5 S0 / M2"
        );
    }

    #[test]
    fn layered_job_order_image_engrave_cut() {
        let (image, engrave, cut) = sample_layers();
        // 故意倒序传入，断言写出器强制排为 image -> engrave -> cut
        let (gcode, spans) = write_layered_job(&[cut, engrave, image], Some(1000)).unwrap();
        assert_eq!(
            spans.iter().map(|s| s.kind).collect::<Vec<_>>(),
            vec![LayerKind::Image, LayerKind::Engrave, LayerKind::Cut]
        );
        let first_burn_with = |s_token: &str| {
            gcode
                .lines()
                .position(|l| l.starts_with("G1 ") && l.contains(s_token))
                .unwrap()
        };
        let first_image = first_burn_with("S300");
        let first_engrave = first_burn_with("S450");
        let first_cut = first_burn_with("S750");
        assert!(
            first_image < first_engrave,
            "{first_image} vs {first_engrave}"
        );
        assert!(first_engrave < first_cut, "{first_engrave} vs {first_cut}");
    }

    #[test]
    fn layered_job_first_g1_of_each_layer_has_feed_and_per_layer_s_values_match_power() {
        let (image, engrave, cut) = sample_layers();
        let (gcode, spans) = write_layered_job(&[image, engrave, cut], Some(1000)).unwrap();
        let code_lines: Vec<String> = gcode
            .lines()
            .map(strip_comment)
            .filter(|l| !l.is_empty())
            .collect();

        for (span, expected_feed, expected_power) in [
            (spans[0], "F3000", 300),
            (spans[1], "F1800", 450),
            (spans[2], "F400", 750),
        ] {
            let slice = &code_lines[span.start_line..span.end_line];
            assert!(
                slice[0].starts_with("G0 "),
                "每层首行必须是关光快移 G0: {:?}",
                slice[0]
            );
            let first_g1 = slice
                .iter()
                .find(|l| l.starts_with("G1 "))
                .expect("层内应有 G1");
            assert!(
                first_g1.contains(expected_feed),
                "层首个 G1 必须携带 {expected_feed}: {first_g1}"
            );
            let lit_powers: Vec<i32> = slice
                .iter()
                .filter_map(|l| {
                    words(l)
                        .into_iter()
                        .find_map(|(k, v)| (k == 'S' && v > 0.0).then_some(v as i32))
                })
                .collect();
            assert!(!lit_powers.is_empty());
            assert!(
                lit_powers.iter().all(|&p| p == expected_power),
                "层内出光 S 值应等于 {expected_power}: {lit_powers:?}"
            );
        }
    }

    #[test]
    fn passes_repeat_layer_body_without_origin_return() {
        let (_, engrave, cut) = sample_layers();
        let mut engrave_two = engrave;
        engrave_two.passes = 2;
        let (gcode, spans) = write_layered_job(&[engrave_two, cut], Some(1000)).unwrap();
        let code_lines: Vec<String> = gcode
            .lines()
            .map(strip_comment)
            .filter(|l| !l.is_empty())
            .collect();

        let engrave_slice = &code_lines[spans[0].start_line..spans[0].end_line];
        assert!(
            !engrave_slice.iter().any(|l| l == "M5" || l == "G0 X0 Y0"),
            "层内遍间不得回原点或关主轴: {engrave_slice:?}"
        );
        let engrave_burns = engrave_slice.iter().filter(|l| l.contains("S450")).count();
        assert_eq!(engrave_burns, 4, "2 段出光 × 2 遍 = 4 段");

        let last_engrave_burn = code_lines.iter().rposition(|l| l.contains("S450")).unwrap();
        let first_cut_burn = code_lines.iter().position(|l| l.contains("S750")).unwrap();
        assert!(
            last_engrave_burn < first_cut_burn,
            "第 1 层全部遍数完成后才进入下一层"
        );
    }

    #[test]
    fn raster_origin_offset_shifts_all_xy() {
        let bitmap = vec![vec![0_u8, 0, 255], vec![255, 0, 0]];
        let plan =
            crate::raster::raster_plan_with_direction(&bitmap, "horizontal", "scanline").unwrap();
        let base_opts = RasterWriterOptions {
            pixel_size_mm: 0.5,
            overscan_mm: 1.0,
            work_area_width_mm: 200.0,
            work_area_height_mm: 200.0,
            power: 600,
            feed_rate: 2000,
            laser_mode: "M4",
            snake_scan: true,
            material: None,
            safety_note: None,
            power_scale: Some(1000),
            dot_width_mm: 0.0,
            scan_offset_mm: 0.0,
            origin_offset_mm: (0.0, 0.0),
            compact_modal: false,
        };
        let shifted_opts = RasterWriterOptions {
            origin_offset_mm: (12.5, 7.25),
            ..base_opts.clone()
        };

        let collect_coords = |text: &str, axis: char| -> Vec<f64> {
            text.lines()
                .filter(|l| l.starts_with("G0 X") || l.starts_with("G1 "))
                .flat_map(|l| {
                    words(l)
                        .into_iter()
                        .filter_map(|(k, v)| (k == axis).then_some(v))
                })
                .collect()
        };

        let base_bw = write_raster(&plan, 3, 2, &base_opts).unwrap();
        let shifted_bw = write_raster(&plan, 3, 2, &shifted_opts).unwrap();
        for (a, b) in collect_coords(&base_bw, 'X')
            .into_iter()
            .zip(collect_coords(&shifted_bw, 'X'))
        {
            assert!(((b - a) - 12.5).abs() < 1e-6, "{a} -> {b}");
        }
        for (a, b) in collect_coords(&base_bw, 'Y')
            .into_iter()
            .zip(collect_coords(&shifted_bw, 'Y'))
        {
            assert!(((b - a) - 7.25).abs() < 1e-6, "{a} -> {b}");
        }

        let levels = vec![vec![0, 2, 1], vec![1, 0, 2]];
        let table = [0, 300, 600];
        let base_gray = write_grayscale_raster(&levels, &table, &base_opts).unwrap();
        let shifted_gray = write_grayscale_raster(&levels, &table, &shifted_opts).unwrap();
        for (a, b) in collect_coords(&base_gray, 'X')
            .into_iter()
            .zip(collect_coords(&shifted_gray, 'X'))
        {
            assert!(((b - a) - 12.5).abs() < 1e-6, "{a} -> {b}");
        }
        for (a, b) in collect_coords(&base_gray, 'Y')
            .into_iter()
            .zip(collect_coords(&shifted_gray, 'Y'))
        {
            assert!(((b - a) - 7.25).abs() < 1e-6, "{a} -> {b}");
        }
    }

    #[test]
    fn framing_writers_never_emit_coolant_or_power() {
        let box_gcode = generate_framing_gcode(0.0, 0.0, 50.0, 40.0, 2000, 0).unwrap();
        let hull_gcode =
            generate_outline_framing_gcode(&[(0.0, 0.0), (50.0, 0.0), (25.0, 40.0)], 2000, 0)
                .unwrap();
        let paths_gcode =
            generate_paths_framing_gcode(&vec![vec![(0.0, 0.0), (30.0, 20.0)]], 40.0, 2000, 0)
                .unwrap();
        for gcode in [&box_gcode, &hull_gcode, &paths_gcode] {
            for line in gcode.lines() {
                for (letter, value) in words(line) {
                    if letter == 'M' {
                        assert!(
                            !matches!(value as i32, 3 | 7 | 8),
                            "走边框不得输出 M3/M7/M8: {line}"
                        );
                    }
                    if letter == 'S' {
                        assert_eq!(value, 0.0, "power=0 走边框不得出光: {line}");
                    }
                }
            }
        }
    }

    #[test]
    fn layered_job_air_assist_positions_header_footer_and_m7_support() {
        let (image, engrave, mut cut) = sample_layers();
        cut.air = Some(AirAssistCommand::M8);
        let (gcode, spans) = write_layered_job(&[image, engrave, cut], Some(1000)).unwrap();
        let code_lines: Vec<String> = gcode
            .lines()
            .map(strip_comment)
            .filter(|l| !l.is_empty())
            .collect();

        // 文件头固定写 M9（在 G92 之后、首条运动之前）；文件尾固定为 M5 S0 / M9 / M2
        assert_eq!(code_lines[4], "G92 X0 Y0 Z0");
        assert_eq!(code_lines[5], "M9");
        let n = code_lines.len();
        assert_eq!(
            &code_lines[n - 3..],
            &["M5 S0".to_string(), "M9".to_string(), "M2".to_string()],
            "文件尾必须固定为 M5 S0 / M9 / M2"
        );

        // 雕刻层 air=None 不出现 M7/M8；切割层关光后、第一次 G0 空走前写 M8，全部 2 遍结束写 M9
        let image_slice = &code_lines[spans[0].start_line..spans[0].end_line];
        let engrave_slice = &code_lines[spans[1].start_line..spans[1].end_line];
        assert!(
            !image_slice
                .iter()
                .chain(engrave_slice.iter())
                .any(|l| matches!(l.as_str(), "M7" | "M8" | "M9")),
            "未开气泵的雕刻层内不得写冷却指令"
        );
        assert_eq!(
            engrave_slice.last().map(String::as_str),
            Some("S0"),
            "进入开气泵层前上一层末尾必须已关光 S0"
        );

        let cut_slice = &code_lines[spans[2].start_line..spans[2].end_line];
        assert_eq!(cut_slice[0], "M8", "气泵层首行必须先开气泵 M8");
        assert!(
            cut_slice[1].starts_with("G0 "),
            "开气泵后紧跟该层第一次 G0 空走: {:?}",
            cut_slice[1]
        );
        assert_eq!(
            cut_slice.iter().filter(|l| l.as_str() == "M8").count(),
            1,
            "多遍切割层只在进入该层时开一次 M8"
        );
        assert_eq!(
            cut_slice.iter().filter(|l| l.as_str() == "M9").count(),
            1,
            "多遍切割层只在全部遍数完成后关一次 M9"
        );
        assert_eq!(cut_slice[cut_slice.len() - 2], "S0");
        assert_eq!(cut_slice[cut_slice.len() - 1], "M9");

        // M7 机器（mist_pin）输出 M7 并在层尾与文件尾各写 M9
        let (_, mut engrave_m7, mut cut_m7) = sample_layers();
        engrave_m7.air = Some(AirAssistCommand::M7);
        cut_m7.air = Some(AirAssistCommand::M7);
        let (m7_gcode, m7_spans) = write_layered_job(&[engrave_m7, cut_m7], Some(1000)).unwrap();
        let m7_lines: Vec<String> = m7_gcode
            .lines()
            .map(strip_comment)
            .filter(|l| !l.is_empty())
            .collect();
        let coolant_seq: Vec<&str> = m7_lines
            .iter()
            .map(String::as_str)
            .filter(|l| matches!(*l, "M7" | "M8" | "M9"))
            .collect();
        assert_eq!(
            coolant_seq,
            vec!["M9", "M7", "M9", "M7", "M9", "M9"],
            "头 M9 -> 雕刻层 M7..M9 -> 切割层 M7..M9 -> 尾 M9: {coolant_seq:?}"
        );
        for span in m7_spans {
            let s = &m7_lines[span.start_line..span.end_line];
            assert_eq!(s.first().map(String::as_str), Some("M7"));
            assert_eq!(s.last().map(String::as_str), Some("M9"));
        }
    }

    #[test]
    fn forbidden_program_control_uses_firmware_tokenization() {
        // 固件读作 G92 / M2 / M30 / M7 / M8 / M9 的写法，严格词法读不到，必须同样拒绝
        for evil in [
            "G92 X0 Y0",
            "G 92 X0",
            "g\t92 X0",
            "G (c) 92 X0",
            "M2",
            "M 2",
            "M (c) 2",
            "M 30",
            "M7",
            "M 8",
            "M (c) 8",
            "M\t9",
            "G1 X1 M 8",
        ] {
            assert!(
                body_contains_forbidden_program_control(evil),
                "应拒绝 {evil:?}"
            );
            let layer = CompactLayerBody::untrusted(
                LayerKind::Engrave,
                500,
                1000,
                1,
                "M4",
                None,
                format!("G1 X1 S500\n{evil}\nS0\n").into_bytes(),
            );
            assert!(
                write_layered_job_compact(&[layer], Some(1000)).is_err(),
                "紧凑路径应拒绝 {evil:?}"
            );
        }
        // 注释里的字样与普通运动行照常放行（M 后无合法数字、Mx 等）
        for fine in ["G1 X1 Y2 S500", "(M2) G1 X1", "; M2", "G1 X92", "G0 X2 Y30"] {
            assert!(
                !body_contains_forbidden_program_control(fine),
                "不应拒绝 {fine:?}"
            );
        }
    }

    #[test]
    fn compact_layer_defaults_to_untrusted_scan() {
        let clean = CompactLayerBody::untrusted(
            LayerKind::Engrave,
            500,
            1000,
            1,
            "M4",
            None,
            b"(Layer 1; cut) G1 X1 S500\n(end; off) S0\n".to_vec(),
        );
        let (gcode, spans, lines) = write_layered_job_compact(&[clean], Some(1000)).unwrap();
        assert_eq!(spans.len(), 1);
        assert_eq!(
            spans[0].end_line - spans[0].start_line,
            2,
            "括号注释内含 `;` 时代码行计数与结尾 S0 识别不得截断失真: {gcode}"
        );
        assert!(lines > 0 && gcode.contains("G1 X1 S500"));
    }
}
