//! 创作画板 AI 生图与局部微调的跨 crate 契约（设计见 `docs/integration/draw-ai-design.md`，融合技术书 r113）。
//!
//! 只放请求 / 响应结构、枚举与上限常量；提示词模板与上游适配在 `laser-api`，
//! 图像后处理在 `laser-core::craft_post`。图片一律以 `data:image/...;base64,` 数据 URL 传递，
//! 与 Excalidraw `addFiles` 的 `dataURL` 同形，前端拿到结果可直接落画布。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::geometry::Paths;

/// OpenRouter 默认接口地址，兼容未指定协议的旧配置。
pub const DRAW_AI_DEFAULT_BASE_URL: &str = "https://openrouter.ai/api/v1";
/// 生图提示词最大字符数（按 Unicode 标量计）。
pub const DRAW_AI_PROMPT_MAX_CHARS: usize = 500;
/// 改图指令最大字符数。
pub const DRAW_AI_INSTRUCTION_MAX_CHARS: usize = 200;
/// 模型名最大字符数。
pub const DRAW_AI_MODEL_MAX_CHARS: usize = 120;
/// 接口地址最大字符数。
pub const DRAW_AI_BASE_URL_MAX_CHARS: usize = 300;
/// 单张输入图片解码前的最大字节数（与 `/api/draw/preview` 的 20 MiB 请求上限一致）。
pub const DRAW_AI_MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;
/// 输入或上游返回图片的最大长边像素，超过直接拒绝（先读头部再解码）。
pub const DRAW_AI_MAX_INPUT_LONG_SIDE_PX: u32 = 4096;
/// 后处理重采样后的最大长边像素（设计文档 §2.6，控制画板本机保存体积）。
pub const DRAW_AI_MAX_OUTPUT_LONG_SIDE_PX: u32 = 2048;
/// `image` 层每毫米像素数的默认值（请求不传时用于重采样与去杂点面积换算）。
pub const DRAW_AI_DEFAULT_RASTER_PX_PER_MM: f64 = 10.0;
/// 落画布默认长边（mm，§2.7 ③ 用户确认）。
pub const DRAW_AI_DEFAULT_LONG_SIDE_MM: f64 = 50.0;
/// 落画布长边不超过幅面的比例（§2.7 ③）。
pub const DRAW_AI_MAX_WORK_AREA_FRACTION: f64 = 0.8;
/// 上游请求超时（秒）。
pub const DRAW_AI_UPSTREAM_TIMEOUT_SECS: u64 = 90;
/// 形态学半径上限（像素）：加粗 / 变细 / 补断线。
pub const DRAW_AI_MAX_MORPH_RADIUS_PX: u8 = 20;
/// 切割外框外扩距离范围（mm）。
pub const DRAW_AI_CUT_FRAME_OFFSET_MM: (f64, f64) = (0.5, 20.0);
/// 挂孔直径范围（mm）。
pub const DRAW_AI_HANG_HOLE_DIAMETER_MM: (f64, f64) = (2.0, 10.0);

/// 六类工艺预设（设计文档 §2.2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CraftStylePreset {
    LineArt,
    CutSilhouette,
    StampSeal,
    Woodcut,
    PhotoEngrave,
    SimpleSvg,
}

/// 生成通道：图片模型出位图，文本模型直出 SVG。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DrawAiChannel {
    ImageModel,
    TextModel,
}

/// 结果落入的画板图层，取值与前端 `DRAW_LAYER_KINDS` 一致。
/// 位图只能落 `image`，矢量落 `engrave` / `cut`（`frontend/src/drawLayers.js`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DrawLayerTarget {
    Image,
    Engrave,
    Cut,
}

impl DrawLayerTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Engrave => "engrave",
            Self::Cut => "cut",
        }
    }
}

impl CraftStylePreset {
    pub const ALL: [Self; 6] = [
        Self::LineArt,
        Self::CutSilhouette,
        Self::StampSeal,
        Self::Woodcut,
        Self::PhotoEngrave,
        Self::SimpleSvg,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::LineArt => "line_art",
            Self::CutSilhouette => "cut_silhouette",
            Self::StampSeal => "stamp_seal",
            Self::Woodcut => "woodcut",
            Self::PhotoEngrave => "photo_engrave",
            Self::SimpleSvg => "simple_svg",
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::LineArt => "黑白线稿",
            Self::CutSilhouette => "剪影切割",
            Self::StampSeal => "印章徽章",
            Self::Woodcut => "木刻版画",
            Self::PhotoEngrave => "写实雕绘",
            Self::SimpleSvg => "几何标牌",
        }
    }

    pub fn channel(self) -> DrawAiChannel {
        match self {
            Self::SimpleSvg => DrawAiChannel::TextModel,
            _ => DrawAiChannel::ImageModel,
        }
    }

    /// 默认落入的图层（§2.2）。`line_art` 在阶段 2 落二值位图；阶段 3 的单线矢量另由选项决定。
    pub fn default_layer(self) -> DrawLayerTarget {
        match self {
            Self::LineArt | Self::Woodcut | Self::PhotoEngrave => DrawLayerTarget::Image,
            Self::StampSeal | Self::SimpleSvg => DrawLayerTarget::Engrave,
            Self::CutSilhouette => DrawLayerTarget::Cut,
        }
    }

    /// 结果是否会二值化（决定能否存成黑白 PNG、能否用阈值滑块重调）。
    pub fn is_binary(self) -> bool {
        matches!(self, Self::LineArt | Self::CutSilhouette | Self::StampSeal)
    }
}

/// 画板专用的上游协议。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum DrawAiProviderKind {
    #[default]
    #[serde(rename = "openrouter")]
    OpenRouter,
    #[serde(rename = "openai_compat")]
    OpenAiCompat,
    #[serde(rename = "dashscope")]
    DashScope,
}

impl DrawAiProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenRouter => "openrouter",
            Self::OpenAiCompat => "openai_compat",
            Self::DashScope => "dashscope",
        }
    }

    pub fn default_base_url(self) -> &'static str {
        match self {
            Self::OpenRouter => DRAW_AI_DEFAULT_BASE_URL,
            Self::OpenAiCompat => "https://api.openai.com/v1",
            Self::DashScope => "https://dashscope.aliyuncs.com",
        }
    }
}

