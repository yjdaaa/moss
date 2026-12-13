//! G-code 文本解析：零分配单遍字段扫描、移动、运动范围、运动段与功率标尺。

use super::Move;
use std::f64::consts::TAU;
use std::fmt::Write;

const POW10_F64: [f64; 10] = [
    1.0,
    10.0,
    100.0,
    1_000.0,
    10_000.0,
    100_000.0,
    1_000_000.0,
    10_000_000.0,
    100_000_000.0,
    1_000_000_000.0,
];

/// 快速 ASCII 浮点解析：当总有效数字 ≤ 15 位且小数 ≤ 9 位时，`(m as f64) / 10^k` 由 IEEE-754 单次正确舍入
/// 定理保证与 `str::parse::<f64>()` 0 ULP 逐位一致；科学计数法或超长数字自动回退标准解析。
#[inline]
fn parse_fast_f64(bytes: &[u8]) -> Option<f64> {
    if bytes.is_empty() {
        return None;
    }
    let mut i = 0usize;
    let neg = match bytes[0] {
        b'-' => {
            i = 1;
            true
        }
        b'+' => {
            i = 1;
            false
        }
        _ => false,
    };
    if i == bytes.len() {
        return None;
    }
    let mut mantissa: u64 = 0;
    let mut digits = 0usize;
    let mut frac_digits = 0usize;
    let mut seen_dot = false;
    let mut fast_ok = true;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_digit() {
            let d = u64::from(b - b'0');
            if digits < 15 {
                mantissa = mantissa * 10 + d;
                digits += 1;
                if seen_dot {
                    frac_digits += 1;
                    if frac_digits > 9 {
                        fast_ok = false;
                        break;
                    }
                }
            } else {
                fast_ok = false;
                break;
            }
        } else if b == b'.' && !seen_dot {
            seen_dot = true;
        } else {
            fast_ok = false;
            break;
        }
        i += 1;
    }
    if fast_ok && digits > 0 {
        let v = (mantissa as f64) / POW10_F64[frac_digits];
        return Some(if neg { -v } else { v });
    }
    std::str::from_utf8(bytes).ok()?.parse::<f64>().ok()
}

/// 零堆分配逐词扫描单行 G-code，与固件同口径（等价于 [`for_each_firmware_word`]）。
///
/// 常见的“字母紧跟数字、词间只有空白”的行走单遍快速路径；遇到字母后有空白、括号注释、`$` 系统命令、
/// 数字后紧跟符号等固件会另行解读的写法，整行改用 [`for_each_firmware_word`]，保证门禁、预览与固件读到同一组词
/// （`G1 X 500` 固件读作 X500，严格词法曾漏读，导致行程门禁放行越界刀路）。
#[inline]
pub fn for_each_word(line: &str, mut visit: impl FnMut(u8, f64)) {
    const CAP: usize = 16;
    let mut letters = [0_u8; CAP];
    let mut values = [0.0_f64; CAP];
    match simple_line_words(line, &mut letters, &mut values) {
        Some(count) => {
            for k in 0..count {
                visit(letters[k], values[k]);
            }
        }
        None => for_each_firmware_word(line, visit),
    }
}

/// 快速路径：只接受 `字母[+-]数字[.数字]` 词与空白分隔、可选 `;` 行尾注释的行；任何固件可能另行解读的写法返回
/// `None` 交由固件同口径扫描。返回写入的词数。
#[inline]
fn simple_line_words(line: &str, letters: &mut [u8], values: &mut [f64]) -> Option<usize> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut count = 0usize;
    let mut i = 0usize;
    while i < len && bytes[i] <= b' ' {
        i += 1;
    }
    if i < len && bytes[i] == b'$' {
        return None;
    }
    while i < len {
        let b = bytes[i];
        if b == b';' {
            break;
        }
        if b <= b' ' {
            i += 1;
            continue;
        }
        if !b.is_ascii_alphabetic() {
            return None;
        }
        let letter = b.to_ascii_uppercase();
        i += 1;
        let start = i;
        if i < len && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let mut digits = 0usize;
        let mut saw_dot = false;
        while i < len {
            let c = bytes[i];
            if c.is_ascii_digit() {
                digits += 1;
            } else if c == b'.' && !saw_dot {
                saw_dot = true;
            } else {
                break;
            }
            i += 1;
        }
        if digits == 0 || digits > 15 {
            return None;
        }
        // 数字之后只能是行尾、`;`、下一个字母，或空白后再接这三者；否则（如 `X1 0`、`X1(c)0`、`X1-2`）交给固件口径
        let mut next = i;
        while next < len && bytes[next] <= b' ' {
            next += 1;
        }
        if next < len && bytes[next] != b';' && !bytes[next].is_ascii_alphabetic() {
            return None;
        }
        let value = parse_fast_f64(&bytes[start..i]).filter(|v| v.is_finite())?;
        if count == letters.len() {
            return None;
        }
        letters[count] = letter;
        values[count] = value;
        count += 1;
        i = next;
    }
    Some(count)
}

