use super::models::{ConfidenceReason, Trace, TraceType};
use super::scope::{
    is_protected_install_location, is_protected_shared_path,
    is_within_specific_windows_apps_package_with_roots, normalized_path, strip_extended_prefix,
    windows_apps_roots, ScanIdentity,
};
use crate::modules::common::error::UninstallerError;
use crate::modules::common::utils;
use crate::modules::lister::models::InstalledProgram;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

const MAX_INSTALL_LOCATION_DEPTH: usize = 32;
const MAX_INSTALL_LOCATION_ITEMS: usize = 10_000;

/// 扫描文件系统痕迹
pub fn scan_filesystem_traces(program_name: &str) -> Result<Vec<Trace>, UninstallerError> {
    scan_filesystem_traces_with_identity(&ScanIdentity::from_name(program_name))
}

pub fn scan_filesystem_traces_with_identity(
    identity: &ScanIdentity,
) -> Result<Vec<Trace>, UninstallerError> {
    let mut traces = Vec::new();

    // 只扫描应用安装和机器级应用数据根；桌面、公共文档、开始菜单等
    // 共享用户区域由快捷方式/用户操作管理，不进行名称启发式删除。
    let dirs_to_scan = get_scan_dirs();

    for dir in dirs_to_scan {
        if !dir.exists() {
            continue;
        }

        let dir_str = dir.to_string_lossy().to_string();
        tracing::debug!("扫描目录: {}", dir_str);

        // 扫描目录
        scan_directory(&dir, identity, &mut traces);
    }

    Ok(traces)
}

/// 扫描普通文件系统位置，并补充注册表明确记录的安装目录内容。
///
/// 通用名称扫描只能命中目录本身；卸载器删掉主程序后，剩余日志、配置等文件
/// 往往不再包含产品名。安装位置来自卸载前快照，因此可以在严格限制范围后逐项展示，
/// 名称扫描候选只给中置信度，不进入默认删除集合；只有安装快照明确关联
/// 的目录内容才给高置信度，最终删除仍由确认与备份流程保护。
pub fn scan_filesystem_traces_for_program(
    program: &InstalledProgram,
) -> Result<Vec<Trace>, UninstallerError> {
    let identity = ScanIdentity::from_program(program);
    let mut traces = scan_filesystem_traces_with_identity(&identity)?;
    let Some(raw_install_location) = program.install_location.as_deref() else {
        return Ok(traces);
    };
    let Some(install_location) = safe_install_location_path(raw_install_location) else {
        tracing::warn!(
            install_location = raw_install_location,
            "安装位置范围过大或属于系统目录，跳过目录内残留扫描"
        );
        return Ok(traces);
    };
    if !install_location.is_dir() {
        tracing::debug!(
            install_location = raw_install_location,
            "安装位置已不存在（可能已被卸载器清理），跳过目录内残留扫描"
        );
        return Ok(traces);
    }

    // 避免同时展示安装根目录和其中的文件；两者被一起勾选会形成重叠删除目标。
    traces.retain(|trace| !same_path(Path::new(&trace.path), &install_location));
    let windows_apps_roots = windows_apps_roots();
    append_install_location_contents(
        &program.name,
        &install_location,
        &mut traces,
        &windows_apps_roots,
    );
    Ok(traces)
}

#[cfg(test)]
pub(crate) fn safe_install_location(raw_install_location: &str) -> Option<PathBuf> {
    safe_install_location_path(raw_install_location).filter(|path| path.is_dir())
}

/// 校验安装位置路径本身是否安全（非相对路径、非系统/共享根目录），不要求目录当前仍存在。
///
/// 供卸载后归属重校验、日志区分“目录已删干净”与“范围不安全”复用，
/// 避免安装目录被卸载器删掉后，Run/Firewall/快捷方式等关联证据失效。
pub(crate) fn safe_install_location_path(raw_install_location: &str) -> Option<PathBuf> {
    let trimmed = raw_install_location.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }

    let path = PathBuf::from(trimmed);
    let safety_path = strip_extended_prefix(&path);
    if !path.is_absolute()
        || path.parent().is_none()
        || utils::is_system_critical_path(&safety_path.to_string_lossy())
        || is_protected_install_location(&safety_path)
        || is_shared_system_root(&safety_path)
    {
        return None;
    }

    let forbidden_names = [
        "windows",
        "system32",
        "syswow64",
        "winsxs",
        "program files",
        "program files (x86)",
        "programdata",
        "users",
        "public",
        "appdata",
        "local",
        "locallow",
        "roaming",
        "windowsapps",
        "common files",
    ];
    let leaf = path
        .file_name()
        .map(|name| name.to_string_lossy().trim().to_lowercase())
        .unwrap_or_default();
    if forbidden_names.contains(&leaf.as_str()) {
        return None;
    }
    if dirs::home_dir().is_some_and(|home| same_path(&home, &safety_path)) {
        return None;
    }

    Some(path)
}