/// `settings.json` 的 `draw_ai` 段（不含密钥；密钥只存 `app_secrets` 的 `draw_ai_api_key`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(from = "DrawAiSettingsInput")]
#[schemars(default, deny_unknown_fields)]
pub struct DrawAiSettings {
    /// 默认关闭（AGENTS.md 外部能力规则）。
    pub enabled: bool,
    pub provider: DrawAiProviderKind,
    pub base_url: String,
    /// 生图模型；空表示尚未选择。
    pub image_model: String,
    /// 改图模型；空表示沿用 `image_model`。
    pub edit_model: String,
    /// 几何标牌和一句话解析共用的文本模型；空表示尚未选择。
    pub svg_model: String,
}

// 缺省地址取决于同一对象的 provider，不能用固定的字段默认值。
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct DrawAiSettingsInput {
    enabled: bool,
    provider: DrawAiProviderKind,
    base_url: Option<String>,
    image_model: String,
    edit_model: String,
    svg_model: String,
}

impl From<DrawAiSettingsInput> for DrawAiSettings {
    fn from(input: DrawAiSettingsInput) -> Self {
        let provider = input.provider;
        Self {
            enabled: input.enabled,
            provider,
            base_url: input
                .base_url
                .unwrap_or_else(|| provider.default_base_url().to_owned()),
            image_model: input.image_model,
            edit_model: input.edit_model,
            svg_model: input.svg_model,
        }
    }
}

impl Default for DrawAiSettings {
    fn default() -> Self {
        DrawAiSettingsInput::default().into()
    }
}

impl DrawAiSettings {
    /// 实际用于改图的模型名。
    pub fn effective_edit_model(&self) -> &str {
        if self.edit_model.trim().is_empty() {
            self.image_model.trim()
        } else {
            self.edit_model.trim()
        }
    }

    /// 某一通道是否已选模型。
    pub fn has_model_for(&self, channel: DrawAiChannel) -> bool {
        match channel {
            DrawAiChannel::ImageModel => !self.image_model.trim().is_empty(),
            DrawAiChannel::TextModel => !self.svg_model.trim().is_empty(),
        }
    }

    /// 保存前校验：地址只接受 `https://`，本机测试另允许 `http://127.0.0.1` / `http://localhost`；
    /// 地址不得带账号密码、查询串或片段；模型名限长且只含常见字符。
    pub fn validate(&self) -> Result<(), DrawAiError> {
        validate_base_url(&self.base_url)?;
        for (field, value) in [
            ("image_model", &self.image_model),
            ("edit_model", &self.edit_model),
            ("svg_model", &self.svg_model),
        ] {
            validate_model_name(field, value)?;
        }
        Ok(())
    }
}

fn validate_base_url(raw: &str) -> Result<(), DrawAiError> {
    let invalid = |detail: &str| DrawAiError::new(DrawAiErrorCode::InvalidSettings, detail);
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > DRAW_AI_BASE_URL_MAX_CHARS {
        return Err(invalid("接口地址为空或过长"));
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| invalid("接口地址格式不对"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(invalid("接口地址不能包含账号密码"));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(invalid("接口地址不能带查询参数"));
    }
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    match parsed.scheme() {
        "https" if !host.is_empty() => Ok(()),
        "http" if host == "127.0.0.1" || host == "localhost" || host == "[::1]" => Ok(()),
        _ => Err(invalid(
            "接口地址只支持 https（本机测试可用 http://127.0.0.1 / localhost / [::1]）",
        )),
    }
}

fn validate_model_name(field: &str, value: &str) -> Result<(), DrawAiError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let ok_len = trimmed.chars().count() <= DRAW_AI_MODEL_MAX_CHARS;
    let ok_chars = trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.' | ':' | '@'));
    if ok_len && ok_chars {
        Ok(())
    } else {
        Err(DrawAiError::new(
            DrawAiErrorCode::InvalidSettings,
            format!("{field} 模型名过长或含不支持的字符"),
        ))
    }
}

/// 画板按用途通道的四态就绪度（§5.3 #3）：显式区分未配置、就绪、已停用与失效，杜绝把停用/失效映射成未配置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DrawAiChannelReadiness {
    Unconfigured,
    Ready,
    Disabled,
    Invalid,
}

/// 画板通道对应的规范绑定范围（与 `moss-ai-protocol::CredentialBindingScope` 字段同构）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrawAiTargetScope {
    pub protocol: String,
    pub canonical_origin: String,
    pub approved_service_path_prefix: String,
}

/// 单个画板用途通道（`draw_image` / `draw_edit` / `draw_text`）的只读就绪态视图（不含密钥）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrawAiChannelStatus {
    pub readiness: DrawAiChannelReadiness,
    /// `"legacy_standalone"` | `"registry_ref"`
    pub binding_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_scope: Option<DrawAiTargetScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `RegistryRef` 模式下 `POST /api/draw/ai-edit` 强制携带的完整外发目标确认快照（断言 A06）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrawAiExpectedTarget {
    pub provider_id: String,
    pub protocol: String,
    pub binding_scope: DrawAiTargetScope,
    pub registry_revision: u64,
}

/// `GET` 配置接口的响应：设置本身 + 是否已填密钥 + 当前调用方能否修改 + 按用途四态就绪视图。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DrawAiSettingsStatus {
    pub settings: DrawAiSettings,
    pub has_key: bool,
    /// 只有经来源校验的桌面主窗口为 `true`；网页 / 手机只读显示。
    pub can_edit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draw_image: Option<DrawAiChannelStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draw_edit: Option<DrawAiChannelStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draw_text: Option<DrawAiChannelStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry_revision: Option<u64>,
}

