//! 子进程所在的 Job Object 句柄（Windows）：句柄关闭（含 MOSS 异常退出）时结束所有已纳入该 Job 的进程。
//! 供 `moss-voice`（OneJev、本地视觉、受管克隆）、`moss-voice-providers`（`moss-voice-local`、`speech.cpp`）
//! 与 `moss-voice-host`（Laya）统一共用。另提供 [`sysmem`]：加载本地大模型前读取本机物理内存。
//!
//! 已知边界：调用方均经稳定版 `std::process::Command::spawn` 启动子进程（`std` 未稳定暴露
//! `PROC_THREAD_ATTRIBUTE_JOB_LIST`，且 `Command::spawn` 内部会立即关闭 `hThread` 导致无法对
//! `Child` 安全配对 `CREATE_SUSPENDED` + `ResumeThread`），因此 [`JobHandle::for_child`] 只能在
//! `spawn` 返回后调用 `AssignProcessToJobObject`。若子进程本身是启动器（如 Windows `.venv` 的
//! `python.exe` 包装器），极短窗口期内提前派生的内层进程可能落在该 Job 之外。

#[cfg(windows)]
mod imp {
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
        TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};

    const SYNCHRONIZE: u32 = 0x0010_0000;
    const REAP_TIMEOUT: Duration = Duration::from_secs(5);
    const REAP_POLL_INTERVAL: Duration = Duration::from_millis(20);

    #[repr(C)]
    struct JobPidListBuf {
        number_of_assigned_processes: u32,
        number_of_process_ids_in_list: u32,
        process_id_list: [usize; 64],
    }

    /// 子进程所在的 Job Object；句柄关闭（含 MOSS 异常退出）时结束整个进程树。
    pub struct JobHandle(HANDLE);

    // 句柄由单一拥有者持有或在互斥锁保护下访问；Win32 Job Object 句柄本身支持跨线程操作。
    unsafe impl Send for JobHandle {}
    unsafe impl Sync for JobHandle {}

    impl JobHandle {
        /// 为已启动子进程创建启用 `KILL_ON_JOB_CLOSE` 的 Job Object 并绑定该进程（`spawn` 后置绑定，已知极短启动器派生窗口见模块说明）。
        pub fn for_child(child: &std::process::Child) -> Option<Self> {
            use std::os::windows::io::AsRawHandle;
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return None;
                }
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let configured = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if configured == 0 || AssignProcessToJobObject(job, child.as_raw_handle()) == 0 {
                    CloseHandle(job);
                    return None;
                }
                Some(Self(job))
            }
        }

        /// 主动结束 Job Object 中的整个进程树。
        pub fn terminate(&self) {
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }

        /// 主动结束 Job Object 内已纳入的全部进程，并等待其内核对象变为已退出态（释放 DLL / 文件锁）。
        pub fn terminate_and_wait(&self) {
            let deadline = Instant::now() + REAP_TIMEOUT;
            // 先快照当前 Job 内全部进程 SYNCHRONIZE 句柄，再执行 TerminateJobObject，避免仅凭 ActiveProcesses==0 早于内核进程对象置位返回
            let handles = self.open_member_handles();
            self.terminate();
            for handle in handles {
                let remain_ms = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .min(u32::MAX as u128) as u32;
                unsafe {
                    let _ = WaitForSingleObject(handle, remain_ms);
                    CloseHandle(handle);
                }
            }
            loop {
                let active = unsafe {
                    let mut usage: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
                    let ok = QueryInformationJobObject(
                        self.0,
                        JobObjectBasicAccountingInformation,
                        (&mut usage as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                        std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                        std::ptr::null_mut(),
                    );
                    if ok == 0 { 0 } else { usage.ActiveProcesses }
                };
                if active == 0 || Instant::now() >= deadline {
                    break;
                }
                for handle in self.open_member_handles() {
                    let remain_ms = deadline
                        .saturating_duration_since(Instant::now())
                        .as_millis()
                        .min(u32::MAX as u128) as u32;
                    unsafe {
                        let _ = WaitForSingleObject(handle, remain_ms);
                        CloseHandle(handle);
                    }
                }
                if Instant::now() < deadline {
                    std::thread::sleep(REAP_POLL_INTERVAL);
                }
            }
            let _ = WAIT_OBJECT_0;
        }

        fn open_member_handles(&self) -> Vec<HANDLE> {
            let mut out = Vec::new();
            unsafe {
                let mut buf: JobPidListBuf = std::mem::zeroed();
                let ok = QueryInformationJobObject(
                    self.0,
                    JobObjectBasicProcessIdList,
                    (&mut buf as *mut JobPidListBuf).cast(),
                    std::mem::size_of::<JobPidListBuf>() as u32,
                    std::ptr::null_mut(),
                );
                if ok != 0 {
                    let count =
                        (buf.number_of_process_ids_in_list as usize).min(buf.process_id_list.len());
                    for &pid in &buf.process_id_list[..count] {
                        if let Ok(pid_u32) = u32::try_from(pid)
                            && pid_u32 != 0
                        {
                            let h = OpenProcess(SYNCHRONIZE, 0, pid_u32);
                            if !h.is_null() {
                                out.push(h);
                            }
                        }
                    }
                }
            }
            out
        }
    }

    impl Drop for JobHandle {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    /// 非 Windows 平台没有 Job Object；停止时由调用方直接结束子进程。
    pub struct JobHandle;

    impl JobHandle {
        pub fn for_child(_child: &std::process::Child) -> Option<Self> {
            None
        }

        pub fn terminate(&self) {}

        pub fn terminate_and_wait(&self) {}
    }
}

pub use imp::JobHandle;

pub mod sysmem;

#[cfg(test)]
mod tests {
    use super::JobHandle;

    #[test]
    fn job_handle_type_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<JobHandle>();
    }

    #[test]
    fn job_handle_terminate_and_wait_reaps_spawned_child() {
        let mut child = if cfg!(windows) {
            std::process::Command::new("ping")
                .args(["-n", "30", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap()
        } else {
            std::process::Command::new("sleep")
                .arg("30")
                .spawn()
                .unwrap()
        };
        let job = JobHandle::for_child(&child);
        if cfg!(windows) {
            let job = job.expect("Windows child must bind to JobHandle");
            job.terminate_and_wait();
            assert!(
                matches!(child.try_wait(), Ok(Some(_))),
                "child inside JobHandle must already have exited when terminate_and_wait returns"
            );
        } else {
            assert!(job.is_none());
            let _ = child.kill();
        }
        let _ = child.wait();
    }
}
