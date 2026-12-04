//! 按需准备仅供语音模型使用的 Python，所有文件都写入模型自己的目录。

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::AtomicBool,
    time::Duration,
};

use crate::{laya_env::run_python_command, local_models::fetch_verified_file, onejev};

const UV_BASE: &str = "https://github.com/astral-sh/uv/releases/download/0.9.21/";
const PYTHON_BUILDS: &str =
    "https://github.com/astral-sh/python-build-standalone/releases/download";
pub(crate) const HF_OFFICIAL: &str = "https://huggingface.co";
pub(crate) const HF_MIRROR: &str = "https://hf-mirror.com";

/// 用户在本地模型「下载地址」里配的镜像（n211）：GitHub 加速前缀（如 `https://ghfast.top/`）与是否优先国内镜像。
/// 镜像只改下载来源，文件仍按固定大小与 SHA-256（或 uv 内置校验）核对。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DownloadMirrors {
    github_prefix: Option<String>,
    prefer_domestic: bool,
}

impl DownloadMirrors {
    pub fn from_setting(setting: Option<&str>) -> Self {
        let raw = setting.unwrap_or_default().trim();
        let lower = raw.to_ascii_lowercase();
        let github_prefix = raw
            .find("https://github.com")
            .filter(|&at| at > 0)
            .map(|at| raw[..at].to_owned())
            .filter(|prefix| {
                prefix.starts_with("https://") && !prefix.contains(char::is_whitespace)
            });
        let prefer_domestic = github_prefix.is_some()
            || [
                "mirror",
                "ghfast",
                "tuna",
                "aliyun",
                "ustc",
                "huaweicloud",
                "tencent",
                "modelscope",
            ]
            .iter()
            .any(|hint| lower.contains(hint));
        Self {
            github_prefix,
            prefer_domestic,
        }
    }

    /// 用户配了国内镜像（判断规则与 Laya 运行环境一致）。
    pub fn prefer_domestic(&self) -> bool {
        self.prefer_domestic
    }

    /// GitHub 下载的候选地址：有加速前缀时先走加速，再兜底原地址。
    pub(crate) fn github_urls(&self, url: &str) -> Vec<String> {
        let mut urls = Vec::new();
        if let Some(prefix) = &self.github_prefix
            && url.starts_with("https://github.com/")
        {
            urls.push(format!("{prefix}{url}"));
        }
        urls.push(url.to_owned());
        urls
    }

    /// Hugging Face 下载端点的尝试顺序：配了国内镜像时 hf-mirror 在前，否则官方在前；两者都会试。
    pub(crate) fn hf_endpoints(&self) -> [&'static str; 2] {
        if self.prefer_domestic {
            [HF_MIRROR, HF_OFFICIAL]
        } else {
            [HF_OFFICIAL, HF_MIRROR]
        }
    }

    fn python_install_mirror(&self) -> Option<String> {
        self.github_prefix
            .as_ref()
            .map(|prefix| format!("{prefix}{PYTHON_BUILDS}"))
    }
}

/// 依次尝试候选地址，任一地址下载并校验通过即返回；全部失败时带上最后一个错误。
pub(crate) fn fetch_from_any(
    urls: &[String],
    expected_sha256: &str,
    expected_size: u64,
    part: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64),
) -> Result<(), String> {
    let mut last = String::from("没有可用的下载地址");
    for url in urls {
        match fetch_verified_file(url, expected_sha256, expected_size, part, cancel, progress) {
            Ok(()) => return Ok(()),
            Err(error) if cancel.load(std::sync::atomic::Ordering::Acquire) => return Err(error),
            Err(error) => {
                let _ = fs::remove_file(part);
                last = error;
            }
        }
    }
    Err(last)
}

fn uv_asset() -> Option<(&'static str, u64, &'static str)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some((
            "uv-x86_64-pc-windows-msvc.zip",
            21_540_977,
            "d27952e73183ef8f6ee8c2a50cf8b3f2e08e01b6a9279a00a85cb261ea8d8337",
        )),
        ("linux", "x86_64") => Some((
            "uv-x86_64-unknown-linux-gnu.tar.gz",
            22_244_801,
            "0a1ab27383c28ef1c041f85cbbc609d8e3752dfb4b238d2ad97b208a52232baf",
        )),
        ("macos", "aarch64") => Some((
            "uv-aarch64-apple-darwin.tar.gz",
            19_018_245,
            "473977236ef8ac5937c80de08a3599cb6ed6021d0e015e10f88076767877a153",
        )),
        ("macos", "x86_64") => Some((
            "uv-x86_64-apple-darwin.tar.gz",
            20_492_550,
            "26390da48bd55e21ab62451a80ad240ef6df10d4c48ec199cbb34c18b4288983",
        )),
        ("linux", "aarch64") => Some((
            "uv-aarch64-unknown-linux-gnu.tar.gz",
            20_984_265,
            "416984484783a357170c43f98e7d2d203f1fb595d6b3b95131513c53e50986ef",
        )),
        ("windows", "aarch64") => Some((
            "uv-aarch64-pc-windows-msvc.zip",
            20_107_090,
            "54f66a44108b1b68583c9da0a515195d011189874ec9547710c032801726e042",
        )),
        _ => None,
    }
}

pub(crate) fn supported() -> bool {
    uv_asset().is_some()
}