/// 本地确定性微调动作（A 路，`POST /api/draw/local-op`，设计文档 §2.3）。
/// 只覆盖需要后端算的位图操作；矢量描边宽度、缩放、换图层在前端直接改。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum LocalEditAction {
    /// 去杂点：去掉面积小于阈值的前景孤岛；`None` 由后端按图片尺寸取默认值。
    Denoise {
        #[serde(default)]
        min_area_px: Option<u32>,
    },
    /// 加粗线条（形态学膨胀）。
    Thicken { radius_px: u8 },
    /// 变细线条（形态学腐蚀）。
    Thin { radius_px: u8 },
    /// 补小断线（形态学闭运算）。
    CloseGaps { radius_px: u8 },
    /// 加切割外框：前景外扩后取最外层轮廓，可选顶部挂孔。
    AddCutFrame {
        offset_mm: f64,
        #[serde(default)]
        hang_hole_diameter_mm: Option<f64>,
    },
    /// 用保存的原图按新阈值与去杂点强度重新处理（§2.2 本地重调，不调用模型）。
    Reprocess {
        #[serde(default)]
        threshold: Option<u8>,
        #[serde(default)]
        min_area_px: Option<u32>,
    },
}

impl LocalEditAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Denoise { .. } => "denoise",
            Self::Thicken { .. } => "thicken",
            Self::Thin { .. } => "thin",
            Self::CloseGaps { .. } => "close_gaps",
            Self::AddCutFrame { .. } => "add_cut_frame",
            Self::Reprocess { .. } => "reprocess",
        }
    }

    pub fn validate(&self) -> Result<(), DrawAiError> {
        let invalid = |detail: String| DrawAiError::new(DrawAiErrorCode::InvalidRequest, detail);
        match *self {
            Self::Thicken { radius_px }
            | Self::Thin { radius_px }
            | Self::CloseGaps { radius_px } => {
                if radius_px == 0 || radius_px > DRAW_AI_MAX_MORPH_RADIUS_PX {
                    return Err(invalid(format!(
                        "radius_px 应在 1～{DRAW_AI_MAX_MORPH_RADIUS_PX}"
                    )));
                }
            }
            Self::AddCutFrame {
                offset_mm,
                hang_hole_diameter_mm,
            } => {
                let (lo, hi) = DRAW_AI_CUT_FRAME_OFFSET_MM;
                if !offset_mm.is_finite() || !(lo..=hi).contains(&offset_mm) {
                    return Err(invalid(format!("offset_mm 应在 {lo}～{hi}")));
                }
                if let Some(d) = hang_hole_diameter_mm {
                    let (lo, hi) = DRAW_AI_HANG_HOLE_DIAMETER_MM;
                    if !d.is_finite() || !(lo..=hi).contains(&d) {
                        return Err(invalid(format!("hang_hole_diameter_mm 应在 {lo}～{hi}")));
                    }
                }
            }
            Self::Denoise { .. } | Self::Reprocess { .. } => {}
        }
        Ok(())
    }
}

/// 元素在画布上的物理尺寸（mm）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrawAiSizeMm {
    pub width_mm: f64,
    pub height_mm: f64,
}

impl DrawAiSizeMm {
    pub fn validate(self) -> Result<(), DrawAiError> {
        let ok = |v: f64| v.is_finite() && v > 0.0 && v <= 10_000.0;
        if ok(self.width_mm) && ok(self.height_mm) {
            Ok(())
        } else {
            Err(DrawAiError::new(
                DrawAiErrorCode::InvalidRequest,
                "width_mm / height_mm 必须是正数",
            ))
        }
    }
}

/// `POST /api/draw/local-op` 请求。动作字段与本结构平铺在同一层（serde `flatten` 不能与
/// `deny_unknown_fields` 同用，多余字段被忽略；未知 `action` 仍拒绝）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DrawLocalOpRequest {
    /// 选中位图的数据 URL；`reprocess` 时传保存的原图。
    pub image_data_url: String,
    /// 元素当前在画布上的尺寸，用于毫米与像素换算（外框外扩、挂孔）。
    pub size: DrawAiSizeMm,
    /// `reprocess` 重采样用的每毫米像素数（由当前行距换算）；不传按 10 px/mm。
    #[serde(default)]
    pub raster_px_per_mm: Option<f64>,
    #[serde(flatten)]
    pub action: LocalEditAction,
}

impl DrawLocalOpRequest {
    /// 校验尺寸、动作参数与每毫米像素数；图片本身在解码时按体积与像素上限检查。
    pub fn validate(&self) -> Result<(), DrawAiError> {
        if self.image_data_url.is_empty() {
            return Err(DrawAiError::new(
                DrawAiErrorCode::InvalidRequest,
                "缺少 image_data_url",
            ));
        }
        self.size.validate()?;
        self.action.validate()?;
        validate_px_per_mm(self.raster_px_per_mm)
    }
}

/// 后处理统计，前端据此给出提示（§2.2）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct CraftPostStats {
    /// 去杂点后保留的前景连通块数。
    pub island_count: u32,
    /// 去掉的小孤岛数。
    pub removed_island_count: u32,
    /// 沿剪影切割时会掉出来的内部块数：每个内孔（如字母 O 的中间，连同其中再包着的前景）算一块，
    /// 与 `trace_binary` 的 `is_hole` 一一对应。
    pub dropout_count: u32,
}

/// 位图结果（落 `image` 层，或供前端换成矢量前预览）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DrawAiBitmap {
    /// 处理后的图片（二值预设为黑白 PNG）。
    pub image_data_url: String,
    pub width_px: u32,
    pub height_px: u32,
}

