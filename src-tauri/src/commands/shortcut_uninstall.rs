//! 桌面快捷方式（`.lnk`）右键“用 Rust Yu 卸载”命令与菜单注册。

use rust_yu_lib::application::shortcut_uninstall::{
    resolve_shortcut_uninstall_target as run_resolve_shortcut_uninstall_target,
    ShortcutUninstallResolution,
};

use super::context_menu::{read_context_menu_status, write_context_menu, ContextMenuStatus};
use super::CommandError;

/// Windows 中 `.lnk` 快捷方式的 ProgID 是 `lnkfile`；直接注册在 `HKCU\Software\Classes\lnkfile\shell`
/// 才能稳定出现在桌面和资源管理器快捷方式的右键菜单中，且无需管理员权限。
const SHORTCUT_CONTEXT_MENU_KEY_PATHS: [&str; 1] = ["lnkfile\\shell\\RustYuShortcutUninstall"];
const SHORTCUT_CONTEXT_MENU_LABEL: &str = "用 Rust Yu 卸载";
const SHORTCUT_CONTEXT_MENU_ARGS: &str = "--uninstall-shortcut \"%1\"";

#[tauri::command]
pub fn get_shortcut_uninstall_startup_target() -> Result<Option<String>, CommandError> {
    let args = std::env::args().collect::<Vec<_>>();
    let target = match crate::bootstrap::parse_internal_args(&args) {
        Ok(crate::bootstrap::InternalArgs::UninstallShortcut { path, .. }) => Some(path),
        Ok(crate::bootstrap::InternalArgs::ElevatedEntry {
            shortcut_target, ..
        }) => shortcut_target,
        _ => None,
    };
    Ok(target)
}

#[tauri::command]
pub fn get_shortcut_uninstall_context_menu() -> Result<ContextMenuStatus, CommandError> {
    read_context_menu_status(&SHORTCUT_CONTEXT_MENU_KEY_PATHS).map_err(CommandError::from)
}

#[tauri::command]
pub fn set_shortcut_uninstall_context_menu(
    enabled: bool,
) -> Result<ContextMenuStatus, CommandError> {
    write_context_menu(
        &SHORTCUT_CONTEXT_MENU_KEY_PATHS,
        enabled,
        SHORTCUT_CONTEXT_MENU_LABEL,
        SHORTCUT_CONTEXT_MENU_ARGS,
    )
    .map_err(CommandError::from)
}

/// 根据快捷方式路径定位已安装程序；只读操作，放在 blocking 线程池避免阻塞 UI。
#[tauri::command]
pub async fn resolve_shortcut_uninstall_target(
    shortcut_path: String,
) -> Result<ShortcutUninstallResolution, CommandError> {
    tokio::task::spawn_blocking(move || run_resolve_shortcut_uninstall_target(&shortcut_path))
        .await
        .map_err(|error| CommandError::new(format!("解析快捷方式目标任务失败: {error}")))?
        .map_err(CommandError::from)
}
