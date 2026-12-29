//! Windows 路径的 `\\?\` 逐字前缀。
//!
//! `std::fs::canonicalize` 在 Windows 上返回带 `\\?\` 前缀的路径（如 `\\?\C:\Users\…`）。程序自己读写没问题，
//! 但显示给用户很怪，资源管理器（`explorer.exe`）也打不开它。规范化之后统一去掉：普通盘符变回 `C:\…`，
//! 网络共享 `\\?\UNC\服务器\共享\…` 变回 `\\服务器\共享\…`。去掉后超过 260 个字符（老程序的路径上限）的保持原样。

use std::path::{Path, PathBuf};

/// 老 Windows 程序认的最长路径（含结尾空字符）：去掉前缀后达到它就保留前缀，免得反而打不开
#[cfg(any(windows, test))]
const MAX_PATH: usize = 260;

/// 为测试创建指定逻辑大小的稀疏文件：Windows NTFS 须先 `FSCTL_SET_SPARSE`，否则 `set_len` 会真实占满数 GB 磁盘。
#[doc(hidden)]
pub fn create_sparse_file(path: &Path, size: u64) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::File::create(path)?;
    #[cfg(windows)]
    mark_windows_sparse(&file);
    file.set_len(size)
}

#[cfg(windows)]
fn mark_windows_sparse(file: &std::fs::File) {
    use std::os::windows::io::AsRawHandle;
    const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;
    unsafe extern "system" {
        fn DeviceIoControl(
            h_device: *mut std::ffi::c_void,
            dw_io_control_code: u32,
            lp_in_buffer: *const std::ffi::c_void,
            n_in_buffer_size: u32,
            lp_out_buffer: *mut std::ffi::c_void,
            n_out_buffer_size: u32,
            lp_bytes_returned: *mut u32,
            lp_overlapped: *mut std::ffi::c_void,
        ) -> i32;
    }
    let mut returned: u32 = 0;
    // 不支持稀疏的卷（如 FAT32）静默回退普通 set_len
    unsafe {
        let _ = DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_SPARSE,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        );
    }
}

/// 去掉 Windows 的 `\\?\` 逐字前缀；不是 Windows 时原样返回。
pub fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(stripped) = path.to_str().and_then(strip_verbatim) {
            return PathBuf::from(stripped);
        }
    }
    path
}

/// 能去掉前缀时返回去掉后的写法：只认 `\\?\X:\…`（X 为字母）与 `\\?\UNC\…`，其余（设备路径等）不动。
#[cfg(any(windows, test))]
pub(crate) fn strip_verbatim(raw: &str) -> Option<String> {
    let rest = raw.strip_prefix(r"\\?\")?;
    let stripped = if let Some(share) = rest.strip_prefix(r"UNC\") {
        format!(r"\\{share}")
    } else {
        let bytes = rest.as_bytes();
        let drive = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\';
        if !drive {
            return None;
        }
        rest.to_owned()
    };
    (stripped.chars().count() < MAX_PATH).then_some(stripped)
}

#[cfg(test)]
mod tests {
    use super::strip_verbatim;

    #[test]
    fn verbatim_prefix_is_removed_from_drive_and_share_paths_only() {
        assert_eq!(
            strip_verbatim(r"\\?\C:\Users\me\AppData\Roaming\moss").as_deref(),
            Some(r"C:\Users\me\AppData\Roaming\moss")
        );
        assert_eq!(
            strip_verbatim(r"\\?\UNC\nas\share\moss").as_deref(),
            Some(r"\\nas\share\moss")
        );
        // 没有前缀、设备路径、去掉后超长的都不动
        assert_eq!(strip_verbatim(r"C:\moss"), None);
        assert_eq!(strip_verbatim(r"\\?\Volume{1234}\moss"), None);
        let long = format!(r"\\?\C:\{}", "a".repeat(300));
        assert_eq!(strip_verbatim(&long), None);
    }

    #[test]
    fn create_sparse_file_reports_logical_size_without_allocating_disk_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nested").join("weights.bin");
        let size = 1u64 << 30;
        super::create_sparse_file(&file, size).unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().len(), size);
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            unsafe extern "system" {
                fn GetCompressedFileSizeW(
                    lp_file_name: *const u16,
                    lp_file_size_high: *mut u32,
                ) -> u32;
            }
            let wide: Vec<u16> = file.as_os_str().encode_wide().chain(Some(0)).collect();
            let mut high: u32 = 0;
            let low = unsafe { GetCompressedFileSizeW(wide.as_ptr(), &mut high) };
            assert_ne!(low, u32::MAX, "GetCompressedFileSizeW failed");
            let allocated = ((high as u64) << 32) | (low as u64);
            assert!(
                allocated < (1 << 20),
                "Windows NTFS 稀疏测试桩不应真实占盘，实际占用 {allocated} 字节"
            );
        }
    }
}
