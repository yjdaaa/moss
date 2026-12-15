use super::*;

/// 一个分区的输入。`voice` / `speed` 只用于语音合成。
#[derive(Clone, Default, Deserialize)]
pub struct SectionInput {
    /// 可选供应商配置条目 ID（留空时更新当前激活项或首次创建 `default`）
    #[serde(default)]
    pub profile_id: String,
    /// 可选供应商备注名（留空时前端自动按服务商与模型生成）
    #[serde(default)]
    pub name: String,
    /// 删除指定配置条目 ID（非空时删除该条及对应密钥）
    #[serde(default)]
    pub delete_profile_id: String,
    /// 切换指定配置条目 ID 为当前激活项
    #[serde(default)]
    pub active_profile: String,
    /// 接口类型，缺省为 OpenAI 兼容（只有内置服务的识别与合成可选豆包）
    #[serde(default)]
    pub kind: ProviderKind,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub voice: String,
    #[serde(default)]
    pub prompt_text: String,
    #[serde(default)]
    pub speed: Option<f64>,
}

// 手写 Debug：任何调试输出都不带密钥
impl std::fmt::Debug for SectionInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SectionInput")
            .field("profile_id", &self.profile_id)
            .field("name", &self.name)
            .field("delete_profile_id", &self.delete_profile_id)
            .field("active_profile", &self.active_profile)
            .field("kind", &self.kind)
            .field("url", &self.url)
            .field(
                "api_key",
                &if self.api_key.trim().is_empty() {
                    ""
                } else {
                    "***"
                },
            )
            .field("model", &self.model)
            .field("voice", &self.voice)
            .field("prompt_text", &self.prompt_text)
            .field("speed", &self.speed)
            .finish()
    }
}

/// 向导整体输入；某个分区缺省或全部留空时不修改该模块。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ModelsInput {
    #[serde(default)]
    pub llm: Option<SectionInput>,
    #[serde(default)]
    pub asr: Option<SectionInput>,
    #[serde(default)]
    pub tts: Option<SectionInput>,
}

impl ModelsInput {
    pub fn section(&self, section: Section) -> Option<&SectionInput> {
        match section {
            Section::Llm => self.llm.as_ref(),
            Section::Asr => self.asr.as_ref(),
            Section::Tts => self.tts.as_ref(),
        }
    }
}

/// 校验并规范化后的分区（`url` 已是最终写入 / 请求的地址）。
#[derive(Clone, PartialEq)]
pub struct ResolvedSection {
    pub section: Section,
    pub kind: ProviderKind,
    pub url: String,
    pub api_key: String,
    pub model: String,
    pub voice: String,
    pub prompt_text: String,
    pub speed: f64,
}

impl std::fmt::Debug for ResolvedSection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedSection")
            .field("section", &self.section)
            .field("kind", &self.kind)
            .field("url", &self.url)
            .field("api_key", &if self.api_key.is_empty() { "" } else { "***" })
            .field("model", &self.model)
            .field("voice", &self.voice)
            .field("prompt_text", &self.prompt_text)
            .field("speed", &self.speed)
            .finish()
    }
}

impl ResolvedSection {
    /// 只在内存中比较“保存的内容是否就是测试通过的内容”。
    pub fn fingerprint(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.section.hash(&mut hasher);
        self.kind.hash(&mut hasher);
        self.url.hash(&mut hasher);
        self.api_key.hash(&mut hasher);
        self.model.hash(&mut hasher);
        self.voice.hash(&mut hasher);
        self.prompt_text.hash(&mut hasher);
        self.speed.to_bits().hash(&mut hasher);
        hasher.finish()
    }
}
