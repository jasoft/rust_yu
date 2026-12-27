use winreg::enums::*;
use winreg::HKEY;
use winreg::RegKey;

#[cfg(windows)]
use windows::Win32::Security::{
    AllocateAndInitializeSid, CheckTokenMembership, FreeSid, PSID, SID_IDENTIFIER_AUTHORITY,
};

/// 规范化路径（处理大小写、斜杠等）
#[allow(dead_code)]
pub fn normalize_path(path: &str) -> String {
    let mut normalized = path.replace('/', "\\");

    // 处理连续的反斜杠
    while normalized.contains("\\\\") {
        normalized = normalized.replace("\\\\", "\\");
    }

    normalized
}

/// 计算目录大小
pub fn calculate_dir_size(path: &std::path::Path) -> std::io::Result<u64> {
    let mut size = 0u64;

    if path.is_file() {
        return path.metadata().map(|m| m.len());
    }

    for entry in walkdir::WalkDir::new(path)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if entry.file_type().is_file() {
            if let Ok(metadata) = entry.metadata() {
                size += metadata.len();
            }
        }
    }

    Ok(size)
}

/// 规范化后执行包含匹配，忽略大小写与空白字符差异。
pub fn fuzzy_match(text: &str, pattern: &str) -> bool {
    let normalized_pattern = normalize_search_text(pattern);
    if normalized_pattern.is_empty() {
        return true;
    }

    normalize_search_text(text).contains(&normalized_pattern)
}

/// 获取规范化后的搜索文本，移除全部空白字符并转为小写。
#[allow(dead_code)]
pub fn normalize_search_text(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

/// 格式化文件大小
pub fn format_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;

    if bytes >= GB {
        format!("{:.2} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.2} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.2} KB", bytes as f64 / KB as f64)
    } else {
        format!("{} B", bytes)
    }
}

/// 规范化卸载命令，优先把 MSI 的维护模式切换为真正的卸载模式。
pub fn normalize_uninstall_command(uninstall_string: &str) -> String {
    let trimmed = uninstall_string.trim();
    let lower = trimmed.to_lowercase();

    if !lower.starts_with("msiexec") {
        return trimmed.to_string();
    }

    let mut normalized = trimmed.to_string();
    if let Some(msi_arg_start) = normalized.find(['/', '-']) {
        let candidate = normalized[msi_arg_start..].to_string();
        let candidate_lower = candidate.to_lowercase();
        if candidate_lower.starts_with("/i") || candidate_lower.starts_with("-i") {
            normalized.replace_range(msi_arg_start + 1..msi_arg_start + 2, "X");
        }
    }
    let normalized_lower = normalized.to_lowercase();

    if !normalized_lower.contains("/quiet") {
        normalized.push_str(" /quiet");
    }
    if !normalized_lower.contains("/norestart") {
        normalized.push_str(" /norestart");
    }

    normalized
}

/// 将卸载命令拆分为可执行文件和参数，便于直接 spawn，避免再套一层 cmd。
pub fn split_command_for_spawn(
    command: &str,
) -> Result<(String, Vec<String>), crate::modules::common::error::UninstallerError> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err(crate::modules::common::error::UninstallerError::Other(
            "卸载命令为空".to_string(),
        ));
    }

    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    for ch in trimmed.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ch if ch.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }

    if in_quotes {
        return Err(crate::modules::common::error::UninstallerError::Other(
            "卸载命令引号不匹配".to_string(),
        ));
    }

    if !current.is_empty() {
        args.push(current);
    }

    let (executable, remaining_args) = split_executable_and_args(args).ok_or_else(|| {
        crate::modules::common::error::UninstallerError::Other("卸载命令缺少可执行文件".to_string())
    })?;

    Ok((executable, remaining_args))
}

fn split_executable_and_args(args: Vec<String>) -> Option<(String, Vec<String>)> {
    let mut parts = args.into_iter();
    let executable = parts.next()?;
    let remaining = parts.collect::<Vec<_>>();

    if remaining.is_empty() || is_probable_executable(&executable) {
        return Some((executable, remaining));
    }

    let mut rebuilt = executable;
    let mut remaining_iter = remaining.into_iter();
    let mut executable_parts = vec![rebuilt.clone()];

    while let Some(part) = remaining_iter.next() {
        rebuilt.push(' ');
        rebuilt.push_str(&part);
        executable_parts.push(part);

        if is_probable_executable(&rebuilt) {
            let tail = remaining_iter.collect::<Vec<_>>();
            return Some((rebuilt, tail));
        }
    }

    Some((executable_parts.join(" "), Vec::new()))
}

fn is_probable_executable(candidate: &str) -> bool {
    let lower = candidate.trim().to_lowercase();
    [
        ".exe", ".com", ".bat", ".cmd", ".msi", ".ps1", ".vbs", ".js", ".scr",
    ]
    .iter()
    .any(|suffix| lower.ends_with(suffix))
}

