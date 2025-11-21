use egui::{ScrollArea, Ui};

use crate::app::AppState;
use crate::core::probe::EnvStatus;
use crate::core::setup::PLATFORM_TOOLS_URL;

use std::path::PathBuf;

#[cfg(not(target_arch = "wasm32"))]
use rfd::FileDialog;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserAction {
    None,
    ProbeRequested,
    ConfigureRequested,
}

pub fn main_panel(ui: &mut Ui, state: &mut AppState) -> UserAction {
    let mut action = UserAction::None;

    ui.heading("Android 环境助手");
    ui.add_space(8.0);

    if state.is_task_running() {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new());
            ui.label("正在执行配置任务，请稍候…");
        });
    }

    ui.label(format!(
        "当前环境状态：{}",
        format_status(&state.env_status)
    ));

    if ui.button("重新检测").clicked() {
        action = UserAction::ProbeRequested;
    }

    ui.separator();
    ui.label("SDK 根目录 (ANDROID_HOME)：");
    ui.horizontal(|ui| {
        ui.text_edit_singleline(&mut state.sdk_root_input);
        let response = ui
            .button("📂")
            .on_hover_text("点击选择 SDK 根目录（目录选择）");
        if response.clicked() {
            if let Some(selected) = pick_folder_dialog(state.sdk_root_input.as_str()) {
                state.sdk_root_input = selected;
            }
        }
    });

    ui.label("SDK 来源（压缩包路径或下载链接）：");
    ui.horizontal(|ui| {
        ui.text_edit_singleline(&mut state.source_input);
        let picker = ui.button("📂").on_hover_text("左键选择文件，右键选择目录");
        if picker.clicked() {
            if let Some(selected) = pick_file_dialog(state.source_input.as_str()) {
                state.source_input = selected;
            }
        }
        if picker.secondary_clicked() {
            if let Some(selected) = pick_folder_dialog(state.source_input.as_str()) {
                state.source_input = selected;
            }
        }

        if ui.button("⬇").on_hover_text("使用默认下载链接").clicked() {
            state.source_input = PLATFORM_TOOLS_URL.to_string();
        }
    });

    if ui
        .add_enabled(!state.is_task_running(), egui::Button::new("开始配置"))
        .clicked()
    {
        action = UserAction::ConfigureRequested;
    }

    if !state.task_progress.is_empty() {
        ui.separator();
        ui.label("任务进度：");
        ScrollArea::vertical()
            .id_source("task_progress_scroll")
            .max_height(140.0)
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for entry in &state.task_progress {
                    ui.add(egui::Label::new(entry).wrap(true));
                }
            });
        ui.add_space(4.0);
    }

    ui.separator();
    ui.label("日志输出：");
    ScrollArea::vertical()
        .id_source("log_output_scroll")
        .max_height(160.0)
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show(ui, |ui| {
            if state.messages.is_empty() {
                ui.label("暂无日志");
            } else {
                for entry in &state.messages {
                    ui.add(egui::Label::new(entry).wrap(true));
                }
            }
        });

    action
}

fn format_status(status: &EnvStatus) -> String {
    match status {
        EnvStatus::Ready { adb_version } => {
            format!("就绪 (adb {})", adb_version.as_deref().unwrap_or("unknown"))
        }
        EnvStatus::MissingPath { hints } => {
            if hints.is_empty() {
                "疑似缺少环境变量".to_string()
            } else {
                format!("疑似缺少环境变量：{}", hints.join(", "))
            }
        }
        EnvStatus::NotInstalled { hints } => {
            if hints.is_empty() {
                "未检测到 SDK".to_string()
            } else {
                format!("未检测到 SDK：{}", hints.join(", "))
            }
        }
        EnvStatus::Unknown => "等待检测".to_string(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn pick_folder_dialog(current: &str) -> Option<String> {
    let mut dialog = FileDialog::new();
    if let Some(dir) = initial_directory_hint(current) {
        dialog = dialog.set_directory(dir);
    }
    dialog.pick_folder().map(|path| path.display().to_string())
}

#[cfg(target_arch = "wasm32")]
fn pick_folder_dialog(_current: &str) -> Option<String> {
    None
}

#[cfg(not(target_arch = "wasm32"))]
fn pick_file_dialog(current: &str) -> Option<String> {
    let mut dialog = FileDialog::new();
    if let Some(dir) = initial_directory_hint(current) {
        dialog = dialog.set_directory(dir);
    }
    dialog.pick_file().map(|path| path.display().to_string())
}

#[cfg(target_arch = "wasm32")]
fn pick_file_dialog(_current: &str) -> Option<String> {
    None
}

fn initial_directory_hint(input: &str) -> Option<PathBuf> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    let path = PathBuf::from(trimmed);
    if path.is_dir() {
        return Some(path);
    }

    if path.exists() {
        return path.parent().map(|p| p.to_path_buf());
    }

    path.parent()
        .and_then(|parent| parent.exists().then(|| parent.to_path_buf()))
}
