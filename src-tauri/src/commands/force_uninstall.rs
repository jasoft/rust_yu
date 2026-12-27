use rust_yu_lib::application::force_uninstall::{
    clean_force_uninstall as run_clean_force_uninstall,
    plan_force_uninstall as run_plan_force_uninstall,
    search_force_uninstall_candidates as run_search_force_uninstall_candidates,
    ForceCleanupSelection, ForceUninstallCandidate, ForceUninstallPlan, ForceUninstallResult,
};
use serde::Deserialize;
use std::time::{Duration, Instant};

use super::context_menu::{
    other_error, read_context_menu_status, write_context_menu, ContextMenuStatus,
};
use super::{require_administrator, CommandError};

#[derive(Debug, Clone, Deserialize)]
pub struct PlanForceUninstallRequest {
    pub path: String,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SearchForceUninstallCandidatesRequest {
    pub query: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CleanForceUninstallRequest {
    pub plan: ForceUninstallPlan,
    pub selection: ForceCleanupSelection,
}

#[tauri::command]
pub fn get_force_uninstall_startup_target() -> Result<Option<String>, CommandError> {
    let args = std::env::args().collect::<Vec<_>>();
    let target = match crate::bootstrap::parse_internal_args(&args) {
        Ok(crate::bootstrap::InternalArgs::ForceUninstall { path, .. }) => Some(path),
        Ok(crate::bootstrap::InternalArgs::ElevatedEntry { force_target, .. }) => force_target,
        _ => None,
    };
    Ok(target)
}

#[tauri::command]
pub fn get_force_uninstall_context_menu() -> Result<ContextMenuStatus, CommandError> {
    read_context_menu_status(&CONTEXT_MENU_KEY_PATHS).map_err(CommandError::from)
}

#[tauri::command]
pub fn set_force_uninstall_context_menu(enabled: bool) -> Result<ContextMenuStatus, CommandError> {
    write_context_menu(
        &CONTEXT_MENU_KEY_PATHS,
        enabled,
        "使用 Rust Yu 强制卸载",
        "--force-uninstall \"%1\"",
    )
    .map_err(CommandError::from)
}

#[tauri::command]
pub async fn capture_hunter_target(timeout_secs: Option<u64>) -> Result<String, CommandError> {
    let timeout_secs = timeout_secs.unwrap_or(15).clamp(3, 30);
    tokio::task::spawn_blocking(move || capture_foreground_process(timeout_secs))
        .await
        .map_err(|error| CommandError::new(format!("猎手模式任务失败: {error}")))?
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn plan_force_uninstall(
    request: PlanForceUninstallRequest,
) -> Result<ForceUninstallPlan, CommandError> {
    require_administrator()?;
    let path = request.path;
    let name = request.name;
    tokio::task::spawn_blocking(move || run_plan_force_uninstall(&path, name.as_deref()))
        .await
        .map_err(|error| CommandError::new(format!("创建强制卸载计划失败: {error}")))?
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn clean_force_uninstall(
    request: CleanForceUninstallRequest,
) -> Result<ForceUninstallResult, CommandError> {
    require_administrator()?;
    let result = run_clean_force_uninstall(&request.plan, request.selection)
        .await
        .map_err(CommandError::from)?;
    // 强制卸载清理了 Uninstall 注册表根键后立即摘除对应缓存条目，避免返回列表残留旧图标。
    let deleted_registry_keys: Vec<String> = result
        .outcomes
        .iter()
        .filter(|outcome| outcome.success)
        .map(|outcome| outcome.path.clone())
        .filter(|path| rust_yu_lib::lister::storage::is_uninstall_root_registry_key(path))
        .collect();
    if !deleted_registry_keys.is_empty() {
        if let Err(error) = rust_yu_lib::lister::storage::invalidate_scan_cache_for_registry_keys(
            &deleted_registry_keys,
        ) {
            tracing::warn!(error = %error, "强制卸载后清理列表缓存失败");
        }
    }
    Ok(result)
}

/// 按名称（支持部分匹配）搜索可强制卸载的候选程序；只读，不要求管理员权限。
#[tauri::command]
pub async fn search_force_uninstall_candidates(
    request: SearchForceUninstallCandidatesRequest,
) -> Result<Vec<ForceUninstallCandidate>, CommandError> {
    let query = request.query;
    tokio::task::spawn_blocking(move || run_search_force_uninstall_candidates(&query))
        .await
        .map_err(|error| CommandError::new(format!("搜索候选程序失败: {error}")))?
        .map_err(CommandError::from)
}

const CONTEXT_MENU_KEY_PATHS: [&str; 2] = [
    "*\\shell\\RustYuForceUninstall",
    "Directory\\shell\\RustYuForceUninstall",
];

#[cfg(windows)]
fn capture_foreground_process(
    timeout_secs: u64,
) -> Result<String, rust_yu_lib::modules::common::error::UninstallerError> {
    use std::os::windows::ffi::OsStringExt;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    let own_pid = std::process::id();
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    while Instant::now() < deadline {
        let window = unsafe { GetForegroundWindow() };
        if !window.is_invalid() {
            let mut process_id = 0_u32;
            unsafe { GetWindowThreadProcessId(window, Some(&mut process_id as *mut u32)) };
            if process_id != 0 && process_id != own_pid {
                let process =
                    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) };
                if let Ok(process) = process {
                    let mut buffer = vec![0_u16; 32_768];
                    let mut length = buffer.len() as u32;
                    let result = unsafe {
                        QueryFullProcessImageNameW(
                            process,
                            PROCESS_NAME_WIN32,
                            PWSTR(buffer.as_mut_ptr()),
                            &mut length,
                        )
                    };
                    unsafe {
                        let _ = CloseHandle(process);
                    }
                    if result.is_ok() && length > 0 {
                        return Ok(std::ffi::OsString::from_wide(&buffer[..length as usize])
                            .to_string_lossy()
                            .to_string());
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(other_error(
        "猎手模式在限定时间内没有捕获到其他窗口，请重试并先点击目标程序窗口",
    ))
}

#[cfg(not(windows))]
fn capture_foreground_process(
    _timeout_secs: u64,
) -> Result<String, rust_yu_lib::modules::common::error::UninstallerError> {
    Err(other_error("当前平台不支持窗口猎手模式"))
}
