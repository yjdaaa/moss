//! 切缝补偿：按非零环绕整理出干净边界，再整体外扩或内缩（凸角补圆弧）。

use super::MAX_KERF_MM;
use crate::polygon::{Join, normalize, offset};
use crate::safety::SafetyError;
use crate::vector_plan::{FillRule, close_contour};
use laser_contracts::geometry::Point;

/// 补偿运算的边数上限：再多说明图形不适合切割。
const MAX_OFFSET_EDGES: usize = 200_000;

/// 切缝补偿结果：闭合轮廓（首尾点相同）与补偿前后的轮廓数。
#[derive(Debug, Clone, PartialEq)]
pub struct KerfOffset {
    pub contours: Vec<Vec<Point>>,
    pub before: usize,
    pub after: usize,
}

/// 切缝补偿（见模块说明）：`kerf_mm` 正值往外、负值往里，内孔反向；轮廓按非零环绕解释。
pub fn offset_contours(contours: &[Vec<Point>], kerf_mm: f64) -> Result<KerfOffset, SafetyError> {
    if !kerf_mm.is_finite() || kerf_mm.abs() > MAX_KERF_MM {
        return Err(SafetyError("切缝补偿须在 -2 ~ 2 mm"));
    }
    if contours
        .iter()
        .flatten()
        .any(|p| !p.0.is_finite() || !p.1.is_finite())
    {
        return Err(SafetyError("切割轮廓含有无效坐标"));
    }
    let rings: Vec<Vec<Point>> = contours
        .iter()
        .filter_map(|path| close_contour(path))
        .map(|mut ring| {
            ring.pop();
            ring
        })
        .collect();
    if rings.iter().map(Vec::len).sum::<usize>() > MAX_OFFSET_EDGES {
        return Err(SafetyError("切割图形太复杂，无法做切缝补偿"));
    }
    let normalized = normalize(&rings, FillRule::NonZero);
    if normalized.is_empty() {
        return Err(SafetyError("没有可切割的闭合图形"));
    }
    let before = normalized.iter().map(Vec::len).sum();
    let result = if kerf_mm == 0.0 {
        normalized
    } else {
        offset(&normalized, kerf_mm, Join::Round)
    };
    if result.is_empty() {
        return Err(SafetyError("切缝补偿后没有剩下可切割的图形，请减小内缩量"));
    }
    let contours: Vec<Vec<Point>> = result
        .into_iter()
        .flatten()
        .map(|mut ring| {
            ring.push(ring[0]);
            ring
        })
        .collect();
    Ok(KerfOffset {
        before,
        after: contours.len(),
        contours,
    })
}
