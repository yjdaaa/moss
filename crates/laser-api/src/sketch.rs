//! 创意画板直接转矢量刀路（2026-11-16 用户决定：画板默认用矢量规划路线）。
//!
//! 画板是 Excalidraw，元素本身就是矢量：这里把场景里的元素换成刀路几何（画板坐标，y 向下），
//! 再由调用方按成品尺寸换算到毫米、交给 [`laser_core::vector_plan`] 规划：
//! - 手绘笔画（`freedraw`）按中心线一笔刻，不闭合（原先导出成图片再描边，一笔会被描成两条边）；
//! - 直线 / 箭头（`line` / `arrow`）按点连线，设了圆角的按画板同款曲线走，首尾相接的多边形算闭合；箭头补两笔箭头头部；
//! - 矩形 / 菱形 / 椭圆按形状描边，圆角与画板显示一致；元素的旋转角一并换算；
//! - 有填充色（`backgroundColor` 不透明）的闭合图形用矢量排线填满；
//! - 文字元素用系统字体转成字形轮廓，先焊接（交叠笔画合成一笔，2026-11-17 技术书 r44），再填满并描边
//!   （画板手写体换成系统字体，字形会不同）；
//! - 白色表示不刻（2026-12-25 用户确认，技术书 r139）：填充刻法下白色图形、文字、线条把压在下面的内容挡掉；
//!   轮廓刻法只描压在深色上的白图案；切割不看颜色。画板是深色主题，存成白色的在屏幕上就是画布底色；
//! - 插入的图片矢量刻不了：返回 `has_image`，由调用方改用光栅。

use laser_contracts::geometry::Point;
use laser_core::polygon::{self, Shape};
use laser_core::vector_plan::FillRule;
use serde_json::Value;

/// 矢量模式的刻法（2026-11-17 用户决定，技术书 r46：“轮廓和填充可以选择”）。
/// 只影响闭合图形（矩形、菱形、椭圆、首尾相接的直线）与文字；手绘笔画、开放直线与箭头始终刻一笔。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum VectorStyle {
    /// 按画布颜色（默认，原行为）：设了背景色的图形填满，线条颜色可见的描边；文字填满并描边
    #[default]
    Canvas,
    /// 轮廓：闭合图形与文字只描边（只设了背景色、没有线条颜色的图形也描边）
    Outline,
    /// 填充：闭合图形与文字都填满并描边
    Fill,
    /// 切割（r47）：沿闭合图形与文字轮廓切穿（先内后外，可带切缝、桥位、引线、过切），开放线条沿线切
    Cut,
}

impl VectorStyle {
    pub(crate) fn parse(value: Option<&str>) -> Result<Self, String> {
        match value.map(str::trim).filter(|v| !v.is_empty()) {
            None | Some("canvas") => Ok(Self::Canvas),
            Some("outline") => Ok(Self::Outline),
            Some("fill") => Ok(Self::Fill),
            Some("cut") => Ok(Self::Cut),
            Some(other) => Err(format!(
                "vector_style 只能是 canvas / outline / fill / cut，收到 {other}"
            )),
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Canvas => "canvas",
            Self::Outline => "outline",
            Self::Fill => "fill",
            Self::Cut => "cut",
        }
    }
}

/// 元素颜色对刀路的作用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Paint {
    /// 透明
    Clear,
    /// 白色：不刻，还挡住下面的内容
    White,
    /// 其他颜色：要刻
    Ink,
}

/// 白色区域与它盖住的内容：各列表里排在 `below` 之前的几何画在它下面。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Eraser {
    pub area: Vec<Shape>,
    pub below: Below,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Below {
    pub closed: usize,
    pub open: usize,
    pub filled_shapes: usize,
    pub filled_text: usize,
}

/// 场景转出的矢量几何（画板坐标）。
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct SketchGeometry {
    /// 要描的闭合轮廓
    pub closed: Vec<Vec<Point>>,
    /// 要描的开放线段
    pub open: Vec<Vec<Point>>,
    /// 要填满的闭合图形（每个图形各按奇偶规则；与别的填充图形、文字重叠时合并后只填一次）
    pub filled_shapes: Vec<Vec<Point>>,
    /// 要填满的文字（同一段文字的字形轮廓一起按非零规则填，字里的孔不填）
    pub filled_text: Vec<Vec<Vec<Point>>>,
    /// 切割刻法下的文字（同一段文字的字形轮廓一组，切缝补偿按组整体做，字里的孔反向补偿）
    pub cut_text: Vec<Vec<Vec<Point>>>,
    /// 白色区域，按从下到上的顺序；规划时从它盖住的填充与线条里扣掉
    pub erasers: Vec<Eraser>,
    /// 场景里有插入的图片（矢量刻不了）
    pub has_image: bool,
    /// 场景里有导入的 SVG / DXF（2026-11-26 r70）：画板每单位对应多少 mm，用于“宽 / 高留空时按原尺寸输出”
    pub vector_unit_mm: Option<f64>,
}

impl SketchGeometry {
    pub fn is_empty(&self) -> bool {
        self.closed.is_empty()
            && self.open.is_empty()
            && self.filled_shapes.is_empty()
            && self.filled_text.is_empty()
            && self.cut_text.is_empty()
    }

    /// 有要扫描填充的图形或文字（过扫描要让出位置）
    pub fn has_fills(&self) -> bool {
        !self.filled_shapes.is_empty() || !self.filled_text.is_empty()
    }

    /// 所有几何点的范围（min_x, min_y, max_x, max_y）。
    pub fn bounds(&self) -> Option<(f64, f64, f64, f64)> {
        let mut points = self
            .closed
            .iter()
            .chain(&self.open)
            .chain(&self.filled_shapes)
            .flatten()
            .chain(self.filled_text.iter().flatten().flatten())
            .chain(self.cut_text.iter().flatten().flatten())
            .peekable();
        points.peek()?;
        Some(points.fold(
            (
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ),
            |b, p| (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1)),
        ))
    }

    /// 对每个点做同一个变换。
    pub fn map(&self, f: impl Fn(Point) -> Point) -> Self {
        let each = |paths: &Vec<Vec<Point>>| -> Vec<Vec<Point>> {
            paths
                .iter()
                .map(|path| path.iter().map(|p| f(*p)).collect())
                .collect()
        };
        Self {
            closed: each(&self.closed),
            open: each(&self.open),
            filled_shapes: each(&self.filled_shapes),
            filled_text: self.filled_text.iter().map(each).collect(),
            cut_text: self.cut_text.iter().map(each).collect(),
            erasers: self
                .erasers
                .iter()
                .map(|eraser| Eraser {
                    area: eraser.area.iter().map(each).collect(),
                    ..eraser.clone()
                })
                .collect(),
            has_image: self.has_image,
            vector_unit_mm: self.vector_unit_mm,
        }
    }
}

/// 颜色对刀路的作用：`transparent`、空串或 alpha 为 0 是透明；三个通道都大于 245 算白色
/// （与图片的近白门槛一致，带颜色的浅底不算）。
fn paint(value: Option<&Value>) -> Paint {
    let Some(color) = value.and_then(Value::as_str).map(str::trim) else {
        return Paint::Clear;
    };
    if color.is_empty() || color.eq_ignore_ascii_case("transparent") {
        return Paint::Clear;
    }
    let hex = color.trim_start_matches('#');
    // #rrggbbaa / #rgba 的透明度为 0 时不可见
    if (hex.len() == 8 && hex.ends_with("00")) || (hex.len() == 4 && hex.ends_with('0')) {
        return Paint::Clear;
    }
    let white = match hex.len() {
        3 | 4 => hex
            .get(..3)
            .is_some_and(|rgb| rgb.eq_ignore_ascii_case("fff")),
        6 | 8 => [0, 2, 4].iter().all(|&i| {
            hex.get(i..i + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .is_some_and(|channel| channel > laser_core::craft_post::NEAR_WHITE_LEVEL)
        }),
        _ => false,
    };
    if white || color.eq_ignore_ascii_case("white") {
        Paint::White
    } else {
        Paint::Ink
    }
}

/// 外接框：左下角与右上角。
pub(crate) type Bounds = (Point, Point);

pub(crate) fn bounds_of<'a>(points: impl Iterator<Item = &'a Point>) -> Bounds {
    points.fold(
        (
            (f64::INFINITY, f64::INFINITY),
            (f64::NEG_INFINITY, f64::NEG_INFINITY),
        ),
        |(lo, hi), p| {
            (
                (lo.0.min(p.0), lo.1.min(p.1)),
                (hi.0.max(p.0), hi.1.max(p.1)),
            )
        },
    )
}

/// 两个外接框有没有公共面积。
pub(crate) fn touching((a, b): Bounds, (c, d): Bounds) -> bool {
    a.0 < d.0 && b.0 > c.0 && a.1 < d.1 && b.1 > c.1
}

/// 一组闭合轮廓怎么认里外。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rings {
    /// 画板图形：只有一条环，自交时按奇偶规则
    Shape,
    /// 文字、导入的矢量图：几条环一起按非零规则，孔已按方向区分
    Glyphs,
}

/// 按元素从下到上的顺序，把图形按刻法和颜色放进 [`SketchGeometry`]。
struct Painter {
    style: VectorStyle,
    out: SketchGeometry,
    /// 轮廓刻法下已画的深色填充区域：白图案压在它上面才描边
    ink: Vec<(Bounds, Vec<Shape>)>,
    /// 当前元素不在要刻的范围里（没选中、归在别的图层）：自己不刻，但照样参与遮挡
    ghost: bool,
    cover: CoverBudget,
}

