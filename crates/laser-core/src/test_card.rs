//! 综合测试卡（融合技术书 r108 第 2 步）：一次烧出功率 × 速度格子 + 10 级抖动灰阶条 + 四角定位标记，
//! 供第 3 步手机拍照校正与自动读数。整张卡以左下角为原点（全部坐标 ≥ 0，mm），单一 `G92 X0 Y0 Z0`。

use laser_contracts::geometry::Paths;

use crate::gcode::{RasterWriterOptions, gcode_comment_text, write_raster_body};
use crate::material::{
    CalibrationCell, DEFAULT_CALIBRATION_INTERVAL_MM, LabelBurn, MAX_CALIBRATION_LINES,
    MaterialTestLayout, TEST_INTERVAL_RANGE_MM,
};
use crate::raster::{DitherAlgorithm, FlatGrid, dither_u8_flat_serpentine, raster_plan_flat};
use crate::vector_plan::MAX_OVERSCAN_MM;

/// 综合测试卡默认格子边长（mm），使默认 5×5 卡含灰阶条与定位标记后仍能放进 100×100 mm 常见小幅面。
pub const CARD_DEFAULT_CELL_SIZE_MM: f64 = 8.0;
/// 综合测试卡默认格子间距（mm）。
pub const CARD_DEFAULT_CELL_GAP_MM: f64 = 3.0;
/// 综合测试卡默认标注字高（mm）。
pub const CARD_DEFAULT_LABEL_HEIGHT_MM: f64 = 2.5;
/// 四角定位标记边长（mm）。
pub const FIDUCIAL_SIZE_MM: f64 = 4.0;
/// 定位标记离格子、标注、灰阶条的最小空隙（mm）。
pub const FIDUCIAL_CLEARANCE_MM: f64 = 3.0;
/// 左下角方向标记边长（mm）。
pub const ORIENTATION_MARK_SIZE_MM: f64 = 1.5;
/// 方向标记在左下角定位标记右侧的间隔（mm）。
pub const ORIENTATION_MARK_GAP_MM: f64 = 1.0;
/// 灰阶条级数（从左到右由白到黑，第 0 级纯白不出光）。
pub const GRAY_STRIP_STEPS: usize = 10;
/// 灰阶条每级宽度（mm）。
pub const GRAY_STRIP_STEP_WIDTH_MM: f64 = 6.0;
/// 灰阶条高度（mm）。
pub const GRAY_STRIP_HEIGHT_MM: f64 = 6.0;
/// 灰阶条与上方格子/标注之间的最小空隙（mm）。
pub const GRID_GRAY_GAP_MM: f64 = 4.0;
/// 灰阶条与定位标记在材料库未给出推荐线距时的默认行距（mm）。
pub const DEFAULT_GRAY_STRIP_INTERVAL_MM: f64 = 0.1;

/// 激光器类型：决定综合测试卡功率 / 速度区间的默认倍率。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaserClass {
    /// 二极管 5–10W（缺省）：与 matrix 现有缺省相同（推荐值 ±40%）。
    DiodeLow,
    /// 二极管 20W 以上：功率 0.4–1.0×，速度 1.0–2.5×。
    DiodeHigh,
    /// CO2 激光管：功率 0.2–0.7×，速度 1.5–4.0×。
    Co2,
}

