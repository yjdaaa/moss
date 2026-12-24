//! 当前线程正在处理的请求是什么时候收到的（2026-12-24，技术书 r137）。
//!
//! 急停要拦下“按下之前就提出、还没发到机器”的运动请求。请求从收到到真正启动之间可能要等刀路落盘、
//! 审批摘要、数据库锁或用户把话说完，所以必须拿**收到时刻**与目标设备最近一次急停比较，
//! 不能等走到启动那一步才读急停计数。各入口（HTTP、小智接入点、语音轮次）在任何等待之前登记，
//! 启动处统一核对；换线程执行时须带着原时刻重新登记。

use std::{cell::Cell, marker::PhantomData, time::Instant};

thread_local! {
    static RECEIVED_AT: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// 离开作用域时恢复上一层的时刻；与线程绑定，不能移到其他线程。
#[must_use]
pub struct RequestScope {
    previous: Option<Instant>,
    _not_send: PhantomData<*const ()>,
}

/// 登记请求的收到时刻。嵌套时保留更早的那个：审批重放、工具转发不会把旧请求变成新请求。
pub fn enter(received_at: Instant) -> RequestScope {
    let previous = RECEIVED_AT.get();
    RECEIVED_AT.set(Some(previous.map_or(received_at, |at| at.min(received_at))));
    RequestScope {
        previous,
        _not_send: PhantomData,
    }
}

/// 当前请求的收到时刻；不在任何请求里时为空。
pub fn received_at() -> Option<Instant> {
    RECEIVED_AT.get()
}

impl Drop for RequestScope {
    fn drop(&mut self) {
        RECEIVED_AT.set(self.previous);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn nested_scopes_keep_the_earliest_time_and_restore_on_exit() {
        assert_eq!(received_at(), None);
        let early = Instant::now();
        let late = early + Duration::from_secs(1);
        let outer = enter(early);
        {
            let _inner = enter(late);
            assert_eq!(received_at(), Some(early), "转发不能把旧请求变成新请求");
        }
        assert_eq!(received_at(), Some(early));
        drop(outer);
        assert_eq!(received_at(), None);
    }
}
