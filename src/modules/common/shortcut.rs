//! Windows `.lnk` 快捷方式原生 UTF-16 解析器。
//!
//! 统一通过 COM `IShellLinkW` + `IPersistFile` 直接读取快捷方式目标，
//! 避免启动 PowerShell `WScript.Shell` 子进程带来的冷启动开销和窄字节编码乱码。

use crate::modules::common::error::UninstallerError;
use crate::modules::scanner::scope::strip_extended_prefix;
use std::path::Path;

/// 解析后的 `.lnk` 快捷方式元数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutInfo {
    /// 快捷方式文件自身路径（已去除 `\\?\` 扩展前缀）。
    pub shortcut_path: String,
    /// 快捷方式名称（文件名去掉 `.lnk` 扩展名）。
    pub shortcut_name: String,
    /// 快捷方式指向的目标路径（展开环境变量后）。
    pub target_path: Option<String>,
    /// 快捷方式起始目录（展开环境变量后）。
    pub working_dir: Option<String>,
    /// 快捷方式命令行参数。
    pub arguments: Option<String>,
    /// 快捷方式自定义图标路径（如有，已展开环境变量）。
    pub icon_path: Option<String>,
}

/// 从路径提取快捷方式显示名（去掉扩展名）。
pub fn shortcut_display_name(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or_default()
        .to_string()
}

/// 按 Windows `%VAR%` 语法展开环境变量（变量名大小写不敏感）。
///
/// 这里不额外引入 `Win32_System_Environment` feature，同时让路径展开逻辑
/// 可以在任意平台做确定性单元测试。未定义的变量保持原样，避免静默丢字符。
pub fn expand_env_vars(input: &str) -> String {
    if !input.contains('%') {
        return input.to_string();
    }

    let mut result = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut index = 0;

    while index < chars.len() {
        if chars[index] == '%' {
            if let Some(rel_end) = chars[index + 1..].iter().position(|ch| *ch == '%') {
                let end = index + 1 + rel_end;
                let var_name: String = chars[index + 1..end].iter().collect();
                if !var_name.is_empty() {
                    if let Some(value) = lookup_env_case_insensitive(&var_name) {
                        result.push_str(&value);
                        index = end + 1;
                        continue;
                    }
                }
            }
        }
        result.push(chars[index]);
        index += 1;
    }

    result
}