/// 零堆分配固件同口径词法扫描（严格对齐 `strip_gcode_comments` + `resume::parse_gcode_words`：
/// 括号外 `;` 结束整行、非嵌套 `(...)` 在首个 `)` 结束注释、忽略 `$` 系统命令行、
/// 容忍词内空白/内联注释拆分数字如 `M (c) 3` / `F 3 0 0 0`、且绝不截断超长前导零或超长数字）。
#[inline]
pub fn for_each_firmware_word(line: &str, mut visit: impl FnMut(u8, f64)) {
    let bytes = line.as_bytes();
    let len = bytes.len();
    // 跳过 <= 0x20 空白/控制字节与非嵌套 `(...)` 注释；括号外遇 `;` 立即跳到行尾 `len`
    let skip_ws_and_comments = |mut idx: usize| -> usize {
        while idx < len {
            let b = bytes[idx];
            if b == b';' {
                return len;
            }
            if b <= b' ' {
                idx += 1;
            } else if b == b'(' {
                idx += 1;
                while idx < len && bytes[idx] != b')' {
                    idx += 1;
                }
                if idx < len {
                    idx += 1;
                }
            } else {
                break;
            }
        }
        idx
    };

    let mut i = skip_ws_and_comments(0);
    // 兼容行首非 ASCII Unicode 空白（如全角空格，对齐 `strip_gcode_comments` 的 `.trim()`）
    while i < len && bytes[i] >= 0x80 {
        if let Some(ch) = line[i..].chars().next()
            && ch.is_whitespace()
        {
            i = skip_ws_and_comments(i + ch.len_utf8());
        } else {
            break;
        }
    }
    if i >= len || bytes[i] == b'$' || bytes[i] == b'[' {
        return;
    }

    struct NumBuf {
        stack: [u8; 64],
        len: usize,
        overflow: Vec<u8>,
        spilled: bool,
    }
    impl NumBuf {
        #[inline]
        fn reset(&mut self) {
            self.len = 0;
            self.spilled = false;
            self.overflow.clear();
        }
        #[inline]
        fn push(&mut self, byte: u8) {
            if self.spilled {
                self.overflow.push(byte);
            } else if self.len < self.stack.len() {
                self.stack[self.len] = byte;
                self.len += 1;
            } else {
                self.overflow.reserve(self.stack.len() + 32);
                self.overflow.extend_from_slice(&self.stack[..self.len]);
                self.overflow.push(byte);
                self.spilled = true;
            }
        }
        #[inline]
        fn replace_last(&mut self, byte: u8) {
            if self.spilled {
                if let Some(last) = self.overflow.last_mut() {
                    *last = byte;
                }
            } else if self.len > 0 {
                self.stack[self.len - 1] = byte;
            }
        }
        #[inline]
        fn as_slice(&self) -> &[u8] {
            if self.spilled {
                &self.overflow
            } else {
                &self.stack[..self.len]
            }
        }
    }

    let mut buf = NumBuf {
        stack: [0_u8; 64],
        len: 0,
        overflow: Vec::new(),
        spilled: false,
    };
    while i < len {
        let b = bytes[i];
        if b.is_ascii_alphabetic() {
            let letter = b.to_ascii_uppercase();
            i = skip_ws_and_comments(i + 1);
            buf.reset();
            let mut saw_digit = false;
            let mut saw_dot = false;
            let mut saw_nonzero_int = false;
            let mut has_leading_zero = false;
            if i < len && (bytes[i] == b'+' || bytes[i] == b'-') {
                buf.push(bytes[i]);
                i = skip_ws_and_comments(i + 1);
            }
            while i < len {
                let c = bytes[i];
                if c.is_ascii_digit() {
                    saw_digit = true;
                    if !saw_dot && !saw_nonzero_int {
                        if c == b'0' {
                            if !has_leading_zero {
                                buf.push(b'0');
                                has_leading_zero = true;
                            }
                        } else {
                            // 用首个非零整数位覆写先前保留的单个前导 '0'，避免长前导零触发堆分配
                            if has_leading_zero {
                                buf.replace_last(c);
                                has_leading_zero = false;
                            } else {
                                buf.push(c);
                            }
                            saw_nonzero_int = true;
                        }
                    } else {
                        buf.push(c);
                    }
                    i = skip_ws_and_comments(i + 1);
                } else if c == b'.' && !saw_dot {
                    saw_dot = true;
                    buf.push(c);
                    i = skip_ws_and_comments(i + 1);
                } else {
                    break;
                }
            }
            if saw_digit
                && let Some(val) = parse_fast_f64(buf.as_slice())
                && val.is_finite()
            {
                visit(letter, val);
            }
        } else {
            i = skip_ws_and_comments(i + 1);
        }
    }
}

