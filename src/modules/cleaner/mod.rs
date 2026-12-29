pub mod filesystem;
pub mod models;
pub mod registry;
pub mod safety;
pub mod shortcuts;

use crate::modules::common::error::UninstallerError;
use crate::modules::scanner::models::{Trace, TraceType};
use models::CleanResult;
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CleanupAuthorization {
    SafeDefaults,
    UserReviewed,
}

fn failed_result(trace: &Trace, error: String, backup_id: Option<String>) -> CleanResult {
    CleanResult {
        trace_id: trace.id.clone(),
        path: trace.path.clone(),
        success: false,
        error: Some(error),
        bytes_freed: 0,
        backup_id,
    }
}

/// 清理痕迹
pub async fn clean_traces(
    traces: Vec<Trace>,
    confirm: bool,
) -> Result<Vec<CleanResult>, UninstallerError> {
    clean_traces_with_authorization(traces, confirm, CleanupAuthorization::SafeDefaults).await
}

/// 清理由卸载结果页逐项展示并由用户明确确认的目标。
///
/// 中、低置信度只表示归属证据较弱，不等于目标禁止删除；这里保留关键系统项、
/// 删除前重校验和备份门禁，但不再把置信度当作硬拒绝条件。
pub async fn clean_reviewed_traces(
    traces: Vec<Trace>,
    confirm: bool,
) -> Result<Vec<CleanResult>, UninstallerError> {
    clean_traces_with_authorization(traces, confirm, CleanupAuthorization::UserReviewed).await
}