/// 白色遮挡的计算量，单位约 1 纳秒（正式版实测）。几何库沿 x 方向扫描，耗时主要看同时叠着多少条边：
/// 几千条横跨画布的斜线，点数不多也要算几秒，而且每条深色线都要和它们求一次。
#[derive(Debug, Default)]
pub(crate) struct CoverBudget(std::cell::Cell<f64>);

const MAX_COVER_WORK: f64 = 5e9;

pub(crate) const TOO_MANY_COVERS: &str =
    "互相遮挡的白色图形太多，算不过来：请先在设计软件里合并路径，或改用转图片";

impl CoverBudget {
    /// 每次与 `cover` 求交、求差之前先扣。
    pub fn spend(&self, cover: &[Shape]) -> Result<(), String> {
        let rings = || cover.iter().flatten();
        let points: usize = rings().map(Vec::len).sum();
        let ((left, _), (right, _)) = bounds_of(rings().flatten());
        let across: f64 = rings()
            .flat_map(|ring| ring.iter().zip(ring.iter().cycle().skip(1)))
            .map(|(p, q)| (p.0 - q.0).abs())
            .sum();
        let stacked = if right > left {
            across / (right - left)
        } else {
            0.0
        };
        let work = points as f64 * (100.0 + 15.0 * stacked);
        self.0.set(self.0.get() + work);
        if self.0.get() > MAX_COVER_WORK {
            return Err(TOO_MANY_COVERS.into());
        }
        Ok(())
    }
}

impl Painter {
    /// 填满与描边各看自己的颜色；`stroke_width` 只用来算白色描边盖住多宽（0 表示不盖）。
    fn closed(
        &mut self,
        rings: Vec<Vec<Point>>,
        kind: Rings,
        stroke: Paint,
        fill: Paint,
        stroke_width: f64,
    ) -> Result<(), String> {
        let inked = stroke == Paint::Ink || fill == Paint::Ink;
        match self.style {
            VectorStyle::Cut => {
                if !self.ghost && (stroke != Paint::Clear || fill != Paint::Clear) {
                    match kind {
                        Rings::Shape => self.out.closed.extend(rings),
                        // 同一图形的外轮廓与孔整组切：切缝补偿按组做，孔反向补偿
                        Rings::Glyphs => self.out.cut_text.push(rings),
                    }
                }
            }
            VectorStyle::Outline => {
                let visible = match fill {
                    Paint::Ink => {
                        let region = region(&rings, kind)?;
                        self.ink.push((bounds_of(rings.iter().flatten()), region));
                        true
                    }
                    Paint::White => {
                        inked || {
                            let white = region(&rings, kind)?;
                            let bounds = bounds_of(rings.iter().flatten());
                            let below: Vec<Shape> = self
                                .ink
                                .iter()
                                .filter(|(ink, _)| touching(*ink, bounds))
                                .flat_map(|(_, ink)| ink.iter().cloned())
                                .collect();
                            self.cover.spend(&below)?;
                            polygon::overlaps(&below, &white)
                        }
                    }
                    Paint::Clear => inked,
                };
                if visible && !self.ghost {
                    self.out.closed.extend(rings);
                }
            }
            VectorStyle::Canvas | VectorStyle::Fill => {
                let fill_all = self.style == VectorStyle::Fill;
                let fill_it = fill == Paint::Ink
                    || (fill_all && fill == Paint::Clear && stroke == Paint::Ink);
                let stroke_it = stroke == Paint::Ink
                    || (fill_all && stroke == Paint::Clear && fill == Paint::Ink);
                if fill_it && !self.ghost {
                    match kind {
                        Rings::Shape => self.out.filled_shapes.extend(rings.iter().cloned()),
                        Rings::Glyphs => self.out.filled_text.push(rings.clone()),
                    }
                }
                if fill == Paint::White {
                    self.erase(region(&rings, kind)?);
                }
                if stroke == Paint::White && stroke_width > 0.0 {
                    for ring in &rings {
                        self.erase(band(ring, true, stroke_width)?);
                    }
                }
                if stroke_it && !self.ghost {
                    self.out.closed.extend(rings);
                }
            }
        }
        Ok(())
    }

    /// 开放线条沿线刻一笔。
    fn open(&mut self, lines: Vec<Vec<Point>>, stroke: Paint, width: f64) -> Result<(), String> {
        match (stroke, self.style) {
            (Paint::Clear, _) | (Paint::White, VectorStyle::Outline) => {}
            (Paint::Ink, _) | (Paint::White, VectorStyle::Cut) => {
                if !self.ghost {
                    self.out.open.extend(lines);
                }
            }
            (Paint::White, VectorStyle::Canvas | VectorStyle::Fill) => {
                for line in lines.iter().filter(|_| width > 0.0) {
                    self.erase(band(line, false, width)?);
                }
            }
        }
        Ok(())
    }

    fn erase(&mut self, area: Vec<Shape>) {
        let below = Below {
            closed: self.out.closed.len(),
            open: self.out.open.len(),
            filled_shapes: self.out.filled_shapes.len(),
            filled_text: self.out.filled_text.len(),
        };
        if below.closed + below.open + below.filled_shapes + below.filled_text > 0 {
            self.out.erasers.push(Eraser { area, below });
        }
    }
}

/// 参与遮挡运算的坐标与线宽上限（画板单位）：几何库遇到非有限数或 1e150 以上的数会直接 panic。
const MAX_COVER_COORDINATE: f64 = 1e7;

fn check_range(values: impl IntoIterator<Item = f64>) -> Result<(), String> {
    if values.into_iter().all(|v| v.abs() <= MAX_COVER_COORDINATE) {
        Ok(())
    } else {
        Err("画板图形的坐标超出范围，请删掉后重画".into())
    }
}

fn region(rings: &[Vec<Point>], kind: Rings) -> Result<Vec<Shape>, String> {
    check_range(rings.iter().flatten().flat_map(|p| [p.0, p.1]))?;
    let rule = match kind {
        Rings::Shape => FillRule::EvenOdd,
        Rings::Glyphs => FillRule::NonZero,
    };
    Ok(polygon::normalize(rings, rule))
}

/// 白色线条盖住的一条带子。
fn band(line: &[Point], closed: bool, width: f64) -> Result<Vec<Shape>, String> {
    check_range(line.iter().flat_map(|p| [p.0, p.1]).chain([width]))?;
    let line = match line {
        [first, middle @ .., last] if closed && first == last => &line[..=middle.len()],
        _ => line,
    };
    Ok(polygon::stroke(line, closed, width))
}

fn number(element: &Value, key: &str) -> f64 {
    element.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

/// 绕中心旋转（弧度，与 Excalidraw 一致：y 向下时为顺时针）。
fn rotate(points: Vec<Point>, center: Point, angle: f64) -> Vec<Point> {
    if angle.abs() < 1e-12 {
        return points;
    }
    let (sin, cos) = angle.sin_cos();
    points
        .into_iter()
        .map(|(x, y)| {
            let (dx, dy) = (x - center.0, y - center.1);
            (
                center.0 + dx * cos - dy * sin,
                center.1 + dx * sin + dy * cos,
            )
        })
        .collect()
}

fn bbox_center(points: &[Point]) -> Point {
    let (min_x, min_y, max_x, max_y) = points.iter().fold(
        (
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ),
        |b, p| (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1)),
    );
    ((min_x + max_x) / 2.0, (min_y + max_y) / 2.0)
}

fn closed_polyline(points: &[Point]) -> bool {
    points.len() > 2 && {
        let (a, b) = (points[0], points[points.len() - 1]);
        (a.0 - b.0).hypot(a.1 - b.1) < 1e-6
    }
}

/// 曲线拆折线的最大弦高误差（画板单位；默认 0.1 mm/单位时为 0.005 mm）。
const CURVE_TOLERANCE: f64 = 0.05;

/// 一个场景里曲线拆出的点数上限：异常文件的几万个点会放大几百倍，不拦会让规划卡死或耗尽内存。
const MAX_CURVE_POINTS: usize = 400_000;

/// 画板拒绝显示坐标超过这个范围的折角箭头（Excalidraw `generateElementShape`），看不见的图形不刻。
const MAX_ELBOW_COORDINATE: f64 = 1e6;

/// 三次贝塞尔拆成折线追加到 `out`（不含起点 `p0`）；段数按二阶差分上界取，保证弦高误差不超限。
fn push_cubic(out: &mut Vec<Point>, p0: Point, c1: Point, c2: Point, p1: Point) {
    let bend = |a: Point, b: Point, c: Point| (a.0 - 2.0 * b.0 + c.0).hypot(a.1 - 2.0 * b.1 + c.1);
    let deviation = 0.75 * bend(p0, c1, c2).max(bend(c1, c2, p1));
    let steps = (deviation / CURVE_TOLERANCE)
        .sqrt()
        .ceil()
        .clamp(1.0, 256.0) as usize;
    for i in 1..steps {
        let t = i as f64 / steps as f64;
        let u = 1.0 - t;
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        out.push((
            a * p0.0 + b * c1.0 + c * c2.0 + d * p1.0,
            a * p0.1 + b * c1.1 + c * c2.1 + d * p1.1,
        ));
    }
    out.push(p1);
}