/// `POST /api/draw/local-op` 响应。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DrawLocalOpResult {
    pub action: String,
    /// 位图类动作的结果；`add_cut_frame` 为空。
    #[serde(default)]
    pub bitmap: Option<DrawAiBitmap>,
    /// `add_cut_frame` 的闭合路径（mm，以元素左上角为原点），落 `cut` 层。
    #[serde(default)]
    pub cut_frame: Option<Paths>,
    pub stats: CraftPostStats,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// `POST /api/draw/ai-generate` 请求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrawAiGenerateRequest {
    pub preset: CraftStylePreset,
    pub prompt: String,
    /// 计划落画布的长边（mm）；不传按 50 mm，后端仍按幅面 80% 封顶（§2.6）。
    #[serde(default)]
    pub target_long_side_mm: Option<f64>,
    /// 当前幅面（mm），用于封顶；前端按“手填 → 固件 → 默认 100 mm”取值。
    #[serde(default)]
    pub work_area: Option<DrawAiSizeMm>,
    /// `image` 层每毫米像素数（由当前行距换算），用于重采样；不传按 10 px/mm。
    #[serde(default)]
    pub raster_px_per_mm: Option<f64>,
    /// 只对 `line_art`：把线稿提取成单线中心线矢量，落 `engrave` 层（DA-13，消除双线）。
    #[serde(default)]
    pub centerline: bool,
    /// 可选客户端请求追踪/取消标识（ASCII `[A-Za-z0-9_.-]`，1..=96 字符，供 `POST /api/draw/ai-cancel` 精确绑定取消）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// 计算落画布长边：请求值（默认 50 mm）与幅面短边 × 80% 取小。
pub fn draw_ai_target_long_side_mm(requested: Option<f64>, work_area: Option<DrawAiSizeMm>) -> f64 {
    let wanted = requested
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(DRAW_AI_DEFAULT_LONG_SIDE_MM);
    match work_area {
        Some(area) if area.validate().is_ok() => {
            wanted.min(area.width_mm.min(area.height_mm) * DRAW_AI_MAX_WORK_AREA_FRACTION)
        }
        _ => wanted,
    }
}

impl DrawAiGenerateRequest {
    pub fn validate(&self) -> Result<(), DrawAiError> {
        validate_text("prompt", &self.prompt, DRAW_AI_PROMPT_MAX_CHARS)?;
        if self.centerline && self.preset != CraftStylePreset::LineArt {
            return Err(DrawAiError::new(
                DrawAiErrorCode::InvalidRequest,
                "只有黑白线稿可以转成单线矢量",
            ));
        }
        if let Some(v) = self.target_long_side_mm
            && (!v.is_finite() || v <= 0.0 || v > 10_000.0)
        {
            return Err(DrawAiError::new(
                DrawAiErrorCode::InvalidRequest,
                "target_long_side_mm 应在 0～10000",
            ));
        }
        if let Some(area) = self.work_area {
            area.validate()?;
        }
        validate_optional_request_id(self.request_id.as_deref())?;
        validate_px_per_mm(self.raster_px_per_mm)
    }
}

pub fn validate_optional_request_id(raw: Option<&str>) -> Result<(), DrawAiError> {
    let Some(id) = raw else {
        return Ok(());
    };
    let trimmed = id.trim();
    if trimmed.is_empty()
        || trimmed.len() > 96
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(DrawAiError::new(
            DrawAiErrorCode::InvalidRequest,
            "request_id 必须为 1～96 位 ASCII 字母、数字或 _ - .",
        ));
    }
    Ok(())
}

fn validate_px_per_mm(value: Option<f64>) -> Result<(), DrawAiError> {
    match value {
        Some(v) if !v.is_finite() || !(1.0..=50.0).contains(&v) => Err(DrawAiError::new(
            DrawAiErrorCode::InvalidRequest,
            "raster_px_per_mm 应在 1～50",
        )),
        _ => Ok(()),
    }
}

fn validate_text(field: &str, value: &str, max_chars: usize) -> Result<(), DrawAiError> {
    if value.trim().is_empty() {
        return Err(DrawAiError::new(
            DrawAiErrorCode::InvalidRequest,
            format!("{field} 不能为空"),
        ));
    }
    if value.chars().count() > max_chars {
        return Err(DrawAiError::new(
            DrawAiErrorCode::PromptTooLong,
            format!("{field} 不能超过 {max_chars} 个字"),
        ));
    }
    Ok(())
}

/// 生成结果：位图或 SVG。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DrawAiOutput {
    Bitmap {
        #[serde(flatten)]
        bitmap: DrawAiBitmap,
        /// 后处理前的原图（已按体积上限压缩），供本地重调；放不下时为空并附提示。
        #[serde(default)]
        original_data_url: Option<String>,
    },
    /// 矢量结果（剪影、印章描边或 `simple_svg`），前端走与「导入 SVG」相同的清洗与导入链。
    Svg { svg: String },
}

/// `POST /api/draw/ai-generate` 与 `/api/draw/ai-edit` 的响应。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DrawAiGenerateResult {
    pub preset: CraftStylePreset,
    pub layer: DrawLayerTarget,
    /// 建议落画布的尺寸（§2.6）。
    pub size: DrawAiSizeMm,
    pub output: DrawAiOutput,
    pub stats: CraftPostStats,
    /// 实际调用的模型名，便于用户对比效果。
    pub model: String,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// 解析只接收最小选区摘要，不收图片或画布数据。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrawAiParseInstructionRequest {
    pub instruction: String,
    pub is_bitmap: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_width_mm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_height_mm: Option<f64>,
    pub surface_only_material: bool,
    /// 可选客户端请求标识（供 `POST /api/draw/ai-cancel` 绑定取消）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

impl DrawAiParseInstructionRequest {
    pub fn validate(&self) -> Result<(), DrawAiError> {
        validate_text(
            "instruction",
            &self.instruction,
            DRAW_AI_INSTRUCTION_MAX_CHARS,
        )?;
        if [self.current_width_mm, self.current_height_mm]
            .into_iter()
            .flatten()
            .any(|mm| !mm.is_finite() || mm <= 0.0 || mm > 10_000.0)
        {
            return Err(DrawAiError::new(
                DrawAiErrorCode::InvalidRequest,
                "选区尺寸必须大于 0 且不超过 10000 mm",
            ));
        }
        validate_optional_request_id(self.request_id.as_deref())
    }
}

/// 文本模型只能选择画板已有的确定性动作。空结构变体也要拒绝多余参数。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum DrawParsedEditAction {
    Thicken {},
    Thin {},
    Denoise {},
    CutFrame {
        #[serde(skip_serializing_if = "Option::is_none")]
        offset_mm: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        hang_hole: Option<bool>,
    },
    ScaleToMm {
        #[serde(skip_serializing_if = "Option::is_none")]
        width_mm: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        height_mm: Option<f64>,
    },
    MoveToLayer {
        layer: DrawLayerTarget,
    },
}

