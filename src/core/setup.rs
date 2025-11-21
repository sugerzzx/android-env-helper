use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use fs_extra::dir::{CopyOptions, copy as copy_dir};
use reqwest::blocking::Client;

use thiserror::Error;
use zip::ZipArchive;

pub const PLATFORM_TOOLS_URL: &str =
    "https://dl.google.com/android/repository/platform-tools-latest-windows.zip";
const PLATFORM_TOOLS_ARCHIVE_NAME: &str = "platform-tools-latest-windows.zip";
const DOWNLOAD_USER_AGENT: &str = "auto-setup-android-env/0.1";

#[derive(Debug, Clone)]
pub struct SetupRequest {
    pub sdk_root: String,
    pub source: String,
    pub download_dir: Option<String>,
}

#[derive(Debug, Error)]
pub enum SetupError {
    #[error("缺少 SDK 根目录")]
    MissingSdkRoot,
    #[error("未找到来源路径: {0}")]
    SourceNotFound(String),
    #[error("暂不支持的来源类型: {0}")]
    UnsupportedSource(String),
    #[error("复制目录失败: {0}")]
    CopyFailed(String),
    #[error("IO 错误: {0}")]
    Io(#[from] io::Error),
    #[error("解压失败: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("写入环境变量失败: {0}")]
    EnvWriteFailed(String),
    #[error("SDK 根目录不是文件夹: {0}")]
    InvalidSdkRoot(String),
    #[error("未检测到现有 SDK，请确认目录有效：{0}")]
    ExistingSdkNotDetected(String),
    #[error("下载失败: {0}")]
    DownloadFailed(String),
}

#[derive(Debug, Clone, Default)]
pub struct EnvUpdate {
    pub actions: Vec<String>,
    pub android_home: Option<String>,
    pub added_path_entries_placeholder: Vec<String>,
    pub added_path_entries_actual: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SetupOutcome {
    pub message: String,
    pub env_update: Option<EnvUpdate>,
}

#[derive(Debug)]
pub enum ProgressEvent {
    Started { reuse_existing: bool },
    Message(String),
    Finished(Result<SetupOutcome, SetupError>),
}

#[allow(dead_code)]
pub fn configure_environment(request: &SetupRequest) -> Result<SetupOutcome, SetupError> {
    configure_environment_with_progress(request, |_| {})
}

pub fn configure_environment_with_progress<F>(
    request: &SetupRequest,
    mut progress: F,
) -> Result<SetupOutcome, SetupError>
where
    F: FnMut(ProgressEvent),
{
    let sdk_root = parse_sdk_root(&request.sdk_root)?;
    let source_desc = request.source.trim();
    let wants_download = !source_desc.is_empty();
    let reuse_existing = !wants_download;

    progress(ProgressEvent::Started { reuse_existing });
    progress(ProgressEvent::Message(format!(
        "目标 SDK 目录：{}",
        display_path(&sdk_root)
    )));

    if sdk_root.exists() && !sdk_root.is_dir() {
        return Err(SetupError::InvalidSdkRoot(display_path(&sdk_root)));
    }

    let mut install_summary: Option<String> = None;

    if reuse_existing {
        progress(ProgressEvent::Message("检测现有 SDK 结构...".to_string()));
        if !sdk_root.exists() {
            return Err(SetupError::ExistingSdkNotDetected(format!(
                "目录不存在：{}",
                display_path(&sdk_root)
            )));
        }

        if !looks_like_android_sdk(&sdk_root) {
            return Err(SetupError::ExistingSdkNotDetected(format!(
                "未检测到 SDK 结构：{}",
                display_path(&sdk_root)
            )));
        }

        progress(ProgressEvent::Message(
            "检测到有效的 SDK 安装，准备更新环境变量。".to_string(),
        ));
    } else if is_remote_source(source_desc) {
        let url = source_desc;
        progress(ProgressEvent::Message(format!("准备下载 SDK 包：{}", url)));

        let download_dir = resolve_download_directory(&sdk_root, request.download_dir.as_ref())?;
        progress(ProgressEvent::Message(format!(
            "下载目录：{}",
            display_path(&download_dir)
        )));

        fs::create_dir_all(&download_dir)?;
        fs::create_dir_all(&sdk_root)?;

        let archive_file_name =
            filename_from_url(url).unwrap_or_else(|| PLATFORM_TOOLS_ARCHIVE_NAME.to_string());
        let archive_path = download_dir.join(&archive_file_name);
        download_sdk_archive(url, &archive_path, &mut progress)?;

        progress(ProgressEvent::Message("解压 SDK 压缩包中...".to_string()));
        remove_existing_platform_tools(&sdk_root)?;
        extract_zip(&archive_path, &sdk_root)?;
        progress(ProgressEvent::Message(
            "SDK 内容已就绪，准备配置环境变量。".to_string(),
        ));

        install_summary = Some(format!("已下载并安装 SDK 包：{}", url));
    } else {
        let source_path = PathBuf::from(source_desc);
        progress(ProgressEvent::Message(format!(
            "准备同步来源：{}",
            display_path(&source_path)
        )));

        if !source_path.exists() {
            return Err(SetupError::SourceNotFound(display_path(&source_path)));
        }

        fs::create_dir_all(&sdk_root)?;

        if source_path.is_dir() {
            progress(ProgressEvent::Message("复制 SDK 目录中...".to_string()));
            copy_directory(&source_path, &sdk_root)?;
        } else if is_zip(&source_path) {
            progress(ProgressEvent::Message("解压 SDK 压缩包中...".to_string()));
            extract_zip(&source_path, &sdk_root)?;
        } else {
            return Err(SetupError::UnsupportedSource(display_path(&source_path)));
        }

        progress(ProgressEvent::Message(
            "SDK 内容已就绪，准备配置环境变量。".to_string(),
        ));
        install_summary = Some(format!(
            "已根据来源同步 SDK 内容：{}",
            display_path(&source_path)
        ));
    }

    progress(ProgressEvent::Message("正在写入环境变量...".to_string()));
    let env_update = apply_environment_variables(&sdk_root)?;
    progress(ProgressEvent::Message("环境变量写入完成。".to_string()));

    let mut message = vec![format!("SDK 根目录：{}", display_path(&sdk_root))];
    if let Some(summary) = install_summary {
        message.push(summary);
    } else {
        message.push("复用现有 SDK 安装，仅更新环境变量。".to_string());
    }

    if env_update.actions.is_empty() {
        message.push("环境变量未发生变更：可能已完成配置".to_string());
    } else {
        message.push("环境变量更新：".to_string());
        message.extend(env_update.actions.iter().map(|item| format!("- {item}")));
    }

    Ok(SetupOutcome {
        message: message.join("\n"),
        env_update: Some(env_update),
    })
}

fn parse_sdk_root(sdk_root: &str) -> Result<PathBuf, SetupError> {
    let trimmed = sdk_root.trim();
    if trimmed.is_empty() {
        return Err(SetupError::MissingSdkRoot);
    }

    Ok(PathBuf::from(trimmed))
}

fn looks_like_android_sdk(root: &Path) -> bool {
    if root.join("platform-tools").is_dir() {
        return true;
    }

    if root.join("platform-tools").join(adb_binary_name()).exists() {
        return true;
    }

    let cmdline_latest = root.join("cmdline-tools").join("latest").join("bin");
    if cmdline_latest.join(sdkmanager_binary_name()).exists() || cmdline_latest.is_dir() {
        return true;
    }

    let cmdline_bin = root.join("cmdline-tools").join("bin");
    if cmdline_bin.join(sdkmanager_binary_name()).exists() || cmdline_bin.is_dir() {
        return true;
    }

    if root.join("emulator").is_dir() {
        return true;
    }

    if root.join("build-tools").is_dir() {
        return true;
    }

    false
}

fn is_remote_source(source: &str) -> bool {
    let trimmed = source.trim().to_ascii_lowercase();
    trimmed.starts_with("http://") || trimmed.starts_with("https://")
}

fn filename_from_url(url: &str) -> Option<String> {
    let trimmed = url.split('?').next().unwrap_or(url);
    trimmed
        .rsplit('/')
        .find(|segment| !segment.is_empty())
        .map(|segment| segment.to_string())
}

fn copy_directory(source: &Path, target: &Path) -> Result<(), SetupError> {
    if target.exists() && !target.is_dir() {
        return Err(SetupError::InvalidSdkRoot(display_path(target)));
    }

    fs::create_dir_all(target)?;

    let mut options = CopyOptions::new();
    options.overwrite = true;
    options.copy_inside = true;

    copy_dir(source, target, &options)
        .map(|_| ())
        .map_err(|err| SetupError::CopyFailed(err.to_string()))
}

fn is_zip(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some(ext) if ext.eq_ignore_ascii_case("zip")
    )
}

fn extract_zip(source: &Path, target: &Path) -> Result<(), SetupError> {
    if target.exists() && !target.is_dir() {
        return Err(SetupError::InvalidSdkRoot(display_path(target)));
    }

    fs::create_dir_all(target)?;

    let file = File::open(source)?;
    let mut archive = ZipArchive::new(file)?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let Some(enclosed) = entry.enclosed_name().map(|p| p.to_owned()) else {
            continue;
        };
        let out_path = target.join(enclosed);

        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut outfile = File::create(&out_path)?;
            io::copy(&mut entry, &mut outfile)?;
        }
    }

    Ok(())
}