/// 为 GUI/传统 EXE 卸载命令创建临时批处理包装器。
///
/// 某些 Windows 卸载器通过批处理上下文调用时更稳定，尤其是需要
/// `cmd.exe` 参与处理引号或内部启动逻辑的旧式卸载程序。
#[cfg(test)]
pub fn create_command_wrapper_script(
    command: &str,
) -> Result<std::path::PathBuf, crate::modules::common::error::UninstallerError> {
    let script_path =
        std::env::temp_dir().join(format!("rust-yu-uninstall-{}.cmd", uuid::Uuid::new_v4()));
    let script_content = format!("@echo off\r\n{} >nul 2>&1\r\n", command.trim());
    std::fs::write(&script_path, script_content)?;
    Ok(script_path)
}

/// 检查路径是否为系统关键路径
pub fn is_system_critical_path(path: &str) -> bool {
    let path_upper = path
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_uppercase();

    let critical_paths = [
        r"C:\WINDOWS",
        r"C:\WINDOWS\SYSTEM32",
        r"C:\WINDOWS\SYSWOW64",
        r"C:\WINDOWS\INF",
        r"C:\WINDOWS\WINSXS",
        r"C:\PROGRAM FILES\WINDOWS",
    ];

    critical_paths.iter().any(|candidate| {
        let candidate = candidate.to_uppercase();
        path_upper == candidate || path_upper.starts_with(&format!("{candidate}\\"))
    })
}

#[cfg(test)]
mod critical_path_tests {
    use super::is_system_critical_path;

    #[test]
    fn critical_path_matching_requires_a_component_boundary() {
        assert!(is_system_critical_path(r"C:\Windows\System32\kernel32.dll"));
        assert!(is_system_critical_path(r"C:\Program Files\Windows\app.exe"));
        assert!(!is_system_critical_path(
            r"C:\Program Files\WindowsApps\OpenAI.ChatGPT_1.0.0.0_x64__publisher\app.exe"
        ));
    }
}

/// 检查注册表路径是否为关键路径
pub fn is_critical_registry_path(path: &str) -> bool {
    let path_upper = path.to_uppercase();

    let critical_paths = [
        r"HKLM\SYSTEM",
        r"HKLM\SOFTWARE\Microsoft\Windows NT",
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\RUN",
        r"HKCR\*",
        r"HKLM\BOOT",
    ];

    critical_paths.iter().any(|p| path_upper.starts_with(p))
}

/// 生成唯一 ID
#[allow(dead_code)]
pub fn generate_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// 检查当前进程是否具备管理员权限。
///
/// 卸载系统级程序前必须先做权限校验，避免卸载器被启动后又因为 UAC
/// 或权限不足静默失败，导致命令行错误地显示“已结束”。
#[cfg(windows)]
pub fn ensure_running_as_administrator(
) -> Result<(), crate::modules::common::error::UninstallerError> {
    const SECURITY_BUILTIN_DOMAIN_RID: u32 = 0x0000_0020;
    const DOMAIN_ALIAS_RID_ADMINS: u32 = 0x0000_0220;

    let nt_authority = SID_IDENTIFIER_AUTHORITY {
        Value: [0, 0, 0, 0, 0, 5],
    };
    let mut administrators_group = PSID::default();

    unsafe {
        AllocateAndInitializeSid(
            &nt_authority,
            2,
            SECURITY_BUILTIN_DOMAIN_RID as u32,
            DOMAIN_ALIAS_RID_ADMINS as u32,
            0,
            0,
            0,
            0,
            0,
            0,
            &mut administrators_group,
        )
        .map_err(|error| {
            crate::modules::common::error::UninstallerError::PermissionDenied(format!(
                "无法初始化管理员 SID: {error}"
            ))
        })?;

        let mut is_member = windows::Win32::Foundation::FALSE;
        let membership_result = CheckTokenMembership(None, administrators_group, &mut is_member);
        FreeSid(administrators_group);

        membership_result.map_err(|error| {
            crate::modules::common::error::UninstallerError::PermissionDenied(format!(
                "无法检查管理员权限: {error}"
            ))
        })?;

        if is_member.as_bool() {
            Ok(())
        } else {
            Err(
                crate::modules::common::error::UninstallerError::PermissionDenied(
                    "当前进程不是管理员，请以管理员身份重新运行后再卸载".to_string(),
                ),
            )
        }
    }
}

