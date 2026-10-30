// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // ECH 加速守护模式：由 UI 进程以管理员权限 spawn（ech/platform.rs），
    // headless 运行 —— 不初始化 Tauri UI，纯 tokio 反代引擎。
    // 参数形态：pier --ech-accel-daemon <app_data_dir>
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--ech-accel-daemon") {
        let data_dir = args
            .get(pos + 1)
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                eprintln!("[pier-ech] --ech-accel-daemon 需要 app_data_dir 参数");
                std::process::exit(2);
            });
        std::process::exit(pier_lib::ech_daemon_entry(data_dir));
    }
    pier_lib::run()
}
