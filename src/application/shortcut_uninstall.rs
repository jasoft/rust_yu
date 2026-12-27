//! 桌面快捷方式右键卸载定位引擎。
//!
//! 安全性原则：只有基于真实路径证据且唯一命中某个已安装程序时，才返回
//! `Direct`；碰到通用宿主（如 `explorer.exe`、`chrome_proxy.exe`）、路径歧义
//! 或无法定位时，一律保守回退为 `Search`，按快捷方式文件名在列表中搜索，
//! 绝不通过模糊名称猜测直接触发卸载。

use crate::modules::common::error::UninstallerError;
use crate::modules::common::shortcut::{expand_env_vars, parse_shortcut, ShortcutInfo};
use crate::modules::common::utils::{is_system_critical_path, split_command_for_spawn};
use crate::modules::lister;
use crate::modules::lister::models::{InstallSourceSelector, InstalledProgram, ListProgramsQuery};
use crate::modules::scanner::scope::{is_protected_install_location, strip_extended_prefix};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// 通用系统宿主与浏览器代理程序。
///
/// 例如 Chrome/Edge 的 PWA 桌面快捷方式通常指向 `chrome_proxy.exe --app-id=...`，
/// 如果仅凭文件路径直接定位，会把整个浏览器误当作卸载目标；因此遇到这些宿主必须
/// 回退为按快捷方式文件名搜索。
const GENERIC_HOST_EXECUTABLES: &[&str] = &[
    "explorer.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "rundll32.exe",
    "mshta.exe",
    "wscript.exe",
    "cscript.exe",
    "msiexec.exe",
    "conhost.exe",
    "chrome_proxy.exe",
    "msedge_proxy.exe",
    "brave_proxy.exe",
    "opera_proxy.exe",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutResolutionMode {
    /// 已通过快捷方式指向的文件唯一确定目标程序。
    Direct,
    /// 无法唯一定位，回退为按快捷方式文件名在列表中搜索。
    Search,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutMatchSource {
    InstallLocation,
    IconPath,
    UninstallCommand,
    WorkingDirectory,
    FallbackName,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShortcutUninstallResolution {
    pub mode: ShortcutResolutionMode,
    pub match_source: ShortcutMatchSource,
    pub shortcut_path: String,
    pub shortcut_name: String,
    pub target_path: Option<String>,
    pub program: Option<InstalledProgram>,
    pub search_query: Option<String>,
    pub candidate_count: usize,
    pub reason: String,
}

/// 读取 `.lnk` 快捷方式并在已安装程序清单中执行保守定位。
pub fn resolve_shortcut_uninstall_target(
    shortcut_path: &str,
) -> Result<ShortcutUninstallResolution, UninstallerError> {
    let trimmed = shortcut_path.trim();
    if trimmed.is_empty() {
        return Err(UninstallerError::Other("快捷方式路径为空".to_string()));
    }

    let info = parse_shortcut(Path::new(trimmed))?;
    let programs = lister::list_programs_with_cache(ListProgramsQuery {
        source: InstallSourceSelector::All,
        search: None,
        refresh: false,
        cache_ttl_seconds: lister::storage::DEFAULT_CACHE_TTL_SECONDS,
    })?
    .programs;

    Ok(resolve_program_from_shortcut(&info, &programs))
}

/// 纯函数匹配入口：根据已解析的快捷方式信息和程序列表返回定位结果。
pub fn resolve_program_from_shortcut(
    shortcut: &ShortcutInfo,
    programs: &[InstalledProgram],
) -> ShortcutUninstallResolution {
    let fallback = |candidate_count: usize, reason: String| ShortcutUninstallResolution {
        mode: ShortcutResolutionMode::Search,
        match_source: ShortcutMatchSource::FallbackName,
        shortcut_path: shortcut.shortcut_path.clone(),
        shortcut_name: shortcut.shortcut_name.clone(),
        target_path: shortcut.target_path.clone(),
        program: None,
        search_query: non_empty_trimmed(&shortcut.shortcut_name),
        candidate_count,
        reason,
    };

    let Some(target_raw) = shortcut.target_path.as_deref().and_then(non_empty_trimmed) else {
        // 部分 MSI/Advertised 快捷方式拿不到 TargetPath，尝试用非泛目录的工作目录做保守匹配。
        if let Some(work_dir) = shortcut.working_dir.as_deref().and_then(non_empty_trimmed) {
            match match_by_install_location(&work_dir, programs) {
                MatchOutcome::Unique(program) => {
                    return direct_resolution(
                        shortcut,
                        program,
                        ShortcutMatchSource::WorkingDirectory,
                        "shortcut_working_directory",
                    );
                }
                MatchOutcome::Ambiguous(count) => {
                    return fallback(count, "ambiguous_working_directory".to_string());
                }
                MatchOutcome::None => {}
            }
        }
        return fallback(0, "missing_target_path".to_string());
    };

    if is_generic_host_executable(&target_raw) {
        return fallback(0, "generic_host_executable".to_string());
    }

    // 1. 优先匹配非受保护的 InstallLocation（多个包含关系时取最深路径）。
    match match_by_install_location(&target_raw, programs) {
        MatchOutcome::Unique(program) => {
            return direct_resolution(
                shortcut,
                program,
                ShortcutMatchSource::InstallLocation,
                "matched_install_location",
            );
        }
        MatchOutcome::Ambiguous(count) => {
            return fallback(count, "ambiguous_install_location".to_string());
        }
        MatchOutcome::None => {}
    }

    // 2. 匹配 DisplayIcon（支持剥离引号和末尾 `,index`）。
    match match_by_icon_path(&target_raw, programs) {
        MatchOutcome::Unique(program) => {
            return direct_resolution(
                shortcut,
                program,
                ShortcutMatchSource::IconPath,
                "matched_icon_path",
            );
        }
        MatchOutcome::Ambiguous(count) => {
            return fallback(count, "ambiguous_icon_path".to_string());
        }
        MatchOutcome::None => {}
    }

    // 3. 匹配卸载命令指向的可执行文件或其所在私有目录（跳过 msiexec 等系统宿主）。
    match match_by_uninstall_command(&target_raw, programs) {
        MatchOutcome::Unique(program) => {
            return direct_resolution(
                shortcut,
                program,
                ShortcutMatchSource::UninstallCommand,
                "matched_uninstall_command",
            );
        }
        MatchOutcome::Ambiguous(count) => {
            return fallback(count, "ambiguous_uninstall_command".to_string());
        }
        MatchOutcome::None => {}
    }

    // 4. 兜底尝试起始工作目录（例如 Squirrel/Electron 的 Update.exe 启动器场景）。
    if let Some(work_dir) = shortcut.working_dir.as_deref().and_then(non_empty_trimmed) {
        match match_by_install_location(&work_dir, programs) {
            MatchOutcome::Unique(program) => {
                return direct_resolution(
                    shortcut,
                    program,
                    ShortcutMatchSource::WorkingDirectory,
                    "shortcut_working_directory",
                );
            }
            MatchOutcome::Ambiguous(count) => {
                return fallback(count, "ambiguous_working_directory".to_string());
            }
            MatchOutcome::None => {}
        }
    }

    fallback(0, "no_unique_path_match".to_string())
}

enum MatchOutcome<'a> {
    None,
    Unique(&'a InstalledProgram),
    Ambiguous(usize),
}

fn direct_resolution(
    shortcut: &ShortcutInfo,
    program: &InstalledProgram,
    match_source: ShortcutMatchSource,
    reason: &str,
) -> ShortcutUninstallResolution {
    ShortcutUninstallResolution {
        mode: ShortcutResolutionMode::Direct,
        match_source,
        shortcut_path: shortcut.shortcut_path.clone(),
        shortcut_name: shortcut.shortcut_name.clone(),
        target_path: shortcut.target_path.clone(),
        program: Some(program.clone()),
        search_query: None,
        candidate_count: 1,
        reason: reason.to_string(),
    }
}

fn match_by_install_location<'a>(
    target: &str,
    programs: &'a [InstalledProgram],
) -> MatchOutcome<'a> {
    let target_norm = normalize_comparable_path(target);
    if target_norm.is_empty() {
        return MatchOutcome::None;
    }

    let mut best_len = 0usize;
    let mut best_matches: Vec<&InstalledProgram> = Vec::new();

    for program in programs {
        let Some(location) = program
            .install_location
            .as_deref()
            .and_then(clean_quoted_path)
        else {
            continue;
        };
        if !is_safe_match_directory(&location) {
            continue;
        }
        let loc_norm = normalize_comparable_path(&location);
        if path_is_same_or_within(&target_norm, &loc_norm) {
            if loc_norm.len() > best_len {
                best_len = loc_norm.len();
                best_matches.clear();
                best_matches.push(program);
            } else if loc_norm.len() == best_len {
                best_matches.push(program);
            }
        }
    }

    outcome_from_matches(best_matches)
}

fn match_by_icon_path<'a>(target: &str, programs: &'a [InstalledProgram]) -> MatchOutcome<'a> {
    let target_norm = normalize_comparable_path(target);
    let target_parent_norm = safe_parent_dir_norm(target);
    let mut exact_matches: Vec<&InstalledProgram> = Vec::new();
    let mut dir_matches: Vec<&InstalledProgram> = Vec::new();

    for program in programs {
        let Some(icon_raw) = program.icon_path.as_deref() else {
            continue;
        };
        let Some(icon_path) = parse_icon_path(icon_raw) else {
            continue;
        };
        if is_generic_host_executable(&icon_path) {
            continue;
        }
        let icon_norm = normalize_comparable_path(&icon_path);
        if !icon_norm.is_empty() && icon_norm == target_norm {
            exact_matches.push(program);
            continue;
        }
        if let (Some(target_dir), Some(icon_dir)) = (
            target_parent_norm.as_deref(),
            safe_parent_dir_norm(&icon_path).as_deref(),
        ) {
            if target_dir == icon_dir {
                dir_matches.push(program);
            }
        }
    }

    if !exact_matches.is_empty() {
        return outcome_from_matches(exact_matches);
    }
    outcome_from_matches(dir_matches)
}

