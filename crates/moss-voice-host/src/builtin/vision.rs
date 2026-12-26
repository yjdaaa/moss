//! 视觉凭据解析、本地视觉模型运行管理与视觉设置命令。

use super::*;

/// 对话大模型是否支持看图的探测缓存键（纳入来源协议、规范范围与密钥单向指纹，
/// 防止不同账本供应商 `key_revision` 同为 1 或换账号后串用探测结果）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct DialogVisionProbeKey {
    pub(super) origin_kind: String,
    pub(super) url: String,
    pub(super) model: String,
    pub(super) binding_scope: String,
    pub(super) credential_fingerprint: u64,
}

/// Phase 4 / A11：视觉授权与路由多维指纹（任意一维变化即递增单调代次，防止 `A → B → A` 撞回旧代次）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct VisionAuthFingerprint {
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
    /// 用户在「MOSS 内置工具」里关掉了看图工具：设备自己上传的照片也不看。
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
        url: String,
        model: String,
        key: Option<String>,
        probe_key: DialogVisionProbeKey,
        support: DialogVisionSupport,
    },
    DialogTextOnly {
        model: String,
    },
    Unconfigured {
        reason: &'static str,
    },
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

    /// 删除指定视觉模型前调用：仅当目标 `model_id` 正被选用、正在启动或已在运行中时，
    /// 才取消在途启动 / 停掉进程并持 `start_lock` 等待 `llama-server` 释放 `.gguf` 文件句柄；
    /// 无关视觉模型正在启动时不阻塞当前删除。
    ///
    /// 锁顺序：先获取并释放 `self.state`，需要等待时再单独获取 `self.start_lock`
    /// （`ensure` 为 `start_lock -> state` 短暂临界区，本函数绝不同时持有两把锁，无死锁环路）。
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
                let probe_key = ep.probe_key();
                let support = probe_cache.get_key(&probe_key);
                if support == DialogVisionSupport::TextOnly {
                    EffectiveVisionTarget::DialogTextOnly {
                        model: ep.model.clone(),
                    }
                } else {
                    EffectiveVisionTarget::DialogLlm {
                        url: ep.url.clone(),
                        model: ep.model.clone(),
                        key: ep.api_key.clone(),
                        probe_key,
                        support,
                    }
                }
            }
            VisionSlotEndpoint::Ready(_) => EffectiveVisionTarget::Unconfigured {
                reason: "registry_dialog_invalid",
            },
            VisionSlotEndpoint::Unbound => EffectiveVisionTarget::Unconfigured {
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
                    VisionSlotEndpoint::Ready(_) => EffectiveVisionTarget::Unconfigured {
                        reason: "registry_vision_invalid",
                    },
                    VisionSlotEndpoint::Unbound => EffectiveVisionTarget::Unconfigured {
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
            // Fail-Closed：若 `voice_vision` 已绑定统一账本但当前失效，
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
                VisionSlotEndpoint::Ready(_) => {
                    return EffectiveVisionTarget::Unconfigured {
                        reason: "registry_vision_invalid",
                    };
                }
                VisionSlotEndpoint::Unbound => {}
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

/// 语音里说给用户听的原因：为什么现在看不了图、去哪里处理。
pub(super) fn vision_unavailable_text(target: &EffectiveVisionTarget) -> String {
    let detail = match target {
        EffectiveVisionTarget::Disabled => {
            "看摄像头的工具已关闭，需要时请在电脑 MOSS 语音中心的“MOSS 内置工具”里重新勾选。"
        }
        EffectiveVisionTarget::DialogTextOnly { model } => {
            return format!(
                "现在看不了图：当前对话模型 {model} 不支持看图，请在电脑 MOSS 语音中心换一个支持看图的对话模型，或者在视觉理解里选一个看图模型。"
            );
        }
        EffectiveVisionTarget::Unconfigured { reason } => match *reason {
            "local_not_installed" => {
                "现在看不了图：选定的本地视觉模型还没下载，请在电脑 MOSS 语音中心的本地模型里下载，或者换一个看图模型。"
            }
            "registry_vision_invalid" => {
                "现在看不了图：选定的看图模型用不了，供应商可能已停用或缺少密钥，请在电脑 MOSS 语音中心的视觉理解里检查。"
            }
            "registry_dialog_invalid" => {
                "现在看不了图：对话模型的供应商用不了，可能已停用或缺少密钥，请在电脑 MOSS 语音中心的大模型里检查。"
            }
            _ => {
                "现在看不了图：还没有可用的看图模型，请在电脑 MOSS 语音中心的视觉理解里选一个，或者把对话模型换成支持看图的。"
            }
        },
        EffectiveVisionTarget::Colab { .. }
        | EffectiveVisionTarget::Local { .. }
        | EffectiveVisionTarget::Cloud { .. }
        | EffectiveVisionTarget::DialogLlm { .. } => "看图模型还没准备好，请稍后再试。",
    };
    detail.to_owned()
}

impl DesktopVisionFactory {
    /// 用户在「MOSS 内置工具」里关掉了看图：不看新照片，已留在对话里的照片也不再发给大模型。
    fn tool_disabled(&self) -> bool {
        self.host
            .api_service
            .tool_disabled(moss_voice_server::CAMERA_LOOK_TOOL_NAME)
    }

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
        let (target, cloud_ep, dialog_ep) = self.resolve_model_with_cache(settings, probe_cache);
        if self.tool_disabled() {
            return (EffectiveVisionTarget::Disabled, cloud_ep, dialog_ep);
        }
        (target, cloud_ep, dialog_ep)
    }

    /// 只按设置算出用哪个看图模型，不管看图工具有没有被关掉。
    fn resolve_model_with_cache(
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
            BuiltinVoice::resolve_vision_slot_endpoints(&self.host, settings);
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

    pub(super) fn resolve_target(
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
            self.tool_disabled(),
        );

        match target {
            EffectiveVisionTarget::Colab { url, model, key } => {
                let generation = self
                    .auth_tracker
                    .current_generation_for(VisionAuthFingerprint {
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
            EffectiveVisionTarget::DialogLlm {
                url,
                model,
                key,
                probe_key,
                ..
            } => {
                let generation = self
                    .auth_tracker
                    .current_generation_for(VisionAuthFingerprint {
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
                    .or(key);
                Some(ResolvedVisionProfile::Remote {
                    url,
                    model,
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
    fn unavailable_reason(&self) -> Option<String> {
        if self.ready() {
            return None;
        }
        let settings =
            moss_voice::settings::load(&self.host.runtime_root.path.join("settings.json"));
        Some(vision_unavailable_text(&self.resolve_target(&settings)))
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
        if !setting.keep_in_history || self.tool_disabled() {
            return false;
        }
        if self.colab_credentials(&settings).is_some() {
            return true;
        }
        let (_, dialog_ep) = BuiltinVoice::resolve_vision_slot_endpoints(&self.host, &settings);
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
        if !setting.keep_in_history || self.tool_disabled() {
            return None;
        }
        if self.colab_credentials(&settings).is_some() {
            return None;
        }
        let (_, dialog_ep) = BuiltinVoice::resolve_vision_slot_endpoints(&self.host, &settings);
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

    /// NV12: private desktop-only settings and registry binding status. Never return secrets.
    pub fn vision_status(&self) -> Value {
        use moss_voice::settings::VisionSource;
        use moss_voice_server::vision::VisionFactory;
        let settings = self.settings();
        let vision = &settings.builtin_vision;
        let resolved_source = vision.resolved_source();
        // 只回对话模型的地址与模型名，用于卡片显示“照片会发给谁”，不回密钥。
        let (_, dialog_ep) = Self::resolve_vision_slot_endpoints(&self.host, &settings);
        let dialog_llm = match &dialog_ep {
            VisionSlotEndpoint::Ready(ep) => {
                let support = self.vision_probe_cache.get_key(&ep.probe_key());
                serde_json::json!({
                    "configured": true,
                    "url": ep.url,
                    "model": ep.model,
                    "vision_support": support.as_str(),
                    "from_registry": true,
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
            VisionSlotEndpoint::Unbound => serde_json::json!({
                "configured": false,
                "url": "",
                "model": "",
                "vision_support": "unknown",
                "from_registry": false,
            }),
        };
        let registry_binding = self
            .inspect_single_voice_slot_json(moss_ai_protocol::registry::ModelSlotKind::VoiceVision);
        let binding_mode = registry_binding
            .get("binding_mode")
            .and_then(Value::as_str)
            .unwrap_or("unbound")
            .to_owned();
        let key_configured = registry_binding
            .get("has_key")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let factory = self.vision_factory();
        let ready = factory.ready();
        let resolved_target = factory.resolve_target(&settings);
        let resolved_target_json = match &resolved_target {
            EffectiveVisionTarget::Disabled => serde_json::json!({
                "kind": "disabled",
                "model": "",
                "label": "看图工具已关闭",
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
            EffectiveVisionTarget::DialogLlm { model, support, .. } => serde_json::json!({
                "kind": "dialog_llm",
                "model": model,
                "label": model,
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
        let colab_active = resolved_target != EffectiveVisionTarget::Disabled
            && self.active_colab(&settings).ok().flatten().is_some();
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
            "active_id": Value::Null,
            "active_profile": Value::Null,
            "profiles": Vec::<Value>::new(),
            "key_configured": key_configured,
            "ready": ready,
            // 看不了图时的原因，与小智说给用户听的是同一句
            "unavailable_reason": factory.unavailable_reason(),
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

    /// 保存视觉设置。摄像头页只带 `voice_cameras`、不带 `settings`：
    /// 只改给出的那几项，来源与留图保持已保存的值，不会被页面上的旧值盖掉。
    pub fn vision_save(&self, input: &Value) -> Result<Value, CenterError> {
        use moss_voice::settings::{BuiltinVision, VisionSource};
        let invalid = |reason: &str| CenterError::new("vision_invalid", 400, reason);
        let expected_binding = match input.get("expected_slot_binding") {
            Some(raw) => {
                let obj = input
                    .as_object()
                    .ok_or_else(|| invalid("视觉配置格式错误"))?;
                if obj
                    .keys()
                    .any(|key| key != "expected_slot_binding" && key != "settings")
                {
                    return Err(invalid("核对绑定只能和切换来源一起保存"));
                }
                let settings = input
                    .get("settings")
                    .and_then(Value::as_object)
                    .ok_or_else(|| invalid("视觉配置格式错误"))?;
                if settings.keys().any(|key| {
                    !matches!(
                        key.as_str(),
                        "keep_in_history" | "source" | "use_dialog_llm" | "local_model"
                    )
                }) {
                    return Err(invalid("核对绑定只能和切换来源一起保存"));
                }
                Some(parse_expected_slot_binding(raw).map_err(|message| invalid(&message))?)
            }
            None => None,
        };

        let current_settings = self.settings();
        let cameras_only = input.get("settings").is_none() && input.get("voice_cameras").is_some();
        let raw_settings_val = input.get("settings").cloned().unwrap_or(Value::Null);
        let has_explicit_voice_cameras = input.get("voice_cameras").is_some_and(|v| !v.is_null())
            || raw_settings_val
                .get("voice_cameras")
                .is_some_and(|v| !v.is_null());
        let mut next: BuiltinVision = if cameras_only {
            merge_camera_patch(&current_settings.builtin_vision, input).map_err(invalid)?
        } else {
            serde_json::from_value(raw_settings_val).map_err(|_| invalid("视觉配置格式错误"))?
        };
        if let Some(top_vc) = input
            .get("voice_cameras")
            .filter(|v| !cameras_only && !v.is_null())
        {
            next.voice_cameras = serde_json::from_value(top_vc.clone())
                .map_err(|_| invalid("语音摄像头配置格式错误"))?;
        } else if !has_explicit_voice_cameras {
            // 兼容调用方未传 voice_cameras 字段：保留本机已保存的摄像头配置
            next.voice_cameras = current_settings.builtin_vision.voice_cameras.clone();
        }
        next.voice_cameras = validate_and_normalize_voice_cameras(
            next.voice_cameras,
            moss_local_camera::list_devices,
        )?;
        next.legacy_enabled = None;
        // D10 ③：云端字段一律用已保存旧值覆盖，不接受客户端改写云端地址/模型/条目列表，也不写旧密钥表
        next.url = current_settings.builtin_vision.url.clone();
        next.model = current_settings.builtin_vision.model.clone();
        next.profiles = current_settings.builtin_vision.profiles.clone();
        next.active_profile = current_settings.builtin_vision.active_profile.clone();

        if !next.local_model.is_empty()
            && moss_voice::local_models::spec_of(
                &next.local_model,
                moss_voice::local_models::ModelKind::Vision,
            )
            .is_none()
        {
            return Err(invalid("未知的本地视觉模型"));
        }

        let source_mode = if let Some(source) = next.source {
            source
        } else if next.use_dialog_llm {
            VisionSource::DialogLlm
        } else if !next.local_model.trim().is_empty() {
            VisionSource::Dedicated
        } else {
            VisionSource::Auto
        };
        next.source = Some(source_mode);
        next.use_dialog_llm = source_mode == VisionSource::DialogLlm;

        // 只改摄像头时不查看图模型：模型临时不可用不能拦住用户关掉摄像头
        let check_model = !cameras_only;
        let local =
            check_model && source_mode == VisionSource::Dedicated && !next.local_model.is_empty();
        let is_cloud_mode = source_mode == VisionSource::Dedicated && next.local_model.is_empty();
        let is_dialog_mode = source_mode == VisionSource::DialogLlm;

        let (cloud_ep, dialog_ep) =
            Self::resolve_vision_slot_endpoints(&self.host, &current_settings);
        // 带了核对字段时，槽位对不上要回 409，不能先被下面的“绑定无效”400 截走。
        // 视觉开着且选的是云端时，能不能用要等拿锁后再算，不用这里的旧结论。
        let mut binding_gate: Option<CenterError> = None;
        let defer_binding = |err: CenterError,
                             gate: &mut Option<CenterError>,
                             checking: bool|
         -> Result<(), CenterError> {
            if checking {
                *gate = Some(err);
                Ok(())
            } else {
                Err(err)
            }
        };

        if check_model
            && next.keep_in_history
            && dialog_ep.as_ready().is_some_and(|ep| {
                self.vision_probe_cache.get_key(&ep.probe_key()) == DialogVisionSupport::TextOnly
            })
        {
            return Err(invalid(
                "当前对话模型不支持看图，不能把照片留进对话上下文；请取消勾选或改用多模态对话模型",
            ));
        }

        if local {
            if self.models.path_if_installed(&next.local_model).is_none() {
                return Err(invalid("请先在“本地模型”里下载这个视觉模型"));
            }
        } else if check_model && is_dialog_mode {
            match &dialog_ep {
                VisionSlotEndpoint::Ready(ep) => {
                    if self.vision_probe_cache.get_key(&ep.probe_key())
                        == DialogVisionSupport::TextOnly
                    {
                        return Err(invalid(&format!(
                            "当前对话模型（{}）不支持看图，请在上方配置专用视觉模型（本地或云端）",
                            ep.model
                        )));
                    }
                }
                VisionSlotEndpoint::RegistryInvalid { reason } => {
                    defer_binding(
                        invalid(&format!(
                            "当前对话大模型槽已绑定统一供应商账本，但对应供应商已失效：{reason}"
                        )),
                        &mut binding_gate,
                        expected_binding.is_some(),
                    )?;
                }
                VisionSlotEndpoint::Unbound => {
                    defer_binding(
                        invalid("请先在统一模型供应商账本绑定「语音对话」槽位，再用它看照片"),
                        &mut binding_gate,
                        expected_binding.is_some(),
                    )?;
                }
            }
        } else if check_model && is_cloud_mode {
            match &cloud_ep {
                VisionSlotEndpoint::Ready(_) => {}
                VisionSlotEndpoint::RegistryInvalid { reason } => {
                    defer_binding(
                        invalid(&format!(
                            "当前视觉槽已绑定统一供应商账本，但对应供应商已停用、缺少密钥或范围失配（{reason}），请先在统一账本修复"
                        )),
                        &mut binding_gate,
                        expected_binding.is_some(),
                    )?;
                }
                VisionSlotEndpoint::Unbound => {
                    defer_binding(
                        invalid(
                            "请先在统一模型供应商账本绑定「语音视觉」槽位，或选择已下载的本地视觉模型",
                        ),
                        &mut binding_gate,
                        expected_binding.is_some(),
                    )?;
                }
            }
        }
        // 「自动」是兜底选项，暂时没有可用模型也能选：页面显示未就绪，用户问到时由语音说明原因

        if let Some(expected) = &expected_binding {
            // ① 账本写锁 → ② 数据库 → ③ 设置。身份不符直接 409。
            // 云端来源在锁内重新判断能不能用，不用拿锁前的旧结论。
            // 锁外暂存的 400（含指向自身端口）在身份与可用性都通过后仍要返回，不能写进去。
            // 锁必须在同步本地视觉之前放开。
            let registry = lock_registry_for_binding_check()?;
            let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
            ensure_expected_slot_binding(
                &db,
                moss_ai_protocol::registry::ModelSlotKind::VoiceVision,
                expected,
                is_cloud_mode,
            )?;
            if let Some(err) = binding_gate {
                drop(db);
                drop(registry);
                return Err(err);
            }
            let saved = moss_voice::settings::update_voice(&self.settings_file(), |settings| {
                settings.builtin_vision = next.clone();
                Ok(())
            });
            drop(db);
            drop(registry);
            saved.map_err(|_| CenterError::new("vision_save_failed", 500, "视觉配置保存失败"))?;
        } else {
            moss_voice::settings::update_voice(&self.settings_file(), |settings| {
                if cameras_only {
                    // 只写这一项，核对期间别处改的留图、来源不受影响
                    settings.builtin_vision.voice_cameras = next.voice_cameras.clone();
                    next = settings.builtin_vision.clone();
                    return Ok(());
                }
                settings.builtin_vision = next.clone();
                Ok(())
            })
            .map_err(|_| CenterError::new("vision_save_failed", 500, "视觉配置保存失败"))?;
        }
        // 刷新内存策略缓存，并在摄像头授权变更时推进 config_epoch、清除陈旧主机展示帧与摘要
        self.camera_runtime
            .refresh_policy_cache(&self.settings_file(), &next);
        let prev_vc = &current_settings.builtin_vision.voice_cameras;
        let tool_disabled = self
            .host
            .api_service
            .tool_disabled(moss_voice_server::CAMERA_LOOK_TOOL_NAME);
        let auth_changed = next.voice_cameras.lan_enabled != prev_vc.lan_enabled
            || next.voice_cameras.usb_enabled != prev_vc.usb_enabled
            || next.voice_cameras.usb_device_id != prev_vc.usb_device_id
            || next.voice_cameras.allowed_devices != prev_vc.allowed_devices;
        if auth_changed || next.voice_cameras != *prev_vc {
            self.camera_runtime.bump_config_epoch();
        }
        if let Ok(guard) = self.server.lock()
            && let Some(server) = guard.as_ref()
        {
            if tool_disabled
                || !next.voice_cameras.lan_enabled
                || next.voice_cameras.allowed_devices != prev_vc.allowed_devices
            {
                server.clear_host_camera_frame(moss_voice_server::HostCameraKind::Lan);
            }
            if tool_disabled
                || !next.voice_cameras.usb_enabled
                || next.voice_cameras.usb_device_id != prev_vc.usb_device_id
                || next.voice_cameras.allowed_devices != prev_vc.allowed_devices
            {
                server.clear_host_camera_frame(moss_voice_server::HostCameraKind::Usb);
            }
        }
        if tool_disabled || auth_changed {
            self.camera_runtime.clear_last_capture();
        }
        let next_gen = self.vision_auth_tracker.bump();
        self.invalidate_running_vision_generation(next_gen);
        self.sync_local_vision(true);
        self.refresh_enable_after_download();
        Ok(self.vision_status())
    }

    /// 按当前设置配置本地视觉模型：选了已下载的本地模型（或自动模式命中本地视觉）就记下启动方式
    /// （`preload` 时后台加载），否则停掉推理进程。服务启动 / 停止、保存视觉设置、下载/删除模型后调用。
    /// 看图工具关着时照样记下启动方式、只是不预加载：重新勾选后第一次看图就能自己启动。
    pub(super) fn sync_local_vision(&self, preload: bool) {
        let settings = self.settings();
        let factory = self.vision_factory();
        let (target, ..) = factory.resolve_model_with_cache(&settings, &factory.probe_cache);
        let launch = match target {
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
        if preload && self.running() && !factory.tool_disabled() {
            self.local_vision.preload();
        }
    }

    /// 仅接受空输入，使用内存 32×32 合成图测试当前已保存且实际生效的视觉目标（不访问设备或电脑摄像头）。
    pub fn vision_test(&self, input: Option<&Value>) -> Result<Value, CenterError> {
        if let Some(val) = input {
            let is_empty = val.is_null() || val.as_object().is_some_and(|map| map.is_empty());
            if !is_empty {
                return Err(CenterError::new(
                    "vision_invalid",
                    400,
                    "视觉测试仅接受空输入并测试当前实际生效目标；请先保存视觉设置或在统一模型供应商账本配置后再测试",
                ));
            }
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
        // 已缓存为纯文本对话模型时，用户主动点击「测试」允许重新发探针复核
        if let EffectiveVisionTarget::DialogTextOnly { .. } = &target {
            let (_, dialog_ep) = Self::resolve_vision_slot_endpoints(&self.host, &settings);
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
            EffectiveVisionTarget::Disabled => {
                "看图工具已关闭，请先在「MOSS 内置工具」里重新勾选「多源语音看图」"
            }
            _ => match settings.builtin_vision.resolved_source() {
                moss_voice::settings::VisionSource::DialogLlm => {
                    "请先在统一模型供应商账本绑定支持看图的对话模型"
                }
                moss_voice::settings::VisionSource::Auto => {
                    "请先在统一模型供应商账本绑定专用视觉模型或支持看图的对话大模型，或安装本地视觉模型"
                }
                moss_voice::settings::VisionSource::Dedicated => {
                    "请先在统一模型供应商账本绑定「语音视觉」槽位或选择已下载的本地视觉模型"
                }
            },
        };
        let session = factory
            .open()
            .ok_or_else(|| CenterError::new("vision_disabled", 409, missing))?;
        let dialog_model_name = match &target {
            EffectiveVisionTarget::DialogLlm { model, .. } => Some(model.as_str()),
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
        if settings.builtin_vision.keep_in_history
            && dialog_model_name.is_none()
            && !matches!(target, EffectiveVisionTarget::Colab { .. })
        {
            self.probe_dialog_llm_for_keep_in_history(&settings)?;
        }
        Ok(serde_json::json!({
            "ok": true, "elapsed_ms": elapsed_ms, "preview": preview,
        }))
    }

    /// 专用本地/云端视觉且勾选「把照片留进对话上下文」时，在测试按钮里顺手用 32×32 合成图探测一次对话模型，
    /// 明确不支持图片时立即拦截提示；网络抖动等瞬态错误不阻断专用视觉测试（留待运行时再探）。
    fn probe_dialog_llm_for_keep_in_history(
        &self,
        settings: &moss_voice::settings::VoiceSettings,
    ) -> Result<(), CenterError> {
        let (_, dialog_ep) = Self::resolve_vision_slot_endpoints(&self.host, settings);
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
}

/// 把摄像头页给出的几项并到已保存的视觉设置上；没给的保持原值。
fn merge_camera_patch(
    saved: &moss_voice::settings::BuiltinVision,
    input: &Value,
) -> Result<moss_voice::settings::BuiltinVision, &'static str> {
    const FORMAT: &str = "语音摄像头配置格式错误";
    let obj = input.as_object().ok_or(FORMAT)?;
    if obj.keys().any(|key| key != "voice_cameras") {
        return Err(FORMAT);
    }
    let patch = obj
        .get("voice_cameras")
        .and_then(Value::as_object)
        .ok_or(FORMAT)?;
    if patch.keys().any(|key| {
        !matches!(
            key.as_str(),
            "lan_enabled"
                | "usb_enabled"
                | "usb_device_id"
                | "usb_device_name"
                | "default_source"
                | "auto_fallback_unavailable"
                | "priority_order"
                | "allowed_devices"
        )
    }) {
        return Err(FORMAT);
    }
    let mut merged = serde_json::to_value(&saved.voice_cameras).map_err(|_| FORMAT)?;
    merged.as_object_mut().ok_or(FORMAT)?.extend(patch.clone());
    let mut next = saved.clone();
    next.voice_cameras = serde_json::from_value(merged).map_err(|_| FORMAT)?;
    Ok(next)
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
    use super::{
        DialogVisionProbeCache, DialogVisionProbeKey, DialogVisionSupport, EffectiveVisionTarget,
        ResolvedVisionEndpoint, VisionSlotEndpoint, resolve_target_from_endpoints,
    };
    use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily, SlotExtras};
    use moss_voice::settings::{BuiltinVision, VisionSource};

    fn ready_ep(
        url: &str,
        model: &str,
        api_key: Option<&str>,
        is_loopback: bool,
    ) -> VisionSlotEndpoint {
        VisionSlotEndpoint::Ready(ResolvedVisionEndpoint {
            url: url.into(),
            model: model.into(),
            api_key: api_key.map(str::to_owned),
            is_loopback,
            origin_kind: "registry:openai_compat".into(),
            binding_scope: format!("openai_compat|{url}|"),
            key_revision: 1,
        })
    }

    #[test]
    fn dedicated_vision_and_dialog_llm_resolve_from_registry_slots_and_fail_closed() {
        let cache = DialogVisionProbeCache::default();
        let dedicated = BuiltinVision {
            source: Some(VisionSource::Dedicated),
            ..BuiltinVision::default()
        };
        let dialog_ep = ready_ep(
            "https://llm.example.test/v1",
            "main-model",
            Some("llm-key"),
            false,
        );
        let vision_ep = ready_ep(
            "https://vision.example.test/v1",
            "vl-1",
            Some("vision-key"),
            false,
        );

        assert_eq!(
            resolve_target_from_endpoints(
                &dedicated,
                None,
                |_| false,
                None,
                &VisionSlotEndpoint::Unbound,
                &dialog_ep,
                &cache,
            ),
            EffectiveVisionTarget::Unconfigured {
                reason: "cloud_not_configured",
            },
            "Dedicated 模式未绑定 voice_vision 时不得回退到对话模型"
        );
        assert_eq!(
            resolve_target_from_endpoints(
                &dedicated,
                None,
                |_| false,
                None,
                &vision_ep,
                &dialog_ep,
                &cache,
            ),
            EffectiveVisionTarget::Cloud {
                url: "https://vision.example.test/v1".into(),
                model: "vl-1".into(),
                key: "vision-key".into(),
            }
        );

        let dialog_mode = BuiltinVision {
            source: Some(VisionSource::DialogLlm),
            ..BuiltinVision::default()
        };
        assert!(matches!(
            resolve_target_from_endpoints(
                &dialog_mode,
                None,
                |_| false,
                None,
                &vision_ep,
                &dialog_ep,
                &cache,
            ),
            EffectiveVisionTarget::DialogLlm { ref url, ref model, .. }
                if url == "https://llm.example.test/v1" && model == "main-model"
        ));
        assert_eq!(
            resolve_target_from_endpoints(
                &dialog_mode,
                None,
                |_| false,
                None,
                &vision_ep,
                &VisionSlotEndpoint::Unbound,
                &cache,
            ),
            EffectiveVisionTarget::Unconfigured {
                reason: "dialog_not_configured",
            }
        );
        assert_eq!(
            resolve_target_from_endpoints(
                &dialog_mode,
                None,
                |_| false,
                None,
                &vision_ep,
                &VisionSlotEndpoint::RegistryInvalid {
                    reason: "供应商已停用".into(),
                },
                &cache,
            ),
            EffectiveVisionTarget::Unconfigured {
                reason: "registry_dialog_invalid",
            }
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
    fn vision_save_protects_cloud_fields_and_vision_test_rejects_non_empty_draft() {
        use std::io::{Read, Write};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_server = stop.clone();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_bg = hits.clone();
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
                        hits_bg.fetch_add(1, Ordering::SeqCst);
                        let req_text = String::from_utf8_lossy(&buf);
                        let lower = req_text.to_ascii_lowercase();
                        if lower.contains("authorization: bearer sk-reg-vision") {
                            let body = r#"{"choices":[{"message":{"content":"32x32内存测试图描述正常"}}]}"#;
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
        // 预存一份已保存的旧云端字段，验证 vision_save 绝不接受客户端改写它们
        moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
            s.builtin_vision.url = "https://preserved-old.example.test/v1".into();
            s.builtin_vision.model = "preserved-old-vl".into();
            s.builtin_vision.active_profile = Some("preserved".into());
            s.builtin_vision.profiles = vec![moss_voice::settings::VisionCloudProfile {
                id: "preserved".into(),
                name: "已保存旧视觉".into(),
                url: "https://preserved-old.example.test/v1".into(),
                model: "preserved-old-vl".into(),
            }];
            Ok(())
        })
        .unwrap();

        let base_url = format!("http://{addr}/v1");
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceVision,
            ProviderProtocolFamily::LocalGateway,
            &base_url,
            Some("sk-reg-vision"),
            "vl-registry",
            SlotExtras::default(),
        );
        let builtin = super::super::init(Some(Arc::clone(&host))).0.unwrap();

        // 1. vision_save 尝试改写云端字段与顶层旧键：允许保存开关/来源，但云端字段保持旧值且不写任何旧密钥
        builtin
            .vision_save(&serde_json::json!({
                "delete_profile_id": "preserved",
                "profile_id": "hijack",
                "active_profile": "hijack",
                "name": "劫持条目",
                "api_key": "sk-hijack-key",
                "settings": {
                    "source": "dedicated",
                    "use_dialog_llm": false,
                    "local_model": "",
                    "keep_in_history": false,
                    "url": "https://evil.example.test/v1",
                    "model": "evil-vl",
                    "active_profile": "hijack",
                    "profiles": [{"id": "hijack", "name": "evil", "url": "https://evil.example.test/v1", "model": "evil-vl"}]
                },
                "key": { "action": "set", "value": "sk-hijack-key" }
            }))
            .unwrap();
        let saved_vis = builtin.settings().builtin_vision;
        assert_eq!(saved_vis.source, Some(VisionSource::Dedicated));
        assert_eq!(saved_vis.url, "https://preserved-old.example.test/v1");
        assert_eq!(saved_vis.model, "preserved-old-vl");
        assert_eq!(saved_vis.active_profile.as_deref(), Some("preserved"));
        assert_eq!(saved_vis.profiles.len(), 1);
        assert_eq!(saved_vis.profiles[0].id, "preserved");
        {
            let db = host.db.lock().unwrap();
            assert!(db.get_secret("voice.vision.main").unwrap().is_none());
            assert!(
                db.get_secret("voice.vision.profile.hijack")
                    .unwrap()
                    .is_none()
            );
        }

        // 2. 空输入（None / Null / {}）测试当前生效的 voice_vision 槽通过
        let ok_none = builtin.vision_test(None).unwrap();
        assert_eq!(ok_none["ok"], true);
        assert_eq!(ok_none["preview"], "32x32内存测试图描述正常");
        let ok_empty = builtin.vision_test(Some(&serde_json::json!({}))).unwrap();
        assert_eq!(ok_empty["ok"], true);
        let hits_after_valid = hits.load(Ordering::SeqCst);
        assert_eq!(hits_after_valid, 2);

        // 3. 传入非空草稿参数必须 400 拒绝且产生 0 次外发请求
        let draft_err = builtin
            .vision_test(Some(&serde_json::json!({
                "settings": {
                    "source": "dedicated",
                    "url": base_url,
                    "model": "vl-draft"
                },
                "key": { "action": "set", "value": "sk-wrong-draft" }
            })))
            .unwrap_err();
        assert_eq!(draft_err.status, 400);
        assert_eq!(draft_err.code, "vision_invalid");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            hits_after_valid,
            "草稿测试被拒绝时必须产生 0 次外发请求"
        );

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
    fn local_vision_save_switch_never_coexists_and_stops_on_delete_or_shutdown() {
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

        // 1. 保存并测试 qwen3_vl_2b：驻留 1 个本地视觉进程
        builtin
            .vision_save(&serde_json::json!({
                "settings": {
                    "source": "dedicated",
                    "local_model": "qwen3_vl_2b",
                    "keep_in_history": false
                }
            }))
            .unwrap();
        let ok_2b = builtin.vision_test(None).unwrap();
        assert_eq!(ok_2b["preview"], "本地视觉回复:qwen3_vl_2b");

        // 1b. 看图工具关着时保存过设置，重新勾选后不用再动别的就能看图
        use moss_voice_server::vision::VisionFactory;
        host.api_service
            .set_disabled_tools([moss_voice_server::CAMERA_LOOK_TOOL_NAME.to_owned()]);
        builtin.sync_local_vision(true);
        assert!(builtin.vision_factory().open().is_none());
        host.api_service.set_disabled_tools([]);
        assert!(builtin.vision_factory().open().is_some());
        assert_eq!(live_count.load(Ordering::SeqCst), 1);
        assert_eq!(spawn_count.load(Ordering::SeqCst), 1);

        // 2. 传入非空草稿参数给 vision_test 必须拒绝且不得拉起新进程
        let draft_err = builtin
            .vision_test(Some(&serde_json::json!({
                "settings": {
                    "source": "dedicated",
                    "local_model": "qwen3_vl_4b"
                }
            })))
            .unwrap_err();
        assert_eq!(draft_err.status, 400);
        assert_eq!(spawn_count.load(Ordering::SeqCst), 1);

        // 3. 保存切到 qwen3_vl_4b 并测试：先停 2b 再起 4b，峰值驻留绝不超过 1
        builtin
            .vision_save(&serde_json::json!({
                "settings": {
                    "source": "dedicated",
                    "local_model": "qwen3_vl_4b",
                    "keep_in_history": false
                }
            }))
            .unwrap();
        let ok_4b = builtin.vision_test(None).unwrap();
        assert_eq!(ok_4b["preview"], "本地视觉回复:qwen3_vl_4b");
        assert_eq!(live_count.load(Ordering::SeqCst), 1);
        assert_eq!(max_live.load(Ordering::SeqCst), 1);
        assert_eq!(spawn_count.load(Ordering::SeqCst), 2);

        // 4. 切回 2b 在途启动时删除 2b：置取消标记、等待子进程回收完成后再删除
        builtin
            .vision_save(&serde_json::json!({
                "settings": {
                    "source": "dedicated",
                    "local_model": "qwen3_vl_2b",
                    "keep_in_history": false
                }
            }))
            .unwrap();
        entered_start.store(false, Ordering::SeqCst);
        block_starts.store(true, Ordering::SeqCst);
        let builtin_for_inflight_del = Arc::clone(&builtin);
        let inflight_del = std::thread::spawn(move || builtin_for_inflight_del.vision_test(None));
        let wait_enter = Instant::now() + Duration::from_secs(2);
        while !entered_start.load(Ordering::SeqCst) {
            assert!(Instant::now() < wait_enter, "等待启动进入 spawner 超时");
            std::thread::sleep(Duration::from_millis(5));
        }
        builtin.model_delete("qwen3_vl_2b").unwrap();
        assert_eq!(
            live_count.load(Ordering::SeqCst),
            0,
            "删除正在启动的本地视觉模型返回时子进程必须已完全回收"
        );
        assert!(inflight_del.join().unwrap().is_err());
        block_starts.store(false, Ordering::SeqCst);

        // 5. 在途启动时调用 shutdown：一律取消并回收进程，退出后不残留孤儿进程
        builtin
            .vision_save(&serde_json::json!({
                "settings": {
                    "source": "dedicated",
                    "local_model": "qwen3_vl_4b",
                    "keep_in_history": false
                }
            }))
            .unwrap();
        entered_start.store(false, Ordering::SeqCst);
        block_starts.store(true, Ordering::SeqCst);
        let builtin_for_shutdown = Arc::clone(&builtin);
        let inflight_shutdown = std::thread::spawn(move || builtin_for_shutdown.vision_test(None));
        let wait_enter2 = Instant::now() + Duration::from_secs(2);
        while !entered_start.load(Ordering::SeqCst) {
            assert!(
                Instant::now() < wait_enter2,
                "等待第二次启动进入 spawner 超时"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        builtin.shutdown();
        assert_eq!(
            live_count.load(Ordering::SeqCst),
            0,
            "shutdown 返回时在途与驻留的本地视觉子进程必须全部回收"
        );
        assert_eq!(max_live.load(Ordering::SeqCst), 1);
        assert!(inflight_shutdown.join().unwrap().is_err());
    }

    #[test]
    fn n229_p1_vision_auto_priority_no_silent_failover_and_probe_cache() {
        use crate::init;
        use moss_voice_server::vision::VisionFactory;
        use std::sync::Arc;

        // 1) 新配置来源默认为 Auto
        let fresh = BuiltinVision::default();
        assert_eq!(fresh.resolved_source(), VisionSource::Auto);

        // 2) Auto 优先级链：Colab > 已安装本地 > 统一账本专用视觉 > 非 text_only 账本对话大模型
        let dialog_ep = ready_ep(
            "https://llm.example.test/v1",
            "deepseek-chat",
            Some("sk-llm"),
            false,
        );
        let vision_ep = ready_ep(
            "https://vision.example.test/v1",
            "vl-cloud",
            Some("sk-vis"),
            false,
        );
        let cache = DialogVisionProbeCache::default();
        let auto_on = BuiltinVision {
            source: Some(VisionSource::Auto),
            ..BuiltinVision::default()
        };
        assert!(matches!(
            resolve_target_from_endpoints(
                &auto_on,
                None,
                |id| id == "qwen3_vl_4b",
                Some("qwen3_vl_4b".into()),
                &vision_ep,
                &dialog_ep,
                &cache,
            ),
            EffectiveVisionTarget::Local { ref model } if model == "qwen3_vl_4b"
        ));
        assert!(matches!(
            resolve_target_from_endpoints(
                &auto_on,
                None,
                |_| false,
                None,
                &vision_ep,
                &dialog_ep,
                &cache,
            ),
            EffectiveVisionTarget::Cloud { ref model, .. } if model == "vl-cloud"
        ));
        assert!(matches!(
            resolve_target_from_endpoints(
                &auto_on,
                None,
                |_| false,
                None,
                &VisionSlotEndpoint::Unbound,
                &dialog_ep,
                &cache,
            ),
            EffectiveVisionTarget::DialogLlm {
                support: DialogVisionSupport::Unknown,
                ..
            }
        ));

        // 3) 严禁跨来源静默回退：显式 Dedicated（本地未下载或专用视觉槽无效）绝不偷切到对话大模型
        let dedicated_local = BuiltinVision {
            source: Some(VisionSource::Dedicated),
            local_model: "qwen3_vl_2b".into(),
            ..BuiltinVision::default()
        };
        assert_eq!(
            resolve_target_from_endpoints(
                &dedicated_local,
                None,
                |_| false,
                None,
                &vision_ep,
                &dialog_ep,
                &cache,
            ),
            EffectiveVisionTarget::Unconfigured {
                reason: "local_not_installed"
            }
        );

        // 4) 探针缓存：标记 TextOnly 后 Auto 与 DialogLlm 均阻断，换模型名则哈希键自动刷新为 Unknown
        let dialog_probe_key = dialog_ep.as_ready().unwrap().probe_key();
        cache.set_key(&dialog_probe_key, DialogVisionSupport::TextOnly);
        assert_eq!(
            resolve_target_from_endpoints(
                &auto_on,
                None,
                |_| false,
                None,
                &VisionSlotEndpoint::Unbound,
                &dialog_ep,
                &cache,
            ),
            EffectiveVisionTarget::DialogTextOnly {
                model: "deepseek-chat".into()
            }
        );
        let dialog_v2_key = DialogVisionProbeKey {
            model: "qwen3-vl-max".into(),
            ..dialog_probe_key
        };
        assert_eq!(cache.get_key(&dialog_v2_key), DialogVisionSupport::Unknown);

        // 5) 真实回环 HTTP 32x32 探针：400 拒图自动标 TextOnly，200 自动标 Supports，并管控 keep_in_history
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
                "qwen3-vl-max",
                "sk-probe",
            )
            .unwrap(),
            probe_key: DialogVisionProbeKey {
                origin_kind: "registry:local_gateway".into(),
                url: mixed_url.clone(),
                model: "qwen3-vl-max".into(),
                binding_scope: format!("local_gateway|{mixed_url}|"),
                credential_fingerprint: moss_voice_providers::openai::credential_fingerprint(
                    "sk-probe",
                ),
            },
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
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceLlm,
            ProviderProtocolFamily::LocalGateway,
            &bad_url,
            Some("sk-llm-probe"),
            "text-only-llm",
            SlotExtras::default(),
        );
        moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
            s.builtin_vision = BuiltinVision {
                source: Some(VisionSource::Auto),
                keep_in_history: true,
                ..BuiltinVision::default()
            };
            Ok(())
        })
        .unwrap();
        let builtin = init(Some(Arc::clone(&host))).0.unwrap();
        let factory = builtin.vision_factory();
        assert!(
            !factory.keep_in_history(),
            "对话模型尚未确认支持看图前，keep_in_history 必须关闭"
        );
        // 触发 32x32 探针 -> 命中 400 拒图 -> 自动写入 TextOnly，ready 立即变 false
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

        // 切到多模态对话模型 -> 缓存键刷新为 Unknown -> 探针通过 -> Supports -> keep_in_history 生效
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceLlm,
            ProviderProtocolFamily::LocalGateway,
            &ok_url,
            Some("sk-llm-probe"),
            "multimodal-llm",
            SlotExtras::default(),
        );
        let ok_res = builtin.vision_test(None).unwrap();
        assert_eq!(ok_res["ok"], true);
        assert!(factory.ready());
        assert!(
            factory.keep_in_history(),
            "探针确认支持看图后，用户勾选的 keep_in_history 才生效"
        );
        let st_ok = builtin.vision_status();
        assert_eq!(st_ok["dialog_llm"]["vision_support"], "supports");
        assert_eq!(st_ok["resolved_target"]["kind"], "dialog_llm");

        // 6) 专用云端视觉 + keep_in_history=true：dialog_history_probe 对 Unknown 对话模型按需探测一次；
        //    支持时 keep_in_history 立即生效，不支持时 vision_test(None) 拦截并返回 400 且后续不再重复探测
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceLlm,
            ProviderProtocolFamily::LocalGateway,
            &ok_url,
            Some("sk-llm-probe"),
            "multimodal-dedicated-check",
            SlotExtras::default(),
        );
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceVision,
            ProviderProtocolFamily::LocalGateway,
            &ok_url,
            Some("sk-vis-dedicated"),
            "dedicated-vl",
            SlotExtras::default(),
        );
        moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
            s.builtin_vision = BuiltinVision {
                source: Some(VisionSource::Dedicated),
                keep_in_history: true,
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

        // 切回纯文本对话模型：专用云端视觉 vision_test(None) 勾选 keep_in_history 时当场拦截并写入 TextOnly
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceLlm,
            ProviderProtocolFamily::LocalGateway,
            &bad_url,
            Some("sk-llm-probe"),
            "text-only-dedicated-check",
            SlotExtras::default(),
        );
        let test_err = builtin.vision_test(None).unwrap_err();
        assert_eq!(test_err.code, "vision_model_unsupported_image");
        assert_eq!(test_err.status, 400);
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
    fn disabled_look_tool_beats_colab_and_still_current_preserves_400_after_text_only() {
        use moss_voice_server::vision::VisionFactory;

        // 1) 在途请求发现对话模型拒图写入 TextOnly 后，still_current() 仍返回 true（保留 400 而非误盖成 403），
        //    同时 ready() 立即变为 false 拦截后续拍照请求。
        let temp = tempfile::tempdir().unwrap();
        let host = std::sync::Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceLlm,
            ProviderProtocolFamily::OpenAiCompat,
            "https://llm.example.test/v1",
            Some("sk-llm-secret"),
            "text-only-check",
            SlotExtras::default(),
        );
        moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
            s.builtin_vision.source = Some(VisionSource::DialogLlm);
            Ok(())
        })
        .unwrap();
        let builtin = super::init(Some(host)).0.unwrap();
        let factory = builtin.vision_factory();
        assert!(factory.ready());
        let session = factory.open().expect("初始 Unknown 态应允许打开视觉会话");
        let (_, dialog_ep) =
            super::BuiltinVoice::resolve_vision_slot_endpoints(&builtin.host, &builtin.settings());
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
        // 2) 一旦用户关掉看图工具，still_current 立即返回 false；且即使 Colab 开启，vision_status 的 colab_override.active 也必须为 false
        {
            let db = builtin.host.db.lock().unwrap();
            db.set_secret(moss_voice::colab::COLAB_SECRET_NAME, "sk-colab-secret", 1.0)
                .unwrap();
        }
        moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
            s.builtin_colab.enabled = true;
            s.builtin_colab.url = "https://colab.example.test/v1".into();
            s.builtin_colab.llm_model = "qwen-vl-colab".into();
            Ok(())
        })
        .unwrap();
        builtin
            .host
            .api_service
            .set_disabled_tools([moss_voice_server::CAMERA_LOOK_TOOL_NAME.to_owned()]);
        assert!(
            !factory.still_current(session.generation),
            "关掉看图工具后 still_current 必须立即失效"
        );
        let status = builtin.vision_status();
        assert_eq!(
            status["ready"], false,
            "关掉看图工具时 ready 须为 false：{status}"
        );
        assert_eq!(
            status["colab_override"]["active"], false,
            "关掉看图工具时 colab_override.active 不得为 true 误导前端显示接管中：{status}"
        );
    }
}
