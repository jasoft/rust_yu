fn main() {
    println!("cargo:rerun-if-env-changed=RUST_YU_SKIP_ADMIN_MANIFEST");

    // AppManifest 是 Tauri v2 的应用 command ACL 来源；新增 handler 必须同步加入此列表。
    // capability/default.json 只引用 allow 权限，不开放任意动态命令。
    const COMMANDS: &[&str] = &[
        "list_cleanup_policy_profiles",
        "plan_program_hibernation",
        "apply_program_hibernation",
        "wake_program_hibernation",
        "create_inventory_baseline",
        "compare_inventory_baseline",
        "plan_backup",
        "list_backup_sessions",
        "get_backup_session",
        "restore_backup_session",
        "delete_backup_session",
        "plan_install_monitor",
        "start_install_monitor",
        "complete_install_monitor",
        "cancel_install_monitor",
        "delete_install_monitor",
        "expire_install_monitor_sessions",
        "record_install_monitor_process",
        "list_install_monitor_sessions",
        "get_install_monitor_session",
        "get_install_monitor_traces",
        "export_install_monitor",
        "get_force_uninstall_startup_target",
        "get_force_uninstall_context_menu",
        "set_force_uninstall_context_menu",
        "get_shortcut_uninstall_startup_target",
        "get_shortcut_uninstall_context_menu",
        "set_shortcut_uninstall_context_menu",
        "resolve_shortcut_uninstall_target",
        "capture_hunter_target",
        "scan_browser_data",
        "clean_browser_data",
        "get_program_health",
        "list_programs",
        "get_program_registry_values",
        "warmup_program_metadata",
        "open_program_install_location",
        "search_programs",
        "scan_traces",
        "clean_traces",
        "list_cleaner_entries",
        "scan_cleaner_entries",
        "clean_cleaner_entries",
        "plan_file_shred",
        "execute_file_shred",
        "plan_force_uninstall",
        "clean_force_uninstall",
        "search_force_uninstall_candidates",
        "plan_uninstall",
        "execute_uninstall",
        "clean_uninstall_residues",
        "finish_uninstall",
        "cancel_uninstall",
        "dismiss_uninstall",
        "get_uninstall_job",
        "log_frontend_event",
        "get_log_directory",
        "get_reports",
        "get_report",
        "export_report",
        "export_evidence_bundle",
        "delete_report",
        "list_startup_items",
        "get_startup_item",
        "list_startup_sources",
        "plan_startup_action",
        "apply_startup_action",
        "rollback_startup_action",
        "plan_add_startup_item",
        "add_startup_item",
        "list_developer_fixtures",
        "install_developer_fixtures",
        "check_for_updates",
        "download_update",
        "apply_update_and_restart",
    ];
    // GUI 本身必须在管理员令牌下运行；Windows 会在进入 Rust main 之前根据
    // requestedExecutionLevel=requireAdministrator 请求 UAC，拒绝时不会创建 WebView。
    // 仅为普通用户能运行 Tauri 测试 harness，debug 构建允许显式跳过这个 manifest；
    // release 构建拒绝该开关，避免发布产物意外失去管理员边界。
    let skip_admin_manifest = std::env::var_os("RUST_YU_SKIP_ADMIN_MANIFEST").is_some();
    if skip_admin_manifest && std::env::var("PROFILE").as_deref() == Ok("release") {
        panic!("RUST_YU_SKIP_ADMIN_MANIFEST 不能用于 release 构建");
    }
    let windows_attributes = if skip_admin_manifest {
        tauri_build::WindowsAttributes::new()
    } else {
        tauri_build::WindowsAttributes::new().app_manifest(include_str!("windows-app-manifest.xml"))
    };
    let attributes = tauri_build::Attributes::new()
        .windows_attributes(windows_attributes)
        .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS));
    if let Err(error) = tauri_build::try_build(attributes) {
        panic!("Tauri build configuration failed: {error}");
    }
}
