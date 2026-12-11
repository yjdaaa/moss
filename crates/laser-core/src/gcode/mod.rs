//! G-code 写出、解析、预览、走边框与工时估算。按职责分成子模块，对外路径仍是 `laser_core::gcode::*`。

mod estimate;
mod framing;
mod job;
mod parse;
mod preview;
mod raster;
mod twin_bundle;
mod writer;

pub use estimate::{
    DEFAULT_ACCELERATION_MM_S2, MotionProfile, estimate_time, estimate_time_from_segments,
    estimate_time_seconds, estimate_time_with, summarize_time_estimate,
};
pub use framing::{
    MAX_FRAMING_OUTLINE_POINTS, burn_hull, convex_hull, generate_framing_gcode,
    generate_outline_framing_gcode, generate_paths_framing_gcode,
};
pub use job::{
    CompactLayerBody, LayerBody, LayerKind, LayerSpan, last_body_xy, write_layered_job,
    write_layered_job_compact, write_layered_job_compact_with_modal,
};
pub use laser_contracts::{AirAssistCapability, AirAssistCommand};
pub use parse::{
    MotionExtents, MotionSegment, detect_gcode_power_scale, for_each_firmware_word, for_each_word,
    gcode_comment_text, motion_extents, parse_moves, rescale_gcode_power, write_move,
};
pub use preview::{
    MAX_PREVIEW_ARC_POINTS, MAX_PREVIEW_ARC_SEGMENTS, PREVIEW_ARC_TOLERANCE_MM, PreviewToolpath,
    UploadedToolpathAnalysis, analyze_uploaded_gcode_toolpath, preview_layered_rgba,
    preview_outline, preview_outline_rgba, preview_outline_rgba_with_options, preview_toolpath,
};
pub use raster::{
    DeferredRasterGcode, RasterGcodeBundle, RasterLayerBodyBundle, RasterWriterOptions,
    prepare_grayscale_raster_deferred, prepare_raster_deferred, write_grayscale_raster,
    write_grayscale_raster_body, write_grayscale_raster_body_flat, write_grayscale_raster_flat,
    write_grayscale_raster_flat_with_analysis,
    write_grayscale_raster_layer_body_flat_with_analysis, write_raster, write_raster_body,
    write_raster_layer_body_with_analysis, write_raster_with_analysis,
};
pub use twin_bundle::{
    MTPB_FLAG_HAS_RASTER, MTPB_FLAG_HAS_VECTOR, MTPB_FLAG_USES_AIR_ASSIST, MTPB_HEADER_BYTES,
    MTPB_MAGIC, MTPB_MASK_1BIT, MTPB_MASK_NONE, MTPB_MASK_U8, MTPB_VERSION, TwinBundleHeader,
    TwinRasterPayload, TwinRasterRow, TwinVectorPayload, encode_twin_bundle_from_gcode,
    serialize_twin_bundle,
};
pub use writer::{
    Step, VectorGcodeBundle, VectorLayerBodyBundle, write_outline, write_outline_body,
    write_outline_with_analysis, write_steps, write_steps_body, write_steps_body_with_analysis,
    write_steps_with_analysis,
};

#[derive(Debug, Clone, PartialEq)]
pub struct Move {
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub feed_rate: Option<f64>,
    pub power: Option<f64>,
    pub rapid: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TimeEstimate {
    pub estimated_seconds: f64,
    pub estimated_minutes: f64,
    pub laser_seconds: f64,
    pub non_laser_seconds: f64,
    pub laser_distance_mm: f64,
    pub non_laser_distance_mm: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WriterOptions {
    pub width_mm: f64,
    pub height_mm: f64,
    pub power: i32,
    pub feed_rate: i32,
    pub auto_close: bool,
    pub laser_mode: &'static str,
    pub power_scale: Option<i32>,
}

#[cfg(test)]
mod tests;