fn resolve_download_directory(
    sdk_root: &Path,
    override_dir: Option<&String>,
) -> Result<PathBuf, SetupError> {
    if let Some(dir) = override_dir {
        let trimmed = dir.trim();
        if trimmed.is_empty() {
            return Ok(sdk_root.to_path_buf());
        }
        return Ok(PathBuf::from(trimmed));
    }

    Ok(sdk_root.to_path_buf())
}

fn remove_existing_platform_tools(root: &Path) -> Result<(), SetupError> {
    let target = root.join("platform-tools");
    if target.is_dir() {
        fs::remove_dir_all(&target)?;
    } else if target.is_file() {
        fs::remove_file(&target)?;
    }
    Ok(())
}

fn download_sdk_archive<F>(url: &str, target: &Path, progress: &mut F) -> Result<(), SetupError>
where
    F: FnMut(ProgressEvent),
{
    progress(ProgressEvent::Message(format!("开始下载：{}", url)));

    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }

    let result = (|| -> Result<u64, SetupError> {
        let client = Client::builder()
            .user_agent(DOWNLOAD_USER_AGENT)
            .build()
            .map_err(|err| SetupError::DownloadFailed(err.to_string()))?;

        let mut response = client
            .get(url)
            .send()
            .map_err(|err| SetupError::DownloadFailed(err.to_string()))?;

        if !response.status().is_success() {
            return Err(SetupError::DownloadFailed(format!(
                "HTTP 状态 {}",
                response.status()
            )));
        }

        let mut file = File::create(target)?;
        let bytes = io::copy(&mut response, &mut file)
            .map_err(|err| SetupError::DownloadFailed(err.to_string()))?;
        Ok(bytes)
    })();

    match result {
        Ok(bytes) => {
            progress(ProgressEvent::Message(format!(
                "下载完成（{:.2} MB）",
                bytes as f64 / 1_048_576_f64
            )));
            progress(ProgressEvent::Message(format!(
                "已保存：{}",
                display_path(target)
            )));
            Ok(())
        }
        Err(err) => {
            let _ = fs::remove_file(target);
            Err(err)
        }
    }
}