impl LaserClass {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "diode_low" => Some(Self::DiodeLow),
            "diode_high" => Some(Self::DiodeHigh),
            "co2" => Some(Self::Co2),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::DiodeLow => "diode_low",
            Self::DiodeHigh => "diode_high",
            Self::Co2 => "co2",
        }
    }

    /// 相对材料推荐雕刻参数的 `(power_range, speed_range)` 默认倍率。
    pub fn range_multipliers(self) -> ((f64, f64), (f64, f64)) {
        match self {
            Self::DiodeLow => ((0.6, 1.4), (0.6, 1.4)),
            Self::DiodeHigh => ((0.4, 1.0), (1.0, 2.5)),
            Self::Co2 => ((0.2, 0.7), (1.5, 4.0)),
        }
    }

    /// 按激光器类型计算默认功率区间（0..=1000 标尺夹到 `[1, 1000]`）与速度区间（上限不超过机器两轴最大速度）。
    pub fn default_ranges(
        self,
        base_power: i32,
        base_speed: i32,
        max_rate_mm_per_min: Option<f64>,
    ) -> ((i32, i32), (i32, i32)) {
        let ((p_lo, p_hi), (s_lo, s_hi)) = self.range_multipliers();
        let power_min = ((f64::from(base_power) * p_lo).round() as i32).clamp(1, 1000);
        let power_max = ((f64::from(base_power) * p_hi).round() as i32).clamp(power_min, 1000);
        let mut speed_min = ((f64::from(base_speed) * s_lo).round() as i32).max(100);
        let mut speed_max = ((f64::from(base_speed) * s_hi).round() as i32).max(speed_min);
        if let Some(cap) = max_rate_mm_per_min
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v.floor().max(1.0) as i32)
        {
            speed_max = speed_max.min(cap);
            if speed_min > speed_max {
                speed_min =
                    ((f64::from(speed_max) * (s_lo / s_hi)).round() as i32).clamp(1, speed_max);
            }
        }
        ((power_min, power_max), (speed_min, speed_max))
    }
}

/// 卡片四角定位标记的位置标识。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FiducialCorner {
    BottomLeft,
    BottomRight,
    TopLeft,
    TopRight,
}

impl FiducialCorner {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "bottom_left" => Some(Self::BottomLeft),
            "bottom_right" => Some(Self::BottomRight),
            "top_left" => Some(Self::TopLeft),
            "top_right" => Some(Self::TopRight),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::BottomLeft => "bottom_left",
            Self::BottomRight => "bottom_right",
            Self::TopLeft => "top_left",
            Self::TopRight => "top_right",
        }
    }
}

/// 单个四角定位标记（左下角坐标与边长，mm）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FiducialMark {
    pub corner: FiducialCorner,
    pub x_mm: f64,
    pub y_mm: f64,
    pub size_mm: f64,
}

/// 方形标记（左下角坐标与边长，mm），用于方向分辨小方块。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SquareMark {
    pub x_mm: f64,
    pub y_mm: f64,
    pub size_mm: f64,
}

/// 灰阶条的单个色阶：从左到右 `index = 0..10`，`gray` 为送进抖动的灰度（255 = 纯白不出光，0 = 纯黑）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GrayStripStep {
    pub index: usize,
    pub gray: u8,
    pub x_mm: f64,
}

/// 灰阶条在卡片上的精确几何与加工参数。
#[derive(Debug, Clone, PartialEq)]
pub struct GrayStripLayout {
    pub x_mm: f64,
    pub y_mm: f64,
    pub step_width_mm: f64,
    pub height_mm: f64,
    pub power: i32,
    pub speed: i32,
    pub pixel_size_mm: f64,
    pub overscan_mm: f64,
    pub steps: Vec<GrayStripStep>,
}

/// 综合测试卡完整排版：坐标以卡片左下角为原点，全部 ≥ 0，并计入光栅过扫描外延。
#[derive(Debug, Clone, PartialEq)]
pub struct TestCardLayout {
    pub width_mm: f64,
    pub height_mm: f64,
    pub fiducials: [FiducialMark; 4],
    pub orientation_mark: SquareMark,
    pub cells: Vec<CalibrationCell>,
    pub labels: Paths,
    pub gray_strip: GrayStripLayout,
}