/// 把用户提供的文字（材料名、备注等）收成可安全写进 `;` 注释行的单行文本：控制字符（含 `\r` `\n`）与
/// Unicode 行 / 段分隔符一律换成空格。否则材料名里的换行会在注释之后起新行，被固件当作 G-code 执行，
/// 而按内存中间表示计算的预览、走边框与孪生都看不到它。
pub fn gcode_comment_text(text: &str) -> std::borrow::Cow<'_, str> {
    let unsafe_char = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    if text.chars().any(unsafe_char) {
        std::borrow::Cow::Owned(
            text.chars()
                .map(|c| if unsafe_char(c) { ' ' } else { c })
                .collect(),
        )
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

#[allow(dead_code)]
pub(super) fn words(line: &str) -> Vec<(char, f64)> {
    let mut out = Vec::new();
    for_each_word(line, |letter, value| out.push((letter as char, value)));
    out
}

pub fn parse_moves(text: &str) -> Vec<Move> {
    let mut motion = 0;
    let mut motion_set = false;
    let mut feed = None;
    let mut power = None;
    let mut out = Vec::new();
    for line in text.lines() {
        let mut has_non_motion_g = false;
        let mut x = None;
        let mut y = None;
        for_each_word(line, |letter, value| match letter {
            b'G' => {
                let r = value.round();
                if (value - r).abs() < 1e-9 {
                    match r as i32 {
                        0 | 1 => {
                            motion = r as i32;
                            motion_set = true;
                        }
                        2 | 3 => {
                            motion = r as i32;
                            motion_set = true;
                        }
                        4 | 10 | 28 | 30 | 53 | 92 => {
                            has_non_motion_g = true;
                        }
                        _ => {}
                    }
                }
            }
            b'F' => feed = Some(value),
            b'S' => power = Some(value),
            b'X' => x = Some(value),
            b'Y' => y = Some(value),
            _ => {}
        });
        if motion_set
            && matches!(motion, 0 | 1)
            && !has_non_motion_g
            && (x.is_some() || y.is_some())
        {
            out.push(Move {
                x,
                y,
                feed_rate: feed,
                power,
                rapid: motion == 0,
            });
        }
    }
    out
}

/// 刀路实际走到的范围（mm，相对任务开始时激光头所在位置；起点本身计入）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionExtents {
    pub min_x: f64,
    pub max_x: f64,
    pub min_y: f64,
    pub max_y: f64,
}

impl MotionExtents {
    pub fn width(&self) -> f64 {
        self.max_x - self.min_x
    }

    pub fn height(&self) -> f64 {
        self.max_y - self.min_y
    }

    fn include(&mut self, x: f64, y: f64) {
        self.min_x = self.min_x.min(x);
        self.max_x = self.max_x.max(x);
        self.min_y = self.min_y.min(y);
        self.max_y = self.max_y.max(y);
    }
}

/// 剥离单行中的 `;` 行尾注释与 `(...)` 括号注释，若有效首字符为 `$` 或 `[`，返回去掉全部空白并转小写的系统命令串（如 `"$j=g91x500"`、`"[esp220]/sd/a.nc"`）。
fn compact_system_command(line: &str) -> Option<String> {
    let mut stripped = String::new();
    let mut in_paren = false;
    for ch in line.chars() {
        if !in_paren {
            match ch {
                ';' => break,
                '(' => in_paren = true,
                _ => stripped.push(ch),
            }
        } else if ch == ')' {
            in_paren = false;
        }
    }
    let trimmed = stripped.trim_start_matches(|c: char| c <= ' ' || c.is_whitespace());
    if !trimmed.starts_with('$') && !trimmed.starts_with('[') {
        return None;
    }
    let mut compact = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if !(ch <= ' ' || ch.is_whitespace()) {
            compact.push(ch.to_ascii_lowercase());
        }
    }
    Some(compact)
}