fn is_shared_system_root(path: &Path) -> bool {
    [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "Public",
        "CommonProgramFiles",
        "CommonProgramFiles(x86)",
    ]
    .into_iter()
    .filter_map(|name| std::env::var(name).ok())
    .map(PathBuf::from)
    .any(|root| {
        same_path(path, &root)
            || (name_is_common_files_root(&root)
                && normalize_path(path).starts_with(&format!("{}\\", normalize_path(&root))))
    })
}

fn name_is_common_files_root(path: &Path) -> bool {
    path.file_name()
        .map(|name| name.to_string_lossy().eq_ignore_ascii_case("Common Files"))
        .unwrap_or(false)
}

fn normalize_path(path: &Path) -> String {
    normalized_path(path)
}

fn append_install_location_contents(
    program_name: &str,
    root: &Path,
    traces: &mut Vec<Trace>,
    windows_apps_roots: &[PathBuf],
) {
    let mut item_count = 0usize;
    for entry in WalkDir::new(root)
        .min_depth(1)
        .max_depth(MAX_INSTALL_LOCATION_DEPTH)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        if entry.file_type().is_symlink() || !entry.file_type().is_file() {
            continue;
        }
        if item_count >= MAX_INSTALL_LOCATION_ITEMS {
            tracing::warn!(
                install_location = %root.display(),
                limit = MAX_INSTALL_LOCATION_ITEMS,
                "安装目录残留数量超过安全展示上限，已截断"
            );
            break;
        }

        let path = entry.path();
        let size = entry.metadata().ok().map(|metadata| metadata.len());
        let description = size
            .map(|value| format!("安装目录残留文件，大小: {}", utils::format_size(value)))
            .unwrap_or_else(|| "安装目录残留文件".to_string());
        // WindowsApps 只是共享父区域；能通过 safe_install_location 进入这里的
        // 只能是某个精确包目录。包内文件归当前 APP 所有，用户确认后可以清理；
        // 只有意外落到共享区域的路径才继续作为关键系统项保护。
        let app_owned_package_content =
            is_within_specific_windows_apps_package_with_roots(path, &windows_apps_roots);
        let protected_package_content =
            !app_owned_package_content && is_protected_shared_path(path);
        let mut trace = Trace::new(
            program_name.to_string(),
            TraceType::File,
            path.to_string_lossy().into_owned(),
        )
        .with_description(description)
        .with_confidence_evidence(
            if app_owned_package_content || protected_package_content {
                90
            } else {
                95
            },
            if app_owned_package_content || protected_package_content {
                ConfidenceReason::StorePackageInstallLocation
            } else {
                ConfidenceReason::ExplicitInstallLocation
            },
        );
        trace.size = size;
        // 真实卸载仍优先交给包管理 API；这里只是不再把已确认的 APP 私有文件
        // 伪装成系统关键项，卸载后残留和用户显式选择仍会经过备份与确认。
        trace.is_critical = protected_package_content;
        traces.push(trace);
        item_count += 1;
    }
}

fn same_path(left: &Path, right: &Path) -> bool {
    normalize_path(left) == normalize_path(right)
}

/// 获取需要扫描的目录
fn get_scan_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();

    // Program Files
    if let Ok(pf) = std::env::var("ProgramFiles") {
        dirs.push(Path::new(&pf).to_path_buf());
    }

    // Program Files (x86)
    if let Ok(pf86) = std::env::var("ProgramFiles(x86)") {
        dirs.push(Path::new(&pf86).to_path_buf());
    }

    // ProgramData
    if let Ok(program_data) = std::env::var("ProgramData") {
        dirs.push(Path::new(&program_data).to_path_buf());
    }

    // 当前用户安装器（Squirrel、NSIS、部分 Electron 应用）常使用此标准目录。
    if let Ok(local_appdata) = std::env::var("LOCALAPPDATA") {
        dirs.push(Path::new(&local_appdata).join("Programs"));
    }

    dirs
}