pub(crate) fn uv(
    root: &Path,
    mirrors: &DownloadMirrors,
    cancel: &AtomicBool,
) -> Result<Command, String> {
    let (name, size, hash) = uv_asset().ok_or("当前系统没有可自动准备的 Python 运行环境")?;
    let bin_name = if cfg!(windows) { "uv.exe" } else { "uv" };
    let dest = root.join("uv-0.9.21");
    let bin = dest.join(bin_name);
    if !bin.is_file() {
        // Windows 发布包直接包含可执行文件，Unix 包另带一层目录。
        let stage = root.join("uv.download");
        fs::create_dir_all(&stage).map_err(|e| format!("创建 Python 下载目录失败：{e}"))?;
        let archive = stage.join(name);
        fetch_from_any(
            &mirrors.github_urls(&format!("{UV_BASE}{name}")),
            hash,
            size,
            &archive,
            cancel,
            &|_| {},
        )?;
        let unpacked = if name.ends_with(".zip") {
            onejev::extract_zip_with_symlinks(&archive, &stage, cancel, false)?;
            stage.clone()
        } else {
            onejev::extract_tar_gz(&archive, &stage, cancel)?;
            stage.join(name.trim_end_matches(".tar.gz"))
        };
        fs::create_dir_all(&dest).map_err(|e| format!("创建 Python 工具目录失败：{e}"))?;
        fs::rename(unpacked.join(bin_name), &bin)
            .map_err(|e| format!("安装 Python 下载工具失败：{e}"))?;
        let _ = fs::remove_dir_all(stage);
    }
    let mut command = Command::new(bin);
    command
        .env("UV_PYTHON_INSTALL_DIR", root.join("python"))
        .env("UV_CACHE_DIR", root.join("cache"))
        .env("UV_NO_MODIFY_PATH", "1")
        .env("UV_PYTHON_INSTALL_BIN", "0")
        .env("UV_PYTHON_INSTALL_REGISTRY", "0")
        .env("UV_PYTHON_PREFERENCE", "only-managed");
    Ok(command)
}

pub(crate) fn python(
    root: &Path,
    version: &str,
    mirrors: &DownloadMirrors,
    cancel: &AtomicBool,
    line: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    let install = |mirror: Option<&str>, line: &mut dyn FnMut(&str)| {
        let mut install = uv(root, mirrors, cancel)?;
        install.args(["python", "install", version]);
        if let Some(mirror) = mirror {
            install.env("UV_PYTHON_INSTALL_MIRROR", mirror);
        }
        run_python_command(install, cancel, Some(Duration::from_secs(900)), line)
    };
    match mirrors.python_install_mirror() {
        // 加速前缀失效时再直连 GitHub 试一次
        Some(mirror) => {
            if let Err(error) = install(Some(&mirror), line) {
                if cancel.load(std::sync::atomic::Ordering::Acquire) {
                    return Err(error);
                }
                install(None, line)?;
            }
        }
        None => {
            install(None, line)?;
        }
    }
    let mut find = uv(root, mirrors, cancel)?;
    find.args(["python", "find", "--no-project", version]);
    let stdout = run_python_command(find, cancel, Some(Duration::from_secs(30)), line)?;
    let path = PathBuf::from(stdout.trim());
    if !path.starts_with(root.join("python")) || !path.is_file() {
        return Err("未找到本机模型专用的 Python".into());
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_mirrors_follow_the_local_model_mirror_setting() {
        let plain = DownloadMirrors::from_setting(None);
        assert!(!plain.prefer_domestic());
        assert_eq!(
            plain.hf_endpoints(),
            [HF_OFFICIAL, HF_MIRROR],
            "官方失败仍兜底 hf-mirror"
        );
        assert_eq!(
            plain.github_urls("https://github.com/a/b/archive/x.tar.gz"),
            vec!["https://github.com/a/b/archive/x.tar.gz"]
        );
        assert_eq!(plain.python_install_mirror(), None);

        let hf = DownloadMirrors::from_setting(Some("https://hf-mirror.com"));
        assert!(hf.prefer_domestic());
        assert_eq!(hf.hf_endpoints(), [HF_MIRROR, HF_OFFICIAL]);
        assert_eq!(hf.github_urls("https://github.com/a").len(), 1);

        let gh = DownloadMirrors::from_setting(Some(
            " https://ghfast.top/https://github.com/k2-fsa/sherpa-onnx/releases/download ",
        ));
        assert!(gh.prefer_domestic());
        assert_eq!(
            gh.github_urls("https://github.com/astral-sh/uv/releases/download/0.9.21/uv.zip"),
            vec![
                "https://ghfast.top/https://github.com/astral-sh/uv/releases/download/0.9.21/uv.zip",
                "https://github.com/astral-sh/uv/releases/download/0.9.21/uv.zip",
            ]
        );
        assert_eq!(
            gh.python_install_mirror().as_deref(),
            Some(
                "https://ghfast.top/https://github.com/astral-sh/python-build-standalone/releases/download"
            )
        );
        // 非 GitHub 地址不套加速前缀；非 https 前缀不当加速前缀
        assert_eq!(gh.github_urls("https://codeload.github.com/x").len(), 1);
        let insecure = DownloadMirrors::from_setting(Some("http://proxy/https://github.com/x"));
        assert_eq!(insecure.github_urls("https://github.com/x").len(), 1);
    }
}