/// 去掉 `;` 行尾注释与 `(...)` 括号注释后，行里是否有块删除符 `/`，或在单独一行的 `%` 之外出现 `%`。
fn has_block_delete_or_inline_percent(line: &str) -> bool {
    let mut compact = String::new();
    let mut in_paren = false;
    for ch in line.chars() {
        if in_paren {
            in_paren = ch != ')';
            continue;
        }
        match ch {
            ';' => break,
            '(' => in_paren = true,
            c if c <= ' ' || c.is_whitespace() => {}
            c => compact.push(c),
        }
    }
    compact.contains('/') || (compact.contains('%') && compact != "%")
}

/// `$<号>=<值>` 纯数字设置且不是限位、回零与脉冲当量类（GRBL `$20`~`$27`、`$100`~`$102`、`$130`~`$132`），
/// 号必须是不带符号与小数点的十进制整数且小于 256；这类设置不移动激光头，也不让文件算出的范围失效。
fn is_harmless_numeric_setting(body: &str) -> bool {
    let Some((lhs, _)) = body.split_once('=') else {
        return false;
    };
    if lhs.is_empty() || !lhs.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    lhs.parse::<u32>()
        .is_ok_and(|n| n < 256 && !matches!(n, 20..=27 | 100..=102 | 130..=132))
}

