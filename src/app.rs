use crate::core::probe::{self, EnvStatus};
use crate::core::setup::{self, EnvUpdate, ProgressEvent, SetupRequest};
use crate::ui::{self, UserAction};
use egui::{FontData, FontDefinitions, FontFamily};
use std::sync::mpsc::{self, TryRecvError};
use std::thread;

use std::path::PathBuf;

#[cfg(not(target_arch = "wasm32"))]
use rfd::FileDialog;
use tracing::{error, info, warn};

pub struct AndroidEnvApp {
    state: AppState,
}

pub struct AppState {
    pub env_status: EnvStatus,
    pub sdk_root_input: String,
    pub source_input: String,
    pub messages: Vec<String>,
    pub task_progress: Vec<String>,
    current_task: Option<BackgroundTask>,
}

struct BackgroundTask {
    receiver: mpsc::Receiver<ProgressEvent>,
    handle: Option<thread::JoinHandle<()>>,
    finished: bool,
}

const MAX_PROGRESS_LINES: usize = 200;

impl Default for AppState {
    fn default() -> Self {
        Self {
            env_status: EnvStatus::Unknown,
            sdk_root_input: String::new(),
            source_input: String::new(),
            messages: Vec::new(),
            task_progress: Vec::new(),
            current_task: None,
        }
    }
}

impl AppState {
    pub fn is_task_running(&self) -> bool {
        self.current_task.is_some()
    }

    pub fn push_progress(&mut self, message: String) {
        if message.trim().is_empty() {
            return;
        }
        self.task_progress.push(message);
        if self.task_progress.len() > MAX_PROGRESS_LINES {
            let overflow = self.task_progress.len() - MAX_PROGRESS_LINES;
            self.task_progress.drain(0..overflow);
        }
    }
}

impl AndroidEnvApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_cjk_font(&cc.egui_ctx);

        let mut state = AppState::default();

        match probe::detect_environment() {
            Ok(status) => {
                info!(?status, "Initial environment detection completed");
                state.env_status = status;
                state
                    .messages
                    .push("环境检测完成，准备开始配置。".to_string());
            }
            Err(err) => {
                error!(%err, "Initial environment detection failed");
                state.messages.push(format!("环境检测失败：{}", err));
            }
        }

        Self { state }
    }

    fn handle_probe(&mut self) {
        match probe::detect_environment() {
            Ok(status) => {
                info!(?status, "Environment detection triggered by user");
                self.state.env_status = status;
                self.state
                    .messages
                    .push("已完成最新一次环境检测。".to_string());
            }
            Err(err) => {
                error!(%err, "Environment detection failed");
                self.state.messages.push(format!("环境检测失败：{}", err));
            }
        }
    }

    fn handle_configure(&mut self) {
        if self.state.current_task.is_some() {
            self.state
                .messages
                .push("已有配置任务正在执行，请稍候。".to_string());
            return;
        }

        let source_trimmed = self.state.source_input.trim();
        let is_remote_source = is_remote_source(source_trimmed);

        let download_dir = if is_remote_source {
            self.state
                .messages
                .push("请选择 SDK 下载目录（取消则使用 SDK 根目录）".to_string());
            let selection = ask_download_directory(&self.state.sdk_root_input);
            match selection.as_ref() {
                Some(path) => self
                    .state
                    .messages
                    .push(format!("已选择下载目录：{}", path)),
                None => self
                    .state
                    .messages
                    .push("未选择下载目录，将使用 SDK 根目录。".to_string()),
            }
            selection
        } else {
            None
        };

        let request = SetupRequest {
            sdk_root: self.state.sdk_root_input.clone(),
            source: self.state.source_input.clone(),
            download_dir,
        };

        info!(?request, "Configuration request received");
        let (tx, rx) = mpsc::channel();
        let request_clone = request.clone();

        let handle = thread::spawn(move || {
            let progress_sender = tx.clone();
            let result = setup::configure_environment_with_progress(&request_clone, |event| {
                let _ = progress_sender.send(event);
            });
            let _ = tx.send(ProgressEvent::Finished(result));
        });

        self.state.current_task = Some(BackgroundTask {
            receiver: rx,
            handle: Some(handle),
            finished: false,
        });
        self.state.task_progress.clear();
        self.state
            .push_progress("已开始配置任务，请稍候...".to_string());
    }
}

fn ask_download_directory(sdk_root_hint: &str) -> Option<String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut dialog = FileDialog::new();
        dialog = dialog.set_title("下载 SDK 至...");
        dialog = dialog.set_can_create_directories(true);
        if let Some(dir) = initial_directory_hint(sdk_root_hint) {
            dialog = dialog.set_directory(dir);
        }
        return dialog.pick_folder().map(|path| path.display().to_string());
    }

    #[cfg(target_arch = "wasm32")]
    {
        let _ = sdk_root_hint;
        None
    }
}

fn is_remote_source(source: &str) -> bool {
    let trimmed = source.trim().to_ascii_lowercase();
    trimmed.starts_with("http://") || trimmed.starts_with("https://")
}