fn lookup_env_case_insensitive(name: &str) -> Option<String> {
    if let Ok(value) = std::env::var(name) {
        return Some(value);
    }
    std::env::vars()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

fn normalize_optional_field(raw: String) -> Option<String> {
    let trimmed = raw.trim();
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

/// 解析 Windows `.lnk` 快捷方式文件。
///
/// 即使目标文件已经从磁盘删除，只要 `.lnk` 文件本身仍可读，`IShellLinkW` 依然
/// 能返回保存的原始目标路径，供上层继续按路径证据匹配已安装程序。
#[cfg(windows)]
pub fn parse_shortcut(path: &Path) -> Result<ShortcutInfo, UninstallerError> {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows::core::{Interface, PCWSTR};
    use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink, SLGP_RAWPATH, SLGP_UNCPRIORITY};

    struct ComGuard {
        should_uninitialize: bool,
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninitialize {
                unsafe { CoUninitialize() };
            }
        }
    }

    let cleaned_path = strip_extended_prefix(path);
    let shortcut_path = cleaned_path.to_string_lossy().to_string();
    let shortcut_name = shortcut_display_name(&cleaned_path);

    let is_lnk = cleaned_path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"));
    if !is_lnk {
        return Err(UninstallerError::Other(
            "只支持解析 Windows .lnk 快捷方式".to_string(),
        ));
    }
    if !cleaned_path.is_file() {
        return Err(UninstallerError::NotFound(format!(
            "找不到快捷方式文件: {}",
            cleaned_path.display()
        )));
    }

    // COM 在当前线程可能已被其他库以 MTA 初始化；遇到 RPC_E_CHANGED_MODE 时
    // 不能调用 CoUninitialize，也不能直接失败，继续创建 ShellLink 即可。
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let _guard = if hr == S_OK || hr == S_FALSE {
        ComGuard {
            should_uninitialize: true,
        }
    } else if hr == RPC_E_CHANGED_MODE {
        ComGuard {
            should_uninitialize: false,
        }
    } else {
        return Err(UninstallerError::Com(format!(
            "初始化 Windows COM 失败: {:?}",
            hr
        )));
    };

    let shell_link: IShellLinkW =
        unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
            .map_err(|error| UninstallerError::Com(format!("创建 IShellLinkW 失败: {error}")))?;
    let persist_file: IPersistFile = shell_link
        .cast()
        .map_err(|error| UninstallerError::Com(format!("获取 IPersistFile 接口失败: {error}")))?;

    let wide_path: Vec<u16> = cleaned_path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    unsafe { persist_file.Load(PCWSTR(wide_path.as_ptr()), STGM_READ) }.map_err(|error| {
        UninstallerError::Com(format!(
            "加载快捷方式失败 ({}): {error}",
            cleaned_path.display()
        ))
    })?;

    fn wide_buf_to_string(buf: &[u16]) -> String {
        let len = buf.iter().position(|ch| *ch == 0).unwrap_or(buf.len());
        OsString::from_wide(&buf[..len])
            .to_string_lossy()
            .to_string()
    }

    // 读取目标路径时优先 SLGP_UNCPRIORITY，若为空再退回 SLGP_RAWPATH（兼容含环境变量的快捷方式）。
    let mut target_buf = vec![0u16; 32_768];
    let target_primary = unsafe {
        shell_link.GetPath(
            &mut target_buf,
            std::ptr::null_mut(),
            SLGP_UNCPRIORITY.0 as u32,
        )
    }
    .ok()
    .map(|_| wide_buf_to_string(&target_buf))
    .and_then(normalize_optional_field);

    let target_path = if target_primary.is_some() {
        target_primary
    } else {
        target_buf.fill(0);
        unsafe { shell_link.GetPath(&mut target_buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32) }
            .ok()
            .map(|_| wide_buf_to_string(&target_buf))
            .and_then(normalize_optional_field)
    };

    let mut working_buf = vec![0u16; 32_768];
    let working_dir = unsafe { shell_link.GetWorkingDirectory(&mut working_buf) }
        .ok()
        .map(|_| wide_buf_to_string(&working_buf))
        .and_then(normalize_optional_field);

    let mut args_buf = vec![0u16; 32_768];
    let arguments = unsafe { shell_link.GetArguments(&mut args_buf) }
        .ok()
        .map(|_| wide_buf_to_string(&args_buf))
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());

    let mut icon_buf = vec![0u16; 32_768];
    let mut icon_index = 0i32;
    let icon_path = unsafe { shell_link.GetIconLocation(&mut icon_buf, &mut icon_index) }
        .ok()
        .map(|_| wide_buf_to_string(&icon_buf))
        .and_then(normalize_optional_field);

    Ok(ShortcutInfo {
        shortcut_path,
        shortcut_name,
        target_path,
        working_dir,
        arguments,
        icon_path,
    })
}