fn display_path(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

fn apply_environment_variables(sdk_root: &Path) -> Result<EnvUpdate, SetupError> {
    #[cfg(target_os = "windows")]
    {
        return apply_environment_variables_windows(sdk_root);
    }

    #[cfg(not(target_os = "windows"))]
    {
        let mut update = EnvUpdate::default();
        update.android_home = Some(display_path(sdk_root));
        update
            .actions
            .push("非 Windows 平台暂未自动修改系统环境变量".to_string());
        Ok(update)
    }
}

#[cfg(target_os = "windows")]
fn apply_environment_variables_windows(sdk_root: &Path) -> Result<EnvUpdate, SetupError> {
    use std::collections::HashSet;

    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, RegType};
    use winreg::{RegKey, RegValue};

    let root_str = display_path(sdk_root);
    const ENV_KEY_PATH: &str = "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment";

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let env_key = hklm
        .open_subkey_with_flags(ENV_KEY_PATH, KEY_READ | KEY_WRITE)
        .map_err(|err| {
            SetupError::EnvWriteFailed(format!(
                "写入系统环境变量失败，可能需要以管理员身份运行：{err}"
            ))
        })?;

    let mut update = EnvUpdate {
        android_home: Some(root_str.clone()),
        ..EnvUpdate::default()
    };

    if set_env_string(&env_key, "ANDROID_HOME", &root_str)? {
        update
            .actions
            .push(format!("设置系统变量 ANDROID_HOME = {root_str}"));
    }

    let existing_raw = env_key.get_raw_value("Path").ok();
    let existing_path = existing_raw
        .as_ref()
        .and_then(reg_value_to_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| std::env::var("PATH").unwrap_or_default());

    let mut entries: Vec<String> = existing_path
        .split(';')
        .filter_map(|item| {
            let trimmed = item.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        })
        .collect();

    let mut existing_lower: HashSet<String> =
        entries.iter().map(|item| item.to_lowercase()).collect();

    let mut added_any = false;
    for entry in available_path_entries(sdk_root) {
        if !entry.path.exists() {
            continue;
        }

        let actual_lower = entry.actual_lower();
        let placeholder_lower = entry.placeholder_lower();
        let actual_path = entry.actual();

        if existing_lower.contains(&actual_lower) || existing_lower.contains(&placeholder_lower) {
            continue;
        }

        entries.push(entry.placeholder.clone());
        existing_lower.insert(actual_lower);
        existing_lower.insert(placeholder_lower);
        update
            .added_path_entries_placeholder
            .push(entry.placeholder.clone());
        update.added_path_entries_actual.push(actual_path.clone());
        update
            .actions
            .push(format!("PATH 添加 {}", entry.placeholder));
        added_any = true;
    }

    if added_any {
        let new_path = entries.join(";");
        let reg_value = RegValue {
            vtype: RegType::REG_EXPAND_SZ,
            bytes: encode_wide_null(&new_path),
        };

        env_key
            .set_raw_value("Path", &reg_value)
            .map_err(|err| SetupError::EnvWriteFailed(err.to_string()))?;
    }

    broadcast_environment_change();

    Ok(update)
}

