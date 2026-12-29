//! Unix / macOS 全后代进程树跟踪与安全回收。
//!
//! Claude Code 等 CLI 会为每条子命令新建进程组或会话（`setpgid` / `setsid`），仅靠
//! `kill(-root_pgid, SIGKILL)` 无法命中脱离根进程组的后代。本模块按操作系统原生进程表
//! （macOS `libproc` / Linux `/proc/<pid>/stat`）持续跟踪从根进程派生的全部后代，
//! 每次发信号前按内核进程启动时间核验 PID 归属以防 PID 复用误杀，并硬排除 MOSS 自身及全部祖先进程。
//! 已知边界：若后代刻意双 fork 且中间父进程在两次扫描间隔内提前退出并另建会话，按父子链可能无法追溯到该孤儿。

use super::{REAP_DEADLINE, wait_exited_without_reaping};
use std::{
    collections::{HashMap, HashSet},
    process::{Child, ExitStatus},
    thread,
    time::{Duration, Instant},
};

const GRACEFUL_DEADLINE: Duration = Duration::from_millis(150);
const GRACEFUL_POLL: Duration = Duration::from_millis(15);
const KILL_POLL: Duration = Duration::from_millis(25);

/// 进程内核启动时间戳，用于防止 PID 复用后误杀无关进程。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ProcStart {
    pub sec: i64,
    pub sub: i64,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ProcInfo {
    pub pid: libc::pid_t,
    pub ppid: libc::pid_t,
    pub pgid: libc::pid_t,
    pub start: ProcStart,
    pub is_zombie: bool,
}

#[cfg(target_os = "macos")]
pub(super) fn process_info(pid: libc::pid_t) -> Option<ProcInfo> {
    if pid <= 1 {
        return None;
    }
    let mut bsd: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let expected = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: read-only Darwin libproc query into zeroed proc_bsdinfo.
    let rc = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut bsd as *mut libc::proc_bsdinfo).cast(),
            expected,
        )
    };
    if rc < expected || i32::try_from(bsd.pbi_pid).ok() != Some(pid) {
        return None;
    }
    Some(ProcInfo {
        pid,
        ppid: i32::try_from(bsd.pbi_ppid).unwrap_or(0),
        pgid: i32::try_from(bsd.pbi_pgid).unwrap_or(0),
        start: ProcStart {
            sec: bsd.pbi_start_tvsec as i64,
            sub: bsd.pbi_start_tvusec as i64,
        },
        is_zombie: bsd.pbi_status == libc::SZOMB,
    })
}

#[cfg(target_os = "macos")]
pub(super) fn list_all_pids() -> Vec<libc::pid_t> {
    // SAFETY: proc_listallpids(NULL, 0) returns the number of active PIDs.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if count <= 0 {
        return Vec::new();
    }
    let cap = (count as usize).saturating_add(128);
    let mut pids: Vec<libc::pid_t> = vec![0; cap];
    let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
    // SAFETY: pids buffer is sized for `bytes`.
    let actual = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    if actual <= 0 {
        return Vec::new();
    }
    let n = (actual as usize).min(pids.len());
    pids.truncate(n);
    pids
}

#[cfg(target_os = "macos")]
pub(super) fn snapshot_all() -> Vec<ProcInfo> {
    list_all_pids()
        .into_iter()
        .filter(|&pid| pid > 1)
        .filter_map(process_info)
        .collect()
}

#[cfg(any(target_os = "linux", test))]
fn parse_linux_stat(pid: libc::pid_t, raw: &str) -> Option<ProcInfo> {
    let close = raw.rfind(')')?;
    let mut fields = raw.get(close + 2..)?.split_whitespace();
    let state = fields.next()?;
    let ppid: libc::pid_t = fields.next()?.parse().ok()?;
    let pgid: libc::pid_t = fields.next()?.parse().ok()?;
    let starttime: i64 = fields.nth(16)?.parse().ok()?;
    Some(ProcInfo {
        pid,
        ppid,
        pgid,
        start: ProcStart {
            sec: starttime,
            sub: 0,
        },
        is_zombie: matches!(state, "Z" | "X" | "x"),
    })
}

#[cfg(target_os = "linux")]
fn process_info(pid: libc::pid_t) -> Option<ProcInfo> {
    if pid <= 1 {
        return None;
    }
    let raw = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    parse_linux_stat(pid, &String::from_utf8_lossy(&raw))
}

