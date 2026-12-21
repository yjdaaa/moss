//! 视觉凭据解析、本地视觉模型运行管理与视觉设置命令。

use super::*;

/// 对话大模型是否支持看图的探测缓存键（Phase 4 / PR-10：纳入来源协议、规范范围与密钥单向指纹，
/// 防止不同账本供应商 `key_revision` 同为 1 或换账号后串用探测结果）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct DialogVisionProbeKey {
    pub(super) origin_kind: String,
    pub(super) url: String,
    pub(super) model: String,
    pub(super) binding_scope: String,
    pub(super) credential_fingerprint: u64,
}

impl DialogVisionProbeKey {
    pub(super) fn from_legacy_llm(
        llm: &moss_voice::settings::BuiltinProvider,
        api_key: &str,
    ) -> Self {
        Self {
            origin_kind: format!("legacy:{:?}", llm.kind),
            url: llm.url.trim().to_owned(),
            model: llm.model.trim().to_owned(),
            binding_scope: "legacy".into(),
            credential_fingerprint: moss_voice_providers::openai::credential_fingerprint(api_key),
        }
    }
}

/// Phase 4 / A11：视觉授权与路由多维指纹（任意一维变化即递增单调代次，防止 `A → B → A` 撞回旧代次）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct VisionAuthFingerprint {
    pub(super) enabled: bool,
    pub(super) keep_in_history: bool,
    pub(super) source_mode: &'static str,
    pub(super) active_kind: &'static str,
    pub(super) vision_target: String,
    pub(super) dialog_target: String,
    pub(super) voice_cameras: String,
}

struct VisionAuthTrackerState {
    generation: u64,
    last_fingerprint: Option<VisionAuthFingerprint>,
}

/// 严格单调递增的视觉授权代次跟踪器：
/// - 任何维度变更（切换供应商、修改范围/密钥代次、开关 `enabled`/`keep_in_history`、本地/Colab/云端切换）都会递增 `generation`；
/// - 即使 `A → B → A` 切回完全相同的配置，也会分配严格更大的新代次，旧在途照片永不复活（断言 A11）。
pub(super) struct VisionAuthTracker {
    state: Mutex<VisionAuthTrackerState>,
}

impl VisionAuthTracker {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(VisionAuthTrackerState {
                generation: 1,
                last_fingerprint: None,
            }),
        }
    }

    pub(super) fn current_generation_for(&self, fp: VisionAuthFingerprint) -> u64 {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if st.last_fingerprint.as_ref() != Some(&fp) {
            st.generation = st.generation.saturating_add(1);
            st.last_fingerprint = Some(fp);
        }
        st.generation
    }

    pub(super) fn bump(&self) -> u64 {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        st.generation = st.generation.saturating_add(1);
        st.last_fingerprint = None;
        st.generation
    }
}

/// 对话大模型是否支持看图的内存探测结果（按 `(origin_kind, url, model, binding_scope, credential_fingerprint)` 分键）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum DialogVisionSupport {
    #[default]
    Unknown,
    Supports,
    TextOnly,
}

impl DialogVisionSupport {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Supports => "supports",
            Self::TextOnly => "text_only",
        }
    }
}

const PROBE_FAILURE_BACKOFF: std::time::Duration = std::time::Duration::from_secs(600);

#[derive(Default)]
struct ProbeCacheState {
    entries: std::collections::HashMap<u64, DialogVisionSupport>,
    backoff_until: std::collections::HashMap<u64, std::time::Instant>,
}

#[derive(Default)]
pub(super) struct DialogVisionProbeCache {
    state: Mutex<ProbeCacheState>,
}

impl DialogVisionProbeCache {
    pub(super) fn hash_key(probe_key: &DialogVisionProbeKey) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        probe_key.hash(&mut hasher);
        hasher.finish()
    }

    pub(super) fn get_key(&self, probe_key: &DialogVisionProbeKey) -> DialogVisionSupport {
        let key = Self::hash_key(probe_key);
        self.state
            .lock()
            .ok()
            .and_then(|st| st.entries.get(&key).copied())
            .unwrap_or(DialogVisionSupport::Unknown)
    }

    pub(super) fn set_key(&self, probe_key: &DialogVisionProbeKey, support: DialogVisionSupport) {
        let key = Self::hash_key(probe_key);
        if let Ok(mut st) = self.state.lock() {
            if st.entries.len() >= 64 && !st.entries.contains_key(&key) {
                st.entries.clear();
                st.backoff_until.clear();
            }
            st.entries.insert(key, support);
            st.backoff_until.remove(&key);
        }
    }

    pub(super) fn try_claim_background_probe_key(&self, probe_key: &DialogVisionProbeKey) -> bool {
        let key = Self::hash_key(probe_key);
        let Ok(mut st) = self.state.lock() else {
            return false;
        };
        if st.entries.get(&key).copied().unwrap_or_default() != DialogVisionSupport::Unknown {
            return false;
        }
        let now = std::time::Instant::now();
        if st.backoff_until.get(&key).is_some_and(|until| *until > now) {
            return false;
        }
        if st.backoff_until.len() >= 64 && !st.backoff_until.contains_key(&key) {
            st.backoff_until.retain(|_, until| *until > now);
        }
        st.backoff_until.insert(key, now + PROBE_FAILURE_BACKOFF);
        true
    }

    /// 无密钥兜底读取（仅用于 `Unbound` 等无可用端点的分支，指纹恒为 0）。
    pub(super) fn get(&self, llm: &moss_voice::settings::BuiltinProvider) -> DialogVisionSupport {
        self.get_key(&DialogVisionProbeKey::from_legacy_llm(llm, ""))
    }

    #[cfg(test)]
    pub(super) fn set(
        &self,
        llm: &moss_voice::settings::BuiltinProvider,
        support: DialogVisionSupport,
    ) {
        self.set_key(&DialogVisionProbeKey::from_legacy_llm(llm, ""), support);
    }
}

/// 包装对话大模型视觉调用：在运行期拿到真实成功或 400/422 / HTTP 200 内嵌严判拒图结果时同步刷新探测缓存。
struct ProbingVisionProvider {
    inner: moss_voice_providers::vision::OpenAiVision,
    probe_key: DialogVisionProbeKey,
    probe_cache: Arc<DialogVisionProbeCache>,
}

impl moss_voice_providers::vision::VisionProvider for ProbingVisionProvider {
    fn explain<'a>(
        &'a self,
        question: &'a str,
        mime: &'a str,
        image: &'a [u8],
    ) -> moss_voice_providers::BoxFuture<
        'a,
        Result<String, moss_voice_providers::vision::VisionFailure>,
    > {
        Box::pin(async move {
            self.explain_with_meta(question, mime, image)
                .await
                .map(|reply| reply.text)
        })
    }

    fn explain_with_meta<'a>(
        &'a self,
        question: &'a str,
        mime: &'a str,
        image: &'a [u8],
    ) -> moss_voice_providers::BoxFuture<
        'a,
        Result<
            moss_voice_providers::vision::VisionReply,
            moss_voice_providers::vision::VisionFailure,
        >,
    > {
        Box::pin(async move {
            let res = self.inner.explain_with_meta(question, mime, image).await;
            match &res {
                Ok(reply) if reply.trusted_for_capability_probe => self
                    .probe_cache
                    .set_key(&self.probe_key, DialogVisionSupport::Supports),
                Err(moss_voice_providers::vision::VisionFailure::UnsupportedImage) => {
                    self.probe_cache
                        .set_key(&self.probe_key, DialogVisionSupport::TextOnly);
                }
                Ok(_) | Err(_) => {}
            }
            res
        })
    }
}

/// 视觉理解唯一生效目标解析结果（`vision_status`、`DesktopVisionFactory`、`sync_local_vision`、`vision_save`、`vision_test` 共用）。
/// 绝不跨来源静默回退：明确配置了本地或云端专用视觉但不可用时直接返回 `Unconfigured`，不偷切到对话大模型或云端。
#[derive(Debug, Clone, PartialEq)]
pub(super) enum EffectiveVisionTarget {
    Disabled,
    Colab {
        url: String,
        model: String,
        key: String,
    },
    Local {
        model: String,
    },
    Cloud {
        url: String,
        model: String,
        key: String,
    },
    DialogLlm {
        llm: moss_voice::settings::BuiltinProvider,
        key: String,
        support: DialogVisionSupport,
    },
    DialogTextOnly {
        model: String,
    },
    Unconfigured {
        reason: &'static str,
    },
}