#[cfg(target_os = "windows")]
struct PathEntry {
    path: PathBuf,
    placeholder: String,
}

#[cfg(target_os = "windows")]
impl PathEntry {
    fn actual_lower(&self) -> String {
        self.path.to_string_lossy().to_lowercase()
    }

    fn placeholder_lower(&self) -> String {
        self.placeholder.to_lowercase()
    }

    fn actual(&self) -> String {
        display_path(&self.path)
    }
}

#[cfg(target_os = "windows")]
fn available_path_entries(root: &Path) -> Vec<PathEntry> {
    let mut entries = Vec::new();

    let combos: &[(&[&str], &str)] = &[
        (
            &["cmdline-tools", "latest", "bin"],
            "%ANDROID_HOME%\\cmdline-tools\\latest\\bin",
        ),
        (
            &["cmdline-tools", "bin"],
            "%ANDROID_HOME%\\cmdline-tools\\bin",
        ),
        (&["platform-tools"], "%ANDROID_HOME%\\platform-tools"),
        (&["emulator"], "%ANDROID_HOME%\\emulator"),
    ];

    for (segments, placeholder) in combos {
        let mut path = root.to_path_buf();
        for part in *segments {
            path = path.join(part);
        }
        entries.push(PathEntry {
            path,
            placeholder: placeholder.to_string(),
        });
    }

    entries
}

#[cfg(target_os = "windows")]
fn set_env_string(env_key: &winreg::RegKey, key: &str, value: &str) -> Result<bool, SetupError> {
    match env_key.get_value::<String, _>(key) {
        Ok(existing) if existing == value => Ok(false),
        _ => {
            env_key
                .set_value(key, &value.to_string())
                .map_err(|err| SetupError::EnvWriteFailed(err.to_string()))?;
            Ok(true)
        }
    }
}

#[cfg(target_os = "windows")]
fn reg_value_to_string(value: &winreg::RegValue) -> Option<String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    if value.bytes.is_empty() {
        return Some(String::new());
    }

    let wide: Vec<u16> = value
        .bytes
        .chunks_exact(2)
        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
        .take_while(|&w| w != 0)
        .collect();

    OsString::from_wide(&wide).into_string().ok()
}

#[cfg(target_os = "windows")]
fn encode_wide_null(input: &str) -> Vec<u8> {
    let mut wide: Vec<u16> = input.encode_utf16().collect();
    wide.push(0);
    wide.into_iter().flat_map(|w| w.to_le_bytes()).collect()
}

#[cfg(target_os = "windows")]
fn broadcast_environment_change() {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };
    use windows::core::w;

    unsafe {
        let _ = SendMessageTimeoutW(
            HWND(HWND_BROADCAST.0),
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(w!("Environment").as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            5000,
            None,
        );
    }
}

#[cfg(target_os = "windows")]
fn adb_binary_name() -> &'static str {
    "adb.exe"
}

#[cfg(not(target_os = "windows"))]
fn adb_binary_name() -> &'static str {
    "adb"
}

#[cfg(target_os = "windows")]
fn sdkmanager_binary_name() -> &'static str {
    "sdkmanager.bat"
}

#[cfg(not(target_os = "windows"))]
fn sdkmanager_binary_name() -> &'static str {
    "sdkmanager"
}
