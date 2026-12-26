//! 按填充分组规划整件；“自动选最快”时把候选各规划一遍、比工时。文字与画板共用。

use super::contour::TOO_COMPLEX;
use super::{FillGrouping, FillOptions, PlanOptions, Planned, Unit, plan_layers};
use crate::gcode::{MotionProfile, WriterOptions, write_steps_body_with_analysis};
use crate::safety::SafetyError;
use laser_contracts::geometry::Point;
use rayon::prelude::*;

/// 自动选填法时比较过的一种（单遍、填充加描边的整件秒数，0.1 秒整）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FillCandidate {
    pub grouping: FillGrouping,
    pub estimated_seconds: f64,
}

/// 带填充的一件的规划结果。
#[derive(Debug, Clone, PartialEq)]
pub struct FillPlan {
    pub planned: Planned,
    /// 实际生效的设置，`grouping` 不会是 `Auto`
    pub options: FillOptions,
    /// 只在请求 `Auto` 时有，按 all、individual、contour 的顺序
    pub candidates: Vec<FillCandidate>,
}

/// 按 `requested` 规划整件。`layers` 按给它的设置（`grouping` 总是具体填法）产出各层单元。
///
/// 请求 `Auto` 时逐个候选规划并估时，取最短的，相同取靠前的。`keep_lines` 为 true（排线刻法）或开了
/// 交叉排线时不考虑沿轮廓填：用户要的就是排线的样子。
pub fn plan_fill(
    requested: &FillOptions,
    keep_lines: bool,
    start: Point,
    plan_options: &PlanOptions,
    writer: &WriterOptions,
    profile: &MotionProfile,
    layers: impl Fn(&FillOptions) -> Result<Vec<Vec<Unit>>, SafetyError> + Sync,
) -> Result<FillPlan, SafetyError> {
    let plan_with = |grouping: FillGrouping| -> Result<FillPlan, SafetyError> {
        let options = requested.with_grouping(grouping);
        Ok(FillPlan {
            planned: plan_layers(layers(&options)?, start, plan_options)?,
            options,
            candidates: Vec::new(),
        })
    };
    if requested.grouping != FillGrouping::Auto {
        return plan_with(requested.grouping);
    }
    let mut groupings = vec![FillGrouping::AllAtOnce, FillGrouping::Individually];
    if !keep_lines && !requested.cross_hatch {
        groupings.push(FillGrouping::Contour);
    }
    let timed = groupings
        .into_par_iter()
        .map(|grouping| {
            let plan = match plan_with(grouping) {
                Err(error) if error == TOO_COMPLEX => return Ok(None),
                other => other?,
            };
            let body = write_steps_body_with_analysis(
                &plan.planned.steps,
                writer,
                1,
                false,
                (start.0, writer.height_mm - start.1),
                profile,
            )
            .map_err(SafetyError)?;
            Ok(Some((plan, body.time_estimate.estimated_seconds)))
        })
        .collect::<Result<Vec<_>, SafetyError>>()?;
    let timed: Vec<(FillPlan, f64)> = timed.into_iter().flatten().collect();
    let candidates = timed
        .iter()
        .map(|(plan, estimated_seconds)| FillCandidate {
            grouping: plan.options.grouping,
            estimated_seconds: *estimated_seconds,
        })
        .collect();
    // `min_by` 遇到相等取先出现的
    let (fastest, _) = timed
        .into_iter()
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .expect("一次填完总在候选里");
    Ok(FillPlan {
        candidates,
        ..fastest
    })
}
