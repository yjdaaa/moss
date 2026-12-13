//! 创作画板 AI 生图的接口适配（设计文档 `docs/integration/draw-ai-design.md` §2.3 / §2.4）。
//!
//! 目前只有本地确定性微调 `POST /api/draw/local-op`（DA-04）：算法全在 `laser_core::craft_post`，
//! 不联网、不需要开启 AI、不接触设备，只产生画布素材，所以局域网与配对手机都能调用（r113 ⑤）。

use base64::Engine as _;
use image::GrayImage;
use laser_contracts::draw_ai::{
    CraftPostStats, DRAW_AI_DEFAULT_RASTER_PX_PER_MM, DRAW_AI_MAX_IMAGE_BYTES, DrawAiBitmap,
    DrawAiError, DrawAiErrorCode, DrawLocalOpRequest, DrawLocalOpResult, LocalEditAction,
};
use laser_core::craft_post::{self, CleanOptions, CraftPostError, CutFrameOptions, MorphOp};

use crate::http::{failure, http_json, success, take_or_parse_json_object};

/// `local-op` 请求体上限，与 `/api/draw/preview` 同档（服务器整体上限也是 20 MiB）。
pub(crate) const LOCAL_OP_BODY_LIMIT: usize = 20 * 1024 * 1024;
/// 同时进行的本地微调上限：一张 4096² 图每次连通域标记约 64 MB，局域网多台同时调用时防止内存堆起来。
pub(crate) const LOCAL_OP_MAX_INFLIGHT: usize = 4;

/// 占一个本地微调名额（计数器在 `ApiService::draw_local_op_inflight`），离开作用域释放。
struct InflightSlot<'a>(&'a std::sync::atomic::AtomicUsize);

impl<'a> InflightSlot<'a> {
    fn acquire(counter: &'a std::sync::atomic::AtomicUsize) -> Option<Self> {
        use std::sync::atomic::Ordering;
        let mut current = counter.load(Ordering::Acquire);
        loop {
            if current >= LOCAL_OP_MAX_INFLIGHT {
                return None;
            }
            match counter.compare_exchange(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Self(counter)),
                Err(actual) => current = actual,
            }
        }
    }
}

impl Drop for InflightSlot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// `POST /api/draw/local-op`：解析、校验、执行一个本地微调动作。
pub(crate) fn handle_local_op(
    body: &[u8],
    pre_parsed: Option<serde_json::Value>,
    inflight: &std::sync::atomic::AtomicUsize,
) -> Vec<u8> {
    if body.len() > LOCAL_OP_BODY_LIMIT {
        return error_response(&DrawAiError::new(
            DrawAiErrorCode::ImageTooLarge,
            "请求体超过 20 MiB",
        ));
    }
    let object = match take_or_parse_json_object(body, LOCAL_OP_BODY_LIMIT, pre_parsed) {
        Ok(object) => object,
        Err(error) => {
            return error_response(&DrawAiError::new(DrawAiErrorCode::InvalidRequest, error));
        }
    };
    let request: DrawLocalOpRequest =
        match serde_json::from_value(serde_json::Value::Object(object)) {
            Ok(request) => request,
            Err(error) => {
                return error_response(&DrawAiError::new(
                    DrawAiErrorCode::InvalidRequest,
                    format!("请求字段不合法：{error}"),
                ));
            }
        };
    let Some(_slot) = InflightSlot::acquire(inflight) else {
        return error_response(&DrawAiError::new(
            DrawAiErrorCode::DrawAiBusy,
            "正在处理的图片太多，请稍后再试",
        ));
    };
    match run_local_op(&request) {
        Ok(result) => match serde_json::to_value(&result) {
            Ok(value) => http_json(200, success(value)),
            Err(_) => error_response(&DrawAiError::new(
                DrawAiErrorCode::InvalidRequest,
                "结果无法序列化",
            )),
        },
        Err(error) => error_response(&error),
    }
}

/// 失败沿用全站格式 `{success:false, result:<中文>, detail:{error_code}}`，状态码由错误码决定。
fn error_response(error: &DrawAiError) -> Vec<u8> {
    http_json(
        error.code.http_status(),
        failure(
            error.message.clone(),
            Some(serde_json::json!({"error_code": error.code.as_str()})),
        ),
    )
}