fn match_by_uninstall_command<'a>(
    target: &str,
    programs: &'a [InstalledProgram],
) -> MatchOutcome<'a> {
    let target_norm = normalize_comparable_path(target);
    let mut best_len = 0usize;
    let mut best_matches: Vec<&InstalledProgram> = Vec::new();

    for program in programs {
        let commands = [
            program.uninstall_string.as_deref(),
            program.quiet_uninstall_string.as_deref(),
        ];
        let mut matched_len: Option<usize> = None;

        for command in commands.into_iter().flatten() {
            let expanded = expand_env_vars(command);
            let Ok((exe, _)) = split_command_for_spawn(&expanded) else {
                continue;
            };
            if is_generic_host_executable(&exe) {
                continue;
            }
            let Some(exe_dir_norm) = safe_parent_dir_norm(&exe) else {
                continue;
            };
            if path_is_same_or_within(&target_norm, &exe_dir_norm) {
                matched_len = Some(
                    matched_len.map_or(exe_dir_norm.len(), |prev| prev.max(exe_dir_norm.len())),
                );
            }
        }

        if let Some(len) = matched_len {
            if len > best_len {
                best_len = len;
                best_matches.clear();
                best_matches.push(program);
            } else if len == best_len {
                best_matches.push(program);
            }
        }
    }

    outcome_from_matches(best_matches)
}

