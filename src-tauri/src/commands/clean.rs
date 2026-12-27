use rust_yu_lib::cleaner;
use rust_yu_lib::cleaner::models::CleanResult;
use rust_yu_lib::scanner::models::Trace;
use serde::{Deserialize, Serialize};

use super::{require_administrator, CommandError};

#[derive(Debug, Serialize, Deserialize)]
pub struct CleanOptions {
    pub traces: Vec<Trace>,
    pub confirm: bool,
    pub preview: bool,
    #[serde(default)]
    pub reviewed: bool,
}

#[tauri::command]
pub async fn clean_traces(options: CleanOptions) -> Result<Vec<CleanResult>, CommandError> {
    // 预览模式只返回空结果，不执行清理
    if options.preview {
        return Ok(vec![]);
    }
    require_administrator()?;

    // 残留复核和深度分析都是用户逐项确认后的清理；这里保留关键项拦截、
    // 保护路径重检和备份，只放宽“低置信度一律拒绝”的默认策略。
    let results = if options.reviewed {
        cleaner::clean_reviewed_traces(options.traces, options.confirm)
            .await
            .map_err(CommandError::from)?
    } else {
        cleaner::clean_traces(options.traces, options.confirm)
            .await
            .map_err(CommandError::from)?
    };

    // 深度分析或失效安装清理若删除了 Uninstall 根键，立即从 SQLite 缓存中摘除，
    // 防止返回列表或下次启动时仍显示已删除的程序及其图标。
    let deleted_registry_keys: Vec<String> = results
        .iter()
        .filter(|result| result.success)
        .map(|result| result.path.clone())
        .filter(|path| rust_yu_lib::lister::storage::is_uninstall_root_registry_key(path))
        .collect();
    if !deleted_registry_keys.is_empty() {
        if let Err(error) = rust_yu_lib::lister::storage::invalidate_scan_cache_for_registry_keys(
            &deleted_registry_keys,
        ) {
            tracing::warn!(error = %error, "按已删除注册表键清理列表缓存失败");
        }
    }

    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::CleanOptions;

    #[test]
    fn missing_reviewed_flag_keeps_safe_default_policy() {
        let options: CleanOptions =
            serde_json::from_str(r#"{"traces":[],"confirm":true,"preview":false}"#)
                .unwrap_or_else(|error| panic!("deserialize legacy cleanup options: {error}"));

        assert!(!options.reviewed);
    }
}