impl DrawParsedEditAction {
    fn valid(&self) -> bool {
        match *self {
            Self::ScaleToMm {
                width_mm,
                height_mm,
            } => {
                (width_mm.is_some() || height_mm.is_some())
                    && [width_mm, height_mm]
                        .into_iter()
                        .flatten()
                        .all(|mm| (1.0..=2000.0).contains(&mm))
            }
            Self::CutFrame { offset_mm, .. } => {
                let (min, max) = DRAW_AI_CUT_FRAME_OFFSET_MM;
                offset_mm.is_none_or(|mm| (min..=max).contains(&mm))
            }
            Self::Thicken {} | Self::Thin {} | Self::Denoise {} | Self::MoveToLayer { .. } => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "route", rename_all = "snake_case", deny_unknown_fields)]
pub enum DrawAiParseInstructionResult {
    Local { actions: Vec<DrawParsedEditAction> },
    SemanticEdit {},
}

impl DrawAiParseInstructionResult {
    /// 严格校验模型输出：仅接受合法的 `local`（1..=3 步有效动作）或显式 `semantic_edit`；
    /// 空正文、坏 JSON、越界参数或未知字段一律报错中止，绝不静默降级为付费云端重绘（r117）。
    pub fn from_model(content: &str) -> Result<Self, DrawAiError> {
        let invalid = || {
            DrawAiError::new(
                DrawAiErrorCode::DrawAiInvalidOutput,
                "模型没有返回有效的微调指令，未发起重绘，请换个说法重试",
            )
        };
        let value: serde_json::Value = serde_json::from_str(content).map_err(|_| invalid())?;
        let Some(obj) = value.as_object() else {
            return Err(invalid());
        };
        match obj.get("route").and_then(serde_json::Value::as_str) {
            Some("semantic_edit") => {
                if obj.len() != 1 {
                    return Err(invalid());
                }
            }
            Some("local") => {
                let Some(actions) = obj.get("actions").and_then(serde_json::Value::as_array) else {
                    return Err(invalid());
                };
                // 防止 serde 内部标签枚举把数组元组（如 ["thicken"]）当合法对象接受。
                if !actions.iter().all(serde_json::Value::is_object) {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        }
        match serde_json::from_value::<Self>(value) {
            Ok(Self::Local { actions })
                if (1..=3).contains(&actions.len())
                    && actions.iter().all(DrawParsedEditAction::valid) =>
            {
                Ok(Self::Local { actions })
            }
            Ok(Self::SemanticEdit {}) => Ok(Self::SemanticEdit {}),
            _ => Err(invalid()),
        }
    }
}

/// `POST /api/draw/ai-edit` 请求（B 路，阶段 3）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrawAiEditRequest {
    pub image_data_url: String,
    pub instruction: String,
    /// 选中元素当前尺寸；结果按原包围盒原位替换。
    pub size: DrawAiSizeMm,
    /// 生成该图时用的预设，决定后处理；不传按 `photo_engrave`（只裁白边，不二值化）。
    #[serde(default)]
    pub preset: Option<CraftStylePreset>,
    /// 确认时看到的服务，避免用户确认期间切换服务导致图片发错。旧客户端仅在 `LegacyStandalone` 模式下使用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_provider: Option<DrawAiProviderKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_base_url: Option<String>,
    /// `RegistryRef` 模式下强制校验的完整外发目标快照（provider_id + protocol + binding_scope + registry_revision）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_target: Option<DrawAiExpectedTarget>,
    /// 可选客户端请求标识（供 `POST /api/draw/ai-cancel` 精确绑定取消）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

impl DrawAiEditRequest {
    pub fn validate(&self) -> Result<(), DrawAiError> {
        validate_text(
            "instruction",
            &self.instruction,
            DRAW_AI_INSTRUCTION_MAX_CHARS,
        )?;
        self.size.validate()?;
        if self.image_data_url.trim().is_empty() {
            return Err(DrawAiError::new(
                DrawAiErrorCode::InvalidRequest,
                "image_data_url 不能为空",
            ));
        }
        validate_optional_request_id(self.request_id.as_deref())
    }
}

/// `POST /api/draw/ai-cancel` 请求：绑定 `(caller_identity, request_id, task_generation)`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrawAiCancelRequest {
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_generation: Option<u64>,
}

impl DrawAiCancelRequest {
    pub fn validate(&self) -> Result<(), DrawAiError> {
        validate_optional_request_id(Some(self.request_id.as_str()))
    }
}

/// 错误码（写入 `docs/developer/api-contracts.md`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DrawAiErrorCode {
    /// AI 生图未开启（默认关闭）。
    DrawAiDisabled,
    /// 未填密钥或未选模型。
    DrawAiNotConfigured,
    /// 已有一个 AI 请求在进行。
    DrawAiBusy,
    /// 外发目标（协议/源站/租户路径/账本版本）在用户确认后已变化，拒绝上传图片并要求重新确认（HTTP 409）。
    DrawAiTargetChanged,
    /// 请求字段不合法。
    InvalidRequest,
    /// 提示词或指令过长。
    PromptTooLong,
    /// 图片体积或像素超限、格式不支持。
    ImageTooLarge,
    /// 配置不合法（地址、模型名）。
    InvalidSettings,
    /// 当前调用方无权修改配置。
    SettingsReadOnly,
    /// 上游超时。
    DrawAiUpstreamTimeout,
    /// 上游返回错误（额度、鉴权、内容策略等），正文已脱敏。
    DrawAiUpstreamFailed,
    /// 上游返回的内容无法使用（没有图片、SVG 不合法等）。
    DrawAiInvalidOutput,
    /// 请求已被调用方主动取消、客户端断开连接或宿主正在关停。
    DrawAiCancelled,
}

impl DrawAiErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DrawAiDisabled => "draw_ai_disabled",
            Self::DrawAiNotConfigured => "draw_ai_not_configured",
            Self::DrawAiBusy => "draw_ai_busy",
            Self::DrawAiTargetChanged => "draw_ai_target_changed",
            Self::InvalidRequest => "invalid_request",
            Self::PromptTooLong => "prompt_too_long",
            Self::ImageTooLarge => "image_too_large",
            Self::InvalidSettings => "invalid_settings",
            Self::SettingsReadOnly => "settings_read_only",
            Self::DrawAiUpstreamTimeout => "draw_ai_upstream_timeout",
            Self::DrawAiUpstreamFailed => "draw_ai_upstream_failed",
            Self::DrawAiInvalidOutput => "draw_ai_invalid_output",
            Self::DrawAiCancelled => "draw_ai_cancelled",
        }
    }

    /// 对应的 HTTP 状态码。
    pub fn http_status(self) -> u16 {
        match self {
            Self::InvalidRequest | Self::PromptTooLong | Self::InvalidSettings => 400,
            Self::SettingsReadOnly => 403,
            Self::DrawAiDisabled
            | Self::DrawAiNotConfigured
            | Self::DrawAiBusy
            | Self::DrawAiTargetChanged
            | Self::DrawAiCancelled => 409,
            Self::ImageTooLarge => 413,
            Self::DrawAiUpstreamFailed | Self::DrawAiInvalidOutput => 502,
            Self::DrawAiUpstreamTimeout => 504,
        }
    }
}

