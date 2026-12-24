//! 「下载并启用」（n254）：模型装好后自动选用它。
//!
//! 意图放在这里而不是页面里：页面关掉后下载线程仍在跑，装好时由它的完成钩子直接切换。
//! 只存内存——MOSS 重启后半截下载会被清掉、不会续传，意图也跟着作废。

use laser_runtime::provider_registry::{
    SlotBindingInspection, inspect_slot_binding, registry_write_lock,
};
use moss_ai_protocol::registry::{ModelSlotKind, SlotExtras};
use moss_voice::local_models::Progress;
use moss_voice::settings::{VisionSource, VoiceSettings};

use super::*;

const SUPERSEDED: &str = "你已改选别的";
const CANCELLED: &str = "下载已取消";
const COLAB_LOCKED: &str = "Colab 临时接管中，关闭接管后再选用";

/// 看图与合成各记最近一次意图；同一类再点一个，前一个就作废。
#[derive(Default)]
pub(super) struct EnableAfterDownload {
    vision: Option<EnableTask>,
    tts: Option<EnableTask>,
}

struct EnableTask {
    model_id: &'static str,
    speaker: i32,
    /// 对应的下载任务号；同一模型后来另起的下载不算数。
    generation: u64,
    /// 点「下载并启用」（或停下）时用户的选择；变了就说明用户又选了别的。
    choice: SavedChoice,
    stopped: Option<Stopped>,
}

struct Stopped {
    message: String,
    until: Until,
}

/// 这条说明留到什么时候。用户又改选或另起下载时一律清掉。
enum Until {
    /// 模型装好（下载失败、取消、改选）
    ModelReady,
    /// 运行中的服务真的用上它（已写入设置，但当时没切成）
    ServiceUsesIt,
    /// 用户另作选择（装好却没写入设置，如 Colab 接管）
    ChoiceChanged,
}

type CloudBinding = Option<(String, String, SlotExtras)>;

/// 用户当前选了什么。Colab 接管不算在内：它只是临时让位，关掉后原选择照旧。
#[derive(PartialEq)]
enum SavedChoice {
    Vision {
        source: VisionSource,
        local_model: String,
        cloud: CloudBinding,
    },
    Tts {
        local: bool,
        model: String,
        speaker: i32,
        clone: Option<&'static str>,
        cloud: CloudBinding,
    },
}

impl SavedChoice {
    fn read(kind: ModelKind, settings: &VoiceSettings, db: &laser_runtime::RuntimeDb) -> Self {
        let cloud = |slot| match inspect_slot_binding(db, slot) {
            Ok(SlotBindingInspection::RegistryRef {
                provider_id,
                model_id,
                extras,
                ..
            }) => Some((provider_id, model_id, extras)),
            Ok(SlotBindingInspection::Unbound { .. }) | Err(_) => None,
        };
        if kind == ModelKind::Vision {
            Self::Vision {
                source: settings.builtin_vision.resolved_source(),
                local_model: settings.builtin_vision.local_model.clone(),
                cloud: cloud(ModelSlotKind::VoiceVision),
            }
        } else {
            let local = &settings.builtin_local;
            Self::Tts {
                local: local.tts,
                model: local.tts_model.clone(),
                speaker: local.tts_speaker,
                clone: local.managed_clone_engine(),
                cloud: cloud(ModelSlotKind::VoiceTts),
            }
        }
    }
}

impl EnableAfterDownload {
    fn slot(&mut self, kind: ModelKind) -> &mut Option<EnableTask> {
        if kind == ModelKind::Vision {
            &mut self.vision
        } else {
            &mut self.tts
        }
    }
}

/// 能「下载并启用」的模型：看图模型，以及自带音色的合成模型（声音克隆要先准备录音，不在内）。
fn enableable(id: &str) -> Option<&'static local_models::ModelSpec> {
    local_models::spec(id).filter(|spec| {
        spec.kind == ModelKind::Vision
            || (spec.kind == ModelKind::Tts && !spec.engine.uses_audiocpp_runtime())
    })
}

impl BuiltinVoice {
    fn lock_enable_after_download(&self) -> std::sync::MutexGuard<'_, EnableAfterDownload> {
        self.enable_after_download
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn saved_choice(&self, kind: ModelKind) -> Result<SavedChoice, CenterError> {
        let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
        Ok(SavedChoice::read(kind, &self.settings(), &db))
    }

    fn model_ready(&self, id: &str) -> bool {
        self.models
            .status()
            .iter()
            .any(|model| model.id == id && model.installed && !model.runtime_missing)
    }