/// 二次贝塞尔，等价升阶为三次。
fn push_quad(out: &mut Vec<Point>, p0: Point, c: Point, p1: Point) {
    let toward = |p: Point| (p.0 + (c.0 - p.0) * 2.0 / 3.0, p.1 + (c.1 - p.1) * 2.0 / 3.0);
    push_cubic(out, p0, toward(p0), toward(p1), p1);
}

fn has_roundness(element: &Value) -> bool {
    element.get("roundness").is_some_and(|r| !r.is_null())
}

/// 圆角尺寸，与 Excalidraw `getCornerRadius` 一致：类型 1 / 2 取边长的 25%，
/// 类型 3 同样取 25% 但不超过 `value`（默认 32）；`roundness` 为空是直角。
fn corner_radius(side: f64, element: &Value) -> f64 {
    let Some(roundness) = element.get("roundness") else {
        return 0.0;
    };
    match roundness.get("type").and_then(Value::as_u64) {
        Some(1 | 2) => side * 0.25,
        Some(3) => {
            let limit = roundness
                .get("value")
                .and_then(Value::as_f64)
                .filter(|v| *v >= 0.0)
                .unwrap_or(32.0);
            (side * 0.25).min(limit)
        }
        _ => 0.0,
    }
}

/// 圆角矩形（画板同款：每个角一段以角点为控制点的二次曲线），首尾点相同。
fn rounded_rectangle((x, y): Point, w: f64, h: f64, r: f64) -> Vec<Point> {
    let (x1, y1) = (x + w, y + h);
    let corners = [
        ((x1 - r, y), (x1, y), (x1, y + r)),
        ((x1, y1 - r), (x1, y1), (x1 - r, y1)),
        ((x + r, y1), (x, y1), (x, y1 - r)),
        ((x, y + r), (x, y), (x + r, y)),
    ];
    let mut ring = vec![(x + r, y)];
    for (start, corner, end) in corners {
        ring.push(start);
        push_quad(&mut ring, start, corner, end);
    }
    ring
}

/// 圆角菱形（画板同款：每个角一段两个控制点都在角点上的三次曲线），首尾点相同。
/// `rx` / `ry` 是角点到曲线两端的水平 / 垂直距离。画板显示时把顶点取整并偏移最多 1 个单位，这里用真正的中点，
/// 刻出来左右、上下对称。
fn rounded_diamond((x, y): Point, w: f64, h: f64, rx: f64, ry: f64) -> Vec<Point> {
    let (cx, cy, x1, y1) = (x + w / 2.0, y + h / 2.0, x + w, y + h);
    let corners = [
        ((x1 - rx, cy - ry), (x1, cy), (x1 - rx, cy + ry)),
        ((cx + rx, y1 - ry), (cx, y1), (cx - rx, y1 - ry)),
        ((x + rx, cy + ry), (x, cy), (x + rx, cy - ry)),
        ((cx - rx, y + ry), (cx, y), (cx + rx, y + ry)),
    ];
    let mut ring = vec![(cx + rx, y + ry)];
    for (start, corner, end) in corners {
        ring.push(start);
        push_cubic(&mut ring, start, corner, corner, end);
    }
    ring
}

/// 圆滑直线 / 箭头：穿过每个点的 Catmull-Rom 曲线，两端点各重复一次（画板所用 roughjs `curve` 的算法）。
/// 连续重复的点先合并：原样计算会在重复处多绕一个小圈，切割时就是一道多余的切痕。
/// `budget` 是场景里还能拆出的点数，用完报错。
fn smooth_through(mut points: Vec<Point>, budget: &mut usize) -> Result<Vec<Point>, String> {
    points.dedup();
    if let [only] = points[..] {
        // 所有点重合：没有曲线可走，仍按两个点交出去，后面画箭头要用首尾两点
        return Ok(vec![only, only]);
    }
    let last = points.len() - 1;
    let mut out = vec![points[0]];
    for i in 0..last {
        let (before, a) = (points[i.saturating_sub(1)], points[i]);
        let (b, after) = (points[i + 1], points[(i + 2).min(last)]);
        let c1 = (a.0 + (b.0 - before.0) / 6.0, a.1 + (b.1 - before.1) / 6.0);
        let c2 = (b.0 - (after.0 - a.0) / 6.0, b.1 - (after.1 - a.1) / 6.0);
        let before_len = out.len();
        push_cubic(&mut out, a, c1, c2, b);
        *budget = budget
            .checked_sub(out.len() - before_len)
            .ok_or("画板曲线的点太多，请删减或拆成几次生成")?;
    }
    Ok(out)
}

/// 折角箭头（`elbowed`）：画板固定按 16 倒圆，不看 `roundness`；相邻线段短时取线段一半。
fn rounded_elbow(points: &[Point]) -> Vec<Point> {
    let mut out = vec![points[0]];
    for corner in points.windows(3) {
        let (prev, p, next) = (corner[0], corner[1], corner[2]);
        let (to_prev, to_next) = ((prev.0 - p.0, prev.1 - p.1), (next.0 - p.0, next.1 - p.1));
        let (len_prev, len_next) = (to_prev.0.hypot(to_prev.1), to_next.0.hypot(to_next.1));
        let r = 16.0_f64.min(len_prev / 2.0).min(len_next / 2.0);
        if r < 1e-9 {
            out.push(p);
            continue;
        }
        let start = (
            p.0 + to_prev.0 / len_prev * r,
            p.1 + to_prev.1 / len_prev * r,
        );
        let end = (
            p.0 + to_next.0 / len_next * r,
            p.1 + to_next.1 / len_next * r,
        );
        out.push(start);
        push_quad(&mut out, start, p, end);
    }
    out.push(points[points.len() - 1]);
    out
}

/// 箭头头部：在 `tip` 处朝 `from → tip` 方向画两笔。
fn arrow_head(from: Point, tip: Point, length: f64) -> [Vec<Point>; 2] {
    let angle = (tip.1 - from.1).atan2(tip.0 - from.0);
    let wing = |offset: f64| {
        let a = angle + std::f64::consts::PI + offset;
        vec![(tip.0 + length * a.cos(), tip.1 + length * a.sin()), tip]
    };
    [wing(0.45), wing(-0.45)]
}

/// 画板约定：1 mm = 4 个画板单位（前端 `SVG_CANVAS_PX_PER_MM`）；未填成品宽高且无自定义导入比例时一律按它算。
pub(crate) const DEFAULT_VECTOR_UNIT_MM: f64 = 0.25;

/// 三种画板排版共用导入比例，旧场景沿用导入时的缺省值。
fn vector_unit_mm(data: &Value) -> Result<f64, String> {
    match data.get("canvas_mm_per_unit") {
        None | Some(Value::Null) => Ok(DEFAULT_VECTOR_UNIT_MM),
        Some(v) => v
            .as_f64()
            .filter(|u| u.is_finite() && *u > 0.0 && *u <= 100.0)
            .ok_or_else(|| "导入的 SVG 矢量数据画布比例不对，请重新导入".into()),
    }
}

/// 光栅只需比例，不解析矢量路径或把文字转曲。和矢量排版一样取首个有效导入元素。
pub(crate) fn imported_unit_mm(elements: &[Value]) -> Result<Option<f64>, String> {
    elements
        .iter()
        .filter(|e| {
            is_active_scene_element(e) && e.get("type").and_then(Value::as_str) == Some("image")
        })
        .find_map(|e| {
            e.get("customData")?
                .get("moss_vector")
                .filter(|data| data.is_object())
        })
        .map(vector_unit_mm)
        .transpose()
}

/// 导入 SVG 的矢量数据上限：防止异常文件让规划卡死（与前端 `svgImport.js` 的采样上限一致）。
const MAX_VECTOR_IMAGE_POINTS: usize = 400_000;
const MAX_VECTOR_IMAGE_PATHS: usize = 20_000;

/// 解析 `[[x, y], ...]`；坐标须是有限数字。
fn vector_points(value: &Value) -> Result<Vec<Point>, String> {
    let bad = || "导入的 SVG 矢量数据损坏（坐标不是数字），请重新导入".to_owned();
    value
        .as_array()
        .ok_or_else(bad)?
        .iter()
        .map(|p| {
            let p = p.as_array().ok_or_else(bad)?;
            let x = p.first().and_then(Value::as_f64).filter(|v| v.is_finite());
            let y = p.get(1).and_then(Value::as_f64).filter(|v| v.is_finite());
            match (x, y) {
                (Some(x), Some(y)) => Ok((x, y)),
                _ => Err(bad()),
            }
        })
        .collect()
}