pub(crate) fn run_local_op(request: &DrawLocalOpRequest) -> Result<DrawLocalOpResult, DrawAiError> {
    request.validate()?;
    let gray = decode_image_data_url(&request.image_data_url)?;
    let size = request.size;
    let mut warnings = Vec::new();
    let gray_input_note = |warnings: &mut Vec<String>| {
        if !craft_post::is_binary(&gray) {
            warnings.push("原图不是纯黑白，已按中灰分界转成黑白再处理".to_owned());
        }
    };
    let (bitmap, cut_frame, stats) = match request.action {
        LocalEditAction::Denoise { min_area_px } => {
            gray_input_note(&mut warnings);
            let ppm = (f64::from(gray.width()) / size.width_mm
                * (f64::from(gray.height()) / size.height_mm))
                .sqrt();
            let min_area = min_area_px.unwrap_or_else(|| craft_post::default_min_area_px(ppm));
            let (image, stats) = craft_post::denoise(&gray, min_area).map_err(core_error)?;
            (Some(bitmap(&image)?), None, stats)
        }
        LocalEditAction::Thicken { radius_px }
        | LocalEditAction::Thin { radius_px }
        | LocalEditAction::CloseGaps { radius_px } => {
            gray_input_note(&mut warnings);
            let op = match request.action {
                LocalEditAction::Thicken { .. } => MorphOp::Thicken,
                LocalEditAction::Thin { .. } => MorphOp::Thin,
                _ => MorphOp::CloseGaps,
            };
            let out = craft_post::morph(&gray, op, radius_px).map_err(core_error)?;
            if out.stats.removed_island_count > 0 {
                warnings.push(format!(
                    "有 {} 处细线变细后整条消失了",
                    out.stats.removed_island_count
                ));
            }
            (Some(bitmap(&out.image)?), None, out.stats)
        }
        LocalEditAction::AddCutFrame {
            offset_mm,
            hang_hole_diameter_mm,
        } => {
            let out = craft_post::cut_frame(
                &gray,
                CutFrameOptions {
                    width_mm: size.width_mm,
                    height_mm: size.height_mm,
                    offset_mm,
                    hang_hole_diameter_mm,
                },
            )
            .map_err(core_error)?;
            if out.piece_count > 1 {
                warnings.push(format!(
                    "内容分散，外框分成了 {} 块，切下来是 {} 个单独的件",
                    out.piece_count, out.piece_count
                ));
            }
            (None, Some(out.paths), CraftPostStats::default())
        }
        LocalEditAction::Reprocess {
            threshold,
            min_area_px,
        } => {
            let out = craft_post::clean(
                &gray,
                CleanOptions {
                    binary: true,
                    threshold,
                    min_area_px,
                    target_long_side_mm: size.width_mm.max(size.height_mm),
                    px_per_mm: request
                        .raster_px_per_mm
                        .unwrap_or(DRAW_AI_DEFAULT_RASTER_PX_PER_MM),
                },
            )
            .map_err(core_error)?;
            if out.low_resolution {
                warnings.push("原图分辨率不够，按这个尺寸雕刻会有点糊".to_owned());
            }
            (Some(bitmap(&out.image)?), None, out.stats)
        }
    };
    Ok(DrawLocalOpResult {
        action: request.action.as_str().to_owned(),
        bitmap,
        cut_frame,
        stats,
        warnings,
    })
}

/// 只接受 `data:image/...;base64,` 数据 URL；先按编码长度、再按解码后字节数挡住超限图片，最后限尺寸解码。
pub(crate) fn decode_image_data_url(data_url: &str) -> Result<GrayImage, DrawAiError> {
    let invalid = |message: &str| DrawAiError::new(DrawAiErrorCode::InvalidRequest, message);
    let too_large = || {
        DrawAiError::new(
            DrawAiErrorCode::ImageTooLarge,
            "图片超过 20 MiB，请换一张小一些的图",
        )
    };
    let (head, payload) = data_url
        .split_once(',')
        .ok_or_else(|| invalid("image_data_url 必须是 data:image/...;base64, 数据 URL"))?;
    let head = head.to_ascii_lowercase();
    if !head.starts_with("data:image/") || !head.ends_with(";base64") {
        return Err(invalid(
            "image_data_url 必须是 data:image/...;base64, 数据 URL",
        ));
    }
    if payload.len() / 4 * 3 > DRAW_AI_MAX_IMAGE_BYTES {
        return Err(too_large());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload.trim())
        .map_err(|_| invalid("图片数据不是合法的 base64"))?;
    if bytes.len() > DRAW_AI_MAX_IMAGE_BYTES {
        return Err(too_large());
    }
    craft_post::decode_limited(&bytes).map_err(core_error)
}

fn bitmap(image: &GrayImage) -> Result<DrawAiBitmap, DrawAiError> {
    let mut png = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|_| DrawAiError::new(DrawAiErrorCode::InvalidRequest, "生成 PNG 失败"))?;
    Ok(DrawAiBitmap {
        image_data_url: format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png.into_inner())
        ),
        width_px: image.width(),
        height_px: image.height(),
    })
}

fn core_error(error: CraftPostError) -> DrawAiError {
    let code = match error {
        CraftPostError::UnsupportedImage | CraftPostError::ImageTooLarge { .. } => {
            DrawAiErrorCode::ImageTooLarge
        }
        CraftPostError::InvalidOptions(_) | CraftPostError::Blank | CraftPostError::NothingLeft => {
            DrawAiErrorCode::InvalidRequest
        }
    };
    DrawAiError::new(code, error.to_string())
}