fn outcome_from_matches<'a>(matches: Vec<&'a InstalledProgram>) -> MatchOutcome<'a> {
    match matches.as_slice() {
        [] => MatchOutcome::None,
        [single] => MatchOutcome::Unique(single),
        _ => MatchOutcome::Ambiguous(matches.len()),
    }
}

fn non_empty_trimmed(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn clean_quoted_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return None;
    }
    let expanded = expand_env_vars(trimmed);
    let cleaned = strip_extended_prefix(Path::new(&expanded))
        .to_string_lossy()
        .trim()
        .to_string();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// 剥离 Windows `DisplayIcon` 常见的引号和末尾资源索引（如 `app.exe,0` 或 `app.exe,-101`）。
fn parse_icon_path(raw: &str) -> Option<String> {
    let mut trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(after_open_quote) = trimmed.strip_prefix('"') {
        if let Some(end_quote) = after_open_quote.find('"') {
            trimmed = &after_open_quote[..end_quote];
        } else {
            trimmed = after_open_quote;
        }
    } else if let Some((path_part, index_part)) = trimmed.rsplit_once(',') {
        let index_trimmed = index_part.trim();
        if !index_trimmed.is_empty()
            && index_trimmed
                .trim_start_matches('-')
                .chars()
                .all(|ch| ch.is_ascii_digit())
        {
            trimmed = path_part.trim();
        }
    }
    clean_quoted_path(trimmed)
}