#[cfg(not(windows))]
pub fn parse_shortcut(_path: &Path) -> Result<ShortcutInfo, UninstallerError> {
    Err(UninstallerError::Other(
        "当前平台不支持解析 Windows .lnk 快捷方式".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::{expand_env_vars, shortcut_display_name};
    use std::path::Path;

    #[test]
    fn expand_env_vars_handles_case_insensitive_windows_variables() {
        let key = "RUST_YU_TEST_SHORTCUT_ROOT";
        std::env::set_var(key, r"C:\Apps\Demo");
        let expanded = expand_env_vars(r"%rust_yu_test_shortcut_root%\bin\demo.exe");
        std::env::remove_var(key);
        assert_eq!(expanded, r"C:\Apps\Demo\bin\demo.exe");
    }

    #[test]
    fn expand_env_vars_keeps_unknown_variables_intact() {
        let input = r"%RUST_YU_DEFINITELY_MISSING_VAR%\demo.exe";
        assert_eq!(expand_env_vars(input), input);
    }

    #[test]
    fn shortcut_display_name_strips_lnk_extension() {
        assert_eq!(
            shortcut_display_name(Path::new(r"C:\Users\demo\Desktop\7-Zip File Manager.lnk")),
            "7-Zip File Manager"
        );
    }

    #[cfg(windows)]
    #[test]
    fn parse_shortcut_reads_unicode_lnk_via_native_com() {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::{Interface, PCWSTR};
        use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        };
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

        fn to_wide(value: &std::ffi::OsStr) -> Vec<u16> {
            value.encode_wide().chain(Some(0)).collect()
        }

        let raw_temp_dir =
            std::env::temp_dir().join(format!("rust-yu-shortcut-parse-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&raw_temp_dir).expect("应能创建临时测试目录");
        // 规范化临时目录，避免 CI runner 的 8.3 短路径（RUNNER~1）与 ShellLink 解析出的长路径不一致。
        let temp_dir = std::fs::canonicalize(&raw_temp_dir)
            .map(|path| crate::modules::scanner::scope::strip_extended_prefix(&path))
            .unwrap_or(raw_temp_dir);
        let target_exe = temp_dir.join("示例应用.exe");
        std::fs::write(&target_exe, b"fixture").expect("应能写入测试目标文件");
        let lnk_path = temp_dir.join("示例快捷方式.lnk");

        // 直接使用原生 IShellLinkW + IPersistFile 写入 UTF-16 .lnk，避免英文 Windows CI
        // （CP1252）下 WScript.Shell COM 窄字节路径把中文变成问号。
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let should_uninit = hr == S_OK || hr == S_FALSE;
        assert!(
            should_uninit || hr == RPC_E_CHANGED_MODE,
            "初始化 COM 失败: {hr:?}"
        );
        {
            let shell_link: IShellLinkW =
                unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
                    .expect("创建 IShellLinkW 失败");
            let wide_target = to_wide(target_exe.as_os_str());
            let wide_working = to_wide(temp_dir.as_os_str());
            let wide_args = to_wide(std::ffi::OsStr::new("--demo"));
            let wide_lnk = to_wide(lnk_path.as_os_str());

            unsafe {
                shell_link
                    .SetPath(PCWSTR(wide_target.as_ptr()))
                    .expect("设置快捷方式目标失败");
                shell_link
                    .SetWorkingDirectory(PCWSTR(wide_working.as_ptr()))
                    .expect("设置快捷方式工作目录失败");
                shell_link
                    .SetArguments(PCWSTR(wide_args.as_ptr()))
                    .expect("设置快捷方式参数失败");
                let persist_file: IPersistFile =
                    shell_link.cast().expect("获取 IPersistFile 接口失败");
                persist_file
                    .Save(PCWSTR(wide_lnk.as_ptr()), true)
                    .expect("保存测试 .lnk 失败");
            }
        }
        if should_uninit {
            unsafe { CoUninitialize() };
        }

        let info = super::parse_shortcut(&lnk_path).expect("原生 COM 应能解析中文 .lnk");
        assert_eq!(info.shortcut_name, "示例快捷方式");
        assert_eq!(
            info.target_path.as_deref().map(str::to_lowercase),
            Some(target_exe.to_string_lossy().to_lowercase())
        );
        assert_eq!(
            info.working_dir.as_deref().map(str::to_lowercase),
            Some(temp_dir.to_string_lossy().to_lowercase())
        );
        assert_eq!(info.arguments.as_deref(), Some("--demo"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