async fn clean_traces_with_authorization(
    traces: Vec<Trace>,
    confirm: bool,
    authorization: CleanupAuthorization,
) -> Result<Vec<CleanResult>, UninstallerError> {
    if !confirm {
        return Err(UninstallerError::PermissionDenied(
            "需要确认才能执行清理".to_string(),
        ));
    }
    if authorization == CleanupAuthorization::SafeDefaults {
        crate::modules::advanced::validate_cleanup_selection(
            crate::modules::advanced::CleanupPolicyKind::Safe,
            &traces,
            confirm,
        )?;
    } else if traces.is_empty() {
        return Err(UninstallerError::Other("没有选择清理目标。".to_string()));
    }

    let backup_reason = backup_reason(&traces);
    let backup_traces = traces.clone();
    let backup_result = tokio::task::spawn_blocking(move || {
        crate::modules::backup::prepare_for_traces(&backup_traces, &backup_reason)
    })
    .await;
    let (backup_preparation, backup_error) = match backup_result {
        Ok(Ok(preparation)) => (preparation, None),
        Ok(Err(error)) => {
            tracing::error!("生成清理前备份失败: {error}");
            (None, Some(format!("生成清理前备份失败: {error}")))
        }
        Err(error) => {
            tracing::error!("清理前备份任务失败: {error}");
            (None, Some(format!("清理前备份任务失败: {error}")))
        }
    };
    let backup_preparation = backup_preparation.map(Arc::new);
    // 必须从第一次删除前校验一直持有到最后一次结果落盘，防止恢复操作
    // 插入“已校验但尚未删除”的窗口。获取锁放到 blocking 池，冲突立即拒绝。
    let _backup_operation = if let Some(preparation) = backup_preparation.as_ref() {
        let session_id = preparation.session_id().to_string();
        Some(
            tokio::task::spawn_blocking(move || {
                crate::modules::backup::acquire_operation(&session_id)
            })
            .await
            .map_err(|error| UninstallerError::Other(format!("备份会话操作锁任务失败: {error}")))??,
        )
    } else {
        None
    };
    let mut results = Vec::new();

    for trace in traces {
        // 共享"应用值容器"（Run/App Paths/Environment/FirewallRules）里的应用
        // 私有值允许值级删除（键本体保留）：这类值先经 safety 的归属重校验，
        // 证据不足时仍然拒绝，防止共享键中他人值被误删。
        let shared_container_value = safety::is_shared_application_value_container(&trace);

        // 扫描器之外的旧快照、导入报告或手工调用也必须经过同一层
        // 共享区域保护，避免历史错误候选绕过新的扫描范围规则；
        // 个人开始菜单中的应用快捷方式归当前用户所有，与扫描器规则保持一致放行。
        let is_per_user_shortcut = trace.trace_type == TraceType::Shortcut
            && crate::modules::scanner::scope::is_per_user_start_menu_app_shortcut(Path::new(
                &trace.path,
            ));
        if !shared_container_value
            && !is_per_user_shortcut
            && crate::modules::scanner::scope::is_protected_shared_path(Path::new(&trace.path))
        {
            tracing::warn!(path = %trace.path, "跳过受保护共享区域中的残留候选");
            results.push(failed_result(
                &trace,
                "目标位于受保护的系统或共享区域，已跳过清理".to_string(),
                None,
            ));
            continue;
        }

        // 安全检查：共享容器值走归属重校验，其余目标走原有临界项检查
        let safety_outcome = if shared_container_value {
            safety::revalidate_shared_value_ownership(&trace)
        } else {
            safety::pre_delete_check(&trace)
        };
        if let Err(e) = safety_outcome {
            tracing::warn!("跳过关键系统项: {}", e);
            results.push(failed_result(
                &trace,
                format!("跳过关键系统项: {}", e),
                None,
            ));
            continue;
        }

        let backup_id = if crate::modules::backup::requires_backup(&trace) {
            let Some(preparation) = backup_preparation.as_ref() else {
                results.push(failed_result(
                    &trace,
                    backup_error
                        .clone()
                        .unwrap_or_else(|| "没有生成清理前备份会话".to_string()),
                    None,
                ));
                continue;
            };
            if let Err(error) = preparation.validate_trace(&trace) {
                results.push(failed_result(
                    &trace,
                    format!("删除前备份校验失败，已跳过清理: {error}"),
                    Some(preparation.session_id().to_string()),
                ));
                continue;
            }
            Some(preparation.session_id().to_string())
        } else {
            None
        };

        if let Some(error) = backup_error.as_ref() {
            if crate::modules::backup::requires_backup(&trace) {
                results.push(failed_result(&trace, error.clone(), backup_id));
                continue;
            }
        }

        let result = match trace.trace_type {
            TraceType::RegistryKey => registry::delete_registry_trace(&trace).await,
            TraceType::RegistryValue => registry::delete_registry_trace(&trace).await,
            TraceType::File | TraceType::AppData => filesystem::delete_file_trace(&trace).await,
            TraceType::Shortcut => shortcuts::delete_shortcut_trace(&trace).await,
            TraceType::ScheduledTask | TraceType::Service => {
                // 生产备份安全闸：服务/计划任务目前没有配置级备份与恢复
                // 能力（backup::requires_backup=false，备份模块没有这两种
                // payload）。在实现可恢复的配置级备份之前，清理公共入口对
                // 这类目标默认拒绝实际删除：扫描与 dry-run 仍会展示候选，
                // 这里如实返回"未支持"而不是伪造成功，两个授权入口
                // （SafeDefaults / UserReviewed）一致生效；备份准备失败时
                // 同样不会让此类目标被删除。
                Err(UninstallerError::Other(
                    "服务/计划任务尚不支持配置级备份与恢复，已拒绝删除（待实现可恢复备份）"
                        .to_string(),
                ))
            }
            _ => {
                results.push(failed_result(
                    &trace,
                    "不支持的痕迹类型".to_string(),
                    backup_id,
                ));
                continue;
            }
        };

        match result {
            Ok(mut result) => {
                if crate::modules::backup::requires_backup(&trace) {
                    match crate::modules::backup::verify_trace_removed(&trace) {
                        Ok(true) => {}
                        Ok(false) => {
                            result.success = false;
                            result.error = Some("删除命令返回成功，但目标仍然存在。".to_string());
                            result.bytes_freed = 0;
                        }
                        Err(error) => {
                            result.success = false;
                            result.error = Some(format!("删除后校验失败：{error}"));
                            result.bytes_freed = 0;
                        }
                    }
                }
                if let Some(session_id) = backup_id.as_deref() {
                    result.backup_id = Some(session_id.to_string());
                    if let Err(error) = crate::modules::backup::record_cleanup_result(
                        session_id,
                        &trace.id,
                        result.success,
                        result.error.clone(),
                    ) {
                        result.success = false;
                        result.error =
                            Some(format!("清理结果已执行，但备份会话状态写入失败: {error}"));
                    }
                }
                results.push(result);
            }
            Err(e) => {
                let mut result = failed_result(&trace, e.to_string(), backup_id.clone());
                if let Some(session_id) = backup_id.as_deref() {
                    if let Err(error) = crate::modules::backup::record_cleanup_result(
                        session_id,
                        &trace.id,
                        false,
                        result.error.clone(),
                    ) {
                        result.error = Some(format!(
                            "{}；备份会话状态写入失败: {error}",
                            result.error.unwrap_or_default()
                        ));
                    }
                }
                results.push(result);
            }
        }
    }

    Ok(results)
}