/// 计算激光头在整份 G-code 中走过的 X/Y 范围，用于发送前与机器行程比对（2026-11-06）。
/// - 跟踪 G90/G91、G20/G21；`G92` 只改坐标原点不移动（生成的任务以 `G92 X0 Y0` 把当前位置设为原点）；
/// - 快速移动也计入（激光头同样会走到）；G2/G3 圆弧计入经过的最左 / 右 / 上 / 下点，`R` 写法按固件同样的公式
///   求圆心（负 `R` 是大于 180° 的弧）后同样处理（2026-12-11 前按弦中点为心估算，负 `R` 会少算近一倍）；
/// - `G18` / `G19`（XZ / YZ 平面）的圆弧会在 X 或 Y 方向鼓出端点之外，返回 `Err`；
/// - `G53` / `G28` / `G30` 等以机床坐标或回参考点移动的行无法从文件本身得知终点，返回 `Err` 让调用方拒绝；
/// - `$J=` 点动与 `$H` 回零同样会移动，返回 `Err`；其他 `$` / `[` 系统指令除不影响范围的纯数字设置（如 `$32=1`）外
///   一律返回 `Err`（默认拒绝，2026-12-12）；
/// - 切换工件坐标系（`G54`~`G59`、`G59.1`~`G59.3`）或清除 / 暂停 / 恢复 `G92` 偏移（`G92.1`~`G92.3`）会把原点
///   挪到文件里看不到的位置：只在第一次移动和第一个 `G92` 之前出现时按“原点即开始点”照常计算（如 LightBurn
///   文件头的 `G54`），之后出现返回 `Err`。
///
/// 没有任何 X/Y 移动时返回 `Ok(None)`。
pub fn motion_extents(text: &str) -> Result<Option<MotionExtents>, String> {
    let (mut px, mut py) = (0.0_f64, 0.0_f64); // 物理位置（相对开始点）
    let (mut ox, mut oy) = (0.0_f64, 0.0_f64); // 工件坐标原点相对开始点的偏移
    let mut absolute = true;
    let mut unit = 1.0;
    let mut motion = 0;
    let mut extents = MotionExtents {
        min_x: 0.0,
        max_x: 0.0,
        min_y: 0.0,
        max_y: 0.0,
    };
    let mut moved = false;
    let mut origin_set = false;
    let mut plane = 17;
    for (index, line) in text.lines().enumerate() {
        // 分词按固件口径整行忽略 `$` / `[` 系统命令；其中只有不影响范围的纯数字设置可以忽略，其余会移动、执行文件或改限位，无法从文件得知终点
        if let Some(cmd) = compact_system_command(line) {
            if cmd.starts_with('[') {
                return Err(format!(
                    "第 {} 行包含固件系统执行指令（{}），无法从文件计算加工范围",
                    index + 1,
                    line.trim()
                ));
            }
            let body = cmd
                .strip_prefix('$')
                .unwrap_or(&cmd)
                .trim_start_matches('/');
            if body.starts_with('j') || body.starts_with('h') {
                return Err(format!(
                    "第 {} 行是点动或回零系统命令（{}），无法从文件计算加工范围",
                    index + 1,
                    line.trim()
                ));
            }
            // 默认拒绝（2026-12-12）：只放行不移动、也不改限位与脉冲当量的纯数字设置 `$<号>=<值>`
            // （如 `$32=1`、`$30=1000`）；FluidNC 无 `=` 长命令、`$I`、`$MD=X` 等一律算不出范围
            if !is_harmless_numeric_setting(body) {
                return Err(format!(
                    "第 {} 行包含固件系统指令（{}），无法从文件计算加工范围",
                    index + 1,
                    line.trim()
                ));
            }
        }
        // 块删除符 `/` 与行内 `%`：GRBL 会丢掉 `/` 把前后内容拼起来（`X5/00` 实为 `X500`），分词无法同口径还原
        if has_block_delete_or_inline_percent(line) {
            return Err(format!(
                "第 {} 行含块删除符 `/` 或行内 `%`（{}），无法从文件计算加工范围",
                index + 1,
                line.trim()
            ));
        }
        let mut any_word = false;
        let mut has_wcs_change = false;
        let mut has_g20 = false;
        let mut has_g21 = false;
        let mut has_g90 = false;
        let mut has_g91 = false;
        let mut has_g92 = false;
        let mut has_g53_10 = false;
        let mut has_g28_30 = false;
        let mut line_motion: Option<i32> = None;
        let mut line_plane: Option<i32> = None;
        let mut x: Option<f64> = None;
        let mut y: Option<f64> = None;
        let mut has_z = false;
        let mut r_val: Option<f64> = None;
        let mut i_val: Option<f64> = None;
        let mut j_val: Option<f64> = None;
        let mut k_val: Option<f64> = None;

        for_each_word(line, |letter, value| {
            any_word = true;
            match letter {
                b'G' => {
                    let rounded = value.round();
                    if (value - rounded).abs() < 1e-9 {
                        match rounded as i32 {
                            0..=3 => line_motion = Some(rounded as i32),
                            17..=19 => line_plane = Some(rounded as i32),
                            20 => has_g20 = true,
                            21 => has_g21 = true,
                            90 => has_g90 = true,
                            91 => has_g91 = true,
                            92 => has_g92 = true,
                            53 | 10 => has_g53_10 = true,
                            28 | 30 => has_g28_30 = true,
                            54..=59 => has_wcs_change = true,
                            _ => {}
                        }
                    } else {
                        let tenths = (value * 10.0).round();
                        if (value * 10.0 - tenths).abs() < 1e-6
                            && matches!(tenths as i32, 591..=593 | 921..=923)
                        {
                            has_wcs_change = true;
                        }
                    }
                }
                b'X' => x = Some(value),
                b'Y' => y = Some(value),
                b'Z' => has_z = true,
                b'R' => r_val = Some(value),
                b'I' => i_val = Some(value),
                b'J' => j_val = Some(value),
                b'K' => k_val = Some(value),
                _ => {}
            }
        });
        if !any_word {
            continue;
        }
        if has_wcs_change && (moved || origin_set) {
            return Err(format!(
                "第 {} 行在移动或 G92 之后切换坐标系 / 清除 G92 偏移（{}），无法从文件计算加工范围",
                index + 1,
                line.trim()
            ));
        }
        if has_g20 {
            unit = 25.4;
        }
        if has_g21 {
            unit = 1.0;
        }
        if has_g90 {
            absolute = true;
        }
        if has_g91 {
            absolute = false;
        }
        if has_g92 {
            origin_set = true;
            // G92 Xa：当前位置在新坐标系里记为 a
            if let Some(v) = x {
                ox = px - v * unit;
            }
            if let Some(v) = y {
                oy = py - v * unit;
            }
            // 只带 Z 的 `G92 Z0` 不动 XY 原点；X、Y、Z 都没给时才按“当前位置为原点”处理（与孪生 twin_bundle 同口径，2026-12-12）
            if x.is_none() && y.is_none() && !has_z {
                ox = px;
                oy = py;
            }
            continue;
        }
        if (has_g53_10 || has_g28_30) && (x.is_some() || y.is_some() || has_g28_30) {
            return Err(format!(
                "第 {} 行使用机床坐标、回参考点或改坐标系指令（{}），无法从文件计算加工范围",
                index + 1,
                line.trim()
            ));
        }
        if let Some(m) = line_motion {
            motion = m;
        }
        if let Some(p) = line_plane {
            plane = p;
        }
        let has_arc_offset =
            i_val.is_some() || j_val.is_some() || k_val.is_some() || r_val.is_some();
        if (motion == 2 || motion == 3)
            && plane != 17
            && (x.is_some() || y.is_some() || has_z || has_arc_offset)
        {
            return Err(format!(
                "第 {} 行是 XZ / YZ 平面的圆弧（G{plane}），会在 X 或 Y 方向鼓出端点之外，无法从文件计算加工范围",
                index + 1
            ));
        }
        let is_xy_arc_without_end = (motion == 2 || motion == 3)
            && plane == 17
            && (r_val.is_some_and(|r| r.abs() > 0.0)
                || i_val.unwrap_or(0.0).hypot(j_val.unwrap_or(0.0)) > 0.0);
        if x.is_none() && y.is_none() && !is_xy_arc_without_end {
            continue;
        }
        let (sx, sy) = (px, py);
        let target = |current: f64, origin: f64, value: Option<f64>| match value {
            None => current,
            Some(v) if absolute => origin + v * unit,
            Some(v) => current + v * unit,
        };
        let (tx, ty) = (target(px, ox, x), target(py, oy, y));
        if !(tx.is_finite() && ty.is_finite()) {
            return Err(format!("第 {} 行坐标不是有限数", index + 1));
        }
        moved = true;
        extents.include(tx, ty);
        if motion == 2 || motion == 3 {
            let (dx, dy) = (tx - sx, ty - sy);
            let center = match r_val {
                Some(r) => {
                    // 与 GRBL `gc_execute_line` 相同：h = ∓√(4r² − d²) / d，逆时针取反，负 R（大于 180° 的弧）再取反，
                    // 圆心偏移 i = (dx − dy·h) / 2、j = (dy + dx·h) / 2。r 小于半弦长时固件会报错，这里按半圆保守计算
                    let radius = r.abs() * unit;
                    let chord = dx.hypot(dy);
                    if chord < 1e-9 {
                        // 起止同点的 R 弧固件拒绝执行；保守按以起点为心、半径 2|R| 的圆计入
                        extents.include(sx - 2.0 * radius, sy - 2.0 * radius);
                        extents.include(sx + 2.0 * radius, sy + 2.0 * radius);
                        None
                    } else {
                        let mut h =
                            -(4.0 * radius * radius - chord * chord).max(0.0).sqrt() / chord;
                        if motion == 3 {
                            h = -h;
                        }
                        if r < 0.0 {
                            h = -h;
                        }
                        Some((sx + 0.5 * (dx - dy * h), sy + 0.5 * (dy + dx * h)))
                    }
                }
                None => Some((
                    sx + i_val.unwrap_or(0.0) * unit,
                    sy + j_val.unwrap_or(0.0) * unit,
                )),
            };
            if let Some((cx, cy)) = center {
                let radius = (sx - cx).hypot(sy - cy);
                let start = (sy - cy).atan2(sx - cx);
                let end = (ty - cy).atan2(tx - cx);
                // R 写法不能画整圆；I/J 写法起止同点即整圆
                let full = r_val.is_none() && dx.abs() < 1e-9 && dy.abs() < 1e-9;
                let tau = std::f64::consts::TAU;
                // 逆时针（G3）从 start 扫到 end；顺时针（G2）反向
                let (from, sweep) = if motion == 3 {
                    (
                        start,
                        if full {
                            tau
                        } else {
                            (end - start).rem_euclid(tau)
                        },
                    )
                } else {
                    (
                        end,
                        if full {
                            tau
                        } else {
                            (start - end).rem_euclid(tau)
                        },
                    )
                };
                for quadrant in 0..4 {
                    let angle = f64::from(quadrant) * std::f64::consts::FRAC_PI_2;
                    if (angle - from).rem_euclid(tau) <= sweep + 1e-12 {
                        extents.include(cx + radius * angle.cos(), cy + radius * angle.sin());
                    }
                }
            }
        }
        px = tx;
        py = ty;
    }
    Ok(moved.then_some(extents))
}