/// 扫描目录
fn scan_directory(dir: &Path, identity: &ScanIdentity, traces: &mut Vec<Trace>) {
    let walker = WalkDir::new(dir)
        .max_depth(3) // 限制深度
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| entry.path() == dir || !is_protected_shared_path(entry.path()));

    for entry in walker.filter_map(|e| e.ok()) {
        let path = entry.path();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();

        // 只允许完整路径组件命中，禁止 explorer/xplorer 这类子串误判。
        if identity.matches_component(&name) {
            if path.is_dir() && append_named_candidate_files(path, identity, traces) {
                // 已逐文件展示精确名称目录，避免父目录与子文件成为重叠清理目标。
                continue;
            }
            let trace_type = if path.is_dir() {
                TraceType::File
            } else if path.extension().map(|e| e == "lnk").unwrap_or(false) {
                TraceType::Shortcut
            } else {
                TraceType::File
            };

            let size = if path.is_file() {
                path.metadata().ok().map(|m| m.len())
            } else {
                None
            };

            let description = if path.is_dir() {
                format!(
                    "目录: {} 个项目",
                    entry.metadata().ok().map(|m| m.len()).unwrap_or(0)
                )
            } else {
                size.map(|s| format!("文件大小: {}", utils::format_size(s)))
                    .unwrap_or_default()
            };

            let trace = Trace::new(
                identity.display_name().to_string(),
                trace_type,
                path.to_string_lossy().to_string(),
            )
            .with_description(description)
            // 名称扫描只有中置信度；高置信度保留给卸载前快照中的
            // 明确安装目录内容。
            .with_confidence_evidence(60, ConfidenceReason::ExactNameStandardLocation);

            // 如果是文件，设置大小
            if let Some(s) = size {
                traces.push(trace.with_size(s));
            } else {
                traces.push(trace);
            }
        }
    }
}

fn append_named_candidate_files(
    path: &Path,
    identity: &ScanIdentity,
    traces: &mut Vec<Trace>,
) -> bool {
    const MAX_NAMED_DIRECTORY_DEPTH: usize = 24;
    const MAX_NAMED_DIRECTORY_ITEMS: usize = 10_000;

    let mut matched = false;
    for entry in WalkDir::new(path)
        .min_depth(1)
        .max_depth(MAX_NAMED_DIRECTORY_DEPTH)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| entry.path() == path || !is_protected_shared_path(entry.path()))
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file() && !entry.file_type().is_symlink())
        .take(MAX_NAMED_DIRECTORY_ITEMS)
    {
        let size = entry.metadata().ok().map(|metadata| metadata.len());
        let description = size
            .map(|value| format!("标准程序目录候选文件，大小: {}", utils::format_size(value)))
            .unwrap_or_else(|| "标准程序目录候选文件".to_string());
        let mut trace = Trace::new(
            identity.display_name().to_string(),
            TraceType::File,
            entry.path().to_string_lossy().into_owned(),
        )
        .with_description(description)
        .with_confidence_evidence(60, ConfidenceReason::ExactNameStandardLocation);
        trace.size = size;
        traces.push(trace);
        matched = true;
    }
    matched
}

#[cfg(test)]
mod tests {
    use super::{
        append_install_location_contents, safe_install_location, scan_directory,
        strip_extended_prefix,
    };
    use crate::modules::scanner::models::ConfidenceReason;
    use crate::modules::scanner::scope::ScanIdentity;
    use std::fs;

