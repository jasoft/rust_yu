use serde::Deserialize;

use super::CommandError;

const MAX_LOG_FIELD_BYTES: usize = 4096;

#[derive(Debug, Clone, Deserialize)]
pub struct FrontendLogEvent {
    pub level: String,
    pub category: String,
    pub message: String,
    #[serde(default)]
    pub context: Option<serde_json::Value>,
}

fn truncate_utf8(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...(truncated)", &input[..end])
}

/// 接收前端上报的关键状态流转与异常，统一写入桌面端按天滚动日志文件，
/// 保证前后端排查时拥有同一条时间线的完整可复现日志。
#[tauri::command]
pub fn log_frontend_event(event: FrontendLogEvent) -> Result<(), CommandError> {
    let category = truncate_utf8(event.category.trim(), 128);
    let message = truncate_utf8(event.message.trim(), MAX_LOG_FIELD_BYTES);
    let context = event
        .context
        .map(|value| truncate_utf8(&value.to_string(), MAX_LOG_FIELD_BYTES))
        .unwrap_or_default();

    match event.level.trim().to_ascii_lowercase().as_str() {
        "error" => tracing::error!(
            target: "webui",
            category = %category,
            context = %context,
            "{message}"
        ),
        "warn" | "warning" => tracing::warn!(
            target: "webui",
            category = %category,
            context = %context,
            "{message}"
        ),
        "debug" => tracing::debug!(
            target: "webui",
            category = %category,
            context = %context,
            "{message}"
        ),
        _ => tracing::info!(
            target: "webui",
            category = %category,
            context = %context,
            "{message}"
        ),
    }
    Ok(())
}

/// 返回当前桌面端日志目录，便于诊断与测试快速定位日志文件。
#[tauri::command]
pub fn get_log_directory() -> Result<String, CommandError> {
    Ok(rust_yu_lib::modules::common::logging::resolve_log_dir()
        .to_string_lossy()
        .into_owned())
}