fn round_mm(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn ceil_mm(v: f64) -> f64 {
    (v * 1000.0 - 1e-9).ceil() / 1000.0
}

/// 第 `index`（`0..10`）级灰阶的输入灰度值（255 = 纯白不出光，0 = 纯黑，单调递减）。
pub fn gray_strip_level(index: usize) -> u8 {
    let clamped = index.min(GRAY_STRIP_STEPS - 1);
    (255.0 * (1.0 - clamped as f64 / (GRAY_STRIP_STEPS - 1) as f64)).round() as u8
}

/// 生成 10 级灰阶条的蛇形 Floyd–Steinberg 抖动二值位图（0 = 出光，255 = 空白）。
/// 每级宽 6 mm、高 6 mm，第 0 级纯白不出光；逐级独立抖动后横向拼接，避免相邻色阶边界误差串扰。
pub fn build_gray_strip_bitmap(pixel_size_mm: f64) -> Result<FlatGrid, &'static str> {
    if !pixel_size_mm.is_finite()
        || !(TEST_INTERVAL_RANGE_MM.0..=TEST_INTERVAL_RANGE_MM.1).contains(&pixel_size_mm)
    {
        return Err("gray strip pixel_size_mm must be 0.01..2 mm");
    }
    let total_width_mm = GRAY_STRIP_STEPS as f64 * GRAY_STRIP_STEP_WIDTH_MM;
    let grid_w = ((total_width_mm / pixel_size_mm) + 1e-9)
        .floor()
        .max(GRAY_STRIP_STEPS as f64) as usize;
    let grid_h = ((GRAY_STRIP_HEIGHT_MM / pixel_size_mm) + 1e-9)
        .floor()
        .max(1.0) as usize;
    let total_pixels = grid_w
        .checked_mul(grid_h)
        .ok_or("gray strip bitmap dimensions overflow")?;
    let mut data = vec![255_u8; total_pixels];
    for step in 0..GRAY_STRIP_STEPS {
        let x_start = (step * grid_w) / GRAY_STRIP_STEPS;
        let x_end = ((step + 1) * grid_w) / GRAY_STRIP_STEPS;
        let step_w = x_end - x_start;
        let gray = gray_strip_level(step);
        if gray == 255 || step_w == 0 {
            continue;
        }
        let src = vec![gray; step_w * grid_h];
        let dithered =
            dither_u8_flat_serpentine(&src, step_w, grid_h, DitherAlgorithm::FloydSteinberg, 128.0);
        for y in 0..grid_h {
            let dst_off = y * grid_w + x_start;
            data[dst_off..dst_off + step_w].copy_from_slice(dithered.row(y));
        }
    }
    Ok(FlatGrid {
        width: grid_w,
        height: grid_h,
        data,
    })
}

