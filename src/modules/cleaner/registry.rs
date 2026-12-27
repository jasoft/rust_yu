use super::models::CleanResult;
use crate::modules::common::error::UninstallerError;
use crate::modules::common::utils;
use crate::modules::scanner::models::{Trace, TraceType};
use winreg::enums::*;
use winreg::RegKey;

/// 删除注册表痕迹
pub async fn delete_registry_trace(trace: &Trace) -> Result<CleanResult, UninstallerError> {
    let path = &trace.path;

    // 删除操作
    let result = match trace.trace_type {
        TraceType::RegistryKey => match utils::parse_registry_path(path) {
            Some((hkey, subkey_path)) => delete_registry_key(hkey, subkey_path),
            None => return Ok(invalid_path_result(trace)),
        },
        // 值痕迹必须用共享解析器：MuiCache 的值名本身就是完整文件路径
        // （如 `C:\Users\u\clack.exe.FriendlyAppName`），按“最后一个反斜杠”
        // 拆分会把键路径截断成 `...\MuiCache\C:`，删除必然失败。
        TraceType::RegistryValue => match utils::parse_registry_value_path(path) {
            Some((hkey, key_path, value_name)) => {
                delete_registry_value(hkey, &key_path, &value_name)
            }
            None => return Ok(invalid_path_result(trace)),
        },
        _ => {
            return Ok(CleanResult {
                trace_id: trace.id.clone(),
                path: path.clone(),
                success: false,
                error: Some("不支持的注册表痕迹类型".to_string()),
                bytes_freed: 0,
                backup_id: None,
            })
        }
    };

    match result {
        Ok(_) => {
            tracing::info!("已删除注册表项: {}", path);

            Ok(CleanResult {
                trace_id: trace.id.clone(),
                path: path.clone(),
                success: true,
                error: None,
                bytes_freed: 0,
                backup_id: None,
            })
        }
        Err(e) => {
            tracing::error!("删除注册表失败 {}: {}", path, e);

            Ok(CleanResult {
                trace_id: trace.id.clone(),
                path: path.clone(),
                success: false,
                error: Some(e.to_string()),
                bytes_freed: 0,
                backup_id: None,
            })
        }
    }
}

fn invalid_path_result(trace: &Trace) -> CleanResult {
    CleanResult {
        trace_id: trace.id.clone(),
        path: trace.path.clone(),
        success: false,
        error: Some("无效的注册表路径格式".to_string()),
        bytes_freed: 0,
        backup_id: None,
    }
}

/// 删除注册表键
fn delete_registry_key(hkey: winreg::HKEY, path: &str) -> Result<(), UninstallerError> {
    // 尝试删除键（可能需要先删除子键）
    let key = RegKey::predef(hkey);

    // 尝试直接删除
    match key.delete_subkey_all(path) {
        Ok(_) => Ok(()),
        Err(e) => {
            // 如果是键不存在，返回成功
            if e.kind() == std::io::ErrorKind::NotFound {
                Ok(())
            } else {
                Err(UninstallerError::Registry(e.to_string()))
            }
        }
    }
}

/// 删除注册表值（键路径与真实值名由共享解析器给出，值名可以包含反斜杠）
fn delete_registry_value(
    hkey: winreg::HKEY,
    key_path: &str,
    value_name: &str,
) -> Result<(), UninstallerError> {
    // 同一批次清理中，父键可能已先于值痕迹被删除（例如先删除了整个厂商键）。
    // 此时值已随键一起消失，必须视为幂等成功，否则整次清理会被误报为失败。
    let key = match RegKey::predef(hkey).open_subkey_with_flags(key_path, KEY_WRITE) {
        Ok(key) => key,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(UninstallerError::Registry(e.to_string())),
    };

    match key.delete_value(value_name) {
        Ok(_) => Ok(()),
        Err(e) => {
            if e.kind() == std::io::ErrorKind::NotFound {
                Ok(())
            } else {
                Err(UninstallerError::Registry(e.to_string()))
            }
        }
    }
}