#[cfg(target_os = "linux")]
fn snapshot_all() -> Vec<ProcInfo> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if let Ok(pid) = name.parse::<libc::pid_t>()
            && let Some(info) = process_info(pid)
        {
            out.push(info);
        }
    }
    out
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn snapshot_all() -> Vec<ProcInfo> {
    Vec::new()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn process_info(_pid: libc::pid_t) -> Option<ProcInfo> {
    None
}

pub(super) fn collect_protected_pids(
    all: &[ProcInfo],
) -> (HashSet<libc::pid_t>, HashSet<libc::pid_t>) {
    // SAFETY: getpid/getpgrp are always safe read-only POSIX calls.
    let self_pid = unsafe { libc::getpid() };
    let self_pgid = unsafe { libc::getpgrp() };
    let mut pids = HashSet::from([0, 1, self_pid]);
    let mut pgids = HashSet::from([0, 1, self_pgid]);
    let by_pid: HashMap<libc::pid_t, &ProcInfo> = all.iter().map(|p| (p.pid, p)).collect();
    let mut cur = self_pid;
    for _ in 0..128 {
        let Some(info) = by_pid.get(&cur) else {
            break;
        };
        pgids.insert(info.pgid);
        if info.ppid <= 1 || !pids.insert(info.ppid) {
            break;
        }
        cur = info.ppid;
    }
    (pids, pgids)
}

pub(super) struct ProcessTreeTracker {
    root_pid: libc::pid_t,
    root_pgid: libc::pid_t,
    root_start: Option<ProcStart>,
    protected_pids: HashSet<libc::pid_t>,
    protected_pgids: HashSet<libc::pid_t>,
    /// 跟踪到的全部后代（含已脱离根进程组的子/孙进程）：pid -> 内核启动时间
    tracked: HashMap<libc::pid_t, ProcStart>,
    // 只从已确认的后代组长登记。组长先退出时，后台命令仍持有这个组号。
    private_groups: HashMap<libc::pid_t, ProcStart>,
    root_reaped: bool,
    all_reaped: bool,
}

impl ProcessTreeTracker {
    pub(super) fn new(root_pid: libc::pid_t) -> Self {
        let all = snapshot_all();
        let (protected_pids, protected_pgids) = collect_protected_pids(&all);
        let protected_root = root_pid <= 1 || protected_pids.contains(&root_pid);
        let root_start = (!protected_root)
            .then(|| {
                all.iter()
                    .find(|p| p.pid == root_pid)
                    .map(|p| p.start)
                    .or_else(|| process_info(root_pid).map(|p| p.start))
            })
            .flatten();
        let mut tracker = Self {
            root_pid,
            root_pgid: root_pid,
            root_start,
            protected_pids,
            protected_pgids,
            tracked: HashMap::new(),
            private_groups: HashMap::new(),
            root_reaped: protected_root,
            all_reaped: protected_root,
        };
        if !protected_root {
            tracker.refresh_from(&all);
        }
        tracker
    }

    pub(super) fn pgid(&self) -> libc::pid_t {
        self.root_pgid
    }

    pub(super) fn refresh(&mut self) {
        let all = snapshot_all();
        self.refresh_from(&all);
    }

    pub(super) fn refresh_from(&mut self, all: &[ProcInfo]) {
        if self.protected_pids.contains(&self.root_pid) || self.root_pid <= 1 {
            return;
        }
        if !self.root_reaped && self.root_start.is_none() {
            self.root_start = all.iter().find(|p| p.pid == self.root_pid).map(|p| p.start);
        }
        let by_pid: HashMap<libc::pid_t, &ProcInfo> = all.iter().map(|p| (p.pid, p)).collect();
        // 清理已退出或 PID 已被无关进程复用的历史条目
        self.tracked
            .retain(|pid, start| by_pid.get(pid).is_some_and(|info| info.start == *start));
        let root_still_ours = !self.root_reaped
            && by_pid
                .get(&self.root_pid)
                .is_some_and(|info| self.root_start.is_none_or(|start| info.start == start));

        // 先核对整张快照，避免先看到新组成员、后看到复用编号的新组长时误认。
        let occupied: HashSet<_> = all.iter().map(|p| p.pgid).collect();
        self.private_groups.retain(|group, birth| {
            occupied.contains(group)
                && by_pid
                    .get(group)
                    .is_none_or(|leader| leader.start == *birth && leader.pgid == *group)
        });
        // 已经跟踪的后代也可能稍后才 setsid/setpgid。
        for info in all {
            if self.tracked.contains_key(&info.pid)
                && info.pid == info.pgid
                && !self.protected_pgids.contains(&info.pgid)
            {
                self.private_groups.insert(info.pid, info.start);
            }
        }

        loop {
            let mut added = false;
            for info in all {
                if info.pid <= 1
                    || info.pid == self.root_pid
                    || self.protected_pids.contains(&info.pid)
                    || self.tracked.contains_key(&info.pid)
                {
                    continue;
                }
                let by_root_parent = root_still_ours && info.ppid == self.root_pid;
                // The session ID stays pinned until try_wait, even when libproc
                // no longer lists the zombie leader. Orphans can retain this session.
                let by_root_group = !self.root_reaped
                    && (info.pgid == self.root_pgid
                        || (info.ppid == 1 && unsafe { libc::getsid(info.pid) } == self.root_pid));
                let by_tracked_parent = self.tracked.contains_key(&info.ppid);
                let by_tracked_group = self.private_groups.contains_key(&info.pgid);
                if by_root_parent || by_root_group || by_tracked_parent || by_tracked_group {
                    self.tracked.insert(info.pid, info.start);
                    if info.pid == info.pgid && !self.protected_pgids.contains(&info.pgid) {
                        self.private_groups.insert(info.pid, info.start);
                    }
                    added = true;
                }
            }
            if !added {
                break;
            }
        }
    }

    fn signal_verified_pid(&self, pid: libc::pid_t, expected: ProcStart, sig: libc::c_int) {
        if pid <= 1 || self.protected_pids.contains(&pid) {
            return;
        }
        let Some(live) = process_info(pid) else {
            return;
        };
        if live.start != expected || live.is_zombie {
            return;
        }
        // SAFETY: pid verified against kernel start time right before signaling.
        unsafe {
            let _ = libc::kill(pid, sig);
        }
    }

    fn signal_tree(&mut self, sig: libc::c_int) {
        self.refresh();
        if !self.root_reaped
            && self.root_pgid > 1
            && !self.protected_pgids.contains(&self.root_pgid)
        {
            // The child is still ours and unreaped. Only the private root
            // group is signalled collectively, never a descendant's mutable PGID.
            if wait_exited_without_reaping(self.root_pid, true).is_ok()
                && process_info(self.root_pid).is_none_or(|p| Some(p.start) == self.root_start)
            {
                unsafe {
                    let _ = libc::kill(-self.root_pgid, sig);
                }
            }
        }
        for (&pid, &start) in &self.tracked {
            self.signal_verified_pid(pid, start, sig);
        }
    }

    fn has_living_tracked(&self) -> bool {
        self.tracked.iter().any(|(&pid, &start)| {
            process_info(pid).is_some_and(|live| live.start == start && !live.is_zombie)
        })
    }

    fn has_living_root_group_members(&self) -> bool {
        if self.root_reaped {
            return false;
        }
        snapshot_all().iter().any(|info| {
            info.pgid == self.root_pgid
                && info.pid != self.root_pid
                && !self.protected_pids.contains(&info.pid)
                && !info.is_zombie
        })
    }

    /// 回收整个进程树（含自建进程组/会话的后代）：
    /// - `graceful == true`（停止/超时/切档等提前中止）先发 `SIGTERM` 给 CLI 极短收尾时间；
    /// - 再进入 `SIGKILL` 收敛循环，持续扫描回收过程中新冒出的后代，直到全部退出或达到 `REAP_DEADLINE`。
    pub(super) fn reap(&mut self, child: &mut Child, graceful: bool) -> (Option<ExitStatus>, bool) {
        if self.protected_pids.contains(&self.root_pid) || self.root_pid <= 1 {
            return (None, false);
        }
        self.refresh();
        if graceful {
            if let Some(start) = self.root_start {
                self.signal_verified_pid(self.root_pid, start, libc::SIGTERM);
            }
            let grace_start = Instant::now();
            while grace_start.elapsed() < GRACEFUL_DEADLINE {
                self.refresh();
                let root_exited =
                    matches!(wait_exited_without_reaping(self.root_pid, true), Ok(true));
                if root_exited
                    && !self.has_living_tracked()
                    && !self.has_living_root_group_members()
                {
                    break;
                }
                thread::sleep(GRACEFUL_POLL);
            }
        }

        let started = Instant::now();
        let mut exit_status: Option<ExitStatus> = None;
        let mut clean_scans = 0u8;

        loop {
            // Suspend known parents before the last scan so late forks stay attributable.
            self.signal_tree(libc::SIGSTOP);
            self.signal_tree(libc::SIGKILL);
            if !self.root_reaped {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        exit_status = Some(status);
                        self.root_reaped = true;
                    }
                    Ok(None) => {}
                    Err(_) => {
                        self.root_reaped = true;
                    }
                }
            }
            self.refresh();
            let root_done = self.root_reaped;
            let tracked_alive = self.has_living_tracked();
            let group_alive = self.has_living_root_group_members();
            if root_done && !tracked_alive && !group_alive {
                clean_scans += 1;
                if clean_scans >= 2 {
                    self.all_reaped = true;
                    return (exit_status, true);
                }
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            clean_scans = 0;
            if started.elapsed() >= REAP_DEADLINE {
                if !self.root_reaped
                    && let Ok(Some(status)) = child.try_wait()
                {
                    exit_status = Some(status);
                    self.root_reaped = true;
                }
                return (exit_status, false);
            }
            thread::sleep(KILL_POLL);
        }
    }

    /// macOS 主路径将责任查询发现的后代或看守刚启动的 CLI（含其独立进程组）提前登记进跟踪器，
    /// 保证后代主动 disclaim 或看守被外部杀掉时仍能按父链/私有组追回。
    #[cfg(target_os = "macos")]
    pub(super) fn note_descendant(
        &mut self,
        pid: libc::pid_t,
        start: ProcStart,
        pgid: libc::pid_t,
    ) {
        if pid <= 1 || pid == self.root_pid || self.protected_pids.contains(&pid) {
            return;
        }
        self.tracked.insert(pid, start);
        if pgid == pid && !self.protected_pgids.contains(&pgid) {
            self.private_groups.insert(pid, start);
        }
    }

    /// 返回当前跟踪器中所有仍存活（非僵尸、启动时间一致）的后代及根进程组成员。
    #[cfg(target_os = "macos")]
    pub(super) fn collect_living_targets(&self, all: &[ProcInfo]) -> Vec<(libc::pid_t, ProcStart)> {
        let by_pid: HashMap<libc::pid_t, &ProcInfo> = all.iter().map(|p| (p.pid, p)).collect();
        let mut out = Vec::new();
        for (&pid, &start) in &self.tracked {
            if let Some(info) = by_pid.get(&pid)
                && !info.is_zombie
                && info.start == start
                && !self.protected_pids.contains(&pid)
            {
                out.push((pid, start));
            }
        }
        if !self.root_reaped {
            for info in all {
                if info.pgid == self.root_pgid
                    && info.pid > 1
                    && info.pid != self.root_pid
                    && !self.protected_pids.contains(&info.pid)
                    && !info.is_zombie
                {
                    out.push((info.pid, info.start));
                }
            }
        }
        out
    }

    /// macOS 主路径由看守清理完成并 `waitpid` 后标记已回收，避免 `Drop` 重复发信号。
    #[cfg(target_os = "macos")]
    pub(super) fn mark_all_reaped(&mut self) {
        self.root_reaped = true;
        self.all_reaped = true;
    }

    /// 后备回收：当 macOS 责任看守进程本身被外部杀掉时，沿用扫描方案回收尚未 `waitpid` 的看守进程组及可追溯后代。
    #[cfg(target_os = "macos")]
    pub(super) fn reap_raw_pid(&mut self) -> bool {
        if self.protected_pids.contains(&self.root_pid) || self.root_pid <= 1 {
            return false;
        }
        let started = Instant::now();
        let mut clean_scans = 0u8;
        loop {
            self.signal_tree(libc::SIGSTOP);
            self.signal_tree(libc::SIGKILL);
            if !self.root_reaped {
                let mut status: libc::c_int = 0;
                // SAFETY: non-blocking waitpid on our own spawned supervisor child.
                let rc = unsafe { libc::waitpid(self.root_pid, &mut status, libc::WNOHANG) };
                if rc == self.root_pid
                    || (rc < 0
                        && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD))
                {
                    self.root_reaped = true;
                }
            }
            self.refresh();
            if self.root_reaped
                && !self.has_living_tracked()
                && !self.has_living_root_group_members()
            {
                clean_scans += 1;
                if clean_scans >= 2 {
                    self.all_reaped = true;
                    return true;
                }
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            clean_scans = 0;
            if started.elapsed() >= REAP_DEADLINE {
                if !self.root_reaped {
                    let mut status: libc::c_int = 0;
                    unsafe {
                        let _ = libc::waitpid(self.root_pid, &mut status, libc::WNOHANG);
                    }
                    self.root_reaped = true;
                }
                return false;
            }
            thread::sleep(KILL_POLL);
        }
    }
}

