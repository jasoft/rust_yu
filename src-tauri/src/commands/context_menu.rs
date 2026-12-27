//! Windows 当前用户右键菜单（`HKCU\Software\Classes`）公共注册辅助。
//!
//! 强制卸载右键菜单与桌面快捷方式卸载右键菜单共享同一套注册表读写与路径规范化逻辑，
//! 只修改当前用户视图（无需管理员权限），禁用时仅删除 Rust Yu 自己创建的子键。

use rust_yu_lib::modules::common::error::UninstallerError;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct ContextMenuStatus {
    pub enabled: bool,
    pub command: Option<String>,
}

pub fn other_error(message: impl Into<String>) -> UninstallerError {
    UninstallerError::Other(message.into())
}

/// 读取指定 `HKCU\Software\Classes\<key_path>\command` 默认值，判断是否已启用。
pub fn read_context_menu_status(key_paths: &[&str]) -> Result<ContextMenuStatus, UninstallerError> {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        let classes = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey("Software\\Classes")
            .map_err(|error| other_error(error.to_string()))?;
        for key_path in key_paths {
            let command_path = format!("{key_path}\\command");
            if let Some(command) = classes
                .open_subkey(&command_path)
                .ok()
                .and_then(|key: winreg::RegKey| key.get_value::<String, _>("").ok())
            {
                return Ok(ContextMenuStatus {
                    enabled: true,
                    command: Some(command),
                });
            }
        }
        Ok(ContextMenuStatus {
            enabled: false,
            command: None,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = key_paths;
        Ok(ContextMenuStatus {
            enabled: false,
            command: None,
        })
    }
}

/// 在 `HKCU\Software\Classes` 下启用或移除右键菜单项。
///
/// 写入前会剥离 `canonicalize()` 产生的 `\\?\` 扩展路径前缀，避免资源管理器
/// 读取菜单图标或执行命令行时异常。
pub fn write_context_menu(
    key_paths: &[&str],
    enabled: bool,
    label: &str,
    args_template: &str,
) -> Result<ContextMenuStatus, UninstallerError> {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        let classes = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags(
                "Software\\Classes",
                winreg::enums::KEY_WRITE | winreg::enums::KEY_READ,
            )
            .map_err(|error| other_error(error.to_string()))?;
        if !enabled {
            for key_path in key_paths {
                let _ = classes.delete_subkey_all(key_path);
            }
            return Ok(ContextMenuStatus {
                enabled: false,
                command: None,
            });
        }

        let executable = std::env::current_exe()
            .map_err(|error| other_error(format!("无法定位 Rust Yu 可执行文件: {error}")))?;
        let resolved = executable.canonicalize().unwrap_or(executable);
        let cleaned = rust_yu_lib::modules::scanner::scope::strip_extended_prefix(&resolved);
        let executable_text = cleaned.to_string_lossy().replace('"', "\\\"");
        let command = format!("\"{executable_text}\" {args_template}");

        for key_path in key_paths {
            let (key, _) = classes
                .create_subkey(key_path)
                .map_err(|error| other_error(error.to_string()))?;
            key.set_value("", &label)
                .map_err(|error| other_error(error.to_string()))?;
            key.set_value("Icon", &executable_text)
                .map_err(|error| other_error(error.to_string()))?;
            let (command_key, _) = key
                .create_subkey("command")
                .map_err(|error| other_error(error.to_string()))?;
            command_key
                .set_value("", &command)
                .map_err(|error| other_error(error.to_string()))?;
        }
        Ok(ContextMenuStatus {
            enabled: true,
            command: Some(command),
        })
    }
    #[cfg(not(windows))]
    {
        let _ = (key_paths, enabled, label, args_template);
        Err(other_error("当前平台不支持 Windows 右键菜单"))
    }
}