fn normalize_comparable_path(raw: &str) -> String {
    let expanded = expand_env_vars(raw.trim().trim_matches('"'));
    strip_extended_prefix(Path::new(&expanded))
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

/// 按 Windows 路径组件边界判断 `child` 是否等于 `root` 或位于 `root` 之下。
///
/// 避免 `C:\Program Files\App2\foo.exe` 被误判为属于 `C:\Program Files\App`。
fn path_is_same_or_within(child_norm: &str, root_norm: &str) -> bool {
    if child_norm.is_empty() || root_norm.is_empty() {
        return false;
    }
    if child_norm == root_norm {
        return true;
    }
    child_norm
        .strip_prefix(root_norm)
        .is_some_and(|rest| rest.starts_with('\\'))
}

fn is_safe_match_directory(path: &str) -> bool {
    let path_obj = Path::new(path);
    if !is_windows_like_absolute(path) {
        return false;
    }
    if is_system_critical_path(path) || is_protected_install_location(path_obj) {
        return false;
    }
    // 排除盘符根目录（例如 `C:\`）。
    let normalized = normalize_comparable_path(path);
    let trimmed = normalized.trim_end_matches(':');
    !(trimmed.len() <= 1 && normalized.contains(':'))
}

fn is_windows_like_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/'))
        || path.starts_with(r"\\")
}

fn safe_parent_dir_norm(raw_file: &str) -> Option<String> {
    let cleaned = clean_quoted_path(raw_file)?;
    let normalized = cleaned.replace('/', "\\");
    let parent = PathBuf::from(&normalized).parent()?.to_path_buf();
    let parent_str = parent.to_string_lossy().to_string();
    if is_safe_match_directory(&parent_str) {
        Some(normalize_comparable_path(&parent_str))
    } else {
        None
    }
}

fn is_generic_host_executable(path: &str) -> bool {
    let normalized = normalize_comparable_path(path);
    let file_name = normalized.rsplit('\\').next().unwrap_or(&normalized);
    GENERIC_HOST_EXECUTABLES.contains(&file_name)
}

#[cfg(test)]
mod tests {
    use super::{
        parse_icon_path, resolve_program_from_shortcut, ShortcutMatchSource, ShortcutResolutionMode,
    };
    use crate::modules::common::shortcut::ShortcutInfo;
    use crate::modules::lister::models::{InstallSource, InstalledProgram};

    fn make_program(name: &str, install_location: Option<&str>) -> InstalledProgram {
        let mut program = InstalledProgram::new(name.to_string(), InstallSource::Registry);
        program.install_location = install_location.map(str::to_string);
        program
    }

    fn make_shortcut(name: &str, target: Option<&str>, working_dir: Option<&str>) -> ShortcutInfo {
        ShortcutInfo {
            shortcut_path: format!(r"C:\Users\demo\Desktop\{name}.lnk"),
            shortcut_name: name.to_string(),
            target_path: target.map(str::to_string),
            working_dir: working_dir.map(str::to_string),
            arguments: None,
            icon_path: None,
        }
    }

    #[test]
    fn direct_match_prefers_deepest_install_location_with_boundary() {
        let parent = make_program("Vendor Suite", Some(r"C:\Program Files\Acme"));
        let nested = make_program("Acme Studio", Some(r"C:\Program Files\Acme\Studio"));
        let sibling = make_program("Acme Studio Pro", Some(r"C:\Program Files\Acme\Studio2"));
        let shortcut = make_shortcut(
            "Studio",
            Some(r"C:\Program Files\Acme\Studio\bin\studio.exe"),
            None,
        );

        let result = resolve_program_from_shortcut(&shortcut, &[parent, nested, sibling]);
        assert_eq!(result.mode, ShortcutResolutionMode::Direct);
        assert_eq!(result.match_source, ShortcutMatchSource::InstallLocation);
        assert_eq!(
            result.program.as_ref().map(|item| item.name.as_str()),
            Some("Acme Studio")
        );
    }

