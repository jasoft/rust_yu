use super::filesystem::safe_install_location_path;
use super::models::{ConfidenceReason, Trace, TraceType};
use super::scope::{is_per_user_start_menu_app_shortcut, is_protected_shared_path, ScanIdentity};
use crate::modules::common::error::UninstallerError;
use crate::modules::common::utils::split_command_for_spawn;
use crate::modules::lister::models::InstalledProgram;
use std::path::Path;
use walkdir::WalkDir;

/// 扫描快捷方式痕迹
pub fn scan_shortcut_traces(program_name: &str) -> Result<Vec<Trace>, UninstallerError> {
    scan_shortcut_traces_with_identity(&ScanIdentity::from_name(program_name))
}

pub fn scan_shortcut_traces_with_identity(
    identity: &ScanIdentity,
) -> Result<Vec<Trace>, UninstallerError> {
    scan_shortcut_traces_internal(identity, &[])
}

/// 结合程序安装目录扫描快捷方式：除名称精确匹配外，还会解析 `.lnk` 的目标路径，
/// 以发现显示名与快捷方式名不完全一致但明确指向该程序安装目录的残留快捷方式。
pub fn scan_shortcut_traces_for_program(
    program: &InstalledProgram,
) -> Result<Vec<Trace>, UninstallerError> {
    let identity = ScanIdentity::from_program(program);
    let roots = shortcut_target_roots(program);
    scan_shortcut_traces_internal(&identity, &roots)
}

fn scan_shortcut_traces_internal(
    identity: &ScanIdentity,
    target_roots: &[String],
) -> Result<Vec<Trace>, UninstallerError> {
    let mut traces = Vec::new();

    // 扫描位置
    let dirs_to_scan = get_shortcut_dirs();

    for dir in dirs_to_scan {
        if !dir.exists() {
            continue;
        }

        scan_shortcuts_in_dir_with_roots(&dir, identity, target_roots, &mut traces);
    }

    Ok(traces)
}

fn shortcut_target_roots(program: &InstalledProgram) -> Vec<String> {
    let mut candidates = Vec::new();
    if let Some(location) = program.install_location.as_deref() {
        if let Some(path) = safe_install_location_path(location) {
            candidates.push(path.to_string_lossy().into_owned());
        }
    }
    if let Some(command) = program.preferred_uninstall_string() {
        if let Ok((executable, _)) = split_command_for_spawn(command) {
            if let Some(parent) = Path::new(&executable).parent() {
                if let Some(path) = safe_install_location_path(&parent.to_string_lossy()) {
                    candidates.push(path.to_string_lossy().into_owned());
                }
            }
        }
    }
    candidates.sort_by_key(|value| std::cmp::Reverse(value.len()));
    candidates.dedup_by(|left, right| left.eq_ignore_ascii_case(right));
    candidates
}

/// 获取快捷方式扫描目录
fn get_shortcut_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();

    // 开始菜单 - 当前用户
    if let Some(home) = dirs::home_dir() {
        let start_menu = home
            .join("AppData")
            .join("Roaming")
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs");

        if start_menu.exists() {
            dirs.push(start_menu);
        }
    }

    // 当前用户桌面可能被 OneDrive/已知文件夹重定向，优先使用 dirs 解析后的路径。
    if let Some(desktop) = dirs::desktop_dir() {
        if desktop.exists() {
            dirs.push(desktop);
        }
    }

    // 开始菜单 - 所有用户
    if let Ok(program_data) = std::env::var("ProgramData") {
        let start_menu = Path::new(&program_data)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs");

        if start_menu.exists() {
            dirs.push(start_menu);
        }
    }

    // 公共桌面是机器级安装器常用位置；只读扫描后将命中项标为关键，
    // 避免通用清理器在没有单独授权时改动所有用户共享入口。
    if let Ok(public) = std::env::var("PUBLIC") {
        let desktop = Path::new(&public).join("Desktop");
        if desktop.exists() {
            dirs.push(desktop);
        }
    }

    dirs
}

/// 在目录中扫描快捷方式
#[cfg(test)]
fn scan_shortcuts_in_dir(dir: &Path, identity: &ScanIdentity, traces: &mut Vec<Trace>) {
    scan_shortcuts_in_dir_with_roots(dir, identity, &[], traces);
}