/// 将已排好标注的功率 × 速度网格与灰阶条、四角定位标记及左下角方向标记组合成综合测试卡。
/// 所有元素与四角定位标记保持 ≥ 3 mm 空隙，灰阶条在网格下方留 4 mm 空隙，
/// 左右留白同时容纳光栅过扫描距离，保证整份刀路 `motion_extents` 严格落在 `[0, width_mm] × [0, height_mm]` 内。
pub fn layout_test_card(
    matrix_layout: MaterialTestLayout,
    gray_power: i32,
    gray_speed: i32,
    pixel_size_mm: f64,
    overscan_mm: f64,
) -> Result<TestCardLayout, &'static str> {
    if matrix_layout.cells.is_empty() {
        return Err("test card requires at least one cell");
    }
    if !(1..=1000).contains(&gray_power) || gray_speed < 1 {
        return Err("gray strip power must be 1..1000 and speed must be positive");
    }
    if !pixel_size_mm.is_finite()
        || !(TEST_INTERVAL_RANGE_MM.0..=TEST_INTERVAL_RANGE_MM.1).contains(&pixel_size_mm)
    {
        return Err("gray strip pixel_size_mm must be 0.01..2 mm");
    }
    if !overscan_mm.is_finite() || !(0.0..=MAX_OVERSCAN_MM).contains(&overscan_mm) {
        return Err("gray strip overscan_mm is out of range");
    }
    let overscan_mm = round_mm(overscan_mm);

    let first = &matrix_layout.cells[0];
    let mut mat_min_x = first.x_mm;
    let mut mat_max_x = first.x_mm + first.size_mm;
    let mut mat_min_y = first.y_mm;
    let mut mat_max_y = first.y_mm + first.size_mm;
    for cell in &matrix_layout.cells {
        if !cell.x_mm.is_finite() || !cell.y_mm.is_finite() || !cell.size_mm.is_finite() {
            return Err("calibration cell contains non-finite coordinates");
        }
        mat_min_x = mat_min_x.min(cell.x_mm);
        mat_max_x = mat_max_x.max(cell.x_mm + cell.size_mm);
        mat_min_y = mat_min_y.min(cell.y_mm);
        mat_max_y = mat_max_y.max(cell.y_mm + cell.size_mm);
    }
    for point in matrix_layout.labels.iter().flatten() {
        if !point.0.is_finite() || !point.1.is_finite() {
            return Err("label path contains non-finite coordinates");
        }
        mat_min_x = mat_min_x.min(point.0);
        mat_max_x = mat_max_x.max(point.0);
        mat_min_y = mat_min_y.min(point.1);
        mat_max_y = mat_max_y.max(point.1);
    }
    let mat_w = (mat_max_x - mat_min_x).max(0.0);
    let gray_w = GRAY_STRIP_STEPS as f64 * GRAY_STRIP_STEP_WIDTH_MM;
    let side_margin = FIDUCIAL_SIZE_MM + FIDUCIAL_CLEARANCE_MM;
    let content_left = ceil_mm(side_margin.max(overscan_mm));
    let content_w = mat_w.max(gray_w);

    let gray_x = ceil_mm(content_left + (content_w - gray_w) / 2.0);
    let gray_y = FIDUCIAL_SIZE_MM + FIDUCIAL_CLEARANCE_MM;
    let mat_left = ceil_mm(content_left + (content_w - mat_w) / 2.0);
    let mat_bottom = gray_y + GRAY_STRIP_HEIGHT_MM + GRID_GRAY_GAP_MM;
    let mat_shift_x = mat_left - mat_min_x;
    let mat_shift_y = mat_bottom - mat_min_y;

    let cells: Vec<CalibrationCell> = matrix_layout
        .cells
        .into_iter()
        .map(|mut cell| {
            cell.x_mm = round_mm(cell.x_mm + mat_shift_x);
            cell.y_mm = round_mm(cell.y_mm + mat_shift_y);
            cell
        })
        .collect();
    let labels: Paths = matrix_layout
        .labels
        .into_iter()
        .map(|stroke| {
            stroke
                .into_iter()
                .map(|(x, y)| (round_mm(x + mat_shift_x), round_mm(y + mat_shift_y)))
                .collect()
        })
        .collect();

    let mut actual_content_right = gray_x + gray_w;
    let mut actual_mat_top = mat_bottom;
    for cell in &cells {
        actual_content_right = actual_content_right.max(cell.x_mm + cell.size_mm);
        actual_mat_top = actual_mat_top.max(cell.y_mm + cell.size_mm);
    }
    for point in labels.iter().flatten() {
        actual_content_right = actual_content_right.max(point.0);
        actual_mat_top = actual_mat_top.max(point.1);
    }

    let width_mm = ceil_mm((actual_content_right + side_margin).max(gray_x + gray_w + overscan_mm));
    let height_mm = ceil_mm(actual_mat_top + FIDUCIAL_CLEARANCE_MM + FIDUCIAL_SIZE_MM);

    let right_x = round_mm(width_mm - FIDUCIAL_SIZE_MM);
    let top_y = round_mm(height_mm - FIDUCIAL_SIZE_MM);
    let fiducials = [
        FiducialMark {
            corner: FiducialCorner::BottomLeft,
            x_mm: 0.0,
            y_mm: 0.0,
            size_mm: FIDUCIAL_SIZE_MM,
        },
        FiducialMark {
            corner: FiducialCorner::BottomRight,
            x_mm: right_x,
            y_mm: 0.0,
            size_mm: FIDUCIAL_SIZE_MM,
        },
        FiducialMark {
            corner: FiducialCorner::TopLeft,
            x_mm: 0.0,
            y_mm: top_y,
            size_mm: FIDUCIAL_SIZE_MM,
        },
        FiducialMark {
            corner: FiducialCorner::TopRight,
            x_mm: right_x,
            y_mm: top_y,
            size_mm: FIDUCIAL_SIZE_MM,
        },
    ];
    let orientation_mark = SquareMark {
        x_mm: round_mm(FIDUCIAL_SIZE_MM + ORIENTATION_MARK_GAP_MM),
        y_mm: round_mm((FIDUCIAL_SIZE_MM - ORIENTATION_MARK_SIZE_MM) / 2.0),
        size_mm: ORIENTATION_MARK_SIZE_MM,
    };
    let steps = (0..GRAY_STRIP_STEPS)
        .map(|index| GrayStripStep {
            index,
            gray: gray_strip_level(index),
            x_mm: round_mm(gray_x + index as f64 * GRAY_STRIP_STEP_WIDTH_MM),
        })
        .collect();

    Ok(TestCardLayout {
        width_mm,
        height_mm,
        fiducials,
        orientation_mark,
        cells,
        labels,
        gray_strip: GrayStripLayout {
            x_mm: gray_x,
            y_mm: gray_y,
            step_width_mm: GRAY_STRIP_STEP_WIDTH_MM,
            height_mm: GRAY_STRIP_HEIGHT_MM,
            power: gray_power,
            speed: gray_speed,
            pixel_size_mm,
            overscan_mm,
            steps,
        },
    })
}