/// 带错误码的失败结果；`message` 是给用户看的简短中文，不含密钥、完整 URL 或上游原文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DrawAiError {
    pub code: DrawAiErrorCode,
    pub message: String,
}

impl DrawAiError {
    pub fn new(code: DrawAiErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for DrawAiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for DrawAiError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_ids_round_trip_and_match_as_str() {
        for preset in CraftStylePreset::ALL {
            let json = serde_json::to_string(&preset).unwrap();
            assert_eq!(json, format!("\"{}\"", preset.as_str()));
            let back: CraftStylePreset = serde_json::from_str(&json).unwrap();
            assert_eq!(back, preset);
        }
    }

    #[test]
    fn bitmap_presets_only_land_on_image_layer() {
        for preset in CraftStylePreset::ALL {
            let layer = preset.default_layer();
            match preset {
                CraftStylePreset::LineArt
                | CraftStylePreset::Woodcut
                | CraftStylePreset::PhotoEngrave => assert_eq!(layer, DrawLayerTarget::Image),
                CraftStylePreset::CutSilhouette => assert_eq!(layer, DrawLayerTarget::Cut),
                CraftStylePreset::StampSeal | CraftStylePreset::SimpleSvg => {
                    assert_eq!(layer, DrawLayerTarget::Engrave)
                }
            }
        }
        assert_eq!(
            CraftStylePreset::SimpleSvg.channel(),
            DrawAiChannel::TextModel
        );
        assert_eq!(
            CraftStylePreset::Woodcut.channel(),
            DrawAiChannel::ImageModel
        );
    }

    #[test]
    fn settings_default_is_disabled_openrouter() {
        let settings = DrawAiSettings::default();
        assert!(!settings.enabled);
        assert_eq!(settings.provider, DrawAiProviderKind::OpenRouter);
        assert_eq!(settings.base_url, DRAW_AI_DEFAULT_BASE_URL);
        assert!(settings.validate().is_ok());
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["provider"], "openrouter");
        // 旧配置缺字段时按默认值补齐
        let partial: DrawAiSettings = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        assert!(partial.enabled);
        assert_eq!(partial.base_url, DRAW_AI_DEFAULT_BASE_URL);
    }

    #[test]
    fn omitted_base_url_uses_selected_provider() {
        for (provider, url) in [
            ("openrouter", DRAW_AI_DEFAULT_BASE_URL),
            ("openai_compat", "https://api.openai.com/v1"),
            ("dashscope", "https://dashscope.aliyuncs.com"),
        ] {
            let settings: DrawAiSettings =
                serde_json::from_value(serde_json::json!({"provider":provider})).unwrap();
            assert_eq!(settings.provider.as_str(), provider);
            assert_eq!(settings.base_url, url);
            assert_eq!(
                serde_json::to_value(settings).unwrap()["provider"],
                provider
            );
        }
    }