#[cfg(not(windows))]
pub fn ensure_running_as_administrator(
) -> Result<(), crate::modules::common::error::UninstallerError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::normalize_uninstall_command;

    #[test]
    fn normalize_uninstall_command_keeps_non_msi_command() {
        assert_eq!(
            normalize_uninstall_command(r#""C:\Program Files\App\uninstall.exe" /S"#),
            r#""C:\Program Files\App\uninstall.exe" /S"#
        );
    }

    #[test]
    fn normalize_uninstall_command_converts_msi_install_mode_to_uninstall() {
        assert_eq!(
            normalize_uninstall_command("MsiExec.exe /I{23170F69-40C1-2702-2600-000001000000}"),
            "MsiExec.exe /X{23170F69-40C1-2702-2600-000001000000} /quiet /norestart"
        );
    }

    #[test]
    fn normalize_uninstall_command_preserves_existing_msi_uninstall_switch() {
        assert_eq!(
            normalize_uninstall_command("msiexec /x {GUID}"),
            "msiexec /x {GUID} /quiet /norestart"
        );
    }

    #[test]
    fn split_command_for_spawn_handles_quoted_executable() {
        let (executable, args) =
            super::split_command_for_spawn(r#""C:\Program Files\7-Zip\Uninstall.exe" /S"#)
                .expect("应能解析带引号的可执行文件");

        assert_eq!(executable, r#"C:\Program Files\7-Zip\Uninstall.exe"#);
        assert_eq!(args, vec!["/S".to_string()]);
    }

    #[test]
    fn split_command_for_spawn_handles_msi_arguments() {
        let (executable, args) =
            super::split_command_for_spawn("MsiExec.exe /X{GUID} /quiet /norestart")
                .expect("应能解析 MSI 卸载命令");

        assert_eq!(executable, "MsiExec.exe");
        assert_eq!(
            args,
            vec![
                "/X{GUID}".to_string(),
                "/quiet".to_string(),
                "/norestart".to_string()
            ]
        );
    }

    #[test]
    fn split_command_for_spawn_handles_unquoted_windows_path_with_spaces() {
        let (executable, args) = super::split_command_for_spawn(
            r#"C:\Program Files (x86)\Adobe\Adobe Creative Cloud Experience\CCXProcess.exe --showwindow=false"#,
        )
        .expect("应能解析未加引号但包含空格的可执行文件路径");

        assert_eq!(
            executable,
            r#"C:\Program Files (x86)\Adobe\Adobe Creative Cloud Experience\CCXProcess.exe"#
        );
        assert_eq!(args, vec!["--showwindow=false".to_string()]);
    }

    #[test]
    fn create_command_wrapper_script_writes_expected_command() {
        let script_path =
            super::create_command_wrapper_script(r#""C:\Program Files\App\uninstall.exe" /S"#)
                .expect("应能创建包装脚本");
        let content = std::fs::read_to_string(&script_path).expect("应能读取包装脚本");
        let _ = std::fs::remove_file(&script_path);

        assert!(content.contains(r#""C:\Program Files\App\uninstall.exe" /S"#));
    }
}

/// 解析注册表路径
pub fn parse_registry_path(path: &str) -> Option<(HKEY, &str)> {
    let path = path.trim();

    if path.starts_with("HKLM\\") || path.starts_with("HKEY_LOCAL_MACHINE\\") {
        Some((HKEY_LOCAL_MACHINE, &path[5..]))
    } else if path.starts_with("HKCU\\") || path.starts_with("HKEY_CURRENT_USER\\") {
        Some((HKEY_CURRENT_USER, &path[5..]))
    } else if path.starts_with("HKCR\\") || path.starts_with("HKEY_CLASSES_ROOT\\") {
        Some((HKEY_CLASSES_ROOT, &path[5..]))
    } else if path.starts_with("HKU\\") || path.starts_with("HKEY_USERS\\") {
        Some((HKEY_USERS, &path[4..]))
    } else {
        None
    }
}

/// 把带 hive 前缀的注册表值路径拆成 (根键, 键路径, 值名)。
///
/// 踩坑（实测 Clack Clack 卸载残留）：Explorer 的 MuiCache 直接用可执行文件
/// 完整路径作为**值名**，例如
/// `HKCU\SOFTWARE\Classes\Local Settings\...\MuiCache\C:\Users\a\x.exe.FriendlyAppName`。
/// 值名本身带反斜杠，若按“最后一个反斜杠”拆分，键路径会被截成
/// `...\MuiCache\C:`，于是备份、删除、安全校验三层同时报错，界面上表现为
/// “卸载成功但总有 2 项残留清不掉”，并且清理失败把整个任务打成终态。
///
/// 这里改为「最长可打开键前缀」：从后往前枚举反斜杠，第一个能在注册表里
/// 打开的键就是真实键路径。键已被删除时退回 MuiCache 这类已知容器的固定
/// 分隔点；都不满足再退回最后一个反斜杠，保持与旧行为兼容。
pub fn parse_registry_value_path(path: &str) -> Option<(HKEY, String, String)> {
    let path = path.trim().trim_end_matches('\\');
    let lower = path.to_ascii_lowercase();
    let prefixes = [
        ("hkey_local_machine\\", HKEY_LOCAL_MACHINE),
        ("hklm\\", HKEY_LOCAL_MACHINE),
        ("hkey_current_user\\", HKEY_CURRENT_USER),
        ("hkcu\\", HKEY_CURRENT_USER),
        ("hkey_classes_root\\", HKEY_CLASSES_ROOT),
        ("hkcr\\", HKEY_CLASSES_ROOT),
        ("hkey_users\\", HKEY_USERS),
        ("hku\\", HKEY_USERS),
    ];
    let (hkey, rest) = prefixes
        .iter()
        .find_map(|(prefix, hkey)| lower.starts_with(prefix).then(|| (*hkey, &path[prefix.len()..])))?;
    if rest.is_empty() {
        return None;
    }

    // 值名 `(Default)` 是扫描器的展示名，真实值名是空串；统一在这里映射，
    // 避免每个调用方各写一遍并且漏掉一处就永远删不掉默认值。
    let normalize = |value_name: &str| -> String {
        if value_name.eq_ignore_ascii_case("(default)") {
            String::new()
        } else {
            value_name.to_string()
        }
    };

    // 1. 优先识别已知“值名本身就是完整路径”的容器（如 MuiCache）：
    //    不依赖键当前是否存在，删除前后及恢复校验时的拆分结果完全确定、一致。
    //    注意 lower 是“带根键前缀”的整条路径，索引必须减去前缀长度才能映射回 rest。
    let rest_start = path.len().saturating_sub(rest.len());
    if let Some(index) = lower[rest_start..].find("\\muicache\\") {
        let split_at = index + "\\muicache".len();
        if split_at + 1 < rest.len() {
            return Some((
                hkey,
                rest[..split_at].to_string(),
                normalize(&rest[split_at + 1..]),
            ));
        }
    }

    let last_pos = rest.rfind('\\')?;
    if last_pos == 0 || last_pos + 1 >= rest.len() {
        return None;
    }

    // 2. 标准单层值路径：父键存在就直接采用最后一个反斜杠。
    let root = RegKey::predef(hkey);
    if root.open_subkey(&rest[..last_pos]).is_ok() {
        return Some((
            hkey,
            rest[..last_pos].to_string(),
            normalize(&rest[last_pos + 1..]),
        ));
    }

    // 3. 其他未知的“值名含反斜杠”容器：只有当较短前缀键真实存在且里面确实
    //    包含该完整值名时才采用，避免父子键已被删除时误把子键名拼进祖父键的值名。
    let mut boundary = last_pos;
    while let Some(pos) = rest[..boundary].rfind('\\') {
        if pos > 0 && pos + 1 < rest.len() {
            let candidate_value = normalize(&rest[pos + 1..]);
            if let Ok(key) = root.open_subkey(&rest[..pos]) {
                if key.get_raw_value(&candidate_value).is_ok() {
                    return Some((hkey, rest[..pos].to_string(), candidate_value));
                }
            }
        }
        boundary = pos;
    }

    // 4. 目标键已被删除（例如清理后验证或恢复前检查）：退回最后一个反斜杠。
    Some((
        hkey,
        rest[..last_pos].to_string(),
        normalize(&rest[last_pos + 1..]),
    ))
}

/// 获取 Windows 系统目录
#[allow(dead_code)]
pub fn get_system_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();

    if let Ok(program_files) = std::env::var("ProgramFiles") {
        dirs.push(std::path::PathBuf::from(program_files));
    }

    if let Ok(program_files_x86) = std::env::var("ProgramFiles(x86)") {
        dirs.push(std::path::PathBuf::from(program_files_x86));
    }

    if let Ok(program_w6432) = std::env::var("ProgramW6432") {
        dirs.push(std::path::PathBuf::from(program_w6432));
    }

    if let Ok(system_root) = std::env::var("SystemRoot") {
        let system_root = std::path::PathBuf::from(system_root);
        dirs.push(system_root.join("System32"));
        dirs.push(system_root.join("SysWOW64"));
    }

    // 公共目录
    if let Ok(public) = std::env::var("Public") {
        let public = std::path::PathBuf::from(public);
        dirs.push(public.join("Documents"));
        dirs.push(public.join("Desktop"));
    }

    // 用户目录
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join("AppData").join("Roaming"));
        dirs.push(home.join("AppData").join("Local"));
        dirs.push(home.join("Desktop"));
    }

    // 开始菜单
    if let Ok(program_data) = std::env::var("ProgramData") {
        dirs.push(
            std::path::PathBuf::from(program_data).join("Microsoft\\Windows\\Start Menu\\Programs"),
        );
    }

    dirs
}
