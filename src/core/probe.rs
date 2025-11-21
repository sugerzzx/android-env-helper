use std::collections::HashSet;
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

use thiserror::Error;

#[derive(Debug, Clone, Default)]
pub enum EnvStatus {
    Ready {
        adb_version: Option<String>,
    },
    MissingPath {
        hints: Vec<String>,
    },
    NotInstalled {
        hints: Vec<String>,
    },
    #[default]
    Unknown,
}

#[derive(Debug, Error)]
pub enum ProbeError {
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),
}

pub fn detect_environment() -> Result<EnvStatus, ProbeError> {
    let mut hints = Vec::new();

    match Command::new("adb").arg("version").output() {
        Ok(output) if output.status.success() => {
            let adb_version = String::from_utf8_lossy(&output.stdout)
                .lines()
                .next()
                .map(|line| line.trim().to_string());

            return Ok(EnvStatus::Ready { adb_version });
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.trim().is_empty() {
                push_hint(&mut hints, "adb 返回非零状态，请检查 PATH".to_string());
            } else {
                push_hint(
                    &mut hints,
                    format!(
                        "adb 返回非零状态：{}",
                        stderr.lines().next().unwrap_or_default().trim()
                    ),
                );
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            push_hint(&mut hints, "未在 PATH 中找到 adb".to_string());
        }
        Err(err) => return Err(ProbeError::Io(err)),
    }

    let discovery = discover_sdk_installations();
    for hint in discovery.hints {
        push_hint(&mut hints, hint);
    }

    if let Some(adb_version) = try_run_adb_candidates(&discovery.adb_candidates)? {
        return Ok(EnvStatus::Ready { adb_version });
    }

    if discovery.has_sdk_tooling || !discovery.installed_roots.is_empty() {
        return Ok(EnvStatus::MissingPath { hints });
    }

    if hints.is_empty() {
        hints.push("未在常见路径检测到 Android SDK".to_string());
    }

    Ok(EnvStatus::NotInstalled { hints })
}

struct SdkDiscovery {
    installed_roots: Vec<PathBuf>,
    has_sdk_tooling: bool,
    hints: Vec<String>,
    adb_candidates: Vec<PathBuf>,
}

fn discover_sdk_installations() -> SdkDiscovery {
    let mut installed_roots = Vec::new();
    let mut hints = Vec::new();
    let mut seen_roots = HashSet::new();
    let mut adb_candidates = Vec::new();

    let mut candidates = Vec::new();
    collect_env_var_candidate(
        "ANDROID_HOME",
        &mut candidates,
        &mut hints,
        &mut installed_roots,
        &mut seen_roots,
    );
    collect_env_var_candidate(
        "ANDROID_SDK_ROOT",
        &mut candidates,
        &mut hints,
        &mut installed_roots,
        &mut seen_roots,
    );

    candidates.extend(known_default_locations());

    for (path, label) in candidates {
        if seen_roots.contains(&path) {
            continue;
        }

        if path.exists() {
            push_hint(
                &mut hints,
                format!("检测到 {}: {}", label, display_path(&path)),
            );
            installed_roots.push(path.clone());
            seen_roots.insert(path.clone());
        }
    }

    let mut has_sdk_tooling = false;
    for root in &installed_roots {
        if check_tool_exists(root, &["platform-tools", adb_file_name()]) {
            let adb_path = root.join("platform-tools").join(adb_file_name());
            push_hint(
                &mut hints,
                format!("检测到 adb 位于 {}", display_path(&adb_path)),
            );
            adb_candidates.push(adb_path);
            has_sdk_tooling = true;
        }

        if check_tool_exists(
            root,
            &["cmdline-tools", "latest", "bin", sdk_manager_file_name()],
        ) || check_tool_exists(root, &["cmdline-tools", "bin", sdk_manager_file_name()])
        {
            let cmdline_path = root
                .join("cmdline-tools")
                .join("latest")
                .join("bin")
                .join(sdk_manager_file_name());

            push_hint(
                &mut hints,
                format!("检测到 cmdline-tools 位于 {}", display_path(&cmdline_path)),
            );
            has_sdk_tooling = true;
        }
    }

    SdkDiscovery {
        installed_roots,
        has_sdk_tooling,
        hints,
        adb_candidates,
    }
}

fn collect_env_var_candidate(
    key: &str,
    candidates: &mut Vec<(PathBuf, &'static str)>,
    hints: &mut Vec<String>,
    installed_roots: &mut Vec<PathBuf>,
    seen_roots: &mut HashSet<PathBuf>,
) {
    if let Some(value) = env::var_os(key) {
        let path = PathBuf::from(&value);
        candidates.push((path.clone(), key_description(key)));

        if path.exists() {
            if seen_roots.insert(path.clone()) {
                push_hint(hints, format!("{} 指向 {}", key, display_path(&path)));
                installed_roots.push(path);
            }
        } else {
            push_hint(
                hints,
                format!("{} 指向的目录不存在: {}", key, display_path(&path)),
            );
        }
    }
}

fn known_default_locations() -> Vec<(PathBuf, &'static str)> {
    let mut locations = Vec::new();

    if let Some(local_app_data) = env::var_os("LOCALAPPDATA") {
        let path = PathBuf::from(local_app_data).join("Android").join("Sdk");
        locations.push((path, "LOCALAPPDATA 默认目录"));
    }

    if let Some(program_files) = env::var_os("PROGRAMFILES") {
        let path = PathBuf::from(program_files).join("Android").join("Sdk");
        locations.push((path, "PROGRAMFILES 默认目录"));
    }

    if let Some(user_profile) = env::var_os("USERPROFILE") {
        let path = PathBuf::from(user_profile)
            .join("AppData")
            .join("Local")
            .join("Android")
            .join("Sdk");
        locations.push((path, "USERPROFILE 默认目录"));
    }

    locations.push((PathBuf::from("C:/Android/Sdk"), "C:/Android/Sdk"));

    locations
}

fn key_description(key: &str) -> &'static str {
    match key {
        "ANDROID_HOME" => "ANDROID_HOME",
        "ANDROID_SDK_ROOT" => "ANDROID_SDK_ROOT",
        _ => "ENV VAR",
    }
}

fn check_tool_exists(root: &Path, segments: &[&str]) -> bool {
    let mut path = root.to_path_buf();
    for segment in segments {
        path = path.join(segment);
    }
    path.exists()
}

fn display_path(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

fn push_hint(hints: &mut Vec<String>, hint: String) {
    if !hints.iter().any(|existing| existing == &hint) {
        hints.push(hint);
    }
}

fn try_run_adb_candidates(paths: &[PathBuf]) -> Result<Option<Option<String>>, ProbeError> {
    for path in paths {
        match Command::new(path).arg("version").output() {
            Ok(output) if output.status.success() => {
                let version = String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .next()
                    .map(|line| line.trim().to_string());
                return Ok(Some(version));
            }
            Ok(_) => continue,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(ProbeError::Io(err)),
        }
    }

    Ok(None)
}

#[cfg(target_os = "windows")]
fn adb_file_name() -> &'static str {
    "adb.exe"
}

#[cfg(not(target_os = "windows"))]
fn adb_file_name() -> &'static str {
    "adb"
}

#[cfg(target_os = "windows")]
fn sdk_manager_file_name() -> &'static str {
    "sdkmanager.bat"
}

#[cfg(not(target_os = "windows"))]
fn sdk_manager_file_name() -> &'static str {
    "sdkmanager"
}