    #[test]
    fn parsed_actions_are_strict_bounded_and_all_or_nothing() {
        let parse = DrawAiParseInstructionResult::from_model;
        for bad in [
            r#"[]"#,
            r#"[{"action":"thin"},{"action":"thin"},{"action":"thin"},{"action":"thin"}]"#,
            r#"[{"action":"thicken","command":"extra"}]"#,
            r#"[{"action":"thin"},{"action":"unexpected"}]"#,
            r#"[{"action":"scale_to_mm"}]"#,
            r#"[{"action":"scale_to_mm","width_mm":0}]"#,
            r#"[{"action":"scale_to_mm","width_mm":80,"height_mm":2001}]"#,
            r#"[{"action":"scale_to_mm","height_mm":1e999}]"#,
            r#"[{"action":"cut_frame","offset_mm":0.49}]"#,
            r#"[{"action":"cut_frame","offset_mm":20.1}]"#,
            r#"[{"action":"cut_frame","hang_hole":1}]"#,
            r#"[{"action":"move_to_layer","layer":"anything"}]"#,
        ] {
            let output = format!(r#"{{"route":"local","actions":{bad}}}"#);
            let err = parse(&output).unwrap_err();
            assert_eq!(
                err.code,
                DrawAiErrorCode::DrawAiInvalidOutput,
                "非法动作组合必须报错中止而非静默重绘：{bad}"
            );
        }
        for bad_raw in [
            "",
            "   ",
            "不是 JSON",
            r#"{"route":"unknown"}"#,
            r#"["semantic_edit"]"#,
            r#"["local",[{"action":"thicken"}]]"#,
            r#"{"route":"semantic_edit","extra":1}"#,
            r#"{"route":"local","actions":[["thicken"]]}"#,
        ] {
            let err = parse(bad_raw).unwrap_err();
            assert_eq!(err.code, DrawAiErrorCode::DrawAiInvalidOutput, "{bad_raw}");
        }
        assert_eq!(
            parse(r#"{"route":"semantic_edit"}"#).unwrap(),
            DrawAiParseInstructionResult::SemanticEdit {}
        );
        for good in [
            r#"[{"action":"thicken"},{"action":"thin"},{"action":"denoise"}]"#,
            r#"[{"action":"cut_frame","offset_mm":0.5,"hang_hole":true},{"action":"cut_frame","offset_mm":20.0}]"#,
            r#"[{"action":"scale_to_mm","width_mm":1.0,"height_mm":2000.0},{"action":"move_to_layer","layer":"cut"}]"#,
        ] {
            let output = format!(r#"{{"route":"local","actions":{good}}}"#);
            assert_eq!(
                serde_json::to_value(parse(&output).unwrap()).unwrap(),
                serde_json::from_str::<serde_json::Value>(&output).unwrap()
            );
        }
    }

    #[test]
    fn settings_reject_unknown_fields_so_keys_never_land_in_settings_json() {
        let err = serde_json::from_str::<DrawAiSettings>(r#"{"api_key":"<token>"}"#);
        assert!(err.is_err());
    }

    #[test]
    fn settings_base_url_rules() {
        let with = |url: &str| DrawAiSettings {
            base_url: url.into(),
            ..DrawAiSettings::default()
        };
        assert!(with("https://openrouter.ai/api/v1").validate().is_ok());
        assert!(with("http://127.0.0.1:18090/v1").validate().is_ok());
        assert!(with("http://localhost:8080").validate().is_ok());
        for bad in [
            "",
            "http://openrouter.ai/api/v1",
            "ftp://example.com",
            "https://user:pass@openrouter.ai/api/v1",
            "https://openrouter.ai/api/v1?key=x",
            "not a url",
        ] {
            let err = with(bad).validate().unwrap_err();
            assert_eq!(err.code, DrawAiErrorCode::InvalidSettings, "{bad}");
        }
    }

    #[test]
    fn settings_model_name_rules_and_edit_fallback() {
        let mut settings = DrawAiSettings {
            image_model: "vendor/image-model-1".into(),
            ..DrawAiSettings::default()
        };
        assert!(settings.validate().is_ok());
        assert_eq!(settings.effective_edit_model(), "vendor/image-model-1");
        assert!(settings.has_model_for(DrawAiChannel::ImageModel));
        assert!(!settings.has_model_for(DrawAiChannel::TextModel));
        settings.edit_model = "vendor/edit:free".into();
        assert_eq!(settings.effective_edit_model(), "vendor/edit:free");
        settings.svg_model = "bad model; rm".into();
        assert_eq!(
            settings.validate().unwrap_err().code,
            DrawAiErrorCode::InvalidSettings
        );
    }

    #[test]
    fn local_op_request_parses_flattened_action() {
        let req: DrawLocalOpRequest = serde_json::from_str(
            r#"{"image_data_url":"data:image/png;base64,AA==","size":{"width_mm":40,"height_mm":30},"action":"add_cut_frame","offset_mm":2.0,"hang_hole_diameter_mm":4}"#,
        )
        .unwrap();
        assert_eq!(
            req.action,
            LocalEditAction::AddCutFrame {
                offset_mm: 2.0,
                hang_hole_diameter_mm: Some(4.0)
            }
        );
        assert!(req.action.validate().is_ok());
        assert_eq!(req.action.as_str(), "add_cut_frame");

        let denoise: DrawLocalOpRequest = serde_json::from_str(
            r#"{"image_data_url":"x","size":{"width_mm":1,"height_mm":1},"action":"denoise"}"#,
        )
        .unwrap();
        assert_eq!(
            denoise.action,
            LocalEditAction::Denoise { min_area_px: None }
        );

        assert!(
            serde_json::from_str::<DrawLocalOpRequest>(
                r#"{"image_data_url":"x","size":{"width_mm":1,"height_mm":1},"action":"repaint"}"#,
            )
            .is_err()
        );
    }

    #[test]
    fn local_op_request_validate_covers_size_action_and_resolution() {
        let parse = |json: &str| serde_json::from_str::<DrawLocalOpRequest>(json).unwrap();
        let ok = parse(
            r#"{"image_data_url":"x","size":{"width_mm":40,"height_mm":30},"raster_px_per_mm":12.5,"action":"reprocess","threshold":140}"#,
        );
        assert_eq!(ok.raster_px_per_mm, Some(12.5));
        assert!(ok.validate().is_ok());
        for bad in [
            r#"{"image_data_url":"","size":{"width_mm":40,"height_mm":30},"action":"denoise"}"#,
            r#"{"image_data_url":"x","size":{"width_mm":0,"height_mm":30},"action":"denoise"}"#,
            r#"{"image_data_url":"x","size":{"width_mm":40,"height_mm":30},"action":"thicken","radius_px":0}"#,
            r#"{"image_data_url":"x","size":{"width_mm":40,"height_mm":30},"raster_px_per_mm":60,"action":"denoise"}"#,
        ] {
            assert_eq!(
                parse(bad).validate().unwrap_err().code,
                DrawAiErrorCode::InvalidRequest,
                "{bad}"
            );
        }
    }

    #[test]
    fn local_op_limits() {
        let bad = [
            LocalEditAction::Thicken { radius_px: 0 },
            LocalEditAction::Thin {
                radius_px: DRAW_AI_MAX_MORPH_RADIUS_PX + 1,
            },
            LocalEditAction::AddCutFrame {
                offset_mm: 0.1,
                hang_hole_diameter_mm: None,
            },
            LocalEditAction::AddCutFrame {
                offset_mm: f64::NAN,
                hang_hole_diameter_mm: None,
            },
            LocalEditAction::AddCutFrame {
                offset_mm: 2.0,
                hang_hole_diameter_mm: Some(50.0),
            },
        ];
        for action in bad {
            assert_eq!(
                action.validate().unwrap_err().code,
                DrawAiErrorCode::InvalidRequest,
                "{action:?}"
            );
        }
        assert!(
            LocalEditAction::CloseGaps { radius_px: 2 }
                .validate()
                .is_ok()
        );
    }

    #[test]
    fn generate_request_validation() {
        let base = DrawAiGenerateRequest {
            preset: CraftStylePreset::CutSilhouette,
            prompt: "一只坐着的猫".into(),
            target_long_side_mm: None,
            work_area: None,
            raster_px_per_mm: None,
            centerline: false,
            request_id: None,
        };
        assert!(base.validate().is_ok());
        let centerline_on_silhouette = DrawAiGenerateRequest {
            centerline: true,
            ..base.clone()
        };
        assert_eq!(
            centerline_on_silhouette.validate().unwrap_err().code,
            DrawAiErrorCode::InvalidRequest,
            "只有线稿能转单线"
        );
        assert!(
            DrawAiGenerateRequest {
                preset: CraftStylePreset::LineArt,
                centerline: true,
                ..base.clone()
            }
            .validate()
            .is_ok()
        );
        let empty = DrawAiGenerateRequest {
            prompt: "   ".into(),
            ..base.clone()
        };
        assert_eq!(
            empty.validate().unwrap_err().code,
            DrawAiErrorCode::InvalidRequest
        );
        let long = DrawAiGenerateRequest {
            prompt: "猫".repeat(DRAW_AI_PROMPT_MAX_CHARS + 1),
            ..base.clone()
        };
        assert_eq!(
            long.validate().unwrap_err().code,
            DrawAiErrorCode::PromptTooLong
        );
        let exact = DrawAiGenerateRequest {
            prompt: "猫".repeat(DRAW_AI_PROMPT_MAX_CHARS),
            ..base.clone()
        };
        assert!(exact.validate().is_ok());
        let bad_density = DrawAiGenerateRequest {
            raster_px_per_mm: Some(0.0),
            ..base
        };
        assert!(bad_density.validate().is_err());
    }

    #[test]
    fn target_long_side_defaults_and_caps_to_work_area() {
        assert_eq!(draw_ai_target_long_side_mm(None, None), 50.0);
        let small = DrawAiSizeMm {
            width_mm: 100.0,
            height_mm: 40.0,
        };
        assert!((draw_ai_target_long_side_mm(None, Some(small)) - 32.0).abs() < 1e-9);
        let big = DrawAiSizeMm {
            width_mm: 400.0,
            height_mm: 400.0,
        };
        assert_eq!(draw_ai_target_long_side_mm(Some(120.0), Some(big)), 120.0);
        assert_eq!(draw_ai_target_long_side_mm(Some(-1.0), None), 50.0);
    }

    #[test]
    fn output_serializes_with_kind_tag() {
        let result = DrawAiGenerateResult {
            preset: CraftStylePreset::LineArt,
            layer: DrawLayerTarget::Image,
            size: DrawAiSizeMm {
                width_mm: 50.0,
                height_mm: 40.0,
            },
            output: DrawAiOutput::Bitmap {
                bitmap: DrawAiBitmap {
                    image_data_url: "data:image/png;base64,AA==".into(),
                    width_px: 500,
                    height_px: 400,
                },
                original_data_url: None,
            },
            stats: CraftPostStats::default(),
            model: "vendor/image-model-1".into(),
            warnings: vec![],
        };
        let json = serde_json::to_value(&result).unwrap();
        assert_eq!(json["output"]["kind"], "bitmap");
        assert_eq!(json["output"]["width_px"], 500);
        assert_eq!(json["layer"], "image");
        let back: DrawAiGenerateResult = serde_json::from_value(json).unwrap();
        assert_eq!(back, result);

        let svg = serde_json::to_value(DrawAiOutput::Svg {
            svg: "<svg/>".into(),
        })
        .unwrap();
        assert_eq!(svg["kind"], "svg");
    }

    #[test]
    fn edit_request_validation() {
        let req = DrawAiEditRequest {
            image_data_url: "data:image/png;base64,AA==".into(),
            instruction: "去掉背景里的树".into(),
            size: DrawAiSizeMm {
                width_mm: 50.0,
                height_mm: 50.0,
            },
            preset: None,
            expected_provider: None,
            expected_base_url: None,
            expected_target: None,
            request_id: None,
        };
        assert!(req.validate().is_ok());
        let too_long = DrawAiEditRequest {
            instruction: "改".repeat(DRAW_AI_INSTRUCTION_MAX_CHARS + 1),
            ..req.clone()
        };
        assert_eq!(
            too_long.validate().unwrap_err().code,
            DrawAiErrorCode::PromptTooLong
        );
        let zero = DrawAiEditRequest {
            size: DrawAiSizeMm {
                width_mm: 0.0,
                height_mm: 10.0,
            },
            ..req
        };
        assert!(zero.validate().is_err());
    }

    #[test]
    fn error_codes_have_stable_strings_and_statuses() {
        let codes = [
            (DrawAiErrorCode::DrawAiDisabled, "draw_ai_disabled", 409),
            (
                DrawAiErrorCode::DrawAiNotConfigured,
                "draw_ai_not_configured",
                409,
            ),
            (DrawAiErrorCode::DrawAiBusy, "draw_ai_busy", 409),
            (
                DrawAiErrorCode::DrawAiTargetChanged,
                "draw_ai_target_changed",
                409,
            ),
            (DrawAiErrorCode::InvalidRequest, "invalid_request", 400),
            (DrawAiErrorCode::PromptTooLong, "prompt_too_long", 400),
            (DrawAiErrorCode::ImageTooLarge, "image_too_large", 413),
            (DrawAiErrorCode::InvalidSettings, "invalid_settings", 400),
            (DrawAiErrorCode::SettingsReadOnly, "settings_read_only", 403),
            (
                DrawAiErrorCode::DrawAiUpstreamTimeout,
                "draw_ai_upstream_timeout",
                504,
            ),
            (
                DrawAiErrorCode::DrawAiUpstreamFailed,
                "draw_ai_upstream_failed",
                502,
            ),
            (
                DrawAiErrorCode::DrawAiInvalidOutput,
                "draw_ai_invalid_output",
                502,
            ),
        ];
        for (code, text, status) in codes {
            assert_eq!(code.as_str(), text);
            assert_eq!(serde_json::to_value(code).unwrap(), text);
            assert_eq!(code.http_status(), status);
        }
        assert!(validate_base_url("http://[::1]:11434/v1").is_ok());
    }
}