    /// 下载模型，装好后自动选用。已经在下载的就接上那次下载，已经装好的直接选用。
    pub fn model_download_and_enable(
        &self,
        id: &str,
        speaker: Option<i32>,
    ) -> Result<Value, CenterError> {
        let invalid = |message: &str| CenterError::new("local_model_enable_invalid", 400, message);
        let spec = enableable(id).ok_or_else(|| invalid("这个模型不能下载后自动启用"))?;
        let voices = spec.voices.unwrap_or(local_models::Voices {
            default: 0,
            max: 0,
            hint: "",
        });
        let speaker = speaker.unwrap_or(voices.default);
        if !(0..=voices.max).contains(&speaker) {
            return Err(invalid("这个模型没有所选的音色"));
        }
        let settings = self.settings();
        if settings.builtin_colab.active(self.has_colab_secret()) {
            return Err(CenterError::new(
                "local_model_enable_locked",
                409,
                COLAB_LOCKED,
            ));
        }
        let choice = self.saved_choice(spec.kind)?;
        let generation = {
            // 从开始下载到记下意图一直拿着锁：下得再快，完成钩子也要等意图记好才能取。
            let mut tasks = self.lock_enable_after_download();
            let running = self
                .models
                .download_state(spec.id)
                .filter(|(_, progress)| ModelManager::busy(progress))
                .map(|(generation, _)| generation);
            // 先看下载任务、再看装没装好：下载是先装好再撤任务的，反过来读会漏掉刚装完的那一刻
            let generation = match running {
                Some(generation) => generation,
                None if self.model_ready(spec.id) => 0,
                None => {
                    let base = settings
                        .builtin_local
                        .mirror
                        .as_deref()
                        .unwrap_or(local_models::DEFAULT_BASE);
                    if self.models.path_if_installed(spec.id).is_some() {
                        self.models.repair_runtime(spec.id, base)
                    } else {
                        self.models.download_tracked(spec.id, base)
                    }
                    .map_err(|message| {
                        CenterError::new("local_model_download_failed", 409, message)
                    })?
                }
            };
            *tasks.slot(spec.kind) = Some(EnableTask {
                model_id: spec.id,
                speaker,
                generation,
                choice,
                stopped: None,
            });
            generation
        };
        if generation == 0 {
            self.finish_enable_after_download(spec.id, generation);
        }
        Ok(self.status())
    }

    /// 用户取消下载：先撤意图再停下载，刚好装完的那一刻也不会再切过去。
    pub(super) fn cancel_enable_after_download(&self, id: &str) {
        let Some(spec) = enableable(id) else {
            return;
        };
        if let Some(task) = self
            .lock_enable_after_download()
            .slot(spec.kind)
            .as_mut()
            .filter(|task| task.model_id == spec.id && task.stopped.is_none())
        {
            task.stopped = Some(Stopped {
                message: CANCELLED.to_owned(),
                until: Until::ModelReady,
            });
        }
    }

    /// 模型装好（含推理组件）后由下载线程调用：意图还在、用户没改选、Colab 没接管，才切过去。
    pub(super) fn finish_enable_after_download(&self, id: &str, generation: u64) {
        let Some(spec) = enableable(id) else {
            return;
        };
        let (prev, speaker) = {
            // 核对与写入在同一临界区：账本写锁 → 意图 → 数据库 → 设置文件。用户随后的保存排在后面，以用户为准。
            let _registry = registry_write_lock()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut tasks = self.lock_enable_after_download();
            let slot = tasks.slot(spec.kind);
            let Some(task) = slot.as_mut().filter(|task| {
                task.model_id == spec.id && task.generation == generation && task.stopped.is_none()
            }) else {
                return;
            };
            match self.write_enabled_model(spec, task) {
                Ok(Some(prev)) => {
                    let speaker = task.speaker;
                    *slot = None;
                    (prev, speaker)
                }
                Ok(None) => {
                    *slot = None;
                    return;
                }
                Err(message) => {
                    task.stopped = Some(Stopped {
                        message,
                        until: Until::ChoiceChanged,
                    });
                    return;
                }
            }
        };
        let applied = if spec.kind == ModelKind::Vision {
            let next_gen = self.vision_auth_tracker.bump();
            self.invalidate_running_vision_generation(next_gen);
            self.sync_local_vision(true);
            Ok(())
        } else {
            self.apply_enabled_tts(&prev, spec, speaker)
        };
        let Err(error) = applied else {
            self.diagnostics.push_from(
                moss_voice_server::DiagSource::Moss,
                EventRecord::from(format!("「{}」下载完成，已自动启用", spec.label)),
            );
            return;
        };
        self.diagnostics.push_from(
            moss_voice_server::DiagSource::Moss,
            EventRecord::warn(
                DiagCategory::Model,
                format!("「{}」下载完成并已选用，但语音服务没切换成功", spec.label),
            )
            .detail(error.message.clone()),
        );
        if let Ok(choice) = self.saved_choice(spec.kind) {
            // 切换期间用户可能又点了别的「下载并启用」，不能盖掉
            self.lock_enable_after_download()
                .slot(spec.kind)
                .get_or_insert(EnableTask {
                    model_id: spec.id,
                    speaker,
                    generation,
                    choice,
                    stopped: Some(Stopped {
                        message: format!("已选用，但语音服务没切换成功（{}）", error.message),
                        until: Until::ServiceUsesIt,
                    }),
                });
        }
    }