fn initial_directory_hint(input: &str) -> Option<PathBuf> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    let candidate = PathBuf::from(trimmed);
    if candidate.is_dir() {
        return Some(candidate);
    }

    if candidate.exists() {
        return candidate.parent().map(|p| p.to_path_buf());
    }

    candidate
        .parent()
        .and_then(|parent| parent.exists().then(|| parent.to_path_buf()))
}

impl AndroidEnvApp {
    fn poll_setup_task(&mut self) -> Option<Result<setup::SetupOutcome, setup::SetupError>> {
        let Some(mut task) = self.state.current_task.take() else {
            return None;
        };

        let mut finished_result = None;

        loop {
            match task.receiver.try_recv() {
                Ok(ProgressEvent::Started { reuse_existing }) => {
                    let msg = if reuse_existing {
                        "任务已启动：复用现有 SDK".to_string()
                    } else {
                        "任务已启动：同步 SDK 资源".to_string()
                    };
                    self.state.push_progress(msg);
                }
                Ok(ProgressEvent::Message(msg)) => {
                    self.state.push_progress(msg);
                }
                Ok(ProgressEvent::Finished(result)) => {
                    finished_result = Some(result);
                    task.finished = true;
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    task.finished = true;
                    self.state
                        .push_progress("任务通道已断开，可能发生异常".to_string());
                    break;
                }
            }
        }

        if task.finished {
            if let Some(handle) = task.handle.take() {
                if let Err(join_err) = handle.join() {
                    error!(?join_err, "配置任务线程异常结束");
                }
            }
        } else {
            self.state.current_task = Some(task);
        }

        finished_result
    }
}

fn apply_runtime_env(update: &EnvUpdate) {
    if let Some(home) = &update.android_home {
        // Rust 2024 将 set_var 标记为 unsafe（潜在影响全局进程状态），此处明确包裹以同步运行时环境。
        unsafe {
            std::env::set_var("ANDROID_HOME", home);
            // 与部分工具兼容
            std::env::set_var("ANDROID_SDK_ROOT", home);
        }
    }

    if update.added_path_entries_actual.is_empty() {
        return;
    }

    let mut current: Vec<String> = std::env::var("PATH")
        .unwrap_or_default()
        .split(';')
        .filter_map(|item| {
            let trimmed = item.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        })
        .collect();

    for entry in &update.added_path_entries_actual {
        if current
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(entry))
        {
            continue;
        }
        current.push(entry.clone());
    }

    let new_path = current.join(";");
    unsafe {
        std::env::set_var("PATH", new_path);
    }
}

fn install_cjk_font(ctx: &egui::Context) {
    #[cfg(target_os = "windows")]
    {
        if let Some(path) = locate_windows_cjk_font() {
            match std::fs::read(&path) {
                Ok(font_bytes) => {
                    let mut fonts = FontDefinitions::default();
                    fonts
                        .font_data
                        .insert("cjk".to_string(), FontData::from_owned(font_bytes));
                    if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
                        family.insert(0, "cjk".to_string());
                    }
                    if let Some(family) = fonts.families.get_mut(&FontFamily::Monospace) {
                        family.insert(0, "cjk".to_string());
                    }
                    ctx.set_fonts(fonts);
                    info!("加载中文字体用于 UI 显示: {}", path.display());
                }
                Err(err) => {
                    warn!(%err, path = %path.display(), "读取中文字体失败");
                }
            }
        } else {
            warn!("未在系统字体目录中找到常见中文字体，界面可能无法正确显示中文");
        }
    }
}

#[cfg(target_os = "windows")]
fn locate_windows_cjk_font() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;

    let mut candidates = Vec::new();
    if let Some(windir) = std::env::var_os("WINDIR") {
        let base = PathBuf::from(windir).join("Fonts");
        for name in ["msyh.ttc", "msyh.ttf", "simhei.ttf", "simsun.ttc"] {
            candidates.push(base.join(name));
        }
    }

    for candidate in candidates {
        if candidate.exists() {
            return Some(candidate);
        }
    }

    None
}

impl eframe::App for AndroidEnvApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let task_result = self.poll_setup_task();
        if self.state.is_task_running() {
            ctx.request_repaint();
        }

        let mut action = UserAction::None;
        egui::CentralPanel::default().show(ctx, |ui| {
            action = ui::main_panel(ui, &mut self.state);
        });

        if let Some(result) = task_result {
            match result {
                Ok(outcome) => {
                    info!("Configuration task finished successfully");
                    if let Some(update) = outcome.env_update.as_ref() {
                        apply_runtime_env(update);
                    }
                    self.state.push_progress("任务已完成".to_string());
                    self.state.messages.push(outcome.message.clone());
                    self.handle_probe();
                }
                Err(err) => {
                    error!(%err, "Configuration task failed");
                    self.state.push_progress(format!("任务失败：{}", err));
                    self.state.messages.push(format!("环境配置失败：{}", err));
                }
            }
        }

        match action {
            UserAction::None => {}
            UserAction::ProbeRequested => self.handle_probe(),
            UserAction::ConfigureRequested => self.handle_configure(),
        }
    }
}
