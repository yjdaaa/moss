//! 仅对当前测试服务暂停实际写盘，直到发送线程进入正式等待路径。
use std::sync::{Condvar, Mutex};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Pause(Mutex<bool>, Condvar);

impl Pause {
    pub(super) fn wait(&self) {
        let (ready, _) = self
            .1
            .wait_timeout_while(self.0.lock().unwrap(), Duration::from_secs(15), |ready| {
                !*ready
            })
            .unwrap();
        assert!(*ready, "未进入等待冻结路径");
    }
    pub(super) fn release(&self) {
        *self.0.lock().unwrap() = true;
        self.1.notify_all();
    }
}

#[derive(Default)]
pub(super) struct Gate(std::sync::OnceLock<Pause>);

impl Gate {
    pub(super) fn wait(&self) {
        if let Some(pause) = self.0.get() {
            pause.wait();
        }
    }
    pub(super) fn release(&self) {
        if let Some(pause) = self.0.get() {
            pause.release();
        }
    }
}

impl crate::ApiService {
    pub fn pause_gcode_write_until_waiter_for_test(&self) {
        assert!(
            self.gcode_materializer
                .shared
                .before_write
                .0
                .set(Pause::default())
                .is_ok()
        );
    }
}

impl crate::ApiService {
    pub fn connect_fake_for_test(&self, spec: &laser_device::ConnectionSpec) {
        self.set_laser_connected_spec(spec);
    }

    pub fn finish_gcode_for_test(&self, id: &str) {
        self.gcode_materializer.ensure_workflow_ready(id).unwrap();
    }
}
