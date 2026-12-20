//! Explicit, short-lived enrollment using device PCM. No raw audio persists.
//! Recognition and authentication remain disabled until real calibration.
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

pub trait EnrollmentBackend: Send + Sync {
    fn embedding(&self, pcm: &[i16], generation: u64) -> Result<Vec<f32>, String>;
    fn save(&self, name: &str, clips: &[Vec<f32>]) -> Result<(), String>;
    /// 简易标定：已登记的人另录的三段测试音向量（只用于计算阈值，不改登记模板）。
    fn save_test(&self, _speaker_id: &str, _clips: &[Vec<f32>]) -> Result<(), String> {
        Err("不支持声纹标定".into())
    }
}
/// 采集用途：登记新的人，或给已登记的人录标定测试音。
enum Purpose {
    Enroll(String),
    Test(String),
}
struct Capture {
    device: String,
    session: String,
    purpose: Purpose,
    permit: Arc<AtomicBool>,
    expires: Instant,
    generation: u64,
    clips: Vec<Vec<f32>>,
    hashes: Vec<[u8; 32]>,
    busy: bool,
}
struct State {
    generation: u64,
    capture: Option<Capture>,
    message: &'static str,
}
#[derive(Serialize)]
pub struct EnrollmentStatus {
    pub active: bool,
    pub collected: usize,
    pub processing: bool,
    pub message: &'static str,
    pub recognition_enabled: bool,
}
pub struct SpeakerEnrollment {
    backend: Arc<dyn EnrollmentBackend>,
    state: Mutex<State>,
    worker: Arc<Semaphore>,
    embedding_timeout: Duration,
}
impl SpeakerEnrollment {
    pub fn new(backend: Arc<dyn EnrollmentBackend>) -> Arc<Self> {
        Self::new_with_timeout(backend, Duration::from_millis(1500))
    }