/// 图片元素上的导入 SVG 矢量（`customData.moss_vector`，版本 1）放进元素框，返回是否处理了。
///
/// 数据格式（前端 `svgImport.js::buildVectorData` 生成）：`size` 为轮廓原始尺寸（mm），
/// `paths[]` 每项 `rings`（闭合环，同一项内按非零规则一起填，孔已按方向区分）、`open`（开放线）、
/// `fill` / `stroke`（SVG 原样式是否可见），白色的另带 `fill_white` / `stroke_white` 与描边宽度 `stroke_width`（mm）。
/// 坐标为相对轮廓左上角的 mm，按元素框等比拉伸；
/// 元素的翻转（`scale` 为负）与旋转角一并换算。
fn push_vector_image(
    element: &Value,
    (x, y, w, h): (f64, f64, f64, f64),
    angle: f64,
    painter: &mut Painter,
) -> Result<bool, String> {
    let Some(data) = element.get("customData").and_then(|c| c.get("moss_vector")) else {
        return Ok(false);
    };
    if data.get("version").and_then(Value::as_u64) != Some(1) {
        return Err("导入的 SVG 矢量数据版本不认识，请重新导入".into());
    }
    let (src_w, src_h) = match data.get("size").and_then(Value::as_array) {
        Some(pair) if pair.len() == 2 => (
            pair[0].as_f64().filter(|v| v.is_finite() && *v >= 0.0),
            pair[1].as_f64().filter(|v| v.is_finite() && *v >= 0.0),
        ),
        _ => (None, None),
    };
    let (Some(src_w), Some(src_h)) = (src_w, src_h) else {
        return Err("导入的 SVG 矢量数据缺少尺寸，请重新导入".into());
    };
    if painter.out.vector_unit_mm.is_none() && !painter.ghost {
        painter.out.vector_unit_mm = Some(vector_unit_mm(data)?);
    }
    let paths = data
        .get("paths")
        .and_then(Value::as_array)
        .ok_or("导入的 SVG 矢量数据缺少轮廓，请重新导入")?;
    if paths.len() > MAX_VECTOR_IMAGE_PATHS {
        return Err(format!(
            "导入的 SVG 图形太多（{} 个，上限 {MAX_VECTOR_IMAGE_PATHS}），请先在设计软件里合并或简化",
            paths.len()
        ));
    }
    // 等比拉伸到元素框；某一边为 0（一条横线）时用另一边的比例
    let (w, h) = (w.abs(), h.abs());
    let sx = if src_w > 1e-9 {
        w / src_w
    } else {
        h / src_h.max(1e-9)
    };
    let sy = if src_h > 1e-9 { h / src_h } else { sx };
    let flip = |i: usize| {
        element
            .get("scale")
            .and_then(Value::as_array)
            .and_then(|s| s.get(i))
            .and_then(Value::as_f64)
            .is_some_and(|v| v < 0.0)
    };
    let (flip_x, flip_y) = (flip(0), flip(1));
    let center = (x + w / 2.0, y + h / 2.0);
    let place = |points: Vec<Point>| -> Vec<Point> {
        let placed = points
            .into_iter()
            .map(|(px, py)| {
                let u = if flip_x { src_w - px } else { px };
                let v = if flip_y { src_h - py } else { py };
                (x + u * sx, y + v * sy)
            })
            .collect();
        rotate(placed, center, angle)
    };
    let mut total = 0usize;
    let mut count = |points: &[Point]| -> Result<(), String> {
        total += points.len();
        if total > MAX_VECTOR_IMAGE_POINTS {
            return Err(format!(
                "导入的 SVG 轮廓点数超过 {MAX_VECTOR_IMAGE_POINTS}，请先在设计软件里简化路径"
            ));
        }
        Ok(())
    };
    for path in paths {
        let flag = |key: &str| path.get(key).and_then(Value::as_bool).unwrap_or(false);
        let paint = |visible: &str, white: &str| match (flag(visible), flag(white)) {
            (false, _) => Paint::Clear,
            (true, true) => Paint::White,
            (true, false) => Paint::Ink,
        };
        let fill = paint("fill", "fill_white");
        let stroke = paint("stroke", "stroke_white");
        // 白色描边的宽度（mm），按元素框的伸缩换算
        let stroke_width = number(path, "stroke_width").max(0.0) * (sx + sy) / 2.0;
        let mut rings = Vec::new();
        for ring in path
            .get("rings")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let mut ring = vector_points(ring)?;
            count(&ring)?;
            if ring.len() < 3 {
                continue;
            }
            if !closed_polyline(&ring) {
                ring.push(ring[0]);
            }
            rings.push(place(ring));
        }
        let mut open = Vec::new();
        for line in path
            .get("open")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let line = vector_points(line)?;
            count(&line)?;
            if line.len() >= 2 {
                open.push(place(line));
            }
        }
        if !rings.is_empty() {
            painter.closed(rings, Rings::Glyphs, stroke, fill, stroke_width)?;
        }
        // 开放线只看线条颜色（与画板直线一致；填充图形的子路径前端已按闭合处理）
        painter.open(open, stroke, stroke_width)?;
    }
    Ok(true)
}

/// 元素在不在选中集合里（2026-11-16，对齐 LightBurn“只加工选中图形”）：`id` 被选中，
/// 或是绑在选中容器上的文字（`containerId`）。
pub(crate) fn is_selected(element: &Value, ids: &std::collections::HashSet<String>) -> bool {
    ["id", "containerId"].iter().any(|key| {
        element
            .get(*key)
            .and_then(Value::as_str)
            .is_some_and(|id| ids.contains(id))
    })
}

/// 元素是否参与加工（排除已删除、完全透明与摄像头参考底图）。
pub(crate) fn is_active_scene_element(element: &Value) -> bool {
    if element.get("isDeleted").and_then(Value::as_bool) == Some(true)
        || element
            .get("opacity")
            .and_then(Value::as_f64)
            .is_some_and(|o| o <= 0.0)
    {
        return false;
    }
    !(element.get("type").and_then(Value::as_str) == Some("image")
        && element
            .get("customData")
            .and_then(|c| c.get("moss_reference"))
            .and_then(Value::as_bool)
            == Some(true))
}

/// 元素是否为位图图片（`type == "image"` 且不带导入 SVG/DXF 的 `customData.moss_vector`）。
pub(crate) fn is_bitmap_scene_element(element: &Value) -> bool {
    is_active_scene_element(element)
        && element.get("type").and_then(Value::as_str) == Some("image")
        && element
            .get("customData")
            .and_then(|c| c.get("moss_vector"))
            .is_none()
}

/// 按显式图层成员列表从画板场景中切分出各层有效元素，并校验图层元素类型约束：
/// - 同一元素 ID 不能同时出现在多个图层；
/// - 绑定文字（`containerId`）在自身未单独指定图层时跟随容器所在图层；
/// - 位图只能放入 `image`（图片雕刻）层；`engrave` 与 `cut` 层只接受矢量元素。
pub(crate) fn partition_explicit_layers(
    scene: &Value,
    assignments: &[(
        laser_core::gcode::LayerKind,
        std::collections::HashSet<String>,
    )],
) -> Result<Vec<(laser_core::gcode::LayerKind, Vec<Value>)>, String> {
    let elements = scene
        .get("elements")
        .and_then(Value::as_array)
        .or_else(|| scene.as_array())
        .ok_or("画板场景里没有图形")?;

    let mut all_explicit_ids: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for (_, ids) in assignments {
        for id in ids {
            if !all_explicit_ids.insert(id.as_str()) {
                return Err(format!("图形 {id} 不能同时放入多个图层"));
            }
        }
    }

    let active: Vec<&Value> = elements
        .iter()
        .filter(|e| is_active_scene_element(e))
        .collect();
    let mut out = Vec::with_capacity(assignments.len());
    for (kind, ids) in assignments {
        let matched: Vec<Value> = active
            .iter()
            .filter(|element| {
                let id = element.get("id").and_then(Value::as_str);
                let container_id = element.get("containerId").and_then(Value::as_str);
                id.is_some_and(|v| ids.contains(v))
                    || (id.is_none_or(|v| !all_explicit_ids.contains(v))
                        && container_id.is_some_and(|c| ids.contains(c)))
            })
            .map(|e| (*e).clone())
            .collect();

        match kind {
            laser_core::gcode::LayerKind::Image => {}
            laser_core::gcode::LayerKind::Engrave => {
                if matched.iter().any(is_bitmap_scene_element) {
                    return Err("位图只能放入图片雕刻层，矢量雕刻层不能包含位图元素".into());
                }
            }
            laser_core::gcode::LayerKind::Cut => {
                if matched.iter().any(is_bitmap_scene_element) {
                    return Err("切割层只接受矢量图形，位图只能放入图片雕刻层".into());
                }
            }
        }
        out.push((*kind, matched));
    }
    Ok(out)
}

/// 场景（`{"elements": [...]}` 或直接是元素数组）转成矢量几何。`font_for` 为文字找可用字体。
pub(crate) fn sketch_from_scene(
    scene: &Value,
    font_for: &dyn Fn(&str) -> Option<std::path::PathBuf>,
    style: VectorStyle,
) -> Result<SketchGeometry, String> {
    sketch_part(scene, font_for, style, &|_| true)
}