#[cfg(test)]
fn vision_endpoint_usable(url: &str, model: &str, key: &str) -> bool {
    !model.trim().is_empty()
        && !key.trim().is_empty()
        && moss_voice_providers::vision::endpoint(url).is_ok()
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_effective_vision_target(
    setting: &moss_voice::settings::BuiltinVision,
    colab: Option<(String, String, String)>,
    installed_local_check: impl Fn(&str) -> bool,
    first_installed_local: Option<String>,
    vision_key: Option<&str>,
    llm: Option<&moss_voice::settings::BuiltinProvider>,
    llm_key: Option<&str>,
    probe_cache: &DialogVisionProbeCache,
) -> EffectiveVisionTarget {
    use moss_voice::settings::VisionSource;

    if !setting.enabled {
        return EffectiveVisionTarget::Disabled;
    }
    if let Some((url, model, key)) = colab {
        return EffectiveVisionTarget::Colab { url, model, key };
    }
    let resolve_dialog = || -> EffectiveVisionTarget {
        let Some(llm_cfg) = llm.filter(|item| item.kind.is_openai()) else {
            return EffectiveVisionTarget::Unconfigured {
                reason: "dialog_not_configured",
            };
        };
        let Some(key) = llm_key.filter(|k| vision_endpoint_usable(&llm_cfg.url, &llm_cfg.model, k))
        else {
            return EffectiveVisionTarget::Unconfigured {
                reason: "dialog_not_configured",
            };
        };
        let support = probe_cache.get(llm_cfg);
        if support == DialogVisionSupport::TextOnly {
            EffectiveVisionTarget::DialogTextOnly {
                model: llm_cfg.model.clone(),
            }
        } else {
            EffectiveVisionTarget::DialogLlm {
                llm: llm_cfg.clone(),
                key: key.to_owned(),
                support,
            }
        }
    };

    match setting.resolved_source() {
        VisionSource::Dedicated => {
            if !setting.local_model.trim().is_empty() {
                if installed_local_check(&setting.local_model) {
                    EffectiveVisionTarget::Local {
                        model: setting.local_model.clone(),
                    }
                } else {
                    EffectiveVisionTarget::Unconfigured {
                        reason: "local_not_installed",
                    }
                }
            } else if let Some(key) =
                vision_key.filter(|k| vision_endpoint_usable(&setting.url, &setting.model, k))
            {
                EffectiveVisionTarget::Cloud {
                    url: setting.url.clone(),
                    model: setting.model.clone(),
                    key: key.to_owned(),
                }
            } else {
                EffectiveVisionTarget::Unconfigured {
                    reason: "cloud_not_configured",
                }
            }
        }
        VisionSource::DialogLlm => resolve_dialog(),
        VisionSource::Auto => {
            // 1) 专用本地视觉：若用户已指定某本地模型则严格按它（未下载也不偷切云端）；否则自动启用已安装的本地视觉模型
            if !setting.local_model.trim().is_empty() {
                if installed_local_check(&setting.local_model) {
                    return EffectiveVisionTarget::Local {
                        model: setting.local_model.clone(),
                    };
                }
                return EffectiveVisionTarget::Unconfigured {
                    reason: "local_not_installed",
                };
            }
            if let Some(model) = first_installed_local {
                return EffectiveVisionTarget::Local { model };
            }
            // 2) 专用云端视觉（已配置地址、模型与密钥）
            if let Some(key) =
                vision_key.filter(|k| vision_endpoint_usable(&setting.url, &setting.model, k))
            {
                return EffectiveVisionTarget::Cloud {
                    url: setting.url.clone(),
                    model: setting.model.clone(),
                    key: key.to_owned(),
                };
            }
            // 3) 自动继承 OpenAI 兼容对话大模型（若探测为纯文本则阻断并提示配专用视觉）
            match resolve_dialog() {
                EffectiveVisionTarget::Unconfigured { .. } => EffectiveVisionTarget::Unconfigured {
                    reason: "auto_none_available",
                },
                other => other,
            }
        }
    }
}

/// NV12: fresh signed-in device permission and fresh user configuration are
/// consulted for every image; snapshots are never logged or stored as conversation history.
/// 2026-10-16：`use_dialog_llm` / `Auto` 继承对话模型时使用 `builtin_models.llm` 与 `voice.llm.main`，
/// 仍然只发这一次请求、不进对话历史；对话模型必须 OpenAI 兼容且支持看图。
#[cfg(test)]
fn vision_credentials(
    setting: &moss_voice::settings::BuiltinVision,
    llm: Option<&moss_voice::settings::BuiltinProvider>,
    vision_key: Option<&str>,
    llm_key: Option<&str>,
) -> Option<(String, String, String)> {
    let empty_cache = DialogVisionProbeCache::default();
    match resolve_effective_vision_target(
        setting,
        None,
        |_| false,
        None,
        vision_key,
        llm,
        llm_key,
        &empty_cache,
    ) {
        EffectiveVisionTarget::Cloud { url, model, key } => Some((url, model, key)),
        EffectiveVisionTarget::DialogLlm { llm, key, .. } => Some((llm.url, llm.model, key)),
        _ => None,
    }
}
/// 本地视觉模型要怎么启动（由 `BuiltinVoice::sync_local_vision` 按设置与安装情况给出）。
#[derive(Clone, PartialEq, Eq)]
pub(super) struct LocalVisionLaunch {
    pub(super) model: String,
    pub(super) dir: std::path::PathBuf,
    pub(super) root: std::path::PathBuf,
    pub(super) mirror: Option<String>,
}

#[cfg(test)]
pub(super) struct TestLocalVisionServer {
    pub(super) model_id: String,
    pub(super) base_url: String,
    pub(super) accelerator: String,
    pub(super) on_drop: Option<Box<dyn FnOnce() + Send>>,
}

#[cfg(test)]
impl Drop for TestLocalVisionServer {
    fn drop(&mut self) {
        if let Some(cb) = self.on_drop.take() {
            cb();
        }
    }
}

#[cfg(test)]
type TestVisionSpawner = Arc<
    dyn Fn(
            &LocalVisionLaunch,
            &std::sync::atomic::AtomicBool,
        ) -> Result<TestLocalVisionServer, String>
        + Send
        + Sync,
>;

enum VisionServerInstance {
    Real(moss_voice::local_vision::LocalVisionServer),
    #[cfg(test)]
    Test(TestLocalVisionServer),
}

impl VisionServerInstance {
    fn model_id(&self) -> &str {
        match self {
            Self::Real(server) => server.model_id(),
            #[cfg(test)]
            Self::Test(server) => &server.model_id,
        }
    }

    fn base_url(&self) -> String {
        match self {
            Self::Real(server) => server.base_url(),
            #[cfg(test)]
            Self::Test(server) => server.base_url.clone(),
        }
    }

    fn accelerator_text(&self) -> String {
        match self {
            Self::Real(server) => server.accelerator_text(),
            #[cfg(test)]
            Self::Test(server) => server.accelerator.clone(),
        }
    }

    fn check_alive(&mut self) -> Result<(), String> {
        match self {
            Self::Real(server) => server.check_alive(),
            #[cfg(test)]
            Self::Test(_) => Ok(()),
        }
    }
}

struct LoadedLocalVision {
    launch: LocalVisionLaunch,
    server: VisionServerInstance,
}

#[derive(Default)]
struct LocalVisionState {
    launch: Option<LocalVisionLaunch>,
    server: Option<LoadedLocalVision>,
    starting: Option<(LocalVisionLaunch, Arc<std::sync::atomic::AtomicBool>)>,
    failure: Option<String>,
    generation: u64,
    shutting_down: bool,
}

/// n74 本地视觉模型（Qwen3-VL）运行管理：后台预加载，就绪后视觉理解直接调用本机地址；
/// 停用、换模型或服务停止时结束推理进程释放内存。与本地 Jev 分开运行，互不排队。
#[derive(Default)]
pub(crate) struct LocalVision {
    state: Mutex<LocalVisionState>,
    /// 串行化启动，避免预加载、设备请求与草稿测试同时各起一个进程
    start_lock: Mutex<()>,
    #[cfg(test)]
    test_spawner: Mutex<Option<TestVisionSpawner>>,
}

impl LocalVision {
    fn lock(&self) -> std::sync::MutexGuard<'_, LocalVisionState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[cfg(test)]
    pub(super) fn set_test_spawner(&self, spawner: Option<TestVisionSpawner>) {
        *self
            .test_spawner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = spawner;
    }

    fn start_server(
        &self,
        launch: &LocalVisionLaunch,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<VisionServerInstance, String> {
        #[cfg(test)]
        if let Some(spawner) = self
            .test_spawner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        {
            return spawner(launch, cancel).map(VisionServerInstance::Test);
        }
        moss_voice::local_vision::LocalVisionServer::start(
            &launch.model,
            &launch.dir,
            &launch.root,
            launch.mirror.as_deref(),
            cancel,
        )
        .map(VisionServerInstance::Real)
    }

    /// 设置要用的模型；为 `None` 时停掉推理进程。若当前已驻留同配置实例（如刚通过草稿测试后立即保存），
    /// 直接纳管复用，避免二次冷加载；其余情况先停掉不匹配的旧实例或草稿进程。
    pub(super) fn configure(&self, launch: Option<LocalVisionLaunch>) {
        let old_server = {
            let mut state = self.lock();
            if state.shutting_down {
                return;
            }
            let server_matches = state
                .server
                .as_ref()
                .is_some_and(|loaded| Some(&loaded.launch) == launch.as_ref());
            let starting_matches = state
                .starting
                .as_ref()
                .is_some_and(|(starting_launch, _)| Some(starting_launch) == launch.as_ref());
            if state.launch == launch
                && (state.server.is_none() || server_matches)
                && (state.starting.is_none() || starting_matches)
            {
                return;
            }
            if !starting_matches {
                state.generation += 1;
                if let Some((_, cancel)) = state.starting.take() {
                    cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
            let evicted = if server_matches {
                None
            } else {
                state.server.take()
            };
            if state.launch != launch || server_matches {
                state.failure = None;
            }
            state.launch = launch;
            evicted
        };
        drop(old_server);
    }

    /// 停掉当前或正在启动的视觉推理子进程（含草稿测试实例），并持 `start_lock` 等待在途启动完成回收。
    pub(super) fn stop_and_wait(&self) {
        let old_server = {
            let mut state = self.lock();
            state.shutting_down = true;
            state.generation += 1;
            if let Some((_, cancel)) = state.starting.take() {
                cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            state.failure = None;
            state.launch = None;
            state.server.take()
        };
        drop(old_server);
        let _wait = self
            .start_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
    }

    /// 删除指定视觉模型前调用：仅当目标 `model_id` 正被选用、正在启动或已在运行中（含草稿测试）时，
    /// 才取消在途启动 / 停掉进程并持 `start_lock` 等待 `llama-server` 释放 `.gguf` 文件句柄；
    /// 无关视觉模型正在启动时不阻塞当前删除。
    ///
    /// 锁顺序：先获取并释放 `self.state`，需要等待时再单独获取 `self.start_lock`
    /// （`ensure` / `ensure_draft` 为 `start_lock -> state` 短暂临界区，本函数绝不同时持有两把锁，无死锁环路）。
    pub(super) fn stop_for_model_delete(&self, model_id: &str) {
        if moss_voice::local_models::spec_of(model_id, moss_voice::local_models::ModelKind::Vision)
            .is_none()
        {
            return;
        }
        let (old_server, should_wait_start) = {
            let mut state = self.lock();
            let matches_launch = state
                .launch
                .as_ref()
                .is_some_and(|launch| launch.model == model_id);
            let matches_server = state.server.as_ref().is_some_and(|loaded| {
                loaded.launch.model == model_id || loaded.server.model_id() == model_id
            });
            let matches_starting = state
                .starting
                .as_ref()
                .is_some_and(|(starting_launch, _)| starting_launch.model == model_id);
            let other_model_starting = state
                .starting
                .as_ref()
                .is_some_and(|(starting_launch, _)| starting_launch.model != model_id);
            if matches_launch {
                state.launch = None;
                state.failure = None;
            }
            let evicted = if matches_server {
                state.failure = None;
                state.server.take()
            } else {
                None
            };
            if matches_starting {
                state.generation += 1;
                state.failure = None;
                if let Some((_, cancel)) = state.starting.take() {
                    cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            } else if (matches_launch || matches_server) && !other_model_starting {
                state.generation += 1;
            }
            let wait =
                matches_starting || ((matches_launch || matches_server) && !other_model_starting);
            (evicted, wait)
        };
        drop(old_server);
        if should_wait_start {
            let _wait = self
                .start_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    pub(super) fn launch(&self) -> Option<LocalVisionLaunch> {
        self.lock().launch.clone()
    }

    fn ready_url_for(
        &self,
        target: &LocalVisionLaunch,
        record_unexpected_exit: bool,
    ) -> Option<String> {
        let mut state = self.lock();
        if state.server.as_ref().map(|loaded| &loaded.launch) != Some(target) {
            return None;
        }
        let alive = state.server.as_mut()?.server.check_alive();
        match alive {
            Ok(()) => state.server.as_ref().map(|loaded| loaded.server.base_url()),
            Err(error) => {
                let dead = state.server.take();
                if record_unexpected_exit {
                    state.failure = Some(error.clone());
                    record_moss_event(
                        EventRecord::error(DiagCategory::Model, "本地视觉模型的推理进程意外退出")
                            .hint(
                                "下次看图时会自动重新加载；反复出现时到“本地模型”重新下载视觉模型",
                            )
                            .detail(error),
                    );
                }
                drop(state);
                drop(dead);
                None
            }
        }
    }

    fn ready_url(&self) -> Option<String> {
        let target = self.launch()?;
        self.ready_url_for(&target, true)
    }

    /// 确保推理进程在跑，返回本机地址；没在跑就启动并等它就绪（会阻塞，只在后台线程调用）。
    pub(super) fn ensure(&self) -> Result<String, String> {
        if let Some(url) = self.ready_url() {
            return Ok(url);
        }
        let _start = self
            .start_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(url) = self.ready_url() {
            return Ok(url);
        }
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (launch, old_server, generation) = {
            let mut state = self.lock();
            if state.shutting_down {
                return Err("本地视觉服务正在关闭".into());
            }
            let launch = state
                .launch
                .clone()
                .ok_or_else(|| "没有选用已下载的本地视觉模型".to_owned())?;
            let old_server = state.server.take();
            state.starting = Some((launch.clone(), cancel.clone()));
            state.failure = None;
            (launch, old_server, state.generation)
        };
        drop(old_server);
        let result = self.start_server(&launch, &cancel);
        let mut state = self.lock();
        if state
            .starting
            .as_ref()
            .is_some_and(|(_, c)| Arc::ptr_eq(c, &cancel))
        {
            state.starting = None;
        }
        if state.shutting_down
            || state.generation != generation
            || state.launch.as_ref() != Some(&launch)
        {
            return Err("本地视觉模型设置已变化，请重试".into());
        }
        match result {
            Ok(server) => {
                let url = server.base_url();
                state.server = Some(LoadedLocalVision { launch, server });
                Ok(url)
            }
            Err(error) => {
                state.failure = Some(error.clone());
                record_moss_event(
                    EventRecord::error(
                        DiagCategory::Model,
                        format!("本地视觉模型（{}）启动失败", launch.model),
                    )
                    .hint("确认模型已完整下载、磁盘与内存够用；看技术细节里推理进程的输出")
                    .detail(&error),
                );
                Err(error)
            }
        }
    }

    /// 草稿测试本地视觉模型：走同一 `LocalVision` 状态与 `start_lock`，先取消/停掉已有本地视觉进程再拉起草稿进程，
    /// 避免双实例占满内存及孤儿进程；不改已保存 `launch`，测试通过后紧接着 `configure` 保存时可直接复用该实例。
    pub(super) fn ensure_draft(&self, draft: &LocalVisionLaunch) -> Result<String, String> {
        if let Some(url) = self.ready_url_for(draft, false) {
            return Ok(url);
        }
        {
            let mut state = self.lock();
            if state.shutting_down {
                return Err("本地视觉服务正在关闭".into());
            }
            if state
                .starting
                .as_ref()
                .is_some_and(|(starting_launch, _)| starting_launch != draft)
                && let Some((_, cancel)) = state.starting.take()
            {
                state.generation += 1;
                cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let _start = self
            .start_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(url) = self.ready_url_for(draft, false) {
            return Ok(url);
        }
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (old_server, generation) = {
            let mut state = self.lock();
            if state.shutting_down {
                return Err("本地视觉服务正在关闭".into());
            }
            let old_server = state.server.take();
            state.starting = Some((draft.clone(), cancel.clone()));
            (old_server, state.generation)
        };
        drop(old_server);
        let result = self.start_server(draft, &cancel);
        let mut state = self.lock();
        if state
            .starting
            .as_ref()
            .is_some_and(|(_, c)| Arc::ptr_eq(c, &cancel))
        {
            state.starting = None;
        }
        if state.shutting_down || state.generation != generation {
            return Err("本地视觉模型设置已变化，请重试".into());
        }
        match result {
            Ok(server) => {
                let url = server.base_url();
                state.server = Some(LoadedLocalVision {
                    launch: draft.clone(),
                    server,
                });
                Ok(url)
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn evict_unconfigured_draft(&self, draft: &LocalVisionLaunch) {
        let evicted = {
            let mut state = self.lock();
            if state.launch.as_ref() != Some(draft)
                && state
                    .server
                    .as_ref()
                    .is_some_and(|loaded| &loaded.launch == draft)
            {
                state.server.take()
            } else {
                None
            }
        };
        drop(evicted);
    }

    /// 后台预加载（服务启动、保存设置后调用），不阻塞调用方。
    fn preload(self: &Arc<Self>) {
        let Some(launch) = self.launch() else {
            return;
        };
        if self.ready_url_for(&launch, true).is_some()
            || self
                .lock()
                .starting
                .as_ref()
                .is_some_and(|(starting_launch, _)| starting_launch == &launch)
        {
            return;
        }
        let this = self.clone();
        let _ = std::thread::Builder::new()
            .name("moss-local-vision".into())
            .spawn(move || {
                let _ = this.ensure();
            });
    }

    /// 给语音中心卡片显示：`idle` / `starting` / `ready` / `failed`。
    pub(super) fn status(&self) -> Value {
        let ready = self.ready_url().is_some();
        let state = self.lock();
        let configured = state.launch.as_ref();
        let starting = configured.is_some_and(|launch| {
            state
                .starting
                .as_ref()
                .is_some_and(|(starting_launch, _)| starting_launch == launch)
        });
        let matched_server = configured.and_then(|launch| {
            state
                .server
                .as_ref()
                .filter(|loaded| &loaded.launch == launch)
        });
        let phase = if ready {
            "ready"
        } else if starting {
            "starting"
        } else if configured.is_some() && state.failure.is_some() {
            "failed"
        } else {
            "idle"
        };
        serde_json::json!({
            "state": phase,
            "model": configured.map(|launch| launch.model.clone()),
            "accelerator": matched_server.map(|loaded| loaded.server.accelerator_text()),
            "error": configured.and(state.failure.clone()),
        })
    }
}

pub(super) struct DesktopVisionFactory {
    pub(super) host: Arc<laser_host::HostApplication>,
    pub(super) local: Arc<LocalVision>,
    pub(super) probe_cache: Arc<DialogVisionProbeCache>,
    pub(super) auth_tracker: Arc<VisionAuthTracker>,
    pub(super) installed_local: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    pub(super) first_installed_local: Arc<dyn Fn() -> Option<String> + Send + Sync>,
}

enum ResolvedVisionProfile {
    Remote {
        url: String,
        model: String,
        key: Option<String>,
        dialog_probe_key: Option<DialogVisionProbeKey>,
        generation: u64,
    },
    Local {
        generation: u64,
    },
}

fn endpoint_to_builtin_provider(
    ep: &ResolvedVisionEndpoint,
) -> moss_voice::settings::BuiltinProvider {
    moss_voice::settings::BuiltinProvider {
        kind: ProviderKind::Openai,
        url: ep.url.clone(),
        model: ep.model.clone(),
        voice: String::new(),
        speed: 1.0,
        prompt_text: String::new(),
    }
}

fn resolve_target_from_endpoints(
    setting: &moss_voice::settings::BuiltinVision,
    colab: Option<(String, String, String)>,
    installed_local_check: impl Fn(&str) -> bool,
    first_installed_local: Option<String>,
    cloud_ep: &VisionSlotEndpoint,
    dialog_ep: &VisionSlotEndpoint,
    probe_cache: &DialogVisionProbeCache,
) -> EffectiveVisionTarget {
    use moss_voice::settings::VisionSource;

    if !setting.enabled {
        return EffectiveVisionTarget::Disabled;
    }
    if let Some((url, model, key)) = colab {
        return EffectiveVisionTarget::Colab { url, model, key };
    }
    let endpoint_ready = |ep: &ResolvedVisionEndpoint| -> bool {
        !ep.model.trim().is_empty()
            && moss_voice_providers::vision::endpoint(&ep.url).is_ok()
            && (ep.api_key.as_deref().is_some_and(|k| !k.trim().is_empty()) || ep.is_loopback)
    };
    let resolve_dialog = || -> EffectiveVisionTarget {
        match dialog_ep {
            VisionSlotEndpoint::RegistryInvalid { .. } => EffectiveVisionTarget::Unconfigured {
                reason: "registry_dialog_invalid",
            },
            VisionSlotEndpoint::Ready(ep) if endpoint_ready(ep) => {
                let support = probe_cache.get_key(&ep.probe_key());
                if support == DialogVisionSupport::TextOnly {
                    EffectiveVisionTarget::DialogTextOnly {
                        model: ep.model.clone(),
                    }
                } else {
                    EffectiveVisionTarget::DialogLlm {
                        llm: endpoint_to_builtin_provider(ep),
                        key: ep.api_key.clone().unwrap_or_default(),
                        support,
                    }
                }
            }
            VisionSlotEndpoint::Ready(ep) if ep.is_registry => {
                EffectiveVisionTarget::Unconfigured {
                    reason: "registry_dialog_invalid",
                }
            }
            _ => EffectiveVisionTarget::Unconfigured {
                reason: "dialog_not_configured",
            },
        }
    };

    match setting.resolved_source() {
        VisionSource::Dedicated => {
            if !setting.local_model.trim().is_empty() {
                if installed_local_check(&setting.local_model) {
                    EffectiveVisionTarget::Local {
                        model: setting.local_model.clone(),
                    }
                } else {
                    EffectiveVisionTarget::Unconfigured {
                        reason: "local_not_installed",
                    }
                }
            } else {
                match cloud_ep {
                    VisionSlotEndpoint::RegistryInvalid { .. } => {
                        EffectiveVisionTarget::Unconfigured {
                            reason: "registry_vision_invalid",
                        }
                    }
                    VisionSlotEndpoint::Ready(ep) if endpoint_ready(ep) => {
                        EffectiveVisionTarget::Cloud {
                            url: ep.url.clone(),
                            model: ep.model.clone(),
                            key: ep.api_key.clone().unwrap_or_default(),
                        }
                    }
                    VisionSlotEndpoint::Ready(ep) if ep.is_registry => {
                        EffectiveVisionTarget::Unconfigured {
                            reason: "registry_vision_invalid",
                        }
                    }
                    _ => EffectiveVisionTarget::Unconfigured {
                        reason: "cloud_not_configured",
                    },
                }
            }
        }
        VisionSource::DialogLlm => resolve_dialog(),
        VisionSource::Auto => {
            if !setting.local_model.trim().is_empty() {
                if installed_local_check(&setting.local_model) {
                    return EffectiveVisionTarget::Local {
                        model: setting.local_model.clone(),
                    };
                }
                return EffectiveVisionTarget::Unconfigured {
                    reason: "local_not_installed",
                };
            }
            if let Some(model) = first_installed_local {
                return EffectiveVisionTarget::Local { model };
            }
            // Phase 4 / §2.4 Fail-Closed：若 `voice_vision` 已绑定统一账本但当前失效，
            // 立即拒绝外发，绝不静默漂移回退到对话大模型。
            match cloud_ep {
                VisionSlotEndpoint::RegistryInvalid { .. } => {
                    return EffectiveVisionTarget::Unconfigured {
                        reason: "registry_vision_invalid",
                    };
                }
                VisionSlotEndpoint::Ready(ep) if endpoint_ready(ep) => {
                    return EffectiveVisionTarget::Cloud {
                        url: ep.url.clone(),
                        model: ep.model.clone(),
                        key: ep.api_key.clone().unwrap_or_default(),
                    };
                }
                VisionSlotEndpoint::Ready(ep) if ep.is_registry => {
                    return EffectiveVisionTarget::Unconfigured {
                        reason: "registry_vision_invalid",
                    };
                }
                _ => {}
            }
            match resolve_dialog() {
                EffectiveVisionTarget::Unconfigured {
                    reason: "registry_dialog_invalid",
                } => EffectiveVisionTarget::Unconfigured {
                    reason: "registry_dialog_invalid",
                },
                EffectiveVisionTarget::Unconfigured { .. } => EffectiveVisionTarget::Unconfigured {
                    reason: "auto_none_available",
                },
                other => other,
            }
        }
    }
}

impl DesktopVisionFactory {
    fn colab_credentials(
        &self,
        settings: &moss_voice::settings::VoiceSettings,
    ) -> Option<(String, String, String)> {
        if !settings.builtin_colab.enabled {
            return None;
        }
        let key = self
            .host
            .db
            .lock()
            .ok()
            .and_then(|db| {
                db.get_secret(moss_voice::colab::COLAB_SECRET_NAME)
                    .ok()
                    .flatten()
            })
            .filter(|s| !s.trim().is_empty())?;
        if !settings.builtin_colab.active(true) {
            return None;
        }
        let url = moss_voice::colab::normalize_colab_url(&settings.builtin_colab.url).ok()?;
        moss_voice_providers::vision::endpoint(&url).ok()?;
        Some((url, settings.builtin_colab.llm_model.clone(), key))
    }

    fn resolve_target_and_endpoints_with_cache(
        &self,
        settings: &moss_voice::settings::VoiceSettings,
        probe_cache: &DialogVisionProbeCache,
    ) -> (
        EffectiveVisionTarget,
        VisionSlotEndpoint,
        VisionSlotEndpoint,
    ) {
        let colab = self.colab_credentials(settings);
        let setting = &settings.builtin_vision;
        let (cloud_ep, dialog_ep) =
            BuiltinVoice::resolve_vision_registry_and_legacy_endpoints(&self.host, settings);
        let target = resolve_target_from_endpoints(
            setting,
            colab,
            |id| (self.installed_local)(id),
            (self.first_installed_local)(),
            &cloud_ep,
            &dialog_ep,
            probe_cache,
        );
        (target, cloud_ep, dialog_ep)
    }

    fn resolve_target(
        &self,
        settings: &moss_voice::settings::VoiceSettings,
    ) -> EffectiveVisionTarget {
        self.resolve_target_and_endpoints_with_cache(settings, &self.probe_cache)
            .0
    }

    /// 返回当前生效的远程/本地视觉配置及严格单调递增代次（Phase 4 / A11）；`ignore_text_only` 仅用于 `still_current()`，
    /// 避免在途请求刚发现对话模型不支持看图写入 `TextOnly` 缓存就把 400 拒图覆盖成 403 `vision_disabled`。
    fn profile_with(&self, ignore_text_only: bool) -> Option<ResolvedVisionProfile> {
        let settings =
            moss_voice::settings::load(&self.host.runtime_root.path.join("settings.json"));
        let empty_cache = DialogVisionProbeCache::default();
        let (target, cloud_ep, dialog_ep) = if ignore_text_only {
            self.resolve_target_and_endpoints_with_cache(&settings, &empty_cache)
        } else {
            self.resolve_target_and_endpoints_with_cache(&settings, &self.probe_cache)
        };
        let source_mode = match settings.builtin_vision.resolved_source() {
            moss_voice::settings::VisionSource::Auto => "auto",
            moss_voice::settings::VisionSource::Dedicated => "dedicated",
            moss_voice::settings::VisionSource::DialogLlm => "dialog_llm",
        };
        let dialog_fp = dialog_ep.fingerprint_text();
        let voice_cameras_fp = voice_cameras_fingerprint_text(
            &settings.builtin_vision.voice_cameras,
            self.host
                .api_service
                .tool_disabled(moss_voice_server::CAMERA_LOOK_TOOL_NAME),
        );

        match target {
            EffectiveVisionTarget::Colab { url, model, key } => {
                let generation = self
                    .auth_tracker
                    .current_generation_for(VisionAuthFingerprint {
                        enabled: settings.builtin_vision.enabled,
                        keep_in_history: settings.builtin_vision.keep_in_history,
                        source_mode,
                        active_kind: "colab",
                        vision_target: format!("colab|{url}|{model}|{}", !key.is_empty()),
                        dialog_target: dialog_fp,
                        voice_cameras: voice_cameras_fp,
                    });
                Some(ResolvedVisionProfile::Remote {
                    url,
                    model,
                    key: Some(key),
                    dialog_probe_key: None,
                    generation,
                })
            }
            EffectiveVisionTarget::Local { model } => {
                // 本地视觉：地址在打开会话时才确定（推理进程按需启动），这里核对 local_vision 已指向该模型
                let launch = self.local.launch().filter(|launch| launch.model == model)?;
                let generation = self
                    .auth_tracker
                    .current_generation_for(VisionAuthFingerprint {
                        enabled: settings.builtin_vision.enabled,
                        keep_in_history: settings.builtin_vision.keep_in_history,
                        source_mode,
                        active_kind: "local",
                        vision_target: format!("local|{}|{}", launch.model, launch.dir.display()),
                        dialog_target: dialog_fp,
                        voice_cameras: voice_cameras_fp,
                    });
                Some(ResolvedVisionProfile::Local { generation })
            }
            EffectiveVisionTarget::Cloud { url, model, key } => {
                let vision_fp = cloud_ep
                    .as_ready()
                    .map(ResolvedVisionEndpoint::fingerprint_text)
                    .unwrap_or_else(|| format!("cloud|{url}|{model}|{}", !key.is_empty()));
                let generation = self
                    .auth_tracker
                    .current_generation_for(VisionAuthFingerprint {
                        enabled: settings.builtin_vision.enabled,
                        keep_in_history: settings.builtin_vision.keep_in_history,
                        source_mode,
                        active_kind: "cloud",
                        vision_target: vision_fp,
                        dialog_target: dialog_fp,
                        voice_cameras: voice_cameras_fp,
                    });
                let opt_key = cloud_ep
                    .as_ready()
                    .and_then(|ep| ep.api_key.clone())
                    .or_else(|| (!key.trim().is_empty()).then_some(key));
                Some(ResolvedVisionProfile::Remote {
                    url,
                    model,
                    key: opt_key,
                    dialog_probe_key: None,
                    generation,
                })
            }
            EffectiveVisionTarget::DialogLlm { llm, key, .. } => {
                let probe_key = dialog_ep
                    .as_ready()
                    .map(ResolvedVisionEndpoint::probe_key)
                    .unwrap_or_else(|| DialogVisionProbeKey::from_legacy_llm(&llm, &key));
                let generation = self
                    .auth_tracker
                    .current_generation_for(VisionAuthFingerprint {
                        enabled: settings.builtin_vision.enabled,
                        keep_in_history: settings.builtin_vision.keep_in_history,
                        source_mode,
                        active_kind: "dialog",
                        vision_target: dialog_fp.clone(),
                        dialog_target: dialog_fp,
                        voice_cameras: voice_cameras_fp,
                    });
                let opt_key = dialog_ep
                    .as_ready()
                    .and_then(|ep| ep.api_key.clone())
                    .or_else(|| (!key.trim().is_empty()).then_some(key));
                Some(ResolvedVisionProfile::Remote {
                    url: llm.url,
                    model: llm.model,
                    key: opt_key,
                    dialog_probe_key: Some(probe_key),
                    generation,
                })
            }
            EffectiveVisionTarget::DialogTextOnly { .. } => None,
            EffectiveVisionTarget::Disabled | EffectiveVisionTarget::Unconfigured { .. } => {
                let _ = self
                    .auth_tracker
                    .current_generation_for(VisionAuthFingerprint {
                        enabled: settings.builtin_vision.enabled,
                        keep_in_history: settings.builtin_vision.keep_in_history,
                        source_mode,
                        active_kind: "inactive",
                        vision_target: cloud_ep.fingerprint_text(),
                        dialog_target: dialog_fp,
                        voice_cameras: voice_cameras_fp,
                    });
                None
            }
        }
    }
}
impl moss_voice_server::vision::VisionFactory for DesktopVisionFactory {
    fn ready(&self) -> bool {
        self.profile_with(false).is_some()
    }
    fn open(&self) -> Option<moss_voice_server::vision::VisionSession> {
        match self.profile_with(false)? {
            ResolvedVisionProfile::Local { generation } => {
                let url = self.local.ensure().ok()?;
                let provider = moss_voice_providers::vision::OpenAiVision::new(
                    &url,
                    moss_voice::local_vision::LOCAL_VISION_MODEL_NAME,
                    "local",
                )
                .ok()?;
                Some(moss_voice_server::vision::VisionSession {
                    provider: Arc::new(provider),
                    generation,
                })
            }
            ResolvedVisionProfile::Remote {
                url,
                model,
                key,
                dialog_probe_key,
                generation,
            } => {
                let inner = moss_voice_providers::vision::OpenAiVision::new_optional_loopback_key(
                    &url,
                    &model,
                    key.as_deref(),
                )
                .ok()?;
                let provider: Arc<dyn moss_voice_providers::vision::VisionProvider> =
                    match dialog_probe_key {
                        Some(probe_key) => Arc::new(ProbingVisionProvider {
                            inner,
                            probe_key,
                            probe_cache: self.probe_cache.clone(),
                        }),
                        None => Arc::new(inner),
                    };
                Some(moss_voice_server::vision::VisionSession {
                    provider,
                    generation,
                })
            }
        }
    }
    fn still_current(&self, generation: u64) -> bool {
        self.profile_with(true).is_some_and(|p| match p {
            ResolvedVisionProfile::Remote { generation: g, .. }
            | ResolvedVisionProfile::Local { generation: g } => g == generation,
        })
    }
    /// 2026-10-16 / n229 P1 / Phase 4：视觉卡片打开“把照片留在对话上下文里”且当前对话模型（含统一账本）已确认支持看图
    /// （或处于 Colab 多模态接管）时，服务端才会把这张照片交给会话，防止纯文本对话模型因夹带图片持续 400 失败。
    fn keep_in_history(&self) -> bool {
        let settings =
            moss_voice::settings::load(&self.host.runtime_root.path.join("settings.json"));
        let setting = &settings.builtin_vision;
        if !setting.enabled || !setting.keep_in_history {
            return false;
        }
        if self.colab_credentials(&settings).is_some() {
            return true;
        }
        let (_, dialog_ep) =
            BuiltinVoice::resolve_vision_registry_and_legacy_endpoints(&self.host, &settings);
        dialog_ep.as_ready().is_some_and(|ep| {
            self.probe_cache.get_key(&ep.probe_key()) == DialogVisionSupport::Supports
        })
    }
    fn dialog_history_probe(
        &self,
    ) -> Option<Arc<dyn moss_voice_providers::vision::VisionProvider>> {
        let settings =
            moss_voice::settings::load(&self.host.runtime_root.path.join("settings.json"));
        let setting = &settings.builtin_vision;
        if !setting.enabled || !setting.keep_in_history {
            return None;
        }
        if self.colab_credentials(&settings).is_some() {
            return None;
        }
        let (_, dialog_ep) =
            BuiltinVoice::resolve_vision_registry_and_legacy_endpoints(&self.host, &settings);
        let ep = dialog_ep.as_ready()?;
        let probe_key = ep.probe_key();
        let inner = moss_voice_providers::vision::OpenAiVision::new_optional_loopback_key(
            &ep.url,
            &ep.model,
            ep.api_key.as_deref(),
        )
        .ok()?
        .without_length_retry();
        if !self.probe_cache.try_claim_background_probe_key(&probe_key) {
            return None;
        }
        Some(Arc::new(ProbingVisionProvider {
            inner,
            probe_key,
            probe_cache: self.probe_cache.clone(),
        }))
    }
}

impl BuiltinVoice {
    pub(super) fn first_installed_local_vision_id(&self) -> Option<String> {
        moss_voice::local_models::CATALOG
            .iter()
            .filter(|spec| spec.kind == moss_voice::local_models::ModelKind::Vision)
            .find(|spec| self.models.path_if_installed(spec.id).is_some())
            .map(|spec| spec.id.to_owned())
    }

    pub(super) fn vision_factory(&self) -> DesktopVisionFactory {
        let weak_install = self.self_weak.clone();
        let weak_first = self.self_weak.clone();
        DesktopVisionFactory {
            host: self.host.clone(),
            local: self.local_vision.clone(),
            probe_cache: self.vision_probe_cache.clone(),
            auth_tracker: self.vision_auth_tracker.clone(),
            installed_local: Arc::new(move |id| {
                weak_install
                    .upgrade()
                    .is_some_and(|b| b.models.path_if_installed(id).is_some())
            }),
            first_installed_local: Arc::new(move || {
                weak_first
                    .upgrade()
                    .and_then(|b| b.first_installed_local_vision_id())
            }),
        }
    }

    /// NV12: private desktop-only settings and API-key presence. Never return the key.
    pub fn vision_status(&self) -> Value {
        use moss_voice::settings::VisionSource;
        use moss_voice_server::vision::VisionFactory;
        let settings = self.settings();
        let vision = &settings.builtin_vision;
        let resolved_source = vision.resolved_source();
        let active_vis = vision.active_profile.as_deref();
        let (key_configured, profiles_json, llm_has_key) = {
            let db = self.host.db.lock().ok();
            let has_vis_key = |pid: &str| {
                db.as_ref()
                    .and_then(|d| {
                        super::settings::vision_profile_secret_locked(d, pid, active_vis)
                            .ok()
                            .flatten()
                    })
                    .is_some()
            };
            let active_configured = match active_vis {
                Some(pid) => has_vis_key(pid),
                None => db
                    .as_ref()
                    .and_then(|d| d.get_secret("voice.vision.main").ok().flatten())
                    .is_some_and(|s| !s.trim().is_empty()),
            };
            let list: Vec<Value> = vision
                .profiles
                .iter()
                .map(|p| {
                    serde_json::json!({
                        "id": p.id,
                        "name": p.name,
                        "url": p.url,
                        "model": p.model,
                        "key_set": has_vis_key(&p.id),
                    })
                })
                .collect();
            let active_llm = settings.builtin_models.active_id(Section::Llm);
            let lkey = db.as_ref().is_some_and(|d| match active_llm {
                Some(pid) => {
                    super::settings::profile_secret_locked(d, Section::Llm, pid, active_llm)
                        .ok()
                        .flatten()
                        .is_some()
                }
                None => d
                    .get_secret("voice.llm.main")
                    .ok()
                    .flatten()
                    .is_some_and(|s| !s.trim().is_empty()),
            });
            (active_configured, list, lkey)
        };
        // 2026-10-16 / Phase 4：只回对话模型的地址与模型名，用于卡片显示“照片会发给谁”，不回密钥。
        let (_, dialog_ep) =
            Self::resolve_vision_registry_and_legacy_endpoints(&self.host, &settings);
        let dialog_llm = match &dialog_ep {
            VisionSlotEndpoint::Ready(ep) => {
                let support = self.vision_probe_cache.get_key(&ep.probe_key());
                serde_json::json!({
                    "configured": true,
                    "url": ep.url,
                    "model": ep.model,
                    "vision_support": support.as_str(),
                    "from_registry": ep.is_registry,
                })
            }
            VisionSlotEndpoint::RegistryInvalid { reason } => serde_json::json!({
                "configured": false,
                "url": "",
                "model": "",
                "vision_support": "unknown",
                "from_registry": true,
                "reason": reason,
            }),
            VisionSlotEndpoint::Unbound => {
                let fallback_support = settings
                    .builtin_models
                    .llm
                    .as_ref()
                    .map(|llm| self.vision_probe_cache.get(llm))
                    .unwrap_or(DialogVisionSupport::Unknown);
                match settings.builtin_models.llm.as_ref() {
                    Some(llm) => serde_json::json!({
                        "configured": llm.kind.is_openai()
                            && !llm.model.trim().is_empty()
                            && moss_voice_providers::vision::endpoint(&llm.url).is_ok()
                            && llm_has_key,
                        "url": llm.url,
                        "model": llm.model,
                        "vision_support": fallback_support.as_str(),
                        "from_registry": false,
                    }),
                    None => serde_json::json!({
                        "configured": false,
                        "url": "",
                        "model": "",
                        "vision_support": "unknown",
                        "from_registry": false,
                    }),
                }
            }
        };
        let registry_binding = self
            .inspect_single_voice_slot_json(moss_ai_protocol::registry::ModelSlotKind::VoiceVision);
        let binding_mode = registry_binding
            .get("binding_mode")
            .and_then(Value::as_str)
            .unwrap_or("legacy_standalone")
            .to_owned();
        let factory = self.vision_factory();
        let ready = factory.ready();
        let resolved_target = factory.resolve_target(&settings);
        let resolved_target_json = match &resolved_target {
            EffectiveVisionTarget::Disabled => serde_json::json!({
                "kind": "disabled",
                "model": "",
                "label": "未开启",
                "reason": "disabled",
            }),
            EffectiveVisionTarget::Colab { model, .. } => serde_json::json!({
                "kind": "colab",
                "model": model,
                "label": format!("Colab T4 · {model}"),
                "reason": null,
            }),
            EffectiveVisionTarget::Local { model } => {
                let label = moss_voice::local_models::spec_of(
                    model,
                    moss_voice::local_models::ModelKind::Vision,
                )
                .map(|s| s.label.to_owned())
                .unwrap_or_else(|| model.clone());
                serde_json::json!({
                    "kind": "local",
                    "model": model,
                    "label": label,
                    "reason": null,
                })
            }
            EffectiveVisionTarget::Cloud { model, .. } => serde_json::json!({
                "kind": "cloud",
                "model": model,
                "label": model,
                "reason": null,
            }),
            EffectiveVisionTarget::DialogLlm { llm, support, .. } => serde_json::json!({
                "kind": "dialog_llm",
                "model": llm.model,
                "label": llm.model,
                "vision_support": support.as_str(),
                "reason": null,
            }),
            EffectiveVisionTarget::DialogTextOnly { model } => serde_json::json!({
                "kind": "dialog_text_only",
                "model": model,
                "label": model,
                "vision_support": "text_only",
                "reason": "dialog_text_only",
            }),
            EffectiveVisionTarget::Unconfigured { reason } => serde_json::json!({
                "kind": "unconfigured",
                "model": "",
                "label": "",
                "reason": reason,
            }),
        };
        let colab_active = vision.enabled && self.active_colab(&settings).ok().flatten().is_some();
        let colab_override = serde_json::json!({
            "active": colab_active,
            "url": if colab_active { settings.builtin_colab.url.clone() } else { String::new() },
            "model": if colab_active { settings.builtin_colab.llm_model.clone() } else { String::new() },
        });
        // n74：可选的本地视觉模型及是否已下载（下载在“本地模型”里做）
        let local_models: Vec<Value> = moss_voice::local_models::CATALOG
            .iter()
            .filter(|spec| spec.kind == moss_voice::local_models::ModelKind::Vision)
            .map(|spec| {
                serde_json::json!({
                    "id": spec.id,
                    "label": spec.label,
                    "size": spec.download_size(),
                    "installed": self.models.path_if_installed(spec.id).is_some(),
                })
            })
            .collect();
        let source_str = match resolved_source {
            VisionSource::Auto => "auto",
            VisionSource::Dedicated => "dedicated",
            VisionSource::DialogLlm => "dialog_llm",
        };
        let voice_cameras_json = serde_json::to_value(&vision.voice_cameras).unwrap_or(Value::Null);
        let (lan_status, usb_permission, last_host_frame, host_capture_count) =
            self.voice_cameras_status_fields();
        let mut settings_json = serde_json::to_value(vision).unwrap_or(Value::Null);
        if let Some(obj) = settings_json.as_object_mut() {
            obj.insert("source".to_owned(), Value::String(source_str.to_owned()));
            obj.insert("voice_cameras".to_owned(), voice_cameras_json.clone());
        }
        serde_json::json!({
            "binding_mode": binding_mode,
            "registry_binding": registry_binding,
            "settings": settings_json,
            "source": source_str,
            "resolved_target": resolved_target_json,
            "active_id": vision.active_profile,
            "active_profile": vision.active_profile,
            "profiles": profiles_json,
            "key_configured": key_configured,
            "ready": ready,
            "dialog_llm": dialog_llm,
            "colab_override": colab_override,
            "local_models": local_models,
            "local_runtime": self.local_vision.status(),
            "voice_cameras": voice_cameras_json,
            "lan_status": lan_status,
            "usb_permission": usb_permission,
            "last_host_frame": last_host_frame,
            "host_capture_count": host_capture_count,
        })
    }

    pub fn vision_save(&self, input: &Value) -> Result<Value, CenterError> {
        use moss_voice::settings::{BuiltinVision, VisionCloudProfile};
        let invalid = |reason: &str| CenterError::new("vision_invalid", 400, reason);
        if let Some(del_val) = input.get("delete_profile_id")
            && !del_val.is_null()
        {
            let del_raw = del_val
                .as_str()
                .map(str::trim)
                .ok_or_else(|| invalid("供应商配置编号须为字符串"))?;
            if !del_raw.is_empty() {
                self.ensure_slot_not_registry_bound(
                    moss_ai_protocol::registry::ModelSlotKind::VoiceVision,
                )?;
                let del_id = moss_voice::settings::validate_profile_id(del_raw)
                    .map_err(|msg| invalid(&msg))?;
                let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
                let current_settings = self.settings();
                let mut next = current_settings.builtin_vision.clone();
                let before_len = next.profiles.len();
                next.profiles.retain(|p| p.id != del_id);
                if next.profiles.len() == before_len {
                    return Err(invalid("视觉：未找到要删除的云端供应商配置"));
                }
                let mut changes =
                    super::settings::seed_legacy_default_secrets_locked(&db, &current_settings)?;
                changes.push((
                    moss_voice::settings::vision_profile_secret_name(&del_id),
                    None,
                ));
                let prev_active = current_settings.builtin_vision.active_profile.clone();
                next.sync_profiles();
                let using_cloud = next.resolved_source()
                    == moss_voice::settings::VisionSource::Dedicated
                    && next.local_model.is_empty();
                if let Some(active_id) = next.active_profile.as_deref() {
                    let next_secret = super::settings::vision_profile_secret_locked(
                        &db,
                        active_id,
                        prev_active.as_deref(),
                    )?;
                    changes.push(("voice.vision.main".into(), next_secret));
                } else {
                    changes.push(("voice.vision.main".into(), None));
                    if using_cloud {
                        next.enabled = false;
                    }
                }
                commit_secrets_then_settings(&db, &changes, || {
                    moss_voice::settings::update_voice(&self.settings_file(), |settings| {
                        settings.builtin_vision = next.clone();
                        Ok(())
                    })
                    .map_err(|_| CenterError::new("vision_save_failed", 500, "视觉配置保存失败"))
                })?;
                drop(db);
                self.camera_runtime
                    .refresh_policy_cache(&self.settings_file(), &next);
                if !next.enabled {
                    self.camera_runtime.bump_config_epoch();
                    self.camera_runtime.clear_last_capture();
                    if let Ok(guard) = self.server.lock()
                        && let Some(server) = guard.as_ref()
                    {
                        server.clear_host_camera_frame(moss_voice_server::HostCameraKind::Lan);
                        server.clear_host_camera_frame(moss_voice_server::HostCameraKind::Usb);
                    }
                }
                let next_gen = self.vision_auth_tracker.bump();
                self.invalidate_running_vision_generation(next_gen);
                self.sync_local_vision(true);
                return Ok(self.vision_status());
            }
        }

        let current_settings = self.settings();
        let had_profiles_before = !current_settings.builtin_vision.profiles.is_empty();
        let prev_active = current_settings.builtin_vision.active_profile.clone();
        let raw_settings_val = input.get("settings").cloned().unwrap_or(Value::Null);
        let has_explicit_voice_cameras = input.get("voice_cameras").is_some_and(|v| !v.is_null())
            || raw_settings_val
                .get("voice_cameras")
                .is_some_and(|v| !v.is_null());
        let mut next: BuiltinVision =
            serde_json::from_value(raw_settings_val).map_err(|_| invalid("视觉配置格式错误"))?;
        if let Some(top_vc) = input.get("voice_cameras").filter(|v| !v.is_null()) {
            next.voice_cameras = serde_json::from_value(top_vc.clone())
                .map_err(|_| invalid("语音摄像头配置格式错误"))?;
        } else if !has_explicit_voice_cameras {
            // 兼容旧版调用方未传 voice_cameras 字段：保留本机已保存的摄像头配置
            next.voice_cameras = current_settings.builtin_vision.voice_cameras.clone();
        }
        next.voice_cameras = validate_and_normalize_voice_cameras(
            next.voice_cameras,
            moss_local_camera::list_devices,
        )?;
        let settings_active_raw = next.active_profile.take();
        // 始终以本机 settings.json 已存 profiles 为基准，忽略前端 settings 对象可能夹带的旧 profiles 快照
        next.profiles = current_settings.builtin_vision.profiles.clone();
        let top_active_validated = match input.get("active_profile") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => {
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(
                        moss_voice::settings::validate_profile_id(trimmed)
                            .map_err(|msg| invalid(&msg))?,
                    )
                }
            }
            Some(_) => return Err(invalid("供应商配置编号须为字符串")),
        };
        let settings_active_validated = match settings_active_raw {
            None => None,
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(
                        moss_voice::settings::validate_profile_id(trimmed)
                            .map_err(|msg| invalid(&msg))?,
                    )
                }
            }
        };
        let explicit_active = top_active_validated.or(settings_active_validated);
        next.active_profile = explicit_active.clone().or_else(|| prev_active.clone());
        let explicit_pid = match input.get("profile_id") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => {
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(
                        moss_voice::settings::validate_profile_id(trimmed)
                            .map_err(|msg| invalid(&msg))?,
                    )
                }
            }
            Some(_) => return Err(invalid("供应商配置编号须为字符串")),
        };
        let explicit_name = match input.get("name") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.as_str()),
            Some(_) => return Err(invalid("供应商备注名称须为字符串")),
        };

        if next.source.is_none()
            && (explicit_active.is_some() || explicit_pid.is_some())
            && !next.use_dialog_llm
        {
            next.source = Some(moss_voice::settings::VisionSource::Dedicated);
        }
        let source_mode = next.resolved_source();
        let local = next.enabled
            && source_mode == moss_voice::settings::VisionSource::Dedicated
            && !next.local_model.is_empty();
        if !next.local_model.is_empty()
            && moss_voice::local_models::spec_of(
                &next.local_model,
                moss_voice::local_models::ModelKind::Vision,
            )
            .is_none()
        {
            return Err(invalid("未知的本地视觉模型"));
        }
        let is_cloud_mode = source_mode == moss_voice::settings::VisionSource::Dedicated
            && next.local_model.is_empty();
        let is_dialog_mode = source_mode == moss_voice::settings::VisionSource::DialogLlm;
        let is_auto_mode = source_mode == moss_voice::settings::VisionSource::Auto;
        // 若前端旧版或脚本显式切换到了云端/本地且未传 `source`，锁定为 `Dedicated`；切到 `use_dialog_llm` 则锁定 `DialogLlm`
        if next.source.is_none() {
            next.source = Some(source_mode);
        }

        // 若前端在来源下拉框显式切到某条已保存的云端条目且未单独传新 url/model，先从该条目加载 url/model
        if is_cloud_mode
            && explicit_pid.is_none()
            && let Some(aid) = explicit_active.as_deref()
        {
            if let Some(chosen) = next.profiles.iter().find(|p| p.id == aid) {
                if next.url.trim().is_empty()
                    || next.model.trim().is_empty()
                    || prev_active.as_deref() != Some(aid)
                {
                    next.url = chosen.url.clone();
                    next.model = chosen.model.clone();
                }
            } else if next.url.trim().is_empty() && next.model.trim().is_empty() {
                return Err(invalid("视觉：未找到指定的云端供应商配置"));
            }
        }

        if next.url.len() > 1024 || next.model.len() > 200 {
            return Err(invalid("模型名称或地址太长"));
        }
        let action = input["key"]["action"].as_str().unwrap_or("keep");
        let (registry_cloud_ep, registry_dialog_ep) =
            Self::resolve_vision_registry_and_legacy_endpoints(&self.host, &current_settings);
        let vision_registry_guard = self
            .ensure_slot_not_registry_bound(moss_ai_protocol::registry::ModelSlotKind::VoiceVision);
        let vision_bound_to_registry = vision_registry_guard.is_err();
        let writes_cloud_vision = action != "keep"
            || explicit_pid.is_some()
            || explicit_active.as_deref() != prev_active.as_deref()
            || (is_cloud_mode
                && (next.url.trim() != current_settings.builtin_vision.url.trim()
                    || next.model.trim() != current_settings.builtin_vision.model.trim()));
        if vision_bound_to_registry && writes_cloud_vision {
            vision_registry_guard?;
        }
        let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
        let mut changes =
            super::settings::seed_legacy_default_secrets_locked(&db, &current_settings)?;

        let input_url = next.url.clone();
        let target_pid = if !vision_bound_to_registry
            && is_cloud_mode
            && (!next.url.trim().is_empty()
                || !next.model.trim().is_empty()
                || explicit_pid.is_some())
        {
            let pid = match explicit_pid.clone() {
                Some(id) => id,
                None => explicit_active
                    .clone()
                    .or_else(|| prev_active.clone())
                    .unwrap_or_else(|| moss_voice::settings::DEFAULT_PROFILE_ID.to_owned()),
            };
            let name = match explicit_name {
                Some(n) => {
                    moss_voice::settings::normalize_profile_name(n).map_err(|msg| invalid(&msg))?
                }
                None => next
                    .profiles
                    .iter()
                    .find(|p| p.id == pid)
                    .map(|p| p.name.clone())
                    .unwrap_or_default(),
            };
            if !next.url.trim().is_empty() || !next.model.trim().is_empty() {
                if let Some(slot) = next.profiles.iter_mut().find(|p| p.id == pid) {
                    slot.name = name;
                    slot.url = next.url.clone();
                    slot.model = next.model.clone();
                } else {
                    if next.profiles.len() >= moss_voice::settings::MAX_CLOUD_PROFILES {
                        return Err(invalid(&format!(
                            "视觉：最多只能保存 {} 套云端供应商配置",
                            moss_voice::settings::MAX_CLOUD_PROFILES
                        )));
                    }
                    next.profiles.push(VisionCloudProfile {
                        id: pid.clone(),
                        name,
                        url: next.url.clone(),
                        model: next.model.clone(),
                    });
                }
            }
            next.active_profile = if let Some(ref aid) = explicit_active {
                if next.profiles.iter().any(|p| p.id == *aid) {
                    Some(aid.clone())
                } else {
                    return Err(invalid("视觉：未找到指定的云端供应商配置"));
                }
            } else if !had_profiles_before && !next.profiles.is_empty() {
                Some(pid.clone())
            } else {
                prev_active.clone()
            };
            Some(pid)
        } else {
            next.active_profile.clone()
        };

        next.sync_profiles();

        if next.enabled
            && next.keep_in_history
            && registry_dialog_ep.as_ready().is_some_and(|ep| {
                self.vision_probe_cache.get_key(&ep.probe_key()) == DialogVisionSupport::TextOnly
            })
        {
            return Err(invalid(
                "当前对话模型不支持看图，不能把照片留进对话上下文；请取消勾选或改用多模态对话模型",
            ));
        }

        // n74：本地视觉只要求模型已下载，不需要地址与密钥
        if local {
            if self.models.path_if_installed(&next.local_model).is_none() {
                return Err(invalid("请先在“本地模型”里下载这个视觉模型"));
            }
        } else if next.enabled && is_dialog_mode {
            let ep = match &registry_dialog_ep {
                VisionSlotEndpoint::Ready(ep) => ep,
                VisionSlotEndpoint::RegistryInvalid { reason } => {
                    return Err(invalid(&format!(
                        "当前对话大模型槽已绑定统一供应商账本，但对应供应商已失效：{reason}"
                    )));
                }
                VisionSlotEndpoint::Unbound => {
                    return Err(invalid(
                        "请先在模型设置或统一供应商账本里配好 OpenAI 兼容的对话模型与密钥，再用它看照片",
                    ));
                }
            };
            if self.vision_probe_cache.get_key(&ep.probe_key()) == DialogVisionSupport::TextOnly {
                return Err(invalid(&format!(
                    "当前对话模型（{}）不支持看图，请在上方配置专用视觉模型（本地或云端）",
                    ep.model
                )));
            }
        } else if next.enabled
            && is_cloud_mode
            && !vision_bound_to_registry
            && (next.model.trim().is_empty()
                || moss_voice_providers::vision::endpoint(&next.url).is_err())
        {
            return Err(invalid(
                "请填写有效的模型名称和 HTTPS 地址（或本地明确的 HTTP 地址）",
            ));
        } else if next.enabled
            && is_cloud_mode
            && vision_bound_to_registry
            && registry_cloud_ep.as_ready().is_none()
        {
            let detail = registry_cloud_ep
                .invalid_reason()
                .map(|r| format!("（{r}）"))
                .unwrap_or_default();
            return Err(invalid(&format!(
                "当前视觉槽已绑定统一供应商账本，但对应供应商已停用、缺少密钥或范围失配{detail}，请先在统一账本修复"
            )));
        }

        let target_url = if target_pid == next.active_profile && explicit_pid.is_none() {
            next.url.as_str()
        } else {
            input_url.as_str()
        };
        let existing_secret = if let Some(ref pid) = target_pid {
            let saved_url = current_settings
                .builtin_vision
                .profiles
                .iter()
                .find(|p| p.id == *pid)
                .map(|p| p.url.as_str())
                .or_else(|| {
                    (!current_settings.builtin_vision.url.trim().is_empty()
                        && pid == moss_voice::settings::DEFAULT_PROFILE_ID)
                        .then_some(current_settings.builtin_vision.url.as_str())
                });
            let own =
                super::settings::vision_profile_secret_locked(&db, pid, prev_active.as_deref())?;
            if !is_cloud_mode {
                own
            } else {
                let target_list_url = moss_voice::models::models_list_url(target_url);
                let url_matches = saved_url.is_some_and(|old_u| {
                    !target_list_url.is_empty()
                        && moss_voice::models::models_list_url(old_u) == target_list_url
                });
                if own.is_some() && url_matches {
                    own
                } else if !target_list_url.is_empty() {
                    self.peer_same_origin_openai_secret_locked(
                        &db,
                        &current_settings,
                        &target_list_url,
                    )?
                } else {
                    None
                }
            }
        } else {
            db.get_secret("voice.vision.main")
                .map_err(db_failure)?
                .filter(|s| !s.trim().is_empty())
        };

        let resolved_secret = match action {
            "keep" => existing_secret,
            "set" => {
                let key = input["key"]["value"].as_str().unwrap_or("");
                if key.trim().is_empty() || key.len() > 8192 {
                    return Err(invalid("视觉模型密钥不能空或超过 8192 字节"));
                }
                Some(key.to_owned())
            }
            "clear" => None,
            _ => return Err(invalid("密钥操作只能保留、更新或清除")),
        };
        let active_secret = if next.active_profile == target_pid {
            resolved_secret.clone()
        } else if let Some(aid) = next.active_profile.as_deref() {
            super::settings::vision_profile_secret_locked(&db, aid, prev_active.as_deref())?
        } else {
            None
        };
        if next.enabled && is_cloud_mode && !vision_bound_to_registry && active_secret.is_none() {
            return Err(invalid("启用视觉前必须保存对应模型密钥"));
        }
        if next.enabled && is_auto_mode {
            let effective_cloud_ep = if vision_bound_to_registry {
                registry_cloud_ep.clone()
            } else if !next.model.trim().is_empty()
                && active_secret.is_some()
                && moss_voice_providers::vision::endpoint(&next.url).is_ok()
            {
                VisionSlotEndpoint::Ready(ResolvedVisionEndpoint {
                    url: next.url.clone(),
                    model: next.model.clone(),
                    api_key: active_secret.clone(),
                    is_loopback: reqwest::Url::parse(&next.url)
                        .ok()
                        .and_then(|u| u.host_str().map(moss_ai_protocol::ssrf::is_loopback_host))
                        .unwrap_or(false),
                    origin_kind: "legacy:vision".into(),
                    binding_scope: "legacy".into(),
                    key_revision: 0,
                    is_registry: false,
                })
            } else {
                VisionSlotEndpoint::Unbound
            };
            let target = resolve_target_from_endpoints(
                &next,
                None,
                |id| self.models.path_if_installed(id).is_some(),
                self.first_installed_local_vision_id(),
                &effective_cloud_ep,
                &registry_dialog_ep,
                &self.vision_probe_cache,
            );
            match target {
                EffectiveVisionTarget::Local { .. }
                | EffectiveVisionTarget::Cloud { .. }
                | EffectiveVisionTarget::DialogLlm { .. }
                | EffectiveVisionTarget::Colab { .. } => {}
                EffectiveVisionTarget::DialogTextOnly { model } => {
                    return Err(invalid(&format!(
                        "当前对话模型（{model}）不支持看图，请在上方配置专用视觉模型（本地或云端）"
                    )));
                }
                EffectiveVisionTarget::Unconfigured {
                    reason: "local_not_installed",
                } => {
                    return Err(invalid("请先在“本地模型”里下载这个视觉模型"));
                }
                EffectiveVisionTarget::Unconfigured {
                    reason: "registry_vision_invalid",
                } => {
                    let detail = registry_cloud_ep
                        .invalid_reason()
                        .map(|r| format!("（{r}）"))
                        .unwrap_or_default();
                    return Err(invalid(&format!(
                        "当前视觉槽已绑定统一供应商账本，但对应供应商已失效{detail}；已拒绝静默回退到对话模型，请先在统一账本修复"
                    )));
                }
                EffectiveVisionTarget::Unconfigured {
                    reason: "registry_dialog_invalid",
                } => {
                    let detail = registry_dialog_ep
                        .invalid_reason()
                        .map(|r| format!("（{r}）"))
                        .unwrap_or_default();
                    return Err(invalid(&format!(
                        "当前对话大模型槽已绑定统一供应商账本，但对应供应商已失效{detail}，请先在统一账本修复"
                    )));
                }
                EffectiveVisionTarget::Disabled | EffectiveVisionTarget::Unconfigured { .. } => {
                    return Err(invalid(
                        "自动模式尚未找到可用的视觉模型：请先配好支持看图的对话大模型，或在上方配置本地 / 云端专用视觉模型",
                    ));
                }
            }
        }
        if !vision_bound_to_registry {
            if let Some(ref pid) = target_pid
                && (is_cloud_mode || action != "keep")
            {
                changes.push((
                    moss_voice::settings::vision_profile_secret_name(pid),
                    resolved_secret,
                ));
            }
            if is_cloud_mode || action != "keep" {
                changes.push(("voice.vision.main".to_owned(), active_secret));
            }
        }
        commit_secrets_then_settings(&db, &changes, || {
            moss_voice::settings::update_voice(&self.settings_file(), |settings| {
                settings.builtin_vision = next.clone();
                Ok(())
            })
            .map_err(|_| CenterError::new("vision_save_failed", 500, "视觉配置保存失败"))
        })?;
        drop(db);
        // 刷新内存策略缓存，并在任意视觉总开关或摄像头授权变更时推进 config_epoch、清除陈旧主机展示帧与摘要
        self.camera_runtime
            .refresh_policy_cache(&self.settings_file(), &next);
        let prev_vc = &current_settings.builtin_vision.voice_cameras;
        let prev_enabled = current_settings.builtin_vision.enabled;
        let tool_disabled = self
            .host
            .api_service
            .tool_disabled(moss_voice_server::CAMERA_LOOK_TOOL_NAME);
        let auth_changed = next.enabled != prev_enabled
            || next.voice_cameras.lan_enabled != prev_vc.lan_enabled
            || next.voice_cameras.usb_enabled != prev_vc.usb_enabled
            || next.voice_cameras.usb_device_id != prev_vc.usb_device_id
            || next.voice_cameras.allowed_devices != prev_vc.allowed_devices;
        if auth_changed || next.voice_cameras != *prev_vc {
            self.camera_runtime.bump_config_epoch();
        }
        if let Ok(guard) = self.server.lock()
            && let Some(server) = guard.as_ref()
        {
            if !next.enabled
                || tool_disabled
                || !next.voice_cameras.lan_enabled
                || next.voice_cameras.allowed_devices != prev_vc.allowed_devices
            {
                server.clear_host_camera_frame(moss_voice_server::HostCameraKind::Lan);
            }
            if !next.enabled
                || tool_disabled
                || !next.voice_cameras.usb_enabled
                || next.voice_cameras.usb_device_id != prev_vc.usb_device_id
                || next.voice_cameras.allowed_devices != prev_vc.allowed_devices
            {
                server.clear_host_camera_frame(moss_voice_server::HostCameraKind::Usb);
            }
        }
        if !next.enabled || tool_disabled || auth_changed {
            self.camera_runtime.clear_last_capture();
        }
        let next_gen = self.vision_auth_tracker.bump();
        self.invalidate_running_vision_generation(next_gen);
        self.sync_local_vision(true);
        Ok(self.vision_status())
    }

    /// 按当前设置配置本地视觉模型：选了已下载的本地模型（或自动模式命中本地视觉）就记下启动方式
    /// （`preload` 时后台加载），否则停掉推理进程。服务启动 / 停止、保存视觉设置、下载/删除模型后调用。
    pub(super) fn sync_local_vision(&self, preload: bool) {
        let settings = self.settings();
        let factory = self.vision_factory();
        let launch = match factory.resolve_target(&settings) {
            EffectiveVisionTarget::Local { model } => {
                self.models
                    .path_if_installed(&model)
                    .map(|dir| LocalVisionLaunch {
                        root: self.models.root_for(&model).to_path_buf(),
                        model,
                        dir,
                        mirror: settings.builtin_local.mirror,
                    })
            }
            _ => None,
        };
        self.local_vision.configure(launch);
        if preload && self.running() {
            self.local_vision.preload();
        }
    }

    /// A button press uses only an in-memory synthetic 8x8 image.
    /// It does not access a device or a computer camera.
    /// When `input` is `Some`, tests the unsaved draft in memory without mutating
    /// `settings.json` or `app_secrets`; local-model drafts run through `LocalVision`
    /// so at most one local vision server is resident and a subsequent save reuses it.
    pub fn vision_test(&self, input: Option<&Value>) -> Result<Value, CenterError> {
        if let Some(draft) = input.filter(|v| !v.is_null()) {
            return self.vision_test_draft(draft);
        }
        use moss_voice_server::vision::VisionFactory;
        self.sync_local_vision(false);
        let factory = self.vision_factory();
        let settings = self.settings();
        let target = factory.resolve_target(&settings);
        if matches!(target, EffectiveVisionTarget::Local { .. }) {
            // 点测试时等本地模型加载完再测；加载失败直接说原因
            self.local_vision
                .ensure()
                .map_err(|error| CenterError::new("vision_local_failed", 502, error))?;
        }
        // 已缓存为纯文本对话模型时，用户主动点击「测试」允许重新发 8x8 探针复核
        if let EffectiveVisionTarget::DialogTextOnly { .. } = &target {
            let (_, dialog_ep) =
                Self::resolve_vision_registry_and_legacy_endpoints(&self.host, &settings);
            if let Some(ep) = dialog_ep.as_ready() {
                self.vision_probe_cache
                    .set_key(&ep.probe_key(), DialogVisionSupport::Unknown);
            }
        }
        let missing = match &target {
            EffectiveVisionTarget::Unconfigured {
                reason: "registry_vision_invalid",
            } => {
                "当前视觉槽已绑定统一供应商账本，但对应供应商已停用、缺少密钥或范围失配，请先在统一账本修复"
            }
            EffectiveVisionTarget::Unconfigured {
                reason: "registry_dialog_invalid",
            } => "当前对话大模型槽已绑定统一供应商账本，但对应供应商已失效，请先在统一账本修复",
            _ => match settings.builtin_vision.resolved_source() {
                moss_voice::settings::VisionSource::DialogLlm => {
                    "请先启用视觉，并在模型设置里配好支持看图的对话模型与密钥"
                }
                moss_voice::settings::VisionSource::Auto => {
                    "请先启用视觉，并配好专用视觉模型或支持看图的对话大模型"
                }
                moss_voice::settings::VisionSource::Dedicated => "请先启用并保存视觉模型与密钥",
            },
        };
        let session = factory
            .open()
            .ok_or_else(|| CenterError::new("vision_disabled", 409, missing))?;
        let dialog_model_name = match &target {
            EffectiveVisionTarget::DialogLlm { llm, .. } => Some(llm.model.as_str()),
            EffectiveVisionTarget::DialogTextOnly { model } => Some(model.as_str()),
            _ => None,
        };
        let (elapsed_ms, preview) =
            Self::run_synthetic_vision_test(session.provider.as_ref(), dialog_model_name)?;
        if !factory.still_current(session.generation) {
            return Err(CenterError::new(
                "vision_settings_changed",
                409,
                "测试中配置发生变化，请重试",
            ));
        }
        if settings.builtin_vision.enabled
            && settings.builtin_vision.keep_in_history
            && dialog_model_name.is_none()
            && !matches!(target, EffectiveVisionTarget::Colab { .. })
        {
            self.probe_dialog_llm_for_keep_in_history(&settings)?;
        }
        Ok(serde_json::json!({
            "ok": true, "elapsed_ms": elapsed_ms, "preview": preview,
        }))
    }

    /// 专用本地/云端视觉且勾选「把照片留进对话上下文」时，在测试按钮里顺手用 8×8 合成图探测一次对话模型，
    /// 明确不支持图片时立即拦截提示；网络抖动等瞬态错误不阻断专用视觉测试（留待运行时再探）。
    fn probe_dialog_llm_for_keep_in_history(
        &self,
        settings: &moss_voice::settings::VoiceSettings,
    ) -> Result<(), CenterError> {
        let (_, dialog_ep) =
            Self::resolve_vision_registry_and_legacy_endpoints(&self.host, settings);
        let Some(ep) = dialog_ep.as_ready() else {
            return Ok(());
        };
        let probe_key = ep.probe_key();
        match self.vision_probe_cache.get_key(&probe_key) {
            DialogVisionSupport::Supports => return Ok(()),
            DialogVisionSupport::TextOnly => {
                return Err(CenterError::new(
                    "vision_model_unsupported_image",
                    400,
                    format!(
                        "当前对话模型（{}）不支持看图，不能把照片留进对话上下文；请取消勾选或改用多模态对话模型",
                        ep.model
                    ),
                ));
            }
            DialogVisionSupport::Unknown => {}
        }
        let Ok(inner) = moss_voice_providers::vision::OpenAiVision::new_optional_loopback_key(
            &ep.url,
            &ep.model,
            ep.api_key.as_deref(),
        ) else {
            return Ok(());
        };
        let provider = ProbingVisionProvider {
            inner,
            probe_key,
            probe_cache: self.vision_probe_cache.clone(),
        };
        if let Err(err) = Self::run_synthetic_vision_test(&provider, Some(&ep.model))
            && err.code == "vision_model_unsupported_image"
        {
            return Err(CenterError::new(
                &err.code,
                400,
                format!(
                    "当前对话模型（{}）不支持看图，不能把照片留进对话上下文；请取消勾选或改用多模态对话模型",
                    ep.model
                ),
            ));
        }
        Ok(())
    }

    fn run_synthetic_vision_test(
        provider: &dyn moss_voice_providers::vision::VisionProvider,
        dialog_model_name: Option<&str>,
    ) -> Result<(u128, String), CenterError> {
        let mut output = std::io::Cursor::new(Vec::new());
        // 32×32 满足主流多模态模型最小宽高限制（避免 8×8 被平台按最小尺寸拒收）
        image::DynamicImage::new_rgb8(32, 32)
            .write_to(&mut output, image::ImageFormat::Png)
            .map_err(|_| internal("生成内存测试图片失败"))?;
        let png = output.into_inner();
        let started = std::time::Instant::now();
        let text =
            crate::block_on(provider.explain("请仅用一句话描述此测试图像。", "image/png", &png))
                .map_err(|error| synthetic_vision_error(error, dialog_model_name))?;
        Ok((
            started.elapsed().as_millis(),
            text.chars().take(160).collect::<String>(),
        ))
    }

    fn vision_test_draft(&self, input: &Value) -> Result<Value, CenterError> {
        use moss_voice::settings::BuiltinVision;
        let invalid = |reason: &str| CenterError::new("vision_invalid", 400, reason);
        if !input.is_object() {
            return Err(invalid("视觉配置格式错误"));
        }
        let current_settings = self.settings();
        let prev_active = current_settings.builtin_vision.active_profile.clone();
        let settings_val = input.get("settings").cloned().unwrap_or(Value::Null);
        let mut draft: BuiltinVision =
            serde_json::from_value(settings_val).map_err(|_| invalid("视觉配置格式错误"))?;
        let settings_active_raw = draft.active_profile.take();
        let validate_opt_id = |val: Option<&Value>| -> Result<Option<String>, CenterError> {
            match val {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => {
                    let trimmed = s.trim();
                    if trimmed.is_empty() {
                        Ok(None)
                    } else {
                        moss_voice::settings::validate_profile_id(trimmed)
                            .map(Some)
                            .map_err(|msg| invalid(&msg))
                    }
                }
                Some(_) => Err(invalid("供应商配置编号须为字符串")),
            }
        };
        let top_active = validate_opt_id(input.get("active_profile"))?;
        let settings_active = match settings_active_raw {
            None => None,
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(
                        moss_voice::settings::validate_profile_id(trimmed)
                            .map_err(|msg| invalid(&msg))?,
                    )
                }
            }
        };
        let explicit_active = top_active.or(settings_active);
        let explicit_pid = validate_opt_id(input.get("profile_id"))?;
        match input.get("name") {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) => {
                moss_voice::settings::normalize_profile_name(s).map_err(|msg| invalid(&msg))?;
            }
            Some(_) => return Err(invalid("供应商备注名称须为字符串")),
        }
        if !draft.local_model.is_empty()
            && moss_voice::local_models::spec_of(
                &draft.local_model,
                moss_voice::local_models::ModelKind::Vision,
            )
            .is_none()
        {
            return Err(invalid("未知的本地视觉模型"));
        }
        if draft.url.len() > 1024 || draft.model.len() > 200 {
            return Err(invalid("模型名称或地址太长"));
        }

        if draft.source.is_none()
            && (explicit_active.is_some() || explicit_pid.is_some())
            && !draft.use_dialog_llm
        {
            draft.source = Some(moss_voice::settings::VisionSource::Dedicated);
        }
        let draft_source = draft.resolved_source();
        let test_local_model = |model_id: &str| -> Result<Value, CenterError> {
            let Some(dir) = self.models.path_if_installed(model_id) else {
                return Err(invalid("请先在“本地模型”里下载这个视觉模型"));
            };
            let draft_launch = LocalVisionLaunch {
                root: self.models.root_for(model_id).to_path_buf(),
                model: model_id.to_owned(),
                dir,
                mirror: current_settings.builtin_local.mirror.clone(),
            };
            let url = self
                .local_vision
                .ensure_draft(&draft_launch)
                .map_err(|error| {
                    if self.running() {
                        self.local_vision.preload();
                    }
                    CenterError::new("vision_local_failed", 502, error)
                })?;
            let provider = moss_voice_providers::vision::OpenAiVision::new(
                &url,
                moss_voice::local_vision::LOCAL_VISION_MODEL_NAME,
                "local",
            )
            .map_err(|_| internal("初始化本地视觉请求失败"))?;
            match Self::run_synthetic_vision_test(&provider, None) {
                Ok((elapsed_ms, preview)) => {
                    if draft.enabled
                        && draft.keep_in_history
                        && let Err(err) =
                            self.probe_dialog_llm_for_keep_in_history(&current_settings)
                    {
                        self.local_vision.evict_unconfigured_draft(&draft_launch);
                        if self.running() {
                            self.local_vision.preload();
                        }
                        return Err(err);
                    }
                    Ok(serde_json::json!({
                        "ok": true, "elapsed_ms": elapsed_ms, "preview": preview,
                    }))
                }
                Err(err) => {
                    self.local_vision.evict_unconfigured_draft(&draft_launch);
                    if self.running() {
                        self.local_vision.preload();
                    }
                    Err(err)
                }
            }
        };

        let test_dialog_llm = || -> Result<Value, CenterError> {
            let (_, dialog_ep) =
                Self::resolve_vision_registry_and_legacy_endpoints(&self.host, &current_settings);
            let ep = match &dialog_ep {
                VisionSlotEndpoint::Ready(ep) => ep,
                VisionSlotEndpoint::RegistryInvalid { reason } => {
                    return Err(invalid(&format!(
                        "当前对话大模型槽已绑定统一供应商账本，但对应供应商已失效：{reason}"
                    )));
                }
                VisionSlotEndpoint::Unbound => {
                    return Err(invalid(
                        "请先在模型设置或统一供应商账本里配好 OpenAI 兼容的对话模型与密钥，再用它看照片",
                    ));
                }
            };
            let inner = moss_voice_providers::vision::OpenAiVision::new_optional_loopback_key(
                &ep.url,
                &ep.model,
                ep.api_key.as_deref(),
            )
            .map_err(|_| invalid("对话大模型地址、模型名或密钥格式无效"))?;
            let provider = ProbingVisionProvider {
                inner,
                probe_key: ep.probe_key(),
                probe_cache: self.vision_probe_cache.clone(),
            };
            let (elapsed_ms, preview) =
                Self::run_synthetic_vision_test(&provider, Some(&ep.model))?;
            Ok(serde_json::json!({
                "ok": true, "elapsed_ms": elapsed_ms, "preview": preview,
            }))
        };

        let test_registry_cloud_vision =
            |ep: &ResolvedVisionEndpoint| -> Result<Value, CenterError> {
                let provider =
                    moss_voice_providers::vision::OpenAiVision::new_optional_loopback_key(
                        &ep.url,
                        &ep.model,
                        ep.api_key.as_deref(),
                    )
                    .map_err(|_| invalid("视觉模型地址、名称或密钥格式无效"))?;
                let (elapsed_ms, preview) = Self::run_synthetic_vision_test(&provider, None)?;
                if draft.enabled && draft.keep_in_history {
                    self.probe_dialog_llm_for_keep_in_history(&current_settings)?;
                }
                Ok(serde_json::json!({
                    "ok": true, "elapsed_ms": elapsed_ms, "preview": preview,
                }))
            };

        if draft_source == moss_voice::settings::VisionSource::Dedicated
            && !draft.local_model.is_empty()
        {
            return test_local_model(&draft.local_model);
        }

        if draft_source == moss_voice::settings::VisionSource::DialogLlm {
            return test_dialog_llm();
        }

        let (registry_cloud_ep, _) =
            Self::resolve_vision_registry_and_legacy_endpoints(&self.host, &current_settings);
        if draft_source == moss_voice::settings::VisionSource::Auto {
            if !draft.local_model.is_empty() {
                return test_local_model(&draft.local_model);
            }
            if let Some(installed_local) = self.first_installed_local_vision_id() {
                return test_local_model(&installed_local);
            }
            match &registry_cloud_ep {
                VisionSlotEndpoint::RegistryInvalid { reason } => {
                    return Err(invalid(&format!(
                        "当前视觉槽已绑定统一供应商账本，但对应供应商已失效（{reason}）；已拒绝静默回退到对话模型，请先在统一账本修复"
                    )));
                }
                VisionSlotEndpoint::Ready(ep) if ep.is_registry => {
                    return test_registry_cloud_vision(ep);
                }
                _ => {}
            }
            if draft.url.trim().is_empty() && draft.model.trim().is_empty() {
                draft.url = current_settings.builtin_vision.url.clone();
                draft.model = current_settings.builtin_vision.model.clone();
            }
            let has_usable_saved_cloud = !draft.url.trim().is_empty()
                && !draft.model.trim().is_empty()
                && moss_voice_providers::vision::endpoint(&draft.url).is_ok()
                && {
                    let act = input["key"]["action"].as_str().unwrap_or("keep");
                    if act == "set" {
                        !input["key"]["value"]
                            .as_str()
                            .unwrap_or("")
                            .trim()
                            .is_empty()
                    } else if act == "clear" {
                        false
                    } else {
                        self.host.db.lock().ok().is_some_and(|db| {
                            let active_vis = prev_active.as_deref();
                            match active_vis {
                                Some(pid) => super::settings::vision_profile_secret_locked(
                                    &db, pid, active_vis,
                                )
                                .ok()
                                .flatten()
                                .is_some(),
                                None => db
                                    .get_secret("voice.vision.main")
                                    .ok()
                                    .flatten()
                                    .is_some_and(|s| !s.trim().is_empty()),
                            }
                        })
                    }
                };
            if !has_usable_saved_cloud {
                return test_dialog_llm();
            }
        } else {
            // Dedicated 云端草稿测试：若已绑定统一账本，按账本执行或 fail-closed，不绕过读旧密钥。
            match &registry_cloud_ep {
                VisionSlotEndpoint::RegistryInvalid { reason } => {
                    return Err(invalid(&format!(
                        "当前视觉槽已绑定统一供应商账本，但对应供应商已失效：{reason}"
                    )));
                }
                VisionSlotEndpoint::Ready(ep) if ep.is_registry => {
                    return test_registry_cloud_vision(ep);
                }
                _ => {}
            }
        }

        if explicit_pid.is_none()
            && let Some(aid) = explicit_active.as_deref()
        {
            if let Some(chosen) = current_settings
                .builtin_vision
                .profiles
                .iter()
                .find(|p| p.id == aid)
            {
                if draft.url.trim().is_empty()
                    || draft.model.trim().is_empty()
                    || prev_active.as_deref() != Some(aid)
                {
                    draft.url = chosen.url.clone();
                    draft.model = chosen.model.clone();
                }
            } else if draft.url.trim().is_empty() && draft.model.trim().is_empty() {
                return Err(invalid("视觉：未找到指定的云端供应商配置"));
            }
        }
        let target_pid = explicit_pid
            .clone()
            .or_else(|| explicit_active.clone())
            .or_else(|| prev_active.clone())
            .or_else(|| {
                (!draft.url.trim().is_empty() || !draft.model.trim().is_empty())
                    .then(|| moss_voice::settings::DEFAULT_PROFILE_ID.to_owned())
            });
        if let Some(ref pid) = target_pid
            && !current_settings
                .builtin_vision
                .profiles
                .iter()
                .any(|p| p.id == *pid)
            && current_settings.builtin_vision.profiles.len()
                >= moss_voice::settings::MAX_CLOUD_PROFILES
        {
            return Err(invalid(&format!(
                "视觉：最多只能保存 {} 套云端供应商配置",
                moss_voice::settings::MAX_CLOUD_PROFILES
            )));
        }
        if let Some(ref aid) = explicit_active
            && Some(aid) != target_pid.as_ref()
        {
            return Err(invalid("草稿测试的供应商编号与待启用供应商不一致"));
        }
        if draft.model.trim().is_empty()
            || moss_voice_providers::vision::endpoint(&draft.url).is_err()
        {
            return Err(invalid(
                "请填写有效的模型名称和 HTTPS 地址（或本地明确的 HTTP 地址）",
            ));
        }
        let action = input["key"]["action"].as_str().unwrap_or("keep");
        let resolved_secret = match action {
            "set" => {
                let key = input["key"]["value"].as_str().unwrap_or("");
                if key.trim().is_empty() || key.len() > 8192 {
                    return Err(invalid("视觉模型密钥不能空或超过 8192 字节"));
                }
                Some(key.to_owned())
            }
            "clear" => None,
            "keep" => {
                let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
                if let Some(ref pid) = target_pid {
                    let saved_url = current_settings
                        .builtin_vision
                        .profiles
                        .iter()
                        .find(|p| p.id == *pid)
                        .map(|p| p.url.as_str())
                        .or_else(|| {
                            (!current_settings.builtin_vision.url.trim().is_empty()
                                && pid == moss_voice::settings::DEFAULT_PROFILE_ID)
                                .then_some(current_settings.builtin_vision.url.as_str())
                        });
                    let own = super::settings::vision_profile_secret_locked(
                        &db,
                        pid,
                        prev_active.as_deref(),
                    )?;
                    let target_list_url = moss_voice::models::models_list_url(&draft.url);
                    let url_matches = saved_url.is_some_and(|old_u| {
                        !target_list_url.is_empty()
                            && moss_voice::models::models_list_url(old_u) == target_list_url
                    });
                    if own.is_some() && url_matches {
                        own
                    } else if !target_list_url.is_empty() {
                        self.peer_same_origin_openai_secret_locked(
                            &db,
                            &current_settings,
                            &target_list_url,
                        )?
                    } else {
                        None
                    }
                } else {
                    db.get_secret("voice.vision.main")
                        .map_err(db_failure)?
                        .filter(|s| !s.trim().is_empty())
                }
            }
            _ => return Err(invalid("密钥操作只能保留、更新或清除")),
        };
        let Some(secret) = resolved_secret else {
            return Err(invalid("请填写视觉模型 API 密钥"));
        };
        let provider =
            moss_voice_providers::vision::OpenAiVision::new(&draft.url, &draft.model, &secret)
                .map_err(|_| invalid("视觉模型地址、名称或密钥格式无效"))?;
        let (elapsed_ms, preview) = Self::run_synthetic_vision_test(&provider, None)?;
        if draft.enabled && draft.keep_in_history {
            self.probe_dialog_llm_for_keep_in_history(&current_settings)?;
        }
        Ok(serde_json::json!({
            "ok": true, "elapsed_ms": elapsed_ms, "preview": preview,
        }))
    }
}

fn synthetic_vision_error(
    error: moss_voice_providers::vision::VisionFailure,
    dialog_model_name: Option<&str>,
) -> CenterError {
    use moss_voice_providers::vision::{VisionFailure, VisionFinishReason};
    match error {
        VisionFailure::UnsupportedImage => {
            let msg = match dialog_model_name {
                Some(model) if !model.trim().is_empty() => format!(
                    "当前对话模型（{model}）不支持看图，请在上方配置专用视觉模型（本地或云端）"
                ),
                _ => "当前所选模型不支持看图，请改用支持视觉的多模态模型".to_owned(),
            };
            CenterError::new(error.code(), 400, msg)
        }
        VisionFailure::Malformed(detail) => {
            let msg = if detail.finish_reason == VisionFinishReason::ContentFilter {
                "视觉模型触发内容审核未返回描述，请更换测试或视觉模型"
            } else if detail.has_reasoning && detail.finish_reason == VisionFinishReason::Length {
                "视觉模型思考内容过长导致正文为空，请换非思考视觉模型或关闭思考模式"
            } else if detail.finish_reason == VisionFinishReason::Length {
                "视觉模型输出长度不足导致正文为空，请更换响应更简洁的视觉模型"
            } else if detail.has_reasoning {
                "视觉模型只返回了思考内容、未返回正文，请关闭思考模式或换多模态视觉模型"
            } else {
                "视觉模型返回格式异常（未提取到有效文本），请核对模型是否支持看图与接口格式"
            };
            CenterError::new(error.code(), 502, msg)
        }
        _ => CenterError::new(
            error.code(),
            502,
            "视觉模型连接或返回内容异常，请核对模型和密钥",
        ),
    }
}

#[cfg(test)]
mod vision_credentials_tests {
    use super::vision_credentials;
    use moss_voice::models::ProviderKind;
    use moss_voice::settings::{BuiltinProvider, BuiltinVision};

    fn provider(kind: ProviderKind) -> BuiltinProvider {
        BuiltinProvider {
            kind,
            url: "https://llm.example.test/v1".into(),
            model: "main-model".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        }
    }

    #[test]
    fn independent_vision_needs_its_own_key() {
        let setting = BuiltinVision {
            enabled: true,
            url: "https://vision.example.test/v1".into(),
            model: "vl-1".into(),
            use_dialog_llm: false,
            keep_in_history: false,
            local_model: String::new(),
            ..BuiltinVision::default()
        };
        assert!(
            vision_credentials(&setting, None, None, Some("llm-key")).is_none(),
            "独立的视觉模型没有密钥就不能用"
        );
        assert_eq!(
            vision_credentials(&setting, None, Some("vision-key"), Some("llm-key")),
            Some((
                "https://vision.example.test/v1".into(),
                "vl-1".into(),
                "vision-key".into()
            ))
        );
    }

    #[test]
    fn dialog_llm_mode_uses_the_conversation_model_and_key() {
        let setting = BuiltinVision {
            enabled: true,
            url: String::new(),
            model: String::new(),
            use_dialog_llm: true,
            keep_in_history: false,
            local_model: String::new(),
            ..BuiltinVision::default()
        };
        let openai = provider(ProviderKind::Openai);
        assert_eq!(
            vision_credentials(&setting, Some(&openai), Some("vision-key"), Some("llm-key")),
            Some((
                "https://llm.example.test/v1".into(),
                "main-model".into(),
                "llm-key".into()
            )),
            "多模态模式用对话模型的地址 / 模型名 / 密钥，视觉专用密钥与地址都不参与"
        );
        assert!(
            vision_credentials(&setting, Some(&openai), Some("vision-key"), None).is_none(),
            "对话模型没有密钥就不能用"
        );
        assert!(
            vision_credentials(&setting, None, Some("vision-key"), Some("llm-key")).is_none(),
            "没有配置对话模型就不能用"
        );
    }

    #[test]
    fn dialog_llm_mode_refuses_non_openai_and_disabled() {
        let mut setting = BuiltinVision {
            enabled: true,
            url: String::new(),
            model: String::new(),
            use_dialog_llm: true,
            keep_in_history: false,
            local_model: String::new(),
            ..BuiltinVision::default()
        };
        let doubao = provider(ProviderKind::Doubao);
        assert!(
            vision_credentials(&setting, Some(&doubao), None, Some("llm-key")).is_none(),
            "非 OpenAI 兼容的对话模型不能看图"
        );
        setting.enabled = false;
        let openai = provider(ProviderKind::Openai);
        assert!(
            vision_credentials(&setting, Some(&openai), Some("k"), Some("k")).is_none(),
            "总开关关着就不提供"
        );
    }

    #[test]
    fn stop_for_model_delete_only_waits_for_matching_vision_model() {
        use super::{LocalVision, LocalVisionLaunch};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
            mpsc,
        };
        use std::time::{Duration, Instant};

        let vision = Arc::new(LocalVision::default());
        let cancel_2b = Arc::new(AtomicBool::new(false));
        {
            let mut state = vision.lock();
            state.starting = Some((
                LocalVisionLaunch {
                    model: "qwen3_vl_2b".into(),
                    dir: Default::default(),
                    root: Default::default(),
                    mirror: None,
                },
                cancel_2b.clone(),
            ));
        }

        let (locked_tx, locked_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let holder_vision = vision.clone();
        let holder = std::thread::spawn(move || {
            let _guard = holder_vision.start_lock.lock().unwrap();
            locked_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        });
        locked_rx.recv().unwrap();

        // 1. 删除无关视觉模型 qwen3_vl_4b：在 start_lock 仍被 qwen3_vl_2b 占用时立即返回，不取消 2b
        let unrelated_vision = vision.clone();
        let (done_tx, done_rx) = mpsc::channel();
        std::thread::spawn(move || {
            unrelated_vision.stop_for_model_delete("qwen3_vl_4b");
            let _ = done_tx.send(());
        });
        done_rx
            .recv_timeout(Duration::from_millis(200))
            .expect("删除无关视觉模型不应等待正在启动的另一视觉模型释放 start_lock");
        assert!(
            !cancel_2b.load(Ordering::SeqCst),
            "删除无关视觉模型不得误取消正在启动的模型"
        );

        // 2. 删除正在启动的 qwen3_vl_2b：置取消标记并等待 start_lock 释放后才返回
        let target_vision = vision.clone();
        let (target_done_tx, target_done_rx) = mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let started = Instant::now();
            target_vision.stop_for_model_delete("qwen3_vl_2b");
            target_done_tx.send(started.elapsed()).unwrap();
        });
        let deadline = Instant::now() + Duration::from_secs(1);
        while !cancel_2b.load(Ordering::SeqCst) {
            assert!(Instant::now() < deadline, "等待取消标记超时");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            target_done_rx
                .recv_timeout(Duration::from_millis(30))
                .is_err(),
            "目标视觉模型删除在 start_lock 释放前必须保持等待"
        );
        release_tx.send(()).unwrap();
        target_done_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("start_lock 释放后目标模型删除应立即完成");
        holder.join().unwrap();
        waiter.join().unwrap();
    }

    #[test]
    fn vision_draft_test_runs_in_memory_without_overwriting_saved_config() {
        use std::io::{Read, Write};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_server = stop.clone();
        let server_thread = std::thread::spawn(move || {
            while !stop_server.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ =
                            stream.set_read_timeout(Some(std::time::Duration::from_millis(500)));
                        let mut buf = Vec::new();
                        let mut chunk = [0u8; 4096];
                        loop {
                            match stream.read(&mut chunk) {
                                Ok(0) => break,
                                Ok(n) => {
                                    buf.extend_from_slice(&chunk[..n]);
                                    if let Some(hdr_end) =
                                        buf.windows(4).position(|w| w == b"\r\n\r\n")
                                    {
                                        let hdr = String::from_utf8_lossy(&buf[..hdr_end]);
                                        let clen = hdr
                                            .lines()
                                            .find_map(|line| {
                                                let (k, v) = line.split_once(':')?;
                                                k.eq_ignore_ascii_case("content-length")
                                                    .then(|| v.trim().parse::<usize>().ok())
                                                    .flatten()
                                            })
                                            .unwrap_or(0);
                                        if buf.len() >= hdr_end + 4 + clen {
                                            break;
                                        }
                                    }
                                }
                                Err(ref e)
                                    if e.kind() == std::io::ErrorKind::WouldBlock
                                        || e.kind() == std::io::ErrorKind::TimedOut =>
                                {
                                    break;
                                }
                                Err(_) => break,
                            }
                        }
                        let req_text = String::from_utf8_lossy(&buf);
                        let lower = req_text.to_ascii_lowercase();
                        let authorized = lower.contains("authorization: bearer sk-saved-a")
                            || lower.contains("authorization: bearer sk-new-good");
                        if authorized {
                            let body =
                                r#"{"choices":[{"message":{"content":"8x8内存测试图描述正常"}}]}"#;
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(resp.as_bytes());
                        } else {
                            let body = r#"{"error":{"message":"invalid api key"}}"#;
                            let resp = format!(
                                "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(resp.as_bytes());
                        }
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = super::super::init(Some(Arc::clone(&host))).0.unwrap();
        let base_url = format!("http://{addr}/v1");

        // 1. 保存一套可用的主力视觉配置，无参测试走已落盘配置通过
        builtin
            .vision_save(&serde_json::json!({
                "profile_id": "default",
                "active_profile": "default",
                "name": "主力视觉",
                "settings": {
                    "enabled": true,
                    "use_dialog_llm": false,
                    "local_model": "",
                    "keep_in_history": false,
                    "url": base_url,
                    "model": "vl-saved"
                },
                "key": { "action": "set", "value": "sk-saved-a" }
            }))
            .unwrap();
        let ok_saved = builtin.vision_test(None).unwrap();
        assert_eq!(ok_saved["ok"], true);
        assert_eq!(ok_saved["preview"], "8x8内存测试图描述正常");

        // 2. 草稿填错密钥测试失败：不改 settings.json，也不覆盖 app_secrets 里的原密钥
        let bad_err = builtin
            .vision_test(Some(&serde_json::json!({
                "profile_id": "default",
                "active_profile": "default",
                "settings": {
                    "enabled": true,
                    "use_dialog_llm": false,
                    "local_model": "",
                    "keep_in_history": true,
                    "url": base_url,
                    "model": "vl-broken-draft"
                },
                "key": { "action": "set", "value": "sk-wrong-draft" }
            })))
            .unwrap_err();
        assert_eq!(bad_err.code, "vision_model_auth_failed");
        assert_eq!(bad_err.status, 502);
        let st_after_bad = builtin.vision_status();
        assert_eq!(st_after_bad["settings"]["model"], "vl-saved");
        assert_eq!(st_after_bad["settings"]["keep_in_history"], false);
        assert_eq!(
            host.db
                .lock()
                .unwrap()
                .get_secret("voice.vision.main")
                .unwrap()
                .as_deref(),
            Some("sk-saved-a"),
            "草稿测试失败绝不覆盖已存主力密钥"
        );

        // 3. 同源改模型名、密钥选 keep：只读复用已存密钥测试通过，仍不提前落盘
        let ok_keep = builtin
            .vision_test(Some(&serde_json::json!({
                "profile_id": "default",
                "settings": {
                    "enabled": true,
                    "use_dialog_llm": false,
                    "local_model": "",
                    "keep_in_history": false,
                    "url": base_url,
                    "model": "vl-draft-v2"
                },
                "key": { "action": "keep" }
            })))
            .unwrap();
        assert_eq!(ok_keep["ok"], true);
        assert_eq!(builtin.vision_status()["settings"]["model"], "vl-saved");

        // 4. 异源地址（含不同主机与同主机不同路径）且密钥选 keep：拒绝跨源泄漏原密钥
        let cross_err = builtin
            .vision_test(Some(&serde_json::json!({
                "profile_id": "default",
                "settings": {
                    "enabled": true,
                    "use_dialog_llm": false,
                    "local_model": "",
                    "keep_in_history": false,
                    "url": "https://other-vendor.example.test/v1",
                    "model": "vl-other"
                },
                "key": { "action": "keep" }
            })))
            .unwrap_err();
        assert_eq!(cross_err.code, "vision_invalid");
        assert_eq!(cross_err.message, "请填写视觉模型 API 密钥");

        let diff_path_err = builtin
            .vision_test(Some(&serde_json::json!({
                "profile_id": "default",
                "settings": {
                    "enabled": true,
                    "use_dialog_llm": false,
                    "local_model": "",
                    "keep_in_history": false,
                    "url": format!("http://{addr}/other-tenant/v1"),
                    "model": "vl-other"
                },
                "key": { "action": "keep" }
            })))
            .unwrap_err();
        assert_eq!(diff_path_err.code, "vision_invalid");
        assert_eq!(diff_path_err.message, "请填写视觉模型 API 密钥");

        // 5. 新建第 2 套供应商草稿测试通过：在显式调用 vision_save 前不写入 profiles 与密钥表
        let ok_new = builtin
            .vision_test(Some(&serde_json::json!({
                "profile_id": "ark-vl",
                "active_profile": "ark-vl",
                "name": "新增视觉",
                "settings": {
                    "enabled": true,
                    "use_dialog_llm": false,
                    "local_model": "",
                    "keep_in_history": false,
                    "url": base_url,
                    "model": "vl-new"
                },
                "key": { "action": "set", "value": "sk-new-good" }
            })))
            .unwrap();
        assert_eq!(ok_new["ok"], true);
        assert_eq!(
            builtin.vision_status()["profiles"]
                .as_array()
                .unwrap()
                .len(),
            1,
            "仅测试草稿不写入新供应商配置"
        );
        assert!(
            host.db
                .lock()
                .unwrap()
                .get_secret("voice.vision.profile.ark-vl")
                .unwrap()
                .is_none(),
            "仅测试草稿不写入新供应商密钥"
        );

        // 6. 与 vision_save 契约一致：未带 profile_id、仅带 active_profile 且 settings 含空 url/model 时自动读取已存条目；profile_id 与 active_profile 冲突时拒绝
        let ok_switch_only = builtin
            .vision_test(Some(&serde_json::json!({
                "active_profile": "default",
                "settings": {
                    "enabled": true,
                    "use_dialog_llm": false,
                    "local_model": "",
                    "keep_in_history": false,
                    "url": "",
                    "model": ""
                },
                "key": { "action": "keep" }
            })))
            .unwrap();
        assert_eq!(ok_switch_only["ok"], true);

        let mismatch_err = builtin
            .vision_test(Some(&serde_json::json!({
                "profile_id": "default",
                "active_profile": "ark-vl",
                "settings": {
                    "enabled": true,
                    "use_dialog_llm": false,
                    "local_model": "",
                    "keep_in_history": false,
                    "url": base_url,
                    "model": "vl-saved"
                },
                "key": { "action": "keep" }
            })))
            .unwrap_err();
        assert_eq!(mismatch_err.code, "vision_invalid");

        stop.store(true, Ordering::Relaxed);
        let _ = server_thread.join();
    }

    fn fake_install_vision_model(builtin: &super::BuiltinVoice, id: &str) {
        let spec = moss_voice::local_models::spec(id).unwrap();
        let dir = builtin.models.root_for(id).join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::File::create(dir.join(spec.path))
            .unwrap()
            .set_len(spec.size)
            .unwrap();
        for extra in spec.extras {
            std::fs::File::create(dir.join(extra.path))
                .unwrap()
                .set_len(extra.size)
                .unwrap();
        }
        assert!(builtin.models.path_if_installed(id).is_some());
    }

    fn spawn_loopback_local_vision_endpoint(
        expected_model_tag: String,
    ) -> (
        String,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        std::thread::JoinHandle<()>,
    ) {
        use std::io::{Read, Write};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let handle = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ =
                            stream.set_read_timeout(Some(std::time::Duration::from_millis(500)));
                        let mut buf = Vec::new();
                        let mut chunk = [0u8; 4096];
                        loop {
                            match stream.read(&mut chunk) {
                                Ok(0) => break,
                                Ok(n) => {
                                    buf.extend_from_slice(&chunk[..n]);
                                    if let Some(hdr_end) =
                                        buf.windows(4).position(|w| w == b"\r\n\r\n")
                                    {
                                        let hdr = String::from_utf8_lossy(&buf[..hdr_end]);
                                        let clen = hdr
                                            .lines()
                                            .find_map(|line| {
                                                let (k, v) = line.split_once(':')?;
                                                k.eq_ignore_ascii_case("content-length")
                                                    .then(|| v.trim().parse::<usize>().ok())
                                                    .flatten()
                                            })
                                            .unwrap_or(0);
                                        if buf.len() >= hdr_end + 4 + clen {
                                            break;
                                        }
                                    }
                                }
                                Err(ref e)
                                    if e.kind() == std::io::ErrorKind::WouldBlock
                                        || e.kind() == std::io::ErrorKind::TimedOut =>
                                {
                                    break;
                                }
                                Err(_) => break,
                            }
                        }
                        let req_text = String::from_utf8_lossy(&buf);
                        let lower = req_text.to_ascii_lowercase();
                        let has_placeholder_key = lower.contains("authorization: bearer local");
                        let has_local_model =
                            req_text.contains(moss_voice::local_vision::LOCAL_VISION_MODEL_NAME);
                        if has_placeholder_key && has_local_model {
                            let body = format!(
                                r#"{{"choices":[{{"message":{{"content":"本地视觉回复:{expected_model_tag}"}}}}]}}"#
                            );
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(resp.as_bytes());
                        } else {
                            let body = r#"{"error":{"message":"missing local placeholder key"}}"#;
                            let resp = format!(
                                "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(resp.as_bytes());
                        }
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        (format!("http://{addr}/v1"), stop, handle)
    }

    #[test]
    fn desktop_vision_factory_opens_local_model_with_placeholder_key() {
        use moss_voice_server::vision::VisionFactory;
        use std::sync::Arc;

        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = super::super::init(Some(Arc::clone(&host))).0.unwrap();
        fake_install_vision_model(&builtin, "qwen3_vl_2b");

        builtin
            .local_vision
            .set_test_spawner(Some(Arc::new(|launch, _cancel| {
                let (base_url, stop, handle) =
                    spawn_loopback_local_vision_endpoint(launch.model.clone());
                Ok(super::TestLocalVisionServer {
                    model_id: launch.model.clone(),
                    base_url,
                    accelerator: "CPU（回环测试）".into(),
                    on_drop: Some(Box::new(move || {
                        stop.store(true, std::sync::atomic::Ordering::Relaxed);
                        let _ = handle.join();
                    })),
                })
            })));

        builtin
            .vision_save(&serde_json::json!({
                "settings": {
                    "enabled": true,
                    "use_dialog_llm": false,
                    "local_model": "qwen3_vl_2b",
                    "keep_in_history": false,
                    "url": "",
                    "model": ""
                },
                "key": { "action": "keep" }
            }))
            .unwrap();

        let factory = builtin.vision_factory();
        assert!(
            factory.ready(),
            "已安装且已启用本地视觉模型时 factory.ready() 应为 true"
        );
        let session = factory
            .open()
            .expect("本地视觉模型无密钥时 DesktopVisionFactory::open 应补占位密钥并返回 Some");
        let mut png_buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(4, 4)
            .write_to(&mut png_buf, image::ImageFormat::Png)
            .unwrap();
        let text = crate::block_on(session.provider.explain(
            "描述测试图像",
            "image/png",
            &png_buf.into_inner(),
        ))
        .expect("占位密钥 local 应能正常请求本地视觉回环端点");
        assert_eq!(text, "本地视觉回复:qwen3_vl_2b");

        let tested = builtin.vision_test(None).unwrap();
        assert_eq!(tested["ok"], true);
        assert_eq!(tested["preview"], "本地视觉回复:qwen3_vl_2b");

        builtin.shutdown();
    }

    #[test]
    fn local_vision_draft_test_never_coexists_reuses_on_save_and_stops_on_delete_or_shutdown() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        use std::time::{Duration, Instant};

        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = super::super::init(Some(Arc::clone(&host))).0.unwrap();
        fake_install_vision_model(&builtin, "qwen3_vl_2b");
        fake_install_vision_model(&builtin, "qwen3_vl_4b");

        let live_count = Arc::new(AtomicUsize::new(0));
        let max_live = Arc::new(AtomicUsize::new(0));
        let spawn_count = Arc::new(AtomicUsize::new(0));
        let block_starts = Arc::new(AtomicBool::new(false));
        let entered_start = Arc::new(AtomicBool::new(false));

        {
            let live_count = Arc::clone(&live_count);
            let max_live = Arc::clone(&max_live);
            let spawn_count = Arc::clone(&spawn_count);
            let block_starts = Arc::clone(&block_starts);
            let entered_start = Arc::clone(&entered_start);
            builtin
                .local_vision
                .set_test_spawner(Some(Arc::new(move |launch, cancel| {
                    spawn_count.fetch_add(1, Ordering::SeqCst);
                    let prev = live_count.fetch_add(1, Ordering::SeqCst);
                    max_live.fetch_max(prev + 1, Ordering::SeqCst);
                    entered_start.store(true, Ordering::SeqCst);

                    #[cfg(windows)]
                    let mut child = {
                        use std::os::windows::process::CommandExt;
                        std::process::Command::new("ping")
                            .args(["-n", "30", "127.0.0.1"])
                            .creation_flags(0x0800_0000)
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null())
                            .spawn()
                            .unwrap()
                    };
                    #[cfg(unix)]
                    let mut child = std::process::Command::new("sleep")
                        .arg("30")
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn()
                        .unwrap();

                    if block_starts.load(Ordering::SeqCst) {
                        let deadline = Instant::now() + Duration::from_secs(5);
                        while !cancel.load(Ordering::SeqCst) && Instant::now() < deadline {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        if cancel.load(Ordering::SeqCst) {
                            let _ = child.kill();
                            let _ = child.wait();
                            live_count.fetch_sub(1, Ordering::SeqCst);
                            return Err("本地视觉模型启动已取消".into());
                        }
                    }

                    let (base_url, stop, handle) =
                        spawn_loopback_local_vision_endpoint(launch.model.clone());
                    let live_for_drop = Arc::clone(&live_count);
                    Ok(super::TestLocalVisionServer {
                        model_id: launch.model.clone(),
                        base_url,
                        accelerator: "CPU（回环测试）".into(),
                        on_drop: Some(Box::new(move || {
                            let _ = child.kill();
                            let _ = child.wait();
                            stop.store(true, Ordering::Relaxed);
                            let _ = handle.join();
                            live_for_drop.fetch_sub(1, Ordering::SeqCst);
                        })),
                    })
                })));
        }

        // 1. 先保存并拉起 qwen3_vl_2b：驻留 1 个本地视觉进程
        builtin
            .vision_save(&serde_json::json!({
                "settings": {
                    "enabled": true,
                    "use_dialog_llm": false,
                    "local_model": "qwen3_vl_2b",
                    "keep_in_history": false,
                    "url": "",
                    "model": ""
                },
                "key": { "action": "keep" }
            }))
            .unwrap();
        let ok_2b = builtin.vision_test(None).unwrap();
        assert_eq!(ok_2b["preview"], "本地视觉回复:qwen3_vl_2b");
        assert_eq!(live_count.load(Ordering::SeqCst), 1);
        assert_eq!(spawn_count.load(Ordering::SeqCst), 1);

        // 2. 草稿测试 qwen3_vl_4b：必须先停 2b 再起 4b，峰值驻留进程数绝不超过 1；且不覆盖已保存配置
        let ok_draft_4b = builtin
            .vision_test(Some(&serde_json::json!({
                "settings": {
                    "enabled": true,
                    "use_dialog_llm": false,
                    "local_model": "qwen3_vl_4b",
                    "keep_in_history": false,
                    "url": "",
                    "model": ""
                },
                "key": { "action": "keep" }
            })))
            .unwrap();
        assert_eq!(ok_draft_4b["preview"], "本地视觉回复:qwen3_vl_4b");
        assert_eq!(live_count.load(Ordering::SeqCst), 1);
        assert_eq!(
            max_live.load(Ordering::SeqCst),
            1,
            "草稿测试与原本地视觉模型绝不能同时驻留两个推理进程"
        );
        assert_eq!(spawn_count.load(Ordering::SeqCst), 2);
        assert_eq!(
            builtin.vision_status()["settings"]["local_model"],
            "qwen3_vl_2b",
            "仅测试草稿不改已落盘 local_model"
        );

        // 3. 测试通过后紧接着保存 qwen3_vl_4b：直接复用刚加载好的 4b 实例，不重复冷加载
        let saved_4b = builtin
            .vision_save(&serde_json::json!({
                "settings": {
                    "enabled": true,
                    "use_dialog_llm": false,
                    "local_model": "qwen3_vl_4b",
                    "keep_in_history": false,
                    "url": "",
                    "model": ""
                },
                "key": { "action": "keep" }
            }))
            .unwrap();
        assert_eq!(
            spawn_count.load(Ordering::SeqCst),
            2,
            "草稿测试通过后保存应直接复用已加载实例，不得再次启动"
        );
        assert_eq!(live_count.load(Ordering::SeqCst), 1);
        assert_eq!(saved_4b["local_runtime"]["state"], "ready");
        assert_eq!(saved_4b["local_runtime"]["model"], "qwen3_vl_4b");

        // 4. 草稿测试 qwen3_vl_2b 后不保存，直接删除 qwen3_vl_2b：应停掉已驻留的草稿进程并删掉目录
        let ok_draft_2b = builtin
            .vision_test(Some(&serde_json::json!({
                "settings": {
                    "enabled": true,
                    "use_dialog_llm": false,
                    "local_model": "qwen3_vl_2b",
                    "keep_in_history": false,
                    "url": "",
                    "model": ""
                },
                "key": { "action": "keep" }
            })))
            .unwrap();
        assert_eq!(ok_draft_2b["preview"], "本地视觉回复:qwen3_vl_2b");
        assert_eq!(live_count.load(Ordering::SeqCst), 1);
        assert_eq!(max_live.load(Ordering::SeqCst), 1);
        builtin.model_delete("qwen3_vl_2b").unwrap();
        assert_eq!(
            live_count.load(Ordering::SeqCst),
            0,
            "删除模型必须回收该模型已驻留的草稿测试进程"
        );
        assert!(builtin.models.path_if_installed("qwen3_vl_2b").is_none());

        // 5. 草稿测试正在启动中时删除该模型：置取消标记、等待子进程回收完成后再删除
        fake_install_vision_model(&builtin, "qwen3_vl_2b");
        entered_start.store(false, Ordering::SeqCst);
        block_starts.store(true, Ordering::SeqCst);
        let builtin_for_inflight_del = Arc::clone(&builtin);
        let inflight_del = std::thread::spawn(move || {
            builtin_for_inflight_del.vision_test(Some(&serde_json::json!({
                "settings": {
                    "enabled": true,
                    "use_dialog_llm": false,
                    "local_model": "qwen3_vl_2b",
                    "keep_in_history": false,
                    "url": "",
                    "model": ""
                },
                "key": { "action": "keep" }
            })))
        });
        let wait_enter = Instant::now() + Duration::from_secs(2);
        while !entered_start.load(Ordering::SeqCst) {
            assert!(Instant::now() < wait_enter, "等待草稿启动进入 spawner 超时");
            std::thread::sleep(Duration::from_millis(5));
        }
        builtin.model_delete("qwen3_vl_2b").unwrap();
        assert_eq!(
            live_count.load(Ordering::SeqCst),
            0,
            "删除正在启动的草稿模型返回时子进程必须已完全回收"
        );
        assert!(inflight_del.join().unwrap().is_err());
        block_starts.store(false, Ordering::SeqCst);

        // 6. 草稿测试驻留及在途启动时调用 shutdown：一律取消并回收草稿进程，退出后不残留孤儿进程
        fake_install_vision_model(&builtin, "qwen3_vl_2b");
        builtin
            .vision_test(Some(&serde_json::json!({
                "settings": {
                    "enabled": true,
                    "use_dialog_llm": false,
                    "local_model": "qwen3_vl_2b",
                    "keep_in_history": false,
                    "url": "",
                    "model": ""
                },
                "key": { "action": "keep" }
            })))
            .unwrap();
        assert_eq!(live_count.load(Ordering::SeqCst), 1);

        entered_start.store(false, Ordering::SeqCst);
        block_starts.store(true, Ordering::SeqCst);
        let builtin_for_shutdown = Arc::clone(&builtin);
        let inflight_shutdown = std::thread::spawn(move || {
            builtin_for_shutdown.vision_test(Some(&serde_json::json!({
                "settings": {
                    "enabled": true,
                    "use_dialog_llm": false,
                    "local_model": "qwen3_vl_4b",
                    "keep_in_history": false,
                    "url": "",
                    "model": ""
                },
                "key": { "action": "keep" }
            })))
        });
        let wait_enter2 = Instant::now() + Duration::from_secs(2);
        while !entered_start.load(Ordering::SeqCst) {
            assert!(
                Instant::now() < wait_enter2,
                "等待第二次草稿启动进入 spawner 超时"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        builtin.shutdown();
        assert_eq!(
            live_count.load(Ordering::SeqCst),
            0,
            "shutdown 返回时在途与驻留的草稿视觉子进程必须全部回收"
        );
        assert_eq!(max_live.load(Ordering::SeqCst), 1);
        assert!(inflight_shutdown.join().unwrap().is_err());
    }

    #[test]
    fn n229_p1_vision_auto_priority_no_silent_failover_and_probe_cache() {
        use super::{
            DialogVisionProbeCache, DialogVisionSupport, EffectiveVisionTarget,
            resolve_effective_vision_target,
        };
        use crate::init;
        use moss_voice::models::ProviderKind;
        use moss_voice::settings::{BuiltinProvider, BuiltinVision, VisionSource};
        use moss_voice_server::vision::VisionFactory;
        use std::sync::Arc;

        // 1) 新配置默认隐私总开关关闭；来源默认为 Auto；旧配置按字段兼容迁移
        let fresh = BuiltinVision::default();
        assert!(!fresh.enabled, "隐私总开关默认必须关闭");
        assert_eq!(fresh.resolved_source(), VisionSource::Auto);
        let legacy_cloud = BuiltinVision {
            enabled: true,
            url: "https://vision.example.test/v1".into(),
            model: "qwen3-vl-plus".into(),
            ..BuiltinVision::default()
        };
        assert_eq!(legacy_cloud.resolved_source(), VisionSource::Dedicated);
        let legacy_dialog = BuiltinVision {
            enabled: true,
            use_dialog_llm: true,
            ..BuiltinVision::default()
        };
        assert_eq!(legacy_dialog.resolved_source(), VisionSource::DialogLlm);

        // 2) Auto 优先级链：Colab > 已安装本地 > 已配置云端 > 非 text_only 对话大模型
        let llm = BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "https://llm.example.test/v1".into(),
            model: "deepseek-chat".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        };
        let cache = DialogVisionProbeCache::default();
        let auto_on = BuiltinVision {
            enabled: true,
            source: Some(VisionSource::Auto),
            url: "https://vision.example.test/v1".into(),
            model: "vl-cloud".into(),
            ..BuiltinVision::default()
        };
        assert!(matches!(
            resolve_effective_vision_target(
                &auto_on,
                None,
                |id| id == "qwen3_vl_4b",
                Some("qwen3_vl_4b".into()),
                Some("sk-vis"),
                Some(&llm),
                Some("sk-llm"),
                &cache,
            ),
            EffectiveVisionTarget::Local { ref model } if model == "qwen3_vl_4b"
        ));
        assert!(matches!(
            resolve_effective_vision_target(
                &auto_on,
                None,
                |_| false,
                None,
                Some("sk-vis"),
                Some(&llm),
                Some("sk-llm"),
                &cache,
            ),
            EffectiveVisionTarget::Cloud { ref model, .. } if model == "vl-cloud"
        ));
        let auto_empty = BuiltinVision {
            enabled: true,
            source: Some(VisionSource::Auto),
            ..BuiltinVision::default()
        };
        assert!(matches!(
            resolve_effective_vision_target(
                &auto_empty,
                None,
                |_| false,
                None,
                None,
                Some(&llm),
                Some("sk-llm"),
                &cache,
            ),
            EffectiveVisionTarget::DialogLlm {
                support: DialogVisionSupport::Unknown,
                ..
            }
        ));

        // 3) 严禁跨来源静默回退：显式 Dedicated（本地未下载或云端缺密钥）绝不偷切到对话大模型
        let dedicated_local = BuiltinVision {
            enabled: true,
            source: Some(VisionSource::Dedicated),
            local_model: "qwen3_vl_2b".into(),
            ..BuiltinVision::default()
        };
        assert_eq!(
            resolve_effective_vision_target(
                &dedicated_local,
                None,
                |_| false,
                None,
                Some("sk-vis"),
                Some(&llm),
                Some("sk-llm"),
                &cache,
            ),
            EffectiveVisionTarget::Unconfigured {
                reason: "local_not_installed"
            }
        );

        // 4) 探针缓存：标记 TextOnly 后 Auto 与 DialogLlm 均阻断，换模型名则哈希键自动刷新为 Unknown
        cache.set(&llm, DialogVisionSupport::TextOnly);
        assert_eq!(
            resolve_effective_vision_target(
                &auto_empty,
                None,
                |_| false,
                None,
                None,
                Some(&llm),
                Some("sk-llm"),
                &cache,
            ),
            EffectiveVisionTarget::DialogTextOnly {
                model: "deepseek-chat".into()
            }
        );
        let mut llm_v2 = llm.clone();
        llm_v2.model = "qwen3-vl-max".into();
        assert_eq!(cache.get(&llm_v2), DialogVisionSupport::Unknown);

        // 5) 真实回环 HTTP 8x8 探针：400 拒图自动标 TextOnly，200 自动标 Supports，并管控 keep_in_history
        let (bad_url, ok_url, mixed_url) = crate::block_on(async {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let spawn_mock = |status: &'static str, body: &'static str| async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                tokio::spawn(async move {
                    while let Ok((mut socket, _)) = listener.accept().await {
                        let mut buf = [0u8; 4096];
                        let _ = socket.read(&mut buf).await;
                        let resp = format!(
                            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = socket.write_all(resp.as_bytes()).await;
                    }
                });
                format!("http://{addr}/v1")
            };
            let bad = spawn_mock(
                "400 Bad Request",
                r#"{"error":{"message":"messages[0].content: unknown variant `image_url`, expected `text`"}}"#,
            )
            .await;
            let ok = spawn_mock(
                "200 OK",
                r#"{"choices":[{"message":{"content":"这是一张纯黑小图"}}]}"#,
            )
            .await;
            let mixed = spawn_mock(
                "200 OK",
                r#"{"error":{"message":"partial"},"choices":[{"message":{"content":"可见回答"}}]}"#,
            )
            .await;
            (bad, ok, mixed)
        });
        let mixed_provider = super::ProbingVisionProvider {
            inner: moss_voice_providers::vision::OpenAiVision::new(
                &mixed_url,
                &llm_v2.model,
                "sk-probe",
            )
            .unwrap(),
            probe_key: super::DialogVisionProbeKey::from_legacy_llm(&llm_v2, "sk-probe"),
            probe_cache: Arc::new(DialogVisionProbeCache::default()),
        };
        let reply = crate::block_on(
            moss_voice_providers::vision::VisionProvider::explain_with_meta(
                &mixed_provider,
                "测试",
                "image/png",
                b"x",
            ),
        )
        .unwrap();
        assert_eq!(reply.text, "可见回答");
        assert!(!reply.trusted_for_capability_probe);
        assert_eq!(
            mixed_provider
                .probe_cache
                .get_key(&mixed_provider.probe_key),
            DialogVisionSupport::Unknown
        );

        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        {
            let db = host.db.lock().unwrap();
            db.set_secret("voice.llm.main", "sk-llm-probe", 1.0)
                .unwrap();
        }
        moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
            s.builtin_models.llm = Some(BuiltinProvider {
                kind: ProviderKind::Openai,
                url: bad_url.clone(),
                model: "text-only-llm".into(),
                voice: String::new(),
                prompt_text: String::new(),
                speed: 1.0,
            });
            s.builtin_vision = BuiltinVision {
                enabled: true,
                source: Some(VisionSource::Auto),
                keep_in_history: true,
                ..BuiltinVision::default()
            };
            Ok(())
        })
        .unwrap();
        let builtin = init(Some(host)).0.unwrap();
        let factory = builtin.vision_factory();
        assert!(
            !factory.keep_in_history(),
            "对话模型尚未确认支持看图前，keep_in_history 必须关闭"
        );
        // 触发 8x8 探针 -> 命中 400 拒图 -> 自动写入 TextOnly，ready 立即变 false
        let err = builtin.vision_test(None).unwrap_err();
        assert_eq!(err.code, "vision_model_unsupported_image");
        assert!(err.message.contains("不支持看图"), "{}", err.message);
        assert!(
            !factory.ready(),
            "缓存 TextOnly 后 ready() 必须立即返回 false"
        );
        assert!(!factory.keep_in_history());
        let st_text_only = builtin.vision_status();
        assert_eq!(st_text_only["dialog_llm"]["vision_support"], "text_only");
        assert_eq!(st_text_only["resolved_target"]["kind"], "dialog_text_only");

        // 切到多模态对话模型 -> 缓存键刷新为 Unknown -> 8x8 探针通过 -> Supports -> keep_in_history 生效
        moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
            s.builtin_models.llm_profiles.clear();
            s.builtin_models.llm_active = None;
            s.builtin_models.llm = Some(BuiltinProvider {
                kind: ProviderKind::Openai,
                url: ok_url.clone(),
                model: "multimodal-llm".into(),
                voice: String::new(),
                prompt_text: String::new(),
                speed: 1.0,
            });
            Ok(())
        })
        .unwrap();
        let ok_res = builtin.vision_test(None).unwrap();
        assert_eq!(ok_res["ok"], true);
        assert!(factory.ready());
        assert!(
            factory.keep_in_history(),
            "8x8 探针确认支持看图后，用户勾选的 keep_in_history 才生效"
        );
        let st_ok = builtin.vision_status();
        assert_eq!(st_ok["dialog_llm"]["vision_support"], "supports");
        assert_eq!(st_ok["resolved_target"]["kind"], "dialog_llm");

        // 6) 专用云端视觉 + keep_in_history=true：dialog_history_probe 对 Unknown 对话模型按需探测一次；
        //    支持时 keep_in_history 立即生效，不支持时草稿测试拦截并返回 400 且后续不再重复探测
        {
            let db = builtin.host.db.lock().unwrap();
            db.set_secret("voice.vision.main", "sk-vis-dedicated", 1.0)
                .unwrap();
            db.set_secret("voice.vision.profile.default", "sk-vis-dedicated", 1.0)
                .unwrap();
        }
        moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
            s.builtin_models.llm_profiles.clear();
            s.builtin_models.llm_active = None;
            s.builtin_models.llm = Some(BuiltinProvider {
                kind: ProviderKind::Openai,
                url: ok_url.clone(),
                model: "multimodal-dedicated-check".into(),
                voice: String::new(),
                prompt_text: String::new(),
                speed: 1.0,
            });
            s.builtin_vision = BuiltinVision {
                enabled: true,
                source: Some(VisionSource::Dedicated),
                url: ok_url.clone(),
                model: "dedicated-vl".into(),
                keep_in_history: true,
                active_profile: Some("default".into()),
                ..BuiltinVision::default()
            };
            Ok(())
        })
        .unwrap();
        assert!(
            !factory.keep_in_history(),
            "新对话模型尚未探测前 keep_in_history 先为 false"
        );
        let probe = factory
            .dialog_history_probe()
            .expect("专用视觉 + keep_in_history=true 且对话模型 Unknown 时应提供异步探针");
        assert!(
            factory.dialog_history_probe().is_none(),
            "后台探针已申领单飞与退避窗口，瞬态失败或未完成前不得重复派发探针"
        );
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(32, 32)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        crate::block_on(probe.explain("probe", "image/png", &png.into_inner())).unwrap();
        assert!(
            factory.keep_in_history(),
            "32x32 异步探针通过后，专用视觉模式的 keep_in_history 必须生效"
        );
        assert!(
            factory.dialog_history_probe().is_none(),
            "探针已命中缓存后不再重复生成探针"
        );

        // 切回纯文本对话模型：专用云端视觉草稿测试勾选 keep_in_history 时当场拦截并写入 TextOnly
        moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
            s.builtin_models.llm_profiles.clear();
            s.builtin_models.llm_active = None;
            s.builtin_models.llm = Some(BuiltinProvider {
                kind: ProviderKind::Openai,
                url: bad_url.clone(),
                model: "text-only-dedicated-check".into(),
                voice: String::new(),
                prompt_text: String::new(),
                speed: 1.0,
            });
            Ok(())
        })
        .unwrap();
        let draft_err = builtin
            .vision_test(Some(&serde_json::json!({
                "settings": {
                    "enabled": true,
                    "source": "dedicated",
                    "url": ok_url,
                    "model": "dedicated-vl",
                    "use_dialog_llm": false,
                    "local_model": "",
                    "keep_in_history": true
                },
                "key": { "action": "keep", "value": "" }
            })))
            .unwrap_err();
        assert_eq!(draft_err.code, "vision_model_unsupported_image");
        assert_eq!(draft_err.status, 400);
        assert!(
            factory.dialog_history_probe().is_none(),
            "已标记 TextOnly 后不再重复探测"
        );
    }

    #[test]
    fn synthetic_vision_error_distinguishes_malformed_details() {
        use super::synthetic_vision_error;
        use moss_voice_providers::vision::{
            MalformedDetail, MalformedKind, VisionContentType, VisionFailure, VisionFinishReason,
        };
        let mk = |finish_reason, has_reasoning| {
            synthetic_vision_error(
                VisionFailure::Malformed(MalformedDetail {
                    kind: MalformedKind::EmptyContent,
                    finish_reason,
                    has_reasoning,
                    content_type: VisionContentType::Json,
                }),
                None,
            )
        };
        let cf = mk(VisionFinishReason::ContentFilter, false);
        assert_eq!(cf.code, "vision_model_invalid_response");
        assert_eq!(cf.status, 502);
        assert!(cf.message.contains("内容审核"));

        let reasoning_len = mk(VisionFinishReason::Length, true);
        assert!(reasoning_len.message.contains("思考内容过长"));

        let len_only = mk(VisionFinishReason::Length, false);
        assert!(len_only.message.contains("输出长度不足"));
        assert!(!len_only.message.contains("思考"));

        let reasoning_stop = mk(VisionFinishReason::Stop, true);
        assert!(reasoning_stop.message.contains("只返回了思考内容"));
        assert!(!reasoning_stop.message.contains("过长"));

        let plain = mk(VisionFinishReason::Stop, false);
        assert!(plain.message.contains("返回格式异常"));

        let unsupported = synthetic_vision_error(VisionFailure::UnsupportedImage, Some("my-llm"));
        assert_eq!(unsupported.status, 400);
        assert_eq!(unsupported.code, "vision_model_unsupported_image");
        assert!(unsupported.message.contains("my-llm"));
    }

    #[test]
    fn disabled_master_switch_beats_colab_and_still_current_preserves_400_after_text_only() {
        use super::{
            DialogVisionProbeCache, DialogVisionSupport, EffectiveVisionTarget,
            resolve_effective_vision_target,
        };
        use moss_voice::settings::VisionSource;
        use moss_voice_server::vision::VisionFactory;

        // 1) 总开关关闭时，即使 Colab 生效也必须返回 Disabled
        let disabled = BuiltinVision {
            enabled: false,
            source: Some(VisionSource::Auto),
            ..BuiltinVision::default()
        };
        let cache = DialogVisionProbeCache::default();
        let target = resolve_effective_vision_target(
            &disabled,
            Some((
                "https://colab.example.test/v1".into(),
                "qwen3-vl".into(),
                "sk-colab".into(),
            )),
            |_| true,
            Some("qwen3_vl_4b".into()),
            Some("sk-vis"),
            None,
            None,
            &cache,
        );
        assert_eq!(
            target,
            EffectiveVisionTarget::Disabled,
            "视觉总开关关闭时 Colab 不得绕过总开关"
        );

        // 2) 在途请求发现对话模型拒图写入 TextOnly 后，still_current() 仍返回 true（保留 400 而非误盖成 403），
        //    同时 ready() 立即变为 false 拦截后续拍照请求。
        let temp = tempfile::tempdir().unwrap();
        let host = std::sync::Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        {
            let db = host.db.lock().unwrap();
            db.set_secret("voice.llm.main", "sk-llm-secret", 1.0)
                .unwrap();
        }
        moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
            s.builtin_vision.enabled = true;
            s.builtin_vision.source = Some(VisionSource::DialogLlm);
            s.builtin_models.llm = Some(BuiltinProvider {
                kind: ProviderKind::Openai,
                url: "https://llm.example.test/v1".into(),
                model: "text-only-check".into(),
                voice: String::new(),
                prompt_text: String::new(),
                speed: 1.0,
            });
            Ok(())
        })
        .unwrap();
        let builtin = super::init(Some(host)).0.unwrap();
        let factory = builtin.vision_factory();
        assert!(factory.ready());
        let session = factory.open().expect("初始 Unknown 态应允许打开视觉会话");
        let (_, dialog_ep) = super::BuiltinVoice::resolve_vision_registry_and_legacy_endpoints(
            &builtin.host,
            &builtin.settings(),
        );
        let probe_key = dialog_ep.as_ready().unwrap().probe_key();
        builtin
            .vision_probe_cache
            .set_key(&probe_key, DialogVisionSupport::TextOnly);
        assert!(
            !factory.ready(),
            "标为 TextOnly 后 ready() 必须立即返回 false 拦截后续请求"
        );
        assert!(
            factory.still_current(session.generation),
            "在途刚写入 TextOnly 时 still_current 须保持 true，避免把 400 拒图覆盖成 403 vision_disabled"
        );
        // 一旦用户关闭总开关，still_current 立即返回 false；且即使 Colab 开启，vision_status 的 colab_override.active 也必须为 false
        {
            let db = builtin.host.db.lock().unwrap();
            db.set_secret("voice.colab.key", "sk-colab-secret", 1.0)
                .unwrap();
        }
        moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
            s.builtin_vision.enabled = false;
            s.builtin_colab.enabled = true;
            s.builtin_colab.url = "https://colab.example.test/v1".into();
            s.builtin_colab.llm_model = "qwen-vl-colab".into();
            Ok(())
        })
        .unwrap();
        assert!(
            !factory.still_current(session.generation),
            "关闭视觉总开关后 still_current 必须立即失效"
        );
        let status = builtin.vision_status();
        assert_eq!(
            status["ready"], false,
            "关闭视觉总开关时 ready 须为 false：{status}"
        );
        assert_eq!(
            status["colab_override"]["active"], false,
            "关闭视觉总开关时 colab_override.active 不得为 true 误导前端显示接管中：{status}"
        );
    }
}