pub fn write_move(m: &Move) -> String {
    let mut line = if m.rapid { "G0" } else { "G1" }.to_owned();
    if let Some(x) = m.x {
        write!(line, " X{x:.3}").unwrap();
    }
    if let Some(y) = m.y {
        write!(line, " Y{y:.3}").unwrap();
    }
    if let Some(feed) = m.feed_rate {
        write!(line, " F{feed:.0}").unwrap();
    }
    if let Some(power) = m.power {
        write!(line, " S{power:.0}").unwrap();
    }
    line
}

/// 一段运动（时间估算用）。
#[derive(Debug, Clone, Copy)]
pub struct MotionSegment {
    pub dx: f64,
    pub dy: f64,
    pub length: f64,
    /// 指令速度（mm/min，已按快移速度封顶）
    pub rate: f64,
    pub laser: bool,
    /// 这一段开始前机器必须停住（M3/M4/M5 切换、G4 停顿）
    pub stop_before: bool,
    /// G4 停顿秒数（长度为 0 的停顿段）
    pub dwell: f64,
}

/// 逐行零分配解析出运动段（模态 G0/G1/G2/G3、G20/G21、G90/G91、G92、M3/M4/M5、F、S、G4）。
pub(super) fn motion_segments(text: &str, rapid_rate: f64) -> Vec<MotionSegment> {
    let mut x = 0.0;
    let mut y = 0.0;
    let mut feed = 0.0;
    let mut power = 0.0;
    let mut unit = 1.0;
    let mut motion = 0;
    let mut spindle = 5;
    let mut absolute = true;
    let mut ox = 0.0;
    let mut oy = 0.0;
    let mut pending_stop = false;
    let mut out = Vec::with_capacity(text.len() / 24);
    for line in text.lines() {
        let mut any_word = false;
        let mut has_g20 = false;
        let mut has_g21 = false;
        let mut has_g92 = false;
        let mut has_g92_reset = false;
        let mut has_g4 = false;
        let mut block_f: Option<f64> = None;
        let mut dwell_val: Option<f64> = None;
        let mut i_val: Option<f64> = None;
        let mut j_val: Option<f64> = None;
        let mut r_val: Option<f64> = None;
        let mut x_words_count = 0usize;
        let mut last_x = 0.0_f64;
        let mut y_words_count = 0usize;
        let mut has_z_word = false;
        let mut last_y = 0.0_f64;
        let mut rel_dx = 0.0_f64;
        let mut rel_dy = 0.0_f64;

        for_each_word(line, |l, v| {
            any_word = true;
            match l {
                b'G' => {
                    let r = v.round();
                    if (v - r).abs() < 1e-9 {
                        match r as i32 {
                            0..=3 => motion = r as i32,
                            4 => has_g4 = true,
                            20 => has_g20 = true,
                            21 => has_g21 = true,
                            90 => absolute = true,
                            91 => absolute = false,
                            92 => has_g92 = true,
                            _ => {}
                        }
                    } else {
                        let tenths = (v * 10.0).round();
                        if (v * 10.0 - tenths).abs() < 1e-6 && matches!(tenths as i32, 921 | 922) {
                            has_g92_reset = true;
                        }
                    }
                }
                b'M' if (3.0..=5.0).contains(&v) => {
                    if v as i32 != spindle {
                        pending_stop = true;
                    }
                    spindle = v as i32;
                }
                b'F' => block_f = Some(v),
                b'S' => {
                    power = v;
                    dwell_val = Some(v);
                }
                b'P' => dwell_val = Some(v),
                b'X' => {
                    x_words_count += 1;
                    last_x = v;
                    rel_dx += v;
                }
                b'Y' => {
                    y_words_count += 1;
                    last_y = v;
                    rel_dy += v;
                }
                b'Z' => has_z_word = true,
                b'I' => i_val = Some(v),
                b'J' => j_val = Some(v),
                b'R' => r_val = Some(v),
                _ => {}
            }
        });
        if !any_word {
            continue;
        }
        if has_g20 {
            unit = 25.4;
        }
        if has_g21 {
            unit = 1.0;
        }
        if let Some(f) = block_f {
            feed = f * unit;
        }
        if has_g92_reset {
            ox = 0.0;
            oy = 0.0;
            continue;
        }
        if has_g92 {
            if x_words_count > 0 {
                ox = x - last_x * unit;
            }
            if y_words_count > 0 {
                oy = y - last_y * unit;
            }
            // 只带 Z 的 `G92 Z0` 不动 XY 原点；X、Y、Z 都没给时才按“当前位置为原点”处理（与孪生 twin_bundle 同口径，2026-12-12）
            if x_words_count == 0 && y_words_count == 0 && !has_z_word {
                ox = x;
                oy = y;
            }
            continue;
        }
        let px = x;
        let py = y;
        if x_words_count > 0 {
            x = if absolute {
                ox + last_x * unit
            } else {
                x + rel_dx * unit
            };
        }
        if y_words_count > 0 {
            y = if absolute {
                oy + last_y * unit
            } else {
                y + rel_dy * unit
            };
        }
        if has_g4 {
            out.push(MotionSegment {
                dx: 0.0,
                dy: 0.0,
                length: 0.0,
                rate: 0.0,
                laser: false,
                stop_before: true,
                dwell: dwell_val.unwrap_or(0.0),
            });
            pending_stop = true;
            continue;
        }
        let mut distance = (x - px).hypot(y - py);
        if motion == 2 || motion == 3 {
            if i_val.is_some() || j_val.is_some() {
                let i = i_val.unwrap_or(0.0) * unit;
                let j = j_val.unwrap_or(0.0) * unit;
                let radius = i.hypot(j);
                let start = (-j).atan2(-i);
                let end = (y - (py + j)).atan2(x - (px + i));
                let mut sweep = if motion == 2 {
                    (start - end).rem_euclid(TAU)
                } else {
                    (end - start).rem_euclid(TAU)
                };
                if radius > 0.0 && (x - px).hypot(y - py) <= 1e-9 && sweep <= 1e-9 {
                    sweep = TAU;
                }
                if radius > 0.0 && sweep > 0.0 {
                    distance = radius * sweep;
                }
            } else if let Some(r) = r_val {
                let radius = r.abs() * unit;
                let chord = (x - px).hypot(y - py);
                if radius > 0.0 && chord <= 2.0 * radius {
                    let mut sweep = 2.0 * (chord / (2.0 * radius)).asin();
                    if r < 0.0 {
                        sweep = TAU - sweep;
                    }
                    if sweep > 0.0 {
                        distance = radius * sweep;
                    }
                }
            }
        }
        if distance == 0.0 {
            continue;
        }
        let rate = if motion == 0 {
            rapid_rate
        } else {
            feed.min(rapid_rate)
        };
        if rate <= 0.0 {
            continue;
        }
        out.push(MotionSegment {
            dx: x - px,
            dy: y - py,
            length: distance,
            rate,
            laser: power > 0.0 && (spindle == 3 || (spindle == 4 && motion != 0)),
            stop_before: std::mem::take(&mut pending_stop),
            dwell: 0.0,
        });
    }
    out
}

