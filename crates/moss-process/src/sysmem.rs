//! 本机物理内存（n156 续）：加载本地大模型前判断“装不装得下、会不会很吃紧”，让不同配置的电脑都能合理降级。
//!
//! 只读系统信息，不引入新依赖：Windows 用 `GlobalMemoryStatusEx`，Linux 读 `/proc/meminfo`，
//! macOS 用 `sysctl hw.memsize` 与 `vm_stat`。任一平台读不到时返回 `None`，调用方按“未知”处理、不拦截。

/// 物理内存（字节）。`available_bytes` 是不换页就能拿到的内存估计，读不到时为 `None`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemMemory {
    pub total_bytes: u64,
    pub available_bytes: Option<u64>,
}

/// 加载一个约需 `need_bytes` 内存的模型时的判断结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryFit {
    /// 可用内存足够（或读不到，按未知不拦截）。
    Fits,
    /// 物理内存总量够，但当前可用偏少：能加载，可能换页变慢——放宽超时并提示。
    Tight {
        available_bytes: u64,
        need_bytes: u64,
    },
    /// 物理内存总量都不够：加载只会长时间换页后失败，直接报清楚原因。
    TooSmall { total_bytes: u64, need_bytes: u64 },
}

impl MemoryFit {
    /// 超时放宽倍数：吃紧时 ×2，其余 ×1。
    pub fn timeout_factor(&self) -> u32 {
        if matches!(self, Self::Tight { .. }) {
            2
        } else {
            1
        }
    }
}

/// 按本机内存判断能否加载约需 `need_bytes` 的模型。
pub fn memory_fit(need_bytes: u64) -> MemoryFit {
    classify_memory(system_memory(), need_bytes)
}

fn classify_memory(mem: Option<SystemMemory>, need_bytes: u64) -> MemoryFit {
    let Some(mem) = mem else {
        return MemoryFit::Fits;
    };
    if mem.total_bytes > 0 && mem.total_bytes < need_bytes {
        return MemoryFit::TooSmall {
            total_bytes: mem.total_bytes,
            need_bytes,
        };
    }
    match mem.available_bytes {
        Some(available) if available < need_bytes => MemoryFit::Tight {
            available_bytes: available,
            need_bytes,
        },
        _ => MemoryFit::Fits,
    }
}

