use std::path::PathBuf;

use crate::modules::common::error::UninstallerError;
use crate::modules::lister::models::InstalledProgram;
use crate::modules::lister::{self, analyzer};

use super::ProgramRemovalStatus;

pub fn resolve_uninstall_command(program: &InstalledProgram) -> Result<String, UninstallerError> {
    program
        .preferred_uninstall_string()
        .map(str::to_string)
        .ok_or_else(|| UninstallerError::NotFound(format!("未找到 {} 的卸载命令", program.name)))
}

pub fn check_removal(program: &InstalledProgram) -> Result<ProgramRemovalStatus, UninstallerError> {
    let install_location = program
        .install_location
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    let still_registered = lister::registry::registry_program_exists(&program.name)?;
    let install_dir_exists = install_location
        .as_ref()
        .map(|path| path.exists())
        .unwrap_or(false);

    // 大量老式卸载器（实测 Choice 8.6 的 uninst.exe）只删除自身与主程序文件，
    // 却把 ARP 卸载项原样留在注册表里。此时如果只按“ARP 条目是否消失”判断，
    // 流程会一直等到超时，最后误报“卸载命令已结束，但程序仍未确认移除”。
    // 卸载器可执行文件已经自删说明软件主体已被移除，剩下的 ARP 条目本身就是
    // 残留，交给随后的残留扫描让用户确认清理。
    let body_missing = removal_body_missing(program);

    // Legacy 卸载器经常会主动保留日志、配置等残留文件；注册表卸载项消失
    // 后即可进入残留扫描，不能把整个安装目录仍存在误判为卸载失败。
    Ok(ProgramRemovalStatus {
        removed: !still_registered || body_missing,
        still_registered,
        install_dir_exists,
        store_package_present: false,
    })
}

/// 判断程序主体是否已经不存在（只剩注册表卸载项）。
///
/// 故意不使用“安装目录是否存在”：Choice 8.6 卸载后会留下 `config` 目录，
/// 按目录判断会把成功卸载误判为失败。这里只看卸载命令指向的卸载器可执行文件，
/// 它仍在就继续等待，避免把未完成的卸载当成成功。
fn removal_body_missing(program: &InstalledProgram) -> bool {
    analyzer::program_executables_missing(program)
}

#[cfg(test)]
mod tests {
    use super::{removal_body_missing, resolve_uninstall_command};
    use crate::modules::lister::models::{InstallSource, InstalledProgram};

    #[test]
    fn resolve_uninstall_command_prefers_quiet_variant_for_legacy_program() {
        let mut program = InstalledProgram::new("LegacyApp".to_string(), InstallSource::Registry);
        program.uninstall_string = Some(r#""C:\Legacy\uninstall.exe""#.to_string());
        program.quiet_uninstall_string = Some(r#""C:\Legacy\uninstall.exe" /S"#.to_string());

        let command = resolve_uninstall_command(&program)
            .unwrap_or_else(|error| panic!("unexpected error: {error}"));

        assert_eq!(command, r#""C:\Legacy\uninstall.exe" /S"#);
    }

    #[test]
    fn removal_is_confirmed_when_only_the_uninstall_entry_is_left() {
        // 复刻 Choice 8.6 的现场：卸载器已经自删，ARP 条目仍在，安装目录里的
        // config 残留也还在（因此这里刻意不设置 install_location）。
        let mut program =
            InstalledProgram::new("Choice 8.6.0.0".to_string(), InstallSource::Registry);
        program.uninstall_string = Some(r"C:\RustYuMissingFixture\Choice\uninst.exe".to_string());

        assert!(removal_body_missing(&program));
    }

    #[test]
    fn removal_stays_unconfirmed_while_uninstaller_still_exists() {
        // 卸载器仍在磁盘上说明卸载尚未完成，不能被当成“只剩注册表条目”。
        // 用系统必然存在的可执行文件模拟“仍在的卸载器”，避免依赖测试机上的真实软件。
        let mut program = InstalledProgram::new("LegacyApp".to_string(), InstallSource::Registry);
        let system_root = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
        let uninstaller = system_root.join("System32").join("cmd.exe");
        program.uninstall_string = Some(format!(r#""{}""#, uninstaller.display()));

        assert!(!removal_body_missing(&program));
    }
}