    #[test]
    fn install_location_does_not_match_prefix_sibling_directory() {
        let app = make_program("Demo", Some(r"C:\Program Files\Demo"));
        let shortcut = make_shortcut("Demo Two", Some(r"C:\Program Files\Demo2\app.exe"), None);

        let result = resolve_program_from_shortcut(&shortcut, &[app]);
        assert_eq!(result.mode, ShortcutResolutionMode::Search);
        assert_eq!(result.search_query.as_deref(), Some("Demo Two"));
    }

    #[test]
    fn icon_path_match_strips_resource_index_and_quotes() {
        let mut app = make_program("7-Zip", None);
        app.icon_path = Some(r#""C:\Program Files\7-Zip\7zFM.exe",0"#.to_string());
        let shortcut = make_shortcut(
            "7-Zip File Manager",
            Some(r"C:\Program Files\7-Zip\7zFM.exe"),
            None,
        );

        assert_eq!(
            parse_icon_path(r#""C:\Program Files\7-Zip\7zFM.exe",0"#).as_deref(),
            Some(r"C:\Program Files\7-Zip\7zFM.exe")
        );
        let result = resolve_program_from_shortcut(&shortcut, &[app]);
        assert_eq!(result.mode, ShortcutResolutionMode::Direct);
        assert_eq!(result.match_source, ShortcutMatchSource::IconPath);
        assert_eq!(
            result.program.as_ref().map(|item| item.name.as_str()),
            Some("7-Zip")
        );
    }

    #[test]
    fn uninstall_command_matches_when_install_location_missing() {
        let mut app = make_program("NotePadX", None);
        app.uninstall_string = Some(r#""C:\Program Files\NotePadX\uninstall.exe" /S"#.to_string());
        let shortcut = make_shortcut(
            "NotePadX",
            Some(r"C:\Program Files\NotePadX\notepadx.exe"),
            None,
        );

        let result = resolve_program_from_shortcut(&shortcut, &[app]);
        assert_eq!(result.mode, ShortcutResolutionMode::Direct);
        assert_eq!(result.match_source, ShortcutMatchSource::UninstallCommand);
    }

    #[test]
    fn generic_host_executable_falls_back_to_shortcut_name_search() {
        let mut chrome = make_program(
            "Google Chrome",
            Some(r"C:\Program Files\Google\Chrome\Application"),
        );
        chrome.icon_path =
            Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe,0".to_string());
        let shortcut = make_shortcut(
            "My Web App",
            Some(r"C:\Program Files\Google\Chrome\Application\chrome_proxy.exe"),
            None,
        );

        let result = resolve_program_from_shortcut(&shortcut, &[chrome]);
        assert_eq!(result.mode, ShortcutResolutionMode::Search);
        assert_eq!(result.search_query.as_deref(), Some("My Web App"));
        assert_eq!(result.reason, "generic_host_executable");
    }

    #[test]
    fn ambiguous_install_location_falls_back_to_search() {
        let first = make_program("Foo v1", Some(r"C:\Program Files\Foo"));
        let second = make_program("Foo v2", Some(r"C:\Program Files\Foo"));
        let shortcut = make_shortcut("Foo", Some(r"C:\Program Files\Foo\foo.exe"), None);

        let result = resolve_program_from_shortcut(&shortcut, &[first, second]);
        assert_eq!(result.mode, ShortcutResolutionMode::Search);
        assert_eq!(result.candidate_count, 2);
        assert_eq!(result.search_query.as_deref(), Some("Foo"));
    }

    #[test]
    fn working_directory_matches_when_target_path_is_missing() {
        let app = make_program("Legacy MSI App", Some(r"C:\Program Files\LegacyMsi"));
        let shortcut = make_shortcut("Legacy MSI", None, Some(r"C:\Program Files\LegacyMsi"));

        let result = resolve_program_from_shortcut(&shortcut, &[app]);
        assert_eq!(result.mode, ShortcutResolutionMode::Direct);
        assert_eq!(result.match_source, ShortcutMatchSource::WorkingDirectory);
    }
}