impl Drop for ProcessTreeTracker {
    fn drop(&mut self) {
        if !self.all_reaped && self.root_pid > 1 {
            self.signal_tree(libc::SIGKILL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_stat_parser_handles_spaces_and_parentheses_in_comm() {
        let line = "4242 (bash (sub) 1) S 1000 2000 2000 0 -1 4194304 10 0 0 0 1 2 0 0 20 0 1 0 987654321 12345 100";
        let info = parse_linux_stat(4242, line).unwrap();
        assert_eq!(info.pid, 4242);
        assert_eq!(info.ppid, 1000);
        assert_eq!(info.pgid, 2000);
        assert_eq!(info.start.sec, 987_654_321);
        assert!(!info.is_zombie);

        let zombie = "4243 (cmd) Z 1000 2000 2000 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 111 0 0";
        assert!(parse_linux_stat(4243, zombie).unwrap().is_zombie);
    }

    #[test]
    fn tracker_never_signals_self_or_pid_with_mismatched_start_time() {
        let all = snapshot_all();
        let (protected_pids, _) = collect_protected_pids(&all);
        let self_pid = unsafe { libc::getpid() };
        assert!(protected_pids.contains(&self_pid));
        assert!(protected_pids.contains(&0));
        assert!(protected_pids.contains(&1));

        // 传入 MOSS 自身 PID 时必须拒绝跟踪（绝不连坐当前进程的其他子进程）
        let self_tracker = ProcessTreeTracker::new(self_pid);
        assert!(self_tracker.tracked.is_empty());
        assert!(self_tracker.all_reaped);

        // 对独立子进程传入错误启动时间时绝不发信号（防 PID 复用误杀）
        let mut bystander = std::process::Command::new("/bin/sleep")
            .arg("5")
            .spawn()
            .unwrap();
        let bystander_pid = bystander.id() as libc::pid_t;
        self_tracker.signal_verified_pid(
            bystander_pid,
            ProcStart { sec: -1, sub: -1 },
            libc::SIGKILL,
        );
        std::thread::sleep(Duration::from_millis(50));
        assert!(
            bystander.try_wait().unwrap().is_none(),
            "启动时间不匹配时绝不得误杀复用 PID"
        );
        let _ = bystander.kill();
        let _ = bystander.wait();
    }

    #[test]
    fn private_group_survives_leader_but_not_reuse_or_empty_snapshot() {
        let info = |pid, ppid, pgid, sec| ProcInfo {
            pid,
            ppid,
            pgid,
            start: ProcStart { sec, sub: 0 },
            is_zombie: false,
        };
        let root = info(900001, 100, 900001, 1);
        let leader = info(900002, root.pid, 900002, 2);
        let orphan = info(900003, 1, leader.pid, 3);
        let later = info(900004, 1, leader.pid, 4);
        // Synthetic snapshots only. No signals, including on drop.
        let mut t = ProcessTreeTracker::new(1);
        t.root_pid = root.pid;
        t.root_pgid = root.pid;
        t.root_reaped = false;
        let protected = info(900006, root.pid, 900006, 2);
        let bystander = info(900007, 1, protected.pid, 3);
        t.protected_pgids.insert(protected.pgid);
        t.refresh_from(&[root, leader, protected, bystander]);
        assert!(!t.tracked.contains_key(&bystander.pid));
        t.refresh_from(&[root, orphan, bystander]);
        assert!(!t.tracked.contains_key(&bystander.pid));
        assert!(t.tracked.contains_key(&orphan.pid));
        t.refresh_from(&[root, later]);
        assert!(t.tracked.contains_key(&later.pid));
        let reused = info(leader.pid, 1, leader.pid, 5);
        let unrelated = info(900005, 1, reused.pid, 6);
        t.refresh_from(&[root, unrelated, reused]);
        assert!(t.tracked.is_empty());
        t.refresh_from(&[root, leader]);
        t.refresh_from(&[root]);
        t.refresh_from(&[root, unrelated]);
        assert!(t.tracked.is_empty());
    }
}