/// 同 [`sketch_from_scene`]，只刻 `keep` 的元素；其余元素不刻，但里面的白色照样盖住要刻的内容。
pub(crate) fn sketch_part(
    scene: &Value,
    font_for: &dyn Fn(&str) -> Option<std::path::PathBuf>,
    style: VectorStyle,
    keep: &dyn Fn(&Value) -> bool,
) -> Result<SketchGeometry, String> {
    let elements = scene
        .get("elements")
        .and_then(Value::as_array)
        .or_else(|| scene.as_array())
        .ok_or("画板场景里没有图形")?;
    let mut painter = Painter {
        style,
        out: SketchGeometry::default(),
        ink: Vec::new(),
        ghost: false,
        cover: CoverBudget::default(),
    };
    let mut curve_budget = MAX_CURVE_POINTS;
    for element in elements {
        if element.get("isDeleted").and_then(Value::as_bool) == Some(true)
            || element
                .get("opacity")
                .and_then(Value::as_f64)
                .is_some_and(|o| o <= 0.0)
        {
            continue;
        }
        painter.ghost = !keep(element);
        let kind = element.get("type").and_then(Value::as_str).unwrap_or("");
        let (x, y) = (number(element, "x"), number(element, "y"));
        let (w, h) = (number(element, "width"), number(element, "height"));
        let angle = number(element, "angle");
        let stroke_width = element
            .get("strokeWidth")
            .and_then(Value::as_f64)
            .unwrap_or(2.0);
        let stroke = if stroke_width > 0.0 {
            paint(element.get("strokeColor"))
        } else {
            Paint::Clear
        };
        let fill = paint(element.get("backgroundColor"));
        // 手绘笔画的粗细随落笔速度变，画出来约是线宽设置的 5 倍
        let drawn_width = if kind == "freedraw" {
            5.0 * stroke_width
        } else {
            stroke_width
        };
        match kind {
            "freedraw" | "line" | "arrow" => {
                let points: Vec<Point> = element
                    .get("points")
                    .and_then(Value::as_array)
                    .map(|points| {
                        points
                            .iter()
                            .filter_map(|p| {
                                let p = p.as_array()?;
                                Some((x + p.first()?.as_f64()?, y + p.get(1)?.as_f64()?))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if points.len() < 2 {
                    // 只有一个点的手绘（点了一下）：画一个极短的点
                    if let Some(&p) = points.first() {
                        painter.open(vec![vec![p, (p.0 + 0.5, p.1)]], stroke, drawn_width)?;
                    }
                    continue;
                }
                let elbowed = kind == "arrow"
                    && element.get("elbowed").and_then(Value::as_bool) == Some(true);
                if elbowed
                    && points.iter().any(|p| {
                        (p.0 - x).abs() > MAX_ELBOW_COORDINATE
                            || (p.1 - y).abs() > MAX_ELBOW_COORDINATE
                    })
                {
                    continue;
                }
                let points = if elbowed {
                    rounded_elbow(&points)
                } else if kind != "freedraw" && points.len() > 2 && has_roundness(element) {
                    smooth_through(points, &mut curve_budget)?
                } else {
                    points
                };
                if points.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
                    return Err("画板图形的坐标超出范围，请删掉后重画".into());
                }
                let center = bbox_center(&points);
                let points = rotate(points, center, angle);
                let closed = kind != "freedraw" && closed_polyline(&points);
                if kind == "arrow" {
                    let length = stroke_width.mul_add(4.0, 8.0);
                    let head = |key: &str, default: bool| match element.get(key) {
                        Some(Value::Null) => false,
                        Some(_) => true,
                        None => default,
                    };
                    let mut heads = Vec::new();
                    if head("endArrowhead", true) {
                        let n = points.len();
                        heads.extend(arrow_head(points[n - 2], points[n - 1], length));
                    }
                    if head("startArrowhead", false) {
                        heads.extend(arrow_head(points[1], points[0], length));
                    }
                    painter.open(heads, stroke, drawn_width)?;
                }
                // 首尾相接的直线是闭合图形，按刻法决定填满 / 描边；其余只看线条颜色
                if closed {
                    painter.closed(vec![points], Rings::Shape, stroke, fill, drawn_width)?;
                } else {
                    painter.open(vec![points], stroke, drawn_width)?;
                }
            }
            "rectangle" | "diamond" | "ellipse" => {
                if w.abs() < 1e-9 || h.abs() < 1e-9 {
                    continue;
                }
                let (x0, y0) = (x.min(x + w), y.min(y + h));
                let (w, h) = (w.abs(), h.abs());
                let shape: Vec<Point> = match kind {
                    "rectangle" if corner_radius(w.min(h), element) > 0.0 => {
                        rounded_rectangle((x0, y0), w, h, corner_radius(w.min(h), element))
                    }
                    "diamond" if corner_radius(w.min(h), element) > 0.0 => rounded_diamond(
                        (x0, y0),
                        w,
                        h,
                        corner_radius(w / 2.0, element),
                        corner_radius(h / 2.0, element),
                    ),
                    "rectangle" => vec![
                        (x0, y0),
                        (x0 + w, y0),
                        (x0 + w, y0 + h),
                        (x0, y0 + h),
                        (x0, y0),
                    ],
                    "diamond" => vec![
                        (x0 + w / 2.0, y0),
                        (x0 + w, y0 + h / 2.0),
                        (x0 + w / 2.0, y0 + h),
                        (x0, y0 + h / 2.0),
                        (x0 + w / 2.0, y0),
                    ],
                    _ => {
                        // 椭圆按周长取点，至少 48 个，最多 360 个
                        let perimeter = std::f64::consts::PI * (w + h) / 2.0;
                        let steps = (perimeter / 2.0).clamp(48.0, 360.0) as usize;
                        let mut ring: Vec<Point> = (0..steps)
                            .map(|i| {
                                let t = i as f64 / steps as f64 * std::f64::consts::TAU;
                                (
                                    x0 + w / 2.0 * (1.0 + t.cos()),
                                    y0 + h / 2.0 * (1.0 + t.sin()),
                                )
                            })
                            .collect();
                        ring.push(ring[0]);
                        ring
                    }
                };
                let shape = rotate(shape, (x0 + w / 2.0, y0 + h / 2.0), angle);
                painter.closed(vec![shape], Rings::Shape, stroke, fill, drawn_width)?;
            }
            "text" => {
                let text = element
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                // 不刻的文字只有白色、或轮廓刻法下当深色底时才有用，其余不必找字体
                let unused =
                    painter.ghost && stroke != Paint::White && style != VectorStyle::Outline;
                if text.is_empty() || stroke == Paint::Clear || unused {
                    continue;
                }
                let font_size = element
                    .get("fontSize")
                    .and_then(Value::as_f64)
                    .filter(|size| *size > 0.0)
                    .unwrap_or(20.0);
                let font = font_for(text).ok_or("找不到能显示画板文字的字体")?;
                let data = laser_core::font::load_font_bytes(&font)
                    .map_err(|_| "画板文字的字体读不出来")?;
                let layout = laser_core::font::layout_text_advanced(
                    &data,
                    laser_core::font::preferred_face_index(&data),
                    text,
                    &laser_core::font::TextLayoutOptions {
                        height_mm: font_size,
                        alignment: match element.get("textAlign").and_then(Value::as_str) {
                            Some("center") => laser_core::font::TextAlignment::Center,
                            Some("right") => laser_core::font::TextAlignment::Right,
                            _ => laser_core::font::TextAlignment::Left,
                        },
                        ..Default::default()
                    },
                )
                .map_err(|error| format!("画板文字转轮廓失败：{error}"))?;
                // 焊接（2026-11-17 技术书 r44，与文字任务相同）：交叠的笔画合成一笔，描边时交叠处不多一道线；
                // 并集与缩放、旋转无关，在字形坐标里做即可
                let (welded, _) = laser_core::engine::weld_contours(&layout.paths)
                    .map_err(|error| format!("画板文字合并笔画失败：{error}"))?;
                // 字形块放进文字元素的框：等比缩放、左上对齐
                let scale = if layout.width > 0.0 && layout.height > 0.0 && w > 0.0 && h > 0.0 {
                    (w / layout.width).min(h / layout.height)
                } else {
                    1.0
                };
                let center = (x + w / 2.0, y + h / 2.0);
                let glyphs: Vec<Vec<Point>> = welded
                    .iter()
                    .map(|path| {
                        let placed = path
                            .iter()
                            .map(|(px, py)| (x + px * scale, y + py * scale))
                            .collect();
                        rotate(placed, center, angle)
                    })
                    .collect();
                // 文字的笔画就是填充，填满和描边同一个颜色
                painter.closed(glyphs, Rings::Glyphs, stroke, stroke, 0.0)?;
            }
            // 导入的 SVG（2026-11-26）：图片元素带着 `customData.moss_vector` 矢量轮廓时按矢量刻，
            // 画布上看到的是 SVG 原图（孔洞、颜色都对），刀路用的是同一份轮廓
            // 摄像头参考底图（2026-11-26，`customData.moss_reference`）只作摆位参考，永远不雕刻
            "image"
                if element
                    .get("customData")
                    .and_then(|c| c.get("moss_reference"))
                    .and_then(Value::as_bool)
                    == Some(true) => {}
            "image" => {
                let vector = push_vector_image(element, (x, y, w, h), angle, &mut painter)?;
                painter.out.has_image |= !vector && !painter.ghost;
            }
            // 框架、嵌入网页等不是要刻的图形
            _ => {}
        }
    }
    Ok(painter.out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn no_font(_: &str) -> Option<std::path::PathBuf> {
        None
    }

    #[test]
    fn freehand_strokes_stay_open_centerlines_and_shapes_are_closed() {
        let scene = json!({"elements": [
            {"type": "freedraw", "x": 10, "y": 10, "points": [[0, 0], [5, 2], [10, 0]], "strokeColor": "#1e1e1e", "backgroundColor": "transparent", "strokeWidth": 2},
            {"type": "rectangle", "x": 0, "y": 0, "width": 20, "height": 10, "strokeColor": "#1e1e1e", "backgroundColor": "#ffc9c9", "strokeWidth": 2},
            {"type": "ellipse", "x": 30, "y": 0, "width": 10, "height": 10, "strokeColor": "#1e1e1e", "backgroundColor": "transparent", "strokeWidth": 1},
            {"type": "rectangle", "x": 0, "y": 0, "width": 5, "height": 5, "isDeleted": true, "strokeColor": "#000"},
        ]});
        let sketch = sketch_from_scene(&scene, &no_font, VectorStyle::Canvas).unwrap();
        assert_eq!(
            sketch.open,
            vec![vec![(10.0, 10.0), (15.0, 12.0), (20.0, 10.0)]]
        );
        assert_eq!(sketch.closed.len(), 2, "矩形与椭圆描边");
        assert_eq!(sketch.filled_shapes.len(), 1, "只有矩形有填充色");
        assert!(!sketch.has_image);
    }

    #[test]
    fn arrows_get_heads_and_rotation_is_applied() {
        let scene = json!([
            {"type": "arrow", "x": 0, "y": 0, "points": [[0, 0], [100, 0]], "strokeColor": "#000", "strokeWidth": 1, "endArrowhead": "arrow", "startArrowhead": null},
            {"type": "rectangle", "x": 0, "y": 0, "width": 10, "height": 10, "angle": std::f64::consts::FRAC_PI_2, "strokeColor": "#000", "backgroundColor": "transparent"},
        ]);
        let sketch = sketch_from_scene(&scene, &no_font, VectorStyle::Canvas).unwrap();
        assert_eq!(sketch.open.len(), 3, "箭杆 + 两笔箭头");
        // 正方形绕中心转 90° 后仍占同一范围
        let (min_x, min_y, max_x, max_y) = SketchGeometry {
            closed: sketch.closed.clone(),
            ..Default::default()
        }
        .bounds()
        .unwrap();
        assert!((min_x - 0.0).abs() < 1e-9 && (max_x - 10.0).abs() < 1e-9);
        assert!((min_y - 0.0).abs() < 1e-9 && (max_y - 10.0).abs() < 1e-9);
    }

    /// 点到折线的最短距离。
    fn distance_to(path: &[Point], p: Point) -> f64 {
        path.windows(2)
            .map(|s| {
                let (d, v) = (
                    (s[1].0 - s[0].0, s[1].1 - s[0].1),
                    (p.0 - s[0].0, p.1 - s[0].1),
                );
                let len2 = d.0 * d.0 + d.1 * d.1;
                let t = if len2 > 0.0 {
                    ((v.0 * d.0 + v.1 * d.1) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                (v.0 - t * d.0).hypot(v.1 - t * d.1)
            })
            .fold(f64::INFINITY, f64::min)
    }

    /// 画板上画成圆角的矩形 / 菱形，刀路也要是圆角（描边与填满同一圈）；直角的不变。
    #[test]
    fn rounded_rectangles_and_diamonds_keep_canvas_corners() {
        let sketch_of = |kind: &str, w: f64, h: f64, roundness: Value| {
            let scene = json!([{"type": kind, "x": 0, "y": 0, "width": w, "height": h,
                "roundness": roundness, "strokeColor": "#000", "backgroundColor": "#ffc9c9"}]);
            let sketch = sketch_from_scene(&scene, &no_font, VectorStyle::Canvas).unwrap();
            assert_eq!(sketch.closed, sketch.filled_shapes, "描边与填满用同一圈");
            sketch.closed[0].clone()
        };
        // (圆角设置, 宽, 高, 预期圆角)：自适应封顶 32、自适应小图 25%、自定义上限、按比例 25%
        for (roundness, w, h, r) in [
            (json!({"type": 3}), 400.0, 200.0, 32.0),
            (json!({"type": 3}), 80.0, 40.0, 10.0),
            (json!({"type": 3, "value": 12}), 400.0, 200.0, 12.0),
            (json!({"type": 2}), 400.0, 200.0, 50.0),
        ] {
            let ring = sketch_of("rectangle", w, h, roundness);
            assert_eq!(ring.first(), ring.last());
            // 二次曲线中点离角点 r/4；直边原样保留，四角都不再碰到直角顶点
            let corners = [
                ((0.0, 0.0), (1.0, 1.0)),
                ((w, 0.0), (-1.0, 1.0)),
                ((w, h), (-1.0, -1.0)),
                ((0.0, h), (1.0, -1.0)),
            ];
            for ((cx, cy), (sx, sy)) in corners {
                let mid = (cx + sx * r / 4.0, cy + sy * r / 4.0);
                assert!(distance_to(&ring, mid) <= CURVE_TOLERANCE, "r={r} {mid:?}");
                assert!(distance_to(&ring, (cx, cy)) > r / 4.0);
                assert!(ring.contains(&(cx + sx * r, cy)) && ring.contains(&(cx, cy + sy * r)));
            }
        }
        for sharp in [json!(null), json!({"type": 9})] {
            assert_eq!(sketch_of("rectangle", 400.0, 200.0, sharp.clone()).len(), 5);
            assert_eq!(sketch_of("diamond", 400.0, 200.0, sharp).len(), 5);
        }
        // 菱形：两个控制点都在角点上，曲线中点 = 角点 * 3/4 + 两端平均 / 4
        let ring = sketch_of("diamond", 400.0, 200.0, json!({"type": 2}));
        assert_eq!(ring.first(), ring.last());
        for mid in [
            (200.0, 6.25),
            (387.5, 100.0),
            (200.0, 193.75),
            (12.5, 100.0),
        ] {
            assert!(distance_to(&ring, mid) <= CURVE_TOLERANCE, "{mid:?}");
        }
    }

    /// 圆滑直线 / 箭头按画板同款曲线走并穿过每个点；折角箭头倒圆；箭头方向跟随曲线末端；直线与手绘不变。
    #[test]
    fn rounded_lines_and_arrows_follow_canvas_curves() {
        let sketch_of = |extra: Value| {
            let mut element = json!({"type": "line", "x": 0, "y": 0, "points": [[0, 0], [100, 0], [100, 100]],
                "strokeColor": "#000", "strokeWidth": 1});
            element
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            sketch_from_scene(&json!([element]), &no_font, VectorStyle::Canvas).unwrap()
        };
        let curve = &sketch_of(json!({"roundness": {"type": 2}})).open[0];
        assert!(curve.contains(&(0.0, 0.0)) && curve.contains(&(100.0, 0.0)));
        assert_eq!(curve.last(), Some(&(100.0, 100.0)));
        // 第一段控制点 (16.67, 0)、(83.33, -16.67)，中点 (50, -6.25)
        assert!(distance_to(curve, (50.0, -6.25)) <= CURVE_TOLERANCE);

        let arrow =
            sketch_of(json!({"type": "arrow", "roundness": {"type": 2}, "endArrowhead": "arrow"}));
        assert_eq!(arrow.open.len(), 3);
        let shaft = arrow.open.iter().find(|p| p.len() > 2).unwrap();
        let (from, tip) = (shaft[shaft.len() - 2], shaft[shaft.len() - 1]);
        let wings: Vec<_> = arrow.open.iter().filter(|p| p.len() == 2).collect();
        let back = (
            (wings[0][0].0 + wings[1][0].0) / 2.0 - tip.0,
            (wings[0][0].1 + wings[1][0].1) / 2.0 - tip.1,
        );
        let along = (from.0 - tip.0, from.1 - tip.1);
        assert!(
            (back.0 * along.1 - back.1 * along.0).abs() < 1e-6,
            "箭头对准曲线末端"
        );

        let elbow = &sketch_of(
            json!({"type": "arrow", "elbowed": true, "roundness": null, "endArrowhead": null}),
        )
        .open[0];
        assert!(elbow.contains(&(84.0, 0.0)) && elbow.contains(&(100.0, 16.0)));
        assert!(!elbow.contains(&(100.0, 0.0)));

        for straight in [
            json!({}),
            json!({"type": "freedraw", "roundness": {"type": 2}}),
        ] {
            assert_eq!(
                sketch_of(straight).open[0],
                [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)]
            );
        }
        let closed = sketch_of(
            json!({"roundness": {"type": 2}, "points": [[0, 0], [100, 0], [50, 80], [0, 0]]}),
        );
        assert_eq!(
            (closed.closed.len(), closed.open.len()),
            (1, 0),
            "首尾相接仍算闭合"
        );
    }

    /// 重复点不绕小圈；画板不显示的超大折角箭头不刻；溢出和点数爆炸明确报错，不带着坏坐标往下走。
    #[test]
    fn degenerate_curves_never_reach_the_toolpath() {
        let convert = |extra: Value| {
            let mut element = json!({"type": "line", "x": 0, "y": 0, "roundness": {"type": 2},
                "strokeColor": "#000", "strokeWidth": 1});
            element
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            sketch_from_scene(&json!([element]), &no_font, VectorStyle::Cut)
        };
        let clean = convert(json!({"points": [[0, 0], [120, 0], [120, 120]]})).unwrap();
        for points in [
            json!([[0, 0], [120, 0], [120, 0], [120, 120]]),
            json!([[0, 0], [0, 0], [120, 0], [120, 120], [120, 120]]),
        ] {
            assert_eq!(convert(json!({"points": points})).unwrap().open, clean.open);
        }
        let dot = convert(json!({"points": [[5, 5], [5, 5], [5, 5]]})).unwrap();
        assert!(dot.open.iter().flatten().all(|p| *p == (5.0, 5.0)));

        let dot_arrow =
            convert(json!({"type": "arrow", "points": [[5, 5], [5, 5], [5, 5]]})).unwrap();
        assert!(dot_arrow.open.iter().flatten().all(|p| p.0.is_finite()));

        let elbow = |far: f64| {
            convert(
                json!({"type": "arrow", "elbowed": true, "endArrowhead": null,
                "points": [[0, 0], [far, 0], [far, 50]]}),
            )
        };
        assert_eq!(elbow(1_000_000.0).unwrap().open.len(), 1);
        assert!(elbow(1_000_001.0).unwrap().open.is_empty());

        assert!(convert(json!({"points": [[-1e308, 0], [1e308, 0], [-1e308, 9]]})).is_err());
        let zigzag: Vec<_> = (0..5_000).map(|i| json!([(i % 2) * 10_000, 0])).collect();
        assert!(convert(json!({ "points": zigzag })).is_err());
    }

    /// 画板文字转轮廓后先焊接（r44）：输出首尾点相同的闭合轮廓，填满与描边用同一组焊接后的轮廓。
    #[test]
    fn text_elements_become_welded_glyph_contours() {
        let font = std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/fonts/geometry.ttf"
        ));
        let scene = json!([
            {"type": "text", "x": 0, "y": 0, "width": 40, "height": 20, "text": "AB", "fontSize": 20,
             "strokeColor": "#1e1e1e", "strokeWidth": 1},
        ]);
        let sketch =
            sketch_from_scene(&scene, &|_| Some(font.clone()), VectorStyle::Canvas).unwrap();
        assert!(!sketch.closed.is_empty());
        for ring in &sketch.closed {
            assert_eq!(ring.first(), ring.last(), "焊接输出闭合轮廓");
        }
        assert_eq!(sketch.filled_text.len(), 1);
        assert_eq!(sketch.filled_text[0], sketch.closed);
    }

    /// r46：刻法选择——轮廓只描边（只设背景色的图形也描边、文字不填），填充把闭合图形与文字都填满，
    /// 开放线条始终刻一笔；按画布颜色保持原行为。
    #[test]
    fn vector_style_switches_closed_shapes_between_outline_and_fill() {
        let scene = json!([
            {"type": "rectangle", "x": 0, "y": 0, "width": 20, "height": 10, "strokeColor": "#1e1e1e", "backgroundColor": "transparent", "strokeWidth": 1},
            {"type": "ellipse", "x": 30, "y": 0, "width": 10, "height": 10, "strokeColor": "transparent", "backgroundColor": "#ffc9c9"},
            {"type": "line", "x": 0, "y": 20, "points": [[0, 0], [10, 0]], "strokeColor": "#000", "strokeWidth": 1},
            {"type": "line", "x": 0, "y": 30, "points": [[0, 0], [10, 0], [5, 8], [0, 0]], "strokeColor": "#000", "strokeWidth": 1},
        ]);
        let canvas = sketch_from_scene(&scene, &no_font, VectorStyle::Canvas).unwrap();
        assert_eq!(
            (
                canvas.filled_shapes.len(),
                canvas.closed.len(),
                canvas.open.len()
            ),
            (1, 2, 1)
        );
        let outline = sketch_from_scene(&scene, &no_font, VectorStyle::Outline).unwrap();
        assert_eq!(
            (
                outline.filled_shapes.len(),
                outline.closed.len(),
                outline.open.len()
            ),
            (0, 3, 1)
        );
        let fill = sketch_from_scene(&scene, &no_font, VectorStyle::Fill).unwrap();
        assert_eq!(
            (fill.filled_shapes.len(), fill.closed.len(), fill.open.len()),
            (3, 3, 1)
        );

        let font = std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/fonts/geometry.ttf"
        ));
        let text = json!([{"type": "text", "x": 0, "y": 0, "width": 40, "height": 20, "text": "AB",
            "fontSize": 20, "strokeColor": "#1e1e1e", "strokeWidth": 1}]);
        let with_font = |style| sketch_from_scene(&text, &|_| Some(font.clone()), style).unwrap();
        assert!(
            with_font(VectorStyle::Outline).filled_text.is_empty(),
            "轮廓：文字只描边"
        );
        assert_eq!(with_font(VectorStyle::Fill).filled_text.len(), 1);
        assert_eq!(with_font(VectorStyle::Canvas).filled_text.len(), 1);
        // r47 切割：闭合图形都描（切），不填；文字整组放进 cut_text，不进 closed / filled_text
        let cut = sketch_from_scene(&scene, &no_font, VectorStyle::Cut).unwrap();
        assert_eq!(
            (cut.filled_shapes.len(), cut.closed.len(), cut.open.len()),
            (0, 3, 1)
        );
        let cut_text = with_font(VectorStyle::Cut);
        assert_eq!(cut_text.cut_text.len(), 1);
        assert!(cut_text.closed.is_empty() && cut_text.filled_text.is_empty());
        assert!(!cut_text.has_fills());
        assert!(VectorStyle::parse(Some("hatch")).is_err());
        assert_eq!(VectorStyle::parse(None).unwrap(), VectorStyle::Canvas);
    }

    fn svg_image(custom: serde_json::Value) -> serde_json::Value {
        json!({"elements": [
            {"type": "image", "x": 5, "y": 0, "width": 20, "height": 20, "customData": {"moss_vector": custom}},
        ]})
    }

    fn square_with_hole() -> serde_json::Value {
        json!({
            "version": 1,
            "size": [10, 10],
            "paths": [{
                "rings": [
                    [[0, 0], [10, 0], [10, 10], [0, 10], [0, 0]],
                    [[3, 3], [3, 7], [7, 7], [7, 3], [3, 3]]
                ],
                "open": [],
                "fill": true,
                "stroke": false
            }, {
                "rings": [],
                "open": [[[0, 12], [10, 12]]],
                "fill": false,
                "stroke": true
            }]
        })
    }

    /// 轮廓刻法：压在深色上的白图案要描边，单独的白框（SVG 常见的白底）不描；切割不看颜色。
    #[test]
    fn white_shapes_are_outlined_only_on_dark_fills_and_always_cut() {
        let scene = json!([
            {"type": "rectangle", "x": 0, "y": 0, "width": 100, "height": 100, "strokeColor": "transparent", "backgroundColor": "#ffffff"},
            {"type": "rectangle", "x": 10, "y": 10, "width": 40, "height": 40, "strokeColor": "transparent", "backgroundColor": "#1e1e1e"},
            {"type": "ellipse", "x": 20, "y": 20, "width": 20, "height": 20, "strokeColor": "transparent", "backgroundColor": "#ffffff"},
            {"type": "line", "x": 0, "y": 80, "points": [[0, 0], [10, 0]], "strokeColor": "#ffffff", "strokeWidth": 1},
        ]);
        let outline = sketch_from_scene(&scene, &no_font, VectorStyle::Outline).unwrap();
        assert_eq!((outline.closed.len(), outline.open.len()), (2, 0));
        assert_eq!(outline.bounds(), Some((10.0, 10.0, 50.0, 50.0)));
        assert!(outline.erasers.is_empty());
        let cut = sketch_from_scene(&scene, &no_font, VectorStyle::Cut).unwrap();
        assert_eq!((cut.closed.len(), cut.open.len()), (3, 1));
        // 填充：垫在最底下的白框什么都没盖住
        let fill = sketch_from_scene(&scene, &no_font, VectorStyle::Fill).unwrap();
        assert_eq!((fill.filled_shapes.len(), fill.erasers.len()), (1, 2));
    }

    /// 几何库遇到过大的数会 panic，要先拦成错误。
    #[test]
    fn absurd_white_geometry_is_an_error_not_a_panic() {
        let dark = json!({"type": "rectangle", "x": 0, "y": 0, "width": 9, "height": 9, "backgroundColor": "#000000"});
        let line = |width: f64| json!({"type": "freedraw", "x": 0, "y": 0, "points": [[0, 0], [10, 0]], "strokeColor": "#ffffff", "strokeWidth": width});
        let far = |color: &str| json!({"type": "rectangle", "x": 1e160, "y": 0, "width": 10, "height": 10, "backgroundColor": color});
        for (element, style) in [
            (line(1e308), VectorStyle::Fill),
            (line(1e160), VectorStyle::Fill),
            (far("#ffffff"), VectorStyle::Canvas),
            (far("#000000"), VectorStyle::Outline),
        ] {
            let error = sketch_from_scene(&json!([dark, element]), &no_font, style).unwrap_err();
            assert!(error.contains("超出范围"), "{error}");
        }
    }

    #[test]
    fn imported_svg_white_paths_erase_instead_of_burning() {
        let ring = |a: f64, b: f64| json!([[a, a], [b, a], [b, b], [a, b], [a, a]]);
        let data = |white: bool| {
            json!({"version": 1, "size": [10, 10], "paths": [
                {"rings": [ring(0.0, 10.0)], "open": [], "fill": true, "stroke": false},
                {"rings": [ring(3.0, 7.0)], "open": [], "fill": true, "stroke": false, "fill_white": white},
                {"rings": [], "open": [[[0, 1], [10, 1]]], "fill": false, "stroke": true, "stroke_white": white, "stroke_width": 0.5},
            ]})
        };
        let paint = |white| {
            sketch_from_scene(&svg_image(data(white)), &no_font, VectorStyle::Fill).unwrap()
        };
        let white = paint(true);
        assert_eq!(
            (
                white.filled_text.len(),
                white.open.len(),
                white.erasers.len()
            ),
            (1, 0, 2)
        );
        // 元素框是原尺寸的 2 倍：4×4 的白块变成 8×8，0.5 宽的白线变成 1 宽
        let area = |i: usize| polygon::area(&white.erasers[i].area);
        assert!((area(0) - 64.0).abs() < 1e-6);
        assert!((area(1) - (20.0 + std::f64::consts::FRAC_PI_4)).abs() < 0.05);
        // 以前导入的数据没有白色标记，照旧都刻
        let old = paint(false);
        assert_eq!(
            (old.filled_text.len(), old.open.len(), old.erasers.len()),
            (2, 1, 0)
        );
    }

    #[test]
    fn imported_svg_images_carve_as_vectors_with_holes_grouped() {
        let sketch = sketch_from_scene(
            &svg_image(square_with_hole()),
            &no_font,
            VectorStyle::Canvas,
        )
        .unwrap();
        assert!(!sketch.has_image, "带矢量数据的导入 SVG 不算位图");
        assert_eq!(sketch.filled_text.len(), 1, "外轮廓与孔是同一组非零填充");
        assert_eq!(sketch.filled_text[0].len(), 2);
        assert!(sketch.closed.is_empty(), "原样式只填不描");
        // 10 mm 的轮廓拉伸到 20 的元素框、左移 5
        assert_eq!(sketch.filled_text[0][0][1], (25.0, 0.0));
        assert_eq!(sketch.filled_text[0][1][2], (19.0, 14.0));
        assert_eq!(
            sketch.open,
            vec![vec![(5.0, 24.0), (25.0, 24.0)]],
            "描边的开放线照刻一笔"
        );

        let outline = sketch_from_scene(
            &svg_image(square_with_hole()),
            &no_font,
            VectorStyle::Outline,
        )
        .unwrap();
        assert!(outline.filled_text.is_empty());
        assert_eq!(outline.closed.len(), 2, "轮廓刻法：外轮廓与孔都描边");

        let cut =
            sketch_from_scene(&svg_image(square_with_hole()), &no_font, VectorStyle::Cut).unwrap();
        assert_eq!(cut.cut_text.len(), 1, "切割：外轮廓与孔整组切，孔反向补偿");
        assert_eq!(cut.cut_text[0].len(), 2);
        assert!(!cut.has_fills());
    }

    #[test]
    fn imported_svg_follows_element_flip_and_rotation() {
        let mut scene = svg_image(square_with_hole());
        scene["elements"][0]["scale"] = json!([-1, 1]);
        let flipped = sketch_from_scene(&scene, &no_font, VectorStyle::Canvas).unwrap();
        // 水平翻转：原 (10, 0) 落到框左边
        assert_eq!(flipped.filled_text[0][0][1], (5.0, 0.0));
        scene["elements"][0]["scale"] = json!([1, 1]);
        scene["elements"][0]["angle"] = json!(std::f64::consts::PI);
        let turned = sketch_from_scene(&scene, &no_font, VectorStyle::Canvas).unwrap();
        let (px, py) = turned.filled_text[0][0][0];
        assert!(
            (px - 25.0).abs() < 1e-9 && (py - 20.0).abs() < 1e-9,
            "转 180° 后左上角到右下角：{px},{py}"
        );
    }

    #[test]
    fn imported_svg_rejects_broken_or_oversized_data() {
        let mut bad = square_with_hole();
        bad["version"] = json!(2);
        assert!(
            sketch_from_scene(&svg_image(bad), &no_font, VectorStyle::Canvas)
                .unwrap_err()
                .contains("版本")
        );
        let mut bad = square_with_hole();
        bad["paths"][0]["rings"][0][1] = json!(["a", 0]);
        assert!(
            sketch_from_scene(&svg_image(bad), &no_font, VectorStyle::Canvas)
                .unwrap_err()
                .contains("损坏")
        );
        let mut bad = square_with_hole();
        bad.as_object_mut().unwrap().remove("size");
        assert!(
            sketch_from_scene(&svg_image(bad), &no_font, VectorStyle::Canvas)
                .unwrap_err()
                .contains("尺寸")
        );
        let huge: Vec<_> = (0..=MAX_VECTOR_IMAGE_POINTS)
            .map(|i| json!([i % 10, i % 7]))
            .collect();
        let big =
            json!({"version": 1, "size": [10, 10], "paths": [{"rings": [huge], "fill": true}]});
        assert!(
            sketch_from_scene(&svg_image(big), &no_font, VectorStyle::Canvas)
                .unwrap_err()
                .contains("点数")
        );
    }

    #[test]
    fn camera_reference_images_are_never_carved() {
        let scene = json!({"elements": [
            {"type": "image", "x": 0, "y": 0, "width": 480, "height": 360, "customData": {"moss_reference": true}},
            {"type": "rectangle", "x": 10, "y": 10, "width": 20, "height": 10, "strokeColor": "#000", "backgroundColor": "transparent"},
        ]});
        let sketch = sketch_from_scene(&scene, &no_font, VectorStyle::Canvas).unwrap();
        assert!(!sketch.has_image, "参考底图不算位图，矢量模式照常");
        assert_eq!(sketch.closed.len(), 1, "只刻矩形");
        assert_eq!(
            sketch.bounds(),
            Some((10.0, 10.0, 30.0, 20.0)),
            "排版范围不含参考底图"
        );
        let only_reference = json!({"elements": [
            {"type": "image", "x": 0, "y": 0, "width": 480, "height": 360, "customData": {"moss_reference": true}},
        ]});
        assert!(
            sketch_from_scene(&only_reference, &no_font, VectorStyle::Canvas)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn images_are_flagged_and_invisible_strokes_skipped() {
        let scene = json!({"elements": [
            {"type": "image", "x": 0, "y": 0, "width": 10, "height": 10},
            {"type": "line", "x": 0, "y": 0, "points": [[0, 0], [5, 5]], "strokeColor": "transparent"},
        ]});
        let sketch = sketch_from_scene(&scene, &no_font, VectorStyle::Canvas).unwrap();
        assert!(sketch.has_image);
        assert!(sketch.is_empty());
        assert!(sketch_from_scene(&json!({"nothing": 1}), &no_font, VectorStyle::Canvas).is_err());
    }

    #[test]
    fn partition_explicit_layers_validates_membership_types_and_bound_text() {
        use laser_core::gcode::LayerKind;
        let svg_vec = json!({
            "version": 1,
            "size": [10, 10],
            "paths": [{"rings": [[[0, 0], [10, 0], [10, 10], [0, 10], [0, 0]]], "fill": false, "stroke": true}]
        });
        let scene = json!({"elements": [
            {"id": "bmp-1", "type": "image", "x": 0, "y": 0, "width": 20, "height": 20},
            {"id": "ref-1", "type": "image", "x": 0, "y": 0, "width": 100, "height": 100, "customData": {"moss_reference": true}},
            {"id": "del-1", "type": "rectangle", "x": 0, "y": 0, "width": 10, "height": 10, "isDeleted": true},
            {"id": "svg-1", "type": "image", "x": 30, "y": 0, "width": 10, "height": 10, "customData": {"moss_vector": svg_vec}},
            {"id": "box-1", "type": "rectangle", "x": 0, "y": 30, "width": 40, "height": 20, "strokeColor": "#e03131"},
            {"id": "txt-bound-follow", "type": "text", "containerId": "box-1", "x": 5, "y": 35, "width": 20, "height": 10, "text": "A"},
            {"id": "box-2", "type": "rectangle", "x": 60, "y": 30, "width": 40, "height": 20, "strokeColor": "#e03131"},
            {"id": "txt-bound-override", "type": "text", "containerId": "box-2", "x": 65, "y": 35, "width": 20, "height": 10, "text": "B"},
        ]});

        let set = |ids: &[&str]| -> std::collections::HashSet<String> {
            ids.iter().map(|s| (*s).to_owned()).collect()
        };

        // 显式归层：导入 SVG 可入切割或雕刻层；未单独归层的绑定文字跟随容器，单独归层的绑定文字走显式层
        let parts = partition_explicit_layers(
            &scene,
            &[
                (LayerKind::Image, set(&["bmp-1", "ref-1", "del-1"])),
                (LayerKind::Engrave, set(&["txt-bound-override"])),
                (LayerKind::Cut, set(&["svg-1", "box-1", "box-2"])),
            ],
        )
        .unwrap();
        let ids_of = |idx: usize| -> Vec<String> {
            parts[idx]
                .1
                .iter()
                .filter_map(|e| e.get("id").and_then(Value::as_str).map(str::to_owned))
                .collect()
        };
        assert_eq!(ids_of(0), vec!["bmp-1"]);
        assert_eq!(ids_of(1), vec!["txt-bound-override"]);
        assert_eq!(
            ids_of(2),
            vec!["svg-1", "box-1", "txt-bound-follow", "box-2"]
        );

        // 同一元素 ID 跨层重复拒绝
        assert!(
            partition_explicit_layers(
                &scene,
                &[
                    (LayerKind::Engrave, set(&["box-1"])),
                    (LayerKind::Cut, set(&["box-1"])),
                ],
            )
            .unwrap_err()
            .contains("多个图层")
        );

        // 位图放入矢量雕刻层或切割层一律拒绝
        assert!(
            partition_explicit_layers(&scene, &[(LayerKind::Engrave, set(&["bmp-1"]))])
                .unwrap_err()
                .contains("图片雕刻层")
        );
        assert!(
            partition_explicit_layers(&scene, &[(LayerKind::Cut, set(&["bmp-1"]))])
                .unwrap_err()
                .contains("矢量")
        );
    }
}