/// 字节数转成“x.x GB”文案。
pub fn gib_text(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

/// 读取本机物理内存；读不到返回 `None`。
pub fn system_memory() -> Option<SystemMemory> {
    imp::system_memory()
}

#[cfg(windows)]
mod imp {
    use super::SystemMemory;
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    pub fn system_memory() -> Option<SystemMemory> {
        let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: status 已按要求填好 dwLength，函数只写入该结构体
        if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
            return None;
        }
        Some(SystemMemory {
            total_bytes: status.ullTotalPhys,
            available_bytes: Some(status.ullAvailPhys),
        })
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::SystemMemory;

    pub fn system_memory() -> Option<SystemMemory> {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        super::parse_proc_meminfo(&text)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::SystemMemory;
    use std::process::{Command, Stdio};

    fn run(cmd: &str, args: &[&str]) -> Option<String> {
        let out = Command::new(cmd)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn system_memory() -> Option<SystemMemory> {
        let total_bytes = run("/usr/sbin/sysctl", &["-n", "hw.memsize"])?
            .trim()
            .parse::<u64>()
            .ok()?;
        let available_bytes = run("/usr/bin/vm_stat", &[]).and_then(|t| super::parse_vm_stat(&t));
        Some(SystemMemory {
            total_bytes,
            available_bytes,
        })
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod imp {
    use super::SystemMemory;

    pub fn system_memory() -> Option<SystemMemory> {
        None
    }
}

/// 解析 `/proc/meminfo`（单位 kB）：`MemTotal` 与 `MemAvailable`。
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn parse_proc_meminfo(text: &str) -> Option<SystemMemory> {
    let field = |name: &str| {
        text.lines().find_map(|line| {
            let rest = line.strip_prefix(name)?.strip_prefix(':')?;
            rest.split_whitespace().next()?.parse::<u64>().ok()
        })
    };
    let total_kb = field("MemTotal")?;
    Some(SystemMemory {
        total_bytes: total_kb.saturating_mul(1024),
        available_bytes: field("MemAvailable").map(|kb| kb.saturating_mul(1024)),
    })
}

/// 解析 macOS `vm_stat`：可用 ≈ (free + inactive + speculative + purgeable) × 页大小。
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn parse_vm_stat(text: &str) -> Option<u64> {
    let page_size = text
        .lines()
        .next()
        .and_then(|l| l.split("page size of ").nth(1))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|n| n.parse::<u64>().ok())?;
    let pages = |name: &str| {
        text.lines()
            .find_map(|line| {
                let rest = line.strip_prefix(name)?.strip_prefix(':')?;
                rest.trim().trim_end_matches('.').parse::<u64>().ok()
            })
            .unwrap_or(0)
    };
    let total_pages = pages("Pages free")
        + pages("Pages inactive")
        + pages("Pages speculative")
        + pages("Pages purgeable");
    Some(total_pages.saturating_mul(page_size))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * 1024 * 1024;

    #[test]
    fn classify_covers_unknown_fits_tight_and_too_small() {
        assert_eq!(
            classify_memory(None, 8 * GIB),
            MemoryFit::Fits,
            "读不到按未知不拦截"
        );
        let mem = |total, avail| {
            Some(SystemMemory {
                total_bytes: total,
                available_bytes: avail,
            })
        };
        assert_eq!(
            classify_memory(mem(16 * GIB, Some(10 * GIB)), 6 * GIB),
            MemoryFit::Fits
        );
        assert_eq!(
            classify_memory(mem(8 * GIB, Some(3 * GIB)), 6 * GIB),
            MemoryFit::Tight {
                available_bytes: 3 * GIB,
                need_bytes: 6 * GIB
            }
        );
        assert_eq!(
            classify_memory(mem(4 * GIB, Some(2 * GIB)), 6 * GIB),
            MemoryFit::TooSmall {
                total_bytes: 4 * GIB,
                need_bytes: 6 * GIB
            }
        );
        assert_eq!(
            classify_memory(mem(8 * GIB, None), 6 * GIB),
            MemoryFit::Fits,
            "可用量读不到不算吃紧"
        );
        assert_eq!(
            MemoryFit::Tight {
                available_bytes: 0,
                need_bytes: 1
            }
            .timeout_factor(),
            2
        );
        assert_eq!(MemoryFit::Fits.timeout_factor(), 1);
    }

    #[test]
    fn parses_proc_meminfo_and_vm_stat() {
        let meminfo = "MemTotal:       16303428 kB\nMemFree:          512000 kB\nMemAvailable:    8000000 kB\n";
        assert_eq!(
            parse_proc_meminfo(meminfo),
            Some(SystemMemory {
                total_bytes: 16_303_428 * 1024,
                available_bytes: Some(8_000_000 * 1024)
            })
        );
        assert_eq!(parse_proc_meminfo("garbage"), None);

        let vm = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free:                                    67259.\nPages active:                                 343167.\nPages inactive:                               334020.\nPages speculative:                              8536.\nPages purgeable:                                5353.\n";
        assert_eq!(
            parse_vm_stat(vm),
            Some((67_259 + 334_020 + 8_536 + 5_353) * 16_384)
        );
        assert_eq!(parse_vm_stat("no header"), None);
    }

    #[test]
    fn current_machine_reports_plausible_memory() {
        if let Some(mem) = system_memory() {
            assert!(mem.total_bytes > 256 * 1024 * 1024, "{mem:?}");
            if let Some(avail) = mem.available_bytes {
                assert!(avail <= mem.total_bytes, "{mem:?}");
            }
        }
    }
}