/// 检测 G-code 中声明的功率标尺（默认为 1000.0）
pub fn detect_gcode_power_scale(text: &str) -> Option<f64> {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(pos) = trimmed.find("$30=") {
            let rest = &trimmed[pos + 4..];
            let num_str: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if let Ok(val) = num_str.parse::<f64>()
                && val > 0.0
            {
                return Some(val);
            }
        }
    }
    None
}

/// 按目标标尺（例如 255 或 1000）等比例重算 G-code 中的 S 功率参数
pub fn rescale_gcode_power(text: &str, from_scale: f64, to_scale: f64) -> String {
    if (from_scale - to_scale).abs() < 1e-6 || from_scale <= 0.0 || to_scale <= 0.0 {
        return text.to_string();
    }
    let ratio = to_scale / from_scale;
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let (content, comment) = match line.find(';') {
            Some(idx) => (&line[..idx], Some(&line[idx..])),
            None => (line, None),
        };

        let mut new_content = String::with_capacity(content.len());
        let mut chars = content.chars().peekable();
        while let Some(c) = chars.next() {
            if (c == 'S' || c == 's')
                && chars
                    .peek()
                    .is_some_and(|next| next.is_ascii_digit() || *next == '+' || *next == '-')
            {
                let mut num_str = String::new();
                while let Some(&next) = chars.peek() {
                    if next.is_ascii_digit() || next == '.' || next == '+' || next == '-' {
                        num_str.push(chars.next().unwrap());
                    } else {
                        break;
                    }
                }
                if let Ok(s_val) = num_str.parse::<f64>() {
                    let new_s = (s_val * ratio).round().clamp(0.0, to_scale) as i64;
                    new_content.push('S');
                    new_content.push_str(&new_s.to_string());
                } else {
                    new_content.push('S');
                    new_content.push_str(&num_str);
                }
            } else {
                new_content.push(c);
            }
        }

        out.push_str(&new_content);
        if let Some(comm) = comment {
            let from_pattern = format!("$30={}", from_scale as i64);
            let to_pattern = format!("$30={}", to_scale as i64);
            if comm.contains(&from_pattern) {
                out.push_str(&comm.replace(&from_pattern, &to_pattern));
            } else {
                out.push_str(comm);
            }
        }
        out.push('\n');
    }
    out
}