    #[test]
    fn program_scan_surfaces_nested_files_from_recorded_install_location() {
        let root = std::env::temp_dir().join(format!(
            "rust-yu-install-residue-test-{}",
            uuid::Uuid::new_v4()
        ));
        let install_location = root.join("Demo App");
        let leftover = install_location.join("logs").join("leftover.log");
        fs::create_dir_all(leftover.parent().unwrap_or(&install_location))
            .unwrap_or_else(|error| panic!("create residue fixture: {error}"));
        fs::write(&leftover, b"leftover")
            .unwrap_or_else(|error| panic!("write residue fixture: {error}"));

        let mut traces = Vec::new();
        append_install_location_contents("Demo App", &install_location, &mut traces, &[]);

        assert!(traces
            .iter()
            .any(|trace| trace.path.ends_with("leftover.log")));
        assert!(!traces.iter().any(|trace| trace
            .path
            .eq_ignore_ascii_case(install_location.to_string_lossy().as_ref())));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn broad_shared_directory_is_not_a_safe_install_location() {
        let root = std::env::temp_dir().join(format!(
            "rust-yu-install-scope-test-{}",
            uuid::Uuid::new_v4()
        ));
        let broad = root.join("Program Files");
        fs::create_dir_all(&broad).unwrap_or_else(|error| panic!("create scope fixture: {error}"));

        assert!(safe_install_location(&broad.to_string_lossy()).is_none());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn safe_install_location_path_accepts_removed_app_dir_but_rejects_system_dirs() {
        let removed = std::env::temp_dir().join(format!(
            "rust-yu-removed-app-dir-{}",
            uuid::Uuid::new_v4()
        ));
        assert!(!removed.exists());
        assert!(super::safe_install_location(&removed.to_string_lossy()).is_none());
        assert_eq!(
            super::safe_install_location_path(&removed.to_string_lossy()),
            Some(removed)
        );
        assert!(super::safe_install_location_path(r"C:\Windows\System32").is_none());
        assert!(super::safe_install_location_path(r"C:\Program Files").is_none());
    }

    #[test]
    fn extended_windows_prefix_is_removed_before_safety_checks() {
        assert_eq!(
            strip_extended_prefix(std::path::Path::new(r"\\?\C:\Windows\System32")),
            std::path::PathBuf::from(r"C:\Windows\System32")
        );
        assert_eq!(
            strip_extended_prefix(std::path::Path::new(r"\\?\UNC\server\share\Demo")),
            std::path::PathBuf::from(r"\\server\share\Demo")
        );
    }

    #[test]
    fn windows_apps_package_files_are_app_owned_and_selectable() {
        let root = std::env::temp_dir().join(format!(
            "windowsapps-analysis-test-{}",
            uuid::Uuid::new_v4()
        ));
        let package = root
            .join("WindowsApps")
            .join("OpenAI.ChatGPT_1.2.3.0_x64__2p2nqsd0c76g0");
        let file = package.join("app.exe");
        fs::create_dir_all(&package)
            .unwrap_or_else(|error| panic!("create package fixture: {error}"));
        fs::write(&file, b"fixture")
            .unwrap_or_else(|error| panic!("write package fixture: {error}"));

        let mut traces = Vec::new();
        append_install_location_contents(
            "ChatGPT",
            &package,
            &mut traces,
            &[root.join("WindowsApps")],
        );

        assert_eq!(traces.len(), 1);
        assert!(!traces[0].is_critical);
        assert_eq!(traces[0].confidence_score, 90);
        assert_eq!(
            traces[0].confidence_reason,
            ConfidenceReason::StorePackageInstallLocation
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn name_scan_does_not_match_internet_explorer_substring() {
        let root = std::env::temp_dir().join(format!(
            "rust-yu-filesystem-scope-test-{}",
            uuid::Uuid::new_v4()
        ));
        let explorer = root
            .join("Microsoft")
            .join("Internet Explorer")
            .join("Quick Launch")
            .join("User Pinned")
            .join("TaskBar");
        fs::create_dir_all(&explorer)
            .unwrap_or_else(|error| panic!("create shell fixture: {error}"));
        fs::write(explorer.join("Google Chrome.lnk"), b"shortcut")
            .unwrap_or_else(|error| panic!("write shell fixture: {error}"));

        let mut traces = Vec::new();
        scan_directory(&root, &ScanIdentity::from_name("Xplorer"), &mut traces);
        assert!(traces.is_empty());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn exact_named_standard_directory_surfaces_nested_files() {
        let root = std::env::temp_dir().join(format!(
            "rust-yu-standard-location-test-{}",
            uuid::Uuid::new_v4()
        ));
        let app = root.join("Demo App");
        let file = app.join("resources").join("payload.dat");
        fs::create_dir_all(file.parent().unwrap_or(&app))
            .unwrap_or_else(|error| panic!("create standard location fixture: {error}"));
        fs::write(&file, b"fixture")
            .unwrap_or_else(|error| panic!("write standard location fixture: {error}"));

        let mut traces = Vec::new();
        scan_directory(&root, &ScanIdentity::from_name("Demo App"), &mut traces);

        assert!(traces
            .iter()
            .any(|trace| trace.path.ends_with("payload.dat")));
        assert!(!traces.iter().any(|trace| trace
            .path
            .eq_ignore_ascii_case(app.to_string_lossy().as_ref())));
        let _ = fs::remove_dir_all(root);
    }
}
