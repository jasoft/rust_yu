use crate::elevation::{
    create_or_repair_current_user_task, current_token_state, inspect_current_user_task,
    run_current_user_task, validate_protected_executable, validate_protected_install_path,
    ElevationError, ElevationErrorCode, TokenState,
};
use crate::single_instance::SingleInstanceGuard;
use std::path::{Path, PathBuf};

const PORTABLE_MARKER_FILE_NAME: &str = "portable.flag";
const PORTABLE_STORAGE_DIR_NAME: &str = "data";
const PORTABLE_MODE_ENV: &str = "RUST_YU_PORTABLE";
const STORAGE_DIR_ENV: &str = "RUST_YU_STORAGE_DIR";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InternalArgs {
    Normal {
        portable: bool,
    },
    ForceUninstall {
        path: String,
        portable: bool,
    },
    UninstallShortcut {
        path: String,
        portable: bool,
    },
    ElevatedEntry {
        repair_launch_task: bool,
        force_target: Option<String>,
        shortcut_target: Option<String>,
        portable: bool,
    },
    RemoveLaunchTasks,
}

impl InternalArgs {
    fn is_portable(&self) -> bool {
        match self {
            Self::Normal { portable }
            | Self::ForceUninstall { portable, .. }
            | Self::UninstallShortcut { portable, .. }
            | Self::ElevatedEntry { portable, .. } => *portable,
            Self::RemoveLaunchTasks => false,
        }
    }