/// 备份会话标题必须来自本次真实扫描结果，不能让所有卸载历史都显示成同一个
/// 泛化名称。一个清理批次正常只属于一个程序；若调用方确实混合了多个程序，
/// 明确标记为批量任务，避免把备份错误归到第一个程序名下。
fn backup_reason(traces: &[Trace]) -> String {
    let mut program_names = traces
        .iter()
        .map(|trace| trace.program_name.trim())
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>();
    program_names.sort_unstable();
    program_names.dedup();
    match program_names.as_slice() {
        [program_name] => format!("{program_name} · 卸载残留清理"),
        [] => "卸载残留清理".to_string(),
        _ => format!("批量卸载残留清理 · {} 个程序", program_names.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::{backup_reason, clean_reviewed_traces, clean_traces};
    use crate::modules::backup::restore_session;
    use crate::modules::lister::storage::TEST_STORAGE_ENV_LOCK;

    #[test]
    fn backup_reason_uses_the_real_program_name() {
        let traces = vec![Trace::new(
            "Rust Yu Legacy Test App".to_string(),
            TraceType::File,
            r"C:\Program Files\RustYu Legacy Test App\leftover.log".to_string(),
        )];

        assert_eq!(
            backup_reason(&traces),
            "Rust Yu Legacy Test App · 卸载残留清理"
        );
    }

    #[test]
    fn backup_reason_does_not_mislabel_mixed_programs() {
        let traces = vec![
            Trace::new(
                "App A".to_string(),
                TraceType::File,
                r"C:\Program Files\App A\leftover.log".to_string(),
            ),
            Trace::new(
                "App B".to_string(),
                TraceType::RegistryKey,
                r"HKCU\Software\App B".to_string(),
            ),
        ];

        assert_eq!(backup_reason(&traces), "批量卸载残留清理 · 2 个程序");
    }
    use crate::modules::scanner::models::{Trace, TraceType};
    use std::fs;

    #[tokio::test]
    // 与同步测试共享 std::sync::Mutex 串行隔离 RUST_YU_STORAGE_DIR。
    #[allow(clippy::await_holding_lock)]
    async fn clean_file_records_backup_and_restore_can_recover_it() {
        let _guard = TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let storage_root = std::env::temp_dir().join(format!(
            "rust-yu-cleaner-backup-test-{}",
            uuid::Uuid::new_v4()
        ));
        let target = storage_root.join("fixture").join("leftover.txt");
        let target_parent = target.parent().unwrap_or(storage_root.as_path());
        fs::create_dir_all(target_parent)
            .unwrap_or_else(|error| panic!("create fixture parent: {error}"));
        fs::write(&target, b"recoverable leftover")
            .unwrap_or_else(|error| panic!("write fixture: {error}"));

        let previous = std::env::var_os("RUST_YU_STORAGE_DIR");
        std::env::set_var("RUST_YU_STORAGE_DIR", storage_root.join("storage"));
        let trace = Trace::new(
            "Demo App".to_string(),
            TraceType::File,
            target.to_string_lossy().into_owned(),
        )
        .with_confidence(crate::modules::scanner::models::Confidence::High);

        let results = clean_traces(vec![trace], true)
            .await
            .unwrap_or_else(|error| panic!("clean fixture: {error}"));
        assert_eq!(results.len(), 1);
        assert!(results[0].success);
        let backup_id = results[0]
            .backup_id
            .as_deref()
            .unwrap_or_else(|| panic!("missing backup id"))
            .to_string();
        assert!(!target.exists());

        let restore =
            restore_session(&backup_id).unwrap_or_else(|error| panic!("restore fixture: {error}"));
        assert!(restore.success);
        assert_eq!(
            fs::read(&target).unwrap_or_default(),
            b"recoverable leftover"
        );

        match previous {
            Some(value) => std::env::set_var("RUST_YU_STORAGE_DIR", value),
            None => std::env::remove_var("RUST_YU_STORAGE_DIR"),
        }
        let _ = fs::remove_dir_all(storage_root);
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn reviewed_cleanup_allows_confirmed_medium_confidence_target() {
        let _guard = TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let storage_root = std::env::temp_dir().join(format!(
            "rust-yu-reviewed-cleaner-test-{}",
            uuid::Uuid::new_v4()
        ));
        let target = storage_root.join("medium-confidence-leftover.txt");
        fs::create_dir_all(&storage_root)
            .unwrap_or_else(|error| panic!("create fixture directory: {error}"));
        fs::write(&target, b"reviewed leftover")
            .unwrap_or_else(|error| panic!("write fixture: {error}"));

        let previous = std::env::var_os("RUST_YU_STORAGE_DIR");
        std::env::set_var("RUST_YU_STORAGE_DIR", storage_root.join("storage"));
        let trace = Trace::new(
            "Demo App".to_string(),
            TraceType::File,
            target.to_string_lossy().into_owned(),
        )
        .with_confidence(crate::modules::scanner::models::Confidence::Medium);

        assert!(clean_traces(vec![trace.clone()], true).await.is_err());
        let results = clean_reviewed_traces(vec![trace], true)
            .await
            .unwrap_or_else(|error| panic!("reviewed cleanup should be allowed: {error}"));
        assert_eq!(results.len(), 1);
        assert!(results[0].success);
        assert!(!target.exists());

        match previous {
            Some(value) => std::env::set_var("RUST_YU_STORAGE_DIR", value),
            None => std::env::remove_var("RUST_YU_STORAGE_DIR"),
        }
        let _ = fs::remove_dir_all(storage_root);
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn reviewed_cleanup_removes_stale_uninstall_registry_entry() {
        let _guard = TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let storage_root = std::env::temp_dir().join(format!(
            "rust-yu-cleaner-uninstall-test-{}",
            uuid::Uuid::new_v4()
        ));
        // 在真实的 HKCU 卸载根下创建测试键，模拟"安装目录已丢失、仅剩卸载信息"
        // 的失效安装残留；键名带 UUID，避免与本机真实卸载项冲突。
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;
        let key_name = format!("RustYuTestUninstall-{}", uuid::Uuid::new_v4());
        let subkey_path =
            format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{key_name}");
        let (test_key, _) = RegKey::predef(HKEY_CURRENT_USER)
            .create_subkey(&subkey_path)
            .unwrap_or_else(|error| panic!("create uninstall test key: {error}"));
        test_key
            .set_value("DisplayName", &"RustYu Uninstall Test")
            .unwrap_or_else(|error| panic!("write DisplayName: {error}"));
        drop(test_key);

        let previous = std::env::var_os("RUST_YU_STORAGE_DIR");
        std::env::set_var("RUST_YU_STORAGE_DIR", storage_root.join("storage"));
        let full_path = format!(r"HKCU\{subkey_path}");
        let trace = Trace::new(
            "RustYu Uninstall Test".to_string(),
            TraceType::RegistryKey,
            full_path.clone(),
        )
        .with_confidence(crate::modules::scanner::models::Confidence::High);

        let results = clean_reviewed_traces(vec![trace], true)
            .await
            .unwrap_or_else(|error| panic!("reviewed cleanup: {error}"));
        assert_eq!(results.len(), 1);
        assert!(
            results[0].success,
            "卸载键残留应当被真实删除: {:?}",
            results[0].error
        );
        let backup_id = results[0]
            .backup_id
            .as_deref()
            .unwrap_or_else(|| panic!("missing backup id"))
            .to_string();
        assert!(
            RegKey::predef(HKEY_CURRENT_USER)
                .open_subkey(&subkey_path)
                .is_err(),
            "注册表键应当已被删除"
        );

        // 备份恢复必须能还原失效安装的卸载信息
        let restore = restore_session(&backup_id)
            .unwrap_or_else(|error| panic!("restore uninstall key: {error}"));
        assert!(restore.success);
        let restored = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(&subkey_path)
            .unwrap_or_else(|error| panic!("restored key should exist: {error}"));
        let display_name: String = restored
            .get_value("DisplayName")
            .unwrap_or_else(|error| panic!("read restored DisplayName: {error}"));
        assert_eq!(display_name, "RustYu Uninstall Test");
        drop(restored);
        let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(&subkey_path);

        match previous {
            Some(value) => std::env::set_var("RUST_YU_STORAGE_DIR", value),
            None => std::env::remove_var("RUST_YU_STORAGE_DIR"),
        }
        let _ = fs::remove_dir_all(storage_root);
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn reviewed_cleanup_rejects_protected_shared_area() {
        let _guard = TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let storage_root = std::env::temp_dir().join(format!(
            "rust-yu-protected-cleaner-storage-{}",
            uuid::Uuid::new_v4()
        ));
        let root = std::env::temp_dir().join(format!(
            "rust-yu-protected-cleaner-test-{}",
            uuid::Uuid::new_v4()
        ));
        let target = root
            .join("Microsoft")
            .join("Internet Explorer")
            .join("Quick Launch")
            .join("Google Chrome.lnk");
        fs::create_dir_all(target.parent().unwrap_or(&root))
            .unwrap_or_else(|error| panic!("create protected fixture: {error}"));
        fs::write(&target, b"shared shell data")
            .unwrap_or_else(|error| panic!("write protected fixture: {error}"));

        // 被保护项虽然会被跳过，但备份准备阶段仍会创建会话；必须隔离存储，
        // 否则测试会在用户真实的恢复中心留下垃圾会话。
        let previous = std::env::var_os("RUST_YU_STORAGE_DIR");
        std::env::set_var("RUST_YU_STORAGE_DIR", storage_root.join("storage"));
        let trace = Trace::new(
            "Xplorer".to_string(),
            TraceType::Shortcut,
            target.to_string_lossy().into_owned(),
        )
        .with_confidence(crate::modules::scanner::models::Confidence::High);
        let results = clean_reviewed_traces(vec![trace], true)
            .await
            .unwrap_or_else(|error| {
                panic!("protected cleanup should return a review result: {error}")
            });

        assert_eq!(results.len(), 1);
        assert!(!results[0].success);
        assert!(target.exists());
        match previous {
            Some(value) => std::env::set_var("RUST_YU_STORAGE_DIR", value),
            None => std::env::remove_var("RUST_YU_STORAGE_DIR"),
        }
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(storage_root);
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn reviewed_cleanup_backs_up_deletes_and_restores_muicache_values() {
        let _guard = TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let storage_root = std::env::temp_dir().join(format!(
            "rust-yu-muicache-cleaner-test-{}",
            uuid::Uuid::new_v4()
        ));
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;
        let subkey_path = format!(
            r"Software\RustYuTest\{}\Microsoft\Windows\Shell\MuiCache",
            uuid::Uuid::new_v4()
        );
        let (test_key, _) = RegKey::predef(HKEY_CURRENT_USER)
            .create_subkey(&subkey_path)
            .unwrap_or_else(|error| panic!("create muicache test key: {error}"));
        let friendly_name = r"C:\Users\demo\AppData\Local\Clack Clack\clack-clack.exe.FriendlyAppName";
        let company_name = r"C:\Users\demo\AppData\Local\Clack Clack\clack-clack.exe.ApplicationCompany";
        let neighbor_name = r"C:\Program Files\OtherApp\other.exe.FriendlyAppName";
        test_key
            .set_value(friendly_name, &"Clack Clack")
            .unwrap_or_else(|error| panic!("write friendly name: {error}"));
        test_key
            .set_value(company_name, &"mossling")
            .unwrap_or_else(|error| panic!("write company name: {error}"));
        test_key
            .set_value(neighbor_name, &"Other App")
            .unwrap_or_else(|error| panic!("write neighbor name: {error}"));
        drop(test_key);

        let previous = std::env::var_os("RUST_YU_STORAGE_DIR");
        std::env::set_var("RUST_YU_STORAGE_DIR", storage_root.join("storage"));
        let traces = vec![
            Trace::new(
                "Clack Clack".to_string(),
                TraceType::RegistryValue,
                format!(r"HKCU\{subkey_path}\{friendly_name}"),
            )
            .with_confidence(crate::modules::scanner::models::Confidence::High)
            .with_related_path(r"C:\Users\demo\AppData\Local\Clack Clack".to_string()),
            Trace::new(
                "Clack Clack".to_string(),
                TraceType::RegistryValue,
                format!(r"HKCU\{subkey_path}\{company_name}"),
            )
            .with_confidence(crate::modules::scanner::models::Confidence::High)
            .with_related_path(r"C:\Users\demo\AppData\Local\Clack Clack".to_string()),
        ];

        let results = clean_reviewed_traces(traces, true)
            .await
            .unwrap_or_else(|error| panic!("clean muicache traces: {error}"));
        assert_eq!(results.len(), 2);
        assert!(
            results.iter().all(|item| item.success),
            "MuiCache 两项残留都应成功备份并删除: {results:?}"
        );
        let backup_id = results[0]
            .backup_id
            .as_deref()
            .unwrap_or_else(|| panic!("missing backup id"))
            .to_string();

        // 键本体与其他程序的值必须保留，只有 Clack Clack 两项被删除
        let after_clean = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(&subkey_path)
            .unwrap_or_else(|error| panic!("muicache key must remain: {error}"));
        assert!(after_clean.get_raw_value(friendly_name).is_err());
        assert!(after_clean.get_raw_value(company_name).is_err());
        let neighbor_val: String = after_clean
            .get_value(neighbor_name)
            .unwrap_or_else(|error| panic!("neighbor value must remain: {error}"));
        assert_eq!(neighbor_val, "Other App");
        drop(after_clean);

        // 备份恢复必须把两项 MuiCache 值原样还原
        let restore = restore_session(&backup_id)
            .unwrap_or_else(|error| panic!("restore muicache session: {error}"));
        assert!(restore.success, "restore should succeed: {restore:?}");
        let restored = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(&subkey_path)
            .unwrap_or_else(|error| panic!("reopen muicache key: {error}"));
        let restored_friendly: String = restored
            .get_value(friendly_name)
            .unwrap_or_else(|error| panic!("read restored friendly name: {error}"));
        let restored_company: String = restored
            .get_value(company_name)
            .unwrap_or_else(|error| panic!("read restored company name: {error}"));
        assert_eq!(restored_friendly, "Clack Clack");
        assert_eq!(restored_company, "mossling");
        drop(restored);

        let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(&subkey_path);
        match previous {
            Some(value) => std::env::set_var("RUST_YU_STORAGE_DIR", value),
            None => std::env::remove_var("RUST_YU_STORAGE_DIR"),
        }
        let _ = fs::remove_dir_all(storage_root);
    }
}