fn scan_shortcuts_in_dir_with_roots(
    dir: &Path,
    identity: &ScanIdentity,
    target_roots: &[String],
    traces: &mut Vec<Trace>,
) {
    let walker = WalkDir::new(dir)
        .max_depth(3)
        .follow_links(false)
        .into_iter();

    for entry in walker.filter_map(|e| e.ok()) {
        let path = entry.path();

        // Windows 桌面入口除 .lnk 外还可能是 Internet Shortcut 或 ClickOnce 引用。
        let ext = path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase);
        let Some(ext) = ext.as_deref() else {
            continue;
        };
        if !matches!(ext, "lnk" | "url" | "appref-ms") {
            continue;
        }

        let name = path
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();

        // 优先检查精确名称命中；若名称不同（如 "RustYu Dirty Traces Daemon.lnk"），
        // 在有安装目录上下文时解析 .lnk 目标路径是否明确指向安装目录。
        let name_matched = identity.matches_component(&name);
        let target_match = if ext == "lnk" && !target_roots.is_empty() {
            resolve_lnk_target(path).and_then(|target| {
                target_roots
                    .iter()
                    .find(|root| {
                        crate::modules::system_integration::command_references_related_path(
                            &target, root,
                        )
                    })
                    .cloned()
                    .map(|root| (target, root))
            })
        } else {
            None
        };

        if !name_matched && target_match.is_none() {
            continue;
        }

        let (description, score, reason, related_path) = match target_match {
            Some((target, root)) => (
                format!("{} -> {}", get_shortcut_description(path), target),
                if name_matched { 90 } else { 85 },
                if name_matched {
                    ConfidenceReason::ExactShortcutName
                } else {
                    ConfidenceReason::SystemCommandReferencesInstallLocation
                },
                Some(root),
            ),
            None => (
                get_shortcut_description(path),
                65,
                ConfidenceReason::ExactShortcutName,
                None,
            ),
        };

        let mut trace = Trace::new(
            identity.display_name().to_string(),
            TraceType::Shortcut,
            path.to_string_lossy().to_string(),
        )
        .with_description(description)
        .with_confidence_evidence(score, reason);
        trace.related_path = related_path;
        // 个人开始菜单中的应用快捷方式归当前用户所有，不应再被误判为系统关键项；
        // 公共桌面、公共开始菜单、任务栏固定区及系统子目录仍保持保护。
        trace.is_critical =
            is_protected_shared_path(path) && !is_per_user_start_menu_app_shortcut(path);

        traces.push(trace);
    }
}

/// 读取 `.lnk` 文件的目标路径（只读、不解析网络路径或弹出 UI）。
#[cfg(windows)]
fn resolve_lnk_target(path: &Path) -> Option<String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows::core::{Interface, PCWSTR};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink, SLGP_RAWPATH};

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    unsafe {
        let init_hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _guard = ComGuard(init_hr.is_ok());

        let shell_link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist_file: IPersistFile = shell_link.cast().ok()?;
        let wide_path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        persist_file
            .Load(PCWSTR(wide_path.as_ptr()), STGM_READ)
            .ok()?;

        let mut buffer = [0u16; 1024];
        shell_link
            .GetPath(&mut buffer, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .ok()?;
        let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        if len == 0 {
            return None;
        }
        Some(OsString::from_wide(&buffer[..len]).to_string_lossy().into_owned())
    }
}

#[cfg(not(windows))]
fn resolve_lnk_target(_path: &Path) -> Option<String> {
    None
}

/// 获取快捷方式描述
fn get_shortcut_description(path: &Path) -> String {
    // 简单返回文件名
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "快捷方式".to_string())
}

#[cfg(test)]
mod tests {
    use super::scan_shortcuts_in_dir;
    use crate::modules::scanner::scope::ScanIdentity;
    use std::fs;

    #[test]
    fn shortcut_scan_rejects_substring_and_shell_area_matches() {
        let root = std::env::temp_dir().join(format!(
            "rust-yu-shortcut-scope-test-{}",
            uuid::Uuid::new_v4()
        ));
        let shell = root
            .join("Microsoft")
            .join("Internet Explorer")
            .join("Quick Launch")
            .join("User Pinned")
            .join("TaskBar");
        fs::create_dir_all(&shell).unwrap_or_else(|error| panic!("create shell fixture: {error}"));
        fs::write(shell.join("Google Chrome.lnk"), b"shortcut")
            .unwrap_or_else(|error| panic!("write shell fixture: {error}"));

        let mut traces = Vec::new();
        scan_shortcuts_in_dir(&root, &ScanIdentity::from_name("Xplorer"), &mut traces);
        assert!(traces.is_empty());

        let _ = fs::remove_dir_all(root);
    }
}