    fn new_with_timeout(
        backend: Arc<dyn EnrollmentBackend>,
        embedding_timeout: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            backend,
            state: Mutex::new(State {
                generation: 0,
                capture: None,
                message: "未登记",
            }),
            worker: Arc::new(Semaphore::new(1)),
            embedding_timeout,
        })
    }
    pub fn status(&self) -> EnrollmentStatus {
        let Ok(mut state) = self.state.lock() else {
            return EnrollmentStatus {
                active: false,
                collected: 0,
                processing: self.worker.available_permits() == 0,
                message: "声纹状态不可用",
                recognition_enabled: false,
            };
        };
        if state
            .capture
            .as_ref()
            .is_some_and(|c| !c.permit.load(Ordering::Acquire) || c.expires <= Instant::now())
        {
            state.generation += 1;
            state.capture = None;
            state.message = "登记过期或会话撤销";
        }
        let capture = state.capture.as_ref();
        EnrollmentStatus {
            active: capture.is_some(),
            collected: capture.map_or(0, |c| c.clips.len()),
            processing: capture.is_some_and(|c| c.busy) || self.worker.available_permits() == 0,
            message: state.message,
            recognition_enabled: false,
        }
    }
    pub fn begin(
        &self,
        device: &str,
        session: &str,
        name: &str,
        permit: Arc<AtomicBool>,
        confirmed: bool,
    ) -> Result<(), &'static str> {
        if name.is_empty()
            || name.trim() != name
            || name.chars().count() > 64
            || name.chars().any(char::is_control)
        {
            return Err("speaker_enrollment_invalid");
        }
        self.start(
            device,
            session,
            Purpose::Enroll(name.into()),
            permit,
            confirmed,
            "请说三段不同的完整句子，每段2～10秒",
        )
    }
    /// 简易标定：让已登记的人再说三段测试句；向量交给 `save_test`，不改登记模板。
    pub fn begin_test(
        &self,
        device: &str,
        session: &str,
        speaker_id: &str,
        permit: Arc<AtomicBool>,
        confirmed: bool,
    ) -> Result<(), &'static str> {
        if speaker_id.is_empty()
            || speaker_id.len() > 64
            || !speaker_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err("speaker_enrollment_invalid");
        }
        self.start(
            device,
            session,
            Purpose::Test(speaker_id.into()),
            permit,
            confirmed,
            "请这位登记人再说三段测试句（换不同的话），每段2～10秒",
        )
    }
    fn start(
        &self,
        device: &str,
        session: &str,
        purpose: Purpose,
        permit: Arc<AtomicBool>,
        confirmed: bool,
        message: &'static str,
    ) -> Result<(), &'static str> {
        if !confirmed || !permit.load(Ordering::Acquire) || device.is_empty() || session.is_empty()
        {
            return Err("speaker_enrollment_invalid");
        }
        let mut state = self.state.lock().map_err(|_| "speaker_unavailable")?;
        if self.worker.available_permits() == 0 {
            return Err("speaker_worker_finishing");
        }
        if state
            .capture
            .as_ref()
            .is_some_and(|c| c.expires > Instant::now() && c.permit.load(Ordering::Acquire))
        {
            return Err("speaker_enrollment_busy");
        }
        state.generation = state.generation.wrapping_add(1);
        state.capture = Some(Capture {
            device: device.into(),
            session: session.into(),
            purpose,
            permit,
            expires: Instant::now() + Duration::from_secs(90),
            generation: state.generation,
            clips: vec![],
            hashes: vec![],
            busy: false,
        });
        state.message = message;
        Ok(())
    }
    pub fn cancel(&self) -> Result<(), &'static str> {
        let mut state = self.state.lock().map_err(|_| "speaker_unavailable")?;
        state.generation = state.generation.wrapping_add(1);
        state.capture = None;
        state.message = "已取消，未保存片段";
        Ok(())
    }
    /// Called independently of ASR; never waits on the stop channel.
    pub fn submit(self: &Arc<Self>, device: &str, session: &str, pcm: &[i16], rate: u32) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let Some(capture) = state.capture.as_mut() else {
            return;
        };
        if capture.device != device
            || capture.session != session
            || capture.busy
            || !capture.permit.load(Ordering::Acquire)
            || capture.expires <= Instant::now()
        {
            return;
        }
        // Restrict duration, clipping and minimum acoustic energy. Multiple
        // simultaneous speakers cannot be reliably screened by this rule.
        if ![16000, 24000, 48000].contains(&rate)
            || pcm.len() < (rate as usize) * 2
            || pcm.len() > (rate as usize) * 10
            || pcm.iter().filter(|v| v.unsigned_abs() >= 32000).count() * 100 > pcm.len()
            || pcm.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / (pcm.len() as f64) < 10000.
        {
            state.message = "片段长度、音量或削波不合格，请重说";
            return;
        }
        let mut digest = Sha256::new();
        digest.update(rate.to_le_bytes());
        for value in pcm {
            digest.update(value.to_le_bytes());
        }
        let hash: [u8; 32] = digest.finalize().into();
        if capture.hashes.contains(&hash) {
            state.message = "重复录音片段被拒绝，请说不同句子";
            return;
        }
        let Ok(worker) = self.worker.clone().try_acquire_owned() else {
            state.message = "旧任务正在收尾，请稍后重说";
            return;
        };
        capture.hashes.push(hash);
        capture.busy = true;
        let generation = capture.generation;
        let pcm = if rate == 16000 {
            pcm.to_vec()
        } else {
            crate::audio::Resampler::new(rate, 16000).process(pcm)
        };
        let this = self.clone();
        drop(state);
        tokio::spawn(async move {
            let backend = this.backend.clone();
            let job = tokio::task::spawn_blocking(move || {
                let _worker = worker;
                backend.embedding(&pcm, generation)
            });
            let result = tokio::time::timeout(this.embedding_timeout, job).await;
            let Ok(mut state) = this.state.lock() else {
                return;
            };
            let Some(capture) = state.capture.as_mut() else {
                return;
            };
            if capture.generation != generation {
                return;
            }
            if !capture.permit.load(Ordering::Acquire) || capture.expires <= Instant::now() {
                state.capture = None;
                state.message = "登记过期或会话撤销，未保存";
                return;
            }
            capture.busy = false;
            let Ok(Ok(Ok(vector))) = result else {
                state.message = "声纹计算失败或超时；等旧任务收尾后再登记";
                state.capture = None;
                return;
            };
            if vector.len() != 192 || vector.iter().any(|v| !v.is_finite()) {
                state.message = "声纹向量无效";
                state.capture = None;
                return;
            }
            capture.clips.push(vector);
            if capture.clips.len() == 3 {
                // Hold enrollment lock through the atomic local DB commit:
                // cancel cannot return before an earlier save has completed.
                state.message = match &capture.purpose {
                    Purpose::Enroll(name) => {
                        if this.backend.save(name, &capture.clips).is_ok() {
                            "已保存三段一致声纹；完成简易标定后才会识别身份"
                        } else {
                            "三段不一致、名称重复或保存失败，未登记"
                        }
                    }
                    Purpose::Test(id) => {
                        if this.backend.save_test(id, &capture.clips).is_ok() {
                            "已采集三段测试音"
                        } else {
                            "测试音保存失败，请重录"
                        }
                    }
                };
                state.capture = None;
            } else {
                state.message = "片段已采集，请继续下一句";
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fake {
        saved: Mutex<usize>,
        delay: Duration,
    }
    impl EnrollmentBackend for Fake {
        fn embedding(&self, _: &[i16], _: u64) -> Result<Vec<f32>, String> {
            std::thread::sleep(self.delay);
            Ok(vec![1.; 192])
        }
        fn save(&self, _: &str, clips: &[Vec<f32>]) -> Result<(), String> {
            assert_eq!(clips.len(), 3);
            *self.saved.lock().unwrap() += 1;
            Ok(())
        }
    }
    async fn wait_finished(service: &SpeakerEnrollment) {
        tokio::time::timeout(Duration::from_secs(2), async {
            while service.status().processing {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("synthetic extraction must complete");
    }
    #[tokio::test]
    async fn capture_is_explicit_session_bound_three_clips_and_no_identity_grant() {
        let backend = Arc::new(Fake {
            saved: Mutex::new(0),
            delay: Duration::ZERO,
        });
        let service = SpeakerEnrollment::new(backend.clone());
        let permit = Arc::new(AtomicBool::new(true));
        assert!(
            service
                .begin("d", "s", "人", permit.clone(), false)
                .is_err()
        );
        service.begin("d", "s", "人", permit, true).unwrap();
        service.submit("other", "s", &vec![200; 32000], 16000);
        assert_eq!(service.status().collected, 0);
        for i in 0..3 {
            service.submit("d", "s", &vec![200 + i; 32000], 16000);
            wait_finished(&service).await;
        }
        assert_eq!(*backend.saved.lock().unwrap(), 1);
        assert!(!service.status().active);
        assert!(!service.status().recognition_enabled);
    }
    #[tokio::test]
    async fn revoked_or_cancelled_embedding_cannot_save_or_enter_new_capture() {
        let backend = Arc::new(Fake {
            saved: Mutex::new(0),
            delay: Duration::from_millis(60),
        });
        let service = SpeakerEnrollment::new(backend.clone());
        let permit = Arc::new(AtomicBool::new(true));
        service.begin("d", "s", "甲", permit.clone(), true).unwrap();
        service.submit("d", "s", &vec![200; 32000], 16000);
        service.cancel().unwrap();
        assert!(service.begin("d", "s", "乙", permit.clone(), true).is_err());
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(service.status().collected, 0);
        service.begin("d", "s", "乙", permit.clone(), true).unwrap();
        service.submit("d", "s", &vec![200; 32000], 16000);
        permit.store(false, Ordering::Release);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!service.status().active);
        assert_eq!(*backend.saved.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn resampling_quality_duplicate_and_timeout_are_bounded() {
        let backend = Arc::new(Fake {
            saved: Mutex::new(0),
            delay: Duration::ZERO,
        });
        let service = SpeakerEnrollment::new(backend.clone());
        let permit = Arc::new(AtomicBool::new(true));
        service.begin("d", "s", "甲", permit, true).unwrap();
        for (rate, pcm) in [(24000, vec![200; 48000]), (48000, vec![210; 96000])] {
            service.submit("d", "s", &pcm, rate);
            wait_finished(&service).await;
        }
        assert_eq!(service.status().collected, 2);
        service.submit("d", "s", &vec![210; 96000], 48000);
        assert_eq!(service.status().collected, 2);
        for pcm in [vec![0; 32000], vec![32767; 32000], vec![200; 31999]] {
            service.submit("d", "s", &pcm, 16000);
            assert_eq!(service.status().collected, 2);
        }
        service.cancel().unwrap();
        assert_eq!(*backend.saved.lock().unwrap(), 0);
        struct GatedBackend {
            entered: Arc<tokio::sync::Notify>,
            release: Arc<(Mutex<bool>, std::sync::Condvar)>,
        }
        impl EnrollmentBackend for GatedBackend {
            fn embedding(&self, _: &[i16], _: u64) -> Result<Vec<f32>, String> {
                self.entered.notify_one();
                let (lock, cvar) = &*self.release;
                let mut released = lock.lock().unwrap();
                while !*released {
                    released = cvar.wait(released).unwrap();
                }
                Ok(vec![1.; 192])
            }
            fn save(&self, _: &str, _: &[Vec<f32>]) -> Result<(), String> {
                Ok(())
            }
        }
        struct ReleaseGuard(Arc<(Mutex<bool>, std::sync::Condvar)>);
        impl Drop for ReleaseGuard {
            fn drop(&mut self) {
                let (lock, cvar) = &*self.0;
                *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
                cvar.notify_all();
            }
        }
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let release_guard = ReleaseGuard(release.clone());
        let slow = SpeakerEnrollment::new_with_timeout(
            Arc::new(GatedBackend {
                entered: entered.clone(),
                release,
            }),
            Duration::from_millis(10),
        );
        let permit = Arc::new(AtomicBool::new(true));
        slow.begin("d", "s", "甲", permit.clone(), true).unwrap();
        slow.submit("d", "s", &vec![200; 32000], 16000);
        tokio::time::timeout(Duration::from_secs(2), entered.notified())
            .await
            .expect("slow worker must enter embedding");
        tokio::time::timeout(Duration::from_secs(2), async {
            while slow.status().active {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("embedding timeout must deactivate capture");
        assert!(!slow.status().active);
        assert!(slow.status().processing);
        assert_eq!(
            slow.begin("d", "s", "乙", permit.clone(), true),
            Err("speaker_worker_finishing")
        );
        drop(release_guard);
        wait_finished(&slow).await;
        slow.begin("d", "s", "乙", permit, true).unwrap();
    }
}

#[cfg(test)]
mod calibration_capture_tests {
    use super::*;
    #[derive(Default)]
    struct Recorder {
        enrolled: Mutex<usize>,
        tests: Mutex<Vec<(String, usize)>>,
    }
    impl EnrollmentBackend for Recorder {
        fn embedding(&self, _: &[i16], _: u64) -> Result<Vec<f32>, String> {
            Ok(vec![1.; 192])
        }
        fn save(&self, _: &str, _: &[Vec<f32>]) -> Result<(), String> {
            *self.enrolled.lock().unwrap() += 1;
            Ok(())
        }
        fn save_test(&self, id: &str, clips: &[Vec<f32>]) -> Result<(), String> {
            self.tests.lock().unwrap().push((id.into(), clips.len()));
            Ok(())
        }
    }
    /// 标定测试音走同一套采集与质量检查，只交给 save_test，不新增登记（2026-10-14）。
    #[tokio::test]
    async fn test_capture_hands_three_clips_to_save_test_without_enrolling() {
        let backend = Arc::new(Recorder::default());
        let service = SpeakerEnrollment::new(backend.clone());
        let permit = Arc::new(AtomicBool::new(true));
        assert!(
            service
                .begin_test("d", "s", "bad id!", permit.clone(), true)
                .is_err()
        );
        assert!(
            service
                .begin_test("d", "s", "abc", permit.clone(), false)
                .is_err()
        );
        service.begin_test("d", "s", "abc", permit, true).unwrap();
        for i in 0..3 {
            service.submit("d", "s", &vec![300 + i; 32000], 16000);
            tokio::time::timeout(Duration::from_secs(2), async {
                while service.status().processing {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
            })
            .await
            .unwrap();
        }
        assert_eq!(*backend.tests.lock().unwrap(), vec![("abc".to_owned(), 3)]);
        assert_eq!(*backend.enrolled.lock().unwrap(), 0);
        assert!(!service.status().active);
    }

    #[test]
    fn status_recovers_gracefully_when_state_mutex_is_poisoned() {
        let backend = Arc::new(Recorder::default());
        let service = SpeakerEnrollment::new(backend);
        let poisoned = service.clone();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _guard = poisoned.state.lock().unwrap();
            panic!("simulate panic while holding speaker state lock");
        }));
        let status = service.status();
        assert!(!status.active);
        assert_eq!(status.collected, 0);
        assert!(!status.recognition_enabled);
        assert_eq!(status.message, "声纹状态不可用");
    }
}