    fn with_portable(self, portable: bool) -> Self {
        match self {
            Self::Normal { .. } => Self::Normal { portable },
            Self::ForceUninstall { path, .. } => Self::ForceUninstall { path, portable },
            Self::UninstallShortcut { path, .. } => Self::UninstallShortcut { path, portable },
            Self::ElevatedEntry {
                repair_launch_task,
                force_target,
                shortcut_target,
                ..
            } => Self::ElevatedEntry {
                repair_launch_task,
                force_target,
                shortcut_target,
                portable,
            },
            Self::RemoveLaunchTasks => Self::RemoveLaunchTasks,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskPresence {
    Missing,
    Valid,
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootstrapAction {
    StartDebugGui,
    StartElevatedGui,
    RunExistingTaskAndExit,
    RelaunchWithUacAndExit,
    Reject(ElevationErrorCode),
}

pub fn parse_internal_args(args: &[String]) -> Result<InternalArgs, ElevationError> {
    let mut elevated = false;
    let mut repair = false;
    let mut remove_tasks = false;
    let mut force_target = None;
    let mut shortcut_target = None;
    let mut portable = false;
    let mut arguments = args.iter().skip(1);
    while let Some(arg) = arguments.next() {
        match arg.as_str() {
            "--elevated-entry" => elevated = true,
            "--repair-launch-task" if elevated => repair = true,
            "--portable" => portable = true,
            "--force-uninstall" => {
                if force_target.is_some() {
                    return Err(ElevationError::new(
                        ElevationErrorCode::ElevationLaunchFailed,
                        "强制卸载入口只能接收一个目标路径",
                    ));
                }
                let path = arguments.next().ok_or_else(|| {
                    ElevationError::new(
                        ElevationErrorCode::ElevationLaunchFailed,
                        "强制卸载入口缺少目标路径",
                    )
                })?;
                if path.is_empty() || path.starts_with('-') {
                    return Err(ElevationError::new(
                        ElevationErrorCode::ElevationLaunchFailed,
                        "强制卸载入口的目标路径无效",
                    ));
                }
                force_target = Some(path.clone());
            }
            "--uninstall-shortcut" => {
                if shortcut_target.is_some() {
                    return Err(ElevationError::new(
                        ElevationErrorCode::ElevationLaunchFailed,
                        "快捷方式卸载入口只能接收一个目标路径",
                    ));
                }
                let path = arguments.next().ok_or_else(|| {
                    ElevationError::new(
                        ElevationErrorCode::ElevationLaunchFailed,
                        "快捷方式卸载入口缺少目标路径",
                    )
                })?;
                if path.is_empty() || path.starts_with('-') {
                    return Err(ElevationError::new(
                        ElevationErrorCode::ElevationLaunchFailed,
                        "快捷方式卸载入口的目标路径无效",
                    ));
                }
                shortcut_target = Some(path.clone());
            }
            "--remove-launch-tasks" => remove_tasks = true,
            _ => {
                return Err(ElevationError::new(
                    ElevationErrorCode::ElevationLaunchFailed,
                    "Rust Yu 只接受固定的内部启动参数",
                ))
            }
        }
    }
    if force_target.is_some() && shortcut_target.is_some() {
        return Err(ElevationError::new(
            ElevationErrorCode::ElevationLaunchFailed,
            "不能同时指定强制卸载与快捷方式卸载入口",
        ));
    }
    if remove_tasks && (elevated || force_target.is_some() || shortcut_target.is_some() || portable)
    {
        return Err(ElevationError::new(
            ElevationErrorCode::ElevationLaunchFailed,
            "维护模式参数不能与管理员入口参数同时使用",
        ));
    }
    Ok(if remove_tasks {
        InternalArgs::RemoveLaunchTasks
    } else if elevated {
        InternalArgs::ElevatedEntry {
            repair_launch_task: repair,
            force_target,
            shortcut_target,
            portable,
        }
    } else if let Some(path) = force_target {
        InternalArgs::ForceUninstall { path, portable }
    } else if let Some(path) = shortcut_target {
        InternalArgs::UninstallShortcut { path, portable }
    } else {
        InternalArgs::Normal { portable }
    })
}

pub fn decide_bootstrap(
    debug_build: bool,
    args: InternalArgs,
    token: TokenState,
    install_path_safe: bool,
    task: TaskPresence,
) -> BootstrapAction {
    let portable = args.is_portable();
    if matches!(&args, InternalArgs::ElevatedEntry { .. }) && !token.is_elevated {
        return BootstrapAction::Reject(ElevationErrorCode::UnsupportedStandardUser);
    }
    if debug_build {
        return BootstrapAction::StartDebugGui;
    }
    if !token.is_administrator {
        return BootstrapAction::Reject(ElevationErrorCode::UnsupportedStandardUser);
    }
    if !portable && !install_path_safe {
        return BootstrapAction::Reject(ElevationErrorCode::UnsafeInstallLocation);
    }
    if portable && !token.is_elevated {
        return BootstrapAction::RelaunchWithUacAndExit;
    }
    if token.is_elevated {
        return BootstrapAction::StartElevatedGui;
    }
    match task {
        TaskPresence::Valid => BootstrapAction::RunExistingTaskAndExit,
        TaskPresence::Missing | TaskPresence::Invalid => BootstrapAction::RelaunchWithUacAndExit,
    }
}

pub fn run_startup_bootstrap() -> bool {
    let args = std::env::args().collect::<Vec<_>>();
    let parsed = match parse_internal_args(&args) {
        Ok(parsed) => parsed,
        Err(error) => return show_startup_error(error),
    };
    let token = match current_token_state() {
        Ok(token) => token,
        Err(error) => {
            return show_startup_error(ElevationError::new(
                ElevationErrorCode::ElevationLaunchFailed,
                error,
            ))
        }
    };
    if matches!(&parsed, InternalArgs::RemoveLaunchTasks) {
        if !token.is_elevated {
            return show_startup_error(ElevationError::new(
                ElevationErrorCode::UnsupportedStandardUser,
                "删除 Rust Yu 计划任务需要管理员权限",
            ));
        }
        return match crate::elevation::remove_all_product_tasks() {
            Ok(()) => false,
            Err(error) => show_startup_error(error),
        };
    }
    let executable = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) => {
            return show_startup_error(ElevationError::new(
                ElevationErrorCode::UnsafeInstallLocation,
                error.to_string(),
            ))
        }
    };
    let portable = parsed.is_portable() || has_portable_marker(&executable);
    let parsed = parsed.with_portable(portable);
    if portable {
        if let Err(error) = configure_portable_storage(&executable) {
            return show_startup_error(error);
        }
    }
    let debug_build = cfg!(debug_assertions);
    if debug_build && !token.is_elevated {
        return true;
    }

    let install_path_safe = executable
        .parent()
        .map(validate_protected_install_path)
        .is_some_and(|result| result.is_ok());
    let task = if install_path_safe {
        match inspect_current_user_task() {
            Ok(Some(_)) => TaskPresence::Valid,
            Ok(None) => TaskPresence::Missing,
            Err(_) => TaskPresence::Invalid,
        }
    } else {
        TaskPresence::Invalid
    };
    let force_target = match &parsed {
        InternalArgs::ForceUninstall { path, .. } => Some(path.clone()),
        InternalArgs::ElevatedEntry { force_target, .. } => force_target.clone(),
        _ => None,
    };
    let shortcut_target = match &parsed {
        InternalArgs::UninstallShortcut { path, .. } => Some(path.clone()),
        InternalArgs::ElevatedEntry {
            shortcut_target, ..
        } => shortcut_target.clone(),
        _ => None,
    };
    let has_context_target = force_target.is_some() || shortcut_target.is_some();
    let portable = parsed.is_portable();
    let action = decide_bootstrap(debug_build, parsed, token, install_path_safe, task);
    match action {
        BootstrapAction::StartDebugGui => true,
        BootstrapAction::StartElevatedGui => {
            if !portable {
                if let Err(error) = validate_protected_executable(&executable)
                    .and_then(|_| create_or_repair_current_user_task(&executable).map(|_| ()))
                {
                    return show_startup_error(error);
                }
            }
            // 右键入口必须能在已有主窗口旁打开独立的目标审查窗口；
            // 该窗口仍只执行计划、二次校验和用户确认的路径。
            if has_context_target {
                return true;
            }
            match SingleInstanceGuard::acquire() {
                Ok(Some(guard)) => {
                    // The named mutex must live for the lifetime of the GUI process.
                    let _ = Box::leak(Box::new(guard));
                    true
                }
                Ok(None) => false,
                Err(error) => show_startup_error(ElevationError::new(
                    ElevationErrorCode::ElevationLaunchFailed,
                    error,
                )),
            }
        }
        BootstrapAction::RunExistingTaskAndExit => {
            if has_context_target {
                match launch_with_runas(
                    &executable,
                    force_target.as_deref(),
                    shortcut_target.as_deref(),
                    portable,
                ) {
                    Ok(()) => false,
                    Err(error) => show_startup_error(error),
                }
            } else {
                match run_current_user_task() {
                    Ok(()) => false,
                    Err(error) => show_startup_error(error),
                }
            }
        }
        BootstrapAction::RelaunchWithUacAndExit => {
            match launch_with_runas(
                &executable,
                force_target.as_deref(),
                shortcut_target.as_deref(),
                portable,
            ) {
                Ok(()) => false,
                Err(error) => show_startup_error(error),
            }
        }
        BootstrapAction::Reject(code) => show_startup_error(ElevationError::new(
            code,
            "当前环境不满足管理员 GUI 启动要求",
        )),
    }
}

#[cfg(windows)]
fn launch_with_runas(
    executable: &PathBuf,
    force_target: Option<&str>,
    shortcut_target: Option<&str>,
    portable: bool,
) -> Result<(), ElevationError> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let operation = windows_string("runas");
    let file = executable
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let mut parameter_text = String::from("--elevated-entry --repair-launch-task");
    if portable {
        parameter_text.push_str(" --portable");
    }
    if let Some(target) = force_target {
        parameter_text.push_str(" --force-uninstall ");
        parameter_text.push_str(&quote_windows_argument(target));
    }
    if let Some(target) = shortcut_target {
        parameter_text.push_str(" --uninstall-shortcut ");
        parameter_text.push_str(&quote_windows_argument(target));
    }
    let parameters = windows_string(&parameter_text);
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(operation.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(parameters.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as usize <= 32 {
        return Err(ElevationError::new(
            ElevationErrorCode::ElevationLaunchFailed,
            "UAC 启动管理员 GUI 失败或被取消",
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
fn launch_with_runas(
    _executable: &PathBuf,
    _force_target: Option<&str>,
    _shortcut_target: Option<&str>,
    _portable: bool,
) -> Result<(), ElevationError> {
    Err(ElevationError::new(
        ElevationErrorCode::ElevationLaunchFailed,
        "当前平台不支持 UAC 启动",
    ))
}

fn has_portable_marker(executable: &Path) -> bool {
    executable
        .parent()
        .map(|directory| directory.join(PORTABLE_MARKER_FILE_NAME).is_file())
        .unwrap_or(false)
}

fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_type().is_symlink()
            || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn resolve_portable_storage_path(storage_directory: &Path) -> Result<PathBuf, ElevationError> {
    let canonical = std::fs::canonicalize(storage_directory).map_err(|error| {
        ElevationError::new(
            ElevationErrorCode::UnsafeInstallLocation,
            format!("无法解析便携版 data 真实路径: {error}"),
        )
    })?;
    Ok(rust_yu_lib::modules::scanner::scope::strip_extended_prefix(
        &canonical,
    ))
}

fn resolve_portable_storage_dir(executable: &Path) -> Result<PathBuf, ElevationError> {
    let executable_directory = executable.parent().ok_or_else(|| {
        ElevationError::new(
            ElevationErrorCode::UnsafeInstallLocation,
            "无法确定便携版程序目录",
        )
    })?;
    let storage_directory = executable_directory.join(PORTABLE_STORAGE_DIR_NAME);
    match std::fs::symlink_metadata(&storage_directory) {
        Ok(metadata) if is_reparse_point(&metadata) => {
            return Err(ElevationError::new(
                ElevationErrorCode::UnsafeInstallLocation,
                "便携版 data 目录不能是符号链接或目录联接",
            ));
        }
        Ok(metadata) if !metadata.is_dir() => {
            return Err(ElevationError::new(
                ElevationErrorCode::UnsafeInstallLocation,
                "便携版 data 路径不是文件夹",
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(&storage_directory).map_err(|create_error| {
                ElevationError::new(
                    ElevationErrorCode::UnsafeInstallLocation,
                    format!("无法创建便携版 data 目录: {create_error}"),
                )
            })?;
        }
        Err(error) => {
            return Err(ElevationError::new(
                ElevationErrorCode::UnsafeInstallLocation,
                format!("无法检查便携版 data 目录: {error}"),
            ));
        }
    }
    // Scoop 通过 current 目录联接指向真实版本目录（如 0.1.3），data 本身是普通目录。
    // 这里在确认 data 本体不是重解析点后将其解析为真实路径并剥离 \\?\ 前缀，避免备份
    // 模块的 validate_directory_chain 因祖先目录含重解析点而拒绝所有清理前备份。
    resolve_portable_storage_path(&storage_directory)
}

fn configure_portable_storage(executable: &Path) -> Result<(), ElevationError> {
    let resolved_storage = resolve_portable_storage_dir(executable)?;
    std::env::set_var(STORAGE_DIR_ENV, &resolved_storage);
    std::env::set_var(PORTABLE_MODE_ENV, "1");
    Ok(())
}

#[cfg(windows)]
fn windows_string(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

#[cfg(windows)]
fn quote_windows_argument(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\\\""))
}

fn show_startup_error(error: ElevationError) -> bool {
    tracing::error!(code = error.code.as_str(), message = %error.message, "GUI bootstrap failed");
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let title = windows_string("Rust Yu");
        let message = windows_string(&format!(
            "{}\n错误代码: {}",
            error.message,
            error.code.as_str()
        ));
        unsafe {
            let _ = MessageBoxW(
                None,
                PCWSTR(message.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_OK | MB_ICONERROR,
            );
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{
        decide_bootstrap, is_reparse_point, parse_internal_args, resolve_portable_storage_dir,
        BootstrapAction, InternalArgs, TaskPresence,
    };
    use crate::elevation::{ElevationErrorCode, TokenState};
    use std::path::Path;

    fn admin(elevated: bool) -> TokenState {
        TokenState {
            is_elevated: elevated,
            is_administrator: true,
            is_split_token: !elevated,
        }
    }

    #[test]
    fn startup_decision_table_is_stable() {
        assert_eq!(
            decide_bootstrap(
                true,
                InternalArgs::Normal { portable: false },
                admin(false),
                false,
                TaskPresence::Missing
            ),
            BootstrapAction::StartDebugGui
        );
        assert_eq!(
            decide_bootstrap(
                false,
                InternalArgs::Normal { portable: false },
                admin(true),
                true,
                TaskPresence::Valid
            ),
            BootstrapAction::StartElevatedGui
        );
        assert_eq!(
            decide_bootstrap(
                false,
                InternalArgs::Normal { portable: false },
                admin(false),
                true,
                TaskPresence::Valid
            ),
            BootstrapAction::RunExistingTaskAndExit
        );
        assert_eq!(
            decide_bootstrap(
                false,
                InternalArgs::Normal { portable: false },
                admin(false),
                true,
                TaskPresence::Missing
            ),
            BootstrapAction::RelaunchWithUacAndExit
        );
        assert_eq!(
            decide_bootstrap(
                false,
                InternalArgs::Normal { portable: false },
                TokenState {
                    is_elevated: false,
                    is_administrator: false,
                    is_split_token: false
                },
                true,
                TaskPresence::Missing
            ),
            BootstrapAction::Reject(ElevationErrorCode::UnsupportedStandardUser)
        );
        assert_eq!(
            decide_bootstrap(
                false,
                InternalArgs::ElevatedEntry {
                    repair_launch_task: false,
                    force_target: None,
                    shortcut_target: None,
                    portable: false,
                },
                admin(false),
                true,
                TaskPresence::Valid
            ),
            BootstrapAction::Reject(ElevationErrorCode::UnsupportedStandardUser)
        );
    }

    #[test]
    fn only_fixed_internal_arguments_are_accepted() {
        let args = vec![
            "RustYu.exe".to_string(),
            "--elevated-entry".to_string(),
            "--repair-launch-task".to_string(),
        ];
        assert_eq!(
            parse_internal_args(&args).expect("fixed args should parse"),
            InternalArgs::ElevatedEntry {
                repair_launch_task: true,
                force_target: None,
                shortcut_target: None,
                portable: false,
            }
        );
        assert!(parse_internal_args(&["RustYu.exe".to_string(), "--clean".to_string()]).is_err());
    }

    #[test]
    fn context_menu_force_target_is_preserved_through_elevation_args() {
        let args = vec![
            "RustYu.exe".to_string(),
            "--force-uninstall".to_string(),
            "C:\\Program Files\\Demo App\\Demo.exe".to_string(),
        ];
        assert_eq!(
            parse_internal_args(&args).expect("右键入口参数应可解析"),
            InternalArgs::ForceUninstall {
                path: "C:\\Program Files\\Demo App\\Demo.exe".to_string(),
                portable: false,
            }
        );
    }

    #[test]
    fn portable_flag_is_preserved_for_uac_relaunch() {
        let args = vec![
            "RustYu.exe".to_string(),
            "--portable".to_string(),
            "--elevated-entry".to_string(),
            "--force-uninstall".to_string(),
            "C:\\Demo.exe".to_string(),
        ];
        assert_eq!(
            parse_internal_args(&args).expect("便携管理员入口应可解析"),
            InternalArgs::ElevatedEntry {
                repair_launch_task: false,
                force_target: Some("C:\\Demo.exe".to_string()),
                shortcut_target: None,
                portable: true,
            }
        );
    }

    #[test]
    fn shortcut_uninstall_target_is_preserved_and_mutually_exclusive() {
        let args = vec![
            "RustYu.exe".to_string(),
            "--uninstall-shortcut".to_string(),
            "C:\\Users\\demo\\Desktop\\Demo App.lnk".to_string(),
        ];
        assert_eq!(
            parse_internal_args(&args).expect("快捷方式卸载入口应可解析"),
            InternalArgs::UninstallShortcut {
                path: "C:\\Users\\demo\\Desktop\\Demo App.lnk".to_string(),
                portable: false,
            }
        );

        let elevated_args = vec![
            "RustYu.exe".to_string(),
            "--portable".to_string(),
            "--elevated-entry".to_string(),
            "--uninstall-shortcut".to_string(),
            "C:\\Users\\demo\\Desktop\\Demo App.lnk".to_string(),
        ];
        assert_eq!(
            parse_internal_args(&elevated_args).expect("提权快捷方式入口应可解析"),
            InternalArgs::ElevatedEntry {
                repair_launch_task: false,
                force_target: None,
                shortcut_target: Some("C:\\Users\\demo\\Desktop\\Demo App.lnk".to_string()),
                portable: true,
            }
        );

        let conflict_args = vec![
            "RustYu.exe".to_string(),
            "--force-uninstall".to_string(),
            "C:\\Demo".to_string(),
            "--uninstall-shortcut".to_string(),
            "C:\\Demo.lnk".to_string(),
        ];
        assert!(parse_internal_args(&conflict_args).is_err());

        let maintenance_args = vec![
            "RustYu.exe".to_string(),
            "--remove-launch-tasks".to_string(),
            "--uninstall-shortcut".to_string(),
            "C:\\Demo.lnk".to_string(),
        ];
        assert!(parse_internal_args(&maintenance_args).is_err());
    }

    #[test]
    fn portable_mode_skips_install_path_and_task_requirements() {
        assert_eq!(
            decide_bootstrap(
                false,
                InternalArgs::Normal { portable: true },
                admin(true),
                false,
                TaskPresence::Missing,
            ),
            BootstrapAction::StartElevatedGui
        );
        assert_eq!(
            decide_bootstrap(
                false,
                InternalArgs::Normal { portable: true },
                admin(false),
                false,
                TaskPresence::Valid,
            ),
            BootstrapAction::RelaunchWithUacAndExit
        );
    }

    #[test]
    fn force_target_cannot_be_combined_with_maintenance_mode() {
        let args = vec![
            "RustYu.exe".to_string(),
            "--remove-launch-tasks".to_string(),
            "--force-uninstall".to_string(),
            "C:\\Demo".to_string(),
        ];
        assert!(parse_internal_args(&args).is_err());
    }

    #[cfg(windows)]
    fn create_junction(link: &Path, target: &Path) {
        let output = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!(
                "New-Item -ItemType Junction -Path '{}' -Target '{}' | Out-Null",
                link.display(),
                target.display()
            ))
            .output()
            .expect("应能调用 PowerShell 创建测试目录联接");
        assert!(
            output.status.success(),
            "创建目录联接失败: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(windows)]
    #[test]
    fn portable_storage_resolves_junction_parent_to_real_directory() {
        let base = std::env::temp_dir().join(format!(
            "rust-yu-portable-junction-{}",
            rust_yu_lib::utils::generate_id()
        ));
        let version_dir = base.join("0.1.3");
        let real_data = version_dir.join("data");
        std::fs::create_dir_all(&real_data).expect("应能创建真实版本数据目录");
        let current_link = base.join("current");
        create_junction(&current_link, &version_dir);

        let resolved = resolve_portable_storage_dir(&current_link.join("rust-yu-tauri.exe"))
            .expect("Scoop current 目录联接下的普通 data 目录应解析成功");
        let expected = rust_yu_lib::modules::scanner::scope::strip_extended_prefix(
            &std::fs::canonicalize(&real_data).expect("应能规范化真实数据目录"),
        );
        assert_eq!(resolved, expected);
        assert!(
            !resolved.to_string_lossy().starts_with(r"\\?\"),
            "返回路径不应包含 \\\\?\\ 前缀: {}",
            resolved.display()
        );
        for ancestor in resolved.ancestors() {
            if ancestor.as_os_str().is_empty() {
                continue;
            }
            let metadata = std::fs::symlink_metadata(ancestor).expect("祖先目录应可读取");
            assert!(
                !is_reparse_point(&metadata),
                "解析后的持久化目录链不应再包含重解析点: {}",
                ancestor.display()
            );
        }

        let _ = std::fs::remove_dir(&current_link);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn portable_storage_rejects_junction_data_directory() {
        let base = std::env::temp_dir().join(format!(
            "rust-yu-portable-data-link-{}",
            rust_yu_lib::utils::generate_id()
        ));
        let app_dir = base.join("app");
        let target_dir = base.join("target");
        std::fs::create_dir_all(&app_dir).expect("应能创建程序目录");
        std::fs::create_dir_all(&target_dir).expect("应能创建目标目录");
        let data_link = app_dir.join("data");
        create_junction(&data_link, &target_dir);

        let error = resolve_portable_storage_dir(&app_dir.join("rust-yu-tauri.exe"))
            .expect_err("data 目录本身为目录联接时必须拒绝");
        assert_eq!(error.code, ElevationErrorCode::UnsafeInstallLocation);

        let _ = std::fs::remove_dir(&data_link);
        let _ = std::fs::remove_dir_all(&base);
    }
}
