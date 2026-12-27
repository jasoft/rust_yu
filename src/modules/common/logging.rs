use std::path::PathBuf;
use std::sync::OnceLock;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

static LOG_GUARD: OnceLock<WorkerGuard> = OnceLock::new();
static PANIC_HOOK_INSTALLED: OnceLock<()> = OnceLock::new();

/// 解析并确保日志目录存在。
///
/// 优先使用 `RUST_YU_STORAGE_DIR\logs`，其次使用 `%LOCALAPPDATA%\rust-yu\logs`，
/// 创建失败时回退到系统临时目录，保证日志初始化不会中断主流程。
pub fn resolve_log_dir() -> PathBuf {
    let storage_root = std::env::var_os("RUST_YU_STORAGE_DIR")
        .filter(|value| !value.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::data_local_dir().map(|path| path.join("rust-yu")))
        .unwrap_or_else(|| PathBuf::from("."));
    let log_dir = storage_root.join("logs");

    if std::fs::create_dir_all(&log_dir).is_ok() {
        log_dir
    } else {
        let temp_dir = std::env::temp_dir().join("rust-yu").join("logs");
        let _ = std::fs::create_dir_all(&temp_dir);
        temp_dir
    }
}

/// CLI 入口日志初始化（写入 `rust-yu.log.YYYY-MM-DD`，不污染标准输出）。
pub fn init_logging(verbose: bool) {
    let _ = init_rolling_file_logging("rust-yu.log", verbose, false);
}

/// 桌面端 Tauri 日志初始化：写入按天滚动的纯文本结构化日志文件
/// （`rust-yu-tauri.log.YYYY-MM-DD`），并挂载 panic 钩子，确保 release 无控制台
/// 环境下所有卸载、扫描、清理、错误与前端上报事件都可追溯、可复现。
pub fn init_desktop_logging(verbose: bool) -> PathBuf {
    install_panic_hook();
    init_rolling_file_logging("rust-yu-tauri.log", verbose, cfg!(debug_assertions))
}

fn init_rolling_file_logging(file_prefix: &str, verbose: bool, also_stderr: bool) -> PathBuf {
    let log_dir = resolve_log_dir();
    let level = if verbose { "debug" } else { "info" };
    let default_filter = format!(
        "rust_yu={level},rust_yu_lib={level},rust_yu_tauri={level},rust_yu_tauri_lib={level},webui={level},info"
    );
    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_filter));

    let file_appender = tracing_appender::rolling::daily(&log_dir, file_prefix);
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    let file_layer = tracing_subscriber::fmt::layer()
        .with_writer(non_blocking)
        .with_ansi(false)
        .with_target(true)
        .with_file(true)
        .with_line_number(true)
        .with_thread_ids(true);

    let init_ok = if also_stderr {
        let stderr_layer = tracing_subscriber::fmt::layer()
            .with_writer(std::io::stderr)
            .with_target(true);
        tracing_subscriber::registry()
            .with(env_filter)
            .with(file_layer)
            .with(stderr_layer)
            .try_init()
            .is_ok()
    } else {
        tracing_subscriber::registry()
            .with(env_filter)
            .with(file_layer)
            .try_init()
            .is_ok()
    };

    if init_ok {
        let _ = LOG_GUARD.set(guard);
    }

    log_dir
}

/// 挂载 panic 钩子：进程异常崩溃前把 panic 位置与消息落盘到日志文件。
fn install_panic_hook() {
    PANIC_HOOK_INSTALLED.get_or_init(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let location = info
                .location()
                .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
                .unwrap_or_else(|| "unknown".to_string());
            let payload = if let Some(text) = info.payload().downcast_ref::<&str>() {
                (*text).to_string()
            } else if let Some(text) = info.payload().downcast_ref::<String>() {
                text.clone()
            } else {
                "non-string panic payload".to_string()
            };
            tracing::error!(
                target: "rust_yu_panic",
                location = %location,
                payload = %payload,
                "捕获未处理 panic"
            );
            previous(info);
        }));
    });
}
