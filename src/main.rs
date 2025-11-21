#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod app;
mod core;
mod ui;

use app::AndroidEnvApp;
use tracing_subscriber::EnvFilter;

fn main() {
    init_tracing();

    let options = eframe::NativeOptions::default();
    if let Err(err) = eframe::run_native(
        "Android 环境助手",
        options,
        Box::new(|cc| Box::new(AndroidEnvApp::new(cc))),
    ) {
        eprintln!("启动失败: {err}");
    }
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}