    /// 在设置写锁内核对并写入，返回写入前的设置；用户已改选时返回 `None`，什么都不写。
    fn write_enabled_model(
        &self,
        spec: &local_models::ModelSpec,
        task: &EnableTask,
    ) -> Result<Option<VoiceSettings>, String> {
        let db = self.host.db.lock().map_err(|_| "数据库锁失败".to_owned())?;
        let colab_key = db
            .get_secret(moss_voice::colab::COLAB_SECRET_NAME)
            .ok()
            .flatten()
            .is_some_and(|key| !key.trim().is_empty());
        moss_voice::settings::update_voice(&self.settings_file(), |settings| {
            if SavedChoice::read(spec.kind, settings, &db) != task.choice {
                return Ok(None);
            }
            if settings.builtin_colab.active(colab_key) {
                return Err(COLAB_LOCKED.to_owned());
            }
            let prev = settings.clone();
            if spec.kind == ModelKind::Vision {
                let vision = &mut settings.builtin_vision;
                vision.source = Some(VisionSource::Dedicated);
                vision.use_dialog_llm = false;
                vision.local_model = spec.id.to_owned();
            } else {
                let local = &mut settings.builtin_local;
                local.tts = true;
                local.managed_indextts = false;
                local.managed_gpt_sovits = None;
                local.tts_model = spec.id.to_owned();
                local.tts_speaker = task.speaker;
            }
            Ok(Some(prev))
        })
    }

    /// 核对一遍意图：用户改选了、下载失败或取消了就停下并记下原因，过时的说明清掉。
    pub(super) fn refresh_enable_after_download(&self) {
        let mut tasks = self.lock_enable_after_download();
        for kind in [ModelKind::Vision, ModelKind::Tts] {
            let slot = tasks.slot(kind);
            let Some(task) = slot.as_mut() else {
                continue;
            };
            let Ok(choice) = self.saved_choice(kind) else {
                continue;
            };
            let download = self.models.download_state(task.model_id);
            let same_download = download
                .as_ref()
                .is_some_and(|(generation, _)| *generation == task.generation);
            let ready = self.model_ready(task.model_id);
            if let Some(stopped) = &task.stopped {
                let replaced = download.is_some() && !same_download;
                let outdated = match stopped.until {
                    Until::ModelReady => ready,
                    Until::ServiceUsesIt => local_models::spec(task.model_id)
                        .is_some_and(|spec| self.running_uses_local_tts(spec, task.speaker)),
                    Until::ChoiceChanged => false,
                };
                if choice != task.choice || replaced || outdated {
                    *slot = None;
                }
                continue;
            }
            let message = if choice != task.choice {
                task.choice = choice;
                SUPERSEDED.to_owned()
            } else {
                match download {
                    Some((_, Progress::Failed { message })) if same_download => {
                        format!("下载失败，{message}")
                    }
                    Some((_, progress)) if same_download && ModelManager::busy(&progress) => {
                        continue;
                    }
                    // 装好后任务随即移除，紧接着就会调用 `finish_enable_after_download`
                    None if ready => continue,
                    _ => CANCELLED.to_owned(),
                }
            };
            task.stopped = Some(Stopped {
                message,
                until: Until::ModelReady,
            });
        }
    }

    /// 状态里的 `local.enable_after_download`：`{vision, tts}`，各为 `null` 或
    /// `{model_id, speaker, state: "waiting" | "stopped", message}`。
    pub(super) fn enable_after_download_status(&self) -> Value {
        self.refresh_enable_after_download();
        let tasks = self.lock_enable_after_download();
        let view = |task: &Option<EnableTask>| {
            task.as_ref().map(|task| {
                serde_json::json!({
                    "model_id": task.model_id,
                    "speaker": task.speaker,
                    "state": if task.stopped.is_some() { "stopped" } else { "waiting" },
                    "message": task.stopped.as_ref().map(|stopped| stopped.message.as_str()),
                })
            })
        };
        serde_json::json!({ "vision": view(&tasks.vision), "tts": view(&tasks.tts) })
    }
}