fn append_filled_square(
    lines: &mut Vec<String>,
    x0: f64,
    y0: f64,
    size_mm: f64,
    power: i32,
    speed: i32,
    step: f64,
) {
    let (x1, y1) = (x0 + size_mm, y0 + size_mm);
    lines.extend(["M5".into(), format!("G0 X{x0:.3} Y{y0:.3}"), "M4 S0".into()]);
    let mut row = 0usize;
    loop {
        let y = y0 + row as f64 * step;
        if y > y1 + 1e-9 {
            break;
        }
        lines.push(format!("G0 X{x0:.3} Y{y:.3}"));
        lines.push(format!("G1 X{x1:.3} Y{y:.3} S{power} F{speed}"));
        row += 1;
    }
    lines.push("S0".into());
}

/// 生成综合测试卡完整 G-code（单一 `G92 X0 Y0 Z0` 原点）：
/// 1. 四角定位标记与左下角方向标记（实心填充，同灰阶条参数）；
/// 2. 行列单线标注（启用时）；
/// 3. 10 级抖动灰阶条（复用蛇形 Floyd–Steinberg 与光栅扫描行写出器，直接按偏移写坐标）；
/// 4. 功率 × 速度格子（按 `order` 风险顺序，同 `build_material_test_gcode`）。
pub fn build_test_card_gcode(
    material: &str,
    layout: &TestCardLayout,
    order: &[usize],
    labels: Option<LabelBurn<'_>>,
) -> Result<String, &'static str> {
    if material.is_empty() || layout.cells.is_empty() {
        return Err("test card requires material and cells");
    }
    let mut seen = vec![false; layout.cells.len()];
    if order.len() != layout.cells.len()
        || order
            .iter()
            .any(|&i| i >= layout.cells.len() || std::mem::replace(&mut seen[i], true))
    {
        return Err("calibration run order must list every cell once");
    }
    let gray = &layout.gray_strip;
    if !(1..=1000).contains(&gray.power) || gray.speed < 1 {
        return Err("gray strip power/speed are invalid");
    }
    for cell in &layout.cells {
        if !(0..=1000).contains(&cell.power) || cell.speed < 1 || cell.passes < 1 {
            return Err("calibration cell power/speed/passes are invalid");
        }
    }

    let mut lines = vec![
        "; Generated by ai-laser-gcode-nc".to_owned(),
        "; Calibration test card only; observe sample results before saving verified parameters"
            .to_owned(),
        format!("; Material: {}", gcode_comment_text(material)),
        "; Task type: engrave_logo".to_owned(),
        "G21".into(),
        "G90".into(),
        "G94".into(),
        "G17".into(),
        "G92 X0 Y0 Z0".into(),
        "M4 S0".into(),
        "G0 F3000".into(),
    ];

    // 1. 四角定位标记与方向小方块（低风险先刻）
    lines.push(format!(
        "; Fiducials: S{} F{} interval={:.3}",
        gray.power, gray.speed, gray.pixel_size_mm
    ));
    for mark in &layout.fiducials {
        lines.push(format!("; Fiducial {}", mark.corner.as_str()));
        append_filled_square(
            &mut lines,
            mark.x_mm,
            mark.y_mm,
            mark.size_mm,
            gray.power,
            gray.speed,
            gray.pixel_size_mm,
        );
    }
    lines.push("; Orientation mark".into());
    append_filled_square(
        &mut lines,
        layout.orientation_mark.x_mm,
        layout.orientation_mark.y_mm,
        layout.orientation_mark.size_mm,
        gray.power,
        gray.speed,
        gray.pixel_size_mm,
    );

    // 2. 行列标注（单线低风险）
    if let Some(label) = labels.filter(|l| !l.paths.is_empty()) {
        if !(0..=1000).contains(&label.power) || label.speed < 1 {
            return Err("label power/speed are invalid");
        }
        lines.push(format!(
            "; Labels: S{} F{} single-line text",
            label.power, label.speed
        ));
        for stroke in label.paths {
            let Some(&(x0, y0)) = stroke.first() else {
                continue;
            };
            if stroke.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
                return Err("label path contains non-finite coordinates");
            }
            lines.push(format!("G0 X{x0:.3} Y{y0:.3}"));
            for &(x, y) in &stroke[1..] {
                lines.push(format!(
                    "G1 X{x:.3} Y{y:.3} S{} F{}",
                    label.power, label.speed
                ));
            }
            lines.push("S0".into());
        }
    }

    // 3. 10 级抖动灰阶条（复用光栅写出器，直接带偏移写坐标，不引入第二个 G92）
    // 返回给读卡用的灰阶条位置必须就是实际出光位置：左侧留白不够过扫描时直接报错，不得截断平移
    if gray.x_mm + 1e-9 < gray.overscan_mm {
        return Err("gray strip left margin is smaller than its overscan");
    }
    let bitmap = build_gray_strip_bitmap(gray.pixel_size_mm)?;
    let plan = raster_plan_flat(&bitmap, "horizontal", "scanline")?;
    let raster_options = RasterWriterOptions {
        pixel_size_mm: gray.pixel_size_mm,
        overscan_mm: gray.overscan_mm,
        work_area_width_mm: layout.width_mm,
        work_area_height_mm: layout.height_mm,
        power: gray.power,
        feed_rate: gray.speed,
        laser_mode: "M4",
        snake_scan: true,
        material: Some(material.to_owned()),
        safety_note: None,
        power_scale: Some(1000),
        dot_width_mm: 0.0,
        scan_offset_mm: 0.0,
        origin_offset_mm: (gray.x_mm - gray.overscan_mm, gray.y_mm),
        compact_modal: false,
    };
    let raster_body = write_raster_body(&plan, bitmap.width, bitmap.height, &raster_options)?;
    lines.push(format!(
        "; Gray strip: 10 steps Floyd-Steinberg serpentine S{} F{} interval={:.3} overscan={:.2}",
        gray.power, gray.speed, gray.pixel_size_mm, gray.overscan_mm
    ));
    lines.push("M4 S0".into());
    if lines.len().saturating_add(raster_body.len()) > MAX_CALIBRATION_LINES {
        return Err("calibration G-code is too long; use fewer cells, passes or a wider interval");
    }
    lines.extend(raster_body);
    lines.push("S0".into());

    // 4. 功率 × 速度格子（沿用 matrix 的风险顺序与填充写法）
    if order.iter().enumerate().any(|(k, &i)| k != i) {
        lines.push("; Run order: lowest burn risk first".into());
    }
    for cell in order.iter().map(|&i| &layout.cells[i]) {
        let interval_note = cell
            .line_interval_mm
            .map(|v| format!(" interval={v:.3}"))
            .unwrap_or_default();
        lines.push(format!(
            "; Cell {}: S{} F{} passes={}{interval_note}",
            cell.id, cell.power, cell.speed, cell.passes
        ));
        if lines.len() > MAX_CALIBRATION_LINES {
            return Err(
                "calibration G-code is too long; use fewer cells, passes or a wider interval",
            );
        }
        let step = cell
            .line_interval_mm
            .unwrap_or(DEFAULT_CALIBRATION_INTERVAL_MM);
        for _ in 0..cell.passes {
            append_filled_square(
                &mut lines,
                cell.x_mm,
                cell.y_mm,
                cell.size_mm,
                cell.power,
                cell.speed,
                step,
            );
        }
    }
    if lines.len() > MAX_CALIBRATION_LINES {
        return Err("calibration G-code is too long; use fewer cells, passes or a wider interval");
    }
    lines.extend(["M5".into(), "M2".into()]);
    Ok(lines.join("\n") + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gcode::{for_each_firmware_word, motion_extents};
    use crate::material::{
        MaterialTestSpec, TestAxis, TestLabels, layout_material_test, material_test_cells,
        risk_order,
    };

    #[test]
    fn laser_class_default_ranges_scale_clamp_and_respect_machine_cap() {
        assert_eq!(LaserClass::parse(" DIODE_LOW "), Some(LaserClass::DiodeLow));
        assert_eq!(LaserClass::parse("diode_high"), Some(LaserClass::DiodeHigh));
        assert_eq!(LaserClass::parse("CO2"), Some(LaserClass::Co2));
        assert_eq!(LaserClass::parse("fiber"), None);

        // 椴木推荐 (420, 1800)
        assert_eq!(
            LaserClass::DiodeLow.default_ranges(420, 1800, None),
            ((252, 588), (1080, 2520))
        );
        assert_eq!(
            LaserClass::DiodeHigh.default_ranges(420, 1800, None),
            ((168, 420), (1800, 4500))
        );
        assert_eq!(
            LaserClass::Co2.default_ranges(420, 1800, None),
            ((84, 294), (2700, 7200))
        );
        // 速度上限受机器两轴最大速度约束
        assert_eq!(
            LaserClass::Co2.default_ranges(420, 1800, Some(4000.0)),
            ((84, 294), (2700, 4000))
        );
        // 机器最大速度低于默认速度下限时按同比例缩下限，不产生 min > max
        assert_eq!(
            LaserClass::Co2.default_ranges(420, 1800, Some(2000.0)),
            ((84, 294), (750, 2000))
        );
        // 功率夹到 [1, 1000]
        assert_eq!(
            LaserClass::DiodeLow.default_ranges(900, 1500, None).0,
            (540, 1000)
        );
        assert_eq!(LaserClass::Co2.default_ranges(1, 1500, None).0, (1, 1));
    }

    #[test]
    fn gray_strip_bitmap_is_white_on_step_zero_and_monotonically_darker() {
        let bitmap = build_gray_strip_bitmap(0.1).unwrap();
        assert_eq!((bitmap.width, bitmap.height), (600, 60));
        let mut burn_counts = Vec::with_capacity(GRAY_STRIP_STEPS);
        for step in 0..GRAY_STRIP_STEPS {
            let x0 = step * 60;
            let x1 = x0 + 60;
            let mut black = 0usize;
            for y in 0..bitmap.height {
                let row = bitmap.row(y);
                black += row[x0..x1].iter().filter(|&&px| px == 0).count();
            }
            burn_counts.push(black);
        }
        assert_eq!(burn_counts[0], 0, "第 0 级纯白不得出光");
        assert_eq!(burn_counts[9], 60 * 60, "第 9 级纯黑应满出光");
        assert!(
            burn_counts.windows(2).all(|w| w[0] < w[1]),
            "各灰阶出光像素数应严格递增: {burn_counts:?}"
        );
    }

    #[test]
    fn test_card_layout_and_gcode_respect_clearances_extents_order_and_single_g92() {
        let mut spec = MaterialTestSpec::power_speed(5, 5, (252, 588), (1080, 2520), 1);
        spec.cell_size_mm = CARD_DEFAULT_CELL_SIZE_MM;
        spec.gap_mm = CARD_DEFAULT_CELL_GAP_MM;
        spec.fixed_interval_mm = Some(0.1);
        let cells = material_test_cells(&spec).unwrap();
        let order = risk_order(&cells);
        let label_spec = TestLabels {
            height_mm: CARD_DEFAULT_LABEL_HEIGHT_MM,
            power: 252,
            speed: 2520,
        };
        let matrix =
            layout_material_test(cells, TestAxis::Power, TestAxis::Speed, Some(&label_spec))
                .unwrap();
        let card = layout_test_card(matrix, 420, 1800, 0.1, 1.5).unwrap();

        // 默认 5×5 卡应落进常见 100×100 mm 小幅面
        assert!(
            card.width_mm <= 100.0 && card.height_mm <= 100.0,
            "{card:?}"
        );
        // 灰阶条在格子下方留足 4 mm 空隙
        let min_cell_y = card
            .cells
            .iter()
            .map(|c| c.y_mm)
            .fold(f64::INFINITY, f64::min);
        assert!(
            min_cell_y - (card.gray_strip.y_mm + card.gray_strip.height_mm) >= 4.0 - 1e-9,
            "gray top={} min_cell_y={min_cell_y}",
            card.gray_strip.y_mm + card.gray_strip.height_mm
        );
        // 方向标记在左下角标记右侧间隔 1 mm
        let bl = card.fiducials[0];
        assert_eq!(bl.corner, FiducialCorner::BottomLeft);
        assert!((card.orientation_mark.x_mm - (bl.x_mm + bl.size_mm + 1.0)).abs() < 1e-9);
        assert!((card.orientation_mark.size_mm - 1.5).abs() < 1e-9);

        let gcode = build_test_card_gcode(
            "椴木",
            &card,
            &order,
            Some(LabelBurn {
                paths: &card.labels,
                power: 252,
                speed: 2520,
            }),
        )
        .unwrap();

        // 加工顺序：定位标记 -> 标注 -> 灰阶条 -> 格子
        let p_fid = gcode.find("; Fiducials:").unwrap();
        let p_lbl = gcode.find("; Labels:").unwrap();
        let p_gray = gcode.find("; Gray strip:").unwrap();
        let p_cell = gcode.find("; Cell ").unwrap();
        assert!(p_fid < p_lbl && p_lbl < p_gray && p_gray < p_cell);

        // 整份刀路仅一个 G92，且最大 S 不超过本卡最大功率
        let mut g92_count = 0usize;
        let mut max_s = 0.0_f64;
        for line in gcode.lines() {
            for_each_firmware_word(line, |letter, value| {
                if letter == b'G' && (value - 92.0).abs() < 1e-9 {
                    g92_count += 1;
                }
                if letter == b'S' {
                    max_s = max_s.max(value);
                }
            });
        }
        assert_eq!(g92_count, 1, "只允许文件头一个 G92");
        assert!(max_s <= 588.0 + 1e-9, "max_s={max_s}");

        // motion_extents 不超出返回卡片尺寸
        let ext = motion_extents(&gcode).unwrap().unwrap();
        assert!(ext.min_x >= -1e-9 && ext.min_y >= -1e-9, "{ext:?}");
        assert!(
            ext.max_x <= card.width_mm + 1e-9 && ext.max_y <= card.height_mm + 1e-9,
            "ext={ext:?}, card={}x{}",
            card.width_mm,
            card.height_mm
        );
    }
}
